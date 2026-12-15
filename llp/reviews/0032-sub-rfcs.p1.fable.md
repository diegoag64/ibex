# Panel Review — LLP 0030.000–0030.004 (Pass 1, Blind)

- **Seat:** Seat 2 (wt 2) — Fable (`claude -p --model fable --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0030.000`–`0030.004`
- **Verbatim output:**

---

# Review of LLP 0030.000–0030.004 (Fable seat)

| Sub-RFC | Verdict |
|---|---|
| 0030.000 | **APPROVE WITH MINOR REVISIONS** — cut §2.3.1–2 (finding 2) |
| 0030.001 | **REVISE** — §2.2 only (finding 1); §2.1 and §2.3 are fine |
| 0030.002 | **APPROVE WITH MINOR REVISIONS** — absorbs the IC work (finding 2) |
| 0030.003 | **APPROVE** — no fundamental concerns |
| 0030.004 | **APPROVE WITH MINOR REVISIONS** — finding 4 |
| **Overall** | **APPROVE WITH MINOR REVISIONS**, conditional on reworking 0030.001 §2.2 before 0030.002/0030.003 build on it |

Everything below was checked by reading source; I did not build or run anything.

## 1. 0030.001 §2.2 — the exit side-table has the wrong home, keeps two mechanisms, and mis-specifies budget exits

**Issue.**
- **Two mechanisms, not one.** §2.2 keeps "existing self-contained inline deopt stubs" for Arm A and uses the side-table only for Arm B. Both arms go through the same emitter, which calls `emit_all_deopt_stubs` unconditionally (`arch/x86_64.rs:155`). So the per-PC materializers in `x86_64_stubs.rs:895-1023` and `x86_64_call.rs:611-633` stay, and the new path is additive.
- **Layering.** The table lives in `JitEngine` (ibex-ssa), but the handler `ibex_jit_handle_exit` is placed in `crates/ibex-vm/src/jit_rt.rs`. ibex-vm only holds the engine as `Option<Box<dyn Any>>` (`vm.rs:282`) and cannot read it; all downcasts are in `driver_jit.rs:268-351`.
- **Budget exits.** There are two distinct budget exits today, and the RFC's single `kind == 1` describes neither correctly:
  - Backedge pause (`x86_64.rs:696-718`) spills the target block's params and sets `paused_regs`/`paused_ics`.
  - Callee-already-paused (`x86_64_call.rs:611-633`) flushes the caller's regs except `dst` and must not touch paused state; `vm->fp` is deliberately left on the callee (`x86_64_call.rs:271-273`).
  - `kind == 1` with `bc_pc = post_pc` plus "sets `vm->paused_regs`, `vm->cur_ip`" would resume the interpreter in the caller's code with the callee's frame.

**Why fundamental.**
- The claimed "net deletes ~600+ lines, every file below 1,250" does not hold. The files are at 1,422 / 1,433 / 1,434 lines against the 1,500 cap, and 0030.002/0030.003 count on that headroom.
- `--step-fuel` parity breaks as specified.
- 0030.003's OSR reuses "the exact same side-table".

**Instead.**
- Emit each function's exit table as read-only data at the end of its own code blob, addressed RIP-relative (`lea rdi,[rip+entry]; jmp [r12+tramp]`). Blobs are already position-independent and RX pages are readable.
- The handler then takes an entry pointer, with no engine lookup and no `slab_id` tagging; the table dies with its slab.
- Arm A `.o` files stay self-contained, so the inline stubs can be deleted for both arms.
- Use four kinds: Deopt, Throw, BackedgePause, CalleePaused (skip-`dst`).
- State that the handler writes all plain regs to `fp->regs` before any `VirtualObj` allocation and roots slot values. It works from an unrooted stack snapshot, and allocation can move nursery objects.

## 2. 0030.000 §2.3 / 0030.001 §2.3 / 0030.002 §2.3 — the property-IC path is designed three times; a simpler first step already exists

**Issue.** The same stubs are touched in three consecutive RFCs:
- 0030.000 adds `GuardShapeOrFallback`/`LoadObjSlotSoft`, a new `arch/x86_64_ic.rs`, and edits the per-function `get_by_id_stub`/`put_by_id_stub` (mega probe, `PIC_ADD_INLINE`).
- 0030.001 rewrites those stubs into a shared page with the C fallback folded in.
- 0030.002 adds the inline hit path with a miss to the shared stub.

The non-deopting path the cliff needs is already there: generic `HirOp::GetById` goes stub → `CompactGetById` → `SlowGetById` with no deopt (`x86_64_mem.rs:955-1000`). The cliff comes from two things: lowering picks guarded loads from a one-entry Pic4 (`build.rs:710-865`), and the second eviction bans the function (`jit_rt.rs:152-160`).

**Why fundamental.** It is a materially simpler design, and the triple rewrite lands in the files with 66–81 lines of cap headroom (`build.rs` is at 1,419, which 0030.000 §3 does not address). Sharing stubs is also not a pure relocation: `direct_call_stub` bakes in per-function state (`x86_64_call.rs:214`, `:250`, `:260`).

**Instead.**
- In 0030.000: when `jit_evictions[fn] > 0`, lower sites not needed for a downstream proof to the existing generic `GetById`/`PutById`, and fix the eviction policy. No new HIR ops or emitters.
- Move the mega probe, `PIC_ADD_INLINE` and the inline hit path into one section of 0030.002, written once against 0030.001's shared stubs.

## 3. Series scope — `NOT-DOING.md` still says no JIT, and four of five RFCs only move x86-64 Arm B

**Issue.**
- `rules/NOT-DOING.md:13-16` lists "A JIT compiler (for now)… do not build one or spend runtime/size budget on it". No trade is recorded, unlike the LLP 0019 entries at `:21-30`.
- LLP 0029's own status line says ratification "awaits user review".
- The binding product row is Hermes (`RULES.md:48`); every exit gate in 0030.000–0030.003 is Bun on x86-64 `--jit`.
- Arm B links 0 bytes into iOS/Exact3 builds (`driver_jit.rs:10`).
- The AArch64 backend lowers `CallBuiltinOp`, `LoadObjSlotPoly2`, the DataView ops and any other unknown deopt-carrying op to an unconditional deopt branch (`aarch64.rs:1349-1370`).

**Why fundamental.** `NOT-DOING.md` binds landing. As written, the emitter-level work (0030.001 §2.2–2.3, all of 0030.002, 0030.003 §2.3) cannot reach a shipping target. Only the HIR-level work reaches Arm A: 0030.000 §2.2, 0030.001 §2.1, 0030.003 §2.1–2.2.

**Instead.**
- Put the one-line trade, and what comes off, in the same change as these documents; or mark 0030.000–0030.003 as non-binding exploration.
- Tag each item as HIR-level or x86-Arm-B-only so the post-0030.002 gate weighs what carries over.

## 4. 0030.004 — the headline item is JIT-only, and §2.2's diagnosis contradicts the source

**Issue.**
- **§2.1 inverts the RFC's premise.** The premise is "ships to ALL builds". But Layer A, the −6 to −12 ms item, is an x86 JIT emitter change in `x86_64_alloc.rs`, and the all-builds Layer B is gated behind it. The interpreter already has a zero-FFI `IterNext` (`dispatch_fast_w21.c:946`), so the default-build cost is exactly the allocation/open/close that Layer B targets.
- **§2.2's miss reasons are wrong.** `ibex_try_object_assign_fast` (`dispatch_fast_extra.c:283-353`) is already a `(dst_shape, src_shape) → out_shape` slot-plan cache. It handles overflow sources (`:323-329`), non-empty destinations and multi-source chains (`:330-345`). `ShapeEnumCache::all_default_assignable` (`shape.rs:175`) is already the proposed bit.
- **What actually misses.** Real gaps are excluded keys (`:903`), more than 24 properties, and cache misses. LLP 0030 §5.3 reports only 115 slow calls in Prettier, which cannot be 3–6 ms.

**Why fundamental.** The −15 to −30 ms estimate rests on these two items. The ≥2 ms gate is the only protection, and LLP 0030's own tables (§2, §4) are integer-ms 3-run medians, which cannot resolve 2 ms. LLP 0029 required interleaved N≥5.

**Instead.**
- Make Layer B (or a C-side iterator elision) the primary for §2.1, and move Layer A and §2.4.1 into 0030.003.
- Rewrite §2.2 from a per-early-return miss histogram before designing anything.
- Specify the gate as interleaved A/B, N≥5, with sub-ms timers.

## Checked and holding

- **0030.000 §2.4 (root scan):** sound. `vm->jit_root_sp` is bumped in the prologue (`x86_64.rs:269-284`), restored in the epilogue and exit stubs (`x86_64.rs:299`, `x86_64_stubs.rs:960`, `:1004`), and slots are re-initialised on reservation.
- **0030.000 §2.2 (cliffs):** generic `CallBuiltin` is safe. The slow path roots its args (`slow_calls.rs:487-494`) and `ibex_jit_call_builtin` mirrors the interpreter op. The `argc > 8` path and the dropped getter return code `2` are both real.
- **0030.002 §2.1 (direct C entry):** sound. C already calls `ibex_dispatch_enter` directly (`dispatch_fast_w21.c:330-333`), and the Rust hop adds only `ensure_verified` and the `entry_fp` save (`aot_rt.rs:472-498`). One thing to add: `CallMono` needs a runtime null test, because eviction nulls entries (`jit_rt.rs:156`, `driver_jit.rs:336`).
- **0030.003 (OSR):** fuel-neutral as claimed. `FuelCheck` sits on the backedge (`build.rs:514`), and `L_call_jit_slow` (`dispatch.c:1454-1470`) already has the OK/BUDGET/THROW handling OSR return needs. It has no cap section, though `build_inline_cfg.rs` (1,463) and `dispatch.c` (1,472) are both near the cap.
