# Panel Review — LLP 0029 (Pass 2, Blind)

- **Seat:** Seat 1 (wt 1) — Neon (`google/gemini-4-neon`, read-only blind research subagent; headless `agy` hit sandbox command-permission prompt)
- **Date:** 2026-12-11
- **Target:** `llp/0029-opt-in-two-tier-rust-jit.rfc.md` (Pass 2 revision)
- **Verbatim output:**

---

# Seat 1 (Neon) — Pass 2 Blind Review of `llp/0029-opt-in-two-tier-rust-jit.rfc.md`

Pass 2 is a major structural improvement over a two-tier JIT: dropping the standalone baseline JIT, keeping GC roots in `reg_stack` without a native stack walker, separating `jit_fn` from `'static` `aot_fn`, splitting `proto_mutation_epoch` from GC's `proto_epoch`, banning runtime code patching, and declaring `--features jit` outside `TCB.md`'s verified `T1b` boundary all eliminate genuine architecture-level contradictions.

Verification against `HEAD` (`0f23c69`) still surfaces **four fundamental issues** that break load-bearing invariants or exit gates in the current draft.

---

## Fundamental Issues (Most Serious First)

### 1. Expanding `CallFrame::num_regs` by `jit_tagged_spills` breaks every `fp->num_regs` caller/callee invariant and aliases `CallFrame::argc` / `OP_NEW_REST_ARRAY` / `CallSuperForward` / setter scratch slots
**The issue (§4.1, lines 86–89):**
§4.1 proposes:
> *"Every JIT function reserves `CallFrame::num_regs = bc_num_regs + jit_tagged_spills` slots inside `reg_stack` (initialized to `ETAG_UNDEFINED` on entry)."*

Checking `crates/ibex-vm/src/` shows that `CallFrame::num_regs` is **not** a private frame-size hint owned by the callee — it is set by **callers** from `fm->num_regs` (`_fregs = max(argc, fm->num_regs)`) and relied on by multiple runtime subsystems as the exact bytecode register window:
1. **Callers allocate the frame before knowing JIT spill counts:** Every call site in `dispatch.c` (`TRY_CALL_CLOSURE` line 1048–1050, `ibex_try_construct_fast` line 506, `ibex_try_push_getter_frame` line 361, `ibex_try_push_proxy_get_frame` line 323, `ibex_try_fn_call_fast` line 730, `ibex_try_bound_fn_fast` line 798), `dispatch_fast_w18.c` (`ibex_try_push_setter_frame` line 74, `ibex_try_array_hof_fast` line 1125), `dispatch_fast_w21.c` (lines 160, 541), `dispatch_aot_helpers.c` (lines 765, 942), and `vm_exec.rs` (`enter_closure_inner` line 193, 211) allocates `new_regs = regs + fp->num_regs` and sets `nxt->num_regs = max(argc, fm->num_regs)`. A JIT callee cannot expand `fp->num_regs` in its prologue without checking `reg_stack_end` (and what happens if `reg_stack` is full or if `argc > bc_num_regs`?).
2. **Extra arguments (`argc > bc_num_regs`) collide with `fp->regs[bc_num_regs .. bc_num_regs + jit_tagged_spills]`:** `vm_exec.rs:211-224`, `dispatch.c:1050`, `dispatch_coll.c:815` (`ibex_try_new_rest_array_fast`), `slow_calls.rs:607-621` (`ibex_slow_new_rest_array`), `dispatch.c:578` (`BID_CALL_SUPER_FORWARD`), and `modules_rt.rs:1027` (`builtin_call_super_forward`) store rest/excess arguments at `fp->regs[0 .. argc]` — directly overlapping `fp->regs[bc_num_regs ..]` whenever `argc > bc_num_regs`! Writing a JIT spill slot to `fp->regs[bc_num_regs + k]` silently clobbers excess arguments, and `OP_NEW_REST_ARRAY` / `CallSuperForward` read `fp->regs[start..argc]` (and even return `DISPATCH_VERIFY_ERR` if a `PTAG_CELL` lands there).
3. **`ibex_try_push_setter_frame` hard-caps `fp->num_regs <= 254` and writes into `regs[fp->num_regs]` (`dispatch_fast_w18.c:63, 87`):** `uint8_t scratch_dst = (uint8_t)fp->num_regs;` uses `fp->num_regs` as a `u8` index into the caller's register window.
4. **Deopt / OSR into `dispatch.c` and `FuncExecMeta::num_regs`:** Mutating `fm->num_regs` after JIT compilation would shift `fp->num_regs` for all future frames (breaking `CallSuperForward` if `argc > bc_num_regs`, and breaking `RealmTemplate` module reuse where `fm->num_regs` stays `meta.num_regs`).

**Why it is fundamental:**
The entire zero-native-stack-walker GC rooting model (§4.1) depends on where JIT-spilled tagged values live. If `fp->regs[bc_num_regs..]` collides with `argc` rest-arg slots or caller-allocated frame sizes, you get silent memory/argument corruption or missed GC roots under `IBEX_GC_STRESS=1`.

**What to do instead:**
Make the spill-slot invariant exact and collision-free:
- **Option A (cleanest, zero collision with `argc`):** Keep `fp->regs[0 .. max(bc_num_regs, argc)]` strictly identical to `dispatch.c`, and store JIT-only tagged spill slots in a **dedicated, VM-owned contiguous `jit_root_stack: Box<[Value]>`** (or reserved tail slice scanned by `VmRoots::visit_roots`, e.g., `vm->jit_roots_sp` bump pointer pushed/popped on JIT prologue/epilogue and unwound on throw/deopt/pause). Zero interaction with `fp->num_regs`, `argc`, `OP_NEW_REST_ARRAY`, `CallSuperForward`, `ibex_try_push_setter_frame`, or `RealmTemplate`.
- **Option B (still in `reg_stack`):** Keep `fm->num_regs` untouched, forbid JIT tagged spills past `bc_num_regs` whenever `argc > bc_num_regs` (or allocate JIT spills at `fp->regs + max(bc_num_regs, argc)` in the JIT prologue with a `reg_stack_end` check + `fp->num_regs` bump, and clamp `CallSuperForward` / `OP_NEW_REST_ARRAY` to `min(argc, ...)` — noting that `OP_NEW_REST_ARRAY` already uses `fp->argc`, while `CallSuperForward` uses `min(fp->argc, fp->num_regs)`). Option A is materially simpler and eliminates every cross-cutting `fp->num_regs` hazard.

---

### 2. Missing deoptimization-to-interpreter mechanism for mid-function bailouts & OSR entry for single-invocation hot loops (blocks Phase 1B targets on `S2a`, `j4-schema`, and 10 apps)
**The issue (§4.2, §5, §7 Phase 1A/1B):**
Look carefully at how `dispatch.c` and `ibex-aot` currently execute native functions (`dispatch_abi.h:709-743`, `dispatch.c:1420-1439`, `vm_exec.rs:324-340`, `fuel.rs:690-696`):
1. **No mid-function deopt return path exists in `dispatch.c`:** `IbexAotFn` returns only `DISPATCH_OK` (function finished), `DISPATCH_THROW`, `DISPATCH_OOM`, or `DISPATCH_BUDGET` (which unwinds the **entire** native call stack all the way back to Rust `enter_closure_inner` / `resume_with_fuel`). In §4.2 (line 94) and §5 (`deopt.rs`, line 134), the RFC assumes that on a speculative guard failure (`farcode` exit), a JIT frame materializes `fp->regs` and "returns to `dispatch.c`" to finish executing the rest of the function at bytecode `pc`. **How?**
   - If the JIT frame is called from `dispatch.c` (`L_call_aot_slow`), returning a new status `DISPATCH_DEOPT` with `(vm->cur_ip, fp)` lets `dispatch.c` set `fp = nxt; regs = nxt->regs; ics = fm->ics; NEXT_AT(vm->cur_ip)` cleanly — **only if** the caller was `dispatch.c`.
   - If JIT function `A` directly called JIT function `B` (`JIT→JIT`, §5 line 139), and `B` deopts mid-function, `B` cannot unwind `A`'s native stack frame! `B` must either transfer synchronously into `ibex_dispatch_enter` with `entry_fp = B's fp` (running `B` to completion in C and returning `DISPATCH_OK`/`THROW`/`BUDGET` to `A` — just like `ibex_aot_dispatch_interpreted` at `aot_rt.rs:469` does, but starting at `cur_ip != fm->code`!) **or** every JIT→JIT call must be prepared to handle `DISPATCH_DEOPT` by calling a C resume trampoline. That resume trampoline also interacts with `vm->aot_depth` / `jit_depth` and `entry_fp` nesting, and if a deopted callee subsequently hits `DISPATCH_BUDGET`, `A` must have canonical `fp->regs` and `saved_ip` already materialized before every JIT→JIT call so `resume_with_fuel` can resume `A` in `dispatch.c` after unwinding the native stack!
   - Notice the subtle contradiction with §4.2 line 92–94: if `A` holds unboxed/sunk state across a non-inlined JIT→JIT call to `B`, and `B` pauses on `DISPATCH_BUDGET`, `A`'s native stack frame is unwound immediately and `resume_with_fuel` resumes `A` in `dispatch.c` (`fuel.rs:694-695`). Therefore, **every** non-inlined call (not just throws/fuel) requires `A` to have its exact `bc_regs` canonicalized in `fp->regs` AND `nxt->saved_ip = A_code + post_call_pc` set **before** the call — which also means any `DISPATCH_BUDGET` inside `B` resumes `B` in `dispatch.c`, and when `B` returns via `OP_RET`, `dispatch.c` executes `NEXT_AT(fp->saved_ip)` directly into `A`'s bytecode! That works *only* if the RFC explicitly specifies this `DISPATCH_DEOPT` trampoline (`ibex_jit_resume_interpreted_at(vm, fp, deopt_ip, out_ret)`) and canonical pre-call `fp->regs` spill + post-call reload (which is also required for moving GC anyway).
2. **Loop-only hot functions (`mixHash` / `j4-schema` / `spatial-delaunay-rbush` / benchmark harnesses) cannot hit Phase 1B targets without OSR-in OR explicit confirmation that every target's hot loops are in multi-call functions:**
   §4.2 line 97 says *"trigger JIT after `~16–32` calls / `~256` loop iterations even on `3–39 ms` runs"*, and §1/§7 list `spatial-delaunay-rbush`, `css-linter-postcss`, `j4-schema`, and `S2a-CPU`. If a top-level script or once-called driver function contains a 100k-iteration loop (common in microbenchmarks and top-level harnesses), a loop-backedge hotness counter triggers compilation **mid-loop**, which does nothing for that invocation unless **OSR-entry** into the loop header exists! Yet the RFC dropped `REFILL_BUDGET_AT` OSR and never specifies whether OSR-entry exists in Stage A/B or is cut (meaning backedge-triggered compiles only take effect on the *next* call).

**Why it is fundamental:**
Deopt-resume across `JIT→JIT`, `C→JIT`, and `DISPATCH_BUDGET` is the single trickiest runtime seam in a speculative JIT; leaving it unspecified means Stage A/B's calling convention, frame layout, and `farcode` exit stubs will need redesign mid-implementation. And if backedge hotness expects mid-loop speedup without OSR-entry, compilation latency is paid during the run for zero benefit on single-call loop functions.

**What to do instead:**
1. Specify the exact **deopt-resume contract** in §4.2: on guard failure, `farcode` materializes sunk allocations + live `bc_regs` into `fp->regs` (handling OOM cleanly), sets `vm->cur_ip = fm->code + deopt_pc`, and calls a 15-line C/Rust trampoline `ibex_jit_deopt_to_interp(vm, fp, deopt_ip, out_ret)` (identical to `ibex_aot_dispatch_interpreted`, saving/restoring `vm->entry_fp = fp`, entering `ibex_dispatch_enter` at `deopt_ip`, and returning `DISPATCH_OK`/`THROW`/`OOM`/`BUDGET` to the caller). That makes `C→JIT` and `JIT→JIT` identical and needs zero `DISPATCH_DEOPT` unwinding across native frames.
2. Explicitly decide **OSR-entry**: either cut OSR-entry in Phase 1A/1B (verify first that all hot loops in the 10 apps, `j4-schema`, and `S2a-CPU` are called ≥ 16–32 times; compile on entry only — removing backedge hotness sampling from `dispatch.c`'s hot loop branches!) OR specify loop-header OSR-entry explicitly (which is trivial when `fp->regs` is canonical and entry jumps to a loop-header OSR stub reading `fp->regs`).

---

### 3. The RFC's `rules/NOT-DOING.md` scope trade is structurally hollow (and violates `rules/RULES.md`'s 700-word budget if carelessly amended)
**The issue (§3, lines 65–70; `rules/NOT-DOING.md`; `rules/RULES.md`):**
1. **`rules/NOT-DOING.md` rule:** *"Moving something off this list: Write one line naming what it unblocks, and take something off the doing-list in the same PR. If nothing can come off, the answer is no."*
   What does §3 take off the doing-list? *"Freeze and retire further general-JS optimization work in `crates/ibex-aot` (no new `CountedLoop` matchers, no large-bundle C11 selective-AOT throughput tuning...)"*.
   Look at `rules/NOT-DOING.md:24-25` and `LLP 0026 §5`: **"default per-app Clang AOT CLI packaging"** is *already* on `NOT-DOING.md`, and `LLP 0024` + `LLP 0026` are already marked `Implemented`! You are proposing to add a **20–25k LOC optimizing compiler + two ISA assemblers + W^X runtime + Lean 4/Z3 proof suite** in exchange for freezing a subsystem (`crates/ibex-aot` JS C11 tuning) that isn't currently on an active doing-list (indeed, `crates/ibex-aot` is *not* even being deleted yet — §7 relegates replacing it to an *"exploratory future — not a binding phase"*!). That means for the entire foreseeable future, the repo carries **four** execution/compilation tiers (`dispatch.c`, `ibex-aot` C11 JS, `ibex-ts` `.ibx.ts`, and `ibex-jit`) — violating `RULES.md`'s *"Delete; don't deprecate"* and *"stop this repository accreting apparatus faster than anyone can remove it"*.
2. **Furthermore, `rules/RULES.md` is currently 665 words out of its CI-enforced 700-word cap (`scripts/caps.mjs:73-79`)!** There are only **35 words of headroom** in `rules/RULES.md` (and amending line 58 without trimming elsewhere will trip `cap:words` in `caps.mjs`).
3. **Also check `llp/0000-ibex3.explainer.md` and `llp/foundation/0004-aot-native-compilation.rfc.md`:** Both foundation documents codify the "no JIT" / "AOT C11" architecture. Leaving `crates/ibex-aot` alive indefinitely while building `ibex-jit` means every future `.ibc` opcode or cell-layout change must be updated across `dispatch.c`, `ibex-aot`, AND `ibex-jit`.

**Why it is fundamental:**
`rules/NOT-DOING.md` and `rules/RULES.md` are explicitly binding governance constraints. Trading a massive, multi-month speculative compiler against a soft freeze on already-completed work is not a real trade — it is pure scope accretion.

**What to do instead:**
Make the trade real and concrete in the ratifying PR:
- Either **name actual active/planned work being cut or deleted** (e.g., explicitly defer `LLP 0015` Phase 2's 45k-LOC `#![no_std]` built-ins rewrite and CN C-dispatch proofs, AND commit to a concrete kill-or-delete milestone for `crates/ibex-aot`'s JS C11 codegen — e.g., deleting `ibex-aot`'s `loop_opt*`/`ta_opt`/`dataview_opt` JS C11 passes once Phase 1B/2 lands, keeping only `.ibx.ts` leaf linking + `.ibc` standalone packaging),
- And tighten `rules/RULES.md:58` concisely within the 700-word cap (e.g., replacing words rather than appending a 35-word paragraph).

---

### 4. Phase 1B's timeline, LOC/binary-size budgets, and Lean 4/Z3 proof scope are internally inconsistent — and Phase 1A's zero-overhead claim for `--features jit` conflicts with its VM hooks
**The issue (§2, §4.2, §4.3, §5, §6, §7):**
1. **Unstated C/Rust runtime overhead on non-JIT builds vs. Phase 1A gate (`0 B`, `<= 1%`):**
   Look at the prerequisite VM hooks in §4.2–4.3 and §7 Phase 1A:
   - Adding a per-function `u16` hotness counter check on every `TRY_CALL_CLOSURE` (and possibly loop backedges) in `dispatch.c` + `dispatch_call.inc.c` + `dispatch_fast_w18.c` + `dispatch_fast_w21.c` (there are **9 distinct `aot_fn` dispatch sites** across 5 C/Rust files, not 1!).
   - Splitting `proto_mutation_epoch` from GC's `proto_epoch` across `shape.rs`, `object.rs`, `object_put.rs`, `descriptor.rs`, `vm.rs`, `realm_template*.rs` (remember `dispatch_abi.h` / `VmState` already has 30+ sites comparing `vm->proto_epoch`, and `ShapeTable::can_rewind_to` / `RealmTemplate` checks `self.proto_epoch == tmpl.proto_epoch`).
   - Adding `vm->jit_fns` and `vm->jit_helpers` fields to `VmState` (`abi.rs` + `dispatch_abi.h`).
   If those hooks are not strictly `#[cfg(feature = "jit")]` / `#ifdef IBEX_JIT` gated (zero fields in `VmState`, zero instructions in `TRY_CALL_CLOSURE` when `--features jit` is off), the `0 B` binary delta gate in Phase 1A fails. Conversely, if `VmState` layout changes under `#[cfg(feature = "jit")]`, `c_abi_parity.rs` and `dispatch_abi.h` `_Static_assert`s need conditional compilation too — which should be explicitly called out as `#ifdef IBEX_JIT` so default/iOS builds truly pay 0 bytes and 0 branches.
2. **Scope vs. reality in Phase 1B (lines 173–188):**
   Phase 1B bundles into a single phase: (a) a `WarpOracle`-style snapshot + speculative type/shape specialization + cross-block `f64`/`i32` unboxing + dominator-tree `prove` poset + effect-guided LICM, (b) speculative closure & intrinsic inlining, (c) LuaJIT-style allocation sinking with `farcode` guard-exit materialization (one of the most subtle compiler passes ever built — handling partial escape, aliased stores, and OOM during materialization!), (d) GVN + load/store forwarding, **AND** (e) machine-checked Lean 4 + Z3 proofs (`JitOpt.lean`, `jit_rules.smt2`, `Gc.lean`, `ShapePic.lean`, `0 sorry`) — all inside `<= 700 KiB` stripped binary size and targeting `j4-schema <= 2.0 ms` (`3.0×` over interp) and `10-app total <= 360 ms`.
   - Look closely at `j4-schema` (`6.12 ms → <= 2.0 ms`) and `css-linter-postcss` (`49 ms → <= 25 ms`): in `LLP 0024` (§2.3), `css-linter-postcss` spends **`18%` of CPU in `RegExp.test`** and `nextToken` is a giant function (`> 4 KiB` bytecode — **which §4.4's `4 KiB` bytecode / `512` IR node per-compile cap would refuse to compile!**). Wait — check that directly! §1 line 36 cites `nextToken` (`534 KiB` C in AOT) as a prime target for `ibex-jit` (`css-linter-postcss: 49 → <= 25 ms`), while §4.4 line 110 caps compilation at `4 KiB` bytecode / `512` IR nodes! A giant tokenizer/switch function like `nextToken` or Prettier's `f:2235` easily exceeds `512` SSA IR nodes (512 IR nodes is only ~100–150 bytecode instructions!). That cap would silently skip the exact hot functions needed to hit the Phase 1B exit gate.
   - Similarly, `Formal` Lean 4 proofs of `Gc.lean` / `ShapePic.lean` are currently **hand-written models** (`formal/IbexFormal/` is ~6K LOC of models, *not* linked to Rust source — per `LLP 0015 §2.1`), and `ShapePic.lean` already lags `HEAD` (`DICT_PROPERTY_THRESHOLD = 64` in `ShapePic.lean:104` vs `256` in `shape.rs:148`, and only 6 of 20 `PIC_*` kinds). Requiring `JitOpt.lean` + `Gc.lean` + `ShapePic.lean` proofs *inside* Phase 1B's exit gate risks stalling compiler iteration on proof maintenance of disconnected models, whereas **Z3 SMT (`QF_FPBV`/`QF_BV`) on the actual declarative rewrite table + `check.rs` symbolic post-RA/safepoint verifier + `JIT-Picking` fuzzer** directly verify the live Rust code.

**Why it is fundamental:**
A `512`-node IR cap contradicts the stated `css-linter-postcss` / `prettier` exit gate; bundling LuaJIT allocation sinking + 4 major speculative passes + 3 Lean 4 model extensions into one monolithic Phase 1B creates a single all-or-nothing delivery risk instead of measurable incremental wins; and ungated VM hooks would violate the `0 B` default/iOS guarantee.

**What to do instead:**
1. Gate all JIT VM hooks behind `#[cfg(feature = "jit")]` / `#ifdef IBEX_JIT` so non-JIT builds literally pay `0 B` and `0` instructions.
2. Raise or make the IR cap realistic for real JS tokenizers/parsers (e.g., `16–32 KiB` bytecode / `8k–16k` IR nodes, verified against actual `.ibc` byte sizes of `nextToken`, `f:2235`, `executeFields`, `_step`, `vObj`), and split Phase 1B into two measurable sub-gates:
   - **1B-1 (Core Speculative SSA):** PIC/type specialization + cross-block `f64`/`i32` unboxing + LICM/`prove` + leaf/intrinsic inlining (measures `spatial-delaunay-rbush`, `S2a`/`mixHash`, `postcss`, `minisearch`) + Z3 verification of `rules.rs` + `check.rs` + `JIT-Picking`.
   - **1B-2 (Allocation Sinking):** LuaJIT-style `sink.rs` specifically gated on `j4-schema` (`<= 2.0 ms`) and allocation-heavy apps — only built if 1B-1 proves the baseline JIT infrastructure hits its targets.
3. Keep Lean 4 meta-theory extensions (`Gc.lean`, `ShapePic.lean`) async/follow-up (or strictly scoped to the pure rewrite/abstract-domain core in `JitOpt.lean` + Z3 `jit_rules.smt2`), rather than gating Phase 1B compiler bring-up on model-only Lean extensions.

---

## Minor Verification Note (Load-Bearing Detail to Fix During Revision)
- **§4.3 Slab retirement check (`active_frames == 0`) is insufficient under `DISPATCH_BUDGET` pause OR re-entrant Rust calls (`nested_rust_depth > 0`) — wait, it IS safe for `DISPATCH_BUDGET` because `DISPATCH_BUDGET` unwinds all native frames, and `active_frames == 0` implies `jit_depth == 0`,** *except* verify one edge case: `Vm::enter_closure_inner` only decrements `active_frames` back to `prev_active` *after* the native call returns, so `active_frames == 0` does guarantee `jit_depth == 0`. However, long-lived server loops or recursive turns that never drop to `active_frames == 0` between compilations (e.g., a long-running event loop running inside JS) will accumulate `retired_slabs` indefinitely until `jit_code_budget` is exhausted; freeing retired slabs when **`vm->jit_depth == 0`** (even if interpreted `active_frames > 0`) is strictly safer and more responsive. Also verify `ibex_try_array_hof_fast` / `ibex_try_array_sort_fast` / `ibex_try_proxy_set_fast` / `ibex_aot_call_native_or_hof` — all of these invoke native `aot_fn` directly (`dispatch_fast_w18.c:1264`, `dispatch_fast_w21.c:206, 295, 787`) and must either route through the `jit_fns` dispatch helper or stay on interpreter fallback when `jit_depth >= 256`.

---

## §8 Decisions

1. **Scope trade ratification (`rules/RULES.md:58` + `rules/NOT-DOING.md`):**
   - **Choice:** **Conditional Yes — ONLY with a real scope removal** (commit to retiring/deleting `crates/ibex-aot`'s JS C11 optimization passes once `ibex-jit` supersedes them, or explicitly take active work like `LLP 0015` Phase 2 off the near-term doing-list, and keep `rules/RULES.md` ≤ 700 words). Do **not** ratify a paper trade that keeps 4 JS backends alive indefinitely.
   - **Confidence:** **0.88**

2. **First architecture (`x86_64` vs. `aarch64`):**
   - **Choice:** **`x86_64` first** (matching this Linux `x86_64` development/CI host and the fresh same-host `Bun 1.4.5` baselines in §1, avoiding remote cross-testing loops during Stage A/B bring-up, while keeping `hir/` + `opt/` + `lir/` arch-independent for Phase 2 `aarch64`).
   - **Confidence:** **0.92**

3. **Parallel iOS runtime trio (`Promise`/`async`, inline `Math.imul`, rope/`JSON.parse`):**
   - **Choice:** **Land first (or as a quick independent PR before Phase 1A)** — they are small, zero-risk, help Exact3 iOS immediately, and give a cleaner attribution baseline for `S2a` (`mixHash` / `JSON.parse`) and `async-sse-pipeline` before measuring Phase 1A/1B JIT lift.
   - **Confidence:** **0.90**

---

## Verdict: **REVISE**

The core architectural pivot (one unified speculative CFG-SSA JIT above `dispatch.c`, `TCB.md` exclusion, immutable RX slabs, `proto_mutation_epoch` split, no code patching) is **sound and well-motivated by the Phase-0 attribution data**. Before ratifying and writing code, revise the RFC to fix the four concrete load-bearing gaps above:
1. Move JIT tagged spill slots off `fp->regs[bc_num_regs..]` (avoiding `argc` / `OP_NEW_REST_ARRAY` / `CallSuperForward` / `ibex_try_push_setter_frame` collisions);
2. Specify the exact mid-function deopt-to-interpreter trampoline (`ibex_jit_deopt_to_interp`) across `C→JIT`, `JIT→JIT`, and `DISPATCH_BUDGET`, and make an explicit yes/no call on OSR-entry;
3. Replace the hollow `ibex-aot` freeze with a real `NOT-DOING.md` scope trade (and fit `RULES.md` under its 700-word cap);
4. Fix the `512`-IR-node cap contradiction against `nextToken`/`prettier`, `#ifdef IBEX_JIT`-gate all VM hooks for true `0 B` default builds, and split Phase 1B into `1B-1` (core speculative SSA + Z3/`check.rs`) and `1B-2` (allocation sinking).
