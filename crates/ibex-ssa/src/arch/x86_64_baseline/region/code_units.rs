//! @ref LLP 0032.003#2.3 — collect one-byte code units into a string.
use super::*;

pub(crate) use crate::arch::code_units::candidate;
use crate::arch::code_units::{Collect, select};

type Location = (Gpr, i32);

pub(super) struct Collector {
    plan: Collect,
    push: forward::ObjectSlot,
    id: u32,
}

pub(super) fn collector(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<Collector> {
    if !candidate(code)
        || meta.flags != 0
        || meta.exc_count != 0
        || std::env::var_os("IBEX_JIT_NO_CODE_UNITS").is_some()
    {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let plan = select(&view, meta, code)?;
    let push = forward::ObjectSlot::prototype(vm, module, id, plan.push.ic, BuiltinId::ArrayPush)?;
    Some(Collector { plan, push, id })
}

pub(in super::super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let collector = collector(vm, module, id, meta, code)?;
    let view = vm.modules.get(module as usize)?.view();
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let fuel = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_FUEL);
    b.exits = 2;
    collector.emit(
        &mut X64Asm::new(&mut b.buf),
        |reg| (REGS, offset(reg)),
        (R_FP, FP_OFF_CLOSURE as i32),
        0,
        miss,
        fuel,
    )?;
    b.finish(id)
}

impl Collector {
    pub(super) fn emit(
        self,
        a: &mut X64Asm<'_>,
        arg: impl Fn(u8) -> Location,
        closure: Location,
        ticks: i32,
        miss: Label,
        fuel: Label,
    ) -> Option<()> {
        let Self { plan, push, id } = self;
        a.mov_rm32(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR0, R_VM, VM_OFF_PROTO_EPOCH as i32);
        for off in [VM_OFF_ARRAY_PUSH_CLEAN_EPOCH, VM_OFF_FAST_ARRAY_VALID_EPOCH] {
            a.mov_rm32(SCR1, R_VM, off as i32);
            a.cmp32_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, miss);
        }
        a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PROTO as i32);
        push.read(a, miss);
        guard_native_fn(a, BuiltinId::ArrayPush as u32, miss);
        a.mov_rm32(Gpr::Rdx, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(Gpr::Rdx, SCR1);
        data_property(a, id, plan.global.atom, plan.global.ic, true, miss)?;
        a.mov_rr(Gpr::Rdx, SCR0);
        data_property(a, id, plan.method.atom, plan.method.ic, false, miss)?;
        guard_native_fn(a, BuiltinId::StringFromCharCode as u32, miss);
        if let Some(apply) = plan.apply {
            a.mov_rr(Gpr::Rdx, SCR0);
            data_property(a, id, apply.atom, apply.ic, false, miss)?;
            guard_native_fn(a, BuiltinId::FunctionApply as u32, miss);
        } else {
            // @ref LLP 0019.003#35-large-argument-lists — the VM owns
            // the host stack check for a deeply nested Reflect.apply.
            let (depth, threshold) = Vm::SPREAD_STACK_GUARD;
            a.mov_rm64(SCR0, R_VM, core::mem::offset_of!(VmState, vm_ptr) as i32);
            a.test_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_rm32(SCR0, SCR0, depth as i32);
            a.cmp32_ri(SCR0, threshold as i32);
            a.jcc(Cc::Ae, miss);
        }
        byte_search::index_at(a, arg(plan.count), Gpr::R9, true, miss);
        a.cmp32_ri(Gpr::R9, 128);
        a.jcc(Cc::A, miss);
        if let Some((idx, cell)) = plan.limit {
            a.mov_rm32(SCR0, closure.0, closure.1);
            byte::captured_smi(a, idx, cell, miss);
            a.sar32_imm(SCR0, 3);
            a.cmp32_rr(SCR0, Gpr::R9);
            a.jcc(Cc::Le, miss);
        }
        byte_search::index_at(a, arg(plan.start), Gpr::Rcx, false, miss);
        let (base, disp) = arg(plan.source);
        a.mov_rm64(SCR0, base, disp);
        forward::untag_object(a, miss);
        byte_search::view(a, true, miss);
        a.lea_sib(Gpr::R8, SCR1, Gpr::Rcx, 1, 0);
        if plan.ascii {
            ascii::check_bytes(a, miss);
        }
        // @ref LLP 0001#8 — dispatch charges each taken loop backedge
        // against its slice. Native apply bills its arguments separately
        // against the reserve and increments the completed tick count.
        use ibex_vm::abi::VmState;
        const BASE: i32 = core::mem::offset_of!(VmState, reg_stack_base) as i32;
        const SPENT: i32 = core::mem::offset_of!(VmState, fuel_spent) as i32;
        a.mov_rm64(SCR0, R_VM, BASE);
        a.lea_sib(SCR0, SCR0, Gpr::R9, 8, 0);
        a.mov_rm64(SCR1, R_VM, VM_OFF_REG_STACK_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, miss);
        a.mov_rm32(Gpr::R10, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        if ticks > 0 {
            a.cmp32_ri(Gpr::R10, ticks);
            a.jcc(Cc::Be, fuel);
            a.sub_ri32(Gpr::R10, ticks);
        }
        a.cmp32_rr(Gpr::R10, Gpr::R9);
        a.jcc(Cc::Be, fuel);
        a.sub32_rr(Gpr::R10, Gpr::R9);
        a.mov_rm64(Gpr::Rcx, R_VM, VM_OFF_FUEL_REMAINING_U64 as i32);
        a.cmp_rr(Gpr::Rcx, Gpr::R9);
        a.jcc(Cc::B, fuel);
        a.mov_ri64(SCR0, u64::MAX);
        a.cmp_rr(Gpr::Rcx, SCR0);
        let unlimited = a.buf.new_label();
        a.jcc(Cc::E, unlimited);
        a.sub_rr(Gpr::Rcx, Gpr::R9);
        a.buf.bind(unlimited);
        a.mov_rm64(Gpr::Rdi, R_VM, SPENT);
        a.add_rr(Gpr::Rdi, Gpr::R9);
        a.jcc(Cc::B, fuel);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR0, Gpr::R9, 23);
        a.and32_ri(SCR0, !7u32);
        a.add_rr(SCR0, SCR1);
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR2);
        a.jcc(Cc::A, miss);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Gpr::R10);
        a.mov_mr64(R_VM, VM_OFF_FUEL_REMAINING_U64 as i32, Gpr::Rcx);
        a.mov_mr64(R_VM, SPENT, Gpr::Rdi);
        a.lea_sib(SCR2, R_CAGE, SCR1, 1, 0);
        a.mov_ri32(SCR0, CELL_STRING_INLINE as i32);
        a.mov_mr32(SCR2, 0, SCR0);
        a.mov_mr32(SCR2, 4, Gpr::R9);
        a.xor32_rr(SCR0, SCR0);
        a.mov_mr32(SCR2, 8, SCR0);
        a.mov_mr32(SCR2, 12, Gpr::R9);
        a.lea(Gpr::Rdi, SCR2, STR_INLINE_OFF_DATA as i32);
        ascii::copy_bytes(a);
        a.mov_ri64(SCR0, VAL_PTAG_STRING);
        a.or_rr(SCR0, SCR1);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::run_mode;
    use super::*;
    fn compare(src: &str) {
        for step in [1, 5, 11, 29, u64::MAX] {
            let run = |jit, stress| {
                run_mode(
                    src,
                    step,
                    jit,
                    stress,
                    |op| matches!(op, Op::CallBuiltin { bid, .. } if bid == BuiltinId::ArrayAppendIterable as u16),
                )
            };
            let expected = run(false, false);
            assert_eq!(expected, run(true, false), "step={step}");
            assert_eq!(expected, run(true, true), "step={step}, stress");
        }
    }

    #[test]
    fn collecting_bytes_rechecks_the_limit_and_the_non_ascii_path() {
        compare(crate::arch::code_units::CHUNKED);
    }

    #[test]
    fn eliminating_the_temporary_array_preserves_observable_lookups() {
        for src in crate::arch::code_units::lookup_cases() {
            compare(&src);
        }
    }
}
