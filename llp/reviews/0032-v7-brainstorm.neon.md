# Optimization ideas for the four V8-v7 studies — Neon

- **Family** Google
- **Provider and runtime** Antigravity CLI, gemini-4-neon-xhigh, xhigh
- **Date** 2026-12-14
- **Target** LLP 0030.005 through 0030.008
- **Method** Independent blind written response, seat 1 of five
- **Packet SHA-256** `64aa24f4569e5392fe81c23d36a88f75e3c058c5ea168bcab8a8f58ee4913357`
- **Redaction** No redactions. Trailing whitespace normalized.

---

## LLP 0030.005 — Richards

Full-suite Ibex (52,611) trails Bun (58,478) by 10.03% time (isolated Bun 59,230; fast Node ~57.6k). Function 31 accounts for 93.93% of timed samples: 69.46% in inlined bodies, 21.11% in return-to-publication, and 3.37% in `probe_child`.

### R1. Static Post-Arm Loop-Edge Threading and Deferred Link-Walk Fusion
- **Hot path:** Return-to-publication region (21.11% of samples: skipped-link walk 6.98%, cursor ID copy 3.23%, publication 3.18%, state load/check 1.76%, header compare 1.65%) and `probe_child` (3.37%).
- **Work reduction:** Unlike the rejected runtime identity-reuse pilot (~0.84% header-check ceiling) and repeated-cursor trial (§8.276), prove post-arm state and cursor aliasing statically before merging into `resume_walk`. Arms proving `currentTcb` is unchanged and still runnable (~1.19M/3.36M ordinary returns) bypass header check, state check, link walk, redundant `currentTcb`/`currentId` stores, and `probe_child`, branching straight to `TCB.run` for the already-known task arm after one fuel check. Known-unrunnable arms (~1.02M forwarded plus 473k `holdCurrent`) issue `tcb.link` early alongside the state store and jump directly into link traversal.
- **Key safety requirement:** Static alias proof that the arm mutates neither `tcb.state`/`tcb.task` nor `scheduler.currentTcb`/`currentId` (validated data-slot shapes, no setters); exact backedge fuel cutoff and interpreter frame recovery.
- **Falsification:** Count probes statically qualifying as same-runnable (predict ≥30%) and known-unrunnable (≥40%); measure return+probe residency and score against an inert disabled control on the unchanged suite. **Prediction:** −7% to −10% elapsed time (+7.5%–11% score); falsified if net speedup is <3%.

### R2. Cross-Callee Effect-Scoped Load/Store Forwarding and Guard Elimination
- **Hot path:** The unexplained 41,673 samples (69.46%) across Function 31’s inlined `TCB.run`, task bodies, `Scheduler.queue`, `checkPriorityAdd`, and `Packet.addTo`.
- **Work reduction:** Propagate proven object shapes and non-aliased field values across inlined callee boundaries (aligning with Node’s −11.54% load-elimination delta), eliminating repeated guards/reloads on `scheduler`, `currentTcb`, `task`, and `packet`. Reuse inline dense-array `GetByVal` (shared with E1/D1) for `this.blocks[id]`.
- **Key safety requirement:** Kill cached facts at any escaping call, unknown store, or GC safepoint; preserve exception ordering and write barriers.
- **Falsification:** Dynamic counter of eliminated redundant shape checks and field reloads inside Function 31. **Prediction:** −5% to −8% time (+5%–9% score) if ≥35% of body checks/loads are redundant; falsified if body residency falls <4%.

### R3 [Ambitious]. Loop-Carried Heap-Field Promotion with Exit Write-Back
- **Hot path:** Loop-invariant `scheduler` metadata (`blocks` backing pointer/length) and hot mutable fields (`queueCount`, `holdCount`, `currentTcb`, `currentId`) touched every iteration.
- **Work reduction:** Because 99.954% of task calls complete inline, guard receiver shapes and write-set disjointness once at loop preheader and hold invariant array metadata plus mutable counters/cursors in unboxed registers across the backedge. Flush dirty registers in program order only on rare wrapper fallbacks (0.046%), fuel cutoffs, or deopts.
- **Key safety requirement:** Track register-resident object pointers in GC stackmaps (or spill across allocation safepoints); flush before any observable exception, fallback, or cutoff.
- **Falsification:** Counter for promoted accesses vs. write-back exits (predict <0.1% exits). Prototype integer-counter and array-header promotion first against a disabled control. **Prediction:** −4% to −7% incremental time (−6% to −9% standalone); falsified if register pressure or flush stubs cap gain <2%.

**Interactions & Ranking:** R1 and R2 are **complementary** (disjoint 24.5% loop-edge vs. 69.5% body residency). R3 **overlaps** R1 on cursor/ID publication and R2 on `scheduler` guards, while uniquely unboxing cross-iteration counters.
1. **R1 [First to build]** — High potential, low-medium effort; event counts are already proven and can close most of the Bun gap directly.
2. **R2** — Medium-high potential, medium effort; shared infrastructure across all four workloads.
3. **R3** — High upside, high effort.

---

## LLP 0030.006 — DeltaBlue

Full-suite Ibex (30,771) trails Bun 2.34× (71,903) and Node 3.75× (115,336; −73% time needed), with `projectionTest` trailing Node 5.51×. Timed samples split 33.51% in host construction/super/append/dispatch and 61.51% in JIT code, where `addPropagate` (21.7 KB) and `satisfy` (19.9 KB) already press code-size limits.

### D1. Inline JIT Construction, Super-Chain Flattening, and Dense-Array Append
- **Hot path:** Host runtime paths totaling 20,107/60,000 timed samples (33.51%): parent/super preparation (12.11%), constructor/initializer helpers (8.58%), dispatcher (8.06%), and append/parent-append (4.76%), heavily weighted toward `projectionTest`.
- **Work reduction:** Emit a shape-guarded JIT constructor fast path that bump-allocates directly to the observed final post-super shape and invokes the observed parent constructor via a direct native call, bypassing host super-prefix setup and dispatcher transitions. Pair with inline dense-array append (`length < capacity`, shared with E1/R2) to keep `OrderedCollection.add` in JIT code.
- **Key safety requirement:** Guard prototype chains against setters or non-writable properties; on mid-constructor throw, GC, or fuel cutoff, materialize the exact intermediate shape or resume interpreter before prefix; preserve write barriers and allocation fuel.
- **Falsification:** Counters for monomorphic/bimorphic super chains (predict >95%) and spare-capacity dense appends (predict >85%). Prototype inline append plus direct JIT super-call first against an inert disabled control. **Prediction:** −20% to −26% total time (+25%–35% score; >40% on `projectionTest`); falsified if host residency drops <12 percentage points.

### D2. Shape-Specialized Compact Native Entries with Coalesced Receiver Dispatch
- **Hot path:** Six hot JIT planner functions totaling 39.8% of timed samples (`addPropagate`, `satisfy`, `makePlan`, `removePropagateFrom`, `Plan.execute`, `addConstraintsConsumingTo`).
- **Work reduction:** Rather than bloating 20 KB bodies with deep polymorphic inlining, emit compact `(callee, receiver_shape)` native entry points using a register calling convention (skipping frame setup and callee shape checks) guarded by prototype-method invalidation watchpoints (shared with E2/RT2). When a caller invokes multiple methods on one receiver `d` (`output`/`recalculate`/`output`; `chooseMethod`/`markInputs`/`output`), split once on `d`’s shape (going beyond §8.279’s single-check pilot), inline only tiny accessors (`output`), issue direct specialized calls, and forward effect-proven fields (`d.direction`, shared with R2).
- **Key safety requirement:** Synchronous watchpoint invalidation on prototype/method mutation (which preserves receiver shape); re-validate shape/fields if a callee may mutate them; compact native unwind tables for exact exceptions and fuel cutoffs.
- **Falsification:** Counter for `(callee, receiver_shape)` pairs covering ≥99% of calls across the six bodies (predict ≤20 pairs, <6 KB emitted) and fallback rate (<1%). **Prediction:** −23% to −31% time (+30%–45% score) with flat or lower code size; falsified if code grows >15% or gain <10%.

### D3 [Ambitious]. Run-Homogeneous Collection Loop Specialization with Typed Unboxed Slots
- **Hot path:** Indexed `OrderedCollection` loops (`Plan.execute`, `removePropagateFrom`, `addConstraintsConsumingTo`, and `projectionTest` scale chains).
- **Work reduction:** Exploit contiguous same-shape element runs in dense arrays by emitting a monomorphic fast-lane loop per hot shape `S` guarded by a single `elem.shape == S` check. Inline the monomorphic body with unboxed Smi/numeric inline slots (shared with RT1) and hoisted array metadata. On `elem.shape != S`, cross-jump at exact index `i` to the generic polymorphic loop without interpreter deopt.
- **Key safety requirement:** Per-element shape and watchpoint guards; re-check array length if callee may mutate; safe shape transition or deopt on non-Smi stores; exact per-element fuel accounting.
- **Falsification:** Dynamic run-length counter on array-indexed polymorphic loops (predict mean same-shape run ≥20 and >90% repeat rate). Prototype on single-call loops (`Plan.execute`) first. **Prediction:** −15% to −25% time across planner loops (+5%–8% on `Plan.execute` alone); falsified if mean run <4 or cross-lane overhead >1%.

**Interactions & Ranking:** D1 and D2 are **complementary** (disjoint 33.5% host vs. 61.5% JIT residency) and combine cleanly toward 2×–2.5×. D3 **overlaps** D2 on array-loop dispatch while adding unboxed slots and monomorphic loop load elimination.
1. **D1 [First to build]** — High potential, low-medium effort; removes the 33.5% host ceiling that no JIT-body pass can reach.
2. **D2** — High potential, medium effort; scales across all six hot functions under tight code-size caps.
3. **D3** — High upside for Node parity, high effort.

---

## LLP 0030.007 — EarleyBoyer

Full-suite Ibex (27,911) trails Bun 2.69× and Node 3.40×. Isolated timings show a 5.22× deficit on Earley (785.6 vs. 150.6 µs) and 2.06× on Boyer (6,341.8 vs. 3,076.8 µs). Geometric-mean scoring requires cutting both halves.

### E1. Inline `PackSv`/`UnpackSv`, Guarded Dense `GetByVal`, and JIT-Native Closure Entry
- **Hot path:** Earley shared stubs (14.56% early: `PackSv` 6.03% including 2.56% at two `loop2` cell+8 writes, `GetByVal` 4.61% including 3.31% `deriv_trees` / 0.98% `loop3`, `UnpackSv` 2.86%) plus host dispatch (17.69% timed; 17.90% early: `GetUpvals` 3.12%, region entry/resumption 2.58%, `GetByVal` 1.53%).
- **Work reduction:** Inline non-allocating `PackSv`/`UnpackSv` sequences and dense non-hole `GetByVal` (shared with D1/R2), retaining stubs only for slow paths. Emit inline closure allocation, flat upvalue capture copy, and direct JIT-to-JIT region/closure entry to eliminate `ibex_dispatch_enter` (`GetUpvals`) round-trips.
- **Key safety requirement:** Exact canonical-NaN and Smi-overflow semantics; dense-array shape plus hole fallback for prototype lookup; GC write barriers on cell/upvalue writes and safepoints on allocation slow paths.
- **Falsification:** Fast-path hit counters in `PackSv`/`UnpackSv`/`GetByVal` (predict >98%) and `GetUpvals` entry counts. Ship inline `PackSv`/`UnpackSv` + `GetByVal` first against a disabled control. **Prediction:** −10% to −15% Earley time from stubs alone, reaching −25% to −35% Earley (+15%–22% composite score) with JIT-native `GetUpvals`; falsified if step 1 saves <8% on Earley.

### E2. Budgeted Monomorphic Helper/Constructor Inlining, Shape `instanceof`, and Self-Tail Loops
- **Hot path:** Boyer’s three dominant JIT bodies totaling 69.91% of timed samples (`rewrite_nboyer` 46.92%, `one_way_unify1_nboyer` 11.78%, `rewrite_args_nboyer` 11.21%) plus Earley’s `loop3` (18.22%) and `sc_append` (5.07%).
- **Work reduction:** Inline small monomorphic helpers (`sc_isPair`, `sc_isEqual`, `sc_isVector`, `sc_assq`) and 2-field pair constructors under strict per-caller byte budgets, feeding cross-callee load/check elimination (R2). Replace monomorphic `instanceof` with a single watchpoint-guarded shape compare (shared with D2/RT2), bump-allocate 2-field pairs inline, and lower direct self-tail calls to native loops.
- **Key safety requirement:** Watchpoints on `@@hasInstance` and constructor `.prototype`; exact recursion/stack-overflow and fuel cutoffs on tail loops; GC safepoints on inline allocation.
- **Falsification:** Dynamic count of small monomorphic calls and `instanceof` checks inside `rewrite_nboyer` and `one_way_unify1_nboyer` (predict >80% monomorphic). Measure Earley and Boyer separately against a disabled control. **Prediction:** −25% to −35% Boyer time and −15% to −20% Earley (+25%–35% composite score); falsified if `rewrite_nboyer` residency falls <15%.

### E3 [Ambitious]. Partial Activation Sinking and Stack-Resident Downward Closures
- **Hot path:** Nested closure/cell traffic in `deriv_trees` (9.78% timed), `loop2` (13.28% early), `sc_loop1_98` (8.85%), and `loop3` (18.22%)—addressing Bun’s +43.49% sinking delta without repeating the 0.72% non-closure-branch cell pilot or `p101` capture forwarding.
- **Work reduction:** Apply branch-sensitive partial escape analysis (shared with RT2) to hold captured variables in caller stack-frame slots (“phantom cells/closures”), passing a frame display pointer to compiled downward nested regions so cell accesses become direct frame loads/stores. Materialize heap cells/closures lazily only on upward escapes or deopt.
- **Key safety requirement:** Preserve exact closure identity and shared-cell aliasing across sibling closures upon materialization; scan stack-captured roots accurately in GC; preserve exact fuel and OOM behavior on lazy materialization.
- **Falsification:** Dynamic counter splitting downward-only vs. upward-escaping closures/cells in `deriv_trees`/`sc_loop1_98`/`loop2` (predict >85% downward-only). Prototype single-level downward frames first. **Prediction:** −20% to −30% Earley time (+12%–19% composite score); falsified if >30% materialize dynamically or compile time rises >20%.

**Interactions & Ranking:** E1 (Earley stubs/dispatch) and E2 (Boyer 70% core + Earley `loop3`) are **complementary** and both required under geometric-mean scoring. E3 **overlaps** E1 on `GetUpvals` and cell `PackSv`/`UnpackSv`, while additionally eliminating cell/closure allocations and indirections.
1. **E1 [First to build]** — High Earley payoff, low effort, immediate suite-wide reuse (`GetByVal`).
2. **E2** — Essential to close Boyer’s 2.06× deficit, medium effort, shared inliner/watchpoint machinery.
3. **E3** — High Earley upside, high effort.

---

## LLP 0030.008 — RayTrace

Full-suite Ibex (44,843) trails Node 2.68× (120,026) and Bun 3.13× (140,228; −68% time needed). JIT accounts for 89.84% of timed samples: `rayTrace` (38.13%), `testIntersection` (20.13%), plane (9.27%), reflection (5.82%), and sphere (4.42%).

### RT1. Unboxed `f64` Inline Object Slots and Cross-Branch FP Register Promotion
- **Hot path:** All five hot geometry functions (77.77% of timed samples), allocating 833,073 boxed doubles (13.33 MB)—the largest remaining nursery class—plus boxing, write-barrier, and unboxing work on `Vector`, `Color`, and `IntersectionInfo`.
- **Work reduction:** Extend object shapes with typed unboxed-double inline slots storing raw 64-bit `f64` values in place without 16-byte HeapNumber cells, eliminating boxing allocations, write barriers, and pointer-chase unboxes even for escaping geometry records. Retain live `(r,g,b)` and `(x,y,z)` fields in XMM registers across shading’s diffuse, reflection, and highlight joins.
- **Key safety requirement:** Preserve exact `-0.0` and `NaN` behavior for `x || 0` constructor defaults; GC must consult shape unboxed-slot bitmaps so raw doubles are never scanned as pointers; non-number stores trigger a safe shape transition; deopt boxes lazily for interpreter frames.
- **Falsification:** Counter for boxed doubles written to monomorphic 2–6 field shapes (predict >92%, ≥760k boxes). Prototype unboxed `f64` slots on fixed-shape newly allocated objects against a disabled control, measuring both wall and non-GC time. **Prediction:** −25% to −35% time (+33%–54% score); falsified if non-GC time drops <12%.

### RT2. Watchpoint Constructor Certificates and Branch-Sensitive Partial Record Sinking
- **Hot path:** `rayTrace` (38.13%: 71,134 unreferenced ambient/diffuse/blend `Color`s plus 21,927 unreferenced highlights), `plane.intersect` (9.27%: 12,812 texture basis plus 12,816 `cross` `Vector`s), and 3-live-slot `certificate.rs` checks on guarded constructions.
- **Work reduction:** Replace repeated per-site 3-live-slot constructor/method checks in `certificate.rs` with compile-time prototype/property-cell watchpoints (shared with D2/E2). Generalize `try_record_chain` into CFG-join partial escape analysis (shared with E3) plus small-operator inlining (`cross`, `dot`, `blend`), carrying virtual fields across branches and materializing only at escaping returns/exits—avoiding §8.297’s failure by eliminating checks, loads, and stores alongside the allocations.
- **Key safety requirement:** Synchronous deopt on watchpoint mutation; preserve object identity (never alias shared `background.color` with fresh reflection colors); never reorder constructor observation past opaque intersection callbacks that could install setters; exact fuel and constrained-heap OOM behavior.
- **Falsification:** Count dynamic 3-slot certificate checks and post-join unreferenced `Color`/`Vector` allocations. Benchmark watchpoints alone first (predict −6% to −10% time), then branch-spanning PEA. **Prediction:** −20% to −30% combined time (+25%–43% score); falsified if watchpoints save <3% or >20% of virtual colors materialize early.

### RT3 [Ambitious]. Interprocedural Scalarized Record ABI for Cross-Call Geometry
- **Hot path:** Call boundaries `rayTrace`/`getReflectionRay` → `testIntersection` → `sphere`/`plane.intersect`, which force 73,216 `Ray`s (100% of interpreter), 62,767 ray-direction `Vector`s, and 73,135 `testIntersection` initial `IntersectionInfo`+`Color` pairs across non-inlined calls.
- **Work reduction:** Extend compact native entries (D2) with a scalarized record ABI driven by bottom-up callee escape summaries: generate unpacked entry points accepting non-escaping `Ray` and nested `Vector` fields as six raw `f64`s in registers/scratch slots, and returning `IntersectionInfo` fields (or a scalar miss flag skipping default `Color` creation) without deep cross-function inlining bloat.
- **Key safety requirement:** Sound callee escape summary across throws and indirect calls; materialize exact `Ray`/`Vector`/`IntersectionInfo` objects with valid prototypes on any deopt, OOM, fuel cutoff, or watchpoint invalidation.
- **Falsification:** Dynamic audit confirming 0% of passed `Ray`s escape inside `testIntersection`/`intersect` and >90% of `IntersectionInfo` returns are consumed purely by field reads. Prototype downward `Ray` scalarization first (<4 KB emitted). **Prediction:** −18% to −28% incremental time (+22%–39% score); falsified if materialization exits >1% or net gain <8%.

**Interactions & Ranking:** RT1, RT2, and RT3 are strongly **complementary** across disjoint layers (double boxing, intra-procedural checks/colors, cross-call rays/results) and together target the full 68% Bun gap. RT1 **slightly overlaps** RT2/RT3 on boxes inside objects they sink.
1. **RT1 [First to build]** — Highest standalone impact on 833k boxes across all five hot functions, moderate effort, broad numeric reuse.
2. **RT2** — High potential, medium effort; watchpoints directly benefit DeltaBlue and EarleyBoyer.
3. **RT3** — Essential final leap to match Bun 140k under code-size limits, highest effort.
