# LLP 0029: Shared Speculative CFG-SSA Compiler (`ibex-ssa`) with Dual Drivers (Build-Time AOT `.o` & Opt-In Runtime JIT)

**Type:** RFC
**Status:** Implemented (build-time SSA and opt-in runtime JIT, scope trade recorded 2026-12-12 in `rules/NOT-DOING.md`)
**Systems:** VM, JIT, AOT, Heap, Bytecode, Verification, Standalone CLI
**Author:** Charlie Cheever
**Implementer:** Charlie Cheever / Antigravity
**Date:** 2026-12-11
**Revised:** 2026-12-11 (Pass 2 panel synthesis + Step 0 landing: unified both forks behind ONE pure-Rust Speculative CFG-SSA compiler core `crates/ibex-ssa` driving two thin backends — Arm A build-time `.o` + offline `.pgo` and Arm B opt-in runtime W^X JIT — so both are benchmarked head-to-head on identical IR/passes before ratifying any `RULES.md`/`NOT-DOING.md` amendment; replaced `fp->regs[bc_num_regs..]` spills with a dedicated VM-owned `jit_root_stack` scanned by `VmRoots::visit_roots`; defined an explicit `ibex_jit_deopt_to_interp` trampoline + entry-fuel leaf contract; moved JIT entry slots onto `LoadedModule` with cross-slab revocable dispatch and `jit_depth == 0` slab retirement; hardened `proto_mutation_epoch` vs. moving `Pic4` holder reloads; raised IR unit cap to `>= 16 KiB` bytecode / `8k–16k` IR nodes to cover measured hot functions like `nextToken` (`3,762 B`); strict `#[cfg(feature = "jit")]` / `#ifdef IBEX_JIT` `0 B` gating; split Stage B into `1B-1` core speculative SSA + `1B-2` allocation sinking with async Lean 4 + Z3 proofs; committed `bench/attribution.mjs` and folded in Step-0 `Math.imul` + pure-C `new Promise`/pending-adoption wins.)
**Related:** LLP 0000, LLP 0001, LLP 0002, LLP 0004, LLP 0005.002, LLP 0015, LLP 0023, LLP 0024, LLP 0026, LLP 0027, LLP 0028

---

## 1. Motivation & Reproducible Attribution (`bench/attribution.mjs`)

`ibex3` already sweeps pinned Hermes **21/21** and beats **Bun AOT (`bun build --compile`)** on binary size (`2.1–4.1 MiB` vs. `59.4 MiB`), cold start (`1.5×–2.0×` faster), streaming & multi-tab RAM (`2×–6.7×` lower), `.ibx.ts` compute kernels (`1.73×–22×`), and full coding-agent `S3` turns (`133.9 ms` vs. Bun's `134.2–150.0 ms`, `LLP 0026`).

Reproducible Linux `x86_64` attribution (`node bench/attribution.mjs --samples 5 --bun --aot --real-apps`, AMD EPYC 9454, `Bun 1.4.5`, post-Step-0 zero-JIT `Math.imul` + pure-C `Promise` fast paths):

| Workload | `ibex3` interp *(post-Step 0)* | `full+PGO` AOT *(Clang `-O3`)* | **Bun 1.4.5** | Gap (`interp / bun`) | **JS % vs. Native %** *(time-weighted)* |
|---|---:|---:|---:|---:|---:|
| `spatial-delaunay-rbush` | 67 ms | 50 ms *(25.4s)* | **18 ms** | **3.72×** | **99.4% JS** / 0.6% Nat |
| `search-etl-minisearch` | 112 ms | 95 ms *(21.4s)* | **36 ms** | **3.11×** | **96.7% JS** / 3.3% Nat |
| `css-linter-postcss` | 49 ms | 56 ms *(19.1s, regressed)* | **19 ms** | **2.58×** | **95.1% JS** / 4.9% Nat |
| `prettier-format-js` | 185 ms | *(regresses, LLP 0024)* | **89 ms** | **2.08×** | **95.7% JS** / 4.3% Nat |
| `protocols-msgpack-xml-csv` | 85 ms | 84 ms *(auto@128)* | **34 ms** | **2.50×** | **97.1% JS** / 2.9% Nat |
| `graphql-engine` | 72 ms | *(regresses, LLP 0024)* | **43 ms** | **1.67×** | **92.9% JS** / 7.1% Nat |
| `react-dom-ssr` | 62 ms | — | **27 ms** | **2.30×** | **91.5% JS** / 8.5% Nat |
| `react-tsx-native` | 21 ms | 21 ms *(auto@128)* | **12 ms** | **1.75×** | **88.2% JS** / 11.8% Nat |
| `edge-api-hono` | 10 ms | 10 ms *(auto@128)* | **8 ms** | **1.25×** | 77.3% JS / 22.7% Nat |
| `async-sse-pipeline` | **20 ms** *(was 23 ms)* | 20 ms | **5–6 ms** | **3.3–4.0×** | **90.3% JS** / 9.7% Nat *(was 33.5% Nat!)* |
| **10-App TOTAL** | **683 ms** | — | **291 ms** | **2.35×** | **~94% JS / ~6% Nat** |
| **`j4-schema`** *(10k records)* | 9 ms inner / **14.7 ms wall** | 8 ms / 12.4 ms | **4 ms inner** / 73.4 ms wall | **2.25×** *(exec)* | **99.9% JS** / 0.1% Nat |
| **`S2a-CPU`** (`asm + md`) | **65 ms** *(was 74 ms)* | **64 ms** *(15.8s)* | **19 ms** | **3.42×** | **78% JS** / 22% Nat (`JSON` ~8 ms vs 5 ms) |
| **`mixHash_25k`** *(micro)* | **16 ms** *(was 20 ms)* | **14 ms** *(was 16 ms)* | **2 ms** | **8.0×** | 100% JS (`charCodeAt` + `Math.imul`) |

Step-0 zero-JIT wins (`dispatch*.c` / `emit_call.rs` / `promise.rs`, iOS-safe) already eliminated `18,332` of `18,334` `ibex_slow_construct` calls on `async-sse-pipeline` (`Promise [native]` dropped `25% → 0.1%` CPU, `23 → 20 ms`, shifting `async-sse-pipeline` itself to **90.3% JS** in `<async_fulfilled>`/`<async_step>`/`parseSse`/`makeSsePayload`) and cut `mixHash_25k` (`20 → 16 ms`) and `S2a` (`74 → 65 ms`). Rope strings are explicitly deferred to a separate RFC because `str_raw_view` is CBMC-verified across `dispatch*.c`.

Three empirical facts bind the architecture:
1. **9 of 10 real apps (~94% of 10-app CPU) and `j4-schema` (99.9%) are overwhelmingly pure JS execution — NOT native builtins or GC.**
2. **Bytecode dispatch is only ~10–20% of the Bun gap.** Full Clang `-O3` AOT eliminates 100% of dispatch yet still runs `S2a-CPU` `64 vs 19 ms`, `mixHash_25k` `14 vs 2 ms`, `highlightCodeLine` `33 vs 12 ms`, `j4-schema` `8 vs 4 ms`, `spatial-delaunay-rbush` `50 vs 18 ms`, and regresses `css-linter-postcss` `49 → 56 ms` (`nextToken` bloats to `534 KiB` of C).
3. **~60–75% of the gap requires speculative CFG-SSA optimization:** cross-block `f64`/`i32` unboxing + loop-hoisted string/array/TypedArray/PIC guards, speculative leaf/intrinsic inlining (`charCodeAt`, `Math.imul`, `vNum`/`vStr`/`vBool`, `_link`, `inCircle`), compact `farcode` cold-exit outlining so large functions stay L1i-resident, and (in `1B-2`) allocation sinking for non-escaping objects/strings.

---

## 2. Core Architecture: ONE Shared `crates/ibex-ssa` Core, Two Thin Drivers

To resolve the Pass 2 panel's strategic fork (*build-time speculative `.o` + offline PGO* vs. *opt-in runtime W^X JIT*) with **measurements instead of guesswork**, we build **one pure-Rust, zero-third-party-dependency Speculative CFG-SSA compiler core (`crates/ibex-ssa`)** directly above `dispatch.c` (no standalone Tier-1 baseline JIT, no Sea-of-Nodes, no tracing JIT, no runtime LLVM/Cranelift), paired with **two thin output drivers** sharing 100% of `hir`, `rules`, `prove`, `opt`, `sink`, `lir`, `arch/x86_64`, `deopt`, `check`, and Lean 4/Z3 proofs:

```
.ibc bytecode + FeedbackSnapshot (from offline .pgo OR live VM Pic4/callee counters)
      │
      ▼
crates/ibex-ssa  (shared pure-Rust CFG-SSA core: ~95% of code)
  hir → build → rules → prove → opt → [sink] → lir → check → arch/{x86_64,aarch64}
      │                                           │
      ▼                                           ▼
Arm A: Build-Time AOT .o Driver (~400 LOC)   Arm B: Opt-In Runtime W^X JIT (~1.2k LOC)
  - Direct ELF/Mach-O .o writer (no Clang!)    - #[cfg(feature = "jit")] / #ifdef IBEX_JIT
  - Zero W^X, 0 ms warmup, iOS-legal           - 0 B in default/Exact3/iOS builds
  - Consumes offline .pgo (LLP 0023)           - Zero training run; live Pic4/callee feedback
  - Guard fail -> ibex_jit_deopt_to_interp     - Re-specializes dynamic/polymorphic shapes
```

**Why dual drivers first:**
- **Arm A (Build-Time `.o` + PGO)** preserves `rules/RULES.md:58`, works on iOS, has 0 ms warmup on `6–185 ms` CLIs, cuts AOT build time from `19–25 s` Clang down to `< 100 ms`, and fixes `css-linter-postcss`'s `534 KiB` C bloat via `farcode` outlining — **and** can replace `crates/ibex-aot`'s JS C11 transpiler (keeping `.ibx.ts` Clang leaves).
- **Arm B (Opt-In Runtime W^X JIT)** needs zero PGO training run, adapts to dynamic unseen inputs/shapes, and runs on arbitrary `--eval`/REPL/dynamic workloads (adding `~350–650 KiB` only when `--features jit` is enabled; `0 B` on iOS/Exact3).
- **Step 1 empirical gate (before editing `RULES.md` or `NOT-DOING.md`):** Build the narrow vertical slice of `crates/ibex-ssa` + **both** drivers on `x86_64`, benchmark **Arm A** vs. **Arm B** vs. `dispatch.c` vs. `ibex-aot` vs. `Bun 1.4.5` across `mixHash`, `highlightCodeLine`, `j4-schema`, `spatial-delaunay-rbush`, and `css-linter-postcss`, and **only then** ratify the exact scope trade (`Arm A only`, `Arm B only`, or `both`) in `rules/NOT-DOING.md` and (only if Arm B earns a material real-app win over Arm A) a ≤ 20-word clarification in `rules/RULES.md` (keeping `RULES.md <= 700` words; currently `665/700`).

---

## 3. Hardened Architectural Invariants (All Pass-1 & Pass-2 Mechanical Fixes)

Every codebase-verified mechanical bug caught across both 5-seat panel passes is fixed structurally before writing `ibex-ssa`:

### 3.1 Dedicated VM-Owned `jit_root_stack` (Never Extending `fp->regs[bc_num_regs..]`)
- **Why extending `fp->regs` is illegal:** `vm_exec.rs:211-224` stores excess `argc` rest arguments in `fp->regs[bc_num_regs..argc]` (`OP_NEW_REST_ARRAY`, `CallSuperForward`), and `ibex_try_push_setter_frame` (`dispatch_fast_w18.c:63,87`) assumes `fp->num_regs <= 254` and writes ignored setter returns to `regs[fp->num_regs]`.
- **Invariant:** Leave `CallFrame::num_regs` and `fp->regs[0..max(bc_num_regs, argc)]` **100% untouched** (exact bytecode contract). Add a separate VM-owned contiguous **`jit_root_stack: Box<[Value]>`** (`VmRoots`) with a watermark pointer `vm->jit_root_sp: *mut u64` / `vm->jit_root_end: *mut u64` (inside `#[cfg(feature = "jit")]` or shared AOT/SSA runtime).
  - Each SSA-compiled function saves `prev_root_sp`, bumps `vm->jit_root_sp` by `ssa_tagged_spills` slots (zero/undef-initialized), keeps all live GC-traced temporary spills in `[prev_root_sp .. jit_root_sp]` across any GC-capable call, and restores `vm->jit_root_sp = prev_root_sp` on every return/deopt/throw exit.
  - `VmRoots::visit_roots` scans `jit_root_stack[..active_len]` alongside `reg_stack` — **zero native-stack GC walker**, zero collision with `argc`/`OP_NEW_REST_ARRAY`/`ibex_try_push_setter_frame`.
  - Unboxed non-pointers (`i32`, `f64`, loop indices) live in hardware registers or native OS stack spill slots across non-allocating regions. **No raw `cage_base + off` or EPT data pointer may survive any GC-capable call.**

**Entry roots on AArch64 (2026-12-19).** A function without root slots leaves the root stack pointer alone. Otherwise, load the previous pointer, check the entire reservation and publish it as before. Initialize pairs of consecutive slots to undefined using one `STP` per pair for up to 32 pairs. The final pair starts at byte 496. Use single stores for any remaining slots. Complete initialization before the first safepoint. The fixed save area and all exit paths stay the same.

**Entry roots on Unix x86-64 (2026-12-15).** Use this optimization for a planned direct recursive call, a live `AllocCell` initialized with constant undefined (LLP 0032.003 §2.3), or a body with forwarded constructor checks and no private leaf copy. Set `IBEX_JIT_NO_EMPTY_CELLS=1` or `IBEX_JIT_NO_FACTORY_ROOTS=1` to disable the cell or constructor case, respectively. When the ordinary entry has no predecessors and there are at most 64 roots, use the leading `EntryReg` loads assigned to root slots to initialize those slots. Stop at the first other live instruction. Check the capacity first, copy the frame arguments, fill the remaining slots with undefined and publish the new stack pointer. No safepoint separates these steps. An exhausted stack resumes the unchanged entry frame. OSR and entries with incoming branches use ordinary initialization. Set `IBEX_JIT_NO_ENTRY_ROOTS=1` to disable fusion.

### 3.2 Explicit Deopt Trampoline, OSR Entry, Leaf-Entry Fuel, & `jit_depth` Fallback
- **Single deopt contract (`ibex_jit_deopt_to_interp`):** Every mid-function guard failure (in both Arm A `.o` and Arm B JIT) jumps to a `farcode` stub that:
  1. Materializes any live bytecode registers (`fp->regs[r]`) and sunk allocations (handling OOM cleanly as `DISPATCH_OOM` without corrupting pause state);
  2. Restores `vm->jit_root_sp`;
  3. Tail-calls **`ibex_jit_deopt_to_interp(vm, fp, deopt_ip, out_ret)`** (mirroring `ibex_aot_dispatch_interpreted`, setting `entry_fp = fp`, entering `ibex_dispatch_enter` at `deopt_ip`, and returning `DISPATCH_OK | DISPATCH_THROW | DISPATCH_BUDGET | DISPATCH_OOM` identically to any `IbexAotFn` caller).
  - Because `ibex_jit_deopt_to_interp` completes the current frame to its `OP_RET`/`OP_THROW`/`DISPATCH_BUDGET` exit, `C → SSA`, `SSA → SSA`, and `DISPATCH_BUDGET` pause/resume compose with **zero** caller awareness.
- **Leaf inlining & exact fuel contract:** Even straight-line JS leaf functions decrement fuel on entry (`dispatch.c:1047`) and can pause on `--step-fuel`. Every speculatively inlined leaf callee therefore emits the exact `--budget` check at the inlined call site and **deopts to `deopt_ip` right before the call** if `budget == 0` (preserving bit-identical `fuel_spent()` and `--step-fuel` pause PCs with zero synthetic frames). Non-leaf calls always push a canonical `CallFrame` on `frames[]`.
- **Constructor call sites.** Before `ibex_aot_compact_construct` falls back to Rust, publish the caller frame and the `Construct` opcode PC. Reentrant entry uses that PC for error stacks. Prepared callee frames still save the post-call PC for resumption.
- **Safe recursion fallback:** Cap native recursion at `vm->jit_depth < 256` to bound OS stack usage; at `256`, fall back transparently to stackless `dispatch.c` (never throwing early before `DEFAULT_MAX_FRAMES = 4,096`).
- **Explicit OSR & hotness (Arm B):** Add a per-function `u16` hotness counter on `LoadedModule` (gated behind `#[cfg(feature = "jit")]`) decremented on entry and loop backedges (never piggybacking on `DEFAULT_FUEL_SLICE = 16,384`). OSR enters a compiled loop header via an explicit `ibex_jit_osr_enter(vm, fp, entry_pc, out_ret)` call that completes the frame.

**AArch64 jumps and pauses (2026-12-13).** Charge the taken backedge once. When the slice ends, publish the current frame and target PC and call `SlowBudget` before continuing. On a positive grant, an unconditional jump still needs its parallel moves. On pause, reconstruct the header from the jump’s pre-move map. A conditional backedge has already performed its moves and uses the header parameters. Both paths save the paused registers and caches, release the root window and return the budget status. Dispatch expects a positive grant. Passing zero to a decrementing interpreter can undercount subsequent work.

### 3.3 Module-Owned Dispatch Slots, Cross-Slab Safety & `jit_depth == 0` Retirement
**AArch64 callee saves (2026-12-17).** Keep the frame pointer, return address and x19–x24 in fixed pairs. The output pointer in x23 shares its pair with x24. Save each remaining pair in x25–x28 and d8–d13 only when register allocation uses at least one member. Include registers assigned to block parameters, even when they are only written by a parallel move. Use the same pairs in reverse order on every exit, including a failed root reservation. Each pair takes 16 bytes, so stack alignment and spill offsets relative to the final stack pointer stay unchanged.

Reserve the aligned frame with one subtraction when saves and spills together fit in 512 bytes. Use fixed offsets from the stack pointer for each pair. The highest pair, x29 and x30, starts 16 bytes below the incoming stack pointer. Point x29 at that record. For a larger frame, reserve spills separately after saving the pairs and release them before restoring the pairs. This keeps every pair within the signed seven-bit offset range of `STP` and `LDP` in eight-byte units.

**AArch64 constants (2026-12-17).** The shared JIT and object encoder starts a 64-bit constant with `MOVZ` at its lowest nonzero 16-bit chunk. Emit `MOVK` only for the remaining nonzero chunks. Zero and tags confined to the high 16 bits each take one instruction. The sequence preserves all bits, including the sign of zero and NaN payloads.

**AArch64 integer conversion (2026-12-13).** Default to the host’s JSCVT capability. Check that capability again before emitting `FJCVTZS` for ordinary runtime compilation or OSR. Object generation honors the requested target features. Without JSCVT, `F64ToI32` and both integer typed array store paths truncate to signed 64 bits only below magnitude 2⁶³. For magnitudes from 2⁶³ up to 2⁸⁴, divide by 2³², subtract the floor and multiply back to obtain the exact low 32 bits. Larger finite values, infinities and NaNs convert to zero. Preserve the resolved data address throughout, without calls or deoptimization.

**AArch64 floating-point arithmetic (2026-12-17).** For binary floating-point operations, use each operand’s assigned register in d8–d13 and write directly to the assigned result register. Load a spilled operand into d0 or d1, and store a spilled result from d0. The allocated floating-point registers are callee-saved.

**AArch64 remainder by a constant (2026-12-18).** For a positive integral constant divisor that fits in 32 unsigned bits, check the sign and exponent of the original dividend. Accept only positive zero and positive finite values below 2³². Truncate to an integer, divide unsigned, multiply the quotient by the divisor, convert that multiple to binary64 and subtract it from the original dividend. Truncation leaves the quotient unchanged because every quotient boundary is an integer. The multiple fits in 32 bits. A nonzero multiple lies between half the dividend and the dividend, so subtraction is exact. A zero multiple preserves the dividend, including subnormal values.

Check the range before overwriting either input, since the divisor scratch register can then hold the converted multiple. For negative zero, negative numbers, NaNs, infinities, out-of-range values and all other divisors, pass the original operand bits in x2 and x3 to the existing helper and move its result from x0. Set `IBEX_JIT_NO_ARM_MOD=1` to always use the helper.

- **Installation.** The first successful installation owns the VM's executable slabs and hotness policy for its lifetime. Repeated installations leave the engine and its entry points intact. On x86-64, failure to publish the shared stubs leaves the VM interpreting and permits a retry.
- **Live layout training on Unix x86-64 (2026-12-14).** Normal SSA entries with a forwarding constructor, local branch shortening, at least 8 KiB of hot code and a complete relocation plan can count basic-block entries during their first four invocations. When the selected record predicate still awaits its factory’s JIT entry at compilation, the method guard initially takes the fallback. Count forty invocations in that case to sample paths that open as the factory warms up. Keep this bound even if the factory never compiles. `IBEX_JIT_NO_DEFERRED_PROFILE=1` restores the four-invocation window. The entry points to a pinned ticket that owns its counters outside the guest heap. Its saturating increment preserves flags, registers and stack height. The next entry after sampling estimates edge frequencies from the counts, joins hot predecessor/successor pairs, then lays out the chains by execution density with the entry first. Encode both outcomes of each branch, shorten reachable local jumps, and relocate local calls, recovery entries and literals. Keep the aligned far and replay sections together. The original guest operations, safepoints and fuel charges travel with their blocks.
- For a layout with at least 64 blocks, index each 16-byte interval of the original hot code by its first containing block. Skip the index if it would need more than two four-byte entries per block. Advance to the exact block for a target or relocation. The final pass with unchanged branch widths already supplies the final offsets. Set `IBEX_JIT_NO_LAYOUT_INDEX=1` to use the original searches.
- If the first 16 entry counts include an adjacent equal pair, visit tied successors in destination order and stably sort the observed edges by descending weight. Sources already arrive in increasing order. This reproduces the original tie breaks. Keep the public entry first and append unvisited singleton blocks in original order after the positive-density groups. Set `IBEX_JIT_NO_WEIGHT_SORT=1` to use the original sorts.
- **Short alternative paths in the same layout.** Before shortening branches, scan normal entries with at least 4 KiB of hot code that fit the 512 KiB image limit. Follow direct hot branches to bound far labels. A candidate ends at a direct jump back to hot code within 48 bytes and before the next distinct far label. Copy each admitted path and its relative operands into the hot stream, with one jump around the copies to preserve fallthrough at the old end. Redirect the original hot branches to the copies. Other entries retain their original far targets and every side exit retains its destination. Decline more than 256 candidates, a prospective hot stream too small for layout, or a full image that would exceed the cap, including alignment and pending literals. Two bitsets mark far labels and direct hot-branch destinations by byte offset. Walk the far relocations in emission order, using the most recent label to bound each returning path. Retarget equivalent entry labels through their shared offset. The regular entry counters and layout planner choose the frequency order. `IBEX_JIT_NO_ALT_PATHS=1` restores the previous emission for comparison.
- At each training entry validate the guest frame, active module and table, function slot and current shape generation. A stale entry resumes the frame at bytecode PC 0 after the caller’s entry fuel charge. Publish the arranged image in fresh executable storage before changing the normal function slot, then refresh the active table pointer. If publication exhausts the code budget the current invocation and subsequent entries can use the existing counted body. Retain the counters with their executable slabs until native depth and active root frames both reach zero. The per-engine profile count, image size, block count and aggregate metadata budget bound retention. `IBEX_JIT_NO_PROFILE_LAYOUT=1` bypasses training. `IBEX_JIT_NO_PROFILE_ORDER=1` counts the same invocations and republishes the original bytes for controlled comparisons.
- **Training across a slab boundary (2026-12-17).** The Unix x86-64 regression fills the parent’s executable mapping while a child slot is empty. The first four ordinary samples keep the same entry and heap charge. The fifth call publishes a new image and charges exactly the size of the new mapping. After the child slot becomes callable, the published parent must see it without another reservation.
- **Guest allocation after compilation (2026-12-17).** For direct scalar transfers and terminal indexed reads on Unix x86-64, a shorter image can save an executable slab. With the same bytecode and heap limit, the largest final `ArrayBuffer` in the CLI regression grows by exactly the decrease in live JIT bytes. Check that length and the first rejected byte, preserving the result of the preceding computation, the function count and fuel. See LLP 0032.009 §57.3.
- **Module-owned JIT table (fixing multi-module `fn_id` aliasing & `RealmTemplate` reset):** `fn_id` is module-local, `modules_rt.rs:217` switches `vm->funcs` on `activate_module`, and `realm_template_reset.rs:174` truncates appended modules while copying `'static` `FuncExecMeta::aot_fn`.
  - Store JIT entry pointers per module in **`LoadedModule::jit_fns: Box<[Option<IbexJitFn>]>`** and bind `vm->jit_fns` inside `activate_module` alongside `vm->funcs`.
  - Cross-function calls inside compiled code load through `vm->jit_fns[callee_fn_id]` (or stay within the same compiled unit); no raw cross-slab direct-call address may bypass revocation.
  - `reset_from_template` clears `jit_fns` whenever `ShapeTable::generation` changes or modules are discarded.
- **Immutable RX pages & safe slab retirement:** Once an executable `hot`+`farcode` slab flips `RW → RX` (Linux batched `>= 64 KiB` `mprotect`; macOS `MAP_JIT` + `pthread_jit_write_protect_np`), **its machine code is never patched**. Invalidating a function writes `None` to `LoadedModule::jit_fns[fn_id]`. Retired slabs sit on `JitEngine::retired_slabs` and are `munmap`ped **strictly when `vm->jit_depth == 0` and `vm.roots.active_frames == 0`** (zero live native return addresses on the OS stack). The code budget (default `8 MiB`) and the VM auxiliary memory budget cover whole mappings, including shared stubs. The VM reserves the mapped size before allocation and releases it after unmapping. Retirement and realm-template reset preserve the charge while native frames can still reference the slab. Each publication occupies whole host protection pages. The allocator rounds the slab budget and each publication to that same page size. Runtime installation is limited to Linux and macOS.
- **Native entry placement on Linux x86-64 (2026-12-16).** Align the start of each JIT image of at least 64 bytes to the last 64-byte boundary that fits the complete image in its reserved pages. Different image sizes can use different instruction cache lines at entry. Shorter images keep the page boundary. Move code and literals together, return the actual entry, and protect the original whole page range. The page count, slab charges and retirement rules stay the same. `IBEX_JIT_NO_ENTRY_OFFSET=1` keeps every entry at the page boundary.

### 3.4 Epoch Split & Moving `Pic4` Prototype-Holder Soundness
- **Split `proto_mutation_epoch` from GC `proto_epoch`:** `vm.rs:951-970` bumps `proto_epoch` on every major GC (and minor GC with nursery PIC holders) because `PicEntry::aux_u32` stores untraced cage offsets.
  - Add `ShapeTable::proto_mutation_epoch: u32` (mirrored into `VmState`), bumped **strictly** on prototype/global structural mutations (never on GC), plus `ShapeTable::generation: u64` bumped on `rewind_to` / `sweep_dead_dict_shapes`.
  - Store `expected_proto_epoch` in a per-function data word (never baked globally across all slabs) so a mutation invalidates only functions that actually depend on a prototype assumption.
  - **No untraced moving prototype holders in code:** Own-slot `GetById`/`PutById` guards check `obj.shape_id == expected_shape` (immutable across GC for non-dict shapes). Prototype-chain lookups either check `vm->proto_epoch` against the live `Pic4` entry, walk `obj.proto` (`1–2` loads, GC-safe!), or load the holder from a GC-traced `VmRoots::jit_handles` slot. Never bake raw `HeapPtr32` cage offsets or `Shape::is_dict` IDs into compiled code.

### 3.5 Realistic Compilation Cap & Strict `0 B` Feature Gate
- **IR unit cap sized to measured hot functions:** Real hot functions exceed 512 IR nodes (`nextToken` is `3,762 B` `.ibc` / 67 regs; `Delaunator.update` `1,953 B`; `orient2dadapt` `1,353 B`; `validateSchema` `1,269 B`; `executeQuerySpec` `1,044 B`). Cap single compilation units at **`16 KiB` bytecode / `16,384` HIR nodes** (with synchronous compile time `< 2 ms` per unit and graceful fallback to `dispatch.c` above the cap).
- **Zero-overhead default/iOS gate:** All runtime JIT VM fields, hooks, and C branches are strictly behind **`#[cfg(feature = "jit")]` / `#ifdef IBEX_JIT`**, guaranteeing **literal `0 B` binary delta and `0` branch instructions** on iOS / Exact3 / default hardened builds.

The `ssa-abi` feature supplies the shared exit symbols and helper table to the SSA compiler, its static runtime and the JIT. An interpreter-only VM keeps the ABI pointer slot null so linking a shared library can discard compiled exits. A Rust embedder that explicitly prepares the SSA root stack also installs the table before any native entry. This preserves the layout of `VmState` and the compiled calling convention.

**Heap paging in the Linux x86-64 JIT CLI (2026-12-12).** On `ibex3 --jit`, request transparent huge pages for the full nursery reservation (normally 4 MiB) and the adjacent first 2 MiB of the initial old space before intrinsic allocation (LLP 0001 §3.2). Check the full page-aligned range against the mapping before issuing `MADV_HUGEPAGE`. The kernel may ignore the hint. Keep the existing heap layout, cap, protection flags and release policy. Smaller nurseries and hardened cages do not take this path.

For sustained old-space writes under the same opt-in, batch ordinary page faults with `MADV_POPULATE_WRITE` when the allocation cursor crosses a 128 KiB boundary beyond the first 2 MiB of a semispace. Require a full aligned batch inside the active mapping and at least that much remaining heap budget after the current allocation. Unsupported advice falls back to demand paging. A partial batch can make up to 128 KiB resident ahead of the cursor.

After 2 MiB of old-space allocation, each batch containing a 2 MiB page boundary can request `MADV_HUGEPAGE` for that page before populating the batch. The first 2 MiB remain demand paged. The earlier hint can make up to 2 MiB resident sooner on a medium promotion run. Set `IBEX_GC_NO_EARLY_HINT=1` to restore the previous 16 MiB delay. Align by virtual address because the cage base can be unaligned for large pages. Check that the entire page fits in both the active semispace and the cage and that the remaining budget covers the alignment gap and page. The kernel may ignore the request. Where granted, a single batch can also make a full 2 MiB page resident, and the hint can persist when the semispace is reused. Neither hint moves the allocation cursor, enlarges the heap or changes collection triggers.

**Feedback on promotion hints (2026-12-15).** In the Linux x86-64 JIT build, after successful batch population at an eligible large-page boundary, sample one byte in the final 4 KiB page using [mincore(2)](https://man7.org/linux/man-pages/man2/mincore.2.html). Its low bit is a snapshot of residency. It cannot prove the mapping uses a huge page or guarantee future residency. A resident tail lets the cage skip further populate requests for whole batches inside that extent. A batch that crosses into the next page still runs. Discard the cached end on page release.

When the tail is absent, skip the next 64 eligible large-page hints in this cage, retaining ordinary batch population. Count eligible boundaries across collections. This bounds requests during prolonged misses while allowing recovery. Unsupported population or sampling leaves ordinary behavior in place. The sample only changes optional kernel advice. Stores still fault in missing pages, and no heap accounting or collection decision consumes the sample. Set `IBEX_GC_NO_PAGE_BACKOFF=1` to disable both changes.

**Initial page choice on fragmented Linux hosts (2026-12-15).** Before requesting large pages, the x86-64 JIT CLI reads up to 4 KiB from `/proc/buddyinfo`. Add the free 2 MiB extents in the Normal zones, counting each order-9 block once and larger blocks by their capacity. Stop counting at three, enough for the initial 4 MiB nursery and 2 MiB of promotions. This is a startup estimate. It cannot guarantee that the kernel can supply a large page to this process.

If the host has fewer than three such extents, omit huge-page hints for this cage to avoid synchronous memory compaction. Still batch ordinary old-space faults after VM creation under the same geometry and budget checks. An unavailable or inconclusive sample leaves the original advice and residency feedback in place. `IBEX_GC_NO_PAGE_BACKOFF=1` bypasses both forms of feedback. `IBEX_JIT_NO_HUGE_PAGES=1` bypasses the sample and both kinds of advice. No guest or library call opens this file. The allocation limits, collection triggers and snapshot layout stay the same.

**Batching the first nursery faults (2026-12-16).** When the Linux x86-64 JIT CLI detects fragmentation, also batch ordinary pages in the initial 4 MiB nursery. Require an ordinary cage, a heap cap of at least 16 MiB and stress collection disabled. After the first 128 KiB of allocation, use the cursor synchronized on entry to a Rust slow path. Start at the next page boundary and ask Linux to populate up to 512 KiB. Count the gap to the first page against the remaining heap budget. A short run can make up to 512 KiB resident early.

Wait until allocation reaches the previous end before requesting more. Stop at the initial nursery limit, on insufficient space or if the kernel declines. Record the requested end in the nursery high-water mark to cover partial success when releasing retired pages. Keep the allocation cursor, charges and collection limits unchanged. Set `IBEX_GC_NO_NURSERY_PREFAULT=1` to skip this advice.

**Overlapping ordinary page faults (2026-12-15).** Only when the initial choice suppresses huge-page hints, allow one helper thread per cage after the first 32 MiB of allocation in a semispace. Require at least two available CPUs. Use synchronous batches until eligible, if thread creation fails or when `IBEX_GC_NO_PAGE_WORKER=1` is set.

At an existing batch boundary, submit a 1 MiB request for `MADV_POPULATE_WRITE` without waiting. Bound each full request by the mapping, the active semispace and the remaining heap budget including the gap to the requested range. Allow one queued request and at most 2 MiB of advance from the batch boundary. This can make pages resident earlier and increase total CPU time. A full queue leaves the previous frontier unchanged. Resume synchronous batches if the allocator catches up and cannot submit the next request.

The helper receives only addresses and issues advice that preserves memory contents. Ordinary stores can fault at any time. The allocator never waits for a residency result or advances its cursor on the strength of a request. Close the queue and join the helper before unmapping the cage or discarding a retired old space. Include the requested tail in the discard only for the matching semispace.

**Page population during compaction (2026-12-16).** At a major collection, join the source helper before flipping spaces. Save the end of its requested range separately from the allocation cursor. Release those source pages only after successful evacuation. A matching source helper establishes sustained allocation, so the destination can start a fresh helper at the first eligible batch after 2 MiB. This overlaps page faults with copying live cells. The destination keeps its own queue and bounds. If a space had no helper, the next space again needs 32 MiB. The earlier start can increase CPU time and resident memory within the same two-chunk limit.

Library users retain ordinary paging by default. In Linux x86-64 builds with the `jit` feature, set `VmConfig::prefer_huge_pages` at VM creation to opt in. In the CLI, set `IBEX_JIT_NO_HUGE_PAGES=1` to disable the hint. The first write to a large page may make a full 2 MiB resident even in a short program. LLP 0032 §§8.32 and 8.34 report process time, resident memory and the system policy for the measurements.

**Nursery growth after repeated promotion (2026-12-15).** On Linux x86-64, a fresh ordinary JIT CLI heap can reserve 32 MiB for the nursery while initially using 4 MiB. Require the widened nursery to fit within one eighth of the heap cap (at least 256 MiB total) and another 28 MiB of address space within the 32-bit cage. Reserve this space independently of the 640 MiB old-generation collection threshold. A library restoring an older snapshot made with growth requested at a cap from 256 through 640 MiB must select the original unreserved geometry by disabling growth. Move the starting offsets of both old spaces together at construction. Keep their sizes and the heap byte cap. The extra virtual reservation is demand paged. Inline write barriers classify live pointers over the full reservation. Bump allocation uses the current end clamped to available charged bytes. No live old pointer can refer to the unused gap. Keep the large-cell cutoff at a quarter of the initial nursery, including numeric array repacking.

At the end of a successful minor collection, record whether the nursery was at least three quarters full and more than a quarter but less than three quarters of its used bytes were promoted. Two consecutive qualifying collections open the remaining reservation. Exclude stress and heaps that have made optional direct old reservations since the last reset. Very low survival makes the scan cheap. Near-total survival favors small pauses and early pretenuring. Between those extremes, delaying a collection can allow many temporary records to die before evacuation.

On a successful major collection, release pages using the full previous high-water mark, restore the original end and discard the samples. A snapshot or template restore also resets growth history. The old-space target still applies at an allocation slow path, which can occur later with the wider nursery. A full scan can pause longer and a short program can retain more pages. Collection timing and weak-reference lifetimes can change.

Set `IBEX_GC_NO_NURSERY_GROWTH=1` to omit the reservation and keep the previous CLI geometry. The CLI keeps that geometry on snapshot save and load regardless of tier. Library users opt in with `VmConfig::grow_nursery` and must match the layout on restore. Prevalidation uses the same offsets as construction (LLP 0028.003 §2.1). Hardened cages, small heaps and layouts too close to the offset limit keep the original geometry.

**Old-space growth on large heaps (2026-12-13).** On Linux x86-64 the JIT CLI separately enables a collection target for ordinary heaps with semispaces over 640 MiB. At an existing nursery allocation slow path, choose a major collection when the active old space has reached the larger of 640 MiB and twice the old bytes retained after the last major. Require successful optional old-space reservations (`try_alloc_old`) since target installation to account for at least half the target. Exclude ordinary nursery promotions and large mandatory allocations from that count. This avoids copying a large retained heap solely because its objects survived nursery collection. Derive the target from current occupancy on initial installation, after a successful major and on snapshot or template restore. A larger live set can grow to the normal heap limit. Page advice, system clocks and machine load do not select the collector.

Keep noncollecting reservations, explicit minor collections, stress behavior and heap accounting unchanged. Large reservations can pass the target before the next nursery collection. Earlier collection may change object addresses, collection counts and cache invalidation timing. Use the same major collection and cache reconciliation as at the hard limit (LLP 0007.024 §2.1). Set `IBEX_GC_NO_OLD_GROWTH=1` to disable this policy in the CLI. Embedders retain the previous policy unless they enable the `ibex-heap/jit` feature and call `Heap::enable_old_growth_gc`. See LLP 0032 §8.247 for fixed work, page pressure and threshold selection.

---

## 4. Compiler Structure (`crates/ibex-ssa`, ≤ 1,500 Lines/File)

```
crates/ibex-ssa/src/
  lib.rs              # CompileUnit, FeedbackSnapshot, CompileConfig, pass pipeline
  abi.rs              # VmState/CallFrame/cell layout constants (locked by c_abi_parity)
  hir.rs              # Flat CFG + block-parameter SSA HIR + 16B Type + AbstractHeap Effect
  build.rs            # .ibc + FeedbackSnapshot -> HIR (Braun SSA + leaf inlining)
  rules.rs            # Declarative rewrite rules (NaN-box cancel, const fold, i32 narrow)
  prove.rs            # Go-style dominator-tree factsTable + Poset (tag/shape/bounds elim)
  opt.rs              # GVN, load/store fwd, effect-guided LICM (hoisted string/array/PIC guards)
  sink.rs             # Phase 1B-2: LuaJIT-style allocation sinking & nursery bump folding
  lir.rs              # Low-level IR + forward regalloc + parcopy + jit_root_stack spill slots
  check.rs            # Post-RA symbolic verifier (SSA flow, GC root safety, deopt coverage)
  deopt.rs            # Compact varint deopt descriptors + farcode materializer
  arch/
    mod.rs            # Assembler trait, Label, Reloc, hot + farcode buffers
    x86_64.rs         # Direct x86-64 encoder (~1.2–1.4k LOC) — Step 1
    aarch64.rs        # Direct ARM64 encoder (~1.0–1.3k LOC) — Phase 2
  driver_obj.rs       # Arm A: minimal ELF64 / Mach-O .o writer (~400 LOC, zero Clang)
  driver_jit.rs       # Arm B: #[cfg(feature = "jit")] W^X slab manager & hotness policy
```

**Narrow hot-core boundary:** Inline in HIR→LIR only the ~15 measured hot operations (NaN-boxed & unboxed `f64`/`i32` arithmetic/bitwise/compare/branch, `Pic4` own-slot `GetById`/`PutById`, hoisted `String` `.length`/`charCodeAt`/inline byte load, hoisted `PackedDouble`/`PackedValues`/`TypedArray` `GetByVal`/`PutByVal`, `Math.imul`/`Math.floor`/unary `Math.*`, nursery bump `NewObjectWithBuffer`/`NewArray`/`NewClosure`, direct/leaf calls). Cold operations (`MegaGet`, `Proxy`, `RegExp`, `Date`, `BigInt`, `ForIn`, polymorphic misses) call existing `dispatch_aot_helpers.c` / `slow.rs` through `vm->jit_helpers[id]` in `farcode`.

---

## 5. Verification Along the Way (Honest TCB + Continuous Formal/Symbolic Checks)

On macOS ARM64, [the comparison test](../crates/ibex-ssa/src/arch/aarch64/type_test.rs) checks all six numeric relations against zero. Both signed zeros compare equal. Only inequality holds for NaN. The JIT and interpreter must agree on every result, fuel pause and final charge. The unbounded run also checks that the function compiled. See [the December 20 trials](../bench/js-engines-m6.md#numeric-branches-and-avx2-record-copies).

- **Honest `TCB.md` boundary:** Emitted native code (both Arm A `.o` and Arm B `--features jit`) is explicitly **OUTSIDE** `TCB.md`'s formally verified `T1b`/`T3` boundary (matching `ibex-aot` at `TCB.md:16`). Default verified & `ibex-agent` hardened profiles compile with `--features jit` off (`0 B` linked).
- **Zero 6th blocking check:** `rules/RULES.md`'s 5 blocking checks (`build`, `test`, `lint`, `caps`, `ref-check`) remain untouched; formal proofs run asynchronously via `./scripts/verify-proofs.sh`.
- **Built-in at every stage:**
  1. **Step 1 / Stage A:** Compile-time `c_abi_parity.rs` layout locks (`VmState`, `CallFrame`, `CellHeader`, `jit_root_stack`, `jit_helpers`); always-on debug/CI **post-RA symbolic verifier (`check.rs`)** checking SSA flow, zero unrooted `HeapPtr32`/derived pointers across GC safepoints, full deopt register coverage, and `hot`/`farcode` branch bounds; **`-d=clobberdead`** dead-root poisoning; `IBEX_GC_STRESS=1`; `--step-fuel` exact parity; **`JIT-Picking`** differential fuzzer vs. `dispatch.c` + `CoreIsa.lean`.
  2. **Stage `1B-1`:** **Z3 (`QF_FPBV`/`QF_BV`)** + **Lean 4.34.1** (`formal/IbexFormal/JitOpt.lean`, `0 sorry`, standard axioms) proving every declarative NaN-box/`i32`/algebraic rewrite rule in `rules.rs` and every `Type`/`IntRange`/`AbstractHeap` lattice transfer function in `prove.rs`/`opt.rs` as each pass lands; Go-style `IBEX_SSA_HASH` auto-bisector and post-pass `check_hir()`.
  3. **Stage `1B-2` & Async Meta-Theory:** `sink.rs` escape/materialization invariants checked by `check.rs` + `IBEX_GC_STRESS=1`; Lean 4 extensions to `Gc.lean` (`jit_root_stack` Cheney reachability) and `ShapePic.lean` (`proto_mutation_epoch` deopt soundness) developed asynchronously without blocking implementation milestones.

---

## 6. Execution Plan & Decision Gates

### Step 0 — Zero-JIT iOS-Friendly Wins & Committed Attribution (Landed on `feat/llp-0029-ssa-jit`)
- Inline `Math.imul` fast path across `dispatch.c`, `dispatch_shared.inc.c`, `dispatch_fast_inline.h`, `ibex-aot/emit_call.rs` (`mixHash_25k` `20 → 16 ms`, `S2a` `74 → 65 ms`).
- Pure-C `new Promise(executor)` trampoline (`ibex_try_construct_promise_fast` in `dispatch_fast_w21.c`) + pure-C pending-Promise adoption in `ibex_try_bound_promise_resolve_fast` (`async-sse-pipeline` `slow_construct` `18,334 → 2`, `Promise [native]` `25% → 0.1%`, `23 → 20 ms`).
- Committed reproducible attribution suite at `bench/attribution.mjs`.

### Step 1 — Dual-Driver Narrow Vertical Slice & Empirical Fork Decision (`x86_64`)
- Implement the prerequisite VM hooks (`proto_mutation_epoch`, `jit_root_stack`, `ibex_jit_deopt_to_interp`, `LoadedModule::jit_fns` behind `#[cfg(feature = "jit")]`).
- Build the narrow `crates/ibex-ssa` vertical slice supporting the hot opcode core (cleanly refusing unsupported opcodes back to `dispatch.c`), with `check.rs`, `-d=clobberdead`, `IBEX_GC_STRESS=1`, `--step-fuel`, and **both** Arm A (`driver_obj.rs` ELF `.o` + `.pgo`) and Arm B (`driver_jit.rs` Linux `mprotect` W^X).
- **Decision Gate:** Interleaved A/B benchmark (`N >= 5`) on `mixHash`, `highlightCodeLine`, `j4-schema`, `spatial-delaunay-rbush`, and `css-linter-postcss` comparing `dispatch.c`, `ibex-aot`, **Arm A (`.o` + PGO)**, **Arm B (Runtime JIT)**, and **Bun 1.4.5** on cold wall time, warm exec, compile time, RSS, and binary size. Use that data to ratify the final scope amendment to `rules/NOT-DOING.md` (and `rules/RULES.md` only if Arm B proves material real-app value over Arm A).

### Phase 1B-1 — Core Speculative SSA Passes + Z3/Lean Proofs (`x86_64`)
- Full `.ibc` lowering (hot core inline + cold ops via `farcode`), `rules.rs`, `prove.rs`, `opt.rs` (unboxing, guard hoisting, GVN), and leaf/intrinsic inlining, with Z3/Lean 4 proofs for `rules.rs` + `prove.rs`.
- **Gate:** 100% conformance (`73/73`), `test262-core` (`107/107`), `real-libs` (`5/5`), 10/10 real apps exact output parity, `IBEX_GC_STRESS=1`, `-d=clobberdead`, `--step-fuel`, `JIT-Picking` (`0` divergences), binary delta `<= 700 KiB`, and real-app speedup targets (`spatial-delaunay-rbush <= 25 ms`, `css-linter-postcss <= 25 ms`, `search-etl-minisearch <= 48 ms`, `S2a-CPU <= 30 ms`, `mixHash_25k <= 5 ms`).

### Phase 1B-2 — Allocation Sinking (`sink.rs`)
- LuaJIT-style allocation sinking & nursery bump folding targeting `j4-schema <= 2.0 ms` and non-escaping object/string temps in `S2a` and real apps, plus full 10-app total `<= 360 ms` (vs. `683 ms` interp / `291 ms` Bun).

### Phase 2 — `aarch64` Backend (`arch/aarch64.rs` + Mach-O `.o` / Apple Silicon `MAP_JIT`)
- Port the isolated `~1.48k LOC` ARM64 encoder reusing 100% of `hir`/`opt`/`lir`/`check`/proofs, validate on `darwin/arm64` against `LLP 0024`/`0026` scorecards, and evaluate retiring `crates/ibex-aot`'s JS C11 transpiler (retaining `.ibx.ts` Clang leaves).

---

## 7. Measured Implementation Results (`feat/llp-0029-ssa-jit`, 2026-12-11)

Measured on Linux `x86_64` (AMD EPYC 9454, paired interleaved medians `N = 5`, `Bun 1.4.5`):

### 7.1 Binary Size & Zero-Cost Default Gating
- Default stripped `ibex3` (`--features jit` OFF): **`3,503,040 B`** (**0** JIT symbols linked)
- Opt-in JIT stripped `ibex3` (`--features jit` ON, after Wave 3): **`4,159,848 B`** (**`+641.4 KiB`** delta — down `-39.7 KiB` from Wave 2 by specializing `compile_function_host_detailed` to host-arch codegen and deduplicating `pack_sv_stub` / `direct_call_stub`, strictly under the `<= 700 KiB` RFC cap)

### 7.2 Arm A Compile Latency (`ibex3c --aot=ssa` vs. Clang `ibex3c --aot`)
| Workload | Arm A (`--aot=ssa`, zero-Clang `.o` + link) | Clang AOT (`--aot -O3`) | Compile Speedup |
|---|---:|---:|---:|
| `arithLoop` | **140 ms** | 741 ms | **5.3× faster** |
| `mixHash` | **140 ms** | 986 ms | **7.0× faster** |
| `S2a-split` | **145 ms** | 15,687 ms | **108.0× faster** |
| `spatial-delaunay-rbush` | **169 ms** | ~25,400 ms | **~150× faster** |

### 7.3 Execution Speed (Arm A vs. Arm B Wave 3 vs. `dispatch.c` vs. Clang AOT vs. Bun 1.4.5)
| Workload | `ibex3` interp | Arm A (`--aot=ssa`) | Arm B (`--jit` Wave 3) | Clang AOT | **Bun 1.4.5** | Peak SSA Speedup vs. Interp |
|---|---:|---:|---:|---:|---:|---:|
| `mixHash` inline 43B (25k) | 31 ms | — | **3 ms** | — | 3 ms | **10.3×** *(matches Bun!)* |
| `mixHash` external 80B (25k) | 56 ms | 57 ms *(no live PIC)* | **6 ms** | 48 ms | 4 ms | **9.3×** *(8× faster than Clang AOT!)* |
| `arithLoop` warm (2M iters) | 15 ms | **7 ms** | **6 ms** | 2 ms | 3 ms | **2.5×** |
| `S2a-split` `asmMs` | 35 ms | 34 ms | **21 ms** | 34 ms | 10 ms | **1.67×** *(beats Clang AOT!)* |
| `S2a-split` `mdMs` | 30 ms | — | **28 ms** | 29 ms | 9 ms | **1.07×** *(beats Clang AOT via `StringSlice`!)* |
| `S2a-split` `hlMs` | 44 ms | 44 ms | **29 ms** | 30 ms | 11 ms | **1.52×** *(beats Clang AOT!)* |
| `S2a-split` `asm + md` | 65 ms | 65 ms | **49 ms** | 63 ms | 19 ms | **1.33×** *(beats Clang AOT by 14 ms!)* |
| `spatial-delaunay-rbush` | 68 ms | **59 ms** | **46 ms** | 50 ms | 18 ms | **1.48×** *(beats Clang AOT!)* |
| `protocols-msgpack-xml-csv` | 85 ms | — | **82 ms** | — | — | **1.04×** |
| `css-linter-postcss` | 49 ms | — | **49 ms** | 56 ms *(regressed)* | 21 ms | **1.00×** *(beats Clang AOT by 7 ms!)* |
| `j4-schema` | 9 ms | — | **8 ms** | — | 4 ms | **1.13×** *(beats interp via inline `by_val`!)* |
| **10 real apps total** | **684 ms** | — | **671 ms** *(10/10 exact parity)* | — | 291 ms | **-13 ms net win** *(vs. `+40 ms` pre-Wave 2)* |

**Wave 2 & Wave 3 engineering highlights (landed on `feat/llp-0029-ssa-jit`):**
- **Inline polymorphic `Pic4` & TypedArray EPT fix (`x86_64_mem.rs`, `x86_64_call.rs`):** Fixed TypedArray EPT generation check (`EPT_GEN_SHIFT=23`, `<< 16`) and `Uint8Array` kind/store (`kind=0`), inlined `Pic4` probes (`PIC_OWN_INLINE`, `PIC_OWN_OVERFLOW`, `PIC_PROTO_INLINE`, `PIC_PROTO_OVERFLOW`, plus synthetic shapes for `String`, `Array`, and `Set` in `CallProp`), and inlined 2-way string-key `by_val_get`/`by_val_put` (`PIC_OWN_INLINE` + in-place `PIC_ADD_INLINE` nursery shape transitions) so `j4-schema` beats `dispatch.c` (`9 -> 8 ms`) and `spatial-delaunay-rbush` drops to `46 ms` (beating Clang AOT's `50 ms`!).
- **Zero-copy `CELL_STRING_SLICE` in `GuardInlineAsciiStr` + `InlineStrCharCode` (`x86_64.rs`):** Eliminated 16,000 slice deopts in `S2a-split` `mdMs` (`30 -> 28 ms`, `asm + md` `65 -> 49 ms`, beating Clang AOT's `63 ms` by `14 ms`!) and real-app `.slice()`/`.substring()` paths.
- **Shared per-function compact stubs & host-arch JIT gating (`x86_64_mem.rs`, `x86_64_call.rs`, `lib.rs`):** Extracted shared `unpack_sv_stub`, `pack_sv_stub`, `get_by_val_stub`, `put_by_val_stub`, and `direct_call_stub` (shrinking `highlightCodeLine` hot code `44 KB -> 32 KB` and Delaunator `_legalize` `27 KB -> 14 KB`), and added `compile_function_host_detailed` so `ibex3 --features jit` omits cross-arch codegen (`+681.1 -> +641.4 KiB`).
- **Direct JIT-to-JIT calls (`argc <= 8`, `num_regs <= 32`) + JIT-callee hotness (`dispatch_aot_helpers.c`):** Added JIT hotness decrement/compile inside `aot_compact_call_finish` (fixing callee starvation where `vBool`/`_link` called from compiled callers never reached threshold!), exact caller register flushing on `STATUS_BUDGET` pause/resume for bit-exact `--step-fuel` parity, and `TryAddStrFast` string concat.
- **Speculative pure-leaf inlining (`build_inline.rs`) + SSA opts (`rules.rs`, `prove.rs`, `sink.rs`, `build_cfg.rs`):** Captures same-module upvalue closures in `FeedbackSnapshot::capture_live` and inlines pure straight-line leaves (e.g., Delaunator's 8-arg `inCircle`) with post-body `GuardClosureFn` identity + entry-fuel checks; added `TaggedStrictEq/Neq(BoxF64, BoxF64) -> I32Cmp/F64Cmp` (fixing x86-64 `F64Cmp::Eq/Neq` EFLAGS clobber via `setcc_raw`), `TaggedAdd(BoxF64, BoxF64) -> BoxF64(F64Bin)`, `F64Bin`/`I32Bin`/`BoxF64`/`GuardNativeFn` GVN, `VirtualObj` slot-store replay via `SlowPutOwnSlot`, inline `StoreCell`, and O(N) bytecode pre-filter (`build_cfg.rs`).

### 7.4 Verification Summary (All Green on `feat/llp-0029-ssa-jit`)
- **Lean 4 (`formal/IbexFormal/JitOpt.lean` + `CheckAxioms.lean`):** **58/58** audited theorems (**+16** new JIT optimization/root-stack/`proto_mutation_epoch` theorems), **0 `sorry`**, **0 unexpected axioms** (`proof_audit.py lean` = `58 0 0`).
- **Z3 (`formal/z3/jit_rules.smt2`):** 8 `QF_FPBV`/`QF_BV` obligations authored for CI/Z3 hosts.
- **ARM64 validation:** Both ELF64 `aarch64` and Apple Silicon Mach-O `aarch64` `.o` emitted with `FJCVTZS`; `aarch64-linux-gnu-objdump -d -r` validates **0 `.inst` / 0 undefined** instructions.
- **Runtime & differential suites:**
  - `tests/conformance.mjs`: **73/73** pass (both interp and `--jit --jit-threshold 2`)
  - `tests/test262-core.mjs`: **107/107** pass (`--jit --jit-threshold 2`)
  - `tests/real-libs.mjs`: **5/5** pass (`--jit --jit-threshold 2`)
  - All **10/10** real apps exact checksum/output parity under `--jit`
  - `crates/ibex-ssa/tests/ssa_e2e.rs`: **6/6** pass (E2E, 30-case differential fuzz matrix, Wave 2/3 tests covering `VirtualObj` post-store deopt replay, 8-arg direct JIT calls + `Uint8Array` writes, speculative `inCircle` leaf inlining + wrong-callee/non-num deopts, `F64Cmp::Eq/Neq` NaN/`-0.0`, `CELL_STRING_SLICE` inline/external/2-byte deopt, string-key `by_val_get`/`by_val_put` with nursery shape transitions, `--step-fuel={7,11}` bit-identical pause/resume, `IBEX_GC_STRESS=1`, `-d=clobberdead`, and `jit_depth == 0` slab retirement)
  - `crates/ibex-vm`: `84/84` lib tests (default + `--features jit`), `c_abi_parity` (`2/2`), `lean_differential` (`4/4`), `llp0015_hardening` (`10/10`), `realm_template_differential` (`10/10`), `snapshot_regression` (`10/10`), `cargo clippy -p ibex-ssa -p ibex-vm -p ibex-cli --all-targets -- -D warnings` (0 warnings in both default and `--features jit`).
  - `node scripts/caps.mjs` (all 861 source files `<= 1,500` lines), `./ref-check` (0 errors), `node scripts/issue.mjs check` (passed).

### 7.5 Empirical Fork Readout (Arm A vs. Arm B)
1. **Why Arm B (live-PIC runtime JIT) crushed Clang AOT & Arm A on `mixHash` (`3–6 ms` vs. `48–57 ms`, `9.3×–10.3×`), `S2a-split` (`asmMs 21 ms`, `hlMs 29 ms` vs. `34/30 ms`), and `spatial-delaunay-rbush` (`47 ms` vs. `50 ms` Clang AOT / `59 ms` Arm A):** Live `Pic4` specialization + loop-invariant guard hoisting + shared compact fast-path stubs + speculative leaf inlining eliminates dynamic property/string/call overhead without requiring an offline `.pgo` training pass.
2. **Why Arm A (`--aot=ssa`) is an immediate win for iOS & build-time AOT:** `108×–150×` faster compilation than Clang (`145–169 ms` vs. `15.7–25.4 s`), zero W^X, zero warmup (`delaunay` `59 ms` vs. `68 ms` interp; `arithLoop` `7 ms` immediately on call 1), and legal on iOS (`MachOAarch64` `.o`).
3. **Next high-leverage wave (Wave 3) to target the remaining real-app gap (`css-linter-postcss`, `prettier`, `j4-schema`, `search-etl-minisearch`):** Inline string-key `GetByVal`/`PutByVal` (`mega_get`/shape-table fast path for `j4-schema`), multi-block CFG inlining for small closure validators/methods (`vNum`/`vStr`/`vBool`, `_link`) to unlock `VirtualObj` sinking across call boundaries, and `aarch64` parity for Wave 2 `x86_64` fast paths on Apple Silicon hardware.
