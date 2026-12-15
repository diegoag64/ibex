//! @ref LLP 0032.001#2.3 — branch directly on captured values.
use super::*;
use crate::arch::Label;
use crate::hir::{CmpOp, HirOp, InstId, Terminator};

enum Test {
    Length { array: u8, deopt: u32 },
    Compare { left: u8, right: u8, cc: Cc },
}

impl X64Emitter<'_> {
    fn captured_condition(&self, ids: &[InstId], cond: ValId) -> Option<Test> {
        use HirOp::*;
        let h = self.hir;
        let mut live = ids
            .iter()
            .map(|id| &h.insts[id.0 as usize])
            .filter(|i| !i.dead);
        let capture = |op: &HirOp| {
            let LoadCell(cell) = op else { return None };
            let Loc::RematUpval(uv) = self.lir.val_loc[cell.0 as usize] else {
                return None;
            };
            Some(uv)
        };
        let first = live.next()?;
        let left = capture(&first.op)?;
        let next = live.next()?;
        let third = live.next()?;
        let test = match third.op {
            ToTruthy(len) if third.val == cond && len == next.val => {
                let GetLength { obj, deopt } = next.op else {
                    return None;
                };
                if obj != first.val {
                    return None;
                }
                Test::Length { array: left, deopt }
            }
            GuardNum { val, .. } if val == first.val => {
                let right = capture(&next.op)?;
                let fourth = live.next()?;
                let test = live.next()?;
                let F64Cmp { op, a, b } = test.op else {
                    return None;
                };
                if !matches!(fourth.op, GuardNum { val, .. } if val == next.val)
                    || a != third.val
                    || b != fourth.val
                    || test.val != cond
                {
                    return None;
                }
                let cc = match op {
                    CmpOp::Ge => Cc::Ge,
                    CmpOp::Gt => Cc::G,
                    CmpOp::Le => Cc::Le,
                    CmpOp::Lt => Cc::L,
                    CmpOp::Eq => Cc::E,
                    CmpOp::Neq => Cc::Ne,
                };
                Test::Compare { left, right, cc }
            }
            _ => return None,
        };
        (live.next().is_none()
            && self.local_uses(ids, cond, None)
            && std::env::var_os("IBEX_JIT_NO_CELL_TEST").is_none())
        .then_some(test)
    }

    // True means both the fast path and the miss terminate this block.
    // A numeric miss falls through to the ordinary floating-point comparison.
    pub(in crate::arch) fn cell_branch(
        &mut self,
        bi: usize,
        ids: &[InstId],
    ) -> Result<bool, String> {
        if self.packed_uses.is_empty() || ids.len() < 3 {
            return Ok(false);
        }
        let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
            then_args,
            else_args,
            then_backedge: false,
            else_backedge: false,
        } = &self.hir.blocks[bi].term
        else {
            return Ok(false);
        };
        if !then_args.is_empty()
            || !else_args.is_empty()
            || !self.is_val_only_used_in_term(*cond, bi)
        {
            return Ok(false);
        }
        let Some(test) = self.captured_condition(ids, *cond) else {
            return Ok(false);
        };
        let miss = self.buf.new_label();
        let mut a = X64Asm::new(&mut self.buf);
        let cc = match test {
            Test::Length { array, .. } => {
                #[cfg(test)]
                EMITTED.set(EMITTED.get() | 1);
                Self::test_length(&mut a, array, false, miss);
                Cc::Ne
            }
            Test::Compare { left, right, cc } => {
                #[cfg(test)]
                EMITTED.set(EMITTED.get() | 2);
                Self::test_counters(&mut a, left, right, false, miss);
                cc
            }
        };
        a.jcc(cc, self.bb_labels[then_bb.0 as usize]);
        a.jmp(self.bb_labels[else_bb.0 as usize]);
        a.buf.bind(miss);
        if let Test::Length { deopt, .. } = test {
            // Restore the receiver before the length read. An accessor must
            // be able to consume fuel and suspend in its own frame.
            self.emit_inst(&self.hir.insts[ids[0].0 as usize])?;
            let exit = self.alloc_deopt_stub(deopt);
            X64Asm::new(&mut self.buf).jmp(exit);
            return Ok(true);
        }
        Ok(false)
    }

    fn direct_capture(a: &mut X64Asm<'_>, uv: u8) {
        a.mov_rm32(SCR0, R_FP, FP_OFF_CLOSURE as i32);
        let slot = (CL_OFF_UPVALS + usize::from(uv) * 4) as i32;
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, slot);
    }

    pub(in crate::arch) fn test_length(a: &mut X64Asm<'_>, uv: u8, direct: bool, miss: Label) {
        if direct {
            Self::direct_capture(a, uv);
        } else {
            Self::packed_cell(a, uv, miss);
            a.cmp8_mi_sib(R_CAGE, SCR2, 0, CELL_UPVAL_CELL);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, UPVAL_OFF_VALUE as i32);
        }
        const { assert!(SV_TAG_OBJECT == 0) }
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_ARRAY);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, SCR0, 4, 0);
    }

    pub(in crate::arch) fn test_counters(a: &mut X64Asm<'_>, lhs: u8, rhs: u8, direct_rhs: bool, miss: Label) {
        // The identical low bits preserve signed order over the full 29-bit range.
        Self::load_captured_integer(a, lhs, miss);
        a.mov32_rr(SCR3, SCR0);
        if direct_rhs {
            Self::direct_capture(a, rhs);
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, miss);
        } else {
            Self::load_captured_integer(a, rhs, miss);
        }
        a.cmp32_rr(SCR3, SCR0);
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[test]
fn captured_branches_replay_length_and_numeric_guards() {
    EMITTED.set(0);
    let source = r#"
        function make(list, i, limit) {
            return {
                test(n) {
                    if (list.length) return list.length;
                    if (i >= limit) return -2;
                    for (let k=0;k<n;k++) i = i+1;
                    return i;
                },
                set(a,b,c) { list = a; i = b; limit = c; }
            };
        }
        let x=make([],0,200), y=make([],2,1), calls=0, sum=0;
        for(let i=0;i<32;++i) sum += x.test(3) + y.test(1);
        const obj={get length(){ ++calls; return 0; }};
        void obj.length;
        x.set(obj,{valueOf(){++calls;return 3;}},2);
        sum+=x.test(1)+y.test(2);
        x.set([0],{valueOf(){++calls;return 3;}},2);
        sum+=x.test(1);
        x.set([],NaN,2);
        if(Number.isNaN(x.test(1))) sum+=100;
        globalThis.result=sum+calls*1000;
    "#;
    let check = |h: &crate::hir::HirFunction| {
        h.insts
            .iter()
            .any(|i| !i.dead && matches!(i.op, HirOp::StoreCell { .. }))
    };
    crate::slots::check_storage_case(source, 4617.0, check);
    let cold = source.replace("void obj.length;", "");
    crate::slots::check_storage_case(&cold, 3617.0, check);
    if std::env::var_os("IBEX_JIT_NO_CELL_TEST").is_none() {
        assert_eq!(EMITTED.get(), 3);
    }
}
