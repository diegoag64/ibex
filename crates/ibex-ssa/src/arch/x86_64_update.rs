//! @ref LLP 0032.003#2.1 — specialize guarded paths to numeric field writes.
//! Keep the ordinary property call for every other receiver and every miss.
//! Only private argument scratch is modified until the last guard succeeds.
use super::x86_64::{OFF_TMP_OUT, R_CAGE, R_FP, R_VM, SCR0, SCR1, SCR2, SCR3, X64Emitter};
use super::x86_64_enc::{Cc, Gpr, X64Asm};
use super::{CodeBuf, Label};
use crate::CompileConfig;
use crate::abi::*;
use crate::hir::{BlockId, CmpOp, HirFunction, HirOp, IntBinOp, Terminator, ValId};
use crate::snapshot::{FeedbackSnapshot, IcHint, classify_live_pic};
use ibex_bc::decode::{DecodedInst, DecodedOp, decode_all};
use ibex_vm::{Vm, abi::Pic4};

// @ref LLP 0032.003#2.1 — the normal call count hides all arithmetic in
// short wrappers of a bitwise update. Include one level of callers to avoid
// crossing into and out of the interpreter at each dispatch. This predicts
// profitability only. The generated code still checks every method access.
pub(crate) fn candidate(vm: &Vm, module: u32, caller: u32, code: &[DecodedInst]) -> bool {
    use DecodedOp::*;
    if module != vm.state.cur_module_id
        || code.len() > 60
        || !matches!(code.first().map(|d| &d.op), Some(LoadThis(_)))
        || !matches!(code.last().map(|d| &d.op), Some(Ret(_)))
        // Loops use the polymorphic path, where a nested call may charge
        // several ticks. The single-entry refill below is for wrappers only.
        || code.iter().any(|d| d.op.jump_target().is_some_and(|pc| pc <= d.pc))
    {
        return false;
    }
    let m = &vm.modules[module as usize];
    if !m.jit_despec_pcs[caller as usize].is_empty() {
        return false;
    }
    if wrapper(vm, module, caller, code) {
        return std::env::var_os("IBEX_JIT_NO_INLINE_BITS").is_none();
    }
    if !code.iter().any(|d| matches!(d.op, PutById { .. })) {
        return false;
    }
    let view = m.view();
    for (i, d) in code.iter().enumerate() {
        let ic = match d.op {
            CallProp0 { ic, .. } => ic,
            GetById { ic, dst, obj, .. } => {
                let forwarded = code[i + 1..].iter().take(3).any(|n| match n.op {
                    CallThis1 { callee, this_r, .. } | CallThis2 { callee, this_r, .. } => {
                        callee == dst && obj == this_r
                    }
                    _ => false,
                });
                if !forwarded {
                    continue;
                }
                ic
            }
            _ => continue,
        };
        let Some(id) = called_method(vm, module, caller, ic) else {
            continue;
        };
        let Some(meta) = view.function_meta(id) else {
            continue;
        };
        if meta.code_len <= 96
            && view
                .function_code(&meta)
                .and_then(|code| decode_all(code).ok())
                .is_some_and(|body| wrapper(vm, module, id, &body))
        {
            return std::env::var_os("IBEX_JIT_NO_INLINE_BITS").is_none()
                && std::env::var_os("IBEX_JIT_NO_BIT_CALLERS").is_none();
        }
    }
    false
}

fn called_method(vm: &Vm, module: u32, caller: u32, ic: u8) -> Option<u32> {
    let m = &vm.modules[module as usize];
    let pic = m.ics_storage[caller as usize].get(ic as usize)?;
    let IcHint::ProtoJsMethod { fn_id, .. } = classify_live_pic(
        vm,
        pic,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )?
    else {
        return None;
    };
    (!m.funcs.get(fn_id as usize)?.code.is_null() && m.jit_despec_pcs[fn_id as usize].is_empty())
        .then_some(fn_id)
}

fn wrapper(vm: &Vm, module: u32, caller: u32, code: &[DecodedInst]) -> bool {
    if code.len() > 20 || !matches!(code.first().map(|d| &d.op), Some(DecodedOp::LoadThis(_))) {
        return false;
    }
    let Some(ic) = code.iter().find_map(|d| match d.op {
        DecodedOp::CallProp0 { ic, .. } => Some(ic),
        _ => None,
    }) else {
        return false;
    };
    let Some(id) = called_method(vm, module, caller, ic) else {
        return false;
    };
    let view = vm.modules[module as usize].view();
    let Some(meta) = view.function_meta(id) else {
        return false;
    };
    small_method(&meta)
        && meta.num_ics == 3
        && view
            .function_code(&meta)
            .and_then(|code| decode_all(code).ok())
            .is_some_and(|body| bit_method(&body))
}

use conditional::{bit_method, indexed::leaf::masks::Mask};
pub(crate) mod batch;
pub(crate) mod conditional;
mod forward;
pub(super) mod predicate;
mod scan;
use forward::{ReceiverField, forwarded_update};

// @ref LLP 0032.003#2.1 — wait once for late receiver feedback in small
// loops calling a method on the result of an indexed accessor.
pub(crate) fn sample_more(code: &[DecodedInst], pics: &[Pic4]) -> bool {
    use DecodedOp::*;
    code.len() <= 32
        && pics.len() <= 8
        && code.windows(2).any(|pair| {
            let CallProp1 { dst, .. } = pair[0].op else {
                return false;
            };
            let CallProp0 { obj, ic, .. } = pair[1].op else {
                return false;
            };
            obj == dst
                && pics
                    .get(ic as usize)
                    .is_some_and(|pic| pic.entries[1].shape_id != 0 && pic.entries[2].shape_id == 0)
        })
        && code
            .iter()
            .any(|d| d.op.jump_target().is_some_and(|pc| pc < d.pc))
        && std::env::var_os("IBEX_JIT_NO_SECOND_UPDATE").is_none()
        && std::env::var_os("IBEX_JIT_NO_INLINE_UPDATE").is_none()
}

#[derive(Clone, Debug)]
pub(crate) struct Update {
    site: ValId,
    bytes: Vec<u8>,
    mask: Option<Mask>,
    scan: Option<scan::Scan>,
    epoch: u32,
    regs: u16,
    ticks: i32,
    forwarded: bool,
    result_slot: Option<u16>,
    other_site: Option<Box<Update>>,
}

pub(super) fn can_write(vm: &Vm, shape: u32) -> bool {
    vm.shapes.all_own_props_writable(shape)
        && !vm.shapes.is_immutable_proto(shape)
        && !vm.shapes.is_frozen(shape)
        && !vm.shapes.is_proto(shape)
}

pub(crate) fn select(
    vm: &Vm,
    module: u32,
    hir: &HirFunction,
    cfg: &CompileConfig,
) -> Option<Update> {
    let mut first = select_site(vm, module, hir, cfg, None)?;
    // A second site shares finish_guarded_update's refill threshold.
    // Only pair wrappers with equal charges. Keep scans at one site.
    if first.forwarded
        && forward::extended()
        && let Some(other) = select_site(vm, module, hir, cfg, Some(first.site))
        && other.forwarded
        && other.ticks == first.ticks
    {
        first.other_site = Some(Box::new(other));
    }
    Some(first)
}

// @ref LLP 0032.003#2.1 — the child selector may serve unrelated
// receivers. Only specialize a recorded inline slot for the shape guarded
// by this method call. The inliner still emits its ordinary capacity check.
fn narrow_selectors(snap: &mut FeedbackSnapshot, receiver: u32) {
    for (&(child, _), hint) in &mut snap.callee_ic_hints {
        if let IcHint::PolyOwnInline { slots } = hint
            && let Some(&(_, slot)) = slots.entries().iter().find(|&&(id, _)| id == receiver)
            && snap.ic_hints.values().any(|h| {
                matches!(h,
                IcHint::ProtoJsMethod { fn_id, recv_shape_id, .. }
                    if *fn_id == child && *recv_shape_id == receiver)
            })
        {
            *hint = IcHint::MonoOwnInline {
                shape_id: receiver,
                slot,
            };
        }
    }
}

fn select_site(
    vm: &Vm,
    module: u32,
    hir: &HirFunction,
    cfg: &CompileConfig,
    skip: Option<ValId>,
) -> Option<Update> {
    if !cfg.optimize
        || !cfg.build.specialize_pic_shapes
        || !cfg.build.despec_pcs.is_empty()
        || hir.has_exc_handlers
        || hir.entry_bc_pc != 0
        || (hir.guarded_method_update && !cfg.build.guard_bit_calls)
        || (hir.num_ics > 8 && !cfg.build.guard_bit_calls)
    {
        return None;
    }
    let in_loop = hir
        .insts
        .iter()
        .any(|i| !i.dead && matches!(i.op, HirOp::FuelCheck { .. }));
    // Only the forward callers admitted by candidate (at most 60 instructions)
    // can look through one extra method. Keep the loop scan's smaller IC cap.
    let forward_fields = !in_loop
        && cfg.build.guard_bit_calls
        && std::env::var_os("IBEX_JIT_NO_FORWARD_UPDATE").is_none();
    if (hir.num_ics > 8 && !forward_fields)
        || (in_loop && std::env::var_os("IBEX_JIT_NO_INLINE_UPDATE").is_some())
        || (!in_loop
            && (!cfg.build.guard_bit_calls
                || std::env::var_os("IBEX_JIT_NO_INLINE_BITS").is_some()))
    {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let pics = m.ics_storage.get(hir.fn_id as usize)?;
    let view = m.view();
    for inst in hir.insts.iter().filter(|i| !i.dead) {
        let HirOp::CallProp { ic, ref args, .. } = inst.op else {
            continue;
        };
        if !args.is_empty() || skip == Some(inst.val) {
            continue;
        }
        let pic = pics.get(ic as usize)?;
        if in_loop != (pic.entries[1].shape_id != 0) {
            continue;
        }
        let mut selected: Option<Update> = None;
        for entry in &pic.entries {
            let mut one = Pic4::default();
            one.entries[0] = *entry;
            let Some(IcHint::ProtoJsMethod {
                fn_id,
                recv_shape_id,
                proto_mutation_epoch,
                ..
            }) = classify_live_pic(
                vm,
                &one,
                vm.shapes.proto_epoch & 0x00ff_ffff,
                vm.shapes.proto_mutation_epoch,
            )
            else {
                continue;
            };
            let meta = view.function_meta(fn_id)?;
            if fn_id == hir.fn_id
                || !bounded_method(&meta, if in_loop { 160 } else { 80 })
                || m.funcs[fn_id as usize].code.is_null()
                || (in_loop && m.jit_fns[fn_id as usize].is_none())
                || !m.jit_despec_pcs[fn_id as usize].is_empty()
            {
                continue;
            }
            let mut body = decode_all(view.function_code(&meta)?).ok()?;
            let mut regs = meta.num_regs;
            let (field, recv_shape_id, fn_id) = if forward_fields
                && let Some(next) = forwarded_update(vm, module, fn_id, recv_shape_id, &body)
            {
                let inner = next.method;
                let nested = view.function_meta(inner)?;
                if !small_method(&nested)
                    || m.funcs[inner as usize].code.is_null()
                    || !m.jit_despec_pcs[inner as usize].is_empty()
                {
                    continue;
                }
                body = decode_all(view.function_code(&nested)?).ok()?;
                regs += nested.num_regs;
                (Some(next.field), next.receiver, inner)
            } else {
                if hir.num_ics > 8 {
                    continue;
                }
                (None, recv_shape_id, fn_id)
            };
            if !in_loop && !bit_method(&body) {
                continue;
            }
            if !body
                .iter()
                .any(|d| matches!(d.op, DecodedOp::PutById { .. }))
            {
                continue;
            }
            // Only reuse the normal optimizer. Never recursively select a call.
            let mut snap = FeedbackSnapshot::capture_with_body(vm, module, fn_id, None, &body);
            if in_loop {
                narrow_selectors(&mut snap, recv_shape_id);
            }
            let Ok((child, _)) = crate::build_and_opt_lir(&view, fn_id, &snap, cfg) else {
                continue;
            };
            // Charge sites must be direct, statically bounded calls in the
            // selected method. This excludes deeper inlining and accessors.
            for charge in child
                .insts
                .iter()
                .filter(|i| !i.dead && matches!(i.op, HirOp::ChargeCallFuel { .. }))
            {
                if field.is_some() {
                    return None;
                }
                let DecodedOp::CallProp0 { ic, .. } =
                    body.iter().find(|di| di.pc == charge.bc_pc as usize)?.op
                else {
                    return None;
                };
                let IcHint::ProtoJsMethod { fn_id: callee, .. } = snap.ic_hints.get(&ic)? else {
                    return None;
                };
                let nested = view.function_meta(*callee)?;
                if !small_method(&nested) {
                    return None;
                }
                regs = regs.max(meta.num_regs + nested.num_regs);
            }
            let Some(update) = scan::prepare(&child, selected.is_none(), |plan| {
                lower(
                    vm,
                    hir,
                    &child,
                    (field, recv_shape_id),
                    proto_mutation_epoch,
                    regs,
                    (inst.val, plan),
                )
            }) else {
                continue;
            };
            if let Some(first) = selected.as_mut() {
                if first.epoch == update.epoch && update.scan.is_some() {
                    first.regs = first.regs.max(update.regs);
                    first
                        .scan
                        .as_mut()?
                        .pair(update.scan?, update.bytes, update.ticks);
                    break;
                }
            } else if update.scan.is_none()
                || std::env::var_os("IBEX_JIT_NO_SECOND_UPDATE").is_some()
            {
                return Some(update);
            } else {
                selected = Some(update);
            }
        }
        if let Some(update) = selected {
            return Some(scan::prefix(vm, module, hir.fn_id, pic, update));
        }
    }
    None
}

fn small_method(m: &ibex_bc::format::FunctionMeta) -> bool {
    bounded_method(m, 80)
}

fn bounded_method(m: &ibex_bc::format::FunctionMeta, limit: u32) -> bool {
    m.code_len <= limit
        && m.num_regs <= 24
        && m.flags == 0
        && m.exc_count == 0
        && m.num_upvalues == 0
        && m.num_params == 0
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Receiver,
    Global,
    Invariant,
    Temp(i32),
}
impl Source {
    fn load(self, a: &mut X64Asm<'_>, r: Gpr) {
        match self {
            Self::Invariant => a.mov32_rr(r, Gpr::R10),
            Self::Receiver => a.mov32_rr(r, SCR3),
            Self::Global => a.mov_rm32(r, R_VM, VM_OFF_GLOBAL_OBJ as i32),
            Self::Temp(off) => a.mov_rm32(r, Gpr::Rbp, off),
        }
    }
}

#[derive(Clone, Copy)]
enum Value {
    Raw(Source),
    Object(Source, u32, u16),
    Number(Source),
    Bits(IntBinOp, Source, Source),
    Test(bool),
    Undefined,
    Unknown,
}

pub(super) fn check_shape(a: &mut X64Asm<'_>, shape: u32, cap: u16, exact: Option<u32>, miss: Label) {
    if let Some(width) = exact.and_then(|n| u16::try_from(n).ok())
        && width >= cap && std::env::var_os("IBEX_JIT_NO_GLOBAL_READ").is_none()
    {
        return super::x86_64_slots::global::guard(a, R_CAGE, SCR0, SCR1, shape, width, miss);
    }
    // @ref LLP 0032.001#2.1 — compare the kind byte and the unsigned
    // header directly. Flags and kind sit below the capacity.
    a.cmp32_mi_sib(R_CAGE, SCR0, 4, shape as i32);
    a.jcc(Cc::Ne, miss);
    a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_OBJECT);
    a.jcc(Cc::Ne, miss);
    // @ref LLP 0032.002#2.4 — an overflow offset depends on the inline capacity.
    if let Some(expected) = exact {
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.shr32_imm(SCR1, 16);
        a.cmp32_ri(SCR1, expected as i32);
        a.jcc(Cc::Ne, miss);
        if expected < u32::from(cap) {
            a.jmp(miss);
        }
    } else if cap != 0 {
        a.cmp32_mi_sib(R_CAGE, SCR0, 0, i32::from(cap) << 16);
        a.jcc(Cc::B, miss);
    }
}

fn check_number(a: &mut X64Asm<'_>, miss: Label) {
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
}

// A guarded run contains no writes or helpers before the final store.
// Repeated selector reads can therefore share the same compressed value.
#[derive(Default)]
struct Reads {
    slots: Vec<Option<(Source, u16, bool)>>,
    numbers: Vec<Source>,
}

impl Reads {
    // All values here are packed 32-bit slots. Use only the private
    // this/argument area and leave the typed array cache untouched.
    fn temp(n: usize) -> i32 {
        OFF_TMP_OUT - (n as i32 + 1) * 4
    }

    fn save(&mut self, a: &mut X64Asm<'_>, key: Option<(Source, u16, bool)>) -> Option<Source> {
        if self.slots.len() == 16 {
            return None;
        }
        let off = Self::temp(self.slots.len());
        self.slots.push(key);
        a.mov_mr32(Gpr::Rbp, off, SCR0);
        Some(Source::Temp(off))
    }

    fn slot(
        &mut self,
        a: &mut X64Asm<'_>,
        obj: Value,
        slot: u16,
        overflow: bool,
        miss: Label,
    ) -> Option<Source> {
        let Value::Object(src, _, cap) = obj else {
            return None;
        };
        let key = (src, slot, overflow);
        if let Some(n) = self.slots.iter().position(|k| *k == Some(key)) {
            return Some(Source::Temp(Self::temp(n)));
        }
        src.load(a, SCR0);
        if !overflow && slot >= cap {
            return None;
        }
        scan::load_slot(a, slot, overflow, miss);
        self.save(a, Some(key))
    }

    // @ref LLP 0032.003#2.1 — do the operation at the packed scale.
    // Overflow includes every result outside the signed 29-bit range.
    fn arithmetic(
        &mut self,
        a: &mut X64Asm<'_>,
        op: crate::hir::NumBinOp,
        x: Source,
        y: Source,
        miss: Label,
    ) -> Option<Value> {
        use crate::hir::NumBinOp::*;
        x.load(a, SCR0);
        y.load(a, SCR1);
        match op {
            Add | Sub => {
                a.and32_ri(SCR1, !SV_TAG_MASK);
                if matches!(op, Add) {
                    a.add32_rr(SCR0, SCR1);
                } else {
                    a.sub32_rr(SCR0, SCR1);
                }
                a.jcc(Cc::O, miss);
            }
            Mul => {
                a.and32_ri(SCR0, !SV_TAG_MASK);
                a.sar32_imm(SCR1, 3);
                a.imul32_rr(SCR0, SCR1);
                a.jcc(Cc::O, miss);
                // The exact double product could be negative zero.
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::E, miss);
                a.or32_ri(SCR0, SV_TAG_SMI);
            }
            _ => return None,
        }
        self.save(a, None).map(Value::Number)
    }

    fn number(&mut self, a: &mut X64Asm<'_>, src: Source, miss: Label) -> Value {
        if !self.numbers.contains(&src) {
            src.load(a, SCR0);
            check_number(a, miss);
            self.numbers.push(src);
        }
        Value::Number(src)
    }
}

// @ref LLP 0029#3.2 — reserve both guest frames and every entry tick.
// No helper, allocation or safepoint can intervene between guards and store.
fn lower(
    vm: &Vm,
    caller: &HirFunction,
    hir: &HirFunction,
    (field, receiver): (Option<ReceiverField>, u32),
    epoch: u32,
    regs: u16,
    (site, plan): (ValId, Option<&scan::Candidate>),
) -> Option<Update> {
    use HirOp::*;
    let mut buf = CodeBuf::new();
    let miss = buf.new_label();
    let done = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    // Entry checks belong to the caller. The receiver is a compressed
    // object in SCR0, from either a tagged value or a packed array slot.
    if let Some(outer) = field {
        outer.load_child(&mut a, miss);
    }
    a.mov32_rr(SCR3, SCR0);
    let mut values = vec![Value::Unknown; hir.val_to_inst.len()];
    let mut current = BlockId(0);
    let mut ticks = if field.is_some() { 2 } else { 1 };
    let mut reads = Reads::default();
    // A saved call keeps both the closure and receiver across every miss.
    let saved = matches!(caller.inst(site).op, HirOp::Call { .. });
    if saved {
        reads.slots.resize(2, None);
    }
    let mut wrote = None;
    let mut guarded = false;
    let mut equality = None;
    let mut relay = None;
    for _ in 0..16 {
        let block = hir.blocks.get(current.0 as usize)?;
        let get = |v: ValId| v.0 as usize;
        // A terminal field copy ends the selected path. Keep the original
        // lowering for all other blocks and for the non-scan fallback.
        if guarded
            && wrote.is_none()
            && field.is_none()
            && let Some(p) = plan.filter(|p| p.relay)
            && let Some((shape, ret, mode)) =
                scan::copy(vm, hir, block, (&values, &reads, p), &mut a, miss)
        {
            values[get(ret)] = Value::Undefined;
            wrote = Some(shape);
            relay = Some(mode);
        }
        let insts: &[_] = if relay.is_some() { &[] } else { &block.insts };
        for &idx in insts {
            let i = &hir.insts[idx.0 as usize];
            if i.dead {
                continue;
            }
            if wrote.is_some() && !matches!(i.op, ConstTagged(_)) {
                return None;
            }
            if let Some(v) = plan.and_then(|p| p.replace(i.val)) {
                values[get(i.val)] = v;
                continue;
            }
            values[get(i.val)] = match i.op {
                LoadThis => Value::Raw(Source::Receiver),
                LoadGlobal => Value::Raw(Source::Global),
                GuardProtoEpoch { expected, .. } if expected == epoch => Value::Unknown,
                GuardObjShape {
                    val,
                    shape_id,
                    mut min_inline_cap,
                    ..
                } => {
                    let Value::Raw(src) = values[get(val)] else {
                        return None;
                    };
                    if src == Source::Receiver {
                        if shape_id != receiver {
                            return None;
                        }
                        if let Some(slot) = field.and_then(|f| f.result_slot) {
                            min_inline_cap = min_inline_cap.max(slot + 1);
                        }
                        guarded = true;
                    }
                    src.load(&mut a, SCR0);
                    if matches!(src, Source::Temp(_) | Source::Invariant) {
                        // A second dereference could observe a pending write
                        // through an alias. Only the child and globals are safe.
                        if field.and_then(|f| f.counter).is_some() {
                            return None;
                        }
                        a.test32_rr(SCR0, SCR0);
                        a.jcc(Cc::E, miss);
                        a.test32_ri(SCR0, SV_TAG_MASK);
                        a.jcc(Cc::Ne, miss);
                    }
                    let exact = hir.overflow_caps.get(&shape_id).copied();
                    check_shape(&mut a, shape_id, min_inline_cap, exact, miss);
                    Value::Object(src, shape_id, min_inline_cap)
                }
                LoadObjSlot { obj, slot }
                | LoadObjSlotF64 { obj, slot, .. }
                | LoadObjSlotI32 { obj, slot, .. }
                | LoadObjOverflowSlot {
                    obj, ov_slot: slot, ..
                } => {
                    let overflow = matches!(
                        i.op,
                        LoadObjOverflowSlot { .. } | LoadObjSlotI32 { overflow: true, .. }
                    );
                    if overflow {
                        let Value::Object(_, shape, _) = values[get(obj)] else {
                            return None;
                        };
                        hir.overflow_caps.get(&shape)?;
                    }
                    let src = reads.slot(&mut a, values[get(obj)], slot, overflow, miss)?;
                    if matches!(i.op, LoadObjSlotF64 { .. } | LoadObjSlotI32 { .. }) {
                        reads.number(&mut a, src, miss)
                    } else {
                        Value::Raw(src)
                    }
                }
                GuardNum { val, .. } => {
                    let Value::Raw(src @ Source::Temp(_)) = values[get(val)] else {
                        return None;
                    };
                    if plan.is_some_and(|p| p.compared == i.val) {
                        // This path takes only equality. Matching a checked
                        // packed integer proves both the tag and the value.
                        src.load(&mut a, SCR0);
                        a.cmp32_rr(SCR0, Gpr::R10);
                        a.jcc(Cc::Ne, miss);
                        Value::Number(Source::Invariant)
                    } else {
                        reads.number(&mut a, src, miss)
                    }
                }
                F64Cmp {
                    op: op @ (CmpOp::Eq | CmpOp::Neq),
                    a: x,
                    b: y,
                } => {
                    let (Value::Number(x), Value::Number(y)) = (values[get(x)], values[get(y)])
                    else {
                        return None;
                    };
                    // Follow just the equality edge. Identical small integers
                    // have identical raw bits, including across repeated tests.
                    if (x, y) != (Source::Invariant, Source::Invariant) && equality != Some((x, y))
                    {
                        x.load(&mut a, SCR0);
                        y.load(&mut a, SCR1);
                        a.cmp32_rr(SCR0, SCR1);
                        a.jcc(Cc::Ne, miss);
                        equality = Some((x, y));
                    }
                    Value::Test(matches!(op, CmpOp::Eq))
                }
                F64Bin { op, a: x, b: y } => {
                    let (Value::Number(x), Value::Number(y)) = (values[get(x)], values[get(y)])
                    else {
                        return None;
                    };
                    reads.arithmetic(&mut a, op, x, y, miss)?
                }
                BoxF64(v) => {
                    let Value::Number(src) = values[get(v)] else {
                        return None;
                    };
                    Value::Raw(src)
                }
                ChargeCallFuel { count: 1, .. } if ticks < 4 => {
                    ticks += 1;
                    Value::Unknown
                }
                I32Bin {
                    op: op @ (IntBinOp::BitAnd | IntBinOp::BitOr | IntBinOp::BitXor),
                    a: x,
                    b: y,
                } => {
                    let (Value::Number(x), Value::Number(y)) = (values[get(x)], values[get(y)])
                    else {
                        return None;
                    };
                    Value::Bits(op, x, y)
                }
                StoreObjSlot { obj, slot, val, .. } | StoreObjSlotI32 { obj, slot, val, .. }
                    if guarded =>
                {
                    let Value::Object(dest, shape, cap) = values[get(obj)] else {
                        return None;
                    };
                    let src = match values[get(val)] {
                        Value::Raw(src @ Source::Temp(_)) => src,
                        Value::Bits(op, x, y) => {
                            x.load(&mut a, SCR0);
                            y.load(&mut a, SCR1);
                            conditional::packed_bits(&mut a, op);
                            if saved {
                                reads.save(&mut a, None)?
                            } else {
                                a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR0);
                                Source::Temp(OFF_TMP_OUT)
                            }
                        }
                        _ => return None,
                    };
                    if slot >= cap
                        || (field.is_some() && dest != Source::Receiver)
                        || !can_write(vm, shape)
                    {
                        return None;
                    }
                    let counter = field.and_then(|f| f.counter.map(|(slot, _)| slot));
                    emit_store(&mut a, src, dest, slot, counter, miss);
                    wrote = Some(shape);
                    Value::Unknown
                }
                ConstTagged(VAL_ETAG_UNDEFINED) => Value::Undefined,
                _ => return None,
            };
        }
        let (target, args) = match &block.term {
            Terminator::Return(v)
                if wrote.is_some() && matches!(values[get(*v)], Value::Undefined) =>
            {
                a.mov_ri32(SCR1, 1);
                a.jmp(done);
                a.buf.bind(miss);
                a.xor32_rr(SCR1, SCR1);
                a.buf.bind(done);
                return Some(Update {
                    site,
                    bytes: buf.finish().ok()?.0,
                    mask: Mask::select(hir),
                    scan: scan::select(caller, site, wrote?, epoch, relay),
                    epoch,
                    regs,
                    other_site: None,
                    forwarded: field.is_some(),
                    result_slot: field.and_then(|f| f.result_slot),
                    ticks,
                });
            }
            Terminator::Jump {
                target,
                args,
                is_backedge: false,
            } => (*target, args),
            Terminator::Branch {
                cond,
                then_bb,
                then_args,
                else_bb,
                else_args,
                then_backedge: false,
                else_backedge: false,
            } if wrote.is_none() => {
                let Value::Test(take) = values[get(*cond)] else {
                    return None;
                };
                if take {
                    (*then_bb, then_args)
                } else {
                    (*else_bb, else_args)
                }
            }
            _ => return None,
        };
        let params = &hir.blocks[target.0 as usize].params;
        if args.len() != params.len() {
            return None;
        }
        for (&arg, &param) in args.iter().zip(params) {
            values[get(param)] = values[get(arg)];
        }
        current = target;
    }
    None
}

fn check_entry(a: &mut X64Asm<'_>, update: &Update, miss: Label) {
    check_entries(a, update, 2, miss);
}

fn check_entries(a: &mut X64Asm<'_>, update: &Update, frames: i32, miss: Label) {
    a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32);
    a.cmp32_ri(SCR1, update.epoch as i32);
    a.jcc(Cc::Ne, miss);
    forward::check_room(a, update.regs, frames, miss);
}

fn emit_store(
    a: &mut X64Asm<'_>,
    src: Source,
    dest: Source,
    slot: u16,
    counter: Option<u16>,
    miss: Label,
) {
    src.load(a, SCR0);
    check_number(a, miss);
    dest.load(a, SCR2);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
    a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
    a.jcc(Cc::Ne, miss);
    if let Some(slot) = counter {
        forward::commit_counter(a, slot);
        dest.load(a, SCR2);
    }
    a.mov_mr32_sib(
        R_CAGE,
        SCR2,
        1,
        OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot),
        SCR0,
    );
}

impl X64Emitter<'_> {
    // Fall back at the original call on any miss. Resolving a replacement
    // getter in compiled code could suspend before invoking the returned method.
    pub(super) fn finish_guarded_update(&mut self, done: Label, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        // Reserve every inlined entry, including the returning wrapper.
        // A refill is not evidence against the specialization.
        let refill =
            self.alloc_deopt_stub_with_reason(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_FUEL);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_ri(SCR1, self.lir.update.as_ref().unwrap().ticks);
        a.jcc(Cc::Be, refill);
        a.jmp(miss);
        self.buf.bind(done);
    }

    pub(super) fn emit_update(&mut self, dst: ValId, obj: ValId) -> Option<Label> {
        let update = self.lir.update.as_ref()?;
        let update = if update.site == dst {
            update
        } else {
            update.other_site.as_deref().filter(|u| u.site == dst)?
        };
        if update.scan.is_some() {
            return None;
        }
        let normal = self.buf.new_label();
        let done = self.buf.new_label();
        check_entry(&mut X64Asm::new(&mut self.buf), update, normal);
        self.load_gp(SCR0, obj);
        let mut a = X64Asm::new(&mut self.buf);
        super::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, normal);
        a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_ri(SCR1, update.ticks);
        a.jcc(Cc::Be, normal);
        a.emit_pinned_update(&update.bytes);
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, normal);
        a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR1, update.ticks);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
        if let Some(slot) = update.result_slot {
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR3,
                1,
                OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot),
            );
            self.emit_unpack_sv_scr0();
        } else if update.forwarded {
            // The guarded store keeps the compressed receiver in SCR3.
            a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR3);
        } else {
            a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        }
        self.store_gp(dst, SCR0);
        X64Asm::new(&mut self.buf).jmp(done);
        self.buf.bind(normal);
        Some(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_jit::install_runtime_jit;
    use ibex_vm::{RunOutcome, VmConfig};
    use std::{
        cell::Cell,
        rc::Rc,
        sync::{Arc, Mutex},
    };

    pub(super) const SOURCE: &str = r#"
var modes = { active: 1 };
function Base() {}
Base.prototype.source = function() { return this.mode == modes.active ? this.a : this.b; };
Base.prototype.dest = function() { return this.mode == modes.active ? this.b : this.a; };
function Link(a,b) { this.a=a;this.b=b;this.mode=1; }
Link.prototype = Object.create(Base.prototype);
Link.prototype.move = function() { this.dest().n=this.source().n; };
function Nil(){}
Nil.prototype.move=function(){};
function Bag(a){this.a=a;}
Bag.prototype.count=function(){return this.a.length;};
Bag.prototype.item=function(i){return this.a[i];};
function Walker(items){this.bag=new Bag(items);}
Walker.prototype.size=function(){return this.bag.count();};
Walker.prototype.get=function(i){return this.bag.item(i);};
Walker.prototype.run=function(){
  for(var i=0;i<this.size();++i) this.get(i).move();
};
var x={n:8},y={n:-1},link=new Link(x,y),plan=new Walker([new Nil(),link,link,link]);
for(var i=0;i<36;i++) link.move();
for(var i=0;i<80;i++) {
 x.n=i;plan.run();if(y.n!==i)throw 'wrong';
}
"#;

    fn run(tail: &str, step: u64, jit: bool, overflow: bool) -> (String, Vec<u64>) {
        run_source(SOURCE, tail, step, jit, overflow, "IBEX_JIT_NO_INLINE_UPDATE")
    }

    pub(super) fn run_source(
        source: &str,
        tail: &str,
        step: u64,
        jit: bool,
        overflow: bool,
        disable: &'static str,
    ) -> (String, Vec<u64>) {
        // A larger script moves the selector's global binding into overflow storage.
        let prefix: String = (0..if overflow { 70 } else { 0 })
            .map(|n| format!("var pad{n}={n};"))
            .collect();
        let code = ibex_compile::compile_source(
            &format!("{prefix}{source}{tail}"),
            &ibex_compile::CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        let lines = Arc::new(Mutex::new(String::new()));
        let log = lines.clone();
        vm.print_sink = Some(Box::new(move |s| log.lock().unwrap().push_str(s)));
        let matched = Rc::new(Cell::new(false));
        // Stress both tiers equally. The larger grant admits list transfers (>7).
        if matches!(step, 7 | 101) {
            vm.heap.gc_stress = true;
            vm.state.gc_stress = 1;
        }
        if jit {
            install_runtime_jit(
                &mut vm,
                CompileConfig {
                    verify_always: true,
                    clobber_dead: true,
                    // Each tiny indexed fixture needs a published wrapper to reach the nested update.
                    build: crate::BuildConfig {
                        skip_profitability: matches!(disable, "IBEX_JIT_NO_INLINE_FILL" | "IBEX_JIT_NO_WALK_CHILD"),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                4,
            );
            let mut hook = vm.jit_compile_hook.take().unwrap();
            let found = matched.clone();
            let require_receiver = disable == "IBEX_JIT_NO_FORWARD_UPDATE";
            let require_pair = disable == "IBEX_JIT_NO_COUNTED_UPDATE";
            let require_conditional = disable == "IBEX_JIT_NO_CONDITIONAL_UPDATE";
            vm.jit_compile_hook = Some(Box::new(move |vm, module, id| {
                let entry = hook(vm, module, id)?;
                let feedback = FeedbackSnapshot::capture_live(vm, module, id);
                let view = vm.modules[module as usize].view();
                let mut config = CompileConfig::default();
                let meta = view.function_meta(id)?;
                let ops = decode_all(view.function_code(&meta)?).ok()?;
                config.build.guard_bit_calls = candidate(vm, module, id, &ops);
                config.build.skip_profitability = config.build.guard_bit_calls;
                let Ok((hir, lir, _)) = crate::compile_with_vm(&view, id, &feedback, config, Some((vm, module)))
                else {
                    return Some(entry);
                };
                if matches!(disable, "IBEX_JIT_NO_BATCH_CHAIN" | "IBEX_JIT_NO_STABLE_SCAN") {
                    found.set(found.get() || lir.repeated.is_some());
                } else if disable == "IBEX_JIT_NO_INDEXED_SELECT" {
                    found.set(found.get() || lir.indexed_select.is_some());
                } else if require_conditional || disable == "IBEX_JIT_NO_INDEXED_UPDATE" {
                    let indexed = lir.conditional.as_ref().and_then(|p| p.indexed.as_ref());
                    found.set(found.get() || if require_conditional { lir.conditional.is_some() && indexed.is_none() } else { indexed.is_some_and(|p| p.links_pair()) });
                } else if disable == "IBEX_JIT_NO_LEAF_HOLDERS" {
                    let d = lir.forward.as_ref().and_then(|p| p.dispatch);
                    found.set(found.get() || d.is_some_and(|d| d.bounds.has_holders()));
                } else if matches!(disable, "IBEX_JIT_NO_WALK_ROOM" | "IBEX_JIT_NO_LEAF_REENTER") {
                    let d = lir.forward.as_ref().and_then(|p| p.dispatch);
                    found.set(found.get() || d.is_some_and(|d| if disable == "IBEX_JIT_NO_WALK_ROOM" { d.reserved() } else { d.reenters() }));
                } else if matches!(disable, "IBEX_JIT_NO_WALK_TABLE" | "IBEX_JIT_NO_WALK_CHILD") {
                    let d = lir.forward.as_ref().and_then(|p| p.dispatch);
                    found.set(found.get() || d.is_some_and(|d| d.elements(0).is_some() && (disable == "IBEX_JIT_NO_WALK_TABLE" || d.child_slots(0).is_some())));
                } else if disable == "IBEX_JIT_NO_WALK_DISPATCH" {
                    found.set(found.get() || lir.forward.as_ref().is_some_and(|p| p.dispatch.is_some()));
                } else if disable == "IBEX_JIT_NO_WALK_CALL" {
                    found.set(found.get() || lir.forward.as_ref().is_some_and(|p| p.walk_cache.is_some()));
                } else if matches!(disable, "IBEX_JIT_NO_FORWARD_LEAVES" | "IBEX_JIT_NO_PENDING_LEAVES" | "IBEX_JIT_NO_LEAF_RECHECK" | "IBEX_JIT_NO_INLINE_FILL") {
                    let selected = lir.forward.as_ref().is_some_and(|p| {
                        p.leaves.iter().flatten().any(|leaf| leaf.expected(disable))
                    });
                    found.set(found.get() || selected);
                } else if disable.starts_with("IBEX_JIT_NO_PACKED_") {
                    found.set(found.get() || predicate::selected(&hir, &lir, disable == "IBEX_JIT_NO_PACKED_WALK"));
                } else if let Some(update) = &lir.update
                    && scan::expected(update.scan.as_ref(), disable)
                    && (!require_receiver || update.forwarded)
                    && (!require_pair
                        || update.other_site.as_ref().is_some_and(|other| {
                            other.site != update.site
                                && (update.result_slot.is_some() || other.result_slot.is_some())
                        }))
                {
                    found.set(true);
                }
                Some(entry)
            }));
        }
        let mut outcome = vm.run_module_stepped(code).unwrap();
        let mut pauses = vec![];
        while matches!(outcome, RunOutcome::OutOfFuel) {
            pauses.push(vm.fuel_spent());
            assert!(pauses.len() < 10000);
            outcome = vm.resume_with_fuel(step).unwrap();
        }
        assert!(
            matches!(outcome, RunOutcome::Completed(_)),
            "unexpected completion"
        );
        let parent_disabled = disable == "IBEX_JIT_NO_PENDING_LEAVES"
            && ["COUNTED_UPDATE", "FORWARD_FIELDS", "FORWARD_LEAVES"].iter()
                .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some());
        if jit && step == u64::MAX && std::env::var_os(disable).is_none() && !parent_disabled {
            assert!(matched.get(), "expected specialization for {disable}");
        }
        pauses.push(vm.fuel_spent());
        (lines.lock().unwrap().clone(), pauses)
    }

    #[test]
    fn packed_comparisons_preserve_signed_tests_and_method_exits() {
        let src = r#"
          var mask = -2, limit = 8, hits = 0;
          function Item(next, x) {
              this.next=next; this.key=x; this.x=x; this.mask=mask; this.limit=limit;
          }
          Item.prototype.test = function() { return CONDITION; };
          Item.prototype.visit = function() { hits++; return this.next; };
          function List(head) { this.head=head; this.item=null; this.key=0; }
          List.prototype.walk = function() {
              this.item=this.head;
              while(this.item!=null) {
                  if(this.item.test()) this.item=this.item.next;
                  else {
                      this.key=this.item.key;
                      this.item=this.item.visit();
                  }
              }
          };
          var head=null;
          for(var j=-4; j<10; j++)head=new Item(head,j);
          var list=new List(head);
          for(var i=0; i<20; i++)list.walk();
          print(hits,list.key);
        "#;
        for condition in [
            "(this.x & mask) != 0 || this.x == limit",
            "(this.x & this.mask) == 0 && this.x != this.limit",
        ] {
            let code = src.replace("CONDITION", condition);
            for setup in [
                "mask=head.mask=-268435456;limit=head.limit=head.x=268435455;",
                "limit=head.limit={valueOf(){print('once');return 2}};mask=head.mask=0;",
                "head.x=0.25;",
                "Object.defineProperty(head,'x',{get(){print('read');return 2}});",
                "Item.prototype.test=function(){return false};",
            ] {
                let tail = format!("{setup} list.walk(); print(hits,list.key);");
                for step in [2, 7, 23, u64::MAX] {
                    let check =
                        |jit| run_source(&code, &tail, step, jit, true, "IBEX_JIT_NO_PACKED_TESTS");
                    assert_eq!(
                        check(true),
                        check(false),
                        "{condition} {setup}, step={step}"
                    );
                }
            }
        }
    }

    #[test]
    fn mixed_updates_recheck_operands_and_charge_only_completed_entries() {
        let source = SOURCE[..SOURCE.find("var x=").unwrap()].to_owned()
            + r#"
            function Scale(a,b) { this.a=a;this.b=b;this.mode=1;this.k={n:2};this.c={n:1}; }
            Scale.prototype.move = function() {
                if (this.mode == modes.active) this.b.n = this.a.n * this.k.n + this.c.n;
                else this.a.n = (this.b.n - this.c.n) / this.k.n;
            };
            var x={n:4},y={n:-1},z={n:1},link=new Link(x,y),scale=new Scale(y,z);
            var items=[link,scale,link,scale],plan=new Walker(items);
            for (var i=0;i<32;i++) { link.move(); scale.move(); }
            for (var j=0;j<20;j++) { x.n=j+1;plan.run();if(z.n!==2*x.n+1) throw "bad"; }
        "#;
        for tail in [
            "x.n=9;plan.bag.a=[link,new Scale(x,y),new Link(y,z)];plan.run();print(y.n,z.n);",
            "x.n=134217728; plan.run();print(z.n);x.n=-268435456;plan.run();print(z.n);",
            "x.n=268435455;scale.k.n=1;plan.run();print(z.n);scale.mode=0;plan.run();print(y.n);",
            "x.n=0;scale.k.n=-2;scale.c.n=-0;plan.run();print(Object.is(z.n,-0));",
            "scale.k.n={valueOf(){print('coerce');return 2}};plan.run();print(z.n);",
            "Object.defineProperty(z,'n',{set(v){print('set',v)}});plan.run();",
            "Object.freeze(z);x.n=1;try{plan.run()}catch(e){print(e.name)}print(y.n,z.n);",
            "Scale.prototype.move=function(){print('replace')};plan.run();",
        ] {
            for step in [1, 7, 23, u64::MAX] {
                let check =
                    |jit| run_source(&source, tail, step, jit, false, "IBEX_JIT_NO_SECOND_UPDATE");
                assert_eq!(check(true), check(false), "{tail}, step={step}");
            }
        }
    }

    #[test]
    fn bit_updates_check_live_fields_methods_and_fuel_before_writing() {
        let source = r#"
            var mask = -7;
            function Item() { this.flag = 1; }
            Item.prototype.set = function() { this.flag = this.flag OP mask; };
            function Box() { this.item = new Item(); }
            Box.prototype.mark = function() { this.item.set(); return this.item; };
            var box = new Box();
            for(var i=0;i<48;i++){
                var before = box.item;
                before.flag = i%2 ? -268435456 : 268435455;
                mask = i - 12;
                var expected = before.flag OP mask;
                if(box.mark() !== before || before.flag !== expected) throw "wrong flag";
            }
        "#;
        for (op, overflow) in [("&", false), ("|", true), ("^", false)] {
            let code = source.replace(" OP ", op);
            for tail in [
                "mask=1<<30;box.mark();print(box.item.flag);",
                "mask={valueOf(){print('coerce');return 2}};box.mark();print(box.item.flag);",
                "Object.defineProperty(Item.prototype,'set',{get(){print('lookup');return function(){this.flag=21}}});box.mark();print(box.item.flag);",
                "Object.defineProperty(box.item,'flag',{get(){print('get');return 3}, set(v){print(v);throw 'stop'}});try{box.mark()}catch(e){print(e)}",
                "Object.freeze(box.item);try{box.mark()}catch(e){print(e.name)}print(box.item.flag);",
            ] {
                for step in [1, 2, 7, u64::MAX] {
                    let check = |jit| {
                        run_source(&code, tail, step, jit, overflow, "IBEX_JIT_NO_INLINE_BITS")
                    };
                    assert_eq!(check(true), check(false), "{op}, {tail}, step={step}");
                }
            }
        }
    }

    #[test]
    fn returning_an_updated_child_preserves_identity_and_replays_both_calls() {
        let source = r#"
            var mask = 8;
            function Item() { this.flag = 0; }
            Item.prototype.mark = function() { this.flag = this.flag | mask; };
            function Box() { this.item = new Item(); }
            Box.prototype.mark = function() { this.item.mark(); return this.item; };
            function Client() { this.box = new Box(); this.calls = 0; }
            Client.prototype.run = function() {
                this.calls++;
                return this.box.mark();
            };
            var c = new Client(), b = c.box;
            for(var i=0; i<60; i++) {
                mask = 1 << (i % 12);
                b.item.flag = i;
                if (c.run() !== b.item || b.item.flag !== (i | mask)) throw i;
            }
        "#;
        for tail in [
            "b.item=new Item();print(c.run()===b.item,b.item.flag,c.calls);",
            "mask={valueOf(){b.item=new Item();return 5}};print(c.run()===b.item,b.item.flag,c.calls);",
            "Object.defineProperty(b,'item',{get(){print('get');return new Item()}});print(c.run().flag,c.calls);",
            "Item.prototype.mark=function(){b.item=null};print(c.run(),c.calls);",
            "Object.defineProperty(Box.prototype,'mark',{get(){print('outer');throw 7}});try{c.run()}catch(e){print(e,c.calls)}",
            "Object.freeze(b.item);try{print(c.run().flag)}catch(e){print(e.name)}print(c.calls);",
        ] {
            for step in [1, 2, 3, 7, u64::MAX] {
                let check =
                    |jit| run_source(source, tail, step, jit, true, "IBEX_JIT_NO_FORWARD_UPDATE");
                assert_eq!(check(true), check(false), "{tail}, step={step}");
            }
        }
    }

    #[test]
    fn guarded_counter_and_child_updates_replay_before_the_first_write() {
        let source = r#"
            var mask = 8;
            function Item() { this.flag = 0; this.key = {}; }
            Item.prototype.flip = function() { this.flag = this.flag ^ mask; };
            function Box() { this.item = new Item(); this.count = 0; }
            Box.prototype.peek = function() { this.item.flip(); return this.item; };
            Box.prototype.take = function() { this.count STEP; this.item.flip(); return this.item.key; };
            function Client() { this.box = new Box(); this.calls = 0; }
            Client.prototype.run = function(peek) {
                this.calls++;
                if (peek) return this.box.peek();
                return this.box.take();
            };
            var c = new Client(), b = c.box;
            for(var i=0; i<36; i++) {
                b.item.flag = i;
                if (c.run(true) !== b.item || b.item.flag !== (i ^ mask)) throw i;
                if (c.run(false) !== b.item.key || b.item.flag !== i) throw i;
            }
        "#;
        for (step, limit) in [("++", 268435455), ("--", -268435456)] {
            let code = source.replace("STEP", step);
            for setup in [
                "b.count=LIMIT;",
                "b.item.key=3.25;",
                "mask={valueOf(){print(b.count);return 9}};",
                "b.count={valueOf(){print('once');return -2}};",
                "Object.defineProperty(b.item,'key',{get(){print(b.count,this.flag);return 7}});",
                "Item.prototype.flip=function(){print(b.count);throw 7};",
                "Object.freeze(b.item);",
                "Object.freeze(b);",
            ] {
                let setup = setup.replace("LIMIT", &limit.to_string());
                let tail = format!(
                    "{setup}try{{print(c.run(false))}}catch(e){{print(e)}}print(b.count,b.item.flag,c.calls);"
                );
                for fuel in [1, 2, 3, 7, u64::MAX] {
                    let check = |jit| {
                        run_source(&code, &tail, fuel, jit, true, "IBEX_JIT_NO_COUNTED_UPDATE")
                    };
                    assert_eq!(check(true), check(false), "{step} {setup}, fuel={fuel}");
                }
            }
        }
    }

    #[test]
    fn selector_checks_capacity_before_using_an_overflow_index() {
        // Both layouts have the same keys, order and shape. A different
        // inline capacity moves active, leaving both overflow indices valid.
        let setup = "modes.f0=1;modes.f1=1;modes.f2=1;modes.f3=1;modes.f4=1;modes.f5=1;modes.f6=1;";
        let extra = "modes.g0=1;modes.g1=1;modes.g2=1;modes.g3=1;modes.g4=1;modes.g5=1;";
        let src = SOURCE.replace(
            "var modes = { active: 1 };",
            &format!("var modes={{}};{setup}modes.active=1;{extra}"),
        );
        let tail = format!(
            "modes={{f0:1,f1:1,f2:1,f3:1,f4:1,f5:1}};{setup}modes.active=0;{extra}
             y.n=99;x.n=10;plan.run();print(x.n,y.n);"
        );
        let expected = run_source(
            &src,
            &tail,
            u64::MAX,
            false,
            false,
            "IBEX_JIT_NO_INLINE_UPDATE",
        );
        assert_eq!(
            run_source(
                &src,
                &tail,
                u64::MAX,
                true,
                false,
                "IBEX_JIT_NO_INLINE_UPDATE"
            ),
            expected
        );
    }

    #[test]
    fn stale_method_holder_is_resolved_from_the_live_chain() {
        let src = r#"
            function Box(){}
            const base = {};
            for (let i=0;i<16;++i) base["pad"+i] = i;
            base.pick = function original(){ return 1; };
            Box.prototype = Object.create(base);
            function read(obj){return obj.pick();}
            const box = new Box();
            for(let i=0;i<32;++i) if(read(box)!==1) throw "bad warmup";
        "#;
        for (change, expected) in [
            ("", Some(("original", true, 0))),
            (
                "Box.prototype.pick=function replacement(){return 2;};",
                Some(("replacement", false, 1)),
            ),
            (
                "Object.defineProperty(base,'pick',{get(){throw 1;}});",
                None,
            ),
            (
                "Object.setPrototypeOf(Box.prototype,new Proxy(base,{get(){throw 2;}}));",
                None,
            ),
            ("delete base.pick;", None),
        ] {
            let code = ibex_compile::compile_source(
                &format!("{src}{change}"),
                &ibex_compile::CompileOptions {
                    is_script: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                ..Default::default()
            })
            .unwrap();
            vm.run_module(code).unwrap();
            let m = &mut vm.modules[0];
            let view = m.view();
            let id = (0..m.ics_storage.len() as u32)
                .find(|&id| {
                    let meta = view.function_meta(id).unwrap();
                    view.string_entry(meta.name_str)
                        .is_some_and(|s| s.raw == b"read")
                })
                .unwrap();
            let meta = view.function_meta(id).unwrap();
            let body = decode_all(view.function_code(&meta).unwrap()).unwrap();
            // Simulate movement and discard both stale pieces of location data.
            vm.shapes.bump_gc_proto_epoch();
            let entry = &mut m.ics_storage[id as usize][0].entries[0];
            assert_ne!(entry.shape_id, 0);
            entry.aux_u32 = 0;
            entry.slot = u32::MAX;
            assert!(
                !FeedbackSnapshot::capture_live(&vm, 0, id)
                    .ic_hints
                    .contains_key(&0)
            );
            let snap = FeedbackSnapshot::capture_with_body(&vm, 0, id, None, &body);
            let view = vm.modules[0].view();
            let actual = snap.ic_hints.get(&0).map(|hint| {
                let &IcHint::ProtoJsMethod {
                    fn_id,
                    holder_is_overflow,
                    proto_hops,
                    ..
                } = hint
                else {
                    panic!("unexpected hint {hint:?}");
                };
                let meta = view.function_meta(fn_id).unwrap();
                let name =
                    std::str::from_utf8(view.string_entry(meta.name_str).unwrap().raw).unwrap();
                (name, holder_is_overflow, proto_hops)
            });
            let enabled = std::env::var_os("IBEX_JIT_NO_REFRESH_UPDATE").is_none();
            assert_eq!(actual, expected.filter(|_| enabled), "{change}");
            let entry = vm.modules[0].ics_storage[id as usize][0].entries[0];
            assert_eq!((entry.aux_u32, entry.slot), (0, u32::MAX));
        }
    }

    #[test]
    fn selector_reads_the_live_global_overflow_slot() {
        let tail = "modes={active:0};y.n=99;plan.run();print(x.n);";
        for step in [7, u64::MAX] {
            assert_eq!(run(tail, step, true, true), run(tail, step, false, true));
        }
    }

    #[test]
    fn update_scan_resumes_at_first_unfinished_item() {
        let tail = r#"
          var z={n:0}, onward=new Link(y,z), log=[];
          var change={move:function(){
            log.push(z.n);
            plan.bag.a=[link,link,link,onward];
            y.n=42;
          }};
          x.n=11;
          plan.bag.a=[link,onward,change,link,link];
          plan.run();print(log.join(),y.n,z.n);
          plan.bag.a=[link,onward,null,link];
          x.n=27;
          try{plan.run()}catch(e){print(e.name,z.n)}
          plan.bag.a=[];
          plan.run();print(y.n,z.n);
        "#;
        for step in [7, 8, 9, 17, 127, u64::MAX] {
            let check = |jit| run_source(SOURCE, tail, step, jit, false, "IBEX_JIT_NO_UPDATE_SCAN");
            assert_eq!(check(true), check(false), "step={step}");
        }
    }

    #[test]
    fn polymorphic_update_falls_back_before_charging_or_writing() {
        for tail in [
            "link.mode=0;y.n=12;plan.run();print(x.n);modes.active=0;x.n=-0;plan.run();print(1/y.n);",
            "modes.active={valueOf(){print('coerce');return 1;}};x.n=90;plan.run();print(y.n);",
            "Object.defineProperty(x,'n',{get(){print('read');return -8;}});plan.run();print(y.n);",
            "Object.defineProperty(y,'n',{set(v){print(v);throw 'stop';}});try{plan.run()}catch(e){print(e)}",
            "Object.freeze(y);x.n=40;try{plan.run()}catch(e){print(e.name)}print(y.n);",
            "Object.defineProperty(Link.prototype,'move',{value:function(){this.b.n=-33;}});plan.run();print(y.n);",
            "Base.prototype.source=function(){print('changed');return {n:101}};plan.run();print(y.n);",
        ] {
            for step in [1, 7, 97, u64::MAX] {
                assert_eq!(
                    run(tail, step, true, false),
                    run(tail, step, false, false),
                    "{tail} at {step}"
                );
            }
        }
    }
}
