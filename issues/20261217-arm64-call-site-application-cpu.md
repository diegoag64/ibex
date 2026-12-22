# Application and Splay CPU rise after passing ARM64 call sites in registers

**Status:** Open
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-17

On M6 minis D and F, `b5ecc466` reduced CPU time on the eight fixed V8-v7 inputs by 0.865% compared with `1e676838`. Across 13 applications the median change in total process CPU was +0.085% (95% bootstrap interval +0.043% to +0.112%). Both builds received identical bytecode and produced identical outputs with the same fuel.

| Application | Process CPU change | 95% bootstrap interval |
| --- | ---: | ---: |
| react-tsx-native | +0.52% | +0.41% to +0.73% |
| async-sse-pipeline | +0.28% | +0.02% to +0.45% |
| spatial-delaunay-rbush | +0.24% | +0.17% to +0.32% |
| search-etl-minisearch | +0.23% | +0.15% to +0.31% |
| prettier-format-js | +0.18% | +0.15% to +0.24% |

The median paired change in total in-app time was +0.53%, about 0.99 ms on a control median of 185 ms. The ratio of sums across all runs gave +0.16%. Ten applications report whole milliseconds. The initial 48 pairs per host measured essentially no change. The additional 64 pairs per host brought the combined median close to a one-millisecond step. Across all pairs, the position feed took 0.185% longer and the shop page was 0.327% faster.

Splay used 0.254% more CPU (+0.067% to +0.42%) across 24 pairs per mini with the same fixed input and fuel. A load spike affected the end of the first repeat on D after the application runs. The combined result uses a fresh repeat of all 16 fixed pairs there. The data also retain the excluded samples. Compare this with the [earlier Splay result](closed/20261217-splay-uses-more-cpu-after-inlining.md), which used a different control.

Neither diagnostic run compiled any functions for the React TSX or SSE applications. Check startup time and interpreter layout alongside generated calls. The measurements do not identify a cause.

Build both releases with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Alternate first position across consecutive pairs on the ten standalone applications and three extra applications, using `--jit --print-fuel`. Keep process CPU and in-app time separate. See [measurements](../bench/results-js-engines-m6-jit.json) under `arm64CallSite.phases.matched`, `arm64CallSite.extraPairs` and `arm64CallSite.compilations`.
