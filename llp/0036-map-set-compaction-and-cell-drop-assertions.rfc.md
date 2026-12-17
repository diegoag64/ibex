# LLP 0036: Bounded-Memory `Map`/`Set` Compaction and GC Cell Drop Assertions

**Type:** RFC
**Status:** Implemented (2026-12-10 on the unlanded `feat/llp-0029-brimstone` branch as `0029.001`, after Pass 1 + Pass 2 blind 5-seat panel review by Neon, Fable, Astra, Opus, Grok; ported onto `main` `14877c89` and renumbered 2026-12-17, because `main` assigned 0029 to the opt-in JIT RFC. §6 lists what the port changed.)
**Systems:** Heap, VM, Collections, Snapshots, JIT
**Author:** Charlie Cheever
**Implementer:** Antigravity / Charlie Cheever
**Date:** 2026-12-10
**Related:** LLP 0003, LLP 0007.016, LLP 0024.001, LLP 0032.003, LLP 0034

---

## 1. Problem Statement

### 1.1 Unbounded `Map` / `Set` `entries` growth under delete churn

`Map` and `Set` keep insertion-ordered entries in `CollectionCell::entries` (a `SmallValueArrayCell`; stride 2 for maps, 1 for sets) and mark a deleted entry `SmallValue::EMPTY`. `ensure_entries_cap` compacted dead slots only for `WeakMap` / `WeakSet`. For a strong collection it doubled the array every time it filled, dead slots included.

A steady-state collection of size `K` under `set`/`delete` churn therefore grew without bound, and the common LRU eviction idiom `map.delete(map.keys().next().value)` also rescanned the ever-longer dead prefix on every eviction. On `main` before this change, 100,000 evictions over a 1,000-entry map took 1.5 s.

### 1.2 No compile-time guard against `Drop` glue on GC cells

The moving collector copies cells with `memcpy` and discards dead ones without running `Drop`. Nothing stopped a cell struct from gaining a field that owns host memory.

---

## 2. Design

### 2.1 Zero-Bloat Slot-Forwarded Tombstones + Pre-Evacuation Major-GC Chain Collapse

#### A. `FLAG_COLL_HAS_ITER` (header bit 13 on `Map` / `Set` cells)

The flag is set whenever a JS iterator or a native cursor (§2.2) is opened on the collection: in `make_iterator_obj`, in every C path that builds an iterator, in the x86-64 baseline JIT's inline `map.keys()`, and in `ActiveCollCursor::push`.

- **Flag clear.** When `ensure_entries_cap` needs room and at most half the capacity is live, it compacts `entries` in place with no allocation. If at most a quarter is live and the capacity exceeds 16 slots, it moves to a smaller array instead. Either way it resets `hash_table` and `pad`.
- **Flag set.** Whenever `entries` is replaced (compaction, 1:1 growth, or `clear()`), the old array is retired in place as a tombstone that forwards to the new one. `collection_clear` is fallible for this reason: it allocates a fresh 8-slot array.

`ibex_try_coll_grow_and_insert_fast` returns to Rust when a growing collection is iterated or at least half dead. `ibex_try_coll_clear_fast` returns to Rust when the collection is iterated.

#### B. Iterator layout and tombstones

A built-in iterator object keeps four inline slots:

| Slot | Content |
|---|---|
| 0 | target (`undefined` once exhausted) |
| 1 | entry index, an SMI (the physical slot is `index * stride`) |
| 2 | kind, an SMI; bit 8 marks exhaustion |
| 3 | for Map/Set, `SmallValue::from_cell(entries)`: the entries cell the index refers to. `undefined` when the collection had no entries cell at creation, and after exhaustion. SMI 0 for Array/String. |

Slot 3 replaces the 28-bit `clear_epoch` SMI that `main` kept there. Every fast path steps only while `slots[3] == (collection.entries | STAG_CELL)`; any mismatch goes to `resolve_entries_cursor` in Rust.

A tombstone is the retired `SmallValueArray` with `FLAG_ENTRIES_TOMBSTONE` (bit 13) set. `slots[0]` holds the replacement entries cell, and `pad` gives the kind:

| `pad` | Kind | Index mapping |
|---|---|---|
| 0 | compact | `slots[1..len]` is an occupancy bitmap, 28 bits per SMI; the new index is the number of set bits below the old index |
| 1 | grow | unchanged |
| 2 | clear | 0 |

`resolve_tombstone_chain` walks the chain to the live array. The walk has no hop bound (§6).

#### C. Major GC: same-cycle collapse and flag clearing

`collect_major_inner` first asks the roots to collapse native cursors. Then, before it scans the slots of any object, `collapse_iter_obj_before_scan` re-points an iterator's `(slots[3], slots[1])` at the live entries array. No retired array is copied, so a chain is reclaimed in the collection that finds it.

The collector finds iterators by layout: an object with at least four inline slots whose slot 3 holds a cell pointer. Every iterator that holds an entries cell satisfies this. One opened on a collection without an entries cell (possible only in a restored snapshot) holds none until its first step; `resolve_entries_cursor` sets the flag again at that step. A plain object with an accessor pair in slot 3 also matches. The collapse rewrites an object only when slot 3 names a tombstone, and only an iterator can point at one, so a plain object is never written (test 12); at worst it keeps a flag set on whatever collection its slot 0 names.

`IterTrack` records the target of each such object and every surviving collection that carries the flag. After the collection, a flagged collection that no surviving iterator and no active native cursor targets has its flag cleared, and compacts in place again. If either list cannot grow, no flag is cleared.

#### D. Fast paths that know the layout

| Path | Creates | Steps |
|---|---|---|
| `make_iterator_obj`, `step_iterator_raw` (Rust) | yes | yes |
| `ibex_try_iter_open_fast` (`dispatch_fast_w21.c`) | yes | |
| `ibex_try_coll_iter_create_fast` (`dispatch_fast_w26.c`) | yes | |
| `ibex_try_iter_next_raw` (`dispatch_iter_next.inc.c`) | | yes |
| `ibex_try_call_coll_fast` (`dispatch_coll.c`) | | yes |
| spread of a live iterator (`dispatch_fast_w25.c`, `array.rs`, `iter_ops_aux.rs`) | | yes |
| JIT string-key probe (`dispatch_fast_w26.c`) | | yes |
| x86-64 baseline JIT `map.keys()` and key step (`map_scan.rs`) | yes | yes |

A C or JIT path that creates an iterator returns to Rust when the collection has no entries cell, so slot 3 always names a real cell there.

### 2.2 Native cursors

`Map.prototype.forEach`, `Set.prototype.forEach` and the ES2025 `Set` methods run user code between steps. Each registers an `ActiveCollCursor` in `VmRoots::active_coll_cursors` as `(collection, entries, entry index)`. The collector traces both pointers, collapses the cursor before evacuation, and counts the collection as targeted.

The pure-C `forEach` trampoline (`ibex_try_coll_foreach_fast`) cannot reach that list. Its cursor is a private iterator object held in a fourth register of its holder frame, so the collector treats it like any other iterator. When a callback replaces the entries cell, the trampoline calls `ibex_slow_coll_cursor_resync`, which never allocates. The trampoline needs the iterator shape to exist; the Rust `forEach` creates it, so the first `forEach` of a VM takes the Rust path.

### 2.3 Snapshot format

`SNAPSHOT_VERSION` is 14. Iterator slot 3 changed meaning, and bound-callback tag 6 (the legacy `IteratorNext` callback, which could not follow a compaction) is gone.

The validator accepts `FLAG_COLL_HAS_ITER` on `Map` / `Set` cells and a cell pointer to a strong `SmallValueArray` in slot 3 of an iterator-shaped object. For a tombstone it checks `pad <= 2`, `1 <= len <= cap`, a `slots[0]` that points to a strong `SmallValueArray`, SMIs in `slots[1..len]`, and `EMPTY` slack. It rejects a tombstone that is also weak, a tombstone used as `Object.overflow`, `Array.storage`, an accessor pair, `Collection.entries` or `Collection.hash_table`, and a cyclic chain. The cycle check visits each cell once across all chains.

### 2.4 Cell drop assertions

`crates/ibex-heap/src/cell.rs` asserts `!core::mem::needs_drop::<T>()` for `CellHeader` and every `*Cell` struct, next to the existing size assertions.

---

## 3. Non-Goals & Constraints

- No size change to `CollectionCell` (32 B), `SmallValueArrayCell` (16 B) or the iterator object (32 B).
- No added work on `get` / `set` / `has` / `add` hits, or on iteration of a collection whose entries cell has not been replaced: one compare replaces the epoch compare.
- Compaction waits until the array is full and at most half live, so a collection that only grows never pays for it.
- `clear_epoch` stays in `CollectionCell` and is still incremented. No iterator reads it.

---

## 4. Verification & Measurement Plan

`crates/ibex-vm/tests/llp0036_compaction.rs`, with each ported-path test run normally and under GC stress:

1. LRU churn on a `Map` and a `Set`, 60,000 cycles under an 8 MiB heap cap.
2. A dormant iterator and one with a mutated shape (`it.tag = 1`), held across 40,000 churn cycles under 8 MiB.
3. Re-entrant `forEach` with deletes, inserts and major collections inside the callback.
4. Multi-hop `compact -> grow -> compact -> clear` chains.
5. Snapshot round trip with a live iterator behind a compaction.
6. A dormant iterator behind a chain of several thousand hops.
7. Spread, rest destructuring and `Array.from` of an iterator behind a compaction or a `clear()`.
8. The pure-C `forEach` trampoline with callbacks that grow, compact and clear the collection.
9. ES2025 `Set` methods whose `has` callback churns the receiver.
10. `for...of` over `map.keys()` through growth, compaction and `clear()`.
11. An iterator opened on a map with no entries cell, across a major collection, then stepped through a compaction.
12. Plain objects whose fourth slot holds a BigInt, a Symbol or an accessor, two of them sharing one accessor pair, across major collections.

Plus the full workspace suite, upstream test262, `tests/conformance.mjs`, `tests/real-libs.mjs` and `tests/test262-core.mjs`, the last three also under `IBEX_GC_STRESS=1`.

---

## 5. Measured Results

### 5.1 Original implementation (vs. `748be3f`, 2026-12-10)

- 20,000 Map LRU cycles: 74 ms → 2 ms. 250,000 cycles: 8.29 s → 0.02 s, peak RSS 12.8 MB → 11.0 MB. 1,000,000 cycles under `--max-heap-mb 8`: 0.09 s (the baseline stalled or ran out of memory).

### 5.2 Port onto `main` (2026-12-17, Apple M-series, release build)

Baseline is `main` `14877c89`; interpreter, no JIT; three runs each, ranges shown.

| Workload | `main` | Port | Node 24 |
|---|---|---|---|
| Map LRU, 1,000 entries, 20,000 evictions | 61–76 ms | 5–6 ms | 5 ms |
| Map LRU, 1,000 entries, 100,000 evictions | 1,337–1,388 ms | 26–31 ms | 22 ms |
| Map LRU, 1,000 entries, 1,000,000 evictions | not run | 255–293 ms | 219 ms |
| Set of 64, 20,000,000 add/delete cycles, 8 MiB cap | out of memory (also at the 64 MiB default) | 737 ms | |
| Set of 64, 2,000,000 add/delete cycles | 66–69 ms | 76–77 ms | 67 ms |
| Fill 1,000,000 then `get` each | 47–49 ms | 47–49 ms | 52 ms |
| `for...of` over 200,000 entries, 20 times | 58–60 ms | 57–59 ms | 26 ms |
| `forEach` over 200,000 entries, 20 times | 50–53 ms | 52 ms | 26 ms |

The short Set churn is about 13% slower: an uniterated collection now compacts and rehashes each time its array fills, where `main` doubled the array and never rehashed. That is the price of the bound, and the 20,000,000-cycle row is what `main` does when the doubling continues.

The release `ibex3` binary grows by 48 bytes (3,401,936 → 3,401,984).

Verified on macOS arm64: the full workspace suite (163 test binaries), upstream test262 (35,064 of 35,064), and `tests/conformance.mjs` and `tests/real-libs.mjs` in interpreter, GC-stress and AOT modes. The x86-64 baseline JIT change was type-checked and linted for an x86-64 target but not executed locally. On x86-64 CI, `string_key_steps_keep_mutation_and_fallback_order` in `map_scan.rs` covers it: its `clear()` under a JIT-created iterator fails unless creation sets the flag and the inline step misses on the replaced entries cell. `jit_and_interpreter_agree_when_a_map_is_compacted_under_a_live_iterator` adds a JIT-installed run of compaction and growth, though the baseline JIT does not compile its walker.

---

## 6. What the Port Changed

1. **No hop bound.** The branch stopped a chain walk after 1,024 hops and then restarted the cursor at index 0. A dormant iterator over a small, heavily churned collection passes that bound between major collections and then yielded entries twice (test 6). Chains are acyclic by construction, and restore rejects a cyclic one, so the walk is unbounded.
2. **Layout-based iterator detection.** The branch synced a bitset of `SHAPE_FLAG_ITERATOR` shapes from the VM before each collection and asked the roots about each object's shape. The port tests slot 3 instead (§2.1 C), which needs no pre-collection sync and no `RootVisitor::is_iterator_shape` hook.
3. **Paths `main` added after the branch forked** now use the layout: the pure-C `forEach` trampoline (§2.2), `ibex_try_coll_iter_create_fast`, `ibex_try_coll_clear_fast`, the split-out `dispatch_iter_next.inc.c`, the spread fast paths, the JIT string-key probe and the x86-64 baseline JIT.
4. **Linear cycle check** in the snapshot validator. The branch walked each tombstone's whole chain.
5. **`SNAPSHOT_VERSION` 13 → 14.** The branch left it unchanged.
6. **Not ported:** the branch's C iterator creation inside `ibex_try_call_coll_fast` (`main` has `ibex_try_coll_iter_create_fast` for that), and its widening of the append-iterable fast path to Map/Set iterator prototypes, which was gated only on the Array iterator being unmodified.
