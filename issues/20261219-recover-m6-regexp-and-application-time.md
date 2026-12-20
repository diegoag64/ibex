# Recover M6 RegExp and application time after shortening field reads

**Status:** Open
**Systems:** VM, JIT, macOS ARM64
**Author:** Codex
**Date:** 2026-12-19
**Severity:** P0

Against `fa4ab075`, the build with shorter field reads used 0.281% more CPU (0.172 to 0.404) on RegExp across 60 pairs. Total CPU across all eight fixed workloads fell 0.97%. Keep the improvements on the other workloads while recovering the RegExp and application costs below.

| Workload | CPU, 120 pairs | CPU, 96 rounds of two copies each | In app, two copies each |
|---|---:|---:|---:|
| total | +0.070% (+0.011 to +0.114) | +0.009% (−0.034 to +0.068) | −0.289% (−0.301 to +0.005) |
| prettier-format-js | +0.241% (+0.150 to +0.371) | +0.057% (+0.003 to +0.149) | +0.000% (+0.000 to +0.000) |
| react-dom-ssr | +0.296% (+0.106 to +0.530) | +0.278% (+0.125 to +0.401) | +0.000% (+0.000 to +0.000) |
| search-etl-minisearch | +0.473% (+0.329 to +0.602) | +0.290% (+0.206 to +0.454) | +0.000% (+0.000 to +0.000) |
| server-position-feed | +0.837% (+0.384 to +1.152) | +0.967% (+0.686 to +1.042) | +1.048% (+0.872 to +1.209) |

RegExp, React server rendering and the position feed each had identical compilation trace lines before and after the change. Comparing the same executable with both optimizations on and off on two hosts showed no clear RegExp difference. Check native code layout and startup as well as generated code. Recording the guard explicitly on the preceding store cost 1.10% on RegExp in a separate trial.

Build both revisions with Rust 1.99.1 and `cargo build --locked --release -p ibex-cli --features jit --bin ibex3`. Use identical precompiled workloads with `--jit --print-fuel`. For the fixed V8-v7 workload include `--no-lockdown --max-heap-mb 512`. Verify output and fuel, warm each executable on each workload, then rotate the four paths from a random start every four rounds for 32 rounds per host. Divide the new copies’ summed time by the parent copies’ sum within each round. Intervals are individual 95% resampling limits. See the [measurements](../bench/js-engines-m6.md#reusing-checked-field-addresses-on-aarch64) and `fieldAddresses` in the [data file](../bench/results-js-engines-m6-jit-followup.json).

## Follow-up after the forward jump change

Relative to `481e6497`, the [forward jump change](../bench/js-engines-m6.md#following-a-forward-jump-after-an-array-filter) recovered 1.033% of in-app position-feed time across 120 pairs and 1.252% across 96 rounds of two copies each. These comparisons have a different baseline from the table above. The RegExp CPU interval included zero.

Prettier used another 0.102% CPU (0.010 to 0.202) in the pairs and 0.093% (0.014 to 0.150) with copies. Its in-app median did not change. Check startup and code layout while retaining the position-feed gain. The 0.122% React CPU increase in pairs did not clearly repeat with copies. The access log took 0.249% more in-app time with copies, but its intervals included zero in the pairs and in a longer 160-iteration run. The same procedure above applies with 40 pairs and 32 rounds with copies per Mini. See `forwardJump` in the [data file](../bench/results-js-engines-m6-jit-followup.json).

## Direct method calls after fc1c13a4

The [direct calls for two native methods](../bench/js-engines-m6.md#direct-method-calls-on-the-exact-shop-page) saved 1.91% in the longer shop test and 0.20% in process CPU across all 13 applications. Preserve those gains while recovering the following costs relative to `fc1c13a4`. The table gives median paired changes and individual 95% bootstrap intervals on three M6 Minis.

| Workload | First comparison | Separate comparison |
|---|---:|---:|
| RegExp CPU | +0.551% (+0.383 to +0.863) | +0.710% (+0.646 to +0.828) |
| Splay CPU | +0.481% (+0.054 to +1.184) | +0.509% (+0.112 to +0.714) |
| Access log in app | +0.519% (+0.200 to +0.856) | +0.364% (+0.120 to +0.630) |
| GraphQL CPU | +0.104% (−0.038 to +0.154) | +0.333% (+0.219 to +0.442) |

RegExp and Splay used 24 pairs each and 60 separate pairs each. The two applications used 120 pairs and 96 separate rounds with two identical copies per build. The GraphQL interval included zero in the first comparison. The longer access-log test also took 0.285% more time (+0.186 to +0.405) across 168 pairs. Compare using the `nativeMethodCalls` inputs in the [data file](../bench/results-js-engines-m6-jit-followup.json). JIT compilation traces matched for every workload. The individual effects of the two dispatch changes on RegExp and Splay remain uncertain.

## Short string comparisons after cd4d7a3c

Preserve the [PostCSS and React gains](../bench/js-engines-m6.md#short-string-comparisons-on-macos-arm64) while recovering the cost of protocol parsing and MiniSearch. Relative to `cd4d7a3c`, the table gives median paired changes in percent and individual 95% bootstrap intervals on three M6 Minis.

| Application | CPU, 96 rounds of copies | In app, 192 rounds with higher precision | In app, 48 blocks of four rounds |
|---|---:|---:|---:|
| protocols-msgpack-xml-csv | +0.767% (+0.335 to +1.241) | +0.481% (+0.272 to +0.668) | +0.473% (+0.288 to +0.577) |
| search-etl-minisearch | +0.124% (−0.203 to +0.430) | +0.319% (+0.143 to +0.520) | +0.376% (+0.173 to +0.643) |

Use the same release builds and compiler flags as above. For the precise comparison replace the two calls to `Date.now()` around each timed workload with `__ibex_now_ms()` and use the same bytecode for both builds. Run two copies per build with equal-length names. In each group of four rounds, balance position and all ordered pairs of consecutive launches within rounds. Swap the names between builds after 32 rounds. Check both halves on each host. MiniSearch had only 414 observed string loads followed by short inequality branches on Mini D. Measure the effect of code layout as well as dispatch. The standard repeat also found a 0.713% increase in elapsed time for MiniSearch (0.247% to 1.360%). The `shortLiteralBranches` entry in the [data file](../bench/results-js-engines-m6-jit-followup.json) includes the raw samples, launch orders and hashes.

## ARM64 method calls and comparisons after bb199125

The [ARM64 method and comparison changes](../bench/js-engines-m6.md#shorter-method-calls-and-linked-list-comparisons-on-arm64) increased in-app time for the shop by 0.466% (+0.375 to +0.626) and the access log by 0.085% (+0.024 to +0.161) in 432 pairs with 128 timed iterations. Position-feed time fell 0.109% (−0.195 to −0.020). The RegExp increase of 0.270% in the initial 24 pairs did not repeat in 96 more pairs (+0.012%, −0.127 to +0.219).

All three applications compiled zero functions in the ordinary probes. Using the same executables without `--jit` in 384 additional pairs gave +0.586% (+0.500 to +0.695) on the shop and +0.060% (−0.011 to +0.151) on the access log. The shop difference persists with code generation disabled. Check executable layout and compare the smaller mobile runtime separately. Reproduce from `armMethodEntryAndPredicates` in the [M6 data](../bench/results-js-engines-m6-jit-followup.json), using two warmups and 128 iterations of the three additional applications.

## Short position-feed runs after 06e4e760

With the [ARM64 edit-distance change](../bench/js-engines-m6.md#reusing-the-last-edit-distance-byte-on-arm64), position-feed time inside the application rose 1.77% (+0.67 to +2.70) across 132 paired rounds. A focused repeat over 672 pairs gave +1.23% (+0.61 to +2.17) in the app and +0.71% (+0.12 to +1.63) for the process. Both runs used two warmups and eight timed iterations. At 128 timed iterations, 432 pairs gave −0.56% (−1.03 to +0.07) in the app and −0.53% (−1.00 to −0.01) over the process.

A separate 528-round rotation compared both releases with and without `--jit` at eight iterations. The in-app increase repeated with the JIT enabled (+1.24%, +0.62 to +1.70). With the JIT off the estimate was +0.13% (−0.52 to +0.77). The position feed does not run the edit-distance loop. Check the cost of entering the JIT on this short input. The experiment does not isolate a cause.

The React TSX CPU increase in the first run (+0.59%) did not repeat (−0.15%, −0.54 to +0.34). See `byteRows.arm` in the [M6 measurements](../bench/results-js-engines-m6-jit-followup.json).

## ARM64 field stores after 2b86cc25

Recover GraphQL execution time while preserving the [Richards CPU reduction](../bench/js-engines-m6.md#reusing-object-checks-for-arm64-stores). GraphQL took 1.537% longer (+0.104 to +4.742) in 96 high-resolution pairs, then 0.308% longer (+0.170 to +0.510) in 480 more pairs. All three repeat estimates were positive. Only D excluded zero individually. The ordinary trace compiled two functions with 992 hot bytes and 216 cold bytes on each build. Compare the emitted code and repeat with the JIT off to isolate any effect of executable layout.

The initial GraphQL and access-log process CPU increases were inconclusive over 480 more pairs, as was the apparent improvement inside React TSX. See `armGuardedStoresAndMethodProbes.repeatApps` and `repeatPrecision` in the [M6 measurements](../bench/results-js-engines-m6-jit-followup.json).

## Forwarded constructors after f70d0655

Recover Hono execution time while retaining the [RayTrace improvement](../bench/js-engines-m6.md#packing-three-numbers-in-forwarded-constructors-on-macos-arm64). With `--jit`, Hono took 0.466% longer (+0.005 to +0.725) in 96 high-resolution pairs and 0.234% longer (+0.084 to +0.364) in 480 more. The repeat estimates on D, E and F were +0.238%, +0.324% and +0.209%. The interval on E included zero.

Neither executable compiled a function on the timed Hono input. The changed constructor entry requires a compiled caller. Another 480 pairs with JIT disabled gave +0.053% (−0.029 to +0.187). Compare the layout and instruction counts of interpreter dispatch and JIT hotness checks across both binaries. See `armForwardedNumericTriples.repeatPrecision` and `honoInterpreter` in the [M6 measurements](../bench/results-js-engines-m6-jit-followup.json).

## Relative index forwarding after 37fe55ef

Recover GraphQL and protocol parsing time while retaining the [Prettier improvement](../bench/js-engines-m6.md#forwarding-a-relative-array-index-on-macos-arm64). Across 264 interleaved high-resolution rounds, execution time rose 0.430% (+0.312 to +0.511) and 0.300% (+0.137 to +0.461) respectively. Turning off forwarding in the same binary left both increases in place. Check code layout and startup costs independently of the emitted entry.

On mini E, 42 additional pairs using the fixed inputs measured +0.718% (+0.609 to +0.868) for RayTrace and +0.467% (+0.283 to +0.585) for NavierStokes. Retest both alongside RegExp, which improved by 0.436%. Check the smaller PostCSS and React TSX increases in the application repeat as well. See `armForwardedIndex` in the [measurement record](../bench/results-js-engines-m6-jit-followup.json).

## Short string suffixes after e120218a

Recover the position feed and React server rendering while preserving the [shop page gain](../bench/js-engines-m6.md#joining-three-strings-on-macos-arm64). Across 262 paired rounds on minis D, E and F, process CPU changed by +0.774% (+0.418 to +0.968) on the position feed, +0.438% (+0.337 to +0.589) on React server rendering, +0.374% (+0.237 to +0.514) on PostCSS and +0.186% (+0.089 to +0.294) on MiniSearch. Shop execution improved 3.03%.

On E, 72 extended pairs increased position feed execution by 0.594% (+0.326 to +0.834) and access log execution by 0.338% (+0.252 to +0.468). With 42 further pairs of fixed work, RayTrace used 0.252% more CPU (+0.092 to +0.456), while NavierStokes and RegExp used 0.502% and 0.337% less. Check changes to the interpreter’s addition handler against all three fixed inputs. Separate the cost of checking for a literal from changes in code layout.

## Two-layout field checks after f6ba7aaf

Recover access-log execution time while retaining the [fixed Splay gain](../bench/js-engines-m6.md#field-checks-and-splay-on-macos-arm64). Across 300 rounds of the full application set on D, E and F, access-log execution took 0.356% longer (+0.148 to +0.587). In 468 additional rounds with eight calls, the change was +0.110% (−0.033 to +0.245). Increasing the timed loop to 128 calls gave +0.366% (+0.181 to +0.644) in 216 rounds.

Repeat the two-warm-up access-log benchmark with the parent, the new build and the new build with `IBEX_JIT_NO_ARM_PAIR_BARRIER=1`. Rotate all three orders within each group of three rounds. In the parent on E the short input compiled zero functions and the longer input compiled one. Check interpreter code placement alongside generated code. See `armPairedBarrier` in the [data file](../bench/results-js-engines-m6-jit-followup.json).

The [recompiled guard follow-up](../bench/js-engines-m6.md#recompiled-functions-with-several-failing-guards) rotated `f6ba7aaf`, `9a89b24c` and the new build with the policy enabled and disabled. Relative to `9a89b24c`, execution fell 0.553% (0.315 to 0.738% faster) over 360 rounds with eight calls. Over 192 rounds with 128 calls, the change was −0.213% (−0.524 to +0.099%) against `9a89b24c` and −0.079% (−0.523 to +0.265%) against `f6ba7aaf`. The latter interval leaves the sustained effect uncertain.

## Compact JSON records after 121e7c51

Recover interpreter-only Prettier, shop and access-log execution costs while preserving the [position-feed improvement](../bench/js-engines-m6.md#writing-arrays-of-similar-records). Build the parent `121e7c51` and the change with Rust 1.99.1 and `cargo build --offline --locked --release -p ibex-cli --bin ibex3 --no-default-features`. Check the answers and fuel for the same bytecode. Use two copies of each build and rotate all four positions within each four-round block.

Across 432 M6 rotations the new build took 0.166% more process CPU on Prettier (+0.111 to +0.205) and 0.282% more on the shop page (+0.073 to +0.487). In-app shop time rose 0.535% (+0.324 to +0.775). The earlier 384 rotations measured +0.148% CPU on Prettier (+0.087 to +0.200) and +0.364% in-app time on the access log (+0.178 to +0.451). The position feed used 9.16% less CPU in the second comparison. These comparisons cover the complete executables. The locked Android and iOS dependency checks concern a different build and an earlier revision.

## ARM64 RegExp after d40c24c1

The [NEON prefix filter](../bench/js-engines-m6.md#checking-two-regexp-prefix-bytes-on-arm64) reduced fixed RegExp CPU time by 7.92% (7.03 to 9.37%) across 30 paired rounds on D, E and F. The comparison used `d40c24c1` as its baseline. It leaves the earlier application costs open.

Across 348 application pairs the new build took 0.25% more CPU on React server rendering (+0.01 to +0.65%) and 0.48% more on protocols (+0.07 to +1.01%). In 432 additional rounds we rotated two copies of each build. Both intervals crossed zero. Recheck these two applications with both orderings when changing the interpreter layout.

## Splay after 23228d5a

Recover the Splay CPU cost while retaining the [nested JSON reader](../bench/js-engines-m6.md#parsing-repeated-nested-json-records). The parent and new ARM64 JIT builds used Rust 1.99.1 with the same bytecode. Across 18 rounds on three M6 minis, fixed Splay used 1.30% more CPU (+0.47 to +4.81). Another 120 pairs on E and F put the increase at 0.27% (+0.02 to +0.57).

In 300 further rotations on D, E and F the average of two launches of each executable per round showed +0.41% (+0.26 to +0.54). The two parent positions differed by −0.10% (−0.30 to +0.05), and the two new positions differed by −0.001% (−0.11 to +0.19). A diagnostic run recorded zero calls to the JSON byte parser during Splay. Check code placement before attributing the cost to the reader. The follow-up file stores the launch order and process CPU under `nestedRecordParsing.fixedControls`.

## Interpreter protocol parsing after 23228d5a

In interpreter-only builds the same update increased CPU for protocol parsing by 0.39% (+0.16 to +0.53) in 162 M6 pairs. In 432 four-way rotations on the same hosts, the change was +0.19% (+0.05 to +0.35). The parent labels differed by −0.23% (−0.49 to +0.07) and the new labels by +0.06% (−0.18 to +0.33). Preserve the drop in total CPU while recovering this cost. The diagnostic interpreter recorded no calls to the JSON byte parser. See `nestedRecordParsing.finalInterpreterControls` for the timings.

## DeltaBlue after 3f34bf27

Check the [short JSON reader](../bench/js-engines-m6.md#checking-short-json-records-as-they-are-read) on otherwise idle M6 hardware. Fixed DeltaBlue used 2.92% more CPU (+0.70 to +6.34) in 18 pairs and 2.32% more (+0.58 to +3.79) in 78 additional pairs. The latter was concentrated on mini D. In another 72 rotations including the alternative parser build the change was +0.39% (−0.73 to +1.57).

In 72 rounds with two launches of each executable, the CPU change was −0.67% (−2.09 to +0.90). Four pairs of instruction counts per host differed by less than 0.03% on each. The timing signal remains inconsistent under shared load. Compare the same bytecode with Rust 1.99.1 and the release JIT feature. Require the same output and 312,885,625 fuel. See `shortRecordScan.deltaBlueControls` and `shortRecordScan.deltaBlueInstructions` in the [data file](../bench/results-js-engines-m6-jit-followup.json).

## Shop execution after df84f720

Preserve the [fixed DeltaBlue improvement](../bench/js-engines-m6.md#saved-comparisons-on-macos-arm64) while recovering Exact shop time. With the release JIT and eight timed calls, 360 M6 confirmation rounds measured +1.13% (+0.80 to +1.52%) in the application and 0.00% (−0.22 to +0.27%) in process CPU. Earlier controls with two launches of each build per round measured +1.03% (+0.75 to +1.30%) in the application over 480 rounds. Both short builds compiled zero functions on this page.

Run the same bytecode with Rust 1.99.1 and compare `--jit --print-fuel` to `--print-fuel` on each JIT-capable executable. In 312 rotations on D, E and F with 128 timed calls per process, execution time rose 0.89% (+0.66 to +1.04%) with the flag and 0.61% (+0.41 to +0.91%) without it. Check the effect of code placement and process launch conditions. Require answer 1834000098 with 17,558 fuel in the short test or 225,998 in the longer one. The raw comparison is in `savedComparisons.longModeControls` in the [data file](../bench/results-js-engines-m6-jit-followup.json).

## Trial replay after d924fb9d

Preserve the [RegExp improvement](../bench/js-engines-m6.md#regexp-trial-replay-policy) while checking small M6 costs against `d924fb9d`. In 72 rounds fixed RayTrace used 0.36% more CPU (+0.16 to +0.48%) and NavierStokes used 0.27% more (+0.20 to +0.42%). RegExp used 1.14% less (1.00 to 1.29% less). Protocol parsing used 0.13% more CPU (+0.03 to +0.22%) in 288 rounds. The short position feed took 0.26% longer in the application (+0.12 to +0.39%). Another 240 pairs at 128 timed calls per launch gave +0.23% (+0.03 to +0.35%) on the feed. The longer shop run was 0.99% faster (0.79 to 1.11% faster).

Compare release builds on D, E and F using the same bytecode and fuel checks as above. Rotate two equal-length paths per build. Compare the sums within rounds and check the two copies of each build against one another. The position feed serializes a vehicle map without any direct RegExp calls. Check code placement before attributing these changes to matching. See `trialReplayPolicy.checks` and `trialReplayPolicy.longer` in the [data file](../bench/results-js-engines-m6-jit-followup.json).

## Dense rows after 9d97417e

Recover fixed RegExp CPU time while keeping the [position-feed gains](../bench/js-engines-m6.md#reading-dense-json-rows). The build with both JSON changes used 0.51% more CPU across 108 rotations of two files per build and 0.62% more (+0.29 to +1.03%) across 120 rotations with fresh files. On each Mac the median instruction count changed by less than 0.1%. Compare code layout and cycles in the four builds under `denseRows.components.impact` in the [data file](../bench/results-js-engines-m6-jit-followup.json). Neither edit alone reproduced the cost on ARM. Each run used 356,668,085 fuel. Recheck both platforms since removing the string change increased the cost on 450b.

## Mixed captures after 5f524ce4

Keep the [PostCSS improvement](../bench/js-engines-m6.md#resuming-vector-loads-after-mixed-closure-captures) and recover GraphQL and async SSE time. In 270 M6 rotations with Rust 1.99.1 release binaries against `5f524ce4`, the helper raised GraphQL execution time by 0.65% (+0.60 to +0.70%) and async SSE by 0.34% (+0.17 to +0.51%) with the JIT. With the JIT compiled out they rose by 0.39% (+0.33 to +0.47%) and 0.95% (+0.76 to +1.18%). The 13-application total fell 0.24% in each configuration. Async SSE had no later eligible groups in the trace.

Repeat the three-way comparison with the same bytecode on each mini. Rotate the parent, inline loop and separate helper every three launches per application. Check the position feed with the JIT, as well as native React, Hono, the shop and the access log without it. Measure on mobile separately before drawing conclusions about the phone builds.

On D, rotating two copies of each JIT-enabled build confirmed GraphQL (+0.66%), async SSE (+0.33%) and the position feed (+0.17%) in 64 rounds. Increasing the shop to 128 timed calls per launch across all three minis measured +0.03% (−0.16 to +0.18%) with the JIT and +0.68% (+0.55 to +0.83%) in the interpreter-only build. Repeat that longer test when checking the shop.

## Cursor continuation after 4e00e064

Keep the [ARM64 Richards improvement](../bench/js-engines-m6.md#arm64-object-checks-after-method-calls) while recovering access-log and RegExp time. A targeted repeat with two copies of each build across the three M6 Macs took 0.23% more process CPU (+0.09 to +0.39%) and 0.27% more execution time (+0.15 to +0.44%) on the access log across 288 rotations. In 240 pairs with 128 timed calls per process, access-log execution rose 0.10% (+0.03 to +0.24%). Fixed RegExp used 0.27% more CPU (+0.01 to +0.48%) in 48 rotations. The same check was inconclusive on spatial and native React.

Repeat against the fixed parent with fresh copies. Compare the separate header and traversal changes if the cost persists. Hono rose 0.69% in the copy check but the first pairs and high-resolution runs included zero. Track it in the full application suite.

## Numeric filter follow-up after 86c64546

In the [macOS filter comparison](../bench/js-engines-m6.md#native-array-filters-on-macos-arm64), 45 rotations on E against the parent showed +1.19% GraphQL process CPU, +2.95% MiniSearch and +1.29% spatial. The ten large applications together rose 0.62% (+0.26 to +2.04%). On D, 54 targeted rotations gave +0.54%, −2.96% and −2.27% respectively, all intervals crossing zero. E and F together measured +0.24% GraphQL (−0.96 to +1.59%) in 102 pairs. Keep all three on the next quieter repeat. Compare with the same executable with the array filter disabled to separate code placement from execution of the new region.

## Interpreter-only ARM64 interval search, December 20

Across [194 pairs on three Macs](../bench/js-engines-m6.md#numeric-interval-search-in-the-arm64-interpreter), protocols used 1.19% more CPU (+0.70 to +1.61%) and position feed 0.86% more (+0.29 to +1.39%) than `4e00e064`. PostCSS used 10.91% less CPU. The 13-application total fell 0.80%. The parent `15e979c7` produced an identical baseline without JIT support. Investigate these two increases while preserving the PostCSS reduction.

React TSX execution rose 1.85% (+0.03 to +6.04%) in the 96 original high-resolution pairs. In a separate 96-round comparison on each Mac, React TSX changed by −0.47% on E and −0.62% on F, both intervals spanning zero. Keep React workloads in the follow-up as the hosts were under varying build loads.

## Native calls and literal suffixes without JIT, December 20

The [new interpreter](../bench/js-engines-m6.md#native-calls-and-literal-suffixes-without-a-jit) used 0.37% more CPU for protocols (−0.26 to +0.71%) and 0.83% less for position feed (−1.28 to −0.38%) across 150 rounds against `4e00e064`. Neither earlier increase reproduced clearly. The JIT builds were unchanged.

React server rendering used 0.69% more CPU (+0.18 to +0.91%) than the fixed baseline. Against parent `0cefcbdb`, React server rendering used 0.54% more CPU (+0.33 to +0.80%), Hono 0.65% more (+0.08 to +1.12%) and GraphQL 0.29% more (+0.02 to +0.59%). Against the fixed baseline, async SSE execution rose 1.70% (+0.24 to +2.32%) in 96 high-resolution rounds. Preserve the Exact and Splay gains when investigating these costs.

In 144 additional rounds on F, React server rendering used 0.93% more CPU (+0.81 to +1.07%) and took 0.74% longer in the app (+0.52 to +0.96%) against the fixed baseline. Async SSE used 0.48% more CPU (+0.24 to +0.74%) and took 0.64% longer (+0.39 to +0.93%). Hono execution rose 0.57% (+0.04 to +0.83%). On E all the repeated execution intervals spanned zero. Hono used 4.50% more CPU (+1.59 to +9.70%) against the fixed baseline on that machine, with an inconclusive change from the parent.

Six interpreter rounds on F suggested CPU increases against the fixed baseline on EarleyBoyer (+10.43%), Crypto (+7.21%) and RayTrace (+1.72%). Richards used 1.93% more CPU than the parent. In six repeats on E, the respective changes were +1.50%, −6.61%, −5.32% and +0.59%, all with intervals spanning zero. Separate counters on F showed changes in retired instructions of −0.78%, +0.70%, −0.78% and −0.05% respectively against the fixed baseline. Keep these workloads in future runs with steadier machine load. See `armInterpreterBuiltins` in the [raw results](../bench/results-js-engines-m6-jit-followup.json).

## Interpreter edit distance on December 20

Against `bd6b66ba`, the [row change](../bench/js-engines-m6.md#byte-backed-edit-distance-in-the-interpreter) raised process CPU by 0.50% for protocols (+0.39 to +0.79%) and 0.49% for Delaunay and RBush (+0.24 to +0.98%) in 162 rounds on E and F. Both comparisons against `4e00e064` include zero. In 60 rounds using application clocks on E, protocols took 0.61% longer (+0.29 to +0.89%), Delaunay and RBush 0.62% longer (+0.43 to +0.80%) and React TSX 0.26% longer (+0.05 to +0.49%) than the parent. React TSX process CPU was unchanged. Check the cost of the new forward branch probe and the layout of dispatch before drawing a conclusion about the cause. Preserve both the MiniSearch gain and exact pause behavior. See `interpreterDistanceRows` in the [measurements](../bench/results-js-engines-m6-jit-followup.json).

## Interpreter collection calls on December 20

Against `50fc2076`, the [Map change](../bench/js-engines-m6.md#scanning-map-keys-in-the-arm64-interpreter) raised process CPU in 162 paired rounds for GraphQL (+0.38%, +0.20 to +0.54%), Prettier (+0.21%, +0.03 to +0.41%) and React server rendering (+0.42%, +0.22 to +0.71%). In 60 high-resolution execution rounds on F, React server rendering rose 0.58% (+0.27 to +0.99%), PostCSS 0.76% (+0.46 to +1.13%) and async SSE 0.42% (+0.08 to +0.93%). Each CPU result remains below the fixed baseline `4e00e064`. Keep the MiniSearch reduction while recovering these increases.

## Short appends on December 20

In the [JIT trials](../bench/js-engines-m6.md#short-list-appends-on-macos-arm64), Prettier used 0.57% more process CPU against `0bddc8c4` across 102 rounds. A 96-round repeat was inconclusive on its own. Pooling both experiments gave +0.25% (+0.05 to +0.69%). Async SSE used 1.37% more CPU than the fixed baseline `4e00e064` (+0.27 to +2.83%), with no clear change against the parent. Check both again on subsequent JIT builds.

## Conditional updates on December 20

In the [conditional update comparison](../bench/js-engines-m6.md#conditional-updates-on-macos-arm64), process CPU increased from `1570d4c7` by 0.40% for RegExp (95% interval +0.26 to +0.58%), 0.31% for GraphQL (+0.12 to +0.36%) and 0.33% for React TSX (+0.15 to +0.51%). Against fixed `4e00e064`, React TSX was +0.66% (+0.45 to +0.80%) and React server rendering +0.15% (+0.04 to +0.27%). Repeat with the same executable and the path disabled before attributing these changes to nested calls.

## Interpreter decimal inputs on December 20

In the [no-JIT decimal trial](../bench/js-engines-m6.md#reusing-decimal-inputs-in-the-arm64-interpreter), process CPU rose 0.30% for Spatial (+0.11 to +0.96%), 1.08% for Richards (+0.66 to +1.22%) and 0.79% for DeltaBlue (+0.27 to +1.40%) relative to `25fdd721`. The two V8 workloads were level or faster against the fixed baseline. Repeat during quiet hours to distinguish layout effects from load on the hosts.

## Array field copies on December 20

In the [field copy comparison](../bench/js-engines-m6.md#copying-fields-in-a-packed-array-on-macos-arm64), NavierStokes used 0.39% more CPU than the parent (+0.12 to +0.59%). Against fixed `4e00e064`, Splay was +1.10%, Exact shop +0.77%, React server rendering +0.25%, React TSX +0.37% and access log +0.46%. No application showed a clear increase against the parent across both hosts. On the first mini, repeat runs of RegExp (114 rotations) and Exact shop, Prettier and React server rendering (96) found no increase against either the parent or the same binary with the new loop disabled.

## Short product loops on December 20

In the [ARM64 comparison](../bench/js-engines-m6.md#short-product-loops-on-macos-arm64), Prettier measured +0.81% process CPU (+0.009 to +3.22%) against `04e81dac`, and the SSE pipeline measured +1.28% (+0.11 to +6.13%) against fixed `4e00e064`. Both minis had concurrent build activity. Neither increase appeared against both references, and the total over all 13 applications had intervals spanning zero. Recheck these two under quieter conditions.

## Returning an updated field on December 20

In the [two-mini comparison](../bench/js-engines-m6.md#returning-an-updated-field-on-macos-arm64) RayTrace took 0.56% more CPU than on `f634cf44` (+0.12 to +0.94%). GraphQL, protocol parsing and React DOM SSR increased by 0.19%, 0.30% and 0.28%. Against the fixed baseline Exact shop, React TSX and the access log were up 0.53%, 0.25% and 0.32%. Continue tracking these workloads alongside the 8.63% cumulative reduction on fixed V8 work.

## Enumerable record comparison on December 20

The [M6 comparison](../bench/js-engines-m6.md#comparing-enumerable-fields-on-macos-arm64) flagged NavierStokes at +0.62% (+0.31 to +1.28%) versus `c6ee1eda` and −0.05% (−0.35 to +0.37%) versus `4e00e064`. Async SSE measured +0.44% (−0.65 to +1.16%) versus the parent and +0.93% (+0.40 to +1.46%) versus the fixed baseline.

With two copies of each build on D, 36 rounds of NavierStokes gave +0.94% (−0.91 to +3.99%) and 56 of Async SSE gave +0.47% (−2.23 to +2.12%) against the parent. Both point estimates are still positive. The repeats leave the size of any regression uncertain.

## Interpreter array scans on December 20

In the [ARM64 interpreter comparison](../bench/js-engines-m6.md#batching-interpreter-array-and-character-scans-on-arm64), 18 V8 triples flagged NavierStokes at +1.15% (+0.08 to +1.67%) versus the parent. Against the fixed baseline, Richards was +1.91% (+0.12 to +2.25%) and RegExp +0.64% (+0.12 to +1.26%). The 27-round follow-up on E ran during a load spike above 770. NavierStokes and Richards no longer excluded zero against the parent. RegExp measured +7.11% (+1.31 to +10.59%). Treat this run as evidence under contention.

The 111 short application repeats gave +0.37% (−0.19 to +0.89%) on Exact shop, −0.52% (−0.68 to −0.07%) on Hono and −0.28% (−0.74 to +0.25%) on access logs against the parent. The [extended Exact measurement](../bench/jitless-arm-mobile.md#arm64-interpreter-array-and-character-scans-on-december-20) also showed little incremental change.

A separate 56-round RegExp run on E started at a one-minute load average of 11.83 and ended at 18.89. Each round averaged two copies of each build. CPU changed by −0.56% (−2.01 to +2.68%) against the parent. The large slowdown did not repeat, though this interval still allows a smaller regression.

## Record factories on December 20

In the [JIT comparison](../bench/js-engines-m6.md#composing-record-factories-on-macos-arm64) D and F measured PostCSS +1.38% against the parent. Relative to the fixed baseline they measured +2.87% for access logs, +3.13% for NavierStokes and +5.60% for RegExp. E repeated 117 application triples and 24 fixed triples with the same executables.

| Process CPU on E | vs. parent `ab8fe66b` | vs. fixed `4e00e064` |
| --- | ---: | ---: |
| PostCSS | +0.10% (−0.09 to +0.36%) | +0.29% (+0.17 to +0.38%) |
| Access logs | −0.02% (−0.22 to +0.10%) | +0.08% (−0.32 to +0.25%) |
| NavierStokes | −0.24% (−0.40 to +0.04%) | +0.02% (−0.25 to +0.23%) |
| RegExp | −0.10% (−0.42 to +0.18%) | +0.79% (+0.23 to +1.04%) |

The PostCSS and RegExp gaps against the fixed baseline remain open. The combined time for the two applications also rose 0.18% (+0.005 to +0.31%) against the parent.

### Direct three-field construction

On December 20, the [macOS ARM64 constructor change](../bench/js-engines-m6.md#constructing-numeric-records-on-macos-arm64) kept total application CPU within noise. Access-log CPU remained above the fixed baseline on two Minis. Both had concurrent builds. Values compare median paired ratios with 95% intervals.

| Access-log CPU | vs. parent `6a91a657` | vs. fixed `4e00e064` |
| --- | ---: | ---: |
| D, 144 triples | +1.06% (−0.70 to +3.39%) | +2.72% (+0.52 to +6.59%) |
| E, 120 triples | +2.63% (−0.56 to +5.66%) | +3.64% (+0.70 to +6.32%) |
| D, 87 triples with 128 timed iterations | −2.81% (−7.81 to −0.01%) | −2.46% (−6.90 to +2.34%) |

The longer access-log runs measured −1.52% in-app time (−5.89 to +3.05%) against the fixed baseline. Keep the short-run cost open. React DOM SSR changed from +1.05% against the fixed baseline in the two-Mini suite to −1.27% (−5.11 to +1.62%) on D. Prettier changed by +1.27% against the parent on E and −1.15% (−5.07 to +1.93%) on D.
