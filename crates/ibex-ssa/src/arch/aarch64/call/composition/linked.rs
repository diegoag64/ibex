//! @ref LLP 0007.019#2.2 — two-argument constructor with a live prototype.
use super::*;
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pair {
    result: ValId,
    id: u32,
    module: u32,
    initial: u32,
    shape: u32,
    middle: u32,
    regs: u16,
    props: Global,
}

pub(crate) fn plans(vm: &Vm, module: u32, h: &HirFunction) -> Vec<Pair> {
    if vm.heap.max_heap_bytes < ibex_heap::DEFAULT_MAX_HEAP_BYTES
        || module != vm.state.cur_module_id
    {
        return vec![];
    }
    // Restrict code growth. Keep the saved callee, never a heap address.
    if h.fn_id.checked_mul(SIZE_FUNC_EXEC_META as u32).is_none() {
        return vec![];
    }
    h.insts
        .iter()
        .filter(|i| !i.dead)
        .filter_map(|i| {
            let HirOp::Construct {
                callee,
                ref args,
                bc_pc,
                deopt,
                ..
            } = i.op
            else {
                return None;
            };
            if args.len() != 2
                || bc_pc != h.deopts[deopt as usize].bc_pc
                || std::env::var_os("IBEX_JIT_NO_ARM_PAIR").is_some()
                || std::env::var_os("IBEX_JIT_NO_ARM_PAIR_RECORD").is_some()
            {
                return None;
            }
            let v = predict(vm, module, h, callee, 14)?;
            let cl = forward::closure(vm, module, v)?;
            let id = cl.header.extra;
            id.checked_mul(SIZE_FUNC_EXEC_META as u32)?;
            let m = vm.modules.get(module as usize)?;
            let f = m.funcs.get(id as usize)?;
            // The verifier sets tag 3 on a direct copy and bit 31 on a pair
            // with two spare slots. Both survive while this module is loaded.
            if f.pad0 != 3
                || f.pad1 >> 31 == 0
                || f.flags & !ibex_bc::FUNC_FLAG_NEEDS_ARGC != 0
                || f.num_params != 2
                || f.num_ics != 2
                || !(2..=500).contains(&f.num_regs)
                || f.code.is_null()
                || f.aot_fn.is_some()
                || m.jit_fns.get(id as usize)?.is_some()
            {
                return None;
            }
            let (props, proto) = Global::sample(vm, cl.props, vm.wk.prototype)?;
            header(vm, proto.as_ptr().filter(|_| proto.is_object())?)?;
            let initial = cl.instance_shape;
            let mut shape = initial;
            let epoch = vm.state.proto_epoch;
            for index in 0..2 {
                let e = m.ics_storage.get(id as usize)?.get(index)?.entries[0];
                if shape == 0
                    || e.shape_id != shape
                    || e.kind_epoch != ((epoch << 8) | C_PIC_ADD_INLINE)
                    || e.slot != index as u32
                {
                    return None;
                }
                shape = e.aux_u32;
            }
            if shape == 0 || !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) {
                return None;
            }
            Some(Pair {
                result: i.val,
                id,
                module,
                initial,
                shape,
                middle: m.ics_storage[id as usize][0].entries[0].aux_u32,
                regs: f.num_regs,
                props,
            })
        })
        .take(4)
        .collect()
}
impl Arm64Emitter<'_> {
    pub(in super::super) fn construct_pair(&mut self, inst: &HirInst) -> Option<Label> {
        let HirOp::Construct {
            callee,
            ref args,
            bc_pc,
            ..
        } = inst.op
        else {
            return None;
        };
        let p = *self.lir.pairs.iter().find(|p| p.result == inst.val)?;
        #[cfg(test)]
        EMITTED.set(true);
        self.load_gp(5, callee);
        self.load_gp(12, args[0]);
        self.load_gp(14, args[1]);
        let mut a = Arm64Asm::new(&mut self.buf);
        let miss = a.buf.new_label();
        let done = a.buf.new_label();
        check_target(&mut a, p.id, miss);
        check(&mut a, X_VM, VM_OFF_CUR_MODULE_ID as u32, p.module, miss);
        check(&mut a, X_VM, VM_OFF_GC_STRESS as u32, 0, miss);
        for offset in [VM_OFF_AOT_DEPTH, VM_OFF_JIT_DEPTH] {
            a.ldr_w(9, X_VM, offset as u32);
            a.cmp_w_imm(9, C_AOT_MAX_DEPTH - 1);
            a.b_cond(ArmCond::Cs, miss);
        }
        check_child_space(&mut a, p.regs, miss);
        a.ldr_w(15, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w_imm(15, 1);
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(16, X_VM, VM_OFF_NURSERY_PTR as u32);
        a.cbz_w(16, miss);
        a.add_x_imm(9, 16, 64);
        a.ldr_w(10, X_VM, VM_OFF_NURSERY_END as u32);
        a.cmp_x(9, 10);
        a.b_cond(ArmCond::Hi, miss);
        a.ldr_x(1, X_VM, VM_OFF_JIT_FNS as u32);
        a.cbz_x(1, miss);
        a.add_x_offset(3, 1, 9, p.id * 8);
        a.ldr_x(9, 3, 0);
        a.cbnz_x(9, miss);
        a.ldr_x(2, X_VM, VM_OFF_FUNCS as u32);
        a.add_x_offset(3, 2, 9, p.id * SIZE_FUNC_EXEC_META as u32);
        a.ldr_x(9, 3, FM_OFF_AOT_FN as u32);
        a.cbnz_x(9, miss);
        a.ldr_x(9, 3, FM_OFF_CODE as u32);
        a.cbz_x(9, miss);
        // A prototype unrelated to this constructor can change between calls.
        // Match both populated transitions at the live epoch.
        const {
            assert!(PIC_OFF_SHAPE_ID == 0 && PIC_OFF_AUX_U32 == 4);
            assert!(PIC_OFF_SLOT == 8 && PIC_OFF_KIND_EPOCH == 12);
        }
        a.ldr_x(3, 3, FM_OFF_ICS as u32);
        a.cbz_x(3, miss);
        a.ldr_w(4, X_VM, VM_OFF_PROTO_EPOCH as u32);
        a.lsl_w_imm(4, 4, 8);
        a.add_x_imm(4, 4, C_PIC_ADD_INLINE);
        a.add_x_lsl(4, X_ZR, 4, 32);
        for (i, (from, to)) in [(p.initial, p.middle), (p.middle, p.shape)]
            .into_iter()
            .enumerate()
        {
            if i == 1 {
                a.add_x_imm(4, 4, 1);
            }
            a.ldp_x(9, 10, 3);
            a.cmp_x(4, 10);
            a.b_cond(ArmCond::Ne, miss);
            a.mov_imm64(11, u64::from(from) | (u64::from(to) << 32));
            a.cmp_x(9, 11);
            a.b_cond(ArmCond::Ne, miss);
            if i == 0 {
                a.add_x_imm(3, 3, SIZE_PIC4 as u32);
            }
        }
        a.add_x_uxtw(11, X_CAGE, 5);
        check(
            &mut a,
            11,
            offset_of!(ClosureCell, instance_shape) as u32,
            p.initial,
            miss,
        );
        a.ldr_w(8, 11, offset_of!(ClosureCell, props) as u32);
        header_guard(&mut a, 8, p.props, miss);
        field(&mut a, 8, 8, p.props.slot, miss);
        a.cbz_w(8, miss);
        a.add_x(9, X_CAGE, 8);
        a.ldrb_w(9, 9, 0);
        a.cmp_w_imm(9, CELL_OBJECT as u32);
        a.b_cond(ArmCond::Ne, miss);
        // Both arguments remain available to the ordinary call on a miss.
        // Object and string pointers must be aligned. Only null is immediate.
        a.mov_imm64(9, VAL_PTAG_MASK | u64::from(SV_TAG_MASK));
        a.mov_imm64(10, VAL_PTAG_OBJECT);
        for (reg, out) in [(12, 6), (14, 7)] {
            let end = a.buf.new_label();
            let string = a.buf.new_label();
            a.and_x(3, 9, reg);
            a.mov_w(out, reg);
            a.cmp_x(3, 10);
            a.b_cond(ArmCond::Eq, end);
            a.mov_imm64(4, VAL_PTAG_STRING);
            a.cmp_x(3, 4);
            a.b_cond(ArmCond::Eq, string);
            a.mov_imm64(4, VAL_ETAG_NULL);
            a.cmp_x(reg, 4);
            a.b_cond(ArmCond::Ne, miss);
            a.mov_imm64(out, u64::from(ibex_value::SmallValue::NULL.0));
            a.b(end);
            a.buf.bind(string);
            a.add_x_imm(out, out, SV_TAG_STRING);
            a.buf.bind(end);
        }
        // All guards passed. Account for the constructor at its original
        // PC. Write both spare slots before advancing the nursery cursor.
        a.add_x_offset(2, 2, 10, self.hir.fn_id * SIZE_FUNC_EXEC_META as u32);
        a.ldr_x(2, 2, FM_OFF_CODE as u32);
        a.add_x_offset(2, 2, 10, bc_pc);
        a.mov_imm64(
            9,
            u64::from(CELL_OBJECT) | (4 << 16) | (u64::from(p.shape) << 32),
        );
        a.add_x_lsl(8, X_ZR, 8, 32);
        a.add_x_lsl(6, 6, 7, 32);
        a.mov_imm64(7, u64::from(SV_EMPTY_BITS) * 0x100000001);
        a.add_x(10, X_CAGE, 16);
        a.stp_x(9, 8, 10, 0);
        a.stp_x(6, 7, 10, 16);
        a.sub_w_imm(15, 15, 1);
        a.add_x_imm(4, 16, 32);
        a.str_w(15, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.str_w(4, X_VM, VM_OFF_NURSERY_PTR as u32);
        a.str_x(2, X_VM, VM_OFF_CUR_IP as u32);
        a.str_x(X_FP, X_VM, VM_OFF_FP as u32);
        a.mov_imm64(0, VAL_PTAG_OBJECT);
        a.orr_x(0, 0, 16);
        self.store_gp(inst.val, 0);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.b(done);
        a.buf.bind(miss);
        Some(done)
    }
}

#[cfg(test)]
thread_local! {
    pub(in crate::arch::aarch64) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(in crate::arch::aarch64) fn check_emitted() {
    if std::env::var_os("IBEX_GC_STRESS").is_none()
        && ["COMPOSITE", "ARM_PAIR_RECORD", "INIT_DIRECT", "DIRECT_PAIR"]
            .iter()
            .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none())
    {
        assert!(EMITTED.get());
    }
}
