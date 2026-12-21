//! Exact per-instruction register sets for bytecode consumers.
//! @ref LLP 0005.006#2-liveness-filtered-safepoint-spills-in-ibex-aot — keep the old destination live on exceptional edges.
use crate::{ExceptionHandler, decode::DecodedOp};
use std::collections::BTreeMap;

/// Compact 256-bit register set (covers every possible `u8` bytecode register `0..=255`).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct RegSet([u64; 4]);

impl RegSet {
    pub const EMPTY: Self = Self([0; 4]);

    #[inline(always)]
    pub fn insert(&mut self, reg: u8) {
        self.0[(reg >> 6) as usize] |= 1u64 << (reg & 63);
    }

    #[inline(always)]
    pub fn remove(&mut self, reg: u8) {
        self.0[(reg >> 6) as usize] &= !(1u64 << (reg & 63));
    }

    #[inline(always)]
    pub const fn contains(self, reg: u8) -> bool {
        (self.0[(reg >> 6) as usize] & (1u64 << (reg & 63))) != 0
    }

    #[inline(always)]
    pub const fn is_empty(self) -> bool {
        (self.0[0] | self.0[1] | self.0[2] | self.0[3]) == 0
    }

    #[inline(always)]
    pub const fn len(self) -> usize {
        (self.0[0].count_ones()
            + self.0[1].count_ones()
            + self.0[2].count_ones()
            + self.0[3].count_ones()) as usize
    }

    #[inline(always)]
    pub fn union_with(&mut self, other: Self) {
        for i in 0..4 {
            self.0[i] |= other.0[i];
        }
    }

    #[inline(always)]
    pub const fn union(self, other: Self) -> Self {
        Self([
            self.0[0] | other.0[0],
            self.0[1] | other.0[1],
            self.0[2] | other.0[2],
            self.0[3] | other.0[3],
        ])
    }

    #[inline(always)]
    pub const fn difference(self, other: Self) -> Self {
        Self([
            self.0[0] & !other.0[0],
            self.0[1] & !other.0[1],
            self.0[2] & !other.0[2],
            self.0[3] & !other.0[3],
        ])
    }

    #[inline(always)]
    pub const fn intersect(self, other: Self) -> Self {
        Self([
            self.0[0] & other.0[0],
            self.0[1] & other.0[1],
            self.0[2] & other.0[2],
            self.0[3] & other.0[3],
        ])
    }

    #[inline(always)]
    pub const fn words(self) -> [u64; 4] {
        self.0
    }

    #[inline]
    pub fn all_below(nregs: usize) -> Self {
        let mut s = Self::EMPTY;
        let limit = nregs.min(256);
        for r in 0..limit {
            s.insert(r as u8);
        }
        s
    }

    pub fn iter(self) -> RegSetIter {
        RegSetIter {
            words: self.0,
            word_idx: 0,
        }
    }
}

pub struct RegSetIter {
    words: [u64; 4],
    word_idx: usize,
}

impl Iterator for RegSetIter {
    type Item = u8;

    #[inline]
    fn next(&mut self) -> Option<u8> {
        while self.word_idx < 4 {
            let w = self.words[self.word_idx];
            if w != 0 {
                let tz = w.trailing_zeros() as usize;
                self.words[self.word_idx] = w & (w - 1);
                return Some(((self.word_idx << 6) | tz) as u8);
            }
            self.word_idx += 1;
        }
        None
    }
}

#[derive(Clone, Debug)]
pub struct Inst {
    pub pc: usize,
    pub len: usize,
    pub op: DecodedOp,
}

/// Exact `(use, def)` register sets for every decoded `.ibc` instruction.
/// Exhaustive match on `DecodedOp` so adding an opcode forces explicit liveness modeling.
pub fn op_use_def(op: DecodedOp, num_regs: u16) -> (RegSet, RegSet) {
    let mut u = RegSet::EMPTY;
    let mut d = RegSet::EMPTY;
    match op {
        DecodedOp::Ret(reg)
        | DecodedOp::Throw(reg)
        | DecodedOp::RequireObject { src: reg }
        | DecodedOp::IterClose { iter: reg, .. } => {
            u.insert(reg);
        }
        DecodedOp::RetUndef
        | DecodedOp::Jmp { .. }
        | DecodedOp::Jmp32 { .. }
        | DecodedOp::ThrowError { .. } => {}
        DecodedOp::GetUpvals { dst, count, .. } => {
            for i in 0..count {
                d.insert(dst + i);
            }
        }
        DecodedOp::IterOpen { dst, src } => {
            u.insert(src);
            d.insert(dst);
        }
        DecodedOp::IterNext {
            dst, iter, next, ..
        } => {
            // `dst` is NOT overwritten along the taken (`done`) edge, so preserve liveness into `target`.
            u.insert(dst);
            u.insert(iter);
            u.insert(next);
        }
        DecodedOp::DefineOwn { obj, key, val, .. } => {
            u.insert(obj);
            u.insert(key);
            u.insert(val);
        }
        DecodedOp::IncDec { dst, old, .. } => {
            u.insert(old);
            d.insert(dst);
        }
        DecodedOp::Mov { dst, src }
        | DecodedOp::Neg { dst, src }
        | DecodedOp::BitNot { dst, src }
        | DecodedOp::Not { dst, src }
        | DecodedOp::TypeOf { dst, src }
        | DecodedOp::AddI8N { dst, src, .. }
        | DecodedOp::BitAndI8N { dst, src, .. }
        | DecodedOp::ShlI8 { dst, src, .. }
        | DecodedOp::ShrI8 { dst, src, .. }
        | DecodedOp::UShrI8 { dst, src, .. }
        | DecodedOp::BitAndU16N { dst, src, .. }
        | DecodedOp::NewCell { dst, src } => {
            u.insert(src);
            d.insert(dst);
        }
        DecodedOp::LoadUndef(dst)
        | DecodedOp::LoadNull(dst)
        | DecodedOp::LoadTrue(dst)
        | DecodedOp::LoadFalse(dst)
        | DecodedOp::LoadZero(dst)
        | DecodedOp::LoadI8 { dst, .. }
        | DecodedOp::LoadI32 { dst, .. }
        | DecodedOp::LoadConstF64 { dst, .. }
        | DecodedOp::LoadStr { dst, .. }
        | DecodedOp::LoadGlobal(dst)
        | DecodedOp::LoadThis(dst)
        | DecodedOp::NewObject { dst, .. }
        | DecodedOp::NewObjectWithBuffer { dst, .. }
        | DecodedOp::GetGlobalById { dst, .. }
        | DecodedOp::NewArray { dst, .. }
        | DecodedOp::NewArrayWithBuffer { dst, .. }
        | DecodedOp::NewClosure { dst, .. }
        | DecodedOp::GetUpval { dst, .. } => {
            d.insert(dst);
        }
        DecodedOp::Add { dst, a, b }
        | DecodedOp::AddN { dst, a, b }
        | DecodedOp::Sub { dst, a, b }
        | DecodedOp::SubN { dst, a, b }
        | DecodedOp::Mul { dst, a, b }
        | DecodedOp::MulN { dst, a, b }
        | DecodedOp::Div { dst, a, b }
        | DecodedOp::DivN { dst, a, b }
        | DecodedOp::Mod { dst, a, b }
        | DecodedOp::BitAnd { dst, a, b }
        | DecodedOp::BitOr { dst, a, b }
        | DecodedOp::BitXor { dst, a, b }
        | DecodedOp::Shl { dst, a, b }
        | DecodedOp::Shr { dst, a, b }
        | DecodedOp::UShr { dst, a, b }
        | DecodedOp::Eq { dst, a, b }
        | DecodedOp::Neq { dst, a, b }
        | DecodedOp::StrictEq { dst, a, b }
        | DecodedOp::StrictNeq { dst, a, b }
        | DecodedOp::Lt { dst, a, b }
        | DecodedOp::Le { dst, a, b }
        | DecodedOp::Gt { dst, a, b }
        | DecodedOp::Ge { dst, a, b } => {
            u.insert(a);
            u.insert(b);
            d.insert(dst);
        }
        DecodedOp::JTrue { cond, .. }
        | DecodedOp::JFalse { cond, .. }
        | DecodedOp::JNullish { cond, .. }
        | DecodedOp::JNotNullish { cond, .. }
        | DecodedOp::JTypeOf { src: cond, .. }
        | DecodedOp::JStrictEqI8 { a: cond, .. }
        | DecodedOp::JStrictNeqI8 { a: cond, .. } => {
            u.insert(cond);
        }
        DecodedOp::JLess { a, b, .. }
        | DecodedOp::JLessN { a, b, .. }
        | DecodedOp::JLeN { a, b, .. }
        | DecodedOp::JStrictEq { a, b, .. }
        | DecodedOp::JStrictNeq { a, b, .. } => {
            u.insert(a);
            u.insert(b);
        }
        DecodedOp::IncAndJLessN { ra, rb, .. } => {
            u.insert(ra);
            u.insert(rb);
            d.insert(ra);
        }
        DecodedOp::GetById { dst, obj, .. }
        | DecodedOp::GetByIdx { dst, obj, .. }
        | DecodedOp::GetLength { dst, obj }
        | DecodedOp::DeleteById { dst, obj, .. }
        | DecodedOp::CallProp0 { dst, obj, .. } => {
            u.insert(obj);
            d.insert(dst);
        }
        DecodedOp::CallProp1 { dst, obj, a0, .. } => {
            u.insert(obj);
            u.insert(a0);
            d.insert(dst);
        }
        DecodedOp::CallProp2 { dst, obj, a0, a1, .. } => {
            u.insert(obj);
            u.insert(a0);
            u.insert(a1);
            d.insert(dst);
        }
        DecodedOp::PutById { obj, val, .. }
        | DecodedOp::PutByIdx { obj, val, .. }
        | DecodedOp::PutOwnBySlot { obj, val, .. } => {
            u.insert(obj);
            u.insert(val);
        }
        DecodedOp::PutGlobalById { val, .. } => {
            u.insert(val);
        }
        DecodedOp::GetByVal { dst, obj, key } | DecodedOp::DeleteByVal { dst, obj, key } => {
            u.insert(obj);
            u.insert(key);
            d.insert(dst);
        }
        DecodedOp::PutByVal { obj, key, val } => {
            u.insert(obj);
            u.insert(key);
            u.insert(val);
        }
        DecodedOp::ArrayPush { arr, val } => {
            u.insert(arr);
            u.insert(val);
        }
        DecodedOp::NewObjectWithProto { dst, proto, .. } => {
            u.insert(proto);
            d.insert(dst);
        }
        DecodedOp::SetClosureUpval { cl, val, .. } => {
            u.insert(cl);
            u.insert(val);
        }
        DecodedOp::LoadCell { dst, cell } => {
            u.insert(cell);
            d.insert(dst);
        }
        DecodedOp::StoreCell { cell, val } => {
            u.insert(cell);
            u.insert(val);
        }
        DecodedOp::NewClosure1 { dst, uv, .. } => {
            u.insert(uv);
            d.insert(dst);
        }
        DecodedOp::Call { dst, base, argc } => {
            u.insert(base);
            if (base as u16 + 1) < num_regs {
                u.insert(base + 1);
            }
            for k in 0..argc {
                let r = (base as u16) + 2 + (k as u16);
                if r < num_regs {
                    u.insert(r as u8);
                }
            }
            d.insert(dst);
        }
        DecodedOp::Construct { dst, base, argc } => {
            u.insert(base);
            for k in 0..argc {
                let r = (base as u16) + 2 + (k as u16);
                if r < num_regs {
                    u.insert(r as u8);
                }
            }
            d.insert(dst);
        }
        DecodedOp::NewRestArray { dst, start } => {
            // @ref LLP 0005.006#2-liveness-filtered-safepoint-spills-in-ibex-aot — argc
            // can reach any slot from start, including the old destination.
            for r in u16::from(start)..num_regs.min(256) {
                u.insert(r as u8);
            }
            d.insert(dst);
        }
        DecodedOp::CallBuiltin { dst, bid: 415, .. } => {
            // CallSuperForward also reads incoming arguments from the frame.
            // argc is dynamic. Extra arguments beyond the bytecode locals are already there.
            for r in 0..num_regs {
                u.insert(r as u8);
            }
            d.insert(dst);
        }
        DecodedOp::CallBuiltin { dst, base, argc, .. } => {
            for k in 0..argc {
                let r = (base as u16) + (k as u16);
                if r < num_regs {
                    u.insert(r as u8);
                }
            }
            d.insert(dst);
        }
        DecodedOp::Call0 { dst, callee } => {
            u.insert(callee);
            d.insert(dst);
        }
        DecodedOp::Call1 { dst, callee, a0 } => {
            u.insert(callee);
            u.insert(a0);
            d.insert(dst);
        }
        DecodedOp::Call2 { dst, callee, a0, a1 } => {
            u.insert(callee);
            u.insert(a0);
            u.insert(a1);
            d.insert(dst);
        }
        DecodedOp::Call3 {
            dst,
            callee,
            a0,
            a1,
            a2,
        } => {
            u.insert(callee);
            u.insert(a0);
            u.insert(a1);
            u.insert(a2);
            d.insert(dst);
        }
        DecodedOp::CallThis0 { dst, callee, this_r } => {
            u.insert(callee);
            u.insert(this_r);
            d.insert(dst);
        }
        DecodedOp::CallThis1 {
            dst,
            callee,
            this_r,
            a0,
        } => {
            u.insert(callee);
            u.insert(this_r);
            u.insert(a0);
            d.insert(dst);
        }
        DecodedOp::CallThis2 {
            dst,
            callee,
            this_r,
            a0,
            a1,
        } => {
            u.insert(callee);
            u.insert(this_r);
            u.insert(a0);
            u.insert(a1);
            d.insert(dst);
        }
        DecodedOp::InstanceOf { dst, lhs, rhs } => {
            u.insert(lhs);
            u.insert(rhs);
            d.insert(dst);
        }
        DecodedOp::In { dst, key, obj } => {
            u.insert(key);
            u.insert(obj);
            d.insert(dst);
        }
    }
    (u, d)
}

pub fn op_normal_succs(
    op: DecodedOp,
    idx: usize,
    len: usize,
    pc_to_idx: &BTreeMap<usize, usize>,
) -> [Option<usize>; 2] {
    let fallthrough = (idx + 1 < len).then_some(idx + 1);
    match op {
        DecodedOp::Ret(_)
        | DecodedOp::RetUndef
        | DecodedOp::Throw(_)
        | DecodedOp::ThrowError { .. } => [None, None],
        DecodedOp::Jmp { target } | DecodedOp::Jmp32 { target } => {
            [pc_to_idx.get(&target).copied(), None]
        }
        DecodedOp::JTrue { target, .. }
        | DecodedOp::JFalse { target, .. }
        | DecodedOp::JNullish { target, .. }
        | DecodedOp::JNotNullish { target, .. }
        | DecodedOp::JTypeOf { target, .. }
        | DecodedOp::IterNext { target, .. }
        | DecodedOp::JLess { target, .. }
        | DecodedOp::JLessN { target, .. }
        | DecodedOp::JLeN { target, .. }
        | DecodedOp::JStrictEq { target, .. }
        | DecodedOp::JStrictNeq { target, .. }
        | DecodedOp::JStrictEqI8 { target, .. }
        | DecodedOp::JStrictNeqI8 { target, .. }
        | DecodedOp::IncAndJLessN { target, .. } => {
            [pc_to_idx.get(&target).copied(), fallthrough]
        }
        _ => [fallthrough, None],
    }
}

pub fn compute_liveness(
    insts: &[Inst],
    handlers: &[ExceptionHandler],
    num_regs: u16,
) -> (Vec<RegSet>, Vec<RegSet>, BTreeMap<usize, usize>) {
    let n = insts.len();
    let mut pc_to_idx = BTreeMap::new();
    for (i, inst) in insts.iter().enumerate() {
        pc_to_idx.insert(inst.pc, i);
    }

    let mut uses = vec![RegSet::EMPTY; n];
    let mut defs = vec![RegSet::EMPTY; n];
    let mut succs = vec![[None, None]; n];
    let mut exc_targets: Vec<Vec<(usize, u16)>> = vec![Vec::new(); n];

    for (i, inst) in insts.iter().enumerate() {
        let (u, d) = op_use_def(inst.op, num_regs);
        uses[i] = u;
        defs[i] = d;
        succs[i] = op_normal_succs(inst.op, i, n, &pc_to_idx);
        for h in handlers {
            if (h.try_start as usize) <= inst.pc
                && inst.pc < (h.try_end as usize)
                && let Some(&h_idx) = pc_to_idx.get(&(h.handler_pc as usize))
            {
                exc_targets[i].push((h_idx, h.exc_reg));
            }
        }
    }

    let mut live_in = vec![RegSet::EMPTY; n];
    let mut live_after = vec![RegSet::EMPTY; n];

    loop {
        let mut changed = false;
        for i in (0..n).rev() {
            let mut normal_out = RegSet::EMPTY;
            for s in succs[i].into_iter().flatten() {
                normal_out.union_with(live_in[s]);
            }
            let mut exc_out = RegSet::EMPTY;
            for &(h_idx, exc_reg) in &exc_targets[i] {
                let mut h_live = live_in[h_idx];
                if let Ok(r) = u8::try_from(exc_reg) {
                    h_live.remove(r);
                }
                exc_out.union_with(h_live);
            }
            // Exception throw happens BEFORE `defs[i]` is written, so `exc_out` is NOT masked by `defs[i]`.
            let after = exc_out.union(normal_out.difference(defs[i]));
            let lin = uses[i].union(after);
            if after != live_after[i] {
                live_after[i] = after;
                changed = true;
            }
            if lin != live_in[i] {
                live_in[i] = lin;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    (live_in, live_after, pc_to_idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rest_array_reads_the_argument_suffix_before_writing_its_result() {
        let op = DecodedOp::NewRestArray { dst: 254, start: 253 };
        let (reads, writes) = op_use_def(op, 256);
        assert_eq!(reads.iter().collect::<Vec<_>>(), [253, 254, 255]);
        assert_eq!(writes.iter().collect::<Vec<_>>(), [254]);

        let empty = DecodedOp::NewRestArray { dst: 1, start: 3 };
        assert_eq!(op_use_def(empty, 3).0, RegSet::EMPTY);
        assert_eq!(op_use_def(empty, 2).0, RegSet::EMPTY);
    }

    #[test]
    fn later_rest_array_keeps_implicit_arguments_live_across_a_call() {
        let insts = [
            Inst { pc: 0, len: 3, op: DecodedOp::Call0 { dst: 2, callee: 0 } },
            Inst { pc: 3, len: 3, op: DecodedOp::NewRestArray { dst: 3, start: 2 } },
            Inst { pc: 6, len: 2, op: DecodedOp::Ret(3) },
        ];
        let (before, after, _) = compute_liveness(&insts, &[], 5);
        assert_eq!(before[0].iter().collect::<Vec<_>>(), [0, 3, 4]);
        // The spill set excludes each result, which is produced on return.
        assert_eq!(after[0].iter().collect::<Vec<_>>(), [3, 4]);
        assert_eq!(before[1].iter().collect::<Vec<_>>(), [2, 3, 4]);
        assert!(after[1].is_empty());
        assert_eq!(before[2].iter().collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn forwarded_super_keeps_implicit_argument_slots_live() {
        let op = DecodedOp::CallBuiltin { dst: 17, bid: 415, base: 70, argc: 2 };
        let (reads, writes) = op_use_def(op, 80);
        assert_eq!(reads.iter().collect::<Vec<_>>(), (0u8..80).collect::<Vec<_>>());
        assert_eq!(writes.iter().collect::<Vec<_>>(), [17]);
    }

    #[test]
    fn regset_ops_and_iter() {
        let mut s = RegSet::EMPTY;
        assert!(s.is_empty());
        s.insert(0);
        s.insert(63);
        s.insert(64);
        s.insert(191);
        s.insert(255);
        assert_eq!(s.len(), 5);
        assert_eq!(s.iter().collect::<Vec<_>>(), vec![0, 63, 64, 191, 255]);
        s.remove(64);
        assert!(!s.contains(64));
        assert_eq!(s.iter().collect::<Vec<_>>(), vec![0, 63, 191, 255]);
    }

    #[test]
    fn liveness_preserves_dst_when_live_in_exception_handler() {
        // pc 0: LoadI8 r0, 1
        // pc 3: Call0 dst=r0, callee=r1   (inside try [3..7) -> handler pc 9, exc_reg=r2)
        // pc 7: Ret r0
        // pc 9: Ret r0                    (handler reads pre-call r0!)
        let insts = vec![
            Inst { pc: 0, len: 3, op: DecodedOp::LoadI8 { dst: 0, imm: 1 } },
            Inst { pc: 3, len: 4, op: DecodedOp::Call0 { dst: 0, callee: 1 } },
            Inst { pc: 7, len: 2, op: DecodedOp::Ret(0) },
            Inst { pc: 9, len: 2, op: DecodedOp::Ret(0) },
        ];
        let handlers = vec![ExceptionHandler {
            try_start: 3,
            try_end: 7,
            handler_pc: 9,
            exc_reg: 2,
            pad: 0,
        }];
        let (live_in, live_after, _) = compute_liveness(&insts, &handlers, 4);
        // At pc 3 (Call0), r0 MUST remain live in both `live_after` and `live_in`
        // because throwing jumps to pc 9 BEFORE r0 is overwritten!
        assert!(live_after[1].contains(0));
        assert!(live_in[1].contains(0));
        assert!(live_in[1].contains(1));
        assert!(!live_after[1].contains(2));
        // At pc 0, r1 is live-in (needed at pc 3), r0 is defined at pc 0 so not live-in.
        assert!(!live_in[0].contains(0));
        assert!(live_in[0].contains(1));
    }
}
