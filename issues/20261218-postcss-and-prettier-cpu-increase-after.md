# PostCSS and Prettier CPU increase after ARM64 record batching

**Status:** Open
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-18

On M6 minis D and F, process CPU time rose slightly on two applications at `eb11f88e` compared with `ef2ba68c`. Both changes repeated in a separate run. Application results and fuel matched. The in-app timers have whole-millisecond resolution and their median paired change was zero in both full batches combined.

| Application | 168 paired runs | 192 separate repeats | Repeats against `0ec54732` |
| --- | ---: | ---: | ---: |
| css-linter-postcss | +0.437% (+0.221% to +0.527%) | +0.194% (+0.063% to +0.355%) | −0.042% (−0.218% to +0.054%) |
| prettier-format-js | +0.126% (+0.027% to +0.214%) | +0.062% (+0.010% to +0.137%) | −0.134% (−0.196% to −0.078%) |

Build the two revisions with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Stage both applications with `bench/real-apps.mjs` and use identical bytecode for every run. Rotate the builds with `--jit --print-fuel`, sum user and system time per process, and check output and fuel. Intervals use 4,000 bootstrap resamples of complete rounds. See `arm64RecordTrees` in the [data](../bench/results-js-engines-m6-jit.json).

Only Splay gained a compiled function. Neither application showed a change in function count, generated code size or traced exits. In the separate repeat, enabling the tree selector against `IBEX_JIT_NO_RECORD_TREE=1` in the same binary gave −0.030% on PostCSS and −0.109% on Prettier. That comparison leaves the changed order of the dispatch checks in place. Isolate that order and compare native code layout before attributing these small increases to tree allocation.

Fixed-work EarleyBoyer also used 0.196% more CPU (+0.101% to +0.319%) in 28 full-suite pairs and 0.197% more (+0.079% to +0.286%) in a separate 32 pairs. Compared with `0ec54732` it used 0.103% more (+0.034% to +0.233%). Repeat with `--jit --print-fuel --no-lockdown --max-heap-mb 512`. The increases on React TSX and NavierStokes in the full batches did not repeat against `ef2ba68c`.

[The iterator and prefix change](https://github.com/expo/ibex/commit/9cd4dd8a4890984d2c48486bd0455c975624599d) changed CPU time against `6e4059f1` by +0.387% (+0.306% to +0.590%) for PostCSS and −0.099% (−0.180% to +0.014%) for Prettier in 78 paired rounds. See `arm64MapPrefixes` in [the measurements](../bench/results-js-engines-m6-jit.json).

[The linked traversal and call changes](https://github.com/expo/ibex/commit/7e23f806a5592db717feb5c1f2c6c6cb02bbdfec) changed CPU time against `984e3f66` by −0.439% (−0.824% to −0.237%) for PostCSS and −0.662% (−0.804% to −0.324%) for Prettier in 117 paired rounds. See `arm64PredicateWalks` in [the measurements](../bench/results-js-engines-m6-jit.json).
