# Optimization ideas for the four V8-v7 studies — Opus

- **Family** Anthropic
- **Provider and runtime** Claude Code, opus, xhigh
- **Date** 2026-12-14
- **Target** LLP 0030.005 through 0030.008
- **Method** Independent blind written response, seat 4 of five
- **Packet SHA-256** `64aa24f4569e5392fe81c23d36a88f75e3c058c5ea168bcab8a8f58ee4913357`
- **Redaction** No redactions. Trailing whitespace normalized.

---

## LLP 0030.005 — Richards

At suite medians, the gap is 6.73 µs across 6,573 task calls. That is about 1 ns, or roughly four cycles at boost clock, per call. Each candidate should be judged in cycles per call.

**R1: Replicated dispatch tails (build first).**
- *Path:* the return region (about 21%) and the indexed jump.
- *Work:* copy the loop head (null and state tests, skip-walk entry, publication, indexed jump) into each inlined return site. Each copy gets its own branch-predictor history. Where the path has just stored `state` through the same SSA receiver, the state test folds away. §8.276 relied on a runtime identity check. This idea instead removes a merge point and a store→load→branch chain using a static proof.
- *Safety:* fold only when no may-alias store or non-inlined call intervenes. Copy recovery points and fuel charges verbatim. Allow at most eight copies.
- *Falsify:* first, with no code change, read retired indirect mispredicts per task call in the scored window. If there are at least 0.15 per call (≈2 cycles), expect 3–6%. Below 0.05, abandon.

**R2: Register promotion of scheduler slots.**
- *Path:* publication (3.18%), the cursor-ID copy (3.23%), and scheduler-field reads inside bodies.
- *Work:* compare the scheduler a body loads against the rooted loop receiver once. Then serve the cursor, ID and count fields from registers. Sink their stores to exits, non-inlined calls, throws, safepoints and loop exit.
- *Safety:* memory must look as if stores were eager wherever it can be observed. That includes wrapper fallbacks and the 8,201 uncovered calls. The promoted cursor must stay rooted and relocatable.
- *Falsify:* add an emitter counter of scheduler-slot loads and stores per call, and prototype ID sinking alone. Expect 1–2 cycles per call, or 2–3%. A gain under 1% against its disabled control kills it.

**R3: Init-only slots with field-shape tracking (ambitious, shared).**
- *Path:* the skip walk (6.98%), the header comparison (1.65%), and reloads of link, ID and task.
- *Work:* shapes mark slots that are written only during construction and record which shapes are stored there. Dependent code can then reuse those loads across calls. It can also replace the header check on a link result with a null test.
- *Safety:* any post-construction store, or a store of an unrecorded shape, must invalidate dependents before execution continues. The simplest correct form is an epoch check at loop heads with a precise exit.
- *Falsify:* count post-construction writes per (shape, slot) and the checks fed by qualifying loads. Expect 2–4% here. The same counters size the benefit for 0.006 and 0.008.

R1 and R2 overlap in the return region, and R1's copies make R2's sinking simpler. R3 is complementary. Ranking by potential and effort: R1, R2, R3.

## LLP 0030.006 — DeltaBlue

No single idea closes a 3.75× gap. Use projection-only as the sensitive arm and chain-only as the control.

**D1: Inline parent-constructor `.call` prefixes (build first).**
- *Path:* the parent method, preparation and super prefix (12.1%), plus other constructor helpers (8.6%).
- *Work:* in compiled constructors, guard the loaded parent's identity and that `call` resolves to the intrinsic. Then inline the parent body on the same receiver, emitting each store as a known transition.
- *Safety:* keep the original transition sequence, because graph insertion runs inside a parent body and observes the object. Exits rebuild both frames. A reassigned parent or a replaced `call` takes the original helper. Charge fuel per original bytecode.
- *Falsify:* count helper entries per constructed constraint in the fixed run, and inline only the root prefix first. Expect at least 8% on projection-only and 5–9% on the item.

**D2: Effect-summarized arms in the worklist.**
- *Path:* `addPropagate` (85) and `satisfy` (39), about 19% of timed samples.
- *Work:* give each selected arm a compile-time (shape, slot) write set, marked unknown for any non-inlined call or accessor. Reuse the first `output()` result after `recalculate()` when three things hold: the receiver is unchanged, the arm is unchanged, and the arm writes no direction, operand or method slot. Forward `mark` the same way. Unlike §8.279, this removes a whole selection and body, not just one check.
- *Safety:* charge the skipped body's exact fuel. Exits before the reuse point re-execute the read.
- *Falsify:* count the eligible fraction at the second site. Expect 2–4%.

**D3: Pre-escape construction folding (ambitious, requires D1).**
- *Path:* from allocation to the first escape (collection insertion or a non-inlined call).
- *Work:* keep the object virtual, then write all pre-escape fields in one burst at the escape point, with no barriers and no intermediate shape loads.
- *Safety:* exits before the escape materialize that bytecode's exact intermediate shape. No safepoint may see a partly built cell. Fuel and allocation accounting stay at the original point.
- *Falsify:* count stores and transitions per object before escape. With at least five such stores, expect 3–6% beyond D1.

Ranking: D1, D3, D2. D3 reuses A1's materialization, and R3 also covers constraint operands. Before any body grows, a census of dispatcher entries by function and reason should explain the 8.1% dispatcher share.

## LLP 0030.007 — EarleyBoyer

Both halves must improve. Matching Node on Earley alone still leaves about 0.70 of Node's score.

**E1: Inline stub fast paths (build first).**
- *Path:* PackSv (6.03%), UnpackSv (2.86%) and GetByVal (4.61%) of early samples. These mostly return into `loop2` before cell writes, and into `deriv_trees` and `loop3`.
- *Work:* emit the non-allocating pack and unpack cases inline. For GetByVal, emit a dense own-element read with integer bounds and hole checks.
- *Safety:* keep the write barrier on cell stores. Allocating, hole, out-of-bounds, accessor and non-array cases must reach the unchanged stub with identical state and root maps.
- *Falsify:* count stub calls by outcome at the five hottest return sites. If at least 90% are fast-eligible, expect 6–10% on Earley. Boyer serves as a near-zero control.

**E2: Direct closure entry with lazy upvalues.**
- *Path:* the dispatcher (17.69% of timed Earley), GetUpvals copying (3.12%), and committed child resumption.
- *Work:* enter the callee's compiled code directly from compiled callers. Load captured values from the environment on use instead of copying every upvalue at entry. Return into the compiled continuation.
- *Safety:* exits rebuild the interpreter frame and its upvalue view. The closure and environment stay rooted. Per-call fuel and the guest depth limit are unchanged.
- *Falsify:* run a dispatcher census from compiled code, split by callee state and upvalues copied. If round trips exceed one per `deriv_trees` entry, recovering half that residency gives 8–12%.

**E3: Recursive cluster inlining for Boyer (ambitious).**
- *Path:* `rewrite_nboyer` (47% of the Boyer window), the matcher (11.8%), and `rewrite_args_nboyer` (11.2%).
- *Work:* inline one level of the rewrite/argument mutual recursion and of the matcher's list recursion. Pair checks, global reads and `instanceof` results are then shared across levels. Residual recursive calls use E2's direct entry. The peer depth controls (+30% for Bun, +80% for Node without inlining) suggest that call structure is the bottleneck.
- *Safety:* exits rebuild every logical frame. Stack overflow is counted in logical frames. Guard reassignable global callees, `Symbol.hasInstance` and `prototype`, and bound code growth.
- *Falsify:* count compiled-to-compiled calls per iteration, and sample prologues, epilogues and argument moves. If those reach 15% of the cluster, expect 10–20% on Boyer.

Ranking by potential: E2, E3, E1. E1 comes first on effort. E2 and E3 share call machinery, while E1 is independent. Defer `scan_records` (5.7% of the Boyer window) until survivor and remembered-record counts separate its causes.

## LLP 0030.008 — RayTrace

About 68% of the time has to go. An idea must therefore reach every vector and color producer and consumer.

**A1: Join-aware virtual records (build first).**
- *Path:* shading (82, 38%) and search (80, 20%). 71,134 shading colors had no incoming reference, and search builds an initial color 73,135 times.
- *Work:* extend `try_record_chain` so that a record entering a join or a loop-carried variable stays as field phis. It is materialized only at an escape or exit. Unlike §8.297, the target is the store, box and reload chain on dependency paths, not byte counts.
- *Safety:* guards are decided at the original construction point. Materialization writes the shape fixed at that point without re-running [[Set]]. Each original allocation gets a fresh identity, and shared colors stay shared. Fuel and allocation are accounted at the original point.
- *Falsify:* count record-chain bailouts by reason (join, call argument, store, exit) in functions 80 and 82. If joins lead for at least 50k color records, expect 4–8%. If calls dominate, stop.

**A2: Unboxed double slots (ambitious, highest ceiling).**
- *Path:* 833,073 number boxes (13.3 MB, the largest nursery category), plus boxed field reads across shading, intersection and reflection.
- *Work:* track slot representation per shape. Store raw f64 in slots that have only ever held numbers. On the first other store, generalize the slot to tagged and invalidate dependents. Reads lose a dependent load and a tag check, and stores lose an allocation. JavaScriptCore never boxes these values.
- *Safety:* GC scanning and relocation must consult the slot layout. −0 and NaN bits must be exact. Deprecated shapes must migrate identically in the interpreter and the JIT. Constrained-heap behavior must stay within the existing JIT contract.
- *Falsify:* count box allocations and box-dereferencing field reads per render. At least three box reads per vector or color operation would support 15–25%.

**A3: Branchless numeric truthiness defaults (cheap).**
- *Path:* each coordinate's `x ? x : 0` in the vector and color initializers.
- *Work:* for a known double, an ordered not-equal comparison with zero plus a bitwise AND gives +0 for ±0 and NaN, and x otherwise. This replaces the per-field branches.
- *Safety:* the result must have exact bits and the interpreter's value representation. Other inputs keep the original path.
- *Falsify:* count double executions of the default and branch mispredicts in shading. Expect 1–3%.

Ranking by potential: A2, A1, A3. Build A1 first while A2's counter runs, and promote A2 if box reads meet the prediction. A1 and A2 are complementary, and A3 is independent.
