# Blind panel review of LLP 0031, pass 2

- Reviewer — fable, claude-fable-5-2 via Claude Code CLI, xhigh (Anthropic)
- Date — 2026-12-14
- Method — independent read-only review of the supplied text. The author ran the same prompt for all three seats.
- Prompt SHA-256 — 976b9061afc6907e45e5ea1160c9110dfe1cc0eaba301a5be4baf0ed9f8ef2b1
- Redactions — none. Verbatim response follows.

---

# Blind review: LLP 0031 revised scope

**Decision:** Take dense numeric storage to an experimental sub-RFC now, with revisions. Hold the loop RFC until a source-level ceiling exists and the array result is known. Closing JSON and cold-cache work is correct.

**Confidence:** 0.78

## Fundamental issues

**1. The loop experiment has no measured ceiling, and its evidence is for the wrong loop.**
- Bound hoisting was demonstrated on `x[i] += dt * s[i]`. That shape matches `addFields`, which with `queryUI` is about 11 ms AOT (under 4%), so it cannot pass a 10% gate.
- `lin_solve` (222/294 ms) is a loop-carried stencil with several pre-incremented indices and `<=`. Nothing shows the captured limit is what blocks it.
- As scoped, the experiment either fails by arithmetic or grows into a general loop-shape recogniser.
- Instead, run the equivalent of the `fill(0)` control first: hand-hoist the limits in `lin_solve` source, on holey and packed arrays, and report whether it specialises and the delta. That is measurement, not implementation, and belongs in this LLP.
- The RFC then names exactly one shape with its expected gain, or the item is withdrawn.

**2. Break-even is anchored to Ibex's own baseline, not the binding target or the measured ceiling.**
- With packed doubles, the interpreter is 282 ms against Hermes at 280 ms, and AOT is 185 ms (0.66×).
- A 10% array gain passes the gate while leaving the interpreter near 1.18× Hermes and capturing under half the interpreted ceiling. A result that far below the ceiling would indicate an expensive trigger, not a success.
- The loop work targets a tier that is already well under Hermes once arrays land. Meanwhile the interpreter's counted loop (7.13 vs 5.67 ms, 1.26×) is deferred as "separate", though it is the direct miss against the target.
- The interpreted ceiling is about 15% in one setup and 23% in the other, so the gate sits close to it.
- Instead, state gates as a Hermes ratio per tier plus a fraction of the source-control ceiling captured (for example at least 70%). Fix one harness, sample count and statistic, and define "above A/A noise" numerically.
- Do not allow the 5% loss tolerance on workloads already above 1.0× Hermes.

**3. There is no evidence the pattern exists outside one legacy benchmark.**
- The LLP itself says J1, J4 and the dashboard contain no pre-sized numeric arrays.
- The second workload is unwritten. If it is authored after the mechanism, it confirms by construction.
- Contemporary code mostly uses `fill(0)`, `push`, `map` or typed arrays, which are already packed or explicitly excluded.
- Instead, run a census before the RFC: count pre-sized arrays that become dense numeric across the canonical apps and a few unmodified third-party numeric libraries.
- Pre-register the second workload from existing code. If the census is near zero, withdraw, or record the change as a benchmark-only win and weigh it against its bytes.

**4. The array experiment's real risk is the trigger, which the scope leaves open.**
- The control creates packed doubles at birth. Promotion must detect density without per-store accounting or repeated scans, and it does unmetered O(n) work under exact fuel.
- "Avoid repeated full scans" is not a criterion. The RFC should pre-specify:
  - at most one promotion attempt per array, or a stated amortised bound;
  - no added work on stores to non-qualifying arrays;
  - bit-identical fuel with promotion on and off;
  - adversarial cases with thresholds: failure at the last element, promotion followed by a non-number store, and a hole reintroduced by `delete` or a length change;
  - safety under relocation and live Rust borrows.
- If no trigger meets these on paper, withdraw before writing code.

**5. The work is not yet bounded as a sequence.**
- Run arrays first and make the loop RFC conditional on that result, since a typed loop presumably needs packed doubles anyway.
- Make the 8 KiB and 32 KiB text budgets a joint limit across both changes, not one each.
- Cap each experiment at one design plus one revision, then adopt or withdraw and record the result.
- Treat x86 laptop results as provisional. Require one arm64 confirmation against Hermes before adoption, because the target is defined on matching hardware.
