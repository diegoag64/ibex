# Sloppy arguments writes leave the corresponding parameter unchanged

**Status:** Open
**Systems:** ibex-compile, ibex-vm
**Author:** Codex
**Date:** 2026-12-15

In a classic script, a write to an index of the mapped `arguments` object should update the corresponding simple parameter. The parameter and a closure reading it both retain the old value in Ibex.

```js
function f(x) {
  const read = () => x;
  arguments[0] = 7;
  return [x, read(), arguments[0]];
}
console.log(JSON.stringify(f(3)));
```

Compile with `ibex3c --script` and run with `ibex3`. Node prints `[7,7,7]`. Ibex prints `[3,3,7]` at both `e412681` and `ddd517f`. Adding `"use strict"` makes `[3,3,7]` the expected result.
