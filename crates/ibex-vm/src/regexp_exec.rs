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
    is_digit, is_digit_cp, is_line_term, is_line_term_cp, is_space, is_space_cp, is_word,
    is_word_cp, units_eq,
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
enum BtEntry {
    Branch {
        pc: usize,
        sp: usize,
        caps_off: usize,
        prog_off: usize,
    },
    Range {
        pc: usize,
        sp_cur: usize,
        sp_min: usize,
        caps_off: usize,
        prog_off: usize,
    },
}

#[derive(Default)]
pub(crate) struct ExecScratch {
    pub(crate) caps: Vec<usize>,
    pub(crate) prog: Vec<usize>,
    bt: Vec<BtEntry>,
    bt_caps: Vec<usize>,
    bt_prog: Vec<usize>,
    sub_pool: Option<Box<ExecScratch>>,
    #[cfg(feature = "jit")]
    costs: TrialCosts,
    #[cfg(feature = "jit")]
    pub(crate) scans: crate::jit_rt::regexp_scan::ScanCosts,
}

// @ref LLP 0003#2 — retain the charge and, for indexed exec, the end.
// Neither the immutable subject nor any match is rooted.
#[cfg(feature = "jit")]
#[derive(Default)]
struct TrialCosts {
    epoch: u64,
    seen: u8,
    evictions: u8,
    scattered: bool,
    entries: Box<[[u64; 2]]>,
}

#[cfg(feature = "jit")]
#[derive(Clone, Copy)]
pub(crate) enum Trial {
    Exec,
    Replace,
    Split,
    ExecAt,
}

#[cfg(feature = "jit")]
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

#[cfg(feature = "jit")]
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

#[cfg(feature = "jit")]
pub(crate) const TRIAL_MIN_HEAP: usize = 64 * 1024 * 1024;

#[cfg(feature = "jit")]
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
        static SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *SKIP.get_or_init(|| std::env::var_os("IBEX_JIT_NO_TRIAL_REPLAY").is_some()) {
            return None;
        }
        let c = &self.costs;
        if c.epoch != heap.major_gcs || c.entries.is_empty() || program > u16::MAX as u32 {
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
    pub(crate) fn new(num_cap_slots: usize, num_prog_slots: usize) -> Self {
        Self {
            caps: vec![UNSET; num_cap_slots],
            prog: vec![UNSET; num_prog_slots],
            bt: Vec::with_capacity(32),
            bt_caps: Vec::with_capacity(num_cap_slots * 8),
            bt_prog: Vec::with_capacity(num_prog_slots * 8),
            sub_pool: None,
            #[cfg(feature = "jit")]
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
        #[cfg(feature = "jit")]
        {
            self.costs = TrialCosts::default();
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
                Op::Class(cid) => {
                    let cc = &self.classes[*cid as usize];
                    if !unicode_utf16 {
                        if !reverse {
                            if sp < len && cc.matches(input.unit(sp), icase) {
                                sp += 1;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        } else if sp > 0 && cc.matches(input.unit(sp - 1), icase) {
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
                        sp = self.scan_class_run(*cid, input, start, icase);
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
                        sp = self.scan_class_run(*cid, input, start, icase);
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
                            push_range(scratch, pc + 1, prev, min_sp)?;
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
                            push_range(scratch, pc + 1, prev, min_sp)?;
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
                            push_range(scratch, pc + 1, prev, min_sp)?;
                        }
                        pc += 1;
                        true
                    }
                }
                Op::GreedyWord(neg, min) => {
                    let start = sp;
                    let (count, min_sp) = if !unicode_utf16 {
                        while sp < len && (is_word(input.unit(sp)) != *neg) {
                            sp += 1;
                        }
                        (sp - start, start + *min)
                    } else {
                        let (end_sp, cnt, msp) = Self::scan_unicode_run(input, start, *min, |cp| {
                            is_word_cp(cp) != *neg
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
                            push_range(scratch, pc + 1, prev, min_sp)?;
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
                            push_range(scratch, pc + 1, prev, min_sp)?;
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
                            if sp < len && (is_word(input.unit(sp)) != *neg) {
                                sp += 1;
                                pc += 1;
                                true
                            } else {
                                false
                            }
                        } else if sp > 0 && (is_word(input.unit(sp - 1)) != *neg) {
                            sp -= 1;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    } else if !reverse {
                        if sp < len {
                            let (cp, w) = input.decode_forward(sp, true);
                            if is_word_cp(cp) != *neg {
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
                        if is_word_cp(cp) != *neg {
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
                    let left_w = sp > 0 && is_word(input.unit(sp - 1));
                    let right_w = sp < len && is_word(input.unit(sp));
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
                            if !reverse {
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
                    scratch.caps[*slot as usize] = sp;
                    pc += 1;
                    true
                }
                Op::ClearCaptures(lo, hi) => {
                    for g in (*lo as usize)..=(*hi as usize) {
                        scratch.caps[g * 2] = UNSET;
                        scratch.caps[g * 2 + 1] = UNSET;
                    }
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
                    // alternative would undo its capture and progress writes.
                    // Keep the stack overflow check above and bound the probe.
                    if !reverse {
                        let mut probe = *first;
                        while probe - *first < 4
                            && matches!(
                                ops[probe],
                                Op::Save(_) | Op::ClearCaptures(_, _) | Op::MarkProgress(_)
                            )
                        {
                            probe += 1;
                        }
                        let miss = match &ops[probe] {
                            Op::Lit(u) => {
                                sp == len || !units_eq(input.unit(sp), *u, icase, unicode)
                            }
                            Op::Space(neg) => sp == len || is_space(input.unit(sp)) == *neg,
                            Op::Word(neg) => sp == len || is_word(input.unit(sp)) == *neg,
                            Op::Digit(neg) => sp == len || is_digit(input.unit(sp)) == *neg,
                            // The compiler coalesces only case-sensitive runs of two or more bytes.
                            Op::LitBytes(bytes) => {
                                len - sp < bytes.len() || input.unit(sp) != u16::from(bytes[0])
                            }
                            Op::AnchorStart => {
                                sp != 0 && !(multiline && is_line_term(input.unit(sp - 1)))
                            }
                            _ => false,
                        };
                        if miss {
                            charge_steps(steps_left, probe - *first + 1)?;
                            pc = *second;
                            continue;
                        }
                    }
                    let caps_off = scratch.bt_caps.len();
                    let prog_off = scratch.bt_prog.len();
                    scratch.bt_caps.extend_from_slice(&scratch.caps);
                    scratch.bt_prog.extend_from_slice(&scratch.prog);
                    scratch.bt.push(BtEntry::Branch {
                        pc: *second,
                        sp,
                        caps_off,
                        prog_off,
                    });
                    pc = *first;
                    true
                }
                Op::MarkProgress(slot) => {
                    scratch.prog[*slot as usize] = sp;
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
                    scratch.prog[*slot as usize] = *val;
                    pc += 1;
                    true
                }
                Op::DecCounter(slot) => {
                    scratch.prog[*slot as usize] -= 1;
                    pc += 1;
                    true
                }
                Op::DecAndJnz(slot, target) => {
                    let v = scratch.prog[*slot as usize] - 1;
                    scratch.prog[*slot as usize] = v;
                    pc = if v > 0 { *target } else { pc + 1 };
                    true
                }
                Op::JZero(slot, target) => {
                    pc = if scratch.prog[*slot as usize] == 0 { *target } else { pc + 1 };
                    true
                }
                Op::Lookaround(sub_id, positive, behind) => {
                    let sub = &self.sub_progs[*sub_id as usize];
                    if !*behind && !unicode_utf16 && sub.ops.len() == 2 && matches!(sub.ops[1], Op::Match) {
                        let quick = match sub.ops[0] {
                            Op::Lit(u) => Some(sp < len && units_eq(input.unit(sp), u, icase, unicode)),
                            Op::Class(cid) => Some(sp < len && self.classes[cid as usize].matches(input.unit(sp), icase)),
                            _ => None,
                        };
                        if let Some(hit) = quick {
                            if *steps_left == 0 { return Err(RegExpError::BudgetExceeded); }
                            *steps_left -= 1;
                            if hit == *positive { pc += 1; true } else { false }
                        } else {
                            let mut sub_s = scratch.sub_pool.take().unwrap_or_default();
                            sub_s.prepare(cap_len, prog_len);
                            sub_s.caps.copy_from_slice(&scratch.caps);
                            let res = self.exec_ops(&sub.ops, input, sp, false, &mut sub_s, steps_left);
                            let hit = match res {
                                Ok(h) => { if h && *positive { scratch.caps.copy_from_slice(&sub_s.caps); } scratch.sub_pool = Some(sub_s); h }
                                Err(e) => { scratch.sub_pool = Some(sub_s); return Err(e); }
                            };
                            if hit == *positive { pc += 1; true } else { false }
                        }
                    } else {
                        let mut sub_s = scratch.sub_pool.take().unwrap_or_default();
                        sub_s.prepare(cap_len, prog_len);
                        sub_s.caps.copy_from_slice(&scratch.caps);
                        let res = self.exec_ops(&sub.ops, input, sp, *behind, &mut sub_s, steps_left);
                        let hit = match res {
                            Ok(h) => { if h && *positive { scratch.caps.copy_from_slice(&sub_s.caps); } scratch.sub_pool = Some(sub_s); h }
                            Err(e) => { scratch.sub_pool = Some(sub_s); return Err(e); }
                        };
                        if hit == *positive { pc += 1; true } else { false }
                    }
                }
            };

            if !matched {
                if let Some(entry) = scratch.bt.pop() {
                    match entry {
                        BtEntry::Branch {
                            pc: bpc,
                            sp: bsp,
                            caps_off,
                            prog_off,
                        } => {
                            pc = bpc;
                            sp = bsp;
                            scratch
                                .caps
                                .copy_from_slice(&scratch.bt_caps[caps_off..caps_off + cap_len]);
                            scratch
                                .prog
                                .copy_from_slice(&scratch.bt_prog[prog_off..prog_off + prog_len]);
                            scratch.bt_caps.truncate(caps_off);
                            scratch.bt_prog.truncate(prog_off);
                        }
                        BtEntry::Range {
                            pc: bpc,
                            sp_cur,
                            sp_min,
                            caps_off,
                            prog_off,
                        } => {
                            pc = bpc;
                            sp = sp_cur;
                            scratch
                                .caps
                                .copy_from_slice(&scratch.bt_caps[caps_off..caps_off + cap_len]);
                            scratch
                                .prog
                                .copy_from_slice(&scratch.bt_prog[prog_off..prog_off + prog_len]);
                            if sp_cur > sp_min {
                                let next_sp = if unicode_utf16 {
                                    sp_cur - input.decode_backward(sp_cur, true).1
                                } else {
                                    sp_cur - 1
                                };
                                scratch.bt.push(BtEntry::Range {
                                    pc: bpc,
                                    sp_cur: next_sp,
                                    sp_min,
                                    caps_off,
                                    prog_off,
                                });
                            } else {
                                scratch.bt_caps.truncate(caps_off);
                                scratch.bt_prog.truncate(prog_off);
                            }
                        }
                    }
                } else {
                    return Ok(false);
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

#[inline(always)]
fn push_range(
    scratch: &mut ExecScratch,
    pc: usize,
    sp_cur: usize,
    sp_min: usize,
) -> Result<(), RegExpError> {
    if scratch.bt.len() >= MAX_BT_STACK {
        return Err(RegExpError::StackOverflow);
    }
    let caps_off = scratch.bt_caps.len();
    let prog_off = scratch.bt_prog.len();
    scratch.bt_caps.extend_from_slice(&scratch.caps);
    scratch.bt_prog.extend_from_slice(&scratch.prog);
    scratch.bt.push(BtEntry::Range {
        pc,
        sp_cur,
        sp_min,
        caps_off,
        prog_off,
    });
    Ok(())
}

#[test]
fn rejected_alternative_restores_captures_and_charges_the_first_atom() {
    let re = crate::regexp::compile_regexp("(a)?b", FLAG_I).unwrap();
    // Only the failing arm clears the previously saved capture and progress.
    let ops = [
        Op::Save(0),
        Op::Split(2, 7),
        Op::MarkProgress(0),
        Op::ClearCaptures(1, 1),
        Op::Save(2),
        Op::Lit(b'a' as u16),
        Op::Save(3),
        Op::Lit(b'b' as u16),
        Op::Save(1),
        Op::Match,
    ];
    for (bytes, cost, saved) in [(b"b".as_slice(), 9, 1), (b"Ab".as_slice(), 10, 0)] {
        for budget in 0..=cost + 1 {
            let mut state = ExecScratch::new(4, 1);
            state.caps[2..].copy_from_slice(&[1, 1]);
            state.prog[0] = 1;
            let mut left = budget;
            let hit = re.exec_ops(
                &ops,
                RegExpInput::Latin1(bytes),
                0,
                false,
                &mut state,
                &mut left,
            );
            if budget < cost {
                assert!(matches!(hit, Err(RegExpError::BudgetExceeded)));
                assert_eq!(left, 0);
            } else {
                assert!(hit.unwrap());
                assert_eq!(left, budget - cost);
                assert_eq!(state.caps, [0, bytes.len(), saved, 1]);
                assert_eq!(state.prog[0], saved);
            }
        }
    }
}

#[test]
fn shorthand_alternatives_preserve_retries_and_charges() {
    // All three initial tests fail on an astral non-word character. The
    // negations fail on a matching ASCII character and at end of input.
    for (atom, byte) in [('s', ' '), ('d', '5'), ('w', 'x')] {
        for (c, text) in [(atom, "😀".to_owned()), (atom.to_ascii_uppercase(), byte.to_string())] {
            let source = format!(r"(\{c})?(.?)");
            let re = crate::regexp::compile_regexp(&source, FLAG_U).unwrap();
            let bytes: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let input = RegExpInput::Utf16(&bytes);
            for start in [0, input.len()] {
                let mut s = ExecScratch::new(6, re.num_progress_slots);
                let mut steps = 100;
                assert!(re.exec_ops(&re.ops, input, start, false, &mut s, &mut steps).unwrap());
                assert_eq!(&s.caps[2..], &[UNSET, UNSET, start, input.len()]);
                let mut short = 99 - steps;
                s.reset();
                assert!(matches!(
                    re.exec_ops(&re.ops, input, start, false, &mut s, &mut short),
                    Err(RegExpError::BudgetExceeded)
                ));
                assert_eq!(short, 0);
            }
        }
    }
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn unread_trials_use_an_alternate_bucket_after_warmup() {
    use crate::{Vm, VmConfig};
    use ibex_value::Value;
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    let ptr = vm.alloc_str("subject").unwrap();
    let root = vm.push_root(Value::from_string(ptr));
    vm.collect_minor().unwrap();
    let ptr = vm.root_at(root).as_ptr().unwrap();
    let mut scratch = ExecScratch::default();
    let trial = |scratch: &mut ExecScratch, id, result| {
        scratch.trial_cost(&vm.heap, id, ptr, Trial::Exec, |_| result)
    };
    for _ in 0..80 {
        assert_eq!(trial(&mut scratch, 0, Some(1)), Some(1));
    }
    assert!(scratch.costs.entries.is_empty());
    let mut small = TrialCosts::default();
    small.allocate();
    let buckets = |id: u32| small.buckets((u64::from(id) << 32) | u64::from(ptr.raw()));
    let first = buckets(0).0;
    let mut others = (1..=u32::from(u16::MAX)).filter(|&id| {
        let (a, b) = buckets(id);
        a == first && b != first
    });
    let second = others.next().unwrap();
    let third = others.next().unwrap();
    for _ in 0..80 {
        assert_eq!(trial(&mut scratch, 0, Some(80)), Some(80));
    }
    assert_eq!(trial(&mut scratch, second, Some(24)), Some(24));
    assert_eq!(trial(&mut scratch, third, Some(2)), Some(2));
    if std::env::var_os("IBEX_JIT_NO_TRIAL_COSTS").is_none()
        && std::env::var_os("IBEX_JIT_NO_TRIAL_ALTERNATE").is_none()
    {
        for (id, cost) in [(0, 80), (second, 24), (third, 2)] {
            assert_eq!(trial(&mut scratch, id, None), Some(cost));
        }
    }
    vm.pop_roots(root);
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn indexed_trials_encode_only_exact_ends_and_charges() {
    use crate::regexp_es2024::TRIAL_STEPS;
    for cost in [0, 7, 8, 511, 512, TRIAL_STEPS] {
        assert_eq!(ExecScratch::pack_indexed(0, cost), Some(cost));
        assert_eq!(ExecScratch::unpack_indexed(cost), (0, cost));
        for end in [1, 63, 64, TRIAL_STEPS] {
            let entry = ExecScratch::pack_indexed(end, cost);
            if end < 64 && cost < 512 && std::env::var_os("IBEX_JIT_NO_TRIAL_END").is_none() {
                assert_eq!(ExecScratch::unpack_indexed(entry.unwrap()), (end, cost));
            } else {
                assert!(entry.is_none());
            }
        }
    }
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn unread_trial_growth_keeps_exact_keys_until_major_gc() {
    use crate::{Vm, VmConfig};
    use ibex_value::Value;
    if [
        "IBEX_JIT_NO_TRIAL_COSTS",
        "IBEX_JIT_NO_TRIAL_ALTERNATE",
        "IBEX_JIT_NO_TRIAL_GROW",
        "IBEX_JIT_NO_TRIAL_REPLAY",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some())
    {
        return;
    }
    let mut vm = Vm::new(VmConfig {
        max_heap_bytes: 2 * TRIAL_MIN_HEAP,
        ..VmConfig::default()
    })
    .unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    let ptr = vm.alloc_str("subject").unwrap();
    let root = vm.push_root(Value::from_string(ptr));
    vm.collect_minor().unwrap();
    let ptr = vm.root_at(root).as_ptr().unwrap();
    let mut s = ExecScratch::default();
    let hi = u32::from(u16::MAX);
    for _ in 0..64 {
        s.trial_cost(&vm.heap, hi, ptr, Trial::Exec, |_| Some(200));
    }
    assert_eq!(s.costs.entries.len(), TrialCosts::BUCKETS);
    for id in 0..(2 * TrialCosts::BUCKETS + usize::from(TrialCosts::GROW_AFTER)) as u32 {
        s.trial_cost(&vm.heap, id, ptr, Trial::Exec, |_| Some(8));
    }
    assert_eq!(s.costs.entries.len(), 2 * TrialCosts::BUCKETS);
    assert_eq!(s.cached_cost(&vm.heap, hi, ptr, Trial::Exec), Some(200));
    assert_eq!(s.cached_cost(&vm.heap, hi, ptr, Trial::Replace), None);
    assert_eq!(s.cached_cost(&vm.heap, hi + 1, ptr, Trial::Exec), None);
    vm.collect_major().unwrap();
    assert_eq!(s.cached_cost(&vm.heap, hi, ptr, Trial::Exec), None);
    let live = vm.root_at(root).as_ptr().unwrap();
    assert_eq!(
        s.trial_cost(&vm.heap, hi, live, Trial::Exec, |_| Some(17)),
        Some(17)
    );
    assert_eq!(s.cached_cost(&vm.heap, hi, live, Trial::Exec), Some(17));
    vm.pop_roots(root);
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn trial_growth_hashes_the_subject_without_the_occupancy_bit() {
    if std::env::var_os("IBEX_JIT_NO_TRIAL_GROW").is_some() {
        return;
    }
    let mut table = TrialCosts {
        entries: vec![[0, 0]; TrialCosts::BUCKETS].into_boxed_slice(),
        scattered: true,
        ..Default::default()
    };
    let subject = ibex_value::HeapPtr32::new(0x10000);
    let key = TrialCosts::key(0, subject, Trial::Exec);
    let before = table.buckets(key).0;
    TrialCosts::insert(&mut table.entries[before], key);
    table.grow();
    assert_eq!(table.entries.len(), 2 * TrialCosts::BUCKETS);
    assert_eq!(table.lookup(table.buckets(key).0, key), Some(0));
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn trial_buckets_match_only_full_keys_across_local_ranges() {
    use ibex_value::HeapPtr32;

    for count in [TrialCosts::BUCKETS, TrialCosts::BUCKETS * 2] {
        let mut table = TrialCosts {
            entries: vec![[0, 0]; count].into_boxed_slice(),
            ..Default::default()
        };
        let subject = HeapPtr32::new(0x10000);
        let zero_cost = TrialCosts::key(0, subject, Trial::Exec);
        let bucket = table.buckets(zero_cost).0;
        assert_eq!(table.lookup(bucket, 0), None);
        assert_eq!(table.lookup(bucket, zero_cost), None);
        TrialCosts::insert(&mut table.entries[bucket], zero_cost);
        assert_eq!(table.lookup(bucket, zero_cost), Some(0));
        assert_eq!(table.lookup(bucket, 0), None);
        let key = TrialCosts::key(11, subject, Trial::Exec);
        let neighbor = TrialCosts::key(11, HeapPtr32::new(subject.raw() + 8), Trial::Exec);
        let wrapped = TrialCosts::key(
            11, HeapPtr32::new(subject.raw() + 32 * count as u32), Trial::Exec,
        );
        let other = TrialCosts::key(11, subject, Trial::Replace);
        let index = table.buckets(key).0;
        assert_eq!(table.buckets(neighbor).0, index);
        assert_eq!(table.buckets(wrapped).0, index);
        assert_ne!(table.buckets(other).0, index);
        TrialCosts::insert(&mut table.entries[index], key | (1 << 48));
        TrialCosts::insert(&mut table.entries[index], neighbor | (9 << 48));
        assert_eq!(table.lookup(index, key), Some(1));
        assert_eq!(table.lookup(index, neighbor), Some(9));
        assert_eq!(table.lookup(index, wrapped), None);
        assert_eq!(table.lookup(index, other), None);
    }
}
