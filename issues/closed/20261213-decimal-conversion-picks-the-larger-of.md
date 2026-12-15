# Decimal conversion picks the larger of two equidistant shortest strings

**Status:** Closed
**Resolution:** Use the same shortest decimal with ties to even for static numeric keys and runtime strings, including the JIT fixed-point formatter. Verify the lower neighbor at powers of two.
**Systems:** VM, JIT
**Author:** Codex
**Date:** 2026-12-13

Compile the following with `ibex3c --script half.js -o half.ibc` and run
`ibex3 --no-lockdown half.ibc` with and without `--jit`.

```js
print(String(2 ** 50 + 0.25));
```

Ibex prints `1125899906842624.3`. Node 24.13.1 and Bun 1.4.5 print
`1125899906842624.2` when evaluating the same expression with `console.log`.
Both strings round back to the original number. The second has the even
final digit.

This predates the mixed execution change in `d6d11ef`. The interpreter and
JIT agree on both `51106c3` and `d6d11ef`. Check the rounding choice in
`crates/ibex-vm/src/string.rs` and the fixed-point shortcut in
`crates/ibex-vm/src/jit_rt.rs` together.
