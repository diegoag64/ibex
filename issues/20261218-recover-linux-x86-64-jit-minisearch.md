# Recover Linux x86-64 JIT MiniSearch time after object conversion changes

**Status:** Open
**Systems:** VM, JIT, Linux x86-64
**Author:** Codex
**Date:** 2026-12-18
**Severity:** P0

On Linux x86-64, MiniSearch used more CPU with the JIT enabled at `ba80f047` than at `31ff3c67`. On a Ryzen 5 3600, the first 24 pairs showed a 0.414% increase (95% interval +0.006% to +0.781%). Another 144 pairs showed a 0.472% increase (+0.334% to +0.708%) and 0.428% more elapsed time (+0.308% to +0.673%). Median process CPU times in the repeat were 48.042 and 48.313 ms.

With the JIT off, the same repeat measured −0.084% CPU (−0.148% to +0.001%). With the JIT on, MiniSearch used 0.186% less CPU across the three M6 minis. On the Mac, the control ran no unary `ObjectAssign` calls for this workload. Check dispatch counts and machine code layout on Linux before attributing the difference to the new guard.

Build both revisions with Rust 1.99.1 and `cargo build --offline --locked --release -j 6 -p ibex-cli -p ibex-compiler-cli --features ibex-cli/jit --bin ibex3c --bin ibex3`. Use the same `search-etl-minisearch` bytecode from `bench/real-apps.mjs` for both. Run fresh processes on CPU 4 with `--jit --print-fuel`, and repeat without `--jit`. Check the output and 1,358,037 fuel units each time. Shuffle modes and randomize which release runs first, then reverse the order every second round. Compare median paired changes and retest React server rendering and all 13 applications alongside a fix.

The [comparison](../bench/js-engines-m6.md#object-conversion-before-property-enumeration-on-arm64) and [raw measurements](../bench/results-js-engines-m6-jit.json) include this repeat under `toObjectBeforeEnumeration.linux.search`.
