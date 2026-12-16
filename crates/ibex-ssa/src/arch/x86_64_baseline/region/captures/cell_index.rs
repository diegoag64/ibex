//! @ref LLP 0032.003#2.3 — keep the index and numeric branch live through their uses.
use super::*;

#[cfg(test)]
thread_local! {
    static SIGN_STORE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

// The read must have a single fallthrough predecessor. A side entry
// would see an arbitrary INDEX, even if its guest key were correct.
pub(super) fn prepare(a: &mut X64Asm<'_>, body: &[DecodedInst], i: usize, miss: Label) -> bool {
    let [load, constant, add, get, ..] = &body[i..] else {
        return false;
    };
    let (
        Op::LoadCell { dst: key, cell },
        Op::LoadI8 { dst: literal, imm },
        Op::Add { dst, a: x, b: y },
        Op::GetByVal { key: read, .. },
    ) = (load.op, constant.op, add.op, get.op)
    else {
        return false;
    };
    if key != dst
        || key != read
        || key != x
        || literal != y
        || key == literal
        || body.iter().any(|d| {
            d.op.jump_target()
                .is_some_and(|pc| pc > load.pc && pc <= get.pc)
        })
    {
        return false;
    }
    #[cfg(test)]
    EMITTED.set(EMITTED.get() | 1);
    a.mov_rm64(SCR0, REGS, offset(cell));
    forward::load_small_cell(a, miss);
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
    // A signed 29-bit integer plus a signed byte fits in i32 and
    // converts exactly to f64. LEA may carry above the low 32 bits.
    a.sar32_imm(SCR0, 3);
    a.lea(INDEX, SCR0, i32::from(imm));
    a.cmp32_ri(INDEX, 0);
    a.jcc(Cc::L, miss);
    a.mov32_rr(INDEX, INDEX);
    // Earlier misses replay LoadCell. Any miss from here on must see
    // both guest writes and retry the original indexed read.
    a.cvtsi2sd_r32(F_SCR0, INDEX);
    a.mov_ri64(SCR0, f64::from(imm).to_bits());
    a.mov_mr64(REGS, offset(literal), SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.mov_mr64(REGS, offset(key), SCR0);
    true
}

// @ref LLP 0032.003#2.3 — before the first call the cell is still
// young. Check the exact signed payload before changing its compact word.
pub(super) fn pack_store(a: &mut X64Asm<'_>, miss: Label) {
    if std::env::var_os("IBEX_JIT_NO_PACKED_HANDOFF").is_some() {
        return pairs::pack(a, miss);
    }
    const { assert!(SV_TAG_OBJECT == 0) }
    #[cfg(test)]
    EMITTED.set(EMITTED.get() | 8);
    let tag = a.buf.new_label();
    let done = a.buf.new_label();
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, tag);
    crate::arch::x86_64_vm_stubs::pack_number(a, SCR3, miss);
    a.mov32_rr(SCR0, SCR3);
    a.buf.bind(done);
    a.buf.set_section(Section::Far);
    a.buf.bind(tag);
    check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::E, done);
    pairs::pack(a, miss);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
}

// @ref LLP 0032.003#2.3 — SCR0 holds a zero-extended compact word,
// SCR1 its tag. Paired calls expect an integer, while a field copied
// into a fresh cell often carries an object as well.
pub(super) fn expand(a: &mut X64Asm<'_>, objects: bool) {
    let other = a.buf.new_label();
    let done = a.buf.new_label();
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, other);
    a.sar32_imm(SCR0, 3);
    a.cvtsi2sd_r32(F_SCR0, SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.buf.bind(done);
    a.buf.set_section(Section::Far);
    a.buf.bind(other);
    if objects {
        const { assert!(SV_TAG_OBJECT == 0) }
        #[cfg(test)]
        STORED.set(STORED.get() | 8);
        let slow = a.buf.new_label();
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::Ne, slow);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        a.jmp(done);
        a.buf.bind(slow);
    }
    call_vm_stub(a, JitStubId::UnpackSv, SCR1);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
}

// A published closure's low word already encodes its SmallValue.
// No miss, call or GC is possible between publication and the store.
pub(super) fn store_closure(a: &mut X64Asm<'_>, cell: u8, slot: Option<i32>) {
    const _: () = assert!(SV_TAG_OBJECT == 0);
    #[cfg(test)]
    EMITTED.set(EMITTED.get() | 4);
    if let Some(slot) = slot {
        a.mov_mr64(Gpr::Rsp, slot, SCR0);
    }
    a.mov_rm32(SCR1, REGS, offset(cell));
    a.mov_mr32_sib(R_CAGE, SCR1, 1, UPVAL_OFF_VALUE as i32, SCR0);
}

pub(super) fn false_target(
    body: &[DecodedInst],
    labels: &[Label],
    i: usize,
    dst: u8,
) -> Option<Label> {
    let jump = body.get(i + 1)?;
    let Op::JFalse { cond, target } = jump.op else {
        return None;
    };
    // Backedges have their own pause point and fuel debit.
    if target <= jump.pc || cond != dst || body.iter().any(|d| d.op.jump_target() == Some(jump.pc))
    {
        return None;
    }
    Some(labels[body.binary_search_by_key(&target, |d| d.pc).ok()?])
}

pub(super) enum FreshValue {
    Mirror(i32),
    // SCR0 holds the source register. The cell and mirror are untouched.
    Store { cell: u8, slot: i32 },
}

// @ref LLP 0032.003#2.3 — a store may supply the initial comparison.
// A separate entry at the load always reads the current mirror. Return
// the first instruction still needing code, including such a load.
pub(super) fn compare_fresh(
    a: &mut X64Asm<'_>,
    body: &[DecodedInst],
    labels: &[Label],
    i: usize,
    source: FreshValue,
    miss: Label,
) -> Option<usize> {
    let Op::LoadCell { dst, cell } = body.get(i)?.op else {
        return None;
    };
    let zero = matches!(body.get(i + 1)?.op, Op::LoadZero(_));
    let j = i + 1 + usize::from(zero);
    let cmp = body.get(j)?;
    let Op::Ge {
        dst: out,
        a: x,
        b: y,
    } = cmp.op
    else {
        return None;
    };
    if x != dst
        || out != dst
        || x == y
        || (zero && !matches!(body[i + 1].op, Op::LoadZero(r) if r == y))
        || body.iter().any(|d| {
            d.op.jump_target()
                .is_some_and(|pc| pc > body[i].pc && pc <= cmp.pc)
        })
    {
        return None;
    }
    let target = false_target(body, labels, j, dst)?;
    let slot = match source {
        FreshValue::Mirror(slot) => slot,
        FreshValue::Store { cell: saved, slot } => {
            if !zero
                || saved != cell
                || j + 2 >= body.len()
                || std::env::var_os("IBEX_JIT_NO_PACKED_HANDOFF").is_some()
                || std::env::var_os("IBEX_JIT_NO_STORE_SIGN").is_some()
            {
                return None;
            }
            // @ref LLP 0032.001#2.3 — only exact signed 29-bit values
            // survive the round trip, so the packed sign is sufficient.
            // Miss at the store before changing the cell or its mirror.
            #[cfg(test)]
            {
                SIGN_STORE.set(true);
                EMITTED.set(EMITTED.get() | 8 | 16);
            }
            a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, miss);
            crate::arch::x86_64_vm_stubs::pack_number(a, SCR3, miss);
            a.mov_mr64(Gpr::Rsp, slot, SCR0);
            a.mov_rm32(SCR1, REGS, offset(cell));
            a.mov_mr32_sib(R_CAGE, SCR1, 1, UPVAL_OFF_VALUE as i32, SCR3);
            a.xor32_rr(SCR0, SCR0);
            a.mov_mr64(REGS, offset(y), SCR0);
            a.test32_rr(SCR3, SCR3);
            branch_compare(a, dst, target, Cc::L);
            if body.iter().any(|d| d.op.jump_target() == Some(body[i].pc)) {
                // A backedge reloads the current mirror. Only the initial
                // store can skip the ordinary comparison.
                a.jmp(labels[j + 2]);
                return Some(i);
            }
            return Some(j + 2);
        }
    };
    #[cfg(test)]
    EMITTED.set(EMITTED.get() | if zero { 16 } else { 32 });
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    a.mov_rm64(SCR0, Gpr::Rsp, slot);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, miss);
    a.movq_xmm_gpr(F_SCR0, SCR0);
    if zero {
        // The literal is still observable on either successor.
        a.xor32_rr(SCR0, SCR0);
        a.mov_mr64(REGS, offset(y), SCR0);
    } else {
        a.mov_rm64(SCR0, REGS, offset(y));
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
    }
    a.movq_xmm_gpr(F_SCR1, SCR0);
    finish_compare(a, dst, Some(target));
    Some(j + 2)
}

pub(super) fn compare(
    a: &mut X64Asm<'_>,
    [dst, x, y]: [u8; 3],
    miss: Label,
    target: Option<Label>,
) {
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    for (r, xmm) in [(x, F_SCR0), (y, F_SCR1)] {
        a.mov_rm64(SCR0, REGS, offset(r));
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
        a.movq_xmm_gpr(xmm, SCR0);
    }
    finish_compare(a, dst, target);
}

fn finish_compare(a: &mut X64Asm<'_>, dst: u8, target: Option<Label>) {
    a.ucomisd(F_SCR0, F_SCR1);
    if let Some(target) = target {
        // CF also covers unordered comparisons.
        branch_compare(a, dst, target, Cc::B);
    } else {
        a.setcc(Cc::Ae, SCR0);
        a.mov_ri64(SCR1, VAL_ETAG_FALSE);
        a.or_rr(SCR0, SCR1);
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
}

// Both successors can observe the boolean, including on recovery.
fn branch_compare(a: &mut X64Asm<'_>, dst: u8, target: Label, condition: Cc) {
    #[cfg(test)]
    EMITTED.set(EMITTED.get() | 2);
    let fail = a.buf.new_label();
    a.jcc(condition, fail);
    a.mov_ri64(SCR0, VAL_ETAG_TRUE);
    a.mov_mr64(REGS, offset(dst), SCR0);
    a.buf.set_section(Section::Far);
    a.buf.bind(fail);
    a.mov_ri64(SCR0, VAL_ETAG_FALSE);
    a.mov_mr64(REGS, offset(dst), SCR0);
    a.jmp(target);
    a.buf.set_section(Section::Hot);
}

#[cfg(test)]
#[test]
fn captured_offsets_keep_guest_keys_and_both_comparison_results() {
    EMITTED.set(0);
    super::super::tests::compare_refill(
        r#"
        function bind(items, weight, lane) {
          return function scan(i, extra) {
            var next, value, index;
            index = i;
            if (i === undefined) index = -1;
            if (index >= 0) {
              if (index >= weight) value = items[index];
              else value = items[index + 1];
            } else value = items[index + 2];
            next = function(x, y) {
              return [weight, lane, value, index, next, x, y];
            };
            return next(value, extra);
          };
        }
        const items = ["zero","one","two","three"];
        const scan = bind(items, 2, {});
        for (let n = 0; n < 20; n++) print(scan((n % 5)-1, n)[2]);
        print(scan(undefined, 0)[2]);
        let conversions = 0;
        const other = bind(items, {valueOf() { ++conversions; return 2; }}, {});
        print(other(1,8)[2], other(-1,8)[2], conversions);
        for (const limit of [0, -0, NaN, -Infinity, Infinity, "1"]) {
          print(bind(items, limit, {})(0,8)[2]);
        }
        items[2] = "changed";
        let hits = 0;
        Object.defineProperty(items, "1", { get() { ++hits; items[2]="seen"; return 3; } });
        print(scan(0,8)[2], scan(1,8)[2], hits);
        let saved = scan(-1, 7)[4];
        print(saved(0,1)[4] === saved, saved(2,3)[4] !== scan(-1,7)[4]);
        print(scan(-3,4)[2], scan(-0,2)[2], scan(0.5,2)[2]);
        print(scan(NaN,1)[2],scan(268435455,3)[2],scan(-268435456,4)[2]);
        for (const v of [268435455,-268435456,268435456,-268435457,0,-0,0.5,NaN,Infinity]) {
          var got = scan(v, 3)[3];
          print(got, 1 / got);
        }
        var obj = { valueOf() { return 2; } };
        print(scan(obj, 1)[3] === obj, scan("2", 1)[3]);

        "#,
        None,
        2,
        0,
    );
    if std::env::var_os("IBEX_JIT_NO_BASELINE").is_none()
        && std::env::var_os("IBEX_JIT_NO_REGIONS").is_none()
        && std::env::var_os("IBEX_JIT_NO_POP_CELLS").is_none()
        && std::env::var_os("IBEX_JIT_NO_CELL_INDEX").is_none()
        && std::env::var_os("IBEX_JIT_NO_CAPTURE_REGION").is_none()
        && std::env::var_os("IBEX_JIT_NO_CAPTURE_INDEX").is_none()
    {
        let store = std::env::var_os("IBEX_JIT_NO_CAPTURE_STORE").is_none();
        let packed = std::env::var_os("IBEX_JIT_NO_PACKED_HANDOFF").is_none();
        let compare = std::env::var_os("IBEX_JIT_NO_CELL_COMPARE").is_none();
        assert_eq!(
            EMITTED.get(),
            3 | (u8::from(store) << 2) | (u8::from(packed) << 3) | if compare { 48 } else { 0 }
        );
    }
}

#[cfg(test)]
#[test]
fn stored_sign_keeps_loop_reloads_and_observable_coercions() {
    SIGN_STORE.set(false);
    super::super::tests::compare_refill(
        r#"
        function bind(items, weight, context) {
          return function scan(index, extra) {
            var next, value;
            while (true) {
              if (index >= 0) {
                if (index >= weight) {
                  index = items[index];
                  continue;
                }
                value = items[0];
              } else value = items[1];
              next = function(x, y) {
                return [value, index, next, x, y, context];
              };
              return next(value, extra, extra, extra, extra);
            }
          };
        }
        const items = ["positive","negative",1,-1,3];
        const scan = bind(items, 2, {});
        const saved = scan(2,7)[2];
        for (let i=0; i<24; i++) {
          const r = scan(i%6-1,i);
          print(r[0],r[1],r[2]===saved);
        }
        const plain = bind(items,Infinity,{});
        for (const v of [-268435456,268435455,-268435457,268435456,0,-0,NaN,-Infinity,0.5,-0.5,"2"]) {
          const r = plain(v,0);
          print(r[0],Object.is(r[1],v));
        }
        let hits = 0;
        const obj = {valueOf(){++hits;return -5}};
        items[2] = obj;
        print(scan(2,3)[1]===obj,scan(obj,3)[1]===obj,hits);
        items[2] = -0;
        print(1/scan(2,3)[1]);
        try {scan({valueOf(){++hits;throw 5}},1)} catch(e) {print(e,hits)}
        print(saved(0,0)[1]);
        "#,
        None,
        2,
        0,
    );
    let enabled = [
        "IBEX_JIT_NO_BASELINE",
        "IBEX_JIT_NO_REGIONS",
        "IBEX_JIT_NO_POP_CELLS",
        "IBEX_JIT_NO_CELL_INDEX",
        "IBEX_JIT_NO_CAPTURE_REGION",
        "IBEX_JIT_NO_PACKED_HANDOFF",
        "IBEX_JIT_NO_CELL_COMPARE",
        "IBEX_JIT_NO_STORE_SIGN",
    ]
    .iter()
    .all(|flag| std::env::var_os(flag).is_none());
    assert_eq!(SIGN_STORE.get(), enabled);
}
