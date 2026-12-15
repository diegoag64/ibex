//! @ref LLP 0032.001#2.1 — load an ordinary numeric slot with its original deopt.
use super::*;

impl X64Emitter<'_> {
    /// Fused slot load and numeric check. A miss replays the original access.
    pub(in crate::arch) fn emit_load_obj_slot_f64(
        &mut self,
        dst: ValId,
        obj: ValId,
        slot: u16,
        deopt: u32,
    ) {
        let dlbl = self.alloc_deopt_stub(deopt);
        let other = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        let dst_xmm = match self.lir.val_loc[dst.0 as usize] {
            Loc::FpReg(r) => Some(ALLOC_FP[r as usize]),
            _ => None,
        };
        let tx = dst_xmm.unwrap_or(F_SCR0);
        let bias = self.buf.offset_number_tags && self.buf.active == Section::Hot;
        let raw = self.hir.val_ty(obj).repr == Repr::RawPtr;
        let loc = self.lir.val_loc[obj.0 as usize];
        if !raw || !matches!(loc, Loc::GpReg(_)) {
            self.load_gp(SCR0, obj);
        }
        {
            let mut a = X64Asm::new(&mut self.buf);
            if raw {
                let base = match loc {
                    Loc::GpReg(r) => ALLOC_GP[r as usize],
                    _ => SCR0,
                };
                a.mov_rm32(SCR0, base, i32::from(slot) * 4);
            } else {
                a.mov32_rr(SCR0, SCR0);
                a.mov_rm32_sib(
                    SCR0,
                    R_CAGE,
                    SCR0,
                    1,
                    (OBJ_OFF_SLOTS + slot as usize * 4) as i32,
                );
            }
            if !bias {
                a.mov32_rr(SCR1, SCR0);
                a.and32_ri(SCR1, SV_TAG_MASK);
            }
        }
        for cold in [false, true] {
            if cold {
                self.buf.set_section(Section::Far);
                self.buf.bind(other);
            }
            let mut a = X64Asm::new(&mut self.buf);
            let boxed = self.boxes_first != cold;
            let tag = if boxed {
                SV_TAG_BOXED_DOUBLE
            } else {
                SV_TAG_SMI
            };
            if bias {
                // Both arms still receive the original unsigned packed word.
                a.lea(SCR1, SCR0, -(tag as i32));
                a.test32_ri(SCR1, SV_TAG_MASK);
            } else {
                a.cmp32_ri(SCR1, tag as i32);
            }
            a.jcc(Cc::Ne, if cold { dlbl } else { other });
            if boxed {
                // @ref LLP 0032.001#2.1 — the slot read zero-extended SCR0. Fold the checked tag into the displacement.
                a.movsd_rm_sib(
                    tx,
                    R_CAGE,
                    SCR0,
                    1,
                    BD_OFF_VAL as i32 - SV_TAG_BOXED_DOUBLE as i32,
                );
            } else {
                a.sar32_imm(SCR0, 3);
                a.cvtsi2sd_r32(tx, SCR0);
            }
            if cold {
                a.jmp(lbl_done);
            }
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        if dst_xmm.is_none() {
            self.store_fp(dst, F_SCR0);
        }
    }
}
