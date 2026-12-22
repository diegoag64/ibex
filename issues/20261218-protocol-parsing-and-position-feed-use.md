# Protocol parsing and position feed use more CPU after ARM64 literal changes

**Status:** Open
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-18

On M6 minis D and F, `bbc74b2c` used 1.143% more CPU on `protocols-msgpack-xml-csv` than `0ec54732` (95% interval +1.016% to +1.278%). Across the same 168 pairs, CPU time rose 0.610% for `server-position-feed` and 0.147% for `server-access-log`. Their in-app times rose 0.956% and 0.787% respectively. All three applications produced the expected checks and fuel totals.

Build both revisions with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Stage the protocol input with `bench/real-apps.mjs` and the other two applications with `bench/run.mjs --apps` using two warmups and eight timed iterations. Run identical bytecode with `--jit --print-fuel`. Rotate both binaries and the new binary with `IBEX_JIT_NO_ARM_LITERALS=1`. Compare CPU time per process, in-app timings, output and fuel. See `arm64RepeatedLiterals` in the [data](../bench/results-js-engines-m6-jit.json).

The fixed inputs also show CPU increases on DeltaBlue (+0.633%), NavierStokes (+0.528%) and RayTrace (+0.483%). Compiled function counts, total hot bytes, loop region counts and traced exit counts were unchanged for these three inputs and the three applications in separate diagnostic runs. These counts do not identify the cause of the timing changes.

Check Splay and the full application set when testing a fix. The [fuel loss](closed/20261217-arm64-jit-drops-two-fuel-ticks.md) required a separate experiment that forced compilation on the original build.

In a separate 192-round repeat across the two minis, protocol CPU rose 0.862% and position feed CPU rose 0.283%. On the in-app timer the position feed was 0.957% slower and the access log was 0.549% slower. In the 32-round repeat of the fixed inputs DeltaBlue CPU rose 0.709% and NavierStokes rose 0.844%.

We ran the same executable under five settings for another 100 rounds per application per mini. Enabling the compact record path raised position feed execution time by 1.03% (+0.93% to +1.12%). Enabling the string probe raised access log time by 0.36% (+0.19% to +0.51%) and shop page time by 0.43% (+0.12% to +0.78%). Each comparison kept the other two paths enabled. On the protocol workload the CPU interval included zero for every switch. These comparisons measure the cost of checking eligibility as well as running a fast path.

Start with the order of the guards on the object template path. The position feed constructs nested pairs without an immediate return, so it can pay the cost of a failed check repeatedly. Compare with `IBEX_JIT_NO_TEMPLATE_TWO=1` for objects and `IBEX_JIT_NO_REPEAT_CONCAT=1` for strings. See `applicationSwitches` for samples.

At `eb11f88e`, dispatch checks the first store before reading the object template and JIT flags. The same change added a recursive construction path used by Splay. Against `ef2ba68c`, 168 paired runs measured CPU changes of −0.748% for protocols, −0.711% for the position feed and −0.345% for the access log. An independent 192-round repeat measured −0.831%, −1.054% and −0.719% respectively. The position feed took 0.842% less time and the access log took 0.247% less time on their in-app timers in that repeat.

Against the original `0ec54732` control, protocols still used 0.385% more CPU (+0.281% to +0.474%). The position feed changed by −0.155% (−0.320% to +0.029%) and the access log by −0.226% (−0.437% to −0.010%). The in-app timer for the access log still rose 0.451% (+0.261% to +0.526%) and the position feed changed by +0.064% (−0.049% to +0.202%). Keep the issue open for protocols and access log execution. See `arm64RecordTrees.targetedRepeat` in the [data](../bench/results-js-engines-m6-jit.json).

[Array methods and late global reads](https://github.com/expo/ibex/commit/2edb2e4c0f49c02022dd78bfb02b07c5a5b8587d) changed CPU time against `b3245349` by +0.381% (+0.078% to +0.544%) on protocol parsing, −0.512% (−0.715% to −0.363%) on the position feed and −0.639% (−1.000% to −0.057%) on the access log across 78 paired rounds. Compared with the same executable with all three paths disabled, the changes were +0.161% (−0.006% to +0.378%), −0.147% (−0.596% to +0.161%) and +0.000% (−0.238% to +0.445%), respectively. On spatial queries the corresponding comparisons were −0.249% (−0.386% to −0.038%) and +0.310% (+0.010% to +0.679%). See `arm64ArrayMethods` in [the measurements](../bench/results-js-engines-m6-jit.json).

[Forward array reads and DataView calls](https://github.com/expo/ibex/commit/80a3a3a68551524608b99b79f7cab4a0783fb00b) changed CPU time against `40cc5b04` by −1.840% (−2.020% to −1.726%) for protocol parsing and −0.420% (−0.641% to −0.220%) for the position feed in 78 paired rounds. Against `aa2fd1f3` the changes were −1.949% (−2.344% to −0.987%) and −0.531% (−1.307% to −0.203%) in 24 additional rounds. Protocol parsing still takes 28 ms in the first series compared with 12 ms for Bun and 15 ms for Node. See `arm64ForwardIndex` in [the measurements](../bench/results-js-engines-m6-jit.json).

[Calls feeding constructors](https://github.com/expo/ibex/commit/8b1903c1713fea13925cd45a27c2bed0ede3ad26) changed CPU time against `d6c810bf` by +0.015% (−0.207% to +0.148%) for protocol parsing and −0.974% (−1.160% to −0.712%) for the position feed in 78 paired rounds. Against the disabled configuration the changes were −0.023% (−0.109% to +0.156%) and +0.222% (−0.096% to +0.586%). Protocol parsing took 27.5 ms compared with 12.25 ms for Bun and 15 ms for Node. See `arm64DerivedRecords` in [the measurements](../bench/results-js-engines-m6-jit.json).

[Map keys and recursive allocation](https://github.com/expo/ibex/commit/79906d590c6b47927ff3b1f6502b446de96efdb2) changed CPU time against `7e6bcf65` by −0.169% (−0.319% to −0.026%) for protocol parsing and −0.346% (−0.596% to −0.132%) for the position feed in 78 paired rounds. Across all 13 applications the change was −1.157% (−1.256% to −1.112%). See `arm64MapKeys` in [the measurements](../bench/results-js-engines-m6-jit.json).

[String appends and map entry](https://github.com/expo/ibex/commit/9e9a5c5dc78091f2b779264f96fa8b2bdb17bacf) changed CPU time against `732a804a` by −0.413% (−0.604% to −0.249%) for protocol parsing and −0.643% (−0.953% to −0.374%) for the position feed in 78 paired rounds. See `arm64AppendMethod` in [the measurements](../bench/results-js-engines-m6-jit.json).

[Null and undefined array entries](https://github.com/expo/ibex/commit/71638e60ccaa6caad91209af4187faeab0203277) changed CPU time against `c22aedd4` by −0.117% (−0.267% to −0.069%) for protocol parsing and −0.493% (−0.794% to −0.246%) for the position feed in 78 paired rounds. See `arm64NullishScans` in [the measurements](../bench/results-js-engines-m6-jit.json).

[Compiled field calls](https://github.com/expo/ibex/commit/30179a2500dd4378cec859bb186d8d21530d216b) changed CPU time against `b0c93c72` by −0.082% (−0.332% to +0.145%) for protocol parsing and −0.619% (−1.069% to −0.256%) for the position feed in 78 paired rounds. See `arm64CompiledFields` in [the measurements](../bench/results-js-engines-m6-jit.json).

[The iterator and prefix change](https://github.com/expo/ibex/commit/9cd4dd8a4890984d2c48486bd0455c975624599d) changed CPU time against `6e4059f1` by +0.106% (−0.031% to +0.288%) for protocol parsing and +0.126% (−0.051% to +0.291%) for the position feed in 78 paired rounds. See `arm64MapPrefixes` in [the measurements](../bench/results-js-engines-m6-jit.json).

[The linked traversal and call changes](https://github.com/expo/ibex/commit/7e23f806a5592db717feb5c1f2c6c6cb02bbdfec) changed CPU time against `984e3f66` by −0.519% (−0.676% to −0.314%) for protocol parsing and −1.017% (−1.419% to −0.358%) for the position feed in 117 paired rounds. See `arm64PredicateWalks` in [the measurements](../bench/results-js-engines-m6-jit.json).

[ASCII count and copy](https://github.com/expo/ibex/commit/2a8ddcc321fef4420060a5228751cba98ea19209) changed CPU time against `9116bd1b` by −0.355% (−0.599% to −0.088%) on protocols, −0.066% (−0.463% to +0.195%) on position feed and −0.076% (−0.501% to +0.441%) on access log across 504 pairs per application. On protocols, 576 more pairs against the previous build gave −0.207% (−0.349% to −0.026%). Enabling the shortcut in the same binary gave −0.868% (−0.990% to −0.752%) in a separate 576 pairs. The [measurements](../bench/js-engines-m6.md#counting-and-copying-ascii-on-macos-arm64) include all three full-suite batches and instruction counts. The original comparison with `0ec54732` remains open.
