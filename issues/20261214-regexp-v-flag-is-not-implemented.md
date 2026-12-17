# RegExp v flag lacks string alternatives and properties of strings

**Status:** Open
**Systems:** ibex-compile, ibex-vm
**Author:** Claude
**Date:** 2026-12-14
**Related:** https://github.com/expo/ibex/issues/32

The compiler and VM now accept the ES2024 `v` flag, expose the `unicodeSets` getter, and support nested code-point sets, difference and intersection. See the `unicode_set_flags_and_code_point_operations` regression test.

The remaining work is string-valued Unicode properties and `\q{...}` string alternatives in character classes. Keep the `regexp-v-flag` feature exclusion in `scripts/test262.mjs` until both parsers and the matcher support them.
