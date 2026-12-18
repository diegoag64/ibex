# Richards and EarleyBoyer use more CPU after ARM64 arithmetic changes

**Status:** Open
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-18

The first 24 pairs on M6 minis D, E and F measured 1.105% more process CPU time on Richards and 0.359% more on EarleyBoyer for `0bb4877c` against `15e8ba9c`. Both versions returned the same outputs and spent the same fuel. The new build also changes the shared compact call check to reject offset zero.

Build with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Alternate both executables on identical fixed bytecode using `--jit --print-fuel --no-lockdown --max-heap-mb 512`. Include the new build with `IBEX_JIT_NO_ARM_MOD=1`, `IBEX_JIT_NO_ARM_CLOSURE=1` and `IBEX_JIT_NO_ARM_FP_ORDER=1` together. These switches keep the shared call check. Compare byte counts and exits with `IBEX_JIT_STATS=1` and `IBEX_JIT_TRACE_DEOPT=1` in separate runs. Preserve the spatial and NavierStokes gains when testing a fix. The [data](../bench/results-js-engines-m6-jit.json) under `arm64SpatialArithmetic` contain the controls, hashes and measurements.

Across the initial run and a second run on D and F, Richards used 1.383% more CPU (+1.021% to +1.590%) and EarleyBoyer used 0.387% more (+0.326% to +0.434%). In the same executable, enabling all three changes gave −0.073% and −0.054% respectively. Both intervals included zero. A separate 12-round repeat on D measured +1.575% for Richards and +0.296% for EarleyBoyer against the control. Compare the shared call check and binary layout independently. The total hot code grew by 80 bytes on Richards and 128 bytes on EarleyBoyer. Neither workload changed its exit count.

Splay rose 0.599% and a 12-round repeat on F rose 1.331%. In that repeat, enabling the changes raised Splay CPU by 0.762% (+0.100% to +1.192%). Crypto and DeltaBlue rose 0.168% and 0.269% in the combined run, with intervals that included zero. MiniSearch and GraphQL rose 0.281% and 0.104%. In a separate 96-round comparison MiniSearch changed by +0.115% (−0.070% to +0.259%) and GraphQL by −0.314% (−0.442% to −0.128%). The `quietRepeat` data omit E’s later timings because of concurrent work.

[The ARM64 type predicate change](https://github.com/expo/ibex/commit/1669f1dcd79a2ba4209f852c8407c26421cccd3c) reduced EarleyBoyer CPU by 4.650% against `110180f3` over 42 pairs on D and F. Richards rose 1.270% (+1.070% to +1.504%) and Splay rose 0.307% (+0.077% to +0.710%). Across 156 pairs PostCSS rose 0.150% (+0.018% to +0.288%). Enabling prediction in the same executable changed those three by +0.047%, −0.073% and +0.085%. All three intervals included zero. EarleyBoyer still improved 4.989% in that comparison. Isolate the shared ARM64 tag and overflow store changes from build layout before attributing the regressions. Use `IBEX_JIT_NO_ARM_TYPE_LEAF=1` for the disabled run. The [measurements](../bench/results-js-engines-m6-jit.json) under `arm64TypePredicates` include all three configurations.
