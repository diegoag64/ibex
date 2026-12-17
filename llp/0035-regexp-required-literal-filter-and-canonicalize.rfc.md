# LLP 0035: RegExp Bounded Interior-Literal Filter, 1/2/3-Byte Start Scan, and Exact `/i` & `/iu` Canonicalization

**Type:** RFC
**Status:** Implemented (2026-12-10 on the unlanded `feat/llp-0029-brimstone` branch as `0029.000`, after Pass 1 + Pass 2 blind 5-seat panel review by Neon, Fable, Astra, Opus, Grok; ported onto `main` `8bfcf504` and renumbered 2026-12-17, because `main` assigned 0029 to the opt-in JIT RFC)
**Systems:** VM, RegExp, SIMD
**Author:** Charlie Cheever
**Implementer:** Antigravity / Charlie Cheever
**Date:** 2026-12-10
**Related:** LLP 0003, LLP 0023, LLP 0034

---

## 1. Problem Statement

Auditing Brimstone's RegExp engine (`src/js/runtime/regexp/{required_literal_filter,match_start_filter}.rs` and `src/brimstone_icu_collections/build.rs`) against `ibex3`'s `crates/ibex-vm/src/regexp*.rs` reveals three concrete gaps (original flag-clone reuse was **dropped after Pass 1 panel review** because `try_fast_split_latin1` in `regexp_es2024.rs:629` already bypasses temporary sticky cloning and `matchAll` hits the exact `(h, flags)` cache):

1. **No interior required-literal skipping in `FastMatcher` / `AsciiDfa` / NFA (`regexp_fast_analyze.rs:16-21`, `regexp_dfa.rs:163-206`, `regexp_exec_fast.rs:420-497`):**
   - `ibex3` extracts `literal_prefix` **only** at offset 0 (`extract_literal_prefix` stops on the first non-literal), and `FastMatcher::RequiredByte(b)` only checks whether byte `b` appears *anywhere* in the haystack — on a hit it returns `Ok(None)` and discards the position, forcing `AsciiDfa::find_latin1` or `exec_next_into` to rescan from `start_index` one byte at a time.
   - Capture-free non-multiline patterns execute inside **`AsciiDfa::find_latin1` (`regexp_dfa.rs:163-206`) BEFORE reaching `exec_next_into`**, so any interior-literal or SIMD start filter MUST serve **both** `AsciiDfa::find_latin1` and `exec_next_into`.
2. **Scalar byte-by-byte start-set scanning (`regexp_dfa.rs:167-180`, `regexp_exec_fast.rs:468-489`, `regexp_fast.rs:647-683`):**
   - When `first_ascii_mask` / `AsciiDfa`'s `first_mask` / `FastMatcher::SingleClass` / `FirstByteMask` allows only 1, 2, or 3 ASCII start bytes (e.g., `/foo/i` → `'f'|'F'`, `/(?:http|ftp)/` → `'h'|'f'`, `/[<>&]/` → `'<'|'>'|'&'`), `ibex3` probes bytes one at a time via a scalar bitmask loop instead of SIMD `find_byte_simd` / `find_byte2_simd` / `find_byte3_simd`.
3. **ECMA-262 §22.2.2.8.2 `/i` and `/iu` `Canonicalize`, `CharClass`, `\w`/`\b`, and `\p{...}` bugs (`regexp.rs:232-308,514-547`, `regexp_exec.rs:161,256-265,652-665`, `regexp_unicode.rs:118`):**
   - Non-Unicode `/i` (`unicode == false`) per ECMA-262 §22.2.2.8.2 step 3 uses **full Unicode `toUppercase`**, returning `ch` unchanged if `toUppercase(ch)` produces `!= 1` code unit (`U+1F80` → `U+1F08 U+0399` stays `U+1F80`) or if `ch >= 0x80 && upper < 0x80` (`U+0131` `ı`, `U+017F` `ſ`). `ibex3` currently uses `char::to_lowercase()`.
   - Unicode `/iu` (`unicode == true`) requires exact Unicode Simple Case Folding (`CaseFolding.txt` `C` + `S`) across BMP and astral planes, PLUS five engine bugs caught during Pass 1 & Pass 2:
     a. `regexp_exec.rs:161,256-265` gates `unicode` matching on `unicode_utf16 = unicode && matches!(input, Utf16(_))`, breaking Latin-1 `/iu` classes (`/[\u017f]/iu.test("s")`).
     b. `CharClass::matches_non_ascii_mode` (`regexp.rs:238`) compares `cu >= fold(lo) && cu <= fold(hi)` (unsound because case folding is non-monotonic).
     c. `CharClass::matches_cp` (`regexp.rs:302`) never folds `astral_ranges`, and `Op::Backref` (`regexp_exec.rs:652-665`) compares UTF-16 units instead of code points in `/iu` mode.
     d. `\w` / `\W` (`CharClass.specials` at `regexp.rs:274-275`, `Op::Word` / `Op::NotWord`, and `Op::WordBoundary` `\b`/`\B`) use ASCII-only `is_word` even under `/iu`, missing `U+017F` (`ſ`) and `U+212A` (`K`) which fold to `'s'` and `'k'` (`is_word_unicode_icase`: `is_word(cp) || cp == 0x017F || cp == 0x212A`, verified against Node: `/[\w]/iu.test("\u017f") === true`, `/\bk\b/iu.test("\u212a") === true`).
     e. `UnicodeProp::matches_with_case` (`regexp_unicode.rs:118`) falls back to `to_uppercase()` / `to_lowercase()` instead of exact Simple Case Folding equivalence classes, causing `/\p{Lu}/iu.test("\u0131")` to wrongly return `true` (Node: `false`, because `U+0131` does NOT simple-case-fold to `'I'`!).

---

## 2. Design

### 2.1 Shared Budget-Admitted Latin-1 Start Filter & Bounded `RequiredLiteral` (`regexp_fast_analyze.rs`, `regexp_dfa.rs`, `regexp_exec_fast.rs`)

Add two lightweight compile-time prefilter structs on `CompiledRegExp`:

```rust
#[derive(Clone, Debug)]
pub(crate) struct RequiredLiteral {
    pub(crate) bytes: Box<[u8]>, // 2..=16 verbatim ASCII bytes
    pub(crate) min_off: u32,     // minimum UTF-16 code units from match start to literal start
    pub(crate) max_off: u32,     // u32::MAX if unbounded
}

#[derive(Copy, Clone, Debug, Default)]
pub(crate) struct SmallStartBytes {
    pub(crate) bytes: [u8; 3],
    pub(crate) count: u8, // 0 = disabled, 1..=3 = exact ASCII start set (only when non_ascii_bail == false)
}
```

- **Strict pre-search fuel admission:**
  - Every SIMD search (`find_bytes_index_of`, `find_byte_simd`, `find_byte2_simd`, `find_byte3_simd`) MUST cap the slice length **before** scanning to `max_scan = (*steps_left).saturating_mul(32)` (matching `RequiredByte` / `FirstByteMask` at `regexp_fast.rs:632-683`).
  - For a multi-byte literal of length `L`, restrict the search slice to `hay[from .. hay.len().min(from.saturating_add(max_scan).saturating_add(L - 1))]`. If absent and truncated by `max_scan`, set `*steps_left = 0` and return `Err(RegExpError::BudgetExceeded)`. If found at offset `off`, charge `((off + 1) / 32).max(1)` steps via `charge_fast_steps`.
- **Compile-time `extract_required_literal(ast, flags)`:**
  - Walks the AST propagating exact UTF-16 code-unit `Width { min: u32, max: u32 }` (in `/u` mode, wildcards/non-ASCII classes have width `[1, 2]`).
  - Under `/i`, only non-alphabetic ASCII bytes (`!b.is_ascii_alphabetic()`) qualify as verbatim literal bytes (`"://"`, `"---"`, `"</"` still qualify).
  - Selects the longest literal of length `2..=16`, preferring bounded `max_off < u32::MAX` and rarer delimiter bytes on ties.
- **Encoding-strict, mode-aware integration (fixing Pass 1 + Pass 2 Grok findings):**
  - **Sticky or `anchored_start` (`max_start == start_pos`):** NEVER jump `pos = lit_pos - max_off`! Only perform an optional bounded window reject over `[start_pos + min_off .. min(len, start_pos + max_off + L)]` (when `max_off != u32::MAX`) before attempting `run_at`/`try_at` at `start_pos`.
  - **Unanchored non-multiline Latin-1 search (`RegExpInput::Latin1(hay)` ONLY — UTF-16 arm in `exec_next_into` stays unit-indexed via `find_ascii_unit_utf16`!):**
    - Provide `CompiledRegExp::advance_latin1_start(hay, pos, cached_lit: &mut Option<usize>, steps_left) -> Result<Option<usize>, RegExpError>` called by BOTH:
      1. `AsciiDfa::find_latin1` (`regexp_dfa.rs:163-206`, unanchored branch only)
      2. `exec_next_into` (`regexp_exec_fast.rs:466-494`, Latin-1 unanchored branch only)
    - Inside `advance_latin1_start`:
      - If `required_literal` has `max_off < u32::MAX`: ensure `cached_lit >= Some(pos + min_off)` via budget-admitted `find_bytes_index_of`; if absent return `Ok(None)`; if `lit_pos > pos + max_off` jump `pos = lit_pos - max_off`.
      - If `small_start.count` is `1..=3` (and `!bail_non_ascii`): jump directly to the next matching byte at/after `pos` via budget-admitted `find_byte_simd` / `find_byte2_simd` / `find_byte3_simd`.
    - For `required_literal` with `max_off == u32::MAX`: run a single upfront budget-admitted presence check on `hay[start_index + min_off..]` before entering the unanchored loop (fast rejection when absent).
    - In `FastMatcher::SingleClass` and `FastMatcher::FirstByteMask`: when `!non_ascii_bail` and `popcount(ascii_mask) <= 3`, use budget-admitted `find_byte_simd` / `find_byte2_simd` / `find_byte3_simd`.

### 2.2 Three-Byte Start Scan (`find_byte3_swar` in `simd.rs`)

- `find_byte3_swar(haystack: &[u8], b1: u8, b2: u8, b3: u8) -> Option<usize>` scans eight bytes per step in safe Rust, with alignment, length and first-hit tests beside the two-byte scan.
- **Changed in the port (2026-12-17).** The branch implemented this with handwritten NEON, AVX2 and SSE2 kernels and split the tests into `simd_tests.rs`. Since then `main` moved every byte search in `simd.rs` to the certified Laser kernels and removed the handwritten ones, so the port keeps only the portable scan and leaves the tests in place. One- and two-byte start sets use the existing `find_byte_simd` / `find_byte2_simd`.

### 2.4 Delimiter-Shaped Programs Keep the General Scan (added in the port)

`main` gained a delimiter scan after the branch was cut (LLP 0003 §2, "Word runs and delimiters"). For a program that begins with `^` or one class followed by a literal, that scan must charge exactly what the general start loop charges. The start filter of §2.1 charges differently, so `exec_next_into` skips the filter for such a program whenever the delimiter scan's static conditions hold (no `i`, `u` or `m` flag and no Latin-1 first-byte mask), for inputs of any length. `IBEX_JIT_NO_DELIMITER_SCAN=1` therefore still changes no charge.

### 2.3 Exact ECMA-262 §22.2.2.8.2 `Canonicalize`, Sound `CharClass`, `\w`/`\b`, `\p{...}`, and `Backref` (`regexp_unicode.rs`, `regexp.rs`, `regexp_exec.rs`)

- **Exact `fold_cp(cp: u32, unicode: bool) -> u32`:**
  - **Non-Unicode `/i` (`unicode == false`):** Full `char::to_uppercase()` with single-char guard and `!(cp >= 0x80 && upper < 0x80)` guard (exact ECMA-262 §22.2.2.8.2 step 3; verified idempotent across all `0..=0xFFFF`).
  - **Unicode `/iu` (`unicode == true`):** Exact Unicode Simple Case Folding (`CaseFolding.txt` `C` + `S` mappings, compact `< 2 KiB` sorted run/delta table in `regexp_unicode.rs` covering BMP + astral).
- **Exact, fast compile-time `CharClass` range canonicalization for BOTH small and wide ranges (fixing Pass 2 Fable & Grok findings):**
  - Store `folded_ranges: Vec<(u32, u32)>` (sorted, disjoint, merged) built once at class compile time when `icase == true` (separate from `ranges` for `!icase`):
    - **Key mathematical insight (both exact AND `O(|table|)` for any range width, NEVER dropping identity code points!):**
      - For any source range `[lo, hi]`, the exact canonical image `{ fold(c) | c ∈ [lo, hi] }` equals:
        - `[lo, hi]` **minus** the discrete code points `s ∈ [lo, hi]` where `fold(s) != s` (unless another `c ∈ [lo, hi]` folds to `s`!), **union** `{ fold(s) | s ∈ [lo, hi] ∧ fold(s) != s }`!
      - Even simpler and equally exact without needing a separate non-`/u` static table:
        - Store a tiny sorted list of non-identity BMP mappings for `/iu` (the existing `< 2 KiB` Simple Case Folding table) AND a compact delta-run table for non-`/u` (`1,130` BMP entries compress to **`< 1.2 KiB`** as `(start, count, step, delta)` runs!).
        - For ANY range `[lo, hi]` (whether width 1 or width 65,536 like `[\u0100-\uFFFF]` or `[\u4E00-\u9FFF]`):
          1. Binary-search the non-identity mapping table for the slice of entries whose source `s ∈ [lo, hi]`.
          2. Every sub-interval of `[lo, hi]` **between** mapped sources consists purely of identity code points (`fold(c) == c`), so push those identity sub-intervals directly in `O(number of mapped entries in [lo, hi])` — **zero per-code-point iteration over unmapped blocks like CJK `U+4E00..=U+9FFF`!**
          3. For every mapped source `s ∈ [lo, hi]`, push its target `fold(s)` (including `ascii_bits` if `fold(s) < 128` under `/iu`!).
          4. Sort and merge adjacent/overlapping intervals once at compile time!
      - At match time when `icase == true`: compute `fc = fold_cp(cp, unicode)` and binary-search `folded_ranges` (plus `ascii_bits` if `fc < 128`). **100% mathematically identical to `{ fold(c) | c ∈ [lo, hi] }` for every BMP and astral range of any size, in `O(log R)` match time and `< 3 KiB` total `.rodata`!**
- **Complete `/iu` engine integration (fixing Neon & Astra Pass 1–2 findings):**
  1. **Latin-1 `/iu` `CharClass`:** Pass `unicode` directly to `cc.matches_mode(u, icase, unicode)` across `Op::Class`, `Op::PossessiveClass`, `Op::GreedyClass`, `scan_class_run`, `Op::Lookaround`, `optimize_possessive`, and `try_fast_single_atom`.
  2. **`\w` / `\W` & `\b` / `\B` under `/iu`:** Use `is_word_mode(cp, icase, unicode)` (`is_word(cp) || (icase && unicode && (cp == 0x017F || cp == 0x212A))`) in `CharClass::matches_mode`, `CharClass::matches_cp`, `Op::Word`/`Op::NotWord`, and `Op::WordBoundary` (preserving complement-before-fold semantics: `\W` under `/iu` matches `cp` iff `!(is_word(cp) || cp == 0x017F || cp == 0x212A)`).
  3. **`UnicodeProp::matches_with_case` (`regexp_unicode.rs:118`):** Replace the ad-hoc `to_uppercase()`/`to_lowercase()` fallback with the exact Simple Case Folding equivalence class derived from our `/iu` Simple Case Folding table (so `/\p{Lu}/iu.test("\u0131")` returns `false` per Node/ECMA-262, and `\P{...}` preserves complement-before-fold!).
  4. **Astral `/iu` `Op::Backref`:** Decode UTF-16 code points when `unicode && icase` before comparing `fold_cp(a, true) == fold_cp(b, true)`.

---

## 3. Non-Goals & Constraints

- **No `memchr` crate dependency:** Use `ibex-vm`'s zero-dep `simd.rs`.
- **No flag-clone `Arc<CompiledRegExpCore>` refactor** (dropped per Pass 1 panel consensus).
- **No `/v` (`unicodeSets`) or inline modifiers `(?i:...)`** in this RFC.
- **File caps (`<= 1,500` lines):** the port moves the unit tests of `regexp_exec.rs` into `regexp_exec_tests.rs`.
- **Binary size cap:** `<= +10 KiB` stripped delta on `target/release/ibex3`.

---

## 4. Verification & Measurement Plan

1. **Correctness:**
   - `find_byte3_swar` alignment/length tests (`simd.rs`).
   - Bounded interior literal tests across BOTH `AsciiDfa` (capture-free `/[a-z]{1,8}:\/\/\S+/`, `/\d{4}-\d{2}-\d{2}T/`) and NFA (captures `/([a-z]{1,8}):\/\/(\S+)/`), UTF-16 haystacks, sticky `/y`, anchored `^`, `/i` non-alpha literal, and strict pre-search `BudgetExceeded` (`step_budget = 2` on 1 MiB haystack).
   - 1/2/3-byte SIMD start scan (including non-ASCII Latin-1 bytes `0x80..=0xFF` never falsely skipped).
   - Differential Node/V8 verification of `/i` vs `/iu` `Canonicalize`: `U+1F80`/`U+1F88`, `U+017F`/`s`, `U+0131`/`i`, `U+00B5`/`U+039C`, `U+03C2`/`U+03C3`, `U+212A`/`k`, `U+01C5`/`U+01C4`/`U+01C6`, `U+1FBE`/`U+0399`, `U+1FD3`/`U+0390`, `U+FB05`/`U+FB06`, wide plain-`/i` ranges (`/[\u4E00-\u9FFF]/i`, `/[\u0100-\uFFFF]/i`, `/[\u00C0-\u017F]/i`), `/[\u017F]/iu.test("s")`, `/[\w]/iu.test("\u017f")`, `/\bk\b/iu.test("\u212a")`, `/\p{Lu}/iu.test("\u0131")`, and astral Deseret/Adlam classes & backreferences (`/(𐐀)\1/iu.test("𐐀𐐨")`).
   - `tests/conformance.mjs`, `tests/test262-core.mjs`, `tests/real-libs.mjs`, `IBEX_GC_STRESS=1`.
2. **Performance A/B:**
   - Reference suite (`bench/run.mjs`) + `bench/real-apps.mjs` (`css-linter-postcss`, `prettier-format-js`, `protocols-msgpack-xml-csv`) + dedicated interior-literal & 1/2/3-start-byte RegExp microbenchmark verifying tier assignment (`AsciiDfa` vs `FastMatcher` vs NFA).
   - **Withdraw** any optimization that fails to improve its target microbenchmark or regresses reference/real-app execution.

---

## 5. Measured Results

### 5.1 Port onto `main` `8bfcf504` (2026-12-17, Apple Silicon macOS)

Before is unmodified `main`; after is the port. Same machine, release builds.

- **Interior required-literal skipping** (one `exec` on a ~1.08 MB Latin-1 string whose only URL is at the end): `/[a-z][a-z]?[a-z]?[a-z]?[a-z]?:\/\/[a-z0-9./-]+/` and `/([a-z]{1,8}):\/\/(\S+)/` both threw `RangeError: RegExp execution budget exceeded` before and match in `0 ms` after (Node 22: `3 ms` and `6 ms`).
- **Start-byte scan** (20 searches of a 10.4 MB Latin-1 string): `/[<>&]/` `79 → 14 ms`; `/[<>]/` `79 → 4 ms`.
- **`/i` and `/iu` against Node 22:** on 33 single-`test` cases drawn from §4 (`ſ`/`s`, `K`/`k`, `µ`, final sigma, `U+1F80`, titlecase digraphs, `\w`/`\W`/`\b`, `\p{Lu}`, wide class ranges, astral classes and backreferences), unmodified `main` disagreed with Node on 15 and the port agrees on all 33.
- **Tests:** `cargo test -p ibex-vm --all-features` passes, including both `llp0035_*` suites in `regexp_tests.rs`. Upstream test262 (`tc39/test262` `01b74227`) stays `35064/35064`. `tests/conformance.mjs` `83/83` (also under `IBEX_GC_STRESS=1`), `tests/real-libs.mjs` `5/5`, `tests/test262-core.mjs` `107/107`.
- **Binary size (`target/release/ibex3`):** `3,368,832 → 3,385,376 B` (`+16.2 KiB`). This exceeds the `<= +10 KiB` cap in §3, as it did on the branch.
- **Cold boot (`empty.ibc --print-boot-ms`, 300 interleaved runs, two sessions):** medians `0.254 → 0.252 ms` and `0.245 → 0.249 ms`.
- **`bench/run.mjs --engines ibex3`:** no workload moved outside run-to-run noise. `j6-marked` over four interleaved 15-sample rounds: `0.142–0.197 ms` before, `0.149–0.202 ms` after.
- `bench/real-apps.mjs` was not rerun for the port.

### 5.2 Original branch measurements (vs. `748be3f`, 2026-12-10)

- **Interior required-literal skipping:** `dfa-url-hit` (`/[a-z][a-z]?[a-z]?[a-z]?[a-z]?:\/\/[a-z0-9./-]+/`) `1,121 ms → 0 ms`; `nfa-url-hit` (`/([a-z]{1,8}):\/\/(\S+)/`) `735 ms → 0 ms`.
- **3-byte SIMD start scan:** `/[<>&]/` (`simd3-html`) `18 ms → 10 ms` (**1.80× faster**).
- **Exact `/i` & `/iu` canonicalization:** All differential Node/V8 tests pass (`U+1F80`/`U+1F88`, `U+017F`/`s`, `U+0131`/`i`, `U+00B5`/`U+039C`, `U+03C2`/`U+03C3`, `U+212A`/`k`, wide `/i` ranges `[\u4E00-\u9FFF]`/`[\u0100-\uFFFF]`, `/iu` `\w`/`\b`/`\p{Lu}`, and astral Deseret/Adlam classes & backreferences).
- **Overhead:** `0 µs` cold boot delta (`0.232 → 0.229 ms` locked), `+16.2 KiB` `-O3` file size (`+21.5 KiB` `__text + rodata`), zero regressions on `bench/run.mjs` (`j6-marked` `0.14–0.15 ms`) and `bench/real-apps.mjs`.
