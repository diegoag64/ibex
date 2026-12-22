//! Call, Math and builtin lowering helpers for `build.rs`.
use crate::abi::{BID_MATH_IMUL, BID_MATH_MAX, BID_MATH_MIN, BID_MATH_POW};
use crate::hir::{BlockId, HirFunction, HirOp, IntBinOp, NumBinOp, Repr, ValId, ValueType};
use crate::snapshot::{FeedbackSnapshot, IcHint};
use ibex_bc::format::ModuleView;

// @ref LLP 0032.003#2.1 — the predicted method can live on a function's
// property object. Keep the original read, which checks both layouts.
pub(crate) fn saved_predicate(snap: &FeedbackSnapshot, tail: &[ibex_bc::decode::DecodedInst]) -> bool {
    use ibex_bc::decode::DecodedOp::{CallThis2, GetById};
    if snap.mono_callees.is_empty() {
        return false;
    }
    let GetById { dst, obj, .. } = tail[0].op else { return false };
    tail[1..].iter().take(8).any(|d| {
        matches!(d.op, CallThis2 { callee, this_r, .. } if callee == dst && this_r == obj)
            && snap.mono_callees.contains_key(&((d.pc + d.len) as u32))
    })
}

// @ref LLP 0032.002#2.4 — a branchy method can repeatedly read and update its own fields.
pub(crate) fn field_branches(code: &[ibex_bc::decode::DecodedInst]) -> bool {
    use ibex_bc::decode::DecodedOp::*;
    cfg!(all(feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64"))) && code.len() <= 72
        && matches!(code.first().map(|d| d.op), Some(LoadThis(_)))
        && code.iter().filter(|d| matches!(d.op, PutById { .. })).nth(1).is_some()
        && code.iter().filter(|d| matches!(d.op, Gt { .. } | Lt { .. } | Ge { .. } | Le { .. }
            | JLess { .. } | JLessN { .. } | JLeN { .. })).nth(3).is_some()
        && std::env::var_os("IBEX_JIT_NO_FIELD_BRANCHES").is_none()
}

// @ref LLP 0032.002#2.4 — a numeric branch fills an existing result record.
pub(crate) fn conditional_record(insts: &[ibex_bc::decode::DecodedInst]) -> bool {
    use ibex_bc::decode::DecodedOp::{Construct, Ret};
    let Some(Ret(out)) = insts.last().map(|d| d.op) else { return false };
    cfg!(all(feature = "jit", unix, target_arch = "x86_64")) && insts.len() <= 96
        && insts.iter().any(|d| matches!(d.op, Construct { dst, .. } if dst == out))
        && std::env::var_os("IBEX_JIT_NO_RECORD_BRANCH").is_none()
}

// @ref LLP 0032.002#2.4 — a caller can compute an argument using an inlined
// numeric method and pass the result through another call to a constructor.
pub(crate) fn derived_record(
    hir: &HirFunction, size: u32, helpers: usize, calls: usize, compute: usize,
) -> bool {
    let fits = if cfg!(all(feature = "jit", target_os = "macos", target_arch = "aarch64")) {
        // Two property probes can stay in native code on a retry.
        (2..=3).contains(&calls) && helpers <= calls + 2 && compute >= 2 * calls
            && helpers == calls + hir.insts.iter()
                .filter(|i| !i.dead && matches!(i.op, HirOp::GetById { .. })).count()
    } else {
        cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
            && (2..=3).contains(&helpers) && compute >= 2 * helpers
    };
    fits && size <= 160 && returns_derived_record(hir)
}

pub(crate) fn returns_derived_record(hir: &HirFunction) -> bool {
    use crate::hir::Terminator;
    hir.blocks.len() == 1 && !hir.has_exc_handlers && !hir.has_cold_deopt
        && matches!(hir.blocks[0].term, Terminator::Return(v)
            if matches!(&hir.inst(v).op, HirOp::Construct { args, .. }
                if args.iter().any(|&a| matches!(hir.inst(a).op, HirOp::Call { .. }))))
        && hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::ChargeCallFuel { .. }))
        && std::env::var_os("IBEX_JIT_NO_DERIVED_RECORD").is_none()
}

// @ref LLP 0032.002#2.4 — targets with support for chained calls in loops.
const METHOD_LOOPS: bool = cfg!(all(feature = "jit", unix,
    any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))));

pub(crate) fn factory_loop(code: &[ibex_bc::decode::DecodedInst]) -> bool {
    use ibex_bc::decode::DecodedOp::CallThis2;
    METHOD_LOOPS && code.len() <= 256
        && code.windows(2).filter(|p| matches!((p[0].op, p[1].op),
            (CallThis2 { dst, .. }, CallThis2 { a0, a1, .. }) if dst == a0 || dst == a1)).nth(1).is_some()
        && code.iter().any(|d| d.op.jump_target().is_some_and(|t| t <= d.pc))
        && std::env::var_os("IBEX_JIT_NO_FACTORY_LOOP").is_none()
}

pub(crate) fn factory_chain(hir: &HirFunction, size: u32) -> bool {
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    if !hir.factory_loop { return false; }
    METHOD_LOOPS && size <= 1280
        && !hir.has_exc_handlers && nested_calls(hir)
        && std::env::var_os("IBEX_JIT_NO_FACTORY_LOOP").is_none()
}
pub(crate) fn nested_calls(hir: &HirFunction) -> bool {
    hir.insts.iter().filter(|i| !i.dead && matches!(&i.op,
        HirOp::Call { args, .. } if args.len() == 2 && args.iter().any(|&a|
            matches!(&hir.inst(a).op, HirOp::Call { args, .. } if args.len() == 2)))).nth(1).is_some()
}

pub(crate) fn computed_record(hir: &HirFunction, size: u32) -> bool {
    use crate::hir::Terminator;
    if !cfg!(all(feature = "jit", unix, target_arch = "x86_64")) || size > 512
        || hir.has_exc_handlers || hir.has_cold_deopt
        || !matches!(hir.blocks[0].term, Terminator::Branch { cond, .. }
            if matches!(hir.inst(cond).op, HirOp::F64Cmp { .. }))
    {
        return false;
    }
    let head = || hir.blocks[0].insts.iter().map(|id| &hir.insts[id.0 as usize]).filter(|i| !i.dead);
    head().filter(|i| matches!(i.op, HirOp::F64Bin { .. })).nth(2).is_some()
        && head().any(|i| matches!(i.op, HirOp::ChargeCallFuel { .. }))
        && hir.blocks.iter().any(|b| matches!(b.term, Terminator::Return(v)
            if matches!(hir.inst(v).op, HirOp::Construct { .. })))
        && std::env::var_os("IBEX_JIT_NO_RECORD_BRANCH").is_none()
}

pub(crate) fn ensure_tagged(hir: &mut HirFunction, bb: BlockId, pc: u32, v: ValId) -> ValId {
    match hir.val_ty(v).repr {
        Repr::Tagged => v,
        Repr::F64 => hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(v)),
        Repr::I32 => {
            let f = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::I32ToF64(v));
            hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(f))
        }
        Repr::Bool => hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(v)),
        Repr::RawPtr | Repr::Void => v,
    }
}

pub(crate) fn load_own_global(
    hir: &mut HirFunction,
    bb: BlockId,
    pc: u32,
    hint: IcHint,
    deopt: u32,
) -> Option<ValId> {
    let (shape_id, min_inline_cap) = match hint {
        IcHint::MonoOwnInline { shape_id, slot } if shape_id != 0 => (shape_id, slot + 1),
        IcHint::MonoOwnOverflow { shape_id, .. } if shape_id != 0 => (shape_id, 0),
        _ => return None,
    };
    let val = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::LoadGlobal);
    let obj = hir.emit(
        bb, pc, ValueType { shape_id, ..ValueType::TAGGED_OBJECT },
        HirOp::GuardObjShape { val, shape_id, min_inline_cap, deopt },
    );
    let load = match hint {
        IcHint::MonoOwnInline { slot, .. } => HirOp::LoadObjSlot { obj, slot },
        IcHint::MonoOwnOverflow { ov_slot, .. } => HirOp::LoadObjOverflowSlot { obj, ov_slot, deopt },
        _ => unreachable!(),
    };
    Some(hir.emit(bb, pc, ValueType::ANY_TAGGED, load))
}

// @ref LLP 0032.003#2.1 — multiple method results used as bounds
// justify collecting feedback. The HIR check requires actual direct reads.
pub(crate) fn repeated_bounds(code: &[ibex_bc::decode::DecodedInst]) -> bool {
    use ibex_bc::decode::DecodedOp::*;
    METHOD_LOOPS && code.len() <= 96
        && code.windows(2).filter(|p| matches!((p[0].op, p[1].op),
            (CallProp0 { dst, .. }, JLess { b, .. }) if b == dst)).nth(1).is_some()
        && code.iter().filter(|d| matches!(d.op, CallProp1 { .. })).nth(1).is_some()
        && code.iter().any(|d| matches!(d.op, Eq { .. } | Neq { .. }))
        && std::env::var_os("IBEX_JIT_NO_REPEATED_BOUNDS").is_none()
}

pub(crate) fn repeated_collection_reads(hir: &HirFunction) -> bool {
    let mut bounds = 0;
    let mut reads = 0;
    for inst in hir.insts.iter().filter(|i| !i.dead) {
        match inst.op {
            HirOp::ArrOrTaLen(v) if matches!(hir.inst(v).op, HirOp::GuardPackedValuesArr { .. }) => bounds += 1,
            HirOp::LoadPackedValuesElem { .. } => reads += 1,
            _ => {}
        }
    }
    bounds >= 2 && reads >= 2 && std::env::var_os("IBEX_JIT_NO_REPEATED_BOUNDS").is_none()
}

// @ref LLP 0032.003#2.1 — guard identity before a method call or in-place filter.
#[derive(Clone, Copy)]
pub(crate) struct IndexedReceiver {
    pub read: u32,
    pub length: Option<u32>,
}

pub(crate) fn indexed_receiver(code: &[ibex_bc::decode::DecodedInst]) -> Option<IndexedReceiver> {
    use ibex_bc::decode::DecodedOp::*;
    if !cfg!(all(feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))
        || code.len() > 64
    {
        return None;
    }
    let (_, p) = code.windows(4).enumerate().find(|&(i, p)| {
        let GetByVal { dst: value, obj: source, .. } = p[0].op else { return false };
        let (Eq { a, dst, .. } | Neq { a, dst, .. }) = p[1].op else { return false };
        value == a && dst != value
            && matches!(p[2].op, JTrue { cond, .. } | JFalse { cond, .. } if cond == dst)
            && (matches!(p[3].op, CallProp0 { obj, .. } | CallProp1 { obj, .. }
                | CallProp2 { obj, .. } if obj == value)
                || cfg!(any(target_arch = "x86_64", target_os = "macos")) && i > 0
                && matches!((code[i - 1].op, p[3].op, code.get(i + 4).map(|d| d.op)),
                    (GetById { dst: s, atom, obj: base, .. }, GetById { dst: d, atom: key, obj: owner, .. },
                     Some(PutByVal { obj, val, .. })) if (s, atom, base, d, val) == (source, key, owner, obj, value))
                && std::env::var_os("IBEX_JIT_NO_FILTER_ARRAY").is_none())
    })?;
    let GetByVal { key, .. } = p[0].op else { return None };
    let head = code.iter().filter(|d| d.pc > p[3].pc)
        .find_map(|d| d.op.jump_target().filter(|&t| t <= p[0].pc))?;
    if std::env::var_os("IBEX_JIT_NO_INDEX_EQ").is_some() { return None; }
    // A length compared against this index is a hint only. Check both
    // arrays independently, including when a getter changes the field.
    let length = code.windows(2).find(|q| {
        q[0].pc >= head && q[1].pc < p[0].pc
            && matches!((q[0].op, q[1].op), (GetLength { dst, .. }, JLess { a, b, .. })
                if a == key && b == dst)
    }).map(|q| q[0].pc as u32);
    Some(IndexedReceiver { read: p[0].pc as u32, length })
}

// @ref LLP 0032.003#2.1 — guard identity immediately after an indexed
// read or its inlined accessor, or between fields in a chain of record calls.
// A coercing case resumes at the comparison without replaying either read.
pub(crate) fn object_equality(
    hir: &mut HirFunction, bb: BlockId, pc: u32, op: &ibex_bc::decode::DecodedOp,
    [a, b]: [ValId; 2], deopt: u32, (receiver, fields, repeated): (Option<IndexedReceiver>, bool, bool),
) -> Option<ValId> {
    use ibex_bc::decode::DecodedOp;
    if !matches!(op, DecodedOp::Eq { .. } | DecodedOp::Neq { .. }) { return None; }
    let field = |v| matches!(hir.inst(v).op, HirOp::LoadObjSlot { .. } | HirOp::LoadObjSlotPoly { .. }
        | HirOp::GetById { .. }) || repeated && matches!(hir.inst(v).op, HirOp::LoadObjOverflowSlot { .. });
    let indexed = matches!(hir.inst(a).op, HirOp::LoadPackedValuesElem { .. })
        && hir.insts.last().is_some_and(|last| last.bc_pc == hir.inst(a).bc_pc
            && (matches!(last.op, HirOp::ChargeCallFuel { count: 1, .. })
                || last.val == a && receiver.is_some_and(|r| r.read == last.bc_pc)));
    if !(indexed || (fields || repeated) && field(a) && field(b)) { return None; }
    let a = ensure_tagged(hir, bb, pc, a);
    let b = ensure_tagged(hir, bb, pc, b);
    let cmp = HirOp::GuardObjectEq { a, b, neq: matches!(op, DecodedOp::Neq { .. }), deopt };
    let flag = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, cmp);
    Some(hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(flag)))
}

pub(crate) fn unbox_f64(
    hir: &mut HirFunction,
    bb: BlockId,
    pc: u32,
    v: ValId,
    deopt: u32,
) -> ValId {
    match hir.val_ty(v).repr {
        Repr::F64 => v,
        Repr::I32 | Repr::Bool => hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::I32ToF64(v)),
        _ => {
            if let HirOp::BoxBool(b) = hir.inst(v).op {
                return hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::I32ToF64(b));
            }
            let tv = ensure_tagged(hir, bb, pc, v);
            hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::GuardNum { val: tv, deopt })
        }
    }
}

pub(crate) fn unbox_i32(
    hir: &mut HirFunction,
    bb: BlockId,
    pc: u32,
    v: ValId,
    deopt: u32,
) -> ValId {
    match hir.val_ty(v).repr {
        Repr::I32 => v,
        Repr::F64 => hir.emit(bb, pc, ValueType::UNBOXED_I32, HirOp::F64ToI32(v)),
        _ => {
            let f = unbox_f64(hir, bb, pc, v, deopt);
            hir.emit(bb, pc, ValueType::UNBOXED_I32, HirOp::F64ToI32(f))
        }
    }
}

// @ref LLP 0032.003#22-geometry-loop-precision-fixes-rulesrs-buildrs-x86_64rs--benefits-both-arm-a--arm-b — preserve property keys before indexed accesses
pub(crate) fn unbox_index(
    hir: &mut HirFunction,
    bb: BlockId,
    pc: u32,
    v: ValId,
    deopt: u32,
) -> ValId {
    let val = match hir.val_ty(v).repr {
        Repr::I32 => return v,
        Repr::F64 => v,
        _ => {
            // Boolean keys name properties "true" and "false". Arithmetic unboxing
            // would turn them into the numeric keys 1 and 0.
            let tagged = ensure_tagged(hir, bb, pc, v);
            hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::GuardNum { val: tagged, deopt })
        }
    };
    hir.emit(bb, pc, ValueType::UNBOXED_I32, HirOp::GuardIndex { val, deopt })
}

/// Emit `GuardProtoEpoch` or `GuardObjShape + LoadObjSlot + GuardNativeFn` for an IC hint
/// pointing to a known `Math.*` native function.
pub(crate) fn emit_math_ic_guard(
    hir: &mut HirFunction,
    bb: BlockId,
    pc: u32,
    obj_val: ValId,
    hint: &IcHint,
    expected_bid: u32,
    deopt: u32,
) -> bool {
    match *hint {
        IcHint::ProtoMethod {
            proto_mutation_epoch,
            builtin_id,
        } if builtin_id == expected_bid => {
            hir.emit(
                bb,
                pc,
                ValueType::VOID,
                HirOp::GuardProtoEpoch {
                    expected: proto_mutation_epoch,
                    deopt,
                },
            );
            true
        }
        IcHint::OwnNativeFn {
            shape_id,
            slot,
            is_overflow,
            builtin_id,
        } if builtin_id == expected_bid => {
            let to = ensure_tagged(hir, bb, pc, obj_val);
            let g = hir.emit(
                bb,
                pc,
                ValueType {
                    shape_id,
                    ..ValueType::TAGGED_OBJECT
                },
                HirOp::GuardObjShape {
                    val: to,
                    shape_id,
                    min_inline_cap: if is_overflow { 0 } else { slot + 1 },
                    deopt,
                },
            );
            let nf = if is_overflow {
                hir.emit(
                    bb,
                    pc,
                    ValueType::ANY_TAGGED,
                    HirOp::LoadObjOverflowSlot {
                        obj: g,
                        ov_slot: slot,
                        deopt,
                    },
                )
            } else {
                hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::LoadObjSlot { obj: g, slot })
            };
            hir.emit(
                bb,
                pc,
                ValueType::VOID,
                HirOp::GuardNativeFn {
                    val: nf,
                    builtin_id,
                    deopt,
                },
            );
            true
        }
        _ => false,
    }
}

/// Lower a length read with guarded array or prototype getter specialization.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lower_get_length(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    snap: &FeedbackSnapshot,
    bb: BlockId,
    pc: u32,
    to: ValId,
    ta_kind: Option<u8>,
    packed_arr_kind: Option<u8>,
    character_loop: bool,
    cfg: &crate::build::BuildConfig,
    deopt: u32,
) -> ValId {
    let despec = cfg.despec_pcs.contains(&pc);
    if cfg.specialize_typed_loops && !despec {
        if let Some(kind) = ta_kind {
            let gta = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::GuardTypedArray { val: to, kind, deopt });
            let l32 = hir.emit(bb, pc, ValueType::i32_range(0, i32::MAX), HirOp::ArrOrTaLen(gta));
            return hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::I32ToF64(l32));
        }
        if let Some(ek) = packed_arr_kind {
            let ga = if ek == 0 {
                hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::GuardPackedDoubleArr { val: to, deopt })
            } else {
                hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::GuardPackedValuesArr { val: to, deopt })
            };
            let l32 = hir.emit(bb, pc, ValueType::i32_range(0, i32::MAX), HirOp::ArrOrTaLen(ga));
            return hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::I32ToF64(l32));
        }
    }
    if cfg.specialize_str_char_code && !despec && character_loop {
        let gs = hir.emit(bb, pc, ValueType::TAGGED_STRING, HirOp::GuardInlineAsciiStr { val: to, deopt });
        let len = hir.emit(bb, pc, ValueType::i32_range(0, i32::MAX), HirOp::InlineStrLen(gs));
        return hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::I32ToF64(len));
    }
    if cfg.specialize_pic_shapes && !despec
        && let Some((site, IcHint::ProtoJsGetter { recv_shape_id, proto_mutation_epoch, fn_id })) =
            snap.length_getter
        && pc == site && fn_id != hir.fn_id
        && let Some(result) = crate::build_inline::try_inline_proto_pure_leaf(
            hir, view, snap, bb, pc, to, recv_shape_id, proto_mutation_epoch, fn_id, &[], deopt,
        )
    {
        return result;
    }
    hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::GetLength { obj: to, deopt })
}

/// Lower `DecodedOp::GetByVal` with TypedArray, PackedArray, and ASCII String specialization.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lower_get_by_val(
    hir: &mut HirFunction,
    bb: BlockId,
    pc: u32,
    to: ValId,
    key_val: ValId,
    ta_kind: Option<u8>,
    packed_arr_kind: Option<u8>,
    is_ascii_str: bool,
    specialize_typed_loops: bool,
    specialize_str_char_code: bool,
    despec: bool,
    deopt: u32,
) -> ValId {
    let inferred_ta_kind = ta_kind.or_else(|| {
        if let HirOp::GuardTypedArray { kind, .. } = hir.inst(to).op {
            Some(kind)
        } else {
            None
        }
    });
    if specialize_typed_loops && !despec
        && let Some(kind) = inferred_ta_kind
    {
        let gta = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::GuardTypedArray { val: to, kind, deopt });
        let idx = unbox_index(hir, bb, pc, key_val, deopt);
        return hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::LoadTypedArrayElem { ta: gta, idx, kind, deopt });
    }
    if specialize_typed_loops
        && !despec
        && let Some(ek) = packed_arr_kind
    {
        let idx = unbox_index(hir, bb, pc, key_val, deopt);
        if ek == 0 {
            let ga = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::GuardPackedDoubleArr { val: to, deopt });
            return hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::LoadPackedDoubleElem { arr: ga, idx, deopt });
        }
        let ga = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::GuardPackedValuesArr { val: to, deopt });
        return hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::LoadPackedValuesElem { arr: ga, idx, deopt });
    }
    if specialize_str_char_code && is_ascii_str && !despec {
        let gs = hir.emit(bb, pc, ValueType::TAGGED_STRING, HirOp::GuardInlineAsciiStr { val: to, deopt });
        let idx = unbox_index(hir, bb, pc, key_val, deopt);
        let slen = hir.emit(bb, pc, ValueType::i32_range(0, i32::MAX), HirOp::InlineStrLen(gs));
        hir.emit(bb, pc, ValueType::VOID, HirOp::GuardBounds { idx, len: slen, deopt });
        let code = hir.emit(bb, pc, ValueType::i32_range(0, 255), HirOp::InlineStrCharCode { str_val: gs, idx });
        return hir.emit(bb, pc, ValueType::TAGGED_STRING, HirOp::AsciiCodeToStr { code, deopt });
    }
    let tk = ensure_tagged(hir, bb, pc, key_val);
    let op = HirOp::GetByVal { obj: to, key: tk, deopt, can_speculate: specialize_typed_loops && !despec };
    hir.emit(bb, pc, ValueType::ANY_TAGGED, op)
}

// @ref LLP 0032.003#2.3 — the target can change between lookup and call.
// Keep the original argument and receiver in the recovery map for coercion.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lower_unary_math(
    hir: &mut HirFunction,
    bb: BlockId,
    pc: u32,
    callee: ValId,
    bid: u32,
    arg: ValId,
    dst: u8,
    deopt: u32,
) -> Option<ValId> {
    use crate::abi::{BID_MATH_ABS, BID_MATH_FLOOR, BID_MATH_SQRT};
    let log = cfg!(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))
        && bid == ibex_vm::builtin_ids::BuiltinId::MathLog as u32
        && std::env::var_os("IBEX_JIT_NO_ARM_LOG").is_none();
    if !log && !matches!(bid, BID_MATH_ABS | BID_MATH_FLOOR | BID_MATH_SQRT) {
        return None;
    }
    hir.emit(bb, pc, ValueType::VOID, HirOp::GuardNativeFn { val: callee, builtin_id: bid, deopt });
    let op = if log {
        let arg = ensure_tagged(hir, bb, pc, arg);
        HirOp::CallBuiltinOp { bid: bid as u16, args: vec![arg], dst_bc_reg: dst, bc_pc: pc, deopt }
    } else {
        let x = unbox_f64(hir, bb, pc, arg, deopt);
        let op = match bid {
            BID_MATH_ABS => HirOp::F64Abs(x),
            BID_MATH_FLOOR => HirOp::F64Floor(x),
            _ => HirOp::F64Sqrt(x),
        };
        HirOp::BoxF64(hir.emit(bb, pc, ValueType::UNBOXED_F64, op))
    };
    Some(hir.emit(bb, pc, ValueType::TAGGED_NUMBER, op))
}

/// Specialize calls to known scalar math builtins.
#[allow(clippy::too_many_arguments)]
pub(crate) fn try_lower_known_math_call(
    hir: &mut HirFunction,
    bb: BlockId,
    pc: u32,
    tc: ValId,
    known_bid: Option<u32>,
    raw_args: &[ValId],
    deopt: u32,
) -> Option<ValId> {
    let bid = known_bid?;
    match bid {
        BID_MATH_MIN | BID_MATH_MAX if (2..=3).contains(&raw_args.len()) => {
            hir.emit(
                bb,
                pc,
                ValueType::VOID,
                HirOp::GuardNativeFn {
                    val: tc,
                    builtin_id: bid,
                    deopt,
                },
            );
            let mut acc = unbox_f64(hir, bb, pc, raw_args[0], deopt);
            for &arg in &raw_args[1..] {
                let fb = unbox_f64(hir, bb, pc, arg, deopt);
                let op = if bid == BID_MATH_MIN {
                    HirOp::F64Min { a: acc, b: fb }
                } else {
                    HirOp::F64Max { a: acc, b: fb }
                };
                acc = hir.emit(bb, pc, ValueType::UNBOXED_F64, op);
            }
            Some(acc)
        }
        BID_MATH_IMUL if raw_args.len() == 2 => {
            hir.emit(
                bb,
                pc,
                ValueType::VOID,
                HirOp::GuardNativeFn {
                    val: tc,
                    builtin_id: bid,
                    deopt,
                },
            );
            let ia = unbox_i32(hir, bb, pc, raw_args[0], deopt);
            let ib = unbox_i32(hir, bb, pc, raw_args[1], deopt);
            Some(hir.emit(
                bb,
                pc,
                ValueType::UNBOXED_I32,
                HirOp::I32Bin {
                    op: IntBinOp::Mul,
                    a: ia,
                    b: ib,
                },
            ))
        }
        BID_MATH_POW if raw_args.len() == 2 => {
            if !matches!(hir.inst(raw_args[1]).op, HirOp::ConstF64(b) if f64::from_bits(b) == 2.0) {
                #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
                let track = true;
                #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
                let track = hir.factory_loop;
                #[cfg(all(unix, feature = "jit", any(target_arch = "x86_64",
                    all(target_os = "macos", target_arch = "aarch64"))))]
                if track && hir.power_calls.len() < 4 {
                    hir.power_calls.push(pc);
                }
                return None;
            }
            let fa = unbox_f64(hir, bb, pc, raw_args[0], deopt);
            hir.emit(
                bb,
                pc,
                ValueType::VOID,
                HirOp::GuardNativeFn {
                    val: tc,
                    builtin_id: BID_MATH_POW,
                    deopt,
                },
            );
            Some(hir.emit(
                bb,
                pc,
                ValueType::UNBOXED_F64,
                HirOp::F64Bin {
                    op: NumBinOp::Mul,
                    a: fa,
                    b: fa,
                },
            ))
        }
        _ => None,
    }
}

/// Lower `CallProp2` (`obj.atom(a0, a1)`) with `Math.imul`/`Math.min`/`Math.max` + proto leaf inlining.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lower_call_prop2(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    snap: &FeedbackSnapshot,
    specialize_math: bool,
    bb: BlockId,
    pc: u32,
    post_pc: u32,
    dst: u8,
    obj_val: ValId,
    a0_val: ValId,
    a1_val: ValId,
    atom: u16,
    ic: u8,
    deopt: u32,
) -> ValId {
    let prop_name = view.string_to_rust(atom as u32);
    if specialize_math
        && let Some(hint) = snap.ic_hints.get(&ic)
    {
        if prop_name.as_deref() == Some("imul")
            && emit_math_ic_guard(hir, bb, pc, obj_val, hint, BID_MATH_IMUL, deopt)
        {
            let ia = unbox_i32(hir, bb, pc, a0_val, deopt);
            let ib = unbox_i32(hir, bb, pc, a1_val, deopt);
            return hir.emit(
                bb,
                pc,
                ValueType::UNBOXED_I32,
                HirOp::I32Bin {
                    op: IntBinOp::Mul,
                    a: ia,
                    b: ib,
                },
            );
        }
        if prop_name.as_deref() == Some("min")
            && emit_math_ic_guard(hir, bb, pc, obj_val, hint, BID_MATH_MIN, deopt)
        {
            let fa = unbox_f64(hir, bb, pc, a0_val, deopt);
            let fb = unbox_f64(hir, bb, pc, a1_val, deopt);
            return hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Min { a: fa, b: fb });
        }
        if prop_name.as_deref() == Some("max")
            && emit_math_ic_guard(hir, bb, pc, obj_val, hint, BID_MATH_MAX, deopt)
        {
            let fa = unbox_f64(hir, bb, pc, a0_val, deopt);
            let fb = unbox_f64(hir, bb, pc, a1_val, deopt);
            return hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Max { a: fa, b: fb });
        }
    }
    if let Some(&IcHint::ProtoJsMethod {
        recv_shape_id,
        proto_mutation_epoch,
        fn_id: callee_fn,
        ..
    }) = snap.ic_hints.get(&ic)
    {
        let to = ensure_tagged(hir, bb, pc, obj_val);
        if let Some(inlined) = crate::build_inline::try_inline_proto_pure_leaf(
            hir,
            view,
            snap,
            bb,
            pc,
            to,
            recv_shape_id,
            proto_mutation_epoch,
            callee_fn,
            &[a0_val, a1_val],
            deopt,
        ) {
            return inlined;
        }
    }
    let to = ensure_tagged(hir, bb, pc, obj_val);
    let va0 = ensure_tagged(hir, bb, pc, a0_val);
    let va1 = ensure_tagged(hir, bb, pc, a1_val);
    hir.emit(
        bb,
        pc,
        ValueType::ANY_TAGGED,
        HirOp::CallProp {
            obj: to,
            atom,
            ic,
            args: vec![va0, va1],
            dst_bc_reg: dst,
            bc_pc: pc,
            post_pc,
            deopt,
        },
    )
}

// @ref LLP 0032.002#2.3 — read a monomorphic own method at call time
#[allow(clippy::too_many_arguments)]
pub(crate) fn lower_call_prop0(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    snap: &FeedbackSnapshot,
    bb: BlockId,
    pc: u32,
    post_pc: u32,
    dst: u8,
    to: ValId,
    atom: u16,
    ic: u8,
    deopt: u32,
    cfg: &crate::build::BuildConfig,
) -> ValId {
    if let Some(&IcHint::ProtoJsMethod {
        recv_shape_id,
        proto_mutation_epoch,
        fn_id: callee_fn,
        ..
    }) = snap.ic_hints.get(&ic)
        && let Some(inlined) = crate::build_inline::try_inline_proto_pure_leaf(
            hir,
            view,
            snap,
            bb,
            pc,
            to,
            recv_shape_id,
            proto_mutation_epoch,
            callee_fn,
            &[],
            deopt,
        )
    {
        return inlined;
    }
    let op = if cfg.specialize_pic_shapes
        && !cfg.despec_pcs.contains(&pc)
        && let Some(&IcHint::MonoOwnInline { shape_id, slot }) = snap.ic_hints.get(&ic)
        && std::env::var_os("IBEX_JIT_NO_OWN_ZERO").is_none()
    {
        // Read the live slot, preserving the original receiver even if
        // GuardObjShape finds the slot on a separate properties object.
        let ty = ValueType { shape_id, ..ValueType::TAGGED_OBJECT };
        let guard = HirOp::GuardObjShape { val: to, shape_id, min_inline_cap: slot + 1, deopt };
        let obj = hir.emit(bb, pc, ty, guard);
        let callee = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::LoadObjSlot { obj, slot });
        HirOp::Call {
            callee, this_val: to, args: Vec::new(), dst_bc_reg: dst, bc_pc: pc, post_pc, deopt,
        }
    } else {
        HirOp::CallProp {
            obj: to, atom, ic, args: Vec::new(), dst_bc_reg: dst, bc_pc: pc, post_pc, deopt,
        }
    };
    hir.emit(bb, pc, ValueType::ANY_TAGGED, op)
}

/// Lower `CallProp1` (`obj.atom(a0)`) with `charCodeAt`, `Array.prototype.push`, `Math.{abs,floor,sqrt}`,
/// and monomorphic prototype leaf inlining!
#[allow(clippy::too_many_arguments)]
pub(crate) fn lower_call_prop1(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    snap: &FeedbackSnapshot,
    specialize_str_char_code: bool,
    specialize_math: bool,
    bb: BlockId,
    pc: u32,
    post_pc: u32,
    dst: u8,
    obj_val: ValId,
    a0_val: ValId,
    atom: u16,
    ic: u8,
    deopt: u32,
) -> ValId {
    use crate::abi::{BID_ARRAY_PUSH, BID_MATH_ABS, BID_MATH_FLOOR, BID_MATH_SQRT};
    let prop_name = view.string_to_rust(atom as u32);
    if specialize_str_char_code
        && prop_name.as_deref() == Some("charCodeAt")
        && let Some(&IcHint::StringMethod { proto_mutation_epoch }) = snap.ic_hints.get(&ic)
    {
        hir.emit(
            bb,
            pc,
            ValueType::VOID,
            HirOp::GuardProtoEpoch {
                expected: proto_mutation_epoch,
                deopt,
            },
        );
        let ts = ensure_tagged(hir, bb, pc, obj_val);
        let gs = hir.emit(
            bb,
            pc,
            ValueType::TAGGED_STRING,
            HirOp::GuardInlineAsciiStr { val: ts, deopt },
        );
        let idx = unbox_index(hir, bb, pc, a0_val, deopt);
        let slen = hir.emit(
            bb,
            pc,
            ValueType::i32_range(0, i32::MAX),
            HirOp::InlineStrLen(gs),
        );
        hir.emit(
            bb,
            pc,
            ValueType::VOID,
            HirOp::GuardBounds {
                idx,
                len: slen,
                deopt,
            },
        );
        return hir.emit(
            bb,
            pc,
            ValueType::i32_range(0, 255),
            HirOp::InlineStrCharCode { str_val: gs, idx },
        );
    }
    if prop_name.as_deref() == Some("push")
        && let Some(&IcHint::ProtoMethod {
            proto_mutation_epoch,
            builtin_id,
        }) = snap.ic_hints.get(&ic)
        && builtin_id == BID_ARRAY_PUSH
    {
        let to = ensure_tagged(hir, bb, pc, obj_val);
        let va0 = ensure_tagged(hir, bb, pc, a0_val);
        return hir.emit(
            bb,
            pc,
            ValueType::TAGGED_NUMBER,
            HirOp::ArrayPushRet {
                arr: to,
                val: va0,
                proto_epoch: proto_mutation_epoch,
                deopt,
            },
        );
    }
    if specialize_math
        && let Some(&IcHint::OwnNativeFn {
            shape_id,
            slot,
            is_overflow,
            builtin_id,
        }) = snap.ic_hints.get(&ic)
        && matches!(builtin_id, BID_MATH_ABS | BID_MATH_FLOOR | BID_MATH_SQRT)
    {
        let to = ensure_tagged(hir, bb, pc, obj_val);
        let g = hir.emit(
            bb,
            pc,
            ValueType {
                shape_id,
                ..ValueType::TAGGED_OBJECT
            },
            HirOp::GuardObjShape {
                val: to,
                shape_id,
                min_inline_cap: if is_overflow { 0 } else { slot + 1 },
                deopt,
            },
        );
        let nf = if is_overflow {
            hir.emit(
                bb,
                pc,
                ValueType::ANY_TAGGED,
                HirOp::LoadObjOverflowSlot {
                    obj: g,
                    ov_slot: slot,
                    deopt,
                },
            )
        } else {
            hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::LoadObjSlot { obj: g, slot })
        };
        hir.emit(
            bb,
            pc,
            ValueType::VOID,
            HirOp::GuardNativeFn {
                val: nf,
                builtin_id,
                deopt,
            },
        );
        let fa = unbox_f64(hir, bb, pc, a0_val, deopt);
        let res = match builtin_id {
            BID_MATH_ABS => hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Abs(fa)),
            BID_MATH_FLOOR => hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Floor(fa)),
            _ => hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Sqrt(fa)),
        };
        return hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(res));
    }
    if specialize_math
        && let Some(&IcHint::ProtoMethod {
            proto_mutation_epoch,
            builtin_id,
        }) = snap.ic_hints.get(&ic)
        && matches!(builtin_id, BID_MATH_ABS | BID_MATH_FLOOR | BID_MATH_SQRT)
    {
        hir.emit(
            bb,
            pc,
            ValueType::VOID,
            HirOp::GuardProtoEpoch {
                expected: proto_mutation_epoch,
                deopt,
            },
        );
        let fa = unbox_f64(hir, bb, pc, a0_val, deopt);
        let res = match builtin_id {
            BID_MATH_ABS => hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Abs(fa)),
            BID_MATH_FLOOR => hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Floor(fa)),
            _ => hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Sqrt(fa)),
        };
        return hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(res));
    }
    if let Some(&IcHint::ProtoJsMethod {
        recv_shape_id,
        proto_mutation_epoch,
        fn_id: callee_fn,
        ..
    }) = snap.ic_hints.get(&ic)
    {
        let to = ensure_tagged(hir, bb, pc, obj_val);
        if let Some(inlined) = crate::build_inline::try_inline_proto_pure_leaf(
            hir,
            view,
            snap,
            bb,
            pc,
            to,
            recv_shape_id,
            proto_mutation_epoch,
            callee_fn,
            &[a0_val],
            deopt,
        ) {
            return inlined;
        }
    }
    let to = ensure_tagged(hir, bb, pc, obj_val);
    let va0 = ensure_tagged(hir, bb, pc, a0_val);
    hir.emit(
        bb,
        pc,
        ValueType::ANY_TAGGED,
        HirOp::CallProp {
            obj: to,
            atom,
            ic,
            args: vec![va0],
            dst_bc_reg: dst,
            bc_pc: pc,
            post_pc,
            deopt,
        },
    )
}

/// Check whether `GetById(dst, obj, "charCodeAt")` at `di_idx` in `block_insts` is paired with a
/// `CallThis1(_, dst, obj, _)` before `dst` or `obj` is modified, `dst` is dead after the call,
/// and all intervening ops are pure/read-only (so `GetById` can be elided into `GuardProtoEpoch` +
/// `GuardInlineAsciiStr`).
pub(crate) fn is_paired_pure_char_code_at(
    block_insts: &[ibex_bc::decode::DecodedInst],
    di_idx: usize,
    dst: u8,
    obj: u8,
    nregs: usize,
    pc_to_bb: &std::collections::BTreeMap<usize, BlockId>,
    bc_live_in: &[ibex_aot::analyze::RegSet],
) -> bool {
    use ibex_bc::decode::DecodedOp;
    use ibex_aot::analyze::op_use_def;
    let mut call_idx_opt = None;
    for (off, later) in block_insts[di_idx + 1..].iter().enumerate() {
        if let DecodedOp::CallThis1 {
            callee: c2,
            this_r: t2,
            ..
        } = later.op
            && c2 == dst
            && t2 == obj
        {
            call_idx_opt = Some(di_idx + 1 + off);
            break;
        }
        let (reads, writes) = op_use_def(later.op, nregs as u16);
        if reads.contains(dst) || writes.contains(dst) || writes.contains(obj) {
            return false;
        }
    }
    let Some(call_idx) = call_idx_opt else {
        return false;
    };
    let mut overwritten_after = false;
    for later in &block_insts[call_idx + 1..] {
        let (reads, writes) = op_use_def(later.op, nregs as u16);
        if reads.contains(dst) {
            return false;
        }
        if writes.contains(dst) {
            overwritten_after = true;
            break;
        }
    }
    if !overwritten_after && let Some(last) = block_insts.last() {
        let nxt = last.pc + last.len;
        if let Some(t) = crate::build_cfg::branch_target(&last.op)
            && let Some(&tb) = pc_to_bb.get(&t)
            && bc_live_in[tb.0 as usize].contains(dst)
        {
            return false;
        }
        if !matches!(
            last.op,
            DecodedOp::Jmp { .. }
                | DecodedOp::Jmp32 { .. }
                | DecodedOp::Ret(_)
                | DecodedOp::RetUndef
                | DecodedOp::Throw(_)
                | DecodedOp::ThrowError { .. }
        ) && let Some(&fb) = pc_to_bb.get(&nxt)
            && bc_live_in[fb.0 as usize].contains(dst)
        {
            return false;
        }
    }
    block_insts[di_idx + 1..call_idx].iter().all(|m| {
        matches!(
            m.op,
            DecodedOp::Mov { .. }
                | DecodedOp::LoadI8 { .. }
                | DecodedOp::LoadI32 { .. }
                | DecodedOp::LoadZero(_)
                | DecodedOp::LoadConstF64 { .. }
                | DecodedOp::LoadCell { .. }
                | DecodedOp::Add { .. }
                | DecodedOp::AddN { .. }
                | DecodedOp::AddI8N { .. }
                | DecodedOp::Sub { .. }
                | DecodedOp::SubN { .. }
        )
    })
}

// @ref LLP 0032.003#2.2 — speculate on the indexed operand of a
// string character comparison. Both accesses keep their own guards.
pub(crate) fn character_loops(
    blocks: &[Vec<ibex_bc::decode::DecodedInst>],
    strings: &[bool],
) -> Vec<u32> {
    use ibex_bc::decode::DecodedOp::*;
    let mut hints = Vec::new();
    if !strings.contains(&true) || std::env::var_os("IBEX_JIT_NO_CHAR_LOOP").is_some() {
        return hints;
    }
    let code = blocks.iter().flatten().collect::<Vec<_>>();
    for (n, w) in code.windows(4).enumerate() {
        let [length, test, _, access] = w else {
            continue;
        };
        let GetLength { dst: len, obj } = length.op else {
            continue;
        };
        let JLess {
            a: index,
            b,
            target,
        } = test.op
        else {
            continue;
        };
        let GetByVal {
            dst: src,
            obj: base,
            key,
        } = access.op
        else {
            continue;
        };
        if target != access.pc || len != b || base != obj || key != index {
            continue;
        }
        if code[n + 4..].windows(2).take(32).any(|p| {
            let GetByVal { dst: ch, obj, .. } = p[0].op else {
                return false;
            };
            let (StrictEq { a, b, .. } | StrictNeq { a, b, .. }) = p[1].op else {
                return false;
            };
            strings.get(obj as usize) == Some(&true) && ((a, b) == (src, ch) || (a, b) == (ch, src))
        }) {
            hints.push(length.pc as u32);
            hints.push(access.pc as u32);
        }
    }
    hints
}

// @ref LLP 0032.003#2.2 — no tag dispatch or coercion remains if both
// values already passed numeric guards earlier in this straight-line block.
pub(crate) fn guarded_inputs(
    hir: &HirFunction,
    bb: BlockId,
    lhs: ValId,
    rhs: ValId,
) -> Option<(ValId, ValId)> {
    if hir.val_ty(lhs).is_known_number() || hir.val_ty(rhs).is_known_number() {
        return None;
    }
    let (mut left, mut right) = (None, None);
    for id in hir.blocks[bb.0 as usize].insts.iter().rev().take(32) {
        let inst = &hir.insts[id.0 as usize];
        let HirOp::GuardNum { val, .. } = inst.op else {
            continue;
        };
        if val == lhs {
            left = Some(inst.val);
        }
        if val == rhs {
            right = Some(inst.val);
        }
    }
    let inputs = (left?, right?);
    std::env::var_os("IBEX_JIT_NO_GUARDED_INPUTS")
        .is_none()
        .then_some(inputs)
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[path = "build_calls_tests.rs"]
mod tests;
