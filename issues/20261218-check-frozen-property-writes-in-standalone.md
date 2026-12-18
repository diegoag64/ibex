# Check frozen property writes in standalone script mode

**Status:** Open
**Systems:** ibex-compile, ibex-vm, ibex-compiler-cli
**Author:** Codex
**Date:** 2026-12-18

The standalone compiler accepts a script without a strict directive but an ordinary property assignment to a frozen object throws. Check whether standalone script mode should follow classic script assignment semantics. The compiler option for parsing scripts and the option for a shared browser realm are separate. See `CompileOptions::classic_script` in `crates/ibex-compile/src/lib.rs` and the `sloppy_script` predicate in `crates/ibex-compile/src/script.rs`.

Save this as `reduced.js`.

```js
function update(row) { row.score = 88; }
var frozen = Object.freeze({score:7});
update(frozen);
console.log(frozen.score);
```

```sh
ibex3c --script reduced.js -o reduced.ibc
ibex3 --no-lockdown --print-fuel reduced.ibc
ibex3 --jit --no-lockdown --print-fuel reduced.ibc
node -e 'require("node:vm").runInThisContext(require("node:fs").readFileSync("reduced.js", "utf8"))'
bun -e 'require("node:vm").runInThisContext(require("node:fs").readFileSync("reduced.js", "utf8"))'
```

On macOS ARM64 both Ibex modes raise a TypeError at the assignment and exit with status 1 on `d085cfaa` and `58f18315`. Both runs used bytecode compiled at `d085cfaa`. With classic script evaluation, Node 26.15.1 and Bun 1.4.5 print 7 and exit successfully. Running the file directly with Node also prints 7. Running it directly with Bun throws. A separate test with an explicit strict directive in the function and a caught exception agrees across all three engines.

Keep the strict write and setter behavior intact. Cover both standalone and shared-realm scripts when settling the CLI contract.
