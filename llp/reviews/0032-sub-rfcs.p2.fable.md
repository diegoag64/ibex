# Panel Review — LLP 0030.000–0030.004 (Pass 2, Blind)

- **Seat:** Seat 2 (wt 2) — Fable (`claude -p --model fable --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0030.000`–`0030.004` (Pass 2 revised)
- **Verbatim output:**

---

# Pass 2 review — LLP 0030.000–0030.004 (Fable seat)

| Sub-RFC | Verdict |
|---|---|
| 0030.000 | **APPROVE WITH MINOR REVISIONS** — findings 3, 4 |
| 0030.001 | **APPROVE WITH MINOR REVISIONS** — finding 2 |
| 0030.002 | **APPROVE** |
| 0030.003 | **APPROVE WITH MINOR REVISIONS** — finding 1 must be written into §2.3.2 before OSR is implemented |
| 0030.004 | **APPROVE** |
| **Overall** | **APPROVE WITH MINOR REVISIONS** |

The four Pass 1 direction changes hold against the source. Four load-bearing gaps remain, each with a small local fix. Everything below was checked by reading code; I built and ran nothing.

## 1. 0030.003 §2.3 — OSR can re-enter itself through deopt with no depth bound and no eviction

**Issue.** OSR is the first path that re-enters JIT inside the same frame, and nothing stops it from nesting.
- `L_osr_dispatch` does `vm->jit_depth++` but never tests `jit_depth < IBEX_AOT_MAX_DEPTH`. Every other INT→JIT entry does (`dispatch.c:1000`).
- A deopt inside `osr_fn` runs the frame to completion in a nested `ibex_dispatch_enter` (`jit_rt.rs:129-133`). That nested interpreter reaches `L_refill_budget` 16,384 ticks later (`vm.rs:34`) and enters the same `osr_fn` again, which hits the same guard.
- Eviction is keyed on `m.jit_fns[fn_id].is_some()` (`jit_rt.rs:146-150`). A once-called function like `Delaunay.update` has no `jit_fns` entry, so a deopting OSR entry is never retired.

**Why fundamental.** Each cycle stacks a JIT frame, the exit handler and a `0x2f8`-byte dispatch frame, which I estimate at over 1 KB. A loop of about 100M backedges nests about 6,000 deep, which is a native stack overflow from an ordinary speculation miss.

**Instead.**
- Gate OSR entry on `vm->jit_depth < IBEX_AOT_MAX_DEPTH`.
- Give `jit_osr_fns` entries their own deopt count; for the pilot, retire an entry on its first deopt.

Two smaller defects in the same snippet:
- **Throw path.** It computes `fp->saved_ip - fp->call_len`, but frames pushed by JIT or AOT callers have `call_len == 0`. The canonical unwinder backs up 1 byte in that case (`slow_calls.rs:581-586`). Since the pilot is gated to `exc_count == 0`, drop the manual pop and use `HANDLE_THROW(vm->exception)` with `fp` unchanged.
- **Prologue deopt.** The root-stack-exhausted branch jumps to deopt stub 0 (`x86_64.rs:232-277`), which restarts at pc 0. In an `osr_fn` it must resume at the OSR pc with an empty reg map.

## 2. 0030.001 §2.3 — the shared stub page has no Arm A home

**Issue.** §2.2 was fixed so both arms share the exit table, but §2.3 is Arm B only while changing the shared emitter.
- Both arms go through `emit_x86_64` (`lib.rs:99,180`).
- Arm A objects are self-contained position-independent blobs whose only outward references go through `vm->jit_helpers` (`x86_64.rs:511-515`, `driver_obj.rs:5-12`).
- The stub slab is allocated in `install_runtime_jit`, and `vm->jit_stubs` is `#[cfg(feature = "jit")]`. Arm A has neither.

**Why fundamental.** As written, either Arm A `--aot=ssa` calls through a missing table, or the per-function stub emitters stay. If they stay, the "deletes ~550+ lines", "every file below 1,250" and "0 B per-site farcode" claims fail. 0030.002 §2.3 also calls `[r12 + VM_OFF_JIT_STUBS + …]` unconditionally.

**Instead.**
- Emit the stub blob with the same position-independent emitter for both arms.
- Arm B copies it into the slab. Arm A emits it once into `.text` with a relocated pointer table beside `ibex_ssa_fns`, installed by `ibex_aot_main`.
- Make `VmState::jit_stubs` unconditional, like `jit_helpers` (state only, no code).
- Add an Arm A test that takes a stub miss path.

## 3. 0030.000 §2.2.1 / §2.2.6 — the new pause flushes meet allocation sinking and frame-coupled builtins

**Issue (sinking).** A sunk object live across a paused builtin or getter is flushed as `undefined`.
- `sink.rs:96-108` treats only `Call`/`CallProp` deopt states as escapes.
- A `VirtualObj` has no location (`lir.rs:423`), so `materialize_val_to_scr0` writes `undefined` for it (`x86_64.rs:726-728`, `:326`).
- The planned `--step-fuel 7` test only catches this if a sunk literal happens to be live across the pause.

**Issue (builtins).** "Any `CallBuiltin`" admits builtins that read the caller frame directly. `CallSuperForward` copies `fp->regs[0..argc]` (`modules_rt.rs:1045-1062`), and JIT code does not keep `fp->regs` current. `CallArgc`, `GetNewTarget` and `CallSuper*` are similarly coupled to the frame.

**Why fundamental.** The first is a silent wrong result on resume under `--fuel`; the second is a correctness assumption the RFC never states.

**Instead.**
- Extend the sink escape rule to every op that gains a pause flush, or land 0030.001 §2.2 first, since its handler materializes `VirtualObj` on all exit kinds.
- Add a test with a sunk literal live across a paused `CopyDataProperties`.
- Lower an explicit allowlist of frame-independent builtins (the census set) and leave the rest on cold deopt.

## 4. 0030.000 §2.3 — the generic-IC recompile does not make a function deopt-free, and the eviction count has no reason bit

**Issue.**
- The flag only changes lowering at `build.rs:710-865`. The inliner still reads `snap.ic_hints` on generic `GetById` + `Call` and emits shape and epoch guards (`build_inline_cfg.rs:113-130`). `this` sites also stay guarded.
- "Count speculation deopts only" needs the reason at run time, but 0030.001's `JitExitEntry` carries only `kind`. Cold unsupported-op deopts and the root-stack deopt would still count toward eviction.

**Why it matters.** The exit metric "0 deopts after at most 1 recompile on `ro2`" is not guaranteed. A function can still take the second eviction and the permanent ban.

**Instead.**
- Add a one-byte reason to `JitExitEntry`.
- On eviction, record the deopting bytecode pcs (already gathered for stats) and remove speculation at those pcs on recompile, including inlining at that call pc. This also keeps the good monomorphic guards elsewhere in the function.

## Checked and holding

- **Exit table (0030.001):**
  - `ALLOC_GP`/`ALLOC_FP` match `x86_64.rs:48-64`.
  - The `lea rsp,[rbp-40]` teardown matches the prologue (`x86_64.rs:238-246`).
  - Hot and far code are one contiguous blob with cross-section `rel32` fixups (`arch/mod.rs`), so the RIP-relative table works for both arms.
  - Every `Loc` kind, including `RematUpval`, has a Phase 1 source.
- **Builtin pause (0030.000):** resuming at `bc_pc` matches `PREP_SLOW`/`CHECK_SLOW_STATUS` (`dispatch.c:969-993`).
- **Root scan (0030.000):** `sync_heap_from_state` already derives `active_frames`, so the audit burden is the same one that exists today.
- **Getter frames (0030.000):** inlined bodies never emit generic `GetById` (they fall back to `GetByVal`, `build_inline_cfg.rs:882-893`), so a getter frame cannot be pushed mid-inline.
- **JIT→INT entry (0030.002):** the prepared entry performs the same validations as `aot_compact_call_finish` (`dispatch_aot_helpers.c:754-833`), and nesting stays bounded.
- **Inline `Pic4` (0030.002):** the `slot < inline_cap` test mirrors `inline_read_own_slot` (`dispatch_shared.inc.c:366-370`).
- **Eager guard (0030.003):** `known_ta_kind` is already tracked at `build.rs:722-728`, so the eager `GuardTypedArray` is a local change.
- **OSR fuel (0030.003):** the tick is paid before `L_refill_budget`, and `ibex_dispatch_call_jit` would charge again (`dispatch_abi.h:763`), as the RFC says.
- **`Map.keys()` (0030.004):** the four invariants match `dispatch_fast_w21.c:1004-1047`.

Naming slips, not blocking:
- `ibex_try_define_own_fast` is `ibex_try_create_data_prop_fast` (`dispatch_obj.inc.c:486`).
- `alloc_object_from_template` is `ibex_slow_new_object_buf`.
- 0030.000 has no cap plan for `x86_64_alloc.rs` (1,382 lines) or `x86_64.rs` (1,434), where its emitter work lands before 0030.001's deletions.
