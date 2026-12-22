//! Fast-path prefilters, scan-run loops, and entry points for `CompiledRegExp` (split from `regexp_exec.rs`).

use crate::regexp::{
    CaptureSlots, CompiledRegExp, FLAG_I, FLAG_U, FLAG_Y, MAX_BACKTRACK_STEPS, Op, RegExpError,
    RegExpInput, RegExpMatch, is_digit, is_line_term, is_space, is_word, units_eq,
};
use crate::regexp_exec::{ExecScratch, FlatMatches, UNSET, charge_steps};
use std::sync::{Arc, Weak};

#[cfg(not(feature = "jit"))]
#[path = "regexp_short.rs"]
mod short;

#[cfg(feature = "jit")]
type MatchTag = u8;
#[cfg(not(feature = "jit"))]
type MatchTag = u16;

// @ref LLP 0003#2 — cache only positions and cost. The caller still
// handles lastIndex, charges the matcher and builds fresh JS objects.
#[derive(Default)]
pub(crate) struct ShortMatches {
    probes: u8,
    entries: Vec<ShortEntry>,
}

#[derive(Default)]
struct ShortEntry {
    program: Weak<CompiledRegExp>,
    text: [[u8; 32]; SHORT_LIMIT / 32],
    captures: [[u8; 2]; 12],
    steps: u32,
    length: u8,
    count: u8,
    start: u8,
    end: u8,
    mode: MatchTag,
    #[cfg(not(feature = "jit"))]
    life: u8,
}

const MISSING: u8 = u8::MAX;
#[cfg(feature = "jit")]
const SHORT_SLOTS: usize = 128;
#[cfg(not(feature = "jit"))]
const SHORT_SLOTS: usize = 88;
const SHORT_LIMIT: usize = if cfg!(feature = "jit") { 32 } else { 64 };
const _: () = assert!(MAX_BACKTRACK_STEPS <= u32::MAX as usize && SHORT_LIMIT < MISSING as usize);
// Keep the lazy entry array inside its former footprint of 128 entries
// with 32-byte keys. The longer keys still use one byte per code unit.
#[cfg(not(feature = "jit"))]
const _: () = assert!(SHORT_SLOTS * size_of::<ShortEntry>() <= 128 * (size_of::<ShortEntry>() - 32));

impl ShortMatches {
    fn slot(&mut self, program: &Arc<CompiledRegExp>, text: &[u8], mode: MatchTag) -> Option<(usize, bool)> {
        if self.entries.is_empty() {
            // Small jobs need no table. Allocation failure is an ordinary miss.
            if self.probes < 32 {
                self.probes += 1;
                return None;
            }
            self.entries.try_reserve_exact(SHORT_SLOTS).ok()?;
            self.entries.resize_with(SHORT_SLOTS, ShortEntry::default);
        }
        let ptr = Arc::as_ptr(program);
        let mut hash = (ptr as usize >> 4) as u32;
        if let (Some(head), Some(tail)) = (text.first_chunk(), text.last_chunk()) {
            hash ^= u32::from_le_bytes(*head) ^ u32::from_le_bytes(*tail).rotate_left(13);
        } else {
            for &b in text {
                hash = hash.wrapping_mul(31) ^ u32::from(b);
            }
        }
        #[cfg(not(feature = "jit"))]
        {
            Some(self.select(ptr, text, mode, hash))
        }
        #[cfg(feature = "jit")]
        {
            let mixed = (hash ^ text.len() as u32).wrapping_mul(0x9e37_79b9);
            let i = ((mixed as u64 * SHORT_SLOTS as u64) >> 32) as usize;
            let e = &self.entries[i];
            // The weak reference prevents address reuse. Check the complete
            // key even when two subjects selected the same slot.
            let hit = e.program.as_ptr() == ptr && e.mode == mode && e.length as usize == text.len()
                && &e.text.as_flattened()[..text.len()] == text;
            Some((i, hit))
        }
    }
}

impl ShortEntry {
    fn record(
        &mut self, program: &Arc<CompiledRegExp>, text: &[u8], mode: MatchTag, cost: usize, end: Option<usize>,
    ) {
        if self.program.as_ptr() != Arc::as_ptr(program) {
            self.program = Arc::downgrade(program);
        }
        self.text.as_flattened_mut()[..text.len()].copy_from_slice(text);
        self.length = text.len() as u8;
        self.mode = mode;
        #[cfg(not(feature = "jit"))]
        {
            // Retain expensive results longer, independently of the step count replay.
            self.life = 1 + (cost.min(192) / 24) as u8;
        }
        self.steps = cost as u32;
        self.end = end.map_or(MISSING, |e| e as u8);
    }

    fn result(&self) -> Option<RegExpMatch> {
        (self.end != MISSING).then(|| RegExpMatch {
            start: self.start as usize,
            end: self.end as usize,
            captures: CaptureSlots::from_iter_exact(self.captures[..self.count as usize].iter()
                .map(|&[s, e]| (s != MISSING).then_some((s as usize, e as usize)))),
        })
    }
}

impl CompiledRegExp {
    // @ref LLP 0003#2 — compare the entire key. Cached positions refer
    // to the original input. Only the key may be normalized.
    #[cfg(feature = "jit")]
    #[inline]
    fn short_key<'a>(
        &self, input: RegExpInput<'a>, start: usize, mode: u8, _key: &'a mut [u8; SHORT_LIMIT],
    ) -> Option<(&'a [u8], u8)> {
        let RegExpInput::Latin1(bytes) = input else { return None };
        if start != 0 || mode == 0 || bytes.len() > SHORT_LIMIT {
            return None;
        }
        Some((bytes, mode))
    }

    // Only the two exact step ceilings qualify.
    // All offsets fit in one byte, including the end of an empty match.
    pub(crate) fn short_exec(
        self: &Arc<Self>, input: RegExpInput<'_>, start: usize, budget: usize, scratch: &mut ExecScratch,
    ) -> (Result<Option<RegExpMatch>, RegExpError>, usize) {
        let mode = match budget {
            MAX_BACKTRACK_STEPS => 1,
            crate::regexp_es2024::TRIAL_STEPS => 2,
            _ => 0,
        };
        let mut key = [0; SHORT_LIMIT];
        if let Some((text, mode)) = self.short_key(input, start, mode, &mut key)
            && let Some((i, hit)) = scratch.short.slot(self, text, mode)
        {
            if hit {
                let e = &scratch.short.entries[i];
                return (Ok(e.result()), e.steps as usize);
            }
            let (result, cost) = self.exec_at_budgeted_with_scratch(input, start, budget, scratch);
            let e = &mut scratch.short.entries[i];
            if let Ok(opt) = &result
                && opt.as_ref().is_none_or(|m| m.captures.len() <= e.captures.len())
            {
                e.record(self, text, mode, cost, opt.as_ref().map(|m| m.end));
                if let Some(m) = opt {
                    e.start = m.start as u8;
                    e.count = m.captures.len() as u8;
                    for (pair, cap) in e.captures.iter_mut().zip(m.captures.iter()) {
                        *pair = cap.map_or([MISSING, 0], |(s, e)| [s as u8, e as u8]);
                    }
                }
            }
            return (result, cost);
        }
        self.exec_at_budgeted_with_scratch(input, start, budget, scratch)
    }

    pub(crate) fn short_test(
        self: &Arc<Self>, input: RegExpInput<'_>, start: usize, budget: usize, scratch: &mut ExecScratch,
    ) -> (Result<Option<usize>, RegExpError>, usize) {
        // @ref LLP 0003#2 — test and exec each have two distinct budgets.
        let mode = match budget {
            MAX_BACKTRACK_STEPS => 3,
            crate::regexp_es2024::TRIAL_STEPS => 4,
            _ => 0,
        };
        let mut key = [0; SHORT_LIMIT];
        if let Some((text, mode)) = self.short_key(input, start, mode, &mut key)
            && let Some((i, hit)) = scratch.short.slot(self, text, mode)
        {
            if hit {
                let e = &scratch.short.entries[i];
                return (Ok((e.end != MISSING).then_some(e.end as usize)), e.steps as usize);
            }
            let (result, cost) = self.test_at_budgeted_with_scratch(input, start, budget, scratch);
            if let Ok(end) = result {
                scratch.short.entries[i].record(self, text, mode, cost, end);
            }
            return (result, cost);
        }
        self.test_at_budgeted_with_scratch(input, start, budget, scratch)
    }
}

#[inline(always)]
pub(crate) fn read_u16_le(bytes: &[u8], unit_idx: usize) -> u16 {
    let off = unit_idx * 2;
    u16::from_le_bytes([bytes[off], bytes[off + 1]])
}

#[inline]
pub(crate) fn find_line_term_latin1(bytes: &[u8], start: usize) -> Option<usize> {
    crate::simd::find_byte2_simd(&bytes[start..], b'\n', b'\r').map(|rel| start + rel)
}

#[inline]
pub(crate) fn find_line_term_utf16(bytes: &[u8], start_unit: usize, len_units: usize) -> Option<usize> {
    crate::simd::find_u16_line_term_le_bytes_simd(&bytes[start_unit * 2..len_units * 2])
        .map(|rel| start_unit + rel)
}

#[inline]
fn find_ascii_unit_utf16(bytes: &[u8], start_unit: usize, len_units: usize, needle: u8) -> Option<usize> {
    crate::simd::find_u16_le_bytes_simd(&bytes[start_unit * 2..len_units * 2], needle as u16)
        .map(|rel| start_unit + rel)
}

#[inline]
pub(crate) fn utf16_matches_ascii(bytes: &[u8], unit_pos: usize, ascii: &[u8]) -> bool {
    for (k, &b) in ascii.iter().enumerate() {
        if read_u16_le(bytes, unit_pos + k) != b as u16 {
            return false;
        }
    }
    true
}

impl CompiledRegExp {
    /// Execute this RegExp starting at code-unit offset `start_index` with the default step cap.
    /// When `sticky` (`/y` flag) is true, matches ONLY at `start_index`.
    pub fn exec_at(
        &self,
        input: RegExpInput<'_>,
        start_index: usize,
    ) -> Result<Option<RegExpMatch>, RegExpError> {
        self.exec_at_budgeted(input, start_index, MAX_BACKTRACK_STEPS).0
    }

    /// Fast path for trivial 1-atom non-Unicode regexes (`/\w/`, `/\s/`, `/\d/`, `/[^...]/`),
    /// strictly bounded by `steps_left` (1 step per 16 scanned code units, min 1).
    #[inline]
    fn try_fast_single_atom(
        &self,
        input: RegExpInput<'_>,
        start_index: usize,
        steps_left: &mut usize,
    ) -> Result<Option<Option<(usize, usize)>>, RegExpError> {
        if self.ops.len() != 4 || self.num_captures != 1 {
            return Ok(None);
        }
        if (self.flags & FLAG_U) != 0
            && (!matches!(input, RegExpInput::Latin1(_)) || (self.flags & FLAG_I) != 0)
        {
            return Ok(None);
        }
        if !matches!(
            (&self.ops[0], &self.ops[2], &self.ops[3]),
            (Op::Save(0), Op::Save(1), Op::Match)
        ) || !matches!(
            &self.ops[1],
            Op::Word(_) | Op::Space(_) | Op::Digit(_) | Op::Class(_) | Op::Lit(_)
        ) {
            return Ok(None);
        }
        if *steps_left == 0 {
            return Err(RegExpError::BudgetExceeded);
        }
        let len = input.len();
        if start_index >= len {
            *steps_left -= 1;
            return Ok(Some(None));
        }
        let sticky = (self.flags & FLAG_Y) != 0;
        let icase = (self.flags & FLAG_I) != 0;
        let unicode = (self.flags & FLAG_U) != 0;
        let end_scan = if sticky { start_index + 1 } else { len };
        let scan_limit = end_scan.min(start_index.saturating_add((*steps_left).saturating_mul(16)));
        fn scan_single_atom(
            input: RegExpInput<'_>,
            start: usize,
            limit: usize,
            mut pred: impl FnMut(u16) -> bool,
        ) -> Option<usize> {
            match input {
                RegExpInput::Latin1(b) => {
                    for (i, &ch) in b[start..limit].iter().enumerate() {
                        if pred(ch as u16) {
                            return Some(start + i);
                        }
                    }
                }
                RegExpInput::Utf16(b) => {
                    for p in start..limit {
                        if pred(read_u16_le(b, p)) {
                            return Some(p);
                        }
                    }
                }
            }
            None
        }
        let found = match &self.ops[1] {
            Op::Word(neg) => scan_single_atom(input, start_index, scan_limit, |u| {
                crate::regexp_canon::is_word_cp_mode(u as u32, icase, unicode) != *neg
            }),
            Op::Space(neg) => scan_single_atom(input, start_index, scan_limit, |u| is_space(u) != *neg),
            Op::Digit(neg) => scan_single_atom(input, start_index, scan_limit, |u| is_digit(u) != *neg),
            Op::Class(cid) => {
                let cls = &self.classes[*cid as usize];
                scan_single_atom(input, start_index, scan_limit, |u| {
                    cls.matches_mode(u, icase, unicode)
                })
            }
            Op::Lit(lit) => {
                scan_single_atom(input, start_index, scan_limit, |u| units_eq(u, *lit, icase, unicode))
            }
            _ => unreachable!(),
        };
        if let Some(p) = found {
            let scanned = (p - start_index) + 1;
            charge_steps(steps_left, (scanned / 16).max(1))?;
            return Ok(Some(Some((p, p + 1))));
        }
        let scanned = scan_limit - start_index;
        charge_steps(steps_left, scanned.div_ceil(16).max(1))?;
        if scan_limit < end_scan {
            *steps_left = 0;
            return Err(RegExpError::BudgetExceeded);
        }
        Ok(Some(None))
    }

    #[inline]
    fn try_fast_prefix_budgeted(
        &self,
        input: RegExpInput<'_>,
        start_index: usize,
        steps_left: &mut usize,
    ) -> Result<Option<Option<(usize, usize)>>, RegExpError> {
        if *steps_left > 0
            && let Some(fast) = self
                .fast_matcher
                .try_exec(input, start_index, self.flags, steps_left)?
        {
            return Ok(Some(fast));
        }
        if *steps_left > 0
            && let (RegExpInput::Utf16(u16_bytes), Some(req)) = (input, self.required_ascii_byte)
            && !matches!(self.fast_matcher, crate::regexp_fast::FastMatcher::RequiredByte(_))
        {
            let len = u16_bytes.len() / 2;
            if start_index > len {
                charge_steps(steps_left, 1)?;
                return Ok(Some(None));
            }
            let rem_units = len - start_index;
            let max_scan = (*steps_left).saturating_mul(32);
            let search_units = rem_units.min(max_scan);
            let slice = &u16_bytes[start_index * 2..(start_index + search_units) * 2];
            if let Some(off) = crate::simd::find_u16_le_bytes_simd(slice, req as u16) {
                charge_steps(steps_left, ((off + 1) / 32).max(1))?;
            } else if search_units < rem_units {
                *steps_left = 0;
                return Err(RegExpError::BudgetExceeded);
            } else {
                charge_steps(steps_left, (rem_units / 32).max(1))?;
                return Ok(Some(None));
            }
        }
        if let Some(fast) = self.try_fast_single_atom(input, start_index, steps_left)? {
            return Ok(Some(fast));
        }
        if self.has_first_ascii_mask && ((self.flags & FLAG_Y) != 0 || self.anchored_start) {
            if (self.anchored_start && start_index > 0) || start_index >= input.len() {
                return Ok(Some(None));
            }
            let u = input.unit(start_index);
            if u < 128 && !self.first_ascii_allows(u as u8) {
                return Ok(Some(None));
            }
        }
        Ok(None)
    }

    /// Execute this RegExp with an explicit deterministic `step_budget`, returning both the
    /// match result and the exact number of steps consumed (even on early stop or error).
    pub fn exec_at_budgeted(
        &self,
        input: RegExpInput<'_>,
        start_index: usize,
        step_budget: usize,
    ) -> (Result<Option<RegExpMatch>, RegExpError>, usize) {
        let mut scratch = ExecScratch::new(self.num_captures * 2, self.num_progress_slots);
        self.exec_at_budgeted_with_scratch(input, start_index, step_budget, &mut scratch)
    }

    pub(crate) fn exec_at_budgeted_with_scratch(
        &self,
        input: RegExpInput<'_>,
        start_index: usize,
        step_budget: usize,
        scratch: &mut ExecScratch,
    ) -> (Result<Option<RegExpMatch>, RegExpError>, usize) {
        let start_index = input.align_start(start_index, self.flags & crate::regexp::FLAG_U != 0);
        let mut steps_left = step_budget;
        match self.try_fast_prefix_budgeted(input, start_index, &mut steps_left) {
            Ok(Some(fast)) => {
                let cap1 = self.fast_matcher.is_cap1_whole_match();
                let captures = CaptureSlots::from_single(fast, cap1);
                return (
                    Ok(fast.map(|(start, end)| RegExpMatch { start, end, captures })),
                    step_budget.saturating_sub(steps_left).max(1),
                );
            }
            Err(e) => return (Err(e), step_budget.saturating_sub(steps_left)),
            Ok(None) => {}
        }
        if let Some(r) = crate::regexp_dfa::try_dfa_exec_latin1(self, input, start_index, step_budget) { return r; }
        scratch.prepare(self.num_captures * 2, self.num_progress_slots);
        let res = match self.exec_next_into(input, start_index, scratch, &mut steps_left) {
            Ok(true) => {
                let start = scratch.caps[0];
                let end = scratch.caps[1];
                let captures = CaptureSlots::from_iter_exact((0..self.num_captures).map(|i| {
                    let (s, e) = (scratch.caps[i * 2], scratch.caps[i * 2 + 1]);
                    if s != UNSET && e != UNSET { Some((s, e)) } else { None }
                }));
                Ok(Some(RegExpMatch { start, end, captures }))
            }
            Ok(false) => Ok(None),
            Err(e) => Err(e),
        };
        (res, step_budget.saturating_sub(steps_left))
    }

    /// Zero-allocation test returning `Some(match_end)` on match (for `RegExp.prototype.test`).
    pub(crate) fn test_at_budgeted_with_scratch(
        &self,
        input: RegExpInput<'_>,
        start_index: usize,
        step_budget: usize,
        scratch: &mut ExecScratch,
    ) -> (Result<Option<usize>, RegExpError>, usize) {
        self.end_at_budgeted_with_scratch(input, start_index, step_budget, scratch, false)
    }

    // @ref LLP 0003#2 — discarded exec results still need the exact DFA span and charge.
    pub(crate) fn end_at_budgeted_with_scratch(
        &self,
        input: RegExpInput<'_>,
        start_index: usize,
        step_budget: usize,
        scratch: &mut ExecScratch,
        exact: bool,
    ) -> (Result<Option<usize>, RegExpError>, usize) {
        let start_index = input.align_start(start_index, self.flags & crate::regexp::FLAG_U != 0);
        let mut steps_left = step_budget;
        match self.try_fast_prefix_budgeted(input, start_index, &mut steps_left) {
            Ok(Some(fast)) => {
                return (
                    Ok(fast.map(|(_, end)| end)),
                    step_budget.saturating_sub(steps_left).max(1),
                );
            }
            Err(e) => return (Err(e), step_budget.saturating_sub(steps_left)),
            Ok(None) => {}
        }
        if let Some(r) = crate::regexp_dfa::try_dfa_test_latin1(self, input, start_index, step_budget, exact) { return r; }
        scratch.prepare(self.num_captures * 2, self.num_progress_slots);
        let res = match self.exec_next_into(input, start_index, scratch, &mut steps_left) {
            Ok(true) => Ok(Some(scratch.caps[1])),
            Ok(false) => Ok(None),
            Err(e) => Err(e),
        };
        (res, step_budget.saturating_sub(steps_left))
    }

    /// Find all matches (or just the first if `!global`) into a flat capture buffer,
    /// reusing a single `ExecScratch` with zero per-match heap allocations!
    pub fn exec_all_flat(
        &self,
        input: RegExpInput<'_>,
        global: bool,
    ) -> Result<FlatMatches, RegExpError> {
        self.exec_all_flat_budgeted(input, global, MAX_BACKTRACK_STEPS).0
    }

    /// Find all matches under a single shared `step_budget` across the entire scan,
    /// returning `(result, steps_spent)` even when matching stops early.
    pub fn exec_all_flat_budgeted(
        &self,
        input: RegExpInput<'_>,
        global: bool,
        step_budget: usize,
    ) -> (Result<FlatMatches, RegExpError>, usize) {
        let mut scratch = ExecScratch::new(self.num_captures * 2, self.num_progress_slots);
        self.exec_all_flat_budgeted_with_scratch(input, global, step_budget, &mut scratch)
    }

    pub(crate) fn exec_all_flat_budgeted_with_scratch(
        &self,
        input: RegExpInput<'_>,
        global: bool,
        step_budget: usize,
        scratch: &mut ExecScratch,
    ) -> (Result<FlatMatches, RegExpError>, usize) {
        let fast_cost = input.len().max(1);
        if step_budget >= fast_cost {
            if let Some(fm) = self.fast_matcher.try_exec_all_latin1(input, global, self.flags, self.num_captures) {
                return (Ok(fm), fast_cost);
            }
            if (self.flags & FLAG_Y) == 0
                && let (RegExpInput::Utf16(u16_bytes), Some(req)) = (input, self.required_ascii_byte)
                && crate::simd::find_u16_le_bytes_simd(u16_bytes, req as u16).is_none()
            {
                return (
                    Ok(FlatMatches {
                        num_captures: self.num_captures,
                        caps: Vec::new(),
                    }),
                    fast_cost,
                );
            }
        }
        if let Some(r) = crate::regexp_dfa::try_dfa_exec_all_latin1(self, input, global, step_budget) { return r; }
        #[cfg(not(feature = "jit"))]
        if let RegExpInput::Latin1(bytes) = input
            && global
            && bytes.len() >= 512
            && step_budget >= bytes.len()
            && let Some(result) = self.ordered_runs(bytes, step_budget)
        {
            return result;
        }
        if let RegExpInput::Latin1(bytes) = input
            && global
            && self.flags & FLAG_Y == 0
            && let Some(result) = self.collect_words(bytes, step_budget)
        {
            return result;
        }
        let len = input.len();
        let unicode = (self.flags & FLAG_U) != 0;
        let stride = self.num_captures * 2;
        scratch.prepare(stride, self.num_progress_slots);
        let mut out_caps = Vec::with_capacity(if global { stride * 8 } else { stride });
        let mut pos = 0usize;
        let mut steps_left = step_budget;

        while pos <= len {
            match self.exec_next_into(input, pos, scratch, &mut steps_left) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => return (Err(e), step_budget.saturating_sub(steps_left)),
            }
            let m_start = scratch.caps[0];
            let m_end = scratch.caps[1];
            out_caps.extend_from_slice(&scratch.caps);
            if !global {
                break;
            }
            if m_start == m_end {
                pos = input.advance_index(m_end, unicode);
            } else {
                pos = m_end;
            }
        }
        (
            Ok(FlatMatches {
                num_captures: self.num_captures,
                caps: out_caps,
            }),
            step_budget.saturating_sub(steps_left),
        )
    }

    // @ref LLP 0003#2 — a maximal word run starting at the first word byte
    // satisfies either boundary assertion. No shorter match is ever tried.
    fn collect_words(
        &self,
        bytes: &[u8],
        budget: usize,
    ) -> Option<(Result<FlatMatches, RegExpError>, usize)> {
        use Op::*;
        let [Save(0), body @ .., Save(1), Match] = self.ops.as_slice() else {
            return None;
        };
        // Require the same exact word mask as exec_next_into. Separators
        // advance the search there without visiting any instructions.
        if !matches!(
            body,
            [WordBoundary(false), GreedyWord(false, 1)]
                | [GreedyWord(false, 1), WordBoundary(false)]
                | [WordBoundary(false), GreedyWord(false, 1), WordBoundary(false)]
        ) || !matches!(self.fast_matcher.latin1_first_byte_mask(), Some((_, false)))
            || budget < bytes.len()
        {
            return None;
        }
        static SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *SKIP.get_or_init(|| std::env::var_os("IBEX_JIT_NO_WORD_SCAN").is_some()) {
            return None;
        }
        let mut caps = Vec::new();
        let mut i = 0;
        let mut left = budget.checked_sub(1)?; // final unsuccessful search
        while i < bytes.len() {
            if !is_word(u16::from(bytes[i])) {
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while i < bytes.len() && is_word(u16::from(bytes[i])) {
                i += 1;
            }
            if charge_steps(&mut left, 1 + self.ops.len() + (i - start)).is_err() {
                return Some((Err(RegExpError::BudgetExceeded), budget));
            }
            caps.extend([start, i]);
        }
        Some((Ok(FlatMatches { num_captures: 1, caps }), budget - left))
    }

    /// Search for the next match at or after `start_index`, writing captures into `scratch.caps`.
    fn exec_next_into(
        &self,
        input: RegExpInput<'_>,
        start_index: usize,
        scratch: &mut ExecScratch,
        steps_left: &mut usize,
    ) -> Result<bool, RegExpError> {
        if *steps_left == 0 {
            return Err(RegExpError::BudgetExceeded);
        }
        *steps_left -= 1;
        let len = input.len();
        if start_index > len {
            return Ok(false);
        }
        let unicode = (self.flags & FLAG_U) != 0;
        let sticky = (self.flags & FLAG_Y) != 0;
        let max_start = if sticky || self.anchored_start {
            if self.anchored_start && start_index > 0 {
                return Ok(false);
            }
            start_index
        } else {
            len
        };

        let mut pos = start_index;

        // Fast multiline `^` line-start scanner on BOTH Latin-1 and UTF-16 inputs!
        if !sticky && self.multiline_anchored_start {
            let plen = self.literal_prefix.len();
            match input {
                RegExpInput::Latin1(bytes) => {
                    if pos > 0 && bytes[pos - 1] != b'\n' && bytes[pos - 1] != b'\r' {
                        if let Some(lt) = find_line_term_latin1(bytes, pos) {
                            pos = lt + 1;
                        } else {
                            return Ok(false);
                        }
                    }
                    while pos <= len {
                        if *steps_left == 0 {
                            return Err(RegExpError::BudgetExceeded);
                        }
                        *steps_left -= 1;
                        let prefix_ok = plen == 0
                            || (pos + plen <= len && bytes[pos..pos + plen] == self.literal_prefix[..]);
                        if prefix_ok && self.try_at(input, pos, scratch, steps_left)? {
                            return Ok(true);
                        }
                        if pos >= len {
                            break;
                        }
                        if let Some(lt) = find_line_term_latin1(bytes, pos) {
                            pos = lt + 1;
                        } else {
                            break;
                        }
                    }
                    return Ok(false);
                }
                RegExpInput::Utf16(bytes) => {
                    if pos > 0 && !is_line_term(read_u16_le(bytes, pos - 1)) {
                        if let Some(lt) = find_line_term_utf16(bytes, pos, len) {
                            pos = lt + 1;
                        } else {
                            return Ok(false);
                        }
                    }
                    while pos <= len {
                        if *steps_left == 0 {
                            return Err(RegExpError::BudgetExceeded);
                        }
                        *steps_left -= 1;
                        let prefix_ok = plen == 0
                            || (pos + plen <= len && utf16_matches_ascii(bytes, pos, &self.literal_prefix));
                        if prefix_ok && self.try_at(input, pos, scratch, steps_left)? {
                            return Ok(true);
                        }
                        if pos >= len {
                            break;
                        }
                        if let Some(lt) = find_line_term_utf16(bytes, pos, len) {
                            pos = lt + 1;
                        } else {
                            break;
                        }
                    }
                    return Ok(false);
                }
            }
        }

        // Fast literal-prefix scanner on BOTH Latin-1 and UTF-16 inputs!
        if !sticky && !self.anchored_start && !self.literal_prefix.is_empty() {
            let first = self.literal_prefix[0];
            let plen = self.literal_prefix.len();
            match input {
                RegExpInput::Latin1(bytes) => {
                    while pos + plen <= len {
                        if *steps_left == 0 {
                            return Err(RegExpError::BudgetExceeded);
                        }
                        *steps_left -= 1;
                        let Some(rel) = crate::simd::find_byte_simd(&bytes[pos..], first) else {
                            return Ok(false);
                        };
                        pos += rel;
                        if pos + plen > len {
                            return Ok(false);
                        }
                        if (plen == 1 || bytes[pos..pos + plen] == self.literal_prefix[..])
                            && self.try_at(input, pos, scratch, steps_left)?
                        {
                            return Ok(true);
                        }
                        pos += 1;
                    }
                    return Ok(false);
                }
                RegExpInput::Utf16(bytes) => {
                    while pos + plen <= len {
                        if *steps_left == 0 {
                            return Err(RegExpError::BudgetExceeded);
                        }
                        *steps_left -= 1;
                        let Some(hit) = find_ascii_unit_utf16(bytes, pos, len, first) else {
                            return Ok(false);
                        };
                        pos = hit;
                        if pos + plen > len {
                            return Ok(false);
                        }
                        if (plen == 1 || utf16_matches_ascii(bytes, pos, &self.literal_prefix))
                            && self.try_at(input, pos, scratch, steps_left)?
                        {
                            return Ok(true);
                        }
                        pos += 1;
                    }
                    return Ok(false);
                }
            }
        }

        // Sticky / anchored bounded required-literal reject (Latin-1 only; never shifts `pos`).
        if (sticky || self.anchored_start)
            && let RegExpInput::Latin1(bytes) = input
            && !self.check_required_literal_at_latin1(bytes, pos, steps_left)?
        {
            return Ok(false);
        }

        // Unanchored Latin-1 required-literal + 1/2/3-byte SIMD start advancement (`LLP 0035` §2.1).
        // UTF-16 arm stays unit-indexed in the loop below; sticky/anchored never jump `pos`.
        // @ref LLP 0003#2 — a delimiter-shaped program keeps the general scan and its exact charge.
        let delimiter_shaped = self.flags & (FLAG_I | FLAG_U | crate::regexp::FLAG_M) == 0
            && self.fast_matcher.latin1_first_byte_mask().is_none()
            && self.delimiter_shape().is_some();
        if !sticky
            && !self.anchored_start
            && !delimiter_shaped
            && let RegExpInput::Latin1(bytes) = input
        {
            if let Some(ref lit) = self.required_literal
                && lit.max_off == u32::MAX
                && crate::regexp::find_bytes_budgeted(
                    bytes,
                    pos.saturating_add(lit.min_off as usize),
                    len,
                    &lit.bytes,
                    steps_left,
                )?
                .is_none()
            {
                return Ok(false);
            }
            let allow_small = self.small_start_bytes.count > 0;
            let use_advance = allow_small
                || self
                    .required_literal
                    .as_ref()
                    .is_some_and(|l| l.max_off < u32::MAX);
            if use_advance {
                let fbm = self.fast_matcher.latin1_first_byte_mask();
                let mut cached_lit: Option<usize> = None;
                while pos <= max_start {
                    let Some(next_p) = self.advance_latin1_start(
                        bytes,
                        pos,
                        &mut cached_lit,
                        allow_small,
                        steps_left,
                    )?
                    else {
                        return Ok(false);
                    };
                    pos = next_p;
                    if pos > max_start {
                        break;
                    }
                    if let Some((mask, bail)) = fbm {
                        if pos >= len {
                            break;
                        }
                        let b = bytes[pos];
                        if !if b < 128 {
                            ((mask[(b >> 6) as usize] >> (b & 63)) & 1) != 0
                        } else {
                            bail
                        } {
                            if pos == max_start {
                                break;
                            }
                            pos += 1;
                            continue;
                        }
                    } else if self.has_first_ascii_mask {
                        if pos >= len {
                            break;
                        }
                        let b = bytes[pos];
                        if b < 128 && !self.first_ascii_allows(b) {
                            if pos == max_start {
                                break;
                            }
                            pos += 1;
                            continue;
                        }
                    }
                    if self.try_at(input, pos, scratch, steps_left)? {
                        return Ok(true);
                    }
                    if pos == max_start {
                        break;
                    }
                    pos += 1;
                }
                return Ok(false);
            }
        }

        let fbm = if matches!(input, RegExpInput::Latin1(_)) { self.fast_matcher.latin1_first_byte_mask() } else { None };
        if !sticky
            && !self.anchored_start
            && !self.has_first_ascii_mask
            && fbm.is_none()
            && self.flags & crate::regexp::FLAG_M == 0
            && !(unicode && matches!(input, RegExpInput::Utf16(_)))
            && let Some(result) = self.try_suffix(input, pos, scratch, steps_left)
        {
            return result;
        }
        if !sticky
            && !self.anchored_start
            && self.flags & (FLAG_I | FLAG_U | crate::regexp::FLAG_M) == 0
            && fbm.is_none()
            && len - pos > 16
            && let Some(hit) = self.delimited_literal(input, pos, scratch, steps_left)
        {
            return hit;
        }
        while pos <= max_start {
            if let (Some((mask, bail)), RegExpInput::Latin1(bytes)) = (fbm, input) {
                if pos >= len { break; }
                let b = bytes[pos];
                if !if b < 128 { ((mask[(b >> 6) as usize] >> (b & 63)) & 1) != 0 } else { bail } {
                    if pos == max_start { break; }
                    pos += 1; continue;
                }
            } else if self.has_first_ascii_mask {
                if pos >= len {
                    break;
                }
                let u = input.unit(pos);
                if u < 128 && !self.first_ascii_allows(u as u8) {
                    if pos == max_start {
                        break;
                    }
                    pos += 1;
                    continue;
                }
            }
            if self.try_at(input, pos, scratch, steps_left)? {
                return Ok(true);
            }
            if pos == max_start {
                break;
            }
            pos = input.advance_index(pos, unicode);
        }
        Ok(false)
    }

    // @ref LLP 0003#2 — after position zero, the start assertion fails.
    // Charge the failed delimiter or literal directly without writing captures.
    /// The class, first literal unit and the two failure costs of a program that begins with
    /// `^` or one class followed by a literal: the shape [`Self::delimited_literal`] scans.
    fn delimiter_shape(&self) -> Option<(u16, u16, usize, usize)> {
        use Op::*;
        // Save, split, failed assertion, class, literal. An explicit group
        // saves one more position on each side of the class.
        let (cid, lit, class_cost, literal_cost) = match self.ops.as_slice() {
            [Save(0), Split(2, 4), AnchorStart, Jump(5), Class(c), lit, ..] => (*c, lit, 4, 5),
            [Save(0), Save(_), Split(3, 5), AnchorStart, Jump(6), Class(c), Save(_), lit, ..] => {
                (*c, lit, 5, 7)
            }
            _ => return None,
        };
        let first = match lit {
            Lit(c) => *c,
            LitBytes(bytes) => u16::from(*bytes.first()?),
            _ => return None,
        };
        Some((cid, first, class_cost, literal_cost))
    }

    fn delimited_literal(
        &self,
        input: RegExpInput<'_>,
        mut pos: usize,
        scratch: &mut ExecScratch,
        steps: &mut usize,
    ) -> Option<Result<bool, RegExpError>> {
        let (cid, first, class_cost, literal_cost) = self.delimiter_shape()?;
        static SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *SKIP.get_or_init(|| std::env::var_os("IBEX_JIT_NO_DELIMITER_SCAN").is_some()) {
            return None;
        }
        let class = &self.classes[cid as usize];
        let len = input.len();
        while pos < len {
            let unit = input.unit(pos);
            if self.has_first_ascii_mask && unit < 128 && !self.first_ascii_allows(unit as u8) {
                pos += 1;
                continue;
            }
            let result = if pos != 0 && !class.matches(unit, false) {
                charge_steps(steps, class_cost).map(|_| false)
            } else if pos != 0 && (pos + 1 == len || input.unit(pos + 1) != first) {
                charge_steps(steps, literal_cost).map(|_| false)
            } else {
                self.try_at(input, pos, scratch, steps)
            };
            if !matches!(result, Ok(false)) {
                return Some(result);
            }
            pos += 1;
        }
        Some(if self.has_first_ascii_mask {
            Ok(false)
        } else {
            self.try_at(input, pos, scratch, steps)
        })
    }

    // @ref LLP 0003#2 — meter all failed starts in a run together.
    fn try_suffix(
        &self,
        input: RegExpInput<'_>,
        pos: usize,
        scratch: &mut ExecScratch,
        steps_left: &mut usize,
    ) -> Option<Result<bool, RegExpError>> {
        let [head @ .., atom, Op::AnchorEnd, Op::Save(1), Op::Match] = self.ops.as_slice() else {
            return None;
        };
        // At nonzero starts, an absolute start assertion in the first
        // alternative must fail. Its body and captures are unreachable.
        let prefix = match head {
            [Op::Save(0)] => 1,
            [Op::Save(0), Op::Split(2, other), Op::AnchorStart, ..]
                if pos > 0 && *other == head.len() =>
            {
                3
            }
            _ => return None,
        };
        let hit = match atom {
            Op::GreedySpace(neg, 0) => {
                suffix(input, pos, prefix, steps_left, |u| is_space(u) != *neg)
            }
            Op::GreedyWord(neg, 0) => {
                suffix(input, pos, prefix, steps_left, |u| is_word(u) != *neg)
            }
            Op::GreedyDigit(neg, 0) => {
                suffix(input, pos, prefix, steps_left, |u| is_digit(u) != *neg)
            }
            _ => return None,
        };
        Some(hit.map(|start| {
            scratch.reset();
            scratch.caps[0] = start;
            scratch.caps[1] = input.len();
            true
        }))
    }

    #[inline]
    fn try_at(
        &self,
        input: RegExpInput<'_>,
        start_sp: usize,
        scratch: &mut ExecScratch,
        steps_left: &mut usize,
    ) -> Result<bool, RegExpError> {
        scratch.reset();
        if self.num_captures >= 4
            && start_sp == 0
            && self.flags & FLAG_I == 0
            && self.ops.len() <= 128
            && input.len() <= 256
            && self.ops.len() + input.len() <= *steps_left
            && let RegExpInput::Latin1(b) = input
        {
            static SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if !*SKIP.get_or_init(|| std::env::var_os("IBEX_JIT_NO_FIRST_PATH").is_some()) {
                if let Some(cost) = self.first_path(b, scratch) {
                    *steps_left -= cost;
                    return Ok(true);
                }
                scratch.reset();
            }
        }
        if self.exec_ops(&self.ops, input, start_sp, false, scratch, steps_left)? {
            if scratch.caps[0] == UNSET {
                scratch.caps[0] = start_sp;
            }
            if scratch.caps[1] == UNSET {
                scratch.caps[1] = start_sp;
            }
            Ok(true)
        } else {
            Ok(false)
        }
    }

    // @ref LLP 0003#2 — try a bounded greedy path with no backtrack snapshots.
    // Forward edges visit each instruction and consume each byte at most once.
    fn first_path(&self, b: &[u8], scratch: &mut ExecScratch) -> Option<usize> {
        let mut sp = 0;
        let mut pc = 0;
        let mut used = 0;
        let input = RegExpInput::Latin1(b);
        loop {
            let op = &self.ops[pc];
            pc += 1;
            used += 1;
            match *op {
                Op::Match => return Some(used),
                Op::Save(slot) => scratch.caps[slot as usize] = sp,
                Op::MarkProgress(slot) => scratch.prog[slot as usize] = sp,
                Op::CheckProgress(slot) if scratch.prog[slot as usize] != sp => {}
                Op::ClearCaptures(lo, hi) => scratch.caps[lo as usize * 2..hi as usize * 2 + 2].fill(UNSET),
                Op::Lit(u) if u == u16::from(*b.get(sp)?) => sp += 1,
                Op::LitBytes(ref lit) if b[sp..].starts_with(lit) => sp += lit.len(),
                Op::Jump(to) if to >= pc => pc = to,
                Op::Split(first, second) if first == pc && second >= pc => {
                    let mut probe = first;
                    while probe - first < 4
                        && matches!(
                            self.ops[probe],
                            Op::Save(_) | Op::ClearCaptures(_, _) | Op::MarkProgress(_)
                        )
                    {
                        probe += 1;
                    }
                    if second > probe
                        && let Op::Lit(u) = self.ops[probe]
                        && b.get(sp).is_none_or(|&byte| u16::from(byte) != u)
                    {
                        used += probe - first + 1;
                        pc = second;
                    }
                }
                Op::GreedyClass(cid, min) | Op::PossessiveClass(cid, min) => {
                    let end = self.scan_class_run(cid, input, sp, false, false);
                    if end - sp < min {
                        return None;
                    }
                    used += end - sp;
                    sp = end;
                }
                Op::GreedyWord(false, min) | Op::GreedyDigit(false, min) => {
                    let start = sp;
                    if matches!(op, Op::GreedyWord(..)) {
                        while sp < b.len() && is_word(u16::from(b[sp])) {
                            sp += 1;
                        }
                    } else {
                        while sp < b.len() && b[sp].is_ascii_digit() {
                            sp += 1;
                        }
                    }
                    if sp - start < min {
                        return None;
                    }
                    used += sp - start;
                }
                _ => return None,
            }
        }
    }

    #[inline]
    pub(crate) fn scan_class_run(
        &self,
        cid: u16,
        input: RegExpInput<'_>,
        start: usize,
        icase: bool,
        unicode: bool,
    ) -> usize {
        let cc = &self.classes[cid as usize];
        let len = input.len();
        let mut sp = start;
        match input {
            RegExpInput::Latin1(b) if !icase && cc.specials == 0 && cc.unicode_props.is_empty() => {
                let bits = cc.ascii_bits;
                let neg = cc.negated;
                let has_ranges = !cc.ranges.is_empty();
                while sp < len {
                    let ch = b[sp];
                    let mut hit = if ch < 128 {
                        ((bits[(ch >> 6) as usize] >> (ch & 63)) & 1) != 0
                    } else if has_ranges {
                        cc.matches_non_ascii(ch as u16, false)
                    } else {
                        false
                    };
                    if neg {
                        hit = !hit;
                    }
                    if !hit {
                        break;
                    }
                    sp += 1;
                }
            }
            RegExpInput::Utf16(b) if !icase && cc.specials == 0 && cc.unicode_props.is_empty() => {
                let bits = cc.ascii_bits;
                let neg = cc.negated;
                let has_ranges = !cc.ranges.is_empty();
                while sp < len {
                    let u = read_u16_le(b, sp);
                    let mut hit = if u < 128 {
                        let ch = u as u8;
                        ((bits[(ch >> 6) as usize] >> (ch & 63)) & 1) != 0
                    } else if has_ranges {
                        cc.matches_non_ascii(u, false)
                    } else {
                        false
                    };
                    if neg {
                        hit = !hit;
                    }
                    if !hit {
                        break;
                    }
                    sp += 1;
                }
            }
            _ => {
                while sp < len && cc.matches_mode(input.unit(sp), icase, unicode) {
                    sp += 1;
                }
            }
        }
        sp
    }

    #[inline]
    pub(crate) fn scan_dot_run(&self, input: RegExpInput<'_>, start: usize, dot_all: bool) -> usize {
        let len = input.len();
        if dot_all {
            return len;
        }
        match input {
            RegExpInput::Latin1(b) => find_line_term_latin1(b, start).unwrap_or(len),
            RegExpInput::Utf16(b) => find_line_term_utf16(b, start, len).unwrap_or(len),
        }
    }

    /// Unicode-aware code-point scan returning `(end_sp, cp_count, min_sp)`.
    #[inline]
    pub(crate) fn scan_unicode_run<F: Fn(u32) -> bool>(
        input: RegExpInput<'_>,
        start: usize,
        min: usize,
        pred: F,
    ) -> (usize, usize, usize) {
        let len = input.len();
        let mut sp = start;
        let mut count = 0usize;
        let mut min_sp = start;
        while sp < len {
            let (cp, w) = input.decode_forward(sp, true);
            if !pred(cp) {
                break;
            }
            sp += w;
            count += 1;
            if count == min {
                min_sp = sp;
            }
        }
        (sp, count, min_sp)
    }

}

// At a failed start the greedy op and end assertion cost two instructions,
// plus a scan step and a retried assertion for each matching unit. For k
// matching units followed by a mismatch, charge k+1 starts and k*(k+1)
// scan/retry steps. The final run succeeds on the first end assertion.
fn suffix(
    input: RegExpInput<'_>,
    mut start: usize,
    prefix: usize,
    steps_left: &mut usize,
    accept: impl Fn(u16) -> bool,
) -> Result<usize, RegExpError> {
    let len = input.len();
    loop {
        let mut end = start;
        while end < len && accept(input.unit(end)) {
            end += 1;
            if end - start > *steps_left {
                *steps_left = 0;
                return Err(RegExpError::BudgetExceeded);
            }
        }
        let k = end - start;
        if end == len {
            charge_steps(steps_left, prefix + 4 + k)?;
            return Ok(start);
        }
        let Some(cost) = (k + 1).checked_mul(prefix + 2 + k) else {
            *steps_left = 0;
            return Err(RegExpError::BudgetExceeded);
        };
        charge_steps(steps_left, cost)?;
        start = end + 1;
    }
}

#[test]
fn suffix_scan_preserves_every_backtracking_tick_and_capture() {
    use crate::regexp::compile_regexp;
    let wide: Vec<u8> = "q𐐀\u{3000}1a\n2\t"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let inputs = [
        RegExpInput::Latin1(b"a  b421_   "),
        RegExpInput::Latin1(b"0a_!!55"),
        RegExpInput::Utf16(&wide),
    ];
    for pattern in [
        r"^\s*|\s*$",
        r"^(q)|\D*$",
        r"\w*$",
        r"\W*$",
        r"\d*$",
        r"\S*$",
    ] {
        let re = compile_regexp(pattern, 0).unwrap();
        let mut state = ExecScratch::new(2 * re.num_captures, re.num_progress_slots);
        for input in inputs {
            for start in 1..=input.len() {
                let mut left = 1000;
                let matched = (start..=input.len())
                    .any(|p| re.try_at(input, p, &mut state, &mut left).unwrap());
                assert!(matched);
                let captures = state.caps.clone();
                let cost = 1000 - left;
                for budget in 0..=cost + 1 {
                    let mut remaining = budget;
                    let result = re
                        .try_suffix(input, start, &mut state, &mut remaining)
                        .unwrap();
                    if budget < cost {
                        assert!(matches!(result, Err(RegExpError::BudgetExceeded)));
                        assert_eq!(remaining, 0);
                    } else {
                        assert!(result.unwrap());
                        assert_eq!(remaining, budget - cost);
                        assert_eq!(state.caps, captures);
                    }
                }
            }
        }
    }
}

#[test]
fn forward_trials_match_backtracking_captures_and_budget_boundaries() {
    use crate::regexp::compile_regexp;
    for (source, text, fast) in [
        (r"(\w+):([^;]*)(;(\d+))?", "a:key;42", true),
        (r"(\w+):([^;]*)(;(\d+))?", "a:key", true),
        (r"(a|b)(c)(d)", "bcd", true),
        (r"(a+)(a)(b)", "aaab", false),
        (r"((a)?b)+(c)", "babc", false),
    ] {
        let c = compile_regexp(source, 0).unwrap();
        let mut s = ExecScratch::new(2 * c.num_captures, c.num_progress_slots);
        let b = text.as_bytes();
        let input = RegExpInput::Latin1(b);
        let mut remain = 1024;
        assert!(c.exec_ops(&c.ops, input, 0, false, &mut s, &mut remain).unwrap());
        let expected = s.caps.clone();
        let cost = 1024 - remain;
        s.reset();
        assert_eq!(c.first_path(b, &mut s), fast.then_some(cost), "{source}");
        for budget in 0..=cost + 128 {
            let mut left = budget;
            let res = c.try_at(input, 0, &mut s, &mut left);
            if budget < cost {
                assert!(matches!(res, Err(RegExpError::BudgetExceeded)));
                assert_eq!(left, 0);
            } else {
                assert!(res.unwrap());
                assert_eq!(left, budget - cost);
                assert_eq!(s.caps, expected);
            }
        }
    }
}

#[test]
fn global_word_runs_match_individual_searches_including_the_final_miss() {
    for source in [r"\b\w+\b", r"\w+\b", r"\b\w+"] {
        check_runs(source, |c, bytes, grant| c.exec_all_flat_budgeted(RegExpInput::Latin1(bytes), true, grant));
    }
}

#[cfg(not(feature = "jit"))]
#[test]
fn ordered_runs_preserve_overlaps_misses_and_budget() {
    for source in [r"[a-z]+|\d+|\s+|.", r"\d|\w+|\s", r"\S+|[\n\r]", r"\w+|\D+", r"\d+|[a-z]|[\x80-\xff]+"] {
        check_runs(source, |c, bytes, grant| c.ordered_runs(bytes, grant).unwrap());
    }
    for source in [r"\w*|\d+", r"(\w+)|\s", r"a|[a-z]+b", r"(?=x)|[xy]"] {
        let c = crate::regexp::compile_regexp(source, crate::regexp::FLAG_G).unwrap();
        assert!(c.ordered_runs(b"xy", 10).is_none());
    }
}

#[cfg(test)]
fn check_runs(
    source: &str,
    scan: impl Fn(&CompiledRegExp, &[u8], usize) -> (Result<FlatMatches, RegExpError>, usize),
) {
    let c = crate::regexp::compile_regexp(source, crate::regexp::FLAG_G).unwrap();
    for bytes in [b"".as_slice(), b"a", b"\xe9abc 42_!z", b"7...alpha beta.", b"___a0", b"\xa0_\t\r\n9Zz9+\xff"] {
        let input = RegExpInput::Latin1(bytes);
        let mut s = ExecScratch::new(2, 0);
        let mut pos = 0;
        let mut left = 1024;
        let mut caps = Vec::new();
        while c.exec_next_into(input, pos, &mut s, &mut left).unwrap() {
            caps.extend_from_slice(&s.caps);
            pos = s.caps[1];
        }
        let cost = 1024 - left;
        for budget in 0..=cost + 1 {
            let (res, used) = scan(&c, bytes, budget);
            assert_eq!(used, cost.min(budget), "{source} {bytes:?}");
            if budget < cost {
                assert!(matches!(res, Err(RegExpError::BudgetExceeded)));
            } else {
                assert_eq!(res.unwrap().caps, caps);
            }
        }
    }
}

#[test]
fn delimited_literals_match_scalar_failures_and_restore_the_group() {
    let wide: Vec<u8> = "abc😀xx#abcX12345678,abc42"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    for source in [r"(^|[^#])abc(\d+)", r"(?:^|[,;])a", r"(^|[^,])x(y)?"] {
        let c = crate::regexp::compile_regexp(source, 0).unwrap();
        let mut s = ExecScratch::new(2 * c.num_captures, c.num_progress_slots);
        for input in [
            RegExpInput::Latin1(b"abc42.....#abc4..#abc..,abc5"),
            RegExpInput::Latin1(b"no matches in this sentence"),
            RegExpInput::Utf16(&wide),
        ] {
            for start in [0, 1, 3] {
                let mut left = 1024;
                let found = (start..=input.len()).any(|pos| {
                    if c.has_first_ascii_mask && (pos == input.len() || {
                        let u = input.unit(pos);
                        u < 128 && !c.first_ascii_allows(u as u8)
                    }) {
                        return false;
                    }
                    c.try_at(input, pos, &mut s, &mut left).unwrap()
                });
                let expected = s.caps.clone();
                let cost = 1024 - left + 1;
                for budget in 0..=cost + 1 {
                    let mut remain = budget;
                    let result = c.exec_next_into(input, start, &mut s, &mut remain);
                    assert_eq!(remain, budget.saturating_sub(cost));
                    if budget < cost {
                        assert!(matches!(result, Err(RegExpError::BudgetExceeded)));
                    } else {
                        assert_eq!(result.unwrap(), found);
                        if found {
                            assert_eq!(s.caps, expected);
                        }
                    }
                }
            }
        }
    }
}
#[test]
fn short_matches_keep_every_capture_and_step_and_never_alias() {
    use crate::regexp::compile_regexp;
    use crate::regexp_es2024::TRIAL_STEPS;
    let re = Arc::new(compile_regexp(r"abcd(x)?(y)?(e(fgh))", 0).unwrap());
    let alt = Arc::new(compile_regexp(r"^(abc)(d)zefgh$", 0).unwrap());
    let many = Arc::new(compile_regexp(r"()()()()()()()()()()()()()", 0).unwrap());
    let mut scratch = ExecScratch::new(0, 0);
    let mut reference = ExecScratch::new(0, 0);
    let latin = RegExpInput::Latin1(b"abcdxefgh");
    for _ in 0..35 {
        let _ = re.short_exec(latin, 0, MAX_BACKTRACK_STEPS, &mut scratch);
    }
    assert_eq!(Arc::weak_count(&re), 1);
    // Equal length with the same head and tail deliberately maps to one slot.
    let wide: Vec<_> = "abcdyefgh".encode_utf16().flat_map(u16::to_le_bytes).collect();
    for p in [&re, &alt, &many] {
        for input in [
            latin, RegExpInput::Latin1(b"abcdyefgh"), RegExpInput::Latin1(b"abcdzefgh"),
            latin, RegExpInput::Latin1(b""), RegExpInput::Latin1(&[b'a'; 33]),
            RegExpInput::Utf16(&wide),
        ] {
            for start in 0..=1 {
                for grant in [MAX_BACKTRACK_STEPS, 0, 1, 4, TRIAL_STEPS, MAX_BACKTRACK_STEPS] {
                    let expected = p.exec_at_budgeted(input, start, grant);
                    for _ in 0..2 {
                        let got = p.short_exec(input, start, grant, &mut scratch);
                        assert_eq!(format!("{got:?}"), format!("{expected:?}"));
                    }
                    let expected = p.test_at_budgeted_with_scratch(input, start, grant, &mut reference);
                    for _ in 0..2 {
                        let got = p.short_test(input, start, grant, &mut scratch);
                        assert_eq!(format!("{got:?}"), format!("{expected:?}"));
                    }
                }
            }
        }
    }
    scratch.reset_for_reuse();
    assert_eq!(Arc::weak_count(&re) + Arc::weak_count(&alt) + Arc::weak_count(&many), 0);
}
