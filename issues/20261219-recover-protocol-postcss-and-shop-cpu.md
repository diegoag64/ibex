# Recover protocol, PostCSS and shop CPU time on macOS ARM64 after type branches

**Status:** Open
**Systems:** VM, interpreter, ARM64
**Author:** Codex
**Date:** 2026-12-19
**Severity:** P0

On three M6 minis the macOS ARM64 type branch used 0.240% more CPU on `protocols-msgpack-xml-csv` with the JIT enabled than at `70b721d9` (180 pairs, 95% interval +0.066% to +0.459%). The four-way trial also showed a 0.548% increase in 156 pairs. Two alternate table layouts did not recover this cost. The protocol checks and total of 2,064,669 fuel units matched on every run.

The interpreter-only build showed increases on `css-linter-postcss` (+0.299%, +0.083% to +0.536%) and `exact3-shop-page` (+0.739%, +0.035% to +1.190%) in 192 pairs. The shop’s in-app time also rose 0.656%. Check these two results independently. The row estimates come from a suite with many comparisons and were not adjusted for selection.

Build both revisions with Rust 1.99.1 and `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. For the interpreter build replace `--features jit` with `--no-default-features`. Prepare identical bytecode with `bench/real-apps.mjs` and `bench/run.mjs --apps`. Check output and fuel, use fresh processes after warmup and reverse the randomized order every second round. Run `--print-fuel` on both builds and `--jit` only on the JIT build. Preserve the React TSX gains and retest all 13 applications. See [measurements](../bench/js-engines-m6.md#arm64-object-branches-and-loop-fuel) and `arm64CallerAdmission` in the [data](../bench/results-js-engines-m6-jit.json).
