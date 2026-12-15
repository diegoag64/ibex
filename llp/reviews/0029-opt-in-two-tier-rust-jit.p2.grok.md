# Panel Review — LLP 0029 (Pass 2, Blind)

- **Seat:** Seat 5 (wt 5) — Grok (`grok -p ... -m grok-4.7 --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0029-opt-in-two-tier-rust-jit.rfc.md` (Pass 2 revision)
- **Verbatim output:**

---

I'll review the revised Pass 2 draft against the repository only, staying blind to other seats. First I'll read the RFC in full, then check its load-bearing claims in the cited sources.The draft’s load-bearing claims are the attribution split, the GC/fuel/frame invariants, and the rule-scope trade. I’ll check those against the cited sources next.**REVISE.** The Pass 1 frame, fuel, and code-retirement repairs match the VM. The decision to implement those optimizations as a runtime JIT does not.

## 1. The attribution does not show that these optimizations require a runtime JIT

The draft treats the residual after Clang `-O3` full AOT as proof that dispatch is only ~10–20% of the Bun gap and that the rest “only a CFG-SSA JIT” can deliver: cross-block unboxing, hoisted guards, `charCodeAt` / `Math.imul` / leaf inlining, and allocation sinking.

`crates/ibex-aot` already does those transforms at build time when the bytecode matches:

- Fuel-chunked unboxed counted loops, including TypedArray and `PackedDouble` bodies (`loop_opt.rs`, `loop_opt_emit.rs`).
- Hoisted one-byte `charCodeAt` hash and reduction loops (`loop_opt_str.rs`), plus a guarded `charCodeAt` fast path on ordinary calls (`emit.rs` around the `CallProp` emitter).
- `Math.imul` lowered to a 32-bit multiply inside typed loops (`loop_opt_typed.rs`). The interpreter already has the same fast path (`dispatch_native.c`, `BID_MATH_IMUL`). The draft’s own note is that `mixHash` still enters `ibex_try_call_native_fast`.
- Pure numeric leaf inlining with exact fuel (`loop_opt_call.rs`).
- A known-number CFG and global LICM (`num_opt.rs`).
- Offline `PgoFeedback` from the same `Pic4` and callee observations, consumed ahead of time (`pgo_feedback.rs`, `emit_ic.rs`). Feedback deliberately does not bake `shape_id`s; runtime `Pic4` checks remain.

LLP 0024 §3.1 already explains the full-AOT residual: functions larger than the scalar-promotion limits emit 15–30 KiB of code per function, and `use_ool_helpers` (`emit.rs`, `code_len > 4096` or frame-backed) turns off inline `GetByVal`, leaf calls, and global LICM. `nextToken` at 534 KiB of C is that failure. A negative AOT delta (css `49 → 56` ms, and the LLP 0024 prettier and graphql regressions) cannot be read as a dispatch percentage.

Profiles for every cited workload already exist ahead of time (`ibex3 --pgo-feedback`, `ibex3c --aot --aot-feedback`). `RULES.md:58` is a check that forbids generating at runtime what can be built ahead of time.

**Instead:** Keep one CFG-SSA pipeline, and run it at build time as the replacement for `loop_opt_*` pattern matchers and the bloated C path. Feed it `PgoFeedback`. Emit compact code before the process starts (cold outlining, or a direct object writer). Leave runtime code generation off until a long-lived process shows that an offline profile misses types the run actually sees.

## 2. The scope trade does not pay for the rule change

`NOT-DOING.md` already forbids a JIT and says hot compute belongs in AOT or Rust. Moving it onto the doing-list requires taking real live work off in the same PR.

The draft’s “work removed” is further `CountedLoop` matchers and selective-AOT throughput tuning — the implementation of the optimizations in §1 — plus iOS JIT, runtime LLVM, a baseline template JIT, Sea-of-Nodes, tracing, and runtime patching, which are already off the list. LLP 0026 already deferred speculative pure-JS auto-nativization. Freezing the current JS AOT path removes the compiler that already performs the cited wins, before a replacement exists.

**Instead:** Leave `RULES.md:58` and the JIT line unchanged. If the CFG-SSA backend lands, the line to take off the doing-list is “more `CountedLoop` pattern matchers,” because the backend supersedes them. Retire the JS C11 emitter only after that backend matches it on the scorecard. Keep `.ibx.ts` Clang leaves either way.

## 3. Synchronous in-process compilation contradicts the exit gates

The consumer is short-lived CLIs: `j4-schema` at 6.12 ms, css at 49 ms, `S2a-CPU` at 74 ms, prettier at 185 ms. Compilation is synchronous on the VM thread, illustratively capped at 4 KiB of bytecode, 512 IR nodes, and 0.5–1.5 ms, with no cross-process code cache. Wall-clock gates include that compile time.

`nextToken` is the function the draft uses to justify cold outlining, and it is far outside a 4 KiB cap. The css gate is `49 → ≤25` ms. The 10-app gate (`693 → ≤360`) needs a large cut on prettier (185 ms, 4 of 2,854 functions packed under the 128 KiB budget in LLP 0024, full AOT already slower). A build-time compile of the same IR pays its cost in the ~100 ms build the draft wants, and the timed run starts optimized.

**Instead:** Score Phase 1B against a build-time CFG-SSA artifact with PGO. Report compile time separately from the run. Add a runtime JIT phase only if that artifact still misses Bun on a process long enough for compile cost to amortize.

The repaired invariants are real and can stay with a build-time backend. `VmRoots::visit_roots` scans `frames[..active_frames]` and the live `reg_stack` prefix. Major GC bumps `proto_epoch` (`vm.rs` `after_gc_caches`). `RealmTemplate` copies `aot_fn` as a process-lifetime pointer. `AOT_MAX_DEPTH` is 256 and currently throws via `ibex_slow_stack_overflow`, while `DEFAULT_MAX_FRAMES` is 4,096. Handler entry charges fuel at `dispatch.c:1202`. `TCB.md` already places `ibex-aot` outside `T1b`. The opcode table is 147. Putting an opt-in compiler outside `T1b`, with proofs async under the existing five checks, matches LLP 0015.

## §8

1. **Do not ratify the carve-out or the AOT freeze.** Confidence **0.86**. The profiles for these workloads can be built ahead of time, and the work being removed is the compiler that already applies the cited optimizations.
2. **`x86_64` first**, and only if a runtime backend is still built. Confidence **0.74**. This draft’s gates are the new Linux `Bun 1.4.5` numbers, so the first encoder should match the gate host. The LLP 0024 / 0026 scorecards stay the `darwin/arm64` check when an ARM backend exists.
3. **Land the Promise, `Math.imul`, and rope/`JSON.parse` work first.** Confidence **0.80**. Async-sse is 33.5% native `Promise`. `mixHash` still calls the native `imul` path. All three move the iOS Hermes bar with JIT still forbidden. Re-measure the Bun split after they land, then decide whether a compiler is still required.
