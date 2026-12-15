# Blind panel review of LLP 0031.000 and LLP 0031.001, pass 1

- Reviewer — astra, gpt-6.3-astra via Codex CLI, max (OpenAI)
- Date — 2026-12-14
- Method — independent read-only review of the supplied text. The author ran the same prompt for all three seats.
- Prompt SHA-256 — 949964444c2fb6a62b3f08d461b72984f25856851faea604c76f7824400c196b
- Redactions — none. Verbatim response follows.

---

## Verdicts

**0031.000 — Proceed with refinements. Confidence 93%.** The controlled layout results justify a bounded promotion experiment. Its principal uncertainty is how much profitable work remains after promotion.

**0031.001 — Proceed conditionally. Confidence 88%.** Retain the dependency on 0031.000 passing. The rewritten sweep provides sufficient evidence to investigate the existing emitter, although it changes more than the proposed extension.

Neither warrants withdrawal before experimentation. Both warrant refinement before implementation.

## Fundamental issues, in priority order

1. **Storage replacement creates a new invalidation point (0031.000).** A successful overwrite can now replace backing storage without growth, deletion or collection. Exclusive VM dispatch alone does not establish that an interpreter or AOT path holds no cached backing reference across that store, including through aliases. Establish this invariant before enabling promotion. Exercise aliased reads and writes immediately following promotion and verify collector visibility of the replacement.

2. **Numeric increments do not guarantee progress (0031.001).** At sufficiently large magnitudes, adding one can leave a JavaScript number unchanged. Inclusive comparisons also complicate integer trip-count calculations. Require the existing emitter to preserve comparison and increment semantics or reject unsupported ranges before committing effects. Test precision boundaries, nonprogressing loops under finite fuel, and resumption after partial writes. Withdraw if precise exits require separate loop machinery.

3. **Amortized scanning leaves a latency and memory risk (0031.000).** Many arrays can reach their scan threshold together. A restored counter can also accelerate scanning. Furthermore, promotion can turn a subsequent in-place mixed-value overwrite into allocating demotion. Measure clustered maximum-length scans, near-limit promotion followed by immediate demotion, and repeated representation changes. Reduce the size ceiling or withdraw if responsiveness or observable failure behavior suffers.

4. **Promotion needs sufficient future savings (0031.000).** The qualifying boxes are already allocated. An approximately 8n-byte replacement needs roughly another n/2 avoided 16-byte boxes just to recover its allocation cost, before accounting for scanning, reads and demotion. Record promotion timing and remaining qualifying work per array. On the supplied medians, the 70% recovery requirement implies approximately 308 ms interpreted and 218 ms AOT. The former still exceeds Hermes’s 280 ms. Keep adoption and parity assessments separate.

5. **The rewrite overstates certainty about achievable loop savings (0031.001).** It changes indexing, induction and bound representation together. Measure the fraction of post-promotion execution actually eligible for the proposed scalar path, including simultaneous availability of every required packed backing. If that fraction is \(p\), local speedup is \(s\), and additional overhead is \(g\) as a fraction of baseline time, break-even for adoption requires \(p(1-1/s)-g \ge 0.10\). Measure rejected-entry costs on unpromoted inputs too. Retain the independent chart gate and withdraw if the marginal solver gain fails.
