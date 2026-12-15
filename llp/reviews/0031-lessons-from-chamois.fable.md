# Blind panel review of LLP 0031, pass 1

- Reviewer — fable, claude-fable-5-2 via Claude Code CLI, xhigh (Anthropic)
- Date — 2026-12-14
- Method — independent read-only review of the supplied text. The author ran the same prompt for all three seats.
- Prompt SHA-256 — a195e1d84604074beca2d5ddc7c2f520fdc45ad04519c52619a0b17f5fa45d64
- Redactions — none. Verbatim response follows.

---

**Decision: revise before drafting sub-RFCs.** Array layout and loop coverage proceed in changed form, JSON prediction stops, cold IC is gated on one measurement, and the Chamois comparator is deferred. Confidence: 0.75.

### 1. The yardstick is Chamois on V8 v7 kernels, not Hermes on the binding workloads

The target is ≤1.0× Hermes on matching hardware and workloads, yet no experiment has a Hermes arm. Nothing shows the TSX dashboard or canonical workloads spend time in these paths. The two numeric kernels carrying 62% of the gap are the least representative of ordinary JavaScript in the suite. The residual 1.29× across six suites and the 1.12× interpreted gap are closer to the title and remain unattributed.

Do instead: attribute time on the canonical workloads and dashboard first, with Hermes on the same machine, and fund each experiment by its share of that time. Defer the comparator for the same reason. Chamois is not the target, and its fast loops exclude fuel limits, so equivalent work is not available for public claims.

### 2. No pre-registered gates, and JSON already fails its own rule

"Actual wins", "consistent" and "persuasive" are not thresholds. Across five experiments and many workloads, gates chosen afterwards will admit noise. Fix these per experiment before writing code:
- **Minimum effect:** the smallest win that counts, measured against the noise control.
- **Maximum regression:** the largest loss tolerated on any canonical workload.
- **Byte budget:** the question says "per byte" but never defines it.

Both JSON variants gave mixed signs: +23.7% on W5 for 67, and −2.9%, −3.5%, +3.6% for 16. A third variant without a mechanism is tuning on three payloads. Withdraw now. Reopen only if a measured predictor miss rate shows a cost worth recovering.

### 3. Array layout: scan-and-promote is the wrong first mechanism

The 1.18× interpreted and 1.57× AOT figures are an upper bound, confounded by growth, capacity and GC history. Chamois-style promotion adds trigger heuristics, failed scans and conversion spikes.

The simpler alternative is a store-time transition. A pre-sized array starts in a holey numeric state and stays unboxed while stores are doubles. That costs O(1) per store, needs no scan and is deterministic. Test it first if Ibex lacks it, and test scanning only if it falls short.

Two binding constraints need answers before design:
- **Zero-copy Rust sharing:** backing kind appears host-readable, so promotion changes what a Rust borrower sees. A hole sentinel must not collide with NaN payloads Rust can write.
- **Determinism:** conversion must not move fuel counts or out-of-memory points.

### 4. Loop coverage rests on one reduced miss, and Chamois's ceiling is unreachable

The captured-bound miss is shown for one reduced loop. Nothing shows it explains the nine NavierStokes functions, and am3 is a descending-counter integer multiply-accumulate loop of a different shape. Chamois's fast version excludes fuel limits, so its scores overstate what exact fuel allows.

Do instead:
- **Classify misses:** record the reason for every miss, weighted by profile time.
- **Measure the ceiling:** hand-hoist the full kernels, for measurement only, under exact fuel and stepped execution.
- **Gate on coverage:** proceed only on reasons covering most of the time.
- **Run a 2×2 with array layout:** if typed loops require double storage, the loop-only arm on unchanged input may read zero and be withdrawn wrongly.

### 5. Cold IC: the opportunity is already bounded and small

607 records × 64 bytes is about 39 KB, and the six zero-site functions account for about 384 bytes. Deferral adds a counter and branch on the call path, the overhead the LLP itself is wary of. Take one boot profile of the dashboard against Hermes. Unless IC allocation is a visible share of boot, stop. Zero-site elimination, if trivial, needs no sub-RFC.
