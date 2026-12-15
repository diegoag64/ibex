# Blind panel review of LLP 0031.000 and LLP 0031.001, pass 1

- Reviewer — fable, claude-fable-5-2 via Claude Code CLI, xhigh (Anthropic)
- Date — 2026-12-14
- Method — independent read-only review of the supplied text. The author ran the same prompt for all three seats.
- Prompt SHA-256 — 949964444c2fb6a62b3f08d461b72984f25856851faea604c76f7824400c196b
- Redactions — none. Verbatim response follows.

---

# Review: LLP 0031.000 and 0031.001

## Verdicts

- **0031.000: proceed after refinement.** Confidence 0.75 in the direction, about 0.6 that it clears its gates.
- **0031.001: hold, do not withdraw.** Implement only after 0031.000 passes and the cheaper ceiling in issue 2 is positive. Confidence 0.6 in this verdict, about 0.4 that it clears its gates.

There is no material reason to withdraw either now.

## Fundamental issues

1. **0031.000: representation becomes non-canonical state.**
   - The counter "may suppress or hasten a check" after restore, and promotion waits on nursery free space. A restored VM and an uninterrupted one can therefore hold the same array in different kinds and then allocate differently.
   - Fuel is unchanged, but GC timing, later snapshot bytes, host-visible backing kind and any charged heap-limit failure can diverge. The RFC concedes that allocation history changes without saying whether that is observable.
   - Either make the trigger a pure function of execution history (canonical counter across restore, deterministic postponement rule), or state and test that nothing in the determinism contract depends on kind.
   - Separately, an in-bounds overwrite could previously move storage but not change its kind. Enumerate every consumer that carries a kind assumption across a store (AOT loops, runtime builtins, host handles), because tests alone will not find a missed one.

2. **0031.001: the ceiling measures a different loop.**
   - The 185→93 ms result came from a rewrite with an integer bound and indices derived from the counter. The proposed shape keeps independent in-body increments under `<=` against an unconstrained cell.
   - The existing emitter's range reasoning presumably follows from counter-derived indices. Here each induction register needs its own bounds and overflow treatment, and `<=` with a counter that no access constrains can overflow.
   - Per-iteration guards erode the gain, and new induction analysis is the second loop implementation the RFC forbids.
   - Before building recognition and exits, hand-edit the emitted C for the unchanged sweep with exactly the guards required. Continue only if that clears 10% with margin.

3. **0031.000: the trigger fits the solver's idiom, not the measured cost.**
   - The parent shows packed values cost the same as holey (368 vs 367 ms), so the cost is boxing, not holes. Yet only overwrites on HoleyValues count.
   - Packed value backings, arrays first-filled with doubles and integer-valued stores earn nothing. Lookup tables are the common first-fill case; I believe fft.js's trig table is one, which should be verified.
   - The fft.js result may then hinge on harness incidentals, and unpromoted tables will fail 0031.001's packed-only entry guard.
   - Count boxed-double stores into any ordinary values backing, keep one scan per backing, and report per-array promotion coverage for both workloads.

4. **0031.001: the second workload is not independent.**
   - 0031.000 is checked on unmodified third-party code, but `chart` was written to match the recognizer and will pass.
   - Substitute unmodified code, or count `loop_unspecialized`→`typed_numeric` flips across sources not written for this RFC. Otherwise judge it as a single-function optimization against its code budget.
   - Attribute the 12.6% loss of the rewritten sweep on the original layout (292.59→329.39 ms): is it source cost or failed-guard fallback?
   - Promotion will leave many arrays unpromoted, so require neutrality on failed entries.

5. **0031.000: break-even is gated only on the favourable case.**
   - Eight hot updates amortize almost any conversion cost. State budgets for the adverse cases: an array promoted just before it dies, and promote/demote cycling.
   - A demoted backing may earn a new scan indefinitely. Marking demotion-created backings as spent bounds this simply.
   - The 32,768 cap is a cliff: a 256² grid gets nothing. Measure the pause at the cap, then justify or raise it.

## Decision

Proceed with 0031.000 after addressing issues 1, 3 and 5. Hold 0031.001 behind 0031.000's result and the hand-edited ceiling. Overall confidence: 0.7.
