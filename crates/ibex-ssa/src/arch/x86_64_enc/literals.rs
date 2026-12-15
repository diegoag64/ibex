use super::*;
impl X64Asm<'_> {
    // @ref LLP 0032.002#2.4 — share common high-word constants and ordinary
    // object headers. Bound the number of distinct words searched per load.
    pub(super) fn literal(&mut self, bits: u64) -> Option<Label> {
        if bits.trailing_zeros() < 48 && bits as u16 != u16::from(crate::abi::CELL_OBJECT) {
            return None;
        }
        self.shared_literal(bits)
    }

    fn shared_literal(&mut self, bits: u64) -> Option<Label> {
        let literals = self.buf.x86_literals.as_ref()?;
        if self.buf.active != super::super::Section::Hot {
            return None;
        }
        if let Some(&(_, label)) = literals.iter().find(|&&(word, _)| word == bits) {
            return Some(label);
        }
        if literals.len() == 64 {
            return None;
        }
        let label = self.buf.new_label();
        self.buf.x86_literals.as_mut()?.push((bits, label));
        Some(label)
    }

    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    /// Broadcast the eight-byte shared literal into both halves of an XMM register (SSE3).
    pub(in crate::arch) fn try_movddup_literal(&mut self, dst: Xmm, bits: u64) -> bool {
        let Some(label) = self.shared_literal(bits) else {
            return false;
        };
        self.buf.emit_u8(0xf2);
        self.rex(false, dst as u8, 0, 0);
        self.buf.emit_bytes(&[0x0f, 0x12]);
        self.emit_modrm_rip(dst as u8, label);
        true
    }
}
