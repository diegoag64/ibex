# Twelve hours of Ibex performance work on December 20, 2026

[24 changes on main](https://github.com/expo/ibex/compare/4e00e064...710a6e5e) reduced the time to do a fixed amount of work on ARM64. The largest broad improvement for applications came from the interpreter. The macOS JIT gained ground on the eight V8 workloads, but it still trails both peers on several of them. The 450b x86-64 results were essentially flat.

| Process CPU vs `4e00e064` | Eight fixed V8 workloads | 13 applications |
| --- | ---: | ---: |
| M6, macOS JIT | −15.73% (−15.82 to −15.65%) | −0.63% (−0.65 to −0.59%) |
| M6, no JIT in the build | +0.03% (−2.71 to +4.77%) | −11.09% (−11.57 to −10.72%) |
| Ryzen 5 3600, Linux JIT | −0.18% (−1.10 to +0.16%) | −0.15% (−0.39 to +0.21%) |

These are direct comparisons against the same starting revision. Each round sums per-process CPU across workloads, then compares the sum to baseline. The table shows median changes with 95% intervals from resampling complete rotations within each host. JIT on Macs used two hosts, 15 V8 rounds and 54 application rounds each at `710a6e5e`. The interpreter at `fe2ed4de` used 15 V8 rounds on one Mac and 72 and 108 application rounds on two Macs. The x86 comparison at `b82ecbb8` used 16 and 72 paired rounds. The subsequent interpreter change left the x86 JIT executable identical and the final compiler change is specific to ARM64. Use the [fixed-work data](results-js-engines-m6-jit-followup.json) under `armReaderGlobalSlots` and `interpreterStringWriters`, and the [comparison data](results-js-engines-20261220.json) under `twelveHourReview` for x86 and the experiments below.

With JIT on ARM64, fixed CPU fell 27.05% on DeltaBlue, 18.00% on Richards, 14.88% on EarleyBoyer, 12.10% on RayTrace and 7.68% on Crypto. NavierStokes rose 0.16% and React DOM rose 0.15%. On 450b, RegExp fell 3.55% while Crypto rose 0.88% (+0.43% to +1.75%). See the [open timing issue](../issues/20261219-recover-fixed-workload-time-after-streamlining.md).

Without JIT on ARM64, MiniSearch used 33.50% less process CPU, PostCSS 11.72% less, React DOM 9.30% less, Prettier 8.85% less and Exact shop 4.60% less. These are **Mac measurements**. Both [mobile library builds](jitless-arm-mobile.md) passed. This revision still needs measurements on actual phones.

## Head-to-head results

We used Bun 1.5.0 and Node 26.15.1, the current stable releases at the time. The upstream V8-v7 timer rewards higher scores. The table pools four balanced rounds on each of two Minis at `710a6e5e` and eight rounds on 450b at `b82ecbb8`. Values are medians. Bold marks a lead over both peers. Wins count rounds beating both peers. The shared Minis experienced substantial changes in load, so a median lead can be fragile.

| Workload | M6 Ibex | Bun | Node | Wins | 450b Ibex | Bun | Node | Wins |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Richards | 11250.5 | 94935.5 | 79740 | 0 | 46343 | 47781.5 | 37734.5 | 3 |
| DeltaBlue | 10238.5 | 146563.5 | 203650 | 0 | **98073** | 66835.5 | 89487.5 | 8 |
| Crypto | 30170.5 | 129529.5 | 108614 | 0 | **57630** | 53187.5 | 48084.5 | 8 |
| RayTrace | 26781 | 247970.5 | 232763.5 | 0 | 76848 | 109777 | 104338 | 0 |
| EarleyBoyer | 26550 | 117374.5 | 198931.5 | 0 | 56351 | 72488 | 72506 | 0 |
| RegExp | **49644.5** | 28048 | 24936 | 8 | **19420.5** | 18228.5 | 10455.5 | 8 |
| Splay | **62573** | 39941 | 47794.5 | 4 | **45598.5** | 25894 | 30331 | 8 |
| NavierStokes | **97276** | 49224.5 | 74284 | 6 | **69085** | 42971.5 | 48182 | 8 |
| Score | 30245.5 | 85911 | 95897.5 | 0 | **53578** | 47840 | 44980 | 8 |

Only RegExp beat both peers on every M6 round. NavierStokes won six and Splay four. Both had higher pooled medians, but only one of the two Minis led on either workload. On 450b the same five workloads led at baseline and at the end. All five won all eight final rounds. Richards won just three.

The **full M6 suite did not show a reliable cumulative score gain**. The median paired score change was −0.46%, ranging from −27.69% to +10.51% across the eight rounds. Load average on one Mini climbed from 4 to 34. We retained every round. An earlier eight-round comparison at `b82ecbb8` on the other Mini measured +12.87% paired and also lost to both peers overall. These scores are too variable to support the gain implied by the fixed-work CPU numbers. On 450b the median paired score change was +1.04%, and Ibex beat both peers overall in every round.

Application timings below are medians in milliseconds **inside the application** over 48 balanced rounds per engine, using high-resolution clocks. Lower is better. The Mac used `710a6e5e` and 450b used `b82ecbb8`. See the raw rows for startup-inclusive time. Ibex starts from bytecode and the other engines load source, so process timings answer a different question.

| Workload | M6 Ibex | Bun | Node | Wins | 450b Ibex | Bun | Node | Wins |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6.127 | 4.464 | 8.685 | 0 | **12.801** | 12.976 | 29.587 | 22 |
| react-dom-ssr | 14.804 | 9.477 | 12.279 | 0 | 42.672 | 30.304 | 39.027 | 0 |
| edge-api-hono | **2.752** | 2.849 | 3.114 | 47 | 11.232 | 9.506 | 13.565 | 1 |
| graphql-engine | 20.176 | 13.925 | 14.195 | 0 | **46.018** | 47.032 | 50.909 | 28 |
| search-etl-minisearch | 16.937 | 14.354 | 19.859 | 0 | 44.303 | 41.826 | 56.632 | 9 |
| css-linter-postcss | 12.326 | 7.079 | 7.335 | 0 | 30.331 | 21.916 | 31.997 | 0 |
| prettier-format-js | 47.316 | 28.991 | 28.312 | 0 | 119.330 | 101.572 | 99.509 | 0 |
| async-sse-pipeline | 2.561 | 1.855 | 2.510 | 0 | 8.043 | 5.905 | 9.132 | 0 |
| protocols-msgpack-xml-csv | 24.177 | 12.717 | 14.190 | 0 | 53.584 | 39.521 | 52.045 | 0 |
| spatial-delaunay-rbush | 14.362 | 8.715 | 10.796 | 0 | 26.659 | 21.644 | 34.433 | 0 |
| exact3-shop-page | **0.142** | 0.163 | 0.235 | 45 | 0.481 | 0.451 | 0.745 | 15 |
| server-access-log | **0.312** | 0.327 | 0.520 | 48 | **1.011** | 1.190 | 1.976 | 47 |
| server-position-feed | **0.330** | 0.367 | 0.671 | 48 | 1.214 | 1.006 | 1.751 | 0 |

The new M6 application win was position feed. Its median dropped from 0.419 to 0.330 ms, beating 0.367 for Bun and 0.671 for Node. Hono, Exact shop and access log already led at baseline on this machine. A second Mini at `b82ecbb8` produced the same four leads. On 450b the access log lead held for 47 of 48 rounds. React TSX and GraphQL had narrow median leads, winning only 22 and 28 rounds. Including startup, Ibex won 11 of 13 medians on the first Mac, nine on the second and all 13 on 450b.

## Why ARM64 still trails

Two costs call for different changes.

1. **Time outside generated code.** At `b82ecbb8` two instrumented runs per host counted 145.05 million interpreter handler visits for fixed DeltaBlue on ARM64 and 3.13 million on x86-64, a 46.4× difference. Ratios were 14.7× for RayTrace and 12.9× for EarleyBoyer. These counts measure trips through interpreter handlers. They cannot tell us how often the JIT deoptimized. On 450b at `4187cbcd`, disabling the baseline tier increased DeltaBlue CPU time by 805%. Disabling just its loop methods increased it by 423%. Those effects overlap. GraphQL compiled four functions on ARM64 and 34 on x86-64. The Mac compiled none in Hono or Exact shop.
2. **Work inside generated code.** At `95aa530f`, nine instrumented runs found 97.2% of Richards program-counter samples in generated code, compared with 31.4% for DeltaBlue, 14.2% for MiniSearch and 0.28% for Prettier. Separate equal-work runs below found Richards still retiring about 5.5× as many instructions per iteration as either peer. Getting more code into the JIT alone cannot close that gap.

For this diagnostic we loaded every suite, replaced the final timed driver with setup, a fixed number of calls and teardown, and used two repetition counts. Four launch rotations on a single M6 gave the median additional retired instructions per iteration in millions. Counts include runtime and compilation work. They do not measure elapsed time. The [global binding change](js-engines-m6.md#global-bindings-in-compiled-arm64-readers) came after this experiment.

| Workload | Baseline | Ibex `b82ecbb8` | Bun | Node |
| --- | ---: | ---: | ---: | ---: |
| Richards | 8.51 | 7.21 | 1.31 | 1.31 |
| DeltaBlue | 14.73 | 14.72 | 1.88 | 1.44 |
| RayTrace | 62.88 | 56.31 | 6.29 | 9.55 |
| EarleyBoyer | 271.08 | 228.91 | 59.12 | 54.26 |

## Where to invest next

A further compiler effort is worthwhile if it can benefit whole classes of loops. Start with a shared way to compile loops across method calls, preserving live values and handling uncommon cases at the original bytecode position. Measure both interpreter visits on DeltaBlue and retired instructions on Richards. Investigate repeated guards, frame traffic and boxing in the latter. The measurements do not yet apportion the cost among them. [V8’s Maglev overview](https://v8.dev/blog/maglev) describes carrying known facts through compilation, and [JavaScriptCore’s speculation overview](https://webkit.org/blog/10308/speculation-in-javascriptcore/) explains how optimized code can reconstruct state when an assumption fails.

For Exact, validate the interpreter gains on phones before changing the Android JIT policy. For x86, prioritize RayTrace and EarleyBoyer, which lost all eight rounds. Further isolated changes below 1% look unlikely to close the remaining gaps.
