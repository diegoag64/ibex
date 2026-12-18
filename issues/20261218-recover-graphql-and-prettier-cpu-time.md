# Recover GraphQL and Prettier CPU time on M6 after the indexed loop change

**Status:** Open
**Systems:** ibex-ssa, ibex-vm, benchmarks
**Author:** Codex
**Date:** 2026-12-18
**Severity:** P0

On macOS ARM64, child process CPU time rose on two applications at `e5f4bcf7` compared with `5585a204`. The increases repeated across a separate set of runs with the same bytecode. Output and fuel agreed throughout.

| Application | 126 paired runs | 288 separate repeats |
| --- | ---: | ---: |
| graphql-engine | +0.250% (+0.133% to +0.476%) | +0.426% (+0.303% to +0.493%) |
| prettier-format-js | +0.379% (+0.062% to +0.693%) | +0.490% (+0.411% to +0.606%) |

Build the two revisions with `cargo build --release --locked -p ibex-cli --features jit --bin ibex3`. Use the same compiler for both. Generate the bundles with `node bench/real-apps.mjs --bun --jit` and run each binary with `--jit --print-fuel` on each application's saved bytecode. Reverse order after every pair, compare child user plus system time and check output and fuel. See [measurements and controls](../bench/js-engines-m6.md#indexed-arithmetic-and-map-key-iterators-on-macos-arm64) and the samples in `arm64IndexedProductsAndMapKeys`.

Neither application allocated a key iterator through the new shortcut in the instrumented run. Neither showed a wide product in the optimized instruction dump. On F the product change alone reproduced the cost. Omitting the Map shortcut on D still showed a Prettier increase. Varying dispatcher alignment failed to show a consistent recovery across hosts. The cause remains open.

Recheck both applications alongside MiniSearch and fixed-work Crypto so a fix preserves the measured gains.

## Follow-up at 9df7dfec

Minis D and F reproduced the earlier executable and each ran 96 rounds of all three builds with the same bytecode. Against `43ea662a`, GraphQL used 0.332% less CPU and Prettier used 0.167% less. Against `5585a204`, GraphQL measured +0.281% (−0.093% to +0.489%) and Prettier +0.203% (+0.071% to +0.348%). The remaining Prettier increase keeps this issue open. MiniSearch and fixed-work Crypto still used less CPU than at `5585a204`. See [the three-build comparison](../bench/js-engines-m6.md#numeric-fields-across-object-layouts-and-direct-calls-on-arm64) and `arm64NumericLayoutsAndCalls.recovery`.
