# Small AOT fuel grants can stall Array.join

**Status:** Closed
**Resolution:** LLP 0031.016 and 0031.017 preserve all join charges and complete resumable traversals within bounded overdraw. One-shot entry stops at refusal and clears the continuation.
**Systems:** AOT, VM
**Author:** Codex
**Date:** 2026-12-15

Found while checking LLP 0031.009. Reproduces on Linux x86-64 with the control emitter and the new emitter using the 62280ed runtime, and with the earlier compiler and runtime from 2c10be0 at step 3. The reduced program has no string comparison.

In a temporary directory with release `ibex3c` on PATH and its matching AOT runtime available, run

```sh
printf '%s\n' 'print(new Array(1025).join(",").length);' > join-step.js
ibex3c --script --aot join-step.js -o join-step
./join-step --print-fuel
./join-step --step-fuel 1024 --print-fuel
timeout 2 ./join-step --step-fuel 1023 --print-fuel
timeout 2 ./join-step --step-fuel 3 --print-fuel
```

The first two runs immediately print 1024 and spend 1024 fuel. Both smaller grants time out (exit 124). A dense array of 1,025 numbers also stalls at step 3. Printing its length completes.

Expected all four runs to complete with the same answer and total fuel. Check the 1,024-unit charge in `join_elements` in `crates/ibex-vm/src/array_generic.rs`. A join can invoke getters and conversions before reaching the charge. Resuming must preserve those effects exactly once. See [LLP 0031.007](../../llp/0031.007-stepped-array-fill.rfc.md#charge) for the distinction between restartable and synchronous operations.
