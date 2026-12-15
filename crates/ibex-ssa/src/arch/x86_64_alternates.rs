//! @ref LLP 0029#3.3 — expose short out-of-line alternatives to normal-entry
//! block profiling. Original entries remain valid for cold branches and calls.
use super::{CodeBuf, Fixup, FixupKind, Section, x86_64_enc::X64Asm};

const MAX_ALTERNATE: usize = 48;
const MAX_ALTERNATES: usize = 256;
const _: () = assert!(MAX_ALTERNATE <= 64);

fn hot_branch(f: &Fixup) -> bool {
    f.section == Section::Hot && matches!(f.kind, FixupKind::X86Jcc(_) | FixupKind::X86Jmp)
}

#[derive(Clone, Copy, Default)]
struct FarWord {
    labels: u64,
    targets: u64,
}

// MAX_ALTERNATE fits in 64 bytes. Any admissible entry lies in this word
// or the preceding one. Count from the latest bound label before the jump ends.
fn latest_label(words: &[FarWord], offset: usize) -> Option<usize> {
    let i = offset / 64;
    let here = words[i].labels & (u64::MAX >> (63 - offset % 64));
    let (word, bits) = if here != 0 {
        (i, here)
    } else {
        let previous = i.checked_sub(1)?;
        (previous, words[previous].labels)
    };
    (bits != 0).then(|| 64 * word + 63 - bits.leading_zeros() as usize)
}

impl CodeBuf {
    // Upper bound before branch relaxation, including the deferred literal pool.
    pub(super) fn layout_size(&self, hot: usize) -> usize {
        let far = match self.x86_literals.as_deref() {
            Some(literals) if !literals.is_empty() => {
                self.far.len().next_multiple_of(8) + 8 * literals.len()
            }
            _ => self.far.len(),
        };
        hot.next_multiple_of(16) + far + self.replay.len()
    }

    pub(super) fn expose_alternates(&mut self) {
        let mut words = vec![FarWord::default(); 1 + self.far.len() / 64];
        for &(section, offset) in self.labels.iter().flatten() {
            if section == Section::Far {
                words[offset / 64].labels |= 1 << (offset % 64);
            }
        }
        let mut far = Vec::new();
        for f in &self.fixups {
            if f.section == Section::Far {
                far.push(*f);
            } else if hot_branch(f)
                && let Some((Section::Far, offset)) = self.labels[f.target.0 as usize]
            {
                words[offset / 64].targets |= 1 << (offset % 64);
            }
        }
        debug_assert!(far.is_sorted_by_key(|f| f.patch_off));
        let mut paths = Vec::new();
        let mut previous_jump_end = 0;
        for (i, f) in far.iter().enumerate() {
            if f.kind != FixupKind::X86Jmp {
                continue;
            }
            let Some(end) = f
                .patch_off
                .checked_add(4)
                .filter(|&end| end <= self.far.len())
            else {
                return;
            };
            let earliest = previous_jump_end.max(end.saturating_sub(MAX_ALTERNATE));
            previous_jump_end = end;
            if !matches!(self.labels[f.target.0 as usize], Some((Section::Hot, _))) {
                continue;
            }
            let Some(start) = latest_label(&words, end - 1) else {
                continue;
            };
            if start >= f.patch_off
                || start < earliest
                || words[start / 64].targets & (1 << (start % 64)) == 0
            {
                continue;
            }
            let mut first = i;
            while first > 0 && far[first - 1].patch_off >= start {
                first -= 1
            }
            let fixups = &far[first..=i];
            if fixups[..i - first]
                .iter()
                .any(|f| !matches!(f.kind, FixupKind::X86Jcc(_) | FixupKind::X86Rel32))
            {
                continue;
            }
            paths.push((start..end, fixups));
            if paths.len() > MAX_ALTERNATES {
                return;
            }
        }
        // A short body may cross the layout threshold once its alternatives
        // join the hot stream. Skip functions that would still be too small.
        let extra = 5 + paths.iter().map(|(range, _)| range.len()).sum::<usize>();
        let hot = (self.hot.len() + extra).next_multiple_of(16);
        if paths.is_empty()
            || hot < super::x86_64_layout::MIN_HOT
            || self.layout_size(hot) > super::x86_64_layout::MAX_CODE
        {
            return;
        }

        // Preserve the original hot-to-far fallthrough and all original far labels.
        self.active = Section::Hot;
        let done = self.new_label();
        X64Asm::new(self).jmp(done);
        let mut copies = Vec::with_capacity(paths.len());
        for (range, fixups) in paths {
            let entry = self.new_label();
            self.bind(entry);
            let at = self.hot.len();
            let start = range.start;
            self.hot.extend_from_slice(&self.far[range]);
            for f in fixups {
                self.fixups.push(Fixup {
                    section: Section::Hot,
                    patch_off: at + (f.patch_off - start),
                    ..*f
                });
            }
            copies.push((start, entry));
        }
        self.bind(done);
        for f in self.fixups.iter_mut().filter(|f| hot_branch(f)) {
            let Some((Section::Far, offset)) = self.labels[f.target.0 as usize] else {
                continue;
            };
            // Candidates appear in Far instruction order. All aliases of one
            // address select the same copy.
            if let Ok(i) = copies.binary_search_by_key(&offset, |&(start, _)| start) {
                f.target = copies[i].1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arch::{
        x86_64_enc::{Cc, Gpr::*},
        x86_64_layout::MIN_HOT,
    };
    use crate::driver_jit::JitEngine;

    #[test]
    fn copied_alternative_keeps_shared_guards_literals_replay_and_original_call_entry() {
        let mut buf = CodeBuf::new();
        buf.nearby_jumps = true;
        buf.short_guards = true;
        buf.layout_stops = Some(vec![]);
        let [alt, join, replay, literal, call, helper] = std::array::from_fn(|_| buf.new_label());
        let mut a = X64Asm::new(&mut buf);
        a.cmp32_ri(Rdi, 0);
        a.jcc(Cc::E, alt);
        a.cmp32_ri(Rdi, 1);
        a.jcc(Cc::E, alt);
        a.cmp32_ri(Rdi, 2);
        a.jcc(Cc::E, call);
        a.mov_ri32(Rax, 17);
        a.buf.bind(join);
        a.ret();
        a.buf.bind(call);
        a.call_rel(alt);
        a.add_ri32(Rax, 7);
        a.ret();
        a.buf.set_section(Section::Far);
        a.buf.bind(alt);
        a.call_rel(helper);
        a.lea_rip_label(Rax, literal);
        a.mov_rm32(Rax, Rax, 0);
        a.cmp32_ri(Rdi, 1);
        a.jcc(Cc::E, replay);
        a.jmp(join);
        a.buf.set_section(Section::Replay);
        a.buf.bind(replay);
        a.mov_ri32(Rax, 31);
        a.ret();
        a.buf.bind(literal);
        a.buf.emit_u32(19);
        a.buf.bind(helper);
        a.ret();
        buf.hot.resize(MIN_HOT, 0x90);

        let n = buf.hot.len();
        buf.expose_alternates();
        assert!(buf.hot.len() > n);
        assert!(buf.fixups.iter().any(|f| f.kind == FixupKind::X86Shared8));
        assert!(
            buf.fixups
                .iter()
                .any(|f| f.kind == FixupKind::X86Rel32 && f.target == alt)
        );
        assert!(
            buf.fixups
                .iter()
                .filter(|f| hot_branch(f))
                .all(|f| f.target != alt)
        );
        let mut plan = None;
        let (original, _, _) = buf.finish_for_layout(&[], Some(&mut plan)).unwrap();
        let plan = plan.unwrap();
        let mut counts = vec![1; plan.offsets().count()];
        // Give the previously out-of-line arm a different weight for placement.
        for (count, off) in counts.iter_mut().zip(plan.offsets()) {
            if off >= n {
                *count = 8
            }
        }
        let moved = plan.place(&original, &counts).unwrap();
        let mut engine = JitEngine::new(Default::default());
        for image in [&original, &moved] {
            let ptr = engine.publish_code(image).unwrap();
            // SAFETY: both immutable images implement this one-argument SysV function.
            let f: unsafe extern "C" fn(u32) -> u32 = unsafe { core::mem::transmute(ptr) };
            for (input, expected) in [(0, 19), (1, 31), (2, 26), (3, 17)] {
                assert_eq!(unsafe { f(input) }, expected);
            }
        }
    }

    #[test]
    fn alternate_requires_a_short_single_entry_path_that_jumps_to_hot() {
        let mut buf = CodeBuf::new();
        let [
            exact,
            long,
            interior,
            inner,
            to_replay,
            replay,
            call_only,
            join,
        ] = std::array::from_fn(|_| buf.new_label());
        let mut a = X64Asm::new(&mut buf);
        for label in [exact, long, interior, to_replay] {
            a.jcc(Cc::Ne, label);
        }
        a.call_rel(call_only);
        a.buf.bind(join);
        a.ret();
        a.buf.set_section(Section::Far);
        for (label, len) in [(exact, MAX_ALTERNATE), (long, MAX_ALTERNATE + 1)] {
            a.buf.bind(label);
            a.buf.emit_bytes(&vec![0x90; len - 5]);
            a.jmp(join);
        }
        a.buf.bind(interior);
        a.buf.emit_u8(0x90);
        a.buf.bind(inner);
        a.jmp(join);
        a.buf.bind(to_replay);
        a.jmp(replay);
        a.buf.bind(call_only);
        a.jmp(join);
        a.buf.set_section(Section::Replay);
        a.buf.bind(replay);
        a.jmp(exact);

        let small = buf.hot.len();
        buf.expose_alternates();
        assert_eq!(buf.hot.len(), small);
        buf.hot.resize(MIN_HOT, 0x90);
        let original = buf.hot.len();
        buf.expose_alternates();
        assert_eq!(buf.hot.len(), original + 5 + MAX_ALTERNATE);
        let original_branches: Vec<_> = buf
            .fixups
            .iter()
            .filter(|f| hot_branch(f) && f.patch_off < original)
            .map(|f| f.target)
            .collect();
        assert_ne!(original_branches[0], exact);
        assert_eq!(&original_branches[1..], &[long, interior, to_replay]);
        assert!(
            buf.fixups
                .iter()
                .any(|f| f.section == Section::Replay && f.target == exact)
        );
    }
    #[test]
    fn size_and_candidate_limits_leave_bytes_labels_and_fixups_untouched() {
        for (candidates, space) in [(1, 0), (1, 16), (MAX_ALTERNATES + 1, usize::MAX)] {
            let mut buf = CodeBuf::new();
            let join = buf.new_label();
            let labels: Vec<_> = (0..candidates).map(|_| buf.new_label()).collect();
            let mut a = X64Asm::new(&mut buf);
            for &label in &labels {
                a.jcc(Cc::Ne, label);
            }
            a.buf.bind(join);
            a.ret();
            a.buf.hot.resize(MIN_HOT, 0x90);
            a.buf.set_section(Section::Far);
            for &label in &labels {
                a.buf.bind(label);
                a.jmp(join);
            }
            if space != usize::MAX {
                a.buf
                    .far
                    .resize(super::super::x86_64_layout::MAX_CODE - MIN_HOT - space, 0);
                if space != 0 {
                    let literal = a.buf.new_label();
                    a.buf.x86_literals = Some(vec![(123, literal)]);
                }
            }
            let hot = buf.hot.clone();
            let far = buf.far.clone();
            let original_labels = buf.labels.clone();
            let links = |buf: &CodeBuf| {
                buf.fixups
                    .iter()
                    .map(|f| (f.kind, f.section, f.patch_off, f.target))
                    .collect::<Vec<_>>()
            };
            let original_links = links(&buf);
            buf.expose_alternates();
            assert_eq!(buf.active, Section::Far);
            assert_eq!(buf.hot, hot);
            assert_eq!(buf.far, far);
            assert_eq!(buf.labels, original_labels);
            assert_eq!(links(&buf), original_links);
        }
    }
    #[test]
    fn copied_conditional_to_an_alias_preserves_flags_and_early_returns() {
        let mut b = CodeBuf::new();
        b.layout_stops = Some(vec![]);
        b.nearby_jumps = true;
        let [first, second, second_alias, early, done, wrong] =
            std::array::from_fn(|_| b.new_label());
        let mut a = X64Asm::new(&mut b);
        a.mov_ri32(Rax, 10);
        a.cmp32_ri(Rdi, 0);
        a.jcc(Cc::E, first);
        a.cmp32_ri(Rdi, 1);
        a.jcc(Cc::E, second_alias);
        a.cmp32_ri(Rdi, 2);
        a.jcc(Cc::E, first);
        a.cmp32_ri(Rdi, 3);
        a.jcc(Cc::E, early);
        a.buf.bind(done);
        a.ret();
        a.buf.hot.resize(MIN_HOT, 0x90);
        a.buf.set_section(Section::Far);
        a.buf.bind(first);
        a.mov_ri32(Rax, 40);
        a.cmp32_ri(Rdi, 0);
        a.jcc(Cc::E, second);
        a.mov_ri32(Rax, 37);
        a.jmp(done);
        // The copied conditional names second. The direct Hot branch named its alias.
        a.buf.bind(second);
        a.buf.bind(second_alias);
        a.jcc(Cc::Ne, wrong);
        a.add_ri32(Rax, 2);
        a.jmp(done);
        a.buf.bind(early);
        a.mov_ri32(Rax, 151);
        a.ret();
        a.jmp(done); // unreachable from the preceding return
        a.buf.set_section(Section::Replay);
        a.buf.bind(wrong);
        a.mov_ri32(Rax, 99);
        a.ret();

        b.expose_alternates();
        let cloned_edges = b.fixups.iter().filter(|f| f.section == Section::Hot && f.patch_off >= MIN_HOT
            && matches!(f.kind,FixupKind::X86Jcc(_))
            && matches!(b.labels[f.target.0 as usize],Some((Section::Hot,off)) if off >= MIN_HOT)).count();
        assert_eq!(cloned_edges, 1);
        assert!(
            b.fixups
                .iter()
                .any(|f| f.section == Section::Far && f.target == second)
        );
        let mut plan = None;
        let (original, _, _) = b.finish_for_layout(&[], Some(&mut plan)).unwrap();
        let plan = plan.unwrap();
        let mut counts = vec![0u32; plan.offsets().count()];
        let marked = plan
            .mark_original(
                &original,
                |_| 8,
                |i, out| {
                    out.extend_from_slice(&[0x9c, 0xff, 0x86]); // save flags, increment [rsi+offset]
                    out.extend_from_slice(&(4 * i as u32).to_le_bytes());
                    out.push(0x9d); // restore flags
                },
            )
            .unwrap();
        let mut engine = JitEngine::new(Default::default());
        let mut run = |image: &[u8], counts: &mut [u32]| {
            let code = engine.publish_code(image).unwrap();
            // SAFETY: the emitted SysV body accepts a u32 and the live counter buffer.
            let f: unsafe extern "C" fn(u32, *mut u32) -> u32 =
                unsafe { std::mem::transmute(code) };
            for (input, expected) in [(0, 42), (1, 12), (2, 37), (3, 151), (4, 10)] {
                assert_eq!(unsafe { f(input, counts.as_mut_ptr()) }, expected);
            }
        };
        run(&original, &mut counts);
        run(&marked, &mut counts);
        assert_eq!(counts[0], 5);
        run(&plan.place(&original, &counts).unwrap(), &mut counts);
    }
    #[test]
    fn bounded_previous_label_covers_word_edges_and_an_empty_word() {
        let known = [0usize, 61, 63, 64, 67, 192, 254];
        let mut words = [FarWord::default(); 5];
        for &offset in &known {
            words[offset / 64].labels |= 1 << (offset % 64);
        }
        for offset in 0..320 {
            let expected = known
                .iter()
                .copied()
                .rev()
                .find(|&label| label <= offset && offset / 64 - label / 64 <= 1);
            assert_eq!(latest_label(&words, offset), expected);
        }
    }
}
