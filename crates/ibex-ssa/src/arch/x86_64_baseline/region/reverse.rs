//! Copy an array backwards with repeated calls to the built-in push method.
//! Exits after a successful push must preserve the new length and the next index.

use super::*;

// Keep source storage across the non-collecting helpers. A caller
// continuing in native code saves R_FP first and reloads the function
// metadata on the next outer iteration.
const BASE: Gpr = R_FP;
const INDEX_SLOT: i32 = OFF_FM_PTR;

// @ref LLP 0032.003#2.3 — resume at the next uncommitted operation
pub(super) fn compile(
    mut baseline: Baseline<'_>,
    id: u32,
    body: &[DecodedInst],
) -> Option<CompiledCode> {
    let plan = select(baseline.view, body)?;
    baseline.prologue(false, false);
    let pc = plan.exit;
    emit(&mut baseline, id, plan)?;
    X64Asm::new(&mut baseline.buf).mov_ri32(SCR0, pc as i32);
    baseline.finish(id)
}

struct Plan<'a> {
    start: usize,
    exit: usize,
    read: usize,
    call: usize,
    edge: usize,
    i: u8,
    zero: u8,
    cmp: Option<u8>,
    arg: u8,
    dst: u8,
    recv: u8,
    callee: u8,
    atom: u16,
    ic: u8,
    src: u8,
    value: u8,
    receiver: Option<CheckedMove>,
    cells: &'a [DecodedInst],
    allocation: Option<(usize, u16, &'a [DecodedInst])>,
}

// @ref LLP 0032.003#2.3 — retain the receiver saved before a checked
// capture. On equality dispatch the original throw, before the index read.
#[derive(Clone, Copy)]
struct CheckedMove {
    dst: u8,
    src: u8,
    value: u8,
    marker: u8,
    error: usize,
}

impl CheckedMove {
    fn select(copy: Op, check: &[DecodedInst]) -> Option<Self> {
        let Op::Mov { dst, src } = copy else {
            return None;
        };
        let (value, marker) = initialization_guard(check)?;
        Some(Self { dst, src, value, marker, error: check[1].pc })
    }

    fn emit(self, a: &mut X64Asm<'_>, done: Label) {
        let error = resume_at(a, done, self.error);
        a.mov_rm64(SCR0, REGS, offset(self.src));
        a.mov_mr64(REGS, offset(self.dst), SCR0);
        a.mov_rm64(SCR0, REGS, offset(self.value));
        a.mov_rm64(SCR1, REGS, offset(self.marker));
        call_vm_stub(a, JitStubId::StrictEq, Gpr::Rdi);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, error);
    }
}

fn select<'a>(view: ModuleView<'_>, body: &'a [DecodedInst]) -> Option<Plan<'a>> {
    let [init, test, leave, entry, rest @ .., push, dec, back] = body else {
        return None;
    };
    let (method, build, receiver) = if matches!(entry.op, Op::Mov { .. }) {
        let (method, check) = rest.split_first()?;
        let save = CheckedMove::select(entry.op, check)?;
        (method, &check[2..], Some(save))
    } else {
        (entry, rest, None)
    };
    let (i, zero, cmp, target) = match (init.op, test.op) {
        (Op::LoadZero(r), Op::JLeN { a, b, target }) if a == r => (b, r, None, target),
        (Op::Ge { dst, a, b }, Op::JTrue { cond, target }) if dst == cond => {
            (a, b, Some(dst), target)
        }
        _ => return None,
    };
    let (
        Op::GetById {
            dst: callee,
            obj: recv,
            atom,
            ic,
        },
        Op::CallThis1 {
            dst,
            callee: m,
            this_r,
            a0: arg,
        },
        Op::AddI8N {
            dst: inc,
            src: from,
            imm: -1,
        },
    ) = (method.op, push.op, dec.op)
    else {
        return None;
    };
    if target != entry.pc
        || m != callee
        || this_r != recv
        || inc != i
        || from != i
        || !matches!(leave.op, Op::Jmp { .. } | Op::Jmp32 { .. })
        || view.string_to_rust(u32::from(atom))? != "push"
        || !matches!(back.op, Op::Jmp { target } | Op::Jmp32 { target } if target == init.pc)
    {
        return None;
    }

    let (cells, rest) = build.split_at(
        build
            .iter()
            .position(|d| !matches!(d.op, Op::LoadCell { .. }))?,
    );
    let [element, record @ ..] = rest else {
        return None;
    };
    let Op::GetByVal {
        dst: value,
        obj: src,
        key,
    } = element.op
    else {
        return None;
    };
    if key != i {
        return None;
    }
    let mut regs = RegSet::EMPTY;
    for r in [zero, i, callee, recv, arg, dst] {
        if regs.contains(r) {
            return None;
        }
        regs.insert(r);
    }
    // With a computed limit, require the boolean and push result to
    // share a temporary. The comparison overwrites it on every iteration.
    if cmp.is_some_and(|r| r != dst) {
        return None;
    }
    let allocation = if let [new, stores @ ..] = record {
        let Op::NewObjectWithBuffer { dst: obj, tid } = new.op else {
            return None;
        };
        if obj != arg
            || !stores
                .iter()
                .all(|d| matches!(d.op, Op::PutOwnBySlot { obj, .. } if obj == arg))
            || regs.contains(value)
            || std::env::var_os("IBEX_JIT_NO_PUSH_RECORDS").is_some()
        {
            return None;
        }
        regs.insert(value);
        Some((new.pc, tid, stores))
    } else {
        if value != arg || !cells.is_empty() || cmp.is_some() {
            return None;
        }
        None
    };
    if regs.contains(src) {
        return None;
    }
    // The saved receiver, value and marker are invariant throughout this
    // dense push loop. No guest call or moving collection can intervene.
    if let Some(save) = receiver
        && (save.dst != recv
            || !cells.is_empty()
            || allocation.is_none()
            || [save.src, save.value, save.marker].iter().any(|&r| regs.contains(r)))
    {
        return None;
    }
    for d in cells {
        let Op::LoadCell { dst, .. } = d.op else {
            return None;
        };
        if regs.contains(dst) {
            return None;
        }
        regs.insert(dst);
    }
    if cells
        .iter()
        .any(|d| matches!(d.op, Op::LoadCell { cell, .. } if regs.contains(cell)))
    {
        return None;
    }

    Some(Plan {
        start: init.pc,
        exit: leave.pc,
        read: element.pc,
        call: push.pc,
        edge: back.pc,
        i,
        zero,
        cmp,
        arg,
        dst,
        recv,
        callee,
        atom,
        ic,
        src,
        value,
        receiver,
        cells,
        allocation,
    })
}

fn emit(baseline: &mut Baseline<'_>, id: u32, plan: Plan<'_>) -> Option<()> {
    let Plan {
        i,
        zero,
        cmp,
        arg,
        dst,
        recv,
        callee,
        atom,
        ic,
        src,
        value,
        receiver,
        cells,
        allocation,
        ..
    } = plan;
    let mut a = X64Asm::new(&mut baseline.buf);
    let start = resume_at(&mut a, baseline.done, plan.start);
    let finished = a.buf.new_label();
    let hole = resume_at(&mut a, baseline.done, plan.read);
    let miss = resume_at(&mut a, baseline.done, plan.call);
    let refill = resume_at(&mut a, baseline.done, plan.edge);
    let head = a.buf.new_label();

    // A computed lower bound must be numeric +0. Other values, including
    // objects with conversion hooks, go back to the original comparison.
    if cmp.is_some() {
        a.mov_rm64(SCR0, REGS, offset(zero));
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, start);
    } else {
        a.xor32_rr(SCR0, SCR0);
        a.mov_mr64(REGS, offset(zero), SCR0);
    }
    a.mov_rm64(SCR0, REGS, offset(i));
    a.mov_ri64(SCR1, (-1.0f64).to_bits());
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::E, finished);
    guard_index(&mut a, start);
    // Probe the original receiver before committing any temporary. A miss
    // here can still replay the comparison and any guest method getter.
    let original = receiver.map_or(recv, |save| save.src);
    array(&mut a, original, start);
    if cells.is_empty() {
        a.mov_rm64(Gpr::Rdx, REGS, offset(original));
        a.mov_rm64(SCR0, REGS, offset(src));
        a.cmp_rr(SCR0, Gpr::Rdx);
        a.jcc(Cc::E, start);
    }
    a.mov_mr32(Gpr::Rbp, INDEX_SLOT, INDEX);
    forward::array_method(
        &mut a,
        (baseline.vm, baseline.module, id),
        original,
        atom,
        ic,
        BuiltinId::ArrayPush,
        start,
    )?;
    guard_native_fn(&mut a, BuiltinId::ArrayPush as u32, start);
    a.mov_mr64(REGS, offset(callee), SCR0);
    if let Some(r) = cmp {
        a.mov_ri64(SCR0, VAL_ETAG_TRUE);
        a.mov_mr64(REGS, offset(r), SCR0);
    }
    if let Some(save) = receiver {
        save.emit(&mut a, baseline.done);
    }
    // The guarded native method neither calls JS nor changes captured cells.
    for d in cells {
        let Op::LoadCell { dst, cell } = d.op else {
            return None;
        };
        let retry = resume_at(&mut a, baseline.done, d.pc);
        read_cell(&mut a, REGS, cell, retry);
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
    a.mov_rm32(INDEX, Gpr::Rbp, INDEX_SLOT);
    a.mov32_rr(LIMIT, INDEX);
    a.add_ri32(LIMIT, 1);
    storage(&mut a, src, LIMIT, BASE, hole);
    if !cells.is_empty() {
        a.mov_rm64(SCR1, REGS, offset(recv));
        a.mov_rm64(SCR0, REGS, offset(src));
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::E, hole);
    }

    let scalar = a.buf.new_label();
    let pushed = a.buf.new_label();
    a.buf.bind(head);
    if allocation.is_none() {
        copy_run(&mut a, recv, i, arg, dst, scalar);
    }
    a.test32_rr(INDEX, INDEX);
    a.jcc(Cc::L, finished);
    if let Some(r) = cmp {
        a.mov_ri64(SCR0, VAL_ETAG_TRUE);
        a.mov_mr64(REGS, offset(r), SCR0);
    }
    if allocation.is_none() {
        a.buf.bind(scalar);
    }
    a.mov_rm32_sib(SCR0, BASE, INDEX, 4, 0);
    unpack(&mut a, hole);
    a.mov_mr64(REGS, offset(value), SCR0);
    if let Some((pc, tid, stores)) = allocation {
        let retry = resume_at(&mut a, baseline.done, pc);
        crate::arch::x86_64_mem::allocate_from_template(&mut a, tid, retry);
        a.mov_mr64(REGS, offset(arg), SCR0);
        for d in stores {
            let Op::PutOwnBySlot { obj, slot, val } = d.op else {
                return None;
            };
            let retry = resume_at(&mut a, baseline.done, d.pc);
            store_fresh_slot(&mut a, obj, slot, val, retry, Some(slot), true);
        }
        // The freshly allocated argument is already a packed object offset.
        destination(&mut a, recv, scalar);
        a.cmp32_rr(LEN, CAP);
        a.jcc(Cc::Ae, scalar);
        a.mov_rm32(SCR0, REGS, offset(arg));
        a.mov_mr32_sib(DATA, LEN, 4, SVA_OFF_DATA as i32, SCR0);
        a.add_ri32(LEN, 1);
        a.mov_mr32(ARRAY, 4, LEN);
        a.mov_mr32(DATA, SVA_OFF_LEN as i32, LEN);
        a.cvtsi2sd_r32(F_SCR0, LEN);
        a.movq_gpr_xmm(SCR0, F_SCR0);
        a.jmp(pushed);
        a.buf.bind(scalar);
    }
    call_native_fast(&mut a, BuiltinId::ArrayPush as u32, recv, &[arg]);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.buf.bind(pushed);
    a.mov_mr64(REGS, offset(dst), SCR0);

    a.mov_rm32(INDEX, Gpr::Rbp, INDEX_SLOT);
    a.sub_ri32(INDEX, 1);
    store_index(&mut a, i);
    charge_backedge(&mut a, refill);
    a.test32_rr(INDEX, INDEX);
    a.jcc(Cc::Ge, head);
    a.buf.bind(finished);
    if let Some(r) = cmp {
        a.mov_ri64(SCR0, VAL_ETAG_FALSE);
        a.mov_mr64(REGS, offset(r), SCR0);
    }
    Some(())
}

fn store_index(a: &mut X64Asm<'_>, i: u8) {
    a.mov_mr32(Gpr::Rbp, INDEX_SLOT, INDEX);
    a.cvtsi2sd_r32(F_SCR0, INDEX);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.mov_mr64(REGS, offset(i), SCR0);
}

const ARRAY: Gpr = Gpr::R9;
const DATA: Gpr = Gpr::Rcx;
const CAP: Gpr = Gpr::R10;
const LEN: Gpr = Gpr::Rdi;

// @ref LLP 0007.017#2.4 — growth and writes to older storage use the helper.
fn destination(a: &mut X64Asm<'_>, recv: u8, scalar: Label) {
    a.mov_rm32(ARRAY, REGS, offset(recv));
    a.add_rr(ARRAY, R_CAGE);
    a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PUSH_CLEAN_EPOCH as i32);
    a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, scalar);
    a.mov_rm32(SCR0, ARRAY, ARR_OFF_PROTO as i32);
    a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, scalar);
    a.mov_rm32(SCR0, ARRAY, 0);
    a.test32_ri(SCR0, C_FLAG_FROZEN);
    a.jcc(Cc::Ne, scalar);
    a.shr32_imm(SCR0, 16);
    a.cmp32_ri(SCR0, ElementsKind::PackedValues as i32);
    a.jcc(Cc::Ne, scalar);
    a.mov_rm32(DATA, ARRAY, ARR_OFF_STORAGE as i32);
    a.test32_rr(DATA, DATA);
    a.jcc(Cc::E, scalar);
    a.mov32_rr(SCR0, DATA);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
    a.sub32_rr(SCR0, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, scalar);
    a.add_rr(DATA, R_CAGE);
    a.mov_rm32(CAP, DATA, 4);
    a.test32_rr(CAP, CAP);
    a.jcc(Cc::L, scalar);
    a.mov_rm32(LEN, ARRAY, 4);
}

// @ref LLP 0032.003#2.3 — the input can be any value or receiver.
// Decline before the first write. The ordinary push can then handle
// growth, barriers, non-arrays or an indexed setter.
pub(in super::super) fn push_value(a: &mut X64Asm<'_>, recv: u8, arg: u8, slow: Label) {
    array(a, recv, slow);
    destination(a, recv, slow);
    a.cmp32_rr(LEN, CAP);
    a.jcc(Cc::Ae, slow);
    a.mov_rm64(SCR0, REGS, offset(arg));
    call_vm_stub(a, JitStubId::PackSv, SCR1);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, slow);
    a.mov_mr32_sib(DATA, LEN, 4, SVA_OFF_DATA as i32, SCR0);
    a.add_ri32(LEN, 1);
    a.mov_mr32(ARRAY, 4, LEN);
    a.mov_mr32(DATA, SVA_OFF_LEN as i32, LEN);
    a.cvtsi2sd_r32(F_SCR0, LEN);
    a.movq_gpr_xmm(SCR0, F_SCR0);
}

// @ref LLP 0032.003#2.3 — the forward loop in a recursive walk often
// receives an empty or singleton array. Keep every other case at GetLength.
pub(in super::super) fn push_one(
    a: &mut X64Asm<'_>,
    (vm, module, id): (&Vm, u32, u32),
    code: &[DecodedInst],
    pos: usize,
    labels: &[Label],
) -> Option<()> {
    use Op::*;
    let [len, test, leave, method, value, call, inc, back, ..] = code.get(pos..)? else {
        return None;
    };
    let GetLength { dst: n, obj: src } = len.op else {
        return None;
    };
    let (JLess { a: i, b, target } | JLessN { a: i, b, target }) = test.op else {
        return None;
    };
    let Jmp { target: after } = leave.op else {
        return None;
    };
    let GetById {
        dst: callee,
        obj: recv,
        atom,
        ic,
    } = method.op
    else {
        return None;
    };
    let GetByVal { dst: arg, obj, key } = value.op else {
        return None;
    };
    let CallThis1 {
        dst,
        callee: fun,
        this_r,
        a0,
    } = call.op
    else {
        return None;
    };
    if b != n
        || target != method.pc
        || after <= back.pc
        || obj != src
        || key != i
        || fun != callee
        || this_r != recv
        || a0 != arg
        || inc.op
            != (AddI8N {
                dst: i,
                src: i,
                imm: 1,
            })
        || back.op != (Jmp { target: len.pc })
        || std::env::var_os("IBEX_JIT_NO_SINGLE_PUSH").is_some()
    {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let meta = view.function_meta(id)?;
    if meta.exc_count != 0 || meta.flags != 0 || view.string_to_rust(u32::from(atom))? != "push" {
        return None;
    }
    let slot = forward::ObjectSlot::prototype(vm, module, id, ic, BuiltinId::ArrayPush)?;
    let live = ibex_aot::analyze::analyze_function(&view, id)
        .ok()?
        .live_in_at_pc(after);
    let mut seen = RegSet::EMPTY;
    for r in [src, recv, n, i, callee, arg, dst] {
        if seen.contains(r) || (r != src && r != recv && live.contains(r)) {
            return None;
        }
        seen.insert(r);
    }
    let done = labels[code.binary_search_by_key(&after, |d| d.pc).ok()?];
    let slow = a.buf.new_label();
    a.mov_rm64(SCR0, REGS, offset(i));
    a.test_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, slow);
    array(a, src, slow);
    a.cmp32_ri(SCR2, 1);
    a.jcc(Cc::B, done);
    a.jcc(Cc::Ne, slow);
    a.mov_ri32(SCR3, 1);
    let item = Gpr::R8;
    values(a, SCR3, item, slow);
    a.mov_rm32(item, item, 0);
    a.cmp32_ri(item, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, slow);
    a.mov32_rr(SCR1, item);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
    a.jcc(Cc::E, slow);
    array(a, recv, slow);
    a.mov_rm32(SCR1, REGS, offset(src));
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::E, slow);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_PROPS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, slow);
    // The destination check below requires the direct intrinsic prototype.
    // Re-read its slot in case the method changed without changing shape.
    a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PROTO as i32);
    slot.read(a, slow);
    guard_native_fn(a, BuiltinId::ArrayPush as u32, slow);
    destination(a, recv, slow);
    a.cmp32_rr(LEN, CAP);
    a.jcc(Cc::Ae, slow);
    a.mov_rm32(SCR1, DATA, SVA_OFF_LEN as i32);
    a.cmp32_rr(LEN, SCR1);
    a.jcc(Cc::Ne, slow);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Be, slow);
    // Only the destination and a single backedge debit survive the loop.
    a.sub_ri32(SCR0, 1);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.mov_mr32_sib(DATA, LEN, 4, SVA_OFF_DATA as i32, item);
    a.add_ri32(LEN, 1);
    a.mov_mr32(ARRAY, 4, LEN);
    a.mov_mr32(DATA, SVA_OFF_LEN as i32, LEN);
    a.jmp(done);
    a.buf.bind(slow);
    Some(())
}

fn copy_run(a: &mut X64Asm<'_>, recv: u8, i: u8, arg: u8, dst: u8, scalar: Label) {
    const BUDGET: Gpr = SCR2;
    destination(a, recv, scalar);
    a.mov_rm32(BUDGET, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    let next = a.buf.new_label();
    let commit = a.buf.new_label();
    a.buf.bind(next);
    a.cmp32_rr(LEN, CAP);
    a.jcc(Cc::Ae, commit);
    a.cmp32_ri(BUDGET, 1);
    a.jcc(Cc::Be, commit);
    a.mov_rm32_sib(SCR0, BASE, INDEX, 4, 0);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, commit);
    // A boxed number can allocate when repacked. Keep its original
    // allocation and GC opportunity in the normal push path.
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
    a.jcc(Cc::E, commit);
    a.mov_mr32_sib(DATA, LEN, 4, SVA_OFF_DATA as i32, SCR0);
    a.add_ri32(LEN, 1);
    a.sub_ri32(BUDGET, 1);
    a.sub_ri32(INDEX, 1);
    a.jcc(Cc::Ge, next);

    // Publish only completed pushes. If none fit, the element read
    // and push still belong to the scalar path.
    a.buf.bind(commit);
    a.mov_rm32(SCR0, Gpr::Rbp, INDEX_SLOT);
    a.cmp32_rr(SCR0, INDEX);
    a.jcc(Cc::E, scalar);
    a.mov_mr32(ARRAY, 4, LEN);
    a.mov_mr32(DATA, SVA_OFF_LEN as i32, LEN);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, BUDGET);
    store_index(a, i);
    a.cvtsi2sd_r32(F_SCR0, LEN);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.mov_mr64(REGS, offset(dst), SCR0);
    a.mov_rm32_sib(SCR0, BASE, INDEX, 4, 4);
    call_vm_stub(a, JitStubId::UnpackSv, SCR1);
    a.mov_mr64(REGS, offset(arg), SCR0);
}

// @ref LLP 0032.003#2.3 — enter a descending copy directly from a
// selected switch arm, before the first iteration reaches its backedge.
pub(super) struct Case<'a> {
    pub(super) pc: usize,
    test: Option<(u8, u8)>,
    load: Option<Op>,
    bound_receiver: Option<CheckedMove>,
    bound: Option<DecodedInst>,
    length: DecodedInst,
    plan: Plan<'a>,
}

pub(super) fn case<'a>(
    view: ModuleView<'_>,
    code: &'a [DecodedInst],
    pc: usize,
    edge: usize,
) -> Option<Case<'a>> {
    let at = |pc| code.binary_search_by_key(&pc, |d| d.pc).ok();
    let mut pos = at(pc)?;
    let (test, load) = match code[pos].op {
        Op::JStrictNeq { a, b, target } if target > pc => {
            let transfer = code.get(pos + 1)?.op;
            let jump = code.get(pos + 2)?;
            let Op::Jmp { target } = jump.op else {
                return None;
            };
            if target <= jump.pc || !matches!(transfer, Op::Mov { .. }) {
                return None;
            }
            pos = at(target)?;
            (Some((a, b)), Some(transfer))
        }
        op @ Op::LoadCell { .. } => {
            pos += 1;
            (None, Some(op))
        }
        _ => (None, None),
    };
    let mut bound_receiver = None;
    if let Op::Mov { .. } = code.get(pos)?.op {
        let save = CheckedMove::select(code[pos].op, &code[pos + 1..])?;
        pos += 3;
        if !matches!(code.get(pos)?.op, Op::GetByVal { obj, .. } if obj == save.dst) {
            return None;
        }
        bound_receiver = Some(save);
    }
    let mut bound = None;
    if let Op::GetByVal { dst, .. } = code.get(pos)?.op {
        let target = code.get(pos + 3)?.pc;
        if code[pos + 1].op != (Op::JNotNullish { cond: dst, target })
            || code[pos + 2].op != Op::LoadZero(dst)
        {
            return None;
        }
        bound = Some(code[pos]);
        pos += 3;
    }
    let length = *code.get(pos)?;
    let Op::GetLength { dst, .. } = length.op else {
        return None;
    };
    let Op::AddI8N {
        dst: index,
        src,
        imm: -1,
    } = code.get(pos + 1)?.op
    else {
        return None;
    };
    if dst != src {
        return None;
    }
    let start = pos + 2;
    let exit = code.get(start + 2)?.op.jump_target()?;
    let finish = at(exit)?;
    if !(8..=18).contains(&finish.checked_sub(start)?)
        || !matches!(code[finish].op, Op::Jmp { target } | Op::Jmp32 { target } if target == edge && target > exit)
    {
        return None;
    }
    let plan = select(view, &code[start..finish])?;
    if plan.i != index {
        return None;
    }
    Some(Case {
        pc,
        test,
        load,
        bound_receiver,
        bound,
        length,
        plan,
    })
}

impl Case<'_> {
    pub(super) fn emit(self, b: &mut Baseline<'_>, id: u32) -> Option<()> {
        if std::env::var_os("IBEX_JIT_TRACE").is_some() {
            eprintln!(
                "[ibex-jit] reverse arm fn#{id}@{} to {}",
                self.pc, self.plan.start
            );
        }
        let mut a = X64Asm::new(&mut b.buf);
        let retry = resume_at(&mut a, b.done, self.pc);
        // Several cases may share this target. Recheck which source
        // to use before committing the fallthrough move.
        if let Some((x, y)) = self.test {
            a.mov_rm64(SCR0, REGS, offset(x));
            a.mov_rm64(SCR1, REGS, offset(y));
            call_vm_stub(&mut a, JitStubId::StrictEq, Gpr::Rdi);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, retry);
        }
        match self.load {
            Some(Op::Mov { dst, src }) => {
                a.mov_rm64(SCR0, REGS, offset(src));
                a.mov_mr64(REGS, offset(dst), SCR0);
            }
            Some(Op::LoadCell { dst, cell }) => {
                read_cell(&mut a, REGS, cell, retry);
                a.mov_mr64(REGS, offset(dst), SCR0);
            }
            Some(_) => return None,
            None => {}
        }
        if let Some(save) = self.bound_receiver {
            save.emit(&mut a, b.done);
        }
        // A computed lower bound may default to zero. A miss at the
        // indexed read precedes any getter or key conversion.
        if let Some(read) = self.bound {
            let Op::GetByVal { dst, obj, key } = read.op else {
                return None;
            };
            let miss = resume_at(&mut a, b.done, read.pc);
            leaf::compact_index(&mut a, REGS, obj, key, miss);
            let zero = a.buf.new_label();
            let store = a.buf.new_label();
            a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::E, zero);
            a.mov_ri64(SCR1, VAL_ETAG_NULL);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, store);
            a.buf.bind(zero);
            a.xor32_rr(SCR0, SCR0);
            a.buf.bind(store);
            a.mov_mr64(REGS, offset(dst), SCR0);
        }
        let miss = resume_at(&mut a, b.done, self.length.pc);
        let Op::GetLength { dst, obj } = self.length.op else {
            return None;
        };
        array(&mut a, obj, miss);
        // A u32 length and its predecessor are exact JS numbers.
        a.cvtsi2sd_r64(F_SCR0, SCR2);
        a.movq_gpr_xmm(SCR0, F_SCR0);
        a.mov_mr64(REGS, offset(dst), SCR0);
        a.add_ri32(SCR2, -1);
        a.cvtsi2sd_r64(F_SCR0, SCR2);
        a.movq_gpr_xmm(SCR0, F_SCR0);
        a.mov_mr64(REGS, offset(self.plan.i), SCR0);
        emit(b, id, self.plan)
    }
}

#[test]
fn shared_cases_preserve_source_selection_and_completed_pushes() {
    super::tests::compare(
        r#"
        const marker = "children";
        function classify(v) { return Array.isArray(v) ? marker : v.kind; }
        function scan(stack, pick, names, block, skip) {
            let count = 0;
            try {
                for (; stack.length !== 0;) {
                    const item = stack.pop();
                    const kind = pick(item);
                    switch (kind) {
                        case names:
                        case block: {
                            const list = kind === names ? item : item.children;
                            for (let i = list.length - 1; i >= 0; --i) stack.push(list[i]);
                            break;
                        }
                        case skip: break;
                        default: count += item.weight;
                    }
                }
            } catch (e) { print(e); }
            print(count, stack.length);
        }
        const a = {kind: "child", weight: 1}, b = {kind: "child", weight: 3};
        function call(stack) { scan(stack, classify, "children", "block", "skip"); }
        for (let i = 0; i < 5; i++) call([[a,b,a,b], [a,b]]);
        let reads = 0;
        const selected = {kind: "block", get children() { ++reads; return [b,a]; }};
        call([[], [a,b,a,b,a], selected, {kind: "skip"}]);
        const list = [a,b,a];
        Object.defineProperty(list, 1, {get(){ ++reads; throw "index"; }});
        call([list]);
        const changed = [[a,b,a]];
        Object.defineProperty(changed, "push", {get(){ ++reads; return Array.prototype.push; }});
        call(changed);
        const custom = [[a,b]];
        custom.push = function(v){ ++reads; return Array.prototype.push.call(this,v); };
        call(custom);
        call([Object.freeze([b,a])]);
        print(reads);
        "#,
        false,
    );
}

#[test]
fn bounded_cases_preserve_symbol_reads_and_index_conversion() {
    super::tests::compare(
        r#"
        const group = "children", key = Symbol("start"), marker = "row";
        function classify(item) { return Array.isArray(item) ? group : item.kind; }
        function scan(stack, pick, names, block, skip) {
            let count = 0;
            try {
                for (; stack.length !== 0;) {
                    const item = stack.pop();
                    const kind = pick(item);
                    switch (kind) {
                        case names:
                        case block: {
                            const list = kind === names ? item : item.children;
                            const first = item[key] ?? 0;
                            for (let i = list.length - 1; i >= first; --i) {
                                stack.push({kind: marker, weight: list[i]});
                            }
                            break;
                        }
                        case skip: break;
                        default: count += item.weight;
                    }
                }
            } catch (e) { print(e); }
            print(count, stack.length);
        }
        function call(item) { scan([item], classify, "children", "block", "skip"); }
        const a = [1,3,7];
        for (let i = 0; i < 5; i++) call(a);
        let reads = 0;
        const one = [1,2,4,8];
        one[key] = 2;
        call(one);
        one[key] = {valueOf(){ ++reads; return 1; }};
        call(one);
        const bad = [1,2,4];
        Object.defineProperty(bad, key, {get(){ ++reads; throw "bound"; }});
        call(bad);
        const odd = [1,2,4,8];
        Object.defineProperty(odd, 2, {get(){ ++reads; throw "element"; }});
        call(odd);
        call([]);
        call({kind: "block", children: [1,3,7]});
        print(reads);
        "#,
        false,
    );
}

#[test]
fn captured_cases_restore_the_frame_and_recheck_empty_stacks() {
    super::tests::compare(
        r#"
        const group = "children";
        function classify(item) { return Array.isArray(item) ? group : item.kind; }
        function scan(stack, pick, names, skip) {
            let calls = 0, value;
            try {
                for (; stack.length !== 0;) {
                    let {item} = stack.pop();
                    const kind = pick(item);
                    switch (kind) {
                        case names:
                            for (let i = item.length - 1; i >= 0; --i) stack.push({item: item[i]});
                            break;
                        case skip: break;
                        default: value = () => item;
                    }
                    if (stack.length === 0) ++calls;
                }
            } catch (e) { print(e); }
            print(calls, value?.()?.kind, stack.length);
        }
        function call(item) { scan([{item}], classify, "children", "skip"); }
        const a = {kind: "a"}, b = {kind: "b"};
        for (let i = 0; i < 5; i++) call([a,b,a,b]);
        let reads = 0;
        call([{kind: "skip"},[b,a],b]);
        call([[],[a,b],[]]);
        const list = [a,b,a];
        Object.defineProperty(list, 1, {get(){ ++reads; throw "index"; }});
        call(list);
        const changed = [{item: [b,a,b]}];
        changed.push = function(v) { ++reads; return Array.prototype.push.call(this,v); };
        scan(changed, classify, "children", "skip");
        print(reads);
        "#,
        false,
    );
}
