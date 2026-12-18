# EarleyBoyer, Splay and GraphQL use more CPU after ARM64 direct entry

**Status:** Open
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-17

On M6 minis D and F, `6555eabd` reduced CPU time on Richards and RegExp by about 4% each compared with `16e647c2` (same runtime as `ac0ca214`). The two builds also differed on several workloads where time rose. The table combines the first run and the repeat, with 36 pairs per fixed input and 176 per application across the two machines.

| Workload | Paired time change | 95% bootstrap interval |
| --- | ---: | ---: |
| EarleyBoyer, process CPU | +1.929% | +1.872% to +2.092% |
| Splay, process CPU | +0.573% | +0.312% to +0.705% |
| graphql-engine, process CPU | +0.360% | +0.224% to +0.438% |
| server-position-feed, internal timer | +0.109% | +0.038% to +0.254% |

With the same executable, enabling direct calls increased EarleyBoyer CPU by 1.838% (+1.769% to +2.106%). On Splay the same comparison was inconclusive (+0.331%, −0.161% to +0.522%). Investigate the register initialization loop, how often calls take the fallback, and how much extra code each site emits. Check the GraphQL and position feed changes separately against the C build with outlining enabled.

Build both revisions with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Rotate them with a third run of the new binary under `IBEX_JIT_NO_ARM_ENTRY=1`. Run identical bytecode with `--jit --print-fuel`, adding `--no-lockdown --max-heap-mb 512` on fixed inputs. Compare fuel and output on every run. Separate the process CPU measurement from the internal timer. See `arm64DirectEntry.followup` in the [data](../bench/results-js-engines-m6-jit.json) for the controls, switches and samples.

## December 18 recheck

The change in `810748eb` reduced EarleyBoyer CPU by 6.127% (−6.314% to −5.928%) against the original `16e647c2` binary in 16 pairs on D and F. A separate repeat on both minis used the same four binaries with 20 rounds per fixed input and 96 per application per mini.

| Workload against `16e647c2` | Change | 95% bootstrap interval |
| --- | ---: | ---: |
| Splay, process CPU | −0.360% | −0.523% to −0.046% |
| graphql-engine, process CPU | −0.081% | −0.166% to +0.008% |
| server-position-feed, internal timer | +0.417% | +0.278% to +0.537% |

Keep this open for the position feed. Its internal time fell 0.394% against the immediate predecessor, `3561157a`, in the same repeat. Compare that change with +0.053% (−0.121% to +0.157%) from switching paired stores on in the same executable. See `arm64PairedStores.followup` and `arm64PairedStores.targetedRepeat` in the [data](../bench/results-js-engines-m6-jit.json).
