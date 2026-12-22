//! Inline-cache (`GetById`, `PutById`, `GetGlobalById`, `PutGlobalById`, `GetByVal`,
//! `PutByVal`, `ArrayPush`) C11 emission with intra-basic-block Same-Object `GetById`/`PutById`
//! Shape CSE and cold slow-path outlining.
//!
//! Soundness invariant for Same-Object `GetById`/`PutById` Shape CSE:
//! - Cached `(obj_ptr, obj_hdr)` slots are tracked only within a straight-line basic block
//!   (statically cleared at every label, call, construct, shape-mutating/element/cell store or
//!   delete, jump/return/throw, and whenever the object register is written).
//! - A `GetById` populates its slot from the header it just read, and clears it again if it takes
//!   the slow path (which may run a getter). A `PutById` populates it only after an inline store;
//!   when that store adds a property it first clears every other live slot, which may alias the
//!   object, and keeps the header with the new shape.
//! - Every other cold path (`EmitCtx::check_slow`, `compact_put_by_id`) reachable while a slot is
//!   live resets `_cse_hdr_{slot} = 0u`, so any getter, setter, shape transition,
//!   `valueOf`/`toString`, Proxy trap, or moving GC immediately invalidates the cache before
//!   the next consumer reads or writes the object.
//!
//! @ref LLP 0004#settled-decisions-post-blind-panel — sound AOT IC codegen & CSE

use crate::analyze::{DecodedOp, FuncAnalysis, RegSet, op_use_def};
use crate::emit::{EmitCtx, call_site};
use crate::pgo_feedback::{IcFeedbackKind, PgoFeedback};
use std::collections::BTreeMap;
use std::fmt::Write;

/// Maximum concurrent Same-Object `GetById` CSE slots tracked in one function.
const MAX_CSE_SLOTS: usize = 16;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum CseRole {
    /// First `GetById` or `PutById` on `obj` in a straight-line trace that is reused by at least
    /// one later `GetById` or `PutById` on the same `obj`. Resets `_cse_hdr_{slot} = 0u` first and
    /// populates `_cse_o_{slot}` and `_cse_hdr_{slot}` as described in the module documentation.
    Producer(u8),
    /// Subsequent `GetById` or `PutById` on the same `obj` in the same straight-line trace. Skips
    /// `PTAG_OBJECT` / `CELL_OBJECT` / header loads when `_cse_hdr_{slot} != 0u`.
    Consumer(u8),
}

pub(crate) struct GetByIdCsePlan {
    pub num_slots: usize,
    pub roles: Vec<Option<CseRole>>,
    /// Bitmask of CSE slots `(0..num_slots)` that are live across instruction `inst_idx`
    /// and therefore must be invalidated (`_cse_hdr_{s} = 0u`) if `inst_idx` takes a slow path.
    pub active_slots_at: Vec<u16>,
}

impl GetByIdCsePlan {
    pub fn empty(n_insts: usize) -> Self {
        Self {
            num_slots: 0,
            roles: vec![None; n_insts],
            active_slots_at: vec![0; n_insts],
        }
    }
}

/// Emit inline `_cse_hdr_{s} = 0u;` invalidations for every active CSE slot bit in `mask`.
fn emit_cse_inv(out: &mut String, mask: u16, prefix: &str) {
    let mut m = mask;
    while m != 0 {
        let s = m.trailing_zeros();
        m &= m - 1;
        let _ = write!(out, "{prefix}_cse_hdr_{s} = 0u;");
    }
}

/// Emit thin aliases to shared module-independent IC/construct runtime helpers in
/// `libibex_aot_rt.a` (`dispatch_aot_helpers.c`, `LLP 0024.003` §2.1).
/// @ref LLP 0024.003#21-move-module-independent-aot-compactcold-helpers-into-libibex_aot_rta-cratesibex-vmsrcdispatch_aot_helpersc-dispatch_abih-cratesibex-aotsrcemit_icrs-librs — shared AOT compact helpers
pub(crate) fn emit_cold_ic_helpers(
    out: &mut String,
    prefix: &str,
    has_dispatch_ctors: bool,
) {
    let _ = writeln!(
        out,
        "static inline int {prefix}_try_mega_get(const VmState *vm, const uint8_t *cage, const uint8_t *o, uint32_t sh, uint32_t ic, uint16_t atom_id, uint64_t *out_val) {{ return ibex_aot_try_mega_get_key(vm, cage, o, sh, ic, (vm->cur_module_id << 16) | (uint32_t)atom_id, out_val); }}"
    );
    let _ = writeln!(out, "extern __attribute__((visibility(\"hidden\"))) const IbexAotRegFn {prefix}_reg_fns[];");
    let _ = writeln!(out, "#define {prefix}_compact_get_by_id ibex_aot_compact_get_by_id");
    let _ = writeln!(out, "#define {prefix}_compact_put_by_id ibex_aot_compact_put_by_id");
    let _ = writeln!(out, "#define {prefix}_compact_get_by_val ibex_aot_compact_get_by_val");
    let _ = writeln!(out, "#define {prefix}_compact_put_by_val ibex_aot_compact_put_by_val");
    let _ = writeln!(out, "#define {prefix}_compact_get_id_slow ibex_aot_compact_get_id_slow");
    // Each miss already spills the read's live inputs. A graph exit can
    // share the same transfer without duplicating that spill in its loop copy.
    out.push_str(concat!(
        "#define AOT_PROXY_READ(v_, pc_, restore_) do { ",
        "if (((v_) & PTAG_MASK) == PTAG_OBJECT && cage[(uint32_t)(v_)] == CELL_PROXY) { ",
        "vm->fp = fp; vm->cur_ip = fm->code + (pc_); restore_ ",
        "return ibex_aot_finish_interpreted(vm, out_ret); } } while (0)\n",
    ));
    let _ = writeln!(
        out,
        "static __attribute__((always_inline)) inline void {prefix}_fill_undef(uint64_t *dst, uint32_t from, uint32_t to) {{"
    );
    let _ = writeln!(out, "    if (from >= to) return;");
    let _ = writeln!(out, "    uint32_t n = to - from; uint64_t *p = dst + from; uint64_t u = ETAG_UNDEFINED;");
    let _ = writeln!(out, "    /* Barrier keeps Clang LoopIdiomRecognize from lowering short fills into _platform_memset_pattern16 PLT calls. */");
    let _ = writeln!(out, "    while (n >= 8u) {{ p[0]=u; p[1]=u; p[2]=u; p[3]=u; p[4]=u; p[5]=u; p[6]=u; p[7]=u; p += 8; n -= 8u; __asm__ volatile(\"\" : \"+r\"(p) : : \"memory\"); }}");
    let _ = writeln!(out, "    switch (n) {{ case 7: p[6]=u; /* fallthrough */ case 6: p[5]=u; /* fallthrough */ case 5: p[4]=u; /* fallthrough */ case 4: p[3]=u; /* fallthrough */ case 3: p[2]=u; /* fallthrough */ case 2: p[1]=u; /* fallthrough */ case 1: p[0]=u; /* fallthrough */ default: break; }}");
    let _ = writeln!(out, "}}\n");
    if has_dispatch_ctors {
        // @ref LLP 0004#settled-decisions-post-blind-panel — zero-frame fast_ctor nursery helper & wrapper
        let _ = writeln!(
            out,
            "static inline int {prefix}_try_alloc_ctor_inst(VmState *vm, uint8_t *cage, uint64_t cv, uint32_t *out_cfid, uint64_t *out_inst) {{"
        );
        let _ = writeln!(out, "    if (__builtin_expect((cv & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;");
        let _ = writeln!(out, "    const uint8_t *cl = cage + (uint32_t)cv; uint64_t cw0; memcpy(&cw0, cl, 8);");
        let _ = writeln!(out, "    if (__builtin_expect((uint8_t)cw0 != CELL_CLOSURE, 0)) return 0;");
        let _ = writeln!(out, "    uint32_t ish, cpr, cmod; memcpy(&ish, cl + 12u, 4); memcpy(&cpr, cl + 16u, 4); memcpy(&cmod, cl + 20u, 4);");
        let _ = writeln!(out, "    uint32_t cfid = (uint32_t)(cw0 >> 32);");
        let _ = writeln!(out, "    if (__builtin_expect(ish == 0u || cpr == 0u || cmod != vm->cur_module_id || cfid >= vm->num_funcs || !{prefix}_IS_CTOR_LEAF(cfid), 0)) return 0;");
        let _ = writeln!(out, "    const FuncExecMeta *cfm = &vm->funcs[cfid];");
        let _ = writeln!(out, "    if (__builtin_expect(cfm->code == NULL || (cfm->flags & (FUNC_FLAG_NON_CONSTRUCTOR_MASK | FUNC_FLAG_DERIVED_CTOR)) != 0u, 0)) return 0;");
        let _ = writeln!(out, "    if (__builtin_expect(!inline_alloc_ctor_inst(vm, cage, ish, cpr, cfm->ctor_inline_cap, out_inst), 0)) return 0;");
        let _ = writeln!(out, "    *out_cfid = cfid; return 1;");
        let _ = writeln!(out, "}}\n");
        let _ = writeln!(
            out,
            "static __attribute__((noinline, unused)) int32_t {prefix}_compact_construct_fast(VmState *vm, CallFrame *fp, uint64_t cv, const uint64_t *args, uint64_t site, uint64_t *out_ret) {{"
        );
        let _ = writeln!(out, "    uint8_t *cage = vm->cage_base; uint32_t argc = AOT_SITE_X(site);");
        let _ = writeln!(out, "    if (__builtin_expect(argc <= 4u && vm->fuel_budget_left > 1u && vm->aot_depth < IBEX_AOT_MAX_DEPTH && fp + 1 < vm->frames_end && (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) >= 24u, 1)) {{");
        let _ = writeln!(out, "        uint32_t np0 = vm->nursery_ptr, cfid = 0u; uint64_t inst_v = 0u;");
        let _ = writeln!(out, "        if (__builtin_expect({prefix}_try_alloc_ctor_inst(vm, cage, cv, &cfid, &inst_v), 1)) {{");
        let _ = writeln!(out, "            uint64_t a0 = argc >= 1u ? args[0] : ETAG_UNDEFINED, a1 = argc >= 2u ? args[1] : ETAG_UNDEFINED, a2 = argc >= 3u ? args[2] : ETAG_UNDEFINED, a3 = argc >= 4u ? args[3] : ETAG_UNDEFINED;");
        let _ = writeln!(out, "            if (__builtin_expect({prefix}_dispatch_fast_ctor(vm, cage, cfid, (uint32_t)cv, inst_v, a0, a1, a2, a3, out_ret), 1)) {{");
        let _ = writeln!(out, "                vm->fuel_budget_left -= 1u; if (__builtin_expect((*out_ret & PTAG_MASK) != PTAG_OBJECT, 1)) *out_ret = inst_v; return DISPATCH_OK;");
        let _ = writeln!(out, "            }}");
        let _ = writeln!(out, "            vm->nursery_ptr = np0;");
        let _ = writeln!(out, "        }}");
        let _ = writeln!(out, "    }}");
        let _ = writeln!(out, "    return ibex_aot_compact_construct(vm, fp, cv, args, site, out_ret);");
        let _ = writeln!(out, "}}\n");
    } else {
        let _ = writeln!(out, "#define {prefix}_compact_construct_fast ibex_aot_compact_construct\n");
    }
}

/// Maximum concurrent Same-Object `GetById`/`PutById` CSE slots in `compact_ics` functions.
const MAX_COMPACT_CSE_SLOTS: usize = 4;

/// Analyze `fa` for intra-basic-block Same-Object `GetById`/`PutById` Shape CSE opportunities.
/// Reuses slots across disjoint basic blocks via linear-scan coloring so large
/// switch-heavy functions cover every basic block with at most 4 local pointer/header pairs.
pub(crate) fn plan_get_by_id_cse(
    fa: &FuncAnalysis,
    compact_ics: bool,
    use_ool_helpers: bool,
    feedback: Option<&PgoFeedback>,
) -> GetByIdCsePlan {
    let n = fa.insts.len();
    if use_ool_helpers || n == 0 {
        return GetByIdCsePlan::empty(n);
    }

    // Track candidate groups: (producer_idx, last_consumer_idx, consumer_indices).
    struct Candidate {
        prod_idx: usize,
        consumers: Vec<usize>,
    }

    let mut candidates: Vec<Candidate> = Vec::new();
    // Active object register -> index into `candidates`.
    let mut active: BTreeMap<u8, usize> = BTreeMap::new();

    for (idx, inst) in fa.insts.iter().enumerate() {
        if fa.label_pcs.contains(&inst.pc) {
            active.clear();
        }
        match inst.op {
            DecodedOp::GetById { dst, obj, ic, .. } => {
                let fb_cold = matches!(
                    feedback.and_then(|fb| fb.ic_kind(fa.fn_id, ic)),
                    Some(IcFeedbackKind::Cold)
                );
                if !fb_cold {
                    if let Some(&cand_idx) = active.get(&obj) {
                        candidates[cand_idx].consumers.push(idx);
                    } else if dst != obj {
                        let cand_idx = candidates.len();
                        candidates.push(Candidate {
                            prod_idx: idx,
                            consumers: Vec::new(),
                        });
                        active.insert(obj, cand_idx);
                    }
                }
                // Writing `dst` overwrites that register; if `dst == obj`, `obj` is no longer cached.
                active.remove(&dst);
            }
            DecodedOp::PutById { obj, ic, .. } => {
                // An inline store keeps the shape or, when it adds a property, clears every other
                // live slot and caches the new header; `compact_put_by_id` and `check_slow` clear
                // all live slots via `active_slots_at[inst_idx]`. PGO `Cold` sites have no inline
                // store, so clear CSE.
                let fb_breaks_cse = feedback.and_then(|fb| fb.ic_kind(fa.fn_id, ic)) == Some(IcFeedbackKind::Cold);
                if fb_breaks_cse {
                    active.clear();
                } else if let Some(&cand_idx) = active.get(&obj) {
                    candidates[cand_idx].consumers.push(idx);
                } else {
                    let cand_idx = candidates.len();
                    candidates.push(Candidate {
                        prod_idx: idx,
                        consumers: Vec::new(),
                    });
                    active.insert(obj, cand_idx);
                }
            }
            // Any control-flow terminator, call, construct, or heap/shape/cell mutation clears all CSE state.
            DecodedOp::Call { .. }
            | DecodedOp::Call0 { .. }
            | DecodedOp::Call1 { .. }
            | DecodedOp::Call2 { .. }
            | DecodedOp::Call3 { .. }
            | DecodedOp::CallThis0 { .. }
            | DecodedOp::CallThis1 { .. }
            | DecodedOp::CallThis2 { .. }
            | DecodedOp::CallProp0 { .. }
            | DecodedOp::CallProp1 { .. }
            | DecodedOp::CallProp2 { .. }
            | DecodedOp::Construct { .. }
            | DecodedOp::CallBuiltin { .. }
            | DecodedOp::PutGlobalById { .. }
            | DecodedOp::PutByVal { .. }
            | DecodedOp::PutByIdx { .. }
            | DecodedOp::PutOwnBySlot { .. }
            | DecodedOp::DeleteById { .. }
            | DecodedOp::DeleteByVal { .. }
            | DecodedOp::StoreCell { .. }
            | DecodedOp::SetClosureUpval { .. }
            | DecodedOp::ArrayPush { .. }
            | DecodedOp::Jmp { .. }
            | DecodedOp::Jmp32 { .. }
            | DecodedOp::Ret(_)
            | DecodedOp::RetUndef
            | DecodedOp::Throw(_)
            | DecodedOp::ThrowError { .. }
            | DecodedOp::IterOpen { .. }
            | DecodedOp::IterNext { .. }
            | DecodedOp::IterClose { .. }
            | DecodedOp::DefineOwn { .. }
            | DecodedOp::IncAndJLessN { .. } => {
                active.clear();
            }
            _ => {
                let (_, defs) = op_use_def(inst.op, fa.meta.num_regs);
                for r in defs.iter() {
                    active.remove(&r);
                }
            }
        }
    }

    // Color candidates that have at least one consumer into reusable slots `0..max_slots`.
    // Because `active` clears at every label/terminator, intervals assigned the same slot are
    // strictly disjoint (`slot_free_at[s] < cand.prod_idx`), and each Producer resets `_cse_hdr_s = 0u`.
    let max_slots = if compact_ics {
        MAX_COMPACT_CSE_SLOTS
    } else {
        MAX_CSE_SLOTS
    };
    let mut roles = vec![None; n];
    let mut active_slots_at = vec![0u16; n];
    let mut slot_free_at = [0usize; MAX_CSE_SLOTS];
    let mut num_slots = 0usize;

    for cand in candidates {
        if cand.consumers.is_empty() {
            continue;
        }
        let last_use = *cand.consumers.last().unwrap();
        let slot = if let Some(s) = (0..num_slots).find(|&s| slot_free_at[s] < cand.prod_idx) {
            s
        } else if num_slots < max_slots {
            let s = num_slots;
            num_slots += 1;
            s
        } else {
            continue;
        };
        slot_free_at[slot] = last_use;
        let bit = 1u16 << slot;

        roles[cand.prod_idx] = Some(CseRole::Producer(slot as u8));
        for &c_idx in &cand.consumers {
            roles[c_idx] = Some(CseRole::Consumer(slot as u8));
        }
        // Any slow path strictly after `prod_idx` and up to `last_use` (exclusive of `last_use`,
        // since the last consumer does not need to invalidate itself for a later user)
        // must reset `_cse_hdr_{slot} = 0u` so getters / setters / valueOf / moving GC stay 100% sound.
        for mask in active_slots_at.iter_mut().take(last_use).skip(cand.prod_idx + 1) {
            *mask |= bit;
        }
    }

    GetByIdCsePlan {
        num_slots,
        roles,
        active_slots_at,
    }
}

/// Declare `_pe`, the one of the first two PIC entries that matches `_sh`, or `NULL`.
/// Selecting with branches rather than an index lets the CPU speculate past the shape load.
fn emit_pic_entry_select(out: &mut String) {
    let _ = writeln!(out, "          const PicEntry *_pe = NULL;");
    let _ = writeln!(out, "          if (__builtin_expect(_sh != 0u && _pic->entries[0].shape_id == _sh, 1)) _pe = &_pic->entries[0];");
    let _ = writeln!(out, "          else if (_sh != 0u && _pic->entries[1].shape_id == _sh) _pe = &_pic->entries[1];");
}

/// Emit the inline PIC probe for a `GetById` in scope of `_o`, `_sh`, `_ic`, `_pic`, setting `_gv`
/// and `_hit = 1`. Everything it does not handle falls through to `compact_get_by_id`.
/// Non-dict shapes cached in PICs (`!is_dict`, `object.rs`) never leave `SV_EMPTY` in defined
/// slots (`delete` transitions to a dict shape before writing `SV_EMPTY`), so own-slot reads
/// unpack directly without an `SV_EMPTY` check. Prototype holders may have dict shapes, but
/// deleting from an `is_proto` shape bumps `proto_epoch`, so epoch-guarded prototype reads
/// likewise never observe `SV_EMPTY`.
fn emit_pic_get_probe(out: &mut String, ctx: &EmitCtx<'_>, inst_idx: usize, fb_kind: Option<IcFeedbackKind>, set_cse: &str) {
    let inline_at = |out: &mut String, k: usize| {
        let _ = writeln!(out, "          if (__builtin_expect(_pic->entries[{k}].shape_id == _sh && (_pic->entries[{k}].kind_epoch & 0xffu) == PIC_OWN_INLINE && _pic->entries[{k}].slot < _ic, 1)) {{ uint32_t _sv; memcpy(&_sv, _o + 16 + (size_t)_pic->entries[{k}].slot * 4u, 4); _gv = unpack_sv(cage, _sv); _hit = 1; }}");
    };
    if probes_own_key(fb_kind) {
        let _ = writeln!(out, "          uint64_t _key; memcpy(&_key, _pic, 8);");
        let _ = writeln!(out, "          if (__builtin_expect(PIC_OWN_KEY(_hdr) == _key, 1)) {{ uint32_t _sv; memcpy(&_sv, _o + 16 + (size_t)_pic->entries[0].slot * 4u, 4); _gv = unpack_sv(cage, _sv); _hit = 1; {set_cse} }}");
        // Large functions are limited by instruction cache misses: probe one entry and one kind.
        if !ctx.use_ool_helpers {
            let _ = writeln!(out, "          else if (((uint32_t)_hdr & 0xffu) == CELL_OBJECT) {{ {set_cse}");
            emit_pic_rest(out, inst_idx);
            let _ = writeln!(out, "          }}");
        }
        return;
    }
    match fb_kind {
        Some(IcFeedbackKind::PolyOwnInline) => {
            for k in 0..4 {
                if k > 0 {
                    out.push_str("          else\n");
                }
                inline_at(out, k);
            }
        }
        Some(IcFeedbackKind::MonoProtoInline) => {
            let _ = writeln!(out, "          if (__builtin_expect(_pic->entries[0].shape_id == _sh && (_pic->entries[0].kind_epoch & 0xffu) == PIC_PROTO_INLINE && (_pic->entries[0].kind_epoch >> 8) == (vm->proto_epoch & 0x00ffffffu), 1)) {{");
            let _ = writeln!(out, "              uint32_t _sv; memcpy(&_sv, cage + _pic->entries[0].aux_u32 + 16 + (size_t)_pic->entries[0].slot * 4u, 4); _gv = unpack_sv(cage, _sv); _hit = 1;");
            let _ = writeln!(out, "          }}");
        }
        _ => emit_pic_rest(out, inst_idx),
    }
}

/// Whether the probe starts with one compare of the whole header, which also proves the cell kind.
fn probes_own_key(fb_kind: Option<IcFeedbackKind>) -> bool {
    matches!(fb_kind, None | Some(IcFeedbackKind::MonoOwnInline))
}

fn emit_pic_rest(out: &mut String, inst_idx: usize) {
    emit_pic_entry_select(out);
    let _ = writeln!(out, "          if (__builtin_expect(_pe != NULL, 1)) {{");
    let _ = writeln!(out, "              uint32_t _ke = _pe->kind_epoch, _kd = _ke & 0xffu, _sl = _pe->slot, _sv;");
    let _ = writeln!(out, "              if (__builtin_expect(_kd == PIC_OWN_INLINE && _sl < _ic, 1)) {{ memcpy(&_sv, _o + 16 + (size_t)_sl * 4u, 4); goto L_sv_{inst_idx}; }}");
    let _ = writeln!(out, "              if (_kd == PIC_OWN_OVERFLOW && _ic == _pe->aux_u32) {{ uint32_t _ov, _ovl; memcpy(&_ov, _o + 8, 4); memcpy(&_ovl, cage + _ov + 8, 4); if (__builtin_expect(_ov != 0u && _sl < _ovl, 1)) {{ memcpy(&_sv, cage + _ov + 16 + (size_t)_sl * 4u, 4); goto L_sv_{inst_idx}; }} }}");
    // @ref LLP 0004#implementation-status-2026-12-02 — inline epoch-guarded prototype data reads
    let _ = writeln!(out, "              else if (_kd == PIC_PROTO_INLINE && (_ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {{ memcpy(&_sv, cage + _pe->aux_u32 + OFF_OBJ_SLOTS + (size_t)_sl * 4u, 4); goto L_sv_{inst_idx}; }}");
    let _ = writeln!(out, "              else if (_kd == PIC_PROTO_OVERFLOW && (_ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {{ uint32_t _ov, _ovl; memcpy(&_ov, cage + _pe->aux_u32 + OFF_OBJ_OVERFLOW, 4); if (_ov != 0u) {{ memcpy(&_ovl, cage + _ov + OFF_SVA_LEN, 4); if (_sl < _ovl) {{ memcpy(&_sv, cage + _ov + OFF_SVA_SLOTS + (size_t)_sl * 4u, 4); goto L_sv_{inst_idx}; }} }} }}");
    let _ = writeln!(out, "              else if (_kd == PIC_ABSENT && (_ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) _hit = 1;");
    // Shared unpack tail for own and prototype data loads; a flag would stay in the hot path.
    let _ = writeln!(out, "              if (0) {{ L_sv_{inst_idx}: _gv = unpack_sv(cage, _sv); _hit = 1; }}");
    let _ = writeln!(out, "          }}");
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_get_by_id(
    out: &mut String,
    ctx: &EmitCtx<'_>,
    inst_idx: usize,
    pc: usize,
    len: usize,
    dst: u8,
    obj: u8,
    atom: u16,
    ic: u8,
    live_after: RegSet,
) {
    let prefix = ctx.prefix;
    let site = call_site(pc, len, dst, atom as usize);
    let fb_kind = ctx.ic_kind(ic);
    let role = ctx.cse.roles[inst_idx];
    let compact = format!("{prefix}_compact_get_by_id(vm, cage, r{obj}, {atom}u, &ics[{ic}u], &_gv)");
    // @ref LLP 0007.006#1-aot-inline-leaf-calls-monomorphic-getbyid-and-ctz-dead-register-clearing — inline monomorphic GetById entries[0] probe
    if fb_kind == Some(IcFeedbackKind::Cold) {
        // One probe, with no inline hit or branch prediction to carry over.
        let _ = writeln!(out, "    {{ uint64_t _gv = ETAG_UNDEFINED; int _hit = {compact}; if (_hit != 1) {{");
    } else {
        let _ = writeln!(out, "    {{ int _hit = 0; uint64_t _gv = ETAG_UNDEFINED;");
        if let Some(CseRole::Consumer(slot)) = role {
            let _ = writeln!(out, "      if (__builtin_expect(_cse_hdr_{slot} != 0u, 1)) {{");
            let _ = writeln!(out, "          const uint8_t *_o = _cse_o_{slot}; uint64_t _hdr = _cse_hdr_{slot}; uint32_t _sh = (uint32_t)(_hdr >> 32), _ic = ((uint32_t)_hdr) >> 16; const Pic4 *_pic = &ics[{ic}u];");
            emit_pic_get_probe(out, ctx, inst_idx, fb_kind, "");
            let _ = writeln!(out, "      }}");
        } else {
            if let Some(CseRole::Producer(slot)) = role {
                let _ = writeln!(out, "      _cse_hdr_{slot} = 0u;");
            }
            let _ = writeln!(out, "      if (__builtin_expect((r{obj} & PTAG_MASK) == PTAG_OBJECT, 1)) {{");
            let _ = writeln!(out, "          uint8_t *_o = cage + (uint32_t)r{obj}; uint64_t _hdr; memcpy(&_hdr, _o, 8);");
            let set_cse = match role {
                Some(CseRole::Producer(slot)) => format!("_cse_o_{slot} = _o; _cse_hdr_{slot} = _hdr;"),
                _ => String::new(),
            };
            if probes_own_key(fb_kind) {
                out.push_str("          {\n");
            } else {
                let _ = writeln!(out, "          if (__builtin_expect(((uint32_t)_hdr & 0xffu) == CELL_OBJECT, 1)) {{ {set_cse}");
            }
            let _ = writeln!(out, "          uint32_t _sh = (uint32_t)(_hdr >> 32), _ic = ((uint32_t)_hdr) >> 16; const Pic4 *_pic = &ics[{ic}u];");
            emit_pic_get_probe(out, ctx, inst_idx, fb_kind, &set_cse);
            let _ = writeln!(out, "      }} }}");
        }
        let _ = writeln!(out, "      if (__builtin_expect(!_hit, 0)) _hit = {compact};");
        let _ = write!(out, "      if (__builtin_expect(_hit != 1, 0)) {{ ");
    }
    ctx.spill_regs(out, ctx.fa.live_in[inst_idx]);
    emit_proxy_read(out, ctx, pc, obj);
    let _ = write!(out, " int32_t _cst = {prefix}_compact_get_id_slow(vm, fp, r{obj}, &ics[{ic}u], _hit, {site}, &_gv); ");
    ctx.check_call(out, inst_idx, pc, live_after);
    if let Some(CseRole::Producer(slot)) = role {
        let _ = write!(out, " _cse_hdr_{slot} = 0u;");
    }
    let _ = writeln!(out, " }} r{dst} = _gv; }}");
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_put_by_id(
    out: &mut String,
    ctx: &EmitCtx<'_>,
    inst_idx: usize,
    pc: usize,
    obj: u8,
    val: u8,
    atom: u16,
    ic: u8,
    live_after: RegSet,
) {
    let prefix = ctx.prefix;
    let fb_kind = ctx.ic_kind(ic);
    let inv_mask = ctx.cse.active_slots_at[inst_idx];
    let _ = writeln!(out, "    {{ int _hit = 0;");
    let own_probe = fb_kind != Some(IcFeedbackKind::Cold) && ctx.cse.roles[inst_idx].is_none();
    if own_probe {
        // The inline store takes about 500 bytes on x86-64, too much for every site of a large function.
        let store = if ctx.use_ool_helpers { "ibex_aot_store_slot" } else { "aot_store_slot" };
        let _ = writeln!(out, "      if (__builtin_expect((r{obj} & PTAG_MASK) == PTAG_OBJECT, 1)) {{ uint64_t _hdr, _key; memcpy(&_hdr, cage + (uint32_t)r{obj}, 8); memcpy(&_key, &ics[{ic}u], 8);");
        let _ = writeln!(out, "          if (__builtin_expect(PIC_OWN_KEY(_hdr) == _key, 1)) _hit = {store}(vm, cage, (uint32_t)r{obj}, 16u + ics[{ic}u].entries[0].slot * 4u, r{val}); }}");
    }
    if !ctx.use_ool_helpers && fb_kind != Some(IcFeedbackKind::Cold) {
        // A hit here is rare after the probe above.
        let store = if own_probe { "ibex_aot_store_slot" } else { "aot_store_slot" };
        out.push_str("      if (!_hit) {\n");
        let (slot, is_producer) = match ctx.cse.roles[inst_idx] {
            Some(CseRole::Consumer(slot)) => (Some(slot), false),
            Some(CseRole::Producer(slot)) => (Some(slot), true),
            None => (None, false),
        };
        if let (Some(slot), false) = (slot, is_producer) {
            let _ = writeln!(out, "      if (__builtin_expect(_cse_hdr_{slot} != 0u, 1)) {{");
            let _ = writeln!(out, "          uint8_t *_o = _cse_o_{slot}; uint64_t _hdr = _cse_hdr_{slot}; {{");
        } else {
            if let Some(slot) = slot {
                let _ = writeln!(out, "      _cse_hdr_{slot} = 0u;");
            }
            let _ = writeln!(out, "      if (__builtin_expect((r{obj} & PTAG_MASK) == PTAG_OBJECT, 1)) {{");
            let _ = writeln!(out, "          uint8_t *_o = cage + (uint32_t)r{obj}; uint64_t _hdr; memcpy(&_hdr, _o, 8);");
            let _ = writeln!(out, "          if (__builtin_expect(((uint32_t)_hdr & 0xffu) == CELL_OBJECT, 1)) {{");
        }
        let _ = writeln!(out, "          uint32_t _off = (uint32_t)r{obj}, _sh = (uint32_t)(_hdr >> 32), _ic = ((uint32_t)_hdr) >> 16; const Pic4 *_pic = &ics[{ic}u];");
        emit_pic_entry_select(out);
        let _ = writeln!(out, "          if (__builtin_expect(_pe != NULL, 1)) {{");
        let _ = writeln!(out, "              uint32_t _ke = _pe->kind_epoch, _kd = _ke & 0xffu, _sl = _pe->slot;");
        let _ = writeln!(out, "              if (__builtin_expect(_kd == PIC_OWN_INLINE && _sl < _ic, 1)) _hit = {store}(vm, cage, _off, 16u + _sl * 4u, r{val});");
        let _ = writeln!(out, "              else if (_kd == PIC_OWN_OVERFLOW && _ic == _pe->aux_u32) {{ uint32_t _ov, _ovl; memcpy(&_ov, _o + 8, 4); memcpy(&_ovl, cage + _ov + 8, 4); if (__builtin_expect(_ov != 0u && _sl < _ovl, 1)) _hit = ibex_aot_store_slot(vm, cage, _ov, 16u + _sl * 4u, r{val}); }}");
        let _ = writeln!(out, "              else if (_kd == PIC_ADD_INLINE && (_ke >> 8) == (vm->proto_epoch & 0x00ffffffu) && _sl < _ic && ibex_aot_store_slot(vm, cage, _off, 16u + _sl * 4u, r{val})) {{");
        // The shape changed: any other live slot may alias this object, and this one keeps the new header.
        let _ = write!(out, "                  memcpy(_o + 4, &_pe->aux_u32, 4); _hdr = (uint32_t)_hdr | ((uint64_t)_pe->aux_u32 << 32); _hit = 1;");
        emit_cse_inv(out, inv_mask, " ");
        if let (Some(slot), false) = (slot, is_producer) {
            let _ = write!(out, " _cse_hdr_{slot} = _hdr;");
        }
        let _ = writeln!(out, "\n              }}");
        let _ = writeln!(out, "          }}");
        if let (Some(slot), true) = (slot, is_producer) {
            let _ = writeln!(out, "          if (_hit) {{ _cse_o_{slot} = _o; _cse_hdr_{slot} = _hdr; }}");
        }
        let _ = writeln!(out, "      }} }} }}");
    }
    // `compact_put_by_id` can add a property and change the shape, so it ends every live CSE slot.
    let _ = write!(out, "      if (__builtin_expect(!_hit, 0)) {{");
    emit_cse_inv(out, inv_mask, " ");
    let _ = write!(out, " if (__builtin_expect(!{prefix}_compact_put_by_id(vm, cage, r{obj}, r{val}, {atom}u, &ics[{ic}u]), 0)) {{ ");
    // @ref LLP 0004#cached-setter-calls — preserve both store operands on a resumable setter call.
    ctx.spill(out, ctx.fa.live_in[inst_idx], pc);
    let _ = write!(out, " if (ibex_aot_put_by_id_or_defer(vm, r{obj}, r{val}, {atom}u, &ics[{ic}u])) {{ ");
    crate::lazy_captures::store_all(out, ctx.lazy);
    let _ = write!(out, " return ibex_aot_finish_interpreted(vm, out_ret); }} ");
    ctx.check_slow(out, inst_idx, pc, live_after);
    let _ = writeln!(out, " }} }} }}");
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_get_global_by_id(
    out: &mut String,
    ctx: &EmitCtx<'_>,
    inst_idx: usize,
    pc: usize,
    dst: u8,
    atom: u16,
    ic: u8,
    live_after: RegSet,
) {
    // @ref LLP 0007.005#1-inline-getglobalbyid-cap_fast_f64_val_14-and-top-level-math-unary-fast-path — inline monomorphic GetGlobalById even under compact_ics
    // @ref LLP 0007.007#1-aot-known-number-propagation--loop-invariant-getglobalbyid-hoisting — loop-invariant GetGlobalById register cache
    if let Some((lid, slot)) = ctx.glicm_plan.sites[inst_idx] {
        let mask = 1u32 << slot;
        let _ = writeln!(out, "    if (__builtin_expect((_glicm_ok_{lid} & {mask}u) != 0u, 1)) {{ r{dst} = _glicm_v_{lid}_{slot}; }} else {{");
    }
    let prefix = ctx.prefix;
    let _ = writeln!(out, "    {{ int _hit = 0; uint32_t _go = vm->global_obj; uint8_t *_g = cage + _go;");
    let _ = writeln!(out, "      uint64_t _ghdr; memcpy(&_ghdr, _g, 8); uint32_t _sh = (uint32_t)(_ghdr >> 32), _gic = ((uint32_t)_ghdr) >> 16; Pic4 *_pic = &ics[{ic}u];");
    let _ = writeln!(out, "      if (__builtin_expect(_pic->entries[0].shape_id == _sh, 1)) {{");
    let _ = writeln!(out, "          uint32_t _kd = _pic->entries[0].kind_epoch & 0xffu, _sl = _pic->entries[0].slot, _sv;");
    let _ = writeln!(out, "          if (__builtin_expect(_kd == PIC_OWN_INLINE && _sl < _gic, 1)) {{ memcpy(&_sv, _g + 16 + (size_t)_sl * 4u, 4); goto L_sv_{inst_idx}; }}");
    let _ = writeln!(out, "          if (_kd == PIC_OWN_OVERFLOW) {{ uint32_t _ov, _ovl; memcpy(&_ov, _g + 8, 4); memcpy(&_ovl, cage + _ov + 8, 4); if (_ov != 0u && _sl < _ovl) {{ memcpy(&_sv, cage + _ov + 16 + (size_t)_sl * 4u, 4); goto L_sv_{inst_idx}; }} }}");
    let _ = writeln!(out, "          if (0) {{ L_sv_{inst_idx}: r{dst} = unpack_sv(cage, _sv); _hit = 1; }}");
    let _ = writeln!(out, "      }} else if (__builtin_expect(_pic->entries[3].shape_id != 0u, 0)) {{");
    let _ = writeln!(out, "          uint64_t _mv; if ({prefix}_try_mega_get(vm, cage, _g, _sh, _gic, {atom}u, &_mv) == 1) {{ r{dst} = _mv; _hit = 1; }}");
    let _ = writeln!(out, "      }}");
    if let Some((lid, slot)) = ctx.glicm_plan.sites[inst_idx] {
        let mask = 1u32 << slot;
        let _ = writeln!(out, "      if (__builtin_expect(_hit, 1)) {{ _glicm_v_{lid}_{slot} = r{dst}; _glicm_ok_{lid} |= {mask}u; }} else {{");
        ctx.spill(out, live_after, pc);
        let _ = write!(out, " _pic->entries[0].shape_id = 0u; uint64_t _r = ibex_slow_get_global_by_id(vm, PTAG_OBJECT | (uint64_t)vm->global_obj, {atom}u, _pic); ");
        ctx.check_slow(out, inst_idx, pc, live_after);
        let _ = writeln!(out, " r{dst} = _r; }} }} }}");
    } else {
        let _ = write!(out, "      if (__builtin_expect(!_hit, 0)) {{ ");
        ctx.spill(out, live_after, pc);
        let _ = write!(out, " _pic->entries[0].shape_id = 0u; uint64_t _r = ibex_slow_get_global_by_id(vm, PTAG_OBJECT | (uint64_t)vm->global_obj, {atom}u, _pic); ");
        ctx.check_slow(out, inst_idx, pc, live_after);
        let _ = writeln!(out, " r{dst} = _r; }} }}");
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_put_global_by_id(
    out: &mut String,
    ctx: &EmitCtx<'_>,
    inst_idx: usize,
    pc: usize,
    val: u8,
    atom: u16,
    ic: u8,
    live_after: RegSet,
) {
    let global = "PTAG_OBJECT | (uint64_t)vm->global_obj";
    let _ = write!(out, "    if (__builtin_expect(!{}_compact_put_by_id(vm, cage, {global}, r{val}, {atom}u, &ics[{ic}u]), 0)) {{ ", ctx.prefix);
    ctx.slow_assign(out, inst_idx, pc, live_after, &format!("(void)ibex_slow_put_by_id(vm, {global}, r{val}, {atom}u, &ics[{ic}u]);"), "");
    let _ = writeln!(out, " }}");
}

/// Load `_cr` from element `_idx` of the dense array at `_o` (header `_oh`), setting `_gbv_hit = 1`.
pub(crate) fn emit_dense_array_load(out: &mut String) {
    let _ = writeln!(out, "          if (__builtin_expect(((uint32_t)_oh & 0xffu) == CELL_ARRAY && _idx < (uint32_t)(_oh >> 32), 1)) {{");
    let _ = writeln!(out, "              uint32_t _st, _sl; memcpy(&_st, _o + 12, 4); memcpy(&_sl, cage + _st + 8, 4);");
    let _ = writeln!(out, "              if (__builtin_expect(_st != 0u && _idx < _sl, 1)) {{");
    let _ = writeln!(out, "                  if (((uint32_t)_oh >> 16) == 0u) {{ double _dv; memcpy(&_dv, cage + _st + 16 + (size_t)_idx * 8u, 8); _cr = f64_to_u64(_dv); _gbv_hit = 1; }}");
    let _ = writeln!(out, "                  else {{ uint32_t _sv; memcpy(&_sv, cage + _st + 16 + (size_t)_idx * 4u, 4); if (__builtin_expect(_sv != SV_EMPTY, 1)) {{ _cr = unpack_sv(cage, _sv); _gbv_hit = 1; }} }}");
    let _ = writeln!(out, "              }}");
    let _ = writeln!(out, "          }}");
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_get_by_val(
    out: &mut String,
    ctx: &EmitCtx<'_>,
    inst_idx: usize,
    pc: usize,
    dst: u8,
    obj: u8,
    key: u8,
    live_after: RegSet,
) {
    if let Some((lid, s)) = ctx.ta_plan.sites[inst_idx] {
        let prefix = ctx.prefix;
        let rw = if ctx.ta_plan.loops[lid].slots[s].needs_rw { 1 } else { 0 };
        let ok_bit = 1u32 << (s * 2);
        let tried_bit = 1u32 << (s * 2 + 1);
        let key_ok = if ctx.num_plan.is_num(inst_idx, key) {
            "1".to_owned()
        } else {
            format!("r{key} < FIRST_TAG_BITS")
        };
        let _ = writeln!(out, "    {{ int _tah_hit = 0;");
        let _ = writeln!(out, "      if (__builtin_expect((_tah_ok_{lid} & {tried_bit}u) == 0u, 0)) {{");
        let _ = writeln!(out, "          _tah_ok_{lid} |= {tried_bit}u;");
        let _ = writeln!(out, "          if ({prefix}_ta_hoist_resolve(vm, cage, r{obj}, {rw}, &_tah_dp_{lid}_{s}, &_tah_len_{lid}_{s}, &_tah_tk_{lid}_{s})) _tah_ok_{lid} |= {ok_bit}u;");
        let _ = writeln!(out, "      }}");
        let _ = writeln!(out, "      if (__builtin_expect((_tah_ok_{lid} & {ok_bit}u) != 0u && ({key_ok}), 1)) {{");
        let _ = writeln!(out, "          double _kd = u64_to_f64(r{key});");
        let _ = writeln!(out, "          if (__builtin_expect(_kd >= 0.0 && _kd <= 2147483647.0, 1)) {{");
        let _ = writeln!(out, "              int32_t _si = (int32_t)_kd; uint32_t _idx = (uint32_t)_si;");
        let _ = writeln!(out, "              if (__builtin_expect((double)_si == _kd && _idx < _tah_len_{lid}_{s}, 1)) {{");
        let _ = writeln!(out, "                  r{dst} = {prefix}_ta_hoist_load(_tah_dp_{lid}_{s}, _tah_tk_{lid}_{s}, _idx); _tah_hit = 1;");
        let _ = writeln!(out, "              }}");
        let _ = writeln!(out, "          }}");
        let _ = writeln!(out, "      }}");
        let _ = writeln!(out, "      if (__builtin_expect(!_tah_hit, 0)) {{");
        emit_get_by_val_generic(out, ctx, inst_idx, pc, dst, obj, key, live_after, !ctx.compact_ics);
        let _ = writeln!(out, "      }} }}");
        return;
    }
    // @ref LLP 0007.008#2-aot-inline-getbyval-cell_array--1-arg-stringprototypeindexofincludes — inline dense CELL_ARRAY GetByVal probe
    emit_get_by_val_generic(out, ctx, inst_idx, pc, dst, obj, key, live_after, true);
}

#[allow(clippy::too_many_arguments)]
fn emit_get_by_val_generic(
    out: &mut String,
    ctx: &EmitCtx<'_>,
    inst_idx: usize,
    pc: usize,
    dst: u8,
    obj: u8,
    key: u8,
    live_after: RegSet,
    inline_array: bool,
) {
    let _ = writeln!(out, "    {{ uint64_t _cr = ETAG_UNDEFINED;");
    let mut miss = format!("!{}_compact_get_by_val(vm, cage, r{obj}, r{key}, &_cr)", ctx.prefix);
    if inline_array {
        let key_is_num = if ctx.num_plan.is_num(inst_idx, key) { String::new() } else { format!(" & (r{key} < FIRST_TAG_BITS)") };
        let _ = writeln!(out, "      int _gbv_hit = 0;");
        let _ = writeln!(out, "      if (__builtin_expect(((r{obj} & PTAG_MASK) == PTAG_OBJECT){key_is_num}, 1)) {{");
        let _ = writeln!(out, "          const uint8_t *_o = cage + (uint32_t)r{obj}; uint64_t _oh; memcpy(&_oh, _o, 8); double _kd = u64_to_f64(r{key});");
        let _ = writeln!(out, "          if (__builtin_expect(_kd >= 0.0 && _kd <= 2147483647.0, 1)) {{ uint32_t _idx = (uint32_t)(int32_t)_kd; if (__builtin_expect((double)(int32_t)_idx == _kd, 1)) {{");
        emit_dense_array_load(out);
        let _ = writeln!(out, "          }} }}");
        let _ = writeln!(out, "      }}");
        miss = format!("!_gbv_hit && {miss}");
    }
    let _ = write!(out, "      if (__builtin_expect({miss}, 0)) {{ ");
    ctx.spill_regs(out, ctx.fa.live_in[inst_idx]);
    emit_proxy_read(out, ctx, pc, obj);
    let site = call_site(pc, ctx.fa.insts[inst_idx].len, dst, 0);
    let _ = write!(out, " int32_t _cst = ibex_aot_get_by_val_slow(vm, fp, r{obj}, r{key}, {site}, &_cr); ");
    ctx.check_call(out, inst_idx, pc, live_after);
    let _ = writeln!(out, " }} r{dst} = _cr; }}");
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_put_by_val(
    out: &mut String,
    ctx: &EmitCtx<'_>,
    inst_idx: usize,
    pc: usize,
    obj: u8,
    key: u8,
    val: u8,
    live_after: RegSet,
) {
    if let Some((lid, s)) = ctx.ta_plan.sites[inst_idx] {
        let prefix = ctx.prefix;
        let ok_bit = 1u32 << (s * 2);
        let tried_bit = 1u32 << (s * 2 + 1);
        let key_ok = if ctx.num_plan.is_num(inst_idx, key) {
            "1".to_owned()
        } else {
            format!("r{key} < FIRST_TAG_BITS")
        };
        let val_ok = if ctx.num_plan.is_num(inst_idx, val) {
            "1".to_owned()
        } else {
            format!("r{val} < FIRST_TAG_BITS")
        };
        let _ = writeln!(out, "    {{ int _tah_hit = 0;");
        let _ = writeln!(out, "      if (__builtin_expect((_tah_ok_{lid} & {tried_bit}u) == 0u, 0)) {{");
        let _ = writeln!(out, "          _tah_ok_{lid} |= {tried_bit}u;");
        let _ = writeln!(out, "          if ({prefix}_ta_hoist_resolve(vm, cage, r{obj}, 1, &_tah_dp_{lid}_{s}, &_tah_len_{lid}_{s}, &_tah_tk_{lid}_{s})) _tah_ok_{lid} |= {ok_bit}u;");
        let _ = writeln!(out, "      }}");
        let _ = writeln!(out, "      if (__builtin_expect((_tah_ok_{lid} & {ok_bit}u) != 0u && ({key_ok}) && ({val_ok}), 1)) {{");
        let _ = writeln!(out, "          double _kd = u64_to_f64(r{key});");
        let _ = writeln!(out, "          if (__builtin_expect(_kd >= 0.0 && _kd <= 2147483647.0, 1)) {{");
        let _ = writeln!(out, "              int32_t _si = (int32_t)_kd; uint32_t _idx = (uint32_t)_si;");
        let _ = writeln!(out, "              if (__builtin_expect((double)_si == _kd && _idx < _tah_len_{lid}_{s}, 1)) {{");
        let _ = writeln!(out, "                  {prefix}_ta_hoist_store(_tah_dp_{lid}_{s}, _tah_tk_{lid}_{s}, _idx, u64_to_f64(r{val})); _tah_hit = 1;");
        let _ = writeln!(out, "              }}");
        let _ = writeln!(out, "          }}");
        let _ = writeln!(out, "      }}");
        let _ = writeln!(out, "      if (__builtin_expect(!_tah_hit, 0)) {{");
        let _ = write!(out, "          if (__builtin_expect(!{prefix}_compact_put_by_val(vm, cage, r{obj}, r{key}, r{val}), 0)) {{ ");
        ctx.spill(out, live_after, pc);
        let _ = write!(out, " (void)ibex_slow_put_by_val(vm, r{obj}, r{key}, r{val}); ");
        ctx.check_slow(out, inst_idx, pc, live_after);
        let _ = writeln!(out, " }}");
        let _ = writeln!(out, "      }} }}");
        return;
    }
    let mut miss = format!("!{}_compact_put_by_val(vm, cage, r{obj}, r{key}, r{val})", ctx.prefix);
    let _ = writeln!(out, "    {{ int _hit = 0;");
    if !ctx.compact_ics {
        let _ = writeln!(out, "      if (__builtin_expect(((r{obj} & PTAG_MASK) == PTAG_OBJECT) & (r{key} < FIRST_TAG_BITS), 1)) {{");
        let _ = writeln!(out, "          uint64_t _oh; memcpy(&_oh, cage + (uint32_t)r{obj}, 8); double _kd = u64_to_f64(r{key});");
        let _ = writeln!(out, "          if (__builtin_expect(((uint32_t)_oh & (0xffu | FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) == CELL_ARRAY && _kd >= 0.0 && _kd <= 2147483647.0, 1)) {{");
        let _ = writeln!(out, "              uint32_t _idx = (uint32_t)(int32_t)_kd, _ek = (uint32_t)_oh >> 16, _st, _sl; memcpy(&_st, cage + (uint32_t)r{obj} + 12, 4); memcpy(&_sl, cage + _st + 8, 4);");
        let _ = writeln!(out, "              if (__builtin_expect((double)(int32_t)_idx == _kd && _idx < (uint32_t)(_oh >> 32) && _st != 0u && _idx < _sl, 1)) {{");
        let _ = writeln!(out, "                  if (_ek == 0u && r{val} < FIRST_TAG_BITS) {{ memcpy(cage + _st + 16 + (size_t)_idx * 8u, &r{val}, 8); _hit = 1; }}");
        let _ = writeln!(out, "                  else if (_ek == 1u) _hit = ibex_aot_store_slot(vm, cage, _st, 16u + _idx * 4u, r{val});");
        let _ = writeln!(out, "              }}");
        let _ = writeln!(out, "          }}");
        let _ = writeln!(out, "      }}");
        miss = format!("!_hit && {miss}");
    }
    let _ = write!(out, "      if (__builtin_expect({miss}, 0)) {{ ");
    ctx.slow_assign(out, inst_idx, pc, live_after, &format!("(void)ibex_slow_put_by_val(vm, r{obj}, r{key}, r{val});"), "");
    let _ = writeln!(out, " }} }}");
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_array_push(
    out: &mut String,
    ctx: &EmitCtx<'_>,
    inst_idx: usize,
    pc: usize,
    arr: u8,
    val: u8,
    live_after: RegSet,
) {
    let _ = write!(out, "    if (__builtin_expect(!ibex_aot_try_array_push(vm, cage, r{arr}, r{val}), 0)) {{ ");
    ctx.slow_assign(out, inst_idx, pc, live_after, &format!("(void)ibex_slow_array_push(vm, r{arr}, r{val});"), "");
    let _ = writeln!(out, " }}");
}

/// @ref LLP 0004#proxy-reads — publish live inputs and fuel before
/// calling this. A transfer must materialize any deferred captures.
pub(crate) fn emit_proxy_read(out: &mut String, ctx: &EmitCtx<'_>, pc: usize, obj: u8) {
    let _ = write!(out, " AOT_PROXY_READ(r{obj}, {pc}u, ");
    crate::lazy_captures::store_all(out, ctx.lazy);
    out.push_str("); ");
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_get_by_idx(
    out: &mut String,
    ctx: &EmitCtx<'_>,
    inst_idx: usize,
    pc: usize,
    dst: u8,
    obj: u8,
    idx: u16,
    live_after: RegSet,
) {
    let _ = writeln!(out, "    {{ uint64_t _cr = ETAG_UNDEFINED; uint32_t _idx = {idx}u; int _gbv_hit = 0;");
    let _ = writeln!(out, "      if (__builtin_expect((r{obj} & PTAG_MASK) == PTAG_OBJECT, 1)) {{ const uint8_t *_o = cage + (uint32_t)r{obj}; uint64_t _oh; memcpy(&_oh, _o, 8);");
    emit_dense_array_load(out);
    let _ = write!(out, "      }}\n      if (__builtin_expect(!_gbv_hit, 0)) {{ ");
    ctx.spill(out, ctx.fa.live_in[inst_idx], pc);
    emit_proxy_read(out, ctx, pc, obj);
    let _ = write!(out, " _cr = ibex_slow_get_by_val(vm, r{obj}, f64_to_u64({idx}.0)); ");
    ctx.check_slow(out, inst_idx, pc, live_after);
    let _ = writeln!(out, " }} r{dst} = _cr; }}");
}
