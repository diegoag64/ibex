# Research review of the four remaining V8-v7 gaps — Neon

- **Family** Google
- **Provider and runtime** Antigravity CLI, gemini-4-neon-xhigh, xhigh
- **Date** 2026-12-14
- **Target** LLP 0030.005 through 0030.008
- **Method** Independent blind written response, seat 1 of five
- **Packet SHA-256** `b0d562b7778627a6c6b19c9497500f1b4976f13d81c25c97e4ac12723f4c7cbe`
- **Redaction** No redactions. Trailing whitespace normalized.

---

## LLP 0030.005

**Issue 1 — Return-path focus leaves 68.3% of Function 31 unattributed.**
The claim that the data favor testing work on the completed-task return path (`0x2cdd–0x2e15`, 21.63%) agrees with a hypothesis without demonstrating it. The 65,536-sample profile mixes at least one second of warmup with partial measurement and leaves 44,769 of Function 31's 61,121 samples (68.3% of total) unattributed outside the probe (3.32%) and return regions. Peer traces point to plausible alternatives inside that remainder: JSC inlines deeper callees (`Scheduler.queue`, `TaskControlBlock.checkPriorityAdd`), and disabling V8 load elimination loses 11.54%. Centering implementation on return-path reuse risks building another guarded continuation where closing the 10% full-suite gap requires removing ~46% of that region alone and a related repeated-cursor shortcut already regressed (§8.276). *Settling evidence:* a post-warmup profile accounting for all Function 31 blocks, remaining out-of-line calls, and intra-body loads and guards. *Correction:* attribute the full 68.3% remainder before testing return continuations or outlining.

**Directional assessment:** Useful peer characterization, but premature to center Ibex experiments on return-path reuse while two-thirds of Function 31 remain unattributed.

## LLP 0030.006

**Issue 2 — Polymorphic call priority is unsubstantiated against an 81% attribution gap and non-polymorphic peer lead.**
Using global peer polymorphic-inlining ablations and a negative escape-analysis control to prioritize call sequences does not establish Ibex's main bottleneck across a 3.75× deficit. On Ibex, 38.9% of samples (57,110/147,000) lie outside JIT code entirely, and 42.2% lie in JIT functions outside `addPropagate` and `satisfy` (19.0% combined). Even with polymorphic inlining and load/access passes disabled, isolated Node (44,960.5) and Bun (35,991.5) still exceed Ibex's full-suite median (30,771), pointing to unmeasured non-polymorphic and runtime costs. This framing risks over-specializing 19% of runtime while leaving dominant non-JIT and non-polymorphic overhead unaddressed. *Settling evidence:* an isolated Ibex baseline, a complete release profile partitioning non-JIT runtime/GC time and every hot JIT function across construction, propagation, and `Plan.execute`, plus non-polymorphic peer inlining and tiering controls. *Correction:* attribute the 38.9% non-JIT and 42.2% other-JIT shares before prioritizing further call-sequence specialization.

**Issue 3 — Undiagnosed ~170–240× code blowup threatens code-size and compile-cost limits.**
`addPropagate` (91 B bytecode) and `satisfy` (117 B) already emit 21.7 KB and 19.9 KB in `loop_methods.rs`, while a symbolized build still spends 15.9% of samples in runtime helpers. Treating bloat merely as a caution against copying callees misses the risk that baseline pattern duplication is hitting a structural size and compile-cost ceiling. *Settling evidence:* per-arm byte counts, hit rates, and helper-exit causes across those ~42 KB. *Correction:* diagnose the ~170–240× expansion and persistent helper exits before adding specialized arms.

**Directional assessment:** Strong peer factorial design, but incomplete Ibex attribution and severe unexamined code bloat argue against further polymorphic arm expansion.

## LLP 0030.007

**Issue 4 — The 0.72% cell-skipping pilot conflicts with its GC premise and bypasses dominant Earley and Boyer costs.**
Peer controls show broad inlining is the only lever moving both halves (+86%/+80% in Node; +32%/+31% in Bun), while Ibex trails Node by 5.22× on Earley and 2.06× on Boyer (where existing Ibex folds give ~0%). Yet the proposed experiment targets skipping two 16-byte `AllocCell` initializations on one `deriv_trees` branch taking 0.72% of early symbolized Earley samples—leaving 49.6% of Earley unattributed, `dispatch` (17.9%) and `loop3` (18.1%) unexplained, and Boyer unprofiled. Requiring it to preserve "allocation accounting and collection points" is internally contradictory: preserving collection points forecloses GC-frequency savings, capping upside near 0.72% where guards easily regress (as in `p101`), while actual GC cost is unmeasured. *Settling evidence:* steady-state release profiles of both Earley and Boyer separating JIT bodies, `dispatch` (interpreter vs call overhead), and GC/allocation costs. *Correction:* drop the `deriv_trees` cell-skipping pilot and first diagnose `dispatch`, `loop3`, the missing 49.6% of Earley, and the 2.06× Boyer gap.

**Directional assessment:** Correctly isolates the Earley/Boyer split and peer inlining sensitivity, but directs Ibex experimentation toward an orders-of-magnitude too-small, semantically conflicted target.

## LLP 0030.008

**Issue 5 — Targeting localized field retention in function 326 lacks a current profile and overlooks a 1.5–1.9× non-escape-analysis gap.**
Focusing next on lines 1005–1023 of `rayTrace` (function 326) rests on no `stage09` profile—only a stale `450b` profile where shading and intersection together were 56.9% before `dead_flag` and `record_chain` landed. Crucially, the study's own isolated controls show Node (83,138) and Bun (70,484; ~88,000 implied from 138,378 at −36.46%) still beat Ibex (45,575) by 1.5–1.9× with escape analysis/sinking disabled, whereas disabling inlining drops both peers below Ibex (28k–30k). Meanwhile, `dead_flag` and `record_chain` each altered only one function (324 and 326). Extending localized baseline recognizers risks benchmark-shaped code and further zero-gain allocation cuts (§8.297) while missing broader inlining and FP-unboxing deficits across `intersect`, `getRay`, and `rayTrace`. *Settling evidence:* a steady-state `stage09` profile separating hot functions, wrapper/call overhead, FP boxing, and GC. *Correction:* profile `stage09` end-to-end and prioritize the non-escape-analysis peer lead before specializing branch-crossing records in function 326.

**Directional assessment:** Informative peer controls, but the proposed shading target outruns missing `stage09` profiling and the primary inlining and scalar deficit.
