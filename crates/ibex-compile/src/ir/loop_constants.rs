//! Share repeated integer operands within a straight-line block.
use super::{Instruction, Ir, Opcode, Registers, operands};

fn integer(b: &[u8]) -> Option<u8> {
    match b {
        [op,_] if *op == Opcode::LoadOne as u8 => Some(1),
        [op,_] if *op == Opcode::LoadZero as u8 => Some(0),
        [op,_,v] if *op == Opcode::LoadI8 as u8 => Some(*v),
        _ => None,
    }
}

impl Ir {
    pub(super) fn share_block_constants(&mut self, temp_start: u16, params: u16) {
        let slots = self.compute_max_regs(params);
        let mut blocks = Vec::new();
        let mut start = 0;
        for (pc, inst) in self.instructions.iter().enumerate() {
            if !matches!(inst, Instruction::Bytes(_)) {
                if pc > start+3 {blocks.push(start..pc);}
                start=pc+1;
            }
            if matches!(inst,Instruction::Bytes(b) if matches!(b.first().and_then(|&b|Opcode::from_u8(b)),Some(Opcode::NewRestArray|Opcode::GetUpvals))) {return;}
        }
        if self.instructions.len()>start+3 {blocks.push(start..self.instructions.len());}
        let mut live = None;
        let mut handler_reads = None;
        for range in blocks {
            let mut sites = Vec::new();
            let mut counts = [0u16;256];
            let mut previous = None;
            for i in range.clone() {
                let Instruction::Bytes(b)=&self.instructions[i] else {unreachable!()};
                if b.is_empty(){continue;}
                if let Some((pos,v,dst))=previous.take() {
                    let op=Opcode::from_u8(b[0]).unwrap();
                    if !matches!(op,Opcode::Call|Opcode::Construct|Opcode::CallBuiltin) {
                        let (reads,w)=operands(b);
                        if reads.iter().any(|&r| b[r]==dst) {
                            let sets=live.get_or_insert_with(||self.liveness());
                            let handlers=handler_reads.get_or_insert_with(||{
                                let mut reads=Registers::default();
                                for (j,inst) in self.instructions.iter().enumerate(){
                                    if let Instruction::Label(l)=inst {
                                        for &(_,_,h,_) in &self.handlers {if *l==h {reads.union(sets[j]);}}
                                    }
                                }
                                reads
                            });
                            if !handlers.contains(dst) && (w.map(|j|b[j])==Some(dst) || !sets.get(i+1).is_some_and(|s|s.contains(dst))) {
                                counts[v as usize]=counts[v as usize].saturating_add(1);
                                sites.push((pos,i,v,dst));
                            }
                        }
                    }
                }
                if let Some(v)=integer(b) && u16::from(b[1])>=temp_start {
                    previous=Some((i,v,b[1]));
                }
            }
            let Some(v)=(0..256).filter(|&v| counts[v]>=2).max_by_key(|&v|counts[v]) else {continue;};
            sites.retain(|s| usize::from(s.2)==v);
            let (first,last)=(sites.first().unwrap().0,sites.last().unwrap().1);
            let mut blocked=live.as_ref().unwrap()[first];
            for ins in &self.instructions[first..=last] {
                if let Instruction::Bytes(b)=ins && !b.is_empty() && let Some(w)=operands(b).1 {blocked.insert(b[w]);}
            }
            let Some(reg)=(temp_start..slots).map(|v|v as u8).find(|&r|!blocked.contains(r)) else {continue;};
            for (pos,consumer,_,dst) in sites {
                let Instruction::Bytes(op)=&mut self.instructions[consumer] else {unreachable!()};
                for &r in operands(op).0 {if op[r]==dst {op[r]=reg;}}
                let Instruction::Bytes(load)=&mut self.instructions[pos] else {unreachable!()};
                if pos==first{load[1]=reg;}else{load.clear();}
            }
        }
    }
}
