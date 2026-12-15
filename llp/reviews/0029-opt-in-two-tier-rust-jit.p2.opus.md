# Panel Review — LLP 0029 (Pass 2, Blind)

- **Seat:** Seat 4 (wt 4) — Opus (`claude -p --model opus --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0029-opt-in-two-tier-rust-jit.rfc.md` (Pass 2 revision)
- **Verbatim output:**

---

## Pass 2 review: LLP 0029 (opt-in speculative CFG-SSA JIT)

I did not read the other seats' reviews, and I edited nothing.

**What checks out.** The RFC's descriptions of the VM are accurate:
- `VmRoots::visit_roots` scans `frames[..active_frames]` plus the live prefix of `reg_stack` (`vm_config.rs:332-351`).
- Every major GC bumps `proto_epoch` (`vm.rs:951-970`), because prototype-holder pointers in `PicEntry` move during GC.
- `RealmTemplate` copies `aot_fn` and assumes it points at `'static` code (`realm_template.rs:76-79`, `realm_template_reset.rs:243-247`).
- Exception-handler entry charges fuel (`dispatch.c:1202`).
- `DEFAULT_MAX_FRAMES = 4_096`, and the opcode table has 147 entries.
- Fuel refills in place through `ibex_slow_budget`. `DISPATCH_BUDGET` unwinds native frames only on a real pause, which is the model `ibex-aot` already uses.

The rooting design (§4.1), frame design (§4.2) and epoch/slab design (§4.3) are sound engineering. My concerns are about the premise and the order of work.

### Fundamental issues

**1. The data shows which optimizations are needed, not that they must happen at runtime. The proposed `RULES.md:58` exception rests on a false premise.**

- **The premise.** The exception allows runtime compilation driven by "profiles that do not exist ahead of time". This repo already records profiles ahead of time and compiles against them:
  - `ibex3 --pgo-feedback` exports them and `ibex3c --aot-feedback` consumes them (`crates/ibex-aot/src/pgo_feedback.rs:1-15`, LLP 0023).
  - That emitter already produces guarded callee speculation with an exact fallback to the interpreter.
- **The RFC concedes the point.** Its own exploratory future (§7, line 194) runs the same backend ahead of time with `SlowFallback`. Unboxing, guard hoisting, closure and intrinsic inlining, and allocation sinking all work at build time with "guard fails → hand the frame back to `dispatch.c`".
- **The target consumer favours build time.** The stated users are short-lived CLIs built from prebuilt `.ibc`, with runs of 6–185 ms. Long-running servers, where a JIT's adaptivity pays off, are excluded by `NOT-DOING.md` (`node:http` and the `edge-api-hono` revisit are off the list). For short runs, build-time compilation has no warmup and puts no compile time on the critical path.
- **What runtime-first costs.** It forces W^X memory, slab retirement, code invalidation, hotness counters and OSR policy, a compile budget, the `jit_fns`/`RealmTemplate` interaction, and an amendment to a core rule. It also gives iOS nothing, and iOS (Exact3) is the product the rules exist to serve.
- **What build-time loses.** Shape-ID immediates (LLP 0023 forbids baking runtime shape IDs; the alternative is one hoisted load per loop), recompiling after a deopt, and a training-run-free build.
- **What I'd do instead:** keep the same crate layout (`hir`/`prove`/`opt`/`sink`/`lir`/`check`/`deopt`/`arch`), but emit relocatable code at `ibex3c`/`ibex-standalone` build time from `.pgo` feedback, falling back to the interpreter when a guard fails. That replaces the C11 transpiler, which the RFC wants to retire anyway. Add the runtime mode later, as a small extra feature, only once measurements show runtime-only information matters. If the real reason for runtime is "no training run", the RFC should say so and word the exception on that basis.

**2. The claim that 60–75% of the gap is "speculation" comes from subtraction, not measurement, and the AOT baseline it subtracts from is skewed.**

- **The arithmetic.** "Gap minus what Clang AOT recovered" is credited entirely to the four planned passes.
- **Why the baseline is skewed:**
  - LLP 0024 (lines 115ff) found that full AOT emits 15–30 KiB of code per JS function, overflows the instruction cache, and makes large apps 40–50% slower.
  - `mixHash`'s headline 5.3× includes a native call for `Math.imul`, which the RFC itself files as a separate non-JIT fix.
  - 25% of `S2a` time is in native code, mostly `JSON`.
- **No artifacts.** The Phase-0 attribution files (`s2a_split.c`, `j4_schema.c`, the result tables) are not committed, so nobody can check them. The repo's own rule is that "benchmarks … and code are the authority".
- **The commitment.** The plan commits ~20–25k LOC and freezes `ibex-aot` before anyone has shown the passes recover the gap. Stage A also requires lowering all 147 opcodes and passing full conformance before there is any performance signal at all.
- **What I'd do instead:** a short oracle spike. Hand-apply unboxing, hoisting, inlining and sinking to 3 hotspots (`mixHash`, `vObj`, `_step`), written as C against the existing AOT ABI, and measure against Bun. Alternatively, build a narrow Stage A+B that refuses to compile functions with unsupported ops. Commit the artifacts and set the Phase 1B gates from the results.

**3. Synchronous on-thread compilation and the per-unit size cap conflict with the exit gates.**

- **The conflict.** §4.4 caps each compile at 4 KiB of bytecode / 512 IR nodes. The hottest named functions are large: `nextToken`, prettier's `f:2235`, `executeFields`. I could not measure them (the app bundles aren't in the tree), but a function the size of postcss's `nextToken` almost certainly exceeds 512 IR nodes. Yet the `css-linter` gate (49 → ≤25 ms) depends on `nextToken`, and so does the 10-app total.
- **No easy way out.** Raising the cap puts multi-millisecond compiles from a four-pass optimizer on the critical path of 10–70 ms runs, with no background thread. JSC hides this cost by compiling concurrently.
- **What I'd do instead:** issue 1's build-time approach removes the conflict entirely. If it stays runtime, set the caps from measured sizes of the target functions, count compile time inside the gated wall time, and design compilation of hot loop regions (via OSR) for giant functions rather than whole functions.

**4. (Lower severity) Lean/Z3 proofs gate Phase 1B even though they verify models, not the emitted code.**

- The JIT is explicitly outside the TCB, so `JitOpt.lean`, `jit_rules.smt2` and the `Gc.lean`/`ShapePic.lean` extensions add no TCB claim.
- The bugs that actually matter are wrong root maps, incomplete deopt state, missing epoch re-checks after calls (since there's no code patching), and invalidation errors. `check.rs`, differential fuzzing, `clobberdead` and `IBEX_GC_STRESS` catch those.
- **What I'd do instead:** keep the proofs running in the background, but take them out of the exit gate.

### §8 decisions

1. **Scope trade:**
   - (b) Freeze general-JS C11 tuning in `ibex-aot`: **yes (0.8)**.
   - (a) The `RULES.md:58` exception as worded: **no (0.65)**. Either go build-time first and need no exception, or reword it honestly around "no training run / adaptivity".
2. **First architecture:** **`x86_64` first (0.7)**, since the dev host and fresh baselines are there. Design `mem.rs` around Apple's per-thread `MAP_JIT` write toggle from day one. Also note that notarized hardened-runtime macOS binaries need the `allow-jit` entitlement, which affects `ibex-standalone` packaging.
3. **Runtime trio (Promise/async, inline `Math.imul`, ropes/`JSON.parse`):** **land first (0.85)**. They are cheap, they help iOS, and they change both the interpreter baseline and the attribution (`mixHash`). Re-measure before setting the gates.

### Verdict: **REVISE**

The VM-integration design is solid. The RFC still needs to justify runtime compilation over build-time speculative compilation, and to demonstrate the attribution with committed evidence, before amending `RULES.md`/`NOT-DOING.md` and committing ~20–25k LOC.
