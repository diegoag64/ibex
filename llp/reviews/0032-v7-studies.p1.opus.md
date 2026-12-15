# Research review of the four remaining V8-v7 gaps — Opus

- **Family** Anthropic
- **Provider and runtime** Claude Code, opus, xhigh
- **Date** 2026-12-14
- **Target** LLP 0030.005 through 0030.008
- **Method** Independent blind written response, seat 4 of five
- **Packet SHA-256** `b0d562b7778627a6c6b19c9497500f1b4976f13d81c25c97e4ac12723f4c7cbe`
- **Redaction** No redactions. Trailing whitespace normalized.

---

## LLP 0030.005: Richards

**Issue 1. The leaf-return region is treated as removable, but much of it may be required by the contract.** The plan depends on the 0x2cdd–0x2e15 region, which holds 21.63% of samples. Roughly 46% of that region would have to disappear to reach Bun in the suite. The region ends in cursor and fuel publication, and any continuation must keep "the same published writes, fuel slices." If most of its cost is publication that exact metering requires, the reachable gain is well below 46% however high the proof coverage. The proposed histogram of return targets cannot detect this.

The profile also mixes warmup with measurement.

To settle it, take a measurement-phase-only profile and classify the region's samples into:
- mandatory publication,
- redundant identity or layout checks,
- data movement,
- control flow.

Then run a non-shipping diagnostic arm that removes only the redundant checks. This gives a ceiling. Do it before building the histogram. If the ceiling is under about 10% of time, change direction.

*Assessment:* Sound and appropriately cautious. JSC wins while still calling two of the four tasks directly, which supports focusing on per-path cost rather than more inlining. The remaining-work hypothesis is plausible but not yet demonstrated.

## LLP 0030.006: DeltaBlue

**Issue 2. By its own arithmetic, the call-sequence diagnosis cannot close the gap, and the rest of the time is unattributed.** Only 89,890 of 147,000 samples (61%) were in generated code. Even if all generated code were free, the speedup would be about 2.6×, short of the 3.75× needed against Node.

The other 39% is not broken down. It could be runtime helpers, allocation, collection, interpreter execution or fallback. That breakdown decides whether call-sequence expansion is the right lever.

Peer ablations do not fill the gap. With polymorphic inlining off, Node still scored about 1.6× Ibex's suite median (a cross-experiment comparison). So even matching peer polymorphic inlining would not suffice.

The risk is a code-size-heavy expansion effort that addresses perhaps a third of the deficit. To settle it, take one release-build profile that attributes all samples to:
- generated bodies,
- each helper by kind,
- collection,
- the interpreter,
- compilation.

Add counts of exits and interpreter re-entries per hot function. If helpers called from `addPropagate` and `satisfy` dominate, the direction holds. If collection or interpreter time dominates, it does not.

*Assessment:* The direction is well motivated by peer evidence but undemonstrated for Ibex. Attribute the non-generated 39% before committing to expansion.

## LLP 0030.007: EarleyBoyer

**Issue 3. The proposed experiment is capped below 1% by the study's own profile, while the largest costs go unexplained.** Prioritizing Earley is justified. It carries about 70% of the log-scale deficit against Node and 79% against Bun. Boyer must still become roughly 2× faster to beat Node.

Matching Node on Earley needs about 81% less time. The selected target, cell initialization on the non-closure branch, accounts for 0.72% of early samples. Meanwhile "dispatch" (17.9%) and `loop3` (18.1%) dominate and are not characterized. If "dispatch" means interpreter or generic call dispatch, the leading explanation is time spent outside optimized code or in fallback paths, not allocation.

The large `ARGUMENT_FOLD` and `REST_FOLD` losses are consistent with that reading: when those folds fail, work moves to slower paths. Because the profile is "early," it may also overweight warmup.

To settle it, collect:
- a measurement-phase profile,
- per-function tier residency,
- exit and re-entry counts,
- a breakdown of what the "dispatch" bucket contains.

The correction is to demote the cell experiment to a side trial and make this attribution the next step.

*Assessment:* Right half, wrong first experiment.

## LLP 0030.008: RayTrace

**Issue 4. The allocation framing explains only part of the peer advantage, and the scale check is stale.** With escape analysis or sinking disabled, Node (83,138) still scores about 1.8× and Bun (70,484) about 1.55× Ibex's isolated 45,575. These were measured on different cores, so they are indicative only. More than half of the log-scale peer lead survives without allocation elimination. This matches §8.297, where removing megabytes of allocation did not improve timed scores.

Other candidates include:
- number boxing,
- repeated map and field checks,
- residual calls in the outer loop,
- metering overhead.

The only whole-program attribution (56.9% in shading plus intersection) comes from a different build and machine. The study notes that even that share could not account for the 68% that must be removed.

The title and the next step, tracing which short-lived results reach the heap, could steer implementation toward allocation alone. To settle it:
- profile the full render in the current build, separating allocation and collection, boxing, guards, calls and fuel;
- compare the sphere intersection instruction by instruction against TurboFan's code with escape analysis on and off.

*Assessment:* The peer evidence is thorough, and the heap-tracing step is worth keeping. But allocation should be treated as one of several costs, and the next measurement is too narrow for a gap of nearly 3×.

## Cross-cutting

**Issue 5. No study measures the floor that metering imposes.** All comparisons are against unmetered engines, and three items need speedups of 2.7–5×. Exact fuel accounting and cutoff publication set a minimum cost that no compiler change can remove. Each attribution above should report fuel and publication cost as its own category, so targets are judged against achievable rather than peer time.
