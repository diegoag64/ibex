# Research review of the four remaining V8-v7 gaps — Fable

- **Family** Anthropic
- **Provider and runtime** Claude Code, fable, xhigh
- **Date** 2026-12-14
- **Target** LLP 0030.005 through 0030.008
- **Method** Independent blind written response, seat 2 of five
- **Packet SHA-256** `b0d562b7778627a6c6b19c9497500f1b4976f13d81c25c97e4ac12723f4c7cbe`
- **Redaction** No redactions. Trailing whitespace normalized.

---

## LLP 0030.005 — Richards

**Issue 1: The return-path estimate rests on a profile that cannot carry it.**
- The 21.63% region is an address range from a capped sample that includes the discarded warmup, with acknowledged skid.
- It mixes work the metering contract requires (cursor and fuel publication) with whatever proofs might be reusable, and the study never separates them.
- The 46% figure divides the suite gap by an isolated profile. On that host's isolated scores the requirement against Bun is nearer 59%.
- The alternative explanation is that the region is mostly mandatory publication or footprint, in which case a guarded continuation repeats the §8.276 loss.
- The proposed histogram measures coverage, not cost.
- *Settling evidence:* a measured-interval-only profile with precise sampling, and a diagnostic-only, never-shipped build that elides the candidate checks to bound the gain.
- *Correction:* make that bound the gate and keep the histogram as a rejection test.

**Issue 2: The Node target is undefined.**
- Node spans 47,340–62,901 isolated, and its ordering against Ibex flips between suite and isolated runs.
- Budget-sensitive inlining is a plausible cause, but the traces carry no time weighting and no run pairs a score with the scheduler body that produced it.
- Sizing against Bun's median could declare success while Node's upper range still needs about 18% less time, roughly 83% of the profiled region.
- *Settling evidence:* per-process pairing of score and final compiled body.
- *Correction:* target Node's upper mode until it is shown to be transient.

**Assessment:** The peer analysis is careful but, as the study concedes, does not discriminate among Ibex experiments. The Ibex direction is a hypothesis with a negative precedent and should be bounded before it is built.

## LLP 0030.006 — DeltaBlue

**Issue 3: The title claim is demonstrated for the peers, not located in Ibex.**
The factorial switch design is the strongest in the set and shows polymorphic inlining matters to V8 and JSC. Three facts in the packet resist a call-sequence-only reading for Ibex:
- With polymorphic inlining off, Node (49,506) and Bun (35,975) still exceed Ibex's 30,771 (cross-experiment, indicative).
- The two named bodies hold 19.0% of samples, a 1.23× ceiling against a 3.75× need.
- 57,110 of 147,000 samples (38.9%) fall outside generated code. If they persisted, deleting all generated-code time would yield 2.57×, short of Node, and reaching Bun would need about 94% of it removed.

Whether that outside share is call-path helper work (supporting the hypothesis) or allocation, collection maintenance, GC or interpreter time (contradicting it) is the deciding fact, and it is unmeasured. The risk is enlarging two bodies already near 20 KB and meeting the ceiling.
- *Settling evidence:* inclusive attribution of every sample in the measured interval, and equal-work phase times across all three engines.
- *Correction:* complete that attribution before selecting any call-sequence candidate.

**Assessment:** The question is right and the peer experiment is sound, but the Ibex diagnosis remains a hypothesis.

## LLP 0030.007 — EarleyBoyer

**Issue 4: The chosen experiment is disconnected from the gap.**
- The component split is demonstrated and justifies examining Earley first.
- The experiment targets inline cell sequences holding 0.72% of samples against a 4–5× deficit, after a neighboring trial gained 0.13%. The study itself expects little.
- The four named buckets cover only 50.4% of samples, and the largest, "dispatch" at 17.9%, is neither defined nor pursued.
- If "dispatch" is interpreter or generic call dispatch, the lead is tier coverage or call cost. That is also where the peer switches point, since broad inlining dominates.
- Earley parity alone would leave the score near 70% of Node's and 83% of Bun's. Boyer needs 1.46–2.06× and has no Ibex diagnosis.
- *Settling evidence:* complete steady-state attribution including dispatch, helpers and GC, plus residual real calls per iteration.
- *Correction:* choose the first experiment from the largest attributed bucket, demote the cell trial, and state the Boyer requirement.

**Assessment:** This is the best decomposition of the four, with the weakest link between evidence and proposed work.

## LLP 0030.008 — RayTrace

**Issue 5: "Temporary geometry" is shown for the peers and partly contradicted for Ibex.**
- The peers lose about 31% without scalar replacement and 70–76% without inlining.
- In Ibex, three trials each removing up to about 5 MB of allocation failed to improve scores (§8.297).
- The consistent alternative is that the peers gain from what inlining and virtualization expose (values held in registers, removed checks, loads and calls), not from allocation volume. Ibex's deficit would then sit in residual calls and per-operation guards.
- The study has no current Ibex cost map. Its only scale check borrows a 450b profile from another machine, under which the 68% target exceeds shading and intersection combined, yet the next measurement starts inside one function.
- Whether local guarded paths worth about 10% each can compound to 3× is not examined.
- *Settling evidence:* a stage09 steady-state profile by category (calls, guards, allocation, GC, helpers) and residual calls per render.
- *Correction:* obtain it before choosing shading, and restate the hypothesis in terms of retained values and calls.

**Assessment:** The study is appropriately skeptical of allocation counts and polymorphism, but its starting point is not yet justified.
