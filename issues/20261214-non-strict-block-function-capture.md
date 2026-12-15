# Non-strict loop callbacks capture the last block function

**Status:** Open
**Systems:** Compiler, Modules
**Author:** Codex
**Date:** 2026-12-14

Save this as `loop.cjs` and compare `node loop.cjs` with `ibex loop.cjs`.

```js
const results = [];
for (const id of [1, 2]) {
  let count = 0;
  function read() { return [id, count]; }
  results.push(() => { count++; return read(); });
}
console.log(JSON.stringify(results.map(fn => fn())));
```

Node v26.7.0 prints `[[1,1],[2,1]]`. The optimized Ibex runner at
`07d4133` and `3ef59b0` prints `[[2,0],[2,1]]`. Strict CommonJS
and ESM match Node. In a socket handoff test, callbacks from the
first child checked the second child's completion state, so one
reply went unreported despite both children exiting successfully.

Check the block and outer bindings separately. In non-strict JS,
Oxc 0.158.0's binder can move the plain function's symbol to the
enclosing variable scope. A fix needs to preserve visibility after
the loop while keeping the reference inside each iteration local.
Also check invocation before the declaration and after an assignment.
