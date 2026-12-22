//! Low-level x86-64 machine-code instruction encoder primitives (`arch/x86_64_enc.rs`).
//!
//! Kept in a dedicated file alongside `arch/x86_64.rs` so both stay well under the 1,500-line cap.

use super::{CodeBuf, FixupKind, Label};

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
mod limits;
mod private_slot;
mod literals;

/// x86-64 64-bit general-purpose register encoding (`0..=15`).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Gpr {
    Rax = 0,
    Rcx = 1,
    Rdx = 2,
    Rbx = 3,
    Rsp = 4,
    Rbp = 5,
    Rsi = 6,
    Rdi = 7,
    R8 = 8,
    R9 = 9,
    R10 = 10,
    R11 = 11,
    R12 = 12,
    R13 = 13,
    R14 = 14,
    R15 = 15,
}

/// x86-64 XMM register encoding (`0..=15`).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Xmm {
    Xmm0 = 0,
    Xmm1 = 1,
    Xmm2 = 2,
    Xmm3 = 3,
    Xmm4 = 4,
    Xmm5 = 5,
    Xmm6 = 6,
    Xmm7 = 7,
    Xmm8 = 8,
    Xmm9 = 9,
    Xmm10 = 10,
    Xmm11 = 11,
    Xmm12 = 12,
    Xmm13 = 13,
    Xmm14 = 14,
    Xmm15 = 15,
}

/// x86-64 condition codes (`0x0..=0xF`).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Cc {
    O = 0x0,  // signed overflow (OF=1)
    B = 0x2,  // unsigned < (CF=1)
    Ae = 0x3, // unsigned >= (CF=0)
    E = 0x4,  // == (ZF=1)
    Ne = 0x5, // != (ZF=0)
    Be = 0x6, // unsigned <= (CF=1 || ZF=1)
    A = 0x7,  // unsigned > (CF=0 && ZF=0)
    P = 0xA,  // parity / unordered NaN (PF=1)
    Np = 0xB, // not parity (PF=0)
    L = 0xC,  // signed <
    Ge = 0xD, // signed >=
    Le = 0xE, // signed <=
    G = 0xF,  // signed >
}

pub struct X64Asm<'a> {
    pub buf: &'a mut CodeBuf,
}

// @ref LLP 0032.002#2.4 — private record code may use low XMM registers
// unallocated anywhere in the function. XMM0 and XMM1 serve the fixed ABI.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
fn record_fp_scratch(used: u16) -> [Xmm; 2] {
    use super::x86_64::{ALLOC_FP, F_SCR0, F_SCR1};
    let mut free = ALLOC_FP[2..8].iter().rev().copied()
        .filter(|&reg| used & (1 << reg as u8) == 0);
    [free.next().unwrap_or(F_SCR0), free.next().unwrap_or(F_SCR1)]
}

impl CodeBuf {
    pub(super) fn for_x86_64(_lir: &crate::lir::LirFunction, _capture_layout: bool) -> Self {
        let buf = Self::new();
        // @ref LLP 0032.002#2.4 — a reserved walk emits clusters of
        // equality guards alongside local branches and small tag masks.
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let walk = _lir.forward.as_ref().and_then(|f| f.dispatch).is_some_and(|d| d.reserved())
            && std::env::var_os("IBEX_JIT_NO_WALK_ENCODING").is_none();
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        // @ref LLP 0032.002#2.4 — read-only comparison paths repeat tag
        // masks, header words and branches to the same uncommitted exit.
        let dense = _lir.loop_methods.iter().any(|s| s.has_decisions())
            && std::env::var_os("IBEX_JIT_NO_DECISION_FACTS").is_none();
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let guards = (walk || dense || !_lir.pairs.is_empty())
            && std::env::var_os("IBEX_JIT_NO_SHORT_GUARDS").is_none();
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let nearby_jumps = (walk || _lir.pairs.iter().any(|site| site.constructs_record()))
            && std::env::var_os("IBEX_JIT_NO_NEARBY_JUMPS").is_none();
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let local_vm_base = !_lir.pairs.is_empty() && std::env::var_os("IBEX_JIT_NO_LOCAL_VM_BASE").is_none();
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let buf = Self {
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            loop_records: std::env::var_os("IBEX_JIT_NO_LOOP_RECORDS").is_none(),
            chain_lookups: std::env::var_os("IBEX_JIT_NO_CHAIN_LOOKUPS").is_none(),
            memory_tags: _lir.memory_tags,
            cold_replay: std::env::var_os("IBEX_JIT_NO_COLD_REPLAY").is_none(),
            // Private visitor replay also reserves XMM2..7 outside the LIR.
            record_fp: if !_lir.pairs.is_empty() && _lir.leaf_copy.is_none()
                && std::env::var_os("IBEX_JIT_NO_RECORD_FP").is_none()
            {
                record_fp_scratch(_lir.used_fp_mask)
            } else {
                buf.record_fp
            },
            local_vm_base,
            local_cage_rbx: local_vm_base && std::env::var_os("IBEX_JIT_NO_CAGE_RBX").is_none(),
            offset_number_tags: !_lir.pairs.is_empty()
                && std::env::var_os("IBEX_JIT_NO_OFFSET_NUMBER_TAGS").is_none(),
            checked_chain_nulls: !_lir.pairs.is_empty()
                && std::env::var_os("IBEX_JIT_NO_CHECKED_CHAIN_NULLS").is_none(),
            x86_literals: ((dense || !_lir.pairs.is_empty())
                && std::env::var_os("IBEX_JIT_NO_SHARED_LITERALS").is_none())
            .then(Vec::new),
            compact_immediates: (dense || walk || !_lir.pairs.is_empty())
                && std::env::var_os("IBEX_JIT_NO_COMPACT_IMMEDIATES").is_none(),
            direct_limits: _lir.pairs.iter().any(|site| site.forwards_constructor())
                && std::env::var_os("IBEX_JIT_NO_DIRECT_LIMITS").is_none(),
            factory_checks: _lir.pairs.iter().any(|site| site.forwards_constructor())
                && std::env::var_os("IBEX_JIT_NO_FACTORY_CHECKS").is_none(),
            nearby_jumps,
            // @ref LLP 0029#3.3 — only train large bodies with forwarded constructors.
            layout_stops: (_capture_layout && nearby_jumps
                && _lir.pairs.iter().any(|site| site.forwards_constructor()))
                .then(Vec::new),
            short_guards: guards && (dense || !_lir.pairs.is_empty()),
            walk_guards: guards && walk,
            ..buf
        };
        buf
    }
}

impl<'a> X64Asm<'a> {
    // @ref LLP 0032.002#2.4 — place ordinary replay behind the checked record call.
    pub fn begin_replay(&mut self, miss: Label, join: Label) {
        use super::Section;
        if self.buf.cold_replay && self.buf.active == Section::Hot {
            // A nested replay already emits into the outer replay stream.
            self.buf.replay_join = Some(join);
            self.buf.active = Section::Replay;
        } else {
            self.jmp(join);
        }
        self.buf.bind(miss);
    }

    pub fn new(buf: &'a mut CodeBuf) -> Self {
        Self { buf }
    }

    // @ref LLP 0032.002#2.4 — rotate only GPR encodings, including REX.
    #[inline]
    fn gpr_code(&self, reg: Gpr) -> u8 {
        match reg {
            Gpr::R12 if self.buf.local_vm_base => Gpr::R14 as u8,
            Gpr::R14 if self.buf.local_cage_rbx => Gpr::Rbx as u8,
            Gpr::R14 if self.buf.local_vm_base => Gpr::R12 as u8,
            Gpr::Rbx if self.buf.local_cage_rbx => Gpr::R12 as u8,
            _ => reg as u8,
        }
    }

    #[inline]
    fn gpr_lo(&self, reg: Gpr) -> u8 {
        self.gpr_code(reg) & 7
    }

    #[inline]
    fn reg_pair(&self, reg: Gpr, rm: Gpr) -> u8 {
        0xc0 | (self.gpr_lo(reg) << 3) | self.gpr_lo(rm)
    }

    #[inline]
    fn rex(&mut self, w: bool, r: u8, x: u8, b: u8) {
        let mut byte = 0x40u8;
        if w { byte |= 0x08; }
        if (r & 8) != 0 { byte |= 0x04; }
        if (x & 8) != 0 { byte |= 0x02; }
        if (b & 8) != 0 { byte |= 0x01; }
        if byte != 0x40 {
            self.buf.emit_u8(byte);
        }
    }

    #[inline]
    fn rex_force(&mut self, w: bool, r: u8, x: u8, b: u8) {
        let mut byte = 0x40u8;
        if w { byte |= 0x08; }
        if (r & 8) != 0 { byte |= 0x04; }
        if (x & 8) != 0 { byte |= 0x02; }
        if (b & 8) != 0 { byte |= 0x01; }
        self.buf.emit_u8(byte);
    }

    /// Emit ModRM + SIB + disp for `[base + disp]`.
    fn emit_modrm_disp(&mut self, reg: u8, base: Gpr, disp: i32) {
        let r = reg & 7;
        let b = self.gpr_lo(base);
        let needs_sib = b == 4; // rsp / r12
        if disp == 0 && b != 5 {
            // rbp / r13 requires disp8=0
            self.buf.emit_u8((r << 3) | b);
            if needs_sib {
                self.buf.emit_u8(0x24);
            }
        } else if (-128..=127).contains(&disp) {
            self.buf.emit_u8(0x40 | (r << 3) | b);
            if needs_sib {
                self.buf.emit_u8(0x24);
            }
            self.buf.emit_u8(disp as i8 as u8);
        } else {
            self.buf.emit_u8(0x80 | (r << 3) | b);
            if needs_sib {
                self.buf.emit_u8(0x24);
            }
            self.buf.emit_i32(disp);
        }
    }

    /// Emit ModRM + SIB + disp for `[base + idx * scale + disp]` (`scale` in `{1,2,4,8}`, `idx != Rsp`).
    fn emit_modrm_sib(&mut self, reg: u8, base: Gpr, idx: Gpr, scale: u8, disp: i32) {
        debug_assert!(idx != Gpr::Rsp);
        let r = reg & 7;
        let b = self.gpr_lo(base);
        let ix = self.gpr_lo(idx);
        let sc = match scale {
            1 => 0u8,
            2 => 1u8,
            4 => 2u8,
            8 => 3u8,
            _ => panic!("bad SIB scale {scale}"),
        };
        let sib = (sc << 6) | (ix << 3) | b;
        if disp == 0 && b != 5 {
            self.buf.emit_u8((r << 3) | 4);
            self.buf.emit_u8(sib);
        } else if (-128..=127).contains(&disp) {
            self.buf.emit_u8(0x40 | (r << 3) | 4);
            self.buf.emit_u8(sib);
            self.buf.emit_u8(disp as i8 as u8);
        } else {
            self.buf.emit_u8(0x80 | (r << 3) | 4);
            self.buf.emit_u8(sib);
            self.buf.emit_i32(disp);
        }
    }

    pub fn push(&mut self, r: Gpr) {
        self.rex(false, 0, 0, self.gpr_code(r));
        self.buf.emit_u8(0x50 | self.gpr_lo(r));
    }

    pub fn pop(&mut self, r: Gpr) {
        self.rex(false, 0, 0, self.gpr_code(r));
        self.buf.emit_u8(0x58 | self.gpr_lo(r));
    }

    pub fn ret(&mut self) {
        self.buf.emit_u8(0xC3);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if self.buf.active == super::Section::Hot
            && let Some(stops) = &mut self.buf.layout_stops
        {
            stops.push(self.buf.hot.len());
        }
    }

    pub fn mov_rr(&mut self, dst: Gpr, src: Gpr) {
        if dst == src {
            return;
        }
        self.rex(true, self.gpr_code(src), 0, self.gpr_code(dst));
        self.buf.emit_u8(0x89);
        self.buf.emit_u8(self.reg_pair(src, dst));
    }

    pub(super) fn xchg_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(true, self.gpr_code(src), 0, self.gpr_code(dst));
        self.buf.emit_u8(0x87);
        self.buf.emit_u8(self.reg_pair(src, dst));
    }

    pub fn mov32_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(false, self.gpr_code(src), 0, self.gpr_code(dst));
        self.buf.emit_u8(0x89);
        self.buf.emit_u8(self.reg_pair(src, dst));
    }

    pub fn mov_ri64(&mut self, dst: Gpr, imm: u64) {
        if imm == 0 {
            self.xor32_rr(dst, dst);
        } else if imm <= u32::MAX as u64 {
            self.rex(false, 0, 0, self.gpr_code(dst));
            self.buf.emit_u8(0xB8 | self.gpr_lo(dst));
            self.buf.emit_u32(imm as u32);
        } else if (imm as i64) >= i32::MIN as i64 && (imm as i64) <= i32::MAX as i64 {
            self.rex(true, 0, 0, self.gpr_code(dst));
            self.buf.emit_u8(0xC7);
            self.buf.emit_u8(0xC0 | self.gpr_lo(dst));
            self.buf.emit_i32(imm as i32);
        } else if let Some(literal) = self.literal(imm) {
            self.rip_operand(0x8b, dst, literal);
        } else {
            self.rex(true, 0, 0, self.gpr_code(dst));
            self.buf.emit_u8(0xB8 | self.gpr_lo(dst));
            self.buf.emit_u64(imm);
        }
    }

    pub fn mov_ri32(&mut self, dst: Gpr, imm: i32) {
        if imm == 0 {
            self.xor32_rr(dst, dst);
        } else {
            self.rex(false, 0, 0, self.gpr_code(dst));
            self.buf.emit_u8(0xB8 | self.gpr_lo(dst));
            self.buf.emit_u32(imm as u32);
        }
    }

    pub fn mov_rm64(&mut self, dst: Gpr, base: Gpr, disp: i32) {
        self.rex(true, self.gpr_code(dst), 0, self.gpr_code(base));
        self.buf.emit_u8(0x8B);
        self.emit_modrm_disp(self.gpr_lo(dst), base, disp);
    }

    pub fn mov_rm32(&mut self, dst: Gpr, base: Gpr, disp: i32) {
        self.rex(false, self.gpr_code(dst), 0, self.gpr_code(base));
        self.buf.emit_u8(0x8B);
        self.emit_modrm_disp(self.gpr_lo(dst), base, disp);
    }

    pub fn movzx_rm8(&mut self, dst: Gpr, base: Gpr, disp: i32) {
        self.rex(false, self.gpr_code(dst), 0, self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0xB6]);
        self.emit_modrm_disp(self.gpr_lo(dst), base, disp);
    }

    pub fn movzx_rm16(&mut self, dst: Gpr, base: Gpr, disp: i32) {
        self.rex(false, self.gpr_code(dst), 0, self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0xB7]);
        self.emit_modrm_disp(self.gpr_lo(dst), base, disp);
    }

    pub fn movzx_rm8_sib(&mut self, dst: Gpr, base: Gpr, idx: Gpr, scale: u8, disp: i32) {
        self.rex(false, self.gpr_code(dst), self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0xB6]);
        self.emit_modrm_sib(self.gpr_lo(dst), base, idx, scale, disp);
    }

    pub fn movzx_rm16_sib(&mut self, dst: Gpr, base: Gpr, idx: Gpr, scale: u8, disp: i32) {
        self.rex(false, self.gpr_code(dst), self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0xB7]);
        self.emit_modrm_sib(self.gpr_lo(dst), base, idx, scale, disp);
    }

    pub fn mov_mr8_sib(&mut self, base: Gpr, idx: Gpr, scale: u8, disp: i32, src: Gpr) {
        self.rex_force(false, self.gpr_code(src), self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_u8(0x88);
        self.emit_modrm_sib(self.gpr_lo(src), base, idx, scale, disp);
    }

    pub fn mov_mr16_sib(&mut self, base: Gpr, idx: Gpr, scale: u8, disp: i32, src: Gpr) {
        self.buf.emit_u8(0x66);
        self.rex(false, self.gpr_code(src), self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_u8(0x89);
        self.emit_modrm_sib(self.gpr_lo(src), base, idx, scale, disp);
    }

    /// `rol r16, 8` (16-bit byte swap for big-endian `DataView.getUint16` / `setUint16`!).
    pub fn rol16_8(&mut self, dst: Gpr) {
        self.buf.emit_u8(0x66);
        self.rex(false, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0xC1);
        self.buf.emit_u8(0xC0 | self.gpr_lo(dst));
        self.buf.emit_u8(8);
    }

    /// `bswap r64` (64-bit byte swap for big-endian `DataView.getFloat64` / `setFloat64`!).
    pub fn bswap64(&mut self, dst: Gpr) {
        self.rex(true, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0x0F);
        self.buf.emit_u8(0xC8 | self.gpr_lo(dst));
    }

    pub fn prefetch_t0(&mut self, base: Gpr, idx: Gpr) {
        self.rex(false, 1, self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0x18]);
        self.emit_modrm_sib(1, base, idx, 1, 0);
    }

    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub fn prefetch_w(&mut self, base: Gpr, idx: Gpr, disp: i32) {
        self.rex(false, 1, self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0x0D]);
        self.emit_modrm_sib(1, base, idx, 1, disp);
    }

    pub fn mov_rm32_sib(&mut self, dst: Gpr, base: Gpr, idx: Gpr, scale: u8, disp: i32) {
        self.rex(false, self.gpr_code(dst), self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_u8(0x8B);
        self.emit_modrm_sib(self.gpr_lo(dst), base, idx, scale, disp);
    }

    pub fn mov_rm64_sib(&mut self, dst: Gpr, base: Gpr, idx: Gpr, scale: u8, disp: i32) {
        self.rex(true, self.gpr_code(dst), self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_u8(0x8B);
        self.emit_modrm_sib(self.gpr_lo(dst), base, idx, scale, disp);
    }

    pub fn mov_mr64(&mut self, base: Gpr, disp: i32, src: Gpr) {
        self.rex(true, self.gpr_code(src), 0, self.gpr_code(base));
        self.buf.emit_u8(0x89);
        self.emit_modrm_disp(self.gpr_lo(src), base, disp);
    }

    pub fn mov_mr32(&mut self, base: Gpr, disp: i32, src: Gpr) {
        self.rex(false, self.gpr_code(src), 0, self.gpr_code(base));
        self.buf.emit_u8(0x89);
        self.emit_modrm_disp(self.gpr_lo(src), base, disp);
    }

    pub fn mov_mr32_sib(&mut self, base: Gpr, idx: Gpr, scale: u8, disp: i32, src: Gpr) {
        self.rex(false, self.gpr_code(src), self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_u8(0x89);
        self.emit_modrm_sib(self.gpr_lo(src), base, idx, scale, disp);
    }

    pub fn mov_mr64_sib(&mut self, base: Gpr, idx: Gpr, scale: u8, disp: i32, src: Gpr) {
        self.rex(true, self.gpr_code(src), self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_u8(0x89);
        self.emit_modrm_sib(self.gpr_lo(src), base, idx, scale, disp);
    }

    pub fn or32_ri(&mut self, dst: Gpr, imm: u32) {
        self.logical32_ri(dst, 1, imm);
    }

    pub fn lea(&mut self, dst: Gpr, base: Gpr, disp: i32) {
        self.rex(true, self.gpr_code(dst), 0, self.gpr_code(base));
        self.buf.emit_u8(0x8D);
        self.emit_modrm_disp(self.gpr_lo(dst), base, disp);
    }

    pub fn lea_sib(&mut self, dst: Gpr, base: Gpr, idx: Gpr, scale: u8, disp: i32) {
        self.rex(true, self.gpr_code(dst), self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_u8(0x8D);
        self.emit_modrm_sib(self.gpr_lo(dst), base, idx, scale, disp);
    }

    pub fn add_ri32(&mut self, dst: Gpr, imm: i32) {
        if imm == 0 {
            return;
        }
        self.rex(true, 0, 0, self.gpr_code(dst));
        if (-128..=127).contains(&imm) {
            self.buf.emit_u8(0x83);
            self.buf.emit_u8(0xC0 | self.gpr_lo(dst));
            self.buf.emit_u8(imm as i8 as u8);
        } else {
            self.buf.emit_u8(0x81);
            self.buf.emit_u8(0xC0 | self.gpr_lo(dst));
            self.buf.emit_i32(imm);
        }
    }

    pub fn sub_ri32(&mut self, dst: Gpr, imm: i32) {
        if imm == 0 {
            return;
        }
        self.rex(true, 0, 0, self.gpr_code(dst));
        if (-128..=127).contains(&imm) {
            self.buf.emit_u8(0x83);
            self.buf.emit_u8(0xE8 | self.gpr_lo(dst));
            self.buf.emit_u8(imm as i8 as u8);
        } else {
            self.buf.emit_u8(0x81);
            self.buf.emit_u8(0xE8 | self.gpr_lo(dst));
            self.buf.emit_i32(imm);
        }
    }

    /// `lea dst, [rip + target_label]` (7-byte RIP-relative address load, position-independent!).
    pub fn lea_rip_label(&mut self, dst: Gpr, target: Label) {
        self.rip_operand(0x8d, dst, target);
    }

    fn rip_operand(&mut self, opcode: u8, dst: Gpr, target: Label) {
        self.rex(true, self.gpr_code(dst), 0, 0);
        self.buf.emit_u8(opcode);
        self.emit_modrm_rip(self.gpr_lo(dst), target);
    }

    fn emit_modrm_rip(&mut self, reg: u8, target: Label) {
        self.buf.emit_u8(((reg & 7) << 3) | 0x05);
        let patch_off = self.buf.cur_buf().len();
        self.buf.emit_i32(0);
        self.buf.record_fixup(patch_off, target, FixupKind::X86Rel32);
    }

    pub fn add_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(true, self.gpr_code(src), 0, self.gpr_code(dst));
        self.buf.emit_u8(0x01);
        self.buf.emit_u8(self.reg_pair(src, dst));
    }

    pub fn or_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(true, self.gpr_code(src), 0, self.gpr_code(dst));
        self.buf.emit_u8(0x09);
        self.buf.emit_u8(self.reg_pair(src, dst));
    }

    pub fn and_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(true, self.gpr_code(src), 0, self.gpr_code(dst));
        self.buf.emit_u8(0x21);
        self.buf.emit_u8(self.reg_pair(src, dst));
    }

    pub fn xor32_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(false, self.gpr_code(src), 0, self.gpr_code(dst));
        self.buf.emit_u8(0x31);
        self.buf.emit_u8(self.reg_pair(src, dst));
    }

    pub fn add32_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(false, self.gpr_code(src), 0, self.gpr_code(dst));
        self.buf.emit_u8(0x01);
        self.buf.emit_u8(self.reg_pair(src, dst));
    }

    pub fn sub_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(true, self.gpr_code(src), 0, self.gpr_code(dst));
        self.buf.emit_u8(0x29);
        self.buf.emit_u8(self.reg_pair(src, dst));
    }

    pub fn sub32_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(false, self.gpr_code(src), 0, self.gpr_code(dst));
        self.buf.emit_u8(0x29);
        self.buf.emit_u8(self.reg_pair(src, dst));
    }

    pub fn and32_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(false, self.gpr_code(src), 0, self.gpr_code(dst));
        self.buf.emit_u8(0x21);
        self.buf.emit_u8(self.reg_pair(src, dst));
    }

    pub fn or32_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(false, self.gpr_code(src), 0, self.gpr_code(dst));
        self.buf.emit_u8(0x09);
        self.buf.emit_u8(self.reg_pair(src, dst));
    }

    pub fn lzcnt32_rr(&mut self, dst: Gpr, src: Gpr) {
        self.buf.emit_u8(0xF3);
        self.rex(false, self.gpr_code(dst), 0, self.gpr_code(src));
        self.buf.emit_bytes(&[0x0F, 0xBD]);
        self.buf.emit_u8(self.reg_pair(dst, src));
    }

    pub fn imul64_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(true, self.gpr_code(dst), 0, self.gpr_code(src));
        self.buf.emit_bytes(&[0x0F, 0xAF]);
        self.buf.emit_u8(self.reg_pair(dst, src));
    }

    pub fn imul32_rr(&mut self, dst: Gpr, src: Gpr) {
        self.rex(false, self.gpr_code(dst), 0, self.gpr_code(src));
        self.buf.emit_bytes(&[0x0F, 0xAF]);
        self.buf.emit_u8(self.reg_pair(dst, src));
    }

    pub fn imul32_rri(&mut self, dst: Gpr, src: Gpr, imm: u32) {
        self.rex(false, self.gpr_code(dst), 0, self.gpr_code(src));
        self.buf.emit_u8(0x69);
        self.buf.emit_u8(self.reg_pair(dst, src));
        self.buf.emit_u32(imm);
    }

    pub fn not32(&mut self, dst: Gpr) {
        self.rex(false, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0xF7);
        self.buf.emit_u8(0xD0 | self.gpr_lo(dst));
    }

    pub fn shl32_cl(&mut self, dst: Gpr) {
        self.rex(false, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0xD3);
        self.buf.emit_u8(0xE0 | self.gpr_lo(dst));
    }

    pub fn sar32_cl(&mut self, dst: Gpr) {
        self.rex(false, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0xD3);
        self.buf.emit_u8(0xF8 | self.gpr_lo(dst));
    }

    pub fn shr32_cl(&mut self, dst: Gpr) {
        self.rex(false, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0xD3);
        self.buf.emit_u8(0xE8 | self.gpr_lo(dst));
    }

    pub fn sar_imm(&mut self, dst: Gpr, imm: u8) {
        self.rex(true, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0xC1);
        self.buf.emit_u8(0xF8 | self.gpr_lo(dst));
        self.buf.emit_u8(imm);
    }

    pub fn sar32_imm(&mut self, dst: Gpr, imm: u8) {
        self.rex(false, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0xC1);
        self.buf.emit_u8(0xF8 | self.gpr_lo(dst));
        self.buf.emit_u8(imm);
    }

    // BTC r64, 63 toggles the sign. BTR r64, 63 clears it.
    pub(super) fn float_sign(&mut self, dst: Gpr, toggle: bool) {
        self.rex(true, 0, 0, self.gpr_code(dst));
        let op = if toggle { 0xf8 } else { 0xf0 };
        self.buf.emit_bytes(&[0x0f, 0xba, op | self.gpr_lo(dst), 63]);
    }

    pub fn ror_imm(&mut self, dst: Gpr, imm: u8) {
        self.rex(true, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0xC1);
        self.buf.emit_u8(0xC8 | self.gpr_lo(dst));
        self.buf.emit_u8(imm);
    }

    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(super) fn ror32_imm(&mut self, dst: Gpr, imm: u8) {
        self.rex(false, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0xC1);
        self.buf.emit_u8(0xC8 | self.gpr_lo(dst));
        self.buf.emit_u8(imm);
    }

    pub fn shr32_imm(&mut self, dst: Gpr, imm: u8) {
        self.rex(false, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0xC1);
        self.buf.emit_u8(0xE8 | self.gpr_lo(dst));
        self.buf.emit_u8(imm);
    }

    pub fn shl32_imm(&mut self, dst: Gpr, imm: u8) {
        self.rex(false, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0xC1);
        self.buf.emit_u8(0xE0 | self.gpr_lo(dst));
        self.buf.emit_u8(imm);
    }

    pub fn shl_imm(&mut self, dst: Gpr, imm: u8) {
        self.rex(true, 0, 0, self.gpr_code(dst));
        self.buf.emit_u8(0xC1);
        self.buf.emit_u8(0xE0 | self.gpr_lo(dst));
        self.buf.emit_u8(imm);
    }

    pub fn and32_ri(&mut self, dst: Gpr, imm: u32) {
        self.logical32_ri(dst, 4, imm);
    }

    fn logical32_ri(&mut self, dst: Gpr, extension: u8, imm: u32) {
        self.rex(false, 0, 0, self.gpr_code(dst));
        let operand = 0xc0 | (extension << 3) | self.gpr_lo(dst);
        if self.compact_immediate() && let Ok(short) = i8::try_from(imm as i32) {
            self.buf.emit_bytes(&[0x83, operand, short as u8]);
        } else {
            self.buf.emit_bytes(&[0x81, operand]);
            self.buf.emit_u32(imm);
        }
    }

    pub fn test_rr(&mut self, a: Gpr, b: Gpr) {
        self.rex(true, self.gpr_code(b), 0, self.gpr_code(a));
        self.buf.emit_u8(0x85);
        self.buf.emit_u8(self.reg_pair(b, a));
    }

    pub fn cmp_rr(&mut self, a: Gpr, b: Gpr) {
        self.rex(true, self.gpr_code(b), 0, self.gpr_code(a));
        self.buf.emit_u8(0x39);
        self.buf.emit_u8(self.reg_pair(b, a));
    }

    pub fn cmov32(&mut self, cc: Cc, dst: Gpr, src: Gpr) {
        self.rex(false, self.gpr_code(dst), 0, self.gpr_code(src));
        self.buf.emit_bytes(&[0x0F, 0x40 | (cc as u8)]);
        self.buf.emit_u8(self.reg_pair(dst, src));
    }

    pub fn cmov64(&mut self, cc: Cc, dst: Gpr, src: Gpr) {
        self.rex(true, self.gpr_code(dst), 0, self.gpr_code(src));
        self.buf.emit_bytes(&[0x0F, 0x40 | (cc as u8)]);
        self.buf.emit_u8(self.reg_pair(dst, src));
    }

    pub fn cmp32_rr(&mut self, a: Gpr, b: Gpr) {
        self.rex(false, self.gpr_code(b), 0, self.gpr_code(a));
        self.buf.emit_u8(0x39);
        self.buf.emit_u8(self.reg_pair(b, a));
    }

    pub fn cmp8_ri(&mut self, a: Gpr, imm: u8) {
        self.rex_force(false, 0, 0, self.gpr_code(a));
        self.buf.emit_u8(0x80);
        self.buf.emit_u8(0xF8 | self.gpr_lo(a));
        self.buf.emit_u8(imm);
    }

    pub fn sub_rm32(&mut self, lhs: Gpr, base: Gpr, disp: i32) {
        self.rex(false, self.gpr_code(lhs), 0, self.gpr_code(base));
        self.buf.emit_u8(0x2B);
        self.emit_modrm_disp(self.gpr_lo(lhs), base, disp);
    }

    pub fn cmp_rm32(&mut self, lhs: Gpr, base: Gpr, disp: i32) {
        self.rex(false, self.gpr_code(lhs), 0, self.gpr_code(base));
        self.buf.emit_u8(0x3B);
        self.emit_modrm_disp(self.gpr_lo(lhs), base, disp);
    }

    pub fn cmp_rm64(&mut self, lhs: Gpr, base: Gpr, disp: i32) {
        self.rex(true, self.gpr_code(lhs), 0, self.gpr_code(base));
        self.buf.emit_u8(0x3B);
        self.emit_modrm_disp(self.gpr_lo(lhs), base, disp);
    }

    pub fn cmp8_mi_sib(&mut self, base: Gpr, index: Gpr, disp: i32, imm: u8) {
        self.rex(false, 0, self.gpr_code(index), self.gpr_code(base));
        self.buf.emit_u8(0x80);
        self.emit_modrm_sib(7, base, index, 1, disp);
        self.buf.emit_u8(imm);
    }

    pub fn cmp32_mi(&mut self, base: Gpr, disp: i32, imm: i32) {
        self.cmp32_mem(base, None, disp, imm);
    }

    pub fn cmp_rm_sib(&mut self, wide: bool, reg: Gpr, base: Gpr, index: Gpr, disp: i32) {
        self.rex(wide, self.gpr_code(reg), self.gpr_code(index), self.gpr_code(base));
        self.buf.emit_u8(0x3B);
        self.emit_modrm_sib(self.gpr_lo(reg), base, index, 1, disp);
    }

    pub fn cmp32_mi_sib(&mut self, base: Gpr, index: Gpr, disp: i32, imm: i32) {
        self.cmp32_mem(base, Some(index), disp, imm);
    }

    fn cmp32_mem(&mut self, base: Gpr, index: Option<Gpr>, disp: i32, imm: i32) {
        self.rex(false, 0, index.map_or(0, |i| self.gpr_code(i)), self.gpr_code(base));
        let short = i8::try_from(imm).is_ok();
        self.buf.emit_u8(if short { 0x83 } else { 0x81 });
        if let Some(i) = index {
            self.emit_modrm_sib(7, base, i, 1, disp);
        } else {
            self.emit_modrm_disp(7, base, disp);
        }
        if short {
            self.buf.emit_u8(imm as u8);
        } else {
            self.buf.emit_i32(imm);
        }
    }

    pub fn cmp64_ri(&mut self, a: Gpr, imm: i32) {
        self.rex(true, 0, 0, self.gpr_code(a));
        self.buf.emit_u8(0x81);
        self.buf.emit_u8(0xF8 | self.gpr_lo(a));
        self.buf.emit_i32(imm);
    }

    pub fn cmp32_ri(&mut self, a: Gpr, imm: i32) {
        self.rex(false, 0, 0, self.gpr_code(a));
        if (-128..=127).contains(&imm) {
            self.buf.emit_u8(0x83);
            self.buf.emit_u8(0xF8 | self.gpr_lo(a));
            self.buf.emit_u8(imm as i8 as u8);
        } else {
            self.buf.emit_u8(0x81);
            self.buf.emit_u8(0xF8 | self.gpr_lo(a));
            self.buf.emit_i32(imm);
        }
    }

    pub fn test32_rr(&mut self, a: Gpr, b: Gpr) {
        self.rex(false, self.gpr_code(b), 0, self.gpr_code(a));
        self.buf.emit_u8(0x85);
        self.buf.emit_u8(self.reg_pair(b, a));
    }

    pub fn xor_rm64_sib(&mut self, dst: Gpr, base: Gpr, index: Gpr, disp: i32) {
        self.rex(true, self.gpr_code(dst), self.gpr_code(index), self.gpr_code(base));
        self.buf.emit_u8(0x33);
        self.emit_modrm_sib(self.gpr_lo(dst), base, index, 1, disp);
    }

    pub fn test64_ri(&mut self, reg: Gpr, mask: i32) {
        self.test_immediate(reg, mask as u32, true);
    }

    pub fn test32_ri(&mut self, reg: Gpr, mask: u32) {
        self.test_immediate(reg, mask, false);
    }

    fn compact_immediate(&self) -> bool {
        self.buf.compact_immediates && self.buf.active == super::Section::Hot
    }

    pub fn test8_ri(&mut self, reg: Gpr, mask: u8) {
        if reg == Gpr::Rax {
            self.buf.emit_bytes(&[0xa8, mask]);
        } else {
            // A REX prefix selects SPL/BPL/SIL/DIL instead of the high byte registers.
            let id = self.gpr_code(reg);
            if id >= 4 {
                self.rex_force(false, 0, 0, id);
            }
            self.buf.emit_bytes(&[0xf6, 0xc0 | self.gpr_lo(reg), mask]);
        }
    }

    // @ref LLP 0032.002#2.4 — a mask below 128 clears SF at all three operand widths.
    fn test_immediate(&mut self, reg: Gpr, mask: u32, wide: bool) {
        if self.compact_immediate() && mask < 128 {
            self.test8_ri(reg, mask as u8);
        } else {
            self.rex(wide, 0, 0, self.gpr_code(reg));
            self.buf.emit_bytes(&[0xf7, 0xc0 | self.gpr_lo(reg)]);
            self.buf.emit_u32(mask);
        }
    }

    pub fn setcc_raw(&mut self, cc: Cc, dst: Gpr) {
        self.rex_force(false, 0, 0, self.gpr_code(dst));
        self.buf.emit_bytes(&[0x0F, 0x90 | (cc as u8)]);
        self.buf.emit_u8(0xC0 | self.gpr_lo(dst));
    }

    pub fn setcc(&mut self, cc: Cc, dst: Gpr) {
        self.setcc_raw(cc, dst);
        self.and32_ri(dst, 1);
    }

    pub fn dec_m32(&mut self, base: Gpr, disp: i32) {
        self.rex(false, 0, 0, self.gpr_code(base));
        self.buf.emit_u8(0xFF);
        self.emit_modrm_disp(1, base, disp);
    }

    pub fn jmp(&mut self, target: Label) {
        self.buf.emit_u8(0xE9);
        let patch = self.buf.cur_buf().len();
        self.buf.emit_i32(0);
        self.buf.record_fixup(patch, target, FixupKind::X86Jmp);
    }

    // @ref LLP 0032.002#2.4 — a taken short guard preserves the flags tested
    // by the earlier near branch. Both instructions stay in the hot section.
    fn preceding_guard(&self, cc: Cc, target: Label) -> Option<i8> {
        if self.buf.active != super::Section::Hot {
            return None;
        }
        // @ref LLP 0032.002#2.4 — keep walk exits local to a group of
        // tag or shape tests. Existing factory and decision sites retain
        // the full rel8 range even when the function also has a walk.
        let reach = if self.buf.short_guards {
            128
        } else if self.buf.walk_guards && matches!(cc, Cc::E | Cc::Ne) {
            32
        } else {
            return None;
        };
        // Bound compilation work even if many cold fixups separate two guards.
        let near = self.buf.fixups.iter().rev().filter(|fixup| fixup.kind != FixupKind::X86Shared8);
        for fixup in near.take(18) {
            if fixup.section != super::Section::Hot {
                continue;
            }
            // The near instruction starts two bytes before its rel32, and the
            // short displacement is measured from the end of the new instruction.
            let distance = self.buf.hot.len() - fixup.patch_off + 4;
            if distance > reach {
                break;
            }
            if fixup.target == target && fixup.kind == FixupKind::X86Jcc(cc) {
                return Some(-(distance as i16) as i8);
            }
        }
        None
    }

    pub fn jcc(&mut self, cc: Cc, target: Label) {
        if let Some(displacement) = self.preceding_guard(cc, target) {
            self.buf.emit_bytes(&[0x70 | cc as u8, displacement as u8]);
            if self.buf.nearby_jumps {
                self.buf.record_fixup(self.buf.hot.len() - 1, target, FixupKind::X86Shared8);
            }
            return;
        }
        self.buf.emit_bytes(&[0x0F, 0x80 | (cc as u8)]);
        let patch = self.buf.cur_buf().len();
        self.buf.emit_i32(0);
        self.buf.record_fixup(patch, target, FixupKind::X86Jcc(cc));
    }

    pub fn jmp_sib(&mut self, base: Gpr, index: Gpr, disp: i32) {
        self.rex(false, 0, self.gpr_code(index), self.gpr_code(base));
        self.buf.emit_u8(0xFF);
        self.emit_modrm_sib(4, base, index, 1, disp);
    }

    // Representation stubs, the noncollecting string builder and
    // private column arithmetic preserve a constructor run.
    pub(super) fn call_leaf(&mut self, target: Gpr, pure: bool) {
        let slot = self.buf.parent_slot;
        if pure {
            self.buf.parent_slot = None;
        }
        self.call_r(target);
        self.buf.parent_slot = slot;
    }

    pub fn call_r(&mut self, target: Gpr) {
        self.rex(false, 0, 0, self.gpr_code(target));
        self.buf.emit_u8(0xFF);
        self.buf.emit_u8(0xD0 | self.gpr_lo(target));
        self.forget_cursor();
    }

    // @ref LLP 0032.002#2.4 — a foreign call can clobber registers, move
    // the cage or mutate inline fields. Poison both private identities.
    pub(super) fn forget_cursor(&mut self) {
        if let Some(slot) = self.buf.parent_slot {
            // mov dword ptr [rbp + disp32], 0 preserves all results and flags.
            self.buf.emit_u8(0xc7);
            self.buf.emit_u8(0x85);
            self.buf.emit_i32(slot);
            self.buf.emit_u32(0);
        }
        self.forget_replay();
        if let Some(cursor) = self.buf.private_cursor {
            self.pcmpeqd(cursor, cursor);
        }
        if let Some((_, [constructor, ..])) = self.buf.private_pair {
            self.pcmpeqd(constructor, constructor);
        }
    }

    // @ref LLP 0032.002#2.4 — no span or in-progress recording crosses
    // a foreign call, ordinary predicate or generic indexed read.
    pub(super) fn forget_replay(&mut self) {
        if self.buf.private_replay {
            self.pcmpeqd(Xmm::Xmm7, Xmm::Xmm7);
        }
    }

    pub fn call_rel(&mut self, target: Label) {
        self.call_private(target);
        self.forget_cursor();
    }

    // @ref LLP 0032.002#2.4 — only same-body visitor entries and the
    // local read-only closure test can preserve the private registers.
    pub(super) fn call_private(&mut self, target: Label) {
        self.buf.emit_u8(0xE8);
        let patch = self.buf.cur_buf().len();
        self.buf.emit_i32(0);
        self.buf.record_fixup(patch, target, FixupKind::X86Rel32);
    }

    // --- SSE2 Scalar Double (f64) Instructions ---
    pub fn movq_xmm_gpr(&mut self, dst: Xmm, src: Gpr) {
        self.buf.emit_u8(0x66);
        self.rex(true, dst as u8, 0, self.gpr_code(src));
        self.buf.emit_bytes(&[0x0F, 0x6E]);
        self.buf.emit_u8(0xC0 | (((dst as u8) & 7) << 3) | self.gpr_lo(src));
    }

    pub fn movq_gpr_xmm(&mut self, dst: Gpr, src: Xmm) {
        self.buf.emit_u8(0x66);
        self.rex(true, src as u8, 0, self.gpr_code(dst));
        self.buf.emit_bytes(&[0x0F, 0x7E]);
        self.buf.emit_u8(0xC0 | (((src as u8) & 7) << 3) | self.gpr_lo(dst));
    }

    // @ref LLP 0032.003#2.2 — scalar values own their whole XMM register.
    // MOVAPS copies both lanes without reading the old destination.
    pub fn movaps_rr(&mut self, dst: Xmm, src: Xmm) {
        if dst == src {
            return;
        }
        self.rex(false, dst as u8, 0, src as u8);
        self.buf.emit_bytes(&[0x0F, 0x28]);
        self.buf.emit_u8(0xC0 | (((dst as u8) & 7) << 3) | ((src as u8) & 7));
    }

    pub fn movsd_rm(&mut self, dst: Xmm, base: Gpr, disp: i32) {
        self.buf.emit_u8(0xF2);
        self.rex(false, dst as u8, 0, self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0x10]);
        self.emit_modrm_disp(dst as u8, base, disp);
    }

    pub fn movsd_rm_sib(&mut self, dst: Xmm, base: Gpr, idx: Gpr, scale: u8, disp: i32) {
        self.buf.emit_u8(0xF2);
        self.rex(false, dst as u8, self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0x10]);
        self.emit_modrm_sib(dst as u8, base, idx, scale, disp);
    }

    pub fn movsd_mr_sib(&mut self, base: Gpr, idx: Gpr, disp: i32, src: Xmm) {
        self.buf.emit_u8(0xF2);
        self.rex(false, src as u8, self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0x11]);
        self.emit_modrm_sib(src as u8, base, idx, 1, disp);
    }

    pub fn movsd_mr(&mut self, base: Gpr, disp: i32, src: Xmm) {
        self.buf.emit_u8(0xF2);
        self.rex(false, src as u8, 0, self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0x11]);
        self.emit_modrm_disp(src as u8, base, disp);
    }

    /// `punpcklqdq dst, src` (splats low 64-bit lane into both 64-bit lanes of a 128-bit XMM reg).
    pub fn punpcklqdq(&mut self, dst: Xmm, src: Xmm) {
        self.buf.emit_u8(0x66);
        self.rex(false, dst as u8, 0, src as u8);
        self.buf.emit_bytes(&[0x0F, 0x6C]);
        self.buf.emit_u8(0xC0 | (((dst as u8) & 7) << 3) | ((src as u8) & 7));
    }

    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    pub(super) fn movdqu_rm(&mut self, dst: Xmm, base: Gpr, disp: i32) {
        self.buf.emit_u8(0xf3);
        self.rex(false, dst as u8, 0, self.gpr_code(base));
        self.buf.emit_bytes(&[0x0f, 0x6f]);
        self.emit_modrm_disp(dst as u8, base, disp);
    }
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    pub(super) fn movdqu_rm_sib(&mut self, dst: Xmm, base: Gpr, idx: Gpr, disp: i32) {
        self.buf.emit_u8(0xf3);
        self.rex(false, dst as u8, self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_bytes(&[0x0f, 0x6f]);
        self.emit_modrm_sib(dst as u8, base, idx, 1, disp);
    }
    fn packed_op(&mut self, opcode: u8, dst: Xmm, src: Xmm) {
        self.buf.emit_u8(0x66);
        self.rex(false, dst as u8, 0, src as u8);
        self.buf.emit_bytes(&[0x0f, opcode]);
        self.buf
            .emit_u8(0xc0 | (((dst as u8) & 7) << 3) | (src as u8 & 7));
    }
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    pub(super) fn pmovmskb(&mut self, dst: Gpr, src: Xmm) {
        self.buf.emit_u8(0x66);
        self.rex(false, self.gpr_code(dst), 0, src as u8);
        self.buf.emit_bytes(&[0x0f, 0xd7]);
        self.buf
            .emit_u8(0xc0 | (self.gpr_lo(dst) << 3) | (src as u8 & 7));
    }

    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(super) fn punpckhqdq(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0x6d, dst, src);
    }
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(super) fn splat_dword(&mut self, r: Xmm) {
        self.packed_op(0x70, r, r);
        self.buf.emit_u8(0);
    }
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(super) fn psubd(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0xfa, dst, src);
    }
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(super) fn psubusw(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0xd9, dst, src);
    }
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(super) fn paddd(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0xfe, dst, src);
    }
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(super) fn por(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0xeb, dst, src);
    }
    pub(super) fn pcmpeqd(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0x76, dst, src);
    }
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    pub(super) fn pand(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0xdb, dst, src);
    }

    /// `movdqu [base + disp], src` (128-bit unaligned store for fast `ETAG_UNDEFINED` register fills).
    pub fn movdqu_mr(&mut self, base: Gpr, disp: i32, src: Xmm) {
        self.buf.emit_u8(0xF3);
        self.rex(false, src as u8, 0, self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0x7F]);
        self.emit_modrm_disp(src as u8, base, disp);
    }

    /// `movdqu [base + idx*scale + disp], src` (128-bit unaligned SIB store).
    pub fn movdqu_mr_sib(&mut self, base: Gpr, idx: Gpr, scale: u8, disp: i32, src: Xmm) {
        self.buf.emit_u8(0xF3);
        self.rex(false, src as u8, self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0x7F]);
        self.emit_modrm_sib(src as u8, base, idx, scale, disp);
    }

    pub fn addsd(&mut self, dst: Xmm, src: Xmm) {
        self.sse2_f64_rr(0x58, dst, src);
    }
    pub fn subsd(&mut self, dst: Xmm, src: Xmm) {
        self.sse2_f64_rr(0x5C, dst, src);
    }
    pub fn minsd(&mut self, dst: Xmm, src: Xmm) {
        self.sse2_f64_rr(0x5D, dst, src);
    }
    pub fn mulsd(&mut self, dst: Xmm, src: Xmm) {
        self.sse2_f64_rr(0x59, dst, src);
    }
    pub fn divsd(&mut self, dst: Xmm, src: Xmm) {
        self.sse2_f64_rr(0x5E, dst, src);
    }
    pub fn sqrtsd(&mut self, dst: Xmm, src: Xmm) {
        self.sse2_f64_rr(0x51, dst, src);
    }
    pub fn addsd_rm(&mut self, dst: Xmm, base: Gpr, disp: i32) {
        self.sse2_f64_rm(0x58, dst, base, disp);
    }
    pub fn subsd_rm(&mut self, dst: Xmm, base: Gpr, disp: i32) {
        self.sse2_f64_rm(0x5C, dst, base, disp);
    }
    pub fn mulsd_rm(&mut self, dst: Xmm, base: Gpr, disp: i32) {
        self.sse2_f64_rm(0x59, dst, base, disp);
    }
    pub fn divsd_rm(&mut self, dst: Xmm, base: Gpr, disp: i32) {
        self.sse2_f64_rm(0x5E, dst, base, disp);
    }

    fn sse2_f64_rr(&mut self, op: u8, dst: Xmm, src: Xmm) {
        self.buf.emit_u8(0xF2);
        self.rex(false, dst as u8, 0, src as u8);
        self.buf.emit_bytes(&[0x0F, op]);
        self.buf.emit_u8(0xC0 | (((dst as u8) & 7) << 3) | ((src as u8) & 7));
    }

    fn sse2_f64_rm(&mut self, op: u8, dst: Xmm, base: Gpr, disp: i32) {
        self.buf.emit_u8(0xF2);
        self.rex(false, dst as u8, 0, self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, op]);
        self.emit_modrm_disp(dst as u8, base, disp);
    }

    pub fn ucomisd(&mut self, a: Xmm, b: Xmm) {
        self.buf.emit_u8(0x66);
        self.rex(false, a as u8, 0, b as u8);
        self.buf.emit_bytes(&[0x0F, 0x2E]);
        self.buf.emit_u8(0xC0 | (((a as u8) & 7) << 3) | ((b as u8) & 7));
    }

    // CVTSI2SD preserves the upper lane. Our scalar values never use
    // it, so break the dependency on the previous iteration's result.
    pub(super) fn clear_xmm(&mut self, dst: Xmm) {
        self.rex(false, dst as u8, 0, dst as u8);
        self.buf.emit_bytes(&[0x0F, 0x57]); // xorps dst, dst
        self.buf.emit_u8(0xC0 | (((dst as u8) & 7) << 3) | ((dst as u8) & 7));
    }

    pub fn cvtsi2sd_r32(&mut self, dst: Xmm, src: Gpr) {
        self.clear_xmm(dst);
        self.buf.emit_u8(0xF2);
        self.rex(false, dst as u8, 0, self.gpr_code(src));
        self.buf.emit_bytes(&[0x0F, 0x2A]);
        self.buf.emit_u8(0xC0 | (((dst as u8) & 7) << 3) | self.gpr_lo(src));
    }

    pub fn cvtsi2sd_r64(&mut self, dst: Xmm, src: Gpr) {
        self.clear_xmm(dst);
        self.buf.emit_u8(0xF2);
        self.rex(true, dst as u8, 0, self.gpr_code(src));
        self.buf.emit_bytes(&[0x0F, 0x2A]);
        self.buf.emit_u8(0xC0 | (((dst as u8) & 7) << 3) | self.gpr_lo(src));
    }

    /// `cvttsd2si r64, xmm` (exact `ToInt32` for all finite `|d| < 2^63` via low 32 bits!).
    pub fn cvttsd2si_r64(&mut self, dst: Gpr, src: Xmm) {
        self.buf.emit_u8(0xF2);
        self.rex(true, self.gpr_code(dst), 0, src as u8);
        self.buf.emit_bytes(&[0x0F, 0x2C]);
        self.buf.emit_u8(0xC0 | (self.gpr_lo(dst) << 3) | ((src as u8) & 7));
    }

    /// `cvttsd2si r64, m64` with a scaled index.
    pub fn cvttsd2si_r64_sib(&mut self, dst: Gpr, base: Gpr, idx: Gpr, scale: u8, disp: i32) {
        self.buf.emit_u8(0xF2);
        self.rex(true, self.gpr_code(dst), self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_bytes(&[0x0F, 0x2C]);
        self.emit_modrm_sib(self.gpr_lo(dst), base, idx, scale, disp);
    }

    pub fn movsxd_r64_r32(&mut self, dst: Gpr, src: Gpr) {
        self.rex(true, self.gpr_code(dst), 0, self.gpr_code(src));
        self.buf.emit_u8(0x63);
        self.buf.emit_u8(self.reg_pair(dst, src));
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
mod register_tests;

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
mod tag_tests;

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
impl X64Asm<'_> {
    pub(super) fn movupd_rm_sib(&mut self, dst: Xmm, base: Gpr, idx: Gpr, disp: i32) {
        self.buf.emit_u8(0x66);
        self.rex(false, dst as u8, self.gpr_code(idx), self.gpr_code(base));
        self.buf.emit_bytes(&[0x0f, 0x10]);
        self.emit_modrm_sib(dst as u8, base, idx, 8, disp);
    }

    pub(super) fn addpd(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0x58, dst, src);
    }
    pub(super) fn subpd(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0x5c, dst, src);
    }
    pub(super) fn mulpd(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0x59, dst, src);
    }
    pub(super) fn maxpd(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0x5f, dst, src);
    }
    pub(super) fn minpd(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0x5d, dst, src);
    }
    pub(super) fn cvttpd2dq(&mut self, dst: Xmm, src: Xmm) {
        self.packed_op(0xe6, dst, src);
    }
    pub(super) fn cvtdq2pd(&mut self, dst: Xmm, src: Xmm) {
        self.buf.emit_u8(0xf3);
        self.rex(false, dst as u8, 0, src as u8);
        self.buf.emit_bytes(&[0x0f, 0xe6, 0xc0 | ((dst as u8 & 7) << 3) | (src as u8 & 7)]);
    }
}
