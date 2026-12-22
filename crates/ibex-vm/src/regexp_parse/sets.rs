//! @ref LLP 0003#2-pure-rust-regexp-engine-cratesibex-vmsrcregexprs — code-point set expressions.
use super::{Ast, CharClass, Parser};
use std::collections::BTreeSet;

// Keep the ordinary code-point expression separate. In particular the prefix
// "a" cannot satisfy an intersection with the string "ab".
pub(super) struct Set {
    points: Ast,
    words: BTreeSet<Box<[u32]>>,
    may_contain_strings: bool,
}

impl Set {
    fn points(cc: CharClass) -> Self {
        Self {
            points: Ast::Class(cc),
            words: BTreeSet::new(),
            may_contain_strings: false,
        }
    }

    fn insert(&mut self, mut word: Vec<u32>, icase: bool) {
        if let [cp] = word.as_slice() {
            let Ast::Class(cc) = &mut self.points else {
                unreachable!()
            };
            cc.add_cp(*cp, icase);
        } else {
            self.may_contain_strings = true;
            if icase {
                for cp in &mut word {
                    *cp = crate::regexp_canon::canonicalize_cp(*cp, true);
                }
            }
            self.words.insert(word.into_boxed_slice());
        }
    }

    pub(super) fn into_ast(mut self) -> Ast {
        if self.words.is_empty() {
            return self.points;
        }
        let empty = self.words.remove(&[][..]);
        let mut arms = Vec::new();
        if !self.words.is_empty() {
            arms.push(Ast::Strings(self.words.into_iter().collect()));
        }
        arms.push(self.points);
        if empty {
            arms.push(Ast::Empty);
        }
        Ast::Alt(arms)
    }
}

impl Parser {
    fn set_operator(&self) -> Option<u16> {
        let ch = self.peek()?;
        (matches!(ch, 0x26 | 0x2d) && self.units.get(self.pos + 1) == Some(&ch)).then_some(ch)
    }

    fn set_char(&mut self, class: &mut CharClass) -> Result<Option<u32>, String> {
        let ch = self.peek().ok_or("Unterminated Unicode set")?;
        let next = self.units.get(self.pos + 1).copied();
        if ch == 0x5c
            && let Some(escaped) = next
        {
            if escaped == b'q' as u16 {
                return Err("Invalid nested Unicode set string".into());
            }
            if escaped < 128 && b"&-!#%,:;<=>@`~".contains(&(escaped as u8)) {
                self.pos += 2;
                return Ok(Some(escaped as u32));
            }
        }
        if ch < 128
            && (b"()[]{}/-|".contains(&(ch as u8))
                || (next == Some(ch) && b"!#$%&*+,.:;<=>?@^`~".contains(&(ch as u8))))
        {
            return Err("Reserved Unicode set punctuator".into());
        }
        self.parse_class_atom(class, self.icase())
    }

    // Caller is immediately after \p or \P. Leave the cursor alone for
    // code-point properties and malformed escapes handled by the ordinary parser.
    pub(super) fn string_property(&mut self, negated: bool) -> Result<Option<Set>, String> {
        if self.peek() != Some(0x7b) {
            return Ok(None);
        }
        let tail = &self.units[self.pos + 1..];
        let Some(n) = tail.iter().take(40).position(|&u| u == 0x7d) else {
            return Ok(None);
        };
        let name = String::from_utf16_lossy(&tail[..n]);
        if !matches!(
            name.as_str(),
            "RGI_Emoji"
                | "Basic_Emoji"
                | "Emoji_Keycap_Sequence"
                | "RGI_Emoji_Modifier_Sequence"
                | "RGI_Emoji_Flag_Sequence"
                | "RGI_Emoji_Tag_Sequence"
                | "RGI_Emoji_ZWJ_Sequence"
        ) {
            return Ok(None);
        }
        if negated {
            return Err("Cannot complement a Unicode property of strings".into());
        }
        self.pos += n + 2;
        self.emoji_property(&name).map(Some)
    }

    #[cfg(not(feature = "intl"))]
    fn emoji_property(&self, name: &str) -> Result<Set, String> {
        Err(format!("Unicode property {name} requires the intl feature"))
    }

    #[cfg(feature = "intl")]
    fn emoji_property(&self, name: &str) -> Result<Set, String> {
        let mut set = Set::points(CharClass::new(false));
        for s in include_str!(concat!(env!("OUT_DIR"), "/emoji-17.txt")).lines() {
            let group = if s.contains('\u{200d}') {
                "RGI_Emoji_ZWJ_Sequence"
            } else if s.ends_with('\u{20e3}') {
                "Emoji_Keycap_Sequence"
            } else if s.ends_with('\u{e007f}') {
                "RGI_Emoji_Tag_Sequence"
            } else if s.chars().count() == 1 || s.ends_with('\u{fe0f}') {
                "Basic_Emoji"
            } else if matches!(s.chars().next(), Some('\u{1f1e6}'..='\u{1f1ff}')) {
                "RGI_Emoji_Flag_Sequence"
            } else {
                "RGI_Emoji_Modifier_Sequence"
            };
            if name == "RGI_Emoji" || group == name {
                set.insert(s.chars().map(u32::from).collect(), self.icase());
            }
        }
        Ok(set)
    }

    fn quoted_strings(&mut self) -> Result<Set, String> {
        self.pos += 2;
        self.expect(b'{')?;
        let mut set = Set::points(CharClass::new(false));
        let mut word = Vec::new();
        loop {
            match self.peek() {
                Some(ch @ (0x7c | 0x7d)) => {
                    self.pos += 1;
                    set.insert(std::mem::take(&mut word), self.icase());
                    if ch == 0x7d {
                        return Ok(set);
                    }
                }
                _ => {
                    let cp = self
                        .set_char(&mut CharClass::new(false))?
                        .ok_or("Expected character in Unicode set string")?;
                    word.push(cp);
                }
            }
        }
    }

    pub(super) fn parse_unicode_set(&mut self, depth: usize) -> Result<Ast, String> {
        self.parse_set(depth).map(Set::into_ast)
    }

    fn parse_set(&mut self, depth: usize) -> Result<Set, String> {
        if depth >= 64 {
            return Err("Unicode set nesting limit exceeded".into());
        }
        self.pos += 1; // [
        let negate = self.peek() == Some(0x5e);
        self.pos += usize::from(negate);
        let mut operands = Vec::new();
        let mut op = None;
        let mut range = false;
        while self.peek() != Some(0x5d) {
            if !operands.is_empty() {
                let next = self.set_operator();
                if operands.len() == 1 {
                    op = next;
                }
                if next != op || (range && op.is_some()) {
                    return Err("Mixed Unicode set operations require nested brackets".into());
                }
                if next.is_some() {
                    self.pos += 2;
                }
            }
            if self.peek() == Some(0x5b) {
                operands.push(self.parse_set(depth + 1)?);
                continue;
            }
            if self.peek() == Some(0x5c) {
                match self.units.get(self.pos + 1).copied() {
                    Some(0x71) => {
                        operands.push(self.quoted_strings()?);
                        continue;
                    }
                    Some(c @ (0x70 | 0x50)) => {
                        self.pos += 2;
                        if let Some(set) = self.string_property(c == 0x50)? {
                            operands.push(set);
                            continue;
                        }
                        self.pos -= 2;
                    }
                    _ => {}
                }
            }
            let mut cc = CharClass::new(false);
            let lo = self.set_char(&mut cc)?;
            if self.peek() == Some(0x2d) && self.set_operator().is_none() {
                self.pos += 1;
                let hi = self.set_char(&mut cc)?;
                match (lo, hi) {
                    (Some(lo), Some(hi)) if lo <= hi && op.is_none() => {
                        cc.add_cp_range(lo, hi, self.icase())
                    }
                    _ => return Err("Invalid Unicode set range".into()),
                }
                range = true;
            } else if let Some(cp) = lo {
                cc.add_cp(cp, self.icase());
            }
            operands.push(Set::points(cc));
        }
        self.pos += 1; // ]
        let assertion = |inner, positive| Ast::Lookaround {
            inner: Box::new(inner),
            positive,
            behind: false,
        };
        let mut result = if let Some(op) = op {
            let mut iter = operands.into_iter();
            let mut first = iter.next().unwrap();
            let mut terms = Vec::new();
            for item in iter {
                let intersect = op == 0x26;
                if intersect {
                    first.may_contain_strings &= item.may_contain_strings;
                }
                first.words.retain(|w| item.words.contains(w) == intersect);
                terms.push(assertion(item.points, intersect));
            }
            terms.push(first.points);
            first.points = Ast::Seq(terms);
            first
        } else {
            let mut words = BTreeSet::new();
            let mut points = Vec::new();
            let mut may_contain_strings = false;
            for item in operands {
                points.push(item.points);
                words.extend(item.words);
                may_contain_strings |= item.may_contain_strings;
            }
            let points = match points.len() {
                0 => Ast::Class(CharClass::new(false)),
                1 => points.pop().unwrap(),
                _ => Ast::Alt(points),
            };
            Set {
                points,
                words,
                may_contain_strings,
            }
        };
        if negate {
            if result.may_contain_strings {
                return Err("Cannot complement a Unicode set containing strings".into());
            }
            result.points = Ast::Seq(vec![
                assertion(result.points, false),
                Ast::Class(CharClass::new(true)),
            ]);
        }
        Ok(result)
    }
}
