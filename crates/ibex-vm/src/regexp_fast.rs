//! Compile-time RegExp AST analysis and zero-backtrack ASCII fast matchers.
//!
//! Populates both:
//! - `RegExpFastEntry` (32-byte C/Rust table for `RegExp.prototype.test`/`exec` and
//!   `RegExpLitTest` when fuel is unlimited), and
//! - `FastMatcher` (attached to `CompiledRegExp` for fast `exec`/`test`/`replace`/`split`
//!   even with `/g`, `/y`, `/u`, or bounded fuel).

use crate::abi::RegExpFastEntry;
use crate::regexp::{
    CompiledRegExp, FLAG_I, FLAG_M, FLAG_U, FLAG_Y, Op, RegExpError, RegExpInput, ascii_flip_case,
    is_digit, is_space, is_word, set_mask_bit,
};
use crate::regexp_exec::FlatMatches;
use crate::regexp_parse::Ast;

#[inline]
fn charge_fast_steps(steps_left: &mut usize, cost: usize) -> Result<(), RegExpError> {
    let c = cost.max(1);
    if *steps_left < c {
        *steps_left = 0;
        return Err(RegExpError::BudgetExceeded);
    }
    *steps_left -= c;
    Ok(())
}

/// One literal branch inside [`FastMatcher::AsciiLiteralAlt`].
#[derive(Clone, Debug)]
pub(crate) struct AsciiAltBranch {
    pub(crate) bytes: Box<[u8]>,
    pub(crate) wb_start: bool,
    pub(crate) wb_end: bool,
}

/// Compile-time classified zero-backtrack fast matcher attached to `CompiledRegExp`.
#[derive(Clone, Debug, Default)]
pub(crate) enum FastMatcher {
    #[default]
    None,
    /// Single-capture non-multiline anchored ASCII class run (`^<atom>*`, `^<atom>+`, `^<atom>*$`, `^<atom>+$`).
    AnchoredClassRun {
        ascii_mask: [u64; 2],
        min_len: usize,
        end_anchor: bool,
        non_ascii_bail: bool,
    },
    /// Single-capture unanchored single ASCII character class (`<atom>`).
    SingleClass {
        ascii_mask: [u64; 2],
        non_ascii_bail: bool,
    },
    /// Single-capture unanchored greedy ASCII class run (`<atom>+`).
    ClassRun {
        ascii_mask: [u64; 2],
        non_ascii_bail: bool,
    },
    /// Sticky (`/y`) 2-branch ASCII literal alternation with optional outer capture (`(a|b)/y`).
    StickyAlt2Lit {
        a: Box<[u8]>,
        b: Box<[u8]>,
        has_cap1: bool,
    },
    /// Single-capture case-sensitive non-multiline ASCII literal (`lit`, `^lit`, `lit$`, `^lit$`).
    Literal {
        bytes: Box<[u8]>,
        anchored_start: bool,
        anchored_end: bool,
    },
    /// Single-capture non-multiline ASCII literal alternation (case-sensitive or `/i`, optional
    /// per-branch `\b` word boundaries) — accelerates WAF/bot/keyword patterns without NFA dispatch.
    ///
    /// @ref LLP 0007.005#2-regexp-fastmatcherasciiliteralalt-cratesibex-vmsrcregexp_fastrs — zero-NFA ASCII literal alternation
    AsciiLiteralAlt {
        first_mask: [u64; 2],
        branches: Box<[AsciiAltBranch]>,
        icase: bool,
    },
    /// Single-capture case-sensitive non-multiline anchored ASCII literal set (`^(?:a|b|...)$`).
    AnchoredLiteralSet {
        min_len: usize,
        max_len: usize,
        len_mask: u64,
        first_mask: [u64; 2],
        lits: Box<[Box<[u8]>]>,
    },
    /// Necessary-condition ASCII byte that every match must consume at or after `start_index`.
    RequiredByte(u8),
    /// One literal byte followed by a repeated character class and the end of input.
    /// @ref LLP 0007.005#2-regexp-fastmatcherasciiliteralalt-cratesibex-vmsrcregexp_fastrs — capture-free Latin-1 suffix scan
    DelimitedSuffix {
        delimiter: u8,
        latin1_mask: [u64; 4],
        min_len: usize,
    },
    /// Necessary-condition Latin-1 first-byte ASCII mask for unanchored complex alternations.
    FirstByteMask {
        ascii_mask: [u64; 2],
        non_ascii_bail: bool,
    },
}

#[inline(always)]
fn mask_has(mask: &[u64; 2], b: u8) -> bool {
    let m = if b < 64 { mask[0] } else { mask[1] };
    ((m >> (b & 63)) & 1) != 0
}

impl FastMatcher {
    // This covers only non-sticky one-byte scans that cannot decline mid-match.
    pub(crate) fn fixed_flat_cost(&self) -> bool {
        match self {
            Self::SingleClass {
                non_ascii_bail: false,
                ..
            }
            | Self::ClassRun {
                non_ascii_bail: false,
                ..
            } => true,
            Self::Literal {
                bytes,
                anchored_start: false,
                anchored_end: false,
            } => !bytes.is_empty(),
            _ => false,
        }
    }

    #[inline(always)]
    pub(crate) fn is_cap1_whole_match(&self) -> bool {
        matches!(self, Self::StickyAlt2Lit { has_cap1: true, .. })
    }

    #[inline(always)]
    pub(crate) fn latin1_first_byte_mask(&self) -> Option<([u64; 2], bool)> {
        match *self {
            Self::FirstByteMask {
                ascii_mask,
                non_ascii_bail,
            } => Some((ascii_mask, non_ascii_bail)),
            _ => None,
        }
    }

    // @ref LLP 0003#2 — a visitor can consume spans of a single class
    // without collecting them. A rejected byte discards the entire attempt.
    #[inline]
    pub(crate) fn visit_single_class(
        bytes: &[u8],
        global: bool,
        mask: &[u64; 2],
        non_ascii_bail: bool,
        mut visit: impl FnMut(&[usize]) -> Option<()>,
    ) -> Option<()> {
        for (i, &b) in bytes.iter().enumerate() {
            if b < 128 {
                if mask_has(mask, b) {
                    visit(&[i, i + 1])?;
                    if !global {
                        break;
                    }
                }
            } else if non_ascii_bail {
                return None;
            }
        }
        Some(())
    }

    /// Fast zero-NFA global/non-global scan into `FlatMatches` for Latin-1 (and UTF-16 `RequiredByte`).
    pub(crate) fn try_exec_all_latin1(
        &self,
        input: RegExpInput<'_>,
        global: bool,
        flags: u32,
        num_captures: usize,
    ) -> Option<FlatMatches> {
        let sticky = (flags & FLAG_Y) != 0;
        if sticky {
            return None;
        }
        let RegExpInput::Latin1(bytes) = input else {
            if let RegExpInput::Utf16(u16_bytes) = input
                && let Self::RequiredByte(req) = self
                && crate::simd::find_u16_le_bytes_simd(u16_bytes, *req as u16).is_none()
            {
                return Some(FlatMatches {
                    num_captures,
                    caps: Vec::new(),
                });
            }
            return None;
        };
        let len = bytes.len();
        match self {
            Self::SingleClass {
                ascii_mask,
                non_ascii_bail,
            } => {
                let mut caps = Vec::with_capacity(if global { 16 } else { 2 });
                Self::visit_single_class(bytes, global, ascii_mask, *non_ascii_bail, |span| {
                    caps.extend_from_slice(span);
                    Some(())
                })?;
                Some(FlatMatches {
                    num_captures: 1,
                    caps,
                })
            }
            Self::ClassRun {
                ascii_mask,
                non_ascii_bail,
            } => {
                let mut caps = Vec::with_capacity(if global { 16 } else { 2 });
                let mut p = 0usize;
                while p < len {
                    let b = bytes[p];
                    if b < 128 {
                        if mask_has(ascii_mask, b) {
                            let s = p;
                            p += 1;
                            while p < len {
                                let b2 = bytes[p];
                                if b2 < 128 {
                                    if mask_has(ascii_mask, b2) {
                                        p += 1;
                                    } else {
                                        break;
                                    }
                                } else if *non_ascii_bail {
                                    return None;
                                } else {
                                    break;
                                }
                            }
                            caps.push(s);
                            caps.push(p);
                            if !global {
                                break;
                            }
                        } else {
                            p += 1;
                        }
                    } else if *non_ascii_bail {
                        return None;
                    } else {
                        p += 1;
                    }
                }
                Some(FlatMatches {
                    num_captures: 1,
                    caps,
                })
            }
            // Each of these can produce at most one match, including in global mode.
            Self::DelimitedSuffix { .. }
            | Self::AnchoredClassRun { .. }
            | Self::AnchoredLiteralSet { .. } => {
                let mut dummy = usize::MAX / 64;
                let m = self.try_exec(input, 0, flags, &mut dummy).ok()??;
                Some(FlatMatches {
                    num_captures: 1,
                    caps: m.map_or_else(Vec::new, |(s, e)| vec![s, e]),
                })
            }
            Self::Literal {
                bytes: pat,
                anchored_start: false,
                anchored_end: false,
            } if !pat.is_empty() => {
                let plen = pat.len();
                let mut caps = Vec::with_capacity(if global { 16 } else { 2 });
                let mut pos = 0usize;
                let first = pat[0];
                while pos + plen <= len {
                    let Some(rel) = crate::simd::find_byte_simd(&bytes[pos..], first) else {
                        break;
                    };
                    let idx = pos + rel;
                    if idx + plen > len {
                        break;
                    }
                    if plen == 1 || &bytes[idx..idx + plen] == pat.as_ref() {
                        caps.push(idx);
                        caps.push(idx + plen);
                        if !global {
                            break;
                        }
                        pos = idx + plen;
                    } else {
                        pos = idx + 1;
                    }
                }
                Some(FlatMatches {
                    num_captures: 1,
                    caps,
                })
            }
            Self::RequiredByte(req) => {
                if crate::simd::find_byte_simd(bytes, *req).is_none() {
                    Some(FlatMatches {
                        num_captures,
                        caps: Vec::new(),
                    })
                } else {
                    None
                }
            }
            Self::FirstByteMask {
                ascii_mask,
                non_ascii_bail,
            } => {
                for &b in bytes {
                    if b < 128 {
                        if mask_has(ascii_mask, b) {
                            return None;
                        }
                    } else if *non_ascii_bail {
                        return None;
                    }
                }
                Some(FlatMatches {
                    num_captures,
                    caps: Vec::new(),
                })
            }
            _ => None,
        }
    }

    /// Attempt a zero-backtrack Latin-1 fast match while strictly charging `steps_left`.
    ///
    /// Returns:
    /// - `Err(RegExpError::BudgetExceeded)` if the scan exhausts `steps_left`,
    /// - `Ok(None)` if the general NFA must run (with scanned steps already charged to `steps_left`),
    /// - `Ok(Some(None))` if guaranteed no match,
    /// - `Ok(Some(Some((start, end))))` if guaranteed exact match with `num_captures == 1`.
    #[inline]
    pub(crate) fn try_exec(
        &self,
        input: RegExpInput<'_>,
        start_index: usize,
        flags: u32,
        steps_left: &mut usize,
    ) -> Result<Option<Option<(usize, usize)>>, RegExpError> {
        let RegExpInput::Latin1(bytes) = input else {
            if let RegExpInput::Utf16(u16_bytes) = input
                && let Self::RequiredByte(req) = self
            {
                let len = u16_bytes.len() / 2;
                if start_index > len {
                    charge_fast_steps(steps_left, 1)?;
                    return Ok(Some(None));
                }
                let rem_units = len - start_index;
                let max_scan = (*steps_left).saturating_mul(32);
                let search_units = rem_units.min(max_scan);
                let slice = &u16_bytes[start_index * 2..(start_index + search_units) * 2];
                if let Some(off) = crate::simd::find_u16_le_bytes_simd(slice, *req as u16) {
                    charge_fast_steps(steps_left, ((off + 1) / 32).max(1))?;
                    return Ok(None);
                } else if search_units < rem_units {
                    *steps_left = 0;
                    return Err(RegExpError::BudgetExceeded);
                } else {
                    charge_fast_steps(steps_left, (rem_units / 32).max(1))?;
                    return Ok(Some(None));
                }
            }
            return Ok(None);
        };
        let len = bytes.len();
        if start_index > len {
            charge_fast_steps(steps_left, 1)?;
            return Ok(Some(None));
        }
        let sticky = (flags & FLAG_Y) != 0;
        match self {
            Self::None => Ok(None),
            Self::DelimitedSuffix { delimiter, latin1_mask, min_len } => {
                let tail = &bytes[start_index..];
                let cost = tail.len().div_ceil(32).max(1);
                if cost > *steps_left {
                    return Ok(None);
                }
                charge_fast_steps(steps_left, cost)?;
                let Some(first) = crate::simd::find_byte_simd(tail, *delimiter) else {
                    return Ok(Some(None));
                };
                // Search the final class run. If the delimiter belongs to the class
                // itself, the earliest qualifying delimiter wins.
                let mut candidate = None;
                for i in (first..tail.len()).rev() {
                    let b = tail[i];
                    if b == *delimiter && tail.len() - i > *min_len {
                        candidate = Some((start_index + i, len));
                    }
                    if (latin1_mask[usize::from(b / 64)] >> (b % 64)) & 1 == 0 {
                        break;
                    }
                }
                Ok(Some(candidate))
            }
            Self::AnchoredClassRun {
                ascii_mask,
                min_len,
                end_anchor,
                non_ascii_bail,
            } => {
                if start_index > 0 {
                    charge_fast_steps(steps_left, 1)?;
                    return Ok(Some(None));
                }
                let m0 = ascii_mask[0];
                let m1 = ascii_mask[1];
                let mut p = 0usize;
                let max_scan = (*steps_left).saturating_mul(32);
                while p < len {
                    if p > max_scan {
                        *steps_left = 0;
                        return Err(RegExpError::BudgetExceeded);
                    }
                    let b = bytes[p];
                    if b < 128 {
                        let m = if b < 64 { m0 } else { m1 };
                        if ((m >> (b & 63)) & 1) != 0 {
                            p += 1;
                        } else {
                            break;
                        }
                    } else if *non_ascii_bail {
                        charge_fast_steps(steps_left, (p / 32).max(1))?;
                        return Ok(None);
                    } else {
                        break;
                    }
                }
                charge_fast_steps(steps_left, (p / 32).max(1))?;
                if *end_anchor {
                    if p == len && p >= *min_len {
                        Ok(Some(Some((0, p))))
                    } else {
                        Ok(Some(None))
                    }
                } else if p >= *min_len {
                    Ok(Some(Some((0, p))))
                } else {
                    Ok(Some(None))
                }
            }
            Self::AsciiLiteralAlt {
                first_mask,
                branches,
                icase,
            } => {
                let m0 = first_mask[0];
                let m1 = first_mask[1];
                let ssb = if !sticky {
                    crate::regexp::SmallStartBytes::from_mask(*first_mask)
                } else {
                    crate::regexp::SmallStartBytes::default()
                };
                let max_pos = if sticky {
                    start_index.min(len)
                } else {
                    len
                };
                let max_scan = (*steps_left).saturating_mul(32);
                let mut pos = start_index;
                while pos < len && pos <= max_pos {
                    if ssb.count > 0 {
                        let Some(next) = ssb.find_in(bytes, pos, steps_left)? else {
                            return Ok(Some(None));
                        };
                        pos = next;
                    }
                    let scanned = pos - start_index;
                    if ssb.count == 0 && scanned > max_scan {
                        *steps_left = 0;
                        return Err(RegExpError::BudgetExceeded);
                    }
                    let b = bytes[pos];
                    if b < 128 && (((if b < 64 { m0 } else { m1 }) >> (b & 63)) & 1) != 0 {
                        let b_cmp = if *icase { b.to_ascii_lowercase() } else { b };
                        for br in branches.iter() {
                            let blen = br.bytes.len();
                            if br.bytes[0] != b_cmp || pos + blen > len {
                                continue;
                            }
                            if br.wb_start {
                                let prev_w = pos > 0 && is_word(bytes[pos - 1] as u16);
                                let cur_w = is_word(b as u16);
                                if prev_w == cur_w {
                                    continue;
                                }
                            }
                            let end = pos + blen;
                            if br.wb_end {
                                let last_w = is_word(bytes[end - 1] as u16);
                                let next_w = end < len && is_word(bytes[end] as u16);
                                if last_w == next_w {
                                    continue;
                                }
                            }
                            let tail_ok = if *icase {
                                bytes[pos + 1..end].eq_ignore_ascii_case(&br.bytes[1..])
                            } else {
                                bytes[pos + 1..end] == br.bytes[1..]
                            };
                            if tail_ok {
                                if ssb.count == 0 {
                                    charge_fast_steps(steps_left, (scanned / 32).max(1))?;
                                }
                                return Ok(Some(Some((pos, end))));
                            }
                        }
                    }
                    if sticky {
                        break;
                    }
                    pos += 1;
                }
                if ssb.count == 0 {
                    charge_fast_steps(steps_left, ((len - start_index) / 32).max(1))?;
                }
                Ok(Some(None))
            }
            Self::Literal {
                bytes: pat,
                anchored_start,
                anchored_end,
            } => {
                let plen = pat.len();
                if *anchored_start {
                    if start_index > 0 {
                        charge_fast_steps(steps_left, 1)?;
                        return Ok(Some(None));
                    }
                    if *anchored_end {
                        if len != plen {
                            charge_fast_steps(steps_left, 1)?;
                            return Ok(Some(None));
                        }
                        charge_fast_steps(steps_left, (plen / 32).max(1))?;
                        return Ok(Some((bytes == pat.as_ref()).then_some((0, plen))));
                    }
                    if len < plen {
                        charge_fast_steps(steps_left, 1)?;
                        return Ok(Some(None));
                    }
                    charge_fast_steps(steps_left, (plen / 32).max(1))?;
                    return Ok(Some(bytes.starts_with(pat).then_some((0, plen))));
                }
                if *anchored_end {
                    let Some(pos) = len.checked_sub(plen) else {
                        charge_fast_steps(steps_left, 1)?;
                        return Ok(Some(None));
                    };
                    if pos < start_index || (sticky && pos != start_index) {
                        charge_fast_steps(steps_left, 1)?;
                        return Ok(Some(None));
                    }
                    charge_fast_steps(steps_left, (plen / 32).max(1))?;
                    return Ok(Some((&bytes[pos..] == pat.as_ref()).then_some((pos, len))));
                }
                if sticky {
                    if start_index + plen > len {
                        charge_fast_steps(steps_left, 1)?;
                        return Ok(Some(None));
                    }
                    charge_fast_steps(steps_left, (plen / 32).max(1))?;
                    return Ok(Some(
                        (&bytes[start_index..start_index + plen] == pat.as_ref())
                            .then_some((start_index, start_index + plen)),
                    ));
                }
                if plen == 1 {
                    let needle = pat[0];
                    let rem = &bytes[start_index..];
                    let max_scan = (*steps_left).saturating_mul(32);
                    let search_len = rem.len().min(max_scan);
                    if let Some(off) = rem[..search_len].iter().position(|&b| b == needle) {
                        charge_fast_steps(steps_left, ((off + 1) / 32).max(1))?;
                        return Ok(Some(Some((start_index + off, start_index + off + 1))));
                    }
                    if search_len < rem.len() {
                        *steps_left = 0;
                        return Err(RegExpError::BudgetExceeded);
                    }
                    charge_fast_steps(steps_left, (rem.len() / 32).max(1))?;
                    return Ok(Some(None));
                }
                if start_index + plen > len {
                    charge_fast_steps(steps_left, 1)?;
                    return Ok(Some(None));
                }
                let first = pat[0];
                let mut pos = start_index;
                let limit = len - plen;
                let cmp_cost = (plen / 16).max(1);
                while pos <= limit {
                    let max_scan = (*steps_left).saturating_mul(32);
                    let window_end = (pos.saturating_add(max_scan)).min(limit);
                    let Some(rel) = bytes[pos..=window_end].iter().position(|&b| b == first) else {
                        if window_end < limit {
                            *steps_left = 0;
                            return Err(RegExpError::BudgetExceeded);
                        }
                        charge_fast_steps(steps_left, ((limit - pos + 1) / 32).max(1))?;
                        return Ok(Some(None));
                    };
                    let idx = pos + rel;
                    charge_fast_steps(steps_left, (rel / 32).saturating_add(cmp_cost))?;
                    if &bytes[idx..idx + plen] == pat.as_ref() {
                        return Ok(Some(Some((idx, idx + plen))));
                    }
                    pos = idx + 1;
                }
                Ok(Some(None))
            }
            Self::SingleClass {
                ascii_mask,
                non_ascii_bail,
            } => {
                if start_index >= len {
                    charge_fast_steps(steps_left, 1)?;
                    return Ok(Some(None));
                }
                if !sticky && !*non_ascii_bail {
                    let ssb = crate::regexp::SmallStartBytes::from_mask(*ascii_mask);
                    if ssb.count > 0 {
                        return Ok(Some(
                            ssb.find_in(bytes, start_index, steps_left)?
                                .map(|p| (p, p + 1)),
                        ));
                    }
                }
                let end_scan = if sticky { start_index + 1 } else { len };
                let max_scan = (*steps_left).saturating_mul(32);
                let lim = end_scan.min(start_index.saturating_add(max_scan));
                for (i, &b) in bytes[start_index..lim].iter().enumerate() {
                    if b < 128 {
                        if mask_has(ascii_mask, b) {
                            charge_fast_steps(steps_left, ((i + 1) / 32).max(1))?;
                            let p = start_index + i;
                            return Ok(Some(Some((p, p + 1))));
                        }
                    } else if *non_ascii_bail {
                        charge_fast_steps(steps_left, ((i + 1) / 32).max(1))?;
                        return Ok(None);
                    }
                }
                if lim < end_scan {
                    *steps_left = 0;
                    return Err(RegExpError::BudgetExceeded);
                }
                charge_fast_steps(steps_left, ((end_scan - start_index) / 32).max(1))?;
                Ok(Some(None))
            }
            Self::ClassRun {
                ascii_mask,
                non_ascii_bail,
            } => {
                if start_index >= len {
                    charge_fast_steps(steps_left, 1)?;
                    return Ok(Some(None));
                }
                let end_scan = if sticky { start_index + 1 } else { len };
                let max_scan = (*steps_left).saturating_mul(32);
                let mut p = start_index;
                while p < end_scan {
                    if p - start_index > max_scan {
                        *steps_left = 0;
                        return Err(RegExpError::BudgetExceeded);
                    }
                    let b = bytes[p];
                    if b < 128 {
                        if mask_has(ascii_mask, b) {
                            let s = p;
                            p += 1;
                            while p < len {
                                if p - start_index > max_scan {
                                    *steps_left = 0;
                                    return Err(RegExpError::BudgetExceeded);
                                }
                                let b2 = bytes[p];
                                if b2 < 128 {
                                    if mask_has(ascii_mask, b2) {
                                        p += 1;
                                    } else {
                                        break;
                                    }
                                } else if *non_ascii_bail {
                                    charge_fast_steps(steps_left, ((p - start_index) / 32).max(1))?;
                                    return Ok(None);
                                } else {
                                    break;
                                }
                            }
                            charge_fast_steps(steps_left, ((p - start_index) / 32).max(1))?;
                            return Ok(Some(Some((s, p))));
                        }
                    } else if *non_ascii_bail {
                        charge_fast_steps(steps_left, ((p - start_index) / 32).max(1))?;
                        return Ok(None);
                    }
                    p += 1;
                }
                charge_fast_steps(steps_left, ((p - start_index) / 32).max(1))?;
                Ok(Some(None))
            }
            Self::StickyAlt2Lit { a, b, .. } => {
                if !sticky {
                    return Ok(None);
                }
                charge_fast_steps(steps_left, 1)?;
                if start_index + a.len() <= len
                    && &bytes[start_index..start_index + a.len()] == a.as_ref()
                {
                    return Ok(Some(Some((start_index, start_index + a.len()))));
                }
                if start_index + b.len() <= len
                    && &bytes[start_index..start_index + b.len()] == b.as_ref()
                {
                    return Ok(Some(Some((start_index, start_index + b.len()))));
                }
                Ok(Some(None))
            }
            Self::AnchoredLiteralSet {
                min_len,
                max_len,
                len_mask,
                first_mask,
                lits,
            } => {
                charge_fast_steps(steps_left, 1)?;
                if start_index != 0 || len < *min_len || len > *max_len {
                    return Ok(Some(None));
                }
                if len < 64 && ((*len_mask >> len) & 1) == 0 {
                    return Ok(Some(None));
                }
                let b0 = bytes[0];
                if b0 >= 128 || !mask_has(first_mask, b0) {
                    return Ok(Some(None));
                }
                let found = lits
                    .binary_search_by(|cand| (cand.len(), cand.as_ref()).cmp(&(len, bytes)))
                    .is_ok();
                Ok(Some(found.then_some((0, len))))
            }
            Self::RequiredByte(req) => {
                let rem = &bytes[start_index..];
                let max_scan = (*steps_left).saturating_mul(32);
                let search_len = rem.len().min(max_scan);
                if let Some(off) = crate::simd::find_byte_simd(&rem[..search_len], *req) {
                    charge_fast_steps(steps_left, ((off + 1) / 32).max(1))?;
                    Ok(None)
                } else if search_len < rem.len() {
                    *steps_left = 0;
                    Err(RegExpError::BudgetExceeded)
                } else {
                    charge_fast_steps(steps_left, (rem.len() / 32).max(1))?;
                    Ok(Some(None))
                }
            }
            Self::FirstByteMask {
                ascii_mask,
                non_ascii_bail,
            } => {
                if sticky {
                    if start_index >= len {
                        charge_fast_steps(steps_left, 1)?;
                        return Ok(Some(None));
                    }
                    let b = bytes[start_index];
                    if b < 128 && !mask_has(ascii_mask, b) {
                        charge_fast_steps(steps_left, 1)?;
                        return Ok(Some(None));
                    }
                    return Ok(None);
                }
                if !*non_ascii_bail {
                    let ssb = crate::regexp::SmallStartBytes::from_mask(*ascii_mask);
                    if ssb.count > 0 {
                        return if ssb.find_in(bytes, start_index, steps_left)?.is_some() {
                            Ok(None)
                        } else {
                            Ok(Some(None))
                        };
                    }
                }
                let rem = &bytes[start_index..];
                let max_scan = (*steps_left).saturating_mul(32);
                let lim = rem.len().min(max_scan);
                for (i, &b) in rem[..lim].iter().enumerate() {
                    if b < 128 {
                        if mask_has(ascii_mask, b) {
                            charge_fast_steps(steps_left, ((i + 1) / 32).max(1))?;
                            return Ok(None);
                        }
                    } else if *non_ascii_bail {
                        charge_fast_steps(steps_left, ((i + 1) / 32).max(1))?;
                        return Ok(None);
                    }
                }
                if lim < rem.len() {
                    *steps_left = 0;
                    return Err(RegExpError::BudgetExceeded);
                }
                charge_fast_steps(steps_left, (rem.len() / 32).max(1))?;
                Ok(Some(None))
            }
        }
    }
}

#[path = "regexp_fast_analyze.rs"]
mod analyze;
pub(crate) use analyze::{
    analyze_fast_matcher, build_regexp_fast_entry, extract_required_literal,
    extract_small_start_bytes,
};

#[cfg(not(feature = "jit"))]
impl CompiledRegExp {
    // @ref LLP 0003#2 — all paths consume a byte or a maximal nonempty run.
    // A successful arm cannot fail later, so its alternatives are never read.
    pub(crate) fn ordered_runs(
        &self,
        bytes: &[u8],
        budget: usize,
    ) -> Option<(Result<FlatMatches, RegExpError>, usize)> {
        use crate::regexp::{FLAG_S, is_line_term};
        use Op::*;
        if self.num_captures != 1
            || self.flags & (FLAG_I | FLAG_Y) != 0
            || self.anchored_start
            || self.multiline_anchored_start
            || !self.literal_prefix.is_empty()
            || self.required_literal.is_some()
            || self.small_start_bytes.count != 0
        {
            return None;
        }
        let [Save(0), body @ .., Save(1), Match] = self.ops.as_slice() else {
            return None;
        };
        let count = body.len() / 3 + 1;
        if !(2..=16).contains(&count) || body.len() % 3 != 1 {
            return None;
        }
        // One bit per arm. After choosing by priority, a greedy arm keeps
        // consuming any byte with its bit set, including overlapping classes.
        let mut accepts = [0u16; 256];
        let mut runs = 0u16;
        let unicode = self.flags & FLAG_U != 0;
        for i in 0..count {
            let arm = if i + 1 == count {
                &body[3 * i]
            } else {
                let [Split(a, b), op, Jump(end)] = &body[3 * i..3 * i + 3] else {
                    return None;
                };
                if *a != 2 + 3 * i || *b != 4 + 3 * i || *end != body.len() + 1 {
                    return None;
                }
                op
            };
            if let Class(id) | GreedyClass(id, 1) | PossessiveClass(id, 1) = *arm {
                let class = &self.classes[id as usize];
                if !class.unicode_props.is_empty() || class.ranges.len() > 32 {
                    return None;
                }
            }
            let bit = 1u16 << i;
            if matches!(
                arm,
                GreedyClass(_, 1)
                    | PossessiveClass(_, 1)
                    | GreedyWord(_, 1)
                    | GreedySpace(_, 1)
                    | GreedyDigit(_, 1)
                    | GreedyDot(1)
            ) {
                runs |= bit;
            }
            for (unit, mask) in accepts.iter_mut().enumerate() {
                let u = unit as u16;
                if match *arm {
                    Class(id) | GreedyClass(id, 1) | PossessiveClass(id, 1) => {
                        self.classes[id as usize].matches_mode(u, false, unicode)
                    }
                    Word(neg) | GreedyWord(neg, 1) => is_word(u) != neg,
                    Space(neg) | GreedySpace(neg, 1) => is_space(u) != neg,
                    Digit(neg) | GreedyDigit(neg, 1) => is_digit(u) != neg,
                    Dot | GreedyDot(1) => self.flags & FLAG_S != 0 || !is_line_term(u),
                    Lit(lit) => u == lit,
                    _ => return None,
                } {
                    *mask |= bit;
                }
            }
        }
        // Only unfiltered failures visit the bytecode. A filtered byte can
        // still extend an earlier greedy run, so keep this table separate.
        let fbm = self.fast_matcher.latin1_first_byte_mask();
        let mut ignored = [false; 256];
        for (b, skip) in ignored.iter_mut().enumerate() {
            *skip = if let Some((mask, bail)) = fbm {
                if b < 128 {
                    mask[b >> 6] & (1u64 << (b & 63)) == 0
                } else {
                    !bail
                }
            } else {
                self.has_first_ascii_mask && b < 128 && !self.first_ascii_allows(b as u8)
            };
        }

        let mut i = 0;
        let mut caps = Vec::new();
        let mut left = budget;
        while i < bytes.len() {
            let b = bytes[i] as usize;
            if ignored[b] {
                i += 1;
                continue;
            }
            let bits = accepts[b];
            let cost = if bits == 0 {
                i += 1;
                // Initial save, all atoms and all but the last split.
                2 * count
            } else {
                let arm = bits.trailing_zeros() as usize;
                let bit = 1 << arm;
                let start = i;
                i += 1;
                let scanning = runs & bit != 0;
                if scanning {
                    while i < bytes.len() && accepts[bytes[i] as usize] & bit != 0 {
                        i += 1;
                    }
                }
                caps.extend([start, i]);
                // Search, two saves, one atom, Match. Previous failures
                // add a split and atom each. A nonfinal winner adds a
                // split and jump. A greedy scan pays per consumed unit.
                5 + 2 * arm
                    + 2 * usize::from(arm + 1 < count)
                    + if scanning { i - start } else { 0 }
            };
            let Some(next) = left.checked_sub(cost) else {
                return Some((Err(RegExpError::BudgetExceeded), budget));
            };
            left = next;
        }
        // Include the last unsuccessful search, even after a trailing hit.
        let last = 1 + if self.has_first_ascii_mask || fbm.is_some() {
            0
        } else {
            2 * count
        };
        let Some(next) = left.checked_sub(last) else {
            return Some((Err(RegExpError::BudgetExceeded), budget));
        };
        Some((
            Ok(FlatMatches {
                num_captures: 1,
                caps,
            }),
            budget - next,
        ))
    }
}
