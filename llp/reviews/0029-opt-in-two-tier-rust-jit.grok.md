# Panel Review — LLP 0029 (Pass 1, Blind)

- **Seat:** Seat 5 (wt 5) — Grok (`grok -p ... -m grok-4.7 --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0029-opt-in-two-tier-rust-jit.rfc.md`
- **Verbatim output:**

---

I'll review the RFC against the repository and only report fundamental issues. Reading the proposal and the files it depends on.The policy files are in. Next I’ll check the ABI, dispatch, fuel, GC, and the research notes the RFC treats as facts.**REVISE.** The Bun gap is real and the table matches LLP 0024 and LLP 0026. The proposed runtime two-tier JIT does not compose with this VM, and the measurements point at a smaller experiment first.

## 1. The measured failure is fat, slow C11 AOT. A runtime JIT is the wrong first machine.

LLP 0024 §3.1.4 records the actual cause: full AOT regresses `graphql-engine` (exec 60 → 82 ms) and `prettier-format-js` (131 → 147 ms) because each function is 15–30 KiB of ARM64 and Clang takes 78–133 s; under a 128 KiB budget only 4–9 functions fit. Selective `pgo@128` only moves the 10-app exec total from 430 ms to 404 ms, against Bun at 215 ms. Nothing in 0024 or 0026 shows that a compact non-speculative native body would still lose that 2×.

The Phase 0 gate cannot falsify this. `m-loop` is already 0.02 ms AOT vs 4.68 ms interpreter vs 0.24 ms Bun. `j1-4shape` is already 0.25 vs 1.52 vs 0.70. `j7-u8-16m` AOT already beats Bun. The workload AOT does not win, `j4-schema` (3.77 ms AOT ≈ 3.78 ms interpreter vs 1.01 ms Bun), is not in the gate.

Two binding rules also reject this shape as written. `rules/RULES.md` forbids compiling at runtime anything that could be built ahead of time. Tier 1 is a single-pass, no-deopt `.ibc` compiler, which is exactly what `ibex-aot` already is. `rules/NOT-DOING.md` allows a JIT only if a live doing-list item comes off in the same change. Freezing further `CountedLoop` matchers does not do that: LLP 0027 already shipped, reverted the compactness experiment that made code fatter, and capped the counted-loop seed.

**Instead:** add a build-time compact Rust emitter that uses the existing `IbexAotFn` / `fp->regs` spill / backedge fuel / OSR-to-`dispatch.c` contract in `emit.rs`, with cold paths in `dispatch_aot_helpers.c`. Gate it on `j4-schema`, `prettier-format-js`, `graphql-engine`, and `S2a`, not on `m-loop`. Reopen a JIT only if that compact AOT still leaves a ~2× gap.

## 2. Tier 2's native tagged frame is invisible to GC, throw, and fuel resume.

Live JS values are rooted in one place. `VmRoots::visit_roots` walks `frames[..active_frames]` and the `reg_stack` prefix those frames' `regs` + `num_regs` cover. `sync_heap_from_state` sets `active_frames` from `vm->fp - frames_base`. `ibex_slow_throw` writes the exception into `frame.regs[exc_reg]`, unwinds with `fp.sub(1)`, and returns a bytecode PC. Fuel pause stores `paused_regs = fp->regs` and `cur_ip` into the `.ibc` stream. `emit.rs` already matches this by spilling to `fp->regs` before every safepoint.

Tier 2 puts tagged values in a partitioned native stack and tells the collector to scan `num_tagged_slots` there, while JIT→JIT calls keep no callee-saved pointer registers. `collect_minor` / `collect_major` never see that stack. A throw or `DISPATCH_BUDGET` resumes in `dispatch.c`, which reads `fp->regs` and bytecode, not the native slots. Inline nursery bumps and `BoxedDouble` packing do GC without deoptimizing (`try_pack_sv_fast`, and `may_gc` on the hot opcodes in `spec.rs`), so those slots are live across collection.

**Instead:** keep one canonical state, `fp->regs` plus a bytecode PC, including for an optimizing tier. Unboxed non-pointers may sit in caller-saved registers only between safepoints. If an optimized frame needs extra tagged slots, allocate them in `reg_stack` so the existing high-water scan sees them. Deopt metadata then only records how to refill `fp->regs`.

## 3. A post-emit SFI checker does not put this JIT outside the T1b TCB.

`TCB.md` and LLP 0015 define the verified profile as interpreter-only. T1b is an in-cage attacker property of trusted code: 4 GiB cage plus a 40 GiB `PROT_NONE` guard, EPT, and bounds checks on host tables such as `vm->funcs`. Selective AOT is explicitly outside that boundary. `dispatch.c` itself remains an unproved TCB item.

The checker's allowlist (`[r_cage + u32]`, `r_fp` / `r_regs`, the native stack, allowlisted helper calls) rejects the fast paths the RFC requires. `Pic4` and the f64 pool are host pointers on `FuncExecMeta` (`ics`, `consts`). Nursery bump stores `vm->nursery_ptr`. EPT entries are host memory. A direct JIT call is an indirect branch through `funcs[id].aot_fn`, which is not a helper-table slot. Widening the allowlist to "anything reachable from `VmState`" includes `vm_ptr` and `CapFastEntry.fn_ptr`, which is host authority. Tier 2 watchpoints then patch entries after the check. An optimizing emitter (LICM, load forwarding, allocation sinking) will not keep emitting the fixed idioms a syntactic checker can admit. The checker cannot both accept this compiler and exclude its bugs.

**Instead:** same rule as `ibex-aot`. Feature off links 0 bytes and stays the verified profile. Feature on is covered by `--step-fuel`, `IBEX_GC_STRESS=1`, and differential runs. Do not claim T1b for emitted native code.

## §8

1. **Spill on the cold throw edge, and reload at the handler.** `ibex_slow_throw` resumes at a bytecode PC and writes `regs[exc_reg]`. A whole-function pin ban throws away the non-throwing path. Dirty pinned regs belong in `fp->regs` before the throw helper. Confidence **0.75**.
2. **Inline `Pic4::entries[0]`. No Tier-1 `ShapeId` immediates.** The cache is already the speculation, `proto_epoch` invalidates it, and dict shape ids are recycled (`free_dict_shapes`). Baking immediates adds Tier-1 recompilation for no gain. Confidence **0.86**.
3. **Synchronous by default, and Tier 2 off on short runs.** `S2a` is ~90 ms and `j4-schema` is ~3 ms. A background compiler races a VM whose C re-entry model is single-active-context, and synchronous Tier 2 compile time counts against the budget you are trying to beat. Long-lived agents can opt into a worker later. Confidence **0.78**.
4. **No.** That checker is not sufficient for a T1b claim. Keep JITted code outside the theorem, as LLP 0015 does for AOT. Confidence **0.91**.
5. **One architecture first, and make it aarch64.** The 0024/0026 gap was measured on darwin/arm64. An x86_64 gate does not validate those numbers, and lockstep doubles the encoder before the approach is justified. Confidence **0.72**.
