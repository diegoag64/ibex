//! Fuse a split product and the carry it generates into a wide multiply-add.
//! @ref LLP 0032.003#2.2 — prove the original integer bounds and preserve the scalar header.
use super::x86_64_ring::{live, number};
use crate::hir::{
    CmpOp, HirFunction,
    HirOp::*,
    IntBinOp::{self, *},
    NumBinOp, Repr,
    Terminator::*,
    ValId,
};
use crate::lir::Loc;

#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
pub(super) mod entry;

pub(super) struct Product {
    pub(super) src: ValId,
    pub(super) dst: ValId,
    pub(super) i: ValId,
    pub(super) j: ValId,
    pub(super) carry: ValId,
    pub(super) count: ValId,
    pub(super) lo: ValId,
    pub(super) hi: ValId,
    pub(super) bits: u8,
}

pub(super) fn pair(h: &HirFunction, id: ValId, want: IntBinOp) -> Option<(ValId, ValId)> {
    let I32Bin { op, a, b } = h.inst(id).op else {
        return None;
    };
    (op == want).then_some((a, b))
}

pub(super) fn immediate(h: &HirFunction, id: ValId, op: IntBinOp) -> Option<(ValId, u32)> {
    let (a, b) = pair(h, id, op)?;
    let ConstI32(n) = h.inst(b).op else {
        return None;
    };
    Some((a, n.try_into().ok()?))
}

pub(super) fn times(h: &HirFunction, id: ValId, v: ValId) -> Option<ValId> {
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
pub(super) fn fits(k: u8, lo: u64, hi: u64, carry: u64) -> bool {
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

impl Product {
    // All four invariants must still be readable at the header. A miss
    // writes back just the four loop parameters, without rematerializing.
    pub(super) fn allocated(
        &self,
        h: &HirFunction,
        lir: &crate::lir::LirFunction,
        bi: usize,
    ) -> bool {
        let gp = |v: ValId| matches!(lir.val_loc[v.0 as usize], Loc::GpReg(_) | Loc::IntStack(_));
        let inputs = &lir.block_live_in[bi];
        [self.lo, self.hi, self.src, self.dst]
            .iter()
            .all(|v| inputs.contains(v))
            && [self.lo, self.hi, self.i, self.j, self.carry]
                .into_iter()
                .all(|v| h.val_ty(v).repr == Repr::I32 && gp(v))
            && gp(self.src)
            && gp(self.dst)
            && h.val_ty(self.count).repr == Repr::F64
            && matches!(
                lir.val_loc[self.count.0 as usize],
                Loc::FpReg(_) | Loc::FpStack(_)
            )
    }

    pub(super) fn returns_carry(&self, h: &HirFunction, bi: usize) -> bool {
        let Branch {
            else_bb, else_args, ..
        } = &h.blocks[bi].term
        else {
            return false;
        };
        let exit = &h.blocks[else_bb.0 as usize];
        else_args.is_empty()
            && matches!(exit.term, Return(v) if v == self.carry)
            && live(h, exit).next().is_none()
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(super) mod tests {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::sync::{Arc, Mutex};

    // Mix 26-bit digits with both cross terms and the carry in a different
    // order from the algebraic proof. Start at offset one to exercise aliasing.
    pub(in crate::arch) const SOURCE: &str = r#"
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

    pub(in crate::arch) fn run(src: &str, step: u64, jit: bool) -> (String, Vec<u64>, bool) {
        super::EMITTED.set(false);
        let (output, pauses) = run_with(src, step, jit, |_| {});
        (output, pauses, super::EMITTED.get())
    }

    pub(in crate::arch) fn run_with(
        src: &str,
        step: u64,
        jit: bool,
        observe: impl FnOnce(&mut Vm),
    ) -> (String, Vec<u64>) {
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
            observe(&mut vm);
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
        (output.lock().unwrap().clone(), pauses)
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
            "x[7]=-268435456; y[8]=-268435456;",
            "x[7]=undefined; y[8]=null;",
            "y=x; j=1; delete x[7];",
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
                if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_WIDE_PRODUCTS").is_none() {
                    assert!(matched, "expected a compiled wide product");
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
                if step == u64::MAX && std::env::var_os("IBEX_JIT_NO_WIDE_PRODUCTS").is_none() {
                    assert!(matched, "expected a compiled wide product");
                }
                assert_eq!((result, actual), (expected, pauses), "{change} at {step}");
            }
        }
    }

    #[test]
    fn wide_product_keeps_work_after_the_loop() {
        let src = SOURCE
            .replace("CHANGE", "n=1;")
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
