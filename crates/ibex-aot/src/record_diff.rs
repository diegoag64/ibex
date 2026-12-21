//! @ref LLP 0004#enumerable-record-comparisons — count differences on matching shapes.
use crate::analyze::{DecodedOp::GetGlobalById, FuncAnalysis};
use crate::emit::EmitCtx;
use ibex_bc::record_diff::{Comparison, Source};
use std::fmt::Write;

fn recognize(fa: &FuncAnalysis, start: usize) -> Option<Comparison> {
    ibex_bc::record_diff::recognize(&fa.insts, fa.meta.num_regs, &fa.live_in, start)
}

pub(crate) fn emit(out: &mut String, helpers: &mut String, ctx: &EmitCtx<'_>, start: usize) {
    if !matches!(ctx.fa.insts[start].op, GetGlobalById { .. }) {
        return;
    }
    if let Some(Comparison {
        calls,
        counter,
        skip: excluded,
        fused,
        exit,
        ..
    }) = recognize(ctx.fa, start)
    {
        let helper = include_str!("../../ibex-vm/src/dispatch_record_diff.h");
        if !helpers.contains("static int ibex_aot_record_differences(") {
            helpers.push_str(helper);
        }
        let [a, b] = calls;
        let skip = excluded.map_or_else(|| "0u".to_owned(), |i| format!("vm->mod_strings[{i}u]"));
        let ic = |s: Source| {
            s.field
                .map_or_else(|| "NULL".to_owned(), |(_, i)| format!("&ics[{i}u]"))
        };
        let _ = write!(
            out,
            "    if (ibex_aot_record_differences(vm, cage, &ics[{}u], &ics[{}u], {}u, r{}, {}, r{}, {}, {}, {}, {fused}u, &r{}, &budget, NULL)) {{",
            a.global_ic,
            a.method_ic,
            a.method,
            a.source.base,
            ic(a.source),
            b.source.base,
            ic(b.source),
            skip,
            u8::from(excluded.is_some()),
            counter
        );
        for n in 0..ctx.cse.num_slots {
            let _ = write!(out, " _cse_hdr_{n} = 0u;");
        }
        let _ = writeln!(out, " goto L_pc_{exit}; }}");
    }
}

/// @ref LLP 0004#enumerable-record-comparisons — same proof as the AOT emitter.
/// Return the live register and PIC indices for two field sources. The
/// optional string index is one-based. Zero means no excluded key.
pub fn record_comparison(fa: &FuncAnalysis, start: usize) -> Option<(u64, u64, u32)> {
    let Comparison {
        calls: [a, b],
        counter,
        skip,
        fused,
        exit,
        ..
    } = recognize(fa, start)?;
    let fields = u64::from_le_bytes([
        a.global_ic,
        a.method_ic,
        a.source.base,
        a.source.field?.1,
        b.source.base,
        b.source.field?.1,
        counter,
        fused,
    ]);
    let extra = u64::from(a.method) | (skip.map_or(0, |s| u64::from(s) + 1) << 16);
    Some((fields, extra, exit.try_into().ok()?))
}
