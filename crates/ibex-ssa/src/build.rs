//! Single-pass `.ibc` + `FeedbackSnapshot` -> flat CFG-SSA HIR builder (`LLP 0029` §4).
//!
//! Uses explicit block-parameter SSA over verified `.ibc` bytecode with exact liveness-filtered
//! `DeoptState` snapshots at every speculative guard, backedge fuel check, and cold side exit.
//!
//! Unsupported cold opcodes (e.g., `Proxy`, `ForIn`, `DefineOwn`, `DeleteByVal`, `Construct`)
//! cleanly emit `Terminator::Deopt` so the hot loop stays native while cold paths resume
//! identically in `dispatch.c` via `ibex_jit_deopt_to_interp`.

mod factory;
use crate::abi::{
    BID_MATH_ABS, BID_MATH_FLOOR, BID_MATH_SQRT, VAL_ETAG_FALSE, VAL_ETAG_NULL, VAL_ETAG_TRUE, VAL_ETAG_UNDEFINED,
};
use crate::build_calls::{
    ensure_tagged, lower_call_prop0, lower_call_prop1, lower_call_prop2, try_lower_known_math_call, unbox_f64,
    unbox_i32, unbox_index,
};
use crate::build_cfg::{
    branch_target, compute_bc_block_liveness, compute_block_inst_live_before, decoded_dst_reg,
    quick_profitability_precheck,
};
use crate::hir::{
    BlockId, CmpOp, DeoptState, HirFunction, HirOp, IntBinOp, NumBinOp, Terminator, ValId, ValueType,
};
use crate::snapshot::{FeedbackSnapshot, IcHint};
use ibex_bc::decode::{DecodedInst, DecodedOp, decode_all};
use ibex_bc::format::{FunctionMeta, ModuleView};
use std::collections::{BTreeMap, BTreeSet};

/// Maximum single-unit `.ibc` bytecode size eligible for SSA compilation (`LLP 0029` §3.5: `>= 16 KiB`).
pub const MAX_SSA_CODE_BYTES: usize = 16 * 1024;
/// Maximum HIR instructions per compiled unit (`LLP 0029` §3.5: `16,384` nodes).
pub const MAX_SSA_HIR_INSTS: usize = 16_384;

/// Configuration knobs for `build_hir` (supports `-d=clobberdead`, specialization toggles, etc.).
#[derive(Clone, Debug)]
pub struct BuildConfig {
    pub specialize_math: bool,
    pub specialize_str_char_code: bool,
    pub specialize_pic_shapes: bool,
    pub specialize_typed_loops: bool,
    pub skip_profitability: bool,
    /// @ref LLP 0032.003#2.1 — replay cold prototype lookups in admitted bitwise wrappers and callers.
    pub guard_bit_calls: bool,
    pub method_loop: bool,
    /// Per-PC de-speculation list populated from prior deopts on recompile (`LLP 0032.000` §2.3):
    /// any `GetById`/`PutById`/`GetByVal`/inline site at these PCs lowers to generic non-deopting ops!
    pub despec_pcs: Vec<u32>,
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            specialize_math: true,
            specialize_str_char_code: true,
            specialize_pic_shapes: true,
            specialize_typed_loops: true,
            skip_profitability: false,
            guard_bit_calls: false,
            method_loop: false,
            despec_pcs: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub enum BuildError {
    TooLarge { code_len: usize },
    HasExceptionHandlers,
    Decode(String),
    TooManyHirNodes,
    NotWorthCompiling,
}

/// Build a flat CFG-SSA `HirFunction` from verified `.ibc` function `fn_id`.
pub fn build_hir(
    view: &ModuleView<'_>,
    fn_id: u32,
    snap: &FeedbackSnapshot,
    cfg: &BuildConfig,
) -> Result<HirFunction, BuildError> {
    let meta: FunctionMeta = view
        .function_meta(fn_id)
        .ok_or_else(|| BuildError::Decode(format!("missing fn#{fn_id}")))?;
    if meta.code_len as usize > MAX_SSA_CODE_BYTES {
        return Err(BuildError::TooLarge {
            code_len: meta.code_len as usize,
        });
    }
    let handlers = if meta.exc_count > 0 {
        view.function_handlers(fn_id).unwrap_or_default()
    } else {
        Vec::new()
    };
    let code = view
        .function_code(&meta)
        .ok_or_else(|| BuildError::Decode("invalid code slice".into()))?;
    let insts = decode_all(code).map_err(|e| BuildError::Decode(e.to_string()))?;
    if !cfg.skip_profitability && !quick_profitability_precheck(&insts) {
        return Err(BuildError::NotWorthCompiling);
    }

    let mut leaders = BTreeSet::new();
    let mut entry_loop = false;
    leaders.insert(0usize);
    for h in &handlers {
        if (h.handler_pc as usize) < code.len() {
            leaders.insert(h.handler_pc as usize);
        }
    }
    for di in &insts {
        let next_pc = di.pc + di.len;
        if let Some(target) = branch_target(&di.op) {
            entry_loop |= target == 0;
            leaders.insert(target);
            if next_pc < code.len() {
                leaders.insert(next_pc);
            }
        } else if matches!(
            di.op,
            DecodedOp::Ret(_) | DecodedOp::RetUndef | DecodedOp::Throw(_) | DecodedOp::ThrowError { .. }
        ) && next_pc < code.len()
        {
            leaders.insert(next_pc);
        }
    }

    // 2. Partition decoded instructions into basic blocks and map leader PC -> BlockId.
    let nregs = meta.num_regs as usize;
    let mut hir = HirFunction::new(fn_id, meta.num_regs, meta.num_ics);
    hir.has_exc_handlers = !handlers.is_empty();
    if snap.overflow_caps.values().any(|&cap| cap > u32::from(u16::MAX)) {
        return Err(BuildError::NotWorthCompiling);
    }
    hir.overflow_caps.clone_from(&snap.overflow_caps);
    let (track_poly, track_text) = hir.record_inline_hints(snap, &insts, code, cfg.specialize_pic_shapes);
    let mut pc_to_bb: BTreeMap<usize, BlockId> = BTreeMap::new();
    // @ref LLP 0032.001#2.1 — keep EntryReg loads outside a loop at PC zero.
    let leader_vec: Vec<_> = entry_loop.then_some(0).into_iter().chain(leaders).collect();
    for &lpc in &leader_vec {
        let bb = hir.new_block(lpc as u32);
        pc_to_bb.insert(lpc, bb);
    }
    // @ref LLP 0032.003#2.1 — both hints still require live array guards.
    let live = snap.live_realm && handlers.is_empty();
    let factory_loop = live && crate::build_calls::factory_loop(&insts);
    let receiver = live.then(|| crate::build_calls::indexed_receiver(&insts)).flatten();
    let indexed = receiver.or_else(|| if factory_loop { factory::indexed(&insts) } else { None });
    let repeated = cfg.method_loop && snap.live_realm && handlers.is_empty()
        && crate::build_inline_helpers::repeated_methods(&insts);
    let packed = ibex_heap::ElementsKind::PackedValues as u8;
    // @ref LLP 0032.001#2.1 — keep OSR, handlers and recompilation on the complete graph.
    let cold_scanner = !cfg.skip_profitability && snap.live_realm && handlers.is_empty()
        && cfg.despec_pcs.is_empty() && crate::build_cfg::scanner_switch(&insts)
        && crate::build_cfg::cold_scanner_feedback(snap);
    hir.guarded_method_update = cfg.guard_bit_calls || (cfg.specialize_pic_shapes && cfg.despec_pcs.is_empty()
        && crate::build_cfg::returns_method_update(&insts));
    let want_char = cfg.specialize_str_char_code
        && !snap.ic_hints.is_empty()
        && crate::build_cfg::character_cases(&insts);
    let bb_insts = crate::build_cfg::group_blocks(insts, &leader_vec);

    // Only live incoming bytecode registers need block parameters and snapshots.
    let (bc_live_in, bc_live_out, forward, successors) =
        compute_bc_block_liveness(&bb_insts, &pc_to_bb, nregs, &handlers);
    let cold = cold_scanner.then(|| crate::build_cfg::cold_blocks(&bb_insts, &successors, snap.empty_ics));
    let mut bb_param_regs: Vec<Vec<u8>> = Vec::with_capacity(leader_vec.len());

    // 3. Allocate entry registers (only live-in params/regs, plus a single shared `undef_val` for dead slots).
    let entry_bb = BlockId(0);
    let entry_undef = hir.emit(entry_bb, 0, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_UNDEFINED));
    let mut entry_regs: Vec<ValId> = vec![entry_undef; nregs];
    for (r, slot) in entry_regs.iter_mut().enumerate() {
        if r < meta.num_params as usize || bc_live_in[0].contains(r as u8) {
            *slot = hir.emit(entry_bb, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(r as u8));
        }
    }
    bb_param_regs.push(Vec::new());
    bb_param_regs.extend(bc_live_in.iter().skip(1).map(|ins| ins.iter().collect()));
    let mut regs = entry_regs;

    // 4. Lower each basic block into SSA HIR.
    // Pre-scan single-def bb0/entry registers for same-module closure & TypedArray hints!
    let (invariant_reg_closure, invariant_reg_ta, invariant_reg_native) =
        crate::build_cfg::scan_bb0_invariant_hints(&bb_insts, nregs, view, snap);
    // Track which bytecode registers are NEVER written in any block (so entry params like `query`
    // in MiniSearch `recurse` stay known ASCII strings across every block in the function!).
    let mut reg_ever_written = vec![false; nregs];
    for blk in &bb_insts {
        for di in blk {
            if let Some(d) = decoded_dst_reg(&di.op)
                && (d as usize) < nregs
            {
                reg_ever_written[d as usize] = true;
            }
        }
    }

    // Type hints for untouched parameters are invariant. Reset the
    // mutable scratch vectors at every block, even on a single edge.
    let mut known_native_fn: Vec<Option<u32>> = invariant_reg_native.clone();
    let mut known_str_method_obj: Vec<Option<u8>> = vec![None; nregs];
    let mut known_str_method_deopt: Vec<Option<u32>> = vec![None; nregs];
    let mut known_closure_fn: Vec<Option<u32>> = invariant_reg_closure.clone();
    let mut known_closure_uv0: Vec<Option<ValId>> = vec![None; nregs];
    let mut known_ta_kind: Vec<Option<u8>> = invariant_reg_ta.clone();
    let mut known_packed_arr_kind: Vec<Option<u8>> = vec![None; nregs];
    for (&r, &ek) in &snap.param_packed_arr_kinds {
        if (r as usize) < nregs && !reg_ever_written[r as usize] {
            known_packed_arr_kind[r as usize] = Some(ek);
        }
    }
    let mut known_ascii_str: Vec<bool> = vec![false; nregs];
    for &r in &snap.param_ascii_strs {
        if (r as usize) < nregs && !reg_ever_written[r as usize] {
            known_ascii_str[r as usize] = true;
        }
    }

    let scanned_chars = crate::build_calls::character_loops(&bb_insts, &known_ascii_str);
    for bi in 0..leader_vec.len() {
        let bb = BlockId(bi as u32);
        if bi != 0 {
            regs.fill(entry_undef);
            known_native_fn.copy_from_slice(&invariant_reg_native);
            known_str_method_obj.fill(None);
            known_str_method_deopt.fill(None);
            known_closure_fn.copy_from_slice(&invariant_reg_closure);
            known_closure_uv0.fill(None);
            known_ta_kind.copy_from_slice(&invariant_reg_ta);
            crate::build_cfg::enter_block(
                &mut hir, bb, forward[bi], &mut bb_param_regs[bi], &mut regs,
            );
        }
        let inst_live_before =
            compute_block_inst_live_before(&bb_insts[bi], bc_live_out[bi], nregs);
        let mut terminated = false;
        let mut char_cmp = None;

        for (di_idx, di) in bb_insts[bi].iter().enumerate() {
            if hir.insts.len() > MAX_SSA_HIR_INSTS {
                return Err(BuildError::TooManyHirNodes);
            }
            let pc = di.pc as u32;
            let post_pc = (di.pc + di.len) as u32;
            let live_at_di = &inst_live_before[di_idx];
            let mk_deopt = |hir: &mut HirFunction, cur_regs: &[ValId], deopt_pc: u32| -> u32 {
                let mut reg_map = Vec::with_capacity(live_at_di.len());
                for r in live_at_di.iter() {
                    let v = cur_regs[r as usize];
                    if v != entry_undef {
                        reg_map.push((r, v));
                    }
                }
                hir.add_deopt(DeoptState {
                    bc_pc: deopt_pc,
                    reg_map,
                })
            };
            let pack_edge_args = |hir: &mut HirFunction, cur_regs: &[ValId], target_bb: BlockId| -> Vec<ValId> {
                bb_param_regs[target_bb.0 as usize]
                    .iter()
                    .map(|&r| ensure_tagged(hir, bb, pc, cur_regs[r as usize]))
                    .collect()
            };
            if di_idx == 0 && cold.as_ref().is_some_and(|blocks| blocks[bi]) {
                let deopt = mk_deopt(&mut hir, &regs, pc);
                hir.blocks[bi].term = Terminator::Deopt { deopt };
                terminated = true;
                break;
            }
            // Invalidate `known_native_fn[dst]` whenever `dst` is written (re-set below for GetById).
            if let Some(dreg) = decoded_dst_reg(&di.op) {
                known_native_fn[dreg as usize] = None;
                known_str_method_obj[dreg as usize] = None;
                known_str_method_deopt[dreg as usize] = None;
                if !matches!(di.op, DecodedOp::Mov { .. } | DecodedOp::LoadCell { .. }) {
                    known_closure_fn[dreg as usize] = None;
                    known_closure_uv0[dreg as usize] = None;
                    known_ta_kind[dreg as usize] = None;
                }
            }

            match di.op {
                DecodedOp::Ret(r) => {
                    let v = ensure_tagged(&mut hir, bb, pc, regs[r as usize]);
                    hir.blocks[bi].term = Terminator::Return(v);
                    terminated = true;
                    break;
                }
                DecodedOp::RetUndef => {
                    let u = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_UNDEFINED));
                    hir.blocks[bi].term = Terminator::Return(u);
                    terminated = true;
                    break;
                }
                DecodedOp::Mov { dst, src } => {
                    regs[dst as usize] = regs[src as usize];
                    known_native_fn[dst as usize] = known_native_fn[src as usize];
                    known_closure_fn[dst as usize] = known_closure_fn[src as usize];
                    known_closure_uv0[dst as usize] = known_closure_uv0[src as usize];
                    known_ta_kind[dst as usize] = known_ta_kind[src as usize];
                }
                DecodedOp::LoadUndef(dst) => {
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_UNDEFINED));
                }
                DecodedOp::LoadNull(dst) => {
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_NULL));
                }
                DecodedOp::LoadTrue(dst) => {
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::ConstTagged(VAL_ETAG_TRUE));
                }
                DecodedOp::LoadFalse(dst) => {
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::ConstTagged(VAL_ETAG_FALSE));
                }
                DecodedOp::LoadZero(dst) => {
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64(0.0f64.to_bits()));
                }
                DecodedOp::LoadI8 { dst, imm } => {
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
                }
                DecodedOp::LoadI32 { dst, imm } => {
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
                }
                DecodedOp::LoadConstF64 { dst, idx } => {
                    let fv = view.const_f64(idx).unwrap_or(f64::NAN);
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64(fv.to_bits()));
                }
                DecodedOp::LoadStr { dst, sid } => {
                    // @ref LLP 0032.001#2.1 — fold a dead literal into its only branch
                    if want_char && !bc_live_out[bi].contains(dst) && !cfg.despec_pcs.contains(&pc)
                        && let Some(jump) = bb_insts[bi].get(di_idx + 1)
                        && let Some((r, c)) = crate::build_cfg::char_literal(view, dst, sid, jump)
                    {
                        let deopt = mk_deopt(&mut hir, &regs, pc);
                        let val = ensure_tagged(&mut hir, bb, pc, regs[r as usize]);
                        let code = hir.emit(bb, pc, ValueType::i32_range(-1, 65535), HirOp::SingleUnit { val, deopt });
                        let unit = hir.emit(bb, pc, ValueType::i32_range(c, c), HirOp::ConstI32(c));
                        char_cmp = Some((code, unit));
                    } else {
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_STRING, HirOp::LoadStr(sid));
                    }
                }
                DecodedOp::LoadGlobal(dst) => {
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::LoadGlobal);
                }
                DecodedOp::LoadThis(dst) => {
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::LoadThis);
                }
                DecodedOp::Add { dst, a, b } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let va = regs[a as usize];
                    let vb = regs[b as usize];
                    let is_observed_num_slot = |v: ValId| -> bool {
                        match hir.inst(v).op {
                            HirOp::LoadObjSlot { obj, slot } => {
                                let sid = hir.val_ty(obj).shape_id;
                                sid != 0 && snap.num_obj_slots.contains(&(sid, slot))
                            }
                            HirOp::LoadObjOverflowSlot { obj, ov_slot, .. } => {
                                let sid = hir.val_ty(obj).shape_id;
                                sid != 0 && snap.num_obj_ov_slots.contains(&(sid, ov_slot))
                            }
                            _ => false,
                        }
                    };
                    if let Some((a, b)) = crate::build_calls::guarded_inputs(&hir, bb, va, vb) {
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Add, a, b });
                    } else if hir.val_ty(va).is_known_number() && hir.val_ty(vb).is_known_number() {
                        let fa = unbox_f64(&mut hir, bb, pc, va, deopt);
                        let fb = unbox_f64(&mut hir, bb, pc, vb, deopt);
                        let sum = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Add, a: fa, b: fb });
                        regs[dst as usize] = sum;
                    } else if hir.val_ty(va).is_known_number()
                        || hir.val_ty(vb).is_known_number()
                        || is_observed_num_slot(va)
                        || is_observed_num_slot(vb)
                    {
                        // One operand is ALREADY a known number OR an object inline slot observed
                        // holding a number at compile time (`snap.num_obj_slots`, e.g. `c.a + c.b`
                        // or `this.pos + 1`!). Speculate numeric addition via `GuardNum` + `F64Bin(Add)`:
                        //  - Unboxes `sum` directly to `F64` across the loop phi (`rules.rs`)!
                        //  - Never triggers false deopts on string concat (`"str" + num` or string fields)!
                        let other_is_str = hir.val_ty(va).is_known_string() || hir.val_ty(vb).is_known_string();
                        if !other_is_str {
                            let fa = unbox_f64(&mut hir, bb, pc, va, deopt);
                            let fb = unbox_f64(&mut hir, bb, pc, vb, deopt);
                            let sum = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Add, a: fa, b: fb });
                            regs[dst as usize] = sum;
                        } else {
                            let ta = ensure_tagged(&mut hir, bb, pc, va);
                            let tb = ensure_tagged(&mut hir, bb, pc, vb);
                            regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::TaggedAdd { a: ta, b: tb, deopt, can_speculate: true });
                        }
                    } else {
                        let ta = ensure_tagged(&mut hir, bb, pc, va);
                        let tb = ensure_tagged(&mut hir, bb, pc, vb);
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::TaggedAdd { a: ta, b: tb, deopt, can_speculate: true });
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
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let fa = unbox_f64(&mut hir, bb, pc, regs[a as usize], deopt);
                    let fb = unbox_f64(&mut hir, bb, pc, regs[b as usize], deopt);
                    let op = match di.op {
                        DecodedOp::AddN { .. } => NumBinOp::Add,
                        DecodedOp::Sub { .. } | DecodedOp::SubN { .. } => NumBinOp::Sub,
                        DecodedOp::Mul { .. } | DecodedOp::MulN { .. } => NumBinOp::Mul,
                        DecodedOp::Div { .. } | DecodedOp::DivN { .. } => NumBinOp::Div,
                        DecodedOp::Mod { .. } => NumBinOp::Mod,
                        _ => unreachable!(),
                    };
                    let res = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op, a: fa, b: fb });
                    regs[dst as usize] = res;
                }
                DecodedOp::IncDec { dst, old, delta } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    regs[dst as usize] = crate::build_inline_helpers::inc_dec(&mut hir, bb, pc, regs[old as usize], delta, deopt);
                }
                DecodedOp::AddI8N { dst, src, imm } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let fa = unbox_f64(&mut hir, bb, pc, regs[src as usize], deopt);
                    let fb = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
                    let res = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Add, a: fa, b: fb });
                    regs[dst as usize] = res;
                }
                DecodedOp::Neg { dst, src } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let fa = unbox_f64(&mut hir, bb, pc, regs[src as usize], deopt);
                    let res = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Neg(fa));
                    regs[dst as usize] = res;
                }
                DecodedOp::BitAnd { dst, a, b }
                | DecodedOp::BitOr { dst, a, b }
                | DecodedOp::BitXor { dst, a, b }
                | DecodedOp::Shl { dst, a, b }
                | DecodedOp::Shr { dst, a, b } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let ia = unbox_i32(&mut hir, bb, pc, regs[a as usize], deopt);
                    let ib = unbox_i32(&mut hir, bb, pc, regs[b as usize], deopt);
                    let iop = match di.op {
                        DecodedOp::BitAnd { .. } => IntBinOp::BitAnd,
                        DecodedOp::BitOr { .. } => IntBinOp::BitOr,
                        DecodedOp::BitXor { .. } => IntBinOp::BitXor,
                        DecodedOp::Shl { .. } => IntBinOp::Shl,
                        DecodedOp::Shr { .. } => IntBinOp::Shr,
                        _ => unreachable!(),
                    };
                    let ir = hir.emit(bb, pc, ValueType::UNBOXED_I32, HirOp::I32Bin { op: iop, a: ia, b: ib });
                    regs[dst as usize] = ir;
                }
                DecodedOp::BitAndI8N { dst, src, imm } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let ia = unbox_i32(&mut hir, bb, pc, regs[src as usize], deopt);
                    let ib = hir.emit(bb, pc, ValueType::i32_range(imm as i32, imm as i32), HirOp::ConstI32(imm as i32));
                    let ir = hir.emit(bb, pc, ValueType::UNBOXED_I32, HirOp::I32Bin { op: IntBinOp::BitAnd, a: ia, b: ib });
                    regs[dst as usize] = ir;
                }
                DecodedOp::BitAndU16N { dst, src, imm } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let ia = unbox_i32(&mut hir, bb, pc, regs[src as usize], deopt);
                    let ib = hir.emit(bb, pc, ValueType::i32_range(imm as i32, imm as i32), HirOp::ConstI32(imm as i32));
                    let ir = hir.emit(bb, pc, ValueType::i32_range(0, imm as i32), HirOp::I32Bin { op: IntBinOp::BitAnd, a: ia, b: ib });
                    regs[dst as usize] = ir;
                }
                // @ref LLP 0032.001#2.1 — only a nonzero masked logical shift
                // guarantees a signed i32 result. Other UShr cases resume in dispatch.
                DecodedOp::ShlI8 { dst, src, imm } | DecodedOp::ShrI8 { dst, src, imm }
                | DecodedOp::UShrI8 { dst, src, imm }
                    if !matches!(di.op, DecodedOp::UShrI8 { .. })
                        || (imm & 31 != 0 && std::env::var_os("IBEX_JIT_NO_USHR_I8").is_none()) => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let ia = unbox_i32(&mut hir, bb, pc, regs[src as usize], deopt);
                    let sh = (imm & 31) as i32;
                    let ib = hir.emit(bb, pc, ValueType::i32_range(sh, sh), HirOp::ConstI32(sh));
                    let iop = match di.op {
                        DecodedOp::ShlI8 { .. } => IntBinOp::Shl,
                        DecodedOp::ShrI8 { .. } => IntBinOp::Shr,
                        _ => IntBinOp::UShr,
                    };
                    let ir = hir.emit(bb, pc, ValueType::UNBOXED_I32, HirOp::I32Bin { op: iop, a: ia, b: ib });
                    regs[dst as usize] = ir;
                }
                DecodedOp::BitNot { dst, src } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let ia = unbox_i32(&mut hir, bb, pc, regs[src as usize], deopt);
                    let ir = hir.emit(bb, pc, ValueType::UNBOXED_I32, HirOp::I32BitNot(ia));
                    regs[dst as usize] = ir;
                }
                DecodedOp::Not { dst, src } => {
                    let ts = ensure_tagged(&mut hir, bb, pc, regs[src as usize]);
                    let b = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(ts));
                    let one = hir.emit(bb, pc, ValueType::i32_range(1, 1), HirOp::ConstI32(1));
                    let inv = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::I32Bin { op: IntBinOp::BitXor, a: b, b: one });
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(inv));
                }
                DecodedOp::TypeOf { dst, src } => {
                    let ts = ensure_tagged(&mut hir, bb, pc, regs[src as usize]);
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_STRING, HirOp::TaggedTypeOf(ts));
                }
                DecodedOp::InstanceOf { dst, lhs, rhs } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tl = ensure_tagged(&mut hir, bb, pc, regs[lhs as usize]);
                    let tr = ensure_tagged(&mut hir, bb, pc, regs[rhs as usize]);
                    regs[dst as usize] = hir.emit(
                        bb, pc, ValueType::UNBOXED_BOOL,
                        HirOp::TaggedInstanceOf { lhs: tl, rhs: tr, inline_regs: 0, deopt },
                    );
                }
                DecodedOp::In { dst, key, obj } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tk = ensure_tagged(&mut hir, bb, pc, regs[key as usize]);
                    let to = ensure_tagged(&mut hir, bb, pc, regs[obj as usize]);
                    regs[dst as usize] = hir.emit(
                        bb, pc, ValueType::UNBOXED_BOOL,
                        HirOp::TaggedIn { key: tk, obj: to, deopt },
                    );
                }
                DecodedOp::StrictEq { dst, a, b } => {
                    let ta = ensure_tagged(&mut hir, bb, pc, regs[a as usize]);
                    let tb = ensure_tagged(&mut hir, bb, pc, regs[b as usize]);
                    let c = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::TaggedStrictEq { a: ta, b: tb });
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(c));
                }
                DecodedOp::StrictNeq { dst, a, b } => {
                    let ta = ensure_tagged(&mut hir, bb, pc, regs[a as usize]);
                    let tb = ensure_tagged(&mut hir, bb, pc, regs[b as usize]);
                    let c = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::TaggedStrictNeq { a: ta, b: tb });
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(c));
                }
                DecodedOp::Eq { dst, a, b }
                | DecodedOp::Neq { dst, a, b }
                | DecodedOp::Lt { dst, a, b }
                | DecodedOp::Le { dst, a, b }
                | DecodedOp::Gt { dst, a, b }
                | DecodedOp::Ge { dst, a, b } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    if let Some(v) = crate::build_calls::object_equality(
                        &mut hir, bb, pc, &di.op, [regs[a as usize], regs[b as usize]], deopt, (receiver, factory_loop, repeated),
                    ) {
                        regs[dst as usize] = v;
                        continue;
                    }
                    let fa = unbox_f64(&mut hir, bb, pc, regs[a as usize], deopt);
                    let fb = unbox_f64(&mut hir, bb, pc, regs[b as usize], deopt);
                    let cop = match di.op {
                        DecodedOp::Eq { .. } => CmpOp::Eq,
                        DecodedOp::Neq { .. } => CmpOp::Neq,
                        DecodedOp::Lt { .. } => CmpOp::Lt,
                        DecodedOp::Le { .. } => CmpOp::Le,
                        DecodedOp::Gt { .. } => CmpOp::Gt,
                        DecodedOp::Ge { .. } => CmpOp::Ge,
                        _ => unreachable!(),
                    };
                    let c = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::F64Cmp { op: cop, a: fa, b: fb });
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(c));
                }
                DecodedOp::Jmp { target } | DecodedOp::Jmp32 { target } => {
                    let is_back = target <= di.pc;
                    if is_back {
                        let deopt = mk_deopt(&mut hir, &regs, target as u32);
                        hir.emit(bb, pc, ValueType::VOID, HirOp::FuelCheck { target_pc: target as u32, deopt });
                    }
                    let tbb = pc_to_bb[&target];
                    let args = pack_edge_args(&mut hir, &regs, tbb);
                    hir.blocks[bi].term = Terminator::Jump { target: tbb, args, is_backedge: is_back };
                    terminated = true;
                    break;
                }
                DecodedOp::JTrue { cond, target } | DecodedOp::JFalse { cond, target } => {
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[cond as usize]);
                    let b = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(tc));
                    let tbb = pc_to_bb[&target];
                    let fbb = pc_to_bb[&(di.pc + di.len)];
                    let is_back = target <= di.pc;
                    let (then_bb, else_bb, then_back, else_back) = if matches!(di.op, DecodedOp::JTrue { .. }) {
                        (tbb, fbb, is_back, false)
                    } else {
                        (fbb, tbb, false, is_back)
                    };
                    let then_args = pack_edge_args(&mut hir, &regs, then_bb);
                    let else_args = pack_edge_args(&mut hir, &regs, else_bb);
                    hir.blocks[bi].term = Terminator::Branch {
                        cond: b,
                        then_bb,
                        then_args,
                        else_bb,
                        else_args,
                        then_backedge: then_back,
                        else_backedge: else_back,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::JNullish { cond, target } | DecodedOp::JNotNullish { cond, target } => {
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[cond as usize]);
                    let is_nullish = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::TaggedIsNullish(tc));
                    let tbb = pc_to_bb[&target];
                    let fbb = pc_to_bb[&(di.pc + di.len)];
                    let is_back = target <= di.pc;
                    let (then_bb, else_bb, then_back, else_back) = if matches!(di.op, DecodedOp::JNullish { .. }) {
                        (tbb, fbb, is_back, false)
                    } else {
                        (fbb, tbb, false, is_back)
                    };
                    let then_args = pack_edge_args(&mut hir, &regs, then_bb);
                    let else_args = pack_edge_args(&mut hir, &regs, else_bb);
                    hir.blocks[bi].term = Terminator::Branch {
                        cond: is_nullish,
                        then_bb,
                        then_args,
                        else_bb,
                        else_args,
                        then_backedge: then_back,
                        else_backedge: else_back,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::JTypeOf { src, tag, target } => {
                    let ts = ensure_tagged(&mut hir, bb, pc, regs[src as usize]);
                    let cond = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::TaggedIsTypeOf { val: ts, tag });
                    let tbb = pc_to_bb[&target];
                    let fbb = pc_to_bb[&(di.pc + di.len)];
                    let then_args = pack_edge_args(&mut hir, &regs, tbb);
                    let else_args = pack_edge_args(&mut hir, &regs, fbb);
                    hir.blocks[bi].term = Terminator::Branch {
                        cond,
                        then_bb: tbb,
                        then_args,
                        else_bb: fbb,
                        else_args,
                        then_backedge: target <= di.pc,
                        else_backedge: false,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::JLess { a, b, target }
                | DecodedOp::JLessN { a, b, target }
                | DecodedOp::JLeN { a, b, target } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let fa = unbox_f64(&mut hir, bb, pc, regs[a as usize], deopt);
                    let fb = unbox_f64(&mut hir, bb, pc, regs[b as usize], deopt);
                    let cond = hir.less_branch(bb, pc, fa, fb, matches!(di.op, DecodedOp::JLeN { .. }));
                    let tbb = pc_to_bb[&target];
                    let fbb = pc_to_bb[&(di.pc + di.len)];
                    let then_args = pack_edge_args(&mut hir, &regs, tbb);
                    let else_args = pack_edge_args(&mut hir, &regs, fbb);
                    hir.blocks[bi].term = Terminator::Branch {
                        cond,
                        then_bb: tbb,
                        then_args,
                        else_bb: fbb,
                        else_args,
                        then_backedge: target <= di.pc,
                        else_backedge: false,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::IncAndJLessN { ra, rb, target } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let fa = unbox_f64(&mut hir, bb, pc, regs[ra as usize], deopt);
                    let fb = unbox_f64(&mut hir, bb, pc, regs[rb as usize], deopt);
                    let one = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64(1.0f64.to_bits()));
                    let next_a = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Bin { op: NumBinOp::Add, a: fa, b: one });
                    regs[ra as usize] = next_a;
                    let cond = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::F64Cmp { op: CmpOp::Lt, a: next_a, b: fb });
                    let tbb = pc_to_bb[&target];
                    let fbb = pc_to_bb[&(di.pc + di.len)];
                    let then_args = pack_edge_args(&mut hir, &regs, tbb);
                    let else_args = pack_edge_args(&mut hir, &regs, fbb);
                    hir.blocks[bi].term = Terminator::Branch {
                        cond,
                        then_bb: tbb,
                        then_args,
                        else_bb: fbb,
                        else_args,
                        then_backedge: target <= di.pc,
                        else_backedge: false,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::JStrictEq { a, b, target } | DecodedOp::JStrictNeq { a, b, target } => {
                    let eq = matches!(di.op, DecodedOp::JStrictEq { .. });
                    let op = if let Some((a, b)) = char_cmp {
                        let op = if eq { CmpOp::Eq } else { CmpOp::Neq };
                        HirOp::I32Cmp { op, a, b }
                    } else {
                        let a = ensure_tagged(&mut hir, bb, pc, regs[a as usize]);
                        let b = ensure_tagged(&mut hir, bb, pc, regs[b as usize]);
                        if eq { HirOp::TaggedStrictEq { a, b } } else { HirOp::TaggedStrictNeq { a, b } }
                    };
                    let cond = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, op);
                    let tbb = pc_to_bb[&target];
                    let fbb = pc_to_bb[&(di.pc + di.len)];
                    let then_args = pack_edge_args(&mut hir, &regs, tbb);
                    let else_args = pack_edge_args(&mut hir, &regs, fbb);
                    hir.blocks[bi].term = Terminator::Branch {
                        cond,
                        then_bb: tbb,
                        then_args,
                        else_bb: fbb,
                        else_args,
                        then_backedge: target <= di.pc,
                        else_backedge: false,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::JStrictEqI8 { a, imm, target } | DecodedOp::JStrictNeqI8 { a, imm, target } => {
                    let ta = ensure_tagged(&mut hir, bb, pc, regs[a as usize]);
                    let kf = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((imm as f64).to_bits()));
                    let tb = hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(kf));
                    let op = if matches!(di.op, DecodedOp::JStrictEqI8 { .. }) {
                        HirOp::TaggedStrictEq { a: ta, b: tb }
                    } else {
                        HirOp::TaggedStrictNeq { a: ta, b: tb }
                    };
                    let cond = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, op);
                    let tbb = pc_to_bb[&target];
                    let fbb = pc_to_bb[&(di.pc + di.len)];
                    let then_args = pack_edge_args(&mut hir, &regs, tbb);
                    let else_args = pack_edge_args(&mut hir, &regs, fbb);
                    hir.blocks[bi].term = Terminator::Branch {
                        cond,
                        then_bb: tbb,
                        then_args,
                        else_bb: fbb,
                        else_args,
                        then_backedge: target <= di.pc,
                        else_backedge: false,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::GetLength { dst, obj } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let to = ensure_tagged(&mut hir, bb, pc, regs[obj as usize]);
                    regs[dst as usize] = crate::build_calls::lower_get_length(
                        &mut hir, view, snap, bb, pc, to,
                        known_ta_kind[obj as usize],
                        known_packed_arr_kind[obj as usize].or((indexed.and_then(|r| r.length) == Some(pc)).then_some(packed)),
                        scanned_chars.contains(&pc), cfg, deopt,
                    );
                }
                DecodedOp::GetById { dst, obj, atom, ic } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let to = ensure_tagged(&mut hir, bb, pc, regs[obj as usize]);
                    let prop_name = view.string_to_rust(atom as u32);
                    if track_text && prop_name.as_deref() == Some("lastIndex") { hir.last_index_atom = Some(atom); }
                    // @ref LLP 0032.000#2.3 — a pair of inputs can swap layouts
                    // after the only recompile. Keep both reads in program order.
                    let failed_peer = |peer: &DecodedInst| {
                        matches!(peer.op, DecodedOp::GetById { atom: key, obj: other, .. }
                            if key == atom && other != obj)
                            && cfg.despec_pcs.contains(&(peer.pc as u32))
                    };
                    let despec = cfg.despec_pcs.contains(&pc)
                        || (bi == 0 && !cfg.despec_pcs.is_empty()
                            && ((di_idx > 0 && failed_peer(&bb_insts[bi][di_idx - 1]))
                                || bb_insts[bi].get(di_idx + 1).is_some_and(failed_peer))
                            && std::env::var_os("IBEX_JIT_NO_PAIR_FIELDS").is_none());
                    if cfg.specialize_pic_shapes
                        && !despec
                        && let Some(&hint) = snap.ic_hints.get(&ic)
                    {
                        match hint {
                            IcHint::MonoOwnInline { shape_id, slot } if shape_id != 0 => {
                                let guarded = hir.emit(
                                    bb,
                                    pc,
                                    ValueType { shape_id, ..ValueType::TAGGED_OBJECT },
                                    HirOp::GuardObjShape {
                                        val: to,
                                        shape_id,
                                        min_inline_cap: slot + 1,
                                        deopt,
                                    },
                                );
                                regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::LoadObjSlot { obj: guarded, slot });
                                let slot_ta = if matches!(hir.inst(to).op, HirOp::LoadThis) {
                                    snap.this_slot_ta_kinds.get(&slot).copied()
                                } else {
                                    None
                                }
                                .or_else(|| snap.obj_slot_ta_kinds.get(&(shape_id, slot)).copied());
                                if let Some(tk) = slot_ta {
                                    known_ta_kind[dst as usize] = Some(tk);
                                    // `LLP 0032.003` §2.2.2: eagerly guard `this.<ta_slot>` (or nested
                                    // `record.bytes`) right at its `LoadObjSlot` (when `!despec`), so
                                    // `promote_typed_array_loops` hoists `LoadTaDataPtr` + `ArrOrTaLen`!
                                    if cfg.specialize_typed_loops
                                        && (bi == 0 || snap.obj_slot_ta_kinds.contains_key(&(shape_id, slot)))
                                    {
                                        let loaded = regs[dst as usize];
                                        regs[dst as usize] = hir.emit(
                                            bb,
                                            pc,
                                            ValueType::TAGGED_OBJECT,
                                            HirOp::GuardTypedArray { val: loaded, kind: tk, deopt },
                                        );
                                    }
                                }
                            }
                            IcHint::MonoOwnOverflow { shape_id, ov_slot } if shape_id != 0 => {
                                let guarded = hir.emit(
                                    bb,
                                    pc,
                                    ValueType { shape_id, ..ValueType::TAGGED_OBJECT },
                                    HirOp::GuardObjShape {
                                        val: to,
                                        shape_id,
                                        min_inline_cap: 0,
                                        deopt,
                                    },
                                );
                                regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::LoadObjOverflowSlot { obj: guarded, ov_slot, deopt });
                            }
                            IcHint::PolyOwnInline { slots } => {
                                let value = hir.emit(
                                    bb, pc, ValueType::ANY_TAGGED,
                                    HirOp::LoadObjSlotPoly { obj: to, slots, deopt },
                                );
                                regs[dst as usize] = value;
                                if track_poly {
                                    hir.poly_atoms.insert(value, atom);
                                }
                            }
                            IcHint::OwnNativeFn { shape_id, slot, is_overflow, builtin_id } => {
                                let guarded = hir.emit(
                                    bb,
                                    pc,
                                    ValueType { shape_id, ..ValueType::TAGGED_OBJECT },
                                    HirOp::GuardObjShape {
                                        val: to,
                                        shape_id,
                                        min_inline_cap: if is_overflow { 0 } else { slot + 1 },
                                        deopt,
                                    },
                                );
                                regs[dst as usize] = if is_overflow {
                                    hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::LoadObjOverflowSlot { obj: guarded, ov_slot: slot, deopt })
                                } else {
                                    hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::LoadObjSlot { obj: guarded, slot })
                                };
                                known_native_fn[dst as usize] = Some(builtin_id);
                            }
                            IcHint::ProtoJsGetter {
                                recv_shape_id,
                                proto_mutation_epoch,
                                fn_id: getter_fn,
                            } if getter_fn != fn_id => {
                                if let Some(inlined) = crate::build_inline::try_inline_proto_pure_leaf(
                                    &mut hir,
                                    view,
                                    snap,
                                    bb,
                                    pc,
                                    to,
                                    recv_shape_id,
                                    proto_mutation_epoch,
                                    getter_fn,
                                    &[],
                                    deopt,
                                ) {
                                    regs[dst as usize] = inlined;
                                } else {
                                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::GetById { obj: to, atom, ic, dst_bc_reg: dst, bc_pc: pc, post_pc, deopt });
                                }
                            }
                            IcHint::StringMethod { proto_mutation_epoch }
                                if cfg.specialize_str_char_code
                                    && prop_name.as_deref() == Some("charCodeAt") =>
                            {
                                let paired_pure_call = crate::build_calls::is_paired_pure_char_code_at(
                                    &bb_insts[bi],
                                    di_idx,
                                    dst,
                                    obj,
                                    nregs,
                                    &pc_to_bb,
                                    &bc_live_in,
                                );
                                hir.emit(bb, pc, ValueType::VOID, HirOp::GuardProtoEpoch { expected: proto_mutation_epoch, deopt });
                                if paired_pure_call {
                                    hir.emit(bb, pc, ValueType::TAGGED_STRING, HirOp::GuardInlineAsciiStr { val: to, deopt });
                                    regs[dst as usize] = entry_undef;
                                    known_native_fn[dst as usize] = Some(crate::abi::BID_STRING_CHAR_CODE_AT);
                                    known_str_method_obj[dst as usize] = Some(obj);
                                    known_str_method_deopt[dst as usize] = Some(deopt);
                                } else {
                                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::GetById { obj: to, atom, ic, dst_bc_reg: dst, bc_pc: pc, post_pc, deopt });
                                    known_native_fn[dst as usize] = Some(crate::abi::BID_STRING_CHAR_CODE_AT);
                                    known_str_method_obj[dst as usize] = Some(obj);
                                    known_str_method_deopt[dst as usize] = None;
                                }
                            }
                            _ => {
                                regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::GetById { obj: to, atom, ic, dst_bc_reg: dst, bc_pc: pc, post_pc, deopt });
                                if track_text { hir.record_text_read(regs[dst as usize], hint, prop_name.as_deref()); }
                            }
                        }
                    } else {
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::GetById { obj: to, atom, ic, dst_bc_reg: dst, bc_pc: pc, post_pc, deopt });
                        if despec && bi == 0 && cfg.specialize_pic_shapes {
                            hir.record_soft_read(regs[dst as usize], snap.ic_hints.get(&ic));
                        }
                    }
                }
                DecodedOp::PutById { val, atom, ic, .. }
                | DecodedOp::PutGlobalById { val, atom, ic } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let hint = snap.ic_hints.get(&ic).copied()
                        .filter(|_| cfg.specialize_pic_shapes && !cfg.despec_pcs.contains(&pc));
                    // @ref LLP 0032.002#2.4 — cached own global writes reuse PutById checks.
                    let to = match di.op {
                        DecodedOp::PutById { obj, .. } => ensure_tagged(&mut hir, bb, pc, regs[obj as usize]),
                        _ if snap.live_realm && matches!(hint,
                            Some(IcHint::MonoOwnInline { shape_id: 1.., .. }
                                | IcHint::MonoOwnOverflow { shape_id: 1.., .. }))
                            && std::env::var_os("IBEX_JIT_NO_GLOBAL_STORE").is_none() =>
                            hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::LoadGlobal),
                        _ => {
                            hir.has_cold_deopt = true;
                            hir.declined_ops.push(di.opcode);
                            hir.blocks[bi].term = Terminator::Deopt { deopt };
                            terminated = true;
                            break;
                        }
                    };
                    let tv = ensure_tagged(&mut hir, bb, pc, regs[val as usize]);
                    let store = match hint {
                        Some(IcHint::MonoOwnInline { shape_id, slot }) if shape_id != 0 => {
                            let obj = hir.emit(bb, pc, ValueType { shape_id, ..ValueType::TAGGED_OBJECT },
                                HirOp::GuardObjShape { val: to, shape_id, min_inline_cap: slot + 1, deopt });
                            HirOp::StoreObjSlot { obj, slot, val: tv, deopt }
                        }
                        Some(IcHint::MonoOwnOverflow { shape_id, ov_slot }) if shape_id != 0 => {
                            let obj = hir.emit(bb, pc, ValueType { shape_id, ..ValueType::TAGGED_OBJECT },
                                HirOp::GuardObjShape { val: to, shape_id, min_inline_cap: 0, deopt });
                            HirOp::StoreObjOverflowSlot { obj, ov_slot, val: tv, deopt }
                        }
                        _ => HirOp::PutById { obj: to, val: tv, atom, ic, deopt },
                    };
                    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
                    if !matches!(store, HirOp::PutById { .. }) { hir.own_store_pcs.push(pc); }
                    hir.emit(bb, pc, ValueType::VOID, store);
                }
                DecodedOp::GetGlobalById { dst, atom, ic } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    regs[dst as usize] = if cfg.specialize_pic_shapes
                        && let Some(&hint) = snap.ic_hints.get(&ic)
                        && let Some(val) = crate::build_calls::load_own_global(&mut hir, bb, pc, hint, deopt)
                    {
                        val
                    } else {
                        hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::GetGlobalById { atom, ic, deopt })
                    };
                }
                DecodedOp::GetByVal { dst, obj, key } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let to = ensure_tagged(&mut hir, bb, pc, regs[obj as usize]);
                    regs[dst as usize] = crate::build_calls::lower_get_by_val(
                        &mut hir, bb, pc, to, regs[key as usize],
                        known_ta_kind[obj as usize],
                        known_packed_arr_kind[obj as usize].or(indexed.is_some_and(|r| r.read == pc).then_some(packed)),
                        known_ascii_str[obj as usize] || scanned_chars.contains(&pc),
                        cfg.specialize_typed_loops,
                        cfg.specialize_str_char_code,
                        cfg.despec_pcs.contains(&pc),
                        deopt,
                    );
                }
                DecodedOp::PutByVal { obj, key, val } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let to = ensure_tagged(&mut hir, bb, pc, regs[obj as usize]);
                    let inferred_ta_kind = known_ta_kind[obj as usize].or_else(|| {
                        if let HirOp::GuardTypedArray { kind, .. } = hir.inst(to).op {
                            Some(kind)
                        } else {
                            None
                        }
                    });
                    if cfg.specialize_typed_loops && !cfg.despec_pcs.contains(&pc)
                        && let Some(kind) = inferred_ta_kind
                    {
                        let gta = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::GuardTypedArray { val: to, kind, deopt });
                        let idx = unbox_index(&mut hir, bb, pc, regs[key as usize], deopt);
                        let fv = unbox_f64(&mut hir, bb, pc, regs[val as usize], deopt);
                        hir.emit(bb, pc, ValueType::VOID, HirOp::StoreTypedArrayElem { ta: gta, idx, val: fv, kind, deopt });
                    } else if (cfg!(target_arch = "x86_64") || crate::arch::aarch64::packed_doubles())
                        && cfg.specialize_typed_loops
                        && !cfg.despec_pcs.contains(&pc) && known_packed_arr_kind[obj as usize] == Some(0)
                        && matches!(hir.val_ty(regs[val as usize]).repr, crate::hir::Repr::F64 | crate::hir::Repr::I32)
                        && std::env::var_os("IBEX_JIT_NO_DOUBLE_STORES").is_none()
                    {
                        // @ref LLP 0032.003#2.2 — numeric overwrites preserve the current packed layout.
                        let arr = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::GuardPackedDoubleArr { val: to, deopt });
                        let idx = unbox_index(&mut hir, bb, pc, regs[key as usize], deopt);
                        let fv = unbox_f64(&mut hir, bb, pc, regs[val as usize], deopt);
                        hir.emit(bb, pc, ValueType::VOID, HirOp::StorePackedDoubleElem { arr, idx, val: fv, deopt });
                    } else {
                        let tk = ensure_tagged(&mut hir, bb, pc, regs[key as usize]);
                        let tv = ensure_tagged(&mut hir, bb, pc, regs[val as usize]);
                        hir.emit(bb, pc, ValueType::VOID, HirOp::PutByVal { obj: to, key: tk, val: tv, deopt });
                    }
                }
                DecodedOp::GetByIdx { dst, obj, idx } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let to = ensure_tagged(&mut hir, bb, pc, regs[obj as usize]);
                    let kf = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((idx as f64).to_bits()));
                    let tk = hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(kf));
                    let can_speculate = cfg.specialize_typed_loops && !cfg.despec_pcs.contains(&pc);
                    let op = HirOp::GetByVal { obj: to, key: tk, deopt, can_speculate };
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, op);
                }
                DecodedOp::PutByIdx { obj, val, idx } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let to = ensure_tagged(&mut hir, bb, pc, regs[obj as usize]);
                    let kf = hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::ConstF64((idx as f64).to_bits()));
                    let tk = hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(kf));
                    let tv = ensure_tagged(&mut hir, bb, pc, regs[val as usize]);
                    hir.emit(bb, pc, ValueType::VOID, HirOp::PutByVal { obj: to, key: tk, val: tv, deopt });
                }
                DecodedOp::GetUpval { dst, idx } => {
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::GetUpval(idx));
                    if let Some(&cfid) = snap.upval_closures.get(&idx) {
                        known_closure_fn[dst as usize] = Some(cfid);
                    }
                }
                DecodedOp::GetUpvals { dst, start, count } => {
                    for k in 0..count {
                        let ui = start + k;
                        regs[(dst + k) as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::GetUpval(ui));
                        if let Some(&cfid) = snap.upval_closures.get(&ui) {
                            known_closure_fn[(dst + k) as usize] = Some(cfid);
                        }
                    }
                }
                DecodedOp::NewCell { dst, src } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tv = ensure_tagged(&mut hir, bb, pc, regs[src as usize]);
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::AllocCell { val: tv, deopt });
                }
                DecodedOp::DefineOwn { obj, key, val, flags } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let to = ensure_tagged(&mut hir, bb, pc, regs[obj as usize]);
                    let tk = ensure_tagged(&mut hir, bb, pc, regs[key as usize]);
                    let tv = ensure_tagged(&mut hir, bb, pc, regs[val as usize]);
                    hir.emit(bb, pc, ValueType::VOID, HirOp::DefineOwn { obj: to, key: tk, val: tv, flags, bc_pc: pc, deopt });
                }
                DecodedOp::LoadCell { dst, cell } => {
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[cell as usize]);
                    let hint = known_closure_fn[cell as usize];
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::LoadCell(tc));
                    known_closure_fn[dst as usize] = hint;
                }
                DecodedOp::StoreCell { cell, val } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[cell as usize]);
                    let tv = ensure_tagged(&mut hir, bb, pc, regs[val as usize]);
                    hir.emit(bb, pc, ValueType::VOID, HirOp::StoreCell { cell: tc, val: tv, deopt });
                }
                DecodedOp::NewObjectWithBuffer { dst, tid } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::AllocObjBuf { tid, deopt });
                }
                DecodedOp::PutOwnBySlot { obj, slot, val } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let to = ensure_tagged(&mut hir, bb, pc, regs[obj as usize]);
                    let tv = ensure_tagged(&mut hir, bb, pc, regs[val as usize]);
                    hir.emit(bb, pc, ValueType::VOID, HirOp::StoreObjSlot { obj: to, slot: slot as u16, val: tv, deopt });
                }
                DecodedOp::NewObject { dst, cap } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::AllocObj { cap, deopt });
                }
                DecodedOp::RequireObject { src } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let ts = ensure_tagged(&mut hir, bb, pc, regs[src as usize]);
                    // Keep the existing profitability decisions for destructuring.
                    let key = snap.live_realm && matches!(bb_insts[bi].get(di_idx + 1).map(|d| d.op),
                        Some(DecodedOp::CallBuiltin { bid, argc: 1, .. })
                            if bid == ibex_vm::builtin_ids::BuiltinId::ToPropertyKey as u16);
                    hir.require_object(bb, pc, ts, deopt, key);
                }
                DecodedOp::NewArrayWithBuffer { dst, tid } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::AllocArrBuf { tid, deopt });
                }
                DecodedOp::NewClosure { dst, fn_id: cfid, nuv } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    regs[dst as usize] = hir.emit(
                        bb,
                        pc,
                        ValueType::TAGGED_OBJECT,
                        HirOp::AllocClosure { fn_id: cfid, num_upvals: nuv, deopt },
                    );
                    known_closure_fn[dst as usize] = Some(cfid as u32);
                }
                DecodedOp::NewClosure1 { dst, fn_id: cfid, uv } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let raw_uv = regs[uv as usize];
                    let tv = ensure_tagged(&mut hir, bb, pc, raw_uv);
                    regs[dst as usize] = hir.emit(
                        bb,
                        pc,
                        ValueType::TAGGED_OBJECT,
                        HirOp::AllocClosure1 { fn_id: cfid, uv0: tv, deopt },
                    );
                    known_closure_fn[dst as usize] = Some(cfid as u32);
                    known_closure_uv0[dst as usize] = Some(raw_uv);
                }
                DecodedOp::SetClosureUpval { cl, idx, val } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[cl as usize]);
                    let tv = ensure_tagged(&mut hir, bb, pc, regs[val as usize]);
                    hir.emit(
                        bb,
                        pc,
                        ValueType::VOID,
                        HirOp::SetClosureUpval { closure: tc, idx, val: tv, deopt },
                    );
                }
                DecodedOp::NewArray { dst, cap } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_OBJECT, HirOp::AllocArr { cap, deopt });
                }
                DecodedOp::ArrayPush { arr, val } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let ta = ensure_tagged(&mut hir, bb, pc, regs[arr as usize]);
                    let tv = ensure_tagged(&mut hir, bb, pc, regs[val as usize]);
                    hir.emit(bb, pc, ValueType::VOID, HirOp::ArrayPush { arr: ta, val: tv, deopt });
                }
                DecodedOp::Construct { dst, base, argc } if argc <= 64 => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[base as usize]);
                    let mut cargs = Vec::with_capacity(argc as usize);
                    for k in 0..argc {
                        cargs.push(ensure_tagged(&mut hir, bb, pc, regs[(base + 2 + k) as usize]));
                    }
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::Construct {
                        callee: tc, args: cargs, dst_bc_reg: dst, bc_pc: pc, post_pc, deopt,
                    });
                }
                DecodedOp::Call { dst, base, argc } if argc <= 64 => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[base as usize]);
                    let mut raw_args = Vec::with_capacity(argc as usize);
                    for k in 0..argc {
                        raw_args.push(regs[(base + 2 + k) as usize]);
                    }
                    let hint_fn = (!cfg.despec_pcs.contains(&pc))
                        .then(|| known_closure_fn[base as usize].or_else(|| snap.mono_callees.get(&post_pc).copied()))
                        .flatten();
                    if let Some(cfid) = hint_fn
                        && cfid != fn_id
                        && let Some(inlined) = crate::build_inline::try_inline_pure_leaf(
                            &mut hir, view, snap, bb, pc, tc, cfid, &raw_args, known_closure_uv0[base as usize], deopt,
                        )
                    {
                        regs[dst as usize] = inlined;
                    } else if cfg.specialize_math
                        && let Some(res) = try_lower_known_math_call(
                            &mut hir, bb, pc, tc, known_native_fn[base as usize], &raw_args, deopt,
                        )
                    {
                        regs[dst as usize] = res;
                    } else {
                        let tt = ensure_tagged(&mut hir, bb, pc, regs[(base + 1) as usize]);
                        let cargs: Vec<ValId> = raw_args
                            .into_iter()
                            .map(|v| ensure_tagged(&mut hir, bb, pc, v))
                            .collect();
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::Call {
                            callee: tc, this_val: tt, args: cargs, dst_bc_reg: dst, bc_pc: pc, post_pc, deopt,
                        });
                    }
                }
                DecodedOp::Call3 { dst, callee, a0, a1, a2 } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[callee as usize]);
                    let hint_fn = (!cfg.despec_pcs.contains(&pc))
                        .then(|| known_closure_fn[callee as usize].or_else(|| snap.mono_callees.get(&post_pc).copied()))
                        .flatten();
                    if let Some(cfid) = hint_fn
                        && cfid != fn_id
                        && let Some(inlined) = crate::build_inline::try_inline_pure_leaf(
                            &mut hir, view, snap, bb, pc, tc, cfid,
                            &[regs[a0 as usize], regs[a1 as usize], regs[a2 as usize]], known_closure_uv0[callee as usize], deopt,
                        )
                    {
                        regs[dst as usize] = inlined;
                    } else if cfg.specialize_math
                        && let Some(res) = try_lower_known_math_call(
                            &mut hir, bb, pc, tc, known_native_fn[callee as usize],
                            &[regs[a0 as usize], regs[a1 as usize], regs[a2 as usize]], deopt,
                        )
                    {
                        regs[dst as usize] = res;
                    } else {
                        let undef = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_UNDEFINED));
                        let va0 = ensure_tagged(&mut hir, bb, pc, regs[a0 as usize]);
                        let va1 = ensure_tagged(&mut hir, bb, pc, regs[a1 as usize]);
                        let va2 = ensure_tagged(&mut hir, bb, pc, regs[a2 as usize]);
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::Call {
                            callee: tc, this_val: undef, args: vec![va0, va1, va2], dst_bc_reg: dst, bc_pc: pc, post_pc, deopt,
                        });
                    }
                }
                DecodedOp::Call0 { dst, callee } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[callee as usize]);
                    let hint_fn = (!cfg.despec_pcs.contains(&pc))
                        .then(|| known_closure_fn[callee as usize].or_else(|| snap.mono_callees.get(&post_pc).copied()))
                        .flatten();
                    if let Some(cfid) = hint_fn
                        && cfid != fn_id
                        && let Some(inlined) = crate::build_inline::try_inline_pure_leaf(
                            &mut hir, view, snap, bb, pc, tc, cfid, &[], known_closure_uv0[callee as usize], deopt,
                        )
                    {
                        regs[dst as usize] = inlined;
                    } else {
                        let undef = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_UNDEFINED));
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::Call {
                            callee: tc, this_val: undef, args: Vec::new(), dst_bc_reg: dst, bc_pc: pc, post_pc, deopt,
                        });
                    }
                }
                DecodedOp::Call1 { dst, callee, a0 } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[callee as usize]);
                    let hint_fn = (!cfg.despec_pcs.contains(&pc))
                        .then(|| known_closure_fn[callee as usize].or_else(|| snap.mono_callees.get(&post_pc).copied()))
                        .flatten();
                    if let Some(cfid) = hint_fn
                        && cfid != fn_id
                        && let Some(inlined) = crate::build_inline::try_inline_pure_leaf(
                            &mut hir, view, snap, bb, pc, tc, cfid, &[regs[a0 as usize]], known_closure_uv0[callee as usize], deopt,
                        )
                    {
                        regs[dst as usize] = inlined;
                    } else {
                        let undef = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_UNDEFINED));
                        let va0 = ensure_tagged(&mut hir, bb, pc, regs[a0 as usize]);
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::Call {
                            callee: tc, this_val: undef, args: vec![va0], dst_bc_reg: dst, bc_pc: pc, post_pc, deopt,
                        });
                    }
                }
                DecodedOp::Call2 { dst, callee, a0, a1 } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[callee as usize]);
                    let hint_fn = (!cfg.despec_pcs.contains(&pc))
                        .then(|| known_closure_fn[callee as usize].or_else(|| snap.mono_callees.get(&post_pc).copied()))
                        .flatten();
                    if let Some(cfid) = hint_fn
                        && cfid != fn_id
                        && let Some(inlined) = crate::build_inline::try_inline_pure_leaf(
                            &mut hir, view, snap, bb, pc, tc, cfid,
                            &[regs[a0 as usize], regs[a1 as usize]], known_closure_uv0[callee as usize], deopt,
                        )
                    {
                        regs[dst as usize] = inlined;
                    } else if cfg.specialize_math
                        && let Some(res) = try_lower_known_math_call(
                            &mut hir, bb, pc, tc, known_native_fn[callee as usize],
                            &[regs[a0 as usize], regs[a1 as usize]], deopt,
                        )
                    {
                        regs[dst as usize] = res;
                    } else {
                        let undef = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_UNDEFINED));
                        let va0 = ensure_tagged(&mut hir, bb, pc, regs[a0 as usize]);
                        let va1 = ensure_tagged(&mut hir, bb, pc, regs[a1 as usize]);
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::Call {
                            callee: tc, this_val: undef, args: vec![va0, va1], dst_bc_reg: dst, bc_pc: pc, post_pc, deopt,
                        });
                    }
                }
                DecodedOp::CallThis0 { dst, callee, this_r } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[callee as usize]);
                    let tt = ensure_tagged(&mut hir, bb, pc, regs[this_r as usize]);
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::Call {
                        callee: tc, this_val: tt, args: Vec::new(), dst_bc_reg: dst, bc_pc: pc, post_pc, deopt,
                    });
                }
                DecodedOp::CallThis1 { dst, callee, this_r, a0 } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[callee as usize]);
                    if cfg.specialize_str_char_code
                        && known_native_fn[callee as usize] == Some(crate::abi::BID_STRING_CHAR_CODE_AT)
                        && known_str_method_obj[callee as usize] == Some(this_r)
                    {
                        let call_deopt = known_str_method_deopt[callee as usize].unwrap_or(deopt);
                        let ts = ensure_tagged(&mut hir, bb, pc, regs[this_r as usize]);
                        let gs = hir.emit(bb, pc, ValueType::TAGGED_STRING, HirOp::GuardInlineAsciiStr { val: ts, deopt: call_deopt });
                        let idx = unbox_index(&mut hir, bb, pc, regs[a0 as usize], call_deopt);
                        let slen = hir.emit(bb, pc, ValueType::i32_range(0, i32::MAX), HirOp::InlineStrLen(gs));
                        hir.emit(bb, pc, ValueType::VOID, HirOp::GuardBounds { idx, len: slen, deopt: call_deopt });
                        let cu = hir.emit(bb, pc, ValueType::i32_range(0, 255), HirOp::InlineStrCharCode { str_val: gs, idx });
                        regs[dst as usize] = cu;
                    } else if cfg.specialize_math
                        && let Some(bid) = known_native_fn[callee as usize]
                        && matches!(bid, BID_MATH_ABS | BID_MATH_FLOOR | BID_MATH_SQRT)
                    {
                        hir.emit(bb, pc, ValueType::VOID, HirOp::GuardNativeFn { val: tc, builtin_id: bid, deopt });
                        let fa = unbox_f64(&mut hir, bb, pc, regs[a0 as usize], deopt);
                        let res = match bid {
                            BID_MATH_ABS => hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Abs(fa)),
                            BID_MATH_FLOOR => hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Floor(fa)),
                            _ => hir.emit(bb, pc, ValueType::UNBOXED_F64, HirOp::F64Sqrt(fa)),
                        };
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(res));
                    } else {
                        let tt = ensure_tagged(&mut hir, bb, pc, regs[this_r as usize]);
                        let va0 = ensure_tagged(&mut hir, bb, pc, regs[a0 as usize]);
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::Call {
                            callee: tc, this_val: tt, args: vec![va0], dst_bc_reg: dst, bc_pc: pc, post_pc, deopt,
                        });
                    }
                }
                DecodedOp::CallThis2 { dst, callee, this_r, a0, a1 } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tc = ensure_tagged(&mut hir, bb, pc, regs[callee as usize]);
                    if cfg.specialize_math
                        && let Some(res) = try_lower_known_math_call(
                            &mut hir, bb, pc, tc, known_native_fn[callee as usize],
                            &[regs[a0 as usize], regs[a1 as usize]], deopt,
                        )
                    {
                        regs[dst as usize] = res;
                    } else {
                        let tt = ensure_tagged(&mut hir, bb, pc, regs[this_r as usize]);
                        let va0 = ensure_tagged(&mut hir, bb, pc, regs[a0 as usize]);
                        let va1 = ensure_tagged(&mut hir, bb, pc, regs[a1 as usize]);
                        regs[dst as usize] = hir.emit(bb, pc, ValueType::ANY_TAGGED, HirOp::Call {
                            callee: tc, this_val: tt, args: vec![va0, va1], dst_bc_reg: dst, bc_pc: pc, post_pc, deopt,
                        });
                    }
                }
                DecodedOp::CallProp1 { dst, obj, a0, atom, ic } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    regs[dst as usize] = lower_call_prop1(
                        &mut hir, view, snap, cfg.specialize_str_char_code, cfg.specialize_math,
                        bb, pc, post_pc, dst, regs[obj as usize], regs[a0 as usize], atom, ic, deopt,
                    );
                }
                DecodedOp::CallProp2 { dst, obj, a0, a1, atom, ic } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    regs[dst as usize] = lower_call_prop2(
                        &mut hir, view, snap, cfg.specialize_math, bb, pc, post_pc, dst,
                        regs[obj as usize], regs[a0 as usize], regs[a1 as usize], atom, ic, deopt,
                    );
                }
                DecodedOp::CallProp0 { dst, obj, atom, ic } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let to = ensure_tagged(&mut hir, bb, pc, regs[obj as usize]);
                    regs[dst as usize] = lower_call_prop0(
                        &mut hir, view, snap, bb, pc, post_pc, dst, to, atom, ic, deopt, cfg,
                    );
                }
                DecodedOp::IterOpen { dst, src } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let ts = ensure_tagged(&mut hir, bb, pc, regs[src as usize]);
                    regs[dst as usize] = hir.emit(
                        bb,
                        pc,
                        ValueType::ANY_TAGGED,
                        HirOp::IterOpen { src: ts, deopt },
                    );
                }
                DecodedOp::IterNext { dst, iter, next, target } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let ti = ensure_tagged(&mut hir, bb, pc, regs[iter as usize]);
                    let tn = ensure_tagged(&mut hir, bb, pc, regs[next as usize]);
                    let step = hir.emit(
                        bb,
                        pc,
                        ValueType::ANY_TAGGED,
                        HirOp::IterNext { iter: ti, next: tn, deopt },
                    );
                    let emp = hir.emit(
                        bb,
                        pc,
                        ValueType::ANY_TAGGED,
                        HirOp::ConstTagged(crate::abi::VAL_ETAG_EMPTY),
                    );
                    let is_done = hir.emit(
                        bb,
                        pc,
                        ValueType::UNBOXED_BOOL,
                        HirOp::TaggedStrictEq { a: step, b: emp },
                    );
                    let done_bb = pc_to_bb[&target];
                    let cont_bb = pc_to_bb[&(di.pc + di.len)];
                    let done_args = pack_edge_args(&mut hir, &regs, done_bb);
                    regs[dst as usize] = step;
                    let cont_args = pack_edge_args(&mut hir, &regs, cont_bb);
                    hir.blocks[bi].term = Terminator::Branch {
                        cond: is_done,
                        then_bb: done_bb,
                        then_args: done_args,
                        else_bb: cont_bb,
                        else_args: cont_args,
                        then_backedge: target <= di.pc,
                        else_backedge: false,
                    };
                    terminated = true;
                    break;
                }
                DecodedOp::IterClose { iter, flags } => {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let ti = ensure_tagged(&mut hir, bb, pc, regs[iter as usize]);
                    hir.emit(bb, pc, ValueType::VOID, HirOp::IterClose { iter: ti, flags, deopt });
                }
                DecodedOp::CallBuiltin { dst, bid, base, argc }
                    if bid == crate::abi::C_BID_BIGINT_STEP && argc == 2 =>
                {
                    // `BID_BIGINT_STEP` (`for (i++)` loop step): fast `f64` add when both operands are numbers!
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let fa = unbox_f64(&mut hir, bb, pc, regs[base as usize], deopt);
                    let fb = unbox_f64(&mut hir, bb, pc, regs[(base + 1) as usize], deopt);
                    let add = HirOp::F64Bin { op: NumBinOp::Add, a: fa, b: fb };
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::UNBOXED_F64, add);
                }
                DecodedOp::CallBuiltin { dst, bid, base, argc }
                    if bid == crate::abi::C_BID_IS_FAST_ARRAY && argc == 1 =>
                {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let tv = ensure_tagged(&mut hir, bb, pc, regs[base as usize]);
                    let b = hir.emit(bb, pc, ValueType::UNBOXED_BOOL, HirOp::IsFastArray { val: tv, deopt });
                    regs[dst as usize] = hir.emit(bb, pc, ValueType::TAGGED_BOOL, HirOp::BoxBool(b));
                }
                DecodedOp::CallBuiltin { dst, bid, base, argc }
                    if argc <= 8 && crate::abi::is_frame_independent_jit_builtin(bid) =>
                {
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    let mut bargs = Vec::with_capacity(argc as usize);
                    for k in 0..argc {
                        bargs.push(ensure_tagged(&mut hir, bb, pc, regs[(base + k) as usize]));
                    }
                    regs[dst as usize] = hir.emit(
                        bb,
                        pc,
                        ValueType::ANY_TAGGED,
                        HirOp::CallBuiltinOp { bid, args: bargs, dst_bc_reg: dst, bc_pc: pc, deopt },
                    );
                }
                _ => {
                    // Clean cold deopt fallback for unsupported opcodes (preserves 100% semantics!).
                    let deopt = mk_deopt(&mut hir, &regs, pc);
                    hir.has_cold_deopt = true;
                    hir.declined_ops.push(di.opcode);
                    hir.blocks[bi].term = Terminator::Deopt { deopt };
                    terminated = true;
                    break;
                }
            }
        }

        if !terminated {
            let fallthrough_pc = bb_insts[bi].last().map_or(leader_vec[bi], |d| d.pc + d.len);
            if let Some(&tbb) = pc_to_bb.get(&fallthrough_pc) {
                let pc = fallthrough_pc as u32;
                let args: Vec<ValId> = bb_param_regs[tbb.0 as usize]
                    .iter()
                    .map(|&r| ensure_tagged(&mut hir, bb, pc, regs[r as usize]))
                    .collect();
                hir.blocks[bi].term = Terminator::Jump {
                    target: tbb,
                    args,
                    is_backedge: false,
                };
            } else {
                let u = hir.emit(bb, fallthrough_pc as u32, ValueType::ANY_TAGGED, HirOp::ConstTagged(VAL_ETAG_UNDEFINED));
                hir.blocks[bi].term = Terminator::Return(u);
            }
        }
    }

    // Store per-block parameter bytecode register mapping so backedge fuel pauses spill to exact `fp->regs[r]`.
    hir.block_param_bc_regs = bb_param_regs;

    hir.recompute_preds();
    Ok(hir)
}
