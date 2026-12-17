//! @ref LLP 0032.001#2.3 — use the existing non-collecting packer and write barrier.
use super::*;

pub(super) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("IBEX_JIT_NO_ARM_SLOT").is_none())
}

impl Arm64Emitter<'_> {
    // @ref LLP 0032.001#2.3 — a miss must never replay a charged inline body.
    pub(super) fn can_store_field(&self, deopt: u32) -> bool {
        self.direct_stores
            || (enabled()
                && self.hir.own_store_pcs.contains(&self.hir.deopts[deopt as usize].bc_pc))
    }

    // W2 holds the checked cage offset. A miss leaves the slot untouched.
    fn put_slot(&mut self, offset: u32, val: ValId, miss: Label) {
        self.load_gp(4, val);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_x(0, X_VM);
        a.mov_x(1, X_CAGE);
        a.mov_imm64(3, u64::from(offset));
        self.emit_call_helper(JitHelperId::TryStoreSlot);
        Arm64Asm::new(&mut self.buf).cbz_w(0, miss);
    }

    pub(super) fn store_field(&mut self, obj: ValId, slot: u16, val: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        let HirOp::GuardObjShape { shape_id, min_inline_cap, .. } = self.hir.inst(obj).op else {
            Arm64Asm::new(&mut self.buf).b(miss);
            return;
        };
        if slot >= min_inline_cap {
            Arm64Asm::new(&mut self.buf).b(miss);
            return;
        }
        self.load_gp(2, obj);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_w(2, 2);
        a.add_x(X_SCR2, X_CAGE, 2);
        a.ldr_w(X_SCR1, X_SCR2, 0);
        a.mov_imm64(X_SCR3, u64::from(C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | 0xff));
        a.and_w(X_SCR3, X_SCR1, X_SCR3);
        a.cmp_w_imm(X_SCR3, u32::from(CELL_OBJECT));
        a.b_cond(ArmCond::Ne, miss);
        a.lsr_w_imm(X_SCR1, X_SCR1, 16);
        a.mov_imm64(X_SCR3, u64::from(slot));
        a.cmp_w(X_SCR1, X_SCR3);
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(X_SCR1, X_SCR2, 4);
        a.mov_imm64(X_SCR3, u64::from(shape_id));
        a.cmp_w(X_SCR1, X_SCR3);
        a.b_cond(ArmCond::Ne, miss);
        self.put_slot(OBJ_OFF_SLOTS as u32 + 4 * u32::from(slot), val, miss);
        #[cfg(test)]
        if self.direct_stores {
            EMITTED.set(EMITTED.get() | 1);
        } else {
            INLINE_CALLER.set(Some(self.hir.fn_id));
        }
    }

    pub(super) fn store_cell(&mut self, cell: ValId, val: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(2, cell);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_imm64(X_SCR1, VAL_PTAG_MASK);
        a.and_x(X_SCR2, 2, X_SCR1);
        a.mov_imm64(X_SCR1, VAL_PTAG_CELL);
        a.cmp_x(X_SCR2, X_SCR1);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_w(2, 2);
        a.add_x(X_SCR2, X_CAGE, 2);
        a.ldrb_w(X_SCR1, X_SCR2, 0);
        a.cmp_w_imm(X_SCR1, u32::from(CELL_UPVAL_CELL));
        a.b_cond(ArmCond::Ne, miss);
        self.put_slot(UPVAL_OFF_VALUE as u32, val, miss);
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | 2);
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    pub(super) static INLINE_CALLER: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}
