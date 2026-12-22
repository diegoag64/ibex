# Recover Linux RegExp and PostCSS CPU after JSON pair probing

**Status:** Open
**Systems:** VM, JIT, Linux x86-64
**Author:** Codex
**Date:** 2026-12-19
**Severity:** P0

On Linux x86-64, fixed-work RegExp used 1.579% more process CPU than at `838638dd` in 72 paired runs on a Ryzen 5 3600 (95% interval +1.384% to +1.914%). The initial 12 pairs and the additional 60 agreed. PostCSS used 0.290% more CPU over 228 pairs (+0.064% to +0.630%). The PostCSS repeat alone included zero. Both workloads were selected for follow-up after the initial suite.

The comparison isolates a change of binary. It does not establish that the slower workloads execute the numeric pair cache. Check the execution paths and code layout before attributing these changes to extra lookups. Preserve the position feed gains and retest the large array of 4,096 distinct pairs.

Build both revisions with Rust 1.99.1 and `cargo build --locked --release -p ibex-cli --features jit --bin ibex3`. Run the same bytecode with `--jit --print-fuel`, adding `--no-lockdown --max-heap-mb 512` for fixed RegExp. Use fresh processes and equal-length executable names, warm both binaries, randomize order and reverse it every second round. Require matching output and fuel. See the [measurements](../bench/js-engines-m6.md#repeated-numeric-pairs-in-json) and `compactJsonNumericPairs.linux.rechecks` in the [data](../bench/results-js-engines-m6-jit.json).

## Follow-up on December 19

**RegExp remains open.** On three physical cores, the mean CPU time of two byte-identical copies of `064c69f4` exceeded `838638dd` by 1.439% over 84 rotations (+1.308% to +1.576%). The copies differed by 0.297%. Unconditional inlining of the native call handler made RegExp slower. We discarded that trial.

**PostCSS is inconclusive.** Across 192 rotations the change was −0.177% (−0.354% to −0.025%). The two copies differed by +0.663% (+0.439% to +0.818%). Use the identical-copy control again when evaluating a fix.

An instrumented build entered `write_pair` for the position feed and skipped it for both affected inputs. Comparing the text sections located code from `call_native` and `cached_cost` 352 bytes later in the newer release. Check how code placement affects the hot calls before changing the JSON algorithm. The position feed retained its in-app gain and the isolated 4,096-distinct-pair case improved by 8.95%. See the [controlled runs](../bench/js-engines-m6.md#separating-json-costs-from-linux-code-layout) and `nativeCallDispatch.linux.cores` in the data.

## Copying numeric text only after a match

Across 144 RegExp rotations on Linux, the smaller numeric pair lookup used **0.855% less CPU** than the mean of two copies of `3eeb5733` (95% interval −1.143% to −0.456%). It still used **0.893% more** than `838638dd` (+0.535% to +1.365%). Keep the issue open. The identical copies differed by +0.047% (−0.160% to +0.189%). Each comparison uses the median of 18 group medians from fresh executables on three physical cores.

Over 576 rotations, PostCSS used −0.134% CPU relative to `838638dd` (−0.299% to +0.086%). The position feed took 1.246% less time inside the app, and serializing 4,096 distinct pairs took 9.270% less time in 36 isolated rounds. Preserve both gains when investigating the remaining RegExp difference. See the [measurements](../bench/js-engines-m6.md#copying-cached-json-text-after-a-key-match) and `deferredNumericPairText.linux.controlled` in the data.

Across 288 rotations of the full application suite, CPU changes for Hono, protocol parsing and React server rendering all had intervals that included zero relative to `3eeb5733`. Against `838638dd` the increases were +0.374%, +0.319% and +0.429% respectively. Recheck these three alongside RegExp. The older comparison includes two changes to the pair lookup.

## Compact JSON records after 121e7c51

Recover Linux x86-64 RegExp and access-log time while retaining the [position-feed gain](../bench/js-engines-m6.md#writing-arrays-of-similar-records). Compared with `121e7c51`, fixed RegExp CPU rose 3.40% in the first six pairs, 3.51% (+3.06 to +3.86) in 32 rotations with two earlier versions of the record writer and 3.42% (+2.87 to +3.81) in 24 rotations with a separate row function. The latter variant reduced the RegExp cost to +0.84% but increased access-log execution time by 4.43% and saved less on the position feed.

On the access log, execution time rose 1.26% (+0.95 to +1.51) over 64 normal pairs and 1.33% (+1.22 to +1.49) over 112 additional pairs with 128 timed calls per process. Repeat with the build and flags above, using `--jit --print-fuel` for the applications. Compare complete binaries and confirm which functions run before assigning the cause.

## Short JSON records after 3f34bf27

On 450b the [short JSON reader](../bench/js-engines-m6.md#checking-short-json-records-as-they-are-read) increased fixed Crypto CPU by 3.08% in three initial rounds and 1.21% (+0.62 to +2.27) in 22 further pairs. Position-feed execution rose 0.43% (+0.18 to +0.69) in the 116-pair repeat. Across all 209 paired observations the change was +0.24% (−0.05 to +0.41). Check whether the costs persist with identical copies of each build as controls. Preserve the access-log and RegExp gains.

Use the release build and flags above with the bytecode identified by the hashes under `shortRecordScan.linuxFollowUp` in the [measurements](../bench/results-js-engines-m6-jit-followup.json). Check for 190,155,209 fuel on fixed Crypto and 175,790 on the position feed. The comparison identifies a difference between the two builds. It does not show that either workload uses the short JSON reader.

## Controlling for executable copies on 450b

When rechecking the costs above, rotate at least two separate files for each build. The [Linux control for saved comparisons](../bench/js-engines-m6.md#linux-control) found a 10.29% difference in access-log execution between byte-identical copies at equal name lengths. In 112 rotations, hard links to the same file differed by less than 0.1% in the median. Differences between copies also appeared on GraphQL, MiniSearch and Prettier. These controls cover a later build. They leave the previous comparisons open. See `savedComparisons.processControls` in the [data file](../bench/results-js-engines-m6-jit-followup.json).

## Shared wrapper decoder after bd675987

Preserve the [M6 Richards gain](../bench/js-engines-m6.md#forwarding-through-an-arm64-method) and recover fixed RegExp CPU time on 450b. Against `bd675987` the release JIT used 1.28% more CPU in 72 pairs, 1.42% more across 68 rotations of two copies per build and 1.27% more (+1.18 to +1.39%) in 24 rotations on logical CPUs 1, 3 and 5. The last run used four fresh copies of each build per CPU and 356,668,085 fuel per process. Use the same input and launch order recorded under `armForwarding.linux.pin` in the [measurements](../bench/results-js-engines-m6-jit-followup.json). Check code placement and the cost of trial lookup separately. Only the decoder changed on x86-64.

Recheck position-feed execution as well. The short run took 0.87% longer in 64 rotations of two copies per build. With 128 timed calls the change was +1.12% in 44 pairs and +1.43% (+1.05 to +1.83%) in 24 pinned rotations with four copies per build. Compare `armForwarding.linux.pinServers` with `armForwarding.linux.pin`. The latter showed no clear change on the shop page.

## Dense rows after 9d97417e

Recover fixed RegExp CPU time in the [dense JSON rows build](../bench/js-engines-m6.md#reading-dense-json-rows). On 450b the increase was 1.80% across 36 rotations of two copies per build, 2.17% in 24 rotations on fresh files and 1.49% (+1.20 to +2.68%) in 24 rotations across logical CPUs 1, 3 and 5. Each pinned run used 356,668,085 fuel. In the same setup the longer position feed took 4.86% less execution time. Check code placement on the RegExp path using `denseRows.linux.pin` and `denseRows.componentsLinux` in the [measurements](../bench/results-js-engines-m6-jit-followup.json). Keeping only the array edit increased RegExp CPU by 2.49% in the separate three-build comparison.

## Cursor continuation after 4e00e064

Recheck [PostCSS and MiniSearch on 450b](../bench/js-engines-m6.md#arm64-object-checks-after-method-calls) after sharing the loop analysis. In 40 rotations of two copies per build, process CPU rose 1.00% (+0.48 to +1.67%) on PostCSS and 0.78% (+0.03 to +1.47%) on MiniSearch. Both intervals included zero in 60 single pairs, as did total CPU in both comparisons. Recheck with the next x86 changes before attributing these differences to the compiler.

## Shared list walk on December 20

On 450b the [shared compiler proof](../bench/js-engines-m6.md#short-list-appends-on-macos-arm64) changed the x86-64 JIT binary. In ten balanced pairs against `0bddc8c4`, EarleyBoyer used 0.25% more CPU (+0.06 to +0.46%). Richards used 0.65% less and the suite total was inconclusive. Repeat after the next shared compiler change.

## Conditional updates on December 20

On 450b, React TSX used 1.39% more CPU (+0.15 to +2.15%) than fixed `4e00e064` in the [conditional update comparison](../bench/js-engines-m6.md#conditional-updates-on-macos-arm64). No individual application had a clear increase against `1570d4c7` in the same 54 rounds. Retain the fixed comparison on the next change to the shared method decoder.

## Short product loops on December 20

**Splay remains slower on 450b.** Moving the entry proof into a common module changed the x86-64 binary. In the [short product loop comparison](../bench/js-engines-m6.md#short-product-loops-on-macos-arm64), 27 rounds of fixed work against `04e81dac` gave +0.76% on Splay (+0.70 to +0.90%), +1.31% on Crypto, +0.35% on RayTrace and +0.54% on Richards. Repeating these four workloads for 32 rotations with two copies per build gave +0.69% on Splay (+0.52 to +1.18%) and +0.24% on Crypto (+0.005 to +0.66%). The intervals for the other two included zero.

Across the first 120 application rounds in two runs the total was +0.49% (+0.33 to +0.67%). Exact shop, GraphQL, Prettier, protocol parsing and React TSX flagged. In 84 rotations of two copies per build the total was −0.08% (−0.27 to +0.05%) and none of those five increases repeated. React DOM SSR measured +0.36% (+0.06 to +0.59%). Preserve the fixed bytecode and the copy controls when checking layout sensitivity on later builds.

## Returning an updated field on December 20

In the [450b check](../bench/js-engines-m6.md#returning-an-updated-field-on-macos-arm64) against `f634cf44`, Exact shop and Prettier initially measured +3.18% and +0.21%. In 160 more rounds averaging two copies per binary they measured −0.05% (−1.40 to +1.10%) and −0.09% (−0.18 to +0.01%). React TSX, up 1.18% on the initial comparison against fixed `4e00e064`, measured −0.02% (−0.85 to +1.11%) against the parent in the repeat. PostCSS, Prettier and Richards remain above the fixed baseline on the initial run by 0.73%, 0.80% and 0.64%.

## Recursive comparison on December 20

The [ARM64 comparison change](../bench/js-engines-m6.md#rejecting-a-recursive-comparison-on-macos-arm64) changed the x86-64 binary despite the target guards. On 450b the first 54 application rounds measured +0.38% (−0.05 to +0.59%) against `9bfe6306` and +0.69% (+0.38 to +0.92%) against fixed `4e00e064`. Async SSE, GraphQL, Prettier, protocol parsing and React DOM SSR were above the fixed baseline. Against the parent, GraphQL was +1.16%, Prettier +0.35% and spatial indexing +0.35%.

In 68 further rounds of two copies per binary, GraphQL still measured +0.46% (+0.08 to +0.92%) against the parent. Async SSE, Prettier and spatial indexing did not exclude zero. RegExp, initially +0.89%, measured −0.16% (−0.30 to −0.10%) in 48 separate rounds. Keep the GraphQL regression open. These timings do not identify its cause.
