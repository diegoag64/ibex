# RegExp v flag is not implemented

**Status:** Open
**Systems:** ibex-compile, ibex-vm
**Author:** Claude
**Date:** 2026-12-14
**Related:** https://github.com/expo/ibex/issues/32

The ES2024 `v` (`unicodeSets`) flag is rejected:

```js
new RegExp("a", "v");            // SyntaxError: Invalid RegExp flag 'v'
/a/v.flags;                      // compiles, then the same SyntaxError at runtime
/[\p{L}--[a-z]]/v.test("A");     // compile error: Invalid character class range in Unicode RegExp
"unicodeSets" in RegExp.prototype; // false
```

Expected no errors, `true` from the set-difference test, and a `unicodeSets` getter.

`scripts/test262.mjs` skips the `regexp-v-flag` feature as "not yet implemented". The compile-time validator in `crates/ibex-compile/src/regexp_validate.rs` accepts the flag letter but parses the pattern with `u` rules, and the runtime parser rejects the flag outright. The work is the flag itself, the `unicodeSets` getter, and class set syntax in both parsers and the matcher: difference (`--`), intersection (`&&`), nested classes, and `\q{...}` string alternatives.
