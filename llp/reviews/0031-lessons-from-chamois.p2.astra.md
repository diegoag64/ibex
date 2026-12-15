# Blind panel review of LLP 0031, pass 2

- Reviewer — astra, gpt-6.3-astra via Codex CLI, max (OpenAI)
- Date — 2026-12-14
- Method — independent read-only review of the supplied text. The author ran the same prompt for all three seats.
- Prompt SHA-256 — 976b9061afc6907e45e5ea1160c9110dfe1cc0eaba301a5be4baf0ed9f8ef2b1
- Redactions — none. Verbatim response follows.

---

**Decision — Proceed to two experimental sub-RFCs, with the conditions below. Confidence 94%.** The revised LLP establishes a credible opportunity and appropriately closes the weaker leads. Both sub-RFCs should receive review before implementation. Neither experiment needs to land.

### 1. The loop experiment has an unproven break-even condition

The 222 ms attributed to `lin_solve` is inclusive. The fraction eligible for the proposed specialization remains unknown. The simpler captured-limit loops account for only 11 ms, insufficient even if eliminated entirely.

A 10% AOT improvement requires saving 29.36 ms on the original workload or approximately 18.54 ms against the packed-double control. Even if all 222 ms were eligible, the original workload requires a 13.2% reduction there before additional overhead.

The RFC should establish whether the actual pressure loop fits the proposed extension. After review, measure eligible time again with packed storage. Withdraw if reaching the threshold requires substantially broader compiler machinery. Keep descending loops and Crypto outside this experiment.

### 2. The adoption threshold and Hermes target answer different questions

| Solver tier | Reduction needed for Hermes parity | Time after 10% reduction |
|---|---:|---:|
| Interpreter | 23.81% | 330.76 ms |
| AOT | 4.64% | 264.25 ms |

The packed-double interpreter control still trails Hermes by 2.39 ms. Its extra initialization and measurement uncertainty prevent treating that result as a hard performance ceiling.

Retain 10% as a research investment threshold. Report Hermes parity independently, including any reproducible loss of existing parity smaller than the proposed 5% regression threshold.

### 3. Promotion needs a bounded cost on unsuccessful candidates

The favorable solver amortizes conversion over eight computationally expensive updates. Short-lived arrays, partial initialization and mixed values may pay costs without recovering them.

Restrict the first RFC to ordinary pre-sized arrays with a bounded proof of complete numeric initialization. Specify limits on unsuccessful work, conversion frequency and peak memory. Include short-lived and unsuccessful candidates in the experiment. Withdraw if the approach requires pervasive write-path overhead or compromises relocation, sharing, deterministic fuel or observable failure behavior.

### 4. Resolve interaction and withdrawal criteria in advance

Use the original workload in a four-arm comparison covering baseline, promotion alone, loop specialization alone and both together. Keep explicitly packed inputs as diagnostic controls.

Judge each proposed addition against the configuration that would otherwise ship. If promotion already delivers the AOT gain and specialization misses its marginal threshold, withdraw specialization. Define beforehand whether a jointly successful but individually unsuccessful combination qualifies, and apply code-size budgets to the combined result as well.

### 5. Make the independent workload decisive

Select the practical time-series workload and its success criterion before experimentation. Require a repeatable improvement above paired noise for each retained mechanism, with matching outputs and representative initialization costs. A second workload constructed around the solver’s favorable patterns would provide little independent evidence.

The existing exclusions are sensible. Keep these experiments time-bounded, preserve the source-file cap, and record withdrawals as successful research outcomes.
