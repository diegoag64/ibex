//! @ref LLP 0032.003#2.3 — follow forward branches on the selected record.
use super::*;

pub(super) fn emit(
    a: &mut X64Asm<'_>,
    reader: &Reader<'_>,
    id: u32,
    code: &[DecodedInst],
    result: u8,
    done: Label,
    backedge: Option<(usize, Label)>,
) -> Option<()> {
    use Op::*;
    let first = code.first()?;
    let selected = matches!(
        (first.op, code.get(1).map(|d| d.op)),
        (GetById { obj, dst, .. }, Some(JStrictNeq { a, .. } | JStrictEq { a, .. }))
            if obj == result && dst == a
    );
    if !selected || std::env::var_os("IBEX_JIT_NO_JOIN_BRANCHES").is_some() {
        a.mov_ri32(SCR0, first.pc as i32);
        a.jmp(done);
        return Some(());
    }

    // Only earlier instructions mark a label live. Keep the final instruction
    // in dispatch so every native path has a valid bytecode boundary to exit to.
    const MAX_OPS: usize = 64;
    let n = (code.len() - 1).min(MAX_OPS);
    let labels: Vec<_> = (0..=n).map(|_| a.buf.new_label()).collect();
    let mut live = [false; MAX_OPS + 1];
    live[0] = true;
    for (i, d) in code[..n].iter().enumerate() {
        a.buf.bind(labels[i]);
        if !live[i] {
            continue;
        }
        let miss = resume_at(a, done, d.pc);
        if let Some(cnt) = Counter::select(reader, id, &code[..=n], i) {
            cnt.emit(a, miss, labels[cnt.target]);
            live[cnt.target] = true;
            live[cnt.next] = true;
            a.jmp(labels[cnt.next]);
            continue;
        }
        let dst = match d.op {
            Jmp { target } | Jmp32 { target }
                if backedge.is_some_and(|(pc, _)| target == pc && target < d.pc) =>
            {
                // @ref LLP 0032.003#2.3 — on refill, dispatch still owns
                // the jump. A reader miss after the debit resumes at the call.
                charge_backedge(a, miss);
                a.jmp(backedge?.1);
                continue;
            }
            GetById { obj, dst, ic, .. } => {
                let Some(slot) = forward::ObjectSlot::own(reader.vm, reader.module, id, ic) else {
                    a.jmp(miss);
                    continue;
                };
                a.mov_rm64(SCR0, REGS, offset(obj));
                slot.read_value(a, miss);
                Some(dst)
            }
            JStrictNeq { a: x, b: y, target } | JStrictEq { a: x, b: y, target }
                if target > d.pc =>
            {
                let Ok(j) = code[..=n].binary_search_by_key(&target, |x| x.pc) else {
                    a.jmp(miss);
                    continue;
                };
                a.mov_rm64(SCR0, REGS, offset(x));
                a.mov_rm64(SCR1, REGS, offset(y));
                let ne = matches!(d.op, JStrictNeq { .. });
                let (yes, no) = if ne {
                    (labels[i + 1], labels[j])
                } else {
                    (labels[j], labels[i + 1])
                };
                compare_strings(a, yes, no);
                call_vm_stub(a, JitStubId::StrictEq, Gpr::Rdi);
                a.test32_rr(SCR0, SCR0);
                a.jcc(if ne { Cc::E } else { Cc::Ne }, labels[j]);
                live[j] = true;
                None
            }
            CallProp1 {
                obj, dst, a0, ic, ..
            } => {
                let Some((slot, child, regs)) = identity(reader, id, ic) else {
                    a.jmp(miss);
                    continue;
                };
                guard_call_stack(a, miss, i32::from(regs));
                a.mov_rm64(SCR0, REGS, offset(obj));
                forward::untag_object(a, miss);
                slot.read(a, miss);
                guard_closure(a, child, miss);
                a.mov_rm64(SCR0, REGS, offset(a0));
                a.mov_ri64(SCR1, VAL_PTAG_MASK);
                a.and_rr(SCR1, SCR0);
                a.mov_ri64(SCR2, VAL_PTAG_STRING);
                a.cmp_rr(SCR1, SCR2);
                a.jcc(Cc::Ne, miss);
                charge_backedge(a, miss);
                a.mov_rm64(SCR0, REGS, offset(a0));
                Some(dst)
            }
            PutByVal { obj, key, val } => {
                a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                a.mov_rm64(Gpr::Rcx, REGS, offset(key));
                a.mov_rm64(Gpr::R8, REGS, offset(val));
                map_scan::helper(a, JitHelperId::CompactPutByVal, miss);
                None
            }
            PutById { .. } | LoadStr { .. } => {
                key_scan::emit(
                    a,
                    (code, i, &labels),
                    reader.vm,
                    (reader.module, id, None, None),
                    miss,
                    None,
                    (miss, miss),
                )?;
                None
            }
            op => {
                let Some(dst) = move_or_literal(a, op) else {
                    a.jmp(miss);
                    continue;
                };
                Some(dst)
            }
        };
        if let Some(dst) = dst {
            a.mov_mr64(REGS, offset(dst), SCR0);
        }
        live[i + 1] = true;
    }
    a.buf.bind(labels[n]);
    a.mov_ri32(SCR0, code[n].pc as i32);
    a.jmp(done);
    Some(())
}

// A common discriminator is a string constant. Equal pointers and unequal
// lengths are decisive. Distinct strings of the same length need StrictEq.
fn compare_strings(a: &mut X64Asm<'_>, yes: Label, no: Label) {
    let slow = a.buf.new_label();
    a.mov_ri64(SCR2, VAL_PTAG_MASK);
    a.mov_ri64(SCR3, VAL_PTAG_STRING);
    a.and_rr(SCR2, SCR0);
    a.cmp_rr(SCR2, SCR3);
    a.jcc(Cc::Ne, slow);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::E, yes);
    a.mov_ri64(SCR2, VAL_PTAG_MASK);
    a.and_rr(SCR2, SCR1);
    a.cmp_rr(SCR2, SCR3);
    a.jcc(Cc::Ne, no);
    a.mov32_rr(SCR2, SCR0);
    a.mov32_rr(SCR3, SCR1);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, 4);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR3, 1, 4);
    a.cmp32_rr(SCR2, SCR3);
    a.jcc(Cc::Ne, no);
    a.buf.bind(slow);
}

// The call target is a hint from a live receiver. Only a function id and
// slot enter the emitted code. A replaced method must leave before the call.
fn identity(reader: &Reader<'_>, id: u32, ic: u8) -> Option<(forward::ObjectSlot, u32, u16)> {
    use ibex_bc::spec::TYPEOF_TAG_STRING;
    let vm = reader.vm;
    let slot = forward::ObjectSlot::own(vm, reader.module, id, ic)?;
    let frames = &vm.roots.frames;
    let offset = vm.state.fp.addr().checked_sub(frames.as_ptr().addr())?;
    let fp = frames
        .get(..=offset / size_of::<ibex_vm::abi::CallFrame>())?
        .iter()
        .rev()
        .take(8)
        .find(|f| f.fn_id == id && f.mod_id == reader.module)?;
    let val = slot.sample(vm, fp.this_val)?;
    let child = forward::closure(vm, reader.module, val)?.header.extra;
    let (regs, body) = verified_leaf(vm, reader.module, child)?;
    let meta = vm
        .modules
        .get(reader.module as usize)?
        .view()
        .function_meta(child)?;
    if meta.num_params != 1 || !ordinary_frame(&meta) {
        return None;
    }
    // A type test may return its argument immediately. Ignore captures
    // used only in the branch that would throw or convert a different type.
    let mut it = body.iter();
    let mut first = it.next()?;
    if matches!(
        first.op,
        Op::GetUpvals { dst: 1.., .. } | Op::GetUpval { dst: 1.., .. }
    ) {
        first = it.next()?;
    }
    let Op::JTypeOf {
        src: 0,
        tag: TYPEOF_TAG_STRING,
        target,
    } = first.op
    else {
        return None;
    };
    if !body.iter().any(|d| d.pc == target && d.op == Op::Ret(0)) {
        return None;
    }
    Some((slot, child, regs))
}

// A field increment followed by a limit test. Both values are small
// integers. Guard the whole group before storing, then publish the
// intermediate registers in bytecode order even on the taken path.
struct Counter {
    obj: u8,
    field: forward::ObjectSlot,
    limit: u16,
    before: u8,
    one: Option<u8>,
    next: usize,
    sum: u8,
    after: u8,
    bound: u8,
    target: usize,
}

impl Counter {
    fn select(reader: &Reader<'_>, id: u32, code: &[DecodedInst], i: usize) -> Option<Self> {
        use Op::*;
        let read = code.get(i)?;
        let GetById {
            obj,
            dst: before,
            atom,
            ic,
        } = read.op
        else {
            return None;
        };
        // @ref LLP 0030.003#2 — a fused increment consumes one
        // instruction and leaves the would-be unit register untouched.
        let (one, sum, next) = match code.get(i + 1)?.op {
            IncDec { dst, old, delta: 1 } if old == before => (None, dst, i + 6),
            LoadI8 { dst: one, imm: 1 } if one == before.checked_add(1)? => {
                let CallBuiltin { dst, base, argc: 2, bid: C_BID_BIGINT_STEP } =
                    code.get(i + 2)?.op else { return None };
                if base != before || one == obj {
                    return None;
                }
                (Some(one), dst, i + 7)
            }
            _ => return None,
        };
        let [write, check, len, cond] = code.get(next - 4..next)? else {
            return None;
        };
        let PutById {
            obj: o,
            val,
            atom: key,
            ..
        } = write.op
        else {
            return None;
        };
        let GetById {
            obj: obj2,
            dst: after,
            atom: key2,
            ..
        } = check.op
        else {
            return None;
        };
        let GetById {
            obj: obj3,
            dst: bound,
            atom: key3,
            ic: ic3,
        } = len.op
        else {
            return None;
        };
        let JStrictNeq { a, b, target } = cond.op else {
            return None;
        };
        if [before, sum, after].contains(&obj)
            || val != sum
            || o != obj
            || key != atom
            || obj2 != obj
            || key2 != atom
            || obj3 != obj
            || atom == key3
            || after == bound
            || after != a
            || bound != b
            || target <= cond.pc
        {
            return None;
        }
        let field = forward::ObjectSlot::own(reader.vm, reader.module, id, ic)?;
        let limit = forward::ObjectSlot::own(reader.vm, reader.module, id, ic3)?;
        let shape = field.shape;
        let shapes = &reader.vm.shapes;
        if shape != limit.shape
            || shapes.is_proto(shape)
            || shapes.is_frozen(shape)
            || shapes.is_immutable_proto(shape)
            || field.slot == limit.slot
        {
            return None;
        }
        let name = *reader
            .vm
            .modules
            .get(reader.module as usize)?
            .mod_str_atoms
            .get(atom as usize)?;
        let prop = shapes.lookup(shape, name)?;
        if prop.attrs != ibex_vm::shape::PROP_DEFAULT || prop.slot != u32::from(field.slot) {
            return None;
        }
        let target = code.binary_search_by_key(&target, |x| x.pc).ok()?;
        Some(Self {
            obj,
            field,
            limit: limit.slot,
            before,
            one,
            next,
            sum,
            after,
            bound,
            target,
        })
    }

    fn emit(&self, a: &mut X64Asm<'_>, miss: Label, taken: Label) {
        let slot = |i: u16| OBJ_OFF_SLOTS as i32 + i32::from(i) * 4;
        a.mov_rm64(SCR0, REGS, offset(self.obj));
        forward::untag_object(a, miss);
        forward::ObjectSlot {
            shape: self.field.shape,
            slot: self.field.slot.max(self.limit),
        }
        .guard(a, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, slot(self.field.slot));
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, slot(self.limit));
        for src in [SCR1, SCR2] {
            a.mov32_rr(SCR3, src);
            a.and32_ri(SCR3, SV_TAG_MASK);
            a.cmp32_ri(SCR3, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, miss);
        }
        a.cmp32_ri(SCR1, (ibex_value::SMI_MAX << 3) | SV_TAG_SMI as i32);
        a.jcc(Cc::E, miss);
        a.lea(SCR3, SCR1, 8);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, slot(self.field.slot), SCR3);
        let save = |a: &mut X64Asm<'_>, reg: u8, source: Gpr| {
            a.sar32_imm(source, 3);
            a.cvtsi2sd_r32(F_SCR0, source);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.mov_mr64(REGS, offset(reg), SCR0);
        };
        save(a, self.before, SCR1);
        if let Some(one) = self.one {
            a.mov_ri64(SCR0, 1.0f64.to_bits());
            a.mov_mr64(REGS, offset(one), SCR0);
        }
        save(a, self.sum, SCR3);
        a.mov_mr64(REGS, offset(self.after), SCR0);
        save(a, self.bound, SCR2);
        a.cmp32_rr(SCR3, SCR2);
        a.jcc(Cc::Ne, taken);
    }
}
