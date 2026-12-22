# Recover fixed workload time after streamlining shared property reads

**Status:** Open
**Systems:** VM, JIT, Linux x86-64, macOS ARM64
**Author:** Codex
**Date:** 2026-12-19
**Severity:** P0

With the shared property read change on the Ryzen 5 3600, the fixed Crypto workload used 1.320% more process CPU than on `8d5473d0` (+0.930% to +2.503%). A 16-round repeat with two copies of each build measured +1.982% (+1.432% to +3.118%). Identical parent copies differed by 0.495% and identical new copies by 0.764%. NavierStokes used 0.472% more CPU in the repeat (+0.139% to +0.748%). Preserve the RegExp and application gains while checking the cost of the new dispatch path and code placement.

Build the parent and this revision with Rust 1.99.1 and `cargo build --locked --release -p ibex-cli --features jit --bin ibex3`. Run identical fixed-work bytecode in fresh processes with `--jit --print-fuel --no-lockdown --max-heap-mb 512`. Warm each executable once per workload, shuffle workload order, then rotate the four copies once per position in randomized blocks of four. Verify the input hashes, outputs and fuel against `propertyReads` in the [data](../bench/results-js-engines-m6-jit-followup.json). Divide the sum of the two new CPU times by the sum of the two parent times in each round.

On the M6 Minis, also check MiniSearch elapsed time with the arithmetic getter change. Across 36 rounds per host the median change was +0.466% (+0.126% to +0.833%). Identical parent copies differed by −0.403% (−0.939% to +0.017%). Check repeatability before attributing this to the getter. See the [measurements and controls](../bench/js-engines-m6.md#shared-property-reads-and-arithmetic-getters).

## ARM64 interpreter string writes on December 20

On the M6, check the EarleyBoyer cost after batching captured string writes. Compare the release without JIT support to `b82ecbb8` and `4e00e064` on identical bytecode without `--jit`. Fifteen rounds on E showed +1.65% from the parent. Thirty more on F measured +0.18% (+0.05% to +0.51%) from the parent. The difference from the fixed baseline on F included zero. Check dispatch placement and the cost of probing unrelated loops while keeping the React DOM gain. See [measurements and controls](../bench/js-engines-m6.md#string-writes-in-the-arm64-interpreter).

## Global bindings in ARM64 readers on December 20

On D and F, rerun the [macOS ARM64 JIT comparison](../bench/js-engines-m6.md#global-bindings-in-compiled-arm64-readers) with the overflow flag on and off. Against the parent, process CPU rose 0.19% for EarleyBoyer (+0.01% to +0.26%), 0.24% for RayTrace (+0.06% to +0.36%) and 0.35% for React DOM (+0.26% to +0.52%). RayTrace and EarleyBoyer remain substantially faster than at `4e00e064`. Against that fixed baseline React DOM was +0.15% (+0.01% to +0.28%) and NavierStokes was +0.16% (+0.05% to +0.22%). Repeat with duplicate binaries to distinguish placement and machine drift from reader selection.

## Linux x86-64 Crypto on December 20

On 450b the [December 20 comparison](../bench/js-engines-20261220.md) measured +0.88% CPU (+0.43% to +1.75%) on fixed Crypto for `b82ecbb8` against `4e00e064` in 16 pairs. Repeat with duplicate builds and inspect shared dispatch changes alongside the 3.55% improvement in RegExp. The raw inputs and rotations are in `twelveHourReview.x86FixedWork` in the [data](../bench/results-js-engines-20261220.json).

## Saved ARM64 calls on December 21

In the [field-reader comparison](../bench/js-engines-m6.md#saved-calls-in-compiled-arm64-readers), React DOM and access-log CPU rose 3.26% and 5.26% against `b577cea1`. Rechecking in 180 triples on each of D and F gave −0.06% (−0.56 to +0.36%) and −0.40% (−1.04 to +0.26%) respectively. Splay was +4.60% and React DOM +3.62% against `4e00e064`. On D, 27 more Splay triples gave +3.66% (−1.17 to +9.04%) and 90 React DOM triples gave +2.35% (−7.15 to +7.87%). Repeat on an idle host before attributing these changes to code layout. Even the byte-identical Linux binaries differed by 2.16% for Crypto. See `armReaderCalls` in the [raw data](../bench/results-js-engines-20261220.json).

## NavierStokes on ARM64 on December 21

The [selector update](../bench/js-engines-m6.md#inlining-setters-on-macos-arm64) raised fixed NavierStokes CPU time by 0.53% (+0.46 to +0.64%) from `2be5c371` in 96 rotations per Mini on D and E, using two identical copies of each build. In 120 rotations on D the change from the same binary with `IBEX_JIT_NO_ARM_SETTER=1` was −0.06% (−0.10 to +0.05%). Compare emitted code and placement with the parent before attributing the difference to setter execution. Raw rotations and instructions are under `armSelectorUpdates` in [the results](../bench/results-js-engines-20261220.json).

The [short-circuit field tests](../bench/js-engines-m6.md#short-circuit-field-tests-on-macos-arm64) raised NavierStokes CPU time from `6ff89f02` by 1.46% (+0.86% to +2.16%) on D and F. A repeat of 32 pairs each on E and F gave +0.74% (+0.33% to +1.26%). On D, 96 rounds with two copies of each build gave +1.12% (−1.14% to +2.81%). Another 96 pairs against the same executable with `IBEX_JIT_NO_READER_TEST=1` gave −0.06% (−1.56% to +1.17%). Check generated code and machine code placement on an idle host. The initial GraphQL CPU increase from the parent (+1.72%) and Hono increase from the fixed baseline (+1.90%) did not repeat in 112 rounds on D. See `armShortCircuitReaders` in [the results](../bench/results-js-engines-20261220.json).

## ARM64 interpreter on December 21

[Reusing edit distance layouts](../bench/js-engines-20261221.md#reusing-verified-edit-distance-rows-on-arm64) increased fixed DeltaBlue CPU time from `530ecd6e` by 2.21% without JIT. A repeat on D and F with 16 pairs each gave +1.92% (+0.93% to +2.72%). In another 18 three-way rounds per Mini, the change was +0.47% (−0.39% to +1.56%). Moving the address check into dispatch saved 0.49% on DeltaBlue relative to the chosen version but cost 0.26% on MiniSearch. Compare the dispatch loop's generated instructions and placement across duplicate builds before assigning a cause. The [data](../bench/results-js-engines-20261220.json) include both repeats under `interpreterRowLayout.armRetest` and `interpreterRowLayout.placementTrials`.

## React DOM on ARM64 with JIT on December 21

[Inlining nested construction](../bench/js-engines-20261221.md#application-risk-and-validation) increased React DOM process CPU by 0.82% compared with `9fe40944` in the full application run. In a three-way repeat on M6 D and F the increase was 1.33% [0.73, 1.81]. A four-way repeat gave 0.09% [−2.50, +2.75]. Neither disabling the new path nor comparing retired instructions isolated a cause.

On an idle M6, repeat the four-way test with the two release executables, both with and without `IBEX_JIT_NO_ARM_NESTED=1`. Rotate launch order as in `armNestedInline.reactControl` in the [raw data](../bench/results-js-engines-20261220.json). Report CPU and instructions alongside timed guest execution. Separate any difference between builds with the optimization disabled from the cost of the new code path.

## Application CPU after inlining array methods on December 21

[Inlining array stack methods](../bench/js-engines-20261221.md#checking-costs-outside-deltablue) increased total CPU across 13 apps by 0.43% (95% interval +0.36 to +0.47) against `a9c66258` on M6 D and F with JIT. React DOM rose 0.83%, GraphQL 0.54% and Prettier 0.48%. The earlier build without the two cold annotations had a similar aggregate cost. Disabling both new cases and the extra feedback delay in that build left most of the difference from the parent intact. The ARM64 build without JIT was unchanged.

Repeat the full suite on both hosts with the parent and revised release, then repeat with `IBEX_JIT_NO_ARM_STACK_METHODS=1` on both. Use the same bytecode, expected fuel and randomized rotation blocks as `armStackMethods` in the [raw measurements](../bench/results-js-engines-20261221.json). Compare time spent compiling and interpreting on the three affected apps. Verify any recovery against the parent's app times and retain the DeltaBlue reduction.

## Richards on 450b after sharing method checks on December 21

[Sharing two bytecode checks](../bench/js-engines-20261221.md#full-suites-and-repeats) changed the x86-64 release binary. Fixed Richards used 0.63% more CPU than `85af0311` in six rounds and 0.67% more (+0.28 to +1.44%) in 24 further pairs. RegExp improved by 4.04% in the repeat. Reuse the fixed bytecode, fuel and release settings above and compare both workloads across independent builds before attributing the difference to code placement. See `armChoice.runs.x86RepeatV8` in the [data](../bench/results-js-engines-20261221.json).

## Executable copies on 450b after sharing the indexed update proof on December 21

In the [launch control](../bench/js-engines-20261221.md#launch-controls-and-interpreter-decision) for `c14c1d19`, two files with the same SHA-256 digest measured +2.39% and −0.44% relative to the parent on RegExp. On MiniSearch they measured +1.34% and −0.16%. Each file used the same temporary hard-link path at launch. Writing a fresh file for each launch before starting the timer brought the two RegExp measurements within 0.05 percentage points and removed the apparent MiniSearch regression. The cause remains open.

Repeat the paired runs on 450b with multiple independent copies of each build. Compare variation between copies of one build to variation between revisions. Preserve the bytecode, result, fuel, path and arguments and keep file creation outside the timed interval. The raw `armIndexedReturn.launchControl` entry contains both drivers.
