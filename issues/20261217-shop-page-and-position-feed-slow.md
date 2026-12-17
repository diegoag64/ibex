# Shop page and position feed slow down after ARM64 global reads are inlined

**Status:** Open
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-17

On M6 minis D and F, inlining `global_chain` in the macOS ARM64 JIT build increased the time inside two short application workloads relative to `9b43470e`. Across both batches of paired runs, `exact3-shop-page` rose 0.59% (95% interval +0.23% to +0.90%) and `server-position-feed` rose 0.22% (+0.071% to +0.32%). Total application execution time stayed flat. Both applications still beat Node and Bun in the separate engine comparison.

Compile the workloads in `bench/apps` with the `bench/run.mjs --apps` wrapper, two warmups and eight timed iterations. Run both builds with `--jit --print-fuel` on identical bytecode and check the output and fuel. Alternate first position within pairs of rounds. Use two batches of 48 pairs per host and compare the reported execution time within each pair. The [data](../bench/results-js-engines-m6-jit.json) under `arm64GlobalChain.phases.matched` and `arm64GlobalChain.extraPairs` include all samples.

Check RayTrace, Splay and the full application set when testing a fix. The measurements do not identify a cause.
