# Recover RegExp and Splay CPU time after saved ARM64 calls

**Status:** Open
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-18
**Severity:** P0

On macOS ARM64, `1f9b890e` reduced CPU time on fixed-work DeltaBlue by 2.841% relative to `271f86d2`. RegExp and Splay used more CPU in two separate comparisons. The table gives median paired changes and 95% bootstrap intervals.

| Workload | First comparison | Repeat on D, E and F | Repeat on D and E |
| --- | ---: | ---: | ---: |
| RegExp | +0.724% (+0.060% to +1.580%) | +0.324% (+0.107% to +0.542%) | +0.324% (+0.169% to +0.465%) |
| Splay | +3.284% (+0.202% to +5.793%) | +0.396% (+0.053% to +0.727%) | +0.410% (+0.187% to +0.727%) |

The first comparison had 45 RegExp pairs and 18 Splay pairs. The repeat added 42 rounds per mini. One-minute load on F peaked at 85.5 during the repeat. Both increases persist when we exclude F. Switching the two shortcuts on and off in the same executable gave intervals spanning zero on both tests. Check generated code and code layout before attributing the difference to the new checks.

Build both revisions with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Use the same fixed bytecode for each with `--jit --print-fuel --no-lockdown --max-heap-mb 512`. Rotate the order of the two releases and a third run of the new binary with `IBEX_JIT_NO_ARG_SELECT=1 IBEX_JIT_NO_SAVED_PUSH=1`. Verify output and fuel, then compare paired process CPU times. Retest DeltaBlue and the 13 apps alongside any fix.

See the [comparison](../bench/js-engines-m6.md#choosing-arguments-and-forwarding-array-appends-on-macos-arm64) and [raw data](../bench/results-js-engines-m6-jit.json) under `arm64ArgumentSelectionAndPush.changes.fixed.cpu` and `arm64ArgumentSelectionAndPush.validation`.

[Writing sibling leaves together](../bench/js-engines-m6.md#writing-sibling-leaves-together-on-macos-arm64) at `7b114be1` reduced Splay CPU by 1.223% (0.995% to 1.449%) over 492 pairs against `8848d64e`. A separate comparison in one executable gave 0.853% less CPU (0.462% to 1.224%). RegExp changed by −0.372% (−2.372% to +1.163%) across 24 pairs. These comparisons use a later control and leave the original saved-call regression open.
