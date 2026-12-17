# Selective C11 packages can report different fuel for the same bytecode

**Status:** Open
**Systems:** AOT, VM
**Author:** Codex
**Date:** 2026-12-17

On macOS ARM64, the packaged MiniSearch benchmark reports 6,786,193 fuel units with an empty native function table and 6,786,194 with function 80 enabled. Four alternating runs reproduced each count. Both cases use the same module and produce every expected result. Function 80 forwards a term to the captured `searchProcessTerm` function from a `flatMap` callback. Enabling the other 35 selected functions without function 80 restores the original count.

The measurement uses `--print-fuel` with the default unlimited budget. With an explicit 10,000,000-unit limit the two tables both report 6,785,864. With 32,768-unit steps both pause 207 times and report 6,785,884. The observed discrepancy depends on how fuel is granted.

The broader screen also rejected selections in GraphQL, Hono, PostCSS and Prettier that returned the expected output with different fuel. Five PostCSS constructors accounted for the discrepancy in that workload. A separate fix for custom length getters restored parity for the original 50-function protocol selection. The suite record gives the scored module hashes, selected function IDs and expected fuel for each attempt. The confirmation uses only packages that match bytecode fuel. [Suite measurements](../bench/jitless-arm-mobile.md#profile-guided-packages-across-all-13-apps)

Success means matching ordinary execution for the same input, grant policy, result sequence and selected function table. Recheck the original MiniSearch cases under both finite and unlimited fuel, and repeat the other failing app selections.
