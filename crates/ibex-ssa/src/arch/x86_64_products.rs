//! Fuse a split product and the carry it generates into a wide multiply-add.
//! @ref LLP 0032.003#2.2 — prove the original integer bounds and preserve the scalar header.
use super::Label;
use super::x86_64::{F_SCR0, OFF_TMP_OUT, R_VM, X64Emitter};
use super::x86_64_enc::{Cc, Gpr::*, X64Asm};
use super::x86_64_ring::{live, number};
use crate::abi::{
    DA_OFF_DATA, DA_OFF_LEN, SV_TAG_MASK, SV_TAG_SMI, SVA_OFF_DATA, SVA_OFF_LEN,
    VM_OFF_FUEL_BUDGET_LEFT,
};
use crate::hir::{
    CmpOp, HirFunction,
    HirOp::*,
    IntBinOp::{self, *},
    NumBinOp, Repr,
    Terminator::*,
    ValId,
};
use crate::lir::Loc;

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
mod entry;
#[cfg(test)]
thread_local! {
    static EMITTED_DIAGONAL_COLUMNS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_SLIDING_COLUMNS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_SHIFT_COPY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_TRIANGULAR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_SLIDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_CARRY_CMP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_CARRY_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_INDEX_PROOF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_CARRY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(super) use entry::caller::{Carry, ProductCall};

pub(super) struct Product {
    src: ValId,
    dst: ValId,
    i: ValId,
    j: ValId,
    carry: ValId,
    count: ValId,
    lo: ValId,
    hi: ValId,
    bits: u8,
}

fn pair(h: &HirFunction, id: ValId, want: IntBinOp) -> Option<(ValId, ValId)> {
    let I32Bin { op, a, b } = h.inst(id).op else {
        return None;
    };
    (op == want).then_some((a, b))
}

fn immediate(h: &HirFunction, id: ValId, op: IntBinOp) -> Option<(ValId, u32)> {
    let (a, b) = pair(h, id, op)?;
    let ConstI32(n) = h.inst(b).op else {
        return None;
    };
    Some((a, n.try_into().ok()?))
}

fn times(h: &HirFunction, id: ValId, v: ValId) -> Option<ValId> {
    let (a, b) = pair(h, id, Mul)?;
    if a == v {
        Some(b)
    } else if b == v {
        Some(a)
    } else {
        None
    }
}

// Flatten just a bounded addition tree. The subsequent nonnegative
// range proof covers every grouping and keeps every intermediate exact.
fn terms<const N: usize>(h: &HirFunction, id: ValId) -> Option<[ValId; N]> {
    let mut list = [id; N];
    let mut n = 1;
    let mut i = 0;
    while i < n {
        if let Some((a, b)) = pair(h, list[i], Add) {
            if n == N {
                return None;
            }
            list[i] = a;
            list[n] = b;
            n += 1;
        } else {
            i += 1;
        }
    }
    (n == N).then_some(list)
}

fn bound(h: &HirFunction, v: ValId, depth: u8) -> Option<u64> {
    match h.inst(v).op {
        ConstI32(n) | GuardUnsignedInt { max: n, .. } => n.try_into().ok(),
        I32Bin { op: BitAnd, .. } => Some(u64::from(immediate(h, v, BitAnd)?.1)),
        I32Bin { op: Shr, .. } if depth > 0 => {
            let (a, s) = immediate(h, v, Shr)?;
            Some(bound(h, a, depth - 1)? >> (s & 31))
        }
        _ => None,
    }
}

// Let B=2^k, x=hi*B+lo and y=yh*B+yl. The original code computes
// M=hi*yl+lo*yh, L=lo*yl+(M%B)*B+dst+c, C=L/(B*B)+M/B+hi*yh.
// Thus C*(B*B)+(L%(B*B)) = x*y+dst+c, using integer quotients.
// Wrapping I32Bin nodes alone are insufficient evidence of this identity.
fn fits(k: u8, lo: u64, hi: u64, carry: u64) -> bool {
    // Bounding C by the induction hypothesis also bounds the fused
    // value to at most 31 carry bits plus 28 low bits.
    let mask = (1u64 << k) - 1;
    let max = ibex_value::SMI_MAX as u64;
    let yh = max >> k;
    let middle = hi * mask + lo * yh;
    let lower = lo * mask + (mask << k) + max + carry;
    let upper = (lower >> (2 * k)) + (middle >> k) + hi * yh;
    lo <= mask && middle <= i32::MAX as u64 && lower <= i32::MAX as u64 && upper <= carry
}

// Require both cross products and both quotients. The stored mask
// determines the limb width. Operand order within sums can vary.
fn factors(
    h: &HirFunction,
    y: ValId,
    lower: ValId,
    bits: u8,
    lower_terms: &[ValId; 4],
    upper: &[ValId; 3],
) -> Option<(ValId, ValId)> {
    let k = bits / 2;
    let mask = (1 << k) - 1;
    let shifted = lower_terms.iter().find_map(|&v| immediate(h, v, Shl))?;
    let (middle, m) = immediate(h, shifted.0, BitAnd)?;
    if shifted.1 != k as u32 || m != mask {
        return None;
    }
    let low_product = *lower_terms.iter().find(|&&v| pair(h, v, Mul).is_some())?;
    let (a, b) = pair(h, low_product, Mul)?;
    let (yl, lo) = if immediate(h, a, BitAnd) == Some((y, mask)) {
        (a, b)
    } else {
        (b, a)
    };
    if immediate(h, yl, BitAnd) != Some((y, mask)) {
        return None;
    }
    let high_product = *upper.iter().find(|&&v| pair(h, v, Mul).is_some())?;
    let (a, b) = pair(h, high_product, Mul)?;
    let (yh, hi) = if immediate(h, a, Shr) == Some((y, k as u32)) {
        (a, b)
    } else {
        (b, a)
    };
    if immediate(h, yh, Shr) != Some((y, k as u32)) {
        return None;
    }
    let cross = terms::<2>(h, middle)?;
    if !cross.iter().any(|&v| times(h, v, yl) == Some(hi))
        || !cross.iter().any(|&v| times(h, v, yh) == Some(lo))
        || !upper
            .iter()
            .any(|&v| immediate(h, v, Shr) == Some((lower, bits as u32)))
        || !upper
            .iter()
            .any(|&v| immediate(h, v, Shr) == Some((middle, k as u32)))
    {
        return None;
    }
    Some((lo, hi))
}

pub(super) fn select(h: &HirFunction, bi: usize) -> Option<Product> {
    let header = &h.blocks[bi];
    if bi == 0 || header.params.len() != 4 || header.preds.len() != 2 || h.entry_bc_pc != 0 {
        return None;
    }
    let Jump {
        target,
        args: seed,
        is_backedge: false,
    } = &h.blocks[0].term
    else {
        return None;
    };
    if *target != header.id {
        return None;
    }
    let Branch {
        cond,
        then_bb,
        then_args,
        then_backedge: true,
        else_backedge: false,
        ..
    } = &header.term
    else {
        return None;
    };
    let mut tests = live(h, header);
    let decrement = tests.next()?;
    let F64Bin {
        op: NumBinOp::Add,
        a: count,
        b,
    } = decrement.op
    else {
        return None;
    };
    let test = tests.next()?;
    if test.val != *cond
        || tests.next().is_some()
        || !number(h, b, -1.)
        || !matches!(test.op, F64Cmp { op: CmpOp::Ge, a, b } if a == decrement.val && number(h,b,0.))
    {
        return None;
    }
    let body = &h.blocks[then_bb.0 as usize];
    let Jump {
        target,
        args: back,
        is_backedge: false,
    } = &body.term
    else {
        return None;
    };
    if *target != header.id || body.preds != [header.id] {
        return None;
    }
    let position = |v: ValId| header.params.iter().position(|&id| v == id);
    let from = |v: ValId| {
        body.params
            .iter()
            .position(|&id| id == v)
            .map(|p| then_args[p])
    };
    if from(back[position(count)?])? != decrement.val {
        return None;
    }

    let mut reads = Vec::new();
    let mut store = None;
    for ins in live(h, body) {
        if store.is_some() {
            return None;
        }
        match ins.op {
            LoadNumericElem { arr, idx, .. } if ins.ty.repr == Repr::I32 => {
                reads.push((arr, idx, ins.val))
            }
            I32Bin {
                op: Add | Mul | Shl | Shr | BitAnd,
                ..
            } => {}
            StoreIntegerElem { arr, idx, val, .. } => store = Some((arr, idx, val)),
            _ => return None,
        }
    }
    let (dst, out, stored) = store?;
    let r = reads
        .iter()
        .position(|&(a, idx, _)| a == dst && idx == out)?;
    let (_, _, old) = reads.swap_remove(r);
    let &[(src, input, y)] = reads.as_slice() else {
        return None;
    };
    if !matches!(h.inst(src).op, GuardNumericStorage { .. })
        || !matches!(h.inst(dst).op, GuardNumericStorage { writable: true, .. })
    {
        return None;
    }
    let index = |v: ValId| {
        let p = from(v)?;
        (immediate(h, back[position(p)?], Add) == Some((v, 1))).then_some(p)
    };
    let i = index(input)?;
    let j = index(out)?;
    let (lower, full_mask) = immediate(h, stored, BitAnd)?;
    let bits = full_mask.count_ones() as u8;
    if bits < 2
        || !bits.is_multiple_of(2)
        || full_mask > ibex_value::SMI_MAX as u32
        || full_mask != (1 << bits) - 1
    {
        return None;
    }
    let lower_terms = terms::<4>(h, lower)?;
    if !lower_terms.contains(&old) {
        return None;
    }
    let p = *lower_terms.iter().find(|v| body.params.contains(v))?;
    let carry = from(p)?;
    // These are all the loop-carried values. A failed element can resume
    // exactly at this header, even if an earlier write aliases the source.
    if header
        .params
        .iter()
        .any(|v| ![i, j, carry, count].contains(v))
    {
        return None;
    }
    let ci = position(carry)?;
    let upper = terms::<3>(h, back[ci])?;
    let (lo, hi) = factors(h, y, lower, bits, &lower_terms, &upper)?;
    if !fits(
        bits / 2,
        bound(h, lo, 2)?,
        bound(h, hi, 2)?,
        bound(h, seed[ci], 2)?,
    ) {
        return None;
    }
    Some(Product {
        src,
        dst,
        i,
        j,
        carry,
        count,
        lo,
        hi,
        bits,
    })
}

impl X64Emitter<'_> {
    pub(super) fn emit_products(&mut self, bi: usize, p: Product) {
        let gp = |v: ValId| {
            self.hir.val_ty(v).repr == Repr::I32
                && matches!(
                    self.lir.val_loc[v.0 as usize],
                    Loc::GpReg(_) | Loc::IntStack(_)
                )
        };
        let inputs = &self.lir.block_live_in[bi];
        if ![p.lo, p.hi, p.src, p.dst]
            .iter()
            .all(|v| inputs.contains(v))
            || ![p.lo, p.hi, p.i, p.j, p.carry].into_iter().all(gp)
            || ![p.src, p.dst].iter().all(|v| {
                matches!(
                    self.lir.val_loc[v.0 as usize],
                    Loc::GpReg(_) | Loc::IntStack(_)
                )
            })
            || self.hir.val_ty(p.count).repr != Repr::F64
            || !matches!(
                self.lir.val_loc[p.count.0 as usize],
                Loc::FpReg(_) | Loc::FpStack(_)
            )
        {
            return;
        }

        let scalar = self.buf.new_label();
        let finish = self.buf.new_label();
        self.guard_exact_i32(p.count, Rdi, scalar);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_ri(Rdi, 1);
        a.jcc(Cc::L, scalar);
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as i32;
        a.mov_rm32(Rax, R_VM, fuel);
        a.cmp32_rr(Rax, Rdi);
        a.jcc(Cc::Be, scalar);

        // Unsigned start + positive signed count fits a wide register.
        // GuardNumericStorage checked the logical length, backing and flags.
        // Only overwrite small integers in a value backing.
        self.load_gp(Rax, p.dst);
        self.load_gp(Rsi, p.j);
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_ri(Rax, 1);
        a.jcc(Cc::E, scalar);
        a.mov32_rr(Rsi, Rsi);
        a.mov_rm32(R11, Rax, SVA_OFF_LEN as i32 - 1);
        a.lea_sib(Rdx, Rsi, Rdi, 1, 0);
        a.cmp_rr(Rdx, R11);
        a.jcc(Cc::A, scalar);
        a.lea_sib(Rsi, Rax, Rsi, 4, SVA_OFF_DATA as i32 - 1);

        self.load_gp(Rax, p.src);
        self.load_gp(Rdx, p.i);
        let mut a = X64Asm::new(&mut self.buf);
        let tagged = a.buf.new_label();
        let ready = a.buf.new_label();
        a.mov32_rr(Rdx, Rdx);
        a.test32_ri(Rax, 1);
        a.jcc(Cc::Ne, tagged);
        a.mov_rm32(R11, Rax, DA_OFF_LEN as i32);
        a.lea_sib(Rdx, Rax, Rdx, 8, DA_OFF_DATA as i32);
        a.jmp(ready);
        // Retain bit zero of the tagged backing through the address
        // calculation. The load uses displacement -1 in this arm.
        a.buf.bind(tagged);
        a.mov_rm32(R11, Rax, SVA_OFF_LEN as i32 - 1);
        a.lea_sib(Rdx, Rax, Rdx, 4, SVA_OFF_DATA as i32);
        a.buf.bind(ready);
        self.load_gp(Rax, p.i);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(Rax, Rax);
        a.add_rr(Rax, Rdi);
        a.cmp_rr(Rax, R11);
        a.jcc(Cc::A, scalar);

        // No calls or collection until the original header. Temporarily
        // borrow four registers, retaining the exact state for a zero trip.
        let regs = [Rbx, R8, R9, Rcx];
        for (i, &reg) in regs.iter().enumerate() {
            a.mov_mr64(Rbp, OFF_TMP_OUT - 8 * i as i32, reg);
        }
        self.load_gp(Rax, p.hi);
        self.load_gp(R11, p.lo);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(Rax, Rax);
        a.mov32_rr(R11, R11);
        a.shl_imm(Rax, p.bits / 2);
        a.or_rr(Rax, R11);
        self.load_gp(R11, p.carry);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(R8, R11);
        a.mov_rr(R9, Rax);
        a.mov_rr(Rbx, Rdx);
        a.xor32_rr(Rcx, Rcx);

        let doubles = a.buf.new_label();
        a.test32_ri(Rbx, 1);
        a.jcc(Cc::E, doubles);
        let values = a.buf.new_label();
        a.buf.bind(values);
        a.mov_rm32_sib(Rax, Rbx, Rcx, 4, -1);
        let scaled = std::env::var_os("IBEX_JIT_NO_SCALED_PRODUCTS").is_none();
        if scaled {
            // Subtracting the tag leaves 8*x. A wrong tag leaves low bits
            // set, and a negative small integer retains its sign bit.
            a.sub_ri32(Rax, SV_TAG_SMI as i32);
            a.test32_ri(Rax, SV_TAG_MASK | 0x80000000);
            a.jcc(Cc::Ne, finish);
        } else {
            guard_nonnegative_smi(&mut a, Rax, finish);
            a.shr32_imm(Rax, 3);
        }
        step(&mut a, p.bits, values, finish, scaled, None);
        a.jmp(finish);
        a.buf.bind(doubles);
        // A double source produces x, so scale the invariant factor instead.
        if scaled {
            a.shl_imm(R9, 3);
        }
        let next = a.buf.new_label();
        a.buf.bind(next);
        a.movsd_rm_sib(F_SCR0, Rbx, Rcx, 8, 0);
        if std::env::var_os("IBEX_JIT_NO_PRODUCT_TRUNCATION").is_none() {
            // @ref LLP 0032.003#2.2 — factors() proves that only the mask and
            // shift consume this source. Both use ToInt32. Compare all 64
            // bits so negative results, overflow and the NaN sentinel miss.
            a.cvttsd2si_r64(Rax, F_SCR0);
            a.mov_ri64(R11, ibex_value::SMI_MAX as u64);
            a.cmp_rr(Rax, R11);
            a.jcc(Cc::A, finish);
        } else {
            Self::check_exact_int(&mut a, finish, Some(ibex_value::SMI_MAX));
        }
        step(&mut a, p.bits, next, finish, scaled, None);

        // RCX counts completed writes. A failed read resumes at the original
        // header before decrementing the remaining count or spending a tick.
        a.buf.bind(finish);
        // @ref LLP 0032.003#2.2 — a completed prefix leaves zero
        // iterations. The final decrement and comparison have no effects.
        let returns_carry = match &self.hir.blocks[bi].term {
            Branch { else_bb, else_args, .. } if else_args.is_empty() => {
                let exit = &self.hir.blocks[else_bb.0 as usize];
                matches!(exit.term, Return(v) if v == p.carry)
                    && live(self.hir, exit).next().is_none()
            }
            _ => false,
        };
        if returns_carry && std::env::var_os("IBEX_JIT_NO_PRODUCT_RETURN").is_none() {
            let partial = a.buf.new_label();
            a.cmp32_rr(Rcx, Rdi);
            a.jcc(Cc::Ne, partial);
            a.mov_rm32(Rax, R_VM, fuel);
            a.sub32_rr(Rax, Rcx);
            a.mov_mr32(R_VM, fuel, Rax);
            a.cvtsi2sd_r32(F_SCR0, R8);
            a.mov_rm64(R11, Rbp, super::x86_64::OFF_OUT_RET);
            a.movsd_mr(R11, 0, F_SCR0);
            a.xor32_rr(Rax, Rax);
            self.emit_epilogue_return_eax();
            self.buf.bind(partial);
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rr(Rax, R8);
        a.mov_rr(R11, Rcx);
        for (i, &reg) in regs.iter().enumerate() {
            a.mov_rm64(reg, Rbp, OFF_TMP_OUT - 8 * i as i32);
        }
        self.store_gp(p.carry, Rax);
        for v in [p.i, p.j] {
            self.load_gp(Rax, v);
            let mut a = X64Asm::new(&mut self.buf);
            a.add32_rr(Rax, R11);
            self.store_gp(v, Rax);
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32(Rax, R_VM, fuel);
        a.sub32_rr(Rax, R11);
        a.mov_mr32(R_VM, fuel, Rax);
        a.sub32_rr(Rdi, R11);
        a.cvtsi2sd_r32(F_SCR0, Rdi);
        self.store_fp(p.count, F_SCR0);
        self.buf.bind(scalar);
    }
}

fn guard_nonnegative_smi(a: &mut X64Asm<'_>, v: super::x86_64_enc::Gpr, miss: Label) {
    a.mov32_rr(Rdx, v);
    a.and32_ri(Rdx, SV_TAG_MASK | 0x80000000);
    a.cmp32_ri(Rdx, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
}

fn scaled_carry(a: &mut X64Asm<'_>, sum: super::x86_64_enc::Gpr, bits: u8) {
    // fits() bounds x*y + old + carry to 59 bits. The tagged old slot
    // supplies the tag of the result, below all three scaled terms.
    a.lea_sib(sum, sum, R8, 8, 0);
    a.mov_rr(R8, sum);
    a.sar_imm(R8, bits + 3);
    a.and32_ri(sum, (1 << (bits + 3)) - 1);
}

fn step(
    a: &mut X64Asm<'_>,
    bits: u8,
    top: Label,
    miss: Label,
    scaled: bool,
    backup: Option<super::x86_64_enc::Gpr>,
) {
    a.imul64_rr(Rax, R9);
    a.mov_rm32_sib(R11, Rsi, Rcx, 4, 0);
    guard_nonnegative_smi(a, R11, miss);
    if let Some(base) = backup {
        a.mov_mr32_sib(base, Rcx, 4, 0, R11);
    }
    if scaled {
        a.add_rr(Rax, R11);
        scaled_carry(a, Rax, bits);
    } else {
        a.shr32_imm(R11, 3);
        a.add_rr(Rax, R11);
        a.add_rr(Rax, R8);
        a.mov_rr(R8, Rax);
        a.sar_imm(R8, bits);
        a.and32_ri(Rax, (1 << bits) - 1);
        a.shl32_imm(Rax, 3);
        a.or32_ri(Rax, SV_TAG_SMI);
    }
    a.mov_mr32_sib(Rsi, Rcx, 4, 0, Rax);
    a.add_ri32(Rcx, 1);
    a.cmp32_rr(Rcx, Rdi);
    a.jcc(Cc::B, top);
}

#[cfg(all(test, unix, target_arch = "x86_64"))]
mod tests {
    use crate::snapshot::FeedbackSnapshot;
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::{
        cell::Cell,
        rc::Rc,
        sync::{Arc, Mutex},
    };

    // Mix 26-bit digits with both cross terms and the carry in a different
    // order from the algebraic proof. Start at offset one to exercise aliasing.
    const SOURCE: &str = r#"
        function advance(src, dst, i, j, count, factor, carry) {
            const a = src.data, b = dst.data;
            const lo = factor & 8191, hi = (factor >> 13) & 8191;
            while (--count >= 0) {
                const x = a[i] & 8191, y = a[i++] >> 13;
                const cross = lo*y + hi*x;
                const acc = x*lo + ((cross & 8191) << 13) + carry + b[j];
                carry = (cross >> 13) + y*hi + (acc >> 26);
                b[j++] = acc & 67108863;
            }
            return carry;
        }
        function digits() {
            const a = [{}];
            for (let i=8; i>=0; i--) a[i] = 268435455 - i;
            return a;
        }
        const u = digits(), v = digits();
        for (let i=0; i<10; i++) advance({data:u}, {data:v}, 1, 2, 7, 434212347, 919299);
        let x = digits(), y = digits(), j = 2, n = 7, factor = 536870911, c = 1073741823;
        CHANGE
        try {
            const result = advance({data:x}, {data:y}, 1, j, n, factor, c);
            print(result, 1/result);
        } catch (e) { print(e.name); }
        print(y.join(','));
    "#;

    #[derive(Clone, Copy)]
    enum Site {
        Loop,
        Entry,
        TwoLayouts,
        Call { single: bool },
    }

    fn run(src: &str, step: u64, jit: bool) -> (String, Vec<u64>, bool) {
        run_checked(src, step, jit, Site::Loop)
    }

    fn run_checked(src: &str, step: u64, jit: bool, site: Site) -> (String, Vec<u64>, bool) {
        let code = ibex_compile::compile_source(src, &Default::default()).unwrap();
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        vm.heap.gc_stress = true;
        vm.state.gc_stress = 1;
        let output = Arc::new(Mutex::new(String::new()));
        let log = output.clone();
        vm.print_sink = Some(Box::new(move |s| log.lock().unwrap().push_str(s)));
        let matched = Rc::new(Cell::new(false));
        if jit {
            install_runtime_jit(
                &mut vm,
                CompileConfig {
                    verify_always: true,
                    clobber_dead: true,
                    ..Default::default()
                },
                4,
            );
            let mut hook = vm.jit_compile_hook.take().unwrap();
            let found = matched.clone();
            vm.jit_compile_hook = Some(Box::new(move |vm, mid, id| {
                let entry = hook(vm, mid, id)?;
                let feedback = FeedbackSnapshot::capture_live(vm, mid, id);
                let view = vm.modules[mid as usize].view();
                if let Ok((h, lir, _)) = crate::compile_with_vm(
                    &view, id, &feedback, CompileConfig::default(), Some((vm, mid)),
                ) && match site {
                    Site::Loop => (0..h.blocks.len()).any(|bi| super::select(&h, bi).is_some()),
                    Site::Entry => super::entry::selects(&h),
                    Site::TwoLayouts => super::entry::selects(&h) && h.insts.iter().any(|i| {
                        !i.dead && matches!(i.op, crate::hir::HirOp::LoadObjSlotPoly { .. })
                    }),
                    Site::Call { single } => lir.methods.iter().any(|m|
                        m.product.is_some_and(|p| p.single == single)
                    ),
                } {
                    found.set(true);
                }
                Some(entry)
            }));
        }
        let mut outcome = vm.run_module_stepped(code).unwrap();
        let mut pauses = Vec::new();
        while matches!(outcome, RunOutcome::OutOfFuel) {
            pauses.push(vm.fuel_spent());
            assert!(pauses.len() < 512);
            outcome = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(outcome, RunOutcome::Completed(_)));
        pauses.push(vm.fuel_spent());
        (output.lock().unwrap().clone(), pauses, matched.get())
    }

    fn caller() -> String {
        let kernel = SOURCE.split_once("const u = digits()").unwrap().0;
        let mut src = kernel
            .replace("advance(src, dst", "advance(dst")
            .replace("src.data", "this.data");
        src.push_str(r#"
            function Box(data) { this.data = data; }
            Box.prototype.step = advance;
            function run(a, b, q) {
                let t = 0;
                for (let i=0; i<5; ++i) t += a.step(b, q.i, q.j, 1, q.x, 0);
                return t;
            }
            const a = new Box(digits()), b = new Box(digits());
            for (let k=0; k<8; k++) a.step(b, 1, 1, 7, 62000, 4);
        "#);
        src
    }

    #[test]
    fn one_product_call_preserves_aliases_saved_method_and_fuel() {
        let mut src = caller();
        src.push_str(r#"
            const q = {i:1, j:1, x:424248};
            let t = 0;
            for (let k=0; k<8; k++) t += run(a, b, q);
            print(t, b.data.join(','));
            print(run(a, a, q), a.data.join(','));
            q.j=2; q.x=532671234.5;
            print(run(a, b, q), b.data.join(','));
            let reads=0;
            Object.defineProperty(q, 'x', {get(){
                if (++reads===1) Box.prototype.step = function(){return -9;};
                return 2509;
            }});
            print(run(a, b, q), reads, b.data.join(','));
        "#);
        for step in [u64::MAX, 1, 2, 3, 7, 17] {
            let (expected, pauses, _) = run(&src, step, false);
            let (actual, stops, selected) = run_checked(&src, step, true, Site::Call { single: true });
            if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_SINGLE_PRODUCT").is_none() {
                assert!(selected, "expected a single-step product at the caller");
            }
            assert_eq!((actual, stops), (expected, pauses), "step {step}");
        }
    }

    #[test]
    fn single_product_checks_live_storage_and_exact_indices() {
        let mut src = caller();
        src.push_str(r#"
            const q = {i:1, j:1, x:424248};
            for (let k=0; k<8; k++) run(a, b, q);
            for (const index of [0, -0, 1.25, NaN, Infinity, -1, 4294967297, 8, 9]) {
                q.i=index; q.j=2;
                print(run(a, b, q), b.data.join(','));
                q.i=2; q.j=index;
                print(run(a, b, q), b.data.join(','));
            }
            q.j=1;
            const d = new Box([1.5, 23.5, 123.5]);
            print(run(d, b, q), b.data.join(','));
            print(run(a, d, q), d.data.join(','));
            Object.defineProperty(b.data,'1',{get(){print('get');return 5;},set(v){print('set',v);}});
            print(run(a, b, q));
            Object.freeze(a.data);
            try { print(run(a, a, q)); } catch (e) { print(e.name); }
            print(a.data.join(','));
        "#);
        for step in [u64::MAX, 3, 17] {
            let (expected, pauses, _) = run(&src, step, false);
            let (actual, stops, selected) = run_checked(&src, step, true, Site::Call { single: true });
            if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_SINGLE_PRODUCT").is_none() {
                assert!(selected, "expected a single-step product at the caller");
            }
            assert_eq!((actual, stops), (expected, pauses), "step {step}");
        }
    }

    #[test]
    fn bounded_product_call_preserves_overlapping_writes_and_fuel() {
        let mut src = caller().replace("1, q.x, 0", "q.n, q.x, q.c");
        src.push_str(r#"
            const q = {i:1, j:2, n:7, x:424248, c:1122};
            for (let k=0; k<6; k++) run(a, b, q);
            print(run(a, a, q), a.data.join(','));
            const d = new Box([1.5, 23.5, 424242.5, 8, 1024, 33, 99, 121]);
            print(run(d, b, q), b.data.join(','));
            d.data[7]=NaN;
            print(run(d, b, q), b.data.join(','));
            q.j=0; q.c=919299; q.x=532671234.5;
            a.data[7]={valueOf(){print(a.data[0]); return 33;}};
            print(run(a, a, q), a.data.join(','));
        "#);
        for step in [u64::MAX, 2, 7, 8, 9, 17] {
            let (expected, pauses, _) = run(&src, step, false);
            let (actual, stops, selected) = run_checked(&src, step, true, Site::Call { single: false });
            if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_PRODUCT_CALLS").is_none() {
                assert!(selected, "expected a bounded product at the caller");
            }
            assert_eq!((actual, stops), (expected, pauses), "step {step}");
        }
    }

    #[test]
    fn tagged_product_pairs_observe_aliases_and_restore_on_either_lane() {
        let mut src = caller().replace("1, q.x, 0", "q.n, q.x, q.c");
        src.push_str(r#"
            const q = {i:1, j:1, n:6, x:424248, c:1122};
            for (let k=0; k<6; k++) run(a, b, q);
            for (const n of [6, 5]) {
                q.n=n;
                for (const j of [0, 1, 2, 3]) {
                    q.j=j;
                    a.data=digits();
                    print(run(a, a, q), a.data.join(','));
                }
            }
            q.j=1; q.n=6;
            for (const k of [5, 6]) {
                a.data=digits(); b.data=digits();
                delete a.data[k];
                print(run(a, b, q), b.data.join(','));
                a.data=digits(); b.data=digits();
                b.data[k]={valueOf(){print(b.data[3]); return 7;}};
                print(run(a, b, q), b.data.join(','));
            }
        "#);
        for step in [u64::MAX, 7, 9] {
            let (expected, pauses, _) = run(&src, step, false);
            let (actual, stops, selected) = run_checked(&src, step, true, Site::Call { single: false });
            if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_PRODUCT_CALLS").is_none() {
                assert!(selected);
            }
            assert_eq!((actual, stops), (expected, pauses), "step {step}");
        }
    }

    #[test]
    fn product_carry_keeps_the_saved_read_and_commits_the_call_once() {
        super::EMITTED_CARRY.set(false);
        let mut src = caller().replace(
            "t += a.step(b, q.i, q.j, 1, q.x, 0);",
            "t += (b.data[q.j + q.n] += a.step(b, q.i, q.j, q.n, q.x, q.c));",
        );
        src.push_str(r#"
            const q = {i:1, j:1, n:7, x:424248, c:1122};
            b.data[8] = 4;
            for (let k=0; k<6; k++) run(a, b, q);
            print(run(a, b, q), b.data.join(','));
            b.data[8] = 268435455;
            print(run(a, b, q), b.data.join(','));
            b.data[8] = 12;
            const prev = b.data;
            let reads = 0;
            Object.defineProperty(q, 'x', {get(){
                if (++reads === 1) b.data[8] = 99;
                if (reads === 3) b.data = digits();
                return 2521;
            }});
            print(run(a, b, q), reads, prev.join(','), b.data.join(','));
            b.data[8] = {valueOf(){print('convert', b.data[1]); return 32;}};
            print(run(a, b, q), b.data.join(','));
        "#);
        for step in [u64::MAX, 7, 8, 9, 17] {
            let (expected, pauses, _) = run(&src, step, false);
            let (actual, stops, selected) = run_checked(&src, step, true, Site::Call { single: false });
            if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_PRODUCT_CALLS").is_none() {
                assert!(selected, "expected a bounded product at the caller");
            }
            assert_eq!((actual, stops), (expected, pauses), "step {step}");
        }
        if std::env::var_os("IBEX_JIT_NO_PRODUCT_CALLS").is_none()
            && std::env::var_os("IBEX_JIT_NO_CARRY_STORE").is_none()
        {
            assert!(super::EMITTED_CARRY.get());
        }
    }

    #[test]
    fn product_index_and_following_read_preserve_effects_and_fuel() {
        let mut src = caller();
        src.truncate(src.find("function run").unwrap());
        src.push_str(r#"
            function run(a, b) {
                const arr = b.data, src = a.data;
                for (let i=0; i<a.end; ++i) {
                    let j = i + a.n;
                    arr[j] += a.step(b, i, i, a.n, src[i+1], 0);
                    while (arr[j] >= 4096) {
                        arr[j] -= 4096;
                        ++j;
                    }
                }
            }
            const a = new Box(digits()), b = new Box(digits());
            a.n=2; a.end=5;
            for (let i=0; i<9; ++i) {
                a.data[i]=5+i;
                b.data[i]=7;
            }
            for (let k=0; k<8; k++) a.step(b, 1, 1, 2, 62000, 4);
            for (let k=0; k<8; k++) run(a,b);
            print(b.data.join(','));
            b.data[6]=5000;
            run(a,b);
            print(b.data.join(','));
            let writes=0,reads=0;
            Object.defineProperty(b.data,'6',{get(){++reads;return 3;},set(v){++writes;}});
            run(a,b);
            print(writes,reads,b.data.join(','));
        "#);
        for step in [u64::MAX, 3, 5, 13] {
            super::EMITTED_CARRY_READ.set(false);
            super::EMITTED_INDEX_PROOF.set(false);
            let (expected, pauses, _) = run(&src, step, false);
            let (actual, stops, selected) = run_checked(&src, step, true, Site::Call { single: false });
            assert_eq!((actual, stops), (expected, pauses), "step {step}");
            if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_PRODUCT_CALLS").is_none() {
                assert!(selected);
                if std::env::var_os("IBEX_JIT_NO_INDEX_PROOF").is_none() {
                    assert!(super::EMITTED_INDEX_PROOF.get());
                }
                if std::env::var_os("IBEX_JIT_NO_CARRY_STORE").is_none()
                    && std::env::var_os("IBEX_JIT_NO_CARRY_READ").is_none()
                {
                    assert!(super::EMITTED_CARRY_READ.get());
                }
            }
        }
        // Reuse a writable inline global. With optional APIs enabled, a new
        // binding can land in overflow storage, outside this specialization.
        let mut checked = format!("globalThis.parseInt=268435456;\n{}", src.replace("4096", "parseInt"));
        checked.truncate(checked.find("b.data[6]=5000").unwrap());
        checked.push_str(r#"
            for (const n of [4096.5, 4096, NaN, Infinity, 268435456]) {
                parseInt=n;
                b.data[6]=5000;
                run(a,b);
                print(b.data.join(','));
            }
            Object.defineProperty(globalThis, "parseInt", {get(){ print('parseInt'); return Infinity; }});
            run(a,b);
            print(b.data.join(','));
        "#);
        for step in [u64::MAX, 7] {
            super::EMITTED_CARRY_CMP.set(false);
            let (expected, pauses, _) = run(&checked, step, false);
            let (actual, stops, _) = run(&checked, step, true);
            assert_eq!((actual, stops), (expected, pauses), "step {step}");
            if step == u64::MAX && ["PRODUCT_CALLS", "CARRY_STORE", "CARRY_READ", "CARRY_CMP"]
                .iter().all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
            {
                assert!(super::EMITTED_CARRY_CMP.get());
            }
        }
        // Fractional counters must still use the original keys.
        for variant in [
            src.replace("i=0; i<a.end", "i=0.25; i<a.end"),
            // A whole number still needs the full unsigned bounds check.
            src.replace("src[i+1]", "src[(i+1)*4294967296+1]"),
        ] {
            let (expected, pauses, _) = run(&variant, 7, false);
            let (actual, stops, _) = run(&variant, 7, true);
            assert_eq!((actual, stops), (expected, pauses));
        }
    }

    #[test]
    fn triangular_products_preserve_limits_aliases_and_fuel() {
        let mut src = caller();
        src.truncate(src.find("function Box").unwrap());
        src.push_str(r#"
            globalThis.parseInt=268435456;
            function Box(data) { this.data = data; this.n = 5; }
            Box.prototype.step = advance;
            function run(a,b) {
                const x = a.data, y=b.data;
                let i;
                for (i=0; i<a.n-1; ++i) {
                    const c = a.step(b,i,2*i,1,x[i],0);
                    if ((y[i+a.n] += a.step(b,i+1,2*i+1,a.n-i-1,3*x[i],c)) >= parseInt) {
                        print('excess', i, y[i+a.n]);
                    }
                }
                return i;
            }
            const a = new Box(digits()), b = new Box(digits());
            for (let i=0; i<9; ++i) { a.data[i]=35000007+i; b.data[i]=7; }
            for (let k=0; k<8; k++) a.step(b,1,1,2,62000,4);
            for (let k=0; k<10; k++) print(run(a,b),b.data.join(','));

            parseInt = 207000000.5; // a late carry takes the true branch
            print(run(a,b),b.data.join(','));
            parseInt = Infinity;
            print(run(a,a),a.data.join(','));
            b.data[8]=268435455; // a successful prefix would need a box
            print(run(a,b),b.data.join(','));
            a.data[3]=3.5;
            print(run(a,b),b.data.join(','));
            a.data[3]=4;
            Object.defineProperty(b.data,'6',{ get(){print('get');return 2}, set(v){print('set',v)} });
            print(run(a,b),b.data.join(','));
            Box.prototype.step = function(){print('new');return 11};
            print(run(a,b),b.data.join(','));
        "#);
        for step in [u64::MAX, 7, 26, 27, 128] {
            super::EMITTED_TRIANGULAR.set(false);
            let (expected, pauses, _) = run(&src, step, false);
            let (actual, stops, _) = run(&src, step, true);
            assert_eq!((actual, stops), (expected, pauses), "step {step}");
            if step == u64::MAX && ["PRODUCT_CALLS", "SINGLE_PRODUCT", "TRIANGULAR"]
                .iter().all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
            {
                assert!(super::EMITTED_TRIANGULAR.get());
            }
        }
    }

    #[test]
    fn sliding_products_preserve_live_fields_and_order() {
        let mut src = caller();
        src.truncate(src.find("function Box").unwrap());
        src.push_str(r#"
            globalThis.parseInt=268435456;
            function Box(data) { this.data = data; this.n=4; }
            Box.prototype.step = advance;
            function Window(a) { this.owner=a; this.scale=7; }
            Window.prototype.run = function(b) {
                const y=b.data;
                let i;
                for (i=0; i<this.owner.n; ++i) {
                    let factor = (y[i] & 8191) * this.scale + (y[i] >> 13) & 1048575;
                    let j = i + this.owner.n;
                    y[j] += this.owner.step(b,0,i,this.owner.n,factor,0);
                    while(y[j]>=parseInt){ y[j]-=parseInt; ++j; }
                }
                return i;
            };
            const a = new Box(digits()), b = new Box(digits());
            for (let i=0; i<9; ++i) { a.data[i]=35000007+i; b.data[i]=7; }
            for (let k=0; k<8; k++) a.step(b,1,1,2,62000,4);
            const w=new Window(a);
            for (let k=0; k<10; k++) print(w.run(b),b.data.join(','));

            parseInt = 100000.5;
            b.data[7]=180000;
            print(w.run(b),b.data.join(','));
            parseInt=Infinity;
            a.data=[1, 2, 3, 4];
            print(w.run(b),b.data.join(','));
            a.data[3]=3.5;
            print(w.run(b),b.data.join(','));
            a.data=b.data;
            print(w.run(b),b.data.join(','));
            w.scale=0.5;
            print(w.run(b),b.data.join(','));
            let calls=0;
            Object.defineProperty(Box.prototype,'step',{ get(){++calls;return advance} });
            print(w.run(b),b.data.join(','),calls);
        "#);
        let enabled = ["PRODUCT_CALLS", "SLIDING_PRODUCT", "REPEAT_INTS", "MASKED_SUMS"]
            .iter().all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none());
        for step in [u64::MAX, 7, 24, 25, 100] {
            super::EMITTED_SLIDING.set(false);
            let (expected, pauses, _) = run(&src, step, false);
            let (actual, stops, _) = run(&src, step, true);
            assert_eq!((actual, stops), (expected, pauses), "step {step}");
            if step == u64::MAX && enabled {
                assert!(super::EMITTED_SLIDING.get());
            }
        }

        // The square is exact for 15-bit fields. At 2^27+1 its low
        // bit rounds away before the mask, unlike wrapping i32 arithmetic.
        src.truncate(src.find("parseInt = 100000.5").unwrap());
        let mut wide = src.replace(
            "(y[i] & 8191) * this.scale + (y[i] >> 13)",
            "((y[i] & 8191) + (y[i] >> 13) + this.scale * this.scale)",
        );
        wide.push_str(r#"
            w.scale = 134217729;
            for (let i=0; i<9; ++i) b.data[i]=7;
            print(w.run(b), b.data.join(','));
        "#);
        super::EMITTED_SLIDING.set(false);
        let (expected, pauses, _) = run(&wide, u64::MAX, false);
        let (actual, stops, _) = run(&wide, u64::MAX, true);
        assert_eq!((actual, stops), (expected, pauses));
        if enabled {
            assert!(super::EMITTED_SLIDING.get());
        }
    }

    #[test]
    fn product_columns_match_ordered_carries_and_live_masks() {
        let mut kernel = caller();
        kernel.truncate(kernel.find("function Box").unwrap());
        kernel = kernel
            .replace("(factor >> 13) & 8191", "factor >> 14")
            .replace("8191", "16383")
            .replace(">> 13", ">> 14")
            .replace("<< 13", "<< 14")
            .replace(">> 26", ">> 28")
            .replace("67108863", "268435455");
        let setup = r#"
            globalThis.parseInt=268435455;
            globalThis.parseFloat=268435456;
            function Box(data) { this.data=data; this.n=4; }
            Box.prototype.step=advance;
            function Window(a) { this.owner=a; this.scale=7; this.hi=32767; this.um=8191; }
            const a=new Box(digits()), b=new Box(digits());
            for (let i=0; i<9; ++i) { a.data[i]=35000007+i; b.data[i]=7; }
            for (let k=0; k<8; k++) a.step(b,1,1,2,62000,4);
            const w=new Window(a);
        "#;
        let diagonal = r#"
            function run(a,b) {
                const x=a.data, y=b.data;
                let i;
                for(i=0; i<a.n-1; ++i) {
                    const c=a.step(b,i,2*i,1,x[i],0);
                    if ((y[i+a.n]+=a.step(b,i+1,2*i+1,a.n-i-1,2*x[i],c))>=parseFloat)
                        print('excess', i, y[i+a.n]);
                }
                return i;
            }
        "#;
        let sliding = r#"
            Window.prototype.run=function(b) {
                const y=b.data;
                let i;
                for(i=0; i<this.owner.n; ++i) {
                    const k=y[i]&32767;
                    const factor=(k*this.scale+(((k*this.hi+(y[i]>>15)*this.scale)&this.um)<<15))&parseInt;
                    let j=i+this.owner.n;
                    y[j]+=this.owner.step(b,0,i,this.owner.n,factor,0);
                    while (y[j]>=parseFloat) { y[j]-=parseFloat; ++j; }
                }
                return i;
            };
        "#;
        let exercise = r#"
            for(let k=0;k<10;k++) print(CALL,b.data.join(','));
            for(const n of [16,17,21,22,24,25,36,37,38,48,49]) {
                a.n=n;
                const x=n%2?[{}]:[], y=[{}];
                for(let i=0;i<2*n;i++) {
                    x[i]=268435455-67*i;
                    y[i]=i<n?268435455-i:7;
                }
                x[n-1]=4095;
                a.data=x;
                b.data=y;
                print(CALL,y.join(','));
            }
            a.n=24;
            // Repeat the lossy inputs on double storage before exercising
            // the tagged backing left by the last odd width above.
            const tagged=a.data;
            a.data=[];
            for(let i=0;i<24;i++) a.data[i]=i+1;
            for(const v of [-0,3.5]) {
                for(let i=0;i<48;i++) b.data[i]=8+i;
                a.data[23]=v;
                print(CALL,b.data.join(','));
            }
            a.data=tagged;
            a.data[23]=2;
            for(const k of [1,2,3,4,5,6,7]) {
                for(let i=0;i<48;i++) b.data[i]=8+i;
                w.um=k===1?17:8191;
                parseInt=k===2?268435453:268435455;
                w.scale=k===3?134217729:7;
                if(k===4) b.data[46]=268435455;
                if(k===5) a.data[23]=-0;
                if(k===6) a.data[23]=3.5;
                if(k===7) a.data=b.data;
                print(CALL,b.data.join(','));
            }
        "#;
        for (body, call, emitted) in [
            (diagonal, "run(a,b)", &super::EMITTED_DIAGONAL_COLUMNS),
            (sliding, "w.run(b)", &super::EMITTED_SLIDING_COLUMNS),
        ] {
            let src = format!("{kernel}{setup}{body}{}", exercise.replace("CALL", call));
            for step in [u64::MAX, 251] {
                emitted.set(false);
                let (expected, pauses, _) = run(&src, step, false);
                let (actual, stops, _) = run(&src, step, true);
                assert_eq!((actual, stops), (expected, pauses), "{call}, step {step}");
                if step == u64::MAX
                    && (std::is_x86_feature_detected!("avx2")
                        || (std::is_x86_feature_detected!("avx512f")
                            && std::is_x86_feature_detected!("avx512dq")
                            && std::is_x86_feature_detected!("avx512vl")))
                    && [
                        "COLUMNS",
                        "AVX2_SLIDING",
                        "AVX2_DIAGONAL",
                        "PRODUCT_CALLS",
                        "SINGLE_PRODUCT",
                        "TRIANGULAR",
                        "SLIDING_PRODUCT",
                        "REPEAT_INTS",
                        "MASKED_SUMS",
                    ]
                    .iter()
                    .all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
                {
                    assert!(emitted.get(), "expected column path for {call}");
                }
            }
        }
    }

    #[test]
    fn left_shift_copy_observes_partial_writes() {
        let src = r#"
            function Box(data) { this.data=data; this.n=13; this.tag=1; }
            Box.prototype.drop=function(n,output){
                const x=this.data, y=output.data;
                for(let i=n; i<this.n; ++i) y[i-n]=x[i];
                output.n=Math.max(this.n-n,0);
                output.tag=this.tag;
            };
            const d=[{}];
            for(let i=0;i<14;i++)d[i]=i+3;
            const a=new Box(d), b=new Box([1,2,3,4,5,6]);
            for(let i=0;i<12;i++){
                a.n=13;
                a.drop(3,a);
                print(a.data.join(','),a.n);
            }
            a.n=13;
            a.drop(5,b);
            print(b.data.join(','),b.n);
            for(let i=0;i<14;i++)d[i]=i+9;
            delete d[9];
            a.drop(4,a);
            print(d.join(','),a.n);
            a.n=13;
            Object.defineProperty(d,'5',{set(x){print('setter',x,d[2]);},get(){print('getter');return 2;}});
            a.drop(2,a);
            print(d.join(','),a.n);
            a.n=12;
            a.drop(0.5,a);
            print(d.join(','),a.n);
        "#;
        for step in [u64::MAX, 7, 11, 12] {
            super::EMITTED_SHIFT_COPY.set(false);
            let (expected, pauses, _) = run(src, step, false);
            let (actual, stops, _) = run(src, step, true);
            assert_eq!((actual, stops), (expected, pauses), "step {step}");
            if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_SHIFT_COPY").is_none() {
                assert!(super::EMITTED_SHIFT_COPY.get());
            }
        }
    }

    #[test]
    fn double_product_pairs_restore_the_prefix_on_either_lane() {
        let mut src = caller().replace("1, q.x, 0", "q.n, q.x, q.c");
        src.push_str(r#"
            const q = {i:0, j:1, n:8, x:536870911, c:1122};
            for (let k=0; k<6; k++) run(a, b, q);
            const d = new Box([1.5, 23.5, 424242.5, 8, 1024, 33, 99, 268435455.5]);
            for (const n of [1, 2, 7, 8]) {
                q.n=n;
                print(run(d, b, q), b.data.join(','));
            }
            d.data[7]=NaN;
            print(run(d, b, q), b.data.join(','));
            d.data[7]=7.5; d.data[6]=268435456;
            print(run(d, b, q), b.data.join(','));
            d.data[6]=6.5; b.data[8]=-1;
            print(run(d, b, q), b.data.join(','));
            b.data[7]={valueOf(){print(b.data[3]); return 5;}};
            print(run(d, b, q), b.data.join(','));
        "#);
        for step in [u64::MAX, 8, 9, 10, 17] {
            let (expected, pauses, _) = run(&src, step, false);
            let (actual, stops, selected) = run_checked(&src, step, true, Site::Call { single: false });
            if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_PRODUCT_CALLS").is_none() {
                assert!(selected, "expected a bounded product at the caller");
            }
            assert_eq!((actual, stops), (expected, pauses), "step {step}");
        }
    }

    #[test]
    fn product_entry_checks_both_layouts_before_writing() {
        let kernel = SOURCE.split_once("const u = digits()").unwrap().0;
        for (fields, same_slot) in [("data:v, extra:1", true), ("extra:1, data:v", false)] {
            let src = format!(r#"{kernel}
                const u = digits(), v = digits();
                const src = {{data:u}}, left = {{data:v}}, right = {{{fields}}};
                for (let i=0; i<10; i++) {{
                    advance(src, i%2 ? right : left, 1, 2, 1, 434212347, 919299);
                }}
                print(advance(src, left, 1, 2, 7, 62000, 4), v.join(','));
                print(advance(src, right, 1, 2, 7, 62000, 4), v.join(','));
                right.data = u;
                print(advance(src, right, 1, 2, 7, 62000, 4), u.join(','));
                let seen=0;
                Object.defineProperty(right,'data',{{get(){{seen++;return v;}}}});
                print(advance(src, right, 1, 2, 7, 62000, 4), v.join(','), seen);
            "#);
            for step in [u64::MAX, 1, 7, 8, 9] {
                let (expected, pauses, _) = run(&src, step, false);
                let (result, stops, direct) = run_checked(&src, step, true, Site::TwoLayouts);
                if step == u64::MAX {
                    assert_eq!(direct, same_slot, "{fields}");
                }
                assert_eq!((result, stops), (expected, pauses), "{fields} at {step}");
            }
        }
    }

    #[test]
    fn product_entry_restores_overlapping_writes_before_replay() {
        for change in [
            "n=64;",
            "n=65;",
            "n=64; y[65]=0.5;",
            "n=64; y=x; j=0; x[64]=undefined;",
            "n=64; y=x; j=0; x[64]={valueOf(){print(x[1]);return 33}};",
            "n=64; y=x; j=2; x[65]=-1;",
            "n=64; j=1.5;",
        ] {
            let src = SOURCE.replace(
                "CHANGE",
                &format!("for (let t=9;t<68;t++) x[t]=y[t]=t; {change}"),
            );
            for step in [61, 64, 65, u64::MAX] {
                let (expected, pauses, _) = run(&src, step, false);
                let (result, actual, direct) = run_checked(&src, step, true, Site::Entry);
                if step == u64::MAX {
                    assert!(direct, "expected a direct product entry");
                }
                assert_eq!((result, actual), (expected, pauses), "{change} at {step}");
            }
        }
    }

    #[test]
    fn wide_product_preserves_partial_writes_carry_and_fuel() {
        for change in [
            "",
            "y=x;",
            "y=x; j=0;",
            "x=[1,2,3,4,5,6,7,8,9];",
            "x=[1,2,3,4,-0,6,7,8,9];",
            // Only source halves are coerced by bitwise operators. A miss
            // after a fractional source still has to recover the raw double.
            "x=[1,1.9,-0.75,-0,8191.5,8192.75,268435455.75,0.5,9];",
            "x=[1,2.25,3,4.5,5.75,6,7,8,9]; y[5]=1.25;",
            "x=[1,2.75,3,4294967303,5,6,7,8,9];",
            "x=[1,2.75,3,-4294967292,5,6,7,8,9];",
            "x=[1,2.75,NaN,Infinity,-Infinity,6,7,8,9];",
            "x=[1,2.75,3,4,-2.5,6,7,8,9];",
            "x[5]=-1;",
            "y[5]=-1;",
            "y[5]=268435456;",
            "delete x[4];",
            "delete y[6];",
            "Object.freeze(y);",
            "x.length=5;",
            "y[4]={valueOf(){print('coerce');return 5}};",
            "factor=-7;",
            "factor=536870911.75;",
            "factor=-0.75;",
            "factor=-0;",
            "factor=NaN;",
            "factor=Infinity;",
            "factor=4294967299;",
            "factor=434212347.5; y[5]=0.5;",
            "c=0.75;",
            "c=-0; n=0;",
            "n=1; y=x; j=1;",
            "n=1; x[1]=-1;",
            "n=1; delete y[2];",
            "n=5.5;",
        ] {
            let src = SOURCE.replace("CHANGE", change);
            for step in [1, 7, 8, 17, u64::MAX] {
                let (expected, pauses, _) = run(&src, step, false);
                let (result, actual, matched) = run(&src, step, true);
                if step == u64::MAX {
                    assert!(matched, "expected an eligible loop");
                }
                assert_eq!((result, actual), (expected, pauses), "{change} at {step}");
            }
        }
    }

    #[test]
    fn wide_product_keeps_the_tag_and_carry_distinct_at_full_width() {
        let template = SOURCE
            .replace("(factor >> 13) & 8191", "factor >> 14")
            .replace("8191", "16383")
            .replace(">> 13", ">> 14")
            .replace("<< 13", "<< 14")
            .replace(">> 26", ">> 28")
            .replace("67108863", "268435455");
        for change in [
            "x=[0,268435455.75,0,1.5,2,3,4,5,6];",
            "x[3]=0; y[3]=0;",
            "y=x;",
            "x[4]=-268435456;",
            "x[3]={valueOf(){print('coerce');return 11}};",
            "y[4]=undefined;",
        ] {
            let src = template.replace("CHANGE", change);
            for step in [9, u64::MAX] {
                let (expected, pauses, _) = run(&src, step, false);
                let (result, actual, matched) = run(&src, step, true);
                if step == u64::MAX {
                    assert!(matched, "expected an eligible loop");
                }
                assert_eq!((result, actual), (expected, pauses), "{change} at {step}");
            }
        }
    }

    #[test]
    fn wide_product_keeps_work_after_the_loop() {
        let src = SOURCE.replace("CHANGE", "n=1;")
            .replace("return carry;", "print('done'); return carry;");
        for step in [7, u64::MAX] {
            let (expected, pauses, _) = run(&src, step, false);
            let (result, actual, _) = run(&src, step, true);
            assert_eq!((result, actual), (expected, pauses));
        }
    }

    #[test]
    fn wide_product_requires_closed_nonnegative_ranges() {
        let carry = (1 << 30) - 1;
        assert!(super::fits(13, 8191, 8191, carry));
        assert!(super::fits(14, 16383, 32767, carry));
        assert!(!super::fits(13, 8192, 8191, carry));
        assert!(!super::fits(13, 8191, 65535, carry));
        assert!(!super::fits(14, 16383, 32767, i32::MAX as u64));
    }

    #[test]
    fn wide_product_rejects_mismatched_carries_and_masks() {
        for (original, replacement) in [
            ("lo*y + hi*x", "lo*y + lo*x"),
            ("cross >> 13", "cross >> 12"),
            ("y*hi +", "y*lo +"),
            ("acc >> 26", "acc >> 27"),
            ("acc & 67108863", "acc & 33554431"),
        ] {
            let src = SOURCE.replace("CHANGE", "").replace(original, replacement);
            let (result, pauses, matched) = run(&src, u64::MAX, true);
            assert!(!matched, "unexpected fusion for {replacement}");
            let (expected, expected_pauses, _) = run(&src, u64::MAX, false);
            assert_eq!((result, pauses), (expected, expected_pauses));
        }
    }
}
