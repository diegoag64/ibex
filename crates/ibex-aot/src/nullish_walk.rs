//! @ref LLP 0004#indexed-array-loops — batch only a dead-scratch nullish path.
use crate::emit::EmitCtx;
use ibex_bc::nullish_walk::recognize;
use std::fmt::Write;

pub(crate) fn emit(out: &mut String, helpers: &mut String, ctx: &EmitCtx<'_>, top: usize) {
    let fa = ctx.fa;
    let Some(walk) = recognize(&fa.insts, top, |i| (i.pc, i.op)) else {
        return;
    };
    if walk.temps().any(|r| fa.live_in[top].contains(r)) {
        return;
    }
    let bound = walk.bound;
    let index = walk.index;
    let entries = walk.entries;
    let state = walk.state.map_or(entries, |[r, ..]| r);
    let guard = walk
        .check
        .map_or_else(|| "ETAG_TRUE".into(), |[r, ..]| format!("r{r}"));
    let has_state = u8::from(walk.state.is_some());
    helpers.push_str(include_str!("../../ibex-vm/src/dispatch_nullish.h"));
    let _ = writeln!(
        out,
        "    {{ uint32_t n = ibex_nullish_slots(cage, r{bound}, r{state}, r{entries}, {guard}, r{index}, budget, {has_state}, NULL);"
    );
    let _ = writeln!(
        out,
        "      if (n) {{ r{index} = f64_to_u64(u64_to_f64(r{index}) + n); budget -= n; }} }}"
    );
}
