//! @ref LLP 0032.003#2.3 — read-only array scans and nullish runs.
use crate::abi::{
    SV_UNDEFINED_BITS, VAL_ETAG_FALSE, VAL_ETAG_NULL, VAL_ETAG_TRUE, VAL_ETAG_UNDEFINED,
};
use ibex_aot::analyze::{RegSet, op_use_def};
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};

/// The last two instructions form the sole native backedge. All other
/// jumps are forward and either remain in the region or leave it.
pub(crate) struct Scan<'a> {
    pub body: &'a [DecodedInst],
    pub index: u8,
    pub length: u8,
    pub array: u8,
    pub bases: Vec<u8>,
    pub live: Vec<bool>,
    #[cfg(target_arch = "x86_64")]
    pub constant_read: Option<(u8, u16)>,
}

pub(crate) fn select(body: &[DecodedInst], nregs: u16) -> Option<Scan<'_>> {
    let n = body.len();
    if !(6..=64).contains(&n) {
        return None;
    }
    let Op::GetLength {
        dst: length,
        obj: array,
    } = body[0].op
    else {
        return None;
    };
    let (Op::JLess { a: index, b, .. } | Op::JLessN { a: index, b, .. }) = body[1].op else {
        return None;
    };
    let Op::AddI8N { dst, src, imm: 1 } = body[n - 2].op else {
        return None;
    };
    if b != length || index == length || dst != index || src != index {
        return None;
    }

    // Reject paths that cannot reach the backedge without a call or
    // mutation. They continue in the interpreter at their first instruction.
    let mut live = vec![false; n];
    live[n - 2..].fill(true);
    for i in (0..n - 2).rev() {
        let op = body[i].op;
        let target_live = op
            .jump_target()
            .filter(|&t| t > body[i].pc)
            .and_then(|t| body.binary_search_by_key(&t, |d| d.pc).ok())
            .is_some_and(|j| live[j]);
        live[i] = match op {
            Op::Jmp { .. } | Op::Jmp32 { .. } => target_live,
            Op::JStrictEq { .. }
            | Op::JStrictNeq { .. }
            | Op::JNullish { .. }
            | Op::JNotNullish { .. } => target_live || live[i + 1],
            Op::JLess { .. } | Op::JLessN { .. } if i == 1 => target_live || live[i + 1],
            Op::GetLength { .. } if i == 0 => live[i + 1],
            Op::GetByVal { key, .. } if key == index => live[i + 1],
            Op::LoadFalse(_)
            | Op::LoadTrue(_)
            | Op::LoadNull(_)
            | Op::LoadUndef(_)
            | Op::LoadZero(_)
            | Op::Mov { .. }
            | Op::GetByIdx { .. } => live[i + 1],
            _ => false,
        };
        if live[i]
            && op
                .jump_target()
                .is_some_and(|pc| pc <= body[i].pc || pc == body[n - 1].pc)
        {
            return None;
        }
    }
    if !live[0] {
        return None;
    }

    // Only inspect input registers reachable from this header. In particular,
    // a register initialized by an interpreted arm is not a loop invariant.
    let mut reachable = vec![false; n];
    reachable[0] = true;
    let mut defs = RegSet::EMPTY;
    for (i, di) in body[..n - 2].iter().enumerate() {
        live[i] &= reachable[i];
        if !live[i] {
            continue;
        }
        let (_, written) = op_use_def(di.op, nregs);
        defs.union_with(written);
        if !matches!(di.op, Op::Jmp { .. } | Op::Jmp32 { .. }) {
            reachable[i + 1] = true;
        }
        if let Some(pc) = di.op.jump_target()
            && let Ok(j) = body.binary_search_by_key(&pc, |d| d.pc)
        {
            reachable[j] = true;
        }
    }
    if defs.contains(index) || defs.contains(array) || index == array {
        return None;
    }
    defs.insert(index);
    #[cfg(target_arch = "x86_64")]
    let mut constant_read = None;
    let mut bases = Vec::new();
    for (di, &keep) in body.iter().zip(&live) {
        #[cfg(target_arch = "x86_64")]
        if keep
            && let Op::GetByIdx { obj, idx, .. } = di.op
            && !defs.contains(obj)
        {
            constant_read = Some((obj, idx));
        }
        if keep && let Op::GetByVal { obj, .. } = di.op {
            if defs.contains(obj) {
                return None;
            }
            if !bases.contains(&obj) {
                bases.push(obj);
            }
        }
    }
    if bases.is_empty() || bases.len() > 2 {
        return None;
    }
    Some(Scan {
        body,
        index,
        length,
        array,
        bases,
        live,
        #[cfg(target_arch = "x86_64")]
        constant_read,
    })
}

pub(crate) struct Trace {
    pub reads: Vec<(usize, u32)>,
    pub different: Vec<(u8, u64)>,
    pub outputs: [Option<u64>; 256],
}

// Follow one forward path from the in-bounds branch up to the increment.
// A literal null next to a read suggests null, otherwise try undefined.
// Every guess becomes a packed-value guard. Only constant writes and
// comparisons with unchanged inputs can be collapsed across iterations.
pub(crate) fn trace(scan: &Scan<'_>) -> Option<Trace> {
    let code = scan.body;
    let at = |pc| code.binary_search_by_key(&pc, |d| d.pc).ok();
    let mut i = at(code[1].op.jump_target()?)?;
    let mut outputs = [None; 256];
    let mut different = Vec::new();
    let mut reads = Vec::new();
    let end = code.len() - 2;
    while i < end {
        if !scan.live[i] {
            return None;
        }
        let op = code[i].op;
        i += 1;
        let (r, val) = match op {
            Op::GetByVal { obj, dst, .. } => {
                let base = scan.bases.iter().position(|&x| x == obj)?;
                let (small, val) = if matches!(code[i].op, Op::LoadNull(_)) {
                    (ibex_value::SmallValue::NULL.0, VAL_ETAG_NULL)
                } else {
                    (SV_UNDEFINED_BITS, VAL_ETAG_UNDEFINED)
                };
                reads.push((base, small));
                (dst, val)
            }
            Op::LoadUndef(r) => (r, VAL_ETAG_UNDEFINED),
            Op::LoadFalse(r) => (r, VAL_ETAG_FALSE),
            Op::LoadTrue(r) => (r, VAL_ETAG_TRUE),
            Op::LoadNull(r) => (r, VAL_ETAG_NULL),
            Op::Mov { dst, src } => (dst, outputs[src as usize]?),
            Op::JNullish { cond, target } | Op::JNotNullish { cond, target } => {
                let nullish = matches!(outputs[cond as usize]?, VAL_ETAG_UNDEFINED | VAL_ETAG_NULL);
                if matches!(op, Op::JNullish { .. }) == nullish {
                    i = at(target)?;
                }
                continue;
            }
            Op::JStrictEq { a, b, target } | Op::JStrictNeq { a, b, target } => {
                let eq = match (outputs[a as usize], outputs[b as usize]) {
                    (Some(x), Some(y)) => x == y,
                    (None, Some(y)) => {
                        different.push((a, y));
                        false
                    }
                    (Some(x), None) => {
                        different.push((b, x));
                        false
                    }
                    _ => return None,
                };
                if matches!(op, Op::JStrictEq { .. }) == eq {
                    i = at(target)?;
                }
                continue;
            }
            Op::Jmp { target } | Op::Jmp32 { target } => {
                i = at(target)?;
                continue;
            }
            _ => return None,
        };
        outputs[r as usize] = Some(val);
    }
    if i != end
        || reads.is_empty()
        || reads.len() > 2
        || different
            .iter()
            .any(|&(r, _)| r == scan.index || r == scan.length || outputs[r as usize].is_some())
    {
        return None;
    }
    Some(Trace {
        reads,
        different,
        outputs,
    })
}

#[cfg(all(test, target_arch = "aarch64", target_os = "macos"))]
#[test]
fn nullish_runs_recheck_guards_after_callbacks() {
    let src = r#"
        function walk(mask, slots, absent, ...more) {
          let out;
          for (let i=0; i<mask.length; i++) {
            if (mask[i]===null) {
              out=slots[i]?.call(null,i);
              if (out===absent) return i;
            }
          }
          return out;
        }
        let calls = 0;
        const mask=new Array(20).fill(null), slots=new Array(20).fill(undefined);
        for(let i=0;i<5;i++) print(walk(mask,slots,false));
        print(walk(mask,slots,undefined));
        slots[6] = i=>{calls++;slots[12] = j=>{calls++;return j;};return i;};
        print(walk(mask,slots,12),calls);
        mask[6] = false;
        print(walk(mask,slots,false),calls);
        delete slots[4];
        Object.setPrototypeOf(slots, {get 4() {calls++;return i=>i;}});
        print(walk(mask,slots,4),calls);
        mask.fill(false);
        print(walk(mask,slots,null),calls);
    "#;
    let enabled = [
        "IBEX_JIT_NO_NULLISH_SCAN",
        "IBEX_JIT_NO_REGIONS",
        "IBEX_JIT_NO_BASELINE",
    ]
    .iter()
    .all(|key| std::env::var_os(key).is_none());
    super::region_tests::compare_refill(src, enabled.then_some(true), 2, 0);
}
