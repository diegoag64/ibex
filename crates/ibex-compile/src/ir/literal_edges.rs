//! Specialize a fallthrough edge carrying a known literal into a shared block.
//! @ref LLP 0001#35-typescript-frontend-and-aot-compiler-ibex-compile — literal branch threading

use std::collections::BTreeMap;

use super::{Instruction, Ir, Label, Opcode, Registers};

fn singleton(inst: &Instruction) -> Option<(u8, Opcode)> {
    let Instruction::Bytes(bytes) = inst else {
        return None;
    };
    let op = Opcode::from_u8(*bytes.first()?)?;
    matches!(
        op,
        Opcode::LoadUndef | Opcode::LoadNull | Opcode::LoadTrue | Opcode::LoadFalse
    )
    .then(|| (bytes[1], op))
}

struct Route {
    exit: usize,
    conditional: Option<usize>,
}

// Follow forward edges only. A skipped store must be dead at every exit.
// Retain at most one unresolved comparison so a specialized path adds at most two jumps.
fn trace(
    ir: &Ir,
    start: usize,
    seed: u8,
    value: Opcode,
    labels: &[usize],
    live: &mut Option<Vec<Registers>>,
) -> Option<Route> {
    let mut pc = start;
    while matches!(ir.instructions.get(pc), Some(Instruction::Bytes(b)) if b.is_empty()) {
        pc += 1;
    }
    if !matches!(ir.instructions.get(pc), Some(Instruction::Label(_))) {
        return None;
    }
    let mut known = [None; 256];
    known[seed as usize] = Some(value);
    let mut skipped_writes = Registers::default();
    let mut conditional = None;
    let mut folded = false;
    let mut skipped = 0;
    for _ in 0..32 {
        let inst = ir.instructions.get(pc)?;
        if let Some((reg, literal)) = singleton(inst) {
            known[reg as usize] = Some(literal);
            skipped_writes.insert(reg);
            skipped += 1;
            pc += 1;
            continue;
        }
        match inst {
            Instruction::Label(_) => pc += 1,
            Instruction::Bytes(b) if b.is_empty() => pc += 1,
            Instruction::Branch {
                op, regs, target, ..
            } if labels[target.0] > pc => {
                let taken = match *op {
                    Opcode::Jmp => Some(true),
                    Opcode::JStrictEq | Opcode::JStrictNeq => known[regs[0] as usize]
                        .zip(known[regs[1] as usize])
                        .map(|(a, b)| (a == b) == (*op == Opcode::JStrictEq)),
                    Opcode::JTrue | Opcode::JFalse => known[regs[0] as usize]
                        .map(|k| (k == Opcode::LoadTrue) == (*op == Opcode::JTrue)),
                    Opcode::JNullish | Opcode::JNotNullish => known[regs[0] as usize].map(|k| {
                        matches!(k, Opcode::LoadNull | Opcode::LoadUndef)
                            == (*op == Opcode::JNullish)
                    }),
                    _ => break,
                };
                if let Some(take) = taken {
                    folded |= *op != Opcode::Jmp;
                    skipped += 1;
                    pc = if take { labels[target.0] } else { pc + 1 };
                } else {
                    if conditional.is_some()
                        || !regs.iter().any(|&r| known[r as usize].is_some())
                        || regs.iter().any(|&r| skipped_writes.contains(r))
                    {
                        break;
                    }
                    conditional = Some((pc, skipped_writes));
                    pc = labels[target.0];
                }
            }
            _ => break,
        }
    }
    if !folded || skipped < 2 || pc >= ir.instructions.len() {
        return None;
    }
    let live = live.get_or_insert_with(|| ir.liveness());
    if skipped_writes.intersects(live[pc])
        || conditional.is_some_and(|(index, writes)| writes.intersects(live[index + 1]))
    {
        return None;
    }
    Some(Route {
        exit: pc,
        conditional: conditional.map(|(index, _)| index),
    })
}

impl Ir {
    pub(super) fn thread_literal_edges(&mut self) {
        let mut labels = vec![usize::MAX; self.labels];
        for (i, inst) in self.instructions.iter().enumerate() {
            if let Instruction::Label(label) = inst {
                labels[label.0] = i;
            }
        }
        let mut live = None;
        let mut routes = BTreeMap::new();
        let mut anchors = BTreeMap::new();
        let mut next_label = self.labels;
        for (i, inst) in self.instructions.iter().enumerate() {
            let Some((seed, value)) = singleton(inst) else {
                continue;
            };
            let Some(route) = trace(self, i + 1, seed, value, &labels, &mut live) else {
                continue;
            };
            let mut label_at = |index| {
                *anchors.entry(index).or_insert_with(|| {
                    let label = Label(next_label);
                    next_label += 1;
                    label
                })
            };
            let target = label_at(route.exit);
            let mut extra = Vec::with_capacity(2);
            let exit = if let Some(guard) = route.conditional {
                let mut branch = self.instructions[guard].clone();
                if let Instruction::Branch { target: taken, .. } = &mut branch {
                    *taken = target;
                }
                extra.push(branch);
                label_at(guard + 1)
            } else {
                target
            };
            extra.push(Instruction::Branch {
                op: Opcode::Jmp,
                regs: Vec::new(),
                imm: None,
                target: exit,
                wide: false,
            });
            routes.insert(i, extra);
        }
        if routes.is_empty() {
            return;
        }
        self.labels = next_label;
        let instructions = std::mem::take(&mut self.instructions);
        let spans = std::mem::take(&mut self.spans);
        for (i, (inst, span)) in instructions.into_iter().zip(spans).enumerate() {
            if let Some(label) = anchors.remove(&i) {
                self.instructions.push(Instruction::Label(label));
                self.spans.push(span);
            }
            self.instructions.push(inst);
            self.spans.push(span);
            if let Some(extra) = routes.remove(&i) {
                self.spans.extend(std::iter::repeat_n(span, extra.len()));
                self.instructions.extend(extra);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_literal_stores_must_be_dead_on_both_exits() {
        for (live_on_fallthrough, live_at_target) in [(false, false), (true, false), (false, true)]
        {
            let mut ir = Ir::default();
            let join = ir.label();
            let check_sentinel = ir.label();
            let check_undefined = ir.label();
            let end = ir.label();

            ir.branch(Opcode::JTrue, &[5], join);
            ir.emit(Opcode::LoadUndef, &[0]);
            ir.bind(join);
            ir.emit(Opcode::LoadFalse, &[1]);
            ir.branch(Opcode::JStrictNeq, &[0, 1], check_sentinel);
            ir.emit(Opcode::RetUndef, &[]);
            ir.bind(check_sentinel);
            ir.branch(Opcode::JStrictNeq, &[0, 2], check_undefined);
            ir.emit(Opcode::Ret, &[if live_on_fallthrough { 1 } else { 0 }]);
            ir.bind(check_undefined);
            ir.emit(Opcode::LoadUndef, &[3]);
            ir.branch(Opcode::JStrictEq, &[0, 3], end);
            ir.emit(Opcode::RetUndef, &[]);
            ir.bind(end);
            ir.emit(Opcode::Ret, &[if live_at_target { 3 } else { 0 }]);

            ir.thread_literal_edges();
            let retained_guard = matches!(&ir.instructions[2],
                Instruction::Branch { op: Opcode::JStrictNeq, regs, .. } if regs == &[0, 2]);
            assert_eq!(retained_guard, !live_on_fallthrough && !live_at_target);
        }
    }
}
