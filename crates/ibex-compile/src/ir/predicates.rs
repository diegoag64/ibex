//! Carry logical operators through a condition all the way to its two
//! continuations. The intermediate value is only needed when it escapes.
//! @ref LLP 0007.014#2.4 — test the outgoing live sets, including both
//! successors of a conditional and exceptional continuations.
use super::{Instruction, Ir, Label, Opcode, Registers, operands};
use Opcode::*;
use ibex_bc::spec::{TYPEOF_TAG_BOOLEAN as BOOL, TYPEOF_TAG_NEGATE as NEGATE};
use std::collections::BTreeMap;

fn labels(ir: &Ir) -> Vec<usize> {
    let mut position = vec![0; ir.labels];
    for (i, inst) in ir.instructions.iter().enumerate() {
        if let Instruction::Label(label) = inst {
            position[label.0] = i;
        }
    }
    position
}

fn used(ir: &Ir) -> Vec<bool> {
    let mut need = vec![false; ir.labels];
    for inst in &ir.instructions {
        if let Instruction::Branch { target, .. } = inst {
            need[target.0] = true;
        }
    }
    for &(a, b, h, _) in &ir.handlers {
        need[a.0] = true;
        need[b.0] = true;
        need[h.0] = true;
    }
    need
}

// A taken edge tells us the truthiness of the tested value. A join
// that consumes this fact can be skipped on this particular edge.
fn thread(ir: &mut Ir) {
    let pos = labels(ir);
    let mut targets = BTreeMap::new();
    let mut replacements = vec![];
    for (i, inst) in ir.instructions.iter().enumerate() {
        let Instruction::Branch {
            op, regs, target, ..
        } = inst
        else {
            continue;
        };
        if !matches!(op, JTrue | JFalse) || pos[target.0] <= i {
            continue;
        }
        let mut at = pos[target.0];
        let mut result = None;
        for _ in 0..32 {
            match ir.instructions.get(at) {
                Some(Instruction::Label(_)) => at += 1,
                Some(Instruction::Bytes(b)) if b.is_empty() => at += 1,
                Some(Instruction::Branch {
                    op: k,
                    regs: rs,
                    target: dest,
                    ..
                }) if matches!(k, JTrue | JFalse) && rs == regs => {
                    if op == k {
                        let next = pos[dest.0];
                        // A single backward branch remains a single charge,
                        // provided its destination precedes this new site.
                        if next <= at {
                            if next < i {
                                result = Some(next);
                            }
                            break;
                        }
                        at = next;
                    } else {
                        at += 1;
                    }
                    result = Some(at);
                }
                _ => break,
            }
        }
        if let Some(dest) = result
            && dest < ir.instructions.len()
        {
            let label = if let Instruction::Label(label) = ir.instructions[dest] {
                label
            } else {
                let fresh = Label(ir.labels + targets.len());
                *targets.entry(dest).or_insert(fresh)
            };
            replacements.push((i, label));
        }
    }
    if replacements.is_empty() {
        return;
    }
    for (i, dst) in replacements {
        if let Instruction::Branch { target, .. } = &mut ir.instructions[i] {
            *target = dst;
        }
    }
    if !targets.is_empty() {
        ir.labels += targets.len();
        let old = std::mem::take(&mut ir.instructions);
        let spans = std::mem::take(&mut ir.spans);
        for (i, (inst, span)) in old.into_iter().zip(spans).enumerate() {
            if let Some(&label) = targets.get(&i) {
                ir.instructions.push(Instruction::Label(label));
                ir.spans.push(span);
            }
            ir.instructions.push(inst);
            ir.spans.push(span);
        }
    }
    let need = used(ir);
    for inst in &mut ir.instructions {
        if let Instruction::Label(label) = inst
            && !need[label.0]
        {
            *inst = Instruction::Bytes(vec![]);
        }
    }
}

#[derive(Clone, Copy, Default)]
enum Value {
    #[default]
    Unknown,
    TypeOf(u8, usize),
    Name(u8),
    Str,
    Nullish,
    I8(u8),
}

type Env = [Value; 256];

// A saved typeof result can outlive the source register's current
// value. Remember the write generation so that an overwrite through
// another instruction (including a branch) prevents re-testing it.
fn result(ir: &Ir, op: Opcode, b: &[u8], values: &Env, epochs: &[usize; 256]) -> Value {
    match op {
        LoadNull | LoadUndef => Value::Nullish,
        Mov => values[b[2] as usize],
        TypeOf => Value::TypeOf(b[2], epochs[b[2] as usize]),
        LoadStr | LoadStr16 | LoadStr8 => {
            let id = match op {
                LoadStr8 => b[2] as u32,
                LoadStr16 => u16::from_le_bytes([b[2], b[3]]) as u32,
                _ => u32::from_le_bytes([b[2], b[3], b[4], b[5]]),
            };
            ir.typeof_strs
                .get(&id)
                .copied()
                .map_or(Value::Str, Value::Name)
        }
        LoadZero => Value::I8(0),
        LoadOne => Value::I8(1),
        LoadI8 => Value::I8(b[2]),
        _ => Value::Unknown,
    }
}

fn predicate(
    op: Opcode,
    b: &[u8],
    taken: bool,
    env: &Env,
    epochs: &[usize; 256],
) -> Option<(Opcode, Vec<u8>, Option<u8>)> {
    if op == Not {
        return Some((if taken { JFalse } else { JTrue }, vec![b[2]], None));
    }
    if !matches!(op, StrictEq | StrictNeq | Eq | Neq) {
        return None;
    }
    let positive = taken == matches!(op, StrictEq | Eq);
    let strict = matches!(op, StrictEq | StrictNeq);
    let a = b[2];
    let b = b[3];
    for (l, r) in [(a, b), (b, a)] {
        let left = env[l as usize];
        let right = env[r as usize];

        if let (Value::TypeOf(src, gen_id), Value::Name(tag)) = (left, right)
            && epochs[src as usize] == gen_id
        {
            return Some((
                JTypeOf,
                vec![src],
                Some(tag | if positive { 0 } else { NEGATE }),
            ));
        }
        if !strict && matches!(right, Value::Nullish) {
            return Some((if positive { JNullish } else { JNotNullish }, vec![l], None));
        }
        if strict && let Value::I8(v) = right {
            return Some((
                if positive { JStrictEqI8 } else { JStrictNeqI8 },
                vec![l, v],
                None,
            ));
        }
    }
    // Keep the existing string comparison form. Rewriting pairs of string
    // literals as case dispatch would penalize short comparisons.
    if strict
        && ![a, b]
            .into_iter()
            .any(|r| matches!(env[r as usize], Value::Name(_) | Value::Str))
    {
        Some((
            if positive { JStrictEq } else { JStrictNeq },
            vec![a, b],
            None,
        ))
    } else {
        None
    }
}

fn dead(live: &[Registers], i: usize, target: usize, reg: u8) -> bool {
    !live.get(i + 1).is_some_and(|s| s.contains(reg)) && !live[target].contains(reg)
}

fn next(ir: &Ir, after: usize) -> Option<usize> {
    ((after + 1)..ir.instructions.len())
        .find(|&i| !matches!(&ir.instructions[i],Instruction::Bytes(b) if b.is_empty()))
}

fn invalidate(values: &mut Env, r: u8, epochs: &mut [usize; 256]) {
    values[r as usize] = Value::Unknown;
    epochs[r as usize] += 1;
}

fn fold(ir: &mut Ir) {
    let mut values = [Value::Unknown; 256];
    let mut epochs = [0; 256];
    let mut live = None;
    let pos = labels(ir);
    for i in 0..ir.instructions.len() {
        let b = match &ir.instructions[i] {
            Instruction::Label(_) => {
                values.fill(Value::Unknown);
                continue;
            }
            Instruction::Branch { op, regs, .. } => {
                if matches!(op, IterNext | IncAndJLessN) {
                    invalidate(&mut values, regs[0], &mut epochs);
                }
                continue;
            }
            Instruction::Bytes(b) if !b.is_empty() => b,
            _ => continue,
        };
        let Some(write) = operands(b).1 else { continue };
        let dst = b[write];
        let op = Opcode::from_u8(b[0]).unwrap();
        let new_value = result(ir, op, b, &values, &epochs);
        if matches!(op, Not | StrictEq | StrictNeq | Eq | Neq)
            && let Some(j) = next(ir, i)
            && let Instruction::Branch {
                op: k,
                regs,
                target,
                ..
            } = &ir.instructions[j]
            && matches!(k, JTrue | JFalse)
            && regs[0] == dst
            && let Some((op, regs, imm)) = predicate(op, b, *k == JTrue, &values, &epochs)
            && dead(
                live.get_or_insert_with(|| ir.liveness()),
                j,
                pos[target.0],
                dst,
            )
        {
            ir.instructions[j] = Instruction::Branch {
                op,
                regs,
                imm,
                target: *target,
                wide: false,
            };
            ir.instructions[i] = Instruction::Bytes(vec![]);
        }
        invalidate(&mut values, dst, &mut epochs);
        if !matches!(new_value,Value::TypeOf(src,_)if src==dst) {
            values[dst as usize] = new_value;
        }
    }
}

fn single(ir: &Ir, i: usize) -> Option<(Opcode, u8, u8, Label, usize, Opcode)> {
    let Instruction::Bytes(b) = &ir.instructions[i] else {
        return None;
    };
    let c = Opcode::from_u8(*b.first()?)?;
    if !matches!(c, LoadTrue | LoadFalse | LoadNull | LoadUndef) {
        return None;
    }
    let j = next(ir, i)?;
    let Instruction::Branch {
        op, regs, target, ..
    } = &ir.instructions[j]
    else {
        return None;
    };
    if !matches!(op, JStrictEq | JStrictNeq) || regs[0] == regs[1] {
        return None;
    }
    let x = if regs[0] == b[1] {
        regs[1]
    } else if regs[1] == b[1] {
        regs[0]
    } else {
        return None;
    };
    Some((c, b[1], x, *target, j, *op))
}

// a === true || a === false and its nullish equivalent can use a
// single tag test. Check both outgoing paths before dropping a load.
fn pairs(ir: &mut Ir) {
    let pos = labels(ir);
    let mut live = None;
    for i in 0..ir.instructions.len() {
        let Some((a, u, x, t, j, JStrictEq)) = single(ir, i) else {
            continue;
        };
        let Some(k) = next(ir, j) else {
            continue;
        };
        let Some((b, v, y, q, h, op)) = single(ir, k) else {
            continue;
        };
        if x != y || pos[t.0] <= h || pos[q.0] <= h {
            continue;
        }
        let negate = op == JStrictNeq;
        if !negate && q != t {
            continue;
        }
        if negate
            && !ir.instructions[h + 1..pos[t.0]].iter().all(|i| {
                matches!(i, Instruction::Label(_))
                    || matches!(i,Instruction::Bytes(b)if b.is_empty())
            })
        {
            continue;
        }
        let (op, imm) = match (a, b) {
            (LoadTrue, LoadFalse) | (LoadFalse, LoadTrue) => {
                (JTypeOf, Some(BOOL | if negate { NEGATE } else { 0 }))
            }
            (LoadNull, LoadUndef) | (LoadUndef, LoadNull) => {
                (if negate { JNotNullish } else { JNullish }, None)
            }
            _ => continue,
        };
        let live = live.get_or_insert_with(|| ir.liveness());
        if !dead(live, j, pos[t.0], u) || !dead(live, h, pos[q.0], v) {
            continue;
        }
        for idx in [i, j, k] {
            ir.instructions[idx] = Instruction::Bytes(vec![]);
        }
        ir.instructions[h] = Instruction::Branch {
            op,
            regs: vec![x],
            imm,
            target: q,
            wide: false,
        };
    }
}

impl Ir {
    // @ref LLP 0007.014#2.4 — the synchronous reader's reserved registers
    // hold immutable snapshots. A successful identity check proves the value
    // initialized for the rest of this invocation, including subsequent trips
    // around a loop. Join all paths on which a check could still be needed.
    pub(crate) fn remove_repeated_checks(&mut self, pairs: impl Iterator<Item = (u8, u8)>) {
        let mut markers = [None; 256];
        let mut all = Registers::default();
        for (value, marker) in pairs {
            markers[value as usize] = Some(marker);
            all.insert(value);
        }
        let mut incoming = vec![Registers::default(); self.labels];
        for &(_, _, handler, _) in &self.handlers {
            incoming[handler.0] = all;
        }
        let mut redundant = Vec::new();
        // Monotone union. Leave the IR alone if the graph needs more passes.
        for _ in 0..8 {
            let mut changed = false;
            let mut unchecked = all;
            redundant.clear();
            for (i, inst) in self.instructions.iter().enumerate() {
                match inst {
                    Instruction::Label(l) => unchecked.union(incoming[l.0]),
                    Instruction::Branch { op, regs, target, .. } => {
                        let mut taken = unchecked;
                        if *op == JStrictNeq
                            && let &[value, marker] = regs.as_slice()
                            && markers[value as usize] == Some(marker)
                        {
                            if !unchecked.contains(value) {
                                redundant.push(i);
                            }
                            taken.remove(value);
                        }
                        let slot = &mut incoming[target.0];
                        let old = *slot;
                        slot.union(taken);
                        changed |= old != *slot;
                        if *op == Jmp {
                            unchecked = Registers::default();
                        }
                    }
                    Instruction::Bytes(b) if matches!(
                        b.first().and_then(|&op| Opcode::from_u8(op)),
                        Some(Ret | RetUndef | Throw | ThrowError | ThrowError8)
                    ) => unchecked = Registers::default(),
                    _ => {}
                }
            }
            if !changed {
                for &i in &redundant {
                    if let Instruction::Branch { op, regs, .. } = &mut self.instructions[i] {
                        *op = Jmp;
                        regs.clear();
                    }
                }
                return;
            }
        }
    }

    pub(super) fn predicates(&mut self) {
        if self.instructions.len() > 20_000 {
            return;
        }
        let tests_value = self.instructions.iter().any(|i| {
            matches!(
                i,
                Instruction::Branch {
                    op: JTrue | JFalse | JStrictEq,
                    ..
                }
            )
        });
        if !tests_value || self.instructions.iter().any(|i| {
            matches!(i, Instruction::Bytes(b) if super::capture_entry::implicit_frame_read(b))
        }) {
            return;
        }
        thread(self);
        fold(self);
        pairs(self);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use ibex_bc::spec::TYPEOF_TAG_STRING;

    fn jumps(ir: &Ir) -> Vec<(Opcode, Vec<u8>, Option<u8>)> {
        ir.instructions
            .iter()
            .filter_map(|i| match i {
                Instruction::Branch { op, regs, imm, .. } => Some((*op, regs.clone(), *imm)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn logical_or_has_two_direct_continuations() {
        let mut ir = Ir::default();
        let join = ir.label();
        let no = ir.label();
        ir.emit(LoadI8, &[1, 9]);
        ir.emit(StrictEq, &[2, 0, 1]);
        ir.branch(JTrue, &[2], join);
        ir.emit(LoadI8, &[1, 32]);
        ir.emit(StrictEq, &[2, 0, 1]);
        ir.bind(join);
        ir.branch(JFalse, &[2], no);
        ir.emit(Ret, &[0]);
        ir.bind(no);
        ir.emit(RetUndef, &[]);
        ir.predicates();
        assert_eq!(
            jumps(&ir),
            [
                (JStrictEqI8, vec![0, 9], None),
                (JStrictNeqI8, vec![0, 32], None)
            ]
        );
        assert_eq!(ir.instructions.len(), ir.spans.len());
        let Instruction::Branch { target, .. } = ir.instructions[2] else {
            panic!()
        };
        let yes = labels(&ir)[target.0];
        assert!(
            matches!(&ir.instructions[yes+1],Instruction::Bytes(b) if b.first()==Some(&(Ret as u8)))
        );
    }

    #[test]
    fn keep_a_boolean_observed_on_either_successor() {
        for side in [false, true] {
            let mut ir = Ir::default();
            let yes = ir.label();
            ir.emit(LoadI8, &[1, 9]);
            ir.emit(StrictEq, &[2, 0, 1]);
            ir.branch(JTrue, &[2], yes);
            ir.emit(Ret, &[if side { 0 } else { 2 }]);
            ir.bind(yes);
            ir.emit(Ret, &[if side { 2 } else { 0 }]);
            ir.predicates();
            assert_eq!(jumps(&ir), [(JTrue, vec![2], None)]);
        }
    }

    #[test]
    fn type_test_must_read_the_original_source() {
        for clobber in [false, true] {
            let mut ir = Ir::default();
            ir.typeof_strs.insert(3, TYPEOF_TAG_STRING);
            let yes = ir.label();
            ir.emit(TypeOf, &[1, 0]);
            ir.emit(LoadStr8, &[2, 3]);
            if clobber {
                ir.emit(LoadNull, &[0]);
            }
            ir.emit(Eq, &[1, 1, 2]);
            ir.branch(JTrue, &[1], yes);
            ir.emit(RetUndef, &[]);
            ir.bind(yes);
            ir.emit(Ret, &[0]);
            ir.predicates();
            if clobber {
                assert_eq!(jumps(&ir), [(JTrue, vec![1], None)]);
            } else {
                assert_eq!(jumps(&ir), [(JTypeOf, vec![0], Some(TYPEOF_TAG_STRING))]);
            }
        }
    }

    #[test]
    fn both_singletons_must_share_a_destination() {
        for (a, b, op, tag) in [
            (LoadTrue, LoadFalse, JTypeOf, Some(BOOL)),
            (LoadUndef, LoadNull, JNullish, None),
        ] {
            let mut ir = Ir::default();
            let yes = ir.label();
            for literal in [a, b] {
                ir.emit(literal, &[1]);
                ir.branch(JStrictEq, &[0, 1], yes);
            }
            ir.emit(RetUndef, &[]);
            ir.bind(yes);
            ir.emit(Ret, &[0]);
            ir.predicates();
            assert_eq!(jumps(&ir), [(op, vec![0], tag)]);
        }
    }
}
