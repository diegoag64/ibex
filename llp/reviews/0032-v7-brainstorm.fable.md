# Optimization ideas for the four V8-v7 studies — Fable

- **Family** Anthropic
- **Provider and runtime** Claude Code, fable, xhigh
- **Date** 2026-12-14
- **Target** LLP 0030.005 through 0030.008
- **Method** Independent blind written response, seat 2 of five
- **Packet SHA-256** `64aa24f4569e5392fe81c23d36a88f75e3c058c5ea168bcab8a8f58ee4913357`
- **Redaction** No redactions. Trailing whitespace normalized.

---

# Blind panel response: optimization ideas for the four revised studies

Predictions are residency-based estimates, not measurements. Every candidate is judged against its own disabled arm and the unchanged suite, with exact fuel, cutoff, exits and interpreter fallback preserved, using structural guards only (shape, identity, epoch). No single idea below closes the DeltaBlue, EarleyBoyer or RayTrace gap.

## LLP 0030.005 — Richards

**R1. Keep scheduler cursor state in registers — build first (low–medium effort).**
- *Path:* per-dispatch publication (3.18%) and cursor-ID copy (3.23%), plus `currentTcb`/`currentId` reloads inside inlined arms.
- *Change:* after one `task.scheduler === scheduler` compare per row, forward both fields into `queue`, `holdCurrent`, `suspendCurrent` and `release`. Sink the stores to exits and read `cursor.id` only in arms that queue. Unlike §8.276 this needs no identity match and covers every dispatch.
- *Safety:* wrapper fallback, late exit, fuel cutoff and safepoints write both fields first; the lazy ID holds only while no TCB-shaped `id` store intervenes.
- *Test:* count published values read from memory by non-inline code before overwrite (expect ≈1,592 of 3.36M) and dispatches consuming the ID (expect ≈35%). Predict +2–4%; drop below 1.5%.

**R2. Fold the determined successor dispatch — ambitious (medium).**
- *Path:* the loop edge after ordinary same-cursor returns. Device-null→`queue` (472,443) is followed by Device-null→suspend (472,451); Handler-packet (568,480) by Handler-null, 72% of which suspend. About 31% of dispatches are successors whose receiver, null packet and just-stored `v1` are known.
- *Change:* tail-duplicate those two returns into continuations that constant-fold the successor (state update, link advance), skipping probe, state test, publication and body entry. §8.276 saved a guard; this deletes a dispatch.
- *Safety:* an identity compare proves the queued-to block is not the cursor; pre-check fuel for the folded bytecodes or take the ordinary edge; exits rebuild the frame at the successor's PC.
- *Test:* count (return kind, successor arm) pairs; require ≥25% foldable dispatches. Predict +3–6%; cap growth near 600 bytes.

**R3. Shape-typed link fields (medium–high; shares machinery with T3).**
- *Path:* header compares on values loaded from `link`, `queue`, `v1`, `v2` (1.65% at loop level, unmeasured inside the 41,673 body samples).
- *Change:* record per shape that a slot holds null-or-shape-S; check at stores, omit at loads.
- *Safety:* a violating store in any tier generalizes the fact and invalidates dependent code before the store becomes visible.
- *Test:* count such compares per dispatch and their residency; build only above 4%. Predict +1–3%.

R1 and R2 are complementary; R3 is independent.

## LLP 0030.006 — DeltaBlue

**D1. Flatten the super-constructor chain — build first (medium).**
- *Path:* host residency in parent method, preparation and super prefix (12.1%) and other constructor helpers (8.6%); projection-only shows the widest gap (5.51×).
- *Change:* at monomorphic `new` sites, guard constructor identity, each `superConstructor` slot and the intrinsic `call` once. Then run the chain inline: one allocation, raw stores for the pre-escape prefix, one final-shape write.
- *Safety:* all guards precede allocation, so failure commits nothing; coalescing stops at the first call receiving `this`; a prototype-chain epoch excludes setters.
- *Test:* count helper entries per construction; rerun projection-only and original. Predict +8–11%; drop below 4% or if entries are already ≤2.

**D2. Collection wrappers and inline append (low–medium).**
- *Path:* `size()`/`at(i)` loops in plan creation, removal propagation, execution and consumer traversal (12,314/60,000 samples) and append helpers (4.76%).
- *Change:* resolve collection shape and backing array once per loop, revalidating only after a residual call or may-alias append; inline push with spare capacity, and pop.
- *Safety:* an identity compare separates the traversed array from the worklist; holes, growth and `Array.prototype` changes take the helper.
- *Test:* count host appends with spare capacity and wrapper selections per element. Predict +4–6%; drop below 2%.

**D3. Shape-disjoint effect summaries — ambitious (high).**
- *Path:* `addPropagate` PCs 25/52/62 and `satisfy` PCs 8–58.
- *Change:* give each fully inlined arm a write set of (shape, slot) pairs. Loads of `direction`, `v1`, `v2`, `myOutput` and input strengths survive disjoint writes, so the second `output()` becomes a register move. §8.279 reused only the shape check; this removes selection and dependent loads under an effects proof for the path taken.
- *Safety:* any residual call, accessor-capable store or same-shape write kills the facts; receiver aliasing needs an identity test.
- *Test:* count loads re-executed across a disjoint arm per worklist iteration; require ≥1.5. Predict +3–5%, more on chain-only.

D1 is independent; D2 supplies alias facts D3 needs. Classify the 8.1% dispatcher share with E1's counter.

## LLP 0030.007 — EarleyBoyer

**E1. Native entry for region-compiled closures — build first (medium).**
- *Path:* the dispatcher at 17.69% of the Earley window. Hypothesis: prologues of functions compiled only as regions (`loop2`, `sc_loop1_98`) still run interpreted; early samples show `GetUpvals` (3.12%) and region entry/resumption (2.58%).
- *Change:* compile prologue and upvalue loads so calls enter and leave generated code directly.
- *Safety:* captured cell pointers are roots, reloaded after safepoints; exits reconstruct the interpreter frame at the exact PC.
- *Test:* count interpreted bytecodes by owning function and compile status; build if ≥70% belong to functions owning regions. Predict Earley −8–12% time (score +4–6%).

**E2. Representation-specialized inline Pack/Unpack/GetByVal (low–medium).**
- *Path:* shared stubs: PackSv 6.03%, UnpackSv 2.86%, GetByVal 4.61%, reached by native calls; two `loop2` cell stores alone account for 2.56%.
- *Change:* where feedback shows one value kind, emit the packed store and a dense own-element read inline.
- *Safety:* preserve the write barrier; holes, out-of-range indices, accessors and other kinds take the existing stub.
- *Test:* per-site kind and outcome histograms; require ≥90% single-kind. Predict Earley −5–8%; drop below 3%.

**E3. Peeled callee prefixes with a second entry — ambitious (high).**
- *Path:* Boyer's `rewrite`→matcher and `rewrite_args`→`rewrite` calls (41,941/60,000 samples). `INLINE_FOLD` moves Boyer 0%, while disabling Node inlining costs it 80%.
- *Change:* inline only the callee's cheap prefix (pair tests, head compare, non-pair return). Failures return without a call; successes jump to a post-prefix entry.
- *Safety:* counter and binding-list stores commit once, in order; depth check and fuel match a real call; `instanceof` is guarded against `Symbol.hasInstance` and prototype changes.
- *Test:* count calls resolved inside the prefix; require ≥30%. Predict Boyer −8–12% at ≥50%.

All three are complementary; E1 and E3 share one multi-entry convention.

## LLP 0030.008 — RayTrace

**T1. Carry color fields through joins in shading — build first (medium).**
- *Path:* function 326, where 71,134 ambient, diffuse and blended colors had no incoming heap reference.
- *Change:* extend record chaining across the diffuse/reflection/highlight joins as three doubles, materializing only at return or exit. §8.297 removed bytes without gain; the claim here is consumer-side: fewer loads, shape checks and box dereferences in 38% of residency.
- *Safety:* materialize from a snapshot of shape, prototype and field values, never by re-running the constructor; keep the shared background color's identity.
- *Test:* count materializations per virtual record (expect <5%) and sample guard, box and consumer residency before and after. Predict +5–8%; drop below 3%.

**T2. Virtual initial best in search (medium).**
- *Path:* function 324 PC 19, 73,135 result-plus-color pairs. The object dies when a hit replaces it, and shadow callers read only `isHit` and `shape`.
- *Change:* keep distance and miss state in registers; materialize from the PC-19 snapshot only when a miss result is returned.
- *Safety:* the snapshot fixes prototype and shape before any `intersect` callback; the final `hitCount` write still observes a late setter.
- *Test:* count replaced versus returned initial results and consumer field reads. Predict +3–5%; drop below 2%.

**T3. Flat double fields — ambitious (high).**
- *Path:* 833,073 surviving boxes (13.3 MB, 45% of listed nursery bytes) and the dependent load behind numeric field reads.
- *Change:* shapes mark slots as raw doubles in both tiers.
- *Safety:* a per-shape pointer bitmap for scanning and relocation; non-double stores generalize the shape and invalidate code; NaN and −0 stay bit-exact.
- *Test:* census boxes by referrer and count box dereferences in functions 82 and 80; build if ≥70% are record fields. Predict +8–12%.

T1 and T2 overlap in mechanism but not in sites; T3 complements both.

## Shared machinery and ranking

- **Snapshot-and-materialize virtual state:** R1, D1, T1, T2.
- **Per-shape slot facts:** R3 and T3; D3 consumes them.
- **Multi-entry compiled functions:** E1 and E3, plus the DeltaBlue and RayTrace dispatcher shares.

| Workload | By potential | By effort (lowest first) | Build first |
|---|---|---|---|
| Richards | R2, R1, R3 | R1, R2, R3 | R1 |
| DeltaBlue | D1, D2, D3 | D2, D1, D3 | D1 |
| EarleyBoyer | E1, E3, E2 | E2, E1, E3 | E1 |
| RayTrace | T3, T1, T2 | T1, T2, T3 | T1 |
