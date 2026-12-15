//! @ref LLP 0032.003#2.3 — guard a batch of field updates, then inline a
//! captured callback that can link a new record into the same object.
//! Each batch has its own replay point. A callback miss leaves the caller's
//! previous writes and captured callee visible to dispatch.
use super::*;

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<Region> {
    let [get, read, unset, branch, ..] = code else {
        return None;
    };
    let Op::GetById {
        obj,
        dst: first,
        ic,
        ..
    } = read.op
    else {
        return None;
    };
    let Op::LoadNull(nil) = unset.op else {
        return None;
    };
    let Op::JStrictEq { a: x, b: y, target } = branch.op else {
        return None;
    };
    if get.pc != 0
        || !ordinary_flags(meta)
        || vm.profiler.is_some()
        || target <= branch.pc
        || ![(first, nil), (nil, first)].contains(&(x, y))
        || first == nil
        || [nil, first].contains(&obj)
        || std::env::var_os("IBEX_JIT_NO_LINKED_UPDATE").is_some()
    {
        return None;
    }
    let i = code.binary_search_by_key(&target, |d| d.pc).ok()?;
    let m = vm.modules.get(module as usize)?;
    let bytes = m.view().function_code(meta)?;
    let last = code.last()?;
    if last.pc + last.len != bytes.len() || !ibex_bc::decode::distinct_inline_caches(bytes, code) {
        return None;
    }
    let mut group = forward::ObjectSlot::own(vm, module, id, ic)?;
    let test = OBJ_OFF_SLOTS as i32 + 4 * i32::from(group.slot);
    if !crate::arch::x86_64_update::can_write(vm, group.shape) {
        return None;
    }
    let temps = [Gpr::R8, Gpr::R9, Gpr::R10, Gpr::Rcx];
    let mut writes = Vec::new();
    for d in &code[i..] {
        let Op::PutById {
            obj: r,
            val,
            atom,
            ic,
        } = d.op
        else {
            break;
        };
        if r != obj || [nil, first].contains(&val) {
            break;
        }
        let field = forward::ObjectSlot::own(vm, module, id, ic)?;
        let prop = vm
            .shapes
            .lookup(group.shape, *m.mod_str_atoms.get(atom as usize)?)?;
        if field.shape != group.shape
            || prop.slot != u32::from(field.slot)
            || prop.attrs != ibex_vm::shape::PROP_DEFAULT
        {
            return None;
        }
        group.slot = group.slot.max(field.slot);
        writes.push((
            val,
            *temps.get(writes.len())?,
            OBJ_OFF_SLOTS as i32 + 4 * i32::from(field.slot),
        ));
    }
    if writes.len() < 2 {
        return None;
    }
    let end = i + writes.len();
    let mut b = Baseline::new(vm, module, m.view());
    b.prologue(false, false);
    let mut a = X64Asm::new(&mut b.buf);
    let miss = resume_at(&mut a, b.done, read.pc);
    a.mov_rm64(SCR0, REGS, offset(obj));
    forward::untag_object(&mut a, miss);
    group.guard(&mut a, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
    a.jcc(Cc::Ne, miss);
    let safe = a.buf.new_label();
    a.test32_ri(SCR1, ibex_heap::FLAG_REMEMBERED);
    a.jcc(Cc::Ne, safe);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
    a.mov32_rr(SCR2, SCR0);
    a.sub32_rr(SCR2, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.cmp32_rr(SCR2, SCR1);
    a.jcc(Cc::Ae, miss);
    a.buf.bind(safe);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, test);
    a.cmp32_ri(SCR1, ibex_value::SmallValue::NULL.0 as i32);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR2, SCR0);
    for &(val, temp, _) in &writes {
        a.mov_rm64(SCR0, REGS, offset(val));
        call_vm_stub(&mut a, JitStubId::PackSv, SCR1);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.mov32_rr(temp, SCR0);
    }
    a.mov_ri64(SCR0, VAL_ETAG_NULL);
    for dst in [first, nil] {
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
    for &(_, temp, addr) in &writes {
        a.mov_mr32_sib(R_CAGE, SCR2, 1, addr, temp);
    }
    // The following read and captured callback may hit an early return path.
    // Read the callback from the live cell and check its identity. The
    // callback may share bytecode with a different lexical environment.
    let Callback {
        child,
        regs,
        field,
        out,
        cell,
        callee,
        dst,
    } = callback(vm, module, id, code, end, obj, group.shape)?;
    let next = resume_at(&mut a, b.done, code[end].pc);
    let call = resume_at(&mut a, b.done, code[end + 2].pc);
    a.mov_rm64(SCR0, REGS, offset(obj));
    field.read_value(&mut a, next);
    a.mov_mr64(REGS, offset(out), SCR0);
    let miss_cell = resume_at(&mut a, b.done, code[end + 1].pc);
    read_cell(&mut a, REGS, cell, miss_cell);
    a.mov_mr64(REGS, offset(callee), SCR0);
    guard_closure(&mut a, child, call);
    guard_call_stack(&mut a, call, i32::from(regs));
    linked(&mut a, vm, (module, child), obj, callee, group.shape, call)?;

    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    a.mov_mr64(REGS, offset(dst), SCR0);

    // The callback has already committed. Reload an indexed callee from
    // the live frame and leave the next call and its tick to dispatch.
    let mut resume = code.get(end + 3)?;
    if let Op::GetByIdx { obj, dst, idx } = resume.op
        && std::env::var_os("IBEX_JIT_NO_FIELD_ARGS").is_none()
    {
        let miss = resume_at(&mut a, b.done, resume.pc);
        a.mov_rm64(SCR0, REGS, offset(obj));
        forward::untag_object(&mut a, miss);
        constant_small_value(&mut a, idx, miss);
        uncompress(&mut a, true);
        a.mov_mr64(REGS, offset(dst), SCR0);
        resume = code.get(end + 4)?;
    }
    a.mov_ri32(SCR0, resume.pc as i32);
    Some((read.pc as u32, b.finish(id)?))
}

struct Callback {
    child: u32,
    regs: u16,
    field: forward::ObjectSlot,
    out: u8,
    cell: u8,
    callee: u8,
    dst: u8,
}

fn callback(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    i: usize,
    obj: u8,
    shape: u32,
) -> Option<Callback> {
    let [get, load, call, _, ..] = code.get(i..)? else {
        return None;
    };
    let Op::GetById {
        obj: recv,
        dst: out,
        ic,
        ..
    } = get.op
    else {
        return None;
    };
    let Op::LoadCell { dst: callee, cell } = load.op else {
        return None;
    };
    let Op::Call1 { dst, callee: f, a0 } = call.op else {
        return None;
    };
    let field = forward::ObjectSlot::own(vm, module, id, ic)?;
    if recv != obj
        || out == obj
        || callee == obj
        || obj != a0
        || callee != f
        || field.shape != shape
    {
        return None;
    }
    let Op::GetUpvals {
        dst: base,
        start,
        count,
    } = code.first()?.op
    else {
        return None;
    };
    let off = cell.checked_sub(base)?;
    if off >= count {
        return None;
    }
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    let v = forward::sample_upval(vm, module, fp.closure, start.checked_add(off)?)?;
    let fun = forward::sample_cell(vm, vm.unpack_small_value(v))?;
    let child = forward::closure(vm, module, fun)?.header.extra;
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let meta = view.function_meta(child)?;
    let exec = m.funcs.get(child as usize)?;
    if meta.flags != 0
        || meta.num_params != 1
        || meta.exc_count != 0
        || meta.code_len > 256
        || exec.code.is_null()
        || exec.aot_fn.is_some()
    {
        return None;
    }
    Some(Callback {
        child,
        regs: meta.num_regs,
        field,
        out,
        cell,
        callee,
        dst,
    })
}

// Prove both return paths and all live inputs of the small leaf. In
// particular its capture, receiver, comparison and initializer registers
// must survive until their last use. Reject noncanonical forms.
fn linked(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    (module, id): (u32, u32),
    obj: u8,
    callee: u8,
    shape: u32,
    miss: Label,
) -> Option<()> {
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(id)?;
    let bytes = v.function_code(&meta)?;
    let body = ibex_bc::decode::decode_all(bytes).ok()?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, &body) {
        return None;
    }
    let [
        get,
        child,
        ty,
        nil,
        eq,
        tag,
        capture @ ..,
        cmp,
        jump,
        prev,
        next,
        alloc,
        first,
        second,
        put,
        ret,
    ] = &body[..]
    else {
        return None;
    };
    let Op::GetUpval { dst: up, idx } = get.op else {
        return None;
    };
    let Op::GetById {
        obj: 0,
        ic,
        dst: node,
        ..
    } = child.op
    else {
        return None;
    };
    let load = forward::ObjectSlot::own(vm, module, id, ic)?;
    let Op::LoadNull(null) = nil.op else {
        return None;
    };
    let Op::GetById {
        obj: r,
        dst: key,
        atom: key_atom,
        ..
    } = tag.op
    else {
        return None;
    };
    // @ref LLP 0001#3.5 — a copied binding can supply the comparison
    // directly. An indexed marker still needs its live array lookup.
    let (right, index) = match capture {
        [] => (up, None),
        [cap] => {
            let Op::GetByIdx { obj, dst, idx } = cap.op else {
                return None;
            };
            if obj != up {
                return None;
            }
            (dst, Some(idx))
        }
        _ => return None,
    };
    let Op::GetById {
        obj: 0, ic, dst: x, ..
    } = prev.op
    else {
        return None;
    };
    let mut previous = forward::ObjectSlot::own(vm, module, id, ic)?;
    let Op::GetById {
        obj: t,
        ic,
        dst: y,
        atom: data_atom,
    } = next.op
    else {
        return None;
    };
    // The marker may also be read on unrelated objects. Predict the shape
    // using the payload read, then resolve both named properties on it.
    let (marker, mut value) = m
        .ics_storage
        .get(id as usize)?
        .get(ic as usize)?
        .entries
        .iter()
        .find_map(|e| {
            let shape = e.shape_id;
            if shape == 0 || !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) {
                return None;
            }
            let data = |atom: u16| {
                let p = vm
                    .shapes
                    .lookup(shape, *m.mod_str_atoms.get(atom as usize)?)?;
                if p.attrs != ibex_vm::shape::PROP_DEFAULT {
                    return None;
                }
                Some(forward::ObjectSlot {
                    shape,
                    slot: u16::try_from(p.slot).ok().filter(|s| *s < 512)?,
                })
            };
            Some((data(key_atom)?, data(data_atom)?))
        })?;
    let Op::NewObjectWithBuffer { dst, tid } = alloc.op else {
        return None;
    };
    let Op::PutById {
        obj: 0,
        val,
        atom,
        ic,
    } = put.op
    else {
        return None;
    };
    let store = forward::ObjectSlot::own(vm, module, id, ic)?;
    let prop = vm
        .shapes
        .lookup(shape, *m.mod_str_atoms.get(atom as usize)?)?;
    if [up, node, null, key, right, x, y, dst].contains(&0)
        || up == node
        || [node, up].contains(&null)
        || [node, up].contains(&key)
        || [key, node].contains(&right)
        || x == node
        || x == y
        || [x, y].contains(&dst)
        || !matches!(ty.op,Op::JTypeOf{src,tag,target} if src==node && target==ret.pc && tag==(ibex_bc::spec::TYPEOF_TAG_NEGATE|ibex_bc::spec::TYPEOF_TAG_OBJECT))
        || !matches!(eq.op,Op::JStrictEq{a,b,target} if a==node && b==null && target==ret.pc)
        || r != node
        || t != node
        || val != dst
        || !matches!(cmp.op,Op::JStrictEq{a,b,target} if a==key && b==right && target==prev.pc)
        || !(jump.op == Op::RetUndef || matches!(jump.op,Op::Jmp{target} if target==ret.pc))
        || first.op
            != (Op::PutOwnBySlot {
                obj: dst,
                slot: 0,
                val: x,
            })
        || second.op
            != (Op::PutOwnBySlot {
                obj: dst,
                slot: 1,
                val: y,
            })
        || ret.op != Op::RetUndef
        || v.obj_template(tid)?.len() != 2
        || load.shape != shape
        || previous.shape != shape
        || store.shape != shape
        || value.shape != marker.shape
        || prop.slot != u32::from(store.slot)
        || prop.attrs != ibex_vm::shape::PROP_DEFAULT
    {
        return None;
    }
    let off = |field: forward::ObjectSlot| OBJ_OFF_SLOTS as i32 + 4 * i32::from(field.slot);
    let old = off(previous);
    let data = off(value);
    previous.slot = load.slot.max(previous.slot).max(store.slot);
    value.slot = value.slot.max(marker.slot);
    // The caller already proved this object writable and either young or
    // remembered. No intervening guest operation or collection can change it.
    let done = a.buf.new_label();
    a.mov_rm32(SCR0, REGS, offset(obj));
    previous.guard(a, miss);
    a.mov32_rr(Gpr::R8, SCR0);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, off(load));
    a.cmp32_ri(SCR0, ibex_value::SmallValue::NULL.0 as i32);
    a.jcc(Cc::E, done);
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
    a.jcc(Cc::E, done);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, miss);
    value.guard(a, miss);
    a.mov32_rr(Gpr::R9, SCR0);
    // Symbols and host capabilities have canonical packed identities.
    // Other comparisons must use ordinary strict equality in dispatch.
    a.mov_rm32_sib(Gpr::R10, R_CAGE, SCR0, 1, off(marker));
    a.mov32_rr(SCR1, Gpr::R10);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_SYM_OR_CAP as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, REGS, offset(callee));
    a.movzx_rm16_sib(SCR1, R_CAGE, SCR0, 1, 2);
    a.cmp32_ri(SCR1, i32::from(idx));
    a.jcc(Cc::Be, miss);
    a.mov_rm32_sib(
        SCR0,
        R_CAGE,
        SCR0,
        1,
        CL_OFF_UPVALS as i32 + 4 * i32::from(idx),
    );
    if let Some(index) = index {
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        constant_small_value(a, index, miss);
    }
    a.cmp32_rr(SCR0, Gpr::R10);
    a.jcc(Cc::Ne, done);
    // @ref LLP 0032.003#2.2 — a mutable number box belongs to one slot.
    // The ordinary call can create a separate box for each copied number.
    for (base, slot) in [(Gpr::R8, old), (Gpr::R9, data)] {
        a.mov_rm32_sib(SCR1, R_CAGE, base, 1, slot);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
        a.jcc(Cc::E, miss);
    }
    a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR1, 1);
    a.jcc(Cc::Be, miss);
    // The existing template allocator preserves R8 and R9. Check inline
    // capacity separately. Once the bump succeeds, no further exit is taken.
    a.mov_rm64(SCR2, R_VM, VM_OFF_OBJ_TMPLS as i32);
    a.movzx_rm16(
        SCR1,
        SCR2,
        i32::from(tid) * SIZE_OBJ_TMPL as i32 + OTMPL_OFF_INLINE_CAP as i32,
    );
    a.cmp32_ri(SCR1, 2);
    a.jcc(Cc::B, miss);
    crate::arch::x86_64_mem::allocate_record_template(a, tid, miss, false);
    a.mov32_rr(SCR0, SCR0);
    a.mov_rm32_sib(SCR1, R_CAGE, Gpr::R8, 1, old);
    a.mov_mr32_sib(R_CAGE, SCR0, 1, OBJ_OFF_SLOTS as i32, SCR1);
    a.mov_rm32_sib(SCR1, R_CAGE, Gpr::R9, 1, data);
    a.mov_mr32_sib(R_CAGE, SCR0, 1, OBJ_OFF_SLOTS as i32 + 4, SCR1);
    a.mov_mr32_sib(R_CAGE, Gpr::R8, 1, off(store), SCR0);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    let finish = a.buf.new_label();
    a.jmp(finish);
    a.buf.bind(done);
    charge_backedge(a, miss);
    a.buf.bind(finish);
    Some(())
}

#[test]
fn linked_updates_recheck_captures_receivers_and_budget() {
    let source = r#"
        function make(list, call) {
            function inspect(o) {
                const value = o.value;
                if (typeof value === "object" && value !== null) {
                    if (value.tag !== list[0]) return;
                    o.before = {prev:o.before,label:value.name};
                }
            }
            function set(o, value, index) {
                if (o.stop !== null) throw o.stop;
                o.value = value;
                o.index = index;
                const before = o.before;
                inspect(o);
                return call(o,before,list[0]);
            }
            return [set, (x)=>{inspect=x},inspect];
        }
        const sym=Symbol("s"), tags=[sym];
        const methods=make(tags, (o,before,v)=>[o.value,o.index,o.before===before,o.before.label,v===sym]);
        const set=methods[0];
        const task={stop:null,value:'first',index:0,before:{label:0}};
        let node={tag:sym,name:"hi"};
        for(let i=0;i<15;i++)print(set(task,node,i));
        print(set(task,null,31),set(task,"x",32),set(task,true,33));
        let hits=0;
        tags[0]=Symbol("q");
        print(set(task,node,34));
        tags[0]=sym;
        node.name=-0; print(set(task,node,35),Object.is(-0,task.before.label));
        node.name=2.25;
        const saved=task.before;
        task.before=4.75;
        print(set(task,node,35),task.before.prev,Object.is(-0,saved.label));
        node.name=3.5;
        print(task.before.label,task.before.prev);
        Object.defineProperty(node,"name",{get(){hits++;return 67;}});
        print(set(task,node,36),hits);
        const other=make([Symbol("other")],null);
        methods[1](other[2]);
        print(set(task,{tag:sym,name:"different"},37));
        methods[1]((o)=>{ hits++; o.index=-1; });
        print(set(task,"ok",81),hits);
        task.stop = 32;
        // Eight entry misses retire the region, including under GC stress.
        for(let i=0; i<10; ++i) {
            try { set(task,node,12); } catch (e) { print(e); }
        }
    "#;
    super::super::tests::compare(source, true);
    let direct = source
        .replace("list[0]", "list")
        .replace("make(tags,", "make(sym,")
        .replace(r#"[Symbol("other")]"#, r#"Symbol("other")"#);
    super::super::tests::compare(&direct, true);
}
