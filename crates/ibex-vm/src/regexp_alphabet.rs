//! @ref LLP 0003#2 — equivalent subjects visit the same matcher states.
//! Captures and result strings always refer to the original subject.
use super::{CompiledRegExp, FLAG_I, FLAG_U, Op, is_digit, is_space, is_word};
use crate::regexp_fast::FastMatcher;

type Symbols = [u8; 128];

/// The upper half of Latin-1 keeps its byte identity. Each ASCII symbol is
/// below 128, so the two halves cannot alias.
#[derive(Clone, Debug)]
pub(crate) struct Alphabet(Box<Symbols>);

impl Alphabet {
    pub(crate) fn build(c: &CompiledRegExp) -> Option<Self> {
        // Bound the optional work for dynamic patterns. Leave case folding,
        // the DFA and other independent matchers with their exact-byte keys.
        if c.flags & FLAG_I != 0
            || c.dfa.is_some()
            || c.num_captures > 12
            || !(12..=768).contains(&c.ops.len())
            || c.sub_progs.len() > 128
            || c.sub_progs.iter().map(|s| s.ops.len()).sum::<usize>() > 768
            || c.classes.len() > 64
            || c.classes.iter().any(|c| c.unicode_props.len() > 8)
        {
            return None;
        }

        // A literal comparison at any position must have the same outcome.
        // Give each byte used by literal searches its own symbol.
        let mut fixed = [false; 256];
        fixed[b'\n' as usize] = true;
        fixed[b'\r' as usize] = true;
        let fast_mask = match c.fast_matcher {
            FastMatcher::None => [0; 2],
            FastMatcher::FirstByteMask { ascii_mask, .. } => ascii_mask,
            FastMatcher::RequiredByte(b) => {
                fixed[b as usize] = true;
                [0; 2]
            }
            _ => return None,
        };
        if let Some(b) = c.required_ascii_byte {
            fixed[b as usize] = true;
        }
        for &b in &c.small_start_bytes.bytes[..c.small_start_bytes.count as usize] {
            fixed[b as usize] = true;
        }
        let mut pin = |bytes: &[u8]| {
            for &b in bytes {
                fixed[b as usize] = true;
            }
        };
        pin(&c.literal_prefix);
        if let Some(lit) = &c.required_literal {
            pin(&lit.bytes);
        }
        for op in c
            .ops
            .iter()
            .chain(c.sub_progs.iter().flat_map(|sub| &sub.ops))
        {
            match op {
                Op::Lit(u) if *u < 128 => pin(&[*u as u8]),
                Op::LitBytes(bytes) => pin(bytes),
                // A backreference compares two input positions with one another.
                Op::Backref(_) | Op::Strings(_) => return None,
                Op::Match
                | Op::Lit(_)
                | Op::Dot
                | Op::Class(_)
                | Op::Digit(_)
                | Op::Word(_)
                | Op::Space(_)
                | Op::AnchorStart
                | Op::AnchorEnd
                | Op::WordBoundary(_)
                | Op::Save(_)
                | Op::ClearCaptures(..)
                | Op::Jump(_)
                | Op::Split(..)
                | Op::MarkProgress(_)
                | Op::CheckProgress(_)
                | Op::SetCounter(..)
                | Op::DecCounter(_)
                | Op::DecAndJnz(..)
                | Op::JZero(..)
                | Op::Lookaround(..)
                | Op::GreedyClass(..)
                | Op::GreedyDot(_)
                | Op::GreedyDigit(..)
                | Op::GreedyWord(..)
                | Op::GreedySpace(..)
                | Op::PossessiveClass(..)
                | Op::PossessiveDot(_) => {}
            }
        }

        // Each bit mask can split an existing class into two nonempty classes.
        // At most 128 classes can partition 128 ASCII bytes.
        // A class with no extended predicates already has the bitmap we
        // need. Negating it leaves the partition unchanged.
        let mut groups = [0u128; 128];
        groups[0] = u128::MAX;
        let mut count = 1;
        let mut refine = |mask: u128| {
            let existing = count;
            for i in 0..existing {
                let part = groups[i] & mask;
                if part != 0 && part != groups[i] {
                    groups[i] ^= part;
                    groups[count] = part;
                    count += 1;
                }
            }
        };
        let bits = |[low, high]: [u64; 2]| u128::from(low) | (u128::from(high) << 64);
        let membership =
            |f: fn(u16) -> bool| (0..128).fold(0, |mask, n| mask | (u128::from(f(n)) << n));
        refine(membership(is_digit));
        refine(membership(is_word));
        refine(membership(is_space));
        refine(bits(c.first_ascii_mask));
        refine(bits(fast_mask));
        for class in &c.classes {
            if class.specials == 0 && class.unicode_props.is_empty() {
                refine(bits(class.ascii_bits));
            } else {
                let unicode = c.flags & FLAG_U != 0;
                refine((0..128).fold(0, |mask, n| {
                    mask | (u128::from(class.matches_mode(n, false, unicode)) << n)
                }));
            }
        }

        // Use the first nonliteral byte of each class as its representative.
        // No representative can then equal a literal in a pattern or filter.
        let mut symbols: Symbols = std::array::from_fn(|i| i as u8);
        for &group in &groups[..count] {
            let mut mask = group;
            let mut first = None;
            while mask != 0 {
                let byte = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                if !fixed[byte] {
                    symbols[byte] = *first.get_or_insert(byte as u8);
                }
            }
        }
        let mut table = Vec::new();
        table.try_reserve_exact(128).ok()?;
        table.extend_from_slice(&symbols);
        let table: Box<Symbols> = table.into_boxed_slice().try_into().ok()?;
        Some(Self(table))
    }

    pub(crate) fn bytes(&self) -> usize {
        size_of::<Symbols>()
    }

    #[inline]
    pub(crate) fn symbol(&self, b: u8) -> u8 {
        self.0.get(b as usize).copied().unwrap_or(b)
    }

    pub(crate) fn classify<'a>(&self, text: &[u8], buffer: &'a mut [u8]) -> &'a [u8] {
        let key = &mut buffer[..text.len()];
        for (dst, &b) in key.iter_mut().zip(text) {
            *dst = self.symbol(b);
        }
        key
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regexp::{FLAG_G, FLAG_M, MAX_BACKTRACK_STEPS, RegExpInput, compile_regexp};
    use crate::regexp_es2024::TRIAL_STEPS;
    use crate::regexp_exec::ExecScratch;
    use crate::{Vm, VmConfig};
    use std::sync::Arc;

    const RECORD: &str = r"^([a-z]+):([0-9]+)(?:;([^!]{1,12}))?$";

    #[test]
    fn alphabet_keeps_literals_boundaries_and_class_decisions() {
        let re = compile_regexp(RECORD, 0).unwrap();
        let map = re.alphabet.as_ref().unwrap();
        let key = |s: &[u8]| map.classify(s, &mut [0; 64]).to_vec();
        assert_eq!(key(b"cd:34;foo"), key(b"zz:81;bar"));
        for changed in [
            b"zd:81!foo",
            b"zd;81;foo",
            b"zz:8z;bar",
            b"zz:81;\xab\xba\xcd",
        ] {
            assert_ne!(key(b"cd:34;foo"), key(changed));
        }
        assert!(compile_regexp(RECORD, FLAG_I).unwrap().alphabet.is_none());
        let backref = compile_regexp(r"^([a-z]+):([0-9]+);\1$", 0).unwrap();
        assert!(backref.alphabet.is_none());

        let assertion = compile_regexp(r"^([a-z]+):(?=q|\d)(\w+)\b$", FLAG_M).unwrap();
        let map = assertion.alphabet.as_ref().unwrap();
        assert_ne!(map.0[b'q' as usize], map.0[b'p' as usize]);
        assert_ne!(map.0[b'\n' as usize], map.0[b' ' as usize]);
    }

    #[test]
    fn warmed_key_agrees_with_uncached_positions_and_steps() {
        let re = Arc::new(compile_regexp(RECORD, FLAG_G).unwrap());
        let mut active = ExecScratch::default();
        let mut control = ExecScratch::default();
        for _ in 0..33 {
            let _ = re.short_exec(
                RegExpInput::Latin1(b"zz:81;bar"),
                0,
                TRIAL_STEPS,
                &mut active,
            );
        }
        assert_eq!(Arc::weak_count(&re), 1);
        let mut limit = [b'z'; 64];
        limit[62..].copy_from_slice(b":8");
        let wide: Vec<_> = "ac:19;π"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        for text in [
            RegExpInput::Latin1(b"cd:34;foo"),
            RegExpInput::Latin1(b"cd:34!foo"),
            RegExpInput::Latin1(b"cd:34;fo!"),
            RegExpInput::Latin1(b"cd:34;\xe9"),
            RegExpInput::Latin1(&limit),
            RegExpInput::Latin1(&[b'c'; 65]),
            RegExpInput::Utf16(&wide),
        ] {
            for start in [0, 1] {
                for budget in [TRIAL_STEPS, 0, 1, 9, MAX_BACKTRACK_STEPS] {
                    let expected = re.exec_at_budgeted(text, start, budget);
                    let test = re.test_at_budgeted_with_scratch(text, start, budget, &mut control);
                    for _ in 0..2 {
                        let got = re.short_exec(text, start, budget, &mut active);
                        assert_eq!(format!("{got:?}"), format!("{expected:?}"));
                        let got = re.short_test(text, start, budget, &mut active);
                        assert_eq!(format!("{got:?}"), format!("{test:?}"));
                    }
                }
            }
        }
        active.reset_for_reuse();
        assert_eq!(Arc::weak_count(&re), 0);
    }

    #[test]
    fn class_reuse_keeps_the_subject_and_last_index_live() {
        let bytes = ibex_compile::compile_source(
            r#"
            const rx = /^([a-z]+):([0-9]+)(?:;([^!]{1,12}))?$/g;
            let previous;
            for (let i = 0; i < 48; ++i) {
                let text = (i & 1) ? "cd:34;foo" : "zz:81;bar";
                rx.lastIndex = 0;
                let match = rx.exec(text);
                if (match === previous || match.input !== text || match[0] !== text ||
                    match[1] !== text.slice(0, 2) || match[3] !== text.slice(6) ||
                    rx.lastIndex !== text.length) throw 1;
                match[1] = null;
                previous = match;
            }
            globalThis.end = rx.lastIndex;
        "#,
            &ibex_compile::CompileOptions::classic_script(),
        )
        .unwrap();
        let mut fuel = None;
        for stress in [false, true] {
            for step in [1_000_000, u64::MAX] {
                let mut vm = Vm::new(VmConfig {
                    fuel_budget: step,
                    ..VmConfig::default()
                })
                .unwrap();
                vm.heap.gc_stress = stress;
                vm.state.gc_stress = u32::from(stress);
                vm.run_module(bytes.clone()).unwrap();
                assert_eq!(vm.get_global("end").as_f64(), Some(9.0));
                assert_eq!(vm.fuel_spent(), *fuel.get_or_insert(vm.fuel_spent()));
            }
        }
    }

    #[test]
    fn compiled_alphabet_respects_the_auxiliary_limit() {
        for deficit in [0, 1] {
            let mut vm = Vm::new(VmConfig::default()).unwrap();
            vm.sync_kernel_aux_bytes().unwrap();
            let (_, re) = vm.regexps.compile_or_get(RECORD, 0).unwrap();
            let bytes = re.alphabet.as_ref().unwrap().bytes();
            assert_eq!(bytes, 128);
            let needed = vm.kernel_aux_bytes_estimate() - vm.kernel_aux_charged_bytes;
            assert!(needed >= bytes);
            vm.heap
                .charge_aux(vm.heap.max_heap_bytes - vm.heap.charged_bytes() - needed + deficit)
                .unwrap();
            assert_eq!(vm.sync_regexp_aux_bytes(None).is_err(), deficit != 0);
            assert_eq!(vm.memory_exhausted(), deficit != 0);
        }
    }
}
