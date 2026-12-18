//! Skip a run of nullish array elements in a read-only scan.
//! @ref LLP 0032.003#2.3 — the scalar scan resumes at the first mismatch.
use super::*;
use crate::arch::array_scan::trace;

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
        a.mov_rm32_sib(SCR0, BASES[base], INDEX, 4, 0);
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
