# Recover M6 RegExp and application time after shortening field reads

**Status:** Open
**Systems:** VM, JIT, macOS ARM64
**Author:** Codex
**Date:** 2026-12-19
**Severity:** P0

Against `fa4ab075`, the build with shorter field reads used 0.281% more CPU (0.172 to 0.404) on RegExp across 60 pairs. Total CPU across all eight fixed workloads fell 0.97%. Keep the improvements on the other workloads while recovering the RegExp and application costs below.

| Workload | CPU, 120 pairs | CPU, 96 rounds of two copies each | In app, two copies each |
|---|---:|---:|---:|
| total | +0.070% (+0.011 to +0.114) | +0.009% (−0.034 to +0.068) | −0.289% (−0.301 to +0.005) |
| prettier-format-js | +0.241% (+0.150 to +0.371) | +0.057% (+0.003 to +0.149) | +0.000% (+0.000 to +0.000) |
| react-dom-ssr | +0.296% (+0.106 to +0.530) | +0.278% (+0.125 to +0.401) | +0.000% (+0.000 to +0.000) |
| search-etl-minisearch | +0.473% (+0.329 to +0.602) | +0.290% (+0.206 to +0.454) | +0.000% (+0.000 to +0.000) |
| server-position-feed | +0.837% (+0.384 to +1.152) | +0.967% (+0.686 to +1.042) | +1.048% (+0.872 to +1.209) |

RegExp, React server rendering and the position feed each had identical compilation trace lines before and after the change. Comparing the same executable with both optimizations on and off on two hosts showed no clear RegExp difference. Check native code layout and startup as well as generated code. Recording the guard explicitly on the preceding store cost 1.10% on RegExp in a separate trial.

Build both revisions with Rust 1.99.1 and `cargo build --locked --release -p ibex-cli --features jit --bin ibex3`. Use identical precompiled workloads with `--jit --print-fuel`. For the fixed V8-v7 workload include `--no-lockdown --max-heap-mb 512`. Verify output and fuel, warm each executable on each workload, then rotate the four paths from a random start every four rounds for 32 rounds per host. Divide the new copies’ summed time by the parent copies’ sum within each round. Intervals are individual 95% resampling limits. See the [measurements](../bench/js-engines-m6.md#reusing-checked-field-addresses-on-aarch64) and `fieldAddresses` in the [data file](../bench/results-js-engines-m6-jit-followup.json).

## Follow-up after the forward jump change

Relative to `481e6497`, the [forward jump change](../bench/js-engines-m6.md#following-a-forward-jump-after-an-array-filter) recovered 1.033% of in-app position-feed time across 120 pairs and 1.252% across 96 rounds of two copies each. These comparisons have a different baseline from the table above. The RegExp CPU interval included zero.

Prettier used another 0.102% CPU (0.010 to 0.202) in the pairs and 0.093% (0.014 to 0.150) with copies. Its in-app median did not change. Check startup and code layout while retaining the position-feed gain. The 0.122% React CPU increase in pairs did not clearly repeat with copies. The access log took 0.249% more in-app time with copies, but its intervals included zero in the pairs and in a longer 160-iteration run. The same procedure above applies with 40 pairs and 32 rounds with copies per Mini. See `forwardJump` in the [data file](../bench/results-js-engines-m6-jit-followup.json).
