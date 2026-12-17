//! Wave 21 fast-path helpers: Proxy `set` handler-shape cache, RegExp anchored literal-set
//! packing for pure-C `test()`, and C-callable slow helpers for `Array.prototype.sort` / Proxy `set`.

use crate::abi::{RegExpFastEntry, VmState};
use crate::regexp::CompiledRegExp;
use crate::regexp_fast::FastMatcher;
use crate::vm::Vm;
use ibex_heap::{CellHeader, CellKind};
use ibex_value::Value;
use std::sync::Arc;

/// Record a Proxy handler's `"set"` trap slot (inline OR overflow) in `VmState::proxy_set_*`
/// so C `OP_PUT_BY_ID` / `OP_PUT_BY_VAL` can dispatch `CELL_PROXY` `set` traps without Rust FFI.
pub(crate) fn record_proxy_set_handler_shape(vm: &mut Vm, handler: Value, trap: Value) {
    if !handler.is_object() || !trap.is_object() {
        return;
    }
    let h_ptr = handler.as_ptr().unwrap();
    let t_ptr = trap.as_ptr().unwrap();
    let (h_hdr, t_hdr) = unsafe {
        (
            *(vm.heap.ptr_to_raw(h_ptr) as *const CellHeader),
            *(vm.heap.ptr_to_raw(t_ptr) as *const CellHeader),
        )
    };
    if h_hdr.kind() != Some(CellKind::Object) || t_hdr.kind() != Some(CellKind::Closure) {
        return;
    }
    let sh = h_hdr.extra;
    if sh == 0 || vm.shapes.is_dict(sh) || vm.state.proxy_set_shapes.contains(&sh) {
        return;
    }
    let a_set = vm.wk.set;
    if let Some(desc) = vm.shapes.lookup(sh, a_set)
        && (desc.attrs & crate::shape::PROP_ACCESSOR) == 0
        && desc.slot < 0x10000
    {
        for k in 0..4 {
            if vm.state.proxy_set_shapes[k] == 0 {
                vm.caches_dirty |= 64;
                vm.state.proxy_set_shapes[k] = sh;
                vm.state.proxy_set_slots[k] = desc.slot;
                return;
            }
        }
    }
}

/// Build the C-visible `RegExpFastEntry` for a compiled regex, upgrading anchored ASCII literal
/// alternations (`^(?:lit1|lit2|...)$`) to `kind = 8` with a packed immutable literal blob so
/// `RegExp.prototype.test(172)` resolves both hits and misses 100% in C.
pub(crate) fn build_regexp_fast_entry_w21(
    c: &CompiledRegExp,
    packed_lits: &mut Vec<Arc<[u8]>>,
) -> RegExpFastEntry {
    let mut entry = crate::fast_paths::build_regexp_fast_entry_ext(c);
    let ignore_case = (c.flags & crate::regexp::FLAG_I) != 0;
    let multiline = (c.flags & crate::regexp::FLAG_M) != 0;
    let unicode = (c.flags & crate::regexp::FLAG_U) != 0;
    let dot_all = (c.flags & crate::regexp::FLAG_S) != 0;

    // Kind 10: unanchored `.` + ASCII Class (`/.[\r\n"'(/\\]/` in PostCSS `RE_BAD_BRACKET`).
    if entry.kind == 0
        && !dot_all
        && (!unicode || !ignore_case)
        && c.ops.len() == 5
        && matches!(c.ops[0], crate::regexp::Op::Save(0))
        && matches!(c.ops[1], crate::regexp::Op::Dot)
        && let crate::regexp::Op::Class(cid) = c.ops[2]
        && matches!(c.ops[3], crate::regexp::Op::Save(1))
        && matches!(c.ops[4], crate::regexp::Op::Match)
    {
        let cls = &c.classes[cid as usize];
        if cls.unicode_props.is_empty() {
            let mut m = [0u64; 2];
            for b in 0..128u8 {
                if cls.matches(b as u16, ignore_case) {
                    m[(b >> 6) as usize] |= 1u64 << (b & 63);
                }
            }
            let bail = u32::from(
                cls.negated
                    || cls.specials != 0
                    || !cls.ranges.is_empty()
                    || !cls.astral_ranges.is_empty(),
            );
            return RegExpFastEntry {
                mask_lo: m[0],
                mask_hi: m[1],
                kind: 10,
                flat_replace: 0,
                aux: bail,
                lit_ptr: core::ptr::null(),
            };
        }
    }

    // Kind 11: sticky `[WS]*[CLASS2]` (`/[\t\n\f\r ]*["']/y` in PostCSS `RE_QUOTED`).
    // Ops (GreedyClass/PossessiveClass): `[Save(0), GreedyClass/PossessiveClass(c1, 0), Class(c2), Save(1), Match]`
    // OR Split form: `[Save(0), Split(2, 4), Class(c1), Jump(1), Class(c2), Save(1), Match]`.
    if entry.kind == 0
        && (c.flags & crate::regexp::FLAG_Y) != 0
        && (!unicode || !ignore_case)
    {
        let pair = if c.ops.len() == 5
            && matches!(c.ops[0], crate::regexp::Op::Save(0))
            && let (
                crate::regexp::Op::GreedyClass(c1, 0) | crate::regexp::Op::PossessiveClass(c1, 0),
                crate::regexp::Op::Class(c2),
            ) = (&c.ops[1], &c.ops[2])
            && matches!(c.ops[3], crate::regexp::Op::Save(1))
            && matches!(c.ops[4], crate::regexp::Op::Match)
        {
            Some((*c1, *c2))
        } else if c.ops.len() == 7
            && matches!(c.ops[0], crate::regexp::Op::Save(0))
            && matches!(c.ops[1], crate::regexp::Op::Split(2, 4))
            && let crate::regexp::Op::Class(c1) = c.ops[2]
            && matches!(c.ops[3], crate::regexp::Op::Jump(1))
            && let crate::regexp::Op::Class(c2) = c.ops[4]
            && matches!(c.ops[5], crate::regexp::Op::Save(1))
            && matches!(c.ops[6], crate::regexp::Op::Match)
        {
            Some((c1, c2))
        } else {
            None
        };
        if let Some((c1, c2)) = pair {
            let cls1 = &c.classes[c1 as usize];
            let cls2 = &c.classes[c2 as usize];
            if cls1.unicode_props.is_empty()
                && cls2.unicode_props.is_empty()
                && !cls1.negated
                && cls1.specials == 0
                && cls1.ranges.is_empty()
                && cls1.astral_ranges.is_empty()
                && !cls2.negated
                && cls2.specials == 0
                && cls2.ranges.is_empty()
                && cls2.astral_ranges.is_empty()
            {
                let mut m1 = [0u64; 2];
                let mut m2 = [0u64; 2];
                for b in 0..128u8 {
                    if cls1.matches(b as u16, ignore_case) {
                        m1[(b >> 6) as usize] |= 1u64 << (b & 63);
                    }
                    if cls2.matches(b as u16, ignore_case) {
                        m2[(b >> 6) as usize] |= 1u64 << (b & 63);
                    }
                }
                let mut buf = [0u8; 16];
                buf[0..8].copy_from_slice(&m2[0].to_le_bytes());
                buf[8..16].copy_from_slice(&m2[1].to_le_bytes());
                let arc: Arc<[u8]> = Arc::from(buf.as_slice());
                let ptr = arc.as_ptr();
                packed_lits.push(arc);
                return RegExpFastEntry {
                    mask_lo: m1[0],
                    mask_hi: m1[1],
                    kind: 11,
                    flat_replace: 0,
                    aux: 0,
                    lit_ptr: ptr,
                };
            }
        }
    }

    // Kind 12: anchored prefix ASCII literal + fixed-repeat ASCII class + `$`
    // (e.g. `/^#[0-9a-fA-F]{6}$/` in PostCSS hex color linter!).
    // Ops: `[Save(0), AnchorStart, Lit(p) | LitBytes(ps), SetCounter(s, n), Class(cid), DecAndJnz(s, 4), AnchorEnd, Save(1), Match]`.
    if !multiline
        && (!unicode || !ignore_case)
        && c.ops.len() == 9
        && matches!(c.ops[0], crate::regexp::Op::Save(0))
        && matches!(c.ops[1], crate::regexp::Op::AnchorStart)
        && let crate::regexp::Op::SetCounter(_, rep) = c.ops[3]
        && (1..=255).contains(&rep)
        && let crate::regexp::Op::Class(cid) = c.ops[4]
        && matches!(c.ops[5], crate::regexp::Op::DecAndJnz(_, 4))
        && matches!(c.ops[6], crate::regexp::Op::AnchorEnd)
        && matches!(c.ops[7], crate::regexp::Op::Save(1))
        && matches!(c.ops[8], crate::regexp::Op::Match)
    {
        let pref: Option<Vec<u8>> = match &c.ops[2] {
            crate::regexp::Op::Lit(u) if *u < 128 => Some(vec![*u as u8]),
            crate::regexp::Op::LitBytes(bs) if !bs.is_empty() && bs.len() <= 32 => Some(bs.clone()),
            _ => None,
        };
        let cls = &c.classes[cid as usize];
        if let Some(mut pref_bytes) = pref
            && cls.unicode_props.is_empty()
            && !cls.negated
            && cls.specials == 0
            && cls.ranges.is_empty()
            && cls.astral_ranges.is_empty()
        {
            if ignore_case {
                for b in &mut pref_bytes {
                    *b = b.to_ascii_lowercase();
                }
            }
            let mut m = [0u64; 2];
            for b in 0..128u8 {
                if cls.matches(b as u16, ignore_case) {
                    m[(b >> 6) as usize] |= 1u64 << (b & 63);
                }
            }
            let plen = pref_bytes.len();
            let arc: Arc<[u8]> = Arc::from(pref_bytes.into_boxed_slice());
            let ptr = arc.as_ptr();
            packed_lits.push(arc);
            return RegExpFastEntry {
                mask_lo: m[0],
                mask_hi: m[1],
                kind: 12,
                flat_replace: 0,
                aux: (plen as u32) | ((rep as u32) << 8) | (u32::from(ignore_case) << 16),
                lit_ptr: ptr,
            };
        }
    }

    // Kind 13: `(^|[CLASS])<ascii-lit>$` (e.g. `RE_URL_NAME = /(^|[\t\n\f\r "'(),/:;[\]{}])url$/i`).
    // Ops: `[Save(0), Save(2)?, Split(a, b), AnchorStart, Jump(c), Class(cid), Save(3)?, Lit/LitBytes..., AnchorEnd, Save(1), Match]`.
    if entry.kind == 0 && !multiline && (!unicode || !ignore_case) && c.ops.len() >= 10 {
        let mut p = 1usize;
        if matches!(c.ops.first(), Some(crate::regexp::Op::Save(0))) {
            let has_g1 = matches!(c.ops.get(p), Some(crate::regexp::Op::Save(2)));
            if has_g1 {
                p += 1;
            }
            if p + 4 < c.ops.len()
                && let crate::regexp::Op::Split(a, b) = c.ops[p]
                && a == p + 1
                && b == p + 3
                && matches!(c.ops[p + 1], crate::regexp::Op::AnchorStart)
                && matches!(c.ops[p + 2], crate::regexp::Op::Jump(j) if j == p + 4)
                && let crate::regexp::Op::Class(cid) = c.ops[p + 3]
            {
                p += 4;
                let ok_close = !has_g1 || matches!(c.ops.get(p), Some(crate::regexp::Op::Save(3)));
                if ok_close {
                    if has_g1 {
                        p += 1;
                    }
                    let mut lit_bytes = Vec::new();
                    while p < c.ops.len() {
                        match &c.ops[p] {
                            crate::regexp::Op::Lit(u) if *u < 128 => {
                                let b = *u as u8;
                                lit_bytes.push(if ignore_case { b.to_ascii_lowercase() } else { b });
                                p += 1;
                            }
                            crate::regexp::Op::LitBytes(bs) => {
                                for &b in bs {
                                    lit_bytes.push(if ignore_case { b.to_ascii_lowercase() } else { b });
                                }
                                p += 1;
                            }
                            _ => break,
                        }
                    }
                    let cls = &c.classes[cid as usize];
                    if !lit_bytes.is_empty()
                        && lit_bytes.len() <= 32
                        && p + 3 == c.ops.len()
                        && matches!(c.ops[p], crate::regexp::Op::AnchorEnd)
                        && matches!(c.ops[p + 1], crate::regexp::Op::Save(1))
                        && matches!(c.ops[p + 2], crate::regexp::Op::Match)
                        && cls.unicode_props.is_empty()
                        && !cls.negated
                        && cls.specials == 0
                        && cls.ranges.is_empty()
                        && cls.astral_ranges.is_empty()
                    {
                        let mut m = [0u64; 2];
                        for b in 0..128u8 {
                            if cls.matches(b as u16, ignore_case) {
                                m[(b >> 6) as usize] |= 1u64 << (b & 63);
                            }
                        }
                        let llen = lit_bytes.len();
                        let arc: Arc<[u8]> = Arc::from(lit_bytes.into_boxed_slice());
                        let ptr = arc.as_ptr();
                        packed_lits.push(arc);
                        return RegExpFastEntry {
                            mask_lo: m[0],
                            mask_hi: m[1],
                            kind: 13,
                            flat_replace: 0,
                            aux: (llen as u32) | (u32::from(ignore_case) << 8),
                            lit_ptr: ptr,
                        };
                    }
                }
            }
        }
    }

    // Kind 14 / 16: unanchored leading ASCII literal prefix reject (case-sensitive OR `/i`, non-`/u`),
    // e.g. `/var\((--[a-z0-9-]+)\)/i` in PostCSS `String.prototype.match`!
    // Overrides lower-fidelity Kind 5 (`required_ascii_byte`) / Kind 6 (`FirstByteMask`) when exact!
    if (entry.kind == 0 || entry.kind == 5 || entry.kind == 6)
        && !multiline
        && (!unicode || !ignore_case)
        && matches!(c.ops.first(), Some(crate::regexp::Op::Save(0)))
        && !c.ops.iter().any(|op| matches!(op, crate::regexp::Op::Split(_, _)))
    {
        // Try Kind 16 first: `[Save(0), Lit/LitBytes(pref), Save(2), Lit/LitBytes(cap_pref)?, Greedy/PossessiveClass(cid, 1), Save(3), Lit/LitBytes(suf), Save(1), Match]`
        if c.num_captures == 2 && c.named_groups.is_empty() && (c.flags & crate::regexp::FLAG_D) == 0 {
            let mut p = 1usize;
            let mut pref = Vec::new();
            while p < c.ops.len() {
                match &c.ops[p] {
                    crate::regexp::Op::Lit(u) if *u < 128 => {
                        let b = *u as u8;
                        pref.push(if ignore_case { b.to_ascii_lowercase() } else { b });
                        p += 1;
                    }
                    crate::regexp::Op::LitBytes(bs) => {
                        for &b in bs {
                            pref.push(if ignore_case { b.to_ascii_lowercase() } else { b });
                        }
                        p += 1;
                    }
                    _ => break,
                }
            }
            if !pref.is_empty()
                && pref.len() <= 16
                && matches!(c.ops.get(p), Some(crate::regexp::Op::Save(2)))
            {
                p += 1;
                let mut cap_pref = Vec::new();
                while p < c.ops.len() {
                    match &c.ops[p] {
                        crate::regexp::Op::Lit(u) if *u < 128 => {
                            let b = *u as u8;
                            cap_pref.push(if ignore_case { b.to_ascii_lowercase() } else { b });
                            p += 1;
                        }
                        crate::regexp::Op::LitBytes(bs) => {
                            for &b in bs {
                                cap_pref.push(if ignore_case { b.to_ascii_lowercase() } else { b });
                            }
                            p += 1;
                        }
                        _ => break,
                    }
                }
                if cap_pref.len() <= 16
                    && let Some(
                        crate::regexp::Op::GreedyClass(cid, 1)
                        | crate::regexp::Op::PossessiveClass(cid, 1),
                    ) = c.ops.get(p)
                {
                    let cls = &c.classes[*cid as usize];
                    p += 1;
                    if matches!(c.ops.get(p), Some(crate::regexp::Op::Save(3)))
                        && cls.unicode_props.is_empty()
                        && !cls.negated
                        && cls.specials == 0
                        && cls.ranges.is_empty()
                        && cls.astral_ranges.is_empty()
                    {
                        p += 1;
                        let mut suf = Vec::new();
                        while p < c.ops.len() {
                            match &c.ops[p] {
                                crate::regexp::Op::Lit(u) if *u < 128 => {
                                    let b = *u as u8;
                                    suf.push(if ignore_case { b.to_ascii_lowercase() } else { b });
                                    p += 1;
                                }
                                crate::regexp::Op::LitBytes(bs) => {
                                    for &b in bs {
                                        suf.push(if ignore_case { b.to_ascii_lowercase() } else { b });
                                    }
                                    p += 1;
                                }
                                _ => break,
                            }
                        }
                        if suf.len() <= 16
                            && p + 2 == c.ops.len()
                            && matches!(c.ops[p], crate::regexp::Op::Save(1))
                            && matches!(c.ops[p + 1], crate::regexp::Op::Match)
                            && (suf.is_empty() || !cls.matches(suf[0] as u16, ignore_case))
                        {
                            let mut m = [0u64; 2];
                            for b in 0..128u8 {
                                if cls.matches(b as u16, ignore_case) {
                                    m[(b >> 6) as usize] |= 1u64 << (b & 63);
                                }
                            }
                            let mut buf = Vec::with_capacity(pref.len() + cap_pref.len() + suf.len());
                            buf.extend_from_slice(&pref);
                            buf.extend_from_slice(&cap_pref);
                            buf.extend_from_slice(&suf);
                            let aux = (pref.len() as u32)
                                | ((cap_pref.len() as u32) << 8)
                                | ((suf.len() as u32) << 16)
                                | (u32::from(ignore_case) << 24);
                            let arc: Arc<[u8]> = Arc::from(buf.into_boxed_slice());
                            let ptr = arc.as_ptr();
                            packed_lits.push(arc);
                            return RegExpFastEntry {
                                mask_lo: m[0],
                                mask_hi: m[1],
                                kind: 16,
                                flat_replace: 0,
                                aux,
                                lit_ptr: ptr,
                            };
                        }
                    }
                }
            }
        }

        let mut lit_bytes = Vec::new();
        let mut p = 1usize;
        while p < c.ops.len() && lit_bytes.len() < 16 {
            match &c.ops[p] {
                crate::regexp::Op::Save(_) => {
                    p += 1;
                }
                crate::regexp::Op::Lit(u) if *u < 128 => {
                    let b = *u as u8;
                    lit_bytes.push(if ignore_case { b.to_ascii_lowercase() } else { b });
                    p += 1;
                }
                crate::regexp::Op::LitBytes(bs) => {
                    for &b in bs {
                        if lit_bytes.len() < 16 {
                            lit_bytes.push(if ignore_case { b.to_ascii_lowercase() } else { b });
                        }
                    }
                    p += 1;
                }
                _ => break,
            }
        }
        if lit_bytes.len() >= 2 {
            let llen = lit_bytes.len();
            let arc: Arc<[u8]> = Arc::from(lit_bytes.into_boxed_slice());
            let ptr = arc.as_ptr();
            packed_lits.push(arc);
            return RegExpFastEntry {
                mask_lo: 0,
                mask_hi: 0,
                kind: 14,
                flat_replace: 0,
                aux: (llen as u32) | (u32::from(ignore_case) << 8),
                lit_ptr: ptr,
            };
        }
    }

    // Kind 17: PapaParse strict decimal float regex (`/^\s*-?(\d+\.?|\.\d+|\d+\.\d+)([eE][-+]?\d+)?\s*$/`)
    if !multiline
        && !ignore_case
        && !unicode
        && (c.flags & (crate::regexp::FLAG_G | crate::regexp::FLAG_Y | crate::regexp::FLAG_D)) == 0
        && c.source == r"^\s*-?(\d+\.?|\.\d+|\d+\.\d+)([eE][-+]?\d+)?\s*$"
    {
        return RegExpFastEntry {
            mask_lo: 0,
            mask_hi: 0,
            kind: 17,
            flat_replace: 0,
            aux: 0,
            lit_ptr: core::ptr::null(),
        };
    }

    // Kind 18: fast-xml-parser `numRegex = /^([\-\+])?(0*)([0-9]*(\.[0-9]*)?)$/`
    if !multiline
        && !ignore_case
        && !unicode
        && (c.flags & (crate::regexp::FLAG_G | crate::regexp::FLAG_Y | crate::regexp::FLAG_D)) == 0
        && c.source == r"^([\-\+])?(0*)([0-9]*(\.[0-9]*)?)$"
    {
        return RegExpFastEntry {
            mask_lo: 0,
            mask_hi: 0,
            kind: 18,
            flat_replace: 0,
            aux: 0,
            lit_ptr: core::ptr::null(),
        };
    }

    // Kind 19: fast-xml-parser `attrsRegx = /([^\s=]+)\s*(=\s*(?:"([^"]*)"|'([^']*)'))?/gm`
    if !ignore_case
        && !unicode
        && (c.flags & crate::regexp::FLAG_G) != 0
        && (c.flags & (crate::regexp::FLAG_Y | crate::regexp::FLAG_D)) == 0
        && c.source == r#"([^\s=]+)\s*(=\s*(?:"([^"]*)"|'([^']*)'))?"#
    {
        return RegExpFastEntry {
            mask_lo: 0,
            mask_hi: 0,
            kind: 19,
            flat_replace: 0,
            aux: 0,
            lit_ptr: core::ptr::null(),
        };
    }

    // Kind 20: React RichText capturing split `/(`[^`]+`|#INC-\d+)/g`
    if !multiline
        && !ignore_case
        && !unicode
        && (c.flags & (crate::regexp::FLAG_Y | crate::regexp::FLAG_D)) == 0
        && c.dfa.as_ref().is_some_and(|d| d.full_cap1 && d.exact_end && !d.anchored_start)
        && c.source == r"(`[^`]+`|#INC-\d+)"
    {
        return RegExpFastEntry {
            mask_lo: 0,
            mask_hi: 0,
            kind: 20,
            flat_replace: 0,
            aux: 0,
            lit_ptr: core::ptr::null(),
        };
    }

    // Kind 15: `^[-+]?0x[a-fA-F0-9]+$` (`hexRegex` in fast-xml-parser `toNumber`!).
    // Ops: `[Save(0), AnchorStart, Split(3, 4), Class(sign), LitBytes("0x"), GreedyClass/PossessiveClass(hex, 1), AnchorEnd, Save(1), Match]`.
    if !multiline
        && !ignore_case
        && c.ops.len() == 9
        && matches!(c.ops[0], crate::regexp::Op::Save(0))
        && matches!(c.ops[1], crate::regexp::Op::AnchorStart)
        && matches!(c.ops[2], crate::regexp::Op::Split(3, 4))
        && let crate::regexp::Op::Class(sign_cid) = c.ops[3]
        && let crate::regexp::Op::LitBytes(ref pref) = c.ops[4]
        && pref.len() == 2
        && let crate::regexp::Op::GreedyClass(hex_cid, 1) | crate::regexp::Op::PossessiveClass(hex_cid, 1) = c.ops[5]
        && matches!(c.ops[6], crate::regexp::Op::AnchorEnd)
        && matches!(c.ops[7], crate::regexp::Op::Save(1))
        && matches!(c.ops[8], crate::regexp::Op::Match)
    {
        let scls = &c.classes[sign_cid as usize];
        let hcls = &c.classes[hex_cid as usize];
        if scls.unicode_props.is_empty()
            && !scls.negated
            && scls.specials == 0
            && scls.ranges.is_empty()
            && scls.astral_ranges.is_empty()
            && hcls.unicode_props.is_empty()
            && !hcls.negated
            && hcls.specials == 0
            && hcls.ranges.is_empty()
            && hcls.astral_ranges.is_empty()
        {
            let mut sm = [0u64; 2];
            let mut hm = [0u64; 2];
            for b in 0..128u8 {
                if scls.matches(b as u16, false) {
                    sm[(b >> 6) as usize] |= 1u64 << (b & 63);
                }
                if hcls.matches(b as u16, false) {
                    hm[(b >> 6) as usize] |= 1u64 << (b & 63);
                }
            }
            let mut buf = [0u8; 18];
            buf[0..8].copy_from_slice(&sm[0].to_le_bytes());
            buf[8..16].copy_from_slice(&sm[1].to_le_bytes());
            buf[16] = pref[0];
            buf[17] = pref[1];
            let arc: Arc<[u8]> = Arc::from(buf.as_slice());
            let ptr = arc.as_ptr();
            packed_lits.push(arc);
            return RegExpFastEntry {
                mask_lo: hm[0],
                mask_hi: hm[1],
                kind: 15,
                flat_replace: 0,
                aux: 0,
                lit_ptr: ptr,
            };
        }
    }

    if !ignore_case
        && !multiline
        && let FastMatcher::AnchoredLiteralSet {
            min_len,
            max_len,
            first_mask,
            lits,
            ..
        } = &c.fast_matcher
        && *min_len >= 1
        && *max_len <= 255
        && !lits.is_empty()
    {
        let total_bytes: usize = lits.iter().map(|s| 1 + s.len()).sum::<usize>() + 1;
        if total_bytes <= 4096 && lits.iter().all(|s| !s.is_empty() && s.len() <= 255) {
            let mut buf = Vec::with_capacity(total_bytes);
            for lit in lits.iter() {
                buf.push(lit.len() as u8);
                buf.extend_from_slice(lit);
            }
            buf.push(0u8);
            let arc: Arc<[u8]> = Arc::from(buf.into_boxed_slice());
            let ptr = arc.as_ptr();
            packed_lits.push(arc);
            entry = RegExpFastEntry {
                mask_lo: first_mask[0],
                mask_hi: first_mask[1],
                kind: 9,
                flat_replace: 0,
                aux: (*min_len as u32) | ((*max_len as u32) << 8),
                lit_ptr: ptr,
            };
        }
    }
    entry
}

/// # Safety
/// `state` must be a valid non-null pointer to the active `VmState` whose `vm_ptr` points to the owning `Vm`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_throw_proxy_set_falsy(state: *mut VmState) {
    let mut vm_guard = unsafe { crate::slow::vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    // @ref LLP 0019.003#6-source-loader — the trap has run once. Only
    // the restored caller determines whether a false result throws.
    #[cfg(feature = "host-source-text")]
    if crate::slow::non_strict_source(vm) {
        return;
    }
    let err = vm.make_type_error("'set' on proxy: trap returned falsish");
    vm.record_throw(err);
}

/// # Safety
/// `state` must be a valid non-null pointer to the active `VmState` whose `vm_ptr` points to the owning `Vm`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_check_proxy_set_invariants(
    state: *mut VmState,
    target_raw: u64,
    key_raw: u64,
    val_raw: u64,
) -> i32 {
    let mut vm_guard = unsafe { crate::slow::vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let mut scope = vm.root_scope();
    let h_t = scope.root(Value(target_raw));
    let h_k = scope.root(Value(key_raw));
    let h_v = scope.root(Value(val_raw));
    let atom = crate::collections::prop_key_to_atom(scope.vm(), Value(key_raw));
    let (tv, kv, vv) = (scope.get(h_t), scope.get(h_k), scope.get(h_v));
    let res = crate::proxy::verify_proxy_set_invariants(scope.vm(), tv, atom, kv, vv);
    drop(scope);
    match res {
        Ok(()) => {
            if vm.end_turn_if_spent() { 0 } else { 1 }
        }
        Err(exc) => {
            vm.record_throw(exc);
            0
        }
    }
}

/// # Safety
/// `state` must be a valid non-null pointer to the active `VmState` whose `vm_ptr` points to the owning `Vm`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_to_number_raw(state: *mut VmState, val_raw: u64) -> f64 {
    let mut vm_guard = unsafe { crate::slow::vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match crate::coerce::to_number(vm, Value(val_raw)) {
        Ok(n) => {
            vm.end_turn_if_spent();
            n
        }
        Err(exc) => {
            vm.record_throw(exc);
            f64::NAN
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::abi::{CallFrame, VmCaches};
    use crate::{Vm, VmConfig};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_heap::{CellHeader, ObjectCell};
    use ibex_value::Value;

    fn run_vm(src: &str, gc_stress: bool) -> (Vm, Value) {
        let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
        let cfg = VmConfig {
            lockdown: false,
            ..VmConfig::default()
        };
        let mut vm = Vm::new(cfg).expect("vm");
        vm.heap.gc_stress = gc_stress;
        vm.state.gc_stress = u32::from(gc_stress);
        vm.run_module(ibc).expect("run");
        let a_out = vm.roots.atoms.intern("__out");
        let g = Value::from_object(vm.roots.intrinsics.global_obj);
        let val = crate::object::get_prop_by_atom(&mut vm, g, a_out);
        (vm, val)
    }

    #[test]
    fn llp_0021_005_zeroed_caches_and_intrinsic_shape_flags() {
        assert!(core::mem::size_of::<VmCaches>() >= 256 * 1024);
        let caches = VmCaches::new_zeroed();
        assert_eq!(caches.by_val_get[0].shape_id, 0);
        assert_eq!(caches.gen_proto_cache[63].proto_epoch, 0);
        let zf = CallFrame::zeroed();
        let zbytes = unsafe {
            core::slice::from_raw_parts(
                (&zf as *const CallFrame) as *const u8,
                core::mem::size_of::<CallFrame>(),
            )
        };
        assert!(zbytes.iter().all(|&b| b == 0));

        let vm = Vm::new(VmConfig::default()).expect("vm");
        for (label, ptr) in [
            ("function_proto", vm.roots.intrinsics.function_proto),
            ("map_proto", vm.roots.intrinsics.map_proto),
            ("array_buffer_proto", vm.roots.intrinsics.array_buffer_proto),
        ] {
            assert!(!ptr.is_null(), "{label} must be installed");
            let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
            assert!(
                vm.shapes.has_accessor(hdr.extra),
                "{label} shape must carry SHAPE_FLAG_HAS_ACCESSOR"
            );
        }
        // DataView.prototype.byteLength getter installed via subsystems::define_getter
        let (mut vm2, val) = run_vm(
            r#"
            const dvDesc = Object.getOwnPropertyDescriptor(DataView.prototype, "byteLength");
            const mapDesc = Object.getOwnPropertyDescriptor(Map.prototype, "size");
            const fnCaller = Object.getOwnPropertyDescriptor(Function.prototype, "caller");
            const abDesc = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "byteLength");
            globalThis.__out = JSON.stringify([
                typeof dvDesc.get, dvDesc.enumerable, dvDesc.configurable,
                typeof mapDesc.get, mapDesc.enumerable, mapDesc.configurable,
                typeof fnCaller.get, fnCaller.configurable,
                typeof abDesc.get, abDesc.configurable
            ]);
            "#,
            false,
        );
        assert_eq!(
            vm2.format_value(val),
            r#"["function",false,true,"function",false,true,"function",true,"function",true]"#
        );
        let global_hdr = unsafe {
            (*(vm2.heap.ptr_to_raw(vm2.roots.intrinsics.global_obj) as *const ObjectCell)).header
        };
        // Non-configurable intrinsic globals (e.g., undefined / NaN / Infinity) propagate both flags.
        assert!((global_hdr.meta & ibex_heap::FLAG_OBJ_NON_CONFIG) != 0);
        assert!(vm2.shapes.has_non_config(global_hdr.extra));
    }

    #[test]
    fn llp_0007_026_define_own_fast_path_and_proxy_proto_soundness() {
        let src = r#"
            // 1. Hot OP_DEFINE_OWN (flags == 0x1c): inline add, overflow add, overwrite, proto-setter immunity
            let setterFired = 0;
            Object.defineProperty(Object.prototype, "trapKey", {
                configurable: true,
                set() { setterFired++; }
            });
            let sum = 0;
            const keys = ["k0", "k1", "k2", "k3", "k4", "k5", "trapKey"];
            for (let i = 0; i < 40; i++) {
                const o = {
                    [keys[0]]: i,
                    [keys[1]]: i + 1,
                    [keys[2]]: i + 2,
                    [keys[3]]: i + 3,
                    [keys[4]]: i + 4,
                    [keys[5]]: i + 5,
                    [keys[6]]: i + 6,
                    [keys[0]]: i * 2,
                };
                sum += o.k0 + o.k4 + o.k5 + o.trapKey;
            }
            delete Object.prototype.trapKey;

            // 2. Getter/setter literals + class methods + side-effectful key evaluated once
            let keyCalls = 0;
            const kObj = { toString() { keyCalls++; return "dyn"; } };
            const withAcc = {
                _v: 10,
                get x() { return this._v + 1; },
                set x(n) { this._v = n * 2; },
                [kObj]: 77,
            };
            withAcc.x = 5;
            const accVal = withAcc.x;

            // 3. Proxy defineProperty trap receives %Object.prototype%-backed descriptor
            //    from CreateDataProperty / CopyDataProperties (LLP 0007.026 bugfix).
            let trapProtoOk = false;
            let trapDescOk = false;
            const pTarget = {};
            const p = new Proxy(pTarget, {
                defineProperty(t, k, d) {
                    trapProtoOk = Object.getPrototypeOf(d) === Object.prototype;
                    trapDescOk = d.value === 123 && d.writable === true && d.enumerable === true && d.configurable === true;
                    return Reflect.defineProperty(t, k, d);
                }
            });
            // Object.assign doesn't trigger CreateDataProperty; Object.defineProperty/Proxy via CopyDataProperties
            // or computed own property on RegExp / Map / TypedArray:
            const m = new Map();
            Object.defineProperty(m, "tag", { value: 9, enumerable: true, configurable: true, writable: true });
            const re = /abc/;
            Object.defineProperty(re, "extra", { value: 4, enumerable: true, configurable: true, writable: true });
            // Trigger CreateDataProperty on Proxy via Object.fromEntries / Array.prototype.slice? No, Reflect/subclass:
            class PSub extends (function() { return p; }) {
                constructor() { super(); }
                fld = 123;
            }
            new PSub();

            globalThis.__out = JSON.stringify({
                setterFired, sum, keyCalls, accVal, dyn: withAcc.dyn,
                trapProtoOk, trapDescOk, pFld: pTarget.fld, mTag: m.tag, reExtra: re.extra
            });
        "#;
        let expected = r#"{"setterFired":0,"sum":4500,"keyCalls":1,"accVal":11,"dyn":77,"trapProtoOk":true,"trapDescOk":true,"pFld":123,"mTag":9,"reExtra":4}"#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "0007.026 gc_stress={gc_stress}");
        }
    }

    #[test]
    fn llp_0007_027_map_ctor_null_proto_and_clean_neg_arr_soundness() {
        let src = r#"
            // 1. C new Map(denseArrayOfPairs): 0, 2, 4, 16, 64 entries, dedup, -0, NaN, floats, tamper
            const m0 = new Map([]);
            const m2 = new Map([["a", 1], ["b", 1.5]]);
            const m4 = new Map([["k0", 10], ["k1", 20], ["k2", 30], ["k3", 40]]);
            const mDup = new Map([["x", 1], ["y", 2], ["x", 99], [-0, "a"], [+0, "b"], [NaN, "c"], [NaN, "d"], ["nz", -0]]);
            const mDupNum = new Map([[-0, 7], [+0, 8], [NaN, 5], [NaN, 6]]);
            const mNum = new Map([[1, 10], [2, 20], [3, 30], [4, 40], [5, 50]]);
            const pairs64 = [];
            for (let i = 0; i < 64; i++) pairs64.push(["p" + i, i * 3]);
            const m64 = new Map(pairs64);
            let m64Sum = 0;
            for (let i = 0; i < 20; i++) {
                const m = new Map(pairs64);
                m64Sum += m.get("p0") + m.get("p63") + m.size;
            }
            const dupKeys = Array.from(mDup.keys()).map(k => Object.is(k, -0) ? "-0" : String(k));
            const negZeroVal = Object.is(mDup.get("nz"), -0);

            // Tamper Map.prototype.set -> must invoke custom setter (live slot check)
            const origSet = Map.prototype.set;
            let customSetCalls = 0;
            Map.prototype.set = function(k, v) { customSetCalls++; return origSet.call(this, k, v * 10); };
            const mTamper = new Map([["t", 3], ["u", 4]]);
            Map.prototype.set = origSet;

            // Holey / short pair fallback
            const holey = [["ok", 1], ["short"]];
            const mHoley = new Map(holey);

            // 2. Post-miss empty Object.create(null) + transition + setPrototypeOf invalidation
            const emptyNull = Object.create(null);
            let nullMisses = 0;
            for (let i = 0; i < 30; i++) {
                if (emptyNull["miss_" + i] === undefined) nullMisses++;
            }
            emptyNull.hit = 42;
            const nullHit = emptyNull["hit"];
            const protoChanged = Object.create(null);
            Object.setPrototypeOf(protoChanged, { inherited: 77 });
            const nullInherited = protoChanged["inherited"];

            // 3. Clean arr[-1] fast path + Array.prototype / Object.prototype / subclass / own invalidation
            const arr = [10, 20, 30];
            let negMisses = 0;
            for (let i = 0; i < 20; i++) {
                if (arr[-1] === undefined && arr[-32768] === undefined) negMisses++;
            }
            Array.prototype[-1] = 55;
            const arrProtoNeg = arr[-1];
            delete Array.prototype[-1];
            const arrAfterDel = arr[-1] === undefined;

            Object.prototype[-2] = 66;
            const objProtoNeg = arr[-2];
            delete Object.prototype[-2];

            class SubArr extends Array {}
            SubArr.prototype[-1] = 88;
            const subNeg = new SubArr(1, 2)[-1];

            const ownArr = [1, 2];
            ownArr[-1] = 99;
            const ownNeg = ownArr[-1];

            globalThis.__out = JSON.stringify({
                s0: m0.size, m2b: m2.get("b"), m4k3: m4.get("k3"),
                dupX: mDup.get("x"), dupZ: mDup.get(0), dupNan: mDup.get(NaN),
                dupNumZ: mDupNum.get(0), dupNumNan: mDupNum.get(NaN),
                dupKeys, negZeroVal, mNum5: mNum.get(5), m64sz: m64.size, m64Sum,
                customSetCalls, tamperT: mTamper.get("t"), holeyShort: mHoley.get("short") === undefined,
                nullMisses, nullHit, nullInherited,
                negMisses, arrProtoNeg, arrAfterDel, objProtoNeg, subNeg, ownNeg
            });
        "#;
        let expected = r#"{"s0":0,"m2b":1.5,"m4k3":40,"dupX":99,"dupZ":"b","dupNan":"d","dupNumZ":8,"dupNumNan":6,"dupKeys":["x","y","0","NaN","nz"],"negZeroVal":true,"mNum5":50,"m64sz":64,"m64Sum":5060,"customSetCalls":2,"tamperT":30,"holeyShort":true,"nullMisses":30,"nullHit":42,"nullInherited":77,"negMisses":20,"arrProtoNeg":55,"arrAfterDel":true,"objProtoNeg":66,"subNeg":88,"ownNeg":99}"#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "0007.027 gc_stress={gc_stress}");
        }
    }

    #[test]
    fn wave22_direct_promise_resolvers_regexp_kinds_iter_rest_unshift_clear_and_map_subclass() {
        let src = r##"
            // 1. Direct Promise resolvers + one-shot semantics + sync throw + microtask draining
            let p1Val = 0, p2Err = "", p3Val = 0, p4Val = 0;
            const p1 = new Promise((res, rej) => { res(10); rej("ignored"); res(20); });
            p1.then(v => { p1Val = v; });
            const p2 = new Promise((res, rej) => { throw "boom"; });
            p2.catch(e => { p2Err = e; });
            const p3 = new Promise((res) => { res(Promise.resolve(33)); });
            p3.then(v => { p3Val = v; });
            let rLen = 0, jLen = 0;
            new Promise((res, rej) => { rLen = res.length; jLen = rej.length; res(1); });

            async function inner(x) { return await Promise.resolve({ v: x + 1 }); }
            async function outer() {
                const a = await inner(5);
                const b = await inner(a.v);
                p4Val = b.v;
            }
            outer();

            // 2. Async generator direct-step + cached closures + throwing/returning
            let agOut = [];
            async function* gen() {
                yield await Promise.resolve(1);
                yield 2;
                try { yield 3; } catch (e) { agOut.push("caught:" + e); }
                return 4;
            }
            const agDone = (async () => {
                const g = gen();
                agOut.push((await g.next()).value);
                agOut.push((await g.next()).value);
                agOut.push((await g.next()).value);
                agOut.push((await g.throw("err")).value);
            })();

            // 3. RegExp kinds 11..15 (sticky RE_QUOTED, hex color, RE_URL_NAME, var() prefix, hexRegex)
            const reQuoted = /[\t\n\f\r ]*["']/y;
            reQuoted.lastIndex = 1;
            const qHit = reQuoted.test("a  'x'") && reQuoted.lastIndex === 4;
            reQuoted.lastIndex = 1;
            const qMiss = !reQuoted.test("a  x") && reQuoted.lastIndex === 0;
            const reHex6 = /^#[0-9a-fA-F]{6}$/;
            const h6 = [reHex6.test("#a1B2c3"), reHex6.test("#12345"), reHex6.test("#12345g"), reHex6.test("x#123456")];
            const reUrl = /(^|[\t\n\f\r "'(),/:;[\]{}])url$/i;
            const uRes = [reUrl.test("url"), reUrl.test(" URL"), reUrl.test("curl"), reUrl.test("(uRl")];
            const reVar = /var\((--[a-z0-9-]+)\)/i;
            const vMiss = "10px solid #fff".match(reVar) === null;
            const vHit = "color: VAR(--accent-1)".match(reVar)[1];
            const reHex = /^[-+]?0x[a-fA-F0-9]+$/;
            const hx = [reHex.test("0x1aF"), reHex.test("-0xFF"), reHex.test("+0x0"), reHex.test("12345"), reHex.test("0x")];

            // 4. Boolean(x), IterRest, Array.prototype.unshift, Map/Set.clear, Map subclass OP_ITER_OPEN
            const bools = [Boolean(), Boolean(0), Boolean(1), Boolean(""), Boolean("a"), Boolean(null), Boolean({})];
            const [head, ...tail] = [10, 20, 30, 40];
            const [d0, ...dRest] = [1.5, 2.5, 3.5];
            const [only, ...emptyRest] = ["x"];
            const ua = [3, 4];
            const uLen1 = ua.unshift(1, 2);
            const uLen2 = ua.unshift("z");
            const s = new Set(["a", "b"]); s.clear(); const sSz = s.size;
            const m = new Map([["k", 1]]); m.clear(); const mSz = m.size;

            class SubMap extends Map {
                add(k, v) { this.set(k, v); }
            }
            const sm = new SubMap();
            sm.add("a", 1); sm.add("b", 2);
            let smSum = 0;
            for (let iter = 0; iter < 5; iter++) {
                for (const [k, v] of sm) smSum += k.length + v;
            }
            // Subclass overriding [Symbol.iterator] must invalidate / bail out cleanly!
            SubMap.prototype[Symbol.iterator] = function*() { yield ["override", 99]; };
            let smOv = "";
            for (const [k, v] of sm) smOv = k + ":" + v;

            Promise.all([p1, p3, agDone]).then(() => Promise.resolve()).then(() => {
                globalThis.__out = JSON.stringify({
                    p1Val, p2Err, p3Val, p4Val, rLen, jLen, agOut,
                    qHit, qMiss, h6, uRes, vMiss, vHit, hx,
                    bools, head, tail, d0, dRest, only, emptyRest,
                    uLen1, uLen2, ua, sSz, mSz, smSum, smOv
                });
            });
        "##;
        let expected = r#"{"p1Val":10,"p2Err":"boom","p3Val":33,"p4Val":7,"rLen":1,"jLen":1,"agOut":[1,2,3,"caught:err",4],"qHit":true,"qMiss":true,"h6":[true,false,false,false],"uRes":[true,true,false,true],"vMiss":true,"vHit":"--accent-1","hx":[true,true,true,false,false],"bools":[false,false,true,false,true,false,true],"head":10,"tail":[20,30,40],"d0":1.5,"dRest":[2.5,3.5],"only":"x","emptyRest":[],"uLen1":4,"uLen2":5,"ua":["z",1,2,3,4],"sSz":0,"mSz":0,"smSum":25,"smOv":"override:99"}"#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "wave22 gc_stress={gc_stress}");
        }
    }

    #[test]
    fn wave23a_assign24_proxy_apply_gen_iter_next_symbol_for_object_create_flat_find_index_trim_end() {
        let src = r#"
            // 1. CopyDataProperties / Object.assign > 8 properties (up to 24 props)
            const big = {
                p0: 0, p1: 1, p2: 2, p3: 3, p4: 4, p5: 5,
                p6: 6, p7: 7, p8: 8, p9: 9, p10: 10, p11: 11, p12: 12
            };
            let assignSum = 0;
            for (let i = 0; i < 6; i++) {
                const c = { ...big, p12: i, extra: i + 1 };
                assignSum += c.p0 + c.p8 + c.p12 + c.extra;
            }

            // 2. Proxy [[Call]] apply trap C fast path + revocation + non-closure trap fallback
            const base = (a, b) => a * 10 + b;
            let trapHits = 0;
            const px = new Proxy(base, {
                apply(target, thisArg, argList) {
                    trapHits++;
                    return Reflect.apply(target, thisArg, argList) + 1;
                }
            });
            let pxSum = 0;
            for (let i = 0; i < 8; i++) pxSum += px(i, 2);
            const rev = Proxy.revocable(base, { apply: (t, th, al) => t(...al) });
            const revOk = rev.proxy(3, 4);
            rev.revoke();
            let revThrew = false;
            try { rev.proxy(3, 4); } catch (e) { revThrew = e instanceof TypeError; }

            // 3. Generator & custom JS closure OP_ITER_NEXT C trampoline + throw + non-object result
            function* gen3(n) {
                for (let i = 0; i < n; i++) yield i * 2;
            }
            let genSum = 0;
            for (let r = 0; r < 5; r++) {
                for (const v of gen3(6)) genSum += v;
            }
            const customIter = {
                [Symbol.iterator]() {
                    let i = 0;
                    return { next() { return i < 3 ? { done: false, value: 10 + i++ } : { done: true }; } };
                }
            };
            let custSum = 0;
            for (const v of customIter) custSum += v;
            let badIterThrew = false;
            try {
                for (const v of { [Symbol.iterator]() { return { next() { return 42; } }; } }) {}
            } catch (e) { badIterThrew = e instanceof TypeError; }

            // 4. Symbol.for(str) cache + Object.create(protoObj) cache + mutation invalidation
            const s1 = Symbol.for("w23_key");
            let sSame = true;
            for (let i = 0; i < 6; i++) if (Symbol.for("w23_key") !== s1) sSame = false;
            const proto = { tag: 77 };
            let ocSum = 0;
            for (let i = 0; i < 6; i++) {
                const o = Object.create(proto);
                o.x = i;
                ocSum += o.tag + o.x;
            }
            proto.tag = 100;
            const ocAfter = Object.create(proto).tag;

            // 5. Array.prototype.flat(1), findIndex, push(), String.prototype.trimEnd, IterRest
            const fl = [[1, 2], 3, [4.5, 5.5], []].flat();
            const fi1 = [10, 20, 30, 40].findIndex((x) => x > 25);
            const fi2 = [10, 20].findIndex((x) => x > 99);
            const te = ["hello   \t\n", "plain", "   "].map((s) => s.trimEnd());
            const pa = [1, 2];
            const p0 = pa.push();
            const [rh, ...rt] = [7, 8, 9];

            globalThis.__out = JSON.stringify({
                assignSum, trapHits, pxSum, revOk, revThrew,
                genSum, custSum, badIterThrew,
                sSame, ocSum, ocAfter,
                fl, fi1, fi2, te, p0, rh, rt
            });
        "#;
        let expected = r#"{"assignSum":84,"trapHits":8,"pxSum":304,"revOk":34,"revThrew":true,"genSum":150,"custSum":33,"badIterThrew":true,"sSame":true,"ocSum":477,"ocAfter":100,"fl":[1,2,3,4.5,5.5],"fi1":2,"fi2":-1,"te":["hello","plain",""],"p0":2,"rh":7,"rt":[8,9]}"#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "wave23a gc_stress={gc_stress}");
        }
    }

    #[test]
    fn wave23b_regexp_k16_to_k20_coll_foreach_splice_args16_and_f64_str() {
        let src = r##"
            // 1. Kind 16: /var\((--[a-z0-9-]+)\)/i (miss + match + match array props)
            const reVar = /var\((--[a-z0-9-]+)\)/i;
            // Warm match_props_shape once via a different match so C nursery match path engages
            const warm = "abc".match(/(b)/);
            const vm1 = "background: var(--bg-main);".match(reVar);
            const vm2 = "VAR(--Accent-2)".match(reVar);
            const vm3 = "color: #fff;".match(reVar);

            // 2. Kind 17: PapaParse float regex
            const reFloat = /^\s*-?(\d+\.?|\.\d+|\d+\.\d+)([eE][-+]?\d+)?\s*$/;
            const flRes = [
                reFloat.test("19.95"), reFloat.test(" -0.5e+2 "), reFloat.test("42."),
                reFloat.test(".75"), reFloat.test("abc"), reFloat.test("1.2.3"), reFloat.test("")
            ];

            // 3. Kind 18: fast-xml-parser numRegex
            const numRegex = /^([\-\+])?(0*)([0-9]*(\.[0-9]*)?)$/;
            const nm1 = numRegex.exec("-0012.34");
            const nm2 = numRegex.exec("42");
            const nm3 = numRegex.exec("abc");

            // 4. Kind 19: fast-xml-parser global attrsRegx
            const attrsRegx = /([^\s=]+)\s*(=\s*(?:"([^"]*)"|'([^']*)'))?/gm;
            const attrOut = [];
            let am;
            while ((am = attrsRegx.exec(' id="42" stock=\'true\' flag')) !== null) {
                attrOut.push([am[0], am[1], am[3] ?? am[4] ?? null, am.index]);
            }

            // 5. Kind 20: React RichText capturing split
            const splitRes = "Fix `parser` on #INC-42 and `gc`!".split(/(`[^`]+`|#INC-\d+)/g);

            // 6. Set.prototype.forEach & Map.prototype.forEach (empty + populated + thisArg + clear)
            const s0 = new Set();
            let s0Cnt = 0;
            s0.forEach(() => { s0Cnt++; });
            const s1 = new Set(["a", "b", "c"]);
            const sOut = [];
            const ctx = { tag: "!" };
            s1.forEach(function(v, k, set) { sOut.push(v + ":" + k + this.tag + (set === s1)); }, ctx);
            const m1 = new Map([["k1", 10], ["k2", 20]]);
            const mOut = [];
            m1.forEach(function(v, k, mp) { mOut.push(k + "=" + v + this.tag + (mp === m1)); }, ctx);

            // 7. Dense Array.prototype.splice(start, del) on PackedValues & PackedDouble
            const sp1 = ["a", "b", "c", "d", "e"];
            const r1 = sp1.splice(2, 2);
            const sp2 = [1.5, 2.5, 3.5, 4.5];
            const r2 = sp2.splice(1);

            // 8. TagArgumentsObj up to 16 args + arguments[i]
            function sumArgs() {
                let t = 0;
                for (let i = 0; i < arguments.length; i++) t += arguments[i];
                return t;
            }
            let argSum = 0;
            for (let k = 0; k < 4; k++) argSum += sumArgs(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12);

            // 9. Clean 1..2 decimal float String(x) & str + float / str + bool
            const fStrs = [String(19.95), String(-0.5), String(100.25), "p=" + 19.95, true + ":ok", "x=" + false];

            globalThis.__out = JSON.stringify({
                warm: warm[1],
                vm1: [vm1[0], vm1[1], vm1.index],
                vm2: [vm2[0], vm2[1], vm2.index],
                vm3,
                flRes,
                nm1: [nm1[0], nm1[1], nm1[2], nm1[3], nm1[4]],
                nm2: [nm2[0], nm2[1] ?? null, nm2[2], nm2[3], nm2[4] ?? null],
                nm3,
                attrOut,
                splitRes,
                s0Cnt, sOut, mOut,
                sp1, r1, sp2, r2,
                argSum,
                fStrs
            });
        "##;
        let expected = r##"{"warm":"b","vm1":["var(--bg-main)","--bg-main",12],"vm2":["VAR(--Accent-2)","--Accent-2",0],"vm3":null,"flRes":[true,true,true,true,false,false,false],"nm1":["-0012.34","-","00","12.34",".34"],"nm2":["42",null,"","42",null],"nm3":null,"attrOut":[["id=\"42\"","id","42",1],["stock='true'","stock","true",9],["flag","flag",null,22]],"splitRes":["Fix ","`parser`"," on ","#INC-42"," and ","`gc`","!"],"s0Cnt":0,"sOut":["a:a!true","b:b!true","c:c!true"],"mOut":["k1=10!true","k2=20!true"],"sp1":["a","b","e"],"r1":["c","d"],"sp2":[1.5],"r2":[2.5,3.5,4.5],"argSum":312,"fStrs":["19.95","-0.5","100.25","p=19.95","true:ok","x=false"]}"##;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "wave23b gc_stress={gc_stress}");
        }
    }


    #[test]
    fn wave24_in_obj_str_obj_hash_epoch_gen_open_close_spread_findlast_rest6_bool_byval() {
        let src = r#"
            // 1. OP_IN C fast path: own data, own getter, proto data, proto getter, absent, delete/dict invalidation
            const baseProto = { inherited: 11, get pget() { return 22; } };
            const o1 = Object.create(baseProto);
            o1.own = 33;
            Object.defineProperty(o1, "oget", { get() { return 44; }, configurable: true });
            const oNull = Object.create(null);
            let inSum = 0;
            for (let i = 0; i < 6; i++) {
                if ("own" in o1) inSum += 1;
                if ("oget" in o1) inSum += 2;
                if ("inherited" in o1) inSum += 4;
                if ("pget" in o1) inSum += 8;
                if (!("missing" in o1)) inSum += 16;
                if (!("anything" in oNull)) inSum += 32;
                if (Object.prototype.hasOwnProperty.call(o1, "oget")) inSum += 64;
                if (!Object.prototype.hasOwnProperty.call(o1, "pget")) inSum += 128;
            }
            // Dict deletion invalidates cached OP_IN
            const dObj = { a: 1, b: 2 };
            const dBefore = "a" in dObj;
            delete dObj.a;
            const dAfter = "a" in dObj;

            // 2. obj_hash_epoch decoupling: Map/Set with nursery object keys across GC preserves lookups
            const m = new Map();
            const keys = [];
            for (let i = 0; i < 200; i++) {
                const k = { id: i };
                keys.push(k);
                m.set(k, i * 3);
            }
            let mapSum = 0;
            for (let i = 0; i < 200; i++) mapSum += m.get(keys[i]);
            // Map & Set spread via ArrayAppendIterable(411)
            const sm = new Map([["a", 1], ["b", 2], ["c", 3]]);
            const ss = new Set([10, 20, 30]);
            const mapSpread = [...sm].map(([k, v]) => k + v).join(",");
            const setSpread = [...ss].reduce((a, b) => a + b, 0);

            // 3. Generator OP_ITER_OPEN + OP_ITER_CLOSE (early break/return) + ArrayAppendIterable([...gen()])
            let closedCount = 0;
            function* counter(n) {
                try {
                    for (let i = 0; i < n; i++) yield i * 5;
                } finally {
                    closedCount++;
                }
            }
            let earlySum = 0;
            for (let r = 0; r < 6; r++) {
                for (const v of counter(10)) {
                    earlySum += v;
                    if (v === 10) break;
                }
            }
            const genSpread = [...counter(5)].join("-");

            // 4. Array.prototype.findLast(277) direct + via Function.prototype.apply
            const flArr = [1, 4, 7, 10, 3, 8, 2];
            let flSum = 0;
            for (let i = 0; i < 6; i++) {
                flSum += flArr.findLast((x) => x > 5);
                flSum += Array.prototype.findLast.apply(flArr, [(x) => (x & 1) === 1]);
            }

            // 5. ObjectRest with 5 exclusions (React Card pattern) + O(1) arguments[i] / arguments.length
            let restSum = 0;
            for (let i = 0; i < 6; i++) {
                const { a, b, c, d, e, ...rest } = { a: 1, b: 2, c: 3, d: 4, e: 5, x: i, y: i + 10 };
                restSum += rest.x + rest.y;
            }
            function sumTail(a, b) {
                let s = 0;
                for (let i = 2; i < arguments.length; i++) s += arguments[i];
                return s;
            }
            let argSum = 0;
            for (let i = 0; i < 6; i++) argSum += sumTail(0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, i);

            // 6. Boolean[str] by_val_get (PapaParse dynamicTyping[field]) + primitive GetById PIC_ABSENT
            let boolMiss = 0;
            for (let i = 0; i < 10; i++) {
                const k = i % 2 === 0 ? "price" : "sku";
                if (true[k] === undefined && false[k] === undefined && "abc".then === undefined) boolMiss++;
            }
            const boolProtoHit = typeof true["toString"];

            globalThis.__out = JSON.stringify({
                inSum, dBefore, dAfter, mapSum, mapSpread, setSpread,
                closedCount, earlySum, genSpread, flSum, restSum, argSum, boolMiss, boolProtoHit
            });
        "#;
        let expected = r#"{"inSum":1530,"dBefore":true,"dAfter":false,"mapSum":59700,"mapSpread":"a1,b2,c3","setSpread":60,"closedCount":7,"earlySum":90,"genSpread":"0-5-10-15-20","flSum":66,"restSum":90,"argSum":285,"boolMiss":10,"boolProtoHit":"function"}"#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "wave24 gc_stress={gc_stress}");
        }
    }

    #[test]
    fn wave25a_specialized_sort_array_from_flat_map_array_add_prop_and_float_map_set() {
        let src = r#"
            // 1. Specialized zero-bytecode PackedDouble sort (a-b, b-a, stability, len<=1 unverified cmp)
            const cmpAsc = (a, b) => a - b;
            const cmpDesc = (a, b) => b - a;
            const single = [42].sort((x, y) => x - y);
            const nums = [30, 5, -2.5, 100, 0, 5, 12.25];
            nums.sort(cmpAsc);
            const numsDesc = [30, 5, -2.5, 100, 0, 5, 12.25];
            numsDesc.sort(cmpDesc);
            // NaN fallback must still match ES2024 without crashing
            const withNan = [3, NaN, 1, 2];
            withNan.sort(cmpAsc);

            // 2. Specialized zero-bytecode object-prop sort: a.p - b.p, b.p - a.p, destructured ({score:a},{score:b})=>b-a (stable!)
            const byScore = ({ score: a }, { score: b }) => b - a;
            const byX = (a, b) => a.x - b.x;
            // Warm IC once, then run multiple times to hit specialized C sort
            let scoreOrder = "";
            for (let r = 0; r < 4; r++) {
                const items = [
                    { id: "a", score: 1.5, x: 10 },
                    { id: "b", score: 3.25, x: 2 },
                    { id: "c", score: 1.5, x: 7 },
                    { id: "d", score: 0.75, x: 2 },
                    { id: "e", score: 3.25, x: 1 },
                ];
                items.sort(byScore);
                if (r === 3) scoreOrder = items.map((it) => it.id).join("");
            }
            let xOrder = "";
            for (let r = 0; r < 4; r++) {
                const pts = [{ id: 1, x: 9 }, { id: 2, x: 3 }, { id: 3, x: 3 }, { id: 4, x: 1 }];
                pts.sort(byX);
                if (r === 3) xOrder = pts.map((p) => p.id).join("");
            }

            // 3. Pure-C Array.from(Set / Map / Map.keys / Map.values / dense Array / exhausted iter)
            const m = new Map([["k1", 10], ["k2", 20], ["k3", 30]]);
            const s = new Set(["x", "y", "z"]);
            const fromSet = Array.from(s);
            const fromMapKeys = Array.from(m.keys());
            const fromMapVals = Array.from(m.values());
            const fromMap = Array.from(m);
            const fromArr = Array.from([1.5, 2.5, 3.5]);
            const it = m.keys();
            const firstDrain = Array.from(it);
            const secondDrain = Array.from(it);

            // 4. Pure-C Array.prototype.flatMap (dense arrays, scalars, empty, Proxy array, + chained .filter())
            const fm1 = [1, 2, 3].flatMap((x) => [x, x * 10]);
            const fm2 = ["a", "", "b"].flatMap((x) => (x ? [x, x.toUpperCase()] : [])).filter((x) => x.length > 0);
            const fm3 = [].flatMap((x) => [x]);
            const pxArr = new Proxy([8, 9], {});
            const fmProxy = [1].flatMap(() => pxArr);

            // 5. PIC_ARRAY_ADD_PROP on clean ArrayCell (`.startIndex` pattern) + read back + freeze guard
            let idxSum = 0;
            for (let i = 0; i < 8; i++) {
                const matches = ["a", "b"];
                matches.startIndex = i * 3 + 1;
                idxSum += matches.startIndex + matches.length;
            }
            let frozeThrew = false;
            try {
                const fa = Object.freeze([1]);
                fa.startIndex = 5;
            } catch (e) {
                frozeThrew = e instanceof TypeError;
            }

            // 6. Map.set with boxed-double float values (string, int, and object keys)
            const fmMap = new Map();
            const oKey = { tag: 1 };
            for (let i = 0; i < 6; i++) {
                fmMap.set("k" + i, i + 0.125);
                fmMap.set(i, i + 0.375);
            }
            fmMap.set(oKey, 9.625);
            const floatMapSum = fmMap.get("k5") + fmMap.get(5) + fmMap.get(oKey);

            globalThis.__out = JSON.stringify({
                single, nums, numsDesc, nanOk: withNan.filter((v) => isNaN(v)).length === 1 && withNan.length === 4,
                scoreOrder, xOrder,
                fromSet, fromMapKeys, fromMapVals, fromMap, fromArr, firstDrain, secondDrain,
                fm1, fm2, fm3, fmProxy,
                idxSum, frozeThrew, floatMapSum
            });
        "#;
        let expected = r#"{"single":[42],"nums":[-2.5,0,5,5,12.25,30,100],"numsDesc":[100,30,12.25,5,5,0,-2.5],"nanOk":true,"scoreOrder":"beacd","xOrder":"4231","fromSet":["x","y","z"],"fromMapKeys":["k1","k2","k3"],"fromMapVals":[10,20,30],"fromMap":[["k1",10],["k2",20],["k3",30]],"fromArr":[1.5,2.5,3.5],"firstDrain":["k1","k2","k3"],"secondDrain":[],"fm1":[1,10,2,20,3,30],"fm2":["a","A","b","B"],"fm3":[],"fmProxy":[8,9],"idxSum":108,"frozeThrew":true,"floatMapSum":20.125}"#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "wave25a gc_stress={gc_stress}");
        }
    }

    #[test]
    fn wave25b_by_val_get_4way_split_bank_and_gen_proto_iterator_inheritance() {
        let src = r#"
            // 1. 4-way split-bank by_val_get: exercise many (shape, key) pairs to hit ways 2..3,
            //    verify own/proto/absent + dict invalidation across all ways.
            const tables = [];
            for (let t = 0; t < 8; t++) {
                const obj = {};
                obj["base_" + t] = t;
                for (let k = 0; k < 24; k++) obj["k_" + k] = (t + 1) * 100 + k;
                tables.push(obj);
            }
            const keys = [];
            for (let k = 0; k < 24; k++) keys.push("k_" + k);
            keys.push("missing_key");
            let bvSum = 0;
            for (let r = 0; r < 6; r++) {
                for (let t = 0; t < tables.length; t++) {
                    const o = tables[t];
                    for (let k = 0; k < keys.length; k++) {
                        const v = o[keys[k]];
                        if (v !== undefined) bvSum += v;
                    }
                }
            }
            // Dict transition + delete invalidates cached by_val_get entry
            const d = { a: 10, b: 20, c: 30 };
            const dPre = d["a"] + d["a"];
            delete d.a;
            const dPost = d["a"] === undefined;

            // 2. ES2024 %GeneratorPrototype% -> %IteratorPrototype% inheritance & lean generator outer
            function* genA(x) {
                x || (yield 11);
                yield x + 22;
            }
            const g1 = genA(0);
            const gProto = Object.getPrototypeOf(Object.getPrototypeOf(g1));
            const iterProto = Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]()));
            const protoChainOk = Object.getPrototypeOf(gProto) === iterProto;
            const ownSymIter = Object.prototype.hasOwnProperty.call(g1, Symbol.iterator);
            const symIterSame = g1[Symbol.iterator] === iterProto[Symbol.iterator];
            const symIterSelf = g1[Symbol.iterator]() === g1;
            let genForOfSum = 0;
            for (let r = 0; r < 6; r++) {
                for (const v of genA(r === 0 ? 0 : 1)) genForOfSum += v;
            }
            const genSpread = [...genA(0)].join(",");

            // 3. Raw read-only arguments vs escaped/tagged arguments
            function rawSum(a, b) {
                let s = a + b;
                for (let i = 2; i < arguments.length; i++) s += arguments[i];
                return s;
            }
            function taggedArgs(a) { return arguments; }
            let rawArgSum = 0;
            for (let r = 0; r < 6; r++) rawArgSum += rawSum(1, 2, 3, 4, 5, r);
            const taggedCheck = Object.prototype.toString.call(taggedArgs(1)) === "[object Arguments]";

            globalThis.__out = JSON.stringify({
                bvSum, dPre, dPost,
                protoChainOk, ownSymIter, symIterSame, symIterSelf,
                genForOfSum, genSpread, rawArgSum, taggedCheck
            });
        "#;
        let expected = r#"{"bvSum":531648,"dPre":20,"dPost":true,"protoChainOk":true,"ownSymIter":false,"symIterSame":true,"symIterSelf":true,"genForOfSum":148,"genSpread":"11,22","rawArgSum":105,"taggedCheck":true}"#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "wave25b gc_stress={gc_stress}");
        }
    }
}
