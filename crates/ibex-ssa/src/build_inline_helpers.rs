//! Dead `GetById` elision & eligibility analysis helpers split out of `build_inline_cfg.rs`
//! so every module stays comfortably under the 1,500-line structural cap (`rules/RULES.md`).

use crate::abi::VAL_ETAG_UNDEFINED;
use crate::build_calls::{ensure_tagged, unbox_f64, unbox_index};
use crate::hir::{BlockId, CmpOp, HirFunction, HirOp, NumBinOp, Terminator, ValId, ValueType};
use crate::snapshot::{FeedbackSnapshot, IcHint};
use ibex_bc::decode::{DecodedOp, decode_all};
use ibex_bc::format::ModuleView;
use std::collections::BTreeSet;

// @ref LLP 0032.009#15 — a postfix conversion must preserve -0 exactly.
// Keep the nonzero constant before the guard as in LoadOne + BigIntStep.
// On a non-number resume before ToNumeric can invoke user code.
pub(crate) fn inc_dec(
    hir: &mut HirFunction, bb: BlockId, pc: u32, old: ValId, delta: i8, deopt: u32,
) -> ValId {
    use crate::hir::Repr;
    let step = (delta != 0).then(|| {
        hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64(f64::from(delta).to_bits()))
    });
    let a = match hir.val_ty(old).repr {
        Repr::F64 | Repr::I32 => unbox_f64(hir, bb, pc, old, deopt),
        _ => {
            let val = ensure_tagged(hir, bb, pc, old);
            hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::GuardNum { val, deopt })
        }
    };
    let Some(b) = step else { return a };
    hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Add, a, b })
}

// @ref LLP 0032.003#2.1 — two calls on this, each followed by a read on this.
// The observed receiver and method are guarded separately after each update.
pub(crate) fn repeated_methods(code: &[ibex_bc::decode::DecodedInst]) -> bool {
    use DecodedOp::*;
    let Some(LoadThis(this)) = code.first().map(|d| d.op) else { return false };
    code.len() <= 48 && matches!(code.get(1).map(|d| d.op), Some(CallProp1 { .. }))
        && !code.iter().any(|d| d.op.jump_target().is_some_and(|t| t <= d.pc))
        && code.windows(2).filter(|p| matches!(
            (p[0].op, p[1].op),
            (CallProp1 { obj, .. }, CallProp0 { obj: next, .. }) if obj == this && obj == next
        )).nth(1).is_some()
        && std::env::var_os("IBEX_JIT_NO_REPEATED_METHOD").is_none()
}

// Only promote a typed store if a guarded field supplies its object in
// this block. A branch to a later block cannot bypass that field load.
pub(crate) fn stores_arguments_to_typed_fields(
    blocks: &[Vec<ibex_bc::decode::DecodedInst>],
    snap: &FeedbackSnapshot,
    fn_id: u32,
    recv_shape_id: u32,
    recv: u8,
    params: usize,
) -> bool {
    let mut store = false;
    for block in blocks {
        let mut field = None;
        for inst in block {
            match inst.op {
                DecodedOp::LoadThis(_) if inst.pc == 0 => {}
                DecodedOp::GetById { dst, obj, ic, .. }
                    if obj == recv
                        && dst != recv
                        && dst as usize >= params
                        && let Some(IcHint::MonoOwnInline { shape_id, slot }) =
                            snap.callee_ic_hints.get(&(fn_id, ic))
                        && *shape_id == recv_shape_id
                        && snap.this_slot_ta_kinds.contains_key(slot) =>
                {
                    field = Some(dst)
                }
                DecodedOp::PutByVal { obj, key, val }
                    if field == Some(obj) && (key as usize) < params && (val as usize) < params =>
                {
                    store = true
                }
                DecodedOp::JStrictEqI8 { .. }
                | DecodedOp::JStrictNeqI8 { .. }
                | DecodedOp::RetUndef => {}
                _ => return false,
            }
        }
    }
    store
}

/// If an inlined `ProtoMethod` call came from `GetById(this, atom, ic) + Call(callee, this, ...)`,
/// and the `GetById` is ONLY used by this call (with no intervening writes and no earlier/other
/// live deopt references), mark it dead and redirect `site_deopt` (and intermediate pure deopts)
/// back to the `GetById`'s own `DeoptState`!
pub(crate) fn try_elide_dead_proto_get_by_id(
    hir: &mut HirFunction,
    caller_bb: BlockId,
    get_val: ValId,
    call_pc: u32,
    site_deopt: u32,
) {
    let giid = hir.val_to_inst[get_val.0 as usize];
    let Some(gpos) = hir.blocks[caller_bb.0 as usize]
        .insts
        .iter()
        .position(|&x| x == giid)
    else {
        return;
    };
    for &mid_id in &hir.blocks[caller_bb.0 as usize].insts[gpos + 1..] {
        let m = &hir.insts[mid_id.0 as usize];
        if !m.dead
            && (m.op.effect().has(crate::hir::Effect::WRITE_OBJ)
                || m.op.effect().has(crate::hir::Effect::WRITE_ARR)
                || m.op.effect().has(crate::hir::Effect::WRITE_UPVAL)
                || m.op.effect().has(crate::hir::Effect::WRITE_GLOBAL)
                || m.op.effect().has(crate::hir::Effect::MAY_THROW)
                || m.op.effect().has(crate::hir::Effect::MAY_GC)
                || m.op.effect().has(crate::hir::Effect::CONTROL))
        {
            return;
        }
    }
    for j in 0..hir.insts.len() {
        if !hir.insts[j].dead {
            let mut hit = false;
            hir.insts[j].op.for_each_use(|u| {
                if u == get_val {
                    hit = true;
                }
            });
            if hit {
                return;
            }
        }
    }
    for b in &hir.blocks {
        match &b.term {
            Terminator::Return(v) if *v == get_val => return,
            Terminator::Jump { args, .. } if args.contains(&get_val) => return,
            Terminator::Branch {
                cond,
                then_args,
                else_args,
                ..
            } if *cond == get_val || then_args.contains(&get_val) || else_args.contains(&get_val) => {
                return;
            }
            _ => {}
        }
    }
    let mid_deopts: BTreeSet<u32> = hir.blocks[caller_bb.0 as usize].insts[gpos + 1..]
        .iter()
        .filter_map(|&mid_id| {
            let m = &hir.insts[mid_id.0 as usize];
            if !m.dead {
                crate::rules::inst_deopt_id(&m.op)
            } else {
                None
            }
        })
        .collect();
    let mut live_deopts: BTreeSet<u32> = BTreeSet::new();
    for inst in &hir.insts {
        if !inst.dead
            && let Some(did) = crate::rules::inst_deopt_id(&inst.op)
        {
            live_deopts.insert(did);
        }
    }
    for b in &hir.blocks {
        if let Terminator::Deopt { deopt } = b.term {
            live_deopts.insert(deopt);
        }
    }
    // A later exit may still need the old function even after its last
    // ordinary use. Only the call and the replayed arguments can be remapped.
    let g_deopt_ok = live_deopts.into_iter().all(|di| {
        di == site_deopt
            || mid_deopts.contains(&di)
            || !hir.deopts[di as usize]
                .reg_map
                .iter()
                .any(|&(_, v)| v == get_val)
    });
    if !g_deopt_ok {
        return;
    }
    if let HirOp::GetById { deopt: gdeopt, .. } = hir.insts[giid.0 as usize].op {
        hir.insts[giid.0 as usize].dead = true;
        let gstate = hir.deopts[gdeopt as usize].clone();
        hir.deopts[site_deopt as usize] = gstate.clone();
        for md in mid_deopts {
            hir.deopts[md as usize] = gstate.clone();
        }
        for (di, d) in hir.deopts.iter_mut().enumerate() {
            if di as u32 != site_deopt && d.bc_pc > call_pc {
                d.reg_map.retain(|&(_, v)| v != get_val);
            }
        }
    }
}

/// Check if a callee `BlockParam` `v` receives `recv_val` on all incoming edges.
pub(crate) fn is_callee_recv_param(hir: &HirFunction, v: ValId, recv_val: ValId) -> bool {
    let HirOp::BlockParam { block, .. } = hir.inst(v).op else {
        return false;
    };
    let Some(pi) = hir.blocks[block.0 as usize]
        .params
        .iter()
        .position(|&p| p == v)
    else {
        return false;
    };
    let mut saw_edge = false;
    for b in &hir.blocks {
        let mut check = |tgt: BlockId, args: &[ValId]| -> bool {
            if tgt == block && pi < args.len() {
                saw_edge = true;
                return args[pi] == recv_val;
            }
            true
        };
        match &b.term {
            Terminator::Jump { target, args, .. } if !check(*target, args) => return false,
            Terminator::Branch {
                then_bb,
                then_args,
                else_bb,
                else_args,
                ..
            } if !check(*then_bb, then_args) || !check(*else_bb, else_args) => return false,
            _ => {}
        }
    }
    saw_edge
}

// @ref LLP 0032.003#2.1 — only forward through a guarded own data slot.
// Both methods return immediately, so no user code can run before a miss.
pub(crate) fn field_result(insts: &[ibex_bc::decode::DecodedInst], snap: &FeedbackSnapshot, cfid: u32) -> Option<DecodedOp> {
    let [this, field, op, ret] = insts else { return None };
    let DecodedOp::LoadThis(r) = this.op else { return None };
    let DecodedOp::GetById { dst: value, obj, ic, .. } = field.op else { return None };
    let DecodedOp::Ret(out) = ret.op else { return None };
    if r != obj || !matches!(snap.callee_ic_hints.get(&(cfid, ic)), Some(IcHint::MonoOwnInline { .. })) {
        return None;
    }
    match op.op {
        DecodedOp::GetLength { dst, obj } | DecodedOp::GetByVal { dst, obj, .. }
        | DecodedOp::CallProp0 { dst, obj, .. } | DecodedOp::CallProp1 { dst, obj, .. }
            if dst == out && obj == value => Some(op.op),
        _ => None,
    }
}

/// Pre-check whether `try_inline_nested_proto_call` will definitely succeed for `cfid`,
/// so `is_eligible_cfg_callee` NEVER inlines an outer method that would hit an un-inlinable
/// nested call and emit an unconditional `Terminator::Deopt`!
fn is_nested_proto_callee_supported(
    outer: &[ibex_bc::decode::DecodedInst],
    outer_id: u32,
    view: &ModuleView<'_>,
    cfid: u32,
    snap: &FeedbackSnapshot,
) -> bool {
    let Some(meta) = view.function_meta(cfid) else {
        return false;
    };
    if meta.exc_count > 0 || meta.code_len == 0 || meta.code_len > 96 || meta.num_regs > 16 {
        return false;
    }
    let Some(code) = view.function_code(&meta) else {
        return false;
    };
    let Ok(insts) = decode_all(code) else {
        return false;
    };
    if matches!(field_result(&insts, snap, cfid),
        Some(DecodedOp::GetLength { .. } | DecodedOp::GetByVal { .. }))
    {
        return matches!(field_result(outer, snap, outer_id),
            Some(DecodedOp::CallProp0 { .. } | DecodedOp::CallProp1 { .. }))
            && meta.flags & (ibex_bc::FUNC_FLAG_CLASS_CTOR | ibex_bc::FUNC_FLAG_GENERATOR | ibex_bc::FUNC_FLAG_ASYNC) == 0
            && cfg!(any(target_arch = "x86_64", all(target_arch = "aarch64", unix, feature = "jit")))
            && std::env::var_os("IBEX_JIT_NO_ARRAY_ACCESSOR").is_none();
    }
    let mut cold_deopt_pc: Option<usize> = None;
    let mut skip_to_pc: Option<usize> = None;
    let mut has_store = false;
    let mut put_target: Option<(u8, u32)> = None;
    for (i, di) in insts.iter().enumerate() {
        if let Some(skip_end) = skip_to_pc {
            if di.pc < skip_end {
                continue;
            }
            skip_to_pc = None;
        }
        match di.op {
            DecodedOp::JLess { target, .. } | DecodedOp::JLessN { target, .. }
                if !has_store && cold_deopt_pc.is_none() && target > di.pc =>
            {
                let Some(next_di) = insts.get(i + 1) else {
                    return false;
                };
                let DecodedOp::Jmp { target: end_pc } = next_di.op else {
                    return false;
                };
                if target != next_di.pc + next_di.len || end_pc <= target {
                    return false;
                }
                cold_deopt_pc = Some(target);
                skip_to_pc = Some(end_pc);
            }
            DecodedOp::Add { .. }
            | DecodedOp::AddN { .. }
            | DecodedOp::IncDec { .. }
            | DecodedOp::AddI8N { .. } => {
                if has_store {
                    return false;
                }
            }
            DecodedOp::LoadThis(_)
            | DecodedOp::LoadZero(_)
            | DecodedOp::LoadI8 { .. }
            | DecodedOp::LoadI32 { .. }
            | DecodedOp::Mov { .. }
            | DecodedOp::GetByIdx { .. }
            | DecodedOp::GetByVal { .. }
            | DecodedOp::Ret(_)
            | DecodedOp::RetUndef => {}
            DecodedOp::CallBuiltin { bid, argc: 2, .. } if bid == crate::abi::C_BID_BIGINT_STEP => {
                if has_store {
                    return false;
                }
            }
            DecodedOp::GetById { ic, .. } => {
                if has_store {
                    return false;
                }
                if !matches!(
                    snap.callee_ic_hints.get(&(cfid, ic)),
                    Some(
                        IcHint::MonoOwnInline { .. }
                            | IcHint::MonoOwnOverflow { .. }
                            | IcHint::ProtoMethod { .. }
                    )
                ) {
                    return false;
                }
            }
            // @ref LLP 0032.003#2.1 — an ARM64 store exit would replay both charged calls.
            DecodedOp::PutById { obj, ic, .. } if !cfg!(all(feature = "jit", unix, target_arch = "aarch64")) => {
                match snap.callee_ic_hints.get(&(cfid, ic)) {
                    Some(&IcHint::MonoOwnInline { shape_id, .. }) => {
                        if let Some((prev_r, prev_sh)) = put_target {
                            if prev_r != obj || prev_sh != shape_id {
                                return false;
                            }
                        } else {
                            put_target = Some((obj, shape_id));
                        }
                    }
                    Some(&IcHint::MonoOwnOverflow { shape_id, .. }) => {
                        if let Some((prev_r, prev_sh)) = put_target {
                            if prev_r != obj || prev_sh != shape_id {
                                return false;
                            }
                        } else {
                            put_target = Some((obj, shape_id));
                        }
                    }
                    _ => return false,
                }
                has_store = true;
            }
            DecodedOp::CallThis1 { callee, this_r, .. } if !has_store => {
                let ok = insts.iter().any(|p| {
                    matches!(p.op, DecodedOp::GetById { dst, obj, ic, .. }
                        if dst == callee && obj == this_r
                        && matches!(
                            snap.callee_ic_hints.get(&(cfid, ic)),
                            Some(IcHint::ProtoMethod { builtin_id, .. })
                                if matches!(
                                    *builtin_id,
                                    crate::abi::BID_DATAVIEW_GET_UINT8
                                        | crate::abi::BID_DATAVIEW_GET_UINT16
                                        | crate::abi::BID_DATAVIEW_GET_FLOAT64
                                )
                        ))
                });
                if !ok {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

pub(crate) fn nested_proto_callee_has_store(view: &ModuleView<'_>, cfid: u32) -> bool {
    let Some(meta) = view.function_meta(cfid) else {
        return true;
    };
    let Some(code) = view.function_code(&meta) else {
        return true;
    };
    let Ok(insts) = decode_all(code) else {
        return true;
    };
    insts.iter().any(|d| {
        matches!(
            d.op,
            DecodedOp::PutById { .. } | DecodedOp::PutByVal { .. } | DecodedOp::PutByIdx { .. }
        )
    })
}

/// Inline a straight-line nested `ProtoJsMethod` call inside a CFG-inlined callee
/// (e.g. `readHeadByte -> this.readU8()` or `writeU8 -> this.ensureBufferSizeToWrite(1)`!).
/// Emits into `bb` (only handles straight-line or single cold-deopt-branch callees so nested CFG
/// stays linear and fast without recursive block splitting!).
#[allow(clippy::too_many_arguments)]
pub(crate) fn try_inline_nested_proto_call(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    snap: &FeedbackSnapshot,
    bb: BlockId,
    pc: u32,
    deopt: u32,
    recv: ValId,
    recv_shape_id: u32,
    proto_mutation_epoch: u32,
    cfid: u32,
    args: &[ValId],
) -> Option<ValId> {
    let meta = view.function_meta(cfid)?;
    if meta.exc_count > 0 || meta.code_len == 0 || meta.code_len > 96 || meta.num_regs > 16 {
        return None;
    }
    let code = view.function_code(&meta)?;
    let insts = decode_all(code).ok()?;
    let nregs = meta.num_regs as usize;
    let mut cold_deopt_pc: Option<usize> = None;
    let mut skip_to_pc: Option<usize> = None;
    let mut has_store = false;
    for (i, di) in insts.iter().enumerate() {
        if let Some(skip_end) = skip_to_pc {
            if di.pc < skip_end {
                continue;
            }
            skip_to_pc = None;
        }
        match di.op {
            DecodedOp::JLess { target, .. } | DecodedOp::JLessN { target, .. }
                if !has_store && cold_deopt_pc.is_none() && target > di.pc =>
            {
                let next_di = insts.get(i + 1)?;
                let DecodedOp::Jmp { target: end_pc } = next_di.op else {
                    return None;
                };
                if target != next_di.pc + next_di.len || end_pc <= target {
                    return None;
                }
                cold_deopt_pc = Some(target);
                skip_to_pc = Some(end_pc);
            }
            DecodedOp::IncDec { .. } if !has_store => {}
            DecodedOp::GetLength { .. } if field_result(&insts, snap, cfid).is_some() => {}
            DecodedOp::LoadThis(_)
            | DecodedOp::LoadZero(_)
            | DecodedOp::LoadI8 { .. }
            | DecodedOp::LoadI32 { .. }
            | DecodedOp::Mov { .. }
            | DecodedOp::Add { .. }
            | DecodedOp::AddN { .. }
            | DecodedOp::AddI8N { .. }
            | DecodedOp::Ret(_)
            | DecodedOp::RetUndef => {}
            DecodedOp::CallBuiltin { bid, argc: 2, .. } if bid == crate::abi::C_BID_BIGINT_STEP => {}
            DecodedOp::GetById { ic, .. } => {
                if !matches!(
                    snap.callee_ic_hints.get(&(cfid, ic)),
                    Some(
                        IcHint::MonoOwnInline { .. }
                            | IcHint::MonoOwnOverflow { .. }
                            | IcHint::ProtoMethod { .. }
                    )
                ) {
                    return None;
                }
            }
            DecodedOp::GetByIdx { .. } | DecodedOp::GetByVal { .. } => {}
            DecodedOp::PutById { ic, .. } => {
                if !matches!(
                    snap.callee_ic_hints.get(&(cfid, ic)),
                    Some(IcHint::MonoOwnInline { .. } | IcHint::MonoOwnOverflow { .. })
                ) {
                    return None;
                }
                has_store = true;
            }
            DecodedOp::CallThis1 { callee, this_r, .. } if !has_store => {
                let ok = insts.iter().any(|p| {
                    matches!(p.op, DecodedOp::GetById { dst, obj, ic, .. }
                        if dst == callee && obj == this_r
                        && matches!(
                            snap.callee_ic_hints.get(&(cfid, ic)),
                            Some(IcHint::ProtoMethod { builtin_id, .. })
                                if matches!(
                                    *builtin_id,
                                    crate::abi::BID_DATAVIEW_GET_UINT8
                                        | crate::abi::BID_DATAVIEW_GET_UINT16
                                        | crate::abi::BID_DATAVIEW_GET_FLOAT64
                                )
                        ))
                });
                if !ok {
                    return None;
                }
            }
            _ => return None,
        }
    }

    let max_cap = insts
        .iter()
        .filter_map(|d| match d.op {
            DecodedOp::GetById { ic, .. } | DecodedOp::PutById { ic, .. } => {
                if let Some(&IcHint::MonoOwnInline { shape_id, slot }) =
                    snap.callee_ic_hints.get(&(cfid, ic))
                    && shape_id == recv_shape_id
                {
                    Some(slot + 1)
                } else {
                    None
                }
            }
            _ => None,
        })
        .max()
        .unwrap_or(0);
    hir.emit(
        bb,
        pc,
        ValueType::VOID,
        HirOp::GuardProtoEpoch {
            expected: proto_mutation_epoch,
            deopt,
        },
    );
    let grecv = hir.emit(
        bb,
        pc,
        ValueType {
            shape_id: recv_shape_id,
            ..ValueType::TAGGED_OBJECT
        },
        HirOp::GuardObjShape {
            val: recv,
            shape_id: recv_shape_id,
            min_inline_cap: max_cap,
            deopt,
        },
    );
    // Defer `ChargeCallFuel { count: 2 }` (outer + nested call!) until immediately before the
    // first side-effecting store in the nested callee (or just before returning on store-free
    // paths) so ZERO fuel is ever decremented if any inner guard (`GuardObjShape`, `DataViewGet*`,
    // `GuardNum`, `GuardBounds`, `LoadObjOverflowSlot`) deopts back to caller `call_pc`!
    let mut charged_fuel = false;

    let undef = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_UNDEFINED));
    let mut regs = vec![undef; nregs];
    for (i, &av) in args.iter().enumerate() {
        if i < nregs {
            regs[i] = av;
        }
    }
    let mut reg_dv: Vec<Option<(u8, u32, u32)>> = vec![None; nregs];
    // Pre-compute max inline slot written to any non-`this` target register so we emit ONE
    // `GuardObjShape(target, shape_id, max_slot + 1)` BEFORE the first store (`StoreObjSlot`)!
    let mut max_put_cap_by_reg: [u16; 16] = [0; 16];
    for di in &insts {
        if let DecodedOp::PutById { obj, ic, .. } = di.op
            && (obj as usize) < 16
            && let Some(&IcHint::MonoOwnInline { slot, .. }) = snap.callee_ic_hints.get(&(cfid, ic))
        {
            max_put_cap_by_reg[obj as usize] = max_put_cap_by_reg[obj as usize].max(slot + 1);
        }
    }
    let mut guarded_put_obj: Option<(u8, u32, ValId)> = None;
    let mut emitted_store = false;
    let mut skip_end_pc: Option<usize> = None;
    for (i, di) in insts.iter().enumerate() {
        if let Some(se) = skip_end_pc {
            if di.pc < se {
                continue;
            }
            skip_end_pc = None;
        }
        match di.op {
            DecodedOp::LoadThis(d) => regs[d as usize] = grecv,
            DecodedOp::LoadZero(d) => {
                regs[d as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64(0.0f64.to_bits()));
            }
            DecodedOp::LoadI8 { dst, imm } => {
                regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
            }
            DecodedOp::LoadI32 { dst, imm } => {
                regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
            }
            DecodedOp::Mov { dst, src } => regs[dst as usize] = regs[src as usize],
            DecodedOp::Add { dst, a, b } | DecodedOp::AddN { dst, a, b } => {
                let fa = unbox_f64(hir, bb, pc, regs[a as usize], deopt);
                let fb = unbox_f64(hir, bb, pc, regs[b as usize], deopt);
                regs[dst as usize] = hir.emit(
                    bb,
                    pc,
                    ValueType::UNBOXED_F64,
                    HirOp::F64Bin { op: NumBinOp::Add, a: fa, b: fb },
                );
            }
            DecodedOp::IncDec { dst, old, delta } => {
                regs[dst as usize] = crate::build_inline_helpers::inc_dec(hir, bb, pc, regs[old as usize], delta, deopt);
            }
            DecodedOp::AddI8N { dst, src, imm } => {
                let fa = unbox_f64(hir, bb, pc, regs[src as usize], deopt);
                let fb = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
                regs[dst as usize] = hir.emit(
                    bb,
                    pc,
                    ValueType::UNBOXED_F64,
                    HirOp::F64Bin { op: NumBinOp::Add, a: fa, b: fb },
                );
            }
            DecodedOp::CallBuiltin { dst, bid, base, argc: 2 }
                if bid == crate::abi::C_BID_BIGINT_STEP =>
            {
                let fa = unbox_f64(hir, bb, pc, regs[base as usize], deopt);
                let fb = unbox_f64(hir, bb, pc, regs[(base + 1) as usize], deopt);
                regs[dst as usize] = hir.emit(
                    bb,
                    pc,
                    ValueType::UNBOXED_F64,
                    HirOp::F64Bin { op: NumBinOp::Add, a: fa, b: fb },
                );
            }
            DecodedOp::GetById { dst, obj, ic, .. } => {
                match snap.callee_ic_hints.get(&(cfid, ic)).copied() {
                    Some(IcHint::ProtoMethod {
                        proto_mutation_epoch: pe,
                        builtin_id,
                    }) => {
                        reg_dv[dst as usize] = Some((obj, builtin_id, pe));
                        regs[dst as usize] = undef;
                    }
                    Some(IcHint::MonoOwnInline { shape_id, slot }) => {
                        let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                        let g = if to == grecv && shape_id == recv_shape_id {
                            grecv
                        } else {
                            hir.emit(
                                bb,
                                pc,
                                ValueType { shape_id, ..ValueType::TAGGED_OBJECT },
                                HirOp::GuardObjShape {
                                    val: to,
                                    shape_id,
                                    min_inline_cap: slot + 1,
                                    deopt,
                                },
                            )
                        };
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::LoadObjSlot { obj: g, slot });
                    }
                    Some(IcHint::MonoOwnOverflow { shape_id, ov_slot }) => {
                        let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                        let g = if to == grecv && shape_id == recv_shape_id {
                            grecv
                        } else {
                            hir.emit(
                                bb,
                                pc,
                                ValueType { shape_id, ..ValueType::TAGGED_OBJECT },
                                HirOp::GuardObjShape {
                                    val: to,
                                    shape_id,
                                    min_inline_cap: 0,
                                    deopt,
                                },
                            )
                        };
                        regs[dst as usize] = hir.emit(
                            bb,
                            pc,
                            ValueType::ANY_TAGGED,
                            HirOp::LoadObjOverflowSlot { obj: g, ov_slot, deopt },
                        );
                    }
                    _ => return None,
                }
            }
            // @ref LLP 0032.003#2.1 — the two call entries are charged only
            // after the packed receiver and exact index checks have succeeded.
            DecodedOp::GetLength { dst, obj } => {
                let val = regs[obj as usize];
                let array = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::GuardPackedValuesArr { val, deopt });
                let len = hir.emit(bb, pc, ValueType::i32_range(0, i32::MAX), HirOp::ArrOrTaLen(array));
                let number = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::I32ToF64(len));
                regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(number));
            }
            DecodedOp::GetByVal { dst, obj, key } if field_result(&insts, snap, cfid).is_some() => {
                let val = regs[obj as usize];
                let array = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::GuardPackedValuesArr { val, deopt });
                let idx = unbox_index(hir, bb, pc, regs[key as usize], deopt);
                regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED,
                    HirOp::LoadPackedValuesElem { arr: array, idx, deopt });
            }
            DecodedOp::GetByIdx { dst, obj, idx } => {
                let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                let kf = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((idx as f64).to_bits()));
                let tk = hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(kf));
                let op = HirOp::GetByVal { obj: to, key: tk, deopt, can_speculate: !charged_fuel };
                regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, op);
            }
            DecodedOp::GetByVal { dst, obj, key } => {
                let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                let tk = ensure_tagged(hir, bb, pc, regs[key as usize]);
                let op = HirOp::GetByVal { obj: to, key: tk, deopt, can_speculate: !charged_fuel };
                regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, op);
            }
            DecodedOp::PutById { obj, val, ic, .. } => {
                let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                let tv = ensure_tagged(hir, bb, pc, regs[val as usize]);
                match snap.callee_ic_hints.get(&(cfid, ic)).copied() {
                    Some(IcHint::MonoOwnInline { shape_id, slot }) => {
                        let g = if to == grecv && shape_id == recv_shape_id {
                            grecv
                        } else if let Some((gr, gsh, gval)) = guarded_put_obj
                            && gr == obj
                            && gsh == shape_id
                        {
                            gval
                        } else if !emitted_store {
                            let cap = max_put_cap_by_reg[obj as usize].max(slot + 1);
                            let gv = hir.emit(
                                bb,
                                pc,
                                ValueType { shape_id, ..ValueType::TAGGED_OBJECT },
                                HirOp::GuardObjShape {
                                    val: to,
                                    shape_id,
                                    min_inline_cap: cap,
                                    deopt,
                                },
                            );
                            guarded_put_obj = Some((obj, shape_id, gv));
                            gv
                        } else {
                            return None;
                        };
                        if !charged_fuel {
                            hir.emit(bb, pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 2, deopt });
                            charged_fuel = true;
                        }
                        emitted_store = true;
                        hir.emit(bb, pc, ValueType::VOID, HirOp::StoreObjSlot { obj: g, slot, val: tv, deopt });
                    }
                    Some(IcHint::MonoOwnOverflow { shape_id, ov_slot })
                        if to == grecv && shape_id == recv_shape_id =>
                    {
                        if !charged_fuel {
                            hir.emit(bb, pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 2, deopt });
                            charged_fuel = true;
                        }
                        emitted_store = true;
                        hir.emit(
                            bb,
                            pc,
                            ValueType::VOID,
                            HirOp::StoreObjOverflowSlot { obj: grecv, ov_slot, val: tv, deopt },
                        );
                    }
                    _ => return None,
                }
            }
            DecodedOp::CallThis1 { dst, callee, this_r, a0 } => {
                let (_, bid, pe) = reg_dv[callee as usize]?;
                hir.emit(bb, pc, ValueType::VOID, HirOp::GuardProtoEpoch { expected: pe, deopt });
                let dv_v = ensure_tagged(hir, bb, pc, regs[this_r as usize]);
                let idx_v = unbox_index(hir, bb, pc, regs[a0 as usize], deopt);
                regs[dst as usize] = match bid {
                    crate::abi::BID_DATAVIEW_GET_UINT8 => hir.emit(
                        bb,
                        pc,
                        ValueType::i32_range(0, 255),
                        HirOp::DataViewGetU8 { dv: dv_v, idx: idx_v, deopt },
                    ),
                    crate::abi::BID_DATAVIEW_GET_UINT16 => hir.emit(
                        bb,
                        pc,
                        ValueType::i32_range(0, 65535),
                        HirOp::DataViewGetU16Be { dv: dv_v, idx: idx_v, deopt },
                    ),
                    crate::abi::BID_DATAVIEW_GET_FLOAT64 => hir.emit(
                        bb,
                        pc,
                        ValueType::UNBOXED_F64,
                        HirOp::DataViewGetF64Be { dv: dv_v, idx: idx_v, deopt },
                    ),
                    _ => return None,
                };
            }
            DecodedOp::JLess { a, b, .. } | DecodedOp::JLessN { a, b, .. } => {
                let fa = unbox_f64(hir, bb, pc, regs[a as usize], deopt);
                let fb = unbox_f64(hir, bb, pc, regs[b as usize], deopt);
                let is_less = hir.emit(
                    bb,
                    pc,
                    ValueType::UNBOXED_BOOL,
                    HirOp::F64Cmp { op: CmpOp::Lt, a: fa, b: fb },
                );
                let one = hir.emit(bb, pc, ValueType::i32_range(1, 1), HirOp::ConstI32(1));
                hir.emit(bb, pc, ValueType::VOID, HirOp::GuardBounds { idx: is_less, len: one, deopt });
                if let DecodedOp::Jmp { target: end_pc } = insts[i + 1].op {
                    skip_end_pc = Some(end_pc);
                }
            }
            DecodedOp::Ret(r) => {
                if !charged_fuel {
                    hir.emit(bb, pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 2, deopt });
                }
                return Some(regs[r as usize]);
            }
            DecodedOp::RetUndef => {
                if !charged_fuel {
                    hir.emit(bb, pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 2, deopt });
                }
                return Some(undef);
            }
            _ => return None,
        }
    }
    if !charged_fuel {
        hir.emit(bb, pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 2, deopt });
    }
    Some(undef)
}

pub(crate) const MAX_INLINE_CFG_BYTES: u32 = 160;
pub(crate) const MAX_INLINE_CFG_INSTS: usize = 48;

pub(crate) fn is_eligible_cfg_callee(
    view: &ModuleView<'_>,
    cfid: u32,
    snap: &FeedbackSnapshot,
    is_direct_proto_method: bool,
) -> bool {
    let Some(meta) = view.function_meta(cfid) else {
        return false;
    };
    if meta.exc_count > 0
        || meta.code_len == 0
        || meta.code_len > MAX_INLINE_CFG_BYTES
        || meta.num_regs > 24
        || (meta.flags & ibex_bc::FUNC_FLAG_CLASS_CTOR) != 0
    {
        return false;
    }
    let Some(code) = view.function_code(&meta) else {
        return false;
    };
    let Ok(insts) = decode_all(code) else {
        return false;
    };
    if insts.is_empty() || insts.len() > MAX_INLINE_CFG_INSTS {
        return false;
    }
    let mut predicate = false;
    let mut seen_store = false;
    let mut seen_nested_call = false;
    let mut has_effect_or_branch = false;
    for di in &insts {
        if let Some(target) = crate::build_cfg::branch_target(&di.op) {
            if target <= di.pc {
                return false;
            }
            has_effect_or_branch = true;
        }
        match di.op {
            DecodedOp::Eq { .. } | DecodedOp::Neq { .. } | DecodedOp::GetGlobalById { .. } => {
                predicate = true;
            }
            DecodedOp::PutByVal { .. } | DecodedOp::PutByIdx { .. } => {
                seen_store = true;
                has_effect_or_branch = true;
            }
            // @ref LLP 0032.003#2.1 — keep the store in its own frame on ARM64.
            DecodedOp::PutById { ic, .. } if !cfg!(all(feature = "jit", unix, target_arch = "aarch64")) => {
                if !matches!(
                    snap.callee_ic_hints.get(&(cfid, ic)),
                    Some(IcHint::MonoOwnInline { .. } | IcHint::MonoOwnOverflow { .. })
                ) {
                    return false;
                }
                seen_store = true;
                has_effect_or_branch = true;
            }
            DecodedOp::GetById { .. } => {}
            DecodedOp::GetByVal { .. } | DecodedOp::GetByIdx { .. } => {
                has_effect_or_branch = true;
            }
            DecodedOp::Add { .. } => {}
            // @ref LLP 0032.001#2.1 — zero-count logical shifts can exceed i32::MAX.
            DecodedOp::UShrI8 { imm, .. } if imm & 31 == 0 => return false,
            // @ref LLP 0032.009#15 — even a read-only nested call has charged
            // both entries. A failed step guard would replay the outer call.
            DecodedOp::IncDec { .. } if seen_nested_call => return false,
            DecodedOp::AddN { .. }
            | DecodedOp::AddI8N { .. }
            | DecodedOp::IncDec { .. }
            | DecodedOp::Sub { .. }
            | DecodedOp::SubN { .. }
            | DecodedOp::Mul { .. }
            | DecodedOp::MulN { .. }
            | DecodedOp::Div { .. }
            | DecodedOp::DivN { .. }
            | DecodedOp::Mod { .. }
            | DecodedOp::Neg { .. }
            | DecodedOp::BitAnd { .. }
            | DecodedOp::BitAndI8N { .. }
            | DecodedOp::BitAndU16N { .. }
            | DecodedOp::BitOr { .. }
            | DecodedOp::BitXor { .. }
            | DecodedOp::Shl { .. }
            | DecodedOp::ShlI8 { .. }
            | DecodedOp::Shr { .. }
            | DecodedOp::ShrI8 { .. }
            | DecodedOp::UShrI8 { .. }
            | DecodedOp::Lt { .. }
            | DecodedOp::Le { .. }
            | DecodedOp::Gt { .. }
            | DecodedOp::Ge { .. }
            | DecodedOp::JLess { .. }
            | DecodedOp::JLessN { .. }
            | DecodedOp::JLeN { .. } => {
                if seen_store {
                    return false;
                }
            }
            DecodedOp::CallBuiltin { bid, argc: 2, .. } if bid == crate::abi::C_BID_BIGINT_STEP => {
                if seen_store || seen_nested_call {
                    return false;
                }
            }
            // The live capture guard must precede stores and nested call fuel charges.
            DecodedOp::GetUpval { .. } | DecodedOp::GetUpvals { .. } => {
                if !is_direct_proto_method || seen_store || seen_nested_call {
                    return false;
                }
            }
            DecodedOp::LoadCell { .. } => {}
            DecodedOp::CallProp0 { ic, .. } if !seen_store && !seen_nested_call => {
                if let Some(&IcHint::ProtoJsMethod { fn_id: c2, .. }) =
                    snap.callee_ic_hints.get(&(cfid, ic))
                    && c2 != cfid
                    && is_nested_proto_callee_supported(&insts, cfid, view, c2, snap)
                {
                    seen_nested_call = true;
                    seen_store = true;
                    has_effect_or_branch = true;
                } else {
                    return false;
                }
            }
            DecodedOp::CallProp1 { ic, .. } if !seen_store && !seen_nested_call => {
                if let Some(&IcHint::ProtoJsMethod { fn_id: c2, .. }) =
                    snap.callee_ic_hints.get(&(cfid, ic))
                    && c2 != cfid
                    && is_nested_proto_callee_supported(&insts, cfid, view, c2, snap)
                {
                    seen_nested_call = true;
                    // If `c2` itself writes slots, mark `seen_store = true` so outer callee
                    // won't emit speculative `GuardNum`/`GuardObjShape` after the nested call!
                    if nested_proto_callee_has_store(view, c2) {
                        seen_store = true;
                    }
                    has_effect_or_branch = true;
                } else {
                    return false;
                }
            }
            DecodedOp::CallThis1 { callee, this_r, .. } if !seen_store => {
                let dv_get = insts.iter().any(|prev| {
                    matches!(prev.op, DecodedOp::GetById { dst, obj, ic, .. }
                        if dst == callee && obj == this_r
                        && matches!(
                            snap.callee_ic_hints.get(&(cfid, ic)),
                            Some(IcHint::ProtoMethod { builtin_id, .. })
                                if matches!(
                                    *builtin_id,
                                    crate::abi::BID_DATAVIEW_GET_UINT8
                                        | crate::abi::BID_DATAVIEW_GET_UINT16
                                        | crate::abi::BID_DATAVIEW_GET_FLOAT64
                                )
                        ))
                });
                if !dv_get {
                    let preceded_by_cond = insts.iter().any(|prev| {
                        prev.pc < di.pc
                            && matches!(
                                prev.op,
                                DecodedOp::JLess { .. }
                                    | DecodedOp::JLessN { .. }
                                    | DecodedOp::JLeN { .. }
                                    | DecodedOp::JTrue { .. }
                                    | DecodedOp::JFalse { .. }
                            )
                    });
                    if !preceded_by_cond {
                        return false;
                    }
                }
                has_effect_or_branch = true;
            }
            DecodedOp::CallThis2 { callee, this_r, .. } if !seen_store => {
                let dv_set = insts.iter().any(|prev| {
                    matches!(prev.op, DecodedOp::GetById { dst, obj, ic, .. }
                        if dst == callee && obj == this_r
                        && matches!(
                            snap.callee_ic_hints.get(&(cfid, ic)),
                            Some(IcHint::ProtoMethod { builtin_id, .. })
                                if matches!(
                                    *builtin_id,
                                    crate::abi::BID_DATAVIEW_SET_UINT8
                                        | crate::abi::BID_DATAVIEW_SET_UINT16
                                )
                        ))
                });
                if !dv_set {
                    return false;
                }
                seen_store = true;
                has_effect_or_branch = true;
            }
            DecodedOp::Mov { .. }
            | DecodedOp::LoadThis(_)
            | DecodedOp::LoadUndef(_)
            | DecodedOp::LoadNull(_)
            | DecodedOp::LoadTrue(_)
            | DecodedOp::LoadFalse(_)
            | DecodedOp::LoadZero(_)
            | DecodedOp::LoadI8 { .. }
            | DecodedOp::LoadI32 { .. }
            | DecodedOp::LoadConstF64 { .. }
            | DecodedOp::StrictEq { .. }
            | DecodedOp::StrictNeq { .. }
            | DecodedOp::Not { .. }
            | DecodedOp::Jmp { .. }
            | DecodedOp::Jmp32 { .. }
            | DecodedOp::JTrue { .. }
            | DecodedOp::JFalse { .. }
            | DecodedOp::JStrictEq { .. }
            | DecodedOp::JStrictNeq { .. }
            | DecodedOp::JStrictEqI8 { .. }
            | DecodedOp::JStrictNeqI8 { .. }
            | DecodedOp::Ret(_)
            | DecodedOp::RetUndef => {}
            _ => return false,
        }
    }
    if !has_effect_or_branch {
        return false;
    }
    // @ref LLP 0032.003#2.1 — a failed numeric or global guard replays the
    // original call. All reads must be repeatable until the return charges fuel.
    if predicate {
        return !seen_store && !seen_nested_call
            && insts.iter().all(|d| match d.op {
                DecodedOp::GetGlobalById { ic, .. } | DecodedOp::GetById { ic, .. } => matches!(
                    snap.callee_ic_hints.get(&(cfid, ic)),
                    Some(IcHint::MonoOwnInline { shape_id, .. } | IcHint::MonoOwnOverflow { shape_id, .. })
                        if *shape_id != 0
                ),
                DecodedOp::GetByIdx { .. } | DecodedOp::GetByVal { .. }
                | DecodedOp::CallBuiltin { .. } | DecodedOp::CallThis1 { .. } => false,
                _ => true,
            });
    }
    if !seen_store {
        for di in &insts {
            if let DecodedOp::GetById { ic, .. } = di.op
                && !matches!(
                    snap.callee_ic_hints.get(&(cfid, ic)),
                    Some(
                        IcHint::MonoOwnInline { .. }
                            | IcHint::PolyOwnInline { .. }
                            | IcHint::MonoOwnOverflow { .. }
                            | IcHint::ProtoMethod { .. }
                    )
                )
            {
                return false;
            }
        }
    }
    true
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn computed_method_arguments_preserve_lookup_order_and_fuel() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::sync::{Arc, Mutex};

    let src = r#"
        class Table {
            constructor() { this.data = new Int32Array([0,2,1,-1,0,0]); }
            pair(x, y) { this.data[x] = y; if (y !== -1) this.data[y] = x; }
            update(i, j) {
                const next = i + 1;
                this.pair(i, j);
                this.pair(i + 1, this.data[j]);
                this.pair(next + 1, 3);
                return this.data[0] + this.data[1] + this.data[2];
            }
        }
        const t = new Table();
        for (let i = 0; i < 16; ++i) t.update(1, 3);
        EXERCISE
        print(t.data[0], t.data[1], t.data[2], t.data[3]);
    "#;
    for tail in [
        "print(t.update(0, 3));",
        "print(t.update(0.5, 3));",
        "t.data = [1,2,3,4]; print(t.update(0, 3));",
        r#"Table.prototype.pair = function(x, y) { print(x, y); };
           print(t.update(1, 3));"#,
        r#"const orig = Table.prototype.pair;
           Object.defineProperty(Table.prototype, "pair", {
               get() { print("lookup"); return orig; }
           });
           print(t.update(0, 3));"#,
    ] {
        let bc =
            compile_source(&src.replace("EXERCISE", tail), &CompileOptions::default()).unwrap();
        let run = |jit: bool, stress: bool, step| {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                lockdown: false,
                ..VmConfig::default()
            })
            .unwrap();
            let log = Arc::new(Mutex::new(Vec::new()));
            let output = log.clone();
            vm.print_sink = Some(Box::new(move |s| output.lock().unwrap().push(s.to_owned())));
            let verify_stores = jit && step == u64::MAX && tail == "print(t.update(0, 3));" && !stress;
            let specialized = std::rc::Rc::new(std::cell::Cell::new(false));
            if jit {
                vm.heap.gc_stress = stress;
                vm.state.gc_stress = u32::from(stress);
                crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
            }
            if verify_stores {
                let mut compile = vm.jit_compile_hook.take().unwrap();
                let seen = specialized.clone();
                vm.jit_compile_hook = Some(Box::new(move |vm, module, id| {
                    let entry = compile(vm, module, id)?;
                    let view = vm.modules[module as usize].view();
                    let snap = FeedbackSnapshot::capture_live(vm, module, id);
                    if let Ok((hir, _)) = crate::build_and_opt_lir(&view, id, &snap, &Default::default()) {
                        // One direct method call and two with computed arguments.
                        let stores = hir.insts.iter().filter(|i| {
                            !i.dead && matches!(i.op, HirOp::StoreTaElemSilentOob { .. })
                        });
                        if stores.count() == 6 {
                            seen.set(true);
                        }
                    }
                    Some(entry)
                }));
            }
            let mut out = vm.run_module_stepped(bc.clone()).unwrap();
            let mut fuel = vec![];
            while matches!(out, RunOutcome::OutOfFuel) {
                assert!(fuel.len() < 500);
                fuel.push(vm.fuel_spent());
                out = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(out, RunOutcome::Completed(_)));
            fuel.push(vm.fuel_spent());
            if verify_stores {
                assert!(specialized.get(), "expected both computed calls to use typed stores");
            }
            (log.lock().unwrap().clone(), fuel)
        };
        for step in [1, 3, 7, u64::MAX] {
            let expected = run(false, false, step);
            for stress in [false, true] {
                assert_eq!(
                    run(true, stress, step),
                    expected,
                    "{tail}, step={step}, stress={stress}"
                );
            }
        }
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn inlined_predicates_use_live_globals_and_replay_coercions_once() {
    use crate::driver_jit::install_runtime_jit;
    use crate::CompileConfig;
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};
    let new_vm = || Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).unwrap();
    let src = r#"
        var mask = 1, match = 2, reads = 0;
        function Flag(state) { this.state = state; }
        Flag.prototype.test = function() {
            return (this.state & mask) != 0 || this.state == match;
        };
        function scan(f, n) {
            let total = 0;
            for (let i = 0; i < n; ++i) {
                if (f.test()) total += 3;
                else total += 7;
            }
            return total;
        }
        const f = new Flag(2);
        for (let i = 0; i < 25; ++i) {
            f.state = i & 3;
            scan(f, 12);
        }
        f.state = 2;
        if (scan(f, 8) !== 24) throw 1;
        match = NaN;
        if (scan(f, 8) !== 56) throw 2;
        mask = 2;
        match = { valueOf() { ++reads; return 2; } };
        if (scan(f, 8) !== 24 || reads !== 0) throw 3;
        mask = 0;
        if (scan(f, 8) !== 24 || reads !== 8) throw 4;
    "#;
    let options = CompileOptions { is_script: true, ..CompileOptions::default() };
    let bc = compile_source(src, &options).unwrap();
    let mut interp = new_vm();
    interp.run_module(bc.clone()).unwrap();
    for stress in [false, true] {
        let mut vm = new_vm();
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        vm.run_module(bc.clone()).unwrap();
        assert_eq!(vm.fuel_spent(), interp.fuel_spent());
        assert!(vm.modules[0].jit_fns[3].is_some());
        let snap = crate::snapshot::FeedbackSnapshot::capture_live(&vm, 0, 3);
        let view = vm.modules[0].view();
        let (hir, _) = crate::build_and_opt_lir(&view, 3, &snap, &Default::default()).unwrap();
        assert!(hir.insts.iter().any(|inst| !inst.dead && matches!(
            inst.op, crate::hir::HirOp::F64Cmp { op: crate::hir::CmpOp::Neq, .. }
        )));
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn paired_selectors_guard_the_unseen_branch_of_an_inherited_method() {
    use crate::driver_jit::install_runtime_jit;
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};

    let src = r#"
        var mode = {forward: 1}, reads = 0;
        function Parent() {}
        Parent.prototype.read = function() { return this.dir == mode.forward ? this.a : this.b; };
        Parent.prototype.write = function() { return this.dir == mode.forward ? this.b : this.a; };
        function Link(a, b) { this.a = a; this.b = b; this.dir = 1; }
        Link.prototype = Object.create(Parent.prototype);
        Link.prototype.move = function() { this.write().value = this.read().value; };
        const a = {value: 1}, b = {value: 2}, x = new Link(a, b);
        for (let i = 0; i < 72; ++i) {
            a.value = i;
            x.move();
            if (b.value !== i) throw 1;
        }
        x.dir = 0;
        b.value = 70;
        x.move();
        if (a.value !== 70) throw 2;
        Object.defineProperty(x, "b", { get() { ++reads; return b; } });
        b.value = -1;
        x.move();
        if (a.value !== -1 || reads !== 1) throw 3;
    "#;
    let bc = compile_source(src, &CompileOptions { is_script: true, ..Default::default() }).unwrap();
    let run = |jit, stress| {
        let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        if jit {
            install_runtime_jit(&mut vm, Default::default(), 4);
        }
        vm.run_module(bc.clone()).unwrap();
        if jit && !stress {
            assert!(vm.modules[0].jit_fns[5].is_some());
        }
        vm.fuel_spent()
    };
    let expected = run(false, false);
    assert_eq!(run(true, false), expected);
    assert_eq!(run(true, true), expected);
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
#[test]
fn repeated_bounds_recheck_method_and_storage_after_callback() {
    let source = r#"
        function Bag(a) { this.a = a; }
        Bag.prototype.count = function() { return this.a.length; };
        Bag.prototype.get = function(i) { return this.a[i]; };
        function visit(first, second, skip, see) {
            var n = 0;
            for (var i=0; i<first.bag.count(); ++i) {
                var item = first.bag.get(i);
                if (item != skip) { see(item); ++n; }
            }
            for (var j=0; j<second.bag.count(); ++j) {
                var item2 = second.bag.get(j);
                if (item2 != skip) { see(item2); ++n; }
            }
            return n+first.bias;
        }
        var x = {}, y = {}, z = {};
        var a = new Bag([x,y]), b = new Bag([y,x]), calls = 0, reads = 0;
        var left = {bag:a, bias:0}, right = {bag:b, bias:0};
        function observe(v) { ++calls; if (v !== y && v !== z) throw "value"; }
        for (var k=0;k<16;++k) if (visit(left,right,x,observe)!==2) throw "count";
        if (calls!==32) throw "calls";
        function replace(v) {
            observe(v);
            b.a = [z,x,y];
            Object.defineProperty(b.a,0,{get(){++reads;return z;}});
        }
        if (visit(left,right,x,replace)!==3 || calls!==35 || reads!==1) throw "replace";
        Bag.prototype.count = function() { return 1; };
        if (visit(left,right,x,observe)!==1 || calls!==36 || reads!==2) throw "method";
    "#;
    check_collection_case(source, 0, true);
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn direct_collection_reads_compare_identity_before_coercion() {
    let source = r#"
        function Box(a) { this.a = a; }
        Box.prototype.size = function() { return this.a.length; };
        Box.prototype.take = function(i) { return this.a[i]; };
        function count(box, needle) {
            let hits = 0;
            for (let i=0; i<box.size(); ++i) {
                const item = box.take(i);
                if (item != needle) ++hits;
            }
            return hits;
        }
        let conversions = 0, gets = 0;
        const x = {valueOf(){++conversions;return 12;}}, y = {};
        const items = [x, y, x], box = new Box(items);
        for (let j=0;j<20;++j) if(count(box,x)!==1) throw "identity";
        if(count(box,null)!==3 || count(box,undefined)!==3) throw "nullish";
        if(count(box,12)!==1 || conversions!==2) throw "coercion";
        items[1]=12;
        if(count(box,x)!==0 || conversions!==3) throw "primitive";
        Object.defineProperty(items,1,{get(){++gets;return y;}});
        if(count(box,x)!==1 || gets!==1) throw "getter";
        Box.prototype.size=function(){return 1;};
        if(count(box,x)!==0 || gets!==1) throw "replacement";
    "#;
    check_collection_case(source, 1, false);
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn nested_collection_methods_replay_accessors_and_charge_both_calls() {
    let src = r#"
        function Box(a) { this.a = a; }
        Box.prototype.size = function() { return this.a.length; };
        Box.prototype.take = function(i) { return this.a[i]; };
        function View(b) { this.b = b; }
        View.prototype.n = function() { return this.b.size(); };
        View.prototype.item = function(i) { return this.b.take(i); };
        View.prototype.walk = function() {
            for (let i = 0; i < this.n(); ++i) {
                const item = this.item(i);
                item.visit();
            }
        };
        let sum = 0, hits = 0;
        function Item(n) { this.n = n; }
        Item.prototype.visit = function() { sum += this.n; };
        const items = [new Item(1), new Item(3), new Item(5)], box = new Box(items), v = new View(box);
        for (let n = 0; n < 52; ++n) v.walk();
        Object.defineProperty(items, 1, {get(){ ++hits; return items[0]; }});
        v.walk();
        if (hits !== 1 || sum !== 475) throw 1;
        Box.prototype.size = function() { return 1; };
        v.walk();
        if (hits !== 1 || sum !== 476) throw 2;
    "#;
    check_collection_case(src, 2, false);
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn filtered_method_receivers_preserve_coercion_getters_and_fuel() {
    let source = r#"
        let calls = 0, coercions = 0, gets = 0;
        function Item(n) { this.n = n; }
        Item.prototype.add = function(p) { ++calls; return this.n+p; };
        Item.prototype.valueOf = function() { ++coercions; return this.n; };
        function sum(group, skip, extra) {
            let total = 0;
            for (let i=0; i<group.items.length; ++i) {
                const item = group.items[i];
                if (item != skip) total += item.add(extra);
            }
            return total;
        }
        const items = [new Item(1), new Item(2), new Item(4)], group = {items};
        for (let i=0; i<52; ++i) {
            if (sum(group, items[1], 3) !== 11) throw "identity";
        }
        if (sum(group, null, 3) !== 16 || sum(group, undefined, 3) !== 16) throw "nullish";
        if (sum(group, 1, 3) !== 12 || coercions !== 3) throw "coercion";
        Object.defineProperty(items, 1, {get(){ ++gets; return items[0]; }});
        if (sum(group, items[0], 3) !== 7 || gets !== 1 || calls !== 113) throw "accessor";
    "#;
    check_collection_case(source, 0, false);
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
fn check_collection_case(src: &str, entries: u8, repeated: bool) {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    let bc = compile_source(src, &CompileOptions { is_script: true, ..Default::default() }).unwrap();
    let run = |jit, step, stress| {
        let mut vm = Vm::new(VmConfig { lockdown: false, fuel_budget: step, ..Default::default() }).unwrap();
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, Default::default(), 8);
        }
        let inspect = jit && !stress && step == u64::MAX;
        let specialized = std::rc::Rc::new(std::cell::Cell::new(false));
        if inspect {
            let mut compile = vm.jit_compile_hook.take().unwrap();
            let seen = specialized.clone();
            vm.jit_compile_hook = Some(Box::new(move |vm, module, id| {
                let entry = compile(vm, module, id)?;
                let view = vm.modules[module as usize].view();
                let snap = FeedbackSnapshot::capture_live(vm, module, id);
                if let Ok((hir, _)) = crate::build_and_opt_lir(&view, id, &snap, &Default::default())
                    && hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::LoadPackedValuesElem { .. }))
                    && (!repeated || crate::build_calls::repeated_collection_reads(&hir))
                    && (entries == 2 || hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::GuardObjectEq { .. })))
                    && (entries == 0 || hir.insts.iter().filter(|i| !i.dead && matches!(i.op,
                        HirOp::ChargeCallFuel { count, .. } if count == entries)).count() == 2)
                {
                    seen.set(true);
                }
                Some(entry)
            }));
        }
        let mut result = vm.run_module_stepped(bc.clone()).unwrap();
        let mut fuel = Vec::new();
        while matches!(result, RunOutcome::OutOfFuel) {
            assert!(fuel.len() < 2000);
            fuel.push(vm.fuel_spent());
            result = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(result, RunOutcome::Completed(_)));
        fuel.push(vm.fuel_spent());
        if inspect && (entries == 2 || std::env::var_os("IBEX_JIT_NO_INDEX_EQ").is_none())
            && (!repeated || std::env::var_os("IBEX_JIT_NO_REPEATED_BOUNDS").is_none())
        {
            assert!(specialized.get(), "expected guarded collection access");
        }
        fuel
    };
    for step in [1, 3, 17, u64::MAX] {
        for stress in [false, true] {
            assert_eq!(run(true, step, stress), run(false, step, stress), "step={step}, stress={stress}");
        }
    }
}
