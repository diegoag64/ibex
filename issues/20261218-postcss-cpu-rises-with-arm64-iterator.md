# PostCSS CPU rises with ARM64 iterator and numeric call changes

**Status:** Open
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-18
**Severity:** P0

PostCSS used more process CPU time with `3501ecc2` than with `2610d51b` in two batches on M6 minis D, E and F. The table shows paired medians with 95% bootstrap intervals.

| Workload | First 192 pairs | Next 162 pairs | Repeat excluding busy mini E |
| --- | ---: | ---: | ---: |
| PostCSS | +0.979% (+0.652% to +1.560%) | +0.623% (+0.283% to +0.838%) | +0.694% (+0.530% to +0.872%) |
| All 13 applications | −0.207% (−0.272% to −0.132%) | −0.148% (−0.277% to −0.050%) | −0.207% (−0.301% to −0.117%) |

PostCSS never used either new shortcut in a diagnostic run on F. Its retired instruction count changed by −0.020%. The source of the increase is unclear. In a separate dispatch profile, `nextToken` accounted for 2,048,512 of about 5.94 million interpreter transfers. Inspect the short numeric and string comparisons and check generated code placement.

Fixed-work EarleyBoyer also used 0.413% more CPU (+0.085% to +1.740%) across the first 24 pairs. Another 78 pairs from the follow-up trials showed a 0.756% increase (+0.235% to +2.920%). Excluding E gave +0.700% (+0.161% to +2.955%). Recheck it with any proposed fix. Keep the specific saved-method tests and measure the MiniSearch, protocol and spatial workloads alongside PostCSS.

The [native call follow-up](../bench/js-engines-m6.md#native-character-reads-and-number-predicates-on-macos-arm64) reduced PostCSS CPU by 1.192% in 216 pairs and 0.654% in another 180 against `4c74b509`. A separate comparison rotated all three builds on each mini. Against the original `2610d51b` binary, `0ff9eff0` changed PostCSS CPU by +0.046% (−0.471% to +1.207%, 126 rounds) and EarleyBoyer by +0.464% (−1.574% to +3.560%, 36 rounds). Both intervals still allow a slowdown.

Build both commits with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Run the same bytecode with `--jit --print-fuel`, adding `--no-lockdown --max-heap-mb 512` for the fixed inputs. Alternate order within pairs of rounds, verify results and fuel, and compare CPU time per process. See the [comparison](../bench/js-engines-m6.md#opening-map-iterators-and-comparing-two-numbers-on-macos-arm64) and [raw data](../bench/results-js-engines-m6-jit.json) under `arm64MapOpeningAndMath`.

[The compiled Map lookup and distance changes](https://github.com/expo/ibex/commit/c421b2c5) showed another PostCSS increase against `24725fb7` of 0.520% (+0.144% to +0.915%) over 396 pairs. The instruction count changed by −0.025%. An additional 300 rotations with a smaller prototype on E gave −0.047% (−0.940% to +0.671%) for the final build and +0.162% (−0.680% to +0.840%) for the prototype. The separate PostCSS traces on E showed no iterator step or typed array guard in the compiled functions. The two logged functions with code sizes had the same total hot and far bytes in both builds. A repeat on an idle host should separate build layout from load. See [measurements](../bench/js-engines-m6.md#map-iterator-calls-and-edit-distance-on-arm64) and [raw data](../bench/results-js-engines-m6-jit.json) under `arm64IteratorMapRows`.
