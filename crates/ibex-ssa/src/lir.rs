//! Low-Level IR (LIR) & linear/forward register allocator with dedicated `jit_root_stack`
//! GC rooting (`LLP 0029` §3.1/§4).
//!
//! Key invariant (verified on every function by `check.rs`):
//! - Any `Repr::Tagged` value with `may_be_gc_ptr()` that is live across a GC-capable instruction
//!   (or across a basic block boundary when the function contains any GC-capable instruction) is
//!   allocated a dedicated `Loc::RootSlot(s)` inside VM-owned `jit_root_stack` (never in OS stack
//!   spills and never extending `fp->regs[bc_num_regs..]`).
//! - Pure unboxed `Repr::F64` values live in FP hardware registers (`FpReg(0..N)`) or OS FP stack
//!   slots (`FpStack(k)`).
//! - Pure unboxed `Repr::I32` / `Repr::Bool` values live in GP hardware registers (`GpReg(0..M)`)
//!   or OS integer stack slots (`IntStack(k)`).
//! - Parallel-copy edge resolution (`resolve_parcopy`) handles cyclic block-parameter swaps cleanly
//!   using a single reserved scratch register (`SCRATCH_GP` / `SCRATCH_FP`).

use crate::hir::{Effect, HirFunction, HirOp, Repr, Terminator, ValId};
use crate::rules::inst_deopt_id;

/// Physical storage location assigned to an SSA `ValId`.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Loc {
    None,
    /// Callee-saved / allocatable GP register index (`0..NUM_ALLOC_GP`).
    GpReg(u8),
    /// Allocatable FP/SIMD register index (`0..NUM_ALLOC_FP`).
    FpReg(u8),
    /// GC-traced slot index inside VM-owned `jit_root_stack[prev_sp + slot]`.
    RootSlot(u16),
    /// Native OS stack 8-byte unboxed integer/non-GC spill slot (`[rbp - off]` / `[sp + off]`).
    IntStack(u16),
    /// Native OS stack 8-byte unboxed `f64` spill slot.
    FpStack(u16),
    /// Rematerialized on demand from immutable GC-traced `fp->closure->upvals[idx]` (`HirOp::GetUpval(idx)`).
    /// Eliminates `RootSlot` allocation, prologue zeroing, and prologue eager loads for closures with
    /// many captured upvalues (e.g. PostCSS `nextToken` 42 `RootSlot`s -> ~3 `RootSlot`s!).
    RematUpval(u8),
}

/// Number of general-purpose allocatable registers (`5`) and FP registers (up to `14` on x86_64, `6` on aarch64).
pub const NUM_ALLOC_GP: u8 = 5;
pub const NUM_ALLOC_FP_X64: u8 = 14;
pub const NUM_ALLOC_FP_ARM64: u8 = 6;
pub const NUM_ALLOC_FP: u8 = NUM_ALLOC_FP_X64;

/// Complete register-allocated LIR metadata accompanying an `HirFunction`.
#[derive(Clone, Debug)]
pub struct LirFunction {
    #[cfg(all(feature = "jit", target_arch = "aarch64", unix))]
    pub(crate) instance_row: Option<u8>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) transfers: Vec<crate::arch::aarch64::forward::transfer::Transfer>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) relay: Option<Box<crate::arch::aarch64::forward::Relay>>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) pairs: Vec<crate::arch::aarch64::call::composition::linked::Pair>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) compositions: Vec<crate::arch::aarch64::call::composition::Plan>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) mismatch: Option<Box<crate::arch::aarch64::call::mismatch::Mismatch>>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) indexed_updates: Vec<crate::arch::aarch64::forward::indexed::Call>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) selection: Option<Box<crate::arch::aarch64::forward::Selection>>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) links: Vec<crate::arch::aarch64::forward::Append>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) method_cache: Option<crate::arch::aarch64::forward::roots::Method>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) choice_call: Option<crate::arch::aarch64::call::composition::choice::Site>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) readers: Vec<crate::arch::aarch64::call::readers::Read>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) bit_update: Option<crate::arch::aarch64::fields::BitUpdate>,
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    pub(crate) delegate: Option<Box<crate::arch::aarch64::forward::Forward>>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) direct_step: Option<Box<crate::arch::x86_64_baseline::access::pairs::direct::Plan>>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) forward: Option<crate::arch::x86_64_method::Forward>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) selected_stores: Option<Box<crate::arch::x86_64_baseline::access::loop_methods::stores::Plan>>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) choice: Option<crate::arch::x86_64_baseline::access::Choice>,
    // @ref LLP 0032.002#2.2 — no callee or executable pointers in these plans.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) methods: Vec<crate::arch::x86_64_method::Method>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) cached_method_values: std::collections::BTreeMap<ValId, usize>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) traversal: Vec<crate::arch::x86_64_method::traversal::Path>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) lookup_reject: Option<crate::arch::x86_64_dv::paired::reject::Reject>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) predicate: Option<Box<crate::arch::x86_64_dv::paired::Predicate>>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) counter_fill: Option<Box<crate::arch::x86_64_fill::counter::Counter>>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) leaf_copy: Option<Box<crate::arch::x86_64_dv::paired::leaf::Plan>>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) mapper: Option<Box<crate::arch::x86_64_dv::paired::mapper::Plan>>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) rest_copy: Option<Box<crate::arch::x86_64_baseline::access::RestCopy>>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) instances: Vec<crate::arch::x86_64_baseline::access::pairs::InstanceSite>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) pairs: Vec<crate::arch::x86_64_baseline::access::pairs::Site>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) record_chains: Vec<crate::arch::x86_64_baseline::access::pairs::chains::Chain>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) field_choices: Option<Box<crate::arch::x86_64_method::choices::Plan>>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) short_leaves: Vec<crate::arch::x86_64_method::short_leaf::Plan>,
    // @ref LLP 0032.003#2.1 — optional checked write before a polymorphic method call.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) indexed_select: Option<Box<crate::arch::x86_64_update::conditional::branch::Plan>>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) conditional: Option<Box<crate::arch::x86_64_update::conditional::Plan>>,
    #[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
    pub(crate) repeated: Option<Box<crate::arch::copy_walk::Repeat>>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) update: Option<crate::arch::x86_64_update::Update>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) loop_methods: Vec<crate::arch::x86_64_baseline::access::loop_methods::Site>,
    pub val_loc: Vec<Loc>,
    pub num_root_slots: u16,
    pub num_int_stack: u16,
    pub num_fp_stack: u16,
    /// Bitmask of `FpReg(0..14)` actually allocated in this function.
    pub used_fp_mask: u16,
    /// Bitmask of caller-saved `GpReg(1..5)` (`r8, r9, r10, rcx`) live across ANY `MAY_GC` / call op (`LLP 0032.002` §2.2.1).
    pub call_live_gp_mask: u8,
    /// Bitmask of `FpReg(0..14)` live across ANY `MAY_GC` / call op (`LLP 0032.002` §2.2.1).
    pub call_live_fp_mask: u16,
    /// @ref LLP 0032.002#2.2 — caller saves for dedicated calls, indexed by result.
    site_masks: Vec<(u8, u16)>,
    pub block_live_in: Vec<Vec<ValId>>,
    pub block_live_out: Vec<Vec<ValId>>,
    /// True if any instruction in the function may trigger GC.
    pub has_gc_safepoint: bool,
    /// Enable Go-style `-d=clobberdead`: poison `jit_root_stack` slots before calls/returns.
    pub clobber_dead: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) memory_tags: bool,
    pub(crate) defer_ta_cache: bool,
    pub(crate) fractional_remainder: bool,
    pub(crate) box_numeric_fields: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) record_additions: Vec<crate::arch::x86_64_baseline::access::pairs::additions::Group>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(crate) returned_smi_add: Option<Box<crate::arch::x86_64_returned::Plan>>,
}

impl LirFunction {
    pub(crate) fn caller_mask(&self, result: ValId) -> (u8, u16) {
        self.site_masks.get(result.0 as usize).copied()
            .unwrap_or((self.call_live_gp_mask, self.call_live_fp_mask))
    }

    /// Returns true if any SSA value in this function is allocated to an FP hardware register.
    pub fn uses_fp_regs(&self) -> bool {
        self.used_fp_mask != 0
    }
}

// @ref LLP 0032.001#2.2 — a suspended child can have collected before
// the VM reconstructs its caller. The child supplies the destination.
// A handler can need its old value, and a constructor can retry locally.
pub(crate) fn restores_after_call(hir: &HirFunction, op: &HirOp, reg: u8) -> bool {
    match *op {
        HirOp::Call { dst_bc_reg, .. } | HirOp::CallProp { dst_bc_reg, .. } => {
            reg != dst_bc_reg || hir.has_exc_handlers
        }
        HirOp::Construct { .. } => true,
        _ => false,
    }
}

/// Register masks for a runtime call. GpReg(0) is callee-saved.
pub(crate) fn caller_save_masks(locs: impl Iterator<Item = Loc>) -> (u8, u16) {
    let (mut gp, mut fp) = (0, 0);
    for loc in locs {
        match loc {
            Loc::GpReg(r) if r >= 1 => gp |= 1u8 << r,
            Loc::FpReg(r) => fp |= 1u16 << r,
            _ => {}
        }
    }
    (gp, fp)
}

/// Compute exact backward liveness (`live_in` / `live_out`) and allocate `Loc` for every live `ValId`.
pub fn allocate_registers(hir: &HirFunction, clobber_dead: bool) -> LirFunction {
    allocate_registers_for_target(hir, clobber_dead, NUM_ALLOC_FP_X64)
}

pub fn allocate_registers_for_target(
    hir: &HirFunction,
    clobber_dead: bool,
    max_fp_regs: u8,
) -> LirFunction {
    let nblocks = hir.blocks.len();
    let nvals = hir.val_to_inst.len();

    // 1. Fast flat-bitset backward dataflow liveness over SSA blocks (`LLP 0032.001` §2.1):
    //    Zero per-block/per-edge `HashSet` allocations; cuts liveness time 20-50× on large functions!
    let words = nvals.div_ceil(64).max(1);
    let mut live_in = vec![0u64; nblocks * words];
    let mut live_out = vec![0u64; nblocks * words];
    let mut bb_use = vec![0u64; nblocks * words];
    let mut bb_def = vec![0u64; nblocks * words];
    let mut bb_param_mask = vec![0u64; nblocks * words];
    let mut has_gc_safepoint = false;
    for inst in &hir.insts {
        if !inst.dead && inst.op.effect().has(Effect::MAY_GC) {
            has_gc_safepoint = true;
            break;
        }
    }

    #[inline(always)]
    fn bs_set(buf: &mut [u64], base: usize, v: ValId) {
        let idx = v.0 as usize;
        buf[base + (idx >> 6)] |= 1u64 << (idx & 63);
    }
    #[inline(always)]
    fn bs_get(buf: &[u64], base: usize, v: ValId) -> bool {
        let idx = v.0 as usize;
        (buf[base + (idx >> 6)] & (1u64 << (idx & 63))) != 0
    }
    #[inline(always)]
    fn bs_clear(buf: &mut [u64], base: usize, v: ValId) {
        let idx = v.0 as usize;
        buf[base + (idx >> 6)] &= !(1u64 << (idx & 63));
    }

    for (bi, b) in hir.blocks.iter().enumerate() {
        let base = bi * words;
        for &p in &b.params {
            bs_set(&mut bb_def, base, p);
            bs_set(&mut bb_param_mask, base, p);
        }
        for &iid in &b.insts {
            let inst = &hir.insts[iid.0 as usize];
            if inst.dead {
                continue;
            }
            inst.op.for_each_use(|u| {
                if !bs_get(&bb_def, base, u) {
                    bs_set(&mut bb_use, base, u);
                }
            });
            if let Some(did) = inst_deopt_id(&inst.op) {
                for &(_, v) in &hir.deopts[did as usize].reg_map {
                    if !bs_get(&bb_def, base, v) {
                        bs_set(&mut bb_use, base, v);
                    }
                }
            }
            bs_set(&mut bb_def, base, inst.val);
        }
        let mut add_term_use = |v: ValId| {
            if !bs_get(&bb_def, base, v) {
                bs_set(&mut bb_use, base, v);
            }
        };
        match &b.term {
            Terminator::Return(v) => add_term_use(*v),
            Terminator::Jump { args, .. } => {
                for &a in args {
                    add_term_use(a);
                }
            }
            Terminator::Branch {
                cond,
                then_args,
                else_args,
                ..
            } => {
                add_term_use(*cond);
                for &a in then_args.iter().chain(else_args.iter()) {
                    add_term_use(a);
                }
            }
            Terminator::Deopt { deopt } => {
                for &(_, v) in &hir.deopts[*deopt as usize].reg_map {
                    add_term_use(v);
                }
            }
        }
    }

    let mut changed = true;
    while changed {
        changed = false;
        for bi in (0..nblocks).rev() {
            let base = bi * words;
            let (s0, s1) = match &hir.blocks[bi].term {
                Terminator::Jump { target, .. } => (Some(target.0 as usize), None),
                Terminator::Branch { then_bb, else_bb, .. } => {
                    (Some(then_bb.0 as usize), Some(else_bb.0 as usize))
                }
                Terminator::Return(_) | Terminator::Deopt { .. } => (None, None),
            };
            for w in 0..words {
                let mut out_w = 0u64;
                if let Some(s) = s0 {
                    out_w |= live_in[s * words + w] & !bb_param_mask[s * words + w];
                }
                if let Some(s) = s1 {
                    out_w |= live_in[s * words + w] & !bb_param_mask[s * words + w];
                }
                let in_w = bb_use[base + w] | (out_w & !bb_def[base + w]);
                if out_w != live_out[base + w] || in_w != live_in[base + w] {
                    live_out[base + w] = out_w;
                    live_in[base + w] = in_w;
                    changed = true;
                }
            }
        }
    }

    // 2. Identify every `ValId` that is live *across* any `Effect::MAY_GC` safepoint (for RootSlots)
    //    AND every `ValId` live across ANY C helper call (incl. `FuelCheck`, `F64Floor`, `F64Bin(Mod)`,
    //    `TaggedStrictEq`, `ToTruthy`, `TaggedTypeOf`, `TaggedToNum`, backedge `SlowBudget`, etc.!).
    let mut crosses_gc = vec![false; nvals];
    let append_values = |v: &mut Vec<ValId>, slice: &[u64]| {
        for (w, &bits) in slice.iter().enumerate() {
            let mut m = bits;
            while m != 0 {
                let tz = m.trailing_zeros() as usize;
                let vi = (w << 6) + tz;
                if vi < nvals {
                    v.push(ValId(vi as u32));
                }
                m &= m - 1;
            }
        }
    };
    let mut sites = Vec::new();
    let mut site_values = Vec::new();
    let site_masks_enabled = has_gc_safepoint
        && max_fp_regs == NUM_ALLOC_FP_X64
        && std::env::var_os("IBEX_JIT_NO_SITE_MASKS").is_none();
    let mut crosses_helper = vec![false; nvals];
    let mut live_cur = vec![0u64; words];
    for (bi, b) in hir.blocks.iter().enumerate() {
        let base = bi * words;
        live_cur.copy_from_slice(&live_out[base..base + words]);
        let has_backedge = matches!(
            b.term,
            Terminator::Jump { is_backedge: true, .. }
                | Terminator::Branch { then_backedge: true, .. }
                | Terminator::Branch { else_backedge: true, .. }
        );
        if has_backedge {
            for (w, &bits) in live_cur.iter().enumerate() {
                let mut m = bits;
                while m != 0 {
                    let tz = m.trailing_zeros() as usize;
                    let vi = (w << 6) + tz;
                    if vi < nvals {
                        crosses_helper[vi] = true;
                    }
                    m &= m - 1;
                }
            }
        }
        match &b.term {
            Terminator::Return(v) => bs_set(&mut live_cur, 0, *v),
            Terminator::Jump { args, .. } => {
                for &a in args {
                    bs_set(&mut live_cur, 0, a);
                }
            }
            Terminator::Branch {
                cond,
                then_args,
                else_args,
                ..
            } => {
                bs_set(&mut live_cur, 0, *cond);
                for &a in then_args.iter().chain(else_args.iter()) {
                    bs_set(&mut live_cur, 0, a);
                }
            }
            Terminator::Deopt { deopt } => {
                for &(_, v) in &hir.deopts[*deopt as usize].reg_map {
                    bs_set(&mut live_cur, 0, v);
                }
            }
        }
        for &iid in b.insts.iter().rev() {
            let inst = &hir.insts[iid.0 as usize];
            if inst.dead {
                continue;
            }
            bs_clear(&mut live_cur, 0, inst.val);
            let eff = inst.op.effect();
            let may_gc = eff.has(Effect::MAY_GC);
            let may_helper = may_gc
                || matches!(
                    inst.op,
                    HirOp::FuelCheck { .. }
                        | HirOp::ChargeCallFuel { .. }
                        | HirOp::F64Floor(_)
                        | HirOp::F64Bin { op: crate::hir::NumBinOp::Mod, .. }
                        | HirOp::TaggedStrictEq { .. }
                        | HirOp::TaggedStrictNeq { .. }
                        | HirOp::ToTruthy(_)
                        | HirOp::TaggedTypeOf(_)
                        | HirOp::TaggedToNum { .. }
                );
            if may_helper {
                // Any value LIVE-IN to this instruction's own inputs, its `deopt` state, OR live across
                // it may be reloaded AFTER a retryable fast-path helper (e.g. `GetByVal` calls
                // `CompactGetByVal`, then reloads `obj`/`key` for `SlowGetByVal`, or a failing slow
                // helper jumps to `Throw`/`CalleeBudgetPause` reading `deopt.reg_map`!). Mark ALL three
                // in `crosses_helper` so `call_live_gp_mask`/`call_live_fp_mask` NEVER clobber them!
                inst.op.for_each_use(|u| {
                    crosses_helper[u.0 as usize] = true;
                });
                if let Some(did) = inst_deopt_id(&inst.op) {
                    for &(reg, v) in &hir.deopts[did as usize].reg_map {
                        crosses_helper[v.0 as usize] = true;
                        if may_gc && restores_after_call(hir, &inst.op, reg) {
                            crosses_gc[v.0 as usize] = true;
                        }
                    }
                }
                for (w, &bits) in live_cur.iter().enumerate() {
                    let mut m = bits;
                    while m != 0 {
                        let tz = m.trailing_zeros() as usize;
                        let vi = (w << 6) + tz;
                        if vi < nvals {
                            if may_gc {
                                crosses_gc[vi] = true;
                            }
                            crosses_helper[vi] = true;
                        }
                        m &= m - 1;
                    }
                }
            }
            if let Some(did) = inst_deopt_id(&inst.op) {
                let snapshot = &hir.deopts[did as usize].reg_map;
                for &(_, v) in snapshot {
                    bs_set(&mut live_cur, 0, v);
                }
                // @ref LLP 0032.002#2.2 — the dedicated call already passed its inputs.
                // Keep the entire snapshot for handlers and a local constructor retry.
                if site_masks_enabled
                    && site_values.len() < 4 * nvals
                    && matches!(inst.op, HirOp::Call { .. } | HirOp::CallProp { .. } | HirOp::Construct { .. })
                    && !snapshot.iter().any(|&(_, v)| matches!(hir.inst(v).op, HirOp::VirtualObj { .. }))
                {
                    append_values(&mut site_values, &live_cur);
                    sites.push((inst.val, site_values.len()));
                }
            }
            inst.op.for_each_use(|u| bs_set(&mut live_cur, 0, u));
        }
    }

    // 3. Compute linear instruction order & live intervals `[start, end]` for greedy register coloring.
    // Identify blocks inside natural loops (`target_bb <= bi`) so loop-used values get register priority
    // over cold preheader-only values (`v20`, `v22`, etc. used only in preheader or deopt)!
    let mut in_loop_bb = vec![false; nblocks];
    for (bi, b) in hir.blocks.iter().enumerate() {
        let mut mark_range = |t: usize| {
            if t <= bi {
                for flag in in_loop_bb.iter_mut().take(bi + 1).skip(t) {
                    *flag = true;
                }
            }
        };
        match b.term {
            Terminator::Jump { target, is_backedge: true, .. } => mark_range(target.0 as usize),
            Terminator::Branch { then_bb, then_backedge, else_bb, else_backedge, .. } => {
                if then_backedge {
                    mark_range(then_bb.0 as usize);
                }
                if else_backedge {
                    mark_range(else_bb.0 as usize);
                }
            }
            _ => {}
        }
    }
    // @ref LLP 0032.001#2.1 — count definitions and uses on the interval walk.
    // Loop parameters and outgoing arguments get priority but no extra weight.
    let mut loop_edge = vec![false; nvals];
    let mut total_use_count = vec![0usize; nvals];
    let mut loop_use_count = vec![0usize; nvals];
    let mut inst_pos = vec![0usize; nvals];
    let mut interval_end = vec![0usize; nvals];
    let mut cur_pos = 1usize;
    let mut bb_start = vec![0usize; nblocks];
    let mut bb_end = vec![0usize; nblocks];
    for (bi, b) in hir.blocks.iter().enumerate() {
        let hot = usize::from(in_loop_bb[bi]);
        bb_start[bi] = cur_pos;
        for &p in &b.params {
            loop_edge[p.0 as usize] |= in_loop_bb[bi];
            inst_pos[p.0 as usize] = cur_pos;
            interval_end[p.0 as usize] = cur_pos;
        }
        cur_pos += 1;
        for &iid in &b.insts {
            let inst = &hir.insts[iid.0 as usize];
            if inst.dead {
                continue;
            }
            total_use_count[inst.val.0 as usize] += 1;
            loop_use_count[inst.val.0 as usize] += hot;
            inst_pos[inst.val.0 as usize] = cur_pos;
            interval_end[inst.val.0 as usize] = cur_pos;
            inst.op.for_each_use(|u| {
                total_use_count[u.0 as usize] += 2;
                loop_use_count[u.0 as usize] += 2 * hot;
                interval_end[u.0 as usize] = interval_end[u.0 as usize].max(cur_pos);
            });
            if let Some(did) = inst_deopt_id(&inst.op) {
                for &(_, v) in &hir.deopts[did as usize].reg_map {
                    interval_end[v.0 as usize] = interval_end[v.0 as usize].max(cur_pos);
                }
            }
            cur_pos += 1;
        }
        let term_pos = cur_pos;
        match &b.term {
            Terminator::Return(v) => {
                interval_end[v.0 as usize] = interval_end[v.0 as usize].max(term_pos);
            }
            Terminator::Jump { args, .. } => {
                for &a in args {
                    loop_edge[a.0 as usize] |= in_loop_bb[bi];
                    interval_end[a.0 as usize] = interval_end[a.0 as usize].max(term_pos);
                }
            }
            Terminator::Branch {
                cond,
                then_args,
                else_args,
                ..
            } => {
                loop_edge[cond.0 as usize] |= in_loop_bb[bi];
                interval_end[cond.0 as usize] = interval_end[cond.0 as usize].max(term_pos);
                for &a in then_args.iter().chain(else_args.iter()) {
                    loop_edge[a.0 as usize] |= in_loop_bb[bi];
                    interval_end[a.0 as usize] = interval_end[a.0 as usize].max(term_pos);
                }
            }
            Terminator::Deopt { deopt } => {
                for &(_, v) in &hir.deopts[*deopt as usize].reg_map {
                    interval_end[v.0 as usize] = interval_end[v.0 as usize].max(term_pos);
                }
            }
        }
        bb_end[bi] = term_pos;
        cur_pos += 1;
    }
    // Extend intervals for values live-in/live-out across loops (including backedges where `target_bb < src_bb`!).
    // CRITICAL: If a value `v` is defined in block `def_b` (e.g. `bb5`) and used in block `use_b < def_b`
    // (a backward-positioned loop body like `bb1` dominated by `bb5`!), linear-scan `start` MUST be
    // `min(inst_pos[v], bb_start[use_b])` and `end` MUST be `max(interval_end[v], bb_end[def_b])`!
    let mut interval_start = inst_pos.clone();
    for bi in 0..nblocks {
        let base = bi * words;
        for w in 0..words {
            let mut m = live_in[base + w] | live_out[base + w];
            while m != 0 {
                let tz = m.trailing_zeros() as usize;
                let vi = (w << 6) + tz;
                if vi < nvals {
                    interval_start[vi] = interval_start[vi].min(bb_start[bi]);
                    interval_end[vi] = interval_end[vi].max(bb_end[bi]);
                }
                m &= m - 1;
            }
        }
    }

    // 4. Linear-scan allocation:
    //    - GC-traced values crossing any GC safepoint -> dedicated `Loc::RootSlot` (100% sound!).
    //    - Unboxed F64 values use available FP registers, then FpStack.
    //      Caller-save masks below preserve live registers across helpers.
    //    - Unboxed `I32`/`Bool` and non-GC-crossing `Tagged` -> `Loc::GpReg(0..NUM_ALLOC_GP)` (mapped to
    //      callee-saved / preserved GP registers on both x86_64 and aarch64 so even across FuelCheck they stay in regs!),
    //      else `Loc::IntStack` (or `Loc::RootSlot` if `may_be_gc_ptr()`).
    let mut val_loc = vec![Loc::None; nvals];
    let mut num_root_slots: u16 = 0;
    let mut num_int_stack: u16 = 0;
    let mut num_fp_stack: u16 = 0;

    let mut order: Vec<usize> = (0..nvals)
        .filter(|&vi| {
            let inst = hir.inst(ValId(vi as u32));
            !inst.dead
                && inst.ty.repr != Repr::Void
                && !matches!(inst.op, HirOp::VirtualObj { .. })
                && inst_pos[vi] > 0
        })
        .collect();
    // @ref LLP 0032.003#2.2 — reserve registers for arithmetic chains
    // before long-lived inputs. Live intervals and overlap rules still apply.
    let arithmetic_first = max_fp_regs == NUM_ALLOC_FP_X64
        || (max_fp_regs == NUM_ALLOC_FP_ARM64
            && std::env::var_os("IBEX_JIT_NO_ARM_FP_ORDER").is_none());
    // The value ID breaks ties, so caching the key preserves the allocation order.
    order.sort_by_cached_key(|&vi| {
        let op = &hir.inst(ValId(vi as u32)).op;
        let is_const = matches!(op, HirOp::ConstI32(_) | HirOp::ConstTagged(_));
        let is_unused_param =
            loop_use_count[vi] == 0 && matches!(op, HirOp::BlockParam { .. });
        let span = interval_end[vi].saturating_sub(interval_start[vi]);
        // Give long-lived values with at most one use lower priority.
        let long_cold = span > 60 && total_use_count[vi] <= 3;
        let arithmetic = arithmetic_first && matches!(op, HirOp::F64Bin { .. });
        (
            !arithmetic,
            !(loop_edge[vi] || loop_use_count[vi] != 0),
            is_unused_param,
            is_const,
            long_cold,
            core::cmp::Reverse(loop_use_count[vi]),
            core::cmp::Reverse(total_use_count[vi]),
            span,
            interval_start[vi],
            vi,
        )
    });

    // Track occupied intervals per physical register `(start, end)` so out-of-order priority
    // allocation checks exact interval overlap instead of assuming monotonic `start`!
    let fp_cap = (max_fp_regs as usize).min(NUM_ALLOC_FP as usize);
    let mut gp_intervals: [Vec<(usize, usize)>; NUM_ALLOC_GP as usize] =
        core::array::from_fn(|_| Vec::new());
    let mut fp_intervals: Vec<Vec<(usize, usize)>> = (0..fp_cap).map(|_| Vec::new()).collect();
    let mut root_intervals: Vec<Vec<(usize, usize)>> = Vec::new();
    let mut istack_intervals: Vec<Vec<(usize, usize)>> = Vec::new();
    let mut fstack_intervals: Vec<Vec<(usize, usize)>> = Vec::new();
    let mut used_fp_mask: u16 = 0;

    let overlaps = |ivs: &[(usize, usize)], s: usize, e: usize| -> bool {
        // Strict interior overlap (`a < e && s < b`) allows a dead operand whose last use is at
        // position `p` (`b == p`) to share the same physical register as the result defined at
        // position `p` (`s == p`), unless both are zero-length intervals (`a == b == s == e`).
        // Wait: in `F64Bin { dst, a, b }`, codegen already checks `dst != b` and loads `a` first,
        // and in all other ops we read operands into scratch/src BEFORE `store_fp`/`store_gp`!
        // Only check `a == b && s == e` for simultaneous block-param definitions at `bb_start`!
        ivs.iter().any(|&(a, b)| (a < e && s < b) || (a == s && (a == b || s == e)))
    };

    for vi in order {
        let inst = hir.inst(ValId(vi as u32));
        let start = interval_start[vi];
        let end = interval_end[vi];
        // `GetUpval(idx)` reads an immutable slot of `fp->closure` (already GC-traced via `CallFrame::closure`!).
        // On x86-64 (`max_fp_regs == NUM_ALLOC_FP_X64`), rematerialize whenever it crosses a GC safepoint
        // instead of allocating a dedicated `RootSlot` + prologue zero-store + prologue eager load!
        if max_fp_regs == NUM_ALLOC_FP_X64
            && let HirOp::GetUpval(uv_idx) = inst.op
            && crosses_gc[vi]
        {
            val_loc[vi] = Loc::RematUpval(uv_idx);
            continue;
        }
        match inst.ty.repr {
            Repr::F64 => {
                let mut assigned = None;
                for (r, ivs) in fp_intervals.iter_mut().enumerate() {
                    if !overlaps(ivs, start, end) {
                        ivs.push((start, end));
                        used_fp_mask |= 1u16 << r;
                        assigned = Some(Loc::FpReg(r as u8));
                        break;
                    }
                }
                val_loc[vi] = assigned.unwrap_or_else(|| {
                    for (s, ivs) in fstack_intervals.iter_mut().enumerate() {
                        if !overlaps(ivs, start, end) {
                            ivs.push((start, end));
                            return Loc::FpStack(s as u16);
                        }
                    }
                    let s = num_fp_stack;
                    num_fp_stack += 1;
                    fstack_intervals.push(vec![(start, end)]);
                    Loc::FpStack(s)
                });
            }
            Repr::Tagged if inst.ty.may_be_gc_ptr() && crosses_gc[vi] => {
                let mut assigned = None;
                for (s, ivs) in root_intervals.iter_mut().enumerate() {
                    if !overlaps(ivs, start, end) {
                        ivs.push((start, end));
                        assigned = Some(Loc::RootSlot(s as u16));
                        break;
                    }
                }
                val_loc[vi] = assigned.unwrap_or_else(|| {
                    let s = num_root_slots;
                    num_root_slots += 1;
                    root_intervals.push(vec![(start, end)]);
                    Loc::RootSlot(s)
                });
            }
            Repr::Tagged | Repr::I32 | Repr::Bool | Repr::RawPtr => {
                let mut assigned = None;
                if !(inst.ty.may_be_gc_ptr() && crosses_gc[vi]) {
                    for (r, ivs) in gp_intervals.iter_mut().enumerate() {
                        if !overlaps(ivs, start, end) {
                            ivs.push((start, end));
                            assigned = Some(Loc::GpReg(r as u8));
                            break;
                        }
                    }
                }
                val_loc[vi] = assigned.unwrap_or_else(|| {
                    // Only values that ACTUALLY cross a `MAY_GC` safepoint need a GC-traced `RootSlot`
                    // (which is already handled by the `crosses_gc[vi]` arm above)! Non-GC-crossing
                    // `Tagged` values that overflow the 5 GP regs can safely spill to `IntStack`
                    // (zero prologue root-stack initialization overhead & zero GC root scanning!).
                    for (s, ivs) in istack_intervals.iter_mut().enumerate() {
                        if !overlaps(ivs, start, end) {
                            ivs.push((start, end));
                            return Loc::IntStack(s as u16);
                        }
                    }
                    let s = num_int_stack;
                    num_int_stack += 1;
                    istack_intervals.push(vec![(start, end)]);
                    Loc::IntStack(s)
                });
            }
            Repr::Void => {}
        }
    }

    let (call_live_gp_mask, call_live_fp_mask) = caller_save_masks(
        val_loc.iter().zip(crosses_helper).filter_map(|(&loc, live)| live.then_some(loc)),
    );

    let bs_to_vec = |slice: &[u64]| {
        let mut values = Vec::new();
        append_values(&mut values, slice);
        values
    };
    let site_masks = if sites.is_empty() {
        Vec::new()
    } else {
        let mut masks = vec![(call_live_gp_mask, call_live_fp_mask); nvals];
        let mut start = 0;
        for (result, end) in sites {
            masks[result.0 as usize] = caller_save_masks(
                site_values[start..end].iter().map(|v| val_loc[v.0 as usize]),
            );
            start = end;
        }
        masks
    };
    let block_live_in: Vec<Vec<ValId>> = (0..nblocks)
        .map(|bi| bs_to_vec(&live_in[bi * words..(bi + 1) * words]))
        .collect();
    let block_live_out: Vec<Vec<ValId>> = (0..nblocks)
        .map(|bi| bs_to_vec(&live_out[bi * words..(bi + 1) * words]))
        .collect();

    LirFunction {
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        forward: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        selected_stores: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        choice: None,
        #[cfg(all(feature = "jit", target_arch = "aarch64", unix))]
        instance_row: None,
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        transfers: Vec::new(),
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        relay: None,
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        pairs: Vec::new(),
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        compositions: Vec::new(),
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        mismatch: None,
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        indexed_updates: Vec::new(),
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        selection: None,
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        links: Vec::new(),
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        method_cache: None,
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        choice_call: None,
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        readers: Vec::new(),
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        bit_update: None,
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        delegate: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        direct_step: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        methods: vec![],
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        cached_method_values: Default::default(),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        traversal: vec![],
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        lookup_reject: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        predicate: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        counter_fill: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        leaf_copy: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        mapper: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        rest_copy: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        instances: Vec::new(),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        pairs: Vec::new(),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        record_chains: Vec::new(),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        field_choices: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        short_leaves: Vec::new(),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        loop_methods: Vec::new(),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        indexed_select: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        conditional: None,
        #[cfg(all(unix, feature = "jit", any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
        repeated: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        update: None,
        val_loc,
        num_root_slots,
        num_int_stack,
        num_fp_stack,
        used_fp_mask,
        call_live_gp_mask,
        call_live_fp_mask,
        site_masks,
        block_live_in,
        block_live_out,
        has_gc_safepoint,
        clobber_dead,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        memory_tags: false,
        defer_ta_cache: false,
        fractional_remainder: false,
        box_numeric_fields: false,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        record_additions: Vec::new(),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        returned_smi_add: None,
    }
}

#[inline]
#[allow(dead_code)]
fn gp_or_fp_available(free_at: usize, start: usize) -> bool {
    free_at < start
}

/// Ordered move emitted by parallel-copy resolution (`dst <- src`, or `Scratch` break for cycles).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ParMove {
    Copy { dst: Loc, src: Loc },
    SaveToScratch { src: Loc, is_fp: bool },
    RestoreFromScratch { dst: Loc, is_fp: bool },
}

/// Sequentialize a set of simultaneous `(dst, src)` edge moves (block-parameter phi assignments)
/// without clobbering live sources, breaking cycles cleanly via the single reserved scratch reg.
pub fn resolve_parcopy(pairs: &[(Loc, Loc)]) -> Vec<ParMove> {
    let mut pending: Vec<(Loc, Loc)> = pairs
        .iter()
        .copied()
        .filter(|&(d, s)| d != s && d != Loc::None && s != Loc::None)
        .collect();
    let mut out = Vec::with_capacity(pending.len() + 2);

    while !pending.is_empty() {
        // Find a move whose `dst` is not read by any remaining move's `src`.
        if let Some(pos) = pending
            .iter()
            .position(|&(d, _)| !pending.iter().any(|&(_, s)| s == d))
        {
            let (dst, src) = pending.swap_remove(pos);
            out.push(ParMove::Copy { dst, src });
        } else {
            // Pure cycle: save `pending[0].dst` to scratch, break cycle.
            let (cycle_dst, _) = pending[0];
            let is_fp = matches!(cycle_dst, Loc::FpReg(_) | Loc::FpStack(_));
            out.push(ParMove::SaveToScratch {
                src: cycle_dst,
                is_fp,
            });
            // Now any move reading `cycle_dst` is satisfied after we finish the rest of the cycle.
            let mut cur_dst = cycle_dst;
            loop {
                let idx = pending
                    .iter()
                    .position(|&(d, _)| d == cur_dst)
                    .expect("cycle must close");
                let (d, s) = pending.swap_remove(idx);
                if s == cycle_dst {
                    out.push(ParMove::RestoreFromScratch { dst: d, is_fp });
                    break;
                } else {
                    out.push(ParMove::Copy { dst: d, src: s });
                    cur_dst = s;
                }
            }
        }
    }
    out
}

#[test]
fn post_call_snapshots_keep_dead_arguments_in_traced_storage() {
    use crate::hir::{DeoptState, ValueType};
    for method in [false, true] {
        for handlers in [false, true] {
            let mut h = HirFunction::new(0, 3, 1);
            h.has_exc_handlers = handlers;
            let block = h.new_block(0);
            let tagged = ValueType::ANY_TAGGED;
            let base = h.emit(block, 0, tagged, HirOp::EntryReg(0));
            let arg = h.emit(block, 0, tagged, HirOp::EntryReg(1));
            let old = h.emit(block, 0, tagged, HirOp::EntryReg(2));
            let deopt = h.add_deopt(DeoptState {
                bc_pc: 0,
                reg_map: vec![(0, base), (1, arg), (2, old)],
            });
            let op = if method {
                HirOp::CallProp {
                    obj: base, atom: 0, ic: 0, args: vec![arg], dst_bc_reg: 2,
                    bc_pc: 0, post_pc: 6, deopt,
                }
            } else {
                HirOp::Call {
                    callee: old, this_val: base, args: vec![arg], dst_bc_reg: 2,
                    bc_pc: 0, post_pc: 5, deopt,
                }
            };
            let result = h.emit(block, 0, tagged, op);
            h.blocks[0].term = Terminator::Return(result);
            let mut lir = allocate_registers(&h, true);
            crate::check::check_lir(&h, &lir).unwrap();
            let traced = |v: ValId| matches!(lir.val_loc[v.0 as usize], Loc::RootSlot(_));
            assert!(traced(base) && traced(arg));
            assert_eq!(traced(old), handlers);
            // A saved native register is invisible to a moving collection.
            lir.val_loc[arg.0 as usize] = Loc::GpReg(1);
            assert!(crate::check::check_lir(&h, &lir).is_err());
        }
    }
}

#[test]
fn dedicated_call_masks_keep_the_snapshot_and_the_continuation() {
    use crate::hir::{DeoptState, ValueType};
    let mut h = HirFunction::new(0, 3, 0);
    let b = h.new_block(0);
    let tagged = ValueType::ANY_TAGGED;
    let callee = h.emit(b, 0, tagged, HirOp::EntryReg(0));
    let input = h.emit(b, 0, tagged, HirOp::EntryReg(1));
    let snap = h.add_deopt(DeoptState { bc_pc: 0, reg_map: vec![(0, callee), (1, input)] });
    let x = h.emit(b, 0, ValueType::UNBOXED_F64, HirOp::GuardNum { val: input, deopt: snap });
    let op = |deopt| HirOp::Construct {
        callee, args: vec![], dst_bc_reg: 2, bc_pc: 0, post_pc: 4, deopt,
    };
    let first = h.emit(b, 0, tagged, op(snap));
    let at_retry = h.add_deopt(DeoptState { bc_pc: 0, reg_map: vec![(0, callee), (2, x)] });
    let retry = h.emit(b, 0, tagged, op(at_retry));
    let last = h.emit(b, 0, tagged, op(snap));
    h.blocks[0].term = Terminator::Return(last);
    let lir = allocate_registers(&h, false);
    let Loc::FpReg(reg) = lir.val_loc[x.0 as usize] else { panic!("expected an XMM register") };
    let bit = 1u16 << reg;
    assert_ne!(lir.caller_mask(first).1 & bit, 0);
    assert_ne!(lir.caller_mask(retry).1 & bit, 0);
    if std::env::var_os("IBEX_JIT_NO_SITE_MASKS").is_none() {
        assert_eq!(lir.caller_mask(last).1 & bit, 0);
    }
    assert_ne!(lir.call_live_fp_mask & bit, 0);
}
