//! @ref LLP 0029#3.3 — place frequently executed native paths together using
//! a bounded sample. Keep the entry at offset zero and relocate both branch
//! outcomes, local calls, recovery entries and literals before publication.
use std::cmp::Reverse;

const BLOCK_STRIDE: usize = 16;

pub(crate) const MIN_HOT: usize = 8 * 1024;
pub(crate) const MAX_CODE: usize = 512 * 1024;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Relocation {
    Relative32 {
        patch: usize,
        target: usize,
    },
    Branch {
        start: usize,
        end: usize,
        condition: Option<u8>,
        target: usize,
    },
}
impl Relocation {
    fn from_fixup_operand(bytes: &[u8], source: usize, target: usize) -> Option<Self> {
        let start = source.checked_sub(1)?;
        let condition = match *bytes.get(start)? {
            0xeb => None,
            opcode @ 0x70..=0x7f => Some(opcode - 0x70),
            _ => return None,
        };
        Some(Self::Branch {
            start,
            end: source + 1,
            condition,
            target,
        })
    }
    pub(super) fn from_fixup(
        bytes: &[u8],
        source: usize,
        kind: super::FixupKind,
        target: usize,
    ) -> Option<Self> {
        use super::FixupKind::*;
        match kind {
            X86Rel32 => Some(Self::Relative32 {
                patch: source,
                target,
            }),
            X86Jmp => Some(Self::Branch {
                start: source.checked_sub(1)?,
                end: source + 4,
                condition: None,
                target,
            }),
            X86Jcc(cc) => Some(Self::Branch {
                start: source.checked_sub(2)?,
                end: source + 4,
                condition: Some(cc as u8),
                target,
            }),
            X86Rel8 => Self::from_fixup_operand(bytes, source, target),
            X86Shared8 => {
                let actual = (source + 1).checked_add_signed(*bytes.get(source)? as i8 as isize)?;
                Self::from_fixup_operand(bytes, source, actual)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum End {
    Fall,
    Stop,
    Jump(usize),
    Conditional(u8, usize),
}
#[derive(Clone, Copy, Debug)]
struct Block {
    start: usize,
    copy_end: usize,
    end: usize,
    ending: End,
}
#[derive(Clone, Debug)]
pub(crate) struct Plan {
    hot: usize,
    blocks: Vec<Block>,
    relative: Vec<(usize, usize)>,
}

impl Plan {
    pub(crate) fn from_code(
        bytes: &[u8],
        hot: usize,
        relocations: &[Relocation],
        stops: &[usize],
    ) -> Option<Self> {
        if hot == 0 || hot > bytes.len() {
            return None;
        }
        let mut starts = vec![0, hot];
        let mut ends = Vec::new();
        let mut relative = Vec::new();
        for &end in stops {
            if end == 0 || end > hot {
                return None;
            }
            starts.push(end);
            ends.push((end, end, End::Stop));
        }
        for &relocation in relocations {
            let target = match relocation {
                Relocation::Relative32 { patch, target } => {
                    let end = patch.checked_add(4)?;
                    if end > bytes.len() {
                        return None;
                    }
                    if target < hot && (patch == 0 || bytes[patch - 1] != 0xe8) {
                        return None;
                    }
                    relative.push((patch, target));
                    target
                }
                Relocation::Branch {
                    start,
                    end,
                    condition,
                    target,
                } if start < hot => {
                    if start >= end || end > hot || condition.is_some_and(|x| x > 15) {
                        return None;
                    }
                    starts.push(end);
                    let ending = match condition {
                        Some(c) => End::Conditional(c, target),
                        None => End::Jump(target),
                    };
                    ends.push((end, start, ending));
                    target
                }
                Relocation::Branch {
                    start, end, target, ..
                } => {
                    // Only the hot section has short encodings. Far transfers
                    // retain their original instructions and rel32 operands.
                    if !(5..=6).contains(&end.checked_sub(start)?) || end > bytes.len() {
                        return None;
                    }
                    relative.push((end - 4, target));
                    target
                }
            };
            if target > bytes.len() {
                return None;
            }
            if target < hot {
                starts.push(target)
            }
        }
        starts.sort_unstable();
        starts.dedup();
        ends.sort_unstable_by_key(|e| e.0);
        let mut ends = ends.into_iter().peekable();
        let mut blocks = Vec::with_capacity(starts.len() - 1);
        for span in starts.windows(2) {
            let (start, end) = (span[0], span[1]);
            let (copy_end, ending) = if ends.peek().is_some_and(|e| e.0 == end) {
                let (_, p, t) = ends.next()?;
                if ends.peek().is_some_and(|e| e.0 <= end) {
                    return None;
                }
                (p, t)
            } else {
                (end, End::Fall)
            };
            if copy_end < start {
                return None;
            }
            blocks.push(Block {
                start,
                copy_end,
                end,
                ending,
            });
        }
        Some(Self {
            hot,
            blocks,
            relative,
        })
    }

    pub(crate) fn offsets(&self) -> impl Iterator<Item = usize> + '_ {
        self.blocks.iter().map(|b| b.start)
    }

    // @ref LLP 0029#3.3 — resolve repeated original offsets within one small bucket.
    fn block_index(&self, enabled: bool) -> Vec<u32> {
        // The extra table is temporary and bounded to eight bytes per block.
        if !enabled
            || self.hot > MAX_CODE
            || self.blocks.len() < 64
            || self.hot.div_ceil(BLOCK_STRIDE) > 2 * self.blocks.len()
        {
            return Vec::new();
        }
        let mut block = 0;
        (0..self.hot)
            .step_by(BLOCK_STRIDE)
            .map(|p| {
                while block + 1 < self.blocks.len() && self.blocks[block + 1].start <= p {
                    block += 1;
                }
                // Every block covers at least one byte, and hot is bounded by MAX_CODE.
                block as u32
            })
            .collect()
    }

    fn containing(&self, offset: usize, index: &[u32]) -> Option<usize> {
        if offset >= self.hot {
            return None;
        }
        if index.is_empty() {
            return self
                .blocks
                .partition_point(|b| b.start <= offset)
                .checked_sub(1);
        }
        let mut block = index[offset / BLOCK_STRIDE] as usize;
        while block + 1 < self.blocks.len() && self.blocks[block + 1].start <= offset {
            block += 1;
        }
        Some(block)
    }

    fn block(&self, offset: usize, index: &[u32]) -> Option<usize> {
        if offset >= self.hot {
            return None;
        }
        if index.is_empty() {
            return self.blocks.binary_search_by_key(&offset, |b| b.start).ok();
        }
        let block = self.containing(offset, index)?;
        (self.blocks[block].start == offset).then_some(block)
    }

    // Reconstruct edge traffic from entry counters. Exact observations on a
    // single-predecessor successor determine both arms of a conditional.
    fn order(&self, counts: &[u32], index: &[u32], sort_weights: bool) -> Option<Vec<usize>> {
        let block_count = self.blocks.len();
        if counts.len() != block_count {
            return None;
        }
        // A stable weight sort benefits from recurring frequencies. Probe at
        // most 64 bytes of counters before choosing it over the tuple sort.
        let sample = &counts[..block_count.min(16)];
        let sort_weights = sort_weights && sample.windows(2).any(|pair| pair[0] == pair[1]);
        let mut predecessors = vec![0usize; block_count];
        let mut destinations = Vec::with_capacity(block_count);
        // Cold branches and local calls can enter a hot block without going
        // through a hot predecessor. The function entry is also public.
        predecessors[0] = 1;
        for &(_, target) in &self.relative {
            if let Some(block) = self.block(target, index) {
                predecessors[block] += 1;
            }
        }
        for (i, b) in self.blocks.iter().enumerate() {
            let fall = matches!(b.ending, End::Conditional(..) | End::Fall)
                .then_some(i + 1)
                .filter(|&successor| successor < block_count);
            let jump = match b.ending {
                End::Conditional(_, d) | End::Jump(d) => self.block(d, index),
                _ => None,
            };
            for next in [fall, jump].into_iter().flatten() {
                predecessors[next] += 1;
            }
            destinations.push((fall, jump));
        }
        let mut edges = Vec::new();
        for (i, &(fall, jump)) in destinations.iter().enumerate() {
            let visits = counts[i];
            if sort_weights && visits == 0 {
                continue;
            }
            let fall_count = match (self.blocks[i].ending, fall, jump) {
                (End::Conditional(..), Some(fallthrough), _) if predecessors[fallthrough] == 1 => {
                    visits.min(counts[fallthrough])
                }
                (End::Conditional(..), _, Some(successor)) if predecessors[successor] == 1 => {
                    visits.saturating_sub(counts[successor])
                }
                (End::Conditional(..), Some(fallthrough), _) => visits.min(counts[fallthrough]),
                (_, Some(_), _) => visits,
                _ => 0,
            };
            let jump_count = visits - fall_count;
            let mut successors = [(fall, fall_count), (jump, jump_count)];
            // @ref LLP 0029#3.3 — sources arrive in order. Visit equal-weight
            // successors by destination before the stable sort by weight.
            if sort_weights && fall_count == jump_count && jump < fall {
                successors.swap(0, 1);
            }
            for (target, weight) in successors {
                if let Some(target) = target
                    && weight > 0
                {
                    edges.push((Reverse(weight), i, target));
                }
            }
        }
        if sort_weights {
            edges.sort_by_key(|edge| edge.0);
        } else {
            edges.sort_unstable();
        }
        let mut head = (0..block_count).collect::<Vec<_>>();
        let mut tail = head.clone();
        let mut next = vec![None; block_count];
        // Joining needs only the endpoints and links, even for long traces.
        for (_, a, b) in edges {
            if b == 0 || next[a].is_some() || head[b] != b {
                continue;
            }
            let first = head[a];
            if first == b {
                continue;
            }
            next[a] = Some(b);
            let last = tail[b];
            tail[first] = last;
            head[b] = first;
            head[last] = first;
        }
        let mut groups = Vec::new();
        let mut cold = Vec::new();
        for (i, &h) in head.iter().enumerate() {
            if i != h {
                continue;
            }
            // Zero-weight singleton groups follow every positive density
            // in their original index order. The public entry stays first.
            if sort_weights && i != 0 && counts[i] == 0 && next[i].is_none() {
                cold.push(i);
                continue;
            }
            let mut size = 0u64;
            let mut total = 0u64;
            let mut p = Some(i);
            while let Some(k) = p {
                let b = self.blocks[k];
                let len = (b.end - b.start) as u64;
                size += len;
                total += u64::from(counts[k]) * len;
                p = next[k];
            }
            groups.push((i, total, size));
        }
        groups.sort_by(|&(a, wa, sa), &(b, wb, sb)| {
            (b == 0)
                .cmp(&(a == 0))
                .then_with(|| {
                    (u128::from(wb) * u128::from(sa)).cmp(&(u128::from(wa) * u128::from(sb)))
                })
                .then_with(|| a.cmp(&b))
        });
        let mut order = Vec::with_capacity(block_count);
        for (start, _, _) in groups {
            let mut p = Some(start);
            while let Some(i) = p {
                order.push(i);
                p = next[i];
            }
        }
        order.extend(cold);
        (order.len() == block_count && order.first() == Some(&0)).then_some(order)
    }

    // Prefer long contiguous paths over improving the unlikely side of a guard.
    pub(crate) fn place(&self, bytes: &[u8], counts: &[u32]) -> Option<Vec<u8>> {
        let index = self.block_index(std::env::var_os("IBEX_JIT_NO_LAYOUT_INDEX").is_none());
        self.place_with(bytes, counts, &index)
    }

    fn place_with(&self, bytes: &[u8], counts: &[u32], index: &[u32]) -> Option<Vec<u8>> {
        let sort_weights = std::env::var_os("IBEX_JIT_NO_WEIGHT_SORT").is_none();
        let order = self.order(counts, index, sort_weights)?;
        self.encode(bytes, &order, index)
    }

    // Keep the original order in the short-lived counting image. Wide branches
    // avoid a relaxation pass while inserting marks between source and target.
    pub(crate) fn mark_original(
        &self,
        bytes: &[u8],
        size: impl Fn(usize) -> usize,
        mark: impl Fn(usize, &mut Vec<u8>),
    ) -> Option<Vec<u8>> {
        let index = self.block_index(std::env::var_os("IBEX_JIT_NO_LAYOUT_INDEX").is_none());
        self.mark_with(bytes, size, mark, &index)
    }

    fn mark_with(
        &self,
        bytes: &[u8],
        size: impl Fn(usize) -> usize,
        mark: impl Fn(usize, &mut Vec<u8>),
        index: &[u32],
    ) -> Option<Vec<u8>> {
        let mut offsets = Vec::with_capacity(self.blocks.len());
        let mut total = 0usize;
        for (i, b) in self.blocks.iter().enumerate() {
            offsets.push(total);
            let branch = match b.ending {
                End::Conditional(..) => 6,
                End::Jump(_) => 5,
                _ => 0,
            };
            total = total
                .checked_add(size(i))?
                .checked_add(b.copy_end - b.start + branch)?;
        }
        let hot_end = total.checked_next_multiple_of(16)?;
        let address = |p: usize, operand: bool| -> Option<usize> {
            if p >= self.hot {
                return Some(hot_end + p - self.hot);
            }
            let i = self.containing(p, index)?;
            let b = self.blocks[i];
            if p == b.start && !operand {
                return Some(offsets[i]);
            }
            (p <= b.copy_end).then_some(offsets[i] + size(i) + p - b.start)
        };
        let mut out = Vec::with_capacity(hot_end + bytes.len() - self.hot);
        for (i, b) in self.blocks.iter().enumerate() {
            mark(i, &mut out);
            if out.len() != offsets[i] + size(i) {
                return None;
            }
            out.extend_from_slice(&bytes[b.start..b.copy_end]);
            let target = match b.ending {
                End::Conditional(cc, d) => {
                    out.extend_from_slice(&[0x0f, 0x80 | cc]);
                    d
                }
                End::Jump(d) => {
                    out.push(0xe9);
                    d
                }
                End::Fall | End::Stop => continue,
            };
            let delta = address(target, false)? as i64 - (out.len() + 4) as i64;
            out.extend_from_slice(&i32::try_from(delta).ok()?.to_le_bytes());
        }
        out.resize(hot_end, 0x90);
        out.extend_from_slice(&bytes[self.hot..]);
        for &(source, destination) in &self.relative {
            let p = address(source, true)?;
            let d = address(destination, false)? as i64 - (p + 4) as i64;
            out.get_mut(p..p + 4)?
                .copy_from_slice(&i32::try_from(d).ok()?.to_le_bytes());
        }
        Some(out)
    }
}

#[derive(Clone, Copy, Debug)]
struct Branch {
    cc: Option<u8>,
    target: usize,
    local: Option<usize>,
    short: bool,
}
impl Branch {
    fn new(cc: Option<u8>, target: usize, plan: &Plan, index: &[u32]) -> Self {
        Self {
            cc,
            target,
            local: plan.block(target, index),
            short: false,
        }
    }
    fn width(self) -> usize {
        if self.short {
            2
        } else if self.cc.is_some() {
            6
        } else {
            5
        }
    }
}
#[derive(Clone, Debug)]
struct Span {
    block: usize,
    branches: [Option<Branch>; 2],
}

impl Plan {
    fn spans(&self, order: &[usize], index: &[u32]) -> Vec<Span> {
        let mut spans = Vec::with_capacity(order.len());
        for (pos, &i) in order.iter().enumerate() {
            let b = self.blocks[i];
            let following = order
                .get(pos + 1)
                .map(|&j| self.blocks[j].start)
                .unwrap_or(self.hot);
            let mut branches = [None, None];
            match b.ending {
                End::Conditional(cc, d) if d == following => {
                    branches[0] = Some(Branch::new(Some(cc ^ 1), b.end, self, index))
                }
                End::Conditional(cc, d) => {
                    branches[0] = Some(Branch::new(Some(cc), d, self, index));
                    if b.end != following {
                        branches[1] = Some(Branch::new(None, b.end, self, index));
                    }
                }
                End::Jump(d) if d != following => {
                    branches[0] = Some(Branch::new(None, d, self, index))
                }
                End::Fall if b.end != following => {
                    branches[0] = Some(Branch::new(None, b.end, self, index))
                }
                _ => {}
            }
            spans.push(Span { block: i, branches });
        }
        spans
    }
    fn positions(&self, spans: &[Span], offsets: &mut [usize]) -> usize {
        let mut total = 0usize;
        for s in spans {
            let b = self.blocks[s.block];
            offsets[s.block] = total;
            total += b.copy_end - b.start
                + s.branches
                    .iter()
                    .flatten()
                    .map(|x| x.width())
                    .sum::<usize>();
        }
        total
    }

    fn encode(&self, bytes: &[u8], order: &[usize], index: &[u32]) -> Option<Vec<u8>> {
        let mut spans = self.spans(order, index);
        let mut offsets = vec![0usize; order.len()];
        // Each shorter branch reduces all distances within the hot section.
        let total = loop {
            let total = self.positions(&spans, &mut offsets);
            let mut changed = false;
            for s in &mut spans {
                let b = self.blocks[s.block];
                let mut source = offsets[s.block] + b.copy_end - b.start;
                for branch in s.branches.iter_mut().flatten() {
                    let width = branch.width();
                    if !branch.short
                        && let Some(id) = branch.local
                    {
                        let destination = offsets[id];
                        let origin = source + if destination > source { width } else { 2 };
                        if i8::try_from(destination as i64 - origin as i64).is_ok() {
                            branch.short = true;
                            changed = true
                        }
                    }
                    source += width;
                }
            }
            if !changed {
                break total;
            }
        };
        // The last pass changed no branch width. Its offsets are already final.
        let hot_end = total.next_multiple_of(16);
        let address = |p: usize| -> Option<usize> {
            if p >= self.hot {
                return Some(hot_end + p - self.hot);
            }
            let i = self.containing(p, index)?;
            let b = self.blocks[i];
            (p <= b.copy_end).then_some(offsets[i] + p - b.start)
        };
        let mut result = Vec::with_capacity(hot_end + bytes.len() - self.hot);
        for s in spans {
            let b = self.blocks[s.block];
            result.extend_from_slice(&bytes[b.start..b.copy_end]);
            for branch in s.branches.into_iter().flatten() {
                let destination = match branch.local {
                    Some(id) => offsets[id],
                    None => hot_end + branch.target - self.hot,
                };
                let d = destination as i64 - (result.len() + branch.width()) as i64;
                if branch.short {
                    result.extend_from_slice(&[
                        branch.cc.map_or(0xeb, |c| 0x70 | c),
                        i8::try_from(d).ok()? as u8,
                    ]);
                } else {
                    if let Some(c) = branch.cc {
                        result.extend_from_slice(&[0x0f, 0x80 | c]);
                    } else {
                        result.push(0xe9);
                    }
                    result.extend_from_slice(&i32::try_from(d).ok()?.to_le_bytes());
                }
            }
        }
        result.resize(hot_end, 0x90);
        result.extend_from_slice(&bytes[self.hot..]);
        for &(source, destination) in &self.relative {
            let p = address(source)?;
            let d = address(destination)? as i64 - (p + 4) as i64;
            result
                .get_mut(p..p + 4)?
                .copy_from_slice(&i32::try_from(d).ok()?.to_le_bytes());
        }
        Some(result)
    }
}

#[cfg(test)]
mod lookup_tests;
#[cfg(test)]
mod tests;
