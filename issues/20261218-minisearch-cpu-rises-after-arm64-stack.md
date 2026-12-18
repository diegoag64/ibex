# CPU rises for MiniSearch and NavierStokes after ARM64 stack changes

**Status:** Open
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-18
**Severity:** P0

On macOS ARM64, MiniSearch used more CPU with `e74de67b` than with `da01883a` in two runs on minis D, E and F. MiniSearch also used more CPU in the follow-up on D and F. Fixed-work NavierStokes used more CPU in both batches that included it. The table gives paired median changes with 95% bootstrap intervals. The last column counts entries to the changed wrapper during a separate diagnostic run on E.

| Workload | First | Repeat | D and F | Same binary on E | Entries |
| --- | ---: | ---: | ---: | ---: | ---: |
| search-etl-minisearch | +0.289% (+0.052% to +0.504%) | +0.388% (+0.162% to +0.622%) | +0.447% (+0.237% to +0.617%) | −0.948% (−3.253% to +2.458%) | 0 |
| fixed-navier-stokes | +0.876% (+0.235% to +1.360%) | — | +1.153% (+0.651% to +1.385%) | −1.128% (−6.285% to +4.227%) | 0 |
| fixed-splay | +0.777% (+0.017% to +1.296%) | — | +0.177% (−0.458% to +1.270%) | −5.424% (−13.249% to +2.851%) | 0 |
| graphql-engine | +0.135% (+0.016% to +0.292%) | +0.149% (−0.094% to +0.302%) | +0.078% (−0.124% to +0.226%) | −0.300% (−1.982% to +1.714%) | 0 |
| spatial-delaunay-rbush | +0.172% (+0.026% to +0.455%) | −0.009% (−0.168% to +0.333%) | +0.145% (−0.125% to +0.282%) | −0.459% (−5.450% to +4.868%) | 0 |

The first run included 108 application pairs and 24 fixed-work pairs. The repeat added 108 application pairs. D and F ran 96 application pairs and 32 fixed-work pairs. On E a diagnostic build alternated between the original and new implementations with counters off for 24 application pairs and 12 fixed-work pairs. Only DeltaBlue entered the changed helper. The intervals for the other same-binary measurements include zero. Inspect code placement and caller profiles on a lightly loaded host. The median MiniSearch instruction count changed by +0.001% across 18 pairs.

Build both commits with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Alternate the builds using identical bytecode with `--jit --print-fuel`, adding `--no-lockdown --max-heap-mb 512` for the fixed inputs. Check the digests and fuel. See [measurements](../bench/js-engines-m6.md#array-push-and-pop-through-fields-on-macos-arm64) and [raw data](../bench/results-js-engines-m6-jit.json) under `arm64ArrayStackMethods`.

The follow-up [compiled Map lookup and distance changes](https://github.com/expo/ibex/commit/c421b2c5) reduced MiniSearch CPU by 1.295% (−1.788% to −1.054%) over 396 pairs against `24725fb7`, which uses the same executable as `e74de67b`. Instructions fell 1.854%. A separate 300 rotations on E measured −1.302% (−2.545% to −0.747%). The gain exceeds the earlier MiniSearch increase. This comparison leaves the cause of the earlier change and the NavierStokes question open. See [measurements](../bench/js-engines-m6.md#map-iterator-calls-and-edit-distance-on-arm64).

[Two cached layouts](https://github.com/expo/ibex/commit/11fb102d) reduced fixed-work Splay CPU by 6.329% (−6.889% to −5.617%) across 84 pairs against `e69dfcc9`. Splay retired 12.851% fewer instructions. NavierStokes changed by −0.702% (−3.577% to +0.481%) over 24 pairs and MiniSearch by +0.133% (−0.375% to +0.702%) over 216 pairs. Both intervals include zero. The earlier NavierStokes regression remains open. See [measurements](../bench/js-engines-m6.md#two-cached-object-layouts-on-macos-arm64).
