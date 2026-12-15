# Panel Review — LLP 0030.000–0030.004 (Pass 1, Blind)

- **Seat:** Seat 5 (wt 5) — Grok (`grok -p -m grok-4.7 --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0030.000`–`0030.004`
- **Verbatim output:**

---

I'll review the LLP 0030 series against the SSA, VM, and rules sources, and report only fundamental issues. Reading the research note and the five sub-RFCs first.The series leans on ABI, GC rooting, fuel parity, and a few cited line numbers. I'll check those claims against the SSA and VM sources before judging.**REVISE** overall. `0030.000` and `0030.003` are sound. `0030.001`, `0030.002`, and `0030.004` each have a load-bearing assumption that does not hold.

| Sub-RFC | Verdict |
|---|---|
| `0030.000` | **APPROVE** |
| `0030.001` | **REVISE** |
| `0030.002` | **REVISE** |
| `0030.003` | **APPROVE** |
| `0030.004` | **REVISE** |
| Overall | **REVISE** |

## 1. The shared exit snapshot names the wrong XMMs and is not a GC root (`0030.001`)

`0030.001` §2.2 snapshots 5 GPRs `[rbx, r8, r9, r10, rcx]` and 14 XMMs `[xmm2..xmm15]`, then calls `ibex_jit_handle_exit` to materialize them, including `VirtualObj` allocation.

The allocatable file is `xmm0..xmm13` (`crates/ibex-ssa/src/arch/x86_64.rs:48-64`). `xmm14` and `xmm15` are scratches (`x86_64.rs:45-46`). `xmm0` and `xmm1` are `FpReg(0)` and `FpReg(1)`. Any deopt, budget pause, or throw that holds an unboxed `f64` there resumes the interpreter with a garbage register.

The same call allocates while those values still live only in the C-stack snapshot. Minor GC is a Cheney copy (`crates/ibex-heap/src/gc.rs:738`). `VmRoots::visit_roots` updates `reg_stack` and `jit_root_stack` only (`crates/ibex-vm/src/vm_config.rs:337-350` and `:425-427`). The snapshot is not a root. Today’s stubs write `fp->regs` before `DeoptToInterp` (`crates/ibex-ssa/src/arch/x86_64_stubs.rs:909-967`). `check.rs:208-210` only proves rooting across HIR `MAY_GC` ops, and this handler is not one of those ops.

This is the single exit contract for deopt, `DISPATCH_BUDGET`, and throw. A wrong FP window breaks numeric exits with GC off. Allocation from the snapshot breaks pointer exits under `IBEX_GC_STRESS=1`.

Keep the side table. In the trampoline, copy every non-`VirtualObj` loc into `fp->regs` with no call, saving `xmm0..xmm13`. Leave `RootSlot`s under `jit_root_sp`. Allocate virtual objects only after that copy. Tear the frame down with `lea rsp, [rbp-40]`, matching the fixed prologue at `x86_64.rs:237-245`. The bitset liveness, `O(1)` use-counts, and dead-`_dlbl` deletion in the same RFC are fine.

## 2. The internal JIT entry aliases the caller’s root window and frame (`0030.002`)

`0030.002` §2.2.2 gives every function a second entry that assumes `r13 = nxt_fp` and `r15 = jit_root_sp`, pushes only `rbp`, and returns the value in `rdx`.

After the real prologue, `r13` is this function’s `fp`, and `r15` is the root-window base. The prologue loads `r15` from `vm->jit_root_sp` and then bumps that pointer by `num_root_slots * 8` (`x86_64.rs:269-279`). The caller’s `r15` is therefore the caller’s window, and `vm->jit_root_sp` is the end of it. Handing that `r15` to the callee allocates the callee’s `RootSlot`s on top of the caller’s. `lir.rs:4-8` requires every tagged pointer that lives across GC to sit in that window.

`r13` is not in the live-GPR mask. `ALLOC_GP` is only `[rbx, r8, r9, r10, rcx]` (`x86_64.rs:48`). §2.2.1 never saves the caller’s frame pointer.

`0030.001`’s shared epilogue pops `r15, r14, r13, r12, rbx` (`x86_64.rs:287-308`, same sequence at `x86_64_stubs.rs:968-977`). An internal frame that only pushed `rbp` pops five registers that were never saved.

Every JIT→JIT call and every exit from that entry corrupts the caller’s frame or its GC roots. `0030.003` OSR has to keep the C ABI entry at `x86_64.rs:4-6`.

Keep one entry. The callee loads `r15` from `vm->jit_root_sp`, bumps it, and restores `r13`, `r15`, and `rbx` on return. Save only live caller-saved GPRs and used XMMs at the call site. That half of §2.2.1 matches the machine. Drop `jit_fast_fns`.

## 3. Skipping the Rust hop leaves JIT→INT on a fresh `ibex_dispatch_enter` (`0030.002`)

`0030.002` §2.1.2 says a direct C call to `ibex_dispatch_enter` moves JIT→INT from 40 ns to 26–28 ns, in line with INT→INT, and that this is what makes `doDecodeSync`, `executeFields`, `visit`, and `at3` profitable (§2.4).

INT→INT never calls `ibex_dispatch_enter`. `TRY_CALL_CLOSURE` stores `fp`, `regs`, and `ics` and does `NEXT_AT` inside the frame that is already running (`dispatch.c:1055-1057`). The proposed path still calls `ibex_dispatch_enter` (`dispatch.c:1124`). That is the function measured with `sub $0x308, %rsp` and a 256-way computed goto. `ibex_aot_dispatch_interpreted` (`crates/ibex-vm/src/aot_rt.rs:472-494`) is a thin wrapper around that call, and `aot_compact_call_finish` has already checked `cfm->code != NULL` (`dispatch_aot_helpers.c:757`). Removing the wrapper removes a small hop. The 776-byte entry stays. §2.1.3’s frame shrink is optional and is outside this RFC’s claimed result.

§2.4 admits those callers because JIT→INT is supposed to be no worse than INT→INT. A fresh `ibex_dispatch_enter` is still more expensive than an in-frame call, so compiling a caller whose hot callees are still interpreted can still lose.

Split a leaf entry that does the `fp`/`regs`/`ics` swing without the full dispatch frame before quoting 26–28 ns. Until that exists, compile callees before callers and leave `build_cfg.rs` hostile to callers whose hot targets are still interpreted.

## 4. `Map.keys()` is not an `idx += 2` cursor (`0030.004`)

`0030.004` §2.1 Layer A inlines `IterNext` as `ent->slots[idx]` in about 14 instructions. Layer B elides the iterator with an `idx += 2` cursor “just like `MapIterator`”.

Map-keys `IterNext` (`dispatch_coll.c:492-541`, `kind_raw == 4`) uses stride 2, skips `SV_EMPTY`, sets `idx = 0` when the map’s entry epoch at `col+20` differs from the epoch saved on the iterator, and returns to the fuel-metered slow path after 64 consecutive tombstones. Each hit also allocates a 24-byte result object (`dispatch_coll.c:548-555`).

`createPath` does `get`/`set`/`delete` on the map while iterating `node.keys()` (research §5.2). Epoch reset and tombstones are the steady state of that loop. A dense `idx += 2` walk returns empty slots and, after a grow or rehash, skips or repeats keys. That is the mechanism offered for the +16 ms `addAll` gap.

Keep the existing cursor: epoch check, tombstone skip, and the 64-skip bailout to `ibex_try_iter_next`. If a wall-time measurement shows the 24-byte result object matters, elide that object in the JIT by calling this same cursor, and bail out on epoch change and long tombstone runs. The wall-time gates on `CopyDataProperties`, `Array.sort`, and `RegExp` can stand.

## `0030.000` and `0030.003`

No fundamental concerns.

`0030.000` matches the code. Other `CallBuiltin`s fall through to `Terminator::Deopt` (`build.rs:1362-1388`). `Call`/`Construct` reject `argc > 8` (`build.rs:1039`, `:1050`) while `emit_call` already has a variable buffer (`x86_64_call.rs:570`). `CompactGetById` return 2 is thrown away (`x86_64_mem.rs:973`; the helper returns the getter at `dispatch_aot_helpers.c:191`). Deopt counts toward eviction (`jit_rt.rs:138-161`). Every minor GC walks the whole `jit_root_stack` (`vm_config.rs:425`). Scanning only `[..jit_root_sp)` is safe: live JIT roots sit below that watermark.

`0030.003`’s inlining, `F64Cmp` fold, and conditional typed-array hoist are ordinary opts. The hoist is sound when the loop has no `MAY_GC` and no `WRITE_OBJ`, because a miss deopts before the loop. OSR from `L_refill_budget` (`dispatch.c:1185`) fits today’s `IbexAotFn(vm, fp, out_ret)` entry. Enter that C-ABI prologue, and run OSR only after `ibex_slow_budget` (`slow.rs:125`) returns a non-zero grant, so a real fuel or deadline pause still returns from `L_refill_budget`.
