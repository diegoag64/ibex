# Panel Brainstorm — LLP 0030 (Pass 1, Blind)

- **Seat:** Seat 2 (wt 2) — Fable (`claude -p --model fable --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0030-closing-jit-boundary-and-real-app-gap.research.md`
- **Verbatim output:**

---

I read LLP 0030 and the code it cites; I ran no benchmarks, so every estimate below comes from the LLP's numbers plus code reading.

**Verdict:** <300 ms is not supported by anything in the LLP or the code. My central estimate for a 4–5 sub-RFC series is about 460 ms (range 430–490). Node parity (377) is a stretch, and Bun parity needs a mid-tier with inlining on polymorphic code plus concurrent compilation, which is a larger programme.

## 1. Diagnosis

**The JIT→INT boundary is a deterrent, not where the 265 ms is.** On the 7 flat apps almost nothing is compiled, so the 40 ns path is rarely executed today. Fixing it makes compiling call-heavy code neutral instead of negative (`doDecodeSync` +4 ms → ~0); it does not make it profitable.

**The LLP's own data answers its "critical question" about a baseline tier.** On object/call code the SSA tier already behaves like a baseline JIT:
- There are only 5 allocatable GPRs (`arch/x86_64.rs:48`).
- Every tagged value live across a safepoint is placed in a memory `RootSlot` (`lir.rs:381-389`).
- Every property or call op goes through a shared stub or helper.

Forced onto that code it measures 1.13× (`nextToken` steady-state) and 0.95× (`doDecodeSync`). That is the measured value of removing dispatch without specialising the op, and a new template tier would land in the same place.

**Call cost is the main event, but it is the frame protocol, not the boundary.**
- The §3.1 microbench is confounded: the INT row's three columns (26/36/30 ns) are all interpreted, so the leaf bodies differ. Like-for-like, JIT→JIT is 36 → 26 ns, a saving of only 10 ns per call.
- `emit_direct_call_shared_stub` (`x86_64_call.rs:88-277`) re-derives about ten facts per call that are compile-time constants for a monomorphic site: closure kind, module, `num_funcs` bound, ctor flag, `nregs`, and so on.
- Args are copied twice (`:467-469`, then `:182-196`), followed by a scalar undefined-fill loop (`:198-211`), and the result returns through memory.
- §3.2 and §4 overstate the spill cost: it is 4 pushes plus only the XMMs in use (`x86_64.rs:468-488`), not "16+ regs".

**Compile latency is an implementation problem, not an architectural one.** 43 ms for 1,221 instructions is about 35 µs per bytecode instruction; emitting 560 KiB of bytes cannot cost that. No per-phase timing exists, so this is unmeasured, but the code-level suspects are:
- Liveness is a `Vec<HashSet<ValId>>` fixpoint that rebuilds sets per block per iteration (`lir.rs:84-186`).
- `run_rules` does up to 6 sweeps (`rules.rs:243`) and is invoked 4 times (`lib.rs:118-144`), with `op.clone()` per instruction and a scan over all blocks per rewrite (`rules.rs:279-284`).
- `prove` ×2 plus GVN run even when the function has no numeric loop (`lib.rs:140-147`).

**Farcode bloat has two specific sources beyond "per-site stubs".**
- Each call site allocates a deopt stub it never jumps to (`x86_64_call.rs:465`, `_dlbl`), which is dead unless a guard shares the id.
- Each call site also emits a second inline copy of the full register materialisation for `STATUS_BUDGET` (`:622-631`).
- Each stub open-codes one store per live register (`x86_64_stubs.rs:909-955`).

**The "Deopts: 10" rows are static exits, not speculation failures.** `build.rs:1382-1389` turns any unsupported op into `Terminator::Deopt`, and `jit_rt.rs:138-171` then counts each hit as failed speculation and evicts after 4. The generic helper `ibex_jit_call_builtin` already exists (`jit_rt.rs:377`); the builder just doesn't use it beyond three builtin ids (`build.rs:1341-1381`).

**What the LLP is missing:**
- **Call counts per app.** Calls × ns/call sizes the biggest lever, and it is not reported.
- **A breakdown of interpreter time** into dispatch, property access, calls, allocation and builtins.
- **Total compile ms inside the 564.**
- **Noise bounds.** "Wins −1 ms" on 3-run medians is not resolvable.
- **The object-model tax.** 32-bit SmallValue pack/unpack and boxed doubles are unmeasured.
- **The metric caveat.** On internal ms the JIT is 1.5× Node (564 vs 377); "beats Node" holds only on wall time.

## 2. Proposals, ranked by ms per unit of complexity

| # | Proposal | Est. ms | Complexity |
|---|---|---:|---|
| 1 | Compile-cost collapse | −12 to −20 direct; enables 3–5 | Low–medium |
| 2 | No-cliff lowering | −10 to −18 | Low |
| 3 | Monomorphic direct call + inliner budgets | −30 to −50 | Medium |
| 4 | Lean JIT→INT entry + replace gates | −5 to −10; required by 3 | Low |
| 5 | OSR entry via fuel-slice sampling | −5 to −10 | Medium-low |
| 6 | Soft inline ICs | folded into 2 and 3 | Medium |
| 7 | Off-thread compile (conditional) | −5 to −15 | Medium |

1. **Compile-cost collapse.**
   - Add phase timers under the existing `IBEX_JIT_TRACE`.
   - Use bitset liveness, and index-based insertion in `rules.rs`.
   - Skip `prove`/GVN/sink when the function has no numeric loop.
   - Replace open-coded deopt, budget and throw materialisation with a compact `(bc_reg, Loc)` table and one shared trampoline; delete the dead per-call stub.
   - Target: `renderElement` under 3 ms and 60 KiB, `nextToken` under 0.4 ms.

2. **No-cliff lowering.**
   - Lower generic `CallBuiltin` through the existing helper; add `NewCell`, string `str[i]`, and `argc > 8`.
   - Stop counting static exits toward eviction, or refuse to compile when one sits on a non-cold path.
   - Unlocks `executeQuerySpec`, `createPath`, `Qr`, `Df`.

3. **Monomorphic direct call.**
   - When `mono_callees` names the callee, guard closure identity once, then bake in `nregs`, flags and fill count.
   - Store args straight into `nr[]` and return the value in a register.
   - Raise the inliner caps: 160 bytes / 48 instructions / 24 regs (`build_inline_helpers.rs:716-731`) and 24 sites (`build_inline_cfg.rs:38`). `doDecodeSync` has 62 `CallProp`s.
   - Target: about 20 → 7 ns per call. Most of the gain lands on protocols (−15 to −25) and Prettier.

4. **Lean JIT→INT entry and gate replacement.**
   - Add a C entry that skips the Rust `SlowEntryGuard` and the redundant `ensure_verified` (`aot_rt.rs:478-479`; `cfm->code` was already checked at `dispatch_aot_helpers.c:757`).
   - Replace the two heuristic gates (`build_cfg.rs:16-232` and `788-973`), which encode the old costs, with a small cost model.

5. **OSR via slice sampling.**
   - `L_refill_budget` already publishes `fp` and `cur_ip` every 16,384 ticks (`dispatch.c:1185-1193`), so sampling there has zero hot-path cost and is fuel-deterministic.
   - The JIT ABI already reads entry registers from `fp->regs`, so an OSR variant is "build the CFG from the loop header".
   - Targets `Delaunay.update` and the GraphQL loops.

6. **Soft inline ICs.**
   - For `GetById`/`PutById`, emit an inline shape compare and slot load that falls through to the shared stub on a miss, instead of deopting.
   - This is what turns `ro2`-style polymorphic sites from eviction into a slow path.

7. **Off-thread compile.**
   - `FeedbackSnapshot` holds ids only (`snapshot.rs:60`), and compilation is a pure function of (view, fn, snapshot, config) (`lib.rs:91`).
   - Install at slice refill; fuel parity is unaffected.
   - Only worth doing if synchronous compile is still over ~3% of suite time after proposal 1.

Runtime items stay in the Wave 25 lane: `Map.keys()` `for..of` without iterator allocation, boxed-double churn, `CopyDataProperties`. I'd guess −15 to −25 including the async driver, but each needs wall-time proof first.

## 3. Traps to avoid

- **A second (template or copy-and-patch) compiler.** It would deliver the 1.0–1.15× the current tier already shows on this code, at the cost of a second emitter on two architectures, a second root story and a second fuel-parity proof. The inline fast paths that actually pay can live in the existing emitter.
- **Restructuring `dispatch.c` to shave the 776-byte prologue** (tail-call handlers or a leaf interpreter). It puts the interpreter at risk for a boundary that becomes rare once callees compile.
- **Register-argument or frameless JIT→JIT calls.** GC scanning, deopt and `STATUS_BUDGET` resume all need a materialised `CallFrame`; the specialised push gets most of the gain.
- **More clauses in the profitability gates.** They are already ~400 lines of thresholds named after benchmark functions, which is overfitting to the 10 apps.
- **Sub-noise micro-wins** such as a WeakMap PIC for `z3`, inlining `RegExpLitTest`, or `Symbol()`.
- **More numeric-kernel tuning as the main line** (`_step` hoist, `quickselect` comparator cloning). It is worth −6 to −8 ms as filler, but it moves none of the 7 flat apps.

## 4. Decomposition

1. **0030.000 — Compile cost and exit tables** (proposal 1). First, because it removes the compile-versus-steady-state confound from every later measurement and makes experiments cheap. It should also report call counts and total compile ms per app.
2. **0030.001 — No-cliff lowering** (proposals 2 and 6). Cheap and independent of the rest.
3. **0030.002 — Call protocol v2** (proposals 3 and 4). The big one. It depends on .000 for code size and on .001 so that callees actually compile. `x86_64_call.rs` is at 1,433 lines, so it needs a new file.
4. **0030.003 — OSR entry** (proposal 5). Orthogonal; can run in parallel with .002.
5. **0030.004 — Off-thread compile.** Conditional on .000's numbers.

Expected trajectory: about 545 after .000, 530 after .001, 485 after .002, 475 after .003, and about 460 with the runtime lane.

The one measurement that would change my estimate is a `perf` split of the Prettier interpreter run plus its call count. If calls are more than 35% of the time, .002's ceiling is materially higher.
