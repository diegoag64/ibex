# Proxy index reads change fuel under forced garbage collection

**Status:** Open
**Systems:** VM, Fuel
**Author:** Codex
**Date:** 2026-12-12

Compile the following as a script with `ibex3c --script proxy.js -o proxy.ibc`.

```js
let hits = 0;
const arr = new Proxy([4, 5, 6], {
  get(target, key) { ++hits; return target[key]; }
});
let sum = 0;
for (let i = 0; i < arr.length; i++) sum += arr[i];
print(sum, hits);
```

Run `ibex3 --no-lockdown --print-fuel proxy.ibc` with `IBEX_GC_STRESS=0` and
`IBEX_GC_STRESS=1`. Both print `15 7`. Fuel falls from 6 to 3 under stress
in the interpreter and with `--jit --jit-threshold 4`. Reproduced on Linux
x86-64 at `7be8463` and `cecea80`. With `--fuel 5` the interpreter stops in
`get` under ordinary collection but completes under stress.

In `crates/ibex-vm/src/dispatch.c`, `ibex_try_push_proxy_get_frame` can
allocate a string for an uncached numeric key only outside GC stress.
Its direct frame entry in `L_call_proxy_get_slow` spends a tick. The fallback
uses `ibex_slow_get_by_val` and ultimately `proxy_get` in `proxy.rs`.
Check that both routes charge the same trap entry cost, including at a fuel
pause. Keep the trap count and order unchanged.
