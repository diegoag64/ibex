# Panel Review — LLP 0030.000–0030.004 (Pass 2, Blind)

- **Seat:** Seat 5 (wt 5) — Grok (`grok -p -m grok-4.7 --effort xhigh`)
- **Date:** 2026-12-11
- **Target:** `llp/0030.000`–`0030.004` (Pass 2 revised)
- **Verbatim output:**

---

I'll review the revised LLP 0030 series against the SSA and VM code only, and report load-bearing issues that still remain.The five revised RFCs are in place. I'll read each contract and check it against the SSA and VM sources.The revisions are specific enough to check against frame layout, exits, calls, and OSR. I'll verify those contracts in the VM and SSA sources.**Overall: REVISE**

| Sub-RFC | Verdict |
|---|---|
| `0030.000` | **REVISE** |
| `0030.001` | **REVISE** |
| `0030.002` | **REVISE** |
| `0030.003` | **REVISE** |
| `0030.004` | **APPROVE WITH MINOR REVISIONS** |

`ALLOC_FP = xmm0..xmm13` (`x86_64.rs:49-64`), the upward `jit_root_sp` window (`x86_64.rs:269-279`), and `slot < (meta >> 16)` as `inline_cap` (`cell.rs:176-195`) match the tree. Five contract bugs are still load-bearing.

### 1. `0030.003` — OSR re-enters itself on deopt

`ibex_jit_deopt_to_interp` sets `entry_fp = fp` and calls `enter_c_dispatch` on that same frame (`jit_rt.rs:127-133`). `L_osr_dispatch` sits inside `L_refill_budget` (`dispatch.c:1185-1192`). A deopt back to the loop header runs that refill again. The trigger fires on every taken backedge once `ibex_slow_budget` returns a positive grant, and it never reads `jit_depth`. The outer OSR has already incremented `jit_depth`, so the nested refill calls `osr_fn` again. A guard that fails at the header recurses: OSR, deopt, interpreter backedge, OSR. That grows the C stack without a bound.

Two holes in the same return/throw contract:

- A JIT `Return` publishes the value only through `*out_ret` (`x86_64.rs:590-596`). `OP_RET` loads `regs[ip[1]]` (`dispatch_call.inc.c:8-9`). `goto L_osr_ret_value` without `ret_v = osr_ret` returns a stale register. Derived-constructor coercion has to see that same `osr_ret`.
- `caller_ip = saved_ip - call_len` is wrong for frames the direct-call stub built. That stub writes `num_regs|dst` as a `u32` and leaves `call_len` at 0 (`x86_64_call.rs:231-236`). `ibex_slow_throw` uses a 1-byte fallback when `call_len == 0` (`slow_calls.rs:580-585`). The OSR snippet does not. `0030.002`'s lean call does not store `call_len` either.

### 2. `0030.002` — inline `Pic4` hit path uses the wrong `SmallValue` tags

`value_core.rs:56-64`: object is tag 0, string is 1, bigint is 2, boxed double is 3, SMI is 4, cell is 5, immediate is 7. §2.3 says SMI is `sv & 7 == 0` and object/string is `sv & 7 == 1 | 2`. Tag 0 is an object pointer. In C, `sv & 7 == 1 | 2` is `(sv & 0) | 2`, which is always 2. An inline hit written from that paragraph mis-decodes every slot. The `slot < (obj_meta >> 16)` receiver check is the right `inline_cap` test.

### 3. `0030.001` / `0030.002` — `has_ta_cache` is placed on `this`

The live frame (`x86_64.rs:66-80`) is:

- `[rbp-72]` `OFF_TMP_OUT`
- `[rbp-80]` `this_val`
- `[rbp-88..-144]` eight direct-call argument slots
- TypedArray cache at `OFF_TA_CACHE_0 = -176`
- spills at `OFF_SPILL_BASE = -256`

Both RFCs store `has_ta_cache` at `[rbp-80]` and have the shared stub zero four cache slots from that byte. That byte is `this`. The direct-call stub still loads `this` from `[rbp + OFF_TMP_OUT - 8]` (`x86_64_call.rs:68-69` and `226`). `lea rsp, [rbp-40]` matches the prologue (five callee-saved pushes, then `sub rsp, frame_bytes`) and can stay. The flag needs a free byte, and invalidation has to keep using `OFF_TA_CACHE_0`.

### 4. `0030.000` — every `CallBuiltin` budget pause is treated as a local re-execute

`resume_with_fuel` continues one tuple: `vm->fp`, `cur_ip`, `paused_regs`, `paused_ics` (`fuel.rs:680-695`). §2.2.1 says every `CallBuiltin` `DISPATCH_BUDGET` flushes the caller, sets `paused_regs = fp->regs` and `cur_ip = code + bc_pc`, and re-executes the opcode.

That is right when the builtin charges fuel and returns before it mutates. `CopyDataProperties`'s object fast path does that (`builtins.rs:1061-1086`). The same builtin's slow path (`builtins.rs:1097-1129`) calls `get_prop_result` after some properties are already defined. `ForInKeys`, `ObjectRest`, and `Reflect.get` are in the same widened set and can pause inside a callee. Overwriting `paused_*` drops that frame and runs the builtin again on top of the partial writes. `0030.001`'s `CalleeBudgetPause` is the rule that fits: materialize the caller, and leave `vm->fp`, `paused_*`, and `cur_ip` alone when the callee already owns the pause.

### 5. `0030.003` / `0030.004` — iterator index, kind, and epoch are SMIs

`ibex_try_iter_next_raw` (`dispatch_fast_w21.c:969-1017`) stores `isl[1]` (index), `isl[2]` (kind), and `isl[3]` (`it_ep`) as `(n << 3) | STAG_SMI`. `Map.keys` is kind 4, so the word in `isl[2]` is 36, and the index is `kind_sv >> 3` after a `STAG_SMI` check. Both RFCs describe `isl[2] = kind_raw` with `kind_raw == 4` and a raw index. A walk that uses those words as integers misses every iterator, or it indexes off the entry array. The epoch reset, stride 2, `SV_EMPTY` skip, and 64-tombstone bailout match that function. Untag the three slots the same way.

`0030.004`'s other gates match the tree: `ibex_try_object_assign_fast` already covers overflow and a non-empty destination, read-only spread must not copy `shape_id`, and `Array.prototype.at` already has a C fast path that `Q("at", ...)` does not reach because of the rest-array plus `.call`/`.apply` wrapper (`dispatch_native.c:269-298`). The SMI line is the remaining contract fix there.
