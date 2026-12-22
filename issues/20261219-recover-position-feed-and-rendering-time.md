# Recover position feed and rendering time after nested record admission

**Status:** Open
**Systems:** VM, JIT, macOS ARM64, Linux x86-64
**Author:** Codex
**Date:** 2026-12-19
**Severity:** P0

On three M6 Minis the position feed took 0.485% longer in the application than on `d5ea7ac8` (individual 95% interval +0.368% to +0.644%). PostCSS used 0.411% more process CPU, React server rendering 0.187% more and Prettier 0.103% more. All four had also increased in the first run. Across all 13 applications the change in total CPU time was small and inconclusive in the repeat (+0.010%, −0.018% to +0.042%).

Build both revisions with Rust 1.99.1 and `cargo build --locked --release -p ibex-cli --features jit --bin ibex3`. Compare the parent, the new binary and a copy of the new binary with `IBEX_JIT_NO_NESTED_RECORD=1`. Match the lengths of executable names and environment variables. Warm each once per input. Run identical bytecode with `--jit --print-fuel`, verifying results and fuel. Shuffle the 13 applications each round and rotate executable order in randomized blocks of three. Repeat for 54 rounds per Mac and 30 on Ryzen. Compare median paired changes.

For another 96 rounds per host repeat with two copies of each build. Run both new copies with the rule enabled and disabled. Rotate all six settings in blocks of six rounds and sum both copies per setting before taking ratios. Use the four applications above on M6. The position feed was still 0.316% slower (+0.244% to +0.495%) and PostCSS used 0.161% more CPU (+0.073% to +0.254%). React server rendering changed direction and the Prettier interval included zero.

On Ryzen use the access log, position feed, Exact shop and SSE pipeline. The feed took 0.478% longer and the access log 3.146% longer. The identical parent copies differed by 0.549% on the feed. Even identical new copies differed by 5.431% on the log. SSE used 1.530% more CPU than the parent and 3.711% more than the same files with the rule disabled. Check sensitivity to process placement and code layout before drawing conclusions.

JIT traces matched across all three settings for the applications. On M6, the individual intervals for those four comparisons against the disabled copy all include zero. Investigate binary layout before attributing these changes to JIT decisions. Check JSON serialization on the position feed and property access in Prettier. Preserve the EarleyBoyer gain and the improvements in the M6 shop and SSE pipeline. See the [application results](../bench/js-engines-m6.md#nested-records-and-application-performance) and `nestedRecordConstruction` in the [data](../bench/results-js-engines-m6-jit.json).
