# ARM64 JIT drops two fuel ticks when forced to compile a protocol helper

**Status:** Closed
**Resolution:** The ARM64 typeof fix in 1669f1dc preserves the object branch and its backedges. All 31 fixed thresholds and forced adaptive entry now match the interpreter on both protocol inputs.
**Systems:** VM, JIT, ARM64
**Author:** Codex
**Date:** 2026-12-17

On macOS ARM64 at `0ec54732`, the interpreter and adaptive JIT each spend 2,064,669 ticks on `protocols-msgpack-xml-csv`. Forcing the JIT to compile function 394 gives the same output but spends 2,064,667 ticks. The adaptive JIT currently declines that helper. A prototype that admitted more callers also lost two ticks, so it was discarded.

Build the release CLI with the JIT feature and stage the input with Node 26.15.1 using `node bench/real-apps.mjs --only protocols-msgpack-xml-csv --jit --samples 1`. The bytecode SHA-256 was `280cab2975a6d4f2c9efc5ab39c87fb23b65c1c3bbd88e73ed37fb688949951e`.

```sh
input="$HOME/.cache/ibex3-real-apps/work/protocols-msgpack-xml-csv.ibc"
target/release/ibex3 --print-fuel "$input"
target/release/ibex3 --jit --print-fuel "$input"
IBEX_JIT_TRACE_DEOPT=1 IBEX_JIT_ONLY_FN=394 target/release/ibex3 --jit --print-fuel "$input"
```

In the forced run the JIT logged 18 exits at PC 7, a template allocation. The unmodified build compiled the function twice and took nine exits per compilation. The prototype compiled it once and took nine exits, with the same two missing ticks. Compare fuel at entry, each interpreter resumption and any retirements before changing admission. The trace alone does not establish which path missed a charge.

The same 31 fixed JIT call thresholds on mini D with `0ec54732` and mini F with `bbc74b2c` gave identical results. For every tested threshold from 1 through 2,048, the trace showed 18 exits at PC 7. The deficit varied between two and three ticks. At 5,000 and 10,000 the helper stayed interpreted and the charge matched. See `arm64RepeatedLiterals.forcedThresholds` in the [data](../../bench/results-js-engines-m6-jit.json).

On December 19 we reproduced the deficit using the original binary and bytecode on three M6 minis. At PC 3, `JTypeOf8` tests tag 1. Before [1669f1dc](https://github.com/expo/ibex/commit/1669f1dcd79a2ba4209f852c8407c26421cccd3c) the ARM64 emitter returned false for that test on ordinary objects. The helper returned an empty object at PC 7 and skipped the loop. With the correct test it reaches PC 17. Restoring only the former object test in `70b721d9` reproduced every deficit on mini F. The [replay](../../bench/js-engines-m6.md#arm64-object-branches-and-loop-fuel) covers the original and current bytecode. The regression test `object_branch_preserves_loop_charges_across_refills` checks both the total and the pause sequence.
