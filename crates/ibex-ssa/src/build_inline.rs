//! Speculative pure-leaf callee inlining (`build_inline.rs`) for `LLP 0029` Wave 2.
//!
//! Inlines small single-block, loop-free, pure same-module JS leaf functions (like Delaunator's
//! `inCircle(ax,ay,bx,by,cx,cy,px,py)`, `dist`, `circumradius`, `orient2d` fast path, or scalar
//! helpers) directly at the call site:
//! 1. Emits `GuardClosureFn { val: callee, fn_id: callee_fn_id, deopt }` — verifies exact closure
//!    identity, module ID, AND decrements exact call-entry fuel (`--budget` parity per `LLP 0029` §3.2!).
//! 2. Lowers the callee's single-block pure numeric/comparison/boolean bytecode straight into the
//!    caller's current SSA block using the caller's argument `ValId`s!
//! 3. Any unsupported opcode, branch, or non-numeric argument safely declines inlining (falling back
//!    to the fast direct JIT-to-JIT call sequence with zero semantic risk!).

use crate::abi::{VAL_ETAG_FALSE, VAL_ETAG_NULL, VAL_ETAG_TRUE, VAL_ETAG_UNDEFINED};
use crate::hir::{BlockId, CmpOp, HirFunction, HirOp, IntBinOp, NumBinOp, Repr, ValId, ValueType};
use crate::snapshot::{FeedbackSnapshot, IcHint};
use ibex_bc::decode::{DecodedOp, decode_all};
use ibex_bc::format::ModuleView;

/// Post-SSA leaf inliner: runs AFTER `simplify_trivial_block_params` so cross-block values like
/// `AllocClosure1` in `bb2` used by `Call` in `bb3`, or `EntryReg(r)` passed through default-param
/// merges (e.g. `quickselect(..., compare = defaultCompare)` where `compare` flows through `bb4 -> bb6 -> bb30 -> bb18`)
/// are directly visible as SSA definitions!
///
/// Replaces `HirOp::Call { callee, args, deopt, .. }` in place when `callee` resolves to a known
/// `AllocClosure1`/`AllocClosure`, `EntryReg(r)` in `snap.param_closures`, or `GetUpval`/`LoadCell`
/// in `snap.upval_closures` whose body is a small pure leaf (including monomorphic `GetById` reads!).
pub(crate) fn run_post_ssa_leaf_inlining(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    snap: &FeedbackSnapshot,
) -> usize {
    let mut inlined = 0usize;
    let nb = hir.blocks.len();
    for bi in 0..nb {
        let bb = BlockId(bi as u32);
        if !hir.blocks[bi].insts.iter().any(|id| {
            let inst = &hir.insts[id.0 as usize];
            !inst.dead && matches!(inst.op, HirOp::Call { .. })
        }) {
            continue;
        }
        let old_insts = hir.blocks[bi].insts.clone();
        let mut new_insts = Vec::with_capacity(old_insts.len());
        let mut changed = false;
        for &iid in &old_insts {
            let inst = hir.insts[iid.0 as usize].clone();
            if inst.dead {
                new_insts.push(iid);
                continue;
            }
            if let HirOp::Call {
                callee,
                this_val,
                ref args,
                deopt,
                bc_pc, post_pc,
                ..
            } = inst.op
                && (hir.entry_bc_pc == 0
                    || matches!(hir.inst(callee).op, HirOp::AllocClosure1 { .. }
                        | HirOp::AllocClosure { num_upvals: 0, .. }))
            {
                // Resolve `callee` (following trivial single-entry `BlockParam` chains up to 6 hops!).
                let (callee_fn, known_uv0, needs_guard) =
                    resolve_ssa_callee_hint(hir, callee, snap);
                let callee_fn = callee_fn.or_else(|| {
                    if snap.live_realm && needs_guard && !hir.has_exc_handlers {
                        snap.mono_callees.get(&post_pc).copied()
                    } else { None }
                });
                // @ref LLP 0032.003#2.1 — keep the separate lookup and verify
                // the saved closure, including when an argument changed its prototype.
                let receiver = if cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
                    && needs_guard && snap.live_realm && !hir.has_exc_handlers
                    && let HirOp::GetById { obj, ic, .. } = hir.inst(callee).op
                    && obj == this_val
                    && let Some(&IcHint::ProtoJsMethod { recv_shape_id, .. }) = snap.ic_hints.get(&ic)
                    && std::env::var_os("IBEX_JIT_NO_METHOD_LEAF").is_none()
                {
                    Some(recv_shape_id)
                } else {
                    None
                };
                if let Some(cfid) = callee_fn
                    && cfid != hir.fn_id
                    && let Some(meta) = view.function_meta(cfid)
                    && meta.exc_count == 0
                    && meta.code_len > 0
                    && meta.code_len <= 256
                    && meta.num_regs <= 32
                    && (meta.flags & (ibex_bc::FUNC_FLAG_CLASS_CTOR
                        | ibex_bc::FUNC_FLAG_ASYNC | ibex_bc::FUNC_FLAG_GENERATOR)) == 0
                    && let Some(code) = view.function_code(&meta)
                    && let Ok(cinsts) = decode_all(code)
                    && !cinsts.is_empty()
                    && cinsts.len() <= 80
                    && is_pure_leaf_body(&cinsts, known_uv0.is_some(),
                        receiver.is_some() && meta.flags == 0 && meta.num_upvalues == 0
                            && meta.num_params as usize == args.len(), true)
                    && callee_get_ids_have_inline_hints(&cinsts, cfid, snap)
                {
                    let saved_len = hir.blocks[bi].insts.len();
                    if needs_guard {
                        // @ref LLP 0032.003#2.1 — reserve room for the omitted
                        // predicate frame before any of its work is charged.
                        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
                        if args.len() == 2 && snap.mono_callees.get(&post_pc) == Some(&cfid) {
                            hir.type_frames.push((cfid, meta.num_regs));
                        }
                        hir.emit(
                            bb,
                            bc_pc,
                            ValueType::VOID,
                            HirOp::GuardClosureFn {
                                val: callee,
                                fn_id: cfid,
                                deopt,
                            },
                        );
                    }
                    let recv = receiver.filter(|_| cinsts.iter().any(|d| matches!(d.op, DecodedOp::LoadThis(_))))
                        .map(|shape_id| {
                            hir.emit(bb, bc_pc, ValueType::TAGGED_OBJECT,
                                HirOp::GuardObjShape { val: this_val, shape_id, min_inline_cap: 0, deopt });
                            this_val
                        });
                    let ret_val = lower_pure_leaf_body(
                        hir, view, bb, bc_pc, cfid, &meta, &cinsts, recv, args, known_uv0, Some(snap), deopt,
                    );
                    // Charge exact `-1` call-entry fuel AFTER all pure body guards so any deopt
                    // inside the leaf body never leaks fuel under `--step-fuel`!
                    hir.emit(bb, bc_pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 1, deopt });
                    // Tag result if original `Call` result was Tagged (so existing uses keep matching Repr).
                    let ret_tagged = match hir.val_ty(ret_val).repr {
                        Repr::Tagged => ret_val,
                        Repr::F64 => hir.emit(bb, bc_pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(ret_val)),
                        Repr::I32 => {
                            let f = hir.emit(bb, bc_pc, ValueType::UNBOXED_F64, HirOp::I32ToF64(ret_val));
                            hir.emit(bb, bc_pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(f))
                        }
                        Repr::Bool => hir.emit(bb, bc_pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(ret_val)),
                        _ => ret_val,
                    };
                    let emitted: Vec<crate::hir::InstId> = hir.blocks[bi].insts.drain(saved_len..).collect();
                    new_insts.extend_from_slice(&emitted);
                    hir.insts[iid.0 as usize].dead = true;
                    let old_v = inst.val;
                    for j in 0..hir.insts.len() {
                        if !hir.insts[j].dead {
                            hir.insts[j].op.rewrite_uses(|u| {
                                if *u == old_v {
                                    *u = ret_tagged;
                                }
                            });
                        }
                    }
                    for b in &mut hir.blocks {
                        match &mut b.term {
                            crate::hir::Terminator::Return(v) => {
                                if *v == old_v {
                                    *v = ret_tagged;
                                }
                            }
                            crate::hir::Terminator::Jump { args, .. } => {
                                for a in args {
                                    if *a == old_v {
                                        *a = ret_tagged;
                                    }
                                }
                            }
                            crate::hir::Terminator::Branch {
                                cond,
                                then_args,
                                else_args,
                                ..
                            } => {
                                if *cond == old_v {
                                    *cond = ret_tagged;
                                }
                                for a in then_args {
                                    if *a == old_v {
                                        *a = ret_tagged;
                                    }
                                }
                                for a in else_args {
                                    if *a == old_v {
                                        *a = ret_tagged;
                                    }
                                }
                            }
                            crate::hir::Terminator::Deopt { .. } => {}
                        }
                    }
                    for d in &mut hir.deopts {
                        for (_, v) in &mut d.reg_map {
                            if *v == old_v {
                                *v = ret_tagged;
                            }
                        }
                    }
                    changed = true;
                    inlined += 1;
                    continue;
                }
            }
            new_insts.push(iid);
        }
        if changed {
            hir.blocks[bi].insts = new_insts;
        }
    }
    inlined
}

pub(crate) fn resolve_ssa_callee_hint_pub(
    hir: &HirFunction,
    start: ValId,
    snap: &FeedbackSnapshot,
) -> (Option<u32>, Option<ValId>, bool) {
    resolve_ssa_callee_hint(hir, start, snap)
}

/// Trace an SSA `callee` value through loop-invariant / default-param `BlockParam`s via BFS back to
/// a known closure `fn_id` (`AllocClosure*`, `EntryReg(r)` in `param_closures`, or `GetUpval`/`LoadCell`
/// in `upval_closures`). Returns `(Some(fn_id), known_uv0, needs_guard)`.
fn resolve_ssa_callee_hint(
    hir: &HirFunction,
    start: ValId,
    snap: &FeedbackSnapshot,
) -> (Option<u32>, Option<ValId>, bool) {
    let mut visited = Vec::with_capacity(16);
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(start);
    let mut best_upval: Option<u32> = None;
    while let Some(v) = queue.pop_front() {
        if visited.contains(&v) || visited.len() >= 32 {
            continue;
        }
        visited.push(v);
        match hir.inst(v).op {
            HirOp::AllocClosure1 { fn_id, uv0, .. } if visited.len() == 1 => {
                return (Some(fn_id as u32), Some(uv0), false);
            }
            HirOp::AllocClosure {
                fn_id,
                num_upvals: 0,
                ..
            } if visited.len() == 1 => {
                return (Some(fn_id as u32), None, false);
            }
            HirOp::EntryReg(r) => {
                if snap.param_closures_poly2.contains_key(&r) {
                    // Explicitly polymorphic 2-way callback param — let `run_post_ssa_poly2_callback_inlining`
                    // emit a non-deopting 3-way diamond instead of falling back to default-param upval!
                    return (None, None, true);
                }
                if let Some(&cfid) = snap.param_closures.get(&r) {
                    return (Some(cfid), None, true);
                }
            }
            HirOp::GetUpval(u) => {
                if let Some(&cfid) = snap.upval_closures.get(&u)
                    && best_upval.is_none()
                {
                    best_upval = Some(cfid);
                }
            }
            HirOp::GetById { ic, .. } => {
                // Recognize `const fn = this.toBBox; fn(x)` where `ic` cached `ProtoJsMethod` (`fn#93` = `x => x`)!
                if let Some(&IcHint::ProtoJsMethod { fn_id: cfid, .. }) = snap.ic_hints.get(&ic)
                    && best_upval.is_none()
                {
                    best_upval = Some(cfid);
                }
            }
            HirOp::LoadCell(c) => {
                queue.push_back(c);
            }
            HirOp::BlockParam { block, .. } => {
                // Use live position in `blocks[block].params` (NOT `idx`, which can be stale after
                // dead-BlockParam pruning in `rules::eliminate_dead_insts`!).
                let Some(pi) = hir.blocks[block.0 as usize]
                    .params
                    .iter()
                    .position(|&p| p == v)
                else {
                    continue;
                };
                for b in &hir.blocks {
                    let mut enqueue = |tgt: BlockId, args: &[ValId]| {
                        if tgt == block && pi < args.len() {
                            let a = args[pi];
                            if !visited.contains(&a) {
                                queue.push_back(a);
                            }
                        }
                    };
                    match &b.term {
                        crate::hir::Terminator::Jump { target, args, .. } => enqueue(*target, args),
                        crate::hir::Terminator::Branch {
                            then_bb,
                            then_args,
                            else_bb,
                            else_args,
                            ..
                        } => {
                            enqueue(*then_bb, then_args);
                            enqueue(*else_bb, else_args);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(cfid) = best_upval {
        return (Some(cfid), None, true);
    }
    (None, None, true)
}

/// Try to speculatively inline a small single-block OR 1-diamond (`if (cond) { ... }`)
/// same-module JS prototype method (`C.prototype.m(...)`, observed via `IcHint::ProtoJsMethod`)
/// or closure leaf!
///
/// Supports straight-line leaves AND simple side-effecting TypedArray methods like Delaunator's
/// `_link(a, b) { this._halfedges[a] = b; if (b !== -1) this._halfedges[b] = a; }`?
/// Wait: single-block pure leaves (arithmetic + `GetById` + `LoadThis`) are handled here;
/// `try_inline_proto_pure_leaf` also guards `recv_shape_id` + `proto_mutation_epoch` (LICM-hoistable!).
#[allow(clippy::too_many_arguments)]
pub(crate) fn try_inline_proto_pure_leaf(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    snap: &FeedbackSnapshot,
    bb: BlockId,
    call_pc: u32,
    recv_val: ValId,
    recv_shape_id: u32,
    proto_mutation_epoch: u32,
    callee_fn_id: u32,
    arg_vals: &[ValId],
    deopt: u32,
) -> Option<ValId> {
    let meta = view.function_meta(callee_fn_id)?;
    if meta.exc_count > 0
        || meta.code_len == 0
        || meta.code_len > 256
        || meta.num_regs > 32
        || (meta.flags & ibex_bc::FUNC_FLAG_CLASS_CTOR) != 0
    {
        return None;
    }
    let code = view.function_code(&meta)?;
    let insts = decode_all(code).ok()?;
    if insts.is_empty() || insts.len() > 80 {
        return None;
    }
    // @ref LLP 0032.003#2.1 — direct field reads in a collection search.
    // The index argument must survive both LoadThis and the field load.
    if cfg!(all(unix, feature = "jit", any(target_arch = "x86_64", target_arch = "aarch64"))) && snap.live_realm
        && !hir.has_exc_handlers && meta.flags == 0 && meta.num_upvalues == 0
        && meta.num_params as usize == arg_vals.len() && hir.num_ics <= 32
        && let Some(op) = crate::build_inline_helpers::field_result(&insts, snap, callee_fn_id)
        && matches!(op, DecodedOp::GetLength { .. } | DecodedOp::GetByVal { .. })
        && let DecodedOp::GetById { obj, dst, ic, .. } = insts[1].op
        && let Some(&IcHint::MonoOwnInline { shape_id, slot }) = snap.callee_ic_hints.get(&(callee_fn_id, ic))
        && recv_shape_id == shape_id
        && (matches!(op, DecodedOp::GetLength { .. }) && arg_vals.is_empty()
            || matches!(op, DecodedOp::GetByVal { key: 0, .. }) && arg_vals.len() == 1 && obj != 0 && dst != 0)
        && let Some(caller) = view.function_meta(hir.fn_id)
        && caller.code_len <= 384
        && let Ok(code) = decode_all(view.function_code(&caller)?)
        && code.iter().any(|d| d.op.jump_target().is_some_and(|t| t <= d.pc))
        && (caller.code_len <= 180 && hir.num_ics <= 8
            && code.iter().any(|d| matches!(d.op, DecodedOp::Eq { .. } | DecodedOp::Neq { .. }))
            || crate::build_calls::repeated_bounds(&code))
        && std::env::var_os("IBEX_JIT_NO_INDEX_EQ").is_none()
        && std::env::var_os("IBEX_JIT_NO_ARRAY_ACCESSOR").is_none()
    {
        hir.emit(bb, call_pc, ValueType::VOID, HirOp::GuardProtoEpoch { expected: proto_mutation_epoch, deopt });
        let value = hir.emit(bb, call_pc, ValueType::TAGGED_OBJECT, HirOp::GuardObjShape { val: recv_val, shape_id, min_inline_cap: slot + 1, deopt });
        let val = hir.emit(bb, call_pc, ValueType::ANY_TAGGED, HirOp::LoadObjSlot { obj: value, slot });
        let arr = hir.emit(bb, call_pc, ValueType::TAGGED_OBJECT, HirOp::GuardPackedValuesArr { val, deopt });
        let result = if arg_vals.is_empty() {
            let len = hir.emit(bb, call_pc, ValueType::i32_range(0, i32::MAX), HirOp::ArrOrTaLen(arr));
            hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::I32ToF64(len))
        } else {
            let idx = crate::build_calls::unbox_index(hir, bb, call_pc, arg_vals[0], deopt);
            hir.emit(bb, call_pc, ValueType::ANY_TAGGED, HirOp::LoadPackedValuesElem { arr, idx, deopt })
        };
        hir.emit(bb, call_pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 1, deopt });
        return Some(result);
    }
    if !is_pure_leaf_body(&insts, false, true, true) {
        return None;
    }
    if !callee_get_ids_have_inline_hints(&insts, callee_fn_id, snap) {
        return None;
    }
    // Emit LICM-hoistable guards FIRST (zero side effects if they deopt!).
    hir.emit(
        bb,
        call_pc,
        ValueType::VOID,
        HirOp::GuardProtoEpoch {
            expected: proto_mutation_epoch,
            deopt,
        },
    );
    hir.emit(
        bb,
        call_pc,
        ValueType {
            shape_id: recv_shape_id,
            ..ValueType::TAGGED_OBJECT
        },
        HirOp::GuardObjShape {
            val: recv_val,
            shape_id: recv_shape_id,
            min_inline_cap: 0,
            deopt,
        },
    );
    let ret_val = lower_pure_leaf_body(
        hir, view, bb, call_pc, callee_fn_id, &meta, &insts, Some(recv_val), arg_vals, None, Some(snap), deopt,
    );
    // Charge exact `-1` call-entry fuel AFTER all pure guards (deopts cleanly to `call_pc` if fuel <= 1!).
    hir.emit(
        bb,
        call_pc,
        ValueType::VOID,
        HirOp::ChargeCallFuel { count: 1, deopt },
    );
    Some(ret_val)
}

pub(crate) fn callee_get_ids_have_inline_hints(
    insts: &[ibex_bc::decode::DecodedInst],
    callee_fn_id: u32,
    snap: &FeedbackSnapshot,
) -> bool {
    for di in insts {
        if let DecodedOp::GetById { ic, .. } = di.op
            && !matches!(
                snap.callee_ic_hints.get(&(callee_fn_id, ic)),
                Some(IcHint::MonoOwnInline { .. } | IcHint::PolyOwnInline { .. })
            )
        {
            return false;
        }
    }
    true
}

pub(crate) fn is_pure_leaf_body(
    insts: &[ibex_bc::decode::DecodedInst],
    allow_uv0: bool,
    allow_this: bool,
    allow_get_id: bool,
) -> bool {
    let last_idx = insts.len() - 1;
    for (i, di) in insts.iter().enumerate() {
        if i == last_idx {
            if !matches!(di.op, DecodedOp::Ret(_) | DecodedOp::RetUndef) {
                return false;
            }
            continue;
        }
        let ok = matches!(
            di.op,
            DecodedOp::Mov { .. }
                | DecodedOp::LoadUndef(_)
                | DecodedOp::LoadNull(_)
                | DecodedOp::LoadTrue(_)
                | DecodedOp::LoadFalse(_)
                | DecodedOp::LoadZero(_)
                | DecodedOp::LoadI8 { .. }
                | DecodedOp::LoadI32 { .. }
                | DecodedOp::LoadConstF64 { .. }
                | DecodedOp::Add { .. }
                | DecodedOp::AddN { .. }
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
                | DecodedOp::BitNot { .. }
                | DecodedOp::Shl { .. }
                | DecodedOp::ShlI8 { .. }
                | DecodedOp::Shr { .. }
                | DecodedOp::ShrI8 { .. }
                | DecodedOp::Lt { .. }
                | DecodedOp::Le { .. }
                | DecodedOp::Gt { .. }
                | DecodedOp::Ge { .. }
                | DecodedOp::StrictEq { .. }
                | DecodedOp::StrictNeq { .. }
                | DecodedOp::Not { .. }
        ) || matches!(di.op, DecodedOp::UShrI8 { imm, .. } if imm & 31 != 0)
            || (allow_uv0 && matches!(di.op, DecodedOp::GetUpval { idx: 0, .. }))
            || (allow_this && matches!(di.op, DecodedOp::LoadThis(_)))
            || (allow_get_id && matches!(di.op, DecodedOp::GetById { .. }));
        if !ok {
            return false;
        }
    }
    true
}

/// Try to speculatively inline a small single-block pure same-module leaf function `callee_fn_id`
/// into `hir` at `(bb, call_pc)` with arguments `arg_vals`.
///
/// Returns `Some(ret_val)` on success (having emitted `GuardClosureFn` + the callee's SSA ops),
/// or `None` without mutating `hir` if `callee_fn_id` is not an eligible pure straight-line leaf!
#[allow(clippy::too_many_arguments)]
pub(crate) fn try_inline_pure_leaf(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    snap: &FeedbackSnapshot,
    bb: BlockId,
    call_pc: u32,
    callee_val: ValId,
    callee_fn_id: u32,
    arg_vals: &[ValId],
    known_uv0: Option<ValId>,
    deopt: u32,
) -> Option<ValId> {
    let meta = view.function_meta(callee_fn_id)?;
    // Must be a small, non-ctor, exception-free, single-block leaf (`<= 256` bytes, `<= 32` regs).
    if meta.exc_count > 0
        || meta.code_len == 0
        || meta.code_len > 256
        || meta.num_regs > 32
        || (meta.flags & ibex_bc::FUNC_FLAG_CLASS_CTOR) != 0
    {
        return None;
    }
    let code = view.function_code(&meta)?;
    let insts = decode_all(code).ok()?;
    if insts.is_empty() || insts.len() > 80 {
        return None;
    }
    let mut known_uv0 = known_uv0;
    if known_uv0.is_none()
        && let HirOp::AllocClosure1 { fn_id: afid, uv0, .. } = hir.inst(callee_val).op
        && afid as u32 == callee_fn_id
    {
        known_uv0 = Some(uv0);
    }
    // @ref LLP 0032.003#2.1 — a hook or a missed constructor lookup exits
    // at this call, before any effect and before charging for the entry.
    #[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
    if snap.live_realm && !hir.has_exc_handlers && meta.flags == 0
        && meta.num_upvalues == 0 && meta.num_params == 1
        && let [lhs] = arg_vals
        && hir.val_ty(*lhs).repr == Repr::Tagged
        && let Some(ic) = instance_leaf(&insts)
        && snap.mono_callees.values().any(|&id| id == callee_fn_id)
        && std::env::var_os("IBEX_JIT_NO_INSTANCE_LEAF").is_none()
    {
        let hint = *snap.callee_ic_hints.get(&(callee_fn_id, ic))?;
        let rhs = crate::build_calls::load_own_global(hir, bb, call_pc, hint, deopt)?;
        hir.emit(bb, call_pc, ValueType::VOID,
            HirOp::GuardClosureFn { val: callee_val, fn_id: callee_fn_id, deopt });
        let result = hir.emit(bb, call_pc, ValueType::UNBOXED_BOOL,
            HirOp::TaggedInstanceOf { lhs: *lhs, rhs, inline_regs: meta.num_regs, deopt });
        hir.emit(bb, call_pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 1, deopt });
        return Some(result);
    }
    // @ref LLP 0032.003#2.1 — reserve the same guest frame as an ordinary
    // call. No conversion or user code can run in the predicate.
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    if snap.live_realm && !hir.has_exc_handlers && meta.flags == 0
        && meta.num_upvalues == 0 && meta.num_params == 1
        && let [arg] = arg_vals
        && hir.val_ty(*arg).repr == Repr::Tagged
        && snap.mono_callees.values().any(|&id| id == callee_fn_id)
        && let Some((_, tag)) = type_predicate(view, &insts)
    {
        hir.type_frames.push((callee_fn_id, meta.num_regs));
        hir.emit(bb, call_pc, ValueType::VOID,
            HirOp::GuardClosureFn { val: callee_val, fn_id: callee_fn_id, deopt });
        let result = hir.emit(bb, call_pc, ValueType::UNBOXED_BOOL,
            HirOp::TaggedIsTypeOf { val: *arg, tag });
        hir.emit(bb, call_pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 1, deopt });
        return Some(result);
    }
    if !is_pure_leaf_body(&insts, known_uv0.is_some(), false, true) {
        return None;
    }
    if !callee_get_ids_have_inline_hints(&insts, callee_fn_id, snap) {
        return None;
    }
    // Guard closure identity & shape BEFORE decrementing call-entry fuel!
    // Emit `GuardClosureFn` AFTER pure body ops only when no `GetById` (or use `GuardClosureFn`
    // after lowering): Wait — all `GuardObjShape`/`GuardNum`/`LoadObjSlot` ops are side-effect-free
    // (only read memory and jump to `deopt` on mismatch). Wait: if `callee_val` was NOT `callee_fn_id`
    // and `arg` was not an object, `GuardObjShape` would simply deopt to `call_pc` too — same result!
    // Putting `GuardClosureFn` + `ChargeCallFuel` LAST ensures `fuel_budget_left` is NEVER
    // decremented if a shape or numeric guard inside the body fails and deopts back to `call_pc`!
    let ret_val = lower_pure_leaf_body(
        hir, view, bb, call_pc, callee_fn_id, &meta, &insts, None, arg_vals, known_uv0, Some(snap), deopt,
    );
    hir.emit(
        bb,
        call_pc,
        ValueType::VOID,
        HirOp::GuardClosureFn {
            val: callee_val,
            fn_id: callee_fn_id,
            deopt,
        },
    );
    hir.emit(
        bb,
        call_pc,
        ValueType::VOID,
        HirOp::ChargeCallFuel { count: 1, deopt },
    );
    Some(ret_val)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn lower_pure_leaf_body(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    bb: BlockId,
    call_pc: u32,
    callee_fn_id: u32,
    meta: &ibex_bc::format::FunctionMeta,
    insts: &[ibex_bc::decode::DecodedInst],
    recv_val: Option<ValId>,
    arg_vals: &[ValId],
    known_uv0: Option<ValId>,
    snap: Option<&FeedbackSnapshot>,
    deopt: u32,
) -> ValId {

    let nregs = meta.num_regs as usize;
    let undef = hir.emit(bb, call_pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_UNDEFINED));
    let mut cregs: Vec<ValId> = vec![undef; nregs];
    for (i, &av) in arg_vals.iter().enumerate() {
        if i < nregs {
            cregs[i] = av;
        }
    }

    let ensure_f64 = |hir: &mut HirFunction, v: ValId| -> ValId {
        match hir.val_ty(v).repr {
            Repr::F64 => v,
            Repr::I32 => hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::I32ToF64(v)),
            _ => {
                let tv = match hir.val_ty(v).repr {
                    Repr::Tagged => v,
                    Repr::Bool => hir.emit(bb, call_pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(v)),
                    _ => v,
                };
                hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::GuardNum { val: tv, deopt })
            }
        }
    };
    let ensure_i32 = |hir: &mut HirFunction, v: ValId| -> ValId {
        match hir.val_ty(v).repr {
            Repr::I32 => v,
            Repr::F64 => hir.emit(bb, call_pc, ValueType::UNBOXED_I32, HirOp::F64ToI32(v)),
            _ => {
                let f = ensure_f64(hir, v);
                hir.emit(bb, call_pc, ValueType::UNBOXED_I32, HirOp::F64ToI32(f))
            }
        }
    };
    let ensure_tag = |hir: &mut HirFunction, v: ValId| -> ValId {
        match hir.val_ty(v).repr {
            Repr::Tagged => v,
            Repr::F64 => hir.emit(bb, call_pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(v)),
            Repr::I32 => {
                let f = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::I32ToF64(v));
                hir.emit(bb, call_pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(f))
            }
            Repr::Bool => hir.emit(bb, call_pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(v)),
            _ => v,
        }
    };

    let mut ret_val = undef;
    for di in insts {
        match di.op {
            DecodedOp::Ret(r) => {
                ret_val = cregs[r as usize];
            }
            DecodedOp::RetUndef => {
                ret_val = undef;
            }
            DecodedOp::Mov { dst, src } => cregs[dst as usize] = cregs[src as usize],
            DecodedOp::LoadThis(d) => {
                cregs[d as usize] = recv_val.unwrap_or(undef);
            }
            DecodedOp::GetUpval { dst, idx: 0 } => {
                cregs[dst as usize] = known_uv0.unwrap_or(undef);
            }
            DecodedOp::GetLength { dst, obj } => {
                let to = ensure_tag(hir, cregs[obj as usize]);
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::TAGGED_NUMBER, HirOp::GetLength { obj: to, deopt });
            }
            DecodedOp::GetById { dst, obj, ic, .. } => {
                let to = ensure_tag(hir, cregs[obj as usize]);
                match snap.and_then(|s| s.callee_ic_hints.get(&(callee_fn_id, ic)).copied()) {
                    Some(IcHint::MonoOwnInline { shape_id, slot }) => {
                        let g = hir.emit(
                            bb,
                            call_pc,
                            ValueType {
                                shape_id,
                                ..ValueType::TAGGED_OBJECT
                            },
                            HirOp::GuardObjShape {
                                val: to,
                                shape_id,
                                min_inline_cap: slot + 1,
                                deopt,
                            },
                        );
                        cregs[dst as usize] = hir.emit(
                            bb,
                            call_pc,
                            ValueType::ANY_TAGGED,
                            HirOp::LoadObjSlot { obj: g, slot },
                        );
                    }
                    Some(IcHint::PolyOwnInline { slots }) => {
                        cregs[dst as usize] = hir.emit(
                            bb,
                            call_pc,
                            ValueType::ANY_TAGGED,
                            HirOp::LoadObjSlotPoly {
                                obj: to,
                                slots,
                                deopt,
                            },
                        );
                    }
                    _ => {
                        cregs[dst as usize] = undef;
                    }
                }
            }
            DecodedOp::LoadUndef(d) => cregs[d as usize] = undef,
            DecodedOp::LoadNull(d) => {
                cregs[d as usize] = hir.emit(bb, call_pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_NULL));
            }
            DecodedOp::LoadTrue(d) => {
                cregs[d as usize] = hir.emit(bb, call_pc, ValueType::TAGGED_BOOL, HirOp::ConstTagged(VAL_ETAG_TRUE));
            }
            DecodedOp::LoadFalse(d) => {
                cregs[d as usize] = hir.emit(bb, call_pc, ValueType::TAGGED_BOOL, HirOp::ConstTagged(VAL_ETAG_FALSE));
            }
            DecodedOp::LoadZero(d) => {
                cregs[d as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::ConstF64(0.0f64.to_bits()));
            }
            DecodedOp::LoadI8 { dst, imm } => {
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
            }
            DecodedOp::LoadI32 { dst, imm } => {
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
            }
            DecodedOp::LoadConstF64 { dst, idx } => {
                let bits = view.const_f64(idx).unwrap_or(0.0).to_bits();
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::ConstF64(bits));
            }
            DecodedOp::Add { dst, a, b } | DecodedOp::AddN { dst, a, b } => {
                let fa = ensure_f64(hir, cregs[a as usize]);
                let fb = ensure_f64(hir, cregs[b as usize]);
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Add, a: fa, b: fb });
            }
            DecodedOp::IncDec { dst, old, delta } => {
                cregs[dst as usize] = crate::build_inline_helpers::inc_dec(hir, bb, call_pc, cregs[old as usize], delta, deopt);
            }
            DecodedOp::AddI8N { dst, src, imm } => {
                let fa = ensure_f64(hir, cregs[src as usize]);
                let fb = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Add, a: fa, b: fb });
            }
            DecodedOp::Sub { dst, a, b } | DecodedOp::SubN { dst, a, b } => {
                let fa = ensure_f64(hir, cregs[a as usize]);
                let fb = ensure_f64(hir, cregs[b as usize]);
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Sub, a: fa, b: fb });
            }
            DecodedOp::Mul { dst, a, b } | DecodedOp::MulN { dst, a, b } => {
                let fa = ensure_f64(hir, cregs[a as usize]);
                let fb = ensure_f64(hir, cregs[b as usize]);
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Mul, a: fa, b: fb });
            }
            DecodedOp::Div { dst, a, b } | DecodedOp::DivN { dst, a, b } => {
                let fa = ensure_f64(hir, cregs[a as usize]);
                let fb = ensure_f64(hir, cregs[b as usize]);
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Div, a: fa, b: fb });
            }
            DecodedOp::Mod { dst, a, b } => {
                let fa = ensure_f64(hir, cregs[a as usize]);
                let fb = ensure_f64(hir, cregs[b as usize]);
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Mod, a: fa, b: fb });
            }
            DecodedOp::Neg { dst, src } => {
                let fa = ensure_f64(hir, cregs[src as usize]);
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_F64, HirOp::F64Neg(fa));
            }
            DecodedOp::BitAnd { dst, a, b }
            | DecodedOp::BitOr { dst, a, b }
            | DecodedOp::BitXor { dst, a, b }
            | DecodedOp::Shl { dst, a, b }
            | DecodedOp::Shr { dst, a, b }
            | DecodedOp::UShr { dst, a, b } => {
                let ia = ensure_i32(hir, cregs[a as usize]);
                let ib = ensure_i32(hir, cregs[b as usize]);
                let iop = match di.op {
                    DecodedOp::BitAnd { .. } => IntBinOp::BitAnd,
                    DecodedOp::BitOr { .. } => IntBinOp::BitOr,
                    DecodedOp::BitXor { .. } => IntBinOp::BitXor,
                    DecodedOp::Shl { .. } => IntBinOp::Shl,
                    DecodedOp::Shr { .. } => IntBinOp::Shr,
                    _ => IntBinOp::UShr,
                };
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_I32, HirOp::I32Bin { op: iop, a: ia, b: ib });
            }
            DecodedOp::BitAndI8N { dst, src, imm } => {
                let ia = ensure_i32(hir, cregs[src as usize]);
                let ib = hir.emit(bb, call_pc, ValueType::i32_range(imm as i32, imm as i32), HirOp::ConstI32(imm as i32));
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_I32, HirOp::I32Bin { op: IntBinOp::BitAnd, a: ia, b: ib });
            }
            DecodedOp::BitAndU16N { dst, src, imm } => {
                let ia = ensure_i32(hir, cregs[src as usize]);
                let ib = hir.emit(bb, call_pc, ValueType::i32_range(imm as i32, imm as i32), HirOp::ConstI32(imm as i32));
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_I32, HirOp::I32Bin { op: IntBinOp::BitAnd, a: ia, b: ib });
            }
            DecodedOp::ShlI8 { dst, src, imm } | DecodedOp::ShrI8 { dst, src, imm } | DecodedOp::UShrI8 { dst, src, imm } => {
                let ia = ensure_i32(hir, cregs[src as usize]);
                let ib = hir.emit(bb, call_pc, ValueType::i32_range(imm as i32, imm as i32), HirOp::ConstI32(imm as i32));
                let iop = match di.op {
                    DecodedOp::ShlI8 { .. } => IntBinOp::Shl,
                    DecodedOp::ShrI8 { .. } => IntBinOp::Shr,
                    _ => IntBinOp::UShr,
                };
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_I32, HirOp::I32Bin { op: iop, a: ia, b: ib });
            }
            DecodedOp::BitNot { dst, src } => {
                let ia = ensure_i32(hir, cregs[src as usize]);
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::UNBOXED_I32, HirOp::I32BitNot(ia));
            }
            DecodedOp::Lt { dst, a, b }
            | DecodedOp::Le { dst, a, b }
            | DecodedOp::Gt { dst, a, b }
            | DecodedOp::Ge { dst, a, b } => {
                let fa = ensure_f64(hir, cregs[a as usize]);
                let fb = ensure_f64(hir, cregs[b as usize]);
                let cop = match di.op {
                    DecodedOp::Lt { .. } => CmpOp::Lt,
                    DecodedOp::Le { .. } => CmpOp::Le,
                    DecodedOp::Gt { .. } => CmpOp::Gt,
                    _ => CmpOp::Ge,
                };
                let b_res = hir.emit(bb, call_pc, ValueType::UNBOXED_BOOL, HirOp::F64Cmp { op: cop, a: fa, b: fb });
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(b_res));
            }
            DecodedOp::StrictEq { dst, a, b } => {
                let ta = ensure_tag(hir, cregs[a as usize]);
                let tb = ensure_tag(hir, cregs[b as usize]);
                let b_res = hir.emit(bb, call_pc, ValueType::UNBOXED_BOOL, HirOp::TaggedStrictEq { a: ta, b: tb });
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(b_res));
            }
            DecodedOp::StrictNeq { dst, a, b } => {
                let ta = ensure_tag(hir, cregs[a as usize]);
                let tb = ensure_tag(hir, cregs[b as usize]);
                let b_res = hir.emit(bb, call_pc, ValueType::UNBOXED_BOOL, HirOp::TaggedStrictNeq { a: ta, b: tb });
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(b_res));
            }
            DecodedOp::Not { dst, src } => {
                let tb = match hir.val_ty(cregs[src as usize]).repr {
                    Repr::Bool => cregs[src as usize],
                    _ => {
                        let tv = ensure_tag(hir, cregs[src as usize]);
                        hir.emit(bb, call_pc, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(tv))
                    }
                };
                let one = hir.emit(bb, call_pc, ValueType::i32_range(1, 1), HirOp::ConstI32(1));
                let inv = hir.emit(bb, call_pc, ValueType::UNBOXED_BOOL, HirOp::I32Bin { op: IntBinOp::BitXor, a: tb, b: one });
                cregs[dst as usize] = hir.emit(bb, call_pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(inv));
            }
            _ => unreachable!(),
        }
    }

    ret_val
}

#[cfg(feature = "jit")]
pub(crate) fn instance_leaf(code: &[ibex_bc::decode::DecodedInst]) -> Option<u8> {
    let [get, test, ret] = code else { return None };
    let DecodedOp::GetGlobalById { dst: ctor, ic, .. } = get.op else { return None };
    let DecodedOp::InstanceOf { lhs: 0, rhs, dst } = test.op else { return None };
    (ctor != 0 && rhs == ctor && matches!(ret.op, DecodedOp::Ret(v) if v == dst)).then_some(ic)
}

// @ref LLP 0032.003#2.1 — the literal must already be a module root.
// Sampling an own data slot predicts the target, never the result.
#[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
pub(crate) fn type_predicates(
    vm: &ibex_vm::Vm,
    module: u32,
    body: &[ibex_bc::decode::DecodedInst],
) -> std::collections::HashMap<u32, u32> {
    use ibex_bc::decode::DecodedOp::{Call1, GetGlobalById};
    let m = &vm.modules[module as usize];
    let view = m.view();
    let mut hints = std::collections::HashMap::new();
    for pair in body.windows(2) {
        let GetGlobalById { dst, atom, .. } = pair[0].op else { continue };
        let Call1 { callee, .. } = pair[1].op else { continue };
        if callee == dst
            && let Some((_, id)) = crate::snapshot::static_target(vm, module, u32::from(atom), None)
            && m.verified.get(id as usize) == Some(&true)
            && let Some(meta) = view.function_meta(id)
            && meta.code_len <= 15
            && let Some(code) = view.function_code(&meta)
            && let Ok(ins) = decode_all(code)
            && let Some((sid, _)) = type_predicate(&view, &ins)
            && !vm.roots.mod_strings[module as usize][sid as usize].is_null()
            && std::env::var_os("IBEX_JIT_NO_ARM_TYPE_LEAF").is_none()
        {
            hints.insert((pair[1].pc + pair[1].len) as u32, id);
        }
    }
    hints
}

#[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
fn type_predicate(
    view: &ModuleView<'_>,
    body: &[ibex_bc::decode::DecodedInst],
) -> Option<(u32, u8)> {
    use ibex_bc::decode::DecodedOp::*;
    let [get, load, test, ret] = body else { return None };
    let TypeOf { src: 0, dst: ty } = get.op else { return None };
    let LoadStr { sid, dst: lit } = load.op else { return None };
    let (a, b, result, negate) = match test.op {
        StrictEq { a, b, dst } => (a, b, dst, 0),
        StrictNeq { a, b, dst } => (a, b, dst, ibex_bc::spec::TYPEOF_TAG_NEGATE),
        _ => return None,
    };
    if ty == lit || !((a == ty && b == lit) || (b == ty && a == lit))
        || !matches!(ret.op, Ret(r) if r == result)
    {
        return None;
    }
    let s = view.string_entry(sid)?;
    if s.is_two_byte {
        return None;
    }
    let tag = ibex_bc::spec::typeof_tag(std::str::from_utf8(s.raw).ok()?)?;
    Some((sid, tag | negate))
}
