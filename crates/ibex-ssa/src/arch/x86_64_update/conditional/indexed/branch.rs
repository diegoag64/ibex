//! @ref LLP 0032.003#2.1 — keep a small integer field packed when its
//! bit test selects a global index and both arms return the same method.
//! Recheck the selected element and its nested update before any store.
use super::*;
use crate::arch::x86_64::OFF_OUT_RET;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Call {
    shape: u32,
    id: u32,
    slot: u16,
    overflow: bool,
    epoch: u32,
}

impl Call {
    fn from_hint(feedback: &FeedbackSnapshot, ic: u8) -> Option<Self> {
        let IcHint::ProtoJsMethod {
            recv_shape_id: shape,
            fn_id: id,
            proto_mutation_epoch: epoch,
            holder_slot: slot,
            holder_is_overflow: overflow,
            proto_hops: 1,
        } = *feedback.ic_hints.get(&ic)?
        else {
            return None;
        };
        Some(Self {
            shape,
            id,
            epoch,
            slot,
            overflow,
        })
    }

    fn method(self, module: u32) -> Method {
        Method(self.id, module, self.slot, self.overflow)
    }
}

fn own(feedback: &FeedbackSnapshot, ic: u8, shape: u32) -> Option<u16> {
    match *feedback.ic_hints.get(&ic)? {
        IcHint::MonoOwnInline { shape_id, slot } if shape_id == shape && slot < u16::MAX => {
            Some(slot)
        }
        _ => None,
    }
}

// The arms may differ only in the xor literal and index slot. All writes
// and the method lookup must be on the same objects in the same order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Split {
    shape: u32,
    counter: Option<(u16, i32)>,
    field: u16,
    mask: u32,
    shift: u8,
    base: u16,
    method: Call,
    global: u32,
    capacity: u16,
}

#[derive(Clone, Copy, Debug)]
struct Choice {
    xor: i32,
    index: u16,
    overflow: bool,
}

#[derive(Clone, Copy)]
enum Sym {
    Unknown,
    This,
    Field(u16),
    Step(u16, i32),
    Const(i32),
    Mask(u16, u32),
    Shift(u16, u8, i32),
    Stop,
    Test,
    Method(u16, Call),
    Global(u32, u16, bool),
    Result,
}

// Trace one value of the mask test. Counter equality always takes the
// nonzero edge here. At runtime a zero result resumes the original entry.
fn path(
    body: &[DecodedInst],
    feedback: &FeedbackSnapshot,
    zero: bool,
    disabled: &[u32],
) -> Option<(Split, Choice)> {
    use Sym::*;
    let mut regs = [Unknown; 256];
    let mut pos = 0;
    let mut shape = None;
    let mut counter = None;
    let mut step = None;
    let mut numeric = None;
    let mut capacity = 0;
    let mut read_method = false;
    let mut read_global = false;
    let mut predicate = None;
    let mut update = None;
    let mut action = None;
    for _ in 0..48 {
        let i = body.get(pos)?;
        // @ref LLP 0032.000#2.3 — do not cover a failed speculation.
        // An unrelated PC on the zero-counter path remains out of line.
        if disabled.contains(&(i.pc as u32)) {
            return None;
        }
        pos += 1;
        let r = |n: u8| regs[n as usize];
        if action.is_some() && !matches!(i.op, Op::Ret(_)) {
            return None;
        }
        let (dst, val) = match i.op {
            Op::LoadThis(dst) => (dst, This),
            Op::Mov { dst, src } => (dst, r(src)),
            Op::LoadZero(dst) => (dst, Const(0)),
            Op::LoadI8 { dst, imm } => (dst, Const(i32::from(imm))),
            Op::LoadI32 { dst, imm } => (dst, Const(imm)),
            Op::GetById { dst, obj, ic, .. } => match r(obj) {
                This => {
                    let IcHint::MonoOwnInline { shape_id, .. } = *feedback.ic_hints.get(&ic)?
                    else {
                        return None;
                    };
                    let f = own(feedback, ic, *shape.get_or_insert(shape_id))?;
                    capacity = capacity.max(f + 1);
                    if update.is_some_and(|(slot, _, _)| slot == f) {
                        return None;
                    }
                    let value = match counter {
                        Some((slot, by)) if slot == f => Step(f, by),
                        _ => Field(f),
                    };
                    (dst, value)
                }
                Field(base) if !read_method => {
                    read_method = true;
                    (dst, Method(base, Call::from_hint(feedback, ic)?))
                }
                _ => return None,
            },
            Op::GetGlobalById { dst, ic, .. } if !read_global => {
                read_global = true;
                let v = match *feedback.ic_hints.get(&ic)? {
                    IcHint::MonoOwnInline { shape_id, slot } => Global(shape_id, slot, false),
                    IcHint::MonoOwnOverflow { shape_id, ov_slot } => {
                        Global(shape_id, ov_slot, true)
                    }
                    _ => return None,
                };
                (dst, v)
            }
            // @ref LLP 0030.003#2 — require the same checked field and
            // pending counter write as the legacy two-argument step.
            Op::IncDec { dst, old, delta: by @ (-1 | 1) } if step.is_none() => {
                let Field(f) = r(old) else { return None };
                let by = i32::from(by);
                step = Some((f, by));
                (dst, Step(f, by))
            }
            Op::CallBuiltin {
                dst,
                bid: C_BID_BIGINT_STEP,
                base,
                argc: 2,
            } => {
                let (Field(f), Const(by)) = (r(base), r(base.checked_add(1)?)) else {
                    return None;
                };
                if !matches!(by, -1 | 1) || step.is_some() {
                    return None;
                }
                step = Some((f, by));
                (dst, Step(f, by))
            }
            Op::PutById { obj, val, ic, .. } if matches!(r(obj), This) => {
                let slot = own(feedback, ic, shape?)?;
                match r(val) {
                    Step(f, by) if f == slot && counter.is_none() && update.is_none() => {
                        counter = Some((f, by));
                    }
                    Shift(f, shift, xor) if f == slot && update.is_none() => {
                        update = Some((f, shift, xor));
                    }
                    _ => return None,
                }
                continue;
            }
            Op::BitAndI8N { dst, src, imm } => {
                let Field(f) = r(src) else { return None };
                if *numeric.get_or_insert(f) != f {
                    return None;
                }
                (dst, Mask(f, (imm as i32 as u32) << 3))
            }
            Op::ShrI8 { dst, src, imm } => {
                let Field(f) = r(src) else { return None };
                if *numeric.get_or_insert(f) != f {
                    return None;
                }
                (dst, Shift(f, imm & 31, 0))
            }
            Op::BitXor { dst, a, b } => {
                let (Shift(f, shift, xor), Const(k)) = (r(a), r(b)) else {
                    return None;
                };
                // A signed 29-bit xor of two signed 29-bit integers fits.
                (dst, Shift(f, shift, xor ^ k.checked_mul(8)?))
            }
            Op::Eq { dst, a, b } if matches!(r(b), Const(0)) => {
                let test = match r(a) {
                    Step(f, by) if counter == Some((f, by)) => Stop,
                    Mask(f, mask) if predicate.is_none() => {
                        predicate = Some((f, mask));
                        Test
                    }
                    _ => return None,
                };
                (dst, test)
            }
            Op::JFalse { cond, target } | Op::JTrue { cond, target } => {
                let value = match r(cond) {
                    Stop => false,
                    Test => zero,
                    _ => return None,
                };
                if value == matches!(i.op, Op::JTrue { .. }) {
                    if target <= i.pc {
                        return None;
                    }
                    pos = body.iter().position(|op| op.pc == target)?;
                }
                continue;
            }
            Op::CallThis1 {
                dst,
                callee,
                this_r,
                a0,
            } => {
                let (Method(base, method), Field(receiver), Global(global, index, overflow)) =
                    (r(callee), r(this_r), r(a0))
                else {
                    return None;
                };
                let (field, shift, xor) = update?;
                let (tested, mask) = predicate?;
                if step != counter
                    || numeric != Some(field)
                    || receiver != base
                    || field != tested
                    || field == base
                    || index == u16::MAX
                    || counter.is_some_and(|(n, _)| n == field || n == base)
                {
                    return None;
                }
                let split = Split {
                    shape: shape?,
                    counter,
                    field,
                    mask,
                    shift,
                    base,
                    method,
                    global,
                    capacity,
                };
                action = Some((
                    split,
                    Choice {
                        xor,
                        index,
                        overflow,
                    },
                ));
                (dst, Result)
            }
            Op::Ret(v) if matches!(r(v), Result) => return action,
            _ => return None,
        };
        regs[dst as usize] = val;
    }
    None
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    module: u32,
    split: Split,
    zero: Choice,
    other: Choice,
    global_cap: Option<u32>,
    array: u16,
    element: Call,
    left: u16,
    peer: u16,
    peer_shape: u32,
    right: u16,
    choose: Cc,
    pub(super) update: Update,
}

pub(crate) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    snap: &FeedbackSnapshot,
    cfg: &CompileConfig,
) -> Option<Box<Plan>> {
    if !vm.modules.get(module as usize)?.jit_despec_pcs[h.fn_id as usize].is_empty() {
        return None;
    }
    select_paths(vm, module, h, snap, cfg)
}

pub(super) fn select_paths(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    snap: &FeedbackSnapshot,
    cfg: &CompileConfig,
) -> Option<Box<Plan>> {
    if !snap.live_realm
        || h.entry_bc_pc != 0
        || !cfg.optimize
        || !cfg.build.specialize_pic_shapes
        || !cfg.build.despec_pcs.is_empty()
        || vm.state.cur_module_id != module
    {
        return None;
    }
    let mut calls = h
        .insts
        .iter()
        .filter(|i| !i.dead && matches!(&i.op, HirOp::Call { args, .. } if args.len() == 1));
    let site = calls.next()?.val;
    calls.next()?;
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(h.fn_id)?;
    if meta.flags != 0
        || meta.exc_count != 0
        || meta.num_upvalues != 0
        || meta.code_len > 224
        || std::env::var_os("IBEX_JIT_NO_INDEXED_SELECT").is_some()
    {
        return None;
    }
    let bytes = v.function_code(&meta)?;
    let body = decode_all(bytes).ok()?;
    if !body.iter().any(|i| matches!(i.op, Op::ShrI8 { .. }))
        || !distinct_inline_caches(bytes, &body)
    {
        return None;
    }
    let disabled = &m.jit_despec_pcs[h.fn_id as usize];
    let (split, zero) = path(&body, snap, true, disabled)?;
    let (second, other) = path(&body, snap, false, disabled)?;
    let method = split.method;
    if second != split
        || !can_write(vm, split.shape)
        || split.shape == method.shape
        || split.global == split.shape
        || m.funcs.get(method.id as usize)?.code.is_null()
        || !m.jit_despec_pcs[method.id as usize].is_empty()
    {
        return None;
    }
    let global_cap = if zero.overflow || other.overflow {
        Some(*h.overflow_caps.get(&split.global)?)
    } else {
        None
    };
    // Check the whole indexed method. The nullish edge is unused because
    // we require an actual object before skipping the call. A destination
    // cannot clobber any register still needed by the comparison or return.
    let wrapper = v.function_meta(method.id)?;
    if wrapper.num_params != 1
        || wrapper.flags != 0
        || wrapper.exc_count != 0
        || wrapper.num_upvalues != 0
        || wrapper.code_len > 96
    {
        return None;
    }
    let bytes = v.function_code(&wrapper)?;
    let body = decode_all(bytes).ok()?;
    let [
        start,
        list,
        get,
        check,
        _,
        invoke,
        l,
        parent,
        r,
        cmp,
        branch,
        first,
        alt,
        last,
    ] = body.as_slice()
    else {
        return None;
    };
    let Op::LoadThis(this) = start.op else {
        return None;
    };
    let Op::GetById {
        obj,
        dst: arr,
        ic: storage,
        ..
    } = list.op
    else {
        return None;
    };
    let Op::GetByVal {
        dst: item,
        obj: sequence,
        key: 0,
    } = get.op
    else {
        return None;
    };
    let Op::CallProp0 {
        obj: target,
        dst: ret,
        ic: call,
        ..
    } = invoke.op
    else {
        return None;
    };
    let Op::GetById {
        obj: lhs,
        dst: a,
        ic: left_ic,
        ..
    } = l.op
    else {
        return None;
    };
    let Op::GetById {
        obj: base,
        dst: peer,
        ic: owner,
        atom,
        ..
    } = parent.op
    else {
        return None;
    };
    let Op::GetById {
        obj: rhs,
        dst: b,
        ic: right_ic,
        ..
    } = r.op
    else {
        return None;
    };
    let (x, y, flag, choose) = match cmp.op {
        Op::Gt { a, b, dst } => (a, b, dst, Cc::G),
        Op::Ge { a, b, dst } => (a, b, dst, Cc::Ge),
        Op::Lt { a, b, dst } => (a, b, dst, Cc::L),
        Op::Le { a, b, dst } => (a, b, dst, Cc::Le),
        _ => return None,
    };
    let Op::GetById {
        dst: back,
        obj: other_base,
        atom: key,
        ..
    } = alt.op
    else {
        return None;
    };
    // A cold alternative may have no IC. Its key and receiver must match
    // the already checked peer read, with no intervening effects.
    if this == 0
        || arr == 0
        || obj != this
        || sequence != arr
        || item == this
        || !matches!(check.op, Op::JNotNullish { cond, target } if cond == item && target == invoke.pc)
        || target != item
        || lhs != item
        || base != this
        || rhs != peer
        || [arr, ret, a, peer, b, flag].contains(&this)
        || [ret, a, peer, b, flag].contains(&item)
        || [peer, b].contains(&a)
        || (x, y) != (a, b)
        || !matches!(branch.op, Op::JFalse { cond, target } if cond == flag && target == alt.pc)
        || first.op != Op::Ret(item)
        || other_base != this
        || atom != key
        || last.op != Op::Ret(back)
        || !distinct_inline_caches(bytes, &body)
    {
        return None;
    }
    let feedback = FeedbackSnapshot::capture_with_body(vm, module, method.id, None, &body);
    let array = own(&feedback, storage, method.shape)?;
    let element = Call::from_hint(&feedback, call)?;
    let left = own(&feedback, left_ic, element.shape)?;
    let peer = own(&feedback, owner, method.shape)?;
    let IcHint::MonoOwnInline {
        shape_id: peer_shape,
        slot: right,
    } = *feedback.ic_hints.get(&right_ic)?
    else {
        return None;
    };
    if element.epoch != method.epoch
        || right == u16::MAX
        || peer_shape == split.shape
        || [split.shape, method.shape, split.global].contains(&element.shape)
        || m.funcs.get(element.id as usize)?.code.is_null()
        || !m.jit_despec_pcs[element.id as usize].is_empty()
    {
        return None;
    }
    let inner = v.function_meta(element.id)?;
    if !small_method(&inner) {
        return None;
    }
    let bytes = v.function_code(&inner)?;
    let child = decode_all(bytes).ok()?;
    if !bit_method(&child)
        || !distinct_inline_caches(bytes, &child)
        || !matches!(child[2].op, Op::GetGlobalById { .. })
    {
        return None;
    }
    let child_feedback = FeedbackSnapshot::capture_with_body(vm, module, element.id, None, &child);
    let (_, written) = bit_slots(&child, &child_feedback, element.shape)?;
    if written == left || (peer_shape == element.shape && written == right) {
        return None;
    }
    let (inner_hir, _) = crate::build_and_opt_lir(&v, element.id, &child_feedback, cfg).ok()?;
    let update = lower(
        vm,
        h,
        &inner_hir,
        (None, element.shape),
        method.epoch,
        wrapper.num_regs.checked_add(inner.num_regs)?,
        (site, None),
    )?;
    if update.ticks != 1 {
        return None;
    }
    Some(Box::new(Plan {
        module,
        split,
        zero,
        other,
        global_cap,
        array,
        element,
        left,
        peer,
        peer_shape,
        right,
        choose,
        update,
    }))
}

const OWNER: Gpr = Gpr::R8;
const BASE: Gpr = Gpr::R9;
const COUNT: Gpr = Gpr::R10;
const BITS: Gpr = Gpr::Rcx;

impl Plan {
    fn prepare(&self, a: &mut X64Asm<'_>, miss: Label) {
        a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, self.module as i32);
        a.jcc(Cc::Ne, miss);
        check_entry(a, &self.update, miss);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 2);
        a.jcc(Cc::Be, miss);
        a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
        crate::arch::x86_64_call::check_tag(a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        self.checked_update(a, miss, &mut leaf::Guards::default());
    }

    pub(super) fn checked_indices(&self) -> Option<((u32, u16), [u16; 2])> {
        if !self.zero.overflow
            || !self.other.overflow
            || std::env::var_os("IBEX_JIT_NO_SHIFT_INPUT").is_some()
        {
            return None;
        }
        let cap = u16::try_from(self.global_cap?).ok()?;
        Some((
            (self.split.global, cap),
            [self.zero.index, self.other.index],
        ))
    }

    // @ref LLP 0032.002#2.2 — both index choices must belong to
    // the same prechecked overflow group to omit the local tag test.
    fn load_choices(&self, a: &mut X64Asm<'_>, guards: &leaf::Guards, miss: Label) -> bool {
        if let Some((global, [l, r])) = self.checked_indices()
            && guards.load_checked_input(a, global, l, SCR3)
            && guards.load_checked_input(a, global, r, SCR2)
        {
            return true;
        }
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        let choices = [self.zero, self.other];
        let last = |overflow| {
            choices
                .iter()
                .filter(|v| v.overflow == overflow)
                .map(|v| v.index)
                .max()
        };
        let min = last(false).map_or(0, |n| n + 1);
        check_shape(a, self.split.global, min, self.global_cap, miss);
        if let Some(max) = last(true) {
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, miss);
            a.cmp32_mi_sib(R_CAGE, SCR1, SVA_OFF_LEN as i32, i32::from(max));
            a.jcc(Cc::Be, miss);
        }
        for (choice, dst) in choices.into_iter().zip([SCR3, SCR2]) {
            let (base, offset) = if choice.overflow {
                (SCR1, SVA_OFF_DATA)
            } else {
                (SCR0, OBJ_OFF_SLOTS)
            };
            a.mov_rm32_sib(
                dst,
                R_CAGE,
                base,
                1,
                offset as i32 + i32::from(choice.index) * 4,
            );
        }
        false
    }

    pub(super) fn checked_update(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        guards: &mut leaf::Guards,
    ) {
        let split = self.split;
        a.mov32_rr(SCR0, SCR0);
        check_shape(a, split.shape, split.capacity, None, miss);
        a.mov32_rr(OWNER, SCR0);
        a.mov_rm32_sib(SCR1, R_CAGE, OWNER, 1, 0);
        a.test32_ri(
            SCR1,
            C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
        );
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, OWNER, 1, slot(split.base));
        guards.object(a, split.method.shape, self.array.max(self.peer) + 1, miss);
        a.mov32_rr(BASE, SCR0);
        guards.check(a, split.method.method(self.module), BASE, miss);
        if let Some((n, by)) = split.counter {
            a.mov_rm32_sib(SCR0, R_CAGE, OWNER, 1, slot(n));
            check_number(a, miss);
            a.mov_ri32(SCR1, by * 8);
            a.add32_rr(SCR0, SCR1);
            a.jcc(Cc::O, miss);
            a.cmp32_ri(SCR0, SV_TAG_SMI as i32);
            a.jcc(Cc::E, miss);
            a.mov32_rr(COUNT, SCR0);
        }
        // Select the validated global slot and xor literal from the
        // same comparison, without duplicating either path's guards.
        let checked = self.load_choices(a, guards, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, OWNER, 1, slot(split.field));
        check_number(a, miss);
        a.mov_ri32(BITS, self.zero.xor);
        a.mov_ri32(SCR1, self.other.xor);
        a.test32_ri(SCR0, split.mask);
        a.cmov32(Cc::Ne, BITS, SCR1);
        a.cmov32(Cc::Ne, SCR3, SCR2);
        // Arithmetic shift commutes with the packing scale after the
        // low three bits are cleared and the integer tag is restored.
        a.sar32_imm(SCR0, split.shift);
        a.and32_ri(SCR0, !SV_TAG_MASK);
        a.xor32_rr(BITS, SCR0);
        a.or32_ri(BITS, SV_TAG_SMI);
        if !checked {
            a.mov32_rr(SCR0, SCR3);
            check_number(a, miss);
        }
        a.sar32_imm(SCR3, 3);
        a.test32_rr(SCR3, SCR3);
        a.jcc(Cc::L, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, BASE, 1, slot(self.array));
        if let Some(table) = guards.records.and_then(|r| r.elements)
            && table.layout.0 == self.element.shape
            && table.layout.1 > self.left
            && std::env::var_os("IBEX_JIT_NO_SHIFT_TABLE").is_none()
        {
            #[cfg(test)]
            if checked {
                SHARED_CHOICES.set(true);
            }
            table.load(a, Field(BASE, self.array), miss, false);
        } else {
            checked_element(a, miss);
            check_shape(a, self.element.shape, self.left + 1, None, miss);
        }
        a.mov32_rr(SCR2, SCR0);
        guards.check(a, self.element.method(self.module), SCR2, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, BASE, 1, slot(self.peer));
        guards.object(a, self.peer_shape, self.right + 1, miss);
        a.mov_ri64(Gpr::Rdi, VAL_PTAG_OBJECT);
        a.or_rr(Gpr::Rdi, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, slot(self.right));
        check_number(a, miss);
        a.mov32_rr(SCR3, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, slot(self.left));
        check_number(a, miss);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR2, SCR1);
        a.cmp32_rr(SCR0, SCR3);
        a.mov_rr(SCR0, SCR2);
        a.cmov64(self.choose, Gpr::Rdi, SCR0);
        // The child's checked update preserves all pending values. A miss
        // leaves the ordinary entry and the original guest frame intact.
        guards.update(a, &self.update, miss);
        if let Some((n, _)) = self.split.counter {
            a.mov_mr32_sib(R_CAGE, OWNER, 1, slot(n), COUNT);
        }
        a.mov_mr32_sib(R_CAGE, OWNER, 1, slot(self.split.field), BITS);
    }
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn try_indexed_branch_entry(&mut self) {
        let Some(p) = self.lir.indexed_select.as_deref() else {
            return;
        };
        let mut a = X64Asm::new(&mut self.buf);
        let miss = a.buf.new_label();
        p.prepare(&mut a, miss);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, 2);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.mov_rm64(SCR1, Gpr::Rbp, OFF_OUT_RET);
        a.mov_mr64(SCR1, 0, Gpr::Rdi);
        a.xor32_rr(SCR0, SCR0);
        self.emit_epilogue_return_eax();
        self.buf.bind(miss);
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static SHARED_CHOICES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
mod tests {
    use super::super::super::super::tests::run_source;
    #[test]
    fn guarded_selection_replays_overflow_mutation_and_short_budgets() {
        let source = r#"
var first=0,second=1,mask=4;
function Node(score){this.score=score;this.bits=7;}
Node.prototype.toggle=function(){this.bits=this.bits^mask;};
function Table(a,b,base){this.rows=[a,b];this.base=base;}
Table.prototype.pick=function(n){
    var selected=this.rows[n];
    if(selected==null)return selected;
    selected.toggle();
    if(selected.score>this.base.score)return selected;
    return this.base;
};
function Picker(table){this.table=table;this.bits=31;this.count=100;}
Picker.prototype.step=function(){
    this.count--;
    if(this.count==0)return null;
    if((this.bits&1)==0){
        this.bits=this.bits>>2;
        return this.table.pick(first);
    }else{
        this.bits=(this.bits>>2)^13;
        return this.table.pick(second);
    }
};
var low=new Node(-2),high=new Node(3),base=new Node(1);
var table=new Table(low,high,base),picker=new Picker(table);
function check(){
    let result=picker.step();
    print(result==null?0:result.score,low.bits,high.bits,picker.bits,picker.count);
}
for(let i=0;i<32;i++){picker.bits=i-15;check();}
picker.count=1;check();
picker.bits=-268435456;check();
mask=-7;picker.bits=268435455;check();
table.base=high;check();
first=9;picker.bits=4;check();
first=0;picker.count=-268435456;check();
picker.count=100;
let reads=0;
picker.bits={valueOf(){reads++;return 3;}};
check();print(reads);
Node.prototype.toggle=function(){this.bits=22;};
check();
Object.defineProperty(table,'rows',{get(){reads++;return [high,low];}});
check();print(reads);
"#;
        for overflow in [false, true] {
            for step in [u64::MAX, 1, 2, 3, 7, 23] {
                let run = |jit| {
                    run_source(
                        source,
                        "",
                        step,
                        jit,
                        overflow,
                        "IBEX_JIT_NO_INDEXED_SELECT",
                    )
                };
                assert_eq!(run(true), run(false), "step {step} overflow {overflow}");
            }
        }
    }
}
