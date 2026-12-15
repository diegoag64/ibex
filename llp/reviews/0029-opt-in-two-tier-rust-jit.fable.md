# Panel Review — LLP 0029 (Pass 1, Blind)

- **Seat:** Seat 2 (wt 2) — Fable (`claude -p --model fable --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0029-opt-in-two-tier-rust-jit.rfc.md`
- **Verbatim output:**

---

# Review: LLP 0029 (opt-in two-tier Rust JIT)

**Verdict: REVISE.** The ABI facts the RFC leans on mostly check out, but the performance premise is unproven and the scope trade, the T1b claim and the Tier 2 design each have a fundamental gap. I read the listed files only; nothing was run.

## 1. The performance premise is unverified, and the repo's own data leans against it

- **Issue:** The RFC assumes the Bun gap is dispatch- and speculation-shaped. `ibex-aot` is already Tier 1 semantics compiled by Clang -O3: same `IbexAotFn` ABI, inline `Pic4` paths, helpers and fuel exit (`emit.rs:1-13, 86-181`). Full AOT moved 10-app exec from 430 to 441 ms (LLP 0024 §2.3).
- **Small apps show no gain either:** These are the apps where code bloat is the least plausible excuse.

  | App | Interp exec (ms) | Full AOT exec (ms) |
  |---|---:|---:|
  | `css-linter-postcss` | 29 | 28 |
  | `react-dom-ssr` | 32 | 33 |
  | `async-sse-pipeline` | 10 | 10 |
  | `edge-api-hono` | 5 | 7 |

- **The L1i explanation is an inference:** LLP 0024 §3.1 cites no counters for it. The same table's hotspots point at runtime the JIT never touches: `RegExp.test` 18%, `RegExp.exec/test` 20%, `split` 13%, `Promise` 28% plus `<async_run>` 19%.
- **Why it is fundamental:** The Phase 1 gate needs 1.34× on the suite and 1.47× on `S2a`. §3 rejects 1-to-1 stencils because they yield only ~1.2–1.5× on pure dispatch. The Phase 0 gate uses `m-loop`, `j1-4shape` and `j7-u8-16m`, where AOT already wins 234×, 6× and 55× without that transferring to apps. The gate can pass while the premise is false.
- **Instead:** Do the attribution before ratifying anything, in two steps that need no new code.
  1. Split exec time on `S2a` and the 10 apps into bytecode self-time, builtins, GC/alloc and call glue, with a kill line.
  2. Use AOT as a Tier 1 oracle: PGO-select the top-N hot functions with the text budget lifted. Full AOT is an imperfect proxy because large modules force out-of-line helpers (`emit.rs:216-219`), and `pgo@128` packs only 4–9 functions.

  If Clang cannot reach 320 ms that way, a single-pass baseline will not. Make the Phase 0 gate an app number.

## 2. The scope trade is not a trade, and two binding rules go unmentioned

- **Issue:** What comes off the doing-list is `loop_opt_*` expansion and large-app AOT chasing, which LLP 0024 already showed is a dead end. `NOT-DOING.md` says "If nothing can come off, the answer is no."
- **What goes on:** 26–35k LOC across two ISAs, a binary verifier, three proof suites and two fuzzers. LLP 0015 puts the whole runtime core at about 64k LOC.
- **Rules not addressed:**
  - `RULES.md:58` is a `[check]`: "Nothing is compiled… at runtime that could be built ahead of time."
  - LLP 0015 §1 lists "Zero JIT" as a premise of the verification programme.
  - Tier 2 and Phase 3 have no date, so they are speculative specs under the repo's own rule.
- **Wrong consumer:** The binding bar is Hermes on Exact3, where the JIT links 0 bytes. "What this unblocks" names a benchmark outcome, not a consumer.
- **Instead:** Ratify the trade only alongside a Tier 1 RFC that has issue 1's data, names the consumer, amends the runtime-compilation rule explicitly and removes something with live cost.

## 3. The SFI checker cannot deliver "out of the T1b TCB" as specified

- **Issue:** The §6 policy allows only `[r_cage+u32]`, `r_fp`/`r_regs` and the stack. §5.2 inlines accesses outside that set:
  - `Pic4` probes through `fm->ics`, an out-of-cage table.
  - Nursery bumps through `vm->nursery_ptr`.
  - `vm->funcs[fn_id]` loads.
  - Next-`CallFrame` and register-window writes, which need the `frames_end`/`reg_stack_end` check (`dispatch.c:1046-1051`).
  - TypedArray elements, which are host buffers reached through the EPT with table-owned lengths (`dispatch_fast_inline.h:1386-1416`).
- **Why it is fundamental:**
  - The EPT case needs value-range and dominance reasoning, plus invalidation once Tier 2 hoists data/length loads. Pattern checks do not cover it.
  - Allowlisting helper targets does not constrain helper arguments (`Pic4*`, `CallFrame*`, `out_ret*`), so a miscompiled argument is a confused deputy.
  - A Verus-verified checker needs verified decoders and semantics for both ISAs. The 800–1,200 LOC estimate is not credible; the practical outcome is a trusted decoder.
- **Instead:** Treat `ibex-jit` like `ibex-aot` in `TCB.md` §1: outside the boundary, off in verified and agent profiles, covered by `--step-fuel` parity, GC stress and fuzzing. Drop §6 rows 1–4 from the exit gates.

## 4. Tier 2 is "locked from Day 1" but silent on the parts this VM makes hard

- **GC root discovery:** `VmRoots::visit_roots` (`vm_config.rs:333-351`) finds frame roots only through `frames[..active_frames]` and the `reg_stack` prefix. Tagged native-stack slots need a frame walker across interleaved Rust, C and JIT frames. A simpler design puts Tier 2 tagged spills in an extended `fp->regs` window, which the existing scanner already covers.
- **Inlining against a contiguous frame stack:** Callees sit at `fp+1` with registers at `regs + fp->num_regs`. Pause, throw unwinding and stack capture all read real `CallFrame`s. An inlined frame that calls out has no reserved slot to materialise into.
- **On-stack invalidation:** Patching entries does not cover active frames that elided `proto_epoch` checks across a call.
- **Recursion depth:** The reused `aot_depth` guard is 256 (`abi.rs:263`); the interpreter allows 4,096 frames (`vm.rs:33`). Compiled recursion would throw `RangeError` 16× earlier.
- **Instead:** Cut §5.3, §6 rows 3–4, Phase 3 and the Tier 2-driven locks. Write Tier 2 as its own RFC after Tier 1 data exists.

## Open questions (§8)

| # | Choice | Confidence |
|---|---|---:|
| 1 | Static Hermes rule: no pinned globals in functions with handlers. Any call can return `DISPATCH_THROW` or `DISPATCH_BUDGET`, and handlers read `fp->regs`. | 0.80 |
| 2 | Data-driven `entries[0]` load and compare, with no baked shape immediates in Tier 1. | 0.85 |
| 3 | Synchronous by default. The `Vm` model is single-active-context, and fuel parity needs determinism. | 0.85 |
| 4 | No, the checker is not sufficient for a T1b claim (issue 3). | 0.90 |
| 5 | One arch first, and make it `aarch64`. Every baseline in LLP 0024 and 0026 is darwin/arm64, so an x86-first gate has no recorded baseline to compare against. | 0.75 |
