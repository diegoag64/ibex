# Panel Brainstorm — LLP 0030 (Pass 1, Blind)

- **Seat:** Seat 1 (wt 1) — Neon (`research` read-only subagent, gemini-4-neon)
- **Date:** 2026-12-11
- **Target:** `llp/0030-closing-jit-boundary-and-real-app-gap.research.md`
- **Verbatim output:**

---

# Seat 1 (Neon) — Directional Brainstorm on LLP 0030 (`564 ms → <300 ms`)

I read `LLP 0030`, `rules/RULES.md`, `rules/NOT-DOING.md`, and audited the live JIT + VM implementation (`crates/ibex-ssa/src/{lib,build,build_cfg,build_inline,build_inline_cfg,prove,prove_loops,rules,lir,snapshot,driver_jit}.rs`, `arch/{x86_64,x86_64_call,x86_64_mem,x86_64_stubs,x86_64_alloc,x86_64_dv}.rs`, and `crates/ibex-vm/src/{dispatch.c,dispatch_call.inc.c,dispatch_obj.inc.c,dispatch_shared.inc.c,dispatch_aot_helpers.c,dispatch_fast_w21.c,dispatch_fast_w25.c,dispatch_coll.c,dispatch_fast_extra.c,aot_rt.rs,jit_rt.rs,vm_config.rs,vm_exec.rs}`).

---

## 1. Candid Diagnosis: What Is *Actually* Blocking the 265 ms Gap

`LLP 0030` gets the scoreboard and symptoms right, **but its root-cause framing misses four deeper structural bugs in the current JIT design** that explain why 7 of 10 apps gain 0 ms and why even *0-deopt, warmed* JIT code loses to `dispatch.c` on real JS apps:

### Challenge #1: The problem is NOT just `JIT → INT` (40 ns) — your **JIT codegen for non-numeric JS is structurally slower than `dispatch.c`**
Look at `LLP 0030` §4:
- `doDecodeSync` (`#186`, 0 deopts, steady-state warmed!) **regresses `82 → 86 ms`**.
- `nextToken` (`#269`, 0 deopts, steady-state warmed) only improves `44 → 39 ms` (`1.13×`), whereas Bun runs PostCSS at `20 ms`.
- Even `driverJitInline` (`bench_call_4way.js`) runs at `18 ns/iter` vs Bun `2 ns/iter`.

Why? Inspecting `crates/ibex-ssa/src/arch/x86_64*.rs` and `lir.rs` exposes **five self-inflicted hot-path penalties** inside compiled code itself:
1. **`JIT → JIT` isn't actually fast (26 ns vs Bun's 2 ns)** because `emit_direct_call_shared_stub` (`x86_64_call.rs:88-277`) runs **~70 instructions per call**:
   - Saves/restores ALL 4 allocatable caller-saved GPRs + **all `used_fp_mask` XMMs** (`emit_save_alloc_caller_gprs`, `x86_64.rs:468`) — even if 0 XMMs are live across the call!
   - Executes a **scalar copy loop** for `args[0..argc]` AND a **scalar loop** filling `nr[argc..fregs]` with `ETAG_UNDEFINED` (`x86_64_call.rs:182-211`) — for every single call, even when `fregs == 3` or callee is a JIT function that reads only `EntryReg(0..argc)` and NEVER touches `fp->regs[argc..nregs]` unless it deopts!
   - Populates ALL 64 bytes of `CallFrame` (`saved_ip`, `saved_regs`, `saved_ics`, `regs`, `closure`, `this_val`, `fn_id`, `fregs|dst`, `argc`, `mod_id`) in memory, reloads `R_CAGE`, and invalidates the TA cache.
   - Callee prologue (`x86_64.rs:228-285`) pushes **6 callee-saved GPRs**, `sub rsp, >=224` (even when `uses_ta_cache == false`, `raw_bytes = 216` unconditionally reserves 96 bytes for the TA cache + 80 bytes for 8 call args!), computes `fm = &vm->funcs[fn_id]`, checks `jit_root_sp + nroots <= jit_root_end`, and **zero-fills `nroots` root slots one by one**, then reloads `EntryReg`s from `[fp->regs + r*8]`.
   - Compare with `dispatch.c`: `TRY_CALL_CLOSURE` does NO prologue, NO 6 callee-saved pushes, NO `jit_root_sp` init, NO `emit_save_alloc_caller_gprs`, and NO `R_CAGE` reload.
2. **GC-safe register allocation starves GPRs in call/object code (`lir.rs:511-526`)**:
   - Look at `lir.rs:511`: **ANY `Repr::Tagged` value with `may_be_gc_ptr()` that crosses ANY `Effect::MAY_GC` op is unconditionally forced into `Loc::RootSlot(s)` (memory!)** — never a register!
   - In Prettier / GraphQL / React SSR / MsgPack, almost *every* variable is a JS object/string (`may_be_gc_ptr() == true`) and almost *every* block contains a `Call`, `GetById`, `AllocObjBuf`, or `ArrayPush` (`MAY_GC`).
   - Result: in non-numeric JS, **the JIT uses ZERO hardware GPRs for JS variables!** Every single instruction does `mov rax, [r15 + slot*8]` → operation → `mov [r15 + slot*8], rax`, which is literally the same memory traffic as `dispatch.c`'s `regs[r]` — except with **extra `call_rel` stub indirections, prologue/epilogue tax, and massive code bloat**!
3. **Every non-specialized `GetById`/`PutById`/`CallProp`/`GetByVal`/`PutByVal` bounces through shared stubs that ALSO lack `mega_get` / `mega_put` and `PIC_ADD_INLINE` (`x86_64_dv.rs:841`, `x86_64_stubs.rs:1257`)**:
   - Look at `emit_get_by_id_shared_stub` (`x86_64_dv.rs:877-890`): if a `Pic4` is full (megamorphic `.type` on Prettier's 30+ AST node shapes — `pic_full = 630`!), it misses the 4-entry scan and falls straight into `farcode` → `emit_save_alloc_caller_gprs()` → C `CompactGetById`! Whereas `dispatch.c` (`dispatch_shared.inc.c:350`) probes `vm->mega_get` inline.
   - Look at `emit_put_by_id_shared_stub` (`x86_64_stubs.rs:1328-1352`): it does **NOT handle `PIC_ADD_INLINE`** (adding properties to fresh objects in constructors / AST builders!), nor `mega_put`, so every property addition hits `farcode` → `emit_save_alloc_caller_gprs()` → `CompactPutById`!
   - Look at `emit_get_by_id_shared_stub` (`x86_64_dv.rs:1056`): EVERY hit — even an own inline SMI or object slot — executes `call_rel(unpack_sv_stub)` (nested call inside a stub, `unpack_sv_stub` lives in `Section::Far`!).
   - Look at `emit_get_by_id` (`x86_64_mem.rs:947-1005`): EVERY single `GetById` site in a function duplicates **~200 bytes of `farcode`** (`CompactGetById` call + `SlowGetById` call + TWO full `emit_save_alloc_caller_gprs` / `restore` sequences!). Multiply by 347 property accesses in `renderElement` = **~70 KiB of duplicated `farcode` just for `GetById`!**
4. **Why `renderElement` takes 42.7 ms and emits 560 KiB (`490 KiB` farcode) — two specific O(N²)/explosion bugs in `crates/ibex-ssa`**:
   - **Bug A (Per-PC Deopt Stubs + Per-Call Budget-Spill Duplication)**: Look at `emit_all_deopt_stubs` (`x86_64_stubs.rs:895-978`) AND `emit_call_fast_or_slow` (`x86_64_call.rs:622-631`). In `renderElement` (`1,221` insts, `~300+` deopt states, `~30` live regs each):
     - Each `DeoptState` emits its own `farcode` stub materializing ~30 registers (`~10-20 B` each = `~450 B/stub` × `400` stubs = `~180 KiB`).
     - **AND** EVERY `Call` / `CallProp` / `Construct` site *separately* emits a second inline copy of that entire `reg_map` spill loop for `STATUS_BUDGET` (`x86_64_call.rs:623-631`, `96 calls × ~450 B = ~45 KiB`)!
     - **AND** every `GetById`/`PutById`/`CallProp`/`Call` emits its own 150–300B `farcode` slow-path wrapper (`~200 KiB`)!
     - **AND** look at `x86_64.rs:170`: `alloc_deopt_stub` does a **linear `Vec::iter().find(...)` scan**, AND `emit_block` (`x86_64.rs:542`, `x86_64_stubs.rs:1068-1109`) calls `is_val_only_used_in_term` which scans **ALL `hir.insts`, ALL `hir.deopts`, and ALL `hir.blocks` FOR EVERY BLOCK**, AND `rules.rs:873-921`, `rules.rs:1068-1170`, `prove_loops.rs:218`, `lir.rs:152-186` (`HashSet<ValId>` cloned & rebuilt every iteration!) are **`O(I²)` / `O(B * V)` with massive `HashSet` heap churn**! On `renderElement` (~3,500 HIR insts, ~400 blocks, ~400 deopts), those quadratic loops + `HashSet` allocations eat **35+ ms of CPU** before codegen even finishes!
   - **Bug B (`vm_config.rs:425`) — Silent GC scalability bomb!** Look at `vm_config.rs:425`:
     ```rust
     for slot in self.jit_root_stack.iter_mut() {
         v.visit_value(slot);
     }
     ```
     **Every single minor GC scans ALL `8,192` slots (64 KiB) of `jit_root_stack`**, instead of just `0..(jit_root_sp - jit_root_base)`! On Prettier (5 minor GCs) / allocation-heavy apps, every minor GC touches 64 KiB of dead root stack slots unnecessarily!
5. **`dispatch_aot_helpers.c:826` calls Rust `ibex_aot_dispatch_interpreted` (`aot_rt.rs:472`) unnecessarily, AND `ibex_dispatch_enter` has a 776-byte prologue** — BOTH are fixable in C, *and* look closely at **why `ibex_dispatch_enter` has a 776-byte stack frame**:
   - In `dispatch.c`, `ibex_dispatch_enter` includes all 4 `.inc.c` files (~106 KiB) with dozens of `static inline` fast paths (`inline_new_object_buf_fast`, `inline_pic_get_obj`, `inline_ta_get`, `inline_by_val_lookup_2way`, `inline_mega_put_key`, etc.) and local arrays (`slow_abuf[3]`, `uint64_t` temporaries across 150+ labels). LLVM allocates stack spill slots for the union of all 150 handlers in the single function prologue (`sub $0x308, %rsp`) and materializes 14 `VmState` address-offsets up front!
   - Meanwhile `ibex_aot_dispatch_interpreted` (`aot_rt.rs:472`) is called from C (`dispatch_aot_helpers.c:826`) only to re-enter C (`ibex_dispatch_enter`) — adding a completely pointless C → Rust (`SlowEntryGuard` + `ensure_verified` + `enter_c_dispatch`) → C round-trip! Look at `dispatch_fast_w21.c:331` (`sort_call_cmp`): **C code ALREADY calls `ibex_dispatch_enter` directly when `cfm->code != NULL`!** `aot_compact_call_finish` ALREADY verified `cfm->code != NULL` at line 757!

### Challenge #2: Challenge the Hidden Assumption in `LLP 0030` About "Baseline JIT Will Beat `dispatch.c` by 1.5–2× on Prettier"
`LLP 0030` §5.3 & Axis B asks:
> *"Would a fast Tier-1 Baseline/Template JIT beat `dispatch.c` by 1.5–2× on polymorphic AST/DOM code — OR is a baseline JIT barely faster than our already heavily-tuned computed-goto `dispatch.c`?"*

**Be brutally honest about the math here:**
- `dispatch.c` already uses computed-goto (`goto *jt[*ip]`), keeps `vm/ip/regs/cage/ics/budget` in callee-saved hardware registers, has zero-overhead `INT → INT` calls (stays inside `ibex_dispatch_enter`), has `mega_get`/`mega_put`/`by_val_get`/`by_val_put`, has adjacent `NewObjectWithBuffer + PutOwnBySlot` super-steps (`dispatch_shared.inc.c:320`), and runs pure-C zero-FFI builtins (`Map`/`Set`/`WeakMap`/`RegExp`/`Array.push/pop/sort`).
- In `dispatch.c`, a typical bytecode instruction in Prettier (`GetById`, `CallProp`, `NewObjectWithBuffer`, `PutOwnBySlot`, `JStrictEq`, `Mov`) spends:
  - ~2–3 ns on bytecode decode + indirect jump (`goto *jt[*ip]`, often branch-mispredicted on polymorphic AST switch chains — **this** is where computed-goto loses 25–40% vs native code!),
  - ~3–6 ns on `regs[r]` load/store + tag checks + PIC lookup,
  - ~5–15 ns on `Call` / builtin / allocation work.
- **What a naive template/baseline JIT gets you:**
  - Eliminates the indirect `goto *jt[*ip]` dispatch (~25–35% speedup on branchy JS like Prettier/PostCSS/React/GraphQL — **164 ms → ~115 ms on Prettier**, NOT `90 ms`!).
  - **Eliminates `JIT → INT` cliffs completely** if Tier-1 compiles almost every hot function at `thr=8–16` in `<50 µs` and shares a fast native call convention with Tier-2!
  - **What it does NOT get you by itself:** If a baseline JIT keeps all locals in `fp->regs[r]` AND calls C helpers for every `GetById`/`PutById`/`Call`, it will only beat `dispatch.c` by **~1.25–1.4×** (~100–130 ms saved across the 7 flat apps), NOT `2×`!
- **To actually hit `<300 ms` total (closing the full 265 ms gap to Bun 299 ms), you need ALL FOUR levers working together** — no single lever can give 265 ms alone:
  1. **Zero-bloat Tier-1 Baseline/Direct-Threaded JIT (or Dual-Mode Fast Codegen) + Fast Native Call ABI (`JIT ↔ JIT < 6 ns`, `JIT → INT < 18 ns`)**: kills the Valley of Death and gives `1.35–1.6×` across Prettier, React SSR, GraphQL, PostCSS, MsgPack (~95–125 ms).
  2. **Polymorphic/Inlined Speculation + Wide Method Inlining + Compact Side-Table Deopt in Tier-2 SSA**: makes Tier-2 10× faster to compile (`43 ms → <2 ms`, `560 KiB → <40 KiB`), unlocks `doDecodeSync` + `doEncode`/`encodeArray`, `nextToken`, `executeQuerySpec`, `createPath`, `Qr`, `at3`, `Delaunay._step`/`quickselect`, `renderElement` (~80–110 ms).
  3. **Loop-Backedge Hotness + OSR Entry** (cleanest when Tier-1/Tier-2 can enter at a loop header `bc_pc` from `fp->regs`!): unlocks `Delaunay.update` (`31 → 14 ms`), `graphql` `benchRun` + `getRecursivelyReferencedFragmentsForOperations`, `protocols` outer loops (~20–30 ms).
  4. **Targeted High-ROI Runtime / Builtin / GC / RegExp / Map / CopyDataProperties Ceilings** (~25–45 ms wall-time independent of JIT tiering).

Look at the math: `105 + 90 + 25 + 35 = ~255–290 ms` saved → **`564 ms → ~275–305 ms`**. That's how you actually catch Bun (299 ms) honestly, without hand-waving.

### Challenge #3: Look at `rules/RULES.md` & `crates/ibex-ssa` File-Size Pressure
Right now, `wc -l crates/ibex-ssa/src/**/*.rs` shows **25,550 lines** with **7 files between 1,300 and 1,463 lines** (the hard cap is `1,500` lines/file!):
- `build_inline_cfg.rs`: 1,463
- `arch/x86_64.rs`: 1,434
- `arch/x86_64_call.rs`: 1,433
- `arch/x86_64_stubs.rs`: 1,422
- `build.rs`: 1,419
- `arch/aarch64.rs`: 1,405
- `arch/x86_64_alloc.rs`: 1,382

Any architecture that keeps bolting more ad-hoc per-op special cases onto `build.rs`, `build_inline_cfg.rs`, and `x86_64_*.rs` will **immediately hit the 1,500-line wall and drown in complexity**. Conversely, **simplifying** codegen (shared global VM-wide JIT stub trampolines + compact side-table deopt + unified Tier-1 baseline compiler in clean new modules) will *shrink* `x86_64_*.rs` while cutting compile time and code size by an order of magnitude!

---

## 2. Top 7 Concrete Architectural Proposals (Ranked by Est. ms Saved / Unit of Complexity)

### Proposal #1: Fix the 5 Missing HIR Ops + Adaptive Polymorphic Fallback + GC Root-Scan Bug + Direct C `JIT → INT` Bridge
- **Estimated savings:** **~35–50 ms** on the 10-app suite (`MiniSearch` ~15–20 ms, `Prettier` ~10–15 ms, `Protocols` ~5–8 ms, `Delaunay` ~5 ms)
- **Complexity:** **Low** (~350–500 LOC total across existing seams; immediate win before larger refactors!)
- **Exact mechanisms & file/line citations:**
  1. **Direct C `JIT → INT` dispatch** (`dispatch_aot_helpers.c:826`, `830`, `1024`, `1027`):
     - When `cfm->code != NULL` (already guaranteed at `dispatch_aot_helpers.c:757`!), call `ibex_dispatch_enter(vm, cfm->code, nr, cage, cfm->ics, budget)` **directly in C** (saving/restoring `vm->entry_fp = nxt` right there — identically to `dispatch_fast_w21.c:297,331`!), completely eliminating the C → Rust `ibex_aot_dispatch_interpreted` → `SlowEntryGuard` → `ensure_verified` → `enter_c_dispatch` → C bounce!
     - Also move `direct_call_stub`'s `JIT → INT` miss path for verified `CELL_CLOSURE` into a tiny C helper `ibex_jit_call_interp_fast(vm, nxt, cfm, out_ret)` rather than re-validating closure/module/ctor/args/nregs a second time inside `ibex_aot_compact_call_noleaf`! Cuts `JIT → INT` from **40 ns → ~24–26 ns** (parity with `INT → INT`) immediately.
  2. **Fix the 5 instant-eviction HIR gaps** (`build.rs` + `x86_64_alloc.rs` + `snapshot.rs`):
     - `DecodedOp::NewCell { dst, src }` (`build.rs:953`): 16-byte nursery bump (identical to `dispatch_call.inc.c:110-132`) → unlocks Prettier `Qr` (`fn#109`, **12.9% of Prettier fuel**!).
     - Generic `DecodedOp::CallBuiltin { dst, bid, base, argc }` (`build.rs:1362`): stop restricting to 2 `bid`s! Lower **any** `CallBuiltin` (`argc <= 8`) to `HirOp::CallBuiltinOp`, which already calls `ibex_jit_call_builtin` (`dispatch_fast_w25.c:965`, which ALREADY has C fast paths for `BID_COPY_DATA_PROPERTIES(574)` and `BID_REGEXP_LIT_TEST(410)`!) → immediately unlocks MiniSearch `executeQuerySpec` (`fn#85`, **46.8% of MiniSearch fuel**!) and Prettier `Df` (`fn#2150`, **6.0% of Prettier fuel**!).
     - `Call` / `Construct` with `argc > 8` (`build.rs:1039, 1050`): `x86_64_call.rs:571` ALREADY supports `args.len() > 8`! Removing the `if argc <= 8` guard in `build.rs` + `x86_64.rs:1096` is literally a 4-line fix that eliminates `renderElement`'s `pc=1040` deopt!
     - `GetByVal` on `StringSlice` / `StringExternal` / non-inline ASCII strings (`build.rs:893`, `x86_64_stubs.rs:514`): `createPath` (`fn#38`, **32.5% of MiniSearch fuel**) deopts at `pc=98` because `build.rs:893` emitted `GuardInlineAsciiStr` (which fails on slices/non-inline or OOB `key[pos] === undefined`!) instead of non-deopting `GetByVal` or handling `idx >= slen -> undefined` in `get_by_val_stub`! Fixing `GuardBounds` → conditional `undefined` when `idx >= slen` or falling back to `get_by_val_stub` fixes `createPath` with zero deopts.
     - **Non-deopting polymorphic `GetById` / `PutById` (`build.rs:706`, `snapshot.rs:517`, `x86_64_dv.rs:877`)**: When a site has `entries[1].shape_id != 0` or after 1 eviction (`m.jit_evictions[fn_id] > 0`), emit `HirOp::GetById` (or a `LoadObjSlotPoly2` whose miss jumps to `get_by_id_stub`, NOT `deopt`!) AND add `vm->mega_get` inline probe + `PIC_ADD_INLINE` to `get_by_id_stub` / `put_by_id_stub`! Fixes Prettier `ro2` (`pc=37`) and every polymorphic AST site.
  3. **Fix `vm_config.rs:425` GC root-stack over-scanning**: track active `jit_root_len = (vm.state.jit_root_sp - base)` and visit ONLY `jit_root_stack[..active_len]` instead of all `8,192` slots on every minor GC!
  4. **Lower `quick_profitability_precheck` / `is_hir_worth_compiling` false rejections** for `doEncode` (`#129`) and `encodeArray` (`#141`) (which already win `-3 ms` today!).

---

### Proposal #2: Ultra-Fast Tier-1 Baseline/Template JIT (`crates/ibex-ssa/src/baseline_x64.rs`) — Eliminating the "Valley of Death" & Computed-Goto Dispatch Across All 7 Flat Apps
- **Estimated savings:** **~85–120 ms** across the 10-app suite (`Prettier` ~35–45 ms, `React SSR` ~15–20 ms, `GraphQL` ~12–16 ms, `PostCSS` ~10–14 ms, `Protocols/MsgPack` ~12–18 ms, `React-TSX` ~3–5 ms)
- **Complexity:** **Medium** (~1,000–1,300 LOC, split cleanly into 1–2 files under the 1,500-line cap; ZERO SSA, ZERO liveness, ZERO regalloc, ZERO deopt stubs!)
- **Why this is the single biggest architectural unlock for the 7 flat apps:**
  - Look at the 7 flat apps (`Prettier` 165 ms, `React SSR` 58 ms, `GraphQL` 67 ms, `PostCSS` 43 ms, `MsgPack Decode` 33 ms, `React-TSX` 20 ms, `Hono` 9 ms = **395 ms of the 564 ms total**!).
  - These apps have **hundreds of medium/large polymorphic functions** (Prettier alone has 550+ functions; `renderElement` is 4.4 KiB; `nextToken` is 1.9 KiB; `visit` is 1.5 KiB) with flat profiles and constant function calls.
  - A **single-pass bytecode-to-x86_64 Baseline JIT** (like JSC's Baseline JIT / SpiderMonkey's Baseline / V8's Sparkplug) solves **three problems simultaneously**:
    1. **Compile time `< 50 µs` per function (`~3–6 ms` total for ALL 500+ hot functions in Prettier!), code size `~6–10×` bytecode** (vs SSA's `80–127×` and `43 ms`!). Every hot function compiles at `thr = 8–12`.
    2. **Zero `JIT → INT` boundary in steady state!** When 99% of hot functions are at least Tier-1 compiled, callers stay in native machine code (`Tier-1 ↔ Tier-1 ↔ Tier-2`).
    3. **Zero GC-rooting complexity & zero deopt stubs!** Tier-1 keeps JS bytecode registers directly in **`fp->regs[r]`** (pinned in `r13 = fp->regs`, `r12 = vm`, `r14 = cage`, `r15 = ics`, `rbx = budget` — the **exact same 5 pinned registers as `dispatch.c`**!!), which is **already 100% GC-rooted** (`vm_config.rs:349`) and **100% interpreter-compatible** for exception unwinding, `--step-fuel` pauses, and OSR!
  - **Crucial design choice so Tier-1 actually beats `dispatch.c` by `1.4–1.8×` (and doesn't fall into the naive-template trap!):**
    - **Never emit per-opcode inline C-call wrappers!** Emit **ONE global VM-wide shared JIT runtime stub page** (allocated once at `install_runtime_jit`, ~8 KiB total — see Proposal #3) containing fast-path assembly stubs for `GetById` (with inline `Pic4` + `mega_get`), `PutById` (with `PIC_ADD_INLINE` + `mega_put`), `GetByVal`, `PutByVal`, `Call0..3`, `CallProp0..2`, `NewObjectBuf`, `ArrayPush`, `StrictEq`, `Add`, `ToTruthy`.
    - **Inline the 15 hottest micro-ops directly** (zero call overhead): `Mov`, `LoadConst/I8/I32/Str/This/Global`, `AddN/SubN/MulN/BitOps/IncAndJLessN`, `JTrue/JFalse/JNullish/JStrictEq/JStrictEqI8/JLessN/JTypeOf`, `GetUpval`/`LoadCell`, `GetLength`, `Ret`/`RetUndef`, AND a **1-entry inline monomorphic fast path** for `GetById`/`PutById`/`CallProp` (check `pic->entries[0].shape_id == obj->shape_id` inline in 5 insns, `call_rel` shared stub only on miss!).
    - **Keep `budget` in `ebx` (register!)** across the entire function, flushing to `vm->fuel_budget_left` only across C calls — saves 2 memory ops on EVERY backedge and EVERY call!
    - **Cache the last-written bytecode register** in a single volatile accumulator (`rax` / `xmm0`) across adjacent bytecode instructions (`a = obj.x; if (a === y)` avoids reloading `regs[a]` from L1!).
    - **Direct `Tier-1 → Tier-1` call in ~12 instructions** (Proposal #4) because both caller and callee share the exact same `r12=vm, r14=cage, rbx=budget` register convention!

---

### Proposal #3: Eliminate Tier-2 SSA Codegen & Compile-Time Bloat (10× Smaller, 10× Faster: `43 ms → <2 ms`, `560 KiB → <45 KiB`)
- **Estimated savings:** **~35–55 ms** (`PostCSS nextToken` -5 ms, `MsgPack doDecodeSync / doEncode / encodeArray` -15–25 ms, `React SSR renderElement / flushSubtree` -10 ms, `GraphQL visit / executeFields` -8 ms, plus lower I-cache misses everywhere)
- **Complexity:** **Medium** (~600–800 LOC, actually **deletes** net lines from `x86_64_*.rs`!)
- **Exact mechanisms:**
  1. **VM-Wide Shared JIT Runtime Stub Page (`JitStubTable`, allocated ONCE per `JitEngine`, ~10 KiB RX)**:
     - Today, EVERY compiled function re-emits its own copy of `unpack_sv_stub`, `pack_sv_stub`, `get_by_val_stub`, `put_by_val_stub`, `get_by_id_stub`, `put_by_id_stub`, `direct_call_stub`, `strict_eq_stub`, `store_cell_stub` (`x86_64_stubs.rs:49-200`, ~3–4 KiB **per function**!).
     - Emit them **ONCE** into the first slab of `JitEngine` (accessible via `call [r12 + VM_OFF_JIT_STUBS + id*8]` or PC-relative `call rel32` within a single `<= 2 GiB` contiguous JIT code reservation!).
     - Even better: fold the `farcode` slow-path C-FFI wrapper (`emit_save_alloc_caller_gprs` + `CompactGetById` + `SlowGetById` + `emit_restore_alloc_caller_gprs`) **INTO** the shared VM-wide stub! Then EVERY `GetById` site in `Hot` shrinks to ~18 bytes and emits **0 bytes of `farcode`**! That alone deletes **~200 KiB** from `renderElement` and **~50 KiB** from `doDecodeSync` and `nextToken`!
  2. **Compact Side-Table Deopt Metadata + ONE Shared Deopt Materializer (`ibex_jit_deopt_from_table`)**:
     - Today, `emit_all_deopt_stubs` (`x86_64_stubs.rs:895`) + per-call `STATUS_BUDGET` spill loops (`x86_64_call.rs:622`) emit **~230 KiB** of per-PC register-materialization machine code for `renderElement`!
     - Instead: emit a **10-byte cold stub per deopt_id**: `mov edi, deopt_table_idx; jmp shared_deopt_trampoline`!
     - `shared_deopt_trampoline` (1 copy per VM!) dumps all 5 allocatable GPRs + 14 XMMs onto the stack (`152 B` snapshot struct), passes `(vm, fp, rbp, r15_roots, reg_dump_ptr, deopt_table_idx)` to a 40-line Rust/C function that walks a compact packed `Vec<(u8 /*bc_reg*/, u16 /*loc_tag_and_idx*/)>` side-table, writes `fp->regs[bc_reg]`, and enters `ibex_dispatch_enter`!
     - Same single trampoline handles `STATUS_BUDGET` call pauses and `ThrowToInterp`!
     - Result: **~90% reduction in `farcode` bytes** (`490 KiB → ~15 KiB` for `renderElement`!) and eliminates `emit_all_deopt_stubs` compile-time cost.
  3. **Kill the `O(I²)` / `HashSet` bottlenecks in `crates/ibex-ssa` (`lir.rs`, `rules.rs`, `x86_64_stubs.rs`)**:
     - Replace `Vec<HashSet<ValId>>` in `lir.rs:84-186` with flat bitsets (`Vec<u64>`, `words = (nvals + 63) / 64`) — **20–50× faster liveness**!
     - Precompute `use_count: Vec<u32>` ONCE per function instead of `is_val_only_used_in_term` scanning all `hir.insts` + `hir.deopts` + `hir.blocks` per block (`x86_64_stubs.rs:1068`).
     - Replace `self.deopt_stubs.iter().find(...)` (`x86_64.rs:171`) with `Vec<Option<Label>>` indexed by `deopt_id` (`O(1)`).
     - Cache `def_bb` / use-lists or skip `prove`/`sink` full second pass when `!has_native_loop` (fast-path Tier-2 compile for acyclic functions).
     - Result: `renderElement` compile time drops from **42.7 ms → ~1.5 ms**; `nextToken` drops from **4.5 ms → ~0.3 ms**!

---

### Proposal #4: Unified Fast Native Call Convention (`JIT → JIT` `26 ns → 5–7 ns`) + Monomorphic Direct Call & Wide Method Inlining
- **Estimated savings:** **~40–60 ms** (`Protocols/MsgPack` ~22–30 ms, `Prettier` ~12–18 ms, `GraphQL` ~6–10 ms, `React SSR` ~5–8 ms, `Delaunay` ~3–5 ms)
- **Complexity:** **Medium** (~500–700 LOC)
- **Exact mechanisms:**
  1. **Unified Internal JIT Calling Convention (zero callee-saved spills across JIT↔JIT!)**:
     - Currently every JIT function has C ABI `fn(vm, fp, out_ret) -> i32`, so EVERY JIT→JIT call pushes/pops 6 callee-saved regs (`rbp, rbx, r12..r15`) in the callee AND pushes/pops 4 GPRs + up to 14 XMMs in the caller (`emit_save_alloc_caller_gprs`)!
     - Give every JIT function TWO entry points (8 bytes apart):
       - **Entry 0 (`+0`, C ABI trampoline, called from `dispatch.c` / Rust)**: saves callee-saved regs, loads `r12=vm, r13=fp, r14=cage, r15=jit_root_sp`, calls `+N`, restores & returns.
       - **Entry 1 (`+N`, Internal JIT ABI, called by Tier-1 & Tier-2!)**: **`r12=vm`, `r13=fp`, `r14=cage`, `r15=jit_root_sp` (or `ics`), `rbx=budget` are ALREADY live in registers!** Callee only pushes `rbp` (or `sub rsp, frame_bytes` when leaf!) — **ZERO callee-saved register pushes/pops per call**!
     - **Skip `nr[argc..fregs]` undefined-fill** when calling a Tier-2 JIT function (Tier-2 SSA NEVER reads uninitialized `fp->regs[argc..nregs]` — `build.rs:153` already uses `entry_undef`!). Only fill `argc..nregs` when entering `dispatch.c` or Tier-1 (and for Tier-1, unroll `nregs <= 8` with 128-bit `movdqu` stores instead of a scalar loop!).
     - **Live-reg-only caller-save mask**: in `lir.rs`, compute the exact `u8` GPR mask + `u16` XMM mask **actually live across each call instruction** instead of saving all `used_fp_mask` XMMs + all 4 GPRs! In call-heavy functions (`doDecodeSync`, `at3`, `visit`), typically `0` XMMs and `0–1` GPRs are live across calls!
     - **Shrink `x86_64.rs` frame size**: stop unconditionally reserving `96 B` for `TA_CACHE` + `80 B` for 8 call args (`216 B`) when `!uses_ta_cache` / `max_call_argc <= 2`.
     - **Inline monomorphic `Call`/`CallProp` fast path**: when `snap` knows `(recv_shape_id, proto_mutation_epoch) -> callee_fn_id` (or `GuardClosureFn`), emit a 4-instruction direct check + `call [jit_fns + cfid*8]` bypassing `direct_call_stub` completely!
  2. **Unlock MsgPack (`+40 ms` gap) & Delaunay/RBush via Targeted Inlining Improvements (`build_inline_cfg.rs`)**:
     - `doDecodeSync` (`#186`) has 62 `CallProp`s, almost all calling tiny monomorphic `Decoder.prototype.*` methods (`readHeadByte`, `readU8`, `complete`, `pushMapState`, `pushArrayState`, `stateIsMapKey`, `StackPool.top`, `get length`).
     - Raise `MAX_INLINE_SITES_PER_FN` (`build_inline_cfg.rs:38`, currently 24) selectively for tiny callees (`<= 32` bytecode bytes, e.g. `top`, `stateIsMapKey`, `readU8`, `writeU8`, `ensureBufferSizeToWrite`), AND allow **inlining `PIC_PROTO_GETTER` JS getters** (`get length()` — **5.3% of Protocols fuel**!) and **2-way polymorphic inline** (`if (callee == compareMinX) { inline } else if (callee == compareMinY) { inline }`) for `RBush.quickselect` (`fn#82`, **13% of Delaunay/RBush fuel**!).

---

### Proposal #5: Loop-Backedge Hotness + Lightweight OSR Entry (`dispatch.c` → Tier-1/Tier-2)
- **Estimated savings:** **~18–28 ms** (`Delaunay.update` ~11–14 ms, `GraphQL` `benchRun` + `getRecursivelyReferencedFragmentsForOperations` ~6–10 ms, `Protocols` / `MiniSearch` single-shot outer loops ~3–5 ms)
- **Complexity:** **Low–Medium** (~300–400 LOC!)
- **Why OSR in `ibex3` is MUCH simpler than in V8/JSC:**
  - `ibex3` bytecode is already register-based (`fp->regs[0..nregs]` flat `u64` array), with NO operand stack, NO hidden frame slots, and exact bytecode PC liveness already computed in `build_cfg.rs:244`!
  - **Zero overhead on hot interpreter backedges**: do NOT add a new counter per loop! Piggyback on the **existing** `--budget == 0` / `L_refill_budget` cold path (`dispatch.c:1185`), OR decrement `vm->jit_hotness[fp->fn_id]` inside `L_jmp_body`/`L_inc_and_jless_n_body` ONLY when `sh_rel <= 0` and `(budget & 0x3f) == 0` (1 branch on an already-live register, or literally 0 hot-path instructions if done every 256–1024 ticks in `ibex_slow_budget`!).
  - Wait — look how clean piggybacking on a small budget slice or `(budget & 0xFF) == 0` is:
    - Actually, `DEFAULT_FUEL_SLICE` is `16,384` (or whatever `fuel.rs` sets — let's keep `--fuel`/`--step-fuel` 100% deterministic: OSR trigger MUST NEVER change fuel spent!). Checking `if ((budget & 0xFF) == 0)` on backward branches (or using `vm->jit_loop_hotness[fn_id]` only under `#ifdef IBEX_JIT`, 0B default build!) fires after ~256 loop iterations!
  - **OSR Entry Point (`osr_pc`)**:
    - For **Tier-1 Baseline**: trivial! Every bytecode basic block label `bb_pc` ALREADY expects ALL values in `fp->regs[0..nregs]`. So an OSR entry table `[(bc_pc, code_offset)]` lets `dispatch.c` jump straight to `osr_code_ptr` at ANY loop header with **ZERO state conversion**!
    - For **Tier-2 SSA**: compile the function with a secondary entry block `osr_entry` that loads `EntryReg(r)` for each live-in register of `osr_bb` (`bc_live_in[osr_bb]`) and jumps straight to `osr_bb`! `HirFunction` already supports multiple predecessors into `osr_bb` — all existing `prove`, `rules`, `lir`, and `check_hir`/`check_lir` work unchanged!
  - Immediately fixes `Delaunay.update` (`fn#12`, called 1×, `31 ms INT → ~14 ms JIT`!).

---

### Proposal #6: Targeted Tier-2 SSA Numeric/Loop Fixes (`Delaunay._step`, `RBush.quickselect`, `MiniSearch.createPath`, Register Allocation for Tagged Values)
- **Estimated savings:** **~18–26 ms** (`Delaunay._step` ~6 ms, `RBush.quickselect` ~4–5 ms, `MiniSearch.createPath` ~6–10 ms, `MsgPack` ~3–5 ms)
- **Complexity:** **Low–Medium** (~300–450 LOC)
- **Exact mechanisms:**
  1. **`Delaunay._step` (`fn#72`, +6 ms gap)**:
     - Why `GuardTypedArray` on `halfedges` failed to hoist (`LLP 0030` §5.4): look at `prove.rs:801-813` (`run_licm`) — `hoist_blocks` ONLY checks `hdr` and a single unconditionally-entered `tb`! In `_step`, `halfedges` is accessed in `bb14` inside a branch inside the loop (`e = halfedges[e]` inside an `if/else`!). Allowing LICM to hoist `GuardTypedArray` / `LoadObjSlot` when the TA is loaded in `preheader` / `bb0` (i.e. already guaranteed live and invariant even if used conditionally inside the loop, OR emitting a speculative `GuardTypedArray` at the loop preheader for `this._halfedges` / `this._triangles`!) hoists it out of the loop!
     - Why `triangles[e] === i` boxes into `BoxF64 + TaggedStrictEq`: `rules.rs:424` only folds `TaggedStrictEq(BoxF64(fa), BoxF64(fb))` when BOTH are `I32ToF64` or `ConstF64`. `LoadTypedArrayElem(Int32/Uint32)` returns `UNBOXED_F64` (`rules.rs:424` misses `F64Cmp(Eq, fa, fb)`!). Adding a 10-line rule in `rules.rs:422`: `TaggedStrictEq(BoxF64(fa), BoxF64(fb)) -> F64Cmp(Eq, fa, fb)` (which is **exact IEEE-754 `===`** for all doubles including NaN and `-0.0 === +0.0`!) immediately eliminates boxing + `TaggedStrictEq` in `_step` and everywhere else!
  2. **Stop forcing GC-safe `Repr::Tagged` values out of GPRs across non-GC loops (`lir.rs:229, 511`)**:
     - Today, if a function has a cold `Call` or `Alloc` in `bb20`, `lir.rs` checks `crosses_gc[v]`, which is computed *per-instruction* — good! — **EXCEPT** `GetById`, `LoadObjSlot` (wait: `LoadObjSlot` is pure, `GetById` is `CALL_ALL` = `MAY_GC`!), `StoreObjSlot` (`MAY_GC` because of `SlowPutOwnSlot`!), and `PutById` (`MAY_GC`) mark `MAY_GC` even though their fast paths NEVER GC!
     - Even more impactful: on x86-64, we have **5 allocatable GPRs** (`rbx, r8, r9, r10, rcx`). Keeping `RootSlot` values **cached in a GPR inside a basic block** (or allocating a `RootSlot` shadow + spilling to `RootSlot` only at `MAY_GC` safepoints, i.e., *lazy root-spill / register-cached roots*) eliminates redundant `[r15 + s*8]` memory loads on every single property access (`this.x`, `node.type`, `node.body`) in hot blocks!
  3. **`MiniSearch.createPath` (`fn#38`, 32.5% of MiniSearch fuel, +16 ms in `addAll`)**:
     - Aside from fixing `key[pos]` deopt (Proposal #1), look at what `createPath` actually runs in its inner loop (`LLP 0030` §5.2): `for (const k of node.keys()) { if (key[pos] === k[0]) ... }` on small 1–8 entry radix-trie `Map`s!
     - Currently `node.keys()` allocates a `MapIterator` object in the nursery (`dispatch_coll.c:416`), then calls `OP_ITER_OPEN` + `OP_ITER_NEXT` (each bouncing through `ibex_jit_iter_next` C FFI!) on every single key!
     - **Fast-path inline `Map.keys()` iteration (`IterNext` in JIT or C)** + **fused `for (const k of map.keys())` bytecode/HIR idiom** (or inline `IterNext` for `kind_raw == 4` `MapKeys` right inside `x86_64_alloc.rs:513` — literally 15 x86 instructions reading `ent->slots[idx]` directly from `R_CAGE`!) eliminates the C FFI call on EVERY trie edge in `addAll`!

---

### Proposal #7: High-ROI Non-JIT Shared Runtime Ceilings (Wall-Time Verified!)
- **Estimated savings:** **~25–40 ms** across `Prettier`, `MiniSearch`, `React SSR`, `Protocols`, `Async SSE` (benefits BOTH `--jit` and default non-JIT Exact3/iOS builds!)
- **Complexity:** **Low–Medium** (~400–600 LOC in `crates/ibex-vm/src/`)
- **Ranked by real wall-time impact (avoiding `--cpu-profile` Rust-boundary sampling illusions):**
  1. **`Array.prototype.sort` (`dispatch_fast_w21.c:267-358`, MiniSearch `12.4%` CPU = ~6–8 ms)**:
     - Look at `sort_call_cmp` (`dispatch_fast_w21.c:309-340`): for EVERY single comparator call (`N log N` times!), if the comparator is NOT JITted it calls `ibex_dispatch_enter` (**776-byte frame setup per comparison!**), and if it IS JITted (`(a, b) => b.score - a.score`) it still builds a 64-byte `CallFrame`, clears `cregs`, enters `jf(vm, cfp, &rv)` with 6 callee-saved pushes, and parses the result!
     - **Two huge wins here**:
       a) Compile simple comparator closures (`(a, b) => a.score - b.score`, `(a, b) => a - b`) in Tier-1/Tier-2 (today `quick_profitability_precheck` rejects straight-line `(a, b) => b.score - a.score` because `pre_compute_ops == 1` `< 2`!! Look at `build_cfg.rs:160`: `pre_compute_ops >= 2` rejects EVERY 1-subtraction sort comparator!). Fixing that + adding a specialized **inline numeric-property-key sort fast path** in `dispatch_fast_w21.c` (detecting common `(a,b) => a.prop - b.prop` or calling JIT comparator via lightweight frame) cuts MiniSearch's sort time in half (~4–6 ms).
  2. **`CopyDataProperties` (`BID_COPY_DATA_PROPERTIES = 574`) + `Object.assign` in Prettier `Qr` & MiniSearch `executeQuerySpec` (~5–8 ms)**:
     - Verify why Prettier still recorded `115` slow `CopyDataProperties(574)` calls (`2.4%` CPU) and MiniSearch deopted on it: `dispatch_fast_extra.c:903` only routes `argc == 2` (`{ ...src }`) to `ibex_try_object_assign_fast`, and misses when `src` has overflow slots, excluded keys (`argc > 2` in `{ ...t, a: 1 }` / destructuring rest), or dict/non-cached shape pairs! Widening `ibex_try_object_assign_fast` to handle `Object.assign` / `CopyDataProperties` with multi-property inline+overflow shapes in pure C cuts both Prettier and MiniSearch.
  3. **`String.prototype.replace` / `replaceAll` & `RegExp.test` in Prettier (`4.4%` CPU) & React SSR `fmtUsd` (`18.6%` fuel) (~8–12 ms)**:
     - React SSR's `fmtUsd` (`18.6%` of React SSR fuel!) and Prettier (`4.4%` CPU) spend heavy time in `String.prototype.replace(regex, str)` and `RegExp.test`. Check where `replace`/`RegExp.test` falls out of `dispatch_fast_w22.c` into Rust `regexp_js.rs` (especially `g`-flag regexes, simple char-class regexes, and literal-string `replaceAll`).
  4. **`JSON.stringify` (`6.2%` CPU in MiniSearch, `74` calls) & `WeakMap` inline check in Prettier `z3` (`7.6%` fuel) (~5–8 ms)**:
     - In `z3`, `WeakMap.has(node)` + `WeakMap.get(node)` + `WeakMap.set(node, res)` is called on EVERY AST node in Prettier! Today each call does `CallProp1` → `get_by_id_stub` → `direct_call_stub` → `emit_save_alloc_caller_gprs` → `TryCallNativeFast` → `ibex_try_call_coll_obj_fast`. Specializing `WeakMap.{get,has,set}` / `Map.{get,has,set}` directly inside `CallProp` (like `Array.push`/`pop` in `x86_64_call.rs:329`!) or via a fast C stub bypassing `TryCallNativeFast`'s huge switch saves ~3–5 ms on Prettier & MiniSearch!
  5. **Split cold handlers out of `ibex_dispatch_enter` (`dispatch.c`)**:
     - Moving the rarely-taken `inline_*` expansions out of `ibex_dispatch_enter` (marking cold helpers `noinline`) shrinks `ibex_dispatch_enter`'s stack frame from **776 bytes → ~128–192 bytes**, speeding up EVERY remaining C-trampoline → `ibex_dispatch_enter` call (`sort_call_cmp`, `array_hof`, `JIT → INT`, `async` driver)!

---

## 3. Explicit "Don't Do / Traps to Avoid"

1. **TRAP #1: Building a naive Template/Copy-and-Patch Baseline JIT that calls C helpers for every `GetById`/`PutById`/`Call`**
   - *Why it fails:* `dispatch.c` is ALREADY a highly tuned computed-goto C interpreter with inline `Pic4` + `mega_get`/`mega_put` + zero-FFI `INT → INT` calls. A naive baseline JIT that emits `call c_helper` per bytecode op will lose to `dispatch.c` due to call/save-restore overhead and L1i bloat!
   - *What to do instead:* Tier-1 MUST inline the 1-entry monomorphic PIC probe, inline arithmetic/branches/loads/stores directly against `r13 = fp->regs` with `ebx = budget`, and use the shared VM-wide assembly stub page + shared internal JIT call ABI (Proposals #2–#4).

2. **TRAP #2: Trying to push all of Prettier / React SSR / GraphQL through the *current* Tier-2 CFG-SSA pipeline just by loosening `quick_profitability_precheck`**
   - *Why it fails:* As `LLP 0030` §4 already proved empirically, compiling `renderElement` takes **42.7 ms** and emits **560 KiB**; `visit` emits **113 KiB** and regresses `+6 ms`; `ro2` emits **103 KiB** and regresses `+6 ms`. Turning off the profitability gate without first (a) eliminating per-site `farcode` & per-PC deopt stubs (Proposal #3) and (b) fixing `JIT → INT` / `JIT → JIT` call overhead (Proposal #4) will **blow up total runtime from 564 ms to >700 ms** and exhaust the 8 MiB JIT code budget!

3. **TRAP #3: Adding background/multi-threaded JIT compilation**
   - *Why it fails:* Total app runtime is **6–165 ms** (single-shot CLI/script runs!). Thread synchronization, atomic `jit_fns` barriers, heap/shape-table read-locks, and deterministic `--fuel` / `--step-fuel` + `IBEX_GC_STRESS=1` safety would add massive complexity and TCB risk for near-zero gain once Tier-1 compiles in `<50 µs` and slimmed Tier-2 compiles in `<0.5–1.5 ms` synchronously on-thread.

4. **TRAP #4: Chasing `LLVM` / `Cranelift` / external JIT dependencies or Copy-and-Patch Clang build-time stencils**
   - *Why it fails:* Violates `rules/RULES.md` (incremental rebuild <= 15s, 0B default build, clean pure-Rust `ibex-ssa`) and adds huge binary size & build complexity. You ALREADY have a complete, tested, pure-Rust `x86_64_enc.rs` + `aarch64_enc.rs` assembler in-tree!

5. **TRAP #5: Optimizing builtins based on `--cpu-profile` sample % without wall-time verification**
   - *Why it fails:* As `LLP 0030` §5.3 caught (`Symbol()` = 9.5% samples, `0 ms` wall time), boundary-sampled profiles systematically over-report cheap Rust-boundary builtins and under-report pure-C interpreter loops. Never build a C fast path unless an isolated microbenchmark or phase timer proves `>= 3 ms` wall-time savings.

6. **TRAP #6: Expanding `build_inline_cfg.rs` (1,463 lines!) with more brittle pattern-matched special cases (like `is_nested_proto_callee_supported`)**
   - *Why it fails:* `build_inline_cfg.rs` is 37 lines from the 1,500-line hard cap, and `build_inline_helpers.rs` already has 961 lines of bespoke opcode whitelists. Once `JIT → JIT` calls drop from `26 ns → 5–7 ns` (Proposal #4), you ONLY need simple, general inlining for tiny `< 20`-inst leaves/getters/methods — NOT 2,500 lines of brittle multi-level special-case inliners!

7. **TRAP #7: Self-modifying / inline-patched machine code (IC patching in executable pages)**
   - *Why it fails:* Breaks strict W^X (`PROT_READ | PROT_EXEC` immutable pages, `LLP 0029` §3.3), requires `mprotect` + icache shootdowns on every IC transition, and complicates macOS `MAP_JIT`. Reading `Pic4` data tables from RX code (`fm->ics[ic]`) is already W^X-pure, fast (L1d hot!), and shared seamlessly with `dispatch.c` and Tier-1.

---

## 4. Recommended Decomposition into Orthogonal Sub-RFCs (`0030.000` – `0030.004`)

Execute in **strictly measurement-gated order**, where each sub-RFC lands green against all 5 blocking checks (`build`, `test`, `lint`, `caps`, `ref-check`), exact `--step-fuel` parity, and `IBEX_GC_STRESS=1`:

| Sub-RFC | Title & Core Scope | Est. Win (10-App) | Cumulative Total | Why This Order |
|---|---|---:|---:|---|
| **`0030.000`** | **Quick Structural Fixes & Direct C `JIT → INT` Bridge**: Direct C `ibex_dispatch_enter` from `aot_compact_call_finish` (drop Rust bounce), fix the 5 missing HIR ops (`NewCell`, generic `CallBuiltin`, `argc > 8`, string `GetByVal`, non-deopting poly `GetById`/`PutById` + `mega_get`/`PIC_ADD_INLINE`), fix `vm_config.rs:425` `jit_root_stack` GC scan, lower `sort` comparator precheck, shrink `ibex_dispatch_enter` frame (`noinline` cold helpers). | **-40 to -55 ms** | **~510–524 ms** | Highest ROI/LOC; clears every known eviction bug and eliminates the 1.5–2× `JIT → INT` cliff immediately so subsequent JIT work never regresses callers. |
| **`0030.001`** | **Shared VM-Wide Stub Page, Side-Table Deopt & Fast Internal JIT Call ABI**: Move all shared stubs + slow-path C wrappers to ONE per-VM RX stub page; replace per-PC deopt/budget-spill stubs with compact side-table + single shared deopt handler; fix `O(I²)`/`HashSet` in `lir.rs`/`x86_64_stubs.rs`; add dual-entry internal JIT ABI (`r12..r15`/`rbx=budget` live, live-only caller-save masks, skip `undef`-fill for Tier-2, monomorphic direct call). | **-60 to -85 ms** | **~425–465 ms** | Shrinks codegen 10× (`560 KiB → <45 KiB`), compile time 10–25× (`43 ms → <1.5 ms`), and `JIT → JIT` call cost (`26 ns → 5–7 ns`). Builds the exact shared stub + ABI foundation Tier-1 needs! |
| **`0030.002`** | **Tier-1 Fast Baseline JIT (`baseline_x64.rs`) + Loop-Backedge OSR**: Single-pass bytecode → x86_64 baseline tier (`<50 µs` compile, `r13 = fp->regs`, `ebx = budget`, 1-entry inline monomorphic PIC + shared stub page from `0030.001`, 0 deopt stubs, `thr=8–12`) + Tier-1→Tier-2 promotion (`thr=64–128`) + backedge OSR into Tier-1/Tier-2 (`Delaunay.update`, `GraphQL benchRun`). | **-90 to -125 ms** | **~305–365 ms** | **The breakthrough for the 7 flat apps** (`Prettier`, `React SSR`, `GraphQL`, `PostCSS`, `MsgPack`). Cleanly reuses `0030.001`'s stub page & internal call ABI; keeps every new file <1,200 lines. |
| **`0030.003`** | **Targeted Tier-2 SSA Precision & Method/Getter Inlining**: `Delaunay._step` TA preheader hoist + `TaggedStrictEq(BoxF64, BoxF64) -> F64Cmp`, 2-way poly callback inline for `RBush.quickselect`, `PIC_PROTO_GETTER` (`get length`) + tiny method inlining for MsgPack `Encoder`/`Decoder`, inline `MapKeys` `IterNext` for `MiniSearch.createPath`, and intra-block GPR caching for `RootSlot`s. | **-30 to -45 ms** | **~275–325 ms** | Captures the remaining compute/loop gap on `Protocols`, `MiniSearch`, and `Delaunay` cleanly on top of the shrunk Tier-2 pipeline. |
| **`0030.004`** | **Wall-Time Verified Shared VM Builtin Ceilings**: `Array.prototype.sort` fast JIT-comparator call / key-sort (`MiniSearch`), generalized C `CopyDataProperties`/`Object.assign` (`Prettier`/`MiniSearch`), inline `WeakMap`/`Map` `CallProp` specialization (`Prettier z3`), and `String.replace`/`RegExp` + `JSON.stringify` fast paths (`React SSR fmtUsd`, `Prettier`, `MiniSearch`). *(Plus Wave 25c async driver `-7 ms` on `async-sse`.)* | **-25 to -40 ms** | **~250–295 ms** | Closes the final gap to **beat Bun (299 ms)** while also speeding up default non-JIT Exact3/iOS builds! |

### Bottom-Line Strategic Recommendation
Do **NOT** treat "Baseline JIT vs Slimmed Tier-2 SSA" as an either/or choice — **sequence `0030.001` (shared VM stub page + side-table deopt + fast internal JIT call ABI) BEFORE `0030.002` (Tier-1 Baseline JIT + OSR)**. That way:
1. Tier-1 Baseline becomes tiny (~1,000 LOC) because it shares `0030.001`'s VM-wide PIC/call/op stubs and internal register ABI directly with Tier-2.
2. Tier-2 SSA immediately drops from 80–127× code bloat and 43 ms compile time down to `<10×` and `<1.5 ms`, unlocking `nextToken`, `doDecodeSync`, `renderElement`, and `executeQuerySpec`.
3. Every single sub-RFC is independently testable, respects the 1,500-line file cap, keeps `#[cfg(feature = "jit")]` at 0B default-build overhead, preserves strict W^X and exact `--step-fuel` determinism, and moves the needle monotonically from **564 ms → <290 ms**.
