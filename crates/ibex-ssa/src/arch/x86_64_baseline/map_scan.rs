//! @ref LLP 0032.003#2.3 — nested iterator loops keep all live values in the canonical frame.
use super::*;

pub(super) fn select(meta: &FunctionMeta, code: &[DecodedInst], view: &ModuleView<'_>) -> bool {
    use ibex_bc::{
        FUNC_FLAG_ASYNC, FUNC_FLAG_CLASS_CTOR, FUNC_FLAG_GENERATOR, FUNC_FLAG_NEEDS_ARGC,
    };
    let special =
        FUNC_FLAG_CLASS_CTOR | FUNC_FLAG_GENERATOR | FUNC_FLAG_ASYNC | FUNC_FLAG_NEEDS_ARGC;
    if meta.flags & special != 0 {
        return false;
    }
    // Leave single loops to the cheaper same-frame filter. The regular baseline
    // TypeOf fold assumes forward-only control flow. Only a *forward* exhausted
    // edge can leave IterNext without replaying a completed step at refill.
    let mut keys = false;
    let mut next = false;
    let mut backedges = 0usize;
    for (i, di) in code.iter().enumerate() {
        match di.op {
            Op::CallProp0 { atom, .. } => {
                keys |= view.string_to_rust(u32::from(atom)).as_deref() == Some("keys")
            }
            Op::IterNext { target, .. } if target > di.pc => next = true,
            Op::IterNext { .. } | Op::TypeOf { .. } | Op::PutById { .. } | Op::CallThis1 { .. } => {
                return false;
            }
            _ => {}
        }
        // The split fast/slow for-of latch represents a single loop.
        if matches!(di.op, Op::JTrue {target,..} if target < di.pc)
            && matches!(code.get(i+1).map(|d| d.op), Some(Op::Jmp {target} | Op::Jmp32 {target}) if target < di.pc)
        {
            continue;
        }
        backedges += usize::from(di.op.jump_target().is_some_and(|t| t < di.pc));
    }
    keys && next && backedges >= 2
}

// @ref LLP 0029#3.2 — debit only the taken edge. With one tick left,
// dispatch repeats the pure comparison or jump and handles the refill.
pub(super) fn backedge(buf: &mut CodeBuf, pc: usize, deopt: Label, target: Label) -> Label {
    let bad = Baseline::exit_with_reason(buf, pc, deopt, JIT_EXIT_REASON_FUEL);
    let entry = buf.new_label();
    buf.set_section(Section::Far);
    buf.bind(entry);
    let mut a = X64Asm::new(buf);
    region::charge_backedge(&mut a, bad);
    a.jmp(target);
    buf.set_section(Section::Hot);
    entry
}

// @ref LLP 0032.004#2.2 — share epoch and tombstone checks with dispatch.
// The fast helpers cannot call guest code or collect. They commit only on
// success. In particular a miss at close must reach the live return getter.
pub(super) fn helper(a: &mut X64Asm<'_>, id: JitHelperId, miss: Label) {
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR0, SCR0, id as i32 * 8);
    a.call_r(SCR0);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
}

pub(super) fn lookup(a: &mut X64Asm<'_>, bid: BuiltinId, regs: Gpr, obj: u8, key: u8, miss: Label) {
    // The helper sees one borrowed argument, consumes no fuel and
    // cannot move the frame. Never replay a completed iterator step.
    a.mov_rm64(Gpr::Rdx, regs, offset(obj));
    a.lea(Gpr::Rcx, regs, offset(key));
    a.mov_ri32(Gpr::R8, ((bid as i32) << 16) | 1);
    a.lea(Gpr::R9, Gpr::Rbp, OFF_TMP_OUT);
    helper(a, JitHelperId::TryCollLookup, miss);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
}

pub(super) fn native(a: &mut X64Asm<'_>, bid: BuiltinId, obj: u8, args: &[u8], miss: Label) {
    guard_native_fn(a, bid as u32, miss);
    if let (BuiltinId::MapHas | BuiltinId::MapGet, [key]) = (bid, args) {
        lookup(a, bid, REGS, obj, *key, miss);
        return;
    }
    let resume = if let (BuiltinId::MathRound | BuiltinId::MathFloor, [x]) = (bid, args)
        && std::env::var_os("IBEX_JIT_NO_INLINE_ROUND").is_none()
    {
        // @ref LLP 0032.003#2.3 — for small nonnegative values doubling is exact.
        // Shift after truncation to avoid rounding a value just below a half up.
        let slow = a.buf.new_label();
        let done = a.buf.new_label();
        a.mov_rm64(SCR0, REGS, offset(*x));
        a.mov_ri64(SCR1, ((1u32 << 30) as f64).to_bits());
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, slow);
        a.movq_xmm_gpr(F_SCR0, SCR0);
        if matches!(bid, BuiltinId::MathRound) {
            a.addsd(F_SCR0, F_SCR0);
            a.cvttsd2si_r64(SCR0, F_SCR0);
            a.add_ri32(SCR0, 1);
            a.shr32_imm(SCR0, 1);
        } else {
            a.cvttsd2si_r64(SCR0, F_SCR0);
        }
        a.cvtsi2sd_r32(F_SCR0, SCR0);
        a.movq_gpr_xmm(SCR0, F_SCR0);
        a.buf.bind(done);
        a.buf.set_section(Section::Far);
        a.buf.bind(slow);
        Some(done)
    } else if let (BuiltinId::MathMin | BuiltinId::MathMax, [x, y]) = (bid, args)
        && (matches!(bid, BuiltinId::MathMin)
            || std::env::var_os("IBEX_JIT_NO_INTERPOLATION").is_none())
    {
        // Positive IEEE doubles have the same ordering as unsigned bits.
        // Fall back for negative zero, NaNs, negative and tagged values.
        let slow = a.buf.new_label();
        let done = a.buf.new_label();
        a.mov_rm64(SCR0, REGS, offset(*x));
        a.mov_rm64(SCR1, REGS, offset(*y));
        a.mov_ri64(SCR2, f64::INFINITY.to_bits());
        a.cmp_rr(SCR0, SCR2);
        a.jcc(Cc::A, slow);
        a.cmp_rr(SCR1, SCR2);
        a.jcc(Cc::A, slow);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(
            if matches!(bid, BuiltinId::MathMin) {
                Cc::Be
            } else {
                Cc::Ae
            },
            done,
        );
        a.mov_rr(SCR0, SCR1);
        a.buf.bind(done);
        a.buf.set_section(Section::Far);
        a.buf.bind(slow);
        Some(done)
    } else {
        None
    };
    call_native_fast(a, bid as u32, obj, args);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    if let Some(done) = resume {
        a.jmp(done);
        a.buf.set_section(Section::Hot);
    }
}

pub(super) fn try_scan(
    a: &mut X64Asm<'_>,
    code: &[DecodedInst],
    pos: usize,
    labels: &[Label],
    vm: &Vm,
    id: (u32, u32),
) {
    match code[pos].op {
        Op::CallProp0 { .. } if std::env::var_os("IBEX_JIT_NO_OPEN_KEYS").is_none() => {
            open_keys(a, code, pos, labels, vm, id);
        }
        Op::IterNext { .. } if std::env::var_os("IBEX_JIT_NO_KEY_FILTER").is_none() => {
            filter_keys(a, code, pos, labels);
        }
        Op::Jmp { .. } | Op::Jmp32 { .. } => {
            compare_prefix(a, code, pos, labels);
        }
        _ => {}
    }
}

// @ref LLP 0032.003#2.3 — the helper ends at the match arm or at IterNext.
fn filter_keys(
    a: &mut X64Asm<'_>,
    code: &[DecodedInst],
    pos: usize,
    labels: &[Label],
) -> Option<()> {
    let [step, finished, tail @ ..] = &code[pos..] else {
        return None;
    };
    let [moved, rest @ ..] = region::iterator::after_step(tail)? else {
        return None;
    };
    let Op::LoadTrue(flag) = code.get(pos.checked_sub(1)?)?.op else {
        return None;
    };
    let Op::IterNext {
        iter, next, dst, ..
    } = step.op
    else {
        return None;
    };
    let Op::LoadFalse(done) = finished.op else {
        return None;
    };
    let Op::Mov {
        dst: copy,
        src: read,
    } = moved.op
    else {
        return None;
    };
    // Match an optional empty-key exclusion before the pair of indexed reads.
    let (exclude, skip, suffix) = match rest.first()?.op {
        Op::JStrictEq { a, b, target } if a == copy => (b, Some(target), &rest[1..]),
        _ => (iter, None, rest),
    };
    let [src, key, cmp, _, ..] = suffix else {
        return None;
    };
    let Op::GetByVal {
        obj,
        key: index,
        dst: left,
    } = src.op
    else {
        return None;
    };
    let Op::GetByIdx {
        obj: base,
        idx,
        dst: right,
    } = key.op
    else {
        return None;
    };
    let Op::JStrictNeq { a: x, b: y, target } = cmp.op else {
        return None;
    };
    let back = code.binary_search_by_key(&target, |d| d.pc).ok()?;
    let (cond, start) = match code[back].op {
        Op::Jmp { target: head } | Op::Jmp32 { target: head } if head < step.pc => {
            let header = code.binary_search_by_key(&head, |d| d.pc).ok()?;
            let Op::JFalse { cond, target } = code[header].op else {
                return None;
            };
            (cond, target)
        }
        Op::JTrue { cond, .. } => {
            let (Op::Jmp { target } | Op::Jmp32 { target }) = code.get(back + 1)?.op else {
                return None;
            };
            (cond, target)
        }
        _ => return None,
    };
    let [lo, hi] = idx.to_le_bytes();
    let inputs = [iter, next, obj, index, exclude, cond, lo, hi];
    // The helper publishes a single iteration's final writes. Invariants
    // must survive them even when the map has many consecutive rejects.
    let outputs = [done, dst, copy, left, right, u8::from(skip.is_some()), 0, 0];
    if flag != done
        || dst != read
        || base != copy
        || (x, y) != (left, right)
        || left == right
        || skip.is_some_and(|t| t != target)
        || target <= cmp.pc
        || start != code[pos - 1].pc
        || outputs[1..5].contains(&flag)
        || left == copy
        || inputs[..6].iter().any(|r| outputs[..5].contains(r))
    {
        return None;
    }
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, REGS);
    a.mov_ri64(Gpr::Rdx, u64::from_le_bytes(inputs));
    a.mov_ri64(Gpr::Rcx, u64::from_le_bytes(outputs));
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR0, SCR0, JitHelperId::FilterKeys as i32 * 8);
    a.call_r(SCR0);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, labels[code.len() - suffix.len() + 3]);
    Some(())
}

// @ref LLP 0032.003#2.3 — only enter from the forward edge before a loop.
// The helper either publishes all writes, or leaves the scalar loop intact.
fn compare_prefix(
    a: &mut X64Asm<'_>,
    code: &[DecodedInst],
    pos: usize,
    labels: &[Label],
) -> Option<()> {
    let [jump, inc, test, end, sum, left, right, eq, done, ..] = &code[pos..] else {
        return None;
    };
    let Op::JLess {
        a: index,
        b: limit,
        target: enter,
    } = test.op
    else {
        return None;
    };
    let Op::AddN {
        dst: total,
        a: offset,
        b,
    } = sum.op
    else {
        return None;
    };
    let Op::GetByVal {
        dst: x,
        obj: src,
        key: ki,
    } = left.op
    else {
        return None;
    };
    let Op::GetByVal {
        dst: y,
        obj: key,
        key: kj,
    } = right.op
    else {
        return None;
    };
    let args = [src, key, offset, index, limit, total, x, y];
    if jump.op.jump_target() != Some(test.pc)
        || inc.op
            != (Op::AddI8N {
                dst: index,
                src: index,
                imm: 1,
            })
        || enter != sum.pc
        || end.op != (Op::Jmp { target: done.pc })
        || (b, ki, kj) != (index, total, index)
        || eq.op
            != (Op::JStrictEq {
                a: x,
                b: y,
                target: inc.pc,
            })
        || args.iter().enumerate().any(|(i, r)| args[..i].contains(r))
        || std::env::var_os("IBEX_JIT_NO_COMPARE_PREFIX").is_some()
    {
        return None;
    }
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, REGS);
    a.mov_ri64(Gpr::Rdx, u64::from_le_bytes(args));
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR0, SCR0, JitHelperId::ComparePrefix as i32 * 8);
    a.call_r(SCR0);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, labels[pos + 8]);
    Some(())
}

// SCR0 holds the receiver. Ordinary own slots must themselves hold
// objects. For a method, follow only a direct, unshadowed Map prototype.
pub(super) fn read_slot(a: &mut X64Asm<'_>, slot: forward::ObjectSlot, is_map: bool, miss: Label) {
    forward::untag_object(a, miss);
    if is_map {
        a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.cmp32_ri(SCR1, CELL_MAP as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, COL_OFF_PROPS as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, COL_OFF_PROTO as i32);
        a.mov_rm32(SCR0, R_VM, VM_OFF_MAP_PROTO as i32);
        a.cmp32_rr(SCR1, SCR0);
        a.jcc(Cc::Ne, miss);
    }
    slot.read(a, miss);
}

pub(super) fn emit(
    a: &mut X64Asm<'_>,
    op: Op,
    id: u32,
    vm: &Vm,
    module: u32,
    miss: Label,
    branch: Option<Label>,
) -> Option<()> {
    let dst = match op {
        Op::GetLength { dst, obj } => {
            a.mov_rm64(SCR0, REGS, offset(obj));
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR1, SCR0);
            a.mov_ri64(SCR2, VAL_PTAG_STRING);
            a.cmp_rr(SCR1, SCR2);
            a.jcc(Cc::Ne, miss);
            a.mov32_rr(SCR0, SCR0);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4);
            a.cvtsi2sd_r64(F_SCR0, SCR0);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            dst
        }
        Op::CallProp0 { dst, obj, ic, atom }
        | Op::CallProp1 {
            dst, obj, ic, atom, ..
        } => {
            let view = vm.modules.get(module as usize)?.view();
            let name = view.string_to_rust(u32::from(atom))?;
            let (bid, key) = match (op, name.as_str()) {
                (Op::CallProp0 { .. }, "keys") => (BuiltinId::MapKeys, None),
                (Op::CallProp1 { a0, .. }, "get") => (BuiltinId::MapGet, Some(a0)),
                _ => {
                    a.jmp(miss);
                    return Some(());
                }
            };
            if let Some(slot) = forward::ObjectSlot::prototype(vm, module, id, ic, bid) {
                a.mov_rm64(SCR0, REGS, offset(obj));
                read_slot(a, slot, true, miss);
            } else {
                a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                data_property(a, id, atom, ic, false, miss)?;
            }
            native(a, bid, obj, key.as_slice(), miss);
            dst
        }
        Op::CallThis2 {
            dst,
            callee,
            this_r,
            a0,
            a1,
        } => {
            a.mov_rm64(SCR0, REGS, offset(callee));
            native(a, BuiltinId::MathMin, this_r, &[a0, a1], miss);
            dst
        }
        Op::JLess { a: x, b: y, .. }
        | Op::JLessN { a: x, b: y, .. }
        | Op::JLeN { a: x, b: y, .. } => {
            a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
            for (reg, xmm) in [(x, F_SCR0), (y, F_SCR1)] {
                a.mov_rm64(SCR0, REGS, offset(reg));
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ae, miss);
                a.movq_xmm_gpr(xmm, SCR0);
            }
            a.ucomisd(F_SCR1, F_SCR0);
            a.jcc(
                if matches!(op, Op::JLeN { .. }) {
                    Cc::Ae
                } else {
                    Cc::A
                },
                branch?,
            );
            return Some(());
        }
        Op::AddI8N { dst, src, imm } => {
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
        Op::CallBuiltin {
            dst,
            bid,
            base,
            argc: 1,
        } if bid == BuiltinId::IsFastArray as u16 => {
            a.mov_rm64(SCR0, REGS, offset(base));
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR1, SCR0);
            a.mov_ri64(SCR2, VAL_PTAG_OBJECT);
            a.cmp_rr(SCR1, SCR2);
            a.jcc(Cc::Ne, miss);
            a.mov32_rr(SCR0, SCR0);
            a.movzx_rm8_sib(SCR0, R_CAGE, SCR0, 1, 0);
            a.cmp32_ri(SCR0, CELL_ARRAY as i32);
            a.jcc(Cc::E, miss);
            a.mov_ri64(SCR0, VAL_ETAG_FALSE);
            dst
        }
        Op::IterNext {
            iter, next, dst, ..
        } => {
            a.mov_rm64(Gpr::Rdx, REGS, offset(iter));
            a.mov_rm64(Gpr::Rcx, REGS, offset(next));
            a.lea(Gpr::R8, REGS, offset(dst));
            helper(a, JitHelperId::TryIterNextRaw, miss);
            a.cmp32_ri(SCR0, 2);
            a.jcc(Cc::E, branch?);
            return Some(());
        }
        Op::IterOpen { src, dst } => {
            a.mov_rm64(Gpr::Rdx, REGS, offset(src));
            a.lea(Gpr::Rcx, REGS, offset(dst));
            helper(a, JitHelperId::TryIterOpen, miss);
            return Some(());
        }
        Op::IterClose { iter, .. } => {
            a.mov_rm64(Gpr::Rdx, REGS, offset(iter));
            helper(a, JitHelperId::TryIterClose, miss);
            return Some(());
        }
        _ => {
            a.jmp(miss);
            return Some(());
        }
    };
    a.mov_mr64(REGS, offset(dst), SCR0);
    Some(())
}

// @ref LLP 0032.003#2.3 — open an intrinsic key iterator and read the
// current data property before entering the non-array loop arm.
fn open_keys(
    a: &mut X64Asm<'_>,
    code: &[DecodedInst],
    pos: usize,
    labels: &[Label],
    vm: &Vm,
    (module, id): (u32, u32),
) -> Option<()> {
    use core::mem::offset_of;
    use ibex_vm::abi::VmState;
    const _: () = assert!(OBJ_OFF_SLOTS == 16 && SV_TAG_OBJECT == 0);
    const SHAPE: i32 = offset_of!(VmState, iter_obj_shape) as i32;
    const PROTO: i32 = offset_of!(VmState, iter_protos) as i32 + 4;
    let [call, test, jump, ..] = &code[pos..] else {
        return None;
    };
    let Op::CallProp0 { dst, obj, atom, ic } = call.op else {
        return None;
    };
    let Op::CallBuiltin {
        dst: flag,
        bid,
        base,
        argc: 1,
    } = test.op
    else {
        return None;
    };
    let Op::JFalse { cond, target } = jump.op else {
        return None;
    };
    let start = code.binary_search_by_key(&target, |d| d.pc).ok()?;
    let [open, read, _, ..] = code.get(start..)? else {
        return None;
    };
    let Op::IterOpen { src, dst: iter } = open.op else {
        return None;
    };
    let Op::GetById {
        obj: it,
        dst: next,
        atom: key,
        ic: site,
    } = read.op
    else {
        return None;
    };
    let view = vm.modules.get(module as usize)?.view();
    if bid != BuiltinId::IsFastArray as u16
        || target <= jump.pc
        || base != dst
        || src != dst
        || flag == dst
        || flag != cond
        || it != iter
        || view.string_to_rust(u32::from(atom))? != "keys"
        || view.string_to_rust(u32::from(key))? != "next"
    {
        return None;
    }
    let method = forward::ObjectSlot::prototype(vm, module, id, ic, BuiltinId::MapKeys)?;
    let prop = forward::ObjectSlot::prototype(vm, module, id, site, BuiltinId::IteratorNext)?;
    if std::env::var_os("IBEX_JIT_TRACE").is_some() {
        eprintln!("[ibex-jit] open keys fn#{id}@{}", call.pc);
    }
    let miss = a.buf.new_label();
    a.mov_rm64(SCR0, REGS, offset(obj));
    read_slot(a, method, true, miss);
    // @ref LLP 0024.001#2.1 — IterOpen on a fresh intrinsic iterator returns
    // the same iterator only while the chain is clean.
    a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    a.mov_rm32(SCR2, R_VM, VM_OFF_ITER_CLEAN as i32);
    a.cmp32_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, miss);
    guard_native_fn(a, BuiltinId::MapKeys as u32, miss);
    a.mov_rm32(SCR0, R_VM, PROTO);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.mov_rr(Gpr::R10, SCR0);
    prop.read(a, miss);
    a.mov_rr(Gpr::R9, SCR0);
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR3, R_VM, SHAPE);
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::E, miss);
    a.mov_rm32(Gpr::R8, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, Gpr::R8, 32);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR0);
    a.jcc(Cc::A, miss);
    // @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — slot 3 pins the entries cell; a map without one opens in Rust
    a.mov_rm32(SCR0, REGS, offset(obj));
    // Like ibex_try_coll_iter_create_fast, leave a template-region map to Rust.
    a.cmp32_ri(SCR0, ibex_heap::TEMPLATE_END as i32);
    a.jcc(Cc::B, miss);
    a.mov_rm32_sib(
        SCR2,
        R_CAGE,
        SCR0,
        1,
        offset_of!(ibex_heap::CollectionCell, entries) as i32,
    );
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    // @ref LLP 0001#3.1 — publish the same four inline iterator
    // slots as ibex_try_coll_iter_create_fast. No safepoint intervenes.
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.mov_ri32(SCR0, i32::from(CELL_OBJECT) | (4 << 16));
    a.mov_mr32_sib(R_CAGE, Gpr::R8, 1, 0, SCR0);
    a.mov_mr32_sib(R_CAGE, Gpr::R8, 1, 4, SCR3);
    a.mov_ri32(SCR0, 0);
    a.mov_mr32_sib(R_CAGE, Gpr::R8, 1, 8, SCR0);
    a.mov_mr32_sib(R_CAGE, Gpr::R8, 1, 12, Gpr::R10);
    a.mov_rm32(SCR0, REGS, offset(obj));
    a.mov_mr32_sib(R_CAGE, Gpr::R8, 1, 16, SCR0);
    a.mov_ri64(
        SCR1,
        u64::from(SV_TAG_SMI) | (u64::from((4 << 3) | SV_TAG_SMI) << 32),
    );
    a.mov_mr64_sib(R_CAGE, Gpr::R8, 1, 20, SCR1);
    a.or32_ri(SCR2, SV_TAG_CELL);
    a.mov_mr32_sib(R_CAGE, Gpr::R8, 1, 28, SCR2);
    // The map now has an iterator: growth and clear must retire its entries cell.
    a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 0);
    a.or32_ri(SCR2, ibex_heap::FLAG_COLL_HAS_ITER);
    a.mov_mr32_sib(R_CAGE, SCR0, 1, 0, SCR2);
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.or_rr(Gpr::R8, SCR0);
    a.mov_mr64(REGS, offset(dst), Gpr::R8);
    a.mov_ri64(SCR0, VAL_ETAG_FALSE);
    a.mov_mr64(REGS, offset(flag), SCR0);
    a.mov_mr64(REGS, offset(iter), Gpr::R8);
    a.mov_mr64(REGS, offset(next), Gpr::R9);
    a.jmp(labels[start + 2]);
    a.buf.bind(miss);
    Some(())
}

#[test]
fn nested_map_scans_preserve_steps_and_resume_before_a_getter() {
    let source = r#"
        function walk(node, needle) {
            let i=0;
            while(node && i<needle.length) {
                for (const key of node.keys()) {
                    if (key === null || needle[i] !== key[0]) continue;
                    const count = Math.min(needle.length-i, key.length);
                    let j=1;
                    for (;j<count && needle[i+j]===key[j];++j) {}
                    node = node.get(key);
                    if (j !== key.length) return j;
                    i += j;
                    break;
                }
            }
            return i;
        }
        let inner = new Map([['xyz', null]]);
        const root = new Map([[null, 1], ['dog', null], ['abc',inner]]);
        for (let k=0;k<4;++k) print(walk(root,'abcxyz'), walk(root,'abcxq'));
        print(walk(new Map([['aé', null]]), 'aé'));
        let changes=0;
        Object.defineProperty(inner, 'get', {get() {
            changes++;
            return function(k) { changes++; return null; };
        }});
        print(walk(root,'abcxyz'),changes);
    "#;
    for step in [1, 7, 17, u64::MAX] {
        let run = |jit, stress| {
            super::tests::run_mode(source, step, jit, stress, |op| {
                matches!(op, Op::IterNext { .. })
            })
        };
        let expected = run(false, false);
        for stress in [true, false] {
            assert_eq!(expected, run(true, stress));
        }
    }
}

#[test]
fn string_key_filters_resume_at_tombstones_and_accessors() {
    let source = r#"
        function find(map, text, ignore, limit) {
            for (let i=0; i<text.length; ++i) {
                for (const key of map.keys()) {
                    if (key !== ignore && text[i] === key[0]) {
                        return Math.min(key.length, limit);
                    }
                }
            }
            return -1;
        }
        const map = new Map([['10',1],['20',2],['30',3],['40',4],['abc',5]]);
        map.delete('20');
        for (let i=0; i<5; ++i) print(find(map,'na','',2));
    "#;
    let values = r#"
        print(find(map,'ab','abc',3), find(map,'none','',8));
        print(1 / find(map,'a','',-0), find(map,'a','',NaN));
    "#;
    let exhaust = r#"
        const keys = new Map([['aa',1],['bb',2],['ccc',3],['dddd',4]]);
        print(find(keys,'zz','',9), find(keys,'zd','',9));
        keys.delete('bb');
        print(find(keys,'zc','',9), find(keys,'z','',9));
        keys.delete('dddd');
        print(find(keys,'d','',9), find(new Map(),'a','',9));
    "#;
    let ascii_edges = r#"
        const edges = new Map([['A',1],['\x00zero',2],['\x7flast',3],['é',4]]);
        print(find(edges,'\x00','',8), find(edges,'z\x7f','',7));
        print(find(edges,'é','',8), find(edges,'a','',8));
    "#;
    let objects = r#"
        print(find(new Map([['bad',1],['',2],['abc',null]]),'abc','',3));
        print(find(new Map([['t',1],['é',null]]),'é','',2));
        let reads=0;
        const key={get 0(){ ++reads; return 'x'; }};
        print(find(new Map([['r',1],['q',2],[key,1]]),'b','',3), reads);
        const fake = {keys(){ ++reads; return ['x','y']; }};
        print(find(fake,'y','',4), reads);
    "#;
    let methods = r#"
        const proto = Object.getPrototypeOf(map.keys());
        const next = proto.next;
        let reads = 0;
        Object.defineProperty(proto, "next", {
            configurable: true, get() { ++reads; return next; }
        });
        print(find(map,"a","",5),reads);
        Object.defineProperty(proto, "next", {value:next});
        proto[Symbol.iterator] = function() { ++reads; return ["a"][Symbol.iterator](); };
        print(find(map,"a","",5),reads);
        delete proto[Symbol.iterator];
        Map.prototype.keys = function() { ++reads; return ["ab"]; };
        print(find(map,"a","",5),reads);
    "#;
    let deleted = |count| {
        format!(
            r#"
        map.clear();
        for (let i=0; i<75; ++i) map.set(String(i),1);
        map.set('hello',null);
        for (let i=0; i<{count}; ++i) map.delete(String(i));
        print(find(map,'hello','',9));
    "#
        )
    };
    let run = |case: &str, step, jit, stress| {
        let program = format!("{source}{case}");
        super::tests::run_mode(&program, step, jit, stress, |op| {
            matches!(op, Op::IterNext { .. })
        })
    };
    // Keep each case short enough that stress-mode allocation exits cannot
    // retire the entry before run_mode checks its installation.
    let compare = |case: &str, step| {
        let expected = run(case, step, false, false);
        for stress in [true, false] {
            assert_eq!(expected, run(case, step, true, stress));
        }
    };
    for step in [1, 7, 17, u64::MAX] {
        compare(values, step);
        compare(exhaust, step);
        compare(ascii_edges, step);
        compare(objects, step);
        compare(methods, step);
    }
    // A long run of deleted entries uses the VM's metered slow path.
    // Give that operation enough fuel to complete in a single slice.
    compare(&deleted(70), u64::MAX);
    compare(&deleted(65), u64::MAX);
    // At exactly 64, GC stress forces both tiers through the Rust iterator,
    // which charges four ticks for a complete block of skipped entries.
    let boundary = deleted(64);
    for stress in [false, true] {
        let expected = run(&boundary, u64::MAX, false, stress);
        assert_eq!(expected, run(&boundary, u64::MAX, true, stress));
    }
}

#[test]
fn string_prefix_comparisons_keep_exact_index_and_fuel() {
    let source = r#"
        function compare(map, text, offset, start, limit) {
            let i = +start, base = +offset;
            for (const key of map.keys()) {
                if (key === null) continue;
                while (i < limit && text[base+i] === key[i]) ++i;
                return i;
            }
        }
        const keys = new Map([["01234567", 42]]);
        for (let n = 0; n < 4; ++n) print(compare(keys, "zz01234567", 2, 1, 8));
        print(compare(keys, "01234577", 0, 1, 8));
        print(compare(keys, "012345XY", 0, 0, 8));
        print(compare(keys, "01234é", 0, 1, 8));
        print(compare(keys, "0", 0, 0, 8));
        print(compare(keys, "01234567", 0.5, 0, 8));
        print(1 / compare(keys, "xxxxx", 0, -0, 4));
    "#;
    for step in [1, 7, 17, u64::MAX] {
        let run = |jit, stress| {
            super::tests::run_mode(source, step, jit, stress, |op| {
                matches!(op, Op::IterNext { .. })
            })
        };
        let expected = run(false, false);
        for stress in [true, false] {
            assert_eq!(expected, run(true, stress));
        }
    }
}

// @ref LLP 0032.003#2.2 — inline one checked step in compiled character loops.
impl X64Emitter<'_> {
    pub(in crate::arch) fn try_string_key(
        &mut self,
        iter: crate::hir::ValId,
        next: crate::hir::ValId,
    ) -> Option<Label> {
        use crate::hir::HirOp;
        if !self
            .hir
            .insts
            .iter()
            .any(|i| !i.dead && matches!(i.op, HirOp::InlineStrCharCode { .. }))
            || std::env::var_os("IBEX_JIT_NO_INLINE_NEXT").is_some()
        {
            return None;
        }
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        self.load_gp(SCR0, next);
        guard_native_fn(
            &mut X64Asm::new(&mut self.buf),
            BuiltinId::IteratorNext as u32,
            miss,
        );
        self.load_gp(SCR0, iter);
        iter_string_key(&mut X64Asm::new(&mut self.buf), miss, done);
        self.buf.bind(miss);
        Some(done)
    }
}

// Mirror ibex_try_iter_next_raw without borrowing any allocation registers.
// A clear, a tombstone or a changed iterator leaves the cursor for the helper.
fn iter_string_key(a: &mut X64Asm<'_>, miss: Label, done: Label) {
    use core::mem::offset_of;
    use ibex_vm::abi::VmState;
    const AT: i32 = OBJ_OFF_SLOTS as i32;
    const MAP_KEYS: i32 = 4;
    const SMI: i32 = SV_TAG_SMI as i32;
    const _: () = assert!(SV_TAG_OBJECT == 0);
    forward::untag_object(a, miss);
    a.movzx_rm8(SCR1, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov_rr(SCR3, SCR0);
    a.add_rr(SCR3, R_CAGE);
    a.mov_rm32(SCR0, SCR3, 0);
    a.and32_ri(SCR0, 0xffff00ff);
    a.cmp32_ri(SCR0, i32::from(CELL_OBJECT) | (4 << 16));
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, R_VM, offset_of!(VmState, iter_obj_shape) as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.mov_rm32(SCR1, SCR3, 4);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, SCR3, AT + 8);
    a.cmp32_ri(SCR0, (MAP_KEYS << 3) | SMI);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, SCR3, AT);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.cmp32_ri(SCR1, i32::from(CELL_MAP));
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(
        SCR2,
        R_CAGE,
        SCR0,
        1,
        offset_of!(ibex_heap::CollectionCell, entries) as i32,
    );
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    // @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — a replaced or cleared entries cell is resolved in Rust
    a.mov32_rr(SCR1, SCR2);
    a.or32_ri(SCR1, SV_TAG_CELL);
    a.mov_rm32(SCR0, SCR3, AT + 12);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, miss);
    a.add_rr(SCR2, R_CAGE);
    // A nonnegative SMI cursor plus one must still fit a signed SMI.
    let idx = Gpr::Rdi;
    a.mov_rm32(idx, SCR3, AT + 4);
    a.cmp32_ri(idx, i32::MAX - 8);
    a.jcc(Cc::A, miss);
    a.mov32_rr(SCR1, idx);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
    a.shr32_imm(idx, 3);
    a.add32_rr(idx, idx);
    a.mov_rm32(SCR0, SCR2, SVA_OFF_LEN as i32);
    a.mov_rm32(SCR1, SCR2, 4);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::A, miss);
    let exhausted = a.buf.new_label();
    a.lea(SCR1, idx, 1);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ae, exhausted);
    a.mov_rm32_sib(SCR0, SCR2, idx, 4, SVA_OFF_DATA as i32);
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
    a.jcc(Cc::Ne, miss);
    // @ref LLP 0032.003#2.3 — exact pair index for a later rechecked lookup.
    a.mov_mr32(R_VM, offset_of!(VmState, map_key_slot) as i32, idx);
    a.mov_rm32(SCR1, SCR3, AT + 4);
    a.add_ri32(SCR1, 8);
    a.mov_mr32(SCR3, AT + 4, SCR1);
    a.and32_ri(SCR0, !SV_TAG_MASK);
    a.mov_ri64(SCR1, VAL_PTAG_STRING);
    a.or_rr(SCR0, SCR1);

    a.jmp(done);
    a.buf.bind(exhausted);
    a.mov_ri32(SCR1, ((MAP_KEYS | 256) << 3) | SMI);
    a.mov_mr32(SCR3, AT + 8, SCR1);
    a.mov_ri64(SCR0, VAL_ETAG_EMPTY);
    a.jmp(done);
}

#[test]
fn string_key_steps_keep_mutation_and_fallback_order() {
    let source = r#"
        function tally(node, q, flip) {
            let count = 0;
            for (const key of node.keys()) {
                if (typeof key !== "string") continue;
                for (let i=0; i<key.length; i++) {
                    if (key[i] !== q[i]) continue;
                    count += Math.max(0, Math.min(i + 1, 3)) * (i + 2) * (i + 2) - i * i;
                }
                if (key === 'ab' && flip) {
                    node.clear();
                    node.set('abc', 1);
                }
            }
            return count;
        }
        const m = new Map([['ab',2],['c',3],['abc',1]]);
        for (let n=0; n<10; n++) print(tally(m,'abc',false));
        m.delete('c');
        print(tally(m,'abc',false), tally(m,'abc',true));
        m.set(1,1);
        print(tally(m,'abc',false));
        let steps=0;
        const proto=Object.getPrototypeOf(m.keys());
        const orig=proto.next;
        proto.next=function() { ++steps; return orig.call(this); };
        print(tally(m,'abc',false), steps);
        m.keys=function() { return ['abc','ab','x']; };
        print(tally(m,'abc',false));
        Math.min=function() { return 7; };
        print(tally(m,'abc',false));
        Math.min=7;
        try { print(tally(m,'abc',false)); } catch (e) { print(e.name); }
    "#;
    for step in [1, 5, 23, u64::MAX] {
        let run = |jit, stress| {
            super::tests::run_mode(source, step, jit, stress, |op| {
                matches!(op, Op::IterNext { .. })
            })
        };
        let expected = run(false, false);
        for stress in [true, false] {
            assert_eq!(expected, run(true, stress));
        }
    }
}

// @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — every tier follows a replaced entries cell
// The baseline JIT does not compile this walker, so unlike its neighbours this test asserts no
// compiled wrapper: only that a VM with the JIT installed agrees with the interpreter, fuel
// included, when a callee compacts and grows the Map under a live iterator. The inline step's
// own miss on a replaced entries cell is covered by the `clear()` in
// `string_key_steps_keep_mutation_and_fallback_order`.
#[test]
fn jit_and_interpreter_agree_when_a_map_is_compacted_under_a_live_iterator() {
    let source = r#"
        function churn(node) {
            node.delete('a');
            for (let j = 0; j < 20; j++) { node.set(j, j); node.delete(j); }
            node.set('zzzzz', 1);
        }
        function walk(node, flip) {
            let seen = 0;
            for (const key of node.keys()) {
                if (typeof key !== "string") continue;
                for (let i = 0; i < key.length; i++) seen = seen * 7 + i + key.length;
                if (key === 'bb' && flip) { flip = false; churn(node); }
            }
            return seen;
        }
        const mk = () => new Map([['a',1],['bb',2],['ccc',3],['dddd',4]]);
        const m = mk();
        for (let n=0; n<10; n++) print(walk(m,false));
        for (let n=0; n<4; n++) { const c = mk(); print(walk(c,true), walk(c,false), c.size); }
    "#;
    for step in [5, 23, u64::MAX] {
        let run = |jit, stress| super::tests::run_probing(source, step, jit, stress, None);
        let expected = run(false, false);
        // 'bb' stays, so the cursor moves from pair 2 to pair 1: a stale 2 would skip 'ccc'.
        assert!(expected.0.contains("920816619459 242593546610 4"), "{}", expected.0);
        for stress in [true, false] {
            assert_eq!(expected, run(true, stress));
        }
    }
}

// @ref LLP 0032.003#2.3 — read_slot checked the receiver and loaded the method. A slot
// from another iterator is a hint only. Check both the key and bounds
// against the current backing before returning a hit.
pub(super) fn inline_lookup(a: &mut X64Asm<'_>, bid: BuiltinId, obj: u8, key: u8, miss: Label) {
    use core::mem::offset_of;
    use ibex_heap::{CellHeader, CollectionCell};
    use ibex_vm::abi::VmState;
    debug_assert!(matches!(bid, BuiltinId::MapGet | BuiltinId::MapHas));
    // read_slot checks the method's object tag. Check its current native ID.
    super::super::x86_64_call::guard_known_native(a, bid as u32, miss);
    a.mov_rm32(Gpr::R10, REGS, offset(obj));
    let slow = a.buf.new_label();
    let hint = a.buf.new_label();
    let found = a.buf.new_label();
    let done = a.buf.new_label();

    // Stay on the primitive-only path. The full helper handles an
    // object-key hash epoch or a Map containing mixed key types.
    a.mov_rm32_sib(SCR1, R_CAGE, Gpr::R10, 1, 0);
    a.test32_ri(SCR1, 0xffff0000);
    a.jcc(Cc::Ne, slow);
    a.mov_rm32_sib(
        SCR1,
        R_CAGE,
        Gpr::R10,
        1,
        offset_of!(CollectionCell, pad) as i32,
    );
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, slow);
    a.mov_rm32_sib(
        SCR0,
        R_CAGE,
        Gpr::R10,
        1,
        offset_of!(CollectionCell, entries) as i32,
    );
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, slow);
    a.lea_sib(Gpr::R8, R_CAGE, SCR0, 1, 0);
    a.mov_rm32(Gpr::R9, Gpr::R8, SVA_OFF_LEN as i32);
    a.mov_rm32(SCR1, Gpr::R8, offset_of!(CellHeader, extra) as i32);
    a.cmp32_rr(Gpr::R9, SCR1);
    a.jcc(Cc::A, slow);
    a.shr32_imm(Gpr::R9, 1);
    let string = a.buf.new_label();
    // This unsigned test also excludes negative zero, tags and NaNs.
    a.mov_rm64(SCR0, REGS, offset(key));
    a.mov_ri64(SCR1, 268435456.0f64.to_bits());
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, string);
    a.movq_xmm_gpr(F_SCR0, SCR0);
    a.cvttsd2si_r64(SCR2, F_SCR0);
    a.cvtsi2sd_r32(F_SCR1, SCR2);
    a.ucomisd(F_SCR0, F_SCR1);
    a.jcc(Cc::Ne, slow);

    a.mov32_rr(SCR3, SCR2);
    a.shl32_imm(SCR3, 3);
    a.or32_ri(SCR3, SV_TAG_SMI);
    a.cmp32_rr(SCR2, Gpr::R9);
    a.jcc(Cc::Ae, hint);
    a.mov_rm32_sib(SCR1, Gpr::R8, SCR2, 8, SVA_OFF_DATA as i32);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, hint);
    a.buf.bind(found);
    if bid == BuiltinId::MapHas {
        a.mov_ri64(SCR0, VAL_ETAG_TRUE);
    } else {
        a.mov_rm32_sib(SCR0, Gpr::R8, SCR2, 8, SVA_OFF_DATA as i32 + 4);
        call_vm_stub(a, JitStubId::UnpackSv, SCR1);
    }
    a.buf.bind(done);
    a.buf.set_section(Section::Far);
    a.buf.bind(string);
    // String identity proves equality. Distinct cells (including
    // equal strings) still go through the ordinary comparison.
    a.mov_ri64(SCR1, VAL_PTAG_MASK);
    a.and_rr(SCR1, SCR0);
    a.mov_ri64(SCR3, VAL_PTAG_STRING);
    a.cmp_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, slow);
    a.mov32_rr(SCR3, SCR0);
    a.or32_ri(SCR3, SV_TAG_STRING);
    a.buf.bind(hint);
    a.mov_rm32(SCR2, R_VM, offset_of!(VmState, map_key_slot) as i32);
    a.shr32_imm(SCR2, 1);
    a.cmp32_rr(SCR2, Gpr::R9);
    a.jcc(Cc::Ae, slow);
    a.mov_rm32_sib(SCR1, Gpr::R8, SCR2, 8, SVA_OFF_DATA as i32);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::E, found);
    a.buf.bind(slow);
    lookup(a, bid, REGS, obj, key, miss);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
}
