# Panel Review — LLP 0030.000–0030.004 (Pass 2, Blind)

- **Seat:** Seat 3 (wt 3) — Astra (`codex exec -s read-only -m gpt-6.2-astra -c model_reasoning_effort=high`, RFCs inlined)
- **Date:** 2026-12-11
- **Target:** `llp/0030.000`–`0030.004` (Pass 2 revised)
- **Verbatim output:**

---

| RFC | Verdict |
|---|---|
| 0030.000 | REVISE |
| 0030.001 | REVISE |
| 0030.002 | REVISE |
| 0030.003 | REVISE |
| 0030.004 | REVISE |
| **Overall** | **REVISE** |

1. **0030.001 §2.3 — GC can invalidate saved registers before exit materialization.** The `xmm0..xmm13` snapshot and two-phase exit handler address the original materialization issue. The shared slow stub still saves registers across a `MAY_GC` call and restores their raw bits. A tagged pointer in `r8` can be stale by the time the exit handler sees it, even if GC updated a rooted copy. Require every live movable value to have a traced home across the call and reload it from that home afterward.

2. **0030.002 §2.2 — Low arity does not bound the callee’s register count.** The single `IbexAotFn` ABI and receiver `slot < inline_cap` check are explicit. But “1–4 `movdqu` stores” can initialize at most eight unused registers, and an odd tail needs an exact-width store. For `argc = 1`, `fregs = 16`, seven slots would remain uninitialized when the frame becomes GC-visible. Require an exact fill of `nr[argc..fregs]` before publishing `nxt`.

3. **0030.000 §2.2 — A builtin ID alone cannot establish that a pause is restartable.** The four exit kinds are sufficient, but generic `CallBuiltin` routes every budget return to the caller’s `bc_pc`. A builtin that pauses inside a JS getter needs the callee-owned pause state. Retrying after an observable effect can also execute it twice. Restrict local retry to builtins proven to pause before their first observable effect, and require an explicit continuation or interpreter fallback for the rest.

4. **0030.003 §2.3 — Same-frame OSR lacks a depth check at native entry.** `L_osr_dispatch` increments `jit_depth` unconditionally. If OSR deopts and nested interpretation reaches the same hot backedge, the cycle can enter another native frame each time. Check `jit_depth < IBEX_AOT_MAX_DEPTH` before invoking `osr_fn`. At the limit, continue interpreting at the already-paid loop target. Exercise repeated OSR → deopt in one activation.

5. **0030.004 §2.2 and 0030.003 §2.2 — Resetting the Map cursor to zero on rehash can repeat keys.** If the iterator yields `a` and an insertion triggers rehash while `a` remains live, restarting at slot zero can yield `a` again. Both iterator paths need a cursor that preserves logical insertion-order progress across rehash, or a fallback that can reconstruct that position. The test should assert the exact yielded sequence across a forced rehash.
