//! @ref LLP 0032.002#2.1 — emit a constructor's noncollecting parent prefix.
//! Only the verified register schedule, shapes, function indices and offsets
//! within VmState are embedded. Live closure offsets stay in weak rows.
mod append;
mod paid;
mod run;

#[cfg(test)]
thread_local! {
    pub(in crate::arch) static WRAPPER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// @ref LLP 0032.002#2.1 — two nursery offsets below the parent proofs.
// The mixed-header bit guards both. Neither offset is a root.
pub(super) fn append_facts() -> bool {
    std::env::var_os("IBEX_JIT_NO_APPEND_FACTS").is_none()
}
pub(super) const RECENT: i32 = -40;

use super::x86_64_enc::{Cc, Gpr::*, X64Asm, Xmm};
use super::{CodeBuf, Label};
use crate::{abi::*, driver_jit::JitEngine};
use ibex_bc::decode::{DecodedOp as Op, decode_all};
use ibex_heap::ClosureCell;
use ibex_vm::{
    abi::{
        CallFrame, FuncExecMeta, PIC_ADD_INLINE, PIC_OWN_INLINE, PIC_OWN_OVERFLOW, ParentLink,
        ParentMethods, PicEntry, VmState,
    },
    vm::Vm,
};
use std::mem::{offset_of, size_of};

// One load covers each pair of u32s. Frame stores also clear call_len,
// matching the native Function.call entry.
const _: () = {
    assert!(offset_of!(ParentLink, generation) == 0 && offset_of!(ParentMethods, generation) == 0);
    assert!(offset_of!(ParentLink, epoch) == 4 && offset_of!(ParentMethods, epoch) == 4);
    assert!(offset_of!(ParentLink, module) == 8 && offset_of!(ParentMethods, module) == 8);
    assert!(offset_of!(ParentLink, caller) == 12 && offset_of!(ParentMethods, caller) == 12);
    assert!(offset_of!(CallFrame, num_regs) == offset_of!(CallFrame, fn_id) + 4);
    assert!(offset_of!(CallFrame, dst_reg) == offset_of!(CallFrame, fn_id) + 6);
    assert!(offset_of!(CallFrame, call_len) == offset_of!(CallFrame, fn_id) + 7);
    assert!(offset_of!(CallFrame, mod_id) == offset_of!(CallFrame, argc) + 4);
    assert!(size_of::<PicEntry>() == 16 && size_of::<ibex_vm::abi::Pic4>() == 64);
};

// Called from the VM thread with the prepared parent live. Publishing an
// auxiliary slab cannot enter a guest, allocate a guest value or collect.
pub(crate) unsafe extern "C" fn train(
    state: *mut VmState,
    caller: u32,
    input: u32,
    head: u64,
    next: u32,
) {
    // SAFETY: dispatch owns the VM and passes its current state. Only the
    // immutable module metadata and the associated compiler are accessed.
    let vm = unsafe { &mut *((*state).vm_ptr.cast::<Vm>()) };
    let Some(bytes) = emit(vm, caller, input, head, next) else {
        return;
    };
    let Some(engine) = vm
        .jit_engine_state
        .as_mut()
        .and_then(|e| e.downcast_mut::<JitEngine>())
    else {
        return;
    };
    if let Some(entry) = engine.publish_with_heap(&mut vm.heap, &bytes) {
        vm.state.parent_entries[index(caller)] = entry as *const core::ffi::c_void;
    }
}

fn index(id: u32) -> usize {
    (id.wrapping_mul(0x9e3779b1) >> 28) as usize
}
fn link(id: u32) -> i32 {
    (offset_of!(VmState, parent_links) + index(id) * size_of::<ParentLink>()) as i32
}
fn reg(r: u8) -> i32 {
    i32::from(r) * 8
}
fn slot(n: u8) -> i32 {
    OBJ_OFF_SLOTS as i32 + i32::from(n) * 4
}

// @ref LLP 0032.002#2.1 — only the generated parent has Xmm2 live
// through the decision, setter and update. Clobbers R11, the SSA SCR1.
pub(super) fn if_paid(x: &mut X64Asm<'_>, target: Label) {
    x.movq_gpr_xmm(R11, Xmm::Xmm2);
    x.test32_rr(R11, R11);
    x.jcc(Cc::Ne, target);
}

pub(super) fn reuse_path() -> bool {
    std::env::var_os("IBEX_JIT_NO_PARENT_PATH").is_none()
}

// A paid row checked the whole global backing, including capacity
// through this slot. Reload its current value through the weak link.
fn reload_global(
    x: &mut X64Asm<'_>,
    caller: u32,
    kind: u32,
    index: u16,
    dst: super::x86_64_enc::Gpr,
) {
    let (at, off) = if kind == PIC_OWN_INLINE {
        (VM_OFF_GLOBAL_OBJ as i32, OBJ_OFF_SLOTS)
    } else {
        (
            link(caller) + offset_of!(ParentLink, storage) as i32,
            SVA_OFF_DATA,
        )
    };
    x.mov_rm32(Rax, Rdi, at);
    x.mov_rm32_sib(dst, Rdx, Rax, 1, off as i32 + 4 * i32::from(index));
}

// SysV Rdi and Rsi are the VM and existing constructor frame. Rdx carries
// the earlier success bit, then holds the cage until commit. Xmm2 keeps
// that bit through the entire update. The prefix uses only Xmm0 and Xmm1.
// Keep the two register bases in R8/R9 and the
// receiver in R10 after admission. Nothing crosses a safepoint here.
fn emit(vm: &Vm, caller: u32, input: u32, forward: u64, target: u32) -> Option<Vec<u8>> {
    let v = &vm.state;
    let module = v.cur_module_id;
    let m = vm.modules.get(module as usize)?;
    if v.funcs.cast_const() != m.funcs.as_ptr()
        || v.num_funcs as usize != m.funcs.len()
        || v.use_parent_links == 0
    {
        return None;
    }
    let lookup = |id: u32| {
        let w = v.parent_links[index(id)];
        (w.caller == id
            && w.module == module
            && w.generation == v.forward_proof_generation
            && w.epoch == v.proto_epoch
            && w.global == v.global_obj.offset())
        .then_some(w)
    };
    let outer = lookup(caller)?;
    let inner = lookup(outer.id)?;
    let row = (input.wrapping_mul(0x9e3779b1) >> 29) as usize;
    let p = v.parent_methods[row];
    let methods = (offset_of!(VmState, parent_methods) + row * size_of::<ParentMethods>()) as i32;
    if p.caller != outer.id
        || p.module != module
        || p.generation != v.forward_proof_generation
        || p.epoch != v.proto_epoch
        || p.input_shape != input
        || p.call_pc == 0
    {
        return None;
    }
    let meta = |id: u32| m.funcs.get(id as usize);
    let ctor = meta(caller)?;
    let f = meta(outer.id)?;
    let direct = meta(inner.id)?;
    let a = meta(p.first_id)?;
    let b = meta(p.second_id)?;
    // These tags come from the positional constructor, superclass and
    // one-field leaf recognizers in modules_rt/initializer.rs.
    if ctor.pad0 != 12
        || !(2..=8).contains(&ctor.num_params)
        || ctor.num_regs < ctor.num_params
        || caller as usize > (i32::MAX as usize - FM_OFF_AOT_FN) / SIZE_FUNC_EXEC_META
        || f.pad0 != 9
        || direct.pad0 != 3
        || direct.num_params != 1
        || f.pad1 & (1 << 18) == 0
        || a.flags != 0
        || b.flags != 0
        || [ctor, f, direct, a, b]
            .iter()
            .any(|g| g.code.is_null() || g.aot_fn.is_some() || g.num_regs > 128)
    {
        return None;
    }
    let code = |id: u32| decode_all(m.view().function_code(m.func_metas.get(id as usize)?)?).ok();
    let setup = code(caller)?;
    let [prefix @ .., call, ret] = setup.as_slice() else {
        return None;
    };
    let Op::Call { dst, base, argc } = call.op else {
        return None;
    };
    let n = argc.checked_sub(1)?;
    if u16::from(n) != f.num_params || f.num_regs < f.num_params {
        return None;
    }
    let (head, moves) = prefix.split_at(prefix.len().checked_sub(n as usize)?);
    let [fields @ .., global, _, _, _] = head else {
        return None;
    };
    let Op::GetGlobalById { dst: owner, .. } = global.op else {
        return None;
    };
    let args = moves
        .iter()
        .map(|ins| match ins.op {
            Op::Mov { src, .. } if src < ctor.num_params as u8 => Some(src),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let parent = code(outer.id)?;
    let Op::CallThis2 {
        dst: result,
        callee,
        this_r,
        a0,
        a1,
    } = parent.get(4)?.op
    else {
        return None;
    };
    let count = (f.pad1 >> 8) as u8 as usize;
    if !(1..=2).contains(&count)
        || p.slots[..=count].iter().any(|s| *s >= 12)
        || p.sources[..count]
            .iter()
            .any(|r| *r >= n || [result, callee, this_r, a0].contains(r))
    {
        return None;
    }
    let direct_arg = *args.get(a1 as usize)?;
    let pics = |id: u32| m.ics_storage.get(id as usize);
    let kind = PicEntry::pack_kind_epoch(PIC_ADD_INLINE, v.proto_epoch);
    let add = pics(inner.id)?
        .first()?
        .entries
        .iter()
        .find(|e| e.aux_u32 == input && e.kind_epoch == kind && e.slot < 12)?;
    let mut start = add.shape_id;
    let mut inserts = Vec::new();
    let mut outer_regs = None;
    let mut source = None;
    // Identical data locations under the guarded shapes yield the same
    // value. Only a fresh receiver changes before the second read.
    let read = |id: u32, start: usize| {
        let e = pics(id)?.get(start)?.entries[0];
        let h = pics(id)?.get(start + 1)?.entries[0];
        if !matches!(e.kind_epoch & 255, PIC_OWN_INLINE | PIC_OWN_OVERFLOW)
            || h.kind_epoch & 255 != PIC_OWN_INLINE
            || h.slot > 255
            || e.shape_id != outer.global_shape
        {
            return None;
        }
        Some(Member {
            kind: e.kind_epoch & 255,
            index: e.slot,
            cap: e.aux_u32,
            shape: h.shape_id,
            field: h.slot,
        })
    };
    if !fields.is_empty() {
        let [load, global, member, _, rest @ ..] = fields else {
            return None;
        };
        let Op::LoadThis(object) = load.op else {
            return None;
        };
        let Op::GetGlobalById { dst: g, .. } = global.op else {
            return None;
        };
        let Op::GetById { dst: field, .. } = member.op else {
            return None;
        };
        outer_regs = Some((object, g, field));
        source = Some(read(caller, 0)?);
        let ic = pics(caller)?;
        start = ic.get(2)?.entries[0].shape_id;
        let mut shape = start;
        for i in 0..=rest.len() {
            let e = ic.get(i + 2)?.entries[0];
            if e.shape_id != shape || e.slot as usize != i || e.kind_epoch != kind {
                return None;
            }
            shape = e.aux_u32;
            if i > 0 {
                let Op::PutById { val, .. } = rest[i - 1].op else {
                    return None;
                };
                inserts.push(val);
            }
        }
        if shape != add.shape_id {
            return None;
        }
    }
    let member = f.pad1 & (1 << 19) != 0;
    if member {
        let pair = read(outer.id, 3 + count)?;
        if source.is_some_and(|earlier| earlier != pair) {
            return None;
        }
        source = Some(pair);
    }
    let mut buf = CodeBuf::new();
    let miss = buf.new_label();
    let mut x = X64Asm::new(&mut buf);
    // @ref LLP 0032.002#2.1 — borrow the caller's stack argument
    // slice through the private prefix only when all reads stay in it
    // and no temporary can overwrite an argument.
    let delay = paid::delayed()
        && std::env::var_os("IBEX_JIT_NO_PAID_ENTRY").is_none()
        && outer_regs
            .is_none_or(|(a, b, c)| [a, b, c].iter().all(|&r| u16::from(r) >= ctor.num_params))
        && inserts.iter().all(|&r| u16::from(r) < ctor.num_params);
    let start_parent = i32::from(ctor.num_regs) * 8;
    let span = i32::from(f.num_regs)
        + i32::from(direct.num_regs).max(i32::from(a.num_regs) + i32::from(b.num_regs));
    // @ref LLP 0032.002#2.1 — only the private entry with borrowed
    // arguments establishes the receiver and parent window itself.
    let fresh =
        (delay && std::env::var_os("IBEX_JIT_NO_FRESH_PARENT").is_none()).then(|| paid::Fresh {
            start,
            span,
            ready: x.buf.new_label(),
        });
    paid::prefix(&mut x, caller, module, ctor, delay, fresh);
    x.movq_xmm_gpr(Xmm::Xmm2, Rdx);
    x.cmp32_mi(Rsi, offset_of!(CallFrame, fn_id) as i32, caller as i32);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi(Rdi, VM_OFF_CUR_MODULE_ID as i32, module as i32);
    x.jcc(Cc::Ne, miss);

    if let Some(fresh) = fresh {
        x.buf.bind(fresh.ready);
    }
    let prepared = x.buf.new_label();
    let repeated = x.buf.new_label();
    x.cmp32_mi(Rdi, VM_OFF_NUM_FUNCS as i32, v.num_funcs as i32);
    x.jcc(Cc::Ne, miss);
    x.mov_rm64(Rdx, Rdi, VM_OFF_CAGE_BASE as i32);
    x.mov_rm32(
        R11,
        Rdi,
        offset_of!(VmState, forward_proof_generation) as i32,
    );
    x.mov_rm32(Rax, Rdi, VM_OFF_PROTO_EPOCH as i32);
    x.shl_imm(Rax, 32);
    x.or_rr(R11, Rax);
    for (at, id) in [
        (link(caller), caller),
        (link(outer.id), outer.id),
        (methods, outer.id),
    ] {
        x.cmp_rm64(R11, Rdi, at);
        x.jcc(Cc::Ne, miss);
        x.mov_ri64(Rax, u64::from(module) | (u64::from(id) << 32));
        x.cmp_rm64(Rax, Rdi, at + 8);
        x.jcc(Cc::Ne, miss);
    }
    // A row collision must match the installed caller and both live
    // links above. Only a fully paid visit can set a bit. The mask
    // cannot cross publication, a guest operation or collection.
    x.movq_gpr_xmm(Rax, Xmm::Xmm2);
    x.test32_rr(Rax, Rax);
    if fresh.is_some() {
        // The shared checks touch only Rax, Rdx and R11. A private
        // entry still holds its arguments, parent base and receiver
        // in R8, R9 and R10. A paid C entry must recover all three.
        x.jcc(Cc::L, prepared);
    }
    x.jcc(Cc::Ne, repeated);
    check_link(&mut x, miss, outer);
    check_link(&mut x, miss, inner);
    check_pair(&mut x, miss, methods, p);
    let ids = [outer.id, inner.id, p.first_id, p.second_id];
    check_entries(&mut x, miss, ids)?;
    let outer_fields = if outer_regs.is_some() {
        pics(caller)?.get(2..3 + inserts.len())?
    } else {
        &[]
    };
    check_transitions(&mut x, miss, caller, inner, add, outer_fields)?;
    x.buf.bind(repeated);
    x.mov_rm64(R8, Rsi, offset_of!(CallFrame, regs) as i32);
    x.lea(R9, R8, start_parent);
    x.lea(Rax, R9, span * 8);
    x.cmp_rm64(Rax, Rdi, VM_OFF_REG_STACK_END as i32);
    x.jcc(Cc::A, miss);
    x.mov_rm32(R10, Rsi, offset_of!(CallFrame, this_val) as i32);
    x.lea_sib(R10, Rdx, R10, 1, 0);
    x.mov_ri64(
        Rax,
        u64::from(CELL_OBJECT) | (12 << 16) | (u64::from(start) << 32),
    );
    x.cmp_rm64(Rax, R10, 0);
    x.jcc(Cc::Ne, miss);
    if delay && fresh.is_none() {
        let have = x.buf.new_label();
        x.movq_gpr_xmm(Rax, Xmm::Xmm2);
        x.test32_rr(Rax, Rax);
        x.jcc(Cc::Ge, have);
        x.lea(R8, Rsp, 8);
        x.buf.bind(have);
    }
    x.buf.bind(prepared);
    let mut needed = vec![direct_arg];
    needed.extend(inserts.iter().copied());
    needed.extend(p.sources[..count].iter().map(|r| args[*r as usize]));
    needed.sort_unstable();
    needed.dedup();
    for r in needed {
        x.movzx_rm16(Rax, R8, reg(r) + 6);
        x.cmp32_ri(Rax, (VAL_PTAG_OBJECT >> 48) as i32);
        x.jcc(Cc::Ne, miss);
    }
    if let Some(source) = source {
        check_member(&mut x, miss, source, caller)?;
    }
    // All prefix guards precede this point. Publish fields in bytecode order.
    // The visit needs only the register base, count and return coordinates.
    x.mov_ri64(Rdx, VAL_PTAG_OBJECT);
    if source.is_some() {
        x.or_rr(Rcx, Rdx);
    }
    if let Some((object, global, field)) = outer_regs {
        let frame = if delay {
            x.mov_rm64(Rdx, Rsi, FP_OFF_REGS as i32);
            Rdx
        } else {
            R8
        };
        x.mov_rm64(Rax, Rsi, offset_of!(CallFrame, this_val) as i32);
        x.mov_mr64(frame, reg(object), Rax);
        x.mov_mr64(frame, reg(global), Rcx);
        x.movsd_mr(frame, reg(field), Xmm::Xmm0);
        x.mov_mr32(R10, slot(0), R11);
        for (i, r) in inserts.iter().enumerate() {
            x.mov_rm32(Rax, R8, reg(*r));
            x.mov_mr32(R10, slot(i as u8 + 1), Rax);
        }
    }
    let next = size_of::<CallFrame>() as i32;
    let off = i32::try_from(caller as usize * size_of::<FuncExecMeta>()).ok()?;
    x.mov_rm64(Rax, Rdi, VM_OFF_FUNCS as i32);
    x.mov_rm64(Rax, Rax, off + FM_OFF_CODE as i32);
    x.add_ri32(Rax, i32::try_from(ret.pc).ok()?);
    x.mov_mr64(Rsi, next + offset_of!(CallFrame, saved_ip) as i32, Rax);
    x.mov_mr64(Rsi, next + offset_of!(CallFrame, regs) as i32, R9);
    x.mov_ri64(
        Rax,
        u64::from(outer.id) | (u64::from(f.num_regs) << 32) | (u64::from(dst) << 48),
    );
    x.mov_mr64(Rsi, next + offset_of!(CallFrame, fn_id) as i32, Rax);
    let ics = off.checked_add(FM_OFF_ICS as i32)?;
    let lazy = std::env::var_os("IBEX_JIT_NO_PAID_ENTRY").is_none();
    // The original arguments and parent links stay live until guest entry.
    let fill = |x: &mut X64Asm<'_>| {
        load_reference(x, caller, offset_of!(ParentLink, owner));
        x.mov_mr64(R8, reg(owner), Rax);
        load_reference(x, caller, offset_of!(ParentLink, base));
        x.mov_mr64(R8, reg(base) + 8, Rax);
        x.mov_mr64(Rsi, next + offset_of!(CallFrame, closure) as i32, Rax);
        load_reference(x, caller, offset_of!(ParentLink, native));
        x.mov_mr64(R8, reg(base), Rax);
        x.mov_rm64(Rax, Rsi, offset_of!(CallFrame, this_val) as i32);
        x.mov_mr64(R8, reg(base) + 16, Rax);
        x.mov_mr64(Rsi, next + offset_of!(CallFrame, this_val) as i32, Rax);
        for (i, r) in args.iter().enumerate() {
            x.mov_rm64(Rax, R8, reg(*r));
            x.mov_mr64(R8, reg(base) + 24 + i as i32 * 8, Rax);
            x.mov_mr64(R9, i as i32 * 8, Rax);
        }
        x.mov_mr64(Rsi, next + offset_of!(CallFrame, saved_regs) as i32, R8);
        x.mov_rm64(Rax, Rdi, VM_OFF_FUNCS as i32);
        x.mov_rm64(Rax, Rax, ics);
        x.mov_mr64(Rsi, next + offset_of!(CallFrame, saved_ics) as i32, Rax);
        x.mov_ri64(Rax, u64::from(n) | (u64::from(module) << 32));
        x.mov_mr64(Rsi, next + offset_of!(CallFrame, argc) as i32, Rax);
        x.mov_ri64(Rax, VAL_ETAG_UNDEFINED);
        for r in i32::from(n)..i32::from(f.num_regs) {
            if ![a0, callee, this_r, result].contains(&(r as u8)) {
                x.mov_mr64(R9, r * 8, Rax);
            }
        }
        x.mov_rm64(Rax, Rsi, offset_of!(CallFrame, this_val) as i32);
        x.mov_mr64(R9, reg(a0), Rax);
        load_reference(x, outer.id, offset_of!(ParentLink, base));
        x.mov_mr64(R9, reg(this_r), Rax);
        load_reference(x, outer.id, offset_of!(ParentLink, native));
        x.mov_mr64(R9, reg(callee), Rax);
        x.mov_ri64(Rax, VAL_ETAG_UNDEFINED);
        x.mov_mr64(R9, reg(result), Rax);
    };
    if !lazy {
        fill(&mut x);
    }
    x.mov_rm32(Rax, R8, reg(direct_arg));
    x.mov_mr32(R10, slot(add.slot as u8), Rax);
    for i in 0..count {
        x.mov_rm32(Rax, R8, reg(args[p.sources[i] as usize]));
        x.mov_mr32(R10, slot(p.slots[i]), Rax);
    }
    if member {
        x.mov_mr64(R9, reg(p.owner), Rcx);
        x.movsd_mr(R9, reg(p.value), Xmm::Xmm0);
    } else {
        x.mov_ri32(R11, ibex_value::SmallValue::FALSE.0 as i32);
        x.mov_ri64(Rax, VAL_ETAG_FALSE);
        x.mov_mr64(R9, reg(p.value), Rax);
    }
    x.mov_mr32(R10, slot(p.slots[count]), R11);
    x.mov_ri32(Rax, p.shape as i32);
    x.mov_mr32(R10, 4, Rax);
    #[cfg(test)]
    {
        // A published entry can still miss on every attempt. Mark an
        // actual completed prefix in its already saturated warmup byte.
        // Preserve the stronger marker after a completed append.
        let prior = x.buf.new_label();
        let marker = offset_of!(VmState, parent_warm) as i32;
        x.mov_ri32(Rax, index(caller) as i32);
        x.cmp8_mi_sib(Rdi, Rax, marker, 251);
        x.jcc(Cc::E, prior);
        x.cmp8_mi_sib(Rdi, Rax, marker, 252);
        x.jcc(Cc::E, prior);
        x.cmp8_mi_sib(Rdi, Rax, marker, 254);
        x.jcc(Cc::E, prior);
        x.mov_ri32(Rdx, 255);
        x.mov_mr8_sib(Rdi, Rax, 1, marker, Rdx);
        x.buf.bind(prior);
    }
    if p.lens >> 16 != 0
        && ctor.flags == 0
        && matches!(ret.op, Op::RetUndef)
        && let Some(first) = code(p.first_id)
    {
        let train = append::Training {
            methods,
            forward,
            target,
            #[cfg(test)]
            caller,
        };
        append::emit(&mut x, vm, p, &parent, &first, train);
    }
    if lazy {
        // Only a completed visit can discard both forwarding frames.
        // On every other exit finish them without repeating an insertion.
        // Preserve the last member writes across overlapping temporaries.
        let paid = x.buf.new_label();
        x.lea(Rax, Rsi, next);
        x.cmp_rm64(Rax, Rdi, VM_OFF_FP as i32);
        x.jcc(Cc::E, paid);
        if delay {
            let have = x.buf.new_label();
            x.movq_gpr_xmm(Rax, Xmm::Xmm2);
            x.test32_rr(Rax, Rax);
            x.jcc(Cc::Ge, have);
            paid::materialize(&mut x, ctor, outer_regs);
            x.buf.bind(have);
        }
        x.mov_rm64(R8, Rsi, FP_OFF_REGS as i32);
        x.lea(R9, R8, start_parent);
        if member {
            x.mov_rm64(Rcx, R9, reg(p.owner));
        }
        x.movsd_rm(Xmm::Xmm0, R9, reg(p.value));
        x.mov_ri64(Rdx, VAL_PTAG_OBJECT);
        fill(&mut x);
        if member {
            x.mov_mr64(R9, reg(p.owner), Rcx);
        }
        x.movsd_mr(R9, reg(p.value), Xmm::Xmm0);
        x.buf.bind(paid);
    }
    x.lea(Rax, Rdi, methods);
    x.ret();
    x.buf.bind(miss);
    if delay {
        let have = x.buf.new_label();
        x.movq_gpr_xmm(Rax, Xmm::Xmm2);
        x.test32_rr(Rax, Rax);
        x.jcc(Cc::Ge, have);
        paid::materialize(&mut x, ctor, None);
        x.buf.bind(have);
    }
    x.xor32_rr(Rax, Rax);
    x.ret();
    buf.finish().ok().map(|(bytes, _)| bytes)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Member {
    kind: u32,
    index: u32,
    cap: u32,
    shape: u32,
    field: u32,
}

// Return the owner in Rcx, the packed integer in R11 and its expanded
// value in Xmm0. All three are consumed only on the straight-line hit.
fn check_member(x: &mut X64Asm<'_>, miss: Label, source: Member, caller: u32) -> Option<()> {
    let Member {
        kind,
        index,
        cap,
        shape,
        field,
    } = source;
    // A previous success verified the owner and capacity. The global
    // slot is outside the write set. Read the actual integer afresh.
    let loaded = x.buf.new_label();
    if reuse_path()
        && let Ok(index) = u16::try_from(index)
    {
        let first = x.buf.new_label();
        x.movq_gpr_xmm(Rax, Xmm::Xmm2);
        x.test32_rr(Rax, Rax);
        x.jcc(Cc::E, first);
        reload_global(x, caller, kind, index, Rcx);
        x.mov_rm32_sib(R11, Rdx, Rcx, 1, slot(field as u8));
        x.jmp(loaded);
        x.buf.bind(first);
    }
    // The global layout was checked by both links. Re-read the live
    // member through that same backing and reject receiver aliases.
    x.mov_rm32(Rax, Rdi, VM_OFF_GLOBAL_OBJ as i32);
    x.lea_sib(Rax, Rdx, Rax, 1, 0);
    x.cmp_rr(Rax, R10);
    x.jcc(Cc::E, miss);
    x.movzx_rm16(Rcx, Rax, 2);
    let displacement = if kind == PIC_OWN_INLINE {
        x.cmp32_ri(Rcx, index as i32);
        x.jcc(Cc::Be, miss);
        OBJ_OFF_SLOTS
    } else {
        x.cmp32_ri(Rcx, cap as i32);
        x.jcc(Cc::Ne, miss);
        x.mov_rm32(Rax, Rax, OBJ_OFF_OVERFLOW as i32);
        x.test32_rr(Rax, Rax);
        x.jcc(Cc::E, miss);
        x.lea_sib(Rax, Rdx, Rax, 1, 0);
        x.cmp32_mi(Rax, SVA_OFF_LEN as i32, index as i32);
        x.jcc(Cc::Be, miss);
        SVA_OFF_DATA
    };
    x.mov_rm32(
        Rcx,
        Rax,
        i32::try_from(displacement + 4 * index as usize).ok()?,
    );
    x.test32_rr(Rcx, Rcx);
    x.jcc(Cc::E, miss);
    x.test32_ri(Rcx, SV_TAG_MASK);
    x.jcc(Cc::Ne, miss);
    x.lea_sib(Rax, Rdx, Rcx, 1, 0);
    x.cmp_rr(Rax, R10);
    x.jcc(Cc::E, miss);
    x.movzx_rm8(R11, Rax, 0);
    x.cmp32_ri(R11, CELL_OBJECT as i32);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi(Rax, 4, shape as i32);
    x.jcc(Cc::Ne, miss);
    x.movzx_rm16(R11, Rax, 2);
    x.cmp32_ri(R11, field as i32);
    x.jcc(Cc::Be, miss);
    x.mov_rm32(R11, Rax, slot(field as u8));
    x.buf.bind(loaded);
    x.mov32_rr(Rax, R11);
    x.and32_ri(Rax, SV_TAG_MASK);
    x.cmp32_ri(Rax, SV_TAG_SMI as i32);
    x.jcc(Cc::Ne, miss);
    x.mov32_rr(Rax, R11);
    x.sar32_imm(Rax, 3);
    x.cvtsi2sd_r32(Xmm::Xmm0, Rax);

    Some(())
}

// R10 holds the live function table after check_entries.
fn check_transitions(
    x: &mut X64Asm<'_>,
    miss: Label,
    caller: u32,
    inner: ParentLink,
    add: &PicEntry,
    outer: &[ibex_vm::abi::Pic4],
) -> Option<()> {
    // Collection can advance the prototype epoch without changing any
    // transitions. Reread their refreshed shape, slot and epoch.
    x.mov_rm32(R11, Rdi, VM_OFF_PROTO_EPOCH as i32);
    x.shl32_imm(R11, 8);
    x.add_ri32(R11, PIC_ADD_INLINE as i32);
    x.shl_imm(R11, 32);
    let at = |id: u32| i32::try_from(id as usize * size_of::<FuncExecMeta>() + FM_OFF_ICS).ok();
    x.mov_rm64(Rcx, R10, at(inner.id)?);
    let good = x.buf.new_label();
    x.mov_ri64(
        Rax,
        u64::from(add.shape_id) | (u64::from(add.aux_u32) << 32),
    );
    x.lea(R8, R11, add.slot as i32);
    for idx in 0..4 {
        let next = x.buf.new_label();
        x.cmp_rm64(Rax, Rcx, 16 * idx);
        x.jcc(Cc::Ne, next);
        x.cmp_rm64(R8, Rcx, 16 * idx + 8);
        x.jcc(Cc::E, good);
        x.buf.bind(next);
    }
    x.jmp(miss);
    x.buf.bind(good);
    if !outer.is_empty() {
        x.mov_rm64(Rcx, R10, at(caller)?);
        for (i, pic) in outer.iter().enumerate() {
            let e = pic.entries[0];
            let off = 64 * (i as i32 + 2);
            x.mov_ri64(Rax, u64::from(e.shape_id) | (u64::from(e.aux_u32) << 32));
            x.cmp_rm64(Rax, Rcx, off);
            x.jcc(Cc::Ne, miss);
            x.lea(R8, R11, e.slot as i32);
            x.cmp_rm64(R8, Rcx, off + 8);
            x.jcc(Cc::Ne, miss);
        }
    }

    Some(())
}

fn load_reference(x: &mut X64Asm<'_>, caller: u32, field: usize) {
    x.mov_rm32(Rax, Rdi, link(caller) + field as i32);
    x.or_rr(Rax, Rdx);
}

fn check_link(x: &mut X64Asm<'_>, miss: Label, w: ParentLink) {
    let at = link(w.caller);
    x.cmp32_mi(Rdi, at + offset_of!(ParentLink, id) as i32, w.id as i32);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi(
        Rdi,
        at + offset_of!(ParentLink, global_shape) as i32,
        w.global_shape as i32,
    );
    x.jcc(Cc::Ne, miss);
    x.mov_rm32(Rax, Rdi, VM_OFF_GLOBAL_OBJ as i32);
    x.cmp_rm32(Rax, Rdi, at + offset_of!(ParentLink, global) as i32);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi_sib(Rdx, Rax, 4, w.global_shape as i32);
    x.jcc(Cc::Ne, miss);
    x.mov_rm32(Rcx, Rdi, at + offset_of!(ParentLink, storage) as i32);
    x.cmp_rm_sib(false, Rcx, Rdx, Rax, OBJ_OFF_OVERFLOW as i32);
    x.jcc(Cc::Ne, miss);
    let mut field = |offset: usize, disp: usize, expected: usize| {
        x.mov_rm32(Rax, Rdi, at + offset as i32);
        x.mov_rm32(Rcx, Rdi, at + expected as i32);
        x.cmp_rm_sib(false, Rcx, Rdx, Rax, disp as i32);
        x.jcc(Cc::Ne, miss);
    };
    field(
        offset_of!(ParentLink, key),
        0,
        offset_of!(ParentLink, owner),
    );
    field(
        offset_of!(ParentLink, owner),
        offset_of!(ClosureCell, props),
        offset_of!(ParentLink, props),
    );
    field(
        offset_of!(ParentLink, props),
        4,
        offset_of!(ParentLink, own_shape),
    );
    field(
        offset_of!(ParentLink, parent_slot),
        0,
        offset_of!(ParentLink, base),
    );
    field(
        offset_of!(ParentLink, native_slot),
        0,
        offset_of!(ParentLink, native),
    );
    field(
        offset_of!(ParentLink, base),
        offset_of!(ClosureCell, props),
        offset_of!(ParentLink, base_props),
    );
    x.mov_rm32(R11, Rdi, VM_OFF_FUNCTION_PROTO as i32);
    x.cmp_rm_sib(false, R11, Rdx, Rax, offset_of!(ClosureCell, proto) as i32);
    x.jcc(Cc::Ne, miss);
    x.test32_rr(Rcx, Rcx);
    if w.base_props == 0 {
        x.jcc(Cc::Ne, miss);
    } else {
        x.jcc(Cc::E, miss);
        x.mov_rm32(Rax, Rdi, at + offset_of!(ParentLink, base_shape) as i32);
        x.cmp_rm_sib(false, Rax, Rdx, Rcx, 4);
        x.jcc(Cc::Ne, miss);
    }
}

fn check_pair(x: &mut X64Asm<'_>, miss: Label, at: i32, p: ParentMethods) {
    x.movzx_rm8(Rax, Rdi, at + offset_of!(ParentMethods, call_pc) as i32);
    x.cmp32_ri(Rax, p.call_pc as i32);
    x.jcc(Cc::Ne, miss);
    for (field, val) in [
        (offset_of!(ParentMethods, input_shape), p.input_shape),
        (offset_of!(ParentMethods, shape), p.shape),
        (offset_of!(ParentMethods, first_id), p.first_id),
        (offset_of!(ParentMethods, second_id), p.second_id),
    ] {
        x.cmp32_mi(Rdi, at + field as i32, val as i32);
        x.jcc(Cc::Ne, miss);
    }
    for (field, value) in [
        (
            offset_of!(ParentMethods, first_slot),
            offset_of!(ParentMethods, first_method),
        ),
        (
            offset_of!(ParentMethods, second_slot),
            offset_of!(ParentMethods, second_method),
        ),
    ] {
        x.mov_rm32(Rax, Rdi, at + field as i32);
        x.mov_rm32(Rcx, Rdi, at + value as i32);
        x.cmp_rm_sib(false, Rcx, Rdx, Rax, 0);
        x.jcc(Cc::Ne, miss);
    }
}

fn check_entries(x: &mut X64Asm<'_>, miss: Label, ids: [u32; 4]) -> Option<()> {
    x.mov_rm64(R8, Rdi, VM_OFF_JIT_FNS as i32);
    x.mov_rm64(R9, Rdi, VM_OFF_JIT_HOTNESS as i32);
    x.mov_rm64(R10, Rdi, VM_OFF_FUNCS as i32);
    for id in ids {
        let off = i32::try_from(id as usize * size_of::<FuncExecMeta>()).ok()?;
        x.mov_rm64(Rax, R8, id as i32 * 8);
        x.mov_rm64(Rcx, R10, off.checked_add(FM_OFF_AOT_FN as i32)?);
        x.or_rr(Rax, Rcx);
        x.jcc(Cc::Ne, miss);
        x.movzx_rm16(Rax, R9, id as i32 * 2);
        x.cmp32_ri(Rax, 65535);
        x.jcc(Cc::Ne, miss);
    }
    Some(())
}

#[test]
fn parent_prefix_preserves_registers_and_mutated_slots_across_pauses() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_value::Value;
    use ibex_vm::{RunOutcome, VmConfig};
    let src = r#"
        function Base(v){ this.v=v; }
        function Parent(a,b,v){
            Parent.base.call(this,v);
            this.left=a;
            this.right=b;
            this.mark=Flags.initial;
            this.start();
        }
        function Item(a,b,v){
            this.mark=Flags.initial;
            this.saved=b;
            Item.base.call(this,b,a,v);
        }
        function make(a,b,v){
            let t=0; for(let i=0;i<2;++i)t+=i;
            return new Item(a,b,v);
        }
        Parent.base=Base; Item.base=Parent;
        var Flags={initial:3}, a={}, b={}, calls=0;
        Item.prototype.start=function(){ this.visit(); };
        Item.prototype.visit=function(){ ++calls; if(this.mark<0) throw this; };
        for(let i=0;i<512;i++){
            Flags.initial=i;
            let v=make(a,b,Flags);
            if(v.left!==b || v.saved!==b || v.right!==a || v.v!==Flags || v.mark!==i) throw 1;
        }
        Flags.initial=-7;
        try{make(b,a,Flags);throw 2;}catch(e){
            if(e.v!==Flags || e.mark!==-7 || e.saved!==a || e.right!==b) throw 3;
        }
        Item.prototype.visit=function(){this.mark=10;};
        if(make(a,b,Flags).mark!==10) throw 4;
        Parent.base=function(v){this.v=a;};
        if(make(a,b,Flags).v!==a) throw 5;
        Item.base=function(){this.mark=33;};
        if(make(a,b,Flags).mark!==33) throw 6;
        globalThis.count=calls;
    "#;
    let bc = compile_source(
        src,
        &CompileOptions {
            is_script: true,
            ..CompileOptions::default()
        },
    )
    .unwrap();
    let run = |jit, fuel_budget| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget,
            ..VmConfig::default()
        })
        .unwrap();
        if jit {
            install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        }
        let mut result = vm.run_module_stepped(bc.clone()).unwrap();
        let mut stops = vec![];
        while matches!(result, RunOutcome::OutOfFuel) {
            stops.push(vm.fuel_spent());
            result = vm.resume_with_fuel(1).unwrap();
        }
        assert!(matches!(result, RunOutcome::Completed(_)));
        assert_eq!(vm.get_global("count"), Value::from_f64(513.));
        let enabled = jit
            && vm.state.gc_stress == 0
            && vm.state.train_parent.is_some()
            && vm.state.use_parent_links != 0
            && [
                "PARENT_CALL",
                "PARENT_FIELDS",
                "PARENT_METHOD",
                "PARENT_PROBE",
                "SUPER_PREFIX",
            ]
            .iter()
            .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none());
        assert_eq!(
            vm.state.parent_entries.iter().any(|e| !e.is_null()),
            enabled
        );
        assert_eq!(vm.state.parent_warm.contains(&255), enabled);
        (vm.fuel_spent(), stops)
    };
    let expected = run(false, u64::MAX);
    assert_eq!(run(true, u64::MAX), expected);
    let cutoff = expected.0 - 50;
    assert_eq!(run(true, cutoff), run(false, cutoff));
}
