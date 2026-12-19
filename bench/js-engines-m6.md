# JavaScript engines on an M6 Mac mini

On December 19, 2026, the vehicle position feed took **1.71% less in-app time on M6** and **2.26% less on Ryzen** with the JIT enabled compared with the parent commit. Against Bun 1.5.0 and Node 26.15.1, Ibex led on 2/8 V8-v7 scores, 2/13 in-app timings and 11/13 whole-process timings on M6 and 5/8 V8-v7 scores, 2/13 in-app timings and 13/13 whole-process timings on Ryzen. [Measurements and controls](#reusing-string-fields-and-numeric-filter-reads)

On December 19, 2026, compiling nested record construction reduced fixed EarleyBoyer CPU time by **0.30% on M6** and **2.23% on Ryzen** against the same binary with the rule disabled. In the full run against Bun 1.5.0 and Node 26.15.1, Ibex led on 2/8 V8-v7 scores, 1/13 in-app timings and 9/13 whole-process timings on M6 and 6/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings on Ryzen. [Measurements and controls](#rebuilding-nested-records)

On December 19, 2026, cached property reads after string literals and RegExp construction reduced fixed RegExp CPU time by **2.70% on M6** and **3.28% on Ryzen**. On M6 the access log was 2.31% faster in-app and the Exact shop was 1.13% slower. In the full run against Bun 1.5.0 and Node 26.15.1, Ibex led on 2/8 V8-v7 scores, 2/13 in-app timings and 11/13 whole-process timings on M6 and 6/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings on Ryzen. [Measurements and controls](#string-literals-and-regexp-construction)

On December 19, 2026, the vehicle position feed used **3.70% less in-app time** in a macOS ARM64 JIT build across 792 pairs. The isolated NavierStokes score fell 0.84%. The Linux x86-64 executable stayed byte-for-byte identical. In the standard run against Bun 1.5.0 and Node 26.15.1, Ibex led on 1/8 V8-v7 scores, 3/13 in-app timings and 11/13 whole-process timings on M6 and 5/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings on Ryzen. [Measurements and controls](#numeric-filters-and-single-argument-array-push)

On December 19, 2026, a fixed amount of Richards used **7.93% less CPU time on Ryzen** and **1.14% less on M6**. The Ryzen lead over Bun in the full suite did not hold in isolated runs. Against Bun 1.5.0 and Node 26.15.1, Ibex led on 2/8 V8-v7 scores, 1/13 in-app timings and 11/13 whole-process timings on M6 and 5/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings on Ryzen. [Measurements and controls](#richards-and-guarded-field-stores)

On December 19, 2026, the macOS ARM64 JIT used **3.834% less CPU time** on the MessagePack, XML and CSV workload across 648 paired runs. Against Bun 1.5.0 and Node 26.15.1, Ibex led on 2/8 V8-v7 scores, 1/13 in-app timings and 10/13 whole-process timings on M6 and 4/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings on Ryzen. [Measurements and controls](#cached-byte-reads-on-macos-arm64)

On December 19, 2026, the macOS ARM64 JIT used **2.755% less CPU time** on fixed-work DeltaBlue across 45 matched runs. Its isolated DeltaBlue score changed by +3.087% (−1.917 to +5.545). Against Bun 1.5.0 and Node 26.15.1, Ibex led on 2/8 V8-v7 scores, 3/13 in-app timings and 11/13 whole-process timings on M6 and 4/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings on Ryzen. [Measurements and controls](#repeated-collection-bounds-on-macos-arm64)

On December 19, 2026, inlining bitwise field updates in the macOS ARM64 JIT reduced CPU time on fixed-work Richards by **10.55%** across 72 pairs. Overall application time showed no clear change. Against Bun 1.5.0 and Node 26.15.1, Ibex led on 2/8 V8-v7 scores, 2/13 in-app timings and 11/13 whole-process timings on M6 and 5/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings on Ryzen. [Measurements and controls](#bitwise-field-updates-on-macos-arm64)

On December 19, 2026, forwarding three constructor arguments in the macOS ARM64 JIT reduced CPU time on fixed-work RayTrace by **3.23%** across 60 pairs. Against Bun 1.5.0 and Node 26.15.1, Ibex led on 2/8 V8-v7 scores, 2/13 in-app timings and 10/13 whole-process timings on M6 and 6/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings on Ryzen. [Measurements and controls](#forwarding-three-constructor-arguments-on-macos-arm64)

On December 19, 2026, we kept the existing property read after testing nine variants on M6 and three on Ryzen. The Ryzen trials reduced total application CPU time by 1.1% to 1.5% but slowed the Exact shop and RegExp. Against Bun 1.5.0 and Node 26.15.1, Ibex led on 2/8 V8-v7 scores, 1/13 in-app timings and 10/13 whole-process timings on M6 and 6/8 V8-v7 scores, 2/13 in-app timings and 13/13 whole-process timings on Ryzen. [Measurements and controls](#inline-and-overflow-property-reads-on-the-same-shape)

On December 19, 2026, the macOS ARM64 JIT reduced time in an isolated object filter by 34% to 72% on three M6 Minis. Fixed DeltaBlue retired 0.38% to 0.49% fewer instructions. The timed DeltaBlue tests showed no clear speedup. Against Bun 1.5.0 and Node 26.15.1, Ibex led on 2/8 V8-v7 scores, 2/13 in-app timings and 10/13 whole-process timings on M6. It led on 5/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings on Ryzen. [Filter tests and full comparison](#filtering-packed-object-arrays-on-macos-arm64)

On December 19, 2026, the Linux x86-64 build used **0.86% less CPU for RegExp** and spent **0.57% less time inside the position feed**. Against Bun 1.5.0 and Node 26.15.1, Ibex won 4/8 V8-v7 scores, 3/13 in-app timings and 13/13 process timings on Ryzen. On M6 it won 2/8, 2/13 and 9/13 respectively. [Results and controls](#copying-cached-json-text-after-a-key-match)


On December 19, 2026, we tested nine RegExp changes and kept the existing engine. The [native call experiments](#native-calls-from-the-interpreter-and-compiled-code) include a Linux comparison with the build before the JSON change and results for the unshipped candidate against Bun 1.5.0 and Node 26.15.1.


On December 19, 2026, the M6 position feed spent **2.14% less time in the application** across 2,844 pairs. Ibex with the JIT beat both Bun 1.5.0 and Node 26.15.1 on 2/8 V8-v7 scores, 2/13 in-app timings and 11/13 whole-process timings on M6. [Results and controls](#repeated-numeric-pairs-in-json)

On December 19, 2026, the macOS ARM64 JIT build used **1.96% less CPU for the PostCSS linter** across 1,176 pairs. Ibex beat both Bun 1.5.0 and Node 26.15.1 on 2/8 V8-v7 scores, 2/13 in-app timings and 9/13 whole-process timings on M6. [Results and controls](#starting-a-small-array-with-a-string)

On December 19, 2026, the macOS ARM64 JIT used **4.44% less CPU for protocol parsing** across 906 pairs. Ibex beat both Bun 1.5.0 and Node 26.15.1 on 2/8 V8-v7 scores, 2/13 in-app timings and 9/13 whole-process timings on M6. [Results and controls](#building-a-string-from-bytes-on-macos-arm64)

On December 19, 2026, the macOS ARM64 JIT used **5.83% less CPU for RayTrace** across 204 pairs. Ibex beat both Bun 1.5.0 and Node 26.15.1 on 2/8 V8-v7 scores, 3/13 in-app timings and 10/13 whole-process timings on M6. [Results](#chained-method-calls-on-macos-arm64)

On December 19, 2026, the macOS ARM64 JIT used **2.45% less CPU for RayTrace** across 192 pairs. Ibex beat both Bun 1.5.0 and Node 26.15.1 on 2/8 V8-v7 scores, 2/13 in-app timings and 10/13 whole-process timings on M6. [Results](#returning-a-record-before-filling-its-fields)

On December 19, 2026, Ibex used **2.750% less CPU for protocol parsing on M6** and 0.435% less across 13 apps. Against Bun 1.5.0 and Node 26.15.1, Ibex won 1/8 V8-v7 scores, 2/13 in-app timings and 9/13 whole-process timings on M6 and 4/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings on Ryzen. [Results and controls](#returning-early-after-a-limit-check).

On December 19, 2026, Ibex used **4.66% less CPU on M6** and **4.28% less on Ryzen** for a fixed amount of RegExp work. RayTrace used 0.95% more CPU on M6 over 210 pairs, with an interval spanning zero. Against Bun 1.5.0 and Node 26.15.1, Ibex won 2/8 V8-v7 scores, 2/13 in-app timings and 10/13 whole-process timings on M6. On Ryzen it won 5/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. [Loop detection and results](#replacement-loops-with-an-explicit-method-read)

On December 19, 2026, the macOS ARM64 type check reduced CPU time across 13 apps by **0.190% with the JIT** and **0.295% in interpreter-only builds**. Protocol parsing took 0.240% more CPU with the JIT. In a separate comparison with Bun 1.5.0 and Node 26.15.1, Ibex won 1/8 V8-v7 scores, 1/13 in-app timings and 11/13 whole-process timings. [Type checks and full results](#arm64-object-branches-and-loop-fuel)

On December 19, 2026, Ibex at `896561e9` beat Bun 1.5.0 and Node 26.15.1 on **2/8 V8-v7 tests on M6** and **4/8 on Ryzen**. On the repeat it won **2/13 in-app timings** and **9/13 whole-process timings** on M6. Ryzen gave **2/13** and **13/13** respectively. [Full results and bundler controls](#bun-150-and-node-26151-on-arm64-and-x86-64)

On December 18, 2026, an ARM64 JIT change used **2.425% less CPU time on Splay** and **1.094% more on Richards** in dedicated repeats. We kept the existing write barrier because total CPU time increased across the eight fixed workloads and the 13 applications showed no clear overall gain. Compared with Bun 1.4.5 and Node 26.15.1, the candidate led **2/8 V8-v7 tests** across both orders. It led on **3/13 in-app timings** and **1/13 on repeat**. It led **8/13 whole-process timings** in both batches. [Measurements](#one-branch-for-two-layout-reference-stores-on-arm64)

On December 18, 2026, React server rendering used **2.275% less CPU with the JIT enabled** and **2.094% less in interpreter-only builds** across three M6 minis. With the JIT enabled, total CPU for 13 applications fell 0.251%. Ibex beat Bun and Node on **2 of 8 V8-v7 tests**. In both batches it won **3 of 13 in-app timings** and **10 of 13 whole-process timings**. Linux JIT MiniSearch used 0.472% more CPU in a repeat. [Measurements with and without the JIT](#object-conversion-before-property-enumeration-on-arm64)

On December 18, 2026, the macOS ARM64 JIT used **7.092% less CPU time on Crypto** over 108 pairs. The total CPU time for 13 applications changed by −0.106% (−0.206% to +0.014%). Ibex beat Bun and Node on **2/8 V8-v7 tests**. It led on **3/13 in-app timings** and tied on Hono in both batches. Whole-process wins went from **8/13 to 9/13** on repeat. [Direct calls and measurements](#direct-calls-with-up-to-eight-arguments-on-arm64)

On December 18, 2026, the macOS ARM64 JIT used **2.465% less CPU time on Richards** and **2.741% less on EarleyBoyer** over 108 pairs each. RayTrace used 0.768% more CPU time across 156 pairs. Ibex led Bun and Node on **2/8 V8-v7 tests**. The repeated app comparison gave **3/13 in-app wins** with one additional tie and **8/13 whole-process wins**. [Measurements and controls](#numeric-field-stores-and-constructor-links-on-arm64)

On December 18, 2026, MiniSearch used **1.25% less CPU time** over 1,356 paired runs after Ibex started reusing checked Map entries. On three M6 minis Ibex led Bun and Node on **2/8 V8-v7 tests**, **3/13 in-app timings** (one additional tie) and **8/13 whole-process timings**. [Numeric Map lookups](#numeric-map-lookups-on-arm64) includes the repeat results.

On December 18, 2026, the macOS ARM64 JIT recorded **1.22% less CPU time on fixed-work Splay** across 492 pairs. RayTrace changed by +0.33% across 192 pairs, with an interval spanning zero. Ibex led Bun and Node on **2/8 V8-v7 tests**, **3/13 in-app timings** and **8/13 whole-process timings**. [Tree construction](#writing-sibling-leaves-together-on-macos-arm64).

On December 18, 2026, the macOS ARM64 JIT recorded **0.76% less CPU time on fixed-work Richards** across 84 pairs. Ibex led Bun and Node on **2/8 V8-v7 tests**, **3/13 in-app timings** and **8/13 whole-process timings**. [Direct call frames](#initializing-direct-call-frames-on-macos-arm64).

On December 18, 2026, the macOS ARM64 JIT used **0.87% less CPU time on the protocols app** with [ASCII count and copy](#counting-and-copying-ascii-on-macos-arm64) enabled in the same binary. A separate comparison with the previous build found 0.21% less CPU time. Ibex led Bun and Node on **2/8 V8-v7 tests**, **3/13 in-app timings** and **9/13 whole-process timings** in the first comparison.

On December 18, 2026, the macOS ARM64 JIT used **6.33% less CPU on fixed-work Splay** across 84 pairs. Ibex led Bun and Node on **2/8 timed V8-v7 tests**, **3/13 in-app timings** and **9/13 whole-process timings**. [Measurements and controls](#two-cached-object-layouts-on-macos-arm64).

On December 18, 2026, the ARM64 JIT used **1.295% less CPU on MiniSearch** across 396 pairs. Ibex led Bun and Node on **2/8 timed V8-v7 tests**, **2/13 in-app timings** and **8/13 whole-process timings**. The app repeat gave 3 and 8 wins respectively. [Measurements and controls](#map-iterator-calls-and-edit-distance-on-arm64).

On December 18, 2026, the macOS ARM64 JIT used **2.26% less CPU on fixed-work DeltaBlue** and 0.66% less CPU on the eight fixed inputs together. Ibex led Bun and Node on **2/8 V8-v7 tests**, **2/13 in-app timings** and **8/13 whole-process timings**. The repeated app comparison gave 1/13 and 8/13 wins respectively. [Measurements and controls](#array-push-and-pop-through-fields-on-macos-arm64).

On December 18, 2026, the macOS ARM64 JIT used **1.19% less CPU on PostCSS** and 0.16% less CPU across 13 apps. Ibex led Bun and Node on **2/8 V8-v7 tests** across both engine orders, **4/13 in-app timings** and **8/13 whole-process timings**. [Measurements and controls](#native-character-reads-and-number-predicates-on-macos-arm64).

On December 18, 2026, the macOS ARM64 JIT used **0.82% less CPU on MiniSearch** and 0.21% less CPU across 13 apps. Ibex led Bun and Node on **2/8 V8-v7 tests**, **3/13 in-app timings** and **8/13 whole-process timings**. [Measurements and controls](#opening-map-iterators-and-comparing-two-numbers-on-macos-arm64).

On December 18, 2026, the macOS ARM64 JIT used **2.84% less CPU on fixed-work DeltaBlue** and 0.13% less CPU across 13 apps. Ibex led Bun and Node on **2/8 V8-v7 tests**, **3/13 in-app timings** and **9/13 whole-process timings**. [Measurements and controls](#choosing-arguments-and-forwarding-array-appends-on-macos-arm64).

On December 18, 2026, reading numeric fields directly across object layouts used **2.94% less CPU on fixed-work Splay** in a same-binary comparison on three M6 minis. With the full change Ibex led Bun and Node on **2/8 V8-v7 tests**, **4/13 in-app times** and **8/13 whole-process times**. [Measurements and checks](#numeric-fields-across-object-layouts-and-direct-calls-on-arm64).

On December 18, 2026, the macOS ARM64 JIT used **0.78% less CPU for MiniSearch** and **3.08% less for fixed-work Crypto**. CPU time rose slightly for GraphQL and Prettier. Ibex led Bun and Node on 2 of 8 V8-v7 tests, 4 of 13 in-app timings and 8 of 13 whole-process timings. [Results and controls](#indexed-arithmetic-and-map-key-iterators-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **3.11% less CPU for MiniSearch** and **1.36% less for fixed-work Splay**. Ibex led Bun and Node on 2 of 8 V8-v7 tests, 4 of 13 in-app timings and 8 of 13 whole-process timings. [Results and controls](#shared-field-offsets-and-map-calls-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **7.31% less CPU for fixed-work Richards** and **0.67% less across the 13 applications**. The timed V8-v7 score fell under variable load. Ibex led Bun and Node on 2 of 8 V8-v7 tests, 4 of 13 in-app timings and 7 of 13 whole-process timings. [Results and controls](#predicate-walks-and-call-frames-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **3.02% less CPU for MiniSearch** and **0.50% less across the 13 applications**. Ibex led Bun and Node on 2 of 8 V8-v7 tests, 4 of 13 in-app timings and 8 of 13 whole-process timings. [Results and controls](#map-key-iterators-and-string-prefixes-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **1.72% less CPU for fixed-work Splay**. DeltaBlue’s change against the control was inconclusive. Ibex led Bun and Node on 2 of 8 V8-v7 tests, 3 of 13 in-app timings and 7 of 13 whole-process timings. [Results and controls](#field-methods-called-from-compiled-code-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **1.70% less CPU for GraphQL**. Ibex led Bun and Node on 2 of 8 V8-v7 tests, 4 of 13 in-app timings and 7 of 13 whole-process timings. [Results and controls](#null-and-undefined-array-entries-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **4.80% less CPU for React server rendering** and **1.22% less for MiniSearch**. Ibex led Bun and Node on 2 of 8 V8-v7 tests, 4 of 13 in-app timings and 6 of 13 whole-process timings. [Results and controls](#string-appends-and-map-entry-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **9.39% less CPU on MiniSearch** and **3.90% less on fixed-work Splay**. The timed Splay score rose 2.14%. Ibex led Bun and Node on 2 of 8 V8-v7 tests, 4 of 13 in-app timings and 6 of 13 whole-process timings. [Results and controls](#map-keys-and-recursive-allocation-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **1.51% less CPU on fixed-work RayTrace** in 24 paired rounds. The timed RayTrace score was unchanged within measurement uncertainty. Ibex led Bun and Node on 2 of 8 V8-v7 tests, 4 of 13 in-app timings and 7 of 13 whole-process timings. [Results and controls](#numeric-calls-feeding-constructors-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **2.88% less CPU on GraphQL** and **1.95% less on protocol parsing** in 24 paired rounds against the updated parent. Across 13 apps, CPU time fell 0.67%. Ibex led Bun and Node on 2 of 8 V8-v7 tests, 4 of 13 in-app timings and 7 of 13 whole-process timings. [Results and controls](#forward-array-reads-and-dataview-calls-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT raised the **timed DeltaBlue score by 5.37%**. The V8-v7 score rose **0.89%** across six paired rounds. Ibex led Bun and Node on 2 of 8 V8-v7 workloads, 4 of 13 in-app timings and 6 of 13 whole-process timings. [Results and controls](#array-methods-and-late-global-reads-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **2.65% less CPU on fixed Richards** and **1.19% less on Splay**. DeltaBlue used **0.58% more**. Ibex led both peers on 2 of 8 V8-v7 tests and 4 of 13 in-app timings. [Results and controls](#reference-stores-and-field-negation-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **2.82% less CPU on fixed Richards** and **0.64% less across 13 applications**. Ibex led Bun and Node on 2 of 8 V8-v7 workloads, 4 of 13 in-app timers and 6 of 13 whole-process timings. [Results and checks](#method-calls-on-indexed-values-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT raised timed **EarleyBoyer by 21.97%**, **RayTrace by 8.77%** and the **overall V8-v7 score by 3.12%**. Richards scored 2.75% lower. Ibex led Bun and Node on 2 of 8 V8-v7 workloads, 4 of 13 in-app timers and 6 of 13 whole-process timings. [Results and checks](#repeated-field-reads-and-global-lookups-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **7.11% less CPU on fixed RayTrace**, **1.69% less on fixed EarleyBoyer** and **5.01% less on MiniSearch**. Ibex led Bun and Node on 2 of 8 V8-v7 workloads, 4 of 13 in-app timers and 6 of 13 whole-process timings. [Results and checks](#numeric-records-comparisons-and-logarithms-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **10.50% less CPU on PostCSS** and **1.20% less across 13 applications**. Ibex beat both Bun and Node on 2 of 8 V8-v7 workloads, 4 of 13 in-app timers and 6 of 13 whole-process timings. [Results and checks](#indexed-reads-and-object-literals-on-macos-arm64)

On December 18, 2026, the macOS ARM64 JIT used **9.18% less CPU on fixed EarleyBoyer** and scored **2.87% higher on timed EarleyBoyer**. The overall V8-v7 score change was within measurement noise. Ibex beat both Bun and Node on 2 of 8 V8-v7 workloads and 4 of 13 in-app timers. [Measurements and checks](#two-field-constructors-and-ordinary-instance-checks-on-macos-arm64)

On December 18, 2026, the ARM64 JIT used **22.52% less CPU on spatial** and **12.23% less on NavierStokes**. CPU time changed by −2.12% for the 13 applications and −0.10% across all eight fixed inputs. Ibex beat both peers on 2/8 V8-v7 tests and 4/13 applications by execution time.

On December 18, 2026, the macOS ARM64 JIT used **38.61% less CPU on Splay** and its median Splay score rose **45.92%**. CPU time changed by −1.495% across all eight fixed inputs and −0.13% across 13 applications. Ibex beat both peers on 2/8 V8-v7 tests and 4/13 application execution times. [Results and repeats](#recursive-records-on-two-m6-minis)

On December 18, 2026, the macOS ARM64 JIT used **15.20% less CPU on Splay** and its median Splay score rose **18.36%**. CPU time changed by −0.51% across all eight fixed inputs and −0.10% across 13 applications. Ibex beat both peers on 2/8 V8-v7 tests and 4/13 application execution times. [Results and repeats](#repeated-literals-on-two-m6-minis)

On December 18, 2026, paired stores in the macOS ARM64 JIT reduced CPU time by **7.91% on EarleyBoyer** and **5.86% on Richards**. CPU time changed by −3.29% across all eight fixed inputs and −0.495% across 13 applications. Ibex beat both peers on 2/8 V8-v7 tests and 4/13 application execution times. [Results and repeats](#paired-stores-on-two-m6-minis)

On December 18, 2026, direct calls between compiled functions and a Clang change on macOS ARM64 reduced CPU time by **3.98% on Richards** and **3.49% on RegExp**. EarleyBoyer changed by +1.93% and the 13 applications together by −0.34% including repeats. Ibex beat both peers on 2/8 V8-v7 tests and 4/13 application execution times. [Results and repeats](#direct-entry-on-two-m6-minis)

On December 17, 2026, the ARM64 JIT used **1.40% less CPU on RayTrace** and stopped charging twice for some method calls. RegExp CPU changed by +1.45% and application CPU by +0.11% including repeats. Ibex beat both peers on 2/8 V8-v7 tests and 4/13 application execution times. [Results and repeats](#indexed-method-calls-on-two-m6-minis)

On December 17, 2026, passing call details in registers on macOS ARM64 reduced CPU time by **0.865% across the eight fixed workloads**. Application CPU changed by +0.085% including the repeat. Ibex beat both peers on 2/8 V8-v7 tests and 4/13 application execution times. [Results and repeats](#packed-call-sites-on-two-m6-minis)

On December 17, 2026, compact collection of four-slot records and numeric arrays on macOS ARM64 changed process CPU by **−6.48% on Splay** and **−2.02% on EarleyBoyer**. Across all eight fixed inputs the change was −0.81%. Across the 13 applications it was +0.077% including the repeat. Ibex beat both peers on 2/8 V8-v7 tests and 4/13 application execution times. [Measurements](#compact-minor-collection-on-two-m6-minis)

On December 17, 2026, inlining cached global reads on macOS ARM64 changed process CPU time by **−0.32% on RayTrace**, −0.205% across all eight fixed inputs and −0.055% across 13 applications. Ibex beat both peers on 2/8 V8-v7 tests and 4/13 application execution times. [Results and repeats](#cached-global-reads-on-two-m6-minis)

On December 17, 2026, direct field comparisons on macOS ARM64 reduced CPU time by **1.555% on DeltaBlue** and by **0.35% across the eight fixed inputs**. RayTrace used 0.57% more CPU. Ibex beat both peers on 2/8 V8-v7 tests and 4/13 application execution times. [Results and repeats](#field-comparisons-on-two-m6-minis)

On December 17, 2026, shorter compiled calls on macOS ARM64 reduced CPU time by **0.77% across the eight fixed inputs** and by **3.08% on Richards**. Application CPU rose 0.072%. Ibex beat both peers on 2/8 V8-v7 tests and 4/13 application execution times. [Results and repeats](#compiled-closure-calls-on-two-m6-minis)

On December 17, 2026, the ARM64 JIT used **5.24% less CPU across eight fixed workloads** than [76086ef7](https://github.com/expo/ibex/commit/76086ef760edd725deb7e65db0a68c00b61c672c). Crypto used 33.66% less. Application execution time was essentially unchanged. [Scores, regressions and checks](#arm64-indexed-writes-and-short-methods-on-two-m6-minis)

On December 17, 2026, the ARM64 JIT used **2.655% less CPU across eight fixed workloads** and 0.36% less across 13 apps than [bad872f5](https://github.com/expo/ibex/commit/bad872f52c1df0bacd0beb11ebadb9d68297a9d3). [M6 scores, application times and checks](#arm64-stack-frames-and-reloads-on-two-m6-minis)

On December 17, 2026, shorter ARM64 object reads cut CPU time by **2.34% across eight fixed workloads** and 0.10% across 13 apps compared with [aecca916](https://github.com/expo/ibex/commit/aecca916e52faeeaa8aee9604d964250166af2ed). [M6 scores, application times and checks](#arm64-object-reads-on-three-m6-minis)

On December 17, 2026, the ARM64 JIT used **7.69% less CPU on Richards** and 1.15% less across eight fixed inputs on two M6 minis than [761fcc96](https://github.com/expo/ibex/commit/761fcc96a66856dca5c9cf259285adbfe2d80c59). [M6 scores, application times and checks](#refilling-fuel-at-inlined-calls-on-three-m6-minis)

On December 17, 2026, filtering JIT retries cut CPU time by **2.27% on the spatial app** and 0.14% across 13 apps compared with [92b89c23](https://github.com/expo/ibex/commit/92b89c2392d27108897e579054a257adc5198fe4). [M6 scores, application times and checks](#adaptive-jit-retries-on-three-m6-minis)

On December 17, 2026, the ARM64 JIT used **24.23% less CPU time on DeltaBlue** and 7.39% less across eight fixed workloads than [4b7cc3e0](https://github.com/expo/ibex/commit/4b7cc3e0e686c3dbef1bc3d98e2acfc40a66f44f). [M6 scores, application times and checks](#inline-collection-reads-on-three-m6-minis)

On December 17, 2026, the ARM64 JIT used **12.61% less CPU time on EarleyBoyer** and **7.29% less on Richards** than [98ef882a](https://github.com/expo/ibex/commit/98ef882ad7d47b41afb5df3e0a4c59b28dcb9420) for the same work. [M6 scores, application times and tradeoffs](#compiled-record-methods-on-three-m6-minis)

On December 17, 2026, Ibex with JIT on ARM64 macOS used **5.61% less CPU time on React DOM** and 0.90% less across all 13 applications than [0184e922](https://github.com/expo/ibex/commit/0184e922d8a850bde4717ec907c3f1bd385f625a). [Full results against Bun 1.4.5 and Node 26.15.1](#shared-arm64-interpreter-paths-on-three-m6-minis)

On December 17, 2026, the ARM64 JIT used **9.47% less CPU time on MiniSearch** and 1.19% less across all 13 applications than [70847632](https://github.com/expo/ibex/commit/70847632f844ba8e5e66a477bbc9be9c14056f3b). [M6 measurements and tradeoffs](#iterator-calls-comparisons-and-shared-exits-on-three-m6-minis)

On December 17, 2026, Ibex with JIT used **3.24% less CPU time** than [7bc3de7e](https://github.com/expo/ibex/commit/7bc3de7ecbae7630a37d0e047fc5bc5af56aac70) for the same Richards workload. [M6 measurements and tradeoffs](#integer-fields-and-method-calls-on-three-m6-minis)

On December 17, 2026, Ibex with JIT cut position-feed execution time by **2.69%** on three M6 minis. [V8-v7 scores and application timings](#array-construction-and-iteration-on-three-m6-minis)

On December 17, 2026, Ibex with JIT used **4.515% less CPU time** on a fixed amount of DeltaBlue work. [V8-v7 scores and application timings](#cached-field-selection-on-three-m6-minis)

On December 17, 2026, the ARM64 JIT used **4.36% less CPU time** on a fixed amount of RayTrace work. [V8-v7 scores and application timings](#numeric-field-reads-on-three-m6-minis)

On December 17, 2026, native string loops cut position-feed execution time by **10.08%** on three M6 minis. [V8-v7 scores and application timings](#native-string-loops-on-three-m6-minis)

On December 17, 2026, the compact JSON writer cut position-feed execution time by **6.08%** on three M6 minis. [V8-v7 scores and application timings](#compact-json-output-on-three-m6-minis)

On December 17, 2026, the ARM64 build with fewer register saves and shorter pointer reads used **1.19% less CPU time on eight fixed workloads** and **0.17% less on 13 applications**. [V8-v7 scores and application timings](#arm64-register-saves-and-pointer-expansion-on-three-m6-minis)

On December 17, 2026, the ARM64 JIT reduced CPU time by **6.00% on Splay**, **4.48% on EarleyBoyer** and **3.50% on RayTrace**. [V8-v7 scores and application timings](#record-construction-and-traversal-on-three-m6-minis)

On December 17, 2026, changes to ARM64 fuel handling, writes and method calls cut Ibex CPU time by **13.12% on Richards** and **7.85% on DeltaBlue**. [V8-v7 scores and application timings](#fuel-refills-and-guarded-writes-on-three-m6-minis)

On December 17, 2026, Ibex cut execution time by **11.72% on the shop page** and **6.53% on the position feed** across three M6 minis. [V8-v7 scores and application timings](#short-decimal-conversions-on-three-m6-minis)

On December 17, 2026, shorter calls to read-only methods cut Ibex CPU time by **26.45% on DeltaBlue** and **9.28% across eight fixed workloads** on three M6 minis. [V8-v7 scores and application timings](#read-only-methods-on-three-m6-minis)

On December 17, 2026, the ARM64 JIT used **63.11% less CPU on Crypto** and **14.03% less across eight fixed workloads** on three M6 minis. [V8-v7 scores and application timings](#integer-array-updates-on-three-m6-minis)

On December 17, 2026, native iterator calls and integer edit distance loops reduced Ibex CPU time by **32.02% on MiniSearch** and **5.33% across 13 apps** on three M6 minis. [Application timings and V8-v7 scores](#native-iterator-calls-and-edit-distance-on-three-m6-minis)

On December 17, 2026, Ibex took the lead on **NavierStokes** and retained its **RegExp** lead on three M6 minis. Total CPU time fell **1.59%** across eight fixed workloads and rose **0.24%** across 13 apps. [Packed array loops and measurements](#packed-array-loops-on-three-m6-minis)

On December 17, 2026, changing when the ARM64 JIT compiles functions in large modules cut total CPU time by **0.64%** across 13 apps and by **4.57%** on the spatial app. [Adaptive scheduling on three M6 minis](#adaptive-scheduling-on-three-m6-minis)

On December 17, 2026, two interpreter changes reduced CPU time by **0.21%** across 13 apps and **0.59%** across eight fixed V8-v7 workloads on three M6 minis with JIT enabled. Individual results varied, including a **1.20% slowdown on Richards**. [Scores and tradeoffs](#adjacent-interpreter-instructions-on-three-m6-minis)

On December 17, 2026, Ibex beat both peers on **RegExp** across three M6 minis. Median V8-v7 scores were **49,417** for Ibex, **44,594** for Bun and **28,849** for Node. Ibex led on **1 of 8** V8-v7 scores, **2 of 13** in-app timings and **6 of 13** whole-process timings. [Scores and CPU costs](#regexp-scans-on-three-m6-minis)

On December 17, 2026, using the assigned ARM64 floating-point registers sped up numerical code on two M6 minis and two physical Android phones. On the merged revision, M6 throughput rose 3.5% across eight fixed-work benchmarks. The measured 0.4% gain across 13 applications was within timing uncertainty. [M6 and Pixel measurements](#arm64-registers-on-m6-and-pixel)

On December 17, 2026, direct comparisons and shorter constant loads reduced Ibex JIT CPU time by **0.31%** across 13 apps and **6.6%** on fixed-work NavierStokes. Ibex beat both peers on **2 of 13** in-app timings, **6 of 13** whole-process timings and **0 of 8** V8-v7 scores. [Results from three M6 minis](#direct-comparisons-and-constant-loads-on-three-m6-minis)

December 16, 2026. Seven engines ran 13 project applications and four additional library workloads. Five engines also ran with their native JIT enabled. All scored timings passed an output check on every iteration.

The shipped JIT-less interpreter at `0f955a59` delivered **50.4–50.7% more throughput** than the original interpreter across 13 applications on three M6 minis. The final change improved throughput by 1.1–1.2% over the preceding release. [Release comparison](#allocator-json-and-interpreter-measurements)

## Interpreter and JIT throughput

The table uses the same 15 workloads for every speed comparison, with JIT-less V8 at 1.00×. Higher is faster. Coverage counts all 17 workloads. The separate JIT gain column compares each engine with its interpreter on this same shared set.

| Engine | Interpreter throughput | JIT throughput | JIT gain | Interpreter passes | JIT passes |
| --- | --- | --- | --- | --- | --- |
| Ibex | 1.40× | 1.40× | 1.00× | 17/17 | 17/17 |
| V8 (Node) | 1.00× | 4.80× | 4.80× | 17/17 | 17/17 |
| Hermes | 0.92× | 1.29× | 1.41× | 17/17 | 17/17 |
| JavaScriptCore | 0.91× | 6.08× | 6.71× | 17/17 | 17/17 |
| Brimstone | 0.58× | — | — | 17/17 | — |
| QuickJS | 0.51× | — | — | 17/17 | — |
| Chamois | 0.33× | 0.34× | 1.02× | 15/17 | 15/17 |

The shared set contains 11 workloads used in Ibex optimization and 4 added library workloads. Ibex’s interpreter delivered 1.51× JIT-less V8 throughput on the former and 1.13× on the latter.

### JIT speedup on every workload each engine passed in both modes

| Engine | Matched workloads | JIT / interpreter | 95% interval |
| --- | --- | --- | --- |
| V8 (Node) | 17 | 4.59× | 4.57×–4.61× |
| JavaScriptCore | 17 | 6.53× | 6.47×–6.57× |
| Hermes | 17 | 1.44× | 1.43×–1.45× |
| Ibex | 17 | 1.01× | 1.01×–1.02× |
| Chamois | 15 | 1.02× | 1.02×–1.03× |

## Per-workload timings

Median milliseconds per iteration across ten fresh processes. Lower is faster. A dash marks a missing verified result.

### Interpreters

| Workload | V8 (Node) | JavaScriptCore | QuickJS | Hermes | Brimstone | Ibex | Chamois |
| --- | --- | --- | --- | --- | --- | --- | --- |
| exact3-shop-page | 0.33 | 0.36 | 0.65 | 0.42 | 0.79 | 0.17 | 0.97 |
| server-access-log | 0.76 | 0.71 | 1.44 | 1.18 | 1.81 | 0.36 | 0.88 |
| server-position-feed | 1.18 | 0.97 | 5.72 | 1.91 | 3.93 | 0.94 | 1.17 |
| react-tsx-native | 8.00 | 9.17 | 18.17 | 8.50 | 18.67 | 5.58 | 11.92 |
| edge-api-hono | 2.88 | 3.07 | 5.57 | 4.93 | 7.00 | 2.77 | 23.22 |
| graphql-engine | 35.67 | 43.92 | 56.25 | 30.00 | 56.67 | 21.58 | 55.67 |
| react-dom-ssr | 20.38 | 23.19 | 44.75 | 15.69 | 45.06 | 15.50 | 43.12 |
| search-etl-minisearch | 70.88 | 68.00 | 124.00 | 63.50 | 143.88 | 37.25 | 255.62 |
| css-linter-postcss | 18.62 | 22.81 | 30.31 | 17.88 | 27.44 | 14.44 | 30.88 |
| prettier-format-js | 71.38 | 97.25 | 118.50 | 64.25 | 125.75 | 50.25 | — |
| async-sse-pipeline | 2.91 | 3.12 | 9.81 | 11.94 | 7.12 | 2.69 | — |
| protocols-msgpack-xml-csv | 46.50 | 53.00 | 71.38 | 45.88 | 70.88 | 31.00 | 76.00 |
| spatial-delaunay-rbush | 34.62 | 40.81 | 41.38 | 27.44 | 38.00 | 23.19 | 40.25 |
| marked-readme | 0.69 | 1.08 | 5.16 | 1.07 | 0.86 | 0.98 | 59.01 |
| mustache-catalog | 0.28 | 0.33 | 0.50 | 0.36 | 0.44 | 0.20 | 0.56 |
| js-yaml-config | 0.91 | 0.97 | 1.25 | 0.92 | 1.17 | 0.59 | 1.33 |
| pako-roundtrip | 2.69 | 2.62 | 2.61 | 1.97 | 2.28 | 2.47 | 120.41 |

### JIT enabled

| Workload | V8 (Node) JIT | JavaScriptCore JIT | Hermes JIT | Ibex JIT | Chamois JIT |
| --- | --- | --- | --- | --- | --- |
| exact3-shop-page | 0.19 | 0.11 | 0.35 | 0.17 | 0.97 |
| server-access-log | 0.51 | 0.28 | 1.12 | 0.34 | 0.89 |
| server-position-feed | 0.52 | 0.46 | 1.73 | 0.96 | 1.10 |
| react-tsx-native | 2.33 | 1.67 | 6.25 | 5.75 | 11.79 |
| edge-api-hono | 0.80 | 0.68 | 3.43 | 2.80 | 23.28 |
| graphql-engine | 6.17 | 5.50 | 17.50 | 21.83 | 56.67 |
| react-dom-ssr | 3.12 | 2.75 | 9.75 | 15.62 | 44.69 |
| search-etl-minisearch | 13.12 | 8.00 | 47.00 | 37.75 | 244.62 |
| css-linter-postcss | 3.81 | 3.12 | 11.06 | 14.50 | 28.25 |
| prettier-format-js | 11.75 | 10.25 | 37.00 | 51.50 | — |
| async-sse-pipeline | 1.62 | 1.06 | 7.06 | 2.19 | — |
| protocols-msgpack-xml-csv | 5.50 | 5.25 | 26.75 | 29.25 | 66.50 |
| spatial-delaunay-rbush | 3.12 | 2.75 | 14.25 | 21.19 | 40.12 |
| marked-readme | 0.15 | 0.14 | 1.01 | 0.98 | 58.89 |
| mustache-catalog | 0.05 | 0.04 | 0.31 | 0.20 | 0.52 |
| js-yaml-config | 0.09 | 0.08 | 0.49 | 0.61 | 1.29 |
| pako-roundtrip | 0.28 | 0.22 | 1.34 | 2.55 | 120.30 |

## Compatibility

**Chamois in both modes** failed prettier-format-js (missing check output), async-sse-pipeline (missing check output).

The first run found that Marked 4.3.0 calls String.prototype.trimRight when tokenizing a list. The fix installs trimRight and trimLeft as aliases of the existing trimEnd and trimStart functions before realm lockdown. The final run uses the original Marked package and the saved reference digest. [Ibex fix](https://github.com/expo/ibex/commit/d5a63eeca92ae632b1bb42674bd3e11717d2f637) · [ECMAScript legacy string aliases](https://tc39.es/ecma262/multipage/additional-ecmascript-features-for-web-browsers.html#sec-string.prototype.trimright)

Ibex’s default ARM64 JIT reported native code for 8 of the 17 workloads in a separate untimed pass on the M6. Those workloads were server-position-feed, graphql-engine, search-etl-minisearch, css-linter-postcss, prettier-format-js, protocols-msgpack-xml-csv, spatial-delaunay-rbush, pako-roundtrip. The other workloads ran with the JIT enabled and reported zero compiled functions.

## Builds and timing

| Engine | Version | JIT-enabled command |
| --- | --- | --- |
| V8 (Node) | V8 14.6.202.34-node.58 via Node 26.15.0 | node (default JIT tiers) |
| JavaScriptCore | macOS JavaScriptCore 22626 | jsc --useJIT=true |
| QuickJS | Bellard QuickJS 2026-06-04, 1cbb32a0 | Bytecode interpreter |
| Hermes | Hermes static_h, ff61baab, HBC 100 | Release HERMESVM_ALLOW_JIT=2, hermes -Xjit=on |
| Brimstone | Brimstone 3688945d, Cargo release | Bytecode interpreter |
| Ibex | Ibex d5a63eec | cargo build --release -p ibex-cli --features jit, ibex3 --jit |
| Chamois | Chamois v0.4.0 | chamois --jit <chbc> |

Mac mini D, Apple M6, Mac18,5, 32 GiB, 12 cores (6 efficiency, 4 performance, 2 super), macOS 27.3 (26C62). Each engine runs one warmup and a fixed batch per fresh process. Check the warmup and every iteration against reference Node 24.18.0. Seed 621102 rotates engine order within each workload and shuffles workloads each round. In-app elapsed excludes CLI startup, parsing and offline compilation. Process wall and CPU times are separate.

Each phase measures a fresh process after one application-level warmup. JIT compilation and tier changes inside the timed batch count toward the result. The expanded phase increases short batch lengths based on a pilot of JIT-enabled V8 and JSC. Its manifest records the exact trip counts and checksums. Each expanded workload uses identical JavaScript across modes. Bytecode engines use the same precompiled workload in both modes.

V8 used the Node binary in both modes. Apple JSC reported useLLInt=true with useJIT=false for its interpreter. The Hermes interpreter was built with JIT support disabled. The JIT-enabled Hermes build used the same source revision and HBC files. Ibex used an interpreter-only build and a release build with the jit feature at the same source revision.

Geometric mean of paired throughput ratios, weighted equally over workloads and rounds. 95% intervals resample 10 whole rounds with replacement 4,000 times, seed 20261216, holding workloads fixed.

The six performance and super cores averaged 100.0% idle in the two-second samples before each expanded round. No thermal or performance warnings appeared in the round checks. Spotlight background activity was visible on efficiency cores during setup.

The four added workloads exercise Marked 4.3.0, Mustache 4.2.0, js-yaml 3.14.1 and pako 1.0.11. The application bodies, fixture hashes, verified output sequences, per-launch wall and CPU measurements, and run order are identified in the measurement record. [All measurements](results-js-engines-m6.json)

## JIT-less interpreter follow-up on three M6 minis

The mobile follow-up compares the same 13 applications on two physical Android phones, ARM64 iOS Simulator and Mac mini D. [ARM64 mobile measurements and build instructions](jitless-arm-mobile.md)

The macOS arm64 interpreter now groups consecutive register moves. Across the 13 original applications, the full profile-guided release gained **0.6–0.9%** over individually dispatched moves and **42.6–43.0%** over the original interpreter on three M6 minis. Each cell gives the geometric mean of in-process throughput and a paired 95% interval across 24 rounds. All 13 apps were excluded from profile training. The source and build experiments used Clang 23 and fixed Rust objects. We checked the move change with fresh Cargo release builds as well. The ordinary builds used Apple Clang. [Raw timings, CPU samples, profiles and source patches](results-jitless-m6-dispatch.json)

| Throughput comparison | M6 D | M6 E | M6 F |
| --- | ---: | ---: | ---: |
| Grouped moves / individual moves, ordinary release | 0.998× (0.991–1.007) | 0.999× (0.992–1.007) | 1.005× (0.996–1.015) |
| Grouped moves / individual moves, ordinary repeat | 1.002× (0.999–1.006) | 1.002× (1.001–1.004) | 1.003× (1.001–1.005) |
| Grouped moves / individual moves, profile-guided | 1.004× (0.997–1.012) | 1.009× (1.002–1.015) | 1.007× (1.000–1.014) |
| Grouped moves / individual moves, independent repeat | 1.006× (1.004–1.007) | 1.007× (1.005–1.009) | 1.004× (1.001–1.006) |
| Individual moves / original interpreter, repeat | 1.419× (1.416–1.421) | 1.419× (1.416–1.421) | 1.416× (1.409–1.421) |
| Grouped moves / original interpreter, repeat | 1.427× (1.424–1.429) | 1.429× (1.427–1.431) | 1.421× (1.413–1.426) |
| Grouped moves / individual moves, full Cargo rebuilds | 1.007× (1.004–1.009) | 1.006× (1.004–1.008) | 1.009× (1.006–1.012) |
| Fully rebuilt grouped moves / original interpreter | 1.426× (1.423–1.429) | 1.430× (1.428–1.433) | 1.428× (1.425–1.432) |

The profile-guided repeat ran the original interpreter at `e4126815` with its original bytecode. Both current executables used the shipping compiler's identical bytecode. Every process checked the full output sequence, checksum and iteration count. The initial studies measured CPU idle and thermal conditions before each round. The repeat studies measured idle before and after each complete run. The full Cargo rebuilds used the same Rust profile and separate frontend C profiles. LLVM discarded six Rust functions’ profile counts after reporting control-flow hash mismatches in each release build.

A separate diagnostic counted 17,175,854 transfers from one register move to another across the 13 apps, including 4,370,034 in GraphQL and 3,012,039 in React DOM. In the independent repeat, grouping moves improved GraphQL by 1.7% on mini D, 1.8% on mini E and 1.9% on mini F. A targeted VM test jumps to each interior position in a chain of dependent moves under a one-unit fuel grant.

### Typed-array, property and build comparisons

| Throughput comparison | M6 D | M6 E | M6 F |
| --- | ---: | ---: | ---: |
| Typed-array bounds in elements | 0.997× (0.991–1.003) | 0.998× (0.990–1.006) | 1.000× (0.994–1.007) |
| Typed-array bounds using the absolute byte offset | 0.994× (0.987–1.001) | 1.000× (0.994–1.008) | 0.995× (0.986–1.004) |
| Small literal load after a typed-array read | 0.997× (0.990–1.005) | 1.001× (0.995–1.008) | 0.998× (0.989–1.006) |
| Continue cached field reads through the preceding result | 0.993× (0.986–1.001) | 0.991× (0.984–1.000) | 0.996× (0.987–1.004) |
| Continue cached field reads through the same receiver | 0.992× (0.985–0.998) | 0.993× (0.986–1.001) | 0.996× (0.988–1.003) |
| Apple linker with 545 profile-ranked symbols | 1.001× (0.991–1.011) | 0.997× (0.990–1.003) | 0.997× (0.987–1.007) |
| LLVM Mach-O linker | 1.006× (0.997–1.015) | 0.997× (0.990–1.002) | 1.001× (0.993–1.009) |
| Clang IR-level instrumentation | 0.994× (0.986–1.002) | 0.988× (0.980–0.996) | 0.993× (0.985–1.002) |
| ExtTSP basic-block placement in the dispatcher | 1.002× (0.994–1.009) | 0.999× (0.992–1.007) | 0.998× (0.989–1.007) |

The release keeps the existing typed-array bounds checks, property-read handlers and profile-guided layout. The private typed-array read path ran 25,987,153 times across MiniSearch, Delaunay/RBush and the protocols workload. The other ten apps recorded zero. All four source variants in the bounds and dispatch comparisons matched Node on 598 typed-array results, including offset views, resizing, detached buffers and floating-point edge cases. The link and compiler comparisons used identical Rust objects. The Apple linker control with the macOS 26.5 SDK reproduced the code section of the shipping SDK build. Clang IR training and frontend training used the same 26 inputs and 32 processes each.

Across all nine studies, the three minis completed 24,648 validated timed processes. The archive includes per-application timings and a separate opcode-transition profile. [Complete measurement archive](results-jitless-m6-dispatch.json)

### Interpreter and compiler jump experiments

A transfer counter recorded 3.17 million short less-than branches falling through to a forward jump in MiniSearch and 2.20 million numeric increments falling through to a backward jump in GraphQL. We tested direct dispatch to the existing jump handlers on macOS arm64. A separate compiler trial redirected forward branches that landed on a jump, preserving the number and destination of charged backedges. Each entry gives candidate throughput divided by control throughput across the same 13 applications, with a paired 95% interval.

| Change | Mini D | Mini E | Mini F |
| --- | ---: | ---: | ---: |
| After a numeric increment | 0.996× (0.994–0.997) | 0.995× (0.993–0.997) | 0.991× (0.987–0.994) |
| After a false short less-than branch | 1.002× (1.000–1.004) | 1.000× (0.999–1.002) | 0.998× (0.994–1.002) |
| Both dispatcher changes | 0.999× (0.997–1.000) | 0.998× (0.996–1.000) | 0.993× (0.988–0.997) |
| Compiler jump threading | 1.003× (1.001–1.005) | 1.002× (1.000–1.004) | 1.000× (0.998–1.002) |

The dispatcher trials used 24 rounds per machine. The compiler trial used 20 rounds per machine and changed 15 of the 17 compiled fixtures. On an EPYC 9454 Linux JIT, its throughput was 0.991× (0.989–0.993) relative to current bytecode. All 5,824 timed processes matched the expected iteration sequences. The three dispatcher trials and the compiler trial remain experimental. [Timings, bytecode hashes and experimental patches](results-jitless-m6-dispatch.json)

### Iterator, getter and JSON experiments

On mini D, 29% of Hono’s sampled execution time was in the iterator step. Across the 13 apps a separate diagnostic counted 1,254,083 calls to a three-instruction getter that reads a captured array and 236,533 calls to a getter returning its receiver. We tested each shortcut separately, then rebuilt the combined candidate after the Map and Set change at `665bb7f2`. Each cell shows the equal-weight application throughput ratio with its paired 95% interval across 24 rounds.

| Comparison | Mini D | Mini E | Mini F |
| --- | ---: | ---: | ---: |
| JSON records in one nursery allocation | 1.000× (0.998–1.001) | 1.003× (1.000–1.006) | 1.003× (1.000–1.005) |
| Combined packed-array and length guard | 0.991× (0.989–0.993) | 0.992× (0.990–0.994) | 0.992× (0.989–0.995) |
| Inline iterator step, matched Rust objects | 1.001× (1.000–1.003) | 1.002× (1.000–1.005) | 1.003× (1.001–1.006) |
| Direct return from two getters, matched Rust objects | 1.002× (1.000–1.005) | 1.004× (1.002–1.006) | 1.003× (1.002–1.005) |
| Inline iterator step, full release | 1.002× (1.000–1.005) | 1.001× (0.999–1.003) | 1.001× (0.998–1.003) |
| Iterator and getters, full release before Map change | 1.003× (1.001–1.005) | 1.000× (0.996–1.004) | 1.002× (1.000–1.004) |
| Iterator and getters / current main, profile-guided | 1.005× (1.002–1.008) | 1.003× (1.001–1.005) | 1.001× (0.998–1.004) |
| Iterator and getters / current main, ordinary | 1.001× (0.999–1.004) | 1.002× (1.000–1.003) | 0.999× (0.997–1.001) |
| Current main / original, profile-guided | 1.426× (1.419–1.431) | 1.427× (1.421–1.432) | 1.431× (1.428–1.434) |
| Iterator and getters / original, profile-guided | 1.433× (1.430–1.436) | 1.432× (1.424–1.437) | 1.433× (1.429–1.436) |

The macOS arm64 interpreter now inlines the existing iterator step and recognizes the two verified getter bodies. On the latest profile-guided builds GraphQL gained 2.1–2.2% and Hono gained 0.5–1.5%. MiniSearch ranged from a 0.2% loss to a 0.9% gain. The original comparator used the runtime and bytecode from `e4126815`. All 13 applications were held out of training.

The JSON allocation experiment sped up access-log processing by 1.4–2.5% with a suite gain below 0.3%. The combined array guard shortened 9 of 17 bytecode fixtures and slowed the suite on every mini. Mixing four additional library profiles into training at three different weights gave inconsistent results. These three changes remain experimental.

The nine studies include 29,952 verified timed processes. The combined candidate passed all 83 conformance cases both normally and under GC stress, 107 Test262-core cases and five real-library tests. The getter tests cover paused fuel, receivers, holes, indexed properties and thrown exceptions. [Raw timings, profiles, source changes and checks](results-jitless-m6-iterators.json)

### String comparison, closure captures and register frames

We measured short-string comparison, JSON writing, closure capture decoding, iterator and property access, compiler instruction scheduling and register allocation. The three minis ran 39,312 timed application processes across these experiments. Each process checked the complete answer sequence. Each entry gives candidate throughput divided by its control across 13 applications, with a paired 95% interval. The capture release comparison uses the geometric mean of two byte-identical controls.

| Comparison | Mini D | Mini E | Mini F |
| --- | ---: | ---: | ---: |
| Short-string fast paths, repeat | 1.002× (1.000–1.004) | 1.002× (1.000–1.005) | 1.000× (0.998–1.003) |
| Disable the pre-RA instruction scheduler, repeat | 1.001× (0.999–1.003) | 0.999× (0.996–1.002) | 0.999× (0.995–1.002) |
| Flat JSON records | 0.997× (0.995–0.999) | 0.996× (0.993–0.999) | 0.993× (0.989–0.996) |
| Map.values cursor fast path | 1.002× (1.000–1.004) | 1.001× (0.999–1.004) | 1.002× (0.998–1.007) |
| More aggressive frame compaction | 1.001× (0.999–1.003) | 1.003× (1.001–1.006) | 1.001× (0.997–1.004) |
| Four captures, matched Rust objects | 1.003× (1.001–1.005) | 1.002× (0.998–1.005) | 1.002× (1.000–1.004) |
| Four captures, exact-source profile-guided release | 1.001× (0.999–1.003) | 1.003× (1.001–1.005) | 1.002× (1.000–1.005) |
| Four captures, ordinary release | 1.000× (0.998–1.002) | 0.999× (0.997–1.002) | 0.998× (0.996–1.001) |
| Four captures, full release / original interpreter | 1.436× (1.427–1.443) | 1.439× (1.432–1.443) | 1.439× (1.436–1.441) |

A compile-time tag assertion invalidated one function's C profile in the first rebuild. We regenerated the canonical profile from the exact final source before the release comparison. The capture counter found 8.59 million four-slot groups containing only objects or cells and another 2.10 million groups also containing small integers. The full release's PostCSS throughput changed by 2.2–2.9% across the three minis. A nine-capture probe checked object identity, symbols, signed and boxed numbers, mixed captures and a partial tail. The candidate and control agreed on results, exception status and fuel usage in ordinary and GC-stress runs.

Hono performed 1.95 million Map.values steps and reached a property read immediately after 1.88 million successful iterator steps. Direct dispatch to the property read slowed suite throughput on all three minis. The combined compiler experiment changed the bytecode for all 17 fixtures and increased the median CPU cost of compiling the full corpus by 2.4% over eight paired rounds. [Timings, profiles, source changes and output checks](results-jitless-m6-strings-captures.json)

The macOS arm64 JIT-less interpreter now expands validated groups of four object, cell and small-integer captures together. The 13-app interval for mini D included equal throughput. All three ordinary-release intervals also included equal throughput. On the 450b the Linux interpreter and JIT both produced identical dispatcher inputs before and after the Mac change.

#### Release including the short-record JSON parser

The 450b JSON parser change landed during the capture trial. We built the combined revision (`3156ce02`) and the JSON-only revision (`097012bb`) and compared them with the previously timed capture release and original interpreter. All 3,744 launches passed. Ratios cover the same 13 applications with 24 paired rounds per mini.

| Combined release relative to | Mini D | Mini E | Mini F |
| --- | ---: | ---: | ---: |
| Original interpreter | 1.439× (1.431–1.445) | 1.446× (1.443–1.448) | 1.444× (1.442–1.446) |
| JSON parser alone | 1.002× (0.999–1.005) | 1.003× (1.000–1.005) | 1.006× (1.003–1.009) |
| Vector captures alone | 1.003× (0.998–1.007) | 1.006× (1.003–1.008) | 1.006× (1.002–1.010) |

The combined binary passed 83 conformance cases in both ordinary and GC-stress modes, 107 active Test262 cases and all five library suites. [Application timings, build hashes and checks](results-jitless-m6-strings-captures.json)

### Plain JSON serialization and fresh Rust profiles

We rebuilt the interpreter at `90696803` with the plain JSON graph serializer, keeping the previous Clang profile. The canonical Rust training ran 26 workloads. Four separate runs exercised Marked, Mustache, js-yaml and Pako. All 13 timed applications were held out of training. Each mini ran 24 paired rounds per study. Intervals are paired 95% bootstrap intervals for throughput.

| Comparison on 13 apps | Mini D | Mini E | Mini F |
| --- | ---: | ---: | ---: |
| New serializer / previous release | 1.012× (1.010–1.014) | 1.013× (1.011–1.017) | 1.011× (1.008–1.014) |
| Fresh canonical / previous Rust profile | 1.011× (1.008–1.014) | 1.011× (1.009–1.014) | 1.012× (1.007–1.015) |
| Fresh canonical / original, repeat | 1.481× (1.477–1.485) | 1.478× (1.473–1.483) | 1.477× (1.473–1.480) |
| 1:4 Rust profile / original, repeat | 1.481× (1.477–1.484) | 1.483× (1.477–1.487) | 1.475× (1.468–1.480) |
| 1:4 Rust profile / fresh canonical, repeat | 1.000× (0.997–1.002) | 1.003× (1.001–1.005) | 0.999× (0.996–1.002) |

The serializer alone increased position-feed throughput by 13.4–14.5% across the three minis. Refreshing the canonical Rust profile on that implementation added 7.4–8.8% on position feed.

We selected the 1:4 canonical-to-library profile from the weight trial and repeated it against canonical training and the original `e4126815` interpreter. The repeat interleaved two identical copies of the selected executable. The release uses the canonical Rust profile. The packaged interpreter passed 83 conformance checks in both ordinary and GC-stress modes, all five library suites and 107 active Test262 cases. The release package contains the compiler, interpreter and both build profiles. The Apple Silicon build uses Homebrew Clang 23.1.6, the two dispatcher-only flags and Rust 1.99.1. [Build command and flags](js-engines-linux-450b.md#jit-less-interpreter-dispatch-on-apple-silicon)

In the earlier trials, reordering 544 functions by profile counts, code density or direct call edges gave suite changes below 0.4%. Sharing checks across successive field reads slowed the suite on all three hosts. Initializing closure captures during frame entry also slowed it. The instrumented interpreter counted 49.9 million successful inline field reads, including 4.0 million followed by another read on the same receiver. A short-decimal writer improved position-feed serialization on the preceding runtime. On a separate array test, its two variants sped up four-place decimals by 41–44% and slowed arbitrary binary64 serialization by 3–4%. The release retains the general number formatter.

The studies recorded 35,568 checked application launches. [Timings, source patches, checks, training weights and build hashes](results-jitless-m6-profiles.json)

## Earlier interpreter and AOT measurements

The original interpreter matrix used Ibex b6e30538 and shorter batches. Fourteen workloads passed all seven interpreters. A separate paired run compared current and original Ibex over the 13 project applications. AOT was measured on the three JSON-heavy project applications.

### Original coverage and variants

**Ibex** did not complete marked-readme.

**Chamois** did not complete prettier-format-js, async-sse-pipeline.

**Hermes v0.13.0** did not complete edge-api-hono, graphql-engine, react-dom-ssr, search-etl-minisearch, css-linter-postcss, prettier-format-js, async-sse-pipeline, protocols-msgpack-xml-csv, spatial-delaunay-rbush.

The raw results include the diagnostic for each failed run. With an outer rejection handler added for diagnosis, Chamois reported an unresolved binding in both Prettier (`Ju`) and the async SSE pipeline (`makeSsePayload`). Marked 4.3.0 calls the legacy String.prototype.trimRight method while tokenizing a list. Ibex b6e30538 lacked that alias. Supplying trimEnd under the legacy name in a diagnostic run produced the reference digest.

| Interpreter variant | Passed / 17 | Workloads shared with V8 | Throughput vs V8 on those workloads |
| --- | --- | --- | --- |
| QuickJS-NG | 17 | 17 | 0.41× |
| Hermes v0.13.0 | 8 | 8 | 0.52× |

### Original paired comparisons

Ibex throughput was 1.44× V8 (Node) throughput on their 16 shared workloads (95% interval 1.42×–1.45×).

Ibex throughput was 1.55× JavaScriptCore throughput on their 16 shared workloads (95% interval 1.54×–1.57×).

Ibex throughput was 1.64× Hermes throughput on their 16 shared workloads (95% interval 1.63×–1.66×).

Ibex throughput was 3.47× Chamois throughput on their 14 shared workloads (95% interval 3.45×–3.50×).

Across the 13 project applications, Ibex b6e30538 delivered 1.33× the throughput of original Ibex at e4126815 (95% interval 1.31×–1.35×). These ten paired rounds ran separately on the same machine.

The AOT comparison used the three JSON-heavy applications. Executables were compiled ahead of time. The table gives median milliseconds per iteration. The timed batches used 2,400 shop-page iterations, 1,200 access-log iterations and 600 position-feed iterations to resolve small differences with the 1 ms clock.

| Workload | Ibex | Ibex AOT | Chamois | Chamois AOT |
| --- | --- | --- | --- | --- |
| exact3-shop-page | 0.163 | 0.138 | 0.954 | 0.940 |
| server-access-log | 0.351 | 0.360 | 0.867 | 0.836 |
| server-position-feed | 0.931 | 0.889 | 1.147 | 1.032 |

## Packed JSON fields on the M6

The packed JSON field reader at `8c7c7ccd` ran with a fresh canonical Rust profile and the previous Clang profile. The original interpreter at `e4126815` used bytecode from its own compiler. Each mini ran 24 paired rounds with all 13 timed applications excluded from training. Each cell shows the equal-weight geometric mean throughput ratio and its 95% paired interval.

| Comparison | Mini D | Mini E | Mini F |
| --- | ---: | ---: | ---: |
| Packed JSON fields (`8c7c7ccd`) / original | 1.480× (1.477–1.484) | 1.482× (1.479–1.485) | 1.480× (1.477–1.483) |
| Packed JSON fields / previous release | 1.000× (0.997–1.002) | 1.004× (1.001–1.007) | 1.000× (0.999–1.002) |
| Shared property lookup / packed JSON release | 1.005× (1.003–1.007) | 1.004× (1.002–1.006) | 1.005× (1.003–1.007) |
| Short byte comparisons / packed JSON release | 1.002× (1.000–1.004) | 1.004× (1.002–1.007) | 1.003× (1.001–1.005) |
| Short byte and collection key comparisons / packed JSON release | 1.001× (0.999–1.003) | 1.004× (1.001–1.006) | 1.003× (1.000–1.006) |
| Property helper register convention / packed JSON release | 0.997× (0.995–1.000) | 0.997× (0.993–1.000) | 0.995× (0.991–0.998) |
| String and collection helper convention / packed JSON release | 0.998× (0.996–1.001) | 0.997× (0.993–1.000) | 0.997× (0.995–0.999) |
| Combined helper convention / packed JSON release | 0.991× (0.987–0.994) | 0.993× (0.990–0.995) | 0.991× (0.988–0.994) |
| Additional Clang training / packed JSON release | 1.005× (1.002–1.008) | 1.006× (1.003–1.010) | 1.003× (1.000–1.005) |
| Additional Rust training / packed JSON release | 1.001× (1.000–1.003) | 1.003× (1.002–1.005) | 1.001× (0.999–1.004) |
| Additional Clang and Rust training / packed JSON release | 1.005× (1.003–1.007) | 1.006× (1.003–1.008) | 1.005× (1.002–1.008) |
| Additional Clang and Rust training / original in repeat | 1.485× (1.481–1.488) | 1.489× (1.486–1.493) | 1.486× (1.484–1.489) |
| Additional Clang and Rust training / packed release in repeat | 1.004× (1.001–1.007) | 1.005× (1.003–1.007) | 1.003× (1.000–1.005) |
| Fresh canonical C training / packed release | 1.000× (0.996–1.005) | 1.000× (0.999–1.002) | 1.000× (0.998–1.002) |
| Shared property lookup / ordinary release | 1.000× (0.999–1.002) | 1.002× (1.000–1.003) | 0.998× (0.995–1.001) |
| Shared property lookup / matched fresh C training | 1.004× (1.003–1.006) | 1.006× (1.003–1.009) | 1.004× (1.001–1.006) |
| Released shared lookup (`60dbafd7`) / original | 1.490× (1.487–1.493) | 1.488× (1.480–1.494) | 1.486× (1.481–1.489) |
| Shared lookup with additional training / original | 1.491× (1.486–1.495) | 1.488× (1.479–1.495) | 1.491× (1.486–1.495) |
| Shared lookup with additional training / current lookup with additional training | 1.001× (0.998–1.003) | 1.002× (0.998–1.005) | 1.004× (1.001–1.006) |

The packed JSON release and the final shared-lookup release each passed 83 conformance cases under both ordinary and stress collection, five library suites and all 107 active Test262 cases. The string and shared lookup trials trained a fresh Clang profile for each full Cargo build. A separate study used the Darwin arm64 preserve_most calling convention for selected C helpers. Additional profile inputs exercised fflate, big.js, jsdiff and Day.js, with all four outputs checked against Node.

On the previous runtime, predicting frequent instruction pairs reduced throughput by 0.2–1.9% across the three machines. Changing LLVM block placement, memoizing formatted JSON numbers, and sharing closure-entry initialization also failed to improve the aggregate. Routing short property reads through the shared lookup gained 0.2–0.4% and prompted the new-runtime repeat above.

The `60dbafd7` release uses the shared four-way property lookup and canonical profiles. A rebuild from the landed source matched the timed executable byte for byte. Training Clang and Rust on the four additional libraries increased the interpreter from 3,417,792 to 3,995,840 bytes. In the direct comparison between the two shared-lookup builds, additional training gave +0.08% on D, −0.02% on E and +0.35% on F. Only F’s interval excluded equal performance. The final 24 rounds per host included the original interpreter and its own bytecode.

The GC trials varied the default 4 MiB nursery. With the default 64 MiB heap cap, the 8 and 16 MiB requests both use an 8 MiB nursery. Across the 13 applications on an M1 Max, an 8 MiB nursery saved a median of nine minor collections per process and raised peak resident memory by 3.1 MiB.

All 47,736 timed processes passed their checksum, iteration-count and output-sequence checks. [Measurements, source changes, counters and build identities](results-jitless-m6-packed-fields.json)

## Allocator, JSON and interpreter measurements

Each mini ran 24 paired rounds on the same 13 applications, with 48 rounds in the independent repeat. Each application used every launch order equally often. The original interpreter at `e4126815` ran bytecode from its own compiler. Throughput ratios give each application equal weight. Parentheses show 95% bootstrap intervals over complete rounds.

| Comparison | Mini D | Mini E | Mini F |
| --- | ---: | ---: | ---: |
| mimalloc v2 / system allocator | 1.004× (1.002–1.007) | 1.004× (1.002–1.006) | 1.002× (1.001–1.004) |
| mimalloc v3 / system allocator | 1.003× (1.000–1.005) | 1.000× (0.998–1.002) | 0.999× (0.997–1.001) |
| jemalloc / system allocator | 1.001× (0.998–1.004) | 1.001× (0.999–1.003) | 1.000× (0.998–1.002) |
| Parse a short JSON record in one allocation | 1.000× (0.998–1.003) | 0.998× (0.996–1.000) | 0.999× (0.995–1.001) |
| Write the JSON field name and short text together | 1.001× (0.999–1.004) | 1.001× (0.998–1.003) | 1.003× (1.000–1.006) |
| Current release / original interpreter | 1.484× (1.476–1.491) | 1.485× (1.478–1.489) | 1.486× (1.482–1.491) |
| Combined JSON changes / original interpreter | 1.495× (1.489–1.499) | 1.490× (1.482–1.496) | 1.494× (1.492–1.497) |
| Combined JSON changes and allocator / original interpreter | 1.496× (1.489–1.500) | 1.498× (1.489–1.504) | 1.500× (1.497–1.504) |
| Compare short strings by machine words | 1.001× (0.998–1.004) | 1.002× (0.999–1.005) | 1.002× (0.998–1.005) |
| Short string comparison and allocator / release | 1.005× (1.003–1.006) | 1.005× (1.003–1.007) | 1.004× (1.001–1.007) |
| Short decimal parsing and paired digit formatting | 0.999× (0.997–1.001) | 1.004× (1.001–1.007) | 1.002× (0.999–1.004) |
| Integer NaN check and early object-tag test | 1.006× (1.004–1.008) | 1.004× (1.002–1.006) | 1.005× (1.001–1.009) |
| Direct return from numeric property comparisons | 0.989× (0.986–0.991) | 0.992× (0.989–0.995) | 0.993× (0.991–0.995) |
| JSON and short-string changes / original interpreter | 1.497× (1.493–1.501) | 1.500× (1.495–1.504) | 1.493× (1.484–1.500) |
| JSON, short-string and allocator changes / original interpreter | 1.503× (1.500–1.507) | 1.505× (1.502–1.507) | 1.499× (1.491–1.505) |
| JSON, numeric and object-tag changes / original interpreter | 1.505× (1.503–1.508) | 1.507× (1.504–1.510) | 1.506× (1.503–1.509) |
| JSON, numeric and object-tag changes with mimalloc v2 / original interpreter | 1.511× (1.508–1.514) | 1.513× (1.510–1.516) | 1.508× (1.501–1.513) |
| Prior release / original interpreter, 48-round repeat | 1.490× (1.488–1.491) | 1.489× (1.485–1.491) | 1.488× (1.485–1.490) |
| JSON, numeric and object-tag changes / original, 48-round repeat | 1.506× (1.503–1.509) | 1.505× (1.502–1.508) | 1.505× (1.503–1.506) |
| JSON, numeric and object-tag changes with mimalloc v2 / original, 48-round repeat | 1.511× (1.509–1.514) | 1.510× (1.507–1.513) | 1.511× (1.509–1.513) |
| Shipped executable / original interpreter, 24 fresh rounds | 1.504× (1.499–1.508) | 1.507× (1.504–1.511) | 1.504× (1.502–1.507) |
| Shipped executable / prior release, same rounds | 1.011× (1.009–1.014) | 1.012× (1.010–1.014) | 1.011× (1.008–1.014) |

The shipped executable uses the system allocator, the short JSON parser and writer, and two arm64 interpreter changes for NaN canonicalization and object-tag tests. Mini D’s paired 95% interval includes 1.50×. The 48-round repeat used a build with identical Mach-O section contents. The final 24 rounds directly measured the packaged executable. [Runtime change](https://github.com/expo/ibex/commit/0f955a59fd0865bdd3709f6649784428bd608688)

The single-allocation parser improved access-log throughput by 4.1–5.4% across the three machines in the initial trial. Writing a short string and its field name together improved position-feed throughput by 2.7–3.3%. The combined JSON trials trained a fresh Rust profile. The short-string trials trained a fresh Clang profile. All 13 applications were held out of training.

On an M1 Max, mimalloc v2 reduced median peak resident memory by about 0.8 MiB across the 13 applications and added 118,016 bytes to the macOS CLI. Each application ran four times per allocator. In 120 additional paired launches per M6 mini, the allocator added 0.07–0.10 ms to the median elapsed time of a fresh CLI process running a precompiled one-line program.

Relative dispatch tables, preloading the next opcode, reserving registers for VM state, batched GC root visits, and bulk string splitting each failed to improve throughput across the three minis. Two LLVM register-allocation settings generated the same machine-code section as the control. Optimizing spill placement for size reduced throughput by about 10%.

All 71,136 timed application processes passed their result-sequence, checksum and iteration-count checks. [Paired measurements, executable identities and source changes](results-jitless-m6-allocator.json)

## ARM64 JIT dispatch on three M6 minis

December 17, 2026. We compared the JIT release at [3331be8b](https://github.com/expo/ibex/commit/3331be8b135e7f972314280726ade08140851100) with six variants. The selected build gives more bytecode handlers separate indirect jumps and sends narrow property reads straight to the existing four-way cache. Both changes were already in the macOS arm64 interpreter-only build. They affect bytecode that still runs in the interpreter during a JIT session.

### V8-v7 scores

Higher is faster. Each engine ran the suite nine times. The table gives median scores for the selected build, [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) with V8 14.6.202.34-node.58. The last row uses the suite’s own score from each run.

In the earlier baseline block, Ibex scored 17,092, Bun 121,923 and Node 107,763. All three medians fell in the later block. The paired CPU comparison below controls for run order within each workload. It gives no clear aggregate V8-v7 gain.

In both tables, the last column compares the selected Ibex build with the original Ibex JIT on the same host. It gives the median percentage change in whole-process CPU time across the paired rounds from all three minis. Negative values mean less CPU time. The V8-v7 CPU comparison uses separate fixed-work runs.

| V8-v7 | Ibex JIT | Bun | Node | Paired CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,094 | 103,724 | 89,805 | +1.15% |
| DeltaBlue | 5,812 | 156,310 | 230,038 | −0.23% |
| Crypto | 10,465 | 169,100 | 121,433 | +0.10% |
| RayTrace | 28,342 | 352,975 | 246,046 | −0.07% |
| EarleyBoyer | 22,402 | 178,339 | 206,723 | −1.50% |
| RegExp | 37,806 | 46,005 | 29,002 | −1.34% |
| Splay | 25,963 | 73,081 | 48,666 | +0.32% |
| NavierStokes | 31,016 | 76,350 | 89,396 | +0.59% |
| Score | 16,627 | 119,855 | 106,650 | — |

### Application timings

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Paired CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 5 | 9 | **8.239** | 9.526 | 27.77 | −0.79% |
| react-dom-ssr | 17 | 9 | 12 | 20.559 | 17.668 | 34.919 | +0.94% |
| edge-api-hono | **2** | 3 | 3 | **4.152** | 7.983 | 21.587 | −0.46% |
| graphql-engine | 21 | 14 | 14 | 25.838 | 24.504 | 38.555 | −2.19% |
| search-etl-minisearch | 37 | 15 | 19 | 39.466 | 20.184 | 39.13 | −3.77% |
| css-linter-postcss | 15 | 7 | 7 | 17.47 | 12.896 | 27.288 | −1.61% |
| prettier-format-js | 52 | 30 | 28 | 58.618 | 41.686 | 54.539 | −2.25% |
| async-sse-pipeline | 3 | 2 | 3 | **4.577** | 6.868 | 21.401 | −0.47% |
| protocols-msgpack-xml-csv | 30.5 | 13 | 15 | 33.551 | 19.511 | 35.885 | −2.79% |
| spatial-delaunay-rbush | 25 | 9 | 10 | 26.6 | 14.386 | 29.784 | −0.96% |
| exact3-shop-page | 0.179 | 0.158 | 0.231 | **4.383** | 7.625 | 21.958 | +0.53% |
| server-access-log | **0.318** | 0.336 | 0.538 | **6.203** | 9.736 | 26.03 | −0.05% |
| server-position-feed | 0.684 | 0.535 | 0.609 | **9.572** | 11.513 | 26.35 | +0.12% |

The first ten apps use an integer millisecond clock, which limits precision on shorter workloads. Ibex runs precompiled bytecode. Bun and Node run the matching JavaScript. Wall time includes process startup and loading, and excludes bundling and offline compilation.

### Choosing the dispatcher changes

In the tables below, each percentage is the median paired change in the sum of whole-process CPU times against the original JIT build. Negative values mean less CPU time. In the first trial, each mini ran 24 application pairs and four fixed-work V8-v7 pairs. In the second, each mini ran 36 application rounds with the original build, the two changes together and one more change. Workload order was shuffled and build order balanced within each workload.

| Trial | Mini | Apps | Fixed V8-v7 |
| --- | --- | ---: | ---: |
| Separate dispatch tails | D | −1.51% | −0.20% |
| Shared property read | E | −0.60% | +0.76% |
| Both changes | F | −1.73% | −0.36% |
| Both with grouped moves | D | −2.56% | — |
| Both with direct object tag checks and integer NaN checks | E | −2.20% | — |
| Both with compiled calls outside packed loops | F | −1.58% | — |

We repeated the two changes together on D, E and F. The three minis used matching copies of each executable. We calculated the 95% intervals by resampling the 48 paired application rounds 4,000 times. Four paired rounds per machine give a less precise check on the eight fixed V8-v7 workloads.

| Mini | All 13 apps, median and 95% interval | MiniSearch | React DOM | Fixed V8-v7 |
| --- | ---: | ---: | ---: | ---: |
| D | −1.85% (−1.98% to −1.77%) | −3.78% | +0.89% | −0.41% |
| E | −1.88% (−1.92% to −1.81%) | −3.71% | +0.98% | −0.10% |
| F | −1.88% (−1.96% to −1.73%) | −3.71% | +0.91% | −0.07% |

Grouping moves saved more application CPU time but increased fixed-work DeltaBlue CPU time by 4.0–5.3% on all three minis in a separate repeat. The selected build keeps individual moves. We tested the value decoding change on fixed V8-v7 work in the follow-up below. The wider range of compiled calls reduced the application gain on F. Across the 12 fixed-work pairs, the median reduction in summed CPU time was 0.21%. All three host intervals included zero. EarleyBoyer and RegExp used less CPU on every host and Richards used more.

### Reproducing the comparison

All three hosts were Mac18,5 with 32 GiB of RAM, 12 cores and macOS 27.3. We used Rust 1.99.1 and Apple Clang 21.0.0 for ordinary release builds with the `jit` feature. We verified the native arm64 Bun and Node archives against the publishers’ SHA-256 digests. The release executable grew from 3,964,704 to 4,047,328 bytes. The Ibex control, selected executable, bytecode and JavaScript files each had matching hashes across the three hosts. A rebuild on E reproduced the selected runtime byte for byte. The timed runs used the original compiler. The rebuilt compiler produced identical bytecode for V8-v7 and all 13 apps. Each mini ran one timed process at a time.

- For V8-v7 we used the classic script assembled by [v8-v7.mjs](v8-v7.mjs) at V8 revision `cd697a03`. Ibex used `--jit --no-lockdown --max-heap-mb 512`. Both peers used `node:vm` with the same script and print binding. We rotated the three engines through each position once per mini for each build.
- [real-apps.mjs](real-apps.mjs) ran 48 fresh processes per engine per app per mini. [run.mjs](run.mjs) ran 36 for the final three apps, each with two warmups and eight timed iterations. Both runners rotated four modes, including the same JIT-capable Ibex binary with the JIT disabled. Results above give the median of the three local medians. Every application answer matched the reference.
- The control reported native compilations in six of 13 apps and all eight fixed V8-v7 workloads during an untimed check. It compiled no functions for either React app, Hono, async SSE or the three smaller apps. The fixed V8-v7 inputs match the [450b bytecode hashes](results-js-engines-linux-450b-jit.json). Every paired run checked the fuel total against the control. All 14,148 measured Ibex launches in the four paired experiments passed their checks. The selected executable passed 83 conformance tests, five library suites and 107 active Test262-core cases in both modes. We repeated conformance and library tests under GC stress. A separate mixed-read test compared getter counts, prototype and proxy reads, missing fields and fuel exhaustion.

[Scores, local medians, hashes, compiler diagnostics and paired process samples](results-js-engines-m6-jit.json) · [Linux x86-64 results on the 450b](js-engines-linux-450b.md)

### Follow-up on compilation thresholds and value decoding

This time the control was the [selected release](https://github.com/expo/ibex/commit/f802e24c5933cc7e79bfafe45d23a514e65eb771) with adaptive compilation. Figures show the median change in summed process CPU time across the 13 apps and the eight fixed V8-v7 workloads. Each cell names its mini. A dash means we only tested applications.

| Change from the selected build | Apps | Fixed V8-v7 |
| --- | ---: | ---: |
| Fixed threshold of 8 calls | D +1.14% | — |
| Fixed threshold of 32 calls | D +0.69% | — |
| Fixed threshold of 128 calls | D +0.66% | — |
| Fixed threshold of 512 calls | D −0.16% | F +2.00% |
| Disable startup backoff | F +0.72% | — |
| Disable broad backoff | F +0.20% | — |
| Disable reset on loop entry | F −0.13% | — |
| Run with JIT disabled | F −0.07% | D +63.80% |
| Add direct object tag and integer NaN checks | E −0.18% | E −0.47% |

The adaptive policy starts at 32 calls. A fixed threshold of 32 also disables adaptive scheduling. Waiting 512 calls gave a small overall application gain, but Hono used 3.05% more CPU time and NavierStokes used 59.83% more. The release keeps adaptive scheduling.

On E, the extra value decoding changes saved less than 0.2% on applications. Crypto and RegExp took 0.47% and 0.60% more CPU time respectively. We left this variant out of the release.

D and F each ran 25 application rounds and two fixed-work rounds. E ran 36 application rounds and four fixed-work rounds. All 4,314 process results matched the control’s fuel totals and expected outputs. The fixed-work checks had too few rounds to distinguish small effects. [Process CPU samples and configuration flags](results-js-engines-m6-jit.json) are under `thresholdFollowup`.

## Typed arrays and guarded writes on three M6 minis

December 17, 2026. We compared [the updated arm64 JIT](https://github.com/expo/ibex/commit/8e89871881281c1b7ea15dc0c79f5dbcc6d7a647) with [698850a9](https://github.com/expo/ibex/commit/698850a9ad11a525afb3af3ec355d13aceaadefd). The largest gains came from resolving and checking a typed array view directly at an access. In a separate trace on E, exits to the interpreter fell from 188 to 148 on the spatial app and from 48 to 30 on the protocol parser. An additional change uses a guarded write for object fields and captured variables.

### V8-v7 results after the ARM changes

Higher scores are faster. Each engine ran nine times across the three hosts. The table gives median scores for Ibex, [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/). The last column in both tables gives the median percentage change in Ibex process CPU time from a separate fixed-work comparison. Negative values mean less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,189 | 102,856 | 88,407 | −1.33% |
| DeltaBlue | 5,924 | 152,997 | 235,975 | −1.23% |
| Crypto | 10,452 | 166,060 | 119,379 | −1.16% |
| RayTrace | 28,165 | 340,025 | 244,640 | +0.85% |
| EarleyBoyer | 22,354 | 172,512 | 207,959 | −0.40% |
| RegExp | 37,715 | 43,138 | 28,514 | −1.61% |
| Splay | 26,102 | 69,044 | 47,289 | −1.07% |
| NavierStokes | 30,806 | 72,419 | 84,736 | −0.05% |
| Score | 16,705 | 115,865 | 105,348 | — |

### Application timings after the ARM changes

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 7 | 5 | 9 | **8.328** | 9.753 | 28.328 | +0.10% |
| react-dom-ssr | 17 | 9 | 12 | 20.94 | 18.171 | 35.108 | +0.05% |
| edge-api-hono | **2** | 3 | 3 | **4.255** | 8.636 | 22.605 | −0.14% |
| graphql-engine | 22 | 14.5 | 14 | 26.398 | 25.229 | 39.382 | −0.04% |
| search-etl-minisearch | 39 | 15 | 20 | 40.845 | 20.909 | 40.878 | +0.21% |
| css-linter-postcss | 16 | 7 | 8 | 17.973 | 13.458 | 28.723 | +0.10% |
| prettier-format-js | 53 | 31 | 28 | 59.711 | 43.375 | 55.441 | −0.12% |
| async-sse-pipeline | 3 | 2 | 3 | **4.688** | 7.096 | 21.867 | +0.06% |
| protocols-msgpack-xml-csv | 29 | 13 | 15 | 32.441 | 20.254 | 36.938 | −6.33% |
| spatial-delaunay-rbush | 22 | 9 | 11 | 24.185 | 14.79 | 30.944 | −11.65% |
| exact3-shop-page | 0.184 | 0.161 | 0.233 | **4.263** | 7.669 | 22.665 | −0.07% |
| server-access-log | **0.323** | 0.338 | 0.527 | **6.156** | 9.73 | 26.394 | +0.14% |
| server-position-feed | 0.693 | 0.545 | 0.623 | **9.556** | 11.688 | 27.289 | −0.31% |

### Effect of the changes on Ibex

We ran three initial experiments concurrently. D tried writing small integers into object fields. E added checked typed array accesses. F tried the VM helper for writes to captured variables. A second round used the existing non-collecting slot helper for both kinds of writes. A separate string-literal experiment on E charged 780 extra fuel units on the CSS workload and was excluded.

We discarded an intermediate comparison that used mismatched executables. After rebuilding the changed dependencies, we verified matching hashes on all three minis. We compared the control and the combined build with a third configuration that switched off both new writes. With writes off, CPU time across the 13 apps still fell by 2.25–2.39% over 36 rounds per mini. Enabling writes helped Richards, RegExp and Splay in the smaller fixed-work comparisons. On E the combined build cut exits from 110 to 19 on Richards, 18 to zero on RegExp and 19 to four on Splay. The table below uses a fresh two-build comparison.

| Mini | All 13 apps, median and 95% interval | Spatial | Protocols | Fixed V8-v7, median and 95% interval |
| --- | ---: | ---: | ---: | ---: |
| D | −2.07% (−2.14% to −1.97%) | −11.57% | −6.38% | −0.60% (−1.09% to +0.25%) |
| E | −2.03% (−2.14% to −1.94%) | −11.64% | −6.29% | −1.02% (−2.91% to −0.44%) |
| F | −2.00% (−2.06% to −1.91%) | −11.84% | −6.24% | −0.46% (−3.38% to +1.04%) |

The final comparison used 48 paired rounds per host for applications and four for V8-v7. For each round we summed user and system CPU time across fresh processes and compared the two totals. Intervals use 4,000 bootstrap resamples of complete rounds. With only four rounds per host, the fixed V8 results are less precise. Pooled median CPU time fell by 2.03% on apps and 0.63% on fixed V8-v7.

Two small increases prompted separate repeats. RayTrace changed by +0.09% (−0.14% to +0.37%) over 16 more paired runs per host. MiniSearch changed by +0.16% (+0.05% to +0.31%) over 96 more per host. On D and E the RayTrace estimates were close to zero. On F its median CPU time rose by 0.59%. MiniSearch showed a small pooled increase. The main tables retain the original estimates.

The release passed ten native ARM tests, including stepped execution and GC stress. Separate checks passed 83 conformance tests, five library suites and 107 active Test262-core cases with the JIT enabled and disabled. On Linux x86-64, Clippy and all 867 SSA library tests passed.

We used the [same runners and host configuration](#arm64-jit-dispatch-on-three-m6-minis) as the previous M6 comparison. Each mini timed one process at a time. Engine order rotated across runs. We verified Bun and Node against the publishers’ hashes and used the same V8-v7 script in all engines. The app figures use the median of three local medians from 48 samples per host on the first ten apps and 36 on the last three. All 8,892 timed Ibex launches in the combined-build experiments and repeats matched reference results and fuel totals.

[Samples and hashes in arm64Accesses](results-js-engines-m6-jit.json) · [Earlier dispatch results](#arm64-jit-dispatch-on-three-m6-minis)

## Direct comparisons and constant loads on three M6 minis

December 17, 2026. We compared [the updated ARM64 build](https://github.com/expo/ibex/commit/86e12492c136baefc3a6b769d4c8179d93072203) with [3ce28ded](https://github.com/expo/ibex/commit/3ce28ded3c35350308f39f6d2dcff9424221b1a2). The JIT can compare a known boolean or sentinel directly and use floating-point comparison when either operand is known to be a number. The ARM64 encoder also skips zero chunks when loading constants. Common type tags now need one instruction. The macOS executable shrank from 4,063,888 to 4,047,376 bytes.

### Scores and application times

Each V8-v7 score is the median of nine runs per engine, with engine order rotated across the three hosts. Higher scores are faster. We used [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/). The last column in both tables shows the change in Ibex process CPU time from a separate paired comparison against the control. Negative values mean less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,189 | 103,170 | 86,490 | −0.89% |
| DeltaBlue | 5,832 | 153,506 | 231,254 | +0.33% |
| Crypto | 10,492 | 165,739 | 114,943 | +0.00% |
| RayTrace | 28,239 | 343,281 | 241,680 | +0.02% |
| EarleyBoyer | 22,688 | 172,390 | 201,289 | −1.69% |
| RegExp | 37,222 | 43,185 | 28,394 | +0.03% |
| Splay | 26,379 | 69,275 | 47,363 | +0.06% |
| NavierStokes | 33,027 | 72,347 | 84,440 | −6.56% |
| Score | 16,850 | 116,123 | 104,494 | — |

### Application timings with direct comparisons

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 5 | 9 | **8.344** | 9.993 | 28.244 | −0.28% |
| react-dom-ssr | 17 | 10 | 12 | 21.081 | 18.572 | 35.816 | −0.28% |
| edge-api-hono | **2** | 3 | 3 | **4.284** | 8.677 | 22.209 | +0.05% |
| graphql-engine | 22 | 15 | 14 | 26.762 | 25.59 | 39.661 | +0.05% |
| search-etl-minisearch | 39 | 15 | 20 | 40.712 | 21.045 | 40.984 | −0.99% |
| css-linter-postcss | 15 | 7 | 7 | 17.787 | 13.433 | 28.282 | −0.23% |
| prettier-format-js | 53 | 29 | 28 | 59.01 | 41.885 | 54.932 | −0.11% |
| async-sse-pipeline | 3 | 2 | 2.5 | **4.602** | 6.958 | 21.63 | −0.04% |
| protocols-msgpack-xml-csv | 29 | 13 | 15 | 31.638 | 19.612 | 35.946 | −0.15% |
| spatial-delaunay-rbush | 22 | 9 | 11 | 23.492 | 14.55 | 30.062 | −0.63% |
| exact3-shop-page | 0.18 | 0.157 | 0.233 | **4.455** | 7.746 | 22.336 | −0.44% |
| server-access-log | **0.32** | 0.338 | 0.542 | **6.365** | 9.892 | 26.357 | +0.07% |
| server-position-feed | 0.684 | 0.536 | 0.603 | **9.596** | 11.704 | 26.914 | +0.35% |

### Paired runs and follow-up checks

Each mini timed one fresh process at a time. We rotated the two executables at each workload and randomized workload order. Each round compared summed user and system CPU time for the same work. We took the median of 48 paired application rounds and six fixed V8 rounds per host. The intervals below come from 4,000 bootstrap resamples of complete rounds. The tables above pool all hosts. These are measurements of the whole build. Changes in code placement can also affect workloads that never use the new comparisons.

| Mini | 13 apps, median and 95% interval | Fixed V8-v7, median and 95% interval | EarleyBoyer | NavierStokes |
| --- | ---: | ---: | ---: | ---: |
| D | −0.33% (−0.41% to −0.26%) | −0.13% (−0.82% to +0.23%) | −1.53% | −6.49% |
| E | −0.31% (−0.34% to −0.24%) | −0.29% (−1.21% to +0.13%) | −1.74% | −6.81% |
| F | −0.30% (−0.33% to −0.18%) | −0.76% (−1.12% to −0.50%) | −1.68% | −6.93% |

The first build with direct comparisons alone reduced CPU time on EarleyBoyer and NavierStokes. DeltaBlue slowed by 2.60% and fixed V8 CPU time rose by 0.45%. Changing interpreter alignment or Clang branch settings did not consistently recover that cost. We tested the shorter loads on D, comparisons of unknown types on E, and both on F. D had the best application result of the three. We rebuilt its version on every host and verified identical hashes.

The pooled CPU changes were −0.31% (−0.33% to −0.28%) for applications and −0.50% (−0.84% to −0.21%) for fixed V8-v7. We repeated DeltaBlue and the position feed separately. Across 12 more paired rounds per host DeltaBlue changed by +0.80% (+0.37% to +0.95%). Across 108 more rounds per host server-position-feed changed by +0.21% (+0.14% to +0.29%).

An untimed check counted 9,372,111 strict equality helper calls on NavierStokes before the change and zero afterward. EarleyBoyer went from 15,009,006 to 256,384. All 4,752 timed processes in the final paired runs and repeats matched the control's output and fuel. All 1,089 value pairs matched both peers. Running the interpreter and two JIT thresholds with and without GC stress gave identical output and fuel.

The release passed 12 native ARM tests with and without GC stress. With the JIT enabled and disabled, 83 conformance tests, five library suites and 107 active Test262-core tests passed. The conformance and library tests also passed under GC stress. Linux x86-64 passed Clippy, 868 SSA unit tests and 11 end-to-end tests, including ARM64 object generation.

The peer runs used the [same setup](#arm64-jit-dispatch-on-three-m6-minis) with 48 samples per standalone application and 36 for each of the three additional applications on each host. We report the median across hosts of each harness result.

[Samples and hashes in arm64Comparisons](results-js-engines-m6-jit.json) · [Earlier typed array and slot results](#typed-arrays-and-guarded-writes-on-three-m6-minis)

## ARM64 registers on M6 and Pixel

Ibex’s ARM64 JIT now emits binary floating-point arithmetic using the registers chosen by its allocator. Previously it moved operands into d0 and d1 and copied the result back. A spilled operand still needs a load. The remainder helper uses the existing calling convention. On the mixed-arithmetic regression case, the hot code for the same function shrank from 784 to 672 bytes. [Implementation](https://github.com/expo/ibex/commit/84d819a68b42a808dcffda6ca4370035112bbb03)

| Device | Paired rounds, apps / fixed | 13 applications | 8 V8-v7 workloads | Navier–Stokes |
| --- | ---: | ---: | ---: | ---: |
| M6 mini D | 12 / 6 | +0.3% (−0.1% to +0.6%) | +3.8% (+2.7% to +5.2%) | +27.0% |
| M6 mini F | 12 / 6 | +0.1% (−0.2% to +0.3%) | +3.3% (+1.9% to +4.3%) | +27.4% |
| Pixel 5 | 6 / 6 | +0.2% (−5.1% to +6.4%) | +9.8% (+5.2% to +13.8%) | +47.7% |
| Pixel 10a | 6 / 6 | +2.0% (−0.6% to +4.5%) | +11.6% (+8.9% to +13.6%) | +76.1% |

Each column gives the throughput change against the same revision with the previous ARM64 emitter. The two suite columns show equal-weight geometric means and 95% paired bootstrap intervals. The application score uses time per iteration inside the VM. The fixed-work score uses process CPU time. Each round shuffled workload and build order. The four additional library workloads, individual timings, hashes and thermal observations are in the [raw measurements](results-arm64-jit-registers.json).

The control was `8e898718`, including the typed array and guarded slot improvements. All 17 application and library outputs, iteration counts and fuel totals matched. All eight fixed-work cases matched their reference fuel. The JIT compiled at least one function in eight of the 17 application and library workloads. On each phone, the control compiled 11 functions on the ray-tracing smoke test before timing began.

The Android builds used NDK r29 and the same experimental host changes for all variants. The private CLI enabled AArch64 JIT installation on Android, mapped code pages writable before making them executable, and flushed the instruction cache when publishing machine code. The release JIT supports Linux and macOS hosts. Both phones reported thermal status 0 at every block boundary. The main table uses Android’s default scheduler and frequency policy. A second run pinned both builds to the CPU with the highest advertised maximum frequency. Each workload ran six more balanced pairs, with the same output and fuel checks. Android continued to govern frequency.

| Device | CPU | Navier–Stokes | Ray tracing | Spatial index / triangulation |
| --- | ---: | ---: | ---: | ---: |
| Pixel 5 | 7 | +49.1% (+48.5% to +50.0%) | +3.8% (+3.4% to +4.2%) | +4.9% (+4.7% to +5.0%) |
| Pixel 10a | 7 | +80.5% (+79.4% to +81.7%) | +2.1% (+1.0% to +3.3%) | +3.5% (+2.8% to +4.1%) |

The floating-point change passed all 111 SSA unit tests on Apple Silicon, 83 conformance cases and five real-library cases with and without GC stress, and 107 Test262 core cases. The SSA integration suite passed 8 of 10 tests on both the control and the optimized build. Both failures were pre-existing ARM64 coverage gaps in the exception and object-lowering probes. The broader floating-point and integer variants and compiler experiments are recorded alongside the paired measurements. The string-literal trial changed PostCSS fuel by 780 ticks and was excluded.

A separate M6 D build compiled the C runtime with Homebrew LLVM Clang 23. With the register change already enabled, this changed 13-app throughput by +1.4% (+1.1% to +1.7%) against Apple Clang 21. The combined change measured +1.7% (+1.2% to +2.1%) against the Apple Clang control. This is a build-time option. The table above uses the same compiler for both builds on each device.

```sh
CC="$(brew --prefix llvm@23)/bin/clang" cargo build --locked --release -p ibex-cli --bin ibex3 --features jit
```

### Confirmation on the merged release

The release also includes the direct tagged-value comparisons and shorter constant loads from `86e12492`. Against that updated control at `e374a28b`, the register change measured +0.4% (−0.1% to +0.9%) on the 13 applications on M6 D (12 rounds) and +3.5% (+2.0% to +4.9%) on the eight fixed workloads on M6 F (6 rounds). Navier–Stokes gained 25.1% on M6 F. All 17 application and library cases matched the updated control’s output and fuel. All 113 SSA unit tests passed on the merged source. The two integration-test failures also reproduced on the updated control.

Each phone ran four additional pairs using the merged source and its matched control on the same core. Both builds compiled the numerical probe and returned its reference output and fuel.

| Device | Navier–Stokes | Ray tracing | Spatial index / triangulation |
| --- | ---: | ---: | ---: |
| Pixel 5 | +50.7% (+50.3% to +51.0%) | +0.9% (+0.4% to +1.4%) | +2.8% (+2.6% to +2.9%) |
| Pixel 10a | +81.2% (+80.4% to +82.0%) | +1.7% (+1.0% to +2.3%) | +3.7% (+2.6% to +5.2%) |

## RegExp scans on three M6 minis

December 17, 2026. [The ARM64 JIT](https://github.com/expo/ibex/commit/b57da40a3e0396c49ccafc130562492b869d7c2a) now shares the x86-64 checks for counted loops that discard the result of a RegExp match or replacement. The VM processes consecutive eligible strings in one call. If a getter, method change or other observable operation intervenes, the interpreter resumes at the first unprocessed iteration. The control and the updated build both include the [floating-point register change](https://github.com/expo/ibex/commit/84d819a68b42a808dcffda6ca4370035112bbb03).

Ibex beat both peers on RegExp in all nine rounds. Across all fixed V8-v7 workloads, the median change in summed CPU time was −0.43% (−0.68% to −0.32%). The corresponding change across the 13 applications was +0.12% (+0.07% to +0.16%). The fixed-work Richards result was +0.55% (+0.30% to +0.94%).

### V8-v7 scores with RegExp scans

Scores are medians of nine runs per engine, with engine order rotated across hosts and rounds. Higher scores are faster. We verified the latest stable [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) releases. Both tables show a separate comparison against the control in the last column. Negative values indicate less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,200 | 103,823 | 90,010 | +0.55% |
| DeltaBlue | 5,938 | 155,113 | 227,552 | −0.85% |
| Crypto | 11,288 | 168,971 | 121,230 | +0.07% |
| RayTrace | 28,387 | 354,159 | 243,900 | −0.42% |
| EarleyBoyer | 22,722 | 175,812 | 211,803 | −0.28% |
| RegExp | **49,417** | 44,594 | 28,849 | −19.77% |
| Splay | 26,256 | 71,357 | 48,650 | −0.26% |
| NavierStokes | 39,692 | 76,350 | 89,248 | −0.17% |
| Score | 18,088 | 119,141 | 105,986 | — |

### Application timings with RegExp scans

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.276** | 9.833 | 27.638 | +0.32% |
| react-dom-ssr | 17 | 9 | 12 | 20.586 | 17.866 | 34.763 | +0.04% |
| edge-api-hono | **2** | 3 | 3 | **4.188** | 8.291 | 21.733 | +0.20% |
| graphql-engine | 21 | 14 | 14 | 25.832 | 24.762 | 38.678 | −0.08% |
| search-etl-minisearch | 37 | 15 | 19 | 39.422 | 20.469 | 39.16 | +0.18% |
| css-linter-postcss | 15 | 7 | 7 | 17.518 | 13.173 | 27.576 | +0.05% |
| prettier-format-js | 53 | 29.5 | 28 | 58.777 | 41.889 | 54.593 | +0.20% |
| async-sse-pipeline | 2 | 2 | 3 | **4.586** | 7.101 | 21.577 | +0.11% |
| protocols-msgpack-xml-csv | 28 | 12.5 | 14 | 31.527 | 19.695 | 35.741 | +0.18% |
| spatial-delaunay-rbush | 22 | 9 | 10 | 23.338 | 14.747 | 29.657 | +0.30% |
| exact3-shop-page | 0.182 | 0.158 | 0.231 | **4.357** | 7.946 | 22.046 | +0.23% |
| server-access-log | **0.318** | 0.337 | 0.538 | **6.271** | 10.036 | 26.038 | −0.53% |
| server-position-feed | 0.685 | 0.535 | 0.6 | **9.613** | 11.804 | 26.545 | −0.35% |

### Selecting and checking the loop entry

In the first parallel test against `e374a28b`, D tried a scan only after the JIT declined to compile a sampled loop. E also tried it when the JIT declined a whole function. F tried it before whole-function compilation. All three cut fixed RegExp CPU time by about 20%. D installed ten scans. E and F installed eleven. We chose E because it covered the same loops as F and gave the normal compiler the first opportunity to handle the function.

After updating the control to `84d819a6`, we rebuilt both versions separately on each mini and checked their hashes across hosts. Each host randomized workload order and alternated the order of the two executables for each workload. We measured one fresh process at a time. Each of the 4,032 timed processes matched the expected output and fuel. These medians and 95% bootstrap intervals use 48 paired application rounds and six paired fixed V8-v7 rounds per host, resampling whole rounds 4,000 times. The tables above pool the paired rounds across hosts.

| Mini | Fixed RegExp CPU | Fixed V8-v7 CPU | CPU across 13 apps |
| --- | ---: | ---: | ---: |
| D | −19.67% (−21.28% to −19.17%) | −0.28% (−0.66% to +1.37%) | +0.14% (+0.07% to +0.19%) |
| E | −19.86% (−20.15% to −19.61%) | −0.38% (−1.34% to −0.15%) | +0.11% (+0.04% to +0.17%) |
| F | −19.66% (−20.38% to −18.95%) | −0.55% (−0.72% to −0.32%) | +0.10% (−0.01% to +0.17%) |

On F we also ran 24 rounds of fixed RegExp with the same executable and different JIT settings. The change from the control was −20.17% (−20.37% to −20.00%) with scans enabled and −0.44% (−0.54% to −0.20%) with `IBEX_JIT_NO_REGEXP_SCAN=1`. An untimed check counted 1,608,635 individual native exec calls on the control and 873,960 after the change. Both made 855,055 individual replacement calls and charged 359,469,820 fuel.

The small application change reversed in a separate 36-round test on F. The CPU change for the release was −0.45% relative to the control, and disabling all loop regions gave −0.46%. This makes the size and direction of the application effect uncertain.

To check Richards separately, we ran another 12 rounds on each mini. Relative to the control, the change in CPU time was +0.67% (+0.26% to +0.90%) for the release and +0.58% (+0.29% to +0.84%) for the same binary with loop regions disabled. No scan was installed for Richards on any host.

The async SSE in-app result tied Bun at 2 ms and is excluded from wins. The peer runs used the [same harnesses](#arm64-jit-dispatch-on-three-m6-minis) with 48 samples per standalone application and 36 for each of the three additional applications on each host. We report the median across hosts of each harness result.

All 122 ARM64 SSA unit tests passed with and without GC stress, including nine shared scan tests. The interpreter and JIT each passed 83 conformance tests, five library suites and 107 active Test262 core cases. We repeated conformance and library checks under GC stress. Linux x86-64 passed Clippy, 868 SSA unit tests and 11 end-to-end tests. On macOS ARM64, both revisions passed 8 of 10 SSA integration tests. The same [two probes](#arm64-registers-on-m6-and-pixel) for exception and object lowering expected at least one compiled function and saw none on either revision.

[Samples, hashes and all three trials in arm64RegExp](results-js-engines-m6-jit.json)

## Adjacent interpreter instructions on three M6 minis

[Ibex 52775667](https://github.com/expo/ibex/commit/52775667281fe1451f7332b16266d3a1104ebcf6) beat [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **1 of 8** V8-v7 benchmarks, **2 of 13** in-app timings and **6 of 13** whole-process timings. The wins were unchanged from the [previous run](#regexp-scans-on-three-m6-minis). RegExp was the only V8-v7 win. Hono and the server access log led both peers inside the app.

On macOS ARM64 builds with JIT support, the interpreter can execute up to two adjacent numeric additions after loading one. After loading `this`, it can also enter the shared property handler directly for a short named read. The handler retains the original cache, getter and exception behavior. Both paths use the existing bytecode.

### Peer comparisons

Higher V8-v7 scores are faster. We rotated engine order over three rounds on each mini and took the median of nine scores per engine. The [application harnesses](#arm64-jit-dispatch-on-three-m6-minis) used 48 samples per standalone application and 36 per additional application per host. We took the median of the three host results. Ibex ran with `--jit`.

The last column comes from a separate comparison against Ibex [4ae75dd9](https://github.com/expo/ibex/commit/4ae75dd9) on identical inputs. Negative changes mean less CPU time. The V8-v7 CPU measurements use fixed iteration counts.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,179 | 103,435 | 89,448 | +1.20% |
| DeltaBlue | 5,977 | 154,022 | 232,206 | −1.85% |
| Crypto | 11,304 | 168,108 | 120,463 | −0.61% |
| RayTrace | 28,194 | 342,763 | 252,558 | +0.38% |
| EarleyBoyer | 22,661 | 172,131 | 209,728 | +0.07% |
| RegExp | **49,599** | 42,998 | 28,605 | −1.18% |
| Splay | 26,582 | 69,699 | 48,569 | −0.17% |
| NavierStokes | 39,248 | 72,419 | 85,986 | −0.43% |
| Score | 18,119 | 116,282 | 105,633 | — |

### Application timings with adjacent instructions

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 5 | 9 | **8.361** | 10.351 | 28.822 | −0.54% |
| react-dom-ssr | 17 | 10 | 12 | 21.103 | 18.967 | 35.862 | −0.03% |
| edge-api-hono | **2** | 3 | 3 | **4.241** | 8.447 | 22.099 | +0.02% |
| graphql-engine | 21 | 14 | 14 | 25.836 | 25.008 | 38.94 | −0.47% |
| search-etl-minisearch | 37 | 15 | 19 | 39.513 | 20.56 | 39.694 | −0.27% |
| css-linter-postcss | 15 | 7 | 7 | 17.688 | 13.297 | 27.655 | +0.28% |
| prettier-format-js | 53 | 30 | 28 | 58.751 | 42.084 | 54.733 | −0.68% |
| async-sse-pipeline | 3 | 2 | 3 | **4.577** | 7.216 | 21.614 | +0.04% |
| protocols-msgpack-xml-csv | 28 | 13 | 14 | 31.608 | 19.764 | 35.767 | +0.58% |
| spatial-delaunay-rbush | 22 | 9 | 10 | 23.366 | 14.769 | 29.921 | −0.16% |
| exact3-shop-page | 0.181 | 0.158 | 0.233 | **4.448** | 8.051 | 22.395 | −0.28% |
| server-access-log | **0.32** | 0.339 | 0.537 | **6.359** | 10.169 | 26.251 | −0.18% |
| server-position-feed | 0.681 | 0.538 | 0.596 | **9.596** | 11.868 | 26.837 | −0.17% |

### What changed across machines

An untimed interpreter build counted 223,511,988 transfers from `LoadThis` to `GetById8` among 1,901,050,276 measured dispatches for DeltaBlue. MiniSearch made 1,499,503 transfers from `LoadOne` to `Add` among 29,350,072.

We tried three combinations in parallel. Each mini measured 36 paired rounds of the apps and four rounds of Richards, DeltaBlue and EarleyBoyer. D tried additions, receiver reads and strict comparisons against null. Its CPU change was −0.05% on apps and −1.10% on those three benchmarks. E tried additions and null comparisons, with −0.29% and +0.71% respectively. F tried additions and receiver reads, with −0.31% and −0.50%. We chose F for its gains across both groups and retested the same executable on all three minis.

Each host ran 48 paired application rounds and six paired rounds of all eight fixed workloads. Each round randomized workload order and each workload alternated which binary ran first. All 4,032 timed launches matched the expected output and fuel. These are median changes in total CPU time per round, with 95% bootstrap intervals from 4,000 resamples of complete rounds.

| Mini | CPU across 13 apps | CPU across eight fixed workloads |
| --- | ---: | ---: |
| D | −0.196% (−0.286% to −0.158%) | −1.156% (−1.899% to −0.216%) |
| E | −0.214% (−0.263% to −0.170%) | −0.585% (−0.785% to −0.119%) |
| F | −0.216% (−0.262% to −0.112%) | −0.418% (−0.682% to −0.221%) |
| Pooled | −0.211% (−0.236% to −0.175%) | −0.585% (−0.784% to −0.295%) |

DeltaBlue used 1.85% less CPU and RegExp used 1.18% less. Richards used 1.20% more (95% interval +0.61% to +1.42%). Among apps, Prettier improved by 0.68% and GraphQL by 0.47%. The protocols app regressed by 0.58% and PostCSS by 0.28%.

With the same binaries and JIT disabled, we repeated 36 application rounds and six rounds of Richards and DeltaBlue per machine. Application CPU changed by −0.23% (−0.27% to −0.18%), DeltaBlue by −1.46% (−1.79% to −1.09%) and Richards by −0.07% (−0.23% to +0.28%). The last interval includes zero.

All 212 ARM64 VM tests passed normally and under GC stress. With JIT enabled and disabled, the executable passed 83 conformance cases, five library suites and 107 active Test262 core cases. The conformance and library checks also passed under GC stress. On Linux x86-64, Clippy, 217 VM tests with JIT support and 16 fuel tests without JIT support passed.

[Paired samples, peer runs, build hashes and trial results in arm64DispatchPairs](results-js-engines-m6-jit.json)

## Adaptive scheduling on three M6 minis

[Ibex 142daabf](https://github.com/expo/ibex/commit/142daabf33f53f4553df77d94505c80cef6404c5) led both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **1 of 8** V8-v7 benchmarks, **2 of 13** in-app measurements and **6 of 13** whole-process timings.

On macOS ARM64, the adaptive JIT now checks progress after 16 compilation attempts. When native entries are scarce and at least 64 functions have untouched counters, the JIT can wait up to 1,024 calls before compiling the remaining functions. Short runs can finish without paying that cost. A hot loop over packed numeric arrays can shorten the delay again. [LLP 0032.002 §2.4](../llp/0032.002-mixed-tier-call-contract-and-inline-pics.rfc.md) describes the thresholds.

On each mini, the spatial app needed 23 compilations instead of 30. The JIT declined nine attempts, down from 14, and reserved 448 KiB for native code, down from 576 KiB. CPU time rose slightly on the protocols app (+0.17%) and the fixed RegExp workload (+0.10%). The 95% interval for total CPU time across the eight fixed V8-v7 workloads includes zero, so we could not establish an overall gain there.

Higher V8-v7 scores are faster. We used the [same harnesses and sampling](#adjacent-interpreter-instructions-on-three-m6-minis) as the previous run. Scores are medians of nine runs per engine, with engine order rotating. Application values use the median of the three host results. The last column compares the new Ibex JIT with [01b52b3b](https://github.com/expo/ibex/commit/01b52b3bad653437084b9cca59b8bbfb98c448e5) on fixed inputs. Negative changes mean less CPU.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,175 | 103,541 | 89,928 | +0.30% |
| DeltaBlue | 6,010 | 155,688 | 225,919 | −0.02% |
| Crypto | 11,350 | 168,684 | 121,316 | +0.06% |
| RayTrace | 28,728 | 354,677 | 243,604 | −0.27% |
| EarleyBoyer | 22,829 | 176,019 | 212,847 | −0.41% |
| RegExp | **49,781** | 45,549 | 28,758 | +0.10% |
| Splay | 26,786 | 71,875 | 48,691 | +0.02% |
| NavierStokes | 39,692 | 76,350 | 88,892 | −0.33% |
| Score | 18,186 | 119,773 | 106,566 | — |

### Application timings with adaptive scheduling

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.167** | 9.914 | 27.864 | +0.07% |
| react-dom-ssr | 17 | 9 | 12 | 20.474 | 18.001 | 34.712 | +0.05% |
| edge-api-hono | **2** | 3 | 3 | **4.178** | 8.347 | 21.776 | −0.35% |
| graphql-engine | 21 | 14 | 14 | 25.61 | 24.823 | 38.471 | −0.64% |
| search-etl-minisearch | 37 | 15 | 19 | 38.828 | 20.524 | 39.348 | −0.20% |
| css-linter-postcss | 15 | 7 | 7 | 17.47 | 13.194 | 27.702 | −0.65% |
| prettier-format-js | 52 | 30 | 28 | 58.323 | 42.259 | 54.711 | −0.26% |
| async-sse-pipeline | 3 | 2 | 3 | **4.58** | 7.2 | 21.624 | −0.07% |
| protocols-msgpack-xml-csv | 29 | 13 | 15 | 31.588 | 19.734 | 35.845 | +0.17% |
| spatial-delaunay-rbush | 20 | 9 | 10 | 22.086 | 14.736 | 29.682 | −4.57% |
| exact3-shop-page | 0.18 | 0.158 | 0.232 | **4.435** | 8.077 | 22.395 | −0.47% |
| server-access-log | **0.318** | 0.338 | 0.535 | **6.342** | 10.072 | 25.945 | −0.03% |
| server-position-feed | 0.684 | 0.537 | 0.6 | **9.642** | 11.929 | 26.576 | −0.10% |

### Checking the compilation delay

We first compared three settings with the default adaptive policy. D disabled the call filter, E used a fixed threshold of 128 and F used 1,024. Across 24 paired rounds of the 13 apps, they changed CPU time by +0.20%, +0.39% and −0.58% respectively. The 1,024 setting saved 6.01% on the spatial app. A blanket delay can harm [numeric loops](#follow-up-on-compilation-thresholds-and-value-decoding), so the release checks how many entries have already compiled.

All three hosts used the same two binary hashes in the final pairs. We excluded an earlier trial on E that retained a different interpreter object and repeated the measurements with matching executables. We randomized workload order and alternated which executable ran first. Each host ran 48 paired application rounds and six paired rounds of fixed V8-v7 work. All 4,032 timed launches matched the expected output and fuel. Intervals are 95% bootstrap estimates from 4,000 resamples of complete rounds.

| Mini | CPU across 13 apps | Spatial app CPU | CPU across eight fixed workloads |
| --- | ---: | ---: | ---: |
| D | −0.60% (−0.68% to −0.53%) | −4.60% (−5.02% to −4.42%) | −0.23% (−0.60% to +0.94%) |
| E | −0.66% (−0.73% to −0.62%) | −4.69% (−4.87% to −4.52%) | −0.23% (−0.53% to −0.04%) |
| F | −0.65% (−0.72% to −0.47%) | −4.46% (−4.61% to −4.27%) | −0.05% (−0.36% to +0.34%) |
| Pooled | −0.64% (−0.68% to −0.58%) | −4.57% (−4.69% to −4.50%) | −0.15% (−0.36% to +0.01%) |

### Why loop feedback matters

In an earlier trial, we extended the delay without changing how a hot numeric loop could request compilation. Fixed-work NavierStokes appeared stable when run alone. In the complete V8-v7 suite, it ran last in a large module and fell to **22,386**. The JIT could only shorten delays of up to 512 calls. Two follow-ups restored the score. Capping the delay at 512 calls on F cut total app CPU by 0.24%. Letting hot numeric loops shorten the full delay on D cut app CPU by 0.61%. Each comparison used 36 paired rounds. We chose the latter strategy. The release scored **39,692** in the complete suite.

On that earlier build, we measured the same executable with and without `IBEX_JIT_NO_LONG_TAIL=1`. Enabling the longer delay changed spatial CPU by −4.40% (−5.03% to −3.47%) on D and −4.49% (−5.01% to −4.11%) on F. The corresponding changes across 13 apps were −0.47% (−0.56% to −0.40%) on D and −0.45% (−0.56% to −0.39%) on F. Both settings kept the ordinary 16-attempt check.

On macOS ARM64, 123 SSA tests passed both normally and under GC stress. With and without JIT, Ibex passed 83 conformance tests, five library suites and 107 active Test262 core cases. The conformance and library checks also passed under GC stress. Linux x86-64 passed 869 SSA tests, 11 end-to-end tests and Clippy.

[Paired samples, compiler counts, peer runs and binary hashes in arm64AdaptiveSampling](results-js-engines-m6-jit.json)

## Packed array loops on three M6 minis

[Ibex 5320a301](https://github.com/expo/ibex/commit/5320a301501bd629fe8a20b3e0201f36c38469b3) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 benchmarks, **2 of 13** in-app timings and **6 of 13** whole-process timings. NavierStokes scored **99,725**, 30.6% above Bun and 11.6% above Node. Ibex led in all nine NavierStokes rounds and eight of nine RegExp rounds.

The ARM64 JIT can now update eight adjacent rows of a packed double array together. When eight rows would cross the grid or exhaust the fuel budget, it tries four. It also recognizes bilinear interpolation and checks the entire sample range before the first write. Both paths use the same loop and liveness checks as x86-64. [LLP 0032.003 §2.2](../llp/0032.003-method-getter-inlining-loop-precision-and-osr.rfc.md) describes the guards and fallback.

Higher V8-v7 scores are faster. Each score is the median of nine complete runs per engine, with engine order rotating across three hosts and three rounds. The last column compares Ibex CPU time on fixed inputs with [the control at 9db9a57c](https://github.com/expo/ibex/commit/9db9a57c0f89b881693aa9bb89a4d39896f247b8). Negative values mean less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,182 | 103,890 | 90,024 | −0.06% |
| DeltaBlue | 6,096 | 155,549 | 227,869 | +0.07% |
| Crypto | 11,352 | 169,166 | 121,525 | −0.17% |
| RayTrace | 28,535 | 358,155 | 246,490 | −0.24% |
| EarleyBoyer | 22,784 | 176,044 | 212,471 | +0.17% |
| RegExp | **49,326** | 44,594 | 29,002 | −0.01% |
| Splay | 26,802 | 71,942 | 48,683 | +0.33% |
| NavierStokes | **99,725** | 76,350 | 89,337 | −58.72% |
| Score | 20,426 | 119,855 | 106,304 | — |

### Application timings with packed array loops

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.183** | 9.782 | 27.633 | +0.20% |
| react-dom-ssr | 17 | 9 | 12 | 20.605 | 17.918 | 34.933 | +0.34% |
| edge-api-hono | **2** | 3 | 3 | **4.167** | 8.223 | 21.654 | +0.10% |
| graphql-engine | 21 | 14 | 14 | 25.581 | 24.727 | 38.511 | +0.12% |
| search-etl-minisearch | 37 | 15 | 19 | 38.894 | 20.473 | 39.01 | +0.19% |
| css-linter-postcss | 15 | 7 | 7 | 17.456 | 13.087 | 27.533 | +0.47% |
| prettier-format-js | 52 | 29.5 | 28 | 58.54 | 41.725 | 54.419 | +0.48% |
| async-sse-pipeline | 2 | 2 | 3 | **4.602** | 7.1 | 21.491 | +0.00% |
| protocols-msgpack-xml-csv | 29 | 13 | 14 | 31.636 | 19.728 | 35.701 | −0.04% |
| spatial-delaunay-rbush | 20 | 9 | 10 | 22.157 | 14.618 | 29.641 | +0.16% |
| exact3-shop-page | 0.178 | 0.157 | 0.231 | **4.407** | 7.957 | 22.239 | +0.34% |
| server-access-log | **0.32** | 0.338 | 0.533 | **6.285** | 10.044 | 25.704 | +0.56% |
| server-position-feed | 0.684 | 0.536 | 0.596 | **9.567** | 11.859 | 26.377 | +0.01% |

The application values are medians of the three host results. Each host ran the ten apps in `bench/real-apps.mjs` with 48 samples, then the three apps in `bench/run.mjs --apps` with 36 samples each. We used the [same harnesses](#adjacent-interpreter-instructions-on-three-m6-minis) and verified the peer archives and executables. The Ibex release executable grew by 66,096 bytes.

### CPU time and tradeoffs

Fixed-work NavierStokes used **58.72% less CPU**. Total application CPU time rose on all three minis. The largest application increases were in the access log (+0.56%), PostCSS (+0.47%) and Prettier (+0.48%). EarleyBoyer also used 0.17% more CPU.

| Mini | Fixed NavierStokes | Eight fixed workloads | 13 applications |
| --- | ---: | ---: | ---: |
| D | −58.72% (−59.16% to −57.84%) | −1.71% (−1.93% to −1.20%) | +0.23% (+0.15% to +0.28%) |
| E | −58.80% (−58.94% to −58.70%) | −1.47% (−1.67% to −1.30%) | +0.26% (+0.15% to +0.32%) |
| F | −58.57% (−58.92% to −58.50%) | −1.64% (−1.98% to −1.16%) | +0.25% (+0.14% to +0.36%) |
| Pooled | −58.72% (−58.83% to −58.64%) | −1.59% (−1.74% to −1.32%) | +0.24% (+0.20% to +0.28%) |

We randomized workload order and alternated which executable ran first. Each mini completed eight paired rounds of fixed V8-v7 work and 48 paired rounds of the applications. All **4,128** timed launches matched the expected output and fuel. The intervals above are 95% bootstrap estimates from 4,000 resamples of complete rounds. Each pair used identical bytecode. The control executable matched the one from the preceding adaptive scheduling measurements. The compiler binary and application bytecode hashes here differ from the earlier study, so the CPU comparisons use only this run’s pairs.

A spike in system load on E coincided with the first V8-v7 round. We kept that round in the table and repeated all three cycles on E after the load fell. Substituting the repeat gives median Ibex scores of 99,725 on NavierStokes and 49,466 on RegExp, with the same two wins.

### Checking the row order

In the first trials, two rows on D, four on E and eight on F reduced fixed NavierStokes CPU time by 31.75%, 45.28% and 47.83% respectively. Adding bilinear sampling to eight rows saved about 55% against the original control. Separating NaN handling for stores from the running arithmetic and adding the four-row fallback together saved 58.86% on F. Some exploratory trials overlapped other activity, including a GC stress check. The final paired and peer measurements started after that check finished on each host.

We compared density and both velocity components in every cell, including the boundary cells, as pairs of 32-bit words. We sampled frames 11 and 40, then frame 64 on a 128 × 128 grid, 55 on a 139 × 133 grid and 80 on a 128 × 141 grid. The control, updated JIT, interpreter, Bun and Node agreed bit for bit. All three Ibex configurations spent identical fuel on each grid.

All three Macs passed 125 SSA tests normally and under GC stress. Both row tests passed with each optimization disabled separately. On F, Ibex passed 83 conformance tests, five library suites and 107 active Test262 core cases with and without JIT. Conformance and the libraries also passed under GC stress. Linux x86-64 passed 869 SSA tests, 11 end-to-end tests and Clippy.

[Paired samples, original and repeated peer runs, field checks and binary hashes in arm64PackedRows](results-js-engines-m6-jit.json)

## Native iterator calls and edit distance on three M6 minis

[Ibex e6386fe5](https://github.com/expo/ibex/commit/e6386fe5f6303ad0eebd5f349582905adae5faa3) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 scores, **2 of 13** in-app timings and **6 of 13** whole-process timings. MiniSearch ran in **25 ms** in Ibex, 15 ms in Bun and 19 ms in Node. Its whole-process times were 26.77, 20.21 and 39.19 ms respectively.

The ARM64 JIT used to exit at `Map.keys()`, before it reached the inner loop. It now checks the current method and uses the VM's native iterator helpers. An unsupported operation later in the function can still return to the interpreter without evicting the loop. The JIT also recognizes a checked byte-array edit distance loop and computes each cost as an integer. It preserves the full cost when the stored byte wraps and resumes at the first unprocessed character on a miss.

Higher V8-v7 scores are faster. Each score is the median of nine complete runs per engine, with engine order rotating across three hosts and three rounds. The final column compares Ibex CPU time on fixed inputs with [the control at 268ac0cb](https://github.com/expo/ibex/commit/268ac0cb6f6a83a286e839358fd07e268f2e25e9). Negative values mean less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,200 | 104,635 | 90,786 | −0.31% |
| DeltaBlue | 6,037 | 156,210 | 225,733 | +0.15% |
| Crypto | 11,389 | 169,170 | 121,328 | +0.22% |
| RayTrace | 28,934 | 358,525 | 246,120 | +0.11% |
| EarleyBoyer | 22,950 | 176,558 | 213,892 | −0.45% |
| RegExp | **49,872** | 45,276 | 29,002 | −0.33% |
| Splay | 26,762 | 72,699 | 48,732 | −0.92% |
| NavierStokes | **100,515** | 76,350 | 89,485 | −0.49% |
| Score | 20,483 | 120,089 | 106,387 | — |

### Application timings with native iterator calls

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.148** | 9.658 | 27.48 | +0.04% |
| react-dom-ssr | 17 | 9 | 12 | 20.611 | 17.729 | 34.498 | −0.40% |
| edge-api-hono | **2** | 3 | 3 | **4.189** | 8.115 | 21.621 | −0.44% |
| graphql-engine | 21 | 14 | 14 | 25.551 | 24.566 | 38.577 | −0.59% |
| search-etl-minisearch | 25 | 15 | 19 | 26.766 | 20.208 | 39.193 | −32.02% |
| css-linter-postcss | 15 | 7 | 7 | 17.391 | 12.98 | 27.231 | −0.47% |
| prettier-format-js | 52 | 29 | 28 | 58.275 | 41.706 | 54.558 | −0.19% |
| async-sse-pipeline | 3 | 2 | 3 | **4.575** | 6.947 | 21.42 | −0.04% |
| protocols-msgpack-xml-csv | 28 | 12 | 14.5 | 31.606 | 19.479 | 35.373 | −0.48% |
| spatial-delaunay-rbush | 20 | 9 | 10 | 22.155 | 14.447 | 29.698 | −0.26% |
| exact3-shop-page | 0.176 | 0.157 | 0.229 | **4.348** | 7.69 | 21.96 | +0.24% |
| server-access-log | **0.316** | 0.338 | 0.536 | **6.273** | 9.791 | 25.672 | −0.19% |
| server-position-feed | 0.688 | 0.534 | 0.596 | **9.631** | 11.567 | 26.193 | +0.58% |

Each application result is the median of the three host results. Each mini ran the ten `bench/real-apps.mjs` workloads with 48 samples and the three `bench/run.mjs --apps` workloads with 36 samples. We used the [same harnesses](#adjacent-interpreter-instructions-on-three-m6-minis), verified both peer archives and executables, and checked all application outputs. The Ibex release executable grew by 16,528 bytes.

### CPU time and tradeoffs for iterator loops

MiniSearch accounted for most of the gain. Excluding it, total CPU time across the other 12 apps fell 0.32% (95% interval from −0.34% to −0.26%). The position feed used 0.58% more CPU and the shop page used 0.24% more. On the fixed V8-v7 workloads, small changes went in both directions. Each mini's interval for the total included zero.

| Mini | MiniSearch | 13 applications | Eight fixed workloads |
| --- | ---: | ---: | ---: |
| D | −32.05% (−32.15% to −31.88%) | −5.34% (−5.44% to −5.28%) | −0.02% (−0.26% to +0.30%) |
| E | −31.97% (−32.18% to −31.82%) | −5.38% (−5.45% to −5.28%) | −0.06% (−0.43% to +0.42%) |
| F | −32.00% (−32.18% to −31.77%) | −5.27% (−5.33% to −5.17%) | −0.30% (−0.54% to +0.40%) |
| Pooled | −32.02% (−32.10% to −31.89%) | −5.33% (−5.36% to −5.28%) | −0.10% (−0.30% to −0.01%) |

Each mini ran 48 matched application rounds and eight matched fixed rounds. The two builds ran in fresh processes, with randomized workload order and alternating build order for each workload. The table shows median changes in summed child CPU time per round, with 95% bootstrap intervals from 4,000 resamples of complete rounds. All 4,128 timed launches matched the control's output and fuel total.

### What made the difference

In initial trials, iterator support alone saved 0.36% on MiniSearch on D. The JIT still discarded the compiled loop after repeatedly reaching an unsupported call. Treating those exits as planned transfers to the interpreter saved 25.30% on E. Extending that policy to iterator guard failures gave a similar 25.07% on F. The selected version keeps normal guard failure handling.

In separate 24-round comparisons of the same executable with individual features disabled, enabling the integer loop saved a further 8.53% on MiniSearch on D. With the integer loop available, enabling iterator support saved 31.25% on E. Enabling both together saved 31.42% on F. These trials are separate from the final paired measurements.

### Correctness and build checks

The benchmark used the selected changes on top of the control. The [concurrent ARM lint and test fix](https://github.com/expo/ibex/commit/5489199921e2f2c7fd15ed52542021ebc813359e) landed during measurement. Rebuilding with that fix changed the Mach-O UUID, the signature and three source line numbers. All machine instructions matched byte for byte. Four additional paired application rounds per host with the merged build saved 5.17% on D, 5.29% on E and 5.43% on F. Those rounds are separate from the tables.

We checked three sets of 963 output lines covering byte offsets, overlapping rows, wrapped costs, non-ASCII text, deleted collection entries and replacement methods. The control JIT, measured JIT, rebuilt JIT, interpreter, Bun and Node produced identical output for each set. All four Ibex configurations spent the same fuel per set.

On the combined tree each mini passed 127 SSA tests both normally and under GC stress, ten end-to-end tests and Clippy. On F the measured executable passed 83 conformance tests, five library suites and all 107 active Test262 core cases with and without JIT. Conformance and the libraries also passed under GC stress. Linux x86-64 passed 869 SSA tests, 11 end-to-end tests and Clippy.

[Paired samples, peer runs, screening results and hashes in arm64IteratorRows](results-js-engines-m6-jit.json)

## Integer array updates on three M6 minis

[Ibex 3b9f4684](https://github.com/expo/ibex/commit/3b9f46845b8a4cfa690392b0b73196afbc953c61) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 scores, **2 of 13** in-app timings and **6 of 13** whole-process timings. The Ibex Crypto score increased from [11,389](#native-iterator-calls-and-edit-distance-on-three-m6-minis) to **31,493**. Bun scored 167,940 and Node scored 121,330.

The ARM64 JIT now keeps more array updates in integer registers. When a loop splits integers into halves for multiplication and the compiler can prove the ranges, it can replace the split arithmetic with a 64-bit multiply-add. The loop checks each element before writing and can resume the original code from the first unprocessed element. Recompiled property reads also use recorded object layouts to try a direct load before calling the existing helper.

Higher V8-v7 scores are faster. Each score is the median of nine complete runs per engine, with engine order rotating across three hosts and three rounds. The final column compares Ibex CPU time on fixed inputs with [the control at f5198588](https://github.com/expo/ibex/commit/f51985887d7c9371a85af4e85f5991b778e36221). Negative values mean less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,204 | 103,728 | 89,844 | −0.51% |
| DeltaBlue | 6,037 | 156,792 | 224,669 | +0.02% |
| Crypto | 31,493 | 167,940 | 121,330 | −63.11% |
| RayTrace | 28,728 | 358,451 | 244,714 | −0.44% |
| EarleyBoyer | 22,852 | 177,982 | 211,880 | +0.28% |
| RegExp | **49,831** | 44,776 | 28,940 | +0.16% |
| Splay | 26,705 | 70,777 | 48,610 | +0.04% |
| NavierStokes | **100,615** | 76,426 | 89,485 | +0.70% |
| Score | 23,281 | 120,050 | 106,069 | — |

### Application timings with integer array updates

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.125** | 9.887 | 28.149 | −0.16% |
| react-dom-ssr | 17 | 9 | 12 | 20.472 | 18.028 | 34.809 | −0.06% |
| edge-api-hono | **2** | 3 | 3 | **4.226** | 8.35 | 21.829 | +0.37% |
| graphql-engine | 21 | 14 | 14 | 25.567 | 24.896 | 38.742 | +0.27% |
| search-etl-minisearch | 25 | 15 | 19 | 26.883 | 20.432 | 39.122 | +0.43% |
| css-linter-postcss | 15 | 7 | 7 | 17.504 | 13.238 | 27.774 | −0.17% |
| prettier-format-js | 52 | 30 | 28 | 58.356 | 42.255 | 54.977 | −0.06% |
| async-sse-pipeline | 3 | 2 | 3 | **4.643** | 7.31 | 21.805 | −0.10% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.624 | 19.912 | 36.193 | +0.07% |
| spatial-delaunay-rbush | 20 | 9 | 11 | 22.274 | 14.735 | 30.154 | +0.36% |
| exact3-shop-page | 0.176 | 0.158 | 0.23 | **4.313** | 7.933 | 22.154 | +0.00% |
| server-access-log | **0.317** | 0.336 | 0.532 | **6.221** | 10.049 | 26.113 | +0.33% |
| server-position-feed | 0.679 | 0.534 | 0.604 | **9.554** | 11.89 | 26.787 | −1.19% |

During the first run on E, the one-minute load average reached 61.6. We kept all runs in the table and repeated all three rounds on E in the same order. Substituting that repeat gives overall scores of 23,281 for Ibex, 120,050 for Bun and 106,069 for Node. Both that comparison and the medians on D and F alone give Ibex the same two wins, RegExp and NavierStokes.

Each application result is the median of the three host results. Each mini ran the ten `bench/real-apps.mjs` workloads with 48 samples and the three `bench/run.mjs --apps` workloads with 36 samples. We used the [same harnesses](#adjacent-interpreter-instructions-on-three-m6-minis), verified both peer archives and executables, and checked all application outputs. The Ibex release executable grew by 33,072 bytes.

### CPU time and tradeoffs for integer arrays

Crypto accounted for most of the gain. The other seven fixed workloads together changed by −0.07% (−0.58% to +0.24%). Total application CPU time changed by +0.03% (−0.03% to +0.10%). The position feed used 1.19% less CPU, while MiniSearch used 0.44% more. On the fixed workloads NavierStokes used 0.70% more and Richards used 0.51% less.

| Mini | Crypto | Eight fixed workloads | 13 applications |
| --- | ---: | ---: | ---: |
| D | −63.12% (−63.22% to −63.09%) | −14.57% (−15.25% to −13.86%) | −0.02% (−0.08% to +0.08%) |
| E | −63.13% (−63.25% to −62.96%) | −13.89% (−14.46% to −13.63%) | +0.12% (−0.00% to +0.20%) |
| F | −63.00% (−63.10% to −62.84%) | −13.95% (−14.26% to −13.71%) | −0.00% (−0.05% to +0.14%) |
| Pooled | −63.11% (−63.16% to −63.01%) | −14.03% (−14.40% to −13.81%) | +0.03% (−0.03% to +0.10%) |

Each mini ran eight matched fixed rounds and 48 matched application rounds. The two builds ran in fresh processes, with randomized workload order and alternating build order for each workload. The table shows median changes in summed child CPU time per round, with 95% bootstrap intervals from 4,000 resamples of complete rounds. All 4,128 timed launches matched the control's output and fuel total.

### Comparing the alternatives

In four preliminary rounds on D, checked numeric updates and integer arithmetic reduced Crypto CPU time by 40.92%. In six further rounds, the wide multiply-add saved another 36.37% on D. On E it saved 35.98% even with the direct return disabled. With wide products disabled on F, the interval included zero.

Combining the two tag checks and unrolling the loop each increased CPU time. In a separate six-round comparison, trying the recorded property slot first saved 1.98% on E. A second shortcut for pairs of layouts saved only 0.17% on F with an interval spanning zero. We kept the recorded slot probe alone. These trials are separate from the final paired measurements.

### Arithmetic and build checks

Each mini compared 450 cases across the control JIT, the new JIT, the Ibex interpreter, Bun and Node. The cases covered 26-bit and 28-bit results, work after the loop, overlapping arrays, fractional values, holes, negative zero and nonfinite numbers. Every engine printed the same results and destination arrays for each input. All three Ibex configurations spent the same fuel per input.

Each mini passed 137 SSA tests both normally and under GC stress, ten end-to-end tests and Clippy. F also passed the SSA tests with both wide products and the new property probe disabled. On F the release passed 83 conformance tests, five library suites and all 107 active Test262 core cases with and without JIT. Conformance and the libraries also passed under GC stress. Linux x86-64 passed 869 SSA tests, 11 end-to-end tests and Clippy.

[Paired samples, peer runs, screening results and hashes in arm64WideProducts](results-js-engines-m6-jit.json)

## Read-only methods on three M6 minis

[Ibex 7374d705](https://github.com/expo/ibex/commit/7374d7054e4a19bea216931794832368da11d680) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 scores, **2 of 13** in-app timings and **6 of 13** whole-process timings.

On macOS ARM64, Ibex can skip setting up a call frame for three kinds of short methods after JIT warmup. One reads the length or an element of an array stored in a field. Another forwards a call to such a reader. The third compares two small integers and uses the result to choose a field. Each shortcut checks the current objects and method definitions. If a check fails, the original call runs normally.

The scores and application times below come from the merged build. Higher V8-v7 scores are faster. The two rightmost columns show the change in Ibex process CPU time for a fixed amount of work. Negative values mean less CPU time.

- **All changes** compares [3caaac37](https://github.com/expo/ibex/commit/3caaac3749c1408d0a4db7bb41a71a7556865245) with the same source plus the [JSON cache fix](https://github.com/expo/ibex/commit/ecce5160ccc39fe895d8b04239f75231f347eb83), the [string index fix](https://github.com/expo/ibex/commit/b23d2b2fd45b1c2d2ad1cfab742de03c7b562d70) and the method shortcuts.
- **Methods only** compares [1e2edec9](https://github.com/expo/ibex/commit/1e2edec9a2991b00a45026b54eaa2186112abe22) with [7374d705](https://github.com/expo/ibex/commit/7374d7054e4a19bea216931794832368da11d680). Both builds include the two fixes and updated JavaScript built-ins that landed during the first experiment.

| V8-v7 | Ibex JIT | Bun | Node | All changes | Methods only |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 5,200 | 103,724 | 89,480 | +0.05% | −1.34% |
| DeltaBlue | 8,033 | 155,814 | 227,003 | −26.58% | −26.45% |
| Crypto | 30,957 | 168,806 | 121,400 | +1.75% | +1.21% |
| RayTrace | 28,905 | 348,461 | 243,752 | −1.15% | −1.49% |
| EarleyBoyer | 22,865 | 175,388 | 206,715 | −1.44% | −1.87% |
| RegExp | **48,871** | 45,367 | 28,639 | +0.75% | +0.97% |
| Splay | 26,859 | 71,827 | 48,609 | −0.73% | −1.67% |
| NavierStokes | **99,131** | 76,350 | 89,188 | +0.37% | +0.08% |
| Score | 24,053 | 119,568 | 105,826 | — | — |

### Application timings with read-only methods

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | All changes | Methods only |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.229** | 9.61 | 28.063 | +0.02% | +0.17% |
| react-dom-ssr | 17 | 9 | 12 | 21.006 | 17.745 | 34.918 | +0.51% | +0.33% |
| edge-api-hono | **2** | 3 | 3 | **4.256** | 8.089 | 21.896 | −0.49% | −0.02% |
| graphql-engine | 21 | 14 | 14 | 25.691 | 24.68 | 38.665 | +0.36% | +0.05% |
| search-etl-minisearch | 25 | 15 | 19 | 27.08 | 20.334 | 39.534 | −0.41% | +0.50% |
| css-linter-postcss | 15 | 7 | 7 | 17.471 | 12.968 | 27.858 | −0.01% | −0.15% |
| prettier-format-js | 52 | 30 | 28 | 58.396 | 41.934 | 54.788 | −0.31% | +0.28% |
| async-sse-pipeline | 3 | 2 | 3 | **4.654** | 6.972 | 21.431 | +0.04% | −0.03% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.477 | 19.554 | 36.049 | −0.90% | −0.78% |
| spatial-delaunay-rbush | 21 | 9 | 10 | 22.464 | 14.491 | 30.031 | +0.30% | +0.70% |
| exact3-shop-page | 0.174 | 0.158 | 0.232 | **4.388** | 7.705 | 22.275 | −1.59% | −0.33% |
| server-access-log | **0.322** | 0.339 | 0.537 | **6.304** | 9.698 | 25.834 | −22.34% | +0.34% |
| server-position-feed | 0.686 | 0.537 | 0.603 | **9.687** | 11.712 | 26.727 | +0.53% | +1.66% |

Each score is the median of nine complete runs per engine, with engine order rotating across three minis and three rounds. Each application time is the median of three host results. Each mini took 48 samples per workload in `bench/real-apps.mjs` and 36 in `bench/run.mjs --apps`. Both experiments used the [same harnesses](#adjacent-interpreter-instructions-on-three-m6-minis), verified both peer archives and executables and checked every application result.

During the first comparison, F's one-minute load average reached 70.4. We retained every run. Overall scores in that comparison were 23,868 for Ibex, 118,737 for Bun and 105,063 for Node. All three machines repeated the full comparison after the merge. E reached 53.9 on the repeat. Using only D and E in the first comparison and only D and F in the second gives Ibex the same two wins on both occasions, RegExp and NavierStokes.

### CPU time for read-only methods

The first experiment ran all three builds in each round. The fixes alone cut CPU time on the access log by 22.12%. The method shortcuts accounted for most of the DeltaBlue gain. With all changes, CPU time fell by 0.73% across the 13 apps and rose by 1.75% on Crypto. After the merge, the seven fixed workloads other than DeltaBlue changed by −1.04% (−1.32% to −0.84%). The method shortcuts added 0.11% across the apps, with a 1.66% increase on the position feed and a 0.78% decrease on the protocol workload.

| Comparison | DeltaBlue | Eight fixed workloads | 13 applications |
| --- | ---: | ---: | ---: |
| Both fixes | −0.53% (−1.05% to −0.10%) | −0.27% (−0.53% to +0.02%) | −0.79% (−0.84% to −0.75%) |
| Methods after fixes | −26.32% (−26.83% to −26.13%) | −8.88% (−9.10% to −8.61%) | +0.06% (−0.01% to +0.11%) |
| All changes | −26.58% (−27.02% to −26.03%) | −8.90% (−9.22% to −8.76%) | −0.73% (−0.81% to −0.70%) |
| Merged methods on D | −25.91% (−26.77% to −25.41%) | −8.99% (−9.70% to −7.99%) | +0.18% (+0.03% to +0.31%) |
| Merged methods on E | −26.56% (−29.12% to −26.09%) | −9.36% (−10.62% to −9.10%) | +0.04% (−0.04% to +0.11%) |
| Merged methods on F | −26.64% (−27.32% to −26.00%) | −9.47% (−9.80% to −9.21%) | +0.14% (+0.04% to +0.24%) |
| Merged methods pooled | −26.45% (−26.73% to −26.02%) | −9.28% (−9.60% to −9.09%) | +0.11% (+0.04% to +0.17%) |

Each mini ran nine fixed rounds and 48 application rounds in the first experiment, then six fixed rounds and 24 application rounds in the second. Each workload ran in fresh processes with randomized workload order and balanced build order. The table shows median changes in summed child CPU time per round, with 95% bootstrap intervals from 4,000 resamples of complete rounds. All 8,424 timed launches matched the expected output and fuel total.

### Experiments and correctness

Three earlier changes to property reads increased total CPU time on Richards, DeltaBlue and RayTrace by 0.99%, 0.64% and 2.46% in four paired rounds per machine. We dropped all three. In a separate four-round test on DeltaBlue, direct array reads with forwarding saved 12.92% on E and the integer comparison alone saved 15.01% on F. Together they saved 26.47% on D.

Separate diagnostic builds counted 20,454,724 direct reads, 58,697,714 forwarded reads and 54,238,258 field choices on fixed DeltaBlue. All three minis recorded the same counts and spent 312,885,625 fuel units each.

Each mini also compared 720 output rows across five configurations. Inputs included arrays with holes, throwing getters, replaced methods, changed prototypes, coercible keys and both strict and loose equality. The original build failed one row when an object key converted to the string `"2"` for the primitive string `"words"`. After the fixes, the control JIT, optimized JIT, interpreter, Bun and Node agreed on every row. The three Ibex configurations spent identical fuel on each input.

On the merged build each mini passed 219 VM tests both normally and under GC stress, 137 SSA tests, ten end-to-end tests and Clippy. F also passed the 83 conformance tests, five library suites and 107 active Test262 core cases with and without JIT. Conformance and the libraries also passed under GC stress. On Linux x86-64, both the control and the merged build passed 171 VM tests without JIT, 222 with JIT and 11 end-to-end tests. Both failed the same seven of 869 SSA tests after changes to spread calls and enumeration in the compiler. A [subsequent x86-64 fix](https://github.com/expo/ibex/commit/d32b7380f9562eb987442fccea6d49d3c224ec30) restored those compiled paths. All 870 tests then passed, including a new regression case. The x86-64 tests do not contribute to any Mac measurements.

[Raw samples, separate controls, peer runs, diagnostic counts and hashes in arm64FieldReads](results-js-engines-m6-jit.json)

## Short decimal conversions on three M6 minis

[Ibex c86231f2](https://github.com/expo/ibex/commit/c86231f2d97ae08a3c156203a677efba186761eb) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 scores, **3 of 13** in-app timings and **6 of 13** whole-process timings.

Ibex beat both peers on the shop page, which [previously trailed Bun](#read-only-methods-on-three-m6-minis). Its lead over Bun was small, four microseconds in the main run and two in the longer repeat. Ibex finished ahead on all three minis in both runs. The position feed improved and still trailed both peers on execution time.

The shop page converts prices to numbers, formats them and searches strings. The interpreter now recognizes short unsigned decimals with two fractional digits. It calls the existing native implementations of `toFixed`, `includes` and `indexOf` directly after checking which function the program selected. The position feed serializes many small numbers. The JSON writer now prints a single decimal place for positive nonintegers below 100 when that representation recovers the original number.

Higher V8-v7 scores are faster. The last column compares Ibex process CPU time with [the control build](https://github.com/expo/ibex/commit/d38d7e9130c4ec31c69ba79945a6bcdf9b8e5f4e) on fixed inputs. Negative changes mean less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,122 | 103,791 | 90,214 | +1.83% |
| DeltaBlue | 8,119 | 155,410 | 221,059 | −2.32% |
| Crypto | 31,547 | 168,954 | 121,353 | −1.52% |
| RayTrace | 28,802 | 352,901 | 245,306 | +0.68% |
| EarleyBoyer | 23,052 | 176,913 | 209,243 | −0.17% |
| RegExp | **48,871** | 44,729 | 28,821 | +0.05% |
| Splay | 26,713 | 71,565 | 48,748 | +1.89% |
| NavierStokes | **98,834** | 76,350 | 89,248 | −0.03% |
| Score | 24,012 | 119,273 | 105,999 | — |

### Application timings with short decimal conversions

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.137** | 9.901 | 27.811 | +0.03% |
| react-dom-ssr | 17 | 9 | 12 | 20.935 | 17.987 | 34.828 | −0.82% |
| edge-api-hono | **2** | 3 | 3 | **4.229** | 8.399 | 21.827 | +0.50% |
| graphql-engine | 21 | 14 | 14 | 25.789 | 24.819 | 38.6 | −0.10% |
| search-etl-minisearch | 25 | 15 | 19 | 27.305 | 20.539 | 39.268 | +1.62% |
| css-linter-postcss | 15 | 7 | 7 | 17.406 | 13.227 | 27.672 | −0.11% |
| prettier-format-js | 52 | 29 | 28 | 58.384 | 42.121 | 54.975 | +0.24% |
| async-sse-pipeline | 2.5 | 2 | 3 | **4.624** | 7.236 | 21.579 | +0.51% |
| protocols-msgpack-xml-csv | 29 | 13 | 15 | 31.604 | 19.835 | 35.711 | +0.65% |
| spatial-delaunay-rbush | 20 | 9 | 10 | 22.271 | 14.765 | 29.634 | −1.22% |
| exact3-shop-page | **0.154** | 0.158 | 0.231 | **4.174** | 8.022 | 21.982 | −6.72% |
| server-access-log | **0.326** | 0.338 | 0.539 | **6.369** | 10.1 | 25.938 | +0.97% |
| server-position-feed | 0.633 | 0.537 | 0.594 | **9.139** | 11.915 | 26.989 | −5.38% |

Each V8-v7 score is the median of nine complete runs per engine. We rotated the engines across three minis and three rounds. Each application time is the median of the three host results. Each mini took 48 samples per workload for the ten standalone apps and 36 for the remaining three. We retained all runs. The highest one-minute load averages observed during V8-v7 were 2.1 on D, 2.2 on E and 1.8 on F.

### Checking the shorter workloads

We repeated all three short applications with 72 samples per host, a different starting order and the same two warmups and eight timed iterations. Each cell gives the median execution times in milliseconds for Ibex JIT / Bun / Node.

| Application | 36 samples per host | 72 samples per host |
| --- | ---: | ---: |
| exact3-shop-page | 0.154 / 0.158 / 0.231 | 0.155 / 0.157 / 0.231 |
| server-access-log | 0.326 / 0.338 / 0.539 | 0.326 / 0.339 / 0.538 |
| server-position-feed | 0.633 / 0.537 / 0.594 | 0.634 / 0.539 / 0.603 |

### Comparing the two Ibex builds

We tried twelve variants across the three machines. The trials separated decimal parsing, method dispatch and JSON output. We selected the combination with the largest shop-page improvement in the last round, added regression tests and rebuilt on each mini. We repeated the comparison after the [classic script changes](https://github.com/expo/ibex/commit/4db24b0bbfe8fae9e03c456745d7faa0b4ab3643) and [RegExp optimizations](https://github.com/expo/ibex/commit/d38d7e9130c4ec31c69ba79945a6bcdf9b8e5f4e) landed. Both sides include those changes and use the same updated compiler. All three minis produced identical binaries for each build. The tables above use only this second comparison. The [parent of the landed commit](https://github.com/expo/ibex/commit/677cd9f2d6fd4ba2e8882f3c2edfd329c0476c0a) also contains a test reorganization and mobile measurement files. We verified that the engine sources match the ones we timed.

We paired the two Ibex builds on identical bytecode in 48 application rounds and eight fixed-work rounds per mini. We shuffled workloads and balanced which binary ran first. All 4,128 timed launches matched the expected output and fuel. We report the median change across paired rounds with a 95% bootstrap interval from 4,000 resamples. For totals we sum user and system CPU time across workloads before taking the ratio for each round.

| Measurement | Median change and 95% interval |
| --- | ---: |
| Shop page execution | −11.72% (−12.05% to −11.28%) |
| Position feed execution | −6.53% (−6.63% to −6.46%) |
| Access log execution | +1.21% (+0.98% to +1.36%) |
| Ten standalone applications, CPU | +0.13% (+0.08% to +0.17%) |
| All thirteen applications, CPU | −0.14% (−0.18% to −0.10%) |
| Eight fixed workloads, CPU | −0.22% (−0.41% to −0.05%) |

The largest CPU regressions were Splay (+1.89%), Richards (+1.83%) and MiniSearch (+1.62%). The ten standalone applications together used slightly more CPU. The gains on the shop page and position feed outweighed that increase across all thirteen applications. The access log slowed down and retained its lead over both peers.

In the first comparison on [8bfcf504](https://github.com/expo/ibex/commit/8bfcf50471146e9f4f53ddebb2a0587fa81b8770), Ibex won 2 of 8 V8-v7 scores, 3 of 13 in-app timings and 6 of 13 whole-process timings. The shop page took 0.152 / 0.158 / 0.231 ms in the original comparison and 0.150 / 0.155 / 0.229 ms in the longer repeat, in the same engine order as the short workload table. We kept both sets of results separate.

Correctness checks covered signed zero, malformed input, coercion side effects, replacement methods, rounding boundaries and adjacent floating-point values. The control JIT, new JIT, new interpreter, Bun and Node produced identical output on 4,080 generated rows across three seeds. The three Ibex configurations spent the same fuel.

Each mini passed 239 VM tests with JIT both normally and under GC stress, 190 without JIT, 137 SSA tests, ten end-to-end tests and Clippy. F also passed the conformance, library and Test262 core suites with JIT enabled and disabled, including conformance and library checks under GC stress. Linux x86-64 passed 241 VM tests with JIT, 190 without JIT, 870 SSA tests, 11 end-to-end tests and Clippy.

[Raw paired samples, peer measurements, trial summaries and hashes in arm64ShortDecimals](results-js-engines-m6-jit.json)

## Fuel refills and guarded writes on three M6 minis

[Ibex 14877c89](https://github.com/expo/ibex/commit/14877c89d6930f9de54d14b8377bc56e23dcece2) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 scores, **3 of 13** in-app timings and **6 of 13** whole-process timings.

Richards repeatedly calls a method on the current task. DeltaBlue copies a field between two objects chosen by methods. When an inlined call needed more fuel, the JIT recorded a failed guard if the interpreter refilled and completed the call. In a diagnostic run, each workload reached nine such exits at a single site and lost its compiled code. With the exit reason corrected, Richards passed through 1,026 refills at that site without losing its compiled entry.

The JIT can now execute a guarded write after an inlined call if a failed check lets the interpreter retry just the write. It can also call a zero-argument method after checking the live property and closure. A getter still runs at the original call site. The fuel correction alone showed little change on DeltaBlue. Combining it with guarded writes reduced CPU time by 7.21% in a separate trial.

Higher V8-v7 scores are faster. The last column compares Ibex process CPU time with [the control build](https://github.com/expo/ibex/commit/5eb574b200f1a3dc8ad7e34cb01dfa799cfe0480) on fixed inputs. Negative changes mean less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,871 | 103,682 | 90,062 | −13.12% |
| DeltaBlue | 8,979 | 155,906 | 223,565 | −7.85% |
| Crypto | 31,551 | 169,099 | 121,594 | +0.41% |
| RayTrace | 28,934 | 355,861 | 253,520 | −0.43% |
| EarleyBoyer | 23,081 | 176,401 | 209,128 | +0.18% |
| RegExp | **49,375** | 44,638 | 28,912 | −0.14% |
| Splay | 26,949 | 72,283 | 48,659 | −1.08% |
| NavierStokes | **100,764** | 76,350 | 89,396 | −0.05% |
| Score | 24,884 | 119,596 | 106,340 | — |

### Application timings with guarded writes

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.123** | 9.777 | 27.78 | −0.25% |
| react-dom-ssr | 17 | 9 | 12 | 20.852 | 17.769 | 34.913 | −0.37% |
| edge-api-hono | **2** | 3 | 3 | **4.207** | 8.219 | 21.879 | −0.48% |
| graphql-engine | 21 | 14 | 14 | 25.631 | 24.66 | 38.688 | −0.26% |
| search-etl-minisearch | 25 | 15 | 19 | 27.233 | 20.365 | 39.35 | −0.58% |
| css-linter-postcss | 15 | 7 | 7 | 17.401 | 13.09 | 27.849 | −0.51% |
| prettier-format-js | 52 | 29 | 28 | 58.03 | 41.766 | 54.856 | −0.25% |
| async-sse-pipeline | 2 | 2 | 3 | **4.64** | 7.045 | 21.541 | −0.12% |
| protocols-msgpack-xml-csv | 28.5 | 13 | 15 | 31.599 | 19.625 | 36.005 | −0.16% |
| spatial-delaunay-rbush | 20 | 9 | 10 | 21.957 | 14.632 | 29.551 | −1.50% |
| exact3-shop-page | **0.152** | 0.157 | 0.232 | **4.154** | 7.824 | 21.841 | −0.19% |
| server-access-log | **0.326** | 0.338 | 0.539 | **6.382** | 9.935 | 26.086 | +0.17% |
| server-position-feed | 0.626 | 0.539 | 0.598 | **9.03** | 11.68 | 26.726 | −0.74% |

We ran three rounds per engine per mini with rotating order. The scores are medians of nine runs. Application times are medians of three machine results. Each mini used 48 samples per standalone application and 36 per application in the table below. The repeat used 72 samples on each mini.

| Execution time in ms | Main run, Ibex / Bun / Node | Repeat, Ibex / Bun / Node |
| --- | ---: | ---: |
| exact3-shop-page | 0.152 / 0.157 / 0.232 | 0.153 / 0.157 / 0.231 |
| server-access-log | 0.326 / 0.338 / 0.539 | 0.326 / 0.337 / 0.533 |
| server-position-feed | 0.626 / 0.539 / 0.598 | 0.626 / 0.537 / 0.598 |

### Comparing Ibex builds across fuel refills

Each mini ran 48 paired rounds per application and eight per fixed workload. We randomized workload order and balanced which binary ran first. All 4,128 launches matched the expected output and exact fuel count. Each percentage is the median change across paired rounds. Totals compare sums within a round. The intervals use 4,000 bootstrap resamples of complete rounds.

| Process CPU time | Change and 95% interval |
| --- | ---: |
| Richards | −13.12% (−13.48% to −12.60%) |
| DeltaBlue | −7.85% (−9.04% to −7.71%) |
| Eight fixed workloads | −4.56% (−4.62% to −4.25%) |
| Ten standalone applications | −0.42% (−0.46% to −0.36%) |
| All thirteen applications | −0.40% (−0.44% to −0.36%) |

Crypto CPU time rose 0.41% and access-log execution time rose 0.41% in the main comparison. A separate run used 24 additional Crypto pairs and 200 additional access-log pairs on each mini. The same builds and inputs yielded +0.43% (+0.30% to +0.59%) for Crypto CPU time and +0.21% (+0.10% to +0.29%) for access-log execution time. All 1,344 additional launches matched the original outputs and fuel counts.

We ran a separate diagnostic with compact calls disabled. Crypto then recorded 32 compilations, matching the control. With compact calls enabled the new build recorded 31. Disabling compact calls did not consistently recover the lost time on the two quieter machines. The access log compiled no functions in either build. The cause of the small slowdowns remains open. We kept these diagnostic timings separate because mini E reached a one-minute load average of 26.21. During the earlier V8-v7 runs all three stayed below 2 at the recorded samples.

A regression test checked that fuel refills leave the compiled entry and guard history intact. Reinstating the old exit reason made the test fail. The two JIT builds, interpreter, Bun and Node produced identical output on 5,400 generated cases covering method replacement, getters, setters, exceptions and frozen objects. All three Ibex modes spent identical fuel.

Each mini passed 239 VM tests and 139 SSA tests with JIT, both normally and under GC stress, plus 190 VM tests without JIT and ten end-to-end tests. Mini F also passed the conformance, real-library and core Test262 suites in both execution modes. Linux x86-64 passed 241 VM tests with JIT, 190 without, 870 SSA tests and eleven end-to-end tests. Clippy passed on all four machines.

[Raw paired samples, peer measurements, trial summaries and hashes in arm64CallFuel](results-js-engines-m6-jit.json)

## Record construction and traversal on three M6 minis

[Ibex 761f0dc6](https://github.com/expo/ibex/commit/761f0dc67efaf927c21a17667a4a7b402cd72c55) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 scores, **3 of 13** in-app timings and **6 of 13** whole-process timings.

Splay repeatedly updates links on nodes with different field layouts. The JIT now consults the live write cache for those changes. RayTrace constructs records from arithmetic results. The JIT now passes the computed arguments directly to the existing constructor helper, which owns the new receiver and handles pauses.

EarleyBoyer compares linked records and builds new ones. Compiling just the type checks and calls still returned to the interpreter 4,429,096 times at one constructor in a diagnostic run. After we added construction and overflow writes, the same workload recorded zero exits there. The type test uses the interpreter's cache and yields to dispatch before any user hook can run.

Higher V8-v7 scores are faster. The last column in both tables compares Ibex process CPU time with [the control build](https://github.com/expo/ibex/commit/3750a3827cdaa273a95c49cb3191da4e17aa4f70) on fixed inputs. Negative changes mean less CPU time. These percentages measure the fixed workloads separately from the timed V8-v7 scores.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,902 | 103,460 | 89,992 | +0.73% |
| DeltaBlue | 8,886 | 155,252 | 231,367 | −2.67% |
| Crypto | 31,621 | 168,675 | 121,278 | −0.64% |
| RayTrace | 29,644 | 350,311 | 247,600 | −3.50% |
| EarleyBoyer | 22,913 | 176,234 | 206,057 | −4.48% |
| RegExp | **49,011** | 44,365 | 28,821 | −0.23% |
| Splay | 26,525 | 71,592 | 48,414 | −6.00% |
| NavierStokes | **103,924** | 76,426 | 88,892 | −3.23% |
| Score | 25,063 | 119,573 | 106,013 | — |

### Application timings with record construction and traversal

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.162** | 9.805 | 27.925 | −0.069% |
| react-dom-ssr | 17 | 9 | 12 | 21.065 | 18.064 | 35.077 | +0.25% |
| edge-api-hono | **2** | 3 | 3 | **4.232** | 8.407 | 21.895 | −0.52% |
| graphql-engine | 21 | 14 | 14 | 25.717 | 24.871 | 38.754 | −0.026% |
| search-etl-minisearch | 25 | 15 | 19 | 27.165 | 20.57 | 39.143 | −0.15% |
| css-linter-postcss | 15 | 7 | 7 | 17.254 | 13.179 | 27.425 | −1.06% |
| prettier-format-js | 52 | 30 | 28 | 58.216 | 41.995 | 54.641 | −0.050% |
| async-sse-pipeline | 3 | 2 | 2 | **4.661** | 7.081 | 21.266 | 0.00% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.631 | 19.712 | 35.88 | −0.053% |
| spatial-delaunay-rbush | 20 | 9 | 10 | 22.083 | 14.586 | 29.892 | +0.32% |
| exact3-shop-page | **0.154** | 0.158 | 0.232 | **4.199** | 7.875 | 22.21 | +0.34% |
| server-access-log | **0.324** | 0.338 | 0.536 | **6.368** | 9.972 | 25.964 | −0.35% |
| server-position-feed | 0.624 | 0.535 | 0.604 | **9.05** | 11.721 | 26.711 | −0.22% |

We ran three rounds per engine per mini with rotating order. Scores are medians of nine runs. Application times are medians of three machine results. Each mini used 48 samples per standalone application and 36 per application in the table below. To check the smaller margins, we repeated the three applications with 72 samples per mini and varied engine order across machines.

| Execution time in ms | Main run, Ibex / Bun / Node | Repeat, Ibex / Bun / Node |
| --- | ---: | ---: |
| exact3-shop-page | 0.154 / 0.158 / 0.232 | 0.154 / 0.157 / 0.231 |
| server-access-log | 0.324 / 0.338 / 0.536 | 0.323 / 0.337 / 0.534 |
| server-position-feed | 0.624 / 0.535 / 0.604 | 0.624 / 0.534 / 0.599 |

The shop page led Bun by 0.004 ms in the main comparison and 0.003 ms in the repeat. The access log also held its lead. The position feed finished sooner in a fresh Ibex process but took longer to execute than either peer.

### Comparing Ibex builds on record construction and traversal

Each mini ran 48 paired rounds per application and eight per fixed workload. We randomized workload order and balanced which binary ran first. All 4,128 launches matched the expected output and exact fuel count. Each percentage is the median change across paired rounds. Totals compare sums within a round. The intervals use 4,000 bootstrap resamples of complete rounds.

| Process CPU time | Change and 95% interval |
| --- | ---: |
| Splay | −6.00% (−6.48% to −5.65%) |
| EarleyBoyer | −4.48% (−4.73% to −4.37%) |
| RayTrace | −3.50% (−3.90% to −3.01%) |
| Richards | +0.73% (+0.30% to +1.30%) |
| Eight fixed workloads | −2.60% (−2.72% to −2.47%) |
| CSS linter | −1.06% (−1.20% to −0.91%) |
| Shop page | +0.34% (+0.066% to +0.82%) |
| React DOM server rendering | +0.25% (+0.12% to +0.42%) |
| Spatial queries | +0.32% (+0.097% to +0.53%) |
| Ten standalone applications | −0.090% (−0.14% to −0.030%) |
| All thirteen applications | −0.075% (−0.14% to −0.048%) |

The eight fixed workloads together used 2.60% less CPU time, though Richards took 0.73% more. The application total moved by less than a tenth of a percent. CPU time rose by 0.34% on the shop page, 0.25% on React DOM server rendering and 0.32% on spatial queries. The CSS linter improved by 1.06%.

Inside the application, the shop page took 0.67% longer than the control. The access log and position feed used 0.61% and 0.28% less time. The ten standalone applications report whole milliseconds, so their in-app times cannot resolve most of the small changes visible in CPU time.

A broader trial allowed string literals in unrelated functions. The CSS linter went from four compiled entries in the control to nine. We tried two ways to restrict the change to constructors. In 30 balanced rounds on mini D, checking after inlining reduced the linter to six compilations and changed its CPU result from +1.49% to −0.89% relative to the control. Checking later during code generation on F reduced the count to six and left CPU time up 0.30%. We chose the earlier check and reran the full comparison on all three minis.

The broader trial included an engine comparison where E recorded a one-minute load average of 71.84. We measured the final build separately. On the first attempt with the final build, the load exceeded 12 on E and F during V8-v7, after their paired runs had finished. The peak one-minute loads were 63.41 on E and 66.60 on F. We repeated the complete engine comparison on each affected mini once its load fell below four. The highest one-minute load recorded at the end of any V8-v7 run in the table was 4.29. The raw data keeps the excluded runs separately.

Tests compared each pause and the final output with the interpreter. They covered constructor replacement, an explicit object return, a throwing `Symbol.hasInstance` hook, setters, frozen objects and overflow writes. Both JIT builds, the interpreter, Bun and Node produced identical output on 5,400 generated cases. All three Ibex modes spent identical fuel.

Each mini passed 239 VM tests and 142 SSA tests with JIT, both normally and under GC stress, plus 190 VM tests without JIT and ten end-to-end tests. With and without JIT, F passed 83 conformance cases, five real-library tests and 107 core Test262 cases. The conformance and real-library tests also passed under GC stress. Linux x86-64 passed 241 VM tests with JIT, 190 without, 870 SSA tests and eleven end-to-end tests. Clippy passed on all four machines.

[Raw paired samples, peer measurements, trial summaries and hashes in arm64RecordCalls](results-js-engines-m6-jit.json)

## ARM64 register saves and pointer expansion on three M6 minis

[Ibex 07919623](https://github.com/expo/ibex/commit/0791962325c7fdd2d8a50b66e3d35370ecd22bec) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 scores, **3 of 13** application execution times and **6 of 13** whole-process timings.

Short calls used to save and restore five extra pairs of registers even when the compiled function used none of them. The JIT now saves each of those pairs only if the function uses a register in it. All exits restore the same pairs in reverse order. When the function uses none of those pairs, each call saves ten instructions and 80 bytes of stack space. Object and string reads now share one sequence that expands a 32-bit slot into a 64-bit value.

Higher V8-v7 scores are faster. The last column in each table compares Ibex process CPU time with [the control build](https://github.com/expo/ibex/commit/d3bbbace4798b978605120536fc8b63d5bd81d12) using fixed inputs. Negative changes mean less CPU time. We measured the fixed workloads separately from the timed V8-v7 scores.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,959 | 103,742 | 90,190 | −0.70% |
| DeltaBlue | 8,952 | 154,855 | 226,190 | −1.22% |
| Crypto | 31,475 | 169,025 | 121,249 | +0.063% |
| RayTrace | 29,940 | 355,343 | 246,712 | −1.07% |
| EarleyBoyer | 23,044 | 177,454 | 214,202 | −2.72% |
| RegExp | **49,235** | 45,049 | 29,060 | +0.28% |
| Splay | 26,468 | 71,248 | 48,748 | +0.35% |
| NavierStokes | **106,297** | 76,426 | 89,396 | −0.15% |
| Score | 25,162 | 119,566 | 106,645 | — |

### Application timings with selective register saves

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.224** | 9.917 | 27.864 | +0.41% |
| react-dom-ssr | 17 | 9 | 12 | 20.999 | 18.088 | 34.72 | −0.12% |
| edge-api-hono | **2** | 3 | 3 | **4.184** | 8.419 | 22 | +0.025% |
| graphql-engine | 21 | 14 | 14 | 25.712 | 24.85 | 38.552 | −0.004% |
| search-etl-minisearch | 25 | 15 | 19 | 27.068 | 20.612 | 39.099 | −0.32% |
| css-linter-postcss | 15 | 7 | 7 | 17.26 | 13.267 | 27.74 | −0.066% |
| prettier-format-js | 52 | 30 | 28 | 58.104 | 42.1 | 54.819 | −0.23% |
| async-sse-pipeline | 3 | 2 | 3 | **4.628** | 7.247 | 21.512 | −0.045% |
| protocols-msgpack-xml-csv | 28.5 | 13 | 15 | 31.682 | 19.882 | 36.021 | +0.34% |
| spatial-delaunay-rbush | 20 | 9 | 10.5 | 21.917 | 14.848 | 30.259 | −1.03% |
| exact3-shop-page | **0.155** | 0.159 | 0.233 | **4.13** | 8.11 | 22.601 | −0.51% |
| server-access-log | **0.323** | 0.339 | 0.535 | **6.31** | 10.145 | 26.443 | −0.21% |
| server-position-feed | 0.627 | 0.538 | 0.603 | **9.042** | 11.957 | 27.139 | +0.60% |

V8-v7 scores are medians of nine runs per engine, three per mini with rotating engine order. Application times are medians of three machine results. Each mini used 48 samples per standalone application and 36 for each of the three applications below. We repeated those three with 72 samples per mini, varying engine order across machines.

| Execution time in ms | Main run, Ibex / Bun / Node | Repeat, Ibex / Bun / Node |
| --- | ---: | ---: |
| exact3-shop-page | 0.155 / 0.159 / 0.233 | 0.155 / 0.157 / 0.232 |
| server-access-log | 0.323 / 0.339 / 0.535 | 0.324 / 0.338 / 0.535 |
| server-position-feed | 0.627 / 0.538 / 0.603 | 0.630 / 0.538 / 0.602 |

The shop page beat Bun by 0.004 ms in the main comparison and 0.002 ms in the repeat. The access log beat both peers in both runs. The position feed finished sooner in a fresh Ibex process but took longer to execute than either peer.

### Comparing Ibex builds with selective register saves

Each mini ran 48 paired rounds per application and eight per fixed workload. We randomized workload order and balanced which binary ran first. All 4,128 launches matched the expected output and exact fuel count. Each percentage is the median change across paired rounds. Totals compare sums within a round. The 95% intervals use 4,000 bootstrap resamples of complete rounds.

| Process CPU time | Change and 95% interval |
| --- | ---: |
| EarleyBoyer | −2.72% (−2.92% to −2.59%) |
| DeltaBlue | −1.22% (−1.48% to −1.02%) |
| RayTrace | −1.07% (−1.31% to −0.86%) |
| Richards | −0.70% (−1.09% to −0.46%) |
| Splay | +0.35% (+0.010% to +0.65%) |
| Eight fixed workloads | −1.19% (−1.37% to −1.07%) |
| Ten standalone applications | −0.19% (−0.22% to −0.12%) |
| All 13 applications | −0.17% (−0.21% to −0.098%) |

EarleyBoyer, DeltaBlue, RayTrace and Richards used less CPU time on all three minis. Splay was 0.35% slower overall. The largest application CPU gain was on the spatial index (1.03%). Position feed, React TSX and the protocol parser used 0.60%, 0.41% and 0.34% more CPU time, respectively.

In-app execution time for the position feed rose 0.71% (95% interval from 0.52% to 0.84%). The shop page improved by 0.56%. In a separate trace on D, neither build compiled a function for the feed, shop page or React TSX. We cannot attribute the timing shifts on those inputs to the new instruction sequences. The standalone application clocks report integer milliseconds, which can hide small changes.

In an earlier comparison on all three minis we isolated the pointer change by keeping the smaller register saves in both builds. That change alone reduced CPU time on EarleyBoyer by 1.21% and on DeltaBlue by 0.69%. It cost 0.615% on Richards and 0.63% on Splay. Across all eight workloads the change was −0.25% (−0.45% to −0.073%). We also tried combining successive interpreter reads, folding null checks and writing small integers directly. The gains varied by workload, so those experiments stayed out of this build.

All 5,400 generated cases produced identical results in Bun, Node, the Ibex interpreter and both JIT builds. The Ibex runs agreed on fuel. The cases exercised floating-point values live across loops, nested calls, mixed slot types and throwing accessors. A separate test checks machine instructions for all 2,048 register masks.

Each mini passed 240 VM tests and 143 SSA tests with JIT, both normally and under GC stress, plus 191 VM tests without JIT and ten end-to-end tests. With and without JIT, F passed 83 conformance cases, five real-library tests and 107 core Test262 cases. The conformance and real-library tests also passed under GC stress. Linux x86-64 passed 241 VM tests with JIT, 191 without, 871 SSA tests and eleven end-to-end tests. Clippy passed on all four machines.

[Raw paired samples, peer measurements, trial summaries and hashes in arm64FrameSaves](results-js-engines-m6-jit.json)

## Compact JSON output on three M6 minis

[Ibex f86643e4](https://github.com/expo/ibex/commit/f86643e49e589131b544ae617ab29a461d31df52) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 scores, **3 of 13** application execution times and **6 of 13** whole-process timings.

The position feed now beats Node on every mini, both in the main comparison and in a longer repeat. The median execution time was **0.597 ms for Ibex**, **0.623 ms for Node** and **0.545 ms for Bun** in both runs. Ibex needs to cut another 0.052 ms to match Bun. Including startup and loading precompiled bytecode, Ibex finished the process in 8.681 ms, ahead of both peers.

The position feed serializes 4,717 records across twelve responses totaling 656,606 bytes. Large strings take ownership of the writer’s buffer. With the previous code, the next call started with 2 KiB and repeatedly copied the growing output. The writer now remembers the buffer capacity, up to 64 KiB, and reserves that much for the next call. The previous string retains its bytes. The writer also compares short ancestor chains directly, formats nonnegative one- and two-digit integers without a temporary buffer and selects a cached number pair before copying the text.

Higher V8-v7 scores are faster. The last column in both tables compares Ibex process CPU time with [the control build](https://github.com/expo/ibex/commit/dabf2d3a6f0c9c260b8433f7ee86bf358b5248a7) using fixed inputs. Negative changes mean less CPU time. We measured the fixed workloads separately from the timed V8-v7 scores.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,934 | 103,587 | 90,232 | −0.24% |
| DeltaBlue | 8,972 | 154,399 | 224,847 | +0.56% |
| Crypto | 31,546 | 168,543 | 120,919 | +0.43% |
| RayTrace | 29,970 | 349,645 | 247,896 | +0.13% |
| EarleyBoyer | 23,030 | 176,536 | 213,600 | +0.044% |
| RegExp | **49,102** | 44,912 | 28,969 | −0.44% |
| Splay | 26,656 | 71,038 | 48,666 | +0.25% |
| NavierStokes | **105,259** | 76,350 | 86,369 | +0.23% |
| Score | 25,053 | 118,840 | 105,958 | — |

### Application timings with the compact JSON writer

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.105** | 9.825 | 28.146 | −0.32% |
| react-dom-ssr | 17 | 9 | 12 | 21.106 | 18.004 | 35.068 | −0.045% |
| edge-api-hono | **2** | 3 | 3 | **4.214** | 8.285 | 22.162 | −0.062% |
| graphql-engine | 21 | 14 | 14 | 25.873 | 24.917 | 38.905 | +0.16% |
| search-etl-minisearch | 25 | 15 | 19 | 27.198 | 20.479 | 39.389 | +0.028% |
| css-linter-postcss | 15 | 7 | 7 | 17.4 | 13.198 | 28.133 | −0.12% |
| prettier-format-js | 52 | 30 | 28 | 58.406 | 41.978 | 54.554 | −0.065% |
| async-sse-pipeline | 3 | 2 | 3 | **4.638** | 7.025 | 21.603 | −0.011% |
| protocols-msgpack-xml-csv | 29 | 13 | 15 | 32.17 | 20.297 | 36.56 | −0.053% |
| spatial-delaunay-rbush | 20 | 9 | 11 | 22.119 | 14.734 | 30.474 | +0.10% |
| exact3-shop-page | **0.158** | 0.163 | 0.234 | **4.063** | 7.925 | 22.623 | −0.072% |
| server-access-log | **0.329** | 0.337 | 0.532 | **6.305** | 9.947 | 26.402 | +0.097% |
| server-position-feed | 0.597 | 0.545 | 0.623 | **8.681** | 11.835 | 27.578 | −4.92% |

V8-v7 scores are medians of nine runs per engine, three per mini with rotating engine order. Application times are medians of three machine results. Each mini used 48 samples per standalone application and 36 for each of the three applications below. We repeated those three with 72 samples per mini, varying engine order across machines.

| Execution time in ms | Main run, Ibex / Bun / Node | Repeat, Ibex / Bun / Node |
| --- | ---: | ---: |
| exact3-shop-page | 0.158 / 0.163 / 0.234 | 0.157 / 0.159 / 0.234 |
| server-access-log | 0.329 / 0.337 / 0.532 | 0.329 / 0.338 / 0.535 |
| server-position-feed | 0.597 / 0.545 / 0.623 | 0.597 / 0.545 / 0.623 |

### Measuring the JSON changes

Each mini ran 48 paired rounds per application and eight per fixed workload. We randomized workload order and balanced which binary ran first. All 4,128 launches matched the expected output and exact fuel count. Each percentage is the median change across paired rounds. Totals compare sums within a round. The 95% intervals use 4,000 bootstrap resamples of complete rounds.

| Measurement | Change and 95% interval |
| --- | ---: |
| Position feed execution | −6.08% (−6.18% to −6.01%) |
| Shop page execution | −0.069% (−0.41% to +0.36%) |
| Access log execution | +0.061% (−0.13% to +0.25%) |
| Position feed CPU | −4.92% (−5.12% to −4.74%) |
| Ten standalone applications CPU | −0.027% (−0.075% to +0.003%) |
| All 13 applications CPU | −0.20% (−0.24% to −0.17%) |
| Eight fixed workloads CPU | +0.22% (−0.024% to +0.37%) |

The position feed improved on all three minis. The other twelve applications showed smaller CPU changes, including 0.32% less CPU time on React TSX and 0.16% more on GraphQL. Standalone applications use integer-millisecond clocks for execution times, so their medians can hide small changes.

The eight fixed workloads together had a 95% interval spanning zero. DeltaBlue, Crypto and NavierStokes used 0.56%, 0.43% and 0.23% more CPU time, respectively. RegExp used 0.44% less. The V8-v7 source has no direct call to `JSON.stringify`. The timing shifts alone do not identify their cause.

We timed serialization separately using the same batches of records built before the timer started. The control took 0.266 ms and the new writer took 0.230 ms per set of twelve responses. Across 36 paired rounds of 300 iterations after twelve warmups, the median change was −13.38% (−13.64% to −13.09%).

An additional interpreter change sped up arrays built from numeric fields. In 72 paired rounds of the unmodified applications, that version cut position-feed time by 7.18% against the control, compared with 6.27% for the JSON change alone. The extra code increased CPU time across the ten standalone apps by 0.17% relative to the JSON version. We left it out.

All 5,400 generated cases agreed across Bun, Node, the Ibex interpreter and both JIT builds. We compared short strings directly and checked lengths and two checksums for longer outputs. The cases included shared children, cycles, nested calls, throwing getters, escapes and numeric boundaries. The Ibex runs agreed on fuel.

Each mini passed 242 VM tests and 143 SSA tests with JIT, both normally and under GC stress, plus 193 VM tests without JIT and ten end-to-end tests. With and without JIT, F passed 83 conformance cases, five real-library tests and 107 core Test262 cases. The conformance and real-library tests also passed under GC stress. Linux x86-64 passed 243 VM tests with JIT, 193 without, 871 SSA tests and eleven end-to-end tests. Clippy passed on all four machines.

[Paired samples, engine comparisons, serialization measurements and hashes in jsonPositionFeed](results-js-engines-m6-jit.json)

## Native string loops on three M6 minis

[Ibex 4a3c8add](https://github.com/expo/ibex/commit/4a3c8addabcffd309c145e784ba39d69c0a41fc8) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 scores, **4 of 13** application execution times and **6 of 13** whole-process timings.

The position feed took **0.538 ms** in Ibex, **0.547 ms** in Bun and **0.624 ms** in Node. Ibex finished ahead of both peers on all three minis in both the main comparison and the longer repeat. In the repeat, the shop page tied Bun at 0.157 ms.

The feed computes a hash by sampling characters from each JSON response. A cleanup handler elsewhere in the function kept the JIT from compiling it as a whole. The JIT now recognizes a counted loop that multiplies the running hash by an integer, adds a character code and wraps the result to 32 bits. The loop can run in the current interpreter frame. It checks the input string and both native methods on entry and returns to the interpreter if they change. It also leaves dispatch one tick to handle a fuel refill or pause.

Higher V8-v7 scores are faster. The last column in both tables compares Ibex process CPU time with [the control build](https://github.com/expo/ibex/commit/bbe110b756e6f63a9023dc479e18c2ec8ac3d047) using fixed inputs. Negative changes mean less CPU time. We measured the fixed workloads separately from the timed V8-v7 scores.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,980 | 103,647 | 90,182 | −0.76% |
| DeltaBlue | 8,979 | 156,157 | 226,249 | −0.014% |
| Crypto | 31,604 | 168,847 | 121,394 | −0.56% |
| RayTrace | 29,718 | 352,309 | 246,934 | +0.022% |
| EarleyBoyer | 22,977 | 176,230 | 211,226 | +0.057% |
| RegExp | **48,738** | 44,912 | 28,667 | +0.40% |
| Splay | 26,631 | 71,329 | 48,650 | −0.38% |
| NavierStokes | **106,254** | 76,350 | 89,337 | +0.25% |
| Score | 25,114 | 119,401 | 106,141 | — |

### Application timings with native string loops

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.246** | 10.086 | 28.306 | +0.052% |
| react-dom-ssr | 18 | 9 | 12 | 21.517 | 18.526 | 35.565 | +0.54% |
| edge-api-hono | **2** | 3 | 3 | **4.274** | 8.943 | 22.526 | −0.41% |
| graphql-engine | 22 | 14 | 14 | 26.098 | 24.925 | 39.087 | +0.031% |
| search-etl-minisearch | 25 | 15 | 19 | 27.379 | 20.875 | 39.991 | +0.23% |
| css-linter-postcss | 15 | 7 | 7 | 17.772 | 13.766 | 28.869 | +0.70% |
| prettier-format-js | 52.5 | 30 | 28 | 58.617 | 42.035 | 55.143 | +0.33% |
| async-sse-pipeline | 3 | 2 | 3 | **4.645** | 7.214 | 21.873 | −0.19% |
| protocols-msgpack-xml-csv | 29 | 13 | 15 | 31.912 | 20.205 | 36.362 | −0.078% |
| spatial-delaunay-rbush | 20 | 9 | 11 | 21.932 | 14.748 | 30.259 | −0.35% |
| exact3-shop-page | **0.156** | 0.158 | 0.232 | **4.072** | 7.87 | 22.23 | −0.26% |
| server-access-log | **0.33** | 0.339 | 0.526 | **6.288** | 10.022 | 26.569 | +0.18% |
| server-position-feed | **0.538** | 0.547 | 0.624 | **8.18** | 11.881 | 27.533 | −6.56% |

V8-v7 scores are medians of nine runs per engine, three per mini with rotating engine order. Application times are medians of three machine results. Each mini used 48 samples per standalone application and 36 for each of the three applications below. We repeated those three with 72 samples per mini, varying engine order across machines.

| Execution time in ms | Main run, Ibex / Bun / Node | Repeat, Ibex / Bun / Node |
| --- | ---: | ---: |
| exact3-shop-page | 0.156 / 0.158 / 0.232 | 0.157 / 0.157 / 0.233 |
| server-access-log | 0.330 / 0.339 / 0.526 | 0.329 / 0.338 / 0.532 |
| server-position-feed | 0.538 / 0.547 / 0.624 | 0.538 / 0.545 / 0.624 |

### Measuring the string loop

Each mini ran 48 paired rounds per application and eight per fixed workload. We randomized workload order and balanced which binary ran first. All 4,128 launches matched the expected output and exact fuel count. Each percentage is the median change across paired rounds. Totals compare sums within a round. The 95% intervals use 4,000 bootstrap resamples of complete rounds.

| Measurement | Change and 95% interval |
| --- | ---: |
| Position feed execution | −10.08% (−10.21% to −9.96%) |
| Shop page execution | +0.11% (−0.38% to +0.28%) |
| Access log execution | +0.36% (+0.16% to +0.63%) |
| Position feed CPU | −6.56% (−6.72% to −6.36%) |
| Ten standalone applications CPU | +0.16% (+0.12% to +0.21%) |
| All 13 applications CPU | −0.039% (−0.11% to +0.009%) |
| Eight fixed workloads CPU | −0.15% (−0.30% to +0.021%) |

The position feed improved by 10.05% on D and E and 10.13% on F. Total CPU intervals for all 13 applications and for the eight fixed workloads include zero. The ten standalone applications together used 0.16% more CPU time. PostCSS, React DOM and Prettier used 0.70%, 0.54% and 0.33% more CPU time. Access-log execution rose 0.36%. The standalone execution clocks report integer milliseconds, which can hide small differences.

Richards and Crypto used 0.76% and 0.56% less CPU time, respectively, and RegExp used 0.40% more. These are measurements of the whole build. The new string loop targets the hash in the position feed.

We compared three implementations on every mini using 32 rounds of the feed per machine. Each process warmed up twelve times and ran 300 measured iterations. The simple loop cut median time by 9.97%, processing four characters at a time saved 9.84%, and a strided iterator saved 9.69%. We kept the simple loop. The final build also preserves existing helper indices on each architecture.

All 5,400 generated cases agreed across Bun, Node, the Ibex interpreter and both JIT builds. Cases included two strides, signed overflow, long and short strings, two-byte characters, coercions, throwing getters and changed methods. All three Ibex runs used the same fuel on each input. The JIT tests also compare suspension and resumption with small fuel grants.

Each mini passed 242 VM tests and 145 SSA tests with JIT, both normally and under GC stress, plus 193 VM tests without JIT and ten end-to-end tests. With and without JIT, F passed 83 conformance cases, five real-library tests and 107 core Test262 cases. The conformance and real-library tests also passed under GC stress. Linux x86-64 passed 243 VM tests with JIT, 193 without, 873 SSA tests and eleven end-to-end tests. Clippy passed on all four machines.

[Paired samples, engine comparisons, prototype measurements and hashes in stringHashRegions](results-js-engines-m6-jit.json)

## Numeric field reads on three M6 minis

[Ibex f60f874b](https://github.com/expo/ibex/commit/f60f874bfc95be59577ebdb524cbe3562b4bc8c3) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 workloads, **4 of 13** application execution times and **6 of 13** whole-process timings.

RayTrace reads coordinates from several objects in a single calculation. The ARM64 JIT now reads a numeric field directly into a floating-point register when its only consumer needs a number. The JIT checks the slot tag and converts small integers or reads the boxed double. Other values resume JavaScript at the receiver's shape check. A write, call or fuel check prevents replay across it.

### V8-v7 scores with fused numeric fields

Higher scores are faster. Bold Ibex scores beat both peers. The last column in both tables compares Ibex CPU time against [main at 338f7a3f](https://github.com/expo/ibex/commit/338f7a3f480820d278f23bcba48dee48f1161d70) after the Map and Set merge. Negative changes mean less CPU time. The V8-v7 CPU comparison uses fixed iteration counts, separate from the timed scoring runs.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,941 | 103,724 | 90,077 | −0.36% |
| DeltaBlue | 9,012 | 156,290 | 226,910 | −0.068% |
| Crypto | 31,777 | 168,918 | 121,372 | −0.097% |
| RayTrace | 31,018 | 353,197 | 246,712 | −4.36% |
| EarleyBoyer | 23,083 | 177,197 | 206,431 | −0.094% |
| RegExp | **49,193** | 45,322 | 28,940 | +0.34% |
| Splay | 26,623 | 72,035 | 48,544 | −0.26% |
| NavierStokes | **106,996** | 76,350 | 89,396 | −0.28% |
| Score | 25,308 | 119,725 | 105,807 | — |

### Application timings with fused numeric fields

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 5 | 9 | **8.363** | 10.482 | 28.552 | −0.18% |
| react-dom-ssr | 18 | 9.5 | 12 | 21.511 | 19.019 | 35.809 | −0.14% |
| edge-api-hono | **2** | 3 | 3 | **4.342** | 8.994 | 22.543 | −0.061% |
| graphql-engine | 21 | 14 | 14 | 26.087 | 25.311 | 39.255 | +0.054% |
| search-etl-minisearch | 26 | 15 | 20 | 27.74 | 21.184 | 40.74 | −0.40% |
| css-linter-postcss | 15 | 7 | 7.5 | 17.742 | 14.071 | 29.007 | −0.69% |
| prettier-format-js | 52 | 30 | 28 | 58.364 | 42.347 | 54.822 | +0.057% |
| async-sse-pipeline | 3 | 2 | 3 | **4.65** | 7.315 | 21.935 | −0.16% |
| protocols-msgpack-xml-csv | 29 | 13 | 15 | 32.21 | 20.844 | 37.204 | +0.16% |
| spatial-delaunay-rbush | 20 | 9 | 11 | 22.076 | 15.081 | 30.608 | −0.30% |
| exact3-shop-page | **0.156** | 0.157 | 0.234 | **4.117** | 8.066 | 22.683 | +0.018% |
| server-access-log | **0.327** | 0.34 | 0.53 | **6.287** | 10.313 | 26.633 | −0.11% |
| server-position-feed | **0.545** | 0.551 | 0.627 | **8.179** | 12.084 | 27.52 | +0.27% |

Each V8-v7 score is the median of nine runs per engine, three per mini with rotating engine order. Application times are medians of the three machines' results. Each mini used 48 samples per standalone application and 36 for the three applications below. We repeated these three with 72 samples per mini, varying engine order across machines.

| Execution time in ms | Main run, Ibex / Bun / Node | Repeat, Ibex / Bun / Node |
| --- | ---: | ---: |
| exact3-shop-page | 0.156 / 0.157 / 0.234 | 0.156 / 0.155 / 0.233 |
| server-access-log | 0.327 / 0.340 / 0.530 | 0.326 / 0.337 / 0.528 |
| server-position-feed | 0.545 / 0.551 / 0.627 | 0.544 / 0.546 / 0.623 |

Ibex won the access log on all three minis in both runs. Ibex also won the position feed on D and E. Bun led on F. The shop page switched from a 0.001 ms Ibex lead to a 0.001 ms Bun lead in the repeat. Treat that result as a close call.

| Fastest execution, main run / repeat | D | E | F |
| --- | --- | --- | --- |
| exact3-shop-page | Bun / Bun | Ibex / Ibex | Ibex / Ibex |
| server-access-log | Ibex / Ibex | Ibex / Ibex | Ibex / Ibex |
| server-position-feed | Ibex / Ibex | Ibex / Ibex | Bun / Bun |

### Paired runs against main

Each mini ran eight paired rounds for the eight fixed workloads and 48 paired rounds for the 13 applications. We varied workload order and balanced which binary ran first. Mini E waited for load to fall before starting. The highest one-minute load sampled during pairing and the three-engine comparison was below four on each 12-core mini. All 4,128 timed processes matched the expected result and fuel count. Each group change compares the sum of CPU times within a round. The table shows median changes with 95% bootstrap intervals from 4,000 resamples of complete rounds.

| CPU time | Change from main (95% interval) |
| --- | ---: |
| RayTrace | −4.36% (−4.44% to −4.07%) |
| Eight fixed workloads | −0.79% (−0.92% to −0.69%) |
| Ten standalone applications | −0.080% (−0.13% to −0.015%) |
| All 13 applications | −0.084% (−0.12% to −0.013%) |

RayTrace used 4.22% less CPU on D, 4.47% less on E and 4.23% less on F. PostCSS and MiniSearch used 0.69% and 0.40% less CPU. RegExp used 0.34% more, and Prettier used 0.057% more. Position-feed execution took 0.31% longer in the paired comparison. The ten standalone applications report execution in whole milliseconds, which limits the changes their timers can resolve.

### Checks with the same binary

To isolate the effect of field reads, each mini also ran nine rounds of RayTrace with three settings on the same executable. We rotated the order so that each setting ran first, second and third equally often. The table compares the default with each alternative. All 81 measured processes consumed the same fuel and passed the workload's checks.

| Default ARM64 JIT compared with | RayTrace CPU change (95% interval) |
| --- | ---: |
| Separate reads and numeric checks | −3.74% (−4.29% to −3.48%) |
| Small integers first in every function | −0.96% (−1.33% to −0.45%) |

Each mini also ran 48 more paired rounds of all 13 applications with the same executable. The default changed total CPU time by −0.063% (−0.095% to +0.014%) compared with separate reads. The position feed changed by +0.088% (−0.099% to +0.29%) in execution time and PostCSS changed by −0.048% (−0.23% to +0.14%) in CPU time. In that same comparison the protocols application used 0.13% more CPU and the spatial workload used 0.35% less. Neither PostCSS nor the position feed showed a fused read in its compiler trace. The full build comparison includes effects outside the new instructions, such as code placement.

### Selection and correctness

On [the earlier main](https://github.com/expo/ibex/commit/2c96a31c56d6d6f1589121c4c71d3896a2df8451), we tried three ways to order the two numeric cases. The selected version uses the x86-64 rule. A single-block function or one that constructs an object checks for a boxed double first if it has at least three eligible reads. Other functions check for a small integer first. We confined the shorter address calculations to these reads. Each mini then tested the same build against the updated control.

All 5,400 generated cases agreed across Bun, Node, the Ibex interpreter and both JIT builds. The comparison checked the bit patterns of numeric results, treating all NaNs as equal. It covered negative zero, small-integer boundaries, subnormal numbers, infinities, changed fields, inherited values, throwing getters and coercions with side effects. Fuel matched across Ibex modes. The regression tests also checked resumption with small fuel grants.

Each mini passed 242 VM tests and 147 SSA tests with JIT, both normally and under GC stress, plus 193 VM tests without JIT and ten end-to-end tests. With and without JIT, F passed 83 conformance cases, five real-library tests and 107 core Test262 cases. The conformance and real-library tests also passed under GC stress. Linux x86-64 passed 243 VM tests with JIT, 193 without, 874 SSA tests and eleven end-to-end tests. Clippy passed on all four machines.

[Paired samples, engine comparisons, prototype measurements and hashes in arm64NumericFields](results-js-engines-m6-jit.json)

## Cached field selection on three M6 minis

[Ibex a150a26e](https://github.com/expo/ibex/commit/a150a26ec98a79312a490241860c59dadcf418c3) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 workloads, **4 of 13** applications by execution time and **6 of 13** whole-process timings.

### Why DeltaBlue changed

DeltaBlue repeatedly asks a constraint which of two variables it should read or write. On macOS ARM64, a JIT-enabled interpreter can answer a simple method like this from cached fields. The previous code checked only the first receiver shape at the comparison and at the chosen branch. It now checks up to four, using the same object header but looking up each field independently. Only the chosen branch reads a value. A miss or an accessor takes the ordinary call path.

In separate instrumented builds, the two DeltaBlue methods made 12,084,622 attempts per mini, including warmup. The cache handled 5,280,987 (43.70%) before the change and 12,082,174 (99.98%) after it. Output and fuel stayed identical. In six additional pairs per mini with the same executable, enabling the entire field selection optimization changed DeltaBlue CPU time by −5.76% (−5.88% to −5.43%) relative to `IBEX_JIT_NO_FIELD_CHOICE=1`.

### V8-v7 scores with cached field selection

Higher scores are faster. Bold Ibex scores beat both peers. The last column in both tables compares Ibex CPU time against [the control at 08348f7f](https://github.com/expo/ibex/commit/08348f7fc2c04c76fc527927e3b343a923b7ba66). Negative changes mean less CPU time. The V8-v7 CPU comparison uses fixed iteration counts, separate from the timed scoring runs.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,973 | 104,275 | 90,221 | −0.14% |
| DeltaBlue | 9,356 | 156,475 | 224,867 | −4.515% |
| Crypto | 31,758 | 168,901 | 121,309 | +0.097% |
| RayTrace | 30,932 | 354,677 | 251,300 | +0.23% |
| EarleyBoyer | 22,974 | 176,989 | 207,245 | +0.14% |
| RegExp | **49,102** | 44,638 | 28,878 | −0.43% |
| Splay | 26,550 | 72,562 | 48,813 | +0.57% |
| NavierStokes | **106,593** | 76,350 | 89,396 | −0.325% |
| Score | 25,394 | 119,866 | 107,549 | — |

### Application timings with cached field selection

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.157** | 9.589 | 27.736 | −0.043% |
| react-dom-ssr | 17 | 9 | 12 | 21.044 | 17.785 | 34.764 | +0.087% |
| edge-api-hono | **2** | 3 | 3 | **4.238** | 8.147 | 21.8 | +0.036% |
| graphql-engine | 21 | 14 | 14 | 25.656 | 24.521 | 38.667 | +0.024% |
| search-etl-minisearch | 25 | 15 | 19 | 27.239 | 20.222 | 39.324 | −0.18% |
| css-linter-postcss | 15 | 7 | 7 | 17.179 | 12.888 | 27.639 | −0.012% |
| prettier-format-js | 52 | 30 | 28 | 58.046 | 41.657 | 54.809 | −0.15% |
| async-sse-pipeline | 3 | 2 | 3 | **4.668** | 6.889 | 21.498 | +0.20% |
| protocols-msgpack-xml-csv | 29 | 13 | 15 | 31.649 | 19.5 | 35.77 | −0.14% |
| spatial-delaunay-rbush | 20 | 9 | 10 | 21.779 | 14.456 | 29.832 | −0.105% |
| exact3-shop-page | **0.153** | 0.157 | 0.233 | **4.166** | 7.802 | 22.393 | −0.052% |
| server-access-log | **0.325** | 0.338 | 0.532 | **6.385** | 9.785 | 26.013 | +0.41% |
| server-position-feed | **0.537** | 0.538 | 0.604 | **8.258** | 11.592 | 26.804 | −0.22% |

Each V8-v7 score is the median of nine runs per engine, three per mini with rotating engine order. Node's Splay score varied widely, ranging from 48,276 to 117,371. Ibex trailed in all nine runs.

Application times are medians of the three machines' results. Each mini used 48 samples per standalone application and 36 for the three applications below. We repeated these three with 72 samples per mini, varying engine order across machines.

| Execution time in ms | Main run, Ibex / Bun / Node | Repeat, Ibex / Bun / Node |
| --- | ---: | ---: |
| exact3-shop-page | 0.153 / 0.157 / 0.233 | 0.153 / 0.158 / 0.231 |
| server-access-log | 0.325 / 0.338 / 0.532 | 0.325 / 0.338 / 0.533 |
| server-position-feed | 0.537 / 0.538 / 0.604 | 0.538 / 0.533 / 0.597 |

Ibex beat both peers on the shop page and the access log on every mini in both runs. The position feed was too close to call. Ibex led Bun by 0.001 ms in the main comparison and trailed by 0.005 ms in the repeat. With the repeat medians, Ibex leads on three of the 13 applications.

### Paired runs against main

Each mini ran eight paired rounds for the eight fixed workloads and 48 paired rounds for the 13 applications. We varied workload order and balanced which binary ran first. All 4,128 timed processes matched the expected result and fuel count. Each group change compares the sum of CPU times within a round. The table shows median changes with 95% bootstrap intervals from 4,000 resamples of complete rounds.

| CPU time | Change from main (95% interval) |
| --- | ---: |
| DeltaBlue | −4.515% (−4.76% to −4.09%) |
| Eight fixed workloads | −1.01% (−1.13% to −0.895%) |
| Ten standalone applications | −0.081% (−0.12% to −0.034%) |
| All 13 applications | −0.068% (−0.11% to −0.016%) |

DeltaBlue used 4.35% less CPU on D, 4.06% less on E and 4.84% less on F. We measured increases in CPU time for Splay at +0.57%, EarleyBoyer at +0.14% and the access log at +0.41%. For the access log, execution time inside the application also increased by 0.42% (95% interval 0.23% to 0.60%). Splay and the access log used more CPU on all three minis.

### Selection and correctness

We tried dispatching adjacent property reads directly on D, a wider field lookup on E and a direct inlined closure check on F. The first change cost 0.62% more CPU on Richards. The last cost 9.56% more on the spatial application. We kept the wider lookup and tested three variations. Inlining the helper cut DeltaBlue CPU time by 5.69% but cost 1.45% on Richards. Sharing the receiver header improved both in the short test. All three machines then used that same executable for the full comparison.

All 5,400 generated cases agreed across Bun, Node, the Ibex interpreter and both JIT builds. The cases varied object layout, strict and loose equality, method replacement, inherited fields, holes from deleted properties, throwing getters and coercions with side effects. Fuel matched across Ibex modes. The regression test also checks different cache insertion orders and compares suspension points at multiple fuel budgets.

Each mini passed 242 VM tests and 147 SSA tests with JIT, both normally and under GC stress, plus 193 VM tests without JIT and ten end-to-end tests. With and without JIT, F passed 83 conformance cases, five real-library tests and 107 core Test262 cases. The conformance and real-library tests also passed under GC stress. Linux x86-64 passed 243 VM tests with JIT, 193 without, 874 SSA tests and eleven end-to-end tests. Clippy passed on all four machines.

[Paired samples, engine comparisons, prototype measurements and hashes in fieldChoiceCaches](results-js-engines-m6-jit.json)

## Array construction and iteration on three M6 minis

[Ibex 50499f33](https://github.com/expo/ibex/commit/50499f33bad083080547ad5fd3c6598aa075688c) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 workloads, **4 of 13** applications by execution time and **6 of 13** whole-process timings.

### What changed in the position feed

The feed walks an array of vehicles and builds a response containing a coordinate array for each visible vehicle. On macOS ARM64, the interpreter in a JIT build can now read consecutive numeric fields directly into a new array. When walking an array, it can read a present object element together with the length check and index increment. Both paths preserve register writes and resume ordinary dispatch at the first unhandled instruction. No bytecode or benchmark inputs changed.

In a separate build with counters, one position-feed process on D read **122,880** object elements this way and put **94,338** numbers into **47,169** fresh arrays, including warmup. The counters on E and F gave the same totals. Of the 47,170 fresh arrays immediately followed by a short named read on each machine, 47,169 received numbers through the new path. The shop page also used the combined iteration path for 4,320 object reads per process.

### V8-v7 scores with combined array dispatch

Higher scores are faster. Bold Ibex values beat both peers. The last column in both tables compares Ibex CPU time against [the control at 58439737](https://github.com/expo/ibex/commit/58439737d7485abfa41f80e005db172cc9bbc837). Negative changes mean less CPU time. The V8-v7 CPU comparison uses fixed iteration counts, separate from the timed scoring runs.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 5,998 | 103,625 | 89,875 | −0.76% |
| DeltaBlue | 9,415 | 155,503 | 226,659 | −0.38% |
| Crypto | 31,554 | 169,216 | 121,265 | +0.35% |
| RayTrace | 30,870 | 352,679 | 246,490 | +0.225% |
| EarleyBoyer | 23,014 | 177,548 | 210,650 | −0.68% |
| RegExp | **49,466** | 45,003 | 28,696 | −0.33% |
| Splay | 26,843 | 71,585 | 48,683 | −0.195% |
| NavierStokes | **106,254** | 76,350 | 89,396 | +0.028% |
| Score | 25,407 | 119,721 | 106,082 | — |

### Application timings with combined array dispatch

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.137** | 9.697 | 27.555 | +0.65% |
| react-dom-ssr | 18 | 9 | 12 | 21.627 | 18.353 | 35.292 | +0.52% |
| edge-api-hono | **2** | 3 | 3 | **4.206** | 8.254 | 21.745 | −0.12% |
| graphql-engine | 21 | 14 | 14 | 26.123 | 25.317 | 38.97 | −0.36% |
| search-etl-minisearch | 25 | 15 | 19 | 27.423 | 20.406 | 39.709 | +0.185% |
| css-linter-postcss | 15 | 7 | 7 | 17.478 | 13.141 | 27.779 | +0.40% |
| prettier-format-js | 52 | 30 | 28 | 58.519 | 42.059 | 54.811 | +0.47% |
| async-sse-pipeline | 3 | 2 | 2.5 | **4.607** | 7.005 | 21.572 | −0.22% |
| protocols-msgpack-xml-csv | 29 | 13 | 15 | 31.908 | 20.393 | 36.065 | −0.77% |
| spatial-delaunay-rbush | 20 | 9 | 11 | 21.842 | 14.65 | 30.03 | −0.25% |
| exact3-shop-page | **0.156** | 0.159 | 0.233 | **4.102** | 7.833 | 22.573 | −0.26% |
| server-access-log | **0.331** | 0.339 | 0.536 | **6.353** | 9.943 | 26.306 | +0.42% |
| server-position-feed | **0.528** | 0.545 | 0.619 | **7.991** | 11.739 | 27.274 | −2.055% |

Each V8-v7 score is the median of nine runs per engine, three per mini with rotating engine order. Application times are medians of the three machines' results. Each mini used 48 samples per standalone application and 36 for the three applications below. We repeated those three with 72 and 144 samples per mini. Each sample ran in a fresh process, with two warmup iterations followed by eight timed iterations. Engine order rotated between samples.

| Execution time in ms, Ibex / Bun / Node | 36 samples | 72 samples | 144 samples |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.156 / 0.159 / 0.233 | 0.156 / 0.157 / 0.233 | 0.156 / 0.164 / 0.233 |
| server-access-log | 0.331 / 0.339 / 0.536 | 0.331 / 0.337 / 0.533 | 0.332 / 0.335 / 0.531 |
| server-position-feed | 0.528 / 0.545 / 0.619 | 0.526 / 0.541 / 0.607 | 0.529 / 0.544 / 0.620 |

Position feed and access log beat both peers on every mini at 36, 72 and 144 samples. The shop page was less consistent. It tied Bun on E at 36 samples and lost on F at 72 (0.156 vs 0.152 ms). It won on all three minis at 144 samples.

The first peer comparison on E overlapped iOS Simulator activity. The one-minute load average reached 96.8. The paired comparison had already finished. We excluded all three engines' V8-v7 and application results from that comparison, including the 72-sample repeat, and reran them after load subsided. The V8-v7 rerun finished before a second load spike. We excluded all application results from that rerun and repeated the application comparison again after the machine was quiet. The 144-sample test and the three-way test both ran between spikes. The data file includes the excluded results.

### Paired runs against main

Each mini ran eight paired rounds for the eight fixed workloads and 48 paired rounds for the 13 applications. We varied workload order and balanced which binary ran first. All 4,128 timed processes matched the expected result and fuel count. Each group change compares the sum of CPU times within a round. The table shows median changes with 95% bootstrap intervals from 4,000 resamples of complete rounds.

| Measurement | Change from main (95% interval) |
| --- | ---: |
| Position feed, execution | −2.69% (−2.80% to −2.53%) |
| Position feed, CPU | −2.055% (−2.31% to −1.84%) |
| Eight fixed workloads, CPU | −0.335% (−0.59% to −0.17%) |
| Ten standalone applications, CPU | +0.044% (+0.018% to +0.078%) |
| All 13 applications, CPU | +0.004% (−0.038% to +0.041%) |

Position-feed execution time fell by 2.77% on D, 2.62% on E and 2.65% on F. In a separate three-way test, the numeric-field change alone moved execution time by −1.38% (−1.49% to −1.17%) and both changes together by −2.65% (−2.78% to −2.535%). Each mini ran 36 rounds with each binary in each position 12 times.

Total application CPU time was effectively unchanged. Protocol conversion and GraphQL used 0.77% and 0.36% less CPU. React TSX used 0.65% more, React DOM 0.52% more, Prettier 0.47% more, the access log 0.42% more, PostCSS 0.40% more and MiniSearch 0.19% more. On the fixed workloads, Richards and EarleyBoyer used 0.76% and 0.68% less CPU. Crypto used 0.35% more. None of the eight fixed workloads used the new helpers in the instrumented build. The timing differences there may reflect the layout of other dispatch handlers.

### Follow-up on the integrated build

We repeated the comparison after pulling [the subsequent VM, compiler and standalone changes at dcaf811a](https://github.com/expo/ibex/commit/dcaf811a50d4bfa96ff3408854e09a831a9e63fb). D and F built identical executables, regenerated the same V8-v7 bytecode and passed all 244 VM tests with JIT. Each ran three V8-v7 trials per engine, 48 samples per standalone application and 72 per additional application. The two-machine medians put Ibex ahead on 2 of 8 V8-v7 scores, 4 of 13 execution times and 6 of 13 whole-process timings. The position feed took 0.524 ms on each mini, against Bun at 0.544 and 0.543 ms and Node at 0.623 and 0.622 ms. The shop page tied Bun on F.

### Selection and correctness

Three initial experiments cost more time on their targets. Writing nested numeric arrays directly in the JSON object writer added 1.92% to position-feed execution time. Combining a null load with a branch added 4.04% to EarleyBoyer CPU time. Combining a zero comparison with a branch added 1.24% on Splay. We discarded those changes. The next round tested array iteration, numeric array construction and inlining the short ASCII field writer. We combined the two array changes and compared two ways to compile the iteration helper. Keeping the helper separate reduced fixed-workload CPU time by 0.41% in the short test on F. All three machines then used the same executable for the full comparison.

All 5,400 generated cases agreed across Bun, Node, the Ibex interpreter and both JIT builds. Cases included negative zero, nonfinite values, mixed arrays, holes, inherited indices, frozen objects, throwing getters and length changes during iteration. Counters showed that these cases exercised the combined iteration path and missed the numeric-field path. We added another 5,400 cases with a stable object layout, changes of field type and late getter replacements. Each mini recorded 11,135 numeric field reads in 3,575 arrays, and outputs matched on all engines. Fuel matched across Ibex modes. The regression test also checks partially populated arrays and resumption at multiple fuel budgets, both normally and under GC stress.

Each mini passed 243 VM tests and 147 SSA tests with JIT, both normally and under GC stress, plus 194 VM tests without JIT and ten end-to-end tests. With and without JIT, F passed 83 conformance cases, five real-library tests and 107 core Test262 cases. The conformance and real-library tests also passed under GC stress. Linux x86-64 passed 244 VM tests with JIT, 194 without, 874 SSA tests and eleven end-to-end tests. Clippy and the dispatch opcode length and label check passed on all four machines.

[Paired samples, engine comparisons, prototype measurements and hashes in arrayFieldDispatch](results-js-engines-m6-jit.json)

## Integer fields and method calls on three M6 minis

[Ibex 58284480](https://github.com/expo/ibex/commit/5828448098d48e429a86ffc5cac5e207ebc2b25e) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 scores, **4 of 13** application execution times and **6 of 13** whole-process timings.

Richards repeatedly tests and updates task state. The ARM64 JIT can now keep small integers in registers for bitwise operations and comparisons. A checked integer overwrite also avoids a call to the general value packer. When a function changes a field before returning a method result, it can now stay in compiled code for a method with one or two arguments. A getter or a failed method check resumes at the call so earlier writes happen once.

### Scores with integer fields and method calls

Higher V8-v7 scores are faster. Bold Ibex values beat both peers. The last column in both tables gives the median percentage change in Ibex CPU time against [the control at 7bc3de7e](https://github.com/expo/ibex/commit/7bc3de7ecbae7630a37d0e047fc5bc5af56aac70). Negative changes mean less CPU time. The V8-v7 CPU comparison uses fixed iteration counts, separate from the timed scoring runs.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 6,150 | 103,707 | 90,062 | −3.24% |
| DeltaBlue | 9,409 | 154,928 | 227,565 | −0.23% |
| Crypto | 31,437 | 168,105 | 121,419 | +0.82% |
| RayTrace | 30,827 | 355,639 | 246,638 | −0.27% |
| EarleyBoyer | 22,853 | 175,904 | 212,873 | −0.034% |
| RegExp | **49,375** | 44,547 | 28,821 | +0.15% |
| Splay | 26,941 | 70,926 | 48,577 | +0.14% |
| NavierStokes | **105,958** | 76,278 | 86,283 | −0.58% |
| Score | 25,464 | 118,990 | 105,621 | — |

### Application timings with integer fields and method calls

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.181** | 9.588 | 27.372 | +0.17% |
| react-dom-ssr | 17 | 9 | 12 | 20.963 | 17.622 | 34.134 | +0.27% |
| edge-api-hono | **2** | 3 | 3 | **4.123** | 8.075 | 21.487 | −0.40% |
| graphql-engine | 21 | 14 | 14 | 25.7 | 24.557 | 38.284 | +0.35% |
| search-etl-minisearch | 25 | 15 | 19 | 27.368 | 20.261 | 38.99 | +0.004% |
| css-linter-postcss | 15 | 7 | 7 | 17.351 | 12.939 | 27.449 | +0.21% |
| prettier-format-js | 52 | 29 | 28 | 58.404 | 41.607 | 54.406 | +0.19% |
| async-sse-pipeline | 2 | 2 | 2.5 | **4.67** | 6.985 | 21.117 | −0.25% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.485 | 19.476 | 35.666 | +0.050% |
| spatial-delaunay-rbush | 20 | 9 | 10.5 | 21.816 | 14.463 | 29.498 | +0.235% |
| exact3-shop-page | **0.155** | 0.158 | 0.232 | **4.158** | 7.767 | 21.892 | +0.086% |
| server-access-log | **0.327** | 0.339 | 0.536 | **6.371** | 9.88 | 25.929 | −0.048% |
| server-position-feed | **0.517** | 0.537 | 0.612 | **8.038** | 11.727 | 26.719 | −0.21% |

Each V8-v7 score is the median of nine trials per engine, three per mini with rotating engine order. Application times are medians across the three minis. Each mini ran 48 samples per standalone application, 36 for the remaining three and a second run with 72 for those three. Each sample on the latter three used a fresh process, two warmup iterations and eight timed iterations.

| Execution time in ms, Ibex / Bun / Node | 36 samples | 72 samples |
| --- | ---: | ---: |
| exact3-shop-page | 0.155 / 0.158 / 0.232 | 0.155 / 0.157 / 0.231 |
| server-access-log | 0.327 / 0.339 / 0.536 | 0.327 / 0.337 / 0.529 |
| server-position-feed | 0.517 / 0.537 / 0.612 | 0.518 / 0.536 / 0.612 |

All three applications in the repeat beat both peers on each mini at both sample counts. The async SSE application tied Bun at 2 ms and does not count as a win.

On E we observed iOS Simulator activity shortly after the final V8-v7 trial. The one-minute load average reached 81.3. We discarded the application comparison on E, including its repeat, and reran all engines. The highest one-minute load average sampled in the new application run was 3.8.

### Paired runs against the control

All 4,128 timed processes matched the expected result and fuel. Each mini ran 48 pairs for each application and eight for each fixed workload. We shuffled workloads and balanced which binary ran first. We summed process CPU times within each round and took the median of the relative changes. The intervals use 4,000 bootstrap resamples of complete rounds.

| Measurement | CPU change from the control (95% interval) |
| --- | ---: |
| Richards | −3.24% (−3.62% to −2.94%) |
| Crypto | +0.82% (+0.35% to +0.96%) |
| Eight fixed workloads | −0.55% (−0.71% to −0.44%) |
| Ten standalone applications | +0.14% (+0.10% to +0.17%) |
| All 13 applications | +0.12% (+0.071% to +0.17%) |

Richards used 3.72% less CPU on D, 3.38% less on E and 3.15% less on F. Crypto used 0.82% more CPU. The 13 applications together used 0.12% more in these pairs and 0.42% less in the follow-up below. We found no consistent change in total application CPU time.

### Which changes mattered

Each mini ran five configurations in rotating order for ten more Richards rounds and 30 rounds per application. The last three configurations use the same selected executable with one change disabled at a time. Percentages are relative to the control.

| Configuration | Richards CPU | All 13 applications, CPU |
| --- | ---: | ---: |
| All changes | −3.68% (−3.93% to −3.36%) | −0.42% (−0.48% to −0.36%) |
| Integer fields disabled | −0.63% (−0.96% to −0.23%) | −0.45% (−0.505% to −0.41%) |
| Direct integer stores disabled | −2.83% (−2.92% to −2.17%) | −0.45% (−0.51% to −0.395%) |
| Conditional method admission disabled | −3.43% (−3.72% to −3.11%) | −0.48% (−0.55% to −0.46%) |

Integer fields accounted for most of the Richards improvement. Against the optimized build in the same round, disabling integer fields cost 3.28% more CPU and disabling just the direct stores cost 0.86% more. Disabling conditional method updates changed CPU time by +0.20% (−0.032% to +0.62%), an interval that includes zero. The compiler trace on D showed 15 integer field loads and four integer field stores in the generated Richards code. Crypto had 18 such loads and no such stores.

We also tested broader direct calls, additional conditional return paths, six-argument calls, numeric addition after calls and an indexed write fallback. The broader direct calls added 4.94% to the spatial application’s CPU time in a short test. Six-argument calls and checked addition got past the first call in Crypto’s reduction loop but still left the loop on other operations. We discarded those prototypes.

### Correctness

Across 5,400 generated strict-mode cases, the interpreter, both Ibex JIT builds, Bun and Node produced identical output. Each Ibex mode used 26,484 fuel units per mini. Cases covered integer boundaries, negative zero, fractional values, changing field types, side effects during conversion, frozen objects, replaced methods and throwing getters. The first run omitted the strict directive. On each mini the three Ibex modes threw on 117 writes to frozen objects that both peers silently ignored. That difference predates the optimization. We kept the cases and reran all engines in explicit strict mode comparing exception types. The ARM64 regression tests also compare pause points and results with one-tick grants and an exhausted JIT root stack.

Each mini passed 149 SSA tests and 244 VM tests with JIT, both normally and under GC stress, plus 195 VM tests without JIT and ten end-to-end tests. F also passed 83 conformance cases, five real-library tests and 107 core Test262 cases with and without JIT. The conformance and real-library cases passed under GC stress too. Linux x86-64 passed 245 VM tests with JIT, 195 without, 874 SSA tests and eleven end-to-end tests. Clippy and the dispatch opcode length and label check passed on all four machines.

[Paired times, component tests, comparisons and hashes in arm64IntegerUpdates](results-js-engines-m6-jit.json)

## Iterator calls, comparisons and shared exits on three M6 minis

[Ibex eb557964](https://github.com/expo/ibex/commit/eb557964060c9e3c2f53f1907334ac9ff5f04429) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.0](https://nodejs.org/dist/v26.15.0/) on **2 of 8** V8-v7 scores, **4 of 13** application execution times and **6 of 13** whole-process timings.

In MiniSearch, the recursive search walks the keys of a Map, looks up the child, appends the key to a string and passes eight arguments to the next call. The control left compiled code 1,791 times at the same lookup. The new JIT checks the live method, uses the VM’s lookup and string helpers and stays compiled across the recursive call. In a separate trace on mini F, total exits across MiniSearch fell from 1,911 to 120. MiniSearch still took 23 ms in Ibex, 15 ms in Bun and 19 ms in Node.

### Scores with iterator calls

Higher V8-v7 scores are faster. Bold Ibex values beat both peers. The last column compares Ibex CPU time against [the control at 70847632](https://github.com/expo/ibex/commit/70847632f844ba8e5e66a477bbc9be9c14056f3b). Negative changes mean less CPU time. The V8-v7 CPU comparison uses fixed iteration counts, separate from the timed scoring runs.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 6,139 | 103,601 | 89,844 | +0.019% |
| DeltaBlue | 9,409 | 156,204 | 226,282 | +0.44% |
| Crypto | 31,542 | 169,316 | 121,422 | −0.165% |
| RayTrace | 31,376 | 354,529 | 247,156 | −1.66% |
| EarleyBoyer | 23,030 | 176,283 | 212,967 | −1.84% |
| RegExp | **49,053** | 45,049 | 28,878 | +0.34% |
| Splay | 26,892 | 72,845 | 48,528 | −1.975% |
| NavierStokes | **105,809** | 76,350 | 89,188 | +1.05% |
| Score | 25,562 | 119,680 | 106,403 | — |

### Application timings with iterator calls

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.123** | 9.826 | 27.443 | −0.093% |
| react-dom-ssr | 18 | 9 | 12 | 21.513 | 18.518 | 35.609 | −0.095% |
| edge-api-hono | **2** | 3 | 3 | **4.348** | 9.104 | 22.8 | +0.18% |
| graphql-engine | 21 | 14 | 14 | 25.983 | 25.035 | 38.795 | −0.16% |
| search-etl-minisearch | 23 | 15 | 19 | 24.785 | 20.552 | 39.179 | −9.47% |
| css-linter-postcss | 15 | 7 | 7 | 17.667 | 13.841 | 28.568 | −0.45% |
| prettier-format-js | 52 | 30 | 28 | 58.355 | 41.888 | 54.749 | −0.075% |
| async-sse-pipeline | 3 | 2 | 3 | **4.698** | 7.38 | 22.11 | +0.19% |
| protocols-msgpack-xml-csv | 29 | 13 | 15 | 31.984 | 20.604 | 36.431 | −0.058% |
| spatial-delaunay-rbush | 20 | 9 | 11 | 21.911 | 14.902 | 30.445 | −0.12% |
| exact3-shop-page | **0.155** | 0.156 | 0.232 | **4.109** | 8.016 | 22.632 | −0.052% |
| server-access-log | **0.331** | 0.337 | 0.527 | **6.363** | 10.079 | 26.337 | +0.19% |
| server-position-feed | **0.528** | 0.544 | 0.624 | **7.995** | 11.969 | 27.397 | +0.56% |

Each V8-v7 score is the median of nine trials per engine, three per mini with rotating engine order. Application times are medians across the three minis. Each mini ran 48 samples per standalone application, 36 for the remaining three and a second run with 72 for those three. Each sample on the latter three used a fresh process, two warmup iterations and eight timed iterations.

| Execution time in ms, Ibex / Bun / Node | 36 samples | 72 samples |
| --- | ---: | ---: |
| exact3-shop-page | 0.155 / 0.156 / 0.232 | 0.155 / 0.157 / 0.231 |
| server-access-log | 0.331 / 0.337 / 0.527 | 0.331 / 0.337 / 0.525 |
| server-position-feed | 0.528 / 0.544 / 0.624 | 0.527 / 0.543 / 0.617 |

Ibex led on all three medians in both runs. The shop page was close. Bun led on F at 36 samples, then Ibex led on all three minis at 72. On E, the one-minute load average reached 81.66 after V8-v7 finished. We excluded that application comparison and its repeat for every engine on E. The replacement runs peaked at 4.01. The JSON retains the excluded results separately.

### Matched runs

All 4,128 timed processes matched the expected output and fuel. Each mini ran 48 pairs for each application and eight for each fixed workload. We shuffled workloads and balanced which binary ran first. We summed process CPU times within each round and took the median of the relative changes. The 95% intervals use 4,000 bootstrap resamples of complete rounds.

| Measurement | Change from control (95% interval) |
| --- | ---: |
| MiniSearch CPU | −9.47% (−9.57% to −9.35%) |
| MiniSearch whole-process wall time | −9.13% (−9.30% to −8.99%) |
| All 13 applications, CPU | −1.19% (−1.22% to −1.15%) |
| RayTrace CPU | −1.66% (−2.14% to −1.37%) |
| EarleyBoyer CPU | −1.84% (−2.015% to −1.67%) |
| Splay CPU | −1.975% (−2.30% to −1.50%) |
| NavierStokes CPU | +1.05% (+0.58% to +1.68%) |
| Eight fixed workloads, CPU | −0.63% (−0.78% to −0.48%) |

MiniSearch used 9.54% less CPU on D, 9.43% less on E and 9.62% less on F. DeltaBlue used 0.44% more CPU, with an interval spanning zero. RegExp used 0.34% more. Position feed used 0.56% more (+0.41% to +0.88%). The position-feed difference fell to +0.022% (−0.25% to +0.37%) in a separate run. Neither build compiled any functions in its trace.

We repeated the comparison for another 16 rounds per mini, mixing in two configurations with individual optimizations disabled. The changes from control with both optimizations enabled were +0.90% (+0.61% to +1.49%) for NavierStokes, +0.17% (+0.088% to +0.39%) for RegExp and −1.88% (−2.28% to −1.66%) for Splay. The NavierStokes trace showed 22 exits and 79,680 bytes of hot code in each build.

With the JIT switched off on D and F, all 13 applications together changed by −0.008% (−0.068% to +0.069%) over 36 pairs per mini. In ten more pairs per mini without JIT, RegExp changed by +0.565% (+0.385% to +0.70%). Small differences between binaries can persist outside compiled JavaScript.

### Which changes mattered

A prototype that handled the lookup and string addition still exited at the recursive call. Counting those exits as guard failures retired the loop and increased MiniSearch CPU time by 46.57% on E. Keeping the loop installed removed that regression. The first prototype to handle the call itself used 9.31% less CPU on F. Compiling more iterator loops reduced the benefit, so we kept the existing selection rules.

To check the final build we ran four configurations in rotating order on each mini, 24 rounds per application and four rounds each for RayTrace and EarleyBoyer. The two rows below show the cost of disabling each optimization in the same binary. A positive number means the optimization saved CPU time.

| Disabled feature | MiniSearch | RayTrace | EarleyBoyer | All 13 applications |
| --- | ---: | ---: | ---: | ---: |
| Iterator calls, lookup and addition | +10.35% (+10.19% to +10.42%) | +0.18% (−0.48% to +0.35%) | −0.097% (−0.365% to +0.14%) | +1.07% (+1.02% to +1.20%) |
| General tagged equality and truth tests | −0.255% (−0.43% to −0.081%) | +2.25% (+1.97% to +3.05%) | +1.50% (+1.43% to +1.81%) | −0.030% (−0.077% to −0.007%) |

Disabling iterator calls cost 10.35% on MiniSearch. Disabling tagged comparisons cost 2.25% on RayTrace and 1.50% on EarleyBoyer, while saving 0.255% on MiniSearch.

The new comparison code checks for numbers before comparing raw bits. This preserves signed zero and NaN behavior. Different strings and BigInts still need content comparisons. A direct truth test uses the tag ordering for booleans, null, undefined and objects.

The ARM64 compiler now shares the return to the interpreter across exits. Each exit first restores its own live registers and supplies its bytecode position and reason. In 18 more pairs per mini with compiler statistics enabled, the median total size of cold code emitted for the applications went from 198,412 to 137,792 bytes. Hot code went from 123,536 to 125,472 bytes. Compiler-reported time changed by −0.20% (−0.49% to −0.013%).

### Correctness

Across 5,400 generated cases, the interpreter, both Ibex JIT builds, Bun and Node produced identical output. Each Ibex mode used 60,859 fuel units per mini. Cases included Map and Set lookups, replaced methods, getters, exceptions inside callbacks, object conversions, numeric boundaries, symbols, strings and BigInts. The new ARM64 regression tests require the compiler to emit the eight-argument call and compare output and fuel pauses against the interpreter. They include one-tick grants and an exhausted JIT root stack.

Each mini passed 151 SSA tests and 244 VM tests with JIT, both normally and under GC stress, plus 49 SSA tests with default features disabled, 195 VM tests without JIT and ten end-to-end tests. F also passed 83 conformance cases, five real-library tests and 107 core Test262 cases with and without JIT. The conformance and real-library cases passed under GC stress too. Linux x86-64 passed 245 VM tests with JIT, 195 without, 874 SSA tests and eleven end-to-end tests. Clippy and the dispatch opcode length and label check passed on all four machines.

[Paired times, component tests, comparisons and hashes in arm64IteratorCalls](results-js-engines-m6-jit.json)

## Shared ARM64 interpreter paths on three M6 minis

[Ibex 63d019bb](https://github.com/expo/ibex/commit/63d019bbdbf8301844f39fb5b720624634852aa2) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/v26.15.1/) on **2 of 8** V8-v7 scores, **4 of 13** application execution times and **6 of 13** whole-process timings.

The interpreter still runs cold functions and code that the JIT skips. On ARM64 macOS those functions can now use the same optimizations as an interpreter-only build. In React DOM, the interpreter can read four values from a closure together with NEON. In a separate instrumented run, it used that path for 2,039,236 of 2,619,469 slots read by grouped capture loads. In the timed pairs, median execution fell from 17 to 16 ms. The comparison with the other engines put Ibex at 16 ms, Bun at 9 ms and Node at 12 ms.

### V8-v7 scores with shared interpreter paths

Higher V8-v7 scores are faster. Bold Ibex values beat both peers. The last column compares Ibex CPU time against [0184e922](https://github.com/expo/ibex/commit/0184e922d8a850bde4717ec907c3f1bd385f625a). Negative values mean less CPU time. The V8-v7 CPU measurements use fixed iteration counts, separate from the timed scoring runs.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 6,164 | 103,513 | 90,133 | −1.01% |
| DeltaBlue | 9,316 | 155,595 | 228,808 | +0.75% |
| Crypto | 31,272 | 168,639 | 121,070 | +1.01% |
| RayTrace | 31,788 | 356,305 | 246,786 | −0.13% |
| EarleyBoyer | 23,293 | 176,990 | 213,143 | −1.06% |
| RegExp | **49,102** | 45,185 | 28,730 | +0.11% |
| Splay | 26,729 | 71,710 | 48,577 | −0.098% |
| NavierStokes | **104,814** | 76,350 | 89,188 | −1.05% |
| Score | 25,586 | 119,438 | 106,470 | — |

### Application timings with shared interpreter paths

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.283** | 9.831 | 27.928 | +0.21% |
| react-dom-ssr | 16 | 9 | 12 | 20.105 | 18.028 | 35.13 | −5.605% |
| edge-api-hono | **2** | 3 | 3 | **4.237** | 8.385 | 22.115 | −0.12% |
| graphql-engine | 21 | 14 | 14 | 25.448 | 24.851 | 38.889 | −1.58% |
| search-etl-minisearch | 22 | 15 | 19 | 24.506 | 20.492 | 39.37 | −1.67% |
| css-linter-postcss | 15 | 7 | 7 | 17.318 | 13.291 | 27.933 | −0.29% |
| prettier-format-js | 52 | 29 | 28 | 58.625 | 41.937 | 54.523 | −0.022% |
| async-sse-pipeline | 2.5 | 2 | 3 | **4.575** | 7.239 | 21.722 | −0.74% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.601 | 19.775 | 36.006 | +0.18% |
| spatial-delaunay-rbush | 20 | 9 | 10 | 21.7 | 14.816 | 30.055 | −0.455% |
| exact3-shop-page | **0.155** | 0.158 | 0.232 | **4.204** | 8.054 | 22.314 | −0.67% |
| server-access-log | **0.332** | 0.337 | 0.541 | **6.381** | 10.06 | 26.275 | +0.92% |
| server-position-feed | **0.527** | 0.539 | 0.614 | **8.07** | 11.889 | 26.954 | +0.77% |

Each V8-v7 score is the median of nine trials per engine, three per mini with rotating engine order. Application times are medians across the three minis. Each mini ran 48 samples per standalone application and 36 for the remaining three. We repeated those three at 72 samples per mini with different engine orders. Each sample for those applications used a fresh process, two warmup iterations and eight timed iterations.

| Execution time in ms, Ibex / Bun / Node | 36 samples | 72 samples |
| --- | ---: | ---: |
| exact3-shop-page | 0.155 / 0.158 / 0.232 | 0.154 / 0.158 / 0.232 |
| server-access-log | 0.332 / 0.337 / 0.541 | 0.332 / 0.338 / 0.535 |
| server-position-feed | 0.527 / 0.539 / 0.614 | 0.528 / 0.538 / 0.615 |

Ibex led on all three applications on each mini at both sample counts. The margins were small. At 72 samples, the shop page led Bun by 0.004 ms, access log by 0.006 ms and position feed by 0.010 ms.

### CPU cost and tradeoffs

Each mini ran 48 pairs per application and eight pairs per fixed workload. We shuffled workloads and balanced which binary ran first. All 4,128 processes produced the expected output and used the expected fuel. Each round compares summed process CPU times on the same machine and bytecode. The table gives median changes and 95% intervals from 4,000 bootstrap resamples of complete rounds.

| Measurement | Change from control (95% interval) |
| --- | ---: |
| React DOM CPU | −5.605% (−5.73% to −5.50%) |
| React DOM whole-process wall time | −5.29% (−5.50% to −5.06%) |
| MiniSearch CPU | −1.67% (−1.82% to −1.53%) |
| GraphQL CPU | −1.58% (−1.66% to −1.47%) |
| Access log CPU | +0.92% (+0.64% to +1.37%) |
| Position feed CPU | +0.77% (+0.58% to +0.95%) |
| All 13 applications, CPU | −0.90% (−0.93% to −0.87%) |
| Crypto CPU | +1.01% (+0.83% to +1.16%) |
| DeltaBlue CPU | +0.75% (+0.31% to +0.88%) |
| Eight fixed workloads, CPU | −0.19% (−0.37% to −0.006%) |

React DOM used 5.55% less CPU on D, 5.66% less on E and 5.57% less on F. Access log, position feed and native React TSX used more CPU. Crypto and DeltaBlue also regressed. Richards, EarleyBoyer and NavierStokes each used about 1% less CPU.

### Choosing the interpreter paths

In the first round, D tested NEON capture loads alone and reduced React DOM CPU time by 5.92%. E tested inline iterator steps and direct returns from two simple getters, saving 1.72% on MiniSearch. F tried sharing call-frame setup and used 0.12% more CPU across the applications. We also tried reading sixteen pointers together, looking up tags in a table and overlapping the last group of four. The overlapping group gave the largest saving of those three at 0.90% across the applications.

All three minis then ran the control and the two leading configurations together, rotating order over 24 rounds per application and three per fixed workload on each mini.

| Configuration | All 13 applications | Eight fixed workloads |
| --- | ---: | ---: |
| Captures, iterator steps and getters | −0.90% (−0.95% to −0.84%) | −0.10% (−0.44% to +0.076%) |
| All ARM64 interpreter paths | −0.89% (−0.92% to −0.81%) | −0.23% (−0.44% to −0.12%) |

The full set also groups consecutive moves, handles NaN checks with integer operations and expands packed object references directly. Its application result was close to the subset. We kept the existing set together because it also saved CPU time on the fixed workloads. The subset’s interval there included zero, and the intervals for the two configurations overlapped. Both builds used identical JavaScript bundles. All timing runs used uninstrumented binaries.

### Verification

In the instrumented build, MiniSearch advanced an iterator 413,080 times through the fast path. Two consecutive property reads (GET_BY_ID8) were the most frequent pair of interpreter handlers in Richards, RayTrace and Crypto. Across those three fixed workloads the pair appeared 96,736,237 times. The counts include transitions across calls and exits. They measure frequency only.

The previous run’s selected binary and this run’s control had the same SHA-256. All ten standalone JavaScript bundles matched the prior run. We staged them with Node 26.15.0 and used Node 26.15.1 for the comparisons and differential tests. The three minis independently built identical Ibex binaries.

Across 5,400 generated cases, the interpreter, both Ibex JIT builds, Bun and Node produced identical output. Each Ibex mode used 168,080 fuel units per mini. Cases included mutable captures, symbols, getters that change or throw, array holes and mutation during Map iteration. The regression test exercises both ends of the compact integer range in one four-slot group and preserves negative zero in the remaining slots.

Each mini passed 244 VM and 151 SSA tests with JIT, both normally and under GC stress, plus 195 VM tests without JIT, 49 SSA tests with default features disabled and ten end-to-end tests. F also passed 83 conformance cases, five real-library tests and 107 core Test262 cases with and without JIT. The conformance and real-library cases passed under GC stress too. Linux x86-64 passed 245 VM tests with JIT, 195 without, 874 SSA tests and eleven end-to-end tests. Clippy and the dispatch opcode length and label check passed on all four machines.

[Paired timings, engine comparisons, interpreter counts and hashes in arm64InterpreterPaths](results-js-engines-m6-jit.json)

## Compiled record methods on three M6 minis

[Ibex e09d1229](https://github.com/expo/ibex/commit/e09d1229af65a53c735a04a47c5678e74afbbf3d) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/v26.15.1/) on **2 of 8** V8-v7 scores, **4 of 13** application execution times and **6 of 13** whole-process timings.

The ARM64 JIT now compiles two kinds of functions it often skipped. The first updates several fields and returns a value. In Richards, different branches call different scheduler methods, so counting all the calls together overestimates the work on a single path. The second builds nested records from the results of calls on fields, as EarleyBoyer does when rewriting a list. Both use the existing compact calls and keep the original handling of pauses and exceptions.

### V8-v7 scores with compiled record methods

Higher scores are faster. Bold Ibex values beat both peers. The last column compares Ibex process CPU time against [98ef882a](https://github.com/expo/ibex/commit/98ef882ad7d47b41afb5df3e0a4c59b28dcb9420). Negative values mean less CPU time. The CPU measurements use fixed iteration counts, separate from the timed scoring runs.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 6,778 | 103,650 | 90,310 | −7.29% |
| DeltaBlue | 9,323 | 156,362 | 224,444 | −0.17% |
| Crypto | 31,237 | 168,891 | 121,356 | +0.11% |
| RayTrace | 31,534 | 354,455 | 248,192 | −0.035% |
| EarleyBoyer | 24,479 | 176,594 | 213,102 | −12.61% |
| RegExp | **49,558** | 44,458 | 28,912 | −0.43% |
| Splay | 26,737 | 70,824 | 48,479 | +0.515% |
| NavierStokes | **104,622** | 76,129 | 88,951 | −0.13% |
| Score | 26,035 | 118,925 | 106,674 | — |

### Application timings with compiled record methods

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.22** | 9.791 | 27.972 | +0.24% |
| react-dom-ssr | 16 | 9 | 12 | 20.077 | 17.848 | 34.857 | +0.38% |
| edge-api-hono | **2** | 3 | 3 | **4.222** | 8.215 | 21.903 | −0.31% |
| graphql-engine | 21 | 14 | 14 | 25.341 | 24.692 | 38.599 | −0.24% |
| search-etl-minisearch | 22 | 15 | 19 | 24.444 | 20.372 | 39.176 | −0.041% |
| css-linter-postcss | 15 | 7 | 7 | 17.139 | 13.091 | 27.382 | −0.27% |
| prettier-format-js | 52 | 29 | 28 | 58.642 | 41.845 | 54.598 | +0.032% |
| async-sse-pipeline | 3 | 2 | 3 | **4.578** | 7.091 | 21.486 | −0.044% |
| protocols-msgpack-xml-csv | 28 | 13 | 14.5 | 31.459 | 19.671 | 35.955 | −0.25% |
| spatial-delaunay-rbush | 20 | 9 | 10 | 21.663 | 14.598 | 29.561 | +0.038% |
| exact3-shop-page | **0.155** | 0.157 | 0.23 | **4.188** | 7.923 | 21.981 | +0.12% |
| server-access-log | **0.328** | 0.338 | 0.54 | **6.379** | 9.94 | 25.938 | −0.84% |
| server-position-feed | **0.525** | 0.538 | 0.613 | **8.124** | 11.741 | 26.616 | −0.22% |

Each score is the median of nine trials per engine, three per mini with rotating engine order. Application times are medians of the three machines' medians. Each mini ran 48 samples per standalone application and 36 per application in the table below. We repeated the latter with 72 samples per mini and changed engine order. Each of these samples ran in a fresh process with two warmup iterations and eight timed iterations.

| Execution time in ms, Ibex / Bun / Node | 36 samples | 72 samples |
| --- | ---: | ---: |
| exact3-shop-page | 0.155 / 0.157 / 0.230 | 0.154 / 0.157 / 0.232 |
| server-access-log | 0.328 / 0.338 / 0.540 | 0.328 / 0.338 / 0.535 |
| server-position-feed | 0.525 / 0.538 / 0.613 | 0.525 / 0.537 / 0.613 |

Ibex led on all three applications on every mini at both sample counts. The shop page was the closest. At 72 samples the median lead over Bun was 0.003 ms. We retained all V8-v7 runs, including a Node Splay score of 116,222 on F. Its other eight scores were between 48,332 and 48,764.

### CPU cost on the same input

Each mini ran 48 pairs per application and eight pairs per fixed workload. We shuffled workloads, balanced which binary ran first and checked output and fuel on all 4,128 timed launches. Both binaries ran the same bytecode. The table gives median changes and 95% intervals from 4,000 bootstrap resamples of complete rounds. Each total compares the sum of process CPU times within a round.

| Measurement | CPU change from control (95% interval) |
| --- | ---: |
| EarleyBoyer | −12.61% (−12.81% to −12.40%) |
| Richards | −7.29% (−7.54% to −6.85%) |
| DeltaBlue | −0.17% (−0.53% to +0.074%) |
| Splay | +0.515% (+0.25% to +0.75%) |
| Eight fixed workloads | −4.10% (−4.24% to −4.00%) |
| React DOM | +0.38% (+0.23% to +0.54%) |
| Access log | −0.84% (−1.02% to −0.59%) |
| All 13 applications | −0.048% (−0.080% to −0.012%) |

All three minis used less CPU time on EarleyBoyer and Richards. The total across applications barely changed. Splay and React DOM used slightly more CPU. The shop page used 0.66% more time inside the application.

### Isolating the changes

We ran four variants in rotating order, with 20 rounds per application and four per fixed workload on each mini. The table compares each variant with the selected build on D and F. We excluded both attempts on E from this table because the one-minute load reached 20.38 and 52.93. The JSON summarizes both excluded runs. All three minis contributed to the main paired and peer comparisons above, where the peak sampled load was 3.33.

| Variant | Richards CPU | EarleyBoyer CPU | DeltaBlue CPU |
| --- | ---: | ---: | ---: |
| Control | +7.47% | +14.61% | +0.125% |
| Disable returning updates | +10.75% | +0.21% | −0.018% |
| Disable nested constructors | +0.18% | +14.61% | −0.069% |

We also tested broader rules. Including methods with discarded results saved 7.05% on Richards but cost 2.26% on DeltaBlue. Allowing just one store cost 2.65% on DeltaBlue and 3.02% on the protocols application. Two interpreter experiments that combined adjacent property reads increased total application CPU time by 0.82% and 0.53%. We dropped those variants.

In a separate instrumented build on F, function 385 accounted for 388,427,010 interpreter handler entries in EarleyBoyer and function 56 for 99,612,001 in Richards. In separate runs with compilation logging, the selected build compiled five additional functions in each workload, including those two. Disabling nested constructors removed all five additions in EarleyBoyer. Disabling returning updates removed all five in Richards. Only one application, the protocols workload, gained a compiled function in those runs.

Frequency alone was a poor guide in DeltaBlue. Its function 92 accounted for 177,120,000 entries. Forcing it through the compiler left three method calls in its loop and took 2,111 ms of CPU against 1,701 ms in a single diagnostic comparison.

### Checks on compiled methods

The three minis independently built identical binaries. We applied the three changed SSA source files from e09d1229 to 98ef882a for the comparison. The selected executable grew by 16 bytes. The control matched the previous run's selected binary by SHA-256. We used Node 26.15.1 for staging and comparison. All ten standalone JavaScript bundles matched the prior run.

Across 5,400 generated cases, the interpreter, both Ibex JIT builds, Bun and Node produced identical output. All Ibex modes agreed on fuel. Cases included changing or throwing methods and getters, aliased fields, frozen records, prototype changes and lists of different lengths. Two ARM64 regression tests also compare pause points at several fuel budgets.

Each mini passed 245 VM tests and 153 SSA tests with JIT, both normally and under GC stress, plus 196 VM tests without JIT, 49 SSA tests without default features and ten end-to-end tests. F also passed 83 conformance tests, five real-library tests and 107 core Test262 cases with and without JIT. Conformance and real-library tests passed under GC stress too. Linux x86-64 passed 246 VM tests with JIT, 196 without, 874 SSA tests and eleven end-to-end tests. Clippy and the dispatch opcode length and label check passed on all four machines.

[Paired samples, engine comparisons, profiles and hashes in arm64RecordMethods](results-js-engines-m6-jit.json)

## Inline collection reads on three M6 minis

[Ibex ff961025](https://github.com/expo/ibex/commit/ff961025d0575a86cd4cd3dcc388c44784afb335) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/v26.15.1/) on **2 of 8** V8-v7 scores, **4 of 13** application execution times and **6 of 13** whole-process timings.

In DeltaBlue, one hot loop repeatedly asks a collection for its size and an element. Both requests go through a second object. The ARM64 JIT now reads the underlying array directly when the methods, object layouts and array storage match its assumptions. It checks the live length and storage on each access. A callback can shorten the array or replace it entirely. Another loop can now compare the returned object by identity. If the comparison needs JavaScript coercion, the interpreter resumes at the comparison without repeating the read.

### V8-v7 scores with inline collection reads

Higher scores are faster. Bold Ibex values beat both peers. The last column compares Ibex process CPU time with [4b7cc3e0](https://github.com/expo/ibex/commit/4b7cc3e0e686c3dbef1bc3d98e2acfc40a66f44f) on fixed iteration counts, measured separately from the scoring runs. Negative values mean less CPU time. Each score is the median of nine trials per engine, three per mini with rotating engine order.

The DeltaBlue score rose from 9,323 in the previous run to 12,490. Node still scored 18.0 times as high.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 6,898 | 103,400 | 90,331 | −2.025% |
| DeltaBlue | 12,490 | 155,100 | 225,376 | −24.23% |
| Crypto | 31,389 | 168,923 | 121,121 | −0.099% |
| RayTrace | 31,968 | 355,417 | 246,786 | −0.82% |
| EarleyBoyer | 24,536 | 176,704 | 213,074 | −2.84% |
| RegExp | **49,375** | 44,776 | 28,849 | −0.056% |
| Splay | 26,762 | 72,092 | 48,577 | −0.245% |
| NavierStokes | **105,852** | 76,350 | 89,248 | −0.023% |
| Score | 27,139 | 119,413 | 105,670 | — |

### Application timings with inline collection reads

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.292** | 9.894 | 28.423 | −0.27% |
| react-dom-ssr | 16 | 10 | 12 | 20.386 | 19.113 | 35.811 | −0.42% |
| edge-api-hono | **2** | 3 | 3 | **4.335** | 9.003 | 22.621 | −0.084% |
| graphql-engine | 21 | 15 | 14 | 25.561 | 25.334 | 39.562 | −0.17% |
| search-etl-minisearch | 23 | 15 | 19.5 | 24.678 | 20.965 | 40.728 | −0.52% |
| css-linter-postcss | 15 | 7 | 7 | 17.482 | 13.811 | 28.678 | −0.28% |
| prettier-format-js | 52 | 30 | 28 | 58.693 | 42.128 | 54.924 | −0.30% |
| async-sse-pipeline | 3 | 2 | 3 | **4.615** | 7.217 | 21.735 | −0.36% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.697 | 20.017 | 36.421 | −0.14% |
| spatial-delaunay-rbush | 20 | 9 | 11 | 21.856 | 14.928 | 30.538 | −0.12% |
| exact3-shop-page | **0.154** | 0.157 | 0.233 | **4.063** | 8.08 | 22.978 | −0.74% |
| server-access-log | **0.327** | 0.337 | 0.541 | **6.325** | 10.121 | 26.85 | −0.23% |
| server-position-feed | **0.523** | 0.541 | 0.605 | **8.097** | 11.972 | 27.212 | −0.20% |

For applications, we report the median of the three machines' medians. Each mini took 48 samples per standalone application. For the other three applications we ran 36 samples and repeated with 72 in a different engine order. Each such sample ran two warmups and eight timed iterations in a fresh process.

| Execution time in ms, Ibex / Bun / Node | 36 samples | 72 samples |
| --- | ---: | ---: |
| exact3-shop-page | 0.154 / 0.157 / 0.233 | 0.155 / 0.157 / 0.233 |
| server-access-log | 0.327 / 0.337 / 0.541 | 0.331 / 0.338 / 0.534 |
| server-position-feed | 0.523 / 0.541 / 0.605 | 0.524 / 0.540 / 0.603 |

Ibex led on these three applications on each mini at both sample counts. The shop page was closest. Its median lead over Bun narrowed from 0.003 to 0.002 ms in the repeat. Hono was the only standalone application faster than both engines in execution time.

### CPU cost of collection reads and layout checks

We ran 48 matched pairs per application and eight per fixed workload on each mini. Both executables ran the same bytecode. We shuffled workloads and balanced which binary ran first. All 4,128 launches matched the expected output and fuel. Intervals use 4,000 bootstrap resamples of complete rounds. Each total compares the sum of process CPU times within a round.

| Measurement | Median CPU change from control (95% interval) |
| --- | ---: |
| DeltaBlue | −24.23% (−24.46% to −24.06%) |
| EarleyBoyer | −2.84% (−2.97% to −2.71%) |
| Richards | −2.025% (−2.09% to −1.82%) |
| RayTrace | −0.82% (−1.10% to −0.44%) |
| Eight fixed workloads | −7.39% (−7.42% to −7.31%) |
| Shop page | −0.74% (−1.02% to −0.25%) |
| React DOM | −0.42% (−0.61% to −0.30%) |
| All 13 applications | −0.28% (−0.31% to −0.23%) |

Median CPU time on the fixed DeltaBlue workload fell from 1,708 to 1,295 ms. The median CPU reductions on DeltaBlue were 24.23% on D, 24.21% on E and 24.23% on F. The application CPU reduction was small. All 13 median changes favored the new build, but the intervals for Hono, protocols and the access log include zero. The shop page used 1.02% less time inside the application.

### Which changes helped

In the [previous experiment](#compiled-record-methods-on-three-m6-minis), forcing DeltaBlue function 92 to compile left three method calls in its loop and cost CPU time. In the first round here, adding support for arrays of tagged values alone changed DeltaBlue CPU time by −0.046% on F. Inlining the two levels of calls saved 20.72% on D. Adding direct collection reads and identity tests in the next round saved 23.79% on D, both relative to control.

We then compared four builds on all three minis. Each mini ran four rounds per fixed input and 20 per application, rotating all four binaries through every position. Each percentage compares with the control in the same round. The four fixed inputs were DeltaBlue, EarleyBoyer, RayTrace and Richards.

| Variant | DeltaBlue | EarleyBoyer | Richards | Four fixed inputs | All applications |
| --- | ---: | ---: | ---: | ---: | ---: |
| Inline collection reads | −24.105% | −0.045% | −1.03% | −7.745% | −0.175% |
| Collection reads plus shorter field reads | −24.81% | −1.605% | −1.23% | −8.88% | −0.20% |
| Collection reads plus shorter shape checks | −24.26% | −2.79% | −2.12% | −9.03% | −0.24% |

Among these variants, shorter field reads gave the lowest DeltaBlue CPU time. Shorter shape checks gave the lowest total across the four inputs and saved more on Richards and EarleyBoyer. We kept the shape checks. Combining both changes in an earlier trial on F cost 13.51% on React DOM and 2.49% across applications. We rebuilt the chosen variant after adding tests, naming a scratch register explicitly and documenting the guards. The paired measurements and engine comparisons above use that final build.

In separate runs with compilation logging, DeltaBlue gained two compiled functions. Function 92 now has one method call left in the loop. Its two inlined queries each charge fuel for two method entries. Function 87 uses a guarded identity comparison. Disabling direct collection reads removed function 87 from the compiled set. Disabling all collection inlining removed both additions. The other 20 workloads showed no change in which functions compiled in these diagnostic runs.

### Verification on ARM64 and x86-64

We applied the six changed compiler sources from ff961025 to 4b7cc3e0 for the comparison. The three minis independently produced identical binaries. The selected executable grew by 16,512 bytes. The control matched the previous run's selected executable by SHA-256. We used Node 26.15.1 for staging and comparison. All ten standalone JavaScript bundles matched the prior run.

Across 5,400 generated cases, the interpreter, both Ibex JIT builds, Bun and Node produced identical output. All Ibex modes agreed on fuel. Cases included sparse arrays, callbacks that replace or truncate storage, throwing getters, prototype changes, coercion and frozen objects. ARM64 tests also check pause points under several fuel budgets.

Each mini passed 245 VM tests and 156 SSA tests with JIT, both normally and under GC stress, plus 196 VM tests without JIT, 49 SSA tests without default features and ten end-to-end tests. F also passed 83 conformance tests, five real-library tests and 107 core Test262 cases with and without JIT. Conformance and real-library tests passed under GC stress too. Linux x86-64 passed 246 VM tests with JIT, 196 without, 874 SSA tests and eleven end-to-end tests. After pulling b7d61f2f for packaged AOT promise jobs, we repeated the Linux checks on the merged sources. Both VM suites gained one passing test. Clippy and the dispatch opcode length and label check passed on all four machines.

[Paired samples, engine comparisons, compilation summaries and hashes in arm64CollectionReads](results-js-engines-m6-jit.json)

## Adaptive JIT retries on three M6 minis

[Ibex 9efce559](https://github.com/expo/ibex/commit/9efce5593a595f5ce158fd2f00c15b516bca89e3) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/v26.15.1/) on **2 of 8** V8-v7 scores, **4 of 13** application execution times and **6 of 13** whole-process timings. The spatial app still took 19 ms to execute, compared with 9 ms for Bun and 10 ms for Node.

On Unix ARM64 the adaptive JIT can compile a function again after repeated exits to the interpreter. Some calls and additions still exit after that second compilation. The JIT now checks the bytecode at the recorded failure offsets before collecting feedback again. It skips a second entry compilation after a failed direct call or generic addition. Functions with iterator steps retain the retry because they support more calls and string additions. The first compilation and loop sampling stay the same.

### V8-v7 scores with the retry filter

Higher scores are faster. Bold Ibex values beat both peers. Each score is the median of nine trials per engine, three per mini with rotating engine order. All nine Node Splay results are included. Seven were between 48,414 and 49,017 and two exceeded 114,000.

The last column of both tables compares Ibex process CPU time with [92b89c23](https://github.com/expo/ibex/commit/92b89c2392d27108897e579054a257adc5198fe4) in separate matched runs using fixed amounts of work. Negative values mean less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 6,884 | 103,640 | 90,133 | +0.74% |
| DeltaBlue | 12,516 | 155,318 | 224,147 | −1.00% |
| Crypto | 31,377 | 168,597 | 121,300 | −0.057% |
| RayTrace | 31,830 | 351,495 | 252,188 | −0.063% |
| EarleyBoyer | 24,497 | 176,011 | 207,876 | −0.14% |
| RegExp | **49,417** | 44,958 | 28,667 | −0.097% |
| Splay | 26,819 | 71,908 | 48,854 | −0.15% |
| NavierStokes | **105,364** | 76,350 | 88,892 | +0.034% |
| Score | 27,121 | 119,362 | 106,005 | — |

### Application timings with the retry filter

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.231** | 9.842 | 28.282 | +0.12% |
| react-dom-ssr | 16 | 9 | 12 | 20.049 | 17.981 | 35.058 | +0.25% |
| edge-api-hono | **2** | 3 | 3 | **4.243** | 8.269 | 21.865 | +0.26% |
| graphql-engine | 21 | 14 | 14 | 25.303 | 24.804 | 38.85 | +0.094% |
| search-etl-minisearch | 22 | 15 | 19 | 24.314 | 20.476 | 39.286 | +0.10% |
| css-linter-postcss | 15 | 7 | 7 | 17.197 | 13.2 | 27.712 | +0.18% |
| prettier-format-js | 52 | 30 | 28 | 58.4 | 41.829 | 54.585 | −0.18% |
| async-sse-pipeline | 3 | 2 | 3 | **4.628** | 7.162 | 21.752 | +0.43% |
| protocols-msgpack-xml-csv | 28 | 12.5 | 14.5 | 31.465 | 19.74 | 35.625 | +0.23% |
| spatial-delaunay-rbush | 19 | 9 | 10 | 21.179 | 14.755 | 29.9 | −2.27% |
| exact3-shop-page | **0.154** | 0.158 | 0.232 | **4.126** | 7.95 | 22.204 | +0.31% |
| server-access-log | **0.327** | 0.337 | 0.531 | **6.384** | 10.075 | 26.077 | +0.079% |
| server-position-feed | **0.522** | 0.537 | 0.6 | **8.129** | 11.865 | 26.855 | +0.066% |

Application results are the median of the three machines' medians. Each mini took 48 samples per standalone application. For the other three applications we took 36 samples and repeated with 72 in a different engine order. Each such sample used a new process with two warmups and eight timed iterations.

| Execution time in ms, Ibex / Bun / Node | 36 samples | 72 samples |
| --- | ---: | ---: |
| exact3-shop-page | 0.154 / 0.158 / 0.232 | 0.154 / 0.156 / 0.231 |
| server-access-log | 0.327 / 0.337 / 0.531 | 0.327 / 0.337 / 0.541 |
| server-position-feed | 0.522 / 0.537 / 0.600 | 0.523 / 0.537 / 0.600 |

Ibex led on these three applications at both sample counts. During the first application run on E, the one-minute load average reached 58.4. We replaced all of E's application measurements, including the repeat, once the load dropped. Its V8-v7 scoring runs finished before the spike. The peak one-minute load across the three minis during the retained comparisons was 2.32.

### How much did skipping retries save?

The spatial app's median process CPU time fell from 21.43 to 20.92 ms. In a separate diagnostic run, the control recompiled functions 22, 13, 14 and 71, spending 458 microseconds on the four retries. The filter skipped all four. Disabling it restored all four. Crypto kept five of its ten retries. Across all 21 workloads the JIT skipped 13 retries and compiled the same set of functions. Disabling the filter restored the original retries in every workload.

The first column below compares release builds. The second isolates the policy by running the same executable twice with the filter enabled and disabled. Set `IBEX_JIT_NO_ARM_RETRY_FILTER=1` to disable it. Both columns give median changes in CPU time with 95% bootstrap intervals.

| Measurement | Release build vs control | Filter on vs off in the same build |
| --- | ---: | ---: |
| Spatial | −2.27% (−2.38% to −2.18%) | −2.36% (−2.57% to −1.90%) |
| PostCSS | +0.18% (+0.012% to +0.33%) | −0.335% (−0.51% to −0.19%) |
| Async SSE | +0.43% (+0.11% to +0.87%) | +0.12% (−0.34% to +0.455%) |
| Shop page | +0.31% (+0.11% to +0.71%) | +0.14% (−0.43% to +0.43%) |
| All 13 applications | −0.14% (−0.17% to −0.095%) | −0.27% (−0.33% to −0.20%) |
| Crypto | −0.057% (−0.22% to +0.145%) | −0.008% (−0.20% to +0.28%) |
| DeltaBlue | −1.00% (−1.33% to −0.915%) | −0.060% (−0.35% to +0.29%) |
| EarleyBoyer | −0.14% (−0.225% to −0.007%) | +0.049% (−0.080% to +0.19%) |
| Richards | +0.74% (+0.30% to +1.30%) | +0.015% (−0.37% to +0.46%) |
| Eight fixed inputs | −0.098% (−0.27% to +0.099%) | −0.016% (−0.097% to +0.19%) |

The spatial saving recurred on all three minis. The filter saved 2.36% there in the same-executable comparison. Across all applications the CPU savings were smaller. The paired in-app timing for the spatial app changed by −2.50% (−5.00% to 0.00%). The standalone harness reports whole milliseconds, so the in-app data alone cannot resolve a small gain. The release build had higher median CPU time on 11 of the 13 applications, including Async SSE and the shop page. Richards also used more CPU. Its diagnostic run showed the same retry in both builds. When we toggled the filter in one executable, all eight fixed inputs had intervals that included zero. The release comparison was also inconclusive for their combined CPU time.

Each mini ran 48 matched pairs per application and eight per fixed input for the release builds. We used 32 and six respectively for the same-executable comparison. We shuffled workloads, balanced which variant ran first per workload and used identical bytecode within each pair. The totals compare the sum of process CPU times in each round. The intervals use 4,000 resamples of complete rounds. All 6,912 launches matched expected output and fuel.

### Choosing the retry rule

Expanding support for wide calls alone did little for the spatial app. A trial with native closure checks cost 9.41% more CPU on it. Disabling every adaptive retry cost 7.13 times as much CPU on Crypto and 13.15% more on React DOM. We excluded one early trial on E when the load average exceeded 46.

We compared three narrower approaches against the control on all three minis. Each mini ran 20 rounds per application and four per fixed input, rotating all four binaries through every position. The four fixed inputs were Crypto, DeltaBlue, EarleyBoyer and RayTrace. A wide call here passes more than five arguments.

| Trial policy outside iterator functions | Spatial | All applications | Four fixed inputs |
| --- | ---: | ---: | ---: |
| Skip initial wide calls and retries after direct calls | −1.985% | −0.31% | −0.013% |
| Also skip retries after generic addition | −2.68% | −0.27% | −0.13% |
| Keep initial attempts and skip retries after direct calls or generic addition | −2.76% | −0.39% | −0.22% |

Keeping the initial attempts gave the lowest median total for both groups. We rebuilt this variant after separating the decision into a helper and adding tests and an environment switch. The release comparisons use the rebuilt executable.

### Verification of retry behavior

We built the three changed SSA sources on [92b89c23](https://github.com/expo/ibex/commit/92b89c2392d27108897e579054a257adc5198fe4). Each mini produced an identical executable, the same size as the control. The control matched the previous run's selected executable by SHA-256. The intervening change at 9b2dd700 touched C11 AOT packaging, its tests and documentation. Node 26.15.1 staged all ten standalone bundles. Their hashes matched the previous run.

The interpreter, both Ibex JIT builds, Bun and Node agreed on all 5,400 generated cases. Ibex fuel counts matched across modes. Cases included changing callbacks, thrown exceptions, getters, coercion, sparse arrays, symbols and frozen objects. Compilation logs confirmed the filter skipped one retry while preserving a second one in these cases.

Each mini passed 246 VM tests and 157 SSA tests with JIT, both normally and under GC stress, plus 197 VM tests without JIT, 49 SSA tests without default features and ten end-to-end tests. F also passed 83 conformance tests, five real-library tests and 107 core Test262 cases with and without JIT. Conformance and real-library tests also passed under GC stress. Linux x86-64 passed 247 VM tests with JIT, 197 without, 875 SSA tests and eleven end-to-end tests. Clippy and the dispatch opcode length and label check passed on all four machines.

[Paired samples, engine comparisons, retry traces and hashes in arm64AdaptiveRetries](results-js-engines-m6-jit.json)

## Refilling fuel at inlined calls on three M6 minis

[Ibex f85e648d](https://github.com/expo/ibex/commit/f85e648db703ad2775f6613dfc47aeeca25e5ac3) with JIT beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/v26.15.1/) on **2 of 8** V8-v7 scores, **4 of 13** application execution times and **6 of 13** whole-process timings.

In Richards the scheduler checks whether each task should run. When one fuel tick remained, the check could send the rest of the scheduling loop to the interpreter. We traced 1,008 such exits at bytecode offset 19 in function 31. The new build eliminated those exits. It also avoided 8,339 fuel exits in DeltaBlue, with a much smaller effect on CPU time. The median CPU time on our fixed Richards input fell from 1,027 to 947 ms. Bun still scored 13.9 times as high as Ibex on the full suite's Richards test.

### V8-v7 scores with inline refills

We tested on three M6 minis. E's one-minute load average reached 67.0 while running the fixed inputs after the C11 change. We excluded all of E's timings for that build. The two tables below use D and F, where the peak during the matched and peer comparisons was 2.09. The earlier measurements of the patch alone used all three minis.

Each score is the median of six trials per engine, three per mini with rotating engine order. Higher scores are faster. Bold Ibex values beat both peers. The last column in both tables compares Ibex process CPU time with [761fcc96](https://github.com/expo/ibex/commit/761fcc96a66856dca5c9cf259285adbfe2d80c59) on matched inputs, measured separately from the scoring and application runs. Negative changes mean less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 7,477 | 104,125 | 90,553 | −7.69% |
| DeltaBlue | 12,572.5 | 156,845 | 226,851 | +0.24% |
| Crypto | 31,381 | 168,997.5 | 121,293.5 | −0.19% |
| RayTrace | 31,656 | 356,971 | 248,858 | +0.21% |
| EarleyBoyer | 24,601.5 | 177,414 | 212,134 | +0.20% |
| RegExp | **49,624** | 44,297.5 | 28,895 | −0.043% |
| Splay | 26,733 | 72,141 | 48,666.5 | +0.47% |
| NavierStokes | **105,904.5** | 76,350 | 89,262.5 | +0.61% |
| Score | 27,375.5 | 119,722.5 | 106,582.5 | — |

### Application timings with inline refills

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.5 | 9 | **8.2629** | 9.7907 | 27.9784 | −0.45% |
| react-dom-ssr | 16 | 9.5 | 12.25 | 20.2014 | 18.3022 | 35.3328 | −0.61% |
| edge-api-hono | **2** | 3 | 3 | **4.211** | 8.2408 | 22.0074 | −1.65% |
| graphql-engine | 21 | 14.5 | 14 | 25.5547 | 25.0952 | 38.9044 | −0.16% |
| search-etl-minisearch | 22 | 15 | 19.5 | 24.4304 | 20.6709 | 39.8098 | −0.41% |
| css-linter-postcss | 15 | 7 | 7 | 17.229 | 13.3634 | 28.1251 | −0.54% |
| prettier-format-js | 52 | 29.5 | 28 | 58.2836 | 41.9082 | 54.7787 | −0.20% |
| async-sse-pipeline | 3 | 2 | 2.25 | **4.6167** | 7.0603 | 21.5721 | −0.36% |
| protocols-msgpack-xml-csv | 28.5 | 13 | 15 | 31.8011 | 20.1392 | 36.3071 | −0.031% |
| spatial-delaunay-rbush | 19 | 9 | 10.5 | 21.1661 | 14.6156 | 29.94 | −0.35% |
| exact3-shop-page | **0.153** | 0.157 | 0.231 | **4.1185** | 7.849 | 22.3815 | −0.61% |
| server-access-log | **0.328** | 0.3375 | 0.5405 | **6.33** | 9.947 | 26.1645 | −0.91% |
| server-position-feed | **0.525** | 0.542 | 0.637 | **8.044** | 11.782 | 27.216 | −0.75% |

Application results are the midpoint of the two machines' medians. Each mini took 48 samples per standalone application. For the other three applications we took 36 samples and repeated with 72 in a different engine order. Each such sample used a new process with two warmups and eight timed iterations.

| Execution time in ms, Ibex / Bun / Node | 36 samples | 72 samples |
| --- | ---: | ---: |
| exact3-shop-page | 0.153 / 0.157 / 0.231 | 0.152 / 0.157 / 0.2305 |
| server-access-log | 0.328 / 0.3375 / 0.5405 | 0.329 / 0.3355 / 0.5375 |
| server-position-feed | 0.525 / 0.542 / 0.637 | 0.525 / 0.54 / 0.633 |

### When an inlined call reaches the fuel limit

The VM accounts for work in slices, even when total fuel is unlimited. At each inlined call the Unix ARM64 JIT subtracts its charge in a scratch register. If that would exhaust the slice, the VM can refill once and charge only the part that did not fit. This path requires unlimited fuel, a positive balance, no nested overdraw and no active timeout, deadline, preemption callback, interrupt handle or profiler. Otherwise the interpreter sees the entire unpaid call and can pause at the normal instruction.

We ran the same executable with this path enabled and with `IBEX_JIT_NO_ARM_INLINE_REFILL=1`. The table counts exits from compiled code in separate diagnostic runs. Counts include unrelated exits at other instructions.

| Workload | Previous build | New build | New build with refill disabled |
| --- | ---: | ---: | ---: |
| Richards | 1,027 | 19 | 1,027 |
| DeltaBlue | 8,368 | 29 | 8,368 |
| Crypto | 115 | 115 | 115 |
| RayTrace | 39 | 39 | 39 |
| EarleyBoyer | 57 | 57 | 57 |

### CPU cost of refills

The release build includes a [C11 constructor fix](https://github.com/expo/ibex/commit/cdbb6a92f80ca405c4feceeeaec1fa17145e6ea4) merged during testing. We compare this build with [761fcc96](https://github.com/expo/ibex/commit/761fcc96a66856dca5c9cf259285adbfe2d80c59) and then isolate the refill by switching it off in the same executable. Both settings use one instruction to subtract fuel and check the result. The columns give median changes with 95% bootstrap intervals.

| Measurement | Release build vs control | Refill on vs off in the same build |
| --- | ---: | ---: |
| Richards | −7.69% (−8.06% to −7.59%) | −8.33% (−8.68% to −8.14%) |
| DeltaBlue | +0.24% (−0.33% to +0.76%) | −0.47% (−0.73% to −0.25%) |
| Crypto | −0.19% (−0.48% to +0.25%) | +0.062% (−0.49% to +0.48%) |
| RayTrace | +0.21% (−0.60% to +0.94%) | +0.30% (−0.11% to +0.71%) |
| EarleyBoyer | +0.20% (+0.026% to +0.25%) | +0.16% (−0.065% to +0.59%) |
| Eight fixed inputs | −1.15% (−1.42% to −0.96%) | −1.35% (−1.64% to −1.24%) |
| All 13 applications | −0.40% (−0.43% to −0.34%) | −0.033% (−0.098% to +0.052%) |

CPU time for Richards changed by −7.86% on D and −7.63% on F. The peak one-minute load during the paired runs was 1.84.

D and F each ran 30 rounds per application and six per fixed input. We shuffled workloads and rotated the three variants through each position, using identical bytecode. The totals compare the sum of process CPU times in each round. The intervals use 4,000 resamples of complete rounds. All 2,628 timed launches matched expected output and fuel.

EarleyBoyer used 0.20% more CPU than the control. Its interval included zero when we switched the refill off in the same executable. The other fixed inputs with higher median CPU time were DeltaBlue, RayTrace, Splay and NavierStokes. The intervals for all four included zero.

The applications used 0.40% less CPU overall in the build on main. The refill switch alone showed no clear change across the applications. Only two application inputs had fewer exits, with three exits avoided between them.

Before the C11 change, the refill patch alone changed CPU time by −7.32% (−7.83% to −6.96%) on Richards and +0.022% (−0.012% to +0.075%) across the applications. EarleyBoyer used 0.29% more CPU. Those measurements used 48 matched pairs per application and eight per fixed input. We also ran 32 and six pairs respectively with the refill switch. All 6,912 timed launches agreed on output and fuel. The JSON retains these results under `preRebase`.

### Comparing the extra call and loop changes

We compared three trial builds against the control. All three minis ran 20 rounds per application and four per fixed input, rotating all four binaries through every position. The fixed inputs were Richards, DeltaBlue, EarleyBoyer and RayTrace. We excluded one earlier trial on E where the one-minute load average reached 64.6.

| Trial | Richards | DeltaBlue | EarleyBoyer | Four fixed inputs | All applications |
| --- | ---: | ---: | ---: | ---: | ---: |
| Refill and shorten inline fuel checks | −7.84% | +0.16% | −0.015% | −1.53% | +0.030% |
| Also shorten loop backedge checks | −7.94% | +0.75% | +0.029% | −1.59% | −0.006% |
| Also pack call sites and shorten closure checks | −8.28% | −0.23% | −0.72% | −2.16% | −0.006% |

The third trial had the lowest total CPU time across the four inputs. It also changed the calling convention for calls with zero to two arguments. We kept the first change for this release to isolate its impact and test its fuel accounting independently. The final executable uses the existing VM refill routine and includes a switch for the comparison above.

### Verifying the refill

The three minis independently built identical executables for each version. The C11 change altered the executable hash, so we rebuilt, repeated the comparisons against Bun and Node, and repeated the diagnostic checks. The release executable was 16 bytes larger than the control. The control matched the previous run's selected executable by SHA-256. We used Node 26.15.1 for staging and comparison. All ten standalone JavaScript bundles matched the prior run.

The interpreter, both Ibex JIT builds, the new build with refills disabled, Bun and Node agreed on 5,400 generated cases. The tests varied task states, traversal counts and method replacements, then installed a throwing getter. Ibex fuel counts matched across modes. In these tests the number of exits from compiled code fell from 280 to 54 and returned to 280 with the refill disabled.

We also ran the generated inputs at 19 finite budgets and with a 60-second deadline on each machine. The old and new JIT builds, the interpreter and the JIT with the refill disabled matched on exit status, output and fuel. This included cases that paused partway through and cases that ran to completion.

Before the C11 change, each mini passed 248 VM tests and 157 SSA tests with JIT, both normally and under GC stress, plus 197 VM tests without JIT, 49 SSA tests without default features and ten end-to-end tests. F also passed 83 conformance tests, five real-library tests and 107 core Test262 cases with and without JIT. Conformance and real-library tests also passed under GC stress. Linux x86-64 passed 249 VM tests with JIT, 197 without, 875 SSA tests and eleven end-to-end tests. Clippy and the dispatch opcode length and label check passed on all four machines for the VM and SSA packages. The build on main passed all 248 JIT VM tests again on each mini.

[Paired samples, engine comparisons, exit counts and hashes in arm64InlineRefill](results-js-engines-m6-jit.json)

## ARM64 object reads on three M6 minis

On December 17, 2026, [f3bf8a65](https://github.com/expo/ibex/commit/f3bf8a65f90570c123e43e7ab80885920325b481) beat both Bun 1.4.5 and Node 26.15.1 on **2/8 V8-v7 tests**, **4/13 application execution times** and **6/13 process wall times**. A tie counts as no win. The overall V8 score is separate.

### Engine comparison

Each Mac ran V8-v7 three times per engine, rotating the order. Scores are medians of nine runs. Higher scores are better. The application columns show the median of three host medians. Each host used 48 samples per standalone application and 36 for the shop page, access log and position feed. The Ibex CPU column measures the change from the previous Ibex build in a separate, fixed-work comparison. Lower CPU is better.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 7,678 | 104,243 | 90,013 | −3.08% |
| DeltaBlue | 12,946 | 154,901 | 225,806 | −4.20% |
| Crypto | 31,326 | 168,756 | 121,444 | −0.14% |
| RayTrace | 31,672 | 351,495 | 246,638 | +0.37% |
| EarleyBoyer | 24,906 | 176,382 | 210,271 | −4.40% |
| RegExp | **49,284** | 44,912 | 28,969 | −0.095% |
| Splay | 26,811 | 71,620 | 48,577 | −1.08% |
| NavierStokes | **106,254** | 76,278 | 89,188 | −0.034% |
| Score | 27,680 | 119,259 | 106,157 | — |

### Application timings with faster object reads

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.21** | 9.839 | 27.8232 | −0.15% |
| react-dom-ssr | 16 | 9 | 12 | 20.013 | 17.882 | 34.8894 | +0.15% |
| edge-api-hono | **2** | 3 | 3 | **4.2366** | 8.2821 | 21.8224 | +0.024% |
| graphql-engine | 21 | 14 | 14 | 25.4147 | 24.7391 | 38.6024 | +0.30% |
| search-etl-minisearch | 22 | 15 | 19 | 24.2435 | 20.4326 | 38.9965 | −0.063% |
| css-linter-postcss | 15 | 7 | 7 | 17.1568 | 13.173 | 27.4696 | +0.15% |
| prettier-format-js | 52 | 29 | 28 | 58.1567 | 41.8115 | 54.3919 | −0.10% |
| async-sse-pipeline | 3 | 2 | 2 | **4.5988** | 7.2041 | 21.4913 | −0.033% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.2948 | 19.6745 | 35.9328 | −1.02% |
| spatial-delaunay-rbush | 19 | 9 | 10 | 21.0664 | 14.7056 | 29.6793 | −0.42% |
| exact3-shop-page | **0.154** | 0.158 | 0.231 | **4.162** | 7.932 | 22.105 | +0.55% |
| server-access-log | **0.329** | 0.338 | 0.533 | **6.404** | 10.021 | 25.927 | +0.21% |
| server-position-feed | **0.525** | 0.535 | 0.598 | **8.138** | 11.867 | 26.525 | +0.72% |

A separate 72-sample repeat rotated engine order. Execution times in milliseconds follow Ibex JIT / Bun / Node order.

exact3-shop-page 0.154 / 0.156 / 0.23 · server-access-log 0.329 / 0.338 / 0.536 · server-position-feed 0.526 / 0.536 / 0.6.

### What changed

When a field holds an object, the compressed value already contains its offset in the low word. The JIT now tests the low tag and inserts the object tag directly on the common path. Strings, integers and other values branch to separate code. Object and string checks use the signed high halfword. Address calculations fold in the zero extension or constant offset where it fits.

Across one diagnostic run per workload, the hot sections of compiled functions shrank from 298,512 to 262,448 bytes. The out-of-line sections changed from 349,752 to 379,980 bytes. These counts include recompilations and exclude loop entries compiled separately.

We first compared four experiments with the control on all three Macs. Each workload used all five positions in a shuffled rotation. The four fixed inputs were DeltaBlue, EarleyBoyer, RayTrace and Richards. Entries give median changes in total CPU time.

| Experiment | Four fixed inputs | 13 apps |
| --- | ---: | ---: |
| Shorter checks and addresses | −1.68% | −0.054% |
| Also pass small calls in registers | −1.69% | −0.072% |
| Shorter checks and addresses with direct object decoding | −3.09% | −0.18% |
| All three changes | −3.14% | −0.12% |

Adding register arguments to direct object decoding moved the four-input result by less than 0.06 percentage points and cost a little on applications. We kept the existing call protocol. The following measurements use a fresh build of the selected source.

### Paired results against the previous JIT

Each mini ran 48 rounds for the apps and eight for the fixed inputs. We shuffled workloads and balanced which binary ran first. All 4,128 timed launches matched the expected output and fuel. Each round compares summed process CPU times with [aecca916](https://github.com/expo/ibex/commit/aecca916e52faeeaa8aee9604d964250166af2ed) on the same host and bytecode. The intervals below use 4,000 bootstrap resamples of complete rounds.

| Workload | Median CPU change (95% interval) |
| --- | ---: |
| Eight fixed inputs | −2.34% (−2.49% to −2.27%) |
| EarleyBoyer | −4.40% (−4.51% to −4.31%) |
| DeltaBlue | −4.20% (−4.46% to −3.95%) |
| Richards | −3.08% (−3.25% to −2.71%) |
| Splay | −1.08% (−1.38% to −0.94%) |
| RayTrace | +0.37% (−0.20% to +0.74%) |
| 13 apps | −0.10% (−0.18% to −0.080%) |
| Protocols | −1.02% (−1.17% to −0.87%) |
| Spatial | −0.42% (−0.48% to −0.33%) |
| React DOM SSR | +0.15% (+0.050% to +0.26%) |
| GraphQL | +0.30% (+0.21% to +0.36%) |
| Shop page | +0.55% (−0.053% to +0.95%) |
| Position feed | +0.72% (+0.55% to +0.87%) |

Application execution time changed by −0.002% (−0.53% to +0.002%) overall. Execution time for the position feed changed by +0.92% (+0.71% to +1.10%) and for the shop page by +0.39% (+0.026% to +0.87%) on the in-app timer. The interval for overall execution time includes zero. Neither build compiled a whole function on the shop page or position feed in the diagnostic run. Both compiled a single 96-byte loop region on the position feed. These timings alone cannot attribute the slowdowns to the new instructions.

### Verification

Three seeded scripts exercised linked records, replaced methods, throwing getters, array holes and mixed slot values. The previous JIT, selected JIT, interpreter, Bun and Node produced identical output on all 5,400 lines. All Ibex modes agreed on fuel. They also agreed on status, output and reported fuel for 19 budgets and one deadline per script.

The three M6 builds matched byte for byte. All three hosts stayed below a one-minute load average of 4 during the paired and peer measurements, sampled every six seconds. Each passed VM and SSA tests, GC stress, integration tests, the dispatch check and Clippy. F also passed conformance, real library and core Test262 tests in both modes. The x86-64 build passed the corresponding VM, SSA, integration, dispatch and lint checks. The [measurement data](results-js-engines-m6-jit.json) under `arm64ObjectReads` include binary hashes, paired samples, engine scores, load readings and limits.

## ARM64 stack frames and reloads on two M6 minis

[50b5950a](https://github.com/expo/ibex/commit/50b5950a8dce4c3a9fbf0c19878955b13d8f38c2) saves register pairs at fixed offsets and reuses a stored value when the next operation immediately needs it. Every root and spill still gets written. Richards and RayTrace saw the largest CPU savings. Ibex beat both peers on **2/8 V8-v7 scores**, **4/13 application execution times** and **6/13 application wall times**.

The tables use Apple M6 minis D and F running macOS 27.3. We excluded E from timing because of other work on that machine. All engines ran natively on ARM64. Each mini rotated Ibex, [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/v26.15.1/) through three orders on V8-v7. Scores are medians across six runs per engine. Higher is faster. Application times are medians of the two machines’ medians, with 48 samples per standalone application and 36 per additional application. Ties count as zero wins.

The CPU column compares Ibex with [bad872f5](https://github.com/expo/ibex/commit/bad872f52c1df0bacd0beb11ebadb9d68297a9d3) in separate paired runs. On V8 workloads this uses fixed amounts of work. Negative values mean the new JIT used less CPU.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 7,946.5 | 103,440 | 90,433 | −4.25% |
| DeltaBlue | 13,243.5 | 155,675 | 223,882.5 | −1.79% |
| Crypto | 31,848 | 169,044.5 | 121,480.5 | −1.56% |
| RayTrace | 32,897 | 354,714 | 244,973 | −4.06% |
| EarleyBoyer | 25,145 | 176,851.5 | 207,935 | −2.40% |
| RegExp | **49,578.5** | 44,729 | 28,943 | −0.79% |
| Splay | 26,928.5 | 72,450 | 48,699 | −1.74% |
| NavierStokes | **107,664.5** | 76,350 | 89,114 | −0.46% |
| Score | 28,148.5 | 119,326.5 | 106,161.5 | — |

### Application timings with fixed-offset saves and fewer reloads

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.2218** | 9.8136 | 27.8101 | +0.062% |
| react-dom-ssr | 16 | 9 | 12 | 19.9606 | 17.8174 | 34.7135 | −0.015% |
| edge-api-hono | **2** | 3 | 3 | **4.2007** | 8.2231 | 21.7872 | −0.16% |
| graphql-engine | 21 | 14 | 14 | 25.2123 | 24.7227 | 38.3732 | −0.45% |
| search-etl-minisearch | 22 | 15 | 19 | 24.2487 | 20.4343 | 39.0847 | +0.038% |
| css-linter-postcss | 15 | 7 | 7 | 17.0705 | 13.1341 | 27.5323 | +0.056% |
| prettier-format-js | 52 | 29 | 28 | 57.9473 | 41.6853 | 54.464 | −0.30% |
| async-sse-pipeline | 2.5 | 2 | 2.5 | **4.6127** | 7.1232 | 21.5165 | +0.25% |
| protocols-msgpack-xml-csv | 28 | 12 | 14.5 | 31.0842 | 19.6382 | 35.9096 | −0.57% |
| spatial-delaunay-rbush | 19 | 9 | 10.5 | 20.6901 | 14.6381 | 29.6904 | −1.64% |
| exact3-shop-page | **0.1515** | 0.158 | 0.23 | **4.124** | 7.912 | 22.2 | +0.23% |
| server-access-log | **0.3265** | 0.338 | 0.5355 | **6.356** | 9.9865 | 25.8995 | −0.20% |
| server-position-feed | **0.5225** | 0.5355 | 0.6 | **8.0915** | 11.774 | 26.436 | −0.13% |

### Repeat with 72 samples

We changed engine order and repeated the three additional applications. Execution times are in milliseconds.

| Application | Ibex JIT | Bun | Node |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.15200 | 0.15700 | 0.23050 |
| server-access-log | 0.32750 | 0.33700 | 0.53100 |
| server-position-feed | 0.52400 | 0.53350 | 0.59750 |

### Choosing the changes

D and F compared four experiments to the same control and then tried combinations. Each workload used every position in a shuffled rotation. The four fixed inputs in these trials were DeltaBlue, EarleyBoyer, RayTrace and Richards. The table gives median changes in total CPU time.

| Experiment | Four fixed inputs | 13 apps |
| --- | ---: | ---: |
| Share frame transfer code | −0.88% | +0.12% |
| Save register pairs at fixed offsets | −1.75% | −0.093% |
| Reuse the source of an adjacent store | −1.55% | −0.225% |
| Shorten branches | −0.44% | −0.003% |
| Fixed offsets and reuse | −2.82% | −0.49% |
| Fixed offsets, reuse and shorter branches | −3.22% | −0.28% |

Shorter branches saved more CPU on the four fixed inputs but reduced the application gain. We kept the two changes that helped both groups and rebuilt the selected source on both machines.

### Paired results for the selected build

Each mini ran 48 rounds for the apps and eight for the fixed inputs. Workload order was shuffled. Each binary ran first once per pair of rounds for each workload. All 2,752 timed launches matched the expected output and fuel. Intervals use 4,000 bootstrap resamples of complete rounds. For each round we compare summed CPU times on the same host.

| Workload | Median CPU change (95% interval) |
| --- | ---: |
| Eight fixed inputs | −2.655% (−2.84% to −2.54%) |
| Richards | −4.25% (−4.88% to −3.71%) |
| RayTrace | −4.06% (−4.45% to −3.78%) |
| 13 apps | −0.36% (−0.39% to −0.31%) |
| Spatial | −1.64% (−1.82% to −1.55%) |
| Protocols | −0.57% (−0.75% to −0.44%) |
| GraphQL | −0.45% (−0.56% to −0.33%) |
| Async pipeline | +0.25% (−0.22% to +0.515%) |
| Shop page | +0.23% (−0.10% to +0.88%) |

All eight fixed inputs had lower median CPU time. Five applications had higher medians and their intervals all included zero. Across the 13 apps the in-app timer changed by −0.54% (−0.55% to −0.54%). The standalone apps report whole milliseconds, which limits the resolution of small changes.

### Verification

Two seeded scripts exercised arithmetic across calls, linked records, replaced methods, throwing getters and mixed slot values. The control JIT, new JIT, new JIT with reload reuse disabled, interpreter, Bun and Node matched on 3,600 lines. All Ibex modes agreed on fuel. The two JITs and interpreter also agreed on status, output and fuel at 19 fuel limits and with a 60-second timeout.

On E we explicitly compiled 14 functions individually to exercise live doubles across a remainder and a branch. We checked the emitted frames, including a single 512-byte allocation and a 528-byte frame allocated in two steps. The new JIT also matched under GC stress. The encoder test covers all 2,048 register masks at four frame sizes.

D and F produced identical release binaries. One-minute load averages sampled every six seconds stayed below 2.7 during timing. Both ran VM and SSA tests, GC stress, integration tests, the dispatch check and Clippy. F also ran conformance, real library and core Test262 suites in both modes. The x86-64 Linux host passed VM, SSA, integration, dispatch and Clippy checks. [Raw measurements](results-js-engines-m6-jit.json) are under `arm64FrameAndReloads`.

## ARM64 indexed writes and short methods on two M6 minis

[a312c134](https://github.com/expo/ibex/commit/a312c1345cd3f1a6103fd4c5b6ea214b73b7c979) keeps calls that contribute to an indexed sum in compiled code and handles short methods that read or update fields. Ibex beat both peers on **2/8 V8-v7 scores**, **4/13 application execution times** and **6/13 application wall times**. The async SSE pipeline tied Bun at 2 ms and is excluded from the execution wins.

We compared native ARM64 builds of Ibex, [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/v26.15.1/) on Apple M6 minis D and F running macOS 27.3. Mini E built a prototype. We excluded E from timing because it was also running simulator workloads. The V8-v7 scores are medians of six runs per engine, with each engine running first, second and third once per machine. Higher scores are better. Application times are medians of the two machine medians, with 48 samples per standalone application and 36 per additional application.

The CPU column compares Ibex to [76086ef7](https://github.com/expo/ibex/commit/76086ef760edd725deb7e65db0a68c00b61c672c) in a separate experiment using identical bytecode and a fixed amount of work per input. Negative values mean the new JIT used less CPU.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 8,310 | 103,050 | 90,186 | −3.49% |
| DeltaBlue | 13,174 | 156,633.5 | 229,876 | +1.01% |
| Crypto | 43,349 | 169,446 | 121,571 | −33.66% |
| RayTrace | 33,135 | 358,377 | 246,638 | −0.73% |
| EarleyBoyer | 25,040 | 177,463 | 207,141 | −0.025% |
| RegExp | **49,375** | 44,957.5 | 28,954.5 | +0.68% |
| Splay | 26,819 | 73,431 | 48,853.5 | −0.038% |
| NavierStokes | **107,738** | 76,350 | 89,262.5 | −0.34% |
| Score | 29,345 | 120,227 | 106,319 | — |

### Application timings with indexed writes and short methods

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.2076** | 9.8438 | 27.9987 | −0.081% |
| react-dom-ssr | 16 | 9 | 12 | 19.9348 | 17.8741 | 34.7495 | −0.18% |
| edge-api-hono | **2** | 3 | 3 | **4.1998** | 8.3184 | 21.8434 | −0.24% |
| graphql-engine | 21 | 14 | 14 | 25.3724 | 24.8805 | 38.4614 | +0.26% |
| search-etl-minisearch | 22 | 15 | 19 | 24.1804 | 20.4479 | 39.1854 | −0.53% |
| css-linter-postcss | 15 | 7 | 7.25 | 17.2392 | 13.4219 | 28.0383 | −0.195% |
| prettier-format-js | 52 | 29.5 | 28 | 58.0296 | 41.8394 | 54.6341 | +0.041% |
| async-sse-pipeline | 2 | 2 | 3 | **4.5729** | 7.1519 | 21.4852 | −0.28% |
| protocols-msgpack-xml-csv | 28 | 12.5 | 14.5 | 31.172 | 19.799 | 35.819 | −0.011% |
| spatial-delaunay-rbush | 19 | 9 | 10.5 | 20.7982 | 14.8534 | 30.1428 | +0.032% |
| exact3-shop-page | **0.151** | 0.1565 | 0.2305 | **4.09** | 7.9375 | 22.2525 | +0.28% |
| server-access-log | **0.328** | 0.337 | 0.5355 | **6.345** | 10.012 | 26.015 | +0.049% |
| server-position-feed | **0.524** | 0.5395 | 0.6325 | **8.04** | 11.841 | 27.0495 | −0.19% |

We repeated the three additional applications with different engine orders and twice as many samples. These execution times are in milliseconds. The win counts above use the first comparison.

| Additional application, 72 samples | Ibex JIT | Bun | Node |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.1515 | 0.1575 | 0.2310 |
| server-access-log | 0.3275 | 0.3370 | 0.5360 |
| server-position-feed | 0.5225 | 0.5345 | 0.5990 |

### What changed in Ibex

Two functions accounted for 88.6% of the interpreter dispatches counted in a diagnostic Crypto run. The JIT now keeps the call result, numeric addition and indexed write together. In a separate trace, the new JIT exited at two indexed writes 9,790 times in total across those functions. A cold exit at array growth preserves the compiled body for reuse.

For Richards, a prototype that only changed indexed writes used 1.67% less CPU. The combined prototype also compiled short methods that call a member and then read a field.

We checked output and fuel on 2,752 timed launches across both machines. Each machine ran 8 pairs per fixed input and 48 pairs per app. Each binary ran first once per workload in each two-round block. Totals compare the sum of CPU times within a round. Intervals use 4,000 bootstrap resamples of complete rounds.

| Workload | Median change in CPU time (95% interval) |
| --- | ---: |
| All eight fixed inputs | −5.24% (−5.465% to −5.11%) |
| Crypto | −33.66% (−33.77% to −33.51%) |
| Richards | −3.49% (−3.82% to −3.34%) |
| RayTrace | −0.73% (−1.22% to −0.52%) |
| DeltaBlue | +1.01% (+0.50% to +1.23%) |
| RegExp | +0.68% (+0.32% to +0.95%) |
| All 13 applications | −0.053% (−0.125% to −0.004%) |
| GraphQL | +0.26% (+0.115% to +0.32%) |
| Search ETL | −0.53% (−0.77% to −0.47%) |

We repeated the two slower fixed workloads with 12 more pairs per machine. In that separate run, DeltaBlue changed by +0.61% (+0.34% to +0.675%) and RegExp by +0.31% (−0.12% to +0.71%). The repeat confirmed the DeltaBlue slowdown. The RegExp interval included zero. Both builds compiled the same functions on these two inputs and reported the same exit counts. Across all applications the in-app timer changed by +0.001% (−0.54% to +0.54%). The standalone apps report whole milliseconds, limiting sensitivity to small differences.

### Correctness and reproducibility

Two seeded scripts exercised array holes, length changes, inherited setters, throwing calls, method replacement and numeric and string addition. With explicit key conversion, both JIT builds, the new build with the indexed and short method paths disabled, the interpreter, Bun and Node agreed on 3,600 output lines. With implicit conversion in `out[key] += r`, Node called the object’s conversion method twice and the others called it once. Only the conversion counter differed. All Ibex modes agreed on fuel in both versions. The control JIT, new JIT and interpreter also agreed on status, output and fuel at 19 fuel limits and with a 60-second timeout.

Both machines produced identical release binaries. The peak one-minute load average sampled every six seconds during the main measurements was 2.97. Both ran VM and SSA tests, GC stress, integration tests, the dispatch check and Clippy. F also ran conformance, real library and core Test262 suites in both modes. The Linux x86-64 host passed VM, SSA, integration, dispatch and Clippy checks. [Raw measurements](results-js-engines-m6-jit.json) are under `arm64IndexedWrites`.

## Compiled closure calls on two M6 minis

[fd06ed1c](https://github.com/expo/ibex/commit/fd06ed1c7b1e9b4933a1074851c6569f00f8af41) shortens entry into an already compiled JavaScript function on macOS ARM64. The runtime checks the live entry and available fuel, initializes the complete frame and calls the function directly. The general helper still handles compilation, fuel refill and uncommon cases.

We ran native ARM64 builds of Ibex, [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/v26.15.1/) on Apple M6 minis D and F. Ibex won on 2/8 V8-v7 tests, 4/13 application execution times and 6/13 whole-process times. E ran correctness checks only.

V8-v7 scores are medians of six runs per engine. Higher is better. Each engine ran first, second and third once per machine. Application times are medians of the two machine medians, with 48 samples per standalone application and 36 per additional application. The last column compares Ibex CPU time against [5e52e8f0](https://github.com/expo/ibex/commit/5e52e8f0a95b4e0594d41425df018cfcc4e473c9) in a separate paired experiment with identical bytecode and fixed work. Negative values mean less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 8,598 | 103,315 | 90,454.5 | −3.08% |
| DeltaBlue | 13,214 | 156,283.5 | 224,635.5 | −0.36% |
| Crypto | 43,588.5 | 169,091 | 121,120.5 | −0.82% |
| RayTrace | 33,098 | 357,082 | 247,415 | +0.053% |
| EarleyBoyer | 24,845.5 | 176,394.5 | 206,674 | −0.87% |
| RegExp | **49,417** | 44,115.5 | 28,590.5 | +0.10% |
| Splay | 27,091.5 | 71,645 | 48,479 | +0.12% |
| NavierStokes | **107,535.5** | 76,350 | 88,698.5 | +0.30% |
| Score | 29,596 | 119,203 | 105,693 | — |

### Application timings with compiled closure calls

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.5 | 9 | **8.299** | 10.0908 | 28.0942 | +0.012% |
| react-dom-ssr | 16 | 9 | 12 | 20.028 | 17.9534 | 34.8947 | +0.098% |
| edge-api-hono | **2** | 3 | 3 | **4.2906** | 8.7381 | 22.2223 | −0.21% |
| graphql-engine | 21 | 14.5 | 14.25 | 25.4963 | 25.0174 | 38.9142 | +0.16% |
| search-etl-minisearch | 22 | 15 | 19 | 24.2781 | 20.4948 | 39.2493 | +0.30% |
| css-linter-postcss | 15 | 7 | 7 | 17.0921 | 13.2553 | 27.552 | −0.26% |
| prettier-format-js | 52 | 29.5 | 28 | 58.0935 | 41.8926 | 54.8359 | −0.093% |
| async-sse-pipeline | 2.5 | 2 | 2.5 | **4.6244** | 7.2185 | 21.457 | +0.045% |
| protocols-msgpack-xml-csv | 28 | 13 | 14 | 31.212 | 19.7888 | 36.0192 | +0.075% |
| spatial-delaunay-rbush | 19 | 9 | 10.5 | 20.7135 | 14.7406 | 29.7305 | −0.093% |
| exact3-shop-page | **0.1515** | 0.1575 | 0.2315 | **4.1395** | 8.0155 | 22.237 | +0.14% |
| server-access-log | **0.327** | 0.339 | 0.5395 | **6.3915** | 10.054 | 26.236 | 0.00% |
| server-position-feed | **0.522** | 0.537 | 0.602 | **8.09** | 11.854 | 26.6965 | +0.12% |

We changed the engine order and doubled the sample count on the three shortest applications. All three wins repeated. The counts above use the original comparison.

| Repeat with 72 samples | Ibex JIT (ms) | Bun (ms) | Node (ms) |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.1515 | 0.1565 | 0.2310 |
| server-access-log | 0.3280 | 0.3385 | 0.5390 |
| server-position-feed | 0.5225 | 0.5380 | 0.6010 |

### Where the time went

In a diagnostic build, the compact call helper accounted for 1,265 of 5,089 samples on Richards and 1,278 of 7,509 on EarleyBoyer. Across 14 runs of each application it accounted for just 9 of 17,632 samples. The interpreter dispatch function accounted for 10,406. These samples include inlined code. Instrumentation was absent from all timing runs.

An alternative extended cached property reads following a global. In a separate comparison it reduced DeltaBlue CPU time by 1.82% but raised RayTrace by 1.48%. We left it out.

We checked output and fuel on 2,752 timed launches. Each machine ran 8 pairs per fixed input and 48 pairs per application. We balanced the order for each workload. The intervals below come from 4,000 bootstrap resamples of complete rounds. Each round compares the sum of CPU times against the corresponding control sum on the same host.

| Workload | Median change in CPU time (95% interval) |
| --- | ---: |
| All eight fixed inputs | −0.77% (−1.02% to −0.57%) |
| Richards | −3.08% (−3.47% to −2.97%) |
| EarleyBoyer | −0.87% (−1.01% to −0.64%) |
| Crypto | −0.82% (−1.03% to −0.70%) |
| DeltaBlue | −0.36% (−0.99% to −0.028%) |
| RayTrace | +0.053% (−0.52% to +0.80%) |
| NavierStokes | +0.30% (−0.185% to +0.73%) |
| RegExp | +0.10% (−0.29% to +0.48%) |
| Splay | +0.12% (−0.13% to +0.57%) |
| All 13 applications | +0.072% (+0.048% to +0.11%) |
| Search ETL | +0.30% (+0.23% to +0.46%) |

The small application CPU increase repeated across another 72 pairs per machine at +0.075% (+0.026% to +0.12%). Search ETL changed by +0.21% (+0.094% to +0.34%). The in-app timer changed by −0.002% (−0.006% to +0.004%) in the original run and +0.002% (−0.004% to +0.53%) in the repeat. The ten standalone applications report whole milliseconds.

We also ran 20 more pairs per host on three short fixed workloads. Splay slowed by +0.31% (+0.10% to +0.57%). NavierStokes changed by −0.015% (−0.11% to +0.17%) and RegExp by −0.035% (−0.25% to +0.11%). These repeats are separate from the estimates in the table.

### Verification

Two seeded scripts exercised missing arguments, exceptions, method replacement, inherited setters, array holes and length changes. All 3,600 output lines matched across Bun, Node, the two Ibex JIT builds, the new interpreter and the JIT with compact ARM calls disabled. Both JITs and the interpreter also agreed on status, output and reported fuel at 19 fuel limits and with a deadline on each script.

All three minis passed the ARM64 SSA tests with and without GC stress. The regression test compares interpreter and JIT results at five fuel settings and checks that both caller and callee compiled. Both timing hosts rebuilt byte-identical runtimes after the test was strengthened. The peak one-minute load sampled every six seconds during the primary measurements was 3.35. The [measurement record](results-js-engines-m6-jit.json) stores hashes, paired samples, diagnostics and the repeats under `arm64CompiledCalls`.

## Field comparisons on two M6 minis

[0562ef8b](https://github.com/expo/ibex/commit/0562ef8b76028e1fae8015e6b4d2596b28e59eb2) lets the macOS ARM64 JIT runtime return a boolean directly when a verified method compares a receiver field with a global object's field. It checks the current data properties and requires two small integers. The usual call handles getters, coercions and other misses. DeltaBlue function 60 uses this pattern.

On Apple M6 minis D and F, Ibex beat both [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/v26.15.1/) on 2/8 V8-v7 tests, 4/13 application execution times and 6/13 whole-process times. E ran three other prototypes. Concurrent simulator work there affected the early trials, so only D and F contributed to the results below.

V8-v7 scores are medians of six runs per engine. Higher is better. Each engine ran first, second and third once per host. On D, the one-minute load reached 5.45 in the third round, exceeding our limit of 4. We repeated all three engines in the same order and kept the interrupted round separately in the data. Application times are medians of the two machine medians, with 48 samples per standalone application and 36 per additional application. The last column compares Ibex CPU time against [56762a7a](https://github.com/expo/ibex/commit/56762a7ad0756a52a98b4ab5b9fa34b2ddbb8d77) in a separate experiment using identical bytecode and fixed work. Negative values mean less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 8,628 | 103,924 | 90,502 | −0.34% |
| DeltaBlue | 13,362.5 | 154,921 | 222,225.5 | −1.555% |
| Crypto | 43,605 | 168,544.5 | 121,538.5 | +0.045% |
| RayTrace | 33,226 | 352,272 | 242,568 | +0.57% |
| EarleyBoyer | 24,885 | 176,462 | 207,423.5 | +0.13% |
| RegExp | **49,441.5** | 44,410.5 | 28,744 | −0.315% |
| Splay | 27,026.5 | 71,448 | 48,911 | −0.12% |
| NavierStokes | **107,907.5** | 76,350 | 88,995.5 | −0.70% |
| Score | 29,594 | 118,828.5 | 105,799.5 | — |

### Application timings with field comparisons

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.5 | 9 | **8.2308** | 9.8696 | 28.0052 | −0.28% |
| react-dom-ssr | 16 | 9 | 12 | 19.9537 | 17.9692 | 35.0355 | −0.40% |
| edge-api-hono | **2** | 3 | 3 | **4.1892** | 8.2517 | 21.7449 | +0.27% |
| graphql-engine | 21 | 14 | 14 | 25.3274 | 24.7794 | 38.9057 | −0.455% |
| search-etl-minisearch | 22 | 15 | 19 | 24.1955 | 20.3742 | 39.4625 | −0.21% |
| css-linter-postcss | 15 | 7 | 7 | 17.1394 | 13.0762 | 27.7914 | +0.35% |
| prettier-format-js | 52 | 29.5 | 28 | 57.9137 | 41.7697 | 54.7978 | −0.26% |
| async-sse-pipeline | 2.5 | 2 | 2.5 | **4.578** | 7.097 | 21.5193 | +0.18% |
| protocols-msgpack-xml-csv | 28 | 12.5 | 15 | 31.184 | 19.6797 | 35.7101 | +0.040% |
| spatial-delaunay-rbush | 19 | 9 | 10 | 20.6206 | 14.6259 | 29.9356 | −0.047% |
| exact3-shop-page | **0.1525** | 0.1565 | 0.231 | **4.0965** | 7.8695 | 22.273 | −0.105% |
| server-access-log | **0.329** | 0.337 | 0.538 | **6.3715** | 9.97 | 26.283 | +0.15% |
| server-position-feed | **0.524** | 0.536 | 0.6 | **8.0655** | 11.7115 | 26.7365 | +0.26% |

We changed the engine order and doubled the sample count on three short applications. Ibex won 3/3 on the repeat. The headline counts use the original comparison.

| Repeat with 72 samples | Ibex JIT (ms) | Bun (ms) | Node (ms) |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.1525 | 0.1580 | 0.2305 |
| server-access-log | 0.3290 | 0.3380 | 0.5370 |
| server-position-feed | 0.5265 | 0.5390 | 0.6060 |

### Paired runs and the effect of enabling field comparisons

Each mini ran eight paired rounds per fixed input and 48 per application. The two builds alternated first position for each input within pairs of rounds. All 2,752 timed launches matched the expected output and fuel. Peak one-minute load during the paired and peer runs was 3.98.

The repeat used fresh seeds and rotated three configurations through each position. We ran 12 rounds per mini on DeltaBlue and RayTrace and 24 on each application. Each estimate is the median change across complete rounds, with a 95% bootstrap interval from 4,000 resamples. Intervals describe individual comparisons across these two hosts and do not adjust for multiple comparisons.

| Change in CPU time | Original pairs (95% interval) | New pairs (95% interval) |
| --- | ---: | ---: |
| All eight fixed inputs | −0.35% (−0.47% to −0.25%) | — |
| DeltaBlue | −1.555% (−1.77% to −1.29%) | −1.69% (−1.925% to −1.44%) |
| RayTrace | +0.57% (+0.18% to +0.73%) | +0.70% (+0.30% to +0.85%) |
| All 13 applications | −0.098% (−0.13% to −0.049%) | −0.50% (−0.61% to −0.39%) |
| css-linter-postcss | +0.35% (+0.078% to +0.79%) | +0.19% (−0.11% to +0.525%) |
| server-position-feed | +0.26% (+0.045% to +0.45%) | −0.295% (−0.81% to +0.10%) |
| graphql-engine | −0.455% (−0.60% to −0.34%) | −0.66% (−0.85% to −0.52%) |
| prettier-format-js | −0.26% (−0.34% to −0.16%) | −0.32% (−0.42% to −0.25%) |
| react-dom-ssr | −0.40% (−0.55% to −0.29%) | −0.66% (−0.88% to −0.32%) |

Enabling the shortcut in the same executable changed DeltaBlue CPU time by **−1.26% (−1.54% to −1.09%)**. RayTrace has no qualifying method. We are [tracking its regression](../issues/closed/20261217-raytrace-uses-more-cpu-after-arm64.md). Comparing the same executable with the shortcut on and off gave −0.21% (−0.44% to +0.091%). With the shortcut disabled, the new executable differed from the control on RayTrace by +0.89% (+0.74% to +1.155%).

Across all 13 applications, the in-app timer changed by −0.27% (−0.55% to +0.005%) in the original comparison and −0.54% (−1.07% to 0.00%) on the repeat. The CPU column includes process startup.

Two generated scripts produced 3,600 identical output lines in the control JIT, the selected JIT with the shortcut enabled and disabled, the selected interpreter, Bun and Node. Ibex also matched fuel and partial output across 19 fuel budgets and a deadline run on each mini.

[Measurement data](results-js-engines-m6-jit.json) under `arm64FieldComparisons` include the per-run measurements, binary hashes, prototype results, compilation counts and correctness checks.

## Cached global reads on two M6 minis

[65b9a5a7](https://github.com/expo/ibex/commit/65b9a5a7567f2f245d2bec0128d589b96c548f6b) inlines the loop that follows a global load through a chain of cached object properties. This removes a helper call in the macOS ARM64 interpreter when built with JIT support. The shape and slot checks are unchanged. A miss still resumes at the first unread property.

After integrating the AOT change in [4a09d6a8](https://github.com/expo/ibex/commit/4a09d6a81c21f7f782cda2fe02dc2227c7de0dbd), we rebuilt the control on D and the new version on F. Both matched the measured executables byte for byte.

On M6 minis D and F, Ibex beat [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/v26.15.1/) on 2/8 V8-v7 tests, 4/13 application execution times and 6/13 whole-process times. E ran three additional prototypes during exploration. Concurrent work there ruled it out for the comparison.

V8-v7 scores are medians of six runs per engine. Higher is better. Each engine took each position once on each mini. Application figures are medians of the two machine medians, with 48 samples per standalone application and 36 per additional application. The last column compares process CPU against [9b43470e](https://github.com/expo/ibex/commit/9b43470ec2ed3dd2d0615e1a203e8913b37cf510) in a separate experiment using identical bytecode and fixed work. Negative values mean less CPU time.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 8,594.5 | 103,189.5 | 89,819 | −0.27% |
| DeltaBlue | 13,419 | 155,681.5 | 225,660.5 | −0.064% |
| Crypto | 43,448.5 | 168,662.5 | 121,172.5 | +0.057% |
| RayTrace | 33,246 | 354,011 | 250,338 | −0.32% |
| EarleyBoyer | 25,095 | 176,190.5 | 212,760 | −0.23% |
| RegExp | **49,508** | 43,955 | 28,818 | −0.014% |
| Splay | 26,973.5 | 71,801 | 48,642 | +0.34% |
| NavierStokes | **108,277.5** | 76,350 | 88,698.5 | −0.086% |
| Score | 29,673.5 | 119,243 | 106,096 | — |

### Application timings with inline global reads

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.25 | 9 | **8.1967** | 9.8665 | 27.7987 | −0.55% |
| react-dom-ssr | 16 | 9 | 12 | 20.0563 | 18.0727 | 35.0874 | −0.063% |
| edge-api-hono | **2** | 3 | 3 | **4.1768** | 8.3574 | 21.76 | +0.34% |
| graphql-engine | 21 | 14 | 14 | 25.2742 | 24.8496 | 38.6123 | +0.032% |
| search-etl-minisearch | 22 | 15 | 19 | 24.2161 | 20.5677 | 39.404 | −0.31% |
| css-linter-postcss | 15 | 7 | 7 | 17.2688 | 13.409 | 28.1866 | −0.099% |
| prettier-format-js | 52 | 30 | 28 | 57.8681 | 41.8591 | 54.74 | +0.008% |
| async-sse-pipeline | 3 | 2 | 2.5 | **4.6548** | 7.2032 | 21.6187 | −0.14% |
| protocols-msgpack-xml-csv | 28 | 13 | 14.5 | 31.16 | 19.7163 | 35.9249 | +0.011% |
| spatial-delaunay-rbush | 19 | 9 | 10.5 | 20.6894 | 14.7814 | 29.9682 | +0.007% |
| exact3-shop-page | **0.1515** | 0.154 | 0.2315 | **4.0585** | 7.9845 | 22.4895 | +0.30% |
| server-access-log | **0.326** | 0.338 | 0.538 | **6.382** | 10.0605 | 26.1975 | −0.28% |
| server-position-feed | **0.525** | 0.5375 | 0.6015 | **8.079** | 11.9345 | 27.048 | +0.29% |

We changed the engine order and doubled the sample count on three short applications. Ibex won 3/3 on the repeat. The headline counts use the original comparison.

| Repeat with 72 samples | Ibex JIT (ms) | Bun (ms) | Node (ms) |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.1520 | 0.1575 | 0.2310 |
| server-access-log | 0.3285 | 0.3365 | 0.5380 |
| server-position-feed | 0.5250 | 0.5380 | 0.5995 |

### Checking the earlier RayTrace regression

Each mini ran eight paired rounds per fixed input and 48 per application. The two builds alternated first position for each input within pairs of rounds. All 2,752 timed launches matched the expected output and fuel. One-minute load on F peaked at 5.26 during its first pairing. We retained that run separately and repeated the entire pairing with a fresh seed. Peak load across the retained comparisons was 3.50.

| Workload | Paired change (95% interval) | Separate repeat (95% interval) |
| --- | ---: | ---: |
| All eight fixed inputs | −0.205% (−0.33% to −0.072%) | — |
| RayTrace | −0.32% (−1.00% to −0.12%) | −0.69% (−0.87% to −0.43%) |
| Splay | +0.34% (+0.11% to +0.66%) | +0.39% (+0.31% to +0.535%) |
| All 13 applications | −0.055% (−0.11% to −0.021%) | +0.003% (−0.063% to +0.059%) |
| In-app time for 13 applications | −0.002% (−0.54% to +0.002%) | +0.001% (−0.002% to +0.004%) |

The table reports process CPU including startup except for the last row, which uses the application timer. Each estimate is the median change across complete rounds, with a 95% bootstrap interval from 4,000 resamples. Intervals describe individual comparisons across these two hosts without adjustment for multiple comparisons.

To check the [RayTrace regression](../issues/closed/20261217-raytrace-uses-more-cpu-after-arm64.md), we rotated three builds through all positions in 15 fresh rounds per mini. Relative to the executable from before field comparisons (`56762a7a`), the control changed CPU time by +0.26% (−0.036% to +0.54%) and the new build by **−0.21% (−0.82% to +0.23%)**. The gain over the control held on both machines. Against the older build, D measured +0.32% and F measured −1.00%.

We repeated [Splay](../issues/closed/20261217-splay-uses-more-cpu-after-inlining.md) and the 13 applications with 48 fresh pairs per mini. A trial on D that also handled numeric equality after a zero load recovered Splay but raised application CPU time by 0.18% against the control. We left it out.

Application execution time stayed flat overall. Across the two paired batches, the [shop page and position feed](../issues/20261217-shop-page-and-position-feed-slow.md) changed by +0.59% (+0.23% to +0.90%) and +0.22% (+0.071% to +0.32%) respectively. Both still beat Bun and Node in the separate comparison.

Two generated scripts produced 3,600 identical output lines in the control JIT, the selected JIT with and without GC stress, the selected interpreter, Bun and Node. The two JIT builds and the selected interpreter also matched fuel and partial output across 19 fuel budgets and a deadline run on each mini.

[Measurement data](results-js-engines-m6-jit.json) under `arm64GlobalChain` include samples, binary hashes, prototype results, compilation counts and correctness checks.

## Compact minor collection on two M6 minis

**December 17, 2026.** [2596474d](https://github.com/expo/ibex/commit/2596474d37e4520cbe0a5a1f206b29589ffcdd32) enables the four-slot record scanner on macOS ARM64 without the x86 prefetch instructions. The compact array scanner on this target also copies the entire backing allocation for packed doubles and advances past its pointer-free contents. The control is [e0e586fe](https://github.com/expo/ibex/commit/e0e586fe387489b2836e4737800bc9365a539c61). Both minis rebuilt the final release and reproduced the measured executable byte for byte.

| Workload | Paired change (95% interval) | Separate repeat (95% interval) |
| --- | ---: | ---: |
| All eight fixed inputs | −0.81% (−0.92% to −0.52%) | — |
| Splay | −6.48% (−6.73% to −6.16%) | −6.77% (−6.88% to −6.58%) |
| EarleyBoyer | −2.02% (−2.10% to −1.81%) | — |
| Richards | +0.37% (+0.030% to +0.70%) | +0.17% (−0.12% to +0.375%) |
| RayTrace | +0.15% (−0.36% to +0.83%) | +0.39% (+0.062% to +0.78%) |
| RegExp | +0.30% (+0.067% to +0.56%) | +0.20% (+0.073% to +0.42%) |
| NavierStokes | +0.45% (−0.41% to +1.13%) | +0.49% (+0.35% to +0.62%) |
| All 13 applications | +0.084% (+0.018% to +0.13%) | +0.074% (+0.035% to +0.12%) |
| Execution inside 13 applications | +0.001% (−0.004% to +0.54%) | +0.002% (−0.005% to +0.54%) |

The first run used 8 pairs per fixed workload and 48 per application on each mini. Each binary ran first once in every two rounds. Changes are medians of the ratios of process CPU times for the same work, with 95% bootstrap intervals over complete rounds. Only the last row uses the in-app timer. We checked fuel and output on all 2,752 timed launches. We repeated Richards and RayTrace with 12 pairs per mini, RegExp and NavierStokes with 36, and the applications with 64. Across the two application batches, CPU changed by +0.077% (+0.043% to +0.11%) and in-app time by +0.002% (−0.001% to +0.54%).

The [four fixed workloads that used more CPU](../issues/20261217-arm64-compact-collection-increases-cpu-on.md) were NavierStokes (+0.48%), RegExp (+0.21%), RayTrace (+0.35%) and Richards (+0.30%) when combining their first and repeat runs. Inside the applications, the shop page took 0.61% longer and the access log took 0.21% longer. The position feed was 0.34% faster.

We checked the [earlier Splay slowdown](../issues/closed/20261217-splay-uses-more-cpu-after-inlining.md) in 36 rounds per mini, rotating three builds so each ran first 12 times. Relative to the build before global reads were inlined (`9b43470e`), Splay CPU changed by −6.28% (−6.47% to −6.07%). All three builds consumed 8,197,471 fuel. The following diagnostic used six runs per build and mini with `--stats`. The last column sets `IBEX_GC_NO_RECORD_SCAN=1` on the selected binary. The number of minor collections stayed at 108 for Splay and 293 for EarleyBoyer.

| Median time in minor GC (ms) | Control | Selected | Selected with record scan off |
| --- | ---: | ---: | ---: |
| Splay | 68.16 | 54.05 | 59.74 |
| EarleyBoyer | 58.19 | 34.81 | 59.66 |

We also tried the double-array change on Linux x86-64 on 450b. Application CPU rose by 0.48% and the interval for the eight fixed workloads included zero. We limited the change to macOS ARM64. On 450b the final Linux release executable matched the control byte for byte.

### Engine comparison after the collector change

D and F each rotated Ibex JIT, [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/index.json) through three V8-v7 runs. E ran exploratory trials only because of concurrent simulator work. Higher V8-v7 scores are better. Bold entries beat both peers. The last column uses the fixed bytecode comparison with the control, where lower CPU time is better.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 8,571.5 | 103,772 | 90,149 | +0.37% |
| DeltaBlue | 13,422 | 155,268.5 | 221,759.5 | −0.44% |
| Crypto | 43,635 | 168,931.5 | 121,256.5 | −0.082% |
| RayTrace | 33,172 | 355,898 | 244,677 | +0.15% |
| EarleyBoyer | 24,947 | 176,440.5 | 214,827 | −2.02% |
| RegExp | **49,329.5** | 44,206.5 | 28,818 | +0.30% |
| Splay | 28,306 | 71,809.5 | 48,740 | −6.48% |
| NavierStokes | **107,515.5** | 76,201 | 88,729 | +0.45% |
| Score | 29,806.5 | 119,419.5 | 106,650 | — |

### Application timings with compact minor collection

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.1645** | 9.8675 | 27.9906 | 0.00% |
| react-dom-ssr | 16 | 9 | 12 | 20.0517 | 18.0353 | 35.0767 | +0.096% |
| edge-api-hono | **2** | 3 | 3 | **4.2066** | 8.343 | 21.9621 | +0.49% |
| graphql-engine | 21 | 14 | 14.5 | 25.2845 | 24.8455 | 38.9234 | −0.014% |
| search-etl-minisearch | 22 | 15 | 19 | 24.2238 | 20.5355 | 39.3495 | +0.16% |
| css-linter-postcss | 15 | 7 | 7 | 17.1807 | 13.2189 | 27.8521 | +0.15% |
| prettier-format-js | 52 | 29.5 | 28 | 57.9216 | 41.9484 | 54.62 | +0.009% |
| async-sse-pipeline | 2.5 | 2 | 3 | **4.5731** | 7.1785 | 21.5123 | −0.077% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.2255 | 19.7789 | 36.0472 | +0.044% |
| spatial-delaunay-rbush | 19 | 9 | 10.5 | 20.6738 | 14.7407 | 29.9787 | +0.15% |
| exact3-shop-page | **0.154** | 0.1565 | 0.2325 | **4.0645** | 8.0345 | 22.7065 | +0.26% |
| server-access-log | **0.329** | 0.338 | 0.538 | **6.3605** | 10.159 | 26.512 | +0.078% |
| server-position-feed | **0.526** | 0.5435 | 0.634 | **8.0915** | 12.0065 | 27.327 | −0.19% |

Each mini ran 48 samples per standalone application and 36 per additional application. The table uses the median of the two host medians for applications and the median of six scores per engine for V8-v7. Ibex won 6/13 whole-process comparisons. We repeated the three additional applications with 72 samples per mini and changed engine order.

| 72-sample repeat | Ibex JIT (ms) | Bun (ms) | Node (ms) |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.1535 | 0.1575 | 0.2315 |
| server-access-log | 0.3285 | 0.3380 | 0.5400 |
| server-position-feed | 0.5245 | 0.5375 | 0.6020 |

The [data](results-js-engines-m6-jit.json) under `arm64CompactScan` include hashes, per-host timings, run order, load, the Linux check and the discarded trials. Both minis passed heap, VM and compiler tests and Clippy. Ibex matched Node and Bun on 3,600 generated lines covering shared arrays, holes, mixed records, coercion and throwing getters. The control JIT, selected interpreter and selected JIT agreed on fuel and partial output for 19 fuel limits and a deadline run per mini.

## Packed call sites on two M6 minis

**December 17, 2026.** [b5ecc466](https://github.com/expo/ibex/commit/b5ecc4661cef03efdeac5cdb686fc17158b46fca) packs the bytecode position, instruction length, result register and argument count into one register. The ARM64 JIT passes the result pointer in another register. The call helper still checks the closure, module, stack space and fuel. Constructors keep their existing calling convention.

Against [1e676838](https://github.com/expo/ibex/commit/1e676838b493061ba867849994e3e7c0ec66007b), process CPU time across eight fixed inputs changed by **−0.865% (−0.96% to −0.69%)**. The first run used eight pairs per fixed input and 48 per application on each mini. D and F ran each binary first once per two rounds on identical bytecode. Within each round we compared total CPU time for the same work. Intervals use 4,000 bootstrap resamples of the paired rounds. A negative change means less time.

| Process CPU | First measurement | Including repeat |
| --- | ---: | ---: |
| All applications | +0.084% (+0.019% to +0.13%) | +0.085% (+0.043% to +0.11%) |
| Crypto | −0.345% (−0.38% to −0.25%) | −0.415% (−0.47% to −0.34%) |
| NavierStokes | −0.24% (−1.92% to +0.44%) | +0.22% (−0.22% to +0.54%) |
| RegExp | −0.31% (−0.35% to +0.056%) | −0.24% (−0.32% to −0.115%) |
| Splay | +0.34% (−0.20% to +0.84%) | +0.25% (+0.067% to +0.42%) |

The repeat added 64 pairs per application and 16 for each fixed input listed above per mini. Both batches together gave +0.53% (+0.002% to +0.54%) for total execution time measured inside the applications. That is about 0.99 ms over a 185 ms control median. Ten applications report whole milliseconds. The ratio of sums across all 224 pairs gave a smaller increase of 0.16%. [Application CPU costs](../issues/20261217-arm64-call-site-application-cpu.md) rose most on React TSX (+0.52%). The processor load on D briefly reached 5.50 after the applications finished. We repeated all 16 fixed pairs there and retained the first repeat separately in the data.

We rechecked the [earlier RayTrace slowdown](../issues/closed/20261217-raytrace-uses-more-cpu-after-arm64.md) against the saved executable from [56762a7a](https://github.com/expo/ibex/commit/56762a7ad0756a52a98b4ab5b9fa34b2ddbb8d77). Across 24 new pairs on each mini, CPU time fell 1.08% on D and 1.06% on F. The pooled change was −1.06% (−1.22% to −0.93%).

In a three-way rotation on D, E and F, the prototype changed total CPU time on Richards, DeltaBlue, RayTrace and EarleyBoyer by −0.71%. Pairing stack stores changed it by −0.30%. We kept the register version and checked field widths before setting up the call. A separate run of the final code on E overlapped simulator work and reached a one-minute load of 54.1. The tables exclude that run.

### V8-v7 scores with packed call sites

D and F each rotated Ibex JIT, [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/index.json) through three runs per engine. Higher scores are faster. Each cell gives the median of six scores. The last column in both tables gives the Ibex CPU change against the control in the first paired run.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 8,672 | 103,590 | 90,154 | −1.03% |
| DeltaBlue | 13,481.5 | 155,764.5 | 228,226 | −0.92% |
| Crypto | 43,840.5 | 168,607.5 | 121,302.5 | −0.345% |
| RayTrace | 33,283 | 354,529 | 243,271 | −0.93% |
| EarleyBoyer | 25,159 | 174,940.5 | 207,596.5 | −1.08% |
| RegExp | **49,466** | 43,729.5 | 28,650.5 | −0.31% |
| Splay | 28,489.5 | 71,036 | 48,618.5 | +0.34% |
| NavierStokes | **105,163.5** | 76,388 | 88,001.5 | −0.24% |
| Score | 29,899 | 119,102 | 105,851 | — |

### Application timings with packed call sites

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6.5 | 4.5 | 9 | **8.3216** | 9.9423 | 28.4722 | +0.55% |
| react-dom-ssr | 16 | 9 | 12 | 20.1178 | 18.0529 | 35.3256 | −0.075% |
| edge-api-hono | **2** | 3 | 3 | **4.3658** | 8.5371 | 22.4129 | −0.39% |
| graphql-engine | 21 | 14.5 | 14.5 | 25.569 | 25.2896 | 39.4573 | −0.081% |
| search-etl-minisearch | 22 | 15 | 19 | 24.3401 | 20.4663 | 39.3787 | +0.19% |
| css-linter-postcss | 15 | 7 | 7 | 17.2327 | 13.1919 | 27.6916 | +0.10% |
| prettier-format-js | 52 | 29.5 | 28 | 58.1522 | 41.9955 | 54.7262 | +0.20% |
| async-sse-pipeline | 2.75 | 2 | 2 | **4.6015** | 7.2189 | 21.6365 | +0.054% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.2003 | 19.8185 | 36.062 | −0.060% |
| spatial-delaunay-rbush | 19 | 9 | 10.25 | 20.7422 | 14.7354 | 29.9539 | +0.23% |
| exact3-shop-page | **0.152** | 0.157 | 0.231 | **4.1785** | 8.02 | 22.198 | −0.067% |
| server-access-log | **0.3275** | 0.3385 | 0.5385 | **6.413** | 10.056 | 26.2205 | +0.23% |
| server-position-feed | **0.5235** | 0.541 | 0.6025 | **8.12** | 11.8935 | 26.864 | −0.073% |

Each mini ran 48 samples per standalone application and 36 per additional application. The table gives the median of the two host medians. Ibex beat both peers on 2 of eight V8-v7 tests, 4 of 13 in-app times and 6 of 13 wall times. We repeated the three additional applications in a different engine order.

| 72-sample repeat | Ibex JIT (ms) | Bun (ms) | Node (ms) |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.1525 | 0.1580 | 0.2320 |
| server-access-log | 0.3285 | 0.3380 | 0.5345 |
| server-position-feed | 0.5245 | 0.5380 | 0.6005 |

The [data](results-js-engines-m6-jit.json) under `arm64CallSite` include hashes, samples, load, trial results and test counts. A separate diagnostic run across the 21 workloads reported 262,752 bytes of hot code before and 261,200 after, counting each function compilation. Both minis passed VM and compiler tests with and without GC stress. Linux x86-64 on 450b passed the VM and compiler suites and Clippy. Across 3,600 generated output lines, both JIT builds, the interpreter and the new JIT under GC stress matched Node and Bun. Ibex also agreed across 19 fuel budgets and one deadline per mini.

## Indexed method calls on two M6 minis

**December 17, 2026.** [ac0ca214](https://github.com/expo/ibex/commit/ac0ca214d4348883ee21f67747a980427238c09c) checks object identity when a loop reads an array element, compares it with an object to skip and calls a method on it. It also keeps methods that write named fields in their own frame on ARM64. Previously, a failed inlined store could restart a call whose entry fuel had already been charged. A counter that calls a method 2,048 times used 6,154 units with [2e49b5f4](https://github.com/expo/ibex/commit/2e49b5f46cc27c748b9d28db671a879dac520879). The new JIT matches the interpreter at 6,145 units with and without GC stress. With just one unit above the interpreter cost of each generated test, the old JIT stopped one output line early on both minis. The new JIT finished both tests.

Process CPU time changed by **−1.40% (−1.89% to −1.04%) on RayTrace** and −0.14% (−0.40% to −0.068%) across all eight fixed inputs. D and F ran eight pairs per fixed input and 48 per application on each mini. We alternated first position across consecutive pairs on identical bytecode. 95% intervals use 4,000 bootstrap resamples of the paired rounds. A negative change means less time.

| Process CPU | First measurement | Including repeat |
| --- | ---: | ---: |
| All applications | +0.12% (+0.075% to +0.16%) | +0.11% (+0.065% to +0.15%) |
| NavierStokes | −1.13% (−1.46% to −0.59%) | −1.13% (−1.295% to −1.04%) |
| RegExp | +1.34% (+1.02% to +1.55%) | +1.45% (+1.25% to +1.55%) |
| Richards | +0.23% (+0.075% to +0.45%) | +0.22% (+0.155% to +0.36%) |

The repeat added 64 pairs per application and 16 for each fixed input listed above per mini. Across both batches, total execution time measured inside the applications changed by +0.002% (0.00% to +0.54%). Ten applications report whole milliseconds. The shop page took 0.51% longer on its internal timer. RegExp used more CPU on each mini in both batches. The [regression issue](../issues/20261217-regexp-and-application-cpu-rise-after.md) tracks the affected workloads.

On mini E, a separate 18-round comparison measured −2.09% (−2.45% to −1.66%) on RayTrace against the original build and −1.89% (−2.17% to −1.54%) against the same executable with `IBEX_JIT_NO_INDEX_EQ=1`. That switch disables both indexed identity paths. E also compared the changes separately. The later five-way comparison reached a one-minute load of 87.6, so we discarded its timings and retained the raw observations for audit. We excluded E from the two-mini estimates and peer results.

### V8-v7 scores with indexed method calls

D and F each rotated Ibex JIT, [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/index.json) through three runs per engine. Higher scores are faster. Each cell gives the median of six scores. The last column in both tables gives the Ibex CPU change against the control in the first paired run.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 8,666.5 | 102,949.5 | 90,311.5 | +0.23% |
| DeltaBlue | 13,504.5 | 155,836.5 | 224,203 | +0.28% |
| Crypto | 43,710.5 | 168,809 | 121,237.5 | +0.084% |
| RayTrace | 34,042 | 353,493 | 243,308 | −1.40% |
| EarleyBoyer | 25,082 | 176,376.5 | 210,102 | +0.014% |
| RegExp | **48,418.5** | 44,319.5 | 29,002 | +1.34% |
| Splay | 28,302 | 71,869 | 48,715.5 | −0.12% |
| NavierStokes | **105,682.5** | 76,350 | 88,669 | −1.13% |
| Score | 29,846.5 | 119,282 | 106,133 | — |

### Application timings with indexed method calls

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.2197** | 9.8937 | 28.1259 | −0.13% |
| react-dom-ssr | 16 | 9 | 12 | 20.0064 | 18.0341 | 34.9987 | +0.235% |
| edge-api-hono | **2** | 3 | 3 | **4.2538** | 8.3847 | 22.0064 | +0.40% |
| graphql-engine | 21 | 14 | 14 | 25.3387 | 24.9 | 38.8226 | +0.23% |
| search-etl-minisearch | 22 | 15 | 19 | 24.2796 | 20.5898 | 39.4215 | −0.017% |
| css-linter-postcss | 15 | 7 | 7.5 | 17.6333 | 13.6961 | 28.4936 | +0.49% |
| prettier-format-js | 52 | 29.5 | 28 | 58.0522 | 41.9492 | 54.8348 | +0.043% |
| async-sse-pipeline | 2.75 | 2 | 3 | **4.6248** | 7.2162 | 21.5611 | +0.59% |
| protocols-msgpack-xml-csv | 28 | 12.5 | 14.75 | 31.2952 | 19.8366 | 36.0921 | +0.11% |
| spatial-delaunay-rbush | 19 | 9 | 11 | 20.7173 | 14.6946 | 29.8752 | −0.205% |
| exact3-shop-page | **0.153** | 0.1585 | 0.2325 | **4.0985** | 8.053 | 22.516 | −0.74% |
| server-access-log | **0.331** | 0.338 | 0.5395 | **6.4135** | 10.2235 | 26.6565 | −0.19% |
| server-position-feed | **0.5255** | 0.5385 | 0.605 | **8.1025** | 11.9185 | 26.917 | +0.022% |

Each mini ran 48 samples per standalone application and 36 per additional application. The table gives the median of the two host medians. Ibex beat both peers on 2 of eight V8-v7 tests, 4 of 13 in-app times and 6 of 13 wall times. We repeated the three additional applications in a different engine order.

| 72-sample repeat | Ibex JIT (ms) | Bun (ms) | Node (ms) |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.1540 | 0.1555 | 0.2315 |
| server-access-log | 0.3290 | 0.3390 | 0.5365 |
| server-position-feed | 0.5250 | 0.5400 | 0.6010 |

The [data](results-js-engines-m6-jit.json) under `arm64IndexedMethods` include hashes, samples, load, trial results and test counts. Diagnostic runs on the 21 workloads reported 261,200 bytes of hot code before and 266,112 after, counting each function compilation. Both minis passed VM and compiler tests with and without GC stress. Linux x86-64 on 450b passed the VM and compiler suites and Clippy. Across 3,600 generated output lines, both builds matched Node and Bun. The new JIT matched interpreter output, exit status and reported fuel across 19 fuel budgets and one deadline per mini.

## Direct entry on two M6 minis

**December 18, 2026.** [6555eabd](https://github.com/expo/ibex/commit/6555eabd57a6fffbbb111943d48aa81bc093fa30) lets compiled callers enter an installed function directly with zero, one or two arguments on macOS ARM64. The caller reads the current entry each time, checks the stack and fuel, and initializes the child frame before the call. A miss takes the existing helper path. Clang also keeps repeated instruction sequences in the VM’s dispatcher and C helpers at their use sites.

Against [16e647c2](https://github.com/expo/ibex/commit/16e647c2c5cb966e4d6884bbd4de24019e06397f), total process CPU time changed by **−0.22% (−0.505% to −0.068%) across eight fixed inputs**. D and F ran eight pairs per fixed input and 48 per application on each mini. We alternated first position across consecutive pairs on identical bytecode. Intervals use the middle 95% of 4,000 bootstrap resamples of the paired rounds. A negative change means less time.

| Process CPU | First measurement | Including repeat |
| --- | ---: | ---: |
| All applications | −0.18% (−0.24% to −0.12%) | −0.34% (−0.40% to −0.25%) |
| Crypto | +0.11% (−0.056% to +0.24%) | +0.12% (−0.021% to +0.24%) |
| EarleyBoyer | +1.89% (+1.65% to +2.01%) | +1.93% (+1.87% to +2.09%) |
| NavierStokes | +0.22% (−0.33% to +0.56%) | −0.009% (−0.22% to +0.38%) |
| Splay | +0.54% (+0.19% to +0.73%) | +0.57% (+0.31% to +0.705%) |

The repeat added 40 pairs per application and 10 for each fixed input listed above per mini. Both builds rotated with three controls so that each ran first equally often. Total execution time measured inside the applications changed by −0.008% (−0.54% to −0.004%) across both batches. Ten applications report whole milliseconds. GraphQL used 0.36% more CPU, and the position feed’s internal timer rose 0.11%. On D and F, enabling direct calls in the same executable raised EarleyBoyer CPU by 1.84% (+1.77% to +2.11%). The corresponding Splay interval included zero. We are [tracking these regressions](../issues/20261217-earleyboyer-splay-and-graphql-use-more.md).

We also reran the control from [before the indexed method change](../issues/20261217-regexp-and-application-cpu-rise-after.md). Against that earlier build, RegExp used 2.30% less CPU, Richards 3.59% less and RayTrace 1.70% less. Total application CPU fell 0.14%. GraphQL and React DOM SSR still took more CPU than that build.

### Separating the two changes

In an earlier four-way comparison, the direct-entry prototype changed CPU time by −1.35% across Richards, DeltaBlue, RayTrace and RegExp, and by +0.30% across the applications. Disabling Clang’s machine outliner alone changed those totals by +0.053% and −0.47%. Probing the first cache entry for a prototype method instead raised the fixed total by 0.77%. We dropped that prototype.

On a third mini, E, we rotated the original build, the selected build and the same executable with `IBEX_JIT_NO_ARM_ENTRY=1`. Against the disabled path, direct entry changed CPU time by −4.18% (−4.38% to −2.69%) on Richards and −1.305% (−1.585% to −0.85%) on DeltaBlue. E ran nine rounds per fixed input and 30 per application. Its peak one-minute load during this comparison was 3.09. E’s results are separate from all two-mini estimates.

### V8-v7 scores with direct entry

D and F each rotated Ibex JIT, [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/index.json) through three runs per engine. The median Ibex score rose 0.78% from 29,846.5 in the previous run. Seven individual scores rose and RayTrace fell 0.49%. These runs were separate from the paired CPU measurements. Higher scores are faster. Each cell gives the median of six scores. The last column in both tables gives the Ibex CPU change against the control in the first paired run.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 8,906.5 | 103,465 | 89,743 | −3.98% |
| DeltaBlue | 13,531 | 155,662 | 226,335 | −0.38% |
| Crypto | 43,846.5 | 168,671.5 | 121,172 | +0.11% |
| RayTrace | 33,874.5 | 355,306 | 243,382 | −0.105% |
| EarleyBoyer | 25,111.5 | 175,607 | 209,990 | +1.89% |
| RegExp | **50,651** | 44,252 | 28,605 | −3.49% |
| Splay | 28,351 | 71,159.5 | 81,479 | +0.54% |
| NavierStokes | **105,830.5** | 76,239.5 | 87,808.5 | +0.22% |
| Score | 30,079.5 | 119,199 | 111,428 | — |

### Application timings with direct entry

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.2559** | 10.0841 | 28.4983 | −0.21% |
| react-dom-ssr | 16 | 9.5 | 12.25 | 20.374 | 18.4277 | 35.6755 | +0.078% |
| edge-api-hono | **2** | 3 | 3 | **4.3779** | 8.9891 | 22.695 | −0.355% |
| graphql-engine | 21 | 14 | 14 | 25.7137 | 25.1285 | 39.1485 | +0.40% |
| search-etl-minisearch | 22 | 15 | 19 | 24.1418 | 20.5554 | 39.8404 | −0.99% |
| css-linter-postcss | 15 | 7 | 7 | 17.4755 | 13.6561 | 28.5841 | −0.96% |
| prettier-format-js | 52 | 29.5 | 28 | 58.2031 | 42.0175 | 54.9827 | +0.053% |
| async-sse-pipeline | 2 | 2 | 3 | **4.5604** | 7.1893 | 21.743 | −0.83% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.3141 | 19.8347 | 36.1394 | −0.42% |
| spatial-delaunay-rbush | 19 | 9 | 11 | 20.9849 | 15.1123 | 30.7725 | +0.14% |
| exact3-shop-page | **0.154** | 0.158 | 0.2345 | **4.0285** | 8.1455 | 23.152 | −0.40% |
| server-access-log | **0.328** | 0.338 | 0.5445 | **6.3455** | 10.1615 | 26.6435 | −0.84% |
| server-position-feed | **0.5285** | 0.543 | 0.639 | **8.0785** | 11.9675 | 27.799 | +0.23% |

Each mini ran 48 samples per standalone application and 36 per additional application. The table gives the median of the two host medians. Ibex beat both peers on 2 of eight V8-v7 tests, 4 of 13 in-app times and 6 of 13 wall times. We repeated the three additional applications in a different engine order.

| 72-sample repeat | Ibex JIT (ms) | Bun (ms) | Node (ms) |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.1530 | 0.1575 | 0.2325 |
| server-access-log | 0.3265 | 0.3390 | 0.5420 |
| server-position-feed | 0.5270 | 0.5425 | 0.6360 |

The [data](results-js-engines-m6-jit.json) under `arm64DirectEntry` include hashes, samples, load, trial results and test counts. The executable grew from 4,427,728 to 4,444,000 bytes. Across 21 diagnostic workloads the JIT generated 266,112 bytes of hot code before and 291,216 after, counting each function compilation.

D and F passed VM and compiler tests with and without GC stress. Linux x86-64 on 450b passed the VM and compiler suites and Clippy. Across 3,600 generated output lines, both builds matched Node and Bun. Ibex matched the interpreter across 19 fuel budgets and one deadline per mini. On E a separate test mixed argument counts, changed callees, threw exceptions and recursed. It matched Node and Bun on all 185 lines. Both JIT builds, the interpreter, the new JIT under GC stress and the same JIT with direct entry disabled agreed on output and fuel across 13 additional limits.

## Paired stores on two M6 minis

**December 18, 2026.** In [810748eb](https://github.com/expo/ibex/commit/810748eb3d862dce49ba6351bd415e353d961909), compiled calls on macOS ARM64 copy the arguments, then write undefined into four unused registers at a time. Two paired stores cover the first group. Subsequent pairs work backwards from the end of the frame. The stores may overlap inside the unused space. One to three registers still use single stores.

### Change against main

D and F compared the new build with [3561157a](https://github.com/expo/ibex/commit/3561157ae6d9f5b7c70443e3be2f50cce8640829). Each mini ran eight pairs per fixed input and 48 per application. Both builds had equal turns running first. The repeat added eight rounds per fixed input and 36 per application on each machine, with two more controls. Each binary occupied each position equally often. The same bytecode, checks and fuel totals applied to every run.

The table gives median changes in process CPU time and 95% intervals from 4,000 bootstrap resamples of complete paired rounds. A negative change means less time. For each total we first added up the times for all the inputs within each round.

| Process CPU | First measurement | Including repeat |
| --- | ---: | ---: |
| All applications | −0.37% (−0.44% to −0.32%) | −0.495% (−0.54% to −0.46%) |
| All eight fixed inputs | −3.31% (−3.53% to −3.02%) | −3.29% (−3.41% to −3.12%) |
| Richards | −5.74% (−6.61% to −5.56%) | −5.86% (−6.52% to −5.74%) |
| DeltaBlue | −1.36% (−1.68% to −1.07%) | −1.42% (−1.68% to −1.21%) |
| Crypto | −0.62% (−0.69% to −0.21%) | −0.41% (−0.62% to −0.32%) |
| RayTrace | −0.29% (−0.91% to −0.14%) | −0.26% (−0.89% to −0.16%) |
| EarleyBoyer | −7.91% (−8.10% to −7.845%) | −7.91% (−8.01% to −7.845%) |
| RegExp | +0.40% (+0.29% to +0.78%) | +0.53% (+0.40% to +0.76%) |
| Splay | −0.067% (−0.75% to +0.27%) | −0.080% (−0.37% to +0.14%) |
| NavierStokes | −0.15% (−0.71% to +0.32%) | −0.15% (−0.345% to +0.40%) |

The internal application timers changed by −0.54% (−0.54% to −0.009%) in total. Ten of them have whole-millisecond resolution. GraphQL used 0.55% less CPU and the position feed’s internal timer fell 0.39%. Spatial CPU rose 0.11% with an interval spanning zero. [RegExp CPU rose 0.53%](../issues/20261217-regexp-cpu-increases-after-arm64-paired.md). Its compiled function and 11 loop regions had the same sizes in both builds.

A separate repeat of the five uncertain results used 20 rounds per fixed input and 96 per application on each mini. RegExp still used 0.47% more CPU, Splay used 0.36% less and the spatial interval included zero. GraphQL used 0.71% less CPU. The position feed’s internal timer fell 0.39% against the immediate predecessor but rose 0.42% against the earlier control.

### Checking the cause

In the repeat, D and F also ran the same executable with `IBEX_JIT_NO_ARM_FILL=1`. Turning on paired stores changed CPU time by −7.86% (−7.90% to −7.67%) on EarleyBoyer, −3.78% (−3.89% to −3.54%) on Richards and −0.078% (−0.14% to +0.050%) across all applications.

The fourth executable was the original control from [before direct entry](#direct-entry-on-two-m6-minis), [16e647c2](https://github.com/expo/ibex/commit/16e647c2c5cb966e4d6884bbd4de24019e06397f). Against it, CPU time changed by −6.13% on EarleyBoyer, +0.017% on Splay and −0.12% on GraphQL. See the [earlier issue](../issues/20261217-earleyboyer-splay-and-graphql-use-more.md) for the full comparison.

### Selecting an implementation

D and F rotated the original build and four prototypes through five rounds per fixed input and 15 per application. This preliminary comparison used Richards, DeltaBlue, RayTrace, EarleyBoyer and Splay. E built the root-stack prototype. We excluded E from timing because its simulator load was high.

| Prototype | Five fixed inputs | All applications |
| --- | ---: | ---: |
| Paired stores with address updates | −3.78% | −0.33% |
| Paired stores at fixed offsets | −3.66% | −0.16% |
| Vector stores | −3.58% | −0.32% |
| Paired stores on the separate root stack | −0.31% | −0.38% |

### V8-v7 scores with paired stores

D and F rotated Ibex JIT, [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/index.json) through three runs per engine on each mini. Higher scores are faster. Each cell gives the median of six scores. The median Ibex score rose 0.99% from 30,079.5 in the previous run. Richards rose 6.05% and EarleyBoyer 0.62%. These are separate runs of the full suite. For EarleyBoyer the suite warms up and times each component separately, then takes a geometric mean. The paired CPU comparison runs 128 iterations of the two components together per process. In both tables the last column compares Ibex CPU time with the original build in the first paired measurement.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 9,445 | 103,406.5 | 90,143.5 | −5.74% |
| DeltaBlue | 13,656.5 | 154,851.5 | 220,377.5 | −1.36% |
| Crypto | 43,799.5 | 168,557 | 120,937.5 | −0.62% |
| RayTrace | 34,133 | 353,715 | 247,822 | −0.29% |
| EarleyBoyer | 25,266 | 176,484 | 209,067 | −7.91% |
| RegExp | **50,469** | 44,024.5 | 28,713 | +0.40% |
| Splay | 28,212.5 | 71,924 | 48,715 | −0.067% |
| NavierStokes | **106,106** | 76,350 | 88,180.5 | −0.15% |
| Score | 30,376.5 | 119,170 | 105,585.5 | — |

### Application timings with paired stores

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.5 | 9 | **8.1929** | 9.9455 | 28.0885 | −0.28% |
| react-dom-ssr | 16 | 9 | 12 | 20.0276 | 18.1526 | 35.1653 | −0.22% |
| edge-api-hono | **2** | 3 | 3 | **4.2384** | 8.5244 | 22.1372 | −0.19% |
| graphql-engine | 21 | 14 | 14 | 25.4359 | 24.9521 | 39.0054 | −0.43% |
| search-etl-minisearch | 22 | 15 | 19.5 | 24.0915 | 20.7607 | 39.8861 | −0.845% |
| css-linter-postcss | 15 | 7 | 7.5 | 17.2776 | 13.579 | 28.5056 | −0.38% |
| prettier-format-js | 52 | 29.5 | 28 | 58.0306 | 42.1448 | 54.9729 | −0.42% |
| async-sse-pipeline | 3 | 2 | 3 | **4.5888** | 7.2318 | 21.8061 | −0.14% |
| protocols-msgpack-xml-csv | 28 | 13 | 14.5 | 31.1001 | 19.8681 | 36.2497 | −0.435% |
| spatial-delaunay-rbush | 19 | 9 | 10 | 20.7693 | 14.7868 | 30.0661 | +0.31% |
| exact3-shop-page | **0.1525** | 0.158 | 0.232 | **4.1175** | 8.047 | 22.5605 | −0.17% |
| server-access-log | **0.324** | 0.338 | 0.537 | **6.359** | 10.121 | 26.198 | +0.14% |
| server-position-feed | **0.5245** | 0.5395 | 0.6115 | **8.1555** | 11.9465 | 26.7605 | −0.34% |

Each mini ran 48 samples per standalone application and 36 per additional application. We report the median of the two machine medians. Ibex beat both peers on 2 of eight V8-v7 tests, 4 of 13 in-app times and 6 of 13 wall times. We repeated the three additional applications in a different engine order.

| 72-sample repeat | Ibex JIT (ms) | Bun (ms) | Node (ms) |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.1530 | 0.1575 | 0.2315 |
| server-access-log | 0.3250 | 0.3390 | 0.5380 |
| server-position-feed | 0.5265 | 0.5365 | 0.6115 |

### Interpreter profile

We counted indirect interpreter dispatches in a separate build of the control on D. In Richards, function 32 accounted for 82.7% of those dispatches. In RayTrace, functions 82, 65 and 68 accounted for 84.1% together. In Splay, function 23 accounted for 82.5%. These percentages describe how often the interpreter selected an opcode. They exclude compiled code and direct handler jumps. Each of the 18 inputs reproduced its expected output and fuel total.

We then tried compiling 41 frequently interpreted functions individually with `IBEX_JIT_ONLY_FN`. The JIT emitted native code for 35. All runs preserved the output and fuel total. On the spatial app, the ARM64 backend declined function 82 because it could not emit `IsClosureFn`, a test of the callee’s identity. The diagnostic forces compilation and does not establish whether compiling that function would improve ordinary execution.

### Verification

The [data](results-js-engines-m6-jit.json) under `arm64PairedStores` include hashes, samples, load and test counts. Both executables were 4,444,000 bytes. Across 21 workloads the JIT generated 291,216 bytes of hot code before and 295,200 after, counting each function compilation.

D and F passed VM and compiler tests with and without GC stress. Linux x86-64 on 450b passed both suites and Clippy. Across 3,600 generated output lines, Ibex matched Node and Bun. Ibex matched the interpreter across 19 fuel budgets and one deadline per mini. A separate test varied the number of parameters across 34 functions. With a fixed JIT threshold of four and a check of the last missing argument, D compiled 32 of them with register counts from 9 to 135. The interpreter, both JIT builds, the new JIT under GC stress and the same executable with paired stores disabled agreed on output and fuel. Node and Bun produced the same output.

## Repeated literals on two M6 minis

**December 18, 2026.** In [bbc74b2c](https://github.com/expo/ibex/commit/bbc74b2cc5a90893ffd5d6eab5dd2d11cccf7b63), macOS ARM64 dispatch can share the immutable elements of repeated integer array literals, pack a returned pair into 24 bytes and reuse a recent concatenation after a string load. Each array keeps its own identity, length and properties. Element writes detach the backing storage. These paths require an installed JIT and a heap limit of at least 64 MiB. GC stress disables them.

### Change against main

M6 minis D and F compared the new build with [0ec54732](https://github.com/expo/ibex/commit/0ec54732966ed606ca17ec8cbdeee66644d0e9d0). Each mini ran eight pairs per fixed input and 48 per application. The repeat added six rounds per fixed input and 36 per application with a third configuration, the new binary with all three paths disabled by `IBEX_JIT_NO_ARM_LITERALS=1`. Each configuration occupied every position equally often. All runs used the same bytecode and checked the result and fuel.

The table gives median changes in process CPU time with 95% bootstrap intervals from 4,000 resamples of complete rounds. Lower is faster. We summed times within each round before comparing totals. The middle column includes both batches. The last column compares enabled with disabled in the repeat alone.

| Process CPU | First measurement | Including repeat | Enabled vs disabled |
| --- | ---: | ---: | ---: |
| All applications | +0.025% (−0.018% to +0.066%) | −0.10% (−0.14% to −0.042%) | +0.020% (−0.039% to +0.11%) |
| All eight fixed inputs | −0.58% (−0.67% to −0.51%) | −0.51% (−0.605% to −0.32%) | −0.46% (−0.64% to −0.31%) |
| Richards | −0.51% (−0.72% to −0.005%) | −0.087% (−0.49% to +0.13%) | +0.17% (−0.19% to +1.19%) |
| DeltaBlue | +0.53% (+0.024% to +1.10%) | +0.63% (+0.335% to +1.12%) | +0.54% (−0.41% to +0.95%) |
| Crypto | −0.029% (−0.27% to +0.11%) | −0.13% (−0.27% to −0.008%) | +0.021% (−0.14% to +0.15%) |
| RayTrace | +0.038% (−0.13% to +0.56%) | +0.48% (+0.008% to +0.60%) | +0.11% (−0.28% to +0.39%) |
| EarleyBoyer | −0.083% (−0.23% to +0.14%) | −0.095% (−0.22% to −0.024%) | −0.034% (−0.21% to +0.55%) |
| RegExp | −1.24% (−1.39% to −0.96%) | −1.17% (−1.32% to −1.05%) | +0.91% (+0.26% to +1.19%) |
| Splay | −15.34% (−15.69% to −14.92%) | −15.20% (−15.53% to −14.95%) | −15.78% (−16.01% to −14.91%) |
| NavierStokes | +0.54% (+0.31% to +1.05%) | +0.53% (+0.32% to +0.88%) | −0.31% (−0.78% to +0.097%) |

On Splay we then disabled one path at a time for 16 rounds per mini. Relative to the full change, CPU time changed by +9.15% (+8.73% to +9.37%) without shared array storage, +5.76% (+5.64% to +5.905%) without compact pairs and +4.62% (+4.27% to +4.81%) without concatenation reuse. Each comparison kept the other two paths enabled.

### Application changes and targeted repeats

Across all 13 in-app timers the combined change was +0.003% (0.00% to +0.005%). Ten timers have whole-millisecond resolution. For the selected rows below, we ran another 96 rounds per application and 16 per fixed input on each mini. This separate measurement also included [3561157a](https://github.com/expo/ibex/commit/3561157ae6d9f5b7c70443e3be2f50cce8640829), the control from before paired stores.

| Process CPU | Both full batches | Separate repeat | Enabled vs disabled in repeat | vs before paired stores |
| --- | ---: | ---: | ---: | ---: |
| protocols-msgpack-xml-csv | +1.14% (+1.02% to +1.28%) | +0.86% (+0.75% to +1.01%) | −0.054% (−0.17% to +0.077%) | +0.34% (+0.25% to +0.54%) |
| server-position-feed | +0.61% (+0.45% to +0.75%) | +0.28% (+0.18% to +0.43%) | +0.58% (+0.39% to +0.89%) | −0.19% (−0.32% to 0.00%) |
| async-sse-pipeline | +0.16% (−0.19% to +0.42%) | −0.50% (−0.76% to −0.26%) | +0.056% (−0.23% to +0.56%) | −0.70% (−1.05% to −0.44%) |
| server-access-log | +0.15% (+0.040% to +0.44%) | −0.13% (−0.30% to +0.11%) | +0.098% (−0.096% to +0.39%) | −0.245% (−0.38% to −0.049%) |
| graphql-engine | −1.08% (−1.17% to −0.99%) | −1.26% (−1.36% to −1.11%) | −0.032% (−0.25% to +0.048%) | −1.60% (−1.72% to −1.435%) |
| RegExp | −1.17% (−1.32% to −1.05%) | −1.28% (−1.48% to −1.07%) | +0.28% (+0.030% to +0.65%) | −0.65% (−0.81% to −0.33%) |
| DeltaBlue | +0.63% (+0.335% to +1.12%) | +0.71% (+0.50% to +0.87%) | −0.049% (−0.48% to +0.15%) | −0.92% (−1.19% to −0.65%) |
| NavierStokes | +0.53% (+0.32% to +0.88%) | +0.84% (+0.75% to +1.16%) | +0.20% (−0.19% to +0.49%) | +0.59% (+0.30% to +0.83%) |

The [protocol and feed regressions](../issues/20261218-protocol-parsing-and-position-feed-use.md) persisted in the separate repeat. The position feed and access log took 0.96% and 0.55% longer on their internal timers. The [earlier RegExp regression](../issues/20261217-regexp-cpu-increases-after-arm64-paired.md) recovered against the older build.

We ran the same executable under five settings for another 100 rounds per application per mini. Enabling the compact record path raised position feed execution time by 1.03% (+0.93% to +1.12%). Enabling the string probe raised access log time by 0.36% (+0.19% to +0.51%) and shop page time by 0.43% (+0.12% to +0.78%). Each comparison kept the other two paths enabled. On the protocol workload the CPU interval included zero for every switch. These comparisons measure the cost of checking eligibility as well as running a fast path.

### V8-v7 scores with repeated literals

D and F rotated Ibex JIT, [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/index.json) through three runs per engine on each mini. Each cell gives the median of six scores. Higher is faster. The median Ibex score rose 2.66% from 30,376.5 to 31,183. Splay rose from 28,212.5 to 33,391. These are separate runs of the full suite. In both tables the last column compares Ibex CPU time with the original build in the first paired measurement.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 9,473.5 | 103,915 | 89,986.5 | −0.51% |
| DeltaBlue | 13,633.5 | 155,870 | 231,991.5 | +0.53% |
| Crypto | 43,821 | 168,640 | 121,122.5 | −0.029% |
| RayTrace | 34,042 | 351,051 | 246,305 | +0.038% |
| EarleyBoyer | 25,470.5 | 176,718 | 208,008 | −0.083% |
| RegExp | **51,171.5** | 44,525 | 28,894.5 | −1.24% |
| Splay | 33,391 | 72,166.5 | 48,784.5 | −15.34% |
| NavierStokes | **106,328.5** | 76,350 | 88,476.5 | +0.54% |
| Score | 31,183 | 119,617.5 | 106,412 | — |

### Application timings with repeated literals

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.5 | 9 | **8.1396** | 9.9237 | 28.1023 | −0.088% |
| react-dom-ssr | 16 | 9 | 12 | 19.974 | 18.0984 | 35.0194 | +0.058% |
| edge-api-hono | **2** | 3 | 3 | **4.2717** | 8.7921 | 22.3062 | −0.34% |
| graphql-engine | 21 | 14 | 14 | 25.1697 | 24.9048 | 38.9147 | −1.01% |
| search-etl-minisearch | 22 | 15 | 19 | 23.9277 | 20.6217 | 39.5986 | −0.105% |
| css-linter-postcss | 15 | 7 | 7 | 17.0444 | 13.269 | 27.794 | −0.46% |
| prettier-format-js | 52 | 30 | 28 | 58.0281 | 42.1433 | 54.8319 | −0.19% |
| async-sse-pipeline | 2.5 | 2 | 3 | **4.6611** | 7.3679 | 21.9906 | +0.68% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.4402 | 19.8159 | 36.1522 | +1.25% |
| spatial-delaunay-rbush | 19 | 9 | 10.5 | 20.7689 | 14.7513 | 30.1531 | +0.047% |
| exact3-shop-page | **0.153** | 0.158 | 0.232 | **4.1245** | 8.0015 | 22.4145 | +0.23% |
| server-access-log | **0.326** | 0.3395 | 0.5425 | **6.363** | 10.072 | 26.3285 | +0.45% |
| server-position-feed | **0.5305** | 0.5365 | 0.615 | **8.148** | 11.835 | 27.004 | +0.78% |

Each mini ran 48 samples per standalone application and 36 per additional application. Each time is the median of the two machine medians. Ibex beat both peers on 2 of eight V8-v7 tests, 4 of 13 in-app times and 6 of 13 wall times. The three additional applications ran again with a different engine order.

| 72-sample repeat | Ibex JIT (ms) | Bun (ms) | Node (ms) |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.1520 | 0.1580 | 0.2310 |
| server-access-log | 0.3265 | 0.3385 | 0.5375 |
| server-position-feed | 0.5310 | 0.5390 | 0.6135 |

### Selection and verification

D tried admitting more callers, E tried compiling callback targets and F tried more constructors. A broader admission rule on D changed fuel on the protocol workload. We discarded it and [reproduced the difference](../issues/closed/20261217-arm64-jit-drops-two-fuel-ticks.md) on the original build by forcing compilation of one function. A separate prototype that packed two-field objects reduced Splay CPU time by 5.77% on D. Sharing integer literals alone saved 6.18% on F. D and F tested a concatenation variant from E after simulator load rose on E.

The [data](results-js-engines-m6-jit.json) under `arm64RepeatedLiterals` include hashes, samples, load and test counts. The control was 4,444,000 bytes and the new binary was 4,444,016 bytes. Both minis passed VM and compiler tests with and without GC stress. Linux x86-64 on 450b passed both suites and Clippy.

Ibex matched Node and Bun on 3,600 generated output lines and on a separate 240-line test of array mutation and object identity on both minis. For each of 19 fuel budgets and one deadline per mini, both JIT builds matched the interpreter on exit status, output and fuel spent when reported.

## Recursive records on two M6 minis

**December 18, 2026.** In [eb11f88e](https://github.com/expo/ibex/commit/eb11f88e38914455304fb4f46f624abec9df6426), the macOS ARM64 JIT can allocate a bounded binary tree in one reservation. Each object and array has its own identity. Leaves share an immutable string and an array backing store until an element changes. The compiler verifies both recursive calls, and the runtime checks the current global function, input values, templates, stack space and fuel before it reserves memory. The ordinary object path now checks the first store before reading template and JIT flags.

### Change against main

M6 minis D and F compared the new build with [ef2ba68c](https://github.com/expo/ibex/commit/ef2ba68ca7f9918cbcee72a40b3d91c094fc4d40). Each mini ran eight pairs per fixed input and 48 per application. The repeat added six rounds per fixed input and 36 per application with a third configuration, the new binary with `IBEX_JIT_NO_RECORD_TREE=1`. The switch disables tree construction and leaves the store check in place. Each configuration occupied every position equally often. All runs used identical bytecode and checked the result and fuel.

The table gives median changes in process CPU time with 95% bootstrap intervals from 4,000 resamples of complete rounds. Lower is faster. We summed times within each round before comparing totals. The middle column includes both batches. The last column compares enabled with disabled in the repeat alone.

| Process CPU | First measurement | Including repeat | Enabled vs disabled |
| --- | ---: | ---: | ---: |
| All applications | +0.043% (−0.034% to +0.082%) | −0.13% (−0.16% to −0.070%) | −0.020% (−0.10% to +0.033%) |
| All eight fixed inputs | −1.53% (−1.64% to −1.26%) | −1.495% (−1.60% to −1.415%) | −1.34% (−1.52% to −1.08%) |
| Richards | −0.022% (−0.16% to +0.44%) | +0.058% (−0.13% to +0.45%) | +0.19% (+0.035% to +0.50%) |
| DeltaBlue | −0.39% (−0.78% to −0.053%) | −0.28% (−0.61% to +0.15%) | +0.26% (−0.18% to +0.67%) |
| Crypto | −0.012% (−0.12% to +0.14%) | −0.001% (−0.11% to +0.13%) | −0.052% (−0.22% to +0.17%) |
| RayTrace | −0.32% (−0.65% to −0.023%) | −0.375% (−0.62% to −0.20%) | −0.006% (−0.32% to +0.58%) |
| EarleyBoyer | +0.27% (+0.066% to +0.41%) | +0.20% (+0.10% to +0.32%) | −0.030% (−0.55% to +0.064%) |
| RegExp | +0.715% (+0.22% to +1.14%) | +0.98% (+0.57% to +1.39%) | +0.96% (+0.41% to +1.43%) |
| Splay | −38.43% (−38.98% to −38.13%) | −38.61% (−38.91% to −38.26%) | −38.45% (−38.73% to −38.23%) |
| NavierStokes | +0.25% (−0.18% to +0.53%) | +0.20% (+0.001% to +0.49%) | +0.33% (−0.62% to +0.79%) |

In a separate 24 rounds on each mini, Splay CPU time changed by −38.70% (−38.82% to −38.55%) against the control, −38.45% (−38.65% to −38.33%) against the same executable with tree construction disabled and −15.84% (−16.00% to −15.655%) against the same executable restricted to nursery allocation for these trees.

### Application changes and targeted repeats

Across all 13 in-app timers the combined change was −0.003% (−0.54% to 0.00%). Ten timers have whole-millisecond resolution. For the selected rows below, we ran another 96 rounds per application and 16 per fixed input on each mini. This separate measurement also included [0ec54732](https://github.com/expo/ibex/commit/0ec54732966ed606ca17ec8cbdeee66644d0e9d0), the control from before repeated literal reuse.

| Process CPU | Both full batches | Separate repeat | Enabled vs disabled in repeat | vs before repeated literals |
| --- | ---: | ---: | ---: | ---: |
| css-linter-postcss | +0.44% (+0.22% to +0.53%) | +0.19% (+0.063% to +0.355%) | −0.030% (−0.11% to +0.11%) | −0.042% (−0.22% to +0.054%) |
| graphql-engine | +0.072% (−0.062% to +0.24%) | +0.004% (−0.11% to +0.098%) | +0.14% (−0.024% to +0.27%) | −0.87% (−0.98% to −0.75%) |
| prettier-format-js | +0.13% (+0.027% to +0.21%) | +0.062% (+0.010% to +0.14%) | −0.11% (−0.17% to −0.031%) | −0.13% (−0.20% to −0.078%) |
| react-tsx-native | +0.18% (+0.063% to +0.345%) | −0.46% (−0.65% to −0.15%) | +0.14% (−0.16% to +0.49%) | −0.56% (−0.84% to −0.315%) |
| react-dom-ssr | −0.033% (−0.17% to +0.14%) | −0.18% (−0.30% to −0.048%) | +0.010% (−0.11% to +0.24%) | −0.068% (−0.21% to +0.013%) |
| protocols-msgpack-xml-csv | −0.75% (−0.91% to −0.585%) | −0.83% (−1.00% to −0.64%) | −0.050% (−0.19% to +0.14%) | +0.385% (+0.28% to +0.47%) |
| server-access-log | −0.345% (−0.58% to −0.12%) | −0.72% (−0.965% to −0.50%) | −0.18% (−0.44% to +0.15%) | −0.23% (−0.44% to −0.010%) |
| server-position-feed | −0.71% (−0.92% to −0.51%) | −1.05% (−1.19% to −0.80%) | −0.022% (−0.265% to +0.315%) | −0.155% (−0.32% to +0.029%) |
| RegExp | +0.98% (+0.57% to +1.39%) | +0.84% (+0.69% to +1.18%) | +0.265% (+0.059% to +0.52%) | −0.37% (−0.495% to −0.28%) |
| EarleyBoyer | +0.20% (+0.10% to +0.32%) | +0.20% (+0.079% to +0.29%) | +0.044% (−0.092% to +0.11%) | +0.10% (+0.034% to +0.23%) |
| NavierStokes | +0.20% (+0.001% to +0.49%) | −0.050% (−0.33% to +0.365%) | +0.009% (−0.22% to +0.21%) | +0.69% (+0.45% to +0.98%) |
| DeltaBlue | −0.28% (−0.61% to +0.15%) | −0.58% (−0.85% to −0.13%) | −0.080% (−0.165% to +0.055%) | +0.22% (+0.013% to +0.55%) |

The [earlier protocol and feed issue](../issues/20261218-protocol-parsing-and-position-feed-use.md) also tracks the access log. Against the older build, in-app times changed by +0.064% (−0.049% to +0.20%) on the position feed and +0.45% (+0.26% to +0.53%) on the access log.

[PostCSS, Prettier and EarleyBoyer](../issues/20261218-postcss-and-prettier-cpu-increase-after.md) used slightly more CPU in both comparisons with the immediate control. [RegExp](../issues/20261217-regexp-cpu-increases-after-arm64-paired.md) also took longer. Its separate 48-round repeat per mini measured +0.368% (+0.236% to +0.565%) against the control. In the same executable the change was −0.037% (−0.114% to +0.103%) against the disabled setting and −0.043% (−0.130% to +0.072%) against an unused variable of the same length. This repeat found no clear difference between switch settings.

### V8-v7 scores with recursive records

D and F rotated Ibex JIT, [Bun 1.4.5](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.5) and [Node 26.15.1](https://nodejs.org/dist/index.json) through three runs per engine on each mini. Each cell gives the median of six scores. Higher is faster. The median Ibex score rose 4.70% from 31,183 to 32,648. Splay rose from 33,391 to 48,723.5. These are separate runs of the full suite. In both tables the last column compares Ibex CPU time with the original build in the first paired measurement.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 9,422 | 103,253 | 90,090.5 | −0.022% |
| DeltaBlue | 13,673.5 | 153,803.5 | 228,649.5 | −0.39% |
| Crypto | 43,880.5 | 168,720 | 121,109.5 | −0.012% |
| RayTrace | 34,224 | 352,050 | 249,672 | −0.32% |
| EarleyBoyer | 25,644.5 | 175,873.5 | 212,858.5 | +0.27% |
| RegExp | **50,605.5** | 44,912 | 28,849.5 | +0.715% |
| Splay | 48,723.5 | 71,296 | 115,150.5 | −38.43% |
| NavierStokes | **105,512.5** | 76,350 | 88,595 | +0.25% |
| Score | 32,648 | 119,073.5 | 118,025.5 | — |

### Application timings with recursive records

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.154** | 9.8817 | 27.9263 | +0.37% |
| react-dom-ssr | 16 | 9 | 12 | 20.0457 | 17.9792 | 35.1236 | +0.22% |
| edge-api-hono | **2** | 3 | 3 | **4.2131** | 8.3229 | 21.9536 | +0.24% |
| graphql-engine | 21 | 14 | 14 | 25.2328 | 24.7718 | 38.8802 | +0.29% |
| search-etl-minisearch | 22 | 15 | 19 | 23.8541 | 20.512 | 39.3237 | −0.019% |
| css-linter-postcss | 15 | 7 | 7 | 17.0658 | 13.2446 | 27.5931 | +0.50% |
| prettier-format-js | 52 | 29.75 | 28 | 57.9842 | 41.8637 | 54.6823 | +0.21% |
| async-sse-pipeline | 2 | 2 | 3 | **4.5794** | 7.1861 | 21.6393 | +0.365% |
| protocols-msgpack-xml-csv | 28 | 13 | 14.75 | 31.2085 | 19.7951 | 35.9697 | −0.55% |
| spatial-delaunay-rbush | 19 | 9 | 10.25 | 20.7435 | 14.7092 | 29.8922 | −0.095% |
| exact3-shop-page | **0.153** | 0.157 | 0.2325 | **4.1905** | 7.9635 | 22.319 | +0.087% |
| server-access-log | **0.327** | 0.3385 | 0.541 | **6.421** | 10.0865 | 26.1945 | −0.039% |
| server-position-feed | **0.5265** | 0.5385 | 0.612 | **8.1815** | 11.8655 | 26.84 | −0.45% |

Each mini ran 48 samples per standalone application and 36 per additional application. Each time is the median of the two machine medians. Ibex beat both peers on 2 of eight V8-v7 tests, 4 of 13 in-app times and 6 of 13 wall times. The three additional applications ran again with a different engine order.

| 72-sample repeat | Ibex JIT (ms) | Bun (ms) | Node (ms) |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.1535 | 0.1585 | 0.2315 |
| server-access-log | 0.3275 | 0.3385 | 0.5365 |
| server-position-feed | 0.5270 | 0.5380 | 0.6125 |

### Variation in Splay scores

Node scored below 49,000 in two runs and above 115,000 in the other four. All six runs count toward the median. Ibex trailed Bun on both machines.

| Splay | Ibex JIT | Bun | Node |
| --- | ---: | ---: | ---: |
| D, run 1 | 48,601 | 71,372 | 115,073 |
| D, run 2 | 48,479 | 71,200 | 48,797 |
| D, run 3 | 48,992 | 73,122 | 115,448 |
| F, run 1 | 48,675 | 70,704 | 115,611 |
| F, run 2 | 49,106 | 72,788 | 115,228 |
| F, run 3 | 48,772 | 71,220 | 48,283 |

### Selection and verification

The first build waited for both prototypes to leave the nursery. D tried allowing nursery batches earlier. F also moved the first store check ahead of the template flags. In separate Splay traces, exits at function 23’s entry fell from 97,378 to 1,604 on both machines. When both minis tested both builds, the earlier allocation alone cost 2.89% and 3.08% in application CPU. With the reordered check those changes were +0.013% and +0.129%. Both builds reduced Splay CPU by about 39%. A debug collection test exposed a read of an uninitialized interior header. The final build writes by offset from the initialized string. The tables above exclude the exploratory builds.

In diagnostic runs, Splay gained one compiled function with 48 bytes of machine code. The other 20 workloads had the same counts of compiled functions, code bytes and traced exits in both builds. These counts alone cannot identify what caused a timing change.

The [data](results-js-engines-m6-jit.json) under `arm64RecordTrees` include hashes, samples, load and test counts. The control was 4,444,016 bytes and the new binary was 4,460,544 bytes. Both minis passed VM and compiler tests with and without GC stress. Linux x86-64 on 450b passed both suites and Clippy.

Ibex matched Node and Bun on 3,600 generated output lines and on a separate 240-line test of recursive trees, coercion, array mutation and global rebinding on both minis. For each of these two programs, each mini also tested 19 fuel budgets and one deadline. Both JIT builds matched the interpreter on exit status, output and fuel spent when reported.

## ARM64 arithmetic and closure guards on three M6 minis

**December 18, 2026.** [The change](https://github.com/expo/ibex/commit/0bb4877c827e515928944aa2f4dd8d7c23b80f21) checks a closure’s module and function before continuing through an inlined call. It also computes remainders for small nonnegative dividends with positive integer constant divisors and gives floating-point arithmetic results priority in the register allocator. In the spatial workload the geometry loop exited compiled code nine times at the call to its numerical predicate on [the control](https://github.com/expo/ibex/commit/15e8ba9ce18525f2b344f9343ae2558348118c0a). We observed no exits there on the new build. Both spent 888,601 fuel and produced the same triangulation and query checks.

### Change against main on the same inputs

Minis D, E and F ran 48 pairs per application and eight pairs per fixed input. A second run added the new executable with all three changes disabled, rotating the order over 36 rounds per application and six per fixed input. Each launch used the same bytecode as its control. All checks and fuel totals matched. After the peer comparison, E’s one-minute load reached 84.71. The tables use all three minis for the first run and peer scores, then D and F for later timings. This gives 216 pairs per application and 36 per fixed input. Including E in the second run changes the estimated spatial CPU reduction from 22.52% to 22.53%.

Values are median changes in process CPU time with 95% bootstrap intervals over 4,000 resamples of complete rounds. Each total compares the sum of times in a round with the control sum for that round. Negative values mean less CPU time. The last column compares settings in the same executable during the second run.

| Workload | Paired run | Both runs | Enabled vs disabled |
| --- | ---: | ---: | ---: |
| All applications | −2.02% (−2.07% to −1.99%) | −2.12% (−2.17% to −2.085%) | −2.07% (−2.16% to −2.01%) |
| Spatial | −22.425% (−22.525% to −22.37%) | −22.52% (−22.60% to −22.425%) | −22.48% (−22.725% to −22.37%) |
| All eight fixed inputs | −0.11% (−0.28% to +0.010%) | −0.10% (−0.23% to +0.010%) | −0.595% (−0.70% to −0.29%) |
| NavierStokes | −12.00% (−12.54% to −11.47%) | −12.23% (−12.52% to −11.60%) | −12.11% (−12.43% to −12.01%) |
| RayTrace | −0.80% (−1.06% to −0.64%) | −0.79% (−1.00% to −0.64%) | −0.69% (−1.305% to −0.32%) |
| Richards | +1.105% (+0.50% to +1.57%) | +1.38% (+1.02% to +1.59%) | −0.073% (−0.32% to +0.19%) |
| EarleyBoyer | +0.36% (+0.23% to +0.42%) | +0.39% (+0.33% to +0.43%) | −0.054% (−0.22% to +0.14%) |
| Splay | +0.53% (+0.13% to +1.01%) | +0.60% (+0.19% to +1.10%) | +0.30% (−0.49% to +1.23%) |

In a separate run, each comparison below disables one change in the same executable. D and F each rotated through five configurations over 40 spatial rounds and 20 NavierStokes rounds. The other two optimizations stayed enabled.

| Enabled vs one change disabled | Spatial CPU | NavierStokes CPU |
| --- | ---: | ---: |
| Constant remainder | −28.43% (−28.60% to −28.17%) | −0.32% (−0.41% to −0.028%) |
| Closure guard | −13.64% (−13.97% to −13.31%) | −0.21% (−0.39% to −0.078%) |
| Arithmetic register priority | −2.72% (−3.04% to −2.60%) | −12.44% (−12.655% to −12.18%) |

The [regression notes](../issues/20261218-richards-and-earleyboyer-use-more-cpu.md) cover the smaller increases. In a separate 12-round repeat on one mini per fixed workload, Richards changed by +1.575%, EarleyBoyer by +0.30%, DeltaBlue by −0.16% and Splay by +1.33%.

### Peer comparison with the ARM64 arithmetic changes

Each mini ran V8-v7 three times per engine, rotating the launch order. Higher scores are better. The table gives the median of nine scores for each row. Applications use the median of the three per-host medians, with 48 samples per standalone application and 36 per server or shop application. Bun 1.4.5 and Node 26.15.1 ran the same JavaScript. The CPU column compares Ibex with its control across both runs, using fixed inputs for V8-v7 and the same application bytecode for each pair.

| V8-v7 | Ibex JIT | Bun | Node | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: |
| Richards | 9,299 | 103,325 | 90,062 | +1.38% |
| DeltaBlue | 13,660 | 155,562 | 231,082 | +0.27% |
| Crypto | 43,874 | 168,693 | 121,155 | +0.17% |
| RayTrace | 34,483 | 351,347 | 244,048 | −0.79% |
| EarleyBoyer | 25,237 | 176,589 | 205,854 | +0.39% |
| RegExp | **50,651** | 44,503 | 28,696 | −0.25% |
| Splay | 49,318 | 71,652 | 48,895 | +0.60% |
| NavierStokes | **122,133** | 76,350 | 89,040 | −12.23% |
| Score | 33,192 | 119,197 | 106,739 | — |

### Application timings with the ARM64 arithmetic changes

Execution and whole-process wall time are in milliseconds. Lower is faster. Bold Ibex values beat both peers. Ibex loads precompiled bytecode. The wall times exclude the work of compiling that bytecode.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | Ibex CPU Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.1562** | 9.8518 | 28.2024 | −0.62% |
| react-dom-ssr | 16 | 9 | 12 | 20.0811 | 17.9199 | 34.8694 | −0.14% |
| edge-api-hono | **2** | 3 | 3 | **4.229** | 8.3417 | 21.827 | −0.38% |
| graphql-engine | 21 | 14 | 14 | 25.3688 | 24.9737 | 39.0323 | +0.10% |
| search-etl-minisearch | 22 | 15 | 19 | 23.9769 | 20.5217 | 39.3676 | +0.28% |
| css-linter-postcss | 15 | 7 | 7 | 17.138 | 13.2203 | 28.1697 | −0.074% |
| prettier-format-js | 52 | 30 | 28 | 57.9543 | 41.8678 | 54.7436 | −0.21% |
| async-sse-pipeline | 3 | 2 | 3 | **4.6372** | 7.2008 | 22.0388 | −0.45% |
| protocols-msgpack-xml-csv | 28 | 12 | 14.5 | 31.1964 | 19.6984 | 35.8255 | −0.047% |
| spatial-delaunay-rbush | 14 | 9 | 11 | 16.2046 | 14.7033 | 30.0341 | −22.52% |
| exact3-shop-page | **0.153** | 0.157 | 0.233 | **4.174** | 7.936 | 22.686 | −0.21% |
| server-access-log | **0.326** | 0.338 | 0.532 | **6.417** | 10.041 | 26.063 | −0.335% |
| server-position-feed | **0.528** | 0.537 | 0.612 | **8.202** | 11.833 | 26.682 | −0.037% |

Ibex beat both peers on 6/13 whole-process application timings. A separate 72-sample repeat with a different engine order produced these execution times in milliseconds.

| Application | Ibex JIT | Bun | Node |
| --- | ---: | ---: | ---: |
| exact3-shop-page | 0.152 | 0.159 | 0.231 |
| server-access-log | 0.325 | 0.337 | 0.539 |
| server-position-feed | 0.527 | 0.537 | 0.612 |

Node’s Splay scores split into two groups. Four runs exceeded 115,000 and five were below 49,000. The median alone gives little evidence about the relative speed of Ibex and Node on Splay. Bun beat Ibex in every round.

| Mini | Ibex Splay | Bun Splay | Node Splay |
| --- | ---: | ---: | ---: |
| D | 48,520 / 49,514 / 49,392 | 73,562 / 71,623 / 71,652 | 115,147 / 115,293 / 48,781 |
| E | 48,675 / 49,237 / 49,652 | 69,610 / 71,794 / 70,679 | 48,560 / 48,666 / 47,297 |
| F | 49,001 / 50,174 / 49,318 | 74,271 / 70,742 / 71,826 | 115,717 / 48,895 / 115,513 |

### Verification of arithmetic and call exits

The JIT and interpreter agreed with Node and Bun on 24,576 numeric and callback outputs and 5,400 additional outputs covering object and method changes. We also compared status, output and fuel at 19 fuel budgets and one deadline per program per mini. Native tests cover mismatched modules and function IDs, negative zero, fractional dividends, subnormals, infinities and the unsigned 32-bit boundary.

The [data](results-js-engines-m6-jit.json) under `arm64SpatialArithmetic` include the samples, hashes, checks and test counts. Use `quietRepeat` for the estimates above. The raw data also retain the runs on E. The highest one-minute load sampled every six seconds during the initial pairing and peer runs was 2.86 on a 12-core mini. The ARM64 tests included 176 SSA and 249 VM cases with and without GC stress. The x86-64 build passed 878 SSA tests and 249 VM tests with the JIT enabled. Both targets passed Clippy.

## ARM64 type checks and EarleyBoyer

**December 18, 2026.** [The change](https://github.com/expo/ibex/commit/1669f1dcd79a2ba4209f852c8407c26421cccd3c) corrects ARM64 JIT branches for `typeof` tests on objects, functions, symbols and bigints. On macOS it also inlines a verified one-argument predicate after checking the live closure and space for the guest frame. A guarded write to an existing overflow slot can stay in compiled code after the call. On EarleyBoyer, the hot part of function 387 shrank from 6,192 bytes to 5,648 bytes. Fuel stayed at 126,839,197.

### Paired runs against main

Minis D and F rotated three configurations over identical bytecode. We compared [the control](https://github.com/expo/ibex/commit/110180f35d5261bf96a5c749c5009e8eb58ec7d4), the new build and the new build with `IBEX_JIT_NO_ARM_TYPE_LEAF=1`. The switch disables prediction and retains the branch fix and stores. Each mini ran 48 rounds for all 13 apps and nine rounds for all eight fixed inputs. Each then repeated 30 rounds for all apps and 12 rounds for EarleyBoyer, Richards and Splay. All output checks and fuel totals matched. E handled diagnostics and correctness tests because other work raised its load. D and F peaked at 2.97 and 2.48 one-minute load during the timed runs.

The table reports median changes in process CPU time with 95% bootstrap intervals over 4,000 resamples of paired rounds. Totals compare the sums within each round. The eight-input total uses only complete rounds.

| Workload | Rounds | Against control | Against prediction disabled |
| --- | ---: | ---: | ---: |
| All eight fixed inputs | 18 | −0.996% (−1.150% to −0.810%) | −1.197% (−1.278% to −1.062%) |
| EarleyBoyer | 42 | −4.650% (−4.793% to −4.564%) | −4.989% (−5.199% to −4.929%) |
| Richards | 42 | +1.270% (+1.070% to +1.504%) | +0.047% (−0.403% to +0.358%) |
| Splay | 42 | +0.307% (+0.077% to +0.710%) | −0.073% (−0.300% to +0.303%) |
| All 13 applications | 156 | −0.316% (−0.377% to −0.277%) | −0.008% (−0.073% to +0.048%) |
| PostCSS | 156 | +0.150% (+0.018% to +0.288%) | +0.085% (−0.042% to +0.285%) |

The EarleyBoyer improvement persisted in the same executable. The [Richards, Splay and PostCSS increases](../issues/20261218-richards-and-earleyboyer-use-more-cpu.md) need further investigation. Their intervals include zero when toggling prediction. Across 13 applications, total elapsed time changed by −0.334% and the sum of in-app timers by −0.004% against the control.

### Bun 1.4.5 and Node v26.15.1 on ARM64

Ibex led both peers on **2 of 8 V8-v7 workloads**. Higher scores win. Each score is the median of six runs, with three engine orders per mini. The last column compares Ibex CPU time on fixed work against the previous build. RegExp and NavierStokes led both peers in this run.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 9,247.5 | 103,650 | 90,279.5 | +1.270% |
| DeltaBlue | 13,676.5 | 155,251.5 | 226,867.5 | −0.255% |
| Crypto | 43,875.5 | 168,670.5 | 121,508.5 | −0.400% |
| RayTrace | 34,520 | 355,343 | 243,826 | +0.110% |
| EarleyBoyer | 25,263.5 | 175,039.5 | 214,004 | −4.650% |
| RegExp | **50,989.5** | 44,161 | 28,940 | −0.526% |
| Splay | 49,828 | 72,152.5 | 48,625.5 | +0.307% |
| NavierStokes | **122,578** | 76,350 | 89,188.5 | −0.223% |
| Score | 33,317.5 | 119,073.5 | 105,989 | — |

Ibex led both peers on **4 of 13 in-app timings** and **6 of 13 whole-process timings**. Times are medians of the two host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds per sample, so small differences on short runs need care.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.106** | 9.8525 | 27.6326 | −0.761% |
| react-dom-ssr | 16 | 9 | 12 | 19.9116 | 17.8563 | 34.636 | −0.430% |
| edge-api-hono | **2** | 3 | 3 | **4.138** | 8.2864 | 21.6464 | −0.994% |
| graphql-engine | 21 | 14 | 14 | 25.1388 | 24.7227 | 38.5106 | −0.410% |
| search-etl-minisearch | 22 | 15 | 19 | 23.8307 | 20.4332 | 38.9327 | −0.621% |
| css-linter-postcss | 15 | 7 | 7 | 16.9239 | 13.1315 | 27.5629 | +0.150% |
| prettier-format-js | 51.75 | 29 | 28 | 57.7566 | 41.6994 | 54.4594 | +0.006% |
| async-sse-pipeline | 2.75 | 2 | 2.5 | **4.5618** | 7.1646 | 21.3131 | −0.735% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 30.987 | 19.7167 | 35.7399 | −0.377% |
| spatial-delaunay-rbush | 14 | 9 | 10.5 | 16.1463 | 14.6981 | 29.6409 | −0.247% |
| exact3-shop-page | **0.1505** | 0.157 | 0.2285 | **4.0825** | 7.931 | 21.9675 | −0.868% |
| server-access-log | **0.3245** | 0.338 | 0.522 | **6.32** | 9.994 | 25.8065 | −0.433% |
| server-position-feed | **0.5315** | 0.5355 | 0.6085 | **8.1445** | 11.7495 | 26.5735 | −0.335% |

A second run of the three additional applications changed the engine order and took 72 samples per host. The small position-feed margin persisted.

| In-app ms | Ibex JIT | Bun | Node |
| --- | ---: | ---: | ---: |
| exact3-shop-page | **0.151** | 0.157 | 0.229 |
| server-access-log | **0.327** | 0.336 | 0.5215 |
| server-position-feed | **0.5325** | 0.5355 | 0.6105 |

### Correctness

On `cf33e3c9`, a mixed-type loop returned 1,059,296 in the JIT. The interpreter, Node and Bun returned 1,107,200. The fixed JIT returned 1,107,200 with the same 64,000 fuel. Native code tests cover 18 values, nine tags and both branch directions.

On mini E, four programs matched across the JIT, interpreter, Bun and Node on 13,182 output lines. For thrown errors we compared error names because engines word the messages differently. For each program we also compared exit status, output and reported fuel across the three Ibex modes at 22 fuel budgets, with a 60-second deadline and under GC stress. All 96 comparisons matched.

On ARM64, 178 SSA tests and 250 VM tests passed both normally and under GC stress. Linux x86-64 passed 878 SSA and 250 JIT-enabled VM tests. Both targets passed Clippy. The [data](results-js-engines-m6-jit.json) under `arm64TypePredicates` contain the paired samples, input and binary hashes, peer measurements, test programs and boundary checks.

## Live prototype method lookup on macOS ARM64

**December 18, 2026.** [The change](https://github.com/expo/ibex/commit/09e25eaece0bc20e4da4ebba2c7fe5e132b44e0a) checks the live four-entry inline cache when calling a method with up to two arguments. The first receiver shape stays in the hot code. A match also needs a current prototype epoch and a data slot. The JIT reads the current method from the holder before checking its closure and module. A getter, stale entry or other miss uses the existing helper with the original receiver.

### CPU time for the same amount of work

Each of the M6 minis D and F ran three configurations in rotating order. We used [the control](https://github.com/expo/ibex/commit/c1274158446a9f97a019ba48cb0a4082ad5abeed), the new build and the same executable with `IBEX_JIT_NO_ARM_METHOD_PIC=1`. Each host ran 48 rounds for all 13 applications and nine rounds for all eight fixed inputs. A second run added 24 rounds per application and nine rounds each for Richards, DeltaBlue and Splay. All 21 input hashes, output checks and fuel totals agreed across configurations. Mini E ran correctness checks. Concurrent work made it unsuitable for timing. The highest one-minute load sampled every six seconds during the runs on D and F was 8.00.

Values show the median change in process CPU time with 95% bootstrap intervals over 4,000 resamples of complete paired rounds. Totals compare sums before taking ratios. The eight-input total uses only the first run.

| Workload | Paired rounds | Against control | Against the same build with inline lookup disabled |
| --- | ---: | ---: | ---: |
| All eight fixed inputs | 18 | −1.793% (−2.024% to −1.643%) | −1.736% (−2.004% to −1.574%) |
| Richards | 36 | −7.385% (−7.506% to −7.181%) | −5.944% (−6.198% to −5.701%) |
| DeltaBlue | 36 | −2.468% (−2.613% to −2.079%) | −2.425% (−2.685% to −2.219%) |
| Splay | 36 | −1.196% (−1.539% to −0.990%) | −0.299% (−0.725% to −0.027%) |
| All 13 applications | 144 | −0.373% (−0.419% to −0.329%) | −0.027% (−0.078% to +0.019%) |

The Richards and DeltaBlue gains held when switching the lookup off and on in one executable. The sum of whole-process times for the 13 applications changed by −0.371% against the control. The sum of the application timers changed by −0.004%. MiniSearch was the only application whose CPU estimate rose. Its 0.009% increase had a 95% interval from −0.107% to +0.157%. The [regression notes](../issues/20261218-richards-and-earleyboyer-use-more-cpu.md) track how these results relate to the previous builds.

### Comparisons with Bun 1.4.5 and Node v26.15.1

Ibex led both peers on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs, with three engine orders per mini. Higher scores win. The CPU column compares the two Ibex builds on fixed work.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,068 | 103,436.5 | 90,237 | −7.385% |
| DeltaBlue | 14,046.5 | 156,210.5 | 222,454 | −2.468% |
| Crypto | 44,055 | 169,160 | 121,591 | −0.238% |
| RayTrace | 34,836 | 356,860 | 255,185 | −0.246% |
| EarleyBoyer | 25,612 | 177,312.5 | 213,761 | −0.219% |
| RegExp | **50,716.5** | 44,570.5 | 28,971.5 | −0.066% |
| Splay | 49,615.5 | 71,558.5 | 48,520 | −1.196% |
| NavierStokes | **123,852** | 76,350 | 89,485 | −0.413% |
| Score | 33,872 | 119,897.5 | 106,764 | — |

The load on D rose during its final rotation. We repeated the complete rotation in the same order with peak load 3.61. Substituting it gives overall scores of 33,872, 119,911, 106,662.5 for Ibex, Bun and Node respectively. Ibex led both peers on the same workloads. The table retains all original runs. Node scored 115,342 on Splay once and below 49,000 on its other five runs.

Ibex led on **4 of 13 in-app timings** and **6 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds per sample.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **7.8944** | 9.6647 | 27.4599 | −0.942% |
| react-dom-ssr | 16 | 9 | 12 | 19.5004 | 17.5175 | 34.077 | −0.491% |
| edge-api-hono | **2** | 3 | 3 | **4.0628** | 8.1433 | 21.4353 | −1.157% |
| graphql-engine | 20 | 14 | 14 | 24.567 | 24.4168 | 37.9578 | −0.703% |
| search-etl-minisearch | 22 | 14.5 | 19 | 23.7041 | 20.1193 | 38.5022 | +0.009% |
| css-linter-postcss | 14 | 7 | 7 | 16.7316 | 12.9422 | 27.2103 | −0.028% |
| prettier-format-js | 51 | 29.5 | 28 | 57.2287 | 41.5398 | 53.9843 | −0.269% |
| async-sse-pipeline | 2.5 | 2 | 2 | **4.5354** | 6.9601 | 21.1052 | −0.886% |
| protocols-msgpack-xml-csv | 28 | 13 | 14.5 | 30.9253 | 19.5599 | 35.5366 | −0.055% |
| spatial-delaunay-rbush | 14 | 9 | 10 | 16.0618 | 14.5244 | 29.3449 | −0.448% |
| exact3-shop-page | **0.147** | 0.156 | 0.2285 | **4.0515** | 7.7725 | 21.8605 | −0.998% |
| server-access-log | **0.321** | 0.335 | 0.5295 | **6.2555** | 9.7995 | 25.76 | −0.646% |
| server-position-feed | **0.527** | 0.5345 | 0.5975 | **8.1315** | 11.6045 | 26.2195 | −0.527% |

The three additional applications ran again with Bun and Node first and 72 samples per host. The Ibex JIT led both peers in all three repeats.

| In-app ms | Ibex JIT | Bun | Node |
| --- | ---: | ---: | ---: |
| exact3-shop-page | **0.149** | 0.157 | 0.23 |
| server-access-log | **0.3255** | 0.334 | 0.5335 |
| server-position-feed | **0.5305** | 0.536 | 0.6005 |

### Correctness

The native probe test checked all four cache positions with inline and overflow storage. It also checked rejected receiver kinds, stale epochs, missing and short backing storage, getters, overwritten slots and absent entries. Three JavaScript programs agreed on 8,896 output lines across Node, Bun, the interpreter, the control JIT and the new JIT with the lookup enabled and disabled. The traces show compiled method calls with zero, one and two arguments across two programs. The third program covered fallback. On each program the four Ibex configurations agreed on status, output and fuel for 25 budgets, a 60-second timeout, GC stress and three JIT compilation thresholds.

On mini E, 179 SSA tests passed normally, under GC stress and with inline lookup disabled. All 250 JIT-enabled VM tests passed normally and under GC stress. Linux x86-64 passed 878 SSA tests. Both targets passed Clippy. After the AOT edit-distance change landed, rebuilding the control and candidate produced identical hashes to their respective timed builds. An input check caught an older suite bytecode file in the application archive before the peer run. We restored the pinned file and checked the hashes before and after the run. The [data](results-js-engines-m6-jit.json) under `arm64PrototypeMethods` contain the samples, hashes and output checks.

## Two-field constructors and ordinary instance checks on macOS ARM64

**December 18, 2026.** [The change](https://github.com/expo/ibex/commit/9674ed863c58b0bb0de51eee194860740fae6b55) gives compiled calls to two-argument constructors a shorter entry. A verified field initializer can create the object without a guest frame. For `instanceof` the JIT predicts one cache index and rechecks the live entry. A miss in either path preserves the original operands.

The timed EarleyBoyer score improved by **2.870%** against the control. The overall V8-v7 score changed by +0.304% and the interval includes zero.

### Equal work

Minis D and F each ran 18 rounds on eight fixed inputs and 84 rounds on 13 applications. Each round rotated [the control](https://github.com/expo/ibex/commit/e0289a83f8a5218cfb1b07d5fd89b4232dc85d53), the candidate and the candidate with both optimizations disabled. Each workload used identical bytecode across builds and hosts. Exit status, output checks and fuel matched in all 7,416 timed invocations. Peak one-minute load sampled every six seconds was 2.51 on the timing hosts. Mini E ran correctness checks and diagnostics during concurrent work.

Values show the median change in process CPU time with 95% bootstrap intervals over 4,000 resamples of complete paired rounds. Totals compare sums before taking ratios. Both the first run and the repeat cover every workload.

| Workload | Paired rounds | Against control | Against the same build with both paths disabled |
| --- | ---: | ---: | ---: |
| All eight fixed inputs | 36 | −2.084% (−2.201% to −1.939%) | −2.074% (−2.168% to −2.006%) |
| EarleyBoyer | 36 | −9.181% (−9.282% to −9.060%) | −8.977% (−9.069% to −8.930%) |
| Splay | 36 | −0.521% (−0.661% to −0.306%) | −0.452% (−0.816% to −0.078%) |
| Richards | 36 | +0.550% (+0.228% to +0.783%) | −0.131% (−0.369% to +0.078%) |
| NavierStokes | 36 | +0.456% (+0.205% to +0.870%) | +0.129% (−0.114% to +0.388%) |
| RegExp | 36 | +0.362% (+0.110% to +0.586%) | +0.078% (−0.143% to +0.376%) |
| All 13 applications | 168 | −0.202% (−0.251% to −0.157%) | −0.005% (−0.050% to +0.057%) |
| PostCSS | 168 | +0.190% (+0.027% to +0.329%) | −0.052% (−0.150% to +0.071%) |

On EarleyBoyer we also varied the two switches independently in one executable. Across 16 additional paired rounds, compared with both disabled, process CPU changed by −3.480% (−3.583% to −3.296%) with only the instance check enabled, −5.137% (−5.312% to −5.012%) with only the constructor entry enabled and −8.908% (−9.044% to −8.752%) with both enabled. The switches are `IBEX_JIT_NO_ARM_INSTANCE=1` and `IBEX_JIT_NO_ARM_PAIR=1`.

The compiler traces for EarleyBoyer contain five instance tests and twelve two-argument constructions. Splay has two such constructions. The other six fixed workloads and all 13 applications have neither operation in their compiled traces. Their compiled function lists and code lengths matched across all four settings. The sum of whole-process application times changed by −0.269% against the control. The sum of in-app times changed by +0.001%. The [regression notes](../issues/20261218-richards-and-earleyboyer-use-more-cpu.md) track smaller shifts between builds.

### Original timed suite

The fixed input alternates 128 calls each to Earley and Boyer. The archived compiler reproduced the fixed bytecode exactly. The current compiler emits different bytecode, so we kept the archived input for all fixed runs. V8-v7 gives each its own warmup and timing window and uses a geometric mean. For a direct comparison, each mini ran the full timed suite three times per Ibex configuration in rotating order. These six paired rounds are separate from the peer runs below. Higher scores are better. The table shows median scores and median paired percentage changes with 95% bootstrap intervals.

| V8-v7 | Control | Candidate | Both paths disabled | Change against control | Change against disabled |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 9,992 | 9,986.5 | 10,001.5 | −0.090% (−2.220% to +1.009%) | −0.201% (−1.970% to +0.450%) |
| DeltaBlue | 14,046.5 | 14,070 | 14,079.5 | +0.167% (−0.239% to +0.471%) | +0.025% (−0.843% to +0.164%) |
| Crypto | 44,027.5 | 43,957 | 43,901 | −0.321% (−0.829% to +0.708%) | +0.087% (−0.712% to +0.742%) |
| RayTrace | 34,799 | 34,745 | 34,762 | −0.049% (−0.425% to +0.437%) | −0.058% (−0.578% to +0.213%) |
| EarleyBoyer | 25,459 | 26,172.5 | 25,470.5 | +2.870% (+1.899% to +3.556%) | +2.577% (+2.103% to +7.145%) |
| RegExp | 50,696.5 | 50,625.5 | 50,580 | −0.140% (−0.319% to +0.011%) | +0.130% (−0.398% to +0.450%) |
| Splay | 49,587.5 | 48,752 | 48,715 | −1.103% (−2.183% to +1.154%) | +0.344% (−1.022% to +1.828%) |
| NavierStokes | 123,320 | 122,504 | 122,504 | −0.720% (−0.723% to +7.404%) | −0.120% (−0.485% to +0.253%) |
| Score | 33,728 | 33,760.5 | 33,697 | +0.304% (−0.081% to +0.984%) | +0.417% (−0.024% to +0.826%) |

### Comparisons with Bun 1.4.5 and Node v26.15.1

Ibex led both peers on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs, with three engine orders per mini. Higher scores win. The CPU column compares the two Ibex builds on fixed work.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,001 | 103,186 | 90,357.5 | +0.550% |
| DeltaBlue | 14,076.5 | 155,476.5 | 226,533.5 | +0.029% |
| Crypto | 43,994.5 | 168,911 | 121,432.5 | +0.033% |
| RayTrace | 34,836 | 347,203 | 246,490 | −0.411% |
| EarleyBoyer | 26,200.5 | 175,498.5 | 207,111.5 | −9.181% |
| RegExp | **50,898.5** | 44,457.5 | 28,804 | +0.362% |
| Splay | 49,029.5 | 72,164 | 48,634 | −0.521% |
| NavierStokes | **123,097.5** | 76,350 | 89,247.5 | +0.456% |
| Score | 33,848.5 | 118,407.5 | 106,103 | — |

Ibex led on **4 of 13 in-app timings** and **6 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds per sample.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.25 | 9 | **8.1569** | 9.8097 | 27.661 | −0.570% |
| react-dom-ssr | 16 | 9 | 12 | 20.1625 | 18.1647 | 35.1098 | −0.235% |
| edge-api-hono | **2** | 3 | 3 | **4.2232** | 8.6611 | 22.3845 | −0.706% |
| graphql-engine | 21 | 14 | 14 | 25.1413 | 24.7311 | 38.5566 | −0.157% |
| search-etl-minisearch | 22 | 15 | 19 | 23.8432 | 20.4096 | 39.2755 | −0.420% |
| css-linter-postcss | 15 | 7 | 7 | 17.1037 | 13.2081 | 27.7073 | +0.190% |
| prettier-format-js | 52 | 29.5 | 28 | 57.8095 | 41.7724 | 54.4661 | +0.048% |
| async-sse-pipeline | 2.5 | 2 | 3 | **4.574** | 7.1219 | 21.3712 | −0.499% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.2317 | 19.7625 | 35.9132 | −0.090% |
| spatial-delaunay-rbush | 14 | 9 | 11 | 16.1524 | 14.6985 | 29.9413 | −0.593% |
| exact3-shop-page | **0.15** | 0.1575 | 0.2305 | **4.087** | 7.9115 | 22.1115 | −0.622% |
| server-access-log | **0.327** | 0.3385 | 0.532 | **6.3615** | 10.0225 | 25.983 | −0.607% |
| server-position-feed | **0.5335** | 0.54 | 0.6345 | **8.121** | 11.8425 | 27.196 | −0.193% |

The three additional applications ran again with Bun and Node first and 72 samples per host. Ibex led both peers on all three in-app timers in the repeat.

| In-app ms | Ibex JIT | Bun | Node |
| --- | ---: | ---: | ---: |
| exact3-shop-page | **0.1545** | 0.1575 | 0.232 |
| server-access-log | **0.3275** | 0.3365 | 0.535 |
| server-position-feed | **0.533** | 0.537 | 0.6005 |

### Correctness

The native probe test covers stale cache entries, primitive left operands, changed property storage, slot bounds, prototype replacement and nonordinary receivers. Constructor tests check argument evaluation, signed zero, throwing setters, replacement and fuel refills. Three JavaScript programs agreed on 5,300 output lines across Node, Bun, the interpreter, the old JIT and the new JIT with both changes enabled and disabled. All four Ibex configurations agreed on status, output and fuel for 25 budgets, a 60-second timeout, GC stress and three JIT compilation thresholds per program.

On ARM64, 181 SSA tests passed normally, under GC stress and with both paths disabled. ARM64 and Linux x86-64 each passed 250 JIT-enabled VM tests and Clippy. ARM64 also passed the VM tests under GC stress. Linux x86-64 passed 878 SSA tests. The [data](results-js-engines-m6-jit.json) under `arm64PairAndInstance` include all paired timings, the four-way comparison, engine measurements, hashes, diagnostic counts and boundary checks.

## Indexed reads and object literals on macOS ARM64

**December 18, 2026.** [The change](https://github.com/expo/ibex/commit/152e2e60f42b485bd2b8c37fcbe6b247446f8c54) keeps more code compiled when a function reads elements of a returned array, builds an object literal or reads a property with a captured key. Across 120 paired PostCSS runs, the median in-app time fell from 14 to 13 ms. In the separate engine comparison Bun and Node each took 7 ms.

### Paired CPU measurements

M6 minis D and F each ran 60 rounds of all 13 applications and 12 rounds of all eight fixed inputs. Each round rotated [the control](https://github.com/expo/ibex/commit/4de3383993dcef3359ef5af44c4c4671c9244c19), the candidate and the candidate with the three paths disabled. We built the JIT changes on the control before integrating standalone file I/O work. The control matched the previous published executable byte for byte. All 5,256 timed runs used matching bytecode for each workload and agreed on exit status, output checks and fuel. Peak one-minute load was 2.18 on the timing hosts. Mini E ran diagnostics and correctness checks.

For each paired round we summed process CPU times before computing the percentage change. The tables give median changes with 95% bootstrap intervals over 4,000 resamples of complete rounds. Across all applications the first run measured −1.175% and the repeat measured −1.221%. The combined change in elapsed time was −1.163%.

| Workload | Paired rounds | Against control | Against the same build with three paths disabled |
| --- | ---: | ---: | ---: |
| PostCSS | 120 | −10.497% (−10.715% to −10.377%) | −9.913% (−10.123% to −9.733%) |
| MiniSearch | 120 | +0.273% (+0.080% to +0.479%) | +0.047% (−0.126% to +0.182%) |
| All 13 applications | 120 | −1.197% (−1.238% to −1.146%) | −0.787% (−0.827% to −0.737%) |
| Richards | 24 | +0.688% (+0.434% to +0.897%) | +0.293% (−0.099% to +0.693%) |
| RayTrace | 24 | +0.228% (−0.177% to +0.736%) | +0.273% (−0.148% to +0.569%) |
| RegExp | 24 | −0.620% (−0.947% to −0.345%) | −0.262% (−0.531% to −0.080%) |
| All eight fixed inputs | 24 | +0.143% (−0.005% to +0.453%) | +0.105% (−0.173% to +0.180%) |

### What changed on PostCSS

In 100 more paired rounds, we rotated five settings of one executable. The last column compares all three paths enabled with each setting. The call and allocation paths work together, so their effects overlap.

| Disabled for comparison | Switch set to 1 | CPU change with all paths enabled |
| --- | --- | ---: |
| All three | All three below | −10.341% (−10.530% to −10.120%) |
| Calls returning an indexed receiver | `IBEX_JIT_NO_ARM_ARRAY_CALL` | −9.983% (−10.178% to −9.749%) |
| Object template allocation | `IBEX_JIT_NO_ARM_TEMPLATE` | −10.201% (−10.412% to −10.050%) |
| Reads with captured keys | `IBEX_JIT_NO_ARM_CAPTURED_READ` | −0.785% (−1.093% to −0.694%) |

With all three paths disabled, the PostCSS trace recorded nine exits at the call in function 209 and 18 at the property read in function 204. Enabling all three left one exit at the allocation and one at the read. Disabling only template allocation produced 19 exits at the allocation.

The disabled configuration still emits slot stores after an allocation that exits. This changes code length on PostCSS and the protocols application compared with the control. On the other 19 workloads the ordered compilation records and code lengths matched across configurations. Equal lengths alone cannot establish equal machine code. The [regression notes](../issues/20261218-richards-and-earleyboyer-use-more-cpu.md) track Richards and MiniSearch.

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 9,900.5 | 102,997 | 90,352 | +0.688% |
| DeltaBlue | 14,063.5 | 154,719.5 | 227,403 | −0.158% |
| Crypto | 44,043 | 168,935.5 | 121,303 | −0.045% |
| RayTrace | 34,910 | 351,643 | 251,337 | +0.228% |
| EarleyBoyer | 26,163.5 | 176,104 | 209,490.5 | +0.006% |
| RegExp | **50,807.5** | 45,777 | 28,866.5 | −0.620% |
| Splay | 49,310 | 71,732.5 | 48,772.5 | −0.079% |
| NavierStokes | **122,875** | 76,053 | 89,485 | −0.568% |
| Score | 33,838.5 | 119,499.5 | 106,863.5 | — |

Ibex led on **4 of 13 in-app timings** and **6 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds per sample.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.1062** | 9.6819 | 27.712 | −0.605% |
| react-dom-ssr | 16 | 9 | 12 | 20.071 | 17.7418 | 34.8677 | −0.580% |
| edge-api-hono | **2** | 3 | 3 | **4.1878** | 8.1607 | 21.6189 | −0.981% |
| graphql-engine | 21 | 14 | 14 | 25.1582 | 24.5809 | 38.5667 | −0.657% |
| search-etl-minisearch | 22 | 15 | 19 | 24.0247 | 20.3197 | 39.2458 | +0.273% |
| css-linter-postcss | 13 | 7 | 7 | 15.3826 | 13.1758 | 28.0205 | −10.497% |
| prettier-format-js | 52 | 29.5 | 28 | 57.8748 | 41.7233 | 54.4671 | −0.285% |
| async-sse-pipeline | 2 | 2 | 3 | **4.5706** | 7.0245 | 21.4285 | −0.948% |
| protocols-msgpack-xml-csv | 28 | 13 | 14 | 31.0209 | 19.6123 | 35.7896 | −0.721% |
| spatial-delaunay-rbush | 14 | 9 | 10 | 16.1909 | 14.5609 | 29.8296 | −0.233% |
| exact3-shop-page | **0.153** | 0.158 | 0.231 | **4.0825** | 7.8215 | 22.2825 | −0.391% |
| server-access-log | **0.329** | 0.338 | 0.5445 | **6.352** | 10.0275 | 26.5005 | −0.705% |
| server-position-feed | **0.5355** | 0.5415 | 0.6365 | **8.166** | 11.7995 | 27.3835 | −0.294% |

The three additional applications ran again with Bun and Node first and 72 samples per host. Ibex led both peers on all three in-app timers in the repeat.

| In-app ms | Ibex JIT | Bun | Node |
| --- | ---: | ---: | ---: |
| exact3-shop-page | **0.152** | 0.1565 | 0.2305 |
| server-access-log | **0.3275** | 0.337 | 0.5325 |
| server-position-feed | **0.532** | 0.537 | 0.599 |

### Correctness

Tests exercise thrown calls, getters with side effects, mutable arrays, symbol keys, coercion, retained objects and fuel refills. Three programs agreed on 8,035 lines of output across Node, Bun, the interpreter, the control JIT and the new JIT with the paths enabled and disabled. The four Ibex configurations agreed on status, output and fuel for 25 budgets, a 60-second timeout, GC stress and three compilation thresholds per program.

On ARM64, 183 SSA tests passed normally, under GC stress and with the three paths disabled. The 250 JIT-enabled VM tests passed on ARM64 and Linux x86-64, and again under GC stress on ARM64. ARM64 also passed 10 end-to-end tests and four Lean differential checks. Linux passed 878 SSA tests. The [data](results-js-engines-m6-jit.json) under `arm64IndexedCalls` include raw timings, versions, input hashes, diagnostic traces and boundary checks.

## Numeric records, comparisons and logarithms on macOS ARM64

**December 18, 2026.** [The change](https://github.com/expo/ibex/commit/86e212765ce296973491d7ebc843f317e288af1c) reduced CPU time by 2.05% for the eight fixed V8 workloads together and by 0.80% across 13 applications. The list of wins over both peers stayed the same.

### Paired CPU measurements

M6 minis D and F each ran 60 rounds of all 13 applications and 12 rounds of all eight fixed inputs. We rotated [the control](https://github.com/expo/ibex/commit/b447912fe5ca32bc327eb3bd49381afd38a03c57), the candidate and the candidate with the three paths disabled. We built the JIT changes on the control. After integrating [concurrent AOT work](https://github.com/expo/ibex/commit/c4460f97166cb6c8812698b03ecdc130599f6931), we verified that the rebuilt runner matched the measured one byte for byte. The control matched the previous published runner. All 5,256 paired workload runs used identical bytecode for each workload and agreed on exit status, output checks and fuel. Peak one-minute load through the paired tests and the peer comparisons was 2.11. Mini E ran diagnostics and correctness checks.

For each paired round we summed process CPU times before computing the percentage change. The tables give median changes with 95% bootstrap intervals over 4,000 resamples of complete rounds. Across all applications the first run measured −0.758% and the repeat measured −0.839%. The combined change in elapsed time was −0.737%.

| Workload | Paired rounds | Against control | Against the same build with three paths disabled |
| --- | ---: | ---: | ---: |
| RayTrace | 24 | −7.114% (−7.322% to −6.894%) | −7.329% (−7.562% to −7.054%) |
| EarleyBoyer | 24 | −1.687% (−1.792% to −1.603%) | −1.695% (−1.769% to −1.570%) |
| Richards | 24 | −0.708% (−0.813% to −0.245%) | +0.005% (−0.201% to +0.303%) |
| All eight fixed inputs | 24 | −2.047% (−2.150% to −1.940%) | −2.052% (−2.186% to −1.991%) |
| MiniSearch | 120 | −5.008% (−5.225% to −4.840%) | −4.052% (−4.402% to −3.754%) |
| Protocols | 120 | +0.115% (−0.025% to +0.260%) | +0.040% (−0.091% to +0.217%) |
| All 13 applications | 120 | −0.796% (−0.857% to −0.716%) | −0.507% (−0.554% to −0.436%) |

### Where the JIT runs

On RayTrace, the JIT now constructs and initializes a result object and runs the arithmetic before the intersection test. The less common path still returns to the interpreter for a global read. The diagnostic run recorded 198,998 exits there in function 65. Keeping the compiled function available between those exits helped the more frequent path. The whole fixed test recorded 199,049 exits with the changes and 39 with them disabled.

On EarleyBoyer the JIT can compile a comparison loop before both property reads have warmed up. Function 389 recorded ten exits. On MiniSearch the JIT verifies the target of `Math.log` and uses the numeric helper. Function 103 recorded zero exits at the call, down from 18 with the change disabled.

Set `IBEX_JIT_NO_ARM_RESULT=1`, `IBEX_JIT_NO_ARM_COMPARE=1` or `IBEX_JIT_NO_ARM_LOG=1` to disable each path respectively. With all three disabled, ordered compilation records and code lengths matched the control on all 21 workloads. Only the three workloads above changed records when enabled. Equal lengths alone cannot establish equal machine code. The [regression notes](../issues/20261218-richards-and-earleyboyer-use-more-cpu.md) track differences between builds.

### Timed suite against the control

In a separate experiment, each mini rotated the same three Ibex configurations over three runs each of the full timed V8-v7 suite. We report the median score and the median change over six paired host rounds. Higher scores win. These small samples are more sensitive to noise than the fixed workloads.

| V8-v7 | Control | Candidate | Disabled | Change against control | Change against disabled |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 9,913 | 10,006.5 | 9,987 | +1.153% (+0.449% to +1.354%) | +0.195% (−0.314% to +0.973%) |
| DeltaBlue | 14,053.5 | 14,099.5 | 14,050 | +0.235% (−0.093% to +2.046%) | +0.238% (−0.142% to +0.827%) |
| Crypto | 44,032 | 44,072 | 44,059.5 | +0.089% (−0.112% to +0.278%) | +0.065% (−0.237% to +0.438%) |
| RayTrace | 34,893 | 34,838.5 | 34,838.5 | −0.050% (−2.435% to +0.162%) | +0.108% (−2.592% to +0.906%) |
| EarleyBoyer | 26,107 | 25,916.5 | 26,068.5 | −0.964% (−1.474% to +0.419%) | −0.594% (−0.899% to +1.363%) |
| RegExp | 50,989.5 | 50,651 | 50,873 | −0.982% (−1.719% to +0.089%) | −0.219% (−1.599% to +0.229%) |
| Splay | 49,734 | 49,375 | 49,762.5 | −0.741% (−1.746% to +0.728%) | −0.833% (−1.972% to +1.058%) |
| NavierStokes | 123,098 | 122,888 | 123,185 | −0.241% (−0.482% to +0.241%) | −0.240% (−0.841% to +0.607%) |
| Score | 33,910.5 | 33,807 | 33,951 | −0.306% (−0.644% to +0.457%) | −0.258% (−0.796% to +0.606%) |

The table retains every original run. One-minute load on F reached 6.85 in its final round. After load fell, we reran that round in the same order. The peak sampled during the repeat was 2.39. Substituting that round gives an overall change of +0.002% (−0.461% to +0.557%), RayTrace +0.000% (−0.156% to +0.162%) and EarleyBoyer −0.964% (−1.474% to −0.011%) against the control. Against the candidate with the paths disabled, the corresponding EarleyBoyer change was −0.309% (−0.899% to +1.363%).

The fixed CPU gains did not carry over to timed RayTrace or EarleyBoyer. In a separate trace with the changes enabled, the JIT compiled `intersect` (function 309) and `is_term_equal_nboyer` (694) twice each in the complete suite. Both were absent from the disabled compilation list. The fixed inputs and the full suite have different generated code lengths for those functions.

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,041.5 | 104,347.5 | 90,186 | −0.708% |
| DeltaBlue | 14,086.5 | 157,066.5 | 228,018 | −0.439% |
| Crypto | 44,142.5 | 169,425 | 121,545 | −0.136% |
| RayTrace | 34,836 | 359,598 | 246,527 | −7.114% |
| EarleyBoyer | 26,027.5 | 177,585.5 | 208,301.5 | −1.687% |
| RegExp | **50,736.5** | 45,640.5 | 28,954.5 | −0.056% |
| Splay | 50,300.5 | 71,852.5 | 48,735.5 | −0.277% |
| NavierStokes | **123,469** | 76,350 | 89,396 | −0.041% |
| Score | 33,954.5 | 120,437 | 106,394.5 | — |

Ibex led on **4 of 13 in-app timings** and **6 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds per sample.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.25 | 9 | **8.1055** | 9.7899 | 27.7686 | −0.872% |
| react-dom-ssr | 16 | 9 | 12 | 20.0611 | 17.9189 | 34.7654 | −0.250% |
| edge-api-hono | **2** | 3 | 3 | **4.1572** | 8.2362 | 21.7336 | −0.971% |
| graphql-engine | 21 | 14 | 14 | 25.3671 | 24.8362 | 38.7754 | −0.185% |
| search-etl-minisearch | 21 | 15 | 19 | 22.9159 | 20.4473 | 39.2086 | −5.008% |
| css-linter-postcss | 13 | 7 | 7 | 15.6521 | 13.5649 | 28.1857 | −0.051% |
| prettier-format-js | 52 | 29 | 28 | 57.7379 | 41.6898 | 54.3835 | −0.129% |
| async-sse-pipeline | 2.5 | 2 | 2.5 | **4.582** | 7.1095 | 21.2718 | −0.777% |
| protocols-msgpack-xml-csv | 28 | 13 | 14.5 | 31.0585 | 19.6355 | 35.5734 | +0.115% |
| spatial-delaunay-rbush | 14 | 9 | 10 | 16.1331 | 14.6903 | 29.6249 | −0.592% |
| exact3-shop-page | **0.1525** | 0.1575 | 0.2315 | **4.0675** | 7.981 | 22.5605 | −0.622% |
| server-access-log | **0.3275** | 0.3375 | 0.54 | **6.3875** | 10.131 | 26.466 | −0.867% |
| server-position-feed | **0.533** | 0.537 | 0.6015 | **8.191** | 11.7965 | 26.7 | −0.512% |

The three additional applications ran again with Bun and Node first and 72 samples per host. Ibex led both peers on all three in-app timers in the repeat.

| In-app ms | Ibex JIT | Bun | Node |
| --- | ---: | ---: | ---: |
| exact3-shop-page | **0.152** | 0.1535 | 0.23 |
| server-access-log | **0.328** | 0.3365 | 0.539 |
| server-position-feed | **0.5345** | 0.537 | 0.6 |

### Correctness

Tests exercise replacement constructors, field access order, thrown calls, coercion, changes to Math.log and fuel refills. Three programs agreed on 10,050 output lines across Node, Bun, the interpreter, the control JIT and the new JIT with the paths enabled and disabled. All four Ibex configurations agreed on status, output and fuel for 25 budgets, a 60-second timeout, GC stress and three compilation thresholds per program.

On ARM64, 186 SSA tests passed normally, under GC stress and with the three paths disabled. The 250 JIT-enabled VM tests passed on ARM64 and Linux x86-64, and again under GC stress on ARM64. ARM64 also passed 10 end-to-end tests, four Lean differential checks, 83 conformance tests, five real library tests and 107 Test262 core tests. Linux passed 878 SSA tests. The [data](results-js-engines-m6-jit.json) under `arm64NumericRecords` include raw timings, versions, input hashes, diagnostic traces and boundary checks.

## Repeated field reads and global lookups on macOS ARM64

**December 18, 2026.** [The change](https://github.com/expo/ibex/commit/ebed82c48ba474eb81a4e9f087e25fc42eb98f67) kept two hot functions compiled in the full V8-v7 suite. The [previous measurements](#numeric-records-comparisons-and-logarithms-on-macos-arm64) showed fixed CPU gains that did not carry over to timed RayTrace and EarleyBoyer. The full suite used different bytecode and different runtime feedback.

In RayTrace the control retired `intersect` after two reads of the same field failed at different instructions. During recompilation, the new JIT uses the live property cache for reads with the same property name, shape and slot as a failed read. It still performs both reads independently. Set `IBEX_JIT_NO_REPEAT_SLOT=1` to disable this change.

In EarleyBoyer the JIT compiled `is_term_equal_nboyer` before a global lookup had warmed up. The new code checks the current global object and cache entry on each lookup. It accepts a matching own data slot and returns to the interpreter on a miss. Set `IBEX_JIT_NO_LIVE_GLOBAL=1` to disable the new lookup. Functions returning records after a numeric branch keep their existing cold exit.

The following counts come from separate diagnostic runs on mini E. Each row gives the number of exits at one instruction in the full timed suite. We excluded all diagnostic scores from the comparisons.

| Function and bytecode offset | Control | Both enabled | Both disabled | Repeated field change disabled | Global change disabled |
| --- | ---: | ---: | ---: | ---: | ---: |
| RayTrace, function 309 at 42 | 9 | 9 | 9 | 9 | 9 |
| RayTrace, function 309 at 170 | 9 | 0 | 9 | 9 | 0 |
| EarleyBoyer, function 694 at 125 | 18 | 0 | 18 | 0 | 18 |

### Timed suite against the control

On each M6 mini, D and F, we rotated [the control](https://github.com/expo/ibex/commit/41b50491e46bcee46e8776eba137b31f79efc4a5), the candidate and the candidate with both changes disabled. Each executable ran the complete V8-v7 suite three times per host. The score columns give medians. The change columns give median percentage changes over the six paired host rounds, with 95% bootstrap intervals over 4,000 resamples. Higher scores win.
| V8-v7 | Control | Candidate | Disabled | Change against control | Change against disabled |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 10,043.5 | 9,796.5 | 9,791 | −2.751% (−4.568% to −0.456%) | −0.357% (−1.619% to +1.414%) |
| DeltaBlue | 14,086.5 | 14,116.5 | 14,073 | +0.117% (−0.116% to +1.023%) | +0.235% (−0.463% to +1.854%) |
| Crypto | 44,223 | 44,024.5 | 44,086.5 | −0.267% (−0.484% to −0.080%) | −0.141% (−0.294% to +0.140%) |
| RayTrace | 34,912.5 | 37,942.5 | 34,836 | +8.774% (+8.458% to +9.043%) | +9.024% (+8.414% to +9.246%) |
| EarleyBoyer | 26,042.5 | 31,785 | 26,076.5 | +21.967% (+21.372% to +22.910%) | +22.055% (+21.294% to +22.849%) |
| RegExp | 50,878.5 | 50,560 | 50,736.5 | −0.360% (−0.842% to −0.051%) | −0.258% (−0.842% to +0.130%) |
| Splay | 50,121 | 49,383.5 | 50,076 | −1.460% (−2.001% to +0.163%) | −1.145% (−2.257% to −0.584%) |
| NavierStokes | 123,988 | 124,507.5 | 124,730.5 | +0.422% (+0.000% to +0.768%) | −0.295% (−0.535% to +0.360%) |
| Score | 34,005.5 | 35,031 | 33,902 | +3.123% (+2.825% to +3.433%) | +3.343% (+3.174% to +3.732%) |

Compared with the control, Richards and Splay scored lower. Enabling both changes in one binary gave −0.357% (−1.619% to +1.414%) on Richards and −1.145% (−2.257% to −0.584%) on Splay. The [regression notes](../issues/20261218-richards-and-earleyboyer-use-more-cpu.md) track these results.

### Paired CPU measurements

Both minis also ran the same three configurations over 60 rounds of all 13 applications and 12 rounds of all eight fixed inputs each. Every workload had the same bytecode across configurations. All 5,256 paired workload runs agreed on exit status, output checks and fuel. The highest one-minute load sampled on either timing host was 3.55.

For each paired round we summed process CPU times before computing the percentage change. The tables give median changes with the paired bootstrap intervals described above. Across all applications the first run measured −0.163% and the repeat measured −0.073%. The combined change in elapsed time was −0.122%.

| Workload | Paired rounds | Against control | Against the same build with both paths disabled |
| --- | ---: | ---: | ---: |
| RayTrace | 24 | +0.103% (−0.225% to +0.459%) | −0.067% (−0.317% to +0.303%) |
| EarleyBoyer | 24 | −0.001% (−0.097% to +0.151%) | +0.027% (−0.024% to +0.134%) |
| Richards | 24 | +2.064% (+1.702% to +2.515%) | +0.080% (−0.500% to +0.424%) |
| Crypto | 24 | +0.284% (+0.118% to +0.408%) | +0.194% (−0.055% to +0.325%) |
| Splay | 24 | −0.001% (−0.520% to +0.482%) | −0.027% (−0.469% to +0.321%) |
| All eight fixed inputs | 24 | +0.316% (+0.232% to +0.437%) | +0.028% (−0.170% to +0.181%) |
| Prettier | 120 | +0.321% (+0.256% to +0.419%) | −0.018% (−0.118% to +0.081%) |
| All 13 applications | 120 | −0.132% (−0.187% to −0.070%) | −0.066% (−0.149% to −0.002%) |

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 9,709.5 | 103,835.5 | 90,137 | +2.064% |
| DeltaBlue | 14,033.5 | 155,089.5 | 229,594.5 | +0.051% |
| Crypto | 43,871.5 | 169,087.5 | 121,433 | +0.284% |
| RayTrace | 37,702 | 354,270 | 245,935 | +0.103% |
| EarleyBoyer | 31,500 | 176,488 | 214,013.5 | −0.001% |
| RegExp | **50,600** | 45,845.5 | 28,880.5 | −0.108% |
| Splay | 49,978.5 | 71,396 | 48,727.5 | −0.001% |
| NavierStokes | **123,617** | 76,350 | 89,292.5 | −0.940% |
| Score | 34,893 | 119,907.5 | 108,892.5 | — |

Ibex led on **4 of 13 in-app timings** and **6 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds per sample.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.2195** | 9.775 | 28.112 | −0.314% |
| react-dom-ssr | 16 | 9 | 12 | 20.1549 | 17.8525 | 35.0463 | −0.512% |
| edge-api-hono | **2** | 3 | 3 | **4.2765** | 8.5241 | 22.3146 | −0.478% |
| graphql-engine | 21 | 14 | 14 | 25.4394 | 24.7557 | 38.7828 | −0.173% |
| search-etl-minisearch | 21 | 15 | 19 | 22.9919 | 20.3456 | 39.4536 | −0.204% |
| css-linter-postcss | 13 | 7 | 7 | 15.4849 | 13.326 | 28.2458 | +0.016% |
| prettier-format-js | 52 | 29.5 | 28 | 58.1452 | 41.7727 | 54.6366 | +0.321% |
| async-sse-pipeline | 2.5 | 2 | 3 | **4.6261** | 7.0379 | 21.8401 | −0.655% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.3039 | 19.7004 | 35.9651 | −0.024% |
| spatial-delaunay-rbush | 14 | 9 | 11 | 16.1669 | 14.5703 | 29.9029 | −0.567% |
| exact3-shop-page | **0.1525** | 0.1585 | 0.2315 | **4.147** | 7.7895 | 22.229 | −0.625% |
| server-access-log | **0.328** | 0.339 | 0.538 | **6.369** | 9.8885 | 26.0255 | −0.215% |
| server-position-feed | **0.533** | 0.54 | 0.6115 | **8.2225** | 11.7335 | 27.1095 | −0.589% |

The three additional applications ran again with Bun and Node first and 72 samples per host. Ibex led both peers on all three in-app timers in the repeat.

| In-app ms | Ibex JIT | Bun | Node |
| --- | ---: | ---: | ---: |
| exact3-shop-page | **0.154** | 0.1575 | 0.2315 |
| server-access-log | **0.328** | 0.3365 | 0.5335 |
| server-position-feed | **0.5335** | 0.5395 | 0.6045 |

### Correctness

Tests exercise late global reads, deletion, replacement functions, repeated prototype reads, getters, exceptions and fuel refills. Three programs agreed on 9,700 lines of output across Node, Bun, the interpreter, the control JIT and the new JIT with both paths enabled and disabled. All four Ibex configurations agreed on status, output and fuel for 25 budgets, a 60-second timeout, GC stress and three compilation thresholds per program.

On ARM64, 188 SSA tests passed normally, under GC stress and with both paths disabled. The 250 JIT-enabled VM tests passed on ARM64 and Linux x86-64, and again under GC stress on ARM64. ARM64 also passed 10 end-to-end tests, four Lean differential checks, 83 conformance tests, five real library tests and 107 Test262 core tests. Linux passed 878 SSA tests. The [data](results-js-engines-m6-jit.json) under `arm64LiveReads` include raw timings, versions, input hashes, diagnostic traces and boundary checks.

## Method calls on indexed values on macOS ARM64

**December 18, 2026.** [The change](https://github.com/expo/ibex/commit/38b64ff60d004b32de7428c8e9ac42f86568b70b) lets the JIT compile short methods that check an indexed value for null or undefined, call a method on that same value and return a field. In Richards, `Scheduler.release` looks up a task, marks it as runnable and compares priorities. The final field read can lack feedback when the compiler first sees this code. The JIT now accepts a generic read in that case and keeps it after the call.

[The control](https://github.com/expo/ibex/commit/ebed82c48ba474eb81a4e9f087e25fc42eb98f67) left `release` in the interpreter. Separate traces on M6 mini E showed the new JIT compiled it with 1,600 bytes of hot code and 1,672 bytes of out-of-line code. There were no exits from this method in fixed Richards and one exit at bytecode offset 17 in the timed suite. Setting `IBEX_JIT_NO_INDEXED_MEMBER=1` kept it in the interpreter in both cases.

### What changed on Richards

On minis D and F, enabling the optimization in the same binary changed fixed Richards CPU by **−1.273% (−1.576% to −1.040%)**. This agreed with the earlier 12 pairs on E at −1.177% (−1.896% to −0.982%). Against the build before the [previous lookup changes](#repeated-field-reads-and-global-lookups-on-macos-arm64), fixed Richards on E used 0.804% less CPU (0.334% to 1.510% less).

The timed Richards score rose **3.23%** versus the control, but the same binary with the optimization switched off gained about as much. The timed result alone cannot establish how much came from compiling the method. On the full timed suite, RayTrace changed by −0.783% (−0.975% to −0.196%), NavierStokes by −0.843% (−1.509% to −0.540%) and the overall score by +0.308% (+0.254% to +0.607%).

Each mini rotated all three configurations for three runs of the timed suite. We report the median percentage change across six paired host rounds. Parentheses give 95% bootstrap intervals over 4,000 resamples of complete rounds. The same calculation applies to process CPU in the table below. Lower CPU wins.

| Workload | Paired rounds | CPU change against control | CPU change against disabled |
| --- | ---: | ---: | ---: |
| Richards | 24 | −2.823% (−3.282% to −2.524%) | −1.273% (−1.576% to −1.040%) |
| RayTrace | 24 | +0.825% (+0.227% to +0.970%) | −0.025% (−0.247% to +0.217%) |
| NavierStokes | 24 | +0.689% (+0.482% to +0.933%) | −0.058% (−0.189% to +0.216%) |
| EarleyBoyer | 24 | +0.023% (−0.069% to +0.108%) | −0.002% (−0.066% to +0.085%) |
| RegExp | 24 | −0.857% (−1.154% to −0.586%) | −0.567% (−0.763% to −0.277%) |
| Splay | 24 | +0.199% (−0.419% to +0.635%) | −0.129% (−0.560% to +0.494%) |
| All eight fixed inputs | 24 | −0.322% (−0.407% to −0.220%) | −0.174% (−0.269% to −0.023%) |
| Prettier | 60 | −0.517% (−0.607% to −0.420%) | +0.020% (−0.098% to +0.197%) |
| All 13 applications | 60 | −0.643% (−0.722% to −0.557%) | −0.004% (−0.159% to +0.145%) |

We summed CPU per round before comparing totals. Application CPU changed by −0.723% in the first 36 rounds and −0.510% over 24 more with a new seed. Across all 60 rounds, elapsed time changed by −0.519%. Enabling this change within the same executable changed application CPU by −0.004% (−0.159% to +0.145%), so the application improvement could reflect other differences between builds. Server access log CPU changed by +0.704% (+0.158% to +1.286%) within that executable. All 2,916 measured runs across the three configurations agreed on output checks and fuel, including 104,262,006 fuel for fixed Richards.

We excluded the engine comparison on E because other work raised its load. Both D and F ran fresh comparisons. The highest one-minute load sampled on either during this measurement series was 2.34.

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 9,987 | 103,669.5 | 89,992 | −2.823% |
| DeltaBlue | 14,063 | 155,969.5 | 232,583 | −0.220% |
| Crypto | 43,944.5 | 168,696 | 121,259.5 | +0.155% |
| RayTrace | 37,498.5 | 355,343 | 246,712 | +0.825% |
| EarleyBoyer | 31,653.5 | 176,815.5 | 214,131 | +0.023% |
| RegExp | **50,873** | 45,640.5 | 28,741.5 | −0.857% |
| Splay | 48,564.5 | 71,351.5 | 48,573 | +0.199% |
| NavierStokes | **122,356** | 76,350 | 88,996 | +0.689% |
| Score | 34,904.5 | 119,750.5 | 106,598.5 | — |

Ibex led on **4 of 13 in-app timings** and **6 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds per sample.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.5 | 9 | **8.1427** | 9.8669 | 27.9956 | −0.636% |
| react-dom-ssr | 16 | 9 | 12 | 19.9914 | 17.9088 | 34.8203 | −0.733% |
| edge-api-hono | **2** | 3 | 3 | **4.2628** | 8.6763 | 22.2215 | −1.098% |
| graphql-engine | 21 | 14 | 14 | 25.1809 | 24.8053 | 38.8176 | −0.979% |
| search-etl-minisearch | 21 | 15 | 19 | 22.8625 | 20.4139 | 39.1351 | −0.647% |
| css-linter-postcss | 13 | 7 | 7 | 15.3703 | 13.5021 | 28.128 | −0.780% |
| prettier-format-js | 52 | 30 | 28 | 58.0224 | 42.0999 | 54.8118 | −0.517% |
| async-sse-pipeline | 3 | 2 | 2.5 | **4.6458** | 7.206 | 21.7774 | −0.764% |
| protocols-msgpack-xml-csv | 28 | 13 | 14.5 | 31.1525 | 19.7417 | 36.0716 | −0.452% |
| spatial-delaunay-rbush | 14 | 9 | 10.5 | 16.1351 | 14.7406 | 29.9777 | −0.672% |
| exact3-shop-page | **0.1525** | 0.1585 | 0.232 | **4.1675** | 8.003 | 22.1775 | −0.923% |
| server-access-log | **0.327** | 0.339 | 0.539 | **6.419** | 10.091 | 26.324 | −0.371% |
| server-position-feed | **0.5295** | 0.538 | 0.601 | **8.211** | 11.859 | 26.833 | −0.675% |

### Correctness and data

The regression test covers a method that replaces a field, a getter and a throwing call at five fuel refill sizes. In an additional program, Node, Bun and all four Ibex configurations produced the same 3,820 lines. The Ibex interpreter, previous JIT, new JIT and new JIT with the selection disabled agreed on output, status and fuel at 25 fuel budgets, three compilation thresholds, a 60-second deadline and under GC stress.

On ARM64, 189 compiler tests passed in each of the regular, disabled and GC stress runs. All 250 VM tests passed normally and under GC stress. The 10 end-to-end checks, four Lean comparisons, 83 conformance tests, five library tests and 107 active Test262 core cases passed. On Linux x86-64, 878 compiler tests and 250 VM tests passed. Both platforms passed Clippy and 52 compiler tests with default features disabled.

The [data](results-js-engines-m6-jit.json) under `arm64IndexedMember` include executable and input hashes, measurements for each host and round, the controls, diagnostic counts and the additional program. The [regression notes](../issues/20261218-richards-and-earleyboyer-use-more-cpu.md) track CPU changes across builds.

## Reference stores and field negation on macOS ARM64

**December 18, 2026.** [The change](https://github.com/expo/ibex/commit/a6885d25cb48becad428b33ccd33d05cfd77023f) speeds up two operations. In an isolated Richards run, 73 of 776 samples appeared in the helper that packs a value for a field. The JIT now stores aligned object references directly when the garbage collector needs no write barrier. It can also store known null, undefined and boolean constants directly. An old object receiving a young reference still goes through the helper.

On fixed Splay, a method returning `!this.root_` accounted for 2,687,268 of 10,709,755 interpreter entries in an instrumented run. After warmup, dispatch can answer this kind of call from a cached own field. Accessors and unsupported values take the ordinary call path. The method check preserves fuel and observes replacements. Neither diagnostic run contributed a timing.

### Fixed work and controls

We compared the release with [the previous build](https://github.com/expo/ibex/commit/411d4561cdb448e34a95850187d4be9e4ac7f662) and with the new executable running with both changes disabled. Set `IBEX_JIT_NO_SLOT_REF=1` and `IBEX_JIT_NO_FIELD_NOT=1` to reproduce the latter. Negative changes mean less CPU time. Parentheses show 95% bootstrap intervals from 4,000 resamples of paired rounds.

| Workload | Paired rounds | CPU change against control | CPU change against disabled |
| --- | ---: | ---: | ---: |
| Richards | 24 | −2.652% (−3.219% to −2.380%) | −3.822% (−3.991% to −3.360%) |
| Splay | 24 | −1.194% (−1.558% to −0.628%) | −1.220% (−1.763% to −0.929%) |
| DeltaBlue | 24 | +0.584% (+0.441% to +0.889%) | +0.277% (+0.100% to +0.483%) |
| EarleyBoyer | 24 | −0.155% (−0.293% to −0.016%) | −0.161% (−0.201% to −0.090%) |
| RayTrace | 24 | +0.068% (−0.193% to +0.383%) | +0.289% (−0.136% to +0.433%) |
| All eight fixed inputs | 24 | −0.182% (−0.391% to −0.144%) | −0.571% (−0.654% to −0.332%) |
| GraphQL | 78 | +0.184% (+0.068% to +0.333%) | +0.016% (−0.228% to +0.164%) |
| All 13 applications | 78 | −0.208% (−0.237% to −0.140%) | −0.046% (−0.106% to +0.017%) |

Minis D and F ran two sets with different seeds. D ran the longer set first and F ran the shorter set first. We summed CPU per round before comparing totals. Application CPU changed by −0.219% across 24 rounds and −0.177% across 54 more. The interval against the disabled build includes zero. A separate prototype that combined adjacent property reads cost 3.94% more application CPU over eight rounds on F. We dropped it.

### Timed suite

The DeltaBlue score changed by −1.168% in the first six paired rounds and −0.092% in six more after reversing the rotation, both against the previous build. On the fixed input, only one compiled function in DeltaBlue changed size. Function 75 copies a field between two objects. The new store check added 16 bytes to the hot code and 36 bytes to the fallback. The fixed results show a small CPU cost for DeltaBlue.

| V8-v7 score | Change against control | Change against disabled |
| --- | ---: | ---: |
| Richards | +3.702% (+3.402% to +4.495%) | +4.012% (+3.485% to +4.662%) |
| Splay | +0.919% (+0.382% to +1.884%) | +2.035% (+1.389% to +2.587%) |
| DeltaBlue | −0.491% (−1.168% to −0.021%) | −0.185% (−0.861% to +0.092%) |
| Score | +0.693% (+0.441% to +0.901%) | +0.652% (+0.350% to +0.918%) |

Higher scores win. These 12 paired rounds compare the three Ibex configurations. A separate set of runs compared the engines below. E handled diagnostics and tests during other builds. The highest one-minute load sampled on D or F during measurement was 3.40.

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,469 | 103,768.5 | 90,316.5 | −2.652% |
| DeltaBlue | 14,030.5 | 155,857 | 227,512 | +0.584% |
| Crypto | 43,977 | 169,203 | 121,404.5 | −0.004% |
| RayTrace | 37,794.5 | 352,198 | 246,194 | +0.068% |
| EarleyBoyer | 31,676 | 178,132.5 | 209,672.5 | −0.155% |
| RegExp | **50,964** | 44,593 | 28,880.5 | −0.111% |
| Splay | 49,945.5 | 71,941 | 48,878.5 | −1.194% |
| NavierStokes | **122,949.5** | 76,388 | 89,440.5 | −0.257% |
| Score | 35,300.5 | 119,660.5 | 106,706 | — |

Ibex led on **4 of 13 in-app timings** and **6 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds per sample.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.1436** | 9.6828 | 27.8789 | −0.507% |
| react-dom-ssr | 16 | 9 | 12 | 20.0145 | 17.7363 | 34.7246 | −0.260% |
| edge-api-hono | **2** | 3 | 3 | **4.1836** | 8.2386 | 21.8032 | −1.031% |
| graphql-engine | 21 | 14 | 14 | 25.2506 | 24.6953 | 38.6926 | +0.184% |
| search-etl-minisearch | 21 | 15 | 19 | 22.9775 | 20.3464 | 39.124 | −0.055% |
| css-linter-postcss | 13 | 7 | 7 | 15.2808 | 13.0429 | 27.6589 | +0.193% |
| prettier-format-js | 51.5 | 29.5 | 28 | 57.7715 | 41.7316 | 54.5166 | −0.214% |
| async-sse-pipeline | 3 | 2 | 2 | **4.6008** | 6.9804 | 21.2691 | −0.438% |
| protocols-msgpack-xml-csv | 28 | 13 | 14.5 | 30.9808 | 19.5375 | 35.6246 | −0.414% |
| spatial-delaunay-rbush | 14 | 9 | 10.25 | 16.1755 | 14.5857 | 30.0094 | −0.055% |
| exact3-shop-page | **0.1505** | 0.158 | 0.231 | **4.133** | 7.8185 | 22.4765 | −0.404% |
| server-access-log | **0.3285** | 0.3385 | 0.536 | **6.4715** | 9.9545 | 26.36 | −0.297% |
| server-position-feed | **0.532** | 0.538 | 0.5995 | **8.234** | 11.723 | 26.676 | +0.087% |

### Verification

All 3,618 paired measurements matched expected output checks and fuel. Node, Bun and four Ibex configurations agreed on 4,691 lines from three additional programs. The interpreter, old JIT, new JIT and new JIT with both changes disabled agreed on status, output and fuel at 25 fuel budgets, three JIT thresholds, a 60-second deadline and under GC stress.

On ARM64, 190 compiler tests and 251 VM tests passed normally, under GC stress and with both changes disabled. The 10 end-to-end checks, four Lean comparisons, 83 conformance tests, five library tests and 107 active Test262 core cases passed. Linux x86-64 passed 878 compiler tests and 250 VM tests. Both platforms passed Clippy and 52 compiler tests with default features disabled.

[Raw data](results-js-engines-m6-jit.json) under `arm64ReferenceStores` include engine hashes, inputs, paired samples, pilot results, compilation sizes and verification programs. We built the measured executable independently on E and F. A rebuild with the intervening AOT and standalone changes on main differed only in its Mach-O UUID and the signature digest for that page.

## Array methods and late global reads on macOS ARM64

**December 18, 2026.** [The VM change](https://github.com/expo/ibex/commit/2edb2e4c0f49c02022dd78bfb02b07c5a5b8587d) checks the live array method inside a small wrapper after the outer call warms up. For a common stack implementation this avoids creating a frame just to push an object or return the last element. Replacement functions, getters, and sparse or frozen arrays can still enter the original method. In an early trial on D, the push change alone saved 1.49% CPU on fixed DeltaBlue, pop saved 3.30% and the pair saved 4.71%.

In fixed RayTrace on E, a single global read sent execution back to the interpreter 198,998 times. Checking only the global cache moved the problem to the next call and cost 7.71% CPU in a trial on F. The JIT now also checks the actual native square root function when the argument is a boxed double. Total traced exits fell from 199,049 to 52, with the same 113,424,049 fuel units. Disabling the change restored the original exit count. The timed RayTrace score changed by only 0.10% and its interval includes zero.

### Fixed work and controls

We paired the new executable with [the control](https://github.com/expo/ibex/commit/b32453491fdad3717db0d275585b147edea4e5b8) and with the new executable running with `IBEX_JIT_NO_FIELD_PUSH=1`, `IBEX_JIT_NO_FIELD_POP=1` and `IBEX_JIT_NO_RESULT_GLOBAL=1`. The table gives median percentage changes in process CPU time and 95% bootstrap intervals. Lower is better. The disabled column compares the same binary with and without those three paths.

| Workload | Paired rounds | CPU change against control | CPU change against disabled |
| --- | ---: | ---: | ---: |
| DeltaBlue | 24 | −4.740% (−4.911% to −4.381%) | −4.993% (−5.204% to −4.536%) |
| RayTrace | 24 | −1.455% (−1.630% to −0.930%) | −1.694% (−2.162% to −1.417%) |
| Richards | 24 | −1.400% (−1.693% to −1.007%) | −0.221% (−0.672% to +0.018%) |
| EarleyBoyer | 24 | +0.109% (+0.045% to +0.167%) | −0.068% (−0.119% to +0.047%) |
| Splay | 24 | −0.251% (−0.803% to +0.370%) | −0.024% (−0.881% to +0.648%) |
| NavierStokes | 24 | +0.290% (+0.014% to +0.496%) | +0.017% (−0.383% to +0.353%) |
| Protocol parsing | 78 | +0.381% (+0.078% to +0.544%) | +0.161% (−0.006% to +0.378%) |
| Spatial queries | 78 | −0.249% (−0.386% to −0.038%) | +0.310% (+0.010% to +0.679%) |
| Eight fixed workloads | 24 | −1.530% (−1.888% to −1.404%) | −1.657% (−1.818% to −1.511%) |
| Thirteen applications | 78 | −0.290% (−0.423% to −0.209%) | −0.105% (−0.205% to −0.023%) |

Minis D and F each ran 27 application rounds followed by 12 with a new seed, with six rounds of fixed work in each set. Each round shuffled workloads and rotated the order of the three configurations over groups of three. Totals sum CPU times within a round before comparison. The intervals resample paired rounds 4,000 times. Peak one-minute load on either timing host was 2.80.

Total CPU time fell 1.53% across the fixed workloads and 0.29% across the applications. EarleyBoyer, NavierStokes and protocol parsing cost slightly more than the previous build. For each of those three workloads, the comparison within the same executable includes zero. Spatial queries used 0.25% less CPU than the previous build but 0.31% more with the three paths enabled in the same binary.

### Timed suite

Six paired rounds of the original timed V8-v7 suite compared the three Ibex configurations. Higher scores are better.

| V8-v7 score | Change against control | Change against disabled |
| --- | ---: | ---: |
| DeltaBlue | +5.374% (+4.887% to +7.292%) | +5.052% (+4.678% to +6.237%) |
| RayTrace | +0.097% (−0.388% to +1.179%) | +0.100% (−0.771% to +0.928%) |
| Richards | +1.353% (−0.065% to +1.573%) | −0.198% (−0.881% to +0.137%) |
| EarleyBoyer | +0.306% (+0.039% to +0.773%) | +0.005% (−0.094% to +0.088%) |
| Splay | −0.210% (−1.078% to +0.703%) | −0.677% (−2.216% to +0.832%) |
| Score | +0.889% (+0.529% to +1.221%) | +0.553% (+0.014% to +0.775%) |

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,560.5 | 103,786 | 90,502 | −1.400% |
| DeltaBlue | 14,748 | 156,378.5 | 230,100.5 | −4.740% |
| Crypto | 44,039 | 168,992.5 | 121,611.5 | +0.074% |
| RayTrace | 37,850 | 355,084 | 246,638 | −1.455% |
| EarleyBoyer | 31,708 | 176,878.5 | 209,381 | +0.109% |
| RegExp | **51,060.5** | 45,891 | 28,971 | −0.607% |
| Splay | 49,815.5 | 73,029.5 | 48,784.5 | −0.251% |
| NavierStokes | **123,024** | 76,350 | 89,337 | +0.290% |
| Score | 35,591 | 120,046 | 106,606 | — |

Ibex led on **4 of 13 in-app timings** and **6 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds per sample.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.5 | 9 | **8.2251** | 10.0549 | 28.0766 | −0.862% |
| react-dom-ssr | 16 | 9 | 12 | 20.1604 | 17.9171 | 34.9234 | +0.008% |
| edge-api-hono | **2** | 3 | 3 | **4.2618** | 8.6835 | 22.3063 | −1.218% |
| graphql-engine | 21 | 14 | 14 | 25.335 | 24.852 | 38.9986 | −0.827% |
| search-etl-minisearch | 21 | 15 | 19 | 22.9232 | 20.5294 | 39.2969 | −0.780% |
| css-linter-postcss | 13 | 7 | 7 | 15.4306 | 13.4946 | 28.1886 | −0.477% |
| prettier-format-js | 52 | 30 | 28 | 57.8896 | 42.1273 | 54.6978 | −0.140% |
| async-sse-pipeline | 2 | 2 | 3 | **4.5789** | 7.1356 | 21.521 | −0.597% |
| protocols-msgpack-xml-csv | 28 | 13 | 14.5 | 31.291 | 19.7853 | 35.9946 | +0.381% |
| spatial-delaunay-rbush | 14.25 | 9 | 11 | 16.2313 | 14.8507 | 30.3047 | −0.249% |
| exact3-shop-page | **0.154** | 0.158 | 0.2325 | **4.065** | 8.007 | 22.68 | −0.685% |
| server-access-log | **0.33** | 0.3385 | 0.542 | **6.3095** | 10.0585 | 26.5105 | −0.639% |
| server-position-feed | **0.5335** | 0.5395 | 0.636 | **8.151** | 11.8495 | 27.171 | −0.512% |

### Verification

All 3,618 paired measurements matched expected output checks and fuel. Node, Bun and four Ibex configurations agreed on 2,821 lines from two additional programs. The interpreter, old JIT, new JIT and new JIT with all three paths disabled agreed on status, output and fuel at 25 fuel budgets, three JIT thresholds, a 60-second deadline and under GC stress.

On ARM64, 190 compiler tests and 251 VM tests passed normally, under GC stress and with all three paths disabled. The 10 end-to-end checks, four Lean comparisons, 83 conformance tests, five library tests and 107 active Test262 core cases passed. Linux x86-64 passed 878 compiler tests and 250 VM tests. Both platforms passed Clippy and 52 compiler tests with default features disabled.

[Raw data](results-js-engines-m6-jit.json) under `arm64ArrayMethods` include engine hashes, inputs, paired samples, pilot results, exit counts and correctness checks. D and F compiled the changes against `b3245349`. E included the intervening updates through `8c215027` and produced the identical executable.

## Forward array reads and DataView calls on macOS ARM64

**December 18, 2026.** [The VM change](https://github.com/expo/ibex/commit/80a3a3a68551524608b99b79f7cab4a0783fb00b) speeds up two operations on the interpreter path of the JIT build.

* GraphQL spends much of its time visiting nodes. The enter and leave functions accounted for 2,882,167 of 12,136,674 dispatches counted on D. Direct jumps can bypass that counter. An early change that required packed arrays left CPU time essentially unchanged. The visitor uses an array filled with nulls that can have a holey representation. The VM now checks that the current element is present and in bounds on each array. Missing elements and indexed properties still take the ordinary path. In one instrumented run on E, the VM handled 317,190 first reads and 218,311 second reads directly.
* A separate sampling run of the protocol workload on F placed the DataView helper second among top stack frames. The VM can now handle a getter with one argument or a setter with two immediately after checking the actual function. The shared helper still verifies the view and buffer. On E, 63,268 reads and 63,268 writes took this path.

### Paired CPU measurements

Minis D and F compared the candidate with [the earlier main build](https://github.com/expo/ibex/commit/40cc5b04b10358a8b5611dd9032f9a3aa9804914) and with the same executable running with `IBEX_JIT_NO_FORWARD_INDEX=1` and `IBEX_JIT_NO_DIRECT_VIEW=1`. Each mini ran 27 application rounds followed by 12 with a fresh seed. Each set also included six rounds of all eight fixed workloads. Each round shuffled workloads and rotated the three configurations over groups of three. Totals sum CPU times within a round before comparison. The table gives median changes and 95% bootstrap intervals from 4,000 resamples of paired rounds. Lower is better. Peak one-minute load was 2.39.

| Workload | Rounds | CPU change against control | CPU change against disabled |
| --- | ---: | ---: | ---: |
| GraphQL | 78 | −2.835% (−3.004% to −2.661%) | −2.519% (−2.697% to −2.411%) |
| Protocol parsing | 78 | −1.840% (−2.020% to −1.726%) | −1.633% (−1.894% to −1.538%) |
| Prettier | 78 | +0.127% (+0.023% to +0.206%) | −0.009% (−0.096% to +0.133%) |
| Thirteen applications | 78 | −0.681% (−0.747% to −0.605%) | −0.552% (−0.629% to −0.485%) |
| DeltaBlue | 24 | +0.932% (+0.730% to +1.089%) | +0.074% (−0.203% to +0.452%) |
| RegExp | 24 | +0.892% (+0.444% to +1.160%) | +0.134% (−0.334% to +0.484%) |
| EarleyBoyer | 24 | −0.074% (−0.181% to +0.002%) | −0.046% (−0.129% to +0.074%) |
| RayTrace | 24 | −0.402% (−0.617% to +0.000%) | +0.131% (−0.320% to +0.602%) |
| Richards | 24 | −0.213% (−0.613% to +0.182%) | −0.069% (−0.376% to +0.461%) |
| NavierStokes | 24 | −0.677% (−1.111% to −0.092%) | +0.173% (−0.170% to +0.318%) |
| Eight fixed workloads | 24 | +0.116% (−0.025% to +0.235%) | +0.087% (−0.091% to +0.312%) |

GraphQL and protocol parsing improved against both controls. Prettier, fixed DeltaBlue and fixed RegExp used more CPU than the earlier build. Their intervals include zero when comparing the same executable with both paths disabled. Total fixed CPU also includes zero in both comparisons.

### Confirmation after the forwarded-call fixes

Two changes to forwarded calls reached main during this work. D, E and F independently rebuilt [the new parent](https://github.com/expo/ibex/commit/aa2fd1f34b703563ff0776c3b2fa4a22145e864b) and the updated candidate. The three hosts produced identical executables for each revision. D and F repeated 12 application rounds and six fixed rounds each. The same bytecode produced the same output. The new parent changed fuel consumption on some inputs, so these 1,224 measurements use fresh fuel checks and stay separate from the first series. Peak one-minute load was 2.97.

| Workload | Rounds | CPU change against parent | CPU change against disabled |
| --- | ---: | ---: | ---: |
| GraphQL | 24 | −2.881% (−3.145% to −2.515%) | −2.059% (−2.543% to −1.827%) |
| Protocol parsing | 24 | −1.949% (−2.344% to −0.987%) | −1.575% (−1.925% to −1.377%) |
| Prettier | 24 | +0.251% (+0.082% to +0.536%) | −0.213% (−0.362% to −0.015%) |
| Thirteen applications | 24 | −0.674% (−0.789% to −0.573%) | −0.504% (−0.656% to −0.409%) |
| DeltaBlue | 12 | −0.143% (−0.843% to +0.156%) | +0.009% (−0.094% to +0.218%) |
| RegExp | 12 | +1.094% (+0.883% to +1.520%) | −0.691% (−1.322% to −0.292%) |
| EarleyBoyer | 12 | +0.386% (+0.214% to +0.464%) | −0.054% (−0.192% to +0.153%) |
| RayTrace | 12 | +0.210% (+0.055% to +0.695%) | −0.042% (−0.271% to +0.319%) |
| Richards | 12 | −0.039% (−0.515% to +0.338%) | +0.025% (−0.087% to +0.301%) |
| NavierStokes | 12 | −0.503% (−0.856% to −0.043%) | +0.202% (−0.711% to +0.498%) |
| Eight fixed workloads | 12 | +0.034% (−0.015% to +0.344%) | −0.001% (−0.172% to +0.282%) |

Against the updated parent, CPU time fell 0.67% across the 13 applications. GraphQL and protocol parsing improved against both controls. Prettier, EarleyBoyer, RayTrace and RegExp took more CPU than the parent. The enabled paths reduced CPU time on Prettier and RegExp in the same binary. The intervals for EarleyBoyer and RayTrace include zero in that comparison.

### Timed suite

Six paired rounds of the original timed V8-v7 suite compared the three Ibex configurations in the first series. Higher scores are better. The overall interval includes zero. The RegExp score fell against the control. Its interval against the disabled configuration includes zero.

| V8-v7 score | Change against control | Change against disabled |
| --- | ---: | ---: |
| Richards | −0.454% (−0.841% to +0.606%) | −0.231% (−0.733% to −0.052%) |
| DeltaBlue | −0.779% (−0.870% to +0.548%) | −0.176% (−0.380% to +0.452%) |
| Crypto | −0.064% (−0.342% to +0.273%) | −0.192% (−0.437% to +0.388%) |
| RayTrace | +0.147% (−0.338% to +0.390%) | −0.050% (−0.289% to +0.488%) |
| EarleyBoyer | +0.054% (−0.218% to +0.294%) | +0.020% (−0.091% to +0.323%) |
| RegExp | −1.681% (−3.525% to −0.389%) | −0.181% (−1.572% to +2.020%) |
| Splay | +0.652% (−2.239% to +3.432%) | +0.663% (−2.260% to +2.984%) |
| NavierStokes | +0.002% (−0.240% to +0.423%) | −0.060% (−0.299% to +0.121%) |
| Score | −0.177% (−0.740% to +0.249%) | +0.007% (−0.442% to +0.477%) |

### Engine comparisons

In the first series, Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,548.5 | 103,925.5 | 90,361 | −0.213% |
| DeltaBlue | 14,675 | 155,995.5 | 224,709 | +0.932% |
| Crypto | 44,059.5 | 169,102 | 121,601 | −0.031% |
| RayTrace | 37,794.5 | 355,269 | 245,935 | −0.402% |
| EarleyBoyer | 31,734.5 | 176,610 | 211,703 | −0.074% |
| RegExp | **50,286** | 45,276.5 | 28,971 | +0.892% |
| Splay | 49,828 | 72,459 | 48,557 | +0.024% |
| NavierStokes | **122,356** | 76,350 | 89,218 | −0.677% |
| Score | 35,476.5 | 119,713.5 | 105,922.5 | — |

Ibex led on **4 of 13 in-app timings** and **7 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds per sample.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.5 | 9 | **8.2165** | 10.0404 | 28.1473 | −0.206% |
| react-dom-ssr | 16 | 9 | 12 | 20.1753 | 18.2119 | 35.2833 | −0.639% |
| edge-api-hono | **2** | 3 | 3 | **4.2428** | 8.6284 | 22.1882 | −1.257% |
| graphql-engine | 20 | 14 | 14 | **24.7306** | 25.0866 | 38.9204 | −2.835% |
| search-etl-minisearch | 21 | 15 | 19 | 23.0402 | 20.4668 | 39.2163 | +0.105% |
| css-linter-postcss | 13 | 7 | 7 | 15.4548 | 13.2337 | 28.0542 | +0.320% |
| prettier-format-js | 51 | 29.5 | 28 | 57.4221 | 41.9626 | 54.6982 | +0.127% |
| async-sse-pipeline | 2.5 | 2 | 3 | **4.6179** | 7.1228 | 21.4296 | −0.703% |
| protocols-msgpack-xml-csv | 28 | 12 | 15 | 30.6569 | 19.6092 | 35.7471 | −1.840% |
| spatial-delaunay-rbush | 14 | 9 | 10.25 | 16.2008 | 14.7123 | 30.0599 | −0.124% |
| exact3-shop-page | **0.154** | 0.1565 | 0.232 | **4.1255** | 7.8905 | 22.2495 | −0.610% |
| server-access-log | **0.3295** | 0.3405 | 0.5445 | **6.4295** | 10.111 | 26.6215 | −0.536% |
| server-position-feed | **0.5365** | 0.5435 | 0.636 | **8.2525** | 11.9055 | 27.3905 | −0.420% |

### Verification

All 3,618 paired measurements in the first series matched expected output checks and fuel. Node, Bun and four Ibex configurations agreed on 3,086 lines from two additional programs. The interpreter, old JIT, new JIT and new JIT with both paths disabled agreed on status, output and fuel at 25 fuel budgets, three JIT thresholds, a 60-second deadline and under GC stress.

In the first series on ARM64, 190 compiler tests and 252 VM tests passed normally, under GC stress and with both paths disabled. The 10 end-to-end checks, four Lean comparisons, 83 conformance tests, five library tests and 107 active Test262 core cases passed. Linux x86-64 passed 878 compiler tests and 251 VM tests. Both platforms passed Clippy and 52 compiler tests with default features disabled.

After integration, each mini passed 253 VM tests normally, under GC stress and with both paths disabled, plus 10 end-to-end checks. Both additional programs again agreed across all configurations. Linux x86-64 passed 252 VM tests and two targeted DataView tests.

[Raw data](results-js-engines-m6-jit.json) under `arm64ForwardIndex` include engine hashes, inputs, paired samples, pilot results, operation counts and correctness checks. The `confirmation` section holds the separate results against `aa2fd1f3`.

## Numeric calls feeding constructors on macOS ARM64

**December 18, 2026.** [The compiler change](https://github.com/expo/ibex/commit/8b1903c1713fea13925cd45a27c2bed0ede3ad26) keeps a short calculation in native code when the result of a call feeds a returned constructor. In RayTrace, `getReflectionRay` computes a dot product and calls vector methods before it constructs a ray. Mini E traced two compilations of this function on both the fixed and timed inputs. The previous build and the disabled configuration left it in the interpreter. On fixed work the first compilation exited nine times at the same field read. The second version retained two ordinary property lookups.

The larger `rayTrace` function accounted for 93,351,061 of 152,079,315 dispatches in an earlier trace on D. Direct jumps can bypass that counter. A separate experiment on E compiled the larger function and saw 381,953 exits at the power operation. Guarding the live function and operands eliminated those exits, but the CPU interval still included zero. That experiment and a further change to calls in loops stayed out of the release.

### Paired CPU measurements

Minis D and F compared the candidate with [the earlier main build](https://github.com/expo/ibex/commit/d6c810bf596259776f0663aafabcab15937ecb1a) and with the same executable running with `IBEX_JIT_NO_DERIVED_RECORD=1`. Each mini ran 27 application rounds followed by 12 with a fresh seed. Each set also included six rounds of all eight fixed workloads. Each round shuffled workloads and rotated the three configurations over groups of three. Totals sum CPU times within a round before comparison. The table gives median changes and 95% bootstrap intervals from 4,000 resamples of paired rounds. Lower is better. Peak one-minute load was 2.50.

| Workload | Rounds | CPU change against control | CPU change against disabled |
| --- | ---: | ---: | ---: |
| RayTrace | 24 | −1.505% (−1.784% to −1.368%) | −1.422% (−1.579% to −1.243%) |
| Richards | 24 | −0.416% (−1.025% to +0.031%) | −0.166% (−0.542% to +0.558%) |
| EarleyBoyer | 24 | −0.117% (−0.189% to −0.037%) | −0.020% (−0.091% to +0.091%) |
| Crypto | 24 | +0.292% (+0.089% to +0.356%) | −0.037% (−0.193% to +0.162%) |
| NavierStokes | 24 | +0.286% (+0.148% to +0.401%) | +0.030% (−0.365% to +0.317%) |
| Eight fixed workloads | 24 | −0.304% (−0.441% to −0.281%) | −0.280% (−0.495% to −0.121%) |
| GraphQL | 78 | +0.084% (−0.086% to +0.239%) | +0.105% (−0.086% to +0.303%) |
| Protocol parsing | 78 | +0.015% (−0.207% to +0.148%) | −0.023% (−0.109% to +0.156%) |
| Position feed | 78 | −0.974% (−1.160% to −0.712%) | +0.222% (−0.096% to +0.586%) |
| Prettier | 78 | +0.138% (+0.006% to +0.252%) | −0.016% (−0.089% to +0.111%) |
| MiniSearch | 78 | +0.344% (+0.224% to +0.634%) | +0.264% (−0.144% to +0.420%) |
| Thirteen applications | 78 | −0.097% (−0.158% to −0.058%) | +0.039% (−0.061% to +0.089%) |

RayTrace and the fixed total used less CPU against both controls. Crypto, NavierStokes, MiniSearch and Prettier used more CPU than the earlier build. Their intervals include zero with the change disabled in the same binary. The small reduction in total application CPU also disappears in that comparison.

### Timed suite

Six paired rounds of the original timed V8-v7 suite compared the three Ibex configurations. Higher scores are better. The RayTrace and overall intervals include zero against both controls. DeltaBlue and EarleyBoyer scored lower than the earlier build. Their intervals include zero against the disabled configuration.

| V8-v7 score | Change against control | Change against disabled |
| --- | ---: | ---: |
| Richards | +0.204% (−0.775% to +0.753%) | +0.170% (−0.726% to +0.488%) |
| DeltaBlue | −0.313% (−0.385% to −0.115%) | +0.152% (−0.601% to +1.066%) |
| Crypto | −0.599% (−1.750% to +1.157%) | −0.017% (−1.284% to +1.092%) |
| RayTrace | −0.001% (−0.486% to +0.536%) | +0.344% (−0.195% to +1.128%) |
| EarleyBoyer | −0.595% (−1.187% to −0.123%) | −0.121% (−0.661% to +0.152%) |
| RegExp | +0.001% (−1.161% to +0.815%) | +0.223% (−1.118% to +1.127%) |
| Splay | +0.528% (−0.619% to +1.244%) | +1.261% (−2.017% to +2.155%) |
| NavierStokes | +0.793% (−0.287% to +1.328%) | −0.109% (−0.348% to +0.300%) |
| Score | −0.123% (−0.346% to +0.332%) | +0.271% (−0.517% to +0.543%) |

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,546.5 | 103,780.5 | 90,073 | −0.416% |
| DeltaBlue | 14,794 | 156,217 | 225,650.5 | +0.339% |
| Crypto | 43,847.5 | 169,124.5 | 121,335.5 | +0.292% |
| RayTrace | 37,905.5 | 357,267 | 250,486 | −1.505% |
| EarleyBoyer | 31,549 | 176,850 | 207,488 | −0.117% |
| RegExp | **50,281.5** | 45,913.5 | 28,804 | −0.150% |
| Splay | 49,139 | 73,949 | 48,638.5 | −0.062% |
| NavierStokes | **123,555** | 76,350 | 89,366.5 | +0.286% |
| Score | 35,420 | 120,629.5 | 106,041 | — |

Ibex led on **4 of 13 in-app timings** and **7 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds per sample.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.1569** | 9.8389 | 27.755 | −0.550% |
| react-dom-ssr | 16 | 9 | 12 | 19.9659 | 17.8945 | 34.6103 | −0.481% |
| edge-api-hono | **2** | 3 | 3 | **4.174** | 8.2597 | 21.7432 | −0.895% |
| graphql-engine | 20 | 14 | 14 | **24.6887** | 24.7088 | 38.6412 | +0.084% |
| search-etl-minisearch | 21 | 15 | 19 | 23.0764 | 20.4745 | 39.0718 | +0.344% |
| css-linter-postcss | 13 | 7 | 7 | 15.3697 | 13.1256 | 27.532 | −0.007% |
| prettier-format-js | 51 | 29.5 | 28 | 57.3988 | 41.9273 | 54.474 | +0.138% |
| async-sse-pipeline | 3 | 2 | 3 | **4.6099** | 7.1746 | 21.6096 | −1.074% |
| protocols-msgpack-xml-csv | 27.5 | 12.25 | 15 | 30.5654 | 19.6355 | 35.9166 | +0.015% |
| spatial-delaunay-rbush | 14 | 9 | 10.25 | 16.1447 | 14.6224 | 29.5882 | −0.412% |
| exact3-shop-page | **0.15** | 0.158 | 0.2295 | **4.0995** | 7.9045 | 21.9805 | −0.803% |
| server-access-log | **0.3255** | 0.3355 | 0.5305 | **6.3295** | 9.9305 | 25.8815 | −0.712% |
| server-position-feed | **0.5265** | 0.5335 | 0.597 | **8.0955** | 11.74 | 26.5495 | −0.974% |

### Verification

All 3,618 paired measurements matched expected output checks and fuel. Node, Bun and four Ibex configurations agreed on 1,542 lines from two additional programs. The interpreter, old JIT, new JIT and new JIT with the change disabled agreed on status, output and fuel at 25 fuel budgets, three JIT thresholds, a 60-second deadline and under GC stress.

All three minis produced identical candidate binaries. The control matched the earlier rebuild except for its Mach-O UUID and corresponding code signature hash. The intervening changes on main were outside the measured CLI. On ARM64, 191 compiler tests and 253 VM tests passed normally and under GC stress. The compiler tests also passed with the change disabled. The 10 end-to-end checks, four Lean comparisons, 83 conformance tests, five library tests and 107 active Test262 core cases passed. Linux x86-64 passed 878 compiler tests, 252 VM tests and 11 end-to-end tests. Both platforms passed Clippy and 52 compiler tests with default features disabled.

[Raw data](results-js-engines-m6-jit.json) under `arm64DerivedRecords` include engine hashes, inputs, paired samples, pilot results, exit counts and correctness checks.

## Map keys and recursive allocation on macOS ARM64

**December 18, 2026.** [The VM change](https://github.com/expo/ibex/commit/79906d590c6b47927ff3b1f6502b446de96efdb2) speeds up map searches and allocation of small records. MiniSearch took 19 ms, tying Node and trailing Bun at 15 ms. On Splay, Ibex scored higher than Node and lower than Bun in all six runs.

* When a loop over `Map.keys()` filters keys by a character, the ARM64 JIT can use the same guarded loop as the x86-64 backend. In a separate MiniSearch run on E, the helper rejected 199,309 keys and found 35,393 matches. In 877 calls it skipped some keys and handed the rest back to the interpreter. It checks the current iterator and stops with enough fuel to resume the ordinary loop.
* Native map lookups can check a recently visited slot or the expected position of an integer key. They read the current backing store and compare the actual key on every attempt. In the same trace, 263,185 of 343,190 calls to the lookup helper found the key this way. In a separate 18-round pilot on F this cut MiniSearch CPU by 2.1% compared with the key filter alone.
* Small recursive builders already allocate a group of records together. Inlining the two-slot writer saved 4.13% of fixed Splay CPU in 32 pilot rounds on D.

### Paired CPU measurements

Minis D and F compared the candidate with [the earlier main build](https://github.com/expo/ibex/commit/7e6bcf6594bb8163c6b72151060cadec472d7601) and with the same executable running with `IBEX_JIT_NO_KEY_FILTER=1`. **The disabled configuration switches off only the key filter.** It retains the checked lookup and inlined writer. Each mini ran 27 application rounds followed by 12 with a fresh seed. Each set also included six rounds of all eight fixed workloads. Each round shuffled workloads and rotated the three configurations over groups of three. Totals sum CPU times within a round before comparison. The table gives median changes and 95% bootstrap intervals from 4,000 resamples of paired rounds. Lower is better. Peak one-minute load was 2.49.

| Workload | Rounds | CPU change against control | CPU change against filter off |
| --- | ---: | ---: | ---: |
| MiniSearch | 78 | −9.389% (−9.468% to −9.175%) | −7.111% (−7.300% to −6.896%) |
| Protocol parsing | 78 | −0.169% (−0.319% to −0.026%) | −0.116% (−0.280% to +0.007%) |
| Position feed | 78 | −0.346% (−0.596% to −0.132%) | −0.110% (−0.309% to +0.117%) |
| GraphQL | 78 | −0.529% (−0.720% to −0.350%) | −0.201% (−0.461% to +0.016%) |
| Prettier | 78 | +0.074% (−0.055% to +0.222%) | +0.058% (−0.037% to +0.260%) |
| Thirteen applications | 78 | −1.157% (−1.256% to −1.112%) | −0.773% (−0.873% to −0.654%) |
| Splay | 24 | −3.902% (−4.536% to −3.654%) | +0.195% (−0.161% to +0.623%) |
| Richards | 24 | +0.305% (−0.063% to +0.726%) | +0.077% (−0.279% to +0.549%) |
| DeltaBlue | 24 | −0.089% (−0.338% to +0.153%) | −0.057% (−0.174% to +0.311%) |
| Crypto | 24 | −0.098% (−0.184% to +0.136%) | −0.021% (−0.124% to +0.159%) |
| RayTrace | 24 | −0.146% (−0.251% to +0.207%) | −0.104% (−0.565% to +0.301%) |
| EarleyBoyer | 24 | +0.043% (−0.052% to +0.073%) | −0.013% (−0.171% to +0.126%) |
| RegExp | 24 | −0.316% (−0.503% to −0.023%) | +0.005% (−0.260% to +0.451%) |
| NavierStokes | 24 | +0.117% (−0.115% to +0.193%) | +0.023% (−0.292% to +0.291%) |
| Eight fixed workloads | 24 | −0.169% (−0.252% to −0.073%) | −0.060% (−0.218% to +0.160%) |

Across both batches, MiniSearch used 9.39% less CPU than the previous build and 7.11% less than the same build with filtering switched off. Total application CPU fell 1.16% and 0.77% respectively. MiniSearch was the only application whose CPU interval excluded zero in both comparisons. Fixed Splay used 3.90% less CPU and the eight fixed workloads together used 0.17% less than the earlier build. Both intervals include zero when toggling only the key filter.

In a separate experiment on E, trying the scan on the first iterator step as well as on backedges reduced MiniSearch CPU by 1.23% in 24 paired rounds in one binary. The interval for total application CPU included zero. This experiment and an earlier trial inlining the field-read helper stayed out of the measured release.

### Timed suite

Six paired rounds of the original timed V8-v7 suite compared the three Ibex configurations. Higher scores are better. Splay gained 2.14% against the previous build. All other intervals against that build, including the overall score, include zero.

| V8-v7 score | Change against control | Change against filter off |
| --- | ---: | ---: |
| Richards | −0.864% (−1.771% to +0.762%) | −0.580% (−1.040% to +0.629%) |
| DeltaBlue | −0.024% (−0.624% to +0.337%) | −0.270% (−0.812% to +0.310%) |
| Crypto | +0.255% (−0.155% to +0.533%) | −0.133% (−0.543% to +0.210%) |
| RayTrace | +0.581% (−0.048% to +1.453%) | +0.146% (−0.531% to +0.627%) |
| EarleyBoyer | −0.075% (−1.013% to +0.960%) | −0.016% (−1.100% to +0.216%) |
| RegExp | −0.712% (−2.001% to +1.477%) | +0.050% (−1.462% to +0.852%) |
| Splay | +2.141% (+1.171% to +4.754%) | +0.314% (−0.823% to +1.049%) |
| NavierStokes | −0.067% (−0.704% to +0.367%) | +0.068% (−0.483% to +0.412%) |
| Score | +0.309% (−0.023% to +0.530%) | −0.196% (−0.343% to +0.172%) |

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,511 | 103,969.5 | 90,309.5 | +0.305% |
| DeltaBlue | 14,800.5 | 157,136 | 231,446 | −0.089% |
| Crypto | 43,982.5 | 169,306 | 121,651.5 | −0.098% |
| RayTrace | 38,275 | 357,896 | 250,745 | −0.146% |
| EarleyBoyer | 31,582 | 176,941.5 | 210,297 | +0.043% |
| RegExp | **50,286** | 46,187 | 28,985.5 | −0.316% |
| Splay | 51,372 | 72,818 | 48,626 | −3.902% |
| NavierStokes | **124,741.5** | 76,350 | 89,485 | +0.117% |
| Score | 35,785.5 | 120,522 | 107,130 | — |

Ibex led on **4 of 13 in-app timings** and **6 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds per sample. On whole-process GraphQL, Bun led by 0.08 ms. Ibex had led by 0.02 ms in the previous comparison. The ordering is sensitive to small changes.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.1036** | 9.6176 | 27.5601 | −0.769% |
| react-dom-ssr | 16 | 9 | 12 | 19.9324 | 17.6955 | 34.5125 | −0.496% |
| edge-api-hono | **2** | 3 | 3 | **4.1259** | 8.1291 | 21.5651 | −0.798% |
| graphql-engine | 20 | 14 | 14 | 24.608 | 24.527 | 38.4506 | −0.529% |
| search-etl-minisearch | 19 | 15 | 19 | 21.0519 | 20.281 | 39.0189 | −9.389% |
| css-linter-postcss | 13 | 7 | 7 | 15.3348 | 12.9231 | 27.4504 | −0.083% |
| prettier-format-js | 51 | 29.5 | 28 | 57.367 | 41.7089 | 54.7413 | +0.074% |
| async-sse-pipeline | 2.25 | 2 | 3 | **4.6142** | 6.9744 | 21.3537 | −0.725% |
| protocols-msgpack-xml-csv | 27.5 | 12.5 | 14.5 | 30.6305 | 19.512 | 35.5666 | −0.169% |
| spatial-delaunay-rbush | 14 | 9 | 10.5 | 16.1224 | 14.5042 | 29.587 | −0.447% |
| exact3-shop-page | **0.15** | 0.157 | 0.2305 | **4.0865** | 7.75 | 21.865 | −0.762% |
| server-access-log | **0.326** | 0.3345 | 0.534 | **6.37** | 9.8305 | 25.7995 | +0.030% |
| server-position-feed | **0.528** | 0.5355 | 0.602 | **8.168** | 11.62 | 26.3925 | −0.346% |

### Verification

All 3,618 paired measurements matched expected output checks and fuel. Node, Bun and four Ibex configurations agreed on 2,059 lines from four additional programs. The interpreter, old JIT, new JIT and new JIT with the key filter disabled agreed on status, output and fuel at 25 fuel budgets, three JIT thresholds, a 60-second deadline and under GC stress.

All three minis produced identical candidate binaries. E reproduced the same release binary after the regression test was extended to cross a fuel slice and trigger compilation. The intervening changes on main were outside the measured CLI. On ARM64, 192 compiler tests and 253 VM tests passed normally and under GC stress. The compiler tests also passed with key filtering disabled. The 10 end-to-end checks, four Lean comparisons, 83 conformance tests, five library tests and 107 active Test262 core cases passed. Linux x86-64 passed 878 compiler tests, 252 VM tests and 11 end-to-end tests. Both platforms passed Clippy and 52 compiler tests with default features disabled.

[Raw data](results-js-engines-m6-jit.json) under `arm64MapKeys` include engine hashes, inputs, paired samples, pilot results, operation counts and correctness checks.

## String appends and map entry on macOS ARM64

**December 18, 2026.** [The VM change](https://github.com/expo/ibex/commit/9e9a5c5dc78091f2b779264f96fa8b2bdb17bacf) reduces the number of times the interpreter has to process the same short loop. Across the 13 applications the change in total CPU time was **−0.899% (−0.977% to −0.820%)** against [the control](https://github.com/expo/ibex/commit/732a804abba1a9efce507a763f46ba794528e571).

* React server rendering passes array elements to a method that appends them to a captured string. The ARM64 JIT checks the method, array, captured variable and remaining fuel. It can then append a run of strings and return to the original loop. In a separate diagnostic run on E, this handled 73,972 calls in 1,663 successful batches. An indexed getter or a value requiring conversion returns control to JavaScript.
* A compiled `Map.keys()` filter can now start before the first key. In MiniSearch the number of matches handled by the filter rose from 35,393 to 46,708. In 30 paired rounds on E, switching on the earlier entry in the diagnostic binary changed MiniSearch CPU by −1.378% (−1.654% to −1.110%).
* Grouping consecutive allocations of captured variables showed no clear improvement on EarleyBoyer. That experiment stayed out of the release.

### CPU time against the control

The two timed M6 minis each ran 27 rounds followed by 12 more for all applications, with six rounds of all eight fixed workloads in each batch. Each round shuffled workloads. The three configurations rotated over groups of three rounds. The second comparison uses the same executable with `IBEX_JIT_NO_APPEND=1`, which leaves early map entry enabled. Lower is better. Each cell gives the median paired change with a 95% bootstrap interval from 4,000 resamples. Totals sum CPU times within each round before comparison. Peak one-minute load was 3.03.

| Workload | Paired rounds | Change against control | Change against appends disabled |
| --- | ---: | ---: | ---: |
| React server rendering | 78 | −4.802% (−5.100% to −4.555%) | −4.668% (−5.021% to −4.370%) |
| MiniSearch | 78 | −1.224% (−1.479% to −1.071%) | +0.017% (−0.308% to +0.194%) |
| Protocol parsing | 78 | −0.413% (−0.604% to −0.249%) | +0.045% (−0.116% to +0.136%) |
| Position feed | 78 | −0.643% (−0.953% to −0.374%) | −0.198% (−0.327% to +0.164%) |
| All 13 applications | 78 | −0.899% (−0.977% to −0.820%) | −0.468% (−0.577% to −0.427%) |
| Richards | 24 | +0.150% (+0.023% to +0.599%) | −0.048% (−0.283% to +0.394%) |
| DeltaBlue | 24 | +0.278% (+0.048% to +0.659%) | −0.013% (−0.104% to +0.143%) |
| EarleyBoyer | 24 | −0.138% (−0.275% to −0.046%) | −0.030% (−0.122% to +0.162%) |
| All eight fixed workloads | 24 | +0.180% (−0.025% to +0.267%) | +0.155% (+0.033% to +0.257%) |

Fixed-work Richards used 0.15% more CPU and DeltaBlue used 0.28% more. Neither increase was clear with appends toggled in the same binary. The interval for the total against the control includes zero. Against the same binary with appends disabled the fixed-work total rose 0.16%. We did not isolate the cause.

### Timed suite

Six paired rounds compared the three Ibex configurations on the original V8-v7 suite. The overall score changed by +0.493% (−0.194% to +1.257%). The interval includes zero. Higher scores are better.

| V8-v7 score | Change against control | Change against appends disabled |
| --- | ---: | ---: |
| Richards | +0.395% (−1.512% to +2.583%) | −0.448% (−1.313% to +0.705%) |
| DeltaBlue | +0.155% (−1.109% to +0.496%) | −0.199% (−0.645% to +0.581%) |
| Crypto | +0.014% (−0.342% to +0.203%) | −0.107% (−0.809% to +0.200%) |
| RayTrace | −0.339% (−1.536% to +1.479%) | +0.097% (−0.386% to +1.268%) |
| EarleyBoyer | +0.545% (+0.187% to +1.043%) | +0.082% (−0.308% to +0.559%) |
| RegExp | +1.395% (+0.622% to +2.120%) | +0.260% (−0.315% to +1.115%) |
| Splay | +0.503% (−0.099% to +7.491%) | +0.577% (−0.578% to +1.433%) |
| NavierStokes | −0.299% (−1.844% to +0.819%) | −0.232% (−2.138% to +1.820%) |
| Score | +0.493% (−0.194% to +1.257%) | −0.088% (−0.318% to +0.544%) |

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,507.5 | 103,922 | 90,227 | +0.150% |
| DeltaBlue | 14,688 | 157,003.5 | 226,679 | +0.278% |
| Crypto | 43,953.5 | 169,490 | 121,596.5 | −0.046% |
| RayTrace | 38,053 | 359,154 | 246,601 | +0.239% |
| EarleyBoyer | 31,779 | 177,966 | 210,814.5 | −0.138% |
| RegExp | **50,787.5** | 45,640.5 | 29,031 | −0.569% |
| Splay | 50,850 | 72,384.5 | 48,731.5 | +0.154% |
| NavierStokes | **122,356** | 76,314 | 89,396 | −0.773% |
| Score | 35,527.5 | 120,345.5 | 106,431 | — |

Ibex led on **4 of 13 in-app timings** and **6 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds. Bold marks a strict lead over both other engines. Ties are excluded.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.25 | 9 | **8.1356** | 9.6874 | 27.5566 | −0.455% |
| react-dom-ssr | 15 | 9 | 12 | 19.0299 | 17.618 | 34.4673 | −4.802% |
| edge-api-hono | **2** | 3 | 3 | **4.1651** | 8.1022 | 21.5864 | −0.621% |
| graphql-engine | 20 | 14 | 14 | 24.6299 | 24.5071 | 38.4488 | −0.072% |
| search-etl-minisearch | 19 | 15 | 19 | 20.8409 | 20.3074 | 38.9672 | −1.224% |
| css-linter-postcss | 13 | 7 | 7 | 15.2943 | 13.0006 | 27.4362 | −0.835% |
| prettier-format-js | 51 | 29.5 | 28 | 57.2342 | 41.5483 | 54.4388 | −0.414% |
| async-sse-pipeline | 2 | 2 | 2.25 | **4.5698** | 6.9752 | 21.3265 | −0.676% |
| protocols-msgpack-xml-csv | 27 | 12.75 | 14.75 | 30.5918 | 19.5324 | 35.65 | −0.413% |
| spatial-delaunay-rbush | 14 | 9 | 10.5 | 16.149 | 14.513 | 29.5424 | −0.591% |
| exact3-shop-page | **0.1505** | 0.157 | 0.23 | **4.1055** | 7.765 | 22.139 | −0.543% |
| server-access-log | **0.3275** | 0.3365 | 0.537 | **6.387** | 9.8365 | 25.8445 | −0.390% |
| server-position-feed | **0.5265** | 0.5345 | 0.5975 | **8.197** | 11.655 | 26.4295 | −0.643% |

### Verification

All 3,618 paired measurements matched expected output and fuel. Six additional programs produced the same 1,683 lines as Node and Bun. They print long strings in pieces to stay under the Ibex console limit. The interpreter, control JIT and both candidate settings agreed across 180 cases covering fuel limits, collection stress, deadlines and compilation thresholds. These checks include a getter installed during conversion, replacement of the active method and a thrown conversion.

All three minis built identical binaries. After the interval search and HTTP changes landed on main, E rebuilt the VM and compiler and matched both measured binaries byte for byte. On ARM64, 193 compiler tests and 253 VM tests passed normally and under GC stress. The compiler tests also passed with method appends disabled. The 10 end-to-end checks, four Lean comparisons, 83 conformance tests, five library tests and 107 active Test262 core cases passed. Linux x86-64 passed 878 compiler tests, 252 VM tests and 11 end-to-end tests. Both platforms passed Clippy and 52 compiler tests with default features disabled.

[Raw data](results-js-engines-m6-jit.json) under `arm64AppendMethod` include engine hashes, inputs, paired samples, pilot results, operation counts and correctness checks.

## Null and undefined array entries on macOS ARM64

**December 18, 2026.** [The VM change](https://github.com/expo/ibex/commit/71638e60ccaa6caad91209af4187faeab0203277) changed GraphQL CPU time by **−1.696% (−1.886% to −1.557%)** against [the control](https://github.com/expo/ibex/commit/c22aedd40eaa42d36459e218d35158d346e6dfb8). Across all 13 applications the change was **−0.530% (−0.606% to −0.468%)**.

GraphQL loops often read two arrays at the same index. When the elements have the expected `null` or `undefined` values, the JIT can finish several iterations together. It checks each element and stops before a hole, a mismatched value or a call to JavaScript. After a callback it checks the arrays again. The same analysis now identifies suitable loops on x86-64 and ARM64.

A diagnostic run on mini E counted 160,637 such iterations in 36,588 batches. Of six applications checked, only GraphQL entered this code. In 24 paired pilot rounds on E, the first implementation changed GraphQL CPU time by −1.855% (−1.981% to −1.635%). We also tried entering at index initialization and handling the final jump in the helper. Neither variant showed a clear additional benefit, so the release keeps the original jump.

In the separate comparison with other engines, GraphQL finished in 24.42 ms including startup, ahead of Bun at 24.72 ms and Node at 38.82 ms. The margin over Bun was small on both minis. The in-app timer puts Ibex at 20 ms and both peers at 14 ms.

### CPU time against the control

The two timed M6 minis each ran 27 rounds followed by 12 more for all applications, with six rounds of all eight fixed workloads in each batch. Each round shuffled workloads and rotated the three configurations over groups of three. The second comparison uses the same executable with `IBEX_JIT_NO_NULLISH_SCAN=1`. Lower is better. Each cell gives the median paired change with a 95% bootstrap interval from 4,000 resamples. Totals sum CPU times within each round before comparison. Only GraphQL showed a clear application gain when we toggled the scan in the same binary. Peak one-minute load was 2.79.

| Workload | Paired rounds | Change against control | Change against scans disabled |
| --- | ---: | ---: | ---: |
| GraphQL | 78 | −1.696% (−1.886% to −1.557%) | −1.722% (−2.040% to −1.577%) |
| React server rendering | 78 | −0.395% (−0.566% to −0.163%) | +0.021% (−0.162% to +0.185%) |
| MiniSearch | 78 | −0.470% (−0.623% to −0.250%) | +0.043% (−0.287% to +0.234%) |
| Protocol parsing | 78 | −0.117% (−0.267% to −0.069%) | +0.052% (−0.056% to +0.204%) |
| Position feed | 78 | −0.493% (−0.794% to −0.246%) | +0.125% (−0.176% to +0.332%) |
| All 13 applications | 78 | −0.530% (−0.606% to −0.468%) | −0.194% (−0.277% to −0.151%) |
| Richards | 24 | +0.452% (+0.056% to +0.698%) | −0.203% (−0.510% to −0.131%) |
| DeltaBlue | 24 | −0.633% (−0.825% to −0.462%) | −0.037% (−0.304% to +0.214%) |
| EarleyBoyer | 24 | −0.008% (−0.077% to +0.127%) | −0.050% (−0.164% to +0.041%) |
| RayTrace | 24 | +0.151% (−0.125% to +0.347%) | +0.030% (−0.092% to +0.199%) |
| NavierStokes | 24 | +0.819% (+0.630% to +1.098%) | +0.105% (−0.123% to +0.258%) |
| All eight fixed workloads | 24 | −0.138% (−0.258% to +0.044%) | −0.111% (−0.239% to +0.062%) |

With fixed work, NavierStokes used 0.82% more CPU and Richards used 0.45% more. DeltaBlue used 0.63% less. The increases did not recur when toggling the scan in the same binary. The interval for the total spans zero. We have not isolated the cause of the individual changes.

### Timed suite

Six paired rounds compared the three Ibex configurations on the original V8-v7 suite. The overall score changed by +0.147% (−1.092% to +0.551%). The interval includes zero. Higher scores are better. One RayTrace run on D scored 31,344. The other five scored between 37,776 and 38,405. We kept all six observations.

| V8-v7 score | Change against control | Change against scans disabled |
| --- | ---: | ---: |
| Richards | +0.167% (−0.251% to +1.013%) | +0.038% (−0.583% to +0.721%) |
| DeltaBlue | +0.923% (+0.718% to +1.130%) | +0.159% (−0.334% to +0.790%) |
| Crypto | −0.321% (−0.566% to −0.027%) | −0.257% (−0.643% to +0.120%) |
| RayTrace | +0.242% (−9.463% to +0.878%) | +0.245% (−9.114% to +1.177%) |
| EarleyBoyer | +0.166% (−0.836% to +1.118%) | −0.119% (−0.978% to +0.664%) |
| RegExp | +0.451% (−0.397% to +0.629%) | +0.050% (−0.713% to +0.771%) |
| Splay | +0.395% (−0.682% to +2.562%) | +0.693% (−0.469% to +2.054%) |
| NavierStokes | −0.010% (−0.417% to +0.303%) | +0.481% (−0.252% to +0.546%) |
| Score | +0.147% (−1.092% to +0.551%) | +0.122% (−1.137% to +0.279%) |

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,608 | 104,128.5 | 90,140 | +0.452% |
| DeltaBlue | 14,771 | 156,210.5 | 225,528.5 | −0.633% |
| Crypto | 43,838 | 168,990.5 | 121,029 | −0.081% |
| RayTrace | 38,219 | 352,753 | 253,409 | +0.151% |
| EarleyBoyer | 31,753.5 | 176,461.5 | 214,583 | −0.008% |
| RegExp | **50,651** | 45,617.5 | 28,909 | +0.073% |
| Splay | 50,610 | 72,066.5 | 48,703.5 | −0.204% |
| NavierStokes | **122,652.5** | 76,350 | 89,262.5 | +0.819% |
| Score | 35,701 | 120,110.5 | 106,176.5 | — |

Ibex led on **4 of 13 in-app timings** and **7 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds. Bold marks a strict lead over both other engines. Ties are excluded.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4 | 9 | **8.1961** | 9.7144 | 27.7681 | −0.775% |
| react-dom-ssr | 15 | 9 | 12 | 19.2441 | 17.7828 | 34.8487 | −0.395% |
| edge-api-hono | **2** | 3 | 3 | **4.1908** | 8.2415 | 21.9638 | −1.736% |
| graphql-engine | 20 | 14 | 14 | **24.4182** | 24.7179 | 38.8215 | −1.696% |
| search-etl-minisearch | 19 | 15 | 19 | 20.8908 | 20.3418 | 39.0197 | −0.470% |
| css-linter-postcss | 13 | 7 | 7 | 15.4492 | 13.2973 | 28.1195 | −0.359% |
| prettier-format-js | 51 | 29.5 | 28 | 57.3401 | 41.7322 | 54.5542 | −0.162% |
| async-sse-pipeline | 3 | 2 | 3 | **4.6122** | 6.9723 | 21.4438 | −0.818% |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 30.6632 | 19.5738 | 35.8859 | −0.117% |
| spatial-delaunay-rbush | 14 | 9 | 10 | 16.1875 | 14.5671 | 29.8313 | +0.038% |
| exact3-shop-page | **0.156** | 0.1575 | 0.2325 | **4.1145** | 7.8485 | 22.7065 | −0.709% |
| server-access-log | **0.333** | 0.3385 | 0.5405 | **6.37** | 9.955 | 26.341 | −0.546% |
| server-position-feed | **0.5275** | 0.5425 | 0.6355 | **8.1365** | 11.7335 | 27.382 | −0.493% |

### Verification

All 3,618 paired measurements matched expected output and fuel. Seven additional programs produced the same 1,726 lines as Node and Bun. The interpreter, control JIT and both candidate settings agreed across 210 cases covering fuel limits, collection stress, deadlines and compilation thresholds. These checks included changes during callbacks, inherited getters, missing elements, single and double reads, and the existing string append path that shares the array storage checks.

All three minis built identical binaries. A Clippy fix changed the executable, so we repeated the entire comparison. Only the rebuilt binary contributes to the tables above. On ARM64, 194 compiler tests and 253 VM tests passed normally and under GC stress. The compiler tests also passed with the scan disabled. The 10 end-to-end checks, four Lean comparisons, 83 conformance tests, five library tests and 107 active Test262 core cases passed. Linux x86-64 passed 878 compiler tests, 252 VM tests and 11 end-to-end tests. Both platforms passed Clippy and 52 compiler tests with default features disabled.

[Raw data](results-js-engines-m6-jit.json) under `arm64NullishScans` include engine hashes, inputs, paired samples, pilot results, operation counts and correctness checks.

## Field methods called from compiled code on macOS ARM64

**December 18, 2026.** [The VM change](https://github.com/expo/ibex/commit/30179a2500dd4378cec859bb186d8d21530d216b) lets compiled callers use the same verified field operations as the interpreter when a method has finished warming up without a JIT entry. The caller can skip creating a frame after checking the live closure, receiver and remaining stack and fuel. A failed check still enters the ordinary method.

In a diagnostic build on mini E, DeltaBlue took this path 2,903,824 times. A field comparison accounted for 1,694,298 calls and an array push for 1,209,526. Splay used a boolean test 335,843 times. None of the other six fixed workloads or 13 applications took this path. This limits which changes in the table we can attribute to the helper.

### CPU time against the control

Minis D and F each ran 27 application rounds followed by 12 more. Both batches included six rounds of all eight fixed workloads. Each round shuffled workloads and rotated the three configurations over groups of three. [The control](https://github.com/expo/ibex/commit/b0c93c72c7123897d6fa1d3f1087fab36eebba21) used the same compiler and bytecode as the candidate. The second comparison sets `IBEX_JIT_NO_COMPILED_FIELDS=1` on the candidate. Lower is better. Each cell gives the median paired change with a 95% bootstrap interval from 4,000 resamples. Totals sum CPU times within each round before comparison.

| Workload | Paired rounds | Change against control | Change against probe disabled |
| --- | ---: | ---: | ---: |
| GraphQL | 78 | −0.372% (−0.694% to −0.094%) | −0.086% (−0.272% to +0.296%) |
| React server rendering | 78 | −0.245% (−0.444% to −0.016%) | +0.058% (−0.160% to +0.254%) |
| MiniSearch | 78 | +0.471% (+0.082% to +0.683%) | −0.053% (−0.263% to +0.221%) |
| Protocol parsing | 78 | −0.082% (−0.332% to +0.145%) | −0.106% (−0.318% to +0.101%) |
| Position feed | 78 | −0.619% (−1.069% to −0.256%) | −0.096% (−0.470% to +0.473%) |
| All 13 applications | 78 | −0.171% (−0.308% to −0.105%) | +0.009% (−0.046% to +0.060%) |
| Richards | 24 | −0.565% (−1.286% to −0.145%) | +0.137% (−0.830% to +1.127%) |
| Crypto | 24 | +0.415% (+0.089% to +0.521%) | +0.012% (−0.163% to +0.382%) |
| DeltaBlue | 24 | −0.355% (−0.617% to +0.062%) | −1.741% (−2.126% to −1.276%) |
| EarleyBoyer | 24 | +0.199% (+0.021% to +0.585%) | +0.228% (+0.087% to +1.755%) |
| RayTrace | 24 | −0.108% (−0.469% to +0.372%) | −0.162% (−0.336% to +0.256%) |
| NavierStokes | 24 | −0.557% (−0.870% to −0.177%) | −0.068% (−0.497% to +0.181%) |
| All eight fixed workloads | 24 | −0.338% (−0.598% to −0.046%) | −0.480% (−0.653% to +0.024%) |

Against the disabled probe, Splay changed by −2.258% (−2.853% to −1.422%) on D and −1.290% (−3.658% to +0.314%) on F. DeltaBlue changed by −1.893% (−2.196% to −1.644%) and −1.112% (−2.560% to +2.312%) respectively. The larger uncertainty on F matters for DeltaBlue. The combined interval against the control includes zero. A separate 18-round check on D measured −0.365% for DeltaBlue and −1.688% for Splay against the control.

MiniSearch used 0.471% more CPU across both hosts. [A further 60 rounds on D](../issues/closed/20261218-minisearch-uses-more-cpu-after-compiled.md) measured a 0.662% increase. Crypto used 0.415% more CPU, but a further 18 rounds on D gave +0.072% (−0.094% to +0.303%). EarleyBoyer used 0.199% more CPU against the control and 0.228% more against the disabled probe. We have no explanation yet for those changes.

### Timed suite

Six paired rounds compared the three Ibex configurations on the original timed V8-v7 suite. The overall score changed by +0.070% (−10.144% to +8.723%). Higher scores are better. One-minute load peaked at 2.43 on D and 9.97 on F. We kept all runs and repeated the three rotations on D separately. Combining both batches on D gives six paired changes with medians of +0.223% (−0.648% to +0.517%) for DeltaBlue and +0.941% (−1.014% to +1.751%) for Splay. Neither interval excludes zero.

| V8-v7 score | Change against control | Change against probe disabled |
| --- | ---: | ---: |
| Richards | +0.970% (−0.696% to +11.065%) | +1.038% (+0.200% to +6.076%) |
| DeltaBlue | +1.174% (−0.648% to +4.531%) | +1.862% (−4.671% to +5.955%) |
| Crypto | −0.138% (−14.790% to +16.629%) | +0.216% (−15.457% to +6.983%) |
| RayTrace | +0.882% (−15.850% to +29.031%) | +0.538% (−16.078% to +6.624%) |
| EarleyBoyer | −0.606% (−13.444% to +4.214%) | −0.203% (−12.294% to +2.315%) |
| RegExp | −1.162% (−13.625% to +0.518%) | −0.091% (−9.701% to +4.310%) |
| Splay | +1.483% (−4.546% to +6.475%) | −1.617% (−10.021% to +1.990%) |
| NavierStokes | +0.478% (−20.340% to +8.567%) | −0.642% (−23.965% to +0.358%) |
| Score | +0.070% (−10.144% to +8.723%) | +0.582% (−10.643% to +2.255%) |

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,474 | 103,059 | 86,975.5 | −0.565% |
| DeltaBlue | 14,797 | 152,273 | 199,984 | −0.355% |
| Crypto | 43,472.5 | 168,318 | 99,667 | +0.415% |
| RayTrace | 37,128.5 | 339,692 | 231,505.5 | −0.108% |
| EarleyBoyer | 30,646.5 | 172,822.5 | 170,005.5 | +0.199% |
| RegExp | **49,487.5** | 43,089.5 | 27,907 | +0.057% |
| Splay | 49,371.5 | 69,582 | 47,513 | −1.722% |
| NavierStokes | **118,885.5** | 74,905.5 | 86,030.5 | −0.557% |
| Score | 34,525 | 115,647.5 | 94,069 | — |

Ibex led on **3 of 13 in-app timings** and **7 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds. Bold marks a strict lead over both other engines. Ties are excluded.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.5 | 9 | **8.3681** | 10.1347 | 28.4637 | −0.589% |
| react-dom-ssr | 15.5 | 9.5 | 12.25 | 19.5285 | 18.359 | 35.6616 | −0.245% |
| edge-api-hono | **2** | 3 | 3 | **4.3372** | 8.6583 | 22.5627 | −1.138% |
| graphql-engine | 20 | 14.5 | 14 | **24.6816** | 25.1266 | 39.3546 | −0.372% |
| search-etl-minisearch | 19 | 15 | 19 | 21.118 | 20.5063 | 39.4367 | +0.471% |
| css-linter-postcss | 13 | 7 | 7 | 15.2324 | 13.216 | 27.9869 | −0.424% |
| prettier-format-js | 51.5 | 30 | 28 | 57.8878 | 42.1032 | 55.1734 | +0.082% |
| async-sse-pipeline | 2.5 | 2 | 2.5 | **4.5878** | 7.1444 | 21.7489 | −0.959% |
| protocols-msgpack-xml-csv | 28 | 12.5 | 14.5 | 30.8012 | 19.7199 | 36.1286 | −0.082% |
| spatial-delaunay-rbush | 14.25 | 9 | 10.5 | 16.2425 | 14.6864 | 30.1428 | −0.345% |
| exact3-shop-page | 0.1545 | 0.1545 | 0.2325 | **4.1275** | 7.9 | 22.8485 | −0.441% |
| server-access-log | **0.331** | 0.338 | 0.539 | **6.4465** | 10.0375 | 26.3705 | −1.015% |
| server-position-feed | **0.5335** | 0.5595 | 0.6385 | **8.3845** | 12.327 | 28.0165 | −0.619% |

### Verification

The three minis built identical executables. E rebuilt the candidate with the [bilinear test correction](https://github.com/expo/ibex/commit/a9167ca5e8297cd18624ba98d43210baf2971901) and reproduced the timed binary exactly. We used the compiler from the control for all timings. Retesting with the [newer compiler](https://github.com/expo/ibex/commit/d2ab963bd21136389e1ff59c6a0edf0daf97e11b) gave the same runtime hash and 175 passing compiler tests on each architecture. Captured literal dimensions had started folding into a different integer loop on the control. Passing dimensions as arguments restored the test of code generation, scalar results and pauses on both architectures.

The ARM64 test checks method mutations, getters, exceptions and six pause intervals. Six additional programs produced 325 lines matching Bun and Node. Interpreter, control JIT, candidate and disabled probe agreed on output, fuel and status in 180 comparisons, including GC stress. All 195 ARM64 SSA and 253 VM unit tests passed with and without GC stress. All 878 Linux x86-64 SSA and 252 VM tests passed. E also ran the Lean differential tests, conformance, real libraries and Test262 core.

[Raw data](results-js-engines-m6-jit.json) under `arm64CompiledFields` include engine hashes, inputs, paired samples, pilot results, operation counts and correctness checks.

## Map key iterators and string prefixes on macOS ARM64

**December 18, 2026.** [The change](https://github.com/expo/ibex/commit/9cd4dd8a4890984d2c48486bd0455c975624599d) reuses the VM’s native iterator allocator for a resolved zero-argument `Map.keys()` call. A function with a compiled key filter can also enter a string comparison loop after the index initializer. A mismatch preserves the first unequal position. The interpreter handles unsupported inputs and short fuel budgets.

MiniSearch was the only one of the 21 workloads to reach either new path in a diagnostic run on E. The runtime created 50,906 iterators directly in 50,907 attempts. Of 46,710 prefix entries, 22,617 were already at the limit and 24,085 completed in the helper, consuming 86,853 taken backedges. The separate correctness programs also exercised mismatches and observable getters.

### MiniSearch regression check

E ran 96 paired rounds, rotating four configurations over groups of four. The one-minute load peaked at 2.67. Paired CPU time changed by −2.473% (−2.621% to −2.196%) relative to [the revision before compiled field calls](https://github.com/expo/ibex/commit/b0c93c72c7123897d6fa1d3f1087fab36eebba21), −3.203% (−3.450% to −3.009%) relative to the control and −1.904% (−2.136% to −1.699%) relative to the same executable with prefix comparison disabled. Median process CPU times were 20.2995 ms for the candidate, 20.805 ms for the earlier revision, 20.9905 ms for the control and 20.707 ms with the comparison disabled. This recovers the earlier loss. The cause of the original increase remains uncertain.

### CPU time against the control

Minis D and F each ran 27 application rounds followed by 12 more. Both batches included six rounds of all eight fixed workloads. Each round shuffled workloads and rotated the three configurations over groups of three. [The control](https://github.com/expo/ibex/commit/6e4059f1b6019535ad701db53aad9d18c6c811db) used the same compiler and bytecode as the candidate. The second comparison sets `IBEX_JIT_NO_COMPARE_PREFIX=1` on the candidate and keeps direct iterator allocation enabled. Lower is better. Each cell gives the median paired change with a 95% bootstrap interval from 4,000 resamples. Totals sum CPU times within each round before comparison.

| Workload | Paired rounds | Change against control | Change against prefix disabled |
| --- | ---: | ---: | ---: |
| PostCSS | 78 | +0.387% (+0.306% to +0.590%) | −0.049% (−0.184% to +0.092%) |
| Prettier | 78 | −0.099% (−0.180% to +0.014%) | −0.032% (−0.122% to +0.077%) |
| GraphQL | 78 | −0.491% (−0.608% to −0.278%) | −0.312% (−0.455% to −0.008%) |
| React server rendering | 78 | −0.483% (−0.598% to −0.182%) | −0.021% (−0.163% to +0.235%) |
| MiniSearch | 78 | −3.018% (−3.143% to −2.762%) | −1.742% (−1.874% to −1.609%) |
| Protocol parsing | 78 | +0.106% (−0.031% to +0.288%) | −0.049% (−0.336% to +0.170%) |
| Position feed | 78 | +0.126% (−0.051% to +0.291%) | +0.125% (−0.333% to +0.409%) |
| All 13 applications | 78 | −0.496% (−0.543% to −0.432%) | −0.247% (−0.300% to −0.163%) |
| Richards | 24 | +0.993% (+0.446% to +1.348%) | +0.366% (+0.074% to +1.289%) |
| Crypto | 24 | +0.173% (−0.346% to +0.375%) | −0.076% (−0.163% to +0.132%) |
| DeltaBlue | 24 | −1.177% (−1.500% to −0.762%) | −0.092% (−0.869% to +0.105%) |
| EarleyBoyer | 24 | +0.227% (−0.054% to +0.510%) | +0.114% (−0.092% to +0.341%) |
| RayTrace | 24 | −0.037% (−0.424% to +0.109%) | +0.080% (−0.278% to +0.443%) |
| NavierStokes | 24 | −0.054% (−0.213% to +0.463%) | +0.028% (−0.150% to +0.344%) |
| RegExp | 24 | −0.967% (−1.206% to −0.508%) | −0.145% (−0.429% to +0.250%) |
| Splay | 24 | −0.224% (−0.924% to +0.216%) | +0.003% (−0.252% to +0.661%) |
| All eight fixed workloads | 24 | +0.024% (−0.272% to +0.184%) | +0.102% (−0.197% to +0.192%) |

PostCSS used 0.39% more CPU and fixed-work Richards used 0.99% more. Both increases had intervals above zero. The diagnostic counters showed no successful use of either new path there. The comparisons do not isolate the cause. The intervals describe individual rows without a correction for multiple comparisons.

### Timed suite

Six paired rounds compared the three Ibex configurations on the original timed V8-v7 suite. Higher scores are better. The overall change of −0.056% (−13.716% to +4.537%) is inconclusive. The one-minute load peaked at 4.02 on D and 7.86 on F across the primary runs. We kept every round. A second set of rotations on D brought that machine to six paired rounds, with an overall change of +0.417% (−0.306% to +0.773%). E ran three additional pairs, with a peak load of 6.65 and an overall change of +10.650% (−9.879% to +12.367%). Both checks are separate from the primary comparison.

| V8-v7 score | Change against control | Change against prefix disabled |
| --- | ---: | ---: |
| Richards | −0.194% (−11.913% to +19.024%) | −0.187% (−12.389% to +0.490%) |
| DeltaBlue | +0.442% (−4.030% to +21.306%) | −0.065% (−4.842% to +0.399%) |
| Crypto | −0.020% (−16.853% to +18.796%) | +0.478% (−16.517% to +12.530%) |
| RayTrace | +0.340% (−16.018% to +25.206%) | −0.287% (−10.287% to +8.875%) |
| EarleyBoyer | −0.161% (−17.817% to +1.987%) | −0.480% (−9.058% to +28.003%) |
| RegExp | −0.540% (−26.874% to +1.415%) | −1.247% (−26.170% to +21.354%) |
| Splay | −0.738% (−18.364% to +0.892%) | −0.959% (−12.912% to +14.754%) |
| NavierStokes | −1.505% (−28.559% to −0.778%) | −0.975% (−27.427% to +3.403%) |
| Score | −0.056% (−13.716% to +4.537%) | −0.488% (−15.464% to +10.421%) |

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of six runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,267.5 | 101,908 | 89,764.5 | +0.993% |
| DeltaBlue | 14,043.5 | 153,212 | 210,133 | −1.177% |
| Crypto | 41,248 | 163,559.5 | 114,146.5 | +0.173% |
| RayTrace | 35,001 | 352,013 | 217,223.5 | −0.037% |
| EarleyBoyer | 30,630 | 173,239 | 201,935.5 | +0.227% |
| RegExp | **49,553.5** | 44,958 | 25,997 | −0.967% |
| Splay | 50,182.5 | 64,846.5 | 74,898.5 | −0.224% |
| NavierStokes | **121,553** | 74,905.5 | 86,771.5 | −0.054% |
| Score | 33,365 | 114,694.5 | 103,475 | — |

Ibex led on **4 of 13 in-app timings** and **8 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds. Bold marks a strict lead over both other engines. Ties are excluded.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6.5 | 5 | 9 | **8.4293** | 9.988 | 29.1765 | −1.014% |
| react-dom-ssr | 15 | 9 | 12 | 19.2966 | 17.9316 | 35.4174 | −0.483% |
| edge-api-hono | **2** | 3 | 3 | **4.225** | 8.2075 | 22.1414 | −1.020% |
| graphql-engine | 20 | 14 | 14 | **24.6913** | 24.7587 | 38.995 | −0.491% |
| search-etl-minisearch | 21.5 | 19.25 | 25 | **24.6839** | 26.5079 | 49.7678 | −3.018% |
| css-linter-postcss | 13.5 | 7.5 | 7.5 | 16.0712 | 13.7498 | 29.3874 | +0.387% |
| prettier-format-js | 51.5 | 30 | 28 | 58.0362 | 41.9787 | 55.4972 | −0.099% |
| async-sse-pipeline | 2 | 2 | 3 | **4.6308** | 6.9869 | 21.6446 | −0.674% |
| protocols-msgpack-xml-csv | 28 | 12.5 | 14.5 | 30.9112 | 19.5935 | 35.9325 | +0.106% |
| spatial-delaunay-rbush | 14.5 | 9 | 11 | 16.3183 | 14.5537 | 30.2466 | −0.249% |
| exact3-shop-page | **0.1525** | 0.1575 | 0.2315 | **4.1835** | 7.828 | 22.387 | −1.372% |
| server-access-log | **0.3285** | 0.3375 | 0.5355 | **6.509** | 9.911 | 26.487 | −0.969% |
| server-position-feed | **0.528** | 0.5395 | 0.5995 | **8.2375** | 11.6995 | 26.993 | +0.126% |

### Whole-process results by host

Six applications led on both hosts. GraphQL led on D and MiniSearch led on F. We repeated those two applications separately with 120 samples per engine per host and the same inputs. During the repeat the one-minute load peaked at 3.48 on D and 3.54 on F. In the repeat, Ibex led on GraphQL and Bun led on MiniSearch on both machines. All values below are medians in milliseconds.

| Application | Mini | Ibex wall | Bun wall | Node wall | Ibex repeat | Bun repeat | Node repeat |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| GraphQL | D | **24.4526** | 24.6323 | 38.7344 | **24.4616** | 24.5924 | 38.8601 |
| GraphQL | F | 24.93 | 24.8852 | 39.2556 | **24.6164** | 24.7463 | 39.2298 |
| MiniSearch | D | 20.4522 | 20.2951 | 39.5214 | 20.4987 | 20.2158 | 39.4025 |
| MiniSearch | F | **28.9155** | 32.7208 | 60.0142 | 20.6716 | 20.4512 | 39.8019 |

### Verification

All three minis built byte-identical executables. Six additional programs produced 743 lines matching Bun and Node. Interpreter, control JIT, candidate and prefix-disabled runs agreed on output, status and fuel in 180 comparisons, including GC stress. The new ARM64 test covers string boundaries, mismatches, throwing getters and fuel refills. All 196 ARM64 SSA and 253 VM unit tests passed with and without GC stress. All 878 Linux x86-64 SSA and 252 VM tests passed. E also ran the Lean differential tests, conformance, real libraries and Test262 core.

In a separate profile on E, we repeated the MiniSearch body 180 times in one process with a build that retained symbols. A two-second sample recorded 581 top frames in `ibex_dispatch_enter`, 76 in `ibex_pic_get_obj_non_obj_ool`, 64 in `ibex_jit_coll_lookup` and 56 in `ibex_jit_filter_keys`. These counts omit anonymous JIT frames and do not measure end-to-end speed.

[Raw data](results-js-engines-m6-jit.json) under `arm64MapPrefixes` include engine hashes, inputs, paired samples, pilot results, operation counts and correctness checks.

## Predicate walks and call frames on macOS ARM64

**December 18, 2026.** [This revision](https://github.com/expo/ibex/commit/7e23f806a5592db717feb5c1f2c6c6cb02bbdfec) pairs adjacent stores when it enters a compiled function. On a loop that compares one integer field with two globals, the JIT can keep both checked values while following links. The original code handles changes to the object layout, unexpected values and fuel refills. See LLP 0032.002 and LLP 0032.003 §2.2.

On fixed-work Richards the full change used 7.31% less CPU. Disabling only the walk isolates a paired difference of −5.655% (−6.068% to −5.279%). On E the walk added 336 bytes to the hot code of function 31, with identical output and 104,262,006 fuel units. A discarded version skipped the first block on fallback. It caused nine deoptimizations of that function and increased CPU time by 38.9% in its pilot.

### CPU time against the control

Minis D, E and F each ran 27 application rounds followed by 12 more. Both batches included six rounds of all eight fixed workloads. Each round shuffled workloads and rotated the three configurations over groups of three. [The control](https://github.com/expo/ibex/commit/984e3f66fa4e402a702bc38df5288d1bfb90912e) used the same compiler and bytecode as the candidate. The second comparison sets `IBEX_JIT_NO_PACKED_WALK=1` on the candidate and leaves paired stores and the two join passes enabled. Lower is better. Each cell gives the median paired change with a 95% bootstrap interval from 4,000 resamples. Totals sum CPU times within each round before comparison.

| Workload | Paired rounds | Change against control | Change against walk disabled |
| --- | ---: | ---: | ---: |
| PostCSS | 117 | −0.439% (−0.824% to −0.237%) | −0.164% (−0.430% to +0.286%) |
| Prettier | 117 | −0.662% (−0.804% to −0.324%) | −0.077% (−0.176% to +0.054%) |
| GraphQL | 117 | −0.536% (−0.776% to −0.192%) | −0.164% (−0.590% to +0.234%) |
| React server rendering | 117 | −0.922% (−1.086% to −0.594%) | −0.128% (−0.466% to +0.063%) |
| MiniSearch | 117 | −0.527% (−0.756% to −0.252%) | −0.064% (−0.207% to +0.077%) |
| Protocol parsing | 117 | −0.519% (−0.676% to −0.314%) | −0.020% (−0.254% to +0.480%) |
| Position feed | 117 | −1.017% (−1.419% to −0.358%) | −0.233% (−0.605% to +0.326%) |
| All 13 applications | 117 | −0.670% (−0.778% to −0.521%) | −0.151% (−0.258% to −0.030%) |
| Richards | 36 | −7.314% (−8.075% to −6.920%) | −5.655% (−6.068% to −5.279%) |
| Crypto | 36 | −0.270% (−1.132% to +0.171%) | +0.107% (−0.895% to +0.513%) |
| DeltaBlue | 36 | −0.691% (−1.106% to −0.500%) | +0.057% (−0.602% to +0.386%) |
| EarleyBoyer | 36 | −2.443% (−3.679% to −1.793%) | −0.490% (−1.251% to +0.041%) |
| RayTrace | 36 | +0.370% (−0.351% to +1.281%) | +0.072% (−1.675% to +0.632%) |
| NavierStokes | 36 | +0.260% (−0.074% to +1.190%) | −0.256% (−0.622% to +0.135%) |
| RegExp | 36 | −0.571% (−1.144% to −0.274%) | −0.288% (−0.785% to −0.086%) |
| Splay | 36 | +0.580% (−0.465% to +1.329%) | −0.305% (−0.902% to +0.937%) |
| All eight fixed workloads | 36 | −1.832% (−2.543% to −1.491%) | −1.329% (−1.845% to −0.890%) |

### Timed suite

Each mini ran three paired rotations before and three after the application and fixed-work measurements. Higher scores are better. The combined 18 rounds gave a score change of −7.314% (−11.302% to −0.281%). The one-minute load average peaked at 9.52. The timing data include all rotations, including the busy intervals. The lower timed scores warrant a repeat on idle hardware before drawing a conclusion about throughput.

| V8-v7 score | Change against control | Change against walk disabled |
| --- | ---: | ---: |
| Richards | −4.321% (−16.618% to +6.169%) | −8.523% (−25.162% to +5.799%) |
| DeltaBlue | −3.034% (−12.282% to −1.568%) | −6.022% (−24.270% to −1.005%) |
| Crypto | −7.610% (−15.476% to −1.187%) | −7.717% (−24.561% to +1.261%) |
| RayTrace | −9.959% (−25.580% to −4.504%) | −3.242% (−25.488% to +1.576%) |
| EarleyBoyer | −5.786% (−19.937% to −0.475%) | −4.322% (−8.029% to −0.720%) |
| RegExp | −1.314% (−5.464% to +0.821%) | −0.808% (−4.445% to +3.295%) |
| Splay | −1.146% (−15.650% to +1.730%) | −1.862% (−7.599% to +2.251%) |
| NavierStokes | −4.107% (−9.217% to −0.648%) | +0.973% (−5.940% to +3.393%) |
| Score | −7.314% (−11.302% to −0.281%) | −2.986% (−13.761% to +2.522%) |

### Engine comparisons

Ibex led Bun 1.4.5 and Node v26.15.1 on **2 of 8 V8-v7 workloads** (RegExp and NavierStokes). Scores are medians of nine runs of the original timed suite, with three engine orders per mini. Higher scores win. The CPU column compares the candidate with the control on separate fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,986 | 101,479 | 88,467 | −7.314% |
| DeltaBlue | 14,381 | 152,713 | 206,275 | −0.691% |
| Crypto | 42,653 | 165,525 | 116,077 | −0.270% |
| RayTrace | 36,037 | 342,319 | 222,293 | +0.370% |
| EarleyBoyer | 31,229 | 169,945 | 209,645 | −2.443% |
| RegExp | **50,651** | 42,774 | 28,514 | −0.571% |
| Splay | 49,995 | 65,144 | 48,373 | +0.580% |
| NavierStokes | **120,946** | 72,199 | 84,588 | +0.260% |
| Score | 34,866 | 113,037 | 103,824 | — |

Ibex led on **4 of 13 in-app timings** and **7 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. The standalone in-app timers use whole milliseconds. Bold marks a strict lead over both other engines. Ties are excluded.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 4.5 | 9 | **8.4047** | 9.8004 | 28.9436 | −0.760% |
| react-dom-ssr | 16 | 9 | 13 | 19.5058 | 18.351 | 35.7803 | −0.922% |
| edge-api-hono | **2** | 3 | 3 | **4.3081** | 8.6871 | 22.9101 | −0.948% |
| graphql-engine | 21 | 15 | 15 | **25.196** | 26.5921 | 40.1439 | −0.536% |
| search-etl-minisearch | 19 | 15 | 20 | 21.3721 | 21.1994 | 41.9406 | −0.527% |
| css-linter-postcss | 13 | 7 | 7.5 | 15.7953 | 13.5827 | 29.1307 | −0.439% |
| prettier-format-js | 55 | 33.5 | 33.5 | 61.5378 | 46.6983 | 62.7975 | −0.662% |
| async-sse-pipeline | 3 | 2 | 3 | **4.7659** | 7.1123 | 22.4344 | −0.352% |
| protocols-msgpack-xml-csv | 37 | 19 | 20 | 41.5113 | 28.4245 | 47.6594 | −0.519% |
| spatial-delaunay-rbush | 20 | 12.5 | 15 | 22.8765 | 19.775 | 39.9751 | −0.544% |
| exact3-shop-page | **0.171** | 0.21 | 0.304 | **5.814** | 10.458 | 29.453 | −0.797% |
| server-access-log | **0.357** | 0.446 | 0.725 | **7.91** | 12.526 | 33.359 | −0.987% |
| server-position-feed | **0.604** | 0.718 | 0.774 | **10.62** | 15.734 | 34.55 | −1.017% |

### Verification

All three hosts produced byte-identical executables. F initially reused a C archive from a pilot. We excluded that executable, rebuilt the VM and restarted the full run on F. Each of the 5,427 timed runs against the control and the variant with the walk disabled used the same compiler, bytecode, expected output and fuel as its counterparts.

Eight additional programs produced 583 lines matching Bun and Node. Interpreter, control JIT, candidate and walk-disabled runs agreed on status, output and fuel for all 240 boundary comparisons. The new pause test compares each interpreter pause to the JIT under the same collection settings. All 197 ARM64 SSA and 253 VM unit tests passed with and without GC stress. All 878 Linux x86-64 SSA and 252 VM tests passed. E also ran the Lean differential tests, conformance, real libraries and Test262 core.

[Raw data](results-js-engines-m6-jit.json) under `arm64PredicateWalks` include engine hashes, inputs, paired samples, host load, pilot results and correctness checks.

## Shared field offsets and Map calls on macOS ARM64

**December 18, 2026.** In [`04f5f3f1`](https://github.com/expo/ibex/commit/04f5f3f142eb3c926a422dc8591ded486cff52cc), the ARM64 JIT can use a fixed field offset when all observed shapes agree on the slot. Each such read checks the receiver, shape and actual capacity. For one-argument Map calls on macOS ARM64, dispatch checks the receiver type first, verifies the prototype lookup and reloads the function before calling the native lookup helper. The interpreter-only mobile builds are unchanged.

Against [`0cafe7ef`](https://github.com/expo/ibex/commit/0cafe7ef042c6fa07a8f5707d6da9b6d27810d7b), MiniSearch used 3.11% less CPU and fixed-work Splay used 1.36% less. Across 13 applications the change was −0.633% (−0.871% to −0.473%). The eight fixed V8 workloads together changed by −0.104% (−0.346% to +0.374%).

### Paired runs and peer comparisons

Minis D, E and F ran the same release builds. Each host ran 24 application rounds and six fixed-work rounds, then a second batch of 18 and six after the timed suites. Within a round, each workload ran once on each binary with identical bytecode. We shuffled workloads, randomized binary order for each workload and reversed it in the next round. The CPU columns report median paired changes in child CPU time with 95% bootstrap intervals across host-round pairs. We summed each round before computing total changes. These intervals are exploratory and do not adjust for multiple comparisons.

Ibex beat Bun 1.4.5 and Node v26.15.1 on **2 of 8 timed V8-v7 tests**. Each score is the median of nine runs of the original suite, with three engine orders per mini. Higher wins. For the last column, each mini separately ran four alternating pairs of the control and candidate on the full timed suite. The paired score change was +0.475% (−2.590% to +3.988%). Intervals for every timed row include zero. One-minute load averages reached 10.4 across the measurements.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change, 36 pairs | Timed score change, 12 pairs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 10,343 | 93,056 | 89,526 | −0.844% (−1.490% to −0.212%) | +3.068% (−5.679% to +8.559%) |
| DeltaBlue | 13,878 | 139,423 | 219,545 | −0.101% (−0.843% to +0.455%) | −1.391% (−6.098% to +7.333%) |
| Crypto | 40,362 | 148,529 | 116,918 | −0.718% (−1.549% to +0.051%) | −1.063% (−9.945% to +15.962%) |
| RayTrace | 35,297 | 289,262 | 244,196 | +0.024% (−0.686% to +1.530%) | −3.770% (−15.508% to +16.158%) |
| EarleyBoyer | 30,643 | 162,699 | 167,435 | −0.066% (−0.265% to +0.670%) | −1.485% (−6.757% to +8.270%) |
| RegExp | **49,235** | 41,317 | 26,911 | +0.840% (−0.142% to +2.351%) | −1.103% (−4.856% to +1.950%) |
| Splay | 47,493 | 62,238 | 45,806 | −1.362% (−2.177% to −0.233%) | +5.399% (−3.944% to +19.697%) |
| NavierStokes | **116,049** | 68,116 | 83,317 | −1.083% (−2.186% to −0.714%) | +2.397% (−9.788% to +17.765%) |
| Score | 33,844 | 102,951 | 102,855 | — | +0.475% (−2.590% to +3.988%) |

Ibex led on **4 of 13 in-app timings** and **8 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Lower wins. Each host took 48 samples per standalone application and 36 per additional application. Whole-process time includes startup. The paired CPU comparison uses separate runs. MiniSearch and async SSE tied Bun on median in-app time. On each of those two workloads Bun won on two hosts and tied on one. Ibex won both on whole-process time on all three hosts. Ibex led Bun on the position feed by 0.002 ms in the aggregate even though Bun was faster on two hosts. Treat close outcomes as sensitive to sampling and host load.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change, 126 pairs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 9 | 6 | 12 | **11.1963** | 12.5135 | 35.3364 | −0.207% (−0.880% to +0.719%) |
| react-dom-ssr | 18 | 11 | 14 | 23.3734 | 22.3135 | 41.3669 | −0.239% (−0.563% to +0.477%) |
| edge-api-hono | **3** | 4 | 4 | **6.1471** | 10.7123 | 27.7935 | −1.157% (−2.247% to −0.042%) |
| graphql-engine | 23 | 18.5 | 20 | **28.656** | 31.9491 | 50.111 | −0.443% (−0.967% to +0.373%) |
| search-etl-minisearch | 21 | 21 | 26 | **23.6364** | 27.7875 | 51.4502 | −3.106% (−3.704% to −2.586%) |
| css-linter-postcss | 15 | 8 | 9 | 18.4895 | 16.146 | 34.1437 | −0.523% (−0.901% to −0.018%) |
| prettier-format-js | 58 | 38 | 37.5 | 66.5464 | 53.2306 | 69.1341 | −0.247% (−1.027% to +0.316%) |
| async-sse-pipeline | 3 | 3 | 4 | **6.8442** | 10.1444 | 29.3546 | +1.251% (+0.198% to +2.351%) |
| protocols-msgpack-xml-csv | 34 | 18 | 20 | 39.9319 | 27.2025 | 47.5177 | −0.561% (−1.289% to +0.295%) |
| spatial-delaunay-rbush | 21 | 14 | 17 | 24.2095 | 22.5062 | 44.8837 | +0.044% (−0.388% to +0.771%) |
| exact3-shop-page | **0.157** | 0.161 | 0.235 | **4.448** | 8.01 | 23.51 | +0.523% (−1.674% to +2.931%) |
| server-access-log | **0.335** | 0.354 | 0.555 | **7.174** | 10.973 | 29.521 | −0.083% (−1.033% to +0.417%) |
| server-position-feed | **0.583** | 0.585 | 0.698 | **9.331** | 13.426 | 30.998 | −0.395% (−0.728% to +0.443%) |

### What changed in the hot paths

On F, the first compilation of Splay function 38 shrank from 5,424 to 5,120 bytes of hot code. Both executions charged 8,197,471 fuel units. In a separate instrumented MiniSearch run the shortcut completed 343,163 calls. Seven applications used this shortcut. The async pipeline and the spatial app recorded no hits. We excluded this instrumented build from all timed comparisons.

The async pipeline changed by +1.251% (+0.198% to +2.351%) in the main comparison and the spatial app by +0.044% (−0.388% to +0.771%). A separate 96-round follow-up on F compared both with MiniSearch. Changes were +0.105% (−1.956% to +3.407%) for async, +0.877% (−0.361% to +2.837%) for spatial and −3.676% (−6.114% to −1.672%) for MiniSearch. Only the MiniSearch interval excluded zero in that follow-up.

A trial shortening the checks for writes on E showed no clear improvement in total application CPU time and increased spatial CPU time. We kept the original write path.

### Verification

All three minis produced identical binaries. All 3,852 measured executions in the two fixed-work and application batches matched the control’s output and fuel. Five additional programs produced 657 lines matching Bun and Node. The interpreter, control JIT, candidate and candidate with field specialization disabled agreed on output, status and fuel in 150 checks. The new tests cover shape IDs and slots beyond the immediate range, capacity misses, Map reinsertion, method replacement and shadowing. All 198 ARM64 compiler tests and 18 collection tests passed on D. On Linux x86-64, 878 compiler tests and the same 18 collection tests passed.

[Raw measurements](results-js-engines-m6-jit.json) under `arm64SharedFieldOffsets` include binary and input hashes, pilot summaries, host load, timing pairs and correctness results.

## Indexed arithmetic and Map key iterators on macOS ARM64

**December 18, 2026.** In [`e5f4bcf7`](https://github.com/expo/ibex/commit/e5f4bcf75b34acd9131878c42a0ccf75aaa8caab), the ARM64 JIT checks whether a numeric index is exact with the processor’s JSCVT instruction where available. In a loop that updates an integer array, it loads the source and destination with scaled offsets and checks both tagged integers together. The two arrays can overlap. For zero-argument calls on a Map, the macOS ARM64 dispatcher checks the live method before allocating a key iterator. The interpreter-only mobile builds are unchanged.

Against [`5585a204`](https://github.com/expo/ibex/commit/5585a204bf81fb7e8478e8dbe28c92a334481593), MiniSearch used 0.78% less CPU and fixed-work Crypto used 3.08% less. Across 13 applications the change was +0.126% (−0.020% to +0.245%). The eight fixed V8 workloads together changed by −0.531% (−1.793% to +0.308%).

### Paired runs and peer comparisons

Minis D, E and F ran the same release builds. Each host ran 24 application rounds and six fixed-work rounds, then a second batch of 18 and six after the three-engine runs. Within a round, each workload ran once on each binary with identical bytecode. We shuffled workloads, randomized binary order for each workload and reversed it in the next round. The CPU columns report median paired changes in child CPU time with 95% bootstrap intervals across host-round pairs. We summed each round before computing total changes. These intervals are exploratory and do not adjust for multiple comparisons.

Ibex beat Bun 1.4.5 and Node v26.15.1 on **2 of 8 timed V8-v7 tests**. Each score is the median of nine runs of the original suite, with three engine orders per mini. Higher wins. For the last column, each mini separately ran four alternating pairs of the control and candidate on the full timed suite. The paired score change was +0.064% (−3.397% to +5.976%). RegExp and NavierStokes led on all three minis by host median. On Splay, Ibex beat Node in the pooled median but only led it on D. One-minute load averages reached 81.5 across the measurements.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change, 36 pairs | Timed score change, 12 pairs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 10,629 | 87,164 | 92,897 | +0.347% (−0.793% to +1.214%) | −0.123% (−2.832% to +3.953%) |
| DeltaBlue | 14,143 | 131,013 | 224,266 | +0.116% (−0.204% to +1.812%) | −0.335% (−1.376% to +5.976%) |
| Crypto | 41,701 | 133,774 | 102,807 | −3.083% (−4.846% to −1.967%) | +2.804% (+1.117% to +12.532%) |
| RayTrace | 34,705 | 280,530 | 245,602 | −0.381% (−2.824% to +0.314%) | +0.194% (−6.652% to +6.915%) |
| EarleyBoyer | 29,550 | 158,285 | 192,198 | −0.515% (−1.667% to +0.076%) | −0.419% (−5.506% to +6.361%) |
| RegExp | **46,960** | 42,998 | 28,093 | +0.249% (−0.140% to +0.647%) | +0.140% (−5.597% to +5.425%) |
| Splay | 49,302 | 65,543 | 48,245 | +0.204% (−0.722% to +1.300%) | −1.702% (−3.435% to +2.709%) |
| NavierStokes | **109,668** | 71,232 | 81,620 | +0.405% (−0.083% to +0.565%) | −2.951% (−13.539% to +2.320%) |
| Score | 31,558 | 105,446 | 100,863 | — | +0.064% (−3.397% to +5.976%) |

Ibex led on **4 of 13 in-app timings** and **8 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Lower wins. Each host took 48 samples per standalone application and 36 per additional application. Whole-process time includes startup. The paired CPU comparison uses separate runs. Treat close outcomes as sensitive to sampling and host load.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change, 126 pairs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 5 | 9 | **8.4911** | 9.9048 | 28.8005 | +0.354% (+0.091% to +0.553%) |
| react-dom-ssr | 15 | 9 | 12 | 19.2516 | 17.8547 | 35.6445 | +0.223% (−0.039% to +0.641%) |
| edge-api-hono | **2** | 3 | 3 | **4.3425** | 8.2233 | 22.3043 | +0.356% (−0.405% to +0.776%) |
| graphql-engine | 20 | 14 | 14 | **24.669** | 24.7946 | 39.2918 | +0.250% (+0.133% to +0.476%) |
| search-etl-minisearch | 18 | 15 | 19 | **19.8504** | 20.4795 | 39.8692 | −0.776% (−1.042% to −0.320%) |
| css-linter-postcss | 13 | 7 | 7 | 15.4084 | 13.0645 | 28.2687 | +0.129% (−0.199% to +0.381%) |
| prettier-format-js | 52 | 30 | 28 | 58.1826 | 41.9636 | 55.7565 | +0.379% (+0.062% to +0.693%) |
| async-sse-pipeline | 3 | 2 | 3 | **4.6123** | 7.0471 | 21.9904 | −0.516% (−0.969% to +0.371%) |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 30.8919 | 19.6572 | 36.4235 | −0.214% (−0.434% to +0.201%) |
| spatial-delaunay-rbush | 14.5 | 9 | 11 | 16.3012 | 14.5751 | 30.0627 | +0.132% (−0.061% to +0.404%) |
| exact3-shop-page | **0.155** | 0.159 | 0.233 | **4.249** | 7.977 | 23.156 | −0.553% (−1.402% to +0.458%) |
| server-access-log | **0.33** | 0.338 | 0.538 | **6.457** | 10.116 | 26.784 | −0.290% (−0.805% to +0.364%) |
| server-position-feed | **0.532** | 0.542 | 0.604 | **8.317** | 11.751 | 27.074 | −0.127% (−0.593% to +0.366%) |

### What the pilots showed

The first MiniSearch trial with a cached check for `Map.keys` used 0.63% less CPU on D. Sharing the live method check with `get` and `has` saved 0.73% on E. Trying to combine a field read with a following Map call showed no similar gain on F.

We also tried two ways of walking checked ranges. Counting down with post-indexed memory instructions took 1.00% less CPU on fixed-work Crypto on D. Using the number of completed writes as a scaled offset took 2.68% less on F. Those were separate experiments on different hosts. We kept the scaled offsets, which leave the completed count available at every exit.

### Checks for host load and small changes

E reached a one-minute load average of 81.5. We retained every run. Recomputing with D and F alone gave −3.083% (−5.233% to −2.358%) for fixed-work Crypto and −0.676% (−1.025% to −0.247%) for MiniSearch.

In a separate untimed run, the direct iterator allocation succeeded 50,896 times on MiniSearch. We also selected MiniSearch and five possible regressions from the first two batches for follow-up. Each mini used 96 additional rounds, rotating the control, candidate and a third build. The table compares only the candidate and control. These data are separate from the primary comparison.

| Application | Follow-up CPU change, 288 pairs |
| --- | ---: |
| search-etl-minisearch | −0.588% (−0.780% to −0.439%) |
| react-tsx-native | +0.239% (−0.006% to +0.451%) |
| edge-api-hono | −0.142% (−0.547% to +0.374%) |
| spatial-delaunay-rbush | +0.143% (−0.012% to +0.289%) |
| graphql-engine | +0.426% (+0.303% to +0.493%) |
| prettier-format-js | +0.490% (+0.411% to +0.606%) |

GraphQL and Prettier used more CPU in both batches of comparisons. Neither used the new iterator shortcut in the instrumented run. Neither showed the integer product loop in the optimized instruction dumps. We tried removing individual changes, checking the cache before the receiver and aligning the dispatcher to 64, 128 and 4,096 bytes. None established a consistent recovery. We [recorded both regressions](../issues/20261218-recover-graphql-and-prettier-cpu-time.md).

### Verification

All three minis produced identical binaries. All 3,852 measured executions in the two fixed-work and application batches matched the control’s output and fuel. Five additional programs produced 1,069 lines matching Bun and Node. The interpreter, control JIT, candidate and candidate with wide products disabled agreed on output, status and fuel in 150 checks. The regression tests cover fractional and oversized keys, negative zero, overlapping writes, late failures in the loop, clearing a Map while iterating, method replacement and shadowing.

[Raw measurements](results-js-engines-m6-jit.json) under `arm64IndexedProductsAndMapKeys` include binary and input hashes, pilot summaries, host load, timing pairs and correctness results.

## Numeric fields across object layouts and direct calls on ARM64

**December 18, 2026.** In [9df7dfec](https://github.com/expo/ibex/commit/9df7dfec00699f9e9ccc47741a15fb99da28787d) the ARM64 JIT can read numbers directly when up to four object layouts place the fields at different offsets. A shape check selects the starting offset. The code checks the furthest field against the live object capacity before reading. A changed layout, getter or nonnumeric value returns control to the interpreter at a safe bytecode position. The release also shortens field writes and direct calls, including the lookup of an installed callee on macOS.

In the last compilation of Splay's tree operation (function 38) on D, the compiler emitted 4,784 hot bytes and 5,752 cold bytes, down from 5,040 hot bytes and 6,640 cold bytes in [43ea662a](https://github.com/expo/ibex/commit/43ea662a89fb8e96b0eaba5334d573709386eb09). The compiler generated checks for three groups of numeric fields in each compilation. We ran 64 additional pairs per host on Splay with the same executable, alternating the default and `IBEX_JIT_NO_POLY_NUMBERS=1`. The median CPU change from enabling this optimization alone was **−2.942% (−3.175% to −2.681%)**. The median changes were −2.993% on D, −2.785% on E and −2.939% on F. With all changes, CPU time across 13 applications changed by −0.420% (−0.743% to −0.220%) and across all eight fixed inputs by −0.669% (−2.044% to +0.851%).

Minis D, E and F ran the same release builds. Each host ran 24 application rounds and six fixed-work rounds, then a second batch of 18 and six after the three-engine runs. Within a round, each workload ran once on each binary with identical bytecode. We shuffled workloads, randomized binary order for each workload and reversed it in the next round. The CPU columns report median paired changes in child CPU time with 95% bootstrap intervals across host-round pairs. We summed each round before computing total changes. These intervals are exploratory and do not adjust for multiple comparisons.

Ibex beat Bun 1.4.5 and Node v26.15.1 on **2 of 8 timed V8-v7 tests**. Each score is the median of nine runs of the original suite, with three engine orders per mini. Higher wins. Each mini separately ran four alternating pairs of the control and candidate on the full timed suite. The paired score change was +1.341% (−0.744% to +2.270%). Richards was the only individual timed score with an interval above zero. Splay scores varied substantially across individual runs. Both Bun and Node led Ibex on the pooled Splay score.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change, 36 pairs | Timed score change, 12 pairs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 10,767 | 86,377 | 88,520 | −2.074% (−3.823% to −0.700%) | +1.779% (+0.803% to +4.510%) |
| DeltaBlue | 12,232 | 127,462 | 224,319 | −0.114% (−1.433% to +2.834%) | +0.733% (−1.211% to +2.017%) |
| Crypto | 38,026 | 122,682 | 117,476 | +0.648% (−1.786% to +1.568%) | +0.257% (−11.489% to +4.151%) |
| RayTrace | 31,788 | 257,481 | 243,974 | +0.761% (−0.461% to +6.205%) | +3.812% (−1.658% to +6.218%) |
| EarleyBoyer | 25,386 | 138,808 | 193,983 | +0.042% (−2.566% to +1.815%) | +0.316% (−0.089% to +0.757%) |
| RegExp | **43,684** | 35,185 | 28,093 | +0.629% (−0.162% to +3.216%) | +0.000% (−1.108% to +0.670%) |
| Splay | 42,807 | 51,363 | 46,548 | −2.895% (−4.439% to −1.112%) | −0.928% (−7.218% to +0.082%) |
| NavierStokes | **96,512** | 63,155 | 84,143 | −0.428% (−0.886% to +0.910%) | +0.613% (−9.172% to +2.108%) |
| Score | 30,513 | 96,081 | 103,987 | — | +1.341% (−0.744% to +2.270%) |

Ibex led on **4 of 13 in-app timings** and **8 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Lower wins. Each host took 48 samples per standalone application and 36 per additional application. Whole-process time includes startup. The paired CPU comparison uses separate runs. Treat close outcomes as sensitive to sampling and host load.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change, 126 pairs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 7 | 5 | 9 | **8.7932** | 10.5201 | 29.8754 | +0.102% (−0.707% to +0.640%) |
| react-dom-ssr | 18 | 12 | 16 | 23.2747 | 23.1045 | 43.8218 | +0.080% (−0.807% to +0.583%) |
| edge-api-hono | **3** | 4 | 4 | **6.7701** | 11.8233 | 29.7867 | +0.921% (−0.301% to +1.723%) |
| graphql-engine | 24 | 19 | 20 | **29.7398** | 33.3514 | 50.8896 | −0.476% (−0.841% to +0.004%) |
| search-etl-minisearch | 19 | 17 | 22 | **22.1024** | 24.7486 | 45.5689 | −0.233% (−0.872% to +0.209%) |
| css-linter-postcss | 15 | 9 | 9 | 18.9472 | 16.3848 | 35.1735 | −0.094% (−0.720% to +0.576%) |
| prettier-format-js | 71 | 46.5 | 43.5 | 80.0891 | 63.086 | 79.6863 | −0.423% (−0.975% to +0.111%) |
| async-sse-pipeline | 4 | 3 | 4 | **7.0174** | 9.8243 | 29.3394 | +0.408% (−0.929% to +1.657%) |
| protocols-msgpack-xml-csv | 37 | 17.5 | 21 | 41.7742 | 27.1227 | 50.3415 | −0.362% (−1.249% to +0.005%) |
| spatial-delaunay-rbush | 20 | 13 | 16 | 23.0609 | 20.8208 | 42.259 | −0.921% (−1.087% to −0.448%) |
| exact3-shop-page | **0.2** | 0.226 | 0.354 | **6.936** | 13.267 | 34.46 | +0.205% (−0.824% to +2.121%) |
| server-access-log | **0.391** | 0.46 | 0.761 | **8.996** | 14.29 | 37.161 | −0.111% (−1.779% to +1.057%) |
| server-position-feed | **0.649** | 0.735 | 0.774 | **10.544** | 16.043 | 34.037 | −0.179% (−1.126% to +0.559%) |

### Host load and controls

We retained every measured pair. One-minute load averages reached 15.3 on D, 169.2 on E and 7.5 on F. Concurrent builds were visible on E. Using D and F alone, the full CPU change was −0.265% (−0.503% to −0.043%) for applications and −2.801% (−5.423% to −1.072%) on Splay.

Separate trials tested branch weighting, alignment and tail duplication in the interpreter. None showed a reliable application gain. Selecting a slot without branching for two different layouts used 5.94% more CPU on Splay in the trial on E. We retained the branch.

### Comparison with the earlier build

The previous [GraphQL and Prettier measurements](#indexed-arithmetic-and-map-key-iterators-on-macos-arm64) showed small CPU increases. On D and F we rebuilt [5585a204](https://github.com/expo/ibex/commit/5585a204bf81fb7e8478e8dbe28c92a334481593) and checked that its executable matched the one from that study. We ran that build, [43ea662a](https://github.com/expo/ibex/commit/43ea662a89fb8e96b0eaba5334d573709386eb09) and [9df7dfec](https://github.com/expo/ibex/commit/9df7dfec00699f9e9ccc47741a15fb99da28787d) in rotating groups of three. Each host ran 96 rounds of four apps and 24 rounds of two fixed workloads. Each column compares the first build in its heading with the second.

| Workload | Control vs earlier | Selected vs control | Selected vs earlier |
| --- | ---: | ---: | ---: |
| graphql-engine | +0.616% (+0.405% to +0.752%) | −0.332% (−0.598% to −0.096%) | +0.281% (−0.093% to +0.489%) |
| prettier-format-js | +0.440% (+0.352% to +0.593%) | −0.167% (−0.324% to −0.038%) | +0.203% (+0.071% to +0.348%) |
| search-etl-minisearch | −0.859% (−1.137% to −0.613%) | +0.069% (−0.166% to +0.277%) | −0.664% (−1.052% to −0.415%) |
| spatial-delaunay-rbush | +0.087% (−0.049% to +0.275%) | −0.771% (−0.975% to −0.561%) | −0.595% (−0.770% to −0.292%) |
| fixed-crypto | −2.722% (−3.238% to −2.201%) | −0.002% (−1.002% to +0.516%) | −2.831% (−3.527% to −2.283%) |
| fixed-splay | +0.204% (−0.502% to +0.794%) | −2.766% (−3.539% to −2.209%) | −2.787% (−3.319% to −1.767%) |

Against the control, both GraphQL and Prettier used less CPU in the focused comparison. Relative to the earlier build, GraphQL’s interval still included zero and Prettier remained slightly slower. MiniSearch and Crypto retained their earlier improvements. The [regression issue](../issues/20261218-recover-graphql-and-prettier-cpu-time.md) stays open.

### Verification

All three minis produced identical executables. The input check caught an older timed bytecode file in a deployment archive. We restored the pinned version and verified both script and bytecode before timing. The fixed inputs were unchanged. The JIT-enabled CLI grew by 16 bytes. The paired application and fixed-work batches had 3,852 measured executions. Output checks and fuel matched throughout. The macOS ARM64 SSA suite passed 201 tests and the Linux x86-64 suite passed 880. Each of the conformance, library and Test262-core suites passed in the interpreter and with JIT. Conformance and library runs also passed with GC stress. Five additional programs produced 4,463 lines of matching output across Node, Bun and Ibex. Across 150 settings and program combinations we compared the interpreter, control JIT, selected JIT and selected JIT with numeric layout fusion disabled at different fuel limits and compilation thresholds and with GC stress enabled.

[Raw measurements](results-js-engines-m6-jit.json) under `arm64NumericLayoutsAndCalls` include input hashes, release hashes, samples, load, pilot summaries and correctness checks.

## Choosing arguments and forwarding array appends on macOS ARM64

**December 18, 2026.** [1f9b890e](https://github.com/expo/ibex/commit/1f9b890eb0bf351a70b48e7127689090bf231e17) lets a saved method compare integer fields or return the original object selected by that comparison. Two methods can also pass a value through to a single native array append. Ibex checks the current methods, object shapes, stack space and fuel before skipping the calls. On a miss it enters the saved method with its original arguments. These shortcuts require the macOS ARM64 JIT.

Fixed DeltaBlue used **2.84% less CPU** against [271f86d2](https://github.com/expo/ibex/commit/271f86d2ca9397586211f003a4d3715930afa6cb). The change was −4.219% (−6.822% to −0.450%) over 27 pairs in the same executable with `IBEX_JIT_NO_ARG_SELECT=1` and `IBEX_JIT_NO_SAVED_PUSH=1` in the control. With both shortcuts enabled, the number of instructions retired changed by −2.297% against that control. Each mini measured six rounds in rotating order with `/usr/bin/time -lp`.

Minis D, E and F ran matching release builds on identical bytecode. Each ran 42 app rounds and nine rounds of fixed DeltaBlue and RegExp with all three settings. After comparing against Bun and Node, each ran the two releases for 22 app rounds and six rounds of all eight fixed inputs. We randomized and rotated the order for each workload. Changes are medians of paired percent differences. Parentheses give 95% bootstrap intervals over pairs, with 4,000 resamples. These are exploratory comparisons across many workloads.

Ibex beat Bun 1.4.5 and Node v26.15.1 on **2 of 8 timed V8-v7 tests**. Higher scores win. Each score is the median of nine runs with three engine orders per mini. Separately, each mini ran the two Ibex versions twice in opposite orders. Lower CPU time wins on the fixed inputs. DeltaBlue and RegExp have 45 fixed pairs each. The other six have 18 each.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change | Timed score change, 6 pairs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 7,442 | 90,543 | 82,201 | −1.481% (−3.598% to +0.965%) | +0.566% (−22.055% to +15.206%) |
| DeltaBlue | 10,585 | 119,442 | 167,867 | −2.841% (−3.897% to −2.341%) | +8.300% (−5.298% to +36.244%) |
| Crypto | 33,309 | 118,887 | 86,860 | −0.379% (−2.295% to +0.917%) | −0.434% (−8.291% to +14.742%) |
| RayTrace | 28,165 | 259,736 | 207,493 | −0.293% (−1.973% to +1.817%) | +28.610% (−1.622% to +32.714%) |
| EarleyBoyer | 24,330 | 138,749 | 144,350 | −1.070% (−9.097% to +0.774%) | +10.531% (−11.445% to +25.268%) |
| RegExp | **43,502** | 39,719 | 21,911 | +0.724% (+0.060% to +1.580%) | +0.868% (−21.561% to +16.349%) |
| Splay | 46,377 | 64,109 | 47,627 | +3.284% (+0.202% to +5.793%) | −3.358% (−22.004% to +23.808%) |
| NavierStokes | **106,848** | 63,452 | 68,412 | −0.291% (−0.814% to +1.488%) | −5.783% (−18.526% to +4.180%) |
| Score | 28,103 | 94,123 | 82,919 | — | +4.966% (−7.099% to +9.347%) |

The overall timed score changed by +4.966% (−7.099% to +9.347%) and DeltaBlue by +8.300% (−5.298% to +36.244%). Both intervals include zero. On the fixed inputs, total CPU time changed by −0.715% (−2.205% to −0.433%). That total uses only the 18 pairs that cover all eight workloads.

Ibex led on **3 of 13 in-app timings** and **9 of 13 whole-process timings**. Hono tied both peers at 3 ms in-app. The async SSE pipeline tied Bun at 2 ms and beat Node. The wall-time lead over Bun on PostCSS was only 0.055 ms. Times are medians of host medians in milliseconds. Lower wins. Each host took 48 samples per standalone application and 36 per additional application. Whole-process time includes startup. The paired CPU comparison uses separate runs. Treat close outcomes as sensitive to sampling and host load.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change, 192 pairs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 5 | 9 | **8.5316** | 10.0294 | 29.0197 | −0.287% (−0.547% to +0.006%) |
| react-dom-ssr | 16 | 10 | 13 | 19.7745 | 18.2398 | 36.1153 | +0.034% (−0.102% to +0.193%) |
| edge-api-hono | 3 | 3 | 3 | **5.0934** | 9.1643 | 23.7989 | −0.570% (−0.998% to −0.194%) |
| graphql-engine | 21 | 16 | 15 | **25.9972** | 27.841 | 42.5038 | −0.397% (−0.573% to −0.273%) |
| search-etl-minisearch | 19 | 15 | 20.5 | **21.0284** | 21.4146 | 42.056 | −0.003% (−0.320% to +0.132%) |
| css-linter-postcss | 19 | 13 | 13 | **23.4278** | 23.4829 | 44.0018 | −0.830% (−1.053% to −0.600%) |
| prettier-format-js | 60 | 38 | 39 | 68.6401 | 53.9923 | 71.6475 | +0.043% (−0.122% to +0.174%) |
| async-sse-pipeline | 2 | 2 | 3 | **4.7679** | 7.2969 | 22.8566 | +0.090% (−0.421% to +0.567%) |
| protocols-msgpack-xml-csv | 29 | 14 | 16 | 32.3535 | 21.5689 | 38.6904 | +0.147% (−0.019% to +0.268%) |
| spatial-delaunay-rbush | 15 | 9 | 11 | 16.7078 | 15.1659 | 31.7026 | −0.153% (−0.345% to +0.131%) |
| exact3-shop-page | **0.155** | 0.165 | 0.234 | **4.197** | 8.058 | 23.436 | −0.045% (−0.637% to +0.717%) |
| server-access-log | **0.332** | 0.34 | 0.542 | **6.614** | 10.281 | 27.649 | +0.072% (−0.260% to +0.445%) |
| server-position-feed | **0.588** | 0.742 | 0.78 | **9.782** | 16.112 | 34.09 | +0.014% (−0.227% to +0.205%) |

### Host load and application CPU time

During the main comparison, one-minute load reached 12.9 on D, 10.1 on E and 9.0 on F. We kept every measured pair. CPU time summed over the 13 apps changed by −0.128% (−0.192% to −0.045%) against the previous build. Using only D and F gives −0.152% (−0.228% to −0.110%). With the shortcuts switched on and off in one binary, the change was −0.001% (−0.090% to +0.042%).

| Mini | DeltaBlue CPU change | RegExp CPU change | All apps CPU change |
| --- | ---: | ---: | ---: |
| D | −2.722% | +0.724% | −0.218% |
| E | −3.511% | +1.387% | +0.139% |
| F | −3.129% | +0.724% | −0.126% |

An untimed build of the shipped code on F recorded 2,673,377 direct comparisons, 1,934,114 selections and 2,430,875 forwarded appends in DeltaBlue. All three counts fell to zero with the shortcuts disabled. None of the 13 apps took those shortcuts. An earlier trial used one helper for both kinds of two-argument call. This increased the instruction count on every app on D. The shipped code keeps the direct comparison in the call handler and the selector in a separate helper. The table compares each version to the previous release. The earlier trial had 126 app and 36 fixed pairs across the three hosts.

| Workload | CPU with shared helper | CPU with separate checks | Instructions with separate checks |
| --- | ---: | ---: | ---: |
| fixed-deltablue | −1.300% (−2.125% to −0.077%) | −2.841% (−3.897% to −2.341%) | −1.826% |
| fixed-regexp | +1.313% (+0.520% to +1.724%) | +0.724% (+0.060% to +1.580%) | −0.032% |
| search-etl-minisearch | +1.055% (+0.666% to +1.552%) | −0.003% (−0.320% to +0.132%) | −0.098% |
| spatial-delaunay-rbush | +0.303% (−0.028% to +0.814%) | −0.153% (−0.345% to +0.131%) | +0.054% |
| graphql-engine | +0.246% (−0.390% to +0.961%) | −0.397% (−0.573% to −0.273%) | −0.258% |
| prettier-format-js | +0.495% (+0.188% to +0.981%) | +0.043% (−0.122% to +0.174%) | +0.024% |

### RegExp and Splay follow-up

The primary fixed-work run found higher CPU use on RegExp and Splay. Each mini ran 42 additional rounds of both workloads, rotating the previous release, the updated release and the same executable with both shortcuts disabled. The repeat is separate from the table above.

| Workload | Repeat vs previous release | Repeat vs disabled |
| --- | ---: | ---: |
| RegExp | +0.324% (+0.107% to +0.542%) | −0.105% (−0.312% to +0.093%) |
| Splay | +0.396% (+0.053% to +0.727%) | +0.122% (−0.187% to +0.382%) |

During the repeat the one-minute load on F reached 85.5. Excluding F from the repeat gives +0.324% (+0.169% to +0.465%) on RegExp and +0.410% (+0.187% to +0.727%) on Splay against the previous release.

The repeat found smaller increases on both workloads. The comparison with both shortcuts disabled in the same binary is inconclusive. The [regression report](../issues/20261218-recover-regexp-and-splay-cpu-time.md) tracks the remaining cost.

### Verification

All three minis produced byte-identical executables. The JIT runner stayed at 4,559,856 bytes. Output and fuel agreed across measured Ibex configurations. The ARM64 build passed 201 SSA and 257 VM tests. Linux x86-64 passed 880 SSA tests. The interpreter and JIT both passed conformance, real libraries, Test262 core and GC stress checks on E.

Four JavaScript cases exercised method replacement, getters, exceptions, coercion and writes during argument evaluation. Node and Bun agreed on 5,340 lines. The interpreter, previous JIT, updated JIT and disabled build also agreed across 120 comparisons including fuel limits, GC stress and changes to the compilation threshold.

[Raw measurements](results-js-engines-m6-jit.json) under `arm64ArgumentSelectionAndPush` include hashes, samples, CPU time, counters, load, pilot summaries and correctness checks.

## Opening Map iterators and comparing two numbers on macOS ARM64

**December 18, 2026.** [3501ecc2](https://github.com/expo/ibex/commit/3501ecc231838de343e63ccf60f521c2d77e9042) opens a fresh Map key iterator in the same helper that creates it. When the iterator prototype is unchanged, the helper skips the array check and opens the iterator directly. It can read `next` from a cached slot on the current Map iterator prototype after checking that the slot still holds an object. The ordinary iterator remains visible to JavaScript. For two numeric arguments to a saved native `Math.min` or `Math.max`, the dispatcher uses ARM64 `FMIN` or `FMAX` and canonicalizes NaNs. Both changes apply to macOS ARM64 builds with JIT support.

Against [2610d51b](https://github.com/expo/ibex/commit/2610d51bdaad3a17c1871b5aa297f14d300e8fbd), total CPU time across the applications changed by **−0.207% (−0.272% to −0.132%)**. MiniSearch changed by −0.823% (−1.185% to −0.545%). Total CPU time across the eight fixed-work V8 inputs changed by +0.320% (−0.184% to +0.796%). PostCSS and EarleyBoyer used more CPU in the first comparison.

Minis D, E and F built matching executables with Rust 1.99.1 and used identical bytecode. Each ran 64 paired application rounds and eight fixed-work rounds. Each round shuffled workloads. Within each pair of rounds we randomized which release went first for each workload and reversed the order for the next round. Changes are medians of paired percent differences. Totals add times before computing each ratio. Parentheses give 95% bootstrap intervals over pairs with 4,000 resamples. These are exploratory comparisons across many workloads.

Ibex beat Bun 1.4.5 and Node v26.15.1 on **2 of 8 timed V8-v7 tests**. Higher scores win. Each score is the median of nine runs with three engine orders per mini. Each mini separately ran the two Ibex versions twice in opposite orders. Lower CPU time wins on the fixed inputs.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change, 24 pairs | Timed score change, 6 pairs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 8,388 | 95,873 | 86,666 | −0.278% (−0.763% to +0.698%) | +5.702% (−5.991% to +24.983%) |
| DeltaBlue | 12,490 | 134,471 | 203,181 | −0.098% (−0.958% to +0.547%) | +2.473% (+0.108% to +23.459%) |
| Crypto | 39,288 | 153,681 | 98,225 | −0.082% (−1.548% to +0.770%) | +0.655% (−2.332% to +16.374%) |
| RayTrace | 31,746 | 315,087 | 241,384 | +0.251% (−0.174% to +2.178%) | +3.086% (−4.353% to +32.728%) |
| EarleyBoyer | 27,029 | 153,579 | 142,574 | +0.413% (+0.085% to +1.740%) | +0.355% (−0.925% to +8.354%) |
| RegExp | **44,412** | 36,130 | 21,638 | −0.731% (−1.458% to −0.001%) | +8.718% (+0.140% to +24.116%) |
| Splay | 46,923 | 54,474 | 44,054 | −0.392% (−0.968% to +0.335%) | +0.664% (−14.339% to +13.416%) |
| NavierStokes | **117,236** | 59,745 | 85,690 | +0.037% (−1.273% to +2.416%) | +2.223% (−4.566% to +26.457%) |
| Score | 29,462 | 98,957 | 91,338 | — | +1.615% (−1.079% to +18.761%) |

Ibex led on **3 of 13 in-app timings** and **8 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. Whole-process time includes startup. Lower wins. The paired CPU comparison uses separate runs. Treat close outcomes as sensitive to sampling and host load.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change, 192 pairs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 8.5 | 6 | 12.5 | **12.03** | 14.6325 | 39.27 | −0.230% (−0.632% to +0.080%) |
| react-dom-ssr | 16 | 10 | 13 | 20.5865 | 19.8483 | 37.3819 | −0.108% (−0.372% to +0.167%) |
| edge-api-hono | **3** | 4 | 4 | **6.2459** | 11.1011 | 29.6376 | +0.387% (−0.153% to +1.051%) |
| graphql-engine | 20 | 14 | 14 | **24.8212** | 24.9376 | 39.583 | −0.305% (−0.489% to −0.058%) |
| search-etl-minisearch | 18 | 16 | 21 | **20.8054** | 22.0864 | 42.1087 | −0.823% (−1.185% to −0.545%) |
| css-linter-postcss | 14 | 8.5 | 9 | 17.1104 | 15.832 | 32.5274 | +0.979% (+0.652% to +1.560%) |
| prettier-format-js | 54 | 33 | 30 | 61.5413 | 45.5425 | 58.0324 | +0.148% (−0.122% to +0.375%) |
| async-sse-pipeline | 3 | 3 | 4 | **6.4745** | 9.2728 | 27.8252 | −0.402% (−1.000% to +0.358%) |
| protocols-msgpack-xml-csv | 35.5 | 17 | 19 | 40.4343 | 25.9553 | 46.283 | −0.918% (−1.408% to −0.437%) |
| spatial-delaunay-rbush | 15 | 10 | 12 | 17.317 | 16.1618 | 33.4583 | −0.323% (−0.520% to +0.105%) |
| exact3-shop-page | **0.16** | 0.174 | 0.24 | **4.436** | 8.533 | 24.539 | −0.333% (−1.051% to +0.239%) |
| server-access-log | **0.333** | 0.344 | 0.553 | **6.599** | 10.111 | 27.095 | −0.048% (−0.687% to +0.426%) |
| server-position-feed | 0.589 | 0.579 | 0.688 | **9.26** | 13.19 | 30.74 | −0.204% (−0.465% to +0.186%) |

### Host load and repeat measurements

We kept all hosts in the main comparison. The first three numeric columns show peak one-minute load during the paired, three-engine and repeat runs. The last two columns give changes in CPU time summed across the applications.

| Mini | First peak | Three-engine peak | Repeat peak | First CPU change | Repeat CPU change |
| --- | ---: | ---: | ---: | ---: | ---: |
| D | 8.8 | 7.4 | 4.3 | −0.394% | −0.211% |
| E | 173.6 | 47.2 | 353.5 | −0.419% | +0.631% |
| F | 2.2 | 4.0 | 4.0 | −0.160% | −0.207% |

Excluding E gives −0.195% (−0.263% to −0.109%) across all apps in the first comparison. After the three-engine runs, each mini ran 54 more paired rounds of all apps and 18 of RegExp and Splay. The repeat uses the same protocol as the first comparison. Its results are separate.

| Workload | First | Repeat | Repeat without E |
| --- | ---: | ---: | ---: |
| total | −0.207% (−0.272% to −0.132%) | −0.148% (−0.277% to −0.050%) | −0.207% (−0.301% to −0.117%) |
| react-tsx-native | −0.230% (−0.632% to +0.080%) | −0.028% (−0.271% to +0.293%) | −0.165% (−0.335% to +0.160%) |
| react-dom-ssr | −0.108% (−0.372% to +0.167%) | −0.037% (−0.281% to +0.173%) | −0.044% (−0.312% to +0.092%) |
| edge-api-hono | +0.387% (−0.153% to +1.051%) | −0.021% (−0.349% to +0.640%) | +0.096% (−0.212% to +0.665%) |
| graphql-engine | −0.305% (−0.489% to −0.058%) | −0.463% (−0.655% to −0.233%) | −0.546% (−0.711% to −0.317%) |
| search-etl-minisearch | −0.823% (−1.185% to −0.545%) | −0.848% (−1.114% to −0.450%) | −0.873% (−1.110% to −0.475%) |
| css-linter-postcss | +0.979% (+0.652% to +1.560%) | +0.623% (+0.283% to +0.838%) | +0.694% (+0.530% to +0.872%) |
| prettier-format-js | +0.148% (−0.122% to +0.375%) | +0.046% (−0.173% to +0.231%) | +0.078% (−0.110% to +0.230%) |
| async-sse-pipeline | −0.402% (−1.000% to +0.358%) | −0.257% (−0.675% to +0.272%) | −0.120% (−0.520% to +0.302%) |
| protocols-msgpack-xml-csv | −0.918% (−1.408% to −0.437%) | −0.943% (−1.172% to −0.687%) | −0.898% (−1.083% to −0.707%) |
| spatial-delaunay-rbush | −0.323% (−0.520% to +0.105%) | −0.327% (−0.548% to −0.101%) | −0.405% (−0.572% to −0.168%) |
| exact3-shop-page | −0.333% (−1.051% to +0.239%) | +0.376% (−0.505% to +0.907%) | +0.238% (−0.415% to +0.650%) |
| server-access-log | −0.048% (−0.687% to +0.426%) | +0.057% (−0.384% to +0.740%) | −0.077% (−0.521% to +0.376%) |
| server-position-feed | −0.204% (−0.465% to +0.186%) | −0.283% (−0.661% to +0.043%) | −0.357% (−0.648% to −0.014%) |
| fixed-regexp | −0.731% (−1.458% to −0.001%) | −0.184% (−0.581% to +0.571%) | −0.184% (−0.503% to +0.280%) |
| fixed-splay | −0.392% (−0.968% to +0.335%) | −0.136% (−0.651% to +0.367%) | −0.220% (−0.717% to +0.249%) |

Excluding E left the same winners for the timed V8-v7 tests and both application measures. On D and F the repeat change was −0.207% (−0.301% to −0.117%) across the 13 applications. The timed V8-v7 score change across all three hosts was +1.615% (−1.079% to +18.761%) in six pairs. That interval includes zero.

PostCSS used more CPU in both batches. Neither PostCSS nor EarleyBoyer took the new shortcuts in the diagnostic build. In 78 additional pairs from the trials below, fixed-work EarleyBoyer changed by +0.756% (+0.235% to +2.920%) against the previous commit. [The regression report](../issues/20261218-postcss-cpu-rises-with-arm64-iterator.md) tracks both workloads.

### Iterator setup and numeric calls

An untimed instrumented build ran all 21 inputs on F. The table shows every workload where at least one shortcut succeeded. A separate six-round comparison per host with `/usr/bin/time -lp` used the ordinary binaries.

| Workload | Cached allocations | Opens | Inline reads | Min | Max |
| --- | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 0 | 0 | 0 | 1,706 | 16,401 |
| react-dom-ssr | 0 | 0 | 0 | 1,466 | 7,080 |
| search-etl-minisearch | 50,896 | 50,759 | 50,759 | 48,895 | 596 |
| protocols-msgpack-xml-csv | 0 | 0 | 0 | 358 | 0 |
| spatial-delaunay-rbush | 0 | 0 | 0 | 8,530 | 7,924 |
| fixed-crypto | 0 | 0 | 0 | 1,791 | 31 |
| fixed-ray | 0 | 0 | 0 | 0 | 694,000 |

MiniSearch retired 0.835% fewer instructions. The early trials below each used one host. The unsigned comparison handled nonnegative values through positive infinity. The selected implementation handles every number. The same-host trials and other variants are in the raw data.

| Trial | Mini | App rounds | MiniSearch CPU | Total app CPU |
| --- | ---: | ---: | ---: | ---: |
| Fuse through iterator open. | D | 30 | −2.153% | −0.973% |
| Combine LoadFalse and forward jump after a successful iterator step. | F | 30 | −0.296% | −0.011% |
| Compare nonnegative numbers through infinity by bits. | E | 30 | +0.052% | −0.485% |
| Consume the adjacent inline property and use unsigned min/max. | F | 52 | −0.831% | −0.138% |
| Inline open and property read alone. | F | 42 | −0.448% | −0.054% |
| Put the iterator opener in a separate helper. | E | 34 | −0.131% | −0.125% |
| Inline open and property read with ARM FMIN/FMAX. | D | 36 | −1.193% | −0.140% |
| Combined helper and FMIN/FMAX before final slot bound and arity checks. | F | 36 | −0.617% | −0.253% |

### Follow-up on PostCSS and EarleyBoyer

On F the PostCSS tokenizer accounted for 2,048,512 of 5,941,180 profiled interpreter dispatches. Each separate experiment below rotated the two measured builds and a third binary. The changes compare the third binary with the selected build. These single-host trials are exploratory. Combining string loads with a short branch improved PostCSS on F, but raised CPU time on React DOM, GraphQL and the protocol workload. None of these additional changes shipped.

| Trial | Mini | Apps CPU | PostCSS CPU | EarleyBoyer CPU |
| --- | ---: | ---: | ---: | ---: |
| Group undefined capture cells | D | −0.113% (−0.248% to +0.034%) | −0.545% (−0.811% to −0.190%) | +0.010% (−2.189% to +8.266%) |
| Skip repeated false checks | F | +0.338% (+0.021% to +0.510%) | +0.221% (−0.512% to +0.865%) | −0.154% (−1.853% to +0.777%) |
| Reuse a value after storing to a cell | E | +0.337% (−0.826% to +2.302%) | +2.946% (−2.443% to +11.037%) | +0.470% (−1.628% to +6.288%) |
| Combine numeric range checks | D | +0.252% (+0.178% to +0.362%) | +1.450% (+1.006% to +1.668%) | −4.978% (−8.560% to −0.350%) |
| Compare a loaded string before a short branch | F | −0.049% (−0.095% to +0.100%) | −1.316% (−1.736% to −0.942%) | −1.618% (−3.353% to −0.134%) |
| Group cells and compare strings | D | −0.086% (−0.216% to +0.071%) | −1.074% (−1.721% to −0.588%) | −0.010% (−13.587% to +11.638%) |
| Continue directly to another string literal | F | +0.123% (+0.015% to +0.277%) | −0.846% (−1.137% to −0.563%) | −0.102% (−0.694% to +0.027%) |

### Verification

The runner occupied 4,559,872 bytes compared with 4,559,856 before. All measured Ibex configurations agreed on output and fuel. D passed 201 ARM64 SSA tests. D and F each passed 259 VM tests. Linux x86-64 passed 880 SSA tests with JIT support and 256 VM tests. Both interpreter and JIT runs passed conformance, real libraries, Test262 core and GC stress checks on E.

Five JavaScript cases exercised iterator replacement, getters, exceptions, mutation during iteration, numeric coercion and writes during argument evaluation. Node and Bun agreed on 3,056 lines. The interpreter, previous JIT, updated JIT and updated JIT with the compiled key filter disabled also agreed across 150 comparisons including fuel limits, GC stress and changes to the compilation threshold.

[Raw measurements](results-js-engines-m6-jit.json) under `arm64MapOpeningAndMath` include hashes, samples, CPU time, counters, load, pilot summaries and correctness checks.

## Native character reads and Number predicates on macOS ARM64

**December 18, 2026.** [0ff9eff0](https://github.com/expo/ibex/commit/0ff9eff06832c6d5a4439f6ef4a4517ba13e1f18) shares a UTF-16 read between `charAt` and `charCodeAt` and a numeric type check between four `Number` predicates. These operations can now finish in the first C switch for native calls. The change applies to the shared runtime. We measured the JIT build on macOS ARM64.

Against [4c74b509](https://github.com/expo/ibex/commit/4c74b50965504234a3c7d4f255d068047ea6eeb5), total CPU time across 13 applications changed by **−0.158% (−0.260% to −0.070%)** on the first run and −0.090% (−0.155% to −0.028%) on a repeat. The corresponding changes for PostCSS were −1.192% (−1.436% to −0.903%) and −0.654% (−0.787% to −0.452%). The eight fixed-work V8 inputs together changed by +0.591% (−0.618% to +3.077%). The timed V8-v7 score changed by −5.926% (−15.891% to +12.927%) in six pairs.

Minis D, E and F built matching executables with Rust 1.99.1 and used identical bytecode. Each ran 72 paired application rounds and eight fixed-work rounds. Each round shuffled workloads. Within each pair of rounds we randomized which release went first for each workload and reversed the order for the next round. Changes are medians of paired percent differences. Totals add times before computing each ratio. Parentheses give 95% bootstrap intervals over pairs with 4,000 resamples. These are exploratory comparisons across many workloads.

Ibex beat Bun 1.4.5 and Node v26.15.1 on **1 of 8 timed V8-v7 tests**. Higher scores win. Each score is the median of nine runs with three engine orders per mini. Each mini separately ran the two Ibex versions twice in opposite orders. Lower CPU time wins on the fixed inputs.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change, 24 pairs | Timed score change, 6 pairs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 8,850 | 92,527 | 87,277 | +0.333% (−0.588% to +1.924%) | −10.374% (−22.773% to +2.087%) |
| DeltaBlue | 11,392 | 131,343 | 221,165 | +0.322% (−1.407% to +8.053%) | −5.522% (−19.325% to +16.428%) |
| Crypto | 33,651 | 133,854 | 91,443 | −0.468% (−3.511% to +0.325%) | −7.552% (−26.713% to +11.954%) |
| RayTrace | 31,566 | 292,962 | 242,198 | +0.310% (−0.945% to +4.910%) | −11.497% (−23.482% to +46.972%) |
| EarleyBoyer | 25,784 | 140,043 | 168,873 | +0.626% (−0.368% to +2.682%) | −5.159% (−18.562% to +7.300%) |
| RegExp | 38,860 | 41,458 | 23,025 | +0.327% (−1.304% to +1.453%) | −3.148% (−20.827% to +12.684%) |
| Splay | 44,649 | 64,606 | 30,653 | −1.112% (−1.460% to +0.238%) | +3.350% (−8.894% to +16.014%) |
| NavierStokes | **113,229** | 71,457 | 67,967 | +0.320% (−0.499% to +5.356%) | +4.400% (−11.663% to +24.090%) |
| Score | 28,683 | 97,474 | 92,054 | — | −5.926% (−15.891% to +12.927%) |

Ibex led on **4 of 13 in-app timings** and **8 of 13 whole-process timings**. Times are medians of host medians in milliseconds. Each host took 48 samples per standalone application and 36 per additional application. Whole-process time includes startup. Lower wins. The paired CPU comparison uses separate runs. Treat close outcomes as sensitive to sampling and host load.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change, 216 pairs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 10 | 10 | 17 | **14.2067** | 19.188 | 48.8213 | +0.129% (−0.198% to +0.492%) |
| react-dom-ssr | 21 | 14 | 18.5 | 27.8914 | 26.9087 | 52.0925 | +0.179% (−0.005% to +0.501%) |
| edge-api-hono | **3** | 4 | 3.5 | **5.2022** | 9.3384 | 24.6053 | −0.758% (−1.232% to −0.255%) |
| graphql-engine | 28 | 22 | 22 | **34.1998** | 39.0963 | 55.2257 | −0.055% (−0.219% to +0.190%) |
| search-etl-minisearch | 25 | 22 | 28 | **29.0708** | 30.401 | 55.0851 | −0.283% (−0.557% to +0.066%) |
| css-linter-postcss | 17.5 | 10 | 10 | 20.9973 | 18.1393 | 36.8758 | −1.192% (−1.436% to −0.903%) |
| prettier-format-js | 70 | 42 | 39 | 78.3451 | 58.5286 | 74.2931 | −0.051% (−0.267% to +0.095%) |
| async-sse-pipeline | 4 | 3 | 4 | **7.1473** | 10.1424 | 29.8106 | −0.637% (−1.162% to −0.067%) |
| protocols-msgpack-xml-csv | 39 | 17.5 | 20.5 | 43.7259 | 27.0123 | 47.3067 | −0.178% (−0.567% to +0.092%) |
| spatial-delaunay-rbush | 20 | 13 | 15 | 23.1555 | 21.2963 | 41.9025 | +0.129% (−0.533% to +0.423%) |
| exact3-shop-page | **0.166** | 0.206 | 0.316 | **5.475** | 10.931 | 29.172 | −0.166% (−0.730% to +0.922%) |
| server-access-log | **0.365** | 0.459 | 0.743 | **8.486** | 14.554 | 35.984 | +0.595% (+0.078% to +0.980%) |
| server-position-feed | **0.641** | 0.733 | 0.763 | **10.747** | 15.968 | 34.067 | +0.166% (−0.188% to +0.357%) |

### Host load and repeat measurements

We kept all hosts in the main comparison. The first three numeric columns show peak one-minute load during the paired, three-engine and repeat runs. The last two columns give changes in CPU time summed across the applications.

| Mini | First peak | Three-engine peak | Repeat peak | First CPU change | Repeat CPU change |
| --- | ---: | ---: | ---: | ---: | ---: |
| D | 17.4 | 14.4 | 6.0 | −0.238% | −0.194% |
| E | 9.3 | 12.6 | 7.5 | −0.120% | −0.033% |
| F | 5.2 | 5.0 | 5.4 | −0.128% | −0.011% |

For comparison with the previous report we also calculated results without E. Excluding E gives −0.192% (−0.271% to −0.071%) across all apps in the first comparison. After the three-engine runs, each mini ran 60 more paired rounds of all apps and 14 of Crypto, EarleyBoyer and Splay. The repeat uses the same protocol as the first comparison. We report it separately.

| Workload | First | Repeat | Repeat without E |
| --- | ---: | ---: | ---: |
| total | −0.158% (−0.260% to −0.070%) | −0.090% (−0.155% to −0.028%) | −0.106% (−0.159% to −0.037%) |
| react-tsx-native | +0.129% (−0.198% to +0.492%) | +0.097% (−0.111% to +0.293%) | +0.067% (−0.134% to +0.306%) |
| react-dom-ssr | +0.179% (−0.005% to +0.501%) | +0.134% (−0.074% to +0.293%) | +0.078% (−0.152% to +0.220%) |
| edge-api-hono | −0.758% (−1.232% to −0.255%) | −0.193% (−0.615% to +0.095%) | −0.000% (−0.508% to +0.287%) |
| graphql-engine | −0.055% (−0.219% to +0.190%) | −0.182% (−0.315% to +0.031%) | −0.191% (−0.327% to +0.025%) |
| search-etl-minisearch | −0.283% (−0.557% to +0.066%) | −0.040% (−0.268% to +0.092%) | −0.087% (−0.459% to +0.060%) |
| css-linter-postcss | −1.192% (−1.436% to −0.903%) | −0.654% (−0.787% to −0.452%) | −0.598% (−0.756% to −0.431%) |
| prettier-format-js | −0.051% (−0.267% to +0.095%) | +0.057% (−0.077% to +0.187%) | +0.077% (−0.062% to +0.184%) |
| async-sse-pipeline | −0.637% (−1.162% to −0.067%) | −0.368% (−0.705% to −0.088%) | −0.415% (−0.694% to −0.200%) |
| protocols-msgpack-xml-csv | −0.178% (−0.567% to +0.092%) | −0.087% (−0.299% to +0.148%) | −0.087% (−0.299% to +0.162%) |
| spatial-delaunay-rbush | +0.129% (−0.533% to +0.423%) | −0.070% (−0.340% to +0.223%) | −0.074% (−0.435% to +0.222%) |
| exact3-shop-page | −0.166% (−0.730% to +0.922%) | −0.184% (−0.753% to +0.272%) | −0.253% (−0.814% to +0.477%) |
| server-access-log | +0.595% (+0.078% to +0.980%) | +0.583% (+0.234% to +0.769%) | +0.601% (+0.270% to +0.782%) |
| server-position-feed | +0.166% (−0.188% to +0.357%) | +0.086% (−0.191% to +0.277%) | +0.157% (−0.241% to +0.386%) |
| fixed-crypto | −0.468% (−3.511% to +0.325%) | +0.456% (−0.217% to +2.193%) | −0.035% (−0.580% to +1.989%) |
| fixed-eb | +0.626% (−0.368% to +2.682%) | +0.001% (−0.610% to +0.936%) | −0.077% (−0.610% to +0.395%) |
| fixed-splay | −1.112% (−1.460% to +0.238%) | −0.279% (−0.953% to +0.153%) | −0.503% (−1.212% to −0.181%) |

React TSX native tied Bun at 10 ms in the application. Excluding E changed only the RegExp winner, moving the lead from Bun to Ibex. The intervals for the overall fixed-work CPU and timed V8-v7 score changes both include zero.

### Reversing the engine order

Because RegExp changed winners when excluding E, each mini ran the entire V8-v7 suite again in reverse engine order within each round. Ibex led on 2 of eight tests on the repeat and 2 of eight after pooling all 18 runs per engine. Higher scores win.

| V8-v7 | Ibex repeat | Bun repeat | Node repeat | Ibex pooled | Bun pooled | Node pooled |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Richards | 10,908 | 102,386 | 89,653 | 9,867.0 | 98,614.0 | 87,609.0 |
| DeltaBlue | 15,042 | 153,962 | 226,487 | 13,127.5 | 148,478.0 | 225,138.0 |
| Crypto | 42,707 | 166,375 | 111,892 | 38,487.5 | 143,805.0 | 101,550.0 |
| RayTrace | 37,073 | 343,577 | 242,346 | 34,614.5 | 338,064.0 | 242,272.0 |
| EarleyBoyer | 31,559 | 173,940 | 205,157 | 30,482.5 | 172,793.0 | 196,599.5 |
| RegExp | **49,690** | 43,909 | 28,576 | **48,486.0** | 43,614.5 | 27,074.5 |
| Splay | 46,800 | 70,398 | 48,512 | 46,238.0 | 69,082.0 | 47,028.5 |
| NavierStokes | **120,973** | 74,942 | 84,588 | **113,229.0** | 73,235.5 | 82,354.0 |
| Score | 34,544 | 117,542 | 103,694 | 32,127.0 | 113,716.5 | 96,151.5 |

In the pooled results, we also checked how much the outcomes depend on a single host. Each row leaves one mini out and reports the median of 12 runs per engine.

| Mini omitted | Ibex wins out of 8 | Ibex RegExp | Bun RegExp | Node RegExp |
| --- | ---: | ---: | ---: | ---: |
| D | 2 | **46,550.5** | 43,660.0 | 27,288.5 |
| E | 2 | **49,715.0** | 43,820.5 | 27,802.5 |
| F | 2 | **41,135.5** | 40,497.5 | 25,776.0 |

### Rechecking the previous regressions

An additional comparison used the executable from before the Map change, [2610d51b](https://github.com/expo/ibex/commit/2610d51bdaad3a17c1871b5aa297f14d300e8fbd). Rebuilding it reproduced the original binary hash. Each mini rotated all three executables for 42 application rounds and 12 EarleyBoyer rounds, with the same bytecode. The last column compares the two most recent builds directly within this set of runs.

| Workload | 4c74b509 vs 2610d51b | 0ff9eff0 vs 2610d51b | 0ff9eff0 vs 4c74b509 |
| --- | ---: | ---: | ---: |
| total | −0.405% (−1.144% to +0.032%) | −0.389% (−1.149% to −0.078%) | −0.117% (−0.440% to +0.178%) |
| css-linter-postcss | +0.737% (−0.397% to +1.703%) | +0.046% (−0.471% to +1.207%) | −0.670% (−1.680% to −0.206%) |
| fixed-eb | +0.472% (−1.778% to +3.276%) | +0.464% (−1.574% to +3.560%) | −0.711% (−3.057% to +1.154%) |
| search-etl-minisearch | −0.827% (−2.068% to −0.074%) | −1.102% (−1.768% to −0.443%) | +0.436% (−0.179% to +1.486%) |
| protocols-msgpack-xml-csv | −0.555% (−1.953% to +0.292%) | −1.291% (−2.121% to −0.558%) | −0.369% (−1.165% to +0.324%) |
| server-access-log | +0.348% (−0.872% to +1.996%) | +1.032% (−0.065% to +1.901%) | +0.430% (−0.727% to +2.230%) |

PostCSS improved relative to 4c74b509. Compared with 2610d51b its median CPU time was nearly unchanged. The intervals still allow a slowdown for both PostCSS and EarleyBoyer, so [the earlier issue](../issues/20261218-postcss-cpu-rises-with-arm64-iterator.md) remains open.

### Server access log

[Server access log CPU](../issues/20261218-server-access-log-cpu-rises-after.md) increased in both paired comparisons. We tried sending JSON parsing and serialization directly to Rust after the first native dispatch switch, reserving array capacity before splitting long Latin-1 strings, and combining both changes. Each trial compared one alternative with [0ff9eff0](https://github.com/expo/ibex/commit/0ff9eff06832c6d5a4439f6ef4a4517ba13e1f18) on the same host. The JSON change gave inconclusive results on both architectures. Reserving space slowed down the server log on both. We left these changes out.

| Host and trial | Pairs | Server log CPU | All 13 apps CPU |
| --- | ---: | ---: | ---: |
| F, JSON | 64 | −0.880% (−2.563% to +0.099%) | +0.218% (−0.246% to +0.395%) |
| D, split | 64 | +1.251% (+0.122% to +2.477%) | −0.031% (−0.303% to +0.080%) |
| E, both | 64 | +0.986% (+0.454% to +1.536%) | +0.041% (−0.010% to +0.118%) |
| 450b, JSON | 96 | −0.481% (−2.036% to +0.938%) | −0.125% (−0.293% to +0.159%) |
| 450b, split | 76 | +2.646% (+1.952% to +3.896%) | −0.079% (−0.282% to +0.222%) |

### Choosing the implementation

An instrumented run counted 95,353 one-argument `charCodeAt` calls through saved native functions, including 50,625 external string reads in PostCSS and 8,640 inline reads on the Exact shop page. Adding a dedicated check in the general method handler reduced work on those two inputs but raised instruction counts on most other applications. A separate profile on D showed 16,204 calls to `Number.isSafeInteger` reaching the second native switch in the protocol workload.

After 23 exploratory trials, each mini ran 44 rounds of the previous release and three alternatives, rotating execution order. These comparisons use the same paired CPU measure. The middle row had the largest median reduction across the application set. Each mini then rebuilt that version for the measurements above and verified the binary hash.

| Variant | Total | PostCSS | Exact shop | MiniSearch |
| --- | ---: | ---: | ---: | ---: |
| Character reads | −0.081% (−0.163% to −0.029%) | −0.324% (−0.561% to −0.132%) | −0.704% (−1.262% to −0.034%) | +0.236% (+0.152% to +0.462%) |
| Character reads and Number predicates | −0.178% (−0.225% to −0.094%) | −0.789% (−0.988% to −0.652%) | −0.684% (−1.167% to +0.101%) | −0.213% (−0.422% to +0.047%) |
| Also move String conversion | −0.131% (−0.236% to −0.040%) | −0.586% (−0.785% to −0.385%) | −0.547% (−1.093% to −0.033%) | +0.279% (+0.138% to +0.403%) |

Six further rounds per host with `/usr/bin/time -lp` gave changes in median retired instructions of −1.455% in PostCSS, −0.886% on the shop page, −0.318% in the protocol workload and +0.053% in the server log workload.

### Verification

The runner occupied 4,559,872 bytes compared with 4,559,872 before. The measured Ibex configurations agreed on results and fuel. D passed 201 ARM64 SSA and 261 VM tests. Linux x86-64 passed 880 SSA tests with JIT support, 54 with default features and 258 VM tests. Both interpreter and JIT runs passed conformance, real libraries, Test262 core and GC stress checks on E.

Four JavaScript programs exercised index conversion, UTF-16, saved methods, coercion side effects, repeated scans, sliced strings and Number tests. Node and Bun agreed on 507 lines. Both Ibex builds matched those outputs. The two builds in interpreter and JIT modes also agreed across 120 comparisons with fuel limits, GC stress, a deadline or different compilation thresholds.

[Raw measurements](results-js-engines-m6-jit.json) under `arm64NativeCharacterAndNumberCalls` include hashes, samples, CPU time, counters, load, pilot summaries and correctness checks.

## Array push and pop through fields on macOS ARM64

**December 18, 2026.** [e74de67b](https://github.com/expo/ibex/commit/e74de67b47aa47646b5b5fb2a9247214dd84216f) checks the method on a plain array reached through an object field. On a hit, a push of one object can use the same code as the x86-64 wrapper. It handles the first object in an empty four-slot double array and later appends with capacity left. The runtime still checks the current method, prototype and writability and applies the usual write barriers. A miss can resume the original call. These shortcuts require the macOS ARM64 JIT build.

Against [da01883a](https://github.com/expo/ibex/commit/da01883a23a9633f36b329b66116a6ea1f5006a9), DeltaBlue CPU time changed by **−2.257% (−2.860% to −1.781%)** over 24 fixed-work pairs and **−1.987% (−2.249% to −1.665%)** over 60 more. CPU for all eight fixed inputs together changed by −0.660% (−1.021% to −0.560%). In six pairs of timed V8-v7 runs, the DeltaBlue score changed by +2.372% (+1.450% to +2.616%) and the overall score by −0.113% (−7.419% to +0.316%). Total CPU across 13 applications changed by +0.046% (−0.059% to +0.148%) in the first 108 pairs and +0.008% (−0.081% to +0.089%) in another 108.

Each mini built the same releases with Rust 1.99.1. All three produced matching executables for each version and identical bytecode. The fresh control and compiler hashes differed from the previous report. We used the fresh pair throughout. The JavaScript bundles, output checks and fuel totals matched the previous study. We verified each run and randomized workload order. Within each pair of rounds we randomized which build ran first per workload and reversed that order on the next round.

Changes are median paired percentage differences. For totals, sum times before computing each ratio. Parentheses give 95% bootstrap intervals over pairs using 4,000 resamples. These are exploratory measurements across many workloads.

### Comparison with Bun 1.4.5 and Node v26.15.1

Ibex led both peers on **2 of eight timed V8-v7 tests**. Each score is the median of nine runs with three engine orders per mini. Higher scores win. Each mini separately ran the two Ibex versions twice in opposite orders. Lower CPU time wins on the fixed workloads.

| V8-v7 | Ibex JIT | Bun | Node | Fixed CPU change | Timed score change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | 11,576 | 102,672 | 88,495 | −0.115% (−0.788% to +0.284%) | +0.122% (−0.996% to +0.886%) |
| DeltaBlue | 15,657 | 152,746 | 224,378 | −2.257% (−2.860% to −1.781%) | +2.372% (+1.450% to +2.616%) |
| Crypto | 44,061 | 167,445 | 119,340 | +0.010% (−0.108% to +0.171%) | +0.163% (−13.364% to +0.419%) |
| RayTrace | 37,776 | 344,909 | 241,532 | −0.679% (−1.329% to −0.296%) | −0.538% (−9.856% to +0.736%) |
| EarleyBoyer | 31,649 | 173,654 | 203,254 | −0.017% (−0.246% to +0.312%) | +0.008% (−14.780% to +0.730%) |
| RegExp | **50,327** | 45,094 | 28,548 | −0.048% (−0.499% to +0.364%) | −1.353% (−13.072% to +0.503%) |
| Splay | 49,921 | 70,348 | 48,805 | +0.777% (+0.017% to +1.296%) | +0.148% (−9.211% to +1.477%) |
| NavierStokes | **120,825** | 75,239 | 85,627 | +0.876% (+0.235% to +1.360%) | −0.769% (−2.495% to +0.001%) |
| Score | 36,093 | 117,798 | 106,251 | — | −0.113% (−7.419% to +0.316%) |

Ibex led on **2 of 13 in-app timings** and **8 of 13 whole-process timings**. Each time is the median of host medians in milliseconds. Each mini used 48 samples per standalone workload and 36 per additional app. Wall time includes startup. Lower times win. Closely spaced results can change with host load and timer resolution.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 7 | 5 | 11 | **9.8116** | 12.2463 | 34.2147 |
| react-dom-ssr | 16 | 9 | 13 | 19.9138 | 18.1517 | 36.0716 |
| edge-api-hono | 3 | 3 | 3 | **5.0498** | 8.7479 | 23.5296 |
| graphql-engine | 21 | 15 | 15 | **25.9139** | 26.7269 | 40.6692 |
| search-etl-minisearch | 23.5 | 22 | 28 | **27.2501** | 30.1719 | 56.4141 |
| css-linter-postcss | 18 | 11 | 11 | 22.886 | 20.0984 | 40.059 |
| prettier-format-js | 52 | 30 | 28 | 58.7049 | 42.1298 | 55.6642 |
| async-sse-pipeline | 3 | 2 | 3 | **4.7439** | 7.1932 | 22.6199 |
| protocols-msgpack-xml-csv | 28 | 13 | 15 | 31.7115 | 20.6941 | 36.993 |
| spatial-delaunay-rbush | 17 | 11 | 13 | 19.9047 | 17.7494 | 36.2094 |
| exact3-shop-page | **0.174** | 0.185 | 0.281 | **5.102** | 9.452 | 27.11 |
| server-access-log | **0.345** | 0.417 | 0.671 | **7.831** | 12.425 | 32.581 |
| server-position-feed | 0.585 | 0.572 | 0.683 | **8.96** | 12.546 | 29.727 |

To check sensitivity to host load, we omitted one mini at a time and recomputed all medians. These counts exclude ties. All three hosts remain in the main results.

| Mini omitted | V8-v7 wins | In-app wins | Whole-process wins | Ibex RegExp | Bun RegExp | Node RegExp |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| D | 2 | 3 | 9 | **49,988.0** | 44,935.0 | 28,579.0 |
| E | 2 | 4 | 9 | **50,372.5** | 45,094.5 | 28,593.5 |
| F | 2 | 3 | 8 | **50,372.5** | 45,299.0 | 23,776.5 |

Hono tied at 3 ms in the first comparison. For the position feed, Ibex was faster than Bun on D and F but slower on E. Taking each engine’s median separately gave Bun the lower time. A second full comparison on all three minis with the same sample counts gave Ibex **1 in-app wins and 8 whole-process wins**. The Exact shop page changed from an 11 µs lead to a 6 µs deficit against Bun. Hono and the SSE pipeline tied Bun on the repeat. Mini D’s peak one-minute load reached 11.38 during that comparison.

| Repeat | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 7 | 5 | 9 | **8.7451** | 10.6163 | 29.9568 |
| react-dom-ssr | 18 | 12 | 14 | 23.3355 | 21.7322 | 40.6751 |
| edge-api-hono | 4 | 4 | 4.5 | **7.1556** | 11.6259 | 29.9096 |
| graphql-engine | 27.5 | 23 | 21 | **34.3188** | 37.3554 | 54.4644 |
| search-etl-minisearch | 23 | 21 | 26 | **27.2608** | 28.5716 | 54.5438 |
| css-linter-postcss | 19 | 11 | 11 | 23.2354 | 20.9732 | 40.7058 |
| prettier-format-js | 55.5 | 36 | 32 | 62.4786 | 49.1121 | 62.1259 |
| async-sse-pipeline | 3 | 3 | 4 | **6.6116** | 9.5018 | 28.7295 |
| protocols-msgpack-xml-csv | 38 | 17.5 | 20 | 42.2918 | 27.556 | 47.0683 |
| spatial-delaunay-rbush | 15.5 | 10 | 12 | 17.7921 | 16.1395 | 34.5126 |
| exact3-shop-page | 0.212 | 0.206 | 0.309 | **5.586** | 11.174 | 29.026 |
| server-access-log | **0.384** | 0.457 | 0.75 | **8.685** | 14.374 | 35.935 |
| server-position-feed | 0.641 | 0.619 | 0.746 | **10.388** | 14.948 | 34.308 |

### Repeats and host load

Each mini ran 36 application and eight fixed rounds, then 36 more application rounds and 20 more DeltaBlue rounds. D and F ran another 48 application and 16 fixed rounds each on the listed inputs. The last column compares the two implementations inside one diagnostic binary on E, with its counters disabled. That comparison used 24 application rounds and 12 fixed rounds. The totals cover all 13 applications.

| Workload | First CPU | Repeat CPU | Further CPU on D and F | Same binary on E |
| --- | ---: | ---: | ---: | ---: |
| total | +0.046% (−0.059% to +0.148%) | +0.008% (−0.081% to +0.089%) | +0.039% (−0.019% to +0.091%) | −0.444% (−1.625% to +0.752%) |
| react-tsx-native | +0.258% (−0.086% to +0.550%) | +0.358% (−0.262% to +0.720%) | −0.018% (−0.232% to +0.284%) | −0.403% (−2.802% to +0.610%) |
| react-dom-ssr | −0.034% (−0.328% to +0.184%) | +0.150% (−0.053% to +0.415%) | +0.152% (+0.073% to +0.349%) | −1.300% (−7.039% to +3.066%) |
| edge-api-hono | −0.011% (−0.464% to +0.449%) | −0.011% (−0.452% to +0.879%) | +0.206% (−0.477% to +0.819%) | −0.523% (−3.963% to +4.371%) |
| graphql-engine | +0.135% (+0.016% to +0.292%) | +0.149% (−0.094% to +0.302%) | +0.078% (−0.124% to +0.226%) | −0.300% (−1.982% to +1.714%) |
| search-etl-minisearch | +0.289% (+0.052% to +0.504%) | +0.388% (+0.162% to +0.622%) | +0.447% (+0.237% to +0.617%) | −0.948% (−3.253% to +2.458%) |
| css-linter-postcss | −0.319% (−0.582% to −0.118%) | −0.233% (−0.477% to +0.057%) | −0.471% (−0.669% to −0.037%) | −0.641% (−6.644% to +1.353%) |
| prettier-format-js | +0.080% (−0.152% to +0.256%) | −0.108% (−0.327% to +0.132%) | −0.147% (−0.320% to −0.016%) | −1.433% (−6.653% to +0.471%) |
| async-sse-pipeline | −0.236% (−0.586% to +0.238%) | +0.121% (−0.377% to +0.592%) | −0.537% (−1.035% to −0.196%) | −4.128% (−8.176% to +4.664%) |
| protocols-msgpack-xml-csv | +0.139% (−0.071% to +0.611%) | +0.253% (−0.007% to +0.453%) | +0.567% (+0.248% to +0.864%) | +2.279% (−0.918% to +10.827%) |
| spatial-delaunay-rbush | +0.172% (+0.026% to +0.455%) | −0.009% (−0.168% to +0.333%) | +0.145% (−0.125% to +0.282%) | −0.459% (−5.450% to +4.868%) |
| exact3-shop-page | +0.354% (−0.220% to +1.174%) | −0.105% (−0.912% to +0.547%) | +0.189% (−0.526% to +0.901%) | −2.563% (−6.135% to +4.548%) |
| server-access-log | −0.264% (−0.489% to +0.112%) | −0.341% (−0.788% to +0.153%) | −0.211% (−0.675% to +0.164%) | −2.982% (−8.104% to +3.273%) |
| server-position-feed | +0.022% (−0.277% to +0.285%) | −0.057% (−0.514% to +0.332%) | +0.286% (−0.230% to +0.482%) | −0.507% (−2.520% to +4.075%) |
| fixed-deltablue | −2.257% (−2.860% to −1.781%) | −1.987% (−2.249% to −1.665%) | −2.239% (−2.585% to −1.616%) | −6.043% (−10.395% to −1.747%) |
| fixed-ray | −0.679% (−1.329% to −0.296%) | — | −0.850% (−1.513% to −0.348%) | +0.487% (−0.714% to +3.390%) |
| fixed-navier-stokes | +0.876% (+0.235% to +1.360%) | — | +1.153% (+0.651% to +1.385%) | −1.128% (−6.285% to +4.227%) |
| fixed-splay | +0.777% (+0.017% to +1.296%) | — | +0.177% (−0.458% to +1.270%) | −5.424% (−13.249% to +2.851%) |

[CPU increases for MiniSearch and NavierStokes](../issues/20261218-minisearch-cpu-rises-after-arm64-stack.md) are tracked separately. Peak one-minute loads are shown below. The last two columns give median changes in DeltaBlue CPU time.

| Mini | First peak | Repeat peak | Three-engine peak | Repeated app peak | DeltaBlue first | DeltaBlue repeat |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| D | 1.98 | 1.65 | 5.22 | 11.38 | −2.472% | −2.054% |
| E | 5.8 | 9.52 | 5.52 | 6.53 | −1.619% | −1.374% |
| F | 2.5 | 3.08 | 9.42 | 6.03 | −2.474% | −2.146% |

### Which paths did the work

Initial trials looked at predicting storage for a new array from an earlier push. On ARM64 the x86-64 append record was unused. Recording a new hint from a successful push saved fewer instructions than changing the wrapper. The following single-host trials separate the lookup from the append. The chosen version checks all four entries and supports overflow slots.

| Trial | Mini | Pairs | DeltaBlue CPU | DeltaBlue instructions |
| --- | ---: | ---: | ---: | ---: |
| Predict storage | D | 6 | −0.257% (−0.649% to +0.627%) | −0.357% |
| Share the append helper | D | 6 | −1.521% (−2.158% to −0.956%) | −1.386% |
| Probe the array method | F | 10 | −0.902% (−1.146% to −0.647%) | −0.930% |
| Probe first inline entry and share append | E | 10 | −2.252% (−2.608% to −1.158%) | −2.319% |
| Full probe and shared append | D | 10 | −2.143% (−2.401% to −1.760%) | −2.347% |

The full probe with the shared append saved the most instructions. All three minis reproduced that binary byte for byte.

Using the release binaries on three minis, the median number of retired instructions changed by −2.357% for DeltaBlue. We ran four pairs per mini with alternating order under macOS time. In a separate diagnostic run on E, only DeltaBlue reached the changed wrapper. The other 20 workloads never entered it. Comparing the implementations within the diagnostic executable also showed a reduction for DeltaBlue, with a much wider interval. Use the paired release builds to estimate the size of the improvement.

| Workload | Entries | Pops | Pushes |
| --- | ---: | ---: | ---: |
| fixed-deltablue | 8,567,407 | 2,939,771 | 5,627,604 |

### Verification

The M6 release runner occupied 4,559,872 bytes compared with 4,559,872 before. Mini D passed 261 VM and 201 SSA tests. On Linux x86-64, 450b passed 258 VM tests, 880 SSA tests with JIT support and 54 with default features. Both interpreter and JIT runs on E passed conformance, real library, Test262 core and GC stress checks.

On F the two Ibex builds matched Node and Bun on 208 output lines covering fresh and growing arrays, method changes, accessors and value survival. Both builds in interpreter and JIT modes agreed across 120 comparisons using fuel limits, a deadline, GC stress and compilation thresholds.

[Raw measurements](results-js-engines-m6-jit.json) under `arm64ArrayStackMethods` include hashes, samples, counters, diagnostic runs, trial summaries and correctness checks.

## Map iterator calls and edit distance on ARM64

On December 18, 2026, [c421b2c5](https://github.com/expo/ibex/commit/c421b2c5021b6ea10c05e1fa2b525e3e9fafdd79) used **1.295% less CPU on MiniSearch** than [24725fb7](https://github.com/expo/ibex/commit/24725fb7819bf0ca6caca2fbe2fcbb820913aafd). Across all 13 apps, CPU time changed by +0.003% (−0.125% to +0.118%). Across the eight fixed V8-v7 inputs it changed by +0.726% (−0.206% to +2.302%). Neither aggregate change was conclusive.

The ARM64 JIT checks live Map methods and reuses the iterator’s slot hint after verifying the key. It can reject unequal string lengths without comparing the contents. It uses the hardware exact conversion flag to check integer inputs to the edit distance loop where available. Interpreter-only builds do not include these changes.

### Comparison with Bun 1.4.5 and Node v26.15.1

Ibex led both peers on **2/8 timed V8-v7 tests**. Each score is the median of nine runs, with three engine orders per mini and classic script semantics. Higher scores win. In a separate comparison each mini ran the two Ibex builds twice in opposite orders. The last column gives the change in Ibex score in those six pairs with a 95% bootstrap interval.

| V8-v7 | Ibex JIT | Bun | Node | Ibex score change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 10,223 | 91,432 | 68,807 | −8.422% (−27.624% to +34.249%) |
| DeltaBlue | 10,890 | 100,718 | 207,538 | +1.616% (−10.680% to +30.018%) |
| Crypto | 32,661 | 124,114 | 92,664 | −5.686% (−13.773% to +22.084%) |
| RayTrace | 31,598 | 247,082 | 237,388 | +3.567% (−16.120% to +23.352%) |
| EarleyBoyer | 27,498 | 145,710 | 179,397 | −3.460% (−10.193% to +22.753%) |
| RegExp | **45,003** | 37,094 | 23,048 | +0.266% (−5.664% to +22.648%) |
| Splay | 45,464 | 55,495 | 47,526 | +9.108% (−7.301% to +31.998%) |
| NavierStokes | **107,590** | 65,972 | 74,052 | +2.813% (−3.412% to +54.938%) |
| Score | 30,088 | 89,192 | 97,744 | +0.669% (−2.899% to +16.351%) |

Ibex led on **2/13 in-app timings** and **8/13 whole-process timings**. The repeat gave **3/13** and **8/13**. All times are medians of host medians in milliseconds. Each batch used 48 samples per standalone workload and 36 per additional app on each host. Lower times win. Ties are excluded.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 8.5 | 6 | 10 | **11.2042** | 12.6355 | 34.6461 |
| react-dom-ssr | 20 | 13 | 16.5 | 25.5844 | 24.364 | 45.2829 |
| edge-api-hono | 4 | 4 | 4 | **6.5727** | 11.3614 | 28.3493 |
| graphql-engine | 23 | 19 | 20 | **29.1532** | 32.9062 | 50.1265 |
| search-etl-minisearch | 20 | 20 | 26 | **23.6129** | 28.0972 | 51.9207 |
| css-linter-postcss | 15 | 9 | 9 | 18.7883 | 17.0142 | 34.7242 |
| prettier-format-js | 59 | 38 | 39 | 67.5707 | 54.1459 | 71.5691 |
| async-sse-pipeline | 3 | 2 | 3 | **5.0574** | 7.5824 | 23.4623 |
| protocols-msgpack-xml-csv | 29 | 14 | 15.5 | 32.872 | 22.1566 | 38.1058 |
| spatial-delaunay-rbush | 15 | 9.5 | 11 | 16.7323 | 14.9196 | 31.5213 |
| exact3-shop-page | **0.169** | 0.192 | 0.301 | **5.507** | 10.488 | 28.435 |
| server-access-log | **0.379** | 0.454 | 0.738 | **9.055** | 14.968 | 36.732 |
| server-position-feed | 0.625 | 0.608 | 0.704 | **9.98** | 13.948 | 32.674 |

| App repeat | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 7 | 5 | 9 | **8.5834** | 10.3163 | 28.7665 |
| react-dom-ssr | 15 | 9 | 13 | 19.451 | 18.2485 | 35.7662 |
| edge-api-hono | 3 | 3 | 3 | **5.0147** | 8.7719 | 22.9918 |
| graphql-engine | 20 | 14 | 14 | **24.976** | 25.1968 | 39.4533 |
| search-etl-minisearch | 18 | 15 | 20 | **20.6327** | 21.3165 | 40.578 |
| css-linter-postcss | 14 | 8 | 8 | 16.5105 | 14.9096 | 30.4132 |
| prettier-format-js | 53 | 30 | 29 | 59.4746 | 43.105 | 55.9547 |
| async-sse-pipeline | 3 | 2 | 3 | **4.6384** | 7.3027 | 21.8429 |
| protocols-msgpack-xml-csv | 29 | 13 | 15 | 32.4075 | 20.8375 | 37.4071 |
| spatial-delaunay-rbush | 15 | 10 | 11 | 17.8111 | 15.667 | 33.6283 |
| exact3-shop-page | **0.155** | 0.161 | 0.234 | **4.626** | 8.828 | 24.104 |
| server-access-log | **0.331** | 0.339 | 0.543 | **6.568** | 10.627 | 26.952 |
| server-position-feed | **0.537** | 0.542 | 0.603 | **8.483** | 12.298 | 27.056 |

The first combined MiniSearch median tied Bun at 20 ms. D tied, while E and F favored Bun. Each cell below lists Ibex, Bun and Node in milliseconds for that host. The main tables take the median for each engine independently.

| Mini | MiniSearch first | MiniSearch repeat |
| --- | ---: | ---: |
| D | 20 / 20 / 26 | 17 / 15 / 19 |
| E | 17 / 15 / 19 | 18 / 15 / 20 |
| F | 31 / 30 / 43 | 24 / 22 / 28 |

One mini was particularly busy during the engine comparison. Each row below recomputes the three-engine comparison using only the other two hosts. The main tables retain all three.

| Host omitted | V8-v7 wins | In-app wins | Whole-process wins | MiniSearch Ibex / Bun / Node (ms) |
| --- | ---: | ---: | ---: | ---: |
| D | 2 | 4 | 11 | 24.0 / 22.5 / 31.0 |
| E | 1 | 4 | 11 | 25.5 / 25.0 / 34.5 |
| F | 2 | 2 | 8 | 18.5 / 17.5 / 22.5 |

### Paired CPU times and host load

Each mini ran 36 application pairs and eight fixed pairs, then 36 more application pairs and 20 NavierStokes pairs. After the other suites, each ran another 60 application pairs and 12 fixed pairs. Each pair used fresh processes and identical bytecode. We randomized order and reversed it in the next round. The tables give median percent changes and 95% bootstrap intervals over host and round with 4,000 resamples. Lower is better. The pooled fixed results include the two full batches. The 60 additional NavierStokes pairs are shown separately. Treat individual rows as exploratory given the number of comparisons.

| Workload | First | Repeat | After other suites | Pooled |
| --- | ---: | ---: | ---: | ---: |
| react-tsx-native | +1.081% (+0.383% to +3.339%) | −0.235% (−1.024% to +0.501%) | −0.058% (−0.551% to +0.423%) | +0.260% (−0.261% to +0.492%) |
| react-dom-ssr | −0.717% (−2.246% to +0.387%) | −0.078% (−0.483% to +0.418%) | +0.405% (+0.121% to +0.859%) | +0.141% (−0.230% to +0.387%) |
| edge-api-hono | +0.728% (−0.453% to +1.551%) | −0.721% (−1.914% to +0.345%) | −0.083% (−1.181% to +1.005%) | −0.009% (−0.693% to +0.637%) |
| graphql-engine | +0.121% (−1.202% to +1.136%) | +0.735% (−0.076% to +1.063%) | +0.313% (−0.129% to +0.678%) | +0.335% (−0.020% to +0.735%) |
| search-etl-minisearch | −1.832% (−3.770% to −1.058%) | −1.292% (−1.894% to −0.473%) | −1.150% (−1.528% to −0.525%) | −1.295% (−1.788% to −1.054%) |
| css-linter-postcss | +0.913% (−0.018% to +2.161%) | +0.448% (−0.044% to +1.474%) | +0.372% (−0.193% to +0.886%) | +0.520% (+0.144% to +0.915%) |
| prettier-format-js | −0.043% (−1.057% to +0.730%) | +0.069% (−0.726% to +0.347%) | +0.410% (−0.028% to +0.637%) | +0.211% (−0.091% to +0.420%) |
| async-sse-pipeline | −0.529% (−2.666% to +1.251%) | −0.086% (−1.073% to +1.229%) | +0.283% (−0.815% to +1.727%) | −0.021% (−0.679% to +0.825%) |
| protocols-msgpack-xml-csv | +0.236% (−0.456% to +0.866%) | −0.008% (−0.407% to +0.699%) | −0.034% (−0.404% to +0.411%) | +0.017% (−0.275% to +0.367%) |
| spatial-delaunay-rbush | −0.615% (−2.055% to −0.016%) | −0.278% (−0.998% to +0.184%) | +0.297% (−0.067% to +0.865%) | −0.063% (−0.332% to +0.191%) |
| exact3-shop-page | −0.630% (−1.833% to +0.472%) | −0.687% (−2.819% to +0.642%) | +0.424% (−0.929% to +1.980%) | −0.268% (−1.124% to +0.488%) |
| server-access-log | +0.047% (−1.171% to +0.959%) | +0.042% (−1.224% to +0.955%) | −0.815% (−1.534% to +0.307%) | −0.307% (−1.025% to +0.343%) |
| server-position-feed | −0.644% (−3.457% to +0.810%) | −1.282% (−3.166% to −0.187%) | −0.551% (−1.127% to +0.182%) | −0.746% (−1.224% to −0.228%) |
| total | −0.206% (−0.844% to +0.206%) | +0.012% (−0.440% to +0.273%) | +0.022% (−0.120% to +0.326%) | +0.003% (−0.125% to +0.118%) |

| Fixed workload | First | Repeat | After other suites | Pooled |
| --- | ---: | ---: | ---: | ---: |
| fixed-richards | +1.739% (+0.345% to +3.661%) | — | +0.047% (−1.480% to +3.620%) | +1.161% (−0.149% to +2.406%) |
| fixed-deltablue | +0.642% (−0.861% to +1.166%) | — | −2.248% (−4.428% to +0.203%) | −0.820% (−2.151% to +0.930%) |
| fixed-crypto | +0.004% (−2.739% to +0.888%) | — | −0.169% (−3.778% to +2.052%) | −0.022% (−2.116% to +0.903%) |
| fixed-ray | +1.005% (−0.117% to +2.079%) | — | +2.852% (−0.212% to +5.069%) | +1.610% (+0.371% to +2.937%) |
| fixed-eb | +1.902% (+0.054% to +5.353%) | — | +0.379% (−3.350% to +2.573%) | +1.267% (−0.320% to +3.074%) |
| fixed-regexp | +0.057% (−1.739% to +2.077%) | — | −0.886% (−2.018% to +2.578%) | −0.622% (−1.517% to +1.926%) |
| fixed-splay | +1.805% (+0.179% to +3.735%) | — | −0.573% (−4.368% to +2.457%) | +1.101% (−0.233% to +2.357%) |
| fixed-navier-stokes | +0.154% (−1.691% to +1.509%) | +0.085% (−0.364% to +0.460%) | −0.284% (−2.231% to +3.027%) | −0.054% (−1.538% to +1.256%) |
| total | +1.402% (+0.091% to +3.812%) | — | +0.198% (−2.146% to +2.641%) | +0.726% (−0.206% to +2.302%) |

The minis were shared. The first five numbers are peak one-minute loads. Each M6 has 12 cores. The final three columns show the MiniSearch CPU change by host. Separate instruction counts gave −1.854% on MiniSearch across 18 pairs. Neither build compiled any native React TSX functions in the diagnostic runs.

| Mini | First | Repeat | After suites | Three engines | App repeat | MiniSearch first | Repeat | After suites |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| D | 9.31 | 8.58 | 13.59 | 6.08 | 5.08 | −3.471% | −1.842% | −1.256% |
| E | 7.56 | 6.18 | 11.56 | 10.78 | 7.6 | −1.356% | −0.492% | −1.098% |
| F | 19.4 | 13.62 | 11.21 | 38.38 | 16.92 | −6.359% | +0.951% | +0.624% |

PostCSS used 0.52% more CPU across 396 pairs. We ran 300 more rotations on E with both workloads. The table gives CPU changes against the control. These focused measurements are separate from the pooled estimates.

| Application | Smaller prototype | Final build |
| --- | ---: | ---: |
| css-linter-postcss | +0.162% (−0.680% to +0.840%) | −0.047% (−0.940% to +0.671%) |
| search-etl-minisearch | −0.936% (−1.495% to −0.308%) | −1.302% (−2.545% to −0.747%) |

The PostCSS increase did not repeat on E. Compiled PostCSS functions there showed no iterator step or typed array guard. We recorded the [PostCSS result](../issues/20261218-postcss-cpu-rises-with-arm64-iterator.md) and updated the [earlier MiniSearch and NavierStokes investigation](../issues/20261218-minisearch-cpu-rises-after-arm64-stack.md).

RayTrace used 1.61% more CPU in the two full batches. Another 66 pairs on the same hosts gave −1.533% (−3.381% to +0.645%). [All 126 pairs](../issues/20261218-richards-and-earleyboyer-use-more-cpu.md) gave +0.430% (−0.571% to +1.248%). The median instruction count changed by +0.011%. All three hosts logged the same function IDs and hot and far code sizes for both builds. The RayTrace dumps showed no iterator step or typed array guard.

### Choosing the implementation

The smaller prototype used the checked collection lookup, shorter address checks and integer conversions. The larger one also probed the live Map method and the iterator’s next property, and compared string lengths. Each host rotated both with the control 420 times. The smaller prototype changed MiniSearch CPU by −1.089% (−1.248% to −0.906%), the larger by −1.467% (−1.591% to −1.307%). The direct comparison favored the larger version by 0.40% less CPU. The final code shares the existing macOS method cache switch and keeps the ordinary fallback for unsupported sites.

In separate runs on D, E and F we disabled the distance loop, native iterator calls and the full iterator lowering respectively. Positive values measure the cost of disabling each optimization. These tests overlap and their effects cannot be added.

| Disabled | Mini | Pairs | MiniSearch CPU | Instructions |
| --- | ---: | ---: | ---: | ---: |
| IBEX_JIT_NO_DISTANCE | D | 44 | +12.290% (+5.846% to +15.374%) | +14.155% |
| IBEX_JIT_NO_ARM_ITERATOR_CALLS | E | 44 | +10.436% (+5.218% to +12.659%) | +12.887% |
| IBEX_JIT_NO_ARM_ITERATORS | F | 44 | +69.597% (+61.606% to +90.091%) | +85.713% |

### Verification

Rust 1.99.1 produced identical release binaries on the three minis. All paired runs matched the expected output and fuel. Linux passed 1,192 VM and SSA tests across three configurations. The ARM64 JIT passed 463 VM and SSA tests on D. On E both interpreter and JIT passed the conformance, real library, Test262 core and GC stress checks.

On E and F the two Ibex builds matched Node and Bun on 691 lines covering deleted and replaced Map entries, captured iterator methods, string equality and distance bounds. Both builds in interpreter and JIT modes agreed across 180 comparisons using fuel limits, a deadline, GC stress and compilation thresholds. The two shorter lookup tests stayed in the interpreter at the default threshold. Two larger variants compiled the iterator steps and method calls and matched on all 60 additional checks.

[Raw measurements](results-js-engines-m6-jit.json) under `arm64IteratorMapRows` include hashes, samples, counters, diagnostic runs, trial summaries and correctness checks.

## Two cached object layouts on macOS ARM64

On December 18, 2026, [11fb102d](https://github.com/expo/ibex/commit/11fb102d8040ba0afc1a7c14d59aa7ce33c48750) used **6.33% less CPU** and **12.85% fewer instructions** than [e69dfcc9](https://github.com/expo/ibex/commit/e69dfcc97e5d242b831aacb28752be26b9096a46) on fixed-work Splay. The first 24 pairs gave −6.834% (−8.959% to −5.646%) CPU. Another 60 gave −6.264% (−6.807% to −5.139%). Across all 84 pairs the change was −6.329% (−6.889% to −5.617%). Total CPU time for the 13 applications changed by −0.179% (−0.417% to +0.052%) over 216 pairs.

The JIT can use two observed layouts for the same property even when the cache also contains a property addition or inherited read. It checks the current shape and slot bounds before reading or writing. An exact null or an object reference can go straight into an existing writable slot when the garbage collector needs no further bookkeeping. Checked reads use one tag test for objects. This costs some generated code. For Splay function 38 the first compilation grew from 4,800 to 5,328 bytes of hot code and from 6,000 to 7,776 bytes of out-of-line code. Both builds reported 128 KiB of JIT code storage overall.

### Timed results

The full V8-v7 comparison gave Ibex **2/8 wins** over Bun 1.4.5 and Node v26.15.1. Higher scores are better. Each score is the median of nine classic script runs, with three engine orders per mini. The change column uses six separate pairs of the two Ibex builds, two on each mini in opposite orders.

| V8-v7 | Ibex JIT | Bun | Node | Ibex score change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 8,130 | 96,516 | 89,134 | −1.627% (−17.595% to +24.637%) |
| DeltaBlue | 12,047 | 144,408 | 182,420 | +4.090% (−22.722% to +27.074%) |
| Crypto | 32,778 | 152,954 | 113,429 | −2.216% (−11.444% to +9.909%) |
| RayTrace | 30,192 | 271,502 | 200,833 | +0.943% (−15.179% to +8.649%) |
| EarleyBoyer | 30,363 | 141,381 | 143,644 | −4.228% (−6.623% to +3.432%) |
| RegExp | **46,232** | 33,946 | 25,118 | +1.636% (−16.592% to +10.919%) |
| Splay | 43,736 | 55,699 | 46,466 | −1.248% (−16.158% to +16.201%) |
| NavierStokes | **98,983** | 65,148 | 71,754 | +1.709% (−7.077% to +21.667%) |
| Score | 28,020 | 96,666 | 93,800 | −3.401% (−8.790% to +11.246%) |

The six paired Splay scores varied widely. We also ran just Splay in the same script by selecting its suite before the harness started. We kept the original timer and warmup and alternated engine order in pairs. Over 54 pairs the median scores were 36,434.5 for the control and 37,530.5 for the new build. The median paired score change was **+0.935% (−1.917% to +5.910%)**. The interval includes zero, so the fixed-work CPU saving has yet to produce a clear improvement in timed scores.

Ibex led both peers on **3/13 in-app timings** with one tie for fastest and **9/13 whole-process timings**. The repeat gave **5/13** with one tie and **8/13** respectively. Times are milliseconds. Each cell is the median of the three host medians from 48 samples per standalone application or 36 per additional application. MiniSearch tied Bun in the first comparison. The async pipeline tied Bun in the repeat.

| Application | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 9 | 7 | 13 | **12.4925** | 15.688 | 40.8978 |
| react-dom-ssr | 22 | 15 | 20.5 | **29.5311** | 30.9227 | 56.3688 |
| edge-api-hono | **4** | 5 | 5 | **8.1558** | 13.6801 | 33.2724 |
| graphql-engine | 27 | 23.5 | 24 | **33.9546** | 40.8761 | 59.618 |
| search-etl-minisearch | 25 | 25 | 36 | **28.9131** | 35.2966 | 66.988 |
| css-linter-postcss | 21 | 14 | 14 | 26.319 | 25.4947 | 48.9163 |
| prettier-format-js | 55 | 33 | 30 | 62.0329 | 45.6228 | 59.0716 |
| async-sse-pipeline | 3 | 2 | 3 | **4.9637** | 7.4584 | 23.1892 |
| protocols-msgpack-xml-csv | 34.5 | 16 | 18 | 39.5004 | 25.146 | 44.7595 |
| spatial-delaunay-rbush | 16 | 10.5 | 12 | 18.0715 | 16.9105 | 33.694 |
| exact3-shop-page | **0.163** | 0.309 | 0.415 | **6.017** | 14.128 | 37.343 |
| server-access-log | **0.451** | 0.48 | 0.957 | **10.043** | 17.639 | 43.794 |
| server-position-feed | 0.77 | 0.736 | 0.78 | **11.696** | 16.684 | 35.727 |

| App repeat | Ibex JIT | Bun | Node | Ibex wall | Bun wall | Node wall |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 7 | 5 | 9.5 | **9.3097** | 11.0226 | 33.1966 |
| react-dom-ssr | 21 | 13 | 17 | 26.9795 | 25.9382 | 46.2453 |
| edge-api-hono | **4** | 5 | 5 | **7.7128** | 12.9156 | 31.5873 |
| graphql-engine | 31 | 31 | 28.5 | **40.0914** | 50.3975 | 70.2951 |
| search-etl-minisearch | **30** | 34.5 | 38 | **33.3516** | 45.7777 | 72.3563 |
| css-linter-postcss | 22 | 14 | 15 | 26.0411 | 25.8816 | 49.2849 |
| prettier-format-js | 73 | 46 | 42 | 82.46 | 63.9133 | 77.4827 |
| async-sse-pipeline | 4 | 4 | 5 | **8.6916** | 14.02 | 36.9039 |
| protocols-msgpack-xml-csv | 44.5 | 26 | 32 | 49.8468 | 37.3089 | 66.005 |
| spatial-delaunay-rbush | 20 | 13 | 15 | 22.8218 | 21.074 | 40.405 |
| exact3-shop-page | **0.161** | 0.188 | 0.295 | **5.099** | 10.261 | 27.115 |
| server-access-log | **0.367** | 0.439 | 0.651 | **8.013** | 13.401 | 32.953 |
| server-position-feed | **0.597** | 0.684 | 0.745 | **9.867** | 15.862 | 34.001 |

The Splay ranking against Node depends on which hosts contribute. Each row recomputes the first comparison after omitting one mini. The headline includes all three.

| Mini omitted | Splay Ibex | Splay Bun | Splay Node | In-app wins | Process wins |
| --- | ---: | ---: | ---: | ---: | ---: |
| D | 48,996.5 | 59,774.5 | 48,776.5 | 2 | 8 |
| E | 38,781.5 | 49,142.0 | 37,192.0 | 5 | 10 |
| F | 42,175.5 | 53,304.5 | 46,087.0 | 4 | 10 |

### Paired CPU times

Each mini ran 36 application pairs and eight fixed pairs, then 36 more application pairs and 20 Splay pairs. We randomized the first engine for each input every two rounds and reversed the order in the second round. Changes are median paired percentages with 95% bootstrap intervals over host and round using 4,000 resamples. Negative time changes favor the new build. Totals sum within each round. The intervals cover individual comparisons without adjusting for the number of rows.

| Fixed workload | CPU time | Instructions |
| --- | ---: | ---: |
| Richards | +0.960% (−2.243% to +4.889%) | — |
| DeltaBlue | −0.302% (−1.319% to +1.608%) | −0.587% |
| Crypto | −0.799% (−1.560% to +1.248%) | — |
| RayTrace | −0.925% (−2.863% to +1.280%) | — |
| EarleyBoyer | −0.589% (−2.453% to +2.449%) | — |
| RegExp | −0.346% (−1.466% to +1.541%) | — |
| Splay | −6.834% (−8.959% to −5.646%) | −12.851% |
| NavierStokes | −0.702% (−3.577% to +0.481%) | +0.017% |
| Total | −0.018% (−2.008% to +0.873%) | — |

| Application | First | Repeat | Pooled |
| --- | ---: | ---: | ---: |
| react-tsx-native | −0.000% (−0.894% to +0.545%) | −0.686% (−1.413% to +0.096%) | −0.316% (−0.987% to +0.149%) |
| react-dom-ssr | +0.208% (−0.202% to +1.094%) | +0.515% (−0.593% to +1.307%) | +0.359% (−0.178% to +0.984%) |
| edge-api-hono | +0.392% (−1.694% to +1.431%) | +0.963% (−0.038% to +2.597%) | +0.616% (−0.107% to +1.550%) |
| graphql-engine | −0.354% (−0.995% to +0.179%) | +0.083% (−1.003% to +0.703%) | −0.256% (−0.748% to +0.238%) |
| search-etl-minisearch | +0.133% (−0.393% to +1.041%) | +0.149% (−0.951% to +0.976%) | +0.133% (−0.375% to +0.702%) |
| css-linter-postcss | −0.055% (−0.589% to +0.915%) | −0.107% (−0.965% to +0.672%) | −0.055% (−0.557% to +0.497%) |
| prettier-format-js | +0.174% (−0.461% to +0.747%) | −0.187% (−0.729% to +0.367%) | −0.014% (−0.411% to +0.461%) |
| async-sse-pipeline | +0.094% (−0.831% to +0.821%) | −0.626% (−2.134% to +1.306%) | −0.280% (−0.954% to +0.645%) |
| protocols-msgpack-xml-csv | −0.181% (−1.275% to +0.264%) | −0.160% (−0.817% to +0.793%) | −0.181% (−0.694% to +0.254%) |
| spatial-delaunay-rbush | +0.175% (−0.211% to +0.784%) | +0.097% (−0.771% to +0.715%) | +0.175% (−0.225% to +0.564%) |
| exact3-shop-page | −0.463% (−2.413% to +1.700%) | +1.407% (+0.133% to +4.007%) | +0.605% (−0.688% to +1.927%) |
| server-access-log | −0.675% (−1.231% to +0.315%) | −1.322% (−2.754% to +0.202%) | −1.005% (−1.428% to −0.123%) |
| server-position-feed | +0.518% (−0.570% to +1.116%) | +0.085% (−0.624% to +1.037%) | +0.344% (−0.301% to +0.910%) |
| total | −0.069% (−0.444% to +0.353%) | −0.272% (−0.674% to −0.008%) | −0.179% (−0.417% to +0.052%) |

The Exact shop page used more CPU in the repeat and less in the later three-way comparison. Its pooled change was +0.605% (−0.688% to +1.927%). Another 200 pairs per mini gave +0.097% (−1.202% to +1.266%). Both builds compiled zero functions for this app in the diagnostic runs.

Each shared mini has 12 cores. The first five numbers are the peak one-minute loads. The last three show the median Splay changes on that mini. The timed column is the separate Splay score, where higher is better.

| Mini | First | Repeat | Three engines | App repeat | Cache comparison | First CPU | Repeat CPU | Timed score |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| D | 6.54 | 5.0 | 16.02 | 28.35 | 17.28 | −7.236% | −6.668% | −0.609% |
| E | 10.01 | 10.29 | 5.79 | 4.47 | 6.7 | −8.549% | −0.234% | −0.604% |
| F | 10.04 | 9.23 | 8.89 | 11.62 | 13.2 | −4.286% | −5.838% | +3.861% |

### Checking the cache prediction

We rotated three configurations through 36 more Splay rounds and 42 app rounds on each mini. The disabled configuration sets `IBEX_JIT_NO_INLINE_PAIR=1` on the new binary. It still takes the feedback snapshot and uses the shorter tag check. Splay retired 2,170,684,168 instructions on the control, 2,133,335,107 with prediction disabled and 1,897,410,609 with prediction enabled, using medians from six additional rounds per mini.

| CPU time | New vs control | Disabled vs control | New vs disabled |
| --- | ---: | ---: | ---: |
| Splay | −6.138% (−6.982% to −4.968%) | −1.363% (−2.590% to −0.864%) | −5.253% (−6.058% to −4.280%) |
| All apps | −0.198% (−0.694% to +0.496%) | +0.273% (−0.429% to +0.916%) | −0.156% (−0.536% to +0.545%) |
| Exact shop page | −1.927% (−3.876% to −0.262%) | −1.682% (−3.126% to +0.138%) | +0.407% (−2.800% to +2.477%) |

Each preliminary comparison used one mini. The live probes checked the cache on every write. The snapshot variants used two known own slots. The selected variant also moved checks for holes and unsupported tags off the object path. The two-entry live probes and the experiment grouping sibling allocations gave no clear CPU win.

| Pilot | Mini | Pairs | Splay CPU | Instructions |
| --- | ---: | ---: | ---: | ---: |
| Two live entries, objects | D | 32 | +1.191% (−0.926% to +2.352%) | −2.136% |
| Two live entries, objects and null | D | 32 | −1.409% (−3.222% to +0.440%) | −3.741% |
| Four live entries, objects | E | 32 | −0.095% (−4.301% to +1.409%) | −3.576% |
| Four live entries, objects and null | E | 32 | −3.502% (−4.507% to −2.137%) | −5.971% |
| Four entries repeated | F | 32 | −6.125% (−10.910% to −3.203%) | −5.942% |
| Group sibling allocations | F | 32 | −0.828% (−2.920% to +1.360%) | −1.069% |
| Predict writes | D | 32 | −3.255% (−5.207% to +1.860%) | −8.489% |
| Four live entries and predicted reads | F | 32 | −3.104% (−8.943% to +2.199%) | −7.987% |
| Predict reads and writes | E | 32 | −6.474% (−6.958% to −5.814%) | −10.605% |
| Repeat both predictions | D | 32 | −5.900% (−6.996% to −4.939%) | −10.560% |
| Also reuse the object tag | E | 32 | −7.333% (−7.556% to −7.002%) | −12.866% |
| Also test null earlier | F | 32 | −6.768% (−7.823% to −5.238%) | −13.548% |

### Verification

Rust 1.99.1 produced identical release binaries on the three minis. The macOS executable grew by 16 bytes. Every fixed-work and app pair matched the expected output and fuel. Linux passed 1,192 library tests and macOS passed 464. Both macOS configurations passed the conformance, library and Test262 core suites, plus conformance and library tests under GC stress.

The four extra programs cover reordered fields, additions, descriptors changed between the read and write, throwing accessors, frozen receivers and links retained across allocations. Both Ibex builds in interpreter and JIT modes matched Node and Bun on 492 lines. The four modes agreed across 120 additional checks of fuel limits, timeouts, GC stress and compilation thresholds.

[Raw measurements](results-js-engines-m6-jit.json) under `arm64MixedSlots` include hashes, samples, counters, diagnostic runs, trial summaries and correctness results.

## Counting and copying ASCII on macOS ARM64

On December 18, 2026, we compared [2a8ddcc3](https://github.com/expo/ibex/commit/2a8ddcc321fef4420060a5228751cba98ea19209) with [9116bd1b](https://github.com/expo/ibex/commit/9116bd1b26dba70fc3f48a01d5598330cf2b40cb) on three M6 minis. The new JIT entry handles two loops in the MessagePack library. It checks every byte and the live `charCodeAt` method before counting or writing. A copy also needs a private writable `Uint8Array` and enough space for the whole run. The JIT generated 48 bytes of entry code for these two functions combined, down from 10,352 bytes of hot and out-of-line code. That comparison excludes the shared helper in the executable. The runner changed from 4,576,400 to 4,592,912 bytes. Interpreter-only Android and iOS builds exclude these JIT paths.

### Protocols measurements

Enabling the shortcut in the same binary reduced CPU time by 0.87% and retired instructions by 1.20%. Comparing the two release builds gave 0.355% less CPU time in the app suite and 0.21% less CPU time in a separate repeat. We ran the separate repeat after the first two app batches gave smaller and more variable results than the switch comparison. All runs used the original full app. Negative changes favor the new code.

| Comparison | Pairs | CPU time | Elapsed time |
| --- | ---: | ---: | ---: |
| Same runner, shortcut on vs off | 576 | −0.868% (−0.990% to −0.752%) | −0.870% (−1.009% to −0.734%) |
| Full suite, first batch | 108 | −0.421% (−0.735% to −0.145%) | −0.353% (−0.711% to +0.278%) |
| Full suite, second batch | 108 | +0.136% (−2.626% to +2.243%) | +0.201% (−2.806% to +1.625%) |
| Separate repeat against old build | 576 | −0.207% (−0.349% to −0.026%) | −0.311% (−0.508% to −0.094%) |
| Full suite, third batch | 288 | −0.332% (−0.640% to +0.095%) | −0.331% (−0.693% to −0.002%) |

An earlier diagnostic inserted `Date.now()` calls into a copy of the bundle. Each row gives the mean time in ms for MessagePack, XML parsing, XML generation and CSV, in that order. We rotated the engines over 24 rounds on each mini and checked the original result. The timestamps have millisecond resolution. These measurements guide profiling only.

| Mini | Previous Ibex JIT | Bun | Node | Ibex interpreter |
| --- | ---: | ---: | ---: | ---: |
| D | 24.38 / 7.62 / 2.42 / 1 | 6.83 / 7.67 / 2.08 / 1.54 | 9.58 / 7.83 / 2.67 / 1.54 | 29.12 / 6.96 / 2.17 / 0.79 |
| E | 42.92 / 11.79 / 3.75 / 1.25 | 14.5 / 17.54 / 4.46 / 3.12 | 21.67 / 17.08 / 4.71 / 2.67 | 47.33 / 11.5 / 3.46 / 1.42 |
| F | 25.92 / 7.62 / 2.58 / 0.83 | 7.79 / 7.92 / 2.29 / 1.46 | 10.67 / 8.33 / 2.12 / 1.42 | 30.33 / 7.04 / 2.17 / 0.92 |

We tested one variant per mini against the old build. The count-only run had the smallest instruction saving and higher CPU time. The copy path accounted for most of the instruction saving. In the final build repeated misses allow ordinary compilation of the general loop. Running out of fuel leaves the specialization in place.

| Pilot | Mini | Pairs | CPU time | Instructions |
| --- | ---: | ---: | ---: | ---: |
| Count only | D | 96 | +5.062% (+0.075% to +10.697%) | −0.152% |
| Copy only | F | 96 | −0.529% (−0.875% to −0.084%) | −1.122% |
| Count and copy | E | 96 | −0.382% (−0.532% to −0.131%) | −1.235% |

### Results against Bun 1.4.5 and Node 26.15.1

Ibex led both peers on 2 of 8 timed V8-v7 tests (RegExp, NavierStokes). The table gives median scores over nine runs per engine, with higher scores better. We used the classic script and rotated all three engines on each machine. The paired score column compares the two Ibex builds over six additional pairs. Fixed work uses identical iteration counts on both builds, with 24 pairs per workload. Splay changed by +0.135% (−0.954% to +0.815%) in CPU time including 60 more pairs. The eight fixed inputs together changed by −0.168% (−1.786% to +0.237%).

| V8-v7 | Ibex JIT | Bun | Node | Paired score change | Fixed CPU | Instructions |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Richards | 7,265 | 75,317 | 76,122 | −14.053% (−36.378% to +50.883%) | −0.721% (−2.628% to +0.483%) | — |
| DeltaBlue | 11,306 | 101,061 | 160,356 | −13.884% (−30.905% to +44.063%) | −1.098% (−2.173% to +1.544%) | +0.011% |
| Crypto | 29,455 | 97,549 | 72,017 | −0.541% (−26.269% to +34.049%) | −0.341% (−1.525% to −0.032%) | — |
| RayTrace | 23,706 | 215,411 | 172,935 | −7.329% (−27.780% to +18.300%) | +0.020% (−2.508% to +1.422%) | — |
| EarleyBoyer | 21,023 | 110,861 | 114,645 | +6.640% (−13.647% to +17.432%) | −0.235% (−1.825% to +0.789%) | — |
| RegExp | **34,310** | 27,339 | 19,255 | +9.209% (+0.230% to +54.761%) | +0.045% (−2.196% to +1.170%) | — |
| Splay | 33,623 | 39,605 | 25,792 | +9.617% (+0.086% to +53.076%) | −0.229% (−1.018% to +0.629%) | +0.040% |
| NavierStokes | **79,691** | 49,368 | 59,954 | +11.403% (−10.445% to +26.335%) | +0.251% (−0.184% to +3.059%) | +0.028% |
| Score | 23,657 | 73,558 | 67,528 | −0.584% (−8.352% to +19.986%) | — | — |

For applications the order within each cell is Ibex JIT / Bun / Node, in ms. Lower times are better. We use the median of the three host medians, with 48 samples per standalone application and 36 for each additional one on each host. Ibex won 3/13 plus 2 tied in-app and 3/13 plus 1 tied in the repeat. It won 9/13 and 10/13 for the whole process. Only strict wins count toward the goal. On protocols the first execution medians were 28 / 13 / 15 ms. One mini reached a peak one-minute load of 25.72 in the repeat. Treat small leads cautiously.

| Application | Execution | Execution repeat | Whole process | Whole process repeat |
| --- | ---: | ---: | ---: | ---: |
| `react-tsx-native` | 9 / 6 / 12 | 8 / 6 / 11 | 11.765 / 13.461 / 37.078 | 10.839 / 12.837 / 34.793 |
| `react-dom-ssr` | 22 / 16 / 22 | 21 / 13 / 17 | 29.307 / 30.968 / 57.659 | 26.533 / 25.957 / 46.57 |
| `edge-api-hono` | 3 / 3 / 3 | 4 / 4 / 4 | 5.065 / 8.86 / 23.186 | 7.212 / 11.0 / 26.814 |
| `graphql-engine` | 20 / 15 / 14 | 22 / 16 / 16 | 25.095 / 25.53 / 40.073 | 27.785 / 29.301 / 44.514 |
| `search-etl-minisearch` | 19 / 19 / 24 | 22 / 21 / 27 | 21.388 / 25.307 / 48.667 | 24.888 / 29.252 / 53.465 |
| `css-linter-postcss` | 17 / 9 / 10 | 19 / 13 / 13.5 | 20.308 / 17.532 / 35.93 | 23.592 / 24.609 / 44.19 |
| `prettier-format-js` | 76 / 52 / 50 | 72 / 50.5 / 53 | 86.427 / 72.334 / 92.042 | 81.766 / 71.019 / 92.502 |
| `async-sse-pipeline` | 3 / 2 / 3 | 4 / 3 / 4 | 4.852 / 7.155 / 22.937 | 7.356 / 10.952 / 30.219 |
| `protocols-msgpack-xml-csv` | 28 / 13 / 15 | 37 / 18 / 21 | 31.037 / 19.86 / 37.105 | 41.867 / 28.791 / 50.499 |
| `spatial-delaunay-rbush` | 15 / 9 / 11 | 17 / 12 / 14 | 16.535 / 14.792 / 31.048 | 19.47 / 19.745 / 38.681 |
| `exact3-shop-page` | 0.156 / 0.158 / 0.234 | 0.157 / 0.207 / 0.301 | 4.263 / 8.116 / 22.896 | 5.035 / 10.695 / 27.095 |
| `server-access-log` | 0.332 / 0.343 / 0.543 | 0.335 / 0.445 / 0.713 | 6.563 / 10.278 / 26.98 | 7.279 / 13.334 / 32.11 |
| `server-position-feed` | 0.545 / 0.553 / 0.67 | 0.547 / 0.735 / 0.74 | 8.536 / 12.192 / 28.667 | 9.251 / 16.202 / 32.145 |

### Paired application runs

Across the 13 apps, adding child CPU times within each round gave a CPU change of +0.034% with an interval spanning zero. Each mini ran two batches of 36 pairs. The second showed a 1.083% increase in total CPU time. We followed up with a third batch of 96 pairs per mini. We include all 504 pairs in the combined estimate. We warmed both binaries and shuffled workload order. Each pair of rounds reversed which build ran first per workload. Every process had to match the expected output and fuel. Values give median paired changes and central 95% bootstrap intervals over pairs, with 4,000 resamples. These intervals describe variation within this experiment on three shared machines. We did not adjust for multiple comparisons.

| Workload | First batch CPU | Second batch CPU | Third batch CPU | All batches CPU | Instructions |
| --- | ---: | ---: | ---: | ---: | ---: |
| `react-tsx-native` | +0.127% (−0.680% to +1.008%) | +0.407% (−1.977% to +6.583%) | +0.606% (+0.201% to +0.930%) | +0.473% (+0.135% to +0.792%) | +0.071% |
| `react-dom-ssr` | −0.178% (−0.941% to +0.574%) | +3.237% (−0.476% to +5.967%) | −0.149% (−0.423% to +0.120%) | −0.035% (−0.290% to +0.278%) | −0.025% |
| `edge-api-hono` | −0.498% (−2.106% to +0.603%) | +1.480% (−1.470% to +3.891%) | −0.806% (−1.454% to −0.190%) | −0.511% (−1.072% to +0.190%) | −0.173% |
| `graphql-engine` | +0.033% (−0.473% to +0.645%) | +0.197% (−2.133% to +2.073%) | −0.008% (−0.256% to +0.108%) | +0.010% (−0.216% to +0.180%) | −0.005% |
| `search-etl-minisearch` | +0.056% (−0.717% to +0.823%) | +0.303% (−3.555% to +2.508%) | −0.008% (−0.221% to +0.417%) | +0.045% (−0.191% to +0.390%) | −0.084% |
| `css-linter-postcss` | −0.520% (−1.431% to +0.142%) | −0.254% (−3.107% to +2.752%) | +0.084% (−0.280% to +0.589%) | +0.010% (−0.427% to +0.274%) | −0.028% |
| `prettier-format-js` | +0.044% (−0.637% to +0.317%) | +0.657% (−2.313% to +2.862%) | +0.066% (−0.264% to +0.280%) | +0.081% (−0.212% to +0.269%) | +0.009% |
| `async-sse-pipeline` | −0.212% (−2.099% to +1.915%) | −0.491% (−2.544% to +1.135%) | −0.326% (−0.901% to +0.138%) | −0.301% (−0.794% to +0.098%) | −0.238% |
| `protocols-msgpack-xml-csv` | −0.421% (−0.735% to −0.145%) | +0.136% (−2.626% to +2.243%) | −0.332% (−0.640% to +0.095%) | −0.355% (−0.599% to −0.088%) | −1.221% |
| `spatial-delaunay-rbush` | +0.012% (−0.509% to +0.467%) | +2.827% (−1.486% to +6.492%) | −0.172% (−0.634% to +0.408%) | +0.049% (−0.345% to +0.434%) | −0.018% |
| `exact3-shop-page` | −0.033% (−2.534% to +1.619%) | +3.730% (−0.402% to +7.734%) | +0.138% (−0.569% to +1.151%) | +0.320% (−0.286% to +1.255%) | +0.039% |
| `server-access-log` | +0.512% (−0.838% to +1.762%) | −0.071% (−5.035% to +3.160%) | −0.134% (−0.551% to +0.329%) | −0.076% (−0.501% to +0.441%) | +0.004% |
| `server-position-feed` | −0.001% (−0.640% to +0.806%) | −0.029% (−4.174% to +1.955%) | −0.109% (−0.612% to +0.174%) | −0.066% (−0.463% to +0.195%) | −0.141% |
| Total | −0.068% (−0.407% to +0.257%) | +1.083% (+0.209% to +2.188%) | −0.097% (−0.222% to +0.064%) | +0.034% (−0.153% to +0.158%) | — |

Native React TSX used 0.473% more CPU in the combined app batches. The direction reversed in a dedicated repeat. We ran 390 rounds per mini with three settings, rotating the order within each group of three rounds. The new build versus the old one gave −0.587% (−0.752% to −0.401%). Switching on ASCII scans in the same binary gave −0.156% (−0.355% to +0.115%). Both builds compiled zero functions in the trace runs. These results do not establish a repeatable change for this app.

The first seven numeric columns below show peak one-minute load averages during the respective runs. The last five give median changes in protocols CPU time by mini. Instruction counts use six additional alternating pairs per app per machine and four per measured fixed workload.

| Mini | Switch | First | Second | Peers | Peers repeat | Confirm | Third | Switch CPU | First CPU | Second CPU | Confirm CPU | Third CPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| D | 11.16 | 9.89 | 9.33 | 16.07 | 8.68 | 11.19 | 12.23 | −1.092% | −0.406% | +0.165% | +0.599% | −0.315% |
| E | 15.57 | 12.26 | 12.57 | 19.3 | 25.72 | 18.14 | 12.05 | −0.852% | −0.593% | −3.826% | −0.302% | −0.767% |
| F | 3.54 | 5.88 | 7.18 | 10.94 | 8.69 | 5.94 | 5.67 | −0.764% | −0.293% | +1.431% | −0.212% | +0.268% |

Build both versions with `cargo build --offline --release --locked -p ibex-cli -p ibex-compiler-cli --bin ibex3 --bin ibex3c --features jit -j 4`. We used Rust 1.99.1. All three builds matched byte for byte for each revision. We froze the compiler and inputs across both versions. The switch comparison sets `IBEX_JIT_NO_ASCII_SCAN=1` for the control. Use `--jit --print-fuel` for paired timings and add `--no-lockdown --max-heap-mb 512` for fixed work.

On M6, 465 VM and SSA library tests passed. On Linux x86-64, 1,192 passed across the VM and both SSA configurations. Conformance, real libraries, Test262 core and GC stress passed with and without the JIT. Four additional programs covered range checks, non-ASCII and external strings, method changes, getters, exceptions, different views and buffer resizing. The non-ASCII test also confirmed both loops recompiled after repeated misses. Both Ibex builds in both modes matched Node and Bun on all 197 output lines. They agreed with each other at 30 additional settings per program including finite fuel limits, GC stress and compilation thresholds.

See `arm64AsciiScans` in [the recorded measurements](results-js-engines-m6-jit.json) for the source and input hashes, observations, engine versions, code sizes, load samples, output checks and test sources.

## Initializing direct call frames on macOS ARM64

On December 18, 2026, we compared [8aec5fe4](https://github.com/expo/ibex/commit/8aec5fe44320d01e6910acee1fedefd5bab26f70) against [e2316285](https://github.com/expo/ibex/commit/e2316285082750a22141605721ae334a6e15fecf) on three M6 minis. When one compiled function calls another with up to two arguments, the new code fills up to eight unused registers without a loop. It also simplifies the constructor check and the address calculation for caller metadata. The mobile interpreter builds are unchanged.

### Fixed-work Richards

Across 84 pairs, the change in Richards CPU time was −0.764% (−1.438% to −0.181%). The first 24 pairs gave −1.491% (−4.364% to −0.481%) and the next 60 gave −0.497% (−1.348% to +0.686%). The combined elapsed time change was −0.720% (−1.461% to −0.102%). The instruction count changed by −1.877%. Across all eight fixed inputs the first batch gave −0.535% (−1.176% to −0.293%).

To check whether executable layout affected the comparison, we also built one temporary runner that could emit either version of each sequence. It ran all four combinations in rotating order for 16 rounds on each mini. Each cell compares CPU time against the old sequences in the same runner, over 48 pairs.

| Change within one executable | Richards | EarleyBoyer |
| --- | ---: | ---: |
| Register stores | −1.836% (−4.123% to −0.727%) | −0.970% (−2.049% to +0.712%) |
| Constructor test and address calculation | −1.332% (−3.330% to +0.662%) | −0.260% (−0.636% to +1.624%) |
| Both | −2.360% (−4.135% to −1.134%) | −0.871% (−1.682% to +1.900%) |

A diagnostic build counted 242.9 million interpreter dispatches on DeltaBlue, 143.8 million on RayTrace and 4.2 million on Richards with the JIT enabled. We tried three changes to property dispatch and six to compiled calls. Each pilot used one machine, 14 app pairs and either four or six pairs on DeltaBlue, EarleyBoyer, RayTrace and Richards. Negative values mean less CPU time or fewer instructions. We chose the version that initializes four slots at each end and simplifies both entry operations (`tails`) because it saved the most instructions on Richards. Short timings varied considerably.

| Pilot | Mini | 13 apps CPU | Four inputs CPU | Richards CPU | Richards instructions |
| --- | ---: | ---: | ---: | ---: | ---: |
| direct | D | +0.622% | +2.224% | +0.165% | +0.015% |
| chain | E | −1.151% | +3.396% | +2.734% | +0.044% |
| resume | F | +0.276% | +0.292% | −1.291% | −0.060% |
| four | D | +0.168% | +0.031% | −0.296% | −1.065% |
| eight | E | −1.105% | −1.146% | −0.524% | −1.382% |
| two | F | −0.198% | +0.424% | +0.885% | −0.535% |
| front | D | −0.001% | +0.978% | +1.199% | −1.566% |
| tails | E | +1.495% | −0.248% | +0.006% | −1.876% |
| strip | F | −0.631% | +4.786% | +3.967% | −0.512% |

In a separate diagnostic run we disabled both the call filter and the ARM retry filter. The JIT compiled the same sequence of function IDs on each of DeltaBlue, RayTrace and Richards. Eight rounds on one mini per input showed no clear CPU gain from disabling both filters.

### Results against Bun 1.4.5 and Node 26.15.1

Ibex led both peers on two of eight timed V8-v7 tests (RegExp, NavierStokes). Scores are medians over nine runs per engine, with three rotations per mini. Higher scores are better. The change columns compare the two Ibex builds. The timed comparison used six pairs and every score interval included zero. Fixed CPU and instruction counts use the same amount of work in both builds. A dash means no counter sample.

| V8-v7 | Ibex JIT | Bun | Node | Paired score change | Fixed CPU | Instructions |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Richards | 7,029 | 82,600 | 64,758 | +4.799% (−20.483% to +21.978%) | −1.491% (−4.364% to −0.481%) | −1.877% |
| DeltaBlue | 10,731 | 101,438 | 164,078 | −6.466% (−12.480% to +31.010%) | +0.085% (−0.851% to +0.729%) | −0.629% |
| Crypto | 29,386 | 102,542 | 71,568 | −0.073% (−23.835% to +13.536%) | −0.265% (−2.952% to +1.063%) | — |
| RayTrace | 24,050 | 246,342 | 187,883 | +5.939% (−24.271% to +63.754%) | −0.433% (−2.425% to +0.401%) | −0.394% |
| EarleyBoyer | 21,411 | 115,605 | 132,112 | +0.142% (−21.369% to +34.672%) | −0.999% (−2.191% to +0.488%) | −0.881% |
| RegExp | **35,620** | 29,366 | 21,547 | −2.682% (−31.308% to +11.446%) | −0.856% (−1.150% to −0.579%) | — |
| Splay | 34,348 | 46,664 | 30,950 | −2.147% (−13.995% to +14.207%) | +0.026% (−0.775% to +0.695%) | −0.449% |
| NavierStokes | **84,652** | 53,910 | 63,812 | −0.404% (−2.416% to +57.714%) | −0.543% (−1.901% to +0.448%) | — |
| Score | 24,372 | 80,597 | 73,663 | +0.241% (−16.135% to +23.621%) | — | — |

Application cells list Ibex JIT / Bun / Node in ms. Lower is better. We used the median of three host medians with 48 samples per standalone app and 36 per additional app on each host. Ibex led both on 3/13 plus 1 tied in-app timings and 8/13 whole-process timings. The repeat gave 3/13 plus 1 tied and 8/13 respectively.

| Application | Execution | Execution repeat | Whole process | Whole process repeat |
| --- | ---: | ---: | ---: | ---: |
| `react-tsx-native` | 9 / 7 / 15 | 7 / 5 / 9 | 12.556 / 16.407 / 44.461 | 8.787 / 10.805 / 29.865 |
| `react-dom-ssr` | 19 / 12.5 / 16 | 16 / 10 / 13 | 24.202 / 23.595 / 44.027 | 19.581 / 18.93 / 36.173 |
| `edge-api-hono` | 3 / 3 / 3.5 | 3 / 3 / 3 | 5.153 / 9.107 / 24.314 | 4.898 / 8.797 / 23.061 |
| `graphql-engine` | 21 / 16.5 / 15 | 20 / 14 / 14 | 26.303 / 29.397 / 42.532 | 24.587 / 25.173 / 39.165 |
| `search-etl-minisearch` | 19 / 18 / 24 | 18 / 15 / 19 | 21.553 / 23.743 / 47.142 | 19.706 / 20.863 / 40.159 |
| `css-linter-postcss` | 16 / 9 / 9 | 14.5 / 9 / 9 | 19.341 / 16.947 / 35.013 | 17.903 / 16.773 / 32.298 |
| `prettier-format-js` | 60.5 / 39 / 40 | 73 / 45.5 / 41 | 69.11 / 55.009 / 72.325 | 81.913 / 63.653 / 76.877 |
| `async-sse-pipeline` | 4 / 3 / 4 | 4 / 3 / 4 | 7.435 / 11.068 / 30.683 | 6.57 / 9.861 / 27.478 |
| `protocols-msgpack-xml-csv` | 33 / 16 / 18.5 | 36.5 / 17 / 19 | 37.654 / 24.962 / 45.057 | 41.123 / 26.461 / 46.499 |
| `spatial-delaunay-rbush` | 19.5 / 13 / 15 | 17 / 12 / 14 | 23.088 / 21.067 / 42.094 | 19.868 / 19.58 / 39.243 |
| `exact3-shop-page` | 0.157 / 0.186 / 0.297 | 0.216 / 0.219 / 0.309 | 4.584 / 9.332 / 26.661 | 6.15 / 11.768 / 30.757 |
| `server-access-log` | 0.378 / 0.469 / 0.78 | 0.36 / 0.452 / 0.676 | 8.607 / 14.364 / 37.453 | 8.107 / 14.309 / 35.003 |
| `server-position-feed` | 0.723 / 0.785 / 1.023 | 0.589 / 0.721 / 0.737 | 11.808 / 17.43 / 39.397 | 9.776 / 16.665 / 34.109 |

Mini D reached a one-minute load average of 22.06 during the peer runs. The following sensitivity check repeats the first comparison while omitting one machine at a time. The last column counts individual wins that hold in all four calculations.

| Wins over both peers | All | Without D | Without E | Without F | Consistent wins |
| --- | ---: | ---: | ---: | ---: | ---: |
| V8-v7 | 2 | 2 | 2 | 2 | 2 |
| In-app | 3 | 3 | 3 | 3 | 3 |
| Whole process | 8 | 9 | 9 | 8 | 8 |

### Paired runs and checks

Adding CPU time across the 13 apps within each round gave 0.17% less CPU time across 216 pairs. Elapsed time changed by −0.030% (−0.194% to +0.123%). Each mini ran two batches of 36 rounds. We shuffled inputs and reversed the order of the two builds every other round. Intervals are 95% bootstrap limits for median paired changes, without adjustment for multiple comparisons. Counter runs used six more pairs per app and four per measured fixed workload on each mini.

| Workload | First batch CPU | Second batch CPU | Combined CPU | Instructions |
| --- | ---: | ---: | ---: | ---: |
| `react-tsx-native` | +0.043% (−0.357% to +0.652%) | +0.549% (−0.230% to +1.382%) | +0.332% (−0.154% to +0.671%) | +0.007% |
| `react-dom-ssr` | −0.333% (−0.682% to −0.039%) | −0.384% (−1.052% to +0.987%) | −0.351% (−0.679% to −0.029%) | −0.042% |
| `edge-api-hono` | −0.724% (−1.116% to −0.200%) | −0.520% (−1.313% to +1.682%) | −0.662% (−0.963% to −0.089%) | −0.079% |
| `graphql-engine` | −0.206% (−0.450% to −0.004%) | −0.366% (−1.218% to +0.182%) | −0.241% (−0.482% to −0.008%) | +0.018% |
| `search-etl-minisearch` | −0.036% (−0.356% to +0.359%) | +0.138% (−0.745% to +1.042%) | +0.005% (−0.433% to +0.432%) | +0.033% |
| `css-linter-postcss` | −0.167% (−0.658% to +0.113%) | −0.005% (−0.620% to +1.147%) | −0.139% (−0.498% to +0.153%) | +0.018% |
| `prettier-format-js` | −0.236% (−0.395% to +0.068%) | −0.142% (−0.705% to +0.156%) | −0.206% (−0.377% to +0.032%) | +0.071% |
| `async-sse-pipeline` | −0.449% (−0.719% to +0.202%) | −0.056% (−2.013% to +0.801%) | −0.351% (−0.761% to +0.167%) | −0.060% |
| `protocols-msgpack-xml-csv` | −0.187% (−0.474% to +0.287%) | +0.059% (−1.100% to +0.712%) | −0.145% (−0.474% to +0.304%) | +0.037% |
| `spatial-delaunay-rbush` | −0.034% (−0.235% to +0.230%) | +0.296% (−0.256% to +1.213%) | +0.094% (−0.122% to +0.388%) | −0.033% |
| `exact3-shop-page` | +0.102% (−0.776% to +0.964%) | −1.102% (−3.926% to +0.937%) | −0.257% (−1.110% to +0.659%) | +0.166% |
| `server-access-log` | +0.077% (−0.675% to +0.454%) | +0.510% (−0.584% to +3.091%) | +0.217% (−0.256% to +0.574%) | −0.004% |
| `server-position-feed` | +0.080% (−0.187% to +0.443%) | −0.461% (−1.647% to +0.399%) | −0.014% (−0.324% to +0.276%) | −0.171% |
| `total` | −0.132% (−0.223% to −0.016%) | −0.185% (−0.549% to +0.169%) | −0.167% (−0.232% to −0.022%) | — |

The machines were shared. The first four columns after the host give peak one-minute load averages. The other columns show CPU changes by mini.

| Mini | First | Second | Peers | Peers repeat | Richards first | Richards second | Apps first | Apps second |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| D | 7.05 | 5.3 | 22.06 | 6.55 | −1.475% | +0.058% | −0.112% | +0.192% |
| E | 4.32 | 3.8 | 9.01 | 12.68 | −0.444% | −0.344% | −0.170% | −0.185% |
| F | 13.47 | 10.81 | 8.44 | 7.2 | −7.204% | −1.060% | −0.335% | −0.826% |

Build with `cargo build --offline --release --locked -p ibex-cli -p ibex-compiler-cli --bin ibex3 --bin ibex3c --features jit -j 4`. All three builds matched for each version. The two runners were both 4,592,912 bytes. The compiler and inputs stayed fixed. Paired runs used `--jit --print-fuel`, adding `--no-lockdown --max-heap-mb 512` for fixed workloads. Every result and fuel count matched.

On M6, 466 VM and SSA library tests passed, including a test that executes the emitted stores with guard slots at both ends of the window. Linux x86-64 passed 1,192 tests across the VM and both SSA configurations. Conformance, real libraries, Test262 core and GC stress passed with and without the JIT. Four more programs exercised missing arguments, recursion, method replacement, exceptions and varying parameter counts. Both builds in both modes matched Node and Bun. Ibex also agreed across 30 extra settings per program covering fuel, a timeout, GC stress and compilation thresholds.

The four general programs showed no compiled calls in their default traces. A fifth program at compilation threshold four alternated between passing a box and leaving the parameter missing in the same reused window. It passed the same 30 settings. We found the four paired stores in the compiled caller. The sequence disappeared with either `IBEX_JIT_NO_ARM_FILL=1` or `IBEX_JIT_NO_ARM_ENTRY=1`. All three runs matched in output and fuel. Six ARM64 tests also passed with GC stress enabled.

See `arm64DirectCallWindows` in [the recorded measurements](results-js-engines-m6-jit.json) for input hashes, pilot descriptions, samples, load averages and test sources.

## Writing sibling leaves together on macOS ARM64

On December 18, 2026, we compared [7b114be1](https://github.com/expo/ibex/commit/7b114be15d1a580d1436ff768b8ff3e0713e5a48) against [8848d64e](https://github.com/expo/ibex/commit/8848d64e15c257e44659fc7ec5f81b0c5ffc7504) on three M6 minis. When the JIT recognizes a complete binary tree of two-field records, Ibex writes each pair of leaves and their parent together. Since the root is the last record in each subtree, the writer can locate the left sibling by subtracting a known distance. This removes the temporary stack. The change applies to the opt-in macOS ARM64 JIT.

### Tree construction and follow-up measurements

Across 84 initial pairs, fixed-work Splay showed 1.02% less CPU time. The first 24 pairs gave +0.102% (−1.951% to +2.237%) and the next 60 gave −1.244% (−2.553% to −0.654%). The first 24 RayTrace pairs gave +2.276% (+1.190% to +4.276%). To check both results we ran 108 more pairs on each input, followed by another 240 on Splay. The 108-pair CPU changes were −1.357% (−1.651% to −0.896%) on Splay and +0.365% (+0.098% to +0.883%) on RayTrace. The next 240 pairs on Splay gave −1.294% (−1.516% to −0.912%). Before the final comparison, the pooled CPU changes were −1.289% (−1.455% to −1.000%) for Splay and +0.689% (+0.235% to +1.358%) for RayTrace.

We then rotated both builds and two earlier pilots for another 60 rounds per workload. The table below pools every pair of release runs and also shows the results without the busiest mini.

| Fixed workload | Pairs | CPU | CPU without E | Elapsed |
| --- | ---: | ---: | ---: | ---: |
| Splay | 492 | −1.223% (−1.449% to −0.995%) | −1.157% (−1.513% to −0.841%) | −1.223% (−1.485% to −0.987%) |
| RayTrace | 192 | +0.327% (−0.071% to +0.744%) | +0.365% (−0.035% to +0.881%) | +0.233% (−0.150% to +0.682%) |

The four-way comparison gave the following CPU changes against the original build. The row marked `picked` is the release. The `stride` pilot uses pairs and the `unrolled` pilot uses groups of four. The two release executables compiled the same functions on both inputs. With the metadata in function headings omitted, their HIR traces matched on each mini. RayTrace did not compile a tree entry. The sign changed in the last batch, and the pooled interval for RayTrace includes zero. We cannot establish whether the new build slowed RayTrace.

| Last 60 rounds | Splay | RayTrace |
| --- | ---: | ---: |
| picked | −1.087% (−2.307% to −0.219%) | −1.175% (−3.449% to +0.013%) |
| stride | −0.646% (−1.473% to +0.071%) | −0.083% (−2.867% to +1.206%) |
| unrolled | −0.594% (−1.624% to +0.155%) | −0.619% (−2.254% to −0.229%) |

A separate diagnostic executable contained both writers. We selected one before reservation with a cached environment setting. Across 288 pairs Splay CPU changed by −0.853% (−1.224% to −0.462%). This control keeps the rest of the binary fixed. It does not enter the release comparison.

Before choosing the change, we disabled one existing optimization at a time in the previous release on mini E. Splay CPU changed by +6.967% (+6.428% to +8.075%) without two-layout reads, +22.275% (+21.600% to +25.549%) with only nursery reservations for these trees, and +80.993% (+79.974% to +83.593%) without tree compilation. We tested pairs and groups of four, first retaining the temporary stack and then computing sibling addresses. In 90 rounds on E the two stack variants gave −0.681% (−1.017% to −0.455%) and −0.729% (−1.003% to −0.187%). In 120 more rounds the two address variants gave −1.091% (−1.419% to −0.821%) and −0.951% (−1.271% to −0.793%). We chose pairs because the intervals overlap and the four-leaf version needs a special case at depth one.

The pilot table also includes two attempts to simplify reads from objects with two known layouts, a shorter iterator step and a sequence of numeric multiplies. We left those changes out. Pilot binaries were measured separately from the release.

| Pilot | Mini | 13 apps CPU | Splay CPU | Splay instructions |
| --- | ---: | ---: | ---: | ---: |
| twins | D | −0.159% | −0.507% | −1.219% |
| quads | F | +1.435% | −0.382% | −1.701% |
| mask | D | +0.193% | −0.090% | +0.232% |
| cond | F | −0.545% | +0.727% | +1.676% |
| step | D | −1.118% | +0.414% | +0.054% |
| mul | F | +0.388% | +7.600% | +0.037% |
| stride | D | +0.191% | −1.256% | −1.873% |
| unrolled | F | +0.128% | −1.093% | −2.266% |

### Results against Bun 1.4.5 and Node 26.15.1

Ibex led both peers on 2 of eight timed V8-v7 tests (RegExp, NavierStokes). Scores are medians over nine runs per engine, with three rotations per mini. Higher scores are better. The change columns compare the two Ibex builds. The timed comparison used six pairs. The fixed CPU column gives the first 24 pairs on every workload. The Splay and RayTrace table above includes the follow-ups. A dash means no counter sample.

| V8-v7 | Ibex JIT | Bun | Node | Paired score change | Initial fixed CPU | Instructions |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Richards | 8,709 | 77,396 | 86,338 | −0.850% (−25.645% to +43.859%) | −0.516% (−5.313% to +3.190%) | −0.021% |
| DeltaBlue | 11,379 | 145,870 | 209,700 | −7.434% (−37.974% to +22.978%) | −0.467% (−3.935% to +1.685%) | −0.012% |
| Crypto | 36,475 | 133,455 | 97,942 | −4.630% (−20.418% to +12.560%) | −0.565% (−4.228% to +1.843%) | — |
| RayTrace | 34,967 | 330,257 | 243,012 | −18.332% (−30.205% to +9.763%) | +2.276% (+1.190% to +4.276%) | −0.025% |
| EarleyBoyer | 26,696 | 150,661 | 181,931 | −4.852% (−17.707% to +4.484%) | −1.777% (−7.251% to +2.825%) | +0.025% |
| RegExp | **41,450** | 35,458 | 26,119 | −4.809% (−24.758% to +4.206%) | −0.372% (−2.372% to +1.163%) | — |
| Splay | 41,226 | 42,701 | 36,981 | +5.305% (−11.919% to +26.594%) | +0.102% (−1.951% to +2.237%) | −1.868% |
| NavierStokes | **100,764** | 69,748 | 72,199 | +0.806% (−14.653% to +26.991%) | −0.445% (−4.829% to +2.302%) | — |
| Score | 28,218 | 96,074 | 94,261 | −6.478% (−11.716% to +3.946%) | — | — |

Application cells list Ibex JIT / Bun / Node in ms. Lower is better. We used the median of three host medians with 48 samples per standalone app and 36 per additional app on each host. Ibex led both on 3/13 in-app timings and 8/13 whole-process timings. The repeat gave 3/13 plus 1 tied and 8/13 respectively.

| Application | Execution | Execution repeat | Whole process | Whole process repeat |
| --- | ---: | ---: | ---: | ---: |
| `react-tsx-native` | 8 / 7 / 12 | 9 / 7 / 12 | 11.978 / 14.226 / 37.866 | 11.505 / 14.233 / 38.089 |
| `react-dom-ssr` | 16.5 / 11 / 14 | 16 / 10 / 13 | 20.923 / 20.829 / 40.68 | 20.719 / 19.695 / 38.585 |
| `edge-api-hono` | 3 / 4 / 4 | 3 / 3 / 3 | 5.158 / 9.097 / 25.077 | 5.018 / 9.256 / 24.019 |
| `graphql-engine` | 23 / 19 / 17 | 21 / 15 / 14 | 28.262 / 30.523 / 48.052 | 25.575 / 25.829 / 39.81 |
| `search-etl-minisearch` | 19 / 17 / 21.5 | 18 / 15 / 20 | 21.141 / 23.126 / 43.451 | 20.124 / 21.238 / 41.211 |
| `css-linter-postcss` | 15 / 9 / 9 | 14 / 8 / 8 | 18.871 / 17.837 / 35.524 | 16.103 / 14.359 / 29.255 |
| `prettier-format-js` | 65 / 40 / 38 | 58.5 / 36.5 / 35.5 | 73.103 / 56.968 / 70.91 | 66.54 / 52.944 / 69.22 |
| `async-sse-pipeline` | 3 / 2 / 3 | 4 / 3 / 4 | 5.113 / 7.523 / 23.35 | 7.924 / 13.435 / 34.508 |
| `protocols-msgpack-xml-csv` | 30.5 / 14 / 17 | 35.5 / 18 / 20.5 | 34.574 / 23.409 / 43.438 | 40.75 / 28.59 / 50.387 |
| `spatial-delaunay-rbush` | 18 / 12 / 14 | 15 / 11 / 12 | 20.76 / 19.017 / 38.192 | 17.422 / 16.52 / 33.428 |
| `exact3-shop-page` | 0.157 / 0.171 / 0.238 | 0.155 / 0.17 / 0.235 | 4.385 / 8.363 / 23.672 | 4.236 / 8.579 / 23.004 |
| `server-access-log` | 0.331 / 0.34 / 0.545 | 0.338 / 0.354 / 0.569 | 6.465 / 10.101 / 26.76 | 6.875 / 11.493 / 28.575 |
| `server-position-feed` | 0.566 / 0.553 / 0.67 | 0.538 / 0.547 / 0.654 | 8.59 / 12.207 / 28.343 | 8.5 / 12.711 / 27.729 |

One mini had substantial concurrent activity. The following sensitivity check repeats the first comparison while omitting one machine at a time. The last column counts individual wins that hold in all four calculations.

| Wins over both peers | All | Without D | Without E | Without F | Consistent wins |
| --- | ---: | ---: | ---: | ---: | ---: |
| V8-v7 | 2 | 2 | 3 | 2 | 2 |
| In-app | 3 | 2 | 4 | 4 | 2 |
| Whole process | 8 | 8 | 8 | 8 | 8 |

### Paired runs and checks

Total CPU time for the 13 apps changed by +0.094% (−0.119% to +0.265%) across 216 pairs. Elapsed time changed by +0.122% (−0.134% to +0.464%). Each mini ran two batches of 36 rounds. We shuffled inputs and reversed the order of the two builds every other round. Intervals are 95% bootstrap limits for median paired changes, without adjustment for multiple comparisons. Counter runs used six more pairs per app and four per measured fixed workload on each mini.

| Workload | First batch CPU | Second batch CPU | Combined CPU | Instructions |
| --- | ---: | ---: | ---: | ---: |
| `react-tsx-native` | +0.169% (−0.729% to +0.985%) | −0.458% (−1.539% to −0.170%) | −0.251% (−0.878% to +0.119%) | +0.026% |
| `react-dom-ssr` | +0.155% (−1.504% to +0.598%) | +0.278% (−0.500% to +0.551%) | +0.221% (−0.494% to +0.505%) | +0.011% |
| `edge-api-hono` | −0.180% (−0.950% to +2.615%) | −0.183% (−1.343% to +0.730%) | −0.180% (−0.841% to +0.576%) | +0.020% |
| `graphql-engine` | −0.134% (−0.623% to +0.901%) | +0.260% (−0.201% to +0.616%) | +0.057% (−0.230% to +0.599%) | −0.009% |
| `search-etl-minisearch` | −0.149% (−1.169% to +0.452%) | +0.328% (−0.171% to +1.047%) | +0.119% (−0.285% to +0.581%) | −0.001% |
| `css-linter-postcss` | −0.201% (−1.425% to +0.288%) | −0.290% (−0.576% to −0.020%) | −0.290% (−0.619% to +0.033%) | +0.019% |
| `prettier-format-js` | +0.584% (−0.171% to +1.985%) | +0.132% (−0.227% to +0.315%) | +0.198% (−0.017% to +0.463%) | −0.004% |
| `async-sse-pipeline` | +0.033% (−2.053% to +1.289%) | +0.063% (−1.199% to +0.960%) | +0.063% (−1.055% to +0.725%) | −0.255% |
| `protocols-msgpack-xml-csv` | +0.644% (−0.274% to +2.024%) | −0.008% (−0.649% to +0.423%) | +0.302% (−0.225% to +0.567%) | +0.040% |
| `spatial-delaunay-rbush` | +0.544% (−0.107% to +1.520%) | +0.055% (−0.326% to +0.449%) | +0.319% (−0.094% to +0.572%) | −0.045% |
| `exact3-shop-page` | +1.339% (−1.697% to +3.469%) | −0.168% (−1.810% to +1.568%) | +0.222% (−1.349% to +1.760%) | −0.122% |
| `server-access-log` | −0.678% (−1.790% to +0.010%) | −0.474% (−1.148% to +0.418%) | −0.550% (−1.203% to +0.000%) | +0.017% |
| `server-position-feed` | −1.279% (−2.772% to +0.056%) | −0.264% (−0.761% to +0.556%) | −0.397% (−1.088% to +0.070%) | −0.090% |
| `total` | +0.241% (−0.274% to +1.001%) | −0.017% (−0.147% to +0.200%) | +0.094% (−0.119% to +0.265%) | — |

To isolate the cost of existing JIT paths, we ran five configurations of the candidate in a rotating order for 60 rounds per mini. Each column gives the change in CPU time relative to the default JIT. Positive numbers mean disabling that feature took more time. The raw measurements include the exact flags.

| Application | Interpreter | Disable ARM field paths | Disable ARM call paths | Disable ARM iterator paths |
| --- | ---: | ---: | ---: | ---: |
| search-etl-minisearch | +85.923% (+85.265% to +86.661%) | +80.753% (+80.221% to +81.335%) | +12.291% (+11.898% to +12.621%) | +80.367% (+79.394% to +81.181%) |
| css-linter-postcss | +8.569% (+8.225% to +8.971%) | −0.121% (−0.446% to +0.344%) | +10.912% (+10.569% to +11.307%) | −0.164% (−0.501% to +0.316%) |
| edge-api-hono | +4.725% (+4.094% to +5.366%) | −0.161% (−0.882% to +0.720%) | +0.163% (−0.632% to +0.805%) | +0.066% (−0.431% to +0.805%) |

The machines were shared. The first four columns after the host give peak one-minute load averages. The other columns show CPU changes by mini.

| Mini | First | Second | Peers | Peers repeat | Splay first | Splay second | Apps first | Apps second |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| D | 11.41 | 9.4 | 6.96 | 15.13 | −0.827% | −2.108% | +0.105% | +0.016% |
| E | 176.57 | 26.51 | 8.7 | 5.8 | −1.636% | −0.523% | +1.007% | +0.060% |
| F | 18.04 | 9.07 | 15.6 | 8.19 | +2.711% | −1.444% | +0.492% | −0.251% |

Build with `cargo build --offline --release --locked -p ibex-cli -p ibex-compiler-cli --bin ibex3 --bin ibex3c --features jit -j 4`. The control matched on all three minis. D and F built identical candidates. E used a verified copy from D. Both executables occupied 4,592,912 bytes. The compiler, app bundles and bytecode were frozen. Every fixed run and application pair checked the result and fuel. Omitting E gave +0.052% (−0.247% to +0.379%) for total app CPU.

On macOS ARM64, 467 VM and SSA library tests passed. The new test mutates every leaf at all five supported depths in both field orders and compares the output and fuel pauses against the interpreter. Linux x86-64 passed 1192 library tests. On mini E, conformance, real libraries and Test262 Core passed with and without JIT. Conformance and real libraries also passed in both modes with GC stress.

Four further programs covered mutation, reversed fields, retained trees and fallback after coercion or replacement of a global. Their complete outputs matched Node and Bun. Both Ibex builds in interpreter and JIT modes agreed on output, exit and fuel across 30 configurations per program. The Linux runner reproduced the full outputs and fuel totals. Only one of the four original programs compiled the tree entry. We changed the zero comparison from `===` to `==` in the other three to keep the equality and branch separate. All four programs then compiled the entry and passed the same 30 configurations. We also [adjusted the Rust test](https://github.com/expo/ibex/commit/95955825f528cb2124aed4328f44424ec2735ebc) to use the separate equality and branch, verified tree compilation by tracing both field orders, and repeated the SSA suite.

See `arm64PostorderPairs` in [the recorded measurements](results-js-engines-m6-jit.json) for input hashes, pilot descriptions, samples, load averages and test sources.

## Numeric Map lookups on ARM64

On three shared M6 minis, [540cde06](https://github.com/expo/ibex/commit/540cde06e778f662262ddc1437539e9563e72253) used **1.25% less process CPU time on MiniSearch** than [e0fd5a94](https://github.com/expo/ibex/commit/e0fd5a94793dadae92517acc3f782f36f680f5b0). The median instruction count changed by −2.091%. Total CPU across the 13 apps changed by −0.293% (−0.354% to −0.208%) over 216 paired rounds. The eight fixed workloads together changed by +0.815% (+0.140% to +1.758%) over 48 paired rounds.

A separate instrumented run on `5d6ed194` counted 359,100 calls through the checked Map and Set helper in MiniSearch. Of 293,839 numeric calls, 80,005 reached the general lookup. A nonnegative small integer miss can now continue directly into the numeric search using the entries already checked. On macOS ARM64, dispatch also inlines the checked lookup for a cached one-argument native Map method. A hint from another Map or an earlier iteration must still match a live key. See [the lookup rules](../llp/0032.003-method-getter-inlining-loop-precision-and-osr.rfc.md).

| MiniSearch | Pairs | CPU change | Process wall change |
| --- | ---: | ---: | ---: |
| First suite | 108 | −1.166% (−1.380% to −0.964%) | −0.975% (−1.376% to −0.498%) |
| Second suite | 108 | −1.066% (−1.534% to −0.563%) | −1.422% (−2.009% to −0.531%) |
| MiniSearch alone | 600 | −1.413% (−1.717% to −1.132%) | −1.316% (−1.917% to −0.918%) |
| Four-app repeat | 540 | −1.232% (−1.330% to −1.126%) | −1.253% (−1.433% to −1.079%) |
| Combined | 1,356 | −1.254% (−1.340% to −1.158%) | −1.258% (−1.405% to −1.083%) |

Leaving out each mini in turn, the median MiniSearch CPU reduction ranged from 1.21% to 1.31%. A diagnostic executable switched between three paths at startup. Across 675 rounds, continuing the numeric probe changed CPU by −0.652% (−0.788% to −0.492%) against restarting the lookup. Adding the inline check changed CPU by −1.314% (−1.500% to −1.135%) against continuation alone. Together they changed CPU by −1.946% (−2.113% to −1.796%) against restarting. This comparison holds binary layout fixed. All modes include the shared numeric search and diagnostic branches.

### Checks for slower workloads

The extra comparisons used 540 pairs per app and 48 pairs per fixed workload. The last column compares both changes enabled and disabled in one executable over 270 pairs per app and 48 per fixed workload. The two suites and four-app repeat together gave −0.369% (−0.494% to −0.270%) for protocol parsing.

| Workload | Two suites | Extra pairs | Combined | Same executable |
| --- | ---: | ---: | ---: | ---: |
| css-linter-postcss | +0.447% (+0.220% to +0.819%) | +0.393% (+0.274% to +0.516%) | +0.415% (+0.294% to +0.525%) | +0.054% (−0.087% to +0.211%) |
| edge-api-hono | +0.177% (−0.383% to +0.612%) | +0.021% (−0.249% to +0.278%) | +0.057% (−0.167% to +0.272%) | −0.043% (−0.302% to +0.283%) |
| fixed-richards | +1.404% (+0.261% to +2.478%) | +0.598% (−1.340% to +2.738%) | +0.938% (−0.192% to +2.139%) | +0.080% (−0.648% to +0.860%) |
| fixed-eb | +0.677% (+0.259% to +1.712%) | +0.979% (−0.148% to +4.476%) | +0.736% (+0.294% to +1.783%) | −0.048% (−1.857% to +1.375%) |

Across the release pairs, EarleyBoyer used 0.74% more CPU and PostCSS used 0.42% more. The intervals for the same-executable tests both included zero. The earlier profiling build recorded four string lookups through this helper in PostCSS, all for Set.has. Its instruction count changed by +0.067% in the release comparison. Richards and EarleyBoyer changed by −0.013% and +0.000% respectively. These results leave the cause of the timing differences open.

The timed comparison of the two Ibex builds gave −15.257% (−27.430% to +2.780%) for the overall score in six pairs. The range of scores within a build was wide on the shared minis. The engine comparison below used a separate set of runs.

### Smaller implementation and Linux results

The smaller build kept the numeric continuation and the original dispatch code. On M6 its 108 app rounds changed total CPU by −0.144% (−0.214% to −0.057%) and its 24 fixed rounds by −0.111% (−0.714% to +0.850%). In a further 360 rounds rotating all three builds, the smaller build changed MiniSearch CPU by −0.670% (−1.044% to −0.312%) and PostCSS by +0.023% (−0.401% to +0.292%) against the control. The inline version gave −1.146% (−1.475% to −0.844%) and +0.234% (−0.193% to +0.630%) against the same control. The smaller build led Bun and Node on 2/8 V8-v7 scores, 3/13 in-app timings and 8/13 whole-process timings in a separate comparison.

On 450b, an AMD Ryzen 5 3600 running Linux, total CPU for the ten standalone apps changed by +0.077% (+0.010% to +0.147%) with the inline build and by +0.447% (+0.400% to +0.492%) with the smaller build. These figures combine 48 rounds on CPU 4 and 48 on CPU 2 using the M6 bytecode. The inline dispatch path only compiles on macOS ARM64. Both builds change the numeric search on Linux. For the inline build, MiniSearch changed by −0.358% (−0.513% to −0.131%), GraphQL by +0.336% (+0.181% to +0.515%) and Prettier by +0.358% (+0.231% to +0.420%).

We kept the inline version. It produced the larger MiniSearch gain in the direct comparison and the smaller Linux slowdown. The smaller build had a better point estimate for fixed V8-v7 CPU. Both implementations beat Bun and Node on the same two V8-v7 tests. [The regression issue](../issues/20261218-recover-cpu-time-on-workloads-outside.md) tracks the costs on other workloads.

### Engine results after the Map change

The V8-v7 columns give median scores from nine runs per engine, with higher scores better. The CPU column compares the two Ibex commits on identical fixed work. Engine order rotated across three rounds per host.

| V8-v7 | Ibex JIT | Bun 1.4.5 | Node 26.15.1 | Fixed CPU change |
| --- | ---: | ---: | ---: | ---: |
| Richards | 8,225 | 80,457 | 80,016 | +1.404% (+0.261% to +2.478%) |
| DeltaBlue | 11,736 | 129,314 | 170,644 | −0.034% (−0.764% to +0.686%) |
| Crypto | 36,724 | 148,325 | 77,954 | −0.032% (−1.049% to +0.417%) |
| RayTrace | 30,087 | 292,296 | 204,237 | −0.170% (−0.928% to +1.017%) |
| EarleyBoyer | 27,468 | 142,185 | 157,277 | +0.677% (+0.259% to +1.712%) |
| RegExp | **47,779** | 40,266 | 21,547 | −0.110% (−0.733% to +0.097%) |
| Splay | 44,942 | 65,062 | 28,489 | +0.419% (−0.743% to +0.962%) |
| NavierStokes | **111,152** | 69,827 | 65,824 | +0.073% (−0.639% to +0.492%) |
| Score | 30,560 | 100,347 | 82,510 | — |

Each timing below is in milliseconds. The Ibex columns use the JIT build. Bold Ibex values beat both peers. Take the median of three host medians using 48 samples per standalone app and 36 per additional app on each host. The last column compares the two Ibex commits over 216 pairs. Ibex led on 3/13 in-app timings with one additional tie, and on 8/13 whole-process timings. The repeat gave 5/13 and 8/13 respectively. MiniSearch took 26 ms in both batches. Bun took 25 ms and 27 ms, so the lead changed hands.

| App | Ibex | Bun | Node | Ibex wall | Bun wall | Node wall | CPU change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 6 | 5 | 9 | **8.4133** | 10.0704 | 29.2633 | +0.196% (−0.037% to +0.513%) |
| react-dom-ssr | 16 | 10 | 13 | 20.0213 | 18.6533 | 36.6205 | −0.060% (−0.296% to +0.194%) |
| edge-api-hono | 3 | 3 | 3 | **5.1619** | 9.2307 | 23.8602 | +0.177% (−0.383% to +0.612%) |
| graphql-engine | 21 | 16.5 | 15 | **26.1302** | 28.093 | 41.8033 | −0.112% (−0.287% to +0.016%) |
| search-etl-minisearch | 26 | 25 | 33 | **29.8017** | 34.4214 | 62.2055 | −1.106% (−1.314% to −0.929%) |
| css-linter-postcss | 18 | 9 | 10 | 21.4568 | 17.3228 | 35.938 | +0.447% (+0.220% to +0.819%) |
| prettier-format-js | 56.5 | 33.5 | 31.5 | 64.026 | 46.7388 | 60.897 | −0.085% (−0.379% to +0.083%) |
| async-sse-pipeline | 4 | 3 | 4 | **6.6476** | 9.4825 | 29.9129 | +0.052% (−0.475% to +0.476%) |
| protocols-msgpack-xml-csv | 35 | 18 | 21.5 | 38.92 | 27.2328 | 48.7384 | −0.393% (−0.577% to −0.184%) |
| spatial-delaunay-rbush | 20 | 14 | 16 | 22.8491 | 21.5224 | 42.3942 | −0.266% (−0.551% to +0.000%) |
| exact3-shop-page | **0.227** | 0.236 | 0.34 | **5.867** | 11.345 | 32.317 | −0.949% (−1.948% to −0.130%) |
| server-access-log | **0.418** | 0.469 | 0.698 | **8.459** | 13.169 | 35.211 | −0.433% (−0.980% to −0.116%) |
| server-position-feed | **0.576** | 0.581 | 0.708 | **9.141** | 13.124 | 30.723 | −0.213% (−0.625% to +0.104%) |

### Reproduction and checks

Use Rust 1.99.1 and `cargo build --offline --release --locked -p ibex-cli -p ibex-compiler-cli --bin ibex3 --bin ibex3c --features jit -j 4` on macOS 27.3 arm64. All three minis produced the same binary hash for each revision. The control includes the typed AOT merge in PR 121. The subsequent Android report changed no code used in these runs. The comparison used Node 26.15.1 and Bun 1.4.5 on ARM64. Each engine evaluated the V8 suite as a classic script. Freeze bytecode across builds and run `ibex3 --jit --print-fuel` in fresh processes, adding `--no-lockdown --max-heap-mb 512` for V8-v7. For app comparisons use [real-apps.mjs](real-apps.mjs) and [run.mjs](run.mjs) with the same compiler and dependencies.

Randomize starting order and reverse it in adjacent pairs. Report median paired percentage changes with 95% percentile bootstrap intervals over pairs, 4,000 resamples and seed 6062. The intervals are exploratory and do not adjust for multiple comparisons or shared host load. The [raw data](results-js-engines-m6-jit.json) under `arm64MapNumericProbes` include host load, hashes, pilot runs, repeat timings and the diagnostic patch.

Outputs and fuel matched on every paired input. Four mutation and key tests matched Node and Bun. Both Ibex builds in interpreter and JIT modes agreed under 30 settings per program, including fuel limits, collection stress and different compilation thresholds. On M6, 264 VM, 206 SSA and 20 collection tests passed along with conformance, real libraries, Test262 core and stress runs. On x86-64 Linux, 261 VM tests and 934 SSA tests passed. All 20 collection tests passed with and without JIT support.

## Numeric field stores and constructor links on ARM64

Compare [58f18315](https://github.com/expo/ibex/commit/58f18315554a2eec5f18d649e3c976e0596a90f6) with [d085cfaa](https://github.com/expo/ibex/commit/d085cfaad3f64eade567e819f8804ebdfa55daad) on three shared M6 minis. Negative time changes favor the new build. The fixed inputs keep the amount of JavaScript work constant. The timed V8-v7 harness instead counts iterations completed in a time window.

### Time spent on the two targeted workloads

| Fixed workload | CPU time | Elapsed time | D CPU | E CPU | F CPU | Instructions |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Richards | −2.465% (−3.105% to −1.321%) | −2.211% (−3.032% to −1.120%) | −1.691% | −2.135% | −2.711% | −3.410% |
| EarleyBoyer | −2.741% (−3.703% to −2.156%) | −2.591% (−3.263% to −1.840%) | −2.892% | −3.468% | −2.304% | −2.238% |

Richards sent 39,805,926 small integers through the general helper in 44,757,874 successful slot writes. The JIT now stores exact signed 29-bit values directly. A negative zero, fractional result or out-of-range value still goes to the packer. EarleyBoyer used the direct constructor on 32,632,361 of 32,634,827 calls to the two-field helper. It now tests aligned object and string links and null before numeric conversion. The counts come from separate untimed runs.

Each host ran two batches of eight fixed rounds and 36 application rounds. The table above includes a further 20 pairs per mini for each target. The tables below use only the two complete batches. Total CPU time changed by −1.623% across the eight fixed workloads and −0.129% across the 13 applications.

Workload size stayed constant in the paired runs. In the separate timed comparison, the same control scored 22,964 and 34,784 on D. The two candidate scores there were 32,421 and 34,329. The six timed pairs give a noisy estimate on shared hardware. Use the fixed-work results and retired instructions to assess the code changes.

### Full paired comparison

| Fixed workload | First CPU | Repeat CPU | Pooled CPU | Instructions | Timed score change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | −3.092% | −2.742% | −2.832% (−3.411% to −1.851%) | −3.410% | +21.613% |
| DeltaBlue | −1.891% | −2.173% | −1.966% (−2.603% to −1.387%) | −1.726% | +6.858% |
| Crypto | −0.711% | −0.857% | −0.828% (−1.350% to −0.190%) | — | −5.030% |
| RayTrace | +0.942% | +2.213% | +1.726% (−0.114% to +3.754%) | +0.038% | +20.800% |
| EarleyBoyer | −2.392% | −3.063% | −2.660% (−4.487% to −1.940%) | −2.238% | +4.059% |
| RegExp | −0.503% | −1.840% | −0.703% (−1.879% to +0.131%) | — | +14.980% |
| Splay | −0.658% | +0.252% | −0.367% (−1.308% to +0.219%) | −0.713% | +15.503% |
| NavierStokes | +0.334% | −0.178% | +0.241% (−0.977% to +0.911%) | — | +21.727% |

| Application | First CPU | Repeat CPU | Pooled CPU | Pooled elapsed | Instructions |
| --- | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | +0.059% | −0.287% | −0.108% (−0.624% to +0.382%) | −0.299% (−1.130% to +0.269%) | +0.016% |
| react-dom-ssr | +0.475% | −0.316% | +0.061% (−0.359% to +0.527%) | +0.077% (−0.441% to +0.686%) | −0.036% |
| edge-api-hono | −0.793% | +0.328% | −0.106% (−1.131% to +0.801%) | +0.367% (−0.741% to +1.252%) | −0.122% |
| graphql-engine | +0.141% | +0.226% | +0.172% (−0.213% to +0.704%) | +0.198% (−0.178% to +0.659%) | −0.008% |
| search-etl-minisearch | −0.475% | +0.157% | −0.236% (−0.680% to +0.280%) | −0.036% (−0.429% to +0.753%) | −0.002% |
| css-linter-postcss | −1.081% | −0.588% | −0.850% (−1.667% to −0.269%) | −1.151% (−1.832% to −0.361%) | −0.158% |
| prettier-format-js | −0.720% | −0.008% | −0.446% (−0.813% to +0.010%) | −0.577% (−1.073% to −0.000%) | −0.008% |
| async-sse-pipeline | +0.102% | +0.818% | +0.421% (−0.357% to +1.180%) | −0.438% (−1.701% to +0.667%) | −0.039% |
| protocols-msgpack-xml-csv | +0.214% | −0.155% | +0.070% (−0.458% to +0.647%) | +0.082% (−0.423% to +0.521%) | −0.071% |
| spatial-delaunay-rbush | +0.072% | +0.065% | +0.070% (−0.338% to +0.495%) | +0.112% (−0.585% to +0.606%) | −0.087% |
| exact3-shop-page | −1.437% | −0.050% | −0.801% (−1.797% to +0.822%) | −0.905% (−1.887% to +0.506%) | −0.325% |
| server-access-log | +0.235% | −0.150% | +0.104% (−0.733% to +0.778%) | +0.170% (−0.749% to +0.997%) | +0.070% |
| server-position-feed | −0.235% | +0.078% | −0.183% (−0.405% to +0.513%) | +0.198% (−0.659% to +0.697%) | +0.010% |
| total | −0.114% | −0.149% | −0.129% (−0.440% to +0.013%) | −0.177% (−0.584% to +0.060%) | — |

The pooled estimates use 48 pairs per fixed workload and 216 pairs per application. Parentheses show central 95% bootstrap intervals over paired rounds with 4,000 resamples. For totals, sum process times within each round before computing the ratio. Instruction counts come from separate alternating runs using macOS `time -lp`. A dash means no counter sample. The timed score column uses six pairs across the three hosts. Higher scores are better. The largest one-minute load averages during the recorded phases were 11.71 on D, 12.33 on E and 12.66 on F. Individual intervals are exploratory and unadjusted for multiple comparisons.

### RayTrace follow-up

RayTrace took 2.21% more CPU time in the second batch. The three hosts then rotated the control, both individual trials and the combined release through all four positions for 20 rounds per host. The individual trials used the original screening binaries. They approximate each change before the final code cleanup.

| Build relative to control | CPU time | Elapsed time | Instructions | D CPU | E CPU | F CPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Numeric trial | −0.505% (−1.612% to +0.702%) | −0.806% (−2.301% to +1.443%) | +0.005% | −1.588% | +0.598% | −0.577% |
| Constructor trial | +1.117% (−0.379% to +2.484%) | +1.374% (−0.636% to +3.358%) | +0.008% | +1.220% | +1.478% | +0.421% |
| Combined release | +0.668% (−0.317% to +1.695%) | +0.085% (−0.513% to +1.760%) | −0.002% | +0.609% | +0.592% | +1.100% |

Across the first 108 release pairs, RayTrace CPU time changed by +1.010% (+0.276% to +1.771%) and elapsed time by +0.954% (−0.218% to +1.890%). The extra rounds were selected after seeing the earlier results.

As a further check, each mini ran 16 more rotating rounds with the same two releases and both with `IBEX_JIT_NO_SLOT_REF=1`. The ordinary CPU difference was +0.438% (−0.045% to +1.006%). With the switch it was +0.544% (+0.031% to +0.762%). Dividing the ordinary time ratio by the switched ratio within each round gave −0.217% (−0.553% to +0.525%). The switch also disables reference and constant stores in the control. Across all 156 release pairs the CPU change was +0.768% (+0.292% to +1.127%) and the elapsed time change was +0.557% (−0.020% to +1.076%). [RayTrace regression](../issues/20261218-recover-raytrace-cpu-time-after-macos.md)

### Ibex against Bun 1.4.5 and Node 26.15.1

Each mini ran three rotations of the engines with the V8-v7 classic script. The table gives the median of nine scores per engine. Bold Ibex values beat both peers.

| V8-v7 | Ibex | Bun | Node |
| --- | ---: | ---: | ---: |
| Richards | 7,664 | 81,452 | 93,395 |
| DeltaBlue | 10,731 | 105,392 | 187,378 |
| Crypto | 29,657 | 110,428 | 77,976 |
| RayTrace | 26,169 | 252,040 | 172,121 |
| EarleyBoyer | 20,816 | 120,423 | 121,954 |
| RegExp | **34,037** | 30,852 | 20,981 |
| Splay | 33,892 | 44,577 | 31,280 |
| NavierStokes | **82,659** | 62,266 | 65,972 |
| Score | 24,938 | 81,468 | 74,699 |

For applications, take the median of host medians in milliseconds. Each batch used 48 samples per standalone application and 36 per additional application per host. Lower times are better. Ties use the reported timing precision.

**In-app time.** Ibex led on 2/13 plus 2 tied and 3/13 plus 1 tied on repeat. Ibex led both times on server-access-log, server-position-feed.

| Application | Ibex | Bun | Node | Ibex repeat | Bun repeat | Node repeat |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 9 | 7 | 12.5 | 9 | 7 | 17 |
| react-dom-ssr | 20 | 13 | 17 | 17.5 | 11 | 14 |
| edge-api-hono | 4 | 4 | 4 | 3 | 3 | 3 |
| graphql-engine | 25 | 20 | 20 | 21 | 16 | 15 |
| search-etl-minisearch | 23 | 22 | 28 | 21 | 19 | 25 |
| css-linter-postcss | 17 | 10 | 10.5 | 15 | 9 | 9 |
| prettier-format-js | 64 | 39.5 | 39 | 67 | 42 | 41 |
| async-sse-pipeline | 3 | 3 | 3 | 4 | 3 | 4 |
| protocols-msgpack-xml-csv | 33 | 15.5 | 18 | 35 | 16 | 19 |
| spatial-delaunay-rbush | 16 | 11 | 13 | 16 | 11 | 13 |
| exact3-shop-page | 0.224 | 0.217 | 0.334 | **0.195** | 0.214 | 0.315 |
| server-access-log | **0.427** | 0.442 | 0.654 | **0.337** | 0.444 | 0.696 |
| server-position-feed | **0.628** | 0.734 | 0.781 | **0.549** | 0.728 | 0.732 |

**Whole-process time.** Ibex led on 8/13 and 8/13 on repeat. Ibex led both times on react-tsx-native, edge-api-hono, graphql-engine, search-etl-minisearch, async-sse-pipeline, exact3-shop-page, server-access-log, server-position-feed.

| Application | Ibex | Bun | Node | Ibex repeat | Bun repeat | Node repeat |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | **12.3039** | 14.7685 | 39.7184 | **12.6733** | 18.2276 | 47.8527 |
| react-dom-ssr | 25.8292 | 24.487 | 46.2085 | 22.2344 | 22.2117 | 41.4978 |
| edge-api-hono | **7.2452** | 11.3404 | 29.4219 | **5.1025** | 9.53 | 24.4939 |
| graphql-engine | **30.9452** | 33.2589 | 51.18 | **25.6604** | 28.0014 | 41.4195 |
| search-etl-minisearch | **26.4839** | 29.9843 | 54.4787 | **23.5754** | 26.8635 | 49.6438 |
| css-linter-postcss | 21.1469 | 17.7938 | 37.3336 | 18.1664 | 16.5271 | 33.2145 |
| prettier-format-js | 72.1756 | 55.2079 | 72.011 | 75.5814 | 58.6414 | 75.0041 |
| async-sse-pipeline | **6.5477** | 9.0917 | 27.5269 | **7.7536** | 12.4714 | 33.3725 |
| protocols-msgpack-xml-csv | 37.1971 | 24.5087 | 43.9745 | 39.7782 | 25.9654 | 46.5347 |
| spatial-delaunay-rbush | 18.7246 | 17.8353 | 35.3901 | 18.2432 | 17.6476 | 35.3967 |
| exact3-shop-page | **6.523** | 12.215 | 31.111 | **5.845** | 12.173 | 30.157 |
| server-access-log | **8.524** | 13.988 | 33.271 | **7.127** | 12.943 | 31.742 |
| server-position-feed | **10.989** | 16.714 | 36.17 | **9.02** | 15.64 | 31.662 |

### Trials and verification

| Mini | Trial | Workload | Instructions | CPU time |
| --- | ---: | ---: | ---: | ---: |
| D | Inline tagged and arithmetic numbers | richards | −3.512% | −2.046% (−2.538% to −1.525%) |
| D | Separate the numeric emitter | richards | −3.516% | +2.073% (+1.250% to +3.727%) |
| D | Only arithmetic results | richards | −1.322% | −0.039% (−1.208% to +2.541%) |
| E | Inline the general field reader | deltablue | −0.583% | +5.175% (+0.269% to +11.409%) |
| E | Probe the inline global slot first | deltablue | −0.002% | −1.401% (−2.796% to +0.566%) |
| F | Validate both arguments together | eb | −1.193% | −0.959% (−1.354% to +0.209%) |
| F | Check object, null and string on each argument | eb | −2.232% | +0.245% (−4.231% to +6.232%) |
| F | Combine the pointer tag tests | eb | −1.776% | +0.529% (−2.576% to +5.130%) |

The last trial on D and the last on F rotated three builds over 18 fixed rounds each. In those trials the full numeric path changed Richards CPU time by −2.051% and the individual argument checks changed EarleyBoyer by −4.276%. Other trials used eight pairs each. The two DeltaBlue attempts stayed out of the selected build. All screening intervals use 600 resamples.

Build with Rust 1.99.1 and `cargo build --offline --release --locked -p ibex-cli -p ibex-compiler-cli --bin ibex3 --bin ibex3c --features jit -j 4`. Every host produced the same control and candidate binaries. Both release executables occupied 4,592,944 bytes. Freeze the control compiler and all inputs. Warm both runners, shuffle workloads, randomize order per pair of rounds and reverse the second round. Run `--jit --print-fuel`, adding `--no-lockdown --max-heap-mb 512` on fixed work. These paths apply to macOS ARM64 JIT builds. The Android and iOS interpreter packages are unchanged.

Outputs and fuel matched on every paired input. Four additional programs checked signed zero and numeric boundaries, changes of type, setters and frozen fields, and linked objects. Node and Bun agreed on full output. Both Ibex builds in interpreter and JIT modes agreed under 30 settings per program, including GC stress and low fuel. The ARM VM and SSA suites passed 471 tests. Linux passed 1195 tests. Both ARM modes passed the conformance, library and Test262 core harnesses and the stress reruns of conformance and libraries.

An initial version of the frozen-field test omitted a strict directive. Both Ibex revisions and Bun direct file execution threw on a read-only assignment. Node file execution and classic script evaluation with Node and Bun ignored the write. The four-program comparison above makes the setter test explicitly strict. [Reproducer and invocation details](../issues/20261218-check-frozen-property-writes-in-standalone.md)

[Inputs, release hashes, timings, counter values, controls and test programs](results-js-engines-m6-jit.json) are under `arm64NumericStoresAndPairLinks`.

## Direct calls with up to eight arguments on ARM64

Compare [e10f5b61](https://github.com/expo/ibex/commit/e10f5b61c3113878175b3f1a1858159cee964566) with [ef96220e](https://github.com/expo/ibex/commit/ef96220e2281d7328f07a06059cb5af87571c472) on three shared M6 minis. Negative time changes favor the new build. The fixed inputs keep the amount of JavaScript work constant. The timed V8-v7 harness counts iterations completed in a time window.

### Calls from compiled code

Crypto repeatedly calls functions with six arguments. The macOS ARM64 JIT used to go through the compact helper for calls with more than two arguments. Eligible function calls now check the installed callee and available space, then copy the arguments directly to the child frame in pairs. A call with an odd count ends with a single store. The caller's stack remains in place until the copy finishes, so both paths can read spilled values. Constructors and method calls keep their existing argument limits.

| Fixed workload | CPU time | Elapsed time | D CPU | E CPU | F CPU | Instructions |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Crypto | −7.092% (−7.434% to −6.011%) | −6.769% (−7.423% to −5.659%) | −6.922% | −6.808% | −7.336% | −5.617% |
| RayTrace | −0.227% (−0.777% to +0.684%) | +0.063% (−0.834% to +1.064%) | −0.462% | +0.162% | +0.357% | −0.001% |
| Splay | −0.177% (−1.199% to +0.936%) | +0.062% (−1.346% to +1.146%) | −0.057% | −2.567% | +1.253% | −0.016% |

Each row uses 108 pairs, including 20 extra rounds per mini after the two full batches. The per-host columns show median CPU changes. Instruction counts come from separate runs.

To check the effect of direct entry, each mini rotated both releases with the option enabled and with `IBEX_JIT_NO_ARM_ENTRY=1` for 16 more rounds on Crypto. With normal settings CPU time changed by −6.810% (−7.632% to −5.249%). With direct entry disabled the change was +0.628% (−0.530% to +3.604%). Dividing the normal time ratio by the disabled ratio within each round gave −7.922% (−10.170% to −5.975%). The switch covers all eligible calls, including short ones.

### Argument load order

After the first eight rounds per machine, EarleyBoyer and Richards had higher median CPU times. A second full batch reduced both estimates. Each mini also ran four rotations of three builds. The alternative kept arguments in X0 and X1 across the entry checks when calling with up to two arguments. This preserved the earlier short-call code while copying longer argument lists directly. The table gives CPU time changes over 36 rounds. The last column compares the alternative to the new build within each round.

| Fixed workload | New vs. control | Early loads vs. control | Early loads vs. new |
| --- | ---: | ---: | ---: |
| Crypto | −7.061% (−9.915% to −4.742%) | −7.417% (−7.869% to −5.221%) | +0.504% (−1.345% to +2.401%) |
| EarleyBoyer | −0.115% (−2.487% to +3.175%) | −0.177% (−1.522% to +2.782%) | +0.955% (−0.825% to +2.914%) |
| Richards | −0.030% (−3.001% to +1.447%) | +2.831% (−0.194% to +5.827%) | +2.935% (−0.817% to +6.673%) |
| RayTrace | −1.147% (−2.609% to +1.010%) | −1.916% (−4.462% to +1.578%) | −0.365% (−2.396% to +1.981%) |

Keeping the early loads used 1.113% more CPU time across the four workloads together (95% interval +0.217% to +3.510%). Each individual difference between strategies had an interval spanning zero. The selected build uses the same argument copy for all eligible arities.

### Full paired comparison

| Fixed workload | First CPU | Repeat CPU | Pooled CPU | Instructions | Timed score change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | +0.923% | −0.809% | +0.213% (−0.598% to +1.531%) | +0.068% | +15.857% |
| DeltaBlue | −0.752% | −0.391% | −0.415% (−1.469% to +0.892%) | +0.015% | −0.066% |
| Crypto | −6.910% | −7.276% | −7.125% (−7.611% to −6.085%) | −5.617% | +11.441% |
| RayTrace | +0.459% | +0.425% | +0.425% (−0.542% to +2.011%) | −0.001% | +1.700% |
| EarleyBoyer | +1.607% | −0.025% | +0.644% (−0.252% to +1.977%) | +0.003% | +5.462% |
| RegExp | +0.210% | +0.007% | +0.147% (−0.892% to +1.008%) | −0.147% | +17.230% |
| Splay | +0.362% | −0.572% | +0.086% (−1.087% to +1.123%) | −0.016% | +3.194% |
| NavierStokes | +0.127% | −0.584% | +0.031% (−0.677% to +0.539%) | +0.000% | +2.933% |

| Application | First CPU | Repeat CPU | Pooled CPU | Pooled elapsed | Instructions |
| --- | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | +0.018% | +0.184% | +0.102% (−0.254% to +0.371%) | +0.279% (−0.112% to +0.727%) | −0.068% |
| react-dom-ssr | −0.180% | +0.047% | −0.131% (−0.267% to +0.139%) | −0.115% (−0.349% to +0.241%) | −0.015% |
| edge-api-hono | −0.414% | −0.506% | −0.450% (−1.062% to +0.209%) | −1.000% (−1.457% to +0.036%) | +0.324% |
| graphql-engine | −0.567% | −0.081% | −0.399% (−0.698% to −0.146%) | −0.328% (−0.677% to −0.151%) | −0.042% |
| search-etl-minisearch | −0.841% | −0.640% | −0.777% (−1.008% to −0.374%) | −0.875% (−1.273% to −0.238%) | −0.265% |
| css-linter-postcss | −0.140% | −0.627% | −0.346% (−0.657% to −0.013%) | −0.322% (−0.739% to +0.230%) | −0.022% |
| prettier-format-js | +0.199% | +0.083% | +0.100% (−0.106% to +0.262%) | +0.182% (−0.081% to +0.337%) | −0.007% |
| async-sse-pipeline | +0.164% | −0.454% | −0.110% (−0.730% to +0.345%) | −0.128% (−0.900% to +0.692%) | +0.094% |
| protocols-msgpack-xml-csv | +0.085% | +0.395% | +0.317% (−0.088% to +0.549%) | +0.253% (+0.023% to +0.518%) | −0.159% |
| spatial-delaunay-rbush | −0.167% | +0.019% | −0.097% (−0.314% to +0.237%) | +0.144% (−0.114% to +0.375%) | −0.023% |
| exact3-shop-page | −0.932% | +0.360% | +0.086% (−1.122% to +1.149%) | −0.685% (−1.655% to +0.965%) | −0.094% |
| server-access-log | −0.412% | −0.069% | −0.264% (−0.787% to +0.072%) | −0.190% (−1.058% to +0.544%) | +0.083% |
| server-position-feed | +0.732% | −0.241% | +0.021% (−0.260% to +0.660%) | +0.119% (−0.516% to +0.516%) | +0.039% |
| total | −0.091% | −0.175% | −0.106% (−0.206% to +0.014%) | −0.153% (−0.236% to −0.001%) | — |

The pooled estimates use 48 pairs per fixed workload and 216 pairs per application. They exclude the additional rounds above. Parentheses show central 95% bootstrap intervals over paired rounds with 4,000 resamples. For totals, sum process times within each round before computing the ratio. Instruction counts come from separate alternating runs using macOS `time -lp`. The timed score column uses six pairs across the three hosts. Higher scores are better. The largest one-minute load averages during the recorded phases were 15.59 on D, 20.66 on E and 10.12 on F. Individual intervals are exploratory and unadjusted for multiple comparisons.

### Ibex against Bun 1.4.5 and Node 26.15.1

Each mini ran three rotations of the engines with the V8-v7 classic script. The table gives the median of nine scores per engine. Bold Ibex values beat both peers. The shared hosts varied in load. Use fixed work for the size of the change in Ibex itself.

| V8-v7 | Ibex | Bun | Node |
| --- | ---: | ---: | ---: |
| Richards | 10,343 | 81,678 | 86,508 |
| DeltaBlue | 12,331 | 100,678 | 162,849 |
| Crypto | 37,222 | 94,829 | 75,927 |
| RayTrace | 28,905 | 225,253 | 209,047 |
| EarleyBoyer | 26,873 | 114,195 | 151,370 |
| RegExp | **46,825** | 29,516 | 21,162 |
| Splay | 39,034 | 42,733 | 31,272 |
| NavierStokes | **87,556** | 57,020 | 66,928 |
| Score | 29,368 | 78,264 | 83,677 |

For applications, take the median of host medians in milliseconds. Each batch used 48 samples per standalone application and 36 per additional application per host. Lower times are better. Ties use the reported timing precision.

**In-app time.** Ibex won the same three workloads in both batches. It led on exact3-shop-page, server-access-log, server-position-feed and tied for first on Hono.

| Application | Ibex | Bun | Node | Ibex repeat | Bun repeat | Node repeat |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 8 | 6 | 12 | 10 | 8 | 16 |
| react-dom-ssr | 18 | 12 | 15 | 22 | 14 | 18 |
| edge-api-hono | 3 | 4 | 3 | 4 | 4 | 4 |
| graphql-engine | 20 | 14 | 14 | 28 | 23 | 22 |
| search-etl-minisearch | 17 | 15 | 19 | 22 | 21 | 26 |
| css-linter-postcss | 13 | 7 | 7.5 | 16 | 9 | 9.5 |
| prettier-format-js | 65 | 40 | 37.5 | 76.5 | 53 | 53 |
| async-sse-pipeline | 3 | 2 | 3 | 5 | 4 | 6 |
| protocols-msgpack-xml-csv | 30.5 | 15 | 17 | 47 | 26 | 32 |
| spatial-delaunay-rbush | 20 | 13 | 15 | 22 | 16 | 19 |
| exact3-shop-page | **0.244** | 0.252 | 0.432 | **0.169** | 0.231 | 0.351 |
| server-access-log | **0.459** | 0.498 | 0.838 | **0.369** | 0.479 | 0.807 |
| server-position-feed | **0.808** | 0.99 | 1.219 | **0.638** | 0.754 | 0.785 |

**Whole-process time.** Ibex won eight workloads in the first batch and nine in the repeat. Only the spatial workload changed leaders, from Bun to Ibex.

| Application | Ibex | Bun | Node | Ibex repeat | Bun repeat | Node repeat |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | **11.4565** | 12.9783 | 36.6756 | **13.6453** | 17.8081 | 46.3257 |
| react-dom-ssr | 24.159 | 23.1654 | 43.5006 | 27.8723 | 27.1756 | 50.4987 |
| edge-api-hono | **5.0914** | 9.0466 | 23.6082 | **7.445** | 11.9716 | 29.4313 |
| graphql-engine | **24.8193** | 24.8282 | 39.5204 | **35.4116** | 39.9746 | 56.5351 |
| search-etl-minisearch | **19.1977** | 20.3582 | 39.6801 | **25.3464** | 28.425 | 52.3793 |
| css-linter-postcss | 15.6444 | 13.8979 | 29.167 | 18.836 | 17.2884 | 35.4725 |
| prettier-format-js | 73.5165 | 56.2206 | 71.4975 | 88.3712 | 74.6333 | 95.3795 |
| async-sse-pipeline | **5.038** | 7.5331 | 23.2261 | **10.7266** | 17.4111 | 43.0781 |
| protocols-msgpack-xml-csv | 34.9752 | 23.4061 | 42.4707 | 54.1539 | 40.832 | 69.4642 |
| spatial-delaunay-rbush | 22.6743 | 21.3029 | 41.396 | **25.555** | 27.0894 | 49.6382 |
| exact3-shop-page | **7.363** | 13.485 | 38.242 | **6.017** | 14.074 | 33.188 |
| server-access-log | **10.805** | 17.742 | 42.064 | **8.776** | 16.886 | 39.63 |
| server-position-feed | **13.604** | 24.011 | 49.211 | **10.815** | 17.258 | 35.934 |

### Trials and verification

| Mini | Trial | Workload | Instructions | CPU time |
| --- | ---: | ---: | ---: | ---: |
| D | Unroll three constructor lookups | ray | −0.118% | +5.219% (−0.689% to +13.391%) |
| D | Combine cache guards | ray | −0.512% | −0.257% (−3.799% to +5.504%) |
| E | Stage arguments on the stack | crypto | −4.998% | −6.660% (−9.427% to −3.863%) |
| E | Copy arguments directly after guards | crypto | −5.735% | −5.767% (−7.807% to +1.017%) |
| F | Build four leaf objects together | splay | −0.431% | +0.298% (−0.736% to +2.626%) |
| F | Initialize roots in pairs | splay | −0.065% | +0.338% (−4.984% to +5.503%) |

Each trial used ten pairs on a single mini and three additional pairs for the instruction counts. The screening intervals use 600 resamples. A separate 16-round rotation on E measured −6.283% (−11.659% to −4.611%) CPU time for stack staging and −6.670% (−8.436% to −3.847%) for direct copying, relative to the control. Direct copying retired fewer instructions. The constructor, leaf allocation and root initialization trials stayed out of this build.

Build with Rust 1.99.1 and `cargo build --offline --release --locked -p ibex-cli -p ibex-compiler-cli --bin ibex3 --bin ibex3c --features jit -j 4`. Every host produced the same control and candidate binaries. Both release binaries occupied 4,592,944 bytes. Freeze the control compiler and all inputs. Warm both runners, shuffle workloads, randomize order per pair of rounds and reverse the second round. Run `--jit --print-fuel`, adding `--no-lockdown --max-heap-mb 512` on fixed work. The Android and iOS interpreter packages are unchanged.

Outputs and fuel matched on every paired input. Four additional programs checked odd argument counts, an iterator callback with eight arguments, changes of callee and arity, and mixed numeric and object arguments. Node and Bun agreed on full output. Both Ibex builds in interpreter and JIT modes agreed under 30 settings per program, including GC stress and low fuel. The first eight-argument program stayed in the interpreter at the default threshold. Three more cases added enough work to compile both caller and callback for five, six and eight arguments. Each passed all 30 settings. Disabling direct entry reduced the generated caller code size and preserved output and fuel in each case.

The ARM VM and SSA suites passed 472 tests. Linux passed 1,195 tests. Both ARM modes passed the conformance, library and Test262 core harnesses and the stress reruns of conformance and libraries.

[Inputs, release hashes, timings, counter values, controls and test programs](results-js-engines-m6-jit.json) are under `arm64DirectCallArguments`.

## Object conversion before property enumeration on ARM64

Compare [ba80f047](https://github.com/expo/ibex/commit/ba80f04709a662b1b6b9612b6cb5acd9a567b3c1) with [31ff3c67](https://github.com/expo/ibex/commit/31ff3c67aa8fab8706678a6225b58612d2425ce5) on Apple M6 minis D, E and F running macOS 27.3. All changes below compare each release with its own control. Negative time changes favor the patch.

### Converting the input to `for…in`

The compiler uses the one-argument `ObjectAssign` intrinsic for `ToObject`. There are no source properties to copy. When the input is already an object, the interpreter can return it unchanged. The following instruction still enumerates keys. Primitives still go through the conversion helper.

In a diagnostic build of `d07aba29`, dispatch counts by bytecode position showed 21,100 such calls in React server rendering, 4,207 in the protocols workload and zero in MiniSearch. The release builds showed the same counts in `--stats-detail` for slow `ObjectAssign` calls before the change and zero afterward, on all three minis in both modes. React retired 2.374% fewer instructions with the JIT enabled.

| Application | JIT CPU | JIT elapsed | Interpreter CPU | Interpreter elapsed |
| --- | ---: | ---: | ---: | ---: |
| react-dom-ssr | −2.275% (−2.334% to −2.189%) | −2.273% (−2.451% to −2.110%) | −2.094% (−2.413% to −1.630%) | −2.060% (−2.308% to −1.631%) |
| protocols-msgpack-xml-csv | −0.225% (−0.334% to −0.103%) | −0.273% (−0.391% to −0.144%) | +0.123% (−0.614% to +0.701%) | +0.145% (−0.606% to +0.765%) |
| search-etl-minisearch | −0.186% (−0.285% to −0.079%) | −0.168% (−0.320% to +0.063%) | −0.636% (−1.268% to +0.215%) | −0.280% (−1.091% to +0.179%) |
| exact3-shop-page | −0.051% (−0.297% to +0.277%) | +0.430% (−0.325% to +1.108%) | −0.205% (−1.476% to +1.106%) | −0.529% (−1.757% to +0.825%) |
| total | −0.251% (−0.280% to −0.204%) | −0.236% (−0.305% to −0.178%) | −0.258% (−0.382% to −0.063%) | −0.044% (−0.273% to +0.122%) |

The interpreter comparison uses 72 pairs per mini with `cargo build --offline --locked --release -p ibex-cli --bin ibex3 --no-default-features -j 4`. Both interpreter executables rejected `--jit`. Both occupied 3,335,008 bytes. These timings describe macOS command-line processes. See the [separate Android measurements](jitless-arm-mobile.md) for mobile results.

### Checking the initial RegExp slowdown

We screened the alternatives against `d07aba29`. The final comparison includes the subsequent nullish length fix on both sides. Putting the guard in the main dispatch loop reduced CPU time on React server rendering by 2.514% across 576 pairs. RegExp CPU time increased by 4.411% (95% interval +2.716% to +5.666%) over 48 pairs. Each mini then tested a different location for the guard in rotation with the control and initial candidate. The table shows changes from the control across 48 application rounds and 45 RegExp rounds per mini.

| Mini | Location of the guard | React SSR CPU | RegExp CPU | All apps CPU |
| --- | ---: | ---: | ---: | ---: |
| D | Before property copying | −2.044% (−2.375% to −1.812%) | +0.000% (−0.023% to +0.208%) | −0.247% (−0.327% to −0.116%) |
| E | Inside Object.assign | −1.751% (−2.006% to −1.276%) | +0.294% (+0.036% to +0.536%) | +0.162% (−0.206% to +0.461%) |
| F | Before key enumeration | −2.252% (−4.674% to −1.051%) | −0.563% (−2.236% to +0.640%) | −0.126% (−0.647% to +1.373%) |

We chose the check before property copying. On D the initial version used 4.758% more CPU on RegExp in the same rotation, while the new location preserved the React improvement and reduced total CPU time across the applications. Each alternative ran on only one host in this screening. The full comparison below tests the chosen version on all three.

### Paired results with the JIT enabled

| Application | First CPU | Repeat CPU | Third CPU | Pooled CPU | Pooled elapsed | Instructions |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | −0.019% | −0.329% | −0.063% | −0.098% (−0.212% to −0.012%) | −0.036% (−0.309% to +0.195%) | −0.018% |
| react-dom-ssr | −2.335% | −2.190% | −2.276% | −2.275% (−2.334% to −2.189%) | −2.273% (−2.451% to −2.110%) | −2.374% |
| edge-api-hono | −0.138% | −0.064% | −0.437% | −0.285% (−0.461% to −0.138%) | −0.198% (−0.641% to +0.214%) | −0.270% |
| graphql-engine | −0.090% | −0.125% | +0.080% | −0.014% (−0.119% to +0.118%) | −0.067% (−0.217% to +0.074%) | −0.003% |
| search-etl-minisearch | −0.118% | −0.225% | −0.198% | −0.186% (−0.285% to −0.079%) | −0.168% (−0.320% to +0.063%) | +0.005% |
| css-linter-postcss | +0.078% | −0.017% | +0.113% | +0.077% (−0.027% to +0.199%) | −0.080% (−0.329% to +0.252%) | +0.020% |
| prettier-format-js | +0.130% | −0.041% | +0.155% | +0.112% (+0.017% to +0.207%) | +0.172% (+0.049% to +0.224%) | +0.005% |
| async-sse-pipeline | +0.153% | −0.310% | −0.170% | −0.109% (−0.354% to +0.154%) | −0.261% (−0.770% to +0.246%) | +0.127% |
| protocols-msgpack-xml-csv | −0.318% | −0.113% | −0.221% | −0.225% (−0.334% to −0.103%) | −0.273% (−0.391% to −0.144%) | −0.266% |
| spatial-delaunay-rbush | +0.217% | −0.075% | −0.019% | +0.019% (−0.151% to +0.195%) | −0.015% (−0.249% to +0.222%) | +0.016% |
| exact3-shop-page | −0.297% | +0.145% | +0.137% | −0.051% (−0.297% to +0.277%) | +0.430% (−0.325% to +1.108%) | −0.068% |
| server-access-log | −0.181% | −0.126% | −0.087% | −0.114% (−0.231% to +0.058%) | −0.178% (−0.590% to +0.352%) | −0.043% |
| server-position-feed | +0.092% | −0.021% | −0.086% | −0.041% (−0.191% to +0.100%) | +0.068% (−0.314% to +0.478%) | −0.058% |
| total | −0.257% | −0.224% | −0.256% | −0.251% (−0.280% to −0.204%) | −0.236% (−0.305% to −0.178%) | — |

| Fixed workload | First CPU | Repeat CPU | Pooled CPU | Instructions | Timed score change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | +0.275% | +0.209% | +0.219% (−0.615% to +0.781%) | +0.002% | −4.966% |
| DeltaBlue | −0.113% | +0.293% | +0.073% (−0.273% to +0.733%) | +0.007% | +6.569% |
| Crypto | −0.079% | −0.277% | −0.231% (−0.543% to +0.226%) | +0.003% | +1.584% |
| RayTrace | −0.005% | −1.096% | −0.224% (−0.964% to +0.038%) | −0.000% | +3.417% |
| EarleyBoyer | +0.279% | +0.369% | +0.321% (−0.218% to +0.894%) | +0.002% | −6.182% |
| RegExp | +0.174% | +0.345% | +0.269% (−0.198% to +0.643%) | −0.005% | −5.982% |
| Splay | +0.129% | −0.588% | −0.333% (−0.720% to +0.091%) | +0.006% | +1.536% |
| NavierStokes | +0.289% | +0.028% | +0.102% (−0.134% to +0.543%) | −0.002% | +3.876% |

Each mini ran 36 application pairs in each of two batches and 84 more in a third, giving 468 pairs per application. Each fixed workload used two batches of six pairs per mini, 36 pairs in all. Sum times within a round for totals. Report median paired percentage changes and 95% percentile intervals over 4,000 bootstrap resamples. Intervals describe individual workloads without a multiple-testing correction. Instruction changes compare median retired instructions from six additional pairs per application and four per fixed workload on each mini.

Total CPU time for fixed work changed by −0.211% (−0.478% to +0.070%). Across 126 additional RegExp pairs, CPU time changed by −0.011% (−0.168% to +0.101%). Timed scores use two additional pairs per host on the full V8-v7 script. Higher scores are better. Peak one-minute loads on the 12-core hosts reached 13.4 on D, 7.8 on E and 8.4 on F.

Across the three batches, Prettier used 0.112% more CPU (+0.017% to +0.207%). A focused repeat with 300 further pairs per mini measured +0.043% (−0.139% to +0.215%) for Prettier and −2.337% (−2.527% to −2.197%) for React server rendering.

### Linux comparison on 450b

On a Ryzen 5 3600, we ran the same 13 bytecode files on logical CPU 4, once with and once without the JIT in each of 24 rounds. The second batch added 72 pairs per mode for React and Prettier. Each revision used the same binary for both modes. All checksums and fuel counts matched the M6 runs.

The interpreter saved a median of **2.530 ms** per run of React server rendering in the full test and **2.649 ms** in the independent repeat. The 95% intervals for the elapsed savings were 2.191 to 2.871 ms and 2.432 to 2.794 ms, respectively. With JIT enabled the median elapsed savings were 1.605 and 1.534 ms.

| Mode | All apps CPU | All apps elapsed | React repeat CPU | React repeat elapsed | Prettier repeat CPU |
| --- | ---: | ---: | ---: | ---: | ---: |
| Interpreter | −1.031% (−1.112% to −0.945%) | −1.019% (−1.111% to −0.926%) | −3.734% (−3.898% to −3.418%) | −3.656% (−3.821% to −3.343%) | −1.344% (−1.535% to −1.227%) |
| JIT | −0.831% (−0.980% to −0.746%) | −0.830% (−0.978% to −0.717%) | −2.872% (−3.095% to −2.651%) | −2.798% (−3.026% to −2.600%) | −0.716% (−0.888% to −0.546%) |

MiniSearch used 0.414% more CPU in the first JIT batch (+0.006% to +0.781%). A further 144 pairs per mode measured +0.472% (+0.334% to +0.708%) CPU with the JIT enabled and −0.084% (−0.148% to +0.001%) without it. The [Linux MiniSearch regression](../issues/20261218-recover-linux-x86-64-jit-minisearch.md) remains open.

### Ibex against Bun 1.4.5 and Node 26.15.1

Each mini ran three rotations of the engines with classic script semantics. The table gives medians of nine scores per engine. Ibex led on RegExp and NavierStokes.

| V8-v7 | Ibex | Bun | Node |
| --- | ---: | ---: | ---: |
| Richards | 8,596 | 90,652 | 78,303 |
| DeltaBlue | 13,038 | 114,007 | 198,043 |
| Crypto | 36,812 | 120,568 | 80,519 |
| RayTrace | 28,905 | 241,754 | 200,167 |
| EarleyBoyer | 27,514 | 130,475 | 181,375 |
| RegExp | **47,142** | 31,457 | 21,933 |
| Splay | 45,594 | 45,910 | 37,720 |
| NavierStokes | **104,770** | 61,289 | 73,013 |
| Score | 30,234 | 90,240 | 79,004 |

Application times are milliseconds, using the median of host medians. Each batch used 48 samples per standalone application and 36 per additional application per host. Lower times are better. Bold numbers mark outright Ibex wins. Ties use the reported precision.

**In-app time.** Ibex led in both batches on exact3-shop-page, server-access-log, server-position-feed. Hono tied for first in both batches. The SSE pipeline tied for first in the first batch.

| Application | Ibex | Bun | Node | Ibex repeat | Bun repeat | Node repeat |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 8 | 6 | 12 | 9 | 7 | 13 |
| react-dom-ssr | 19 | 13 | 17 | 19 | 13 | 17 |
| edge-api-hono | 4 | 4 | 4 | 4 | 4 | 4 |
| graphql-engine | 25 | 20 | 20 | 21 | 15 | 15 |
| search-etl-minisearch | 22 | 21 | 27 | 18 | 17 | 21 |
| css-linter-postcss | 14 | 8 | 9 | 16 | 9 | 10 |
| prettier-format-js | 54 | 32 | 29 | 67 | 41.5 | 40 |
| async-sse-pipeline | 2 | 2 | 3 | 3 | 2 | 3 |
| protocols-msgpack-xml-csv | 29 | 15 | 17 | 34 | 17 | 18 |
| spatial-delaunay-rbush | 20 | 14 | 17 | 18 | 13 | 15.5 |
| exact3-shop-page | **0.215** | 0.225 | 0.446 | **0.173** | 0.232 | 0.496 |
| server-access-log | **0.366** | 0.469 | 0.87 | **0.347** | 0.496 | 0.893 |
| server-position-feed | **0.628** | 0.796 | 1.003 | **0.719** | 0.912 | 1.35 |

**Whole-process time.** Ibex led in both batches on react-tsx-native, react-dom-ssr, edge-api-hono, graphql-engine, search-etl-minisearch, async-sse-pipeline, spatial-delaunay-rbush, exact3-shop-page, server-access-log, server-position-feed.

| Application | Ibex | Bun | Node | Ibex repeat | Bun repeat | Node repeat |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | **11.6977** | 13.5646 | 36.0803 | **12.5982** | 15.1351 | 39.0479 |
| react-dom-ssr | **24.9608** | 25.1533 | 47.074 | **25.4687** | 25.579 | 46.4993 |
| edge-api-hono | **7.0543** | 10.6537 | 28.1587 | **7.7066** | 12.5084 | 29.9415 |
| graphql-engine | **31.559** | 32.9776 | 51.1715 | **25.1593** | 26.1732 | 40.3169 |
| search-etl-minisearch | **25.4133** | 28.8368 | 52.6528 | **20.296** | 23.7271 | 43.4293 |
| css-linter-postcss | 17.9246 | 17.165 | 33.5766 | 19.2528 | 17.9962 | 35.9806 |
| prettier-format-js | 61.0378 | 44.7589 | 57.7431 | 74.742 | 57.7472 | 73.7041 |
| async-sse-pipeline | **4.6303** | 7.4345 | 22.252 | **6.6481** | 9.7954 | 27.1805 |
| protocols-msgpack-xml-csv | 33.2007 | 23.5971 | 41.0299 | 38.1857 | 26.8294 | 43.8682 |
| spatial-delaunay-rbush | **22.9631** | 23.8829 | 46.0792 | **20.7377** | 21.3881 | 41.3234 |
| exact3-shop-page | **6.886** | 15.68 | 35.535 | **5.797** | 14.692 | 34.868 |
| server-access-log | **8.569** | 21.357 | 40.926 | **8.383** | 19.093 | 41.143 |
| server-position-feed | **10.995** | 23.929 | 42.255 | **11.794** | 25.362 | 44.313 |

### Screening and verification

| Mini | Trial | Workload | Instructions | CPU time |
| --- | ---: | ---: | ---: | ---: |
| D | Group numeric multiplies | search-etl-minisearch | −0.109% | +0.497% (−0.868% to +1.520%) |
| D | Unroll Map key filtering | search-etl-minisearch | +0.225% | +0.063% (−0.691% to +1.007%) |
| D | Test numeric hint before array ID | search-etl-minisearch | +0.328% | +0.423% (−2.415% to +6.137%) |
| E | Return objects from the conversion in dispatch | react-dom-ssr | −2.852% | −2.568% (−2.843% to −2.290%) |
| E | Handle the unary case in the helper | react-dom-ssr | −2.267% | −1.540% (−4.115% to −0.163%) |
| E | Also dispatch the following enumeration | react-dom-ssr | −2.984% | −2.595% (−7.752% to +11.122%) |
| F | Combine adjacent property reads | protocols-msgpack-xml-csv | +0.525% | +0.544% (+0.147% to +0.884%) |
| F | Enter the branch body after comparison | protocols-msgpack-xml-csv | +0.005% | +0.472% (+0.268% to +0.675%) |
| F | Combine increment and property write | protocols-msgpack-xml-csv | +0.174% | +0.562% (−0.947% to +0.831%) |

Each trial used 24 pairs per application on a single mini and six additional pairs for the instruction counts. The table shows each trial’s target workload. Screening intervals use 600 resamples. Combining conversion and enumeration gave a wider interval on React. The selected change handles only the conversion.

Build with Rust 1.99.1 and `cargo build --offline --release --locked -p ibex-cli -p ibex-compiler-cli --bin ibex3 --bin ibex3c --features jit -j 4`. Each revision produced the same binary on all three minis. Both versions occupied 4,592,944 bytes. Freeze the compiler from `d07aba29` and all inputs within each comparison. The compiler records source paths in bytecode. The peer and interpreter runs used a second working directory for the standalone apps. We checked the resulting bytecode hashes against an independent compilation and verified that all ten JavaScript bundles were identical. Warm both runners, shuffle workloads, randomize order per pair of rounds and reverse the second round. Run `--jit --print-fuel`, adding `--no-lockdown --max-heap-mb 512` on fixed work.

All paired inputs matched on output and fuel. Four further programs exercised getters, replacing `Object.assign`, inherited properties, primitive boxing, nullish conversion errors and proxy traps. Node and Bun agreed on full output. Both Ibex builds in interpreter and JIT modes agreed under 30 settings per program, including GC stress and low fuel. Linux also matched output and fuel on the complete runs.

The ARM VM and SSA suites passed 473 tests. Linux passed 1,197 tests. Both ARM modes passed the conformance, library and Test262 core harnesses and the stress reruns of conformance and libraries. The JIT harness used `--jit-threshold 2`.

[Inputs, release hashes, timings, counter values, controls and test programs](results-js-engines-m6-jit.json) are under `toObjectBeforeEnumeration`.

## One branch for two-layout reference stores on ARM64

On December 18, 2026, we compared a candidate against [da1e6b41](https://github.com/expo/ibex/commit/da1e6b41a8c7cd269e93f1355a667405ada396e1) on three Apple M6 minis running macOS 27.3. Splay used **2.425% less CPU time** in 288 dedicated pairs. Richards used **1.094% more** in 108 pairs. We kept the existing write barrier because total CPU time increased across the eight fixed workloads and the 13 applications showed no clear overall gain.

The median changes for Splay were −2.425% (−2.682% to −2.154%) for CPU time and −2.203% (−2.578% to −1.948%) for elapsed time. The earlier full-suite runs gave −2.172% (−2.527% to −1.884%) for Splay and +1.742% (+0.845% to +2.408%) for Richards over 48 pairs. Summing CPU times over the eight fixed workloads gave +0.536% (+0.140% to +1.073%). Giving each test the same weight using the geometric mean of the CPU ratios gave +0.167% (−0.113% to +0.514%).

### How the write barrier changed

When an old object acquires a reference to a young object, the collector needs to remember the edge. For a checked store that can use either of two object layouts, the experimental ARM64 JIT subtracts the nursery start from both cage offsets. A conditional compare combines the two unsigned bounds checks. Only the old-to-young case needs a branch to the helper. Both original operands stay available. A store with a single layout keeps its early exit for a young receiver.

We marked the Rust emitter cold and specialized it for each case. This function runs during compilation. The generated store instructions stay in hot code. Each mini's last dumped version of Splay’s tree traversal contained ten of the new comparisons. The corresponding dumps for DeltaBlue and RayTrace contained none. Mobile interpreter builds exclude this code.

### Paired runs

Each mini rebuilt both revisions in release mode with Rust 1.99.1 and JIT support. All three builds of each executable matched. The control and compiler hashes differed from the previous study, so we used fresh controls throughout. The ten application bundles, checked results and fuel totals matched the prior study. We used one compiler and identical bytecode within every pair.

Each full batch used 36 pairs per application and eight per fixed input on each mini. We randomized input order, randomized which executable ran first, then reversed that order in the next round. The pooled columns combine the two full batches. The 96 extra Splay pairs per host are separate. Fixed-work Richards ran the scheduler 2,000 times per process between setup and teardown. Changes are median paired percentages with central 95% bootstrap intervals over pairs. Negative time changes favor the new version. Totals sum times within each round. The intervals are exploratory and do not adjust for multiple comparisons.

| Fixed workload | First CPU | Repeat CPU | Pooled CPU | Instructions | Timed score change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Richards | +2.236% | +0.997% | +1.742% (+0.845% to +2.408%) | −0.004% | −19.944% |
| DeltaBlue | −0.814% | +0.944% | +0.371% (−0.079% to +0.764%) | −0.023% | −6.225% |
| Crypto | −0.486% | +0.972% | +0.380% (−0.188% to +0.958%) | −0.003% | −23.099% |
| RayTrace | −0.084% | −0.008% | −0.084% (−0.356% to +0.753%) | −0.007% | −19.180% |
| EarleyBoyer | +0.446% | +0.090% | +0.228% (−0.010% to +0.923%) | +0.013% | −17.429% |
| RegExp | −0.123% | −0.060% | −0.091% (−0.296% to +0.656%) | −0.011% | −7.487% |
| Splay | −2.310% | −2.055% | −2.172% (−2.527% to −1.884%) | +0.153% | −16.260% |
| NavierStokes | −0.044% | −0.044% | −0.044% (−0.304% to +0.408%) | −0.001% | −15.877% |

The last column compares scores from two separate pairs of timed V8-v7 runs per mini. Higher scores are better. The 95% intervals for the changes in all eight scores included zero. For example, the timed Splay score changed by −16.260% (−34.656% to +15.168%). Scheduling varied too much to infer a change in throughput from these six pairs. The instruction counts come from four more pairs per fixed input and six per application on each mini.

| Application | First CPU | Repeat CPU | Pooled CPU | Pooled elapsed | Instructions |
| --- | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | +0.123% | −0.073% | +0.006% (−0.373% to +0.515%) | +0.026% (−0.938% to +0.792%) | −0.119% |
| react-dom-ssr | −0.159% | −0.548% | −0.399% (−0.855% to +0.000%) | −0.457% (−0.867% to +0.091%) | −0.025% |
| edge-api-hono | −0.651% | +0.007% | −0.315% (−0.869% to +0.449%) | −0.393% (−1.435% to +0.955%) | +0.051% |
| graphql-engine | −0.427% | −0.445% | −0.439% (−0.639% to −0.174%) | −0.387% (−0.687% to +0.058%) | +0.054% |
| search-etl-minisearch | −0.592% | +0.343% | −0.236% (−0.524% to +0.124%) | −0.507% (−1.104% to +0.030%) | +0.041% |
| css-linter-postcss | −0.201% | −0.230% | −0.210% (−0.764% to +0.253%) | −0.087% (−0.644% to +0.433%) | −0.025% |
| prettier-format-js | −0.125% | +0.218% | +0.005% (−0.330% to +0.336%) | +0.175% (−0.321% to +0.548%) | +0.022% |
| async-sse-pipeline | −0.556% | −0.087% | −0.173% (−0.640% to +0.264%) | −0.881% (−1.793% to +0.333%) | −0.079% |
| protocols-msgpack-xml-csv | +0.095% | −0.035% | +0.036% (−0.439% to +0.318%) | −0.112% (−0.338% to +0.200%) | +0.012% |
| spatial-delaunay-rbush | +0.524% | −0.172% | +0.090% (−0.238% to +0.398%) | −0.339% (−0.787% to +0.407%) | −0.018% |
| exact3-shop-page | −0.237% | −1.033% | −0.796% (−2.112% to −0.030%) | −1.238% (−3.832% to +0.303%) | −0.206% |
| server-access-log | +0.018% | +0.038% | +0.019% (−0.492% to +0.480%) | −0.285% (−0.986% to +0.542%) | +0.140% |
| server-position-feed | +0.181% | −0.102% | −0.036% (−0.428% to +0.595%) | +0.323% (−0.619% to +1.444%) | +0.037% |
| total | −0.054% | −0.064% | −0.054% (−0.212% to +0.040%) | −0.142% (−0.349% to +0.041%) | — |

We repeated inputs that showed differences in the screening or release builds. Each follow-up used fresh pairs, separate from the pooled runs. MiniSearch used 0.415% less CPU time. RegExp, NavierStokes and Prettier each had a CPU interval spanning zero.

| Input | Pairs | CPU time | Elapsed time |
| --- | ---: | ---: | ---: |
| fixed-navier-stokes | 480 | +0.042% (−0.728% to +0.603%) | −0.036% (−0.640% to +0.421%) |
| fixed-regexp | 480 | −0.156% (−0.530% to +0.258%) | −0.196% (−0.947% to +0.402%) |
| prettier-format-js | 480 | −0.066% (−0.366% to +0.298%) | +0.099% (−0.334% to +0.374%) |
| search-etl-minisearch | 480 | −0.415% (−0.737% to −0.110%) | −0.463% (−0.827% to −0.014%) |
| fixed-crypto | 108 | +0.082% (−0.209% to +0.563%) | +0.079% (−0.315% to +0.592%) |
| fixed-eb | 108 | +0.387% (−0.214% to +0.927%) | +0.409% (−0.156% to +0.879%) |
| fixed-ray | 108 | +0.278% (−0.169% to +0.967%) | +0.320% (−0.137% to +1.176%) |
| fixed-richards | 108 | +1.094% (+0.498% to +2.151%) | +1.392% (+0.559% to +2.449%) |
| exact3-shop-page | 360 | −0.559% (−1.704% to +0.914%) | −0.170% (−1.759% to +1.066%) |
| graphql-engine | 360 | −0.416% (−0.896% to +0.063%) | −0.466% (−1.050% to +0.186%) |
| react-dom-ssr | 360 | −0.475% (−1.098% to +0.236%) | −0.592% (−1.238% to +0.044%) |
| react-tsx-native | 360 | −0.069% (−0.741% to +0.902%) | +0.367% (−0.470% to +0.900%) |
| server-access-log | 360 | −0.018% (−1.109% to +1.000%) | +0.149% (−1.334% to +0.970%) |

The last library stress test on E left `IBEX_GC_STRESS=1` in the shell. The untimed NavierStokes control probe hit the 90-second limit before the four-input repeat began. We verified that no timing file existed and reran the entire stage from a clean shell.

The minis shared CPU time with other work. Dropping E, which was busy during validation, gave −2.369% (−2.593% to −2.105%) on the dedicated Splay run. In the two full batches without E, CPU changed by +0.997% (+0.762% to +2.083%) for Richards and −0.054% (−0.216% to +0.024%) for all 13 apps. Peak one-minute loads were 11.98 on D, 208.38 on E and 134.46 on F. Small differences are sensitive to scheduling.

### Why we kept the existing write barrier

Richards took more CPU on all three minis in the pooled full batches and in the independent repeat. F was busiest during that repeat. Excluding F gave +0.949% (+0.200% to +2.101%) over 72 pairs. All 17 final Richards function images matched the control byte for byte on each mini. The same was true of the 15 EarleyBoyer images. The comparison covers the last compiled version of each function. It cannot rule out differences earlier in execution.

The native executable’s text section grew by 1,472 bytes. We found 504 identical sequences of at least 32 bytes between consecutive function starts that occurred once per build. Of these, 436 moved. A change in the layout of the native code is one possible explanation for the Richards result. The measurements do not establish the cause. The [Richards and EarleyBoyer issue](../issues/20261218-richards-and-earleyboyer-use-more-cpu.md) records related results.

### Ibex against Bun 1.4.5 and Node 26.15.1

Each mini ran three rotations of the engines with classic script semantics. We repeated all eight tests with engine order reversed within each rotation. The first table gives the median of nine scores per engine per batch. Higher is better.

| V8-v7 | Ibex | Bun | Node | Ibex reversed | Bun reversed | Node reversed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Richards | 8,914 | 71,596 | 72,930 | 9,260 | 80,390 | 75,917 |
| DeltaBlue | 12,595 | 100,565 | 209,991 | 10,876 | 114,305 | 153,387 |
| Crypto | 37,920 | 100,283 | 96,404 | 35,064 | 113,064 | 69,478 |
| RayTrace | 34,893 | 236,722 | 229,619 | 31,344 | 232,949 | 193,729 |
| EarleyBoyer | 30,804 | 111,903 | 168,657 | 24,205 | 111,739 | 138,478 |
| RegExp | **43,957** | 29,031 | 26,975 | **37,988** | 25,052 | 22,479 |
| Splay | 45,073 | 39,038 | 48,789 | 36,671 | 40,225 | 37,660 |
| NavierStokes | **114,565** | 51,940 | 75,981 | **90,730** | 57,282 | 68,858 |
| Score | 31,538 | 76,064 | 88,896 | 26,556 | 80,233 | 76,174 |

Across all 18 runs per engine, Ibex led on RegExp, NavierStokes.

| V8-v7 across both orders | Ibex | Bun | Node |
| --- | ---: | ---: | ---: |
| Richards | 9,087.0 | 78,843.5 | 74,423.5 |
| DeltaBlue | 12,212.0 | 110,281.5 | 166,958.0 |
| Crypto | 37,260.0 | 106,673.5 | 69,932.5 |
| RayTrace | 31,862.0 | 234,835.5 | 206,087.0 |
| EarleyBoyer | 25,836.0 | 111,821.0 | 148,227.0 |
| RegExp | **39,178.5** | 27,574.5 | 23,559.5 |
| Splay | 39,115.5 | 40,112.5 | 47,624.5 |
| NavierStokes | **93,937.0** | 56,318.0 | 72,979.0 |
| Score | 29,891.0 | 78,148.5 | 80,614.5 |

The table below counts how many tests the candidate won on each machine. Both orders contribute to the V8-v7 column. The application columns count each batch separately. Heavy concurrent work on E and F makes small margins particularly uncertain.

| Mini | V8-v7 both orders | In-app | In-app repeat | Whole process | Whole process repeat |
| --- | ---: | ---: | ---: | ---: | ---: |
| D | 2 | 3 | 4 | 9 | 8 |
| E | 2 | 4 | 3 | 10 | 10 |
| F | 2 | 2 | 3 | 8 | 8 |

Application times are milliseconds, using the median of host medians. Each batch used 48 samples per standalone application and 36 per additional application per host. Lower times are better. Bold numbers mark outright Ibex wins. Ties use the reported precision. Both batches matched all ten reference bundle and bytecode hashes.

**In-app time.** Ibex led in both batches on exact3-shop-page. First-place ties in the first batch were edge-api-hono. The repeat recorded edge-api-hono. Bun overtook Ibex on both server workloads in the second batch. The margins were 0.003 ms for the access log and 0.013 ms for the position feed.

| Application | Ibex | Bun | Node | Ibex repeat | Bun repeat | Node repeat |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | 10 | 8 | 17 | 9 | 7 | 14 |
| react-dom-ssr | 17 | 11 | 16 | 18.5 | 12 | 15 |
| edge-api-hono | 3 | 3 | 3 | 4 | 4 | 5 |
| graphql-engine | 22 | 17 | 15 | 27 | 22.5 | 21 |
| search-etl-minisearch | 18 | 17 | 22 | 19 | 18 | 22 |
| css-linter-postcss | 13 | 8 | 8 | 13 | 8 | 8 |
| prettier-format-js | 57 | 35 | 31.5 | 59 | 36 | 32 |
| async-sse-pipeline | 3 | 2 | 3 | 3 | 2 | 3 |
| protocols-msgpack-xml-csv | 29 | 14 | 17 | 29.5 | 14 | 17 |
| spatial-delaunay-rbush | 15.5 | 10 | 12 | 20 | 13 | 16 |
| exact3-shop-page | **0.203** | 0.256 | 0.478 | **0.164** | 0.187 | 0.292 |
| server-access-log | **0.388** | 0.733 | 1.06 | 0.45 | 0.447 | 0.776 |
| server-position-feed | **0.66** | 0.75 | 0.798 | 0.761 | 0.748 | 0.879 |

For the Exact shop page, the interpreter took 0.177 ms and the JIT took 0.203 ms in the first batch. On repeat, the times were 0.167 and 0.164 ms respectively. These macOS measurements are separate from the [Android comparison on two phones](jitless-arm-mobile.md#android-interpreter-and-experimental-jit-on-december-18).

**Whole-process time.** Ibex led in both batches on react-tsx-native, edge-api-hono, graphql-engine, search-etl-minisearch, async-sse-pipeline, exact3-shop-page, server-access-log, server-position-feed.

| Application | Ibex | Bun | Node | Ibex repeat | Bun repeat | Node repeat |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| react-tsx-native | **14.3731** | 18.3746 | 50.2356 | **12.5693** | 16.0603 | 42.892 |
| react-dom-ssr | 23.0964 | 22.3915 | 43.5273 | 24.0788 | 22.8153 | 42.1171 |
| edge-api-hono | **5.3015** | 9.4604 | 24.9672 | **7.3234** | 12.8851 | 31.5093 |
| graphql-engine | **26.8591** | 29.0538 | 43.0122 | **33.7648** | 39.319 | 54.7638 |
| search-etl-minisearch | **20.5688** | 23.033 | 45.0901 | **21.239** | 24.1125 | 46.4382 |
| css-linter-postcss | 15.9373 | 14.6116 | 30.0922 | 16.0896 | 14.9255 | 30.0908 |
| prettier-format-js | 64.1963 | 48.897 | 61.6991 | 67.4735 | 49.8887 | 62.5731 |
| async-sse-pipeline | **4.8949** | 7.6307 | 23.326 | **5.879** | 8.885 | 26.4504 |
| protocols-msgpack-xml-csv | 32.585 | 21.7705 | 40.5624 | 32.741 | 22.6035 | 40.7901 |
| spatial-delaunay-rbush | 17.7304 | 17.5644 | 34.0346 | 23.3928 | 22.0768 | 43.4323 |
| exact3-shop-page | **7.254** | 14.955 | 37.804 | **5.451** | 14.75 | 28.817 |
| server-access-log | **8.954** | 20.67 | 45.958 | **9.328** | 16.323 | 38.228 |
| server-position-feed | **11.206** | 18.166 | 36.975 | **11.754** | 22.565 | 38.933 |

### Screening and verification

| Mini | Trial | Input | Pairs | Instructions | CPU time |
| --- | ---: | ---: | ---: | ---: | ---: |
| D | Use conditional compares to select slots for two layouts | splay | 42 | +1.559% | −0.816% (−6.029% to +8.788%) |
| D | Use a conditional compare in the reference write barrier | splay | 46 | +0.187% | −2.494% (−3.884% to −1.313%) |
| E | Dispatch a short less-than jump after loading zero | deltablue | 10 | −0.013% | +0.670% (−4.691% to +5.032%) |
| F | Branch on a forward boolean test after reading a property | ray | 10 | +0.589% | +0.939% (−7.132% to +7.678%) |
| F | Skip redundant branches into adjacent blocks | ray | 12 | −0.070% | +4.187% (+2.274% to +8.941%) |
| F | Skip redundant branches into adjacent blocks | splay | 12 | −0.431% | +3.597% (−1.681% to +10.078%) |
| E | Also jump across empty blocks | deltablue | 16 | −0.420% | +3.647% (+0.526% to +10.125%) |
| E | Also jump across empty blocks | splay | 16 | −0.613% | −0.094% (−4.600% to +5.821%) |
| D | Skip redundant branches and fuse single-use floating-point branch tests | splay | 42 | −0.819% | −0.793% (−3.518% to +2.803%) |

The first full build cut Splay CPU time by 1.845% across 288 pairs, but RegExp used 3.41% more CPU and NavierStokes used 0.69% more across 480 pairs each. We withheld that build. Its dumped RegExp functions contained no instance of the new comparison. The initial barrier trial and the first full build had identical native text sections. We ran three more trials on the same control and checked the selected change in fresh builds on all three minis.

| Mini | Trial | Splay | RegExp | NavierStokes |
| --- | ---: | ---: | ---: | ---: |
| F | Add a switch for the old emitter | −1.280% (−3.012% to +1.002%) | +0.923% (−0.570% to +2.249%) | −0.681% (−3.366% to +1.304%) |
| F | Switch on vs off in the same binary | −1.612% (−3.698% to +0.138%) | −0.270% (−1.381% to +0.899%) | −1.347% (−5.519% to +0.838%) |
| E | Keep one copy of the emitter | −1.677% (−3.025% to −0.078%) | +2.712% (+2.172% to +3.735%) | +1.275% (−0.330% to +1.898%) |
| D | Mark the emitter cold | −2.185% (−2.479% to −1.821%) | −0.284% (−0.734% to −0.120%) | −0.042% (−0.723% to +0.289%) |

Each initial trial used one mini. In a separate repeat of the first write barrier trial, Splay CPU time changed by −2.320% (−3.010% to −1.112%) over 96 pairs per host.

To isolate the generated code, we compared the same experimental executable with the optimization enabled and disabled over 192 fresh pairs on E and F. CPU time changed by −2.154% (−3.335% to −1.212%) on Splay, −0.819% (−1.809% to +0.266%) on RegExp and +0.397% (−0.303% to +1.581%) on NavierStokes. This switch exists only in the experiment.

Marking the emitter cold while changing both store paths improved Splay by 2.10%. However, 108 more RayTrace pairs showed a CPU change of +1.100% (+0.324% to +2.978%). Another 720 NavierStokes pairs showed +0.245% (+0.084% to +0.449%). The NavierStokes images contained none of the new comparisons. We also withheld this build. We repeated one untimed NavierStokes check that timed out and discarded an application batch with a different embedded path. Both issues concerned this second prototype. The final comparison verified the bundle and bytecode hashes again.

In a separate check, four modes rotated through all positions in 16 rounds per mini. The first column compares that broader change with the control. The second uses a switch in a separate executable. Each comparison uses 48 pairs per input.

| Workload | Release CPU | Switch on vs off CPU |
| --- | ---: | ---: |
| splay | −1.939% (−2.881% to −0.385%) | −1.260% (−2.222% to +0.209%) |
| ray | −0.198% (−2.794% to +4.294%) | −0.208% (−2.317% to +2.174%) |
| crypto | −1.180% (−3.034% to +0.767%) | −0.118% (−1.225% to +1.464%) |
| navier-stokes | +0.385% (−0.402% to +1.150%) | +0.049% (−0.617% to +1.106%) |

### Restricting the change to stores with two layouts

For the last three trials we kept the original branches for stores with one layout. Two trials specialized the Rust emitter at compile time. The third used a single emitter with a boolean parameter. Each trial used one mini for 22 pairs per fixed input and 12 pairs per application. Negative percentages mean less process CPU time.

| Mini | Trial | Splay | RegExp | NavierStokes | RayTrace | 13 apps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| F | Separate emitters marked cold | −1.850% (−2.670% to −0.342%) | +0.346% (−0.121% to +1.354%) | +0.004% (−1.526% to +0.740%) | +0.410% (−0.626% to +2.083%) | +0.123% (−0.102% to +1.866%) |
| D | Separate emitters | −1.808% (−5.176% to +0.454%) | −0.380% (−1.114% to +2.791%) | +0.435% (−2.161% to +1.468%) | −1.996% (−5.662% to +1.944%) | −0.637% (−1.942% to +1.105%) |
| E | Single emitter marked cold | −2.339% (−2.532% to −1.676%) | −0.021% (−0.218% to +0.330%) | +0.196% (−0.086% to +0.693%) | −0.006% (−0.361% to +0.456%) | +0.165% (−0.601% to +0.372%) |

To check for host effects, we then ran all three executables and the control on each mini. Each input rotated through all four positions. The table covers 96 pairs per fixed input and 48 per app.

| Mini | Trial | Splay | RegExp | NavierStokes | RayTrace | 13 apps |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| All | Separate emitters marked cold | −2.157% (−2.746% to −1.511%) | +0.217% (−0.136% to +0.531%) | +0.221% (−0.198% to +0.446%) | −0.433% (−1.996% to +0.806%) | −0.092% (−0.292% to +0.223%) |
| All | Separate emitters | −1.889% (−2.218% to −1.480%) | +0.030% (−0.298% to +0.467%) | +0.386% (−0.067% to +0.903%) | −0.038% (−0.948% to +1.187%) | −0.068% (−0.364% to +0.107%) |
| All | Single emitter marked cold | −1.916% (−2.310% to −1.629%) | +0.044% (−0.242% to +0.542%) | +0.029% (−0.216% to +0.456%) | +0.151% (−1.022% to +1.157%) | −0.077% (−0.742% to +0.054%) |

We selected the two specialized cold emitters. This variant had the largest median Splay reduction across the three hosts. None of the other fixed or application rows in the screening run showed a clear increase in CPU time. The three release builds matched the selected executable byte for byte. The screening set omitted Richards.

### Correctness

All 21 paired inputs matched on output and fuel. The native ARM test checks the beginning and end of the nursery, high unsigned offsets and an empty nursery. Four JavaScript programs exercise alternating layouts, a switch to an accessor, numeric branches and mixed reference and number writes. We checked their results against Node and Bun. Both Ibex builds agreed in interpreter and JIT modes at 25 fuel limits, three JIT thresholds, under GC stress and with a timeout. We also checked the outputs and fuel on Linux.

The candidate’s ARM VM and SSA suites passed 474 tests. Linux passed 1,196 tests. Both ARM modes passed the conformance, library and Test262 core harnesses and the stress reruns of conformance and libraries. The JIT harness used `--jit-threshold 2`.

We kept the native test. It also passed against the original implementation, along with the rest of the ARM VM and SSA tests. With only the test added, the release engine and bytecode compiler were both byte-for-byte identical to the control.

[Inputs, release hashes, timings, counter values, controls and test programs](results-js-engines-m6-jit.json) are under `arm64ReferenceBarrier`. The `commit` field identifies the local trial. To reproduce it, extract `arm64ReferenceBarrier.candidatePatch` as a string and use `git apply` on [da1e6b41](https://github.com/expo/ibex/commit/da1e6b41a8c7cd269e93f1355a667405ada396e1). We verified that the patch recreated each tested source file.

## Bun 1.5.0 and Node 26.15.1 on ARM64 and x86-64

The comparison uses [Ibex 896561e9](https://github.com/expo/ibex/commit/896561e92be79e60c94eadbffe5afadd4c20e4f7), [Bun 1.5.0](https://github.com/oven-sh/bun/releases/tag/bun-v1.5.0) and [Node 26.15.1](https://nodejs.org/dist/v26.15.1/). Bun 1.5.0 shipped on December 18 at 22:02 UTC. We verified the release archives and rebuilt the applications from a single package lock. The ten JavaScript bundles matched across three ARM64 M6 Mac minis and one x86-64 Ryzen 5 3600 Linux host. Ibex ran with the JIT enabled on both platforms. This study covers desktop runners. The [Android comparison](jitless-arm-mobile.md#android-interpreter-and-experimental-jit-on-december-18) measures a different runtime configuration.

### V8-v7 with both run orders

Higher scores win. Each host rotated engine order three times and repeated those rotations in reverse. Each value is the median of 18 scores on M6 or six scores on Ryzen. We used the same classic script for each engine, with `node:vm` for Bun and Node, and 512 MiB of heap for Ibex. The aggregate score has its own median and is excluded from the count of wins.

| Workload | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 7011 | **80880.5** | 71488.5 | 46164 | **47177.5** | 37217 |
| DeltaBlue | 10849.5 | 127280.5 | **173050.5** | **97600** | 64610.5 | 90357 |
| Crypto | 31553 | **111011.5** | 79094 | **59647.5** | 53511 | 48184 |
| RayTrace | 25959 | **256628** | 187698 | 72963 | **107668** | 104486 |
| EarleyBoyer | 23228.5 | 138929 | **141971** | 55429.5 | **72760** | 72559 |
| RegExp | **38769** | 37259.5 | 22592.5 | 17067 | **18456** | 10370 |
| Splay | 37188.5 | **61016.5** | 44073.5 | **44930** | 25796 | 30726 |
| NavierStokes | **90065** | 62268 | 65381 | **69045.5** | 42993 | 48256 |
| Score | 26225.5 | **95965** | 78832.5 | **52465.5** | 47838.5 | 44847.5 |

NavierStokes won on all three Macs. RegExp won on two. On the fixed DeltaBlue workload, the JIT reported 36 compiled functions on Ryzen and nine on M6. Richards had 17 on each. Counts alone cannot explain the timing gaps. The machines were shared, so the narrow margins deserve a repeat on an idle host. A cross-machine score difference mixes processor, OS and compiler effects.

### Application timings with Bun 1.5.0

Cells give **Ibex / Bun / Node** in milliseconds in the second batch. Lower is faster. Execution time covers work inside the application. Process time also includes startup and shutdown. Ibex loads precompiled bytecode, while the other engines load JavaScript. All application checksums matched.

| Workload | M6 execution | M6 process | Ryzen execution | Ryzen process |
|---|---:|---:|---:|---:|
| `react-tsx-native` | 6 / 4 / 9 | 8.399 / 12.044 / 28.8 | 13 / 13 / 30 | 19.843 / 36.179 / 62.146 |
| `react-dom-ssr` | 15 / 10 / 13 | 19.77 / 22.155 / 37.499 | 44 / 31 / 41 | 55.378 / 64.34 / 82.044 |
| `edge-api-hono` | 4 / 4 / 4 | 7.443 / 14.728 / 29.633 | 11 / 10 / 13 | 18.351 / 31.791 / 45.511 |
| `graphql-engine` | 24 / 18 / 17 | 30.129 / 34.239 / 47.036 | 47 / 48 / 50.5 | 61.607 / 86.328 / 102.624 |
| `search-etl-minisearch` | 17 / 14 / 19 | 19.619 / 22.176 / 40.087 | 44 / 42 / 56 | 51.717 / 67.696 / 94.318 |
| `css-linter-postcss` | 13 / 7 / 7 | 15.277 / 15.191 / 28.408 | 31 / 22 / 30.5 | 38.512 / 47.715 / 67.661 |
| `prettier-format-js` | 63.5 / 36 / 40 | 71.624 / 54.685 / 72.602 | 121 / 103 / 99 | 138.706 / 149.258 / 158.053 |
| `async-sse-pipeline` | 3 / 2 / 3 | 4.784 / 9.319 / 22.584 | 8 / 6 / 9 | 15.745 / 28.554 / 45.302 |
| `protocols-msgpack-xml-csv` | 28 / 13 / 15 | 32.032 / 22.723 / 37.942 | 54 / 40.5 / 57 | 63.88 / 69.274 / 95.854 |
| `spatial-delaunay-rbush` | 15 / 9 / 11 | 16.98 / 16.839 / 31.711 | 27 / 22 / 34 | 33.333 / 44.192 / 68.007 |
| `exact3-shop-page` | 0.185 / 0.206 / 0.333 | 6.372 / 16.188 / 32.91 | 0.459 / 0.442 / 0.737 | 10.029 / 25.559 / 39.786 |
| `server-access-log` | 0.35 / 0.444 / 0.737 | 7.859 / 16.305 / 33.065 | 1.052 / 1.187 / 1.976 | 18.571 / 35.292 / 59.327 |
| `server-position-feed` | 0.593 / 0.48 / 0.773 | 9.991 / 16.999 / 34.609 | 1.476 / 0.995 / 1.697 | 23.301 / 32.652 / 54.496 |

For each batch and host we used 48 fresh runs per engine on each of ten standalone applications. Ibex compiled the native TSX application directly. The other three applications used 36 samples with two warmups and eight timed iterations. We took the median of host medians for M6. The shortest workloads can tie at the precision of the timer. Ties count separately.

| Batch | Execution wins | Execution ties for first | Process wins |
|---|---:|---:|---:|
| M6 first | 0 | 1 | 9 |
| M6 repeat | 2 | 1 | 9 |
| Ryzen first | 1 | 2 | 13 |
| Ryzen repeat | 2 | 1 | 13 |

The M6 repeat added execution wins on Exact shop and the server access log. Hono tied for first both times. On M6, the same four workloads trailed on process time in both batches. These were PostCSS, Prettier, the protocol parsers and Delaunay/RBush.

### Bundling and runtime costs

Eight of ten standalone bundles changed with Bun 1.5.0. We reproduced the previous bundles byte for byte with Bun 1.4.5. On each Mac we ran Bun 1.4.5, Bun 1.5.0 and the same Ibex build on both sets of files. Each of the 18 rounds shuffled applications. Engine and bundle combinations rotated through all six positions for a total of 3,240 fresh launches.

Changes below compare sums for the ten apps within each host and round. Negative values mean less time. Parentheses give 95% percentile bootstrap intervals for the median paired change over 54 rounds. We used 4,000 resamples with seed 6062. Each row is exploratory.

| Change | Execution time | Process time | Process CPU |
|---|---:|---:|---:|
| New Bun runtime, older bundles | −4.000% (−5.600 to −3.540) | +2.435% (+0.622 to +3.992) | +1.654% (+0.787 to +2.272) |
| New Bun runtime, newer bundles | −4.762% (−6.034 to −3.718) | +1.337% (−0.279 to +3.632) | +0.947% (−0.039 to +1.721) |
| New bundles, Bun 1.5.0 | −0.954% (−1.961 to +0.914) | +0.293% (−2.352 to +2.339) | +0.450% (−0.820 to +1.348) |
| New bundles, Ibex | −0.585% (−1.355 to +0.494) | +0.052% (−0.607 to +0.629) | −0.039% (−0.916 to +0.464) |
| New Bun runtime and new bundles | −4.675% (−5.874 to −3.996) | +2.055% (+1.121 to +3.830) | +1.813% (+1.163 to +2.156) |

Bun 1.5.0 reduced in-app time on both sets of bundles. Whole-process time rose when we changed both the runtime and the bundles. Changing only the bundles had no clear effect on total Ibex time.

### ARM64 experiments on the same inputs

The three initial trials used different Macs. One read the current global data slot directly during field comparisons. Another tested integers before strings when expanding compressed values and cleared known pointer tags with XOR. The third skipped a redundant test at entry to a chain of global reads. None showed a clear overall CPU win across the applications.

We then tested three smaller changes against the same control on all three Macs. The first clears the tag on boxed numbers, cells and BigInts with XOR. The second also derives immediate values from the payload without four conditional branches. The third delays the checked array read guards until after the string and number cases.

Each Mac ran 28 application rounds and eight fixed rounds with all four binaries, then 60 and ten rounds with just the control and the arithmetic change. Every run used the same bytecode and checked results and fuel. We rotated the order for each workload. The table gives paired changes in total child CPU with the same bootstrap method. Fixed work holds the iteration count constant for each V8-v7 workload.

| Change | 13 applications | Eight fixed workloads |
|---|---:|---:|
| Clear tags with XOR | −0.026% (−0.160 to +0.092) | −0.041% (−0.850 to +0.372) |
| Also decode immediate values with arithmetic | −0.279% (−0.426 to −0.119) | +0.476% (−0.230 to +1.051) |
| Defer checked read guards | −0.115% (−0.246 to +0.027) | −0.281% (−0.783 to +0.467) |
| Repeat arithmetic decoding with XOR | −0.226% (−0.428 to −0.021) | +0.119% (−0.507 to +0.831) |

The first comparison flagged EarleyBoyer and NavierStokes. The repeat also flagged MiniSearch and Delaunay/RBush. To check these effects we ran 30 additional pairs per Mac for each selected V8 workload and 128 per Mac for each selected application. The last column includes the initial comparison, the repeat and the focused runs.

| Workload | Four binaries | Two binaries | Focused runs | All pairs |
|---|---:|---:|---:|---:|
| EarleyBoyer | +0.979% (+0.113 to +2.124) | +0.115% (−0.706 to +1.649) | −0.146% (−0.510 to +0.053) | −0.051% (−0.239 to +0.134) |
| NavierStokes | +0.613% (+0.289 to +0.980) | +0.681% (+0.034 to +1.078) | +0.703% (+0.489 to +0.894) | +0.681% (+0.473 to +0.858) |
| MiniSearch | +0.108% (−0.338 to +0.301) | −0.686% (−1.271 to −0.302) | +0.174% (−0.155 to +0.452) | −0.087% (−0.299 to +0.164) |
| Delaunay/RBush | −0.460% (−0.896 to +0.141) | +0.420% (+0.084 to +0.915) | −0.108% (−0.277 to +0.025) | −0.057% (−0.175 to +0.109) |

On mini E the control and the arithmetic version each reported 184 compiled functions across the 21 workloads. The traces included section lengths for 141 compilation events per build. Their hot sections had the same lengths. Their out-of-line sections fell from 421,132 to 365,880 bytes, a saving of 76 bytes at each of 727 expansion sites. Total reported code allocation fell from 3,801,088 to 3,604,480 bytes. These sums span separate processes.

We kept the existing ARM64 decoder. The arithmetic version reduced total application CPU time by 0.226% on repeat, but NavierStokes used 0.681% more CPU over 144 pairs, with a slowdown on each Mac. The EarleyBoyer increase disappeared on repeat. Neither application showed a clear change over all 648 pairs.

We extended the existing ARM64 slot-copy test to include undefined and false. All 209 ARM64 tests and 880 x86-64 tests in the SSA library passed. Three extra loops exercised compiled object field, array and captured variable reads. Results and fuel agreed between builds under fuel limits, collection stress and different compilation thresholds. On Linux the runtime executable was identical. The compiler includes the ARM64 emitter and changed, but both compiler builds produced identical bytecode for the suite and 13 application sources.

[Machine-readable results](results-js-engines-m6-jit.json) under `bun150ArmAndX64` include hashes, engine orders, application results, paired samples and diagnostic runs.

## ARM64 object branches and loop fuel

On December 19, 2026, we compared a macOS ARM64 type check with [70b721d9](https://github.com/expo/ibex/commit/70b721d9ec1c52d25a4169512171f1530280afef). A type branch can now test a single bit after classifying the value. Only object pointers need a header read. React TSX showed the largest repeatable gain. The other targets keep their previous paths.

### Paired CPU time on three M6 minis

Negative changes favor the new code. The table shows medians of 180 paired rounds with the JIT and 192 paired rounds in separate interpreter-only builds. We used the same bytecode, checked output and fuel, warmed both binaries and reversed their order every second round. We summed the 13 CPU times within each round before taking the ratio. Parentheses give 95% bootstrap intervals from 4,000 resamples. The row estimates are exploratory. We did not adjust for multiple comparisons.

| Application | JIT enabled | Interpreter only |
|---|---:|---:|
| react-tsx-native | −1.314% (−1.540 to −1.013) | −1.046% (−1.226 to −0.812) |
| react-dom-ssr | −0.556% (−0.718 to −0.436) | −0.206% (−0.295 to −0.106) |
| edge-api-hono | −0.054% (−0.559 to +0.321) | −0.272% (−0.520 to +0.074) |
| graphql-engine | −0.533% (−0.653 to −0.415) | −0.228% (−0.288 to −0.088) |
| search-etl-minisearch | −0.189% (−0.426 to −0.008) | −0.599% (−0.766 to −0.374) |
| css-linter-postcss | −0.569% (−0.735 to −0.407) | +0.299% (+0.083 to +0.536) |
| prettier-format-js | −0.064% (−0.196 to +0.077) | −0.432% (−0.496 to −0.301) |
| async-sse-pipeline | −0.044% (−0.306 to +0.421) | −0.579% (−0.898 to −0.230) |
| protocols-msgpack-xml-csv | +0.240% (+0.066 to +0.459) | +0.133% (−0.048 to +0.377) |
| spatial-delaunay-rbush | −0.207% (−0.429 to +0.037) | −0.565% (−0.652 to −0.406) |
| exact3-shop-page | +0.343% (−0.247 to +0.780) | +0.739% (+0.035 to +1.190) |
| server-access-log | +0.057% (−0.411 to +0.386) | +0.232% (−0.096 to +0.466) |
| server-position-feed | −0.322% (−0.512 to −0.138) | +0.169% (−0.027 to +0.328) |
| **All 13** | −0.190% (−0.238 to −0.112) | −0.295% (−0.342 to −0.218) |

The JIT build used less total app CPU on each mini. The protocol regression also appeared in the initial four-way comparison. Two alternatives changed the table index and the order of the object check. Both made protocol parsing slower. In the interpreter-only build the Exact shop page and PostCSS used more CPU. These are desktop CLI measurements. Neither phone build enables this change. The [open issue](../issues/20261219-recover-protocol-postcss-and-shop-cpu.md) tracks all three CPU increases.

We also tried the change on Linux x86-64 on a Ryzen 5 3600. The 13 applications used 0.659% less CPU in 40 pairs and 0.496% less in a 28-pair repeat. But the total for eight fixed V8 inputs rose 1.190% in six pairs. In a further 32 pairs each, Crypto used 4.554% more CPU and RegExp used 1.477% more. We excluded this target and verified the final Linux binary matched the original SHA-256.

### V8-v7 and applications with Bun and Node

Each engine ran the same classic script. We used `node:vm` for Bun and Node, and `--jit --no-lockdown --max-heap-mb 512` for Ibex. We rotated the three engines three times on each Mac. Higher scores win. The medians below use nine runs per engine. The last column gives the change in CPU time for the same amount of work over a separate 24 pairs. Across those eight fixed inputs the CPU change was −0.231% (−0.519 to +0.098).

| V8-v7 | Ibex | Bun 1.5.0 | Node 26.15.1 | Fixed CPU change |
|---|---:|---:|---:|---:|
| Richards | 9415 | **103414** | 74724 | +0.011% (−0.448 to +0.409) |
| DeltaBlue | 13885 | 169196 | **221773** | −0.132% (−0.672 to +0.177) |
| Crypto | 41718 | **165159** | 100284 | +0.125% (−0.101 to +0.577) |
| RayTrace | 34523 | **339655** | 229619 | −0.499% (−0.829 to −0.100) |
| EarleyBoyer | 26452 | 179932 | **184347** | +0.080% (−0.137 to +0.243) |
| RegExp | 47553 | **47870** | 26119 | +0.211% (−0.017 to +0.551) |
| Splay | 50215 | **71239** | 45953 | +0.370% (−0.564 to +0.720) |
| NavierStokes | **120352** | 72864 | 79542 | +0.501% (−0.026 to +1.139) |
| Score | 33955 | **118587** | 94051 | — |

The one-minute load at the start of a timed run reached 10.69 on D, 4.21 on E and 2.07 on F. We kept every run. RegExp trailed Bun by 0.66% on the pooled median. The paired fixed-work interval spans zero, so the change in rank alone does not establish a regression.

The application medians use 48 samples per engine and host from `bench/real-apps.mjs` and 36 for each of the three extra applications from `bench/run.mjs --apps`. Each cell gives the median of three host medians in milliseconds. Ties at the timer’s resolution do not count as wins.

| Application | Ibex in-app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 7 | **5** | 10 | **9.6935** | 14.1332 | 33.2435 |
| react-dom-ssr | 16 | **10** | 13 | **20.0254** | 20.8253 | 37.8142 |
| edge-api-hono | **3** | **3** | **3** | **5.0559** | 10.9662 | 24.3969 |
| graphql-engine | 27 | **20.5** | **20.5** | **32.8608** | 37.9472 | 54.7371 |
| search-etl-minisearch | 25 | **23** | 31.5 | **28.2441** | 34.8046 | 60.7741 |
| css-linter-postcss | 19 | **11** | 13 | **23.3187** | 24.2476 | 42.048 |
| prettier-format-js | 78.5 | 51 | **46.5** | 88.4334 | **69.43** | 83.7931 |
| async-sse-pipeline | 4 | **3** | 5 | **8.4746** | 15.0771 | 33.8775 |
| protocols-msgpack-xml-csv | 40 | **22** | 29 | 45.8175 | **39.0479** | 65.0837 |
| spatial-delaunay-rbush | 20 | **13.5** | 19 | **23.5053** | 25.1483 | 46.8362 |
| exact3-shop-page | **0.2** | 0.206 | 0.301 | **5.874** | 14.577 | 29.285 |
| server-access-log | 0.336 | **0.328** | 0.547 | **6.952** | 13.109 | 28.03 |
| server-position-feed | 0.751 | **0.512** | 0.898 | **12.28** | 21.104 | 40.198 |

### Why the protocol helper lost fuel

[The original report](../issues/closed/20261217-arm64-jit-drops-two-fuel-ticks.md) showed two or three missing ticks when the JIT compiled function 394. We restored the original bytecode and verified its SHA-256. We then replayed it and the new bundle on D, E and F. Each comparison covered interpreter and adaptive entry, forced adaptive entry, and 31 fixed thresholds. The original executable reproduced every deficit. `70b721d9` charged 2,064,669 ticks on every run.

The [ARM64 type fix](https://github.com/expo/ibex/commit/1669f1dcd79a2ba4209f852c8407c26421cccd3c) already corrected the branch at PC 3. Restoring just the former object check on F made the helper exit at PC 7 again and reproduced all deficits. The wrong branch skipped a loop. The regression test now checks the pause sequence and final fuel even when both branches produce the same result. In that test the original behavior printed zero and spent 98 ticks. The interpreter and corrected JIT printed zero and spent 144.

### Other trials

Forcing 15 more DeltaBlue methods raised the compilation count from 9 to 35 including retries. On D, median CPU time over three trials changed from 1,004.1 to 1,004.8 ms. A retry that handled two reads from the same global object removed nine exits at PC 296 in one caller, but nine other exits still retired the entry. We kept the existing admission rules.

Across 36 pairs, jumping directly from an argument comparison to the selected branch cost 1.922% more CPU on DeltaBlue. Reading the arguments directly changed CPU time by +0.186% and inlining the selection by −0.061%. Both intervals included zero. Across 72 rounds of the 13 apps, the three changes gave −0.089%, +0.049% and +0.152% respectively. We discarded all three.

See `arm64CallerAdmission` in the [data](results-js-engines-m6-jit.json) for the controls, per-round totals, per-host engine results and replay by threshold.

## Replacement loops with an explicit method read

On December 19, 2026, we compared the JIT with [29d2ba34](https://github.com/expo/ibex/commit/29d2ba347b41065ab1f14f616823c89ba99b203e). When a closure reads an array and a RegExp from registers, it can still look up `replace` separately. The JIT now recognizes that bytecode shape. It can process a sequence of discarded replacements after checking the live method, array, RegExp and replacement string. It stops before an observable operation, such as a custom method on the next element. The interpreter-only build is unaffected.

### Fixed-work RegExp

| Platform | Initial change | Final change | Final vs. same binary with replacement scans off |
|---|---:|---:|---:|
| M6 | −4.307% (−4.930 to −3.832) | −4.658% (−5.545 to −3.779) | −3.477% (−5.725 to −2.130) |
| Ryzen | −4.552% (−4.902 to −4.196) | −4.281% (−4.705 to −3.765) | −4.448% (−4.718 to −3.948) |

Negative changes favor the patch. The first comparison used 40 pairs on each M6 mini and 30 on 450b. For the final build we rotated the control, the new binary and that binary with `IBEX_JIT_NO_REPLACE_SCAN=1` through 24 rounds per host. The last column measures the effect of enabling replacement scans within the same executable. On the three Macs, six additional runs per mode showed 4.85% to 4.91% fewer retired instructions than the control. With replacement scans disabled, the instruction difference was below 0.05% on each Mac. Disabling them before this patch changed CPU time by −0.284% on D and −0.110% on 450b, with both intervals spanning zero.

We also tried comparing the entire slice of tagged string references at once and doubling the work allowed for global replacement trials. Neither showed a clear improvement. We kept the original comparison and trial budget.

We built both versions with Rust 1.99.1 in release mode on each machine. Its macOS binary differed from the previous report. The three macOS control binaries had the same hash. The three final binaries also matched one another. Input hashes, application outputs and fuel counts matched the previous run. Every timed comparison within Ibex used identical bytecode and checked output and fuel. We warmed each binary and workload, randomized workload order and rotated engine positions. Entries show median paired CPU changes with 95% bootstrap intervals from 4,000 resamples. We summed each suite within a round before computing ratios. Individual rows are exploratory, without a multiple-comparison adjustment.

### V8-v7 scores and CPU for fixed work

All three engines ran the same classic script. Bun and Node used `node:vm.runInThisContext` and Ibex used `--jit --no-lockdown --max-heap-mb 512`. Each engine ran once in each position per host. Scores are medians of nine runs on the minis and three on 450b. Higher scores win. The CPU columns come from 24 separate pairs on M6 and 14 on 450b.

| Workload | M6 Ibex | Bun | Node | M6 CPU change | Ryzen Ibex | Bun | Node | Ryzen CPU change |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Richards | 7092 | **83539** | 68518 | +1.710% (−1.883 to +7.378) | **46119** | 45444 | 37237 | +0.966% (−0.517 to +2.315) |
| DeltaBlue | 12232 | 128699 | **169427** | −0.338% (−5.388 to +2.745) | **96889** | 66422 | 91719 | +0.435% (−0.291 to +1.515) |
| Crypto | 36445 | **117364** | 75205 | +0.160% (−2.102 to +3.017) | **58664** | 53265 | 47778 | −0.408% (−1.493 to +0.923) |
| RayTrace | 25553 | **262326** | 208011 | +3.693% (+0.533 to +10.430) | 76367 | **108630** | 104190 | +1.566% (−0.961 to +3.144) |
| EarleyBoyer | 25189 | 134968 | **151184** | +1.221% (−2.940 to +10.296) | 55423 | **72845** | 72386 | +0.181% (−0.204 to +0.768) |
| RegExp | **40448** | 35766 | 22775 | −4.555% (−7.463 to +5.228) | 18110 | **18402** | 10243 | −4.329% (−5.202 to −3.981) |
| Splay | 38032 | **55699** | 38447 | −0.703% (−5.141 to +3.589) | **44496** | 25792 | 17423 | −0.257% (−1.911 to +0.665) |
| NavierStokes | **91768** | 62922 | 66417 | +4.006% (−0.171 to +8.219) | **69016** | 42950 | 48282 | +0.684% (−0.009 to +1.811) |
| Overall | 28025 | **98442** | 77876 | +2.133% (+0.593 to +3.418) | **52931** | 47514 | 42684 | +0.018% (−1.069 to +0.334) |

The timed RegExp score was 13.09% above Bun on M6 and 1.59% below Bun on Ryzen. These were shared machines. The highest one-minute loads at the start of a timed run were 15.62 on D, 10.11 on E, 10.98 on F and 1.55 on 450b. We kept every run. Use the fixed-work comparisons to estimate the effect of the code change.

### Checking the higher M6 CPU times

The first 24 pairs with the final binary showed a 2.133% CPU increase across the eight inputs. RayTrace was up 3.693%. We repeated the suite and ran RayTrace separately with the same binaries and inputs.

| Fixed work on M6 | Pairs | CPU change |
|---|---:|---:|
| Eight inputs, repeat | 42 | +0.021% (−0.861 to +1.891) |
| Eight inputs, both batches | 66 | +1.285% (−0.534 to +2.311) |
| RayTrace, separate run | 72 | +1.003% (−0.644 to +2.559) |
| RayTrace, first three batches | 138 | +1.329% (+0.351 to +2.189) |

RayTrace retired nearly the same number of instructions on each Mac. Comparing medians of four runs per binary gave +0.001% on D, −0.043% on E, −0.083% on F. On Ryzen, 42 more rounds gave +0.147% (−0.362 to +0.834) for RayTrace and −0.048% (−0.298 to +0.226) for NavierStokes.

For a final check on RayTrace we rotated four modes over 72 rounds. A second copy of the control binary changed CPU time by −0.086% (−0.516 to +0.391) relative to the first. The new build changed it by −0.259% (−0.805 to +0.964). Within the new binary, enabling replacement scans changed RayTrace CPU time by −0.327% (−1.076 to +0.523). Comparing the geometric means of the two new and two original times within each round gave +0.473% (−0.145 to +1.405).

Across all 210 pairs, counting only the ordinary control and final build, RayTrace CPU time changed by +0.946% (−0.216 to +1.500). Elapsed time changed by +0.536% (−0.278 to +1.878). The final control did not reproduce the earlier increase. The combined interval still allows a small regression, so we count only RegExp as a confirmed gain from this change.

### Applications

Across 13 applications the final CPU change was +0.294% (−0.066 to +0.605) in 84 pairs on M6 and −0.100% (−0.365 to +0.183) in 36 pairs on Ryzen. In the first M6 comparison React server rendering took 0.460% more CPU (+0.047 to +1.219). The final comparison gave −0.010% (−0.914 to +1.787).

We repeated the 13 applications for another 162 rounds on M6. The total CPU change was −0.288% (−0.744 to −0.062) relative to the original build and −0.063% (−1.009 to +0.447) relative to the same executable with replacement scans disabled. React server rendering changed by +0.224% (−1.102 to +1.688) relative to the original build. On D, MiniSearch had taken 4.622% more CPU in the first 28 pairs with the final binary. The repeat on D gave +0.587% (−3.926 to +4.365). Across the three minis the repeat gave −0.095% (−1.780 to +0.854).

The tables show milliseconds, with lower times better. We used 48 samples per engine and host from `bench/real-apps.mjs` and 36 for the three additional workloads from `bench/run.mjs --apps`. M6 figures are medians of the three host medians. We count only outright wins. Hono tied on M6. React TSX and GraphQL tied for first on Ryzen.

#### M6 application medians

| Application | Ibex in-app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 8 | **6** | 12 | **11.4925** | 15.3524 | 36.9369 |
| react-dom-ssr | 17 | **11** | 15 | **22.8742** | 23.728 | 43.7673 |
| edge-api-hono | 3 | 3 | 3 | **5.2286** | 11.4065 | 24.2457 |
| graphql-engine | 24 | **18** | 19 | **30.6909** | 33.3094 | 50.1837 |
| search-etl-minisearch | 24 | **21** | 29 | **27.1426** | 32.8595 | 56.8715 |
| css-linter-postcss | 14 | **7.5** | 8 | 16.8418 | **15.8519** | 30.4837 |
| prettier-format-js | 74 | 44 | **42** | 83.2625 | **62.5686** | 78.1872 |
| async-sse-pipeline | 4 | **3** | 4 | **7.1926** | 12.1334 | 29.1883 |
| protocols-msgpack-xml-csv | 35 | **16** | 20 | 39.2182 | **28.1585** | 46.8708 |
| spatial-delaunay-rbush | 20 | **13** | 17 | **23.5885** | 23.7669 | 44.4391 |
| exact3-shop-page | **0.169** | 0.196 | 0.302 | **5.443** | 13.213 | 28.252 |
| server-access-log | **0.426** | 0.463 | 0.754 | **9.042** | 18.152 | 37.08 |
| server-position-feed | 0.721 | **0.478** | 0.798 | **11.507** | 17.412 | 35.695 |

#### Ryzen application medians

| Application | Ibex in-app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 29 | **19.8792** | 35.8771 | 62.1379 |
| react-dom-ssr | 44 | **31** | 40 | **55.3277** | 64.0392 | 81.984 |
| edge-api-hono | 11 | **10** | 14 | **18.235** | 31.5045 | 45.1607 |
| graphql-engine | 47 | 47 | 51 | **61.3716** | 85.7784 | 103.2871 |
| search-etl-minisearch | 44 | **42** | 57 | **51.6019** | 66.7336 | 94.2592 |
| css-linter-postcss | 31 | **22** | 31 | **38.5079** | 47.6825 | 67.5477 |
| prettier-format-js | 121 | 102 | **98** | **138.8382** | 147.9644 | 157.1666 |
| async-sse-pipeline | 8 | **6** | 9 | **15.4639** | 28.1918 | 45.1275 |
| protocols-msgpack-xml-csv | 54 | **40** | 56 | **63.8147** | 69.3391 | 95.1258 |
| spatial-delaunay-rbush | 27 | **22** | 35 | **33.4758** | 44.0455 | 67.4702 |
| exact3-shop-page | 0.451 | **0.444** | 0.749 | **10.4** | 25.942 | 40.541 |
| server-access-log | **1.049** | 1.199 | 2.005 | **18.394** | 35.538 | 59.952 |
| server-position-feed | 1.502 | **1.001** | 1.716 | **23.756** | 33.268 | 54.49 |

See `explicitReplacementScans` in the [data](results-js-engines-m6-jit.json) for the controls, hashes, fuel checks, per-round CPU totals, per-host scores and app timings.

## Returning early after a limit check

On December 19, 2026, we compared the release with [7adff147](https://github.com/expo/ibex/commit/7adff147af5592f45d482a13e5db3a9b554e3d9d). In the protocol benchmark, a method checks whether the next write will fit. The common path returns undefined. The macOS ARM64 VM can now make that decision at a property call or a saved method call after verifying the bytecode and checking the live receiver, fields and argument. Only the JIT build with a runtime hook uses this path. An observable read, coercion or growth still runs the original method. See [LLP 0007.019 §2.2](../llp/0007.019-wave17-apply-super-assign-hofs-builtins.rfc.md).

We built the ARM64 CLI without JIT support on F before and after the patch. The SHA-256 digests of the two executables matched. This check covers the macOS interpreter build. For phone measurements see the [separate Android comparison](jitless-arm-mobile.md#android-interpreter-and-experimental-jit-on-december-18).

### Paired process CPU

| M6 workload | Rounds across hosts | Change from original | Change from same binary with check disabled |
|---|---:|---:|---:|
| Protocols, initial property call only | 264 | −0.854% (−1.069 to −0.709) | −1.743% (−1.951 to −1.494) |
| Protocols, both call forms | 288 | −2.750% (−2.835 to −2.660) | −3.060% (−3.178 to −2.963) |
| All 13 applications | 132 | −0.435% (−0.513 to −0.382) | — |
| All 13 applications, repeat | 126 | −0.688% (−0.756 to −0.586) | −0.465% (−0.562 to −0.387) |
| Fixed V8-v7 | 24 | +0.038% (−0.143 to +0.215) | — |
| Splay, initial | 24 | +1.037% (+0.151 to +2.283) | — |
| Splay, repeat | 216 | +0.029% (−0.126 to +0.180) | −0.114% (−0.279 to +0.063) |

Negative changes favor the patch. Each round randomized workload order and rotated process order within blocks. We summed CPU times before computing ratios for totals. Parentheses give central 95% intervals from 4,000 bootstrap resamples of the paired rounds. The two focused trials were on E and F. The full runs also included D, using the same executable. Each measured process matched the original result and fuel count on identical bytecode. The control used `IBEX_JIT_NO_LIMIT_GUARD=1`.

Protocols changed by −2.662% (−2.871 to −2.423) in the first suite and −2.780% (−2.958 to −2.680) in the repeat. A few small increases in the first suite warranted a second look.

| Application | First comparison | Repeat | Repeat vs. disabled |
|---|---:|---:|---:|
| css-linter-postcss | +0.268% (+0.071 to +0.513) | +0.193% (−0.147 to +0.470) | +0.188% (+0.008 to +0.301) |
| graphql-engine | +0.246% (+0.070 to +0.416) | −0.113% (−0.269 to −0.012) | +0.041% (−0.295 to +0.189) |
| react-dom-ssr | +0.262% (+0.119 to +0.385) | −0.265% (−0.453 to −0.019) | −0.076% (−0.348 to +0.255) |
| prettier-format-js | −0.147% (−0.277 to −0.024) | −0.174% (−0.278 to −0.040) | +0.029% (−0.228 to +0.135) |
| exact3-shop-page | −0.275% (−0.614 to +0.189) | −0.818% (−1.537 to −0.343) | −0.109% (−0.857 to +0.950) |

A scan at every byte offset for the necessary field reads, addition and less-than branch found one candidate in the 21 inputs, in Protocols. The other rows cannot take this return. The repeat on Splay retired about 0.2% more instructions across the machines, with no clear change in CPU time.

On Linux x86-64, where this optimization is inactive, the application total changed by −0.240% (−0.519 to −0.078) in 26 rounds. The fixed V8-v7 total changed by +0.075% (−1.182 to +1.163) in six rounds. The standard Richards and RegExp scores were close to Bun on that host. In 84 additional fixed-work pairs per benchmark, Richards changed by −0.053% (−0.801 to +0.283) and RegExp by +0.020% (−0.356 to +0.353). Small changes between different executables can reflect code placement and machine load.

### Comparison with Bun 1.5.0 and Node 26.15.1

Ibex won 1/8 V8-v7 scores, 2/13 in-app timings and 9/13 whole-process timings on M6 and 4/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings on Ryzen. Ties count as zero wins. V8-v7 uses the standard time-based harness, with each engine running once in each position per host. Higher scores are better. The M6 columns take the median across nine runs per engine. Ryzen uses three runs. All four hosts were shared. An archive transfer overlapped the last rotation and application runs on D, so we repeated its entire comparison after the transfer and used the repeat here. Its one-minute load averages at launch were 2.1–5.2 initially and 12.7–28.8 on the repeat. With the original D rotation, the three-host medians gave 2/8 V8-v7 scores, 1/13 in-app timings and 10/13 whole-process timings. The paired CPU checks give a better estimate of this patch’s effect than comparisons between runs at different loads.

RegExp illustrates how the load affected the combined scores. Ibex beat Bun on D in both sets of runs. When D was busier, its three scores for each engine moved below the other hosts’ scores. That changed which result occupied the middle of the nine scores for each engine. Across the three hosts the first medians were 51,197 for Ibex and 48,507 for Bun. The repeat put Bun ahead in the combined results. The fixed-work RegExp CPU change for Ibex was −0.390% (−0.703 to +0.017).

| RegExp by host | Ibex | Bun | Node |
|---|---:|---:|---:|
| D, first | **48100** | 47233 | 27421 |
| D, repeat | **23820** | 21317 | 15168 |
| E | 45823 | **47280** | 23978 |
| F | **53057** | 49831 | 28457 |

| V8-v7 | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 11258 | **85911** | 78286 | 46104 | **47538** | 37526 |
| DeltaBlue | 15187 | 150101 | **172125** | **97722** | 64842 | 93299 |
| Crypto | 44284 | **126695** | 73285 | **59789** | 53682 | 48039 |
| RayTrace | 35632 | **287190** | 220591 | 76071 | **108778** | 99973 |
| EarleyBoyer | 30614 | 150564 | **153701** | 55441 | 72403 | **72476** |
| RegExp | 45823 | **47280** | 23978 | 17946 | **18110** | 10515 |
| Splay | 45065 | **63558** | 48529 | **44836** | 25869 | 43541 |
| NavierStokes | **113526** | 65890 | 84652 | **69085** | 42993 | 48230 |
| Score | 33749 | **100966** | 95871 | **53039** | 47615 | 47104 |

The application tables give milliseconds. Lower times are better. Each host used 48 samples per engine in `bench/real-apps.mjs` and 36 in `bench/run.mjs --apps`. M6 values are the medians of the three host medians. In-app time excludes startup. Process time includes it.

#### M6 application medians

| Application | Ibex in-app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 9 | **6** | 12 | **11.6994** | 14.6292 | 37.9183 |
| react-dom-ssr | 21 | **13** | 17 | 26.1832 | **25.6752** | 46.5835 |
| edge-api-hono | **4.5** | 5 | 5 | **8.2136** | 16.0008 | 33.1689 |
| graphql-engine | 29 | 26.5 | **25** | **36.869** | 44.0426 | 62.2922 |
| search-etl-minisearch | 19 | **16** | 22.5 | **21.2457** | 23.824 | 45.3485 |
| css-linter-postcss | 16.5 | 9 | 9 | 20.2873 | **19.1045** | 35.7124 |
| prettier-format-js | 68.5 | 39 | 39 | 77.6234 | **57.0552** | 72.8297 |
| async-sse-pipeline | 3 | **2** | 3 | **5.6541** | 11.2067 | 27.4591 |
| protocols-msgpack-xml-csv | 37 | **20** | 24 | 43.7228 | **35.3069** | 54.9721 |
| spatial-delaunay-rbush | 21 | **16.5** | 20 | **25.066** | 27.6291 | 49.8073 |
| exact3-shop-page | 0.276 | **0.188** | 0.569 | **9.27** | 21.341 | 44.417 |
| server-access-log | 0.574 | **0.44** | 1.104 | **12.863** | 24.872 | 48.51 |
| server-position-feed | **0.656** | 0.679 | 1.341 | **11.168** | 21.874 | 45.78 |

#### Ryzen application medians

| Application | Ibex in-app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 30 | **19.87** | 36.1091 | 62.0076 |
| react-dom-ssr | 44 | **31** | 40 | **55.3807** | 63.7133 | 81.8228 |
| edge-api-hono | 11 | **10** | 14 | **18.4405** | 31.6968 | 45.666 |
| graphql-engine | 47 | 47 | 51 | **61.1873** | 85.075 | 102.3571 |
| search-etl-minisearch | 44 | **42** | 57 | **51.6222** | 68.0217 | 94.5941 |
| css-linter-postcss | 30 | **22** | 31 | **38.5777** | 47.408 | 67.9093 |
| prettier-format-js | 121 | 102 | **99** | **138.3793** | 147.6058 | 158.781 |
| async-sse-pipeline | 8 | **6** | 9 | **15.4611** | 28.2098 | 45.3161 |
| protocols-msgpack-xml-csv | 54 | **40** | 58 | **63.4495** | 69.4148 | 96.4847 |
| spatial-delaunay-rbush | 27 | **22** | 34 | **33.6724** | 44.0368 | 67.9942 |
| exact3-shop-page | 0.463 | **0.448** | 0.747 | **10.437** | 26.097 | 40.782 |
| server-access-log | **1.054** | 1.186 | 1.976 | **18.959** | 35.029 | 59.233 |
| server-position-feed | 1.501 | **1.005** | 1.753 | **23.658** | 33.192 | 54.771 |

See `earlyLimitReturn` in the [data](results-js-engines-m6-jit.json) for the controls, hashes, fuel checks, per-round CPU totals, per-host scores and app timings.

## Returning a record before filling its fields

On December 19, 2026, we compared the macOS ARM64 JIT with [cf108830](https://github.com/expo/ibex/commit/cf10883093fd86232b85c5290309a39f94f2ade4). Both timed builds used that revision as their base, before the [AOT heap change](https://github.com/expo/ibex/commit/3111bd0362cf7d5753c61b02a495003c48f39b9a). In RayTrace, an intersection method constructs a result, checks the numeric result of a method call and sometimes returns before writing any fields. Forcing compilation in a diagnostic build left the first saved call in the interpreter. Enabling saved calls moved the exit to the first field write. The new admission rule recognizes the early return and uses the existing checked calls and writes. It requires two returns of the same constructed value and at least two named writes to it.

The change is confined to the optional JIT. The interpreter-only CLI build omits the SSA crate. On macOS ARM64, a rebuild after correcting a test-only comparison matched the timed binary byte for byte. On Linux x86-64, the baseline and candidate JIT executables matched byte for byte. The regression test compares results, fuel and pause points with the interpreter through throwing calls, prototype setters and constructor replacement.

### Fixed work on shared M6 minis

| Process CPU relative to baseline | Pairs | Median change and 95% interval |
|---|---:|---:|
| RayTrace, initial build | 36 | −4.323% (−5.083 to −2.356) |
| RayTrace within the full suite | 24 | +0.528% (−3.198 to +3.182) |
| RayTrace, separate run | 48 | −0.463% (−3.548 to +0.934) |
| RayTrace, confirmation | 120 | −3.847% (−5.339 to −1.883) |
| RayTrace, all final build pairs | 192 | −2.454% (−3.769 to −0.843) |
| Eight V8-v7 workloads together | 24 | −0.894% (−2.319 to +2.119) |
| All 13 applications | 96 | +0.182% (−0.351 to +0.489) |
| All 13 applications, repeat | 180 | −0.072% (−0.441 to +0.365) |
| All 13 applications, combined | 276 | −0.010% (−0.298 to +0.349) |
| Exact shop page, combined | 276 | +0.304% (−0.996 to +2.529) |

Negative changes favor the patch. Each round shuffled workloads and rotated the processes through all positions in randomized blocks. The intervals use 4,000 bootstrap resamples of the paired ratios. We sum times within each round for totals. All 21 outputs and fuel counts matched. The initial build scanned the remaining bytecode after each candidate construction. The final build makes a single pass. The initial build is excluded from all combined results.

| RayTrace on M6 | CPU time, 64 pairs per host | Retired instructions | Cycles | Peak footprint |
|---|---:|---:|---:|---:|
| D | −2.891% (−4.434 to +0.162) | −2.121% | −6.123% | +1.850% |
| E | −2.774% (−5.508 to −0.013) | −2.097% | −3.529% | +2.462% |
| F | −1.449% (−5.526 to +0.934) | −2.128% | −4.401% | +1.290% |

The counters compare medians of four separate runs per build on each host with macOS `time -lp`. The increases in median peak footprint ranged from 0.14 to 0.27 MiB. Across the 192 pairs, elapsed time changed by −1.606% (−3.348 to −0.419). RayTrace was the only workload where the set of compiled functions changed. All three Macs compiled the intersection method and retried it once. In the Exact shop test, both versions compiled zero functions. Shop CPU time changed by +1.540% in the first batch and −0.634% in the repeat. Both intervals include zero. Across the 13 apps, disabling both result cases in the same binary gave a similar total to leaving them enabled. The enabled version used 0.023% less CPU (−0.562 to +0.593).

A separate diagnostic build on D also compiled the outer tracing method and checked the saved `Math.pow` target before calling the native helper. The exits moved to later property reads and a comparison of two objects. The CPU change over eight pairs was +0.045% (−8.577 to +8.079) relative to the final build. We left that experiment out of the release.

### Comparison with Bun 1.5.0 and Node 26.15.1

Ibex with the JIT beat both engines on 2/8 V8-v7 scores, 2/13 in-app timings and 10/13 whole-process timings on M6. On Ryzen it won 4/8 V8-v7 scores, 2/13 in-app timings and 13/13 whole-process timings. Higher V8-v7 scores and lower application times are better. Each engine ran once in each position per host. We report the median across nine runs per engine on M6 and three on Ryzen. For apps, we take the median of host medians from 48 samples per standalone workload and 36 for each of the three additional workloads. Host load varied during the rotations. The M6 in-app medians tied for the fastest time on Hono and the async pipeline. The React TSX result on Ryzen tied Bun. We count only outright wins.

| V8-v7 | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 6782 | **68482** | 58192 | 46048 | **46136** | 36516 |
| DeltaBlue | 9977 | 93927 | **148719** | **97709** | 70290 | 89907 |
| Crypto | 29193 | **84715** | 59900 | **59779** | 53777 | 47618 |
| RayTrace | 22547 | **216891** | 160504 | 77181 | 102266 | **103672** |
| EarleyBoyer | 21181 | **108853** | 107843 | 55491 | **73040** | 70999 |
| RegExp | **35346** | 30850 | 17912 | 17875 | **18074** | 10303 |
| Splay | 35229 | **44152** | 42408 | **44910** | 25895 | 17387 |
| NavierStokes | **76943** | 54112 | 58470 | **69154** | 42950 | 48234 |
| Score | 24077 | **72628** | 62795 | **53107** | 47455 | 42535 |

#### M6 application medians in milliseconds

| Workload | Ibex in app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 8.5 | **6** | 13 | **11.7033** | 16.0663 | 39.6025 |
| react-dom-ssr | 18 | **11.5** | 17 | **24.3306** | 25.1988 | 45.8479 |
| edge-api-hono | 4 | 4 | 4 | **7.0404** | 12.3952 | 27.6992 |
| graphql-engine | 25 | 21 | **20** | **31.1772** | 36.8325 | 51.0178 |
| search-etl-minisearch | 21 | **18** | 26 | **24.6449** | 28.4427 | 51.1561 |
| css-linter-postcss | 17 | **9** | 10 | 20.933 | **19.0039** | 36.5025 |
| prettier-format-js | 75 | **46** | 48 | 85.5137 | **68.7307** | 89.4547 |
| async-sse-pipeline | 4 | 4 | 6 | **9.0723** | 16.5713 | 38.8743 |
| protocols-msgpack-xml-csv | 43 | **25** | 29 | 50.0102 | **40.0481** | 64.1704 |
| spatial-delaunay-rbush | 21 | **16** | 20 | **24.3844** | 27.9483 | 50.4307 |
| exact3-shop-page | **0.182** | 0.254 | 0.519 | **6.1** | 16.766 | 35.814 |
| server-access-log | **0.364** | 0.444 | 0.731 | **7.925** | 19.724 | 34.014 |
| server-position-feed | 0.706 | **0.498** | 0.849 | **11.563** | 19.624 | 37.667 |

#### Ryzen application medians in milliseconds

| Workload | Ibex in app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 29 | **19.716** | 36.1696 | 61.8182 |
| react-dom-ssr | 44 | **31** | 40 | **55.3966** | 63.4023 | 81.9184 |
| edge-api-hono | 11 | **9.5** | 14 | **18.0222** | 31.6236 | 45.5124 |
| graphql-engine | **47** | 47.5 | 51 | **61.1866** | 86.8282 | 102.6449 |
| search-etl-minisearch | 44.5 | **42** | 56 | **51.8846** | 67.9384 | 93.0952 |
| css-linter-postcss | 31 | **23** | 31.5 | **38.5453** | 47.979 | 68.021 |
| prettier-format-js | 121 | 103.5 | **99** | **138.3858** | 148.9851 | 158.1952 |
| async-sse-pipeline | 8 | **6** | 9 | **15.5246** | 28.2469 | 45.2809 |
| protocols-msgpack-xml-csv | 54 | **39** | 57 | **63.7119** | 68.9975 | 95.7042 |
| spatial-delaunay-rbush | 27 | **22** | 35 | **33.5281** | 44.1365 | 67.3605 |
| exact3-shop-page | 0.452 | **0.443** | 0.754 | **9.58** | 26.129 | 40.124 |
| server-access-log | **1.046** | 1.186 | 1.959 | **18.353** | 35.244 | 59.784 |
| server-position-feed | 1.503 | **1.007** | 1.717 | **23.509** | 32.984 | 54.154 |

See `earlyResultObject` in the [data](results-js-engines-m6-jit.json) for the per-host results, controls, CPU samples, instruction counts, hashes and fuel checks.

## Chained method calls on macOS ARM64

On December 19, 2026, we compared the patched JIT with the JIT at [5719c67d](https://github.com/expo/ibex/commit/5719c67d58053a4dc6af2d0dee730b469182275c). In RayTrace, the outer loop feeds method results into other methods. Compiling it early left repeated exits at field accesses. Waiting for more receiver samples and checking the live write cache removed those exits in the pilot. The compiler can also test object identity and call the existing numeric power helper after checking the saved function and both arguments. The regression test compares output and fuel pauses with the interpreter at five fuel settings, including a getter that replaces the callee and a conversion that throws. On mini D, the interpreter and the JIT with adaptive and fixed thresholds also matched Bun and Node on 143 power result classifications and four side-effect checks. The Ibex runs each used 3,800 fuel units.

The three M6 Macs, labeled D, E and F, ran separate pilots. D reused the compact call helper, E emitted a separate call to the native helper and F tried a shorter sampling interval. We kept the compact call and the longer sampling interval. The short pilots ran on different machines, so the results cannot rank the three implementations reliably. The comparisons below exclude them.

### Fixed work on shared M6 minis

| Process CPU relative to baseline | Pairs | Median change and 95% interval |
|---|---:|---:|
| RayTrace within the full suite | 24 | −3.104% (−7.114 to +0.535) |
| RayTrace, separate run | 108 | −6.435% (−7.719 to −3.702) |
| RayTrace, confirmation | 72 | −5.947% (−6.713 to −5.242) |
| RayTrace, all final build pairs | 204 | −5.831% (−6.699 to −4.998) |
| RayTrace, same binary with the change disabled as baseline | 72 | −5.706% (−6.453 to −4.870) |
| Eight V8-v7 workloads together | 24 | −2.130% (−3.519 to −0.574) |
| All 13 applications | 96 | +0.546% (−0.162 to +1.447) |
| All 13 applications, repeat | 180 | −0.403% (−0.642 to −0.127) |
| All 13 applications, combined | 276 | −0.245% (−0.486 to +0.144) |
| All 13 applications, same binary with the change disabled as baseline | 180 | −0.099% (−0.326 to +0.072) |
| Exact shop page, combined | 276 | +0.285% (−0.904 to +2.085) |

Negative changes favor the patch. Each round shuffled workloads and rotated the processes through all positions in randomized blocks. We sum times within each round for totals. The intervals use 4,000 bootstrap resamples of the paired ratios without adjusting for multiple comparisons. The same-binary control sets `IBEX_JIT_NO_FACTORY_LOOP=1`. All 21 outputs and fuel counts matched.

| RayTrace on M6 | CPU time, 68 pairs per host | Retired instructions | Cycles | Peak footprint |
|---|---:|---:|---:|---:|
| D | −5.587% (−6.900 to −3.711) | −1.170% | −1.667% | +5.532% |
| E | −7.168% (−8.162 to −5.645) | −1.187% | −8.951% | +4.025% |
| F | −4.666% (−6.253 to −2.823) | −1.371% | −9.191% | +2.389% |

The counters compare medians of six separate runs per build on each host with macOS `time -lp`. Across all 204 pairs, RayTrace elapsed time changed by −5.370% (−6.249 to −4.475). Median peak footprint rose by 0.27 to 0.60 MiB across the three hosts. In the fixed-input traces the JIT compiled the outer RayTrace method, then compiled it once more after a guard failed. The two versions together added 52,160 bytes of hot code and 113,332 bytes of out-of-line code. Compilation records for the other 20 workloads did not change.

### Checks on individual workloads

| M6 CPU time | First run | Repeat | Enabled vs. disabled in the repeat |
|---|---:|---:|---:|
| EarleyBoyer | +2.043% (+0.034 to +7.196) | −1.004% (−3.141 to +0.376) | +0.326% (−0.748 to +1.401) |
| React server rendering | +1.832% (+0.018 to +5.273) | −0.542% (−0.968 to +0.188) | +0.400% (−0.118 to +1.298) |
| Delaunay/RBush | +1.808% (+0.440 to +4.606) | −1.007% (−2.070 to −0.449) | −0.166% (−1.192 to +0.536) |

The EarleyBoyer repeat used 90 pairs and the application repeat used 180. Across 114 pairs EarleyBoyer CPU time changed by −0.320% (−2.352 to +0.759). The two application increases from the first run did not persist across the combined 276 pairs. Neither the aggregate application result nor the comparison with the feature disabled shows a clear change in CPU time.

On Linux x86-64, only two independent stores that clear JIT bookkeeping changed order in the machine code. A follow-up on this platform brought DeltaBlue to 68 pairs with a CPU change of +0.028% (−0.398 to +0.369) and the server access log to 128 pairs with a change of +1.886% (+0.568 to +2.787).

The access log took 1.059 ms in the application on the original baseline and 1.086 ms on the candidate. Running through new names for each file preserved that gap. In a check with separate copies, in-app medians for identical copies of the baseline ranged from 1.059 to 1.133 ms. We then made 48 fresh pairs of files in randomized order and verified the bytes. Each pair ran 12 balanced rounds and contributed one ratio of medians. CPU time changed by +0.061% (−0.912 to +0.884) and in-app time by +0.001% (−0.118 to +0.351). The original difference did not hold across copies. The JIT compiled no functions for this input.

### Comparison with Bun 1.5.0 and Node 26.15.1

Ibex with the JIT beat both engines on 2/8 V8-v7 scores, 3/13 in-app timings and 10/13 whole-process timings on M6. On Ryzen it won 5/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. Higher V8-v7 scores and lower application times are better. Each engine ran once in each position per host. We report the median across nine runs per engine on M6 and three on Ryzen. For apps, we take the median of host medians from 48 samples per standalone workload and 36 for each of the three additional workloads. Host load varied during the rotations. We count only outright wins. Ibex tied for first on Hono on M6 and on React TSX and GraphQL on Ryzen for in-app time. Ibex loaded precompiled bytecode. Bun and Node loaded JavaScript. The process times include startup and shutdown.

| V8-v7 | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 6884 | **72221** | 68069 | 45882 | **49486** | 35489 |
| DeltaBlue | 9541 | 116255 | **172231** | **97134** | 66806 | 89669 |
| Crypto | 28085 | **89100** | 68184 | **57955** | 53575 | 47995 |
| RayTrace | 24149 | **203349** | 167312 | 77329 | **109518** | 105152 |
| EarleyBoyer | 19052 | 90182 | **122508** | 55182 | **72813** | 72680 |
| RegExp | **33582** | 27484 | 19820 | **18220** | 18165 | 10313 |
| Splay | 30494 | **36719** | 29135 | **44433** | 25515 | 42864 |
| NavierStokes | **72568** | 54206 | 64786 | **68937** | 43036 | 48282 |
| Score | 21541 | **76029** | 65789 | **52756** | 48109 | 47464 |

#### M6 application medians in milliseconds

| Workload | Ibex in app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 9 | **6** | 12 | **11.2298** | 14.9012 | 36.5598 |
| react-dom-ssr | 17 | **12** | 16 | **22.3083** | 23.9864 | 43.2692 |
| edge-api-hono | 4 | 4 | 4 | **6.8808** | 12.5848 | 27.5017 |
| graphql-engine | 24 | **18.5** | 19 | **29.9541** | 33.9267 | 48.7073 |
| search-etl-minisearch | **25** | 26 | 35.5 | **28.9429** | 38.6693 | 67.7757 |
| css-linter-postcss | 20 | **11** | 13 | 23.9631 | **23.2638** | 42.5101 |
| prettier-format-js | 65 | 36 | 36 | 72.6935 | **52.747** | 67.9689 |
| async-sse-pipeline | 3 | **2** | 3 | **4.7778** | 8.9365 | 22.9597 |
| protocols-msgpack-xml-csv | 39 | **23** | 26 | 45.1945 | **36.1588** | 57.8782 |
| spatial-delaunay-rbush | 20 | **13** | 16.5 | **22.6694** | 23.286 | 43.5608 |
| exact3-shop-page | **0.23** | 0.282 | 0.526 | **7.806** | 18.087 | 41.074 |
| server-access-log | **0.362** | 0.459 | 0.761 | **8.595** | 16.998 | 38.001 |
| server-position-feed | 0.614 | **0.519** | 0.917 | **10.64** | 17.687 | 39.084 |

#### Ryzen application medians in milliseconds

| Workload | Ibex in app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 29 | **19.8517** | 36.0295 | 62.3023 |
| react-dom-ssr | 44 | **31** | 40 | **55.6038** | 64.3753 | 81.8637 |
| edge-api-hono | 11 | **10** | 14 | **18.1235** | 31.9398 | 46.409 |
| graphql-engine | 47 | 47 | 50.5 | **61.4656** | 86.5025 | 102.0241 |
| search-etl-minisearch | 44 | **43** | 56 | **51.7481** | 68.4129 | 94.5051 |
| css-linter-postcss | 30.5 | **22** | 31 | **38.6752** | 47.4273 | 68.2936 |
| prettier-format-js | 121 | 104 | **99** | **139.1758** | 149.7362 | 158.333 |
| async-sse-pipeline | 8 | **6** | 10 | **15.8241** | 28.5947 | 45.4236 |
| protocols-msgpack-xml-csv | 54 | **39.5** | 57 | **63.7638** | 68.0611 | 95.5447 |
| spatial-delaunay-rbush | 27 | **22** | 35 | **33.4084** | 44.1185 | 68.3074 |
| exact3-shop-page | 0.486 | **0.448** | 0.742 | **10.924** | 25.377 | 40.568 |
| server-access-log | **1.088** | 1.205 | 1.966 | **18.861** | 35.425 | 59.364 |
| server-position-feed | 1.491 | **1.001** | 1.768 | **23.46** | 32.852 | 54.147 |

See `chainedCallsOnArm64` in the [data](results-js-engines-m6-jit.json) for the per-host results, controls, CPU samples, instruction counts, hashes and fuel checks.

## String split and method cache experiments

Neither experiment shipped. The split change increased Linux RegExp CPU time by 2.07%. The method cache change showed no clear timing improvement. We kept the expanded split and fuel regression test. All 263 Linux VM library tests passed with the original runtime.

On December 19, 2026, we compared the experimental split build with [dc145196](https://github.com/expo/ibex/commit/dc14519686c166a1d62b86deb2b963c6b3d87ae5). A separate Linux trace found 404 failed probes in native React TSX and 395 in React server rendering after the VM had checked the built-in split method and species. The C matcher recognized one pattern by source text and gave up on any failed prefix. The experimental path used the existing DFA to continue searching. It also handled other patterns where the separator is exactly one capture. Both fields and captures used the same array allocator.

### ARM64 interpreter on two M6 minis

Both builds used `--no-default-features --features ibex-vm/web-apis` and produced 3,549,920-byte executables on both machines. Hono used `--no-lockdown` in both builds. These are macOS process measurements. The [Android JIT comparison](jitless-arm-mobile.md#android-interpreter-and-experimental-jit-on-december-18) used earlier builds on physical phones.

| Paired workload | Pairs | CPU time | Elapsed time |
|---|---:|---:|---:|
| All 13 applications | 80 | −0.107% (−1.062 to +0.404) | −0.340% (−1.831 to +0.800) |
| Two React workloads | 160 | −1.033% (−2.200 to +0.000) | −1.191% (−2.268 to +0.052) |
| Two React workloads, repeat | 480 | −0.261% (−0.712 to +0.138) | −0.377% (−1.044 to +0.023) |
| Native React TSX, repeat | 480 | −0.632% (−1.542 to +0.000) | −0.522% (−1.529 to +0.064) |
| React server rendering, repeat | 480 | −0.460% (−1.197 to −0.057) | −0.586% (−1.185 to +0.074) |

The combined effect was small and its interval included no change. Median retired instructions on D and F changed by −0.340% and −0.471% for native React TSX, and by −0.103% and −0.115% for server rendering. Separate `time -lp` runs supplied four measurements per binary and input.

### Split change with the optional JIT

| Paired workload | Pairs | CPU time | Elapsed time |
|---|---:|---:|---:|
| M6, all 13 applications | 108 | −0.035% (−1.167 to +0.547) | −0.807% (−1.549 to +0.213) |
| M6, native React TSX | 108 | +0.562% (−0.615 to +3.824) | −0.084% (−2.788 to +2.166) |
| M6, React server rendering | 108 | +0.078% (−3.732 to +2.135) | −0.005% (−3.174 to +2.327) |
| M6, eight fixed V8-v7 workloads | 12 | −1.565% (−5.003 to +0.721) | −0.710% (−5.498 to +1.709) |
| Ryzen, all 13 applications | 36 | −0.139% (−0.539 to +0.283) | −0.154% (−0.509 to +0.299) |
| Ryzen, native React TSX | 36 | −1.519% (−5.186 to +0.823) | −1.474% (−5.243 to +0.824) |
| Ryzen, React server rendering | 36 | −0.287% (−1.332 to +0.671) | −0.223% (−1.490 to +0.649) |
| Ryzen, eight fixed V8-v7 workloads | 4 | −0.326% (−0.810 to +0.679) | −0.330% (−0.820 to +0.666) |

Negative changes favor the patch. We summed times within each round for totals, shuffled workload order and reversed randomized process order within each pair of rounds. Changes are median paired ratios minus one. The 95% intervals use 4,000 bootstrap resamples of the pairs without adjustment for multiple comparisons. All paired Ibex comparisons checked output and fuel for the same input and build settings. Separate checks compared split output with Bun and Node on 1,176 pattern and input combinations, including a split limit and the final value of `lastIndex`.

### Linux RegExp follow-up

We declined the split patch because the fixed RegExp workload used **2.07% more CPU** across 32 independent pairs of executable copies. The extra cost held in 31 pairs, even though both React workloads improved in this check.

| Ryzen workload | CPU change | Elapsed change |
|---|---:|---:|
| Native React TSX | −1.17% (−1.75 to −0.20) | −1.10% (−1.72 to −0.12) |
| React server rendering | −0.74% (−0.97 to −0.45) | −0.78% (−0.99 to −0.42) |
| Fixed RegExp | +2.07% (+1.75 to +2.43) | +2.08% (+1.82 to +2.41) |

An initial 80-pair screen put React server rendering at +1.18% CPU. The full suite gave −0.29% and put fixed RegExp at +2.78% in four pairs. To check for effects of binary placement, we made fresh copies of each build under equal-length filenames in randomized order and verified the bytes before and after the runs. Each file ran ten rounds per React workload and two for RegExp. We compared the medians for the files in each pair and resampled the 32 pairs. These follow-up workloads were selected after the first results.

The fixed RegExp run uses `--no-lockdown`. Only a locked realm can cache the species check that admits the new scan. The measurements leave the cause of the slowdown in the experimental binary unresolved.

### Separate macOS ARM64 method experiment

A separate JIT experiment kept the receiver in a register and read method cache fields in pairs. Across three minis, Richards retired 1.36–1.51% fewer instructions and DeltaBlue retired 0.57–0.66% fewer. Timing intervals included no change, so we left that experiment out of the release.

| Workload | Pairs | CPU time |
|---|---:|---:|
| Richards | 138 | −0.625% (−1.367 to +0.221) |
| DeltaBlue | 138 | −0.549% (−1.389 to +0.609) |
| EarleyBoyer | 138 | +0.366% (−0.428 to +1.569) |
| All 13 applications | 276 | −0.011% (−0.344 to +0.257) |

### Experimental split build compared with Bun 1.5.0 and Node 26.15.1

The experimental split build with the JIT beat both engines on 1/8 V8-v7 scores, 2/13 in-app timings and 10/13 whole-process timings on M6. On Ryzen it won 4/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. Higher V8-v7 scores and lower application times are better. Each engine ran once in each position per host. We report the median across nine runs per engine on M6 and three on Ryzen. For apps, we take the median of host medians from 48 samples per standalone workload and 36 for each of the three additional workloads. Host load varied during the rotations. We count only outright wins. Ibex tied Bun for first on Hono on M6 and on native React TSX and GraphQL on Ryzen for in-app time. Ibex loaded precompiled bytecode. Bun and Node loaded JavaScript. The process times include startup and shutdown.

| V8-v7 | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 6803 | **83983** | 62728 | 46270 | **47407** | 37685 |
| DeltaBlue | 9574 | 130504 | **174089** | **96684** | 68333 | 91600 |
| Crypto | 29980 | **116791** | 64892 | **59002** | 53707 | 48067 |
| RayTrace | 25974 | **253150** | 168495 | 76071 | **109296** | 104264 |
| EarleyBoyer | 17364 | **119182** | 106345 | 55511 | 72429 | **74113** |
| RegExp | 34891 | **38170** | 18384 | 17893 | **18056** | 10183 |
| Splay | 35701 | **56033** | 46224 | **45415** | 26074 | 17624 |
| NavierStokes | **79097** | 61438 | 55095 | **69085** | 42993 | 48182 |
| Score | 23641 | **86215** | 69721 | **52977** | 47901 | 42830 |

#### M6 application medians in milliseconds

| Workload | Ibex in app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 11 | **10** | 19.5 | **15.8765** | 24.5809 | 55.3201 |
| react-dom-ssr | 26 | **21** | 29 | **34.6019** | 44.7552 | 75.215 |
| edge-api-hono | 5 | 5 | 6 | **10.0001** | 18.71 | 37.6928 |
| graphql-engine | 34 | **32** | 34 | **43.4566** | 57.2013 | 79.0656 |
| search-etl-minisearch | **31.5** | 32 | 43 | **36.7311** | 47.7139 | 79.8915 |
| css-linter-postcss | 25 | **20** | 20.5 | **30.5735** | 35.0038 | 63.7649 |
| prettier-format-js | 85 | **71** | 72 | 103.4643 | **99.7666** | 129.9687 |
| async-sse-pipeline | 4 | **3** | 4 | **7.6987** | 13.599 | 31.773 |
| protocols-msgpack-xml-csv | 36 | **19** | 23 | 41.5004 | **32.8201** | 52.0771 |
| spatial-delaunay-rbush | 19 | **12** | 16 | 22.3786 | **22.0759** | 41.6389 |
| exact3-shop-page | 0.219 | **0.211** | 0.386 | **6.961** | 16.532 | 35.021 |
| server-access-log | **0.366** | 0.418 | 0.827 | **9.174** | 17.981 | 37.429 |
| server-position-feed | 0.664 | **0.49** | 0.894 | **11.153** | 18.405 | 37.33 |

#### Ryzen application medians in milliseconds

| Workload | Ibex in app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 30 | **19.7297** | 36.417 | 61.8977 |
| react-dom-ssr | 43 | **31** | 40 | **55.0454** | 64.5401 | 81.7629 |
| edge-api-hono | 11 | **10** | 14 | **17.8631** | 31.7142 | 45.6174 |
| graphql-engine | 47 | 47 | 50 | **61.4239** | 86.0046 | 101.5107 |
| search-etl-minisearch | 44 | **42** | 56 | **51.6161** | 67.6982 | 93.4608 |
| css-linter-postcss | 31 | **23** | 31 | **38.5759** | 48.1601 | 67.8664 |
| prettier-format-js | 120 | 102 | **99** | **138.4968** | 149.5372 | 157.7292 |
| async-sse-pipeline | 8 | **6** | 10 | **15.4507** | 28.7452 | 44.9117 |
| protocols-msgpack-xml-csv | 54 | **40** | 57 | **63.7714** | 68.3987 | 95.8692 |
| spatial-delaunay-rbush | 27 | **22** | 34 | **33.3956** | 44.1027 | 67.4552 |
| exact3-shop-page | 0.459 | **0.447** | 0.751 | **10.18** | 26.276 | 41.372 |
| server-access-log | **1.059** | 1.193 | 1.968 | **18.63** | 35.261 | 58.811 |
| server-position-feed | 1.51 | **1.003** | 1.734 | **23.757** | 33.066 | 54.725 |

See `fullCaptureSplitExperiment` in the [data](results-js-engines-m6-jit.json) for the per-host results, controls, CPU samples, instruction counts, hashes and fuel checks.

### ARM64 field method calls after warmup

We kept the [6003b47f](https://github.com/expo/ibex/commit/6003b47fdf2053aac750e83bc837c258b6d9baef) runtime. On an M6, a helper specialized for zero arguments used 2.68% less CPU in a 20-pair pilot on DeltaBlue. On the three machines together, 108 new pairs gave **−0.76%** (−1.15% to +0.28%). All three minis retired about 0.46% fewer instructions. Total CPU across 13 applications changed by −0.48% (−2.52% to +1.63%) over 36 rounds. Both repeat intervals include no change.

The first experiment admitted additional methods to the ARM64 JIT and enabled the existing checked call path. The two field updates no longer fell back at the two-argument calls. The loop still fell back at a method lookup. The field helper experiments kept ordinary compilation decisions. Each cell below shows the median paired CPU change on one mini. The three columns tested different changes.

| Experiment | D | E | F |
|---|---:|---:|---:|
| DeltaBlue, 12 pairs each | Field updates +4.87% | Loops +2.96% | Both plus caller +3.35% |
| EarleyBoyer, 16 pairs each | Equality +0.55% | Recursive loop +4.57% | Three callees +0.39% |
| DeltaBlue field helpers, 20 pairs each | Shorter argument list −2.68% | Inline helper −0.25% | Inline comparisons −0.34% |

We checked omitted and extra arguments after warming the direct and forwarded methods. The ordinary and experimental builds each passed 213 SSA and 268 VM tests. The argument test also passed with field optimizations disabled.

#### Unchanged release compared with Bun 1.5.0 and Node 26.15.1

The machines were shared during the run. Ibex led the faster peer by less than 2% on Richards and RegExp on Linux. Those leads may change on repeat. The three M6 minis each ran the V8-v7 classic script three times per engine in rotating order, as did the Ryzen 5 3600. Application timings use 48 samples per standalone workload and 36 per additional workload. Only strict wins over both peers count.

| Machine | V8-v7 | In-app time | Whole process |
|---|---:|---:|---:|
| M6 | 2/8 | 1/13 | 11/13 |
| Ryzen | 6/8 | 1/13 | 13/13 |

The access log was the only in-app win common to both platforms. Hono tied for first on M6. React TSX and GraphQL tied for first on Linux.

The median one-minute system load at V8 launch was 7.6 on D, 11.5 on E and 7.5 on F. As a sensitivity check, D and F alone gave 2/8 V8-v7 wins, 2/13 in-app wins and 11/13 whole-process wins. The table includes all three machines.

[Paired CPU times, counters, build hashes and peer scores](results-js-engines-m6-jit.json) are under `arm64FieldCallArity`. The freshly compiled standalone application files contained their temporary source paths. All 6,531 function bodies matched the original files on each host. Replacing just the path prefix in a separate copy reproduced all ten inputs byte for byte.

## Building a string from bytes on macOS ARM64

Across three M6 minis, the protocol application used **4.44% less CPU** than [Ibex 386dbe25](https://github.com/expo/ibex/commit/386dbe2541bad3500707b5976dab292d57f6ca47). The 630 comparisons with the shortcut disabled in the same binary showed a **4.42% reduction**. The change applies to the optional macOS ARM64 JIT. Mobile interpreter builds exclude it.

The MessagePack decoder collects bytes in an array and spreads them into `String.fromCharCode`. When the guard checks pass, Ibex copies the bytes directly into one Latin-1 string. It rechecks the methods, array iteration, the input range and any live chunk limit. When the loop has a separate non-ASCII branch, a high byte returns control to the interpreter. The application still spent 2,064,669 fuel units on each run.

### Process CPU time on M6

| Workload and baseline | Pairs | Median change and 95% interval |
|---|---:|---:|
| Protocols in the application suite | 96 | −4.172% (−5.842 to −1.596) |
| Protocols in the repeat | 180 | −3.761% (−4.309 to −3.163) |
| Protocols alone | 630 | −4.804% (−5.256 to −4.310) |
| Protocols across all three runs | 906 | −4.441% (−4.867 to −4.120) |
| Protocols alone against the same binary with the shortcut disabled | 630 | −4.424% (−4.956 to −4.029) |
| All 13 applications | 276 | −0.614% (−0.948 to −0.355) |
| Exact shop page | 276 | −1.346% (−3.112 to +1.216) |
| Eight fixed V8-v7 workloads together | 24 | −0.099% (−1.410 to +0.636) |

Elapsed time for protocols changed by −4.403% (−4.724 to −3.907) across the 906 pairs. We kept a separate pilot of 48 pairs out of this estimate. Its CPU change was −2.458% (−5.249 to +3.777).

| Protocols | CPU vs. previous build, 302 pairs per host | CPU vs. disabled, 210 pairs per host | Instructions retired vs. previous build |
|---|---:|---:|---:|
| D | −4.780% (−5.250 to −4.219) | −4.473% (−5.024 to −4.178) | −4.200% |
| E | −4.152% (−4.882 to −3.713) | −3.640% (−4.773 to −2.738) | −4.262% |
| F | −4.446% (−5.434 to −3.568) | −5.099% (−6.001 to −3.881) | −4.228% |

Each machine ran the 13 applications for 32 rounds and repeated them for 60 more. A separate 210 rounds per machine rotated all three configurations, including the new executable with `IBEX_JIT_NO_CODE_UNITS=1`. Every process used identical bytecode and matched the reference result and fuel. Instruction counts compare medians of four separate runs per build per host with macOS `time -lp`.

Negative changes favor the patch. We shuffled workloads, randomized process order per workload and rotated all positions within each block. We added CPU times within each round for totals. The intervals use 4,000 bootstrap resamples of the paired ratios, with equal weight per host and round. The machines were shared. Intervals are exploratory and apply separately to each row.

### Checks on other applications

The two application batches showed increases in PostCSS CPU time and in the access log’s in-app time. Neither trace contained a byte collector. We repeated each workload for 225 rounds per Mac with both builds, the new binary with the shortcut disabled and two copies of the original binaries with equal-length file names.

| Metric | Full suite, 276 pairs | Separate run, 675 pairs | Same binary vs. disabled | Copies of both builds |
|---|---:|---:|---:|---:|
| PostCSS CPU | +0.824% (+0.032 to +1.569) | +0.011% (−0.286 to +0.187) | −0.135% (−0.291 to +0.149) | +0.255% (+0.045 to +0.432) |
| Access log in-app time | +0.673% (+0.300 to +1.370) | −0.201% (−0.459 to +0.074) | +0.008% (−0.207 to +0.216) | +0.064% (−0.225 to +0.270) |

The two primary repeats and same-binary comparisons include zero. The PostCSS increase was smaller and still measurable with the copies. The access-log copy of the new binary took 0.171% longer than the identical executable under its original name (0.011% to 0.383%). These results leave small effects unresolved.

Linux x86-64 already had this optimization. Moving the selector left the x86-64 emitter in place. The new build on Ryzen showed −0.459% (−0.995 to −0.070) across 32 application rounds and −0.963% (−2.162 to −0.214) across eight fixed V8-v7 rounds. These comparisons do not isolate an x86-64 optimization.

The M6 passed 482 compiler and VM tests. Ryzen passed 1,144. The new tests change array iteration, `push`, the global constructor, the static method and a captured limit after warmup. A separate test on D matched Bun and Node on 136 output lines, including subarrays and lengths around 128. We checked garbage collection stress and 11 explicit fuel grants. After a comment edit and a change to the test configuration, all three rebuilt M6 binaries matched the timed release. Linux had the same executable code. Only the build ID and a source line number differed.

### Comparison with Bun 1.5.0 and Node 26.15.1

Ibex with the JIT beat both engines on 2/8 V8-v7 scores, 2/13 in-app timings and 9/13 whole-process timings on M6. On Ryzen it won 5/8 V8-v7 scores, 2/13 in-app timings and 13/13 whole-process timings. Higher V8-v7 scores and lower application times are better. Each engine ran the V8-v7 classic script once in each position per host. We report the median across nine runs per engine on M6 and three on Ryzen. For apps, we take the median of host medians from 48 samples per standalone workload and 36 for each of the three additional workloads. Host load varied during the rotations. We count only outright wins. React TSX on Ryzen tied at 13 ms. The first ten apps use an integer millisecond clock. Ibex loaded precompiled bytecode. Bun and Node loaded JavaScript. The process times include startup and shutdown.

The median one-minute system load at V8 launch was 8.3 on D, 8.9 on E and 11.4 on F. Ibex's overall V8 score ranged from 18,717 to 33,482 on E. On M6, Hono tied at 4 ms and the two fastest whole-process medians for the spatial workload differed by less than 0.1 ms. The protocol improvement leaves Ibex at 33 ms in the application, compared with 17 ms for Bun and 21 ms for Node.

| V8-v7 | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 6817 | **78635** | 65997 | **46164** | 44562 | 38642 |
| DeltaBlue | 10619 | 105068 | **163642** | **96969** | 69331 | 88598 |
| Crypto | 32079 | **101476** | 63501 | **57746** | 53137 | 47563 |
| RayTrace | 26983 | **226955** | 177523 | 76959 | **109666** | 104190 |
| EarleyBoyer | 20055 | 113054 | **122696** | 55575 | **71851** | 71289 |
| RegExp | **38860** | 32126 | 21777 | 18147 | **18438** | 10484 |
| Splay | 37518 | **45455** | 26974 | **45602** | 25971 | 43516 |
| NavierStokes | **83104** | 56689 | 59330 | **68344** | 42950 | 48282 |
| Score | 23720 | **78165** | 70730 | **52984** | 47788 | 47489 |

#### M6 application medians in milliseconds

| Workload | Ibex in app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 10.5 | **9** | 18 | **15.2563** | 20.9045 | 50.6256 |
| react-dom-ssr | 20 | **13** | 18 | **25.592** | 28.1385 | 47.9569 |
| edge-api-hono | 4 | 4 | 4 | **7.6368** | 13.3776 | 29.314 |
| graphql-engine | 23 | **19** | 20 | **29.3234** | 35.8287 | 51.537 |
| search-etl-minisearch | 23 | **20.5** | 28 | **25.7317** | 30.598 | 54.4504 |
| css-linter-postcss | 16 | **8** | 9 | 19.1631 | **18.197** | 35.1953 |
| prettier-format-js | 55.5 | 33.5 | **31** | 62.8908 | **49.388** | 62.9485 |
| async-sse-pipeline | 4 | **2.5** | 4 | **6.8344** | 11.7064 | 27.9126 |
| protocols-msgpack-xml-csv | 33 | **17** | 21 | 37.9496 | **29.1504** | 48.5198 |
| spatial-delaunay-rbush | 18 | **12** | 14 | 21.3459 | **21.273** | 39.8141 |
| exact3-shop-page | **0.159** | 0.195 | 0.303 | **5.055** | 14.747 | 27.47 |
| server-access-log | **0.348** | 0.39 | 0.716 | **7.821** | 16.265 | 33.287 |
| server-position-feed | 0.576 | **0.385** | 0.678 | **8.959** | 16.927 | 29.56 |

#### Ryzen application medians in milliseconds

| Workload | Ibex in app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 29 | **19.8388** | 35.7863 | 62.4947 |
| react-dom-ssr | 44 | **31** | 40 | **55.4475** | 64.4779 | 82.2318 |
| edge-api-hono | 11 | **10** | 13.5 | **18.4227** | 32.0101 | 45.4648 |
| graphql-engine | **47** | 48 | 50 | **61.6357** | 86.3954 | 102.1567 |
| search-etl-minisearch | 44 | **42** | 57 | **51.5989** | 68.2998 | 94.1881 |
| css-linter-postcss | 30 | **22** | 31 | **38.4783** | 47.4917 | 67.7786 |
| prettier-format-js | 120 | 102 | **98** | **138.4367** | 148.1032 | 157.2478 |
| async-sse-pipeline | 8 | **6** | 9 | **15.6549** | 28.2969 | 45.617 |
| protocols-msgpack-xml-csv | 54 | **40** | 57 | **63.5777** | 69.4844 | 94.742 |
| spatial-delaunay-rbush | 27 | **22** | 34 | **33.582** | 44.3999 | 66.3285 |
| exact3-shop-page | 0.448 | **0.447** | 0.741 | **10.595** | 25.273 | 41.384 |
| server-access-log | **1.05** | 1.22 | 1.966 | **18.545** | 35.817 | 59.394 |
| server-position-feed | 1.491 | **0.997** | 1.691 | **23.558** | 32.845 | 54.214 |

For the CPU samples, checks, input hashes and engine scores, see `arm64ByteStrings` in the [benchmark data](results-js-engines-m6-jit.json).

## Starting a small array with a string

The PostCSS tokenizer creates small arrays that often start with a string. Previously, a four-slot array reserved 48 bytes for doubles, then replaced that storage with a 32-byte value buffer on the first string push. The new path allocates the value buffer directly. Including the 24-byte array header, that reduces the nursery allocation from 104 to 56 bytes per hit. A second identical push can use the same initialization.

The change applies to macOS ARM64 builds with JIT support. All three M6 minis produced identical release binaries with Rust 1.99.1. We compared them with [076b406b](https://github.com/expo/ibex/commit/076b406b7174343c8b69b02dac46c16e78e2d4f9) using the same bytecode and verified output and fuel for every run. Negative percentages favor the change.

| Workload on M6 | Pairs | Median CPU change (95% interval) |
|---|---:|---:|
| PostCSS in the application suite | 96 | −1.850% (−2.229 to −1.559) |
| PostCSS in the repeat | 180 | −1.809% (−2.191 to −1.131) |
| PostCSS alone | 900 | −2.050% (−2.492 to −1.597) |
| PostCSS across all three runs | 1,176 | −1.961% (−2.190 to −1.646) |
| All 13 applications | 276 | −0.212% (−0.395 to −0.044) |
| Exact shop page | 276 | −0.068% (−1.122 to +1.044) |
| Eight fixed V8-v7 workloads together | 24 | +0.333% (−0.285 to +1.407) |

Elapsed time for PostCSS changed by −1.853% (−2.115 to −1.573) across the 1,176 pairs. Each Mac ran 32 application rounds, 300 rounds of PostCSS alone and 60 more application rounds. We shuffled workloads, randomized process order per workload and rotated each binary through both positions. For totals we added CPU times within a round before forming ratios. We used 4,000 bootstrap resamples of the pairs with equal weight per host and round. The intervals apply separately to each row.

| PostCSS | CPU vs. previous build, 392 pairs per host | Instructions retired | Peak resident MiB, one pass | Peak resident MiB, 30 passes |
|---|---:|---:|---:|---:|
| D | −3.225% (−4.246 to −2.191) | −1.458% | 13.91 → 13.67 | 17.72 → 18.41 |
| E | −1.937% (−2.434 to −1.454) | −1.680% | 13.86 → 13.69 | 17.83 → 18.19 |
| F | −1.531% (−1.790 to −1.267) | −1.376% | 13.91 → 13.67 | 17.82 → 18.06 |

Instruction counts compare medians of four separate runs per binary and host. Peak resident memory uses six runs each. The single pass went from three minor collections to two. With 30 passes in a single process, minor collections went from 61 to 60 and major collections stayed at 29. Peak resident memory increased slightly on that longer workload. The first six pairs gave mixed timing results. In 144 more pairs with equal-length executable names, 30-pass CPU changed by −0.614% (−1.114 to +0.074) and peak resident memory by +1.395% (+1.158 to +1.615). The CPU interval includes zero. The median paired increase in peak memory was 256 KiB. Retired instructions increased by +0.112% (+0.106 to +0.118) on this longer run.

### Checks for timing changes on other workloads

The first 32 rounds per host suggested a small slowdown for the spatial benchmark. We also checked the access log, which showed a small increase in time inside the application. In 200 additional rounds per Mac we rotated the original executables and identical copies with equal-length names. The table shows CPU changes.

| Workload | Main comparison, 276 pairs | Additional 600 pairs | Copies, 600 pairs |
|---|---:|---:|---:|
| css-linter-postcss | −1.844% (−2.146 to −1.537) | −1.618% (−1.858 to −1.362) | −1.454% (−1.769 to −1.195) |
| spatial-delaunay-rbush | +0.137% (−0.247 to +0.440) | +0.120% (−0.035 to +0.332) | +0.317% (+0.076 to +0.523) |
| server-access-log | +0.293% (−0.204 to +0.993) | +0.236% (−0.020 to +0.572) | +0.185% (−0.155 to +0.487) |

The spatial CPU increase appeared with the copies. The other two intervals for that row include zero. In the main comparison, the access log took +0.309% (+0.020 to +0.848) longer in the application. In the additional rounds the in-app changes were +0.453% (+0.169 to +0.691) with the original filenames and +0.407% (+0.171 to +0.595) with the copies. These two additional comparisons give median paired increases of 1.51 and 1.39 microseconds per access-log iteration. On all three Macs, probes of the original build and the patch recorded the same set of compiled functions and code sizes.

We tried moving the array initialization out of the dispatch loop. In 630 more rounds, the separate helper changed in-app access-log time by −0.118% (−0.248 to +0.064). PostCSS CPU changed by −0.849% (−0.983 to −0.678) with the separate helper and −1.632% (−1.730 to −1.532) with the inline version. Both increased spatial CPU time slightly, by +0.196% (+0.103 to +0.359) and +0.228% (+0.064 to +0.337) respectively.

Over 72 more full application rounds, the separate helper changed CPU time by +0.265% (+0.090 to +0.416) relative to the inline version. Including these rounds, the inline version changed total application CPU time by −0.188% (−0.326 to −0.047) across 348 rounds. Access-log CPU time increased by +0.446% (+0.100 to +0.930). The spatial benchmark changed by +0.199% (−0.013 to +0.441).

The 24 original fixed-work V8 rounds and nine additional rounds together showed +0.472% (+0.212 to +0.999) for the inline version. We repeated all eight workloads for 18 rounds per Mac with the equal-length names. The 54 new pairs showed −0.064% (−0.255 to +0.183), giving +0.182% (−0.069 to +0.340) across 87 pairs. The pooled interval includes zero. Richards CPU changed by −0.772% (−1.338 to −0.359) and RayTrace by +0.469% (+0.035 to +0.865). These are fixed amounts of work. The rotating V8-v7 scores below measure throughput over a time limit.

We kept the inline version for its repeatable PostCSS gain and lower total application CPU time. The access-log and RayTrace costs and the higher memory peak over 30 passes remain tradeoffs. The overall V8 result is inconclusive.

### Choosing the implementation

On the three Macs, a version handling only cached literals changed PostCSS CPU by −1.098% (−1.310 to −0.846). Accepting strings from registers gave −1.234% (−1.403 to −1.032). Adding a second identical push gave −1.691% (−1.883 to −1.512). These 432 rounds rotated all four binaries. We excluded them and all other pilots from the main estimate. The selected pilot and tested release binary match byte for byte.

The literal-only pilot on Ryzen changed CPU time by +0.943% (+0.606 to +1.262). The release guard kept the Linux binary identical to its baseline. Even with identical binaries, the Linux PostCSS comparison showed +0.305% (+0.146 to +0.482) across 332 pairs. Small effects can reflect the measurement setup.

We also tried combining numeric comparisons and reversing a final property addition on deletion. The comparison results varied by implementation. The deletion versions delayed major collections, raising peak resident memory from about 19 MB to 64 MB over 30 passes on M6. Accounting for these deletions restored memory use on Ryzen but added 3.47% CPU in the single pass. We left both experiments out.

The M6 passed 483 compiler and VM tests. Ryzen passed 1,145. We also ran the new regression under GC stress on both. It covers register aliases, a repeated push, a different second source, collection and resizing. A separate M6 check matched Bun and Node on 97 output lines, including mixed arrays and an observable getter. Five Ibex configurations agreed on results and fuel across 11 explicit fuel grants.

### Comparison with Bun 1.5.0 and Node 26.15.1

Ibex with the JIT beat both engines on 2/8 V8-v7 scores, 2/13 in-app timings and 9/13 whole-process timings on M6. On Ryzen it won 5/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. Higher V8-v7 scores and lower application times are better. Each engine ran the V8-v7 classic script once in each position per host. We report the median across nine runs per engine on M6 and three on Ryzen. For apps, we take the median of host medians from 48 samples per standalone workload and 36 for each of the three additional workloads. Host load varied during the rotations. We count only outright wins. The first ten apps use an integer millisecond clock. Ibex loaded precompiled bytecode. Bun and Node loaded JavaScript. The process times include startup and shutdown.

The M6 PostCSS medians inside the application were 16.5 ms for Ibex, 9 ms for Bun and 10 ms for Node. Each host recompiled the ten standalone apps. All 6,531 function bodies matched the original inputs and normalizing the source paths reproduced the files byte for byte.

| V8-v7 | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 7053 | **92788** | 81932 | **46101** | 44922 | 37537 |
| DeltaBlue | 12794 | 136983 | **213488** | **97240** | 69794 | 90039 |
| Crypto | 32449 | **121959** | 92407 | **59328** | 52295 | 47575 |
| RayTrace | 29644 | **304209** | 211933 | 77033 | **108778** | 103302 |
| EarleyBoyer | 26672 | **155454** | 142587 | 55568 | **73112** | 71620 |
| RegExp | **47462** | 43545 | 24232 | 18220 | **18566** | 10414 |
| Splay | 47770 | **58341** | 38562 | **44714** | 25903 | 17659 |
| NavierStokes | **113526** | 66417 | 75536 | **68937** | 42888 | 48282 |
| Score | 28453 | **106328** | 90349 | **52851** | 47627 | 42690 |

#### M6 application medians in milliseconds

| Workload | Ibex in app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 7 | **4** | 9 | **8.5733** | 12.3534 | 29.3509 |
| react-dom-ssr | 16 | **10** | 13 | **19.951** | 21.5437 | 36.9652 |
| edge-api-hono | 3 | 3 | 3 | **5.0674** | 10.97 | 23.5101 |
| graphql-engine | 20 | 14 | 14 | **24.9959** | 27.1663 | 39.825 |
| search-etl-minisearch | 17 | **15** | 21 | **19.7092** | 23.3842 | 42.1251 |
| css-linter-postcss | 16.5 | **9** | 10 | 19.7973 | **19.4731** | 35.1618 |
| prettier-format-js | 69 | 44.5 | **41** | 79.7321 | **67.9473** | 79.0163 |
| async-sse-pipeline | 3 | 3 | 4 | **7.4044** | 14.312 | 31.214 |
| protocols-msgpack-xml-csv | 35.5 | **18.5** | 22 | 41.0894 | **32.3377** | 52.8277 |
| spatial-delaunay-rbush | 19 | **11** | 13 | 21.4326 | **20.2158** | 36.4199 |
| exact3-shop-page | **0.167** | 0.202 | 0.322 | **5.833** | 14.836 | 30.08 |
| server-access-log | **0.351** | 0.379 | 0.703 | **7.675** | 16.444 | 32.851 |
| server-position-feed | 0.61 | **0.482** | 0.778 | **10.301** | 18.052 | 34.695 |

#### Ryzen application medians in milliseconds

| Workload | Ibex in app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 29 | **19.6986** | 35.8216 | 62.1071 |
| react-dom-ssr | 44 | **31** | 40 | **55.3531** | 64.2984 | 82.2019 |
| edge-api-hono | 11 | **10** | 14 | **18.4331** | 32.13 | 45.4539 |
| graphql-engine | 47 | 47 | 50.5 | **61.5629** | 85.9155 | 101.9813 |
| search-etl-minisearch | 44 | **42** | 57 | **51.8049** | 68.3995 | 94.7142 |
| css-linter-postcss | 31 | **22** | 31 | **38.5598** | 46.9312 | 67.4302 |
| prettier-format-js | 121 | 101.5 | **98** | **138.8358** | 147.539 | 157.6405 |
| async-sse-pipeline | 8 | **6** | 9 | **15.4674** | 28.0836 | 45.1995 |
| protocols-msgpack-xml-csv | 54 | **40** | 58 | **63.7611** | 69.5791 | 96.8493 |
| spatial-delaunay-rbush | 27 | **22** | 35 | **33.4085** | 44.1408 | 68.6751 |
| exact3-shop-page | 0.453 | **0.443** | 0.747 | **9.8** | 26.064 | 41.585 |
| server-access-log | **1.05** | 1.19 | 1.98 | **18.487** | 35.223 | 59.815 |
| server-position-feed | 1.491 | **0.994** | 1.704 | **23.482** | 32.981 | 55.17 |

For the CPU samples, checks, input hashes and engine scores, see `arm64StringArrays` in the [benchmark data](results-js-engines-m6-jit.json).

## Repeated numeric pairs in JSON

The live vehicle feed builds twelve map responses. They contain 4,717 coordinate pairs, of which 643 are distinct. Many pairs occur in several responses, each time in a fresh array. The compact JSON writer caches the decimal text and checks both binary64 words before reusing it. It can now try six slots instead of two, using the same 64 KiB table. A hit resets the miss counter. Once 64 slot probes have failed since the last hit, subsequent pairs in that walk go straight to the number formatter.

We reconstructed all 656,606 bytes of response text. The digest of that text and its accumulated length check matched all three engines. Replaying the coordinates from an empty table with no intervening resets predicts 403 replacements on a second pass with two slots and two with the new policy. The corresponding predicted hits are 4,157 and 4,491. These are counts from a model of the lookups. The timings below use the VM.

We compared release builds against [838638dd](https://github.com/expo/ibex/commit/838638ddd7e06ded02b67fce0d9c0ab5ddb701de) on three shared M6 minis and a Ryzen 5 3600. The Macs independently produced identical binaries with Rust 1.99.1. In each paired comparison, both builds ran identical bytecode with matching output checks and fuel. Negative percentages indicate a time saving.

| Position feed | Pairs | In-app time change (95% interval) | Process CPU change (95% interval) |
|---|---:|---:|---:|
| M6 | 2,844 | −2.142% (−2.554 to −1.723) | −1.342% (−1.679 to −1.025) |
| Ryzen | 948 | −0.851% (−0.919 to −0.768) | −0.389% (−0.646 to +0.039) |

Elapsed process time for the feed changed by −1.106% (−1.503 to −0.746) on M6 and −0.360% (−0.637 to +0.066) on Ryzen. Each host ran the feed alone for 300 rounds, then all 13 applications for 48 rounds and eight fixed V8 workloads for 12 rounds. We warmed both binaries, randomized workload order and reversed the process order for each workload in the second round of each pair. We repeated the feed alone for another 600 rounds per host after the peer comparisons and tests. The two executable names had equal length. We added CPU times within a round before forming ratios for totals. Each interval comes from 4,000 bootstrap resamples of the paired ratios, with equal weight per host and round. The intervals apply to individual comparisons.

The first 1,044 M6 pairs changed in-app time by −2.485% (−3.902 to −0.922). The additional 1,800 gave −2.066% (−2.410 to −1.698). On Ryzen the corresponding changes were −0.864% (−1.002 to −0.762) and −0.825% (−0.920 to −0.736).

| M6 host | Feed in-app time, 948 pairs | Process CPU | Instructions retired |
|---|---:|---:|---:|
| D | −1.883% (−2.892 to −1.092) | −1.024% (−1.721 to −0.286) | −0.76% |
| E | −1.346% (−2.130 to −0.557) | −0.642% (−1.530 to +0.203) | −0.81% |
| F | −2.747% (−3.228 to −2.219) | −1.832% (−2.213 to −1.471) | −0.82% |

Instruction counts compare medians of four separate runs of each binary per host. The following table shows total CPU changes and any individual workloads whose CPU intervals excluded zero on either platform.

| Process CPU | M6 | Ryzen |
|---|---:|---:|
| **All applications** | +0.020% (−0.530 to +0.698) | +0.293% (−0.049 to +0.672) |
| css-linter-postcss | +1.368% (−1.955 to +4.060) | +0.497% (+0.019 to +0.971) |
| react-tsx-native | +2.059% (+0.353 to +6.294) | −0.040% (−1.245 to +1.390) |
| search-etl-minisearch | −2.090% (−4.591 to −0.120) | +0.001% (−0.529 to +0.703) |
| server-position-feed | −4.944% (−10.230 to −1.422) | +0.357% (−1.112 to +1.678) |
| **Eight fixed V8 workloads** | −1.402% (−2.188 to +0.028) | −0.083% (−0.307 to +1.024) |
| fixed-eb | −4.322% (−7.367 to −0.743) | −0.117% (−0.732 to +0.273) |
| fixed-regexp | −0.805% (−2.434 to +1.229) | +1.570% (+1.241 to +2.241) |

We repeated the workloads other than the feed whose CPU intervals excluded zero. The first column of changes below uses only the extra rounds. The second includes the original comparison. We chose the workloads after seeing the first results, so these checks are exploratory.

| Workload | Extra pairs | Repeat CPU | Combined CPU |
|---|---:|---:|---:|
| M6 native React TSX | 360 | −0.306% (−0.985 to +0.447) | +0.247% (−0.536 to +1.045) |
| M6 MiniSearch | 360 | −0.602% (−1.408 to +0.170) | −0.839% (−1.652 to −0.120) |
| M6 fixed EarleyBoyer | 60 | +0.934% (−1.520 to +6.078) | −0.917% (−3.315 to +1.803) |
| Ryzen PostCSS | 180 | +0.268% (−0.032 to +0.594) | +0.290% (+0.064 to +0.630) |
| Ryzen fixed RegExp | 60 | +1.579% (+1.351 to +1.947) | +1.579% (+1.384 to +1.914) |

The native React slowdown and EarleyBoyer gain on M6 did not repeat. On Ryzen, the RegExp cost persisted. The extra PostCSS interval includes zero, while the combined result shows a small increase. We kept the change for its consistent feed improvement and lower cost on large arrays of distinct pairs. The effect on total application CPU is inconclusive on both platforms. We are [tracking both Ryzen increases](../issues/20261219-recover-linux-regexp-and-postcss-cpu.md).

### Limiting the cost of unsuccessful lookups

In early trials, checking six slots gave the largest observed reduction in feed time among the numeric alternatives. A second optimization also cached a field name and quoted value together. We fixed a failure when starting a new walk with the same shape cache, then tested the corrected version separately. We dropped the field change because it slowed records with distinct short strings.

Across 1,176 M6 pairs the combined version changed feed CPU by −2.829% (−3.183 to −2.465). In a separate three-way trial, the short-string input changed by +13.011% (+6.940 to +20.447) with both changes on M6 and +8.761% (+8.299 to +9.335) on Ryzen. The numeric change alone, with a cutoff after 64 failed pairs, changed feed CPU by −2.146% (−2.536 to −1.660) on M6 across 1,536 pairs.

The six-slot search can do more work when nearly all pairs differ. We tested the two cutoffs side by side. The first counts an unsuccessful pair once, even after inspecting six occupied slots. The second counts every unsuccessful slot. Each percentage compares one cutoff with the original two-slot build.

| In-app serialization time | M6, count pairs | M6, count slots | Ryzen, count pairs | Ryzen, count slots |
|---|---:|---:|---:|---:|
| Feed, JIT | −4.022% (−8.486 to −1.618) | −4.529% (−7.104 to +0.431) | −3.491% (−3.870 to −3.078) | −2.367% (−2.877 to −1.623) |
| Feed, interpreter | −2.281% (−6.340 to +0.312) | −3.488% (−6.371 to −1.883) | −2.643% (−3.188 to −2.190) | −1.316% (−2.293 to −0.645) |
| 4,096 different pairs, JIT | +4.499% (+2.090 to +6.867) | −10.115% (−12.682 to −8.419) | +1.295% (+1.039 to +1.718) | −8.872% (−9.021 to −8.480) |
| 4,096 different pairs, interpreter | +2.446% (+0.320 to +5.047) | −10.676% (−12.192 to −9.187) | +1.503% (+0.997 to +1.732) | −8.823% (−9.233 to −8.663) |
| 2,048 short-string records, JIT | +7.521% (+0.878 to +12.980) | −0.331% (−4.788 to +4.536) | +0.126% (−0.389 to +0.594) | +0.124% (−0.354 to +0.512) |
| 2,048 short-string records, interpreter | −2.501% (−8.586 to +3.872) | +1.050% (−5.462 to +6.187) | +0.196% (−0.267 to +0.520) | +0.082% (−0.140 to +0.316) |

Each process built the data before timing. We verified the entire serialized output and accumulated lengths against Bun and Node, warmed 12 batches and timed 200 batches for the feed or 220 for the other inputs. Each distinct-pair batch repeated the same large array. Each host rotated the three builds through all positions over 36 rounds per input and mode. Interpreter runs omitted `--jit` in the same binary. These diagnostics are separate from the application results.

The release passed 483 SSA and VM library tests on M6 and 1,145 on Ryzen. Both hosts repeated the ten JSON tests under GC stress. A separate Mac ran 214 VM tests with web APIs and host time zones enabled and JIT disabled. On all four hosts, five configurations agreed at 11 fuel grants. The full program also matched Bun and Node on 140 lines, including mutated coordinates, nonfinite numbers, escapes, getters and cycles.

### Peer measurements after the numeric change

Ibex with the JIT beat both Bun 1.5.0 and Node 26.15.1 on 2/8 V8-v7 scores, 2/13 in-app timings and 11/13 whole-process timings on M6 and 4/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings on Ryzen. Higher V8-v7 scores and lower application times are better. The fixed-work CPU results above and the time-limited V8-v7 scores below measure different quantities.

Each engine ran the classic script in all three process positions per host. We took the median of nine scores per engine on M6 and three on Ryzen. Apps use the median of host medians from 48 samples per standalone workload and 36 per additional workload. The first ten apps use an integer millisecond clock. Only outright wins count. Machine load varied between rotations. Process times include startup and shutdown. Ibex loaded precompiled bytecode and the other engines loaded JavaScript. Recompiling the standalone apps reproduced all 6,531 function bodies and the same files after normalizing paths.

| V8-v7 | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 8656 | **74431** | 66693 | 45910 | **46528** | 38730 |
| DeltaBlue | 10962 | 112460 | **192251** | **96486** | 65496 | 88763 |
| Crypto | 33570 | **92307** | 78845 | **59201** | 53043 | 47492 |
| RayTrace | 26096 | 201351 | **219037** | 76441 | **108778** | 102784 |
| EarleyBoyer | 21542 | 115757 | **132589** | 55390 | **72402** | 70909 |
| RegExp | **41541** | 31247 | 21707 | 17764 | **17855** | 10313 |
| Splay | 37649 | **43850** | 32881 | **44893** | 25852 | 17196 |
| NavierStokes | **100318** | 56632 | 66862 | **68412** | 42950 | 48230 |
| Score | 26874 | **74118** | 73930 | **52971** | 47172 | 42486 |

#### M6 application medians in milliseconds

| Workload | Ibex in app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 9 | **6** | 12 | **11.8828** | 17.2152 | 38.2569 |
| react-dom-ssr | 17 | **11** | 15.5 | **22.6662** | 24.9913 | 42.586 |
| edge-api-hono | 4 | 4 | 4 | **7.7357** | 15.1768 | 30.3418 |
| graphql-engine | 27 | 21 | 21 | **33.9115** | 39.7469 | 54.7205 |
| search-etl-minisearch | 20 | 20 | 27 | **23.2314** | 29.5938 | 51.9432 |
| css-linter-postcss | 15 | **8** | 9 | **18.2159** | 18.3676 | 34.0223 |
| prettier-format-js | 58 | 33 | **32.5** | 65.1628 | **49.9826** | 62.2411 |
| async-sse-pipeline | 4 | **2** | 4 | **6.9412** | 11.7283 | 27.9302 |
| protocols-msgpack-xml-csv | 33 | **17** | 20 | 37.8712 | **30.1227** | 47.008 |
| spatial-delaunay-rbush | 20 | **13** | 17 | **23.5743** | 25.3425 | 46.3017 |
| exact3-shop-page | **0.159** | 0.209 | 0.33 | **5.819** | 16.132 | 30.764 |
| server-access-log | **0.358** | 0.452 | 0.723 | **7.905** | 17.023 | 33.692 |
| server-position-feed | 0.753 | **0.516** | 0.898 | **11.677** | 21.723 | 38.948 |

#### Ryzen application medians in milliseconds

| Workload | Ibex in app | Bun | Node | Ibex process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 29.5 | **19.9349** | 36.1568 | 62.3316 |
| react-dom-ssr | 44 | **32** | 40 | **55.5753** | 64.6668 | 82.0683 |
| edge-api-hono | 11 | **9.5** | 14 | **18.2349** | 31.6867 | 45.6443 |
| graphql-engine | 47 | **46** | 50.5 | **61.175** | 85.2412 | 101.753 |
| search-etl-minisearch | 44.5 | **42** | 56 | **51.8675** | 68.0137 | 94.0704 |
| css-linter-postcss | 31 | **22** | 31 | **38.8498** | 47.7401 | 67.5282 |
| prettier-format-js | 121 | 102.5 | **98** | **138.8825** | 149.7903 | 157.5715 |
| async-sse-pipeline | 8 | **6** | 9 | **15.4489** | 28.4439 | 45.0489 |
| protocols-msgpack-xml-csv | 54 | **40** | 58 | **63.9524** | 69.2095 | 95.9975 |
| spatial-delaunay-rbush | 27 | **22** | 34 | **33.5266** | 44.1189 | 67.3348 |
| exact3-shop-page | 0.452 | **0.443** | 0.746 | **10.046** | 26.07 | 40.42 |
| server-access-log | **1.069** | 1.183 | 1.962 | **18.619** | 35.84 | 59.218 |
| server-position-feed | 1.479 | **1.002** | 1.711 | **23.45** | 33.201 | 54.395 |

For the CPU samples, checks, input hashes and engine scores, see `compactJsonNumericPairs` in the [benchmark data](results-js-engines-m6-jit.json).

## Native calls from the interpreter and compiled code

We kept the existing native call handler. After selecting the inlining change, we measured **0.17% less CPU on fixed RegExp** across 546 comparisons on three M6 minis. The interval included a slowdown. The initial result of 0.75% less CPU did not hold up in the repeats.

In `crates/ibex-vm/src/slow_calls.rs`, the interpreter publishes a bytecode address for a native call. Only this entry can prove that the caller discards the result. A helper or compiled caller always receives the full result. We asked Rust to inline the common call handler into the two entry points so each has a constant answer to the caller check. We applied `#[inline(always)]` to `call_native` in the JIT build. All arity, register, prototype, `lastIndex` and fuel checks stayed in place.

We compared release JIT builds against [064c69f4](https://github.com/expo/ibex/commit/064c69f476afb072f4f26f76b9639f83ac91bd9f) on three shared M6 minis and a Ryzen 5 3600. The paired Ibex processes used identical bytecode. We verified answers and fuel, including 356,668,085 fuel per fixed RegExp run. We warmed every binary, shuffled the workloads and rotated the binary order from a random start. Negative changes indicate lower process CPU. The 95% intervals resample paired rounds 4,000 times and apply to one comparison at a time.

| Fixed RegExp on M6 | Comparisons | CPU change |
|---|---:|---:|
| First comparison of the two candidates with the parent | 180 | −0.745% (−1.063 to −0.394) |
| Full suite and first repeat | 186 | −0.172% (−0.893 to +0.484) |
| Further repeat | 360 | −0.169% (−0.905 to +0.506) |
| Both repeats together | 546 | −0.169% (−0.636 to +0.302) |
| Both repeats on Mac D | 182 | −0.674% (−1.467 to −0.068) |
| Both repeats on Mac E | 182 | +1.253% (−0.201 to +2.637) |
| Both repeats on Mac F | 182 | −0.289% (−0.927 to +0.448) |

In the final repeat the candidate retired 0.53%, 0.57% and 0.45% fewer instructions than the parent on D, E and F respectively. These are medians of six separate runs of each executable. For the last repeat we limited inlining to JIT builds on macOS ARM64. That release matched the earlier candidate byte for byte on all three Macs. The hosts also ran other work.

Across 276 pairs of complete application suites, the sum of child CPU times changed by +0.088% (−0.148 to +0.171). We repeated GraphQL, PostCSS and the position feed for another 396 pairs each. In the combined results, GraphQL changed by +0.424% (+0.074 to +0.939), PostCSS by +0.058% (−0.445 to +0.392) and the position feed by −0.781% (−1.155 to −0.183). We selected these workloads after seeing the results.

In the initial screening, we tried nine changes separately. The second candidate reused charges for batches of 64 to 512 old strings in calls to `replace` with an empty literal. It changed RegExp CPU by −0.695% (−0.937 to −0.463) in the first 180 comparisons. We left the batch cache unchanged.

On the Ryzen, unrestricted inlining changed RegExp CPU by +1.679% (+1.379 to +1.955) over 60 comparisons. The macOS-only build has the same Linux machine code as the parent. The two Linux files differ in 33 bytes outside the executable text.

### Separating JSON costs from Linux code layout

We rebuilt [838638dd](https://github.com/expo/ibex/commit/838638ddd7e06ded02b67fce0d9c0ab5ddb701de), the release before the numeric-pair change, and matched its original executable hash. A diagnostic build recorded whether the numeric-pair writer ran. The position feed entered it. Fixed RegExp and the PostCSS linter did not. The measurements below use ordinary releases without the diagnostic.

Before testing changes, we collected 18,891 timer samples from the Linux RegExp run. The native call handler accounted for 10.02% of the samples and the cached charge lookup for 5.54%. The two releases had equal-sized text segments. We found 61 unique 32-byte blocks from the handler and 11 from the lookup 352 bytes later in the newer release. The corresponding blocks from the interpreter dispatch loop stayed at the same offsets. This identifies a change in code placement. It does not establish how much time that change cost.

We ran three comparisons at once, each pinned to a different physical core. Every round rotated four executables with equal-length names. The main measurement compares the average CPU time of two byte-identical copies of `064c69f4` against `838638dd`. The two right columns compare identical copies with each other and the macOS-only change with their average. The latter three binaries share the same executable text.

| Linux process CPU | Rounds | Main versus previous release | Copy versus original | Restricted build versus main |
|---|---:|---:|---:|---:|
| fixed-regexp | 84 | +1.439% (+1.308 to +1.576) | +0.297% (+0.198 to +0.459) | +0.048% (−0.071 to +0.163) |
| css-linter-postcss | 192 | −0.177% (−0.354 to −0.025) | +0.663% (+0.439 to +0.818) | −0.458% (−0.567 to −0.349) |

The RegExp slowdown reproduced on all three cores. The difference between the two identical copies was smaller than the slowdown. For PostCSS the copies differed by more than the change between releases, and the change reversed direction from the earlier result. We cannot attribute the PostCSS timing to the JSON change. The Linux RegExp slowdown remains open as a P0.

For the position feed, the in-app timer changed by −0.819% (−0.932 to −0.652) over 132 comparisons of the same two releases. Preparing the data before timing and checking every serialized byte against Bun and Node gave the following results in 36 rotations of the three releases.

| Isolated JSON serialization | Time change for `064c69f4` versus `838638dd` |
|---|---:|
| Twelve map responses | −2.582% (−3.007 to −2.228) |
| 4,096 different coordinate pairs | −8.953% (−9.180 to −8.804) |
| 2,048 short-string records | −0.099% (−0.423 to +0.266) |

### Native call trial against Bun and Node

The following results describe the unshipped candidate. Each host rotated the candidate, Bun 1.5.0 and Node 26.15.1 through three rounds of the classic V8-v7 script. The application harnesses used 48 samples per bundled workload and 36 per additional workload. For the Macs, use the median across all nine V8 results per engine and the median of the three host estimates per application. On M6, Ibex led both peers on 2/8 V8-v7 scores, 1/13 in-app timings and 10/13 whole-process timings. On the Ryzen, the corresponding counts were 4/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. These counts use strict comparisons and exclude the overall score.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 7237 | **73096** | 67476 | 46164 | **46299** | 37353 |
| DeltaBlue | 10248 | 109531 | **186056** | **97412** | 69146 | 84598 |
| Crypto | 29689 | **109082** | 79468 | **59824** | 53761 | 48078 |
| RayTrace | 23069 | **243086** | 187587 | 76293 | **108926** | 104708 |
| EarleyBoyer | 22220 | 118060 | **137570** | 55460 | **72064** | 71412 |
| RegExp | **40266** | 38496 | 20729 | 17893 | **17966** | 10294 |
| Splay | 35538 | **48407** | 35082 | **44861** | 26100 | 43272 |
| NavierStokes | **80136** | 59212 | 57966 | **69154** | 42888 | 48182 |
| Score | 23753 | **89303** | 78973 | **52839** | 47488 | 46941 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 9 | **6** | 12 | **11.5684** | 16.1842 | 36.835 |
| react-dom-ssr | 24 | **18** | 25 | **32.1664** | 37.4023 | 64.3681 |
| edge-api-hono | 4 | 4 | 4 | **7.5586** | 14.1302 | 29.9812 |
| graphql-engine | 27 | 22 | **21** | **33.7744** | 38.7561 | 53.2898 |
| search-etl-minisearch | 23 | **20** | 27 | **26.4915** | 30.7922 | 53.661 |
| css-linter-postcss | 17 | **9** | 10.5 | 21.4342 | **20.2323** | 38.4094 |
| prettier-format-js | 79 | **50** | 52 | 88.6388 | **77.8993** | 96.0085 |
| async-sse-pipeline | 4 | **3** | 4 | **7.2126** | 13.351 | 29.2494 |
| protocols-msgpack-xml-csv | 37 | **23** | 25 | 42.9958 | **37.9652** | 56.1096 |
| spatial-delaunay-rbush | 17 | **11** | 14 | **19.9475** | 21.3756 | 39.1124 |
| exact3-shop-page | **0.159** | 0.199 | 0.302 | **4.964** | 14.187 | 27.039 |
| server-access-log | 0.397 | **0.393** | 0.726 | **8.466** | 16.582 | 34.375 |
| server-position-feed | 0.783 | **0.564** | 1.125 | **13.179** | 22.677 | 44.462 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 29 | **19.7374** | 35.8099 | 61.7769 |
| react-dom-ssr | 44 | **31** | 40 | **55.6647** | 63.8124 | 81.8565 |
| edge-api-hono | 11 | **10** | 14 | **17.9957** | 32.0654 | 45.41 |
| graphql-engine | 47 | 47 | 51 | **61.3079** | 86.7835 | 102.6271 |
| search-etl-minisearch | 44.5 | **42** | 56 | **51.7907** | 67.8756 | 94.0665 |
| css-linter-postcss | 31 | **22** | 31 | **38.4866** | 47.8962 | 67.7349 |
| prettier-format-js | 121 | 102 | **98** | **139.145** | 148.4882 | 157.5342 |
| async-sse-pipeline | 8 | **6** | 10 | **15.4603** | 28.2448 | 45.3017 |
| protocols-msgpack-xml-csv | 54 | **40** | 57 | **63.7449** | 68.7208 | 95.426 |
| spatial-delaunay-rbush | 27 | **22** | 34 | **33.5382** | 44.0519 | 67.5955 |
| exact3-shop-page | 0.448 | **0.445** | 0.745 | **9.403** | 25.394 | 39.877 |
| server-access-log | **1.054** | 1.182 | 1.979 | **18.145** | 35.039 | 59.476 |
| server-position-feed | 1.48 | **0.995** | 1.699 | **23.603** | 33.092 | 54.862 |

[Measurements, build hashes and output checks](results-js-engines-m6-jit.json) are under `nativeCallDispatch`. The dispatch check mixes used and discarded results, changes the prototype and throws from a custom method. We checked output against both peers and compared the parent and candidate at six fuel budgets in each of five configurations, including GC stress. The small test stayed interpreted on M6. A separate Linux test compiled the caller twice in each build and matched both peers on the result. Both Ibex builds used 394,239 fuel.

## Copying cached JSON text after a key match

On the Ryzen 5 3600, deferring the copy of cached JSON text cut position-feed execution time by **0.57%** and fixed-work RegExp CPU by **0.86%**. The Linux build recovered part of the [earlier RegExp regression](../issues/20261219-recover-linux-regexp-and-postcss-cpu.md). RegExp still used 0.89% more CPU than before bounded probing. On M6, the repeat showed no clear change in the position feed or overall application CPU.

The numeric pair cache stores two binary64 words, a length and up to 47 bytes of decimal text. In the Linux x86-64 build, the compiler copied the text to the stack before testing each occupied slot. Moving the copy into a function called only on a hit reduced the lookup and copy code from 979 to 826 bytes. We verified the machine code in the timed release against the build with symbols. Only Linux x86-64 asks Rust to keep the function separate. The M6 compiler also changed the generated code, reducing its text section by 64 bytes.

We compared release JIT builds with [3eeb5733](https://github.com/expo/ibex/commit/3eeb5733a8f6f07ec2b5166afda74b133f85ce51) using Rust 1.99.1. Each process used the same bytecode as its peers. We checked output and fuel, warmed each binary, shuffled the workloads and rotated the binary order from a random start. Negative changes indicate less time. The 95% intervals resample paired rounds 4,000 times and describe one comparison at a time. The four machines were shared.

| Candidate relative to main | M6 pairs | M6 change | Ryzen pairs | Ryzen change |
|---|---:|---:|---:|---:|
| Position feed, in app | 348 | −0.078% (−0.999 to +0.980) | 116 | −0.789% (−1.001 to −0.624) |
| Position feed, CPU | 348 | −0.258% (−1.515 to +0.621) | 116 | −0.691% (−1.484 to +0.061) |
| PostCSS, CPU | 348 | +0.242% (−0.637 to +1.256) | 116 | +0.025% (−0.441 to +0.375) |
| Fixed RegExp, CPU | 186 | −0.268% (−2.531 to +0.728) | 62 | −0.897% (−1.091 to −0.574) |
| All eight fixed workloads, CPU | 24 | +0.212% (−1.012 to +0.858) | 8 | −1.624% (−2.430 to +0.153) |
| All 13 applications, CPU | 96 | +0.135% (−0.168 to +1.050) | 32 | +0.661% (+0.159 to +0.930) |

In a separate 180-pair M6 repeat across 13 apps, total CPU changed by +0.583% (−0.191 to +1.474). Across both rounds of testing the change was +0.390% (−0.074 to +1.149).

CPU time for the spatial workload changed by +0.947% (+0.260 to +1.608) in the combined M6 run. We repeated all 13 applications using two copies of the parent in 324 rotations across the three Minis. Across 18 groups of fresh executables, total CPU changed by −0.097% (−0.749 to +0.382) relative to the mean of both copies. The spatial result was −0.371% (−0.960 to +0.398). Comparing identical copies gave −0.045% (−2.012 to +0.214) for that input.

### Controlling for identical executables on Linux

In the first Linux comparison a different implementation of the loop appeared to cost 5.25% on RegExp, even though its executable code matched the parent byte for byte. Across 15 sets of fresh files the difference fell to +0.313% (−0.496 to +0.440). We used the same control to check the selected change.

Each of three physical cores ran six groups. Each group copied four binaries to fresh files with randomized equal-length names. The table compares the candidate with the mean of two identical copies of main and with [838638dd](https://github.com/expo/ibex/commit/838638ddd7e06ded02b67fce0d9c0ab5ddb701de), the version before bounded probing. The control compares one copy of main with the other. We took the median within each group and resampled the 18 group medians.

| Linux comparison | Rotations | Candidate vs main | Candidate vs 838638dd | Identical copies |
|---|---:|---:|---:|---:|
| Position feed, in app | 576 | −0.569% (−0.638 to −0.474) | −1.246% (−1.376 to −1.117) | −0.073% (−0.170 to +0.036) |
| Position feed, CPU | 576 | −0.394% (−0.548 to −0.298) | −0.799% (−1.040 to −0.746) | −0.062% (−0.124 to +0.051) |
| PostCSS, CPU | 576 | −0.001% (−0.239 to +0.094) | −0.134% (−0.299 to +0.086) | −0.196% (−0.404 to +0.141) |
| Fixed RegExp, CPU | 144 | −0.855% (−1.143 to −0.456) | +0.893% (+0.535 to +1.365) | +0.047% (−0.160 to +0.189) |
| All 13 apps, CPU | 288 | −0.079% (−0.225 to +0.221) | +0.139% (−0.015 to +0.254) | +0.134% (−0.162 to +0.287) |
| protocols-msgpack-xml-csv, CPU | 288 | −0.060% (−0.361 to +0.181) | +0.319% (+0.182 to +0.407) | +0.063% (−0.184 to +0.423) |
| search-etl-minisearch, CPU | 288 | −0.114% (−0.314 to +0.148) | +0.067% (−0.280 to +0.317) | +0.065% (−0.381 to +0.427) |

The initial 0.66% increase in Linux application CPU did not repeat. Over 288 rotations the change was −0.08% (−0.23% to +0.22%). For every app, the lower bound of the interval against main was below zero. Against the older revision, Hono (+0.37%), protocol parsing (+0.32%) and React server rendering (+0.43%) still took more CPU. Those comparisons include both changes to pair lookup.

RegExp and PostCSS bypass this cache on the measured inputs. The Linux address of `cached_cost` moved 160 bytes earlier. Code placement remains a possible explanation for the RegExp change. [Previous investigation](#separating-json-costs-from-linux-code-layout)

### Time in JSON serialization alone

We built each input once, warmed it 12 times and timed repeated serialization in 36 rotations per machine. Each version had to match the complete output from Bun and Node as well as the fuel consumed by Ibex.

| Prebuilt input | M6 vs main | Ryzen vs main | Ryzen vs 838638dd |
|---|---:|---:|---:|
| 12 position feed responses | −0.003% (−0.737 to +0.699) | −1.183% (−1.354 to −0.920) | −3.937% (−4.205 to −3.732) |
| 4,096 distinct pairs | −2.404% (−3.470 to −0.519) | −2.357% (−2.643 to −1.572) | −9.270% (−9.361 to −8.899) |
| 2,048 short-string records | +0.305% (−0.705 to +1.090) | −3.219% (−3.407 to −2.979) | −3.113% (−3.376 to −2.938) |

We also tested eight other lookup and warmup changes on the Minis. Across 1,152 feed rotations, skipping warmup when the cache was already populated changed in-app time by −0.030% (−0.566 to +0.389). Reducing warmup to two pairs gave −0.022% (−0.455 to +0.470). We kept the original policy.

### Comparing the JSON change with Bun 1.5.0 and Node 26.15.1

Each machine ran three rotations of the classic V8-v7 script and used 48 samples per bundled workload and 36 per additional application. The M6 columns use medians over nine scores per engine and three host estimates per application. Ten apps use integer millisecond timers. Small differences can change the win count on another run. On M6, Ibex led both peers on 2/8 V8-v7 scores, 2/13 in-app timings and 9/13 whole-process timings. On Ryzen it led on 4/8 V8-v7 scores, 3/13 in-app timings and 13/13 whole-process timings. Counts use strict comparisons and exclude the overall score.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 6506 | 59166 | **64539** | 46076 | **46193** | 37978 |
| DeltaBlue | 9342 | 97874 | **159179** | **97101** | 69093 | 88783 |
| Crypto | 27059 | **88427** | 62642 | **59386** | 53149 | 48222 |
| RayTrace | 24445 | **182703** | 158284 | 76811 | **109444** | 104042 |
| EarleyBoyer | 17979 | 96732 | **108717** | 55390 | 72676 | **72687** |
| RegExp | **34037** | 28940 | 21504 | 17984 | **18638** | 10455 |
| Splay | 34772 | **44686** | 34971 | **45545** | 25307 | 43671 |
| NavierStokes | **71611** | 54650 | 60635 | **68789** | 42950 | 48230 |
| Score | 23373 | **67461** | 65218 | **52984** | 47883 | 47619 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 9 | **6** | 12 | **11.5312** | 15.9607 | 36.194 |
| react-dom-ssr | 20 | **13** | 18 | **26.2016** | 27.0762 | 48.1365 |
| edge-api-hono | 4 | 4 | 5 | **6.7941** | 13.4555 | 29.7106 |
| graphql-engine | 29 | **20** | 21 | **34.9699** | 37.363 | 54.087 |
| search-etl-minisearch | 25 | **21** | 30 | **28.0361** | 31.6335 | 57.5984 |
| css-linter-postcss | 17 | **9** | 10 | 20.282 | **19.5946** | 36.8008 |
| prettier-format-js | 74 | 45.5 | **43.5** | 83.353 | **66.844** | 79.2833 |
| async-sse-pipeline | 4 | **3** | 4 | **7.4187** | 13.3106 | 30.2526 |
| protocols-msgpack-xml-csv | 34 | **18** | 21 | 38.5896 | **30.3387** | 49.5374 |
| spatial-delaunay-rbush | 19 | **12** | 14 | 22.8152 | **21.6889** | 40.011 |
| exact3-shop-page | **0.223** | 0.23 | 0.36 | **6.537** | 17.54 | 32.764 |
| server-access-log | **0.354** | 0.427 | 0.673 | **7.663** | 20.172 | 32.209 |
| server-position-feed | 0.718 | **0.625** | 1.095 | **12.417** | 23.03 | 45.457 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 29 | **19.4202** | 35.966 | 61.7653 |
| react-dom-ssr | 44 | **31.5** | 40 | **55.4147** | 64.3079 | 82.6307 |
| edge-api-hono | 11 | **10** | 14 | **18.122** | 31.8195 | 45.0356 |
| graphql-engine | **47** | 48 | 50 | **61.5071** | 86.5365 | 102.3751 |
| search-etl-minisearch | 45 | **42** | 55 | **51.9497** | 67.6799 | 93.5121 |
| css-linter-postcss | 31 | **22** | 31 | **38.7079** | 47.3992 | 66.2485 |
| prettier-format-js | 121 | 103 | **98** | **138.9336** | 149.1835 | 156.8149 |
| async-sse-pipeline | 8 | **6** | 10 | **15.377** | 28.3408 | 45.0039 |
| protocols-msgpack-xml-csv | 54 | **40** | 57 | **64.1669** | 68.5553 | 96.1652 |
| spatial-delaunay-rbush | 27 | **22** | 34 | **33.4945** | 44.1578 | 67.7414 |
| exact3-shop-page | **0.445** | 0.447 | 0.752 | **9.489** | 26.205 | 40.723 |
| server-access-log | **1.089** | 1.203 | 2.004 | **18.645** | 35.297 | 58.896 |
| server-position-feed | 1.474 | **0.994** | 1.717 | **23.419** | 32.889 | 55.265 |

The correctness check covered nonfinite values, signed zero, mutation, getters, custom serialization and cycles. Both Ibex builds matched the peers on all 140 lines and used 611 fuel. They agreed on the output and exit status at 11 fuel limits. At the default JIT threshold the small check stayed interpreted. At a threshold of four, the larger probes compiled code in both builds. The collision test checks the bytes returned from each of the six possible slots as the output grows. [Measurements, hashes and output checks](results-js-engines-m6-jit.json) are under `deferredNumericPairText`.

## Filtering packed object arrays on macOS ARM64

The macOS ARM64 JIT now recognizes a loop that removes an object from an array by copying the other elements toward the front. It skips a store only if the writable destination already contains the same object. When an element moves, the normal array helper handles the write barrier. A native call such as `pop()` can return control to the interpreter while leaving the compiled loop available for the next invocation.

On fixed-work DeltaBlue, the parent `ddecdd13` stopped trying to specialize the filter after ten failed number checks. With object comparisons enabled, the JIT first exited at a store. Once it could handle that store, it reached the native call. The new build handed off at that call 9,569 times on each Mini. It compiled eight functions and allocated 128 KiB for code, down from nine and 192 KiB. Each run consumed 312,885,625 fuel. The ARM64 executable’s text section grew by 2,496 bytes. The two Linux x86-64 executables were byte-for-byte identical. Changes in the Linux scores between runs reflect timing variation.

### Filter timing and DeltaBlue

Each Mini ran 18 alternating pairs of fresh processes per filter test, with a JIT threshold of eight. Each process ran a warmup and timed a second pass in JavaScript. We compared the output with Bun and Node, then checked Ibex fuel against the parent. Percentages give median paired changes with 95% bootstrap intervals over 4,000 resamples. Lower time and higher scores are better. The machines also ran other work.

| Work per pass | Pairs | Change on M6 |
|---|---:|---:|
| Remove the last of 4 objects, 160,000 calls | 54 | −33.944% (−36.010 to −30.783) |
| Remove the last of 257 objects, 4,096 calls | 54 | −71.115% (−71.993 to −70.586) |
| Keep all 256 objects, 4,096 calls | 54 | −72.226% (−73.809 to −71.739) |
| Fixed DeltaBlue CPU, original runs | 144 | −0.447% (−0.979 to +0.541) |
| Fixed DeltaBlue CPU, Minis E and F | 96 | −0.511% (−1.014 to +0.499) |
| Fixed DeltaBlue CPU, fresh run on D with E and F | 144 | −0.347% (−0.905 to +0.873) |
| Fixed DeltaBlue CPU, same binary with filter on vs off | 156 | +0.244% (−0.228 to +1.511) |
| V8-v7 score with only DeltaBlue selected | 72 | +1.427% (−1.922 to +5.666) |

Disk cleanup on Mini D overlapped the first fixed-work run. We repeated all eight workloads and the additional DeltaBlue pairs on D. The eight together changed CPU time by −0.095% (−2.095 to +1.242) using the fresh run. The separate score test kept V8-v7’s warmup, timer and scoring formula.

DeltaBlue retired 0.38% to 0.49% fewer instructions across the three Minis. Compared with the same release with `IBEX_JIT_NO_FILTER_ARRAY=1`, it retired 0.40% to 0.46% fewer. These are medians of four separate counter runs per version per machine. The timed DeltaBlue tests showed no clear speedup.

Across 276 paired rounds of all 13 applications, total process CPU changed by −0.019% (−0.185 to +0.101). Execution time inside the Exact shop page changed by −0.012% (−0.396 to +0.419) over 456 pairs. GraphQL CPU changed by +0.513% (+0.234 to +0.787) in the first two batches combined. We selected it for further testing after seeing these results. In 900 additional rotations, GraphQL CPU changed by −0.099% (−0.504 to +0.395) versus the parent and −0.156% (−0.425 to +0.354) versus the same release with the filter disabled. The traces of both builds showed the same compiled functions and no indexed store from a packed array.

In another 720 GraphQL rotations, two names for the identical new binary differed by −0.105% (−0.567 to +0.460) in CPU time. Across all 1,896 rounds, counting the new binary once per round, CPU changed by +0.229% (−0.023 to +0.507) and in-app time by +0.000% (+0.000 to +0.000) against the parent.

The filter check covered 200 generated arrays, holes, frozen elements, conversions, getters, custom methods and a throw after a move. The interpreter, JIT and GC stress runs matched Bun and Node on all 217 lines and used 27,802 fuel. The builds agreed on exit status, output and fuel at 18 fuel limits. The stepped VM test also compared every refill with budgets of one and seven. [Measurements, source hashes and output checks](results-js-engines-m6-jit.json) are under `arm64ArrayFilter`.

### Comparing the filter build with Bun 1.5.0 and Node 26.15.1

Each machine ran three rotations of the classic V8-v7 script and used 48 samples per bundled workload and 36 per additional application. The M6 columns use medians over nine scores per engine and three host estimates per application. Ten apps use integer millisecond timers. Small differences can change the win count on another run. On M6, Ibex led both peers on 2/8 V8-v7 scores, 2/13 in-app timings and 10/13 whole-process timings. On Ryzen it led on 5/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. Counts use strict comparisons and exclude the overall score.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 8769 | **78815** | 69404 | **46020** | 45077 | 38952 |
| DeltaBlue | 12893 | 116209 | **178823** | **95812** | 68465 | 90390 |
| Crypto | 32764 | **101972** | 72147 | **59714** | 52989 | 48069 |
| RayTrace | 26640 | **248266** | 197281 | 76145 | **109222** | 104338 |
| EarleyBoyer | 22097 | 123599 | **128460** | 54975 | **71576** | 71136 |
| RegExp | **38314** | 34071 | 22752 | 17966 | **18201** | 10525 |
| Splay | 37942 | **49039** | 34960 | **45276** | 26022 | 43052 |
| NavierStokes | **82659** | 57818 | 64851 | **68116** | 42993 | 48282 |
| Score | 28749 | **87533** | 74843 | **52562** | 47477 | 47066 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 9 | **6** | 12.5 | **12.2539** | 16.4762 | 38.9394 |
| react-dom-ssr | 20 | **14.5** | 18 | **26.4805** | 31.4601 | 50.1216 |
| edge-api-hono | 4 | 4 | 5 | **7.7878** | 14.5148 | 30.723 |
| graphql-engine | 31 | **28** | 31 | **39.0397** | 50.0393 | 70.1192 |
| search-etl-minisearch | 24 | **21** | 28.5 | **27.8205** | 31.3274 | 55.3156 |
| css-linter-postcss | 17 | **9** | 10 | 21.157 | **20.002** | 37.3028 |
| prettier-format-js | 64 | **38** | 40 | 72.0898 | **56.2249** | 73.0614 |
| async-sse-pipeline | 4 | **2** | 3 | **6.3992** | 10.8787 | 26.7183 |
| protocols-msgpack-xml-csv | 30 | **15** | 18 | 34.3536 | **26.0187** | 43.4497 |
| spatial-delaunay-rbush | 20 | **12.5** | 17.5 | **23.4557** | 24.0832 | 43.5128 |
| exact3-shop-page | **0.161** | 0.197 | 0.302 | **5.301** | 15.635 | 28.709 |
| server-access-log | **0.391** | 0.405 | 0.717 | **8.487** | 16.731 | 33.37 |
| server-position-feed | 0.598 | **0.495** | 0.77 | **9.879** | 16.973 | 35.331 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 30 | **19.9962** | 36.0798 | 62.1476 |
| react-dom-ssr | 44 | **30** | 40 | **55.7742** | 63.5463 | 82.5343 |
| edge-api-hono | 11 | **10** | 14 | **17.9175** | 31.6234 | 45.3238 |
| graphql-engine | 47 | 47 | 51 | **61.7287** | 85.7409 | 102.1828 |
| search-etl-minisearch | 45 | **42** | 57 | **51.7996** | 67.8741 | 94.3977 |
| css-linter-postcss | 31 | **22** | 31 | **38.6326** | 47.7519 | 67.7867 |
| prettier-format-js | 121 | 102.5 | **98.5** | **139.5547** | 149.1929 | 158.5491 |
| async-sse-pipeline | 8 | **6** | 9 | **15.8017** | 28.1157 | 45.3398 |
| protocols-msgpack-xml-csv | 54 | **40** | 56 | **63.7422** | 68.8774 | 95.08 |
| spatial-delaunay-rbush | 27 | **22** | 34 | **33.6499** | 44.4949 | 67.1216 |
| exact3-shop-page | 0.464 | **0.445** | 0.752 | **10.628** | 26.414 | 40.867 |
| server-access-log | **1.057** | 1.183 | 1.963 | **18.621** | 35.244 | 58.815 |
| server-position-feed | 1.475 | **0.989** | 1.754 | **23.33** | 32.721 | 55.404 |

## Inline and overflow property reads on the same shape

We kept the existing property read. None of the nine M6 trials clearly reduced CPU time across the 13 applications. Each Linux trial reduced total application CPU time but slowed the Exact shop page and fixed-work RegExp.

The timings and cache trace predate [the AOT call changes](https://github.com/expo/ibex/pull/123). At the measured revision, an inline entry had zero in `aux_u32`. The AOT change uses that field for a header key on ordinary objects. The two trials that always added it to the slot would now compute the wrong address. Only the overflow entry uses that field as a slot offset.

In a separate diagnostic build, the narrow property read `GetById8` accounted for 38.2% of recorded interpreter dispatches in Richards, 22.0% in DeltaBlue and 22.9% in the Exact shop. We counted transfers through the dispatch table at sites with at least eight hits. The timing builds omitted the counters.

We compared each trial with [f08b7a1f](https://github.com/expo/ibex/commit/f08b7a1fe65f269400d45a8bbc445cdf8c09265b) using Rust 1.99.1 and the release JIT build. Each fresh process ran the same bytecode and had to match the output and fuel. We rotated the order of the executables. Negative values mean less time. Parentheses give 95% intervals from 4,000 bootstrap resamples of paired rounds, one comparison at a time. All machines ran other work.

| Machine | Change to the property read | Paired rounds | Total CPU for 13 applications |
|---|---|---:|---:|
| M6 D | Check inline kind and capacity together | 20 | +0.566% (−1.724 to +2.798) |
| M6 D | Always add the cached slot offset | 22 | +1.575% (−3.847 to +3.184) |
| M6 D | Inline expansion for objects, strings and integers | 28 | +0.147% (−0.471 to +0.594) |
| M6 E | Share one read across both storage kinds | 20 | +0.062% (−2.210 to +4.029) |
| M6 E | Select among the remaining three shapes | 22 | +1.548% (−3.866 to +6.674) |
| M6 E | Predict inline storage in the shared read | 28 | +0.903% (−0.217 to +2.254) |
| M6 F | Group the first shape, kind and capacity checks | 20 | +1.259% (−1.024 to +4.373) |
| M6 F | Branch directly to a following conditional jump | 22 | +0.243% (−2.707 to +2.364) |
| M6 F | Select storage before expanding the value | 28 | +1.202% (−0.985 to +3.541) |
| Ryzen | Share one read across both storage kinds | 20 | −1.127% (−1.349 to −0.827) |
| Ryzen | Always add the cached slot offset | 22 | −1.428% (−2.411 to −1.328) |
| Ryzen | Select storage before expanding the value | 28 | −1.462% (−1.978 to −0.976) |

On Ryzen, sharing the read saved CPU time on four large applications combined. In 36 additional rotations of GraphQL, Prettier, protocols and React DOM the change was −2.082% (−2.396 to −2.025). Adding the cached offset unconditionally gave −3.048% (−3.221 to −2.811). Across 216 rotations on three cores, the same trials increased time inside the Exact shop by +4.337% (+4.065 to +4.495) and +3.160% (+2.974 to +3.379). We chose these workloads for follow-up after the initial runs.

### Repeating the Linux comparison with identical copies

We used three new sets of executable files on each of three cores. Each set randomly assigned names to two identical copies of the parent and the three trials. Each trial is compared with the mean of the parents in its rotation. The last row compares the two parents directly. The apps ran for 90 rotations and fixed-work RegExp ran for 45.

| Ryzen | Exact shop in-app time | GraphQL CPU | RegExp CPU |
|---|---:|---:|---:|
| Share one read across both storage kinds | +4.568% (+4.162 to +4.974) | −0.037% (−0.224 to +0.146) | +3.006% (+2.888 to +3.172) |
| Always add the cached slot offset | +3.187% (+2.979 to +3.585) | −0.833% (−1.022 to −0.530) | +3.734% (+3.370 to +3.975) |
| Select storage before expanding the value | +2.241% (+2.065 to +2.717) | −0.460% (−0.731 to −0.189) | +0.954% (+0.766 to +1.204) |
| Identical copies | −0.102% (−0.487 to +0.280) | −0.245% (−0.346 to −0.136) | −0.205% (−0.438 to +0.056) |

We also timed 160,000 iterations of four property reads in the interpreter, after an equal warmup. In 15 Ryzen rotations, sharing the read reduced time for four overflow fields by 1.88% but increased it for inline fields by 3.37%. With the unconditional offset, overflow improved by 2.55% and inline slowed by 2.03%. All three trials slowed the loop that followed each field to another object by 3.65% to 6.39%. These isolated timings do not establish which instructions slowed RegExp.

The new VM test alternates two receivers with the same shape. A separate trace on M6 confirmed that both `GetById8` sites read objects with inline capacities of 4 and 14. The first cached overflow slot 9 with a base of 4. The second cached inline slot 13. Both returned the right values with a fuel budget of one and with GC stress.

The interpreter, default JIT settings and a JIT threshold of four produced the same 248 lines as Bun and Node in a separate check covering getters, deletion, proxy traps and primitive receivers. All builds spent 458 fuel and matched each other at 20 fuel limits. The [data](results-js-engines-m6-jit.json) under `sharedOwnSlotReads` includes the source of the check, per-workload estimates and hashes.

After merging the AOT changes at [29f6e16a](https://github.com/expo/ibex/commit/29f6e16ade110c3d5007e4a73da749a128dab25e), we repeated the Linux correctness checks. The output and fuel still matched. All 1,145 release tests in the VM and SSA libraries passed, including the test that warms the two layouts in opposite orders.

### Retained property read against Bun 1.5.0 and Node 26.15.1

Each machine ran three rotations of the classic V8-v7 script and used 48 samples per bundled workload and 36 per additional application. The M6 columns use medians over nine scores per engine and three host estimates per application. Ten apps use integer millisecond timers. Small differences can change the win count on another run. On M6, Ibex led both peers on 2/8 V8-v7 scores, 1/13 in-app timings and 10/13 whole-process timings. On Ryzen it led on 6/8 V8-v7 scores, 2/13 in-app timings and 13/13 whole-process timings. Counts use strict comparisons and exclude the overall score.

The timed Ibex executables, Bun, Node and the V8-v7 script had the same hashes as in the [filter comparison](#filtering-packed-object-arrays-on-macos-arm64). Ryzen RegExp and GraphQL now edged ahead of both peers, while the M6 Exact shop fell behind Bun. Those changes in rank show run-to-run variation.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 7060 | **76005** | 66230 | **45999** | 45342 | 36696 |
| DeltaBlue | 10414 | 114629 | **184172** | **97478** | 67910 | 89180 |
| Crypto | 31381 | **98745** | 72063 | **59567** | 53911 | 48145 |
| RayTrace | 25974 | **235243** | 185071 | 77033 | **110110** | 103672 |
| EarleyBoyer | 22018 | 129121 | **138740** | 55382 | **72620** | 71303 |
| RegExp | **38587** | 35402 | 19951 | **18092** | 17711 | 9971 |
| Splay | 36431 | **48756** | 30200 | **45513** | 25653 | 17406 |
| NavierStokes | **83698** | 59745 | 73088 | **69154** | 42993 | 48230 |
| Score | 24035 | **84942** | 77995 | **53232** | 47525 | 42044 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | **11** | 22 | **18.6714** | 29.7614 | 64.3723 |
| react-dom-ssr | 22.5 | **16.5** | 22.5 | **33.4151** | 36.0802 | 59.5653 |
| edge-api-hono | 4 | 4 | 4 | **7.7105** | 15.1213 | 30.3719 |
| graphql-engine | 26 | 20 | 20 | **32.0977** | 36.7 | 52.8909 |
| search-etl-minisearch | 25 | **23** | 31 | **28.5472** | 34.8515 | 60.3951 |
| css-linter-postcss | 19 | **11** | 12 | 23.3985 | **22.9932** | 41.3044 |
| prettier-format-js | 70 | **40.5** | 41.5 | 78.7243 | **60.4365** | 76.7895 |
| async-sse-pipeline | 3 | **2** | 3 | **6.2869** | 11.4526 | 26.0289 |
| protocols-msgpack-xml-csv | 31 | **15** | 18 | 35.0209 | **27.2165** | 44.1457 |
| spatial-delaunay-rbush | 17 | **11** | 14 | **20.177** | 21.8199 | 39.3247 |
| exact3-shop-page | 0.227 | **0.218** | 0.326 | **6.31** | 19.344 | 31.291 |
| server-access-log | **0.414** | 0.481 | 0.861 | **8.578** | 21.508 | 43.465 |
| server-position-feed | 0.667 | **0.519** | 1.049 | **11.245** | 22.129 | 44.291 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 30 | **19.7997** | 36.0419 | 62.1921 |
| react-dom-ssr | 44 | **31.5** | 40 | **55.4454** | 65.4995 | 81.6916 |
| edge-api-hono | 11 | **9** | 14 | **18.2799** | 31.7076 | 45.2331 |
| graphql-engine | **47** | 49 | 51 | **61.5374** | 88.194 | 102.9513 |
| search-etl-minisearch | 44 | **42** | 57 | **51.703** | 67.4094 | 94.1881 |
| css-linter-postcss | 31 | **22.5** | 31 | **38.9276** | 47.9511 | 68.053 |
| prettier-format-js | 122 | 101.5 | **98** | **139.8927** | 149.4252 | 158.6091 |
| async-sse-pipeline | 8 | **6** | 9 | **15.4084** | 28.5629 | 44.7689 |
| protocols-msgpack-xml-csv | 54 | **40** | 57 | **64.0851** | 68.8258 | 96.9787 |
| spatial-delaunay-rbush | 27 | **22** | 34 | **33.726** | 44.2632 | 67.339 |
| exact3-shop-page | 0.445 | **0.441** | 0.765 | **9.959** | 25.553 | 41.228 |
| server-access-log | **1.056** | 1.193 | 1.983 | **18.906** | 35.238 | 58.715 |
| server-position-feed | 1.474 | **0.997** | 1.695 | **23.154** | 32.935 | 54.615 |

## Forwarding three constructor arguments on macOS ARM64

In 60 paired runs on three M6 Minis, the macOS ARM64 JIT used **3.23% less CPU time on fixed-work RayTrace**. Each run spent 113,424,041 fuel. A separate diagnostic build counted 13,141,375 calls that forwarded three fields with numeric defaults. The Linux x86-64 rebuild with the shared field packing matched the parent executable byte for byte. The new entry only runs in a macOS ARM64 JIT build.

A compiled caller can now run a verified forwarding constructor such as `function Point(){ this.init.apply(this, arguments) }` before entering the general constructor helper. It checks the current method, `apply` and field additions, then uses the existing code to pack the three values. A miss restores the allocation cursor. The caller can still run the original code with the same arguments and budget. See [LLP 0007.019 §2.2](../llp/0007.019-wave17-apply-super-assign-hofs-builtins.rfc.md) for the guards.

We compared release JIT builds against [f94cace0](https://github.com/expo/ibex/commit/f94cace0c960dddc95e256d242babc54fd7ec644) using Rust 1.99.1. We kept bytecode fixed, checked output and fuel, and rotated which fresh process ran first. All four hosts were shared. Negative changes mean less work or time. Parentheses show the middle 95% of 4,000 bootstrap medians of paired changes for each comparison.

| Fixed-work RayTrace | Pairs | CPU time | Elapsed time | Instructions retired |
|---|---:|---:|---:|---:|
| M6 D | 20 | −4.157% (−7.518 to −0.139) | −4.136% (−7.879 to −0.095) | −4.45% |
| M6 E | 20 | −3.234% (−5.219 to +3.842) | −2.730% (−5.391 to +3.392) | −4.52% |
| M6 F | 20 | −1.615% (−4.853 to +1.359) | −4.653% (−8.546 to +7.577) | −4.50% |
| All three | 60 | −3.234% (−4.754 to −0.838) | −4.073% (−5.468 to −0.931) | |

Each Mac ran six pairs of all eight fixed workloads, 14 further pairs of RayTrace, 48 pairs of all 13 applications and 96 additional pairs of React server rendering and protocol parsing. Instruction counts come from four more runs per binary for RayTrace. All three final executables matched. We excluded one extra batch on Mac E because its build cache had reused a different trial, then rebuilt it and verified its hash before repeating the comparison.

### Checks for slowdowns

The first version handled only numeric defaults. It repeated checks when the initializer copied fields directly. Sharing the packing code fixed that issue. Another trial used four slots per receiver. It reduced memory use but gave no clear timing improvement, so the final version keeps twelve. Forcing compilation of additional call patterns also failed to improve RayTrace.

With the shared packing code, the earlier entry reduced RayTrace CPU time by 4.113% across 78 pairs. Crypto looked slower in the first 18 pairs. After 72 more pairs its combined change was +0.830% (−0.390 to +1.798). The 13 applications together showed +0.213% (−0.018 to +0.399) over 168 pairs.

Two apps looked slower even though neither used the new entry in a separate trace. We repeated the tests in four groups per Mac with two identical copies of each build. Each group randomly assigned filenames, rotated all four executables and compared the two means within each round. We moved the C function for the new entry from before the interpreter loop to after it in the source file and ran fresh comparisons. The timings alone cannot isolate the effect of code placement.

| CPU time | Earlier entry with duplicate controls | Final entry |
|---|---:|---:|
| React server rendering | +0.477% (+0.309 to +0.679) | +0.417% (+0.135 to +0.725) |
| Protocol parsing | +0.361% (+0.125 to +0.587) | −0.009% (−0.282 to +0.343) |
| 13 apps combined | +0.156% (+0.022 to +0.231) | −0.046% (−0.132 to +0.073) |

The two individual apps each have 384 earlier rounds and 432 final pairs. The totals use 144 rounds per version. The earlier controls compared identical parent copies at +0.075% (−0.076 to +0.177) across the 13 apps. The final change in time inside the Exact shop was +0.136% (−0.555 to +0.586). The combined CPU change for the eight fixed workloads was −0.621% (−1.404 to +0.018).

In the first full run DeltaBlue and native React also looked slower, while the position feed and Hono looked faster. We checked these alongside React server rendering with three fresh groups of duplicate binaries on each host. Each group rotates all four executables through every position. Each round compares the means of each pair of copies. The last column uses the nine group medians as the units of comparison. The repeated cases were selected after the first run.

| CPU time | First comparison | Repeat by round | Repeat by group |
|---|---:|---:|---:|
| DeltaBlue | +1.587% (+0.047 to +5.830) | −0.354% (−0.821 to +0.606) | −0.158% (−0.616 to +0.755) |
| Native React | +0.373% (+0.061 to +0.581) | +0.207% (−0.094 to +0.495) | +0.036% (−1.058 to +0.499) |
| React server rendering | +0.417% (+0.135 to +0.725) | +0.200% (−0.043 to +0.423) | +0.337% (−0.221 to +1.347) |
| Position feed | −0.547% (−0.781 to −0.014) | −0.013% (−0.378 to +0.347) | +0.396% (−0.499 to +1.562) |
| Hono | −0.606% (−1.129 to −0.064) | +0.032% (−0.374 to +0.397) | +0.080% (−0.834 to +0.797) |

Each repeated application had 432 rounds. DeltaBlue had 36. All five workloads had repeat intervals that included zero. React server rendering still had a positive CPU estimate in both runs, so a small cost remains possible. Total CPU time across the 13 applications showed no clear change.

### What the constructor saves

Each loop warms up with 6,000 calls, then times 180,000 calls while retaining the last 64 objects. We ran 32 pairs per Mac and checked each result against Bun and Node.

| Time in the loop | 96 pairs |
|---|---:|
| Fractional values with defaults | −8.426% (−8.983 to −8.019) |
| Zero, integer and fraction with defaults | −9.781% (−10.422 to −8.946) |
| Fractional values copied directly | −8.805% (−9.670 to −8.093) |

The regression test replaces the initializer after warmup, adds a throwing setter and overrides `apply`. It covers both signs of infinity, NaN and signed zero. It checks the interpreter and JIT output and every fuel pause at five budgets, including a run with no room for extra JIT roots. A separate test exercised all eight default masks. Its 57 output lines agreed with Bun and Node, and the interpreter and JIT agreed at 25 fuel limits. The [data](results-js-engines-m6-jit.json) under `arm64ForwardedTriples` includes the individual trials, sources for the loops and checks, release hashes and timing estimates.

### Forwarded constructors against Bun 1.5.0 and Node 26.15.1

The classic V8-v7 scores measure throughput. The matched runs above hold work constant. Despite the improvement in fixed-work RayTrace, Ibex still trails both engines on the standard RayTrace benchmark. All engines ran on shared machines and their load varied during the comparison.

The Exact shop took 0.166 ms in the M6 release with the JIT enabled and 0.163 ms with the JIT switched off in that same executable. On Ryzen the corresponding times were 0.453 ms and 0.585 ms. The [Android device comparison](jitless-arm-mobile.md#android-interpreter-and-experimental-jit-on-december-18) used separate interpreter and JIT builds.

Each machine ran three rotations of the classic V8-v7 script and used 48 samples per bundled workload and 36 per additional application. The M6 columns use medians over nine scores per engine and three host estimates per application. Ten apps use integer millisecond timers. Small differences can change the win count on another run. On M6, Ibex led both peers on 2/8 V8-v7 scores, 2/13 in-app timings and 10/13 whole-process timings. On Ryzen it led on 6/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. Counts use strict comparisons and exclude the overall score.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 6556 | **81406** | 61761 | **45970** | 45229 | 39344 |
| DeltaBlue | 10552 | 125366 | **142960** | **97815** | 70092 | 91236 |
| Crypto | 30594 | **110876** | 64418 | **59701** | 53796 | 48196 |
| RayTrace | 26808 | **227251** | 166276 | 76441 | **109666** | 104042 |
| EarleyBoyer | 20797 | 115348 | **134144** | 55564 | 72299 | **73849** |
| RegExp | **35003** | 30670 | 18657 | **17764** | 17655 | 10393 |
| Splay | 32067 | **44584** | 34554 | **45056** | 25279 | 17472 |
| NavierStokes | **76350** | 56039 | 60338 | **69016** | 42993 | 48282 |
| Score | 24409 | **83817** | 68199 | **52982** | 47637 | 43648 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 9 | **7** | 13 | **12.5052** | 17.1576 | 39.0795 |
| react-dom-ssr | 19 | **12** | 17 | **24.8546** | 25.2487 | 45.1017 |
| edge-api-hono | 4 | 4 | 4 | **7.0668** | 12.6522 | 28.1317 |
| graphql-engine | 24 | **18** | 18.5 | **30.167** | 34.0702 | 48.6435 |
| search-etl-minisearch | 22 | **20** | 27 | **25.7807** | 29.3879 | 52.8602 |
| css-linter-postcss | 14 | 8 | 8 | 16.1426 | **15.7617** | 31.0257 |
| prettier-format-js | 71 | **43** | 46 | 81.5058 | **64.508** | 84.5007 |
| async-sse-pipeline | 4 | **3** | 4 | **7.1222** | 14.0684 | 32.6205 |
| protocols-msgpack-xml-csv | 30 | **15** | 18 | 33.354 | **25.5221** | 42.694 |
| spatial-delaunay-rbush | 19 | **12** | 15 | **21.7222** | 21.8508 | 40.5976 |
| exact3-shop-page | **0.166** | 0.192 | 0.317 | **5.263** | 14.757 | 28.446 |
| server-access-log | **0.362** | 0.433 | 0.709 | **8.198** | 16.081 | 34.651 |
| server-position-feed | 0.599 | **0.474** | 0.807 | **10.137** | 17.74 | 35.126 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 29.5 | **19.8813** | 35.9943 | 61.7259 |
| react-dom-ssr | 44 | **31** | 40 | **55.7532** | 63.8185 | 82.2467 |
| edge-api-hono | 11 | **10** | 14 | **18.6094** | 31.8684 | 45.4478 |
| graphql-engine | 47 | 47 | 51 | **62.4616** | 86.131 | 102.7509 |
| search-etl-minisearch | 45 | **42** | 56 | **52.1765** | 68.0895 | 93.7956 |
| css-linter-postcss | 31 | **22** | 31 | **38.7913** | 47.6128 | 67.8174 |
| prettier-format-js | 122 | 102 | **98** | **140.3086** | 148.2713 | 157.4175 |
| async-sse-pipeline | 8 | **6** | 10 | **15.5942** | 28.6826 | 45.508 |
| protocols-msgpack-xml-csv | 54 | **40** | 58 | **63.9411** | 69.0953 | 96.8142 |
| spatial-delaunay-rbush | 27 | **22** | 35 | **33.5228** | 44.2117 | 68.5843 |
| exact3-shop-page | 0.453 | **0.447** | 0.765 | **10.147** | 26.558 | 40.079 |
| server-access-log | **1.063** | 1.189 | 1.995 | **18.396** | 35.578 | 59.757 |
| server-position-feed | 1.47 | **0.992** | 1.797 | **23.329** | 32.954 | 55.576 |

## Bitwise field updates on macOS ARM64

Richards used **10.55% less CPU time** over 72 paired runs on three M6 Minis. Elapsed time fell by 10.72%. Each invocation ran the same work and spent 104,262,006 fuel. For all 13 applications combined, the change in CPU time was −0.209% (−0.555 to +0.192). The interval includes zero.

The macOS ARM64 JIT can now execute a short prototype method such as `this.state = this.state | mask` at its call site. The method must update one writable field and return undefined. It can use AND, OR or XOR. The caller looks up the current method, validates the closure, checks space for the skipped frame and reads the mask from the global object’s overflow storage on every call. If any check fails, the ordinary call still has its original receiver, callee and fuel. See [LLP 0032.003 §2.1](../llp/0032.003-method-getter-inlining-loop-precision-and-osr.rfc.md).

### Fixed work on the three Minis

The baseline was [34bd14e1](https://github.com/expo/ibex/commit/34bd14e1638f8827318c77ece9a74f1c4de1c6e3). We built both versions in release mode using Rust 1.99.1 and enabled the JIT. Each Mac ran six pairs of all eight fixed workloads, 18 additional rotations of Richards, and 24 pairs of all 13 applications. We kept bytecode fixed, checked output and fuel, and rotated process order. All hosts were shared. Negative changes mean less time or work. Parentheses show the middle 95% of 4,000 bootstrap medians of paired changes.

| Richards | Pairs | CPU time | Elapsed time | Instructions retired |
|---|---:|---:|---:|---:|
| M6 D | 24 | −11.616% (−14.847 to −10.289) | −11.708% (−13.866 to −10.268) | −6.08% |
| M6 E | 24 | −12.519% (−15.680 to −7.220) | −13.371% (−15.580 to −5.667) | −6.07% |
| M6 F | 24 | −9.001% (−9.985 to −7.187) | −8.724% (−11.199 to −6.825) | −6.07% |
| All three | 72 | −10.546% (−12.418 to −8.938) | −10.723% (−13.387 to −8.821) | |

The 54 additional rotations included the same executable with `IBEX_JIT_NO_ARM_BIT_UPDATE=1`. Enabling the optimization changed CPU time by −12.350% (−14.536 to −9.376) relative to that control. Each instruction count compares medians from three separate runs per binary and host.

The first trial required an installed JIT entry for the method. It cut instruction counts by about 5.2%. Skipping that lookup after verifying the method and checking its stack requirements saved about 6.1%. Combining the two integer tag checks made little additional difference, so the final version keeps separate checks. Trial timings are excluded from the table.

| Workload group | Pairs | CPU time | Elapsed time |
|---|---:|---:|---:|
| Eight fixed workloads | 18 | −2.673% (−4.870 to +1.167) | −3.659% (−5.131 to +2.274) |
| All 13 applications | 72 | −0.209% (−0.555 to +0.192) | −0.131% (−0.657 to +0.490) |
| Exact shop | 72 | +0.078% (−1.117 to +1.652) | −1.261% (−3.065 to +2.832) |

The interpreter and JIT regression test compares outputs, total fuel and every pause at six budgets, including one tick. It covers negative operands, mask changes, coercion, frozen objects, getters, setters, replacement methods and exceptions. We verified that the JIT emitted all three operations. See `arm64BitUpdates` in the [data](results-js-engines-m6-jit.json) for the controls, hashes and per-workload results.

A separate run on Mac D compared the same three scripts with Bun and Node. All three engines agreed with a strict directive. Without it, the Ibex interpreter and both JIT builds throw on the write to a frozen object. Bun and Node silently ignore that write. The [existing standalone script issue](../issues/20261218-check-frozen-property-writes-in-standalone.md) tracks this difference. All Ibex runs matched on fuel and output, including under GC stress.

[PR #125](https://github.com/expo/ibex/pull/125) landed during timing. After updating the test fixture and merging the dispatch label changes, we rebuilt the release on D and E. Both executables matched the timed build byte for byte. The Linux x86-64 executable code section matched across the baseline, candidate and merged builds. The Ryzen Richards ranking still changed between runs. Ibex scored 46,231 to Bun’s 48,473 in the baseline comparison and 46,108 to Bun’s 45,949 in the candidate comparison. The new optimization runs only on macOS ARM64.

### Results against Bun 1.5.0 and Node 26.15.1

Each machine ran three rotations of the classic V8-v7 script and used 48 samples per bundled workload and 36 per additional application. The M6 columns use medians over nine scores per engine and three host estimates per application. Ten apps use integer millisecond timers. Small differences can change the win count on another run. On M6, Ibex led both peers on 2/8 V8-v7 scores, 2/13 in-app timings and 11/13 whole-process timings. On Ryzen it led on 5/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. Counts use strict comparisons and exclude the overall score.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 9351 | **76821** | 64193 | **46108** | 45949 | 38532 |
| DeltaBlue | 10744 | 103111 | **170055** | **96744** | 68095 | 88849 |
| Crypto | 33728 | **107071** | 73867 | **58247** | 53764 | 47911 |
| RayTrace | 29378 | **233763** | 206013 | 76737 | **110406** | 103820 |
| EarleyBoyer | 23102 | 126561 | **134966** | 55509 | **72606** | 70936 |
| RegExp | **40448** | 35675 | 20254 | 17837 | **18183** | 10365 |
| Splay | 35823 | **44828** | 33713 | **44836** | 25962 | 42693 |
| NavierStokes | **81768** | 55502 | 64490 | **69006** | 42993 | 47986 |
| Score | 25150 | **81731** | 80978 | **52835** | 47734 | 47613 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 9 | **7** | 13 | **12.6306** | 16.6223 | 39.8271 |
| react-dom-ssr | 22 | **15** | 18 | **27.9273** | 30.3704 | 49.2122 |
| edge-api-hono | 4 | 4 | 5 | **7.4755** | 14.2063 | 31.373 |
| graphql-engine | 29 | **23.5** | 24 | **36.1068** | 41.461 | 62.192 |
| search-etl-minisearch | 27.5 | 27.5 | 38 | **32.4453** | 42.2411 | 74.0956 |
| css-linter-postcss | 21 | **14** | 14.5 | **26.6182** | 30.0309 | 48.8728 |
| prettier-format-js | 68 | **39** | 42 | 77.3338 | **59.1029** | 76.8822 |
| async-sse-pipeline | 4 | **2.5** | 4 | **6.7612** | 12.2094 | 27.4473 |
| protocols-msgpack-xml-csv | 32 | **16** | 19 | 36.1214 | **28.1034** | 45.7685 |
| spatial-delaunay-rbush | 17 | **11** | 14 | **19.9765** | 21.497 | 38.7987 |
| exact3-shop-page | **0.161** | 0.183 | 0.302 | **4.83** | 12.811 | 27.14 |
| server-access-log | **0.337** | 0.407 | 0.716 | **7.342** | 17.972 | 32.148 |
| server-position-feed | 0.57 | **0.494** | 0.776 | **9.272** | 17.474 | 32.586 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 30 | **19.7165** | 36.0611 | 62.6199 |
| react-dom-ssr | 44 | **32** | 40 | **55.4293** | 65.2624 | 82.0494 |
| edge-api-hono | 11 | **10** | 13.5 | **17.9752** | 31.8717 | 45.7152 |
| graphql-engine | 47 | **46.5** | 51 | **61.7363** | 84.9126 | 102.3229 |
| search-etl-minisearch | 44 | **42** | 57 | **51.7059** | 67.6863 | 94.7398 |
| css-linter-postcss | 31 | **23** | 31 | **38.506** | 48.1172 | 67.8135 |
| prettier-format-js | 121 | 103 | **99** | **138.7321** | 148.5662 | 158.2314 |
| async-sse-pipeline | 8 | **6** | 9 | **15.2411** | 28.4058 | 45.0952 |
| protocols-msgpack-xml-csv | 54 | **40** | 58 | **63.8868** | 68.4317 | 96.6721 |
| spatial-delaunay-rbush | 27 | **22** | 34.5 | **33.4988** | 44.1114 | 66.986 |
| exact3-shop-page | 0.504 | **0.446** | 0.746 | **10.88** | 25.308 | 40.016 |
| server-access-log | **1.09** | 1.184 | 1.972 | **19.082** | 35.282 | 59.228 |
| server-position-feed | 1.469 | **0.997** | 1.738 | **23.528** | 33.155 | 55.033 |

## Repeated collection bounds on macOS ARM64

With the same bytecode and 312,885,625 fuel per invocation, the new JIT used **2.755% less CPU time** on DeltaBlue. Elapsed time fell by 2.85%. Running DeltaBlue alone under the standard V8-v7 timer gave a score change of +3.087% (−1.917 to +5.545). The interval for the isolated score includes zero. The separate comparison against Bun and Node below uses the full suite.

A loop that walks two collections may call methods both to check their lengths and to read their elements. The macOS ARM64 JIT can now inline those methods under the guards already used on x86-64. Before selecting compact calls for the remaining work, it checks for four inline caches, then looks for two guarded lengths and two indexed reads. In `sink.add(item.value())`, a callback in `value` can replace `sink.add`. The current call must use the saved method and receiver. The next iteration must see the replacement. See [LLP 0032.003 §2.1](../llp/0032.003-method-getter-inlining-loop-precision-and-osr.rfc.md).

### Matched runs on three M6 Minis

We built the parent [c37f6d0f](https://github.com/expo/ibex/commit/c37f6d0f508d1aba70072bdb46dad321bd76b62e) and both candidates with Rust 1.99.1 in release mode. Every fixed-work comparison used fresh processes on the same host, rotated execution order and verified output and fuel. The bytecode stayed fixed. Changes below are medians of paired percentages. Negative time changes favor the new version. Parentheses show the middle 95% of 4,000 bootstrap medians. These intervals describe individual comparisons on shared machines.

| DeltaBlue | Pairs | CPU time | Elapsed time | Instructions retired |
|---|---:|---:|---:|---:|
| M6 D | 15 | −2.744% (−2.786 to −2.017) | −2.776% (−3.020 to −2.278) | −2.54% |
| M6 E | 15 | −2.712% (−4.886 to −2.455) | −2.666% (−5.545 to −2.461) | −2.46% |
| M6 F | 15 | −3.368% (−6.290 to −1.869) | −3.290% (−7.579 to −1.457) | −2.38% |
| All three | 45 | −2.755% (−3.030 to −2.501) | −2.852% (−3.346 to −2.616) |  |

Each Mac ran six pairs of all eight fixed workloads plus nine more comparisons of DeltaBlue and RegExp. Instruction counts compare medians of three additional runs per binary and host. The isolated suite check ran 12 balanced triples per Mac. Relative to the same executable with `IBEX_JIT_NO_REPEATED_BOUNDS=1`, the score changed by +1.828% (−7.124 to +4.228). Higher scores are better.

Inlining the collection methods alone left exits at the call that consumes the result of another method. That trial retired nearly the same number of instructions as the parent. Allowing a compact call to the saved method removed those exits. We also tried additional property reads and writes. They did not improve the pattern of exits.

The first version checked for the two pairs of reads in every eligible function regardless of inline cache count. It changed DeltaBlue CPU time by −2.478% (−3.823 to −1.153) across 72 matched pairs. Its RegExp CPU time changed by +0.312% (+0.190 to +0.472) relative to the parent across 162 pairs, though the switch in that same executable showed no clear difference. This prompted the four-cache check. In a direct comparison across the three Macs, the new version changed total application CPU time by −0.129% (−0.197 to −0.069) relative to the first.

| New version versus parent | Pairs | CPU time | Elapsed time |
|---|---:|---:|---:|
| RegExp alone | 189 | −0.088% (−0.216 to +0.120) | −0.110% (−0.327 to +0.067) |
| Eight fixed workloads | 18 | −2.048% (−3.860 to −0.504) | −2.336% (−4.427 to −0.294) |
| Thirteen apps | 252 | −0.204% (−0.318 to −0.152) | −0.255% (−0.353 to −0.154) |

The application measurements include 36 rounds per host against the parent and first candidate, then 48 against the parent and the new version with repeated bounds disabled. RegExp also ran in those 48 rounds. We added times within each round before forming ratios. For the 13 applications, the total measured by the programs themselves changed by −0.533% (−0.592 to −0.001). With the switch in the same binary, application CPU time changed by −0.125% (−0.179 to −0.047).

### Where the protocols workload spends time

We timed five parts of the protocols bundle separately using the first candidate. The diagnostic ran 32 rotations per machine in fresh processes, with the original checksum. Each MessagePack row totals four calls and includes the size or value checks. The XML parse phase includes setup. The XML writing and CSV phases include summing prices. These extra timers add overhead. The table shows median milliseconds for each phase.

| Phase | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|
| MessagePack encode | 6.2841 | 2.3344 | **2.2332** | 9.6621 | **6.3884** | 7.2272 |
| MessagePack decode | 10.8295 | **2.6129** | 4.6769 | 12.6608 | **8.4383** | 14.7623 |
| XML parse | 5.7431 | **4.853** | 5.2514 | 22.9886 | **16.8368** | 20.9117 |
| XML sum and write | 1.8856 | **1.4042** | 1.5504 | 6.9035 | **4.5283** | 5.4609 |
| CSV parse and sum | **0.6695** | 1.0218 | 1.056 | **2.2921** | 2.7728 | 3.0074 |

On M6, MessagePack decoding accounted for the largest difference from Bun. Separate traces on the original bytecode showed that the parent compiled `readHeadByte` on Ryzen and declined it on all three Macs. The timing includes the entire decoder, so it cannot tell us how much time this method alone costs. On Ryzen, the parent and both candidates had identical machine code in the `.text` section. [Measurements](results-js-engines-m6-jit.json) are under `arm64RepeatedBounds`.

### Results against Bun 1.5.0 and Node 26.15.1

The Minis were busier during the final comparison. On D, E and F respectively, the one-minute system load sampled at each process launch averaged 4.6, 4.9, 6.9 in the first V8-v7 comparison and 16.0, 11.1, 22.3 in the final one. Use the matched measurements above to assess the change in Ibex. The following tables compare engines within the final run.

On Ryzen, Richards changed places with Bun even though the Ibex machine code stayed the same. In the first comparison Ibex scored 45,988 to Bun’s 45,247. In the final comparison the scores were 46,069 and 48,985. Two runs on shared machines can give different rankings.

Each machine ran three rotations of the classic V8-v7 script and used 48 samples per bundled workload and 36 per additional application. The M6 columns use medians over nine scores per engine and three host estimates per application. Ten apps use integer millisecond timers. Small differences can change the win count on another run. On M6, Ibex led both peers on 2/8 V8-v7 scores, 3/13 in-app timings and 11/13 whole-process timings. On Ryzen it led on 4/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. Counts use strict comparisons and exclude the overall score.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 7537 | 60674 | **71727** | 46069 | **48985** | 37198 |
| DeltaBlue | 9805 | 90198 | **139059** | **97650** | 69569 | 90879 |
| Crypto | 28849 | **86085** | 53944 | **59277** | 53648 | 48304 |
| RayTrace | 25234 | **212618** | 167090 | 74369 | **109074** | 104412 |
| EarleyBoyer | 20781 | **99076** | 94119 | 55229 | 72703 | **73182** |
| RegExp | **33878** | 28878 | 18129 | 17893 | **18384** | 10294 |
| Splay | 34381 | 38748 | **50541** | **44690** | 25936 | 42677 |
| NavierStokes | **67670** | 53519 | 58708 | **69154** | 43036 | 48230 |
| Score | 22185 | **67854** | 67372 | **52520** | 47873 | 47703 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 10 | **8** | 16 | **13.9662** | 20.406 | 47.2247 |
| react-dom-ssr | 23 | **18** | 22 | **30.0516** | 36.4623 | 59.1188 |
| edge-api-hono | **5** | 6 | 6 | **9.1778** | 18.541 | 37.3286 |
| graphql-engine | 26 | **19** | 20 | **32.307** | 34.9386 | 50.8272 |
| search-etl-minisearch | 26 | 26 | 36 | **30.513** | 39.2353 | 68.4094 |
| css-linter-postcss | 23 | **14** | 16 | **27.5158** | 30.5681 | 53.0908 |
| prettier-format-js | 83.5 | **56** | 58 | 96.0802 | **79.8512** | 102.5543 |
| async-sse-pipeline | 6 | **4** | 7 | **11.1161** | 17.5647 | 44.834 |
| protocols-msgpack-xml-csv | 44 | **26** | 36 | 51.7339 | **44.1489** | 74.3196 |
| spatial-delaunay-rbush | 23 | **17** | 21 | **26.6662** | 30.4475 | 55.19 |
| exact3-shop-page | **0.24** | 0.282 | 0.437 | **7.282** | 18.307 | 37.87 |
| server-access-log | **0.451** | 0.56 | 0.999 | **9.516** | 22.636 | 45.37 |
| server-position-feed | 0.784 | **0.621** | 1.15 | **12.985** | 23.009 | 47.816 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 30 | **19.9144** | 36.2025 | 62.3299 |
| react-dom-ssr | 44 | **31** | 40 | **55.9269** | 64.1129 | 82.0328 |
| edge-api-hono | 11 | **10** | 14 | **18.4883** | 31.7073 | 45.177 |
| graphql-engine | 47 | **46.5** | 51 | **61.8173** | 85.8515 | 102.6841 |
| search-etl-minisearch | 44.5 | **42** | 56 | **51.8046** | 67.1184 | 94.0941 |
| css-linter-postcss | 31 | **22** | 31 | **38.971** | 47.8006 | 67.9449 |
| prettier-format-js | 122 | 103 | **98** | **140.1085** | 149.268 | 156.8704 |
| async-sse-pipeline | 8 | **6** | 10 | **15.3499** | 28.2637 | 45.4238 |
| protocols-msgpack-xml-csv | 54 | **40** | 57 | **63.7585** | 69.2327 | 95.724 |
| spatial-delaunay-rbush | 27 | **22** | 34 | **33.595** | 44.2137 | 67.3471 |
| exact3-shop-page | 0.477 | **0.448** | 0.754 | **10.955** | 26.764 | 40.659 |
| server-access-log | **1.079** | 1.184 | 1.982 | **18.546** | 35.186 | 59.808 |
| server-position-feed | 1.469 | **0.991** | 1.747 | **22.854** | 33.184 | 54.225 |

## Cached byte reads on macOS ARM64

Across 648 paired runs on three M6 Minis, the protocols workload used **3.834% less CPU time** and finished **3.920% sooner**. The JIT now recognizes a method that caches a byte read from a DataView. It checks the current sentinel, receiver, methods, view, bounds, fuel and stack before advancing the cursor and filling the cache. A failed check restarts the method with both stores pending. See [LLP 0032.003 §2.3](../llp/0032.003-method-getter-inlining-loop-precision-and-osr.rfc.md).

The MessagePack decoder triggered the new 48-byte entry. None of the other 20 fixed inputs triggered it. The entry and its helper are compiled only for the macOS ARM64 JIT. The Linux x86-64 release had the same executable code section as its parent. The iOS and Android interpreters omit this path.

### From the first trial to the release

On the Ryzen 5 3600, disabling the existing x86-64 byte dispatch cost 13.652% more CPU time on protocols. Disabling the method join cost 10.442%. Running without the JIT cost 84.833%. These are separate comparisons against the same executable over 56 shuffled rotations. The M6 trial targeted the byte read itself.

We used Rust 1.99.1 and compared against [d6034bfd](https://github.com/expo/ibex/commit/d6034bfdaf8e3214b63eba97054dac77f16a0758). Each fresh Ibex process ran identical bytecode and had to match output and fuel. After one warmup, we shuffled workload order and rotated process order within each block. Values are median paired changes. Negative time changes favor the new build. Parentheses give 95% intervals from 4,000 bootstrap resamples of the rounds, separately for each comparison. These machines ran other work. Each trial has its own control.

| Protocols trial | M6 Mini | Paired rounds | CPU time vs parent | Retired instructions |
|---|---|---:|---:|---:|
| Look up field names on each miss | D, E, F | 288 | +3.166% (+2.677 to +3.948) | +3.904% |
| Read the canonical view layout | D | 96 | −0.997% (−1.532 to −0.457) | −0.623% |
| Also resolve prototype slots at compile time | E | 96 | −2.590% (−4.086 to −1.576) | −2.049% |
| Also inline checked slot reads | F | 96 | −6.478% (−10.587 to −0.946) | −3.324% |
| Final build | D | 216 | −3.599% (−3.811 to −3.392) | −3.345% |
| Final build | E | 216 | −6.211% (−8.341 to −2.861) | −3.378% |
| Final build | F | 216 | −5.299% (−6.703 to −2.276) | −3.370% |

The trial rows are separate from the final estimates. Each counter comparison uses medians from separate `time -lp` runs per executable, seven in the first trial and five thereafter. The first row shows the median of the three host changes.

| Final build | Rounds | CPU time | Process elapsed time |
|---|---:|---:|---:|
| Protocols vs parent | 648 | −3.834% (−4.294 to −3.564) | −3.920% (−4.288 to −3.580) |
| Protocols vs same binary with `IBEX_JIT_NO_BYTE_READER=1` | 540 | −3.925% (−4.155 to −3.656) | −3.776% (−4.058 to −3.366) |
| Protocols in the full run alone | 108 | −3.899% (−6.547 to −2.001) | −4.234% (−6.892 to −2.413) |
| All 13 applications | 108 | −0.512% (−1.120 to +0.878) | +0.367% (−1.032 to +0.829) |
| All eight fixed-work V8-v7 inputs | 18 | +0.721% (−1.340 to +2.952) | −0.190% (−1.831 to +4.330) |

The parent comparison combines 180 three-way rounds and 36 full-suite pairs per Mac. Totals sum the times within each round before forming ratios. Neither suite total showed a clear change.

Delaunay/RBush CPU time changed by +1.849% (+0.432 to +4.621) in the first full run. Its instruction count changed by less than 0.1% on every Mac. A separate 540-pair follow-up measured −0.143% (−0.466 to +0.190).

After warmup we changed the sentinel, cursor, object, methods or view in 30 separate tests. We repeated each with zero, five and 21 extra fields before the reader state. The trace confirmed compilation in all 90 cases. Outputs matched Bun, Node and the prior and new Ibex builds with and without the JIT. The four Ibex runs agreed on fuel in every case. The regression test also compares interrupted execution at four fuel budgets and runs under GC stress.

### Where the protocols time went

A separate instrumented bundle timed four MessagePack round trips, XML and CSV, preserving the original checksum. Each machine ran 60 rotations of five configurations. These are medians of the individual phases in milliseconds. Instrumentation can change code generation and timings.

| M6 phase | Parent | New build | Entry disabled | Bun | Node |
|---|---:|---:|---:|---:|---:|
| MessagePack encode | 8.015 | 8.105 | 7.648 | 2.938 | 2.914 |
| MessagePack decode | 13.443 | 12.199 | 13.159 | 3.399 | 5.821 |
| XML parse | 7.708 | 7.486 | 7.107 | 7.085 | 7.857 |
| XML sum and write | 2.446 | 2.298 | 2.318 | 1.849 | 2.198 |
| CSV parse and sum | 0.817 | 0.754 | 0.800 | 1.272 | 1.344 |

On M6, paired MessagePack decode time changed by −9.676% (−10.152 to −9.298) vs the parent and −9.364% (−9.763 to −8.852) vs the same executable with the entry disabled. Both encoding and decoding remain slower than Bun and Node. The [raw data](results-js-engines-m6-jit.json) under `arm64CachedByteReads` include the Ryzen phase measurements, build hashes, controls and scores.

### Results against Bun 1.5.0 and Node 26.15.1

Each machine ran three rotations of the classic V8-v7 script and used 48 samples per bundled workload and 36 per additional application. The M6 columns use medians over nine scores per engine and three host estimates per application. Ten apps use integer millisecond timers. Small differences can change the win count on another run. On M6, Ibex led both peers on 2/8 V8-v7 scores, 1/13 in-app timings and 10/13 whole-process timings. On Ryzen it led on 4/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. Counts use strict comparisons and exclude the overall score.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 10036 | **77590** | 76164 | 45850 | **47979** | 37759 |
| DeltaBlue | 13085 | 112255 | **168403** | **97412** | 69516 | 92810 |
| Crypto | 38470 | **106831** | 68920 | **59645** | 53802 | 47992 |
| RayTrace | 29126 | **231913** | 195061 | 76737 | **107076** | 104782 |
| EarleyBoyer | 26667 | 126902 | **153069** | 55625 | 72420 | **73273** |
| RegExp | **43411** | 38041 | 22820 | 17693 | **18438** | 10393 |
| Splay | 41829 | **50753** | 41030 | **45464** | 25475 | 43508 |
| NavierStokes | **113081** | 59657 | 75015 | **69006** | 42907 | 48282 |
| Score | 31144 | **86783** | 84227 | **52800** | 47820 | 47923 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 7 | **5** | 9 | **8.6723** | 12.006 | 29.2861 |
| react-dom-ssr | 15 | **9** | 13 | **18.8983** | 19.9677 | 35.5579 |
| edge-api-hono | 3 | 3 | 3 | **5.042** | 10.763 | 23.2742 |
| graphql-engine | 21 | 15 | 15 | **25.5011** | 27.1288 | 40.3679 |
| search-etl-minisearch | 25 | **23** | 31 | **28.6081** | 34.1959 | 58.9078 |
| css-linter-postcss | 18 | **10** | 10.5 | 21.9343 | **20.1839** | 38.0148 |
| prettier-format-js | 65 | **38** | 40 | 73.495 | **56.1579** | 72.7955 |
| async-sse-pipeline | 4 | **3** | 4 | **7.0667** | 12.9237 | 28.9406 |
| protocols-msgpack-xml-csv | 30 | **16** | 19 | 35.0313 | **28.3629** | 45.925 |
| spatial-delaunay-rbush | 17 | **11** | 13 | **19.4486** | 19.9517 | 37.6832 |
| exact3-shop-page | **0.157** | 0.164 | 0.237 | **4.402** | 11.552 | 24.367 |
| server-access-log | 0.333 | **0.331** | 0.552 | **6.766** | 14.151 | 28.15 |
| server-position-feed | 0.575 | **0.417** | 0.698 | **9.677** | 16.454 | 31.942 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 30 | **19.7714** | 35.7953 | 62.164 |
| react-dom-ssr | 44 | **31** | 40 | **55.6194** | 63.2062 | 82.2872 |
| edge-api-hono | 11 | **10** | 13 | **18.4759** | 31.825 | 45.5196 |
| graphql-engine | 47 | 47 | 50 | **61.5399** | 85.6267 | 102.705 |
| search-etl-minisearch | 45 | **42** | 56 | **51.9521** | 67.3036 | 93.1466 |
| css-linter-postcss | 31 | **22** | 31 | **38.8726** | 47.9794 | 67.122 |
| prettier-format-js | 121 | 102 | **98** | **138.7783** | 149.143 | 156.6278 |
| async-sse-pipeline | 8 | **6** | 9.5 | **15.6387** | 28.3218 | 44.9301 |
| protocols-msgpack-xml-csv | 54 | **40.5** | 56.5 | **64.4998** | 69.2152 | 95.415 |
| spatial-delaunay-rbush | 27 | **22** | 34.5 | **33.5491** | 44.4989 | 67.5477 |
| exact3-shop-page | 0.466 | **0.448** | 0.75 | **10.752** | 26.175 | 40.37 |
| server-access-log | **1.069** | 1.182 | 1.984 | **18.89** | 34.794 | 59.738 |
| server-position-feed | 1.473 | **0.995** | 1.743 | **23.463** | 33.028 | 55.149 |

## Richards and guarded field stores

The new JIT used **7.93% less CPU time on Ryzen** and **1.14% less on the three M6 Minis** for a fixed amount of Richards. The standard V8-v7 score measures throughput over a time limit. In the full suite Ibex edged out Bun on Ryzen by 420 points. Bun led in the longer isolated comparison. On M6 both peers remained much faster.

On x86-64, a loop following object links keeps the owner ready for the store and reloads the next integer field. Both comparisons branch in the same direction. Before committing a reserved step, the loop checks the field and the remaining fuel. The owner and cursor have different shapes and no call or safepoint intervenes before the reload. Dispatch reads the rooted cursor. See [LLP 0032.003 §2.2](../llp/0032.003-method-getter-inlining-loop-precision-and-osr.rfc.md).

On ARM64, field stores use immediate comparisons when the constants fit and defer zero extension of the receiver until the helper needs it. A packed integer read uses an immediate tag mask. The macOS numeric store path now checks for an exact tagged null before trying a number conversion. A match can store compact null directly after the receiver checks. See [LLP 0032.001 §2.3](../llp/0032.001-ssa-compile-cost-collapse-and-compact-exits.rfc.md).

### Fixed work and application checks

We used Rust 1.99.1 in release mode with the JIT and compared against [fcaa7734](https://github.com/expo/ibex/commit/fcaa7734b8c4479f8c576a4198f24164b9062991). Every fresh process had to match output and fuel on identical bytecode. Each fixed Richards run used 104,262,006 fuel. After one warmup, we shuffled workloads and rotated the order of the executables. The tables give median paired percentage changes and individual 95% intervals from 4,000 bootstrap resamples of rounds. Negative times favor the change. Instruction counts compare medians of three additional runs per build on each Mac.

| Fixed Richards | Pairs | CPU time | Elapsed time | Instructions retired |
|---|---:|---:|---:|---:|
| M6 D | 48 | −1.652% (−2.452 to −0.761) | −1.757% (−3.120 to −0.874) | −2.005% |
| M6 E | 48 | −0.952% (−1.133 to −0.786) | −0.957% (−1.127 to −0.742) | −2.011% |
| M6 F | 48 | −1.223% (−2.134 to −0.213) | −1.230% (−2.131 to −0.223) | −2.011% |
| M6 pooled | 144 | −1.140% (−1.309 to −0.927) | −1.097% (−1.339 to −0.889) |  |
| Ryzen 5 3600 | 90 | −7.930% (−8.378 to −7.588) | −7.924% (−8.346 to −7.593) |  |

Each host ran six pairs of all eight fixed workloads and 24 pairs of all 13 applications. The Richards table includes 42 additional pairs per Mac and 84 on Ryzen. For each group below, we summed the times within each round before forming ratios.

| Total CPU time | M6 | Ryzen |
|---|---:|---:|
| Eight fixed workloads | −0.094% (−0.892 to +1.417) | −0.790% (−1.261 to +2.649) |
| Thirteen applications | +0.066% (−0.080 to +0.128) | −0.165% (−0.738 to +0.140) |

On M6 the initial change in position feed CPU time was +0.279% (+0.022 to +0.752). In a separate 540-pair repeat, 180 per Mini, the change was −0.030% (−0.119 to +0.134). The initial increase did not repeat.

### Choosing the generated instructions

Disabling the existing packed link walk increased CPU time by 402.8% on Ryzen and 6.9% on Mini F in the first fixed-work checks. On Ryzen, disabling the part that carried the next field across the store saved 7.63% in a 64-round repeat. That switch also changed the second branch and the source of the dispatch value. We separated the three choices in a diagnostic build. Each row compares against the same binary with all three changes off. We rotated the eight configurations over 24 fixed rounds and eight separate rounds using the isolated Richards scoring harness. Positive score changes favor the change.

| x86-64 change | Fixed CPU time | Isolated score |
|---|---:|---:|
| Branch direction | −5.105% (−6.426 to −4.064) | −0.286% (−0.458 to +0.070) |
| Reload field | −7.586% (−8.403 to −6.945) | +0.231% (−0.876 to +0.869) |
| Read rooted cursor | −0.289% (−0.943 to +1.436) | −0.191% (−0.761 to +0.508) |
| Branch and reload | −8.234% (−9.123 to −6.865) | +0.567% (−0.244 to +1.126) |
| Branch and cursor | −5.243% (−6.487 to −4.289) | −0.741% (−1.095 to +0.639) |
| Reload and cursor | −7.702% (−8.670 to −6.378) | −0.244% (−1.006 to +0.917) |
| All three | −8.168% (−8.711 to −7.443) | +0.168% (−0.671 to +1.279) |

On fixed work, the field reload alone saved 7.59% CPU time. In the timed harness every interval for the score change included zero. In separate Ryzen traces, only function 31 changed between the previous and new builds. Its generated code occupied 18,864 bytes in the fixed driver and 18,768 bytes in the timed one. In each driver 1,882 bytes differed between builds. The first difference was at offset 3,150 in the fixed driver and 3,106 in the timed one. The traces establish different instruction positions across drivers. They do not establish why the speedup differs.

The three Minis tried different ARM64 changes in parallel. Each row is an exploratory comparison with the parent on one machine. We kept the store changes tested on Mini E, extended the immediate comparisons to overflow storage, and retested the release on all three.

| ARM64 trial | Mini | Pairs | Fixed CPU time | Retired instructions |
|---|---|---:|---:|---:|
| Direct null store | D | 16 | −1.108% (−1.659 to −0.534) | −0.751% |
| Immediate comparisons and deferred extension | E | 16 | −0.176% (−0.427 to +0.137) | −1.119% |
| Combined header check | F | 16 | −0.392% (−3.017 to +2.203) | −0.775% |
| Compare packed fields directly | D | 20 | −0.454% (−3.509 to +4.352) | −0.681% |
| Move owner checks and fuel load out of the loop | E | 20 | +0.317% (+0.099 to +0.611) | +0.191% |
| Packed comparisons and moved checks | F | 20 | −2.315% (−8.172 to +1.586) | −0.615% |
| Store changes and packed comparisons | D | 24 | +1.915% (−2.773 to +8.453) | −2.651% |
| Null store, immediate comparisons and integer tag mask | E | 24 | −1.323% (−1.612 to −0.956) | −2.010% |
| Null store and packed comparisons | F | 24 | −0.925% (−4.774 to +0.523) | −1.474% |

### Richards under the V8-v7 timer

For this separate test, we restricted the list of suites to Richards immediately before `RunSuites`. The benchmark body, warmup and scoring stayed intact. Each round launched the previous Ibex, new Ibex, Bun and Node in fresh processes. Every four rounds each executable appeared once in each position. The score columns are medians. Changes are medians of paired ratios, so their signs can differ from comparing the two independent medians on shared hosts.

| Host | Rounds | Previous | New | Bun | Node | New vs previous | New vs Bun | New vs Node | Wins over both |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| M6 | 24 | 11791 | 11671 | 92359 | 78051 | +1.659% (+0.650 to +2.713) | −87.323% (−87.684 to −87.132) | −85.108% (−85.655 to −84.796) | 0 |
| Ryzen | 16 | 46058.5 | 46316 | 47096.5 | 38233.5 | +0.489% (−0.341 to +0.992) | −3.259% (−5.747 to −0.423) | +20.793% (+19.831 to +23.666) | 4 |

The isolated score improved in the paired M6 runs. The Ryzen interval includes no change. Separate traces on Mini D and Ryzen show what the JIT compiled and how often the code returned to the interpreter through a deoptimization exit. The timer lets the amount of work vary. Only the fixed driver guarantees the same amount of work.

| Trace | Functions compiled, previous / new | Deoptimizations, previous / new |
|---|---:|---:|
| M6 D, fixed | 17 / 17 | 1 / 1 |
| M6 D, timed | 18 / 18 | 23 / 23 |
| Ryzen, fixed | 17 / 17 | 1489 / 1489 |
| Ryzen, timed | 18 / 18 | 18199 / 17556 |

Release tests covered changes to the next link, signed integer boundaries, alternating references and nulls, frozen receivers and setters. The affected tests also passed with GC stress enabled. The JIT-free VM tests on M6 used `web-apis` and `host-time-zone`.

The `linkedFieldReads` entry in [the results file](results-js-engines-m6-jit.json) includes the raw rounds, checksums, machine counters, control settings and isolated runs.

### Results against Bun 1.5.0 and Node 26.15.1

Each machine ran three rotations of the classic V8-v7 script and used 48 samples per bundled workload and 36 per additional application. The M6 columns use medians over nine scores per engine and three host estimates per application. Ten apps use integer millisecond timers. Small differences can change the win count on another run. On M6, Ibex led both peers on 2/8 V8-v7 scores, 1/13 in-app timings and 11/13 whole-process timings. On Ryzen it led on 5/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. Counts use strict comparisons and exclude the overall score.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 11650 | **100625** | 73841 | **45762** | 45342 | 38599 |
| DeltaBlue | 14857 | 142669 | **183464** | **97108** | 65873 | 92446 |
| Crypto | 41318 | **127996** | 98385 | **59450** | 53556 | 47962 |
| RayTrace | 39145 | **315901** | 232135 | 76811 | **108926** | 104042 |
| EarleyBoyer | 28698 | 156768 | **196923** | 55653 | 72222 | **73734** |
| RegExp | **46005** | 34128 | 27548 | 18147 | **18201** | 10455 |
| Splay | 44706 | **52161** | 48471 | **45602** | 25759 | 17635 |
| NavierStokes | **112042** | 67455 | 84588 | **69164** | 42950 | 48182 |
| Score | 32654 | **106854** | 91240 | **52902** | 47536 | 42922 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 6 | **4** | 9 | **8.4586** | 12.6169 | 29.171 |
| react-dom-ssr | 15 | **9** | 12 | **19.1055** | 20.331 | 35.7566 |
| edge-api-hono | 3 | 3 | 3 | **4.8505** | 10.766 | 22.6251 |
| graphql-engine | 20 | 14 | 14 | **24.6136** | 26.3669 | 39.4039 |
| search-etl-minisearch | 17 | **14** | 19 | **19.0857** | 22.1692 | 39.772 |
| css-linter-postcss | 13 | 8 | 8 | **16.2402** | 16.9145 | 30.4546 |
| prettier-format-js | 55 | 33 | **30.5** | 61.3541 | **49.7266** | 60.1785 |
| async-sse-pipeline | 3 | **2** | 3 | **4.9566** | 10.2391 | 23.7383 |
| protocols-msgpack-xml-csv | 26 | **13** | 16 | 29.3766 | **23.6181** | 38.4889 |
| spatial-delaunay-rbush | 15 | **9** | 11 | **16.7525** | 17.0569 | 31.2968 |
| exact3-shop-page | **0.156** | 0.162 | 0.235 | **4.25** | 13.001 | 23.416 |
| server-access-log | 0.333 | **0.327** | 0.541 | **6.681** | 17.181 | 27.351 |
| server-position-feed | 0.542 | **0.377** | 0.668 | **8.667** | 17.406 | 28.902 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 30 | **19.7092** | 36.0733 | 61.665 |
| react-dom-ssr | 44 | **31** | 40 | **55.3217** | 63.8131 | 81.9112 |
| edge-api-hono | 11 | **10** | 14 | **18.2253** | 31.5536 | 45.8032 |
| graphql-engine | 47 | 47 | 50.5 | **61.4055** | 86.3552 | 102.4776 |
| search-etl-minisearch | 44 | **42** | 56 | **51.5894** | 67.5416 | 94.3644 |
| css-linter-postcss | 31 | **22** | 31 | **38.5843** | 47.0208 | 66.9948 |
| prettier-format-js | 121 | 103.5 | **98** | **138.6936** | 149.6674 | 157.1488 |
| async-sse-pipeline | 8 | **6** | 10 | **15.3804** | 28.4718 | 45.5174 |
| protocols-msgpack-xml-csv | 54 | **40** | 58 | **63.885** | 68.836 | 96.2806 |
| spatial-delaunay-rbush | 27 | **21.5** | 35 | **33.5474** | 43.9973 | 67.6619 |
| exact3-shop-page | 0.455 | **0.441** | 0.738 | **9.408** | 26.209 | 40.171 |
| server-access-log | **1.06** | 1.192 | 1.975 | **18.571** | 35.046 | 59.885 |
| server-position-feed | 1.444 | **0.994** | 1.727 | **23.096** | 33.13 | 54.44 |

## Numeric filters and single-argument array push

The server position feed used **3.70% less in-app time** in the macOS ARM64 JIT build. In 792 pairs, the median in-app time fell from 0.547 to 0.527 ms. All three Minis improved. The isolated V8-v7 NavierStokes score fell 0.84%. The Linux x86-64 binary was byte-for-byte identical to the parent after we removed experimental changes that slowed other workloads.

The feed filters 1,024 vehicles and builds, serializes and samples twelve responses per call. Separate timers showed that building the responses accounted for most of the gap with Bun. The new build reduced construction time by 7.42% on M6. The change in serialization time was inconclusive.

The C interpreter in the macOS ARM64 JIT build can now continue from a present object in an array into a short sequence of numeric tests. It checks each live own field and publishes each result before looking ahead. If it encounters a getter or conversion, execution resumes at that instruction. Backedges keep the original fuel and loop entry checks. See [LLP 0001 §3.4](../llp/0001-ibex3-vm-architecture.rfc.md).

For a one-argument method call that resolves to native `Array.prototype.push`, the same build dispatches directly to the existing guarded helper. The caller retains the evaluated callee, receiver and argument for a miss and calls the Rust implementation once. See [LLP 0007.019 §2.5](../llp/0007.019-wave17-apply-super-assign-hofs-builtins.rfc.md).

### Timings against the parent

We built [e7629351](https://github.com/expo/ibex/commit/e762935143bdc71281dfd0ce3265ac1f8479eaec) and the new version with Rust 1.99.1 in release mode. The fixed-work and application pairs used `--jit`, identical precompiled bytecode, matching output and equal fuel. The position feed used 175,790 fuel per process. Each host ran one warmup, then alternated process order within each pair of rounds from a random start. We shuffled workloads each round. Changes are median paired percentages with individual 95% intervals from 4,000 bootstrap resamples of rounds. Negative times favor the change. The machines were shared.

| Position feed | Pairs | In-app time | Process CPU | Elapsed time | Retired instructions |
|---|---:|---:|---:|---:|---:|
| M6 D | 264 | −3.622% (−4.380 to −2.466) | −3.212% (−4.580 to −2.031) | −2.107% (−4.172 to −1.168) | −2.765% |
| M6 E | 264 | −3.817% (−4.026 to −3.598) | −2.834% (−3.111 to −2.614) | −2.503% (−2.833 to −2.255) | −2.867% |
| M6 F | 264 | −3.574% (−3.838 to −3.063) | −2.480% (−2.998 to −1.623) | −2.162% (−2.873 to −1.339) | −2.550% |
| M6 pooled | 792 | −3.696% (−3.878 to −3.548) | −2.828% (−3.040 to −2.548) | −2.389% (−2.773 to −2.100) |  |
| Ryzen, identical binaries | 264 | −0.031% (−0.181 to +0.251) | +0.290% (−0.801 to +0.931) | +0.361% (−0.720 to +0.959) |  |

Each machine ran 240 pairs of the position feed alone, 24 pairs of all 13 applications and six pairs of the eight fixed V8-v7 workloads. The instruction counts compare medians of three additional runs per build on each Mac. We summed CPU times within each round before forming ratios for the groups below.

| Total CPU time | Three M6 Minis | Ryzen, identical binaries |
|---|---:|---:|
| Eight fixed workloads | +0.230% (−2.808 to +1.353) | +0.136% (−0.112 to +0.450) |
| Thirteen applications | −0.494% (−0.977 to +0.357) | −0.480% (−0.761 to +0.016) |

The first M6 comparison had two apparent slowdowns. We separately repeated those two tests with the same binaries.

| CPU time on M6 | Initial change | Repeat pairs | Repeat change |
|---|---:|---:|---:|
| async-sse-pipeline | +2.887% (+0.401 to +5.597) | 1080 | +0.406% (+0.064 to +0.780) |
| fixed-navier-stokes | +1.145% (+0.181 to +4.097) | 336 | +0.711% (+0.535 to +0.911) |

### Time spent building the responses

In a separate copy of the input we timed each phase within every poll. We used the original two warmups and eight timed calls, verified the original digest and divided the stage totals by eight. Each host rotated four engines over 48 rounds using the high-resolution Ibex or host timer. These diagnostic medians include timer overhead and stay separate from the peer tables.

| M6 phase, ms per call | Parent | New | Bun | Node | Paired Ibex time change |
|---|---:|---:|---:|---:|---:|
| Filter and build | 0.2812 | 0.2603 | 0.2307 | 0.1319 | −7.416% (−7.759 to −6.977) |
| Serialize | 0.2559 | 0.2549 | 0.2886 | 0.6129 | +0.178% (−0.438 to +0.572) |
| Sample output | 0.0067 | 0.0063 | 0.0378 | 0.0173 | −3.947% (−4.927 to −3.327) |

### Trials on the four machines

The exploratory trials below compare against the parent on the same host. In the third trial on each Mac, a missed direct native call went straight to the normal Rust builtin. We kept the version tested on Mini F. Copying two packed slots into a new object required more guards and gave no clear advantage over that version. On Ryzen, routing `push` directly cost 2.03% more total CPU in four rounds of the fixed workloads. We kept the existing Linux code.

| Trial | Host | Pairs | In-app time on the position feed |
|---|---|---:|---:|
| Numeric filters | D | 90 | −2.291% (−2.488 to −2.130) |
| Numeric filters and two-field copy | D | 126 | −3.682% (−3.919 to −3.262) |
| Direct push with a single fallback | D | 168 | −1.979% (−2.094 to −1.790) |
| Copy two fields | E | 90 | −0.697% (−1.007 to −0.483) |
| Direct push helper | E | 126 | −2.653% (−2.724 to −2.402) |
| Direct push, numeric filters and two-field copy | E | 168 | −4.399% (−5.791 to −2.904) |
| Continue into the next object literal | F | 90 | −0.063% (−0.316 to +0.265) |
| Inline an object append | F | 126 | −2.749% (−2.915 to −2.599) |
| Direct push and numeric filters | F | 168 | −3.979% (−5.276 to −3.412) |
| Array iteration and numeric literal reads | R | 90 | −0.307% (−0.536 to −0.047) |
| Array changes, numeric filters and two-field copy | R | 126 | −0.414% (−0.586 to −0.173) |
| Direct push with a single fallback | R | 168 | −0.689% (−1.036 to −0.558) |

A separate differential test checked push return values, growth, negative zero, frozen arrays, inherited setters, proxies, replacing the method while evaluating its argument, numeric coercion and throwing getters. The output matched Node and Bun on all four machines. Both Ibex builds used 7,632 fuel with the interpreter, JIT and GC stress. The VM regression test also runs with budgets of one, three and seventeen ticks and with unrestricted fuel.

### Checks with fresh copies of the executables

On each Mini we made five sets of executables. Each set had two copies of the parent and one copy of the proposed build with randomly assigned filenames of equal length. We verified their hashes, rotated process order and shuffled the workloads. The first column of changes compares CPU time with the mean of both parent copies in that round. The last column compares the two identical parent copies.

| Workload | Rounds | New vs parent | Parent vs identical copy |
|---|---:|---:|---:|
| async-sse-pipeline | 180 | −0.010% (−0.819 to +0.823) | +0.067% (−0.627 to +0.816) |
| fixed-navier-stokes | 135 | +0.852% (+0.619 to +1.104) | −0.477% (−0.705 to −0.048) |
| prettier-format-js | 180 | −0.701% (−0.903 to −0.407) | −0.061% (−0.329 to +0.131) |
| server-position-feed | 180 | −2.737% (−3.384 to −2.258) | +0.075% (−0.591 to +0.652) |
| spatial-delaunay-rbush | 180 | +0.059% (−0.222 to +0.424) | +0.156% (−0.314 to +0.480) |

The position feed improvement held up. The smaller async pipeline slowdown from the repeat did not persist across fresh copies. NavierStokes used 0.85% more CPU for fixed work, with a 0.48% difference even between the two identical controls. We also ran just NavierStokes using the classic V8-v7 timer. We set `BenchmarkSuite.suites = [NavierStokes]` before calling `RunSuites` in a separate copy of the script. Over 96 pairs, 32 per Mini, the median paired score change was −0.839% (−0.895 to −0.719). Higher scores are better. We kept the change because the feed gain held across machines and Ibex still led both peers on NavierStokes. We are [tracking the slowdown](../issues/20261219-recover-navierstokes-performance-on-macos-arm64.md).

### Rotating the engines on short applications

On shared machines, separate batches can see different loads. We repeated the three short applications with both builds, Bun and Node in rotating order. Each engine ran once in each position per block of four rounds. Each machine ran 48 rounds after one warmup process per engine and workload. Every process used the same two warmup calls, eight measured calls and expected output. Times are medians across processes. Paired percentages compare engines within each round and can differ from ratios of medians.

| Application, ms per call | Parent | New | Bun | Node | New vs parent | New vs Bun |
|---|---:|---:|---:|---:|---:|---:|
| M6 server-position-feed | 0.5761 | 0.5432 | 0.4878 | 0.7471 | −3.985% (−4.456 to −3.611) | +28.333% (+19.167 to +34.443) |
| M6 exact3-shop-page | 0.1588 | 0.1586 | 0.1859 | 0.303 | −0.139% (−0.758 to +0.757) | −3.097% (−9.731 to +1.077) |
| M6 server-access-log | 0.3433 | 0.3461 | 0.4055 | 0.698 | +0.754% (+0.135 to +0.982) | −1.255% (−8.951 to +0.743) |
| Ryzen server-position-feed | 1.4429 | 1.4456 | 1.0093 | 1.7559 | +0.218% (−0.299 to +0.967) | +43.544% (+42.269 to +44.817) |
| Ryzen exact3-shop-page | 0.4833 | 0.4789 | 0.4461 | 0.7456 | −1.552% (−6.941 to +6.304) | +8.191% (+3.770 to +11.813) |
| Ryzen server-access-log | 1.0552 | 1.0571 | 1.1902 | 1.9904 | +0.447% (−0.189 to +0.730) | −11.388% (−11.698 to −10.717) |

On M6, the standard run below put Ibex ahead on all three. With rotation, Bun led on the feed and the paired intervals for the shop and access log included a tie with Bun. The access log took 0.75% longer than the parent in this check. On Ryzen, Bun led on the feed and shop and Ibex led on the access log.

### Where Prettier spends time

We instrumented a separate copy of Prettier 3.10.3 with the same plugins, input of 32 functions and options. Each host rotated four engines for 24 rounds after a warmup. Every output matched all 17,270 bytes from the unmodified library on Node. The two Ibex runs used the same executable with and without `--jit`. These timings include the extra clock reads. Totals include setup, AST preprocessing and checking the output line count. Each column gives an independent median.

| Prettier, ms | Parse | Embedded languages | Build document | Lay out text | Total |
|---|---:|---:|---:|---:|---:|
| M6 Ibex JIT | 12.80 | 4.77 | 32.39 | 13.60 | 63.87 |
| M6 Ibex interpreter | 12.63 | 4.82 | 33.80 | 12.87 | 65.52 |
| M6 Bun | 7.86 | 3.41 | 15.95 | 7.09 | 37.50 |
| M6 Node | 8.40 | 2.66 | 15.68 | 7.50 | 36.91 |
| Ryzen Ibex JIT | 32.97 | 8.08 | 55.49 | 23.39 | 120.64 |
| Ryzen Ibex interpreter | 34.31 | 14.56 | 93.95 | 38.92 | 182.68 |
| Ryzen Bun | 21.92 | 12.03 | 46.19 | 18.74 | 102.46 |
| Ryzen Node | 23.32 | 9.89 | 41.91 | 20.93 | 99.34 |

Building the formatting document accounted for the largest time difference with both peers on both platforms. On M6 this stage took 32.39 ms in Ibex with JIT, 15.95 ms in Bun and 15.68 ms in Node.

The `arrayFiltersAndPush` entry in [the results file](results-js-engines-m6-jit.json) includes raw rounds, hashes, counter readings and controls.

### Results against Bun 1.5.0 and Node 26.15.1

Each machine ran three rotations of the classic V8-v7 script and used 48 samples per bundled workload and 36 per additional application. The M6 columns use medians over nine scores per engine and three host estimates per application. Ten apps use integer millisecond timers. Small differences can change the win count on another run. On M6, Ibex led both peers on 1/8 V8-v7 scores, 3/13 in-app timings and 11/13 whole-process timings. On Ryzen it led on 5/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. Counts use strict comparisons and exclude the overall score.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 11611 | **76775** | 69739 | **46034** | 45995 | 36989 |
| DeltaBlue | 12701 | 114556 | **189117** | **97471** | 68511 | 87659 |
| Crypto | 35503 | **98861** | 76446 | **59784** | 53470 | 48020 |
| RayTrace | 32264 | **264768** | 205569 | 75183 | **109592** | 104486 |
| EarleyBoyer | 27143 | 149174 | **151106** | 55673 | 70836 | **72919** |
| RegExp | 42088 | **42907** | 24688 | 17820 | **18074** | 10525 |
| Splay | 44779 | **61420** | 47428 | **44759** | 26059 | 17472 |
| NavierStokes | **105259** | 70568 | 71826 | **69006** | 42950 | 48230 |
| Score | 32540 | **99011** | 83450 | **52819** | 47559 | 42499 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 7 | **5** | 10.5 | **8.9886** | 14.0718 | 32.9112 |
| react-dom-ssr | 15 | **9.5** | 13 | **19.1338** | 20.3491 | 36.0957 |
| edge-api-hono | 3 | 3 | 3 | **5.1103** | 10.8596 | 23.504 |
| graphql-engine | 28 | 22 | 22 | **34.3025** | 38.8012 | 55.0877 |
| search-etl-minisearch | 21 | **19.5** | 27 | **24.4025** | 29.8407 | 52.5217 |
| css-linter-postcss | 16.5 | **9** | 11 | **20.2122** | 20.7418 | 37.2665 |
| prettier-format-js | 71.5 | 44.5 | **43.5** | 80.4098 | **63.9172** | 78.3442 |
| async-sse-pipeline | 4 | **3** | 4 | **7.5921** | 13.9222 | 31.4199 |
| protocols-msgpack-xml-csv | 32 | **18** | 21.5 | 37.0357 | **30.6716** | 49.4042 |
| spatial-delaunay-rbush | 20 | **13** | 17.5 | **23.8966** | 24.9483 | 45.1586 |
| exact3-shop-page | **0.201** | 0.212 | 0.319 | **6.297** | 14.94 | 31.562 |
| server-access-log | **0.362** | 0.49 | 0.878 | **10.135** | 21.264 | 41.615 |
| server-position-feed | **0.7** | 0.761 | 1.447 | **14.158** | 25.529 | 55.394 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 30 | **19.8432** | 36.1951 | 62.6844 |
| react-dom-ssr | 44 | **31.5** | 40 | **55.4207** | 64.3606 | 82.4941 |
| edge-api-hono | 11 | **10** | 14 | **18.4027** | 31.9881 | 45.1585 |
| graphql-engine | 47 | 47 | 51 | **61.3603** | 85.6936 | 102.5555 |
| search-etl-minisearch | 44 | **42** | 56 | **51.4508** | 67.7565 | 94.1329 |
| css-linter-postcss | 31 | **22** | 31 | **38.6181** | 47.4178 | 68.1017 |
| prettier-format-js | 120 | 102 | **98** | **138.5474** | 148.7094 | 158.1494 |
| async-sse-pipeline | 8 | **6** | 9 | **15.5931** | 28.7378 | 45.0496 |
| protocols-msgpack-xml-csv | 54 | **39.5** | 57 | **64.0874** | 68.4025 | 94.8091 |
| spatial-delaunay-rbush | 27 | **22** | 34 | **33.5503** | 44.2751 | 67.736 |
| exact3-shop-page | 0.451 | **0.444** | 0.745 | **10.15** | 25.762 | 41.521 |
| server-access-log | **1.06** | 1.188 | 1.989 | **18.59** | 34.807 | 59.254 |
| server-position-feed | 1.444 | **0.989** | 1.711 | **23.167** | 32.571 | 54.037 |

## String literals and RegExp construction

The JIT builds for macOS ARM64 and Linux x86-64 now skip interpreter dispatches when JavaScript immediately reads a property on a string literal or a newly constructed regular expression. The fixed RegExp workload used **2.70% less CPU on M6** and **3.28% less on Ryzen**. In a separate M6 control, in-app time fell 2.31% on the access log and rose 1.13% on the Exact shop. The initial comparison of total CPU time across all 13 apps and across all eight fixed workloads was inconclusive on each platform.

After a cached string load, the interpreter can follow a short named property read on that string through the existing prototype cache. A second cached string load can supply a flag string for a regular expression. The existing constructor helper allocates a fresh object. The next property read can use its default prototype. A missing literal, stale cache or getter resumes normal execution at that instruction. See [LLP 0001 §3.4](../llp/0001-ibex3-vm-architecture.rfc.md).

### RegExp at fixed work

We compared release builds against [d1ebb73a](https://github.com/expo/ibex/commit/d1ebb73a55964a6ebe168be059ea29e5805b4948) on three shared M6 Minis and one Ryzen 5 3600. All hosts used Rust 1.99.1 and `--jit`. Each process used the same precompiled input as its partner and we checked output and fuel, including 356,668,085 fuel on fixed RegExp. We warmed up each build, shuffled workloads each round and alternated process order within each pair of rounds from a random start. All three Macs produced identical executables.

We ran 96 pairs of RegExp alone and six as part of the full fixed suite on each machine. Changes are median paired percentages with individual 95% intervals from 4,000 bootstrap resamples of rounds. Negative time changes favor the new build. The counts compare median instructions retired across three additional processes per build on each Mac.

| Machine | Pairs | Parent CPU, ms | New CPU, ms | CPU change | Elapsed time change | Instructions |
|---|---:|---:|---:|---:|---:|---:|
| M6 D | 102 | 86.177 | 83.778 | −2.714% (−2.846 to −2.500) | −2.641% (−2.904 to −2.496) | −1.981% |
| M6 E | 102 | 87.137 | 84.800 | −2.793% (−2.901 to −2.655) | −2.758% (−2.899 to −2.647) | −2.024% |
| M6 F | 102 | 116.490 | 113.880 | −2.397% (−3.418 to −1.417) | −2.583% (−3.451 to −1.576) | −2.016% |
| M6 pooled | 306 | 87.236 | 84.892 | −2.701% (−2.817 to −2.579) | −2.696% (−2.833 to −2.556) |  |
| Ryzen | 102 | 260.036 | 251.512 | −3.283% (−3.398 to −3.151) | −3.266% (−3.427 to −3.143) |  |

### Isolated V8-v7 RegExp scores

For this separate test we kept only RegExp in the suite list just before calling `RunSuites`. The program and timer were unchanged. Each host rotated four engines in 16 rounds after a warmup, with each engine appearing once per position in every block of four rounds. Scores are medians, higher is better. The paired comparisons use the new score divided by the parent or Bun score in the same round.

| Machine | Parent | New | Bun | Node | Change vs parent | New vs Bun |
|---|---:|---:|---:|---:|---:|---:|
| M6 D | 47029 | 49487 | 44525 | 25547.5 | +3.527% (+0.781 to +11.702) | +12.604% (+7.950 to +18.756) |
| M6 E | 51308 | 52108 | 46414 | 24824 | +2.740% (−4.177 to +4.583) | +12.933% (+9.627 to +17.119) |
| M6 F | 50716 | 49396 | 42862 | 25171.5 | +5.176% (−0.138 to +7.658) | +13.727% (+10.956 to +21.193) |
| M6 pooled | 48983.5 | 50104 | 44525 | 25209 | +3.710% (+2.329 to +5.527) | +12.933% (+11.754 to +14.428) |
| Ryzen | 17655 | 18419 | 18947 | 10067 | +4.288% (+4.020 to +4.638) | −2.633% (−3.187 to −1.662) |

The new build outscored the parent by 3.71% in the paired M6 runs and 4.29% on Ryzen. On M6 it also beat both peers. On Ryzen it beat Node but trailed Bun by 2.63% in isolation, even though it beat both in the full suite below. The Ryzen comparison with Bun depends on how the workload runs.

### Checks for application regressions

We ran all 13 applications for 24 pairs per host. We repeated them with fresh copies of the parent, the selected build and one alternative, with equal length executable names. We rotated the three builds in random blocks for 75 rounds per Mac and 45 on Ryzen. We also ran 24 such rounds of fixed RegExp per machine. The alternative on M6 omitted the RegExp lookup. On Ryzen it combined paired loads with only the string lookup. The table shows changes in process CPU time against the parent. Totals sum all times within each round before forming ratios. Individual intervals do not account for the number of comparisons.

| Machine and workload | First run | Repeat | Alternative in repeat |
|---|---:|---:|---:|
| M6, fixed RegExp | −2.704% (−2.995 to −2.158) | −2.816% (−2.937 to −2.633) | −2.939% (−3.103 to −2.801) |
| M6, all 13 apps | +0.171% (−0.009 to +0.296) | +0.113% (+0.029 to +0.203) | +0.073% (−0.027 to +0.179) |
| M6, css-linter-postcss | +0.714% (+0.291 to +0.973) | +0.639% (+0.379 to +0.874) | +0.264% (+0.066 to +0.600) |
| M6, edge-api-hono | +0.780% (+0.238 to +1.248) | +0.345% (−0.083 to +0.729) | +0.279% (−0.018 to +0.796) |
| M6, exact3-shop-page | +1.037% (−0.343 to +1.942) | +0.689% (+0.067 to +1.421) | +0.735% (+0.034 to +1.534) |
| M6, protocols-msgpack-xml-csv | −0.014% (−0.276 to +0.158) | +0.419% (+0.162 to +0.644) | +0.531% (+0.379 to +0.735) |
| M6, react-dom-ssr | +0.620% (+0.260 to +0.884) | +0.535% (+0.305 to +0.749) | +0.042% (−0.108 to +0.179) |
| M6, react-tsx-native | +0.263% (−0.084 to +0.836) | +0.483% (+0.185 to +0.717) | +0.323% (−0.075 to +0.669) |
| M6, search-etl-minisearch | −0.277% (−0.421 to −0.024) | −0.245% (−0.391 to −0.026) | −0.374% (−0.598 to −0.245) |
| M6, server-access-log | −1.050% (−1.683 to −0.577) | −1.367% (−1.762 to −0.972) | −1.565% (−1.937 to −1.263) |
| Ryzen, fixed RegExp | −3.102% (−4.275 to −2.807) | −2.693% (−3.092 to −2.267) | −3.432% (−3.609 to −2.738) |
| Ryzen, all 13 apps | −0.258% (−0.723 to +0.208) | +0.227% (+0.021 to +0.326) | +0.403% (+0.167 to +0.649) |
| Ryzen, async-sse-pipeline | −2.324% (−6.537 to +1.565) | +3.685% (+0.984 to +5.661) | +2.437% (+1.489 to +5.748) |
| Ryzen, exact3-shop-page | −4.403% (−16.712 to −0.076) | +2.860% (+0.064 to +7.748) | +1.017% (−5.811 to +3.009) |
| Ryzen, prettier-format-js | +0.724% (+0.244 to +1.227) | −0.383% (−0.737 to −0.186) | −0.147% (−0.522 to +0.023) |
| Ryzen, server-access-log | −4.404% (−7.202 to +1.784) | +1.318% (−1.862 to +1.898) | −1.805% (−3.094 to −1.318) |
| Ryzen, server-position-feed | −0.927% (−3.444 to +1.471) | −0.213% (−1.408 to +2.177) | +0.799% (−1.134 to +2.806) |

On M6 the 225 repeat rounds showed a small 0.113% increase in total CPU time. The interval for total elapsed time included zero. Both variants slowed the Exact shop in-app and sped up the access log. The selected build had the best total for the eight fixed workloads in the final Mac trials. See the [open P0](../issues/20261219-recover-application-time-after-cached-string.md) for the application costs.

The 45 Ryzen repeat rounds showed a 0.227% increase in total CPU. Prettier and Exact shop CPU changes reversed direction. In-app time increased 7.34% on the shop and 0.76% on the position feed and fell 1.00% on the access log. The alternative had a larger fixed RegExp gain and a larger total application cost.

We followed up on five applications and fixed RegExp with two copies of each build on the Macs. Every copy ran once per round and once per position in each block of four rounds. We compared the sum of the two new times against the sum of the two parent times in each round. The last two columns compare the second copy of each executable to its identical first copy. There were 300 application rounds and 72 fixed RegExp rounds across the three hosts.

| M6, metric | New vs parent | Parent copies | New copies |
|---|---:|---:|---:|
| fixed-regexp, CPU | −2.832% (−2.944 to −2.687) | +0.069% (−0.123 to +0.214) | +0.049% (−0.153 to +0.280) |
| css-linter-postcss, CPU | +0.601% (+0.492 to +0.687) | −0.089% (−0.296 to +0.095) | −0.095% (−0.240 to +0.135) |
| exact3-shop-page, CPU | +0.571% (+0.260 to +0.807) | −0.264% (−0.571 to +0.108) | +0.103% (−0.190 to +0.353) |
| react-dom-ssr, CPU | +0.542% (+0.471 to +0.623) | +0.043% (−0.076 to +0.187) | +0.030% (−0.098 to +0.119) |
| server-access-log, CPU | −1.383% (−1.525 to −1.247) | +0.129% (−0.088 to +0.309) | +0.020% (−0.197 to +0.177) |
| server-position-feed, CPU | −0.105% (−0.210 to +0.015) | +0.023% (−0.099 to +0.155) | −0.062% (−0.222 to +0.138) |
| exact3-shop-page, in-app | +1.132% (+0.796 to +1.389) | −0.157% (−0.516 to +0.069) | +0.038% (−0.237 to +0.343) |
| server-access-log, in-app | −2.311% (−2.383 to −2.175) | +0.007% (−0.148 to +0.152) | −0.015% (−0.198 to +0.126) |
| server-position-feed, in-app | −0.078% (−0.160 to −0.027) | −0.021% (−0.170 to +0.087) | +0.066% (−0.095 to +0.170) |

On Ryzen we used the same design with 80 rounds per application and 12 on fixed RegExp. We included SSE and Prettier in place of PostCSS and React.

| Ryzen, metric | New vs parent | Parent copies | New copies |
|---|---:|---:|---:|
| fixed-regexp, CPU | −3.102% (−3.257 to −2.801) | +0.488% (+0.088 to +1.111) | +0.044% (−0.754 to +0.463) |
| async-sse-pipeline, CPU | +0.108% (−2.227 to +3.445) | −0.811% (−2.735 to +0.801) | +1.033% (−1.130 to +2.455) |
| exact3-shop-page, CPU | +2.696% (−0.407 to +4.631) | −0.273% (−1.826 to +3.560) | +0.750% (−1.685 to +2.232) |
| prettier-format-js, CPU | +0.367% (+0.128 to +0.482) | −0.729% (−0.958 to −0.448) | +0.080% (−0.267 to +0.239) |
| server-access-log, CPU | −1.559% (−2.649 to −0.873) | +1.142% (−0.718 to +2.969) | −0.549% (−2.146 to +0.614) |
| server-position-feed, CPU | +0.221% (−1.236 to +2.191) | +1.952% (+0.394 to +3.860) | −0.169% (−1.499 to +1.242) |
| exact3-shop-page, in-app | +3.885% (+1.020 to +6.306) | +0.271% (−1.255 to +3.411) | +1.650% (−1.777 to +3.729) |
| server-access-log, in-app | −2.334% (−2.791 to −2.260) | +1.328% (+1.051 to +1.648) | −0.189% (−0.381 to +0.269) |
| server-position-feed, in-app | +0.835% (+0.624 to +1.026) | +0.017% (−0.489 to +0.388) | −0.088% (−0.373 to +0.172) |

On the Macs every comparison of identical executables in the table included zero. On Ryzen several differed, including Prettier CPU and in-app time on the access log. Treat their changes cautiously. The Ryzen shop took 3.89% longer in-app and the position feed took 0.84% longer. The in-app controls for those two workloads included zero.

These controls cannot distinguish changes in code layout from changes in the work performed. The desktop builds here use `--jit`. [Exact on Android and iOS](jitless-arm-mobile.md) uses the interpreter without this change.

### Candidate comparisons

We ran these experiments separately from the release comparisons. Each row gives the paired CPU change on fixed RegExp, except for the first trial on F, which used fixed DeltaBlue. The initial scan trial tried to avoid constructing a temporary RegExp in a loop when the receiver and call result could never escape. It increased CPU time on Ryzen. The selected implementation uses the normal constructor and preserves the identity of every object.

| Host | Experiment | Pairs | CPU change |
|---|---|---:|---:|
| D | Scan discarded calls on a temporary RegExp | 60 | −0.729% (−0.870 to −0.536) |
| D | Scan, string lookup and paired loads | 56 | −2.773% (−2.951 to −2.558) |
| D | String lookup and paired loads without RegExp lookup | 56 | −3.096% (−3.247 to −2.843) |
| E | Load two strings and try the constructor | 64 | −1.146% (−1.305 to −0.999) |
| E | Paired loads, construction and RegExp lookup | 56 | −2.410% (−2.568 to −2.262) |
| E | Both lookups in a separate helper | 56 | −1.799% (−1.914 to −1.679) |
| F | Combine equality and a branch on DeltaBlue | 14 | +4.184% (+3.954 to +4.388) |
| F | String lookup and the next literal | 56 | −1.532% (−1.719 to −1.365) |
| F | Both lookups in an inline helper | 56 | −2.785% (−2.968 to −2.650) |
| R | Scan discarded calls on a temporary RegExp | 60 | +0.486% (+0.284 to +0.653) |
| R | Paired loads and string lookup | 56 | −4.745% (−4.875 to −4.597) |

Each final Mac trial ran on a separate host with 12 application rounds and four rounds of all eight fixed workloads. We then tested the inline helper from F on all four machines.

A separate JavaScript check covered fresh object identity, `lastIndex`, changes to String and RegExp methods, throwing getters, an absent property that becomes a getter and Unicode matching. Both builds agreed with Node and Bun. Ibex consumed 700 fuel with the interpreter, JIT and JIT under GC stress on every machine. The VM test repeats the prototype mutations with one, three and seventeen ticks per slice and with unrestricted fuel.

### Where DeltaBlue falls back to the interpreter

The stock binaries compiled ten functions on M6 and 36 on Ryzen in the fixed run. To count interpreter dispatches we instrumented `NEXT_AT` in separate builds and grouped visits by function and bytecode offset. We omitted sites visited five times or fewer. Minis D and E each recorded 207,571,419 dispatches. Ryzen recorded 3,044,365. The four functions below accounted for 53.6% of the Mac count. The counts exclude work in generated code and helpers. A dispatch count alone cannot establish the time spent there.

| Function index | M6 dispatches per host | Ryzen dispatches |
|---|---:|---:|
| 85 | 33,969,601 | 23,906 |
| 58 | 33,079,202 | 18,993 |
| 73 | 25,250,325 | 683 |
| 39 | 18,931,201 | 31,592 |

We then selected one of these four functions at a time with `IBEX_JIT_ONLY_FN`. That setting bypasses normal admission checks and excludes the other functions. All four compiled on every Mac, with a second compilation after dropping a specialization. For function 85 the request to enter generated code at loop offset 20 still returned `NotWorthCompiling`. On Ryzen all four compiled, two of them twice. Each run spent 312,885,625 fuel. Compiling a function on request does not establish that enabling it by default would save time.

The `literalPropertyDispatch` entry in [the results file](results-js-engines-m6-jit.json) records the inputs, engine hashes, paired timings, counters and controls.

### Results against Bun 1.5.0 and Node 26.15.1

Each machine ran three rotations of the classic V8-v7 script and used 48 samples per bundled workload and 36 per additional application. The M6 columns use medians over nine scores per engine and three host estimates per application. Ten apps use integer millisecond timers. Small differences can change the win count on another run. On M6, Ibex led both peers on 2/8 V8-v7 scores, 2/13 in-app timings and 11/13 whole-process timings. On Ryzen it led on 6/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. Counts use strict comparisons and exclude the overall score.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 11268 | **101716** | 89540 | **46563** | 46136 | 37364 |
| DeltaBlue | 13660 | 141122 | **224550** | **97431** | 66991 | 85841 |
| Crypto | 41308 | **165522** | 112310 | **59851** | 53094 | 47861 |
| RayTrace | 35371 | **316567** | 220665 | 76145 | **110406** | 104856 |
| EarleyBoyer | 27943 | 147623 | **163983** | 53530 | **72744** | 71922 |
| RegExp | **53930** | 42725 | 25275 | **18529** | 17564 | 10313 |
| Splay | 49359 | **63278** | 37915 | **45211** | 25784 | 43492 |
| NavierStokes | **109668** | 65527 | 75832 | **68641** | 42950 | 48230 |
| Score | 33323 | **107968** | 89361 | **53164** | 47385 | 47308 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 8 | **6** | 11 | **10.7901** | 14.8842 | 35.3935 |
| react-dom-ssr | 15 | **10** | 13 | **19.2972** | 20.8641 | 36.4619 |
| edge-api-hono | 3 | 3 | 3 | **4.8957** | 10.6704 | 23.0524 |
| graphql-engine | 20 | 14 | 14 | **24.8689** | 26.9223 | 39.7809 |
| search-etl-minisearch | 18 | **15** | 21.5 | **20.4516** | 23.6738 | 45.8933 |
| css-linter-postcss | 13 | 8 | 8 | **16.0214** | 16.6745 | 30.5182 |
| prettier-format-js | 65 | 38 | **33.5** | 73.0026 | **55.7989** | 67.4354 |
| async-sse-pipeline | 3.5 | **2** | 3 | **6.7274** | 11.7654 | 27.4067 |
| protocols-msgpack-xml-csv | 25 | **13** | 15.5 | 28.9452 | **22.9231** | 38.1169 |
| spatial-delaunay-rbush | 15 | **10** | 12 | **17.0618** | 17.5608 | 32.5485 |
| exact3-shop-page | **0.16** | 0.167 | 0.256 | **4.582** | 12.137 | 24.374 |
| server-access-log | **0.341** | 0.365 | 0.616 | **7.327** | 18.695 | 30.512 |
| server-position-feed | 0.555 | **0.46** | 0.765 | **9.603** | 21.027 | 33.553 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 30 | **20.0637** | 35.6995 | 62.5626 |
| react-dom-ssr | 44 | **30.5** | 40 | **55.8147** | 63.3936 | 82.2019 |
| edge-api-hono | 11 | **10** | 13.5 | **18.0726** | 31.4281 | 45.3325 |
| graphql-engine | 47 | 47 | 51 | **61.3794** | 85.6092 | 102.7403 |
| search-etl-minisearch | 45 | **42** | 57 | **52.1165** | 66.8144 | 94.1284 |
| css-linter-postcss | 31 | **22** | 31 | **38.5201** | 47.2656 | 67.6802 |
| prettier-format-js | 122 | 102 | **99** | **139.8649** | 148.0809 | 157.2098 |
| async-sse-pipeline | 8 | **6** | 9 | **14.9676** | 28.3065 | 44.9252 |
| protocols-msgpack-xml-csv | 54 | **40** | 57 | **64.2779** | 68.4946 | 95.2406 |
| spatial-delaunay-rbush | 27 | **22** | 34 | **33.4043** | 44.17 | 67.0425 |
| exact3-shop-page | 0.461 | **0.441** | 0.744 | **9.778** | 25.968 | 41 |
| server-access-log | **1.053** | 1.185 | 2.036 | **18.63** | 35.139 | 59.99 |
| server-position-feed | 1.453 | **1.008** | 1.703 | **23.074** | 33.212 | 53.652 |

## Rebuilding nested records

The JIT can now compile a traversal that rebuilds a record with another record in its head. One live `instanceof` can select the extra construction in a function without exception handlers. The existing limit of four to eight calls and constructions still applies, as do the field checks and the 256-byte limit. See [LLP 0032.002 §2.4](../llp/0032.002-mixed-tier-call-contract-and-inline-pics.rfc.md).

### Fixed EarleyBoyer work

We built [d5ea7ac8](https://github.com/expo/ibex/commit/d5ea7ac8deae51170898e509188122e2d55033cb) and the new revision with Rust 1.99.1 on three shared M6 Minis and a Ryzen 5 3600. All runs used `--jit`. The three Macs produced identical executables for each build. In each round we ran the parent, the new binary and the new binary with `IBEX_JIT_NO_NESTED_RECORD=1`. The last comparison isolates the admission rule within one executable. Each process used the same bytecode with matching output and exactly 126,839,197 fuel. We warmed up each configuration once and rotated the order within each randomly ordered block of three rounds.

Times are median process CPU milliseconds. Changes compare each pair in the same round. Parentheses give individual 95% intervals from 4,000 bootstrap medians of the ratios. Negative time changes favor the new build. The pooled result gives each Mac the same number of rounds. Mini E had more competing work and wider intervals.

| Machine | Rounds | Parent | New | Disabled | CPU vs parent | CPU vs disabled | Elapsed vs disabled |
|---|---:|---:|---:|---:|---:|---:|---:|
| M6 D | 21 | 916.274 | 914.025 | 916.301 | −0.298% (−0.460 to −0.211) | −0.233% (−0.369 to −0.160) | −0.243% (−0.363 to −0.190) |
| M6 E | 21 | 1407.080 | 1393.892 | 1402.918 | −1.096% (−3.000 to +1.432) | −0.890% (−1.741 to +1.607) | −0.820% (−1.984 to +1.606) |
| M6 F | 21 | 917.153 | 915.274 | 918.086 | −0.237% (−0.322 to −0.129) | −0.316% (−0.465 to −0.161) | −0.314% (−0.482 to −0.183) |
| M6 pooled | 63 | 919.054 | 916.005 | 918.295 | −0.282% (−0.355 to −0.183) | −0.297% (−0.407 to −0.221) | −0.295% (−0.398 to −0.203) |
| Ryzen | 42 | 373.258 | 365.926 | 373.874 | −1.902% (−2.172 to −1.769) | −2.227% (−2.444 to −2.038) | −2.235% (−2.426 to −2.038) |

Compared with disabling the rule, the new build used **0.30% less CPU on M6** and **2.23% less on Ryzen**. The JIT compiled one more function on each host, `translate_args_nboyer` (function 378 in this input). The Mac compiled 18 functions and Ryzen compiled 28. Each configuration reserved 327,680 code bytes.

### Isolated EarleyBoyer scores

For this comparison we filtered the suite list to EarleyBoyer immediately before `RunSuites` in the classic V8-v7 script. Each host ran one warmup and 12 rounds of all four engines, with each engine appearing once per position in every block of four rounds. Scores are medians. Higher scores are better. Changes are median paired score ratios expressed as percentages.

| Machine | Parent | New | Bun | Node | Change vs parent |
|---|---:|---:|---:|---:|---:|
| M6 D | 32902 | 32903 | 183136 | 210627 | +0.055% (−0.165 to +0.155) |
| M6 E | 32651.5 | 32649.5 | 181159.5 | 211595 | −0.040% (−0.106 to +0.109) |
| M6 F | 32795 | 32797 | 182084.5 | 213358.5 | −0.035% (−0.389 to +0.030) |
| M6 pooled | 32791 | 32797 | 182148 | 211226 | −0.032% (−0.098 to +0.058) |
| Ryzen | 56070.5 | 56659 | 73100.5 | 72389.5 | +1.196% (+0.075 to +2.013) |

On M6 the interval for the isolated score includes zero. On Ryzen the score rose 1.20% against the parent. Ibex still trails both engines on both platforms.

The isolated scores and fixed-work times answer different questions. Fixed work holds the iteration count constant. The V8-v7 harness instead chooses an iteration count based on the timer. The full script also runs the other suites.

### Nested records and application performance

We ran six pairs per fixed V8 workload and 36 pairs per application per host. A second run used three fresh executable copies with equal length names and environment variables. One was the parent and two were copies of the new binary, one with the new rule disabled. Each block of three rounds started in a random order and rotated through all positions. There were 54 rounds per Mac and 30 on Ryzen. Every process checked output and fuel. Totals sum all times within each round before forming ratios. The intervals cover each comparison separately.

| Machine and metric | First vs parent | Repeat vs parent | Repeat vs disabled |
|---|---:|---:|---:|
| M6, all apps, CPU | +0.107% (+0.044 to +0.164) | +0.010% (−0.018 to +0.042) | +0.051% (+0.004 to +0.102) |
| M6, all apps, elapsed | +0.091% (−0.024 to +0.220) | +0.013% (−0.032 to +0.082) | +0.039% (−0.017 to +0.131) |
| M6, all apps, in-app | +0.005% (−0.002 to +0.605) | −0.000% (−0.002 to +0.007) | +0.000% (−0.003 to +0.004) |
| M6, shop, in-app | −0.687% (−1.287 to −0.346) | −0.563% (−0.824 to −0.215) | −0.154% (−0.470 to +0.191) |
| M6, position feed, in-app | +0.444% (+0.220 to +0.697) | +0.485% (+0.368 to +0.644) | +0.102% (−0.040 to +0.236) |
| M6, access log, in-app | −0.082% (−0.462 to +0.203) | −0.244% (−0.361 to −0.117) | −0.013% (−0.203 to +0.134) |
| Ryzen, all apps, CPU | +0.105% (−0.139 to +0.474) | +0.082% (−0.176 to +0.398) | +0.460% (+0.134 to +0.679) |
| Ryzen, all apps, elapsed | +0.119% (−0.147 to +0.487) | +0.113% (−0.154 to +0.415) | +0.465% (+0.149 to +0.645) |
| Ryzen, all apps, in-app | +0.012% (−0.260 to +0.482) | −0.104% (−0.721 to +0.276) | +0.015% (−0.228 to +0.252) |
| Ryzen, shop, in-app | −0.141% (−7.954 to +6.161) | +1.820% (−1.101 to +7.590) | −1.094% (−6.541 to +6.181) |
| Ryzen, position feed, in-app | +1.151% (+0.621 to +1.371) | +0.575% (−0.114 to +0.908) | −0.273% (−0.543 to +0.728) |
| Ryzen, access log, in-app | −1.388% (−1.789 to −0.973) | +6.925% (+6.238 to +7.407) | +5.575% (+5.126 to +5.885) |

The repeat shows no clear change in the sum of all 13 in-app times on either platform. Comparing the new binary with the parent on M6, the shop improved and the position feed slowed down in both runs. On Ryzen, access log time changed direction. The JIT trace events, function counts, code allocation and fuel agreed for each of the 13 applications across all three settings. Of the eight fixed workloads, only EarleyBoyer changed its JIT trace.

To check those changes, we ran four applications per platform for another 96 rounds per host. We used two copies of the parent and two copies of the new build. We ran each new copy twice per round with the rule enabled and disabled. All six settings rotated through every order position in blocks of six rounds. The first two comparisons use the sums of both copies in each round. The last two compare identical copies to show variation between executables. The shop, feed and access log rows use in-app time. Other rows use process CPU time.

| Machine and application | New vs parent | New vs disabled | Identical parents | Identical new copies |
|---|---:|---:|---:|---:|
| M6, css-linter-postcss | +0.161% (+0.073 to +0.254) | +0.041% (−0.058 to +0.186) | −0.017% (−0.146 to +0.109) | +0.135% (+0.027 to +0.238) |
| M6, prettier-format-js | +0.036% (−0.005 to +0.088) | +0.023% (−0.042 to +0.055) | −0.013% (−0.070 to +0.024) | −0.016% (−0.074 to +0.054) |
| M6, react-dom-ssr | −0.162% (−0.246 to −0.085) | −0.026% (−0.120 to +0.053) | −0.016% (−0.162 to +0.091) | −0.139% (−0.260 to +0.014) |
| M6, server-position-feed | +0.316% (+0.244 to +0.495) | −0.068% (−0.165 to +0.085) | +0.124% (−0.001 to +0.210) | +0.119% (−0.009 to +0.207) |
| Ryzen, async-sse-pipeline | +1.530% (+0.195 to +2.756) | +3.711% (+1.185 to +5.980) | −0.685% (−2.055 to −0.003) | +1.213% (+0.497 to +2.159) |
| Ryzen, exact3-shop-page | +0.598% (−1.057 to +3.926) | +1.280% (−2.223 to +2.825) | +0.046% (−0.594 to +1.290) | +0.160% (−1.999 to +2.458) |
| Ryzen, server-access-log | +3.146% (+2.807 to +3.360) | −0.160% (−0.396 to +0.001) | −1.402% (−1.769 to −1.119) | +5.431% (+5.216 to +5.633) |
| Ryzen, server-position-feed | +0.478% (+0.227 to +0.745) | +0.182% (−0.047 to +0.363) | −0.549% (−0.784 to −0.344) | +0.159% (−0.188 to +0.477) |

The M6 position feed slowdown persisted against the parent. PostCSS also took longer, though two identical copies of the new build differed by nearly as much. React server rendering changed direction and the Prettier interval includes zero. On Ryzen, access log time differed more between identical files than between versions. The SSE pipeline used more CPU even against the same copies with the rule disabled. We opened a [P0 for these regressions](../issues/20261219-recover-position-feed-and-rendering-time.md). The timings alone do not establish the cause.

To narrow the investigation, we sampled separate processes on M6 with the new executable. Each ran a single workload repeatedly and checked the result. We matched addresses to a linker map from a byte-identical build. In two seconds of sampling at 1 ms intervals, the interpreter dispatch function accounted for 1,121 of 1,549 samples on protocol parsing and 1,099 of 1,541 on Prettier. Prettier spent another 154 samples in `ibex_try_mega_get_key`. For the position feed, `write_plain_container` and `next_array_object` together accounted for 690 of 1,552 samples. These are top-of-stack counts on the new build alone.

### Other compiler trials

On the Macs, admitting methods that update several fields produced more native entries in DeltaBlue. The original methods repeatedly exited at saved calls. Allowing those calls to use the compact calling convention caused two constructors to fall back at their first saved call hundreds of thousands of times. We narrowed the selection to methods with branches and stores. Neither version improved CPU time. We kept the existing DeltaBlue policy. These measurements used separate processes from the exit counts.

| Machine | Workload | Experiment | Pairs | CPU change |
|---|---|---|---:|---:|
| D | DeltaBlue | Admit at the initial threshold | 5 | +0.160% (−0.375 to +0.397) |
| D | DeltaBlue | Enable compact saved calls | 7 | +3.302% (+2.765 to +3.952) |
| D | DeltaBlue | Store a saved call result | 11 | +1.125% (+0.796 to +1.282) |
| E | DeltaBlue | Delay 2,048 calls | 5 | +0.291% (−1.251 to +0.937) |
| E | DeltaBlue | Delay and enable compact saved calls | 7 | +1.091% (+0.603 to +5.120) |
| E | EarleyBoyer | Allow a third construction after inlining | 11 | −0.301% (−0.351 to +0.425) |
| F | DeltaBlue | Delay and skip shape specialization | 5 | +0.127% (−0.183 to +0.590) |
| F | DeltaBlue | Require a saved two-argument call | 7 | +4.141% (+3.838 to +4.288) |
| F | DeltaBlue | Branch and write fields | 11 | +1.916% (+1.763 to +2.216) |
| R | EarleyBoyer | Admit multiple constructions and a type test | 5 | −1.399% (−2.563 to −0.535) |
| R | EarleyBoyer | Allow a third construction after inlining | 11 | −2.062% (−2.508 to −1.351) |

The broader Ryzen trial compiled three additional functions. The narrower change kept the gain with one. In a separate check all three Macs ran the same E trial for 16 pairs each. Median CPU fell 0.37% on D, 0.44% on E and 0.34% on F.

We also tried three changes to how the M6 JIT handles sequences of method calls in RayTrace. Each trial used one Mini and 12 pairs of processes running the same fixed input. Here the comparison build already includes nested record construction. All three trials required straight-line code with at most 64 instructions and no exception handlers. Each enabled compact calls for the selected functions.

| Machine | Result of the sequence | Functions | CPU change |
|---|---|---|---:|
| M6 D | Two-argument method call | 35 | −0.013% (−0.353 to +0.287) |
| M6 E | Construction | 73 | −0.031% (−0.161 to +0.215) |
| M6 F | Either | 35, 73 | +1.158% (+1.089 to +1.703) |

Neither individual change showed a clear gain. Combining them increased CPU time. All three remain experiments.

### Correctness checks

The regression test exercises a property getter that mutates another input, a throw, nulls and changes to the type of the head. It compares pause points and total fuel against the interpreter with 1, 7 and 17 ticks per slice and unrestricted fuel, each with and without GC stress. A separate JavaScript program also replaces the constructor. The output and order of effects matched Node and Bun on all four machines. Each Ibex execution consumed 704 fuel under the interpreter, JIT and JIT with collection stress. The `nestedRecordConstruction` entry in [the results file](results-js-engines-m6-jit.json) includes the program, hashes, observations and controls.

### Full comparison after nested record admission

Each machine ran three rotations of the classic V8-v7 script and used 48 samples per bundled workload and 36 per additional application. The M6 columns use medians over nine scores per engine and three host estimates per application. Ten apps use integer millisecond timers. Small differences can change the win count on another run. On M6, Ibex led both peers on 2/8 V8-v7 scores, 1/13 in-app timings and 9/13 whole-process timings. On Ryzen it led on 6/8 V8-v7 scores, 1/13 in-app timings and 13/13 whole-process timings. Counts use strict comparisons and exclude the overall score.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 13602 | **104166** | 89102 | **47372** | 45112 | 37812 |
| DeltaBlue | 16556 | 171887 | **224028** | **97855** | 65424 | 92916 |
| Crypto | 46656 | **168494** | 121027 | **60155** | 53488 | 48052 |
| RayTrace | 42475 | **348165** | 244344 | 77255 | **108778** | 104190 |
| EarleyBoyer | 32606 | 181541 | **212032** | 54843 | **72127** | 71258 |
| RegExp | **54386** | 49781 | 28758 | **18584** | 17711 | 10455 |
| Splay | 51470 | **74616** | 48561 | **45105** | 25726 | 17700 |
| NavierStokes | **122133** | 76426 | 88655 | **68858** | 42993 | 48282 |
| Score | 38724 | **123540** | 105660 | **53558** | 47446 | 42905 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 6 | **4** | 9 | **8.1319** | 11.4523 | 28.0015 |
| react-dom-ssr | 15 | **9** | 12 | **18.6483** | 19.3327 | 34.7815 |
| edge-api-hono | 3 | 3 | 3 | **4.7397** | 10.0857 | 22.3821 |
| graphql-engine | 20 | 14 | 14 | **24.4693** | 25.7457 | 38.6541 |
| search-etl-minisearch | 17 | **14** | 19 | **18.8889** | 21.4192 | 39.2184 |
| css-linter-postcss | 13 | 7 | 7 | 15.0219 | **14.5233** | 27.6551 |
| prettier-format-js | 51 | 28 | 28 | 57.7053 | **41.6317** | 54.6987 |
| async-sse-pipeline | 2 | 2 | 3 | **4.5958** | 8.7865 | 21.755 |
| protocols-msgpack-xml-csv | 24 | **12** | 15 | 27.4479 | **20.8932** | 35.826 |
| spatial-delaunay-rbush | 14 | **9** | 10 | 16.1285 | **15.7925** | 29.9681 |
| exact3-shop-page | 0.155 | **0.148** | 0.232 | **4.172** | 10.737 | 22.284 |
| server-access-log | **0.322** | 0.327 | 0.542 | **6.339** | 12.849 | 26.238 |
| server-position-feed | 0.503 | **0.363** | 0.603 | **7.945** | 13.076 | 26.928 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 30 | **19.6722** | 36.1526 | 62.0518 |
| react-dom-ssr | 44 | **30** | 40 | **55.55** | 63.5403 | 82.0485 |
| edge-api-hono | 11 | **9.5** | 14 | **18.087** | 31.499 | 45.2361 |
| graphql-engine | 47 | 47 | 51 | **61.4681** | 85.2467 | 102.4165 |
| search-etl-minisearch | 45 | **42.5** | 56 | **52.1719** | 67.5713 | 93.8535 |
| css-linter-postcss | 31 | **22** | 31 | **38.7138** | 47.2793 | 67.5614 |
| prettier-format-js | 121 | 102 | **98** | **139.0892** | 148.8937 | 157.5519 |
| async-sse-pipeline | 8 | **6** | 9 | **15.4584** | 28.7184 | 44.8608 |
| protocols-msgpack-xml-csv | 54 | **40** | 57 | **64.3118** | 68.5803 | 95.4808 |
| spatial-delaunay-rbush | 27 | **22** | 34.5 | **33.1811** | 44.2236 | 68.971 |
| exact3-shop-page | 0.468 | **0.437** | 0.753 | **10.571** | 25.56 | 40.441 |
| server-access-log | **1.024** | 1.187 | 2.007 | **18.52** | 35.119 | 59.315 |
| server-position-feed | 1.46 | **0.992** | 1.706 | **23.201** | 32.928 | 54.458 |

## Reusing string fields and numeric filter reads

On the vehicle position feed, Ibex used **1.71% less in-app time on M6** and **2.26% less on Ryzen** against the parent with the JIT enabled. Each invocation builds and serializes 12 responses. The paired comparisons with Bun and Node below show the remaining gap.

The compact JSON writer can copy an earlier string field, including the key and any leading comma. It checks the live string identity, the full property index and whether the field is first in its object. These checks cover key collisions in the eight cache slots and earlier properties that were omitted. Only the read-only walk reuses these bytes. See [LLP 0007.011 §2.1](../llp/0007.011-wave9-json-snapshot-promise-nursery.rfc.md).

The macOS ARM64 JIT build can also reuse a number when an array filter checks the same field twice. For example, an interval check can compare a coordinate to both the lower and upper limits. Both reads must use the same receiver and property, with only numeric operations in between. An observable read still runs at the original instruction. See [LLP 0001 §3.4](../llp/0001-ibex3-vm-architecture.rfc.md).

### Matched position feed measurements

We built [ccef108d](https://github.com/expo/ibex/commit/ccef108ded3efcf83ff1556ab890a6233f881e41) and the new sources with Rust 1.99.1 on three shared M6 Minis and a Ryzen 5 3600. Each release had the same hash across the Macs. Every pair used the same bytecode in fresh processes. We warmed both once and rotated the order in randomized blocks of two. Each run checked the answer (`-994722320`) and 175,790 fuel. The JIT rows use `--jit`. Interpreter rows use the same executable with that flag omitted. These are desktop measurements.

Times are median milliseconds for one set of 12 polls, using two warmups and eight timed invocations per process. Changes use the median of paired ratios. Parentheses are individual 95% intervals from 4,000 bootstrap medians of the ratios. Negative changes favor the new version. Each Mac contributes equally to the pooled results.

| Machine | Mode | Pairs | Parent | New | In-app change |
|---|---|---:|---:|---:|---:|
| M6 D | JIT | 160 | 0.6873 | 0.6894 | −1.303% (−1.749 to −0.870) |
| M6 E | JIT | 160 | 0.6314 | 0.5951 | −4.248% (−5.859 to −2.251) |
| M6 F | JIT | 160 | 0.7174 | 0.7167 | +0.306% (−2.895 to +2.438) |
| M6 pooled | JIT | 480 | 0.6776 | 0.6722 | −1.711% (−2.389 to −1.126) |
| Ryzen | JIT | 160 | 1.4635 | 1.4291 | −2.256% (−2.554 to −1.974) |
| M6 D | Interpreter | 96 | 0.6132 | 0.5959 | −2.380% (−3.477 to −1.778) |
| M6 E | Interpreter | 96 | 0.6170 | 0.6133 | −1.498% (−2.803 to +0.673) |
| M6 F | Interpreter | 96 | 1.0074 | 0.9573 | −6.122% (−12.064 to −1.472) |
| M6 pooled | Interpreter | 288 | 0.6644 | 0.6662 | −2.381% (−3.358 to −1.805) |
| Ryzen | Interpreter | 96 | 1.6849 | 1.7103 | +1.490% (+1.245 to +1.731) |

The interpreter timings here use the desktop releases. We did not test a new Android or iOS build. Concurrent work varied substantially across the shared Macs. The per-host rows show the spread.

### JSON checks

Separate processes serialized 384 records with a label, a numeric score and an optional string. Each used 12 warmups and timed 128 serializations. We checked the full output digest, length and sampled bytes against Bun and Node, then checked fuel in every Ibex process. Results cover 48 pairs per host with `--jit`.

| Label | M6 time change | Ryzen time change |
|---|---:|---:|
| Repeated ASCII | −7.909% (−8.782 to −7.132) | −11.929% (−13.968 to −8.667) |
| Distinct ASCII | −2.993% (−3.501 to −1.821) | −0.507% (−4.177 to +6.188) |
| Repeated with escapes and Unicode | −2.175% (−2.647 to −1.780) | −2.967% (−3.890 to −1.924) |

The new regression test uses omitted fields and two key positions separated by eight entries. The array filter test now checks a getter that returns different numbers on successive reads. A separate program also exercised output growth, escaped strings, a reentrant getter, negative zero and coercion that mutates a field. Both Ibex releases agreed with Node and Bun in the interpreter, JIT and JIT with GC stress. All these Ibex runs used 52,240 fuel.

An early version kept byte offsets after switching output buffers. The shared-child and cycle test passed on the parent and failed on that version. Each write now owns its offsets. We discarded those timings and repeated the comparisons. The corrected build passed 271 VM tests on M6 with JIT support, 214 on M6 without it and 266 on Linux with JIT support. All three builds passed five targeted GC stress tests. JIT event traces agreed with the parent on the 13 applications and eight fixed workloads on every host.

### Application and fixed workload checks

The first comparison used 36 pairs per application per host. The repeat used two fresh copies of each build for 40 rounds per Mac and 28 rounds on Ryzen. We rotated the four executables in randomized blocks of four. In each round we added the two timings for each build before taking the ratio. The last two columns compare byte-identical copies. Totals sum all 13 workloads within each round.

| Machine and metric | First vs parent | Repeat vs parent | Identical parent copies | Identical new copies |
|---|---:|---:|---:|---:|
| M6, all, CPU | +0.141% (−0.199 to +1.087) | −0.129% (−0.290 to +0.329) | −0.181% (−0.451 to +0.074) | −0.197% (−0.793 to +0.081) |
| M6, all, elapsed | +0.216% (−0.371 to +0.940) | −0.199% (−0.426 to +0.152) | −0.013% (−0.399 to +0.528) | −0.085% (−0.825 to +0.213) |
| M6, all, in-app | +0.246% (−0.884 to +1.165) | −0.206% (−0.607 to +0.023) | −0.005% (−0.779 to +0.595) | −0.447% (−1.187 to +0.007) |
| M6, position feed, in-app | −0.649% (−2.211 to +1.015) | −1.435% (−1.876 to −0.954) | +0.288% (−0.097 to +0.836) | +0.167% (−0.483 to +0.797) |
| M6, access log, in-app | −0.037% (−1.777 to +1.248) | +0.354% (−0.191 to +1.192) | +0.521% (−0.578 to +1.908) | +0.090% (−0.529 to +0.716) |
| M6, shop, in-app | −0.588% (−2.627 to +1.574) | −0.349% (−0.945 to +0.978) | −0.540% (−1.820 to +0.860) | −0.892% (−2.101 to +0.415) |
| M6, protocols, CPU | +0.655% (−0.784 to +1.493) | −0.031% (−0.454 to +0.973) | +0.617% (−0.096 to +2.012) | +0.635% (−0.203 to +1.684) |
| M6, Prettier, CPU | +0.145% (−0.784 to +1.284) | +0.074% (−0.228 to +0.326) | +0.228% (−0.351 to +0.700) | −0.229% (−1.084 to +0.151) |
| Ryzen, all, CPU | −2.133% (−2.598 to −1.872) | −0.324% (−0.614 to −0.231) | +0.225% (−0.113 to +0.886) | +0.335% (+0.100 to +0.638) |
| Ryzen, all, elapsed | −2.125% (−2.563 to −1.850) | −0.327% (−0.591 to −0.226) | +0.167% (−0.145 to +0.882) | +0.325% (+0.044 to +0.609) |
| Ryzen, all, in-app | −3.104% (−3.122 to −2.684) | −0.263% (−0.508 to −0.196) | +0.723% (+0.371 to +0.865) | +0.381% (+0.114 to +0.753) |
| Ryzen, position feed, in-app | −2.455% (−2.901 to −2.044) | −4.243% (−4.519 to −3.109) | −2.834% (−3.006 to −2.238) | +0.176% (−0.467 to +0.652) |
| Ryzen, access log, in-app | +3.863% (+3.698 to +4.379) | +0.234% (+0.084 to +0.743) | −0.338% (−0.516 to +0.020) | −0.060% (−0.438 to +0.539) |
| Ryzen, shop, in-app | +0.025% (−4.514 to +4.314) | −0.625% (−4.933 to +4.073) | +2.564% (−3.262 to +8.010) | −1.992% (−5.039 to +0.765) |
| Ryzen, protocols, CPU | −2.739% (−4.019 to −2.066) | −0.458% (−0.891 to +0.545) | +0.856% (−0.069 to +1.302) | −0.844% (−1.425 to +1.118) |
| Ryzen, Prettier, CPU | −3.580% (−4.135 to −3.026) | −0.010% (−0.630 to +0.212) | +0.454% (+0.007 to +1.173) | +0.465% (+0.402 to +1.124) |

The same paired protocol covered six pairs per host on each fixed V8 workload. Fixed work holds the iteration count constant. The classic V8-v7 harness instead sets a time budget for each workload. The table shows CPU changes. A negative change favors the new build.

| Fixed work | M6 | Ryzen |
|---|---:|---:|
| fixed-crypto | −0.514% (−2.841 to +3.337) | −0.302% (−1.246 to +2.891) |
| fixed-deltablue | +1.328% (−4.212 to +5.402) | −0.500% (−2.351 to +0.628) |
| fixed-eb | −3.760% (−8.592 to +1.696) | +0.203% (−0.624 to +0.770) |
| fixed-navier-stokes | +0.317% (−3.871 to +4.590) | +0.003% (−1.390 to +0.277) |
| fixed-ray | +1.130% (−3.832 to +2.264) | −0.307% (−4.429 to +2.106) |
| fixed-regexp | +1.685% (−1.979 to +14.035) | −3.056% (−4.480 to −2.034) |
| fixed-richards | +0.934% (−4.584 to +6.859) | +0.412% (−0.478 to +6.629) |
| fixed-splay | +6.723% (−1.547 to +13.649) | +0.275% (−1.251 to +0.966) |
| total | −1.799% (−3.362 to +1.672) | −0.400% (−1.654 to +0.686) |

For an additional check on Linux we bound the four copies to logical CPU 2 and ran 96 rounds of the position feed and access log per mode. These comparisons use in-app time.

| Mode and workload | New vs parent | Identical parent copies | Identical new copies |
|---|---:|---:|---:|
| JIT, server-position-feed | −4.132% (−4.381 to −3.971) | −2.879% (−2.994 to −2.616) | +0.063% (−0.305 to +0.491) |
| JIT, server-access-log | +0.268% (+0.130 to +0.417) | −0.293% (−0.583 to −0.126) | −0.004% (−0.303 to +0.190) |
| Interpreter, server-position-feed | −3.320% (−3.447 to −3.119) | −2.444% (−2.569 to −2.246) | −0.060% (−0.417 to +0.174) |
| Interpreter, server-access-log | +0.150% (+0.092 to +0.280) | −0.522% (−0.678 to −0.323) | +0.036% (−0.103 to +0.152) |

The JIT position feed improvement held in the four-copy comparison on both platforms. On M6, D and E improved in the focused comparison and F was inconclusive. The 13 applications together showed no clear CPU change on M6. On Ryzen the apparent CPU improvement shrank from 2.13% to 0.32% in the repeat.

Pinning the CPU left a 2.88% difference between identical parent copies on the Ryzen JIT feed. The interpreter result even changed direction between the original pair and the pinned four-copy comparison. This sensitivity limits the precision of the gains. The access log took 0.27% longer on pinned Ryzen with JIT, similar to the difference between identical parent copies. On M6 its repeat CPU time rose 1.06% (0.20% to 1.77%). We are tracking the [access log regression](../issues/20261219-recover-access-log-time-after-reusing.md).

A separate untimed build on Mini E counted 168,978 probes of the shared property cache in Prettier. Of those, 116,740 found an inline field and 50,515 found a cached absence. Only 694 missed. This suggests measuring the cost of successful probes next. The instrumented build reproduced all 13 answers and fuel counts.

### Paired application runs against Bun and Node

To check close results under changing load, we ran another 72 rounds per host of the three applications with high-resolution timers. Each round shuffled applications and ran fresh processes for all three engines. Engine order rotated within randomized blocks of three. All engines used two warmups and eight timed invocations. We matched the harness wrappers and checked every answer. Times are median in-app milliseconds. Changes compare each pair in the same round. Negative values favor Ibex.

| Machine and application | Ibex JIT | Bun | Node | Time vs Bun | Time vs Node |
|---|---:|---:|---:|---:|---:|
| M6, exact3-shop-page | **0.1633** | 0.1856 | 0.2875 | −3.635% (−5.331 to −1.709) | −35.354% (−37.130 to −34.575) |
| M6, server-access-log | **0.361** | 0.3746 | 0.6392 | −0.563% (−1.157 to +0.162) | −38.877% (−39.973 to −37.920) |
| M6, server-position-feed | 0.5563 | **0.4486** | 0.7324 | +34.159% (+32.701 to +35.301) | −24.115% (−25.467 to −22.487) |
| Ryzen, exact3-shop-page | 0.4712 | **0.4541** | 0.7694 | +6.368% (+3.423 to +11.275) | −39.439% (−40.146 to −37.807) |
| Ryzen, server-access-log | **1.0633** | 1.2313 | 1.9724 | −13.560% (−13.812 to −13.273) | −46.001% (−46.260 to −45.493) |
| Ryzen, server-position-feed | 1.4272 | **0.996** | 1.7488 | +42.938% (+42.237 to +43.789) | −18.068% (−19.849 to −16.405) |

### Comparing the release with Bun and Node

Each host ran three rotations of the classic V8-v7 script. Each engine ran once in each position. The M6 columns use medians over nine scores per engine and three host estimates per application. Ryzen uses three scores per engine and one host estimate per application. On each host we used 48 samples per bundled workload and 36 per additional app. Ten apps use integer millisecond timers. A tie counts as no win. The overall V8-v7 score is separate.

Against Bun 1.5.0 and Node 26.15.1, Ibex led on 2/8 V8-v7 scores, 2/13 in-app timings and 11/13 whole-process timings on M6. On Ryzen it led on 5/8 V8-v7 scores, 2/13 in-app timings and 13/13 whole-process timings. The `stringFieldReuse` entry in [the results file](results-js-engines-m6-jit.json) has the individual timings, engine order, executable hashes and checks.

| V8-v7 score | M6 Ibex | Bun | Node | Ryzen Ibex | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| Richards | 8762 | **85035** | 69940 | 46415 | **48720** | 38776 |
| DeltaBlue | 11901 | 125439 | **170280** | **96122** | 64531 | 89927 |
| Crypto | 32618 | **102841** | 66316 | **59527** | 53637 | 47817 |
| RayTrace | 28194 | **239830** | 181963 | 76145 | **111146** | 103672 |
| EarleyBoyer | 22802 | **143531** | 123337 | 55332 | 72166 | **72725** |
| RegExp | **40225** | 31398 | 19812 | **18438** | 18110 | 10362 |
| Splay | 39108 | 47893 | **48536** | **45162** | 25751 | 17309 |
| NavierStokes | **101209** | 60723 | 62625 | **68048** | 42993 | 48230 |
| Score | 29405 | **92778** | 76412 | **52510** | 47581 | 42685 |

| M6, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 7 | **5** | 9 | **8.8024** | 12.7911 | 30.0837 |
| react-dom-ssr | 15 | **9** | 13 | **19.784** | 20.4655 | 36.7885 |
| edge-api-hono | 3 | 3 | 3 | **4.9744** | 10.5486 | 23.6101 |
| graphql-engine | 24 | **18** | 19 | **30.2726** | 33.6246 | 48.6001 |
| search-etl-minisearch | 20.5 | **18** | 25 | **23.4206** | 27.5731 | 49.2199 |
| css-linter-postcss | 18 | 11 | 11 | **21.9931** | 23.1606 | 42.6954 |
| prettier-format-js | 76 | 49.5 | **48** | 85.5333 | **70.3052** | 87.7045 |
| async-sse-pipeline | 4 | **3** | 4 | **7.7361** | 13.6293 | 32.925 |
| protocols-msgpack-xml-csv | 35 | **19** | 23 | 39.5651 | **31.5544** | 52.8888 |
| spatial-delaunay-rbush | 16 | **10** | 13 | **17.5638** | 17.572 | 36.693 |
| exact3-shop-page | **0.158** | 0.173 | 0.256 | **4.755** | 14.231 | 26.047 |
| server-access-log | **0.333** | 0.439 | 0.706 | **7.194** | 16.302 | 31.901 |
| server-position-feed | 0.576 | **0.496** | 0.797 | **10.289** | 16.796 | 35.072 |

| Ryzen, ms | Ibex in app | Bun | Node | Ibex whole process | Bun | Node |
|---|---:|---:|---:|---:|---:|---:|
| react-tsx-native | 13 | 13 | 29 | **19.4825** | 36.0942 | 62.1671 |
| react-dom-ssr | 44 | **31** | 40 | **55.9433** | 65.0645 | 82.1742 |
| edge-api-hono | 11 | **10** | 13 | **18.1021** | 31.6445 | 45.7216 |
| graphql-engine | **47** | 48 | 51 | **61.3175** | 86.8226 | 102.6602 |
| search-etl-minisearch | 45 | **42** | 56.5 | **51.8717** | 67.303 | 93.6708 |
| css-linter-postcss | 31 | **22** | 31 | **38.6973** | 47.8162 | 67.0814 |
| prettier-format-js | 121 | 102.5 | **98** | **139.092** | 148.2739 | 157.21 |
| async-sse-pipeline | 8 | **6** | 10 | **15.6554** | 28.6226 | 44.9849 |
| protocols-msgpack-xml-csv | 54 | **40** | 58 | **63.743** | 68.9847 | 97.1703 |
| spatial-delaunay-rbush | 27 | **22** | 34.5 | **33.2938** | 43.934 | 67.8379 |
| exact3-shop-page | 0.454 | **0.441** | 0.754 | **9.869** | 25.341 | 40.406 |
| server-access-log | **1.065** | 1.218 | 1.98 | **18.523** | 35.797 | 59.407 |
| server-position-feed | 1.427 | **0.996** | 1.74 | **22.696** | 32.81 | 54.961 |
