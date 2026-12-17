# Align spread-call fuel across interpreted and AOT closures

**Status:** Open
**Systems:** VM, AOT, fuel
**Author:** Codex
**Date:** 2026-12-17

A shop-related differential fixture found that passing arguments with array spread can change the reported fuel and pause count depending on whether the callee has a registered AOT entry. The JavaScript results agree. Both the preceding compiler at `285a52aa` and the literal-group compiler show the same discrepancy. Passing the same arguments directly gives identical fuel and pauses.

In the reduced test, three calls returning fresh two-field objects consumed 13 fuel with an interpreted callee and 5 with an AOT callee. With a grant of three, the runs paused four times and once, respectively. This held with both the benchmark runtime and a fresh runtime build. Instruction tracing shows that the totals first diverge at the first spread call. The intrinsic is `ReflectApply`. Its C forwarding path requires ready callee metadata, whereas the Rust path constructs an argument list and charges for its length.

Check cold and warm closures against the documented fuel model for forwarding and argument-list construction. Cover ordinary, AOT, stressed-GC and stepped-fuel runs, checking the output, total fuel and pauses. The 13 benchmark workloads in the literal study check the same fuel as their reference packages.
