# Recover NavierStokes performance on macOS ARM64 after array filters and push

**Status:** Open
**Systems:** VM, JIT, macOS ARM64
**Author:** Codex
**Date:** 2026-12-19
**Severity:** P0

On three M6 Minis the isolated V8-v7 NavierStokes score fell 0.839% against `e7629351` across 96 pairs (95% interval −0.895% to −0.719%). The fixed workload used 0.711% more CPU in 336 repeat pairs and 0.852% more across 135 rounds with fresh executables. The latter experiment also found a 0.477% difference between two copies of the parent. Check both the execution paths and code layout before attributing the slowdown to a particular handler.

Build each revision with Rust 1.99.1 and `cargo build --locked --release -p ibex-cli --features jit --bin ibex3`. In a copy of the classic V8-v7 script set `BenchmarkSuite.suites = [NavierStokes]` immediately before invoking `BenchmarkSuite.RunSuites`. Compile once with `ibex3c --script`. Run the same bytecode with `--jit --no-lockdown --max-heap-mb 512`. Warm up each build once per host. Use 32 pairs of fresh processes per host, randomize order and reverse it every second round. Compare the median of paired score ratios. Check fixed-work output and fuel separately with `--print-fuel`.

Preserve the 3.70% improvement in position feed time. Repeat the access log with the same order controls, since its 0.75% increase in the four-engine run was absent from the initial comparison. See the [measurements](../bench/js-engines-m6.md#numeric-filters-and-single-argument-array-push) and the `arrayFiltersAndPush` entry in the [raw results](../bench/results-js-engines-m6-jit.json).
