# Blind panel review of LLP 0031.000 and LLP 0031.001, pass 1

- Reviewer — opus, claude-opus-5-5 via Claude Code CLI, xhigh (Anthropic), substituting for Neon because the OpenRouter key was unavailable
- Date — 2026-12-14
- Method — independent read-only review of the supplied text. The author ran the same prompt for all three seats.
- Prompt SHA-256 — 949964444c2fb6a62b3f08d461b72984f25856851faea604c76f7824400c196b
- Redactions — none. Verbatim response follows.

---

## Verdicts

- **0031.000 (dense numeric promotion): proceed as an experiment, with two refinements. Confidence 0.75.** It targets the one measured gap against Hermes, and a controlled ceiling backs it: the interpreter goes from 367 to 282 ms against Hermes at 280. It reuses an existing array kind and adds no bytecode, fuel charges or collection points. It also has an unmodified third-party second workload. I see no material reason to withdraw it.
- **0031.001 (captured limits): keep it gated, but add a census before building. Withdraw without prototyping if the census finds no real second case. Confidence 0.6.** Its break-even rests on a ceiling that measures a different loop and on a second workload the authors wrote to fit.

## Fundamental issues

1. **The ceiling for 0031.001 measures a different loop.** The 185 → 93 ms rewrite changed four things:
   - the inclusive bound became a strict bound,
   - several incremented indices became one zero-based integer counter,
   - the indices are now computed from that counter,
   - the captured cell is gone.

   The RFC keeps `<=`, the cell reload and several `IncDec` counters, each needing its own checks, and it skips vectorization. Recognizing the shape alone may recover much less of the gain. Before implementing, find out which part of the rewrite earned the gain, for example by profiling the emitted typed loop for bounds-check hoisting, then restate the expected marginal. The inclusive bound also adds a counter-overflow edge that `<` did not have. Require a range proof or an exit that is guaranteed to fire first.

2. **0031.001 does not serve the binding target, and its second test is circular.** With packed doubles, AOT already runs at about 0.66× Hermes. The remaining gap is in the interpreter, both in this solver and in the counted-loop deficit, and this RFC cannot reach the interpreter. The chart workload was written to match the recognized shape, so a win there shows little. A cheaper, empirical test:
   - Run `--aot-report` over the canonical corpus, the dashboard and unmodified numeric libraries.
   - Count loops whose only miss is a captured limit, weighted by profiled time.

   Bundler scopes and transpiled loop closures may produce such cells, so the census might find real cases, or none. Either way, require an unmodified second workload.

3. **Promotion can thrash on mixed arrays (0031.000).** "Spent" is tracked per backing store, so the cycle of promote, demote and earn a new scan can repeat. Each cycle costs:
   - a scan,
   - a full copy,
   - a full re-boxing on demotion, on a store path that previously allocated nothing.

   Add a sticky owner flag, set when a promoted array is demoted, that suppresses further attempts. Make the late-string test periodic rather than one-shot.

4. **The trigger is not fully deterministic, and demotion adds a failure point (0031.000).** If a restored snapshot can carry an arbitrary counter value, a restored run can promote at a different store than a fresh run. That shifts allocation and GC history. If weak references, finalization or heap-limit errors can observe GC history, determinism breaks. Define the counter word deterministically on save and restore. Separately, show that re-boxing on demotion (up to 512 KiB) cannot create a heap-limit failure at a store that could not fail before.

5. **The interpreter gate falls short of the goal (0031.000).** Recovering 70% of the gain leaves the interpreter near 307 ms, about 1.10× Hermes. That is acceptable as an investment threshold. Still, report whether the delayed trigger accounts for the remainder, since the interpreter is where parity is lost.

None of these call for changing the direction of either RFC. No simpler mechanism dominates promotion, which reasonably confines its cost to the boxed-double store path. A holey-double kind remains correctly excluded.

## Decision

Implement 0031.000 after addressing issues 3 and 4. For 0031.001, run the census and the ceiling attribution first, and prototype only if both suggest the 10% marginal gate is reachable. Otherwise withdraw it and record the negative result. Overall confidence: 0.7.
