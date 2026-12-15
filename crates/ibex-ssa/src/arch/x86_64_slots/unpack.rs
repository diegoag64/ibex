//! Inline tag probes for packed field reads.
use super::*;
use crate::arch::x86_64::F_SCR0;

pub(super) fn second_tag_enabled(poly: bool) -> bool {
    std::env::var_os("IBEX_JIT_NO_SECOND_TAG").is_none()
        && std::env::var_os("IBEX_JIT_NO_INLINE_OBJECT").is_none()
        && (!poly || std::env::var_os("IBEX_JIT_NO_POLY_OBJECT").is_none())
}

pub(super) fn smi(a: &mut X64Asm<'_>) {
    a.sar32_imm(SCR0, 3);
    a.cvtsi2sd_r32(F_SCR0, SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR0);
}

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
impl X64Emitter<'_> {
    // @ref LLP 0032.003#2.2 — rooted field reads prefer the live object tag.
    pub(super) fn try_unpack_root_field(&mut self, dst: ValId) -> bool {
        if !matches!(self.lir.val_loc[dst.0 as usize], crate::lir::Loc::RootSlot(_))
            || std::env::var_os("IBEX_JIT_NO_ROOT_FIELD_ORDER").is_some()
        {
            return false;
        }
        let done = self.buf.new_label();
        root_field_tags(&mut X64Asm::new(&mut self.buf), done);
        self.emit_unpack_sv_scr0();
        self.buf.bind(done);
        true
    }
}

// Both successful arms jump to done. Every other tag falls through with
// the original packed word in SCR0 for the shared decoder.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
fn root_field_tags(a: &mut X64Asm<'_>, done: crate::arch::Label) {
    const { assert!(SV_TAG_MASK == 7 && SV_TAG_OBJECT == 0 && SV_TAG_SMI == 4) }
    let not_object = a.buf.new_label();
    let other = a.buf.new_label();
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, not_object);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    a.jmp(done);
    a.buf.bind(not_object);
    // Among the seven nonzero tags, only the Smi has both low bits clear.
    a.test32_ri(SCR0, SV_TAG_MASK & !SV_TAG_SMI);
    a.jcc(Cc::Ne, other);
    smi(a);
    a.jmp(done);
    a.buf.bind(other);
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
mod tests;
