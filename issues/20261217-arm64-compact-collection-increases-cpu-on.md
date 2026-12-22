# ARM64 compact collection increases CPU on four fixed workloads and short apps

**Status:** Open
**Systems:** GC, VM, ARM64
**Author:** Codex
**Date:** 2026-12-17

On two M6 minis, `2596474d` reduced total CPU time across the eight fixed V8-v7 inputs by 0.81% relative to `e0e586fe`. Four workloads used more CPU across the first run and a repeat.

| Input | CPU change | 95% bootstrap interval | Pairs per host |
| --- | ---: | ---: | ---: |
| NavierStokes | +0.48% | +0.36% to +0.57% | 44 |
| RegExp | +0.21% | +0.10% to +0.42% | 44 |
| RayTrace | +0.35% | +0.01% to +0.65% | 20 |
| Richards | +0.30% | +0.015% to +0.42% | 20 |

The Richards repeat alone was inconclusive. The ten standalone and three additional applications together used 0.077% more CPU (+0.043% to +0.114%) across 112 pairs per host. In-app time was flat overall. The shop page took 0.61% longer and the access log took 0.21% longer. The position feed was 0.34% faster. The measurements do not identify a cause.

Build both releases with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Alternate first position across pairs of rounds. Use the same bytecode with `--jit --print-fuel`, adding `--no-lockdown --max-heap-mb 512` for fixed workloads. Verify output and fuel before comparing process CPU. The [data](../bench/results-js-engines-m6-jit.json) under `arm64CompactScan` include input hashes, command options, samples and order in `phases.matched`, `extraPairs` and `shortPairs`. Check any fix against Splay, EarleyBoyer and the full application set.
