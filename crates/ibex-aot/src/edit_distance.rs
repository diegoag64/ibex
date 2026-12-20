//! @ref LLP 0004#byte-edit-distance-rows — resume at the original loop header.
use crate::emit::EmitCtx;
use ibex_bc::edit_distance::{Row, recognize};
use std::fmt::Write;

pub(crate) fn emit(out: &mut String, helpers: &mut String, ctx: &EmitCtx<'_>, top: usize) {
    let fa = ctx.fa;
    let code = fa.insts[top..].iter().map(|i| (i.pc, i.op));
    let Some(Row {
        column,
        limit,
        minimum,
        matrix,
        previous,
        current,
        query,
        letter,
        global_ic,
        method_ic,
    }) = recognize(ctx.view, code, |r| fa.live_in[top].contains(r))
    else {
        return;
    };
    if !crate::emit::loop_fast::distinct_sites(fa) {
        return;
    }
    helpers.push_str(include_str!("../../ibex-vm/src/dispatch_edit_row.h"));
    let _ = writeln!(
        out,
        "    {{ uint32_t n = ibex_aot_edit_row(vm, cage, &ics[{global_ic}], &ics[{method_ic}], r{matrix}, r{query}, r{letter}, r{column}, r{limit}, r{previous}, r{current}, &r{minimum}, budget, 0);"
    );
    let _ = write!(
        out,
        "      if (n) {{ budget -= n; r{column} = f64_to_u64(u64_to_f64(r{column}) + n);"
    );
    for i in 0..ctx.cse.num_slots {
        let _ = write!(out, " _cse_hdr_{i} = 0u;");
    }
    out.push_str(" } }\n");
}
