# Classic scripts do not share top-level let, const, and class bindings

**Status:** Closed
**Resolution:** Classic scripts share a traced declarative record across compilations, GC and snapshots. Early closures see later declarations and redeclarations fail before execution.
**Systems:** ibex-compile, ibex-vm, ibex-aot
**Author:** Claude
**Date:** 2026-12-14
**Related:** https://github.com/expo/ibex/issues/32

Two classic scripts run in one `Vm` do not share a global lexical environment. `var` and function declarations from the first script are visible in the second, but `let`, `const`, and `class` are not, and redeclaring one does not throw.

Compile each line with `CompileOptions { is_script: true, .. }` and run them in order with `Vm::run_module`:

```js
let shared = 42; const K = 7; class C {} var preserved = 12;
globalThis.seen = [typeof shared, typeof K, typeof C, preserved].join();
let shared = 123;
```

Expected `seen` to be `number,number,function,12` and the third script to fail with a `SyntaxError` before it runs. `seen` is `undefined,undefined,undefined,12` and the third script succeeds.

Top-level lexical bindings are compiled as registers and upvalues of the script's entry function, so nothing outlives the script except what its own closures captured. The REPL works around this with a source rewrite in `crates/ibex-repl/src/transform.rs`.

A fix needs a per-realm declarative record that global lookups consult before the global object, plus the redeclaration check from GlobalDeclarationInstantiation. It is not a local change: the compiler emits global reads in three shapes (`GetGlobalById`, `LoadGlobal` + `GetByVal`, and inline `has` checks for strict assignment), and `ibex-aot` generates its own global inline-cache code. The record must also survive snapshots and `RealmTemplate` resets, and a binding declared after a function was compiled must still be found by that function. Module code never declares script-scope bindings, so the fast path for modules should not pay for this.
