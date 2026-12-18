# Align spread-call fuel across interpreted and AOT closures

**Status:** Open
**Systems:** VM, AOT, fuel
**Author:** Codex
**Date:** 2026-12-17

A shop-related differential fixture found that passing arguments with array spread can change the reported fuel and pause count depending on whether the callee has a registered AOT entry. The JavaScript results agree. Both the preceding compiler at `285a52aa` and the literal-group compiler show the same discrepancy. Passing the same arguments directly gives identical fuel and pauses.

In the reduced test, three calls returning fresh two-field objects consumed 13 fuel with an interpreted callee and 5 with an AOT callee. With a grant of three, the runs paused four times and once, respectively. This held with both the benchmark runtime and a fresh runtime build. Instruction tracing shows that the totals first diverge at the first spread call. The intrinsic is `ReflectApply`. Its C forwarding path requires ready callee metadata, whereas the Rust path constructs an argument list and charges for its length.

The GraphQL benchmark also differs when its visitor dispatcher uses `fn.apply(receiver, args)`. Selecting only function 1166 (`UniqueDirectivesPerLocationRule`’s `enter` method) kept the checksum and full result sequence identical. On the short selection input, bytecode used 6,567,584 fuel and the native selection used 6,567,580. The difference was also four on the full alternate input and the canonical input. As a diagnostic, we passed the same five visitor arguments explicitly through `call` on the short input. Both modes then used 6,567,412 fuel. The scored application retains the original call and excludes function 1166 from the new candidate lists. [GraphQL calibration data](../bench/results-jitless-arm-67-percent.json)

Check cold and warm closures against the documented fuel model for forwarding and argument-list construction. Cover ordinary, AOT, stressed-GC and stepped-fuel runs, checking the output, total fuel and pauses. The 13 benchmark workloads in the literal study check the same fuel as their reference packages.
