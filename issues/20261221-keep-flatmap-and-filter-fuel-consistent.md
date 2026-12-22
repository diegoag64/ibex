# Keep flatMap and filter fuel consistent across callback compilation modes

**Status:** Open
**Systems:** VM, AOT, Array callbacks, Fuel
**Author:** Codex
**Date:** 2026-12-21

At [892e11cf](https://github.com/expo/ibex/commit/892e11cf930415c06d7c432e66736d9ec58be7ea) on macOS ARM64 and Linux x86-64, a two-element flatMap followed by a guarded filter prints `2` in all modes but charges 3 units in the interpreter and 4 in the default AOT executable. Selecting only the callback for AOT also charges 4. With a finite grant of 9,000,000 all three charge 3. This affects fuel comparisons and reproducibility.

Save this as `case.js`. The assignment keeps the capture in a cell. The push and initial filter warm the array guards.

```js
function proc(x) { return x }
function wrapper(f, n) {
  f = f
  const a = ["A", "B"]
  const tmp = []
  tmp.push("abc")
  tmp.filter(x => !!x)
  let count = 0
  for (let q = 0; q < n; q++) {
    const cb = x => f(x)
    count += a.flatMap(cb).filter(x => !!x).length
  }
  return count
}
print(wrapper(proc, 1))
```

```sh
cargo build --release --locked -p ibex-compiler-cli -p ibex-cli -p ibex-aot-rt
target/release/ibex3c --script case.js -o case.ibc
target/release/ibex3c --script --aot case.js -o case-aot
target/release/ibex3 --print-fuel case.ibc
./case-aot --print-fuel
./case-aot --print-fuel --fuel 9000000
```

Replacing the identity with `x.toLowerCase()` also reproduces this. At 69 iterations the totals are 275 and 276. Without the warmup both charge 275 in unlimited mode. In MiniSearch the mismatch persisted when the compiled callback delegated its entire body to the interpreter. Bisection of the native entry table isolated callback 82 on both architectures.

[The C flatMap path](../crates/ibex-vm/src/dispatch_fast_w25.c) requires a verified callback. Its fresh output is packed. [Rust's default species allocation](../crates/ibex-vm/src/array.rs) starts a zero-length result as holey. [The filter guard](../llp/0007.021-wave19-callprop-hof-gval-iter-promise.rfc.md#22-guarded-array-hof-compiler-inlining-ibex-compilesrcarray_hof_inliners-exprrs-fast_pathsrs) chooses a bytecode loop for packed arrays, charging a backedge here.

A local experiment allocated packed values for empty default species results. The small test then charged 4 in all modes. MiniSearch charged 1,358,038 both with unlimited fuel and with a large finite grant. Resuming every 4,096 units still cost two extra units, and every 9,997 cost five extra. Those deltas also occur on main. Check the two effects independently. Keep sparse and custom species behavior intact. The [raw evidence](../bench/results-js-engines-20261221.json) under `selectiveCompilation` includes the source variants and counters.
