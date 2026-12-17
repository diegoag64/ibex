//! @ref LLP 0032.003#2.2 — revalidate a private view before each checked access.
use super::*;

impl Arm64Emitter<'_> {
    // Leave the first byte in SCR0 and the uncompressed view header in SCR2.
    pub(super) fn resolve_view(&mut self, ta: ValId, miss: Label) {
        self.load_gp(X_SCR0, ta);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_w(X_SCR2, X_SCR0);
        a.add_x(X_SCR2, X_CAGE, X_SCR2);
        a.ldr_w(X_SCR3, X_SCR2, TA_OFF_EPT as u32);
        a.mov_imm64(X_SCR1, ibex_heap::ept_core::EPT_ARENA_BIT as u64);
        a.and_w(X_SCR1, X_SCR3, X_SCR1);
        a.cbnz_w(X_SCR1, miss);
        a.mov_imm64(X_SCR1, ibex_heap::ept_core::EPT_INDEX_MASK as u64);
        a.and_w(X_SCR1, X_SCR3, X_SCR1);
        a.ldr_w(X_SCR0, X_VM, VM_OFF_EPT_LEN as u32);
        a.cmp_w(X_SCR1, X_SCR0);
        a.b_cond(ArmCond::Cs, miss);
        a.ldr_x(X_SCR0, X_VM, VM_OFF_EPT_ENTRIES as u32);
        a.add_x_lsl(X_SCR0, X_SCR0, X_SCR1, 4); // &ept_entries[idx]
        // Verify gen & kind == EPT_KIND_BUFFER
        a.lsr_w_imm(X_SCR3, X_SCR3, ibex_heap::ept_core::EPT_GEN_SHIFT);
        a.cbz_w(X_SCR3, miss);
        a.lsl_w_imm(X_SCR3, X_SCR3, 16);
        a.mov_imm64(X_SCR1, ibex_heap::ept_core::EPT_KIND_BUFFER as u64);
        a.orr_w(X_SCR3, X_SCR3, X_SCR1);
        a.ldr_w(X_SCR1, X_SCR0, 12);
        a.mov_imm64(X_TMP, 0x00FF_00FF);
        a.and_w(X_SCR1, X_SCR1, X_TMP);
        a.cmp_w(X_SCR1, X_SCR3);
        a.b_cond(ArmCond::Ne, miss);
        // Bounds check `byte_offset + byte_len <= ept.len`
        a.ldr_w(X_SCR3, X_SCR2, TA_OFF_BYTE_OFFSET as u32);
        a.ldr_w(X_SCR1, X_SCR2, TA_OFF_BYTE_LEN as u32);
        a.add_x(X_SCR1, X_SCR1, X_SCR3);
        a.ldr_w(X_TMP, X_SCR0, 8);
        a.cmp_x(X_TMP, X_SCR1);
        a.b_cond(ArmCond::Cc, miss);
        a.ldr_x(X_SCR0, X_SCR0, 0);
        a.cmp_x(X_SCR0, X_ZR);
        a.b_cond(ArmCond::Eq, miss);
        a.add_x(X_SCR0, X_SCR0, X_SCR3);
    }

    pub(super) fn checked_view(&mut self, ta: ValId, idx: ValId, kind: u8, miss: Label) {
        self.resolve_view(ta, miss);
        self.load_gp(X_SCR3, idx);
        let mut a = Arm64Asm::new(&mut self.buf);
        // GuardIndex already checked the exact signed conversion. An
        // unsigned comparison also rejects every negative index.
        a.ldr_w(X_SCR1, X_SCR2, 4);
        a.cmp_w(X_SCR3, X_SCR1);
        a.b_cond(ArmCond::Cs, miss);
        a.ldr_w(X_SCR1, X_SCR2, TA_OFF_BYTE_LEN as u32);
        match kind {
            0 => {}
            5 | 6 => a.lsr_w_imm(X_SCR1, X_SCR1, 2),
            8 => a.lsr_w_imm(X_SCR1, X_SCR1, 3),
            _ => a.b(miss),
        }
        a.cmp_w(X_SCR3, X_SCR1);
        a.b_cond(ArmCond::Cs, miss);
        a.mov_x(X_SCR2, X_SCR0);
    }

    pub(super) fn read_view(&mut self, dst: ValId, kind: u8) -> Result<(), String> {
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_w(X_SCR3, X_SCR3);
        match kind {
            8 => {
                a.add_x_lsl(X_SCR2, X_SCR2, X_SCR3, 3);
                a.ldr_d(D_SCR0, X_SCR2, 0);
            }
            5 | 6 => {
                a.add_x_lsl(X_SCR2, X_SCR2, X_SCR3, 2);
                a.ldr_w(X_SCR0, X_SCR2, 0);
                if kind == 5 {
                    a.scvtf_d_w(D_SCR0, X_SCR0);
                } else {
                    a.ucvtf_d_w(D_SCR0, X_SCR0);
                }
            }
            0 => {
                a.add_x(X_SCR2, X_SCR2, X_SCR3);
                a.ldrb_w(X_SCR0, X_SCR2, 0);
                a.scvtf_d_w(D_SCR0, X_SCR0);
            }
            _ => return Err(format!("unsupported typed array kind {kind}")),
        }
        self.store_fp(dst, D_SCR0);
        Ok(())
    }

    pub(super) fn write_view(&mut self, val: ValId, kind: u8, miss: Label) {
        self.load_fp(D_SCR0, val);
        let use_jscvt = self.use_jscvt;
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_w(X_SCR3, X_SCR3);
        match kind {
            8 => {
                a.add_x_lsl(X_SCR2, X_SCR2, X_SCR3, 3);
                a.str_d(D_SCR0, X_SCR2, 0);
            }
            5 | 6 => {
                a.add_x_lsl(X_SCR2, X_SCR2, X_SCR3, 2);
                emit_to_int32(&mut a, use_jscvt);
                a.str_w(X_SCR0, X_SCR2, 0);
            }
            0 => {
                a.add_x(X_SCR2, X_SCR2, X_SCR3);
                emit_to_int32(&mut a, use_jscvt);
                a.strb_w(X_SCR0, X_SCR2, 0);
            }
            _ => a.b(miss),
        }
    }
}

#[cfg(all(test, unix, feature = "jit", target_arch = "aarch64"))]
thread_local! {
    pub(super) static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}
