# Blind panel review of LLP 0031, pass 1

- Reviewer — astra, gpt-6.3-astra via Codex CLI, max (OpenAI)
- Date — 2026-12-14
- Method — independent read-only review of the supplied text. The author ran the same prompt for all three seats.
- Prompt SHA-256 — a195e1d84604074beca2d5ddc7c2f520fdc45ad04519c52619a0b17f5fa45d64
- Redactions — none. Verbatim response follows.

---

**Decision — Revise and proceed with a narrower investigation. Defer sub-RFCs until the experiments establish a benefit. Confidence 94%.**

1. **Measure the gap against Hermes.** The Chamois results identify promising mechanisms but cannot establish which ones address Ibex’s performance target. Prioritize matched Hermes and Ibex boot and execution measurements on practical workloads. Use paired Ibex builds to attribute gains and report the added runtime and generated AOT code size. Defer the Chamois comparator unless it answers a question those measurements cannot resolve.

2. **Proceed with arrays, but separate density from numeric conversion.** The strongest evidence changes both properties simultaneously. Establish how much benefit comes from proving that an array has no holes before committing to numeric conversion. Measure complete array lifetimes, including short-lived arrays and unsuccessful promotion attempts. Even a single full scan can introduce arbitrarily large work into one store. Require a credible account of that cost under deterministic fuel, GC relocation and zero-copy sharing before advancing the design.

3. **Make loop specialization conditional on dynamic evidence.** Static compiler reports and a reduced example establish a missed opportunity without establishing its contribution to actual execution time. Measure hot iterations that would qualify, including how eligibility changes after array promotion. First investigate whether retaining the original mutable-bound reads captures the benefit. Require equivalent execution at fuel boundaries and after observable mutations. Defer descending loops until independently justified.

4. **Stop JSON predictor tuning on current evidence.** Both tested alternatives regress at least one workload, and the proposed nested-first-key variant lacks a demonstrated cause. Reopen only if measurements identify costly prediction collisions concentrated in those keys on representative JavaScript workloads. Validate any resulting hypothesis on held-out payloads to avoid fitting the benchmark set.

5. **Keep cold IC work measurement-only.** The six mandatory minimum records in zero-site functions account for just 384 bytes, roughly 1% of reported record storage. The larger opportunity depends on how much storage remains unused through meaningful boot milestones. Measure that alongside allocation time and subsequent execution costs before considering deferred initialization. Withdraw the experiment if the savings cannot justify additional dispatch complexity.

Array representation is the strongest candidate for an immediate controlled experiment. A successful research outcome could reasonably consist of that optimization alone, or of withdrawing every candidate if the evidence warrants it.
