# JavaScript engines on an M6 Mac mini

December 16, 2026. Seven engines ran 13 project applications and four additional library workloads. Five engines also ran with their native JIT enabled. All scored timings passed an output check on every iteration.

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
