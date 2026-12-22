# Recover application time after cached string and RegExp property reads

**Status:** Open
**Systems:** VM, JIT, macOS ARM64, Linux x86-64
**Author:** Codex
**Date:** 2026-12-19
**Severity:** P0

On three M6 Minis the new build took 1.132% longer inside the Exact shop (95% interval +0.796% to +1.389%) than `d1ebb73a`. PostCSS used 0.601% more process CPU and React server rendering used 0.542% more. These are desktop JIT builds. The Android and iOS interpreters exclude the change. Across 225 repeat rounds, total CPU for all 13 applications increased 0.113% (+0.029% to +0.203%). That repeat also flagged smaller increases in native React TSX and protocol parsing.

Build the parent and the release with Rust 1.99.1 and `cargo build --locked --release -p ibex-cli --features jit --bin ibex3`. On each host make two identical copies of each build with equal length filenames. Use the same bytecode with `--jit --print-fuel`, checking output and fuel on every run. Warm each copy once per input, shuffle the applications every round and rotate the four executables in randomized blocks of four. Use 100 rounds per application per Mac. Within a round compare the sum for the two new copies with the sum for both parent copies. Compare the copies of each build to each other as a control. Report the median of paired changes.

On Linux x86-64, repeat the four-copy check for 80 rounds with the shop, position feed, access log, Prettier and SSE. On the Ryzen 5 3600, time inside the shop increased 3.885% (+1.020% to +6.306%) and position feed time increased 0.835% (+0.624% to +1.026%). Those two increases also appeared in the preceding 45 rounds. Interpret the remaining results cautiously. Even identical parent executables differed by 0.729% on Prettier CPU and 1.328% on access log in-app time.

Check both code layout and changes to dispatch before assigning a cause. Omitting just the lookup on a newly constructed RegExp still increased Exact shop time. Preserve the access log and RegExp gains. See the [measurements](../bench/js-engines-m6.md#checks-for-application-regressions) and the `literalPropertyDispatch` entry in [the results file](../bench/results-js-engines-m6-jit.json).
