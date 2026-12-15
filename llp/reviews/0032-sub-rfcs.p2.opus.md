# Panel Review — LLP 0030.000–0030.004 (Pass 2, Blind)

- **Seat:** Seat 4 (wt 4) — Opus (`claude -p --model opus --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0030.000`–`0030.004` (Pass 2 revised)
- **Verbatim output:**

---

I checked the revised series against `crates/ibex-ssa/src` and `crates/ibex-vm/src`. Overall the direction holds; five load-bearing issues remain, and none of them needs a direction change.

## Verdicts

| RFC | Verdict |
|---|---|
| **0030.000** | **APPROVE WITH MINOR REVISIONS** (issues 2, 3, 5) |
| **0030.001** | **REVISE, narrowly.** §2.1 and §2.2 are approved; §2.3 needs issues 1 and 4 settled before it is built |
| **0030.002** | **APPROVE WITH MINOR REVISIONS** (shares issues 1 and 4) |
| **0030.003** | **APPROVE** |
| **0030.004** | **APPROVE** |
| **Overall** | **APPROVE WITH MINOR REVISIONS** |

**Pass 1 fixes that check out against the code:**
- **0030.001 registers and teardown:** `ALLOC_GP` and `ALLOC_FP = xmm0..xmm13` match `x86_64.rs:48-64`. The prologue pushes the 5 callee-saved registers, so `lea rsp,[rbp-40]` tears down correctly.
- **Root-stack length sync:** `jit_root_active_len` can be synced in `sync_heap_from_state()`, because `Vm::alloc_gc` calls that function first.
- **Inline-capacity check:** the interpreter's `inline_read_own_slot` and the JIT's `GuardObjShape{min_inline_cap}` both check inline capacity. Own-inline PIC entries store epoch 0, so the `kind_epoch == PIC_OWN_INLINE` comparison is valid.
- **`CallBuiltin` resume point:** `dispatch.c` does re-run `CallBuiltin` at `ip` after a fuel pause (`PREP_SLOW` + `CHECK_SLOW_STATUS`), as the RFC assumes.
- **OSR return path:** the `OP_RET` tail fits `L_osr_ret_value`.
- **`Map.keys()` and spread:** the iterator layout and invariants match `dispatch_fast_w21.c`. `CopyDataProperties` (argc 2) already goes through `ibex_try_object_assign_fast`.

## Remaining issues

**1. Who clears the per-frame TypedArray cache is unresolved, and the proposed flag slot is already in use (0030.001 §2.3, 0030.002 §2.2.1).**
- **The open question:** today every caller clears its 4-entry TypedArray cache right after each helper call (`x86_64.rs:519`). Once helper calls move inside shared stubs, that clearing goes away, and §2.3 leaves the replacement undecided ("`ta_cache_valid_flag` or `uses_ta_cache` bit? Even cleaner: …").
- **The slot collision:** both RFCs put a `has_ta_cache` flag at `[rbp-80]`. That slot (`OFF_TMP_OUT-8`) is live scratch for `tv`/`arr_off` in at least 10 emit sites (`x86_64_alloc.rs:43,68,713,1155,1168`, `x86_64_call.rs:~589`).
- **What goes wrong:** 0030.002 also shrinks the frame by 96 B when there is no cache.
  - If the stub reads a nonzero value from that slot, it zeroes `[rbp-176..-248]`, which are now spill slots, so spilled values are silently corrupted.
  - If it reads zero, the cache is never cleared, and a stale `data_ptr` survives a GC that moved the data.
- **Fix:** shared stubs must never write to the caller's frame. Either have the stub return a "took the slow path" bit and let callers that use the cache clear it in cold code, or validate cache entries against a `vm` GC counter.

**2. New fuel-pause flushes in 0030.000 write `undefined` for sunk objects.**
- **Mechanism:**
  - `sink.rs:96` only treats `Call`/`CallProp` deopt states as escaping.
  - `VirtualObj` gets no register or stack location (`lir.rs:423`).
  - The current flush loop (`x86_64_call.rs:624`) calls `materialize_val_to_scr0` → `load_gp`, which returns `undefined` for a value with no location (`x86_64.rs:326`).
- **Effect:** 0030.000 adds budget-pause flushes to `CallBuiltinOp` and to `GetById` when it calls a getter. 0030.000 lands before 0030.001's two-phase materializer, so a sunk object literal that is live across either op resumes as `undefined`.
- **Fix:** in 0030.000, treat every op with a pausable flush as escaping in `sink.rs` (`CallBuiltinOp`, `GetById`/`PutById`, `DefineOwn`, `Construct`). Alternatively, gate those flushes on 0030.001's handler.

**3. The "flush and re-run at `bc_pc`" contract for `CallBuiltin` sits on status handling that has holes (0030.000 §2.2.1, 0030.001 §2.2).**
- **(a) Spread wrapper re-runs the builtin:** in `ibex_jit_call_builtin` (`dispatch_fast_w25.c:997` → `1006`), when the `ArrayAppendIterable` (411) generator path returns `ak==2` (threw, OOM, or out of fuel, with `vm->status` already set), the code falls through and runs the builtin again via `ibex_slow_call_builtin`. `dispatch_call.inc.c:331` returns immediately in the same case. Fix: return when `ak==2`, and add a test that pauses and throws during generator spread.
- **(b) Generic helpers still return without flushing:** `emit_check_vm_status_after_helper` (`x86_64.rs:192`) returns an out-of-fuel status from any generic helper without flushing registers or setting `cur_ip`. Affected helpers include `SlowGetById`/`SlowPutById` calling getters or setters, and the new `DefineOwn`. Make 0030.001's `LocalBudgetPause` the single route for every non-OK, non-throw helper status, rather than fixing ops one at a time.

**4. Arm A has no shared stub page (0030.001 §2.3, 0030.002 §2.3).**
- `vm->jit_stubs` is `#[cfg(feature="jit")]` and allocated RW→RX at `install_runtime_jit`. Only `jit_helpers` exists without the `jit` feature (`abi.rs:726` vs `:729`).
- 0030.002's inline PIC miss path hard-codes `call [r12 + VM_OFF_JIT_STUBS + …]`, which Arm A `.o` output (`driver_obj.rs`) cannot use.
- Either declare §2.3 Arm-B-only and keep per-function stubs for Arm A, or have `driver_obj` emit a linked stub section. This choice changes the "~550 lines deleted" claim and the file-cap plan.

**5. Running out of fuel at an inlined call counts as a speculation deopt (0030.000 §2.3).**
- When `ChargeCallFuel` runs out under bounded fuel, it exits through the deopt stub (`x86_64.rs:1080`).
- `ibex_jit_deopt_to_interp` counts every deopt toward eviction, whatever the cause.
- 0030.003 adds more `ChargeCallFuel` sites (getter inlining, 2-way callbacks). Under `--fuel` or `--step-fuel`, functions get evicted or permanently banned for budget reasons. That breaks 0030.000's "never count budget pauses" rule and skews the step-fuel tests.
- Fix: give fuel exhaustion its own exit reason, or route it through `LocalBudgetPause` at `call_pc`, which is exact because all guards come before the charge.

**Minor, non-blocking:**
- `ibex_try_define_own_fast` doesn't exist; the actual fast path is `ibex_try_create_data_prop_fast`.
- `ibex_aot_enter_interp_prepared` is declared `static inline` but is called from JIT code, so it needs an exported symbol and a `JitHelperId` (`JIT_HELPER_COUNT` is 54).
- The `x86_64.rs:1096/1412` `args.len() <= 8` checks also need widening for wide calls.
