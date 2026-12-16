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

    // @ref LLP 0032.002#2.4 — OR can read a shared tag directly. The
    // caller supplies a dead scratch register for the two-instruction form.
    pub(in crate::arch) fn or_literal(&mut self, dst: Gpr, bits: u64, scratch: Gpr) {
        debug_assert_ne!(dst, scratch);
        if let Some(label) = self.literal(bits)
            && std::env::var_os("IBEX_JIT_NO_LITERAL_OR").is_none()
        {
            self.rip_operand(0x0b, dst, label);
        } else {
            self.mov_ri64(scratch, bits);
            self.or_rr(dst, scratch);
        }
    }

    // @ref LLP 0032.001#2.1 — keep the indexed load separate from the
    // XOR when the expected header is already a RIP-relative operand.
    pub(in crate::arch) fn header_xor(&mut self, dst: Gpr, base: Gpr, index: Gpr, expected: u64) {
        debug_assert_ne!(dst, base);
        debug_assert_ne!(dst, index);
        if u32::try_from(expected).is_err()
            && i32::try_from(expected as i64).is_err()
            && let Some(label) = self.literal(expected)
            && std::env::var_os("IBEX_JIT_NO_HEADER_XOR").is_none()
        {
            self.mov_rm64_sib(dst, base, index, 1, 0);
            self.rip_operand(0x33, dst, label);
        } else {
            self.mov_ri64(dst, expected);
            self.xor_rm64_sib(dst, base, index, 0);
        }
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

    // @ref LLP 0032.003#2.3 — MOVDQU reads the cell after final code layout.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(in crate::arch) fn load_empty_cell(&mut self, dst: Xmm) {
        let label = self.buf.x86_empty_cell.unwrap_or_else(|| {
            let label = self.buf.new_label();
            self.buf.x86_empty_cell = Some(label);
            label
        });
        self.buf.emit_u8(0xf3);
        self.rex(false, dst as u8, 0, 0);
        self.buf.emit_bytes(&[0x0f, 0x6f]);
        self.emit_modrm_rip(dst as u8, label);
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
