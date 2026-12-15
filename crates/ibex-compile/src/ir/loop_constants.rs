//! Hold repeated small integer operands in a register across loop iterations.

use super::{Instruction, Ir, Opcode, operands};

impl Ir {
    pub(super) fn hoist_loop_constants(&mut self, temp_start: u16, max_regs: u16) {
        if max_regs >= 256 || !self.handlers.is_empty() {
            return;
        }
        let mut labels = vec![usize::MAX; self.labels];
        let mut ranges = Vec::new();
        for (i, ins) in self.instructions.iter().enumerate() {
            match ins {
                Instruction::Label(l) => labels[l.0] = i,
                Instruction::Branch { target, .. } if labels[target.0] <= i => {
                    ranges.push((labels[target.0], i));
                }
                Instruction::Bytes(b) if b.first() == Some(&(Opcode::NewRestArray as u8)) => return,
                _ => {}
            }
        }
        if ranges.is_empty() {
            return;
        }
        let mut active = vec![0i32; self.instructions.len() + 1];
        for (start, end) in ranges {
            active[start] += 1;
            active[end + 1] -= 1;
        }
        let mut depth = 0;
        let mut sites = Vec::new();
        let mut counts = [0usize;256];
        let mut live = None;
        for (i, ins) in self.instructions.iter().enumerate() {
            depth += active[i];
            if depth == 0 { continue; }
            let Instruction::Bytes(b) = ins else { continue };
            let value = match b.as_slice() {
                [op, _] if *op == Opcode::LoadOne as u8 => 1,
                [op, _] if *op == Opcode::LoadZero as u8 => 0,
                [op, _, n] if *op == Opcode::LoadI8 as u8 => *n,
                _ => continue,
            };
            let dst = b[1];
            if u16::from(dst) < temp_start { continue; }
            let Some((next, Instruction::Bytes(op))) = self.instructions.iter().enumerate().skip(i+1)
                .find(|(_,x)| !matches!(x, Instruction::Bytes(v) if v.is_empty())) else {continue};
            if !matches!(Opcode::from_u8(op[0]),Some(Opcode::Add | Opcode::Sub | Opcode::Mul | Opcode::Div
                | Opcode::Mod | Opcode::AddN | Opcode::SubN | Opcode::MulN | Opcode::DivN | Opcode::BitAnd
                | Opcode::BitOr | Opcode::BitXor | Opcode::Shl | Opcode::Shr | Opcode::UShr | Opcode::Lt | Opcode::Le
                | Opcode::Gt | Opcode::Ge | Opcode::StrictEq | Opcode::StrictNeq | Opcode::GetByVal
                | Opcode::PutByVal | Opcode::Call1 | Opcode::Call2 | Opcode::Call3 | Opcode::CallThis1 | Opcode::CallThis2)) {
                continue;
            }
            let (reads,write) = operands(op);
            if !reads.iter().any(|&r| op[r] == dst) { continue; }
            if write.map(|w| op[w]) != Some(dst)
                && live.get_or_insert_with(|| self.liveness()).get(next+1).is_some_and(|l| l.contains(dst)) {
                continue;
            }
            counts[value as usize]+=1; sites.push((value as usize,i,next,dst));
        }
        let mut selected:Vec<_>=(0..256).filter(|&n|counts[n]>=2).collect();
        selected.sort_by_key(|&n|std::cmp::Reverse(counts[n]));
        selected.truncate(3.min(256-usize::from(max_regs)));
        if selected.is_empty(){return;}
        let mut reg=[None;256];
        for (index,value) in selected.iter().copied().enumerate(){reg[value]=Some((usize::from(max_regs)+index) as u8);}
        for (v,i,j,dst) in sites {
            let Some(r)=reg[v] else {continue};
            if let Instruction::Bytes(b)=&mut self.instructions[j]{
                for &k in operands(b).0 {if b[k]==dst {b[k]=r;}}
            }
            self.instructions[i]=Instruction::Bytes(vec![]);
        }
        for v in selected {
            let r=reg[v].unwrap();
            let bytes=match v{0=>vec![Opcode::LoadZero as u8,r],1=>vec![Opcode::LoadOne as u8,r],_=>vec![Opcode::LoadI8 as u8,r,v as u8]};
            self.instructions.insert(0,Instruction::Bytes(bytes)); self.spans.insert(0,None);
        }
    }
}
