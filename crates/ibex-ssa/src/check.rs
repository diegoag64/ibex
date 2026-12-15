//! Post-HIR & Post-RA symbolic verifier (`check.rs`, `LLP 0029` §5).
//!
//! Runs on **every** compiled function in debug/CI/fuzz builds (and optionally in release via
//! `CompileConfig::verify_always`) to verify:
//! 1. **HIR SSA well-formedness:** every used `ValId` is defined in a dominating block or earlier
//!    in the same block, block-parameter arities & representations match on every CFG edge, and
//!    every `DeoptState` covers valid `bc_reg < num_bc_regs`.
//! 2. **Moving-GC root safety (LIR):** zero unrooted `Repr::Tagged` values with `may_be_gc_ptr()`
//!    or `Repr::RawPtr` derived pointers remain live across any GC-capable instruction without a
//!    backing slot in `jit_root_stack` (never colliding with `fp->regs[bc_num_regs..]`).
//! 3. **Deopt coverage:** every `DeoptState` attached to a guard/fuel/cold exit maps all live
//!    bytecode registers to valid allocated LIR locations.
//! 4. **Post-emit bounds sanity:** emitted `hot` and `farcode` sections contain no unresolved
//!    relocation targets and stay within buffer bounds.
//!
//! @ref LLP 0029#5-verification-along-the-way-honest-tcb--continuous-formalsymbolic-checks — symbolic post-RA verifier

use crate::hir::{BlockId, Effect, HirFunction, HirOp, Repr, Terminator, ValId};
use crate::lir::{LirFunction, Loc};
use crate::prove::compute_dom_tree;
use crate::rules::inst_deopt_id;
use std::collections::HashSet;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifyError {
    pub msg: String,
}

impl core::fmt::Display for VerifyError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ibex-ssa verify error: {}", self.msg)
    }
}

/// Verify SSA dominance, block-parameter edge representation parity, and deopt invariants on HIR.
pub fn check_hir(hir: &HirFunction) -> Result<(), VerifyError> {
    if hir.blocks.is_empty() {
        return Err(VerifyError {
            msg: "empty HIR function (no entry block)".into(),
        });
    }
    let (idom, _) = compute_dom_tree(hir);
    let nvals = hir.val_to_inst.len();
    // Map each ValId -> (defining BlockId, position within block; 0 for block param, 1+idx for inst).
    let mut def_loc: Vec<Option<(usize, usize)>> = vec![None; nvals];
    for (bi, b) in hir.blocks.iter().enumerate() {
        if b.params.len() != b.param_types.len() {
            return Err(VerifyError {
                msg: format!("bb{bi}: param/type len mismatch"),
            });
        }
        for &p in &b.params {
            def_loc[p.0 as usize] = Some((bi, 0));
        }
        for (pos, &iid) in b.insts.iter().enumerate() {
            let inst = &hir.insts[iid.0 as usize];
            if inst.dead {
                return Err(VerifyError {
                    msg: format!("bb{bi}: dead inst {:?} still in block list", iid),
                });
            }
            def_loc[inst.val.0 as usize] = Some((bi, pos + 1));
        }
    }

    let is_dom = |def_b: usize, use_b: usize| -> bool {
        let mut cur = use_b;
        loop {
            if cur == def_b {
                return true;
            }
            match idom[cur] {
                Some(p) if p != cur => cur = p,
                _ => return false,
            }
        }
    };

    let check_use = |use_b: usize, use_pos: usize, v: ValId, ctx: &str| -> Result<(), VerifyError> {
        let Some((db, dp)) = def_loc.get(v.0 as usize).copied().flatten() else {
            return Err(VerifyError {
                msg: format!("bb{use_b} ({ctx}): use of undefined ValId({})", v.0),
            });
        };
        if db == use_b {
            if dp >= use_pos {
                return Err(VerifyError {
                    msg: format!("bb{use_b} ({ctx}): ValId({}) used before definition", v.0),
                });
            }
        } else if !is_dom(db, use_b) {
            return Err(VerifyError {
                msg: format!(
                    "bb{use_b} ({ctx}): ValId({}) defined in non-dominating bb{db}",
                    v.0
                ),
            });
        }
        Ok(())
    };

    let check_edge = |src_b: usize, dst: BlockId, args: &[ValId]| -> Result<(), VerifyError> {
        let tb = hir.blocks.get(dst.0 as usize).ok_or_else(|| VerifyError {
            msg: format!("bb{src_b}: jump to out-of-range block {:?}", dst),
        })?;
        if args.len() != tb.params.len() {
            return Err(VerifyError {
                msg: format!(
                    "bb{src_b} -> bb{}: arg count {} != param count {}",
                    dst.0,
                    args.len(),
                    tb.params.len()
                ),
            });
        }
        for (pi, &a) in args.iter().enumerate() {
            check_use(src_b, usize::MAX, a, "edge_arg")?;
            let aty = hir.val_ty(a).repr;
            let pty = tb.param_types[pi].repr;
            if aty != pty {
                return Err(VerifyError {
                    msg: format!(
                        "bb{src_b} -> bb{} param#{pi}: repr mismatch ({aty:?} vs {pty:?})",
                        dst.0
                    ),
                });
            }
        }
        Ok(())
    };

    for (bi, b) in hir.blocks.iter().enumerate() {
        if idom[bi].is_none() {
            continue; // unreachable block
        }
        for (pos, &iid) in b.insts.iter().enumerate() {
            let inst = &hir.insts[iid.0 as usize];
            let mut err: Option<VerifyError> = None;
            inst.op.for_each_use(|u| {
                if err.is_none()
                    && let Err(e) = check_use(bi, pos + 1, u, "inst_operand")
                {
                    err = Some(e);
                }
            });
            if let Some(e) = err {
                return Err(e);
            }
            if let Some(did) = inst_deopt_id(&inst.op) {
                let d = hir.deopts.get(did as usize).ok_or_else(|| VerifyError {
                    msg: format!("bb{bi}: invalid deopt id {did}"),
                })?;
                for &(r, v) in &d.reg_map {
                    if (r as u16) >= hir.num_bc_regs {
                        return Err(VerifyError {
                            msg: format!("bb{bi}: deopt bc_reg {r} >= num_bc_regs"),
                        });
                    }
                    check_use(bi, pos + 1, v, "deopt_reg")?;
                }
            }
        }
        match &b.term {
            Terminator::Return(v) => {
                check_use(bi, usize::MAX, *v, "return")?;
                // Backends lazily box `F64`/`I32`/`Bool` via `materialize_val_to_scr0` on return!
                if matches!(hir.val_ty(*v).repr, Repr::Void | Repr::RawPtr) {
                    return Err(VerifyError {
                        msg: format!("bb{bi}: Return value must not be Void/RawPtr"),
                    });
                }
            }
            Terminator::Jump { target, args, .. } => check_edge(bi, *target, args)?,
            Terminator::Branch {
                cond,
                then_bb,
                then_args,
                else_bb,
                else_args,
                ..
            } => {
                check_use(bi, usize::MAX, *cond, "branch_cond")?;
                if !matches!(hir.val_ty(*cond).repr, Repr::Bool | Repr::I32) {
                    return Err(VerifyError {
                        msg: format!("bb{bi}: Branch cond must be Bool/I32"),
                    });
                }
                check_edge(bi, *then_bb, then_args)?;
                check_edge(bi, *else_bb, else_args)?;
            }
            Terminator::Deopt { deopt } => {
                let d = hir.deopts.get(*deopt as usize).ok_or_else(|| VerifyError {
                    msg: format!("bb{bi}: invalid term deopt id {deopt}"),
                })?;
                for &(_, v) in &d.reg_map {
                    check_use(bi, usize::MAX, v, "term_deopt")?;
                }
            }
        }
    }
    Ok(())
}

/// Post-register-allocation symbolic verifier (`regalloc2::checker` pattern, `LLP 0029` §5).
///
/// Proves on every compiled function:
/// 1. Every `ValId` assigned to `Loc::RootSlot(s)` satisfies `s < lir.num_root_slots`.
/// 2. Every `ValId` live across any GC-capable instruction (`Effect::MAY_GC`) that has
///    `ty.may_be_gc_ptr()` is rooted in `Loc::RootSlot(_)` (i.e. inside VM-owned `jit_root_stack`),
///    and NO `Repr::RawPtr` derived pointer is ever live across a GC-capable instruction.
/// 3. Every `ValId` assigned to an FP/GP register has a matching `Repr` (`F64` <-> `FpReg`/`FpStack`,
///    `Tagged`/`I32`/`Bool` <-> `GpReg`/`RootSlot`/`IntStack`).
/// 4. Every `DeoptState` references only allocated values.
pub fn check_lir(hir: &HirFunction, lir: &LirFunction) -> Result<(), VerifyError> {
    if lir.val_loc.len() != hir.val_to_inst.len() {
        return Err(VerifyError {
            msg: "LIR val_loc length mismatch vs HIR".into(),
        });
    }
    for (vi, &loc) in lir.val_loc.iter().enumerate() {
        let inst = hir.inst(ValId(vi as u32));
        if inst.dead || inst.ty.repr == Repr::Void {
            continue;
        }
        match loc {
            Loc::None => {}
            Loc::RootSlot(s) => {
                if s >= lir.num_root_slots {
                    return Err(VerifyError {
                        msg: format!("ValId({vi}) RootSlot({s}) >= num_root_slots({})", lir.num_root_slots),
                    });
                }
                if inst.ty.repr != Repr::Tagged {
                    return Err(VerifyError {
                        msg: format!("non-Tagged ValId({vi}) ({:?}) placed in GC RootSlot({s})", inst.ty.repr),
                    });
                }
            }
            Loc::GpReg(_) | Loc::IntStack(_) => {
                if matches!(inst.ty.repr, Repr::F64 | Repr::Void) {
                    return Err(VerifyError {
                        msg: format!("F64/Void ValId({vi}) placed in integer location {loc:?}"),
                    });
                }
            }
            Loc::FpReg(_) | Loc::FpStack(_) => {
                if inst.ty.repr != Repr::F64 {
                    return Err(VerifyError {
                        msg: format!("non-F64 ValId({vi}) ({:?}) placed in FP location {loc:?}", inst.ty.repr),
                    });
                }
            }
            Loc::RematUpval(u) => {
                if !matches!(inst.op, HirOp::GetUpval(idx) if idx == u) {
                    return Err(VerifyError {
                        msg: format!("ValId({vi}) RematUpval({u}) assigned to non-GetUpval {:?}", inst.op),
                    });
                }
            }
        }
    }

    // Verify GC-safepoint rooting invariant: any value live *across* a MAY_GC instruction
    // (defined before it and used after it in the same block, or live-out of the block)
    // MUST NOT be an unrooted GC pointer or a derived `RawPtr`.
    for (bi, b) in hir.blocks.iter().enumerate() {
        let mut live_after: HashSet<ValId> = lir.block_live_out[bi].iter().copied().collect();
        match &b.term {
            Terminator::Return(v) => {
                live_after.insert(*v);
            }
            Terminator::Jump { args, .. } => {
                for &a in args {
                    live_after.insert(a);
                }
            }
            Terminator::Branch {
                cond,
                then_args,
                else_args,
                ..
            } => {
                live_after.insert(*cond);
                for &a in then_args.iter().chain(else_args.iter()) {
                    live_after.insert(a);
                }
            }
            Terminator::Deopt { deopt } => {
                for &(_, v) in &hir.deopts[*deopt as usize].reg_map {
                    live_after.insert(v);
                }
            }
        }

        for &iid in b.insts.iter().rev() {
            let inst = &hir.insts[iid.0 as usize];
            if inst.dead {
                continue;
            }
            live_after.remove(&inst.val);
            if inst.op.effect().has(Effect::MAY_GC) {
                // @ref LLP 0032.001#2.2 — registers read on a post-call
                // exit are also live at the safepoint, even for a tail call.
                if let Some(did) = inst_deopt_id(&inst.op) {
                    for &(reg, v) in &hir.deopts[did as usize].reg_map {
                        if crate::lir::restores_after_call(hir, &inst.op, reg) {
                            live_after.insert(v);
                        }
                    }
                }
                for &lv in &live_after {
                    let lty = hir.val_ty(lv);
                    if lty.repr == Repr::RawPtr {
                        return Err(VerifyError {
                            msg: format!(
                                "bb{bi}: derived RawPtr ValId({}) live across GC safepoint {:?}",
                                lv.0, inst.op
                            ),
                        });
                    }
                    if lty.may_be_gc_ptr() {
                        match lir.val_loc[lv.0 as usize] {
                            Loc::RootSlot(_) | Loc::RematUpval(_) => {}
                            other => {
                                return Err(VerifyError {
                                    msg: format!(
                                        "bb{bi}: GC-traced ValId({}) in unrooted {other:?} across safepoint {:?}",
                                        lv.0, inst.op
                                    ),
                                });
                            }
                        }
                    }
                }
            }
            inst.op.for_each_use(|u| {
                live_after.insert(u);
            });
            if let Some(did) = inst_deopt_id(&inst.op) {
                for &(_, v) in &hir.deopts[did as usize].reg_map {
                    live_after.insert(v);
                }
            }
        }
    }

    // Verify all deopt values have concrete locations.
    for (di, d) in hir.deopts.iter().enumerate() {
        for &(_, v) in &d.reg_map {
            let inst = hir.inst(v);
            if !inst.dead
                && inst.ty.repr != Repr::Void
                && !matches!(inst.op, HirOp::VirtualObj { .. })
                && lir.val_loc[v.0 as usize] == Loc::None
            {
                return Err(VerifyError {
                    msg: format!("deopt#{di}: ValId({}) has Loc::None", v.0),
                });
            }
        }
    }

    Ok(())
}
