# RegExp and application CPU rise after ARM64 indexed method changes

**Status:** Open
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-17

On M6 minis D and F, `ac0ca214` reduced CPU time on RayTrace by 1.40% compared with `2e49b5f4`. RegExp used more CPU in both batches on both minis. The repeat added 16 pairs to the first eight for RegExp and Richards, and 64 to the first 48 for each application per mini.

| Workload | Paired CPU change | 95% bootstrap interval |
| --- | ---: | ---: |
| RegExp | +1.45% | +1.25% to +1.55% |
| Richards | +0.22% | +0.155% to +0.364% |
| All 13 applications | +0.106% | +0.065% to +0.153% |
| async-sse-pipeline | +0.476% | +0.219% to +0.702% |
| css-linter-postcss | +0.406% | +0.265% to +0.534% |
| edge-api-hono | +0.279% | +0.049% to +0.500% |
| graphql-engine | +0.243% | +0.159% to +0.309% |
| react-dom-ssr | +0.225% | +0.121% to +0.332% |
| protocols-msgpack-xml-csv | +0.140% | +0.018% to +0.275% |

The median change in total time measured inside the applications was +0.002%. The shop page took 0.51% longer (+0.245% to +0.789%) on its internal timer. This comparison uses a different control from the [previous shop page issue](20261217-shop-page-and-position-feed-slow.md).

Both RegExp diagnostics on F compiled function 8 with 1,760 hot bytes, 2,724 far bytes and 11 separate loop regions. Neither build compiled any functions for the SSE or Hono tests. These observations leave the cause open. Compare interpreter and native code layout, keeping the corrected fuel charges for methods that write named fields.

Build both releases with `cargo build --release --locked -p ibex-cli --bin ibex3 --features jit`. Alternate first position within pairs of rounds and use identical bytecode with `--jit --print-fuel`. Add `--no-lockdown --max-heap-mb 512` for the fixed inputs. Check the output and fuel on every run. Compare CPU time per process separately from the application's timer. The [data](../bench/results-js-engines-m6-jit.json) under `arm64IndexedMethods.phases.matched` and `arm64IndexedMethods.followup` include both batches. Exclude the five-way follow-up on E because other work raised its load.

## December 18 recheck

D and F compared `6555eabd` with the original `2e49b5f4` executable, using ten pairs per fixed input and 48 per application on each machine. RegExp used 2.296% less CPU (−2.451% to −1.908%), Richards 3.586% less (−3.723% to −3.367%) and RayTrace 1.701% less (−2.063% to −1.522%). Total application CPU fell 0.141% (−0.180% to −0.093%). The shop page’s internal time fell 0.606% (−1.073% to −0.120%).

Keep this open for GraphQL (+0.611% CPU, +0.454% to +0.755%) and React DOM SSR (+0.167% CPU, +0.085% to +0.307%). The position feed’s internal time also rose 0.139% (+0.016% to +0.321%). See `arm64DirectEntry.earlierComparison` in the same data file and the [comparison with the immediate predecessor](20261217-earleyboyer-splay-and-graphql-use-more.md).
