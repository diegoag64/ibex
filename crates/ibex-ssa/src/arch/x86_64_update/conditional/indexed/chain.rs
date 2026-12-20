//! @ref LLP 0032.003#2.1 — the nonempty branch can forward a field
//! through a method which links a new last element and returns the head.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct Chain {
    pub(super) regs: u16,
    pub(super) link: u16,
    pub(super) pair: bool,
    pub(super) method: Method,
}

pub(super) fn select(
    vm: &Vm,
    p: &Plan,
    shape: u32,
    stores: &[(Field, Write)],
    regs: u16,
) -> Option<Chain> {
    let m = vm.modules.get(p.module as usize)?;
    let v = m.view();
    let meta = v.function_meta(p.wrapper)?;
    let body = decode_all(v.function_code(&meta)?).ok()?;
    let Op::LoadThis(this) = body[0].op else {
        return None;
    };
    let Op::JNotNullish { target, .. } = body[2].op else {
        return None;
    };
    let [get, read, invoke, save, ret, ..] = &body[body.iter().position(|i| i.pc == target)?..]
    else {
        return None;
    };
    let Op::GetById {
        obj,
        dst: method,
        ic,
        ..
    } = get.op
    else {
        return None;
    };
    let Op::GetById {
        obj: base,
        dst: head,
        ic: load,
        ..
    } = read.op
    else {
        return None;
    };
    let Op::CallThis1 {
        dst: result,
        callee,
        this_r,
        a0,
    } = invoke.op
    else {
        return None;
    };
    let Op::PutById {
        obj: receiver,
        val,
        ic: write,
        ..
    } = save.op
    else {
        return None;
    };
    if (obj, base, this_r, callee, a0, receiver, val)
        != (p.input, this, p.input, method, head, this, result)
        || target <= body[2].pc
        || p.input == p.peer
        || [method, head, result].iter().any(|&r| r < 2 || r == this)
        || method == head
        || returns(&body, ret.pc)? != p.peer
    {
        return None;
    }
    let lookup = |ic: u8| {
        classify_live_pic(
            vm,
            m.ics_storage.get(p.wrapper as usize)?.get(ic as usize)?,
            vm.shapes.proto_epoch & 0x00ff_ffff,
            vm.shapes.proto_mutation_epoch,
        )
    };
    for ic in [load, write] {
        if !matches!(lookup(ic)?, IcHint::MonoOwnInline { shape_id, slot }
            if shape_id == p.shape && slot == p.test)
        {
            return None;
        }
    }
    let IcHint::ProtoJsMethod {
        recv_shape_id,
        fn_id,
        proto_mutation_epoch,
        proto_hops: 1,
        holder_slot,
        holder_is_overflow,
    } = lookup(ic)?
    else {
        return None;
    };
    let child = v.function_meta(fn_id)?;
    if recv_shape_id != shape
        || proto_mutation_epoch != p.update.epoch
        || m.funcs.get(fn_id as usize)?.code.is_null()
        || !m.jit_despec_pcs[fn_id as usize].is_empty()
        || child.flags != 0
        || child.num_upvalues != 0
        || child.exc_count != 0
        || child.num_params != 1
        || child.code_len > 96
    {
        return None;
    }
    let bytes = v.function_code(&child)?;
    let code = decode_all(bytes).ok()?;
    if !distinct_inline_caches(bytes, &code) {
        return None;
    }
    let feedback = FeedbackSnapshot::capture_with_body(vm, p.module, fn_id, None, &code);
    let link = walk(&code, &feedback, shape, 1)?;
    // The parent has already proved that it clears this same field.
    if !stores.iter().any(|&(f, w)| {
        f == Field(ARG, link) && matches!(w, Write::Literal(n) if n == SmallValue::NULL.0)
    }) {
        return None;
    }
    Some(Chain {
        regs: regs
            .checked_add(meta.num_regs)?
            .checked_add(child.num_regs)?,
        link,
        method: Method(fn_id, p.module, holder_slot, holder_is_overflow),
        pair: walk(&code, &feedback, shape, 2) == Some(link),
    })
}

use crate::arch::forward::walk;

impl Chain {
    pub(super) fn emit(
        self,
        a: &mut X64Asm<'_>,
        q: &Prefix,
        miss: Label,
        guards: &mut leaf::Guards,
        known: TransferFacts,
        shape: u32,
    ) {
        // SCR0 is the head. The conditional receiver stores the same
        // reference it read, so no reference change is required there.
        if guards.may_be_global(shape) {
            a.mov_rm32(SCR1, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            a.cmp32_rr(SCR1, SCR2);
            a.jcc(Cc::E, miss);
        }
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
        let ready = a.buf.new_label();
        a.mov_ri32(SCR3, 0);
        let node = a.buf.new_label();
        a.buf.bind(node);
        compact_object(a, miss);
        a.cmp32_rr(SCR0, ARG);
        a.jcc(Cc::E, miss);
        walk_header(a, SCR1, q.arg_shape, self.link + 1, miss);
        a.mov32_rr(SCR2, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, slot(self.link));
        a.cmp32_ri(SCR0, SmallValue::NULL.0 as i32);
        a.jcc(Cc::E, ready);
        a.cmp32_ri(SCR0, SV_UNDEFINED_BITS as i32);
        if self.pair {
            a.jcc(Cc::E, ready);
            a.test32_rr(SCR3, SCR3);
            a.jcc(Cc::Ne, miss);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 4);
            a.jcc(Cc::Be, miss);
            a.mov_ri32(SCR3, 1);
            a.jmp(node);
        } else {
            a.jcc(Cc::Ne, miss);
        }
        a.buf.bind(ready);
        if known.append != Some(self.method) {
            guards.check(a, self.method, ARG, miss);
        }
        if guards.may_be_global(q.arg_shape) {
            a.mov_rm32(SCR1, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            a.cmp32_rr(SCR1, SCR2);
            a.jcc(Cc::E, miss);
        }
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR0, ARG);
        barrier(a, miss);
        q.validate(a, miss, known, guards);
        q.peer.load(a);
        compact_object(a, miss);
        a.mov_ri64(Gpr::Rdi, VAL_PTAG_OBJECT);
        a.or_rr(Gpr::Rdi, SCR0);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, slot(self.link), ARG);
        if self.pair {
            // @ref LLP 0032.003#2.2 — this optional backedge is paid
            // before the shared return subtracts the fixed entry count.
            let fuel = if guards.carries_fuel {
                Gpr::Rbx
            } else {
                a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
                SCR0
            };
            a.sub32_rr(fuel, SCR3);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, fuel);
        }
    }
}
