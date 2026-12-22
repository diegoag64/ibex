//! Execution engine for pure-Rust UTF-16 / Latin-1 ES2024 `RegExp` VM.
//!
//! Separated from `regexp.rs` to keep source files well within caps while adding:
//! - Fast multiline `^` line-start and literal-prefix prefilters for BOTH Latin-1 and UTF-16.
//! - Zero-backtrack `PossessiveClass` / `PossessiveDot` opcodes.
//! - Zero-per-match-allocation `exec_all_flat` global matcher reusing a single `ExecScratch`.
//!
//! @ref LLP 0003#2-pure-rust-regexp-engine-cratesibex-vmsrcregexprs — RegExp execution engine

use crate::regexp::{
    CompiledRegExp, FLAG_I, FLAG_M, FLAG_S, FLAG_U, MAX_BT_STACK, Op, RegExpError, RegExpInput,
    is_digit, is_digit_cp, is_line_term, is_line_term_cp, is_space, is_space_cp, units_eq,
};
use crate::regexp_exec_fast::utf16_matches_ascii;

pub(crate) const UNSET: usize = usize::MAX;

/// Flat zero-allocation match table produced by `CompiledRegExp::exec_all_flat`.
/// Each match occupies `stride = num_captures * 2` entries in `caps`:
/// `caps[m * stride + g * 2]` = start (or `UNSET`), `caps[m * stride + g * 2 + 1]` = end (or `UNSET`).
pub struct FlatMatches {
    pub num_captures: usize,
    pub caps: Vec<usize>,
}

impl FlatMatches {
    #[inline(always)]
    pub fn len(&self) -> usize {
        if self.num_captures == 0 {
            0
        } else {
            self.caps.len() / (self.num_captures * 2)
        }
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.caps.is_empty()
    }

    #[inline(always)]
    pub fn match_span(&self, match_idx: usize) -> (usize, usize) {
        let base = match_idx * self.num_captures * 2;
        (self.caps[base], self.caps[base + 1])
    }

    #[inline(always)]
    pub fn capture(&self, match_idx: usize, group: usize) -> Option<(usize, usize)> {
        if group >= self.num_captures {
            return None;
        }
        let base = match_idx * self.num_captures * 2 + group * 2;
        let s = self.caps[base];
        let e = self.caps[base + 1];
        if s != UNSET && e != UNSET {
            Some((s, e))
        } else {
            None
        }
    }
}

#[derive(Copy, Clone)]
struct BtEntry {
    pc: usize,
    sp: usize,
    // A single alternative has sp_min == sp. A greedy run retries down to sp_min.
    sp_min: usize,
    caps_off: usize,
    prog_off: usize,
}

#[derive(Default)]
pub(crate) struct ExecScratch {
    pub(super) short: crate::regexp_exec_fast::ShortMatches,
    pub(crate) caps: Vec<usize>,
    pub(crate) prog: Vec<usize>,
    bt: Vec<BtEntry>,
    bt_caps: Vec<usize>,
    bt_prog: Vec<usize>,
    sub_pool: Option<Box<ExecScratch>>,
    costs: TrialCosts,
    #[cfg(feature = "jit")]
    pub(crate) scans: crate::jit_rt::regexp_scan::ScanCosts,
}

// @ref LLP 0003#2 — retain the charge and, for indexed exec, the end.
// Neither the immutable subject nor any match is rooted.
#[derive(Default)]
struct TrialCosts {
    epoch: u64,
    seen: u8,
    evictions: u8,
    scattered: bool,
    skip_replay: bool,
    entries: Box<[[u64; 2]]>,
}

#[derive(Clone, Copy)]
pub(crate) enum Trial {
    Exec,
    Replace,
    Split,
    ExecAt,
}

impl Trial {
    // @ref LLP 0003#2 — keep zero-start keys unchanged. For a nonzero
    // start, split the program field instead of truncating either value.
    #[inline]
    pub(crate) fn exec(program: u32, start: usize) -> Option<(u32, Self)> {
        if start == 0 {
            return Some((program, Self::Exec));
        }
        static SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if start < 64 && program < 1024
            && !*SKIP.get_or_init(|| std::env::var_os("IBEX_JIT_NO_TRIAL_START").is_some())
        {
            return Some(((program << 6) | start as u32, Self::ExecAt));
        }
        None
    }
}

impl TrialCosts {
    const BUCKETS: usize = 8192;
    const KEY_MASK: u64 = (1 << 48) - 1;
    // @ref LLP 0003#2 — aligned subjects leave bit two free after the
    // mode. Mark occupied slots so an empty word never matches a probe.
    const OCCUPIED: u64 = 1 << 2;
    const GROW_AFTER: u8 = 128;

    // The aligned offset identifies immutable old text until major GC.
    // The low two bits distinguish the four trial modes.
    fn key(program: u32, text: ibex_value::HeapPtr32, mode: Trial) -> u64 {
        (u64::from(program) << 32) | u64::from(text.raw()) | (mode as u64)
    }

    fn buckets(&self, key: u64) -> (usize, usize) {
        let hash = key.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        if self.scattered {
            let bits = Self::BUCKETS.ilog2() + u32::from(self.entries.len() > Self::BUCKETS);
            return ((hash >> (64 - bits)) as usize, ((hash << bits) >> (64 - bits)) as usize);
        }
        // @ref LLP 0003#2 — nearby old strings often occur in the same scan.
        // Keep their first probes close, but scatter the fallback by full key.
        let mask = self.entries.len().max(Self::BUCKETS) - 1;
        let program = (key >> 32) as usize;
        let mode = (key as usize) & 3;
        // Mix the two mode bits into a separate base for each program.
        let start = (program * 4 + mode).wrapping_mul(0x9e37) >> 2;
        let first = start + ((key as u32 >> 5) as usize);
        let second = (hash >> (64 - (2 * Self::BUCKETS).ilog2())) as usize;
        (first & mask, second & mask)
    }

    fn lookup(&self, index: usize, key: u64) -> Option<usize> {
        let wanted = key | Self::OCCUPIED;
        for &hit in self.entries.get(index)? {
            if hit & Self::KEY_MASK == wanted {
                return Some((hit >> 48) as usize);
            }
        }
        None
    }

    #[cold]
    fn allocate(&mut self) {
        let mut slots = Vec::new();
        if slots.try_reserve_exact(Self::BUCKETS).is_ok() {
            slots.resize(Self::BUCKETS, [0, 0]);
            self.entries = slots.into_boxed_slice();
            self.scattered = std::env::var_os("IBEX_JIT_NO_LOCAL_TRIAL").is_some();
            self.skip_replay = std::env::var_os("IBEX_JIT_NO_TRIAL_REPLAY").is_some();
        }
    }

    // @ref LLP 0003#2 — allow one expansion under sustained collisions.
    // Rehash exact keys only. The table owns no roots or match data.
    #[cold]
    fn grow(&mut self) {
        let mut slots = Vec::new();
        if std::env::var_os("IBEX_JIT_NO_TRIAL_GROW").is_some()
            || slots.try_reserve_exact(Self::BUCKETS * 2).is_err()
        {
            return;
        }
        slots.resize(Self::BUCKETS * 2, [0, 0]);
        let old = std::mem::replace(&mut self.entries, slots.into_boxed_slice());
        for &entry in old.iter().flatten().filter(|&&e| e != 0) {
            let (a, b) = self.buckets(entry & Self::KEY_MASK & !Self::OCCUPIED);
            let index = if self.entries[b][1] < self.entries[a][1] { b } else { a };
            Self::insert(&mut self.entries[index], entry);
        }
    }

    fn record(&mut self, mut index: usize, entry: u64, can_grow: bool) {
        if self.entries.is_empty() {
            self.seen += 1;
            if self.seen < 64 {
                return;
            }
            self.seen = 0;
            self.allocate();
            // Allocation also selects the hash policy for this table.
            index = self.buckets(entry & Self::KEY_MASK).0;
        }
        let small = self.entries.len() == Self::BUCKETS;
        if let Some(bucket) = self.entries.get_mut(index) {
            let full = bucket[1] != 0;
            Self::insert(bucket, entry);
            if full && small && can_grow && self.evictions < Self::GROW_AFTER {
                self.evictions += 1;
                if self.evictions == Self::GROW_AFTER {
                    self.grow();
                }
            }
        }
    }

    fn insert(bucket: &mut [u64; 2], entry: u64) {
        // Keep one high-priority and one recent entry. Positive ends
        // rank first, then larger charges within each class.
        let entry = entry | Self::OCCUPIED;
        bucket[1] = entry;
        if entry > bucket[0] {
            bucket.swap(0, 1);
        }
    }
}

pub(crate) const TRIAL_MIN_HEAP: usize = 64 * 1024 * 1024;

impl ExecScratch {
    // @ref LLP 0003#2 — replay only an exact hit from the current heap
    // epoch. On a miss the caller still runs all trial admission checks.
    #[inline]
    pub(crate) fn cached_cost(
        &self,
        heap: &ibex_heap::Heap,
        program: u32,
        text: ibex_value::HeapPtr32,
        mode: Trial,
    ) -> Option<usize> {
        let c = &self.costs;
        if c.skip_replay || c.epoch != heap.major_gcs || c.entries.is_empty() || program > u16::MAX as u32 {
            return None;
        }
        let key = TrialCosts::key(program, text, mode);
        let (index, other) = c.buckets(key);
        c.lookup(index, key).or_else(|| c.lookup(other, key))
    }

    #[inline]
    pub(crate) fn cacheable(heap: &ibex_heap::Heap, program: u32, text: ibex_value::HeapPtr32) -> bool {
        static SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        !heap.is_nursery(text)
            && program <= u16::MAX as u32
            && heap.max_heap_bytes >= TRIAL_MIN_HEAP
            && !*SKIP.get_or_init(|| std::env::var_os("IBEX_JIT_NO_TRIAL_COSTS").is_some())
    }

    #[inline]
    pub(crate) fn trial_cost(
        &mut self,
        heap: &ibex_heap::Heap,
        program: u32,
        text: ibex_value::HeapPtr32,
        mode: Trial,
        run: impl FnOnce(&mut Self) -> Option<usize>,
    ) -> Option<usize> {
        if !Self::cacheable(heap, program, text) {
            return run(self);
        }
        // Program IDs are append-only until a template reset.
        let key = TrialCosts::key(program, text, mode);
        let (mut index, other) = self.costs.buckets(key);
        let cache = &mut self.costs;
        if cache.epoch != heap.major_gcs {
            cache.entries.fill([0, 0]);
            cache.epoch = heap.major_gcs;
            cache.evictions = 0;
        }
        if let Some(cost) = cache.lookup(index, key) {
            return Some(cost);
        }
        // @ref LLP 0003#2 — consecutive strings of the same size can collide
        // repeatedly. Only a miss needs a second bucket and a victim choice.
        static SINGLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let alternate = !cache.entries.is_empty()
            && !*SINGLE.get_or_init(|| std::env::var_os("IBEX_JIT_NO_TRIAL_ALTERNATE").is_some());
        if alternate {
            if let Some(cost) = cache.lookup(other, key) {
                return Some(cost);
            }
            if cache.entries[other][1] < cache.entries[index][1] {
                index = other;
            }
        }
        let cost = run(self)?;
        let (_, charge) = Self::unpack_indexed(cost);
        if cost <= u16::MAX as usize && (charge >= 8 || alternate) {
            self.costs.record(index, key | (cost as u64) << 48,
                alternate && heap.max_heap_bytes >= 2 * TRIAL_MIN_HEAP);
        }
        Some(cost)
    }

    // @ref LLP 0003#2 — an indexed exec needs both the exact match end
    // and its charge. An ordinary trial charge never sets bit 15.
    fn pack_indexed(end: usize, cost: usize) -> Option<usize> {
        const { assert!(crate::regexp_es2024::TRIAL_STEPS < 0x8000) }
        if end == 0 {
            return Some(cost);
        }
        static SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if end < 64
            && cost < 512
            && !*SKIP.get_or_init(|| std::env::var_os("IBEX_JIT_NO_TRIAL_END").is_some())
        {
            return Some(0x8000 | (cost << 6) | end);
        }
        None
    }

    pub(crate) fn unpack_indexed(entry: usize) -> (usize, usize) {
        if entry & 0x8000 == 0 {
            (0, entry)
        } else {
            (entry & 63, (entry >> 6) & 511)
        }
    }

    pub(crate) fn discarded_indexed_exec(
        &mut self,
        heap: &ibex_heap::Heap,
        program: u32,
        compiled: &CompiledRegExp,
        text: ibex_value::HeapPtr32,
        input: RegExpInput<'_>,
        start: usize,
    ) -> Option<(usize, usize)> {
        let scan = |scratch: &mut Self| {
            let (r, cost) = compiled.end_at_budgeted_with_scratch(
                input, start, crate::regexp_es2024::TRIAL_STEPS, scratch, true,
            );
            Some((r.ok()?.unwrap_or(0), cost))
        };
        static SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *SKIP.get_or_init(|| std::env::var_os("IBEX_JIT_NO_TRIAL_ZERO").is_some()) {
            return scan(self);
        }
        let Some((id, trial)) = Trial::exec(program, start) else {
            return scan(self);
        };
        let mut uncached = None;
        let cached = self.trial_cost(heap, id, text, trial, |scratch| {
            let (end, cost) = scan(scratch)?;
            uncached = Some((end, cost));
            Self::pack_indexed(end, cost)
        });
        cached.map(Self::unpack_indexed).or(uncached)
    }

    #[inline]
    pub(crate) fn discarded_exec_cost(
        &mut self,
        heap: &ibex_heap::Heap,
        program: u32,
        compiled: &CompiledRegExp,
        text: ibex_value::HeapPtr32,
        input: RegExpInput<'_>,
    ) -> Option<usize> {
        self.trial_cost(heap, program, text, Trial::Exec, |scratch| {
            let (r, cost) = compiled.end_at_budgeted_with_scratch(
                input,
                0,
                crate::regexp_es2024::TRIAL_STEPS,
                scratch,
                true,
            );
            r.ok().map(|_| cost)
        })
    }
}

impl ExecScratch {
    #[inline]
    fn branch(&mut self, pc: usize, sp: usize, sp_min: usize) -> Result<(), RegExpError> {
        if self.bt.len() >= MAX_BT_STACK {
            return Err(RegExpError::StackOverflow);
        }
        self.bt.push(BtEntry {
            pc,
            sp,
            sp_min,
            caps_off: self.bt_caps.len(),
            prog_off: self.bt_prog.len(),
        });
        Ok(())
    }

    // @ref LLP 0003#2 — branches share a checkpoint until the first write.
    // Save the two arrays independently. Restoring a checkpoint also removes
    // its copy, so another write on a shorter retry will save it again.
    #[inline]
    fn captures_mut(&mut self) -> &mut [usize] {
        if self
            .bt
            .last()
            .is_some_and(|b| b.caps_off == self.bt_caps.len())
        {
            self.bt_caps.extend_from_slice(&self.caps);
        }
        &mut self.caps
    }

    // @ref LLP 0003#2 — save one old counter until the branch writes a second.
    // A slice of two words is a (slot, value) pair only for longer arrays.
    #[inline]
    fn progress_mut(&mut self, slot: usize) -> &mut usize {
        if let Some(b) = self.bt.last() {
            let offset = b.prog_off;
            let saved = &mut self.bt_prog;
            if saved.len() == offset {
                if self.prog.len() > 2 {
                    saved.extend_from_slice(&[slot, self.prog[slot]]);
                } else {
                    saved.extend_from_slice(&self.prog);
                }
            } else if self.prog.len() > 2 && saved.len() == offset + 2 && saved[offset] != slot {
                let first = saved[offset];
                let old = saved[offset + 1];
                saved.truncate(offset);
                saved.extend_from_slice(&self.prog);
                saved[offset + first] = old;
            }
        }
        &mut self.prog[slot]
    }

    pub(crate) fn new(num_cap_slots: usize, num_prog_slots: usize) -> Self {
        Self {
            caps: vec![UNSET; num_cap_slots],
            prog: vec![UNSET; num_prog_slots],
            bt: Vec::with_capacity(32),
            bt_caps: Vec::with_capacity(num_cap_slots * 8),
            bt_prog: Vec::with_capacity(num_prog_slots * 8),
            sub_pool: None,
            short: Default::default(),
            costs: TrialCosts::default(),
            #[cfg(feature = "jit")]
            scans: Default::default(),
        }
    }

    #[inline]
    pub(crate) fn reset_for_reuse(&mut self) {
        self.caps.clear();
        self.prog.clear();
        self.bt.clear();
        self.bt_caps.clear();
        self.bt_prog.clear();
        self.sub_pool = None;
        self.short = Default::default();
        self.costs = TrialCosts::default();
        #[cfg(feature = "jit")]
        {
            self.scans = Default::default();
        }
        if self.bt.capacity() > 4096 {
            self.bt.shrink_to(256);
        }
        if self.bt_caps.capacity() > 4096 {
            self.bt_caps.shrink_to(256);
        }
        if self.bt_prog.capacity() > 4096 {
            self.bt_prog.shrink_to(256);
        }
    }

    #[inline(always)]
    pub(crate) fn prepare(&mut self, num_cap_slots: usize, num_prog_slots: usize) {
        self.caps.clear();
        self.caps.resize(num_cap_slots, UNSET);
        self.prog.clear();
        self.prog.resize(num_prog_slots, UNSET);
        self.bt.clear();
        self.bt_caps.clear();
        self.bt_prog.clear();
    }

    #[inline(always)]
    pub(crate) fn reset(&mut self) {
        self.caps.fill(UNSET);
        if !self.prog.is_empty() {
            self.prog.fill(UNSET);
        }
        self.bt.clear();
        self.bt_caps.clear();
        self.bt_prog.clear();
    }
}


impl CompiledRegExp {
    // @ref LLP 0003#2 — a new assertion has no pending alternatives. Only skip arms that
    // fail at the current unit. Count the split and every visited atom.
    #[inline]
    fn assertion_miss(&self, ops: &[Op], input: RegExpInput<'_>, sp: usize) -> Option<usize> {
        let len = input.len();
        let icase = self.flags & FLAG_I != 0;
        let unicode = self.flags & FLAG_U != 0;
        let word = |p| {
            p < len
                && crate::regexp_canon::is_word_cp_mode(u32::from(input.unit(p)), icase, unicode)
        };
        let class = |p, id: u16| {
            p < len && self.classes[id as usize].matches_mode(input.unit(p), icase, unicode)
        };
        let mut pc = 0;
        let mut cost = 0;
        for _ in 0..6 {
            let next = match ops[pc] {
                Op::Split(a, b) if b > pc => {
                    pc = a;
                    cost += 1;
                    Some(b)
                }
                _ => None,
            };
            if matches!(ops[pc], Op::SetCounter(..)) {
                pc += 1;
                cost += 1;
            }
            cost += 1;
            let hit = match &ops[pc] {
                Op::Lit(u) => sp < len && units_eq(input.unit(sp), *u, icase, unicode),
                Op::LitBytes(lit) => sp < len && input.unit(sp) == u16::from(lit[0]),
                Op::Class(id) => class(sp, *id),
                Op::AnchorEnd => {
                    sp == len || (self.flags & FLAG_M != 0 && is_line_term(input.unit(sp)))
                }
                Op::WordBoundary(neg) => (word(sp.wrapping_sub(1)) != word(sp)) != *neg,
                Op::Lookaround(id, positive, behind) => {
                    let p = if *behind { sp.wrapping_sub(1) } else { sp };
                    let found = match self.sub_progs[*id as usize].ops.as_slice() {
                        [Op::Class(i), Op::Match] => class(p, *i),
                        [Op::Lit(u), Op::Match] => {
                            p < len && units_eq(input.unit(p), *u, icase, unicode)
                        }
                        _ => return None,
                    };
                    cost += 1 + usize::from(*behind && found);
                    found == *positive
                }
                _ => return None,
            };
            if hit {
                return None;
            }
            let Some(target) = next else {
                return Some(cost);
            };
            pc = target;
        }
        None
    }

    pub(crate) fn exec_ops(
        &self,
        ops: &[Op],
        input: RegExpInput<'_>,
        start_sp: usize,
        reverse: bool,
        scratch: &mut ExecScratch,
        steps_left: &mut usize,
    ) -> Result<bool, RegExpError> {
        let len = input.len();
        let icase = (self.flags & FLAG_I) != 0;
        let multiline = (self.flags & FLAG_M) != 0;
        let dot_all = (self.flags & FLAG_S) != 0;
        let unicode = (self.flags & FLAG_U) != 0;
        let unicode_utf16 = unicode && matches!(input, RegExpInput::Utf16(_));

        let mut pc = 0usize;
        let mut sp = start_sp;
        let cap_len = scratch.caps.len();
        let prog_len = scratch.prog.len();

        loop {
            if *steps_left == 0 {
                return Err(RegExpError::BudgetExceeded);
            }
            *steps_left -= 1;

            let matched = match &ops[pc] {
                Op::Match => return Ok(true),
                Op::Lit(u) => {
                    if !reverse {
                        if sp < len && units_eq(input.unit(sp), *u, icase, unicode) {
                            sp += 1;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else if sp > 0 && units_eq(input.unit(sp - 1), *u, icase, unicode) {
                        sp -= 1;
                        pc += 1;
                        true
                    } else {
                        false
                    }
                }
                Op::LitBytes(lit) => {
                    let n = lit.len();
                    if sp + n <= len {
                        let ok = match input {
                            RegExpInput::Latin1(b) => &b[sp..sp + n] == lit.as_slice(),
                            RegExpInput::Utf16(b) => utf16_matches_ascii(b, sp, lit),
                        };
                        if ok {
                            sp += n;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
                Op::Dot => {
                    if !unicode_utf16 {
                        if !reverse {
                            if sp < len && (dot_all || !is_line_term(input.unit(sp))) {
                                sp += 1;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        } else if sp > 0 && (dot_all || !is_line_term(input.unit(sp - 1))) {
                            sp -= 1;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else if !reverse {
                        if sp < len {
                            let (cp, w) = input.decode_forward(sp, true);
                            if dot_all || !is_line_term_cp(cp) {
                                sp += w;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else if sp > 0 {
                        let (cp, w) = input.decode_backward(sp, true);
                        if dot_all || !is_line_term_cp(cp) {
                            sp -= w;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
                // @ref LLP 0003#2 — try the longest word first. Save each shorter
                // match as the continuation to use if a later term fails.
                Op::Strings(words) => {
                    let mut candidates = words.as_ref();
                    let mut cursor = sp;
                    let mut depth = 0;
                    let mut matched = false;
                    while !candidates.is_empty() && if reverse { cursor > 0 } else { cursor < len } {
                        if *steps_left == 0 {
                            return Err(RegExpError::BudgetExceeded);
                        }
                        *steps_left -= 1;
                        let (mut cp, width) = if reverse {
                            input.decode_backward(cursor, true)
                        } else {
                            input.decode_forward(cursor, true)
                        };
                        if icase {
                            cp = crate::regexp_canon::canonicalize_cp(cp, true);
                        }
                        let lo = candidates.partition_point(|s| s[depth] < cp);
                        candidates = &candidates[lo..];
                        let hi = candidates.partition_point(|s| s[depth] == cp);
                        candidates = &candidates[..hi];
                        cursor = if reverse { cursor - width } else { cursor + width };
                        depth += 1;
                        if candidates.first().is_some_and(|word| word.len() == depth) {
                            if matched {
                                scratch.branch(pc + 1, sp, sp)?;
                            }
                            sp = cursor;
                            matched = true;
                            candidates = &candidates[1..];
                        }
                    }
                    if matched {
                        pc += 1;
                    }
                    matched
                }
                Op::Class(cid) => {
                    let cc = &self.classes[*cid as usize];
                    if !unicode_utf16 {
                        if !reverse {
                            if sp < len && cc.matches_mode(input.unit(sp), icase, unicode) {
                                sp += 1;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        } else if sp > 0 && cc.matches_mode(input.unit(sp - 1), icase, unicode) {
                            sp -= 1;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else if !reverse {
                        if sp < len {
                            let (cp, w) = input.decode_forward(sp, true);
                            if cc.matches_cp(cp, icase) {
                                sp += w;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else if sp > 0 {
                        let (cp, w) = input.decode_backward(sp, true);
                        if cc.matches_cp(cp, icase) {
                            sp -= w;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
                Op::PossessiveClass(cid, min) => {
                    let start = sp;
                    let count = if !unicode_utf16 {
                        sp = self.scan_class_run(*cid, input, start, icase, unicode);
                        sp - start
                    } else {
                        let cc = &self.classes[*cid as usize];
                        let (end_sp, cnt, _) =
                            Self::scan_unicode_run(input, start, *min, |cp| cc.matches_cp(cp, icase));
                        sp = end_sp;
                        cnt
                    };
                    charge_steps(steps_left, count)?;
                    if count < *min {
                        false
                    } else {
                        pc += 1;
                        true
                    }
                }
                Op::PossessiveDot(min) => {
                    let start = sp;
                    let count = if !unicode_utf16 {
                        sp = self.scan_dot_run(input, start, dot_all);
                        sp - start
                    } else {
                        let (end_sp, cnt, _) = Self::scan_unicode_run(input, start, *min, |cp| {
                            dot_all || !is_line_term_cp(cp)
                        });
                        sp = end_sp;
                        cnt
                    };
                    charge_steps(steps_left, count)?;
                    if count < *min {
                        false
                    } else {
                        pc += 1;
                        true
                    }
                }
                Op::GreedyClass(cid, min) => {
                    let start = sp;
                    let (count, min_sp) = if !unicode_utf16 {
                        sp = self.scan_class_run(*cid, input, start, icase, unicode);
                        (sp - start, start + *min)
                    } else {
                        let cc = &self.classes[*cid as usize];
                        let (end_sp, cnt, msp) =
                            Self::scan_unicode_run(input, start, *min, |cp| cc.matches_cp(cp, icase));
                        sp = end_sp;
                        (cnt, msp)
                    };
                    charge_steps(steps_left, count)?;
                    if count < *min {
                        false
                    } else {
                        if count > *min {
                            let prev = if unicode_utf16 {
                                sp - input.decode_backward(sp, true).1
                            } else {
                                sp - 1
                            };
                            scratch.branch(pc + 1, prev, min_sp)?;
                        }
                        pc += 1;
                        true
                    }
                }
                Op::GreedyDot(min) => {
                    let start = sp;
                    let (count, min_sp) = if !unicode_utf16 {
                        sp = self.scan_dot_run(input, start, dot_all);
                        (sp - start, start + *min)
                    } else {
                        let (end_sp, cnt, msp) = Self::scan_unicode_run(input, start, *min, |cp| {
                            dot_all || !is_line_term_cp(cp)
                        });
                        sp = end_sp;
                        (cnt, msp)
                    };
                    charge_steps(steps_left, count)?;
                    if count < *min {
                        false
                    } else {
                        if count > *min {
                            let prev = if unicode_utf16 {
                                sp - input.decode_backward(sp, true).1
                            } else {
                                sp - 1
                            };
                            scratch.branch(pc + 1, prev, min_sp)?;
                        }
                        pc += 1;
                        true
                    }
                }
                Op::GreedyDigit(neg, min) => {
                    let start = sp;
                    let (count, min_sp) = if !unicode_utf16 {
                        while sp < len && (is_digit(input.unit(sp)) != *neg) {
                            sp += 1;
                        }
                        (sp - start, start + *min)
                    } else {
                        let (end_sp, cnt, msp) = Self::scan_unicode_run(input, start, *min, |cp| {
                            is_digit_cp(cp) != *neg
                        });
                        sp = end_sp;
                        (cnt, msp)
                    };
                    charge_steps(steps_left, count)?;
                    if count < *min {
                        false
                    } else {
                        if count > *min {
                            let prev = if unicode_utf16 {
                                sp - input.decode_backward(sp, true).1
                            } else {
                                sp - 1
                            };
                            scratch.branch(pc + 1, prev, min_sp)?;
                        }
                        pc += 1;
                        true
                    }
                }
                Op::GreedyWord(neg, min) => {
                    let start = sp;
                    let (count, min_sp) = if !unicode_utf16 {
                        while sp < len
                            && (crate::regexp_canon::is_word_cp_mode(
                                input.unit(sp) as u32,
                                icase,
                                unicode,
                            ) != *neg)
                        {
                            sp += 1;
                        }
                        (sp - start, start + *min)
                    } else {
                        let (end_sp, cnt, msp) = Self::scan_unicode_run(input, start, *min, |cp| {
                            crate::regexp_canon::is_word_cp_mode(cp, icase, true) != *neg
                        });
                        sp = end_sp;
                        (cnt, msp)
                    };
                    charge_steps(steps_left, count)?;
                    if count < *min {
                        false
                    } else {
                        if count > *min {
                            let prev = if unicode_utf16 {
                                sp - input.decode_backward(sp, true).1
                            } else {
                                sp - 1
                            };
                            scratch.branch(pc + 1, prev, min_sp)?;
                        }
                        pc += 1;
                        true
                    }
                }
                Op::GreedySpace(neg, min) => {
                    let start = sp;
                    let (count, min_sp) = if !unicode_utf16 {
                        while sp < len && (is_space(input.unit(sp)) != *neg) {
                            sp += 1;
                        }
                        (sp - start, start + *min)
                    } else {
                        let (end_sp, cnt, msp) = Self::scan_unicode_run(input, start, *min, |cp| {
                            is_space_cp(cp) != *neg
                        });
                        sp = end_sp;
                        (cnt, msp)
                    };
                    charge_steps(steps_left, count)?;
                    if count < *min {
                        false
                    } else {
                        if count > *min {
                            let prev = if unicode_utf16 {
                                sp - input.decode_backward(sp, true).1
                            } else {
                                sp - 1
                            };
                            scratch.branch(pc + 1, prev, min_sp)?;
                        }
                        pc += 1;
                        true
                    }
                }
                Op::Digit(neg) => {
                    if !unicode_utf16 {
                        if !reverse {
                            if sp < len && (is_digit(input.unit(sp)) != *neg) {
                                sp += 1;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        } else if sp > 0 && (is_digit(input.unit(sp - 1)) != *neg) {
                            sp -= 1;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else if !reverse {
                        if sp < len {
                            let (cp, w) = input.decode_forward(sp, true);
                            if is_digit_cp(cp) != *neg {
                                sp += w;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else if sp > 0 {
                        let (cp, w) = input.decode_backward(sp, true);
                        if is_digit_cp(cp) != *neg {
                            sp -= w;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
                Op::Word(neg) => {
                    if !unicode_utf16 {
                        if !reverse {
                            if sp < len
                                && (crate::regexp_canon::is_word_cp_mode(
                                    input.unit(sp) as u32,
                                    icase,
                                    unicode,
                                ) != *neg)
                            {
                                sp += 1;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        } else if sp > 0
                            && (crate::regexp_canon::is_word_cp_mode(
                                input.unit(sp - 1) as u32,
                                icase,
                                unicode,
                            ) != *neg)
                        {
                            sp -= 1;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else if !reverse {
                        if sp < len {
                            let (cp, w) = input.decode_forward(sp, true);
                            if crate::regexp_canon::is_word_cp_mode(cp, icase, true) != *neg {
                                sp += w;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else if sp > 0 {
                        let (cp, w) = input.decode_backward(sp, true);
                        if crate::regexp_canon::is_word_cp_mode(cp, icase, true) != *neg {
                            sp -= w;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
                Op::Space(neg) => {
                    if !unicode_utf16 {
                        if !reverse {
                            if sp < len && (is_space(input.unit(sp)) != *neg) {
                                sp += 1;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        } else if sp > 0 && (is_space(input.unit(sp - 1)) != *neg) {
                            sp -= 1;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else if !reverse {
                        if sp < len {
                            let (cp, w) = input.decode_forward(sp, true);
                            if is_space_cp(cp) != *neg {
                                sp += w;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else if sp > 0 {
                        let (cp, w) = input.decode_backward(sp, true);
                        if is_space_cp(cp) != *neg {
                            sp -= w;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
                Op::AnchorStart => {
                    let ok = sp == 0 || (multiline && is_line_term(input.unit(sp - 1)));
                    if ok {
                        pc += 1;
                    }
                    ok
                }
                Op::AnchorEnd => {
                    let ok = sp == len || (multiline && is_line_term(input.unit(sp)));
                    if ok {
                        pc += 1;
                    }
                    ok
                }
                Op::WordBoundary(neg) => {
                    let left_w = sp > 0
                        && crate::regexp_canon::is_word_cp_mode(
                            input.unit(sp - 1) as u32,
                            icase,
                            unicode,
                        );
                    let right_w = sp < len
                        && crate::regexp_canon::is_word_cp_mode(
                            input.unit(sp) as u32,
                            icase,
                            unicode,
                        );
                    let ok = (left_w != right_w) != *neg;
                    if ok {
                        pc += 1;
                    }
                    ok
                }
                Op::Backref(idx) => {
                    let gi = *idx as usize;
                    if gi >= self.num_captures {
                        pc += 1;
                        true
                    } else {
                        let s = scratch.caps[gi * 2];
                        let e = scratch.caps[gi * 2 + 1];
                        if s == UNSET || e == UNSET {
                            pc += 1;
                            true
                        } else {
                            let clen = e - s;
                            charge_steps(steps_left, clen)?;
                            if unicode_utf16 && icase {
                                // @ref LLP 0035#23-exact-ecma-262-222282-canonicalize-sound-charclass-wb-p-and-backref-regexp_unicoders-regexprs-regexp_execrs — astral /iu backref decoding
                                let match_u_span = |cand_start: usize| -> Option<usize> {
                                    let mut a = cand_start;
                                    let mut b = s;
                                    while b < e {
                                        if a >= len {
                                            return None;
                                        }
                                        let (cp_b, wb) = input.decode_forward(b, true);
                                        let (cp_a, wa) = input.decode_forward(a, true);
                                        if crate::regexp_canon::canonicalize_cp(cp_a, true)
                                            != crate::regexp_canon::canonicalize_cp(cp_b, true)
                                        {
                                            return None;
                                        }
                                        a += wa;
                                        b += wb;
                                    }
                                    Some(a)
                                };
                                if !reverse {
                                    if let Some(next_sp) = match_u_span(sp) {
                                        sp = next_sp;
                                        pc += 1;
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    // Walk backward from `sp` matching code points from `e` down to `s`.
                                    let mut a = sp;
                                    let mut b = e;
                                    let mut ok = true;
                                    while b > s {
                                        if a == 0 {
                                            ok = false;
                                            break;
                                        }
                                        let (cp_b, wb) = input.decode_backward(b, true);
                                        let (cp_a, wa) = input.decode_backward(a, true);
                                        if crate::regexp_canon::canonicalize_cp(cp_a, true)
                                            != crate::regexp_canon::canonicalize_cp(cp_b, true)
                                        {
                                            ok = false;
                                            break;
                                        }
                                        a -= wa;
                                        b -= wb;
                                    }
                                    if ok {
                                        sp = a;
                                        pc += 1;
                                        true
                                    } else {
                                        false
                                    }
                                }
                            } else if !reverse {
                                if sp + clen <= len
                                    && (0..clen).all(|k| {
                                        units_eq(input.unit(sp + k), input.unit(s + k), icase, unicode)
                                    })
                                {
                                    sp += clen;
                                    pc += 1;
                                    true
                                } else {
                                    false
                                }
                            } else if sp >= clen
                                && (0..clen).all(|k| {
                                    units_eq(input.unit(sp - clen + k), input.unit(s + k), icase, unicode)
                                })
                            {
                                sp -= clen;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        }
                    }
                }
                Op::Save(slot) => {
                    scratch.captures_mut()[*slot as usize] = sp;
                    pc += 1;
                    true
                }
                Op::ClearCaptures(lo, hi) => {
                    scratch.captures_mut()[*lo as usize * 2..*hi as usize * 2 + 2].fill(UNSET);
                    pc += 1;
                    true
                }
                Op::Jump(target) => {
                    pc = *target;
                    true
                }
                Op::Split(first, second) => {
                    if scratch.bt.len() >= MAX_BT_STACK {
                        return Err(RegExpError::StackOverflow);
                    }
                    // @ref LLP 0003#2 — an immediate failure on the first
                    // alternative would undo its capture, progress and counter writes.
                    // Keep the stack overflow check above and bound the probe.
                    if !reverse {
                        let mut probe = *first;
                        while probe - *first < 4
                            && matches!(
                                ops[probe],
                                Op::Save(_)
                                    | Op::ClearCaptures(_, _)
                                    | Op::MarkProgress(_)
                                    | Op::DecCounter(_)
                            )
                        {
                            probe += 1;
                        }
                        let miss = match &ops[probe] {
                            Op::Class(cid) if !unicode_utf16 => {
                                let hit = sp < len
                                    && self.classes[*cid as usize].matches_mode(
                                        input.unit(sp),
                                        icase,
                                        unicode,
                                    );
                                if hit && probe == *first {
                                    // No preceding writes to replay. Save the original
                                    // position for the second arm before consuming one unit.
                                    scratch.branch(*second, sp, sp)?;
                                    charge_steps(steps_left, 1)?;
                                    sp += 1;
                                    pc = probe + 1;
                                    continue;
                                }
                                !hit
                            }
                            Op::Dot => sp == len || (!dot_all && is_line_term(input.unit(sp))),
                            Op::Lit(u) => {
                                sp == len || !units_eq(input.unit(sp), *u, icase, unicode)
                            }
                            Op::Space(neg) => sp == len || is_space(input.unit(sp)) == *neg,
                            Op::Word(neg) => {
                                sp == len
                                    || crate::regexp_canon::is_word_cp_mode(
                                        u32::from(input.unit(sp)),
                                        icase,
                                        unicode,
                                    ) == *neg
                            }
                            Op::Digit(neg) => sp == len || is_digit(input.unit(sp)) == *neg,
                            // The compiler coalesces only case-sensitive runs of two or more bytes.
                            Op::LitBytes(bytes) => {
                                len - sp < bytes.len() || input.unit(sp) != u16::from(bytes[0])
                            }
                            Op::AnchorStart => {
                                sp != 0 && !(multiline && is_line_term(input.unit(sp - 1)))
                            }
                            Op::AnchorEnd => {
                                sp != len && !(multiline && is_line_term(input.unit(sp)))
                            }
                            _ => false,
                        };
                        if miss {
                            charge_steps(steps_left, probe - *first + 1)?;
                            pc = *second;
                            continue;
                        }
                    }
                    scratch.branch(*second, sp, sp)?;
                    pc = *first;
                    true
                }
                Op::MarkProgress(slot) => {
                    *scratch.progress_mut(*slot as usize) = sp;
                    pc += 1;
                    true
                }
                Op::CheckProgress(slot) => {
                    if scratch.prog[*slot as usize] == sp {
                        false
                    } else {
                        pc += 1;
                        true
                    }
                }
                Op::SetCounter(slot, val) => {
                    *scratch.progress_mut(*slot as usize) = *val;
                    pc += 1;
                    true
                }
                Op::DecCounter(slot) => {
                    *scratch.progress_mut(*slot as usize) -= 1;
                    pc += 1;
                    true
                }
                Op::DecAndJnz(slot, target) => {
                    let v = scratch.prog[*slot as usize] - 1;
                    *scratch.progress_mut(*slot as usize) = v;
                    pc = if v > 0 { *target } else { pc + 1 };
                    true
                }
                Op::JZero(slot, target) => {
                    pc = if scratch.prog[*slot as usize] == 0 { *target } else { pc + 1 };
                    true
                }
                Op::Lookaround(sub_id, positive, behind) => {
                    let sub = &self.sub_progs[*sub_id as usize];
                    // @ref LLP 0003#2 — these assertions cannot write captures.
                    // Existing single-atom lookahead costs one even on success.
                    // Lookbehind and alternation also owe Match on success.
                    let pos = if *behind { sp.wrapping_sub(1) } else { sp };
                    let quick = if !unicode_utf16 {
                        let literal = |u| pos < len && units_eq(input.unit(pos), u, icase, unicode);
                        let class = |id: u16| {
                            pos < len
                                && self.classes[id as usize].matches_mode(
                                    input.unit(pos),
                                    icase,
                                    unicode,
                                )
                        };
                        let atom = |hit| (hit, 1 + usize::from(*behind && hit));
                        match sub.ops.as_slice() {
                            [Op::Lit(u), Op::Match] => Some(atom(literal(*u))),
                            [Op::Class(id), Op::Match] => Some(atom(class(*id))),
                            [
                                Op::Split(1, 3),
                                Op::Class(id),
                                Op::Jump(4),
                                Op::Lit(u),
                                Op::Match,
                            ] => {
                                // Split, class, then either jump or literal.
                                let hit = class(*id) || literal(*u);
                                Some((hit, 3 + usize::from(hit)))
                            }
                            _ if !*behind => self
                                .assertion_miss(&sub.ops, input, sp)
                                .map(|cost| (false, cost)),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    let hit = if let Some((hit, cost)) = quick {
                        charge_steps(steps_left, cost)?;
                        hit
                    } else {
                        let mut sub_s = scratch.sub_pool.take().unwrap_or_default();
                        sub_s.prepare(cap_len, prog_len);
                        sub_s.caps.copy_from_slice(&scratch.caps);
                        let res = self.exec_ops(&sub.ops, input, sp, *behind, &mut sub_s, steps_left);
                        if *positive && matches!(res, Ok(true)) {
                            scratch.captures_mut().copy_from_slice(&sub_s.caps);
                        }
                        scratch.sub_pool = Some(sub_s);
                        res?
                    };
                    if hit == *positive {
                        pc += 1;
                        true
                    } else {
                        false
                    }
                }
            };

            if !matched {
                let Some(entry) = scratch.bt.last_mut() else {
                    return Ok(false);
                };
                pc = entry.pc;
                sp = entry.sp;
                if entry.caps_off != scratch.bt_caps.len() {
                    scratch
                        .caps
                        .copy_from_slice(&scratch.bt_caps[entry.caps_off..]);
                    scratch.bt_caps.truncate(entry.caps_off);
                }
                if entry.prog_off != scratch.bt_prog.len() {
                    let saved = &scratch.bt_prog[entry.prog_off..];
                    if saved.len() == 2 && scratch.prog.len() > 2 {
                        scratch.prog[saved[0]] = saved[1];
                    } else {
                        scratch.prog.copy_from_slice(saved);
                    }
                    scratch.bt_prog.truncate(entry.prog_off);
                }
                if sp > entry.sp_min {
                    entry.sp -= if unicode_utf16 {
                        input.decode_backward(sp, true).1
                    } else {
                        1
                    };
                } else {
                    scratch.bt.pop();
                }
            }
        }
    }
}

#[inline(always)]
pub(crate) fn charge_steps(steps_left: &mut usize, units: usize) -> Result<(), RegExpError> {
    if units > *steps_left {
        *steps_left = 0;
        return Err(RegExpError::BudgetExceeded);
    }
    *steps_left -= units;
    Ok(())
}

#[cfg(test)]
#[path = "regexp_exec_tests.rs"]
mod tests;
