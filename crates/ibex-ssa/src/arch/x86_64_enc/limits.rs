//! @ref LLP 0032.002#2.4 — memory operands for forwarded call guards.
use super::{Gpr, X64Asm};

impl X64Asm<'_> {
    // The following branch needs only the zero flag. Keep the table
    // entry full-width even though heap pointers in the cage are 32-bit.
    pub(in crate::arch) fn test_entry(&mut self, tmp: Gpr, table: Gpr, id: u32) {
        let disp = id as i32 * 8;
        if self.buf.direct_limits {
            self.rex(true, 0, 0, self.gpr_code(table));
            self.buf.emit_u8(0x83);
            self.emit_modrm_disp(7, table, disp);
            self.buf.emit_u8(0);
        } else {
            self.mov_rm64(tmp, table, disp);
            self.test_rr(tmp, tmp);
        }
    }

    pub(in crate::arch) fn test_hotness(&mut self, tmp: Gpr, table: Gpr, id: u32) {
        let disp = id as i32 * 2;
        if self.buf.direct_limits {
            self.cmp16_mi8(table, disp, -1);
        } else {
            self.movzx_rm16(tmp, table, disp);
            self.cmp32_ri(tmp, 0xffff);
        }
    }

    pub(in crate::arch) fn check_end(&mut self, ptr: Gpr, tmp: Gpr, vm: Gpr, disp: i32) {
        if self.buf.direct_limits {
            self.cmp_rm64(ptr, vm, disp);
        } else {
            self.mov_rm64(tmp, vm, disp);
            self.cmp_rr(ptr, tmp);
        }
    }

    pub(in crate::arch) fn xor64_ri(&mut self, dst: Gpr, imm: i32) {
        self.rex(true, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0x81);
        self.buf.emit_u8(0xf0 | self.gpr_lo(dst));
        self.buf.emit_i32(imm);
    }

    // Operand-size override precedes REX. Sign extension of the
    // byte immediate compares all 16 bits, including the high byte.
    pub(in crate::arch) fn cmp16_mi8(&mut self, base: Gpr, disp: i32, value: i8) {
        self.buf.emit_u8(0x66);
        self.rex(false, 0, 0, self.gpr_code(base));
        self.buf.emit_u8(0x83);
        self.emit_modrm_disp(7, base, disp);
        self.buf.emit_u8(value as u8);
    }

    pub(in crate::arch) fn cmp64_mi(&mut self, base: Gpr, disp: i32, value: i32) {
        self.rex(true, 0, 0, self.gpr_code(base));
        self.buf.emit_u8(0x81);
        self.emit_modrm_disp(7, base, disp);
        self.buf.emit_i32(value);
    }

    pub(in crate::arch) fn sub32_mi8(&mut self, base: Gpr, disp: i32, value: i8) {
        self.rex(false, 0, 0, self.gpr_code(base));
        self.buf.emit_u8(0x83);
        self.emit_modrm_disp(5, base, disp);
        self.buf.emit_u8(value as u8);
    }
}

#[cfg(test)]
#[test]
fn guard_widths_and_addresses() {
    use super::{CodeBuf, Gpr::*};
    let mut buf = CodeBuf {
        direct_limits: true,
        ..CodeBuf::new()
    };
    let mut a = X64Asm::new(&mut buf);
    a.xor64_ri(R11, 0x00ff_fb00);
    a.cmp64_mi(R12, 292, 256);
    a.sub32_mi8(R12, 228, 7);
    a.test_entry(R11, R12, 16);
    a.test_hotness(R11, R13, 0);
    a.check_end(Rax, R11, R12, 48);
    a.test_entry(Rax, Rdx, 0);
    a.test_hotness(R11, Rax, 64);
    assert_eq!(
        buf.hot,
        [
            0x49, 0x81, 0xf3, 0, 0xfb, 0xff, 0, // xor r11, 0xfffb00
            0x49, 0x81, 0xbc, 0x24, 36, 1, 0, 0, 0, 1, 0, 0, // qword [r12 + 292], 256
            0x41, 0x83, 0xac, 0x24, 228, 0, 0, 0, 7, // dword [r12 + 228], 7
            0x49, 0x83, 0xbc, 0x24, 128, 0, 0, 0, 0, // qword [r12 + 128], 0
            0x66, 0x41, 0x83, 0x7d, 0, 0xff, // word [r13], -1
            0x49, 0x3b, 0x44, 0x24, 48, // rax, [r12 + 48]
            0x48, 0x83, 0x3a, 0, // qword [rdx], 0
            0x66, 0x83, 0xb8, 128, 0, 0, 0, 0xff, // word [rax + 128], -1
        ]
    );
}
