# Panel Review — LLP 0029 (Pass 2, Blind)

- **Seat:** Seat 3 (wt 3) — Astra (`codex exec -s read-only -m gpt-6.2-astra -c model_reasoning_effort="max"`)
- **Date:** 2026-12-11
- **Target:** `llp/0029-opt-in-two-tier-rust-jit.rfc.md` (Pass 2 revision)
- **Verbatim output:**

---

**Verdict — REVISE.**

1. **The measurements do not establish that speculation accounts for 60–75% of the Bun gap.** A builtin handled by `ibex_try_call_native_fast` can finish entirely in C without entering the native profiler hook. Its cost can therefore appear under a JS frame. Full AOT also changes register spills, helper calls, and code size alongside dispatch. I would first implement one guarded specialization in the existing AOT emitter and measure its contribution on a real app. That gives a runtime JIT pilot a concrete result to beat in fresh-process runs, including warmup and compilation. [Native profiler hook](../../crates/ibex-vm/src/inspect_hooks.rs#L1347) · [C fast path](../../crates/ibex-vm/src/dispatch.c#L1408) · [AOT emission policy](../../crates/ibex-aot/src/emit.rs#L205)

2. **Phase 1A falls outside the proposed rule amendment.** The carve-out permits feedback-specialized code. Phase 1A generates unspecialized code for all 147 opcodes before the feedback snapshot and speculative passes arrive in Phase 1B. Hotness determines *when* to compile, while the emitted body could still be built ahead of time. I would make the first runtime milestone one feedback-specialized loop or leaf, with an exit to `dispatch.c` at unsupported bytecodes. This tests the reason for changing the rule before committing to a complete backend. [Binding rule](../../rules/RULES.md#L58) · [Proposed carve-out](../0029-opt-in-two-tier-rust-jit.rfc.md#L70) · [Phase 1A](../0029-opt-in-two-tier-rust-jit.rfc.md#L165)

3. **A prototype holder can move while the proposed mutation guard still passes.** `Pic4` stores the holder as an untraced cage offset. The current C lookup checks the GC-sensitive epoch before dereferencing it. Rereading that PIC after a collection can still yield the old offset. Keep the structural guard, but require a fresh epoch-checked lookup after a collecting call, or put the holder in a traced handle. Either permits the compiled code itself to survive GC. [PIC lookup](../../crates/ibex-vm/src/dispatch_abi.h#L1056) · [Post-GC invalidation](../../crates/ibex-vm/src/vm.rs#L951)

4. **Compiled entry points need module ownership.** Function IDs are local to the active module. Template reset can discard appended modules even when shapes are unchanged. A VM-wide table keyed by `fn_id` can therefore select another module’s compiled body. Also, if direct JIT calls cross slabs, a surviving caller can still reach a retired slab on the next turn. I would put entry slots on `LoadedModule`, switch them alongside `vm->funcs`, and route cross-slab calls through those revocable slots. [Module activation](../../crates/ibex-vm/src/modules_rt.rs#L217) · [Template reset](../../crates/ibex-vm/src/realm_template_reset.rs#L174)

5. **Even a straight-line JS leaf can pause at entry.** Dispatch builds the callee frame before decrementing fuel, so the last unit can pause at the leaf’s first bytecode. Resume consumes that physical frame, whose argument window can also exceed `bc_num_regs`. I would exit to dispatch *before* an inlined call whose entry charge triggers a refill, or materialize the complete callee frame. Tagged spills must begin beyond `max(bc_num_regs, argc)` to preserve rest arguments. [Closure entry](../../crates/ibex-vm/src/dispatch.c#L1047) · [Frame sizing](../../crates/ibex-vm/src/vm_exec.rs#L211) · [Resume path](../../crates/ibex-vm/src/fuel.rs#L690)

**§8 decisions** — confidence on a 0–1 scale.

| Decision | Choice | Confidence |
|---|---|---:|
| Scope trade | **Defer both amendments.** Run the offline specialization experiment first. Measure size, peak RSS, and cold wall time on the intended zero-Clang package. The cited 133.9 ms coding turn came from a 7.27 MiB native-leaves binary. [LLP 0026 scorecard](../0026-extending-ibex-lead-over-bun.research.md#L149) | 0.95 |
| First architecture | **Linux `x86_64` first.** The same-host Bun and interpreter baselines make it the shortest path to a decisive comparison. | 0.94 |
| iOS runtime trio | **First, measured independently.** Start with `Math.imul` on `mixHash`, then remeasure the residual gap after the Promise and string/JSON changes. | 0.87 |
