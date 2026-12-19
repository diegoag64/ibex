# Recover RayTrace CPU time after macOS ARM64 field and link changes

**Status:** Open
**Systems:** ibex-ssa, ibex-vm, ARM64, benchmarks
**Author:** Codex
**Date:** 2026-12-18
**Severity:** P0

Compare `58f18315` with `d085cfaa` on macOS ARM64. The first 48 fixed-work RayTrace pairs showed +1.726% CPU time (−0.114% to +3.754%). A follow-up with 60 pairs rotated both releases and the individual trials through all four positions. The release change was +0.668% (−0.317% to +1.695%). The combined 108 pairs showed +1.010% (+0.276% to +1.771%). These are median paired changes and central 95% bootstrap intervals on three shared M6 minis.

The numeric trial alone changed CPU time by −0.505% (−1.612% to +0.702%) and the constructor trial by +1.117% (−0.379% to +2.484%). The combined build changed retired instructions by −0.002% in the extra rounds. These results leave the cause uncertain. Check generated code and the direct constructor helper independently. Keep the gains on Richards and EarleyBoyer.

A further 48 rounds rotated the same releases and both with `IBEX_JIT_NO_SLOT_REF=1`. The ordinary result was +0.438% (−0.045% to +1.006%). With the switch it was +0.544% (+0.031% to +0.762%). The within-round change in ratio was −0.217% (−0.553% to +0.525%). The switch also affects the control. Across all 156 release pairs, CPU time changed by +0.768% (+0.292% to +1.127%) and elapsed time by +0.557% (−0.020% to +1.076%).

Build each revision with Rust 1.99.1 and `cargo build --offline --release --locked -p ibex-cli -p ibex-compiler-cli --bin ibex3 --bin ibex3c --features jit -j 4`. Use the control compiler, identical fixed-work bytecode and `ibex3 --jit --print-fuel --no-lockdown --max-heap-mb 512 fixed-ray.ibc`. Require 113,424,041 fuel and the same output. See [measurements and controls](../bench/js-engines-m6.md#numeric-field-stores-and-constructor-links-on-arm64) and the `arm64NumericStoresAndPairLinks` entry in [the results](../bench/results-js-engines-m6-jit.json).

## December 19 follow-up on call frames and linked cursors

Relative to `decdb735`, the [call frame changes](../bench/js-engines-m6.md#preparing-call-frames-and-advancing-linked-cursors-on-macos-arm64) increased fixed-work RayTrace CPU by 0.139% (0.054 to 0.215) and elapsed time by 0.131% (0.050 to 0.201). Each Mini ran eight pairs in the full suite and 14 extra pairs. The CPU change was +0.123% (0.061 to 0.202) on D and F alone. The gains to preserve are 0.351% on Richards and 0.331% on EarleyBoyer. Use the same bytecode and fuel check as above. See `callFrameSetup` in the [follow-up data](../bench/results-js-engines-m6-jit-followup.json).

In 32 additional rounds, D and F ran both releases with direct entry enabled and with `IBEX_JIT_NO_ARM_ENTRY=1`. The RayTrace CPU change was −0.020% (−0.199 to +0.166) with normal settings and +0.105% (+0.026 to +0.313) using the helper. The change in their ratio was −0.290% (−0.493 to +0.109). Across all 98 normal pairs, CPU changed by +0.095% (−0.002 to +0.170).

## December 19 follow-up on ARM64 method calls and comparisons

Compared with `bb199125`, the [ARM64 method and comparison changes](../bench/js-engines-m6.md#shorter-method-calls-and-linked-list-comparisons-on-arm64) increased fixed RayTrace CPU time by 0.445% (0.161 to 0.655) across 24 pairs. A further 96 pairs gave +0.161% (+0.079 to +0.321). The estimates by host were +0.081% on D, +0.755% on E and +0.204% on F. Only F excluded zero on its own. The separate instruction probes showed 0.281% fewer instructions.

Preserve the 2.215% Richards gain and recover RayTrace. In a separate 48-round rotation of four configurations the default change was +0.367% (+0.140 to +0.502). With `IBEX_JIT_NO_ARM_METHOD_PIC=1` on both releases it was −0.045% (−0.205 to +0.166). Disabling the lookup on the new release alone cost 2.641% (+2.479 to +2.797). Keep the direct lookup and examine the code layout at the join. The baseline, input hashes, counter samples and CPU times are in `armMethodEntryAndPredicates` in the [M6 data](../bench/results-js-engines-m6-jit-followup.json).
