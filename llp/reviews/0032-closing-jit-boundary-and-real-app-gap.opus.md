# Panel Brainstorm — LLP 0030 (Pass 1, Blind)

- **Seat:** Seat 4 (wt 4) — Opus (`claude -p --model opus --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0030-closing-jit-boundary-and-real-app-gap.research.md`
- **Verbatim output:**

---

# Panel seat response: LLP 0030 directional brainstorm

## 1. Diagnosis

The JIT→INT penalty is the most visible symptom, but it isn't the main blocker. The real blocker is the cost model of the one JIT tier. It spends 0.1–43 ms and 80–127× the bytecode size to compile a function. On tagged/object code, the result is barely faster than `dispatch.c`: `nextToken` runs only 1.13× faster at steady state with zero deopts. That is the most telling number in the LLP. Fixing the call boundary alone recovers single-digit ms.

Where I think LLP 0030 is wrong or incomplete:

1. **The Bun microbenchmark almost certainly measures inlining, not call cost.** JSC's optimizing tier (DFG) will inline a one-iteration-loop leaf, so Bun's 2 ns is the cost of not calling at all. A realistic target is about 10–15 ns per non-inlined JIT→JIT call, plus aggressive inlining. §3.2.3 (`leafJitInline` wasn't inlined) matters more than the 26 ns.

2. **On object code, JIT output is close to the interpreter by construction.**
   - `ALLOC_GP` has only 5 registers (`x86_64.rs:48`).
   - Any tagged value live across a `MAY_GC` op lives in a `jit_root_stack` slot (`lir.rs:192-236`). That is memory, just like `fp->regs`.
   - `GetById` uses the same data-driven `Pic4` probe as `dispatch.c`, through a shared stub (`x86_64_mem.rs:917`).
   - Every helper call pushes `r8/r9/r10/rcx` plus every used XMM regardless of liveness (`x86_64.rs:468-509`), and clears the TypedArray cache.
   - So the JIT only saves dispatch and operand decoding, roughly 1–2 ns/op on Zen 4 with computed goto. That explains `nextToken` at 1.13× and `doDecodeSync` regressing. No plan closes Prettier/React/GraphQL without changing this, including a baseline JIT.

3. **The 43 ms and 80–127× figures look like implementation bugs, not an inherent cost of SSA.**
   - `renderElement` compiles 1,221 instructions in 43 ms, about 35 µs per instruction. A healthy optimizing tier runs at 1–5 µs per instruction.
   - Prime suspect is liveness (`lir.rs:84-186`): `Vec<HashSet<ValId>>`, iterated round-robin to a fixpoint, cloning sets every pass. It rebuilds a `succ_params` HashSet per edge per pass (`:157`), and every deopt `reg_map` counts as a use.
   - In farcode, each call site emits the full `reg_map` up to three times:
     - the deopt stub (`x86_64_stubs.rs:895-977`);
     - the inline STATUS_BUDGET flush (`x86_64_call.rs:609-633`);
     - the throw stub (`x86_64_stubs.rs:982-1021`).
   - On top of that, every helper status check inlines a full epilogue (`x86_64.rs:192-226` → `:287`), and each generic `GetById` emits two complete helper call sequences (`x86_64_mem.rs:945-1007`).
   - The pipeline ignores function shape: loop-free functions still get prove ×2, rules ×4, GVN and sinking (`lib.rs:116-157`).

4. **The profitability gate is right; the tier is wrong for these functions.** "7 apps gain 0 ms" is `quick_profitability_precheck` correctly predicting losses. Its own comment (`build_cfg.rs:142-149`) says small factories cost 0.1–0.3 ms to compile and then lose on prologue and root-stack setup. Prettier has 2,500+ functions crossing the threshold. At about 100 KiB of code each, the 8 MiB slab budget (`driver_jit.rs:16`) runs out after roughly 80 functions.

5. **The deopt policy works against itself.** `jit_rt.rs:138-171` evicts after about 4 deopts over the function's lifetime, retries once, then bans the function permanently.
   - It doesn't separate speculation failures from cold exits for unsupported ops (`build.rs:1387`), and it uses a total count rather than a rate.
   - A monomorphic `GuardObjShape` on `GetById` (`build.rs:710-728`) deopts on a shape miss. The codegen already has a PIC stub it could fall back to instead. This affects `ro2`, `quickselect` and `renderElement`.
   - Each deopt also calls `std::env::var_os` (`jit_rt.rs:113`).

6. **Missing from the LLP: compilation runs on the main thread.** Bun compiles its optimizing tiers on background threads, so its internal ms doesn't pay for compiles; ibex pays inside `L_call_jit_slow`. `compile_function_host_detailed(&view, fn_id, &snap, cfg)` (`lib.rs:91`) already depends only on immutable bytecode plus a `FeedbackSnapshot` that bakes in no moving pointers. That makes moving compilation off-thread unusually cheap.

7. **Metric and scope.**
   - The wall-time gap is 176 ms (648 vs 472), not 265.
   - `rules/NOT-DOING.md` still says "A JIT compiler (for now)", and LLP 0029's status line says that trade is still awaiting ratification. A multi-RFC JIT program should carry that trade explicitly.
   - Axis C (runtime/builtins) work also ships to the no-JIT iOS/Exact3 product, which is what the Hermes bar in RULES.md is about. It deserves more weight than the LLP gives it.

**Honest projection:**

| Scenario | Projected total |
|---|---|
| Proposals P1–P6 below | ~430–470 ms |
| Plus the gated P7, if it succeeds | ~370–410 ms |

Getting under 300 ms isn't credible without also matching JSC on builtins and GC. I'd reframe the goal as **≤380 ms internal**, which beats Node on internal time and roughly beats Bun on wall time.

## 2. Proposals, ranked by ms saved per unit of complexity

| # | Proposal | Est. ms | Complexity | Main apps |
|---|---|---:|---|---|
| P1 | Stop self-sabotage: deopt policy, missing ops, non-deopting property loads | 15–25 | Low | minisearch, prettier, delaunay |
| P2 | Runtime/builtins (also ships to the interpreter) | 20–35 | Low–Med each | prettier, minisearch, react, async |
| P3 | Compact exits and compile cost, plus background compile | 10–20 direct; enabler | Med | postcss, protocols, everything large |
| P4 | Call boundary and frame contract | 15–30 (mostly by unlocking callers) | Med | protocols, graphql, prettier |
| P5 | Method/getter inlining | 20–30 | Med | protocols, minisearch, delaunay |
| P6 | OSR at loop backedges | 8–15 | Med–High | delaunay, graphql |
| P7 | *(Gated)* "Quick" pipeline over the same HIR | 40–70 (low confidence) | High | prettier, react, graphql |

**P1 — Stop self-sabotage.**
- Make eviction rate-based (deopts per N entries).
- Don't count cold `Terminator::Deopt` exits.
- Before a permanent ban, recompile with `specialize_pic_shapes=false` for the offending inline-cache site.
- Lower monomorphic `GetById`/`PutById` as: shape check → slot access, else `call_rel(get_by_id_stub)`, else farcode. Keep deopting guards only where later facts depend on the shape.
- Add `NewCell`.
- Lower generic `CallBuiltin` as a helper call using the `Call` status protocol instead of a deopt (`build.rs:1341-1387`).
- Handle string `GetByVal` with a 1-char table plus a helper fallback.
- Handle `argc > 8` through the existing arg-buffer path (`x86_64_call.rs:570-601`).
- Expected: `executeQuerySpec` and `createPath` turn from losses into wins (about −8–12 ms on minisearch).

**P2 — Runtime/builtins.**
- `CopyDataProperties` for plain-object spread: cache a (source shape → target shape + copy plan) on the site's inline cache. This covers `Qr` (12.9% of fuel) and `executeQuerySpec`.
- Elide the iterator object in `for (k of map.keys())` (`createPath`).
- Plain-shape `JSON.stringify`, the comparator path in `sort`, `RegExp.test`/`replace` (Prettier, `fmtUsd`), and an inline `WeakMap` lookup (`z3`).
- Rank each by wall-time A/B, not samples.

**P3 — Compact exits and compile cost.**
- Bitset liveness with a reverse-postorder worklist.
- Side-table deopts: each site becomes `mov edx, id; jmp shared_exit` (about 10 B). One shared materializer handles deopt, budget-flush and throw from a single `(bc_reg, Loc, Repr)` table, including `VirtualObj`.
- One shared epilogue per function.
- Loop-free functions skip prove/LICM/sink/vectorize.
- Background compile: take the snapshot on the main thread, compile on one worker, install at the next hotness check or budget refill.
  - Add `--jit-sync` and make it the default under `--fuel`/`--step-fuel`, test262 and `IBEX_GC_STRESS`.
  - Results stay identical because the JIT is already required to be fuel-exact.
- Expected: farcode shrinks 4–8×, and `nextToken` keeps its −5 ms.
- Side benefit: `x86_64_call.rs` (1,433 lines), `x86_64_stubs.rs` (1,422) and `x86_64.rs` (1,434) are all near the 1,500-line cap. P3 deletes three materialization emitters, which frees the line budget P4 and P5 need.

**P4 — Call boundary and frame contract.**
- **Uniform entry pointer.** Uncompiled functions point to a C `ibex_jit_interp_entry(vm, nxt, out_ret)` placed next to `ibex_dispatch_enter`.
  - It swaps `entry_fp` and enters dispatch directly, with no Rust `vm_from_state` and no `ensure_verified`. The stub checks `cfm->code != NULL`; it already loads `cfm` at `x86_64_call.rs:138-147`.
  - `direct_call_stub` already builds the same `CallFrame` as `aot_compact_call_finish`, so JIT→INT becomes the same stub with a different pointer.
  - `IBEX_JIT_MAYBE_CALL` has to recognise the trampoline so INT→INT calls stay inside the dispatch loop.
  - Expected: JIT→INT drops from 40 ns to about 28–30 ns.
- **Lean JIT→JIT calls:**
  - Replace the `jit_depth` read-modify-write with a `cmp rsp, [vm->jit_stack_limit]`.
  - Save only registers that are live at the call site.
  - Invalidate the TypedArray cache only when it is live.
  - Stop initialising twice: the stub fills `nr[argc..fregs]` (`:198-211`) and the prologue then fills the root slots (`x86_64.rs:268-284`).
- **Frame unification** (the structural change): home the JIT's root slots in the callee's own `fp->regs` window.
  - One fill instead of two, and no `jit_root_stack` push, limit check or pop.
  - The GC already scans that window.
  - Deopt and budget materialization become no-ops for values already in their home slot.
  - This revisits LLP 0029 Pass 2's move away from `fp->regs[bc_num_regs..]`. Whatever drove that move, publishing `fp->num_regs = nregs + extra_slots` at entry should address it.
  - This gives Sparkplug-style free tier transitions without a second backend.
  - Expected: JIT→JIT drops from 26 ns to about 12–15 ns.

**P5 — Method/getter inlining.**
- Use `ProtoJsMethod` hints for `this.m()` calls (MsgPack `Encoder`/`Decoder`).
- Inline accessor getters (`get length`, `StackPool.top`).
- Allow small callees that contain loops, under a size budget.
- Add 2-way closure-identity inlining for `compareMinX`/`compareMinY`.
- MsgPack is 53 ms vs Bun's 13 ms. Monomorphic class methods over DataView are this tier's best case.

**P6 — OSR at loop backedges.**
- Count only backward jumps, under `#ifdef IBEX_JIT`.
- The OSR entry block loads live registers from `fp->regs` at the loop header; after P4 this is free.
- `Delaunay.update` (about −8 ms) is a solid win. The GraphQL loops depend on P4/P5 first.

**P7 — Quick pipeline (gated).** Same HIR and backend: `build_hir` → rules-lite → leaf inlining → linear scan → compact emission.
- Targets: ≤20 µs per 100 bytecode bytes and ≤6× code expansion, with tier-up to the full pipeline on loop hotness.
- Gate: on Prettier it must show ≥1.3× over `dispatch.c` on compiled self-time, net of compile time. If it doesn't, put the effort into P2.

## 3. Traps to avoid

- **A separate template or copy-and-patch baseline JIT.**
  - Published results from memory: CPython's copy-and-patch JIT gave single-digit percent gains, and V8 Sparkplug roughly 5–15% over Ignition.
  - `dispatch.c` with inline `Pic4` is already a "baseline interpreter" in SpiderMonkey's sense, on hardware with excellent indirect-branch prediction.
  - It would mean a second backend covering ~250 opcodes on 2 architectures, fighting the 1,500-line cap and doubling the fuel-parity and GC-stress surface.
  - Best case is about 164 → 130 ms on Prettier.
- **"Compile everything at threshold 8–16" before P3.** It hits the 8 MiB budget and the I-cache, and the compile cost exceeds the gap.
- **Chasing Bun's 2 ns call figure.** That number is inlining (P5).
- **Splitting the 106 KiB `ibex_dispatch_enter` into a "leaf" variant to avoid `sub $0x308`.** The `sub` is free, and the 14 pointer spills cost about 3 ns. Removing the Rust hop and the double validation in P4 is the real fix.
- **Runtime code patching for inline caches.** It breaks the "zero runtime code patching" W^X invariant. Data-driven PICs are fine.
- **More deopting Poly2/Poly4 HIR variants for megamorphic `.type` sites.** Use the non-deopting fallback instead.
- **Raising caps so the full pipeline compiles `renderElement`-class 4 KiB dispatchers.** Those belong in the interpreter or P7.
- **Background compile that changes fuel semantics.** Keep the JIT fuel-exact so tier timing can't affect results.
- **Interpreter-side `IBEX_JIT_MAYBE_CALL` overhead.** It costs about 1 ns per call; leave it alone.

## 4. Sub-RFC decomposition

| Sub-RFC | Scope | Depends on | Why this position |
|---|---|---|---|
| 0030.000 | P1, plus a perf map for JIT code and per-app attribution (compile ms including declines, JIT self-time, helper time). Ratify the NOT-DOING JIT trade here. | — | Cheapest wins, and it produces the data that validates everything else |
| 0030.001 | P3: compact exits, compile cost, background compile | 000 | Its side table and freed line budget are prerequisites for 002 |
| 0030.002 | P4: uniform entry, lean calls, frame unification | 001 | Makes deopts cheap and OSR entry free |
| 0030.003 | P5 + P6: inlining and OSR | 002 | — |
| 0030.004 | P2: runtime/builtins lane, no JIT | — | Runs in parallel throughout; ships to all targets |

**Decision gate after 0030.002:** re-baseline, then decide on 0030.005 (P7, the Quick pipeline) only if the Prettier prototype clears the 1.3× bar.
