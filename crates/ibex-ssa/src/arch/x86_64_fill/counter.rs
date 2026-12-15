//! @ref LLP 0032.003#2.2 — fill an array with successive values of a
//! wrapping field counter. All guards precede the first mutation.
use super::*;
use crate::abi::*;
use crate::arch::{
    Label,
    x86_64::R_CAGE,
    x86_64_enc::Gpr,
    x86_64_ring::{branch, forward},
    x86_64_update::check_shape,
};
use crate::hir::HirOp;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Counter {
    pub(in crate::arch) header: usize,
    index: ValId,
    global: u32,
    overflow_cap: Option<u32>,
    limit: u16,
    pub(in crate::arch) owner: ValId,
    pub(in crate::arch) target: ValId,
    pub(in crate::arch) owner_shape: u32,
    pub(in crate::arch) target_shape: u32,
    pub(in crate::arch) counter: u16,
    pub(in crate::arch) array: u16,
    wrap: i32,
    pub(in crate::arch) exit: usize,
}

// @ref LLP 0032.003#2.2 — require private feedback at the original
// writes and a mutable non-prototype shape. Promotion to a prototype
// changes the ordinary object's shape and fails the runtime guard.
pub(crate) fn for_caller(
    vm: &ibex_vm::Vm,
    view: &ibex_bc::format::ModuleView<'_>,
    h: &HirFunction,
) -> Option<Box<Counter>> {
    let candidate = (0..h.blocks.len()).find_map(|bi| select(h, bi))?;
    if !crate::arch::x86_64_update::can_write(vm, candidate.owner_shape) {
        return None;
    }
    let bytes = view.function_code(&view.function_meta(h.fn_id)?)?;
    let body = ibex_bc::decode::decode_all(bytes).ok()?;
    ibex_bc::decode::distinct_inline_caches(bytes, &body).then(|| Box::new(candidate))
}

fn same_receiver(op: &HirOp, base: ValId, expected: u32) -> bool {
    matches!(*op, GuardObjShape { val, shape_id, .. } if val == base && shape_id == expected)
}

pub(in crate::arch) fn select(h: &HirFunction, bi: usize) -> Option<Counter> {
    let header = &h.blocks[bi];
    let &[index] = header.params.as_slice() else {
        return None;
    };
    let mut it = live(h, header);
    let key = it.next()?;
    let root = it.next()?;
    let len = it.next()?;
    let GuardObjShape {
        val: global,
        shape_id: g,
        ..
    } = root.op
    else {
        return None;
    };
    let (obj, limit, capacity, bound) = match len.op {
        LoadObjOverflowSlot { obj, ov_slot, .. } => {
            let num = it.next()?;
            if !matches!(num.op, GuardNum { val, .. } if val == len.val) {
                return None;
            }
            (obj, ov_slot, Some(*h.overflow_caps.get(&g)?), num.val)
        }
        LoadObjSlotF64 { obj, slot, .. } if slot != u16::MAX => (obj, slot, None, len.val),
        _ => return None,
    };
    let cmp = it.next()?;
    if !matches!(key.op, BoxF64(v) if v == index)
        || !matches!(h.inst(global).op, LoadGlobal)
        || obj != root.val
        || !matches!(cmp.op, F64Cmp { op: CmpOp::Lt, a, b } if (a, b) == (index, bound))
        || it.next().is_some()
    {
        return None;
    }

    // Accept only a unit increment followed by one optional reset to one.
    let (body, exit) = branch(h, header, cmp)?;
    let body = &h.blocks[body];
    let mut it = live(h, body);
    let receiver = it.next()?;
    let old = it.next()?;
    let sum = it.next()?;
    let boxed = it.next()?;
    let store = it.next()?;
    let test = it.next()?;
    let GuardObjShape {
        val: owner,
        shape_id: owner_shape,
        ..
    } = receiver.op
    else {
        return None;
    };
    let LoadObjSlotF64 {
        obj, slot: counter, ..
    } = old.op
    else {
        return None;
    };
    let F64Bin {
        op: NumBinOp::Add,
        a,
        b: one,
    } = sum.op
    else {
        return None;
    };
    let F64Cmp {
        op: CmpOp::Gt,
        a: new,
        b: cap,
    } = test.op
    else {
        return None;
    };
    let ConstF64(bits) = h.inst(cap).op else {
        return None;
    };
    let wrap = f64::from_bits(bits) as i32;
    if obj != receiver.val
        || a != old.val
        || !number(h, one, 1.)
        || !matches!(boxed.op, BoxF64(v) if v == sum.val)
        || !matches!(store.op, StoreObjSlot { obj, slot, val, .. } if (obj, slot, val) == (receiver.val, counter, boxed.val))
        || new != sum.val
        || !(1..ibex_value::SMI_MAX).contains(&wrap)
        || (wrap as f64).to_bits() != bits
        || it.next().is_some()
    {
        return None;
    }
    let (reset, latch) = branch(h, body, test)?;
    // @ref LLP 0032.003#2.2 — the non-reset path of a fused
    // comparison can reach the same latch by one empty forward jump.
    let skip = &h.blocks[latch];
    let latch = forward(&mut live(h, skip), skip, &[]).unwrap_or(latch);
    if !h.blocks[latch].params.is_empty() {
        return None;
    }
    let reset = &h.blocks[reset];
    let mut it = live(h, reset);
    let value = it.next()?;
    if !matches!(value.op, BoxF64(v) if v == one)
        || !matches!(it.next()?.op, StoreObjSlot { obj, slot, val, .. } if (obj, slot, val) == (receiver.val, counter, value.val))
        || forward(&mut it, reset, &[])? != latch
    {
        return None;
    }

    // The store must consume that same field after the two paths rejoin.
    let latch = &h.blocks[latch];
    let mut it = live(h, latch);
    let holder = it.next()?;
    let data = it.next()?;
    let reload = it.next()?;
    let current = it.next()?;
    let put = it.next()?;
    let next = it.next()?;
    let GuardObjShape {
        val: target,
        shape_id: target_shape,
        ..
    } = holder.op
    else {
        return None;
    };
    let LoadObjSlot { obj, slot: array } = data.op else {
        return None;
    };
    if obj != holder.val
        || !same_receiver(&reload.op, owner, owner_shape)
        || !matches!(current.op, LoadObjSlot { obj, slot } if (obj, slot) == (reload.val, counter))
        || !matches!(put.op, PutByVal { obj, key: k, val, .. } if (obj, k, val) == (data.val, key.val, current.val))
        || !matches!(next.op, F64Bin { op: NumBinOp::Add, a, b } if (a, b) == (index, one))
        || !matches!(it.next()?.op, FuelCheck { target_pc, .. } if target_pc == header.bc_pc)
        || it.next().is_some()
        || !matches!(&latch.term, Jump { target, args, is_backedge: true } if *target == header.id && args == &[next.val])
        || [counter, array].contains(&u16::MAX)
        || [target_shape, g].contains(&owner_shape)
        || std::env::var_os("IBEX_JIT_NO_COUNTER_FILL").is_some()
    {
        return None;
    }
    Some(Counter {
        header: bi,
        index,
        global: g,
        overflow_cap: capacity,
        limit,
        owner,
        target,
        owner_shape,
        target_shape,
        counter,
        array,
        wrap,
        exit,
    })
}

fn slot(n: u16) -> i32 {
    OBJ_OFF_SLOTS as i32 + 4 * i32::from(n)
}

fn guard_integer(a: &mut X64Asm<'_>, value: Gpr, miss: Label) {
    if value != SCR1 {
        a.mov32_rr(SCR1, value);
    }
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
}

impl Counter {
    // The limit, initial counter and raw backing remain in SCR3, SCR2
    // and SCR0 respectively. No callback or allocation can observe them.
    pub(in crate::arch) fn guard(
        &self,
        a: &mut X64Asm<'_>,
        owner: Gpr,
        target: Gpr,
        extra: i32,
        miss: Label,
    ) {
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        if let Some(cap) = self.overflow_cap {
            check_shape(a, self.global, 0, Some(cap), miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.cmp32_mi_sib(R_CAGE, SCR0, SVA_OFF_LEN as i32, i32::from(self.limit));
            a.jcc(Cc::Be, miss);
            a.mov_rm32_sib(
                SCR3,
                R_CAGE,
                SCR0,
                1,
                SVA_OFF_DATA as i32 + 4 * i32::from(self.limit),
            );
        } else {
            check_shape(a, self.global, self.limit + 1, None, miss);
            a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, slot(self.limit));
        }
        guard_integer(a, SCR3, miss);
        a.sar32_imm(SCR3, 3);
        a.cmp32_ri(SCR3, 64);
        a.jcc(Cc::A, miss);
        a.test32_rr(SCR3, SCR3);
        a.jcc(Cc::E, miss);
        a.mov32_rr(SCR1, SCR3);
        a.add_ri32(SCR1, extra);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Be, miss);

        a.mov_rm32_sib(SCR1, R_CAGE, owner, 1, 0);
        a.test32_ri(
            SCR1,
            C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_OBJ_NON_CONFIG,
        );
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR2, R_CAGE, owner, 1, slot(self.counter));
        guard_integer(a, SCR2, miss);
        a.cmp32_ri(SCR2, self.wrap * 8 + SV_TAG_SMI as i32);
        a.jcc(Cc::A, miss);

        a.mov_rm32_sib(SCR0, R_CAGE, target, 1, slot(self.array));
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.mov32_rr(Rdi, SCR1);
        a.and32_ri(
            Rdi,
            0xff | C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS | ibex_heap::FLAG_CELL_IS_PROTO,
        );
        a.cmp32_ri(Rdi, i32::from(CELL_ARRAY));
        a.jcc(Cc::Ne, miss);
        a.shr32_imm(SCR1, 16);
        a.cmp32_ri(SCR1, ibex_heap::ElementsKind::PackedValues as i32);
        a.jcc(Cc::B, miss);
        a.cmp32_ri(SCR1, ibex_heap::ElementsKind::HoleyValues as i32);
        a.jcc(Cc::A, miss);
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, 4);
        a.jcc(Cc::A, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, SVA_OFF_LEN as i32);
        a.jcc(Cc::A, miss);
        a.lea_sib(SCR0, R_CAGE, SCR0, 1, SVA_OFF_DATA as i32);
        // Existing integers exclude holes, inherited setters, and aliases
        // with cached object-valued array entries in an enclosing walk.
        let check = a.buf.new_label();
        a.xor32_rr(Rdi, Rdi);
        a.buf.bind(check);
        a.mov_rm32_sib(SCR1, SCR0, Rdi, 4, 0);
        guard_integer(a, SCR1, miss);
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, SCR3);
        a.jcc(Cc::B, check);
    }

    pub(in crate::arch) fn commit(&self, a: &mut X64Asm<'_>, owner: Gpr) {
        let next = a.buf.new_label();
        a.mov_ri32(SCR1, 8 + SV_TAG_SMI as i32);
        a.xor32_rr(Rdi, Rdi);
        a.buf.bind(next);
        // The checked initial value and reset bound leave room for
        // one more packed increment without signed overflow.
        a.add_ri32(SCR2, 8);
        a.cmp32_ri(SCR2, self.wrap * 8 + SV_TAG_SMI as i32);
        a.cmov32(Cc::A, SCR2, SCR1);
        a.mov_mr32_sib(SCR0, Rdi, 4, 0, SCR2);
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, SCR3);
        a.jcc(Cc::B, next);
        a.mov_mr32_sib(R_CAGE, owner, 1, slot(self.counter), SCR2);
    }
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_counter_fill(&mut self, bi: usize, k: Counter) {
        use Gpr::{R8, R9};
        if [k.owner, k.target].iter().any(|v| {
            !self.lir.block_live_in[bi].contains(v)
                || !matches!(self.lir.val_loc[v.0 as usize], Loc::RootSlot(_))
                || self.hir.val_ty(*v).repr != Repr::Tagged
        }) || self.hir.val_ty(k.index).repr != Repr::F64
            || !matches!(
                self.lir.val_loc[k.index.0 as usize],
                Loc::FpReg(_) | Loc::FpStack(_)
            )
        {
            return;
        }
        #[cfg(test)]
        EMITTED.set(true);
        let scalar = self.buf.new_label();
        let restore = self.buf.new_label();
        self.guard_exact_i32(k.index, SCR0, scalar);
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, scalar);
        a.push(R8);
        a.push(R9);
        for (reg, v, id, n) in [
            (R8, k.owner, k.owner_shape, k.counter),
            (R9, k.target, k.target_shape, k.array),
        ] {
            self.load_gp(SCR0, v);
            let mut a = X64Asm::new(&mut self.buf);
            crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, restore);
            a.mov32_rr(SCR0, SCR0);
            check_shape(&mut a, id, n + 1, None, restore);
            a.mov32_rr(reg, SCR0);
        }
        let mut a = X64Asm::new(&mut self.buf);
        k.guard(&mut a, R8, R9, 0, restore);
        k.commit(&mut a, R8);
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as i32;
        a.mov_rm32(SCR0, R_VM, fuel);
        a.sub32_rr(SCR0, SCR3);
        a.mov_mr32(R_VM, fuel, SCR0);
        a.cvtsi2sd_r32(F_SCR0, SCR3);
        self.store_fp(k.index, F_SCR0);
        let mut a = X64Asm::new(&mut self.buf);
        a.buf.bind(restore);
        a.pop(R9);
        a.pop(R8);
        a.buf.bind(scalar);
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn counter_fill_checks_the_live_bound_counter_and_destination() {
    if std::env::var_os("IBEX_JIT_NO_COUNTER_FILL").is_some() {
        return;
    }
    EMITTED.set(false);
    let template = r#"
        "use strict";
        globalThis.countToFill = 4;
        function write(record) {
            for (var i = 0; i < countToFill; i++) {
                this.value++;
                if (this.value > 3) this.value = 1;
                record.output[i] = this.value;
            }
        }
        let owner = {value: 2, write: write}, record = {output:[{}, 0, 0, 0]};
        for (let k=0; k<20; ++k) owner.write(record);
        let a = record.output, seen = 0;
        owner.value = 2;
        for (let i=0; i<4; i++) a[i]=0;
        CHANGE
        try { owner.write(record); } catch (e) { seen++; }
        globalThis.result = seen*10000 + owner.value*1000 + a[0]*100 + a[1]*10 + a[3];
    "#;
    for (change, expected) in [
        ("", 3313.),
        ("globalThis.countToFill = 2;", 1310.),
        ("globalThis.countToFill = 0;", 2000.),
        ("globalThis.countToFill = 2.5;", 2310.),
        ("owner.value = 1.5;", 3263.),
        ("Object.freeze(a);", 13000.),
        ("Object.freeze(owner);", 12000.),
        ("Object.defineProperty(a, 2, {set(v){throw v;}});", 12310.),
    ] {
        crate::slots::check_storage_case(&template.replace("CHANGE", change), expected, |h| {
            (0..h.blocks.len()).any(|bi| select(h, bi).is_some())
        });
    }
    assert!(EMITTED.get());
}
