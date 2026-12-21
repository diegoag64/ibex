# ARM64 interpreter and JIT results on December 21, 2026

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
