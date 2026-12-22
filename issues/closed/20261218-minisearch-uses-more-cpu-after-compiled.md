# MiniSearch uses more CPU after compiled ARM64 field calls

**Status:** Closed
**Resolution:** Rechecked 9cd4dd8a against b0c93c72 on M6 E. MiniSearch used 2.473% less CPU in 96 paired rounds, with a 95% interval of 2.196% to 2.621% less.
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-18
**Severity:** P0

On M6 mini D, the new executable used 0.662% more CPU for `search-etl-minisearch` than `b0c93c72` in 60 paired rounds (95% interval +0.300% to +0.784%). Median process CPU times were 20.573 ms for the control and 20.701 ms for the candidate. The same binary with `IBEX_JIT_NO_COMPILED_FIELDS=1` took 20.618 ms. Enabling the probe changed paired CPU time by +0.319% (+0.029% to +0.581%). A separate diagnostic run on E recorded no calls reaching the new probe in MiniSearch. The cause remains open.

Build both revisions with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Stage MiniSearch once with the compiler from the control and `bench/real-apps.mjs`. Use the same bytecode with `--jit --print-fuel`, rotate the two binaries and the disabled configuration across groups of three, and compare the sum of user and system time per process. Check the output and fuel each time. Repeat on a second quiet host and compare instruction counts before assigning a cause. Keep Splay and DeltaBlue in the comparison.

[The change](https://github.com/expo/ibex/commit/30179a2500dd4378cec859bb186d8d21530d216b) changed CPU time by +0.471% (+0.082% to +0.683%) in the separate 78-round application set. See `arm64CompiledFields` and `focused` in [the measurements](../../bench/results-js-engines-m6-jit.json).

[The iterator and prefix change](https://github.com/expo/ibex/commit/9cd4dd8a4890984d2c48486bd0455c975624599d) changed MiniSearch CPU time by −3.018% (−3.143% to −2.762%) against the control in 78 paired rounds on D and F. A separate 96-round comparison on E with `b0c93c72` measured −2.473% (−2.621% to −2.196%). The new version recovers the earlier loss without establishing its cause. See `arm64MapPrefixes` and `regression` in [the measurements](../../bench/results-js-engines-m6-jit.json).
