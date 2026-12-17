# Splay uses more CPU after inlining global reads on ARM64

**Status:** Closed
**Resolution:** After 2596474d the three-build Splay comparison measured 6.28% less CPU than 9b43470e over 36 rounds per M6 mini. See arm64CompactScan.splayComparison.
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-17

On M6 minis D and F, inlining `global_chain` in the ARM64 macOS JIT build increased Splay process CPU time by 0.34% relative to `9b43470e`. A separate 48 pairs per host measured +0.39% (95% interval +0.31% to +0.54%). Both machines showed the increase. The cause remains open.

Use the fixed V8-v7 Splay input and run `ibex3 --jit --no-lockdown --max-heap-mb 512 --print-fuel fixed-splay.ibc` with both builds in alternating order. Check empty stdout and 8197471 fuel. Compare CPU time within each pair. The [measurements](../../bench/results-js-engines-m6-jit.json) under `arm64GlobalChain.splayRepeat` record the samples, order and load. Build hashes are under `arm64GlobalChain.buildHashes`.

A separate trial on D combined the change with numeric equality after a zero load. It recovered Splay but raised application CPU time and slowed DeltaBlue. Check those workloads and RayTrace when evaluating a fix.
