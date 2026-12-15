//! Reuse a previously loaded primitive literal when the second load can be forwarded.
use super::{Instruction, Ir, Opcode, operands};

impl Ir {
    pub(super) fn reuse_literal_registers(&mut self, temp_start: u16) {
        let mut known = [None; 256];
        let mut originals = Vec::new();
        for (i, inst) in self.instructions.iter_mut().enumerate() {
            let Instruction::Bytes(b) = inst else {
                known.fill(None);
                continue;
            };
            let Some(op) = b.first().and_then(|n| Opcode::from_u8(*n)) else { continue; };
            if op == Opcode::GetUpvals {
                known.fill(None);
                continue;
            }
            let Some(write) = operands(b).1 else { continue; };
            let dst = b[write];
            let value = match op {
                Opcode::LoadI8 => Some(b[2] as usize),
                Opcode::LoadZero => Some(0),
                Opcode::LoadOne => Some(1),
                Opcode::LoadNull | Opcode::LoadUndef | Opcode::LoadTrue | Opcode::LoadFalse => Some(256 + op as usize),
                _ => None,
            };
            if let Some(val) = value
                && u16::from(dst) >= temp_start
                && let Some(src) = known.iter().position(|k| *k == Some(val))
            {
                let copy = vec![Opcode::Mov as u8, dst, src as u8];
                originals.push((i,std::mem::replace(b,copy)));
            }
            known[dst as usize] = value;
        }
        if originals.is_empty() {return;}
        self.forward_moves_at(temp_start,originals.iter().map(|(i,_)|*i));
        for (i,load) in originals {
            if let Instruction::Bytes(b) = &mut self.instructions[i]
                && !b.is_empty() {
                *b=load;
            }
        }
    }
}
