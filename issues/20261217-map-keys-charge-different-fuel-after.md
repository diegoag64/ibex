# Map keys charge different fuel after exactly 64 deletions under GC stress

**Status:** Open
**Systems:** VM, Fuel
**Author:** Codex
**Date:** 2026-12-17

Compile as a script with `ibex3c --script boundary.js -o boundary.ibc`.

```js
const m = new Map();
for (let i=0; i<65; ++i) m.set(i, i);
for (let i=0; i<64; ++i) m.delete(i);
for (const k of m.keys()) print(k);
```

Run `ibex3 --no-lockdown --print-fuel boundary.ibc` with `IBEX_GC_STRESS` unset and then with `IBEX_GC_STRESS=1`. Both print `64`. Fuel rises from 128 to 132 under stress. Changing only the deletion count to 63 gives 128 in both modes. With 65 deletions both charge 132.

Reproduced on the 450b at `5a0daa82` in the interpreter. The C iterator in `dispatch_iter_next.inc.c` returns to the slow path after more than 64 consecutive deleted entries. GC stress selects the Rust iterator in `iter_ops.rs`, which charges four ticks for every complete block of 64. Reconcile this boundary across iterator paths and check the returned key, exhaustion and the fuel pause sequence.
