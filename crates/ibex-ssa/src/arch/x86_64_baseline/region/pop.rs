//! @ref LLP 0032.003#2.3 — preserve each committed pop across callback exits.
mod visitor;

use super::*;

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    sampled_pc: Option<u32>,
    primary: Option<u32>,
) -> Option<Region> {
    let view = vm.modules.get(module as usize)?.view();
    for d in code {
        let (Op::Jmp { target } | Op::Jmp32 { target }) = d.op else {
            continue;
        };
        // An existing backedge must be nested inside this loop. With no
        // inner region, stay at the sampled header or inspect the whole
        // function on entry.
        if target == 0
            || target >= d.pc
            || match primary {
                Some(pc) => !(target + 1..d.pc).contains(&(pc as usize)),
                None => sampled_pc.is_some_and(|pc| pc as usize != target),
            }
        {
            continue;
        }
        let start = code.binary_search_by_key(&target, |i| i.pc).ok()?;
        if !matches!(code[start].op, Op::GetLength { .. } | Op::LoadZero(_)) {
            continue;
        }
        if !code[start..].iter().take(24).any(|i| {
            matches!(i.op, Op::CallProp0 { atom, .. }
                if view.string_to_rust(u32::from(atom)).as_deref() == Some("pop"))
        }) {
            continue;
        }
        if std::env::var_os("IBEX_JIT_NO_POP").is_some() {
            return None;
        }
        if let Some(compiled) = emit(Baseline::new(vm, module, view), id, code, start) {
            return Some((target as u32, compiled));
        }
    }
    None
}

// Some captures keep the callback in a one-element array. The contents
// select a candidate only. Guard the actual callee before reading any of
// its captures, even when the frame already has the same function ID.
fn target(b: &Baseline<'_>, id: u32, prefix: &[DecodedInst], callee: u8) -> Option<Target> {
    let child = leaf::candidate(b.vm, b.module, id, prefix, callee).or_else(|| {
        let mut r = callee;
        let mut index = None;
        for i in prefix.iter().rev() {
            match i.op {
                Op::GetByIdx { dst, obj, idx } if dst == r => {
                    index = Some(idx);
                    r = obj;
                }
                Op::GetUpvals { dst, start, count } if r >= dst && r - dst < count => {
                    let uv = start.checked_add(r - dst)?;
                    let fp = crate::snapshot::compiling_frame(b.vm, b.module, id)?;
                    let sv = forward::sample_upval(b.vm, b.module, fp.closure, uv)?;
                    let arr =
                        ibex_vm::array_generic::is_array_cell(b.vm, b.vm.unpack_small_value(sv))?;
                    let v = ibex_vm::array::array_get(b.vm, arr, index? as usize);
                    return Some(forward::closure(b.vm, b.module, v)?.header.extra);
                }
                _ => {}
            }
        }
        None
    })?;
    let (regs, body) = verified_leaf(b.vm, b.module, child)?;
    Some(Target {
        id: child,
        regs,
        body,
    })
}

// The live data read has ruled out getters. A packed non-hole element
// needs no prototype check. Commit length and storage changes together,
// then put the popped value in the guest register before any other exit.
fn pop(a: &mut X64Asm<'_>, site: (&Vm, u32, u32), read: Op, miss: Label) -> Option<()> {
    let Op::CallProp0 { obj, atom, ic, .. } = read else {
        return None;
    };
    forward::array_method(a, site, obj, atom, ic, BuiltinId::ArrayPop, miss)?;
    guard_native_fn(a, BuiltinId::ArrayPop as u32, miss);
    array(a, obj, miss);
    pop_value(a, miss);
    Some(())
}

// @ref LLP 0032.002#2.4 — a stack wrapper can finish with the same packed
// pop. Every guard precedes the mutation, so a miss restarts at LoadThis.
pub(in super::super) fn wrapper(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let [load, field, call, ret] = code else {
        return None;
    };
    let Op::LoadThis(this) = load.op else {
        return None;
    };
    let Op::GetById {
        dst: recv,
        obj,
        ic: read,
        ..
    } = field.op
    else {
        return None;
    };
    let Op::CallProp0 {
        dst,
        obj: array,
        atom,
        ic,
    } = call.op
    else {
        return None;
    };
    let view = vm.modules.get(module as usize)?.view();
    if meta.num_params != 0
        || this != obj
        || recv != array
        || ret.op != Op::Ret(dst)
        || view.string_to_rust(u32::from(atom))? != "pop"
        || std::env::var_os("IBEX_JIT_NO_POP").is_some()
    {
        return None;
    }
    let field = forward::ObjectSlot::own(vm, module, id, read)?;
    let method = forward::ObjectSlot::prototype(vm, module, id, ic, BuiltinId::ArrayPop)?;
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    b.exits = 1;
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let mut a = X64Asm::new(&mut b.buf);
    a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
    forward::untag_object(&mut a, miss);
    field.read(&mut a, miss);
    a.mov_mr64(REGS, offset(recv), SCR0);
    forward::array_prototype(&mut a, recv, miss);
    a.mov32_rr(INDEX, SCR0);
    a.mov32_rr(SCR0, SCR2);
    method.read(&mut a, miss);
    guard_native_fn(&mut a, BuiltinId::ArrayPop as u32, miss);
    a.mov32_rr(SCR0, INDEX);
    array_header(&mut a, miss);
    pop_value(&mut a, miss);
    b.finish(id)
}

// SCR0, SCR1 and SCR2 hold the checked array offset, header and length.
pub(in super::super) fn pop_value(a: &mut X64Asm<'_>, miss: Label) {
    a.and32_ri(SCR1, 0xffff_0000 | C_FLAG_FROZEN);
    a.cmp32_ri(SCR1, (ElementsKind::PackedValues as i32) << 16);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    a.add_rr(SCR1, R_CAGE);
    a.mov_rm32(SCR3, SCR1, SVA_OFF_LEN as i32);
    a.cmp32_rr(SCR2, SCR3);
    a.jcc(Cc::A, miss);
    a.add_ri32(SCR2, -1);
    a.mov_rm32_sib(SCR3, SCR1, SCR2, 4, SVA_OFF_DATA as i32);
    a.cmp32_ri(SCR3, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
    a.mov_mr32_sib(R_CAGE, SCR0, 1, 4, SCR2);
    a.mov_mr32(SCR1, SVA_OFF_LEN as i32, SCR2);
    a.mov_ri32(SCR0, SV_EMPTY_BITS as i32);
    a.mov_mr32_sib(SCR1, SCR2, 4, SVA_OFF_DATA as i32, SCR0);
    a.mov32_rr(SCR0, SCR3);
    call_vm_stub(a, JitStubId::UnpackSv, SCR1);
}

// @ref LLP 0032.003#2.3 — the length of an ordinary array is a u32.
// Use the pop's existing nonzero test for 0 < length, with the original
// operands in the frame if dispatch must complete the branch.
fn length_pop(
    a: &mut X64Asm<'_>,
    (vm, module, id): (&Vm, u32, u32),
    code: &[DecodedInst],
    pos: usize,
    miss: Label,
    done: Label,
) -> Option<usize> {
    let [get, zero, branch, ..] = &code[pos..] else {
        return None;
    };
    let Op::GetLength { dst: n, obj } = get.op else {
        return None;
    };
    let Op::LoadZero(z) = zero.op else {
        return None;
    };
    let Op::JLessN { a: x, b: y, target } = branch.op else {
        return None;
    };
    if target <= branch.pc || x != z || y != n || n == z || obj == n || obj == z {
        return None;
    }
    let call = code.binary_search_by_key(&target, |i| i.pc).ok()?;
    let Op::CallProp0 {
        dst,
        obj: r,
        ic,
        atom,
    } = code[call].op
    else {
        return None;
    };
    if obj != r
        || vm
            .modules
            .get(module as usize)?
            .view()
            .string_to_rust(atom.into())?
            != "pop"
    {
        return None;
    }
    let slot = forward::ObjectSlot::prototype(vm, module, id, ic, BuiltinId::ArrayPop)?;
    // No effects or safepoints between these guards and the element load.
    // A mutable intrinsic slot must still supply the current method.
    forward::array_prototype(a, obj, miss);
    if !slot.fixed(vm, module, atom, BuiltinId::ArrayPop) {
        a.mov32_rr(Gpr::R8, SCR0);
        a.mov32_rr(SCR0, SCR2);
        slot.read(a, miss);
        crate::arch::x86_64_call::guard_known_native(a, BuiltinId::ArrayPop as u32, miss);
        a.mov32_rr(SCR0, Gpr::R8);
    }
    array_header(a, miss);
    a.cvtsi2sd_r64(F_SCR0, SCR2);
    a.movq_gpr_xmm(Gpr::R8, F_SCR0);
    a.mov_mr64(REGS, offset(n), Gpr::R8);
    a.xor32_rr(Gpr::R8, Gpr::R8);
    a.mov_mr64(REGS, offset(z), Gpr::R8);
    let branch_miss = resume_at(a, done, branch.pc);
    pop_value(a, branch_miss);
    a.mov_mr64(REGS, offset(dst), SCR0);
    Some(call + 1)
}

// A conditional push before the callback has two separate replay
// points. Preserve the loaded method on a call miss, and never retry
// the push after it has succeeded.
fn optional_push(
    a: &mut X64Asm<'_>,
    site: (&Vm, u32, u32),
    code: &[DecodedInst],
    done: Label,
    miss: Label,
) -> Option<()> {
    let [get, call] = code else {
        return None;
    };
    // @ref LLP 0001#3.4 — a propagated null marker can feed a direct method call.
    if let (Op::LoadNull(marker), Op::CallProp2 { dst, obj, atom, ic, a0, a1 }) = (get.op, call.op)
        && marker == a1
    {
        forward::untag_object(a, miss);
        a.mov_ri64(SCR0, VAL_ETAG_NULL);
        a.mov_mr64(REGS, offset(marker), SCR0);
        let fail = resume_at(a, done, call.pc);
        forward::array_method(a, site, obj, atom, ic, BuiltinId::ArrayPush, fail)?;
        map_scan::native(a, BuiltinId::ArrayPush, obj, &[a0, a1], fail);
        a.mov_mr64(REGS, offset(dst), SCR0);
        return Some(());
    }
    let (
        Op::GetById {
            obj,
            atom,
            ic,
            dst: method,
        },
        Op::CallThis2 {
            dst,
            callee,
            this_r,
            a0,
            a1,
        },
    ) = (get.op, call.op)
    else {
        return None;
    };
    if method != callee {
        return None;
    }
    forward::untag_object(a, miss);
    let failure = resume_at(a, done, get.pc);
    forward::array_method(a, site, obj, atom, ic, BuiltinId::ArrayPush, failure)?;
    a.mov_mr64(REGS, offset(method), SCR0);
    let fail = resume_at(a, done, call.pc);
    map_scan::native(a, BuiltinId::ArrayPush, this_r, &[a0, a1], fail);
    a.mov_mr64(REGS, offset(dst), SCR0);
    Some(())
}

// @ref LLP 0032.003#2.3 — captured destructuring targets live across exits.
// Reserve consecutive uninitialized cells together. The only possible
// misses precede the original LoadUndef, with no change to the frame.
pub(super) fn fresh_cells(
    a: &mut X64Asm<'_>,
    code: &[DecodedInst],
    src: u8,
    fresh: &mut RegSet,
    miss: Label,
) -> Option<usize> {
    let count = code
        .iter()
        .take(8)
        .take_while(
            |d| matches!(d.op, Op::NewCell { dst, src: value } if value == src && dst != src),
        )
        .count();
    if count == 0 || std::env::var_os("IBEX_JIT_NO_POP_CELLS").is_some() {
        return None;
    }
    use crate::arch::x86_64_alloc::fresh::{init_cell, reserve_cells};
    let wide = reserve_cells(a, count, miss);
    for (i, d) in code[..count].iter().enumerate() {
        let Op::NewCell { dst, .. } = d.op else {
            return None;
        };
        fresh.insert(dst);
        init_cell(a, i, wide);
        a.mov_mr64(REGS, offset(dst), SCR3);
    }
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    Some(count)
}

fn emit(
    mut b: Baseline<'_>,
    id: u32,
    code: &[DecodedInst],
    mut pos: usize,
) -> Option<CompiledCode> {
    b.prologue(true, true);
    let again = b.buf.new_label();
    b.buf.bind(again);
    let header = code[pos].pc;
    b.set_metadata(id)?;
    let mut a = X64Asm::new(&mut b.buf);
    let site = (b.vm, b.module, id);
    let mut popped = false;
    let mut fresh = RegSet::EMPTY;
    let mut remaining = 24usize;
    while remaining > 0 {
        remaining -= 1;
        let di = code.get(pos)?;
        let miss = resume_at(&mut a, b.done, di.pc);
        if di.pc == header
            && std::env::var_os("IBEX_JIT_NO_ARRAY_METHOD").is_none()
            && std::env::var_os("IBEX_JIT_NO_LENGTH_POP").is_none()
            && let Some(next) = length_pop(&mut a, site, code, pos, miss, b.done)
        {
            pos = next;
            remaining -= 3;
            popped = true;
            continue;
        }
        let mut taken = false;
        let dst = match di.op {
            Op::LoadUndef(dst) if !popped => {
                let n = fresh_cells(&mut a, &code[pos + 1..], dst, &mut fresh, miss)?;
                remaining = remaining.checked_sub(n)?;
                pos += n;
                Some(dst)
            }
            Op::StoreCell { cell, val } if fresh.contains(cell) => {
                // All intervening paths are noncollecting. A value that
                // needs boxing resumes here, after the pop and field read.
                a.mov_rm64(SCR0, REGS, offset(val));
                call_vm_stub(&mut a, JitStubId::PackSv, SCR1);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::E, miss);
                a.mov_rm32(SCR1, REGS, offset(cell));
                a.mov_mr32_sib(R_CAGE, SCR1, 1, UPVAL_OFF_VALUE as i32, SCR0);
                None
            }
            Op::LoadCell { dst, cell } if fresh.contains(cell) => {
                a.mov_rm32(SCR1, REGS, offset(cell));
                a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, UPVAL_OFF_VALUE as i32);
                call_vm_stub(&mut a, JitStubId::UnpackSv, SCR1);
                Some(dst)
            }
            Op::GetLength { dst, obj } => {
                array(&mut a, obj, miss);
                a.cvtsi2sd_r64(F_SCR0, SCR2);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                Some(dst)
            }
            Op::LoadNull(dst) => {
                a.mov_ri64(SCR0, VAL_ETAG_NULL);
                Some(dst)
            }
            Op::LoadZero(dst) => {
                a.xor32_rr(SCR0, SCR0);
                Some(dst)
            }
            Op::Ge { a: x, b: y, .. } | Op::JLessN { a: x, b: y, .. } => {
                a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                for (r, reg) in [(x, F_SCR0), (y, F_SCR1)] {
                    a.mov_rm64(SCR0, REGS, offset(r));
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::Ae, miss);
                    a.movq_xmm_gpr(reg, SCR0);
                }
                if let Op::Ge { dst, .. } = di.op {
                    a.ucomisd(F_SCR0, F_SCR1);
                    a.setcc(Cc::Ae, SCR0);
                    a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                    a.or_rr(SCR0, SCR1);
                    Some(dst)
                } else {
                    a.ucomisd(F_SCR1, F_SCR0);
                    a.jcc(Cc::Be, miss);
                    taken = true;
                    None
                }
            }
            Op::JStrictNeqI8 { a: x, imm: 0, .. } => {
                a.mov_rm64(SCR0, REGS, offset(x));
                // Drop only the sign bit. Both +0 and -0 compare equal.
                a.add_rr(SCR0, SCR0);
                a.jcc(Cc::E, miss);
                taken = true;
                None
            }
            Op::CallProp0 { dst, atom, .. }
                if !popped && b.view.string_to_rust(atom as u32)? == "pop" =>
            {
                pop(&mut a, site, di.op, miss)?;
                popped = true;
                Some(dst)
            }
            Op::JStrictNeq { a: x, b: y, .. } => {
                a.mov_rm64(SCR0, REGS, offset(x));
                a.mov_rm64(SCR1, REGS, offset(y));
                call_vm_stub(&mut a, JitStubId::StrictEq, Gpr::Rdi);
                a.test32_rr(SCR0, SCR0);
                if popped
                    && let Some(leave) =
                        visitor::leave(b.vm, b.module, id, &code[pos + 1..], header)
                {
                    let unequal = a.buf.new_label();
                    a.jcc(Cc::E, unequal);
                    leave.emit(&mut a, site, b.done, again)?;
                    a.buf.bind(unequal);
                } else {
                    a.jcc(Cc::Ne, miss);
                }
                taken = true;
                None
            }
            Op::JTrue { cond, .. } | Op::JFalse { cond, .. } => {
                let test = matches!(di.op, Op::JTrue { .. });
                a.mov_rm64(SCR0, REGS, offset(cond));
                if !test {
                    let ok = a.buf.new_label();
                    a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::E, ok);
                    a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                    a.cmp_rr(SCR0, SCR1);
                    if let Some(arm) = code.get(pos + 1..pos + 3)
                        && arm[1].pc + arm[1].len == di.op.jump_target()?
                        && matches!(arm[1].op, Op::CallThis2 { .. } | Op::CallProp2 { .. })
                    {
                        a.jcc(Cc::E, ok);
                        optional_push(&mut a, site, arm, b.done, miss)?;
                        fresh = RegSet::EMPTY;
                    } else {
                        a.jcc(Cc::Ne, miss);
                    }
                    a.buf.bind(ok);
                } else {
                    a.mov_ri64(SCR1, VAL_ETAG_TRUE);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::Ne, miss);
                }
                taken = true;
                None
            }
            Op::RequireObject { src } => {
                a.mov_rm64(SCR0, REGS, offset(src));
                forward::untag_object(&mut a, miss);
                None
            }
            Op::GetById { dst, obj, ic, atom } => {
                if let Some(slot) = forward::ObjectSlot::own(b.vm, b.module, id, ic) {
                    a.mov_rm64(SCR0, REGS, offset(obj));
                    slot.read_value(&mut a, miss);
                } else {
                    a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                    data_property(&mut a, id, atom, ic, false, miss)?;
                }
                Some(dst)
            }
            Op::Call1 { dst, callee, a0 } if popped => {
                let child = target(&b, id, &code[..pos], callee)?;
                b.unary_callback(id, miss, callee, dst, a0, &child)?;
                visitor::extend(&mut b, id, &code[pos + 1..], dst, header, again)?;
                return b.finish(id);
            }
            _ => return None,
        };
        if let Some(dst) = dst {
            fresh.remove(dst);
            a.mov_mr64(REGS, offset(dst), SCR0);
        }
        pos = if taken {
            let t = di.op.jump_target()?;
            if t <= di.pc {
                return None;
            }
            code.binary_search_by_key(&t, |i| i.pc).ok()?
        } else {
            pos + 1
        };
    }
    None
}

// @ref LLP 0032.003#2.3 — the conditional backedge has already paid
// for this iteration. The guest frame holds each completed operation.
pub(super) fn walk(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    sample: Option<u32>,
) -> Option<Region> {
    let v = vm.modules.get(module as usize)?.view();
    let meta = v.function_meta(id)?;
    if !ordinary_flags(&meta) {
        return None;
    }
    for (i, d) in code.iter().enumerate() {
        let Op::JStrictNeq { target, .. } = d.op else {
            continue;
        };
        if target == 0 || target >= d.pc || sample.is_some_and(|s| s as usize != target) {
            continue;
        }
        let start = code.binary_search_by_key(&target, |x| x.pc).ok()?;
        let body = &code[start..i];
        let after_step = match body {
            [a, b, c, rest @ ..]
                if matches!(a.op, Op::Mov { .. })
                    && matches!(b.op, Op::LoadI8 { imm: 1, .. })
                    && matches!(
                        c.op,
                        Op::CallBuiltin {
                            bid: C_BID_BIGINT_STEP,
                            argc: 2,
                            ..
                        }
                    ) =>
            {
                rest
            }
            [a, rest @ ..] if matches!(a.op, Op::AddI8N { imm: 1, .. } | Op::IncDec { delta: 1, .. }) => rest,
            _ => continue,
        };
        let mut check = after_step
            .iter()
            .skip_while(|x| matches!(x.op, Op::Mov { .. }));
        if !matches!(check.next()?.op, Op::GetLength { .. }) {
            continue;
        }
        // @ref LLP 0032.003#2.3 — the length test may branch directly.
        // Keep that forward edge separate from the charged loop backedge.
        let cmp = check.next()?;
        let compares = match cmp.op {
            Op::StrictEq { .. } => true,
            Op::JStrictEq { target, .. } | Op::JStrictNeq { target, .. } => {
                cmp.pc < target && target <= d.pc
            }
            _ => false,
        };
        if !compares
            || !body.iter().take(32).any(|x| {
                matches!(x.op, Op::CallProp0 { atom, .. }
                    if v.string_to_rust(atom.into()).as_deref() == Some("pop"))
            })
        {
            continue;
        }
        // A protected setup loop can finish before this walk begins.
        if meta.exc_count > 0
            && v.function_handlers(id)?
                .iter()
                .any(|h| (h.try_start as usize) <= d.pc && target < h.try_end as usize)
        {
            continue;
        }
        if std::env::var_os("IBEX_JIT_NO_WALK").is_some() {
            return None;
        }
        let b = Baseline::new(vm, module, v);
        let lookup = body
            .iter()
            .take(112)
            .any(|x| matches!(x.op, Op::Call { argc: 1, .. }))
            && std::env::var_os("IBEX_JIT_NO_WALK_MAP").is_none();
        let limit = if lookup { 128 } else { 112 };
        let compiled = emit_walk(b, id, code, start, body.len().min(limit), lookup)?;
        return Some((target as u32, compiled));
    }
    None
}

// Compile a bounded acyclic prefix. A guard failure or an unhandled
// operation returns its own PC, never an earlier push, pop or callback.
fn emit_walk(
    mut b: Baseline<'_>,
    id: u32,
    code: &[DecodedInst],
    start: usize,
    n: usize,
    lookup: bool,
) -> Option<CompiledCode> {
    let (vm, module, v) = (b.vm, b.module, b.view);
    let body = &code[start..start + n];
    let extend = std::env::var_os("IBEX_JIT_NO_WALK_CALLBACK").is_none();
    b.prologue(true, extend);
    let mut a = X64Asm::new(&mut b.buf);
    let labels: Vec<_> = (0..=n).map(|_| a.buf.new_label()).collect();
    let mut live = vec![false; n + 1];
    live[0] = true;
    for (i, di) in body.iter().enumerate() {
        if !live[i] {
            continue;
        }
        a.buf.bind(labels[i]);
        let miss = resume_at(&mut a, b.done, di.pc);
        if let Some(pc) = di.op.jump_target() {
            let taken = if pc > di.pc
                && let Ok(j) = body.binary_search_by_key(&pc, |x| x.pc)
            {
                live[j] = true;
                labels[j]
            } else {
                // Replay a backward branch in dispatch for exact fuel.
                miss
            };
            if walk_branch(&mut a, di.op, taken, miss) {
                live[i + 1] = true;
            }
            continue;
        }
        let dst = match di.op {
            Op::LoadI8 { dst, imm } => {
                a.mov_ri64(SCR0, f64::from(imm).to_bits());
                dst
            }
            Op::CallBuiltin {
                dst,
                bid: C_BID_BIGINT_STEP,
                base,
                argc: 2,
            } => leaf::numeric_value(
                &mut a,
                &v,
                Op::AddN {
                    dst,
                    a: base,
                    b: base.checked_add(1)?,
                },
                REGS,
                miss,
            )?,
            Op::GetLength { dst, obj } => {
                array(&mut a, obj, miss);
                a.cvtsi2sd_r64(F_SCR0, SCR2);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                dst
            }
            Op::AddI8N { dst, src, imm }
            | Op::IncDec { dst, old: src, delta: imm @ (-1 | 1) } => {
                a.mov_rm64(SCR0, REGS, offset(src));
                a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ae, miss);
                a.movq_xmm_gpr(F_SCR0, SCR0);
                a.mov_ri64(SCR0, f64::from(imm).to_bits());
                a.movq_xmm_gpr(F_SCR1, SCR0);
                a.addsd(F_SCR0, F_SCR1);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ae, miss);
                dst
            }
            Op::StrictEq { dst, a: x, b: y } | Op::StrictNeq { dst, a: x, b: y } => {
                compare_regs(&mut a, x, y);
                if matches!(di.op, Op::StrictNeq { .. }) {
                    a.mov_ri32(SCR1, 1);
                    a.xor32_rr(SCR0, SCR1);
                }
                a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                a.or_rr(SCR0, SCR1);
                dst
            }
            Op::GetByVal { dst, obj, key } => {
                leaf::compact_index(&mut a, REGS, obj, key, miss);
                dst
            }
            Op::GetById { dst, obj, ic, atom } => {
                if let Some(slot) = forward::ObjectSlot::own(vm, module, id, ic) {
                    a.mov_rm64(SCR0, REGS, offset(obj));
                    slot.read_value(&mut a, miss);
                } else if lookup
                    && let Some(slot) =
                        forward::ObjectSlot::prototype(vm, module, id, ic, BuiltinId::MapGet)
                {
                    a.mov_rm64(SCR0, REGS, offset(obj));
                    map_scan::read_slot(&mut a, slot, true, miss);
                } else if lookup
                    && let Some(slot) =
                        forward::ObjectSlot::prototype(vm, module, id, ic, BuiltinId::FunctionCall)
                {
                    a.mov_rm64(SCR0, REGS, offset(obj));
                    forward::untag_object(&mut a, miss);
                    a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
                    a.cmp32_ri(SCR1, CELL_CLOSURE as i32);
                    a.jcc(Cc::Ne, miss);
                    slot.function_method(&mut a, miss);
                } else {
                    a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                    data_property(&mut a, id, atom, ic, false, miss)?;
                }
                dst
            }
            Op::GetGlobalById { dst, atom, ic } if extend => {
                if let Some(slot) = forward::ObjectSlot::own(vm, module, id, ic) {
                    slot.global(&mut a, miss);
                } else {
                    a.mov_rm32(Gpr::Rdx, R_VM, VM_OFF_GLOBAL_OBJ as i32);
                    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
                    a.or_rr(Gpr::Rdx, SCR1);
                    data_property(&mut a, id, atom, ic, true, miss)?;
                }
                dst
            }
            Op::CallProp1 {
                dst,
                obj,
                atom,
                ic,
                a0,
            } if extend && v.string_to_rust(atom.into())? == "isArray" => {
                if let Some(slot) = forward::ObjectSlot::own(vm, module, id, ic) {
                    a.mov_rm64(SCR0, REGS, offset(obj));
                    slot.static_method(&mut a, miss);
                } else {
                    a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                    data_property(&mut a, id, atom, ic, false, miss)?;
                }
                guard_native_fn(&mut a, BuiltinId::ArrayIsArray as u32, miss);
                forward::is_array(&mut a, REGS, a0, miss);
                dst
            }
            // @ref LLP 0032.003#2.3 — the key expression can change
            // the method. Check the original callee already in the frame.
            // A native lookup consumes no guest call tick.
            Op::Call { dst, base, argc: 1 } if lookup => {
                a.mov_rm64(SCR0, REGS, offset(base));
                map_scan::native(
                    &mut a,
                    BuiltinId::MapGet,
                    base.checked_add(1)?,
                    &[base.checked_add(2)?],
                    miss,
                );
                dst
            }
            Op::Call1 { dst, callee, a0 } if extend => {
                let child = target(&b, id, &code[..start + i], callee)?;
                b.unary_callback(id, miss, callee, dst, a0, &child)?;
                a = X64Asm::new(&mut b.buf);
                live[i + 1] = true;
                continue;
            }
            Op::CallProp0 { dst, atom, .. } if v.string_to_rust(atom.into())? == "pop" => {
                pop(&mut a, (vm, module, id), di.op, miss)?;
                dst
            }
            Op::CallProp1 {
                dst,
                obj,
                atom,
                ic,
                a0,
            } if v.string_to_rust(atom.into())? == "push" => {
                forward::array_method(
                    &mut a,
                    (vm, module, id),
                    obj,
                    atom,
                    ic,
                    BuiltinId::ArrayPush,
                    miss,
                )?;
                map_scan::native(&mut a, BuiltinId::ArrayPush, obj, &[a0], miss);
                dst
            }
            op => match move_or_literal(&mut a, op) {
                Some(dst) => dst,
                None => {
                    a.jmp(miss);
                    continue;
                }
            },
        };
        a.mov_mr64(REGS, offset(dst), SCR0);
        live[i + 1] = true;
    }
    if live[n] {
        a.buf.bind(labels[n]);
        a.mov_ri32(SCR0, code[start + n].pc as i32);
    }
    b.finish(id)
}

fn compare_regs(a: &mut X64Asm<'_>, x: u8, y: u8) {
    a.mov_rm64(SCR0, REGS, offset(x));
    a.mov_rm64(SCR1, REGS, offset(y));
    call_vm_stub(a, JitStubId::StrictEq, Gpr::Rdi);
}

// Return whether control can also reach the following instruction.
pub(super) fn walk_branch(a: &mut X64Asm<'_>, op: Op, taken: Label, miss: Label) -> bool {
    match op {
        Op::Jmp { .. } | Op::Jmp32 { .. } => {
            a.jmp(taken);
            return false;
        }
        Op::JFalse { cond, .. } | Op::JTrue { cond, .. } => {
            let yes = matches!(op, Op::JTrue { .. });
            a.mov_rm64(SCR0, REGS, offset(cond));
            a.mov_ri64(SCR1, VAL_ETAG_FALSE | u64::from(yes));
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::E, taken);
            a.mov_ri64(SCR1, VAL_ETAG_FALSE | u64::from(!yes));
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, miss);
        }
        Op::JNullish { cond, .. } => {
            a.mov_rm64(SCR0, REGS, offset(cond));
            for v in [VAL_ETAG_NULL, VAL_ETAG_UNDEFINED] {
                a.mov_ri64(SCR1, v);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, taken);
            }
        }
        Op::JStrictNeqI8 { a: x, imm: 0, .. } => {
            // Discard the sign bit so both signed zeros fall through.
            a.mov_rm64(SCR0, REGS, offset(x));
            a.add_rr(SCR0, SCR0);
            a.jcc(Cc::Ne, taken);
        }
        Op::JStrictEq { a: x, b: y, .. } | Op::JStrictNeq { a: x, b: y, .. } => {
            compare_regs(a, x, y);
            a.test32_rr(SCR0, SCR0);
            let eq = matches!(op, Op::JStrictEq { .. });
            a.jcc(if eq { Cc::Ne } else { Cc::E }, taken);
        }
        _ => {
            a.jmp(miss);
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::tests::compare;
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};

    #[test]
    fn stack_pop_rechecks_the_receiver_and_method_before_mutation() {
        use super::super::super::{Op, tests::run_mode};
        let src = r#"
            function Stack() { this.items=[]; }
            Stack.prototype.take = function() { return this.items.pop(); };
            const stack = new Stack();
            for (let i=0; i<10; i++) {
                stack.items.push({id:i});
                print(stack.take().id,stack.items.length);
            }
            print(stack.take());
            stack.items = [1,2.25];
            print(stack.take(),stack.items.length);
            stack.items = [42,,];
            print(stack.take(),stack.items.length);
            let gets=0;
            stack.items = [3];
            stack.items.pop = function(){ return ++gets; };
            print(stack.take(),stack.items.length);
            stack.items = Object.freeze([4]);
            try { stack.take(); } catch(e) { print(e.name,stack.items.length); }
            const original = Array.prototype.pop;
            stack.items = [5];
            Array.prototype.pop = function(){ return ++gets; };
            print(stack.take(),stack.items.length);
            Array.prototype.pop = original;
            Object.defineProperty(stack,"items",{get(){ ++gets; return [6]; }});
            print(stack.take(),gets);
        "#;
        for step in [2, 9, u64::MAX] {
            let call = |op| matches!(op, Op::CallProp0 { .. });
            let expected = run_mode(src, step, false, false, call);
            for stress in [true, false] {
                assert_eq!(run_mode(src, step, true, stress, call), expected);
            }
        }
    }

    #[test]
    fn walk_checks_the_saved_method_and_preserves_a_completed_pop() {
        compare(
            r#"
                function walk(nodes, stack, map, i) {
                    let next = -1;
                    do {
                        const last = ++i === nodes.length;
                        let x;
                        if (last) {
                            next = stack.pop();
                            i = -1;
                            x = next;
                        } else {
                            x = nodes[i];
                        }
                        if (x != null) {
                            const h = map.get(x.kind)?.visit;
                            h?.call(map, x, next);
                        }
                    } while (next !== undefined);
                    print(stack.length, next);
                }
                let log = "";
                const m = new Map([["a", {visit(x) {log += this === m ? x.kind : "!";}}]]);
                const nodes = [{kind: "a"}, {kind: "b"}];
                for (let n = 0; n < 6; n++) walk(nodes, [{kind:"a"}], m, -1);
                const patch = {get kind() {
                    m.get = k => ({visit(x) {log += "new";}});
                    return "a";
                }};
                walk(nodes, [patch], m, -1);
                delete m.get;
                const stack = [{get kind() { throw "stop"; }}];
                try { walk(nodes, stack, m, -1); } catch (e) { print(e, stack.length); }
                print(log);
            "#,
            false,
        );
    }

    #[test]
    fn walk_rechecks_the_classifier_after_a_pop() {
        compare(
            r#"
                function walk(nodes, stack, classify, i) {
                    let next = -1;
                    do {
                        const last = ++i === nodes.length;
                        let x;
                        if (last) {
                            next = stack.pop();
                            i = -1;
                            x = next;
                        } else {
                            x = nodes[i];
                        }
                        if (!Array.isArray(x)) {
                            if (!classify(x)) log--;
                            else log++;
                        }
                    } while (next !== undefined);
                    print(stack.length, next);
                }
                let log = 0;
                const valid = new Set(["a", "b"]);
                function test(x) {
                    const k = x?.kind;
                    return typeof k === "string" && valid.has(k);
                }
                const nodes = [{kind: "a"}, {kind: "c"}];
                for (let t = 0; t < 10; ++t) walk(nodes, [{kind: "b"}], test, -1);
                walk(nodes, [{get kind() { log++; return "a"; }}], test, -1);
                walk(nodes, [[1]], () => false, -1);
                print(log);
            "#,
            false,
        );
    }

    #[test]
    fn conditional_walk_resumes_at_the_first_unhandled_operation() {
        compare(
            r#"
                function walk(nodes, stack, see, i) {
                    let next = -1;
                    do {
                        const last = ++i === nodes.length;
                        if (last) {
                            next = stack.pop();
                            i = -1;
                        } else {
                            const x = nodes[i];
                            if (x != null) see(x, next);
                        }
                    } while (next !== undefined);
                    print(stack.length, next);
                }
                let log = 0;
                function add(x, n) { log += x + n; }
                for (let t = 0; t < 12; ++t) walk([1,null,3], [4], add, -1);
                const xs = [9,2], ys = [3];
                Object.defineProperty(xs, 0, {get() { log++; return 11; }});
                Object.defineProperty(ys, "pop", {
                    get() { log++; return function() { return undefined; }; }
                });
                walk(xs, ys, add, -1);
                print(log);
            "#,
            false,
        );
    }

    #[test]
    fn stack_methods_reload_after_prototype_changes() {
        compare(
            r#"
            function classify(v) { return v.kind; }
            function scan(stack, pick) {
                let labels = "";
                for (; stack.length !== 0;) {
                    const node = stack.pop();
                    const kind = pick(node);
                    labels += kind;
                }
                print(labels);
            }
            function copy(src, stack) {
                for (let i = src.length-1; i >= 0; --i) stack.push(src[i]);
            }
            const a = {kind: "a"}, b = {kind: "b"};
            function run() {
                const stack = [];
                copy([a,b,a,b], stack);
                scan(stack, classify);
            }
            for (let i=0; i<4; ++i) run();
            const pop = Array.prototype.pop, push = Array.prototype.push;
            let log = "";
            Array.prototype.pop = function () { log += "r"; return pop.call(this); };
            Array.prototype.push = function (v) { log += "w"; return push.call(this,v); };
            run();
            Array.prototype.pop = pop;
            Array.prototype.push = push;
            const custom = [a,b];
            const proto = Object.create(Array.prototype);
            Object.defineProperty(proto,"pop",{ get(){ log += "p"; return pop; }});
            Object.setPrototypeOf(custom,proto);
            scan(custom,classify);
            Object.defineProperty(Array.prototype,"push",{get(){ log += "+"; return push; }});
            Object.defineProperty(Array.prototype,"pop",{get(){ log += "-"; return pop; }});
            run();
            print(log);
            "#,
            false,
        );
    }

    #[test]
    fn replay_never_repeats_a_pop_or_skips_a_method_change() {
        compare(
            r#"
            const allowed = new Set(["line","stop"]);
            function kind(v) {
                if (typeof v === "string") return 1;
                if (Array.isArray(v)) return 2;
                const t = v.type;
                if (allowed.has(t)) return t;
                return 3;
            }
            function scan(input, which) {
                let names = "";
                try {
                    for (; input.length !== 0;) {
                        const item = input.pop();
                        const label = which(item);
                        names += label;
                    }
                } catch (e) { names += e; }
                print(names, input.length);
            }
            const row = {type:"line"};
            for (let i=0; i<4; i++) scan([row,"x",[],row],kind);
            let reads = 0;
            scan([row,{get type() { ++reads; throw "hit"; }},row],kind);
            scan([row,row,row], () => "changed");
            const stack = [row,row,row];
            const pop = Array.prototype.pop;
            Object.defineProperty(stack, "pop", {get(){ ++reads; return pop; }});
            scan(stack,kind);
            allowed.has = () => false;
            scan([row,row,row],kind);
            Array.isArray = () => true;
            scan([row,row,row],kind);
            scan(Object.freeze([row,row]),kind);
            print(reads);
            "#,
            false,
        );
    }

    #[test]
    fn nested_loops_have_distinct_entries_and_guard_the_push() {
        let src = r#"
            function kind(item) { return Array.isArray(item); }
            function wrap(marker) {
                return function walk(stack, leave, read) {
                    let sum = "";
                    for (;stack.length !== 0;) {
                        const node = stack.pop();
                        if (node === marker) {
                            leave(stack.pop());
                            continue;
                        }
                        if (leave) stack.push(node,marker);
                        const each = read(node);
                        if (each) {
                            for (let i=node.length-1;i>=0;--i) stack.push(node[i]);
                        } else sum += node;
                    }
                    print(sum,stack.length);
                }
            }
            const walk=wrap(null);
            let n=0;
            function count() { ++n; }
            for (let k=0;k<4;++k) walk([["a",["b","c"]]], count,kind);
            walk([["d","e"]],undefined,kind);
            const other = [["f","g"]];
            other.push = function(a,b) {
                ++n;
                return arguments.length === 2 ? Array.prototype.push.call(this,a,b)
                    : Array.prototype.push.call(this,a);
            };
            walk(other,count,kind);
            print(n);
        "#;
        compare(src, false);
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..VmConfig::default()
        })
        .unwrap();
        vm.print_sink = Some(Box::new(|_| {}));
        install_runtime_jit(&mut vm, CompileConfig::default(), 2);
        vm.run_module(bc).unwrap();
        let m = &vm.modules[0];
        let table = m.jit_loops.as_ref().unwrap();
        let inner = table
            .iter()
            .find(|r| r.alternate != 0)
            .expect("nested region");
        let outer = &table[2 * m.funcs.len() + usize::from(inner.alternate) - 1];
        assert!(outer.header < inner.header && outer.header != 0);
        assert!(inner.entry.is_some() && outer.entry.is_some());
    }

    #[test]
    fn captured_targets_keep_distinct_cells_across_getters_and_call_exits() {
        compare(
            r#"
            function classify(v) { return v.kind; }
            function scan(stack, pick) {
                const saved = [];
                try {
                    for (;stack.length !== 0;) {
                        const {id, item, weight} = stack.pop();
                        const kind = pick(item);
                        saved.push(() => id + ":" + weight + ":" + item.value + ":" + kind);
                    }
                } catch (e) { print(e); }
                print(saved.length, stack.length);
                while (saved.length) print(saved.pop()());
            }
            const item = {kind: "ok", value: 3};
            const a = {id:"x", weight: 5, item}, b = {id:"y", weight: 1, item};
            for(let i=0;i<5;++i) scan([a,b,a,b],classify);
            let reads = 0;
            scan([a,{id:"z", weight: 0.125, item},b],classify);
            scan([a,{id:"z", get weight(){ ++reads; return 7; }, item},b],classify);
            scan([a,{id:"z", weight:4, get item(){ ++reads; throw "stop"; }},b],classify);
            scan([a,b], () => "changed");
            print(reads);
            "#,
            false,
        );
    }

    #[test]
    fn destructuring_and_callback_guards_preserve_an_already_popped_item() {
        compare(
            r#"
            function read(v) { return v.a; }
            function scan(stack,limit,pick) {
                let result = "";
                for (;limit >= 0;) {
                    if (stack.length === 0) break;
                    const {id, value} = stack.pop();
                    const field = pick(value);
                    result += id+field;
                    --limit;
                }
                print(result,stack.length);
            }
            const row = {id:"x", value:{a:42}};
            for(let i=0;i<5;++i) scan([row,row,row],2,read);
            let hits = 0;
            scan([row,{id:"y",get value(){ ++hits; return {a:9}; }}, row], 2,read);
            scan([row,{id:"z",value:{get a(){ ++hits;return 7; }}}, row], 2,read);
            scan([row,row,row], {valueOf(){ ++hits; return 2; }},read);
            scan([row,row,row], 2,v=>6);
            print(hits);
            "#,
            false,
        );
    }
}
