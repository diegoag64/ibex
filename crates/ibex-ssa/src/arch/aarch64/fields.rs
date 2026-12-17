//! @ref LLP 0032.002#2.3 — read an own field or probe the live lookup cache.
use super::*;

pub(super) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("IBEX_JIT_NO_ARM_FIELDS").is_none())
}

impl Arm64Emitter<'_> {
    pub(super) fn numeric_field(&mut self, dst: ValId, obj: ValId, slot: u16, deopt: u32) {
        // @ref LLP 0032.001#2.1 — a nonnumber replays the original guarded read.
        let miss = self.alloc_deopt_stub(deopt);
        let done = self.buf.new_label();
        let other = self.buf.new_label();
        let base = match self.lir.val_loc[obj.0 as usize] {
            Loc::GpReg(r) => ALLOC_GP[r as usize],
            _ => {
                self.load_gp(X_SCR0, obj);
                X_SCR0
            }
        };
        let fp = match self.lir.val_loc[dst.0 as usize] {
            Loc::FpReg(r) => ALLOC_FP[r as usize],
            _ => D_SCR0,
        };
        let mut a = Arm64Asm::new(&mut self.buf);
        a.add_x_uxtw(X_SCR0, X_CAGE, base);
        a.ldr_w(
            X_SCR0,
            X_SCR0,
            (OBJ_OFF_SLOTS + usize::from(slot) * 4) as u32,
        );
        const { assert!(SV_TAG_MASK == 7) }
        a.and_w_low_three(X_SCR1, X_SCR0);
        for cold in [false, true] {
            if cold {
                a.buf.set_section(Section::Far);
                a.buf.bind(other);
            }
            let boxed = self.boxes_first != cold;
            let tag = if boxed {
                SV_TAG_BOXED_DOUBLE
            } else {
                SV_TAG_SMI
            };
            a.cmp_w_imm(X_SCR1, tag);
            a.b_cond(ArmCond::Ne, if cold { miss } else { other });
            if boxed {
                // LDR W zero-extended the slot. The checked box tag is
                // already part of the offset from the cage base.
                a.add_x_imm(X_SCR0, X_SCR0, BD_OFF_VAL as u32 - SV_TAG_BOXED_DOUBLE);
                a.ldr_d_reg(fp, X_CAGE, X_SCR0);
            } else {
                a.asr_w_imm(X_SCR0, X_SCR0, 3);
                a.scvtf_d_w(fp, X_SCR0);
            }
            if cold {
                a.b(done);
            }
        }
        a.buf.set_section(Section::Hot);
        a.buf.bind(done);
        if fp == D_SCR0 {
            self.store_fp(dst, fp);
        }
    }

    pub(super) fn cached_field(&mut self, dst: ValId, obj: ValId, atom: u16, ic: u8, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        // The helper remains authoritative on any miss. In particular,
        // a new layout or a replaced value can now require a getter.
        let done = self.buf.new_label();
        if let Some(&(_, slots)) = self.hir.soft_reads.iter().find(|&&(v, _)| v == dst)
            && std::env::var_os("IBEX_JIT_NO_SOFT_READ").is_none()
        {
            let slow = self.buf.new_label();
            self.read_slots(obj, &slots, slow);
            Arm64Asm::new(&mut self.buf).b(done);
            self.buf.bind(slow);
            #[cfg(test)]
            EMITTED.set(EMITTED.get() | 4);
        }
        self.probe_field(obj, atom, ic, miss);
        Arm64Asm::new(&mut self.buf).ldr_x(X_SCR0, X_SP, 0);
        self.buf.bind(done);
        self.store_gp(dst, X_SCR0);
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | 1);
    }

    pub(super) fn load_pic(&mut self, reg: u32, ic: u8) {
        debug_assert!(u16::from(ic) < self.hir.num_ics);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_x(reg, X_VM, VM_OFF_FUNCS as u32);
        // Fold the offset of the live ics pointer into the scaled load when it fits.
        let off = u64::from(self.hir.fn_id) * SIZE_FUNC_EXEC_META as u64 + FM_OFF_ICS as u64;
        if off < 4096 * 8 {
            a.ldr_x(reg, reg, off as u32);
        } else {
            a.mov_imm64(X_SCR0, off);
            a.add_x(reg, reg, X_SCR0);
            a.ldr_x(reg, reg, 0);
        }
        match u32::from(ic) * SIZE_PIC4 as u32 {
            0 => {}
            delta @ 1..=4095 => a.add_x_imm(reg, reg, delta),
            delta => {
                a.mov_imm64(X_SCR0, u64::from(delta));
                a.add_x(reg, reg, X_SCR0);
            }
        }
    }

    pub(super) fn probe_field(&mut self, obj: ValId, atom: u16, ic: u8, miss: Label) {
        if u16::from(ic) >= self.hir.num_ics {
            Arm64Asm::new(&mut self.buf).b(miss);
            return;
        }
        self.load_gp(2, obj);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_x(0, X_VM);
        a.mov_x(1, X_CAGE);
        a.mov_imm64(3, u64::from(atom));
        self.load_pic(4, ic);
        let mut a = Arm64Asm::new(&mut self.buf);
        // The first sixteen bytes below the spills are reserved scratch.
        a.add_x_imm(5, X_SP, 0);
        self.emit_call_helper(JitHelperId::CompactGetById);
        let mut a = Arm64Asm::new(&mut self.buf);
        // A getter hit is a request to call it, not a finished read.
        a.cmp_w_imm(0, 1);
        a.b_cond(ArmCond::Ne, miss);
    }

    pub(super) fn inline_field(
        &mut self,
        dst: ValId,
        obj: ValId,
        slots: &crate::hir::InlineSlots,
        deopt: u32,
    ) {
        let miss = self.alloc_deopt_stub(deopt);
        self.read_slots(obj, slots, miss);
        self.store_gp(dst, X_SCR0);
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | 2);
    }

    fn read_slots(&mut self, obj: ValId, slots: &crate::hir::InlineSlots, miss: Label) {
        self.load_gp(X_SCR0, obj);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_pointer_tag(X_SCR0, X_SCR2, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);
        a.add_x_uxtw(X_SCR0, X_CAGE, X_SCR0);
        a.ldr_w(X_SCR1, X_SCR0, 0);
        a.mov_imm64(X_SCR2, 0xff);
        a.and_w(X_SCR2, X_SCR1, X_SCR2);
        a.cmp_w_imm(X_SCR2, u32::from(CELL_OBJECT));
        a.b_cond(ArmCond::Ne, miss);
        a.lsr_w_imm(X_SCR1, X_SCR1, 16);
        a.ldr_w(X_SCR2, X_SCR0, 4);
        let found = a.buf.new_label();
        for &(shape, slot) in slots.entries() {
            a.mov_imm64(X_TMP, u64::from(shape));
            a.cmp_w(X_SCR2, X_TMP);
            a.mov_imm64(X_SCR3, u64::from(slot));
            a.b_cond(ArmCond::Eq, found);
        }
        a.b(miss);
        a.buf.bind(found);
        a.cmp_w(X_SCR3, X_SCR1);
        a.b_cond(ArmCond::Cs, miss);
        a.add_x_lsl(X_SCR0, X_SCR0, X_SCR3, 2);
        a.ldr_w(X_SCR0, X_SCR0, OBJ_OFF_SLOTS as u32);
        self.unpack_present(miss);
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}
