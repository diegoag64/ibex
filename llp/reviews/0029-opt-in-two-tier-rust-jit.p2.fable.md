# Panel Review — LLP 0029 (Pass 2, Blind)

- **Seat:** Seat 2 (wt 2) — Fable (`claude -p --model fable --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0029-opt-in-two-tier-rust-jit.rfc.md` (Pass 2 revision)
- **Verbatim output:**

---

**Verdict: REVISE.** The mechanics in §4 mostly check out against the code; the problems are in the evidence chain and the ordering. I did not read `llp/reviews/0029-*`.

Code claims I checked and that hold:
- **Rooting:** `visit_roots` scans `frames[..active_frames]` plus the `reg_stack` prefix (`vm_config.rs:332-351`).
- **Epoch:** `after_gc_caches` bumps `proto_epoch` on every major GC (`vm.rs:951-969`).
- **Templates:** `RealmTemplate` copies `aot_fn` (`realm_template.rs:78-79`, `realm_template_reset.rs:243-246`).
- **Fuel and traces:** fuel is charged at handler entry (`dispatch.c:1202`), and stack traces walk `cur_fp.sub(1)` (`stack_trace.rs:43-136`).
- **Limits:** depth 256 throws `RangeError` today (`dispatch_abi.h:729-733`), and there are 147 opcodes (`spec.rs:652`).
- **TCB:** `ibex-aot` is declared outside the verified boundary at `TCB.md:16`.

## Fundamental issues

### 1. The attribution oracle does not measure what §1 concludes from it

§1 treats `full+PGO` AOT as "dispatch removed, nothing else" and assigns the remainder (60–75%) to speculation only a JIT can deliver. But `ibex-aot` is not a non-speculative baseline. It already has:
- PGO IC-kind and monomorphic-callee feedback (`pgo_feedback.rs`);
- known-number dataflow and global LICM (`num_opt.rs`), plus GetById CSE (`emit.rs:302`);
- typed-array backing hoisting (`ta_opt.rs`);
- unboxed counted loops, including hoisted `charCodeAt` hash loops (`loop_opt.rs`, `loop_opt_str.rs`);
- speculative leaf inlining with nursery rollback (`fast_leaf.rs`) and unboxed numeric twins (`direct_call.rs`).

So pattern-matched versions of three of the four Stage B passes, behind Clang `-O3`, close only 10–35%. The experiment cannot split the rest between deopt-exit speculation (new) and costs a JIT inherits: 32-bit slots with `BoxedDouble` allocation, a 64-byte canonical `CallFrame` per non-inlined call, flat strings, barriers.

The gates then assume the favourable split:
- **Versus the Clang arm:** the JIT must beat it 2–3.2× on the same kernels (`mixHash` 16 to ≤5 ms, `j4-schema` 5.00 to ≤2.0, delaunay 50 to ≤25).
- **10-app total:** 693 to ≤360 ms closes 83% of the gap (333 of 402 ms), above the RFC's own 75% ceiling.
- **Ungated apps:** the seven without their own gate must go 461 to 262 ms, within 1.2× of Bun, including two the RFC calls Promise-bound.
- **`S2a-CPU`:** ≤30 ms with about 18 ms native leaves about 12 ms for 55 ms of JS.
- **`mixHash`:** its AOT number is confounded by the missing `Math.imul` intrinsic.

The §1 table has no checked-in artifact; `s2a_split.c` and the host name appear nowhere else in the repo.

This is fundamental because it is the sole justification for 20–25k LOC, and Stage A's gate is correctness-only, so the first performance evidence arrives at the end of Phase 1B.

**Instead:** run a ceiling experiment before any JIT code. Add a guard-exit mode to `ibex-aot` for the named kernels, where guards return to the interpreter at a pc instead of merging back through `check_slow`. That merge currently reloads registers and invalidates every hoisted fact (`emit.rs:114-130`). Land `Math.imul` first, check in the artifacts, and set gates from the measured ceiling.

### 2. The evidence argues for deopt-exit speculation, not for compiling at runtime

The consumer is a build-time-packaged CLI. Feedback already exists ahead of time: `ibex3 --pgo-feedback` to `--aot-feedback`, deliberately free of shape IDs. The deopt ABI largely exists too:
- `IbexAotFn` and `aot_fn` checked at every call site;
- the `DISPATCH_BUDGET` exit that spills and resumes in `dispatch.c`;
- `ibex_aot_dispatch_interpreted`;
- the numeric twins' cold-path `CallFrame` materialization.

The same HIR, passes, LIR, encoder, deopt and checker, run at build time (the RFC's own "exploratory future"), would delete most of the runtime machinery:
- nearly all of §4.3: slabs, W^X, retirement, `jit_fns`, shape-generation binding;
- hotness counters, OSR entry, sync-compile caps, and warm-up.

It leaves `RULES.md:58` and the NOT-DOING JIT line untouched, and it reaches iOS, the binding consumer.

The cost is a training run and no adaptation to input-dependent shapes.

**Instead:** make runtime compilation the last phase, gated on a measured delta of runtime feedback over offline feedback.

### 3. Warm-up economics on the gate workloads are unexamined

The gates are one-shot 6–185 ms runs over bundles with flat profiles. LLP 0024 §2.3 shows prettier at 2,854 functions with the top one at 16%, graphql at 1,351, and react-dom-ssr at 775.

The design is synchronous compilation on the VM thread at 0.5–1.5 ms per unit, with no baseline tier, background thread or code cache. Every 100 compiled functions costs 50–150 ms against a required net saving of 333 ms. Bun gets its numbers with concurrent compiler threads.

The 4 KiB / 512-node cap would also exclude named targets like `nextToken`, and most functions after inlining. Phase 1B has no compile-time gate.

**Instead:** from existing `--cpu-profile` data, compute per app the bytecode needed for 80–90% JS-time coverage and the compile throughput that implies. If it is infeasible, that is a further argument for issue 2.

### 4. A global epoch baked into immutable code makes any prototype mutation a whole-cache recompile

The epoch split is right and feasible (about 33 bump sites). After it, any structural change to any prototype-flagged object still bumps one counter (`object.rs:375-446`), and §4.3 bakes `expected` as an immediate. The interpreter absorbs a bump as one slow path per site. The JIT absorbs it as recompiling every function with a method call. Lazy module evaluation and dict-mode prototypes (`object.rs:400`) do this after warm-up; nobody has counted how often.

Separately, "reload holders through GC-visible `Pic4` state" does not work. PIC holders are untraced and are invalidated by exactly the GC bump being split off (`abi.rs:52-57`).

**Instead:** count post-warm-up non-GC bumps first. Keep the expected epoch in a per-function data word and re-validate the function's recorded dependencies on mismatch. Load holders from the receiver's proto chain.

## §8 decisions

1. **Scope trade: do not ratify as written (0.8).**
   - The carve-out's premise, that profiles "do not exist ahead of time", is contradicted by `--pgo-feedback`.
   - It turns a `[check]` rule into a judgment call.
   - The take-offs are not live work: §1 itself argues that AOT tuning is exhausted, and the retirement hangs on a non-binding phase.
   - It becomes ratifiable with a measured runtime-versus-offline feedback delta and a deletion tied to a gate, not a freeze.

2. **First architecture: `x86_64` (0.7).** The measurement loop, CI, sanitizers and fuzzers run there, and Linux W^X is plain `mprotect`. Make no public claim until the `darwin/arm64` scorecards are re-run. The choice matters less under issue 2.

3. **Runtime trio: first, not parallel (0.85).** They need no rule change, help the binding consumer, and move the baselines the JIT is gated against; re-measure §1 afterwards. Split out ropes: that is a string-representation change touching CBMC-proved helpers (`str_raw_view`, `inline_str_strict_eq`) and needs its own RFC.
