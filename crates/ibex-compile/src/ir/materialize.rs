//! Keep an unobservable lexical binding in its register until a closure
//! might share it. A local that never escapes needs no heap cell.
//!
//! @ref LLP 0007.014#2.4 — every live predecessor of a join must agree on
//! the representation, including the exceptional and backward edges.

use super::{Instruction, Ir, Opcode, Registers, branch_reg_count, operands};
use Opcode::*;
use std::collections::VecDeque;

fn intersection(left: Registers, right: Registers) -> Registers {
    Registers(std::array::from_fn(|i| left.0[i] & right.0[i]))
}

fn empty(bits: Registers) -> bool {
    bits == Registers::default()
}

// @ref LLP 0032.003#2.3 — keep shared bindings together at entry.
// Adjacent undefined cells can share a reservation. An imported environment
// and its fresh cells also form a single prefix for a nested closure.
// A binding that never escapes remains eligible for complete removal.
fn entry_group(ir: &Ir, captured: Registers) -> Registers {
    let mut group = Registers::default();
    let mut size = 0;
    let mut undef = None;
    for inst in &ir.instructions {
        let Instruction::Bytes(b) = inst else { break };
        match b.as_slice() {
            [op, ..] if *op == GetUpval as u8 && undef.is_none() => size = 1,
            [op, r] if *op == LoadUndef as u8 && undef.is_none() => undef = Some(*r),
            [op, r, src] if *op == NewCell as u8 && Some(*src) == undef => {
                if captured.contains(*r) {
                    group.insert(*r);
                    size += 1;
                }
            }
            _ => break,
        }
    }
    if size > 1 {
        group
    } else {
        Registers::default()
    }
}

struct Cells {
    // Keep the source allocation order at each materialization point.
    allocations: Vec<(u8, usize)>,
    candidates: Registers,
    // A set bit means the operation must use a cell, or that a preceding
    // operation might have exposed this cell to another invocation.
    boxed: Vec<Registers>,
    // Set when the predecessor already supplies the cell.
    incoming: Vec<Registers>,
}

impl Cells {
    fn find(ir: &Ir, params: u16, temps: u16) -> Option<Self> {
        let mut candidates = Registers::default();
        let mut allocations = Vec::new();
        let mut born = [usize::MAX; 256];
        // The original allocation must dominate every use. Bindings with
        // per-iteration or conditional allocation keep their existing code.
        for (i, instruction) in ir.instructions.iter().enumerate() {
            match instruction {
                Instruction::Label(_) | Instruction::Branch { .. } => break,
                Instruction::Bytes(b)
                    if b.first() == Some(&(NewCell as u8))
                        && (params..temps).contains(&u16::from(b[1]))
                        && b[1] != b[2] =>
                {
                    if candidates.contains(b[1]) {
                        return None;
                    }
                    candidates.insert(b[1]);
                    born[b[1] as usize] = i;
                    allocations.push((b[1], i));
                }
                _ => {}
            }
        }
        if allocations.is_empty() {
            return None;
        }

        let n = ir.instructions.len();
        let mut boxed = vec![Registers::default(); n];
        let mut closure = None;
        for &(_, _, _, slot) in &ir.handlers {
            candidates.remove(slot);
        }
        for (i, instruction) in ir.instructions.iter().enumerate() {
            let b = match instruction {
                Instruction::Branch { regs, op, .. } => {
                    for &r in &regs[..branch_reg_count(*op, regs.len())] {
                        candidates.remove(r);
                    }
                    closure = None;
                    continue;
                }
                Instruction::Label(_) => {
                    closure = None;
                    continue;
                }
                Instruction::Bytes(b) if b.is_empty() => continue,
                Instruction::Bytes(b) => b,
            };
            let op = Opcode::from_u8(b[0])?;
            if super::capture_entry::implicit_frame_read(b) || op == GetUpvals {
                return None;
            }
            let (reads, write) = operands(b);
            if let Some(w) = write
                && born[b[w] as usize] != i
            {
                candidates.remove(b[w]);
            }
            let (first, count) = match op {
                Call | Construct => (b[2] as usize, b[3] as usize + 2),
                CallBuiltin => (b[4] as usize, b[5] as usize),
                _ => (0, 0),
            };
            for r in first..first + count {
                candidates.remove(r as u8);
            }

            // Keep a consecutive capture group intact. Materialize its
            // inputs before the closure, never between its initializers.
            if op != SetClosureUpval {
                closure = matches!(op, NewClosure | NewClosure8).then(|| (i, b[1]));
            }
            for &j in reads {
                let r = b[j];
                if !candidates.contains(r) {
                    continue;
                }
                if born[r as usize] >= i {
                    candidates.remove(r);
                    continue;
                }
                match (op, j) {
                    (LoadCell, 2) | (StoreCell, 1) => {}
                    (SetClosureUpval, 3) => {
                        let at = closure
                            .filter(|&(_, dst)| dst == b[1])
                            .map_or(i, |(at, _)| at);
                        boxed[at].insert(r);
                    }
                    (NewClosure1, 4) | (NewClosure1_8, 3) => boxed[i].insert(r),
                    _ => candidates.remove(r),
                }
            }
        }
        let mut captured = Registers::default();
        for &bits in &boxed {
            captured.union(bits);
        }
        candidates = candidates.diff(entry_group(ir, captured));
        if empty(candidates) {
            return None;
        }
        for bits in &mut boxed {
            *bits = intersection(*bits, candidates);
        }
        Some(Self {
            allocations,
            candidates,
            boxed,
            incoming: vec![Registers::default(); n],
        })
    }

    fn schedule(&mut self, ir: &Ir) -> Option<()> {
        let n = ir.instructions.len();
        let mut labels = vec![0; ir.labels];
        let mut successors = vec![Vec::new(); n];
        let mut predecessors = vec![Vec::new(); n];
        for (i, instruction) in ir.instructions.iter().enumerate() {
            if let Instruction::Label(label) = instruction {
                labels[label.0] = i;
            }
        }
        let mut edge = |a: usize, b: usize| {
            if b < n {
                successors[a].push(b);
                predecessors[b].push(a);
            }
        };
        for (i, instruction) in ir.instructions.iter().enumerate() {
            match instruction {
                Instruction::Branch { target, op, .. } => {
                    edge(i, labels[target.0]);
                    if *op == Jmp {
                        continue;
                    }
                }
                Instruction::Bytes(b)
                    if !b.is_empty() && Opcode::from_u8(b[0])?.is_terminator() =>
                {
                    continue;
                }
                _ => {}
            }
            edge(i, i + 1);
        }
        // Include even infallible protected operations. Bound the work
        // for deeply nested handlers by leaving their prologue unchanged.
        let mut edges = 0;
        for &(start, end, handler, _) in &ir.handlers {
            for i in labels[start.0]..labels[end.0] {
                edges += 1;
                if edges > 30_000 {
                    return None;
                }
                if !matches!(ir.instructions[i], Instruction::Label(_)) {
                    edge(i, labels[handler.0]);
                }
            }
        }

        let live = ir.liveness();
        let mut work = VecDeque::new();
        for (i, &bits) in self.boxed.iter().enumerate() {
            if !empty(bits) {
                work.push_back(i);
            }
        }
        while let Some(i) = work.pop_front() {
            for &j in &successors[i] {
                let new = intersection(self.boxed[i], live[j]).diff(self.incoming[j]);
                if empty(new) {
                    continue;
                }
                self.incoming[j].union(new);
                // One incoming path already has the cell. All paths must
                // arrive with it, so materialize on the other predecessors
                // at the latest. This also prevents repeated allocation on
                // the next iteration of a loop.
                for k in std::iter::once(j).chain(predecessors[j].iter().copied()) {
                    if !empty(new.diff(self.boxed[k])) {
                        self.boxed[k].union(new);
                        work.push_back(k);
                    }
                }
            }
        }

        for &(r, start) in &self.allocations {
            if !self.candidates.contains(r) {
                continue;
            }
            let first = self.boxed.iter().position(|s| s.contains(r)).unwrap_or(n);
            if first <= start
                || first < n
                    && !(start + 1..first).any(|i| match &ir.instructions[i] {
                        Instruction::Branch { .. } => true,
                        Instruction::Bytes(b) if !b.is_empty() => {
                            b[0] == StoreCell as u8 && b[1] == r
                                || b[0] == LoadCell as u8 && b[2] == r
                        }
                        _ => false,
                    })
            {
                self.candidates.remove(r);
            }
        }
        if empty(self.candidates) {
            return None;
        }
        // Bound code growth when many bindings cross disjoint branches.
        let added: usize = (0..n)
            .map(|i| {
                self.promote(i)
                    .0
                    .iter()
                    .map(|word| word.count_ones() as usize)
                    .sum::<usize>()
            })
            .sum();
        (added <= n).then_some(())
    }

    fn promote(&self, i: usize) -> Registers {
        intersection(self.candidates, self.boxed[i].diff(self.incoming[i]))
    }

    fn rewrite(&self, ir: &mut Ir) {
        let instructions = std::mem::take(&mut ir.instructions);
        let spans = std::mem::take(&mut ir.spans);
        for (i, (mut op, span)) in instructions.into_iter().zip(spans).enumerate() {
            let direct = self.candidates.diff(self.boxed[i]);
            if let Instruction::Bytes(b) = &mut op
                && !b.is_empty()
                && match Opcode::from_u8(b[0]) {
                    Some(NewCell | StoreCell) => direct.contains(b[1]),
                    Some(LoadCell) => direct.contains(b[2]),
                    _ => false,
                }
            {
                // These three instructions have the same operand order as Mov.
                b[0] = Mov as u8;
            }
            let promote = self.promote(i);
            let emit = |ir: &mut Ir| {
                if !empty(promote) {
                    for &(r, _) in &self.allocations {
                        if promote.contains(r) {
                            ir.instructions
                                .push(Instruction::Bytes(vec![NewCell as u8, r, r]));
                            ir.spans.push(span);
                        }
                    }
                }
            };
            // A jump to a label must execute that label's transitions too.
            let label = matches!(op, Instruction::Label(_));
            if !label {
                emit(ir);
            }
            ir.instructions.push(op);
            ir.spans.push(span);
            if label {
                emit(ir);
            }
        }
    }
}

impl Ir {
    pub(super) fn materialize_cells(&mut self, params: u16, temps: u16) {
        if self.instructions.len() <= 20_000
            && let Some(mut plan) = Cells::find(self, params, temps)
            && plan.schedule(self).is_some()
        {
            plan.rewrite(self);
        }
    }

    pub(super) fn remove_dead_cells(&mut self, temps: u16) {
        if !self.instructions.iter().any(|ins| {
            matches!(ins, Instruction::Bytes(b)
            if b.first() == Some(&(NewCell as u8)))
        }) || self.instructions.iter().any(|ins| {
            matches!(ins, Instruction::Bytes(b)
                if super::capture_entry::implicit_frame_read(b))
        }) {
            return;
        }
        let live = self.liveness();
        let mut changed = false;
        for (i, instruction) in self.instructions.iter_mut().enumerate() {
            if let Instruction::Bytes(b) = instruction
                && !b.is_empty()
                && matches!(Opcode::from_u8(b[0]), Some(NewCell | LoadCell))
                && !live.get(i + 1).is_some_and(|s| s.contains(b[1]))
            {
                b.clear();
                changed = true;
            }
        }
        if changed {
            crate::opt::peephole(self, temps);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::assert_number;

    fn codes(ir: &Ir) -> Vec<Opcode> {
        ir.instructions
            .iter()
            .filter_map(|x| match x {
                Instruction::Bytes(b) => Opcode::from_u8(*b.first()?),
                Instruction::Branch { op, .. } => Some(*op),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn allocate_only_on_the_capturing_arm() {
        let mut ir = Ir::default();
        let capture = ir.label();
        ir.emit(NewCell, &[1, 0]);
        ir.emit(LoadCell, &[2, 1]);
        ir.branch(JTrue, &[2], capture);
        ir.emit(Ret, &[2]);
        ir.bind(capture);
        ir.emit(NewClosure1, &[2, 1, 0, 1]);
        ir.emit(StoreCell, &[1, 0]);
        ir.emit(Ret, &[2]);
        ir.materialize_cells(1, 2);
        assert_eq!(
            codes(&ir),
            [Mov, Mov, JTrue, Ret, NewCell, NewClosure1, StoreCell, Ret]
        );
        assert_eq!(ir.instructions.len(), ir.spans.len());
        assert!(matches!(&ir.instructions[5],Instruction::Bytes(b) if b[1..]==[1,1]));
    }

    #[test]
    fn entry_group_preserves_only_the_shared_cells() {
        let mut ir = Ir::default();
        ir.emit(LoadUndef, &[4]);
        for r in 1..=3 {
            ir.emit(NewCell, &[r, 4]);
        }
        for r in 1..=3 {
            ir.emit(StoreCell, &[r, 0]);
        }
        ir.emit(NewClosure1, &[5, 1, 0, 1]);
        ir.emit(NewClosure1, &[6, 2, 0, 2]);
        ir.emit(Ret, &[6]);
        ir.materialize_cells(1, 4);
        assert_eq!(
            &codes(&ir)[..7],
            &[LoadUndef, NewCell, NewCell, Mov, StoreCell, StoreCell, Mov]
        );
    }

    #[test]
    fn a_single_shared_cell_joins_an_imported_environment() {
        for imported in [true, false] {
            let mut ir = Ir::default();
            if imported {
                ir.emit(GetUpval, &[2, 0]);
            }
            ir.emit(LoadUndef, &[3]);
            ir.emit(NewCell, &[1, 3]);
            ir.emit(StoreCell, &[1, 0]);
            ir.emit(NewClosure1, &[4, 1, 0, 1]);
            ir.emit(Ret, &[4]);
            ir.materialize_cells(1, 3);
            let ops = codes(&ir);
            assert_eq!(
                ops.iter().position(|&op| op == NewCell),
                Some(if imported { 2 } else { 3 })
            );
        }
    }

    #[test]
    fn a_second_allocation_can_kill_an_unused_initial_cell() {
        let mut ir = Ir::default();
        ir.emit(NewCell, &[1, 0]);
        ir.emit(NewCell, &[1, 0]);
        ir.emit(NewClosure1, &[2, 1, 0, 1]);
        ir.emit(Ret, &[2]);
        ir.remove_dead_cells(2);
        assert_eq!(codes(&ir), [NewCell, NewClosure1, Ret]);
    }

    #[test]
    fn live_joins_preserve_shared_bindings_after_a_cold_capture() {
        assert_number(
            "function run(flag) { let x=3; let read; if(flag)read=()=>x; x+=5; if(read)return read(); return x; } return run(0)+run(1);",
            16.,
        );
        assert_number(
            "let x=1; let a=[]; for(let i=0;i<5;i++){if(i%2===0)a.push(()=>++x);x+=3;}return a[0]()+a[1]()+a[2]();",
            54.,
        );
        assert_number(
            "function make(n){let x=n;let f;try{x++;if(n)throw 2;f=()=>++x;}catch(e){x+=e;f=()=>x++;}finally{x+=4;}return f()+x;}return make(0)+make(1);",
            29.,
        );
    }
}
