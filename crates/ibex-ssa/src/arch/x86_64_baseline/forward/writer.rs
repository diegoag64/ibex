//! @ref LLP 0032.002#2.4 — stage numeric DataView writes and their cursor updates.
//! Validate a single path across short methods before committing any effects.
//! Scratch and call windows are private until the last guard succeeds.

use super::*;
mod routes;
mod slots;
use crate::arch::x86_64_vm_stubs::pack_number;
use routes::Route;
pub(in super::super) use routes::sample_closure;

const COPY_TARGET: i32 = MAX_TEMPS * 8;
const PACKED: i32 = COPY_TARGET + 8;
const REMAINING: i32 = PACKED + 8;

struct Writer<'v, 'a> {
    t: Trace<'v, 'a>,
    cold: Label,
    fuel: Label,
    max_depth: i32,
    targets: [Option<Call>; MAX_TEMPS as usize],
    fields: Vec<(ObjectSlot, Input)>,
    reads: Vec<(Location, u16, Input)>,
    methods: Vec<(Location, u32)>,
    numbers: Vec<Location>,
    reuse: bool,
    store: Option<ObjectSlot>,
    view: Option<(u32, Input, Input, Input)>,
    holder: Option<slots::Table>,
    slots: bool,
    checked_view: Option<Location>,
    second: Option<(u32, Input, Input)>,
    route: Option<Route>,
    string: Option<Scanned>,
    copy: bool,
}

// An argument, receiver or immutable native temporary. No call on the
// checked path can rewrite the frame, move the heap or invoke guest code.
type Location = (Gpr, i32);

#[derive(Clone, Copy)]
struct Scanned {
    source: Location,
    atom: u16,
    length: Input,
    passes: u8,
}

#[derive(Clone, Copy)]
enum Call {
    Method(u32),
    Native(u32),
}

#[derive(Clone, Copy)]
struct Frame {
    id: u32,
    callee: Input,
    receiver: Option<Input>,
    depth: i32,
    slots: i32,
}

fn memory(input: Input) -> Option<Location> {
    let Input::Memory(base, disp, _) = input else {
        return None;
    };
    Some((base, disp))
}

fn receiver(input: Input) -> bool {
    memory(input) == Some((R_FP, FP_OFF_THIS_VAL as i32))
}

pub(in super::super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<(CompiledCode, u8)> {
    if !matches!(code.first()?.op, Op::LoadThis(_)) || !ordinary_frame(meta) {
        return None;
    }
    let direct = eligible(meta)
        && code.len() <= 24
        && code.iter().any(|d| matches!(d.op, Op::PutById { .. }))
        && code
            .iter()
            .any(|d| matches!(d.op, Op::CallThis2 { .. } | Op::Call3 { .. }));
    let routes = if direct {
        vec![None]
    } else {
        routes::select(meta, code)?
    };
    if std::env::var_os("IBEX_JIT_NO_WRITER").is_some() {
        return None;
    }
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    if closure(vm, module, fp.closure)?.header.extra != id
        || fp.argc != u32::from(meta.num_params)
        || fp.argc as usize > MAX_ARGS
    {
        return None;
    }
    let mut b = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let cold = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    let fuel = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_FUEL);
    b.exits = 3;
    let mut a = X64Asm::new(&mut b.buf);
    a.sub_ri32(Gpr::Rsp, COPY_TARGET + 32);
    a.mov_rm32(SCR0, R_FP, FP_OFF_ARGC as i32);
    a.cmp32_ri(SCR0, fp.argc as i32);
    a.jcc(Cc::Ne, miss);
    let frame = Frame {
        id,
        callee: Input::Memory(R_FP, FP_OFF_CLOSURE as i32, Some(fp.closure)),
        receiver: Some(Input::Memory(R_FP, FP_OFF_THIS_VAL as i32, None)),
        depth: 0,
        slots: 0,
    };
    let args: Vec<_> = (0..fp.argc)
        .map(|i| Input::Memory(REGS, offset(i as u8), None))
        .collect();
    // @ref LLP 0032.002#2.4 — direct writers have no primitive guard.
    let first = args.first().is_some_and(|&arg| {
        routes.iter().all(|r| r.is_some_and(|route| route.matches(arg)))
    });
    let mut emitted = false;
    let reuse = std::env::var_os("IBEX_JIT_NO_WRITER_REUSE").is_none();
    let slots = std::env::var_os("IBEX_JIT_NO_WRITER_SLOTS").is_none();
    for route in routes {
        let checkpoint = routes::Checkpoint::new(&b.buf);
        let mut a = X64Asm::new(&mut b.buf);
        let next = a.buf.new_label();
        if let Some(route) = route {
            route.guard(&mut a, next);
        }
        let mut t = Trace::new(vm, module, a, miss, true);
        // Reserve [rsp..rsp+24) for the out pointer and two DataView arguments.
        // Until the write these slots can hold a checked view pointer,
        // its size and the receiver prototype's overflow base.
        // Intervening helper calls use only register arguments and cannot GC.
        t.temps = 3;
        let mut writer = Writer {
            t,
            cold,
            fuel,
            max_depth: 0,
            targets: [None; MAX_TEMPS as usize],
            fields: Vec::new(),
            reads: Vec::new(),
            methods: Vec::new(),
            numbers: Vec::new(),
            reuse,
            store: None,
            view: None,
            holder: None,
            slots,
            checked_view: None,
            second: None,
            route,
            string: None,
            copy: false,
        };
        if writer.path(frame, code, &args).is_some() && writer.commit().is_some() {
            emitted = true;
            if route.is_some() {
                writer.t.a.jmp(b.done);
            }
            b.buf.bind(next);
        } else {
            checkpoint.discard(&mut b.buf);
        }
    }
    if !emitted {
        return None;
    }
    if !direct {
        X64Asm::new(&mut b.buf).jmp(cold);
    }
    let hint = if first && std::env::var_os("IBEX_JIT_NO_WRITER_ENTRY").is_none() {
        ibex_vm::jit_rt::PRIMITIVE_WRITER
    } else {
        0
    };
    Some((b.finish(id)?, hint))
}

impl Writer<'_, '_> {
    // All writes target one existing writable field on the outer receiver.
    // Forward reads of that field. After a staged write a second reference
    // could alias the receiver, so require a separate proof for other reads.
    fn read(&mut self, id: u32, object: Input, atom: u16, ic: u8) -> Option<Input> {
        if receiver(object)
            && let Some(slot) = ObjectSlot::own(self.t.vm, self.t.module, id, ic)
        {
            let t = &mut self.t;
            if let Some((_, value)) = self
                .fields
                .iter()
                .find(|(s, _)| s.shape == slot.shape && s.slot == slot.slot)
            {
                return Some(*value);
            }
            // The guard for a higher slot also proved the receiver's kind,
            // shape and sufficient inline capacity for every lower slot.
            if self.reuse
                && self
                    .fields
                    .iter()
                    .any(|(s, _)| s.shape == slot.shape && s.slot >= slot.slot)
            {
                t.a.mov_rm32(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
                t.a.mov_rm32_sib(
                    SCR0,
                    R_CAGE,
                    SCR0,
                    1,
                    OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot.slot),
                );
                call_vm_stub(&mut t.a, JitStubId::UnpackSv, SCR1);
            } else {
                object.load(&mut t.a, SCR0)?;
                slot.read_value(&mut t.a, t.miss);
            }
            let value = t.save(None)?;
            self.fields.push((slot, value));
            return Some(value);
        }
        if self.store.is_some() || self.view.is_some() || self.copy {
            // After a pending write, require a certified ordinary receiver
            // and rule out the updated field, including through an alias.
            self.later_read(object, atom)?;
        }
        if self.reuse
            && let Some(src) = memory(object)
            && let Some((_, _, prior)) = self
                .reads
                .iter()
                .find(|(m, name, _)| *m == src && *name == atom)
        {
            return Some(*prior);
        }
        let t = &mut self.t;
        let pic =
            t.vm.modules
                .get(t.module as usize)?
                .ics_storage
                .get(id as usize)?
                .get(ic as usize)?;
        let hint = classify_live_pic(
            t.vm,
            pic,
            t.vm.shapes.proto_epoch & 0x00ff_ffff,
            t.vm.shapes.proto_mutation_epoch,
        );
        let entry = pic.entries[0];
        let method = self
            .slots
            .then(|| slots::Method::select(t, object, self.checked_view, atom, hint, entry))
            .flatten();
        if let Some(method) = method {
            let known = self.fields.iter().any(|(s, _)| s.shape == entry.shape_id);
            method.emit(t, object, &mut self.holder, known)?;
        } else if self.checked_view.is_none()
            && let Some(src) = memory(object)
            && entry.shape_id != 0
            && entry.shape_id == t.vm.state.dataview_shape_id
            && t.vm.shapes.is_valid_id(entry.shape_id)
            && !t.vm.shapes.is_dict(entry.shape_id)
            && entry.kind_epoch & 255 == ibex_vm::abi::PIC_DATAVIEW_BYTE_LEN
            && entry.kind_epoch >> 8 == t.vm.shapes.proto_epoch & 0x00ff_ffff
            && std::env::var_os("IBEX_JIT_NO_WRITER_VIEW").is_none()
        {
            Self::checked_length(t, object, entry.shape_id)?;
            self.checked_view = Some(src);
        } else {
            t.property(id, Some(object), atom, ic)?;
        }
        *self.targets.get_mut(t.temps as usize)? = match hint {
            Some(IcHint::ProtoJsMethod { fn_id, .. }) => Some(Call::Method(fn_id)),
            Some(IcHint::ProtoMethod { builtin_id, .. }) => Some(Call::Native(builtin_id)),
            _ => None,
        };
        let sample = if self.route.is_some() {
            routes::sample_closure(t.vm, hint, entry.aux_u32)
        } else {
            None
        };
        let value = if method.is_some() {
            t.save_as(sample, SV_TAG_OBJECT)?
        } else {
            t.save(sample)?
        };
        if let Some(src) = memory(object) {
            self.reads.push((src, atom, value));
        }
        Some(value)
    }

    fn checked_length(t: &mut Trace<'_, '_>, object: Input, shape: u32) -> Option<()> {
        // The length getter can share the backing validation with a
        // subsequent write through exactly this immutable input.
        let a = &mut t.a;
        a.mov_rm32(SCR0, R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32);
        a.cmp32_ri(SCR0, t.vm.shapes.proto_mutation_epoch as i32);
        a.jcc(Cc::Ne, t.miss);
        a.mov_rm32(SCR0, R_VM, VM_OFF_DATAVIEW_SHAPE_ID as i32);
        a.cmp32_ri(SCR0, shape as i32);
        a.jcc(Cc::Ne, t.miss);
        object.load(a, SCR0)?;
        untag_object(a, t.miss);
        a.mov32_rr(SCR2, SCR0);
        crate::arch::x86_64_dv::view_data(a, t.miss);
        a.mov_mr64(Gpr::Rsp, 0, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
        a.and32_ri(SCR0, !7u32);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.test32_ri(SCR1, ibex_heap::FLAG_AB_RESIZABLE);
        a.jcc(Cc::Ne, t.miss);
        a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT - 24);
        a.mov_mr32(Gpr::Rsp, 8, SCR0);
        a.cvtsi2sd_r32(F_SCR0, SCR0);
        a.movq_gpr_xmm(SCR0, F_SCR0);
        Some(())
    }

    fn put(&mut self, id: u32, object: Input, ic: u8, value: Input) -> Option<()> {
        if !receiver(object) {
            return None;
        }
        let t = &mut self.t;
        let slot = ObjectSlot::own(t.vm, t.module, id, ic)?;
        let (_, previous) = self
            .fields
            .iter_mut()
            .find(|(s, _)| s.shape == slot.shape && s.slot == slot.slot)?;
        if let Some(last) = self.store {
            if (last.shape, last.slot) != (slot.shape, slot.slot) {
                return None;
            }
        } else {
            if t.vm.shapes.is_proto(slot.shape) || !t.vm.shapes.all_own_props_writable(slot.shape) {
                return None;
            }
            // A preceding read already guards shape, inline capacity and kind.
            object.load(&mut t.a, SCR0)?;
            t.a.mov32_rr(SCR0, SCR0);
            t.a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
            t.a.test32_ri(SCR1, C_FLAG_FROZEN);
            t.a.jcc(Cc::Ne, t.miss);
        }
        value.load(&mut t.a, SCR0)?;
        pack_number(&mut t.a, SCR2, t.miss);
        t.a.mov_mr32(Gpr::Rsp, PACKED, SCR2);
        *previous = value;
        self.store = Some(slot);
        Some(())
    }

    // A scratch value is assigned once. Feedback only selects the target,
    // which must still pass the live closure or native function guard.
    fn hint(&self, callee: Input) -> Option<Call> {
        let (Gpr::Rsp, d) = memory(callee)? else {
            return None;
        };
        self.targets[d as usize / 8]
    }

    fn data_write(&mut self, callee: Input, dv: Input, index: Input, value: Input) -> Option<()> {
        let Call::Native(builtin_id) = self.hint(callee)? else {
            return None;
        };
        if !(BuiltinId::DataViewSetInt8 as u32..=BuiltinId::DataViewSetFloat64 as u32)
            .contains(&builtin_id)
            || self.second.is_some()
            || self.copy
        {
            return None;
        }
        callee.load(&mut self.t.a, SCR0)?;
        if self.t.proof(callee, SV_TAG_OBJECT) {
            guard_known_native(&mut self.t.a, builtin_id, self.t.miss);
        } else {
            guard_native_fn(&mut self.t.a, builtin_id, self.t.miss);
        }
        if let Some((_, first, _, _)) = self.view {
            let view = self.checked_view?;
            if memory(first)? != view || memory(dv)? != view {
                return None;
            }
            self.second = Some((builtin_id, index, value));
        } else {
            if self.store.is_some() {
                return None;
            }
            self.view = Some((builtin_id, dv, index, value));
        }
        Some(())
    }

    // @ref LLP 0032.003#2.3 — the same guarded ASCII count and copy as
    // standalone entries. Reuse only a scan of the very same string.
    fn scan(&mut self, id: u32, scan: &ascii::Scan, args: &[Input]) -> Option<Input> {
        if self.copy || std::env::var_os("IBEX_JIT_NO_ASCII_SCAN").is_some() {
            return None;
        }
        let mem = |r: u8| memory(*args.get(r as usize)?);
        let source = mem(scan.src)?;
        let a = &mut self.t.a;
        if let Some(prev) = &mut self.string {
            if prev.source != source {
                return None;
            }
            // The first successful data lookup proved the native function.
            // A different key needs its own lookup even on the same string.
            if self.reuse && prev.atom == scan.atom {
                a.mov_rm32(SCR0, source.0, source.1);
                a.mov_rm32_sib(Gpr::R9, R_CAGE, SCR0, 1, 4);
            } else {
                ascii::source_data(a, id, scan, source, self.t.miss)?;
            }
            prev.passes += 1;
        } else {
            ascii::source_data(a, id, scan, source, self.t.miss)?;
            // Bound the loop by the remaining fuel even when the path later
            // has to resume because the full cost did not fit.
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.cmp32_rr(SCR0, Gpr::R9);
            a.jcc(Cc::Be, self.fuel);
            ascii::check_bytes(a, self.cold);
            a.cvtsi2sd_r64(F_SCR0, Gpr::R9);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            let value = self.t.save(None)?;
            self.numbers.push(memory(value)?);
            self.string = Some(Scanned {
                source,
                atom: scan.atom,
                length: value,
                passes: 1,
            });
        }
        if let Some((out, start)) = scan.copy {
            let a = &mut self.t.a;
            ascii::copy_target(a, mem(out)?, mem(start)?, self.cold);
            a.mov_mr64(Gpr::Rsp, COPY_TARGET, Gpr::Rdi);
            self.copy = true;
            Some(Input::Literal(Value::UNDEFINED))
        } else {
            Some(self.string?.length)
        }
    }

    fn call(
        &mut self,
        parent: Frame,
        callee: Input,
        recv: Option<Input>,
        args: &[Input],
    ) -> Option<Input> {
        let id = if recv.is_some() {
            let Call::Method(fn_id) = self.hint(callee)? else {
                return None;
            };
            fn_id
        } else {
            closure(self.t.vm, self.t.module, callee.sample()?)?
                .header
                .extra
        };
        let t = &mut self.t;
        let m = t.vm.modules.get(t.module as usize)?;
        let view = m.view();
        let meta = view.function_meta(id)?;
        if parent.depth >= 4
            || t.calls >= 8
            || meta.code_len > 512
            || meta.exc_count != 0
            || meta.num_params as usize != args.len()
            || m.funcs.get(id as usize)?.code.is_null()
        {
            return None;
        }
        let code = decode_all(view.function_code(&meta)?).ok()?;
        let method = (memory(callee)?, id);
        if !self.reuse || !self.methods.contains(&method) {
            callee.load(&mut t.a, SCR0)?;
            if self.reuse && t.proof(callee, SV_TAG_OBJECT) {
                guard_known_closure(&mut t.a, id, t.miss);
            } else {
                guard_closure(&mut t.a, id, t.miss);
            }
            self.methods.push(method);
        }
        let frame = Frame {
            id,
            callee,
            receiver: recv,
            depth: parent.depth + 1,
            slots: parent.slots + i32::from(meta.num_regs).max(args.len() as i32),
        };
        self.max_depth = self.max_depth.max(frame.depth);
        t.slots = t.slots.max(frame.slots);
        t.calls += 1;
        if meta.flags == 0 && ascii::candidate(&code) {
            let scan = ascii::select(&view, &code)?;
            return self.scan(id, &scan, args);
        }
        let limit = if self.route.is_some() { 96 } else { 48 };
        if !ordinary_frame(&meta) || code.len() > limit {
            return None;
        }
        self.path(frame, &code, args)?;
        Some(Input::Literal(Value::UNDEFINED))
    }

    // A cold branch leaves the complete outer frame intact. Only follow
    // forward edges and returns, bounding compilation at every nested call.
    fn path(&mut self, f: Frame, code: &[DecodedInst], args: &[Input]) -> Option<()> {
        use Input::Literal;
        let mut regs = [Literal(Value::UNDEFINED); 256];
        regs[..args.len()].copy_from_slice(args);
        let mut i = 0;
        while let Some(di) = code.get(i) {
            i += 1;
            let r = |index: u8| regs[index as usize];
            let jump = |pc| {
                if pc <= di.pc {
                    None
                } else {
                    code.binary_search_by_key(&pc, |d| d.pc).ok()
                }
            };
            let (dst, val) = match di.op {
                Op::RetUndef => return Some(()),
                Op::LoadThis(dst) => (dst, f.receiver?),
                Op::LoadZero(dst) => (dst, Literal(Value::from_f64(0.0))),
                Op::LoadFalse(dst) => (dst, Literal(Value::FALSE)),
                Op::LoadTrue(dst) => (dst, Literal(Value::TRUE)),
                Op::GetGlobalById { dst, atom, ic }
                    if self.route.is_some()
                        && self.view.is_none()
                        && self.store.is_none()
                        && !self.copy =>
                {
                    self.t.property(f.id, None, atom, ic)?;
                    (dst, self.t.save(None)?)
                }
                Op::JNotNullish { cond, target } if self.route?.matches(r(cond)) => {
                    i = jump(target)?;
                    continue;
                }
                Op::JTypeOf { src, tag, target } if self.route?.matches(r(src)) => {
                    if self.route?.branch(tag)? {
                        i = jump(target)?;
                    }
                    continue;
                }
                Op::JFalse { cond, target } | Op::JTrue { cond, target }
                    if self.route.is_some() =>
                {
                    let truth = self.boolean(r(cond))?;
                    if truth == matches!(di.op, Op::JTrue { .. }) {
                        i = jump(target)?;
                    }
                    continue;
                }
                Op::JStrictNeq { a, b, target } if self.route.is_some() => {
                    if self.boolean(r(a))? != self.boolean(r(b))? {
                        i = jump(target)?;
                    }
                    continue;
                }
                Op::Ge { dst, a, b } if self.route.is_some() => {
                    self.pair(r(a), r(b))?;
                    self.t.a.ucomisd(F_SCR0, F_SCR1);
                    self.t.a.jcc(Cc::B, self.cold);
                    (dst, Literal(Value::TRUE))
                }
                Op::LoadI8 { dst, imm } => (dst, Literal(Value::from_f64(imm.into()))),
                Op::LoadI32 { dst, imm } => (dst, Literal(Value::from_f64(imm.into()))),
                Op::Mov { dst, src } => (dst, r(src)),
                Op::GetUpval { dst, idx } => (dst, self.t.upval(f.callee, idx)?),
                Op::GetUpvals { dst, start, count } => {
                    for n in 0..count {
                        regs[dst.checked_add(n)? as usize] =
                            self.t.upval(f.callee, start.checked_add(n)?)?;
                    }
                    continue;
                }
                Op::LoadCell { dst, cell } => (dst, self.t.cell(r(cell))?),
                Op::GetById { dst, obj, atom, ic } => (dst, self.read(f.id, r(obj), atom, ic)?),
                Op::PutById { obj, ic, val, .. } => {
                    self.put(f.id, r(obj), ic, r(val))?;
                    continue;
                }
                Op::CallProp1 {
                    dst,
                    obj,
                    a0,
                    atom,
                    ic,
                } => {
                    let callee = self.read(f.id, r(obj), atom, ic)?;
                    if let Some(route) = self.route
                        && route.matches(r(a0))
                        && !matches!(self.hint(callee), Some(Call::Method(_)))
                        && let Some(safe) = route.safe_integer()
                    {
                        callee.load(&mut self.t.a, SCR0)?;
                        guard_native_fn(
                            &mut self.t.a,
                            BuiltinId::NumberIsSafeInteger as u32,
                            self.t.miss,
                        );
                        (dst, Literal(Value::from_bool(safe)))
                    } else {
                        (dst, self.call(f, callee, Some(r(obj)), &[r(a0)])?)
                    }
                }
                Op::CallThis1 {
                    dst,
                    callee,
                    this_r,
                    a0,
                } => (dst, self.call(f, r(callee), Some(r(this_r)), &[r(a0)])?),
                Op::CallThis2 {
                    dst,
                    callee,
                    this_r,
                    a0,
                    a1,
                } => {
                    self.data_write(r(callee), r(this_r), r(a0), r(a1))?;
                    (dst, Literal(Value::UNDEFINED))
                }
                Op::Call1 { dst, callee, a0 } => (dst, self.call(f, r(callee), None, &[r(a0)])?),
                Op::Call3 {
                    dst,
                    callee,
                    a0,
                    a1,
                    a2,
                } => (dst, self.call(f, r(callee), None, &[r(a0), r(a1), r(a2)])?),
                Op::GetLength { dst, obj } => {
                    let Scanned { source, length, .. } = self.string?;
                    if memory(r(obj))? != source {
                        return None;
                    }
                    (dst, length)
                }
                // @ref LLP 0030.003#2 — keep the exact postfix number,
                // including -0. Only the nonzero step is an addition.
                Op::IncDec { dst, old, delta: 0 } => {
                    let value = r(old);
                    value.load(&mut self.t.a, SCR0)?;
                    self.t.a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                    self.t.a.cmp_rr(SCR0, SCR1);
                    self.t.a.jcc(Cc::Ae, self.t.miss);
                    (dst, value)
                }
                Op::IncDec { dst, old, delta } => {
                    (dst, self.sum(r(old), Literal(Value::from_f64(f64::from(delta))))?)
                }
                Op::CallBuiltin {
                    dst,
                    bid: C_BID_BIGINT_STEP,
                    base,
                    argc: 2,
                } => (dst, self.sum(r(base), r(base.checked_add(1)?))?),
                Op::Add { dst, a, b } | Op::AddN { dst, a, b } => (dst, self.sum(r(a), r(b))?),
                Op::Gt { dst, a, b } => {
                    let Op::JFalse { cond, target } = code.get(i)?.op else {
                        return None;
                    };
                    if cond != dst || target <= code[i].pc {
                        return None;
                    }
                    self.pair(r(a), r(b))?;
                    self.t.a.ucomisd(F_SCR0, F_SCR1);
                    self.t.a.jcc(Cc::P, self.cold);
                    self.t.a.jcc(Cc::A, self.cold);
                    i = jump(target)?;
                    (dst, Literal(Value::FALSE))
                }
                Op::JLess { a, b, target } | Op::JLessN { a, b, target } => {
                    self.pair(r(a), r(b))?;
                    self.t.a.ucomisd(F_SCR0, F_SCR1);
                    self.t.a.jcc(Cc::P, self.cold);
                    if matches!(r(b), Literal(_)) {
                        self.t.a.jcc(Cc::Ae, self.cold);
                        i = jump(target)?;
                    } else {
                        self.t.a.jcc(Cc::B, self.cold);
                    }
                    continue;
                }
                Op::Jmp { target } | Op::Jmp32 { target } => {
                    i = jump(target)?;
                    continue;
                }
                _ => return None,
            };
            regs[dst as usize] = val;
        }
        None
    }

    fn pair(&mut self, x: Input, y: Input) -> Option<()> {
        if !self.reuse {
            return self.t.numbers(x, y);
        }
        for (src, xmm) in [(x, F_SCR0), (y, F_SCR1)] {
            if let Some(m) = memory(src)
                && self.numbers.contains(&m)
            {
                self.t.a.movsd_rm(xmm, m.0, m.1);
                continue;
            }
            src.load(&mut self.t.a, SCR0)?;
            if !matches!(src, Input::Literal(v) if v.as_f64().is_some()) {
                self.t.a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                self.t.a.cmp_rr(SCR0, SCR1);
                self.t.a.jcc(Cc::Ae, self.t.miss);
                self.numbers.push(memory(src)?);
            }
            self.t.a.movq_xmm_gpr(xmm, SCR0);
        }
        Some(())
    }

    fn sum(&mut self, a: Input, b: Input) -> Option<Input> {
        self.pair(a, b)?;
        self.t.a.addsd(F_SCR0, F_SCR1);
        self.t.a.ucomisd(F_SCR0, F_SCR0);
        self.t.a.jcc(Cc::P, self.t.miss);
        self.t.a.movq_gpr_xmm(SCR0, F_SCR0);
        let value = self.t.save(None)?;
        self.numbers.push(memory(value)?);
        Some(value)
    }

    fn checked_bits(
        a: &mut X64Asm<'_>,
        bid: u32,
        index: Input,
        value: Input,
        cold: Label,
        miss: Label,
    ) -> Option<i32> {
        // Validate both the integer offset and the value before the
        // first store. Each miss restarts before any call or effect.
        let width = match bid {
            BID_DATAVIEW_SET_UINT8 => 1,
            BID_DATAVIEW_SET_UINT16 => 2,
            BID_DATAVIEW_SET_FLOAT64 => 8,
            _ => return None,
        };
        index.load(a, SCR0)?;
        pack_number(a, SCR2, cold);
        a.sar32_imm(SCR2, 3);
        // The 32-bit shift zero-extends, so a negative offset also
        // exceeds the view length. Add width in 64 bits to avoid wrap.
        a.lea(SCR3, SCR2, width);
        a.mov_rm32(SCR1, Gpr::Rsp, 8);
        a.cmp_rr(SCR3, SCR1);
        a.jcc(Cc::A, cold);
        value.load(a, SCR0)?;
        if width == 8 {
            a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, miss);
            a.bswap64(SCR0);
        } else {
            pack_number(a, SCR3, cold);
            a.sar32_imm(SCR3, 3);
            a.mov32_rr(SCR0, SCR3);
            if width == 2 {
                a.rol16_8(SCR0);
            }
        }
        Some(width)
    }

    fn emit_store(a: &mut X64Asm<'_>, width: i32, index: Gpr, bits: Gpr) {
        match width {
            1 => a.mov_mr8_sib(SCR1, index, 1, 0, bits),
            2 => a.mov_mr16_sib(SCR1, index, 1, 0, bits),
            _ => a.mov_mr64_sib(SCR1, index, 1, 0, bits),
        }
    }

    fn commit(&mut self) -> Option<()> {
        let (bid, recv, index, value) = self.view?;
        let slot = self.store?;
        let t = &mut self.t;
        let a = &mut t.a;
        if self.max_depth != 0 {
            guard_stack_space(a, t.miss, self.max_depth, t.slots);
        }
        a.mov_ri32(SCR0, i32::from(t.calls));
        if let Some(Scanned {
            source: (base, disp),
            passes,
            ..
        }) = self.string
        {
            a.mov_rm32(SCR1, base, disp);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR1, 1, 4);
            for _ in 0..passes {
                a.add_rr(SCR0, SCR1);
            }
        }
        a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp_rr(SCR1, SCR0);
        a.jcc(Cc::Be, self.fuel);
        a.sub32_rr(SCR1, SCR0);
        a.mov_mr32(Gpr::Rsp, REMAINING, SCR1);

        // @ref LLP 0007.001#3.2 — no effects on failure, no GC or user code
        // inside the checked numeric write. The remaining stores cannot fail.
        if let Some(view) = self.checked_view
            && memory(recv) == Some(view)
            && matches!(
                bid,
                BID_DATAVIEW_SET_UINT8 | BID_DATAVIEW_SET_UINT16 | BID_DATAVIEW_SET_FLOAT64
            )
        {
            let width = Self::checked_bits(a, bid, index, value, self.cold, t.miss)?;
            if let Some((next, pos, val)) = self.second {
                // checked_bits uses only SCR0..3 and floating-point scratch.
                // Keep the first operands live until both writes are safe.
                a.mov_rr(Gpr::R8, SCR2);
                a.mov_rr(Gpr::R9, SCR0);
                let width2 = Self::checked_bits(a, next, pos, val, self.cold, t.miss)?;
                a.mov_rm64(SCR1, Gpr::Rsp, 0);
                Self::emit_store(a, width, Gpr::R8, Gpr::R9);
                Self::emit_store(a, width2, SCR2, SCR0);
            } else {
                a.mov_rm64(SCR1, Gpr::Rsp, 0);
                Self::emit_store(a, width, SCR2, SCR0);
            }
        } else {
            if self.second.is_some() {
                return None;
            }
            a.lea(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.mov_mr64(Gpr::Rsp, 0, SCR0);
            index.load(a, SCR0)?;
            a.mov_mr64(Gpr::Rsp, 8, SCR0);
            value.load(a, SCR0)?;
            a.mov_mr64(Gpr::Rsp, 16, SCR0);
            recv.load(a, Gpr::Rcx)?;
            invoke_native(a, bid, 2);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, t.miss);
        }
        if self.copy {
            let (base, disp) = self.string?.source;
            a.mov_rm32(SCR0, base, disp);
            a.mov_rm32_sib(Gpr::R9, R_CAGE, SCR0, 1, 4);
            a.lea_sib(Gpr::R8, R_CAGE, SCR0, 1, STR_INLINE_OFF_DATA as i32);
            a.mov_rm64(Gpr::Rdi, Gpr::Rsp, COPY_TARGET);
            ascii::copy_bytes(a);
        }
        a.mov_rm32(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
        a.mov_rm32(SCR1, Gpr::Rsp, PACKED);
        a.mov_mr32_sib(
            R_CAGE,
            SCR0,
            1,
            OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot.slot),
            SCR1,
        );
        a.mov_rm32(SCR1, Gpr::Rsp, REMAINING);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::run_mode;
    use super::*;

    // The only three-argument call is in the outer writer. Requiring it to
    // compile exercises the nested selector even when the helpers stay cold.
    const OUT: &str = r#"(function() {
        "use strict";
        function size(s) {
            const len = s.length;
            let n = 0, i = 0;
            while (i < len) {
                let v = s.charCodeAt(i++);
                if ((v & 0xffffff80) === 0) { n++; continue; }
                n += 2;
            }
            return n;
        }
        function copy(s, a, start) {
            const len = s.length;
            let n = start, i = 0;
            while (i < len) {
                let v = s.charCodeAt(i++);
                if ((v & 0xffffff80) === 0) { a[n++] = v; continue; }
                a[n++] = 1;
                a[n++] = 2;
            }
        }
        class Out {
            constructor() {
                this.pos = 0;
                this.bytes = new Uint8Array(64);
                this.data = new DataView(this.bytes.buffer);
            }
            reserve(n) {
                if (this.data.byteLength < this.pos + n) this.pos = 0;
            }
            prefix(n) {
                this.data.setUint8(this.pos, n);
                this.pos++;
            }
            append(s) {
                const n = size(s);
                this.reserve(n + 1);
                this.prefix(n);
                copy(s, this.bytes, this.pos);
                this.pos += n;
            }
        }
        const out = new Out(), raw = out.bytes;
        for (let i = 0; i < 17; i++) out.append("Abc");
    "#;

    #[test]
    fn postfix_preserves_negative_zero_and_coerces_once_before_a_write() {
        let source = r#"
            class Out {
                constructor() {
                    this.pos = 0;
                    this.view = new DataView(new ArrayBuffer(16));
                }
                write(x) {
                    this.view.setFloat64(this.pos,x++);
                    this.pos = x;
                }
            }
            const out = new Out();
            for(let i=0;i<20;i++)out.write(0);
            out.pos = 0;
            out.write(-0);
            if(!Object.is(out.view.getFloat64(0),-0) || out.pos!==1)throw 1;
            let calls = 0;
            out.pos = 0;
            out.write({valueOf(){++calls; out.pos=8; return -0;}});
            if(!Object.is(out.view.getFloat64(0),-0) || calls!==1 || out.pos!==1)throw 2;
            try { out.write(2n); throw 3; } catch(e) { if(!(e instanceof TypeError))throw e; }
            if(out.pos!==1)throw 4;
            print(calls,out.pos);
        "#;
        for step in [u64::MAX, 1, 7] {
            let postfix = |op| matches!(op, Op::IncDec { delta: 0, .. });
            let expected = run_mode(source, step, false, false, postfix);
            assert_eq!(expected.0, "1 1");
            for stress in [false, true] {
                assert_eq!(run_mode(source, step, true, stress, postfix), expected);
            }
        }
    }

    #[test]
    fn typed_call_reads_current_method_captures() {
        let prefix = OUT.replace(
            "append(s) {",
            r#"
            append(s) {
                if (typeof s === "string") this.write(s);
                else this.prefix(11);
            }
            write(s) {
        "#,
        );
        let src = format!(
            r#"{prefix}
            out.append("ascii");
            out.append("é");
            out.append(5);
            size = function(s) {{ print("size", s); return 1; }};
            out.append("changed");
            print(out.pos,raw.join(","));
        }})();"#
        );
        for step in [u64::MAX, 1, 23] {
            let expected = run_mode(&src, step, false, false, |_| false);
            let got = run_mode(&src, step, true, false, |op| {
                matches!(op, Op::JTypeOf { .. })
            });
            assert_eq!(got, expected);
        }
    }

    fn compare(tail: &str) {
        compare_with(OUT, tail);
    }

    fn compare_with(prefix: &str, tail: &str) {
        let src = format!("{prefix}{tail}\n print(out.pos, raw.join(',')); }})();");
        for step in [u64::MAX, 1, 7, 23] {
            let expected = run_mode(&src, step, false, false, |_| false);
            for stress in [true, false] {
                let got = run_mode(&src, step, true, stress, |op| {
                    matches!(op, Op::Call3 { .. })
                });
                assert_eq!(got, expected);
            }
        }
    }

    #[test]
    fn cursor_writes_preserve_fuel_and_subarray_bounds() {
        compare(
            r#"
            out.append("");
            out.append("Å");
            out.bytes = raw.subarray(5, 15);
            out.append("1234");
            out.bytes = raw;
            out.data = new DataView(raw.buffer, 15, 17);
            out.append("xyz");
            out.pos = -1;
            try { out.append("!"); } catch (e) { print(e instanceof RangeError); }
        "#,
        )
    }

    #[test]
    fn cursor_writes_resume_before_getters_and_replaced_copies() {
        compare(
            r#"
            const write = copy;
            copy = function(s,a,start) {
                print(out.pos, a[start-1]);
                write(s,a,start);
            };
            out.append("changed");
            copy = write;
            Object.defineProperty(out, "bytes", { get() {
                print(out.pos, raw[out.pos-1]);
                throw 71;
            }});
            try { out.append("throw"); } catch (e) { print(e); }
        "#,
        )
    }

    #[test]
    fn repeated_writer_checks_distinguish_character_methods() {
        let src = OUT
            .replace(
                "function copy(",
                "String.prototype.unit = String.prototype.charCodeAt; function copy(",
            )
            .replace(
                "this.data.setUint8(",
                "this.reserve(1); this.data.setUint8(",
            );
        let (before, after) = src.split_once("function copy(").unwrap();
        let changed = after.replace("s.charCodeAt(", "s.unit(");
        compare_with(
            &format!("{before}function copy({changed}"),
            r#"
            String.prototype.unit = function(i) { return 49 + i; };
            out.append("Zzz");
            Out.prototype.reserve = function(n) { this.pos += n; print(this.pos); };
            out.append("abc");
        "#,
        )
    }

    #[test]
    fn writer_length_checks_follow_the_getter_and_view_identity() {
        compare(
            r#"
            out.append("ok");
            Object.defineProperty(DataView.prototype, "byteLength", {
                get() { print("length", out.pos); return 0; }
            });
            out.append("new");
        "#,
        );
        let other = OUT
            .replace(
                "this.data = new DataView(this.bytes.buffer);",
                "this.data = new DataView(this.bytes.buffer); this.alt = new DataView(this.bytes.buffer, 2);",
            )
            .replace("this.data.setUint8(", "this.alt.setUint8(");
        compare_with(
            &other,
            r#"
            out.append("x");
            out.alt = new DataView(raw.buffer, 5, 1);
            try { out.append("y"); } catch (e) { print(e instanceof RangeError); }
        "#,
        );
    }

    #[test]
    fn checked_writes_use_the_full_width_and_big_endian_bytes() {
        for method in ["setUint16", "setFloat64"] {
            let src = OUT
                .replace("setUint8", method)
                .replace("this.pos++;", "this.pos += 8;")
                .replace("n + 1", "n + 8");
            compare_with(
                &src,
                r#"
                out.data = new DataView(raw.buffer, 3, 60);
                out.append("a");
                out.pos = 59;
                try { out.prefix(-1); } catch (e) { print(e instanceof RangeError); }
                out.pos = 0;
                out.prefix(-1);
                out.prefix(-0);
                out.prefix(1.25);
            "#,
            );
        }
    }

    #[test]
    fn cursor_writes_replay_when_a_late_store_would_throw() {
        compare(
            r#"
            out.append("one");
            Object.freeze(out);
            try { out.append("no"); } catch (e) { print(e instanceof TypeError); }
        "#,
        )
    }
}
