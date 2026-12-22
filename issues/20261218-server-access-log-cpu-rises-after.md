# Server access log CPU rises after native character and Number changes

**Status:** Open
**Systems:** VM, ARM64
**Author:** Codex
**Date:** 2026-12-18
**Severity:** P0

On three M6 minis, `server-access-log` used more CPU with `0ff9eff0` than with `4c74b509`. Every host had a positive median in both batches. Parentheses give paired bootstrap 95% intervals.

| Change | 216 pairs | Repeat, 180 pairs |
| --- | ---: | ---: |
| Process CPU | +0.595% (+0.078% to +0.980%) | +0.583% (+0.234% to +0.769%) |
| In-app time | +0.688% (+0.350% to +0.960%) | +0.686% (+0.524% to +1.020%) |
| Process wall time | +0.932% (−0.186% to +1.757%) | +0.177% (−0.364% to +1.147%) |

The median instruction count rose 0.053%. In one profile of the earlier build, 20,480 calls to `JSON.parse` and 2,058 to `JSON.stringify` reached the second C switch for native calls. The Rust runtime handles both.

Skipping that switch for JSON reduced instructions by 1.394% on F. CPU changes remained inconclusive on F and 450b. Reserving array capacity for long Latin-1 splits raised CPU by 1.251% on D and 2.646% on 450b. Combining the changes raised CPU by 0.986% on E. Neither change landed. Profile the remaining string and array operations before changing the dispatch order again.

Build both commits with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Use the same bytecode for [server-access-log](../bench/apps/server-access-log.js) from the harness in [bench/run.mjs](../bench/run.mjs), with two warmups and eight timed iterations. Run `ibex3 --jit --print-fuel`, alternate order in pairs of rounds and check the digest and fuel. See [measurements](../bench/js-engines-m6.md#native-character-reads-and-number-predicates-on-macos-arm64) and [raw data](../bench/results-js-engines-m6-jit.json) under `arm64NativeCharacterAndNumberCalls`.
