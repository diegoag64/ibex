# LLP 0001: ibex3 VM Architecture

**Type:** RFC
**Status:** Active
**Systems:** Core, VM, Heap, Bytecode, Compiler, Seam, CapSec
**Author:** Charlie Cheever
**Date:** 2026-12-02
**Revised:** 2026-12-02 (Pass 2 finalization from Astra, Fable, and blind Gemini: in-cage headers + 64-bit external backing pointers for >16 KiB payloads and dropped segment fallback; single C interpreter source with macro-selected `musttail`/`switch` dispatch; minimal flat CFG/SSA IR from Phase 1 with split op-count/dispatch gate attribution; lazy per-function `.ibc` verification on first call; `HostArena` copy-on-promotion lifecycle; strictly 1-byte ASCII/Latin-1 + 2-byte UTF-16 strings; complete shared intrinsic-graph hardening; unified resource-budget contract across interpreter, native built-ins, and `libregexp` port. Earlier: Pass 1 revisions from Astra, Fable, Grok 4.7, and blind Gemini.)
**Related:** LLP 0000

## Summary

This RFC specifies the proposed architecture for **ibex3**, Exact3's JavaScript and TypeScript VM, and the phased execution plan to prove it meets or beats pinned Hermes (`hermes-v260318099.0.4`, HBC 99, compressed pointers enabled) on boot time, execution time, and resident memory before investing in the full ECMAScript built-in tail.

**Why a fresh Rust VM instead of forking Hermes?** Forking Hermes keeps Exact3 tied to a large C++ codebase, per-platform CMake/ICU release bundles, and a permanent patch stack, gives poor agent legibility, and forces C++/JSI glue across Exact3's Rust data layer. The Hermes performance bar is the **entry fee**; a Rust-native, agent-legible VM with direct Rust/Contract data sharing, built-in capability-security invariants, and a relocatable snapshotable heap is the prize.

Core design choices:

1. **Interpreter-first (opt-in JIT, LLP 0029); AOT `.ibc` bytecode + single C dispatch kernel.** Compact variable-width wire bytecode (mmap-able, OTA-shippable, header-validated eagerly at load and instruction-verified lazily per function on first call, executed directly without predecoding) driven by **one single C interpreter source** whose dispatch macro compiles to Clang `[[clang::musttail]]` (with `#if __has_attribute(preserve_none)`) on `arm64`/`x86-64` and to a portable `switch` loop for `wasm32`/reference builds — zero dual-language hot-path duplication, checked directly with `static_assert` layout parity, Clang ASan/UBSan, `IBEX_GC_STRESS=1`, and Lean 4 differential testing.
2. **64-bit NaN-boxed register `Value` + 32-bit `SmallValue` heap slots from Phase 1.** Registers hold uniform `f64`/NaN-boxed 64-bit values; heap slots hold 32-bit `SmallValue` (compressed pointer / 29-bit Smi / immediates / boxed double, matching Hermes's default 64-bit `HermesValue32` layout) paired with unboxed `PackedDouble` arrays. Baking 32-bit slots and store GC-safepoints in from Phase 1 avoids a Phase 2 VM rewrite to hit Hermes RSS.
3. **Contiguous iOS-safe compressed-pointer cage (`cage_base + offset32`, required heap cap) + external backing for >16 KiB payloads + STW generational GC.** A page-aligned reservation sized to the realm's required `max_heap_size` (64–256 MiB, no mandatory 4 GiB VA reservation and no incompatible non-contiguous 4 MiB segment fallback) holds GC cell headers and small objects (≤ 16 KiB). All >16 KiB payloads (`ArrayBuffer`, large strings, large tables) are small in-cage GC header cells pointing via 64-bit pointer to GC-swept external Rust allocations (never copied, serialized by content in snapshots).
4. **Hidden classes + 4-entry PICs + complete override-safe intrinsic hardening.** Lockdown hardens the **entire shared intrinsic graph** (global bindings, constructors, namespace objects like `Math`/`JSON`, and prototypes) with an `immutable_prototype` flag that rejects direct prototype mutation while allowing derived objects to assign shadowing own properties (avoiding the ECMAScript override mistake). Prototype-chain PICs always keep their epoch check.
5. **Memory-safe Exact3 Contract/Rust seam + 1-byte/2-byte strings.** Eagerly materialize small flat Contract rows into bump-allocated, pre-shaped ordinary JS objects. Keep strings strictly **1-byte (ASCII/Latin-1) or 2-byte (UTF-16)** inside the VM (SIMD ASCII scan wraps pure-ASCII Rust UTF-8 strings zero-copy via `HostArena`, transcoding only non-ASCII UTF-8 to UTF-16). `HostArena` uses **copy-on-promotion**: zero-copy `(ptr, len)` with zero finalizers in the nursery, copying surviving strings into old-gen GC storage (and promoting surviving large `ArrayBuffer`s to owned external-payload handles) at minor GC / turn end so arenas release deterministically with zero UAF and zero pinning leaks.
6. **Oxc frontend + minimal flat CFG/SSA IR compiler from Phase 1.** Compiler and interpreter evolve together from Phase 1 on a minimal flat CFG/SSA IR (basic blocks, Mem2Reg, local/loop numeric & TDZ propagation, copy-prop/DCE, linear-scan coalescing regalloc), avoiding a Phase 2 middle-end rewrite; Phase 1 exit gate attributes compiler op-count ratio and interpreter speed separately.
7. **Unified resource-budget contract + ported `libregexp` + deferred `eval`.** One resource-budget contract covers the interpreter, native built-ins, register stacks, shape/IC tables, external payloads, and RegExp (via a Rust port of QuickJS `libregexp` with cooperative polling/allocator hooks + SIMD `memchr` literal prefilter, link-by-use). Runtime `eval` shares `ibex-compile` behind an optional feature flag in Phase 3.

## 1. Lessons from prior art

| Source | What we take | What we improve or avoid |
|---|---|---|
| **Hermes** (`hermes-v260318099.0.4` / Static Hermes line: `HermesValue.h`, `SmallHermesValue.h`, `CompressedPointer.h`, `HadesGC.h`, `HiddenClass.h`, `Interpreter.cpp`, `BytecodeList.def`, Hermes memory modes) | Variable-width AOT register bytecode with constant literal buffers (`NewObjectWithBuffer`, `NewArrayWithBuffer`); 64-bit NaN-boxed register values + 32-bit `HermesValue32` heap slots (enabled by default on 64-bit builds via `HERMESVM_ALLOW_COMPRESSED_POINTERS=ON`); generational bump-pointer nursery + cheap young-gen write barrier; lazy property-map creation ("map stealing"); iOS-safe non-4GiB memory reservations. | Classic Hermes's `GetById` IC is monomorphic (1 entry), causing a ~1.75× cliff at 2 shapes; `Call1`–`Call4` copy arguments; C++ computed-goto still spills registers across slow paths; Hades concurrent barriers add complexity unnecessary off the UI thread. We target 4-entry PICs, zero-copy register-window calls, `musttail` + `preserve_none` pinned-register dispatch, and STW generational GC. |
| **Bun / JavaScriptCore** (`JSCJSValue.h`, `LowLevelInterpreter64.asm`) | Pinned hardware registers (`PC`, `frame`, `cage_base`, `ic`, `vm`); zero-copy caller/callee frame windows; clean frame/IC/slow-path seams for optional future tier-up; fast SIMD string/JSON ops. | No mandatory JIT tiers and no dual-arch hand-written assembly interpreter (JSC only sustains LLInt via its `offlineasm` DSL). |
| **V8** (`ptr-compr-inl.h`, `elements-kind.h`, `bytecodes.h`) | `ElementsKind` array lattice (`PackedDouble`, `PackedValues`, `HoleyValues`, `Dictionary`) so numeric loops never box doubles into 32-bit heap slots; clean feedback side tables separate from immutable bytecode. | No mandatory 4 GiB process-global aligned cage (fails iOS default entitlements per VM); register ISA over pure accumulator to cut interpreter dispatch count. |
| **`expo/exact3` LLP 1189** | Confirmed that shape-aware Contract/Rust sharing beats JSON by >10×; AOT bytecode + launch snapshots beat Hermes HBC on cold start; §12 prototype confirmed contiguous bump arenas, zero-copy register windows, flat closures, and uniform-double registers close the microkernel gap. | `#![forbid(unsafe_code)]`, `match` dispatch, handle-table + 16 KiB committed-page overhead, single-generation GC, and naive compiler output (~4.5× extra instructions) missed Hermes badly on Zod/Effect throughput and RSS. |

## 2. Target platforms, pinned comparator, and performance bars

### Platforms
- **Primary targets:** `aarch64-apple-ios`, `aarch64-apple-darwin`, `aarch64-linux-android`, `x86_64-unknown-linux-gnu` (CI and benchmark host).
- **Portable target:** `wasm32` (uses the portable Rust interpreter backend when needed; web host continues using the browser's engine by default).

### Pinned comparator
- **Primary comparator:** **`hermes-v260318099.0.4`** (commit `d412d3bd851278712c20cca25d094e32641a0465`, HBC 99, `hermesc -O`, compressed pointers / `HermesValue32` enabled) — the exact Hermes release Exact3 currently ships.
- In Phase 0 we also verify whether a newer Static Hermes / Hermes V1 release supersedes it for Exact3 and record both in the benchmark ledger if different.

### Reference benchmarks and bars

The product bar in [rules/RULES.md](../rules/RULES.md) is **≤ 1.0× Hermes** on boot time and execution time, measured on identical JS/TS source bodies and pinned CPU:

| Bar | Workloads | Target vs. pinned Hermes |
|---|---|---|
| **Cold boot (J8)** | Realm creation + load AOT bytecode + first checked answer (small, 512-string, and 1,400-string modules; with and without launch snapshot) | **≤ 1.0× Hermes HBC** (target ≤ 0.7× with template intrinsics + mmap bytecode) |
| **Tight / polymorphic loops (J1)** | 8,192 dot products over 1, 2, and 4 object shapes (compiled from source) | **≤ 1.0× Hermes** on all shapes |
| **Contract/Rust seam (J2)** | 512 & 4,096 six-field rows in, out, and full transform | **≤ 1.0× Hermes HostObject** and **< 1.0 ms** each way at 4,096 rows |
| **JSON & strings (J3)** | 1 MiB & 4 MiB `JSON.parse` / `JSON.stringify` round trips | **≤ 1.0× Hermes** (SIMD-accelerated) |
| **Allocation-heavy libraries (J4, J5, J6)** | Zod schema validation (10k records), Effect generators (10k steps), Marked Markdown render (~200 KB) — run in the **shipped hardened profile** | **≤ 1.0× Hermes** throughput, **≤ 1.2× Hermes** peak RSS above process baseline |
| **Typed arrays (J7)** | 16 MiB `Uint8Array` fill + reduction | **≤ 1.0× Hermes** (SIMD-accelerated) |
| **Binary size** | Stripped `arm64` core VM (without parser/`eval`/`Intl`/`RegExp`) | **< Hermes lean archive** (target ≤ 1.5 MB core; optional units link-by-use) |

Compare the opt-in JIT with JavaScriptCore in Bun and V8 in Node using `bench/run.mjs --engines ibex3,ibex3-jit,bun,node`. Report cold boot separately from timed execution. Repeat with `--warmup 20` to check sensitivity to tiering. Use `bench/real-apps.mjs --jit --bun` for application execution and process wall time (LLP 0032 §8).

The separate three-application suite measures elapsed execution time on deterministic inputs. Run
`node bench/run.mjs --apps --engines ibex3,node,bun --samples 5` to compare
identical JS and check every engine against the expected digest. Each fresh
process warms up twice and times eight iterations. Include `ibex3-jit` in the engine list to measure the opt-in JIT too.

| Workload | Timed work |
|---|---|
| `exact3-shop-page` | Parse eight 24-product GraphQL pages, append the products, format card data and rebuild keyed two-column rows. The fixture follows the [Exact3 shop helpers](https://github.com/expo/exact3/blob/6af62003e042e6ef7ee85559199fc510be8125cb/apps/shop/helpers.contract). |
| `server-access-log` | Parse 2,048 JSON log lines, normalize request paths, aggregate by method and route in a Map and serialize the report. |
| `server-position-feed` | Filter 1,024 vehicle fixes for 12 polling windows and serialize their coordinates and metadata as GeoJSON responses. |

`node bench/real-apps.mjs --only edge-api-hono --bun` exercises Hono routing and
middleware with in-memory requests. Each response must retain its body when
middleware sets headers. The digest includes the total body length.

Run `node bench/v8-v7.mjs --samples 3` for the upstream V8 suite score. The
runner fetches the sources at V8 tag 3.29.81, compiles them as a classic script,
and runs the official warm-up, timing and scoring in fresh interpreter
processes with a 512 MiB heap cap. Pass `--source-dir /path/to/v8/benchmarks`
to use a local copy. `IBEX3_BIN` and `IBEX3C_BIN` select the binaries for
before/after comparisons. The [M1 Max measurements](../bench/results-jitless-m1max.json)
record the V8-v7 scores, application timings, engine versions, build profiles,
and sample counts.

## 3. Core VM architecture

### 3.1 Value representation: 64-bit register `Value`, 32-bit heap `SmallValue`

**Register value (`Value`, 64-bit NaN-boxed):**
- Numbers have one representation in registers: IEEE-754 `f64` (all NaNs canonicalized to quiet NaN `0x7ff8_0000_0000_0000`, `-0.0` preserved).
- On the macOS arm64 interpreter, shift the binary64 bits left once and compare the unsigned result with the shifted infinity encoding. Values above it map to the canonical NaN. A packed object slot has tag zero, so an object read can combine its offset directly with the register object tag.
- `raw < 0xfff9_0000_0000_0000` → `f64` number (one unsigned compare guards arithmetic).
- Immediate tags (`0xfff9`..`0xfffb`): `Empty` (hole/TDZ), `Undefined`, `Null`, `Bool`, `Symbol(u32)`, `BuiltinId(u32)`, `HostCap(u32)` (unforgeable capability handle).
- Heap pointer tags (`0xfffc`..`0xffff`): `String`, `BigInt`, `Object`, `Cell` — lower 32 bits hold `HeapPtr32` (byte offset from `cage_base`, 8-byte aligned).

**Number spellings (2026-12-15).** Static numeric keys, runtime string conversion and compact JSON output use the same `zmij_ecma` decimal formatting rules (LLP 0008 §1.2). For JSON, keep the small integer path and write other finite numbers from a stack buffer. Nonfinite values become `null`. The JIT uses the same formatter for its bounded fixed-point path and checks it against the independent value crate in tests (LLP 0032.002 §2.1).

The value crate keeps an independent conversion for `toExponential()` without a precision. Among equally close shortest decimals that round back to the number, use the even final digit. For a normal binary fraction at a nonnegative decimal scale, an exact tie leaves one factor of two in the denominator after scaling. Rust's shortest scientific formatting can choose the larger odd digit. In that case lower it by one. At exact powers of two, verify that the lower spelling still rounds back because the interval can be narrower on that side.

**Heap slot value (`SmallValue`, 32-bit, from Phase 1):**
- Object property slots, `PackedValues`/`HoleyValues` array slots, and closure environment cells store 32-bit `SmallValue` (matching Hermes's `HermesValue32` default on 64-bit):
  - Low 3 tag bits (free because all heap cells are 8-byte aligned): `Object`, `String`, `BigInt`, `BoxedDouble`, `SmallInt` (signed 29-bit integer, `[-2^28, 2^28 - 1]`), `Cell`, `SymOrCap` (bit 3 distinguishes symbols and host capabilities), `Immediate` (empty, undefined, null or boolean).
  - The C interpreter expands the three consecutive pointer tags (`Object`, `String`, `BigInt`) with one range check and a table of register tags. A second table maps bounded immediate payloads to register values. Unknown immediates decode as `Empty`. `BoxedDouble` loads the 8-byte `f64` from the cage.
  - For `Object`, `String`, `BigInt` and `Cell`, bits 3 through 31 encode an unsigned aligned offset. Expanding a slot must preserve bit 31 without sign extension. The [C and Rust parity test](../crates/ibex-vm/tests/c_abi_parity.rs) checks both sides of that boundary and the largest aligned offset without dereferencing any of them.
  - A fresh nursery closure can initialize consecutive captures directly from the following `SetClosureUpval` instructions, starting at slot zero. Publish the closure register first so a reference to the destination sees the new closure. Aligned pointer values map to `SmallValue` tags by the low two bits of the register tag. With JIT stubs installed, the nonallocating packer can also initialize small integers and immediates. This path cannot allocate and the container is young. On any other value, closure or slot, fill all remaining slots with `undefined` before dispatching the unconsumed instruction. The regular handler can then box doubles and run GC safely.
  - In JIT builds on SSE2 hosts with installed stubs, `GetUpvals` can test sixteen compact tags at once. Mask the three low bits of each slot before packing the tags into bytes. Expand the four groups only when all sixteen slots hold objects or cells. The first unsupported group and any tail go through the four-lane decoder. Set `IBEX_JIT_NO_WIDE_CAPTURES=1` to start with four lanes. For objects and cells, the low tag bits select the register tag and are cleared from each offset. When a group also contains small integers, arithmetic shift by three sign-extends each 29-bit integer for exact conversion to a double. Duplicating the pointer mask across both halves of each register selects the correct representation independently for each lane. A group of objects, cells and compact symbol or host capability IDs can also expand together. For each ID, shift the unsigned slot right by four and copy bit 3 into bit 47 of the symbol tag to distinguish capabilities. Keep the pointer offsets and tags for object and cell lanes. A mix of IDs with integers, boxed numbers or other tags takes the ordinary fallback. All four tags must pass before any store. When at least four captures are present, let a final group of four overlap the preceding group to cover a short tail. The immutable input for this instruction is separate from the destination registers. The ordinary decoder starts at the first lane of an unsupported group, including any overlap, or at the beginning for fewer than four captures. It expands pairs of captured pointers (including `Cell`) using an eight-entry tag table, then decodes remaining captures individually with a fast path for small integers.
  - On macOS arm64 the JIT-less interpreter can expand four contiguous captures together when every slot holds an object, a cell or a small integer. The tag check covers the whole group before the register writes. A group containing another tag and any trailing slots use the scalar decoder.
  - An ordinary non-Smi `f64` store allocates a 16-byte `BoxedDouble` in the bump nursery. Treat every heap store (`PutById`, `PutByVal`, `PutEnv`) as a potential GC safepoint. A [guarded AOT record update](0031.020-record-number-storage.rfc.md#revised-ownership-boundary) may reuse an exclusive nursery cell, including when its new payload is integral.
  - Numeric arrays (`PackedDouble`) store raw unboxed `f64`s directly in their backing buffer so numeric loops never allocate `BoxedDouble`s.

### 3.2 iOS-safe heap cage and stop-the-world generational GC

**iOS-safe contiguous virtual address cage (`cage_base + offset32`):**
- Reserve a contiguous, **page-aligned** virtual address range sized to the realm's **required** `max_heap_size` (e.g., 64–256 MiB, committing physical pages on demand) — **never** a mandatory 4 GiB aligned reservation (which fails iOS default VA entitlements) and **no** non-contiguous 4 MiB segment fallback (which breaks single-instruction decompression).
- Decompression is **one instruction** using addition (`add x0, x_base, w1, uxtw` on `arm64`; `lea rax, [r_base + rcx]` on `x86-64`), with `cage_base` pinned in a register by the `musttail` kernel.
- **Large payloads (> 16 KiB):** All >16 KiB variable payloads (`ArrayBuffer` backing stores, large strings, large `Array`/`Map`/`Set`/dictionary buffers) are represented by a small **in-cage GC header cell** holding a 64-bit pointer to an external Rust allocation, tracked on a GC-swept external-payload list (never copied, never fragmenting the cage, serialized by content in snapshots).
- Fixed cage regions:
  - `[0, TEMPLATE_END)`: small per-realm intrinsic template block (~16–32 KiB copied from a static template at realm creation in ~2–5 µs, trivially supporting per-realm identity, optional host shim window, and Test262 mutable mode).
  - `[TEMPLATE_END, NURSERY_END)`: contiguous bump-pointer **young generation (nursery)** (e.g., 512 KiB–4 MiB, demand-paged).
  - `[NURSERY_END, cap)`: **old generation** (two-semi-space compacting copy collector for small ≤ 16 KiB cells; see `crates/ibex-heap/src/gc.rs`).

**Stop-the-world generational GC & unified memory accounting:**
- **Minor GC (nursery):** Fast bump allocation (`ptr = bump; bump += size; if bump > limit { slow_alloc() }`). Precise Cheney copying evacuation into old gen; dead short-lived objects cost zero work.
- **Major GC (old gen):** Stop-the-world two-semi-space copying compaction when old-gen live bytes pass `max(2 × live, live + 512 KiB)` or before exceeding the hard byte cap; sweeps unmarked external >16 KiB payloads (`ExternalPayload`) and runs transitive `WeakMap`/`WeakSet` ephemeron fixpoint marking.
- **Write barrier:** Single unsigned range check on the container offset: `if unlikely((obj_off - TEMPLATE_END) >= NURSERY_SIZE && is_nursery_ptr(val)) { record_remembered(obj_off); }`. Writes to young-gen objects never fire the barrier.
- **Rooting:** Contiguous JS register stack scanned directly; Rust slow paths currently use an indexed handle stack (`VmRoots::handles`) verified continuously by `IBEX_GC_STRESS=1` (collect at every allocation) and Clang ASan/UBSan on the shipping C kernel, upgraded to type-checked `Handle` / `RootScope` / `&'a Vm` borrowed views + persistent `HostRoot`s in LLP 0005.001.
- **Unified byte cap & snapshots:** **All** realm-attributable memory — committed cage pages, external >16 KiB payloads, register stack, shape/IC tables, `HostArena` live bytes, and native built-in / `libregexp` working memory — counts against one hard realm byte cap (clean `OutOfMemory` containment). Turn-boundary snapshots evacuate the nursery (promoting/flattening any `HostArena` strings), serialize live cage bytes + realm tables, and serialize external payloads by content.

### 3.3 Object model, hidden classes, and inline caches

- **Hidden classes (`Shape`):** Immutable transition tree in a dense per-realm array indexed by 32-bit `ShapeId`.
  - Inline slot capacity fixed by root shape (object literal count, constructor instance shape, or 4 inline slots for `{}`), with an overflow `SmallValue` array beyond inline capacity.
  - Hermes-style lazy property map + map stealing on transition; dictionary mode past 64 properties or non-tail deletion.
  - Class flags pack `dictionary_mode`, `has_index_like_props`, `may_have_accessor`, `frozen`, and `immutable_prototype` into one byte.
- **Polymorphic inline caches (PICs):**
  - Per-function side table (`IcSlot`): inline **4-entry polymorphic cache** (`[(ShapeId, u32 slot_or_proto_info); 4]`), falling back to a small realm-wide megamorphic cache before slow lookup.
  - **Prototype-chain hits ALWAYS validate `proto_epoch`** (one load + compare): even when the cached holder is an immutable intrinsic, an intermediate mutable prototype could acquire a shadowing property, so holder immutability never skips the epoch check.
  - Absent-property reads cache `(receiver_shape, proto_epoch)`.
- **Arrays (`ElementsKind`):** `PackedDouble` (raw unboxed `f64`s), `PackedValues` (`SmallValue`), `HoleyValues`, `Dictionary`.
  - In JIT builds, `SharedSmis` gives each literal its own array header over an immutable dense store of immediate integers (LLP 0032.003 §2.3). The header length can be shorter than the store. A write, deletion of a present element or length increase first makes a private copy of the visible prefix. Whole-store replacement can skip the copy. A snapshot materializes private stores before saving.
  - A sequential write completing a pre-sized `HoleyValues` array of at least 256 slots can recover `PackedDouble`. The interpreter and native store helper route the final numeric write through `array_set`. It checks every slot for a Smi or boxed double and excludes arrays with indexed property descriptors. One attempt per backing store (recorded in `SmallValueArrayCell.pad`) bounds scans across repeated length changes.
  - Recovery uses a non-collecting allocation within a quarter of the initial nursery size and the byte budget. When the nursery is nearly full the VM may place the pointer-free double backing directly in the old generation. The VM copies numbers before swapping storage, preserves flags, and records the write barrier. Clamp the remaining inline allocation window after the barrier because a direct old-space allocation or a remembered entry can consume headroom without advancing the nursery cursor. Stress collection or allocation failure leaves the completed write in its existing representation.
- **Strings (strictly 1-byte ASCII/Latin-1 or 2-byte UTF-16):** Compact header (`is_two_byte`, length in code units, cached hash) + inline bytes (≤ 16 KiB), external >16 KiB payload pointer, rope/cons concatenation (flattened lazily), or nursery `HostArena` 1-byte ASCII slice. Keeping strictly 1-byte and 2-byte encodings inside the VM guarantees $O(1)$ UTF-16 indexing, matches `libregexp` directly, and avoids $O(N^2)$ UTF-8 indexing cliffs; SIMD (`NEON` / `SSE2` / `AVX2`) accelerates ASCII checks, UTF-8→UTF-16 transcoding at the seam, search, and JSON.

### 3.4 Bytecode ISA and `musttail` dispatch

- **Wire & execution format (`.ibc` v2, direct variable-width execution, lazy per-function verification):**
  - Compact IBC v2 container (4-byte packed string directory + suffix/overlap + lex-locality string storage, deduplicated SLP literal templates, varint-packed function headers, ULEB128/zigzag delta debug line tables filtered to observable PCs) and 147-opcode variable-width register ISA (8-bit opcode + 8-bit registers + narrow 8-bit/16-bit operand/branch encodings `0x70..=0xA2`, fused `GetUpvals`, `JTypeOf`/`JTypeOf8`, `ThrowError`/`ThrowError8`, `IterOpen`/`IterNext`/`IterClose`, `RequireObject`, `GetByIdx`/`PutByIdx`, `JNullish`/`JNotNullish`, `CallThis0/1/2`, `DefineOwn`, and whole-module `optimize_layout` frequency-sorting & branch relaxation).
  - Mmap-able directly with zero parsing and zero load-time instruction decoding (protecting cold boot and code RAM).
  - A grouped capture load reads its source, destination and count once. After any vector and paired pointer loads, the remaining lanes expand small integers, object offsets and cell offsets directly into registers. Other tags use the shared value decoder. The JIT entry follows the entire group.
  - **Two-stage verifier:** File header, section bounds, and table sizes are verified eagerly at load (`O(1)`). Each function's instruction stream (jump targets, register bounds, constant/IC/function indices, handler ranges, 36-entry `CallBuiltin` allowlist including `IterRest=575`) is verified **lazily on first call** via a `verified` flag on `FunctionCode` (or verified eagerly at OTA install time) so cold boot pays zero cost for uncalled functions.
- **Single-sourced C dispatch kernel (`IBEX_USE_CGOTO` computed-goto / `switch` macro) — zero dual-language hot-path duplication:**
  - **One C interpreter TU** (`crates/ibex-vm/src/dispatch.c` + `#include`d handler slices `dispatch_{arith,obj,call,shared}.inc.c` inside `ibex_dispatch_enter`) owns the hot-path handlers (PIC lookup, `SmallValue` unpack/pack, bump alloc, write barrier, register-window calls, `ElementsKind` fast paths, zero-alloc `ibex_try_iter_next_raw` iterator stepping), with `static_assert` compile-time checks verifying exact struct/offset parity with Rust's `#[repr(C)]` types:
    - On Clang/GCC `arm64` & `x86-64`: dispatch compiles as a single computed-goto (`IBEX_USE_CGOTO`) function keeping `vm`/`ip`/`regs`/`cage`/`ics`/`budget` pinned in registers with zero per-op prologue/epilogue (superseding the Phase 0 `[[clang::musttail]]` prototype in production `dispatch.c`, with the 256-entry jump table and opcode macros generated into `OUT_DIR/ibex_isa_gen.h` from `ibex_bc::spec::OPCODE_SPECS` per LLP 0005.002).
    - On x86-64 with Clang or GCC, align `ibex_dispatch_enter` to 64 bytes. Changes to unrelated functions otherwise move hot handlers within instruction cache lines and change the measured cost of both interpreter and JIT runs (LLP 0032 §8.17). In Linux x86-64 JIT builds use 4,096-byte alignment to keep offsets within the code page stable when adjacent JIT helpers change size. The speed effect depends on the processor and dispatcher body. The linker may insert up to 4,032 additional bytes before the entry.
    - In Linux x86-64 JIT release builds, ask Clang to align basic blocks with no fallthrough predecessor to 64 bytes when it supports `-mllvm=-align-all-nofallthru-blocks=6`. Apply this only to `dispatch.c`. Helper translation units and size profiles keep their original flags. This changes code placement without introducing extra bytecode operations or a runtime switch. Measure again after dispatcher or toolchain changes. Set `IBEX_JIT_NO_DISPATCH_ALIGN=1` at build time for the original layout.
    - In that aligned Clang build, request `-mllvm=-tail-dup-indirect-size=32` when supported. This lets LLVM duplicate longer tails ending in an indirect jump. More handlers can have separate branch prediction history for the next opcode. Measure after toolchain or handler changes because register allocation and layout also change. Set `IBEX_JIT_NO_DISPATCH_DUP=1` at build time to omit only this request. Disabling dispatch alignment also disables this request.
    - In the same aligned build, request `-mllvm=-likely-branch-weight=9` when supported. A single opcode can see many receiver types and cache states. On Clang 18 this gives `__builtin_expect` a 9 to 1 bias in `dispatch.c`, down from 2,000 to 1. Clang can keep more alternative paths near their handlers. Check the size of `ibex_dispatch_enter` and paired application timings after changing the handlers or compiler. Set `IBEX_JIT_NO_DISPATCH_WEIGHT=1` at build time to keep the compiler's default weight. Disabling dispatch alignment also disables this request.
    - In the aligned Linux x86-64 JIT release build, request `-mllvm=-tail-dup-size=12` when supported. This lets LLVM copy short shared instruction sequences into their predecessors. The separate limit for indirect jumps stays at 32. With Clang 18 on the 450b, `ibex_dispatch_enter` shrank from 149,559 to 148,721 bytes and its indirect jump count rose from 546 to 561. Across 228 paired rounds, summed CPU time for the ten applications fell 0.59% at the median. MiniSearch took 0.22% more CPU time. Recheck both the application mix and individual workloads after layout changes. Set `IBEX_JIT_NO_DISPATCH_TAIL=1` at build time to omit only this request.
    - On `wasm32` / portable builds: the exact same C source compiles with the dispatch macro expanding to a standard `switch` loop.
    - For `ToBoolean`, dispatch checks the unsigned interval from `Empty` through `true` first. The four zero-payload values are `Empty`, `undefined`, `null` and `false`. Only `true` has a nonzero payload among the valid values in this interval. Numbers, symbols, host capabilities and heap values keep their separate rules.
    - In Linux x86-64 JIT builds the interpreter handles consecutive `Mov` instructions without an indirect branch between moves. A four-iteration inner loop lets Clang unroll the copies while the outer loop handles longer runs. Each write precedes the next read, even for overlapping registers. A branch can still enter at any move. The verifier guarantees a successor, and moves have no fuel charge or safepoint. Dispatch resumes at the first other opcode.
    - When `LoadCell` reads a small integer, write the exact double to its destination first. If the next instruction compares that same register with a signed byte using strict equality or inequality, test the integer directly. For either branch width, dispatch the fallthrough or a taken forward target. A taken zero or negative displacement still enters the comparison handler for the normal backedge charge and pause. All other cell values keep the ordinary decoder.
    - A cached string load followed by a long `JStrictEq` against its destination can skip the comparison dispatch when the operands differ. The handler writes the destination before reading either operand, uses the VM's string equality rules and skips only a fallthrough. Taken jumps retain normal fuel accounting.
    - The interpreter can follow a chain of object reads after a global cache hit on an own inline or overflow slot. Each short named read must use the previous destination as receiver and hit an own inline data slot in the first cache entry. For a closure, follow its current properties object. Check the shape, capacity and object tag at every step. Write each result to its bytecode register before continuing. A miss resumes at that read, including for accessors and primitive results. These hits cannot call guest code, collect or consume fuel.
    - `RequireObject` can read successive `GetById8` fields of the same ordinary object. Each first cache entry must match its shape and name an own data slot within the live inline capacity. Decode objects, null and small integers in order. Publish each value before continuing and stop after overwriting the receiver. Other cases resume at the first unread instruction so a getter observes all earlier reads and runs once. These hits cannot call guest code, collect or consume fuel.
    - In a macOS arm64 build with JIT support, the interpreter can execute up to two adjacent numeric `Add` operations after `LoadOne`. Store the one first. Read both live inputs before each write, use the normal binary64 addition and NaN canonicalization, and dispatch the first unprocessed instruction if either input needs coercion. Each addition remains a valid jump target. These operations have no safepoints or fuel charges.
    - In the same build, `LoadThis` stores its result before checking the next opcode. If it is `GetById8`, advance the instruction pointer to that read and enter the shared property handler with its own cache index and successor. Preserve the actual receiver operand, getter charge, exception site and resume address (LLP 0030.002 §4.3).
    - On macOS arm64, builds at optimization level 3 with or without JIT support ask Clang to keep handler tails separate and to duplicate indirect-branch tails up to 32 LLVM machine instructions. This gives the branch predictor distinct dispatch sites. Clang must support both options. C profile generation and profile use retain their own layout settings. Measure together with the shared narrow property read (LLP 0030.002 §4.3) after compiler or handler changes.
    - Verified directly with Clang ASan/UBSan, `IBEX_GC_STRESS=1`, Hermes/Test262 differential testing, and Lean 4 executable core-ISA differential testing ([LLP 0002](./0002-formal-verification-with-aristotle.rfc.md)).
    - Targeted `global_asm!` is reached for only if a specific hot handler loses to Hermes in Phase 2 profiling.
- **Zero-copy call frames:** Contiguous register stack (accounted against the realm's resource budget, with explicit depth limit); caller places arguments at the top of its live register window so callee's `frame_regs` starts directly on the arguments; fixed 32-byte `CallFrame` header. On entry the interpreter fills the remaining registers with `undefined`. Fixed-width stores can overlap within this range and preserve supplied arguments and adjacent frames.
- **Specialized opcodes:** `AddN`/`SubN`/`MulN`/`DivN`, fused compare-and-branch (`JLess`, `JLessN`, `JStrictEq`, `JNotStrictEq`, `IncAndJLess`), short calls (`Call0`–`Call4`), `GetById`/`PutById` with 8-bit IC slot index, `NewObjectWithBuffer`/`NewArrayWithBuffer`, `GetEnv`/`PutEnv`.
- **Unified resource-budget contract (interpreter + native built-ins + RegExp):** Back-edge and call-entry checks decrement a budget register (~1 cycle/iteration), **and** expensive native built-ins (loops in `Array`/`String`/`JSON`, `libregexp` execution, and optional runtime `eval`) cooperatively poll the same interrupt/budget hook and charge temporary working allocations to the realm's byte cap.
- **Optional JIT.** The `jit` feature and explicit runtime installation enable compilation from verified bytecode. Interpreter and native code share register windows, module-local inline caches and slow paths. LLP 0029 §3 covers lifetimes, roots and deoptimization. LLP 0032.003 §2.3 covers loop entry and fuel.

### 3.5 TypeScript frontend and AOT compiler (`ibex-compile`)

- **Literal branch threading.** On a fallthrough edge carrying a boolean, null or undefined into a shared block, the bytecode compiler can bypass forward branches with known outcomes. It stops at effects and back edges. A retained comparison uses a known singleton operand and the compiler checks that each skipped register write is dead on every exit. Other incoming paths keep the original block.
- **String switches.** For switches with at least twelve clauses, all case tests literal strings, and at least three distinct UTF-16 lengths, test for a primitive string before reading its length. Search the lengths with integer bytecode, then compare exact strings within the matching group in source order. The case bodies retain their original fallthrough order. Use ordinary comparisons when the search temporaries exceed the register window.
- **Oxc frontend from Phase 1:** `oxc_parser`, `oxc_semantic`, and `oxc_transformer` parse full ES2024+ and strip/lower TypeScript in pure Rust.
- **Compiler IR (`ibex-compile`):** Currently lowers Oxc AST into a compact label-relaxation bytecode IR (`crates/ibex-compile/src/ir.rs`) with scope/capture analysis, constant folding, property CSE, move forwarding, numeric loop specialization (`AddN`/`IncAndJLessN`), and `NewObjectWithBuffer`/`NewArrayWithBuffer` literal packing; remaining ES2024 source-text rewrites are replaced with AST-direct IR lowering in LLP 0005.003.
  - **Compiler optimization Wave 1 (implemented 2026-12-02, Codex):** Fuse comparisons in conditional branches. For `a > b` with a proven primitive operand, evaluate `a` then `b` and emit `JLess b, a`. Two potentially observable coercions retain the original comparison order. The compiler can also preserve repeated data-property reads in a basic block across temporary-register reuse, invalidating at calls, stores, deletes, and control edges; coalesce result moves and delete dead initial loads. Inline immutable top-level function declarations with one small return expression (cost ≤24), parameter-only references, and no calls, closures, `this`, or `arguments`. Keep `opaque(...)` call and allocation boundaries; return-value proofs may specialize numeric sums without removing those calls.
  - **Counted loops and captures:** Hoist an array's binding and length only after proving its identity, lack of escaping aliases, and absence of length-changing writes during the loop, including nested functions. Emit `IncAndJLessN` for numeric counters with no body writes. Capture a `for (let ...)` iteration binding by value only when nested functions capture it in the body and every write is in the owning loop's update; header captures and body/nested writes retain per-iteration cells. A singly declared local or module `var` or function can be captured by value when it is initialized directly in the body, every capturing closure is created afterward, and no write or direct eval can change the binding. An eagerly hoisted function is initialized before the body statements run. Propagate immutable primitive `const` literals (`number`, `boolean`, `null`, `undefined`, short `string` ≤ 128 B) directly at read sites instead of capturing them as upvalues whenever static TDZ analysis proves initialization completes before any read or reachable closure executes (while preserving live-binding/TDZ cells for `export const` module getters). Arrows capture lexical `this` only when their body or a nested arrow uses it. Full canonical answers and opcode-shape regressions run in the compiler tests alongside the independent execution oracle.
  - A generic `for` with an ordering or equality comparison keeps the test at the loop header and jumps back to that test. The JIT uses this shape to find counted loops and stack drains, including the fallback after a numeric guard. Other conditions use a single branch back to the body on success, with an initial jump to the test. A missing or statically true condition enters the body directly. A `continue` targets the step, which clones captured iteration bindings and evaluates the update before the next test.
  - **Hoisted declarations.** TDZ checks, closure creation and constant propagation share the earliest reachable position of each function declaration. Propagate positions iteratively so a chain of sibling functions uses no recursive calls. Classic JSX implicitly reads its local `React` factory, so treat that declaration as reachable on entry and propagate this to its callees. Defer closure creation to the declaration only when no earlier use is possible.
  - **Calls through local aliases.** A local or module binding initialized directly from a function declaration can share its inlining decision when both bindings have one declaration, neither is reassigned, and all reads of the alias follow initialization. Check nested callers with the same earliest-reach analysis used for constant propagation. Parameter-only leaves may include optional property reads. Evaluate arguments, including unused extras, before reading a property in the inlined body.
  - **Spilled captures (2026-12-12).** Large functions store some captured bindings in private one-element arrays. Initialize the frame array with internal `ArrayPush` instructions, placing spilled captures first and local slots in index order after them. This creates own elements without passing compiler storage to inherited setters when lockdown is disabled. Read a private box once on entry under the same immutability and use checks as a register cell. Keep the original box when a child closure captures the binding. Mutable bindings, temporal dead zones, imports, exports and resumable functions keep their existing loads.
  - **Phase 2+ passes (layered onto the same IR as J4/J5 profiling demands):** General LICM and inlining, accessor-aware CSE, `async` state-machine lowering, and IBC v2 density passes (contiguous upvalue hoisting + `GetUpvals` fusion, `typeof` branch fusion, redundant constant-load dedup, constant-branch folding + DCE, `LoadThis` hoisting, loop-compressed spilled-frame prologues, small-loop-body duplication gate, wide-atom fallback, JSX props `NewObjectWithBuffer` packing, and dead-atom pruning).
- **Optional runtime `eval` (Phase 3):** Linked behind a Cargo feature (`eval`) invoking the same pure-Rust `ibex-compile` crate; apps that don't use `eval` link zero compiler bytes.

## 4. Contract and Rust data-sharing seam

Exact3's Contract data layer (`exact_plan::Value` / `Shape` — `Number`, `Bool`, `String`, `Unit`, `Option<T>`, `List<T>`, `Record<Vec<(String, Shape)>>`) crosses into `ibex3` without JSON serialization and with memory-safe lifetimes:

- **Batch/arena-level ownership (`HostArena`) with copy-on-promotion:** A Contract call or collection window registers one `HostArena` on the turn holding the Rust refcount for that batch's backing strings and byte buffers.
  - At the seam, a SIMD ASCII scan (~20+ GB/s) wraps pure-ASCII Rust UTF-8 strings **zero-copy** as 1-byte external nursery cells pointing into `HostArena` (**zero per-cell `Arc`s, zero nursery finalizers**), while transcoding only non-ASCII UTF-8 strings directly into 2-byte UTF-16 GC strings.
  - **Copy-on-promotion (eliminating UAF and whole-arena pinning):** When minor GC evacuates the nursery (or at turn end before releasing the turn's `HostArena`), any *surviving* `HostArena`-backed string is copied into normal old-gen GC string storage, and any *surviving* large `ArrayBuffer` is promoted to an owned external-payload handle. The `HostArena` then releases deterministically at turn end with zero dangling pointers and zero memory pinning!
- **Eager pre-shaped flat rows (default for small records like J2):** Registering a Contract `Shape::Record` pre-builds its `ShapeId` in the realm. Incoming flat rows (e.g., J2's 4,096 six-field rows) bump-allocate directly into ordinary nursery JS objects with that `ShapeId` (~50 µs total!) and `HostArena` zero-copy ASCII strings. This gives true native `GetById` PICs, ordinary mutation, and zero COW machinery.
- **Laziness at the cursor boundary:** Windowed collection cursors yield pre-shaped row objects on demand per step rather than materializing an entire table up front. *(Lazy `RecordView` is in `NOT-DOING.md` unless a wide unread-field workload measures slow.)*
- **Answers back to Rust:** Read directly by slot index from the JS object's known `ShapeId` (falling back to property lookup if shape changed), validating types by field path with zero JSON text.

## 5. Capability security invariants (Phase 1)

Designed into the VM core from day one with **0% overhead** on normal JS execution:

1. **Complete shared intrinsic-graph hardening (override-safe Exact3 profile):**
   - Realms initialize intrinsics from a tiny (~16–32 KiB) static template into `[0, TEMPLATE_END)`.
   - After any optional host shim/polyfill window, `lockdown_intrinsics()` hardens the **entire shared intrinsic graph** — built-in global bindings (e.g., `Object`, `Array`, `Error`, `Promise`, `JSON`, `Math`, `Reflect`), constructors and their static methods (e.g., `Object.freeze`, `Object.defineProperty`), namespace objects, and built-in prototypes — so one module cannot replace `Object.freeze` or monkey-patch a constructor to intercept another module's genuine capabilities.
   - Built-in prototypes carry an `immutable_prototype` flag that **rejects all direct writes, definitions, deletions, and prototype changes on the prototype itself**, while **`[[Set]]` on derived objects creates shadowing own properties** (avoiding the ECMAScript `OrdinarySetWithOwnDescriptor` override mistake so `this.name = "ZodError"`, `obj.toString = fn`, and `proto.constructor = Sub` work in strict modules without slow SES accessor shims).
   - User-frozen objects (`Object.freeze`) retain standard ECMAScript `writable: false` semantics; an explicit mutable-intrinsics mode supports Test262 runs that mutate globals. **All Exact3 library benchmarks (Zod, Effect, Marked) run and are tested in the shipped hardened profile.**
   - Realm bootstrap installs the legacy `String.prototype.trimLeft` and `trimRight` properties before lockdown. Each holds the same function object as `trimStart` or `trimEnd`, respectively. Marked 4.3 uses `trimRight` to tokenize lists.
2. **Capability-free `globalThis` + unforgeable `HostCap` values:** No I/O, network, storage, or secret API sits on `globalThis`. Capabilities enter modules solely as lexical/parameter bindings carrying opaque, unforgeable `HostCap(u32)` handles owned by the Rust host; permission checks happen once at the Rust host-call boundary.
3. **No ambient mutable built-in state:** Exclude legacy mutable statics (`RegExp.$1`–`$9`, `Function.prototype.caller`) and route clock/PRNG/locale through the realm's host trait.
4. **Scoped `eval` by construction:** Direct `eval` (Phase 3) sees only the caller's lexical scope; indirect `eval` and `new Function` see only the capability-free `globalThis`.

Exact3's grant manifest format and host capability families stay outside the VM in Exact3's host layer.

## 6. Verifiability and agent-friendliness

- **Always-on (zero or near-zero hot-path cost):** Lazy per-function `.ibc` bytecode verifier; unified realm resource budget (cage + external payloads + stacks + tables + native/RegExp polling); deterministic host trait (clock/PRNG/locale); relocatable `offset32` cage snapshots.
- **Formal verification in Lean 4 + Aristotle ([LLP 0002](./0002-formal-verification-with-aristotle.rfc.md)):** Machine-checked proofs (asynchronous, off the 60s gate) for `Value`/`SmallValue` tag disjointness, `.ibc` verifier soundness, `HostCap` unforgeability & `immutable_prototype` soundness, generational GC/write-barrier completeness, and PIC equivalence, plus executable Lean 4 core-ISA differential testing.
- **Test / agent / debug modes (off in production hot paths):**
  - **Direct C kernel sanitization:** Clang ASan/UBSan + `IBEX_GC_STRESS=1` + `static_assert` Rust↔C layout checks on the shipping C kernel.
  - **Oracle differential testing:** Test262 and Exact3 workloads run differentially against pinned Hermes, QuickJS-ng, Bun (JSC), and Node (V8).
  - **Structured VM inspection:** Machine-readable JSON diagnostics (`disasm`, `inspect-heap`, `profile-ic`, `bench-compare`) for autonomous agents.

## 7. Phased implementation plan and exit gates

### Phase 0 — Benchmark harness & architecture lock (now)
- Stand up the Rust workspace (`Cargo.toml`) + Lean 4 `formal/` package and reproducible benchmark harness (`bench/`) comparing against pinned Hermes (`hermes-v260318099.0.4`, `hermesc -O`), QuickJS-ng, Bun (JSC), and Node (V8) on idle pinned hardware (`expo-build-450a`).
- Validate the page-aligned sized `cage_base + offset32` reservation on iOS entitlement constraints and lock the `musttail` dispatch kernel design.

### Phase 1 — Prove the core + CFG/SSA compiler beats Hermes
- Build together so the ISA is shaped by real compiled code:
  - Sized `cage_base + offset32` heap + external >16 KiB payload list + STW generational GC (`ibex-heap`)
  - 64-bit register `Value`, 32-bit `SmallValue` heap slots (with store safepoints), `PackedDouble` arrays, 1-byte/2-byte strings, hidden classes, 4-entry PICs (with kept epoch checks), complete override-safe intrinsic hardening (`ibex-vm`)
  - Compact `.ibc` wire format + lazy per-function verifier (`ibex-bc`)
  - Single C interpreter source (`musttail` / `switch` macro) with `static_assert` Rust↔C parity + unified resource-budget helper hooks
  - Oxc frontend + minimal flat CFG/SSA IR compiler (`ibex-compile`)
  - Lean 4 + Aristotle Targets 1, 2, 4 (`formal/`)
- **Phase 1 Exit Gate (real JS/TS source, same source into `ibex3c` and `hermesc -O`, with separate compiler vs. interpreter attribution):**
  - **Cold boot:** `boot-empty`, `boot-512str`, `boot-1400str` ≤ 1.0× Hermes HBC (target < 3.0 ms, < 5 MiB RSS).
  - **Runtime binary size (`ibex3`, stripped):** < 1.5 MiB (vs. Hermes 6.94 MiB).
  - **Dynamic op-count ratio vs. `hermesc -O`:** ≤ 1.25× on J1 and core micro-ops (attributing compiler quality explicitly).
  - **Execution & RSS:** J1 (1/2/4 shapes), core micro-ops (`m-loop`, `m-call*`, `m-alloc-*`), and `j4-schema` (in the shipped hardened profile) all pass **≤ 1.0× Hermes** execution time and **≤ 1.2× Hermes** peak RSS, with `IBEX_GC_STRESS=1` and ASan/UBSan green.

### Phase 2 — Split gates for compiler, Contract seam, and core JS
Split into three independent gates so each subsystem can fail and be fixed on its own:
- **Gate 2A (Compiler & Core JS):** Complete core ES built-ins (`Object`, `Array`, `String` with SIMD, `Number`, `Math`, `Map`, `Set`, `Error`, `Promise`, generators, `async`/`await`, modules) + SSA optimization passes (CSE, LICM, generator lowering); **J1, J4 (real Zod), and J5 (Effect)** pass in the hardened profile at **≤ 1.0× Hermes** time and **≤ 1.2× Hermes** RSS.
- **Gate 2B (Contract/Rust Seam):** Build `ibex-seam` (`HostArena` with copy-on-promotion, eager pre-shaped rows, zero-copy ASCII strings / COW `ArrayBuffer`s, cursors); **J2** beats Hermes HostObject and clears **< 1.0 ms** each way at 4,096 rows.
- **Gate 2C (SIMD Built-ins & Core Conformance):** SIMD `JSON`, `TypedArray`/`ArrayBuffer`, Test262 runner, and Lean 4 Targets 3, 5, 6; **J3 (JSON)** and **J7 (TypedArray)** hit **≤ 1.0× Hermes** and core Test262 ledger is green on Linux x86-64 and Apple arm64.

### Phase 3 — Spec tail, ported `libregexp`, optional `eval`, snapshots, and Exact3 integration
- Integrate a Rust port of QuickJS `libregexp` (with cooperative poll/allocator hooks matching the unified resource-budget contract) + SIMD `memchr` literal prefilter as a link-by-use unit (**J6 Marked ≤ 1.0× Hermes**).
- Complete remaining ES spec features (`Proxy`/`Reflect`, `BigInt`, `WeakMap`/`WeakSet`/`WeakRef`/`FinalizationRegistry`, `Date`, link-by-use `Intl`) and push Test262 conformance.
- Wire optional, link-by-use runtime `eval` / `new Function` sharing `ibex-compile`.
- Wire turn-boundary snapshots, build-time launch snapshots, and Exact3's capability-grant host layer onto the Phase 1 `HostCap` hooks.

## 8. Deterministic resumable fuel (`crates/ibex-vm/src/fuel.rs`)

To support frame-budgeted UI execution, exact regression-testable operation costs, and bit-identical session replay across heterogeneous CPUs, `ibex3` implements **deterministic, resumable fuel accounting** directly in `VmState` and `dispatch.c`:

- **Two zero-overhead modes:**
  - `fuel_enabled = false` (default): `dispatch.c` keeps a large sentinel `fuel_budget_left` on the loop counter so normal execution pays zero branching overhead.
  - `fuel_enabled = true`: hosts grant a finite budget (`vm.set_fuel_budget(n)`); `dispatch.c` charges backward jumps (including `rel <= 0` self-loops), function calls, and native/RegExp/microtask steps monotonically and tracks exact `vm.fuel_spent()`.
- **Clean pause & resume:** When the budget reaches zero at a bytecode safepoint, `dispatch.c` flushes `fp`, `cur_ip`, and remaining budget and returns `DISPATCH_OUT_OF_FUEL`. `Vm::exec_main_with_fuel` returns `RunOutcome::OutOfFuel { spent }`, preserving the live call stack, registers, and heap across arbitrary host pauses; `vm.resume_with_fuel(additional)` resumes execution from the exact suspended instruction. On any terminal outcome (normal return, uncaught exception, OOM, or verifier error), `reset_paused_frames()` clears suspended frame state cleanly.
- **Unified budget coverage:** Microtask queue draining (`promise.rs`) charges fuel before popping each job, and RegExp backtracking (`regexp_exec.rs`) polls step budgets cooperatively so neither microtask loops nor pathological regexes can starve a frame.
- **Getter entry.** An ordinary object’s cacheable JavaScript getter reached through `GetById` or `GetLength` costs one call tick on both a cache fill and a cache hit. Enter the getter through the same call machinery so a pause preserves the getter and its caller even if a collection just invalidated the cache.
- **Constructor entry.** A direct `Construct` of a JavaScript closure costs one call tick regardless of how its receiver was allocated. The interpreter and AOT helpers charge when entering a prepared frame. On a cold call or allocation miss, `ibex_slow_construct` charges before re-entering the VM through `construct_closure`. This keeps garbage collection timing from changing the cost of the same JavaScript calls.
- **Closure entry through `Function.prototype.call`.** A callable JavaScript closure in the current module costs one entry tick on both the first and later calls. Verify a cold target after lookup without repeating the lookup. A pause at entry retains the receiver, arguments and caller continuation.
- **Array method forwarding.** When `Function.prototype.apply` or `Reflect.apply` forwards a dense argument list to a native array callback method, charge one tick per supplied argument before running any callback. Keep the charge on a throw. If the fast path declines, Rust's `apply_arg_count` owns the charge.
- **Proxy calls.** When a call instruction reaches a Proxy whose `apply` trap is a closure of the same module, the dispatcher enters the trap like an ordinary call: one unit on entry, whether the trap came from the cache or from a lookup. On a miss, `ibex_slow_begin_proxy_apply` resolves the trap and packs its arguments before the frame is pushed, so a pause at entry keeps both and never repeats a handler getter. The interpreter and AOT share `ibex_begin_proxy_call` and stop after the same effects for any hard budget, up to the native call depth limit that AOT applies to every call. A Proxy without such a trap adds no charge of its own.
- **Other native targets of apply.** The same per-argument cost covers non-collecting C helpers, including `String.fromCharCode` and `Array.prototype.push`. Check the fuel reserve and stack limit before invoking the helper. Record the original argument count once on success, even when the push changes the source length. A helper that declines leaves the charge to Rust. A restartable call with too little fuel keeps its partial grant until the list fits. If reading the length or building an outer argument list already had effects, finish under the bounded overdraw rule in LLP 0005.001, Tier 3.

On the JIT-less macOS arm64 interpreter, a verified getter returning its receiver or an existing packed element of a captured array can return directly after the usual stack check. It pays one entry tick. With one tick left, the VM enters the getter frame so a pause retains its stack and continuation. Holes, indexed properties, AOT functions and GC stress take the ordinary call path.

## 9. Final verification results (2026-12-02)

Measured on `expo-build-450a` (pinned CPU 2, 5 samples, commit `49f8a72`, full ledger in [bench/results-final-450a.json](../bench/results-final-450a.json)):

| Metric / Workload | `ibex3` | Hermes | QuickJS-ng | Bun (JSC) | Node (V8) | `ibex3` vs Hermes |
|---|---:|---:|---:|---:|---:|---:|
| **Binary size (stripped)** | **0.87 MiB** | 6.94 MiB | 1.37 MiB | 88.46 MiB | 116.85 MiB | **8.0× smaller** |
| `boot-empty` | **2.37 ms (3.0M)** | 4.61 ms (9.1M) | 2.40 ms (3.1M) | 16.02 ms (31.5M) | 22.84 ms (43.9M) | **1.95× faster, 3.0× less RSS** |
| `boot-1400str` | **2.79 ms (3.3M)** | 5.21 ms (9.3M) | 6.03 ms (3.7M) | 17.65 ms (31.4M) | 26.07 ms (50.0M) | **1.87× faster, 2.8× less RSS** |
| `j1-4shape` | **2.35 ms (3.1M)** | 6.20 ms (9.9M) | 9.40 ms (4.5M) | 1.30 ms (41.6M) | 0.85 ms (52.8M) | **2.64× faster, 3.2× less RSS** |
| `j3-json-1m` | **3.23 ms (10.4M)** | 6.00 ms (19.4M) | 21.33 ms (10.6M) | 3.56 ms (44.0M) | 6.28 ms (52.6M) | **1.86× faster (beats Bun & V8)** |
| `j4-schema` | **7.93 ms (6.0M)** | 22.33 ms (15.1M) | 39.67 ms (6.9M) | 4.35 ms (75.1M) | 3.82 ms (61.5M) | **2.82× faster, 2.5× less RSS** |
| `j5-gen` | **1.69 ms (4.9M)** | 2.33 ms (12.9M) | 4.67 ms (3.1M) | 1.14 ms (45.3M) | 1.00 ms (52.5M) | **1.38× faster, 2.6× less RSS** |
| `j6-marked` | **0.69 ms (6.5M)** | 2.67 ms (13.3M) | 4.67 ms (3.9M) | 0.71 ms (37.0M) | 0.68 ms (47.8M) | **3.87× faster (beats Bun)** |
| `j7-u8-16m` | **106.53 ms (34.8M)** | 803.33 ms (41.1M) | 1107.00 ms (19.1M) | 13.31 ms (88.1M) | 17.64 ms (114.4M) | **7.54× faster, 1.2× less RSS** |
| All 21 workloads | **21/21 wins** | — | **21/21 wins** | **21/21 lower RSS** | **21/21 lower RSS** | **Clean sweep** |
| Gate 2B (`ibex-seam`, 4,096 rows) | **0.883 ms in / 0.766 ms out** | — | — | — | — | **Both < 1.0 ms** |
