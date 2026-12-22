# ARM64 interpreter and JIT results on December 21, 2026

[Packed counters and Map lookups](#packed-counters-and-map-lookups) at `8ecba5fb` cut fixed EarleyBoyer CPU **2.80%** on the M6 minis and MiniSearch time **3.76%** with JIT and **2.65%** without it in paired comparisons. Since `4e00e064`, total fixed-work CPU on M6 fell **30.1%**. Application time fell **15.53%** without JIT and rose **0.23%** with JIT. The M6 JIT won **3/8 V8-v7 workloads and 4/13 applications** against both peers by majority.

[Keeping record updates in registers](#keeping-record-updates-in-registers) at `1b109040` cut fixed RayTrace CPU **11.03%** from the parent on the M6 minis. Across all eight fixed workloads, M6 JIT CPU fell **29.73%** from `4e00e064`. In 63 application rounds, internal time fell **16.59%** without JIT and rose **0.90%** with JIT. The M6 JIT won **3/8 V8-v7 workloads and 4/13 applications** against both peers by majority.

[Compiling complete comparison loops on ARM64](#compiling-complete-comparison-loops-on-arm64) at `670a7acf` cut React TSX internal time **4.68%** from its parent. Since `4e00e064`, the 13 applications took **16.17% less time without JIT** and about the same time with JIT. Ibex won a majority against both peers on **3/8 V8-v7 workloads and 5/13 applications** with JIT on M6.

[Compiling complete dashboard functions](#compiling-complete-dashboard-functions) ahead of time reduced React TSX internal time **8.70%** on M6. Full-module AOT reduced it **15.70%**. These experiments used the existing compiler at `892e11cf` and left the JIT and interpreter standings unchanged.

[Sharing record comparisons with the interpreter](#sharing-record-comparisons-with-the-interpreter) on `484c6a2a` cut React TSX CPU **4.94%** without JIT on three M6 minis. Across 13 apps, interpreter CPU was essentially unchanged from the parent. Since `4e00e064`, internal time fell **15.38%** without JIT and rose **1.20%** with JIT. The M6 JIT won **4/13 applications** and **2/8 upstream V8-v7 workloads**.

[Iterator and typed array experiments](#iterator-and-typed-array-experiments) on `b86f89bb` produced **no engine change**. Across 105 application rounds on three M6 minis, the JIT won **4/13** and the interpreter won **3/13**. The interpreter used **15.19% less internal time** than `4e00e064`. The JIT used **0.88% more**.

[Reusing numeric callback results on ARM64](#reusing-numeric-callback-results-on-arm64) on `ece1ce61` cut interpreter CPU **5.15% on MiniSearch** and **0.90% across 13 apps** from the parent. Since `4e00e064`, the interpreter used **12.66% less application CPU**. Both JIT executables matched the parent byte for byte.

[ARM64 arithmetic in visitor loops](#arm64-arithmetic-in-visitor-loops) on `01c7b8d0` cut fixed DeltaBlue CPU by **10.78%** from the parent and **56.92%** from `4e00e064`. Ibex still lost all six upstream DeltaBlue rounds. Across all eight fixed V8 workloads, M6 CPU fell **28.70%** from baseline. Without JIT, the 13 applications took **15.48% less time** than the same baseline on M6.

[ARM64 method returns and adjacent fields](#arm64-method-returns-and-adjacent-fields) on `d7e751ca` cut fixed Richards CPU by **5.10%** and Splay by **5.79%** against the parent. Since `4e00e064`, M6 fixed V8 CPU fell **29.30%** with JIT and application time fell **16.14%** without JIT. Splay won four of six full-suite rounds and only two of 16 isolated rounds.

[Deferring ARM64 wrapper frames](#deferring-arm64-wrapper-frames) on `1b2c5076` cut fixed Richards CPU by **5.14%** against the parent. Since `4e00e064`, the ARM64 JIT used **26.89% less CPU** on the eight fixed V8 workloads. Application time with JIT remains close to baseline.

[Reusing JSON layouts, decimal strings and Map positions](#reusing-json-layouts-decimal-strings-and-map-positions) on `43d2f7cf` cut Exact shop’s timed work **9.33% on 450b and 5.78% on M6** with JIT. MiniSearch CPU fell **6.11%** on the ARM64 interpreter. The JIT won **3/8 V8-v7 and 4/13 applications** on ARM64 and **6/8 and 3/13** on 450b by majority against both peers.

[Paired appends and JSON records](#paired-appends-and-json-records-on-arm64) cut ARM64 DeltaBlue CPU by **2.60%** across two experiments and Exact shop’s timed work by **1.72%** without JIT. Since `4e00e064`, ARM64 fixed V8-v7 CPU fell **27.3%** with JIT and application CPU fell **12.18%** without JIT. Ibex won a majority of rounds against both peers on **3/8 V8 workloads and 4/13 applications** with JIT on ARM64 and **6/8 and 3/13** on 450b.

[Reusing loop layouts](#reusing-loop-layouts-in-the-arm64-interpreter) on `9aa963d4` reduced MiniSearch CPU by **3.46%** on the ARM64 interpreter. The 13 applications together used **10.98%** less CPU than the fixed baseline. The change from the parent was inconclusive across the suite.

[An earlier full comparison](#comparing-both-arm64-builds-in-the-same-rounds) on `f14b839e` puts Ibex ahead of both peers by majority on **3/8 V8-v7 and 4/13 applications** with JIT on ARM64. On 450b the counts are **5/8 and 3/13**. The interpreter ran Exact shop **9.29% faster** than the JIT on the same three minis.

[Record arithmetic and typed array reads](#record-arithmetic-and-typed-array-reads-on-arm64) on `f14b839e` cut spatial indexing CPU by **2–6%** in four runs without JIT. Cumulative CPU fell **26.71%** on fixed V8-v7 with JIT and **11.46%** on the applications without JIT. The upstream RayTrace score was unchanged from the parent.

[Forwarding indexed updates](#forwarded-indexed-updates-on-macos-arm64) on `c14c1d19` reduced fixed Richards CPU by **7.56%** from the parent and **35.07%** from the baseline on the M6 minis. Across all eight fixed workloads, CPU fell **24.59%** from baseline. Application CPU with JIT was essentially unchanged.

[Earlier full comparison](#full-comparison-after-combining-repeated-copies) on `e315dc41` puts Ibex ahead of both peers by median on **2/8 V8-v7 and 5/13 applications on ARM64** with JIT, and **6/8 and 4/13 on 450b**. The M6 [interpreter build](#what-compiling-out-the-jit-changes) used 11.6% less application CPU than its fixed baseline.

[Combining repeated copies](#combining-repeated-copies-on-macos-arm64) raised the isolated upstream DeltaBlue score by **58.44%** on M6 F from the parent and **103.47%** from the fixed baseline. Ibex still lost all 20 rounds against Bun and Node across two hosts. The gain depends on how long the program runs and where the VM stores its globals.

[Forwarding between field copies](#forwarding-between-field-copies-on-macos-arm64) cut fixed DeltaBlue CPU by **2.08%** against the parent and **46.68%** against the fixed baseline. The full-suite timings disagreed across hosts. On 450b, Richards beat Node in ten rounds and Bun in three.

[Choosing between two objects on ARM64](#choosing-between-two-objects-on-arm64) brought fixed DeltaBlue CPU down **46.36%** from the baseline. The upstream score still trails Bun by 7.7× and Node by 9.8×. [Disabling individual x86-64 optimizations](#what-makes-the-x86-64-loop-faster) points to a larger opportunity in the surrounding loop.

[Inlining array stack methods](#inlining-array-stack-methods-on-macos-arm64) brought the cumulative fixed V8-v7 CPU reduction to **22.80%** on the M6 minis. Application CPU rose **0.43%** from the parent and was flat against the fixed baseline. [The compiler tier comparison](#comparing-the-jit-tiers) points to a gap in ARM64 support for React TSX.

[The warmup experiment](#where-the-gap-opens-after-warmup) found that the ARM64 JIT helped MiniSearch substantially but slowed React DOM and GraphQL on the same hosts. [The DeltaBlue experiments](#two-costs-in-deltablue) separate getting a loop compiled from the cost of the calls inside it. The [latest Richards change](#packed-field-transfers-on-macos-arm64) saved another 1.91% CPU.

[Full results against Bun and Node](#full-comparison-after-inlining-nested-construction) cover all eight V8-v7 workloads and 13 applications. The strongest new lead since baseline was the ARM64 JIT position feed, winning **54 of 64 rounds**.

[Inlining nested construction](#inlining-nested-construction-on-macos-arm64) brought the cumulative fixed V8-v7 CPU reduction to **21.41%** on the two M6 Minis with JIT. Fixed RayTrace used **17.50% less CPU** than `4e00e064`. It still lost all 30 rounds against Bun and Node. Total application CPU was unchanged within measurement uncertainty.

[Nested construction on macOS ARM64](#nested-constructors-on-macos-arm64) reduced fixed RayTrace CPU time by **2.65%** from `c92fbc75` and **14.62%** from `4e00e064`. The upstream score improved by **3.41%** from the parent. Ibex still trailed both Bun and Node in the median scores.

The interpreter reduced MiniSearch CPU time by **6.26%** from `530ecd6e` and **37.71%** from the [fixed baseline](https://github.com/expo/ibex/commit/4e00e064). MiniSearch still lost to at least one peer in 99 of 100 rounds. Without JIT, DeltaBlue took **1.92% more CPU** in a two-way repeat. A later three-way repeat was inconclusive.

## Where ARM64 JIT work pays off

Since the [twelve-hour review](js-engines-20261220.md), five changes through [`530ecd6e`](https://github.com/expo/ibex/commit/530ecd6e7a8ca31d81bf4d8071cf65d8d69620d2) have kept more method calls inside compiled code. At that revision the eight fixed V8-v7 workloads used **19.65% less CPU** than `4e00e064` on macOS ARM64 with JIT. The 13 applications showed no clear aggregate gain. The [full benchmark log](js-engines-m6.md#short-circuit-field-tests-on-macos-arm64) covers the individual changes.

The same bytecode still enters interpreter handlers far more often on ARM64 than on x86-64. These are counts from diagnostic builds of `530ecd6e` with matched answers and fuel. The counter covers function IDs below 8,192 and byte offsets below 4,096. A single handler can execute many operations.

| Fixed input | M6 with JIT | 450b with JIT | M6 interpreter |
| --- | ---: | ---: | ---: |
| DeltaBlue | 63,949,864 | 3,125,255 | — |
| Richards | 4,185,560 | 914,912 | — |
| React TSX | 2,592,178 | 685,005 | 3,005,031 |
| MiniSearch | 6,202,988 | 1,642,842 | 11,405,814 |
| GraphQL | 9,836,278 | 4,385,501 | 10,245,105 |

We tested whether simply compiling more functions would close the gap. A prototype forced four RayTrace functions (73, 78, 79 and 77) through the SSA compiler. On D, counted handler entries fell from 15,423,516 to 2,378,917. Without the counters, ten launches per configuration showed just 0.77% fewer retired instructions on D and 0.75% fewer on F. Median CPU fell 0.47% and 2.56% respectively. The prototype stayed out of main.

On the parent, three initialization helpers (`ibex_init_factory`, `init_nested` and `ibex_initialize_general`) accounted for about 18% of 36,432 RayTrace samples. On DeltaBlue, `ibex_try_field_read` alone accounted for 10.3% of 27,568 samples. The next experiment should measure whether compiled callers can keep object fields in registers across construction and reads. Count allocations, instructions and CPU for equal work. A lower handler count alone is a poor predictor of speed.

## Reusing verified edit distance rows on ARM64

On December 21, 2026, 1,024 of 8,799 MiniSearch execution samples on M6 E landed in the interpreter's edit distance helper. It kept verifying the same instructions and register numbers for successive rows. The ARM64 interpreter now remembers one successful layout until dispatch returns. Every row still checks the strings, writable buffer, live `Math.min` binding and remaining fuel. A different loop needs its own successful verification.

We compared release interpreters without JIT on M6 E and F. We rotated the launch order of the new binary, [its parent](https://github.com/expo/ibex/commit/530ecd6e7a8ca31d81bf4d8071cf65d8d69620d2) and the fixed baseline. The table shows median paired process CPU changes. Totals compare the sums in each round. The 95% intervals resample complete launch rotations 4,000 times within each host.

| Workload | Rounds per Mini | From `530ecd6e` | From `4e00e064` |
| --- | ---: | ---: | ---: |
| MiniSearch alone | 48 | −6.26% [−6.90, −5.87] | −37.71% [−38.04, −37.30] |
| All 13 applications | 30 | −0.79% [−0.89, −0.62] | −11.50% [−11.57, −11.41] |
| Exact shop page | 30 | −0.48% [−1.57, +0.24] | −4.94% [−6.20, −4.33] |
| Eight fixed V8-v7 workloads | 3 | −0.15% | −1.27% |

MiniSearch wall time fell 6.08% from the parent. Separate counter runs measured 7.75% fewer retired instructions than the parent and 40.24% fewer than the baseline. The fixed suite has just one rotation per host, too little to estimate uncertainty. DeltaBlue used 2.21% more CPU in that suite. In 16 extra pairs on each of D and F it used 1.92% more [+0.93, +2.72]. Splay was inconclusive at +0.11% [−0.39, +0.59].

A second version checked the loop address directly in the dispatcher. Over 36 more three-way rounds per Mini on D and F, MiniSearch used 6.00% less CPU with the version we kept and 5.73% less with the alternative, both against the parent. Across 18 additional DeltaBlue rounds per Mini, the changes were +0.47% [−0.39, +1.56] and +0.24% [−1.27, +1.17]. The alternative saved 0.49% on DeltaBlue relative to the version we kept. We chose the larger application gain and [recorded the possible cost](../issues/20261219-recover-fixed-workload-time-after-streamlining.md).

On E, 24 three-way rounds suggested small costs in the async streaming and protocol workloads. In 90 additional rounds on F, changes against the parent were +0.02% [−0.15, +0.35] and +0.04% [−0.15, +0.29] respectively. MiniSearch used 5.97% less CPU in that repeat.

### Timed execution against Bun and Node

We rotated all five engines on E and F. Entries are median guest milliseconds, per render for Exact after two warmup renders. The last column counts individual rounds where Ibex beat both peers.

| Workload | `4e00e064` | `530ecd6e` | New interpreter | [Bun 1.5.0](https://github.com/oven-sh/bun/releases/tag/bun-v1.5.0) | [Node 26.15.1](https://nodejs.org/dist/index.json) | Wins |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| MiniSearch | 36.529 | 23.323 | 22.041 | 14.635 | 20.242 | 1/100 |
| Exact shop, 8 renders | 0.1468 | 0.1309 | 0.1308 | 0.1828 | 0.2982 | 118/120 |
| Exact shop, 128 renders | 0.1593 | 0.1413 | 0.1429 | 0.1721 | 0.2434 | 69/80 |

MiniSearch still trailed both peers. The Exact shop page already led both on the parent. Neither batch length showed a clear change from the parent. These are macOS results. We cross-built the VM library for iOS and Android without the compiler, JIT, Node API or libuv. No phone was attached for this run.

The x86-64 JIT executable on 450b matched the parent byte for byte. Against the fixed JIT baseline, 24 application pairs gave −0.11% CPU [−0.62, +0.34] and six fixed suite pairs gave −0.51% [−0.85, +0.47]. On D the ARM64 JIT builds matched in loadable code and data after excluding the Mach-O UUID and link metadata. See `interpreterRowLayout` and `jitCostBreakdown` in the [raw measurements](results-js-engines-20261220.json) for hashes, fuel, answers, launch order and timings.

All 244 VM library tests passed, including a stepped fuel test alternating two loop sites. The focused test passed under GC stress. All three out-of-memory and fuel tests passed. Forty extra cases matched Bun and Node on output and the parent on output and fuel.

## Nested constructors on macOS ARM64

RayTrace creates a result object whose initializer creates a second object with three zero fields. If argument layouts for both arities have warmed up, the compact JIT call now checks both constructors, the live initializer methods and the field transitions before allocating either object. It checks room for all four guest frames and 128 nursery bytes together. A failed check resumes ordinary construction with the original callee and fuel. This works for any matching pair of forwarding constructors.

A separate instrumented run counted 5,952,704 successful pairs in 5,954,256 zero-argument probes on fixed RayTrace. The mutation test’s warmup took the fast path 22 times in 23 probes. All 36 extra cases agreed with Bun and Node on output and with the parent on fuel. The cases covered replaced constructors and methods, own `apply` properties, proxies and throwing accessors. On M6 E all 256 compiler tests, 300 VM tests and three out-of-memory and fuel tests passed. The new test compared outputs and pause boundaries at seven fuel settings and passed under GC stress. On 450b all 887 compiler tests, 294 VM tests and three out-of-memory and fuel tests passed.

### Fixed work and upstream scores

These measurements compare release builds on M6 D and F to [`c92fbc75`](https://github.com/expo/ibex/commit/c92fbc751fe371846531b65b0c2fa3ee5225bf71) and the original `4e00e064` baseline. We reused the JIT binaries from `530ecd6e` after verifying that the interpreter change left the executable code unchanged. The two Minis ran identical copies of the new binary. An independent build on E matched it byte for byte.

| Measure | Rounds per Mini | From parent | From fixed baseline |
| --- | ---: | ---: | ---: |
| RayTrace process CPU | 24 | −2.65% [−3.77, −0.40] | −14.62% [−15.48, −12.16] |
| DeltaBlue process CPU | 24 | −0.14% [−1.09, +1.22] | −39.40% [−40.01, −38.87] |
| Eight fixed workloads, total CPU | 9 | −0.99% [−1.64, +0.04] | −20.28% [−20.64, −19.41] |
| 13 applications, total CPU | 30 | −0.14% [−0.36, −0.08] | −0.35% [−0.53, −0.20] |
| Upstream RayTrace score, higher is better | 15 | +3.41% [+2.49, +3.82] | +16.88% [+14.20, +17.22] |

Each row reports median paired changes and 95% intervals from 4,000 resamples of complete launch rotations within each host. CPU totals compare the sum in each round. The first two rows come from a separate run of just those two workloads. In that run, RayTrace wall time changed by −2.50% [−3.88, +1.33] from the parent. Separate counter runs measured 3.48% fewer retired instructions on RayTrace.

The upstream harness ran only RayTrace, rotating all five engines. The new median score was **49,308**, against 47,470 for the parent, 42,142 for the baseline, 344,539 for [Bun 1.5.0](https://github.com/oven-sh/bun/releases/tag/bun-v1.5.0) and 249,080 for [Node 26.15.1](https://nodejs.org/dist/index.json). Ibex beat both in **0 of 30 rounds**.

### Why the argument layout check matters

The first version attempted this optimization on every zero-argument construction from the compact JIT entry. Fixed DeltaBlue made 1,254,276 unsuccessful attempts in an instrumented run. In 42 pairs per Mini on D and F, that version increased CPU time by 1.20% [+0.58, +2.02]. Both calls in the specialization require cached argument layouts, one for zero arguments and one for three. Testing for those layouts first eliminated every DeltaBlue probe while preserving all successful RayTrace pairs. DeltaBlue's instruction cost fell from +0.70% to +0.02%.

A separate three-way repeat on E measured −3.30% [−5.29, +1.54] CPU for DeltaBlue against the parent in 24 rounds. Across Prettier, React TSX, access logs and the position feed, total CPU changed by −1.49% [−4.00, +1.12] in 72 rounds on E.

### What the x86 backend can reuse

The x86-64 JIT executable on 450b and the ARM64 interpreter without JIT matched their respective parents byte for byte. Against the fixed JIT baseline on 450b, application CPU changed −0.16% [−0.85, +0.45] across 24 pairs. The eight fixed workloads together used 0.75% less CPU across six pairs.

On 450b we changed one runtime option at a time, then disabled both optimizations. Each of 16 rounds ran all four configurations on the same fixed RayTrace input. All answers and fuel charges matched.

| Change to the x86-64 JIT | CPU time relative to default |
| --- | ---: |
| Repeat the full forwarding checks on each call | +19.05% [+17.10, +19.75] |
| Repeat the common part of the parent and child property lookup | +8.76% [+4.68, +12.77] |
| Disable both optimizations | +22.36% [+18.58, +27.49] |

The x86 backend can keep a previously checked constructor identity and revalidate the live data slots. It can also keep the checked object that owns both constructors when no call, mutation or collection intervenes. The new ARM64 path still walks the property chain again. The 450b results justify testing this reuse on ARM64. The size of any ARM64 gain remains unknown.

See `armNestedForwarding` in the [raw measurements](results-js-engines-20261220.json) for the hashes, samples, fuel, answers and runtime flags.

## Inlining nested construction on macOS ARM64

RayTrace now uses **3.66% less CPU** than [`9fe40944`](https://github.com/expo/ibex/commit/9fe40944c82470d55ef06b4774b56f409c79b472) on fixed work. The previous change combined four guest calls in a C helper. The JIT now emits the checks and both allocations at the caller. It can share the module and epoch checks because no user code or collection can intervene. It still checks each live method, its `apply` property, both prototypes and the path to the child constructor. If anything changes, the helper can retry before either object is visible. See [LLP 0032.002 §2.4](../llp/0032.002-mixed-tier-call-contract-and-inline-pics.rfc.md).

| Measure | Rounds per Mini | From parent | From `4e00e064` |
| --- | ---: | ---: | ---: |
| RayTrace process CPU | 24 | −3.66% [−4.20, −3.27] | −17.50% [−17.65, −16.91] |
| DeltaBlue process CPU | 24 | −0.30% [−0.60, −0.09] | −39.71% [−40.06, −39.43] |
| Eight fixed workloads, total CPU | 9 | −1.22% [−1.56, −0.85] | −21.41% [−22.09, −20.48] |
| 13 applications, total CPU | 30 | +0.14% [+0.00, +0.20] | −0.01% [−0.07, +0.06] |
| Upstream RayTrace score, higher is better | 15 | +4.78% [+1.67, +13.61] | +22.30% [+18.09, +26.51] |

These are median paired changes on M6 D and F, with 95% intervals from 4,000 resamples of complete rotations within each host. Totals compare sums in each round. The first two rows use a separate two-workload run. Against the same executable with `IBEX_JIT_NO_ARM_NESTED=1`, RayTrace CPU changed by −3.63% [−3.77, −2.90]. Retired instructions fell 4.66% from the parent.

The upstream RayTrace harness rotated five engines. Median scores were 32,728.5 for this build, 32,507 for the parent, 27,634 for the baseline, 242,420 for [Bun 1.5.0](https://github.com/oven-sh/bun/releases/tag/bun-v1.5.0) and 164,315 for [Node 26.15.1](https://nodejs.org/dist/index.json). Ibex beat both in **0 of 30 rounds**. The one-minute load average on D ranged from 2.9 to 17.6. Paired score changes and ratios of pooled medians differ under this much variation. Use the fixed work to estimate CPU savings.

### Instruction counts explain part of the gap

The following values are millions of additional instructions per benchmark repetition. On F we ran all four engines with two repetition counts, holding setup and teardown fixed. We divided the difference in process instruction counts by the additional repetitions and took the median of four rotations. EarleyBoyer includes both subtests. This diagnostic includes any compilation or collection during the additional work.

| Workload | `4e00e064` | New JIT | Bun | Node |
| --- | ---: | ---: | ---: | ---: |
| Richards | 8.512 | 6.423 | 1.301 | 1.298 |
| DeltaBlue | 14.735 | 12.899 | 1.891 | 1.458 |
| RayTrace | 62.880 | 51.800 | 6.262 | 9.344 |
| EarleyBoyer | 270.960 | 228.625 | 58.599 | 54.283 |

RayTrace still executes about 8.3 times as many instructions as Bun and 5.5 times as many as Node. Even after removing the C call, each pair needs two method proofs, the child lookup and two heap objects. The [x86 comparison](#nested-constructors-on-macos-arm64) suggests testing reuse of a checked common owner across the two lookups. The instruction counts alone cannot attribute the gap to a particular check.

### Application risk and validation

The application suite showed no cumulative improvement. React DOM CPU rose +0.82% [+0.35, +1.11] from the parent. A three-way repeat with GraphQL and 96 rounds per Mini measured +1.33% [+0.73, +1.80] on React DOM. A second repeat matched the environment for both executables with and without the switch. Over 100 rounds per Mini the default comparison gave +0.09% [−2.50, +2.75], with opposite signs on D and F. The comparison with the switch set on both gave −1.27% [−4.71, +0.85]. Instruction counts changed by less than 0.05% on each Mini. The [possible regression](../issues/20261219-recover-fixed-workload-time-after-streamlining.md) remains open.

The interpreter and JIT matched on output and pause points at seven fuel budgets. Both Minis also passed 36 mutation cases against the parent, the interpreter, Bun and Node, including replaced methods, getters and proxies. On E all 256 compiler and 300 VM tests passed, including a separate focused run under GC stress. On 450b all 887 compiler and 294 VM tests passed. Both platforms passed the three allocation and fuel tests and Clippy. The 450b executable matched the parent byte for byte. Its cumulative CPU changes were +0.22% [−0.71, +0.39] on fixed V8 work and −0.09% [−0.58, +0.30] on applications.

See `armNestedInline` in the [raw measurements](results-js-engines-20261220.json) for the answers, fuel, hashes, launch order, control runs and individual results.

## Full comparison after inlining nested construction

On [`2978952a`](https://github.com/expo/ibex/commit/2978952a630e175dcd902f508cc5230817248941), Ibex led both peers by median on **3/8 V8-v7 workloads and 4/13 applications** with JIT on ARM64. On x86-64 the counts were **5/8 and 3/13**. The ARM64 interpreter led on **3/13 applications**.

Baseline is [`4e00e064`](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743). We checked [Bun 1.5.0](https://github.com/oven-sh/bun/releases/tag/bun-v1.5.0) and [Node 26.15.1](https://nodejs.org/dist/index.json) against their release listings. Each engine took each launch position once per four-round rotation. **Bold** marks a better Ibex median than both peers. Wins count rounds beating both peers on the same host. The overall score is separate from the eight workload counts.

The clearest new application lead since baseline was the ARM64 JIT position feed. Its paired execution time fell **22.77%** (95% interval 21.06% to 24.63% less time). Wins over both peers rose from **28 to 54 of 64** rounds. The ARM64 interpreter also moved ahead on Hono by median, but the paired interval against Bun included a tie. On 450b the lead on Exact shop and the loss on React TSX were both too close to call. The paired intervals compare each launch to the corresponding launch in the same round. The change between pooled medians can differ. The intervals use 4,000 resamples of complete rotations within each host.

### V8-v7 scores

Higher is better. The upstream suite ran four times per engine per host. We pooled M6 D and F for ARM64 and used 450b (R) for x86-64. The one-minute load averages at launch ranged widely (D 6.8–14.9, F 6.8–26.5, R 1.0–1.5). These scores describe those runs. Use the paired fixed-work measurements above for changes to the engine.

ARM64's median overall score was below baseline despite the fixed-work CPU gains. Splay led by median but won only three of eight rounds. On 450b, RegExp moved ahead of Bun and Node in all four rounds. Richards lost all four, trailing Bun by 3.7% in median score. The full suite and the isolated RayTrace score above measure different runs.

#### macOS ARM64 with JIT

| V8-v7 | Baseline | Ibex | Bun | Node | Wins / 8 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 11,242 | 15,232.5 | 74,385 | 67,490 | 0 |
| DeltaBlue | 13,094.5 | 13,739.5 | 110,533 | 169,073.5 | 0 |
| Crypto | 35,850 | 34,473.5 | 101,819 | 69,015.5 | 0 |
| RayTrace | 34,224 | 32,728 | 224,476 | 181,704 | 0 |
| EarleyBoyer | 27,209 | 22,459 | 129,775.5 | 145,000 | 0 |
| RegExp | 53,201.5 | **46,823.5** | 38,567.5 | 23,183.5 | 7 |
| Splay | 55,141 | **52,932.5** | 51,273.5 | 31,928 | 3 |
| NavierStokes | 84,324.5 | **83,658** | 61,746.5 | 68,304.5 | 5 |
| Score | 32,109.5 | 31,118 | 83,815 | 74,197 | 0 |

#### Linux x86-64 with JIT

| V8-v7 | Baseline | Ibex | Bun | Node | Wins / 4 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 46,470 | 46,222.5 | 47,982.5 | 38,366.5 | 0 |
| DeltaBlue | 97,910.5 | **98,367** | 65,397.5 | 90,968.5 | 4 |
| Crypto | 57,735 | **57,975.5** | 53,170.5 | 48,198 | 4 |
| RayTrace | 76,404 | 76,441 | 108,852 | 104,597 | 0 |
| EarleyBoyer | 55,494.5 | 56,116.5 | 72,777.5 | 71,749.5 | 0 |
| RegExp | 18,465.5 | **19,028** | 18,619 | 10,425.5 | 4 |
| Splay | 45,317.5 | **46,360.5** | 26,048.5 | 30,557.5 | 4 |
| NavierStokes | 69,194 | **69,045.5** | 42,993 | 48,232 | 4 |
| Score | 53,235 | **53,623** | 47,947.5 | 45,073.5 | 4 |

### Application execution times

Lower is better. Values are median milliseconds measured inside each application over 32 rounds per host and engine. The last three rows measure an average per iteration over eight iterations following two warmups. Ibex runs bytecode and the other engines load source. Startup-inclusive wall times, answer checks, hashes and paired ratios are in `dec21PeerCheck` in the [raw measurements](results-js-engines-20261220.json).

#### M6 D and F with JIT

| Application | Baseline | Ibex | Bun | Node | Wins / 64 |
| --- | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 8.725 | 8.337 | 6.705 | 13.365 | 20 |
| react-dom-ssr | 20.637 | 20.153 | 13.613 | 19.060 | 5 |
| edge-api-hono | 3.766 | **3.909** | 4.317 | 4.916 | 43 |
| graphql-engine | 27.723 | 27.606 | 22.547 | 23.994 | 13 |
| search-etl-minisearch | 24.057 | 23.932 | 22.563 | 30.175 | 23 |
| css-linter-postcss | 17.782 | 17.831 | 10.963 | 13.109 | 1 |
| prettier-format-js | 68.319 | 67.751 | 46.565 | 45.658 | 1 |
| async-sse-pipeline | 3.732 | 3.101 | 2.785 | 4.133 | 20 |
| protocols-msgpack-xml-csv | 33.854 | 34.970 | 19.483 | 24.767 | 3 |
| spatial-delaunay-rbush | 19.944 | 19.896 | 14.091 | 19.629 | 5 |
| exact3-shop-page | 0.1579 | **0.1798** | 0.2128 | 0.4305 | 44 |
| server-access-log | 0.4072 | **0.4031** | 0.4785 | 0.7881 | 52 |
| server-position-feed | 0.6049 | **0.4383** | 0.5230 | 0.9584 | 54 |

#### 450b with JIT

| Application | Baseline | Ibex | Bun | Node | Wins / 32 |
| --- | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 12.919 | 12.952 | 12.921 | 29.803 | 18 |
| react-dom-ssr | 42.559 | 42.916 | 30.972 | 39.416 | 0 |
| edge-api-hono | 11.179 | 11.259 | 9.465 | 13.609 | 2 |
| graphql-engine | 46.046 | **46.145** | 48.005 | 50.740 | 20 |
| search-etl-minisearch | 44.258 | 43.987 | 41.616 | 58.430 | 5 |
| css-linter-postcss | 30.399 | 30.404 | 22.328 | 30.692 | 0 |
| prettier-format-js | 119.393 | 119.103 | 101.407 | 99.802 | 0 |
| async-sse-pipeline | 8.050 | 7.933 | 5.920 | 9.216 | 1 |
| protocols-msgpack-xml-csv | 53.525 | 53.556 | 39.179 | 53.966 | 0 |
| spatial-delaunay-rbush | 26.775 | 26.898 | 21.870 | 34.721 | 0 |
| exact3-shop-page | 0.4687 | **0.4412** | 0.4549 | 0.7565 | 16 |
| server-access-log | 1.048 | **0.9786** | 1.189 | 1.974 | 31 |
| server-position-feed | 1.208 | 1.216 | 0.9964 | 1.748 | 0 |

#### M6 E without JIT

This build excludes the JIT. E ran the same interpreter as the parent because the latest change only affects the ARM64 JIT. Exact shop measures JavaScript data processing on a Mac. Phone performance remains unverified at this revision.

| Application | Baseline | Ibex | Bun | Node | Wins / 32 |
| --- | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 8.623 | 8.806 | 6.483 | 13.293 | 5 |
| react-dom-ssr | 22.077 | 19.585 | 13.699 | 18.250 | 1 |
| edge-api-hono | 4.433 | **4.054** | 4.264 | 4.855 | 18 |
| graphql-engine | 29.466 | 28.690 | 22.375 | 23.879 | 0 |
| search-etl-minisearch | 50.802 | 31.790 | 21.906 | 30.908 | 3 |
| css-linter-postcss | 19.955 | 17.567 | 10.245 | 11.264 | 0 |
| prettier-format-js | 73.701 | 67.032 | 42.741 | 43.385 | 0 |
| async-sse-pipeline | 3.842 | 3.699 | 2.934 | 4.180 | 3 |
| protocols-msgpack-xml-csv | 43.479 | 39.684 | 19.428 | 21.973 | 0 |
| spatial-delaunay-rbush | 31.775 | 31.766 | 12.143 | 15.169 | 0 |
| exact3-shop-page | 0.2045 | **0.1825** | 0.2119 | 0.3517 | 27 |
| server-access-log | 0.4378 | **0.4413** | 0.4717 | 0.7945 | 21 |
| server-position-feed | 0.7067 | 0.6938 | 0.5134 | 0.8914 | 5 |

## Packed field transfers on macOS ARM64

The ARM64 JIT now keeps a value packed when a field load feeds only the next store and its recovery map. The receiver must be an ordinary young object with a writable inline slot. Boxed doubles still go through the ordinary path because each slot needs its own mutable number box.

| CPU time, M6 D and F | Against parent `844eb663` | Against fixed `4e00e064` |
| --- | ---: | ---: |
| Richards, 48 paired rounds | −1.91% [−2.08, −1.81] | −28.08% [−28.31, −28.01] |
| Eight fixed workloads, 18 rounds | −0.38% [−0.57, −0.16] | −21.33% [−21.47, −21.02] |
| Thirteen applications, 60 rounds | −0.31% [−0.44, −0.23] | −0.36% [−0.46, −0.26] |

The table shows median paired changes and 95% intervals from 4,000 resamples of complete rotations within each host. Each suite uses the sum of CPU times per round. On Richards, enabling the path in the same binary saved 1.93% [1.67, 2.04] CPU time. Instructions fell 1.27% from the parent.

Upstream Richards scores rose 1.41% [0.96, 1.81] in paired comparisons. Median scores were 15,234.5 for the baseline, 20,953.5 for the parent, 21,274.5 for the new build, 103,182 for Bun 1.5.0 and 87,265 for Node 26.15.1. Ibex beat both in **0 of 30 rounds**.

NavierStokes used 0.46% more CPU than the parent. A repeat measured +0.32% [+0.25, +0.43] against the parent and +0.09% [−0.03, +0.20] against the same binary with `IBEX_JIT_NO_COMPRESSED_COPY=1`. Repeating React DOM, GraphQL and PostCSS together gave −0.03% [−0.12, +0.08] against that switch. The small application change cannot be attributed to this path from these measurements.

The x86-64 release binary on 450b was byte-identical to the parent. Repeating the suites gave +0.20% [−0.09, +0.59] on applications and −0.12% [−0.28, +0.39] on fixed work. All three Minis agreed with Bun and Node on 41 strict-mode mutation cases. Ibex also preserved fuel counts across the interpreter and three JIT thresholds. The compiler and VM suites passed on both architectures, with an additional GC stress run on ARM64. See `armFieldTransfers` in the [raw results](results-js-engines-20261220.json).

## Where the gap opens after warmup

On [`1e537837`](https://github.com/expo/ibex/commit/1e5378377c2afd5a5d5bf86262cc77d39df7568d), only MiniSearch and React TSX got faster with JIT among the five applications we repeated. Bun and Node improved more with repetition on every application. **Ibex led neither peer after warmup on any of the five.** These diagnostics leave the [single-run comparison](#full-comparison-after-inlining-nested-construction) unchanged.

Each cell gives **first call → warm time** in milliseconds. Lower is better. Each process called the application's original `benchRun()` nine times. Warm time is the median of calls seven through nine. The table gives medians across 12 rounds on each of M6 E and F. Each engine took each launch position three times per host. The last column reports median paired changes for the two Ibex builds. Negative means faster with JIT.

| Application | Ibex without JIT | Ibex with JIT | Bun 1.5.0 | Node 26.15.1 | Warm JIT change |
| --- | ---: | ---: | ---: | ---: | ---: |
| React TSX | 5.86 → 5.22 | 5.91 → 5.05 | 4.31 → 1.83 | 8.69 → 2.33 | −3.43% |
| Async SSE | 2.42 → 2.12 | 2.48 → 2.12 | 1.77 → 0.99 | 2.47 → 1.59 | −0.20% |
| MiniSearch | 21.18 → 20.53 | 16.64 → 15.21 | 14.00 → 7.46 | 18.80 → 11.87 | −25.83% |
| GraphQL | 19.24 → 18.26 | 19.90 → 18.47 | 13.59 → 4.55 | 14.17 → 6.02 | +1.24% |
| React DOM | 13.65 → 12.71 | 14.56 → 13.06 | 8.95 → 2.63 | 12.20 → 2.92 | +2.84% |

The async result was inconclusive [−0.36%, +0.28%]. GraphQL [+1.19%, +1.31%] and React DOM [+2.55%, +2.92%] were slower with JIT. Intervals use 4,000 resamples of complete launch rotations within each host. These are macOS results. They support keeping the lean interpreter for Exact while measuring each mobile target directly.

A separate eight-round comparison against [`4e00e064`](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743) put warm MiniSearch at 33.79 → 20.43 ms without JIT on E and 15.19 → 15.18 ms with JIT on F. On 450b, GraphQL narrowly led on the first call at 45.65 ms versus 45.73 for Bun and 51.13 for Node. Warm times were 42.10, 15.69 and 23.43 ms respectively. Spending a little less time compiling on the first call would leave most of this gap intact.

### How much work stays in the interpreter

Millions of handler entries per additional application call, measured separately. We subtracted the count from a one-call process from a nine-call process and divided by eight. Fused instructions may bypass handler labels. We measured CPU time separately. Checksums and Ibex fuel agreed for every input and repetition count.

| Application | M6 E without JIT | M6 F with JIT | 450b with JIT |
| --- | ---: | ---: | ---: |
| React TSX | 2.902 | 2.471 | 0.554 |
| Async SSE | 0.947 | 0.864 | 0.885 |
| MiniSearch | 11.335 | 5.901 | 1.485 |
| GraphQL | 10.039 | 9.427 | 4.095 |
| React DOM | 6.645 | 6.485 | 4.075 |

Disabling compiled loop regions with `IBEX_JIT_NO_REGIONS=1` increased total process CPU for the original five inputs by **4.90% on M6 D and 17.22% on 450b** over 16 paired rounds per host. GraphQL alone cost 1.61% more on D and 24.00% more on 450b. Both GraphQL's `visit` and `visitInParallel` still account for substantial interpreter work on ARM64. Together those two functions account for about 1.85 million of the 9.43 million entries per call there.

## Two costs in DeltaBlue

On M6 D, one DeltaBlue repetition took about **12.87 million additional instructions** against 1.89 million for Bun and 1.42 million for Node. The fixed baseline took 14.73 million. RayTrace still took 51.80 million against 6.28 million and 9.43 million respectively. These estimates use four rounds of the [two repetition counts](#instruction-counts-explain-part-of-the-gap).

On 450b we changed one JIT option at a time for fixed DeltaBlue. The CPU ratios below use one balanced eight-round rotation. The handler totals come from separate instrumented launches. The switches affect overlapping optimizations, so their costs cannot be added.

| Disabled on 450b | CPU relative to default | Interpreter handler entries |
| --- | ---: | ---: |
| Nothing | 1.00× | 3,125,255 |
| `IBEX_JIT_NO_LOOP_METHODS=1` | 5.26× | 53,296,689 |
| `IBEX_JIT_NO_DIRECT_METHOD=1` | 3.42× | 3,121,857 |
| `IBEX_JIT_NO_PARENT_PREFIX=1` | 1.90× | 3,125,255 |
| `IBEX_JIT_NO_INDEX_METHODS=1` | 1.61× | 3,130,899 |

**Getting the loop compiled.** Disabling loop method selection removed functions 83 and 85 from the x86-64 compilation trace. They then accounted for 45.89 million handler entries between them. The ARM64 JIT already compiled both. A prototype on D that added the x86-64 admission test for short loops with three observed zero-argument methods admitted no extra functions across four fixed workloads. Its total CPU change against the same executable with that test disabled was −0.01% [−0.18%, +0.25%]. We dropped the prototype.

**Handling calls inside compiled code.** Disabling the direct method paths on x86-64 more than tripled CPU time while dispatches stayed within 0.2%. On ARM64 the switches control different groups of optimizations. We ran a six-position rotation on each of D and F. The separate handler counts matched exactly between the two machines.

| Disabled on M6 | CPU relative to default | Interpreter handler entries |
| --- | ---: | ---: |
| Nothing | 1.00× | 63,949,864 |
| `IBEX_JIT_NO_ARM_CALL=1` | 2.76× | 434,051,251 |
| `IBEX_JIT_NO_ARM_READERS=1` | 1.30× | 159,002,083 |
| `IBEX_JIT_NO_ARM_METHOD_PIC=1` | 1.06× | 63,949,864 |
| `IBEX_JIT_NO_ARM_ENTRY=1` | 1.03× | 63,949,864 |

ARM64 already benefits from compiled field readers and compact calls. Its remaining dispatches cluster in different functions. In particular, `projectionTest` and `chainTest` together account for 19.14 million entries on ARM64. The x86-64 compiler handles both. The next experiment worth running is to reuse checked method targets across a loop on ARM64 and measure how often it still needs a guest frame or a helper. Keep checking prototype changes, exceptions, fuel and GC across calls. A decline in interpreter visits alone is insufficient evidence of a speedup.

The [raw results](results-js-engines-20261221.json) include source and binary hashes, launch order, individual calls, CPU and instruction samples, handler counts and the compilation traces summarized by function.

## Inlining array stack methods on macOS ARM64

The DeltaBlue experiment [above](#two-costs-in-deltablue) pointed to calls inside compiled loops. The ARM64 JIT can now inline a small method that pops an object from an array field or pushes an object and discards the return value. It checks the current prototype and native function before modifying the array. For short loops with incomplete call feedback, it can wait once before compiling. This also let DeltaBlue compile a comparison it previously missed.

### Where the calls went

Two instrumented builds counted calls reaching the compact C helper after resolving the JavaScript target. Both ran the same fixed input and spent 312,885,625 fuel units. The counts cover calls from compiled code. An inlined call still executes the required JavaScript operations.

| Callee on fixed DeltaBlue | Parent on F | New on E |
| --- | ---: | ---: |
| Pop wrapper | 2,907,823 | 181 |
| Direct push wrapper | 2,929,983 | 506,435 |
| Field comparison | 1,694,515 | 247 |
| Two-argument selection | 1,933,535 | 1,933,534 |
| All targets | 11,585,039 | 4,559,303 |

The two-argument selector now accounts for **42% of these remaining calls**. It calls a comparison method before returning one of its original arguments.

### Cost and upstream score

On D and F we ran 12 four-way rounds each for fixed DeltaBlue and RayTrace. Against [the parent](https://github.com/expo/ibex/commit/a9c662586ac9b1a5dd62c2e9cc7aad7accbdc3a2), median paired CPU time on DeltaBlue fell **7.39%** and wall time fell **7.37%**. The instruction count fell **7.43%** on separate launches. CPU time fell **7.58%** against the same executable with `IBEX_JIT_NO_ARM_STACK_METHODS=1`.

| CPU time, lower is better | Rounds per mini | Change from parent | Change from [fixed baseline](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743) |
| --- | ---: | ---: | ---: |
| DeltaBlue, focused run | 12 | −7.39% [−7.45, −7.32] | −44.47% [−44.58, −44.24] |
| RayTrace, focused run | 12 | −1.76% [−2.01, −1.46] | −19.12% [−19.44, −18.79] |
| All eight fixed V8-v7 inputs | 9 | −1.65% [−1.77, −1.24] | −22.80% [−24.55, −22.56] |
| All 13 applications | 36 | +0.43% [+0.36, +0.47] | +0.04% [−0.03, +0.12] |

Each full-suite round rotated three executables. Totals sum process CPU within the round. The 95% intervals resample complete launch rotations within each host 4,000 times.

The isolated upstream DeltaBlue score increased **4.10% [3.98, 4.66]** against the parent and **29.30% [28.77, 29.35]** against baseline. Higher scores are better. Each mini ran two five-position rotations.

| Fixed baseline | Parent | Ibex | Bun 1.5.0 | Node 26.15.1 | Ibex wins |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 16,787.5 | 20,645.5 | **21,581** | 170,512 | 228,705.5 | 0/20 |

### Checking costs outside DeltaBlue

On an earlier build RayTrace used 1.16% more CPU than the parent. We marked the two new compiler routines as cold and compared both builds directly on D and F. Across nine rounds per host this saved 2.47% on RayTrace. In the revised build the same-binary switch changed RayTrace CPU by −0.18% [−0.49, +0.09]. The RayTrace result appears sensitive to the build. The new inlining itself showed little effect on that workload.

The application regression [remains open](../issues/20261219-recover-fixed-workload-time-after-streamlining.md). The full-suite change for Exact shop was −0.44% [−0.71, −0.02]. On D and F, a separate 30-round comparison of seven affected apps gave +0.49% [+0.33, +0.57] against the parent. We repeated those seven apps for 48 rounds on E with and without the disable switch on both executables.

| Repeat CPU on E | Revised vs parent | Revised vs parent with both disabled | Enabled vs disabled in the revised binary |
| --- | ---: | ---: | ---: |
| Seven apps | +0.48% [−0.12, +1.62] | −0.07% [−0.64, +0.80] | +0.04% [−0.86, +1.37] |
| Exact shop | +0.12% [−0.49, +1.00] | −2.08% [−6.68, +0.36] | −0.36% [−2.82, +2.25] |

The [raw results](results-js-engines-20261221.json) under `armStackMethods` include all runs, the earlier build and the diagnostic counts. We measured the compact helper separately on the earlier build, before adding the compiler annotations.

The ARM64 build without JIT matched the parent byte for byte. The 450b x86-64 build had an identical machine code section. Its fixed V8 CPU change from baseline was −0.77% over four rounds, and the 13 applications measured +0.14% over 16 rounds. Neither result measures the new ARM64 code.

On D and F, 52 cases with changed methods, properties, argument types and array layouts matched both peers on output. The parent and new Ibex builds also agreed on fuel with JIT off, default settings and thresholds 4 and 8. The new unit test checked output and pause points at five budgets and confirmed emission of both operations. All 258 compiler and 300 VM tests on E and 887 compiler and 294 VM tests on 450b passed, along with Clippy and the three allocation and fuel tests on both hosts. The focused ARM64 test also passed under GC stress.


### Other experiments

- **Interpreter.** Exact shop made 19,042 eligible short Latin-1 concatenations with zero hits on the two cached keys. A 64-entry cache raised Exact CPU by 2.04% [+0.16, +4.90] over 48 pairs. Combining an indexed array read with its loop test also failed to improve four apps in 48 pairs. We dropped both changes.
- **Splay.** On E, replacing branches with conditional selection for two object layouts raised CPU by 3.58% [+2.97, +5.46] across 24 four-way rounds. Passing floating-point comparisons directly to branches changed CPU by −0.33% [−1.13, +0.45]. We dropped both changes.

### Comparing the JIT tiers

On 450b the x86-64 JIT can compile a whole function in the [baseline tier](../crates/ibex-ssa/src/driver_jit.rs) when the optimizing compiler declines it. ARM64 has support for compiling loop regions but lacks that general x86-64 fallback. In 195 separate React TSX launches of an instrumented parent on 450b, 2,368 of 12,876 timer samples (18.4%) fell in the baseline code for `renderTree`, `diffTrees`, `toHtml` and `createElement`. We sampled every 251 microseconds across the process lifetime.

We ran 20 four-way rounds on each of D, F and 450b. The first column compares the same JIT-capable release binary without and with `--jit`. The middle column disables compiled loop regions. The last column sets `IBEX_JIT_NO_BASELINE=1` relative to the run without regions. On x86-64 this also disables the baseline tier and related paths. On ARM64 the two settings disable the same loop regions. Positive values mean the disabled configuration took more CPU. The six apps are React TSX, React DOM, GraphQL, MiniSearch, Hono and Exact shop.

| Input | JIT off vs on | Regions off vs default | Baseline also off vs regions off |
| --- | ---: | ---: | ---: |
| M6 React TSX | +1.39% [+1.14, +1.55] | +1.98% [+1.86, +2.40] | −0.29% [−0.60, +0.19] |
| M6 GraphQL | +3.68% [+3.37, +3.91] | +1.18% [+1.08, +1.25] | −0.04% [−0.15, +0.03] |
| M6 Exact shop | −0.70% [−1.41, +0.52] | −0.25% [−0.48, +0.43] | +0.26% [−0.48, +0.99] |
| M6 all six apps | +23.97% [+23.86, +24.22] | +4.59% [+4.50, +4.74] | −0.04% [−0.19, +0.14] |
| 450b React TSX | +46.38% [+45.31, +48.18] | −0.06% [−3.11, +0.48] | +38.94% [+37.25, +39.97] |
| 450b GraphQL | +36.38% [+35.35, +36.63] | +23.98% [+22.79, +25.24] | +5.65% [+4.99, +5.78] |
| 450b Exact shop | +17.26% [+10.23, +18.58] | +1.46% [−2.29, +3.75] | −0.43% [−4.64, +4.74] |
| 450b all six apps | +59.13% [+58.87, +61.52] | +17.07% [+16.68, +17.76] | +12.63% [+12.08, +13.25] |

On M6, Exact shop showed no clear CPU difference with JIT disabled. This desktop comparison cannot settle the Android choice.

On 450b we also disabled the parent prefix along with loop regions. Disabling the baseline tier and remaining related paths then raised React TSX process CPU by **39.74%** [38.80, 45.32] across 20 additional rounds. This identifies a promising gap for ARM64. The x86 result cannot predict how much of that gain would transfer.

A separate 80-round four-way timing of React TSX on 450b gave median execution times of **12.956 ms** for Ibex, 12.895 for baseline, 13.044 for Bun and 29.756 for Node. Ibex led both peers in **46/80** rounds. Its paired difference from Bun was −0.37% [−2.12, +0.12], still too close to call. This run used high-resolution clocks for the timed section, the existing peer bundle and the corresponding TSX directly compiled for Ibex. The [raw data](results-js-engines-20261221.json) under `armStackMethods.tiers` includes the controls and sample counts.

## Choosing between two objects on ARM64

The macOS ARM64 JIT can now inline a method that calls a comparator on its receiver and returns one of its original arguments. It checks both method identities and both object layouts. Argument evaluation can replace the comparator, so the generated code reads the comparator after argument evaluation. A failed check leaves the ordinary call and its fuel accounting intact.

In separate instrumented launches on D, the two hot sites in DeltaBlue went from 1,933,534 calls through the compact helper to 235. Across all sites, calls through that helper went from 4,559,303 to 2,626,004. Both launches used 312,885,625 fuel.

On E, 16 four-way rounds measured the following changes on fixed DeltaBlue. Negative values mean less time. Intervals give the 95% limits from 4,000 resamples of complete launch rotations. The instruction counts come from four separate launches per executable.

| Comparison | Process CPU | Wall time | Retired instructions |
| --- | ---: | ---: | ---: |
| [Parent 85af0311](https://github.com/expo/ibex/commit/85af0311eb46bc2d3dd2660e252a901e1d2746aa) | −4.33% [−7.81, −2.36] | −4.32% [−7.17, −2.29] | −2.35% |
| Same build with `IBEX_JIT_NO_INLINE_CHOICE=1` | −5.28% [−5.92, −2.37] | −3.75% [−5.80, −2.36] | −2.35% |
| [Fixed baseline 4e00e064](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743) | −46.36% [−47.49, −45.93] | −45.86% [−47.65, −44.78] | −44.45% |

In ten rounds of the isolated upstream DeltaBlue benchmark on E, the median score rose 1.79% [1.25, 2.04] in paired comparisons with the parent and 31.03% [30.69, 31.38] against baseline. Higher scores are better. The two five-position rotations give limited evidence about variability across runs.

| Baseline | Parent | Ibex | Bun 1.5.0 | Node 26.15.1 | Ibex wins |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 17,061.5 | 22,024 | **22,374** | 171,606 | 219,941.5 | 0/10 |

### Full suites and repeats

Each round sums process CPU for all workloads in the suite. All three builds used JIT, identical fixed bytecode, expected outputs and fuel. E had the lowest load of the three minis during the final measurements.

| Host and suite | Rounds | vs parent | vs fixed baseline |
| --- | ---: | ---: | ---: |
| E, eight V8-v7 workloads | 9 | −0.44% [−0.64, +4.32] | −23.01% [−23.18, −17.92] |
| E, 13 applications | 36 | −0.17% [−0.50, +0.55] | −0.52% [−1.21, −0.14] |
| 450b, eight V8-v7 workloads | 6 | −0.99% [−1.05, −0.93] | −0.32% [−1.62, −0.28] |
| 450b, 13 applications | 24 | −0.24% [−0.34, +0.35] | −0.36% [−0.69, +0.08] |

RegExp on E rose 0.99% in the main run but changed by −0.17% [−0.72, +0.01] in 16 further pairs. On 450b the initial SSE increase of 3.15% fell to +0.44% [−0.89, +1.23] in 96 more pairs. Exact shop moved +0.27% [−1.69, +2.12] in those pairs and +0.30% [−0.45, +1.18] in 48 pairs on E.

The x86-64 compiler now shares the two method checks with ARM64. The x86-64 executable changed even though the emission strategy stayed the same. In 24 more pairs, RegExp used 4.04% less CPU and [Richards used 0.67% more](../issues/20261219-recover-fixed-workload-time-after-streamlining.md). We cannot attribute those differences to the new ARM64 code.

### What makes the x86-64 loop faster

On 450b, 16 eight-way rounds measured fixed DeltaBlue with each switch set separately on the same binary. A positive value means the switch made execution slower. Several switches also prevent dependent optimizations, so the effects overlap.

| Optimization disabled with `IBEX_JIT_NO_` | Median CPU change |
| --- | ---: |
| `INLINE_CHOICE_FAST` | +0.22% |
| `INLINE_CHOICE` | +326.89% |
| `SELECTED_STORES` | +209.68% |
| `RECORD_UPDATE` | +165.95% |
| `REPEAT_AFFINE` | +1.41% |
| `LIST_WALK` | +5.58% |
| `UPDATE_FILTER` | +116.71% |

The broad choice switch can change which callers compile. Disabling only the final comparison shortcut has little effect. The [x86-64 loop compiler](../crates/ibex-ssa/src/arch/x86_64_baseline/access/loop_methods/stores.rs) can keep the selected object, dependent reads and multiple updates together. The largest remaining opportunity indicated by these tests is to keep that work inside the ARM64 loop too. The switch results give no direct estimate of the gain on ARM64.

### Verification and rejected trials

The [raw results](results-js-engines-20261221.json) under `armChoice` include all final rounds, build hashes, helper counts, tests and four rejected trials. On D, 42 cases agreed with Node and Bun on output, including replaced methods, getters, proxies, exceptions and integer limits. Both Ibex builds agreed on fuel and answers with JIT off, default settings and thresholds 4 and 8. The unit test checked emission, identity and pause behavior. All 259 compiler and 300 VM tests on F and 887 compiler and 294 VM tests on 450b passed, along with Clippy, GC stress on the focused tests and three allocation and fuel tests on each host.

- On E without JIT, we trained Clang on 26 separate synthetic workloads. Frontend instrumentation increased total CPU across 13 apps by 15.43% and Exact shop by 9.73%. Instrumenting the intermediate representation and retaining the tail-call options still cost 0.66% [0.60, 0.77] across the suite and 0.87% [0.64, 1.29] on Exact. Each trial used 30 pairs.
- Combining iterator operations on F changed CPU across three apps by −0.03% [−0.28, +0.25] over 32 pairs. On 450b, letting more child calls use the compact helper changed React TSX CPU by −0.47% [−1.72, +1.04] over 93 rounds. Neither result justified keeping the code.

## Forwarding between field copies on macOS ARM64

In a profile of [e2165afa](https://github.com/expo/ibex/commit/e2165afa7e3379e275dcb5fce44e4f2a33cf29cc) on D, the function that runs a plan accounted for 16,648 of 107,975 samples on fixed DeltaBlue. Of these, 7,017 fell in the inner loop that copies fields. The profile used 44 fresh processes and a timer set to 251 microseconds. It includes startup and compilation.

When one row writes a small integer and the next reads the same field of that exact object, the ARM64 JIT can now keep the integer in a register. It compares the full headers, prototype, selector and source link before writing. It also bounds the chain by initialized length and available fuel. A failed check restarts at the first uncommitted row. See the [transfer loop](../crates/ibex-ssa/src/arch/aarch64/forward/transfer.rs).

### DeltaBlue measurements

Two M6 minis each ran 24 four-way rounds with identical fixed inputs, outputs and fuel. Intervals use 4,000 bootstrap samples of complete launch rotations within each host. Lower is better for all three columns. Six separate launches per executable on F supplied instruction counts.

| Comparison | CPU | Wall time | Retired instructions |
| --- | ---: | ---: | ---: |
| Parent | −2.08% [−3.29, −1.36] | −2.10% [−3.40, −0.26] | −3.81% |
| Same build with `IBEX_JIT_NO_COPY_CHAIN=1` | −3.22% [−4.37, −1.82] | −3.33% [−4.42, −1.86] | −3.80% |
| [Fixed baseline 4e00e064](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743) | −46.68% [−47.32, −46.47] | −46.47% [−47.44, −45.84] | −46.56% |

The one-minute load average on D exceeded 500 during the final run. We kept all rounds. The CPU change against the parent on D was −2.15% [−4.19, +0.43] and on E was −1.77% [−2.09, −1.36]. Before the load spike, an 18-round pilot on D using the same executable measured −2.74% [−4.45, −1.05].

On E, ten isolated upstream DeltaBlue rounds gave conflicting signals. The median of paired score changes was +1.58%, but the candidate's median score fell below the parent's. Ibex scores ranged from 12,510 to 21,019 as the machine shared other work. We cannot establish an upstream gain. Higher scores are better.

| Baseline | Parent | Ibex | Bun 1.5.0 | Node 26.15.1 | Ibex wins |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 11,405.5 | 14,625 | **14,265** | 110,212 | 146,434.5 | 0/10 |

### Checking the other workloads

The first full run on F showed **+2.08% [+1.43, +3.40]** in summed CPU for the eight fixed V8 workloads against the parent over nine rounds. All eight point estimates were positive, including DeltaBlue, but each individual interval included zero. The change against baseline was −20.73% [−23.73, −19.88]. In 12 more rounds on E the total went the other way, −1.29% [−2.84, 0.00] against the parent and −1.44% [−4.07, +1.85] against the same executable with forwarding disabled. In four further instruction counts on F, DeltaBlue fell 3.80% and the other seven workloads each changed by less than 0.05% from the parent. The full-suite timing change remains inconclusive.

Across 13 applications, 36 rounds on F measured +1.68% [−1.49, +3.98] against the parent and −0.59% [−3.39, +3.16] against baseline. In a separate 45-round run on E, the change was −0.35% [−0.65, +0.65] against the parent and −0.13% [−0.68, +0.18] against the disabled build. The initial Prettier and React TSX increases did not recur in that full repeat. A further 45 rounds on just those two inputs gave +0.10% [−0.66, +1.21] for Prettier and +0.56% [−1.87, +2.99] for React TSX against the parent.

On 450b the x86-64 build matched the parent byte for byte. Six rounds on the eight fixed workloads gave −0.43% from baseline and −0.79% between identical executables. The 13 applications measured −0.29% against baseline in 18 rounds. These small differences illustrate why we check build identity.

In ten isolated upstream Richards rounds on 450b, Ibex beat Node in all ten and Bun in three. The median scores were 46,346.5 for Ibex, 48,600.5 for Bun and 38,594 for Node. The fixed baseline scored 46,326.5 and `85af0311` scored 46,440. The gap to Bun is still 4.6% of Bun’s score.

### What to pursue next

On 450b, 16 eight-way rotations on fixed DeltaBlue measured +15.08% CPU with `IBEX_JIT_NO_BATCH_CHAIN=1`, +11.50% with `IBEX_JIT_NO_STABLE_SCAN=1` and +0.93% with `IBEX_JIT_NO_COPY_CHAIN=1`. The first two switches affect repeated passes over an entire stable set of objects. Their effects overlap. Together with the [record update measurements](#what-makes-the-x86-64-loop-faster), they suggest prioritizing the checks that let several operations stay in one compiled loop.

On E without JIT, trying a recent Map iterator position in the ordinary lookup helper cut MiniSearch instructions by 0.81% but changed CPU by −1.04% [−3.15, +7.38] across 54 pairs. The four-app total changed by −0.32% [−4.40, +1.86]. The prototype is excluded from this change.

The [raw results](results-js-engines-20261221.json) under `armCopyChain` include the profile counts, load-sensitive results and controls. On F, 55 strict-mode cases matched Node and Bun on output, including broken links, getters, frozen destinations, self-copies and proxy traps. Both Ibex builds matched on fuel and output with JIT off, default settings and thresholds 4 and 8. The unit test checked emission and pause behavior at 13 budgets. All 259 compiler and 300 VM tests on F and 887 compiler and 294 VM tests on 450b passed, as did Clippy, focused GC stress and three allocation and fuel tests on each host.

## Combining repeated copies on macOS ARM64

The [parent](https://github.com/expo/ibex/commit/60df2939d282ba856184474716da00950aaafbf6) accelerated one scan. This change lets the ARM64 JIT validate a chain once and combine whole iterations of the caller. In a chain, each copy reads the preceding destination, so every intermediate comparison succeeds. Only the last index of the group has to be written. The loop can still pause at the original fuel boundary. The x86-64 and ARM64 backends now share the checks that identify these loops and their nested methods.

### Upstream DeltaBlue

We kept the full script and selected DeltaBlue at the final suite invocation. Each Mini ran ten fresh rounds with five launch positions in rotation. Higher scores are better. The last two columns give the median paired score changes, which can differ from ratios of column medians.

| M6 | Baseline `4e00e064` | Parent `60df2939` | Candidate | Bun 1.5.0 | Node 26.15.1 | From parent | From baseline |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| E | 8,479.5 | 11,983.5 | 15,402.5 | 87,586.5 | 116,787.5 | +48.62% | +87.75% |
| F | 14,284.5 | 18,391 | 30,874 | 154,752.5 | 200,354 | +58.44% | +103.47% |

The candidate beat both older Ibex builds in every round. It never caught either peer. The one-minute load average ranged from 15.1 to 18.9 on E and 4.2 to 5.4 on F. E measured the build before the test extension and F measured the final build.

Another 15 rounds per Mini compared the parent, the candidate and the same executable with `IBEX_JIT_NO_BATCH_CHAIN=1`. The candidate won 30/30 against the parent and 29/30 against the disabled build. Its paired score changes were **+53.17% [+47.44, +61.55]** and **+59.10% [+48.06, +68.41]** respectively. Retired instructions per unit of fuel fell 29.65% against the parent. The timer lets the faster engine do more work. For a fixed amount of work we checked fuel and answers exactly.

### Why the fixed test gives a smaller gain

The compiler initially declined the caller. Forcing compilation exposed exits during setup, first on a literal string plus an integer and then on a function's own properties. The compiler can now use its existing string addition helper and leave a global's immediate member read generic. In a three-launch pilot, admission and setup changes alone shifted fixed DeltaBlue instructions by +0.01%. Combining passes cut them by 3.96%.

With only DeltaBlue loaded, the global selector sits in an inline slot. The previous ARM64 scan already optimized that layout. With the full script, the selector moves to overflow slot 22. The new path checks the capacity and the initialized length of the backing store. This lets the optimized loop run in either layout.

On D we replaced the timer with a fixed call count, keeping the original DeltaBlue code. We compared the entire script with just the harness and DeltaBlue declarations. Twelve rounds per layout and length rotated the candidate, parent, disabled build and baseline. The 320-call runs used the build before the test extension. The 3,200-call runs used the final ARM64 build. The table gives paired changes in process CPU and retired instructions. Lower is better. Intervals use 4,000 bootstrap resamples of complete rotations within each host.

| Declarations | Calls | CPU from parent | CPU from disabled | CPU from baseline | Instructions from parent |
| --- | ---: | ---: | ---: | ---: | ---: |
| All | 320 | −3.29% [−3.29, −2.68] | −1.90% [−4.18, −1.74] | −17.44% [−18.31, −16.38] | <0.01% |
| DeltaBlue | 320 | +0.32% [+0.25, +0.80] | +0.61% [+0.45, +1.12] | −43.53% [−43.63, −43.52] | <0.01% |
| All | 3,200 | −22.35% [−26.79, −17.83] | −25.23% [−27.57, −21.24] | −40.45% [−42.81, −32.60] | −25.10% |
| DeltaBlue | 3,200 | −6.33% [−7.03, −3.81] | −6.57% [−8.53, −4.88] | −49.22% [−50.27, −48.29] | −4.24% |

The shorter runs show little instruction change. The longer runs give the JIT time to compile the caller. With all declarations and 3,200 calls the final build spent exactly 417,183,269 ticks. The build before the test extension measured −23.68% CPU and −25.08% instructions against the parent in the same experiment. On 450b the x86-64 build already had this optimization. With all declarations and 3,200 calls, x86-64 used 13.63% less CPU with batching enabled than with it disabled.

The original fixed DeltaBlue input is unchanged. Across 20 rounds each on E and F, paired CPU moved **−1.63% [−4.63, +1.89]** from the parent and **−47.29% [−49.18, −46.77]** from the baseline. A 36-round repeat on E measured −3.77% [−7.16, −2.35] from the parent and −3.19% [−5.26, −0.63] from the disabled build. The six-launch instruction comparison on F measured −3.95% from the parent.

### Full fixed inputs and application checks

The table uses the final build. Each round sums process CPU for all workloads in that group. The raw results also include earlier builds and each workload separately.

| Host and group | Rounds | From parent | From baseline |
| --- | ---: | ---: | ---: |
| D, 13 applications | 30 | +0.30% [−1.63, +2.05] | −0.01% [−2.47, +3.02] |
| F, 8 fixed V8-v7 | 6 | −0.46% [−0.53, +0.80] | −22.93% [−23.68, −21.17] |
| 450b, 13 applications | 18 | +0.02% [−0.60, +0.81] | +0.11% [−0.12, +0.39] |
| 450b, 8 fixed V8-v7 | 6 | +0.10% [−0.15, +0.34] | +0.31% [+0.24, +0.39] |

Before the test extension, F showed increases of 4.07% for EarleyBoyer, 5.51% for RayTrace and 1.98% for GraphQL. A separate 21-round repeat for the two fixed workloads and 45 rounds for GraphQL measured −2.11%, +0.70% and +0.34%. All three intervals included zero. On 450b an initial +1.97% RayTrace change fell to +0.42% [−0.03, +0.96] over 32 more rounds.

In the final full runs GraphQL was 4.34% slower on D and Crypto was 1.92% slower on F. We repeated GraphQL 48 times and Crypto 18 times on each of D and F, rotating the parent, final build and disabled build. Against the parent, combined CPU changes were +0.86% [−1.89, +2.46] for GraphQL and +0.37% [−0.42, +0.83] for Crypto. Against the disabled build they were −0.60% [−1.93, +0.27] and +0.77% [−0.23, +2.01]. These repeats leave both regressions uncertain.

### Near wins and interpreter work

Before the JIT change, 48 high-resolution rounds per host put MiniSearch ahead of both peers 33 times on D and 33 times on F, but only 18 times on E. Hono won 34, 33 and 45 times respectively. React TSX won 18 on each. These comparisons describe a different set of runs from the full-suite census.

Two ARM64 interpreter experiments stayed out of this change. Chaining cached literal comparisons moved summed CPU on four applications by −0.52% [−1.49, +1.03] in 64 pairs. Combining a property cache entry's kind and slot checks increased 13-application CPU by 1.58% [+1.25, +2.00] in 36 pairs. The new optimization requires the macOS ARM64 JIT and gives no direct speedup to the JIT-free Exact builds.

The [raw results](results-js-engines-20261221.json) under `armRepeatedCopies` include all timing series, source and binary hashes and the 66 strict-mode mutation cases. Ibex matched Node and Bun on output, with identical Ibex fuel at default JIT settings, thresholds 4 and 8, and JIT off. A focused test checks inline and overflow selectors, an optional leading no-op and 12 fuel budgets. On ARM64, 260 compiler and 300 VM tests passed. On x86-64, 887 compiler and 294 VM tests passed. Both hosts passed Clippy, focused GC stress and three allocation and fuel tests.

## Full comparison after combining repeated copies

This measures [`e315dc41`](https://github.com/expo/ibex/commit/e315dc419e78850e1a6ae05f2beca826e71b4030) against [`4e00e064`](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743), [Bun 1.5.0](https://github.com/oven-sh/bun/releases/tag/bun-v1.5.0) and [Node 26.15.1](https://nodejs.org/dist/index.json). We checked for stable releases again on December 21. The newer Node 27 entries were alpha builds. The [raw observations](results-js-engines-20261221.json) under `afterRepeatedCopies` include hashes, per-host results, checks, launch order and timing.

**Leads over both peers** depend on the comparison. A better median can come from different rounds for each engine. A majority requires beating both in the same round more than half the time. The overall V8-v7 score is separate.

| Platform | V8-v7 by median | V8-v7 by majority | Apps by median | Apps by majority |
| --- | ---: | ---: | ---: | ---: |
| M6 D and F, JIT | 2/8 | 2/8 | 5/13 | 4/13 |
| 450b, JIT | 6/8 | 5/8 | 4/13 | 2/13 |
| M6 E, interpreter | unmeasured | unmeasured | 4/13 | 3/13 |

### Full upstream V8-v7

Higher scores are better. Each engine ran four times per host, once per launch position. **Bold** marks a better Ibex median than both peers. Wins count rounds ahead of both on the same host. The one-minute load average at launch ranged from 31.4 to 133.7 on D, 2.5 to 11.0 on F and 1.0 to 1.5 on 450b. We kept every round. These small samples and the difference in load between the Minis limit the precision of the comparison.

#### ARM64 scores on D and F

| V8-v7 | Baseline | Ibex | Bun | Node | Wins / 8 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 10,841.5 | 14,113.5 | 73,304.5 | 80,349 | 0 |
| DeltaBlue | 11,448 | 21,445 | 105,656.5 | 147,651.5 | 0 |
| Crypto | 31,599.5 | 34,667.5 | 99,268.5 | 60,678 | 0 |
| RayTrace | 31,228 | 34,432.5 | 229,841 | 173,897.5 | 0 |
| EarleyBoyer | 23,300.5 | 22,615 | 116,639.5 | 127,489 | 0 |
| RegExp | 43,979 | **43,363** | 32,733.5 | 22,853 | 7 |
| Splay | 49,884.5 | 43,976.5 | 45,246 | 35,350.5 | 1 |
| NavierStokes | 77,722.5 | **83,877** | 56,325 | 73,755.5 | 6 |
| Score | 29,447 | 32,785.5 | 79,863.5 | 69,901.5 | 0 |

The M6 median score rose **11.3%** from baseline. DeltaBlue rose **87.3%**, but Node still scored 6.9 times higher. The two Minis had different loads, so here are their individual medians.

| M6 and workload | Baseline | Ibex | Bun | Node | Wins / 4 |
| --- | ---: | ---: | ---: | ---: | ---: |
| D Richards | 7,462.5 | 10,281.5 | 61,727 | 75,449 | 0 |
| F Richards | 14,684 | 18,293.5 | 92,156 | 88,994.5 | 0 |
| D DeltaBlue | 8,037 | 15,878.5 | 81,183 | 87,837.5 | 0 |
| F DeltaBlue | 14,268 | 30,454 | 159,506.5 | 190,324 | 0 |
| D RayTrace | 29,659.5 | 30,270 | 209,380 | 113,107.5 | 0 |
| F RayTrace | 37,332 | 48,506 | 307,687.5 | 227,472.5 | 0 |
| D Splay | 31,810 | 33,655.5 | 37,331 | 23,911 | 0 |
| F Splay | 59,060.5 | 56,330.5 | 66,397 | 45,806 | 1 |
| D Score | 20,066 | 22,432 | 62,378.5 | 53,728.5 | 0 |
| F Score | 34,868.5 | 42,633 | 109,152.5 | 95,625 | 0 |

#### x86-64 scores on 450b

| V8-v7 | Baseline | Ibex | Bun | Node | Wins / 4 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 46,422 | **46,341** | 45,884 | 37,411.5 | 2 |
| DeltaBlue | 97,114.5 | **98,370.5** | 65,294.5 | 91,381.5 | 4 |
| Crypto | 58,225 | **58,179.5** | 53,733.5 | 47,974.5 | 4 |
| RayTrace | 76,478 | 76,700 | 108,963 | 102,932 | 0 |
| EarleyBoyer | 56,337.5 | 56,302.5 | 73,232.5 | 72,058 | 0 |
| RegExp | 18,484 | **19,002** | 18,492.5 | 10,439.5 | 4 |
| Splay | 45,172.5 | **46,499** | 25,881.5 | 17,453 | 4 |
| NavierStokes | 69,194 | **69,199** | 43,014.5 | 48,282 | 4 |
| Score | 53,052 | **53,510** | 47,688.5 | 42,488 | 4 |

On 450b the median overall score rose 0.9% from baseline and beat both peers in all four rounds. Richards was a narrow lead by median, with two wins in four rounds and a slightly lower score than baseline. RayTrace and EarleyBoyer lost every round.

### Applications on the same builds

Lower is better. Times are median milliseconds inside the application over 32 rounds per engine per host. The final three rows average eight iterations after two warmup runs. Ibex runs bytecode and the peers load source. We recorded total process wall time separately. Paired changes use 4,000 resamples of complete four-round rotations within each host.

#### ARM64 applications on D and F with JIT

| Application | Baseline | Ibex | Bun | Node | Wins / 64 |
| --- | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 7.500 | 8.049 | 6.751 | 13.393 | 16 |
| react-dom-ssr | 20.308 | 20.757 | 14.024 | 18.640 | 10 |
| edge-api-hono | 3.883 | **3.785** | 4.197 | 4.851 | 44 |
| graphql-engine | 27.954 | 27.748 | 23.547 | 25.555 | 9 |
| search-etl-minisearch | 24.322 | **24.183** | 24.201 | 31.231 | 28 |
| css-linter-postcss | 17.491 | 16.658 | 9.965 | 10.643 | 2 |
| prettier-format-js | 66.375 | 66.713 | 43.941 | 44.488 | 4 |
| async-sse-pipeline | 3.652 | 3.649 | 2.719 | 3.942 | 9 |
| protocols-msgpack-xml-csv | 34.461 | 33.007 | 17.809 | 23.723 | 3 |
| spatial-delaunay-rbush | 19.715 | 19.617 | 13.270 | 16.409 | 3 |
| exact3-shop-page | 0.1574 | **0.1975** | 0.2131 | 0.3587 | 41 |
| server-access-log | 0.3528 | **0.4264** | 0.4571 | 0.7510 | 46 |
| server-position-feed | 0.5888 | **0.4613** | 0.5029 | 0.8440 | 49 |

Position feed improved 22.03% against baseline by paired execution time. Wins rose from 24 to 49 of 64. MiniSearch's median beat Bun's by just 0.018 ms and Ibex won 28 of 64 rounds. The paired change against Bun was +2.27% [−6.15, +12.70]. Only Hono, Exact shop, access log and position feed had intervals entirely ahead of both peers.

#### x86-64 applications on 450b with JIT

| Application | Baseline | Ibex | Bun | Node | Wins / 32 |
| --- | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 13.169 | **12.875** | 13.035 | 29.812 | 21 |
| react-dom-ssr | 42.691 | 42.668 | 31.347 | 38.542 | 0 |
| edge-api-hono | 11.142 | 11.238 | 9.556 | 13.562 | 1 |
| graphql-engine | 45.875 | **46.065** | 46.607 | 50.759 | 16 |
| search-etl-minisearch | 44.125 | 44.212 | 42.293 | 57.006 | 10 |
| css-linter-postcss | 30.374 | 30.326 | 22.824 | 31.719 | 1 |
| prettier-format-js | 119.298 | 119.346 | 101.599 | 98.790 | 0 |
| async-sse-pipeline | 8.064 | 7.943 | 5.832 | 9.173 | 0 |
| protocols-msgpack-xml-csv | 53.395 | 53.291 | 39.733 | 53.235 | 0 |
| spatial-delaunay-rbush | 26.713 | 26.671 | 21.940 | 34.425 | 0 |
| exact3-shop-page | 0.4396 | **0.4381** | 0.4496 | 0.7483 | 14 |
| server-access-log | 1.049 | **0.9748** | 1.189 | 1.977 | 31 |
| server-position-feed | 1.213 | 1.213 | 0.9975 | 1.706 | 0 |

React TSX and access log led both peers on the paired intervals. The change for React TSX against Bun was −1.13% [−1.95, −0.81]. GraphQL and Exact shop were too close to call. The nearest remaining loss by median was MiniSearch, 4.54% behind Bun.

#### ARM64 applications on E without JIT

| Application | Baseline | Ibex | Bun | Node | Wins / 32 |
| --- | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 13.599 | 13.779 | 11.166 | 22.153 | 11 |
| react-dom-ssr | 28.627 | 29.292 | 25.583 | 30.192 | 10 |
| edge-api-hono | 6.487 | **5.749** | 5.962 | 7.850 | 18 |
| graphql-engine | 44.195 | **40.576** | 41.556 | 41.545 | 13 |
| search-etl-minisearch | 78.283 | 44.295 | 38.078 | 50.159 | 8 |
| css-linter-postcss | 28.074 | 24.678 | 20.538 | 22.035 | 7 |
| prettier-format-js | 105.245 | 97.783 | 83.936 | 76.834 | 3 |
| async-sse-pipeline | 5.661 | 4.845 | 4.140 | 6.388 | 13 |
| protocols-msgpack-xml-csv | 60.790 | 54.234 | 39.133 | 43.377 | 5 |
| spatial-delaunay-rbush | 45.630 | 46.025 | 20.794 | 28.691 | 1 |
| exact3-shop-page | 0.3663 | **0.3188** | 0.3260 | 0.5893 | 24 |
| server-access-log | 0.7248 | **0.5970** | 0.7091 | 1.177 | 21 |
| server-position-feed | 1.097 | 0.9765 | 0.8157 | 1.563 | 9 |

Exact shop was the only application whose paired intervals led both peers. The one-minute load average exceeded 90 during the run. The Exact workload measures JavaScript processing on a Mac. It does not establish phone performance.

### What compiling out the JIT changes

On M6 E, we separately ran the original fixed application inputs over 40 rounds with ten complete four-way rotations, with fresh processes and identical output and fuel per workload. The table gives changes in process CPU time relative to the build compiled without the JIT, including VM startup and any compilation. A positive change means more CPU. The final column compares retired instructions with JIT active against the interpreter build, using six separate launches per executable.

| Application | JIT compiled in but disabled | JIT active | Instructions with JIT active |
| --- | ---: | ---: | ---: |
| total | +12.54% [+10.69, +14.02] | −5.09% [−7.42, −2.46] | −5.91% |
| async-sse-pipeline | +19.69% [+15.24, +33.40] | +2.63% [+0.89, +9.52] | +2.78% |
| css-linter-postcss | +10.11% [+4.59, +15.84] | +4.97% [−0.53, +15.32] | +6.93% |
| edge-api-hono | +6.39% [+0.73, +13.48] | +9.95% [−0.52, +24.12] | +3.81% |
| exact3-shop-page | +6.19% [+1.29, +27.52] | +4.08% [−3.08, +12.98] | +8.58% |
| graphql-engine | +9.10% [+6.11, +11.94] | +5.81% [−0.65, +9.31] | +5.57% |
| prettier-format-js | +11.75% [+6.74, +15.14] | +6.12% [+3.30, +8.03] | +7.29% |
| protocols-msgpack-xml-csv | +12.00% [+7.43, +16.61] | −6.95% [−13.12, −1.14] | −7.48% |
| react-dom-ssr | +11.59% [+6.91, +20.34] | +2.50% [−8.71, +8.90] | +9.25% |
| react-tsx-native | +5.97% [−0.61, +10.14] | +7.70% [+2.80, +26.69] | +0.64% |
| search-etl-minisearch | +46.81% [+37.33, +56.22] | −18.37% [−21.52, −12.39] | −21.89% |
| server-access-log | +1.31% [−2.41, +9.15] | −5.81% [−14.38, −0.79] | −0.62% |
| server-position-feed | −4.55% [−8.58, +2.81] | −21.50% [−24.59, −18.73] | −24.21% |
| spatial-delaunay-rbush | +3.75% [−2.25, +6.63] | −32.93% [−34.72, −27.30] | −39.00% |

Against the no-JIT baseline, the current interpreter build used **11.60% less CPU** [9.72, 12.49] across these applications and retired 13.34% fewer instructions. MiniSearch CPU fell 36.09% and Exact shop CPU fell 11.48%. With the JIT compiled in but disabled, total CPU was 12.54% above the current interpreter build. With the JIT active it was 5.09% below. Spatial indexing, position feed and MiniSearch benefited most. React TSX and Prettier both used more CPU with JIT active. These measurements support continuing to compile out the JIT in Exact while testing on actual devices.

### Where the Richards implementations differ

On the fixed workload, 44.32% of 48,816 ARM64 samples were inside the compiled scheduler. Another 44.91% were in the four task methods. On 450b, 90.60% of 32,191 samples were inside the scheduler. We sampled an instrumented `e2165afa` over 32 launches on D and 55 on 450b. These percentages locate work. They do not measure an individual call's overhead.

On x86-64 at `60df2939`, disabling the path that passes a record between lists inside the compiled loop (`IBEX_JIT_NO_LEAF_TRANSFER`) raised CPU by 239.51% [238.87, 240.18] in 20 rounds. Disabling reuse of the lookup table cost 29.69%, and disabling reuse of the methods cost 27.84%. On ARM64 at `e315dc41`, disabling direct compiled entry increased retired instructions by 73.03% and disabling call forwarding increased them by 39.11%. These switches overlap, and the two architectures measure different quantities.

The next ARM64 experiment should try to keep the scheduler, task selection and record transfer in one compiled loop. The comparison needs to check both time and instruction counts, including cases where a changed method, an alias or a fuel boundary forces ordinary execution.

## Forwarded indexed updates on macOS ARM64

[The scheduler change](https://github.com/expo/ibex/commit/c14c1d19e5686ccfacd24b735a19b8546ab3d291) keeps three nested calls inside an already active wrapper. The compiler checks both branches of a bit test, the selected array element and the live methods before it writes anything. A failed check enters the original wrapper. The first prototype missed the opportunity because an unrelated bytecode instruction on the zero-counter path had lost its specialization. The two backends now share the proof that checks each instruction reached by either optimized path.

### Fixed work

Negative values mean less process CPU. The parent is `7cb6346e` and the baseline is `4e00e064`. We rotated the three builds through one executable path on each host. Each complete round ran identical bytecode and verified the result and fuel. Suite rows sum CPU within each round before comparing builds. The table gives median paired changes and 95% intervals from 4,000 resamples of complete rotations within each host. These intervals describe variation during the run. They exclude differences from rebuilding or relocating an executable.

| Workload | Rounds per host | From parent | From baseline |
|---|---:|---:|---:|
| M6 D and F, Richards | 12 | **−7.56%** [−8.68, −7.33] | **−35.07%** [−36.67, −33.99] |
| M6 D and F, eight V8-v7 workloads | 12 | −1.06% [−2.20, −0.19] | −24.59% [−25.03, −24.37] |
| M6 D and F, 13 applications | 24 | −0.12% [−0.58, +0.39] | −0.15% [−0.42, +0.26] |
| 450b, eight V8-v7 workloads | 12 | +0.04% [−0.16, +0.78] | −0.78% [−1.11, +0.10] |
| 450b, 13 applications | 24 | +0.04% [−0.08, +0.30] | +0.24% [−0.36, +0.84] |

Richards used 7.36% less CPU on D and 7.59% less on F. In a separate four-way comparison on D, the landed build used 8.41% less CPU than the same build with `IBEX_JIT_NO_INDEXED_SELECT=1`. Its instruction count fell 6.62% from the parent and returned within 0.02% with the optimization off. The earlier pilot has identical ARM64 machine code. Its 77 mutation cases agreed with the parent on output and fuel across four JIT settings, and with Bun and Node on output. The release suites passed on both hosts, including the new fuel and fallback test on D, forced collection, out-of-memory and fuel tests, and Clippy.

### Isolated upstream scores

Higher scores are better. Each host ran 15 five-engine rotations of Richards, keeping only that suite in the upstream registration and retaining the scoring and warm-up. All three Ibex builds used the same executable path. The table reports medians and counts the rounds when the new build beat both peers.

| Host | Baseline | Parent | New | Bun 1.5.0 | Node 26.15.1 | Wins |
|---|---:|---:|---:|---:|---:|---:|
| M6 F | 14,266 | 19,028 | 19,815 | 94,521 | 76,182 | 0/15 |
| 450b | 46,337 | 46,207 | 46,401 | 46,083 | 38,048 | 8/15 |

On F the median paired score change was +4.91% [+3.41, +9.40] from the parent and +48.88% [+42.67, +49.96] from the fixed baseline. The new build beat the parent in 12 of 15 rounds and lost to both peers in all 15. The earlier 20-round pilot improved by 9.81% from the parent and the first ten-round repeat improved by 8.49%. Load varied substantially, so the fixed-input measurements and instruction counts carry more weight. On 450b, the new median narrowly exceeded Bun’s, with eight wins in 15 rounds. The paired change from the parent was +0.44% [−0.45, +0.99]. The x86-64 result is too close to count as a reliable win.

Splay on ARM64 remains behind Node. The fixed workload changed by +0.08% on D and −0.54% on F. In a separate ten-round upstream run on D, the score fell 6.55% from the parent. A 15-round run on E found −1.41% [−1.67, +11.14]. Both minis were under varying load. We have no consistent Splay improvement. The largest remaining Richards opportunity is the record transfer between lists that x86-64 already handles inside the scheduler.

### Launch controls and interpreter decision

On 450b, RegExp used 2.33% more CPU and MiniSearch used 2.04% more in the shared-path suite. Two byte-identical copies of the new binary produced different timings. Over 24 rounds on RegExp, one was 2.39% slower than the parent and the other 0.44% faster, even when both were hard-linked to the very same path before launch. The corresponding MiniSearch changes over 72 rounds were +1.34% and −0.16%.

We then wrote a fresh copy at the same path for each launch before starting the timer. The two identical builds measured −0.56% [−0.72, −0.35] and −0.51% [−0.94, −0.42] relative to the parent on RegExp, and −0.29% [−0.78, +0.23] and +0.02% [−0.20, +0.18] on MiniSearch. The repeat removed the apparent regressions. The measurements do not identify the cause. Compare fresh copies as well as persistent executables before attributing changes of this size to the compiler.

The no-JIT experiment grouped arithmetic with typed array reads on M6 E. Across 36 application rounds, spatial indexing used 2.57% less CPU while Prettier, the protocols workload and React DOM each rose about 1%. A second set of 36 rounds under variable load showed a 2.34% aggregate gain. A further 60 rounds gave −2.64% for spatial indexing but +0.06% [−0.38, +0.84] in aggregate. The experiment remains outside main. This JIT change does not affect Exact’s interpreter-only builds.

The [raw results](results-js-engines-20261221.json) under `armIndexedReturn` include binary and input hashes, test counts, mutation scripts, counter runs, every timed rotation and the scripts used for both launch methods. A 96-round follow-up on D found no consistent slowdown for React TSX or async SSE. The main fixed runs using a single path use suffix 805, the upstream repeats use 806 and the fresh copies use 807.

## Forwarding a pending value through three calls on macOS ARM64

[The change](https://github.com/expo/ibex/commit/edf152aff374cb71afeb6f6d1a48c05b98f6cafb) lets a child method save its object argument, update a counter and perform a bitwise operation on a field the caller is about to write. Both backends now share the bytecode checks. ARM64 checks the exact receiver before using the pending integer. It keeps the wrapper frame available until all three nested calls can finish without a callback, collection or pause.

**Richards improved on both minis.** M6 D used 4.98% less CPU [4.62, 5.25] over 32 fixed-work rounds against [the parent](https://github.com/expo/ibex/commit/b4f09c2d9aa1111c14346b2c3fbdd1a8ff17b927), 4.89% less [4.60, 5.11] against the same executable with `IBEX_JIT_NO_PENDING_LEAVES=1`, and 37.15% less [37.00, 37.37] against [the original baseline](https://github.com/expo/ibex/commit/4e00e064). Four separate counter runs showed 5.07% fewer retired instructions on D and 5.10% fewer on F against the parent.

We also selected Richards alone in the upstream V8-v7 harness, preserving its warm-up and scoring. Higher scores are better. Each mini ran 15 matched rounds, rotating five engines.

| M6 | Baseline | Parent | New | Bun 1.5.0 | Node 26.15.1 | New beats parent |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| D | 14,954 | 23,013 | 24,327 | 102,517 | 84,375 | 12/15 |
| F | 14,717 | 23,617 | 23,109 | 99,290 | 82,981 | 13/15 |

Paired scores rose **4.99%** [4.53, 5.69] against the parent and **62.18%** [60.66, 64.23] against baseline. F's standalone medians reverse the paired result. The host varied enough that a ratio of two independent medians is misleading. Ibex lost all 30 rounds to both peers. Node still scored about 3.5 times as high and Bun about 4.2 times as high.

### Full-suite checks

For each round, sum process CPU across all inputs before taking the paired ratio. Each host ran 12 rounds of the eight fixed V8-v7 inputs and 30 rounds of the 13 applications. Values are median percentage changes with 95% intervals from 4,000 resamples of complete rotations within each host. Negative values mean lower CPU use. Every launch checked the output and fuel against the same fixed input.

| Host and suite | Change from parent | Cumulative change from baseline |
| --- | ---: | ---: |
| M6 D and F, V8-v7 | −0.23% [−0.67, +0.67] | −25.14% [−26.88, −24.17] |
| M6 D and F, applications | −0.18% [−1.19, +0.87] | −0.04% [−1.99, +0.61] |
| 450b, V8-v7 | +0.34% [−0.47, +1.47] | +0.27% [−0.49, +2.23] |
| 450b, applications | +0.02% [−0.67, +0.38] | +0.02% [−0.37, +0.57] |

The full-suite run raised concerns about Exact shop (+3.55%), protocols (+1.77%) and EarleyBoyer (+0.93%). Longer repeats on both minis did not reproduce the slowdowns. Exact shop moved −0.05% [−0.57, +1.37] in 144 rounds per host. A four-way comparison including the disabled path measured protocols at −0.17% [−0.58, +0.10] over 72 rounds and EarleyBoyer at +0.08% [−0.23, +0.40] over 36 rounds against the parent.

On M6 E, entering capture loads directly increased no-JIT application CPU by 1.84%. Reading JSON rows through checked inline spans reduced position feed CPU by 0.92% but moved the three-app total by just −0.08%. Combining a missing-key record constructor with faster field reads saved 2.09% on GraphQL while costing 1.34% on React SSR and 0.38% across all 13 applications. All three experiments stayed out of main.

The ARM64 and x86-64 release tests passed, including focused GC stress, fuel and allocation tests and Clippy. All 75 mutation cases matched Bun and Node. The parent and new Ibex builds also agreed on fuel with JIT disabled and at three JIT settings. The [raw measurements](./results-js-engines-20261221.json) are under `armPendingCall`.

## Record arithmetic and typed array reads on ARM64

[This change](https://github.com/expo/ibex/commit/f14b839ec53548db005c3f6afbf15c5d2f3fd5e0) combines two independent improvements. The ARM64 interpreter can continue from a saved native square through arithmetic and a checked typed array read. It writes each result before checking the next instruction. The macOS JIT can inline a compiled two-argument function that constructs a record from three numeric expressions.

We compared against [the parent](https://github.com/expo/ibex/commit/e574077bd0d62d76bba4101c1b946c4eccc03b31) and [the same fixed baseline](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743). We checked output and fuel on every fixed input and summed process CPU across all inputs before pairing each round. The tables show median paired changes and 95% intervals from 4,000 resamples of complete launch rotations within each host. Negative values mean lower CPU use.

| Suite | Rounds | From parent | From baseline |
| --- | ---: | ---: | ---: |
| M6 D and F, JIT, eight V8-v7 inputs | 9 + 6 | −1.13% [−4.52, +0.52] | −26.71% [−28.71, −23.68] |
| M6 D and F, JIT, 13 applications | 24 + 24 | −0.17% [−1.68, +0.35] | −0.63% [−2.05, +0.42] |
| M6 E, interpreter, 13 applications | 36 | −0.48% [−1.10, +0.81] | −11.46% [−11.90, −11.19] |
| 450b, JIT, eight V8-v7 inputs | 6 | −0.44% [−0.55, −0.34] | +0.27% [+0.25, +0.45] |
| 450b, JIT, 13 applications | 24 | −0.05% [−0.47, +0.14] | +0.21% [−0.42, +0.40] |

The incremental suite results give little evidence of a broad improvement. The x86-64 machine code in the executable's `.text` section was identical to the parent. There were only two complete rotations on 450b for V8-v7, so even the narrow interval there can reflect systematic timing variation.

### What changed without JIT

On M6 E, spatial indexing used **2.03% less CPU** [0.89, 3.99] than the parent during the application suite. Two earlier runs with the same executable saved 3.06% and 4.22%. A further 90 rounds alongside Exact shop saved 5.56% [3.09, 9.15]. Two instruction counts showed 4.16% and 4.14% less work.

Exact shop initially used 9.05% more CPU [1.62, 14.48]. In 360 extra rounds the change was −0.10% [−2.23, +1.50] against the parent and +0.49% [−1.03, +2.22] against a duplicate of the new binary. The 90-round repeat measured +0.67% [−3.05, +4.87]. The initial slowdown did not reproduce.

M6 F also ran 36 rounds of three applications with high-resolution timers inside the program. These are median milliseconds. The last column counts individual rounds won against both peers.

| Application | Ibex without JIT | Ibex with JIT | Bun 1.5.0 | Node 26.15.1 | Wins without / with JIT |
| --- | ---: | ---: | ---: | ---: | ---: |
| Exact shop | 0.1639 | 0.2002 | 0.2139 | 0.3416 | 30 / 27 |
| MiniSearch | 32.060 | 25.146 | 23.315 | 33.892 | 1 / 16 |
| Spatial indexing | 31.107 | 20.494 | 13.019 | 16.771 | 0 / 1 |

The paired Exact shop change from disabling JIT was −6.13% [−17.30, +0.20]. The page takes a fraction of a millisecond here. MiniSearch and spatial indexing took 24.05% and 53.67% longer without JIT. These macOS measurements cannot settle the Android choice. We have no device timings for this change.

MiniSearch is close to a lead with JIT. Paired time was 6.21% higher than Bun [−3.34, +7.58]. Excluding function 17 from compilation raised process CPU by 84% on F and 85% on 450b. That includes all downstream effects of the compilation decision. It identifies which code to study, without estimating how much faster it could get.

### Why the RayTrace gap persists

Four functions changed on RayTrace. Generated code grew from 172,348 to 177,900 bytes. The new path avoids calling back into the arithmetic function, but still verifies the constructor and prototype and allocates a record with three number boxes. Retired instructions fell 2.82% on D and 2.81% on F.

The full suite showed 4.88% less RayTrace CPU. In 56 focused rounds at ordinary priority, CPU changed by −1.23% [−4.23, +1.67] from the parent and −19.58% [−21.42, −17.70] from baseline. In 72 separate rounds at background priority (`taskpolicy -b`) it fell 3.64% [3.04, 4.30] from the parent and 3.22% [2.60, 5.10] against the same binary with the new path disabled. Those results depend on scheduling.

The isolated upstream harness kept its own warm-up and scoring. Higher scores are better. Each machine ran 15 rounds.

| Host | Baseline | Parent | New | Bun 1.5.0 | Node 26.15.1 |
| --- | ---: | ---: | ---: | ---: | ---: |
| M6 D | 26,217 | 32,708 | 34,523 | 208,751 | 171,381 |
| M6 F | 18,058 | 23,508 | 23,139 | 164,648 | 119,508 |
| 450b | 79,993 | 78,661 | 79,845 | 114,698 | 105,596 |

On ARM64 the paired score changed by −0.16% [−1.54, +1.32] from the parent and +22.96% [+20.22, +28.99] from baseline. Bun still scores **6.6×** as high and Node **4.9×** as high. Ibex lost every round to both peers on all three hosts.

Excluding the subtraction function from compilation raised fixed RayTrace CPU by 230% on 450b and 21% on F. Excluding the intersection function raised it by 192% and 21% respectively. The x86-64 compiler gets considerably more out of those calls. The next question is whether ARM64 can keep intermediate fields in registers across several calls and avoid materializing temporary objects.

### Regression checks

DeltaBlue used 3.40% more CPU in the short suite. Across 84 extra rounds its change was +0.49% [−0.10, +0.97] against the parent and +0.58% [−0.10, +1.32] against the disabled path. All 16 generated DeltaBlue functions matched the parent byte for byte. Richards and EarleyBoyer also matched. Disabling the change reproduced the parent's RayTrace machine code.

Both ARM64 builds reproduced the timed executable hashes. ARM64 and x86-64 release tests, GC stress, stepped fuel, allocation tests and Clippy passed. All 152 mutation cases agreed with Bun and Node, and Ibex preserved fuel. [Raw measurements](./results-js-engines-20261221.json) are under `armRecordArithmetic`.

## Comparing both ARM64 builds in the same rounds

We measured [`f14b839e`](https://github.com/expo/ibex/commit/f14b839ec53548db005c3f6afbf15c5d2f3fd5e0) against [the fixed baseline](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743) with and without JIT on each M6. All three minis ran both revisions and both configurations alongside [Bun 1.5.0](https://github.com/oven-sh/bun/releases/tag/bun-v1.5.0) and [Node 26.15.1](https://nodejs.org/dist/index.json). We checked both release lists on December 21. On 450b we used the JIT builds and both peers.

| Platform | V8 median | V8 majority | App median | App majority |
| --- | ---: | ---: | ---: | ---: |
| M6 with JIT | 3/8 | 3/8 | 5/13 | 4/13 |
| M6 without JIT | 0/8 | 0/8 | 5/13 | 3/13 |
| 450b with JIT | 6/8 | 5/8 | 3/13 | 3/13 |

A median lead compares the three engine medians. A majority requires beating both peers in the same round more than half the time. The counts exclude the overall score and application sum. Each mini ran six full V8-v7 rounds and 24 application rounds. On 450b the counts were eight and 32. We rotated the launch order, started a fresh process for every measurement and retained every round.

| Host | Load | V8 JIT | V8 no JIT | Apps JIT | Apps no JIT | JIT app sum vs baseline | JIT score vs baseline |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| D | 5.5–17.2 | 3 | 0 | 7 | 5 | −0.15% | +33.72% |
| E | 3.0–519.4 | 1 | 0 | 6 | 5 | +3.04% | +11.01% |
| F | 4.4–41.9 | 3 | 0 | 4 | 3 | +0.22% | +35.67% |
| R | 1.1–1.4 | 6 | — | 3 | — | +0.03% | −0.28% |

The host table counts median leads. Load is the range of one-minute load averages at V8-v7 launch. One complete rotation per mini limits confidence in the score differences. An engine can win by pooled median and lose on an individual host.

### V8-v7 on the three minis

The complete upstream harness controls warm-up and scoring. Higher scores are better. Bold numbers lead both peers by median. The final two columns show median paired changes in score. The last column uses the JIT build at `4e00e064` as its reference.

| V8-v7 score | Ibex JIT | No JIT | Bun | Node | JIT wins | No JIT wins | No JIT vs JIT | JIT vs baseline |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Richards | 16,803.5 | 3,511 | 71,345.5 | 73,311.5 | 0/18 | 0/18 | −80.72% | +74.37% |
| DeltaBlue | 21,465 | 4,332 | 107,309.5 | 161,979 | 0/18 | 0/18 | −83.19% | +102.04% |
| Crypto | 33,633.5 | 2,939.5 | 94,325 | 68,406.5 | 0/18 | 0/18 | −91.88% | +6.22% |
| RayTrace | 34,505.5 | 9,664 | 201,018 | 161,761.5 | 0/18 | 0/18 | −75.35% | +28.65% |
| EarleyBoyer | 21,167 | 15,069 | 107,278 | 125,784.5 | 0/18 | 0/18 | −34.45% | −1.46% |
| RegExp | **41,272** | 7,607.5 | 30,366 | 21,205 | 15/18 | 0/18 | −82.97% | 0.00% |
| Splay | **48,870** | 19,908.5 | 43,049.5 | 39,963.5 | 10/18 | 0/18 | −63.91% | −5.43% |
| NavierStokes | **76,535** | 5,062.5 | 52,682 | 61,261 | 14/18 | 0/18 | −93.39% | −1.72% |
| Score | 30,987.5 | 6,738 | 71,256.5 | 77,789 | 0/18 | 0/18 | −80.96% | +23.27% |

Ibex's paired overall score increased **23.27%** from baseline. DeltaBlue more than doubled, yet Node scored 7.1 times as high in paired rounds. Bun scored 6.1 times as high on RayTrace. All five trailing workloads lost every round. The interpreter scored 8.48% above its own baseline overall and trailed both peers on every workload.

E's load spiked during the last round. Excluding E changes the JIT score increase to 35.67%. Splay falls from 10/18 wins to 6/12, and its score was below the baseline on every mini. The pooled Splay lead is too small to call a durable win. The [fixed-work CPU measurements](#record-arithmetic-and-typed-array-reads-on-arm64) are a better guide to cumulative improvements within Ibex.

### Applications on the three minis

Lower times are better. Each application had one untimed launch per engine on each host. We used high-resolution clocks inside the timed section and checked the result against the fixed reference. Ibex also had to preserve fuel between builds. As in the previous comparison, Ibex compiles the original TSX and the peers use the bundle. The sum adds the 13 times in each round before comparison.

| Application (ms) | Ibex JIT | No JIT | Bun | Node | JIT wins | No JIT wins | No JIT vs JIT | JIT vs baseline |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 8.089 | 8.229 | 7.110 | 17.838 | 15/72 | 14/72 | −1.19% | −2.19% |
| react-dom-ssr | 21.248 | 19.428 | 16.655 | 22.780 | 11/72 | 15/72 | −7.53% | +1.06% |
| edge-api-hono | **3.702** | **2.999** | 4.538 | 5.219 | 51/72 | 57/72 | −5.33% | +0.30% |
| graphql-engine | 28.562 | **26.921** | 28.242 | 31.694 | 20/72 | 25/72 | −4.14% | −0.28% |
| search-etl-minisearch | **25.164** | 31.240 | 27.445 | 40.010 | 28/72 | 16/72 | +27.56% | −0.76% |
| css-linter-postcss | 17.174 | 18.031 | 14.823 | 15.297 | 12/72 | 10/72 | −5.17% | +0.07% |
| prettier-format-js | 73.817 | 69.461 | 54.299 | 56.675 | 5/72 | 6/72 | −4.40% | +1.20% |
| async-sse-pipeline | 3.320 | **2.942** | 2.979 | 4.451 | 15/72 | 20/72 | −2.22% | +1.62% |
| protocols-msgpack-xml-csv | 33.737 | 42.839 | 20.873 | 27.575 | 7/72 | 3/72 | +13.45% | +0.01% |
| spatial-delaunay-rbush | 20.616 | 33.483 | 14.337 | 22.617 | 9/72 | 2/72 | +57.48% | +0.42% |
| exact3-shop-page | **0.1631** | **0.1524** | 0.2322 | 0.4932 | 58/72 | 58/72 | −9.29% | +0.07% |
| server-access-log | **0.3572** | **0.3622** | 0.4584 | 0.8674 | 61/72 | 58/72 | −0.39% | +1.47% |
| server-position-feed | **0.4401** | 0.6972 | 0.5292 | 1.059 | 55/72 | 12/72 | +49.88% | −21.11% |
| Sum | 260.561 | 279.954 | 193.741 | 239.624 | 13/72 | 10/72 | +6.69% | +0.22% |

The paired application sum changed by +0.22% [−0.48, +1.13] with JIT against baseline. Hono, Exact shop, access log and position feed beat both peers in a majority of rounds. MiniSearch led by median but won only 28/72, including 18/24 on E and 0/24 on F. Paired time was 4.37% above Bun [−5.59, +9.52]. The interpreter's GraphQL and async pipeline medians also overstate how often they win.

### Same comparison on 450b

| V8-v7 score | Ibex JIT | Bun | Node | JIT wins | JIT vs baseline |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | **46,297** | 46,265 | 37,962 | 5/8 | +0.29% |
| DeltaBlue | **97,395** | 67,853.5 | 89,282 | 8/8 | −0.84% |
| Crypto | **58,008** | 53,559 | 48,069 | 8/8 | −0.09% |
| RayTrace | 76,071 | 109,888 | 104,153 | 0/8 | −0.62% |
| EarleyBoyer | 56,221 | 72,194 | 71,641 | 0/8 | −0.18% |
| RegExp | **18,292.5** | 18,201 | 10,329.5 | 4/8 | −0.94% |
| Splay | **45,304.5** | 25,697 | 17,652.5 | 8/8 | +0.32% |
| NavierStokes | **68,932** | 42,971.5 | 48,232 | 8/8 | −0.11% |
| Score | **53,087.5** | 47,646.5 | 42,696 | 8/8 | −0.28% |

| Application (ms) | Ibex JIT | Bun | Node | JIT wins | JIT vs baseline |
| --- | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | **12.820** | 13.089 | 29.590 | 22/32 | −0.61% |
| react-dom-ssr | 42.723 | 30.998 | 39.914 | 0/32 | +0.20% |
| edge-api-hono | 11.235 | 9.447 | 13.598 | 1/32 | +0.27% |
| graphql-engine | **46.159** | 46.866 | 50.996 | 18/32 | +0.13% |
| search-etl-minisearch | 44.220 | 41.554 | 56.263 | 2/32 | +0.22% |
| css-linter-postcss | 30.380 | 22.112 | 31.475 | 0/32 | +0.06% |
| prettier-format-js | 119.158 | 102.330 | 99.988 | 0/32 | +0.15% |
| async-sse-pipeline | 7.942 | 5.930 | 9.217 | 0/32 | −1.55% |
| protocols-msgpack-xml-csv | 53.600 | 40.579 | 53.532 | 0/32 | +0.61% |
| spatial-delaunay-rbush | 26.860 | 21.969 | 34.614 | 0/32 | −0.21% |
| exact3-shop-page | 0.4979 | 0.4593 | 0.7741 | 13/32 | −0.81% |
| server-access-log | **0.9780** | 1.193 | 1.980 | 31/32 | −6.74% |
| server-position-feed | 1.199 | 1.003 | 1.719 | 0/32 | −1.23% |
| Sum | 398.488 | 340.054 | 422.614 | 0/32 | +0.03% |

On 450b the overall score beat Bun by 11.34% and Node by 24.09% in paired comparisons. Richards and RegExp were close to Bun. The paired RegExp score was 0.16% lower. React TSX beat Bun by 2.13% [0.48, 2.32] on time. GraphQL won 18 rounds, with a paired time change of −2.08% [−4.80, +0.47] against Bun. MiniSearch trailed Bun by 6.26% [5.22, 7.02].

### What the interpreter trades away

The time columns below use all three minis. They show paired changes with 95% intervals from 4,000 resamples of complete rotations within each host. Negative values mean the interpreter took less time. These intervals describe individual comparisons across shared machines. We also counted retired instructions across six separate launches per build on E. Those counts cover the entire process on the original fixed inputs. The interpreter baseline compiles out the JIT too.

| Application | Time vs JIT | Instructions vs JIT | Time vs own baseline | Instructions vs own baseline |
| --- | ---: | ---: | ---: | ---: |
| react-tsx-native | −1.19% [−2.06, −0.84] | −0.69% | −0.77% [−1.48, −0.01] | −1.00% |
| react-dom-ssr | −7.53% [−8.18, −7.01] | −8.19% | −10.93% [−11.62, −10.72] | −12.44% |
| edge-api-hono | −5.33% [−5.86, −5.01] | −2.96% | −5.23% [−5.71, −4.94] | −3.00% |
| graphql-engine | −4.14% [−5.36, −3.69] | −5.28% | −7.78% [−10.02, −7.54] | −5.91% |
| search-etl-minisearch | +27.56% [+26.64, +30.16] | +27.95% | −39.28% [−39.91, −37.88] | −40.24% |
| css-linter-postcss | −5.17% [−5.84, −4.42] | −6.36% | −13.45% [−14.39, −12.62] | −5.86% |
| prettier-format-js | −4.40% [−5.20, −3.09] | −6.76% | −9.07% [−9.75, −8.16] | −9.46% |
| async-sse-pipeline | −2.22% [−3.23, −1.62] | −2.04% | −0.93% [−2.30, −0.43] | −0.30% |
| protocols-msgpack-xml-csv | +13.45% [+12.28, +15.77] | +7.96% | −9.50% [−10.08, −8.45] | −10.62% |
| spatial-delaunay-rbush | +57.48% [+56.20, +58.62] | +56.89% | −2.50% [−2.93, −1.83] | −5.16% |
| exact3-shop-page | −9.29% [−9.61, −7.77] | −7.68% | −10.58% [−11.25, −8.87] | −6.46% |
| server-access-log | −0.39% [−1.14, +0.46] | +0.52% | −0.97% [−2.12, +0.13] | −0.96% |
| server-position-feed | +49.88% [+48.10, +51.49] | +31.82% | −0.18% [−1.25, +0.65] | −0.87% |
| Sum | +6.69% [+6.36, +7.27] | +5.79% | −13.87% [−14.36, −13.33] | −13.78% |

The interpreter's **13.87%** reduction in application time from baseline agrees with the 13.78% drop in retired instructions. Against the current JIT it wins on Exact shop by **9.29%**, while taking **6.69% longer** in total. With E excluded, those become 9.50% faster on Exact shop and 7.03% slower in total. The page takes less than a millisecond on these machines. For Exact, keep the smaller interpreter build while measuring launch, navigation and sustained compute on Android hardware. All of these measurements come from macOS.

### Locating the MiniSearch gap

We added timestamps immediately before creating the index and after adding the documents. The query phase includes facets and JSON output. These are separate diagnostic runs, 40 rounds on each of D and F and 30 on 450b. The extra clock calls can affect compilation. Columns give medians in milliseconds and need not add up to the median total.

| Host | Engine | Prepare | Build index | Query and output | Total |
| --- | ---: | ---: | ---: | ---: | ---: |
| M6 D and F | Ibex JIT | 0.252 | 9.588 | 15.771 | 27.296 |
| M6 D and F | Ibex without JIT | 0.253 | 10.865 | 21.659 | 34.518 |
| M6 D and F | Bun | 0.439 | 9.914 | 19.310 | 29.701 |
| M6 D and F | Node | 0.891 | 14.231 | 27.165 | 41.437 |
| 450b | Ibex JIT | 0.476 | 17.298 | 26.320 | 44.169 |
| 450b | Bun | 0.945 | 13.941 | 27.747 | 41.891 |
| 450b | Node | 1.702 | 21.836 | 32.202 | 55.699 |

Index construction is the most promising shared target. In paired runs with JIT it took 25.99% longer than Bun [22.21, 33.86] on 450b and 16.67% longer [0.42, 24.83] on the two minis. Query and output took 5.05% less time [3.71, 6.32] on 450b and differed by −5.56% [−9.84, +1.74] on the minis. D and F ran at different speeds, enough to reverse the apparent index result when comparing pooled medians. Without JIT the minis trailed Bun in both phases.

In earlier [`e2165afa`](https://github.com/expo/ibex/commit/e2165afa7e3379e275dcb5fce44e4f2a33cf29cc) profiles, MiniSearch spent 43.94% of 28,373 samples in the C dispatcher on F and 16.77% of 23,072 samples there on 450b. The dispatcher includes specialized helpers. On 450b a compiled loop in function 90 at bytecode offset 178 accounted for 8.76% of samples. It handles Map reads, a scoring callback and record updates. ARM64 emitted no such loop in this trace.

Using the release on 450b, disabling iterator lookups raised total MiniSearch process CPU by **15.53%** [15.32, 16.18]. Disabling arithmetic callbacks inside the loop cost 10.46% and disabling record updates cost 6.35%. Disabling all loop regions cost 21.36% on 450b and 11.72% on D and F. Removing ARM64 iterator support from the SSA compiler cost 85.07%. Each machine ran 48 rounds of these controls. The switches overlap and can change which functions compile.

We then stopped immediately after adding 1,000 documents and checked the count against both peers. Out of 135 profiling launches per machine, just 1.11% of 4,756 samples on F came from generated code, compared with 9.86% of 11,710 samples on 450b. F compiled two loops inside function 38. The x86-64 backend compiled that function and another loop in function 44. The scoring loop never appeared. The next experiment should measure getting more of the index builder into compiled code, along with the cost of the same operations in the interpreter.

Splay shows a different bottleneck. Its compiled tree operation accounted for 50.51% of 40,619 samples on D and 50.48% of 15,874 on F. On 450b the same function took 39.31% of 20,076 samples. These shares help choose where to investigate. They cannot establish the size of a possible improvement.

The [raw results](./results-js-engines-20261221.json) under `matchedArmBuilds` include all rounds, host summaries, executable hashes, checks and diagnostic samples.

## Reusing loop layouts in the ARM64 interpreter

[9aa963d4](https://github.com/expo/ibex/commit/9aa963d4acf12f49791b241faeaebb392c6c24e1) caches the register layout and exit of a verified Map key filter for one invocation of the interpreter. It can also compare a run of characters without dispatching each indexed read. Both operations check the current frame and heap every time. After loading one, the interpreter can now perform up to two numeric additions directly. It stops before any coercion. Exact can use these paths without a JIT or the Node API.

### Application results

Compare with [60471fae](https://github.com/expo/ibex/commit/60471fae3b3f6be2ce46b00f1e85594a2146f54e) and the [fixed baseline](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743). All three releases here disable the JIT. Negative changes mean less time. Brackets show 95% intervals from 4,000 resamples of complete launch rotations within each host. Each run checked the answer and fuel.

| Measurement | Rounds | Change from parent | Change from baseline |
| --- | ---: | ---: | ---: |
| 13 apps, total process CPU | 96 | −0.85% [−1.84, +0.89] | −10.98% [−12.16, −10.07] |
| MiniSearch, process CPU | 220 | −3.46% [−4.05, −3.02] | −39.74% [−40.18, −39.47] |
| MessagePack, XML and CSV, process CPU | 220 | +0.65% [+0.06, +1.14] | −8.47% [−8.90, −8.11] |
| MiniSearch, in-app clock | 144 | −2.20% [−4.23, −1.24] | −42.89% [−43.83, −41.77] |
| MessagePack, XML and CSV, in-app clock | 144 | +0.35% [−1.48, +1.88] | −8.97% [−10.09, −7.49] |
| Spatial indexing, in-app clock | 144 | +0.81% [−1.44, +3.15] | −4.00% [−5.38, −1.87] |
| Exact shop, in-app clock | 144 | −0.57% [−2.42, +1.51] | −9.69% [−11.58, −8.44] |

The full suite ran 36 rounds each on D and E and 24 on F. The two-app CPU comparison ran 68 rounds each on D and F and 84 on E. The four-app clock comparison ran 72 rounds each on D and E. Other jobs affected these machines during the tests. MiniSearch retired 3.06–3.15% fewer instructions across all three. MessagePack, XML and CSV retired 0.15–0.19% more. Its small CPU regression remains a cost of the change. Before sharing the numeric addition path the CPU increase was 1.40% [+0.80, +2.25] in the same rounds. Across the full suite, MessagePack, XML and CSV differed by −0.13% [−2.10, +1.70]. In the focused run the two apps combined used 1.29% less CPU [0.68, 1.93] with the final version.

### Races against both peers

Separate comparisons on D and F used Bun 1.5.0 and Node v26.15.1. Each cell counts how often Ibex beat both in the same round, measured inside the application. These are macOS results. They cannot establish a speedup on an iPhone or Android device.

| App | Parent interpreter | New interpreter | JIT |
| --- | ---: | ---: | ---: |
| MiniSearch | 7/108 | 8/108 | 33/108 |
| GraphQL | 22/108 | 18/108 | 9/108 |
| Async SSE | 34/108 | 37/108 | 31/108 |
| Exact shop | 88/108 | 89/108 | 76/108 |

No additional majority win. In these rounds MiniSearch without JIT was 29.19% slower than Bun and an inconclusive 3.25% faster than Node. On F, none of five alternative JIT thresholds from 8 to 4,096 reduced median total CPU for MiniSearch, GraphQL, Async SSE and Hono in 48 rounds. A separate JIT experiment that reused the matching Map entry changed MiniSearch CPU by −1.07% [−4.58, +1.84] on D and −1.38% [−1.67, −0.91] on 450b in 48 rounds per host. We left it out because it required additional guards in both backends and the ARM64 effect was uncertain.

### Why Richards still trails on ARM64

The release traces below count distinct functions at each tier, excluding recompilations. The percentages come from separate profiling builds on the same parent. Each host sampled 20 launches per fixed input. Time in C and Rust helpers falls outside generated code.

| Input | Optimized functions D / 450b | Extra baseline functions on 450b | Loop regions on 450b | Samples in generated code D / 450b |
| --- | ---: | ---: | ---: | ---: |
| Richards | 17 / 17 | 0 | 0 | 96.9% / 91.3% |
| DeltaBlue | 16 / 23 | 9 | 0 | 53.0% / 52.9% |
| EarleyBoyer | 16 / 23 | 1 | 2 | 75.3% / 79.8% |
| RayTrace | 17 / 22 | 0 | 0 | 63.5% / 20.0% |

On Richards, function 31 alone accounted for 90.2% of samples on 450b. On D it accounted for 56.4% and function 56 for another 25.3%. Both backends compiled the same set of functions. The difference is how much work the caller can finish without entering the next function.

On 450b, disabling the [list transfer](../crates/ibex-ssa/src/arch/x86_64_update/conditional/indexed/leaf/transfer.rs) increased Richards CPU by **240%**. Disabling direct reentry into the loop cost **167%**. Disabling all nested leaf paths cost **400%**. On D, disabling ARM64's inline return paths cost **17%** and disabling forwarding altogether cost **73%**. The first two controls ran for 16 rounds, the others for 12. These controls overlap and can change which code compiles.

An ARM64 experiment tried to finish a chain of calls before creating the wrapper frame. A miss could repeat guards during ordinary entry. In 15 rounds it cost **13.06%** more CPU [12.11, 19.44] than the same binary with the experiment disabled. It retired 13.7% more instructions than the parent. We discarded it. The stronger next experiment is to carry the checked list update through the nested return and back into the loop. The x86 controls show why this is worth testing. They cannot predict the ARM64 gain.

### Verification

The 247 ARM64 and 243 Linux x86-64 VM tests passed. Each host also passed all nine dispatch tests under GC stress, three fuel and out-of-memory tests and Clippy. All 79 mutation cases agreed with both peers on output and with the parent on fuel. The prefix test compares each pause and the output produced up to it, including alternating register layouts and recursive getters.

F also completed all eight fixed V8-v7 inputs in one three-way rotation without a JIT. That checks answers and fuel but gives too little evidence for a speed claim. Rebuilding the final source with the JIT enabled produced byte-identical executables to the parent on D and 450b. On 450b the intermediate JIT rebuild was also identical and completed 16 application rounds and six fixed V8-v7 rounds. See [armFilterPlans in the raw results](./results-js-engines-20261221.json) for the measurements, hashes, controls and sampling details.

## Clearing a field during a forwarded call on ARM64

[3acbdc89](https://github.com/expo/ibex/commit/3acbdc8915ca87a94164efe5ad9655339f0f589f) lets a compiled caller finish both branches of a common method. The method tests an own field. On the nonempty branch it takes the value, clears the field and hands the old value to an indexed update. The two backends now share the checks for that branch. The Mac JIT can delay the clear until all guards have passed when it proves the update cannot observe that field. Any miss resumes the original wrapper before either write.

### Fixed work

Richards took **2.03% less CPU** [−2.68, −0.88] than [875edd32](https://github.com/expo/ibex/commit/875edd3273ee0d843af86bd263fc5e28cbe2aa65) across 84 rounds on Minis E and F. The same binary ran 1.15% faster [−1.60, −0.51] with the new path enabled. The follow-up on D and E took **3.15% less CPU** [−4.56, −1.69] across 48 rounds, or 2.19% less [−3.51, −0.57] against the disabled path. Retired instructions fell 1.97% in both counter runs. The difference between the two controls matters because a rebuild can also change code layout.

| JIT process CPU, paired median | Rounds | Against parent | Against fixed 4e00e064 |
| --- | ---: | ---: | ---: |
| M6 D, eight V8 inputs | 6 | +0.22% [−1.09, +0.83] | −26.49% [−26.73, −26.24] |
| M6 D, thirteen applications | 24 | +0.33% [−1.45, +2.24] | −1.09% [−1.77, +1.07] |
| 450b, eight V8 inputs | 6 | +0.94% [+0.05, +1.51] | +1.02% [+0.25, +1.29] |
| 450b, thirteen applications | 24 | −0.53% [−1.22, −0.24] | +0.01% [−0.45, +0.56] |

Summed per round, with 95% intervals from resampling complete rotations within each host. Six rounds give just two blocks. The first sweep flagged ARM64 Crypto (+5.34%) and x86 RayTrace (+3.46%). In longer repeats Crypto moved −1.06% [−4.02, +0.38] across 48 rounds and RayTrace −0.57% [−1.59, +0.03] across 30. A short Linux GC stress run overlapped part of the latter. The x86 repeat covered three inputs. The full x86 sweep still shows a small regression. On F, 60 more rounds put React DOM at −0.83% [−3.03, +1.92] and MiniSearch at +0.73% [−0.65, +2.33].

### Full V8-v7 against Bun 1.5.0 and Node 26.15.1

Each host ran one five-way rotation with both peers, the fixed baseline, parent and candidate. Higher scores win. Each wins column counts rounds where Ibex beat both peers. D and F ran under changing load, with one-minute load averages ranging from 7.9 to 170.6. Use the fixed-work comparisons above to estimate the patch's effect. Upstream scores under this load are much more variable.

| Workload | M6 JIT | Bun | Node | Wins | 450b JIT | Bun | Node | Wins |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Richards | 17,840 | 67,907 | 63,430.5 | 0/10 | 46,380 | 46,006 | 38,723 | 3/5 |
| DeltaBlue | 23,131 | 103,177 | 153,430.5 | 0/10 | 98,403 | 67,123 | 88,466 | 5/5 |
| Crypto | 32,082.5 | 87,670 | 56,304.5 | 0/10 | 58,236 | 53,704 | 48,000 | 5/5 |
| RayTrace | 35,852 | 209,639 | 164,906.5 | 0/10 | 76,367 | 108,482 | 104,338 | 0/5 |
| EarleyBoyer | 25,762 | 120,655 | 117,839 | 0/10 | 56,409 | 72,743 | 72,778 | 0/5 |
| RegExp | 46,369.5 | 29,728.5 | 18,965 | 8/10 | 18,402 | 18,510 | 10,435 | 2/5 |
| Splay | 51,498.5 | 39,541.5 | 40,437 | 5/10 | 45,611 | 25,580 | 43,524 | 5/5 |
| NavierStokes | 88,891.5 | 49,936.5 | 58,041 | 9/10 | 69,006 | 42,993 | 48,230 | 5/5 |
| Score | 35,013 | 76,709.5 | 69,063.5 | 0/10 | 53,370 | 47,890 | 47,279 | 5/5 |

ARM64 won a majority on **2 of 8**. Splay split 5/10. On 450b Ibex won **5 of 8**, including a narrow 3/5 on Richards. RegExp remains close at 2/5. Against 4e00e064 the paired overall score change was +32.12% on the Minis and +0.22% on 450b. ARM64 still needs much more of the caller to stay compiled across method returns, especially on the branch that updates two lists. A 2–3% reduction on one branch leaves a large gap.

### Applications on the final interpreter and JIT builds

[a122ed18](https://github.com/expo/ibex/commit/a122ed183a9d433867a963d65ea0b97ecf9b83fa) moved the prefix jump check into the loop decoder. The unchanged opcode inventory test had attributed its two instruction widths to the preceding addition. Both JIT binaries matched the measured builds byte for byte after the fix. The interpreter binary changed, so we measured it again. Its process CPU on E moved −0.08% [−0.14, −0.01] against the preceding interpreter and **−11.58%** [−11.71, −11.51] against the fixed baseline across 30 rounds. A single additional pass checked all eight V8 inputs for output and fuel.

F measured each app in 30 six-way rounds. The table shows median in-app milliseconds with high-resolution clocks. Lower is faster. Both Ibex builds omit the Node API. The interpreter also omits the JIT. Each wins column counts rounds beating both peers. These are Mac measurements. They do not establish device performance on iOS or Android.

| Application | JIT | Interpreter | Bun | Node | JIT wins | Interpreter wins |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6.2202 | 6.1556 | 4.5281 | 8.8302 | 0/30 | 0/30 |
| react-dom-ssr | 15.0911 | 14.0561 | 9.9798 | 12.5576 | 0/30 | 0/30 |
| edge-api-hono | 2.7545 | 2.6364 | 2.9379 | 3.1860 | 28/30 | 28/30 |
| graphql-engine | 20.8294 | 20.1356 | 15.2157 | 14.6500 | 0/30 | 0/30 |
| search-etl-minisearch | 17.5210 | 21.6683 | 15.1152 | 20.6777 | 3/30 | 0/30 |
| css-linter-postcss | 12.8592 | 12.0839 | 7.3590 | 7.8661 | 0/30 | 0/30 |
| prettier-format-js | 48.9102 | 47.4584 | 30.1430 | 29.2880 | 0/30 | 0/30 |
| async-sse-pipeline | 2.5940 | 2.5480 | 1.8946 | 2.6291 | 0/30 | 0/30 |
| protocols-msgpack-xml-csv | 25.1829 | 28.2783 | 13.0096 | 15.6434 | 0/30 | 0/30 |
| spatial-delaunay-rbush | 14.6909 | 23.0056 | 8.9870 | 11.1317 | 0/30 | 0/30 |
| exact3-shop-page | 0.1436 | 0.1309 | 0.1655 | 0.2370 | 28/30 | 30/30 |
| server-access-log | 0.3145 | 0.3142 | 0.3294 | 0.5364 | 29/30 | 30/30 |
| server-position-feed | 0.3349 | 0.4951 | 0.3759 | 0.6752 | 29/30 | 1/30 |
| Total | 168.0041 | 178.0747 | 109.3448 | 127.0768 | 0/30 | 0/30 |

The JIT won **4 of 13** and the interpreter **3 of 13**. Against 4e00e064 the interpreter cut total in-app time **14.12%** [−14.34, −13.85] and Exact shop time **10.63%** [−11.21, −9.76]. The JIT moved +0.93% [+0.59, +2.11] on the sum and +0.27% [−1.52, +2.04] on Exact. These cumulative interpreter gains predate the JIT change. A separate 30-round comparison on E with the preceding interpreter gave the same win counts.

### Where the async gap comes from

The async stream benchmark compiled zero functions on the parent. On F, disabling batched jobs raised CPU 9.90% [7.38, 12.60] across 80 rounds. Disabling the handoff alone cost 5.95% [3.38, 9.94]. Those paths overlap. In 11,329 samples on E across 840 fresh interpreter processes, 42.0% landed in bytecode dispatch and 6.2% in the verified job loop. Sampling includes startup.

A separate diagnostic kept the same answers and replaced the asynchronous middleware calls with the same two context updates. The interpreter median on E fell from 2.49 ms to 1.70 ms. Bun also dropped from 1.79 ms to 1.24 ms. Removing just the per-chunk promise resolution took the interpreter to 2.35 ms. The synchronous version changes scheduling and is excluded from all win counts. A useful next test would measure the full sequence of driver calls, closure creation and resumption. The job loop alone accounts for too little time to close this gap.

### Checks and data

All 265 ARM64 and 887 x86-64 compiler tests passed, along with Clippy. The new ARM64 test compares pause sequences and final output across 12 fuel settings, including a getter that observes the cleared field and a replaced method that throws. It also passed under GC stress, as did 24 indexed-update tests on Linux. All 72 mutation cases agreed with Bun and Node on output and with the parent on fuel. The ARM64 interpreter passed the opcode check, 247 VM tests and nine dispatch tests under GC stress. All four Linux Lean differential tests passed.

See [armForwardedClear in the raw results](./results-js-engines-20261221.json) for binary and input hashes, paired timings, upstream scores, instruction counts, diagnostic scripts and checks.

## Paired appends and JSON records on ARM64

The largest remaining ARM64 gap in this run was DeltaBlue. Node scored **7.69 times** as high. On 450b Ibex beat both peers in all three DeltaBlue runs. A count of interpreter handler visits points to a specific difference between the Ibex backends.

### Interpreter dispatch on DeltaBlue

| Fixed input | M6 before | M6 after | 450b before |
|---|---:|---:|---:|
| DeltaBlue | 59,247,043 | 52,040,801 | 3,125,255 |
| Splay | 8,039,829 | 8,039,829 | 2,970,386 |

These are entries into instrumented interpreter handlers. One handler can perform several operations. Timing used separate release builds. The M6 now makes **12.16% fewer** visits on DeltaBlue, still **16.65 times** the x86 count. Splay's count did not change.

On 450b, separately disabling direct method calls, following a returned object through a call chain, and paired appends increased DeltaBlue CPU by 244%, 114% and 144% respectively. These controls on the parent interact. Each ran for one rotation, so they identify dependencies and cannot be added to predict ARM savings.

[`2b2d3fc6`](https://github.com/expo/ibex/commit/2b2d3fc6ba0d61b72507eb4021337922eb3f2e0b) lets macOS ARM64 use the existing guarded path for two adjacent calls that append the receiver to arrays. It also handles a pair after a forwarded call. Both wrappers must pass the same checks as on x86. If the second call needs ordinary dispatch, the first write stands. Checking live lengths before each push matters when both fields refer to the same array and execution can pause for fuel.

* In 24 rounds each on D and F, DeltaBlue CPU fell **3.92%** against the parent (95% interval −6.48% to −1.70%), **2.38%** against the same executable with paired appends disabled and **51.53%** against the fixed baseline. Separate counters measured 2.80% fewer retired instructions and 2.37% fewer cycles against the parent.
* An independent 48-round repeat on D measured −1.74% (−4.75% to +0.58%). The exploratory estimate across all 96 pairs was **−2.60% [−4.74%, −1.18%]**. D contributes three quarters of those pairs. The short full-suite runs varied from +0.83% on D to −4.87% on F.

The next useful experiment is to keep the caller, constructor and subsequent calls using the result in compiled code, with exits for failed guards. The handler counts show how much interpreter work remains. They do not measure time per visit or explain how JSC and V8 compile this code.

### Exact shop without JIT

[`dcd3e67c`](https://github.com/expo/ibex/commit/dcd3e67c8d69179ce7f824d387880a44168d1f12) uses NEON to check 16 bytes at a time when reusing a JSON record layout on ARM64. Escapes, control bytes and non-ASCII input take the ordinary path. The interpreter copies strings of 2–16 bytes with two fixed-width writes inside the destination.

| Exact shop measurement | Rounds per M6 | Change from parent with 95% interval | Change from fixed baseline |
|---|---:|---:|---:|
| Time inside JS, 8 iterations | 90 | −1.72% [−2.90%, −0.53%] | −11.61% |
| Process CPU, 8 iterations | 90 | −0.07% [−1.52%, +0.76%] | −5.81% |
| Time inside JS, 192 iterations | 60 | −2.15% [−2.54%, −1.55%] | −11.45% |
| Retired instructions, 192 iterations | 60 | −2.76% [−2.77%, −2.75%] | −11.62% |

All three minis ran both loop lengths. The longer run changes only the timed repetition count and divisor. The short run shows no clear change in whole-process CPU. This tests the Exact shop JavaScript workload on macOS. Device startup, rendering and native integration on iOS and Android remain unmeasured.

### Cumulative change at fixed work

Compare each build with its corresponding build on [`f0ed3ddc`](https://github.com/expo/ibex/commit/f0ed3ddc9d05c1269ba8649dc4ed391df9880cb3) and the unchanged reference [`4e00e064`](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743). Each round sums process CPU across all inputs before taking paired median percentage changes. Negative is faster. Brackets give 95% intervals from 4,000 resamples of complete rotations within each host. The V8 screen has just two rotations per host, so those intervals understate uncertainty across runs.

| Platform | Suite | Rounds per host | From parent | From fixed baseline |
|---|---|---:|---:|---:|
| M6 JIT, D and F | V8-v7 | 6 | −2.26% [−3.83%, −1.58%] | −27.34% [−27.87%, −26.51%] |
| M6 JIT, D and F | Applications | 24 | +0.20% [−1.92%, +3.64%] | −0.89% [−2.65%, +0.36%] |
| M6 interpreter, E | V8-v7 | 6 | −2.24% [−2.47%, −2.00%] | −2.05% [−4.41%, −1.76%] |
| M6 interpreter, E | Applications | 30 | −0.36% [−0.72%, −0.28%] | −12.18% [−12.31%, −12.10%] |
| 450b JIT | V8-v7 | 6 | −0.69% [−0.95%, −0.29%] | −0.44% [−0.50%, +0.40%] |
| 450b JIT | Applications | 24 | −0.67% [−1.26%, +0.26%] | −0.39% [−0.73%, +0.09%] |

On F the first sweep retained the DeltaBlue filter. The table uses the complete rerun for V8-v7 and keeps the extra six DeltaBlue samples separately in the data. Across all applications the interpreter's internal time fell 14.51% from baseline on E. A possible Hono slowdown of 0.86% in the CPU screen was inconclusive in 96 more rounds on D (+0.74%, −3.40% to +4.09%). In 42 additional pairs on 450b, DeltaBlue was flat (−0.23% to +0.24%). RegExp used 3.39% less CPU there. Neither change targeted RegExp, so the cause is uncertain.

### Head to head with Bun 1.5.0 and Node 26.15.1

Each win requires beating both stable releases in the same round. A majority requires more than half of all rounds. Runtimes rotated through each launch position. The upstream V8-v7 scores below are medians, higher is better. D and F each ran three rounds. 450b ran three. The overall score is excluded from item counts.

| V8-v7 | M6 Ibex | Bun | Node | Wins / 6 | 450b Ibex | Bun | Node | Wins / 3 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Richards | 16,650.5 | 69,379.5 | 71,709 | 0 | 46,136 | 44,456 | 36,707 | **2** |
| DeltaBlue | 22,186 | 99,557 | 170,614 | 0 | 97,491 | 65,708 | 89,160 | **3** |
| Crypto | 31,515.5 | 91,762 | 72,239 | 0 | 57,629 | 53,973 | 47,578 | **3** |
| RayTrace | 33,155 | 224,328 | 178,707 | 0 | 76,219 | 108,778 | 104,708 | 0 |
| EarleyBoyer | 22,124 | 111,741 | 124,254 | 0 | 56,112 | 71,901 | 71,846 | 0 |
| RegExp | 41,663.5 | 27,334.5 | 18,120 | **5** | 18,930 | 18,183 | 10,494 | **3** |
| Splay | 50,447 | 44,551.5 | 34,899 | **4** | 44,347 | 25,861 | 43,753 | **2** |
| NavierStokes | 76,723 | 53,519 | 58,143.5 | **6** | 68,196 | 42,993 | 48,282 | **3** |
| Score | 32,763.5 | 73,426.5 | 73,371.5 | 0 | 53,023 | 47,439 | 46,896 | **3** |

Ibex won **3/8** items on ARM64 and **6/8** on x86. Both Splay on ARM64 and Richards on x86 were one round away from losing their majority. These are small samples.

The application table reports median milliseconds inside the timed code, lower is better. Peer columns show the lower of Bun's and Node's medians on that host. E ran Bun, Node, both Ibex configurations and both fixed references in the same 30 rounds. 450b ran 32 rounds with the JIT, the fixed JIT reference and both peers.

| Application | M6 JIT | Wins / 30 | M6 interpreter | Wins / 30 | M6 best peer | 450b JIT | Wins / 32 | 450b best peer |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 8.687 | 6 | 8.470 | 9 | 7.114 | 12.751 | **21** | 13.008 |
| react-dom-ssr | 21.514 | 3 | 19.337 | 5 | 13.616 | 42.444 | 0 | 30.702 |
| edge-api-hono | 4.282 | **21** | 3.901 | **23** | 4.542 | 11.204 | 1 | 9.535 |
| graphql-engine | 30.646 | 4 | 28.083 | 9 | 24.240 | 45.847 | **22** | 48.281 |
| search-etl-minisearch | 24.302 | 14 | 29.480 | 4 | 24.490 | 45.050 | 8 | 42.182 |
| css-linter-postcss | 17.688 | 4 | 17.010 | 5 | 10.273 | 30.291 | 0 | 21.683 |
| prettier-format-js | 72.845 | 2 | 66.344 | 2 | 45.050 | 118.878 | 0 | 99.092 |
| async-sse-pipeline | 3.762 | 8 | 3.650 | 9 | 2.900 | 7.901 | 0 | 5.880 |
| protocols-msgpack-xml-csv | 36.063 | 2 | 39.213 | 3 | 20.063 | 53.013 | 0 | 40.550 |
| spatial-delaunay-rbush | 21.348 | 5 | 31.369 | 2 | 14.721 | 26.649 | 0 | 21.593 |
| exact3-shop-page | 0.207 | **20** | 0.181 | **26** | 0.209 | 0.435 | 14 | 0.449 |
| server-access-log | 0.430 | **26** | 0.410 | **22** | 0.498 | 0.977 | **29** | 1.198 |
| server-position-feed | 0.475 | **26** | 0.697 | 3 | 0.532 | 1.214 | 1 | 0.999 |

The M6 JIT won **4/13** applications and the interpreter won **3/13**. The x86 JIT won **3/13**. MiniSearch on the M6 JIT and Exact shop on 450b both edged ahead on standalone medians but missed a majority of paired wins. Across all 13 applications on E the M6 JIT's timed total **increased 1.79%** from the fixed baseline (+0.09% to +3.60%). The large cumulative gain on fixed V8-v7 has yet to carry over to applications with JIT.

### Verification

The JIT builds passed 304 ARM64 and 298 x86 VM tests plus handler width checks. The ARM64 interpreter passed 248 VM tests. All three builds passed Clippy, three out-of-memory and fuel fuzz tests each, and focused GC stress tests. On D, 70 variants agreed with the parent on output and fuel and with Bun and Node on output. The JSON tests cover all byte values at each position through offset 66 and check copy boundaries.

See [armAppendAndRecord in the raw results](./results-js-engines-20261221.json) for input and binary hashes, commands, samples in launch order, handler counts and validation details.

## Reusing JSON layouts, decimal strings and Map positions

[`43d2f7cf`](https://github.com/expo/ibex/commit/43d2f7cf0492a626b0c626a7abd0b280b11d0a1e) extends two interpreter optimizations to builds with JIT support. They also run when compiled code returns to the interpreter. A separate change extends checked Map lookup to ARM64 builds without JIT.

### What changed for Exact

When an array contains similar objects, the JSON parser now reuses a description of their nested fields across all builds. Each row still has to match the syntax byte for byte outside string values. The parser scans each new string, using SSE2 on x86-64 or NEON on little-endian ARM64 when available. It publishes the objects only after the row passes. Separately, a call to `Number` on a canonical decimal string can supply the answer to a later native `toFixed(2)`. The VM matches exact number bits, rechecks the method and clears the two weak offsets when it synchronizes with the heap.

We ran the eight-iteration Exact shop workload in 90 rounds on each machine. Each round compared the new JIT build with the previous JIT and a variant with a different field order. The table shows paired changes from the previous JIT. Negative means faster.

| Host | Internal time per iteration | Whole-process CPU |
|---|---:|---:|
| M6 F | −5.78% [−6.68%, −5.31%] | −3.02% [−3.70%, −2.51%] |
| 450b | −9.33% [−10.80%, −6.37%] | −6.24% [−9.67%, −2.31%] |

We measured the contributions separately. With 192 iterations on 450b, JSON reuse alone saved 2.04% of internal time. Adding the decimal cache saved another 5.03% relative to the JSON build. These were separate trials on the earlier field layout. The 192-iteration run also cut retired instructions on F by 7.95% relative to the parent.

Placement mattered on 450b. Putting the 24 bytes before the JIT caches moved their offsets. React server rendering and spatial indexing used 1.66% and 1.93% more CPU in a 48-round follow-up. We placed the decimal pairs after those caches. In 27 rounds with both variants, all 13 applications together used 0.38% less CPU than with the first placement and 0.08% more than the parent [−0.42%, +0.62%]. React server rendering was within 0.1% of the parent. Spatial indexing remained uncertain at +1.48% [−1.44%, +2.49%]. The comparison measures the layout change including any code placement effects.

### Map lookup without JIT

On M6 E, the collection lookup helper accounted for 8.0% of the MiniSearch profile samples. The ARM64 interpreter now remembers one even entry index from key iteration. A later `get` or `has` verifies the live method, storage, epoch, bounds and key. It reloads the value on every hit. No key, object pointer or value survives in the hint.

In 120 three-way rounds on each of D and E, MiniSearch CPU fell **6.11%** [−6.58%, −5.45%] from the parent and **43.16%** from the fixed baseline. The new build retired 6.84% fewer instructions on D and 6.93% fewer on E. Across 30 rounds per host over all 13 apps, internal time fell 1.57% [−2.51%, −0.49%] from the parent. The CPU change for all 13 was inconclusive.

Position feed warranted a second look. In 180 more rounds per host, internal time rose 1.05% [+0.63%, +1.75%] from the parent. CPU changed by +0.54% [−0.07%, +1.41%]. Extending the loop to 192 iterations on E gave −0.49% [−2.64%, +1.17%] for internal time. The short test suggests a small cost that did not persist in the longer loop. An earlier interpreter trial flagged NavierStokes. Fifteen rounds per host on the final interpreter gave +1.44% [−1.68%, +3.52%] against the parent.

### Where the ARM64 JIT spends time on Richards and DeltaBlue

On D, 62.1% of 30,667 samples for fixed Richards were inside the compiled scheduler and 25.8% in a separate task method. Only 2.8% were in interpreter dispatch. The scheduler's intermediate code still contains a property call at bytecode offset 64. On DeltaBlue, 20.1% of 88,882 samples were in dispatch. In contrast, the application profiles on F put 41.5% of MiniSearch, 48.9% of React TSX, 62.2% of GraphQL and 65.5% of Prettier in interpreter dispatch. The profiles used the previous revision and separate instrumented launches.

We traced Bun and Node on E using the same two upstream programs. The V8 TurboFan trace shows all four task implementations inlined into the scheduler. JavaScriptCore's FTL graph switches on four function identities and contains inline frames for the device and idle task bodies. The V8 trace for DeltaBlue shows both equality and scale constraint execution inlined into the propagation loop. The JSC graph contains both implementations too. We disabled concurrent JSC compilation to read each graph separately.

To test whether those decisions matter, D and E each ran 16 more four-way rounds. Each process warmed up with 160 calls and timed 240. The two switches cover different operations. We compare each engine only with its own defaults here.

| Diagnostic setting | Richards time | DeltaBlue time |
|---|---:|---:|
| Bun with polymorphic call inlining disabled | +25.94% | +46.09% |
| Node with Maglev and TurboFan inlining disabled | +133.39% | +432.12% |

These are separate diagnostic runs. All competitive scores use normal settings. The changes above include interactions with later compiler passes and cannot predict an Ibex speedup. An Ibex experiment specializing call frame sizes and argument filling reduced Richards instructions by just 0.24% and increased DeltaBlue instructions by 0.03%. We dropped it. That leaves a more promising experiment. Inline several observed method implementations inside a hot loop so the receiver and its fields can stay in registers across calls. The [x86-64 controls](#what-makes-the-x86-64-loop-faster) point in the same direction. Test failures of the method and receiver guards, mutations and fuel stops alongside performance.

### Fixed work against the same starting revision

All runs check the input hash, result and fuel. Sum process CPU within each round, then take the median paired ratio. Brackets give 95% resampling intervals over complete rotations within each host. The baseline is `4e00e064` and the parent is `b984474c`. Six rounds give just two rotations per machine. Load on the shared minis varied during the measurements.

| Host | Work | Rounds per host | From parent | From baseline |
|---|---|---:|---:|---:|
| M6 JIT, D and F | V8-v7 | 6 | +1.70% [−1.37%, +2.90%] | −26.04% [−27.55%, −25.33%] |
| M6 JIT, D and F | Applications | 24 | +0.09% [−0.44%, +1.21%] | +0.43% [−1.00%, +1.51%] |
| M6 interpreter, D and E | Applications | 30 | −0.65% [−1.77%, +0.19%] | −12.25% [−12.83%, −11.59%] |
| 450b JIT | V8-v7 | 6 | −0.07% [−0.72%, +0.24%] | −0.40% [−0.57%, +0.12%] |
| 450b JIT | Applications | 24 | −0.18% [−0.50%, +0.07%] | −0.52% [−0.79%, −0.10%] |

On E, we repeated three workloads whose CPU times rose in the shorter run on D and F. The table compares 30 rounds against the parent. Instruction counts come from four separate launches per engine for each input.

| Workload | CPU | Retired instructions |
|---|---:|---:|
| fixed-deltablue | +0.63% [−1.17%, +1.87%] | +0.00% |
| fixed-richards | +0.58% [−1.52%, +1.66%] | −0.02% |
| fixed-splay | −0.41% [−2.79%, +2.85%] | +0.01% |

On 450b the final 24-round test put spatial indexing at +2.17% [+1.02%, +2.53%] versus the parent. In 90 additional rounds it measured +1.32% [+1.00%, +1.81%] versus the parent and +1.46% [+1.05%, +2.32%] versus the baseline. React server rendering measured +0.40% [−0.01%, +1.01%] versus the parent in those rounds.

### Competition with Bun 1.5.0 and Node 26.15.1

We rechecked the stable releases on December 21 and verified the runtime and input hashes. A win requires beating both peers in the same round. A majority requires more than half. The upstream V8-v7 table gives median scores, higher is better. D and F ran three balanced rounds each and 450b ran three. The overall score is excluded from item counts.

| V8-v7 | M6 Ibex | Bun | Node | Wins / 6 | 450b Ibex | Bun | Node | Wins / 3 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Richards | 18,593.5 | 77,971.5 | 65,095 | 0 | 46,401 | 45,705 | 37,247 | **2** |
| DeltaBlue | 24,658.5 | 114,437.5 | 153,784 | 0 | 97,908 | 63,453 | 89,147 | **3** |
| Crypto | 34,755.5 | 112,368 | 67,799.5 | 0 | 59,277 | 53,188 | 47,133 | **3** |
| RayTrace | 38,571.5 | 263,880 | 186,181 | 0 | 76,663 | 108,926 | 103,820 | 0 |
| EarleyBoyer | 24,426.5 | 128,455 | 121,553.5 | 0 | 56,004 | 72,397 | 71,649 | 0 |
| RegExp | 44,365 | 33,858 | 20,223.5 | **5** | 18,820 | 18,402 | 10,365 | **3** |
| Splay | 56,889 | 48,301 | 31,501.5 | **4** | 46,246 | 26,028 | 43,141 | **3** |
| NavierStokes | 84,959 | 59,405 | 63,081 | **6** | 68,789 | 43,036 | 48,282 | **3** |
| Score | 36,148 | 85,930.5 | 72,589 | 0 | 53,636 | 47,280 | 46,987 | **3** |

The application table gives median milliseconds inside the timed code, lower is better. Best peer means the faster of the two peer medians for that workload. E ran all six configurations together. 450b ran the current and baseline JIT builds alongside Bun and Node. High-resolution timers, input files, expected outputs and fuel checks match the previous comparison.

| Application | M6 JIT | Wins / 30 | M6 interpreter | Wins / 30 | M6 best peer | 450b JIT | Wins / 32 | 450b best peer |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 6.942 | 7 | 7.318 | 5 | 6.124 | 12.749 | **23** | 12.926 |
| react-dom-ssr | 19.915 | 1 | 19.077 | 1 | 13.078 | 42.777 | 0 | 30.827 |
| edge-api-hono | 3.112 | **23** | 2.873 | **25** | 4.147 | 11.302 | 1 | 9.524 |
| graphql-engine | 26.789 | 0 | 24.974 | 2 | 19.882 | 45.917 | **20** | 46.824 |
| search-etl-minisearch | 23.367 | 5 | 25.916 | 1 | 20.125 | 44.671 | 7 | 42.021 |
| css-linter-postcss | 17.082 | 0 | 15.309 | 0 | 9.407 | 30.158 | 0 | 21.860 |
| prettier-format-js | 63.436 | 0 | 60.390 | 0 | 39.593 | 118.906 | 0 | 99.646 |
| async-sse-pipeline | 3.024 | 2 | 3.032 | 1 | 2.447 | 7.917 | 0 | 5.984 |
| protocols-msgpack-xml-csv | 32.220 | 1 | 36.244 | 0 | 17.237 | 53.293 | 0 | 39.727 |
| spatial-delaunay-rbush | 18.896 | 1 | 29.037 | 0 | 11.881 | 27.180 | 0 | 21.934 |
| exact3-shop-page | 0.146 | **27** | 0.140 | **25** | 0.200 | 0.471 | 11 | 0.457 |
| server-access-log | 0.383 | **21** | 0.375 | **22** | 0.458 | 0.969 | **32** | 1.185 |
| server-position-feed | 0.412 | **23** | 0.613 | 4 | 0.500 | 1.202 | 0 | 0.996 |

The M6 JIT won **3/8 V8-v7 and 4/13 applications**, the M6 interpreter won **3/13 applications**, and the 450b JIT won **6/8 and 3/13**. The earlier field layout won three of six ARM64 rounds on Splay. A single round changed the majority. These counts can move with machine load and which tier the workload reaches.

We also rotated the two peers and three JIT builds in **140 additional rounds** on each architecture for Exact shop. The table gives wins over both peers and changes in internal time. These rounds are separate from the 13-application runs.

| Host | Baseline wins | Parent wins | Current wins | Time vs parent | Time vs baseline |
|---|---:|---:|---:|---:|---:|
| M6 F | 113 | 109 | 120 | −6.87% [−8.65%, −5.34%] | −5.52% [−6.76%, −4.41%] |
| 450b | 70 | 62 | 83 | −9.26% [−10.51%, −7.71%] | −8.22% [−8.79%, −4.66%] |

Exact shop on 450b won only 11/32 rounds when mixed with the full application suite, versus 83/140 in the separate five-engine test. To check the discrepancy, we repeated the isolated workload with the same four engines as the full suite. Ibex won 186/320, with a paired time change of −3.18% [−5.49%, −0.98%] against Bun. We keep all three results separate and use only the full-suite result for the 13-item count.

Across all 13 applications using high-resolution timers on E, internal time changed +0.49% [−1.84%, +1.40%] from baseline with JIT and −14.83% [−15.31%, −13.97%] without. The interpreter used 4.65% more time than the current JIT [+2.93%, +5.40%] overall but had a lower median on Exact shop. These are macOS ARM64 proxies. No phone or tablet was measured.

### Verification and decision

The final ARM64 interpreter passed 249 VM tests. JIT builds passed 308 on ARM64 and 302 on x86-64. All three passed seven focused GC stress tests, three out-of-memory and fuel fuzz tests, the dispatch width check and Clippy. The rebuild on E reproduced the interpreter measured on D byte for byte. With 162 mixed JSON inputs, 76 decimal strings and Map mutations, output agreed with Bun and Node. Fuel agreed across Ibex variants on each host, including with collection stress. The test suite also compares computed and cached lookups through fuel pauses and method replacement.

Continuing is worthwhile for the interpreter and for one specific JIT experiment. On ARM64 Node still scored 6.24× as high as Ibex on DeltaBlue and Bun scored 6.84× as high on RayTrace. The JIT's cumulative improvement on fixed V8 work has yet to produce a broad application gain. Prioritize a guarded loop with several call targets and measure its effect on Richards, DeltaBlue and real application callers. Require a reduction in elapsed time before shipping it.

See [sharedRecordsAndMap in the raw results](./results-js-engines-20261221.json) for the individual times, scores, build hashes, rejected trials, compiler observations and checking scripts.

## Deferring ARM64 wrapper frames

On macOS ARM64, [`1b2c5076`](https://github.com/expo/ibex/commit/1b2c50766a00a8f5c0561ec3064e84928776a43e) lets the JIT finish a chain of method calls without setting up a visible frame for the forwarding method. It checks space for the largest inline path once. If a method changes or a child needs to run separately, the JIT finishes the frame before entering that code. A pause still leaves the guest stack and fuel counter ready for resumption. [LLP 0032.002 §2.2](../llp/0032.002-mixed-tier-call-contract-and-inline-pics.rfc.md#22) describes the checks.

### Richards

Delaying just the register fill and frame publication changed CPU by +0.14% [−0.09%, +5.84%] in 15 rounds on D. Checking the whole chain together saved 4.16% in a first 60 rounds on D and F. We repeated the test with the final binary for 42 rounds on each machine.

| Final Richards comparison | Change in CPU and 95% interval |
|---|---:|
| Previous main `e7d59e2b` | −5.14% [−8.80%, −1.48%] |
| Same executable with `IBEX_JIT_NO_VIRTUAL_WRAPPER=1` | −5.96% [−9.17%, −2.38%] |

Retired instructions fell 3.71% on D and 3.72% on F. Of 17 compiled functions, only the scheduler changed in the code captured on E and F. Its hot code shrank from 9,904 to 9,504 bytes.

### Fixed work and regression checks

The comparison uses identical bytecode, expected answers and fuel totals. D and F each ran six rounds of all eight fixed workloads and 18 rounds of the 13 applications. Each figure is the median paired change in total process CPU. The 95% intervals resample complete rotations within each host. Other builds were active on the minis.

| ARM64 JIT | From previous main | From fixed baseline `4e00e064` |
|---|---:|---:|
| V8-v7 | +2.59% [−1.83%, +6.84%] | −26.89% [−27.90%, −25.02%] |
| Applications | −0.96% [−6.00%, +2.34%] | −1.15% [−5.04%, +3.21%] |

The short suite run put EarleyBoyer up 5.09% and NavierStokes up 8.10% against the parent. Retired instructions changed by less than 0.05% on both machines. On E and F all 16 captured EarleyBoyer functions and all nine NavierStokes functions matched byte for byte with the optimization on, off and in the parent. In 24 more rounds per machine the changes from the parent were −1.21% [−3.49%, +1.13%] and +0.23% [−2.63%, +6.30%], respectively.

The release executable on 450b matched the previous main by SHA-256. It passed three fixed rounds and six application rounds. ARM64 passed 265 compiler tests and 10 integration tests. On x86-64 the counts were 887 and 11. Both passed Clippy. All 11 ARM64 forwarding tests also passed with collection stress and separately with deferred frames disabled. The extended test replaces the wrapper method and compares output and pause points across twelve fuel budgets.

### Competition on the shared M6 minis

Bun 1.5.0 and Node 26.15.1 were the latest stable releases checked on December 21. These upstream V8-v7 scores are medians from three rounds each on D and F. Higher scores win. A win requires beating both peers in the same round.

| V8-v7 | Ibex | Bun | Node | Wins / 6 |
|---|---:|---:|---:|---:|
| Richards | 18,147 | 68,733 | 51,244.5 | 0 |
| DeltaBlue | 22,185.5 | 99,864.5 | 136,649.5 | 0 |
| Crypto | 32,722.5 | 89,856 | 58,377.5 | 0 |
| RayTrace | 33,377.5 | 205,199 | 166,312.5 | 0 |
| EarleyBoyer | 23,384 | 99,122 | 97,089.5 | 0 |
| RegExp | 40,857.5 | 26,440 | 18,629 | 5 |
| Splay | 46,715 | 42,792.5 | 37,011.5 | 2 |
| NavierStokes | 77,168 | 52,899 | 54,435.5 | 6 |
| Score | 32,642.5 | 72,943.5 | 64,719.5 | 0 |

For applications, E ran 30 rounds including the current and baseline interpreter builds. A second comparison on E and F ran 30 rounds each with the previous JIT in place of the two interpreters. These are median internal milliseconds from the second comparison. Lower times win. The last column gives the current interpreter’s wins from the first comparison.

| Application | JIT | Bun | Node | JIT wins / 60 | Interpreter wins / 30 |
|---|---:|---:|---:|---:|---:|
| react-tsx-native | 8.914 | 7.965 | 16.674 | 21 | 13 |
| react-dom-ssr | 24.859 | 20.137 | 22.627 | 10 | 3 |
| edge-api-hono | 4.369 | 5.803 | 5.998 | 46 | 24 |
| graphql-engine | 30.706 | 31.563 | 31.486 | 16 | 5 |
| search-etl-minisearch | 28.499 | 32.126 | 43.585 | 29 | 10 |
| css-linter-postcss | 19.986 | 16.259 | 15.533 | 9 | 1 |
| prettier-format-js | 74.272 | 54.108 | 55.653 | 6 | 3 |
| async-sse-pipeline | 3.496 | 2.742 | 5.382 | 13 | 14 |
| protocols-msgpack-xml-csv | 40.059 | 27.443 | 34.071 | 2 | 0 |
| spatial-delaunay-rbush | 20.973 | 14.912 | 21.250 | 9 | 0 |
| exact3-shop-page | 0.191 | 0.294 | 0.530 | 47 | 25 |
| server-access-log | 0.434 | 0.474 | 0.868 | 50 | 25 |
| server-position-feed | 0.466 | 0.607 | 1.121 | 44 | 10 |

The JIT won a strict majority on **2/8 V8-v7 and 4/13 applications**. The interpreter won **3/13 applications**. Splay won two of six rounds, down from four in the preceding comparison. Its fixed work changed −1.59% [−5.32%, +1.33%] from the parent. With high background load and six observations, the change in wins is inconclusive. MiniSearch won 15 of 30 rounds on E and 29 of 60 in the repeat. Its separate medians favor Ibex in the repeat, but that does not translate into a majority of paired wins.

Across the applications the JIT’s internal time changed +0.65% [−1.37%, +2.93%] from previous main and +0.60% [−0.95%, +1.94%] from baseline. The first comparison measured +1.65% [+0.20%, +4.33%] from baseline with JIT and −16.18% [−17.58%, −13.57%] without. The no-JIT release is unchanged. These macOS measurements leave iOS and Android performance unverified.

### What to pursue

Further JIT work looks worthwhile if it can eliminate the separate task call in the [scheduler profile](#where-the-arm64-jit-spends-time-on-richards-and-deltablue). A compiler that can inline several observed method bodies could keep more fields in registers. Node scored 6.16× as high on DeltaBlue and Bun scored 6.15× as high on RayTrace. Deferring a frame alone cannot close those gaps. The application results give no evidence of a broad JIT win since baseline.

We dropped a comparison rewrite that prevented the compiler from recognizing a whole string distance loop. MiniSearch used 8.42% more CPU on F and 5.49% more on 450b. Reusing the interpreter’s Map lookup on 450b saved 2.11% on MiniSearch but changed suite CPU by +0.20% [−0.20%, +0.73%]. Training the interpreter’s C code on 26 separate fixtures raised application CPU 12.53% on E. Retaining separate dispatch branches and disabling outlining still cost 13.57%.

The [raw results](./results-js-engines-20261221.json) under `deferredWrapper` include hashes, samples, controls and test counts.

## ARM64 method returns and adjacent fields

[Commit `d7e751ca`](https://github.com/expo/ibex/commit/d7e751ca6a54a3e168b76565736fcb145b1d4b76) adds two optimizations to the macOS ARM64 JIT. The E and F minis each ran 42 paired rounds against main at `1bc69915` and against the same executable with both changes disabled. Lower CPU is better. Brackets give 95% bootstrap intervals over complete rotations within each host.

| Fixed work | CPU vs parent | CPU vs disabled | Retired instructions vs parent, E / F |
|---|---:|---:|---:|
| Richards | −5.10% [−5.68%, −4.00%] | −4.91% [−5.43%, −3.94%] | −3.91% / −3.97% |
| Splay | −5.79% [−7.95%, −4.20%] | −5.15% [−5.74%, −3.33%] | −0.28% / −0.28% |

**Richards.** In one checked, untimed run, 691 of 2,328 handler calls had no input, a nonempty first list and an empty second list, then suspended. Another 232 removed an item from the first list. The ARM64 compiler can now follow a second read-only branch to the same return and carry the old link through an indexed update. The comparison must use two packed integers. A layout change, getter or possible old-to-young reference takes the existing fallback. See [LLP 0032.002](../llp/0032.002-mixed-tier-call-contract-and-inline-pics.rfc.md) §2.2.

On D, the second path alone saved 5.46% in 24 paired rounds. A separate 36-round trial gave −1.14% [−5.07%, +0.78%] for adding link replacement. Its incremental timing remains uncertain. The scheduler grew from 9,504 to 11,552 hot bytes. With both changes disabled, the one remaining instruction difference from the parent was the width of the store that saves the receiver offset.

**Splay.** Objects can store a field in two adjacent slots depending on insertion order. If the two expected layout IDs differ by a power of two, a masked subtraction both checks the ID and selects the slot. The JIT still checks capacity, object kind and the write barrier. See [LLP 0032.002](../llp/0032.002-mixed-tier-call-contract-and-inline-pics.rfc.md) §2.3. The hot tree operation shrank from 5,760 to 5,616 bytes. Independent testing on F gave −6.32% [−9.05%, −2.77%] against the parent across 96 rounds. The much smaller change in instruction count leaves the source of the cycle savings less certain.

### Cumulative results at fixed work

We kept the bytecode, checksums and fuel totals from `4e00e064`. E and F each ran six rounds of all eight fixed workloads and 18 of all 13 applications. Totals sum process CPU within each round before comparison. The first fixed sweep has only two complete rotations per host. The minis also ran other builds during testing.

| M6 JIT | CPU vs parent | CPU vs fixed baseline |
|---|---:|---:|
| All eight V8 workloads | −0.43% [−1.30%, +2.04%] | −29.30% [−29.64%, −28.53%] |
| Richards | −3.97% [−4.90%, −3.63%] | −46.54% [−47.33%, −46.13%] |
| DeltaBlue | +2.22% [+0.74%, +5.00%] | −52.90% [−54.27%, −51.59%] |
| RayTrace | +0.14% [−3.19%, +0.56%] | −20.70% [−22.57%, −19.87%] |
| Splay | −6.06% [−7.21%, −2.61%] | −6.72% [−11.89%, −3.28%] |
| All 13 applications | −1.04% [−3.35%, +0.53%] | +0.38% [−0.62%, +3.19%] |

The two focused gains reproduced on both minis. The full JIT suite and application totals did not establish a change from the parent. D and E independently captured the generated code for all 21 inputs. Only the scheduler and the tree operation differed in the saved buffers. Some inputs had no saved buffers. The initial DeltaBlue slowdown did not reproduce in 24 more rounds on D, which gave −1.94% [−4.28%, +4.35%] against the parent.

E repeated the eight workloads for 15 rounds, with a CPU change of +0.19% [−2.37%, +1.87%] against the parent. In 60 more rounds per host on D and E, the four shorter applications together changed −0.20% [−3.14%, +1.70%]. These repeats used the same executable with the new paths disabled as a third control.

### Competition with Bun 1.5.0 and Node 26.15.1 on M6

The latest stable releases were rechecked December 21. E and F each ran three rotations of the complete V8-v7 suite. Scores below are medians, higher is better. A win requires beating both peers in the same round. Ibex won a strict majority on **3/8 workloads**.

| V8-v7 | Ibex | Bun | Node | Wins / 6 |
|---|---:|---:|---:|---:|
| Richards | 16,324 | 75,085.5 | 54,534.5 | 0 |
| DeltaBlue | 19,157.5 | 122,169.5 | 151,390.5 | 0 |
| Crypto | 28,178 | 94,951 | 62,378 | 0 |
| RayTrace | 29,991.5 | 179,225.5 | 152,401 | 0 |
| EarleyBoyer | 19,425 | 112,493 | 94,778 | 0 |
| RegExp | 37,396 | 31,988 | 16,100.5 | 4 |
| Splay | 48,353 | 43,728 | 24,758.5 | 4 |
| NavierStokes | 76,129 | 54,092 | 55,249 | 5 |
| Score | 31,959 | 77,687 | 61,061.5 | 0 |

**Splay is still contested.** D filtered the suite to Splay and ran 16 additional rotations with the parent included. The paired score improved +8.07% [+4.50%, +18.35%] from the parent, but Ibex beat both peers in only 2/16 rounds. The medians were 46,511 for Ibex, 40,803 for Bun and 55,915 for Node. These isolated results stay separate from the full suite.

D ran 30 rotations across the 13 applications with the current and fixed Ibex JIT and interpreter builds. These are median internal milliseconds. Lower is better. The JIT won **4/13** applications and the interpreter **3/13**. MiniSearch split its rounds evenly despite its favorable median.

| Application | JIT | Interpreter | Bun | Node | JIT wins / 30 | Interpreter wins / 30 |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 8.389 | 8.415 | 8.159 | 19.369 | 10 | 9 |
| react-dom-ssr | 24.686 | 21.752 | 18.779 | 26.913 | 2 | 6 |
| edge-api-hono | 4.332 | 4.168 | 6.418 | 5.819 | 20 | 25 |
| graphql-engine | 32.289 | 31.867 | 32.150 | 35.070 | 6 | 10 |
| search-etl-minisearch | 27.646 | 34.032 | 30.401 | 41.616 | 15 | 11 |
| css-linter-postcss | 19.218 | 18.676 | 12.737 | 14.970 | 4 | 3 |
| prettier-format-js | 76.746 | 76.183 | 67.404 | 64.940 | 4 | 5 |
| async-sse-pipeline | 3.563 | 3.659 | 3.427 | 5.897 | 12 | 10 |
| protocols-msgpack-xml-csv | 40.101 | 43.817 | 24.967 | 32.207 | 3 | 3 |
| spatial-delaunay-rbush | 22.361 | 33.374 | 18.080 | 23.347 | 2 | 0 |
| exact3-shop-page | 0.200 | 0.190 | 0.325 | 0.525 | 21 | 23 |
| server-access-log | 0.431 | 0.445 | 0.586 | 1.110 | 19 | 20 |
| server-position-feed | 0.500 | 0.704 | 0.706 | 1.381 | 20 | 12 |

Across all applications, internal time since the fixed baseline changed +3.44% [−3.90%, +5.84%] with JIT and −16.14% [−19.22%, −11.20%] without. On Exact shop, interpreter time fell 13.62% [4.76%, 18.03%] from the fixed baseline. Compared with the current JIT, interpreter time differed by −8.16% [−13.40%, −5.53%] on shop and +0.95% [−5.71%, +8.28%] over all 13. These are Mac measurements. They leave the Android decision open.

No interpreter change shipped in this commit. On E, combining the object header check and property-cache probe cost +0.86% [+0.54%, +1.19%] across 13 apps. Handing the result to the next property read changed CPU by +0.19% [−6.54%, +6.35%] and increased retired instructions on all 13. We dropped both experiments.

### What the x86-64 comparison isolates

On 450b, disabling the second return and all the optimizations that depend on it increased Richards CPU by 307%. Disabling indexed stores alone increased Splay CPU by 9.92%. Neither figure predicts the improvement on ARM64. The x86-64 compiler can fold more of the enclosing methods.

The larger gap is DeltaBlue. Node scored **7.90×** as high as Ibex in the ARM64 suite. On 450b the broad `IBEX_JIT_NO_BASELINE` switch raised DeltaBlue CPU by 758% over 12 paired rounds, compared with 3.31% on RayTrace. The switch affects several decisions in the [JIT driver](../crates/ibex-ssa/src/driver_jit.rs). We used a separate diagnostic build to distinguish two of them.

* **Whole function** skips the x86-64 baseline compiler’s function selection and warmup. This tier can compile functions the optimizing compiler would decline.
* **Method loop** skips the [candidate check](../crates/ibex-ssa/src/arch/x86_64_baseline/access/loop_methods.rs) that delays compilation for more feedback and sends eligible method loops to the optimizing compiler.

The table reports median CPU changes against the same executable with normal selection. We used eight four-way rounds for DeltaBlue and 12 for the apps. Positive numbers mean a slowdown. Effects overlap.

| 450b workload | Whole function off | Method loop off | Both off |
|---|---:|---:|---:|
| DeltaBlue | +2.51% | +571.65% | +730.51% |
| react-tsx-native | +38.80% | +1.00% | +37.87% |
| graphql-engine | +6.17% | −0.16% | +6.01% |
| search-etl-minisearch | +22.91% | −1.06% | +22.47% |
| prettier-format-js | +16.99% | +0.24% | +17.01% |
| protocols-msgpack-xml-csv | +37.18% | −0.33% | +37.47% |
| Five apps together | +21.26% | −0.13% | +20.99% |

The two results point to different work. **Prioritize method loops on ARM64 for DeltaBlue.** In a separate trace, disabling that check removed four optimizing compilations from 450b, for functions 39, 66, 83 and 85. ARM64 already compiled 39, 83 and 85. Compare which calls remain inside those functions and which receiver checks repeat on each iteration. The [earlier Bun and Node traces](#where-the-arm64-jit-spends-time-on-richards-and-deltablue) show both engines inlining multiple implementations.

**For applications, test whole-function compilation on React TSX and protocols first.** On 450b these workloads were especially sensitive to that tier. Disabling only compiled loop regions in a separate ten-round trial cost 16.77% across the five applications and 0.39% on DeltaBlue. These are measurements of x86-64 behavior. For Exact without JIT, improving interpreter dispatch remains a separate problem.

### Checks and data for the ARM64 comparison

All three M6 minis built the same release executable. D and F each passed 267 library tests and 10 integration tests. Separate focused runs passed with GC stress enabled, with deferred frames disabled and with the new optimizations disabled. The new test exercises an inline global and an overflow fallback, comparing output and fuel pauses against the interpreter. On 450b the release executable was byte-identical to the parent. Its 888 library tests and 11 integration tests passed. Clippy passed on all three testing hosts. The [Linux workspace job on the parent commit](https://github.com/expo/ibex/actions/runs/50803326213/job/156782713313) failed in `brands::addon_libuv_inheritance_and_shutdown`.

The [raw results](./results-js-engines-20261221.json) under `armForwardAndSlots` include input and binary checks, paired rounds, peer scores, diagnostic switches, the temporary driver changes and test counts.

## ARM64 arithmetic in visitor loops

[The change](https://github.com/expo/ibex/commit/01c7b8d0ca548ebd9f2e23a68fb88d25b87ea83f) lets a compiled loop handle two kinds of row. One copies a field. The other computes `source × factor + bias` and stores it in another record. The ARM64 compiler now shares the [bytecode checks](../crates/ibex-ssa/src/arch/copy_walk.rs) with x86-64. The [runtime guards](../crates/ibex-ssa/src/arch/aarch64/forward/transfer.rs) recheck the inputs on every row, including when a previous store changed the factor or bias. An unexpected type, an out-of-range result or insufficient fuel returns control at the first uncommitted row.

Two separate problems had prevented this. The first calls showed a field copy before the compiler saw the arithmetic method. Waiting for more feedback alone cost 0.65% more instructions. A failed guard in the inverse calculation still ruled out the entire method. A diagnostic build overlooking all earlier failures saved 12.82% of instructions. The shipped code only disregards failures confined to the inverse assignment, which it never executes inline. A user-specified compilation threshold still takes precedence.

### Fixed work on three M6 minis

Each mini ran 24 rounds of fixed DeltaBlue with the [parent](https://github.com/expo/ibex/commit/61f9e5b7e8ffaabdb3c743ab8ba76d020ecadf65), the new JIT, the new JIT with `IBEX_JIT_NO_AFFINE_WALK=1`, and the [fixed baseline](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743). All three minis produced byte-identical JIT builds. Negative numbers mean less work or time. The instruction counts come from six separate runs per build on each host.

| Mini | CPU vs parent, 95% interval | CPU vs disabled | CPU vs baseline | Instructions vs parent |
| --- | ---: | ---: | ---: | ---: |
| D | −11.41% [−14.39%, −8.24%] | −9.56% | −54.97% | −12.68% |
| E | −10.85% [−14.45%, −7.18%] | −11.65% | −56.34% | −12.63% |
| F | −10.33% [−10.91%, −8.53%] | −9.51% | −57.39% | −12.59% |

Across all 72 rounds, CPU changed by **−10.78% [−11.89%, −8.72%]** against the parent and **−10.32% [−12.30%, −9.03%]** against the disabled path. Wall time changed by **−9.38% [−10.76%, −7.22%]** against the parent. Since baseline, CPU changed by **−56.92% [−57.53%, −55.96%]**.

D and E ran six full fixed rounds and 18 application rounds each with JIT. On 450b we ran six and 12 respectively. We summed process CPU across each suite before comparing builds within a round. These are median changes and 95% intervals from 4,000 bootstrap draws resampling complete engine rotations within each host. The full fixed sweep has only two rotations per host. Its intervals understate the variation between sessions.

| Suite | CPU vs parent | CPU vs baseline |
| --- | ---: | ---: |
| M6 fixed V8 | −3.90% [−5.18%, −1.18%] | −28.70% [−29.07%, −27.29%] |
| M6 applications | −1.88% [−2.90%, −0.70%] | −0.38% [−2.30%, +0.80%] |
| 450b fixed V8 | −0.69% [−1.46%, −0.28%] | +0.06% [−0.29%, +0.29%] |
| 450b applications | +0.53% [+0.01%, +1.44%] | +0.08% [−0.15%, +0.58%] |

Of 16 saved DeltaBlue functions, only the loop in function 92 changed on D and E. Its hot code grew from 2,688 to 3,808 bytes. The saved code from the parent and disabled versions matched on all 21 inputs on both minis. No other workload showed a change in its saved code, and six produced no buffers. Treat the apparent application gain from the parent cautiously. JIT application CPU was flat against baseline. On 450b only the absolute call addresses in two buffers varied. Another 60 application rounds there gave +0.10% [−0.08%, +0.53%] overall. PostCSS rose 1.42% and GraphQL rose 1.04% in that repeat. Another 24 fixed DeltaBlue rounds gave +0.59% [−0.12%, +0.66%].

### Upstream and application scores

Bun 1.5.0 and Node 26.15.1 were the latest stable versions checked on December 21. The V8-v7 table uses three balanced rounds per host on D and E. Scores are medians, higher is better. A win means beating both competitors in the same round. The machines were shared and load varied sharply. Use the paired tests above to measure the change.

| V8-v7 | Ibex JIT | Bun | Node | Wins |
| --- | ---: | ---: | ---: | ---: |
| Richards | 15,261.5 | 56,728.5 | 54,199.5 | 0/6 |
| DeltaBlue | 21,081.5 | 77,860.5 | 119,194 | 0/6 |
| Crypto | 29,272.5 | 73,388.5 | 47,998 | 0/6 |
| RayTrace | 31,788 | 159,504.5 | 124,762 | 0/6 |
| EarleyBoyer | 19,445 | 86,973.5 | 84,864 | 0/6 |
| RegExp | 36,895 | 25,114 | 16,250.5 | 5/6 |
| Splay | 46,551.5 | 36,092.5 | 25,657.5 | 3/6 |
| NavierStokes | 73,458 | 51,540.5 | 44,276 | 6/6 |
| Score | 28,310.5 | 60,369 | 51,389 | 0/6 |

Running just DeltaBlue under the upstream timer in 15 more rounds each on D and F gave a score change of **+4.38% [−0.69%, +5.76%]** against the parent and **+113.40% [+101.50%, +127.26%]** against baseline. The parent comparison was inconclusive. The median paired score rose 0.91% on D and 11.06% on F. Ibex won 0/30 against both peers. This test filtered the suite list before warmup and kept the original timer.

E ran 30 rounds per application with six engines including both baseline builds. Times are internal milliseconds, lower is better. Each build's total is the median of the per-round sum. The two win columns count rounds beating both peers. The JIT won a majority on 4 of 13 applications. The interpreter won a majority on the same applications except the position feed.

| Application | JIT | Interpreter | Bun | Node | JIT wins | Interpreter wins |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| React TSX | 7.914 | 7.799 | 6.393 | 12.706 | 4/30 | 3/30 |
| React DOM SSR | 19.636 | 18.832 | 13.377 | 17.694 | 2/30 | 2/30 |
| Hono | 3.300 | 3.855 | 4.587 | 5.440 | 21/30 | 23/30 |
| GraphQL | 27.638 | 25.927 | 21.573 | 23.170 | 5/30 | 5/30 |
| MiniSearch | 23.219 | 26.959 | 22.198 | 28.558 | 10/30 | 6/30 |
| PostCSS | 17.040 | 17.520 | 11.816 | 11.328 | 2/30 | 2/30 |
| Prettier | 68.806 | 66.303 | 43.787 | 46.793 | 1/30 | 1/30 |
| Async SSE | 3.895 | 3.915 | 2.573 | 4.247 | 2/30 | 4/30 |
| Protocols | 35.791 | 40.885 | 21.404 | 21.667 | 3/30 | 1/30 |
| Spatial | 19.112 | 28.674 | 12.148 | 14.860 | 3/30 | 0/30 |
| Exact shop | 0.192 | 0.156 | 0.219 | 0.369 | 22/30 | 25/30 |
| Access log | 0.389 | 0.415 | 0.486 | 0.841 | 25/30 | 23/30 |
| Position feed | 0.505 | 0.750 | 0.530 | 0.961 | 18/30 | 1/30 |
| Total | 229.318 | 240.157 | 179.124 | 186.218 | 1/30 | 0/30 |

Since baseline, total application time changed by −0.37% [−2.25%, −0.04%] with JIT and −15.48% [−16.86%, −13.05%] without. The rebuilt interpreter matched the preceding executable byte for byte. Its cumulative improvement includes MiniSearch at −46.02% and Exact shop at −10.35%. These are Mac results. We did not measure iOS or Android hardware.

### Which method calls account for the difference

In [earlier traces](#where-the-arm64-jit-spends-time-on-richards-and-deltablue), both V8 and JavaScriptCore inlined several implementations at one call. On the Ibex parent build the interpreter dispatch function accounted for 19.8% of 33,684 DeltaBlue samples on D and 9.5% of 9,901 on 450b. The visitor loop and arithmetic method together accounted for 16.7% on D and 2.6% on 450b. These approximate profiles sample the entire process every 251 microseconds, including startup and compilation.

Forcing four additional functions through ARM64 optimizing compilation raised CPU by 8.73% in a short trial. On 450b we instead cleared the [method plans](../crates/ibex-ssa/src/arch/x86_64_baseline/access/loop_methods.rs) for three callers after the compiler accepted them. Traces confirmed all three still compiled. Total DeltaBlue CPU rose **554.37%**, or **6.54×** the original time. Disabling them individually gave +212.29% for `satisfy`, +55.31% for `makePlan` and +46.83% for `addPropagate`. The x86-64 trials used two complete rotations. Effects overlap and include downstream compiler decisions.

We then removed one call site at a time in three 12-round trials on 450b. The table shows selected changes in whole-workload CPU. The values cannot be added or used to forecast ARM64 gains.

| Caller | Omitted method handling | CPU change |
| --- | --- | ---: |
| `satisfy` | `chooseMethod` | +40.42% |
| `satisfy` | `markInputs` | +48.97% |
| `satisfy` | `output` | +46.11% |
| `makePlan` | First `output` | +40.65% |
| `addPropagate` | First or second `output`, separately | +44.93% or +44.18% |
| `addPropagate` | `recalculate` | +9.94% |

Removing the middle `output` plan in `makePlan` left an unbound label in the experimental compiler. That function fell back, so we excluded the number from the table. The diagnostic switches and function IDs are absent from production code. The next ARM64 experiment should keep the selected output object available across checks and field writes, with guards for multiple receiver layouts and invalidation on a call that can change the selection.

### Interpreter and application experiments

The interpreter spent roughly half the samples in dispatch on both Exact shop and React TSX. Combining closure and register setup raised interpreter CPU 2.29% on E. With JIT on F it first saved 2.57% but a 44-round repeat was inconclusive and GraphQL rose 3.13%. Single-pass literal initialization changed interpreter CPU by +0.12%. Combining a key lookup, type test and two-field projection changed CPU by +1.27% across GraphQL, Exact shop and React DOM. We dropped all three experiments. MiniSearch is still close to Bun with JIT. Before this change dispatch accounted for 44.1% of its samples on F and 16.0% on 450b. One optimized loop took 8.6% of the x86 samples and had no corresponding saved ARM64 buffer.

The [raw results](results-js-engines-20261221.json) under `armAffineWalk` contain the measurements, input and binary checks, profile counts and diagnostic flags. All fixed comparisons checked answers and fuel. The ARM64 walk test matched the interpreter across 14 fuel budgets, including method replacement, aliasing, getters, frozen objects and overflow. E and F each passed 268 library and 10 integration tests, with 13 forward tests repeated under GC stress and with each path disabled separately. On 450b, 888 library and 11 integration tests passed. Clippy passed on all three test hosts. The [Linux workspace job on the parent](https://github.com/expo/ibex/actions/runs/50809356244/job/156803179188) failed in the standalone test `brands::addon_libuv_inheritance_and_shutdown`.

## Reusing numeric callback results on ARM64

[The interpreter change](https://github.com/expo/ibex/commit/ece1ce61225beb6abbf3d439736caae956624290) saves the last result of a small arithmetic function that unpacks numeric fields from an object. It checks the current arguments, properties and any native math method before reusing a result. In an instrumented MiniSearch run, 45,941 calls reused a result and 258 produced a new entry. One call used ordinary dispatch. The optimization has no workload names, function IDs or benchmark constants.

### Where to put the check

Testing at call entry saved 5.85% on MiniSearch but cost 2.01% on the protocols workload in 180 paired rounds on D and E. Checking only larger calls still cost 2.48% on protocols in F’s 36-round suite. The final implementation runs when the callee starts unpacking the object. Ordinary dispatch creates the frame, charges fuel and executes the original return instruction.

All three M6 minis ran 90 focused rounds each. MiniSearch CPU changed **−4.56% [−5.43%, −3.94%]** and protocols changed +0.15% [−0.63%, +0.87%] against the [parent](https://github.com/expo/ibex/commit/310ad08cac55d32bdbf3490d5ebf547ed71cc8fe). Retired instructions on MiniSearch fell about 3.8% on every mini. The 36 full-suite rounds per mini gave **−0.90% [−1.60%, −0.47%]** across 13 apps. An early PostCSS slowdown prompted 120 more rounds each on E and F. PostCSS changed +0.15% [−0.09%, +0.40%] and Exact shop changed −0.14% [−0.85%, +0.41%] in those repeats.

### Progress against the fixed baseline and peers

CPU columns give the median paired change for the ARM64 interpreter, with lower values better. They include process startup. Wins use internal workload time in a separate run. A win requires beating Bun 1.5.0 and Node 26.15.1 in the same round. E and F ran 35 balanced rounds each and 450b ran 32. The arrow shows the parent and current interpreter wins. All executable, bytecode, answer and fuel checks are in the [raw results](results-js-engines-20261221.json) under `numericInputs`.

| Application | CPU vs parent | CPU vs `4e00e064` | M6 interpreter /70 | M6 JIT /70 | 450b JIT /32 |
|---|---:|---:|---:|---:|---:|
| `react-tsx-native` | +0.01% | −1.45% | 17 → 19 | 20 | 20 |
| `react-dom-ssr` | −0.08% | −9.31% | 6 → 9 | 7 | 0 |
| `edge-api-hono` | −0.52% | −4.66% | 60 → 61 | 59 | 1 |
| `graphql-engine` | −0.34% | −6.67% | 12 → 16 | 10 | 23 |
| `search-etl-minisearch` | −5.15% | −45.53% | 13 → 17 | 18 | 3 |
| `css-linter-postcss` | +0.30% | −11.36% | 4 → 2 | 3 | 0 |
| `prettier-format-js` | −1.50% | −7.56% | 5 → 5 | 3 | 0 |
| `async-sse-pipeline` | +0.60% | +1.45% | 20 → 21 | 21 | 0 |
| `protocols-msgpack-xml-csv` | +0.42% | −8.66% | 1 → 2 | 5 | 0 |
| `spatial-delaunay-rbush` | −0.40% | −3.31% | 0 → 0 | 6 | 0 |
| `exact3-shop-page` | −1.11% | −5.96% | 62 → 63 | 59 | 15 |
| `server-access-log` | +0.09% | +0.07% | 55 → 53 | 57 | 30 |
| `server-position-feed` | +1.08% | −0.94% | 17 → 14 | 55 | 0 |

The interpreter won a majority on **3/13** apps, compared with 3/13 on the parent. The JIT won **4/13** on M6 and **3/13** on 450b. Both JIT release executables have the same SHA-256 as their parents. Their win counts vary with host conditions. The interpreter’s total internal time changed −1.08% [−1.39%, −0.63%] against the parent and −15.76% [−16.71%, −15.50%] since `4e00e064`.

MiniSearch’s internal time fell **5.87%** against the parent and **49.06%** against the fixed baseline. The new interpreter beat both peers in 17 of 70 rounds. The position feed took 2.35% longer in the peer run. Another 320 pairs on each mini gave −0.01% [−0.15%, +0.11%]. MiniSearch median milliseconds show why shared host load matters. E started at a one-minute load average of 5.34 and F at 47.95.

| Mini | Parent interpreter | Current interpreter | JIT | Bun | Node |
|---|---:|---:|---:|---:|---:|
| E | 20.77 | 19.59 | 18.24 | 15.07 | 21.40 |
| F | 35.52 | 32.91 | 30.96 | 32.55 | 44.13 |

### What the compiler still misses

On 450b, Exact shop came closest to another win. Its median of 0.453 ms trailed Bun at 0.450 ms and beat Node at 0.747 ms. Ibex won 15 of 32 rounds. On M6, MiniSearch had the smallest gap among the remaining JIT losses by pooled median, 3.65% behind Bun.

The JIT’s total internal application time changed +0.69% [+0.10%, +0.93%] against the fixed baseline on M6 and −0.02% [−0.26%, +0.64%] on 450b. Both JITs compiled the arithmetic callback. Only the x86 trace showed the caller’s iterator loop incorporating the callback and its conditional update. In 54 MiniSearch rounds across six balanced rotations on 450b, switching off iterator lookups added **19.75%** CPU. Switching off numeric callback compilation inside that loop added **10.51%**, and removing the update added **6.07%**. These effects overlap. The next ARM64 experiment should compile the lookup, arithmetic and update together, resuming after each completed iterator step on a failed guard.

On ARM64, inlining a boolean predicate and a conditional assignment in DeltaBlue reduced instructions by 2.20%. The CPU change was −1.48% [−8.45%, +1.86%] over 15 rounds. We left that experiment out. The [previous upstream V8-v7 comparison](#arm64-arithmetic-in-visitor-loops) still applies to the unchanged JIT binaries.

### V8-v7 interpreter checks

Each of the eight fixed workloads ran four times per interpreter build on one of the three minis. Retired instructions changed by at most 0.05% from the parent. We repeated all four workloads whose initial CPU medians rose by more than 2%, using a different mini and alternating run order. The first column of changes compares medians. Repeats use median paired changes with 95% bootstrap intervals. These fixed inputs measure CPU for equal work and do not produce upstream scores.

| Workload | First mini | First CPU change | Repeat mini | Pairs | Repeat CPU change | Repeat instructions |
|---|---|---:|---|---:|---:|---:|
| Crypto | E | +2.16% | F | 10 | +0.53% [−7.15%, +3.22%] | −0.01% |
| DeltaBlue | F | +2.59% | D | 14 | −1.16% [−2.65%, +2.36%] | −0.03% |
| RayTrace | D | +5.88% | E | 16 | +0.86% [−0.85%, +3.74%] | +0.01% |
| RegExp | D | +8.14% | E | 16 | +3.04% [−1.07%, +9.96%] | 0.00% |

All four repeat intervals cross zero. The RegExp measurements in particular still allow a material slowdown.

### Verification

The numeric callback test varies seven fuel budgets, including single-step execution. It compares normal dispatch against the optimized path through field changes, signed zero, NaN, coercion, global and method replacement, getters and exceptions. D and E each passed 250 VM library tests, F passed 309 and 450b passed 303. All four passed the bytecode handler check, three memory and fuel tests, seven tests under GC stress and Clippy. The ARM64 dispatch translation unit compiled against iPhoneOS and Android API 24, and both objects contained the new helper. These are build checks. The ARM64 timing results come from the minis.

## Iterator and typed array experiments

[Main at `b86f89bb`](https://github.com/expo/ibex/commit/b86f89bb5bd4522a809e6a4486b85a5172957a45) remains the measured release. We tested the changes in separate builds and kept all of them out of main. Negative changes in time favor Ibex.

### Current standings

Each of the three M6 minis ran 35 rounds of all 13 applications. The Linux x86-64 machine 450b ran 32. We rechecked stable releases on December 21 and used Bun 1.5.0 and Node 26.15.1. Ibex wins a round when its internal time is lower than both peers’ times. It wins the workload with a strict majority of rounds. Medians in milliseconds pool the individual rounds. The totals use the median of the per-round sums.

| Application | M6 JIT | M6 no JIT | M6 Bun | M6 Node | JIT wins / 105 | No JIT wins / 105 | 450b JIT | 450b Bun | 450b Node | JIT wins / 32 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| React TSX | 6.177 | 6.079 | 4.473 | 8.854 | 28 | 27 | 12.955 | 12.918 | 29.507 | 14 |
| React DOM SSR | 14.863 | 13.863 | 9.761 | 12.324 | 4 | 7 | 42.855 | 30.309 | 37.786 | 0 |
| Hono | 2.768 | 2.631 | 2.881 | 3.208 | 99 | 104 | 11.288 | 9.523 | 13.570 | 1 |
| GraphQL | 20.188 | 19.486 | 14.096 | 14.442 | 6 | 9 | 45.874 | 46.039 | 51.170 | 19 |
| MiniSearch | 17.142 | 18.257 | 14.378 | 19.799 | 17 | 17 | 44.350 | 41.713 | 57.458 | 4 |
| PostCSS | 12.550 | 11.669 | 7.028 | 7.342 | 0 | 0 | 30.153 | 22.298 | 31.517 | 0 |
| Prettier | 48.132 | 45.982 | 29.476 | 28.500 | 0 | 0 | 118.956 | 100.611 | 98.827 | 0 |
| Async SSE | 2.578 | 2.542 | 1.862 | 2.540 | 27 | 27 | 7.928 | 5.918 | 9.221 | 0 |
| Protocols | 24.573 | 27.932 | 12.666 | 14.601 | 0 | 0 | 53.411 | 39.743 | 53.827 | 0 |
| Spatial | 14.516 | 22.432 | 8.751 | 10.796 | 1 | 0 | 27.213 | 21.693 | 33.858 | 0 |
| Exact shop | 0.137 | 0.129 | 0.162 | 0.237 | 92 | 102 | 0.447 | 0.453 | 0.772 | 17 |
| Access log | 0.315 | 0.316 | 0.330 | 0.541 | 100 | 101 | 0.966 | 1.189 | 1.985 | 32 |
| Position feed | 0.334 | 0.495 | 0.373 | 0.673 | 100 | 23 | 1.201 | 1.005 | 1.768 | 0 |
| Total | 164.127 | 171.705 | 106.574 | 123.279 | 0 | 0 | 399.164 | 336.871 | 420.668 | 0 |

The M6 JIT won Hono, Exact shop, access log and position feed. The interpreter won the first three. Without JIT, Exact shop won 102 of 105 rounds and its internal time fell 11.71% from the fixed baseline. MiniSearch fell 48.76% without JIT but still won just 17 of 105 rounds. On 450b, access log won every round. GraphQL won 19 and Exact shop won 17, both narrow leads. React TSX missed Bun by only 0.037 ms on median and won 14 rounds.

Against the fixed baseline [`4e00e064`](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743), total internal time changed **−15.19% [−15.30%, −15.14%] without JIT** and **+0.88% [+0.81%, +0.96%] with JIT** on M6. The 450b JIT changed +0.09% [−0.20%, +0.29%]. In a separate comparison of 45 rounds per mini, M6 interpreter process CPU changed −12.74% [−12.86%, −12.49%]. These are Mac timings for the interpreter. Neither iOS nor Android device performance was measured.

### Upstream V8-v7

Minis D and F each ran three rounds with the current release and the same peer binaries. The upstream timer awards higher scores for more work. Here each win means outscoring both peers.

| Workload | Ibex JIT | Bun | Node | Wins / 6 |
|---|---:|---:|---:|---:|
| Richards | 17,737.5 | 76,986.5 | 69,345.5 | 0 |
| DeltaBlue | 23,145 | 114,708 | 158,200.5 | 0 |
| Crypto | 28,923.5 | 105,031 | 65,279 | 0 |
| RayTrace | 31,640 | 243,567.5 | 177,042.5 | 0 |
| EarleyBoyer | 20,472 | 124,195 | 120,021.5 | 0 |
| RegExp | 38,996.5 | 35,419.5 | 21,751 | 5 |
| Splay | 47,602.5 | 44,679.5 | 35,247.5 | 2 |
| NavierStokes | 74,235.5 | 57,863 | 58,813 | 6 |
| Score | 30,781 | 84,083.5 | 72,207 | 0 |

Only RegExp and NavierStokes won a majority of rounds. RayTrace showed the widest gap, with Bun scoring 7.70× as high as Ibex by pooled median. In a separate three-round rotation on F, the JIT used **26.77% less CPU** than the fixed baseline on the eight fixed workloads. On 450b the change was +0.45%. This is one rotation per machine. Two byte-identical JIT binaries differed by 1.26% on F.

### What the compiler missed

The ARM64 trace on MiniSearch compiled the scoring callback but missed the caller’s iterator loop. A prototype used the callback’s compilation request to find that loop. One diagnostic run reached the arithmetic call 45,688 times after completing the lookups. Another compiled through the call, the multiplies and the fourth lookup. It reached the later branch the same 45,688 times. Both recorded 254 exhausted iterators and spent 1,358,037 fuel. The longer path used private scratch space for callback registers and checked live fields and methods before publishing results.

| MiniSearch experiment on D | Rounds | CPU vs main | CPU vs disabled in the same build | Instructions vs main |
|---|---:|---:|---:|---:|
| Iterator and lookups | 60 | −1.29% [−1.46%, −0.85%] | −0.82% [−1.29%, −0.49%] | −0.19% |
| Plus arithmetic and final lookup | 72 | +2.31% [+2.07%, +2.65%] | +2.71% [+2.41%, +3.19%] | +1.65% |
| With direct guarded fields | 90 | 0.00% [−0.52%, +0.18%] | +0.57% [+0.34%, +0.81%] | −1.75% |

The lookup prefix by itself beat its disabled control by less than 1%. Extending the prefix eliminated dispatches and still lost time. Getting the loop compiled did little to close the gap on this workload.

### Which x86-64 feature matters for React

Setting `IBEX_JIT_NO_CALLBACKS=1` raised React TSX CPU by 40.24% on 450b in 80 rounds. The switch affects two compiler decisions. The [baseline compiler](../crates/ibex-ssa/src/arch/x86_64_baseline.rs) can reject a whole function containing strict equality or inequality. The [leaf selector](../crates/ibex-ssa/src/arch/x86_64_baseline/leaf.rs) can separately decline an inline callback with work after the call. A diagnostic build put the first decision on its own switch.

| Disabled on 450b, 60 rounds | React TSX CPU | MiniSearch CPU |
|---|---:|---:|
| Whole functions with strict comparisons | +38.33% [+36.51%, +39.22%] | +23.75% [+23.12%, +24.68%] |
| Non-tail callback selection | −0.74% [−1.81%, +0.20%] | −0.06% [−0.33%, +0.44%] |
| Both | +38.76% [+37.86%, +41.24%] | +23.74% [+23.31%, +24.66%] |

The first switch reduced compiled entries on React TSX from 11 to 6. The baseline bodies for element creation, tree rendering and tree comparison disappeared. The second switch alone retained all three. The slowdown measures the effect of losing those whole functions. The cost of an individual comparison remains unknown.

On mini E, the default JIT produced one 96-byte region in the comparison function and no baseline bodies for those three functions. In 70 rounds, disabling regions raised React TSX CPU by 2.08% and MiniSearch by 11.58%. Disabling ARM64 iterator support raised MiniSearch CPU by 80.88%. Lowering the compilation threshold to eight brought no clear improvement on either workload.

**Recommendation.** Continue with a bounded experiment on ARM64 whole-function compilation. Start with the rendering and comparison functions above. Preserve the interpreter’s state across calls, allocations and failed guards. Compare against both ordinary dispatch and the existing small regions on the same input. A 38% loss when removing a tier from x86 does not predict the size of an ARM64 gain. More isolated lookup and arithmetic shortcuts look unlikely to close the gap.

### Interpreter tradeoffs

On ARM64 without JIT, the first version combined index calculations, checked Float64Array reads and squaring with the native Math.pow function. It reused a validated private backing store within a straight-line run. A diagnostic build recorded 502,963 reuses across 733,492 reads on spatial. We also checked that coercion, getters, subarrays, other element kinds, invalid indices and fuel pauses matched ordinary dispatch.

Across 36 rounds per mini this cut spatial CPU **3.15%**, with React DOM up **0.91%**. In another 144 pairs per mini, spatial changed −2.40%, React DOM +0.87% and React TSX +0.74%. A second version started only after a typed read. It saved 0.87% CPU on spatial and 0.06% over the suite in 45 rounds per mini. React DOM rose 0.44% and Prettier rose 0.41%. The second version also failed the opcode-length consistency test because the GetByVal handler directly referenced the size of LoadI8. Both versions stayed out of main.

### Verification and decision

For the first interpreter build, the VM library tests, GC stress subset, opcode checks, allocation and fuel tests, and Clippy passed on all four hosts. The narrower build passed the same tests except for opcode consistency. Both C dispatchers compiled for arm64 iOS 15 and arm64 Android API 24. The pre-existing [libuv shutdown failure](../issues/20261219-restore-the-linux-libuv-inheritance-and.md) recurred in [main’s Linux job](https://github.com/expo/ibex/actions/runs/50824012910/job/156853667561).

The [raw results](results-js-engines-20261221.json) under `iteratorAndViewTrials` include binary hashes, checked inputs, traces, timing rows, counters and test outcomes. Each fixed run checked its answer and fuel. Intervals use 4,000 bootstrap resamples of complete rotations within each host. Hosts were shared. The application table uses group 1041 on M6 and 1035 on 450b. In the raw data, `plainPrior` is the interpreter on main and `plain` is a discarded experiment.

## Sharing record comparisons with the interpreter

[Engine change `484c6a2a`](https://github.com/expo/ibex/commit/484c6a2a594628f8f579c0af5468f60b14603e3b) moves register liveness and the proof for paired key scans into the bytecode library. The ARM64 interpreter can now compare eligible plain records without constructing either temporary array of keys. It checks the current builtins, fields, shapes and fuel before committing a result. The interpreter, AOT compiler and JIT share the analysis. The [design](../llp/0004-aot-native-compilation.rfc.md#enumerable-record-comparisons) describes the fallback.

### What changed from the parent

All changes in this section compare against [`2dba7b43`](https://github.com/expo/ibex/commit/2dba7b43e290f3cdeaca135e1e7d8af55b7cbd9d). Negative time changes favor the new build. Brackets give 95% bootstrap intervals, resampling whole rotations within each host. Each pair uses the same workload and round. All hosts were shared.

* **React TSX without JIT** used 4.94% less process CPU (95% interval, 4.16% to 5.38% less) across 132 complete application rounds, 36 each on minis E and F and 60 on D. Internal time in a separate 96-round comparison changed −7.04% [−7.42%, −6.29%]. Retired instructions fell from about 189 million to 177 million on both E and F.
* **Across all 13 applications without JIT**, process CPU changed by −0.14% [−0.32%, +0.04%]. The initial 192 focused rounds showed React DOM up 0.54% and MiniSearch up 0.30%. Neither increase held across all three minis in the full CPU runs. The Mac interpreter executable's `__TEXT` grew 32 KiB.
* **JIT builds** showed small costs. M6 internal time changed by +0.28% [+0.17%, +0.36%]. On 450b the initial 30 rounds showed a CPU change of +0.63% [+0.16%, +0.82%]. A 60-round repeat showed +0.30% [−0.04%, +0.69%] CPU and +0.50% [+0.27%, +0.76%] internal time. Mac JIT `__TEXT` was unchanged in size. Linux executable text grew 176 bytes. These builds include the shared analysis but skip the new interpreter path.

### Where whole-function compilation helps

We isolated three React TSX functions on the parent. On 450b a diagnostic switch disabled x86 baseline compilation of one function at a time. On M6 we forced just that function through the optimizing compiler and compared it with an absent function number. The interventions go in opposite directions and measure different compilers. The results cannot be added.

| Function | 450b skip, CPU | M6 force, CPU | 450b skip, warm time | M6 force, warm time |
|---|---:|---:|---:|---:|
| `createElement` | +10.07% [+8.39%, +12.60%] | +3.04% [+2.75%, +3.45%] | +19.44% [+19.19%, +19.49%] | +1.16% [−0.11%, +2.87%] |
| `renderTree` | +13.84% [+12.56%, +17.08%] | +3.94% [+3.59%, +4.57%] | +25.46% [+25.42%, +25.57%] | +2.50% [−0.34%, +4.37%] |
| `diffTrees` | +14.26% [+13.02%, +17.18%] | +6.22% [+5.76%, +6.58%] | +27.71% [+27.11%, +28.06%] | −3.02% [−5.40%, −2.03%] |

The CPU columns cover 56 single-run rounds on each machine. The warm columns use 24 rounds per host and average calls 9–16 of the same dashboard in each process. The ARM64 trace compiled each forced function twice. The second compilation backed off assumptions at bytecode offsets 0, 26/46/13 and 126 respectively. Only `diffTrees` showed a clear warm benefit on ARM64. Even that benefit was smaller than the cost of disabling the x86 baseline path on 450b.

In a separate 72-round comparison across three minis, the normal JIT took **2.11× Bun's time** and **2.01× Node's** on calls 9–16. Load exceeded 100 on F. D and E alone gave 2.49× and 2.12×. All 16 return strings were checked and Ibex fuel matched. This longer run is excluded from the standings.

The next experiment worth running is a low-cost ARM64 baseline compiler for complete functions with dynamic property access, calls and branches. The warm gap survives compilation startup. Forcing more functions through the existing optimizing compiler did little for rendering. On MiniSearch, removing x86 baseline compilation of the index builder cost 23.82% CPU. On ARM64, disabling the existing key filter cost 12.23%, but extending it through prefix comparison and lookup changed CPU −0.18% [−1.95%, +1.77%] over 96 rounds. That extension stayed out of main.

### Standings after the change

The comparison used Bun 1.5.0 and Node 26.15.1, the latest stable versions checked on December 21. For applications, each of the three M6 minis ran 32 rounds. The x86-64 machine 450b ran 30. A win requires beating both peers in the same round. A workload requires a strict majority. Application times are medians in milliseconds. Totals are medians of round sums. The paired percentage changes use individual rounds and can differ from ratios of the pooled medians.

| Application | M6 JIT | M6 no JIT | M6 Bun | M6 Node | JIT wins / 96 | No JIT wins / 96 | 450b JIT | 450b Bun | 450b Node | JIT wins / 30 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| React TSX | 7.243 | 6.335 | 5.952 | 11.961 | 18 | 30 | 12.888 | 13.039 | 29.563 | 14 |
| React DOM SSR | 19.971 | 17.684 | 12.507 | 19.961 | 10 | 13 | 43.156 | 31.568 | 38.376 | 0 |
| Hono | 2.994 | 2.806 | 4.144 | 4.474 | 70 | 78 | 11.280 | 9.455 | 13.680 | 2 |
| GraphQL | 27.675 | 27.366 | 20.219 | 22.327 | 17 | 21 | 46.316 | 48.578 | 51.029 | 20 |
| MiniSearch | 24.530 | 25.562 | 20.965 | 31.716 | 27 | 24 | 44.482 | 42.426 | 56.480 | 5 |
| PostCSS | 17.485 | 15.573 | 9.153 | 10.612 | 9 | 9 | 30.147 | 22.151 | 31.467 | 0 |
| Prettier | 67.961 | 65.237 | 41.832 | 42.777 | 6 | 5 | 119.466 | 102.462 | 100.078 | 0 |
| Async SSE | 2.883 | 2.874 | 2.485 | 4.362 | 23 | 19 | 7.988 | 5.905 | 9.128 | 0 |
| Protocols | 34.750 | 37.838 | 17.481 | 21.795 | 2 | 2 | 53.574 | 40.115 | 52.672 | 0 |
| Spatial | 19.572 | 30.750 | 12.172 | 15.000 | 4 | 0 | 27.086 | 21.818 | 34.465 | 0 |
| Exact shop | 0.142 | 0.137 | 0.207 | 0.321 | 88 | 87 | 0.401 | 0.449 | 0.755 | 22 |
| Access log | 0.360 | 0.347 | 0.450 | 0.760 | 80 | 85 | 0.963 | 1.193 | 1.971 | 28 |
| Position feed | 0.374 | 0.564 | 0.511 | 0.836 | 82 | 23 | 1.202 | 1.000 | 1.748 | 0 |
| Total | 239.522 | 247.938 | 158.951 | 195.807 | 11 | 7 | 399.584 | 341.156 | 421.082 | 0 |

The M6 JIT won **4/13** and the interpreter **3/13**, unchanged from the parent. Both won Hono, Exact shop and access log. JIT also won position feed. React TSX without JIT won 30 rounds, up from 24. On 450b, GraphQL, Exact shop and access log won. React TSX narrowly missed at 14/30, down from 18/30 for the parent.

Against the fixed baseline [`4e00e064`](https://github.com/expo/ibex/commit/4e00e064809260b5a273c24989a5d0aaaa917743), total M6 application time changed **−15.38% [−15.62%, −15.20%] without JIT** and **+1.20% [+1.03%, +1.35%] with JIT**. Without JIT, MiniSearch fell 48.44% and Exact shop fell 10.76%. The independent CPU comparison on E and F showed −12.88% [−13.11%, −12.68%] across the 13 apps. On 450b, total JIT application time changed +0.23% [−0.41%, +0.47%].

The upstream V8-v7 timer rewards higher scores. D and F ran three rounds each and 450b ran three. Host load varied substantially, especially on the minis. With so few rounds, close results can change places.

| Workload | M6 JIT | M6 Bun | M6 Node | Wins / 6 | 450b JIT | 450b Bun | 450b Node | Wins / 3 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Richards | 16,662.5 | 60,629.5 | 61,508 | 0 | 46,408 | 46,592 | 36,576 | 1 |
| DeltaBlue | 21,121.5 | 85,831 | 136,731.5 | 0 | 98,000 | 68,875 | 90,972 | 3 |
| Crypto | 29,355.5 | 94,664 | 61,437 | 0 | 58,876 | 52,742 | 47,695 | 3 |
| RayTrace | 26,106.5 | 209,269 | 153,695.5 | 0 | 76,515 | 110,184 | 104,338 | 0 |
| EarleyBoyer | 17,373.5 | 106,554.5 | 104,532 | 0 | 55,963 | 71,942 | 73,879 | 0 |
| RegExp | 31,702.5 | 29,835 | 19,402.5 | 5 | 18,638 | 18,129 | 10,574 | 3 |
| Splay | 44,054 | 38,861 | 35,490 | 3 | 45,676 | 26,074 | 17,767 | 3 |
| NavierStokes | 65,897.5 | 51,082 | 60,594 | 5 | 69,154 | 42,888 | 48,182 | 3 |
| Score | 28,360 | 71,265 | 64,906.5 | 0 | 53,299 | 47,799 | 42,571 | 3 |

The M6 JIT won **2/8** workloads, RegExp and NavierStokes. Splay split 3–3. Bun scored 8.02× as high on RayTrace and Node scored 6.47× as high on DeltaBlue. On 450b Ibex won **5/8** and the overall score in all three rounds. Richards was closest, with Bun leading by 184 median points.

For a separate fixed amount of V8 work in six paired rounds, total JIT CPU changed −28.44% [−30.09%, −22.06%] on D and −0.28% [−3.02%, −0.18%] on 450b against the original baseline. The parent comparison on D was −1.04% [−4.57%, +5.33%]. We found no clear JIT gain from the interpreter change.

### Verification and decision

Two minis produced identical answers to Bun and Node on eight source variants with 5,121 results each. The increment spellings compiled identically. Tests included proxies, getters, deleted properties, hidden keys, NaN and replaced builtins. Ibex fuel agreed with and without GC stress, and the VM test compared every pause at seven fuel budgets. The VM library passed 251 tests. Bytecode and AOT passed 28 each plus the AOT comparison test. SSA passed 268 library and 10 integration tests on M6, and 888 and 11 on 450b. Clippy passed for the tested configurations.

Both iOS and Android ARM64 release VM libraries built with default features disabled. The dependency trees excluded AOT, SSA, the JS compiler, the Node API and libuv. These measurements came from Macs and Linux. Mobile device performance remains unmeasured.

**Decision.** Keep the interpreter improvement for React workloads and monitor the small JIT costs. Prioritize whole-function ARM64 execution over additional isolated loop extensions. The [raw results](results-js-engines-20261221.json) under `recordComparisons` include hashes, per-round values, diagnostic traces, discarded trials and the separate warm runs.

## Compiling complete dashboard functions

**There is enough work in the three React functions to justify an ARM64 baseline compiler experiment.** On [892e11cf](https://github.com/expo/ibex/commit/892e11cf930415c06d7c432e66736d9ec58be7ea) we used the existing ahead-of-time (AOT) compiler to measure the cost of running complete native functions on the same VM. AOT pays its compilation cost before launch. The result estimates what that particular compiler can deliver. A runtime compiler still has to recover its compilation cost.

For the control we embedded the exact bytecode in the AOT executable with no functions selected. For the next build we selected only `createElement`, `renderTree` and `diffTrees`. The last build used ordinary full-module AOT selection. On M6, the three functions added 96 KiB to the executable’s `__TEXT` segment. Full AOT added 1,248 KiB. Only the diagnostic used function numbers.

The first run gave the following paired changes in process CPU from the control. The repeated dashboard checks all 16 answers in each process. Brackets give 95% bootstrap intervals over complete rotations.

| Workload | Rounds | Three functions | Full AOT |
|---|---:|---:|---:|
| M6 D, one dashboard | 64 | −7.77% [−11.65%, −5.64%] | −14.14% [−17.09%, −6.22%] |
| M6 E, 16 dashboards | 30 | −10.14% [−13.94%, −5.92%] | −20.84% [−23.87%, −19.70%] |
| 450b, one dashboard | 56 | −10.92% [−11.67%, −9.18%] | −16.39% [−16.90%, −15.69%] |

### React TSX against Bun and Node

We repeated the single dashboard on two M6 minis with identical ARM64 executables and on 450b. Each round included Bun 1.5.0 and Node 26.15.1. All Ibex runs returned the expected answer and consumed 221,192 fuel units. The table shows median changes in internal time from the embedded control within each round. Each win required beating both peers. Times on the shared minis varied with load.

| Engine | M6 time change | M6 wins / 160 | 450b time change | 450b wins / 70 |
|---|---:|---:|---:|---:|
| Embedded control | 0 | 57 | 0 | 0 |
| Three functions | −8.70% [−11.55%, −5.49%] | 63 | −13.67% [−14.58%, −12.85%] | 0 |
| Full AOT | −15.70% [−17.76%, −11.36%] | 75 | −20.30% [−20.85%, −19.63%] | 0 |
| Interpreter CLI | +2.94% | 58 | — | — |
| JIT CLI | +9.48% | 39 | −40.85% | 52 |
| Fixed JIT CLI at `4e00e064` | +12.36% | 42 | −39.88% | 38 |
| Bun | −12.74% | — | −39.93% | — |
| Node | +83.72% | — | +36.18% | — |

The M6 full AOT build took 22.44% less internal time than the normal JIT. On x86-64, full AOT took 34.33% more. On 450b the JIT beat both peers more often in this focused test than in the 13-app rotation above. The difference is small enough relative to Bun that the win count moved across the majority threshold. We keep the original standings.

### Where AOT lost ground

On MiniSearch, selecting just the index builder on M6 F **increased CPU 29.42%** [22.69%, 30.87%] versus the embedded control over 40 rounds. Adding three related functions still cost 19.66% [12.31%, 21.64%]. This workload benefits from the x86 baseline compiler. Its response to C code generation was quite different. A blanket AOT switch would be a poor choice for Exact.

We excluded full AOT for MiniSearch before timing because it used 1,358,038 fuel units instead of 1,358,037. Bisection on ARM64 and x86-64 isolated the callback passed to `flatMap`. The [minimal reproducer and runtime diagnosis](../issues/20261221-keep-flatmap-and-filter-fuel-consistent.md) show how array representation affects a subsequent inlined filter. An experimental allocation change preserved the answers on all 21 fixed workloads and changed only MiniSearch fuel. It also left a difference across pause intervals. We retained the original engine, checks and baseline.

The [raw results](results-js-engines-20261221.json) under `selectiveCompilation` include the compiler selections, executable and input hashes, timings, deoptimization counts and separate fuel experiments.

## Compiling complete comparison loops on ARM64

The [first ARM64 baseline compiler](https://github.com/expo/ibex/commit/670a7acf664fc00131d1e096674caac370bed1ad) keeps bytecode register locations through a whole comparison loop, including recursive calls. This targets a part of React TSX where the earlier AOT experiment showed a benefit. The JIT pays for compilation in each process. The interpreter and x86-64 code paths are unchanged.

### React TSX

The parent was `7e20e3aa`. In 160 paired launches on M6 D and E, process CPU fell **3.55%** [2.75%, 4.19%] from the parent and **2.71%** [1.63%, 3.83%] from the same binary with this compiler disabled. On D, retired instructions fell 2.73%. All single-dashboard runs checked the answer and fuel. Intervals use 4,000 bootstrap resamples of complete rotations within each host. The minis were shared.

| Test | Internal time change from parent | Wins against both peers, parent → new |
|---|---:|---:|
| 42 rounds with all 13 apps | −4.68% [−5.10%, −3.22%] | 11 → 15 |
| 120 separate dashboard rounds | −4.21% [−4.56%, −3.71%] | 41 → 44 |
| Last eight of 16 visits in each of 24 processes | −5.97% [−6.48%, −5.54%] | Peers omitted |

In the separate rounds the interpreter won 60 of 120, with a median of 6.10 ms, followed by Bun at 6.17 ms and the new JIT at 6.39 ms. Even over the last eight visits in a process the new JIT took 0.42% more time than the interpreter. An experiment extending the compiler to an updating Splay method increased retired instructions by 5.29% and CPU by 4.00% against the disabled build. We dropped that extension.

### Cumulative results

We rotated Bun 1.5.0 and Node 26.15.1 with the same high-resolution clocks and checked inputs as the earlier runs. A win requires beating both peers in the same round and a majority for the line. V8-v7 uses upstream scores, where higher is better. The applications use internal time, where lower is better.

| Machine and build | Application wins | Application time vs. `4e00e064` | V8-v7 wins |
|---|---:|---:|---:|
| M6 JIT | 5/13 | +0.12% [−1.05%, +1.41%] | 3/8 |
| M6 interpreter | 3/13 | −16.17% [−17.76%, −15.23%] | — |
| 450b JIT | 3/13 | +0.01% [−0.14%, +0.30%] | 6/8 |

D and E ran 21 application rounds each. The new JIT changed the 13-app total by −0.27% [−1.33%, +0.99%] from its parent. Hono, MiniSearch, Exact shop, access log and position feed also won on the parent and the fixed JIT baseline. On 450b we repeated the unchanged x86-64 executable under two labels in 30 rounds. Their totals differed by 0.08%.

Each machine ran three upstream rounds. On the two minis RegExp and NavierStokes won all six and Splay won five. The best peer's median score still exceeded ours by 7.45× on DeltaBlue, 6.68× on RayTrace, 5.75× on EarleyBoyer, 4.34× on Richards and 3.13× on Crypto. On D, one rotation of the eight fixed workloads used 27.79% less CPU than `4e00e064`. That small fixed sample measures cumulative progress only.

### Which record operations matter on RayTrace

Disabling adjacent record arithmetic in the x86-64 backend raised fixed RayTrace CPU by 33.68% [32.92%, 35.46%] over 16 rounds. Disabling only the groups in one caller, function 82 in this input, cost 33.42% [31.21%, 33.61%] in a separate build against its own control. That caller constructs records from zeros and then overwrites their fields. It executes groups of one, two and three calls.

The ARM64 experiment on a different caller combined three functions that pass their values directly to the constructor. This reduced retired instructions by 2.60% from the shipped executable. With grouping disabled, the individual calls alone accounted for 2.15%. That small difference led us to prioritize the first caller. Function numbers were used only to attribute costs.

The [raw results](results-js-engines-20261221.json) under `armBaseline` include checks, hashes, timed runs, counters and the rejected experiments.

## Keeping record updates in registers

[1b109040](https://github.com/expo/ibex/commit/1b109040264b84529edc906980d956061b9ce629) handles a common pattern in vector arithmetic. A function creates a record from zeros and then updates three fields. In a chain of up to three such calls, the ARM64 JIT can keep private results in registers and allocate only the final object. It verifies all inputs and the live constructor first. On a miss, the complete sequence starts at the first saved call. [LLP 0032.002 §2.4](../llp/0032.002-mixed-tier-call-contract-and-inline-pics.rfc.md) describes the checks.

### What changed on RayTrace

Against the JIT parent at `7d5e4296`, fixed RayTrace used **11.03% less CPU** [6.23%, 15.68%] over 24 rounds each on D and F. The reductions were 12.04% and 8.97% respectively. Enabling the feature in the same binary cut CPU by 11.99% [8.59%, 15.22%]. Both minis retired about 9.2% fewer instructions than the parent. Every fixed RayTrace launch consumed 113,424,041 fuel units.

Most of the gain comes from handling individual record updates directly. Grouping them cut retired instructions by about another two percentage points. The CPU change against individual updates was −1.82% [−5.53%, +0.40%]. We cannot assign a reliable timing gain to grouping alone. Removing duplicate fallback code reduced the final hot body of the measured caller from 42,304 bytes in the first experiment to 34,288 bytes in the second.

ARM64 passed 270 SSA library tests and 10 integration tests. On 450b the counts were 888 and 11. Both passed Clippy. The new test compares interpreter and JIT results and pause histories, including short fuel grants, root stack exhaustion, signed zero, throwing getters, replaced methods and an intermediate that stays visible. It also passed separately under GC stress and with each of four optimizations disabled.

### Fixed work and upstream V8-v7

The fixed runs rotated the parent, the current executable and `4e00e064` in the same rounds. Three M6 minis ran six rounds each. 450b ran six. The table gives paired **process CPU** changes. Intervals use 4,000 bootstrap resamples of complete rotations within each host. Each host supplied only two complete rotations, so treat these estimates as descriptive. The fixed suite used 28.36%, 29.18% and 30.89% less CPU on D, E and F respectively than at the baseline. This separate run included all three minis, which accounts for the different RayTrace estimate below.

| Fixed V8 workload | M6 vs. parent | M6 vs. baseline | 450b vs. baseline |
|---|---:|---:|---:|
| Crypto | −3.57% | −7.96% | −1.28% |
| DeltaBlue | +1.20% | −55.94% | +0.17% |
| EarleyBoyer | −2.75% | −16.62% | −0.26% |
| NavierStokes | +0.76% | +1.90% | +0.27% |
| RayTrace | −10.40% | −27.54% | +0.60% |
| RegExp | +0.36% | −2.12% | −1.25% |
| Richards | +1.08% | −44.26% | −3.04% |
| Splay | +0.01% | −7.57% | −2.15% |
| **All eight** | −6.03% | −29.73% | −1.20% |

The upstream suite uses its own timer. We rotated the three engines once on each machine with Bun 1.5.0 and Node 26.15.1. Higher scores win. A round counts only when Ibex beat both peers in that round. The win columns show how often this happened on M6 and on 450b. The median scores are for M6.

| Workload | Ibex | Bun | Node | M6 wins / 9 | 450b wins / 3 |
|---|---:|---:|---:|---:|---:|
| Richards | 18,128 | 89,988 | 72,090 | 0 | 0 |
| DeltaBlue | 23,617 | 110,113 | 135,879 | 0 | 3 |
| Crypto | 35,961 | 102,053 | 64,325 | 0 | 3 |
| RayTrace | 37,406 | 219,111 | 166,498 | 0 | 0 |
| EarleyBoyer | 25,755 | 116,207 | 116,017 | 0 | 0 |
| RegExp | 45,868 | 31,307 | 24,845 | 8 | 3 |
| Splay | 62,495 | 46,828 | 46,588 | 6 | 3 |
| NavierStokes | 82,214 | 54,798 | 62,922 | 7 | 3 |
| Score | 36,439 | 87,979 | 72,976 | 0 | 3 |

Ibex won **3/8** workloads by majority on ARM64 and **5/8** on x86-64. The x86-64 overall score beat both peers in all three rounds. Richards lost all three on 450b after winning two of three in the prior comparison. A separate 48-round check against the x86-64 parent put fixed Richards CPU at −0.23% [−0.67%, +0.29%].

### Applications and the interpreter

The three minis ran 21 rounds each and 450b ran 30, rotating engines on each workload. The table counts rounds with a lower **internal time** than both peers. On the shared minis even the one-minute load average changed substantially, reaching 127 on D. The spread between machines makes close standings sensitive to scheduling.

| Application | M6 JIT / 63 | M6 interpreter / 63 | 450b JIT / 30 |
|---|---:|---:|---:|
| React TSX | 24 | 29 | 20 |
| React DOM SSR | 14 | 13 | 0 |
| Hono | 44 | 46 | 2 |
| GraphQL | 16 | 25 | 17 |
| MiniSearch | 28 | 25 | 6 |
| PostCSS | 12 | 8 | 0 |
| Prettier | 9 | 11 | 0 |
| Async SSE | 19 | 19 | 0 |
| MessagePack, XML and CSV | 4 | 3 | 0 |
| Delaunay and RBush | 13 | 1 | 0 |
| Exact shop | 46 | 55 | 16 |
| Access log | 47 | 49 | 29 |
| Position feed | 42 | 13 | 0 |

Both JITs won **4/13** applications by majority. The ARM64 interpreter won **3/13**. Against the fixed baseline, total application time changed by +0.90% [+0.03%, +3.90%] with JIT on ARM64, −16.59% [−17.01%, −16.04%] without JIT and −0.08% [−0.36%, +0.27%] with JIT on 450b. The ARM64 JIT changed by −0.38% [−1.06%, +0.86%] against the parent.

MiniSearch won 28 of 63 rounds with the change and 33 with the parent. In 64 separate rounds on F, both builds won 15 times. The paired change in internal time was −0.33% [−1.76%, +1.09%]. We have no clear evidence of a regression or a new win on that line.

Two experiments for the interpreter stayed out of main. Consecutive short named reads accounted for 9.8% of dispatches on Exact shop. Grouping these reads increased retired instructions across all 13 applications. A second trial combined numeric sums with string lengths. Its first 96 Exact shop runs showed a 5.40% CPU reduction, but retired instructions increased 0.88%. In 160 more rounds CPU rose 1.45% and internal time changed by +0.54% [−0.17%, +1.17%]. A second label for the unchanged executable measured +0.53%. These are macOS ARM64 measurements. Mobile hardware remains unmeasured.

### Where to continue

The biggest durable application gain is still in the interpreter. The ARM64 JIT has made substantial progress on fixed work while the fastest peer's median upstream score remains 5.86× ours on RayTrace and 5.75× ours on DeltaBlue. The 450b experiment with individual groups of calls disabled identifies one cause of the gap. These cross-machine comparisons cannot isolate the effect of the processors or identify optimizations inside Bun and Node.

Further work is worthwhile if it expands the set of whole functions and loops that can stay in native code across calls. On ARM64 the next measurement should count how often a hot caller returns to dispatch for a method, allocation or property access. On the interpreter, prioritize verified loops that can amortize those checks across many iterations. The field-read experiments give little reason to keep adding small checks to common opcode handlers.

The [raw results](results-js-engines-20261221.json) under `armRecordUpdates` include hashes, feature controls, test results, diagnostic counts, machine loads and all the rotations above.

## Packed counters and Map lookups

This comparison starts at `31c8de23`. It includes the counter change at `de44be18` and the Map change at `8ecba5fb`. The cumulative baseline remains `4e00e064`. [Bun 1.5.0](https://github.com/oven-sh/bun/releases/tag/bun-v1.5.0) and [Node 26.15.1](https://nodejs.org/dist/v26.15.1/) were still the latest stable versions on December 21. The three M6 minis ran macOS. The x86-64 results are from 450b.

### Which work still runs in the interpreter

Four fixed programs showed how much work each backend left in the interpreter. On the starting build, counting each executed interpreter instruction gave the following results. This counts bytecodes, so one exit from compiled code can add many counts. Instrumented builds checked answers and fuel. Timing runs used separate release builds.

| Fixed program | M6 D | 450b | M6 / 450b |
|---|---:|---:|---:|
| DeltaBlue | 53,855,158 | 3,125,255 | 17.2× |
| EarleyBoyer | 61,756,629 | 4,799,843 | 12.9× |
| RayTrace | 15,421,119 | 1,050,153 | 14.7× |
| Richards | 4,185,560 | 914,912 | 4.6× |

On 450b, disabling individual optimizations increased EarleyBoyer CPU by 88% for inlined instance tests, 63% for direct visitor entry and 35% for traversal reuse. These effects overlap. Each comparison covered one 12-way rotation. An ARM64 experiment that admitted the instance test alone saved less than 1% of instructions and showed no CPU gain. The next useful unit of work is the complete path from the caller through the test, recursive visit and return. A comparison between processors cannot establish how either peer implements it.

### What the two changes saved

On macOS ARM64, a checked small integer in overflow storage can stay packed through an addition and store. Signed overflow returns to the ordinary conversion and boxing path before any write. Both backends now use the same test for values needed by the continuation or by a replay. On D and F the **108 paired EarleyBoyer rounds** gave −2.80% [−3.81%, −1.68%] CPU against the parent and −2.49% [−4.09%, −1.69%] against the same executable with the optimization disabled. Both versions of the compiler bookkeeping produced identical ARM64 binaries.

On 450b, the first implementation scanned the instructions twice. Fixed CPU rose 0.48% and application CPU rose 0.48%. Reusing the existing counts put the final checks at +0.04% [−0.23%, +0.19%] and −0.22% [−0.67%, +0.41%]. The access log still took 0.66% longer internally in 128 additional rounds. The ARM64 Map change had no effect on the x86-64 executable hash.

The ARM64 dispatcher can now use a matching key for an indexed string comparison followed by a lookup in the same Map. It rechecks both live native methods and keeps iterator cleanup on the ordinary path. The differential test exercised 117 successful extensions with keys of one through three characters, plus partial matches, replaced methods, getters, exceptions and pauses.

MiniSearch internal time changed by **−3.76% [−3.95%, −3.32%]** with JIT against the counter-only build in 72 rounds. The interpreter measured **−2.65% [−2.93%, −2.46%]** against its parent in a separate 72-round comparison. The final MiniSearch JIT won 11 of 72 rounds against both peers. A promising result in an earlier trial did not hold across machines.

The first combined build slowed RayTrace by about 2% with less than 0.02% change in retired instructions on F. Giving the macOS ARM64 JIT dispatcher 4,096-byte alignment changed RayTrace CPU by −1.56% [−1.84%, −0.95%] against that build and −0.14% [−0.15%, +0.22%] against the starting build on F. Only those JIT builds received the alignment change. In a separate 20-round confirmation against the starting build on F, RayTrace changed by −0.77% [−1.19%, −0.02%], NavierStokes by −0.19% [−2.52%, +0.07%] and RegExp by +0.22% [−0.53%, +0.84%]. Code placement is a source of variation even when the executed operations barely change.

The release compiler suites passed 271 library and 10 integration tests on ARM64 and 888 library and 11 integration tests on x86-64. The VM suites passed 252 tests on ARM64 without JIT, 310 on ARM64 with JIT and 304 on x86-64 with JIT. Each VM configuration also passed the focused GC stress, opcode width and out-of-memory checks. The final release builds matched the measured binaries byte for byte.

### The same amount of work since 4e00e064

Each mini ran five rounds with five executables, including both intermediate builds. This is one rotation per machine. Treat these numbers as descriptive. Each percentage is the median paired change in process CPU time. Total uses the ratio of sums in each round. The 450b runs used six rounds of three executables.

| Fixed program | M6 vs 4e00e064 | M6 vs 31c8de23 | 450b vs 4e00e064 |
|---|---:|---:|---:|
| Richards | −43.76% | −1.13% | +0.70% |
| DeltaBlue | −56.39% | +0.17% | −0.18% |
| Crypto | −8.06% | −1.54% | −0.50% |
| RayTrace | −28.50% | −0.58% | −1.06% |
| EarleyBoyer | −18.16% | −2.75% | +0.02% |
| RegExp | +0.59% | +0.66% | −0.96% |
| Splay | −6.87% | −0.93% | +0.23% |
| NavierStokes | +0.61% | +0.21% | +0.54% |
| **Total** | −30.11% | −1.79% | −0.34% |

### Scores and application wins

Each host ran one rotation of the upstream timer across three rounds with one run per engine in each round. The following table uses median M6 scores. Higher scores win. A win requires a higher score than both peers in the same round. The overall score is separate.

| V8-v7 | Ibex | Bun | Node | M6 wins / 9 | 450b wins / 3 |
|---|---:|---:|---:|---:|---:|
| Richards | 20,906 | 84,086 | 75,705 | 0 | 2 |
| DeltaBlue | 24,636 | 95,686 | 156,078 | 0 | 3 |
| Crypto | 34,219 | 94,618 | 66,348 | 0 | 3 |
| RayTrace | 40,585 | 243,234 | 206,753 | 0 | 0 |
| EarleyBoyer | 23,238 | 116,534 | 144,890 | 0 | 0 |
| RegExp | 41,731 | 31,366 | 20,659 | 8 | 3 |
| Splay | 51,812 | 43,671 | 43,370 | 6 | 3 |
| NavierStokes | 82,131 | 56,336 | 52,778 | 8 | 3 |
| Score | 34,375 | 75,567 | 73,312 | 0 | 3 |

For applications, the table counts rounds with lower internal time than both peers. The three minis ran 24 rounds each and 450b ran 30. Each execution checked its answer, and Ibex also checked fuel. The same application sources, clocks and fixed baseline were used throughout.

| Application | M6 JIT / 72 | M6 interpreter / 72 | 450b JIT / 30 |
|---|---:|---:|---:|
| React TSX | 7 | 10 | 16 |
| React DOM SSR | 3 | 4 | 0 |
| Hono | 63 | 63 | 3 |
| GraphQL | 2 | 2 | 16 |
| MiniSearch | 11 | 6 | 5 |
| PostCSS | 0 | 0 | 0 |
| Prettier | 0 | 0 | 0 |
| Async SSE | 2 | 4 | 0 |
| MessagePack, XML and CSV | 1 | 0 | 0 |
| Delaunay and RBush | 1 | 0 | 0 |
| Exact shop | 61 | 70 | 19 |
| Access log | 65 | 66 | 29 |
| Position feed | 67 | 4 | 0 |

By majority, Ibex won **3/8 and 4/13** on the M6 JIT, **3/13** applications on the M6 interpreter, and **6/8 and 4/13** on the x86-64 JIT. The minis were shared. The highest one-minute load sampled before a timer run was 29.5. The win counts describe these runs.

Across applications, paired internal time since the fixed baseline changed by +0.23% [+0.15%, +0.29%] with JIT on M6, −15.53% [−15.59%, −15.31%] without JIT on M6 and +0.53% [+0.40%, +0.93%] with JIT on 450b. Intervals use 4,000 bootstrap samples of complete rotations within each host. These describe run variability on the sampled machines.

Small differences on 450b changed with the run. In 96 additional rounds the final build used 0.11% less internal time than the fixed baseline and 0.10% less than the starting build. Two labels for identical executable bytes differed by 0.27%. The access log again took 0.55% longer than the starting build. These checks do not establish an overall x86-64 application speedup.

Against its immediate parent the M6 JIT changed by −0.61% [−0.80%, −0.41%]. Without JIT, the earlier parent comparison put the 13 applications at +0.06% [−0.06%, +0.32%] and Exact shop at +0.05% [−0.56%, +0.38%]. The cumulative change for Exact shop without JIT was −10.90% [−11.81%, −10.33%]. The changed C files were cross-compiled for iOS and Android ARM64 without JIT. No mobile device timings are included.

### Where a larger gain would have to come from

On the minis the faster peer scored 6.34× Ibex on DeltaBlue, 6.24× on EarleyBoyer and 5.99× on RayTrace. These large ARM64 deficits remain in code that crosses method and allocation boundaries. I would prioritize keeping a complete hot caller and its callees in compiled code, beginning with DeltaBlue. Count the remaining interpreted bytecodes and time the full workload. For the interpreter, reducing total application time is a better gate than a speedup on one collection pattern. The latest Map improvement leaves the aggregate near its parent.

The [raw results](results-js-engines-20261221.json) under `armPackedCounters` include the builds, input checks, call diagnostics, feature controls, test results and individual measurements.
