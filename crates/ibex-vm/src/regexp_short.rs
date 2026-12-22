//! @ref LLP 0003#2 — short repeated matches use complete subject keys.
//! A cache entry saves only matcher offsets and the exact step count.
use super::{CompiledRegExp, MatchTag, RegExpInput, SHORT_LIMIT, SHORT_SLOTS, ShortMatches};

impl CompiledRegExp {
    // Low four bits distinguish test from exec, ordinary from trial budgets,
    // and Latin-1 from UTF-16. Never share a result across input encodings.
    pub(super) fn short_key<'a>(
        &self,
        input: RegExpInput<'a>,
        start: usize,
        mode: u8,
        key: &'a mut [u8; SHORT_LIMIT],
    ) -> Option<(&'a [u8], MatchTag)> {
        if mode == 0 || start > input.len() || input.len() > SHORT_LIMIT {
            return None;
        }
        let tag = (start as u16) << 4 | u16::from(mode);
        let alphabet = self.alphabet.as_ref();
        match input {
            RegExpInput::Latin1(bytes) => {
                let text = match alphabet {
                    Some(map) => map.classify(bytes, key),
                    None => bytes,
                };
                Some((text, tag))
            }
            RegExpInput::Utf16(bytes) => {
                let (units, rest) = bytes.as_chunks::<2>();
                if !rest.is_empty() {
                    return None;
                }
                // Each unit below 255 occupies one byte. Its ASCII symbol
                // stays below 128. Larger units, including unpaired surrogates,
                // retain both original bytes after the reserved marker.
                let mut pos = 0;
                for &pair in units {
                    let unit = u16::from_le_bytes(pair);
                    if unit < 255 {
                        let b = unit as u8;
                        *key.get_mut(pos)? = alphabet.map_or(b, |map| map.symbol(b));
                        pos += 1;
                    } else {
                        key.get_mut(pos..pos + 3)?
                            .copy_from_slice(&[255, pair[0], pair[1]]);
                        pos += 3;
                    }
                }
                Some((&key[..pos], tag + 4))
            }
        }
    }
}

impl ShortMatches {
    pub(super) fn select(
        &mut self,
        ptr: *const CompiledRegExp,
        text: &[u8],
        mode: MatchTag,
        hash: u32,
    ) -> (usize, bool) {
        // Probe four locations so keys sharing their first and last
        // characters can coexist.
        let seed = hash ^ text.len() as u32 ^ (u32::from(mode) << 3);
        let mut mixed = seed.wrapping_mul(0x9e37_79b9);
        let mut choices = [0; 4];
        for i in &mut choices {
            *i = ((u64::from(mixed) * SHORT_SLOTS as u64) >> 32) as usize;
            mixed = (mixed ^ mixed.rotate_left(15)).wrapping_mul(0xab83_79a5);
        }
        let mut victim = choices[0];
        let mut score = u8::MAX;
        for i in choices {
            let entry = &mut self.entries[i];
            // Weak keeps the address reserved. A hash match alone never
            // authorizes reusing a match result, including a failed match.
            if entry.program.as_ptr() == ptr
                && entry.mode == mode
                && entry.length as usize == text.len()
                && &entry.text.as_flattened()[..text.len()] == text
            {
                entry.life = (entry.life + 3).min(16);
                return (i, true);
            }
            if entry.life < score {
                score = entry.life;
                victim = i;
            }
        }
        // Age contested slots so previously popular entries lose priority.
        if score != 0 {
            for i in choices {
                self.entries[i].life = self.entries[i].life.saturating_sub(1);
            }
        }
        (victim, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regexp::{
        FLAG_G, FLAG_I, FLAG_M, FLAG_U, FLAG_Y, MAX_BACKTRACK_STEPS, compile_regexp,
    };
    use crate::regexp_es2024::TRIAL_STEPS;
    use crate::regexp_exec::ExecScratch;
    use std::sync::Arc;

    #[test]
    fn packed_units_separate_offsets_widths_and_escaped_values() {
        let re = compile_regexp(r"(.)\1", FLAG_U).unwrap();
        let key = |subject, start, mode| {
            re.short_key(subject, start, mode, &mut [0; SHORT_LIMIT])
                .map(|(bytes, tag)| (bytes.to_vec(), tag))
        };
        let narrow = RegExpInput::Latin1(b"xx");
        let wide = RegExpInput::Utf16(b"x\0x\0");
        assert_ne!(key(narrow, 0, 1), key(wide, 0, 1));
        assert_ne!(key(wide, 0, 1), key(wide, 1, 1));
        assert_ne!(key(wide, 1, 2), key(wide, 1, 3));
        assert!(key(wide, 3, 1).is_none());
        assert!(key(wide, 0, 0).is_none());
        let mut bytes = vec![0u8; (SHORT_LIMIT - 3) * 2];
        bytes.extend_from_slice(&255u16.to_le_bytes());
        let escaped = key(RegExpInput::Utf16(&bytes), 0, 1).unwrap();
        assert_eq!(escaped.0.len(), SHORT_LIMIT);
        let mut changed = bytes.clone();
        *changed.last_mut().unwrap() = 0xd8;
        assert_ne!(Some(escaped), key(RegExpInput::Utf16(&changed), 0, 1));
        let mut long = changed.clone();
        long.extend_from_slice(&[0, 0]);
        assert!(key(RegExpInput::Utf16(&long), 0, 1).is_none());
    }

    #[test]
    fn cached_wide_captures_and_steps_match_each_entry_point() {
        let mut active = ExecScratch::default();
        let mut plain = ExecScratch::default();
        for (source, flags) in [
            (r"^([a-z]+):([0-9]+)(?:;([^!]{1,12}))?$", FLAG_G),
            (r"([A-Z]+)\1", FLAG_I | FLAG_U),
            (r"(?:^|\s)(.+?)(\d+)", FLAG_M | FLAG_Y),
            (r"(.)(?=.)", FLAG_U),
        ] {
            let re = Arc::new(compile_regexp(source, flags).unwrap());
            for text in ["ab:13;π", "xy:24;π", "ab:1!;π", "a😀9", "xxXx", "x\nk83"] {
                let mut data: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
                for suffix in [None, Some(0xdc00u16)] {
                    if let Some(unit) = suffix {
                        data.extend_from_slice(&unit.to_le_bytes());
                    }
                    let input = RegExpInput::Utf16(&data);
                    for start in [0, 1, 2, input.len()] {
                        for budget in [MAX_BACKTRACK_STEPS, TRIAL_STEPS, 0, 1, 7] {
                            let expected = re.exec_at_budgeted(input, start, budget);
                            let test =
                                re.test_at_budgeted_with_scratch(input, start, budget, &mut plain);
                            for _ in 0..2 {
                                let got = re.short_exec(input, start, budget, &mut active);
                                assert_eq!(format!("{got:?}"), format!("{expected:?}"));
                                let got = re.short_test(input, start, budget, &mut active);
                                assert_eq!(format!("{got:?}"), format!("{test:?}"));
                            }
                        }
                    }
                }
            }
            assert!(Arc::weak_count(&re) > 0);
            active.reset_for_reuse();
            assert_eq!(Arc::weak_count(&re), 0);
        }
    }
}
