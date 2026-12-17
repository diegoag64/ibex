//! @ref LLP 0003#2-pure-rust-regexp-engine-cratesibex-vmsrcregexprs — code-point set expressions.
use super::{Ast, CharClass, Parser};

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
                return Err("String-valued Unicode sets are unsupported".into());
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

    // Each operand consumes one code point. Test other operands at the
    // same offset with assertions, then consume the first. This reuses the
    // normal engine's matching, backtracking and step budgets.
    pub(super) fn parse_unicode_set(&mut self, depth: usize) -> Result<Ast, String> {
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
                operands.push(self.parse_unicode_set(depth + 1)?);
                continue;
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
            operands.push(Ast::Class(cc));
        }
        self.pos += 1; // ]
        let assertion = |inner, positive| Ast::Lookaround {
            inner: Box::new(inner),
            positive,
            behind: false,
        };
        let expr = if let Some(op) = op {
            let mut iter = operands.into_iter();
            let first = iter.next().unwrap();
            let mut terms: Vec<_> = iter.map(|item| assertion(item, op == 0x26)).collect();
            terms.push(first);
            Ast::Seq(terms)
        } else {
            match operands.len() {
                0 => Ast::Class(CharClass::new(false)),
                1 => operands.pop().unwrap(),
                _ => Ast::Alt(operands),
            }
        };
        if negate {
            Ok(Ast::Seq(vec![
                assertion(expr, false),
                Ast::Class(CharClass::new(true)),
            ]))
        } else {
            Ok(expr)
        }
    }
}
