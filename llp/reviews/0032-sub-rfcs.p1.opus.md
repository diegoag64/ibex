# Panel Review — LLP 0030.000–0030.004 (Pass 1, Blind)

- **Seat:** Seat 4 (wt 4) — Opus (`claude -p --model opus --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0030.000`–`0030.004`
- **Verbatim output:**

---

I've finished checking the series against the source. Verdicts first, then the five issues, then what held up.

## Verdicts

| Sub-RFC | Verdict |
|---|---|
| `0030.000` no-cliff lowering / soft ICs | **APPROVE WITH MINOR REVISIONS**: the list of missing ops is incomplete (#3) |
| `0030.001` compile-cost collapse / compact exits | **REVISE**: the compiler-pass fixes in §2.1 are fine; the exit table in §2.2 is wrong (#2, #4) |
| `0030.002` mixed-tier calls / inline PICs | **REVISE** (#5) |
| `0030.003` inlining / loop precision / OSR | **REVISE**: the inlining diagnosis is wrong (#2). The loop fixes in §2.2 and the OSR pilot in §2.3 are sound |
| `0030.004` shared VM builtins | **APPROVE WITH MINOR REVISIONS**: nothing fundamental |
| **Overall** | **REVISE** |

## Fundamental issues (most serious first)

**1. The runtime-JIT scope trade was never ratified (whole series).**
- `rules/NOT-DOING.md:13-16` still says "A JIT compiler (for now)… do not build one or spend runtime/size budget on it", and `RULES.md:55` makes that file binding.
- LLP 0029's own status line (`0029:4`, `:68`, `:160`) says the NOT-DOING/RULES change "awaits user review of the Arm A vs. Arm B tradeoff table". No commit to `NOT-DOING.md` ever recorded it.
- `0030.000`–`.003` are runtime-JIT (Arm B) only. `0030.001` §2.2 goes further and splits the Arm A and Arm B exit mechanisms apart.
- The target is Bun on Linux. The rules' product bar is ≤1.0× Hermes on cold boot and execution (`RULES.md:48`), on iOS where Arm B can't run.
- **Instead:** make the 0029 trade (naming what comes off the doing-list) a gate in `0030.000`. Or justify the IR-level work (§2.1 compiler passes, no-cliff lowering, loop precision) on Arm A as well, and hold the Arm-B-only items (OSR, internal call ABI, the shared code page) until the trade is ratified.

**2. Exits are single-frame, which blocks the inlining `0030.003` depends on (`0030.001` §2.2 + `0030.003` §2.1).**
- `DeoptState` holds one frame: `bc_pc` plus `reg_map` (`hir.rs:192-196`).
- The inliner is correct only because nothing in an inlined callee may deopt after its first store (`build_inline_cfg.rs:11-20`).
- That rule is enforced by the eligibility checks (`build_inline_helpers.rs:719-850`): no native calls, no arithmetic after a store, at most one nested call, ≤160 B / 48 instructions. The caller must also have no exception handlers and ≤160 blocks (`build_inline_cfg.rs:51`).
- The MsgPack helpers `0030.003` names fail these checks, not the 24-site cap. In upstream `@msgpack/msgpack` (I inferred these bodies from the library; its source isn't in this repo), `readU8` calls the native `DataView.getUint8` and then does `this.pos++`. `readHeadByte` nests `readU8`. `pushMapState` makes nested StackPool calls plus stores.
- Raising the cap to 64 tiny sites will inline almost none of them.
- **Instead:** design `JitExitEntry` in `0030.001` as a chain of frames (caller plus inlined callee frames, each with `fn_id`, `bc_pc`, closure/this and registers). Then relax eligibility in `0030.003`. First, log the inliner's rejection reasons for `doDecodeSync` to confirm what actually blocks it.

**3. The "5 trivial missing ops" only count the first failure; `DefineOwn` is next (`0030.000` §2.2).**
- The table in research §4 records only the first deopt pc per function.
- Any object literal with a spread takes the non-template path (`aggregate.rs:115-121`). Each named property after the spread emits `DefineOwn` (`aggregate.rs:219-230`, `class.rs:165`).
- The JIT has no `DefineOwn` lowering. `build.rs:6` lists it as unsupported, so it hits the static Deopt at `build.rs:1383-1390`.
- So `Qr`'s `{...t, value: o, length: u, queue: n}` will still deopt right after the NewCell and CallBuiltin fixes. Prettier shows `define_own=1,970`. The exit metric "0 deopts on `Qr`", and the `0030.002` gate numbers that assume it, can't be reached as scoped.
- Related problem in §2.3: whether a site gets a soft IC is decided in `build.rs`. But `prove.rs` later removes later shape guards when an earlier guard on the same object dominates them (`prove.rs:5`, `154-157`, `337-343`). If the earlier check is soft and misses, the later load runs unchecked against the wrong shape.
- **Instead:**
  - Start with a static census: compile every function above 1% of fuel with `skip_profitability` and dump `hir.declined_ops` (already recorded at `build.rs:1387`).
  - Make the soft IC its own op: an inline hit plus a stub call that joins back, which `prove.rs` never treats as establishing a shape.
  - In the eviction policy, count unsupported-op exits separately from speculation misses.

**4. The exit kinds break `--step-fuel` and GC rooting (`0030.001` §2.2).**
- `kind==1` (budget pause) writes `paused_regs`, `paused_ics` and `cur_ip`. That matches a pause at the function's own loop backedge (`x86_64.rs:660-718`), which also flushes the loop header's block params rather than a `DeoptState`.
- But the per-call budget loops it replaces (`x86_64_call.rs:611-632`) handle a pause that came from the callee. There the callee already owns the paused state, and the caller must flush every register except `dst_bc_reg` and leave `paused_*` alone. Merged as written, resume breaks after every JIT→X call.
- Separately, the shared handler reads a register snapshot saved on the native stack, which the GC can't see. It then allocates VirtualObjs via `ibex_slow_new_object_buf`, which can trigger a minor GC (`slow.rs:535-548`). Any tagged pointers still in the snapshot go stale when objects move. The current inline stubs (`x86_64_stubs.rs:909-940`) appear to have the same ordering hazard already.
- **Instead:**
  - Use four kinds: deopt, own-loop pause at the target block, pause propagated from a callee (skip `dst`), and throw.
  - Make materialization two-phase: first write every non-virtual value into `fp->regs` and copy VirtualObj field values into `jit_root_stack`, and only then allocate.

**5. Making JIT→INT as cheap as INT→INT is unproven, and the call ABI conflicts with `0030.001` (`0030.002` §2.1–2.2).**
- Dropping the Rust hop removes only an `ensure_verified` lookup that always hits plus `SlowEntryGuard` (`aot_rt.rs:472-503`).
- Every JIT→INT call still opens a fresh `ibex_dispatch_enter` C frame (776-byte prologue plus `VmState` spills) that INT→INT never pays. The RFC marks shrinking that frame "optional", and nothing breaks down the 40 ns to support the 26–28 ns target.
- The fast path also only applies when `jit_hotness == 0xffff`, i.e. it speeds up calls into functions the JIT has given up on.
- The dual-entry ABI clashes with `0030.001`:
  - Frame offsets are fixed relative to `rbp` (`x86_64.rs:75-80`; `OFF_OUT_RET=-48` sits under the five callee-saved pushes).
  - Every exit path hard-codes `pop r15..rbx` (`x86_64.rs:300-306`, `x86_64_stubs.rs:964-971`).
  - The callee rebases `r15` (the root-stack base) to its own slots, and the caller can't recover its old value.
  - A "0 B TA-cache" frame would move `OFF_SPILL_BASE`, which the side table's stack-slot offsets assume.
- **Instead:**
  - After `.000`/`.001`, make admission call-graph-aware: compile a declined callee once it has been entered from JIT code N times. That removes crossings instead of making them cheaper.
  - Keep the direct C entry as a small cleanup.
  - Profile the 40 ns with `perf annotate` before building the new ABI.
  - Fix one frame layout in `0030.001`: make the C-ABI entry a shared thunk that calls the internal body.

## Checked and sound

- **Generic `CallBuiltin` lowering:** `ibex_jit_call_builtin` falls back to `ibex_slow_call_builtin`, which roots its arguments (`slow_calls.rs:478-533`). The interpreter falls back to the same function.
- **Skipping the Rust re-verification:** a non-NULL `cfm->code` already means the function is verified (`dispatch_aot_helpers.c:757-761`, `modules_rt.rs:484`).
- **Scanning only the active part of the root stack:** the prologue bumps `jit_root_sp` and initializes its slots (`x86_64.rs:269-283`). The win is negligible, though: about 8K visits per minor GC, over a handful of GCs.
- **OSR trigger:** hooking `L_refill_budget` (`dispatch.c:1185`, 16,384-tick slice) adds no hot-path cost and keeps fuel deterministic.
- **File caps (not fundamental, but unplanned):** `build_inline_cfg.rs` is at 1,463/1,500 lines and `0030.003` adds three features to it. `0030.000` touches `build.rs` (1,419) before `0030.001`'s promised deletions land.
- **`0030.004`:** sound. One note: §2.1 Layer A and §2.4.1 are JIT-only, so they don't help default or iOS builds as the RFC claims.
