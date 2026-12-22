# LLP 0034: Zero-Dependency ES2025 Core Built-ins Pack (`Set` Methods, `Promise.try`, `Error.isError`, `RegExp.escape`, `Uint8Array` Base64/Hex, and `Iterator` Helpers)

**Type:** RFC
**Status:** Implemented (2026-12-10 on the unlanded `feat/llp-0029-brimstone` branch as `0029.003`; ported onto `main` `48d021bc` and renumbered 2026-12-17, because `main` assigned 0029 to the opt-in JIT RFC)
**Systems:** VM, Builtins, Collections, TypedArray, RegExp, Promise
**Author:** Charlie Cheever
**Implementer:** Antigravity / Charlie Cheever
**Date:** 2026-12-10
**Related:** LLP 0000, LLP 0003, LLP 0019, LLP 0021.005, LLP 0027

---

## 1. Problem Statement & Consumer

Modern TypeScript packages, web/AI SDKs, and coding-agent scripts targeted by **Exact3** and **`ibex-standalone` (`LLP 0019`)** increasingly rely on finalized ES2025 / Stage-4 built-ins shipped across Node 22+, Bun, V8, JSC, and SpiderMonkey, which `ibex3` lacked and explicitly skipped in `scripts/test262.mjs`:

1. **ES2025 `Set.prototype` set-algebra methods (7 methods):** `union`, `intersection`, `difference`, `symmetricDifference`, `isSubsetOf`, `isSupersetOf`, `isDisjointFrom` (full `GetSetRecord` Set-like protocol).
2. **ES2025 small static helpers (3 methods):** `Promise.try`, `Error.isError`, `RegExp.escape`.
3. **Stage-4 / ES2025 `Uint8Array` Base64 & Hex methods (6 methods):** `Uint8Array.{fromBase64,fromHex}` and `Uint8Array.prototype.{toBase64,setFromBase64,toHex,setFromHex}` (`base64`/`base64url`, `omitPadding`, `loose`/`strict`/`stop-before-partial`).
4. **ES2025 `Iterator` global constructor & `%IteratorPrototype%` helpers:** `Iterator` (abstract constructor subclassable via `class Sub extends Iterator {}`), `Iterator.from`, lazy `%IteratorHelperPrototype%` methods (`.map`, `.filter`, `.take`, `.drop`, `.flatMap`), eager methods (`.reduce`, `.toArray`, `.forEach`, `.some`, `.every`, `.find`), `%WrapForValidIteratorPrototype%`, and `Iterator.prototype.{constructor, [Symbol.toStringTag]}` getter+setter accessors.

---

## 2. Design (Finalized After Pass 1 + Pass 2 Panel Reviews)

### 2.1 Link-by-Use Placement (`SubsystemHooks` + `--aot-size` Trimming) & Exact VM Wiring

Every new built-in group lives behind an optional subsystem hook so `--aot-size` / `TINY_STD` binaries drop unused subsystems cleanly:

1. **`Set.prototype.*` (7 methods) — inside `COLLECTIONS_HOOKS` (`crates/ibex-vm/src/set_es2025.rs`):**
   - Bump `set_proto` initial `inline_cap` from `12` to `20` (`subsystems_init.rs:862`) so the 19 total properties fit inline with zero cold-boot overflow allocation and preserve `warm_set_add_slot` (`fast_paths_w18.rs:153`).
   - Uses a single `BuiltinId::SetEs2025Op` (`.length === 1` for all 7 ops) dispatched via `bound_cap` (`0..=6`), routed directly from `builtins.rs` through `COLLECTIONS_HOOKS.call_builtin` (un-underscoring `bound_cap` in `call_collections_subsys`).
   - **Cursor soundness:** walks `this` with a rooted `(clear_epoch, idx)` cursor (`SetCursor`), the same loop `Set.prototype.forEach` uses: the collection is re-read from its root on every step, so GC inside a user `other.has()` / `other.keys()` callback cannot leave a stale pointer, and `clear()` restarts the walk. The branch version used the GC-visible `ActiveCollCursor` from the Map/Set compaction RFC, which did not land; strong entries never compact on `main`, so the plain loop is sufficient.
2. **`Promise.try` — inside `PROMISE_HOOKS` (`crates/ibex-vm/src/promise_es2024.rs`):**
   - `BuiltinId::PromiseTry` (`.length === 1`), using `new_promise_capability`.
3. **`RegExp.escape` — inside `REGEXP_HOOKS` (`crates/ibex-vm/src/es2025_core.rs`):**
   - `BuiltinId::RegExpEscape` (`.length === 1`), operating on UTF-16 code points per ECMA-262 `EncodeForRegExpEscape`.
4. **`Error.isError` — tiny core method on `Error` (`intrinsics.rs:533`, `crates/ibex-vm/src/es2025_core.rs`):**
   - `BuiltinId::ErrorIsError` (`.length === 1`), checking the existing unforgeable VM-internal atom `"\0@error"` already installed by `make_error_with_proto` (including `DOMException`), `ErrorCtor`, and `AggregateErrorCtor`. Never unwraps `Proxy`.
5. **`Uint8Array` Base64 / Hex (6 methods) — inside `TYPED_ARRAY_HOOKS` (`crates/ibex-vm/src/uint8_encoding.rs`):**
   - Bump `uint8_array_proto` initial `inline_cap` from `4` to `8` (`subsystems_init.rs`).
   - Uses `BuiltinId::Uint8EncodingOp` dispatched via `bound_cap` (`0..=5`) directly through `TYPED_ARRAY_HOOKS.call_builtin`, installed strictly on `Uint8Array` and `Uint8Array.prototype` (NOT `%TypedArray%`).
   - **`descriptor.rs::fn_implicit_get` `.length` override:** `fromBase64`/`fromHex`/`setFromBase64`/`setFromHex` → `1`; `toBase64`/`toHex` → `0`.
   - **SharedArrayBuffer support:** Under `#[cfg(feature = "shared-memory")]`, branch explicitly on `(ab_hdr.flags() & FLAG_AB_SHARED) != 0` and read/write bytes through `typed_array_shared.rs`'s atomic copy layer (never broadening `resolve_buffer_ro`/`rw` to `EPT_KIND_BUFFER_SHARED`), charging VM fuel on large inputs.
6. **`Iterator` & `%IteratorPrototype%` Helpers — NEW optional `ITERATOR_HELPERS_HOOKS` subsystem (`crates/ibex-vm/src/iter_helpers.rs`):**
   - **Full lockstep C-ABI & sound trimming wiring (fixing Pass 2 4/5 panel consensus on `trim.rs` & `ibex-aot/src/lib.rs`):**
     - Add `pub iterator_helpers: Option<&'static IteratorHelpersHooks>` as field 8 of `#[repr(C)] pub struct SubsystemHooks` (`subsystems.rs`).
     - Export `pub extern "C" fn ibex_subsys_iterator_helpers() -> *const IteratorHelpersHooks` in `crates/ibex-aot-rt/src/lib.rs`.
     - Update the generated 8-field `IbexSubsystemHooks` C typedef + initializer in **`crates/ibex-aot/src/lib.rs:317-355`** in lockstep!
     - Add `pub iterator_helpers: bool` to `RequiredSubsystems` in `crates/ibex-aot/src/trim.rs` with **sound trigger logic**:
       - Always trigger on `"Iterator"`, `"from"`, `"take"`, `"drop"`, `"flatMap"`, `"toArray"`, or any dynamic escape (`globalThis`/`eval`/`Function`/`Reflect`/`Proxy`/`structuredClone`/`constructor`).
       - Also trigger if ANY of the shared Array/Iterator helper names (`"map"`, `"filter"`, `"reduce"`, `"forEach"`, `"some"`, `"every"`, `"find"`) appears in the module string pool **AND** the module has any iterator-producing source (any generator function `FUNC_FLAG_GENERATOR`, or any of `"values"`, `"keys"`, `"entries"`, `"matchAll"`, `"next"`, `"Symbol"`, `"iterator"`, `"Map"`, `"Set"`, `"RegExp"`). (And conservatively: if a helper name appears and dynamic `GetByVal` or unknown receiver is possible? Even simpler and **100% sound** per `trim.rs`'s zero-false-negative contract: trigger on ANY of the 13 names `"Iterator"`, `"from"`, `"map"`, `"filter"`, `"take"`, `"drop"`, `"flatMap"`, `"reduce"`, `"toArray"`, `"forEach"`, `"some"`, `"every"`, `"find"` — minimal arithmetic/JSON/CLI/parser programs without those names still dead-strip 100% of `iter_helpers.rs`, and `[1,2].values().reduce(...)` / `gen().find(...)` can NEVER break!)
   - **`%GeneratorPrototype%` inheritance:** `main` already allocates `gen_proto` under `%IteratorPrototype%`; this RFC additionally runs `ITERATOR_HELPERS_HOOKS.init` *before* that allocation, so installing the helpers causes zero `proto_epoch` bumps.
   - **Fix abstract `Iterator` constructor subclassing:**
     - Add `BuiltinId::IteratorCtor` to BOTH `BuiltinId::is_constructor` (`true`) and `BuiltinId::requires_new` (`true`) in `builtin_ids.rs` (`.length === 0`).
     - Handle `BuiltinId::IteratorCtor` explicitly in `ibex_slow_construct` (`slow_calls.rs`), `builtin_reflect_construct` (`es2024_ops.rs`), and `construct_native_builtin` (`object_es2024.rs`): throw `TypeError` if `newTarget === Iterator` or direct call; otherwise allocate an ordinary object inheriting from `newTarget.prototype` (or return `live_this` on `super()`).
   - **Multiplexed `BuiltinId::IteratorHelperOp` (`bound_cap` `0..=18`) routed directly from `builtins.rs` through `ITERATOR_HELPERS_HOOKS.call_builtin`:**
     - Explicit `bound_cap`-keyed `.length` table in `descriptor.rs::fn_implicit_get`: `Iterator.from` / `.map` / `.filter` / `.take` / `.drop` / `.flatMap` / `.reduce` / `.forEach` / `.some` / `.every` / `.find` / `set constructor` / `set [Symbol.toStringTag]` → `1`; `.toArray` / `next` / `return` / `get constructor` / `get [Symbol.toStringTag]` → `0`.
     - Install `Iterator.prototype.constructor` and `Iterator.prototype[Symbol.toStringTag]` as **getter+setter accessor properties** (`alloc_accessor_pair` + `PROP_ACCESSOR | PROP_CONFIGURABLE`, implementing `SetterThatIgnoresPrototypeProperties`).
   - Store `%IteratorHelperPrototype%` and `%WrapForValidIteratorPrototype%` as hidden internal slots on `base_iter_proto` (`inline_cap = 20` when `iterator_helpers` hook is present, `4` otherwise). The slots are reserved during `init_intrinsics` and the two prototypes are allocated lazily on first helper / `Iterator.from` use (frozen on creation under `--lockdown`), so cold boot does not pay for them.

---

## 3. Budgets, Test262 Unskipping & Withdrawal Gate

- **Remove the 7 newly implemented feature-flag skip entries from `scripts/test262.mjs`** (`uint8array-base64`, `iterator-helpers`, `set-methods`, `Promise.try`, `promise-try`, `RegExp.escape`, `Error.isError`) in the same commit.
- **Per-component measurement:** Measure stripped binary delta and `empty.ibc --print-boot-ms` before/after + `--aot-size` trimmed binary size (including a trimmed test for `[1,2].values().reduce(...)` and a trimmed non-iterator arithmetic binary).
- **Hard caps:**
  - Total stripped `target/release/ibex3` delta `<= +45 KiB`.
  - Cold boot (`empty.ibc --print-boot-ms`) regression `<= 3%` (`<= +8 µs`).
  - Zero new third-party dependencies; all source files `<= 1,500` lines (`caps.mjs`).

---

## 4. Verification & Measurement Plan

1. **Differential conformance vs. Node (V8)** (normal, `--lockdown`, `IBEX_GC_STRESS=1`, `IBS0` snapshot roundtrip, `--aot-size` trimmed build, and `--features shared-memory` for `Uint8Array` SAB views):
   - All 7 `Set.prototype` methods (Set-like records, `-0`/`+0`/`NaN`, `size: Infinity`, `IteratorClose`, mutation & compaction during `other.has()` / `other.keys()`, `.length === 1`).
   - `Promise.try`, `Error.isError` (including `DOMException`, `Object.create(Error.prototype)`, `Proxy`), `RegExp.escape`.
   - All 6 `Uint8Array` base64/hex methods (`base64`/`base64url`, `omitPadding`, `loose`/`strict`/`stop-before-partial`, `{ read, written }`, detached/read-only/non-`Uint8Array` errors, `SharedArrayBuffer` views, exact `.length`).
   - `Iterator` + all helpers (`Iterator.from`, `.map/.filter/.take/.drop/.flatMap/.reduce/.toArray/.forEach/.some/.every/.find`, infinite generator `(function*(){...})().map(...).take(5).toArray()`, re-entrancy `TypeError`, `IteratorClose`, `new Iterator()` `TypeError`, `class Sub extends Iterator {}`, `Reflect.construct(Iterator, [], Sub)`, `Iterator.prototype.{constructor, [Symbol.toStringTag]}` getters/setters, exact `.length` & `.name`).
2. **Performance & Size Gate:**
   - Measure `empty.ibc --print-boot-ms` (15 samples), `bench/run.mjs`, `bench/real-apps.mjs`, stripped `ibex3` size, and `--aot-size` trimmed binary size before & after.

---

## 5. Measured Results

### 5.1 Port onto `main` `48d021bc` (2026-12-17, Apple Silicon macOS)

- **Tests:** all 5 suites in `crates/ibex-vm/tests/llp0034_es2025.rs` pass (normal, `--lockdown`, `IBEX_GC_STRESS=1`, `IBS0` snapshot roundtrip). `tests/conformance.mjs` `83/83` and `tests/real-libs.mjs` `5/5` (both also under `IBEX_GC_STRESS=1`), `tests/test262-core.mjs` `107/107`.
- **Upstream test262 (`tc39/test262` `01b74227`):** `34316/34331` before, `35055/35070` after. All 739 newly run tests pass; the 15 failures are the same 15 as before.
- **Spec fixes made during the port** (22 upstream tests failed on the branch code):
  - `%IteratorHelperPrototype%.return` on a suspended-yield helper stays "executing" while the underlying iterators close, so re-entrant `next()` / `return()` throws `TypeError`.
  - `Iterator.prototype.{take,drop}` reject finite limits above `2^53 - 1` with `RangeError` and close the underlying iterator.
  - `Iterator.prototype.drop` uses `IteratorStep` and never reads `value` of dropped results.
  - `Promise.try` follows the current text: call `callback` first, then `PromiseResolve(ctor, result)`, or reject a new capability on an abrupt completion.
  - `Uint8Array.prototype.setFromBase64` writes the chunks decoded before a `SyntaxError`.
- **Binary size (default `--release`, `target/release/ibex3`):** `3,253,072 → 3,335,728 B` (`+80.7 KiB`, `+2.5%`). This exceeds the `<= +45 KiB` cap in §3 and was accepted on landing.
- **Binary size (`--profile release-size`, `target/release-size/ibex3`):** `2,102,512 → 2,152,304 B` (`+48.6 KiB`, `+2.4%`), measured on `c0838cd2~1` and `c0838cd2`. Also above the `+45 KiB` cap, by `3.6 KiB`.
- **`--aot-size` dead-stripping (same two commits, `ibex3c --aot-size`):** an arithmetic loop that uses none of the pack is `2,334,008 → 2,334,000 B`, so a program that does not use the pack pays nothing. A generator pipeline using `map` / `filter` / `take` / `reduce` links to `2,417,456 B`, `81.5 KiB` more than the arithmetic binary.
- **Cold boot (`empty.ibc --print-boot-ms`, 200 interleaved runs each, two sessions):** median `+6 µs` both times (`0.205 → 0.211 ms`, `0.215 → 0.221 ms`; `+2.8%` to `+2.9%`).
- **Layout-sensitive test:** `object_alloc_spread_fastpaths::regexp_ctor_cache_four_way_parity_gc_and_low_misses` bounds `BID_REGEXP_LIT_TEST` slow calls. `regexp_ctor_cache` hashes string heap addresses, and the extra boot allocations shift them (`23 → 54`); padding the test script with 0–11 unrelated strings moves the count between `8` and `55` on the same build. The bound moved from `< 50` to `< 100`; a Rust/C hash mismatch sends all 288 calls slow.

### 5.2 Original branch measurements (vs. `748be3f`, 2026-12-10)

- `--profile release-size` (`opt-level = "z"`): `~+34 KiB`; default `-O3`: `+80.7 KiB`.
- `--aot-size` dead-stripping: a minimal arithmetic trimmed binary (`1,996,384 B`) is `65 KiB` smaller than an Iterator-helper-using one (`2,062,912 B`).
- Cold boot, 40 interleaved rounds: `0.212 → 0.222 ms` locked, `0.166 → 0.176 ms` unlocked.
