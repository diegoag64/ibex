# LLP 0024: Closing the Remaining Performance and Build-Time Gaps vs Bun AOT (`ibex3` and `.ibx.ts`)

**Type:** Research
**Status:** Implemented (2026-12-09; all 4 sub-RFCs implemented and verified — §2.2 of `0024.003` dropped after negative ablation)
**Systems:** VM, AOT, Compiler, IbexTS, Benchmarks
**Author:** Charlie Cheever
**Implementer:** Antigravity / Charlie Cheever
**Date:** 2026-12-08
**Related:** LLP 0000, LLP 0004, LLP 0005.006, LLP 0020, LLP 0020.025, LLP 0021.004, LLP 0023

---

## 1. Summary, Binding Bar & Target

`rules/RULES.md` and `rules/NOT-DOING.md` set `ibex3`'s binding performance bar at **`<= 1.0×` pinned Hermes** on boot and execution (`ibex3` already beats Hermes on 20/21 canonical workloads in interpreter mode and **21/21** in AOT mode, by **1.5×–234×**). This research establishes a fresh same-host stretch baseline at `origin/main` (`ac9d1cb`, Apple M5 Max `darwin/arm64`, Apple Clang 21.0.0, pinned Hermes HBC 99, Bun `1.4.2`) comparing **`ibex3`**, **`ibex3-aot`**, and **`.ibx.ts`** against **Bun AOT (`bun build --compile`)** across **47 workloads**, then runs the panel-mandated selection, attribution, and ablation gates before committing to four narrowly scoped sub-RFCs (`0024.000`–`0024.003`).

**Explicit Scope & Finish Line (Honoring `rules/NOT-DOING.md`):**
- No JIT compiler, no new blocking checks beyond 5, no source files `> 1,500` lines, no `ibex-standalone` default Clang packaging, and no weakening of `.ibx.ts` `bit-exact` or C11 strict-aliasing soundness.
- **Concrete targets for this program (same-host interleaved before-vs-after):**
  1. **`.ibx.ts` compile latency (`0024.000`):** Cut `audio-biquad-fft` `ibex3c` frontend time from `412 ms` to **`<= 30 ms`** (`> 13×` faster), total `--bundle` from `527–711 ms` to **`<= 250 ms`**, cut small-kernel emitted C lines by **`>= 40%`**, and ship verified `copyBytes` (bringing `binary-crdt-merge` from `0.096 ms` to **`<= 0.045 ms`**, `> 3.5×` faster than Bun AOT).
  2. **Shared VM + AOT `for..of` iteration (`0024.001`):** Eliminate unconditional Rust FFI on `OP_ITER_OPEN` and `OP_ITER_CLOSE` for built-in iterators (`iter_obj_shape`), `Array`, `Map`, and `Set` — targeting **`>= 15%` speedup on `search-etl-minisearch`** (where `[Symbol.iterator]` is `32.4%` of CPU) and measurable wins on `graphql-engine`, `spatial-delaunay-rbush`, and `prettier-format-js` in **both** interpreter (`.ibc`) and AOT.
  3. **Shared VM + AOT allocation & short string concat (`0024.002`):** Cut `m-alloc-concat` (`11.63 ms` AOT / `14.53 ms` interp) by **`>= 30%`**, `m-alloc-obj4` (`7.48 ms` AOT / `12.40 ms` interp) by **`>= 20%`**, and `m-alloc-arr4` (`6.82 ms` AOT / `11.90 ms` interp) by **`>= 15%`** with general shared-runtime/bytecode-free fast paths (no single-benchmark `.length` peephole!).
  4. **AOT compactness & hot-function helper decoupling (`0024.003`):** Decouple `use_ool_helpers` from `frame_backed`, trim unused `(other .text)` helpers under `--aot-text-budget-kb 128`, and widen pure call-free `fast_leaf` arity (`4..=8` params) — improving `spatial-delaunay-rbush` (`pgo@128`) and increasing functions packed per `128 KiB` budget without regressing any workload or compile time.

---

## 2. Measured `HEAD` (`ac9d1cb`) Baselines (With Hermes Bar & Selection Gate)

### 2.1 Tier 1 — `.ibx.ts` Native vs Bun AOT (16 Workloads, 5 Interleaved Rounds)

All 16 workloads verified bit/tolerance-identical across `ibx-native`, `bun-aot`, and `bun-aot --bytecode`.

| Group | Workload | `ibx` warm | `bun-aot` warm | `bun/ibx` | `ibx` cold | `bun-aot` cold | `ibx` RSS | `bun` RSS | `ibx` bin | `ibx` compile | `bun` compile |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Core | `m-mandelbrot` | 5.903 ms | 5.876 ms | 1.00× | 10.51 ms | 18.61 ms | 1.84 MiB | 17.73 MiB | 33.1 KiB | 111 ms | 95 ms |
| Core | `m-fib36` | 53.143 ms | 60.063 ms | 1.13× | 59.11 ms | 71.28 ms | 1.84 MiB | 16.58 MiB | 33.1 KiB | 85 ms | 83 ms |
| Core | `k-saxpy-1m` | 2.852 ms | 4.867 ms | 1.71× | 11.27 ms | 23.84 ms | 24.84 MiB | 43.44 MiB | 33.3 KiB | 110 ms | 92 ms |
| Core | `k-u8-16m` | 0.269 ms | 5.905 ms | **21.99×** | 8.47 ms | 35.60 ms | 17.88 MiB | 35.11 MiB | 33.2 KiB | 108 ms | 82 ms |
| Core | `k-points-dot` | 0.259 ms | 0.764 ms | **2.95×** | 5.76 ms | 13.02 ms | 2.06 MiB | 19.52 MiB | 33.2 KiB | 101 ms | 93 ms |
| Core | `k-union-ast` | 0.906 ms | 2.400 ms | **2.65×** | 6.98 ms | 17.64 ms | 4.38 MiB | 25.13 MiB | 33.2 KiB | 102 ms | 85 ms |
| Core | `k-slab-scan` | 0.271 ms | 0.944 ms | **3.48×** | 6.42 ms | 15.97 ms | 4.41 MiB | 22.47 MiB | 33.2 KiB | 145 ms | 91 ms |
| Real-World | `fuzzy-bm25-search` | 0.188 ms | 0.364 ms | 1.93× | 5.86 ms | 14.58 ms | 2.78 MiB | 25.77 MiB | 33.7 KiB | 261 ms | 85 ms |
| Real-World | `binary-crdt-merge` | 0.096 ms | 0.161 ms | 1.68× | 5.83 ms | 13.89 ms | 2.44 MiB | 22.09 MiB | 33.5 KiB | 205 ms | 84 ms |
| Real-World | `json-token-scan` | 0.388 ms | 0.388 ms | 1.00× | 5.91 ms | 14.06 ms | 3.77 MiB | 24.78 MiB | 33.2 KiB | 229 ms | 102 ms |
| Real-World | `audio-biquad-fft` | 0.154 ms | 0.238 ms | 1.54× | 5.38 ms | 15.65 ms | 2.05 MiB | 19.53 MiB | 33.7 KiB | **711 ms** | 83 ms |
| Real-World | `spatial-hash-broadphase` | 0.452 ms | 0.501 ms | 1.11× | 5.89 ms | 12.72 ms | 1.97 MiB | 19.23 MiB | 33.4 KiB | **614 ms** | 84 ms |
| Systems | `k3-physics-aos` | 9.77–12.22 ms* | 6.838 ms | 0.56–0.70× | 16.76 ms | 23.06 ms | 2.64 MiB | 21.41 MiB | 33.5 KiB | 200 ms | 78 ms |
| Systems | `k4-dfa-router` | 5.974 ms | 11.279 ms | 1.89× | 23.99 ms | 36.78 ms | 13.00 MiB | 27.03 MiB | 65.9 KiB | 256 ms | 101 ms |
| Systems | `k5-pool-map-churn` | 8.146 ms | 9.804 ms | 1.20× | 13.98 ms | 30.66 ms | 7.91 MiB | 73.27 MiB | 50.2 KiB | 469 ms | 95 ms |
| Systems | `k6-stencil-dsp` | 8.511 ms | 10.055 ms | 1.18× | 15.54 ms | 28.52 ms | 8.39 MiB | 30.23 MiB | 49.9 KiB | 291 ms | 82 ms |
| **Geomean** | **16 workloads** | — | — | **1.77×** | — | **2.15× cold** | **5.94× lower** | — | **1,661× smaller** (`59.3 MiB` Bun) | **2.27× slower** | — |

*\*`k3-physics-aos` measured `12.22 ms` under elevated load (~14–25) and `9.77 ms` in the subsequent calmer interleaved ablation (consistent with `9.34 ms` in `LLP 0020.025 §7`, confirming no code regression). On `k5-pool-map-churn`, `.ibx.ts` delivers **3.2× tighter p99** (`253 µs` vs `816 µs`) and **9.3× lower RSS** (`7.91` vs `73.27 MiB`).*

### 2.2 Tier 2 — Canonical 21-Workload Suite (`bench/run.mjs` With Pinned Hermes Bar)

Measured at `HEAD` (`ac9d1cb`, 3 samples). `ibex3` (`2.60 MiB`) vs pinned Hermes (`4.89 MiB`) vs `bun-aot` (`59.02 MiB`):

| Workload | Exact3-shaped? | `ibex3-aot` | `ibex3` (interp) | `hermes` (bar) | `bun-aot` | `aot / hermes` | `aot / bun` |
|---|---|---:|---:|---:|---:|---:|---:|
| `boot-empty` | Yes | 6.32 ms (3.5M) | 6.01 ms (3.6M) | 9.41 ms (8.0M) | 12.43 ms (9.1M) | 0.67× | **0.51×** |
| `boot-512str` | Yes | 7.28 ms (3.8M) | 6.33 ms (4.0M) | 9.36 ms (8.3M) | 13.06 ms (10.2M) | 0.78× | **0.56×** |
| `boot-1400str` | Yes | 10.84 ms (4.3M) | 9.89 ms (4.4M) | 12.05 ms (8.5M) | 17.88 ms (11.1M) | 0.90× | **0.61×** |
| `j1-1shape` | Yes | 0.20 ms (4.0M) | 1.18 ms (4.2M) | 2.40 ms (8.9M) | 0.24 ms (18.4M) | 0.08× | **0.83×** |
| `j1-2shape` | Yes | 0.22 ms (4.0M) | 1.45 ms (4.2M) | 3.20 ms (8.8M) | 0.57 ms (19.0M) | 0.07× | **0.39×** |
| `j1-4shape` | Yes | 0.25 ms (4.0M) | 1.52 ms (4.2M) | 3.60 ms (8.8M) | 0.70 ms (19.5M) | 0.07× | **0.36×** |
| `j3-json-1m` | Yes | 1.85 ms (12.3M) | 1.88 ms (12.5M) | 3.33 ms (19.9M) | 1.41 ms (24.8M) | 0.56× | 1.31× |
| `j4-schema` | Yes | 3.77 ms (9.2M) | 3.78 ms (9.3M) | 9.33 ms (14.1M) | 1.01 ms (33.2M) | 0.40× | **3.73×** |
| `j5-gen` | Yes | 0.29 ms (6.7M) | 0.47 ms (6.9M) | 1.00 ms (11.8M) | 0.19 ms (21.7M) | 0.29× | 1.53× |
| `j6-marked` | Yes | 0.15 ms (7.8M) | 0.16 ms (8.0M) | 1.67 ms (12.9M) | 0.21 ms (14.5M) | 0.09× | **0.71×** |
| `j7-u8-16m` | Yes | 1.73 ms (35.7M) | 94.70 ms (36.0M) | 260.33 ms (40.2M) | 5.92 ms (67.0M) | 0.007× | **0.29×** |
| `m-loop` | Micro | 0.02 ms | 4.68 ms | 4.67 ms | 0.24 ms | 0.004× | **0.08×** |
| `m-call0/1/3/method` | Micro | 0.00–0.08 ms | 5.87–7.72 ms | 7.67–9.00 ms | 0.25–0.29 ms | < 0.01× | **< 0.32×** |
| `m-alloc-obj0` | Micro | 4.50 ms | 5.88 ms | 7.67 ms | 3.47 ms | 0.59× | 1.30× |
| `m-alloc-obj4` | Micro | 7.48 ms | 12.40 ms | 23.67 ms | 3.05 ms | 0.32× | **2.45×** |
| `m-alloc-arr4` | Micro | 6.82 ms | 11.90 ms | 16.33 ms | 3.98 ms | 0.42× | **1.71×** |
| `m-alloc-closure` | Micro | 4.69 ms | 9.66 ms | 12.67 ms | 4.55 ms | 0.37× | 1.03× |
| `m-alloc-concat` | Micro | 11.63 ms | 14.53 ms | 24.67 ms | 2.75 ms | 0.47× | **4.23×** |

Summary: **`ibex3-aot` sweeps Hermes 21/21** (`2.60 MiB` vs `4.89 MiB`, lower RSS on 21/21) and beats `bun-aot` on **13/21**, trailing on **8/21** (`m-alloc-concat`, `j4-schema`, `m-alloc-obj4`, `m-alloc-arr4`, `j5-gen`, `j3-json-1m`, `m-alloc-obj0`, `m-alloc-closure`).

### 2.3 Tier 3 — Panel-Mandated 10-App Selection, Compile-Time & Attribution Gate

Following the 4-seat panel's #1 requirement, we benchmarked all 10 real-world apps across **5 arms** (`ibex3`, `auto@128`, `pgo@128` using fresh `--cpu-profile` + `--pgo-feedback`, `full AOT` + PGO feedback, and `bun-aot`, 3 interleaved rounds):

| App | `ibex3` wall / exec | `auto@128` wall / exec (comp) | `pgo@128` wall / exec (comp) | `full AOT` wall / exec (comp) | `bun-aot` wall / exec (comp) | `pgo@128` fns packed | Top CPU Hotspots (`ibex3 --cpu-profile`) |
|---|---:|---:|---:|---:|---:|---:|---|
| `react-tsx-native`* | 23.1 / 15 | 21.9 / 14 (12.7s) | 22.4 / 14 (0.2s)* | 22.1 / 14 (28.2s) | 24.1 / 10 (0.13s) | 7/58 (`auto`) | `Badge`(31%), `createElement`(15%), `Object.assign`(12%), `split`(7%) |
| `react-dom-ssr` | 44.9 / 32 | 40.2 / 33 (11.8s) | 42.9 / 35 (27.3s) | 40.1 / 33 (43.0s) | 29.9 / 14 (0.08s) | **6 / 775** | `String.prototype.split`(13%), `TagArgumentsObj`(9%), `$createElement`(9%) |
| `edge-api-hono` | 11.5 / 5 | 12.4 / 5 (19.5s) | 12.5 / 6 (15.4s) | 13.2 / 7 (15.0s) | 15.4 / 4 (0.07s) | **8 / 277** | `<async_run>`(17%), `Promise`(11%), `<async_step>`(9%) |
| `graphql-engine` | 80.5 / 60 | **72.8 / 58** (8.8s) | 81.3 / 61 (11.8s) | **103.0 / 82** (78.0s) | 84.0 / 52 (0.13s) | **9 / 1,351** | `executeFields`(35%), `entries`(16%), `AccumulatorMap`(9%) |
| `search-etl-minisearch` | 69.9 / 63 | 69.6 / 63 (15.7s) | **58.7 / 51** (16.2s) | **55.9 / 50** (17.0s) | 42.8 / 30 (0.08s) | **5 / 132** | **`[Symbol.iterator]`(32.4%)**, `createPath`(21%), `recurse`(19%), `values`(7%) |
| `css-linter-postcss` | 35.7 / 29 | 33.4 / 27 (9.7s) | 34.6 / 28 (11.8s) | 33.5 / 28 (18.4s) | 22.3 / 11 (0.08s) | **8 / 402** | `nextToken`(21%), `RegExp.test`(18%), `<anon>`(26%) |
| `prettier-format-js` | 149.4 / 131 | 137.6 / 111 (6.6s) | **131.2 / 120** (23.5s) | **199.8 / 147** (133.2s) | 109.1 / 61 (0.09s) | **4 / 2,854** | `f:2235`(16%), `findAncestor`(9%), `#e`(7%), `ArrayAppendIterable`(6%) |
| `async-sse-pipeline` | 16.1 / 10 | 21.4 / 13 (12.5s) | 18.0 / 12 (10.2s) | 16.6 / 10 (5.9s) | 12.9 / 3 (0.07s) | **9 / 40** | `Promise`(28%), `<async_run>`(19%), `<async_gen_run>`(8%) |
| `protocols-msgpack-xml-csv` | 54.0 / 46 | 52.9 / 43 (9.1s) | 50.4 / 44 (21.3s) | **49.2 / 41** (36.2s) | 31.5 / 18 (0.08s) | **7 / 471** | `getAllMatches`(13%), `toNumber`(13%), `RegExp.exec/test`(20%) |
| `spatial-delaunay-rbush` | 45.6 / 39 | 44.8 / 39 (10.9s) | **39.9 / 33** (10.9s) | **34.4 / 29** (17.2s) | 23.0 / 12 (0.08s) | **8 / 133** | `_clipSegment`(26%), `values`(11%), `Float64Array`(6%), `_clipFinite`(9%) |
| **TOTAL (10 apps)** | **530.7 / 430** | **507.0 / 406** (**117.3s**) | **491.9 / 404** (**148.5s**) | **567.8 / 441** (**392.1s**) | **395.0 / 215** (**0.9s**) | **4–9 fns** | |

*\*Note: For `react-tsx-native`, the `.ibc` was compiled from multi-file `.tsx` while Gate B compiled `.bundle.mjs`, so its `.cpuprofile` URLs did not match the bundle (`0/58`); all other 9 apps matched cleanly.*

---

## 3. Panel Findings & Verified Root Causes (What Changed After Pass 1 + Gate B)

### 3.1 Hypotheses Falsified or Corrected (Prevented Wasted Work)

1. **`k6-stencil-dsp` `restrict` hoisting + `ibx_canon_f64` removal: FALSIFIED.** Serial `f64` reductions (`sum += v` and biquad `z1`/`z2` IIR state) prevented vectorization (`8.04 → 8.09 / 8.40 / 8.27 ms`).
2. **`StructView` byte-pointer bump (`_p += 24u`) & `float*` cast on `k3-physics-aos`: FALSIFIED + UNSAFE.**
   - **Astra #1** caught that casting caller-owned `uint8_t *` to `float *` violates C11 §6.5p7 effective-type strict aliasing.
   - Isolated C11-legal ablation (`orig k3.c` vs byte-pointer bump + `memcpy` + `ibx_canon_f32` on unchanged source) **regressed `k3` from `9.77 ms` to `12.08 ms` (`+23.6%`)**, and adding `__builtin_assume_aligned(ptr, 4)` regressed to `12.18 ms`. The earlier `7.24 ms` figure came from source-level `unlikely(...)` hints plus omitting `ibx_canon_f32`. Dropped from `0024.000`.
3. **Global `SCALAR_PROMOTE_MAX_REGS` raise & `has_exception_handlers` loop veto: CORRECTED (4/4 panel).**
   - `SCALAR_PROMOTE_MAX_REGS` is **48** (`emit.rs:42`), not 64, and raising it globally risks safepoint spill bloat and quadratic Clang regalloc. The real cliff is `use_ool_helpers = frame_backed || ...` (`emit.rs:204`), which disables inline `GetByVal`, `CallLeaf`, and `GlobalLicm`.
   - `has_exception_handlers` is a report label (`report.rs:85`), not a veto in `analyze.rs:522`. `orient2d` and `_addTriangle` call other functions (`orient2dadapt`, `_link`) so arity widening only helps true call-free leaves (`dist`, `circumradius`, `inCircle`).
4. **Full AOT is NOT a silver bullet on real apps — it REGRESSES big apps by +40–50%!**
   - Gate B proved `full AOT` regresses `graphql-engine` (`80.5 → 103.0 ms`) and `prettier-format-js` (`149.4 → 199.8 ms`) due to massive emitted C bloat (`15–30 KiB` of ARM64 code per JS function!) thrashing L1i cache and taking `78–133 s` to compile.
   - Meanwhile, under `--aot-text-budget-kb 128`, `22–24 KiB` is consumed by `(other .text)` entry/helper boilerplate before function #1, leaving room for only **4 to 9 functions**!
5. **`(a + b).length` peephole & `@ibx:allow(fma)`: DROPPED (3/4 and 4/4 panel).**
   - General inline Latin-1 concat and fresh-literal initialization benefit both interpreter and real apps without microbenchmark overfitting; `@ibx:allow(fma)` risks `bit-exact` without matching JSC semantics.

### 3.2 Four High-Confidence, Verified Opportunities

1. **`.ibx.ts` Exact Farkas Countermodel Refutation, Indexed Search, and Verified `writeBytes(subarray)` (`LLP 0024.000`):**
   - `audio-biquad-fft.ibx.ts` spends `397–412 ms` inside Rust `ibex3c` (vs `6.8 ms` for `k3`) because `prove_farkas_inner` runs `O(m²)` Pass 2 (`28,680` allocations at `m = 240`) and `O(small³)` Pass 3 on unprovable array accesses in `fftRadix2`. An exact primal countermodel check (verified directly against every active hypothesis — mathematically zero false negatives) plus coefficient-indexed `O(m)` Pass 2 / `O(small²)` Pass 3 eliminates the cliff.
   - Teaching `prove_farkas_buf_scaled` to discharge inline `writeBytes(dst, dstOff, src.subarray(start, end))` (which already uses `memmove` in `ibx_write_bytes_unchecked`) eliminates per-field integer bounds checks in `binary-crdt-merge` with zero new prelude surface while retaining `writeF32LE` NaN canonicalization.
   - *(Dropped after measurement: `IBX_KERNEL_H` preamble tree-shaking — full preamble costs only `7.4 ms` of Apple Clang parse time.)*
2. **Zero-FFI `OP_ITER_OPEN` & `OP_ITER_CLOSE` fast paths (`LLP 0024.001` — BIGGEST REAL-APP DISCOVERY!):**
   - Gate B CPU profiles + source inspection of `search-etl-minisearch.bundle.mjs` lines 87 & 256 proved that `for (const k of node.keys())` creates a fast C iterator (`dispatch_coll.c:421`), then **unconditionally crosses Rust FFI on `OP_ITER_OPEN`** (`ibex_slow_iter_open`) only to return `this`, and **unconditionally crosses Rust FFI on `OP_ITER_CLOSE`** (`ibex_slow_iter_close`) on early exit (`continue outer`) only to do nothing!
   - `VmState` already stores `iter_obj_shape`, `iter_protos[3]`, `array_proto`, `map_proto`, `set_proto`, and `proto_epoch`. A ~60-line zero-FFI C fast path guarded by a full-chain-validated `iter_proto_clean_epoch == proto_epoch` accelerates **both** the shipping `.ibc` interpreter and `ibex-aot` across `search-etl-minisearch`, `graphql-engine`, `spatial-delaunay-rbush`, and `prettier-format-js` with zero new opcodes.
3. **Shared safe short Latin-1 concat, literal pre-evaluation, and escaping fresh-literal forwarding (`LLP 0024.002`):**
   - Inlining an in-cage-clamped (`LLP 0015`) `CELL_STRING_INLINE + CELL_STRING_INLINE` Latin-1 nursery bump in the interpreter's `OP_ADD` handler and putting the same check first inside out-of-line `ibex_try_add_str_fast` accelerates short string concat across both tiers with **zero AOT `.text` bloat**.
   - Pre-evaluating dynamic literal expressions in `aggregate.rs` (`1..=8` dynamic properties/elements) before `NewObjectWithBuffer`/`NewArrayWithBuffer` makes `PutOwnBySlot`/`PutByIdx` strictly adjacent (enabling interpreter super-stepping and Clang store forwarding), and extending `opt.rs` to forward intrablock `GetById`/`GetByIdx` on fresh escaping literals before any mutating/JS-invoking op eliminates redundant PIC/element lookups on both tiers (`m-alloc-obj4`, `m-alloc-arr4`, `j4-schema`).
4. **Shared AOT compact runtime helpers in `libibex_aot_rt.a` and scoped OOL helper split (`LLP 0024.003`):**
   - `nm` symbol profiling of `spatial-delaunay-rbush` (`auto@128`) proved `~20.8 KiB` of per-module `(other .text)` is 14 module-independent compact/cold IC helpers re-emitted `static` into every AOT `.c` file. Moving them once into `libibex_aot_rt.a` (`dispatch_aot_helpers.c`, `-ffunction-sections`) reclaims ~20 KiB inside every `128 KiB` selective-AOT budget and cuts AOT Clang compile time without bloating `--aot-size` binaries.
   - Splitting `use_ool_helpers` keeps value-helper macros (`wb`, `unpack_sv`, `try_pack_sv`, `truthy`) outlined on `frame_backed` functions while letting medium (`<= 2048 B`) loop functions keep inline `GetByVal`, inline `CallLeaf`, and `GlobalLicm`.
   - *(Dropped after Gate B & Pass 1 review: wide-arity `4..=8` `fast_leaf` — not hot in `spatial-delaunay-rbush`.)*

---

## 4. Sub-RFC Plan

1. **[LLP 0024.000](./0024.000-ibex-ts-farkas-prefilter-preamble-treeshake-and-copybytes.rfc.md)** — `.ibx.ts` Exact Farkas Countermodel Refutation, Indexed Search, and Verified `writeBytes(subarray)` (`Implemented`)
2. **[LLP 0024.001](./0024.001-zero-ffi-iter-open-and-iter-close.rfc.md)** — Zero-FFI `OP_ITER_OPEN` and `OP_ITER_CLOSE` Fast Paths (`Implemented`)
3. **[LLP 0024.002](./0024.002-inline-short-latin1-concat-and-fresh-literal-init.rfc.md)** — Shared Safe Short Latin-1 Concat, Literal Pre-Evaluation, and Escaping Fresh-Literal Forwarding (`Implemented`)
4. **[LLP 0024.003](./0024.003-aot-ool-decoupling-text-trimming-and-wide-arity-leaves.rfc.md)** — Shared AOT Compact Runtime Helpers in `libibex_aot_rt.a` (`Implemented`, §2.1 shipped; §2.2 dropped after negative ablation)

---

## 5. Final Measured Outcomes (vs `ac9d1cb` Baseline and Bun AOT `1.4.2`)

- **Tier 1 (16 `.ibx.ts` kernels):** `audio-biquad-fft --emit-c` `412 ms` → `41.9 ms` (`9.8×`), `--bundle` `711.2 ms` → `278.6 ms` (`-60.8%`), `k5-pool-map-churn` `-31.5%`, `spatial-hash-broadphase` `-20.5%`, 16-kernel compile geomean `199.6 ms` → `179.3 ms`; warm runtime geomean **`1.73×` faster than `bun-aot`** (14/16 faster or tied, 16/16 faster cold start).
- **Tier 2 (21 canonical JS workloads):** `m-alloc-concat` AOT `11.63` → `8.75 ms` (`-24.8%`), `j4-schema` AOT `3.77` → `2.83 ms` (`-24.9%`) / interp `3.78` → `3.07 ms` (`-18.8%`), `m-alloc-obj4` AOT `7.48` → `5.70 ms` (`-23.8%`), `j3-json-1m` AOT `1.85` → `1.46 ms` (`-21.1%`), `m-alloc-arr4` AOT `6.82` → `5.87 ms` (`-13.9%`) / interp `11.90` → `9.94 ms` (`-16.5%`). `ibex3` sweeps pinned Hermes **21/21**; `ibex3-aot` beats `bun-aot` on **13/21** workloads with `3–5×` lower RSS and `22×` smaller binary (`2.61 MiB` vs `59.02 MiB`).
- **Tier 3 (10 real-world apps):** `search-etl-minisearch` `[Symbol.iterator]` dropped from `32.4%` (`9,426` hits) to **`0%`** (total profiler samples `29,094` → `2,940`, `9.9×` reduction), cutting `ibex3` wall `69.9` → `63.4 ms` (`63` → `56 ms` exec) and `aot-full` `55.9` → `52.1 ms` (`50` → `46 ms` exec). Shared runtime helpers (`0024.003` §2.1) reduced 10-app `(other .text)` by **`-74.3%`** on `auto@128` (`102.1` → `26.2 KiB`) and **`-72.6%`** on `pgo@128` (`71.7` → `19.7 KiB`), increasing packed functions on 5/10 apps (`3.03 MiB` avg binary vs `59.55 MiB` `bun-aot`, `12.2 MiB` avg RSS vs `43.0 MiB` `bun-aot`). `0024.003` §2.2 (`use_inline_hot_paths` on `frame_backed`) was ablated and dropped after regressing packing (`5/132` → `2/132` on `search-etl-minisearch`) and full compile time (`392 s` → `455 s`).

---

## 11. Typed tier (2026-12-12)

Ordinary AOT compiles each function alone. Every call builds a frame and every property access checks a cache. The typed tier compiles a call tree as C functions that call each other directly, with registers in C locals and fields at fixed offsets. It covers prototype methods, global functions assigned once and nested closures. It is built from the script alone, without running it.

`closed_world.rs` finds the classes of the script: constructors, their fields in slot order and their methods. It then propagates the classes that can reach each field, parameter, return value and global. These sets are predictions. They only choose which checks to emit.

### 11.1 Entry

Loops of ordinary code stay as they are, because even one extra compare in a small loop changes its time noticeably. A function enters its graph only where it starts, and only after a sample suggests that the entry will pay. The initializer word of `FuncExecMeta`, unused outside module initializers, holds that state. A refill of fuel at one of the function's own loops marks it. Functions that call themselves or an unknown target can use up a slice without a refill in their own frame, so roots of that kind that are not methods also try the graph on their eighth call, even when the calls are short. A failed guard makes the function wait for 16 more refills or 1,024 calls, and so do runs that on average are too short to pay for the entry checks. An entry counts as 28 units of fuel: small programs win its time back after 10 to 33. A function may owe the price of eight entries and bank the work of one slice, so a recursion that does most of its work in a few long runs stays in the graph between its short ones. An entry that repeats the full check of all witnesses owes that time as well, and any wait that follows such a check is longer, up to 1,024 refills or 65,534 calls. The check repeats at every entry until the first minor collection moves the global object out of the nursery, and whenever two VMs take turns. One wrong guess costs a function the same wait, although 1,024 calls can be much less work than 16 refills: an exit builds frames and resumes in the middle of ordinary code, and what it met is likely to come back. All paths have the same effects, fuel and stack limit, so this state changes only speed.

A function with a loop that ordinary AOT already replaces, such as a counted, affine or record loop, keeps that loop and gets no graph. One exception is a single loop that fills an array parameter. Other typed functions may call it for a tagged array of at most 1024 elements.

The first entry checks every global, class and method that the graph relies on and records each word it read as a witness. Later entries compare the witnesses of their own call tree, after checking that no prototype changed and no major collection ran. A minor collection can give another object an address in the nursery, so a witness counts only once neither its place nor the object it holds lives there. The learned state is static C data. It belongs to one VM and one module instance at a time. Another VM, or the same VM after a reset, starts over, and a thread that finds the state in use runs ordinary code.

A profiler, a deadline, an interrupt or a preemption check needs exact positions. The graph is not entered while one is active.

### 11.2 Classes and allocation

The first instance of a class supplies its layout: a plain object with exactly the expected writable inline fields. Objects that are prototypes, frozen, in dictionary mode or with an unknown own property never match, so an own property cannot hide a method and a store cannot replace one. A check covers at most four classes. Two classes that share one prototype are told apart by nothing, so neither enters the graph then. Among classes that a check already allowed, the shape decides and not the whole header, because instances of one class can differ in inline capacity. A class whose instances add fields later has a family of shapes, learned from the shape table as they are met.

`new C(...)` with a straight-line constructor allocates in the nursery with the final shape. Every field that the constructor sets must be free of setters and read-only properties on the whole prototype chain. A full nursery leaves the graph at the `new`, and so does every allocation under GC stress, so that the collections happen in ordinary code. Typed registers hold raw slots, so one number box can have several owners, and a module with a graph never updates boxes in place ([LLP 0031.020](./0031.020-record-number-storage.rfc.md#revised-ownership-boundary)).

Field reads are reused until a store or a call that can write the same name. Each call carries the names that its callees can write. An indirect call can write any name that the graph writes. A store after which ordinary code may repack an array as numbers leaves the graph.

### 11.3 Lean and general copies

Each function is emitted twice. The lean copy compares only small integers inline, which lets Clang inline it. The general copy handles every number, string and object. A root starts lean and changes to the general tree at the first comparison that the lean code cannot decide. In the general copy, a function of up to 128 instructions that calls itself is inlined once into itself. Each level still counts as a frame.

### 11.4 Certified graphs

A root method without parameters that allocates nothing, calls no closure and reads no mutable global can get a third copy without shape checks or write barriers. On Richards this copy saves about 40% of the time.

`typed_cert.rs` infers one type for every field, parameter and return value that the call tree uses. At entry, a walk over at most 64 reachable objects checks every field, every array, with one element class for each array, and that all objects are in the same generation. An object in a place without a type fails the walk, because nobody checked its fields. If the walk fails, the guarded copy runs.

The inference only proposes. The emitter proves again that each value fits the type of the field, parameter or result it goes to. While the copy has typed arrays, it stores into those only, since any other array could be one of them under a second name. One value without a proof drops the certificate.

### 11.5 Closures and arguments

A call through a cell may have a predicted target. The call compares the closure, module, function and argument count. Another live target goes through a checked dispatch, and a target outside the graph leaves at the call. Until a closure captures a cell, only its own activation can read it, so its value stays in a C local and is written to the cell at the capture or on exit.

A rest array or `arguments` that only serves `.length` and element reads stays on the C stack, for at most 16 arguments that also fit the frame. For `arguments`, ordinary code must have built the shape of that length first, and `Array.prototype.values` must be a plain property. An exit builds one array for all live aliases after rooting all values.

### 11.6 Exits

A failed check writes the live registers into the frame that ordinary code would have, with the position of the failing instruction. Callers write their frames with the position after the call. Nothing is undone, because completed stores and fuel charges are final. Each function of the graph has a cold copy of its ordinary code that can start at any of those positions. The frames finish there, innermost first, at the native depth they have in ordinary AOT. At its first back edge a cold copy moves on to a second copy, which has the ordinary caches and starts at loop headers. A pause for fuel leaves the same frames for the next slice.

The stack limit counts every activation, also a closure that calls itself last, so `RangeError` comes at the same call as in ordinary code. Only calls that can recurse check the limit, and they leave room for the longest chain of other calls. An earlier version turned such calls into jumps and missed the limit.

### 11.7 Compile time

The graph is limited by C text: 30,000 bytes plus half of the module's ordinary C, not counting the first 3,200 bytes of each function. A body counts twice for its two copies, however many roots share it, and a copy that starts at loop headers counts 1.7 times. An indirect call reaches only the functions that are in the graph for another reason: adding every function it might reach put 273 of them behind four roots of a React bundle, 8.5% of its C. A root whose only calls are such calls gets no graph, since it would leave at nearly every one. Some scripts with 200 or more global functions refuse every entry for a reason not yet known, for example one with two classes of four methods and 200 small functions. They still pay for compiling the graph. The roots with more callees come first, then those with indirect calls, then module order, and a function that is left out runs as ordinary code. A build with several C files compiles the graph in one of them. Reports do not emit graphs.

## 12. Calls, captures and property access in ordinary code (2026-12-18)

On application code such as a React list, server rendering and an HTTP router, most time of ordinary AOT code went to the cost of simple operations: entering a function, copying its captured values and reading named properties. These changes make those operations cheaper for every function. They need no types and assume nothing about the program.

### 12.1 Register entries

Every compiled function has a body that Clang inlines into one `_run` function, and two ways in. The runtime calls the plain entry with a frame that is ready. Compiled code calls the `_reg` entry with the closure, `this` and up to four arguments in registers, and gets the value and the status back in registers. The caller writes the half of the next frame that describes the return: destination, argument count, saved PC, registers and caches. The callee writes the rest, because it knows its own register count. The frames array has one spare record, so the caller may write before the callee checks the limit.

A table of register entries per module, indexed by function id, replaces the load of `aot_fn` at a call site. The site checks that the value is a closure of the current module. A missing entry, as for natives, proxies, class constructors, interpreted functions and other modules, goes through `ibex_aot_reg_slow`, which has the same signature. The entry itself goes there when the stack, the depth or the fuel does not allow a direct start. Frames, fuel and the depth limit are the same as before. A frame has at least four registers, so a program of very small functions can fill the register stack up to three slots per call earlier.

The table is fixed when the module is built. A host that leaves `aot_fn` empty for a function keeps the runtime from entering its native code, but compiled callers still call it directly.

Calls with more than four arguments keep the older path.

Calls from compiled code through `map`, `some`, `call` and similar natives used to lose their fast path after 64 nested native frames. React server rendering nests deeper than that and gains 7 to 8% from keeping the fast path up to the limit of 256, which applies to every compiled call. Results, fuel and the depth of the `RangeError` do not change. On macOS ARM64 254 levels of `map` and `call` fit in a native stack of 192 KB, as before.

### 12.2 Captures are read where they are used

A function used to copy all its captured values to registers at entry. On the React list 84% of them were never read on the path that ran. A capture slot does not change after its closure is created, so a register that holds one capture for the whole function can be read from the closure at each use. It then needs no spills or reloads. Only cells and objects are decoded in place, because a function can read its captures in hundreds of places.

A register qualifies if its only definition is a capture load in the entry block, and neither a loop nor a call that takes its arguments from the frame reads it. Before the interpreter takes over a frame, for a fuel pause or a call that it has to finish, the skipped captures are written to the frame. Async functions and generators keep the copy at entry, and so do the copies of a function that resume after a graph exit.

### 12.3 Property access

The first cache entry of a read or a write of an own inline slot is checked with one 64-bit comparison of the shape, the entry kind and the cell kind. Large functions now have this check inline, with the store and the other cases in shared helpers. On Apple ARM64 those helpers preserve most registers, so a rare call does not make its caller save every live value. Other targets use the normal convention, because the runtime library may come from another compiler there.

A read such as `exports[key]` that finds a getter in the cache calls the getter directly instead of entering the runtime. Such a getter call is free of fuel, as in the interpreter. With limited fuel the read stays in the runtime, so a fuel slice never ends inside the getter. Without a limit an interrupt can still pause the program there, as it can in a getter behind `o.x`.

## 13. Where specialization paid off in five application studies (2026-12-22)

The strongest result came from keeping a group of typed-array operations
and calls together while preserving a way to resume the original code.
The [addition-order fix](0004-aot-native-compilation.rfc.md#ordered-typed-reductions)
is implemented. The timing results below describe isolated experiments
on an Ibex3 C11 development build. They measure opportunities for code
generation. No benchmark-specific fast paths ship with these results.

### 13.1. Edge legalization in Spatial

Delaunator inserts a point and flips nearby edges until the triangles
satisfy the Delaunay condition. A hand-lowered insertion loop ran in
0.83 ms versus 1.31 ms for compiled Bun 1.5.0. The full application
still took 3.37 times as long as Bun. The smaller `_legalize` helper
accounts for about 61% of the larger region's instruction savings.

A second experiment kept the guest unchanged and checked callee and
property identities, frame capacity and all 15 pairs of effective byte
ranges for the six typed views. Before each write it logged the previous
word and address, including changes to the edge stack. If a guard failed
or a guest charge would trigger a poll, it reversed the writes and let the
original body execute. A successful shortcut never crossed a poll.

**Check a field only on the path that needs it.** Requiring a warm
`_hullStart` cache entry on entry rejected every call on two alternate
inputs. The hull repair that reads it was rare enough to leave the
cache cold. Deferring that check restored the gain on both inputs.

| Whole application vs stock Ibex3 | Original | Alternate | Third |
|---|---:|---:|---:|
| Guarded legalization, fewer retired instructions | 27.80% | 26.94% | 26.49% |
| Guarded legalization, less warm time | 21.92% | 20.55% | 20.34% |
| Also specialize each RBush comparison, less warm time | 23.05% | 20.46% | 21.54% |

The last row comes from a separate paired comparison. Forcing rollback
after tentative writes in 163,726 calls preserved output and fuel.
The complete topology transcript matched Node on 20 cases. All 978
observed poll events on the original agreed with the control. The
experiment relies on verified guest code, coherent caches and exclusive
access between polls. A compiler still has to establish those conditions.

### 13.2. Call targets and the work behind a call

In a synthetic Float64Array sum, one callback was loaded before each
traversal. Adding an unused fifth function to the table while keeping
the index in 0–3 made the loop 4.72 times slower on Bun AOT canary
a4f705de7. Repeating the first function in that slot kept it fast.
A separate function with an identical body triggered the slowdown.
Testing the captured callee outside the loop and cloning the loop into
each known arm recovered the speed. The generic fallback still matters
when an entry is replaced.

The real RBush workload made 88,561 comparisons in 417 calls to
`quickselect` per batch. Checking the target at each comparison and
exposing the guarded property reads and subtraction saved about 1% of
warm time. Selecting the target just once used 0.24% fewer instructions
than checking each time but spent 1.31% more cycles on the original.
The incremental warm saving from the per-use version on top of edge
legalization was 1.03%, 0.56% and 0.77%. The middle interval included zero.

A separate MessagePack source experiment expanded direct numeric view
reads inside the decoder. It saved 0.52% of process instructions.
Expanding header handling alone saved 5.87%. Together they also exposed
the nested byte read, saving 10.62% on isolated decoding, 10.04% on
changed records and 4.97% on the full Protocols application in two runs.
Keep the original method lookup, exception order and position at a
failed read unless proofs allow removing them.

### 13.3. Allocation and string lifetime

- Passing the captured cell directly into a rooted child frame removed
  19,210 immediate async closures across 3,600 Hono requests, about
  171 bytes per request. Two runs saved 0.24–0.25% of instructions
  without a consistent warm-time gain.
- Returning parent-backed Latin-1 views starting at nine bytes had no
  clear timing benefit on Hono, PostCSS, Protocols or MiniSearch.
  Retaining 15 bytes from each of 200 distinct 49,152-byte strings
  raised peak footprint from 4.60 to 11.81 MB and exhausted an 8 MiB
  heap that handled copies. Populating cold ASCII cache entries
  independently saved 0.92–0.95% of instructions on PostCSS.

### 13.4. Measurement and numerical controls

Fresh processes ran in randomized paired blocks on a shared M1 Max with
Apple Clang 21 and Node 26.15. The first block was discarded. Guarded
legalization used ten retained blocks, the combined application twelve,
and the other primary comparisons twenty. Application warm times use
medians of the final ten of thirty batches. The separate decoder study
uses batches 2–30. Instruction counts cover the process. Small timing
effects on a shared machine warrant replication.

Floating-point cancellation invalidated an apparent 0.026 ms reduction.
Strict compiler flags alone did not prevent a forced vectorization or
interleaving hint from changing addition order. Omitting both hints for
loop-carried arithmetic allowed Clang to vectorize independent operations
while preserving the sequence of additions. On three programs across 28
fuel settings, the fix reduced mismatches against Node from 37 to zero
with all 84 fuel totals unchanged. The regression test is
`typed_reductions_keep_javascript_addition_order_across_chunks`.
