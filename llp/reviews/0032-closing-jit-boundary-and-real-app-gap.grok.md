# Panel Brainstorm — LLP 0030 (Pass 1, Blind)

- **Seat:** Seat 5 (wt 5) — Grok (`grok -p -m grok-4.7 --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0030-closing-jit-boundary-and-real-app-gap.research.md`
- **Verbatim output:**

---

I'll read LLP 0030 and the JIT/VM call-boundary code first, then check the rules and the mechanisms that actually sit on the 564 ms path.The research note's call-boundary story is specific enough to check against the emitters. I'll read the stub, farcode, and dispatch paths next and look for where the 40 ns and the code bloat actually come from.The 265 ms gap is mostly the interpreter and the runtime, not the JIT→INT trampoline. The optimizing JIT has already taken the numeric wins it is good at (624 → 564 ms). On the remaining apps it is slower than `dispatch.c` at the operations those apps actually execute, so the profitability gate correctly refuses them. Fixing the trampoline and adding a baseline tier does not get this suite under 300 ms.

Honest landing zone for the work below: about **450–510 ms** internal on the 10-app total. Beating Node's 377 ms is possible if the high end lands and the in-flight async driver takes the `async-sse` 8 ms. Beating Bun's 299 ms is a later project, and only after a microbenchmark shows a JIT property load and a monomorphic call at least 1.5× faster than the handlers already in `dispatch.c`.

## 1. Diagnosis

**The scoreboard already separates the two problems.** `--jit` gained 60 ms, almost all of it in `search-etl-minisearch` (105 → 71) and `spatial-delaunay-rbush` (66 → 42), plus 9 ms in protocols. The other seven apps move by −2 to +1 ms. Their entire gap to Bun (prettier 75, react-ssr 30, graphql 24, postcss 23, react-tsx 8, async 8) exists with the JIT off. A faster trampoline cannot move an app whose hot code never leaves `ibex_dispatch_enter`.

**The 40 ns "JIT→INT penalty" is the full call, and the interpreter already pays 26 ns of it.** The controlled loop is 20 ms vs 13 ms at 500,000 calls, so the JIT-only delta is **14 ns**, not 40. Both paths write a 64-byte `CallFrame` (`abi.rs` `CallFrame`, `SIZE_CALL_FRAME`) and clear `nr[argc..nregs]`. `INT→INT` then stays inside the one computed-goto frame: `TRY_CALL_CLOSURE` sets `fp`/`regs`/`ics` and `NEXT_AT` (`dispatch.c` around 1014–1057). `JIT→INT` misses `direct_call_stub` (`x86_64_call.rs` 88–134, `SCR1 = 0`), falls into `ibex_aot_compact_call_noleaf` (`dispatch_aot_helpers.c` 727–831), which re-checks `cfm->code` and then calls Rust `ibex_aot_dispatch_interpreted` (`aot_rt.rs` 472–499). That Rust entry takes a `SlowEntryGuard`, calls `ensure_verified` again, and only then calls `ibex_dispatch_enter` (`dispatch.c` 1124). The 776-byte `sub $0x308, %rsp` is that function's prologue. It is paid once per entry, which is why a tiny leaf looks awful and a 100-opcode callee does not. You cannot add a "lean" second entry to the same function: the locals at `dispatch.c` 1132–1146, and everything the includes add, are one frame. A trampoline that jumps into the middle of it will break on the next compiler change and will not match `INT→INT`.

**`JIT→JIT` at 26 ns is the same floor as `INT→INT`, and the stub is fatter than the note says, in a different way.** `emit_save_alloc_caller_gprs` (`x86_64.rs` 464–487) spills four GPRs (`r8,r9,r10,rcx`) plus only the XMMs this function actually uses. It does not spill 16 GPRs. The real cost is that the shared stub (`x86_64_call.rs` 88–452, emitted into the hot section) re-validates the closure, probes `jit_fns`, checks depth, ctor, fuel, and both stack limits, copies args one by one, fills the rest of the register file, writes the whole `CallFrame`, bumps `jit_depth`, then does that spill and an indirect `call`. The callee prologue (`x86_64.rs` 228–284) pushes six callee-saved registers, reloads `vm`/`fp`/`cage`/`funcs[fn_id]`, and writes `ETAG_UNDEFINED` into every root slot. The return path in the interpreter is a handful of loads and `NEXT_AT` (`dispatch_call.inc.c` 8–42). The JIT return is a real epilogue. Bun's 2 ns is a monomorphic direct call, usually inlined, with no frame. Keeping this `CallFrame` ABI, which deopt, exceptions, GC, and `--step-fuel` all read, puts a floor near 10–15 ns even after the stub is slimmed. It does not put a floor near 2 ns.

**The inlined 18 ns/iter number is not a JIT ALU floor.** The note already says `fn#6` stayed 2.4 KiB, so the leaf was not inlined. The inliner only takes small acyclic leaves (`build_inline_cfg.rs`: 24 sites, 48 insts, 160 bytes) and charges a `GuardClosureFn` that deopts the caller if the identity changes. Numeric loops are the tier that already works.

**Force-compile losses are eviction and helper-shaped fast paths, not five missing opcodes.**

- `CallBuiltinOp` already exists (`hir.rs`). `build.rs` 1362–1380 only emits it for `BID_ARRAY_APPEND_ITERABLE` and `BID_IS_FAST_ARRAY`. `CopyDataProperties` (574) and `RegExpLitTest` (410) fall into the `_` arm at 1382 and become `Terminator::Deopt`. Both already have C fast paths (`dispatch_fast_extra.c` around 903, `dispatch_coll.c` around 724 and 1004). This is a match-arm hole.
- `NewCell` is real: it is not a match arm, so `Qr` deopts at `pc=2` and `is_hir_worth_compiling` (`build_cfg.rs` 794) then rejects a block-0 deopt. Fixing it exposes the next deopt (`CopyDataProperties` inside `Qr`). It is not 12.9% of prettier.
- String `GetByVal` is already in the hot stub for inline ASCII and slices of inline ASCII (`x86_64_stubs.rs` 512–561), and the generic miss calls `SlowGetByVal` without treating a successful slow result as a deopt (`x86_64_mem.rs` 726–784). `createPath`'s deopt at `pc=98` is the speculative path: `known_ascii_str` is set only for entry registers in `snap.param_ascii_strs` that are never written (`build.rs` 201–205, `snapshot.rs` 267–278). A Map key is neither. `GuardInlineAsciiStr` then deopts, and the status check on the slow helper (`emit_check_vm_status_after_helper`) turns a heap string or a non-interned byte into a deopt.
- `argc > 8` is one site in `renderElement`. The emitter already has the >8 path (`x86_64_call.rs` 570). The builder refuses it (`build.rs` 1050). Irrelevant to the suite until that function is cheap to compile, which it is not (43 ms, 560 KiB).
- Polymorphic `GetById` already has `LoadObjSlotPoly2` (`build.rs` 743). Thirty AST `.type` shapes do not fit in two. The mono path (`build.rs` 710–722) is `GuardObjShape` → deopt. `ibex_jit_deopt_to_interp` (`jit_rt.rs` 138–162) evicts the **whole function** after a handful of deopts, allows one recompile, then sets hotness to `u16::MAX` forever. That is why the ONLY_FN column is +0 or a regression at "10 deopts". The Pic4 stub that should have been the miss path is already implemented (`emit_get_by_id_shared_stub` in `x86_64_dv.rs`, called from `x86_64_mem.rs` 913–940).

**Compiling more functions with today's fast path loses to the interpreter, and the gate is right to refuse them.** `L_get_by_id_body` (`dispatch_shared.inc.c` 335–370) does the tag check, the 4-entry PIC, and the slot load inline, then `NEXT_AT`. The JIT hit path is `call get_by_id_stub`, and that stub also contains the string/array/set/map/weakmap/regexp probes (`x86_64_dv.rs` 841+), so it is large and it is in the hot section. `nextToken`'s steady state of 44 → 39 ms (1.13×) is what "same helpers, plus a call, plus compile" actually delivers. `doDecodeSync` regresses because its 62 `CallProp`s become JIT→INT. `quick_profitability_precheck` and `is_hir_worth_compiling` (`build_cfg.rs` 142–230 and 935–970) encode that measurement. Opening the gate without changing the fast path replays the ONLY_FN table.

**Fuel percent is the wrong weight for ranking.** Fuel decrements on calls and backedges (`dispatch.c` 1056, `dispatch_shared.inc.c` backedge sites, `x86_64.rs` 658–669), not on `GetById`. `z3` at 7.6% and `at3` at 12.6% are call-heavy wrappers. A tight property loop with few backedges is underweighted. `--cpu-profile` has the opposite bias; the note's own `Symbol()` example (9.5% of samples, ~0 ms) should be applied to `CopyDataProperties` at 2.4% and `Array.sort` at 12.4% before anyone rewrites them.

**OSR is real and smaller than the note claims.** Hotness ticks only in `IBEX_JIT_MAYBE_CALL` (`dispatch.c` 999–1008) and in `aot_compact_call_finish`. A function called once never compiles. `Delaunay.update` is already not a 31 ms interpreted blob: that phase is 31 → 18 with the current JIT, against Bun's 9. Compiling `update` itself costs 9.7 ms and it runs once. On a one-shot run that is about zero until compile is under a millisecond. The leftover spatial gap is `_step` (guard not hoisted, boxed compare) and `quickselect` (two compare targets, empty `callee_ic_hints`), roughly 6–12 ms, not 24.

**Code bloat is a one-shot tax, not the reason prettier is at 165.** `renderElement` at 43 ms / 560 KiB must never be SSA-compiled. `nextToken` at 4–5 ms compile for a 5 ms steady-state win is a tie on this harness. The farcode is per-deopt materialization of every live bytecode register (`x86_64_stubs.rs` 895–977), and `mk_deopt` runs at every guard. A side table can cut that. It will not make `GetById`-heavy code 2× faster than `dispatch.c`. SSA compile time is also not 100% emission: cutting bytes 10× does not cut `nextToken` from 5 ms to 0.5 ms.

## 2. Proposals, by milliseconds per unit of complexity

Ranges are one-shot internal milliseconds on this suite, stacked, not summed. Overlap is large. Together I expect **50–110 ms**, so **564 → about 450–510**.

**P1. Stop evicting the function. Widen the arms that already exist.** Complexity: low. Direct gain: **10–25 ms**, mostly minisearch and the prettier functions that currently die at the first opcode. This is the highest ROI because every later number is noise while one polymorphic site deletes the code.

- `GuardObjShape`, `GuardInlineAsciiStr`, and `LoadObjSlotPoly2` miss into the existing `get_by_id_stub` / `GetByVal` slow path. They do not call `DeoptToInterp`.
- `jit_rt.rs` 138–162: a shape or string-guard miss does not increment the eviction counter. Evict on real bailouts only (unsupported op, stack overflow, a throw the JIT cannot resume).
- `build.rs` 1362: `CallBuiltinOp` for every builtin the C fast paths already implement, including 574 and 410, `argc <= 4`, and a non-OK status is a slow path, not a function deopt.
- `NewCell` lowers through the same allocation helper family as `NewClosure` / `AllocObj`.
- Leave the `argc <= 8` builder guard alone until `renderElement` is cheap. The emitter already handles it.

**P2. Inline the PIC hit in the caller. Keep the stub for the miss.** Complexity: medium. Gain: **15–35 ms** once P1 lets property-heavy functions stay compiled. This is the only change that can make JIT `GetById` faster than `L_get_by_id_body`.

The hot sequence is the interpreter's hit path, copied: object tag, `shape_id` compare against `entries[0]`, then `[1]`, `[2]`, `[3]`, inline slot load, `unpack_sv` only when the small-value is not already a pointer. The 5-byte `call_rel` stays for proto, getter, megamorphic, and exotic cells. Do the same for a monomorphic `PutById` and for `ArrayPush` of a packed array. `Poly2` stays as a hint, not as the fallback.

**P3. Slim the monomorphic JIT→JIT call, and delete the Rust hop on JIT→INT.** Complexity: medium. Gain: **10–25 ms**, concentrated in protocols and graphql, and only after those callees are actually compiled. `x86_64_call.rs` is already at the line cap; this is a new file.

- Known `cfid` with a non-null `jit_fns[cfid]`: fuel decrement, the frame stores the interpreter already does, copy the live args, `call` the pointer. Spill the four allocatable GPRs only if this site has one live. Do not call the 400-instruction stub. Do not invent a register ABI. Deopt and `--step-fuel` still need `CallFrame` and the fuel decrement (`x86_64.rs` 666–669 is already two instructions; leave it).
- `aot_compact_call_finish` already proved `cfm->code != NULL` (`dispatch_aot_helpers.c` 757). Call `ibex_dispatch_enter` from that C function. Keep `ibex_aot_dispatch_interpreted` for the verify-failure path only. That is the entire JIT→INT project. Expected result: 40 ns → about 30 ns, not 26, because the prologue of `ibex_dispatch_enter` remains.

**P4. Make one-shot compile cheaper than the steady-state win, and inline only the tiny monomorphic leaves.** Complexity: medium-high. Gain: **15–30 ms** (protocols encode/decode, postcss `nextToken`, a few graphql calls).

- One shared deopt trampoline and a packed side table of `(bc_reg, val)` descriptors. `emit_all_deopt_stubs` stops emitting a materialization block per live register per PC. Target: `nextToken` compile from 4–5 ms to about 1–2 ms, `doDecodeSync` from ~8 ms to under 3 ms. A 10× byte cut will not produce a 10× time cut.
- Hard abandon: if HIR instructions or a farcode estimate cross a fixed cap, decline before regalloc. `renderElement` (1,221 insts, 43 ms) and `visit` (113 KiB, +6 ms) never enter emission.
- Raise inlining only for callees of ≤16 instructions with no calls (`readU8`, `complete`, `top`, `stateIsMapKey`, `writeU8`, `encodeNumber`). The current cap of 24 sites × 48 insts (`build_inline_cfg.rs` 38, `build_inline_helpers.rs` 716–717) either refuses `doDecodeSync`'s 62 calls or blows the caller up. Do not lift the cap globally.
- Profitability change is narrow: a loop full of calls is acceptable when every hot callee is one of those inlineable leaves or a native fast path. It is not acceptable because "we have a baseline now."

**P5. Backedge hotness, then the two spatial holes.** Complexity: medium. Gain: **6–12 ms**, almost all in `spatial-delaunay-rbush`. Do this after P4's compile cap exists.

- Decrement `jit_hotness[fp->fn_id]` at the existing interpreter backedge fuel sites, with a threshold in the thousands so a one-shot cold loop does not compile.
- `Delaunay._step`: the preheader hoist in `prove.rs` misses `GuardTypedArray` in `bb14`. Hoist that guard and stop boxing `triangles[e] === i` into `BoxF64` + `TaggedStrictEq`.
- `quickselect`: the two targets are `compareMinX` and `compareMinY`. Inline both as guarded clones when the feedback is a 2-target set. `callee_ic_hints` being empty is the current refusal; a single monomorphic hint will never appear.

**P6. Three runtime holes, ranked by wall time after P1–P4, not by sample percent.** Complexity: medium, and independent of the JIT. Gain: **8–18 ms**.

- `for (const k of node.keys())` on the tiny radix-trie `Map`s in `createPath`. The addAll phase is 30 vs Bun's 14. An iterator allocation per node is the plausible majority of that. A non-allocating key walk in the existing Map fast path is the change.
- `WeakMap` `has`/`get`/`set` in `z3`. The get-by-id stub already recognizes `CELL_WEAKMAP` (`x86_64_dv.rs` 940–950) and then calls a native. The hit path can store the result without a frame.
- Re-measure `Array.prototype.sort` and `JSON.stringify` with wall time around the call, after minisearch's deopts are gone. The 12.4% and 6.2% samples are not yet a reason to rewrite them. `CopyDataProperties` gets the same treatment after P1; the C fast path may already be enough once it stops evicting `Qr` and `executeQuerySpec`.
- Leave the async driver in its own lane. It is the 8 ms on `async-sse`, and it is not a JIT problem.

**P7. Deferred: a template / copy-and-patch tier.** No suite estimate until a single function, emitted without SSA, runs a property-load-plus-call microbenchmark at least 1.5× faster than `dispatch.c`. Section 3 says why this is not P1.

## 3. Don't do these

**Don't build a baseline JIT that calls the same stubs.** `dispatch.c` already is a template: one copy of each opcode, PIC inlined, no compile time, no farcode, no deopt metadata. A copy-and-patch tier whose `GetById` is `call get_by_id_stub` will land at `nextToken`'s 1.13× and then lose it to compile time across prettier's hundreds of functions. Historical "baseline is 2–4×" numbers are against a bytecode switch or an interpreter without inline PICs. This interpreter has the PIC in the handler. A baseline that inlines the PIC and grows a new call ABI is a second compiler, a second fuel/GC/deopt story, and a fight with the 1,500-line cap. Prototype it only after P1–P4, against `L_get_by_id_body` and `TRY_CALL_CLOSURE`, and require the 1.5× before opening a sub-RFC.

**Don't jump into the middle of `ibex_dispatch_enter` to dodge the 776-byte frame.** The frame is the function. `INT→INT` is fast because it does not call the function. The correct JIT→INT change is the direct C call in P3, which still pays the prologue.

**Don't lower the profitability gate to "compile the hot call graph."** The ONLY_FN table is that experiment: `doDecodeSync` +3 to +4, `visit` +6, `renderElement` +43, `executeQuerySpec` +8, `ro2` +6. Opening `quick_profitability_precheck` (`build_cfg.rs` 175–180, the helper-op and call-op rejects) without P1–P4 makes the 564 ms number worse.

**Don't treat fuel percent as a budget.** Shipping `NewCell` because `Qr` is 12.9% of fuel, then `CallBuiltin(574)`, then discovering the function still calls out through the stub, is how this turns into ten waves for zero suite milliseconds.

**Don't OSR `Delaunay.update` on the current compiler.** 9.7 ms of compile, one call, phase already 18 ms with callees compiled. A backedge counter that triggers today's SSA pipeline on a 1.2–4 KiB function will show up as a regression on the one-shot harness.

**Don't special-case `renderElement`, `visit`, or prettier's top-level visitors in the SSA pipeline.** They are 80–127× expansions because every guard builds a deopt stub and every `GetById`/`Call` builds a far block. P4's abandon cap is the design. Hand-tuning 1,221-instruction functions is how `ibex-ssa` blows the line cap.

**Don't micro-optimize fuel, the root-slot zeroing loop, or XMM spill shape as a project.** The backedge check is two instructions. Root zeroing matters only once calls are under ~15 ns. `Symbol()`-style sample winners are the same trap.

**Don't change the `CallFrame` layout or drop the register-file clear to chase Bun's 2 ns.** GC scans and deopt materialization assume those slots are initialized (`x86_64_call.rs` 198–211, `aot_fill_undef_fast`). A precise "live regs only" scan is a GC project with `--fuel` and `IBEX_GC_STRESS=1` risk, and it is not in the path to 450 ms.

## 4. Sub-RFCs

Four, in this order. Each is separable, each stays inside `#[cfg(feature = "jit")]` or in C that already compiles both ways, and none of them adds a second compiler.

**`0030.000` — Deopt no longer deletes the function.** P1 only. `build.rs` match arms, guard-miss edges in the x86 emitter, eviction rule in `jit_rt.rs`. Done when `IBEX_JIT_ONLY_FN` on `Qr`, `executeQuerySpec`, `createPath`, `Df`, and `ro2` shows 0 deopts and does not regress the one-shot app time. Expected suite move: **10–25 ms**, or about 0 if those bodies are still stub-bound. Either result is the measurement P2 needs. This is first because it is small and it makes the later numbers readable.

**`0030.001` — Hit-path PIC in the caller, slim monomorphic call, no Rust hop.** P2 and P3 together. They touch the same emitter and the same call-heavy apps, and doing either alone re-measures the valley. New file for the call sequence so `x86_64_call.rs` does not cross 1,500 lines. Done when the 500,000-call probe is JIT→JIT under 16 ns and JIT→INT under 34 ns, and `doEncode` / `encodeArray` / `nextToken` keep their steady-state wins with compile included. Expected additional: **20–45 ms** if P000 left the hot functions compiled.

**`0030.002` — Side-table deopt, compile abandon cap, tiny-leaf inlining.** P4. This is what turns `nextToken`'s 5 ms steady-state win and the MsgPack cluster into one-shot wins. Done when `nextToken` and `doDecodeSync` compile in under 3 ms each, `renderElement` and `visit` are declined before regalloc, and protocols moves on the one-shot harness. Expected additional: **15–30 ms**.

**`0030.003` — Backedge hotness, `_step`, `quickselect`, and the three runtime holes.** P5 and P6. Grouped because they are the leftovers after the call graph is honest, and they are mostly `ibex-vm` plus two SSA fixes. Done when spatial's `del`+`find`+`load` phases drop without a compile spike, and minisearch `addAll` drops on a wall-time split that attributes the `Map` walk separately from the JS loop. Expected additional: **15–30 ms**.

A `0030.004` baseline tier is not in this sequence. After these four, re-read the scoreboard. If the total is still above ~450 ms, the next experiment is a throwaway emitter for one function, compared with `L_get_by_id_body` and `TRY_CALL_CLOSURE`, not a new crate.

Constraints that bind all four: `--fuel` / `--step-fuel` stay byte-identical, so every inlined call and every guard miss still decrements once, at the same program point the interpreter would have. `IBEX_GC_STRESS=1` stays on for the call-sequence change. W^X and the `0 B` default build stay as they are in `driver_jit.rs`; none of this moves code into the default build. The 1,500-line cap is already the reason `x86_64_call.rs`, `x86_64_stubs.rs`, and `build.rs` are split, so each RFC adds a file or replaces a block, and does not grow those three.
