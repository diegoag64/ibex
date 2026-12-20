//! @ref LLP 0004#indexed-array-loops — reserve the last backedge for ordinary dispatch
use crate::analyze::{DecodedOp, FuncAnalysis};
use ibex_bc::interval_search::{Search, recognize};
use std::fmt::Write;

pub fn emit(out: &mut String, helpers: &mut String, fa: &FuncAnalysis, idx: usize) -> Option<()> {
    let test = &fa.insts[idx];
    if !matches!(test.op, DecodedOp::JLess { .. }) {
        return None;
    }
    let body = fa.insts.get(idx.checked_sub(18)?..idx)?;
    let Search {
        array,
        needle,
        lo,
        hi,
        exit,
        temps,
    } = recognize(
        test.pc,
        test.len,
        test.op,
        std::array::from_fn(|i| (body[i].pc, body[i].op)),
    )?;
    let live = fa.live_in[idx].union(fa.live_in_at_pc(exit));
    if temps.into_iter().any(|reg| live.contains(reg)) {
        return None;
    }

    helpers.push_str(include_str!("../../ibex-vm/src/dispatch_interval.h"));
    writeln!(
        out,
        "    if (ibex_interval_search(vm, cage, r{array}, r{needle}, &r{lo}, &r{hi}, &budget, NULL, NULL, 0) == 2) goto L_pc_{exit};"
    ).ok()
}
