//! Bytecode CFG, liveness, register read/write tables, and O(N) pre-filter helpers for `build.rs`.
//!
//! Separated from `build.rs` to keep every source module compact and well under the 1,500-line cap
//! (`rules/RULES.md`).

use crate::hir::{BlockId, HirFunction, Terminator, ValId};
use ibex_aot::analyze::{RegSet, op_use_def};
use ibex_bc::decode::{DecodedInst, DecodedOp};
use std::collections::BTreeMap;
pub(crate) mod rebuild;

// @ref LLP 0032.002#2.4 — reconsider short loops that branch on an indexed field
// Bytecode register reuse is only a cost hint. Lowering still checks each
// literal, and only the same SSA value can share an extraction.
pub(crate) fn character_cases(insts: &[DecodedInst]) -> bool {
    if !cfg!(all(feature = "jit", target_arch = "x86_64")) || insts.len() > 160 {
        return false;
    }
    let mut cases = [0u8; 256];
    let (mut indexed, mut pushed, mut repeated) = (false, false, false);
    for pair in insts.windows(2) {
        match pair[0].op {
            DecodedOp::LoadStr { dst, .. } => {
                if let Some(other) = compared_register(dst, &pair[1]) {
                    let count = &mut cases[usize::from(other)];
                    *count += 1;
                    repeated |= *count >= 4;
                }
            }
            DecodedOp::GetByIdx { .. } | DecodedOp::GetByVal { .. } => indexed = true,
            DecodedOp::CallProp1 { .. } => pushed = true,
            _ => {}
        }
    }
    indexed && pushed && repeated && std::env::var_os("IBEX_JIT_NO_CHAR_SCAN").is_none()
}

fn compared_register(dst: u8, jump: &DecodedInst) -> Option<u8> {
    match jump.op {
        DecodedOp::JStrictEq { a, b, target } | DecodedOp::JStrictNeq { a, b, target }
            if target > jump.pc && a != b && (dst == a || dst == b) =>
        {
            Some(if dst == a { b } else { a })
        }
        _ => None,
    }
}

pub(crate) fn char_literal(
    view: &ibex_bc::format::ModuleView<'_>,
    dst: u8,
    sid: u32,
    jump: &DecodedInst,
) -> Option<(u8, i32)> {
    let other = compared_register(dst, jump)?;
    let entry = view.string_entry(sid)?;
    let &[byte] = entry.raw else {
        return None;
    };
    (!entry.is_two_byte && byte.is_ascii()).then_some((other, i32::from(byte)))
}

// @ref LLP 0032.002#2.4 — reconsider small indexed scans after specialization
// Track indexed reads through offset arithmetic. This is only a cost hint,
// never a type or bounds proof.
fn compares_indexed_values(insts: &[DecodedInst]) -> bool {
    let mut reads = RegSet::EMPTY;
    for di in insts {
        match di.op {
            DecodedOp::GetByVal { dst, .. } => reads.insert(dst),
            DecodedOp::Add { dst, .. }
            | DecodedOp::AddN { dst, .. }
            | DecodedOp::AddI8N { dst, .. }
            | DecodedOp::IncDec { dst, .. }
            | DecodedOp::Sub { dst, .. }
            | DecodedOp::SubN { dst, .. } => reads.remove(dst),
            DecodedOp::JStrictEq { a, b, .. } | DecodedOp::JStrictNeq { a, b, .. }
                if a != b && reads.contains(a) && reads.contains(b) =>
            {
                return true;
            }
            _ => reads = RegSet::EMPTY,
        }
    }
    false
}

fn is_compute_op(op: DecodedOp) -> bool {
    matches!(
        op,
        DecodedOp::Add { .. }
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
            | DecodedOp::UShr { .. }
            | DecodedOp::UShrI8 { .. }
            | DecodedOp::Lt { .. }
            | DecodedOp::Le { .. }
            | DecodedOp::Gt { .. }
            | DecodedOp::Ge { .. }
            | DecodedOp::IncAndJLessN { .. }
            | DecodedOp::JLess { .. }
            | DecodedOp::JLessN { .. }
            | DecodedOp::JLeN { .. }
    )
}

#[cfg(feature = "jit")]
pub(crate) enum CallProbe {
    Entry,
    ProtectedEntry,
    Loop(u32),
}

// @ref LLP 0032.002#2.4 — a generic add or call can still exit after widening.
// Iterator loops have separate lowering for both operations.
#[cfg(all(feature = "jit", any(test, all(unix, target_arch = "aarch64"))))]
pub(crate) fn skip_arm_retry(code: &[DecodedInst], failed: &[u32]) -> bool {
    use DecodedOp::*;
    failed.iter().any(|&pc| {
        code.binary_search_by_key(&(pc as usize), |i| i.pc).is_ok_and(|idx| {
            matches!(code[idx].op, Add { .. } | Call { .. } | Call0 { .. }
                | Call1 { .. } | Call2 { .. } | Call3 { .. })
        })
    }) && !code.iter().any(|i| matches!(i.op, IterNext { .. }))
}

// @ref LLP 0032.002#2.4 — skip SSA construction for call-heavy formatters and factories.
#[cfg(feature = "jit")]
pub(crate) fn call_heavy(code: &[DecodedInst], probe: CallProbe) -> bool {
    use DecodedOp as Op;
    // Ignore calls in a loop's setup. A byte sum can follow several setup calls.
    let body = if let CallProbe::Loop(pc) = probe {
        let Ok(start) = code.binary_search_by_key(&(pc as usize), |di| di.pc) else {
            return false;
        };
        let block = &code[start..];
        let Some(end) = block
            .iter()
            .position(|di| di.op.jump_target() == Some(pc as usize))
        else {
            return false;
        };
        &block[..=end]
    } else {
        code
    };
    let mut calls = 0;
    let mut captures = 0;
    let mut stores = 0;
    let mut scalar = 0;
    let mut strings = 0;
    let mut closures = false;
    let mut adds = 0;
    let mut objects = 0;
    for inst in body {
        match inst.op {
            Op::Call { .. }
            | Op::Construct { .. }
            | Op::Call0 { .. }
            | Op::Call1 { .. }
            | Op::Call2 { .. }
            | Op::Call3 { .. }
            | Op::CallThis0 { .. }
            | Op::CallThis1 { .. }
            | Op::CallThis2 { .. }
            | Op::CallProp0 { .. }
            | Op::CallProp1 { .. }
            | Op::CallProp2 { .. } => calls += 1,
            Op::LoadStr { .. } => strings += 1,
            Op::NewClosure { .. } | Op::NewClosure1 { .. } | Op::NewCell { .. } => closures = true,
            Op::NewObjectWithBuffer { .. } => objects += 1,
            Op::Add { .. } => adds += 1,
            Op::LoadCell { .. } => captures += 1,
            Op::StoreCell { .. } => stores += 1,
            Op::GetByVal { .. } | Op::PutByVal { .. } => scalar += 1,
            op if is_compute_op(op) => scalar += 1,
            _ => {}
        }
    }
    if calls <= 1 || scalar > calls * 3 {
        return false;
    }
    // @ref LLP 0032.002#2.4 — repeated saves and restores of mutable state
    // can look like a captured scanner. Handlers prevent CFG call inlining.
    if matches!(probe, CallProbe::ProtectedEntry) && captures > 0 && stores >= 2 {
        return true;
    }
    (captures < calls || objects >= calls)
        && (matches!(probe, CallProbe::Loop(_)) || closures || (adds >= 3 && strings >= 3))
}

/// @ref LLP 0032.002#2.4 — a conditional state update followed by a method call.
/// This predicts compilation cost only. Use live feedback to check the slot accesses.
pub(crate) fn returns_method_update(insts: &[DecodedInst]) -> bool {
    use DecodedOp::*;
    RECORD_JIT
        && insts.len() <= 32
        && matches!(insts, [.., call, ret] if matches!((call.op, ret.op),
            (CallProp0 { dst, .. } | CallProp1 { dst, .. } | CallProp2 { dst, .. }, Ret(r)) if dst == r))
        && insts.iter().any(|i| matches!(i.op, PutById { .. }))
        && insts.iter().any(|i| branch_target(&i.op).is_some())
        && !insts.iter().any(|i| branch_target(&i.op).is_some_and(|target| target <= i.pc))
        && std::env::var_os("IBEX_JIT_NO_METHOD_UPDATES").is_none()
}

// @ref LLP 0032.002#2.4 — retain the same cost limits on backends with compact calls.
const RECORD_JIT: bool = cfg!(all(feature = "jit", unix, any(target_arch = "aarch64", target_arch = "x86_64")));
const MAX_FACTORY_ARGS: usize = if cfg!(target_arch = "aarch64") { 5 } else { 8 };

pub(crate) fn compares_records(hir: &HirFunction) -> bool {
    hir.insts.iter().filter(|i| !i.dead && matches!(
        i.op, crate::hir::HirOp::TaggedInstanceOf { .. }
    )).nth(1).is_some()
}

// @ref LLP 0032.002#2.4 — a nested record in the head can require a third
// construction. Count the live sites after inlining, including the type test.
pub(crate) fn rebuilds_pair(hir: &HirFunction) -> bool {
    use crate::hir::HirOp::*;
    let constructors = hir.insts.iter().filter(|i| !i.dead && matches!(i.op, Construct { .. })).count();
    let nested = constructors == 3 && !hir.has_exc_handlers
        && hir.insts.iter().any(|i| !i.dead && matches!(i.op, TaggedInstanceOf { .. }))
        && std::env::var_os("IBEX_JIT_NO_NESTED_RECORD").is_none();
    (constructors == 2 || nested)
        && hir.insts.iter().filter(|i| !i.dead && matches!(i.op, LoadObjSlot { .. })).nth(1).is_some()
        && hir.insts.iter().any(|i| !i.dead && rebuild::field_calls(hir, &i.op))
        && std::env::var_os("IBEX_JIT_NO_RECORD_REBUILD").is_none()
}

// @ref LLP 0032.002#2.4 — a branchy method with direct reads and updates.
pub(crate) fn updates_fields(hir: &HirFunction) -> bool {
    use crate::hir::HirOp::*;
    cfg!(all(feature = "jit", unix, target_arch = "aarch64"))
        && !hir.has_exc_handlers && !hir.has_cold_deopt
        && hir.insts.iter().any(|i| !i.dead && matches!(i.op, LoadThis))
        && hir.insts.iter().filter(|i| !i.dead && matches!(i.op, StoreObjSlot { .. })).nth(1).is_some()
        && hir.insts.iter().filter(|i| !i.dead && matches!(i.op, LoadObjSlot { .. } | LoadObjSlotF64 { .. })).nth(2).is_some()
        && hir.blocks.iter().any(|b| matches!(b.term, Terminator::Return(v)
            if matches!(hir.inst(v).op, EntryReg(_) | LoadThis | Call { .. } | CallProp { .. })))
        && std::env::var_os("IBEX_JIT_NO_STATE_METHODS").is_none()
}

/// Decline cold glue before allocating SSA, liveness sets or live cache snapshots.
pub(crate) fn quick_profitability_precheck(insts: &[DecodedInst]) -> bool {
    if insts.is_empty() {
        return false;
    }
    let mut has_back_branch = false;
    let mut pre_compute_ops = 0usize;
    let mut pre_mem_ops = 0usize;
    let mut scanner_ops = 0usize;
    let mut byte_comparisons = 0usize;
    let mut pre_call_ops = 0usize;
    let mut pre_helper_ops = 0usize;
    let mut pre_unsupported_ops = 0usize;
    let mut num_branches = 0usize;
    for di in insts {
        if let Some(target) = branch_target(&di.op) {
            num_branches += 1;
            if target <= di.pc {
                has_back_branch = true;
            }
        }
        match di.op {
            op if is_compute_op(op) => pre_compute_ops += 1,
            DecodedOp::CallBuiltin { bid, argc: 2, .. } if bid == crate::abi::C_BID_BIGINT_STEP => {
                pre_compute_ops += 1;
            }
            DecodedOp::CallBuiltin { bid, argc: 1, .. } if bid == crate::abi::C_BID_IS_FAST_ARRAY => {}
            DecodedOp::IterOpen { .. } | DecodedOp::IterNext { .. } | DecodedOp::IterClose { .. } => {
                pre_mem_ops += 1;
            }
            DecodedOp::GetByVal { .. }
            | DecodedOp::PutByVal { .. }
            | DecodedOp::GetByIdx { .. }
            | DecodedOp::PutByIdx { .. }
            | DecodedOp::NewObjectWithBuffer { .. }
            | DecodedOp::NewArrayWithBuffer { .. }
            | DecodedOp::PutOwnBySlot { .. } => pre_mem_ops += 1,
            DecodedOp::NewClosure { .. }
            | DecodedOp::NewClosure1 { .. }
            | DecodedOp::SetClosureUpval { .. } => pre_helper_ops += 1,
            DecodedOp::NewCell { .. } | DecodedOp::DefineOwn { .. } => pre_helper_ops += 1,
            DecodedOp::CallBuiltin { bid, argc, .. }
                if argc <= 8 && crate::abi::is_frame_independent_jit_builtin(bid) =>
            {
                pre_helper_ops += 1;
            }
            DecodedOp::Call { argc, .. } | DecodedOp::Construct { argc, .. } if argc <= 64 => pre_call_ops += 1,
            DecodedOp::Call0 { .. }
            | DecodedOp::Call1 { .. }
            | DecodedOp::Call2 { .. }
            | DecodedOp::Call3 { .. }
            | DecodedOp::CallThis0 { .. }
            | DecodedOp::CallThis1 { .. }
            | DecodedOp::CallThis2 { .. }
            | DecodedOp::CallProp0 { .. }
            | DecodedOp::CallProp1 { .. }
            | DecodedOp::CallProp2 { .. } => pre_call_ops += 1,
            DecodedOp::Mov { .. }
            | DecodedOp::LoadConstF64 { .. }
            | DecodedOp::LoadI8 { .. }
            | DecodedOp::LoadI32 { .. }
            | DecodedOp::LoadZero(_)
            | DecodedOp::LoadUndef(_)
            | DecodedOp::LoadNull(_)
            | DecodedOp::LoadTrue(_)
            | DecodedOp::LoadFalse(_)
            | DecodedOp::LoadStr { .. }
            | DecodedOp::LoadThis(_)
            | DecodedOp::LoadGlobal(_)
            | DecodedOp::Eq { .. }
            | DecodedOp::Neq { .. }
            | DecodedOp::StrictEq { .. }
            | DecodedOp::StrictNeq { .. }
            | DecodedOp::TypeOf { .. }
            | DecodedOp::Not { .. }
            | DecodedOp::Jmp { .. }
            | DecodedOp::Jmp32 { .. }
            | DecodedOp::JTrue { .. }
            | DecodedOp::JFalse { .. }
            | DecodedOp::JNullish { .. }
            | DecodedOp::JNotNullish { .. }
            | DecodedOp::JTypeOf { .. }
            | DecodedOp::JStrictEq { .. }
            | DecodedOp::JStrictNeq { .. }
            | DecodedOp::GetLength { .. }
            | DecodedOp::GetById { .. }
            | DecodedOp::PutById { .. }
            | DecodedOp::GetGlobalById { .. }
            | DecodedOp::NewObject { .. }
            | DecodedOp::NewArray { .. }
            | DecodedOp::ArrayPush { .. }
            | DecodedOp::StoreCell { .. } => pre_helper_ops += 1,
            DecodedOp::JStrictEqI8 { .. } | DecodedOp::JStrictNeqI8 { .. } => byte_comparisons += 1,
            DecodedOp::LoadCell { .. } => scanner_ops += 1,
            DecodedOp::InstanceOf { .. }
            | DecodedOp::In { .. }
            | DecodedOp::GetUpval { .. }
            | DecodedOp::GetUpvals { .. }
            | DecodedOp::RequireObject { .. }
            | DecodedOp::Ret(_)
            | DecodedOp::RetUndef => {}
            _ => pre_unsupported_ops += 1,
        }
    }
    if has_back_branch && pre_call_ops >= 2 && rebuild::build_loop(insts) { return true; }
    // @ref LLP 0032.002#2.4 — a conditional traversal may rebuild two
    // nodes at once. Check that the inner result feeds the outer record.
    if RECORD_JIT
        && num_branches > 0 && pre_call_ops >= 4 && rebuild::nested_pair(insts)
        && std::env::var_os("IBEX_JIT_NO_RECORD_REBUILD").is_none()
    {
        return true;
    }
    if !has_back_branch {
        if num_branches > 0 && pre_compute_ops >= 3 && pre_call_ops >= 2 && rebuild::initialized_result(insts) {
            return true;
        }
        // @ref LLP 0032.002#2.4 — a method may call a member and then
        // return a live field, or update fields on separate branches.
        if cfg!(all(feature = "jit", unix, target_arch = "aarch64")) {
            if pre_call_ops == 0 && crate::build_calls::field_branches(insts) {
                return true;
            }
            if pre_call_ops == 1 && insts.len() <= 20
                && (num_branches == 0 || (cfg!(target_os = "macos") && pre_unsupported_ops == 0
                    && num_branches <= 3 && insts.windows(2).any(|p| matches!((p[0].op, p[1].op),
                        (DecodedOp::GetByVal { dst, .. }, DecodedOp::JNotNullish { cond, .. }) if dst == cond))
                    && std::env::var_os("IBEX_JIT_NO_INDEXED_MEMBER").is_none()))
                && matches!(insts[0].op, DecodedOp::LoadThis(_))
                && insts.iter().any(|d| matches!(d.op, DecodedOp::CallProp0 { .. }))
                && matches!(insts, [.., get, ret] if matches!((get.op, ret.op),
                    (DecodedOp::GetById { dst, .. }, DecodedOp::Ret(v)) if dst == v))
                && std::env::var_os("IBEX_JIT_NO_SMALL_FORWARD").is_none()
            {
                return true;
            }
        }
        // @ref LLP 0032.002#2.4 — forward branches can put the calls on disjoint paths.
        if cfg!(all(feature = "jit", unix, target_arch = "aarch64"))
            && insts.len() <= 64 && num_branches > 0 && (1..=5).contains(&pre_call_ops)
            && matches!(insts[0].op, DecodedOp::LoadThis(_))
            && insts.iter().any(|d| matches!(d.op, DecodedOp::Ret(_)))
            && insts.iter().filter(|d| matches!(d.op, DecodedOp::PutById { .. })).nth(1).is_some()
            && std::env::var_os("IBEX_JIT_NO_STATE_METHODS").is_none()
        {
            return true;
        }
        if num_branches == 0 && pre_unsupported_ops == 0 && pre_compute_ops > 0
            && (4..=8).contains(&pre_call_ops) && rebuild::record_calls(insts)
        {
            return true;
        }
        if num_branches > 0 && pre_compute_ops >= 3 && pre_unsupported_ops == 0
            && crate::build_calls::conditional_record(insts)
        {
            return true;
        }
        // @ref LLP 0032.002#2.4 — check numeric factory arguments and inlined work again in HIR.
        if RECORD_JIT
            && insts.len() <= 40 && pre_compute_ops >= 2
            && matches!(insts, [.., ctor, ret] if matches!((ctor.op, ret.op),
                (DecodedOp::Construct { dst, argc, .. }, DecodedOp::Ret(v))
                    if v == dst && (2..=MAX_FACTORY_ARGS).contains(&(argc as usize))))
            && (pre_unsupported_ops == 0 || (pre_unsupported_ops == 1
                && insts.iter().any(|d| matches!(d.op, DecodedOp::Throw(_)))))
            && (pre_call_ops <= 2 && std::env::var_os("IBEX_JIT_NO_NUMERIC_FACTORY").is_none()
                || cfg!(any(target_arch = "x86_64", target_os = "macos"))
                    && num_branches == 0 && (3..=4).contains(&pre_call_ops) && pre_unsupported_ops == 0
                    && std::env::var_os("IBEX_JIT_NO_DERIVED_RECORD").is_none())
        {
            return true;
        }
        // @ref LLP 0032.002#2.4 — a wrapper may append directly into a
        // field. Require the field load and native push after specialization.
        if cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
            && let [recv, get, call, ret] = insts
            && let DecodedOp::LoadThis(r) = recv.op
            && let DecodedOp::GetById { obj, dst, .. } = get.op
            && let DecodedOp::CallProp1 { obj: target, .. } = call.op
            && obj == r && target == dst && matches!(ret.op, DecodedOp::RetUndef)
            && std::env::var_os("IBEX_JIT_NO_FIELD_PUSH").is_none()
        {
            return true;
        }
        // @ref LLP 0032.002#2.2 — recheck the field reads after lowering.
        if cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
            && insts.len() <= 64 && pre_unsupported_ops == 0 && pre_compute_ops >= 2
            && (1..=4).contains(&pre_call_ops) && byte_comparisons != 0
            && insts.iter().any(|d| matches!(d.op, DecodedOp::Call1 { .. }))
        {
            return true;
        }
        // Keep non-computational glue, such as object literal factories, in dispatch.
        let mut pre_ta_or_idx_ops = 0usize;
        for di in insts {
            if matches!(
                di.op,
                DecodedOp::GetByVal { .. } | DecodedOp::PutByVal { .. }
            ) {
                pre_ta_or_idx_ops += 1;
            }
        }
        let small_leaf = pre_unsupported_ops == 0
            && ((pre_call_ops == 0 && (pre_compute_ops >= 2 || pre_ta_or_idx_ops >= 2 || (insts.len() <= 24 && pre_compute_ops >= 1)))
                || (insts.len() <= 64
                    && pre_call_ops <= 3
                    && pre_compute_ops + pre_ta_or_idx_ops >= pre_call_ops * 2
                    && pre_compute_ops + pre_ta_or_idx_ops >= 4));
        // @ref LLP 0032.002#2.4 — a conditional property update may inline
        // a numeric reader. The HIR gate still checks the cost after inlining.
        let cache_fill = insts.len() <= 24
            && pre_unsupported_ops == 0
            && pre_call_ops == 1
            && num_branches > 0
            && insts.windows(2).any(|pair| {
                matches!((pair[0].op, pair[1].op),
                    (DecodedOp::CallProp0 { obj, dst, .. }, DecodedOp::PutById { obj: recv, val, .. })
                        if obj == recv && obj != dst && dst == val)
            });
        let selectors = insts.len() <= 16 && pre_unsupported_ops == 0 && pre_call_ops == 2
            && insts.windows(2).any(|p| matches!((p[0].op, p[1].op),
                (DecodedOp::CallProp0 { obj: a, dst, .. }, DecodedOp::CallProp0 { obj: b, .. })
                    if a == b && dst != a));
        let method_update = pre_unsupported_ops == 0 && pre_call_ops == 1
            && returns_method_update(insts);
        // @ref LLP 0032.002#2.4 — a method supplying an index may lower
        // to an inlined character read. Keep the final native work check.
        let method_key = cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
            && insts.len() <= 16 && pre_unsupported_ops == 0 && pre_call_ops == 1
            && insts.windows(2).any(|p| matches!((p[0].op, p[1].op),
                (DecodedOp::CallProp1 { dst, .. }, DecodedOp::GetByVal { key, .. }) if dst == key))
            && std::env::var_os("IBEX_JIT_NO_METHOD_KEY").is_none();
        if !small_leaf && !cache_fill && !selectors && !method_update && !method_key {
            return false;
        }
    }
    // Reject giant low-compute dispatchers before collecting feedback.
    if num_branches > 64 && pre_compute_ops < 20 {
        return false;
    }
    if insts.len() > 350 && pre_compute_ops < 12 {
        return false;
    }
    // @ref LLP 0032.002#2.4 — a pair of type tests can guard a
    // traversal of two records. Require a cheap loop body after lowering.
    if RECORD_JIT
        && has_back_branch && insts.len() <= 96 && pre_call_ops > 0
        && insts.iter().filter(|d| matches!(d.op, DecodedOp::InstanceOf { .. })).nth(1).is_some()
        && std::env::var_os("IBEX_JIT_NO_RECORD_COMPARE").is_none()
    {
        return true;
    }
    if has_back_branch && (num_branches >= 4 && pre_unsupported_ops == 0 && character_cases(insts)
        || pre_call_ops <= 16 && crate::build_calls::repeated_bounds(insts)
        || pre_compute_ops >= 3 && pre_unsupported_ops == 0 && crate::build_calls::factory_loop(insts))
    {
        return true;
    }
    // @ref LLP 0032.002#2.4 — a scanner can compare characters to either
    // captured bindings or immediates after constant propagation.
    if !has_back_branch || pre_compute_ops < pre_call_ops || pre_unsupported_ops != 0 {
        pre_helper_ops += byte_comparisons;
        scanner_ops = 0;
    } else {
        scanner_ops += byte_comparisons;
    }
    pre_mem_ops += scanner_ops;
    if has_back_branch && pre_call_ops > 1 && pre_helper_ops > 24 {
        rebuild::compact_loop_cost(insts, &mut pre_helper_ops, &mut scanner_ops);
    }
    if pre_helper_ops > 24
        && pre_compute_ops * 4 + scanner_ops < pre_helper_ops
        && !(has_back_branch && pre_call_ops == 0 && insts.len() <= 96 && compares_indexed_values(insts))
    {
        // @ref LLP 0032.002#2.4 — count remaining helpers after field specialization.
        let field_loop = RECORD_JIT
            && has_back_branch && insts.len() <= 96 && pre_unsupported_ops == 0
            && pre_compute_ops >= 3 && pre_call_ops <= 2
            && insts.iter().filter(|d| matches!(d.op, DecodedOp::PutById { .. })).nth(3).is_some()
            && std::env::var_os("IBEX_JIT_NO_FIELD_LOOP").is_none();
        // @ref LLP 0032.003#2.1 — identity filters can guard indexed method receivers.
        if !(field_loop || !has_back_branch && pre_call_ops == 0 && crate::build_calls::field_branches(insts)
            || has_back_branch && pre_call_ops <= 2 && crate::build_calls::indexed_receiver(insts).is_some()) {
            return false;
        }
    }
    if has_back_branch && pre_call_ops > 0 && pre_compute_ops + pre_mem_ops < pre_call_ops * 2 {
        // Reconsider small loops after inlining or when the inner loop is call-free.
        let small_inlinable_loop = insts.len() <= 80 && pre_call_ops <= 8 && pre_unsupported_ops == 0;
        let mut has_call_free_loop = small_inlinable_loop;
        for (i, di) in insts.iter().enumerate() {
            if let Some(target) = branch_target(&di.op)
                && target <= di.pc
            {
                let mut loop_calls = 0usize;
                let mut loop_work = 0usize;
                for m in &insts[..=i] {
                    if m.pc >= target {
                        match m.op {
                            DecodedOp::Call { .. }
                            | DecodedOp::Construct { .. }
                            | DecodedOp::Call0 { .. }
                            | DecodedOp::Call1 { .. }
                            | DecodedOp::Call2 { .. }
                            | DecodedOp::Call3 { .. }
                            | DecodedOp::CallThis0 { .. }
                            | DecodedOp::CallThis1 { .. }
                            | DecodedOp::CallThis2 { .. }
                            | DecodedOp::CallProp0 { .. }
                            | DecodedOp::CallProp1 { .. }
                            | DecodedOp::CallProp2 { .. } => loop_calls += 1,
                            DecodedOp::Add { .. }
                            | DecodedOp::AddN { .. }
                            | DecodedOp::Sub { .. }
                            | DecodedOp::SubN { .. }
                            | DecodedOp::Mul { .. }
                            | DecodedOp::MulN { .. }
                            | DecodedOp::GetByVal { .. }
                            | DecodedOp::PutByVal { .. }
                            | DecodedOp::IncAndJLessN { .. } => loop_work += 1,
                            _ => {}
                        }
                    }
                }
                if loop_calls == 0 && loop_work >= 2 {
                    has_call_free_loop = true;
                    break;
                }
            }
        }
        if !has_call_free_loop {
            return false;
        }
    }
    true
}

type BlockLiveness = (Vec<RegSet>, Vec<RegSet>, Vec<Option<BlockId>>, Vec<Vec<usize>>);

/// @ref LLP 0005.006#2-liveness-filtered-safepoint-spills-in-ibex-aot — share the 256-register use/def model with AOT
pub(crate) fn compute_bc_block_liveness(
    bb_insts: &[Vec<DecodedInst>],
    pc_to_bb: &BTreeMap<usize, BlockId>,
    nregs: usize,
    handlers: &[ibex_bc::format::ExceptionHandler],
) -> BlockLiveness {
    let nb = bb_insts.len();
    let mut live_in = vec![RegSet::EMPTY; nb];
    let mut live_out = vec![RegSet::EMPTY; nb];
    let mut defs = vec![RegSet::EMPTY; nb];
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); nb];

    // @ref LLP 0032.001#2.1 — an empty entry falls through to the real PC-zero block.
    if nb > 1 && bb_insts[0].is_empty() {
        succs[0].push(1);
    }
    for bi in 0..nb {
        for di in &bb_insts[bi] {
            let (reads, writes) = op_use_def(di.op, nregs as u16);
            live_in[bi].union_with(reads.difference(defs[bi]));
            defs[bi].union_with(writes);
        }
        if !handlers.is_empty()
            && let (Some(first), Some(last)) = (bb_insts[bi].first(), bb_insts[bi].last())
        {
            let b_start = first.pc as u32;
            let b_end = (last.pc + last.len) as u32;
            for h in handlers {
                if b_start < h.try_end && b_end > h.try_start
                    && let Some(&hbb) = pc_to_bb.get(&(h.handler_pc as usize))
                {
                    let hi = hbb.0 as usize;
                    if !succs[bi].contains(&hi) {
                        succs[bi].push(hi);
                    }
                }
            }
        }
        if let Some(last) = bb_insts[bi].last() {
            let next_pc = last.pc + last.len;
            if let Some(t) = branch_target(&last.op) {
                if let Some(&tb) = pc_to_bb.get(&t) {
                    succs[bi].push(tb.0 as usize);
                }
                if !matches!(last.op, DecodedOp::Jmp { .. } | DecodedOp::Jmp32 { .. })
                    && let Some(&fb) = pc_to_bb.get(&next_pc)
                {
                    succs[bi].push(fb.0 as usize);
                }
            } else if !matches!(
                last.op,
                DecodedOp::Ret(_) | DecodedOp::RetUndef | DecodedOp::Throw(_) | DecodedOp::ThrowError { .. }
            ) && let Some(&fb) = pc_to_bb.get(&next_pc)
            {
                succs[bi].push(fb.0 as usize);
            }
        }
    }

    // Monotone backward dataflow. Only changes to live_in can affect a predecessor.
    let mut changed = true;
    while changed {
        changed = false;
        for bi in (0..nb).rev() {
            for &succ in &succs[bi] {
                live_out[bi].union_with(live_in[succ]);
            }
            let before = live_in[bi];
            live_in[bi].union_with(live_out[bi].difference(defs[bi]));
            changed |= live_in[bi] != before;
        }
    }
    // Count both branch arms and keep parameters at all backward entries.
    let mut seen = vec![false; nb];
    let mut forward = vec![None; nb];
    for (from, targets) in succs.iter().enumerate() {
        for &to in targets {
            forward[to] = (!seen[to] && from < to).then_some(BlockId(from as u32));
            seen[to] = true;
        }
    }
    (live_in, live_out, forward, succs)
}

pub(crate) fn group_blocks(insts: Vec<DecodedInst>, leaders: &[usize]) -> Vec<Vec<DecodedInst>> {
    let mut bb_insts: Vec<Vec<DecodedInst>> = vec![Vec::new(); leaders.len()];
    let mut cur_idx = 0usize;
    for di in insts {
        while cur_idx + 1 < leaders.len() && di.pc >= leaders[cur_idx + 1] {
            cur_idx += 1;
        }
        bb_insts[cur_idx].push(di);
    }
    bb_insts
}

pub(crate) fn scanner_switch(insts: &[DecodedInst]) -> bool {
    insts.len() >= 160 && insts.iter().filter(|i| {
        matches!(i.op, DecodedOp::JStrictEq { .. } | DecodedOp::JStrictEqI8 { .. })
    }).take(8).count() == 8
}

pub(crate) fn cold_scanner_feedback(snap: &crate::snapshot::FeedbackSnapshot) -> bool {
    use crate::snapshot::IcHint;
    snap.empty_ics.len() >= 4
        && snap.ic_hints.values().any(|h| matches!(h, IcHint::StringMethod { .. }))
        && std::env::var_os("IBEX_JIT_NO_COLD_SCAN").is_none()
}

// @ref LLP 0032.001#2.1 — keep the complete liveness graph for replay.
// Stop before any operation in a block with an empty property cache.
// Continue through joins whenever another incoming path reaches them.
pub(crate) fn cold_blocks(
    blocks: &[Vec<DecodedInst>],
    successors: &[Vec<usize>],
    empty: RegSet,
) -> Vec<bool> {
    let mut cold = vec![true; blocks.len()];
    let mut work = vec![0];
    while let Some(i) = work.pop() {
        if cold[i] && !blocks[i].iter().any(|d| {
            matches!(d.op, DecodedOp::GetById { ic, .. } if empty.contains(ic))
        }) {
            cold[i] = false;
            work.extend_from_slice(&successors[i]);
        }
    }
    cold
}

/// @ref LLP 0032.001#2.1 — consume the only forward edge before allocating block parameters
pub(crate) fn enter_block(
    hir: &mut HirFunction, block: BlockId, pred: Option<BlockId>,
    live: &mut Vec<u8>, regs: &mut [ValId],
) {
    // A cold exit can replace the predicted edge during lowering. Consult
    // the actual terminator, keeping the normal parameters if it is absent.
    if let Some(pred) = pred {
        let args = match &mut hir.blocks[pred.0 as usize].term {
            Terminator::Jump { target, args, is_backedge: false } if *target == block => Some(args),
            Terminator::Branch { then_bb, else_bb, then_args, then_backedge: false, .. }
                if *then_bb == block && *else_bb != block => Some(then_args),
            Terminator::Branch { then_bb, else_bb, else_args, else_backedge: false, .. }
                if *else_bb == block && *then_bb != block => Some(else_args),
            _ => None,
        };
        if let Some(args) = args {
            assert_eq!(live.len(), args.len());
            for (reg, val) in live.drain(..).zip(args.drain(..)) {
                regs[reg as usize] = val;
            }
            return;
        }
    }
    for &reg in live.iter() {
        regs[reg as usize] = hir.add_block_param(block, crate::hir::ValueType::ANY_TAGGED);
    }
}

/// At a guard or budget exit, materialize just the registers needed to retry the opcode.
pub(crate) fn compute_block_inst_live_before(
    insts: &[DecodedInst],
    mut live: RegSet,
    nregs: usize,
) -> Vec<RegSet> {
    let mut out = vec![RegSet::EMPTY; insts.len()];
    for (di, before) in insts.iter().zip(&mut out).rev() {
        let (reads, writes) = op_use_def(di.op, nregs as u16);
        live = live.difference(writes).union(reads);
        *before = live;
    }
    out
}

pub(crate) fn decoded_dst_reg(op: &DecodedOp) -> Option<u8> {
    match *op {
        DecodedOp::Mov { dst, .. }
        | DecodedOp::LoadUndef(dst)
        | DecodedOp::LoadNull(dst)
        | DecodedOp::LoadTrue(dst)
        | DecodedOp::LoadFalse(dst)
        | DecodedOp::LoadZero(dst)
        | DecodedOp::LoadI8 { dst, .. }
        | DecodedOp::LoadI32 { dst, .. }
        | DecodedOp::LoadConstF64 { dst, .. }
        | DecodedOp::LoadStr { dst, .. }
        | DecodedOp::LoadGlobal(dst)
        | DecodedOp::LoadThis(dst)
        | DecodedOp::Add { dst, .. }
        | DecodedOp::AddN { dst, .. }
        | DecodedOp::Sub { dst, .. }
        | DecodedOp::SubN { dst, .. }
        | DecodedOp::Mul { dst, .. }
        | DecodedOp::MulN { dst, .. }
        | DecodedOp::Div { dst, .. }
        | DecodedOp::DivN { dst, .. }
        | DecodedOp::Mod { dst, .. }
        | DecodedOp::Neg { dst, .. }
        | DecodedOp::BitAnd { dst, .. }
        | DecodedOp::BitOr { dst, .. }
        | DecodedOp::BitXor { dst, .. }
        | DecodedOp::BitNot { dst, .. }
        | DecodedOp::Shl { dst, .. }
        | DecodedOp::Shr { dst, .. }
        | DecodedOp::UShr { dst, .. }
        | DecodedOp::Not { dst, .. }
        | DecodedOp::TypeOf { dst, .. }
        | DecodedOp::AddI8N { dst, .. }
        | DecodedOp::IncDec { dst, .. }
        | DecodedOp::BitAndI8N { dst, .. }
        | DecodedOp::ShlI8 { dst, .. }
        | DecodedOp::ShrI8 { dst, .. }
        | DecodedOp::UShrI8 { dst, .. }
        | DecodedOp::BitAndU16N { dst, .. }
        | DecodedOp::Eq { dst, .. }
        | DecodedOp::Neq { dst, .. }
        | DecodedOp::StrictEq { dst, .. }
        | DecodedOp::StrictNeq { dst, .. }
        | DecodedOp::Lt { dst, .. }
        | DecodedOp::Le { dst, .. }
        | DecodedOp::Gt { dst, .. }
        | DecodedOp::Ge { dst, .. }
        | DecodedOp::NewObject { dst, .. }
        | DecodedOp::NewObjectWithBuffer { dst, .. }
        | DecodedOp::GetById { dst, .. }
        | DecodedOp::GetGlobalById { dst, .. }
        | DecodedOp::GetByVal { dst, .. }
        | DecodedOp::GetByIdx { dst, .. }
        | DecodedOp::NewArray { dst, .. }
        | DecodedOp::NewArrayWithBuffer { dst, .. }
        | DecodedOp::GetLength { dst, .. }
        | DecodedOp::NewObjectWithProto { dst, .. }
        | DecodedOp::DeleteById { dst, .. }
        | DecodedOp::DeleteByVal { dst, .. }
        | DecodedOp::NewClosure { dst, .. }
        | DecodedOp::NewClosure1 { dst, .. }
        | DecodedOp::GetUpval { dst, .. }
        | DecodedOp::NewCell { dst, .. }
        | DecodedOp::LoadCell { dst, .. }
        | DecodedOp::Call { dst, .. }
        | DecodedOp::Construct { dst, .. }
        | DecodedOp::CallBuiltin { dst, .. }
        | DecodedOp::Call0 { dst, .. }
        | DecodedOp::Call1 { dst, .. }
        | DecodedOp::Call2 { dst, .. }
        | DecodedOp::Call3 { dst, .. }
        | DecodedOp::CallThis0 { dst, .. }
        | DecodedOp::CallThis1 { dst, .. }
        | DecodedOp::CallThis2 { dst, .. }
        | DecodedOp::CallProp0 { dst, .. }
        | DecodedOp::CallProp1 { dst, .. }
        | DecodedOp::CallProp2 { dst, .. }
        | DecodedOp::NewRestArray { dst, .. }
        | DecodedOp::InstanceOf { dst, .. }
        | DecodedOp::In { dst, .. }
        | DecodedOp::IterOpen { dst, .. }
        | DecodedOp::IterNext { dst, .. } => Some(dst),
        DecodedOp::IncAndJLessN { ra, .. } => Some(ra),
        _ => None,
    }
}

pub(crate) fn branch_target(op: &DecodedOp) -> Option<usize> {
    op.jump_target()
}

/// Pre-scan single-def registers initialized in `bb0` (or function entry params) so every loop-body
/// block knows which bytecode registers stably hold a same-module closure `fn_id` or a live
/// `TypedArray` (`kind` in `{0, 5, 6, 8}`) without needing full inter-block dataflow!
#[allow(clippy::type_complexity)]
pub(crate) fn scan_bb0_invariant_hints(
    bb_insts: &[Vec<DecodedInst>],
    nregs: usize,
    view: &ibex_bc::format::ModuleView<'_>,
    snap: &crate::snapshot::FeedbackSnapshot,
) -> (Vec<Option<u32>>, Vec<Option<u8>>, Vec<Option<u32>>) {
    let mut inv_closure: Vec<Option<u32>> = vec![None; nregs];
    let mut inv_ta: Vec<Option<u8>> = vec![None; nregs];
    let mut inv_native: Vec<Option<u32>> = vec![None; nregs];
    let mut reg_uv_src: Vec<Option<u8>> = vec![None; nregs];
    let mut reg_is_this = vec![false; nregs];
    let mut reg_ta_kind: Vec<Option<u8>> = vec![None; nregs];
    let mut reg_ta_ctor_kind: Vec<Option<u8>> = vec![None; nregs];
    let mut reg_direct_closure: Vec<Option<u32>> = vec![None; nregs];
    for (&r, &k) in &snap.param_ta_kinds {
        if (r as usize) < nregs {
            reg_ta_kind[r as usize] = Some(k);
        }
    }
    for (&r, &cfid) in &snap.param_closures {
        if (r as usize) < nregs {
            reg_direct_closure[r as usize] = Some(cfid);
        }
    }
    if let Some(bb0) = bb_insts.first() {
        for di in bb0 {
            match di.op {
                DecodedOp::GetGlobalById { dst, atom, .. } => {
                    if (dst as usize) < nregs {
                        reg_is_this[dst as usize] = false;
                        reg_ta_kind[dst as usize] = None;
                        reg_ta_ctor_kind[dst as usize] = match view.string_to_rust(atom as u32).as_deref() {
                            Some("Uint8Array") => Some(0),
                            Some("Int32Array") => Some(5),
                            Some("Uint32Array") => Some(6),
                            Some("Float64Array") => Some(8),
                            _ => None,
                        };
                    }
                }
                DecodedOp::Construct { dst, base, .. } => {
                    if (dst as usize) < nregs && (base as usize) < nregs {
                        reg_is_this[dst as usize] = false;
                        reg_ta_kind[dst as usize] = reg_ta_ctor_kind[base as usize];
                        reg_ta_ctor_kind[dst as usize] = None;
                    }
                }
                DecodedOp::LoadThis(dst) => {
                    if (dst as usize) < nregs {
                        reg_is_this[dst as usize] = true;
                        reg_ta_ctor_kind[dst as usize] = None;
                    }
                }
                DecodedOp::GetUpval { dst, idx } => {
                    if (dst as usize) < nregs {
                        reg_uv_src[dst as usize] = Some(idx);
                        if let Some(&k) = snap.upval_ta_kinds.get(&idx) {
                            reg_ta_kind[dst as usize] = Some(k);
                        }
                    }
                }
                DecodedOp::GetUpvals { dst, start, count } => {
                    for k in 0..count {
                        let r = (dst + k) as usize;
                        if r < nregs {
                            reg_uv_src[r] = Some(start + k);
                            if let Some(&tk) = snap.upval_ta_kinds.get(&(start + k)) {
                                reg_ta_kind[r] = Some(tk);
                            }
                        }
                    }
                }
                DecodedOp::LoadCell { dst, cell } => {
                    if (dst as usize) < nregs && (cell as usize) < nregs {
                        if let Some(ui) = reg_uv_src[cell as usize] {
                            reg_uv_src[dst as usize] = Some(ui);
                        }
                        if let Some(tk) = reg_ta_kind[cell as usize] {
                            reg_ta_kind[dst as usize] = Some(tk);
                        }
                    }
                }
                DecodedOp::GetById { dst, obj, ic, .. } => {
                    if (dst as usize) < nregs && (obj as usize) < nregs {
                        if reg_is_this[obj as usize]
                            && let Some(&crate::snapshot::IcHint::MonoOwnInline { slot, .. }) =
                                snap.ic_hints.get(&ic)
                            && let Some(&tk) = snap.this_slot_ta_kinds.get(&slot)
                        {
                            reg_ta_kind[dst as usize] = Some(tk);
                        }
                        if let Some(&crate::snapshot::IcHint::ProtoJsMethod { fn_id: cfid, .. }) =
                            snap.ic_hints.get(&ic)
                        {
                            reg_direct_closure[dst as usize] = Some(cfid);
                        }
                    }
                }
                DecodedOp::Mov { dst, src } => {
                    if (dst as usize) < nregs && (src as usize) < nregs {
                        reg_is_this[dst as usize] = reg_is_this[src as usize];
                        if reg_uv_src[src as usize].is_some() {
                            reg_uv_src[dst as usize] = reg_uv_src[src as usize];
                        }
                        if reg_ta_kind[src as usize].is_some() {
                            reg_ta_kind[dst as usize] = reg_ta_kind[src as usize];
                        }
                        if reg_direct_closure[src as usize].is_some() {
                            reg_direct_closure[dst as usize] = reg_direct_closure[src as usize];
                        }
                    }
                }
                _ => {
                    if let Some(d) = decoded_dst_reg(&di.op)
                        && (d as usize) < nregs
                    {
                        reg_is_this[d as usize] = false;
                        reg_ta_kind[d as usize] = None;
                    }
                }
            }
        }
    }
    let mut written_outside_bb0 = RegSet::EMPTY;
    for di in bb_insts.iter().skip(1).flatten() {
        let (_, writes) = op_use_def(di.op, nregs as u16);
        written_outside_bb0.union_with(writes);
        // IterNext preserves dst on the done edge, but can change it on fallthrough.
        if let DecodedOp::IterNext { dst, .. } = di.op {
            written_outside_bb0.insert(dst);
        }
    }
    for r in 0..nregs {
        if written_outside_bb0.contains(r as u8) {
            continue;
        }
        if let Some(ui) = reg_uv_src[r] {
            if let Some(&cfid) = snap.upval_closures.get(&ui) {
                inv_closure[r] = Some(cfid);
            }
            if let Some(&nbid) = snap.upval_natives.get(&ui) {
                inv_native[r] = Some(nbid);
            }
        }
        if inv_closure[r].is_none()
            && let Some(cfid) = reg_direct_closure[r]
        {
            inv_closure[r] = Some(cfid);
        }
        if let Some(tk) = reg_ta_kind[r] {
            inv_ta[r] = Some(tk);
        }
    }
    (inv_closure, inv_ta, inv_native)
}

/// Post-lowering HIR profitability gate (`LLP 0029` §3.5). Keep call-heavy glue in dispatch.
pub(crate) fn is_hir_worth_compiling(
    hir: &crate::hir::HirFunction,
    code_len: u32,
    nregs: usize,
) -> bool {
    use crate::hir::{BlockId, HirOp, Terminator};
    if matches!(hir.blocks[0].term, Terminator::Deopt { .. })
        && hir.blocks[0].insts.len() <= nregs + 2
    {
        return false;
    }
    // @ref LLP 0032.002#2.4 — a literal can be on a factory's cold validation arm.
    // Elsewhere the extra compilation cost outweighed the work saved on ARM64.
    if cfg!(all(unix, feature = "jit", target_arch = "aarch64"))
        && hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::LoadStr(_)))
        && !hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::Construct { .. }))
    {
        return false;
    }
    let has_native_loop = hir.blocks.iter().any(|b| match b.term {
        Terminator::Jump { is_backedge, .. } => is_backedge,
        Terminator::Branch { then_backedge, else_backedge, .. } => then_backedge || else_backedge,
        _ => false,
    });
    let mut loop_block_set = vec![false; hir.blocks.len()];
    for (bi, b) in hir.blocks.iter().enumerate() {
        let mut mark_target = |t: BlockId| {
            let ti = t.0 as usize;
            if ti <= bi {
                for slot in loop_block_set.iter_mut().take(bi + 1).skip(ti) {
                    *slot = true;
                }
            }
        };
        match b.term {
            Terminator::Jump {
                target,
                is_backedge: true,
                ..
            } => mark_target(target),
            Terminator::Branch {
                then_bb,
                else_bb,
                then_backedge,
                else_backedge,
                ..
            } => {
                if then_backedge {
                    mark_target(then_bb);
                }
                if else_backedge {
                    mark_target(else_bb);
                }
            }
            _ => {}
        }
    }

    let mut native_ops = 0usize;
    let mut pure_compute_ops = 0usize;
    let mut scanner_ops = 0usize;
    let mut first_unit = None;
    let mut unit_cases = 0;
    let mut loop_push = false;
    let mut inline_char_code = false;
    let mut packed_element = false;
    let mut nested_entries = 0;
    let mut helper_ops = 0usize;
    let mut call_ops = 0usize;
    let mut loop_native_ops = 0usize;
    let mut loop_pure_compute_ops = 0usize;
    let mut compares_fields = false;
    let mut compares_keys = false;
    let mut loop_call_ops = 0usize;
    let mut loop_helper_ops = 0usize;
    for (bi, b) in hir.blocks.iter().enumerate() {
        let in_loop = loop_block_set[bi];
        for &iid in &b.insts {
            let inst = &hir.insts[iid.0 as usize];
            if inst.dead {
                continue;
            }
            match inst.op {
                HirOp::LoadPackedValuesElem { .. } => packed_element = true,
                HirOp::ChargeCallFuel { count: 2, .. } => nested_entries += 1,
                HirOp::SingleUnit { val, .. } if in_loop => {
                    unit_cases += usize::from(*first_unit.get_or_insert(val) == val);
                }
                HirOp::LoadCell(_) => scanner_ops += 1,
                HirOp::F64Bin { .. }
                | HirOp::F64Neg(_)
                | HirOp::F64Abs(_)
                | HirOp::F64Sqrt(_)
                | HirOp::F64Min { .. }
                | HirOp::F64Max { .. }
                | HirOp::F64Cmp { .. }
                | HirOp::I32Bin { .. }
                | HirOp::I32BitNot(_)
                | HirOp::I32Cmp { .. }
                | HirOp::InlineStrCharCode { .. }
                | HirOp::LoadTypedArrayElem { .. }
                | HirOp::StoreTypedArrayElem { .. }
                // @ref LLP 0032.002#2.4 — a guarded double store is native work.
                | HirOp::StorePackedDoubleElem { .. }
                | HirOp::DataViewGetU8 { .. }
                | HirOp::DataViewGetU16Be { .. }
                | HirOp::DataViewGetF64Be { .. }
                | HirOp::DataViewSetU8 { .. }
                | HirOp::DataViewSetU16Be { .. }
                | HirOp::StoreTaElemSilentOob { .. }
                | HirOp::ArrayPushRet { .. } => {
                    native_ops += 1;
                    loop_push |= in_loop && matches!(inst.op, HirOp::ArrayPushRet { .. });
                    inline_char_code |= matches!(inst.op, HirOp::InlineStrCharCode { .. });
                    if let HirOp::I32Cmp { a, b, .. } = inst.op
                        && [a, b].iter().any(|&v| matches!(hir.inst(v).op, HirOp::InlineStrCharCode { .. }))
                    {
                        scanner_ops += 1;
                    }
                    pure_compute_ops += 1;
                    if in_loop {
                        loop_native_ops += 1;
                        loop_pure_compute_ops += 1;
                    }
                }
                HirOp::LoadObjSlot { .. }
                | HirOp::LoadObjSlotPoly { .. }
                | HirOp::LoadObjOverflowSlot { .. }
                | HirOp::StoreObjSlot { .. }
                | HirOp::StoreObjOverflowSlot { .. }
                | HirOp::AllocObjBuf { .. }
                | HirOp::AllocArrBuf { .. }
                | HirOp::GetByVal { .. }
                | HirOp::PutByVal { .. } => {
                    native_ops += 1;
                    if in_loop {
                        loop_native_ops += 1;
                    }
                }
                HirOp::Call { .. }
                | HirOp::CallProp { .. }
                | HirOp::Construct { .. }
                | HirOp::CallBuiltinOp { .. } => {
                    helper_ops += 1;
                    call_ops += 1;
                    if in_loop {
                        loop_call_ops += 1;
                        if let HirOp::Call { args, .. } = &inst.op {
                            // @ref LLP 0032.002#2.4 — before the loop warms up,
                            // two reads of the same key can still use the live caches.
                            if cfg!(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))
                                && let [x, y] = args.as_slice()
                            {
                                compares_keys = matches!((&hir.inst(*x).op, &hir.inst(*y).op),
                                    (HirOp::GetById { atom: a, .. }, HirOp::GetById { atom: b, .. }) if a == b);
                            }
                            compares_fields = args.len() == 2 && args.iter().all(|&a| matches!(hir.inst(a).op,
                                HirOp::LoadObjSlot { .. } | HirOp::LoadObjOverflowSlot { .. }));
                        }
                        loop_helper_ops += 1;
                    }
                }
                HirOp::GetById { .. }
                | HirOp::PutById { .. }
                | HirOp::GetGlobalById { .. }
                | HirOp::AllocObj { .. }
                | HirOp::AllocArr { .. }
                | HirOp::AllocClosure { .. }
                | HirOp::AllocClosure1 { .. }
                | HirOp::SetClosureUpval { .. }
                | HirOp::ArrayPush { .. }
                | HirOp::IterOpen { .. }
                | HirOp::IterNext { .. }
                | HirOp::IterClose { .. }
                | HirOp::StoreCell { .. } => {
                    helper_ops += 1;
                    if in_loop {
                        loop_helper_ops += 1;
                    }
                }
                _ => {}
            }
        }
    }
    // @ref LLP 0032.002#2.4 — recheck arithmetic and remaining calls before admission.
    if !has_native_loop {
        if code_len <= 400 && (2..=12).contains(&call_ops) && rebuild::branches_on_result(hir) {
            return true;
        }
        if cfg!(all(feature = "jit", unix, target_arch = "aarch64"))
            && !hir.has_cold_deopt && !hir.has_exc_handlers && call_ops <= 1 && code_len <= 320
            && hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::LoadThis))
        {
            if call_ops == 0 && pure_compute_ops >= 4
                && hir.insts.iter().filter(|i| !i.dead && matches!(i.op, HirOp::StoreObjSlot { .. })).nth(1).is_some()
                && std::env::var_os("IBEX_JIT_NO_FIELD_BRANCHES").is_none()
            {
                return true;
            }
            // @ref LLP 0032.002#2.4 — a field read after a method
            // can still be cold when the indexed receiver is missing.
            if cfg!(target_os = "macos") && call_ops == 1 && code_len <= 80
                && let Terminator::Branch { cond, .. } = hir.blocks[0].term
                && let HirOp::TaggedIsNullish(value) = hir.inst(cond).op
                && matches!(hir.inst(value).op, HirOp::GetByVal { .. })
                && hir.insts.iter().any(|i| !i.dead && matches!(&i.op, HirOp::CallProp { obj, args, .. }
                    if *obj == value && args.is_empty()))
                && hir.blocks.iter().any(|b| matches!(b.term, Terminator::Return(v)
                    if matches!(hir.inst(v).op, HirOp::GetById { .. })))
                && std::env::var_os("IBEX_JIT_NO_INDEXED_MEMBER").is_none()
            {
                return true;
            }
            if call_ops == 1 && code_len <= 80
                && hir.insts.iter().any(|i| !i.dead && matches!(&i.op, HirOp::CallProp { args, .. } if args.is_empty()))
                && hir.blocks.iter().any(|b| matches!(b.term, Terminator::Return(v)
                    if matches!(hir.inst(v).op, HirOp::LoadObjSlot { .. })))
                && std::env::var_os("IBEX_JIT_NO_SMALL_FORWARD").is_none()
            {
                return true;
            }
        }
        if code_len <= 256 && (1..=5).contains(&call_ops)
            && native_ops >= call_ops + 2 && updates_fields(hir)
        {
            return true;
        }
        if (native_ops >= 12 && pure_compute_ops > 0 && rebuild::record_result(hir, code_len))
            || crate::build_calls::computed_record(hir, code_len)
            || crate::build_calls::derived_record(hir, code_len, helper_ops, call_ops, pure_compute_ops) {
            return true;
        }
        if RECORD_JIT
            && code_len <= 160 && call_ops <= 2 && pure_compute_ops >= 2
            && hir.blocks.iter().any(|b| {
                let Terminator::Return(v) = b.term else { return false };
                let HirOp::Construct { args, .. } = &hir.inst(v).op else { return false };
                (2..=MAX_FACTORY_ARGS).contains(&args.len()) && args.iter().all(|&a| {
                    let HirOp::BoxF64(x) = hir.inst(a).op else { return false };
                    matches!(hir.inst(x).op, HirOp::F64Bin { .. })
                })
            })
            && std::env::var_os("IBEX_JIT_NO_NUMERIC_FACTORY").is_none()
        {
            return true;
        }
        if hir.has_cold_deopt {
            return false;
        }
    }
    // @ref LLP 0032.002#2.4 — two native operations suffice for an append
    // through an own slot if no generic lookup or call remains.
    if cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
        && !has_native_loop && code_len <= 24 && helper_ops == 0 && native_ops == 2
        && hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::ArrayPushRet { arr, .. }
            if matches!(hir.inst(arr).op, HirOp::LoadObjSlot { .. })))
        && std::env::var_os("IBEX_JIT_NO_FIELD_PUSH").is_none()
    {
        return true;
    }
    // @ref LLP 0032.002#2.4 — both inputs to one constructor come
    // from calls on record fields. The null arm may leave a cold lookup.
    if RECORD_JIT && code_len <= 256 && native_ops >= 4
        && (4..=8).contains(&call_ops) && rebuilds_pair(hir)
    {
        return true;
    }
    if has_native_loop && code_len <= 512 && loop_call_ops >= 2 && loop_native_ops >= 6
        && rebuild::linked_constructors(hir, &loop_block_set) { return true; }
    if has_native_loop && code_len <= 180 && loop_native_ops >= 4 && loop_helper_ops == 2
        && loop_call_ops == 2 && rebuild::typed_visit(hir, &loop_block_set) { return true; }
    if compares_keys && has_native_loop && !hir.has_cold_deopt && !hir.has_exc_handlers
        && code_len <= 320 && loop_call_ops == 1 && call_ops <= 2 && loop_helper_ops <= 6
        && compares_records(hir) && std::env::var_os("IBEX_JIT_NO_ARM_COMPARE").is_none()
    {
        return true;
    }
    // @ref LLP 0032.002#2.4 — a single comparison on two guarded fields in a direct traversal.
    if RECORD_JIT
        && has_native_loop && code_len <= 320 && loop_call_ops == 1
        && loop_helper_ops == 1 && loop_native_ops >= 4 && compares_fields
        && compares_records(hir)
        && std::env::var_os("IBEX_JIT_NO_RECORD_COMPARE").is_none()
    {
        return true;
    }
    // @ref LLP 0032.003#2.1 — repeated direct reads can pay for a longer traversal.
    if has_native_loop && packed_element && (call_ops <= 2 && code_len <= 180
        || call_ops <= 12 && code_len <= 384 && crate::build_calls::repeated_collection_reads(hir))
        && hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::GuardObjectEq { .. }))
    {
        return true;
    }
    // Credit a guarded index when two nested calls were inlined.
    // Keep standalone array scans on their region path.
    if has_native_loop && nested_entries >= 2 && packed_element {
        pure_compute_ops += 1;
    }
    // A guarded receiver and direct fields must pay for the single remaining
    // helper call. The existing no-loop cold-exit check still applies.
    if hir.guarded_method_update && !has_native_loop && code_len <= 128
        && call_ops == 1 && helper_ops == 1
        && pure_compute_ops > 0 && native_ops >= 6
        && hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::StoreObjSlot { .. }))
        && hir.blocks.iter().any(|b| matches!(b.term, Terminator::Return(v)
            if matches!(hir.inst(v).op, HirOp::CallProp { obj, .. }
                if matches!(hir.inst(obj).op, HirOp::LoadObjSlot { .. }))))
    {
        return true;
    }
    if cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
        && !has_native_loop && !hir.has_exc_handlers && code_len <= 256
        && (1..=4).contains(&call_ops) && helper_ops == call_ops
        && native_ops >= call_ops + 2 && pure_compute_ops >= 2
        && hir.insts.iter().any(|i| !i.dead && matches!(&i.op, HirOp::Call { args, .. }
            if matches!(args.as_slice(), [v] if matches!(hir.inst(*v).op, HirOp::LoadObjSlot { .. }))))
    {
        return true;
    }
    let has_pure_hot_loop = has_native_loop
        && loop_call_ops == 0
        && loop_native_ops >= 3
        && (loop_pure_compute_ops >= 3 || (loop_pure_compute_ops >= 1 && loop_helper_ops * 2 <= loop_native_ops));
    if has_native_loop && native_ops >= 10 && crate::build_calls::factory_chain(hir, code_len) {
        return true;
    }
    // @ref LLP 0032.002#2.4 — native scanner eligibility
    let native_scanner = has_native_loop
        && !hir.has_cold_deopt
        && code_len <= 2048
        && ((inline_char_code
            && pure_compute_ops >= call_ops
            && rebuild::scanner_pays(hir, scanner_ops, helper_ops))
            || (unit_cases >= 4 && loop_push && native_ops >= helper_ops));
    if !has_pure_hot_loop && !native_scanner {
        if (helper_ops > 0 && helper_ops * 2 > native_ops) || (code_len > 2048 && helper_ops >= 8) {
            return false;
        }
        if call_ops > 0 && pure_compute_ops < call_ops * 3 {
            return false;
        }
        if !has_native_loop {
            // Only compile straight-line functions with genuine numeric/bitwise/TypedArray compute
            // (`orient2d`, `_hashKey`, `_addTriangle`, `_link`, `intersects`, `calcBM25Score`, `vNum`, `vStr`).
            // Leave pure object-literal factories (`ReactElement`, `buildResolveInfo`, Prettier AST builders)
            // in `dispatch.c` to eliminate cold compile tax with zero execution regression!
            let ok_straight = code_len <= 256
                && ((call_ops == 0 && (pure_compute_ops >= 2 || (pure_compute_ops >= 1 && native_ops >= 3)))
                    || (call_ops <= 3 && native_ops >= call_ops * 2 && pure_compute_ops >= 4));
            if !ok_straight {
                return false;
            }
        }
    }
    // Reject large call-heavy switch/dispatchers (e.g. Prettier `fn#2029` 194 blocks / 10 calls /
    // 8 math ops, `fn#2203` 16 calls / 5 math ops) where compile time + I-cache pressure exceeds
    // runtime win, while keeping genuine compute/TA/string loops (`MiniSearch recurse`, `Delaunay`)!
    if call_ops > 0 && pure_compute_ops < call_ops * 2 && loop_pure_compute_ops < 8 {
        return false;
    }
    if hir.blocks.len() > 64 && pure_compute_ops < 20 {
        return false;
    }
    if code_len > 1536 && pure_compute_ops < 12 {
        return false;
    }
    true
}

#[cfg(test)]
mod tests;
