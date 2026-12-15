//! @ref LLP 0032.003#2.3 — combine adjacent string additions in a key formatter.
use super::*;
use ibex_aot::analyze::{FuncAnalysis, RegSet};

// @ref LLP 0024.002#2.1 — the C helper alone populates these two weak
// entries and every heap sync invalidates them. Identical string offsets
// therefore imply the same immutable bytes and the same validated widths.
pub(super) fn cached(a: &mut X64Asm<'_>, x: u8, y: u8, done: Label) {
    use ibex_vm::abi::VmState;
    const KEYS: i32 = core::mem::offset_of!(VmState, concat_keys) as i32;
    const RESULTS: i32 = core::mem::offset_of!(VmState, concat_results) as i32;
    const MAX_SIZE: i32 = ibex_heap::string_inline_size(64) as i32;
    let miss = a.buf.new_label();
    let hit = a.buf.new_label();
    string_value(a, x, miss);
    a.mov_rr(SCR2, SCR0);
    a.shl_imm(SCR2, 32);
    string_value(a, y, miss);
    a.mov32_rr(SCR1, SCR0);
    a.or_rr(SCR2, SCR1);
    a.mov_rm64(SCR1, R_VM, KEYS);
    a.mov_rm32(SCR0, R_VM, RESULTS);
    a.cmp_rr(SCR2, SCR1);
    a.jcc(Cc::E, hit);
    a.mov_rm64(SCR1, R_VM, KEYS + 8);
    a.mov_rm32(SCR0, R_VM, RESULTS + 4);
    a.cmp_rr(SCR2, SCR1);
    a.jcc(Cc::Ne, miss);
    a.buf.bind(hit);
    a.mov_rm32(SCR1, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, miss);
    // Require room for the largest cached cell on both sides of the
    // nursery cursor. The helper handles tighter bounds with the true size.
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::B, miss);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, SCR0, MAX_SIZE);
    a.cmp_rr(SCR2, SCR1);
    a.jcc(Cc::B, miss);
    a.add_ri32(SCR2, MAX_SIZE);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR2, SCR1);
    a.jcc(Cc::A, miss);
    a.mov_ri64(SCR1, VAL_PTAG_STRING);
    a.or_rr(SCR0, SCR1);
    a.jmp(done);
    a.buf.bind(miss);
}

#[derive(Clone, Copy)]
enum Input {
    Reg(u8),
    Literal(i32),
}

struct Chain {
    pieces: Vec<Input>,
    dst: u8,
    next: usize,
}

// Evaluate a straight-line expression without reassociating any numeric or
// effectful addition. Every leaf must prove to be a string before we commit.
fn chain(code: &[DecodedInst], pos: usize, live: &FuncAnalysis) -> Option<Chain> {
    let Op::Add { dst, a, b } = code[pos].op else {
        return None;
    };
    let mut pieces = vec![Input::Reg(a), Input::Reg(b)];
    let mut written = RegSet::EMPTY;
    written.insert(dst);
    let mut result = dst;
    let mut next = pos + 1;
    let mut best = None;
    while pieces.len() < 4 {
        let Some(di) = code.get(next) else { break };
        let mut literal = None;
        if let Op::LoadStr { dst, sid } = di.op {
            if dst == result || sid > (i32::MAX / 4) as u32 {
                break;
            }
            written.insert(dst);
            literal = Some((dst, Input::Literal((sid * 4) as i32)));
            next += 1;
        }
        let Some(Op::Add { dst, a, b }) = code.get(next).map(|d| d.op) else {
            break;
        };
        let other = if a == result {
            b
        } else if b == result {
            a
        } else {
            break;
        };
        let piece = if let Some((r, v)) = literal {
            if r != other {
                break;
            }
            v
        } else if !written.contains(other) {
            Input::Reg(other)
        } else {
            break;
        };
        if a == result {
            pieces.push(piece)
        } else {
            pieces.insert(0, piece)
        }
        written.insert(dst);
        result = dst;
        next += 1;
        let Some(exit) = code.get(next) else { break };
        let mut hidden = written;
        hidden.remove(result);
        if live.live_in_at_pc(exit.pc).intersect(hidden).is_empty() {
            best = Some(Chain {
                pieces: pieces.clone(),
                dst: result,
                next,
            });
        }
    }
    best
}

pub(super) fn try_emit(
    a: &mut X64Asm<'_>,
    code: &[DecodedInst],
    pos: usize,
    labels: &[Label],
    live: &FuncAnalysis,
) {
    let Some(plan) = chain(code, pos, live) else {
        return;
    };
    let miss = a.buf.new_label();
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
    let sources = [Gpr::R8, Gpr::R9, Gpr::R10, SCR2];
    let count = Gpr::Rcx;
    a.xor32_rr(count, count);
    for (&part, src) in plan.pieces.iter().zip(sources) {
        match part {
            Input::Reg(reg) => {
                string_value(a, reg, miss);
                a.mov32_rr(SCR0, SCR0);
            }
            Input::Literal(off) => {
                a.mov_rm64(SCR1, R_VM, VM_OFF_MOD_STRINGS as i32);
                a.mov_rm32(SCR0, SCR1, off);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::E, miss);
            }
        }
        a.lea_sib(src, R_CAGE, SCR0, 1, 0);
        a.mov_rm32(SCR1, src, 0);
        a.and32_ri(SCR1, 255 | C_FLAG_TWO_BYTE);
        a.cmp32_ri(SCR1, i32::from(CELL_STRING_INLINE));
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR0, src, 4);
        a.mov_rm32(SCR1, src, 12);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, miss);
        a.add_rr(count, SCR0);
    }
    // A wide sum and bump prevent wrapping the cage offset. Larger
    // results retain the formatter's external string growth policy.
    a.mov_ri32(SCR0, 1024);
    a.cmp_rr(count, SCR0);
    a.jcc(Cc::A, miss);
    let target = Gpr::Rdi;
    let data = STR_INLINE_OFF_DATA as i32;
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, count, data + 7);
    a.and32_ri(SCR1, !7);
    a.add_rr(SCR1, SCR0);
    a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR3);
    a.jcc(Cc::A, miss);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.lea_sib(target, R_CAGE, SCR0, 1, 0);
    a.mov_ri32(SCR1, i32::from(CELL_STRING_INLINE));
    a.mov_mr32(target, 0, SCR1);
    a.mov_mr32(target, 4, count);
    a.xor32_rr(SCR1, SCR1);
    a.mov_mr32(target, 8, SCR1);
    a.mov_mr32(target, 12, count);
    a.add_ri32(target, data);
    for &src in &sources[..plan.pieces.len()] {
        a.mov_rm32(count, src, 4);
        a.lea(Gpr::Rsi, src, data);
        // rep movsb advances RDI and RSI by RCX bytes. SysV clears DF.
        a.buf.emit_bytes(&[0xf3, 0xa4]);
    }
    a.mov_ri64(SCR1, VAL_PTAG_STRING);
    a.or_rr(SCR0, SCR1);
    a.mov_mr64(REGS, offset(plan.dst), SCR0);
    a.jmp(labels[plan.next]);
    a.buf.bind(miss);
}

// @ref LLP 0032.003#2.3 — append one or two decimal digits to a short
// Latin-1 prefix. All checks precede the fixed 24-byte allocation.
pub(super) fn decimal(
    a: &mut X64Asm<'_>,
    code: &[DecodedInst],
    pos: usize,
    x: u8,
    y: u8,
    done: Label,
) {
    if pos == 0
        || !matches!(code[pos - 1].op, Op::CallBuiltin { dst, bid, .. }
            if dst == y && bid == BuiltinId::ToPropertyKey as u16)
        || std::env::var_os("IBEX_JIT_NO_DECIMAL_SUFFIX").is_some()
    {
        return;
    }
    let slow = a.buf.new_label();
    let prefix = Gpr::R8;
    let len = Gpr::R9;
    let digits = Gpr::R10;
    string_value(a, x, slow);
    a.mov32_rr(SCR0, SCR0);
    a.lea_sib(prefix, R_CAGE, SCR0, 1, 0);
    a.mov_rm32(SCR1, prefix, 0);
    a.and32_ri(SCR1, 255 | C_FLAG_TWO_BYTE);
    a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32);
    a.jcc(Cc::Ne, slow);
    a.mov_rm32(len, prefix, 4);
    a.cmp32_ri(len, 4);
    a.jcc(Cc::A, slow);
    a.mov_rm32(SCR1, prefix, 12);
    a.cmp32_rr(len, SCR1);
    a.jcc(Cc::Ne, slow);
    a.mov_rm64(SCR0, REGS, offset(y));
    a.mov_ri64(SCR1, 100f64.to_bits());
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, slow);
    a.movq_xmm_gpr(F_SCR0, SCR0);
    a.cvttsd2si_r64(digits, F_SCR0);
    a.cvtsi2sd_r32(F_SCR1, digits);
    a.ucomisd(F_SCR0, F_SCR1);
    a.jcc(Cc::Ne, slow);
    a.mov_rm32(SCR1, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, slow);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, SCR0, 24);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::A, slow);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.lea_sib(SCR2, R_CAGE, SCR0, 1, 0);
    // Copy only the live prefix bytes. Leave padding untouched as in dispatch.
    a.lea(Gpr::Rsi, prefix, STR_INLINE_OFF_DATA as i32);
    a.lea(Gpr::Rdi, SCR2, STR_INLINE_OFF_DATA as i32);
    a.mov32_rr(Gpr::Rcx, len);
    a.buf.emit_bytes(&[0xf3, 0xa4]); // rep movsb
    let single = a.buf.new_label();
    let store = a.buf.new_label();
    a.cmp32_ri(digits, 10);
    a.jcc(Cc::B, single);
    // floor(n * 205 / 2048) == floor(n / 10) for n from 10 through 99.
    a.imul32_rri(SCR1, digits, 205);
    a.shr32_imm(SCR1, 11);
    a.imul32_rri(SCR3, SCR1, 10);
    a.sub32_rr(digits, SCR3);
    a.shl_imm(digits, 8);
    a.add32_rr(digits, SCR1);
    a.add_ri32(digits, 0x3030);
    a.mov_mr16_sib(SCR2, len, 1, STR_INLINE_OFF_DATA as i32, digits);
    a.add_ri32(len, 2);
    a.jmp(store);
    a.buf.bind(single);
    a.add_ri32(digits, 0x30);
    a.mov_mr8_sib(SCR2, len, 1, STR_INLINE_OFF_DATA as i32, digits);
    a.add_ri32(len, 1);
    a.buf.bind(store);
    a.shl_imm(len, 32);
    a.mov_mr64(SCR2, 8, len);
    a.add_ri32(len, CELL_STRING_INLINE as i32);
    a.mov_mr64(SCR2, 0, len);
    a.mov_ri64(SCR1, VAL_PTAG_STRING);
    a.or_rr(SCR0, SCR1);
    a.jmp(done);
    a.buf.bind(slow);
}
