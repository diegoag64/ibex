//! Short x86 branches between nearby labels in the hot section.
use super::{CodeBuf, FixupKind, Section};

/// Offsets are measured in the original code. A saved suffix starts at the
/// first byte after the replaced instruction, so labels at its start stay put.
fn relocated(cuts: &[(usize, usize)], offset: usize) -> usize {
    let count = cuts.partition_point(|&(end, _)| end <= offset);
    offset - count.checked_sub(1).map_or(0, |i| cuts[i].1)
}

impl CodeBuf {
    // @ref LLP 0032.002#2.4 — decide each width using the original same-section
    // distance. Removing other bytes between a source and target can only help.
    pub(super) fn shorten_nearby_jumps(&mut self) -> Result<(), String> {
        let mut cuts = Vec::new();
        let mut saved = 0;
        let mut consumed = 0;
        for fixup in &mut self.fixups {
            if fixup.section != Section::Hot {
                continue;
            }
            let (opcode, width) = match fixup.kind {
                FixupKind::X86Jcc(cc) => (0x70 | cc as u8, 6),
                FixupKind::X86Jmp => (0xeb, 5),
                _ => continue,
            };
            let Some((Section::Hot, target)) = self.labels[fixup.target.0 as usize] else {
                continue;
            };
            let end = fixup.patch_off + 4;
            let start = end - width;
            // A forward target moves with the reduced width of this branch.
            let origin = if target >= end { end } else { start + 2 };
            if i8::try_from(target as i64 - origin as i64).is_err() {
                continue;
            }
            self.hot.copy_within(consumed..start, consumed - saved);
            self.hot[start - saved] = opcode;
            fixup.kind = FixupKind::X86Rel8;
            fixup.patch_off = start + 1;
            consumed = end;
            saved += width - 2;
            cuts.push((end, saved));
        }
        if cuts.is_empty() {
            return Ok(());
        }
        self.hot.copy_within(consumed.., consumed - saved);
        self.truncate_hot(self.hot.len() - saved);

        for fixup in &mut self.fixups {
            if fixup.section != Section::Hot {
                continue;
            }
            let old = fixup.patch_off;
            fixup.patch_off = relocated(&cuts, old);
            if fixup.kind == FixupKind::X86Shared8 {
                // This guard branches to an earlier instruction with the same
                // condition. Move that edge even if its near target also shrank.
                let delta = isize::from(self.hot[fixup.patch_off] as i8);
                let target = (old + 1)
                    .checked_add_signed(delta)
                    .ok_or("invalid shared x86 guard")?;
                let adjusted = relocated(&cuts, target) as i64 - (fixup.patch_off + 1) as i64;
                self.hot[fixup.patch_off] =
                    i8::try_from(adjusted).map_err(|_| "shared x86 guard out of range")? as u8;
            }
        }
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if let Some(stops) = &mut self.layout_stops {
            for offset in stops {
                *offset = relocated(&cuts, *offset);
            }
        }
        for (section, offset) in self.labels.iter_mut().flatten() {
            if *section == Section::Hot {
                *offset = relocated(&cuts, *offset);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arch::x86_64_enc::{Cc, Gpr, X64Asm};

    #[test]
    fn shortens_both_directions_and_relocates_a_shared_guard() {
        let mut b = CodeBuf::new();
        b.short_guards = true;
        b.nearby_jumps = true;
        let [first, skip, last, far] = std::array::from_fn(|_| b.new_label());
        b.bind(first);
        let mut a = X64Asm::new(&mut b);
        a.jcc(Cc::Ne, last);
        a.jmp(skip);
        a.buf.bind(skip);
        a.jcc(Cc::Ne, last);
        a.jmp(first);
        a.buf.bind(last);
        a.call_rel(far);
        a.lea_rip_label(Gpr::Rax, first);
        a.buf.set_section(Section::Far);
        a.buf.bind(far);
        a.jmp(last);
        let (bytes, labels) = b.finish_with_labels(&[first, skip, last, far]).unwrap();
        assert_eq!(labels, [0, 4, 8, 32]);
        assert_eq!(&bytes[..8], &[0x75, 6, 0xeb, 0, 0x75, 0xfa, 0xeb, 0xf8]);
        assert_eq!(&bytes[8..13], &[0xe8, 19, 0, 0, 0]);
        assert_eq!(&bytes[13..20], &[0x48, 0x8d, 0x05, 0xec, 0xff, 0xff, 0xff]);
        assert_eq!(&bytes[32..], &[0xe9, 0xe3, 0xff, 0xff, 0xff]);
    }

    #[test]
    fn local_jumps_retain_long_encodings_outside_the_signed_byte_range() {
        for (forward, distance, short) in [
            (true, 127, true),
            (true, 128, false),
            (false, 126, true),
            (false, 127, false),
        ] {
            let mut b = CodeBuf::new();
            b.nearby_jumps = true;
            let target = b.new_label();
            if forward {
                X64Asm::new(&mut b).jcc(Cc::E, target);
                b.hot.extend(std::iter::repeat_n(0x90, distance));
                b.bind(target);
            } else {
                b.bind(target);
                b.hot.resize(distance, 0x90);
                X64Asm::new(&mut b).jcc(Cc::E, target);
            }
            let (out, _) = b.finish().unwrap();
            let at = if forward { 0 } else { distance };
            if short {
                assert_eq!(out[at], 0x74);
            } else {
                assert_eq!(&out[at..at + 2], &[0x0f, 0x84]);
            }
        }
    }
}
