# Blind panel review of LLP 0031, pass 2

- Reviewer — opus, claude-opus-5-5 via Claude Code CLI, xhigh (Anthropic), substituting for Neon because the OpenRouter key was unavailable
- Date — 2026-12-14
- Method — independent read-only review of the supplied text. The author ran the same prompt for all three seats.
- Prompt SHA-256 — 976b9061afc6907e45e5ea1160c9110dfe1cc0eaba301a5be4baf0ed9f8ef2b1
- Redactions — none. Verbatim response follows.

---

**Decision: Proceed to experimental sub-RFCs, with the revisions below. Confidence: 0.7.**

Most of the scope is sound. JSON prediction and cold-cache deferral are closed on evidence, the case against holey doubles is solid, and each experiment has withdrawal criteria. The arithmetic checks out: the 62% log share, the 1.29× residual, 101,400 doubles and 655,360 iterations. Five fundamental issues remain.

1. **The loop experiment targets the tier that already wins.** With packed doubles, the solver is near parity interpreted (282 vs Hermes 280 ms) and well ahead under AOT (185 ms).
   - Once arrays are fixed, extending AOT to captured-limit loops adds speed beyond the target. It does nothing for the interpreter, which is where the solver remains about 1.0×.
   - The other measured miss is the interpreted counted loop at 1.26×. Its loop header looks the same: load a cell, compare with `<=`, `IncDec`.
   - The required second result outside the solver probably doesn't exist. Crypto's `am3` counts down, and this extension doesn't cover descending loops.
   - **Instead:** Run the array experiment first. Make the AOT loop sub-RFC depend on that result, and commit in advance to withdraw it if no named second workload qualifies. Profile the interpreter loop header as its own item, because it affects both misses.

2. **Promotion cost decides break-even, and its trigger isn't specified.** The 23% (interpreter) and 37% (AOT) gains are upper bounds that assume zero tracking cost.
   - The only canonical pre-sized arrays, in J1 and J4, hold objects. Any per-store bookkeeping for density or numeric contents taxes exactly the workloads that can never benefit.
   - **Instead:** The sub-RFC should fix the trigger before implementation:
     - At most one scan per array, with a sticky failure bit.
     - No added work when non-numbers are stored.
     - Kind changes only at points where AOT and inline-cache code already recheck kind, never at allocation or GC points.
     - No allocation where a store previously couldn't allocate, so failure behavior doesn't change.
     - Exclude pinned and Rust-shared storage.

3. **The "independent" workload isn't independent yet.** Neither the canonical set nor the dashboard creates pre-sized numeric arrays. A time-series workload written after seeing these results will pass by design.
   - **Instead:** Register it before implementation: its source (preferably existing external code), size, expected element kinds and thresholds.
   - If no real workload qualifies, say openly that adoption rests on parity with Hermes on a published benchmark, and size the code budget to match.

4. **The gates don't add up across experiments and aren't tied to the Hermes ceiling.**
   - Each experiment may lose 5% and add 8 KiB runtime / 32 KiB generated text. Together that allows about 10% loss and double the text.
   - A 5% loss tolerance would also accept a worse counted-loop miss, which is already over Hermes.
   - **Instead:**
     - Make the size and regression budgets cumulative across the whole LLP.
     - Forbid any reproducible loss on a workload that is already over Hermes or within noise of it.
     - State the solver goal as ≤ Hermes in each tier, alongside the 10% gate.
     - To keep the work bounded, allow each sub-RFC one implementation and one tuning revision before the adopt-or-withdraw decision.

5. **The measurements use different toolchains.**
   - The opportunity numbers used GCC 15.3, while the Hermes comparison used Clang 18.
   - The Chamois table doesn't give the Ibex revision.
   - AOT numeric loops are sensitive to the C compiler, so a gate could pass or fail because of the toolchain rather than the change.
   - **Instead:** Pin one shipping toolchain and one Ibex revision. Measure paired A/A noise per workload under that setup, and rerun the controls there before judging any gate.
