# Call depth cannot be raised above 4,096 frames

**Status:** Closed
**Resolution:** VmConfig now supports up to 65,536 frames with proportional register storage, an independent 2,047 native re-entry limit and unchanged AOT and JIT guards.
**Systems:** ibex-vm
**Author:** Claude
**Date:** 2026-12-14
**Related:** https://github.com/expo/ibex/issues/32

`VmConfig::max_frames` cannot exceed `DEFAULT_MAX_FRAMES` (4,096). `Vm::new` now rejects a larger value; before 2026-12-14 it clamped silently. Recursion through a builtin that calls back into JS reaches the limit sooner, because each level spends more than one frame:

```js
var n = 0;
function plain() { n++; plain(); }                      // RangeError at n = 4093
function viaForEach() { n++; [1].forEach(viaForEach); } // RangeError at n = 2047
function viaSort() { n++; [2, 1].sort(function (a, b) { viaSort(); return a - b; }); } // n = 1365
```

Browser engines allow roughly 10,000 plain frames.

The frame limit is also the only thing bounding native stack use. A builtin that calls back into JS recurses on the native stack once per re-entry, and commit `61f16b01` removed the explicit native-stack guard because 2,047 re-entries fit a 2 MiB thread with optimized dispatch. Raising the frame limit therefore needs three things together: a separate limit on `Vm::nested_rust_depth` (or a native stack-pointer check) so re-entry depth stays where it is today, a register stack that scales with `max_frames` (it is fixed at `DEFAULT_REG_STACK_LEN`), and the same review for `AOT_MAX_DEPTH`.
