//! @ref LLP 0032.003#2.3 — initialize a private closure before nursery publication.
use super::*;

pub(super) fn fill(
    a: &mut X64Asm<'_>,
    cl: u8,
    fills: &[DecodedInst],
    fresh: RegSet,
    unchanged: RegSet,
    (dst, start): (u8, u8),
    miss: Label,
) -> Option<()> {
    let mut values = [0; 24];
    let values = values.get_mut(..fills.len())?;
    for (j, f) in fills.iter().enumerate() {
        let Op::SetClosureUpval { cl: r, idx, val } = f.op else {
            return None;
        };
        if r != cl || idx as usize != j || val == cl {
            return None;
        }
        values[j] = val;
    }

    let wide = std::env::var_os("IBEX_JIT_NO_CAPTURE_COPY").is_none();
    let mut j = 0;
    while j < values.len() {
        let val = values[j];
        if fresh.contains(val) {
            a.mov_rm32(SCR0, REGS, offset(val));
            a.or32_ri(SCR0, SV_TAG_CELL);
        } else if unchanged.contains(val) {
            let first = start.checked_add(val.checked_sub(dst)?)?;
            if wide && values.len() - j >= 4 {
                let mut n = 1;
                while let Some(&next) = values.get(j + n)
                    && val.checked_add(n as u8) == Some(next)
                    && unchanged.contains(next)
                {
                    n += 1;
                }
                if n >= 4 {
                    copy_run(a, first, j, n, miss);
                    j += n;
                    continue;
                }
            }
            unboxed_capture(a, first, miss);
        } else {
            a.mov_rm64(SCR0, REGS, offset(val));
            call_vm_stub(a, JitStubId::PackSv, SCR1);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, miss);
        }
        a.mov_mr32_sib(
            R_CAGE,
            Gpr::R9,
            1,
            CL_OFF_UPVALS as i32 + j as i32 * 4,
            SCR0,
        );
        j += 1;
    }
    Some(())
}

// The verified GetUpvals covers every unchanged source. R9 points at a
// disjoint, unpublished reservation. A short tail repeats the last four
// slots, so neither the load nor the store touches an adjacent capture.
fn copy_run(a: &mut X64Asm<'_>, first: u8, dst: usize, n: usize, miss: Label) {
    #[cfg(test)]
    COPIED.set(true);
    use Xmm::{Xmm0, Xmm1, Xmm2, Xmm3};
    a.mov_rm32(SCR2, R_FP, FP_OFF_CLOSURE as i32);
    for (reg, bits) in [(Xmm2, SV_TAG_MASK), (Xmm3, SV_TAG_BOXED_DOUBLE)] {
        a.mov_ri32(SCR0, bits as i32);
        a.movq_xmm_gpr(reg, SCR0);
        a.splat_dword(reg);
    }
    for k in (0..n).step_by(4) {
        let i = k.min(n - 4);
        let src = CL_OFF_UPVALS + (usize::from(first) + i) * 4;
        let slot = CL_OFF_UPVALS + (dst + i) * 4;
        let lanes = if k == 0 { Xmm0 } else { Xmm1 };
        a.movdqu_rm_sib(lanes, R_CAGE, SCR2, src as i32);
        a.movdqu_mr_sib(R_CAGE, Gpr::R9, 1, slot as i32, lanes);
        a.pand(lanes, Xmm2);
        a.pcmpeqd(lanes, Xmm3);
        if k != 0 {
            a.por(Xmm0, Xmm1);
        }
    }
    // A boxed number needs the ordinary allocating path. The cursor and
    // closure register still have their original values on this exit.
    a.pmovmskb(SCR0, Xmm0);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
}

#[cfg(test)]
thread_local! {
    static COPIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn nested_closure_copies_live_slots_and_replays_a_box_in_each_lane() {
    COPIED.set(false);
    super::super::tests::compare_refill(
        r#"
        function bind(items, a,b,c,d,e,f,g,h,i,j,k) {
          return function scan(index, extra) {
            var next, value;
            value = items[index];
            next = function(x, y) {
              return [a,b,c,d,e,f,g,h,i,j,k,value,next,x,y];
            };
            return next(value, extra);
          };
        }
        const items = [13,1,7,5];
        const row = [{},0,"inner",-7,true,undefined,{},-268435456,268435455,null,17];
        for (let slot = 0; slot < row.length; slot++) {
          const old = row[slot];
          for (const v of [old, [0.5, -0, NaN][slot % 3]]) {
            row[slot] = v;
            const read = bind(items, ...row);
            const r = read(0,slot);
            for (let i = 0; i < row.length; i++) if (!Object.is(row[i],r[i])) throw 1;
            if (r[11] !== 13 || r[12](3,4)[12] !== r[12] ||
                r[13] !== 13 || r[14] !== slot) throw 2;
          }
          row[slot] = old;
        }
        print(row.length);
        "#,
        None,
        2,
        0,
    );
    if ["BASELINE", "REGIONS", "POP_CELLS", "CAPTURE_REGION"]
        .iter()
        .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
    {
        assert_eq!(
            COPIED.get(),
            std::env::var_os("IBEX_JIT_NO_CAPTURE_COPY").is_none()
        );
    }
}
