//! Guarded own-property, constant index, and membership reads.
//! @ref LLP 0032.002#2.4 — check live storage and methods before bypassing a read.
use super::forward::{ObjectSlot, untag_object};
use super::*;

// The receiver is in RDX. Only accept a data hit. A getter (status 2)
// must resume in dispatch before user code is invoked.
pub(super) fn data_property(
    a: &mut X64Asm<'_>,
    id: u32,
    atom: u16,
    ic: u8,
    global: bool,
    miss: Label,
) -> Option<()> {
    probe_property(a, id, atom, ic)?;
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    if global {
        for bad in [VAL_ETAG_UNDEFINED, VAL_ETAG_EMPTY] {
            a.mov_ri64(SCR1, bad);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::E, miss);
        }
    }
    Some(())
}

// A status of two supplies a getter closure without invoking it.
pub(super) fn probe_property(a: &mut X64Asm<'_>, id: u32, atom: u16, ic: u8) -> Option<()> {
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.mov_ri32(Gpr::Rcx, i32::from(atom));
    a.mov_rm64(Gpr::R8, R_VM, VM_OFF_FUNCS as i32);
    a.mov_rm64(
        Gpr::R8,
        Gpr::R8,
        i32::try_from(id as usize * SIZE_FUNC_EXEC_META + FM_OFF_ICS).ok()?,
    );
    a.add_ri32(Gpr::R8, i32::from(ic) * SIZE_PIC4 as i32);
    a.lea(Gpr::R9, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR0, SCR0, JitHelperId::CompactGetById as i32 * 8);
    a.call_r(SCR0);
    Some(())
}

pub(super) enum FieldLoad {
    Static(ObjectSlot),
    Data(ObjectSlot),
    Poly(crate::hir::InlineSlots),
}

impl FieldLoad {
    pub(super) fn select(
        vm: &Vm,
        module: u32,
        id: u32,
        ic: u8,
        atom: u16,
        static_method: bool,
    ) -> Option<Self> {
        if let Some(slot) = ObjectSlot::own(vm, module, id, ic) {
            return Some(if static_method {
                Self::Static(slot)
            } else {
                Self::Data(slot)
            });
        }
        if static_method {
            return None;
        }
        inline_fields(vm, module, id, ic, atom).map(Self::Poly)
    }

    pub(super) fn emit(self, a: &mut X64Asm<'_>, compact: Label) {
        match self {
            Self::Static(slot) => slot.static_method(a, compact),
            Self::Data(slot) => slot.read_value(a, compact),
            Self::Poly(slots) => {
                #[cfg(test)]
                WALK_FIELDS.set(true);
                X64Emitter::read_inline_slots(a, slots, None, false, compact);
                a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
                a.jcc(Cc::E, compact);
                call_vm_stub(a, JitStubId::UnpackSv, SCR1);
            }
        }
    }
}

// @ref LLP 0032.003#2.3 — only consider ordinary inline data hits.
// Other shapes, inherited properties and getters use the original probe.
fn inline_fields(
    vm: &Vm,
    module: u32,
    id: u32,
    ic: u8,
    atom: u16,
) -> Option<crate::hir::InlineSlots> {
    let m = vm.modules.get(module as usize)?;
    let pic = m.ics_storage.get(id as usize)?.get(ic as usize)?;
    if pic.entries[1].shape_id == 0 || std::env::var_os("IBEX_JIT_NO_WALK_FIELDS").is_some() {
        return None;
    }
    let key = *m.mod_str_atoms.get(atom as usize)?;
    if key == u32::MAX {
        return None;
    }
    let mut hints = crate::hir::InlineSlots::default();
    let mut n = 0;
    for e in &pic.entries {
        if e.shape_id != 0
            && e.shape_id < 0x8000_0000
            && e.kind_epoch & 255 == C_PIC_OWN_INLINE
            && e.slot < 512
            && vm.shapes.is_valid_id(e.shape_id)
            && !vm.shapes.is_dict(e.shape_id)
            && let Some(prop) = vm.shapes.lookup(e.shape_id, key)
            && prop.slot == e.slot
            && prop.attrs & ibex_vm::shape::PROP_ACCESSOR == 0
        {
            hints.0[n] = (e.shape_id, e.slot as u16);
            n += 1;
        }
    }
    hints.0[..n].sort_unstable();
    (n >= 2 && !hints.0[..n].windows(2).any(|p| p[0].0 == p[1].0)).then_some(hints)
}

pub(super) fn unpack_pointer(a: &mut X64Asm<'_>, unpack: Label) {
    let pointer = a.buf.new_label();
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.mov_ri64(SCR2, VAL_PTAG_OBJECT);
    a.jcc(Cc::E, pointer);
    a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
    a.jcc(Cc::Ne, unpack);
    a.and32_ri(SCR0, !SV_TAG_MASK);
    a.mov_ri64(SCR2, VAL_PTAG_STRING);
    a.buf.bind(pointer);
    a.or_rr(SCR0, SCR2); // A tagged pointer also clears ZF on success.
}

pub(super) fn indexed_read(a: &mut X64Asm<'_>, regs: Gpr, obj: u8, op: Op) {
    if let Op::GetByIdx { idx, .. } = op
        && std::env::var_os("IBEX_JIT_NO_CONSTANT_INDEX").is_none()
    {
        let slow = a.buf.new_label();
        let done = a.buf.new_label();
        // @ref LLP 0032.002#2.4 — read the live array, including its logical
        // length, on every access. The general stub handles all other receivers.
        a.mov_rm64(SCR0, regs, offset(obj));
        untag_object(a, slow);
        region::constant_small_value(a, idx, slow);
        let unpack = a.buf.new_label();
        unpack_pointer(a, unpack);
        a.buf.bind(done);
        a.buf.set_section(Section::Far);
        a.buf.bind(unpack);
        call_vm_stub(a, JitStubId::UnpackSv, SCR1);
        a.mov_ri32(SCR1, 1);
        a.test32_rr(SCR1, SCR1);
        a.jmp(done);
        a.buf.bind(slow);
        indexed_stub(a, regs, obj, op);
        a.jmp(done);
        a.buf.set_section(Section::Hot);
    } else {
        indexed_stub(a, regs, obj, op);
    }
}

fn indexed_stub(a: &mut X64Asm<'_>, regs: Gpr, obj: u8, op: Op) {
    a.mov_rm64(SCR0, regs, offset(obj));
    match op {
        Op::GetByVal { key, .. } => a.mov_rm64(SCR1, regs, offset(key)),
        Op::GetByIdx { idx, .. } => a.mov_ri64(SCR1, f64::from(idx).to_bits()),
        _ => unreachable!(),
    }
    call_vm_stub(a, JitStubId::GetByVal, Gpr::Rdi);
    a.test32_rr(SCR1, SCR1);
}

// @ref LLP 0032.002#2.4 — a conditional own-property read can replay at entry.
pub(super) fn conditional_read(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let (probe, args) = conditional_probe(vm, module, id, code)?;
    let mut b = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let cold = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    b.exits += 2;
    let mut a = X64Asm::new(&mut b.buf);
    probe.emit(&mut a, args, miss, cold, None);
    b.finish(id)
}

// @ref LLP 0032.002#2.4 — a membership hit can bypass the mutation arm
// of a short function. A negative result resumes after the test.
pub(super) fn membership_return(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let (probe, args) = membership_probe(vm, module, id, code)?;
    let mut b = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, code[0].pc, b.deopt);
    let cold = Baseline::exit_with_reason(&mut b.buf, code[0].pc, b.deopt, JIT_EXIT_REASON_COLD_OP);
    let resume =
        Baseline::exit_with_reason(&mut b.buf, code[2].pc, b.deopt, JIT_EXIT_REASON_COLD_OP);
    b.exits += 3;
    let mut a = X64Asm::new(&mut b.buf);
    probe.emit(&mut a, args, miss, cold, Some(resume));
    b.finish(id)
}

// @ref LLP 0032.003#2.3 — the caller can reuse these checks with its
// argument registers. A failed inlined probe resumes at the original call.
pub(super) enum Probe {
    Own {
        ctor: ObjectSlot,
        proto: ObjectSlot,
        method: ObjectSlot,
        call: ObjectSlot,
    },
    Member {
        dst: u8,
        epoch: u32,
    },
}

pub(super) fn pair_probe(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<Probe> {
    if vm
        .modules
        .get(module as usize)?
        .view()
        .function_meta(id)?
        .num_params
        != 2
    {
        return None;
    }
    let (probe, args) = conditional_probe(vm, module, id, code)
        .or_else(|| membership_probe(vm, module, id, code))?;
    (args == [0, 1]).then_some(probe)
}

fn conditional_probe(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
) -> Option<(Probe, [u8; 2])> {
    let [global, proto, has, call, test, read, jump, undef, ret] = code else {
        return None;
    };
    let Op::GetGlobalById {
        dst: ctor,
        ic: global_ic,
        ..
    } = global.op
    else {
        return None;
    };
    let property = |op, receiver| match op {
        Op::GetById { obj, dst, ic, .. } if obj == receiver => Some((dst, ic)),
        _ => None,
    };
    let (prototype, proto_ic) = property(proto.op, ctor)?;
    let (method, method_ic) = property(has.op, prototype)?;
    let Op::CallProp2 {
        obj: callee,
        a0: obj,
        a1: key,
        dst,
        ic,
        ..
    } = call.op
    else {
        return None;
    };
    let Op::Ret(result) = ret.op else { return None };
    // Read the original inputs directly without ever publishing temporary values.
    if callee != method
        || [ctor, prototype, method, dst]
            .iter()
            .any(|r| *r == obj || *r == key)
        || !matches!(test.op, Op::JFalse { cond, target } if cond == dst && target == undef.pc)
        || !matches!(read.op, Op::GetByVal { dst, obj: o, key: k } if (dst, o, k) == (result, obj, key))
        || jump.op != (Op::Jmp { target: ret.pc })
        || undef.op != Op::LoadUndef(result)
        || std::env::var_os("IBEX_JIT_NO_OWN_CONDITION").is_some()
    {
        return None;
    }

    Some((
        Probe::Own {
            ctor: ObjectSlot::own(vm, module, id, global_ic)?,
            proto: ObjectSlot::own(vm, module, id, proto_ic)?,
            method: ObjectSlot::own(vm, module, id, method_ic)?,
            call: ObjectSlot::prototype(vm, module, id, ic, BuiltinId::FunctionCall)?,
        },
        [obj, key],
    ))
}

fn membership_probe(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
) -> Option<(Probe, [u8; 2])> {
    let [call, test, _, .., ret] = code else {
        return None;
    };
    let Op::CallProp1 {
        obj, dst, ic, a0, ..
    } = call.op
    else {
        return None;
    };
    if ret.op != Op::RetUndef
        || !matches!(test.op, Op::JTrue { cond, target } if cond == dst && target == ret.pc)
        || std::env::var_os("IBEX_JIT_NO_MEMBERSHIP_RETURN").is_some()
    {
        return None;
    }
    let cache = vm
        .modules
        .get(module as usize)?
        .ics_storage
        .get(id as usize)?
        .get(ic as usize)?;
    let entry = cache.entries[0];
    if entry.shape_id != C_SYNTH_SHAPE_ARRAY || entry.aux_u32 != vm.state.array_proto.raw() {
        return None;
    }
    let IcHint::ProtoMethod {
        builtin_id,
        proto_mutation_epoch,
    } = classify_live_pic(
        vm,
        cache,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )?
    else {
        return None;
    };
    if builtin_id != BuiltinId::ArrayIncludes as u32 {
        return None;
    }
    Some((
        Probe::Member {
            dst,
            epoch: proto_mutation_epoch,
        },
        [obj, a0],
    ))
}

impl Probe {
    pub(super) fn emit(
        self,
        a: &mut X64Asm<'_>,
        args: [u8; 2],
        miss: Label,
        cold: Label,
        negative: Option<Label>,
    ) {
        match self {
            Self::Own {
                ctor,
                proto,
                method,
                call,
            } => {
                let [obj, key] = args;
                ctor.global(a, miss);
                guard_native_fn(a, BuiltinId::ObjectCtor as u32, miss);
                proto.static_method(a, miss);
                untag_object(a, miss);
                method.read(a, miss);
                guard_native_fn(a, BuiltinId::ObjectProtoHasOwn as u32, miss);
                call.function_method(a, miss);
                guard_native_fn(a, BuiltinId::FunctionCall as u32, miss);
                let done = a.buf.new_label();
                // Both helpers are noncollecting and decline before running user code.
                // Keep the frame intact even if the second probe encounters a getter.
                call_native_fast(a, BuiltinId::ObjectProtoHasOwn as u32, obj, &[key]);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::E, cold);
                a.mov_rm64(SCR1, Gpr::Rbp, OFF_TMP_OUT);
                a.mov_ri64(SCR0, VAL_ETAG_FALSE);
                a.cmp_rr(SCR0, SCR1);
                a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
                a.jcc(Cc::E, done);
                leaf::compact_index(a, REGS, obj, key, cold);

                a.buf.bind(done);
            }
            Self::Member { dst, epoch } => {
                emit_member(a, args, epoch, miss, cold, negative.map(|pc| (dst, pc)))
            }
        }
    }
}

fn emit_member(
    a: &mut X64Asm<'_>,
    [obj, a0]: [u8; 2],
    epoch: u32,
    miss: Label,
    cold: Label,
    negative: Option<(u8, Label)>,
) {
    // @ref LLP 0029#3.4 — a direct, unshadowed prototype and unchanged
    // mutation epoch keep the native method valid across collections.
    forward::array_prototype(a, obj, miss);
    a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32);
    a.cmp32_ri(SCR1, epoch as i32);
    a.jcc(Cc::Ne, miss);

    let other = a.buf.new_label();
    first_string_hit(a, a0, other);
    let hit = a.buf.new_label();
    a.buf.bind(hit);
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    a.buf.set_section(Section::Far);
    a.buf.bind(other);
    call_native_fast(a, BuiltinId::ArrayIncludes as u32, obj, &[a0]);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, cold);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_ri64(SCR1, VAL_ETAG_TRUE);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::E, hit);
    // A standalone function owns the destination register and can skip
    // the test. The inlined path has no child frame and retries the call.
    if let Some((dst, resume)) = negative {
        a.mov_mr64(REGS, offset(dst), SCR0);
        a.jmp(resume);
    } else {
        a.jmp(cold);
    }
    a.buf.set_section(Section::Hot);
}

// SCR0 is a checked array offset. Match the dense helper's length and storage
// restrictions before accepting an identical string in the first position.
fn first_string_hit(a: &mut X64Asm<'_>, a0: u8, other: Label) {
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.and32_ri(SCR1, 0xffff0000 | C_FLAG_ARRAY_HAS_INDEX_PROPS);
    a.cmp32_ri(SCR1, (ibex_heap::ElementsKind::PackedValues as i32) << 16);
    a.jcc(Cc::Ne, other);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 4);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, other);
    a.cmp32_ri(SCR1, 4096);
    a.jcc(Cc::A, other);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, other);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
    a.cmp32_rr(SCR2, SCR1);
    a.jcc(Cc::B, other);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, SVA_OFF_DATA as i32);
    a.mov_rm64(SCR0, REGS, offset(a0));
    a.mov_ri64(SCR1, VAL_PTAG_MASK);
    a.and_rr(SCR1, SCR0);
    a.mov_ri64(SCR2, VAL_PTAG_STRING);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, other);
    a.mov32_rr(SCR0, SCR0);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.and32_ri(SCR1, 0xff | C_FLAG_TWO_BYTE);
    a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32);
    a.jcc(Cc::Ne, other);
    a.add_ri32(SCR0, SV_TAG_STRING as i32);
    a.cmp32_rr(SCR0, SCR3);
    a.jcc(Cc::Ne, other);
}

// @ref LLP 0032.002#2.4 — a computed field may be returned directly
// or called. Keep calls in dispatch with their prepared arguments.
pub(super) fn dynamic_fallback(view: &ModuleView<'_>, id: u32, code: &[DecodedInst]) -> bool {
    use ibex_bc::spec::{TYPEOF_TAG_FUNCTION, TYPEOF_TAG_NEGATE};
    if !code.windows(2).any(|p| {
        let (Op::GetByVal { dst, .. }, Op::JTypeOf { src, tag, target }) = (p[0].op, p[1].op)
        else {
            return false;
        };
        dst == src
            && tag == TYPEOF_TAG_FUNCTION | TYPEOF_TAG_NEGATE
            && code.iter().any(|d| d.pc == target && d.op == Op::Ret(src))
            && code
                .iter()
                .any(|d| p[1].pc < d.pc && d.pc < target && matches!(d.op, Op::Call { .. }))
    }) {
        return false;
    }
    view.function_meta(id)
        .and_then(|meta| view.function_code(&meta))
        .is_some_and(|bytes| ibex_bc::decode::distinct_inline_caches(bytes, code))
        && std::env::var_os("IBEX_JIT_NO_VALUE_CALLS").is_none()
}

#[cfg(test)]
mod tests {
    use super::super::tests::run_mode;
    use super::Op;

    #[test]
    fn fixed_indices_recheck_storage_holes_and_live_getters() {
        let src = r#"
            function read(o) { const a = o.items; return a[0] === undefined ? a[1] : a[0]; }
            function first(items) { return read({items}); }
            let a = ['ok', 2], hits = 0;
            for (let i = 0; i < 32; ++i) print(first(a));
            a[0] = { n: 8 };
            print(first(a).n);
            for (let v of [0, -2, 1.5, null, false, undefined]) {
                a[0] = v;
                print(first(a));
            }
            print(first([3.5, 4]), first('abc'), first([, 'second']));
            a.length = 0;
            print(first(a));
            Object.setPrototypeOf(a, { get 0() { return ++hits; } });
            print(first(a), hits);
            Object.defineProperty(a, 0, { get() { ++hits; return undefined; } });
            a[1] = 'next';
            print(first(a), hits);
        "#;
        for step in [1, 7, u64::MAX] {
            let run = |jit, stress| {
                run_mode(src, step, jit, stress, |op| {
                    matches!(op, Op::GetByIdx { .. })
                })
            };
            let reference = run(false, false);
            for stress in [false, true] {
                assert_eq!(run(true, stress), reference, "step={step}, stress={stress}");
            }
        }
    }

    #[test]
    fn own_property_condition_uses_live_methods_and_runs_getters_once() {
        let src = r#"
            const read = (o, k) => Object.prototype.hasOwnProperty.call(o, k) ? o[k] : undefined;
            const o = {a: 1};
            let sum = 0, hits = 0;
            for (let i = 0; i < 32; ++i) {
                o.a = i;
                sum += read(o, 'a');
            }
            const proto = { get a() { ++hits; return 3; } };
            const inherited = Object.create(proto);
            print(sum, read(inherited, 'a'), read(o, 'missing'), hits);
            Object.defineProperty(o, 'a', {get() { ++hits; return 7; }});
            print(read(o, 'a'), hits, read([21], '0'));
            const key = { toString() { ++hits; return 'a'; } };
            print(read(o, key), hits);
            const fn = Object.prototype.hasOwnProperty;
            fn.call = () => false;
            print(read(o, 'a'), hits);
            delete fn.call;
            Object.prototype.hasOwnProperty = () => true;
            print(read(inherited, 'a'), hits);
        "#;
        for step in [1, 3, 17, u64::MAX] {
            let run = |jit, stress| {
                run_mode(src, step, jit, stress, |op| {
                    matches!(op, Op::CallProp2 { .. })
                })
            };
            let reference = run(false, false);
            for stress in [false, true] {
                assert_eq!(run(true, stress), reference, "step={step}, stress={stress}");
            }
        }
    }

    #[test]
    fn guarded_membership_returns_keep_mutations_and_method_order() {
        let src = r#"
        function remember(a, value) {
            if (!a.includes(value)) a.push(value);
        }
        let log = "";
        const a = ["foo", 0, NaN];
        for (let i=0; i<32; ++i) remember(a, "foo");
        remember(a, NaN);
        remember(a, -0);
        remember(a, "new");
        remember(a, "new");
        remember(a, "λ");
        remember(a, "λ");
        print(a.length, a[3], a[4]);
        const b = [0];
        Object.defineProperty(b, 0, {get(){log += "read"; return 4;}});
        remember(b, 4);
        const old = Array.prototype.includes;
        Object.defineProperty(a, "includes", {
            get() {
                log += "get";
                return function(x) { log += x; return false; };
            }
        });
        remember(a, "foo");
        Object.defineProperty(Array.prototype, "includes", {
            value: function(x){ log += "other"; return false; }
        });
        const clean = ["foo"];
        remember(clean, "foo");
        print(clean.length);
        remember(b, 8);
        Array.prototype.includes = old;
        print(log, a.length, a[4], b.length);
    "#;
        for step in [1, 7, u64::MAX] {
            let run = |jit, stress| {
                run_mode(src, step, jit, stress, |op| {
                    matches!(op, Op::CallProp1 { .. })
                })
            };
            let reference = run(false, false);
            for stress in [false, true] {
                assert_eq!(run(true, stress), reference, "step={step}, stress={stress}");
            }
        }
    }

    #[test]
    fn computed_field_returns_and_calls_keep_original_receivers_and_getters() {
        let src = r#"
            function read(obj, k, a, b, c) {
                const result = obj[k.name];
                if (typeof result === "function") return obj[k.name](a, b, c);
                return result;
            }
            const row = {field: 7}, key = {name: "field"};
            let log = 0;
            for (let i=0; i<40; ++i) log += read(row,key,i,1,2);
            row.field=function(a,b,c) { log += this === row; return a+b+c; };
            for (let i=0; i<10; ++i) print(log, read(row,key,5,6,7), log);
            Object.defineProperty(row,"field", {get() {log++; return function(a,b,c){ return log+a+b+c; };}});
            for (let i=0; i<10; ++i) print(read(row,key,1,2,3),log);
            const alt = {get name(){log++; return "field";}};
            print(read(row,alt,3,4,5),log);
            try {read(null,key,1,2,3);} catch(e){print(e instanceof TypeError);}
            const proxy=new Proxy(row, {get(){throw 42;}});
            try {read(proxy,key,1,2,3);} catch(e){print(e);}
        "#;
        for step in [1, 17, u64::MAX] {
            let probe = if std::env::var_os("IBEX_JIT_NO_VALUE_CALLS").is_none() {
                Some((|op| matches!(op, Op::Call { argc: 3, .. })) as fn(Op) -> bool)
            } else {
                None
            };
            let run = |jit, stress| super::super::tests::run_probing(src, step, jit, stress, probe);
            let reference = run(false, false);
            for stress in [false, true] {
                assert_eq!(run(true, stress), reference, "step={step}, stress={stress}");
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    static WALK_FIELDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static WALK_ARRAY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn array_walk_rechecks_receiver_and_polymorphic_data_fields() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::compile_source;
    use ibex_vm::VmConfig;
    let src = r#"
        function walk(v) {
            if (v == null || typeof v === "boolean") return [];
            if (typeof v === "string" || typeof v === "number") return [String(v)];
            if (Array.isArray(v)) {
                const out = [];
                for (let i=0; i<v.length; ++i) {
                    const row = walk(v[i]);
                    for (let j=0; j<row.length; ++j) out.push(row[j]);
                }
                return out;
            }
            const {name, value} = v;
            if (name === "raw") return value;
            if (name === "fragment") return walk(value);
            if (typeof name === "function") return walk(name(value));
            return [value];
        }
        globalThis.run = walk;
        globalThis.replacement = {isArray() { return false; }};
        const x = {value:1}, y = {pad:2, value:"two"};
        for (let i=0; i<16; ++i) walk(i%2 ? x : y);
        const row = walk([x, y]);
        if (row[0] !== 1 || row[1] !== "two") throw 1;
        x.value = -0;
        if (1 / walk(x)[0] !== -Infinity) throw 2;
        let reads = 0;
        Object.defineProperty(y,"value",{get(){return ++reads}});
        if (walk(y)[0] !== 1 || reads !== 1) throw 3;
        const z = Object.create({get value(){return ++reads}});
        if (walk(z)[0] !== 2 || reads !== 2) throw 4;
        if (walk(new Proxy([{value:7}],{}))[0] !== 7) throw 5;
    "#;
    for lockdown in [false, true] {
        let mut vm = Vm::new(VmConfig {
            lockdown,
            ..VmConfig::default()
        })
        .unwrap();
        install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        WALK_FIELDS.set(false);
        WALK_ARRAY.set(false);
        vm.run_module(compile_source(src, &Default::default()).unwrap())
            .unwrap();
        if std::env::var_os("IBEX_JIT_NO_KEY_SCAN").is_none() {
            if std::env::var_os("IBEX_JIT_NO_WALK_FIELDS").is_none() {
                assert!(WALK_FIELDS.get());
            }
            if std::env::var_os("IBEX_JIT_NO_WALK_ARRAY").is_none()
                && std::env::var_os("IBEX_JIT_NO_FIXED_METHODS").is_none()
            {
                assert_eq!(WALK_ARRAY.get(), lockdown);
            }
        }
        let replacement = vm.get_global("replacement");
        vm.set_global("Array", replacement).unwrap();
        let after = "const a=[{value:3}]; a.value=9; if(run(a)[0] !== 9) throw 6;";
        vm.run_module(compile_source(after, &Default::default()).unwrap())
            .unwrap();
    }
}
