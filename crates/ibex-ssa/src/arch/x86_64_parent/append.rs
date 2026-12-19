//! @ref LLP 0032.002#2.1 — extend a prepared parent through a complete
//! append and create the terminal JIT frame. The enclosing prefix finishes
//! materializing forwarding registers on every guest continuation.
mod growth;
use super::super::x86_64_enc::Gpr;
use super::*;
use ibex_bc::decode::DecodedInst;
use ibex_vm::abi::{AppendPath, Pic4};

// Tags from modules_rt/initializer.rs. The high byte of init_data
// identifies forwarding. Its next byte indexes the first append.
const APPEND_CALLS: u8 = 11;
const RETURN_APPEND: u8 = 13;
const PATH: i32 = offset_of!(VmState, append_path) as i32;
const HANDLER: i32 = 2 * size_of::<CallFrame>() as i32;

fn meta(id: u32) -> i32 {
    id as i32 * size_of::<FuncExecMeta>() as i32
}

fn own_site(e: PicEntry) -> bool {
    let kind = e.kind_epoch & 255;
    e.slot <= u16::MAX as u32
        && (kind == PIC_OWN_INLINE || kind == PIC_OWN_OVERFLOW && e.aux_u32 <= u16::MAX as u32)
}

// parent_append_slots verifies any repeated final assignment and
// encodes one-based receiver slots. Only a pair can precede a pair.
// The C trainer contributes the head slots and function index only.
struct Appends {
    slots: u32,
    count: i32,
    extra: i32,
    head: Option<u32>,
    first: u8,
}

impl Appends {
    fn select(vm: &Vm, p: ParentMethods, head: u64) -> Option<Self> {
        let m = &vm.modules[p.module as usize];
        let b = &m.funcs[p.second_id as usize];
        let slots = p.lens >> 16;
        let first = (b.pad1 >> 16) as u8;
        let tail = m.ics_storage.get(p.second_id as usize)?;
        let count = if slots > 255 { 2 } else { 1 };
        if tail.len() < usize::from(first) + 2 * count
            || slots == 0
            || (count == 2) != (b.pad1 as u16 > 255)
        {
            return None;
        }
        let mut plan = Self {
            slots,
            count: count as i32,
            extra: 0,
            head: None,
            first,
        };
        match b.pad0 {
            APPEND_CALLS if first == 0 => {}
            RETURN_APPEND if count == 2 && (3..=6).contains(&first) => {
                let id = head as u32;
                let callee = m.funcs.get(id as usize)?;
                if callee.pad0 != APPEND_CALLS
                    || callee.pad1 <= 255
                    || callee.pad1 >> 16 != 0
                    || m.ics_storage.get(id as usize)?.len() < 4
                    || !tail[..usize::from(first) - 1]
                        .iter()
                        .all(|ic| own_site(ic.entries[0]))
                {
                    return None;
                }
                plan.head = Some(id);
                plan.slots = (slots << 16) | (head >> 32) as u32;
                plan.count = 4;
                plan.extra = i32::from(callee.num_regs);
            }
            _ => return None,
        }
        plan.slots.to_le_bytes()[..plan.count as usize]
            .iter()
            .all(|s| (1..=12).contains(s))
            .then_some(plan)
    }
}

pub(super) struct Training {
    pub(super) methods: i32,
    pub(super) forward: u64,
    pub(super) target: u32,
    #[cfg(test)]
    pub(super) caller: u32,
}

pub(super) fn emit(
    x: &mut X64Asm<'_>,
    vm: &Vm,
    p: ParentMethods,
    parent: &[DecodedInst],
    first: &[DecodedInst],
    train: Training,
) {
    let Training {
        methods,
        forward: head,
        target,
        ..
    } = train;
    let v = &vm.state;
    let path = &v.append_path;
    let m = &vm.modules[p.module as usize];
    let f = &m.funcs[p.caller as usize];
    let a = &m.funcs[p.first_id as usize];
    let b = &m.funcs[p.second_id as usize];
    let [load, call, global, member, terminal, ret] = first else {
        return;
    };
    let Op::LoadThis(this) = load.op else { return };
    let Op::CallProp0 {
        dst: result,
        obj: receiver,
        ic: visit,
        ..
    } = call.op
    else {
        return;
    };
    let Op::GetGlobalById { dst: g, ic: gi, .. } = global.op else {
        return;
    };
    let Op::GetById {
        dst: h,
        obj,
        ic: hi,
        ..
    } = member.op
    else {
        return;
    };
    // The generated transfer must be the final expression of both
    // methods. A successful child return bypasses their continuations.
    let [.., site, continuation] = parent else {
        return;
    };
    if site.pc != usize::from(p.call_pc) || !matches!(continuation.op, Op::RetUndef) {
        return;
    }
    let Op::CallThis1 {
        dst: to,
        callee,
        this_r,
        a0,
    } = terminal.op
    else {
        return;
    };
    let Some(child) = m.funcs.get(target as usize) else {
        return;
    };
    if child.flags != 0
        || !(1..=64).contains(&child.num_regs)
        || child.code.is_null()
        || child.aot_fn.is_some()
        || receiver != this
        || [gi, hi].contains(&visit)
        || gi == hi
        || (callee, this_r, a0) != (h, g, this)
        || [g, h, result].contains(&this)
        || g == h
        || (p.module as i32) < 0
    {
        return;
    };
    let Op::CallProp0 { dst, .. } = site.op else {
        return;
    };
    let Some(ic) = m.ics_storage.get(p.first_id as usize) else {
        return;
    };
    let Some(e) = ic.get(gi as usize).map(|p| p.entries[0]) else {
        return;
    };
    let Some(q) = ic.get(hi as usize).map(|p| p.entries[0]) else {
        return;
    };
    let Some(plan) = Appends::select(vm, p, head) else {
        return;
    };
    if path.callee == 0
        || !vm.shapes.is_valid_id(path.shape)
        || vm.shapes.is_dict(path.shape)
        || path.module != p.module
        || path.epoch != v.proto_epoch
        || path.outer >= v.num_funcs
        || path.inner >= v.num_funcs
        || path.field > 255
        || path.array > 255
        || path.regs > 512
        || f.pad1 & (1 << 17) == 0
        || !own_site(e)
        || q.kind_epoch & 255 != C_PIC_PROTO_INLINE
        || q.slot > 65535
        || obj != g
        || !matches!(ret.op, Op::RetUndef)
        || site.len != usize::from(p.lens as u8)
        || call.len != usize::from((p.lens >> 8) as u8)
        || v.num_funcs as usize > i32::MAX as usize / size_of::<FuncExecMeta>()
        || std::env::var_os("IBEX_JIT_NO_PARENT_STEP").is_some()
    {
        return;
    }
    let prepended = plan.head.is_some();
    let n = plan.count;
    let miss = x.buf.new_label();
    let ticks = if prepended { 13 } else { 4 + 2 * n };
    x.cmp32_mi(Rdi, VM_OFF_FUEL_BUDGET_LEFT as i32, ticks + 1);
    x.jcc(Cc::Be, miss);
    x.lea(
        Rax,
        Rsi,
        (6 + i32::from(prepended)) * size_of::<CallFrame>() as i32,
    );
    x.cmp_rm64(Rax, Rdi, VM_OFF_FRAMES_END as i32);
    x.jcc(Cc::A, miss);
    let room = i32::from(f.num_regs)
        + i32::from(a.num_regs)
        + i32::from(b.num_regs)
        + path.regs as i32
        + plan.extra;
    let room = room.max(i32::from(f.num_regs) + i32::from(a.num_regs) + i32::from(child.num_regs));
    x.lea(Rax, R9, 8 * room);
    x.cmp_rm64(Rax, Rdi, VM_OFF_REG_STACK_END as i32);
    x.jcc(Cc::A, miss);
    x.cmp32_mi(
        Rdi,
        methods + offset_of!(ParentMethods, lens) as i32,
        p.lens as i32,
    );
    x.jcc(Cc::Ne, miss);
    // The path is VM-wide and read-only during a run. Every actual
    // argument and append destination is still checked below.
    let again = x.buf.new_label();
    x.movq_gpr_xmm(Rax, Xmm::Xmm2);
    x.mov_rm64(Rdx, Rdi, VM_OFF_CAGE_BASE as i32);
    x.mov_rm64(R11, Rdi, VM_OFF_FUNCS as i32);
    x.test32_rr(Rax, Rax);
    x.jcc(Cc::Ne, again);
    wrappers(x, miss, path);
    let repeat = reuse_path();
    // A previous paid row saw all append calls. The checked method
    // holders are prototypes. A forwarding chain may also cross plain
    // data properties, so exclude every layout we could have written.
    let stable = repeat
        && m.ics_storage[p.second_id as usize][..usize::from(plan.first.saturating_sub(1))]
            .iter()
            .all(|i| ![q.shape_id, path.shape, p.shape].contains(&i.entries[0].shape_id));
    if !stable {
        x.buf.bind(again);
    }
    if let Some(head) = plan.head {
        forwarded(
            x,
            miss,
            &m.ics_storage[p.second_id as usize],
            plan.first,
            p,
            head,
        );
        method(x, miss, path, head, 0);
    }
    method(x, miss, path, p.second_id, plan.first);
    if stable {
        x.buf.bind(again);
    }
    // Every own field of the immutable receiver shape below slot 12
    // can be reused by the joined visit, including the update selectors.
    let covered = if append_facts() {
        vm.shapes.get(path.shape).prop_count.min(12)
    } else {
        0
    };
    let grow = n >= 2 && std::env::var_os("IBEX_JIT_NO_PARENT_GROW").is_none();
    if grow {
        growth::begin(x);
    }
    let start = if append_facts() && path.array == 0 && path.field < 12 {
        let ordinary = x.buf.new_label();
        let complete = x.buf.new_label();
        // Only a private generated entry supplies the two offsets.
        x.movq_gpr_xmm(Rax, Xmm::Xmm2);
        x.test32_rr(Rax, Rax);
        x.jcc(Cc::Ge, ordinary);
        x.movq_gpr_xmm(R11, Xmm::Xmm3);
        x.test_rr(R11, R11);
        x.jcc(Cc::E, ordinary);
        x.mov_ri64(
            Rcx,
            u64::from(path.shape) | (u64::from(path.owner_shape) << 32),
        );
        x.cmp_rm64(Rcx, R11, -8);
        x.jcc(Cc::Ne, ordinary);
        let leading = n.min(2);
        for i in 0..leading {
            recent(x, ordinary, path, ((plan.slots >> (8 * i)) as u8) - 1, i);
        }
        x.jmp(complete);
        x.buf.bind(ordinary);
        for i in 0..leading {
            reserve(
                x,
                miss,
                path,
                ((plan.slots >> (8 * i)) as u8) - 1,
                i,
                grow,
                covered,
            );
        }
        x.buf.bind(complete);
        leading
    } else {
        0
    };
    for i in start..n {
        reserve(
            x,
            miss,
            path,
            ((plan.slots >> (8 * i)) as u8) - 1,
            i,
            grow,
            covered,
        );
    }
    // A repeat needs the live callback only when building the child
    // frame. No tentative write can change the method holder.
    let delay = repeat && paid::delayed();
    let callback = |x: &mut X64Asm<'_>| {
        x.mov_rm64(R8, Rdi, VM_OFF_FUNCS as i32);
        x.mov_rm64(R8, R8, meta(p.first_id) + FM_OFF_ICS as i32);
        x.mov_rm32(
            Rax,
            R8,
            i32::from(hi) * SIZE_PIC4 as i32 + offset_of!(PicEntry, aux_u32) as i32,
        );
        x.mov_rm32_sib(Rcx, Rdx, Rax, 1, OBJ_OFF_SLOTS as i32 + 4 * q.slot as i32);
    };
    let resolved = x.buf.new_label();
    if repeat {
        let first = x.buf.new_label();
        x.movq_gpr_xmm(Rax, Xmm::Xmm2);
        x.test32_rr(Rax, Rax);
        x.jcc(Cc::E, first);
        // A terminal fallback still needs the actual owner and closure.
        // own_site bounds the global slot at u16::MAX.
        reload_global(x, p.caller, e.kind_epoch & 255, e.slot as u16, R11);
        if !delay {
            callback(x);
        }
        x.jmp(resolved);
        x.buf.bind(first);
    }
    // A checked global and a live prototype method. No append can
    // change an ordinary object's inline or overflow property.
    x.mov_rm32(Rax, Rdi, VM_OFF_GLOBAL_OBJ as i32);
    own(x, miss, e);
    x.mov32_rr(R11, Rax);
    object(x, miss, R11);
    x.cmp8_mi_sib(Rdx, R11, 0, CELL_OBJECT);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi_sib(Rdx, R11, 4, q.shape_id as i32);
    x.jcc(Cc::Ne, miss);
    x.mov_rm64(R8, Rdi, VM_OFF_FUNCS as i32);
    x.mov_rm64(R8, R8, meta(p.first_id) + FM_OFF_ICS as i32);
    let at = i32::from(hi) * SIZE_PIC4 as i32;
    check_proto(x, miss, at, q.shape_id);
    x.cmp32_mi(R8, at + offset_of!(PicEntry, slot) as i32, q.slot as i32);
    x.jcc(Cc::Ne, miss);
    x.mov_rm32(Rcx, Rax, OBJ_OFF_SLOTS as i32 + 4 * q.slot as i32);
    object(x, miss, Rcx);
    x.cmp8_mi_sib(Rdx, Rcx, 0, CELL_CLOSURE);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi_sib(Rdx, Rcx, 4, target as i32);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi_sib(
        Rdx,
        Rcx,
        offset_of!(ClosureCell, module_id) as i32,
        p.module as i32,
    );
    x.jcc(Cc::Ne, miss);
    x.buf.bind(resolved);
    x.mov_rm64(R8, Rdi, VM_OFF_JIT_FNS as i32);
    x.mov_rm64(Rax, R8, target as i32 * 8);
    x.test_rr(Rax, Rax);
    x.jcc(Cc::E, miss);
    x.mov_rm64(R8, Rdi, VM_OFF_FUNCS as i32);
    x.mov_rm64(Rax, R8, meta(target) + FM_OFF_AOT_FN as i32);
    x.test_rr(Rax, Rax);
    x.jcc(Cc::Ne, miss);
    // A joined visit consumes the reservation here. It can only fall
    // through to the paid, post-append continuation. Retain the live
    // callback and owner while the insertions use their registers.
    let publish = |x: &mut X64Asm<'_>| {
        if grow {
            growth::commit(x, n);
        }
        // Publish in guest order with no further rejection edges.
        for i in 0..n {
            let stack = -16 * (i + 1);
            x.mov_rm64(R8, Rsp, stack);
            x.mov_rm32(Rcx, Rsp, stack + 8);
            x.mov_rm32(R11, Rsp, stack + 12);
            x.lea_sib(Rax, Rdx, Rcx, 1, 0);
            x.mov_mr32_sib(Rax, R11, 4, SVA_OFF_DATA as i32, R10);
            x.add_ri32(R11, 1);
            x.mov_mr32(Rax, SVA_OFF_LEN as i32, R11);
            x.mov_mr32(R8, 4, R11);
        }
        x.mov_rm32(Rax, Rdi, VM_OFF_FUEL_BUDGET_LEFT as i32);
        x.sub_ri32(Rax, ticks);
        x.mov_mr32(Rdi, VM_OFF_FUEL_BUDGET_LEFT as i32, Rax);
    };
    let finished = x.buf.new_label();
    let joined = crate::arch::x86_64_baseline::access::loop_methods::Site::visit(
        x,
        vm,
        p,
        target,
        q.shape_id,
        plan.slots,
        |x| {
            x.movq_xmm_gpr(Xmm::Xmm0, Rcx);
            x.movq_xmm_gpr(Xmm::Xmm1, R11);
            x.mov_rm64(R10, Rsi, offset_of!(CallFrame, this_val) as i32);
            publish(x);
            x.movq_gpr_xmm(Rcx, Xmm::Xmm0);
            x.movq_gpr_xmm(R11, Xmm::Xmm1);
        },
    )
    .is_some();
    if joined {
        x.lea(Rax, Rsi, size_of::<CallFrame>() as i32);
        x.cmp_rm64(Rax, Rdi, VM_OFF_FP as i32);
        x.jcc(Cc::E, finished);
    }
    if delay {
        let have = x.buf.new_label();
        x.movq_gpr_xmm(Rax, Xmm::Xmm2);
        x.test32_rr(Rax, Rax);
        x.jcc(Cc::E, have);
        x.mov_rm64(Rdx, Rdi, VM_OFF_CAGE_BASE as i32);
        callback(x);
        x.buf.bind(have);
    }
    // Materialize the exact saved call and all its live temporaries
    // before allowing another guest operation.
    let fp = |off: usize| HANDLER + off as i32;
    x.mov_rm64(R8, Rdi, VM_OFF_FUNCS as i32);
    x.mov_rm64(Rax, R8, meta(p.caller) + FM_OFF_CODE as i32);
    x.add_ri32(Rax, i32::from(p.call_pc) + i32::from(p.lens as u8));
    x.mov_mr64(Rsi, fp(offset_of!(CallFrame, saved_ip)), Rax);
    x.mov_mr64(Rsi, fp(offset_of!(CallFrame, saved_regs)), R9);
    x.mov_rm64(Rax, R8, meta(p.caller) + FM_OFF_ICS as i32);
    x.mov_mr64(Rsi, fp(offset_of!(CallFrame, saved_ics)), Rax);
    x.mov_rm64(Rax, R8, meta(p.first_id) + FM_OFF_CODE as i32);
    x.add_ri32(Rax, terminal.pc as i32);
    x.mov_mr64(Rdi, VM_OFF_CUR_IP as i32, Rax);
    x.lea(R8, R9, i32::from(f.num_regs) * 8);
    x.mov_mr64(Rsi, fp(offset_of!(CallFrame, regs)), R8);
    x.mov_ri64(Rax, VAL_PTAG_OBJECT);
    x.or_rr(R11, Rax);
    x.or_rr(Rcx, Rax);
    x.mov_rm32(
        R10,
        Rdi,
        methods + offset_of!(ParentMethods, first_method) as i32,
    );
    x.or_rr(R10, Rax);
    x.mov_mr64(Rsi, fp(offset_of!(CallFrame, closure)), R10);
    x.mov_rm64(R10, Rsi, offset_of!(CallFrame, this_val) as i32);
    x.mov_mr64(Rsi, fp(offset_of!(CallFrame, this_val)), R10);
    x.mov_ri64(
        Rax,
        u64::from(p.first_id)
            | (u64::from(a.num_regs) << 32)
            | (u64::from(dst) << 48)
            | (u64::from(p.lens as u8) << 56),
    );
    x.mov_mr64(Rsi, fp(offset_of!(CallFrame, fn_id)), Rax);
    x.mov_ri64(Rax, u64::from(p.module) << 32);
    x.mov_mr64(Rsi, fp(offset_of!(CallFrame, argc)), Rax);
    x.mov_ri64(Rax, VAL_ETAG_UNDEFINED);
    // Later expressions overwrite earlier destinations even when
    // bytecode reuses the load or result register.
    for i in 0..a.num_regs {
        let value = if i == u16::from(h) {
            Rcx
        } else if i == u16::from(g) {
            R11
        } else if i == u16::from(result) {
            Rax
        } else if i == u16::from(this) {
            R10
        } else {
            Rax
        };
        x.mov_mr64(R8, i32::from(i) * 8, value);
    }
    // Child frame for the live closure (Rcx), owner (R11) and
    // the original load of this (R10). The child is not entered here.
    let child_fp = |off: usize| fp(off) + size_of::<CallFrame>() as i32;
    x.mov_mr64(Rsi, child_fp(offset_of!(CallFrame, saved_regs)), R8);
    x.mov_mr64(Rsi, child_fp(offset_of!(CallFrame, closure)), Rcx);
    x.mov_mr64(Rsi, child_fp(offset_of!(CallFrame, this_val)), R11);
    x.mov_rm64(R9, Rdi, VM_OFF_FUNCS as i32);
    x.mov_rm64(Rax, R9, meta(p.first_id) + FM_OFF_CODE as i32);
    x.add_ri32(Rax, ret.pc as i32);
    x.mov_mr64(Rsi, child_fp(offset_of!(CallFrame, saved_ip)), Rax);
    x.mov_rm64(Rax, R9, meta(p.first_id) + FM_OFF_ICS as i32);
    x.mov_mr64(Rsi, child_fp(offset_of!(CallFrame, saved_ics)), Rax);
    x.lea(R9, R8, 8 * i32::from(a.num_regs));
    x.mov_mr64(Rsi, child_fp(offset_of!(CallFrame, regs)), R9);
    x.mov_ri64(
        Rax,
        u64::from(target)
            | (u64::from(child.num_regs) << 32)
            | (u64::from(to) << 48)
            | ((terminal.len as u64) << 56),
    );
    x.mov_mr64(Rsi, child_fp(offset_of!(CallFrame, fn_id)), Rax);
    x.mov_ri64(Rax, (u64::from(p.module) << 32) | 1);
    x.mov_mr64(Rsi, child_fp(offset_of!(CallFrame, argc)), Rax);
    x.mov_mr64(R9, 0, R10);
    x.mov_ri64(Rax, VAL_ETAG_UNDEFINED);
    for i in 1..child.num_regs {
        x.mov_mr64(R9, i32::from(i) * 8, Rax);
    }
    if !joined {
        publish(x);
    }
    x.lea(Rax, Rsi, HANDLER);
    x.mov_mr64(Rdi, VM_OFF_FP as i32, Rax);
    x.buf.bind(finished);
    #[cfg(test)]
    {
        x.mov_ri32(Rax, index(train.caller) as i32);
        // 254 denotes a prepared frame, 253 a paid visit, 252 a
        // repeat and 251 direct completion from a generated caller.
        // Keep the strongest observation even after a later miss.
        x.mov_ri32(Rdx, 254);
        if joined {
            x.movq_gpr_xmm(Rcx, Xmm::Xmm2);
            x.test32_rr(Rcx, Rcx);
            x.mov_ri32(Rcx, 253);
            x.mov_ri32(R10, 252);
            x.cmov32(Cc::Ne, Rcx, R10);
            x.mov_ri32(R10, 251);
            x.cmov32(Cc::L, Rcx, R10);
            x.lea(R10, Rsi, size_of::<CallFrame>() as i32);
            x.cmp_rm64(R10, Rdi, VM_OFF_FP as i32);
            x.cmov32(Cc::E, Rdx, Rcx);
        }
        let previous = x.buf.new_label();
        x.cmp8_mi_sib(Rdi, Rax, offset_of!(VmState, parent_warm) as i32, 251);
        x.jcc(Cc::E, previous);
        let update = x.buf.new_label();
        x.cmp32_ri(Rdx, 251);
        x.jcc(Cc::E, update);
        x.cmp8_mi_sib(Rdi, Rax, offset_of!(VmState, parent_warm) as i32, 252);
        x.jcc(Cc::E, previous);
        x.buf.bind(update);
        x.mov_mr8_sib(Rdi, Rax, 1, offset_of!(VmState, parent_warm) as i32, Rdx);
        x.buf.bind(previous);
    }
    x.buf.bind(miss);
}

// Rdx receives the cage and R11 the metadata base. Weak offsets are
// read only after checking the live append path, cleared before GC.
fn wrappers(x: &mut X64Asm<'_>, miss: Label, path: &AppendPath) {
    x.mov_rm32(Rax, Rdi, VM_OFF_PROTO_EPOCH as i32);
    x.cmp_rm32(Rax, Rdi, VM_OFF_ARRAY_PUSH_CLEAN_EPOCH as i32);
    x.jcc(Cc::Ne, miss);
    x.cmp_rm32(Rax, Rdi, PATH + offset_of!(AppendPath, epoch) as i32);
    x.jcc(Cc::Ne, miss);
    for (field, val) in [
        (offset_of!(AppendPath, module), path.module),
        (offset_of!(AppendPath, shape), path.shape),
        (offset_of!(AppendPath, owner_shape), path.owner_shape),
        (offset_of!(AppendPath, field), path.field),
        (offset_of!(AppendPath, array), path.array),
        (offset_of!(AppendPath, outer), path.outer),
        (offset_of!(AppendPath, inner), path.inner),
        (offset_of!(AppendPath, regs), path.regs),
    ] {
        x.cmp32_mi(Rdi, PATH + field as i32, val as i32);
        x.jcc(Cc::Ne, miss);
    }
    x.cmp32_mi(Rdi, PATH + offset_of!(AppendPath, callee) as i32, 0);
    x.jcc(Cc::E, miss);
    x.mov_rm64(Rdx, Rdi, VM_OFF_CAGE_BASE as i32);
    for (field, expected) in [
        (
            offset_of!(AppendPath, method_slot),
            offset_of!(AppendPath, method),
        ),
        (
            offset_of!(AppendPath, push_slot),
            offset_of!(AppendPath, push),
        ),
    ] {
        x.mov_rm32(Rax, Rdi, PATH + field as i32);
        x.mov_rm32(Rcx, Rdi, PATH + expected as i32);
        x.cmp_rm_sib(false, Rcx, Rdx, Rax, 0);
        x.jcc(Cc::Ne, miss);
    }
    x.mov_rm64(R11, Rdi, VM_OFF_FUNCS as i32);
    x.mov_rm64(Rax, R11, meta(path.outer) + FM_OFF_AOT_FN as i32);
    x.mov_rm64(Rcx, R11, meta(path.inner) + FM_OFF_AOT_FN as i32);
    x.or_rr(Rax, Rcx);
    x.jcc(Cc::Ne, miss);
}

// Rewalk the own property chain including any function properties.
// The parent link has already proved the live native Function.call.
fn forwarded(x: &mut X64Asm<'_>, miss: Label, ics: &[Pic4], k: u8, p: ParentMethods, head_id: u32) {
    x.mov_rm32(Rax, Rdi, VM_OFF_GLOBAL_OBJ as i32);
    for (i, ic) in ics[..(k - 1) as usize].iter().enumerate() {
        if i > 0 {
            let plain = x.buf.new_label();
            x.cmp8_mi_sib(Rdx, Rax, 0, CELL_CLOSURE);
            x.jcc(Cc::Ne, plain);
            x.mov_rm32_sib(Rax, Rdx, Rax, 1, offset_of!(ClosureCell, props) as i32);
            x.test32_rr(Rax, Rax);
            x.jcc(Cc::E, miss);
            x.buf.bind(plain);
        }
        own(x, miss, ic.entries[0]);
        object(x, miss, Rax);
    }
    x.cmp8_mi_sib(Rdx, Rax, 0, CELL_CLOSURE);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi_sib(Rdx, Rax, 4, head_id as i32);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi_sib(
        Rdx,
        Rax,
        offset_of!(ClosureCell, module_id) as i32,
        p.module as i32,
    );
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi_sib(Rdx, Rax, offset_of!(ClosureCell, props) as i32, 0);
    x.jcc(Cc::Ne, miss);
    x.mov_rm32(Rcx, Rdi, VM_OFF_FUNCTION_PROTO as i32);
    x.cmp_rm_sib(false, Rcx, Rdx, Rax, offset_of!(ClosureCell, proto) as i32);
    x.jcc(Cc::Ne, miss);
    x.mov_rm64(R8, Rdi, VM_OFF_JIT_FNS as i32);
    x.mov_rm64(Rax, R8, head_id as i32 * 8);
    x.mov_rm64(Rcx, R11, meta(head_id) + FM_OFF_AOT_FN as i32);
    x.or_rr(Rax, Rcx);
    x.jcc(Cc::Ne, miss);
    x.mov_rm64(R8, Rdi, VM_OFF_JIT_HOTNESS as i32);
    x.movzx_rm16(Rax, R8, head_id as i32 * 2);
    x.cmp32_ri(Rax, 65535);
    x.jcc(Cc::Ne, miss);
    x.mov_rm64(R8, R11, meta(p.second_id) + FM_OFF_ICS as i32);
    let at = (i32::from(k) - 1) * SIZE_PIC4 as i32;
    check_proto(x, miss, at, ibex_vm::abi::SYNTH_SHAPE_FUNCTION);
    x.mov_rm32(Rcx, R8, at + offset_of!(PicEntry, slot) as i32);
    x.lea_sib(Rax, Rax, Rcx, 4, 0);
    x.mov_rm32(Rax, Rax, OBJ_OFF_SLOTS as i32);
    x.cmp_rm32(
        Rax,
        Rdi,
        link(p.caller) + offset_of!(ParentLink, native) as i32,
    );
    x.jcc(Cc::Ne, miss);
}

// The two calls in each pair have one key and the same receiver shape.
// After the lookup, reserve independently checks both live receivers.
fn method(x: &mut X64Asm<'_>, miss: Label, path: &AppendPath, id: u32, first_ic: u8) {
    x.mov_rm64(R8, R11, meta(id) + FM_OFF_ICS as i32);
    let at = (i32::from(first_ic) + 1) * SIZE_PIC4 as i32;
    check_proto(x, miss, at, path.shape);
    x.mov_rm32(Rcx, R8, at + offset_of!(PicEntry, slot) as i32);
    x.lea_sib(Rax, Rax, Rcx, 4, 0);
    x.mov_rm32(Rax, Rax, OBJ_OFF_SLOTS as i32);
    x.cmp_rm32(Rax, Rdi, PATH + offset_of!(AppendPath, callee) as i32);
    x.jcc(Cc::Ne, miss);
}

fn check_proto(x: &mut X64Asm<'_>, miss: Label, at: i32, shape: u32) {
    x.cmp32_mi(R8, at, shape as i32);
    x.jcc(Cc::Ne, miss);
    x.mov_rm32(Rax, Rdi, VM_OFF_PROTO_EPOCH as i32);
    x.shl_imm(Rax, 8);
    x.or32_ri(Rax, C_PIC_PROTO_INLINE);
    x.cmp_rm32(Rax, R8, at + offset_of!(PicEntry, kind_epoch) as i32);
    x.jcc(Cc::Ne, miss);
    x.mov_rm32(Rax, R8, at + offset_of!(PicEntry, aux_u32) as i32);
    x.lea_sib(Rax, Rdx, Rax, 1, 0);
}

fn object(x: &mut X64Asm<'_>, miss: Label, reg: Gpr) {
    x.test32_rr(reg, reg);
    x.jcc(Cc::E, miss);
    x.test32_ri(reg, SV_TAG_MASK);
    x.jcc(Cc::Ne, miss);
}

// Reserve sixteen bytes per insertion in the SysV red zone of this
// call-free leaf. The array pointer, storage offset and length occupy
// at most 64 bytes. All backing offsets must be distinct.
// @ref LLP 0032.002#2.1 — only the mixed initializer can publish a
// recent offset. Array metadata is stable during a closed span. Checked
// appends still change elements and lengths, including through aliases.
fn recent(x: &mut X64Asm<'_>, miss: Label, path: &AppendPath, input: u8, i: i32) {
    let stack = -16 * (i + 1);
    x.mov_rm32(Rax, R11, 4 * i);
    x.cmp_rm32(Rax, R10, slot(input));
    x.jcc(Cc::Ne, miss);
    x.test32_rr(Rax, Rax);
    x.jcc(Cc::E, miss);
    x.lea_sib(R8, Rdx, Rax, 1, 0);
    x.lea(Rcx, Rax, 64);
    x.cmp_rm32(Rcx, R8, slot(path.field as u8));
    x.jcc(Cc::Ne, miss);
    x.lea(Rcx, Rax, 160);
    x.cmp_rm32(Rcx, R8, 80);
    x.jcc(Cc::Ne, miss);
    x.add_ri32(Rax, 128);
    x.cmp_rm32(Rax, R8, 160 + ARR_OFF_STORAGE as i32);
    x.jcc(Cc::Ne, miss);
    if i > 0 {
        x.cmp_rm32(Rax, Rsp, -8);
        x.jcc(Cc::E, miss);
    }
    x.mov_mr32(Rsp, stack + 8, Rax);
    x.sub_rm32(Rax, Rdi, VM_OFF_NURSERY_START as i32);
    x.cmp_rm32(Rax, Rdi, VM_OFF_NURSERY_SIZE as i32);
    x.jcc(Cc::Ae, miss);
    x.mov_rm32(Rcx, R8, 164);
    x.cmp_rm32(Rcx, R8, 132);
    x.jcc(Cc::Ae, miss);
    x.add_ri32(R8, 160);
    x.mov_mr64(Rsp, stack, R8);
    x.mov_mr32(Rsp, stack + 12, Rcx);
}

fn reserve(
    x: &mut X64Asm<'_>,
    miss: Label,
    path: &AppendPath,
    input: u8,
    i: i32,
    grow: bool,
    covered: u32,
) {
    let stack = -16 * (i + 1);
    x.mov_rm32(Rax, R10, slot(input));
    for (shape, field) in [(path.shape, path.field), (path.owner_shape, path.array)] {
        object(x, miss, Rax);
        // @ref LLP 0032.002#2.1 — only the mixed initializer behind
        // recent() establishes fixed offsets. The ordinary owner and
        // holder can share a shape across different inline capacities.
        let last = if shape == path.shape {
            field.max(covered.saturating_sub(1))
        } else {
            field
        };
        if reuse_path()
            && crate::arch::x86_64_slots::global::compact(
                x,
                [Rdx, Rax, Rcx],
                shape,
                last as u16 + 1,
                miss,
                miss,
            )
        {
            x.mov_rm32_sib(Rax, Rdx, Rax, 1, slot(field as u8));
            continue;
        }
        x.lea_sib(Rax, Rdx, Rax, 1, 0);
        x.movzx_rm8(Rcx, Rax, 0);
        x.cmp32_ri(Rcx, CELL_OBJECT as i32);
        x.jcc(Cc::Ne, miss);
        x.cmp32_mi(Rax, 4, shape as i32);
        x.jcc(Cc::Ne, miss);
        x.movzx_rm16(Rcx, Rax, 2);
        x.cmp32_ri(Rcx, last as i32);
        x.jcc(Cc::Be, miss);
        x.mov_rm32(Rax, Rax, slot(field as u8));
    }
    object(x, miss, Rax);
    x.lea_sib(Rax, Rdx, Rax, 1, 0);
    x.mov_rm32(Rcx, Rax, 0);
    x.and32_ri(
        Rcx,
        0xffff00ff | C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS,
    );
    x.cmp32_ri(Rcx, (1 << 16) | CELL_ARRAY as i32);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi(Rax, ARR_OFF_PROPS as i32, 0);
    x.jcc(Cc::Ne, miss);
    x.mov_rm32(Rcx, Rdi, VM_OFF_ARRAY_PROTO as i32);
    x.cmp_rm32(Rcx, Rax, ARR_OFF_PROTO as i32);
    x.jcc(Cc::Ne, miss);
    x.mov_rm32(Rcx, Rax, ARR_OFF_STORAGE as i32);
    x.test32_rr(Rcx, Rcx);
    x.jcc(Cc::E, miss);
    // The inserted receiver is young. Require every backing to be
    // young too. The paired fallback performs any required barriers.
    x.mov32_rr(R8, Rcx);
    x.sub_rm32(R8, Rdi, VM_OFF_NURSERY_START as i32);
    x.cmp_rm32(R8, Rdi, VM_OFF_NURSERY_SIZE as i32);
    x.jcc(Cc::Ae, miss);
    for j in 0..i {
        x.cmp_rm32(Rcx, Rsp, -16 * (j + 1) + 8);
        x.jcc(Cc::E, miss);
    }
    x.mov_rm32(R11, Rax, 4);
    x.cmp_rm_sib(false, R11, Rdx, Rcx, 4);
    if grow {
        growth::full(x, miss);
    } else {
        x.jcc(Cc::Ae, miss);
    }
    x.mov_mr64(Rsp, stack, Rax);
    x.mov_mr32(Rsp, stack + 8, Rcx);
    x.mov_mr32(Rsp, stack + 12, R11);
}

fn own(x: &mut X64Asm<'_>, miss: Label, e: PicEntry) {
    let kind = e.kind_epoch & 255;
    x.cmp8_mi_sib(Rdx, Rax, 0, CELL_OBJECT);
    x.jcc(Cc::Ne, miss);
    x.lea_sib(Rax, Rdx, Rax, 1, 0);
    x.cmp32_mi(Rax, 4, e.shape_id as i32);
    x.jcc(Cc::Ne, miss);
    x.movzx_rm16(Rcx, Rax, 2);
    let disp = if kind == PIC_OWN_INLINE {
        x.cmp32_ri(Rcx, e.slot as i32);
        x.jcc(Cc::Be, miss);
        OBJ_OFF_SLOTS
    } else {
        x.cmp32_ri(Rcx, e.aux_u32 as i32);
        x.jcc(Cc::Ne, miss);
        x.mov_rm32(Rax, Rax, OBJ_OFF_OVERFLOW as i32);
        x.test32_rr(Rax, Rax);
        x.jcc(Cc::E, miss);
        x.lea_sib(Rax, Rdx, Rax, 1, 0);
        x.cmp32_mi(Rax, SVA_OFF_LEN as i32, e.slot as i32);
        x.jcc(Cc::Be, miss);
        SVA_OFF_DATA
    };
    x.mov_rm32(Rax, Rax, disp as i32 + 4 * e.slot as i32);
}

#[test]
fn parent_step_keeps_append_order_and_saved_returns() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_value::Value;
    use ibex_vm::{RunOutcome, VmConfig};
    let src = r#"
        function Bin(){ this.data=[]; }
        Bin.prototype.insert=function(v){ this.data.push(v); };
        function Holder(){ this.bin=new Bin; }
        Holder.prototype.send=function(v){ this.bin.insert(v); };
        function Base(v){ this.v=v; }
        function Parent(a,b,v){
            Parent.base.call(this,v);
            this.left=a;
            this.right=b;
            this.mark=Flags.initial;
            this.start();
        }
        function Item(a,b,v,x,y){
            this.extra=Flags.initial;
            this.x=x;
            this.y=y;
            Item.base.call(this,a,b,v);
        }
        function make(a,b,v){
            let t=0; for(let i=0;i<2;++i)t+=i;
            return new Item(a,b,v,x,y);
        }
        Parent.base=Base; Item.base=Parent;
        var Flags={initial:3}, a=new Holder, b=new Holder, x=new Holder, y=new Holder;
        var calls=0, sum=0;
        function Watch(){}
        // The loop makes this terminal eligible for a compiled entry.
        Watch.prototype.observe=function(v){
            let t=0; for(let i=0;i<2;++i)t+=i;
            ++calls;
            sum+=v.mark+t;
            if(v.mark<0)throw v;
        };
        var watch=new Watch;
        Item.prototype.start=function(){ this.visit(); watch.observe(this); };
        function Prior(){}
        Item.prototype.visit=function(){
            Prior.prototype.enter.call(this);
            this.x.send(this);
            this.y.send(this);
        };
        Prior.prototype.enter=function(){
            this.left.send(this); this.right.send(this); this.mark=Flags.initial;
        };
        for(let i=0;i<480;i++){
            Flags.initial=i;
            let v=make(a,b,Flags);
            if(v.mark!==i || v.extra!==i || a.bin.data[i]!==v || b.bin.data[i]!==v
                || x.bin.data[i]!==v || y.bin.data[i]!==v)throw 1;
        }
        let old=x.bin;
        x.bin=a.bin;
        let v=make(a,b,Flags);
        if(a.bin.data[480]!==v || a.bin.data[481]!==v)throw 2;
        x.bin=old;
        Flags.initial=-7;
        try{make(a,b,Flags);throw 3;}catch(e){
            if(e!==y.bin.data[481] || e!==a.bin.data[482] || e.v!==Flags || e.mark!==-7)throw 4;
        }
        Prior.prototype.enter=function(){this.x=b;this.mark=9;};
        let swap=make(a,b,Flags);
        if(swap.mark!==9 || b.bin.data[482]!==swap || old.data.length!==481)throw 5;
        Watch.prototype.observe=function(v){ throw v; };
        try{make(a,b,Flags);throw 6;}catch(e){if(e!==b.bin.data[483])throw 7;}
        if(sum!==115924)throw 8;
        globalThis.count=calls;
    "#;
    for trailing in [false, true] {
        let src = if trailing {
            src.replace("this.start();", "this.start();++calls;")
        } else {
            src.into()
        };
        let bc = compile_source(
            &src,
            &CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let run = |jit, fuel_budget| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                max_frames: 10,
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
            assert_eq!(
                vm.get_global("count"),
                Value::from_f64(if trailing { 965. } else { 483. })
            );
            let enabled = jit
                && !trailing
                && vm.state.gc_stress == 0
                && vm.state.train_parent.is_some()
                && vm.state.use_parent_links != 0
                && [
                    "PARENT_CALL",
                    "PARENT_FIELDS",
                    "PARENT_METHOD",
                    "PARENT_PROBE",
                    "PARENT_STEP",
                    "SUPER_PREFIX",
                    "APPEND_RETURN",
                    "APPEND_LEAF",
                    "PAIR_APPEND",
                    "RETURN_APPEND",
                    "APPEND_SHAPE",
                ]
                .iter()
                .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none());
            assert_eq!(vm.state.parent_warm.contains(&254), enabled);
            (vm.fuel_spent(), stops)
        };
        let full = run(false, u64::MAX);
        assert_eq!(run(true, u64::MAX), full);
        let budget = full.0 - 100;
        assert_eq!(run(true, budget), run(false, budget));
    }
}

#[test]
fn parent_visit_rolls_back_before_a_callback_or_pause() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, VmConfig};
    let src = r#"
          function Score(v) {this.v=v}
          Score.better=function(a,b){return a.v>b.v};
          Score.pick=function(a,b){return this.better(a,b)?a:b};
          var modes={active:1, off:0};
          function Pair(a,b){this.score=new Score(3);this.a=a;this.b=b;this.mode=1}
          Pair.prototype.source=function(){return this.mode==modes.active?this.a:this.b};
          Pair.prototype.target=function(){return this.mode==modes.active?this.b:this.a};
          Pair.prototype.copy=function(){this.target().value=this.source().value};
          Pair.prototype.refresh=function(){
              var from=this.source(), to=this.target();
              to.score=Score.pick(this.score,from.score);
              to.ok=from.ok;
              if(to.ok)this.copy();
          };
          var make=Array; function Queue(){this.items=new make()}
          Queue.prototype.add=function(x){this.items.push(x)};Queue.prototype.size=function(){return this.items.length};
          Queue.prototype.take=function(){return this.items.pop()};
          Queue.prototype.at=function(i){return this.items[i]};
          function Other(item){this.item=item;this.score=new Score(11)}
          Other.prototype.skip=function(){return true};
          Other.prototype.done=function(){};
          Other.prototype.refresh=function(){
              this.item.score=this.score;
              this.item.ok=!this.skip();
              if(this.item.ok)this.done();
          };
          Other.prototype.target=function(){return this.item};
          Other.prototype=Object.create(Other.prototype); Pair.prototype=Object.create(Pair.prototype);
          var limits={off:0};
          function Member(n){this.state=n}
          Member.prototype.active=function(){return this.state!=limits.off};
          function Filter(){this.n=0}
          Filter.prototype.step=function(){return ++this.n};
          Filter.prototype.apply=function(c){var n=this.step();var d=c.adjust(n);while(d!=null)d=d.adjust(n)};
          Filter.prototype.a1=0; Filter.prototype.a2=0; Filter.prototype.a3=0;
          Filter.prototype.a4=0; Filter.prototype.a5=0; Filter.prototype.a6=0;
          Filter.prototype.a7=0; Filter.prototype.a8=0; Filter.prototype.a9=0;
          Filter.prototype.a10=0; Filter.prototype.a11=0; Filter.prototype.a12=0;
          Filter.prototype.visit=function(arg,out){
              var excluded=arg.skip,list=arg.queue;
              for(var i=0;i<list.size();i++){
                  var item=list.at(i);
                  if(item!=excluded && item.active()) out.hits++;
              }
          };
          Filter.prototype.reject=function(){};
          Filter.prototype.walk=function (x,n){
              var q=new Queue();
              q.add(x);
              while(q.size()>0) {
                  var item=q.take();
                  if(item.target().value==n) {this.reject(x); return false;}
                  item.refresh();
                  this.visit(item.target(),q);
              }
              return true;
          };
          function Item(n) {
              this.value=n; this.skip=null; this.queue=new Queue();
              this.stamp=0;
              this.score=new Score(n); this.ok=true;
          }
          var a=new Item(11), b=new Item(2), pair=new Pair(a,b), other=new Other(a), f=new Filter();
          b.skip=pair; b.queue.add(pair); a.queue.add(a.skip);
          var log=0;
          Object.getPrototypeOf(Pair.prototype).prepare=function(n){
              if(this.a.stamp==n){ this.mode=modes.off; return; }
              if(Score.better(this.a.score,this.b.score)){
                  this.mode=modes.off;
              }else{
                  this.mode=Score.better(this.b.score,this.score)?modes.active:modes.off;
              }
          };
          Object.getPrototypeOf(Pair.prototype).invalidate=function(){this.mode=modes.off};
          Object.getPrototypeOf(Pair.prototype).ready=function(){return this.mode!=modes.off};
          Object.getPrototypeOf(Pair.prototype).set=function(n){this.source().stamp=n}
          Object.getPrototypeOf(Pair.prototype).adjust=function(n){
              this.prepare(n);
              if(!this.ready()){log++;return null;}
              this.set(n);
              var out=this.target();
              var old=out.skip; if(old!=null)old.invalidate();
              out.skip=this;
              if(!f.walk(this,n))print(n);
              out.stamp=n;
              return old;
          };
          Item.prototype.send=function(v){this.queue.add(v)};
          Pair.prototype.start=function(){this.visit();f.apply(this)};
          Pair.prototype.visit=function(){this.a.send(this);this.b.send(this);this.mode=modes.off};
          function Base(v){this.score=v}
          function Parent(a,b,v){
            Parent.base.call(this,v);
            this.a=a;
            this.b=b;
            this.mode=modes.off;
            this.start();
          }
          function Child(a,b,v){Child.base.call(this,a,b,v)}
          Child.base=Parent;Parent.base=Base;
          Child.prototype=Pair.prototype;
          function makeChild(a,b,v){
            let t=0; for(let i=0;i<2;++i)t+=i;
            return new Child(a,b,v);
          }
          for(var i=0;i<10;i++) f.walk(i&1?other:pair,0);
          var v=new Score(3);
          var alt={adjust(n){return null}};
          for(var i=0;i<30;i++){
             b.skip=alt; alt.invalidate=function(){};
             f.apply(pair);
          }
          var xs=[],ys=[];
          // Give each list distinct, empty backing with room to append.
          for(var i=0;i<641;i++){
              xs[i]=new Item(1);ys[i]=new Item(9);a=xs[i];b=ys[i];
              a.queue.items.push(a);a.queue.items.pop();
              b.queue.items.push(b);b.queue.items.pop();
          }
          var total=0;
          for(var i=0;i<640;i++){
            a=xs[i];b=ys[i];
            var x=makeChild(a,b,v);
            total+=b.value+x.mode+a.stamp+b.stamp;
          }
          a=xs[i];b=ys[i];
          // CHANGE
          var caught=0;
          try { x=makeChild(a,b,v); } catch(e) { caught=1; }
          if(total!==449920)throw 1;
          globalThis.answer=f.n+a.stamp+b.stamp+b.value+a.queue.items.length+b.queue.items.length
              +(b.skip===x?10:0)+caught*100;
    "#;
    // A replacement in the middle of the same constructor loop mutates a
    // global on an unchanged shape. The last call must observe the rebind.
    const SERIES: &str = r#"
          function many(node,v){
            var x,t=0;
            for(var i=0;i<3;++i){
              x=new node.cls(node.a,node.b,v);
              node=node.next;
              t+=i;
            }
            return x;
          }
          function replace(){Queue=function(){throw 91}}
          var prior=Queue, errors=0;
          for(var j=0;j<90;++j){
            var head=null;
            for(var k=0;k<3;++k){
              var l=new Item(1),r=new Item(9);
              l.queue.items.push(l);l.queue.items.pop();
              r.queue.items.push(r);r.queue.items.pop();
              head={a:l,b:r,cls:Child,next:head};
            }
            if(j==89)head.next.cls=replace;
            try{many(head,v)}catch(e){if(e!==91)throw e;errors++}
          }
          Queue=prior;
          if(errors!==1)throw 30;
    "#;
    // Force a paid repeat before the replacement, then require the
    // following visit to see each shape-preserving method write.
    let rebind = SERIES
        .replace("i<3;++i", "i<4;++i")
        .replace("k<3;++k", "k<4;++k")
        .replace("head.next.cls=replace", "head.next.next.cls=replace");
    // The second row reaches refresh with a non-boolean flag. Keep the
    // first row, retry the second once and finish the third as usual.
    let retry = SERIES
        .replace("head.next.cls=replace", "head.next.a.ok=null")
        .replace(
            "if(errors!==1)throw 30;",
            r#"
          var left=head.next.a, right=head.next.b;
          if(errors!==0 || left.stamp!==f.n-1 || right.stamp!==f.n-1 ||
             left.queue.items.length!==1 || right.queue.items.length!==1 ||
             right.value!==9 || right.ok!==null || right.skip!==left.queue.items[0] ||
             right.skip!==right.queue.items[0])throw 31;
        "#,
        );
    // The third visit changes the same closure's prototype. The fourth
    // must resolve it again before entering the constructor.
    let prototype = rebind
        .replace("var prior=Queue", "var prior=Child.prototype")
        .replace(
            "Queue=function(){throw 91}",
            "Child.prototype={start(){throw 91}}",
        )
        .replace("Queue=prior", "Child.prototype=prior");
    // A primitive can decline the generated prefix after the outer
    // entry tick. Retain the guest frame for the eventual throw.
    let primitive = rebind
        .replace("head.next.next.cls=replace", "head.next.next.a=0")
        .replace("if(e!==91)throw e;errors++", "errors++");
    // A private third visit commits the prefix but cannot reserve
    // the frozen second list. Restore the original constructor inputs
    // and saved return PC before the first append and eventual throw.
    let partial = SERIES
        .replace(
            "head.next.cls=replace",
            "Object.freeze(head.next.next.b.queue.items)",
        )
        .replace("if(e!==91)throw e;errors++", "errors++")
        .replace(
            "if(errors!==1)throw 30;",
            r#"
          var end=head.next.next, items=end.a.queue.items;
          if(errors!==1 || items.length!==1 || end.b.queue.items.length!==0 ||
             items[0].a!==end.a || items[0].b!==end.b || items[0].score!==v)throw 32;
        "#,
        );
    // Alternate exact closure proofs. The third call must select the
    // older record. The final null argument forces a charged fallback.
    let dual = SERIES
        .replace("function many", "function Twin(a,b,v){Twin.base.call(this,a,b,v)} Twin.base=Parent;Twin.prototype=Pair.prototype;function many")
        .replace("cls:Child", "cls:k%2?Twin:Child")
        .replace("i<3;++i", "i<5;++i")
        .replace("k<3;++k", "k<5;++k")
        .replace("j<90;", "j<260;")
        .replace("if(j==89)head.next.cls=replace;", "if(j==259)head.next.next.next.next.b=null;")
        .replace("if(e!==91)throw e;errors++", "errors++");
    // Observe the actual fresh receiver on a completed private return.
    // The final pair must be published once and point at that receiver.
    let fresh = SERIES
        .replace("if(j==89)head.next.cls=replace;", "")
        .replace("try{many(head,v)}", "try{var last=many(head,v)}")
        .replace(
            "if(errors!==1)throw 30;",
            r#"
          var end=head.next.next, left=end.a.queue.items, right=end.b.queue.items;
          if(errors!==0 || Object.getPrototypeOf(last)!==Pair.prototype ||
             last.a!==end.a || last.b!==end.b || last.score!==v ||
             left.length!==1 || right.length!==1 || left[0]!==last || right[0]!==last ||
             head.next.a.queue.items[0]===last)throw 33;
        "#,
        );
    for change in [
        &fresh,
        &dual,
        &partial,
        SERIES,
        &retry,
        &prototype,
        &primitive,
        &rebind.replace("Queue", "Child.base"),
        &rebind.replace("Queue", "Score.better"),
        &rebind.replace("Queue", "Score.pick"),
        &rebind.replace("Queue", "Filter.prototype.visit"),
        &rebind.replace("Queue", "Pair.prototype.start"),
        &rebind.replace("Queue", "Item.prototype.send"),
        "",
        "f.n=268435455",
        "a.stamp=f.n+1",
        "b.value=f.n+1",
        "a.ok=null",
        "a.queue=b.queue",
        "a.queue.items=b.queue.items",
        "a.queue.items.push(b,b,b,b)",
        "a.queue.items.push(b,b,b,b);b.queue.items.push(a,a,a,a)",
        "a.queue.items.push(b,b,b,b);Object.freeze(b.queue.items)",
        "Object.freeze(b.queue.items)",
        "Object.defineProperty(b,'score',{get(){throw 91}})",
        "b.skip=alt",
        "Object.freeze(a)",
        "Score.pick=function(){throw 3}",
        "Filter.prototype.step=function(){return this.n+=2}",
        "Queue.prototype.size=function(){throw 2}",
        "Filter.prototype.visit=function(){throw 4}",
    ] {
        let bc = compile_source(
            &src.replace("// CHANGE", change),
            &CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let run = |jit, fuel_budget, max_frames| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                max_frames,
                fuel_budget,
                ..VmConfig::default()
            })
            .unwrap();
            if jit {
                install_runtime_jit(&mut vm, CompileConfig::default(), 32);
            }
            let mut result = vm.run_module_stepped(bc.clone()).unwrap();
            let mut pauses = vec![];
            while matches!(result, RunOutcome::OutOfFuel) {
                pauses.push(vm.fuel_spent());
                result = vm.resume_with_fuel(1).unwrap();
            }
            let series = change.contains("function many(");
            if jit
                && (change.is_empty() || series)
                && max_frames == 32
                && fuel_budget == u64::MAX
                && vm.state.gc_stress == 0
                && vm.state.train_parent.is_some()
                && !std::env::vars_os()
                    .any(|(k, _)| k.to_string_lossy().starts_with("IBEX_JIT_NO_"))
            {
                assert!(
                    vm.state
                        .parent_warm
                        .contains(if series { &251 } else { &253 }),
                    "{:?}",
                    vm.state.parent_warm
                );
            }
            (vm.fuel_spent(), vm.get_global("answer"), pauses)
        };
        let full = run(false, u64::MAX, 32);
        assert_eq!(run(true, u64::MAX, 32), full, "{change}");
        if change.is_empty()
            || [
                SERIES, &retry, &prototype, &primitive, &dual, &partial, &fresh,
            ]
            .contains(&change)
        {
            assert_eq!(run(true, u64::MAX, 12), run(false, u64::MAX, 12));
            let fuel = full.0 - 88;
            assert_eq!(run(true, fuel, 32), run(false, fuel, 32));
        }
    }
}

#[test]
fn recent_pair_rechecks_links_length_and_storage() {
    let mut buf = CodeBuf::new();
    let miss = buf.new_label();
    let mut x = X64Asm::new(&mut buf);
    x.mov_rr(R10, Rsi);
    x.mov_rr(R11, Rcx);
    let path = AppendPath {
        field: 1,
        ..Default::default()
    };
    recent(&mut x, miss, &path, 1, 0);
    recent(&mut x, miss, &path, 2, 1);
    x.mov_rm32(Rax, Rsp, -4);
    x.shl_imm(Rax, 32);
    x.mov_rm32(Rcx, Rsp, -20);
    x.or_rr(Rax, Rcx);
    x.ret();
    x.buf.bind(miss);
    x.mov_ri64(Rax, u64::MAX);
    x.ret();
    let mut engine = JitEngine::new(Default::default());
    let entry = engine.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: this SysV leaf only uses caller-saved registers and 32 red-zone bytes.
    let probe: unsafe extern "C" fn(*const u32, *const u32, *const u32, *const u32) -> u64 =
        unsafe { core::mem::transmute(entry) };
    let mut vm = vec![0u32; (VM_OFF_NURSERY_START.max(VM_OFF_NURSERY_SIZE) + 4) / 4];
    vm[VM_OFF_NURSERY_SIZE / 4] = 1024;
    let mut heap = [0u32; 256];
    let mut rec = [0u32; 16];
    let offsets = [64u32, 320];
    rec[5] = 64;
    rec[6] = 320;
    for (i, o) in offsets.iter().copied().enumerate() {
        let at = o as usize / 4;
        heap[at + 5] = o + 64;
        heap[at + 20] = o + 160;
        heap[at + 43] = o + 128;
        heap[at + 41] = 1 + i as u32;
        heap[at + 33] = 4;
    }
    let call = |vm: &[u32], rec: &[u32], heap: &[u32], pair: &[u32]| {
        // SAFETY: only these two offsets are supplied and their full layouts
        // fit the 1024-byte heap. Invalid links are compared, never followed.
        unsafe { probe(vm.as_ptr(), rec.as_ptr(), heap.as_ptr(), pair.as_ptr()) }
    };
    assert_eq!(call(&vm, &rec, &heap, &offsets), (1u64 << 32) | 2);
    for word in [5, 20, 43, 41, 33] {
        let mut bad = heap;
        bad[80 + word] = if word == 41 { 4 } else { 0 };
        assert_eq!(call(&vm, &rec, &bad, &offsets), u64::MAX);
    }
    vm[VM_OFF_NURSERY_SIZE / 4] = 448;
    assert_eq!(call(&vm, &rec, &heap, &offsets), u64::MAX);
    vm[VM_OFF_NURSERY_SIZE / 4] = 1024;
    rec[6] = 64;
    assert_eq!(call(&vm, &rec, &heap, &offsets), u64::MAX);
    assert_eq!(call(&vm, &rec, &heap, &[64, 64]), u64::MAX);
}
