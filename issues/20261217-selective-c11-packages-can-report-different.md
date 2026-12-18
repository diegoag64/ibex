# Selective C11 packages can report different fuel for the same bytecode

**Status:** Open
**Systems:** AOT, VM
**Author:** Codex
**Date:** 2026-12-17

On macOS ARM64, the packaged MiniSearch benchmark reports 6,786,193 fuel units with an empty native function table and 6,786,194 with function 80 enabled. Four alternating runs reproduced each count. Both cases use the same module and produce every expected result. Function 80 forwards a term to the captured `searchProcessTerm` function from a `flatMap` callback. Enabling the other 35 selected functions without function 80 restores the original count.

The measurement uses `--print-fuel` with the default unlimited budget. With an explicit 10,000,000-unit limit the two tables both report 6,785,864. With 32,768-unit steps both pause 207 times and report 6,785,884. The observed discrepancy depends on how fuel is granted.

The broader screen also rejected selections in GraphQL, Hono, PostCSS and Prettier that returned the expected output with different fuel. Five PostCSS constructors accounted for the discrepancy in that workload. A separate fix for custom length getters restored parity for the original 50-function protocol selection. The suite record gives the scored module hashes, selected function IDs and expected fuel for each attempt. The confirmation uses only packages that match bytecode fuel. [Suite measurements](../bench/jitless-arm-mobile.md#profile-guided-packages-across-all-13-apps)

Four PostCSS constructors now match ordinary execution when compiled. At direct, spread and forwarded `super()` calls, generated code resumes the interpreter at the call with the original frame and fuel. Selecting 53 functions including those four produced 4,202,194 units with unlimited fuel. With 32,768-unit steps the same selection matched the empty package at 5,449,398 units and 166 pauses. Adding PostCSS function 86 (`Node`) still costs one extra unit with unlimited fuel.

Hono function 248 exposed a separate discrepancy at cached JavaScript setters. The training input consumed 94,229 fewer units when this function was native. Resuming the interpreter at the named store restores the expected output and fuel with function 248 alone and with all eight dispatch-selected functions. Both selections now use 140,235,249 units on the training input and 3,802,139 on the scored input. Own and inherited setter cases also match across finite fuel grants, throws and GC stress.

Prettier’s native spread call (function 403), cold forwarded entry (2297), and dynamic `Reflect.apply` proxy trap (381) exposed three separate accounting differences. The runtime now records a resumable return site and charges forwarded guest entries consistently. In a controlled function-table test, excluding function 2546 let the long input finish at 64 MiB with stepped fuel. The independently rebuilt 120-function list passed the stepped test but ran out of memory with unlimited fuel during profile training. The 89-function package passes both. These larger selections remain open for memory investigation. [Formatter results and selection details](../bench/jitless-arm-mobile.md#checking-the-larger-formatter-selection-at-the-default-heap-limit)

GraphQL exposed a finite-grant discrepancy in expanded calls to bound methods. Compiling function 373 (`getFields`) consumed ten fewer units on both Android phones. Routing the bound call through the existing resumable helper restores the interpreter count and pauses, including with the complete native visitor selection. Function 733 (`Executor`) still adds one unit on the short, training and scored inputs. On the scored input this persists when its native body immediately resumes the interpreter at PC 0. [Android package measurements](../bench/jitless-arm-mobile.md#bound-graphql-calls-and-postcss-position-lookups-on-android)

Success means matching ordinary execution for the same input, grant policy, result sequence and selected function table. Recheck the original MiniSearch cases under both finite and unlimited fuel, and repeat the other failing app selections.
