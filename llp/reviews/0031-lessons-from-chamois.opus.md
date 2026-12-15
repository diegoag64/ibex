# Blind panel review of LLP 0031, pass 1

- Reviewer — opus, claude-opus-5-5 via Claude Code CLI, xhigh (Anthropic), substituting for Neon because the OpenRouter key was unavailable
- Date — 2026-12-14
- Method — independent read-only review of the supplied text. The author ran the same prompt for all three seats.
- Prompt SHA-256 — a195e1d84604074beca2d5ddc7c2f520fdc45ad04519c52619a0b17f5fa45d64
- Redactions — none. Verbatim response follows.

---

**Decision: Revise before drafting sub-RFCs.** Proceed with array representation and loop coverage, but reshape both. Stop JSON prediction and IC deferral. Defer the Chamois comparator. **Confidence: 0.75.**

**1. The LLP is anchored to Chamois kernels, not to the Hermes gap.**
- The binding target is ≤1.0× Hermes boot and execution on real workloads. The priorities instead come from a third-party table whose Ibex revision is unknown.
- Two numeric kernels dominate that table's AOT lead. NavierStokes and Crypto are not "ordinary JavaScript."
- Before any sub-RFC, profile the canonical workloads and the TSX dashboard against Hermes on matching hardware. Use the shipping build profile; the array data was taken without LTO.
- Admit a Chamois mechanism only where it addresses a measured Hermes gap or a common pattern. For arrays, first count how often pre-sized-then-filled arrays appear in those workloads.

**2. The array experiment conflates two variables, and scan-based promotion conflicts with binding constraints.**
- HoleyValues → PackedDouble changes both hole state and element encoding. Capacity and GC history also differ. Run a 2×2 (holey/packed × values/double) to find which variable matters.
- Chamois-style promotion by scanning swaps the backing kind while zero-copy Rust borrows may be live. It adds relocation states. It also risks scans triggered by heap or GC timing rather than program order, which threatens deterministic stepped execution and fuel.
- Prefer store-time mechanisms with no scans:
  - a per-array hole count that flips the array to packed when it reaches zero, or
  - a holey-double kind that marks holes with a reserved NaN no JS value can produce, preserving every JS NaN and −0.
- Specify behavior while Rust views are active. Withdraw if the unchanged pre-sized code does not get faster.

**3. Loop coverage is generalized from one reduced case.**
- Ten misses are attributed to a captured-bound pattern verified only on a reduced loop. am3 is integer digit arithmetic and likely misses for other reasons. Record the miss reason for each function first.
- The captured bound may need no new guard or resume path. Inside the already-guarded typed fast version no user code runs. A cell the loop body cannot write can therefore be loaded once, with existing exits covering the rest.
- Fuel must stay exact. Chamois's fast version omits fuel limits, so it is not a model here.

**4. Stop JSON prediction and IC deferral.**
- JSON has already run its experiment. Both hash variants regressed at least one payload, one by 23.7%. Searching more sub-variants across three payloads will eventually find a win by chance and is unlikely to hold up. Withdraw now, as the LLP's own criterion requires.
- IC deferral targets about 39 KB of 64-byte records, which is unlikely to move boot time measurably. It would also add branches on the call path.
- Statically skipping IC storage for zero-site functions is a small cleanup, not a research item. Reopen deferral only if a Hermes-relative boot profile shows IC allocation matters.

**5. The Chamois comparator costs more than it returns.**
- It needs a Swift toolchain, measures progress against the wrong target, and invites public comparative claims from non-identical setups.
- Hermes is the comparator that matters. If the Chamois comparator is kept, make it a local opt-in script with checked answers, outside CI. Publish results only with both engines pinned and run on identical hardware.

**Summary of direction:**

| Experiment | Decision |
|---|---|
| Array representation | Change: decompose the variables, use store-time tracking, gate on real-workload prevalence |
| Loop coverage | Change: classify misses per function first, try the no-new-guard load inside the fast path |
| Combined array + loop | Proceed only after each shows a win on unchanged inputs |
| JSON predictor | Stop |
| Cold IC deferral | Stop; optionally skip storage for zero-site functions |
| Chamois comparator | Defer; prioritize Hermes-relative profiling |
