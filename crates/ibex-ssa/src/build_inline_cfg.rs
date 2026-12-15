//! Multi-block CFG-splitting speculative inliner (`build_inline_cfg.rs`) for `LLP 0029`.
//!
//! Runs post-SSA (after `simplify_trivial_block_params`) to inline small, acyclic, call-free
//! same-module JS helper functions and prototype methods that contain forward branches, property
//! reads, or `GetByVal`/`PutByVal` / TypedArray stores — e.g.:
//! - Delaunator `_link(a, b) { this._halfedges[a] = b; if (b !== -1) this._halfedges[b] = a; }`
//! - RBush `intersects(a, b)`, `contains(a, b)`, `toBBox(item)`
//! - Quickselect `swap2(arr, i, j)`
//! - MsgPack `StackPool.top()`, `Encoder.writeU8(v)`
//!
//! ### Correctness invariants (fuel & deopt safety):
//! 1. **Guards + call-entry fuel FIRST**: emits `GuardClosureFn` (or `GuardProtoEpoch + GuardObjShape +
//!    ChargeCallFuel`) BEFORE any side-effecting instruction in the callee!
//! 2. **Zero side-effects before deopt**: once the first `PutByVal` / `StoreObjSlot` / `PutById`
//!    runs, NO subsequent instruction inside the inlined callee may deopt to `call_pc`! Specifically,
//!    we only emit non-deopting/helper-fallback ops (`GetById`, `PutByVal` -> `SlowPutByVal`,
//!    `GetByVal` -> `SlowGetByVal`, `TaggedStrictEq`, `ToTruthy`) after the first store, OR
//!    emit all `GuardObjShape`/`GuardTypedArray` guards in the callee entry block BEFORE the first
//!    store! That guarantees 100% atomic deopt semantics (`LLP 0029` §3.2) and zero duplicate writes!
//! 3. **Exact `block_param_bc_regs` preservation**: newly created inline blocks carry an empty
//!    `block_param_bc_regs` entry (`Vec::new()`), and `hir.recompute_preds()` keeps dominators valid.

use crate::abi::{VAL_ETAG_FALSE, VAL_ETAG_NULL, VAL_ETAG_TRUE, VAL_ETAG_UNDEFINED};
use crate::build_calls::{ensure_tagged, unbox_f64, unbox_i32, unbox_index};
use crate::build_cfg::branch_target;
use crate::build_inline_helpers::{
    is_callee_recv_param, is_eligible_cfg_callee, stores_arguments_to_typed_fields,
    try_elide_dead_proto_get_by_id, try_inline_nested_proto_call,
};
use crate::hir::{
    BlockId, CmpOp, HirFunction, HirOp, IntBinOp, NumBinOp, Repr, Terminator, ValId, ValueType,
};
use crate::snapshot::{FeedbackSnapshot, IcHint};
use ibex_bc::decode::{DecodedInst, DecodedOp, decode_all};
use ibex_bc::format::ModuleView;
use std::collections::{BTreeMap, BTreeSet};

const MAX_INLINE_SITES_PER_FN: usize = 24;
/// Dedicated tiny-callee site budget (`<= 20` decoded insts, capped by total caller HIR size `<= 2400`)
/// per `LLP 0032.003` §2.1.2 (unlocks MsgPack `doDecodeSync`'s 62 tiny helper sites!).
const MAX_TINY_INLINE_SITES_PER_FN: usize = 64;
const TINY_CALLEE_MAX_INSTS: usize = 20;
const MAX_INLINE_CALLER_HIR_INSTS: usize = 2400;

/// Speculatively inline small acyclic multi-block helpers & methods (`Call` and `CallProp`)
/// by splitting the caller basic block at the call site into `pre -> callee_cfg -> post(ret_val)`.
pub(crate) fn run_post_ssa_cfg_inlining(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    snap: &FeedbackSnapshot,
    despec_pcs: &[u32],
) -> usize {
    // Only inline when caller has no exception handlers (keeps throw-to-interp PC mapping 1:1!)
    // and isn't already huge.
    if hir.has_exc_handlers || hir.insts.len() > 4096 || hir.blocks.len() > 160 {
        return 0;
    }
    let mut inlined = 0usize;
    let mut medium_inlined = 0usize;
    let mut bi = 0usize;
    let trace_inline = std::env::var_os("IBEX_JIT_INLINE_TRACE").is_some();
    let is_tiny_callee = |cfid: u32| -> bool {
        view.function_meta(cfid)
            .and_then(|m| view.function_code(&m))
            .and_then(|c| decode_all(c).ok())
            .is_some_and(|v| v.len() <= TINY_CALLEE_MAX_INSTS)
    };
    while bi < hir.blocks.len()
        && inlined < MAX_TINY_INLINE_SITES_PER_FN
        && hir.insts.len() <= MAX_INLINE_CALLER_HIR_INSTS
    {
        let mut found_site: Option<(usize, InlineSite, bool)> = None;
        for (pos, &iid) in hir.blocks[bi].insts.iter().enumerate() {
            let inst = &hir.insts[iid.0 as usize];
            if inst.dead || despec_pcs.contains(&inst.bc_pc) {
                continue;
            }
            match &inst.op {
                HirOp::CallProp { obj, ic, args, bc_pc, deopt, .. } => {
                    if let Some(&IcHint::ProtoJsMethod {
                        recv_shape_id, proto_mutation_epoch, fn_id: cfid, holder_slot, holder_is_overflow, proto_hops,
                    }) = snap.ic_hints.get(ic)
                        && cfid != hir.fn_id
                    {
                        let is_tiny = is_tiny_callee(cfid);
                        if (is_tiny || medium_inlined < MAX_INLINE_SITES_PER_FN)
                            && is_eligible_cfg_callee(view, cfid, snap, proto_hops == 1)
                        {
                            found_site = Some((
                                pos,
                                InlineSite {
                                    call_iid: iid, call_val: inst.val, bc_pc: *bc_pc, deopt: *deopt,
                                    cfid, args: args.clone(),
                                    kind: InlineCallKind::ProtoMethod {
                                        recv: *obj, recv_shape_id, proto_mutation_epoch,
                                        holder_slot, holder_is_overflow, dead_get_by_id: None,
                                    },
                                },
                                is_tiny,
                            ));
                            break;
                        } else if trace_inline {
                            eprintln!("[ibex-jit-inline] caller fn#{} pc={bc_pc} ic={ic} rejected fn#{cfid} (tiny={is_tiny})", hir.fn_id);
                        }
                    } else if trace_inline {
                        eprintln!("[ibex-jit-inline] caller fn#{} pc={bc_pc} ic={ic} hint={:?}", hir.fn_id, snap.ic_hints.get(ic));
                    }
                }
                HirOp::Call { callee, this_val, args, bc_pc, deopt, .. } => {
                    let resolved = crate::build_inline::resolve_ssa_callee_hint_pub(hir, *callee, snap);
                    if resolved.0.is_none()
                        && let HirOp::GetById { obj: gobj, ic, .. } = hir.inst(*callee).op
                        && gobj == *this_val
                        && let Some(&IcHint::ProtoJsMethod {
                            recv_shape_id, proto_mutation_epoch, fn_id: cfid, holder_slot, holder_is_overflow, proto_hops,
                        }) = snap.ic_hints.get(&ic)
                        && cfid != hir.fn_id
                        && is_eligible_cfg_callee(view, cfid, snap, proto_hops == 1)
                    {
                        let is_tiny = is_tiny_callee(cfid);
                        if is_tiny || medium_inlined < MAX_INLINE_SITES_PER_FN {
                            found_site = Some((
                                pos,
                                InlineSite {
                                    call_iid: iid, call_val: inst.val, bc_pc: *bc_pc, deopt: *deopt,
                                    cfid, args: args.clone(),
                                    kind: InlineCallKind::ProtoMethod {
                                        recv: *this_val, recv_shape_id, proto_mutation_epoch,
                                        holder_slot, holder_is_overflow, dead_get_by_id: Some(*callee),
                                    },
                                },
                                is_tiny,
                            ));
                            break;
                        }
                    }
                    let (cfid_opt, known_uv0, needs_guard) = resolved;
                    if known_uv0.is_none()
                        && let Some(cfid) = cfid_opt
                        && cfid != hir.fn_id
                        && is_eligible_cfg_callee(view, cfid, snap, false)
                    {
                        let is_tiny = is_tiny_callee(cfid);
                        if is_tiny || medium_inlined < MAX_INLINE_SITES_PER_FN {
                            found_site = Some((
                                pos,
                                InlineSite {
                                    call_iid: iid, call_val: inst.val, bc_pc: *bc_pc, deopt: *deopt,
                                    cfid, args: args.clone(),
                                    kind: InlineCallKind::ClosureCall { callee: *callee, this_val: *this_val, needs_guard },
                                },
                                is_tiny,
                            ));
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some((pos, site, is_tiny)) = found_site
            && splice_cfg_callee(hir, view, snap, BlockId(bi as u32), pos, &site)
        {
            inlined += 1;
            if !is_tiny {
                medium_inlined += 1;
            }
            continue;
        }
        bi += 1;
    }
    if inlined > 0 {
        hir.recompute_preds();
    }
    inlined
}

#[derive(Copy, Clone)]
enum InlineCallKind {
    ProtoMethod {
        recv: ValId,
        recv_shape_id: u32,
        proto_mutation_epoch: u32,
        holder_slot: u16,
        holder_is_overflow: bool,
        dead_get_by_id: Option<ValId>,
    },
    ClosureCall {
        callee: ValId,
        this_val: ValId,
        needs_guard: bool,
    },
}

struct InlineSite {
    call_iid: crate::hir::InstId,
    call_val: ValId,
    bc_pc: u32,
    deopt: u32,
    cfid: u32,
    args: Vec<ValId>,
    kind: InlineCallKind,
}

// @ref LLP 0032.003#2.1 — keep the receiver when argument evaluation splits a method call.
// The ordinary closure inliner has already checked eligibility. Only reuse
// typed fields if every possible store uses an untouched argument pair
// and a guarded field loaded in the same basic block.
fn indexed_method(
    hir: &HirFunction,
    snap: &FeedbackSnapshot,
    site: &InlineSite,
    blocks: &[Vec<DecodedInst>],
    params: usize,
) -> Option<InlineCallKind> {
    let InlineCallKind::ClosureCall {
        callee,
        this_val,
        needs_guard: true,
    } = site.kind
    else {
        return None;
    };
    let HirOp::GetById { obj, ic, .. } = hir.inst(callee).op else {
        return None;
    };
    let &IcHint::ProtoJsMethod {
        recv_shape_id,
        proto_mutation_epoch,
        fn_id,
        holder_slot,
        holder_is_overflow,
        ..
    } = snap.ic_hints.get(&ic)?
    else {
        return None;
    };
    let DecodedOp::LoadThis(recv) = blocks.first()?.first()?.op else {
        return None;
    };
    if this_val != obj
        || fn_id != site.cfid
        || site.args.len() < params
        || (recv as usize) < params
        || snap.this_slot_ta_kinds.is_empty()
        || std::env::var_os("IBEX_JIT_NO_TYPED_CALL").is_some()
    {
        return None;
    }
    if !stores_arguments_to_typed_fields(blocks, snap, site.cfid, recv_shape_id, recv, params) {
        return None;
    }
    Some(InlineCallKind::ProtoMethod {
        recv: this_val,
        recv_shape_id,
        proto_mutation_epoch,
        holder_slot,
        holder_is_overflow,
        dead_get_by_id: Some(callee),
    })
}

fn splice_cfg_callee(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    snap: &FeedbackSnapshot,
    caller_bb: BlockId,
    call_pos: usize,
    site: &InlineSite,
) -> bool {
    let Some(meta) = view.function_meta(site.cfid) else {
        return false;
    };
    let Some(code) = view.function_code(&meta) else {
        return false;
    };
    let Ok(insts) = decode_all(code) else {
        return false;
    };
    // Partition callee bytecode into acyclic basic blocks.
    let mut leaders = BTreeSet::new();
    leaders.insert(0usize);
    for di in &insts {
        let next_pc = di.pc + di.len;
        if let Some(target) = branch_target(&di.op) {
            leaders.insert(target);
            if next_pc < code.len() {
                leaders.insert(next_pc);
            }
        } else if matches!(di.op, DecodedOp::Ret(_) | DecodedOp::RetUndef) && next_pc < code.len() {
            leaders.insert(next_pc);
        }
    }
    let leader_vec: Vec<usize> = leaders.iter().copied().collect();
    if leader_vec.len() > 16 {
        return false;
    }
    let mut bb_insts: Vec<Vec<DecodedInst>> = vec![Vec::new(); leader_vec.len()];
    let mut ci = 0usize;
    for di in insts {
        while ci + 1 < leader_vec.len() && di.pc >= leader_vec[ci + 1] {
            ci += 1;
        }
        bb_insts[ci].push(di);
    }

    // 1. Split `caller_bb` at `call_pos`:
    //    `caller_bb` keeps `insts[..call_pos]` + guards + jump to `callee_entry`.
    //    `post_bb` gets `insts[call_pos+1..]` + original `caller_bb.term`, with 1 param `ret_param`!
    let post_bb = hir.new_block(site.bc_pc);
    hir.block_param_bc_regs.push(Vec::new());
    let ret_param = hir.add_block_param(post_bb, ValueType::ANY_TAGGED);
    let tail_insts: Vec<crate::hir::InstId> = hir.blocks[caller_bb.0 as usize]
        .insts
        .split_off(call_pos + 1);
    let _popped_call = hir.blocks[caller_bb.0 as usize].insts.pop();
    let orig_term = core::mem::replace(
        &mut hir.blocks[caller_bb.0 as usize].term,
        Terminator::Deopt { deopt: site.deopt },
    );
    hir.blocks[post_bb.0 as usize].insts = tail_insts;
    hir.blocks[post_bb.0 as usize].term = orig_term;
    hir.insts[site.call_iid.0 as usize].dead = true;

    // 2. Emit guards + call-entry fuel in `caller_bb` BEFORE entering callee!
    let pc = site.bc_pc;
    let deopt = site.deopt;
    let call_kind =
        indexed_method(hir, snap, site, &bb_insts, meta.num_params as usize).unwrap_or(site.kind);
    let recv_val = match call_kind {
        InlineCallKind::ProtoMethod {
            recv,
            recv_shape_id,
            proto_mutation_epoch,
            dead_get_by_id,
            ..
        } => {
            if let Some(get_val) = dead_get_by_id {
                try_elide_dead_proto_get_by_id(hir, caller_bb, get_val, pc, site.deopt);
                // An intervening call can change the prototype after the
                // lookup. When we keep the lookup, check its actual result.
                if !hir.inst(get_val).dead {
                    hir.emit(caller_bb, pc, ValueType::VOID, HirOp::GuardClosureFn {
                        val: get_val, fn_id: site.cfid, deopt,
                    });
                }
            }
            // Compute the max inline slot read OR written on `this` inside this callee so the entry
            // `GuardObjShape` checks `min_inline_cap` ONCE BEFORE `ChargeCallFuel` & any store!
            let max_this_cap = bb_insts
                .iter()
                .flatten()
                .filter_map(|d| match d.op {
                    DecodedOp::GetById { ic, .. } | DecodedOp::PutById { ic, .. } => {
                        if let Some(&IcHint::MonoOwnInline { shape_id, slot }) =
                            snap.callee_ic_hints.get(&(site.cfid, ic))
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
                caller_bb,
                pc,
                ValueType::VOID,
                HirOp::GuardProtoEpoch {
                    expected: proto_mutation_epoch,
                    deopt,
                },
            );
            hir.emit(
                caller_bb,
                pc,
                ValueType {
                    shape_id: recv_shape_id,
                    ..ValueType::TAGGED_OBJECT
                },
                HirOp::GuardObjShape {
                    val: recv,
                    shape_id: recv_shape_id,
                    min_inline_cap: max_this_cap,
                    deopt,
                },
            )
        }
        InlineCallKind::ClosureCall {
            callee,
            this_val,
            needs_guard,
        } => {
            if needs_guard {
                hir.emit(
                    caller_bb,
                    pc,
                    ValueType::VOID,
                    HirOp::GuardClosureFn {
                        val: callee,
                        fn_id: site.cfid,
                        deopt,
                    },
                );
            }
            this_val
        }
    };

    // Wave 16: Pre-guard `this.<slot>` TypedArray fields and numeric `PutByVal` arg registers
    // in `caller_bb` BEFORE entering the callee (so ZERO stores have occurred if any guard deopts!).
    // Inside the callee, `PutByVal { obj: ta_from_this_slot, key: num_arg, val: num_arg }` then
    // lowers to GC-free, deopt-free `StoreTaElemSilentOob` — eliminating ALL `PutByVal` / `CALL_ALL`
    // side-effects in inlined `_link(a, b)` inside Delaunay `_addTriangle` & `_legalize`!
    let mut preguarded_this_ta: BTreeMap<u16, (ValId, u8)> = BTreeMap::new();
    let mut preguarded_arg_f64: BTreeMap<usize, ValId> = BTreeMap::new();
    let mut preguarded_arg_i32: BTreeMap<usize, ValId> = BTreeMap::new();
    if let InlineCallKind::ProtoMethod { recv_shape_id, .. } = call_kind {
        let mut ta_slots_needed: BTreeSet<(u16, u8)> = BTreeSet::new();
        for d in bb_insts.iter().flatten() {
            if let DecodedOp::GetById { ic, .. } = d.op
                && let Some(&IcHint::MonoOwnInline { shape_id, slot }) =
                    snap.callee_ic_hints.get(&(site.cfid, ic))
                && shape_id == recv_shape_id
                && let Some(&kind) = snap.this_slot_ta_kinds.get(&slot)
            {
                ta_slots_needed.insert((slot, kind));
            }
        }
        if !ta_slots_needed.is_empty() {
            for (slot, kind) in ta_slots_needed {
                let raw = hir.emit(
                    caller_bb,
                    pc,
                    ValueType::ANY_TAGGED,
                    HirOp::LoadObjSlot { obj: recv_val, slot },
                );
                let gta = hir.emit(
                    caller_bb,
                    pc,
                    ValueType::TAGGED_OBJECT,
                    HirOp::GuardTypedArray {
                        val: raw,
                        kind,
                        deopt,
                    },
                );
                preguarded_this_ta.insert(slot, (gta, kind));
            }
            // Also pre-unbox any caller args that are used as `PutByVal` key or val in this callee
            // (always valid when the arg is a number — e.g. `_link(a, b)` takes two integer indices!).
            for d in bb_insts.iter().flatten() {
                if let DecodedOp::PutByVal { key, val, .. } = d.op {
                    let vi = val as usize;
                    if vi < site.args.len() && !preguarded_arg_f64.contains_key(&vi) {
                        let fv = unbox_f64(hir, caller_bb, pc, site.args[vi], deopt);
                        preguarded_arg_f64.insert(vi, fv);
                    }
                    let ki = key as usize;
                    if ki < site.args.len() && !preguarded_arg_i32.contains_key(&ki) {
                        // Guard the original key before charging fuel or writing any element.
                        let iv = unbox_index(hir, caller_bb, pc, site.args[ki], deopt);
                        preguarded_arg_i32.insert(ki, iv);
                    }
                }
            }
        }
    }

    // 3. Allocate callee SSA blocks & block params for every callee bytecode register (`<= 24`).
    let nregs = meta.num_regs as usize;
    let mut cpc_to_bb: BTreeMap<usize, BlockId> = BTreeMap::new();
    let mut cbb_ids: Vec<BlockId> = Vec::with_capacity(leader_vec.len());
    for &lpc in &leader_vec {
        let nb = hir.new_block(pc);
        hir.block_param_bc_regs.push(Vec::new());
        cpc_to_bb.insert(lpc, nb);
        cbb_ids.push(nb);
    }
    // Track which callee arg registers (`0..site.args.len()`) are NEVER overwritten inside the callee
    // (e.g. `a` and `b` in `_link(a, b)`!), so their pre-guarded `(f64, i32)` values remain valid in ALL blocks!
    let mut reg_written = vec![false; nregs];
    for d in bb_insts.iter().flatten() {
        if let Some(dr) = callee_dst_reg(&d.op)
            && (dr as usize) < nregs
        {
            reg_written[dr as usize] = true;
        }
    }
    let callee_undef = hir.emit(
        caller_bb,
        pc,
        ValueType::ANY_TAGGED,
        HirOp::ConstTagged(VAL_ETAG_UNDEFINED),
    );
    let mut entry_regs: Vec<ValId> = vec![callee_undef; nregs];
    for (i, &av) in site.args.iter().enumerate() {
        if i < nregs {
            entry_regs[i] = ensure_tagged(hir, caller_bb, pc, av);
        }
    }
    // Wire `caller_bb -> cbb_ids[0]` (entry block takes no params; non-entry blocks take all `nregs`
    // and `rules::run_rules` immediately prunes every unused/trivial BlockParam!).
    hir.blocks[caller_bb.0 as usize].term = Terminator::Jump {
        target: cbb_ids[0],
        args: Vec::new(),
        is_backedge: false,
    };

    let mut cbb_entry_regs: Vec<Vec<ValId>> = Vec::with_capacity(leader_vec.len());
    cbb_entry_regs.push(entry_regs);
    for &cb in cbb_ids.iter().skip(1) {
        let mut rvals = Vec::with_capacity(nregs);
        for _ in 0..nregs {
            rvals.push(hir.add_block_param(cb, ValueType::ANY_TAGGED));
        }
        cbb_entry_regs.push(rvals);
    }

    // Track whether fuel has ALREADY been charged along every path reaching each callee block!
    // We defer `ChargeCallFuel` until immediately BEFORE the first side-effecting store (or inside
    // a nested `CallProp0`/`CallProp1` with `count: 2`, or right before `Ret`/`RetUndef` on a
    // store-free path!). That guarantees ZERO fuel is ever decremented if any guard inside the
    // callee (`LoadProtoMethodUpval`, `LoadObjOverflowSlot`, `DataViewGet*`, `GuardNum`, etc.)
    // deopts back to caller `call_pc`, giving 100% exact `--step-fuel` parity!
    //
    // Because callee CFG is acyclic and leaders are sorted in topological (increasing PC) order,
    // we propagate a single `fuel_charged: bool` state per block cleanly across merges via a
    // `cbb_fuel_state: Vec<Option<bool>>` — if two predecessors disagree (e.g. diamond where one
    // branch called a nested method or stored and the other skipped it), we emit `ChargeCallFuel`
    // on the uncharged incoming edge BEFORE jumping to the merge block so the merge block always
    // has uniform `fuel_charged = true`!
    let mut cbb_has_store_on_entry = vec![false; leader_vec.len()];
    let mut cbb_must_charge_on_entry = vec![false; leader_vec.len()];
    {
        // Forward dataflow over acyclic callee blocks (`0..leader_vec.len()`):
        // compute whether each block's exit charges fuel (via store or nested call) and whether
        // any successor merge receives mixed (charged + uncharged) predecessors!
        let mut blk_charges = vec![false; leader_vec.len()];
        for (bi, insts_b) in bb_insts.iter().enumerate() {
            blk_charges[bi] = insts_b.iter().any(|d| {
                matches!(
                    d.op,
                    DecodedOp::PutById { .. }
                        | DecodedOp::PutByVal { .. }
                        | DecodedOp::PutByIdx { .. }
                        | DecodedOp::CallProp0 { .. }
                        | DecodedOp::CallProp1 { .. }
                        | DecodedOp::CallThis2 { .. }
                )
            });
        }
        let mut pred_charged: Vec<(bool, bool)> = vec![(false, false); leader_vec.len()]; // (saw_charged, saw_uncharged)
        let mut exit_charged = vec![false; leader_vec.len()];
        pred_charged[0] = (false, true);
        for bi in 0..leader_vec.len() {
            let (sc, su) = pred_charged[bi];
            if !sc && !su {
                continue;
            }
            // If ANY predecessor already charged fuel (e.g. a branch stored or ran a nested call),
            // we force ALL uncharged edges into `bi` to emit `ChargeCallFuel { count: 1 }` before
            // entering `bi`, so inside `bi` fuel is UNIFORMLY already charged (`cbb_has_store_on_entry[bi] = true`)!
            let in_charged = sc;
            cbb_has_store_on_entry[bi] = in_charged;
            cbb_must_charge_on_entry[bi] = sc && su;
            let out_charged = in_charged || blk_charges[bi];
            exit_charged[bi] = out_charged;
            let mut mark_succ = |tgt_pc: usize| {
                if let Some(ti) = leader_vec.iter().position(|&p| p == tgt_pc) {
                    if out_charged {
                        pred_charged[ti].0 = true;
                    } else {
                        pred_charged[ti].1 = true;
                    }
                }
            };
            let mut term_b = false;
            for d in &bb_insts[bi] {
                match d.op {
                    DecodedOp::Ret(_) | DecodedOp::RetUndef => {
                        term_b = true;
                        break;
                    }
                    DecodedOp::Jmp { target } | DecodedOp::Jmp32 { target } => {
                        mark_succ(target);
                        term_b = true;
                        break;
                    }
                    DecodedOp::JTrue { target, .. }
                    | DecodedOp::JFalse { target, .. }
                    | DecodedOp::JLess { target, .. }
                    | DecodedOp::JLessN { target, .. }
                    | DecodedOp::JLeN { target, .. }
                    | DecodedOp::JStrictEq { target, .. }
                    | DecodedOp::JStrictNeq { target, .. }
                    | DecodedOp::JStrictEqI8 { target, .. }
                    | DecodedOp::JStrictNeqI8 { target, .. } => {
                        mark_succ(target);
                        mark_succ(d.pc + d.len);
                        term_b = true;
                        break;
                    }
                    _ => {}
                }
            }
            if !term_b {
                let fall_pc = bb_insts[bi].last().map_or(leader_vec[bi], |d| d.pc + d.len);
                mark_succ(fall_pc);
            }
        }
        let _ = exit_charged;
    }

    let any_store_in_callee = bb_insts.iter().flatten().any(|d| {
        matches!(
            d.op,
            DecodedOp::PutByVal { .. } | DecodedOp::PutByIdx { .. } | DecodedOp::PutById { .. }
        )
    });
    let mut emitted_store_so_far = false;

    for cbi in 0..leader_vec.len() {
        let bb = cbb_ids[cbi];
        let mut regs = cbb_entry_regs[cbi].clone();
        let mut fuel_charged = cbb_has_store_on_entry[cbi];
        // Per-block map: `callee_reg -> (preguarded_ta_val, kind)` for `this.<ta_slot>` loads!
        let mut reg_ta: Vec<Option<(ValId, u8)>> = vec![None; nregs];
        // Per-block map: `callee_reg -> (dv_obj_reg, builtin_id, proto_epoch)` for DataView method loads!
        let mut reg_dv_method: Vec<Option<(u8, u32, u32)>> = vec![None; nregs];
        let mut terminated = false;
        let pack_callee = |hir: &mut HirFunction, cur: &[ValId], tgt: BlockId| -> Vec<ValId> {
            if tgt == cbb_ids[0] {
                Vec::new()
            } else {
                cur.iter().map(|&v| ensure_tagged(hir, bb, pc, v)).collect()
            }
        };
        let emit_jump_to_callee_bb =
            |hir: &mut HirFunction,
             from_bb: BlockId,
             cur_regs: &[ValId],
             tgt_pc: usize,
             cur_fuel_charged: bool|
             -> (BlockId, Vec<ValId>) {
                let ti = leader_vec.iter().position(|&p| p == tgt_pc).unwrap();
                let tbb = cbb_ids[ti];
                let args = if tbb == cbb_ids[0] {
                    Vec::new()
                } else {
                    cur_regs.iter().map(|&v| ensure_tagged(hir, from_bb, pc, v)).collect()
                };
                if !cur_fuel_charged && cbb_has_store_on_entry[ti] {
                    // Edge from uncharged block into a merge block whose other predecessor already
                    // charged fuel (e.g. `if (cond) { store/call } return x;`): insert a tiny edge
                    // block that charges `-1` fuel before jumping to `tbb`!
                    let edge_bb = hir.new_block(pc);
                    hir.block_param_bc_regs.push(Vec::new());
                    hir.emit(
                        edge_bb,
                        pc,
                        ValueType::VOID,
                        HirOp::ChargeCallFuel { count: 1, deopt },
                    );
                    hir.blocks[edge_bb.0 as usize].term = Terminator::Jump {
                        target: tbb,
                        args,
                        is_backedge: false,
                    };
                    (edge_bb, Vec::new())
                } else {
                    (tbb, args)
                }
            };
        let _ = (&pack_callee, &cbb_must_charge_on_entry);

        for di in &bb_insts[cbi] {
            if let Some(dr) = callee_dst_reg(&di.op)
                && (dr as usize) < nregs
            {
                reg_ta[dr as usize] = None;
                reg_dv_method[dr as usize] = None;
            }
            match di.op {
                DecodedOp::Ret(r) => {
                    let rv = ensure_tagged(hir, bb, pc, regs[r as usize]);
                    if !fuel_charged {
                        hir.emit(bb, pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 1, deopt });
                    }
                    hir.blocks[bb.0 as usize].term = Terminator::Jump {
                        target: post_bb,
                        args: vec![rv],
                        is_backedge: false,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::RetUndef => {
                    if !fuel_charged {
                        hir.emit(bb, pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 1, deopt });
                    }
                    hir.blocks[bb.0 as usize].term = Terminator::Jump {
                        target: post_bb,
                        args: vec![callee_undef],
                        is_backedge: false,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::Mov { dst, src } => {
                    regs[dst as usize] = regs[src as usize];
                    reg_ta[dst as usize] = reg_ta[src as usize];
                }
                DecodedOp::LoadThis(d) => regs[d as usize] = recv_val,
                DecodedOp::LoadUndef(d) => regs[d as usize] = callee_undef,
                DecodedOp::LoadNull(d) => {
                    regs[d as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_NULL));
                }
                DecodedOp::LoadTrue(d) => {
                    regs[d as usize] = hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::ConstTagged(VAL_ETAG_TRUE));
                }
                DecodedOp::LoadFalse(d) => {
                    regs[d as usize] = hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::ConstTagged(VAL_ETAG_FALSE));
                }
                DecodedOp::LoadZero(d) => {
                    regs[d as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64(0.0f64.to_bits()));
                }
                DecodedOp::LoadI8 { dst, imm } => {
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
                }
                DecodedOp::LoadI32 { dst, imm } => {
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
                }
                DecodedOp::LoadConstF64 { dst, idx } => {
                    let bits = view.const_f64(idx).unwrap_or(f64::NAN).to_bits();
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64(bits));
                }
                // @ref LLP 0032.003#2.1 — read captures from the live method closure
                DecodedOp::GetUpval { dst, idx: start } | DecodedOp::GetUpvals { dst, start, .. } => {
                    let InlineCallKind::ProtoMethod { holder_slot, holder_is_overflow, .. } = call_kind
                    else {
                        unreachable!("only prototype methods can inline captured bindings");
                    };
                    let count = match di.op {
                        DecodedOp::GetUpvals { count, .. } => count,
                        _ => 1,
                    };
                    for k in 0..count {
                        regs[(dst + k) as usize] = hir.emit(
                            bb,
                            pc,
                            ValueType::ANY_TAGGED,
                            HirOp::LoadProtoMethodUpval {
                                recv: recv_val,
                                callee_fn_id: site.cfid,
                                holder_slot,
                                holder_is_overflow,
                                uv_idx: start + k,
                                deopt,
                            },
                        );
                    }
                }
                DecodedOp::LoadCell { dst, cell } => {
                    let tc = ensure_tagged(hir, bb, pc, regs[cell as usize]);
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::LoadCell(tc));
                }
                DecodedOp::GetGlobalById { dst, ic, .. } => {
                    let hint = snap.callee_ic_hints[&(site.cfid, ic)];
                    regs[dst as usize] = crate::build_calls::load_own_global(hir, bb, pc, hint, deopt)
                        .expect("eligibility requires an own global slot");
                }
                DecodedOp::GetById { dst, obj, atom, ic } => {
                    if let Some(&IcHint::ProtoMethod {
                        proto_mutation_epoch,
                        builtin_id,
                    }) = snap.callee_ic_hints.get(&(site.cfid, ic))
                        && matches!(
                            builtin_id,
                            crate::abi::BID_DATAVIEW_GET_UINT8
                                | crate::abi::BID_DATAVIEW_GET_UINT16
                                | crate::abi::BID_DATAVIEW_GET_FLOAT64
                                | crate::abi::BID_DATAVIEW_SET_UINT8
                                | crate::abi::BID_DATAVIEW_SET_UINT16
                        )
                    {
                        reg_dv_method[dst as usize] = Some((obj, builtin_id, proto_mutation_epoch));
                        regs[dst as usize] = callee_undef;
                        continue;
                    }
                    let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                    let chint = snap.callee_ic_hints.get(&(site.cfid, ic)).copied();
                    let is_guarded_this_inline = matches!(
                        (call_kind, chint),
                        (
                            InlineCallKind::ProtoMethod { recv_shape_id, .. },
                            Some(IcHint::MonoOwnInline { shape_id, .. })
                        ) if shape_id == recv_shape_id
                            && (to == recv_val || is_callee_recv_param(hir, to, recv_val))
                    );
                    let is_guarded_this_ov = matches!(
                        (call_kind, chint),
                        (
                            InlineCallKind::ProtoMethod { recv_shape_id, .. },
                            Some(IcHint::MonoOwnOverflow { shape_id, .. })
                        ) if shape_id == recv_shape_id
                            && (to == recv_val || is_callee_recv_param(hir, to, recv_val))
                    );
                    if let Some(IcHint::MonoOwnInline { shape_id, slot }) = chint
                        && (is_guarded_this_inline || !any_store_in_callee)
                    {
                        let g = if is_guarded_this_inline {
                            recv_val
                        } else {
                            hir.emit(
                                bb,
                                pc,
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
                            )
                        };
                        let loaded = if is_guarded_this_inline
                            && let Some(&(gta, kind)) = preguarded_this_ta.get(&slot)
                        {
                            reg_ta[dst as usize] = Some((gta, kind));
                            gta
                        } else {
                            hir.emit(
                                bb,
                                pc,
                                ValueType::ANY_TAGGED,
                                HirOp::LoadObjSlot { obj: g, slot },
                            )
                        };
                        regs[dst as usize] = loaded;
                    } else if let Some(IcHint::MonoOwnOverflow { shape_id, ov_slot }) = chint
                        && (is_guarded_this_ov || !any_store_in_callee)
                    {
                        let g = if is_guarded_this_ov {
                            recv_val
                        } else {
                            hir.emit(
                                bb,
                                pc,
                                ValueType {
                                    shape_id,
                                    ..ValueType::TAGGED_OBJECT
                                },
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
                            HirOp::LoadObjOverflowSlot {
                                obj: g,
                                ov_slot,
                                deopt,
                            },
                        );
                    } else if let Some(IcHint::PolyOwnInline { slots }) = chint
                        && !any_store_in_callee
                    {
                        regs[dst as usize] = hir.emit(
                            bb,
                            pc,
                            ValueType::ANY_TAGGED,
                            HirOp::LoadObjSlotPoly {
                                obj: to,
                                slots,
                                deopt,
                            },
                        );
                    } else {
                        let kstr = hir.emit(bb, pc, ValueType::TAGGED_STRING, HirOp::LoadStr(atom as u32));
                        regs[dst as usize] = hir.emit(
                            bb,
                            pc,
                            ValueType::ANY_TAGGED,
                            HirOp::GetByVal {
                                obj: to,
                                key: kstr,
                                deopt,
                                can_speculate: false,
                            },
                        );
                    }
                }
                DecodedOp::PutById { obj, val, atom, ic } => {
                    emitted_store_so_far = true;
                    if !fuel_charged {
                        hir.emit(bb, pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 1, deopt });
                        fuel_charged = true;
                    }
                    let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                    let tv = ensure_tagged(hir, bb, pc, regs[val as usize]);
                    let chint = snap.callee_ic_hints.get(&(site.cfid, ic)).copied();
                    let is_this = to == recv_val || is_callee_recv_param(hir, to, recv_val);
                    if let (
                        InlineCallKind::ProtoMethod { recv_shape_id, .. },
                        Some(IcHint::MonoOwnInline { shape_id, slot }),
                    ) = (call_kind, chint)
                        && is_this
                        && shape_id == recv_shape_id
                    {
                        hir.emit(
                            bb,
                            pc,
                            ValueType::VOID,
                            HirOp::StoreObjSlot {
                                obj: recv_val,
                                slot,
                                val: tv,
                                deopt,
                            },
                        );
                    } else if let (
                        InlineCallKind::ProtoMethod { recv_shape_id, .. },
                        Some(IcHint::MonoOwnOverflow { shape_id, ov_slot }),
                    ) = (call_kind, chint)
                        && is_this
                        && shape_id == recv_shape_id
                    {
                        hir.emit(
                            bb,
                            pc,
                            ValueType::VOID,
                            HirOp::StoreObjOverflowSlot {
                                obj: recv_val,
                                ov_slot,
                                val: tv,
                                deopt,
                            },
                        );
                    } else {
                        let kstr = hir.emit(bb, pc, ValueType::TAGGED_STRING, HirOp::LoadStr(atom as u32));
                        hir.emit(
                            bb,
                            pc,
                            ValueType::VOID,
                            HirOp::PutByVal {
                                obj: to,
                                key: kstr,
                                val: tv,
                                deopt,
                            },
                        );
                    }
                }
                DecodedOp::GetByVal { dst, obj, key } => {
                    let can_speculate = !emitted_store_so_far && !fuel_charged;
                    if can_speculate && let Some((gta, kind)) = reg_ta[obj as usize]
                    {
                        let idx = unbox_index(hir, bb, pc, regs[key as usize], deopt);
                        regs[dst as usize] = hir.emit(
                            bb,
                            pc,
                            ValueType::UNBOXED_F64,
                            HirOp::LoadTypedArrayElem { ta: gta, idx, kind, deopt },
                        );
                    } else {
                        let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                        let tk = ensure_tagged(hir, bb, pc, regs[key as usize]);
                        let op = HirOp::GetByVal { obj: to, key: tk, deopt, can_speculate };
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, op);
                    }
                }
                DecodedOp::PutByVal { obj, key, val } => {
                    emitted_store_so_far = true;
                    if !fuel_charged {
                        hir.emit(bb, pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 1, deopt });
                        fuel_charged = true;
                    }
                    let ki = key as usize;
                    let vi = val as usize;
                    if let Some((gta, kind)) = reg_ta[obj as usize]
                        && ki < nregs
                        && !reg_written[ki]
                        && vi < nregs
                        && !reg_written[vi]
                        && let Some(&k_i32) = preguarded_arg_i32.get(&ki)
                        && let Some(&v_f64) = preguarded_arg_f64.get(&vi)
                    {
                        hir.emit(
                            bb,
                            pc,
                            ValueType::VOID,
                            HirOp::StoreTaElemSilentOob {
                                ta: gta,
                                idx: k_i32,
                                val: v_f64,
                                kind,
                            },
                        );
                    } else {
                        let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                        let tk = ensure_tagged(hir, bb, pc, regs[key as usize]);
                        let tv = ensure_tagged(hir, bb, pc, regs[val as usize]);
                        hir.emit(bb, pc, ValueType::VOID, HirOp::PutByVal { obj: to, key: tk, val: tv, deopt });
                    }
                }
                DecodedOp::GetByIdx { dst, obj, idx } => {
                    let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                    let kf = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((idx as f64).to_bits()));
                    let tk = hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(kf));
                    let can_speculate = !emitted_store_so_far && !fuel_charged;
                    let op = HirOp::GetByVal { obj: to, key: tk, deopt, can_speculate };
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, op);
                }
                DecodedOp::PutByIdx { obj, val, idx } => {
                    emitted_store_so_far = true;
                    if !fuel_charged {
                        hir.emit(bb, pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 1, deopt });
                        fuel_charged = true;
                    }
                    let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                    let kf = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((idx as f64).to_bits()));
                    let tk = hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(kf));
                    let tv = ensure_tagged(hir, bb, pc, regs[val as usize]);
                    hir.emit(bb, pc, ValueType::VOID, HirOp::PutByVal { obj: to, key: tk, val: tv, deopt });
                }
                DecodedOp::Add { dst, a, b } => {
                    if emitted_store_so_far
                        && (!hir.val_ty(regs[a as usize]).is_known_number()
                            || !hir.val_ty(regs[b as usize]).is_known_number())
                    {
                        // After a store, NEVER emit deopting `GuardNum`! Use non-deopting `TaggedAdd`!
                        let ta = ensure_tagged(hir, bb, pc, regs[a as usize]);
                        let tb = ensure_tagged(hir, bb, pc, regs[b as usize]);
                        regs[dst as usize] = hir.emit(
                            bb,
                            pc,
                            ValueType::ANY_TAGGED,
                            HirOp::TaggedAdd { a: ta, b: tb, deopt, can_speculate: false },
                        );
                    } else {
                        let fa = unbox_f64(hir, bb, pc, regs[a as usize], deopt);
                        let fb = unbox_f64(hir, bb, pc, regs[b as usize], deopt);
                        regs[dst as usize] = hir.emit(
                            bb,
                            pc,
                            ValueType::UNBOXED_F64,
                            HirOp::F64Bin {
                                op: NumBinOp::Add,
                                a: fa,
                                b: fb,
                            },
                        );
                    }
                }
                DecodedOp::AddN { dst, a, b }
                | DecodedOp::Sub { dst, a, b }
                | DecodedOp::SubN { dst, a, b }
                | DecodedOp::Mul { dst, a, b }
                | DecodedOp::MulN { dst, a, b }
                | DecodedOp::Div { dst, a, b }
                | DecodedOp::DivN { dst, a, b }
                | DecodedOp::Mod { dst, a, b } => {
                    let fa = unbox_f64(hir, bb, pc, regs[a as usize], deopt);
                    let fb = unbox_f64(hir, bb, pc, regs[b as usize], deopt);
                    let op = match di.op {
                        DecodedOp::AddN { .. } => NumBinOp::Add,
                        DecodedOp::Sub { .. } | DecodedOp::SubN { .. } => NumBinOp::Sub,
                        DecodedOp::Mul { .. } | DecodedOp::MulN { .. } => NumBinOp::Mul,
                        DecodedOp::Div { .. } | DecodedOp::DivN { .. } => NumBinOp::Div,
                        _ => NumBinOp::Mod,
                    };
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op, a: fa, b: fb });
                }
                DecodedOp::CallProp0 { dst, obj, atom, ic } => {
                    let Some(&IcHint::ProtoJsMethod {
                        recv_shape_id,
                        proto_mutation_epoch,
                        fn_id: c2,
                        ..
                    }) = snap.callee_ic_hints.get(&(site.cfid, ic))
                    else {
                        unreachable!();
                    };
                    let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                    if let Some(inlined_v) = try_inline_nested_proto_call(
                        hir, view, snap, bb, pc, deopt, to, recv_shape_id, proto_mutation_epoch, c2, &[],
                    ) {
                        emitted_store_so_far = true;
                        fuel_charged = true;
                        regs[dst as usize] = inlined_v;
                    } else {
                        // Cold fallback: deopt cleanly before any store has occurred!
                        let _ = atom;
                        hir.blocks[bb.0 as usize].term = Terminator::Deopt { deopt };
                        terminated = true;
                        break;
                    }
                }
                DecodedOp::CallProp1 { dst, obj, a0, atom, ic } => {
                    let Some(&IcHint::ProtoJsMethod {
                        recv_shape_id,
                        proto_mutation_epoch,
                        fn_id: c2,
                        ..
                    }) = snap.callee_ic_hints.get(&(site.cfid, ic))
                    else {
                        unreachable!();
                    };
                    let to = ensure_tagged(hir, bb, pc, regs[obj as usize]);
                    let va0 = regs[a0 as usize];
                    if let Some(inlined_v) = try_inline_nested_proto_call(
                        hir, view, snap, bb, pc, deopt, to, recv_shape_id, proto_mutation_epoch, c2, &[va0],
                    ) {
                        if crate::build_inline_helpers::nested_proto_callee_has_store(view, c2) {
                            emitted_store_so_far = true;
                        }
                        fuel_charged = true;
                        regs[dst as usize] = inlined_v;
                    } else {
                        let _ = atom;
                        hir.blocks[bb.0 as usize].term = Terminator::Deopt { deopt };
                        terminated = true;
                        break;
                    }
                }
                DecodedOp::CallThis1 { dst, callee, this_r, a0 } => {
                    if let Some((dv_r, bid, proto_ep)) = reg_dv_method[callee as usize] {
                        debug_assert!(dv_r == this_r);
                        hir.emit(
                            bb,
                            pc,
                            ValueType::VOID,
                            HirOp::GuardProtoEpoch {
                                expected: proto_ep,
                                deopt,
                            },
                        );
                        let dv_v = ensure_tagged(hir, bb, pc, regs[this_r as usize]);
                        let idx_v = unbox_index(hir, bb, pc, regs[a0 as usize], deopt);
                        regs[dst as usize] = match bid {
                            crate::abi::BID_DATAVIEW_GET_UINT8 => hir.emit(
                                bb,
                                pc,
                                ValueType::i32_range(0, 255),
                                HirOp::DataViewGetU8 {
                                    dv: dv_v,
                                    idx: idx_v,
                                    deopt,
                                },
                            ),
                            crate::abi::BID_DATAVIEW_GET_UINT16 => hir.emit(
                                bb,
                                pc,
                                ValueType::i32_range(0, 65535),
                                HirOp::DataViewGetU16Be {
                                    dv: dv_v,
                                    idx: idx_v,
                                    deopt,
                                },
                            ),
                            crate::abi::BID_DATAVIEW_GET_FLOAT64 => hir.emit(
                                bb,
                                pc,
                                ValueType::UNBOXED_F64,
                                HirOp::DataViewGetF64Be {
                                    dv: dv_v,
                                    idx: idx_v,
                                    deopt,
                                },
                            ),
                            _ => unreachable!(),
                        };
                    } else {
                        // Cold branch call (e.g. `this.resizeBuffer(needed * 2)` inside `ensureBufferSizeToWrite`!):
                        // zero stores have executed yet, so deopt cleanly to caller `call_pc`!
                        hir.blocks[bb.0 as usize].term = Terminator::Deopt { deopt };
                        terminated = true;
                        break;
                    }
                }
                DecodedOp::CallThis2 { dst, callee, this_r, a0, a1 } => {
                    let Some((dv_r, bid, proto_ep)) = reg_dv_method[callee as usize] else {
                        unreachable!();
                    };
                    debug_assert!(dv_r == this_r);
                    emitted_store_so_far = true;
                    hir.emit(
                        bb,
                        pc,
                        ValueType::VOID,
                        HirOp::GuardProtoEpoch {
                            expected: proto_ep,
                            deopt,
                        },
                    );
                    let dv_v = ensure_tagged(hir, bb, pc, regs[this_r as usize]);
                    let idx_v = unbox_index(hir, bb, pc, regs[a0 as usize], deopt);
                    let val_v = unbox_i32(hir, bb, pc, regs[a1 as usize], deopt);
                    if !fuel_charged {
                        hir.emit(bb, pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 1, deopt });
                        fuel_charged = true;
                    }
                    match bid {
                        crate::abi::BID_DATAVIEW_SET_UINT8 => {
                            hir.emit(
                                bb,
                                pc,
                                ValueType::VOID,
                                HirOp::DataViewSetU8 {
                                    dv: dv_v,
                                    idx: idx_v,
                                    val: val_v,
                                    deopt,
                                },
                            );
                        }
                        crate::abi::BID_DATAVIEW_SET_UINT16 => {
                            hir.emit(
                                bb,
                                pc,
                                ValueType::VOID,
                                HirOp::DataViewSetU16Be {
                                    dv: dv_v,
                                    idx: idx_v,
                                    val: val_v,
                                    deopt,
                                },
                            );
                        }
                        _ => unreachable!(),
                    }
                    regs[dst as usize] = callee_undef;
                }
                DecodedOp::CallBuiltin { dst, bid, base, argc }
                    if bid == crate::abi::C_BID_BIGINT_STEP && argc == 2 =>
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
                DecodedOp::BitAnd { dst, a, b }
                | DecodedOp::BitOr { dst, a, b }
                | DecodedOp::BitXor { dst, a, b }
                | DecodedOp::Shl { dst, a, b }
                | DecodedOp::Shr { dst, a, b }
                | DecodedOp::UShr { dst, a, b } => {
                    let ia = unbox_i32(hir, bb, pc, regs[a as usize], deopt);
                    let ib = unbox_i32(hir, bb, pc, regs[b as usize], deopt);
                    let op = match di.op {
                        DecodedOp::BitAnd { .. } => IntBinOp::BitAnd,
                        DecodedOp::BitOr { .. } => IntBinOp::BitOr,
                        DecodedOp::BitXor { .. } => IntBinOp::BitXor,
                        DecodedOp::Shl { .. } => IntBinOp::Shl,
                        DecodedOp::Shr { .. } => IntBinOp::Shr,
                        _ => IntBinOp::UShr,
                    };
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_I32, HirOp::I32Bin { op, a: ia, b: ib });
                }
                DecodedOp::BitAndI8N { dst, src, imm } => {
                    let ia = unbox_i32(hir, bb, pc, regs[src as usize], deopt);
                    let im = hir.emit(bb, pc, ValueType::i32_range(imm as i32, imm as i32), HirOp::ConstI32(imm as i32));
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_I32, HirOp::I32Bin { op: IntBinOp::BitAnd, a: ia, b: im });
                }
                DecodedOp::BitAndU16N { dst, src, imm } => {
                    let ia = unbox_i32(hir, bb, pc, regs[src as usize], deopt);
                    let im = hir.emit(bb, pc, ValueType::i32_range(imm as i32, imm as i32), HirOp::ConstI32(imm as i32));
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_I32, HirOp::I32Bin { op: IntBinOp::BitAnd, a: ia, b: im });
                }
                DecodedOp::ShlI8 { dst, src, imm }
                | DecodedOp::ShrI8 { dst, src, imm }
                | DecodedOp::UShrI8 { dst, src, imm } => {
                    let ia = unbox_i32(hir, bb, pc, regs[src as usize], deopt);
                    let im = hir.emit(bb, pc, ValueType::i32_range(imm as i32, imm as i32), HirOp::ConstI32(imm as i32));
                    let op = match di.op {
                        DecodedOp::ShlI8 { .. } => IntBinOp::Shl,
                        DecodedOp::ShrI8 { .. } => IntBinOp::Shr,
                        _ => IntBinOp::UShr,
                    };
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_I32, HirOp::I32Bin { op, a: ia, b: im });
                }
                DecodedOp::IncDec { dst, old, delta } => {
                    regs[dst as usize] = crate::build_inline_helpers::inc_dec(hir, bb, pc, regs[old as usize], delta, deopt);
                }
                DecodedOp::AddI8N { dst, src, imm } => {
                    let fa = unbox_f64(hir, bb, pc, regs[src as usize], deopt);
                    let fb = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Add, a: fa, b: fb });
                }
                DecodedOp::Neg { dst, src } => {
                    let fa = unbox_f64(hir, bb, pc, regs[src as usize], deopt);
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Neg(fa));
                }
                DecodedOp::Eq { dst, a, b }
                | DecodedOp::Neq { dst, a, b }
                | DecodedOp::Lt { dst, a, b }
                | DecodedOp::Le { dst, a, b }
                | DecodedOp::Gt { dst, a, b }
                | DecodedOp::Ge { dst, a, b } => {
                    let fa = unbox_f64(hir, bb, pc, regs[a as usize], deopt);
                    let fb = unbox_f64(hir, bb, pc, regs[b as usize], deopt);
                    let cop = match di.op {
                        DecodedOp::Eq { .. } => CmpOp::Eq,
                        DecodedOp::Neq { .. } => CmpOp::Neq,
                        DecodedOp::Lt { .. } => CmpOp::Lt,
                        DecodedOp::Le { .. } => CmpOp::Le,
                        DecodedOp::Gt { .. } => CmpOp::Gt,
                        _ => CmpOp::Ge,
                    };
                    let br = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::F64Cmp { op: cop, a: fa, b: fb });
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(br));
                }
                DecodedOp::StrictEq { dst, a, b } | DecodedOp::StrictNeq { dst, a, b } => {
                    let ta = ensure_tagged(hir, bb, pc, regs[a as usize]);
                    let tb = ensure_tagged(hir, bb, pc, regs[b as usize]);
                    let op = if matches!(di.op, DecodedOp::StrictEq { .. }) {
                        HirOp::TaggedStrictEq { a: ta, b: tb }
                    } else {
                        HirOp::TaggedStrictNeq { a: ta, b: tb }
                    };
                    let br = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, op);
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(br));
                }
                DecodedOp::Not { dst, src } => {
                    let tb = match hir.val_ty(regs[src as usize]).repr {
                        Repr::Bool => regs[src as usize],
                        _ => {
                            let tv = ensure_tagged(hir, bb, pc, regs[src as usize]);
                            hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(tv))
                        }
                    };
                    let one = hir.emit(bb, pc, ValueType::i32_range(1, 1), HirOp::ConstI32(1));
                    let inv = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::I32Bin { op: IntBinOp::BitXor, a: tb, b: one });
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(inv));
                }
                DecodedOp::Jmp { target } | DecodedOp::Jmp32 { target } => {
                    let (tbb, args) = emit_jump_to_callee_bb(hir, bb, &regs, target, fuel_charged);
                    hir.blocks[bb.0 as usize].term = Terminator::Jump { target: tbb, args, is_backedge: false };
                    terminated = true;
                    break;
                }
                DecodedOp::JTrue { cond, target } | DecodedOp::JFalse { cond, target } => {
                    let tc = ensure_tagged(hir, bb, pc, regs[cond as usize]);
                    let bv = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(tc));
                    let (t_pc, f_pc) = if matches!(di.op, DecodedOp::JTrue { .. }) {
                        (target, di.pc + di.len)
                    } else {
                        (di.pc + di.len, target)
                    };
                    let (then_bb, then_args) = emit_jump_to_callee_bb(hir, bb, &regs, t_pc, fuel_charged);
                    let (else_bb, else_args) = emit_jump_to_callee_bb(hir, bb, &regs, f_pc, fuel_charged);
                    hir.blocks[bb.0 as usize].term = Terminator::Branch {
                        cond: bv,
                        then_bb,
                        then_args,
                        else_bb,
                        else_args,
                        then_backedge: false,
                        else_backedge: false,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::JLess { a, b, target }
                | DecodedOp::JLessN { a, b, target }
                | DecodedOp::JLeN { a, b, target } => {
                    let fa = unbox_f64(hir, bb, pc, regs[a as usize], deopt);
                    let fb = unbox_f64(hir, bb, pc, regs[b as usize], deopt);
                    let bv = hir.less_branch(bb, pc, fa, fb, matches!(di.op, DecodedOp::JLeN { .. }));
                    let (then_bb, then_args) = emit_jump_to_callee_bb(hir, bb, &regs, target, fuel_charged);
                    let (else_bb, else_args) = emit_jump_to_callee_bb(hir, bb, &regs, di.pc + di.len, fuel_charged);
                    hir.blocks[bb.0 as usize].term = Terminator::Branch {
                        cond: bv,
                        then_bb,
                        then_args,
                        else_bb,
                        else_args,
                        then_backedge: false,
                        else_backedge: false,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::JStrictEq { a, b, target } | DecodedOp::JStrictNeq { a, b, target } => {
                    let ta = ensure_tagged(hir, bb, pc, regs[a as usize]);
                    let tb = ensure_tagged(hir, bb, pc, regs[b as usize]);
                    let op = if matches!(di.op, DecodedOp::JStrictEq { .. }) {
                        HirOp::TaggedStrictEq { a: ta, b: tb }
                    } else {
                        HirOp::TaggedStrictNeq { a: ta, b: tb }
                    };
                    let bv = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, op);
                    let (then_bb, then_args) = emit_jump_to_callee_bb(hir, bb, &regs, target, fuel_charged);
                    let (else_bb, else_args) = emit_jump_to_callee_bb(hir, bb, &regs, di.pc + di.len, fuel_charged);
                    hir.blocks[bb.0 as usize].term = Terminator::Branch {
                        cond: bv,
                        then_bb,
                        then_args,
                        else_bb,
                        else_args,
                        then_backedge: false,
                        else_backedge: false,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::JStrictEqI8 { a, imm, target } | DecodedOp::JStrictNeqI8 { a, imm, target } => {
                    let ta = ensure_tagged(hir, bb, pc, regs[a as usize]);
                    let kf = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
                    let tb = hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(kf));
                    let op = if matches!(di.op, DecodedOp::JStrictEqI8 { .. }) {
                        HirOp::TaggedStrictEq { a: ta, b: tb }
                    } else {
                        HirOp::TaggedStrictNeq { a: ta, b: tb }
                    };
                    let bv = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, op);
                    let (then_bb, then_args) = emit_jump_to_callee_bb(hir, bb, &regs, target, fuel_charged);
                    let (else_bb, else_args) = emit_jump_to_callee_bb(hir, bb, &regs, di.pc + di.len, fuel_charged);
                    hir.blocks[bb.0 as usize].term = Terminator::Branch {
                        cond: bv,
                        then_bb,
                        then_args,
                        else_bb,
                        else_args,
                        then_backedge: false,
                        else_backedge: false,
                    };
                    terminated = true;
                    break;
                }
                _ => {
                    let _ = unbox_i32;
                    unreachable!();
                }
            }
        }
        if !terminated {
            let fall_pc = bb_insts[cbi].last().map_or(leader_vec[cbi], |d| d.pc + d.len);
            if cpc_to_bb.contains_key(&fall_pc) {
                let (tbb, args) = emit_jump_to_callee_bb(hir, bb, &regs, fall_pc, fuel_charged);
                hir.blocks[bb.0 as usize].term = Terminator::Jump { target: tbb, args, is_backedge: false };
            } else {
                if !fuel_charged {
                    hir.emit(bb, pc, ValueType::VOID, HirOp::ChargeCallFuel { count: 1, deopt });
                }
                hir.blocks[bb.0 as usize].term = Terminator::Jump {
                    target: post_bb,
                    args: vec![callee_undef],
                    is_backedge: false,
                };
            }
        }
    }

    // 5. Rewrite every use of `site.call_val` -> `ret_param` across the entire function!
    let mut rep: Vec<Option<ValId>> = vec![None; hir.val_to_inst.len()];
    rep[site.call_val.0 as usize] = Some(ret_param);
    crate::rules::apply_replacements(hir, &rep);
    true
}

/// Return the destination bytecode register written by an eligible CFG-inlined opcode, if any.
fn callee_dst_reg(op: &DecodedOp) -> Option<u8> {
    crate::build_cfg::decoded_dst_reg(op)
}
