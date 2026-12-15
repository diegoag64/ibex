//! Reuse fixed frame slots across disjoint paths in large functions.

use super::{Instruction, Ir, Opcode, Registers, branch_reg_count, operands};

impl Ir {
    // @ref LLP 0007.014#2.4 — color locals using live-in sets before GetUpvals fusion.
    pub(super) fn compact_locals(&mut self, temp_start: u16, num_params: u16) {
        use ibex_bc::spec::{OperandKind, spec_for_op};

        let first = num_params as usize;
        let end = temp_start as usize;
        // The extra liveness pass pays for itself on wide dispatch functions.
        let policy = std::env::var("IBEX_EXPERIMENT_LOCAL_SLOTS").unwrap_or_default();
        let threshold = if policy.is_empty() { 24 } else { 4 };
        if end < first + threshold {
            return;
        }
        let mut pinned = Registers::default();
        for &(_, _, _, exc) in &self.handlers {
            pinned.insert(exc);
        }
        for inst in &self.instructions {
            match inst {
                Instruction::Bytes(b) if !b.is_empty() => {
                    let op = Opcode::from_u8(b[0]).unwrap();
                    // A call window must move as a unit with the temporaries.
                    match op {
                        Opcode::Call | Opcode::Construct if u16::from(b[2]) < temp_start => return,
                        Opcode::CallBuiltin if u16::from(b[4]) < temp_start => return,
                        Opcode::GetUpvals => return,
                        // Keep verifier-only cell types out of shared locals and
                        // preserve contiguous prologue loads.
                        Opcode::NewCell | Opcode::GetUpval => pinned.insert(b[1]),
                        _ => {}
                    }
                }
                // On exhaustion IterNext leaves the destination untouched.
                Instruction::Branch {
                    op: Opcode::IterNext, regs, ..
                } => {
                    if policy != "iterator" { return; }
                    pinned.insert(regs[0]);
                }
                _ => {}
            }
        }

        // Even a dead write must not overwrite a live value. Include all reads
        // in the conflict set to preserve distinct operands of a single opcode.
        let mut conflicts = vec![Registers::default(); end];
        for (inst, mut active) in self.instructions.iter().zip(self.liveness()) {
            if let Instruction::Bytes(b) = inst
                && !b.is_empty()
                && let Some(dst) = operands(b).1
            {
                active.insert(b[dst]);
            }
            // IncAndJLessN also reads its destination, already live here.
            for (i, mut bits) in active.0.into_iter().enumerate() {
                while bits != 0 {
                    let reg = bits.trailing_zeros() as usize + 64 * i;
                    if reg >= first && reg < end {
                        conflicts[reg].union(active);
                    }
                    bits &= bits - 1;
                }
            }
        }

        let mut map: [u8; 256] = std::array::from_fn(|r| r as u8);
        let mut blocked = vec![Registers::default(); end];
        let mut next = first;
        for reg in first..end {
            let slot = if pinned.contains(reg as u8) {
                blocked[next] = Registers([u64::MAX; 4]);
                next
            } else {
                let slot = (first..next)
                    .find(|&s| !blocked[s].contains(reg as u8))
                    .unwrap_or(next);
                blocked[slot].union(conflicts[reg]);
                slot
            };
            map[reg] = slot as u8;
            next += usize::from(slot == next);
        }
        if next == end {
            return;
        }
        for (i, slot) in map.iter_mut().enumerate().skip(end) {
            *slot = (i - end + next) as u8;
        }
        for (_, _, _, exc) in &mut self.handlers {
            *exc = map[*exc as usize];
        }
        for inst in &mut self.instructions {
            match inst {
                Instruction::Bytes(b) if !b.is_empty() => {
                    let op = Opcode::from_u8(b[0]).unwrap();
                    for operand in spec_for_op(op).operands {
                        if operand.kind.is_single_reg()
                            || matches!(
                                operand.kind,
                                OperandKind::CallBase | OperandKind::BuiltinBase
                            )
                        {
                            let slot = &mut b[operand.byte_offset as usize];
                            *slot = map[*slot as usize];
                        }
                    }
                }
                Instruction::Branch { op, regs, .. } => {
                    let len = branch_reg_count(*op, regs.len());
                    for r in &mut regs[..len] {
                        *r = map[*r as usize];
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_frames_preserve_handler_inputs_and_contiguous_call_windows() {
        let mut ir = Ir::default();
        let start = ir.label();
        let end = ir.label();
        let handler = ir.label();
        ir.emit(Opcode::Mov, &[6, 0]);
        ir.bind(start);
        ir.emit(Opcode::LoadZero, &[7]);
        ir.emit(Opcode::Call, &[8, 40, 4]);
        ir.bind(end);
        ir.branch(Opcode::JStrictEqI8, &[8, 42], handler);
        ir.emit(Opcode::CallBuiltin, &[10, 0, 0, 42, 2]);
        ir.emit(Opcode::Ret, &[10]);
        ir.bind(handler);
        ir.emit(Opcode::Add, &[32, 6, 9]);
        ir.emit(Opcode::Ret, &[32]);
        ir.handler(start, end, handler, 9);
        ir.compact_locals(32, 1);
        let Instruction::Bytes(load) = &ir.instructions[2] else {
            panic!()
        };
        let Instruction::Bytes(call) = &ir.instructions[3] else {
            panic!()
        };
        let Instruction::Branch { regs, .. } = &ir.instructions[5] else {
            panic!()
        };
        let Instruction::Bytes(builtin) = &ir.instructions[6] else {
            panic!()
        };
        let Instruction::Bytes(add) = &ir.instructions[9] else {
            panic!()
        };
        assert_ne!(load[1], add[2]);
        assert_ne!(call[1], add[2]);
        assert_ne!(add[2], add[3]);
        assert_eq!(add[3], ir.handlers[0].3);
        assert_eq!(regs, &[call[1], 42]);
        assert_eq!(call[2], add[1] + 8);
        assert_eq!(builtin[4], call[2] + 2);
        assert_eq!(ir.compute_max_regs(1), u16::from(call[2]) + 6);
        assert!(ir.compute_max_regs(1) < 24);
    }

    #[test]
    fn wide_frames_leave_overlapping_call_windows_untouched() {
        for (op, args) in [
            (Opcode::Construct, &[30, 20, 6][..]),
            (Opcode::Call, &[30, 20, 6]),
            (Opcode::CallBuiltin, &[30, 0, 0, 23, 3]),
        ] {
            let mut ir = Ir::default();
            ir.emit(op, args);
            ir.compact_locals(24, 0);
            let Instruction::Bytes(b) = &ir.instructions[0] else {
                panic!()
            };
            assert_eq!(&b[1..], args);
        }
    }
}
