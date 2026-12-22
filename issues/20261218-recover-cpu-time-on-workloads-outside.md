# Recover CPU time in PostCSS and the Linux app suite after the Map lookup change

**Status:** Open
**Systems:** ibex-vm, ARM64, x86-64, benchmarks
**Author:** Codex
**Date:** 2026-12-18
**Severity:** P0

Compare `540cde06` with `e0fd5a94`. Each percentage is the median paired change in process CPU with a 95% bootstrap interval. Use the same bytecode in both processes. Keep the MiniSearch gain of −1.254% (−1.340% to −1.158%) across 1,356 M6 pairs when reducing costs on other workloads.

| M6 workload | First two batches | Extra measurements | All release pairs | Same executable |
| --- | ---: | ---: | ---: | ---: |
| PostCSS | +0.447% (+0.220% to +0.819%) | +0.393% (+0.274% to +0.516%) | +0.415% (+0.294% to +0.525%) | +0.054% (−0.087% to +0.211%) |
| Richards | +1.404% (+0.261% to +2.478%) | +0.598% (−1.340% to +2.738%) | +0.938% (−0.192% to +2.139%) | +0.080% (−0.648% to +0.860%) |
| EarleyBoyer | +0.677% (+0.259% to +1.712%) | +0.979% (−0.148% to +4.476%) | +0.736% (+0.294% to +1.783%) | −0.048% (−1.857% to +1.375%) |

PostCSS had 756 release pairs and 270 pairs using the diagnostic executable. Each fixed workload had 96 release pairs and 48 diagnostic pairs. The diagnostic switch controls dispatch inlining and continuing directly to the numeric probe. All modes include the shared search. Test the cost of the common code separately and compare the instruction layout in dispatch before attributing these differences to Map calls.

On Linux x86-64, the total for ten apps changed by +0.077% (+0.010% to +0.147%) over 96 rounds. GraphQL changed by +0.336% (+0.181% to +0.515%), Prettier by +0.358% (+0.231% to +0.420%). Removing the dispatch inlining and folding the numeric continuation into the original C helper produced +0.447% (+0.400% to +0.492%) for the total. The macOS dispatch code is absent on Linux.

Build each revision with `cargo build --offline --release --locked -p ibex-cli -p ibex-compiler-cli --bin ibex3 --bin ibex3c --features jit -j 4`. Use the frozen inputs from [the measurements](../bench/js-engines-m6.md#numeric-map-lookups-on-arm64). Run `ibex3 --jit --print-fuel` with `--no-lockdown --max-heap-mb 512` added for fixed work, alternating order in pairs. Check outputs and fuel. Repeat with all three binaries rotating on separate cores on 450b. The [data](../bench/results-js-engines-m6-jit.json) under `arm64MapNumericProbes` include both diagnostic patches, settings, per-host load and every paired timing.
