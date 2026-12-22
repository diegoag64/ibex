//! Compile-time RegExp AST analysis and `RegExpFastEntry` table construction.

use super::*;

/// Analyze a parsed RegExp AST once at compile time to build `FastMatcher` + optional required byte.
pub(crate) fn analyze_fast_matcher(
    ast: &Ast,
    flags: u32,
    num_captures: usize,
    literal_prefix: &[u8],
) -> (FastMatcher, Option<u8>) {
    let icase = (flags & FLAG_I) != 0;
    let multiline = (flags & FLAG_M) != 0;
    let unicode = (flags & FLAG_U) != 0;

    let req_byte = if !icase {
        let bits = extract_required_ascii_bits(ast);
        pick_best_required_byte(bits).or_else(|| literal_prefix.first().copied())
    } else {
        None
    };

    if !icase
        && (flags & FLAG_Y) != 0
        && num_captures <= 2
        && let Some((a, b, has_cap1)) = extract_alt2_literals(ast)
        && ((has_cap1 && num_captures == 2) || (!has_cap1 && num_captures == 1))
    {
        return (FastMatcher::StickyAlt2Lit { a, b, has_cap1 }, req_byte);
    }

    if num_captures == 1 && !multiline {
        if !icase && flags & FLAG_Y == 0
            && let Some(matcher) = extract_delimited_suffix(ast, flags)
        {
            return (matcher, req_byte);
        }
        if !icase
            && let Some((bytes, anchored_start, anchored_end)) = extract_exact_literal(ast)
        {
            return (
                FastMatcher::Literal {
                    bytes,
                    anchored_start,
                    anchored_end,
                },
                req_byte,
            );
        }
        if !icase
            && let Some(matcher) = extract_anchored_literal_set(ast)
        {
            return (matcher, req_byte);
        }
        if (!unicode || !icase)
            && let Some((ascii_mask, non_ascii_bail)) = extract_single_class(ast, icase)
        {
            return (
                FastMatcher::SingleClass {
                    ascii_mask,
                    non_ascii_bail,
                },
                req_byte,
            );
        }
        if (!unicode || !icase)
            && let Some((ascii_mask, non_ascii_bail)) = extract_unanchored_class_run(ast, icase)
        {
            return (
                FastMatcher::ClassRun {
                    ascii_mask,
                    non_ascii_bail,
                },
                req_byte,
            );
        }
        if (!unicode || !icase)
            && let Some((ascii_mask, min_len, end_anchor, non_ascii_bail)) =
                extract_anchored_class_run(ast, icase)
        {
            return (
                FastMatcher::AnchoredClassRun {
                    ascii_mask,
                    min_len,
                    end_anchor,
                    non_ascii_bail,
                },
                req_byte,
            );
        }
        if (!unicode || !icase)
            && let Some((first_mask, branches)) = extract_ascii_literal_alt(ast, icase)
        {
            return (
                FastMatcher::AsciiLiteralAlt {
                    first_mask,
                    branches,
                    icase,
                },
                req_byte,
            );
        }
    }

    if let Some(b) = req_byte {
        return (FastMatcher::RequiredByte(b), Some(b));
    }
    if (!unicode || !icase)
        && !multiline
        && let Some((ascii_mask, non_ascii_bail)) = extract_latin1_first_byte_mask(ast, icase)
    {
        return (
            FastMatcher::FirstByteMask {
                ascii_mask,
                non_ascii_bail,
            },
            None,
        );
    }
    (FastMatcher::None, None)
}

/// Build the 32-byte `RegExpFastEntry` used by C (`dispatch_native.c`) and `RegExpLitTest`.
///
/// Kinds:
/// - `1`: unanchored single-char ASCII class scan (`test` only; `aux` = non-ASCII bail flag)
/// - `2`: anchored non-multiline first-byte reject (`test` & `exec`)
/// - `3`: unanchored single ASCII literal `memchr` (`test` only; `aux` = byte)
/// - `4`: anchored whole-string ASCII class run `^<cls>*$`/`^<cls>+$` (`test` only;
///   `aux` bit 0 = `min_len`, bit 1 = non-ASCII bail flag)
/// - `5`: unanchored required ASCII byte reject `memchr` (`test` & `exec`; `aux` = byte)
pub(crate) fn build_regexp_fast_entry(c: &CompiledRegExp) -> RegExpFastEntry {
    let icase = (c.flags & FLAG_I) != 0;
    let multiline = (c.flags & FLAG_M) != 0;
    let unicode = (c.flags & FLAG_U) != 0;

    // @ref LLP 0007.018#2.4 — a C reject must also finish try_exec_all_latin1.
    // The same C prefilter can guard matchers with different fallback costs.
    let plain = c.named_groups.is_empty() && c.flags & FLAG_Y == 0;
    let flat_byte = |b: u8| u16::from(plain && match &c.fast_matcher {
        FastMatcher::RequiredByte(req) => *req == b,
        FastMatcher::Literal { bytes, anchored_start: false, anchored_end: false } => !bytes.is_empty(),
        _ => false,
    });
    let flat_class = |mask, bail: u32| u16::from(plain && matches!(&c.fast_matcher,
        FastMatcher::SingleClass { ascii_mask, non_ascii_bail }
            if *ascii_mask == mask && (!non_ascii_bail || bail != 0)));

    // Kind 3 / Kind 1: unanchored single-character op `[Save(0), op, Save(1), Match]`.
    if (!unicode || !icase)
        && c.ops.len() == 4
        && matches!(c.ops[0], Op::Save(0))
        && matches!(c.ops[2], Op::Save(1))
        && matches!(c.ops[3], Op::Match)
    {
        match c.ops[1] {
            Op::Lit(u) if u < 128 && !icase => {
                return RegExpFastEntry {
                    mask_lo: 0,
                    mask_hi: 0,
                    kind: 3,
                    flat_replace: flat_byte(u as u8),
                    aux: u as u32, lit_ptr: core::ptr::null(),
                };
            }
            Op::Lit(u) if u < 128 => {
                let mut m = [0u64; 2];
                set_mask_bit(&mut m, u as u8);
                set_mask_bit(&mut m, ascii_flip_case(u as u8));
                return RegExpFastEntry {
                    mask_lo: m[0],
                    mask_hi: m[1],
                    kind: 1,
                    flat_replace: flat_class(m, 0),
                    aux: 0, lit_ptr: core::ptr::null(),
                };
            }
            Op::Class(cid) => {
                let cls = &c.classes[cid as usize];
                if cls.unicode_props.is_empty() {
                    let mut m = [0u64; 2];
                    for b in 0..128u8 {
                        if cls.matches(b as u16, icase) {
                            set_mask_bit(&mut m, b);
                        }
                    }
                    let non_ascii_bail = if cls.negated
                        || cls.specials != 0
                        || !cls.ranges.is_empty()
                        || !cls.astral_ranges.is_empty()
                    {
                        1
                    } else {
                        0
                    };
                    return RegExpFastEntry {
                        mask_lo: m[0],
                        mask_hi: m[1],
                        kind: 1,
                        flat_replace: flat_class(m, non_ascii_bail),
                        aux: non_ascii_bail, lit_ptr: core::ptr::null(),
                    };
                }
            }
            Op::Digit(neg) | Op::Word(neg) | Op::Space(neg) => {
                let mut m = [0u64; 2];
                for b in 0..128u8 {
                    let hit = match c.ops[1] {
                        Op::Digit(n) => is_digit(b as u16) != n,
                        Op::Word(n) => is_word(b as u16) != n,
                        Op::Space(n) => is_space(b as u16) != n,
                        _ => false,
                    };
                    if hit {
                        set_mask_bit(&mut m, b);
                    }
                }
                let non_ascii_bail = if neg || matches!(c.ops[1], Op::Space(_)) {
                    1
                } else {
                    0
                };
                return RegExpFastEntry {
                    mask_lo: m[0],
                    mask_hi: m[1],
                    kind: 1,
                    flat_replace: flat_class(m, non_ascii_bail),
                    aux: non_ascii_bail, lit_ptr: core::ptr::null(),
                };
            }
            _ => {}
        }
    }

    // Kind 4: anchored whole-string ASCII class run (`^<cls>*$` / `^<cls>+$`), even with `/u`.
    if let FastMatcher::AnchoredClassRun {
        ascii_mask,
        min_len,
        end_anchor: true,
        non_ascii_bail,
    } = &c.fast_matcher
        && *min_len <= 1
    {
        return RegExpFastEntry {
            mask_lo: ascii_mask[0],
            mask_hi: ascii_mask[1],
            kind: 4,
            flat_replace: 0,
            aux: (*min_len as u32) | ((*non_ascii_bail as u32) << 1), lit_ptr: core::ptr::null(),
        };
    }

    // Kind 2 (with length bounds in `aux`): anchored ASCII literal set (`^(?:lit1|lit2|...)$`).
    if let FastMatcher::AnchoredLiteralSet {
        min_len,
        max_len,
        first_mask,
        ..
    } = &c.fast_matcher
        && !multiline
        && *min_len >= 1
        && *max_len <= 255
    {
        return RegExpFastEntry {
            mask_lo: first_mask[0],
            mask_hi: first_mask[1],
            kind: 2,
            flat_replace: 0,
            aux: (*min_len as u32) | ((*max_len as u32) << 8), lit_ptr: core::ptr::null(),
        };
    }

    // Kind 2: anchored non-multiline start-byte reject (`^...` rules like marked/js-yaml).
    if c.anchored_start && !multiline && c.has_first_ascii_mask {
        return RegExpFastEntry {
            mask_lo: c.first_ascii_mask[0],
            mask_hi: c.first_ascii_mask[1],
            kind: 2,
            flat_replace: 0,
            aux: 0, lit_ptr: core::ptr::null(),
        };
    }

    // Short non-stateful replacements use the low 128 bits of the class mask.
    if let FastMatcher::DelimitedSuffix { delimiter, latin1_mask, min_len } = &c.fast_matcher
        && c.flags & (crate::regexp::FLAG_G | FLAG_Y) == 0
        && *min_len <= usize::from(u8::MAX)
    {
        return RegExpFastEntry {
            mask_lo: latin1_mask[0],
            mask_hi: latin1_mask[1],
            // Kinds 10 through 20 are reserved by the extended matchers.
            kind: 21,
            flat_replace: 1,
            aux: u32::from(*delimiter) | ((*min_len as u32) << 8),
            lit_ptr: core::ptr::null(),
        };
    }

    // Kind 5: unanchored required ASCII byte reject via `memchr` (`/[ \t]\n|\n[ \t]/`, `/&#...;/`).
    if let Some(req) = c.required_ascii_byte {
        return RegExpFastEntry {
            mask_lo: 0,
            mask_hi: 0,
            kind: 5,
            flat_replace: flat_byte(req),
            aux: req as u32, lit_ptr: core::ptr::null(),
        };
    }

    if let FastMatcher::ClassRun { ascii_mask, non_ascii_bail } = &c.fast_matcher {
        return RegExpFastEntry { mask_lo: ascii_mask[0], mask_hi: ascii_mask[1], kind: 7, flat_replace: u16::from(plain), aux: u32::from(*non_ascii_bail), lit_ptr: core::ptr::null() };
    }

    // Kind 6: unanchored Latin-1 first-byte mask reject (`js-yaml` control/surrogate, `marked` HTML escape, WAF/bot keyword alternations).
    if let FastMatcher::FirstByteMask {
        ascii_mask,
        non_ascii_bail,
    } = &c.fast_matcher
    {
        return RegExpFastEntry {
            mask_lo: ascii_mask[0],
            mask_hi: ascii_mask[1],
            kind: 6,
            flat_replace: u16::from(plain),
            aux: u32::from(*non_ascii_bail), lit_ptr: core::ptr::null(),
        };
    }
    if let FastMatcher::AsciiLiteralAlt { first_mask, .. } = &c.fast_matcher {
        return RegExpFastEntry {
            mask_lo: first_mask[0],
            mask_hi: first_mask[1],
            kind: 6,
            flat_replace: 0,
            aux: 0, lit_ptr: core::ptr::null(),
        };
    }

    RegExpFastEntry::default()
}

fn flatten_seq<'a>(ast: &'a Ast, out: &mut Vec<&'a Ast>) {
    match ast {
        Ast::Seq(items) => {
            for item in items {
                flatten_seq(item, out);
            }
        }
        Ast::Group { index: None, inner } => flatten_seq(inner, out),
        Ast::Empty => {}
        other => out.push(other),
    }
}

fn extract_ascii_literal_alt(ast: &Ast, icase: bool) -> Option<([u64; 2], Box<[AsciiAltBranch]>)> {
    fn collect(
        ast: &Ast,
        icase: bool,
        wb_start: bool,
        wb_end: bool,
        out: &mut Vec<AsciiAltBranch>,
    ) -> bool {
        if out.len() > 16 {
            return false;
        }
        match ast {
            Ast::Group { index: None, inner } => collect(inner, icase, wb_start, wb_end, out),
            Ast::Alt(alts) if !alts.is_empty() => {
                for a in alts {
                    if !collect(a, icase, wb_start, wb_end, out) {
                        return false;
                    }
                }
                true
            }
            _ => {
                let mut seq = Vec::new();
                flatten_seq(ast, &mut seq);
                let mut slice = seq.as_slice();
                let mut ws = wb_start;
                let mut we = wb_end;
                while matches!(slice.first(), Some(Ast::WordBoundary(false))) {
                    ws = true;
                    slice = &slice[1..];
                }
                while matches!(slice.last(), Some(Ast::WordBoundary(false))) {
                    we = true;
                    slice = &slice[..slice.len() - 1];
                }
                if slice.is_empty() {
                    return false;
                }
                if slice.len() == 1
                    && matches!(slice[0], Ast::Alt(_) | Ast::Group { index: None, .. })
                {
                    return collect(slice[0], icase, ws, we, out);
                }
                if slice.len() > 64 {
                    return false;
                }
                let mut bytes = Vec::with_capacity(slice.len());
                for node in slice {
                    match node {
                        Ast::Lit(u) if *u < 128 => {
                            let b = *u as u8;
                            bytes.push(if icase { b.to_ascii_lowercase() } else { b });
                        }
                        _ => return false,
                    }
                }
                out.push(AsciiAltBranch {
                    bytes: bytes.into_boxed_slice(),
                    wb_start: ws,
                    wb_end: we,
                });
                out.len() <= 16
            }
        }
    }

    let mut branches = Vec::new();
    if !collect(ast, icase, false, false, &mut branches) || branches.len() < 2 {
        return None;
    }
    let mut first_mask = [0u64; 2];
    for br in &branches {
        let b = br.bytes[0];
        set_mask_bit(&mut first_mask, b);
        if icase {
            set_mask_bit(&mut first_mask, ascii_flip_case(b));
        }
    }
    Some((first_mask, branches.into_boxed_slice()))
}

fn extract_exact_literal(ast: &Ast) -> Option<(Box<[u8]>, bool, bool)> {
    let mut seq = Vec::new();
    flatten_seq(ast, &mut seq);
    let mut slice = seq.as_slice();
    let mut anchored_start = false;
    let mut anchored_end = false;
    while matches!(slice.first(), Some(Ast::AnchorStart)) {
        anchored_start = true;
        slice = &slice[1..];
    }
    while matches!(slice.last(), Some(Ast::AnchorEnd)) {
        anchored_end = true;
        slice = &slice[..slice.len() - 1];
    }
    if slice.is_empty() {
        return None;
    }
    let mut bytes = Vec::with_capacity(slice.len());
    for node in slice {
        match node {
            Ast::Lit(u) if *u < 128 => bytes.push(*u as u8),
            _ => return None,
        }
    }
    Some((bytes.into_boxed_slice(), anchored_start, anchored_end))
}

fn extract_anchored_literal_set(ast: &Ast) -> Option<FastMatcher> {
    let mut seq = Vec::new();
    flatten_seq(ast, &mut seq);
    let mut slice = seq.as_slice();
    if !matches!(slice.first(), Some(Ast::AnchorStart)) || !matches!(slice.last(), Some(Ast::AnchorEnd)) { return None; }
    while matches!(slice.first(), Some(Ast::AnchorStart)) { slice = &slice[1..]; }
    while matches!(slice.last(), Some(Ast::AnchorEnd)) { slice = &slice[..slice.len() - 1]; }
    let [Ast::Alt(branches)] = slice else { return None; };
    if !(2..=64).contains(&branches.len()) { return None; }
    let (mut lits, mut min_len, mut max_len, mut len_mask, mut first_mask) = (Vec::with_capacity(branches.len()), usize::MAX, 0usize, 0u64, [0u64; 2]);
    for br in branches {
        let (bytes, a_s, a_e) = extract_exact_literal(br)?;
        if a_s || a_e || bytes.is_empty() { return None; }
        let l = bytes.len();
        min_len = min_len.min(l); max_len = max_len.max(l);
        if l < 64 { len_mask |= 1u64 << l; }
        set_mask_bit(&mut first_mask, bytes[0]);
        lits.push(bytes);
    }
    lits.sort_by(|a, b| (a.len(), a.as_ref()).cmp(&(b.len(), b.as_ref())));
    lits.dedup();
    Some(FastMatcher::AnchoredLiteralSet { min_len, max_len, len_mask, first_mask, lits: lits.into_boxed_slice() })
}

fn extract_atom_ascii_mask(ast: &Ast, icase: bool) -> Option<([u64; 2], bool)> {
    match ast {
        Ast::Group { index: None, inner } => extract_atom_ascii_mask(inner, icase),
        Ast::Lit(u) => {
            if *u < 128 {
                let mut m = [0u64; 2];
                set_mask_bit(&mut m, *u as u8);
                if icase {
                    set_mask_bit(&mut m, ascii_flip_case(*u as u8));
                }
                Some((m, false))
            } else {
                Some(([0, 0], true))
            }
        }
        Ast::Digit(neg) => {
            let mut m = [0u64; 2];
            for b in 0..128u8 {
                if is_digit(b as u16) != *neg {
                    set_mask_bit(&mut m, b);
                }
            }
            Some((m, *neg))
        }
        Ast::Word(neg) => {
            let mut m = [0u64; 2];
            for b in 0..128u8 {
                if is_word(b as u16) != *neg {
                    set_mask_bit(&mut m, b);
                }
            }
            Some((m, *neg))
        }
        Ast::Space(neg) => {
            let mut m = [0u64; 2];
            for b in 0..128u8 {
                if is_space(b as u16) != *neg {
                    set_mask_bit(&mut m, b);
                }
            }
            Some((m, true))
        }
        Ast::Class(cls) => {
            let mut m = [0u64; 2];
            for b in 0..128u8 {
                if cls.matches(b as u16, icase) {
                    set_mask_bit(&mut m, b);
                }
            }
            let bail = cls.negated
                || cls.specials != 0
                || !cls.ranges.is_empty()
                || !cls.astral_ranges.is_empty()
                || !cls.unicode_props.is_empty();
            Some((m, bail))
        }
        Ast::Seq(items) => {
            let mut flat = Vec::new();
            for item in items {
                flatten_seq(item, &mut flat);
            }
            if flat.len() == 1 {
                return extract_atom_ascii_mask(flat[0], icase);
            }
            if flat.len() == 2
                && let Ast::Lookaround {
                    inner: neg,
                    positive: false,
                    behind: false,
                } = flat[0]
            {
                let (nm, nb) = extract_atom_ascii_mask(neg, icase)?;
                let (am, ab) = extract_atom_ascii_mask(flat[1], icase)?;
                return Some(([am[0] & !nm[0], am[1] & !nm[1]], ab || nb));
            }
            None
        }
        Ast::Alt(branches) if !branches.is_empty() => {
            let mut m = [0u64; 2];
            let mut bail = false;
            for br in branches {
                let (bm, bb) = extract_atom_ascii_mask(br, icase)?;
                m[0] |= bm[0];
                m[1] |= bm[1];
                bail |= bb;
            }
            Some((m, bail))
        }
        _ => None,
    }
}

fn extract_single_class(ast: &Ast, icase: bool) -> Option<([u64; 2], bool)> {
    let mut seq = Vec::new();
    flatten_seq(ast, &mut seq);
    if seq.len() != 1 {
        return None;
    }
    extract_atom_ascii_mask(seq[0], icase)
}

fn extract_delimited_suffix(ast: &Ast, flags: u32) -> Option<FastMatcher> {
    let Ast::Seq(seq) = ast else { return None };
    let [
        Ast::Lit(delimiter),
        Ast::Repeat {
            inner,
            min,
            max: None,
            greedy: true,
        },
        Ast::AnchorEnd,
    ] = seq.as_slice()
    else {
        return None;
    };
    if *delimiter >= 128 {
        return None;
    }
    let mut latin1_mask = [0u64; 4];
    for byte in 0..=u8::MAX {
        let unit = u16::from(byte);
        let member = match inner.as_ref() {
            Ast::Dot => flags & crate::regexp::FLAG_S != 0 || !matches!(byte, b'\r' | b'\n'),
            Ast::Digit(neg) => is_digit(unit) != *neg,
            Ast::Word(neg) => is_word(unit) != *neg,
            Ast::Space(neg) => is_space(unit) != *neg,
            Ast::Lit(literal) => unit == *literal,
            Ast::Class(class) => class.matches(unit, false),
            _ => return None,
        };
        if member {
            latin1_mask[usize::from(byte / 64)] |= 1u64 << (byte % 64);
        }
    }
    Some(FastMatcher::DelimitedSuffix {
        delimiter: *delimiter as u8,
        latin1_mask,
        min_len: *min,
    })
}

fn extract_unanchored_class_run(ast: &Ast, icase: bool) -> Option<([u64; 2], bool)> {
    let mut seq = Vec::new();
    flatten_seq(ast, &mut seq);
    if seq.len() != 1 {
        return None;
    }
    let Ast::Repeat {
        inner,
        min: 1,
        max: None,
        greedy: true,
    } = seq[0]
    else {
        return None;
    };
    extract_atom_ascii_mask(inner, icase)
}

type Alt2Lits = (Box<[u8]>, Box<[u8]>, bool);

fn extract_alt2_literals(ast: &Ast) -> Option<Alt2Lits> {
    let (inner, has_cap1) = match ast {
        Ast::Group { index: Some(1), inner } => (inner.as_ref(), true),
        Ast::Group { index: None, inner } => (inner.as_ref(), false),
        other => (other, false),
    };
    let Ast::Alt(branches) = inner else {
        return None;
    };
    if branches.len() != 2 {
        return None;
    }
    let (a, as0, ae0) = extract_exact_literal(&branches[0])?;
    let (b, as1, ae1) = extract_exact_literal(&branches[1])?;
    if as0 || ae0 || as1 || ae1 {
        return None;
    }
    Some((a, b, has_cap1))
}

fn is_latin1_unsatisfiable(ast: &Ast, icase: bool) -> bool {
    if icase {
        return false;
    }
    match ast {
        Ast::Lit(u) => *u >= 0x100,
        Ast::Class(cls) => {
            !cls.negated
                && cls.ascii_bits == [0, 0]
                && cls.specials == 0
                && cls.unicode_props.is_empty()
                && cls.ranges.iter().all(|&(lo, _)| lo >= 0x100)
        }
        Ast::Group { inner, .. } => is_latin1_unsatisfiable(inner, icase),
        Ast::Repeat { inner, min, .. } => *min >= 1 && is_latin1_unsatisfiable(inner, icase),
        Ast::Seq(items) => items.iter().any(|it| is_latin1_unsatisfiable(it, icase)),
        Ast::Alt(branches) => {
            !branches.is_empty() && branches.iter().all(|b| is_latin1_unsatisfiable(b, icase))
        }
        _ => false,
    }
}

fn extract_latin1_first_byte_mask(ast: &Ast, icase: bool) -> Option<([u64; 2], bool)> {
    fn inner(ast: &Ast, icase: bool) -> Option<([u64; 2], bool)> {
        if is_latin1_unsatisfiable(ast, icase) {
            return Some(([0, 0], false));
        }
        match ast {
            Ast::Group { inner: g, .. } => inner(g, icase),
            Ast::Repeat {
                inner: r, min, ..
            } if *min >= 1 => inner(r, icase),
            Ast::Seq(items) => {
                for item in items {
                    match item {
                        Ast::AnchorStart | Ast::WordBoundary(_) | Ast::Lookaround { .. } => continue,
                        Ast::Empty => continue,
                        other => return inner(other, icase),
                    }
                }
                None
            }
            Ast::Alt(branches) if !branches.is_empty() => {
                let mut m = [0u64; 2];
                let mut bail = false;
                for br in branches {
                    let (bm, bb) = inner(br, icase)?;
                    m[0] |= bm[0];
                    m[1] |= bm[1];
                    bail |= bb;
                }
                Some((m, bail))
            }
            other => extract_atom_ascii_mask(other, icase),
        }
    }
    let (mask, bail) = inner(ast, icase)?;
    let pop = mask[0].count_ones() + mask[1].count_ones();
    if pop > 96 {
        return None;
    }
    Some((mask, bail))
}

fn extract_anchored_class_run(ast: &Ast, icase: bool) -> Option<([u64; 2], usize, bool, bool)> {
    let mut seq = Vec::new();
    flatten_seq(ast, &mut seq);
    let mut slice = seq.as_slice();
    if !matches!(slice.first(), Some(Ast::AnchorStart)) {
        return None;
    }
    while matches!(slice.first(), Some(Ast::AnchorStart)) {
        slice = &slice[1..];
    }
    let mut end_anchor = false;
    while matches!(slice.last(), Some(Ast::AnchorEnd)) {
        end_anchor = true;
        slice = &slice[..slice.len() - 1];
    }
    if slice.len() != 1 {
        return None;
    }
    let Ast::Repeat {
        inner,
        min,
        max: None,
        greedy: true,
    } = slice[0]
    else {
        return None;
    };
    let (mask, bail) = extract_atom_ascii_mask(inner, icase)?;
    Some((mask, *min, end_anchor, bail))
}

fn extract_required_ascii_bits(ast: &Ast) -> [u64; 2] {
    match ast {
        Ast::Lit(u) if *u < 128 => {
            let mut m = [0u64; 2];
            set_mask_bit(&mut m, *u as u8);
            m
        }
        Ast::Group { inner, .. } => extract_required_ascii_bits(inner),
        Ast::Repeat { inner, min, .. } if *min >= 1 => extract_required_ascii_bits(inner),
        Ast::Seq(items) => {
            let mut m = [0u64; 2];
            for item in items {
                let cm = extract_required_ascii_bits(item);
                m[0] |= cm[0];
                m[1] |= cm[1];
            }
            m
        }
        Ast::Alt(branches) if !branches.is_empty() => {
            let mut m = [u64::MAX, u64::MAX];
            for br in branches {
                let cm = extract_required_ascii_bits(br);
                m[0] &= cm[0];
                m[1] &= cm[1];
                if m == [0, 0] {
                    break;
                }
            }
            m
        }
        _ => [0, 0],
    }
}

fn pick_best_required_byte(bits: [u64; 2]) -> Option<u8> {
    if bits == [0, 0] {
        return None;
    }
    // Prefer rare control/punctuation delimiters that reject most strings immediately.
    const PREFERRED: &[u8] = b"\n\r\t&#<>\\|%~`;:={}[]@$^?!";
    for &b in PREFERRED {
        if ((bits[(b >> 6) as usize] >> (b & 63)) & 1) != 0 {
            return Some(b);
        }
    }
    if bits[0] != 0 {
        return Some(bits[0].trailing_zeros() as u8);
    }
    Some(64 + bits[1].trailing_zeros() as u8)
}

/// Extract up to 3 exact ASCII start bytes when non-ASCII bytes can never start a match.
///
/// @ref LLP 0035#21-shared-budget-admitted-latin-1-start-filter--bounded-requiredliteral-regexp_fast_analyzers-regexp_dfars-regexp_exec_fastrs — 1/2/3-byte SIMD start set
pub(crate) fn extract_small_start_bytes(ast: &Ast, flags: u32) -> crate::regexp::SmallStartBytes {
    let icase = (flags & FLAG_I) != 0;
    let unicode = (flags & FLAG_U) != 0;
    let multiline = (flags & FLAG_M) != 0;
    if (unicode && icase) || multiline {
        return crate::regexp::SmallStartBytes::default();
    }
    if let Some((mask, false)) = extract_latin1_first_byte_mask(ast, icase) {
        return crate::regexp::SmallStartBytes::from_mask(mask);
    }
    crate::regexp::SmallStartBytes::default()
}

/// Extract the best required verbatim ASCII literal (length `2..=16`) along with exact UTF-16
/// code-unit offset bounds `(min_off, max_off)` from match start (`max_off == u32::MAX` if unbounded).
///
/// @ref LLP 0035#21-shared-budget-admitted-latin-1-start-filter--bounded-requiredliteral-regexp_fast_analyzers-regexp_dfars-regexp_exec_fastrs — bounded interior RequiredLiteral extraction
pub(crate) fn extract_required_literal(ast: &Ast, flags: u32) -> Option<crate::regexp::RequiredLiteral> {
    let icase = (flags & FLAG_I) != 0;
    let unicode = (flags & FLAG_U) != 0;

    #[derive(Copy, Clone)]
    struct Width {
        min: u32,
        max: u32, // u32::MAX = unbounded
    }

    impl Width {
        const ZERO: Self = Self { min: 0, max: 0 };
        const ONE: Self = Self { min: 1, max: 1 };
        const UNBOUNDED: Self = Self { min: 0, max: u32::MAX };

        fn add(self, o: Self) -> Self {
            Self {
                min: self.min.saturating_add(o.min),
                max: if self.max == u32::MAX || o.max == u32::MAX {
                    u32::MAX
                } else {
                    self.max.saturating_add(o.max)
                },
            }
        }

        fn union(self, o: Self) -> Self {
            Self {
                min: self.min.min(o.min),
                max: self.max.max(o.max),
            }
        }

        fn repeat(self, min_r: usize, max_r: Option<usize>) -> Self {
            let min = self.min.saturating_mul(min_r.min(u32::MAX as usize) as u32);
            let max = match max_r {
                None => {
                    if self.max == 0 {
                        0
                    } else {
                        u32::MAX
                    }
                }
                Some(0) => 0,
                Some(mx) => {
                    if self.max == u32::MAX {
                        u32::MAX
                    } else {
                        self.max.saturating_mul(mx.min(u32::MAX as usize) as u32)
                    }
                }
            };
            Self { min, max }
        }
    }

    fn verbatim_byte(node: &Ast, icase: bool) -> Option<u8> {
        match node {
            Ast::Lit(u) if *u < 128 => {
                let b = *u as u8;
                if icase && b.is_ascii_alphabetic() {
                    None
                } else {
                    Some(b)
                }
            }
            _ => None,
        }
    }

    fn ast_width(node: &Ast, unicode: bool) -> Width {
        match node {
            Ast::Empty
            | Ast::AnchorStart
            | Ast::AnchorEnd
            | Ast::WordBoundary(_)
            | Ast::Lookaround { .. } => Width::ZERO,
            Ast::Lit(_) => Width::ONE,
            Ast::Digit(false) | Ast::Word(false) => Width::ONE,
            Ast::Digit(true) | Ast::Word(true) | Ast::Space(_) | Ast::Dot => {
                if unicode {
                    Width { min: 1, max: 2 }
                } else {
                    Width::ONE
                }
            }
            Ast::Class(cc) => {
                if unicode
                    && (cc.negated
                        || !cc.astral_ranges.is_empty()
                        || !cc.unicode_props.is_empty()
                        || (cc.specials & (2 | 8 | 32)) != 0)
                {
                    Width { min: 1, max: 2 }
                } else {
                    Width::ONE
                }
            }
            Ast::Group { inner, .. } => ast_width(inner, unicode),
            Ast::Seq(items) => items
                .iter()
                .fold(Width::ZERO, |acc, it| acc.add(ast_width(it, unicode))),
            Ast::Alt(branches) => {
                let mut it = branches.iter();
                let Some(first) = it.next() else {
                    return Width::ZERO;
                };
                it.fold(ast_width(first, unicode), |acc, b| {
                    acc.union(ast_width(b, unicode))
                })
            }
            Ast::Repeat { inner, min, max, .. } => ast_width(inner, unicode).repeat(*min, *max),
            Ast::Strings(_) | Ast::Backref(_) | Ast::NamedBackref(_) => Width::UNBOUNDED,
        }
    }

    fn score_lit(bytes: &[u8], max_off: u32) -> (u8, usize, u8) {
        let bounded = if max_off < u32::MAX { 1u8 } else { 0u8 };
        let rare = bytes
            .iter()
            .any(|b| matches!(b, b':' | b'/' | b'@' | b'<' | b'>' | b'&' | b'=' | b'#' | b';' | b'$' | b'%' | b'\\' | b'|' | b'\n'))
            as u8;
        (bounded, bytes.len(), rare)
    }

    fn consider(
        best: &mut Option<crate::regexp::RequiredLiteral>,
        buf: &[u8],
        min_off: u32,
        max_off: u32,
    ) {
        if buf.len() < 2 {
            return;
        }
        let slice = &buf[..buf.len().min(16)];
        let new_score = score_lit(slice, max_off);
        let replace = match best {
            None => true,
            Some(cur) => new_score > score_lit(&cur.bytes, cur.max_off),
        };
        if replace {
            *best = Some(crate::regexp::RequiredLiteral {
                bytes: slice.to_vec().into_boxed_slice(),
                min_off,
                max_off,
            });
        }
    }

    fn walk(
        node: &Ast,
        prefix: Width,
        icase: bool,
        unicode: bool,
        best: &mut Option<crate::regexp::RequiredLiteral>,
    ) {
        match node {
            Ast::Group { inner, .. } => walk(inner, prefix, icase, unicode, best),
            Ast::Repeat { inner, min, .. } if *min >= 1 => {
                // First required repetition begins right at `prefix`!
                walk(inner, prefix, icase, unicode, best);
            }
            Ast::Seq(items) => {
                let mut cur = prefix;
                let mut run: Vec<u8> = Vec::new();
                let mut run_start = prefix;
                for item in items {
                    if let Some(b) = verbatim_byte(item, icase) {
                        if run.is_empty() {
                            run_start = cur;
                        }
                        if run.len() < 16 {
                            run.push(b);
                        }
                        cur = cur.add(Width::ONE);
                    } else {
                        if run.len() >= 2 {
                            consider(best, &run, run_start.min, run_start.max);
                        }
                        run.clear();
                        walk(item, cur, icase, unicode, best);
                        cur = cur.add(ast_width(item, unicode));
                    }
                }
                if run.len() >= 2 {
                    consider(best, &run, run_start.min, run_start.max);
                }
            }
            _ => {}
        }
    }

    let mut best = None;
    walk(ast, Width::ZERO, icase, unicode, &mut best);
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regexp::{FLAG_I, FLAG_U, FLAG_Y, compile_regexp};

    #[test]
    fn ascii_literal_alt_matches_word_boundaries_priority_sticky_unicode_and_budget() {
        let sqli = compile_regexp(r"(?:'|--|;|\b(?:union|select|drop|insert)\b)", FLAG_I).unwrap();
        assert!(matches!(sqli.fast_matcher, FastMatcher::AsciiLiteralAlt { icase: true, .. }));
        assert_eq!(build_regexp_fast_entry(&sqli).kind, 6);

        let bot = compile_regexp(r"(?:curl|python-requests|scrapy|bot)", FLAG_I).unwrap();
        assert!(matches!(bot.fast_matcher, FastMatcher::AsciiLiteralAlt { icase: true, .. }));
        assert_eq!(build_regexp_fast_entry(&bot).kind, 6);

        // Clean paths and word-boundary non-matches must return None.
        for s in [
            "/api/v1/items/42",
            "/selection/reunion/dropout/reinsert",
            "my_select/select1/union_all",
            "Mozilla/5.0 (Macintosh; Intel Mac OS X)",
        ] {
            if s.starts_with("Mozilla") {
                assert!(bot.exec_at(RegExpInput::Latin1(s.as_bytes()), 0).unwrap().is_none(), "{s}");
            } else {
                assert!(sqli.exec_at(RegExpInput::Latin1(s.as_bytes()), 0).unwrap().is_none(), "{s}");
            }
        }

        // Matches with exact span verification (including /i, punctuation, \b start/end, Latin-1).
        for (s, expected) in [
            ("/items?q=1'OR", (10, 11)),
            ("/items?q=a--b", (10, 12)),
            ("/items;ls", (6, 7)),
            ("/q=UNION/all", (3, 8)),
            ("select", (0, 6)),
            ("foo-Drop-bar", (4, 8)),
            ("caf\u{00e9} INSERT", (5, 11)),
        ] {
            let bytes: Vec<u8> = s.chars().map(|c| c as u8).collect();
            let m = sqli.exec_at(RegExpInput::Latin1(&bytes), 0).unwrap().unwrap();
            assert_eq!((m.start, m.end), expected, "sqli on {s:?}");
        }
        let m_bot = bot.exec_at(RegExpInput::Latin1(b"My-Python-Requests/2.31"), 0).unwrap().unwrap();
        assert_eq!((m_bot.start, m_bot.end), (3, 18));

        // UTF-16 input falls back cleanly to NFA and matches identically.
        let utf16_bytes: Vec<u8> = "日本語 union"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let m_u16 = sqli.exec_at(RegExpInput::Utf16(&utf16_bytes), 0).unwrap().unwrap();
        assert_eq!((m_u16.start, m_u16.end), (4, 9));

        // Leftmost-first alternation priority preserved at identical start position.
        let ab_first = compile_regexp(r"(?:ab|a)", 0).unwrap();
        let a_first = compile_regexp(r"(?:a|ab)", 0).unwrap();
        assert!(matches!(ab_first.fast_matcher, FastMatcher::AsciiLiteralAlt { .. }));
        assert!(matches!(a_first.fast_matcher, FastMatcher::AsciiLiteralAlt { .. }));
        let m1 = ab_first.exec_at(RegExpInput::Latin1(b"ab"), 0).unwrap().unwrap();
        let m2 = a_first.exec_at(RegExpInput::Latin1(b"ab"), 0).unwrap().unwrap();
        assert_eq!((m1.start, m1.end), (0, 2));
        assert_eq!((m2.start, m2.end), (0, 1));

        // Sticky (/y) with >=3 branches exercises AsciiLiteralAlt sticky matching.
        let sticky = compile_regexp(r"(?:foo|bar|baz)", FLAG_Y).unwrap();
        assert!(matches!(sticky.fast_matcher, FastMatcher::AsciiLiteralAlt { .. }));
        assert!(sticky.exec_at(RegExpInput::Latin1(b"xxbar"), 0).unwrap().is_none());
        let ms = sticky.exec_at(RegExpInput::Latin1(b"xxbar"), 2).unwrap().unwrap();
        assert_eq!((ms.start, ms.end), (2, 5));

        // /iu is excluded from AsciiLiteralAlt to preserve Unicode case-folding semantics.
        let iu = compile_regexp(r"(?:kelvin|longs)", FLAG_I | FLAG_U).unwrap();
        assert!(!matches!(iu.fast_matcher, FastMatcher::AsciiLiteralAlt { .. }));

        // Budget enforcement on long scan.
        let hay = vec![b'z'; 4096];
        let mut tiny_steps = 4usize;
        let res = bot.fast_matcher.try_exec(RegExpInput::Latin1(&hay), 0, FLAG_I, &mut tiny_steps);
        assert!(matches!(res, Err(RegExpError::BudgetExceeded)));
    }
}
