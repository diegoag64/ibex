# LLP 0031: Lessons from Chamois for numeric JavaScript on Ibex

**Type:** Research
**Status:** Implemented (2026-12-14)
**Systems:** VM, AOT, JSON, Heap, Agent, Benchmarks
**Author:** Codex
**Implementer:** Codex
**Date:** 2026-12-14
**Related:** LLP 0000, LLP 0001, LLP 0004, LLP 0008, LLP 0021.001, LLP 0026, LLP 0030

## Question

Which differences in [Chamois](https://github.com/tsapeta/chamois/tree/de271d8ed3cd11787fb831ade5429f872c61540a0ff12a8d1e6414d5158df10d) would improve real Exact3 workloads per byte of added code? The baseline is Ibex `a4d78d0`. Both engines run register bytecode without a JIT and can lower selected functions to native C11. Chamois pairs Swift and JS, including React Native. Our primary interface is Rust and Contract. [LLP 0008](0008-chamois-inspired-fast-paths.rfc.md) already delivered nursery JSON allocation and read-only array reductions. This investigation covers newer mechanisms across the runtime, compiler and measurement tools.

## Outcome

For the complete program see [the decisions and remaining gaps](#what-remains-worth-borrowing). The December 15 follow-up kept seven extensions across [inputs, Math and bounds](#record-sources-and-loop-bounds) and [wider loops, branches, headers and neighbors](#wider-and-conditional-record-loops). The [older-record experiment](0031.030-tenured-record-updates.rfc.md#assessment) regressed integer loops and was withdrawn.

Keep the bounded representation transition and the captured-limit AOT specialization. The important interaction is that the hottest sweep can use an unboxed loop only once both operands are dense numeric buffers. Changing just the compiler left the original program near baseline. This is a win for numerical JS on Linux. The canonical applications did not contain that hot loop. See the [measurements](#release-results) for the evidence and the adverse case.

## Evidence and limits

The [M5 Pro table](https://github.com/tsapeta/chamois/blob/de271d8ed3cd11787fb831ade5429f872c61540a0ff12a8d1e6414d5158df10d/README.md#L245-L255) gives Chamois and Ibex 8,417 and 7,516 interpreted, 15,843 and 9,610 AOT. NavierStokes (38,655 / 8,643) and Crypto (21,922 / 8,108) contribute 62% of the AOT log score ratio, computed as their summed log ratios divided by the sum over eight suites. The other six still give Chamois a 1.29× geometric mean. The table omits the exact Ibex revision. These are leads for profiling. Our website uses a different machine and build.

### Array layout

We ran a controlled variant of [V8 v7 NavierStokes](https://github.com/v8/v8/blob/3.29.81/benchmarks/navier-stokes.js#L361-L373) on a Ryzen 5 PRO 6650H, Linux x86-64, Rust release without LTO, GCC 15.3. In one compiled module, select either `new Array(size)` or `new Array()` at all six allocations in reset. Both then execute the original zero-fill loop. Use the standard 128² setup with 20 solver iterations. Start a fresh VM per arm, warm up two updates, then time six updates. Alternate order across 13 pairs on one CPU. Read all six backing kinds and compare the 101,400 final doubles bit for bit outside the timer.

| Storage after eight updates | Interpreter ms/update | AOT ms/update |
|---|---:|---:|
| Pre-sized, HoleyValues | 43.72 | 30.06 |
| Grown, PackedDouble | 36.95 | 19.14 |

All final bits matched. Medians exclude setup. Growth, capacity and GC history differ too. Treat this as an estimate of the opportunity. Automatic conversion has its own costs. [Chamois](https://github.com/tsapeta/chamois/blob/de271d8ed3cd11787fb831ade5429f872c61540a0ff12a8d1e6414d5158df10d/Sources/ChamoisVM/JSVM.swift#L3994-L4058) checks density and numeric contents before changing representation. Test promotion on the original pre-sized code including conversion, memory and failed scans. Preserve holes, NaNs and signed zero. Avoid repeated full scans and changes to observable fuel or failure behavior.

### Compiler coverage

On those [V8 sources](https://github.com/v8/v8/tree/3.29.81/benchmarks), `ibex3c file.js --script --aot-report` marks nine functions in NavierStokes including addFields, lin_solve and project, plus Crypto's am3, as `loop_unspecialized`. A reduced `x[i] += dt * s[i]` loop misses when the bound lives in a captured mutable cell. Copying that bound into a local selects `typed_numeric`. The source rewrite changes semantics if the cell can change. [ArrayLoopOpt](https://github.com/tsapeta/chamois/blob/de271d8ed3cd11787fb831ade5429f872c61540a0ff12a8d1e6414d5158df10d/Sources/ChamoisAOT/ArrayLoopOpt.swift#L108-L175) recognizes more loop shapes, including descending integer loops, with precise exits. Its fast version excludes fuel limits. Try a narrow extension of our own guards and resume paths. Verify a changed bound, aliasing and mid-loop exits. Investigate descending loops separately if they can reuse this machinery.

### Cold initialization

[Chamois](https://github.com/tsapeta/chamois/blob/de271d8ed3cd11787fb831ade5429f872c61540a0ff12a8d1e6414d5158df10d/Sources/ChamoisVM/JSVM.swift#L2709-L2729) defers private inline caches until a fourth call or a loop backedge in mapped code. Ibex already verifies lazily, but allocates at least one 64-byte Pic4 on first invocation. Our TSX dashboard allocated 607 records across 51 functions by completion, including six zero-site functions. These counts put a ceiling on the potential savings. They do not establish any benefit from another branch on the call path.

### JSON prediction

[Chamois](https://github.com/tsapeta/chamois/blob/de271d8ed3cd11787fb831ade5429f872c61540a0ff12a8d1e6414d5158df10d/Sources/CChamoisABI/JSON.c#L1410-L1412) indexes a 1,024-entry key predictor by shape XOR depth times 67. In both Ibex 64-entry predictors, mixing depth with 67 changed median Rust parse time by −3.0% on the 4,096-row J3 payload, +23.7% on the 24-item W5 API payload and +2.9% on flattened J3. Using 16 gave −2.9%, −3.5%, +3.6%. Twenty alternating pairs per comparison, round trips checked. The signs disagree across payloads. Stop here until profiles identify a specific expensive collision.

## Matched Hermes baseline

On the same Linux host, shipping Rust release profile, Clang 18, Hermes 1.0.0 HBC 99, `node bench/run.mjs --cpu 4 --samples 7 --engines hermes,ibex3,ibex3-aot` gave these medians in ms. The harness includes launch overhead for boot.

| Work | Hermes | Ibex | Ibex AOT |
|---|---:|---:|---:|
| Empty boot | 9.98 | 5.46 | 4.82 |
| 512 strings | 7.35 | 5.36 | 5.07 |
| 1,400 strings | 7.04 | 5.74 | 5.87 |
| J3 JSON | 4.33 | 2.90 | 2.86 |
| 16 MiB byte sum | 520 | 145.15 | 12.07 |
| Counted bit sum | 5.67 | 7.13 | 0.01 |

The dashboard bundled once with esbuild then lowered with Babel for both engines took 33 ms on Hermes and 30 ms interpreted on Ibex (11 alternating runs, CPU 8, matching 3,258 patches and 79,050 HTML bytes). The canonical pre-sized arrays in J1 and J4 hold objects. The dashboard does not request a pre-sized numeric array. Neither makes a case for changing ordinary object allocation. Treat these as regression controls. The counted-loop interpreter deficit above remains a separate problem.

### Isolating the numeric gap

Time from before setup through update eight in fresh processes. Preserve the original solver including its zero-fill loop. The controls change just the six constructor expressions to `new Array(size).fill(null)` (packed values) or `new Array(size).fill(0)` (packed doubles). Compare all six arrays after timing via JSON decoded to 101,400 little-endian doubles. This finite-data check loses the sign of zero, covered separately by semantic tests. Nine alternating runs, CPU 8, same release profile.

| Total ms | Hermes | Ibex | Ibex AOT |
|---|---:|---:|---:|
| Original | 280 | 367.51 | 293.61 |
| Packed values | — | 368.15 | 293.22 |
| Packed doubles | — | 282.39 | 185.41 |

Removing holes alone buys little. Ibex has no holey double kind. Adding one would touch every reader, snapshot and collector to maintain a new distinction between NaNs and absent properties. Prefer a bounded proof on the existing layout. Only ordinary JS arrays qualify. Typed and externally borrowed backing stores stay outside the transition.

On an instrumented copy, inclusive time in `lin_solve` was 273/369 ms interpreted and 222/294 ms AOT (five medians). The two pressure solves perform 655,360 inner iterations per update. The hot header loads a cell, compares with `<=`, branches and uses `IncDec` for several indices. The copy loops in both solves use strict comparisons. `addFields` and `queryUI` use simpler captured limits and account for about 11 ms combined AOT. `set_bnd` and parts of `project` also load cells inside arithmetic, `advect` branches inside its body, `addPoints` calls user methods and `reset` initializes six arrays. Crypto's `am3` counts down with integer arithmetic. No inference that one optimization covers all these misses.

## Scope after the first blind review

[Astra](reviews/0031-lessons-from-chamois.astra.md), [Fable](reviews/0031-lessons-from-chamois.fable.md) and [Opus in Neon's seat](reviews/0031-lessons-from-chamois.opus.md) agreed on matching Hermes, isolating array encoding, profiling loops and stopping predictor tuning. Fable and Opus are one family. Astra preferred waiting for experiments before the RFCs. The requested sequence instead uses short experimental RFCs with withdrawal criteria. Fable and Opus proposed holey doubles, ruled out above. Opus's Swift toolchain concern only applies to building from source here. The Linux Chamois 0.3.0 binary worked locally, but another permanent comparator would not measure the target.

- Test dense numeric storage and the hot captured-limit loop, separately and together. Keep a practical time-series workload independent of the solver. Require at least 10% less total time on the solver for each change in its intended tier, above paired A/A noise. For the loop, measure the marginal effect after arrays as well as on the existing packed representation. Require a second positive result outside the solver.
- Reject reproducible losses above 5% on any canonical workload or dashboard after a paired recheck against noise. Reject more than 8 KiB extra runtime text or 32 KiB extra generated text per test app. Require result parity, fuel parity and safe heap behavior. Record negative results.
- Close JSON pending evidence of costly predictor collisions on independent payloads. Close cold cache deferral pending evidence of a boot bottleneck. Even eliminating all six unused minimum records saves only 384 bytes. Do not add a third comparator, dispatch policy, or global ranking. Local Linux measurements cannot establish mobile parity. Leave runtime fusion, host callbacks, TypeScript wire hints and tail dispatch closed under LLP 0008, LLP 0021.001 and LLP 0030.001.

## Decision before implementation

On pass two [Astra](reviews/0031-lessons-from-chamois.p2.astra.md) supported both experiments with marginal gates. [Fable](reviews/0031-lessons-from-chamois.p2.fable.md) wanted a source-level ceiling before the loop RFC. [Opus for Neon](reviews/0031-lessons-from-chamois.p2.opus.md) supported a conditional loop experiment. The three agreed on joint budgets and independent workloads. Checking the individual concerns found that the canonical counted loop actually uses an unrolled `IncAndJLessN8`, so changing captured limits cannot fix it. No arm64 runner here. This decision concerns the measured Linux build only.

**Source control requested by Fable.** In `lin_solve`, capturing width in a local alone leaves the loop unspecialized. A second diagnostic rewrite replaces the pressure sweep with a zero-based counted loop over `width | 0`, computes each index from its row base plus counter and a local stride of one, and preserves the arithmetic order. This selects the existing typed emitter. Eight alternating AOT runs, medians in ms, all outputs identical.

| Layout | Original | Local limit | Rewritten sweep |
|---|---:|---:|---:|
| Pre-sized | 292.59 | 281.31 | 329.39 |
| Packed double control | 184.98 | 183.85 | 93.28 |

The rewrite loses on the original layout. Only test the second mechanism after testing the first. Both RFCs go to review before implementation as requested. The changes borrow Chamois's proof of numeric storage and broader recognition of counted loops. No Swift dependency or source translation.

### Experiment contract

Use `a4d78d0`, release, Clang 18, CPU 8. Use identical sources, alternate order each round, check outputs after timing, at least eight pairs per arm. Report median times and compare median paired time ratios. A/A with the same binaries in two directories gave 1.2% or less difference on solver medians, and under 1% on the second workloads. Require a second win over 5% and above A/A. The canonical control used eight pairs of the harness artifacts, including process launch for boot. Its largest paired median deviation was 4.32%. Recheck any apparent regression over 5% or loss of Hermes parity. Reject reproducible worsening beyond measured noise on cases already slower than Hermes. Treat internal timers below 20 µs as resolution-limited.

1. [LLP 0031.000](0031.000-dense-numeric-promotion.rfc.md) must save 10% in each tier on unchanged NavierStokes and recover at least 70% of the packed-double control gain. Test [fft.js 4.0.4](https://www.npmjs.com/package/fft.js/v/4.0.4), unmodified source in a CommonJS shim. It creates two pre-sized complex arrays with indexed zero fill. Include construction, 4,096 points, interleaved components `(k % 71) * 0.3125`, 24 forward/inverse pairs, then compare all components. Also check a chart interpolation with pre-sized arrays.
2. [LLP 0031.001](0031.001-captured-limits-in-numeric-loops.rfc.md) must save another 10% in AOT against the array winner. Test separately on the original VM and on a streaming chart with already packed arrays, described in the RFC. Withdraw if the array change fails or the marginal result fails. Never accept a pair solely for its combined gain.

Apply the regression and text budgets above to the combination too. Allow one prototype and one tuning revision per mechanism, under the repository’s three-round fix limit. Report Hermes ratios separately from the investment thresholds.

### Matched comparison with Chamois

On Linux the [0.3.0 release](https://github.com/tsapeta/chamois/releases/tag/v0.3.0) ran without a Swift installation. Verify the x64 archive against SHA256SUMS, prebuild with `chamois compile nav.js -o nav.chbc` and `chamois build nav.js --aot -o nav`. With the same setup, eight alternating samples, the five medians were 276 ms Hermes, 272.5 ms Chamois, 69 ms Chamois AOT, 364.89 ms baseline Ibex and 290.79 ms Ibex AOT. All five yielded the same SHA-256 of the decoded finite field values, `b9b239ca20ca3d76b6897ec7051ff7c672c5e99414c5ced5f7f88d7cf68ca328`. This answers how much headroom there is locally. Chamois can use different execution guarantees. No rank beyond this particular test follows.

## Sub-RFC panel

[Astra](reviews/0031-lessons-from-chamois.rfcs.astra.md), [Fable](reviews/0031-lessons-from-chamois.rfcs.fable.md) and [Opus for Neon](reviews/0031-lessons-from-chamois.rfcs.opus.md) supported a bounded promotion prototype. They required an alias audit, repeated mixed stores, hard heap limits and independent evidence. Fable correctly identified fft.js's write-once trig table. Do not broaden promotion to it or packed values without future overwrites to pay back the copy. Test the actual repeatedly written output buffers. Require no repeatable >5% slowdown on normal fills and repeated late misses. For the deliberately clustered conversion plus immediate demotion report both absolute latency and memory. Treat repeatable cycling or new failures in the pressure matrix as blockers.

Astra supported a conditional loop prototype, Fable wanted a closer ceiling first, and Opus favored holding without another unmodified user. The census in 0031.001 found none beyond the solver. Judge this as a narrow optimization with no claim of broad adoption. Require the marginal gate, chart result, neutral failed entries and a small extension to existing code. An independent copy of the loop emitter would cost more to review and throw away than the guarded experiment itself. Use the actual prototype to measure the ceiling with all guards. There is no change of design direction requiring another RFC pass.

## Release results

We built the compiler, VM and AOT runtime together with Rust 1.99.1 and Clang 18. Use `cargo build --locked --release -p ibex-compiler-cli -p ibex-cli -p ibex-aot-rt` at each revision. Run `ibex3c work.js -o work.ibc` with `ibex3 work.ibc` and `ibex3c work.js --aot -o work` with its matching runtime archive. Pin the processes to CPU 8. For the solver, omit the benchmark registration and expose a getter for `[dens, dens_prev, u, u_prev, v, v_prev]`. The timed section calls `setupNavierStokes()` once and `runNavierStokes()` eight times. The getter and JSON output run afterward. Use the same sources in all engines. The chart is [in the loop RFC](0031.001-captured-limits-in-numeric-loops.rfc.md#independent-check). The [dashboard](../bench/apps/sloppy-react-dashboard.tsx) uses its own elapsed timer.

In 12 alternating rounds of the 21 canonical workloads, the geometric mean of paired median time ratios moved +0.16% interpreted and −0.84% AOT, excluding three sub-20-µs AOT rows. No individual slowdown reached 5%. A separate 48-pair recheck of J4 schema and J1 two-shape gave −0.37% and +0.36% interpreted, −5.12% and −1.68% AOT. Treat the suite as neutral. The release interpreter grew by 1,200 bytes of text. Executable text grew by 14,848 bytes for NavierStokes, 2,160 for FFT and the dashboard, and 1,264 for the streaming chart (`size`, GNU format).

For the target workloads, 12 alternating rounds on the same CPU. Times are medians in milliseconds. Percentages are medians of paired changes in elapsed time.

| Work | Interpreter before → after | Change | AOT before → after | Change |
|---|---:|---:|---:|---:|
| NavierStokes, setup and eight updates | 366.35 → 288.92 | −21.6% | 290.63 → 86.72 | −70.2% |
| fft.js, setup and 24 round trips | 78.75 → 63.01 | −20.2% | 59.48 → 36.48 | −38.7% |
| Fixed chart, pre-sized arrays | 21.82 → 15.81 | −27.8% | 21.02 → 12.97 | −38.0% |
| Streaming chart, already packed | 15.47 → 15.48 | 0.0% | 11.68 → 1.68 | −85.6% |
| TSX dashboard | 30 → 30 | 0.0% | 28 → 28 | 0.0% |

In these rounds the same solver took 277 ms on Hermes, 272 ms on Chamois and 69 ms on Chamois AOT. Ibex was 1.04× Hermes interpreted and 0.31× Hermes AOT. Both tiers still trailed Chamois on this solver. Each engine produced the same field digest. The [four-way comparison](0031.001-captured-limits-in-numeric-loops.rfc.md#assessment) explains why the combined AOT benefit exceeds either part. Promotion alone recovered over 80% of the packed control's elapsed-time gain in both tiers. The separate FFT improvement supports promotion even without compiler assistance. The compiler's case depends on the pressure sweep and the synthetic chart. No evidence here predicts the frequency of that loop in apps.

The [adverse case](0031.000-dense-numeric-promotion.rfc.md#assessment) costs about 4 ms when eight maximum-size arrays immediately switch to strings. Repeated integer overwrites also cost about 5% more interpreted. Keep the bounded transition for repeatedly overwritten numeric data given the independent time and memory savings. Leave the threshold and maximum length alone until real workloads show a need to move them.

The seven numeric and stress cases emitted identical bytecode and agreed on output and fuel across both revisions and tiers with 10,000-unit AOT steps. At one-unit steps the solver and FFT also matched exactly, spending 7,160,006 and 600,422 units. For a [stepping bug in Array.fill, since fixed](../issues/closed/20261215-small-aot-fuel-steps-can-stall.md), the [loop RFC](0031.001-captured-limits-in-numeric-loops.rfc.md#assessment) separates initialization from the loop under test.

## Array callback results

The second investigation found a discontinuity on ordinary records that the numeric benchmarks missed. Ibex fell back to per-element Rust calls after 256 inputs. [Chamois’s forward traversal](https://github.com/tsapeta/chamois/blob/v0.3.0/Sources/CChamoisABI/Dispatch.c#L3298-L3385) suggested checking the lifetime of the loop, output storage and index result separately. Keep [the shared callback loop](0031.002-larger-array-callbacks.rfc.md), [incremental filter storage](0031.003-selective-filter-storage.rfc.md) and [findIndex](0031.004-forward-find-index.rfc.md). Finite execution stays in Rust. The tests also exposed and fixed [callback replay under small grants](0031.002-larger-array-callbacks.rfc.md#resumption).

### Method

On the same Linux x86-64 host, compare `a0f2289` with the changes on `fc1cf4b` before the independent JSON and RegExp merge. Rust release, Clang 18, LTO off, 16 codegen units, no stripping. Pin to CPU 8 and alternate fresh processes for 11 interpreter pairs and nine AOT pairs. Use identical bytecode across interpreter builds and the matching native runtime for each AOT build. Use the in-VM high-resolution clock and verify results outside the timer. These are local measurements on a shared machine. Percentages are medians of paired changes in elapsed time, rounded to whole percentages.

Build the array by pushing objects with consecutive integer id values from zero. Warm up 32 traversals and time floor(400,000 / length) traversals, capped at that same count for warmup. Pass named functions to sum the IDs with seed zero, retain even IDs, double the IDs, or search for a negative ID. Consume the sum, result length, final value or returned index. Verify against the formula for each workload. For early hits use 90,000 searches. Each table entry gives the time reduction for 257 / 4,096 inputs.

| Method | Interpreter | AOT |
|---|---:|---:|
| reduce | 73% / 71% | 83% / 82% |
| filter | 65% / 69% | 74% / 79% |
| map | 71% / 71% | 79% / 81% |
| findIndex miss | 72% / 72% | 80% / 82% |

For a consumer of index search, use the EventEmitter class from `crates/ibex-standalone/js/cli_core.js`. Attach n−1 other listeners. Repeatedly attach and remove the last listener floor(200,000 / n) times and check the surviving count. At 8, 64 and 512 listeners the interpreter used 33%, 51% and 57% less time. AOT used 35%, 67% and 68% less. This isolates registration and removal in real library code. It says little about a program that rarely removes listeners.

### Controls and costs

At 64 and 256 entries the named reduce control took 6–10% longer, about two to three extra nanoseconds per input. Map and filter cost roughly 1–4% more. These are interpreter results from 19 and 21 paired runs on CPUs 2 and 10 with opposite starting orders. We accept that cost for the much larger savings beyond 256, the listener gains and the absence of a repeatable stock application slowdown. The measured release CLI grew 9,680 bytes. Compiler-inlined expressions and imported closures have different eligibility.

Compile `bench/apps/mini-react-runtime.tsx` directly with its sibling dashboard source. The 140-row stock input and variants changing only the seed count to 1,024 and 4,096 returned identical patch, HTML, snapshot and tick checks and identical fuel in each pair. Per-run wall times varied substantially during concurrent builds. Two sets of 17 alternating pairs on different CPUs measured total child CPU time including boot. Paired changes were +2.0% and −0.3% at 140, −3.9% and −1.1% at 1,024, and 0.0% and −5.4% at 4,096. At 4,096 the Rust filter count fell from 26 to two. A separate bundled replay gave inconsistent end-to-end gains. The stock dashboard is effectively unchanged.

Run the three `bench/run.mjs --apps` sources with two warmups, eight measured runs and their checked digests. Across 17 CPU-time pairs, Exact3 shop, server access log and position feed moved −2.2%, −2.1% and −0.5%. Treat these as controls. The evidence supports faster callback traversal and listener removal. It does not establish a general application speedup or a ranking across engines.

## Checkpoints and array follow-ups

[Chamois checkpoint capture](https://github.com/tsapeta/chamois/blob/d2b7a09e40c19888160169d3307c89390911aacad90709e0cb438e2b9ce1d098/Sources/ChamoisVM/SnapshotState.swift#L453-L478) led to two savings in Ibex. [Keep either old semi-space for agent checkpoints](0031.005-checkpoint-semispace.rfc.md), so capture skips a full collection when it would only normalize placement. [Restore a fresh child once](0031.006-copy-on-write-forks.rfc.md#a-second-copy), recovering the artifact brand before guest entry. A Linux private mapping lost for single-child forks, so keep copying into the existing cage. The macOS mechanism remains untested.

With both changes on 3584aa3, compare against that same parent in 13 alternating pairs on CPU 6 using [the agent workload](0031.005-checkpoint-semispace.rfc.md#assessment). Concurrent builds affected absolute latency. Report median paired change in time. Each warmed checkpoint and fork went from two major collections to one.

| Records | Checkpoint | Fork | Checkpoint + rollback | Rollback alone |
|---:|---:|---:|---:|---:|
| 0 | −34% | −11% | −33% | +2% |
| 12,000 | −43% | −31% | −44% | −4% |
| 48,000 | −39% | −36% | −37% | +2% |

Keep the [stepped fill fix](0031.007-stepped-array-fill.rfc.md). It resolves the chart initialization stall and preserves exact fuel. Withdraw the [small callback edit](0031.008-small-array-callbacks.rfc.md). On the combined build versus 3584aa3, 13 alternating CPU 8 pairs measured the three dashboard sizes within 1.3% on total child CPU time and the nine small callback kernels within 1.4% on in-VM elapsed time. All answer checks matched. Treat these as controls.

## Dispatch and record updates

[Strict comparisons against short strings](0031.009-string-switches.rfc.md#assessment) earned a place in AOT. On the 62280ed runtime the 32-label switch took 67% less time, with 11% and 21% savings for 14 dashboard actions supplied as literals and built from other strings. The React server-rendering binary lost 129,184 bytes of code and read-only data. The size result held across builds. Application timings varied. A further keyed switch saved more in the kernel but increased size and slowed the log pipeline, so withdraw it.

[Numeric field updates](0031.010-numeric-field-updates.rfc.md#assessment) remain an open performance gap. The read-side prototype missed the point-loop target and none of six applications had the required sequence. Keep ordinary property access. A useful next example would be an application where repeated writes to one object's own numeric fields account for meaningful execution time.

## Typed-array transform trials

[Affine reads](0031.011-affine-typed-reads.rfc.md) and [integer operations](0031.012-bitwise-typed-transforms.rfc.md) are independent. Both use 5fc854a with the same release runtime and default AOT flags. Use 11 alternating pairs per CPU on 6 and 10, median paired change in timed JS duration. Warm once, then time 256 passes on each 250,000-element Chamois kernel and 96 on the companion transforms. Check outputs, exact fuel and untimed full output bytes against interpretation. Also require half the provisional savings on each primary with a ceiling measurement. Test separately and together. Apply the experiment contract to the combined program too. The guard workloads include dot, scaled addition, packed feed, shop, log, vehicle feed and dashboard. Compare process CPU including launch and GNU size text including read-only data. None of these are mobile measurements.

A positive [budget refill](../crates/ibex-vm/src/slow.rs) must preserve backing addresses and effective lengths. This obligation applies to all loops holding a view, including those in LLP 0004. A pause instead spills the next iteration and exits native code.

### Results on 2026-12-15

Keep [offsets, strides and clamped output](0031.011-affine-typed-reads.rfc.md#assessment) and [32-bit bitwise transforms](0031.012-bitwise-typed-transforms.rfc.md#assessment). Two blind panel passes led to separate decisions for each capability, higher primary thresholds and byte comparisons. Opus covered Neon's seat because the OpenRouter key was unavailable. Two reviewers were from the same model family.

The host was a Ryzen 5 PRO 6650H on Linux x86-64 with Clang 18.1.3. Build Ibex release without LTO, 16 codegen units, no stripping. Use `ibex3c --script --aot` with `--typescript` for the annotated cases. A/A paired medians differed by at most 1.2% for control process CPU and 0.7% for timed kernel duration. Load on this shared host varied between series. Use within-series pairs for the decision.

| Combined time saved vs 5fc854a | CPU 6 | CPU 10 | Minimum |
|---|---:|---:|---:|
| Three-point blur | 84.6% | 81.6% | 40% |
| Stereo average | 83.2% | 82.8% | 40% |
| RGBA luminance | 71.1% | 63.3% | 39% |
| XOR and mask | 94.4% | 94.6% | 47% |

All six additional transforms saved at least 77% on both CPUs. Each of the ten programs linked to the same bytes as its winning individual variant. Maximum growth was 5,376 bytes. The six application controls (including the log pipeline), dot, scaled addition and the unsupported-loop program produced byte-identical executables to baseline. The largest paired median process CPU increase across those controls in the two combined runs was 3.4%. A preliminary 9% slowdown on the unsupported cases disappeared on repetition. No evidence here of a speedup in application code.

Every timing pair agreed on the result digest and fuel. For each transform also run one full untimed pass, print every output byte through a Uint8Array in 256-byte groups, and compare with the interpreter including fuel. All ten passed. Rebuilding on 999e12c, the generated C still matched the measured build for all ten, and the other nine matched unmodified 999e12c. Bytecode was unchanged across all 19. The runtime change is documentation only.

### Remaining gap with Chamois

In a separate comparison on CPU 6, rotate and reverse the three binaries over 12 rounds. Median elapsed milliseconds inside the annotated TypeScript programs follow. All three agreed on return totals and output sums. The [Chamois kernels](https://github.com/tsapeta/chamois/blob/d2b7a09e40c19888160169d3307c89390911aacad90709e0cb438e2b9ce1d098/Sources/ChamoisBench/TsAotBenchSuite.swift#L45-L196) use the same 256-call harness, built with Chamois 0.3.0 for Linux x64 and `build --aot`.

| Kernel | Ibex 5fc854a | Ibex with both changes | Chamois |
|---|---:|---:|---:|
| Three-point blur | 672 | 103 | 31 |
| RGBA luminance | 1,347 | 417 | 252 |
| XOR and mask | 217.5 | 11.5 | 10.5 |
| Dot product | 22 | 22.5 | 51 |
| Scaled addition | 21.5 | 21.5 | 20.5 |

Chamois still leads on blur and grayscale. Ibex leads on dot product. The other differences are about one timer tick. This comparison excludes launch, compilation and validation. Ibex checks its own execution budget and accepts ordinary unannotated JavaScript. No global ranking follows from these five kernels.

## Conversion experiments

[Float32 results](0031.013-bounded-float-stores.rfc.md) and [clamped byte results](0031.014-clamped-byte-stores.rfc.md) address the [remaining gap](#remaining-gap-with-chamois). Compare each change alone and the surviving combination against 85364b1, same machine and harness as [the typed-array trials](#typed-array-transform-trials). Test each on 11 alternating pairs on each of CPUs 6 and 10 with identical release runtime, Clang 18 defaults and no target-specific flags. Report median paired time savings on both cores. Keep only if both clear their respective thresholds. Use an A/A run to estimate noise. Compare full output bytes and fuel against interpretation outside the timer. Check every timed digest and fuel count.

Keep the other primary workload, signal transforms, channel copies, integer loops, dot, scaled addition, six application controls and excluded shapes from the last trial. Recheck regressions above 5%, using process CPU including launch as well as elapsed loop time. Reject reproducible regressions above 5% or 32 KiB growth in linked text including read-only data per program. Use existing stepped tests, optimized binaries and UBSan. No new runtime, ABI, flags or bytecode. Do not infer app or mobile performance.

For the primary and companion gates lengthen the 256 and 96 pass timers to 768 and 512 passes respectively. Include a proof-free select control for Float32. Keep the original counts for controls and for the three-binary comparison with Chamois. Only the Linux x86-64 run measures speed. The macOS ARM64 run tests correctness.

### Conversion results

Keep [Float32 arithmetic stores](0031.013-bounded-float-stores.rfc.md#assessment) and [clamped arithmetic stores](0031.014-clamped-byte-stores.rfc.md#assessment). The second uses restrict parameters instead of a loop directive. Two rounds with Astra, Fable and Opus for Neon (OpenRouter key unavailable) changed both designs. A/A median time differences were at most 0.3% for the four longer gate workloads and 2.7% on control process CPU. Simultaneous builds varied absolute time considerably. Use paired comparisons within each series.

| Time saved with both conversions | CPU 6 | CPU 10 | Linked text and read-only data change |
|---|---:|---:|---:|
| Blur | 60.0% | 59.8% | −1,776 B |
| Stereo | 27.4% | 32.0% | +1,072 B |
| Four-channel mix | 22.7% | 22.0% | +1,296 B |
| Audio filter | 63.1% | 64.5% | −2,832 B |
| Grayscale | 81.7% | 75.0% | +1,856 B |
| Composite | 84.0% | 74.1% | +1,728 B |
| Saturating difference | 72.9% | 66.7% | +1,728 B |

The saturating difference uses 1.5 times the first byte minus 0.5 times the second, with bytes generated as `(j*131)&255`. The new paths on unannotated JS saved 59.6–59.7% vs the original JS blur and 74.6–83.3% vs JS grayscale. All 14 control binaries matched baseline after excluding pure channel copies. There is no application-level gain here.

All measured Ibex digests and fuel matched. All 18 full-output programs, including integer and channel-copy controls, matched interpreter bytes and fuel after one untimed pass. The [regression test](../crates/ibex-aot/tests/aot_fastpaths.rs) exercises the boundary cases with and without UBSan. Additional 1,025-element inputs covered vector lanes and remainders using unrestricted execution and grants of 1, 7, 17, 31 and 67. Targeting x86-64-v2 also exercised the original byte rounding. Clang reported widths four for blur and sixteen for luminance. A separate scalar differential across 20,971,520 inputs, including values near the Float32 overflow midpoint and subnormals, agreed with both previous conversions.

Reusing the [three-binary comparison](#remaining-gap-with-chamois) on CPU 4 with 12 rounds, blur took 101 ms before, 40 ms after and 29 ms with Chamois. Grayscale took 225.5, 57 and 141 ms respectively. Chamois retains a smaller lead on blur. These results measure Linux x86-64. They say nothing about mobile speed.

## Arithmetic across calls and progress inside calls

The sixth [TypeScript AOT example](https://github.com/tsapeta/chamois/blob/d2b7a09e40c19888160169d3307c89390911aacad90709e0cb438e2b9ce1d098/Sources/ChamoisBench/TsAotBenchSuite.swift#L199-L243) exposed a different gap. Each iteration normalizes a three-vector, takes a dot product and clamps it. With one warmup and 32 timed calls to the 200,000-iteration loop, all four binaries returned 3693983.9853792186. Across 12 rounds on CPU 4 the initial Ibex build from the store experiment took 388 ms on JS and 398.5 ms on TS. Chamois 0.3.0 took 462 and 42 ms. That TS result merits investigation even though JS already competes.

Chamois [guards entire numeric call chains](https://github.com/tsapeta/chamois/blob/d2b7a09e40c19888160169d3307c89390911aacad90709e0cb438e2b9ce1d098/Sources/ChamoisAOT/UnboxedNum.swift#L645-L687). Ibex already inlines the dot product, yet checks and boxes each intermediate around sqrt. The outer call takes six arguments and the callee makes two calls. Extending the existing three-argument leaf optimization alone cannot help. Try [local numeric guards](0031.015-numeric-runs.rfc.md) first. This tests whether keeping intermediate doubles earns its cost independently of any call substitution.

A separate defect surfaced while checking full arrays with small fuel grants. Chamois [walks join elements synchronously](https://github.com/tsapeta/chamois/blob/d2b7a09e40c19888160169d3307c89390911aacad90709e0cb438e2b9ce1d098/Sources/ChamoisVM/Builtins.swift#L1435-L1457) with a rooted receiver. Ibex already does this until a fuel stop can replay the walk. The transferable property is observing every element once. [Stepped join](0031.016-stepped-array-join.rfc.md) adapts the existing bounded callback policy to this problem. Chamois supplies no solution for Ibex fuel accounting.

The same observation applies to [Chamois searches](https://github.com/tsapeta/chamois/blob/d2b7a09e40c19888160169d3307c89390911aacad90709e0cb438e2b9ce1d098/Sources/ChamoisVM/Builtins.swift#L1525-L1590) and [reversal](https://github.com/tsapeta/chamois/blob/d2b7a09e40c19888160169d3307c89390911aacad90709e0cb438e2b9ce1d098/Sources/ChamoisVM/Builtins.swift#L1689-L1768). A search sees each index in order. A second partial reversal can undo prior swaps. Following the join review, try the [other generic traversals](0031.017-stepped-array-traversals.rfc.md) together. First preserve strict one-shot execution. A prototype with unconditional synchronous charges printed the join result with one unit of fuel before reporting the budget error.

### Numeric run results

Keep [0031.015](0031.015-numeric-runs.rfc.md#assessment). Compare against 0f8a96a, linking the same runtime, with 13 pairs per pinned CPU in alternating order. The percentage is the median of paired changes in elapsed time inside the workload. Distance uses the same iteration counts as shade and calls a six-argument JS helper computing the Euclidean distance between (i,20,7) and (8,−9,11). Write each squared difference as a product. Both programs include one warmup.

| Workload | CPU 6 | CPU 10 | Extra text |
|---|---:|---:|---:|
| Shading TS | −15.7% | −18.1% | 688 bytes |
| Shading JS | −17.0% | −18.5% | 688 bytes |
| Distance JS | −26.6% | −15.5% | 656 bytes |

Process CPU-time savings were 16.2–16.9% for shading and 17.4–17.5% for distance. Totals were 19,800,031 and 13,200,031 fuel respectively. The six application control binaries were byte-identical. On mixed-type distance, one nine-pair trial during concurrent builds showed 26.8% higher elapsed time when converting a string first. A full 13-pair recheck on CPU 6 gave −2.8%. With five timed calls on CPU 4, 21 pairs gave −1.4% on that string, +0.9% on a later string, −1.1% on an object with valueOf, and −0.3% on a string addition control. A shorter 19-pair check on CPU 8 had a noisy +8.8% object result, also absent from both original long runs.

In a separate 12-round rotating comparison on CPU 8, median TS shading took 410 ms before, 330.5 ms after and 43 ms on Chamois 0.3.0. JS took 408, 348.5 and 495.5 ms respectively. The TS lead remains substantial. Bypassing the two inner calls in a diagnostic saved only about seven additional percentage points. A larger gain would need evidence for optimizing the outer call and loop together. No application in this set justifies adding a transitive guard graph yet.

### Progress under small grants

Keep [join](0031.016-stepped-array-join.rfc.md#assessment) and the [related traversals](0031.017-stepped-array-traversals.rfc.md#assessment) together. The transferable result is one ordered traversal. Ibex pays the original charges and uses its own host contract. A synchronous call can finish on credit and then owe many resumes. It still runs synchronously. Callers requiring short uninterrupted slices should bound the work passed to a single native call.

The combined build on 560f03b, including the traversal fix, added 1,424–1,440 bytes of runtime text to the six controls. All six generated C files still matched exactly. On CPU 8, 13 paired trials against 0f8a96a saved 15.8% on TS shading, 18.9% on JS shading and 16.1% on distance.

## Two guarded loop experiments

On 2026-12-15 we reopened the two largest remaining numeric gaps for a branch trial. **Keep [numeric chains](0031.018-numeric-call-chains.rfc.md#assessment) and [record updates](0031.019-mutable-record-loops.rfc.md#assessment) for these kernels.** The first removes repeated JS frames, binding checks and boxing within a budget slice. The second checks field caches once, then reloads and validates each record before writing anything. Both preserve ordinary scalar code at the same loop header.

### Measurement

We set the gates against ea13edd. During testing, c15f7f3 changed fast-leaf field loads. We rebased the branch and built both sides again. The core benchmark executables matched their earlier builds byte for byte. The table compares c15f7f3 with the branch using the same release runtime archive, Ibex speed AOT and Clang 18.1.3 with strict floating point on Linux x86-64 (Ryzen 5 PRO 6650H). We paired fresh processes on each logical CPU and reversed order on alternate pairs. All printed results apart from elapsed time matched, including total fuel. Times are medians in ms within the program. Text is the change in bytes from GNU size.

The first run overlapped repository checks. A second run followed after those checks finished. Each used 11 pairs per CPU. Times below come from the second run. The reduction range includes the median paired change from each of the four sets.

| Program | CPU 6, main → branch | CPU 10, main → branch | Time saved | Text Δ |
|---|---:|---:|---:|---:|
| Shade TS | 177 → 28 | 180 → 28 | 84.2–85.3% | +4,256 |
| Shade JS | 179 → 28 | 180 → 28 | 84.2–84.4% | +4,256 |
| Distance JS | 129 → 13 | 131 → 13 | 89.9–91.0% | +3,152 |
| Mixed points | 49 → 17 | 50 → 18 | 64.0–66.0% | +3,360 |
| Accounts | 46 → 16 | 47 → 16 | 63.0–65.2% | +1,808 |
| Signals | 38 → 12 | 38 → 12 | 68.4–69.2% | +2,016 |
| Integer points | 35 → 13 | 35 → 13 | 62.9–63.9% | +3,360 |
| Fractional points | 47 → 19 | 48 → 19 | 60.4–62.0% | +3,360 |
| Alternating point shapes | 53 → 47 | 53 → 48 | 9.4–9.6% | +3,360 |

Reproduce shading with the [original harness](#arithmetic-across-calls-and-progress-inside-calls) and its annotation-free equivalent. Distance uses the same schedule, summing Euclidean distances from (i, 20, 7) to (8, −9, 11) via a six-argument global function. For points, use the following script with `ibex3c --script --aot` and run with `--print-fuel`.

```js
"use strict";
const rows = [];
for (let j = 0; j < 2048; ++j) {
    rows.push({x: j*0.5, y: j*0.25, dx: 0.25, dy: 0.5});
}
function move(a) {
    let sum = 0;
    for (let i = 0; i < a.length; i++) {
        const p = a[i];
        p.x += p.dx;
        p.y += p.dy;
        sum += p.x + p.y;
    }
    return sum;
}
function timed(n) {
    let acc = 0;
    const start = Date.now();
    for (let t = 0; t < n; t++) acc = (acc + move(rows)) | 0;
    print((Date.now() - start) + "," + acc);
}
timed(1);
timed(850);
```

For the integer variant start both coordinates at j and use increments 1 and 2. For the fractional variant start at j + 0.25 and j + 0.75 with the same integer increments. Accounts use 4,096 records with `balance = j + 500` and `delta = j % 11 - 6`. Add delta unconditionally, then sum balance. Signals use 2,048 rows with `v = j + 0.25`, `decay = 0.997` and `input = 0.35`. Store and sum `v * decay + input`. Keep the same timing harness. The alternating shape control swaps the declaration order of x and y on every second point. All record workloads use ordinary JS objects and arrays.

### What changed

We rotated execution order in a separate 12-round comparison on CPU 8 using the same Linux Chamois 0.3.0 AOT executables as before. All checksums matched. Absolute times vary with host load across sessions.

| Median elapsed time | Ibex main | Branch | Chamois |
|---|---:|---:|---:|
| Shade TS | 180.5 ms | 29 ms | 29 ms |
| Shade JS | 180.5 ms | 29 ms | 278.5 ms |
| Mixed points | 50 ms | 18 ms | 11 ms |

The TypeScript tie is within the resolution of this timer. The branch achieved the same performance without TypeScript annotations. Chamois retained a 7 ms lead on point updates. At this revision Ibex still allocated a fresh cell for each non-integer result that could not use a small integer slot. This comparison does not isolate the cost of those allocations.

No application in the set emitted either path. Feed, shop, vehicle, logs, pipeline, dashboard and the conditional account update produced identical generated C and identical executables. The strongest case is repeated numeric work on stable inputs. Replaced functions and boolean deltas incur a small cost. Branching updates, dynamic methods and uncommon shapes still need their ordinary machinery. The direct comparison measures elapsed time for these inputs on one Linux x86-64 CPU. It says nothing about mobile power, host boundary costs or overall application speed.

### Correctness evidence

The [regressions](../crates/ibex-aot/tests/aot_direct_call.rs) compare sanitized AOT against the interpreter, including tiny grants. A separate temporary runtime logged the active call chain, PCs, raw registers and fuel at each out-of-fuel stop. Compared with scalar AOT, every log and every printed line matched for 31 grant sizes per program (1–20, 23, 29, 31, 37, 41, 63–65, 99, 120 and 200). The two short workloads were a 20-iteration shade loop with replaced bindings and a 14-record loop with a duplicate receiver, late observable conversion and read-only second write. Printed heap observations, exception order and checksums supplement the pause traces. These trials did not compare full heap images.

## Reusing numeric record storage

[The first two loops landed together](https://github.com/expo/ibex/pull/70). We then tested the [exclusive number cell idea](0031.020-record-number-storage.rfc.md#revised-ownership-boundary) from Chamois. Ibex now reuses only cells it just allocated for record updates, while it can account for all copies. This leaves the object layout and snapshot format intact. The native AOT ABI advances to 8.

### Measurement and controls

After the initial trials on 549573a we refreshed both sides against 7245428. We used the [same hardware, workloads and compiler settings](#measurement) with 15 alternating pairs per CPU. The release build used 16 codegen units and LTO off. All output values and fuel matched apart from time. The table gives median in-program milliseconds. The percentage column uses median paired savings per CPU, which can differ from the ratio of medians. Default-nursery counts include the warmup. For long runs change 850 passes to 3,250, or to 2,250 for accounts.

| Workload | CPU 6, before → after | CPU 10, before → after | Time saved | Minor collections |
|---|---:|---:|---:|---:|
| Mixed points | 18 → 14 | 18 → 14 | 22.2% | 10 → 2 |
| Fractional points | 19 → 13 | 19 → 13 | 31.6% | 13 → 1 |
| Signals | 12 → 8 | 12 → 8 | 33.3% | 6 → 0 |
| Long mixed points | 63 → 49 | 63 → 49 | 23.4% | — |
| Long fractional points | 68 → 47 | 68 → 46 | 30.9–32.4% | — |
| Long signals | 42 → 28 | 42 → 28 | 33.3% | — |
| Long integer points | 50 → 50 | 50 → 50 | 0% | — |
| Long accounts | 43 → 43 | 43 → 43 | 0% | — |

In a separate 12-round rotation on CPU 8, the 850-pass mixed loop took **18 ms before, 14 ms after and 11.5 ms on Chamois**. The two printed checksums matched on all three executables. This narrows the gap on one loop. The Chamois binary was the same Linux 0.3.0 build used above. Variation in host load makes direct comparisons across runs unreliable.

An instrumented build counted 2,691,514 in-place writes over 1,738,332 completed mixed rows, about 1.55 per row. It counted 3,037,106 over 1,740,153 fractional rows and 1,521,558 over 1,742,741 signal rows. For 4,096 rows and 1,250 passes with y starting at j + 0.25 and increasing by 0.5, keeping x integral (j plus 1 each pass) saved 4–6%. Starting x at j + 0.5 and increasing by 0.5 saved 17.6%.

There were zero in-place writes with 32,768 mixed rows for 75 passes, a Date.now call before every pass, or copying and enumerating each record after every pass. A budget refill, unrelated allocation or copy can end reuse before the next visit. The large-array and clock-call controls changed by at most 3%. Reuse has a narrow scope even when the compiler finds a record loop.

Feed, shop, vehicle, logs, pipeline and dashboard emitted no record loop. The paired median process CPU cost increased by at most 3.7% in this set. One millisecond on the short pipeline and logs runs exceeded 5% on one CPU each. Both had zero median paired change in 35-pair repeats on each CPU. At ten times the work, pipeline took 2.8–4.2% longer and vehicle 1.2–1.7% longer over 15 pairs per CPU. Logs took 2.1–2.8% less time over 13 pairs per CPU. We draw no application speedup conclusion. GNU size text grew by 12,840–12,904 bytes in those six binaries, 14,632 bytes for signals and 16,216 bytes for mixed points. See [the decision and additional checks](0031.020-record-number-storage.rfc.md#assessment).

## Math and conditional updates on records

**Keep [one unary Math operation or a plain reduction](0031.021-record-math.rfc.md#assessment) and [one conditional field update](0031.022-conditional-record-updates.rfc.md#assessment).** These extend the existing row planner separately. The Math case can only start with a global load. The conditional case permits no calls. The programs in each trial therefore exercise only one extension.

We first measured against 0af7019. After other AOT changes landed we rebuilt both compilers against 287f433 with [the same settings](#measurement-and-controls) and byte-identical runtime archives. The 50 comparisons used 11 alternating pairs per CPU. CPU 6 had variable host load during the short runs, including a 28% loss for a replaced method. We repeated all the new short cases on that CPU with 15 pairs, including the controls. The replaced-method loss fell to 0% and stayed below 1% in the long repeats. We use that repeat for the short Math and read-only cases on CPU 6. After moving publication inside the branch we reran the conditional workloads and controls in 11 alternating pairs per CPU. The Math and plain reduction executables stayed byte-identical. Two long credit runs on CPU 10 overlapped a separate build. They saved 62% and 78%. The table uses 11 fresh pairs after that build finished. All checksums and total fuel matched. Times are median in-program milliseconds. Savings are median paired changes on each CPU. Text growth is in bytes.

| Workload | CPU 6, before → after | CPU 10, before → after | Time saved | Text growth |
|---|---:|---:|---:|---:|
| Sum lengths | 38 → 4 | 39 → 4 | 89–90% | 2,944 |
| Floor and update | 58 → 18 | 59 → 18 | 69% | 8,192 |
| Sum absolute differences | 29 → 3 | 29 → 3 | 89–90% | 2,624 |
| Sum x + y | 19 → 3 | 19 → 3 | 84% | 832 |
| Sum squared lengths | 28 → 3 | 29 → 3 | 89–90% | 832 |
| Positive credits | 40 → 13 | 40 → 12 | 66.7–70.0% | 4,032 |
| Fractional credits | 54 → 14 | 56 → 15 | 73.2–74.1% | 3,968 |
| Long lengths | 103 → 12 | 104 → 12 | 88–89% | 2,944 |
| Long floor | 156 → 47 | 156 → 47 | 70% | 8,192 |
| Long positive credits | 106 → 32 | 107 → 33 | 69.2–69.5% | 4,032 |
| Long fractional credits | 144 → 36 | 150 → 38 | 74.8–75.0% | 3,968 |

Use [the same point and account harness](#measurement) with one warmup, then 850 passes or 2,300 for long runs. For lengths sum `Math.sqrt(p.x*p.x + p.y*p.y)`. Omit the square root for squared lengths. For floor replace just the x update with `p.x = Math.floor(p.x + p.dx)`. For the difference sum use `Math.abs(p.y - p.x + 300.125)`. Substituting ceil, trunc, round and floor saved 68–81%. For credits use `if (p.delta > 0) p.balance += p.delta` and sum every balance. For fractional credits start balances at j + 500.25 and multiply each delta by 0.125.

### Comparison with Chamois

In 12 rounds on CPU 8 we rotated the order of the old and new Ibex builds and Chamois 0.3.0 Linux AOT. We also ran Node as an independent checksum reference. Chamois still leads on floor. The credit row uses a fresh rotation after moving the write inside the branch.

| Program | Ibex before | Ibex after | Chamois |
|---|---:|---:|---:|
| Lengths | 38 | 4 | 7 |
| Floor and update | 59 | 18 | 15 |
| Positive credits | 40 | 12 | 13 |
| Sum x + y | 19 | 3 | 20 |
| Squared lengths | 28 | 3 | 40 |

We excluded a compound filter from timing comparisons. With the same points and `if (p.x > 350 && p.y < 400) sum += p.x + p.y`, Node, the Ibex interpreter and both Ibex AOT builds returned 659,078,950. Chamois returned 698,348,950. Ibex emitted identical scalar C for this case.

The vehicle, shop, logs, feed, pipeline and dashboard executables were byte-identical before and after. No new path fired there. The evidence supports a benefit for these loops on this host. It does not establish an application or phone speedup.

## Record sources and loop bounds

**Keep [flexible Math](0031.023-flexible-record-math.rfc.md#assessment), [another read source](0031.024-record-inputs.rfc.md#assessment) and [numeric bounds](0031.025-counted-record-bounds.rfc.md#assessment).** All three feed the same row planner. Setting a bound, extracting a local or using a second guarded call can otherwise lose the whole optimization.

We refreshed the [previous comparison](#math-and-conditional-updates-on-records) against 28806d1. The final branch also includes unrelated SSA and benchmark changes through 9d2134f. We used the same release runtime archive, 11 alternating pairs per CPU and the same checksums and fuel requirements. We compared separately built stages byte for byte and reran changed binaries. The fixed-input runs on CPU 6 initially overlapped host load. The table uses the full repeat on that CPU after load subsided. Median elapsed times in ms follow. Savings are paired medians. Text growth is in bytes.

| Program | CPU 6 | CPU 10 | Time saved | Text growth |
|---|---:|---:|---:|---:|
| Two absolute differences | 40 → 4 | 39 → 4 | 89.7–90.0% | 4,672 |
| Distance using locals | 28 → 5 | 28 → 5 | 81.5–82.1% | 2,432 |
| Update then length | 74 → 17 | 73 → 16 | 77.3–78.1% | 8,384 |
| Floor both coordinates | 68 → 19 | 67 → 19 | 71.6–72.1% | 9,344 |
| Coefficient object | 63 → 11 | 64 → 12 | 81.2–82.3% | 6,720 |
| Second array | 60 → 17 | 60 → 16 | 72.1–72.9% | 7,296 |
| Cached length | 52 → 15 | 52 → 15 | 71.2–72.5% | 6,144 |
| Explicit limit | 51 → 15 | 51 → 15 | 70.6–72.0% | 7,104 |
| Prefix of 1,536 | 38 → 11 | 39 → 11 | 71.1–71.8% | 7,104 |
| Cached integer update | 35 → 13 | 35 → 13 | 62.9% | 6,144 |
| Cached length, coefficients and floor | 53 → 16 | 55 → 16 | 70.4–70.9% | 8,640 |
| Distance between arrays | 81 → 9 | 73 → 8 | 88.9% | 3,456 |

Use [the mixed point harness](#measurement). For differences sum `Math.abs(p.x-350)+Math.abs(p.y-250)`. For distance declare dx = p.x − 300 and dy = p.y − 100 and sum the square roots of their squared lengths. After updating both coordinates sum lengths instead of x + y in the third case. For the fourth apply floor to each incremented coordinate.

In the coefficient test multiply x by 0.25 and add 5, multiply y by 0.75 and add 7, loading all four values from one argument object. For a second array use increments a = (j % 7) × 0.125 and b = (j % 5) × 0.25. For the distance between arrays use x − a and y − b. For the combined case use cached length with `p.x = Math.floor(p.x + c.ox)` and `p.y += c.oy`. Keep the original coordinate sum for all updates. Compare cached and parameter bounds to the same direct-length body.

[Regression tests](../crates/ibex-aot/tests/aot_direct_call/records.rs) compare sanitized AOT and interpreter output, exceptions, pauses and fuel. We also built a separate observer that printed active frames, PCs, raw registers and watched fields at each pause. On 18 rows including a repeated receiver, three passes and the [previous step sizes](0031.021-record-math.rfc.md#assessment), all 3,110 stops across 11 programs matched scalar AOT. A 64 KiB nursery forced 87 minor collections on paired updates, 114 for coefficients and 86 each for update then length and cached updates in both builds over 111 passes after warmup. Output and fuel matched.

In 12 rotating rounds on CPU 8, Node agreed with both Ibex builds and Chamois 0.3.0 AOT on the following checksums. The table gives median elapsed ms.

| Program | Before | After | Chamois |
|---|---:|---:|---:|
| Two absolute differences | 40 | 4 | 5 |
| Distance using locals | 27 | 5 | 6 |
| Update then length | 74 | 17 | 16 |
| Coefficient object | 64 | 12 | 12 |
| Second array | 60 | 17 | 13.5 |
| Cached length | 51 | 14 | 11 |
| Explicit limit | 50 | 14 | 11 |
| Prefix of 1,536 | 38 | 11 | 8 |
| Pairwise distances, 64 points | 43 | 6 | 7.5 |

In a separate 11-pair comparison over 2,300 passes the coefficient loop took 1.08–1.11× the time with scalars cached by hand. Cached and explicit bounds took 1.06–1.09× the direct-length time. Distance using locals took 0.93× the inline time. One long boolean-coefficient control on CPU 10 slowed 15.9%. A 21-pair repeat measured 2.4% on each CPU. The vehicle, shop, logs, feed, pipeline and dashboard binaries were unchanged. Gains remain specific to matching workloads.

## Wider and conditional record loops

**Keep [wider rows](0031.026-record-width.rfc.md#assessment), [structured conditional writes](0031.027-guarded-record-arms.rfc.md#assessment), [two header forms](0031.028-record-header-variants.rfc.md#assessment) and [neighbor reads](0031.029-adjacent-record-reads.rfc.md#assessment).** The [Chamois object-loop pass](https://github.com/tsapeta/chamois/blob/d2b7a09e40c19888160169d3307c89390911aacad90709e0cb438e2b9ce1d098/Sources/ChamoisAOT/ObjLoopOpt.swift) motivated this final coverage check. Ibex still requires exact state at every fuel boundary. The [record planner](../crates/ibex-aot/src/record_loop.rs) now lives separately from the [chunk selector](../crates/ibex-aot/src/loop_fast.rs).

Baseline 949c155 includes the preceding three RFCs. Each primary case missed that compiler's planner or completed zero optimized rows. Use the same runtime archive for both compilers. The time columns give median elapsed ms in 12 rotating rounds on Linux x86-64 CPU 8. Node agreed with both Ibex builds and Chamois 0.3.0 on every warmup and timed checksum. The host frequency varied substantially between workloads. Compare programs within rows. Savings are independent medians of 11 alternating pairwise elapsed reductions on each of CPUs 6 and 10, with exactly equal fuel and output. We reused stage measurements only for byte-identical binaries. Text is combined executable growth in bytes.

| Program | Baseline | Revised | Chamois | Paired savings | Text |
|---|---:|---:|---:|---:|---:|
| Three coordinates | 118.5 | 27.5 | 24 | 78.8–79.5% | 8,384 |
| Three integer coordinates | 77.5 | 30 | 36 | 58.2–59.8% | 8,384 |
| Four coordinates | 209.5 | 43 | 41 | 77.7–78.7% | 10,752 |
| Three absolute differences | 61 | 5 | 6 | 92.1–92.4% | 6,912 |
| Frozen point lengths | 69.5 | 8 | 12 | 89.0–89.8% | 0 |
| Captured array | 57 | 15 | 12 | 76.7–76.9% | 6,528 |
| Literal bound | 99.5 | 25 | 21 | 74.6–75.4% | 6,464 |
| Two conditional writes | 42 | 11 | 9 | 77.4–77.8% | 7,488 |
| Conditional floor | 40 | 13 | 11 | 71.8–72.4% | 5,888 |
| Two predicates | 62 | 13 | 14 | 77.9–79.8% | 4,544 |
| Same-field alternatives | 36.5 | 9 | 8 | 75.0–75.0% | 3,968 |
| Previous point distance | 73 | 12 | 19.5 | 87.2–87.8% | 3,072 |
| Next point distance | 107 | 15 | 25 | 86.8–86.9% | 3,712 |
| Previous point absolute differences | 55 | 7 | 9 | 87.1–87.3% | 5,440 |
| Threshold pair | 81 | 21 | 17 | 73.8–74.7% | 7,232 |
| Change dx as well | 91.5 | 23 | 20.5 | 76.4–77.2% | 7,936 |
| Previous point differences | 44.5 | 7 | 48 | 81.7–82.4% | 1,792 |

Use the [mixed point harness](#measurement) for 2,048 rows, one warmup pass and 850 timed passes. For three coordinates add z = j × 0.125 and dz = 0.75, and for integers use j for each coordinate and 1, 2, 3 for increments. For four add z and w = j × 0.375 and reuse dx and dy. Sum every updated value. For the other three-write case increment dx by dy after moving x and y. For three differences use x − 300, y − 150 and dx − 1. Freeze each point before the length test. Capture the array directly or use a literal 2,048 for the ordinary two-coordinate update.

For the conditional pair alternate dx between ±0.25 and update when it is positive. In the threshold case use ordinary points and x > 350. For conditional floor replace x by floor(x + dx) under that threshold. For the conjunction require y < 400 too and add dx. For alternatives add dx above the threshold, subtract otherwise and sum x. For neighbor tests begin at one and read i − 1, or append the origin, cache length minus one and read i + 1. Sum Euclidean distances, absolute coordinate differences or plain differences in order.

At 128 rows and 13,600 timed passes the 14 primary cases saved at least 58% in the separate 11-pair repeat. Adjust the thresholds to 20 and 24 and the literal length to 128. Replacing a Math method and using nonnumeric inputs still exercised fallback. The six application controls had no eligible loops and all six binaries were byte-identical. These are gains on matching numeric workloads. They do not establish a mobile or application-wide speedup.

[Committed tests](../crates/ibex-aot/tests/aot_direct_call/records.rs) compare the interpreter with UBSan AOT under ten fuel settings including GC stress. An independent instrumented UBSan run matched the previous compiler on 3,915 pauses over the 14 primary programs, checking active frames, PCs, raw registers, watched x, y, dx and z fields, output and fuel. Three additional cold or rare pairs and both one-sided alternatives matched another 1,390 pauses. The [original step sizes](0031.021-record-math.rfc.md#assessment) and 18-row alias setup are unchanged. Under 64 KiB nursery pressure, 111 measured passes after warmup matched output and fuel with 18 minor collections for conditional pairs, 2 for floor, 6 for conjunction, 16 for alternatives and 86 for literal updates. The first test of 65,536 rows showed a different bottleneck when freshly boxed writes go to older records.

## What remains worth borrowing

An earlier recheck against main at 98e4bf4 includes the independently landed [numeric store work](0024.003-aot-ool-decoupling-text-trimming-and-wide-arity-leaves.rfc.md#51-design). The [mixed point update](0031.010-numeric-field-updates.rfc.md#assessment) took 59 ms on 0f8a96a, 53 ms with this combined revision and 12 ms on Chamois. Medians cover 12 rotating rounds on CPU 8 with identical checksums. There is no new arithmetic guard in this loop. These results do not isolate the effect of the store work.

### Stopping point on 2026-12-15

I rechecked [the upstream AOT passes](https://github.com/tsapeta/chamois/tree/d2b7a09e40c19888160169d3307c89390911aacad90709e0cb438e2b9ce1d098/Sources/ChamoisAOT) against the completed trials. The remaining differences do not justify another compiler or runtime change on the current evidence. Chamois still led on several write-heavy shapes. Ibex led on neighboring reads, three absolute differences and frozen lengths. None of the last seven changes affected the six application binaries.

The remaining large-array loss is real. The [guarded barrier trial](0031.030-tenured-record-updates.rfc.md#assessment) saved 26–42% on unconditional fractional updates to 65,536 records. The most promising revision still slowed 2,048-row integer controls by 5.1–7.6% on both CPUs. Keep the original fallback. For temporary allocation, a separate 12-round comparison created a local point with the updated x and y each iteration and added those fields to the sum. Node agreed with both builds and Chamois. Ibex took 10.5 ms and Chamois 76.5 ms on that input. This is weak justification for new speculative allocation machinery. The next useful signal would be a profile showing repeated loss of number storage or a hot allocation that survives existing optimizations.

| Area | Evidence or decision |
|---|---|
| Native data sharing | [Scoped transforms](0011.001-scoped-native-buffer-access.rfc.md#assessment), [page construction](0011.002-direct-page-publication.rfc.md#assessment) and [method bindings](0011.003-native-calls-and-declarations.rfc.md#assessment) cover the measured native handoffs. Next evidence should come from a Swift or Android app with a concrete lifetime and call pattern. [Transferring an arbitrary object graph](https://github.com/tsapeta/chamois/blob/d2b7a09e40c19888160169d3307c89390911aacad90709e0cb438e2b9ce1d098/Sources/ChamoisVM/VMSafety.swift#L308-L335) solves a different problem from sharing one backing allocation. |
| Arrays, JSON and startup | Keep [the original JSON and reduction work](0008-chamois-inspired-fast-paths.rfc.md), [numeric storage and loop guards](#release-results) and [callback changes](#array-callback-results). Reopen cold cache deferral or a larger key predictor only on a measurable boot or collision cost. |
| Checkpoints and branches | [The agent trials](#checkpoints-and-array-follow-ups) favor reusing a semi-space and restoring once. A different memory mapping needs a real fork workload that amortizes it. [Literal comparison and record trials](#dispatch-and-record-updates) separate wins from proposals that missed their gates. |
| AOT loops | [Typed transforms](#typed-array-transform-trials) and [store conversion](#conversion-experiments) pay on arithmetic kernels. More index shapes require an actual hot loop. Chamois [rolls back private allocations in speculative loops](https://github.com/tsapeta/chamois/blob/d2b7a09e40c19888160169d3307c89390911aacad90709e0cb438e2b9ce1d098/Sources/ChamoisAOT/AllocLoopOpt.swift#L5-L24). Extending Ibex's existing leaf rollback to whole iterations needs an allocation-heavy application and proof that no published mutation or pause can be lost. |
| Numeric calls and records | Keep the [loop specializations](#two-guarded-loop-experiments), [short-lived number storage](#reusing-numeric-record-storage), [Math and conditional record loops](#math-and-conditional-updates-on-records), [broader record inputs and bounds](#record-sources-and-loop-bounds) and [wider and conditional rows](#wider-and-conditional-record-loops). Investigate a longer ownership lifetime only if an application repeatedly loses reuse at refills or copies. Chamois still leads on mixed points. |
| Platform integration | A separate JSI compatibility layer falls outside [the project scope](../rules/NOT-DOING.md). No mobile performance conclusion follows from the Linux data. |
