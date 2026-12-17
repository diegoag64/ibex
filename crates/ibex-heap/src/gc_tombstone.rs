//! Retired `Map`/`Set` entries arrays ("tombstones"): the forwarding chain a cursor follows to
//! the live array, the path halving that keeps that walk short, and the major-GC collapse
//! of iterator cursors.
//!
//! @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — tombstone chains

use crate::cell::{
    CellHeader, CellKind, FLAG_ENTRIES_TOMBSTONE, ObjectCell, SmallValueArrayCell,
    TOMBSTONE_KIND_CLEAR, TOMBSTONE_KIND_COMPACT, TOMBSTONE_KIND_GROW,
};
use ibex_value::{HeapPtr32, SmallValue};

/// Occupancy bits held by one SMI bitmap word of a compact tombstone.
const WORD_BITS: u32 = 28;
const WORD_MASK: u32 = (1 << WORD_BITS) - 1;
const SLOTS: usize = core::mem::size_of::<SmallValueArrayCell>();

/// Follow a chain of `FLAG_ENTRIES_TOMBSTONE` `SmallValueArray` cells starting at `(entries, idx)`
/// (following GC forwarding pointers if any hop was already evacuated during major GC) and return
/// the collapsed `(final_entries, remapped_idx)` in entry-index space.
///
/// The walk has no hop bound. A retired cell only ever forwards to the cell that replaced it, so
/// a chain is acyclic (a snapshot holds no tombstone at all), and a dormant iterator over a
/// small churning collection can sit thousands of hops behind before a major GC collapses it.
/// Callers that may meet a long chain use [`resolve_tombstone_chain_compressing`].
///
/// # Safety
/// `cage_base` must point to a valid live cage where `entries` and any chained cells reside.
///
/// @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — SMI occupancy bitmap cursor forwarding
pub unsafe fn resolve_tombstone_chain(
    cage_base: *const u8,
    mut entries: HeapPtr32,
    mut idx: u32,
) -> (HeapPtr32, u32) {
    while !entries.is_null() {
        let mut p = unsafe { cage_base.add(entries.offset() as usize) };
        let mut hdr = unsafe { *(p as *const CellHeader) };
        while hdr.is_forwarded() {
            let Some(fwd) = HeapPtr32::try_new(hdr.extra) else {
                return (entries, idx);
            };
            entries = fwd;
            p = unsafe { cage_base.add(entries.offset() as usize) };
            hdr = unsafe { *(p as *const CellHeader) };
        }
        if hdr.kind() != Some(CellKind::SmallValueArray)
            || (hdr.flags() & FLAG_ENTRIES_TOMBSTONE) == 0
        {
            break;
        }
        let arr = unsafe { &*(p as *const SmallValueArrayCell) };
        let len = (arr.len as usize).min(hdr.extra as usize);
        if len < 1 {
            break;
        }
        let slots = unsafe {
            core::slice::from_raw_parts(
                p.add(SLOTS) as *const SmallValue,
                len,
            )
        };
        let next_sv = slots[0];
        let Some(next_ptr) = next_sv.as_ptr() else {
            break;
        };
        match arr.pad {
            TOMBSTONE_KIND_COMPACT => {
                // Count set bits in `0..idx` across 28-bit SMI bitmap words in `slots[1..len]`.
                let mut rem = idx;
                let mut kept = 0u32;
                for &word_sv in &slots[1..len] {
                    if rem == 0 {
                        break;
                    }
                    let bits = word_sv.as_smi().unwrap_or(0) as u32 & WORD_MASK;
                    if rem >= WORD_BITS {
                        kept += bits.count_ones();
                        rem -= WORD_BITS;
                    } else {
                        let mask = (1u32 << rem) - 1;
                        kept += (bits & mask).count_ones();
                        rem = 0;
                    }
                }
                idx = kept;
            }
            TOMBSTONE_KIND_GROW => {
                // 1:1 identity grow: entry index unchanged.
            }
            TOMBSTONE_KIND_CLEAR => {
                idx = 0;
            }
            _ => break,
        }
        entries = next_ptr;
    }
    (entries, idx)
}

/// The kind and forward slot of the tombstone at `ptr`. `None` for a live entries array, a
/// cell the collector has already forwarded, or anything else.
///
/// # Safety
/// `ptr` must be a valid cell in `cage_base`.
unsafe fn read_tombstone(cage_base: *const u8, ptr: HeapPtr32) -> Option<(u32, SmallValue)> {
    let p = unsafe { cage_base.add(ptr.offset() as usize) };
    let hdr = unsafe { *(p as *const CellHeader) };
    if hdr.is_forwarded()
        || hdr.kind() != Some(CellKind::SmallValueArray)
        || (hdr.flags() & FLAG_ENTRIES_TOMBSTONE) == 0
    {
        return None;
    }
    let arr = unsafe { &*(p as *const SmallValueArrayCell) };
    if arr.len < 1 || hdr.extra < 1 || arr.pad > TOMBSTONE_KIND_CLEAR {
        return None;
    }
    let forward = unsafe { *(p.add(SLOTS) as *const SmallValue) };
    forward.as_ptr().filter(|n| !n.is_null()).map(|_| (arr.pad, forward))
}

/// Make tombstone `t`, which forwards to tombstone `u`, forward to wherever `u` forwards, with
/// an index map equal to applying `t`'s map and then `u`'s.
///
/// A compact map is "count the kept entries below the index", so two compactions compose into
/// one: an entry of `t` is kept when `t` kept it and `u` kept the entry it became. A grow is the
/// identity, and a clear sends every index to 0, which every later map leaves at 0.
///
/// # Safety
/// `t` and `u` must both satisfy [`read_tombstone`].
unsafe fn compose(cage_base: *mut u8, t: HeapPtr32, u: HeapPtr32) -> SmallValue {
    let tp = unsafe { cage_base.add(t.offset() as usize) };
    let up = unsafe { cage_base.add(u.offset() as usize) as *const u8 };
    let ta = unsafe { &mut *(tp as *mut SmallValueArrayCell) };
    let ua = unsafe { &*(up as *const SmallValueArrayCell) };
    let t_cap = ta.header.extra as usize;
    let t_len = (ta.len as usize).min(t_cap);
    let u_len = (ua.len as usize).min(ua.header.extra as usize);
    let ts = unsafe { core::slice::from_raw_parts_mut(tp.add(SLOTS) as *mut SmallValue, t_cap) };
    let us = unsafe { core::slice::from_raw_parts(up.add(SLOTS) as *const SmallValue, u_len) };
    let u_bit = |i: u32| {
        let word = us.get(1 + (i / WORD_BITS) as usize).and_then(|w| w.as_smi()).unwrap_or(0);
        (word as u32 >> (i % WORD_BITS)) & 1 != 0
    };
    match (ta.pad, ua.pad) {
        (TOMBSTONE_KIND_CLEAR, _) | (_, TOMBSTONE_KIND_GROW) => {}
        (_, TOMBSTONE_KIND_CLEAR) => {
            ts[1..t_len].fill(SmallValue::EMPTY);
            ta.len = 1;
            ta.pad = TOMBSTONE_KIND_CLEAR;
        }
        (TOMBSTONE_KIND_GROW, _) => {
            // `u` began as a copy of `t`, so its bitmap covers every index a cursor in `t` can
            // hold. `t` has at most `t_cap` entries, and the words for those fit beside slot 0.
            let words = (u_len - 1).min(t_cap.div_ceil(WORD_BITS as usize)).min(t_cap - 1);
            ts[1..1 + words].copy_from_slice(&us[1..1 + words]);
            ta.len = (1 + words) as u32;
            ta.pad = TOMBSTONE_KIND_COMPACT;
        }
        _ => {
            let mut rank = 0u32;
            for slot in &mut ts[1..t_len] {
                let mut rest = slot.as_smi().unwrap_or(0) as u32 & WORD_MASK;
                let mut kept = 0u32;
                while rest != 0 {
                    if u_bit(rank) {
                        kept |= 1 << rest.trailing_zeros();
                    }
                    rank += 1;
                    rest &= rest - 1;
                }
                *slot = SmallValue::from_smi(kept as i32).unwrap_or(SmallValue::EMPTY);
            }
        }
    }
    ts[0] = us[0];
    us[0]
}

/// The tombstone that tombstone `t` forwards to, if both are tombstones.
///
/// # Safety
/// `t` must be a valid cell in `cage_base`.
unsafe fn next_tombstone(cage_base: *const u8, t: HeapPtr32) -> Option<HeapPtr32> {
    let (_, forward) = unsafe { read_tombstone(cage_base, t) }?;
    forward.as_ptr().filter(|&next| unsafe { read_tombstone(cage_base, next) }.is_some())
}

/// [`resolve_tombstone_chain`], after first halving the chain it is about to walk: each retired
/// array it visits is rewritten to skip the one after it. Repeated walks therefore shorten the
/// chain for every cursor behind it, and many cursors parked along one long chain cost about its
/// length once plus a logarithm each, not its length each. It allocates nothing.
///
/// `relinked(tombstone, forward)` reports each rewritten cell so the caller can apply its write
/// barrier. A cell the collector has already forwarded ends the halving and is left as it is.
///
/// # Safety
/// As [`resolve_tombstone_chain`], and no other reference into the cage may be live.
///
/// @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — path halving bounds repeated walks
pub unsafe fn resolve_tombstone_chain_compressing(
    cage_base: *mut u8,
    entries: HeapPtr32,
    idx: u32,
    relinked: &mut dyn FnMut(HeapPtr32, SmallValue),
) -> (HeapPtr32, u32) {
    let mut cur = entries;
    while !cur.is_null()
        && let Some(next) = unsafe { next_tombstone(cage_base, cur) }
    {
        let forward = unsafe { compose(cage_base, cur, next) };
        relinked(cur, forward);
        cur = forward.as_ptr().unwrap_or(HeapPtr32::NULL);
    }
    unsafe { resolve_tombstone_chain(cage_base, entries, idx) }
}

/// Pre-evacuation collapse for a built-in Map/Set iterator: if `slots[3]` points to a
/// `FLAG_ENTRIES_TOMBSTONE` array (or chain), advance `(slots[3], slots[1])` to the final live
/// `entries` array before `slots[3]` is evacuated, so no retired entries cell is copied.
///
/// Returns whether `slots[3]` holds a cell pointer. Every iterator that holds an entries cell
/// does (LLP 0036 §2.1), so the collector finds iterators by layout and needs no shape table.
/// A plain object with an accessor pair there also matches. Only an object that is laid out as
/// a Map/Set iterator and names a retired entries array is ever rewritten, and only an iterator
/// can point at one, so such an object is never written.
///
/// # Safety
/// `obj_ptr` must be a valid cell in `cage_base`.
pub(crate) unsafe fn collapse_iter_obj_before_scan(cage_base: *mut u8, obj_ptr: HeapPtr32) -> bool {
    let p = unsafe { cage_base.add(obj_ptr.offset() as usize) };
    let hdr = unsafe { *(p as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Object) || hdr.aux() < 4 {
        return false;
    }
    let slots = unsafe {
        core::slice::from_raw_parts_mut(
            p.add(core::mem::size_of::<ObjectCell>()) as *mut SmallValue,
            4,
        )
    };
    let s3 = slots[3];
    if s3.tag() != ibex_value::STAG_CELL {
        return false;
    }
    let Some(ent_ptr) = s3.as_ptr().filter(|p| !p.is_null()) else {
        return false;
    };
    // Live entries, or another object's cell: the scan forwards it like any other slot.
    if unsafe { read_tombstone(cage_base, ent_ptr) }.is_none() {
        return true;
    }
    // Map and Set iterator kinds are 4..=8; bit 8 marks exhaustion.
    let (Some(idx), Some(kind)) = (slots[1].as_smi(), slots[2].as_smi()) else {
        return true;
    };
    if idx < 0 || !(4..=8).contains(&(kind & 0xff)) {
        return true;
    }
    let (final_ent, new_idx) = unsafe {
        resolve_tombstone_chain_compressing(cage_base, ent_ptr, idx as u32, &mut |_, _| {})
    };
    slots[3] = SmallValue::from_cell(final_ent);
    if let Some(smi) = SmallValue::from_smi(new_idx as i32) {
        slots[1] = smi;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Cage {
        words: Vec<u64>,
        next: u32,
    }

    impl Cage {
        fn base(&mut self) -> *mut u8 {
            self.words.as_mut_ptr().cast()
        }

        /// Lay out a `SmallValueArray` of `cap` slots and return its pointer.
        fn array(&mut self, cap: usize, flags: u32, len: usize, pad: u32, head: &[SmallValue]) -> HeapPtr32 {
            let at = self.next;
            self.next += (SLOTS + cap * 4).next_multiple_of(8) as u32;
            assert!((self.next as usize) <= self.words.len() * 8);
            unsafe {
                let p = self.base().add(at as usize);
                *(p as *mut SmallValueArrayCell) = SmallValueArrayCell {
                    header: CellHeader::new(CellKind::SmallValueArray, flags, 0, cap as u32),
                    len: len as u32,
                    pad,
                };
                let slots = core::slice::from_raw_parts_mut(p.add(SLOTS) as *mut SmallValue, cap);
                slots.fill(SmallValue::EMPTY);
                slots[..head.len()].copy_from_slice(head);
            }
            HeapPtr32::new(at)
        }
    }

    fn rng(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    /// Retire arrays the way the VM does, in random order of kinds, and return each tombstone
    /// with the number of entries it held.
    fn random_chain(cage: &mut Cage, seed: &mut u64, hops: usize) -> Vec<(HeapPtr32, usize)> {
        // Arrays are laid out newest first, so a forward pointer is known when it is written.
        let mut next = cage.array(8, 0, 0, 0, &[]);
        let mut next_entries = (rng(seed) % 70) as usize;
        let mut chain = Vec::new();
        for _ in 0..hops {
            let kind = (rng(seed) % 3) as u32;
            let mut head = vec![SmallValue::from_cell(next)];
            let entries = match kind {
                TOMBSTONE_KIND_COMPACT => {
                    // The successor holds `next_entries` entries; this array kept that many of
                    // its own, in order, plus some it had deleted.
                    let mut alive = vec![true; next_entries.min(60)];
                    for _ in 0..rng(seed) % 40 {
                        alive.insert((rng(seed) as usize) % (alive.len() + 1), false);
                    }
                    for chunk in alive.chunks(WORD_BITS as usize) {
                        let bits = chunk.iter().enumerate().fold(0u32, |w, (i, &a)| w | (u32::from(a) << i));
                        head.push(SmallValue::from_smi(bits as i32).unwrap());
                    }
                    alive.len()
                }
                TOMBSTONE_KIND_GROW => next_entries.saturating_sub((rng(seed) % 5) as usize),
                _ => (rng(seed) % 90) as usize,
            };
            let cap = entries.max(8).max(head.len());
            next = cage.array(cap, FLAG_ENTRIES_TOMBSTONE, head.len(), kind, &head);
            next_entries = entries;
            chain.push((next, entries));
        }
        chain
    }

    /// Retired arrays between `t` and the live array, `t` included.
    fn hops(cage: &mut Cage, t: HeapPtr32) -> usize {
        let mut n = 0;
        let mut cur = Some(t);
        while let Some((_, forward)) = cur.and_then(|c| unsafe { read_tombstone(cage.base(), c) }) {
            n += 1;
            cur = forward.as_ptr();
        }
        n
    }

    #[test]
    fn compressing_a_chain_keeps_every_index_map_and_halves_the_walk() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        for round in 0..200 {
            let mut cage = Cage { words: vec![0u64; 1 << 15], next: 8 };
            let chain = random_chain(&mut cage, &mut seed, 2 + round % 40);
            let mut pristine = cage.words.clone();
            let expect = |t: HeapPtr32, idx: u32, from: &mut Vec<u64>| unsafe {
                resolve_tombstone_chain(from.as_mut_ptr().cast(), t, idx)
            };
            // Walk from tombstones in random order, each one compressing what lies ahead of it.
            for _ in 0..chain.len() * 2 {
                let (t, entries) = chain[(rng(&mut seed) as usize) % chain.len()];
                let idx = (rng(&mut seed) % (entries as u64 + 1)) as u32;
                let before = hops(&mut cage, t);
                let mut relinked = Vec::new();
                let got = unsafe {
                    resolve_tombstone_chain_compressing(cage.base(), t, idx, &mut |c, f| relinked.push((c, f)))
                };
                assert_eq!(got, expect(t, idx, &mut pristine), "round {round}");
                // The walk from here is half as long, and each rewritten cell was reported.
                assert_eq!(hops(&mut cage, t), before.div_ceil(2), "round {round}");
                assert_eq!(relinked.len(), before / 2);
                for (cell, forward) in relinked {
                    assert_eq!(unsafe { read_tombstone(cage.base(), cell) }.unwrap().1, forward);
                }
            }
            for &(t, entries) in &chain {
                for idx in 0..=entries as u32 {
                    let got = unsafe { resolve_tombstone_chain(cage.base(), t, idx) };
                    assert_eq!(got, expect(t, idx, &mut pristine), "round {round} idx {idx}");
                }
                // The cell is still a well-formed tombstone: SMI bitmap words, empty slack.
                let arr = unsafe { &*(cage.base().add(t.offset() as usize) as *const SmallValueArrayCell) };
                let (cap, len) = (arr.header.extra as usize, arr.len as usize);
                assert!((1..=cap).contains(&len) && arr.pad <= TOMBSTONE_KIND_CLEAR);
                let slots = unsafe {
                    core::slice::from_raw_parts(cage.base().add(t.offset() as usize + SLOTS) as *const SmallValue, cap)
                };
                assert!(slots[1..len].iter().all(|s| s.as_smi().is_some()));
                assert!(slots[len..].iter().all(|&s| s == SmallValue::EMPTY));
            }
        }
    }
}
