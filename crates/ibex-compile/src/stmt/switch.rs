//! Lower integer, string and general switches while preserving case order.
use super::*;
use crate::{ir::Label, resumable::expr_suspends};
use ibex_bc::spec::{TYPEOF_TAG_NEGATE, TYPEOF_TAG_STRING};

impl<'a> Lower<'_, '_, 'a> {
    pub(super) fn switch(&mut self, statement: &SwitchStatement<'a>) -> Result<()> {
        if let Some(scope) = statement.scope_id.get() {
            self.enter_scope(scope)?;
        }
        let discriminant = self.expr(&statement.discriminant)?;
        self.reset_completion();
        let spill_mark = self.spill_mark();
        let disc_slot = if self.is_resumable()
            && statement
                .cases
                .iter()
                .any(|c| c.test.as_ref().is_some_and(expr_suspends))
        {
            Some(self.spill(discriminant)?)
        } else {
            None
        };
        let mark = self.mark();
        let end = self.ir.label();
        let labels = statement
            .cases
            .iter()
            .map(|_| self.ir.label())
            .collect::<Vec<_>>();
        let mut default = end;
        let mut int_cases: Option<Vec<(i32, Label)>> =
            if disc_slot.is_none() && statement.cases.len() >= 6 {
                Some(Vec::with_capacity(statement.cases.len()))
            } else {
                None
            };
        if let Some(ref mut ic) = int_cases {
            let mut seen = std::collections::HashSet::with_capacity(statement.cases.len());
            for (case, &label) in statement.cases.iter().zip(&labels) {
                if let Some(test) = &case.test {
                    if let Some(n) = self.numeric_constant(test)
                        && n.is_finite()
                        && n.fract() == 0.0
                        && n >= (i32::MIN as f64)
                        && n <= (i32::MAX as f64)
                    {
                        let iv = n as i32; // normalizes -0.0 to 0, matching ES2024 `===`
                        if seen.insert(iv) {
                            ic.push((iv, label));
                        }
                    } else {
                        int_cases = None;
                        break;
                    }
                } else {
                    default = label;
                }
            }
        }
        if let Some(mut sorted) = int_cases
            && sorted.len() >= 6
        {
            sorted.sort_by_key(|&(v, _)| v);
            // Sound ES2024 guard: non-numbers and NaN jump straight to `default` without
            // invoking `ToPrimitive`/`valueOf` or matching numeric coercions like `"5"`.
            let ty = self.alloc()?;
            let num_s = self.alloc()?;
            self.emit(Opcode::TypeOf, &[ty, discriminant]);
            self.string(num_s, "number");
            self.ir.branch(Opcode::JStrictNeq, &[ty, num_s], default);
            self.ir
                .branch(Opcode::JStrictNeq, &[discriminant, discriminant], default);
            self.release(mark);
            self.emit_switch_bsearch(discriminant, &sorted, default, mark)?;
        } else if !self.try_string_switch(statement, discriminant, &labels, end)? {
            default = end;
            for (case, &label) in statement.cases.iter().zip(&labels) {
                if let Some(test) = &case.test {
                    let disc = if let Some(slot) = disc_slot {
                        let r = self.alloc()?;
                        self.load_spill(r, slot)?;
                        r
                    } else {
                        discriminant
                    };
                    if let Some(imm) = crate::loops::i8_const_expr(test) {
                        self.ir
                            .branch(Opcode::JStrictEqI8, &[disc, imm as u8], label);
                    } else {
                        let test = self.expr(test)?;
                        self.ir.branch(Opcode::JStrictEq, &[disc, test], label);
                    }
                    self.release(mark);
                } else {
                    default = label;
                }
            }
            self.ir.jump(default);
        }
        self.release_spill(spill_mark);
        let names = std::mem::take(&mut self.pending_labels);
        let depth = self.finalizers.len();
        self.controls.push(Control {
            labels: names,
            break_to: end,
            continue_to: None,
            break_finally_depth: depth,
            continue_finally_depth: depth,
            unlabeled_break: true,
        });
        for (case, label) in statement.cases.iter().zip(labels) {
            self.ir.bind(label);
            self.statements_with_type_shadows(&case.consequent)?;
        }
        self.controls.pop();
        self.ir.bind(end);
        Ok(())
    }

    /// @ref LLP 0001#35-typescript-frontend-and-aot-compiler-ibex-compile — literal string switches
    fn try_string_switch(
        &mut self,
        statement: &SwitchStatement<'a>,
        discriminant: u8,
        labels: &[Label],
        end: Label,
    ) -> Result<bool> {
        // The length and a search pivot must fit in the function's register window.
        let mark = self.mark();
        if statement.cases.len() < 12 || mark + 2 > 256 {
            return Ok(false);
        }
        let mut buckets = std::collections::BTreeMap::<i32, Vec<(&[u8], Label)>>::new();
        let mut default = end;
        for (case, &target) in statement.cases.iter().zip(labels) {
            match &case.test {
                None => default = target,
                Some(Expression::StringLiteral(lit)) => {
                    let Ok(length) = i32::try_from(lit.value.len_utf16()) else {
                        return Ok(false);
                    };
                    buckets
                        .entry(length)
                        .or_default()
                        .push((lit.value.as_bytes(), target));
                }
                Some(_) => return Ok(false),
            }
        }
        if buckets.len() < 3 {
            return Ok(false);
        }

        self.ir
            .branch_typeof(discriminant, TYPEOF_TAG_STRING | TYPEOF_TAG_NEGATE, default);
        let length = self.alloc()?;
        self.emit(Opcode::GetLength, &[length, discriminant]);
        let targets: Vec<_> = buckets.keys().map(|&n| (n, self.ir.label())).collect();
        self.emit_switch_bsearch(length, &targets, default, self.mark())?;
        self.release(mark);
        let literal = self.alloc()?;
        for ((_, cases), (_, label)) in buckets.into_iter().zip(targets) {
            self.ir.bind(label);
            for (bytes, target) in cases {
                self.string_wtf8(literal, bytes);
                self.ir
                    .branch(Opcode::JStrictEq, &[discriminant, literal], target);
            }
            self.ir.jump(default);
        }
        self.release(mark);
        Ok(true)
    }

    fn emit_switch_bsearch(
        &mut self,
        disc: u8,
        cases: &[(i32, Label)],
        default: Label,
        mark: u16,
    ) -> Result<()> {
        if cases.len() <= 3 {
            for &(val, lbl) in cases {
                if let Ok(imm) = i8::try_from(val) {
                    self.ir.branch(Opcode::JStrictEqI8, &[disc, imm as u8], lbl);
                } else {
                    let c = self.alloc()?;
                    self.number(c, val as f64)?;
                    self.ir.branch(Opcode::JStrictEq, &[disc, c], lbl);
                }
                self.release(mark);
            }
            self.ir.jump(default);
            return Ok(());
        }
        let mid = cases.len() / 2;
        let (mid_val, mid_lbl) = cases[mid];
        let pivot = self.alloc()?;
        self.number(pivot, mid_val as f64)?;
        self.ir.branch(Opcode::JStrictEq, &[disc, pivot], mid_lbl);
        let left_lbl = self.ir.label();
        self.ir.branch(Opcode::JLessN, &[disc, pivot], left_lbl);
        self.release(mark);
        self.emit_switch_bsearch(disc, &cases[mid + 1..], default, mark)?;
        self.ir.bind(left_lbl);
        self.emit_switch_bsearch(disc, &cases[..mid], default, mark)
    }
}
