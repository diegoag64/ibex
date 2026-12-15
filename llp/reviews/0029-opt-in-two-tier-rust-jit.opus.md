# Panel Review — LLP 0029 (Pass 1, Blind)

- **Seat:** Seat 4 (wt 4) — Opus (`claude -p --model opus --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0029-opt-in-two-tier-rust-jit.rfc.md`
- **Verbatim output:**

---

**Verdict: REVISE.** Don't approve the `NOT-DOING.md` scope trade on this draft. The direction (closing the dynamic-JS gap) is reasonable, but the RFC picks an architecture, sets its gates and trades scope before it has shown where the 2× gap actually comes from. The repository's own data argues against the Phase 1 premise.

## Fundamental issues (most serious first)

### 1. The gap probably isn't where a JIT works, and the repo's own data points that way
- **The evidence:** LLP 0024 already ran something close to a perfect non-speculative baseline compiler: full `ibex-aot`. It is Clang -O3 with inline `Pic4` probes (`crates/ibex-aot/src/emit.rs:1110,1131`) and every `dispatch_abi.h` inline helper.
  - Leave out the two apps where code bloat made it regress (graphql, prettier). On the other 8 apps, exec went 239 → 212 ms against Bun's 102 ms (`llp/0024-closing-the-bun-aot-gap.research.md:86-98`).
  - So removing dispatch entirely closed about **20%** of the gap.
  - The hotspot column in the same table is mostly runtime code: `String.prototype.split`, `RegExp.test/exec` (18–20%), `Object.assign`, `TagArgumentsObj`, `Promise` and `<async_run>`, iterators, `toNumber`. JSC wins those with its regexp JIT (YARR) and its builtins, not with its JS JIT.
- **Why it's fundamental:** Tier 1 has no speculation, so per function it is weaker than `ibex-aot`. The Phase 1 gate (10-app exec 430 → ≤320 ms, ≥50% of the gap) is very unlikely by construction. §1's reason 3 (lack of runtime speculation) is presented as something LLP 0024 established, but it is this RFC's own hypothesis.
- **What I'd do:** Make Phase 0 a real go/no-go *before* any scope trade.
  - Split 10-app and `S2a` time into: removable dispatch, IC/shape checks, call overhead, builtins/regexp/strings, and GC/allocation.
  - Run a "compact full AOT" oracle (all functions, cold paths out-of-line) as an upper bound for what Tier 1 could do.
  - If the addressable share times a realistic speedup can't reach the target, the right program is probably runtime work (regexp, string builtins, arguments/async machinery), not a JIT.

### 2. Tier 1 is ahead-of-time compilation in disguise, so it breaks a binding rule and contradicts the RFC's own reasoning
- **The rule:** `rules/RULES.md:58-59` says nothing may be compiled at runtime that could be built ahead of time. The RFC never mentions it.
- **Tier 1 has no runtime inputs:** with the OQ2 leaning (data-driven `Pic4::entries[0]`, no baked shapes, position-independent, shareable code), nothing Tier 1 emits depends on runtime data. By the rule's own logic, it should be built ahead of time.
- **It's the rejected design:** §3 rejects copy-and-patch because one-to-one bytecode templates over a register-pinned computed-goto interpreter only give about 1.2–1.5×. A non-speculative baseline JIT falls in the same class, so that reasoning applies to Tier 1 as well.
- **The scope trade isn't a trade:** freezing `loop_opt_*` and C11 throughput work on large apps gives up nothing, because LLP 0024 already showed that path is a dead end. It also doesn't address the actual bar (`NOT-DOING.md:7-9`: Exact3 at ≤1.0× Hermes, which is already met 21/21).
- **What I'd do:** Swap the phases. The Rust direct-emit backend with hot/cold (`farcode`) splitting becomes a Clang-free *AOT* backend: no W^X, no conflict with `NOT-DOING.md`, usable on iOS (the actual product), and it removes the 10–133 s Clang latency. Only a *speculative* tier can justify runtime code generation, so that tier, gated on issue 1's data, is what the spike should test. Any real scope trade has to name a bar change or remove something substantive.

### 3. The RFC ignores the C fast-path layer, which is a big part of what makes ibex3 fast today
- **Size of that layer:** about 16k lines of `dispatch*.c/.h`, about 52 always-inline helpers, and a dozen epoch-guarded side caches beyond `Pic4` (`dispatch_abi.h:166-176`, `:271-375`). Examples: `MegaGet`, `ByVal`, `ForIn`, `ObjectAssign`, `ObjectRest`, `GenProto`, `InstanceOf`, `RegExpFast`, `CapFast`, `BoundFnFast`, and the `*_clean_epoch` guards.
- **Why AOT doesn't have this problem:** `ibex-aot` gets all of it for free by emitting C that includes `dispatch_abi.h`.
- **Why the JIT does:** a Rust machine-code emitter can't inline any of it. Each fast path must either be rewritten by hand for both x86-64 and ARM64 (a third and fourth implementation of the same semantics, outside CBMC and `c_abi_parity` coverage), or become an out-of-line call.
  - With out-of-line calls, Tier 1 loses to the interpreter on exactly the operations that dominate real apps.
  - The "3-instruction farcode call to an existing helper" assumes callable helpers exist; many of these fast paths are inline in the handlers.
- **Why it's fundamental:** the 6–10k LOC and +100–180 KiB estimates don't hold, and the parity and assurance story breaks with them.
- **What I'd do:** Inline only a measured minimal set (arithmetic, monomorphic own-slot `Pic4`, packed array index, direct call). Get everything else from the same C source, e.g. Clang-built stencils of the `dispatch_abi.h` helpers at ibex3 build time.

### 4. §4.4's Tier-2 GC rooting assumes something that doesn't exist
- **What the GC scans today:** `VmRoots::visit_roots` walks only `frames[..active_frames]` and the live prefix of `reg_stack` (`crates/ibex-vm/src/vm_config.rs:333-351`). It never walks the native stack.
- **The problem:** Maglev-style tagged spill slots in *native* frames need a new native-stack walker. It would have to find JIT frames mixed in with C dispatch and Rust helper frames, with no guarantee of frame pointers. That is the stackmap and frame-walking machinery the RFC says it avoids, plus a new `Gc.lean` obligation.
- **What I'd do:** Put Tier-2 tagged spill slots in the VM register window (set the frame's `num_regs` to `num_regs + num_tagged_slots`) and keep only untagged scratch on the native stack.
  - `visit_roots` stays unchanged, and deopt and `DISPATCH_BUDGET` materialization see the values for free.
  - A single-threaded stop-the-world collector has no non-call safepoints, so the live-register mask is unnecessary: spill tagged values before every helper call.

### 5. The claim that the post-emit binary checker keeps the JIT out of the T1b TCB doesn't hold as written
- **The RFC's own fast paths break the stated property** (accesses only to `[r_cage+u32]`, `r_fp`/`r_regs`, or the stack; indirect calls only to allowlisted helpers):
  - `fm->ics` (`Pic4` tables outside the cage).
  - JIT→JIT calls through `vm->funcs[fn_id].aot_fn`.
  - EPT-resolved TypedArray data outside the cage.
  - The `VmState` caches and `consts`.
- **Why it's much bigger than VeriWasm:** verifying this means proving that a bounds check dominates every cage-derived index into about ten host tables. "No `HostCap` forgery" is a value-flow property, not an address property. That is a far larger checker than ~1k LOC.
- **Why it matters in practice:** `ibex-agent` and `VmPool` turn on `hardened_va_cage` by default on exactly the 64-bit non-iOS hosts where the JIT would run (`TCB.md:14`).
- **What I'd do:** State that `--features jit` is outside the verified profile, like `ibex-aot` (`TCB.md:16`). Make it mutually exclusive with `lockdown`/`hardened_va_cage` until a checker actually exists.

## Open Questions (§8)

1. **Pinning in try/catch:** Use Static Hermes's rule (no global register pinning in functions that have exception handlers). Almost every op inside a `try` can throw, so spilling at throwing sites amounts to spilling everywhere. **0.8**
2. **`Pic4` strategy:** Read `entries[0]` from the data at runtime. **0.8** Note that this choice strengthens issue 2: Tier 1 then has no runtime inputs at all.
3. **Background vs. synchronous compile:** Make synchronous the default everywhere at first. It's deterministic, needs no locking, and runs are 10–90 ms. Add a worker thread only after measuring a need. **0.7**
4. **Is the checker enough for T1b?** No, not as specified (see issue 5). **0.85**
5. **Which architecture first:** Prove one end to end, and make it `aarch64-apple-darwin`, not x86_64. Every Bun baseline in LLP 0024 and 0026 was measured on Apple Silicon, and `MAP_JIT` W^X is the hardest constraint there. **0.7**
