//! @ref LLP 0032.002#2.4 — read the tag and payload of an adjacent private slot.
use super::{Gpr, X64Asm};

impl X64Asm<'_> {
    /// Read a private native spill or traced SSA root slot.
    pub(in crate::arch) fn mov_private_slot64(&mut self, dst: Gpr, base: Gpr, disp: i32) {
        debug_assert!(matches!(base, Gpr::Rbp | Gpr::R15));
        self.mov_rm64(dst, base, disp);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if self.buf.memory_tags && self.buf.active == crate::arch::Section::Hot && dst == Gpr::Rax {
            self.buf.tag_slot = Some((self.buf.hot_cursor(), base, disp));
        }
    }

    // @ref LLP 0032.002#2.4 — two adjacent reads of the same private tagged value.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(in crate::arch) fn compare_slot_tag(&mut self, tag: u64) -> bool {
        let Some((cursor, base, disp)) = self.buf.tag_slot else {
            return false;
        };
        if self.buf.active != crate::arch::Section::Hot || self.buf.hot_cursor() != cursor {
            return false;
        }
        let Some(word_disp) = disp.checked_add(6) else {
            return false;
        };
        let word = (tag >> 48) as i16;
        self.buf.emit_u8(0x66);
        self.rex(false, 0, 0, self.gpr_code(base));
        if let Ok(imm) = i8::try_from(word) {
            self.buf.emit_u8(0x83);
            self.emit_modrm_disp(7, base, word_disp);
            self.buf.emit_u8(imm as u8);
        } else {
            self.buf.emit_u8(0x81);
            self.emit_modrm_disp(7, base, word_disp);
            self.buf.emit_bytes(&word.to_le_bytes());
        }
        true
    }
}
