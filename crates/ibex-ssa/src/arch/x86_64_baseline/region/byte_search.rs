//! @ref LLP 0032.003#2.3 — search records by comparing two byte ranges.
use super::*;
use forward::ObjectSlot;
mod caller;

type Location = (Gpr, i32);
const THIS: Location = (R_FP, FP_OFF_THIS_VAL as i32);

use ibex_bc::spec::{TYPEOF_TAG_NEGATE, TYPEOF_TAG_NUMBER};

pub(crate) fn candidate(code: &[DecodedInst]) -> bool {
    (30..=96).contains(&code.len())
        && code.iter().take(6).any(|d| {
            matches!(
                d.op,
                Op::CallBuiltin {
                    bid: C_BID_IS_FAST_ARRAY,
                    ..
                }
            )
        })
        && code.iter().any(|d| matches!(d.op, Op::IncAndJLessN { .. }))
}

enum Rows {
    Argument(u8),
    Table { field: ObjectSlot, shift: i8 },
}

struct Search {
    rows: Rows,
    source: u8,
    start: u8,
    count: u8,
    bytes: ObjectSlot,
    result: ObjectSlot,
    absent: u64,
}

// A successful break out of a for-of loop can pass through the compiler's
// iterator-close dispatch. Follow only branches proved by the fast-array flag
// or literal completion tags and require the loaded result to reach Ret intact.
fn returns(code: &[DecodedInst], mut pc: usize, done: u8, value: u8) -> Option<()> {
    use Op::*;
    let mut constants = [None; 256];
    let mut flag = Some(done).filter(|r| *r != value);
    for _ in 0..16 {
        let d = &code[code.binary_search_by_key(&pc, |x| x.pc).ok()?];
        pc = match d.op {
            LoadI8 { dst, imm } if dst != value => {
                constants[dst as usize] = Some(imm);
                flag = flag.filter(|r| *r != dst);
                d.pc + d.len
            }
            JStrictEq { a, b, target } if target > pc => {
                if constants[a as usize]? == constants[b as usize]? {
                    target
                } else {
                    d.pc + d.len
                }
            }
            JTrue { cond, target } if target > pc && flag == Some(cond) => target,
            Jmp { target } if target > pc => target,
            Ret(r) if r == value => return Some(()),
            _ => return None,
        };
    }
    None
}

fn unique(registers: &[u8]) -> bool {
    let mut seen = RegSet::EMPTY;
    for &r in registers {
        seen.insert(r);
    }
    seen.len() == registers.len()
}

fn rows_input(
    prefix: &[DecodedInst],
    meta: &FunctionMeta,
    list: u8,
    count: u8,
    slot: impl Fn(Op) -> Option<ObjectSlot>,
) -> Option<Rows> {
    use Op::*;
    // The row list is an argument or a field indexed by a constant
    // displacement from the count. Require all inputs to survive the loops.
    Some(match prefix {
        [copy] => {
            let Mov { dst, src } = copy.op else {
                return None;
            };
            if dst != list || u16::from(src) >= meta.num_params {
                return None;
            }
            Rows::Argument(src)
        }
        [load, field, sub, access, copy] => {
            let GetById { obj, dst, .. } = field.op else {
                return None;
            };
            let AddI8N {
                dst: key,
                src,
                imm: shift,
            } = sub.op
            else {
                return None;
            };
            let GetByVal {
                dst: row,
                obj: array,
                key: k,
            } = access.op
            else {
                return None;
            };
            if load.op != LoadThis(obj)
                || array != dst
                || dst == key
                || src != count
                || k != key
                || copy.op
                    != (Mov {
                        dst: list,
                        src: row,
                    })
            {
                return None;
            }
            Rows::Table {
                field: slot(field.op)?,
                shift,
            }
        }
        _ => return None,
    })
}

fn select(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<Search> {
    use Op::*;
    let slot = |op| {
        let GetById { ic, atom, .. } = op else {
            return None;
        };
        let property = ObjectSlot::own(vm, module, id, ic)?;
        let key = *vm
            .modules
            .get(module as usize)?
            .mod_str_atoms
            .get(atom as usize)?;
        let desc = vm.shapes.lookup(property.shape, key)?;
        (desc.slot == u32::from(property.slot) && desc.attrs & ibex_vm::shape::PROP_ACCESSOR == 0)
            .then_some(property)
    };
    let at = |pc| code.binary_search_by_key(&pc, |d| d.pc).ok();
    let test = code
        .iter()
        .position(|d| matches!(d.op, CallBuiltin { .. }))?;
    let [check, branch, zero, setup @ ..] = code.get(test..)? else {
        return None;
    };
    let CallBuiltin {
        bid: C_BID_IS_FAST_ARRAY,
        dst: fast,
        base: list,
        argc: 1,
    } = check.op
    else {
        return None;
    };
    let LoadZero(i) = zero.op else { return None };
    let (step, setup) = match setup.first()?.op {
        LoadI8 { dst, imm: 1 } => (Some(dst), &setup[1..]),
        _ => (None, setup),
    };
    let [it, method, mark, jump, ..] = setup else {
        return None;
    };
    let LoadUndef(iter) = it.op else { return None };
    let LoadUndef(next) = method.op else {
        return None;
    };
    let LoadTrue(done) = mark.op else { return None };
    let Jmp { target: head } = jump.op else {
        return None;
    };
    if !matches!(branch.op, JFalse{cond,..} if cond==fast)
        || head <= jump.pc
        || !unique(&[fast, list, i, iter, next, done])
        || step.is_some_and(|r| [fast, list, i, iter, next, done].contains(&r))
    {
        return None;
    }

    let h = at(head)?;
    let (length, read, body, after) = if let Some(step) = step {
        let [flag, length, less, exhaust, read, inc, enter, ..] = code.get(h..)? else {
            return None;
        };
        let GetLength { dst: n, .. } = length.op else { return None };
        let Jmp { target: after } = exhaust.op else { return None };
        let Jmp { target: body } = enter.op else { return None };
        if !matches!(flag.op, JFalse {cond, ..} if cond == fast)
            || less.op != (JLessN { a: i, b: n, target: read.pc })
            || inc.op != (AddN { dst: i, a: i, b: step })
            || body <= enter.pc
            || after <= exhaust.pc
        {
            return None;
        }
        (length, read, body, after)
    } else {
        // @ref LLP 0032.003#2.3 — the short for-of step falls through to the row binding.
        let [length, end, read, inc, ..] = code.get(h..)? else { return None };
        let GetLength { dst: n, .. } = length.op else { return None };
        let JLeN { a, b, target: after } = end.op else { return None };
        if a != n || b != i || after <= end.pc || inc.op != (AddI8N { dst: i, src: i, imm: 1 }) {
            return None;
        }
        (length, read, inc.pc + inc.len, after)
    };
    let GetLength { dst: n, obj } = length.op else { return None };
    let GetByVal { dst: element, obj: lst, key } = read.op else { return None };
    if obj != list || lst != list || key != i {
        return None;
    }
    let absent = match code.get(at(after)?..)? {
        [a, b, ..] if matches!(a.op,LoadNull(r) if b.op==Ret(r)) => VAL_ETAG_NULL,
        [a, ..] if a.op == RetUndef => VAL_ETAG_UNDEFINED,
        _ => return None,
    };
    let p = at(body)?;
    let [
        move_row,
        field,
        init,
        bound,
        ty,
        test_len,
        _,
        left,
        add,
        right,
        test_bytes,
        retry,
        bump,
        hit,
        ..,
    ] = code.get(p..)?
    else {
        return None;
    };
    let Mov { dst: item, src } = move_row.op else {
        return None;
    };
    let GetById {
        dst: bytes,
        obj: record,
        ..
    } = field.op
    else {
        return None;
    };
    let LoadZero(index) = init.op else {
        return None;
    };
    let Mov {
        dst: limit,
        src: count,
    } = bound.op
    else {
        return None;
    };
    let GetByVal {
        dst: x,
        obj: b,
        key: k,
    } = left.op
    else {
        return None;
    };
    let Add {
        dst: pos,
        a: start,
        b: j,
    } = add.op
    else {
        return None;
    };
    let GetByVal {
        dst: y,
        obj: source,
        key: q,
    } = right.op
    else {
        return None;
    };
    let Jmp { target: found } = hit.op else {
        return None;
    };
    // A mismatch must take exactly one backward edge. The short form
    // jumps forward to the flag test, then back to the length read.
    let Jmp { target } = retry.op else { return None };
    if step.is_some() {
        if target != head {
            return None;
        }
    } else if target <= retry.pc || code[at(target)?].op != (JTrue { cond: fast, target: head }) {
        return None;
    }
    if src != element
        || record != item
        || b != bytes
        || k != index
        || j != index
        || q != pos
        || found <= hit.pc
        || !matches!(ty.op, JTypeOf {src,tag,..} if src==limit && tag == (TYPEOF_TAG_NUMBER | TYPEOF_TAG_NEGATE))
        || test_len.op
            != (JLessN {
                a: index,
                b: limit,
                target: left.pc,
            })
        || test_bytes.op
            != (JStrictEq {
                a: x,
                b: y,
                target: bump.pc,
            })
        || bump.op
            != (IncAndJLessN {
                ra: index,
                rb: limit,
                target: left.pc,
            })
    {
        return None;
    }
    let result = &code[at(found)?];
    let GetById {
        dst: out,
        obj: receiver,
        ..
    } = result.op
    else {
        return None;
    };
    if receiver != item {
        return None;
    }
    returns(code, result.pc + result.len, done, out)?;

    let rows = rows_input(&code[..test], meta, list, count, slot)?;
    let args = [source, start, count];
    if args.iter().any(|&r| u16::from(r) >= meta.num_params) {
        return None;
    }
    let stable = [fast, list, i, done];
    if [n, element, item, bytes, index, limit, x, pos, y]
        .iter()
        .any(|r| stable.contains(r) || step == Some(*r))
        || !unique(&[item, bytes, index, limit, x, pos])
        || !unique(&[item, bytes, index, limit, x, y])
        || code[..=at(jump.pc)?]
            .iter()
            .chain(&code[h..p])
            .chain(&code[p..p + 14])
            .any(|d| {
                let writes = op_use_def(d.op, 256).1;
                args.iter().any(|&r| writes.contains(r))
            })
    {
        return None;
    }
    Some(Search {
        rows,
        source,
        start,
        count,
        bytes: slot(field.op)?,
        result: slot(result.op)?,
        absent,
    })
}

// Both operands must be exact nonnegative signed integers. A zero
// count takes a different inner path, so leave it to normal dispatch.
pub(super) fn index_at(a: &mut X64Asm<'_>, r: Location, out: Gpr, positive: bool, miss: Label) {
    a.mov_rm64(SCR0, r.0, r.1);
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, miss);
    a.movq_xmm_gpr(F_SCR0, SCR0);
    a.cvttsd2si_r64(out, F_SCR0);
    a.cvtsi2sd_r32(F_SCR1, out);
    a.ucomisd(F_SCR0, F_SCR1);
    a.jcc(Cc::P, miss);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(out, out);
    a.jcc(if positive { Cc::Le } else { Cc::L }, miss);
}

// The unshared view starts in SCR0 as a checked object offset. Neither
// external pointer is live across a helper, guest call or safepoint.
pub(super) fn view(a: &mut X64Asm<'_>, source: bool, miss: Label) {
    a.mov32_rr(SCR2, SCR0);
    let kind = ibex_heap::cell::TypedArrayKind::Uint8;
    numeric::fixed_view(a, kind as u8, miss);
    if source {
        a.lea_sib(SCR0, Gpr::Rcx, Gpr::R9, 1, 0);
    } else {
        a.mov_rr(SCR0, Gpr::R9);
    }
    for off in [4, TA_OFF_BYTE_LEN as i32] {
        a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, off);
        a.cmp_rr(SCR0, SCR3);
        a.jcc(Cc::A, miss);
    }
}

fn rows(a: &mut X64Asm<'_>, search: &Search, this: Location, miss: Label) {
    match search.rows {
        Rows::Table { field, shift } => {
            a.mov_rm64(SCR0, this.0, this.1);
            forward::untag_object(a, miss);
            field.read(a, miss);
            a.mov32_rr(SCR0, SCR0);
            array_header(a, miss);
            a.lea(SCR3, Gpr::R9, i32::from(shift) + 1);
            a.test32_rr(SCR3, SCR3);
            a.jcc(Cc::Le, miss);
            values(a, SCR3, SCR2, miss);
            a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, -4);
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, miss);
        }
        Rows::Argument(r) => {
            a.mov_rm64(SCR0, REGS, offset(r));
            forward::untag_object(a, miss);
        }
    }
    array_header(a, miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, ARR_OFF_PROTO as i32);
    a.mov_rm32(Gpr::Rdi, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.cmp32_rr(SCR3, Gpr::Rdi);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, ARR_OFF_PROPS as i32);
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR3, R_VM, VM_OFF_FAST_ARRAY_VALID_EPOCH as i32);
    a.mov_rm32(Gpr::Rdi, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.cmp32_rr(SCR3, Gpr::Rdi);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR3, SCR2);
    values(a, SCR3, Gpr::R10, miss);
    a.lea_sib(Gpr::Rcx, Gpr::R10, SCR3, 4, 0);
}

// @ref LLP 0032.003#2.3 — the counted path publishes both the increment
// and all search fuel only after the final result has passed its guards.
struct CountHit {
    method: u32,
    atom: u16,
    ic: u8,
    regs: u16,
    counter: ObjectSlot,
}

// Follow only the non-nullish return from a table lookup. The table
// sees the same receiver and arguments, so the byte search below needs
// no extra register frame. On a miss the caller may run arbitrary JS.
fn counted(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<(Search, CountHit)> {
    use Op::*;
    let [first, rest @ ..] = code else {
        return None;
    };
    let LoadThis(this) = first.op else {
        return None;
    };
    let rest = match rest {
        [capture, rest @ ..] if matches!(capture.op,GetUpval {dst,..} if dst>=3 && dst!=this) => {
            rest
        }
        _ => rest,
    };
    let [
        load,
        method,
        x,
        y,
        z,
        call,
        branch,
        read,
        tail @ ..,
    ] = rest
    else {
        return None;
    };
    let GetById {
        obj,
        dst: base,
        atom,
        ic,
    } = method.op
    else {
        return None;
    };
    let Call {
        dst: result,
        base: callee,
        argc: 3,
    } = call.op
    else {
        return None;
    };
    let GetById {
        obj: receiver,
        dst: prev,
        atom: key,
        ic: get,
    } = read.op
    else {
        return None;
    };
    let offset = usize::from(matches!(tail.first()?.op, LoadI8 { .. }));
    let [step, write, ret, ..] = tail.get(offset..)? else {
        return None;
    };
    let PutById {
        obj: target,
        atom: put_key,
        val,
        ic: put,
    } = write.op
    else {
        return None;
    };
    let valid_step = match step.op {
        IncDec { dst, old, delta: 1 } => old == prev && dst == val,
        CallBuiltin { dst, base, bid: C_BID_BIGINT_STEP, argc: 2 } => {
            let increment = prev.checked_add(1)?;
            base == prev && dst == val && increment != this && increment != result
                && tail[0].op == (LoadI8 { dst: increment, imm: 1 })
        }
        _ => false,
    };
    if meta.num_params != 3
        || !ordinary_frame(meta)
        || this < 3
        || load.op != LoadThis(obj)
        || obj != base.checked_add(1)?
        || base < 3
        || base != callee
        || (base..=base.checked_add(4)?).contains(&this)
        || this == result
        || [x, y, z].iter().zip(0..3).any(|(op, src)| {
            op.op
                != (Mov {
                    dst: base + 2 + src,
                    src,
                })
        })
        || !matches!(branch.op, JNullish{cond,..} if cond==result)
        || this != receiver
        || this != target
        || key != put_key
        || [prev, val]
            .iter()
            .any(|r| *r == this || *r == result)
        || !valid_step
        || ret.op != Ret(result)
        || std::env::var_os("IBEX_JIT_NO_COUNTED_SEARCH").is_some()
    {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let pic = m.ics_storage.get(id as usize)?.get(ic as usize)?;
    let IcHint::ProtoJsMethod {
        fn_id,
        recv_shape_id,
        ..
    } = classify_live_pic(
        vm,
        pic,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )?
    else {
        return None;
    };
    let child = v.function_meta(fn_id)?;
    let counter = ObjectSlot::own(vm, module, id, get)?;
    let store = ObjectSlot::own(vm, module, id, put)?;
    let desc = vm
        .shapes
        .lookup(counter.shape, *m.mod_str_atoms.get(key as usize)?)?;
    if counter.shape != recv_shape_id
        || counter.shape != store.shape
        || counter.slot != store.slot
        || desc.slot != u32::from(counter.slot)
        || desc.attrs != ibex_vm::shape::PROP_DEFAULT
        || vm.shapes.is_proto(counter.shape)
        || child.num_params != 3
        || !ordinary_flags(&child)
        || m.funcs.get(fn_id as usize)?.code.is_null()
        || child.code_len > 512
    {
        return None;
    }
    let body = decode_all(v.function_code(&child)?).ok()?;
    if !candidate(&body) {
        return None;
    }
    let search = select(vm, module, fn_id, &child, &body)?;
    if !matches!(search.rows, Rows::Table { .. }) {
        return None;
    }
    Some((
        search,
        CountHit {
            method: fn_id,
            atom,
            ic,
            regs: child.num_regs,
            counter,
        },
    ))
}

impl CountHit {
    fn check(&self, a: &mut X64Asm<'_>, id: u32, this: Location, miss: Label) -> Option<()> {
        a.mov_rm64(Gpr::Rdx, this.0, this.1);
        data_property(a, id, self.atom, self.ic, false, miss)?;
        guard_closure(a, self.method, miss);
        a.mov_rm64(SCR0, this.0, this.1);
        forward::untag_object(a, miss);
        self.counter.guard(a, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN);
        a.jcc(Cc::Ne, miss);
        Some(())
    }

    fn increment(&self, a: &mut X64Asm<'_>, this: Location, miss: Label) {
        for v in [
            ibex_value::SmallValue::NULL,
            ibex_value::SmallValue::UNDEFINED,
        ] {
            a.cmp32_ri(SCR0, v.0 as i32);
            a.jcc(Cc::E, miss);
        }
        let off = OBJ_OFF_SLOTS as i32 + 4 * i32::from(self.counter.slot);
        a.mov_rm32(Gpr::Rdi, this.0, this.1);
        a.mov_rm32_sib(SCR1, R_CAGE, Gpr::Rdi, 1, off);
        a.mov32_rr(SCR3, SCR1);
        a.and32_ri(SCR3, SV_TAG_MASK);
        a.cmp32_ri(SCR3, SV_TAG_SMI as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_ri(SCR1, (ibex_value::SMI_MAX << 3) | SV_TAG_SMI as i32);
        a.jcc(Cc::E, miss);
        a.add_ri32(SCR1, 8);
        a.mov_mr32_sib(R_CAGE, Gpr::Rdi, 1, off, SCR1);
    }
}

pub(in super::super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if !ordinary_flags(meta) {
        return None;
    }
    let make = || {
        Some(Baseline::new(
            vm,
            module,
            vm.modules.get(module as usize)?.view(),
        ))
    };
    let direct = caller::candidate(meta, code);
    let (mut b, search, wrapper, caller) = if direct || caller::forwarder(meta, code) {
        let mut b = make()?;
        let (s, w, c) = caller::trace(&mut b, id, code, direct)?;
        (b, s, Some(w), Some(c))
    } else {
        let (s, w) = if candidate(code) {
            (select(vm, module, id, meta, code)?, None)
        } else {
            let (s, w) = counted(vm, module, id, meta, code)?;
            (s, Some(w))
        };
        let mut b = make()?;
        b.prologue(false, false);
        (b, s, w, None)
    };
    if std::env::var_os("IBEX_JIT_NO_BYTE_SEARCH").is_some() {
        return None;
    }
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let fuel = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_FUEL);
    b.exits += 2;
    let mut a = X64Asm::new(&mut b.buf);
    let mut ticks = 0;
    let mut this = THIS;
    if let Some(ref w) = wrapper {
        let mut f = id;
        if let Some(ref c) = caller {
            ticks += c.calls;
            f = c.lookup;
            this = c.receiver;
        } else {
            guard_call_stack(&mut a, miss, i32::from(w.regs));
        }
        w.check(&mut a, f, this, miss)?;
        ticks += 1;
    }
    let input = |r: u8| match &caller {
        Some(c) => c.args[r as usize],
        None => (REGS, offset(r)),
    };
    index_at(&mut a, input(search.count), Gpr::R9, true, miss);
    index_at(&mut a, input(search.start), Gpr::Rcx, false, miss);
    let source = input(search.source);
    a.mov_rm64(SCR0, source.0, source.1);
    forward::untag_object(&mut a, miss);
    view(&mut a, true, miss);
    a.lea_sib(Gpr::R8, SCR1, Gpr::Rcx, 1, 0);
    rows(&mut a, &search, this, miss);
    // R8 points at the source, R9 is the byte count, R10..RCX delimit
    // the record slots. All earlier reads can be repeated on any miss.
    let outer = a.buf.new_label();
    let inner = a.buf.new_label();
    let retry = a.buf.new_label();
    let absent = a.buf.new_label();
    a.mov_rm32(SCR2, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    if ticks != 0 {
        a.cmp32_ri(SCR2, ticks);
        a.jcc(Cc::Be, fuel);
        a.sub_ri32(SCR2, ticks);
    }
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR2);
    a.buf.bind(outer);
    a.cmp_rr(Gpr::R10, Gpr::Rcx);
    a.jcc(Cc::Ae, absent);
    a.mov_rm32(SCR0, Gpr::R10, 0);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    search.bytes.read(&mut a, miss);
    view(&mut a, false, miss);
    a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT);
    a.cmp32_rr(SCR2, Gpr::R9);
    a.jcc(Cc::Be, fuel);
    a.xor32_rr(Gpr::Rdi, Gpr::Rdi);
    a.buf.bind(inner);
    a.movzx_rm8_sib(SCR0, SCR1, Gpr::Rdi, 1, 0);
    a.movzx_rm8_sib(SCR3, Gpr::R8, Gpr::Rdi, 1, 0);
    a.cmp32_rr(SCR0, SCR3);
    a.jcc(Cc::Ne, retry);
    a.add_ri32(Gpr::Rdi, 1);
    a.cmp32_rr(Gpr::Rdi, Gpr::R9);
    a.jcc(Cc::B, inner);
    // A match takes count - 1 inner backedges. Check the return slot
    // before publishing any debits. UnpackSv cannot collect or fail.
    a.sub_ri32(Gpr::Rdi, 1);
    a.sub32_rr(SCR2, Gpr::Rdi);
    a.mov_rm32(SCR0, Gpr::R10, 0);
    search.result.guard(&mut a, miss);
    a.mov_rm32_sib(
        SCR0,
        R_CAGE,
        SCR0,
        1,
        OBJ_OFF_SLOTS as i32 + 4 * i32::from(search.result.slot),
    );
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
    if let Some(ref w) = wrapper {
        w.increment(&mut a, this, miss);
        if caller.is_some() {
            caller::commit(&mut a);
        }
    }
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR2);
    call_vm_stub(&mut a, JitStubId::UnpackSv, SCR1);
    a.jmp(b.done);
    // A mismatch after i equal bytes takes i inner backedges and
    // one outer backedge. Keep these provisional until a final return.
    a.buf.bind(retry);
    a.add_ri32(Gpr::Rdi, 1);
    a.sub32_rr(SCR2, Gpr::Rdi);
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR2);
    a.add_ri32(Gpr::R10, 4);
    a.jmp(outer);
    a.buf.bind(absent);
    if wrapper.is_some() {
        a.jmp(miss);
    } else {
        a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR2);
        a.mov_ri64(SCR0, search.absent);
    }
    b.finish(id)
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::run_mode;
    use super::*;

    fn compare(source: &str) {
        // An unrelated driver loop can also compile an IncAndJLessN.
        check(source, |op| matches!(op, Op::CallBuiltin { bid: C_BID_IS_FAST_ARRAY, .. }));
    }

    fn check(source: &str, compiled: fn(Op) -> bool) {
        for step in [1, 5, 11, u64::MAX] {
            let run = |jit, stress| run_mode(source, step, jit, stress, compiled);
            let expected = run(false, false);
            assert_eq!(expected, run(true, false));
            assert_eq!(expected, run(true, true));
        }
    }

    #[test]
    fn search_debits_partial_matches_and_rechecks_values() {
        let warm = r#"
            function lookup(rows, input, start, count) {
                search: for (const row of rows) {
                    const prefix = row.prefix;
                    for (let i=0; i<count; i++) {
                        if (prefix[i] !== input[start+i]) continue search;
                    }
                    return row.name;
                }
            }
            const data=new Uint8Array([9,3,7,5,8]);
            const a=new Uint8Array([3,7,6]);
            const b=new Uint8Array([8,3,7,5]).subarray(1);
            const entries=[{prefix:a,name:"first"},{prefix:b,name:"last"}];
            for (let k=0;k<8;k++) print(lookup(entries,data,k%2,3));
        "#;
        for tail in [
            r#"print(lookup([],data,1,3));
               print(lookup([entries[0],entries[0],entries[1]],data,1,3));"#,
            r#"a[2]=5; print(lookup(entries,data,1,3));
               entries[0].name=-0; print(1 / lookup(entries,data,1,3));
               entries[0].name=123n; print(lookup(entries,data,1,3));"#,
            r#"print(lookup(entries,data,1,0),lookup(entries,data,1.5,3));
               print(lookup(entries,data,4,3),lookup(entries,[0,3,7,5],1,3));"#,
            r#"let reads=0;
               Object.defineProperty(entries[1],"prefix",{get(){ reads++; return b; }});
               Object.defineProperty(entries[1],"name",{get(){ reads++; throw 42; }});
               try {lookup(entries,data,1,3)} catch(e) {print(e,reads)}"#,
            r#"entries[Symbol.iterator]=function*(){ yield {prefix:b,name:"custom"}; };
               print(lookup(entries,data,1,3));"#,
        ] {
            compare(&format!("{warm}{tail}"));
        }
    }

    #[test]
    fn indexed_lists_keep_subarray_bounds_and_inherited_entries() {
        compare(
            r#"
            class Table {
                constructor(rows) { this.index = rows; }
                get(data, begin, size) {
                    const rows=this.index[size-1];
                    outer: for (const row of rows) {
                        const tag=row.tag;
                        for (let j=0;j<size;j++) {
                            if (tag[j] !== data[begin+j]) continue outer;
                        }
                        return row.id;
                    }
                    return null;
                }
            }
            const data=new Uint8Array([5,4,3,2,1]).subarray(1,4);
            const a={tag:new Uint8Array([4,3,2]),id:7};
            const b={tag:new Uint8Array([4,3,8]),id:9};
            const rows=[b,a];
            const index=[rows,rows,rows];
            const table=new Table(index);
            for (let k=0;k<8;k++) print(table.get(data,k%2,3));
            print(table.get(data,0,1),table.get(data,0,2));
            delete index[2];
            const proto=Object.create(Array.prototype);
            Object.defineProperty(proto,"2",{get(){print("inherited"); return [a];}});
            Object.setPrototypeOf(index,proto);
            print(table.get(data,0,3));
        "#,
        );
    }

    const TABLE: &str = r#"
            class Table {
                constructor(rows) {
                    this.index = [rows,rows,rows];
                    this.hits = 0; this.limit = 5;
                }
                small(n) { return n>0 && n<=this.limit; }
                find(data, begin, size) {
                    const rows=this.index[size-1];
                    outer: for (const row of rows) {
                        const tag=row.tag;
                        for (let j=0;j<size;j++) {
                            if (tag[j] !== data[begin+j]) continue outer;
                        }
                        return row.id;
                    }
                    return null;
                }
                read(data, begin, size) {
                    const value = this.find(data,begin,size);
                    if (value != null) {
                        this.hits++;
                        return value;
                    }
                    print("miss");
                    return "miss";
                }
            }
            const data=new Uint8Array([5,4,3,2,1]).subarray(1,4);
            const a={tag:new Uint8Array([4,3,2]),id:"a"};
            const b={tag:new Uint8Array([4,3,8]),id:"b"};
            const rows=[b,a];
            const t=new Table(rows);
        "#;

    #[test]
    fn counted_search_commits_only_for_a_non_nullish_hit() {
        let warm = r#"
            for (let k=0;k<8;k++) print(t.read(data,0,3));
            print(t.hits);
        "#;
        for tail in [
            r#"a.id=null; print(t.read(data,0,3),t.hits);
               a.id=false; t.hits=268435455; print(t.read(data,0,3), t.hits);"#,
            r#"Object.defineProperty(t,"hits",{get(){ print("hits");return 4; },
               set(value){print("set",value);}}); print(t.read(data,0,3));"#,
            r#"Object.freeze(t);
               try {t.read(data,0,3)} catch(e) {print(t.hits)}"#,
            r#"Table.prototype.find=function(){++this.hits;return 12;};
               print(t.read(data,0,3), t.hits);"#,
        ] {
            check(&format!("{TABLE}{warm}{tail}"), |op| {
                matches!(op, Op::JNullish { .. })
            });
        }
    }

    const READER: &str = r#"
            let mode="use";
            class Stack {
                constructor(){this.items=[{kind:"use"}]; this.last=0;}
                get length(){return this.last+1;}
                top(){return this.items[this.last];}
            }
            let missing="missing";
            class Reader {
                constructor(table,data) {
                    this.table=table; this.data=data; this.limit=8;
                    this.modes=new Stack(); this.pos=0;
                }
                enabled() {
                    if(this.modes.length>0){
                        let item=this.modes.top();
                        return item.kind===mode;
                    }
                    return false;
                }
                parse(n,skip) {
                    if(n>this.limit) throw "limit";
                    if(this.data.byteLength<this.pos+skip+n) throw missing;
                    const start=this.pos+skip;
                    let result;
                    if(this.enabled() && this.table?.small(n)){
                        result=this.table.read(this.data,start,n);
                    } else {
                        result=other(this.data,start,n);
                    }
                    this.pos+=skip+n;
                    return result;
                }
            }
            const r=new Reader(t,data);
            for(let i=0;i<9;i++) {r.pos=0;print(r.parse(3,0));}
            print(r.pos,t.hits);
            r.pos=0;
        "#;

    const DECODE: &str = r#"
            let limit=5;
            function decode(input,pos,len) {
                let i=pos;
                const end=i+len;
                const out=[];
                while(i<end) {
                    const x=input[i++];
                    out.push(x);
                }
                return String.fromCharCode(...out);
            }
            function large(bytes, start, n) {print("large");return "long";}
            function other(bytes, start, n) {
                if(n>limit)return large(bytes,start,n);
                return decode(bytes,start,n);
            }
            print(other(data,0,3));
        "#;
    #[test]
    fn search_caller_collects_or_replays_the_fallback_once() {
        caller::COLLECTED.set(false);
        let warm = DECODE;
        // Keep the wrapper and both callbacks in mutable closure cells.
        for tail in [
            r#"limit=1;print(r.parse(2,0),r.pos);"#,
            r#"other=function(){r.pos=3;return "changed";};print(r.parse(2,0),r.pos);"#,
            r#"limit={valueOf(){print("limit");r.pos=4;return 3;}};print(r.parse(2,0),r.pos);"#,
            r#"decode=function(bytes,start,n){r.pos=5;print("changed");return bytes[start];};
               print(r.parse(2,1),r.pos);"#,
            r#"String.fromCharCode=function(){print("from");r.pos=7;return "other";};
               print(r.parse(3,0),r.pos);"#,
            r#"Object.freeze(r);try {r.parse(3,0)} catch(e){print(r.pos)}"#,
        ] {
            let code = format!(
                r#"function run(){{{TABLE}{warm}{READER}
                mode="off";
                for(let i=0;i<5;i++){{r.pos=0;print(r.parse(2,1),r.pos,t.hits);}}
                r.pos=0;
                {tail}
                other=null;decode=null;large=null;limit=0;
            }} run();"#
            );
            check(&code, |op| matches!(op, Op::Call { argc: 3, .. }));
        }
        if collector_enabled() {
            assert!(caller::COLLECTED.get(), "missing alternate collector");
        }
    }

    fn collector_enabled() -> bool {
        [
            "SEARCH_CALLER",
            "SEARCH_COLLECT",
            "COUNTED_SEARCH",
            "CODE_UNITS",
            "BYTE_SEARCH",
        ]
        .iter()
        .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
    }

    #[test]
    fn forwarded_search_rechecks_the_route_method_and_both_results() {
        use super::super::super::tests::run_probing;
        let reader = READER
            .replace(
                "enabled() {",
                r#"
            route(n,skip) {
                if(this.raw && !this.enabled()) return "raw";
                return this.parse(n,skip);
            }
            enabled() {"#,
            )
            .replace("this.limit=8;", "this.limit=8;this.raw=false;");
        for tail in [
            r#"r.raw=true; print(r.route(1,1),r.pos);"#,
            r#"Reader.prototype.parse=function(){ ++this.pos; return "changed"; };
                print(r.route(2,1),r.pos);"#,
            r#"Object.defineProperty(r,"raw",{get(){ print("flag"); throw 3; }});
                try{r.route(3,0)} catch(e){print(e,r.pos,t.hits)}"#,
            r#"other=function(){r.pos=7;return "changed";};print(r.route(2,1),r.pos);"#,
            r#"mode="use";a.id=null; print(r.route(3,0),r.pos,t.hits);"#,
            r#"mode="use";Object.freeze(r);try{r.route(3,0)}catch(e){print(r.pos,t.hits)}"#,
        ] {
            let code = format!(
                r#"function run(){{{TABLE}{DECODE}{reader}
                for(let i=0;i<8;i++){{r.pos=0;print(r.route(3,0),r.pos,t.hits);}}
                mode="off";
                for(let i=0;i<5;i++){{r.pos=0;print(r.route(2,1),r.pos,t.hits);}}
                r.pos=0;
                {tail}
                other=null;decode=null;large=null;limit=0;
            }} run();"#
            );
            for step in [2, 9, 17, u64::MAX] {
                let run = |jit, stress| run_probing(&code, step, jit, stress, None);
                let expected = run(false, false);
                assert_eq!(expected, run(true, false));
                assert_eq!(expected, run(true, true));
            }
        }
        if collector_enabled() && std::env::var_os("IBEX_JIT_NO_SEARCH_FORWARD").is_none() {
            let decode = DECODE.replace("let limit=5;", "");
            check_forwarded_calls(&reader, &decode, "other=null;decode=null;large=null;limit=0;");
            // Copy both callees and both bounds directly into their closures.
            let direct = decode.replace(
                "out.push(x);",
                "out.push(x); if(out.length>=batch) throw 'chunk';",
            );
            check_forwarded_calls(&reader, &direct, "");
            // Same code and different live capture values. Check the decoded
            // string and cursor on both sides of each limit, including a throw.
            let direct = direct.replace("print(other(data,0,3));", "");
            let head = reader.split_once("for(let i=0;i<9;i++)").unwrap().0;
            let source = format!(
                r#"function run(limit,batch){{{TABLE}{direct}{head}
                    mode="off";
                    for(let i=0;i<12;i++){{
                        r.pos=0;
                        try {{print(r.route(2,1),r.pos);}} catch(e){{print(e,r.pos);}}
                    }}
                }} run(5,16);run(1,16);run(5,2);"#
            );
            for step in [9, u64::MAX] {
                let expected = run_probing(&source, step, false, false, None);
                for stress in [false, true] {
                    assert_eq!(expected, run_probing(&source, step, true, stress, None));
                }
            }
        }
    }

    fn check_forwarded_calls(reader: &str, decode: &str, writes: &str) {
        use crate::{CompileConfig, driver_jit::install_runtime_jit};
        use ibex_compile::{CompileOptions, compile_source};
        use ibex_vm::{Vm, VmConfig};

        // Make route hot before parse. Neither the hit nor the collector
        // may take parse through its compilation threshold by replaying.
        let reader = reader.split_once("for(let i=0;i<9;i++)").unwrap().0;
        let code = format!(
            r#"function run(limit,batch){{{TABLE}{decode}{reader}
                mode="off";r.raw=true;
                for(let i=0;i<8;i++)r.route(3,0);
                mode="use";r.raw=false;
                for(let i=0;i<40;i++){{r.pos=0;r.route(3,0);}}
                mode="off";
                for(let i=0;i<40;i++){{r.pos=0;r.route(2,1);}}
                {writes}
            }} run(5,16);"#
        );
        let bc = compile_source(&code, &CompileOptions::default()).unwrap();
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..VmConfig::default()
        })
        .unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        install_runtime_jit(&mut vm, CompileConfig::default(), 16);
        vm.run_module(bc).unwrap();
        let m = &vm.modules[0];
        let view = m.view();
        let parse = m
            .func_metas
            .iter()
            .position(|meta| {
                caller::candidate(
                    meta,
                    &decode_all(view.function_code(meta).unwrap()).unwrap(),
                )
            })
            .unwrap();
        assert!(
            (1..16).contains(&m.jit_hotness[parse]),
            "parse fell back to dispatch"
        );
    }

    #[test]
    fn search_caller_resumes_after_predicate_and_updates_two_receivers() {
        let warm = r#"function other(data,start,n) {return "fallback"+data[start];}"#;
        for tail in [
            r#"r.modes.last=NaN; print(r.parse(3,0),r.pos,t.hits);"#,
            r#"mode="off"; other=function(bytes,start,n){
                   print(bytes===data,start,n); r.pos=5; return bytes[start];
               };
               r.pos=1; print(r.parse(1,1),r.pos,t.hits);"#,
            r#"mode="off"; print(r.parse(2,1),r.pos,t.hits);
               mode="use"; r.pos=0; a.id=null; print(r.parse(3,0),r.pos,t.hits);"#,
            r#"Object.defineProperty(Stack.prototype,"length",{get(){ print("length");return 0;}});
               print(r.parse(3,0),r.pos,t.hits);"#,
            r#"Object.defineProperty(Stack.prototype,"top",{get(){
                   print("method get"); return function(){return {kind:"use"};};
               }});
               print(r.parse(3,0),r.pos,t.hits);"#,
            r#"Object.setPrototypeOf(t,{small(){print("alternate");return false;}});
               print(r.parse(3,0),r.pos,t.hits);"#,
            r#"Stack.prototype.top=function(){print("changed");return {kind:"off"};};
               print(r.parse(3,0),r.pos,t.hits);"#,
            r#"Object.defineProperty(r,"pos",{get(){print("get");return 0;},
               set(x){print("set",x,t.hits);}}); print(r.parse(3,0),t.hits);"#,
            r#"Object.freeze(r); try {r.parse(3,0)} catch(e) {print(t.hits)}"#,
        ] {
            check(&format!("{TABLE}{warm}{READER}{tail}"), |op| {
                matches!(op, Op::Call { argc: 3, .. })
            });
        }
    }
}
