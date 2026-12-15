//! @ref LLP 0032.003#2.3 — guarded search calls with a cursor update.
use super::*;

mod alternate;

#[cfg(test)]
thread_local! {
    pub(super) static COLLECTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

const ADDRESS: i32 = 0;
const PACKED: i32 = 8;
const SCRATCH: i32 = 16;
const LIMIT: i32 = 256;

pub(super) fn candidate(meta: &FunctionMeta, code: &[DecodedInst]) -> bool {
    ordinary_frame(meta)
        && meta.num_params == 2
        && (14..=96).contains(&code.len())
        && matches!(code[0].op, Op::LoadThis(_))
        && matches!(code[code.len() - 2].op, Op::PutById { .. })
        && matches!(code[code.len() - 1].op, Op::Ret(_))
        && code
            .iter()
            .any(|d| matches!(d.op, Op::Call { argc: 3, .. }))
        && std::env::var_os("IBEX_JIT_NO_SEARCH_CALLER").is_none()
}

pub(super) fn forwarder(meta: &FunctionMeta, code: &[DecodedInst]) -> bool {
    ordinary_frame(meta)
        && meta.num_params == 2
        && (5..=24).contains(&code.len())
        && matches!(code[0].op, Op::LoadThis(_))
        && matches!(code[1].op, Op::GetById { .. })
        && matches!(code[2].op, Op::JFalse { .. })
        && std::env::var_os("IBEX_JIT_NO_SEARCH_FORWARD").is_none()
}

#[derive(Clone, Copy)]
struct Forward {
    sample: ibex_value::Value,
    target: Location,
    slots: i32,
}

pub(super) struct Inputs {
    pub(super) lookup: u32,
    pub(super) receiver: Location,
    pub(super) args: [Location; 3],
    pub(super) calls: i32,
}

// Trace values name immutable inputs or fresh stack slots. No call may
// run guest code or collect, and only the hit may perform a store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Dead,
    Upval(u8),
    Boolean(Location),
    Slot(Location),
    Method(Location, u32),
    Const(u64),
    Result,
}

impl Input {
    fn slot(self) -> Option<Location> {
        match self {
            Self::Slot(s) | Self::Boolean(s) | Self::Method(s, _) => Some(s),
            _ => None,
        }
    }
    fn load(self, a: &mut X64Asm<'_>, out: Gpr) -> Option<()> {
        if let Self::Const(k) = self {
            a.mov_ri64(out, k);
        } else {
            let (base, disp) = self.slot()?;
            a.mov_rm64(out, base, disp);
        }
        Some(())
    }
}

struct Trace<'v, 'a> {
    vm: &'v Vm,
    module: u32,
    a: X64Asm<'a>,
    miss: Label,
    cold: Label,
    deopt: Label,
    finish: Label,
    exits: usize,
    next: i32,
    calls: i32,
    slots: i32,
    depth: i32,
    search: Option<(Search, CountHit, Inputs)>,
    store_key: Option<u16>,
    done: bool,
    reads: Vec<(Input, u16, Input)>,
    forward: Option<Forward>,
}

#[derive(Clone, Copy)]
struct Frame {
    id: u32,
    this: Input,
    fun: Location,
    depth: i32,
    slots: i32,
}

pub(super) fn trace(
    b: &mut Baseline<'_>,
    id: u32,
    code: &[DecodedInst],
    direct: bool,
) -> Option<(Search, CountHit, Inputs)> {
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let cold = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    let mut t = Trace {
        vm: b.vm,
        module: b.module,
        a: X64Asm::new(&mut b.buf),
        miss,
        cold,
        deopt: b.deopt,
        finish: b.done,
        exits: 2,
        next: SCRATCH,
        calls: 0,
        depth: 0,
        slots: 0,
        search: None,
        store_key: None,
        done: false,
        reads: Vec::new(),
        forward: None,
    };
    t.a.sub_ri32(Gpr::Rsp, LIMIT);
    let f = Frame {
        id,
        this: Input::Slot(THIS),
        fun: (R_FP, FP_OFF_CLOSURE as i32),
        depth: 0,
        slots: 0,
    };
    let args = [Input::Slot((REGS, 0)), Input::Slot((REGS, 8))];
    let result = if direct {
        t.path(f, code, &args)?
    } else {
        t.forward(f, code, &args)?
    };
    if result != Input::Result || !t.done {
        return None;
    }
    guard_stack_space(
        &mut t.a,
        miss,
        t.depth + i32::from(t.forward.is_some()),
        t.slots,
    );
    b.exits += t.exits;
    t.search
}

pub(super) fn commit(a: &mut X64Asm<'_>) {
    a.mov_rm64(SCR1, Gpr::Rsp, ADDRESS);
    a.mov_rm32(SCR3, Gpr::Rsp, PACKED);
    a.mov_mr32(SCR1, 0, SCR3);
}

impl Trace<'_, '_> {
    // @ref LLP 0032.003#2.3 — the forwarding arm has only a field test
    // and a tail method call. Keep both arguments in their original slots.
    fn forward(&mut self, f: Frame, code: &[DecodedInst], args: &[Input]) -> Option<Input> {
        use Op::*;
        let LoadThis(this) = code[0].op else {
            return None;
        };
        let GetById {
            dst: flag,
            obj,
            atom,
            ic,
        } = code[1].op
        else {
            return None;
        };
        let JFalse { cond, target } = code[2].op else {
            return None;
        };
        let at = code.binary_search_by_key(&target, |d| d.pc).ok()?;
        let [call, ret, ..] = &code[at..] else {
            return None;
        };
        let CallProp2 {
            dst,
            obj: recv,
            atom: key,
            ic: method,
            a0: 0,
            a1: 1,
        } = call.op
        else {
            return None;
        };
        if this < 2
            || flag < 2
            || flag == this
            || this != obj
            || cond != flag
            || recv != this
            || ret.op != Ret(dst)
            || at < 3
        {
            return None;
        }
        let m = self.vm.modules.get(self.module as usize)?;
        let view = m.view();
        let hint = ObjectSlot::hint(self.vm, self.module, f.id, method);
        let IcHint::ProtoJsMethod {
            fn_id: id,
            proto_hops: 1,
            ..
        } = hint?
        else {
            return None;
        };
        let meta = view.function_meta(id)?;
        if meta.code_len > 512 || m.funcs.get(id as usize)?.code.is_null() {
            return None;
        }
        let bytes = view.function_code(&meta)?;
        let body = decode_all(bytes).ok()?;
        if !candidate(&meta, &body)
            || !ibex_bc::decode::distinct_inline_caches(bytes, &body)
            || !ibex_bc::decode::distinct_inline_caches(
                view.function_code(&view.function_meta(f.id)?)?,
                code,
            )
        {
            return None;
        }
        let holder = m
            .ics_storage
            .get(f.id as usize)?
            .get(method as usize)?
            .entries[0]
            .aux_u32;
        let sample = forward::sample_closure(self.vm, hint, holder)?;
        let test = self.read(f.id, f.this, atom, ic)?;
        test.load(&mut self.a, SCR0)?;
        self.a.mov_ri64(SCR1, VAL_ETAG_FALSE);
        self.a.cmp_rr(SCR0, SCR1);
        self.a.jcc(Cc::Ne, self.cold);
        let fun = self.read(f.id, f.this, key, method)?;
        fun.load(&mut self.a, SCR0)?;
        guard_closure(&mut self.a, id, self.miss);
        let slots = i32::from(meta.num_regs).max(2);
        let target = fun.slot()?;
        self.forward = Some(Forward {
            sample,
            target,
            slots,
        });
        self.calls = 1;
        self.path(
            Frame {
                id,
                fun: target,
                slots,
                ..f
            },
            &body,
            args,
        )
    }

    fn save(&mut self) -> Option<Input> {
        if self.next >= LIMIT {
            return None;
        }
        self.a.mov_mr64(Gpr::Rsp, self.next, SCR0);
        let x = Input::Slot((Gpr::Rsp, self.next));
        self.next += 8;
        Some(x)
    }

    fn read(&mut self, id: u32, obj: Input, atom: u16, ic: u8) -> Option<Input> {
        // After the hit, only a read of the cursor itself can precede
        // the cursor write. Validate that slot when checking the write.
        if self.search.is_some()
            && (obj != Input::Slot(THIS) || self.store_key.replace(atom).is_some())
        {
            return None;
        }
        if let Some((_, _, prior)) = self
            .reads
            .iter()
            .find(|(o, key, _)| *o == obj && *key == atom)
        {
            return Some(*prior);
        }
        let m = self.vm.modules.get(self.module as usize)?;
        let pic = m.ics_storage.get(id as usize)?.get(ic as usize)?;
        let hint = classify_live_pic(
            self.vm,
            pic,
            self.vm.shapes.proto_epoch & 0x00ff_ffff,
            self.vm.shapes.proto_mutation_epoch,
        );
        if let Some(slot) = ObjectSlot::own(self.vm, self.module, id, ic) {
            obj.load(&mut self.a, SCR0)?;
            slot.read_value(&mut self.a, self.miss);
        } else if self.forward.is_some()
            && obj == Input::Slot(THIS)
            && matches!(hint, Some(IcHint::MonoOwnOverflow { .. }))
        {
            // The same layout proof used for the cursor store also
            // covers reads from the forwarded receiver's overflow array.
            byte::write_address(&mut self.a, self.vm, self.module, id, atom, ic, self.miss)?;
            self.a.mov_rm32(SCR0, SCR0, 0);
            call_vm_stub(&mut self.a, JitStubId::UnpackSv, SCR1);
        } else if let Some(IcHint::ProtoJsMethod {
            recv_shape_id,
            proto_mutation_epoch,
            holder_slot,
            holder_is_overflow,
            proto_hops: 1,
            ..
        }) = hint
            && std::env::var_os("IBEX_JIT_NO_SEARCH_METHOD").is_none()
        {
            obj.load(&mut self.a, SCR0)?;
            crate::arch::x86_64_method::guard_method_slot(
                &mut self.a,
                self.miss,
                recv_shape_id,
                proto_mutation_epoch,
                holder_slot,
                holder_is_overflow,
                false,
            );
            self.a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            self.a.or_rr(SCR0, SCR1);
        } else {
            obj.load(&mut self.a, Gpr::Rdx)?;
            data_property(&mut self.a, id, atom, ic, false, self.miss)?;
        }
        let mut val = self.save()?;
        if let Some(IcHint::ProtoJsMethod { fn_id, .. }) = hint {
            val = Input::Method(val.slot()?, fn_id);
        }
        self.reads.push((obj, atom, val));
        Some(val)
    }

    fn call(&mut self, frame: Frame, callee: Input, this: Input, args: &[Input]) -> Option<Input> {
        let Input::Method(fun, id) = callee else {
            return None;
        };
        if self.search.is_some() || frame.depth >= 3 || self.calls >= 8 {
            return None;
        }
        let m = self.vm.modules.get(self.module as usize)?;
        let view = m.view();
        let meta = view.function_meta(id)?;
        if !ordinary_frame(&meta)
            || meta.num_params as usize != args.len()
            || meta.code_len > 256
            || m.funcs.get(id as usize)?.code.is_null()
        {
            return None;
        }
        let code = decode_all(view.function_code(&meta)?).ok()?;
        let child = Frame {
            id,
            this,
            fun,
            depth: frame.depth + 1,
            slots: frame.slots + i32::from(meta.num_regs).max(args.len() as i32),
        };
        self.depth = self.depth.max(child.depth);
        self.slots = self.slots.max(child.slots);
        self.calls += 1;
        callee.load(&mut self.a, SCR0)?;
        guard_closure(&mut self.a, id, self.miss);
        if let [a, b, c] = args {
            if frame.depth != 0 {
                return None;
            }
            let (search, wrapper) = counted(self.vm, self.module, id, &meta, &code)?;
            self.slots = self.slots.max(child.slots + i32::from(wrapper.regs));
            self.depth = self.depth.max(child.depth + 1);
            // The caller can compute its cursor before the search only
            // when the hit counter must belong to a different object.
            this.load(&mut self.a, SCR0)?;
            self.a.mov_rm64(SCR1, THIS.0, THIS.1);
            self.a.cmp_rr(SCR0, SCR1);
            self.a.jcc(Cc::E, self.miss);
            let inputs = Inputs {
                lookup: id,
                receiver: this.slot()?,
                args: [a.slot()?, b.slot()?, c.slot()?],
                calls: self.calls,
            };
            self.search = Some((search, wrapper, inputs));
            return Some(Input::Result);
        }
        if code.len() > 24 {
            return None;
        }
        self.path(child, &code, args)
    }

    fn pair(&mut self, x: Input, y: Input) -> Option<()> {
        let a = &mut self.a;
        a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
        for (src, xmm) in [(x, F_SCR0), (y, F_SCR1)] {
            src.load(a, SCR0)?;
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, self.miss);
            a.movq_xmm_gpr(xmm, SCR0);
        }
        Some(())
    }

    // A false predicate resumes the other arm with the costs and values
    // of just the pure prefix. Decline a parallel move between VM registers.
    fn false_exit(
        &mut self,
        id: u32,
        inputs: &[Input],
        code: &[DecodedInst],
        start: usize,
    ) -> Option<()> {
        if self.search.is_some() || self.calls == 0 {
            return None;
        }
        let pc = code[start].pc;
        let alternate = alternate::select(self, id, inputs, code, start);
        let a = &mut self.a;
        if let Some(fwd) = self.forward {
            // No child frame exists to resume. Keep even the predicate debit
            // provisional, so any miss can replay the untouched wrapper.
            let side = a.buf.new_label();
            a.jcc(Cc::E, side);
            a.buf.set_section(Section::Far);
            a.buf.bind(side);
            guard_stack_space(a, self.miss, self.depth + 1, self.slots);
            alternate?.emit(
                a,
                self.vm,
                self.module,
                id,
                self.cold,
                Some((fwd, self.calls)),
            )?;
            a.jmp(self.finish);
            a.buf.set_section(Section::Hot);
            return Some(());
        }
        self.exits += 1;
        let exit = Baseline::exit_with_reason(a.buf, pc, self.deopt, JIT_EXIT_REASON_COLD_OP);
        let side = a.buf.new_label();
        a.jcc(Cc::E, side);
        a.buf.set_section(Section::Far);
        a.buf.bind(side);
        guard_stack_space(a, self.miss, self.depth, self.slots);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_ri(SCR0, self.calls);
        a.jcc(Cc::Be, self.cold);
        a.sub_ri32(SCR0, self.calls);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        for (i, &input) in inputs.iter().enumerate() {
            let at = offset(i as u8);
            match input {
                Input::Dead => continue,
                Input::Slot((REGS, p)) if p == at => continue,
                Input::Slot((REGS, _)) => return None,
                Input::Upval(index) => {
                    load_small_upval(a, index, None);
                    call_vm_stub(a, JitStubId::UnpackSv, SCR1);
                }
                _ => input.load(a, SCR0)?,
            }
            a.mov_mr64(REGS, at, SCR0);
        }
        if let Some(plan) = alternate {
            plan.emit(a, self.vm, self.module, id, exit, None)?;
            #[cfg(test)]
            COLLECTED.set(true);
            a.jmp(self.finish);
        } else {
            a.jmp(exit);
        }
        a.buf.set_section(Section::Hot);
        Some(())
    }

    fn path(&mut self, f: Frame, code: &[DecodedInst], args: &[Input]) -> Option<Input> {
        use Op::*;
        let mut regs = [Input::Dead; 256];
        regs[..args.len()].copy_from_slice(args);
        let mut i = 0;
        while let Some(d) = code.get(i) {
            i += 1;
            let at = |n: u8| regs[n as usize];
            let jump = |pc: usize| {
                if pc <= d.pc {
                    None
                } else {
                    code.binary_search_by_key(&pc, |d| d.pc).ok()
                }
            };
            if self.done && !matches!(d.op, Ret(_)) {
                return None;
            }
            let (dst, val) = match d.op {
                Ret(r) => return Some(at(r)),
                LoadThis(r) => (r, f.this),
                Mov { dst, src } => (dst, at(src)),
                LoadZero(r) => (r, Input::Const(0)),
                LoadI8 { dst, imm } => (dst, Input::Const(f64::from(imm).to_bits())),
                GetUpvals { dst, count, start } if f.depth == 0 => {
                    for j in 0..count {
                        regs[dst.checked_add(j)? as usize] = Input::Upval(start.checked_add(j)?);
                    }
                    continue;
                }
                GetUpval { dst, idx } => {
                    let inline = Inline {
                        miss: self.miss,
                        closure: f.fun,
                        numeric: false,
                    };
                    load_small_upval(&mut self.a, idx, Some(inline));
                    call_vm_stub(&mut self.a, JitStubId::UnpackSv, SCR1);
                    (dst, self.save()?)
                }
                LoadCell { dst, cell } if self.search.is_none() => {
                    at(cell).load(&mut self.a, SCR0)?;
                    forward::load_cell(&mut self.a, self.miss);
                    (dst, self.save()?)
                }
                GetById { dst, obj, ic, atom } => (dst, self.read(f.id, at(obj), atom, ic)?),
                GetLength { dst, obj } => {
                    at(obj).load(&mut self.a, SCR0)?;
                    let getter = byte::join::getter(
                        &mut self.a,
                        self.vm,
                        self.module,
                        f.id,
                        &code[i..],
                        self.miss,
                    )?;
                    let callee = Input::Method(self.save()?.slot()?, getter);
                    (dst, self.call(f, callee, at(obj), &[])?)
                }
                GetByVal { dst, obj, key } if self.search.is_none() => {
                    let val = at(obj).slot()?;
                    let k = at(key).slot()?;
                    if val.0 != Gpr::Rsp || k.0 != val.0 {
                        return None;
                    }
                    leaf::compact_index(
                        &mut self.a,
                        val.0,
                        (val.1 / 8) as u8,
                        (k.1 / 8) as u8,
                        self.miss,
                    );
                    (dst, self.save()?)
                }
                Add { dst, a, b } => {
                    self.pair(at(a), at(b))?;
                    self.a.addsd(F_SCR0, F_SCR1);
                    self.a.ucomisd(F_SCR0, F_SCR0);
                    self.a.jcc(Cc::P, self.miss);
                    self.a.movq_gpr_xmm(SCR0, F_SCR0);
                    (dst, self.save()?)
                }
                Gt { dst, a, b } | Le { dst, a, b } => {
                    self.pair(at(a), at(b))?;
                    self.a.ucomisd(F_SCR0, F_SCR1);
                    self.a.jcc(Cc::P, self.miss);
                    let positive = f.depth != 0;
                    let gt = matches!(d.op, Gt { .. });
                    self.a
                        .jcc(if positive == gt { Cc::Be } else { Cc::A }, self.cold);
                    (
                        dst,
                        Input::Const(if positive {
                            VAL_ETAG_TRUE
                        } else {
                            VAL_ETAG_FALSE
                        }),
                    )
                }
                StrictEq { dst, a, b } => {
                    at(a).load(&mut self.a, SCR0)?;
                    at(b).load(&mut self.a, SCR1)?;
                    call_vm_stub(&mut self.a, JitStubId::StrictEq, Gpr::Rdi);
                    self.a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                    self.a.or_rr(SCR0, SCR1);
                    (dst, Input::Boolean(self.save()?.slot()?))
                }
                JFalse { cond, target }
                    if f.depth == 0 && matches!(at(cond), Input::Boolean(_)) =>
                {
                    let alternate = jump(target)?;
                    at(cond).load(&mut self.a, SCR0)?;
                    self.a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                    self.a.cmp_rr(SCR0, SCR1);
                    self.false_exit(f.id, &regs, code, alternate)?;
                    continue;
                }
                JFalse { cond, target } | JTrue { cond, target } => {
                    let Input::Const(v) = at(cond) else {
                        return None;
                    };
                    if ![VAL_ETAG_TRUE, VAL_ETAG_FALSE].contains(&v) {
                        return None;
                    }
                    if (v == VAL_ETAG_TRUE) == matches!(d.op, JTrue { .. }) {
                        i = jump(target)?;
                    }
                    continue;
                }
                JLess { a, b, target } => {
                    self.pair(at(a), at(b))?;
                    self.a.ucomisd(F_SCR0, F_SCR1);
                    // Follow a true predicate in a nested method (e.g. 0 < length)
                    // and a false bounds check in the outer caller. Replay NaN.
                    if f.depth != 0 {
                        self.a.jcc(Cc::P, self.cold);
                        self.a.jcc(Cc::Ae, self.cold);
                        i = jump(target)?;
                    } else {
                        self.a.jcc(Cc::B, self.cold);
                    }
                    continue;
                }
                Jmp { target } | Jmp32 { target } => {
                    i = jump(target)?;
                    continue;
                }
                JNullish { cond, .. } => {
                    at(cond).load(&mut self.a, SCR0)?;
                    forward::untag_object(&mut self.a, self.miss);
                    continue;
                }
                CallProp0 { dst, obj, atom, ic } => {
                    let callee = self.read(f.id, at(obj), atom, ic)?;
                    (dst, self.call(f, callee, at(obj), &[])?)
                }
                Call { dst, base, argc } if argc == 1 || argc == 3 => {
                    let s = base as usize;
                    (
                        dst,
                        self.call(
                            f,
                            at(base),
                            at(base.checked_add(1)?),
                            regs.get(s + 2..s + 2 + argc as usize)?,
                        )?,
                    )
                }
                PutById { obj, val, atom, ic }
                    if f.depth == 0
                        && at(obj) == Input::Slot(THIS)
                        && self.store_key == Some(atom) =>
                {
                    byte::write_address(
                        &mut self.a,
                        self.vm,
                        self.module,
                        f.id,
                        atom,
                        ic,
                        self.miss,
                    )?;
                    self.a.mov_mr64(Gpr::Rsp, ADDRESS, SCR0);
                    at(val).load(&mut self.a, SCR0)?;
                    crate::arch::x86_64_vm_stubs::pack_number(&mut self.a, SCR2, self.miss);
                    self.a.mov_mr32(Gpr::Rsp, PACKED, SCR2);
                    self.done = true;
                    continue;
                }
                _ => return None,
            };
            if val == Input::Dead {
                return None;
            }
            regs[dst as usize] = val;
        }
        None
    }
}
