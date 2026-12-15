# Research review of the four remaining V8-v7 gaps — Astra

- **Family** OpenAI
- **Provider and runtime** Codex CLI, gpt-6.3-astra, max
- **Date** 2026-12-14
- **Target** LLP 0030.005 through 0030.008
- **Method** Independent blind written response, seat 3 of five
- **Packet SHA-256** `b0d562b7778627a6c6b19c9497500f1b4976f13d81c25c97e4ac12723f4c7cbe`
- **Redaction** No redactions. Trailing whitespace normalized.

---

## LLP 0030.005 — Richards

**Directional assessment.** Investigating the return to the scheduler is justified. The proposed criterion for abandoning that investigation is too coarse.

The frequency of returns with a surviving identity and layout proof can misrepresent their economic value. A minority of returns might account for most redundant work. Conversely, nearly universal proof availability could leave little removable work if cursor publication, fuel accounting and necessary state transitions dominate the sampled region.

The study’s own estimate makes this distinction consequential. Closing the Bun gap through this region alone would require eliminating approximately 46% of its sampled cost, assuming the profile transfers. Measure the cost of redundant operations conditional on proof availability, separating them from mandatory publication and recovery work. Include the cost of establishing and maintaining the proof. Use that estimate to rank continuation reuse against the instruction-footprint explanation. The previous unsuccessful shortcut strengthens the case for this discrimination before adding another guard.

## LLP 0030.006 — DeltaBlue

**Directional assessment.** Call sequences are a credible research priority. The evidence has yet to establish that they account for enough of the deficit.

The release profile implies a stronger constraint than the discussion of the two propagation bodies suggests. Generated code accounts for 61.15% of samples. If the sample distribution represents elapsed time, eliminating all generated-code cost while leaving everything else unchanged would yield only 2.57× throughput. Matching Node requires 3.75×. Even that extreme hypothetical would require eliminating another 12.2 percentage points of total time, approximately 31% of time outside generated code.

Some of that outside work may be directly attributable to the proposed call sequences. Establishing this relationship is central to the diagnosis. Attribute helper execution, interpreter fallback, allocation and collection costs to their originating operations and workload phases in the same release profile. Rank sequences by inclusive recoverable cost. Rare fallback calls could still justify attention if they account for disproportionate expense. The peer experiments establish substantial dependence on polymorphic inlining but leave this Ibex attribution unresolved.

## LLP 0030.007 — EarleyBoyer

**Directional assessment.** The component split makes Earley a reasonable starting point. The evidence for prioritizing cell initialization is weak.

The larger parser deficit establishes substantial headroom. It does little to establish the return on a particular optimization. At the isolated component medians, bringing Earley to Node parity while leaving Boyer unchanged would produce approximately 70% of Node’s combined score. Boyer remains a substantial independent obstacle.

The proposed cell experiment has a particularly small demonstrated opportunity. If the early sample share transferred to measured Earley execution, eliminating both inline cell sequences on every path would improve the combined score by approximately 0.36% through direct savings. The proposed experiment covers fewer paths and introduces guards. V8’s disappearing allocations concern arguments, while JSC’s activation sinking establishes feasibility without isolating its contribution to the timing result.

Require evidence of substantial additional recoverable cost in allocation helpers, exits or downstream execution under exact accounting and collection constraints before prioritizing the cell trial. Compare that opportunity with the measured residual costs of dispatch, argument movement and append processing. Existing fold disablements establish the value of work already performed, leaving the remaining opportunity uncertain.

## LLP 0030.008 — RayTrace

**Directional assessment.** No fundamental directional issue. The proposed comparison between retaining fields across a branch and reusing checked loads is well motivated.

The study distinguishes compiler transformations from dynamic savings particularly well. The unsuccessful allocation-reduction trials provide valuable counterevidence to a simple allocation-volume explanation. The peer results support investigating temporary geometry while leaving its remaining contribution in Ibex open.

The key evidence for the proposed comparison will be the frequency with which a temporary actually requires materialization across its complete lifetime. The light direction illustrates why its first arithmetic consumer is insufficient to establish this. Include successful paths that already avoid allocation when measuring guard and consumer costs, alongside replay and reconstruction costs. Shading is a reasonable starting point for that measurement, although its priority over intersection search remains provisional pending a current-build timed profile.
