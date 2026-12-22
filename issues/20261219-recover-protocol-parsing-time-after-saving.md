# Recover protocol parsing time after saving prototype methods

**Status:** Open
**Systems:** VM, JIT, macOS ARM64
**Author:** Codex
**Date:** 2026-12-19
**Severity:** P0

On the three M6 Minis the full comparison with `5d4e78b2` put elapsed time for `protocols-msgpack-xml-csv` at +0.412% (+0.024 to +0.876). In 288 more rounds with two copies of each build the difference was +0.186% (+0.118 to +0.275) for elapsed time and +0.208% (+0.144 to +0.286) for process CPU. Identical parent copies differed by +0.105% (+0.011 to +0.173) on CPU and the new copies by −0.020% (−0.090 to +0.086).

In a separate 72-round comparison, CPU time changed by +0.239% (+0.015 to +0.398) at default settings and +0.189% (+0.005 to +0.506) with `IBEX_JIT_NO_ARM_METHOD_PIC=1` on both sides. Function 164 grew by 420 bytes of generated code. Both compilations of function 440 grew by 212 bytes each. The difference persisted with the probes disabled. Check code placement and executable layout while retaining the improvements on Richards and RayTrace.

Recheck GraphQL alongside protocols. The 72-round comparison showed +0.331% CPU (+0.031 to +0.596) and +0.319% (+0.151 to +0.522) with probes disabled. The initial 120 pairs showed no clear change (−0.166%, −0.686 to +0.313).

Build the parent and this revision with Rust 1.99.1 and `cargo build --locked --release -p ibex-cli --features jit --bin ibex3`. Use the same protocol bytecode from `bench/real-apps.mjs` in fresh processes with `--jit --print-fuel`. Check the output and 2,064,669 fuel against `savedMethods` in the [data](../bench/results-js-engines-m6-jit-followup.json). Warm each copy once. Run 96 rounds per host, randomizing the order every four rounds and rotating the four executable paths by one position each round. Divide the new copies’ summed time by the parent copies’ summed time within each round. See the [measurements](../bench/js-engines-m6.md#saving-prototype-methods-before-argument-evaluation).
