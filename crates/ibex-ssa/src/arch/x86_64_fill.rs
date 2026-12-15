//! @ref LLP 0032.003#2.2 — fill existing array slots in descending index order.
use super::x86_64::{F_SCR0, R_VM, SCR0, SCR1, SCR2, SCR3, X64Emitter};
use super::x86_64_enc::{Cc, Gpr::Rdi, X64Asm};
use super::x86_64_ring::{live, number};
use crate::abi::{
    DA_OFF_DATA, DA_OFF_LEN, SV_TAG_MASK, SV_TAG_SMI, SVA_OFF_DATA, VM_OFF_FUEL_BUDGET_LEFT,
};
use crate::hir::{CmpOp, HirFunction, HirOp::*, NumBinOp, Repr, Terminator::*, ValId};
use crate::lir::Loc;

pub(super) struct Fill {
    array: ValId,
    count: ValId,
    value: i32,
}

pub(super) fn select(h: &HirFunction, bi: usize) -> Option<Fill> {
    let header = &h.blocks[bi];
    let &[count] = header.params.as_slice() else {
        return None;
    };
    let Branch {
        cond,
        then_bb,
        then_args,
        then_backedge: true,
        else_backedge: false,
        ..
    } = &header.term
    else {
        return None;
    };
    let mut tests = live(h, header);
    let step = tests.next()?;
    let cmp = tests.next()?;
    if tests.next().is_some()
        || cmp.val != *cond
        || !matches!(step.op, F64Bin { op: NumBinOp::Add, a, b } if a == count && number(h, b, -1.))
        || !matches!(cmp.op, F64Cmp { op: CmpOp::Ge, a, b } if a == step.val && number(h, b, 0.))
    {
        return None;
    }
    let body = &h.blocks[then_bb.0 as usize];
    let Jump {
        target,
        args,
        is_backedge: false,
    } = &body.term
    else {
        return None;
    };
    let &[index] = args.as_slice() else {
        return None;
    };
    let pos = body.params.iter().position(|&id| id == index)?;
    if *target != header.id || body.preds != [header.id] || then_args[pos] != step.val {
        return None;
    }
    let mut store = None;
    for ins in live(h, body) {
        match ins.op {
            BoxF64(_) => {}
            PutByVal { obj, key, val, .. }
                if store.is_none() && matches!(h.inst(key).op, BoxF64(v) if v == index) =>
            {
                let BoxF64(v) = h.inst(val).op else {
                    return None;
                };
                let ConstF64(bits) = h.inst(v).op else {
                    return None;
                };
                let value = f64::from_bits(bits) as i32;
                if !(ibex_value::SMI_MIN..=ibex_value::SMI_MAX).contains(&value)
                    || (value as f64).to_bits() != bits
                {
                    return None;
                }
                store = Some(Fill {
                    array: obj,
                    count,
                    value,
                });
            }
            _ => return None,
        }
    }
    store
}

impl X64Emitter<'_> {
    pub(super) fn emit_descending_fill(&mut self, bi: usize, k: Fill) {
        if !self.lir.block_live_in[bi].contains(&k.array)
            || !matches!(
                self.lir.val_loc[k.array.0 as usize],
                Loc::GpReg(_) | Loc::RootSlot(_) | Loc::IntStack(_)
            )
            || self.hir.val_ty(k.count).repr != Repr::F64
            || !matches!(
                self.lir.val_loc[k.count.0 as usize],
                Loc::FpReg(_) | Loc::FpStack(_)
            )
        {
            return;
        }
        let scalar = self.buf.new_label();
        let done = self.buf.new_label();
        let doubles = self.buf.new_label();
        self.guard_exact_i32(k.count, Rdi, scalar);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_ri(Rdi, 2);
        a.jcc(Cc::L, scalar);
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as i32;
        a.mov_rm32(SCR0, R_VM, fuel);
        a.cmp32_rr(SCR0, Rdi);
        a.jcc(Cc::Be, scalar);
        self.guard_numeric_storage(k.array, true, scalar);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR1, Rdi);
        a.test32_ri(SCR0, 1);
        a.jcc(Cc::E, doubles);
        a.mov_rm32(SCR2, SCR0, DA_OFF_LEN as i32 - 1);
        a.cmp32_rr(Rdi, SCR2);
        a.jcc(Cc::A, scalar);
        a.mov_ri32(SCR2, ((k.value as u32) << 3 | SV_TAG_SMI) as i32);
        let values = a.buf.new_label();
        a.buf.bind(values);
        // The backing pointer is tagged. Inspect count - 1 before decrementing
        // so holes and inherited setters resume at the original loop test.
        let slot = SVA_OFF_DATA as i32 - 1 - 4;
        a.mov_rm32_sib(SCR3, SCR0, Rdi, 4, slot);
        a.and32_ri(SCR3, SV_TAG_MASK);
        a.cmp32_ri(SCR3, SV_TAG_SMI as i32);
        a.jcc(Cc::Ne, done);
        a.mov_mr32_sib(SCR0, Rdi, 4, slot, SCR2);
        a.add_ri32(Rdi, -1);
        a.jcc(Cc::Ne, values);
        a.jmp(done);

        a.buf.bind(doubles);
        a.mov_rm32(SCR2, SCR0, DA_OFF_LEN as i32);
        a.cmp32_rr(Rdi, SCR2);
        a.jcc(Cc::A, scalar);
        a.mov_ri64(SCR2, (k.value as f64).to_bits());
        let next = a.buf.new_label();
        a.buf.bind(next);
        a.mov_mr64_sib(SCR0, Rdi, 8, DA_OFF_DATA as i32 - 8, SCR2);
        a.add_ri32(Rdi, -1);
        a.jcc(Cc::Ne, next);

        a.buf.bind(done);
        a.sub32_rr(SCR1, Rdi);
        a.mov_rm32(SCR2, R_VM, fuel);
        a.sub32_rr(SCR2, SCR1);
        a.mov_mr32(R_VM, fuel, SCR2);
        a.cvtsi2sd_r32(F_SCR0, Rdi);
        self.store_fp(k.count, F_SCR0);
        self.buf.bind(scalar);
    }
}

// @ref LLP 0032.003#2.1 — on the keep edge of an in-place filter,
// copying an existing, writable object slot to itself has no effects.
#[cfg(all(unix, target_arch = "x86_64"))]
pub(super) mod filter {
    use super::*;
    use crate::abi::*;
    use crate::arch::x86_64::R_CAGE;
    use crate::arch::x86_64_enc::Gpr::Rcx;
    use crate::arch::x86_64_ring::branch;
    use crate::hir::IntBinOp;

    pub(in crate::arch) struct Prefix {
        base: ValId,
        shape: u32,
        capacity: u16,
        slot: u16,
        read: ValId,
        write: ValId,
        excluded: ValId,
    }

    pub(in crate::arch) fn select(h: &HirFunction, bi: usize) -> Option<Prefix> {
        let head = &h.blocks[bi];
        let &[write, ref unchanged @ .., read] = head.params.as_slice() else {
            return None;
        };
        if h.val_ty(write).repr != Repr::F64 || h.val_ty(read).repr != Repr::I32 {
            return None;
        }
        let mut it = live(h, head);
        let key = it.next()?;
        let guard = it.next()?;
        let field = it.next()?;
        let array = it.next()?;
        let len = it.next()?;
        let less = it.next()?;
        let GuardObjShape {
            val: base,
            shape_id: shape,
            min_inline_cap: capacity,
            ..
        } = guard.op
        else {
            return None;
        };
        let LoadObjSlot { obj, slot } = field.op else {
            return None;
        };
        if !matches!(key.op, BoxF64(v) if v == write)
            || obj != guard.val
            || slot >= capacity
            || !matches!(array.op, GuardPackedValuesArr { val, .. } if val == field.val)
            || !matches!(len.op, ArrOrTaLen(a) if a == array.val)
            || !matches!(less.op, I32Cmp { op: CmpOp::Lt, a, b } if (a, b) == (read, len.val))
            || it.next().is_some()
        {
            return None;
        }
        let (body, _) = branch(h, head, less)?;
        let body = &h.blocks[body];
        let mut it = live(h, body);
        let element = it.next()?;
        let test = it.next()?;
        let GuardObjectEq {
            a,
            b: excluded,
            neq: true,
            ..
        } = test.op
        else {
            return None;
        };
        if !matches!(element.op, LoadPackedValuesElem { arr, idx, .. } if (arr, idx) == (array.val, read))
            || a != element.val
            || it.next().is_some()
        {
            return None;
        }
        // The excluded edge runs unmodified. On the other edge allow
        // only a store of this element and a unit advance of each cursor.
        let Branch {
            cond,
            then_bb,
            then_args,
            then_backedge: false,
            ..
        } = &body.term
        else {
            return None;
        };
        let keep = &h.blocks[then_bb.0 as usize];
        if *cond != test.val || !then_args.is_empty() || !keep.params.is_empty() {
            return None;
        }
        let mut it = live(h, keep);
        let put = it.next()?;
        let one = it.next()?;
        let next = it.next()?;
        if !matches!(put.op, PutByVal { obj, key: k, val, .. }
                if (obj, k, val) == (field.val, key.val, element.val))
            || !number(h, one.val, 1.)
            || !matches!(next.op, F64Bin { op: NumBinOp::Add, a, b } if (a, b) == (write, one.val))
        {
            return None;
        }
        // Preserve any other loop variables, such as a removed-element count.
        let Jump {
            target,
            args,
            is_backedge: false,
        } = &keep.term
        else {
            return None;
        };
        let latch = &h.blocks[target.0 as usize];
        if it.next().is_some()
            || args.len() != latch.params.len()
            || args.split_first() != Some((&next.val, unchanged))
        {
            return None;
        }
        let mut it = live(h, latch);
        let increment = it.next()?;
        if !matches!(increment.op, I32Bin { op: IntBinOp::Add, a, b }
                if a == read && matches!(h.inst(b).op, ConstI32(1)))
            || !matches!(it.next()?.op, FuelCheck { target_pc, .. } if target_pc == head.bc_pc)
            || it.next().is_some()
            || !matches!(&latch.term, Jump { target, args, is_backedge: true }
                if *target == head.id && args.split_last() == Some((&increment.val, latch.params.as_slice())))
        {
            return None;
        }
        Some(Prefix {
            base,
            shape,
            capacity,
            slot,
            read,
            write,
            excluded,
        })
    }

    impl X64Emitter<'_> {
        pub(in crate::arch) fn emit_filter_prefix(&mut self, bi: usize, k: Prefix) {
            if [k.base, k.excluded].iter().any(|v| {
                !self.lir.block_live_in[bi].contains(v)
                    || !matches!(
                        self.lir.val_loc[v.0 as usize],
                        Loc::GpReg(_) | Loc::RootSlot(_) | Loc::IntStack(_)
                    )
                    || self.hir.val_ty(*v).repr != Repr::Tagged
            }) {
                return;
            }
            let scalar = self.buf.new_label();
            let scan = self.buf.new_label();
            let done = self.buf.new_label();
            self.guard_exact_i32(k.write, SCR3, scalar);
            self.load_gp(SCR2, k.read);
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_rr(SCR3, SCR2);
            a.jcc(Cc::Ne, scalar);
            self.load_gp(SCR0, k.base);
            let mut a = X64Asm::new(&mut self.buf);
            crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, scalar);
            a.mov32_rr(SCR0, SCR0);
            crate::arch::x86_64_update::check_shape(
                &mut a,
                k.shape,
                k.capacity,
                self.hir.overflow_caps.get(&k.shape).copied(),
                scalar,
            );
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR0,
                1,
                OBJ_OFF_SLOTS as i32 + 4 * i32::from(k.slot),
            );
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, scalar);
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, scalar);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.and32_ri(
                SCR1,
                0xffff_00ff | C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS,
            );
            a.cmp32_ri(
                SCR1,
                i32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::PackedValues as i32) << 16),
            );
            a.jcc(Cc::Ne, scalar);
            a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 4);
            a.test32_rr(SCR2, SCR2);
            a.jcc(Cc::L, scalar);
            a.cmp32_rr(SCR3, SCR2);
            a.jcc(Cc::Ae, scalar);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, scalar);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
            a.cmp32_rr(SCR1, SCR2);
            a.jcc(Cc::B, scalar);
            a.lea_sib(Rdi, R_CAGE, SCR0, 1, SVA_OFF_DATA as i32);
            self.load_gp(SCR0, k.excluded);
            let mut a = X64Asm::new(&mut self.buf);
            crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, scalar);
            a.mov32_rr(SCR1, SCR0);
            let fuel = VM_OFF_FUEL_BUDGET_LEFT as i32;
            // The raw backing pointer and saved RCX live only until done.
            // Leave the last tick and the first unusual element to the scalar loop.
            a.push(Rcx);
            a.mov_rm32(Rcx, R_VM, fuel);
            a.buf.bind(scan);
            a.cmp32_ri(Rcx, 1);
            a.jcc(Cc::Be, done);
            a.mov_rm32_sib(SCR0, Rdi, SCR3, 4, 0);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, done);
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, done);
            a.cmp32_rr(SCR0, SCR1);
            a.jcc(Cc::E, done);
            a.sub_ri32(Rcx, 1);
            a.add_ri32(SCR3, 1);
            a.cmp32_rr(SCR3, SCR2);
            a.jcc(Cc::B, scan);
            a.buf.bind(done);
            a.mov_mr32(R_VM, fuel, Rcx);
            a.pop(Rcx);
            // Without progress, even the sign of a zero write index must survive.
            self.load_gp(SCR2, k.read);
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_rr(SCR3, SCR2);
            a.jcc(Cc::E, scalar);
            a.cvtsi2sd_r32(F_SCR0, SCR3);
            self.store_gp(k.read, SCR3);
            self.store_fp(k.write, F_SCR0);
            self.buf.bind(scalar);
        }
    }
}

#[cfg(all(test, unix, target_arch = "x86_64"))]
mod tests {
    fn filter_selection(h: &super::HirFunction) -> bool {
        let enabled = std::env::var_os("IBEX_JIT_NO_FILTER_ARRAY").is_none()
            && std::env::var_os("IBEX_JIT_NO_INDEX_EQ").is_none();
        (0..h.blocks.len()).any(|bi| super::filter::select(h, bi).is_some()) == enabled
    }

    #[test]
    fn filter_returns_the_kept_count_after_the_first_move() {
        let src = r#"
            function compact(bag, skip) {
                var out = 0;
                for (var i = 0; i < bag.a.length; ++i) {
                    var item = bag.a[i];
                    if (item != skip) {
                        bag.a[out] = item;
                        ++out;
                    }
                }
                return out;
            }
            var x = {}, y = {}, z = {}, bag = {a: [x,y,x,z]};
            for (var n = 0; n < 20; ++n) if (compact(bag, z) !== 3) throw "count";
            globalThis.result = compact(bag, x);
            if (bag.a[0] !== y || bag.a[1] !== z) throw "order";
        "#;
        crate::slots::check_storage_case(src, 2., filter_selection);
    }

    #[test]
    fn in_place_filter_preserves_writes_and_resumes_at_the_first_unfinished_index() {
        let template = r#"
            "use strict";
            function filter(needle) {
                var write = 0, skipped = 0;
                for (var read = 0; read < this.items.length; ++read) {
                    var value = this.items[read];
                    if (value != needle) {
                        this.items[write] = value;
                        ++write;
                    } else {
                        ++skipped;
                    }
                }
                for (var k = 0; k < skipped; ++k) this.items.pop();
            }
            var hits = 0, x = {valueOf(){++hits;return 7;}}, y = {}, z = {};
            var bag = {items:[x,y,x,z], filter:filter};
            for (var i = 0; i < 20; ++i) {
                bag.filter(z);
                if (bag.items.length !== 3 || bag.items[2] !== x) throw "length";
                bag.items.push(z);
            }
            var needle = x;
            // CHANGE
            try { bag.filter(needle); } catch (e) { hits += 10; }
            globalThis.result = hits * 100 + bag.items.length * 10 + (bag.items[0] === y ? 1 : 0);
        "#;
        for (change, expected) in [
            ("", 21.),
            ("needle = y;", 30.),
            ("needle = 7;", 221.),
            // The kept prefix spans multiple 83-tick slices.
            ("for (var j=0; j<180; ++j) bag.items.push(y); needle={};", 1840.),
            ("bag.items[2] = 7;", 121.),
            ("delete bag.items[1];", 20.),
            ("Object.freeze(bag.items); needle = z;", 1040.),
            (
                "Object.defineProperty(bag.items, 1, {get(){++hits;return y}, set(){++hits}}); needle = z;",
                230.,
            ),
        ] {
            let src = template.replace("// CHANGE", change);
            crate::slots::check_storage_case(&src, expected, filter_selection);
        }
    }

    #[test]
    fn descending_fill_preserves_the_unfinished_iteration_and_fuel() {
        let template = r#"
            "use strict";
            function fill(a, k) {
                let n = 2 * k;
                while (--n >= 0) a[n] = 13;
                return n;
            }
            function make() {
                const a=[{}];
                for (let i=0; i<8; i++) a[i]=i;
                return a;
            }
            let a=make(), hits=0;
            for (let i=0; i<16; i++) fill(a, 4);
            a=make();
            CHANGE
            let count=0;
            try { count=fill(a, 4); } catch (e) { hits++; }
            globalThis.result=1000*hits + 100*count + a[1] + a[7];
        "#;
        for (change, expected) in [
            ("", -74.),
            ("a=[1,2.25,3,4,-0,NaN,7,8];", -74.),
            ("a[4]={};", -74.),
            ("a.length=3;", -74.),
            ("Object.freeze(a);", 1008.),
            ("Object.defineProperty(a, 4, {writable:false});", 1014.),
            (
                "delete a[4]; Object.setPrototypeOf(a, {set 4(v){ hits+=a[7]; a[7]=v+2; }});",
                12928.,
            ),
        ] {
            let src = template.replace("CHANGE", change);
            crate::slots::check_storage_case(&src, expected, |h| {
                (0..h.blocks.len()).any(|bi| super::select(h, bi).is_some())
            });
        }
    }
}

#[cfg(all(unix, target_arch = "x86_64"))]
pub(crate) mod counter;
