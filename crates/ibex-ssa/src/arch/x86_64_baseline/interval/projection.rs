//! @ref LLP 0032.003#2.2 — forward the result into a wider record.
use super::*;
use Op::*;
use forward::ObjectSlot;
use ibex_value::Value;

pub(super) fn candidate(code: &[DecodedInst]) -> bool {
    matches!(code, [start, field, call, _, _, alloc, _, _, _, ret] if matches!(
        (start.op, field.op, call.op, alloc.op, ret.op),
        (LoadThis(_), GetById { .. }, CallProp1 { .. }, NewObjectWithBuffer { .. }, Ret(_))))
}

#[derive(Clone, Copy)]
pub(super) struct Projection {
    pub(super) receiver: Value,
    pub(super) function: Value,
    pub(super) getter: Capture,
    pub(super) regs: u16,
    pub(super) inner: u16,
    id: u32,
    field: ObjectSlot,
    method: access::Global,
    shape: u32,
    tid: u16,
    order: [Gpr; 2],
}

pub(super) fn select(
    vm: &Vm,
    module: u32,
    this: Value,
    code: &[DecodedInst],
) -> Option<Projection> {
    if vm.heap.max_heap_bytes < ibex_heap::DEFAULT_MAX_HEAP_BYTES
        || std::env::var_os("IBEX_JIT_NO_INTERVAL_FORWARD").is_some()
    {
        return None;
    }
    let [start, field, call, x, y, alloc, first, second, third, ret] = code else {
        return None;
    };
    let GetById { obj, dst, atom, .. } = field.op else {
        return None;
    };
    let CallProp1 { obj: target, dst: record, atom: name, a0: 0, .. } = call.op else {
        return None;
    };
    let NewObjectWithBuffer { dst: result, tid } = alloc.op else {
        return None;
    };
    let GetById { obj: a, dst: left, atom: one, .. } = x.op else {
        return None;
    };
    let GetById { obj: b, dst: right, atom: two, .. } = y.op else {
        return None;
    };
    let put = |slot, val| PutOwnBySlot { obj: result, slot, val };
    if start.op != LoadThis(obj)
        || target != dst
        || a != record
        || b != record
        || left == record
        || left == right
        || [obj, dst, record, left, right, result].contains(&0)
        || [left, right].contains(&result)
        || first.op != put(0, left)
        || second.op != put(1, right)
        || third.op != put(2, 0)
        || ret.op != Ret(result)
    {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let key = |id: u16| m.mod_str_atoms.get(id as usize).copied().filter(|k| *k != u32::MAX);
    let field = lookup::object_slot(vm, this, key(atom)?)?;
    let receiver = field.sample(vm, this)?;
    let method_key = key(name)?;
    if vm.shapes.lookup(lookup::object_shape(vm, receiver)?, method_key).is_some() {
        return None;
    }
    let proto = ibex_vm::es2024_ops::prototype_of(vm, receiver);
    if proto.is_null() {
        return None;
    }
    let holder = Value::from_object(proto);
    let shape = lookup::object_shape(vm, holder)?;
    let prop = vm.shapes.lookup(shape, method_key)?;
    if prop.attrs & ibex_vm::shape::PROP_ACCESSOR != 0 {
        return None;
    }
    let slot = u16::try_from(prop.slot).ok()?;
    // SAFETY: object_shape established an ordinary live prototype.
    let cap = unsafe { (*vm.heap.ptr_to_raw(proto).cast::<ibex_heap::CellHeader>()).aux() };
    let method = if slot < cap {
        access::Global::Inline(ObjectSlot { shape, slot })
    } else {
        access::Global::Overflow { shape, slot: slot - cap, cap }
    };
    let function = ibex_vm::object::read_own_slot(vm, proto, prop.slot);
    let id = forward::closure(vm, module, function)?.header.extra;
    let (regs, body) = unary_body(vm, module, id)?;
    let (getter, inner) = super::select(&body)?;
    let template = m.obj_tmpls.get(inner as usize)?;
    let shape = template.shape_id;
    if template.ready == 0
        || template.slot_count != 2
        || !vm.shapes.is_valid_id(shape)
        || vm.shapes.is_dict(shape)
    {
        return None;
    }
    let source = |atom| {
        let prop = vm.shapes.lookup(shape, key(atom)?)?;
        if prop.attrs != ibex_vm::shape::PROP_DEFAULT {
            return None;
        }
        [R8, R9].get(prop.slot as usize).copied()
    };
    Some(Projection {
        receiver,
        function,
        getter,
        regs,
        inner,
        field,
        method,
        id,
        shape,
        tid,
        order: [source(one)?, source(two)?],
    })
}

impl Projection {
    // Follow this.field to a receiver without an own method. The shape
    // of its live immediate prototype proves the data slot. Check the
    // closure again because assigning another function can keep that shape.
    pub(super) fn enter(self, a: &mut X64Asm<'_>, slot: ObjectSlot, miss: Label) {
        a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
        forward::untag_object(a, miss);
        self.field.read(a, miss);
        a.mov32_rr(SCR0, SCR0);
        slot.guard(a, miss);
        a.mov_mr32(Gpr::Rsp, 0, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        self.method.load_from(a, R_CAGE, SCR0, SCR1, miss);
        crate::arch::x86_64_call::guard_known_closure(a, self.id, miss);
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR2,
            1,
            (CL_OFF_UPVALS + usize::from(self.getter.idx) * 4) as i32,
        );
    }

    // The pair is private and both reads address its own data slots.
    // Recheck the template before replacing them with their packed values.
    // The projection's allocation is the first visible change.
    pub(super) fn finish(self, a: &mut X64Asm<'_>, miss: Label, cold: Label) {
        let disp = i32::from(self.inner) * SIZE_OBJ_TMPL as i32;
        a.mov_rm64(SCR0, R_VM, VM_OFF_OBJ_TMPLS as i32);
        a.cmp32_mi(SCR0, disp + OTMPL_OFF_READY as i32, 0);
        a.jcc(Cc::E, cold);
        a.cmp32_mi(SCR0, disp + OTMPL_OFF_SHAPE_ID as i32, self.shape as i32);
        a.jcc(Cc::Ne, miss);
        // Preserve the nursery check for both original allocations. Use
        // full-width addition even when the end of the cage is near 4 GiB.
        let outer = i32::from(self.tid) * SIZE_OBJ_TMPL as i32;
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32);
        for at in [disp, outer] {
            a.mov_rm32(SCR2, SCR0, at + OTMPL_OFF_ALLOC_BYTES as i32);
            a.add_rr(SCR1, SCR2);
        }
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR1, SCR2);
        a.jcc(Cc::A, cold);
        a.mov_mr32(Gpr::Rsp, 0, self.order[0]);
        a.mov_mr32(Gpr::Rsp, 4, self.order[1]);
        a.mov_rm64(SCR0, REGS, offset(0));
        call_vm_stub(a, JitStubId::PackSv, SCR1);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.mov_mr32(Gpr::Rsp, 8, SCR0);
        project::publish(a, self.tid, 3, 0, cold);
        a.dec_m32(Rbp, OFF_TMP_OUT);
    }
}
