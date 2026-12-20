//! @ref LLP 0004#enumerable-record-comparisons — count differences on matching shapes.
use crate::analyze::FuncAnalysis;
use crate::emit::EmitCtx;
use ibex_bc::record_diff::{Source, recognize};
use std::fmt::Write;

pub(crate) fn emit(out: &mut String, helpers: &mut String, ctx: &EmitCtx<'_>, start: usize) {
    let fa = ctx.fa;
    if let Some(scan) = recognize(&fa.insts, &fa.live_in, fa.meta.num_regs, start) {
        let helper = include_str!("../../ibex-vm/src/dispatch_record_diff.h");
        if !helpers.contains("static int ibex_aot_record_differences(") {
            helpers.push_str(helper);
        }
        let [a, b] = scan.sources;
        let (exit, fused) = (scan.exit, scan.fused);
        let skip = scan
            .skip
            .map_or_else(|| "0u".to_owned(), |i| format!("vm->mod_strings[{i}u]"));
        let ic = |s: Source| {
            s.field
                .map_or_else(|| "NULL".to_owned(), |(_, i)| format!("&ics[{i}u]"))
        };
        let _ = write!(
            out,
            "    if (ibex_aot_record_differences(vm, cage, &ics[{}u], &ics[{}u], {}u, r{}, {}, r{}, {}, {}, {}, {fused}u, &r{}, &budget, NULL)) {{",
            scan.global_ic,
            scan.method_ic,
            scan.method,
            a.base,
            ic(a),
            b.base,
            ic(b),
            skip,
            u8::from(scan.skip.is_some()),
            scan.counter
        );
        for n in 0..ctx.cse.num_slots {
            let _ = write!(out, " _cse_hdr_{n} = 0u;");
        }
        let _ = writeln!(out, " goto L_pc_{exit}; }}");
    }
}

/// @ref LLP 0004#enumerable-record-comparisons — same proof as the AOT emitter.
/// Pack the live registers and cache indices of two field sources. The
/// optional string index is one-based. Zero means no excluded key.
pub fn record_comparison(fa: &FuncAnalysis, start: usize) -> Option<(u64, u64, u32)> {
    let scan = recognize(&fa.insts, &fa.live_in, fa.meta.num_regs, start)?;
    let [a, b] = scan.sources;
    let fields = u64::from_le_bytes([
        scan.global_ic,
        scan.method_ic,
        a.base,
        a.field?.1,
        b.base,
        b.field?.1,
        scan.counter,
        scan.fused,
    ]);
    let extra = u64::from(scan.method) | (scan.skip.map_or(0, |s| u64::from(s) + 1) << 16);
    Some((fields, extra, scan.exit.try_into().ok()?))
}
