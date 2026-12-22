//! @ref LLP 0032.003#2.3 — run a closure's prefix in the original frame.
//! The caller can re-enter dispatch at any call without unwinding or allocation.
use super::*;
mod batch;
mod cell_index;
mod cell_read;
mod closure;
mod constructor;
mod fields;
mod finish;
mod linked;
mod pairs;
mod typed;
pub(super) use typed::uncompress;

#[cfg(test)]
thread_local! {
    static PAIR_WALK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TEXT_VISITOR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static DIRECT_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SHARED_CALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LIVE_TRANSFER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static DIRECT_CALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static STORED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    static DIRECT_INDEX: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// @ref LLP 0032.003#2.3 — the interpreter resolves an empty property slot
// to undefined. Never publish its internal marker into a cell or register.
fn capture_field(a: &mut X64Asm<'_>, slot: forward::ObjectSlot, miss: Label) {
    forward::untag_object(a, miss);
    slot.load_slot(a, miss);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
}

/// Copy an existing capture without unpacking it. Boxed numbers must
/// follow the ordinary path, which may allocate a separate box.
pub(in crate::arch) fn unboxed_capture(a: &mut X64Asm<'_>, idx: u8, miss: Label) {
    load_small_upval(a, idx, None);
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
    a.jcc(Cc::E, miss);
}

// Reserve privately while all fills are checked. The packing stub preserves R9.
fn reserve_closure(a: &mut X64Asm<'_>, nuv: u8, miss: Label) -> i32 {
    let size = (24 + i32::from(nuv) * 4 + 7) & !7;
    a.mov_rm32(Gpr::R9, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, Gpr::R9, size);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR0);
    a.jcc(Cc::A, miss);
    size
}

fn publish_closure(a: &mut X64Asm<'_>, size: i32, fn_id: u16, nuv: u8) {
    a.lea_sib(SCR2, R_CAGE, Gpr::R9, 1, 0);
    continuations::init(a, SCR2, fn_id, usize::from(nuv));
    a.lea(SCR0, Gpr::R9, size);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, Gpr::R9);
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
    scan: &mut Option<Region>,
) -> Option<Region> {
    let [get, undef, rest @ ..] = code else {
        return None;
    };
    if get.pc == 0
        && matches!(get.op, Op::LoadThis(_))
        && matches!(undef.op, Op::GetUpval { .. } | Op::GetUpvals { .. })
        && ordinary_flags(meta)
    {
        return batch::compile(vm, module, id, meta, code);
    }
    let Op::GetUpvals { dst, start, count } = get.op else {
        return None;
    };
    if get.pc == 0 && matches!(undef.op, Op::NewArray { .. }) && ordinary_flags(meta) {
        return forward::prefix::list::compile(vm, module, id, code);
    }
    if get.pc == 0 && ordinary_frame(meta) {
        let resume = if scan.is_none()
            && code.len() <= 128
            && code.iter().any(|d| matches!(d.op, Op::IncAndJLessN { .. }))
            && std::env::var_os("IBEX_JIT_NO_SECOND_REGION").is_none()
            && std::env::var_os("IBEX_JIT_NO_WALK_EXIT").is_none()
        {
            keys(vm, module, id, code, Entry::Increment)
        } else {
            None
        };
        let entry = if resume.is_some() {
            Entry::Walk
        } else {
            Entry::Prefix
        };
        if let Some(walk) = keys(vm, module, id, code, entry) {
            if resume.is_some() {
                #[cfg(test)]
                EMITTED.set(true);
                *scan = resume;
            }
            return Some(walk);
        }
    }
    if get.pc == 0 && matches!(undef.op, Op::RequireObject { .. }) && ordinary_flags(meta) {
        return typed::compile(vm, module, id, code);
    }
    if matches!(undef.op, Op::GetById { .. }) {
        return linked::compile(vm, module, id, meta, code);
    }
    let Op::LoadUndef(src) = undef.op else {
        return None;
    };
    if get.pc != 0
        || !ordinary_frame(meta)
        || code.len() > 96
        || count < 2
        || !code
            .iter()
            .any(|d| matches!(d.op, Op::NewClosure { nuv: 2.., .. }))
        || !code.iter().any(|d| matches!(d.op, Op::GetByVal { .. }))
        || std::env::var_os("IBEX_JIT_NO_CAPTURE_REGION").is_some()
    {
        return None;
    }
    let mut b = Baseline::new(vm, module, vm.modules[module as usize].view());
    b.prologue(true, true);
    b.set_metadata(id)?;
    let mut a = X64Asm::new(&mut b.buf);
    let mut fresh = RegSet::EMPTY;
    let miss = resume_at(&mut a, b.done, undef.pc);
    let n = pop::fresh_cells(&mut a, rest, src, &mut fresh, miss)?;
    a.mov_mr64(REGS, offset(src), SCR0);
    let body = &rest[n..];
    if n < 2
        || body.len() < 6
        || body.iter().any(|d| {
            !op_use_def(d.op, meta.num_regs)
                .1
                .intersect(fresh)
                .is_empty()
        })
    {
        return None;
    }

    // Only the fresh cell registers may receive a StoreCell. Mirror values
    // for later loads in the call-free prefix. A pair of compiled calls
    // ends that prefix and must reload every value from the guest frame.
    if n > usize::from(INLINE_REGS) {
        return None;
    }
    let shadow: Vec<_> = fresh
        .iter()
        .filter(|&r| {
            body.iter()
                .any(|d| matches!(d.op, Op::LoadCell { cell, .. } if cell == r))
        })
        .collect();
    let scratch = |r| shadow.iter().position(|&s| r == s).map(|p| 8 * p as i32);
    for &r in &shadow {
        a.mov_mr64(Gpr::Rsp, scratch(r)?, SCR0);
    }

    // A capture still in its original register can use the SmallValue
    // from this frame's closure. Reassignments on any path exclude it.
    let mut unchanged = RegSet::EMPTY;
    for i in 0..count {
        unchanged.insert(dst.checked_add(i)?);
    }
    for di in &code[1..] {
        let (_, defs) = op_use_def(di.op, meta.num_regs);
        for r in defs.iter() {
            unchanged.remove(r);
        }
    }
    let direct = std::env::var_os("IBEX_JIT_NO_CAPTURE_CHECKS").is_none();
    let chain = direct
        && std::env::var_os("IBEX_JIT_NO_LIVE_CHAIN").is_none()
        && ibex_bc::decode::distinct_inline_caches(
            vm.modules[module as usize].view().function_code(meta)?,
            code,
        );
    let forward = std::env::var_os("IBEX_JIT_NO_CAPTURE_STORE").is_none();
    let indexed = std::env::var_os("IBEX_JIT_NO_CAPTURE_INDEX").is_none();
    let calls = vm.profiler.is_none() && std::env::var_os("IBEX_JIT_NO_CAPTURE_CALL").is_none();
    let labels: Vec<_> = (0..body.len()).map(|_| a.buf.new_label()).collect();
    let fuse = std::env::var_os("IBEX_JIT_NO_CELL_INDEX").is_none();
    let compare = fuse && std::env::var_os("IBEX_JIT_NO_CELL_COMPARE").is_none();
    let mut next = 0;
    let mut prepared = None;
    for (i, d) in body.iter().enumerate() {
        a.buf.bind(labels[i]);
        if i < next {
            continue;
        }
        let miss = resume_at(&mut a, b.done, d.pc);
        let branch = if let Some(pc) = d.op.jump_target() {
            let target = labels[body.binary_search_by_key(&pc, |d| d.pc).ok()?];
            if pc <= d.pc {
                let edge = a.buf.new_label();
                a.buf.set_section(Section::Far);
                a.buf.bind(edge);
                charge_backedge(&mut a, miss);
                a.jmp(target);
                a.buf.set_section(Section::Hot);
                Some(edge)
            } else {
                Some(target)
            }
        } else {
            None
        };
        // @ref LLP 0032.003#2.3 — only the fallthrough may enter a fused
        // store. The fresh register is immutable, including on backedges.
        let adjacent = |pos: usize, dst| {
            let item = body.get(pos)?;
            let Op::StoreCell { cell, val } = item.op else {
                return None;
            };
            (forward
                && dst == val
                && fresh.contains(cell)
                && !body.iter().any(|x| x.op.jump_target() == Some(item.pc)))
            .then_some(cell)
        };
        let copy = |a: &mut X64Asm<'_>, cell, dst| {
            // Boxed doubles still need the ordinary conversion and may
            // allocate. Resume at the guarded read before changing anything.
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
            a.jcc(Cc::E, miss);
            // Keep the tag in SCR1 through the write. Neither expansion
            // can miss or collect before the guest value and mirror agree.
            a.mov_rm32(SCR2, REGS, offset(cell));
            a.mov_mr32_sib(R_CAGE, SCR2, 1, UPVAL_OFF_VALUE as i32, SCR0);
            if std::env::var_os("IBEX_JIT_NO_CELL_EXPAND").is_none() {
                cell_index::expand(a, true);
            } else {
                call_vm_stub(a, JitStubId::UnpackSv, SCR1);
            }
            a.mov_mr64(REGS, offset(dst), SCR0);
            if let Some(slot) = scratch(cell) {
                a.mov_mr64(Gpr::Rsp, slot, SCR0);
            }
        };
        let out = match d.op {
            Op::LoadCell { dst, cell } => {
                if fuse && indexed && cell_index::prepare(&mut a, body, i, miss) {
                    next = i + 3;
                    prepared = Some(next);
                    continue;
                }
                if fresh.contains(cell) {
                    let slot = scratch(cell)?;
                    if compare
                        && let Some(end) = cell_index::compare_fresh(
                            &mut a,
                            body,
                            &labels,
                            i,
                            cell_index::FreshValue::Mirror(slot),
                            miss,
                        )
                    {
                        next = end;
                        continue;
                    }
                    a.mov_rm64(SCR0, Gpr::Rsp, slot);
                } else {
                    cell_read::emit(&mut a, cell, miss);
                }
                dst
            }
            Op::StoreCell { cell, val } if fresh.contains(cell) => {
                a.mov_rm64(SCR0, REGS, offset(val));
                if let Some(slot) = scratch(cell) {
                    if compare
                        && let Some(end) = cell_index::compare_fresh(
                            &mut a,
                            body,
                            &labels,
                            i + 1,
                            cell_index::FreshValue::Store { cell, slot },
                            miss,
                        )
                    {
                        next = end;
                        continue;
                    }
                    a.mov_mr64(Gpr::Rsp, slot, SCR0);
                }
                cell_index::pack_store(&mut a, miss);
                a.mov_rm32(SCR1, REGS, offset(cell));
                a.mov_mr32_sib(R_CAGE, SCR1, 1, UPVAL_OFF_VALUE as i32, SCR0);
                continue;
            }
            Op::GetGlobalById { dst, ic, atom } => {
                // @ref LLP 0032.003#2.3 — use the current frame's PIC.
                // A miss still resumes before any observable global read.
                if std::env::var_os("IBEX_JIT_NO_CAPTURE_GLOBAL").is_none() {
                    #[cfg(test)]
                    STORED.set(STORED.get() | 4);
                    let hot = if chain
                        && matches!(body.get(i + 1).map(|d| d.op), Some(Op::InstanceOf { rhs, .. }) if dst == rhs)
                    {
                        access::Global::hint(vm, module, id, ic)
                    } else {
                        None
                    };
                    constructor::global(&mut a, ic, atom, hot, miss);
                } else {
                    a.mov_rm32(Gpr::Rdx, R_VM, VM_OFF_GLOBAL_OBJ as i32);
                    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
                    a.or_rr(Gpr::Rdx, SCR1);
                    data_property(&mut a, id, atom, ic, true, miss)?;
                }
                if direct
                    && let Some(di) = body.get(i + 1)
                    && let Op::InstanceOf {
                        dst: result,
                        lhs,
                        rhs,
                    } = di.op
                    && dst == rhs
                    && !body.iter().any(|d| d.op.jump_target() == Some(di.pc))
                    && let Some(slot) = access::pairs::InstanceSite::global_slot(vm, module, atom)
                {
                    // A miss must see the completed global read, even if it
                    // replaced the lhs. No other edge can enter this pair.
                    #[cfg(test)]
                    DIRECT_TEST.set(true);
                    a.mov_mr64(REGS, offset(dst), SCR0);
                    let retry = resume_at(&mut a, b.done, di.pc);
                    check_tag(&mut a, VAL_PTAG_OBJECT);
                    a.jcc(Cc::Ne, retry);
                    a.mov32_rr(SCR2, SCR0);
                    if lhs != rhs {
                        a.mov_rm64(SCR0, REGS, offset(lhs));
                    }
                    let primitive = a.buf.new_label();
                    access::pairs::InstanceSite::direct(&mut a, slot, primitive, retry, retry);
                    let target = if chain {
                        cell_index::false_target(body, &labels, i + 1, result)
                    } else {
                        None
                    };
                    constructor::finish(&mut a, result, primitive, target);
                    next = i + 2 + usize::from(target.is_some());
                    continue;
                }
                dst
            }
            Op::InstanceOf { dst, lhs, rhs } => {
                a.mov_rm64(Gpr::Rdx, REGS, offset(lhs));
                a.mov_rm64(Gpr::Rcx, REGS, offset(rhs));
                a.lea(Gpr::R8, Gpr::Rbp, OFF_TMP_OUT);
                map_scan::helper(&mut a, JitHelperId::TryInstanceof, miss);
                a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
                a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                a.or_rr(SCR0, SCR1);
                dst
            }
            Op::GetById { dst, obj, ic, atom } => {
                if direct
                    && let Some(slot) = forward::ObjectSlot::own(vm, module, id, ic)
                    && let Some(&key) = vm.modules[module as usize].mod_str_atoms.get(atom as usize)
                    && key != u32::MAX
                    && let Some(prop) = vm.shapes.lookup(slot.shape, key)
                    && prop.slot == u32::from(slot.slot)
                    && prop.attrs & ibex_vm::shape::PROP_ACCESSOR == 0
                {
                    a.mov_rm64(SCR0, REGS, offset(obj));
                    capture_field(&mut a, slot, miss);
                    if let Some(cell) = adjacent(i + 1, dst) {
                        #[cfg(test)]
                        STORED.set(STORED.get() | 1);
                        copy(&mut a, cell, dst);
                        next = i + 2;
                        continue;
                    }
                    call_vm_stub(&mut a, JitStubId::UnpackSv, SCR1);
                    a.mov_mr64(REGS, offset(dst), SCR0);
                    continue;
                }
                a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                data_property(&mut a, id, atom, ic, false, miss)?;
                dst
            }
            Op::GetByVal { dst, obj, key } if indexed => {
                // @ref LLP 0032.003#2.3 — the prefix can read a live value
                // array directly. Keep the stub for other representations.
                #[cfg(test)]
                DIRECT_INDEX.set(true);
                let key = (prepared != Some(i)).then_some(key);
                if let Some(cell) = adjacent(i + 1, dst) {
                    #[cfg(test)]
                    STORED.set(STORED.get() | 2);
                    indexed_small_value(&mut a, obj, key, miss);
                    copy(&mut a, cell, dst);
                    next = i + 2;
                    continue;
                }
                let other = a.buf.new_label();
                let done = a.buf.new_label();
                indexed_small_value(&mut a, obj, key, other);
                uncompress(&mut a, false);
                a.buf.bind(done);
                a.buf.set_section(Section::Far);
                a.buf.bind(other);
                own::indexed_read(&mut a, REGS, obj, d.op);
                a.jcc(Cc::E, miss);
                a.jmp(done);
                a.buf.set_section(Section::Hot);
                dst
            }
            Op::GetByVal { dst, obj, .. } | Op::GetByIdx { dst, obj, .. } => {
                own::indexed_read(&mut a, REGS, obj, d.op);
                a.jcc(Cc::E, miss);
                dst
            }
            Op::NewClosure {
                dst: cl,
                fn_id,
                nuv,
            } if (2..=24).contains(&nuv) => {
                let k = i + 1 + usize::from(nuv);
                let fills = body.get(i + 1..k)?;
                if body.iter().any(|x| {
                    x.op.jump_target()
                        .is_some_and(|t| t > d.pc && t <= fills.last().unwrap().pc)
                }) {
                    return None;
                }
                // No edge can enter a partial fill. Until every
                // capture fits, the nursery cursor and dst stay put.
                // The shared PackSv stub preserves R9.
                let size = reserve_closure(&mut a, nuv, miss);
                closure::fill(&mut a, cl, fills, fresh, unchanged, (dst, start), miss)?;
                publish_closure(&mut a, size, fn_id, nuv);
                next = k;
                if fuse && let Some(cell) = adjacent(k, cl) {
                    cell_index::store_closure(&mut a, cell, scratch(cell));
                    next += 1;
                }
                cl
            }
            Op::LoadI8 { dst, imm } => {
                a.mov_ri64(SCR0, f64::from(imm).to_bits());
                dst
            }
            Op::AddI8N { .. } | Op::JLess { .. } | Op::JLessN { .. } => {
                map_scan::emit(&mut a, d.op, id, vm, module, miss, branch)?;
                continue;
            }
            Op::Add { .. } | Op::AddN { .. } => {
                leaf::numeric_value(&mut a, &b.view, d.op, REGS, miss)?
            }
            Op::Ge { dst, a: x, b: y } => {
                let target = if fuse {
                    cell_index::false_target(body, &labels, i, dst)
                } else {
                    None
                };
                cell_index::compare(&mut a, [dst, x, y], miss, target);
                next = i + 1 + usize::from(target.is_some());
                continue;
            }
            Op::JFalse { cond, .. } | Op::JTrue { cond, .. } => {
                let take = matches!(d.op, Op::JTrue { .. });
                a.mov_rm64(SCR0, REGS, offset(cond));
                a.mov_ri64(SCR1, VAL_ETAG_FALSE | u64::from(take));
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, branch?);
                a.mov_ri64(SCR1, VAL_ETAG_FALSE | u64::from(!take));
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ne, miss);
                continue;
            }
            Op::JStrictEq { a: x, b: y, .. } | Op::JStrictNeq { a: x, b: y, .. } => {
                a.mov_rm64(SCR0, REGS, offset(x));
                a.mov_rm64(SCR1, REGS, offset(y));
                if i > 0
                    && matches!(
                        body[i - 1].op,
                        Op::LoadFalse(r) | Op::LoadTrue(r) | Op::LoadNull(r) | Op::LoadUndef(r)
                        if r == x || r == y
                    )
                    && !body.iter().any(|j| j.op.jump_target() == Some(d.pc))
                {
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(
                        if matches!(d.op, Op::JStrictEq { .. }) {
                            Cc::E
                        } else {
                            Cc::Ne
                        },
                        branch?,
                    );
                    continue;
                }
                call_vm_stub(&mut a, JitStubId::StrictEq, Gpr::Rdi);
                a.test32_rr(SCR0, SCR0);
                a.jcc(
                    if matches!(d.op, Op::JStrictEq { .. }) {
                        Cc::Ne
                    } else {
                        Cc::E
                    },
                    branch?,
                );
                continue;
            }
            Op::Jmp { .. } | Op::Jmp32 { .. } => {
                a.jmp(branch?);
                continue;
            }
            Op::Call { .. }
                if vm.profiler.is_none()
                    && let Some(pair) = pairs::Pair::select(vm, module, id, code, d, fresh) =>
            {
                pair.emit(&mut a, b.done, b.epilogue, miss);
                continue;
            }
            Op::Call2 { .. } if calls => {
                let call = CaptureCall::select(vm, module, body, i, fresh, unchanged)
                    .or_else(|| CaptureCall::shared(vm, module, id, code, d, unchanged));
                if let Some(call) = call {
                    call.emit(&mut a, d, b.done, miss);
                } else {
                    a.jmp(miss);
                }
                continue;
            }
            other => {
                if let Some(dst) = move_or_literal(&mut a, other) {
                    dst
                } else {
                    a.jmp(miss);
                    continue;
                }
            }
        };
        a.mov_mr64(REGS, offset(out), SCR0);
    }
    if !matches!(
        body.last()?.op,
        Op::Jmp { .. } | Op::Jmp32 { .. } | Op::Ret(_) | Op::RetUndef
    ) {
        return None;
    }
    Some((undef.pc as u32, b.finish(id)?))
}

// @ref LLP 0032.003#2.3 — a completed closure and its initial bulk
// read describe the same values. Keep the closure and both real frames.
struct CaptureCall {
    child: u16,
    regs: u16,
    captures: Vec<u8>,
    start: u8,
    resume: u32,
    shared: bool,
}

impl CaptureCall {
    fn select(
        vm: &Vm,
        module: u32,
        body: &[DecodedInst],
        i: usize,
        fresh: RegSet,
        unchanged: RegSet,
    ) -> Option<Self> {
        let Op::Call2 { callee, .. } = body[i].op else {
            return None;
        };
        let j = body[..i]
            .iter()
            .rposition(|d| matches!(d.op, Op::NewClosure { .. }))?;
        let Op::NewClosure { dst, fn_id, nuv } = body[j].op else {
            return None;
        };
        if callee != dst
            || !(2..=24).contains(&nuv)
            || body.iter().any(|d| {
                d.op.jump_target()
                    .is_some_and(|pc| pc > body[j].pc && pc <= body[i].pc)
            })
        {
            return None;
        }
        let fills = j + 1 + usize::from(nuv);
        for d in body.get(fills..i)? {
            match d.op {
                Op::LoadCell { dst, .. } | Op::GetByIdx { dst, .. } | Op::GetByVal { dst, .. }
                    if dst != callee => {}
                Op::StoreCell { cell, .. } if fresh.contains(cell) => {}
                _ => return None,
            }
        }
        let mut captures = Vec::new();
        for d in &body[j + 1..fills] {
            let Op::SetClosureUpval { val, .. } = d.op else {
                return None;
            };
            // Both sets are immutable registers for the entire region.
            if !fresh.contains(val) && !unchanged.contains(val) {
                return None;
            }
            captures.push(val);
        }
        let mut call = Self::layout(vm, module, fn_id)?;
        if call.captures.len() != captures.len() {
            return None;
        }
        call.captures = captures;
        Some(call)
    }

    fn shared(
        vm: &Vm,
        module: u32,
        id: u32,
        code: &[DecodedInst],
        d: &DecodedInst,
        unchanged: RegSet,
    ) -> Option<Self> {
        let Op::Call2 { callee, .. } = d.op else {
            return None;
        };
        let Op::GetUpvals {
            dst,
            start: 0,
            count,
        } = code.first()?.op
        else {
            return None;
        };
        let i = code.binary_search_by_key(&d.pc, |op| op.pc).ok()?;
        let child = leaf::candidate(vm, module, id, &code[..i], callee)?;
        let mut call = Self::layout(vm, module, u16::try_from(child).ok()?)?;
        if usize::from(count) < call.captures.len() {
            return None;
        }
        for (i, slot) in call.captures.iter_mut().enumerate() {
            *slot = dst.checked_add(i as u8)?;
            if !unchanged.contains(*slot) {
                return None;
            }
        }
        call.shared = true;
        Some(call)
    }

    fn layout(vm: &Vm, module: u32, fn_id: u16) -> Option<Self> {
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
        let meta = view.function_meta(u32::from(fn_id))?;
        if !ordinary_frame(&meta)
            || meta.num_regs > 64
            || m.funcs.get(usize::from(fn_id))?.code.is_null()
        {
            return None;
        }
        let get = ibex_bc::decode::decode_inst(view.function_code(&meta)?, 0).ok()?;
        let Op::GetUpvals {
            dst,
            start: 0,
            count,
        } = get.op
        else {
            return None;
        };
        if dst < 2
            || !(2..=24).contains(&count)
            || u16::from(dst) + u16::from(count) > meta.num_regs
        {
            return None;
        }
        Some(Self {
            child: fn_id,
            regs: meta.num_regs,
            captures: vec![0; usize::from(count)],
            start: dst,
            resume: get.len as u32,
            shared: false,
        })
    }

    // @ref LLP 0032.003#2.3 — the target is advisory. For a transfer
    // between unrelated lexical environments, expand the actual closure.
    fn transfer(
        vm: &Vm,
        module: u32,
        id: u32,
        prefix: &[DecodedInst],
        d: &DecodedInst,
    ) -> Option<(Self, Vec<DecodedInst>)> {
        if vm.profiler.is_some()
            || std::env::var_os("IBEX_JIT_NO_LIVE_TRANSFER").is_some()
            || std::env::var_os("IBEX_JIT_NO_CAPTURE_CALL").is_some()
        {
            return None;
        }
        let (callee, argc) = match d.op {
            Op::Call {
                base,
                argc: argc @ 2..=10,
                ..
            } if base.checked_add(argc + 1).is_some() => (base, argc),
            Op::Call2 { callee, .. } => (callee, 2),
            _ => return None,
        };
        let child = leaf::candidate(vm, module, id, prefix, callee)
            .or_else(|| ranges::target(vm, module, id, prefix, callee))?;
        let call = Self::layout(vm, module, u16::try_from(child).ok()?)?;
        if call.start < argc {
            return None;
        }
        let view = vm.modules[module as usize].view();
        let body =
            ibex_bc::decode::decode_all(view.function_code(&view.function_meta(child)?)?).ok()?;
        Some((call, body))
    }

    fn emit(&self, a: &mut X64Asm<'_>, d: &DecodedInst, done: Label, miss: Label) {
        self.enter(a, d, done, miss, None);
    }

    fn enter(
        &self,
        a: &mut X64Asm<'_>,
        d: &DecodedInst,
        done: Label,
        miss: Label,
        live: Option<(&[DecodedInst], i32)>,
    ) {
        let (callee, dst, args, receiver) = match d.op {
            Op::Call2 {
                dst,
                callee,
                a0,
                a1,
            } => (callee, dst, vec![a0, a1], None),
            Op::Call { dst, base, argc } => (
                base,
                dst,
                (0..argc).map(|k| base + 2 + k).collect(),
                Some(base + 1),
            ),
            _ => unreachable!(),
        };
        if live.is_some() {
            a.mov_rm64(SCR0, REGS, offset(callee));
            guard_closure(a, u32::from(self.child), miss);
        }
        #[cfg(test)]
        if live.is_some() {
            LIVE_TRANSFER.set(true);
        } else if self.shared {
            SHARED_CALL.set(true);
        } else {
            DIRECT_CALL.set(true);
        }
        let id = i32::from(self.child);
        if self.shared {
            // Profiled identity only suggests the target. Recheck the live
            // closure and every packed capture before reusing guest values.
            a.mov_rm64(SCR0, REGS, offset(callee));
            guard_closure(a, u32::from(self.child), miss);
            a.mov_rm32(SCR3, R_FP, FP_OFF_CLOSURE as i32);
            for j in (0..self.captures.len()).step_by(2) {
                let disp = CL_OFF_UPVALS as i32 + j as i32 * 4;
                let pair = j + 1 < self.captures.len();
                if pair {
                    a.mov_rm64_sib(SCR0, R_CAGE, SCR3, 1, disp);
                } else {
                    a.mov_rm32_sib(SCR0, R_CAGE, SCR3, 1, disp);
                }
                a.cmp_rm_sib(pair, SCR0, R_CAGE, SCR2, disp);
                a.jcc(Cc::Ne, miss);
            }
        }
        // Keep ordinary verification, warmup and compiled entries in dispatch.
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_FNS as i32);
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.mov_rm64(SCR0, SCR0, id * 8);
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HOTNESS as i32);
        a.movzx_rm16(SCR0, SCR0, id * 2);
        a.cmp32_ri(SCR0, 0xffff);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR0, R_VM, VM_OFF_FUNCS as i32);
        let meta = id * SIZE_FUNC_EXEC_META as i32;
        a.mov_rm64(SCR1, SCR0, meta + FM_OFF_CODE as i32);
        a.test_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.mov_rm64(SCR1, SCR0, meta + FM_OFF_AOT_FN as i32);
        a.test_rr(SCR1, SCR1);
        a.jcc(Cc::Ne, miss);
        guard_call_stack(a, miss, i32::from(self.regs));
        charge_backedge(a, miss);

        let next = Gpr::Rsi;
        let frame = Gpr::R8;
        a.lea(next, R_FP, SIZE_CALL_FRAME as i32);
        a.movzx_rm16(SCR0, R_FP, FP_OFF_NUM_REGS as i32);
        a.lea_sib(frame, REGS, SCR0, 8, 0);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        if let Some(r) = receiver {
            a.mov_rm64(SCR1, REGS, offset(r));
            a.mov_mr64(next, FP_OFF_THIS_VAL as i32, SCR1);
        } else {
            a.mov_mr64(next, FP_OFF_THIS_VAL as i32, SCR0);
        }
        a.movq_xmm_gpr(F_SCR0, SCR0);
        a.punpcklqdq(F_SCR0, F_SCR0);
        let start = usize::from(self.start);
        for run in [
            args.len()..start,
            start + self.captures.len()..usize::from(self.regs),
        ] {
            let end = run.end;
            for k in run.step_by(2) {
                if k + 1 < end {
                    a.movdqu_mr(frame, k as i32 * 8, F_SCR0);
                } else {
                    a.mov_mr64(frame, k as i32 * 8, SCR0);
                }
            }
        }
        let copies: &[u8] = if let Some((code, _)) = live {
            // The unpack stub preserves the unpublished frame (R8) and next
            // frame pointer (RSI). Layout bounds every destination below 64.
            let frame_info = Inline {
                miss,
                closure: (REGS, offset(callee)),
                numeric: false,
            };
            forward::load_upvals(
                a,
                Some(frame_info),
                code,
                frame,
                self.start,
                0,
                self.captures.len() as u8,
            )
            .unwrap();
            &[]
        } else {
            &self.captures
        };
        // @ref LLP 0032.003#2.3 — the child window is disjoint from
        // the live parent. Copy only adjacent sources as a pair.
        let paired = std::env::var_os("IBEX_JIT_NO_FRAME_COPY").is_none();
        for (base, values) in [(0, &args[..]), (start, copies)] {
            let mut k = 0;
            while k < values.len() {
                let src = values[k];
                let dst = (base + k) as i32 * 8;
                if paired && values.get(k + 1).is_some_and(|&n| n.checked_sub(1) == Some(src)) {
                    a.movdqu_rm(F_SCR0, REGS, offset(src));
                    a.movdqu_mr(frame, dst, F_SCR0);
                    k += 2;
                } else {
                    a.mov_rm64(SCR0, REGS, offset(src));
                    a.mov_mr64(frame, dst, SCR0);
                    k += 1;
                }
            }
        }
        a.mov_mr64(next, FP_OFF_REGS as i32, frame);
        a.mov_mr64(next, FP_OFF_SAVED_REGS as i32, REGS);
        if let Some((_, caller)) = live {
            a.mov_rm64(SCR1, R_VM, VM_OFF_FUNCS as i32);
            a.add_ri32(SCR1, caller);
        } else {
            a.mov_rm64(SCR1, Gpr::Rbp, OFF_FM_PTR);
        }
        a.mov_rm64(SCR0, SCR1, FM_OFF_CODE as i32);
        a.add_ri32(SCR0, (d.pc + d.len) as i32);
        a.mov_mr64(next, FP_OFF_SAVED_IP as i32, SCR0);
        a.mov_rm64(SCR0, SCR1, FM_OFF_ICS as i32);
        a.mov_mr64(next, FP_OFF_SAVED_ICS as i32, SCR0);
        a.mov_rm64(SCR0, REGS, offset(callee));
        a.mov_mr64(next, FP_OFF_CLOSURE as i32, SCR0);
        let fields = u64::from(self.child)
            | (u64::from(self.regs) << 32)
            | (u64::from(dst) << 48)
            | ((d.len as u64) << 56);
        a.mov_ri64(SCR0, fields);
        a.mov_mr64(next, FP_OFF_FN_ID as i32, SCR0);
        a.mov_ri32(SCR0, args.len() as i32);
        a.mov_mr32(next, FP_OFF_ARGC as i32, SCR0);
        a.mov_rm32(SCR0, R_VM, VM_OFF_CUR_MODULE_ID as i32);
        a.mov_mr32(next, FP_OFF_MOD_ID as i32, SCR0);
        a.mov_mr64(R_VM, VM_OFF_FP as i32, next);
        a.mov_ri64(SCR0, (1 << 32) | u64::from(self.resume));
        a.jmp(done);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::compare;

    #[test]
    fn empty_named_capture_replays_before_publishing_a_value() {
        use super::*;
        use crate::arch::CodeBuf;
        use crate::driver_jit::JitEngine;
        use ibex_value::SmallValue;

        let mut buf = CodeBuf::new();
        let miss = buf.new_label();
        let mut a = X64Asm::new(&mut buf);
        a.push(R_CAGE);
        a.mov_rr(R_CAGE, Gpr::Rdi);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT | 8);
        capture_field(&mut a, forward::ObjectSlot { shape: 7, slot: 1 }, miss);
        a.mov_mr32(Gpr::Rsi, 0, SCR0);
        a.buf.bind(miss);
        a.pop(R_CAGE);
        a.ret();

        let mut jit = JitEngine::new(Default::default());
        let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: this leaf preserves the cage register. Its sole load is
        // from the supplied header and slots, and its output is a live u32.
        let read: unsafe extern "C" fn(*const u32, *mut u32) =
            unsafe { core::mem::transmute(entry) };
        let mut cage = [0u32; (8 + OBJ_OFF_SLOTS) / 4 + 2];
        cage[2] = u32::from(CELL_OBJECT) | (2 << 16);
        cage[3] = 7;
        for value in [SmallValue::EMPTY, SmallValue::UNDEFINED, SmallValue::NULL] {
            *cage.last_mut().unwrap() = value.0;
            let mut out = u32::MAX;
            unsafe { read(cage.as_ptr(), &mut out) };
            assert_eq!(out, if value == SmallValue::EMPTY { u32::MAX } else { value.0 });
        }
    }

    #[test]
    fn fresh_call_keeps_both_frames_and_live_cell_aliases() {
        super::DIRECT_CALL.set(false);
        super::super::tests::compare_refill(
            r#"
            function bind(items, weight, lane) {
                return function scan(i, extra) {
                    var next, value, index;
                    index = i;
                    value = items[i];
                    next = function(x, y) {
                        var inner, found;
                        found = items[x];
                        inner = function() { return [weight, lane, value, index, next, x, y, found, inner]; };
                        if (y === -1) throw inner;
                        return inner;
                    };
                    return next(value, extra);
                };
            }
            const lane = {}, items = [1, 0];
            const scan = bind(items, 7, lane);
            for (let n = 0; n < 24; n++) {
                let f = scan(0, n), a = f();
                if (a[0] !== 7 || a[1] !== lane || a[2] !== 1 || a[3] !== 0 ||
                    a[5] !== 1 || a[6] !== n || a[7] !== 0 || a[8] !== f ||
                    a[4](0, 7)()[4] !== a[4]) throw 1;
            }
            try { scan(1, -1); } catch (f) { print(f()[6]); }
            const mixed = bind([1, 0, , 3], 12, { id: 8 });
            const captures = mixed(0, 9)();
            print(captures[0], captures[1].id, captures[2], captures[3], captures[5], captures[6]);
            print(mixed(2, 0)()[2], mixed(3, 0)()[7], mixed(4, 0)()[2]);
            const doubles = bind([0.75, 1.5], 5, lane);
            print(doubles(1, 2)()[2]);
            let reads = 0;
            Object.defineProperty(items, "1", { get() { ++reads; return 3; } });
            print(scan(0, 8)()[7], reads);
            const other = bind([0], -0, lane);
            print(Object.is(other(0, 1)()[0], -0));
            "#,
            None,
            2,
            0,
        );
        if std::env::var_os("IBEX_JIT_NO_CAPTURE_CALL").is_none()
            && std::env::var_os("IBEX_JIT_NO_CAPTURE_REGION").is_none()
        {
            assert!(super::DIRECT_CALL.get());
        }
    }

    #[test]
    fn shared_call_rechecks_both_instance_and_target() {
        super::SHARED_CALL.set(false);
        super::super::tests::compare_refill(
            r#"
            function bind(data, mark) {
                var scan;
                scan = function(i, flag) {
                    var next, key, value;
                    key = i;
                    value = data[i];
                    next = function(x, y) {
                        var current, inner;
                        current = data[x];
                        inner = function() { return [mark, value, key, current, next, inner]; };
                        if (y === false) return inner;
                        return scan(x, false);
                    };
                    return next(value, flag);
                };
                return [scan, function(f) { scan = f; }];
            }
            const a = bind([1, 0], 7), b = bind([2, 0, 1], 17);
            for(let n=0;n<16;n++) print(a[0](0,true)()[0]);
            a[1](b[0]);
            print(a[0](0,true)()[0]);
            a[1]((x,y) => [x,y]);
            print(a[0](0,true));
            "#,
            None,
            2,
            0,
        );
        if std::env::var_os("IBEX_JIT_NO_CAPTURE_CALL").is_none()
            && std::env::var_os("IBEX_JIT_NO_CAPTURE_REGION").is_none()
        {
            assert!(super::SHARED_CALL.get());
        }
    }

    #[test]
    fn overlapping_capture_groups_keep_tail_order_and_boxed_fallbacks() {
        super::super::tests::compare_refill(
            r#"
            function bind(a,b,c,d,e,f,g,h,i,j,k) {
                return [
                    () => [a,b,c,d,e],
                    () => [a,b,c,d,e,f],
                    () => [a,b,c,d,e,f,g],
                    () => [a,b,c,d,e,f,g,h,i,j,k]
                ];
            }
            const row = [{},-268435456,{},1,{},268435455,{},-1,{},2,{}];
            for (let x of [3, -0, 0.25, null, "tail", NaN]) {
                row[4] = row[10] = x;
                for (const read of bind(...row)) {
                    let a = read();
                    for (let j = 0; j < a.length; j++)
                        if (!Object.is(a[j], row[j])) throw j;
                }
            }
            print(row.length);
            "#,
            None,
            2,
            0,
        );
    }

    #[test]
    fn nested_captures_preserve_aliases_identity_and_boxed_inputs() {
        compare(
            r#"
            function bind(items, weight, lane) {
                return function scan(i, extra) {
                    var next, value;
                    while (true) {
                        if (i >= 0) {
                            value = items[i];
                            if (value !== false) {
                                next = function() { return [weight, lane, value, extra, i, next]; };
                                return next;
                            }
                            i = i - 1;
                        } else return null;
                    }
                };
            }
            let n = 0, calls = 0;
            const arr = [3, false];
            for (let i=0; i<3; i++) {
                const run = bind(arr, i, {});
                const x = run(1, i);
                const y = run(1, i+1);
                const v = x();
                if (v[0]===i && v[2]===3 && v[3]===i && v[4]===0 && v[5]===x && x!==y) n++;
            }
            const x=bind(arr,-0,NaN)(1,3.5)();
            print(n, Object.is(x[0],-0), Number.isNaN(x[1]), x[3]);
            Object.defineProperty(arr,'1',{get(){calls++; throw 31;}});
            try { bind(arr,1,1)(1,1); } catch (e) { print(e,calls); }
        "#,
            false,
        );
    }

    #[test]
    fn prototype_and_accessor_changes_resume_at_the_read() {
        compare(
            r#"
            function Link() {}
            function bind(table, lane, end) {
                return function visit(row, i) {
                    var current, next;
                    while (true) {
                        if (row instanceof Link) {
                            current = row.v;
                            if (table[current] !== false) {
                                next = function() {
                                    return row.v + current + table[current] + lane + end + (next === null);
                                };
                                return next();
                            }
                            row = row.next;
                        } else return -1;
                    }
                }
            }
            const tail = Object.create(Link.prototype);
            tail.v = 0;
            tail.next = null;
            const row = Object.create(Link.prototype);
            row.v = 1;
            row.next = tail;
            let count = 0;
            const run = bind([7,false], 10, 5);
            for(let i=0;i<5;i++) count+=run(row,i);
            print(count,run(null,1));
            let seen=0;
            Object.defineProperty(row,"v",{get(){seen++;return 0;}});
            print(run(row,2),seen);
            Object.defineProperty(Link,Symbol.hasInstance,{value(){seen++;return false;}});
            print(run(row,2),seen);
        "#,
            false,
        );
    }
}

// @ref LLP 0032.003#2.3 — start at the existing capture boundary. Preserve
// all guest registers at each operation so fallbacks after a push, call or
// enumeration never replay the earlier work.
#[derive(Clone, Copy, PartialEq)]
enum Entry {
    Prefix,
    Walk,
    Increment,
}

fn keys(vm: &Vm, module: u32, id: u32, code: &[DecodedInst], entry: Entry) -> Option<Region> {
    use Op::*;
    let resume = entry == Entry::Increment;
    if code.len() > 128 || vm.profiler.is_some() {
        return None;
    }
    let loop_start = code.iter().position(
        |d| matches!(d.op, CallBuiltin { bid, argc: 1, .. } if bid == BuiltinId::ForInKeys as u16),
    )? + 1;
    let [len, zero, less, jump, first, has, ..] = code.get(loop_start..)? else {
        return None;
    };
    let GetLength { dst: limit, .. } = len.op else {
        return None;
    };
    let LoadZero(index) = zero.op else {
        return None;
    };
    if less.op
        != (JLessN {
            a: index,
            b: limit,
            target: first.pc,
        })
        || !matches!(jump.op, Jmp { .. })
        || !matches!(first.op, GetByVal { .. })
        || !matches!(has.op, In { .. })
    {
        return None;
    }
    let end = code.iter().position(
        |d| matches!(d.op, IncAndJLessN { target, .. } if target == first.pc && target < d.pc),
    )?;
    let header = if resume {
        if !matches!(
            code.get(end.checked_sub(1)?)?.op,
            Call2 { .. } | Call3 { .. } | Call1 { .. } | Call { .. }
        ) {
            return None;
        }
        code[end].pc
    } else {
        code.get(1)?.pc
    };
    let body = code.get(1..=end)?;
    let back = body.binary_search_by_key(&first.pc, |d| d.pc).ok()?;
    let view = vm.modules.get(module as usize)?.view();
    let bytes = view.function_code(&view.function_meta(id)?)?;
    if code.last()?.pc + code.last()?.len != bytes.len()
        || !ibex_bc::decode::distinct_inline_caches(bytes, code)
        || body
            .iter()
            .any(|d| matches!(d.op, PutByVal { .. } | CallProp1 { .. }))
        || !code[1..loop_start]
            .iter()
            .any(|d| matches!(d.op, Call1 { .. }))
    {
        return None;
    }
    if body.len() > 48
        || !body.iter().any(|d| matches!(d.op, CallProp2 { .. }))
        || std::env::var_os("IBEX_JIT_NO_KEY_WALK").is_some()
    {
        return None;
    }
    let mut exit = code.get(end + 1)?.pc;
    let mut b = Baseline::new(vm, module, view);
    let visitor = if entry != Entry::Prefix {
        ascii::visitor(vm, module, id, code, end.checked_sub(1)?)
    } else {
        None
    };
    b.prologue(true, visitor.is_some());
    b.set_metadata(id)?;
    let mut a = X64Asm::new(&mut b.buf);
    let labels: Vec<_> = body.iter().map(|_| a.buf.new_label()).collect();
    let completed = a.buf.new_label();
    if resume {
        a.jmp(*labels.last()?);
    }
    for (i, d) in body.iter().enumerate() {
        a.buf.bind(labels[i]);
        if resume && i < back {
            continue;
        }
        let miss = resume_at(&mut a, b.done, d.pc);
        if entry == Entry::Walk
            && i + 2 == loop_start
            && matches!(d.op, CallBuiltin { .. })
            && let Some(visitor) = &visitor
            && let Some(pair) = fields::select((vm, module, id), code, i + 1, visitor)
        {
            pair.emit(&mut a, visitor, completed)?;
            #[cfg(test)]
            PAIR_WALK.set(true);
        }
        if entry != Entry::Prefix && matches!(d.op, In { .. }) {
            finish::own_read(&mut a, (vm, module, id), &body[i..], &labels[i..]);
        }
        if matches!(d.op, IncAndJLessN { .. }) && d.pc != code[end].pc {
            return None;
        }
        if let Some(pc) = d.op.jump_target()
            && !matches!(d.op, IncAndJLessN { .. })
        {
            if pc <= d.pc {
                return None;
            }
            let taken = match body.binary_search_by_key(&pc, |d| d.pc) {
                Ok(k) => labels[k],
                Err(_) => resume_at(&mut a, b.done, pc),
            };
            if matches!(d.op, JLessN { .. }) {
                map_scan::emit(&mut a, d.op, id, vm, module, miss, Some(taken))?;
            } else {
                pop::walk_branch(&mut a, d.op, taken, miss);
            }
            continue;
        }
        match d.op {
            LoadZero(_) | LoadNull(_) | Mov { .. } => {
                let r = move_or_literal(&mut a, d.op)?;
                a.mov_mr64(REGS, offset(r), SCR0);
            }
            LoadCell { dst, cell } => {
                read_cell(&mut a, REGS, cell, miss);
                a.mov_mr64(REGS, offset(dst), SCR0);
            }
            GetById { dst, obj, ic, atom } => {
                forward::array_method(
                    &mut a,
                    (vm, module, id),
                    obj,
                    atom,
                    ic,
                    BuiltinId::ArrayPush,
                    miss,
                )?;
                a.mov_mr64(REGS, offset(dst), SCR0);
            }
            Call1 { .. } => {
                memo_call(&mut a, (vm, module, id), &code[..=i], d.op, miss)?;
            }
            Call3 { .. } if i + 2 == end && visitor.is_some() => {
                visitor.as_ref()?.emit(&mut a, miss)?;
                #[cfg(test)]
                TEXT_VISITOR.set(true);
            }
            // @ref LLP 0032.003#2.3 — the compiler boxes the RHS once.
            // ToObject preserves an object. Leave primitive boxing to the VM.
            CallBuiltin { dst, bid, base, argc: 1 }
                if i + 3 == loop_start && bid == BuiltinId::ObjectAssign as u16
                    && matches!(code[loop_start - 1].op, CallBuiltin { base, .. } if base == dst) =>
            {
                a.mov_rm64(SCR0, REGS, offset(base));
                check_tag(&mut a, VAL_PTAG_OBJECT);
                a.jcc(Cc::Ne, miss);
                a.mov_mr64(REGS, offset(dst), SCR0);
            }
            // Only the matched enumeration and length are eligible. No
            // other iteration pattern can use a partial copy of this loop.
            CallBuiltin { .. } if i + 2 != loop_start => return None,
            GetLength { .. } if d.pc != len.pc => return None,
            CallBuiltin { .. }
            | CallThis1 { .. }
            | GetLength { .. }
            | In { .. }
            | GetByVal { .. }
            | LoadStr { .. }
            | CallProp2 { .. }
            | IncAndJLessN { .. } => {
                let edge = if let IncAndJLessN { .. } = d.op {
                    // The shared increment tests for a spare tick before
                    // storing the incremented index. Charge only a taken edge.
                    let edge = a.buf.new_label();
                    a.buf.set_section(Section::Far);
                    a.buf.bind(edge);
                    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
                    a.jmp(labels[back]);
                    a.buf.set_section(Section::Hot);
                    Some(edge)
                } else {
                    None
                };
                key_scan::emit(
                    &mut a,
                    (body, i, &labels),
                    vm,
                    (module, id, None, None),
                    miss,
                    edge,
                    (miss, miss),
                )?;
            }
            _ => a.jmp(miss),
        }
    }
    a.buf.bind(completed);
    if entry != Entry::Prefix {
        exit = finish::emit(&mut a, (vm, module, id), b.done, code, end + 1)?;
    }
    a.mov_ri32(SCR0, exit as i32);
    Some((header as u32, b.finish(id)?))
}

// The child probe cannot invoke a getter, allocate, or mutate the map.
// Commit a single call tick only when the cached return value is known.
pub(super) fn memo_call(
    a: &mut X64Asm<'_>,
    (vm, module, id): (&Vm, u32, u32),
    prefix: &[DecodedInst],
    op: Op,
    miss: Label,
) -> Option<()> {
    let Op::Call1 { dst, callee, a0 } = op else {
        return None;
    };
    let child = leaf::candidate(vm, module, id, prefix, callee)?;
    let (slots, insts) = verified_leaf(vm, module, child)?;
    let meta = vm
        .modules
        .get(module as usize)?
        .view()
        .function_meta(child)?;
    if meta.num_params != 1 {
        return None;
    }
    let probe = lookup::map_probe(vm, module, child, &meta, &insts)?;
    guard_call_stack(a, miss, i32::from(slots));
    a.mov_rm64(SCR0, REGS, offset(callee));
    guard_closure(a, child, miss);
    let frame = Inline {
        miss,
        closure: (REGS, offset(callee)),
        numeric: false,
    };
    probe.emit(a, Some(frame), a0, miss, miss);
    a.mov_rr(SCR1, SCR0);
    charge_backedge(a, miss);
    a.mov_mr64(REGS, offset(dst), SCR1);
    Some(())
}

#[cfg(test)]
#[test]
fn filtered_enumeration_preserves_completed_pushes_and_method_changes() {
    let enabled = std::env::var_os("IBEX_JIT_NO_KEY_WALK").is_none();
    super::tests::compare_refill(
        r#"
        function setup() {
            let tab=[new Map([["x","X"]])], has=Object.prototype.hasOwnProperty;
            let convert=function read(k) {
                let v=tab[0].get(k);
                if(v===undefined) {v="?";tab[0].set(k,v);}
                return v;
            };
            function walk(out,src,name) {
                out.push(convert(name));
                let sum=null;
                for(const key in src) {
                    if(has.call(src,key)) {
                        let v=src[key];
                        if(v!=null) sum=v;
                    }
                }
                return sum;
            }
            return {walk, set(f){convert=f;}, setHas(f){has=f;}, tab};
        }
        const g=setup(), out=[];
        for(let i=0;i<32;i++) print(g.walk(out,{a:i,b:3,c:null},"x"));
        print(g.walk(out,{a:1,b:2},"z"));
        const obj=Object.create({b:77});
        obj.a=17;
        print(g.walk(out,obj,"x"));
        const own={a:1,get b(){out.push("getter");return 9;}};
        print(g.walk(out,own,"x"));
        g.tab[0].get=k=>k+"!";
        print(g.walk(out,{a:1,b:2},"z"));
        g.set(k=>k+k);
        g.setHas(()=>false);
        print(g.walk(out,{a:1,b:2},"x"));
        print(out.join("|"));
    "#,
        enabled.then_some(false),
        4,
        0,
    );
}

// @ref LLP 0032.003#2.3 — the unsigned index already fits in 31 bits.
// Test the actual index directly against both lengths without adding one.
pub(super) fn indexed_storage(a: &mut X64Asm<'_>, obj: u8, miss: Label) {
    if std::env::var_os("IBEX_JIT_NO_VALUE_BOUNDS").is_some() {
        a.lea(SCR3, INDEX, 1);
        return storage(a, obj, SCR3, SCR2, miss);
    }
    const {
        assert!(VAL_PTAG_OBJECT == (-2i64 as u64) << 48);
        assert!(VAL_PTAG_MASK == 0xffff_0000_0000_0000);
    }
    a.mov_rm32(SCR0, REGS, offset(obj));
    a.cmp16_mi8(REGS, offset(obj) + 6, -2);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.and32_ri(SCR1, 0xffff00ff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
    // Rotating places the kind and indexed-property flag above
    // the elements kind. An unsigned range then checks all three.
    a.ror32_imm(SCR1, 16);
    a.sub_ri32(
        SCR1,
        (i32::from(CELL_ARRAY) << 16) | ElementsKind::PackedValues as i32,
    );
    a.cmp32_ri(
        SCR1,
        ElementsKind::HoleyValues as i32 - ElementsKind::PackedValues as i32,
    );
    a.jcc(Cc::A, miss);
    a.cmp_rm_sib(false, INDEX, R_CAGE, SCR0, 4);
    a.jcc(Cc::Ae, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    a.cmp_rm_sib(false, INDEX, R_CAGE, SCR1, SVA_OFF_LEN as i32);
    a.jcc(Cc::Ae, miss);
    a.lea_sib(SCR2, R_CAGE, SCR1, 1, SVA_OFF_DATA as i32);
}
