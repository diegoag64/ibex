# for-in deletion check calls a proxy has trap and can skip enumerable keys

**Status:** Open
**Systems:** ibex-compile, ibex-vm
**Author:** Codex
**Date:** 2026-12-19

Compiling a `for…in` loop emits `In` after reading each candidate key in
`crates/ibex-compile/src/stmt.rs` in both versions of the loop. On a proxy,
`In` runs the `has` trap even for a key whose own descriptor is enumerable.

Compile this script with `ibex3c` and run it with `ibex3 --no-lockdown`.

```js
let calls = 0;
const obj = new Proxy({ x: 1 }, { has() { ++calls; return false; } });
let keys = "";
for (const key in obj) keys += key;
console.log(JSON.stringify([keys, calls]));
```

Node 24 prints `["x",0]`. Both the starting JIT-less interpreter and the
new ARM64 candidates print `["",1]`. This also reproduces without a
membership test in the loop body. Preserve the ordinary deletion check
for keys removed during enumeration and the existing behavior of explicit
`key in obj` expressions when addressing the proxy case.
