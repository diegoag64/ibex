//! @ref LLP 0032.002#24-simplify-profitability-gates-build_cfgrs — guarded read-only callbacks share the caller's replay point

use super::*;

// Optional inputs may vary across many receiver shapes. Probe the
// complete cache and send unsupported reads to dispatch.
pub(super) fn optional_read(prefix: &[DecodedInst], op: Op) -> bool {
    matches!((prefix.last().map(|d| d.op), op),
        (Some(Op::JNullish { cond, .. }), Op::GetById { obj, .. }) if cond == obj)
}

// @ref LLP 0032.002#2.4 — a tested callback may guard an early return.
// The other path starts in the caller's frame with the call already charged.
// No edge can target the interior of the omitted suffix.
pub(super) fn early_return(code: &[DecodedInst], leaf: &Leaf) -> Option<usize> {
    let dst = leaf.result?;
    let pos = code.iter().position(|di| di.pc == leaf.pc)?;
    let [branch, load, ret, next, ..] = &code[pos + 1..] else {
        return None;
    };
    if !matches!(branch.op, Op::JTrue { cond, target } | Op::JFalse { cond, target }
            if cond == dst && target == next.pc)
        || !matches!(load.op, Op::LoadFalse(r) | Op::LoadTrue(r) if ret.op == Op::Ret(r))
        || code[..pos]
            .iter()
            .any(|di| di.op.jump_target().is_some_and(|t| t > next.pc))
        || !code[pos + 4..].iter().any(|di| {
            matches!(
                di.op,
                Op::Call0 { .. } | Op::Call1 { .. } | Op::Call2 { .. } | Op::Call3 { .. }
            )
        })
    {
        return None;
    }
    Some(pos + 4)
}

// @ref LLP 0032.002#2.4 — small receiver methods often return the size
// of a collection or test a field against a global constant. Keep non-
// returning length reads on their existing paths (e.g. truth tests).
pub(super) fn field_test(code: &[DecodedInst], pos: usize) -> bool {
    if code.len() > 12 || !matches!(code[0].op, Op::LoadThis(_)) {
        return false;
    }
    match code[pos].op {
        Op::GetLength { dst, .. } => {
            code.get(pos + 1).is_some_and(|d| d.op == Op::Ret(dst))
                && std::env::var_os("IBEX_JIT_NO_FIELD_LENGTH").is_none()
        }
        Op::Eq { .. } | Op::Neq { .. } => {
            code[..pos].iter().any(|d| matches!(d.op, Op::GetGlobalById { .. }))
                && std::env::var_os("IBEX_JIT_NO_FIELD_EQUALITY").is_none()
        }
        _ => false,
    }
}

// Only CELL_ARRAY has the same unconditional length read as dispatch.
// Other receivers, including proxies, retry the read or the inlined call.
pub(super) fn array_length(a: &mut X64Asm<'_>, regs: Gpr, obj: u8, miss: Label) {
    a.mov_rm64(SCR0, regs, offset(obj));
    forward::untag_object(a, miss);
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.cmp32_ri(SCR1, CELL_ARRAY as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4);
    a.cvtsi2sd_r64(F_SCR0, SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR0);
}

// @ref LLP 0032.002#2.4 — probe the live callee before the non-allocating helper.
// A changed target counts as a failed speculation. An unsupported key
// resumes at CallThis1 with the receiver, callee and argument already read.
impl Baseline<'_> {
    pub(super) fn call_this(
        &mut self,
        id: u32,
        code: &[DecodedInst],
        pos: usize,
        optional: bool,
        miss: Label,
    ) -> Option<usize> {
        let op = code[pos].op;
        let (Op::CallThis1 {
            dst,
            callee,
            this_r,
            a0,
        }
        | Op::CallThis2 {
            dst,
            callee,
            this_r,
            a0,
            ..
        }) = op
        else {
            return None;
        };
        let prefix = &code[..pos];
        let ic = prefix.iter().rev().find_map(|di| match di.op {
            Op::GetById { dst, obj, ic, .. } if dst == callee && obj == this_r => Some(ic),
            _ => None,
        })?;
        let pics = self
            .vm
            .modules
            .get(self.module as usize)?
            .ics_storage
            .get(id as usize)?;
        let IcHint::ProtoMethod { builtin_id, .. } = classify_live_pic(
            self.vm,
            pics.get(ic as usize)?,
            self.vm.shapes.proto_epoch & 0x00ff_ffff,
            self.vm.shapes.proto_mutation_epoch,
        )?
        else {
            return None;
        };
        let reads = BuiltinId::DataViewGetInt8 as u32..=BuiltinId::DataViewGetFloat64 as u32;
        let writes = BuiltinId::DataViewSetInt8 as u32..=BuiltinId::DataViewSetFloat64 as u32;
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(SCR0, REGS, offset(callee));
        guard_native_fn(&mut a, builtin_id, miss);
        let mut next = 0;
        if reads.contains(&builtin_id) || writes.contains(&builtin_id) {
            if let Op::CallThis2 { a1, .. } = op {
                call_native_fast(&mut a, builtin_id, this_r, &[a0, a1]);
            } else {
                call_native_fast(&mut a, builtin_id, this_r, &[a0]);
            }
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            if reads.contains(&builtin_id) {
                next = redundant_reload(code, pos, dst).unwrap_or(0);
            }
        } else if optional && matches!(op, Op::CallThis1 { .. }) {
            let bid = [BuiltinId::SetHas, BuiltinId::MapHas, BuiltinId::MapGet]
                .into_iter()
                .find(|bid| *bid as u32 == builtin_id)?;
            self.exits += 1;
            let cold =
                Self::exit_with_reason(a.buf, code[pos].pc, self.deopt, JIT_EXIT_REASON_COLD_OP);
            map_scan::lookup(&mut a, bid, REGS, this_r, a0, cold);
        } else {
            return None;
        }
        a.mov_mr64(REGS, offset(dst), SCR0);
        Some(next)
    }
}

// A successful numeric DataView read cannot run JS or change a property.
// Reuse the preceding load only if every path through the call loaded it
// into the same register, and neither the value nor its receiver is clobbered.
fn redundant_reload(code: &[DecodedInst], pos: usize, result: u8) -> Option<usize> {
    let before = code.get(pos.checked_sub(1)?)?;
    let after = code.get(pos + 1)?;
    let Op::GetById { obj, dst, atom, .. } = before.op else {
        return None;
    };
    if dst == obj
        || result == dst
        || result == obj
        || !matches!(after.op, Op::GetById { obj: o, dst: d, atom: k, .. }
            if (o, d, k) == (obj, dst, atom))
        || code[..pos].iter().any(|i| {
            i.op.jump_target()
                .is_some_and(|pc| pc == code[pos].pc || pc == after.pc)
        })
    {
        return None;
    }
    Some(code.get(pos + 2)?.pc)
}

// An indexed callback read may retry the call only before any effects.
pub(super) fn compact_index(a: &mut X64Asm<'_>, regs: Gpr, obj: u8, key: u8, miss: Label) {
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.mov_rm64(Gpr::Rdx, regs, offset(obj));
    a.mov_rm64(Gpr::Rcx, regs, offset(key));
    a.lea(Gpr::R8, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR0, SCR0, JitHelperId::CompactGetByVal as i32 * 8);
    a.call_r(SCR0);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
}

pub(super) fn direct_call(op: Op) -> Option<(u8, u8, Vec<u8>)> {
    Some(match op {
        Op::Call0 { dst, callee } => (dst, callee, vec![]),
        Op::Call1 { dst, callee, a0 } => (dst, callee, vec![a0]),
        Op::Call2 {
            dst,
            callee,
            a0,
            a1,
        } => (dst, callee, vec![a0, a1]),
        Op::Call3 {
            dst,
            callee,
            a0,
            a1,
            a2,
        } => (dst, callee, vec![a0, a1, a2]),
        _ => return None,
    })
}

/// Feedback selects a candidate only. Guard the actual callee at the call instruction.
pub(super) fn select(vm: &Vm, module: u32, id: u32, insts: &[DecodedInst]) -> Option<Leaf> {
    let pos = insts.iter().position(|d| {
        matches!(
            d.op,
            Op::Call0 { .. } | Op::Call1 { .. } | Op::Call2 { .. } | Op::Call3 { .. }
        )
    })?;
    let (prefix, call) = (&insts[..pos], &insts[pos]);
    let (dst, callee, args) = direct_call(call.op)?;
    let tail = matches!(&insts[pos+1..], [ret] if ret.op == Op::Ret(dst));
    if !tail && std::env::var_os("IBEX_JIT_NO_CALLBACKS").is_some() {
        return None;
    }
    let child = candidate(vm, module, id, prefix, callee)?;
    let (regs, body) = verified_leaf(vm, module, child)?;
    Some(Leaf {
        other: None,
        primary: Target {
            id: child,
            regs,
            body,
        },
        callee,
        result: (!tail).then_some(dst),
        args,
        pc: call.pc,
    })
}

impl Baseline<'_> {
    pub(super) fn inline_leaf(&mut self, caller: u32, leaf: &Leaf) -> Option<()> {
        self.exits += 2;
        let miss = Self::emit_exit(&mut self.buf, leaf.pc, self.deopt);
        let refill =
            Self::exit_with_reason(&mut self.buf, leaf.pc, self.deopt, JIT_EXIT_REASON_FUEL);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(SCR0, REGS, offset(leaf.callee));
        let result = leaf.result;
        let inline = Inline {
            numeric: false,
            miss,
            closure: (REGS, offset(leaf.callee)),
        };
        // guard_closure leaves the callee in SCR0 on a mismatch. Only a
        // different target may try the second arm. A failed operation inside
        // either body must replay the original call.
        let join = a.buf.new_label();
        if let Some(other) = &leaf.other {
            let alt = a.buf.new_label();
            guard_closure(&mut a, other.id, alt);
            self.emit_callback(caller, inline, refill, result, &leaf.args, other)?;
            a = X64Asm::new(&mut self.buf);
            a.jmp(join);
            a.buf.bind(alt);
        }
        guard_closure(&mut a, leaf.primary.id, miss);
        self.emit_callback(caller, inline, refill, result, &leaf.args, &leaf.primary)?;
        self.buf.bind(join);
        Some(())
    }

    pub(super) fn numeric_callback(
        &mut self,
        caller: u32,
        miss: Label,
        base: u8,
        dst: u8,
        t: &Target,
    ) -> Option<()> {
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(SCR0, REGS, offset(base));
        guard_closure(&mut a, t.id, miss);
        let frame = Inline {
            miss,
            closure: (REGS, offset(base)),
            numeric: true,
        };
        let argc = self.view.function_meta(t.id)?.num_params as u8;
        let args: Vec<_> = (0..argc).map(|i| base + 2 + i).collect();
        self.emit_callback(caller, frame, miss, Some(dst), &args, t)
    }

    pub(super) fn unary_callback(
        &mut self,
        caller: u32,
        miss: Label,
        callee: u8,
        dst: u8,
        arg: u8,
        target: &Target,
    ) -> Option<()> {
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(SCR0, REGS, offset(callee));
        guard_closure(&mut a, target.id, miss);
        let frame = Inline {
            miss,
            closure: (REGS, offset(callee)),
            numeric: false,
        };
        self.emit_callback(caller, frame, miss, Some(dst), &[arg], target)
    }

    fn emit_callback(
        &mut self,
        caller: u32,
        inline: Inline,
        refill: Label,
        result: Option<u8>,
        args: &[impl Into<Binding> + Copy],
        target: &Target,
    ) -> Option<()> {
        let regs = target.regs;
        let mut a = X64Asm::new(&mut self.buf);
        let slots = i32::from(regs).max(args.len() as i32);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_ri(SCR0, 1);
        a.jcc(Cc::Be, refill);
        guard_call_stack(&mut a, inline.miss, slots);
        if result.is_none() {
            let _ = identity_test(self, target, args);
            a = X64Asm::new(&mut self.buf);
        }
        // A miss discards scratch and retries the call. Only a terminal
        // object return may allocate, after every possible miss.
        for r in 0..regs as usize {
            if let Some(&arg) = args.get(r) {
                match arg.into() {
                    Binding::Frame(i) => a.mov_rm64(SCR0, REGS, offset(i)),
                    Binding::Small(slot) => {
                        a.mov_rm32(SCR0, Gpr::Rbp, slot);
                        call_vm_stub(&mut a, JitStubId::UnpackSv, SCR1);
                    }
                    Binding::Upval(_) => return None,
                }
            } else if r == args.len() {
                a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
            }
            a.mov_mr64(Gpr::Rsp, r as i32 * 8, SCR0);
        }
        if let Some(dst) = result {
            let outer_return = self.done;
            self.done = self.buf.new_label();
            self.body(target.id, &target.body, None, Some(inline))?;
            self.buf.bind(self.done);
            self.done = outer_return;
            X64Asm::new(&mut self.buf).mov_mr64(REGS, offset(dst), SCR0);
            self.set_metadata(caller)
        } else {
            self.body(target.id, &target.body, None, Some(inline))
        }
    }
}

// A successful GetById here is a read of data or a proven absence. Accessors
// transfer to dispatch before this code keeps a copy. Cache only a dominating
// read on a path without calls, stores or changes to its receiver register.
pub(super) const SAVED_READ: i32 = -48;
pub(super) fn repeated_read(code: &[DecodedInst]) -> Option<(usize, (u8, u16))> {
    let first = code
        .iter()
        .position(|di| matches!(di.op, Op::GetById { .. }))?;
    let Op::GetById { obj, atom, .. } = code[first].op else {
        return None;
    };
    if code[..first].iter().any(|di| di.op.jump_target().is_some()) {
        return None;
    }
    let mut again = false;
    for (i, d) in code[first..].iter().enumerate() {
        match d.op {
            Op::GetById {
                obj: receiver,
                atom: key,
                ..
            } => again |= i != 0 && (obj, atom) == (receiver, key),
            Op::LoadCell { .. }
            | Op::JStrictEq { .. }
            | Op::JStrictNeq { .. }
            | Op::JFalse { .. }
            | Op::JTrue { .. }
            | Op::Ret(_)
            | Op::RetUndef
            | Op::LoadTrue(_)
            | Op::LoadFalse(_)
            | Op::LoadUndef(_) => {}
            _ => return None,
        }
        if ibex_aot::analyze::op_use_def(d.op, 256).1.contains(obj) {
            return None;
        }
    }
    again.then_some((first, (obj, atom)))
}

// @ref LLP 0032.002#2.4 — read the live captures of a forwarding wrapper directly
// from its closure. Only guardable reads may precede the call. Keep all their
// results in native scratch so any miss can replay the wrapper from PC zero.
#[derive(Clone, Copy)]
enum Binding {
    Frame(u8),
    Upval(u8),
    Small(i32),
}

impl From<u8> for Binding {
    fn from(register: u8) -> Self {
        Self::Frame(register)
    }
}

fn captured(a: &mut X64Asm<'_>, idx: u8, tag: u32, miss: Label) {
    load_small_upval(a, idx, None);
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, tag as i32);
    a.jcc(Cc::Ne, miss);
    a.and32_ri(SCR0, !SV_TAG_MASK);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
}

pub(super) fn identity_read(body: &[DecodedInst]) -> Option<(u8, u8, u16, u8, Cc)> {
    // Only the read can change a register before the comparison. The
    // other operand must still name a packed argument from the wrapper.
    let (read, eq, ret) = match body {
        [read, eq, ret] => (read, eq, ret),
        [j, read, skip, undef, eq, ret] => {
            let Op::GetById { dst, obj, .. } = read.op else {
                return None;
            };
            if j.op
                != (Op::JNullish {
                    cond: obj,
                    target: undef.pc,
                })
                || undef.op != Op::LoadUndef(dst)
                || skip.op != (Op::Jmp { target: eq.pc })
            {
                return None;
            }
            (read, eq, ret)
        }
        _ => return None,
    };
    let Op::GetById {
        dst: v,
        obj,
        atom,
        ic,
    } = read.op
    else {
        return None;
    };
    let (dst, x, y, cc) = match eq.op {
        Op::StrictEq { dst, a, b } => (dst, a, b, Cc::E),
        Op::StrictNeq { dst, a, b } => (dst, a, b, Cc::Ne),
        _ => return None,
    };
    let arg = match (x == v, y == v) {
        (true, false) => y,
        (false, true) => x,
        _ => return None,
    };
    if ret.op != Op::Ret(dst) {
        return None;
    }
    Some((obj, arg, atom, ic, cc))
}

// @ref LLP 0032.002#2.4 — compare live object and symbol identities in
// SmallValue form for a direct or optional field test. All other inputs
// keep the inlined body, including nullish handling and getter replay.
fn identity_test(
    b: &mut Baseline<'_>,
    target: &Target,
    args: &[impl Into<Binding> + Copy],
) -> Option<()> {
    let (obj, arg, _, ic, cc) = identity_read(&target.body)?;
    let Binding::Frame(src) = (*args.get(obj as usize)?).into() else {
        return None;
    };
    let Binding::Small(key) = (*args.get(arg as usize)?).into() else {
        return None;
    };
    if std::env::var_os("IBEX_JIT_NO_CAPTURED_IDENTITY").is_some() {
        return None;
    }
    let pic =
        b.vm.modules
            .get(b.module as usize)?
            .ics_storage
            .get(target.id as usize)?
            .get(ic as usize)?;
    // A site can also have inherited or absent hits. Only the data
    // entries with ordinary shapes can participate in the shortcut.
    let mut own = ibex_vm::abi::Pic4::default();
    let entries = pic
        .entries
        .iter()
        .filter(|e| e.kind_epoch & 255 == C_PIC_OWN_INLINE);
    for (dst, entry) in own.entries.iter_mut().zip(entries) {
        *dst = *entry;
    }
    let slots = match classify_live_pic(
        b.vm,
        &own,
        b.vm.shapes.proto_epoch & 0x00ff_ffff,
        b.vm.shapes.proto_mutation_epoch,
    )? {
        IcHint::MonoOwnInline { shape_id, slot } => {
            crate::hir::InlineSlots([(shape_id, slot), (0, 0), (0, 0), (0, 0)])
        }
        IcHint::PolyOwnInline { slots } => slots,
        _ => return None,
    };
    let mut a = X64Asm::new(&mut b.buf);
    let slow = a.buf.new_label();
    a.mov_rm64(SCR0, REGS, offset(src));
    X64Emitter::read_inline_slots(&mut a, slots, None, false, slow);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, slow);
    a.mov_rm32(SCR2, Gpr::Rbp, key);
    // A symbol has bit 3 clear. Object keys can have either value of
    // that bit, as their low three bits alone specify the pointer tag.
    const _: () = assert!(SV_TAG_OBJECT == 0);
    a.mov32_rr(SCR3, SCR2);
    a.and32_ri(SCR3, SV_TAG_MASK | 8);
    a.cmp32_ri(SCR3, SV_TAG_SYM_OR_CAP as i32);
    let compare = a.buf.new_label();
    a.jcc(Cc::E, compare);
    a.test32_ri(SCR3, SV_TAG_MASK);
    a.jcc(Cc::Ne, slow);
    a.buf.bind(compare);
    a.cmp32_rr(SCR0, SCR2);
    const _: () = assert!(VAL_ETAG_FALSE & 255 == 0 && VAL_ETAG_TRUE == VAL_ETAG_FALSE + 1);
    a.mov_ri64(SCR0, VAL_ETAG_FALSE);
    a.setcc_raw(cc, SCR0);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.jmp(b.done);
    a.buf.bind(slow);
    Some(())
}

pub(super) fn captured_tail(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    leaf: &Leaf,
) -> Option<CompiledCode> {
    let target = &leaf.primary;
    if leaf.result.is_some() || leaf.other.is_some() {
        return None;
    }
    let mut b = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    b.prologue(true, true);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let fuel = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_FUEL);
    b.exits += 2;
    let mut a = X64Asm::new(&mut b.buf);
    let mut regs: [Binding; 256] = std::array::from_fn(|i| Binding::Frame(i as u8));
    // The stubs own the first 24 bytes below OFF_TMP_OUT.
    let mut slot = OFF_TMP_OUT - 32;
    let mut skip = 0;
    for (i, d) in code.iter().enumerate() {
        if d.pc < skip {
            continue;
        }
        if d.pc == leaf.pc {
            break;
        }
        let dst = match d.op {
            Op::GetUpvals { dst, start, count } => {
                for j in 0..count {
                    regs[dst.checked_add(j)? as usize] = Binding::Upval(start.checked_add(j)?);
                }
                continue;
            }
            Op::Mov { dst, src } => {
                regs[dst as usize] = regs[src as usize];
                continue;
            }
            Op::LoadCell { dst, cell } => {
                let Binding::Upval(idx) = regs[cell as usize] else {
                    return None;
                };
                captured(&mut a, idx, SV_TAG_CELL, miss);
                a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
                a.cmp32_ri(SCR1, CELL_UPVAL_CELL as i32);
                a.jcc(Cc::Ne, miss);
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, UPVAL_OFF_VALUE as i32);
                dst
            }
            Op::JTrue { cond, target }
                if code.get(i + 2)?.pc == target
                    && matches!(code[i + 1].op, Op::ThrowError { .. }) =>
            {
                let Binding::Small(pos) = regs[cond as usize] else {
                    return None;
                };
                a.mov_rm32(SCR0, Gpr::Rbp, pos);
                a.cmp32_ri(SCR0, ibex_value::SmallValue::TRUE.0 as i32);
                a.jcc(Cc::Ne, miss);
                skip = target;
                continue;
            }
            Op::GetByIdx { obj, dst, idx } => {
                let Binding::Upval(key) = regs[obj as usize] else {
                    return None;
                };
                captured(&mut a, key, SV_TAG_OBJECT, miss);
                region::constant_small_value(&mut a, idx, miss);
                dst
            }
            _ => return None,
        };
        if slot < OFF_TA_CACHE_0 + 24 {
            return None;
        }
        a.mov_mr32(Gpr::Rbp, slot, SCR0);
        regs[dst as usize] = Binding::Small(slot);
        slot -= 4;
    }
    let Binding::Small(pos) = regs[leaf.callee as usize] else {
        return None;
    };
    a.mov_rm32(SCR0, Gpr::Rbp, pos);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    guard_closure(&mut a, target.id, miss);
    // A guarded object SmallValue holds its cage offset in the low word
    // just like a frame Value. Nested capture reads can use the live closure.
    let inline = Inline {
        numeric: false,
        miss,
        closure: (Gpr::Rbp, pos),
    };
    let mut args = [Binding::Frame(0); 3];
    let args = args.get_mut(..leaf.args.len())?;
    for (dst, &src) in args.iter_mut().zip(&leaf.args) {
        *dst = regs[src as usize];
    }
    b.emit_callback(id, inline, fuel, None, args, target)?;
    b.finish(id)
}

// Resolve only a possible inline target. A changed binding or a call reached
// on a different path must fail guard_closure at the call instruction.
pub(super) fn candidate(
    vm: &Vm,
    module: u32,
    id: u32,
    prefix: &[DecodedInst],
    callee: u8,
) -> Option<u32> {
    let snap = FeedbackSnapshot::capture_live(vm, module, id);
    let mut source = callee;
    let mut candidate = None;
    for di in prefix.iter().rev() {
        match di.op {
            Op::Mov { dst, src } if dst == source => source = src,
            Op::LoadCell { dst, cell } if dst == source => source = cell,
            Op::GetUpval { dst, idx } if dst == source => {
                candidate = snap.upval_closures.get(&idx);
                break;
            }
            Op::GetUpvals { dst, start, count } if source >= dst && source - dst < count => {
                candidate = snap.upval_closures.get(&start.checked_add(source - dst)?);
                break;
            }
            _ => {}
        }
    }
    let &child = candidate.or_else(|| snap.param_closures.get(&source))?;
    if child == id {
        return None;
    }
    Some(child)
}

// @ref LLP 0032.003#2.3 — the numeric callback is straight-line and
// replayable from its caller. No call or observer can see a partial run.
pub(super) fn arithmetic(
    buf: &mut CodeBuf,
    view: &ModuleView<'_>,
    code: &[DecodedInst],
    miss: Label,
) -> Option<usize> {
    use super::super::x86_64::ALLOC_FP;
    use ibex_aot::analyze::{RegSet, op_use_def};

    let n = code
        .iter()
        .take_while(|d| {
            matches!(
                d.op,
                Op::LoadI8 { .. }
                    | Op::LoadZero(_)
                    | Op::LoadConstF64 { .. }
                    | Op::Add { .. }
                    | Op::Sub { .. }
                    | Op::Mul { .. }
                    | Op::Div { .. }
            )
        })
        .count();
    if n < 3 || n == code.len() || std::env::var_os("IBEX_JIT_NO_INLINE_ARITH").is_some() {
        return None;
    }
    let (run, rest) = code.split_at(n);
    let mut inputs = RegSet::EMPTY;
    let mut writes = RegSet::EMPTY;
    for d in run {
        let (reads, defs) = op_use_def(d.op, 32);
        inputs.union_with(reads.difference(writes));
        writes.union_with(defs);
        if let Op::LoadConstF64 { idx, .. } = d.op {
            view.const_f64(idx)?;
        }
    }
    let used = inputs.union(writes);
    if used.len() > ALLOC_FP.len() {
        return None;
    }
    let mut locations = [F_SCR0; 32];
    for (r, xmm) in used.iter().zip(ALLOC_FP) {
        *locations.get_mut(r as usize)? = xmm;
    }
    let xmm = |r: u8| locations[r as usize];
    let mut live = RegSet::EMPTY;
    for d in rest.iter().rev() {
        let (reads, defs) = op_use_def(d.op, 32);
        live = live.difference(defs).union(reads);
    }

    let mut a = X64Asm::new(buf);
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    for r in inputs.iter() {
        a.mov_rm64(SCR0, Gpr::Rsp, offset(r));
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
        a.movq_xmm_gpr(xmm(r), SCR0);
    }
    for d in run {
        let (dst, value) = match d.op {
            Op::LoadI8 { dst, imm } => (dst, f64::from(imm)),
            Op::LoadZero(dst) => (dst, 0.0),
            Op::LoadConstF64 { dst, idx } => (dst, view.const_f64(idx).unwrap()),
            Op::Mul { dst, a: x, b: y }
            | Op::Div { dst, a: x, b: y }
            | Op::Add { dst, a: x, b: y }
            | Op::Sub { dst, a: x, b: y } => {
                // Preserve the right operand when bytecode reuses its slot.
                let out = if dst == y && x != y { F_SCR0 } else { xmm(dst) };
                a.movaps_rr(out, xmm(x));
                match d.op {
                    Op::Add { .. } => a.addsd(out, xmm(y)),
                    Op::Mul { .. } => a.mulsd(out, xmm(y)),
                    Op::Div { .. } => a.divsd(out, xmm(y)),
                    _ => a.subsd(out, xmm(y)),
                }
                a.movaps_rr(xmm(dst), out);
                continue;
            }
            _ => unreachable!(),
        };
        a.mov_ri64(SCR0, ibex_value::Value::from_f64(value).0);
        a.movq_xmm_gpr(xmm(dst), SCR0);
    }
    // Private intermediates are doubles. Before exposing any of them to
    // tagged operations, apply the scalar emitter's NaN/tag check.
    for r in writes.intersect(live).iter() {
        a.movq_gpr_xmm(SCR0, xmm(r));
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
        a.mov_mr64(Gpr::Rsp, offset(r), SCR0);
    }
    Some(rest[0].pc)
}

pub(super) fn numeric_value(
    a: &mut X64Asm<'_>,
    view: &ModuleView<'_>,
    op: Op,
    regs: Gpr,
    miss: Label,
) -> Option<u8> {
    if let Op::LoadConstF64 { dst, idx } = op {
        a.mov_ri64(SCR0, ibex_value::Value::from_f64(view.const_f64(idx)?).0);
        return Some(dst);
    }
    // @ref LLP 0030.003#2 — ToNumeric is identity only for a number.
    // In particular, adding zero would change the old value of -0.
    if let Op::IncDec { dst, old, delta } = op {
        a.mov_rm64(SCR0, regs, offset(old));
        a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
        if delta != 0 {
            a.movq_xmm_gpr(F_SCR0, SCR0);
            a.mov_ri64(SCR1, f64::from(delta).to_bits());
            a.movq_xmm_gpr(F_SCR1, SCR1);
            a.addsd(F_SCR0, F_SCR1);
            crate::arch::x86_64_mem::canonical_bits(a, F_SCR0);
        }
        return Some(dst);
    }
    let (dst, x, y) = match op {
        Op::Eq { dst, a, b }
        | Op::Neq { dst, a, b }
        | Op::Gt { dst, a, b }
        | Op::Mul { dst, a, b }
        | Op::Div { dst, a, b }
        | Op::Add { dst, a, b }
        | Op::AddN { dst, a, b }
        | Op::Sub { dst, a, b }
        | Op::SubN { dst, a, b } => (dst, a, b),
        _ => return None,
    };
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    for (r, xmm) in [(x, F_SCR0), (y, F_SCR1)] {
        a.mov_rm64(SCR0, regs, offset(r));
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
        a.movq_xmm_gpr(xmm, SCR0);
    }
    match op {
        Op::Eq { .. } | Op::Neq { .. } => {
            // @ref LLP 0032.002#2.4 — both inputs are numbers. Unordered
            // sets ZF as well, so explicitly select unequal for NaN.
            let equal = u64::from(matches!(op, Op::Eq { .. }));
            a.ucomisd(F_SCR0, F_SCR1);
            a.mov_ri64(SCR0, VAL_ETAG_FALSE | equal);
            a.mov_ri64(SCR1, VAL_ETAG_FALSE | (equal ^ 1));
            a.cmov64(Cc::Ne, SCR0, SCR1);
            a.cmov64(Cc::P, SCR0, SCR1);
            return Some(dst);
        }
        Op::Gt { .. } => {
            // Unsigned above also excludes unordered pairs (NaN).
            a.ucomisd(F_SCR0, F_SCR1);
            a.mov_ri64(SCR0, VAL_ETAG_FALSE);
            a.mov_ri64(SCR1, VAL_ETAG_TRUE);
            a.cmov64(Cc::A, SCR0, SCR1);
            return Some(dst);
        }
        Op::Add { .. } | Op::AddN { .. } => a.addsd(F_SCR0, F_SCR1),
        Op::Mul { .. } => a.mulsd(F_SCR0, F_SCR1),
        Op::Div { .. } => a.divsd(F_SCR0, F_SCR1),
        _ => a.subsd(F_SCR0, F_SCR1),
    }
    // A numeric NaN below the tag range can still have a visible sign
    // or payload when the next operation writes a floating-point view.
    crate::arch::x86_64_mem::canonical_bits(a, F_SCR0);
    Some(dst)
}

pub(super) fn math_builtin(
    vm: &Vm,
    module: u32,
    id: u32,
    prefix: &[DecodedInst],
    callee: u8,
) -> Option<u32> {
    let ic = prefix.iter().rev().find_map(|di| match di.op {
        Op::GetById { dst, ic, .. } if dst == callee => Some(ic),
        _ => None,
    })?;
    let pic = vm
        .modules
        .get(module as usize)?
        .ics_storage
        .get(id as usize)?
        .get(ic as usize)?;
    let IcHint::OwnNativeFn { builtin_id, .. } = classify_live_pic(
        vm,
        pic,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )?
    else {
        return None;
    };
    use BuiltinId::*;
    matches!(
        BuiltinId::from_u32(builtin_id),
        MathAbs | MathFloor | MathCeil | MathRound | MathLog | MathSqrt | MathClz32
    )
    .then_some(builtin_id)
}

// @ref LLP 0032.003#2.3 — these slots belong to this region entry only.
// A non-number can never match. A real hit uses the entire double bit pattern.
const LOG_INPUT: i32 = -INDEXED_FRAME - 8;
const LOG_RESULT: i32 = -INDEXED_FRAME - 16;

pub(super) fn init_log_cache(a: &mut X64Asm<'_>) {
    a.sub_ri32(Gpr::Rsp, 16);
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    a.mov_mr64(Gpr::Rbp, LOG_INPUT, SCR0);
}

// @ref LLP 0032.003#2.3 — the numeric native path cannot allocate or invoke user code.
// Keep the outgoing seventh SysV argument below the inline register file.
pub(super) fn unary_math(a: &mut X64Asm<'_>, bid: u32, callee: u8, arg: u8, miss: Label) {
    a.mov_rm64(SCR0, Gpr::Rsp, offset(callee));
    guard_native_fn(a, bid, miss);
    let cached = (bid == BuiltinId::MathLog as u32
        && std::env::var_os("IBEX_JIT_NO_LOG_REUSE").is_none())
    .then(|| {
        let fresh = a.buf.new_label();
        let done = a.buf.new_label();
        a.mov_rm64(SCR1, Gpr::Rsp, offset(arg));
        a.mov_ri64(SCR0, VAL_FIRST_TAG_BITS);
        a.cmp_rr(SCR1, SCR0);
        a.jcc(Cc::Ae, miss);
        a.mov_rm64(SCR0, Gpr::Rbp, LOG_INPUT);
        a.cmp_rr(SCR1, SCR0);
        a.jcc(Cc::Ne, fresh);
        a.mov_rm64(SCR0, Gpr::Rbp, LOG_RESULT);
        a.jmp(done);
        a.buf.bind(fresh);
        done
    });
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.mov_ri32(Gpr::Rdx, bid as i32);
    a.mov_ri64(Gpr::Rcx, VAL_ETAG_UNDEFINED);
    a.lea(Gpr::R8, Gpr::Rsp, offset(arg));
    a.mov_ri32(Gpr::R9, 1);
    a.sub_ri32(Gpr::Rsp, 16);
    a.lea(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_mr64(Gpr::Rsp, 0, SCR0);
    a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR1, SCR1, JitHelperId::TryCallNativeFast as i32 * 8);
    a.call_r(SCR1);
    a.add_ri32(Gpr::Rsp, 16);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    if let Some(done) = cached {
        a.mov_rm64(SCR1, Gpr::Rsp, offset(arg));
        a.mov_mr64(Gpr::Rbp, LOG_INPUT, SCR1);
        a.mov_mr64(Gpr::Rbp, LOG_RESULT, SCR0);
        a.buf.bind(done);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::run_mode;
    use super::*;

    #[test]
    fn optional_collection_keys_keep_the_callee_and_observe_getters_once() {
        let src = r#"
            function bind(table) { return item => table.METHOD(item?.key); }
            const keys = TABLE, lookup = bind(keys);
            let reads = 0, count = 0;
            for (let i = 0; i < 24; i++) count += +lookup({key:"a"});
            count += +lookup(null);
            count += +lookup({get key() {
                ++reads;
                keys.METHOD = function(k) { return this === keys && k === "b"; };
                return "b";
            }});
            count += +lookup({key:"b"});
            print(count, reads);
        "#;
        for (table, method, expected) in [
            ("new Set(['a', undefined])", "has", "26 1"),
            ("new Map([['a',1],[undefined,2]])", "has", "26 1"),
            ("new Map([['a',1],[undefined,2],['b',3]])", "get", "30 1"),
        ] {
            let src = src.replace("TABLE", table).replace("METHOD", method);
            check_predicate(&src, expected, |op| matches!(op, Op::CallThis1 { .. }));
        }
    }

    #[test]
    fn optional_callback_charges_before_reentering_the_caller() {
        let src = r#"
            (function () {
                function nonempty(x) { return Array.isArray(x) && x.length > 0; }
                function any(o, report) {
                    if (!nonempty(o?.xs)) return false;
                    return report(o.xs);
                }
                let hits = 0, reads = 0, count = 0;
                function yes(x) { ++hits; return x[0]; }
                for (let i = 0; i < 24; i++) count += +any({}, yes);
                count += +any(null, yes);
                count += +any({xs:[]}, yes);
                count += +any({xs:[1]}, yes);
                count += +any({get xs(){ ++reads; return [2]; }}, yes);
                Array.isArray = x => true;
                count += +any({xs:{length:1, 0:4}}, yes);
                print(count, hits, reads);
            })();
        "#;
        check_predicate(src, "7 3 2", |op| matches!(op, Op::JNullish { .. }));
    }

    fn check_predicate(src: &str, expected: &str, compiled: fn(Op) -> bool) {
        for step in [1, 7, 17, u64::MAX] {
            let plain = run_mode(src, step, false, false, |_| false);
            assert_eq!(plain.0, expected);
            for stress in [false, true] {
                assert_eq!(run_mode(src, step, true, stress, compiled), plain);
            }
        }
    }

    #[test]
    fn length_hints_guard_the_read_receiver_and_replay_once() {
        let src = r#"
            class Stack {
                constructor() { this.items = [{n:4}, {n:5}]; this.i=0; }
                get length() { return this.i+1; }
                top() { return this.items[this.i]; }
            }
            function read(a, b) {
                if (a.length > 0) return b.top().n;
                return 0;
            }
            const x = new Stack();
            let hits=0, sum=0;
            for(let i=0; i<32; ++i) {
                x.i = i & 1;
                sum += read(x, x);
            }
            TAIL
            print(sum+hits);
        "#;
        for (tail, expected) in [
            ("", "144"),
            ("sum += read({get length(){ ++hits; return 0; }}, x);", "145"),
            ("Object.defineProperty(Stack.prototype, 'length', {get(){ ++hits; return 0; }}); sum += read(x, x);", "145"),
            ("x.i = -1; sum += read(x, x);", "144"),
        ] {
            let src = src.replace("TAIL", tail);
            for step in [1, 7, u64::MAX] {
                let plain = run_mode(&src, step, false, false, |_| false);
                assert_eq!(plain.0, expected);
                for stress in [false, true] {
                    let jit = run_mode(&src, step, true, stress, |op| matches!(op, Op::GetLength { .. }));
                    assert_eq!(jit, plain, "{tail} step {step}");
                }
            }
        }
    }

    #[test]
    fn read_only_accessors_preserve_replay_fuel_and_prototypes() {
        let source = r#"
            class Index {
                constructor() { this.values = [{n:4}, {n:5}]; this.i=0; }
                get length() { return this.i+1; }
                get start() { return this.i + (-128); }
                top() { return this.values[this.i]; }
            }
            const x = new Index();
            let hits=0, sum=0;
            for(let i=0; i<32; ++i) {
                x.i=i&1;
                sum += x.length + x.top().n;
                if (x.start !== x.i - 128) throw i;
            }
            x.i=-268435456;
            if (x.start !== -268435584) throw x.i;
            x.i=268435455;
            if (x.length !== 268435456) throw x.i;
            x.i=-1;
            const low=x.top();
            x.i=2;
            const high=x.top();
            x.i=1;
            x.values[1]=7;
            sum+=x.top();
            x.values[1]={n:9};
            delete x.values[1];
            const proto=Object.create(Array.prototype);
            Object.defineProperty(proto,'1',{get(){++hits; return {n:11}}});
            Object.setPrototypeOf(x.values,proto);
            sum+=x.top().n;
            x.i='2';
            const longer=x.length;
            Object.defineProperty(x,'i',{get(){++hits; return 0}});
            sum+=x.length+x.top().n;
            print(sum,hits,low,high,longer);
        "#;
        for step in [u64::MAX, 7, 1] {
            let compiled = |op| matches!(op, Op::GetByVal { .. });
            let expected = run_mode(source, step, false, false, compiled);
            assert_eq!(expected.0, "215 3 undefined undefined 21");
            for stress in [false, true] {
                assert_eq!(run_mode(source, step, true, stress, compiled), expected);
            }
        }
    }

    #[test]
    fn captured_identity_reloads_both_values_and_preserves_getters() {
        let src = r#"
            let same = (obj, tag, unused) => obj?.kind === tag;
            const a = Symbol("tag"), b = Symbol("tag"), keys = [a];
            function make(tags) {
                const matches = obj => same(obj, tags[0], Token);
                class Token {}
                return matches;
            }
            const matches = make(keys);
            const one = {before:0, kind:a}, two = {kind:b};
            for (let i = 0; i < 50; i++) {
                if (!matches(one) || matches(two)) throw 1;
            }
            one.kind = b;
            if (matches(one) || matches(null)) throw 2;
            keys[0] = b;
            if (!matches(one) || !matches(two)) throw 3;
            keys[0] = one;
            two.kind = one;
            if (!matches(two) || matches(one)) throw 4;
            keys[0] = 0;
            one.kind = -0;
            if (!matches(one)) throw 5;
            keys[0] = undefined;
            if (!matches(null)) throw 6;
            keys[0] = b;
            let gets = 0;
            Object.defineProperty(one, "kind", {get() { gets++; return b; }});
            if (!matches(one)) throw 7;
            const proxy = new Proxy(two, {get() { gets++; return b; }});
            if (!matches(proxy)) throw 8;
            print(gets);
        "#;
        for step in [1, 7, u64::MAX] {
            let call = |op| matches!(op, Op::Call3 { .. });
            let expected = run_mode(src, step, false, false, call);
            assert_eq!(expected.0, "2");
            for stress in [true, false] {
                assert_eq!(run_mode(src, step, true, stress, call), expected);
            }
        }
    }

    #[test]
    fn captured_tail_replays_uninitialized_bindings_and_index_access() {
        let src = r#"
            let read = (o, k, f) => o?.key === k, gets = 0, errors = 0;
            function make(keys, late) {
                const matches = o => read(o, keys[0], Token);
                if (late) {
                    try { matches({key:null}); }
                    catch(e) { if (e instanceof ReferenceError) errors++; else throw e; }
                }
                class Token {}
                return matches;
            }
            const a = Symbol("a"), b = Symbol("b");
            for (let t = 0; t < 5; t++) {
                const keys = [a], matches = make(keys, t > 0);
                for (let i = 0; i < 20; i++) if (!matches({key:a})) throw 1;
                keys[0] = b;
                if (!matches({key:b})) throw 2;
            }
            const keys = [a], m = make(keys, false);
            const proto = Object.create(Array.prototype, {0:{get(){ gets++; return b; }}});
            Object.setPrototypeOf(keys, proto);
            delete keys[0];
            if (!m({key:b})) throw 3;
            const m2 = make(new Proxy([a], {get(o,k){ gets++; return o[k]; }}), false);
            if (!m2({key:a})) throw 4;
            print(errors + "|" + gets);
        "#;
        for step in [1, 7, u64::MAX] {
            let call = |op| matches!(op, Op::Call3 { .. });
            let expected = run_mode(src, step, false, false, call);
            assert_eq!(expected.0, "4|2");
            assert_eq!(run_mode(src, step, true, true, call), expected);
        }
    }

    #[test]
    fn captured_tail_tracks_live_closures_and_replays_getters_once() {
        let src = r#"
            function make(token) { return (o, k, f) => o?.kind === k && o.tag === token; }
            const one = Symbol("one"), two = Symbol("two");
            let read = make(one);
            const keys = [one];
            const matches = o => read(o, keys[0], Fallback);
            class Fallback {}
            const obj = {kind: one, tag: one};
            let count = 0, gets = 0;
            for (let i = 0; i < 60; i++) if (matches(obj)) count++;
            read = make(two);
            if (matches(obj)) throw 1;
            obj.tag = two;
            keys[0] = two;
            if (matches(obj)) throw 2;
            if (!matches({tag: two, get kind() { ++gets; return two; }})) throw 3;
            read = (o,k,f) => f;
            if (matches(obj) !== Fallback) throw 4;
            Object.defineProperty(keys, "0", {get() { ++gets; return one; }});
            if (matches(obj) !== Fallback) throw 5;
            print(count + "|" + gets);
        "#;
        for step in [1, 7, 17, u64::MAX] {
            let call = |op| matches!(op, Op::Call3 { .. });
            let expected = run_mode(src, step, false, false, call);
            assert_eq!(expected.0, "60|2");
            for stress in [true, false] {
                assert_eq!(run_mode(src, step, true, stress, call), expected);
            }
        }
    }

    #[test]
    fn inlined_callback_reads_live_captures_and_resumes_after_success() {
        let src = r#"
            function test(fn, x, flag) {
                let v = fn(x);
                if (v !== undefined) return flag.name;
                return 0;
            }
            function make(a, b) {
                return x => {
                    if (x.type === a && x.ready || x.type === b) return true;
                };
            }
            const one = make('a', 'b'), two = make('b', 'c');
            const args = ['text', [], {type:'a',ready:true}, {type:'b',ready:false},
                {type:'a'}, {type:'a',ready:'yes'}, {type:'b',ready:NaN}, {type:'b',ready:0n}];
            let out='', reads=0;
            const flag={name:'ok'};
            for (let i=0;i<80;i++) {
                out+=test((i & 8)?one:two, args[i&7], flag);
            }
            const changing = { get type(){ reads++; return reads === 1 ? 'x' : 'b'; } };
            out+=test(one, changing, flag);
            out+=test(one, {type:'b'}, {get name(){ reads++; return 'yes'; }});
            out+=test(x => true, 'other', flag);
            print(out,reads);
        "#;
        for step in [u64::MAX, 17, 7, 3] {
            let call = |op| matches!(op, Op::Call1 { .. });
            let expected = run_mode(src, step, false, false, call);
            for stress in [true, false] {
                assert_eq!(run_mode(src, step, true, stress, call), expected);
            }
        }
    }

    #[test]
    fn recompile_keeps_both_targets_and_rejects_a_third() {
        let src = r#"
            function call(f, x) {
                const v = f(x);
                return v === undefined ? 0 : v;
            }
            function read(o) { return o[0]; }
            function field(o) { return o.code; }
            function other(o) { return -1; }
            let n=0;
            const a=[3], b={code:4};
            for (let i=0;i<50;i++) n += call(read,a);
            for (let i=0;i<50;i++) n += call(field,b);
            for (let i=0;i<100;i++) n += i%2 ? call(read,a) : call(field,b);
            n+=call(other,b);
            if (n!==699) throw 1;
            print(n);
        "#;
        for step in [7, 17, u64::MAX] {
            let call = |op| matches!(op, Op::Call1 { .. });
            let expected = run_mode(src, step, false, false, call);
            assert_eq!(expected.0, "699");
            assert_eq!(run_mode(src, step, true, true, call), expected);
        }
        let bc = ibex_compile::compile_source(src, &Default::default()).unwrap();
        let mut vm = Vm::new(ibex_vm::VmConfig {
            lockdown: false,
            ..Default::default()
        })
        .unwrap();
        crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        vm.run_module(bc).unwrap();
        let m = &vm.modules[0];
        let id = m
            .jit_evictions
            .iter()
            .position(|&n| n == 1)
            .expect("first target was evicted");
        assert!(m.jit_fns[id].is_some(), "lost the recompiled caller");
        assert_eq!(m.jit_despec_pcs[id].len(), 1);
    }

    #[test]
    fn mixed_synthetic_shapes_use_the_whole_cache_and_recheck_the_epoch() {
        let src = r#"
            function value(x) { return x.token === undefined ? 0 : x.token; }
            const values=[{token:1}, [], 'text', {a:1,token:2}];
            let n=0;
            for (let i=0;i<120;i++) n += value(values[i&3]);
            if (n!==90) throw 1;
            let gets=0;
            Object.defineProperty(String.prototype,'token',{get(){ gets++; return 7; }});
            if (value('text')!==7 || gets!==2) throw 2;
            Array.prototype.token=8;
            if (value([])!==8) throw 3;
        "#;
        let bc = ibex_compile::compile_source(src, &Default::default()).unwrap();
        let mut vm = Vm::new(ibex_vm::VmConfig {
            lockdown: false,
            ..Default::default()
        })
        .unwrap();
        crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 8);
        vm.run_module(bc).unwrap();
        let m = &vm.modules[0];
        assert!(m.jit_fns.iter().any(Option::is_some));
        assert!(m.jit_evictions.iter().all(|&n| n == 0));
    }
}
