//! Skip a run of nullish array elements in a read-only scan.
//! @ref LLP 0032.003#2.3 — the scalar scan resumes at the first mismatch.
use super::*;

struct Trace {
    reads: Vec<(Gpr, u32)>,
    different: Vec<(u8, u64)>,
    outputs: [Option<u64>; 256],
}

// Follow one forward path from the in-bounds branch up to the increment.
// A literal null next to a read suggests null, otherwise try undefined.
// Every guess becomes a packed-value guard. Only constant writes and
// comparisons with unchanged inputs can be collapsed across iterations.
fn trace(scan: &Scan<'_>) -> Option<Trace> {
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
                let base = BASES[scan.bases.iter().position(|&x| x == obj)?];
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

pub(super) fn emit(a: &mut X64Asm<'_>, scan: &Scan<'_>) {
    let Some(t) = trace(scan) else {
        return;
    };
    if std::env::var_os("IBEX_JIT_NO_NULLISH_SCAN").is_some() {
        return;
    }
    let slow = a.buf.new_label();
    for (r, value) in t.different {
        a.mov_rm64(SCR0, REGS, offset(r));
        a.mov_ri64(SCR1, value);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::E, slow);
    }
    a.cmp32_rr(INDEX, LIMIT);
    a.jcc(Cc::Ae, slow);
    // Range and value-storage checks dominate the scan. Use the scalar
    // loop if any backedge could reach the refill boundary.
    a.mov32_rr(SCR0, LIMIT);
    a.sub32_rr(SCR0, INDEX);
    a.mov_rm32(SCR2, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_rr(SCR2, SCR0);
    a.jcc(Cc::Be, slow);
    a.mov32_rr(SCR3, INDEX);
    let fast = a.buf.new_label();
    let finish = a.buf.new_label();
    a.buf.bind(fast);
    for (base, small) in t.reads {
        a.mov_rm32_sib(SCR0, base, INDEX, 4, 0);
        a.cmp32_ri(SCR0, small as i32);
        a.jcc(Cc::Ne, finish);
    }
    a.add_ri32(INDEX, 1);
    a.cmp32_rr(INDEX, LIMIT);
    a.jcc(Cc::B, fast);
    a.buf.bind(finish);
    // Charge one backedge for each complete iteration and publish its
    // final register values. The scalar header writes length again before
    // any observer, even if INDEX == LIMIT. No partial read has effects.
    a.sub32_rr(SCR3, INDEX);
    a.jcc(Cc::E, slow);
    a.add32_rr(SCR2, SCR3);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR2);
    a.cvtsi2sd_r32(F_SCR0, INDEX);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.mov_mr64(REGS, offset(scan.index), SCR0);
    for (r, value) in t.outputs.into_iter().enumerate() {
        if let Some(bits) = value {
            a.mov_ri64(SCR0, bits);
            a.mov_mr64(REGS, offset(r as u8), SCR0);
        }
    }
    a.buf.bind(slow);
}

#[cfg(test)]
#[test]
fn nullish_runs_resume_before_holes_and_callbacks() {
    super::tests::compare(
        r#"
        function walk(mask, slots, absent,...more) {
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
        const mask=new Array(12).fill(null), slots=new Array(12).fill(undefined);
        for(let i=0;i<4;i++) print(walk(mask,slots,false));
        print(walk(mask,slots,undefined));
        slots[8] = i=>{calls++;return i;};
        print(walk(mask,slots,8));
        print(walk(mask,slots,false));
        mask[8] = false;
        print(walk(mask,slots,8));
        delete slots[4];
        Object.setPrototypeOf(slots, {get 4() {calls++;return i=>i;}});
        print(walk(mask,slots,4));
        print(calls);
    "#,
        false,
    );
}
