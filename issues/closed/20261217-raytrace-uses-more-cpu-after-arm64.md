# RayTrace uses more CPU after ARM64 field comparisons

**Status:** Closed
**Resolution:** Both M6 minis now beat the earlier RayTrace control in 24 paired rounds each at b5ecc466.
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-17

On M6 minis D and F, the macOS ARM64 release build at `0562ef8b` used 0.57% more process CPU time than `56762a7a` on fixed RayTrace. Another 24 paired rounds measured +0.70% (95% interval +0.30% to +0.85%). The same executable with `IBEX_JIT_NO_FIELD_COMPARE=1` measured +0.89% against the control. RayTrace has no qualifying comparison method. The cause remains open.

Use the fixed V8-v7 RayTrace input with 500 calls to `renderScene()` and run `ibex3 --jit --no-lockdown --max-heap-mb 512 --print-fuel fixed-ray.ibc`. Check for 113424049 fuel and empty stdout. Rotate the control, new build and disabled variant through each position, then compare process CPU time within each round. The [measurement data](../../bench/results-js-engines-m6-jit.json) under `arm64FieldComparisons.sensitivity` record hashes, samples and order.

Check any fix on DeltaBlue and the 13 applications as well. Both improved on the two machines.

On December 17, `65b9a5a7` reduced RayTrace CPU by 0.69% relative to `9b43470e` in 15 fresh three-way rounds per mini. Relative to `56762a7a`, the change was −0.21% (95% interval −0.82% to +0.23%). D measured +0.32% and F measured −1.00%. The pooled comparison no longer shows a clear slowdown. The difference between hosts and the original cause remain unresolved. See `arm64GlobalChain.rayTraceComparison` in the same data file.

On December 17, both hosts ran 24 new pairs with `b5ecc466` and the saved control executable from `56762a7a`. They used the same bytecode, output and 113,424,049 fuel units. The median change in CPU time was −1.08% on D and −1.06% on F. The pooled result was −1.06% (95% bootstrap interval −1.22% to −0.93%). This resolves the performance loss on both hosts. The original cause remains unknown. See `arm64CallSite.rayTraceComparison` in the same data file.
