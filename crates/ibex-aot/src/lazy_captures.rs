//! Decode captured values where they are read instead of copying all of them at function entry.
//!
//! Capture slots do not change after the closure is created. A register that only ever holds one
//! capture can therefore be read from `fp->closure` at each use, without spills or reloads.

use crate::analyze::{DecodedOp, FuncAnalysis, Inst, op_use_def};
use std::collections::BTreeMap;
use std::fmt::Write;

/// Registers left out of the entry copy, with their capture index.
pub(crate) type LazyCaptures = BTreeMap<u8, u8>;

/// Pick registers defined once, by a capture load in the entry block, and read outside loops.
/// Also returns the analysis without them in its live sets.
pub(crate) fn plan(fa: &FuncAnalysis) -> Option<(FuncAnalysis, LazyCaptures)> {
    use DecodedOp::{Call, CallBuiltin, Construct, GetUpval, GetUpvals, IterNext};
    if fa.meta.flags & (ibex_bc::FUNC_FLAG_ASYNC | ibex_bc::FUNC_FLAG_GENERATOR) != 0 {
        return None;
    }
    let mut lazy = LazyCaptures::new();
    for (i, inst) in fa.insts.iter().enumerate() {
        if i > 0 && fa.label_pcs.contains(&inst.pc) {
            break;
        }
        match inst.op {
            GetUpval { dst, idx } => {
                lazy.insert(dst, idx);
            }
            GetUpvals { dst, start, count } => {
                lazy.extend((0..count).map(|j| (dst + j, start + j)));
            }
            _ => {}
        }
        if inst.op.jump_target().is_some() {
            break;
        }
    }
    let mut defs = [0u32; 256];
    for (i, inst) in fa.insts.iter().enumerate() {
        let (_, def) = op_use_def(inst.op, fa.meta.num_regs);
        def.iter().for_each(|r| defs[r as usize] += 1);
        if let IterNext { dst, .. } = inst.op {
            defs[dst as usize] += 1;
        }
        // Loop emitters read their inputs ahead of the loop, and helpers read a call window
        // straight from the frame.
        let first = if matches!(inst.op, Call { .. } | CallBuiltin { .. } | Construct { .. }) {
            Some(i)
        } else {
            inst.op.jump_target().and_then(|pc| fa.pc_to_idx.get(&pc).copied())
        };
        for inst in &fa.insts[first.unwrap_or(i + 1).min(i + 1)..=i] {
            let uses = op_use_def(inst.op, fa.meta.num_regs).0;
            lazy.retain(|&r, _| !uses.contains(r));
        }
    }
    fa.handlers.iter().for_each(|h| defs[h.exc_reg as usize] += 1);
    lazy.retain(|&r, _| defs[r as usize] == 1 && !fa.live_in[0].contains(r));
    if lazy.is_empty() {
        return None;
    }
    let mut fa = fa.clone();
    for set in fa.live_in.iter_mut().chain(&mut fa.live_after) {
        lazy.keys().for_each(|&r| set.remove(r));
    }
    // Slow helpers such as `ibex_aot_store_slot_slow` find an operand by its frame register.
    for (inst, live) in fa.insts.iter().zip(&mut fa.live_in) {
        live.union_with(op_use_def(inst.op, fa.meta.num_regs).0);
    }
    Some((fa, lazy))
}

/// Decode the captures that `insts` read.
pub(crate) fn decode(lazy: &LazyCaptures, insts: &[Inst], num_regs: u16) -> String {
    let mut out = String::new();
    let mut done = LazyCaptures::new();
    for inst in insts {
        let cell = match inst.op {
            DecodedOp::LoadCell { cell, .. } | DecodedOp::StoreCell { cell, .. } => Some(cell),
            _ => None,
        };
        for r in op_use_def(inst.op, num_regs).0.iter() {
            if let Some(&idx) = lazy.get(&r)
                && done.insert(r, idx).is_none()
            {
                load(&mut out, &format!("r{r}"), idx, cell == Some(r));
            }
        }
    }
    out
}

/// Store every skipped capture in the frame before the interpreter takes it over.
pub(crate) fn store_all(out: &mut String, lazy: &LazyCaptures) {
    for (r, &idx) in lazy {
        load(out, &format!("fp->regs[{r}]"), idx, false);
    }
}

/// Copy captures `start..start + count` to registers from `dst` on, except the lazy ones.
pub(crate) fn load_others(out: &mut String, lazy: &LazyCaptures, dst: u8, start: u8, count: u8) {
    for j in (0..count).filter(|j| !lazy.contains_key(&(dst + j))) {
        load(out, &format!("r{}", dst + j), start + j, false);
    }
}

/// The verifier guarantees that the register operand of a cell access holds a cell. Most other captures
/// are functions and objects. Decoding the rest in place made React 15% slower to compile.
pub(crate) fn load(out: &mut String, dst: &str, idx: u8, cell: bool) {
    let value = if cell { "PTAG_CELL | (uint64_t)(_sv & ~STAG_MASK)" } else { "(_sv & STAG_MASK) == STAG_OBJECT ? PTAG_OBJECT | (uint64_t)_sv : ibex_aot_ool_unpack_sv(cage, _sv)" };
    let _ = writeln!(out, "    {{ uint32_t _sv; memcpy(&_sv, cage + (uint32_t)fp->closure + 24 + (size_t){idx}u * 4u, 4); {dst} = {value}; }}");
}
