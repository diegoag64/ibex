# Recover Linux RegExp and PostCSS CPU after JSON pair probing

**Status:** Open
**Systems:** VM, JIT, Linux x86-64
**Author:** Codex
**Date:** 2026-12-19
**Severity:** P0

On Linux x86-64, fixed-work RegExp used 1.579% more process CPU than at `838638dd` in 72 paired runs on a Ryzen 5 3600 (95% interval +1.384% to +1.914%). The initial 12 pairs and the additional 60 agreed. PostCSS used 0.290% more CPU over 228 pairs (+0.064% to +0.630%). The PostCSS repeat alone included zero. Both workloads were selected for follow-up after the initial suite.

The comparison isolates a change of binary. It does not establish that the slower workloads execute the numeric pair cache. Check the execution paths and code layout before attributing these changes to extra lookups. Preserve the position feed gains and retest the large array of 4,096 distinct pairs.

Build both revisions with Rust 1.99.1 and `cargo build --locked --release -p ibex-cli --features jit --bin ibex3`. Run the same bytecode with `--jit --print-fuel`, adding `--no-lockdown --max-heap-mb 512` for fixed RegExp. Use fresh processes and equal-length executable names, warm both binaries, randomize order and reverse it every second round. Require matching output and fuel. See the [measurements](../bench/js-engines-m6.md#repeated-numeric-pairs-in-json) and `compactJsonNumericPairs.linux.rechecks` in the [data](../bench/results-js-engines-m6-jit.json).
