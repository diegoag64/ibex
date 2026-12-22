# Recover access log time after reusing complete JSON fields

**Status:** Open
**Systems:** VM, JIT, Linux x86-64, macOS ARM64
**Author:** Codex
**Date:** 2026-12-19
**Severity:** P0

On Linux x86-64 the server access log took 3.863% longer in the application than on `ccef108d` over 36 pairs (individual 95% interval +3.698% to +4.379%). With two copies of each build the difference fell to +0.234% (+0.084% to +0.743%). On the M6 Minis the repeat showed a 1.060% process CPU increase (+0.202% to +1.770%). The interval for time inside the application included zero on the Macs.

Build both revisions with Rust 1.99.1 and `cargo build --locked --release -p ibex-cli --features jit --bin ibex3`. Use identical bytecode and two fresh copies of each executable. Warm each once per application and run all 13 in shuffled order. Check output and fuel, rotating all four executable positions in randomized blocks of four. Use 40 rounds per Mac and 28 on Ryzen. Within each round compare the sum of the two new times against the sum of both parent times, and compare the copies of each version to one another.

Pinning all four copies to logical CPU 2 for 96 rounds left a +0.268% JIT access log difference on Ryzen. Identical parent copies differed by 0.293% on that workload and 2.879% on the position feed. Check code placement before attributing the difference to either optimization. Preserve the JIT position feed improvement. See [measurements and controls](../bench/js-engines-m6.md#application-and-fixed-workload-checks) and `stringFieldReuse` in the [data](../bench/results-js-engines-m6-jit.json).
