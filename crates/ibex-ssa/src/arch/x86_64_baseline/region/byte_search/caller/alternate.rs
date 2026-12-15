//! @ref LLP 0032.003#2.3 — collect bytes when a search predicate is false.
use super::*;

// @ref LLP 0001#3.5 — each binding can be copied or kept in a cell independently.
#[derive(Clone, Copy)]
struct Capture {
    idx: u8,
    cell: bool,
}

impl Capture {
    fn select(load: &[DecodedInst], value: u8, index: impl Fn(u8) -> Option<u8>) -> Option<Self> {
        let reg = match load {
            [] => value,
            [d] if let Op::LoadCell { dst, cell } = d.op
                && dst == value =>
            {
                cell
            }
            _ => return None,
        };
        Some(Self {
            idx: index(reg)?,
            cell: !load.is_empty(),
        })
    }

    fn guard(self, a: &mut X64Asm<'_>, owner: Option<Inline>, id: u32, miss: Label) {
        load_small_upval(a, self.idx, owner);
        call_vm_stub(a, JitStubId::UnpackSv, SCR1);
        if self.cell {
            forward::load_cell(a, miss);
        }
        guard_closure(a, id, miss);
    }
}

pub(super) struct Alternate {
    capture: Capture,
    wrapper: u32,
    limit: Capture,
    child: Capture,
    decoder: u32,
    slots: i32,
    collector: code_units::Collector,
    args: [Location; 3],
    skip: Location,
    key: u16,
    store: u8,
}

pub(super) fn select(
    t: &Trace<'_, '_>,
    id: u32,
    inputs: &[Input],
    code: &[DecodedInst],
    at: usize,
) -> Option<Alternate> {
    use Op::*;
    if std::env::var_os("IBEX_JIT_NO_SEARCH_COLLECT").is_some() {
        return None;
    }
    let [load @ .., field, call, cursor, delta, update, store, ret] = &code[at..] else {
        return None;
    };
    let GetById {
        dst: data,
        obj,
        atom,
        ..
    } = field.op
    else {
        return None;
    };
    let Call3 {
        dst: result,
        callee,
        a0,
        a1: start,
        a2: count,
    } = call.op
    else {
        return None;
    };
    let GetById {
        dst: pos,
        obj: owner,
        atom: key,
        ..
    } = cursor.op
    else {
        return None;
    };
    let Add {
        dst: step,
        a: skip,
        b,
    } = delta.op
    else {
        return None;
    };
    let Add {
        dst: next,
        a,
        b: inc,
    } = update.op
    else {
        return None;
    };
    let PutById {
        obj: recv,
        val,
        atom: written,
        ic,
    } = store.op
    else {
        return None;
    };
    let capture = Capture::select(load, callee, |r| match inputs[r as usize] {
        Input::Upval(i) => Some(i),
        _ => None,
    })?;
    if a0 != data
        || b != count
        || a != pos
        || inc != step
        || recv != obj
        || owner != obj
        || written != key
        || val != next
        || ret.op != Ret(result)
        || inputs[obj as usize] != Input::Slot(THIS)
        || !unique(&[callee, data, obj, start, count, skip])
        || !unique(&[obj, count, skip, result, pos, step, next])
    {
        return None;
    }
    // A cached read in the pure prefix proved the data access. The caller's
    // arguments now live in their reconstructed frame, even on a later miss.
    let (_, _, source) = t
        .reads
        .iter()
        .find(|(o, k, _)| *o == Input::Slot(THIS) && *k == atom)?;
    let location = |r: u8| {
        if t.forward.is_some() {
            inputs[r as usize].slot()
        } else {
            Some((REGS, offset(r)))
        }
    };
    let args = [source.slot()?, location(start)?, location(count)?];
    let skip = location(skip)?;
    let vm = t.vm;
    let module = t.module;
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let bytes = view.function_code(&view.function_meta(id)?)?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, code) {
        return None;
    }
    // Predict both closures from the compiling frame. No sampled heap
    // address survives compilation, even when the cells change independently.
    let captured = |closure, capture: Capture| {
        let c = forward::sample_upval(vm, module, closure, capture.idx)?;
        let value = vm.unpack_small_value(c);
        let value = if capture.cell {
            forward::sample_cell(vm, value)?
        } else {
            value
        };
        Some((value, forward::closure(vm, module, value)?.header.extra))
    };
    let owner = match t.forward {
        Some(fwd) => fwd.sample,
        None => crate::snapshot::compiling_frame(vm, module, id)?.closure,
    };
    let (closure, wrapper) = captured(owner, capture)?;
    let (regs, code) = verified_leaf(vm, module, wrapper)?;
    if view.function_meta(wrapper)?.num_params != 3 {
        return None;
    }
    // Inline only the arm that forwards all three original parameters
    // unchanged when the count is within the live captured bound.
    let (up, rest) = code.split_first()?;
    let GetUpvals { dst, start, count } = up.op else {
        return None;
    };
    let index = |r: u8| {
        let n = r.checked_sub(dst)?;
        (n < count).then_some(start.checked_add(n)?)
    };
    let (load, rest) = rest.split_at(usize::from(matches!(rest.first()?.op, LoadCell { .. })));
    let [test, branch, ..] = rest else {
        return None;
    };
    // The short form branches to the large case on limit < count.
    // Follow the fallthrough jump only for the guarded integer pair.
    let (lim, target, cmp) = match (test.op, branch.op) {
        (Gt { dst, a: 2, b }, JFalse { cond, target }) if dst == cond => (b, target, Some(dst)),
        (JLess { a, b: 2, .. }, Jmp { target }) => (a, target, None),
        _ => return None,
    };
    let limit = Capture::select(load, lim, index)?;
    let at = code.binary_search_by_key(&target, |d| d.pc).ok()?;
    let [load @ .., call, ret] = &code[at..] else {
        return None;
    };
    let Call3 {
        dst: res,
        callee: fun,
        a0: 0,
        a1: 1,
        a2: 2,
    } = call.op
    else {
        return None;
    };
    // Neither the optional limit load nor its comparison can clobber
    // the upvalue used on the selected arm.
    let child = Capture::select(load, fun, |r| {
        (r != lim && Some(r) != cmp).then_some(())?;
        index(r)
    })?;
    if target <= branch.pc
        || cmp.is_some_and(|r| r < 3)
        || ret.op != Ret(res)
        || [dst, lim, fun].iter().any(|r| *r < 3)
    {
        return None;
    }
    let (_, decoder) = captured(closure, child)?;
    let meta = view.function_meta(decoder)?;
    if meta.num_params != 3 || meta.code_len > 1024 || m.funcs.get(decoder as usize)?.code.is_null()
    {
        return None;
    }
    let bytes = view.function_code(&meta)?;
    let code = decode_all(bytes).ok()?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, &code) {
        return None;
    }
    let collector = code_units::collector(vm, module, decoder, &meta, &code)?;
    Some(Alternate {
        capture,
        wrapper,
        limit,
        child,
        decoder,
        slots: i32::from(regs) + i32::from(meta.num_regs),
        collector,
        args,
        skip,
        key,
        store: ic,
    })
}

impl Alternate {
    pub(super) fn emit(
        self,
        a: &mut X64Asm<'_>,
        vm: &Vm,
        module: u32,
        id: u32,
        miss: Label,
        forward: Option<(Forward, i32)>,
    ) -> Option<()> {
        // Use the last spill after the prefix has been restored. Do not
        // overwrite a live source argument in that slot.
        let closure = (Gpr::Rsp, LIMIT - 8);
        if self.args.contains(&closure) || self.skip == closure {
            return None;
        }
        let (owner, ticks) = if let Some((fwd, calls)) = forward {
            guard_stack_space(a, miss, 3, fwd.slots + self.slots);
            (
                Some(Inline {
                    closure: fwd.target,
                    numeric: false,
                    miss,
                }),
                calls + 2,
            )
        } else {
            guard_stack_space(a, miss, 2, self.slots);
            (None, 2)
        };
        let (base, disp) = self.args[2];
        a.mov_rm64(SCR0, base, disp);
        crate::arch::x86_64_vm_stubs::pack_number(a, SCR2, miss);
        a.sar32_imm(SCR2, 3);
        a.mov_mr32(Gpr::Rsp, PACKED, SCR2);
        self.capture.guard(a, owner, self.wrapper, miss);
        a.mov_mr64(closure.0, closure.1, SCR0);
        a.mov32_rr(SCR0, SCR0);
        byte::captured_smi(a, self.limit.idx, self.limit.cell, miss);
        a.sar32_imm(SCR0, 3);
        a.mov_rm32(SCR1, Gpr::Rsp, PACKED);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::L, miss);
        self.child.guard(
            a,
            Some(Inline {
                closure,
                numeric: false,
                miss,
            }),
            self.decoder,
            miss,
        );
        a.mov_mr64(closure.0, closure.1, SCR0);

        // Validate the post-call cursor update before allocating. The
        // collector can neither mutate the receiver nor collect on success.
        byte::write_address(a, vm, module, id, self.key, self.store, miss)?;
        a.mov_mr64(Gpr::Rsp, ADDRESS, SCR0);
        a.mov_rm32(SCR0, SCR0, 0);
        call_vm_stub(a, JitStubId::UnpackSv, SCR1);
        a.mov_rm64(SCR2, self.skip.0, self.skip.1);
        a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
        for reg in [SCR0, SCR2] {
            a.cmp_rr(reg, SCR1);
            a.jcc(Cc::Ae, miss);
        }
        a.movq_xmm_gpr(F_SCR0, SCR2);
        a.addsd_rm(F_SCR0, base, disp);
        a.movq_xmm_gpr(F_SCR1, SCR0);
        a.addsd(F_SCR0, F_SCR1);
        a.movq_gpr_xmm(SCR0, F_SCR0);
        crate::arch::x86_64_vm_stubs::pack_number(a, SCR2, miss);
        a.mov_mr32(Gpr::Rsp, PACKED, SCR2);
        self.collector
            .emit(a, |r| self.args[r as usize], closure, ticks, miss, miss)?;
        commit(a);
        Some(())
    }
}
