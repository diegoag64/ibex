# RegExp v flag lacks string alternatives and properties of strings

**Status:** Open
**Systems:** ibex-compile, ibex-vm
**Author:** Claude
**Date:** 2026-12-14
**Related:** https://github.com/expo/ibex/issues/32

The compiler and VM now accept the ES2024 `v` flag, expose the `unicodeSets` getter, and support nested code-point sets, difference and intersection. See the `unicode_set_flags_and_code_point_operations` regression test.

Quoted string alternatives now work in all builds. The optional `intl`
feature supplies Unicode 17 emoji sequence data. With `intl` enabled,
Pi 0.84.2 passes both `--version` and `--help`, including the anchored
`/^\p{RGI_Emoji}$/v` check in `@earendil-works/pi-tui`. The pinned Node
26.7.0 comparison covers 3,953 RGI emoji and their component properties.

Keep the `regexp-v-flag` exclusion until the default test configuration
also has string properties and passes the relevant Test262 cases.
