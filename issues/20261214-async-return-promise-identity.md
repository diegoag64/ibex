# An async function can return its input Promise and run reactions early

**Status:** Open
**Systems:** ibex-compile, ibex-vm
**Author:** Codex
**Date:** 2026-12-14
**Related:** LLP 0005.003, LLP 0032 §8.452

Compile the following as a script. Run it in the interpreter and with `--jit`.

```js
async function copy(p) { return p; }
const p = Promise.resolve(7);
const q = copy(p);
console.log(q === p);
q.then(() => console.log("copy"));
Promise.resolve().then(() => console.log("first")).then(() => console.log("second"));
```

Node 24.13.1 and Bun 1.4.5 print `false`, `first`, `second`, `copy`. On 45f3a29e and 68940c38 both Ibex modes print `true`, `copy`, `first`, `second`. The async driver's synchronous return uses `Promise.resolve`, which can hand back the argument. A fresh wrapper that immediately attaches a native reaction still misses the queued adoption step.

Keep the synchronous lookup of `then`, the pending and rejected paths, species access at job time and the order of the two jobs. Cover a constructor getter installed after the return and a stepped drain with insufficient fuel. Budget exhaustion and allocation failures must propagate through the VM.
