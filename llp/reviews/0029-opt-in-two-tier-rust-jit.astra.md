# Panel Review — LLP 0029 (Pass 1, Blind)

- **Seat:** Seat 3 (wt 3) — Astra (`codex exec -s read-only -m gpt-6.2-astra -c model_reasoning_effort="max"`)
- **Date:** 2026-12-11
- **Target:** `llp/0029-opt-in-two-tier-rust-jit.rfc.md`
- **Verbatim output:**

---

**Verdict — REVISE.** The dynamic-JS gap warrants a one-architecture experiment. I would make a build-time Rust baseline the first comparison and require an end-to-end application win before committing to two runtime tiers.

1. **The proposed checker cannot establish `T1b`.** `CallFrame` contains native continuation pointers that dispatch trusts on return. A frame-relative store can pass the proposed address check while changing one of those pointers. Allowlisting a helper address likewise says nothing about the validity of its pointer arguments. Generated code also needs checked access to external buffers and valid JIT-to-JIT call and return targets. Keep the experimental JIT outside the verified profile until the proof covers those transitions, with protected frame fields and checked helper interfaces. [Frame layout](../../crates/ibex-vm/src/dispatch_abi.h#L245) · [Interpreter return](../../crates/ibex-vm/src/dispatch_call.inc.c#L35) · [T1b theorem](../0015-end-to-end-formal-verification.rfc.md#L66) · [Current verified profile](../../TCB.md#L13)

2. **The scope trade leaves a binding rule unresolved.** Section 2 addresses the explicit JIT ban. `RULES.md` independently requires build-time generation whenever possible. Tier 1’s generic body can be emitted from verified `.ibc` during packaging and still read live `Pic4` entries at execution. The Phase 0 speed gate rewards two kernels where existing AOT already beats Bun. Compare the offline emitter and runtime compilation on a current real app and on S2a, including warm-up and compilation. Use the actual S2a comparison arms: 90.9 ms is `ibex-leaves` and 93.5 ms is `ibex-hybrid-128`. Use that result to decide whether to amend both rules. [Runtime-generation rule](../../rules/RULES.md#L58) · [JIT scope fence](../../rules/NOT-DOING.md#L13) · [Kernel results](../0024-closing-the-bun-aot-gap.research.md#L64) · [S2a scorecard](../0026-extending-ibex-lead-over-bun.research.md#L149)

3. **Tier 2 needs a whole-stack contract for GC and pause.** Consider an optimized caller with a live object in a native spill slot. Its interpreted callee allocates, then exhausts fuel. GC updates roots it can find through `VmRoots`, and resume enters C dispatch, which eventually needs the caller’s bytecode continuation and registers. A tagged-slot count describes a frame’s contents once found. It provides neither a way to find every suspended native frame nor a way to reconstruct inlined callers after native unwinding. Start with canonical VM frames at collecting or pausable calls. Gate native spills and inlining on demonstrating that exact mixed-stack case. [Root scan](../../crates/ibex-vm/src/vm_config.rs#L332) · [Resume path](../../crates/ibex-vm/src/fuel.rs#L690) · [Existing AOT spill contract](../../crates/ibex-aot/src/emit.rs#L83)

4. **Fuel refill cannot deliver first-backedge tiering, and fuel cost depends on the path taken.** The default slice is 16,384 units. A short loop can finish before the refill hook ever sees it. Handler entry also consumes fuel, while several `CallBuiltin` fast paths return directly. A uniform call/backedge charge would change observable pause points. Specify the charged transitions and their resume PCs, preserve them through inlining, and use a separate hotness counter or accept refill-granularity sampling. [Slice size](../../crates/ibex-vm/src/vm.rs#L34) · [Backedge check](../../crates/ibex-vm/src/dispatch_shared.inc.c#L118) · [Handler charge](../../crates/ibex-vm/src/dispatch.c#L1197) · [Builtin fast paths](../../crates/ibex-vm/src/dispatch_call.inc.c#L228)

5. **Position independence does not make specialized code reusable across realms or resets.** A `PicEntry` can contain a moving prototype-holder offset. Template reset can also rewind the shape table and explicitly prunes entries for reclaimed shapes and holders. A background compilation can therefore finish with stale assumptions even when its machine code contains no raw pointer. Share the generic baseline. Bind specialized code to a realm generation, revalidate dependencies at installation and after re-entrant mutation, and reload moving holders through GC-visible state. [PIC representation](../../crates/ibex-vm/src/abi.rs#L49) · [Shape rewind](../../crates/ibex-vm/src/shape.rs#L433) · [Reset invalidation](../../crates/ibex-vm/src/realm_template_reset.rs#L206)

**§8 choices**

| Question | Choice | Confidence |
|---|---|---:|
| 1. Register pinning in `try` | Disable function-wide pinning in Tier 1 functions with handlers. Keep handler-live values in the VM frame at throwing sites. | 0.90 |
| 2. Tier 1 `Pic4` | Use the data-driven `entries[0]` probe with the existing polymorphic/miss path. | 0.97 |
| 3. Tier 2 scheduling | Choose synchronous compilation when enabled for short runs, with a work limit separate from guest fuel. Make the worker opt-in for long-lived processes. | 0.85 |
| 4. `T1b` coverage | No. The stated checker leaves trusted frame state, helper arguments, and control transfers uncovered. | 0.99 |
| 5. Architecture order | Prove x86-64 end to end first against a same-host Bun baseline. Validate the published arm64 performance targets on Apple hardware. | 0.90 |
