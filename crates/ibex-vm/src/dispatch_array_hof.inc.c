extern int32_t ibex_dispatch_enter(
    VmState *vm,
    const uint8_t *ip,
    uint64_t *regs,
    uint8_t *cage,
    Pic4 *ics,
    uint32_t budget
);

extern _Bool ibex_array_hof_allowed(VmState *vm, uint32_t bid, uint32_t len);
extern uint64_t ibex_slow_array_hof_result(VmState *vm, uint32_t bid, uint32_t len);
extern void ibex_slow_array_hof_charge(VmState *vm);

/*
 * Shared dense-array HOF trampoline for Array.prototype.{map(39), filter(40),
 * reduce(41), forEach(42), some(43), every(44), find(45), findIndex(276), findLast(277)}.
 * Eliminates per-element Rust FFI + enter_closure_inner crossings while preserving
 * exact GC rooting (via holder CallFrame `hfp = fp + 1`), exception unwinding,
 * mid-loop mutation fallback (via ibex_slow_in / ibex_slow_get_by_val), and AOT calls.
 *
 * Returns: 0 = bail before running any callback, 1 = completed, 2 = threw/OOM/budget.
 */
int ibex_try_array_hof_fast(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    const uint8_t *ret_ip,
    uint32_t nbid,
    uint64_t arr_v,
    const uint64_t *args,
    uint32_t argc,
    uint32_t *io_budget,
    uint64_t *out_res
) {
    if (__builtin_expect(vm->gc_stress != 0u
        || vm->fuel_remaining_u64 != UINT64_MAX
        || argc < 1u
        || vm->array_push_clean_epoch != vm->proto_epoch
        || (arr_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;

    int needs_out = (nbid == BID_ARRAY_MAP || nbid == BID_ARRAY_FILTER);
    if (needs_out) {
        if (__builtin_expect(vm->array_ctor_slot >= 256u, 0)) return 0;
        const uint8_t *ap_cell = cage + vm->array_proto;
        uint32_t ap_meta; memcpy(&ap_meta, ap_cell, 4);
        uint64_t live_ctor_v;
        if (__builtin_expect(!inline_read_own_slot(cage, ap_cell, ap_meta >> 16, vm->array_ctor_slot, &live_ctor_v)
            || live_ctor_v != (PTAG_OBJECT | (uint64_t)vm->array_ctor), 0)) return 0;
    }

    const uint8_t *a0 = cage + (uint32_t)arr_v;
    uint64_t ahdr; memcpy(&ahdr, a0, 8);
    uint32_t ameta = (uint32_t)ahdr, len = (uint32_t)(ahdr >> 32);
    uint32_t ek = ameta >> 16;
    uint32_t aproto, ast_off, aprops;
    memcpy(&aproto, a0 + 8, 4);
    memcpy(&ast_off, a0 + 12, 4);
    memcpy(&aprops, a0 + 16, 4);
    if (__builtin_expect((ameta & (0xffu | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY
        || aprops != 0u || aproto != vm->array_proto, 0)) return 0;
    /* splice can leave a fully populated listener list tagged HoleyValues.
     * Only admit backed slots. A missing value still goes through Get below. */
    if (ek > 1u) {
        if (nbid != BID_ARRAY_FIND_INDEX || ek != 2u || !ast_off) return 0;
        uint32_t stored;
        memcpy(&stored, cage + ast_off + OFF_SVA_LEN, 4);
        if (len > stored) return 0;
    }

    uint64_t cb_v = args[0];
    if (__builtin_expect((cb_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    const uint8_t *cl = cage + (uint32_t)cb_v;
    uint64_t cw0; memcpy(&cw0, cl, 8);
    uint8_t ckind = (uint8_t)cw0;
    /* Empty-array zero-callback fast paths BEFORE requiring verified cfm->code! */
    if (len == 0u) {
        if (ckind != CELL_CLOSURE && ckind != CELL_NATIVE_FN) return 0;
        if (nbid == BID_ARRAY_REDUCE) {
            if (argc < 2u) return 0; /* throws TypeError in Rust */
            *out_res = args[1];
            return 1;
        }
        if (nbid == BID_ARRAY_FIND_INDEX) { *out_res = f64_to_u64(-1.0); return 1; }
        if (nbid == BID_ARRAY_FOR_EACH || nbid == BID_ARRAY_FIND || nbid == BID_ARRAY_FIND_LAST) { *out_res = ETAG_UNDEFINED; return 1; }
        if (nbid == BID_ARRAY_SOME) { *out_res = ETAG_FALSE; return 1; }
        if (nbid == BID_ARRAY_EVERY) { *out_res = ETAG_TRUE; return 1; }
        /* map / filter -> empty array */
        if (vm->nursery_ptr + 56u > vm->nursery_end) return 0;
        uint32_t sva_off = vm->nursery_ptr, off = sva_off + 32u;
        vm->nursery_ptr = off + 24u;
        uint8_t *sva = cage + sva_off, *ar = cage + off;
        uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | (4ull << 32), sw1 = 0ull;
        uint64_t se = (uint64_t)SV_EMPTY | ((uint64_t)SV_EMPTY << 32);
        memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8); memcpy(sva + 16, &se, 8); memcpy(sva + 24, &se, 8);
        uint64_t w0 = (uint64_t)(CELL_ARRAY | (1u << 16));
        uint64_t w1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32);
        uint64_t w2 = (uint64_t)vm->empty_shape_id << 32;
        memcpy(ar, &w0, 8); memcpy(ar + 8, &w1, 8); memcpy(ar + 16, &w2, 8);
        *out_res = PTAG_OBJECT | (uint64_t)off;
        return 1;
    }
    if (__builtin_expect(ckind != CELL_CLOSURE, 0)) return 0;
    uint32_t cl_mod; memcpy(&cl_mod, cl + 20, 4);
    uint32_t cfid = (uint32_t)(cw0 >> 32);
    if (__builtin_expect(cl_mod != vm->cur_module_id || cfid >= vm->num_funcs, 0)) return 0;
    FuncExecMeta *cfm = &vm->funcs[cfid];
    if (__builtin_expect(cfm->code == NULL
        || (cfm->flags & FUNC_FLAG_CLASS_CTOR) != 0u
        || (cfm->aot_fn != NULL && vm->aot_depth >= IBEX_AOT_MAX_DEPTH), 0)) return 0;

    /* @ref LLP 0031.002#loop — host checks and allocation limits precede callbacks. */
    if ((len > 256u || nbid == BID_ARRAY_FIND_INDEX) && !ibex_array_hof_allowed(vm, nbid, len)) return 0;
    int visits_holes = nbid == BID_ARRAY_FIND || nbid == BID_ARRAY_FIND_INDEX || nbid == BID_ARRAY_FIND_LAST;
    uint32_t start_i = 0u;
    uint64_t init_out_acc = ETAG_UNDEFINED;
    if (nbid == BID_ARRAY_REDUCE) {
        if (argc >= 2u) {
            init_out_acc = args[1];
        } else {
            /* Extract dense element 0 as initial accumulator; bail if hole/missing. */
            if (ast_off == 0u) return 0;
            uint32_t st_len; memcpy(&st_len, cage + ast_off + 8, 4);
            if (st_len == 0u) return 0;
            if (ek == 0u) {
                uint64_t u; memcpy(&u, cage + ast_off + 16, 8);
                init_out_acc = u;
            } else {
                uint32_t sv; memcpy(&sv, cage + ast_off + 16, 4);
                if (sv == SV_EMPTY) return 0;
                init_out_acc = unpack_sv(cage, sv);
            }
            start_i = 1u;
            if (len == 1u) { *out_res = init_out_acc; return 1; }
        }
    }

    uint32_t cb_argc = (nbid == BID_ARRAY_REDUCE) ? 4u : 3u;
    uint32_t cb_nregs = cfm->num_regs > cb_argc ? cfm->num_regs : cb_argc;
    if (__builtin_expect(fp + 2 >= vm->frames_end
        || (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) < 5u + (size_t)cb_nregs, 0)) return 0;

    if (needs_out && len <= 256u) {
        uint32_t cap = len < 4u ? 4u : len;
        uint32_t sva_sz = (16u + cap * 4u + 7u) & ~7u;
        if (__builtin_expect(vm->nursery_ptr + sva_sz + 24u > vm->nursery_end, 0)) return 0;
        uint32_t sva_off = vm->nursery_ptr, arr_off = sva_off + sva_sz;
        vm->nursery_ptr = arr_off + 24u;
        uint8_t *sva = cage + sva_off, *ar = cage + arr_off;
        uint32_t init_len = (nbid == BID_ARRAY_MAP) ? len : 0u;
        uint32_t out_ek = (nbid == BID_ARRAY_MAP) ? 2u : 1u; /* map starts HoleyValues, filter starts PackedValues */
        uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)cap << 32), sw1 = (uint64_t)init_len;
        memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8);
        uint32_t emp = SV_EMPTY;
        for (uint32_t _k = 0; _k < cap; _k++) memcpy(sva + 16 + (size_t)_k * 4u, &emp, 4);
        uint64_t aw0 = (uint64_t)(CELL_ARRAY | (out_ek << 16)) | ((uint64_t)init_len << 32);
        uint64_t aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32);
        uint64_t aw2 = (uint64_t)vm->empty_shape_id << 32;
        memcpy(ar, &aw0, 8); memcpy(ar + 8, &aw1, 8); memcpy(ar + 16, &aw2, 8);
        init_out_acc = PTAG_OBJECT | (uint64_t)arr_off;
    }

    uint64_t this_arg = (nbid == BID_ARRAY_REDUCE) ? ETAG_UNDEFINED : ((argc >= 2u) ? args[1] : ETAG_UNDEFINED);
    uint64_t *hregs = fp->regs + fp->num_regs;
    hregs[0] = arr_v;
    hregs[1] = cb_v;
    hregs[2] = this_arg;
    hregs[3] = init_out_acc;
    hregs[4] = ETAG_UNDEFINED;

    CallFrame *hfp = fp + 1;
    hfp->saved_ip = NULL;
    hfp->saved_regs = NULL;
    hfp->saved_ics = NULL;
    hfp->regs = hregs;
    hfp->closure = fp->closure;
    hfp->this_val = fp->this_val;
    hfp->fn_id = fp->fn_id;
    hfp->num_regs = 5u;
    hfp->dst_reg = 0u;
    hfp->call_len = 0u;
    hfp->argc = 0u;
    hfp->mod_id = fp->mod_id;

    CallFrame *cb_fp = hfp + 1;
    uint64_t *cb_regs = hregs + 5;
    CallFrame *prev_entry_fp = vm->entry_fp;
    const uint8_t *prev_cur_ip = vm->cur_ip;
    uint32_t budget = *io_budget;
    uint32_t out_len = 0u;
    int out_all_filled = 1;
    uint64_t final_res = ETAG_UNDEFINED;
    int have_early = 0;

    /* Allocation can collect. Publish the holder first and never restart from here. */
    if (needs_out && len > 256u) {
        vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
        hregs[3] = ibex_slow_array_hof_result(vm, nbid, len);
        budget = vm->fuel_budget_left;
        if (__builtin_expect(vm->status != DISPATCH_OK, 0)) goto L_hof_err;
    }

    int rev = (nbid == BID_ARRAY_FIND_LAST);
    for (uint32_t step_i = start_i; step_i < len; step_i++) {
        uint32_t i = rev ? (len - 1u - step_i) : step_i;
        /* Match Vm::charge_array_callback_step, including the seed and skipped holes. */
        if (__builtin_expect((step_i & 1023u) == 1023u, 0)) {
            vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
            ibex_slow_array_hof_charge(vm);
            budget = vm->fuel_budget_left;
            if (__builtin_expect(vm->status != DISPATCH_OK, 0)) goto L_hof_err;
        }
        uint64_t cur_arr = hregs[0];
        const uint8_t *ao = cage + (uint32_t)cur_arr;
        uint64_t chdr; memcpy(&chdr, ao, 8);
        uint32_t cmeta = (uint32_t)chdr, clen = (uint32_t)(chdr >> 32), cek = cmeta >> 16;
        uint32_t cproto, cst_off, cprops;
        memcpy(&cproto, ao + 8, 4); memcpy(&cst_off, ao + 12, 4); memcpy(&cprops, ao + 16, 4);
        int got_fast = 0;
        uint64_t elem = ETAG_UNDEFINED;
        if (__builtin_expect((cmeta & (0xffu | FLAG_ARRAY_HAS_INDEX_PROPS)) == CELL_ARRAY
            && cek <= 2u && cprops == 0u && cproto == vm->array_proto && cst_off != 0u && i < clen, 1)) {
            uint32_t st_len; memcpy(&st_len, cage + cst_off + 8, 4);
            if (__builtin_expect(i < st_len, 1)) {
                if (cek == 0u) {
                    memcpy(&elem, cage + cst_off + 16 + (size_t)i * 8u, 8);
                    got_fast = 1;
                } else {
                    uint32_t sv; memcpy(&sv, cage + cst_off + 16 + (size_t)i * 4u, 4);
                    if (__builtin_expect(sv != SV_EMPTY, 1)) {
                        elem = unpack_sv(cage, sv);
                        got_fast = 1;
                    }
                }
            }
        }
        if (__builtin_expect(!got_fast, 0)) {
            uint64_t idx_v = f64_to_u64((double)i);
            if (visits_holes) {
                vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                elem = ibex_slow_get_by_val(vm, hregs[0], idx_v);
                budget = vm->fuel_budget_left;
                if (__builtin_expect(vm->status != DISPATCH_OK, 0)) goto L_hof_err;
            } else {
                vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                uint32_t has = ibex_slow_in(vm, idx_v, hregs[0]);
                budget = vm->fuel_budget_left;
                if (__builtin_expect(vm->status != DISPATCH_OK, 0)) goto L_hof_err;
                if (!has) {
                    out_all_filled = 0;
                    continue;
                }
                vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                elem = ibex_slow_get_by_val(vm, hregs[0], idx_v);
                budget = vm->fuel_budget_left;
                if (__builtin_expect(vm->status != DISPATCH_OK, 0)) goto L_hof_err;
            }
        }
        hregs[4] = elem;

        if (nbid == BID_ARRAY_REDUCE) {
            cb_regs[0] = hregs[3];
            cb_regs[1] = elem;
            cb_regs[2] = f64_to_u64((double)i);
            cb_regs[3] = hregs[0];
        } else {
            cb_regs[0] = elem;
            cb_regs[1] = f64_to_u64((double)i);
            cb_regs[2] = hregs[0];
        }
        if (cb_nregs > cb_argc) fill_undef_regs(cb_regs, cb_argc, cb_nregs);

        cb_fp->saved_ip = NULL;
        cb_fp->saved_regs = NULL;
        cb_fp->saved_ics = NULL;
        cb_fp->regs = cb_regs;
        cb_fp->closure = hregs[1];
        cb_fp->this_val = hregs[2];
        cb_fp->fn_id = cfid;
        cb_fp->num_regs = (uint16_t)cb_nregs;
        cb_fp->dst_reg = 0u;
        cb_fp->call_len = 0u;
        cb_fp->argc = cb_argc;
        cb_fp->mod_id = vm->cur_module_id;

        vm->fp = cb_fp;
        vm->entry_fp = cb_fp;
        vm->cur_ip = cfm->code;
        vm->status = DISPATCH_OK;
        uint64_t cb_res = ETAG_UNDEFINED;
        int32_t st;
        if (cfm->aot_fn != NULL) {
            vm->aot_depth++;
            vm->fuel_budget_left = budget;
            st = cfm->aot_fn(vm, cb_fp, &cb_res);
            vm->aot_depth--;
            budget = vm->fuel_budget_left;
#ifdef IBEX_JIT
        } else if (vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
            IbexAotFn jf = vm->jit_fns[cfid];
            if (jf == NULL && vm->jit_hotness != NULL) {
                uint16_t hc = vm->jit_hotness[cfid];
                if (hc != 0xffffu && --vm->jit_hotness[cfid] == 0u) {
                    /* @ref LLP 0031.002#loop — the hook can collect. Keep the callback
                     * and its holder in the live frame range through the hook. */
                    vm->fuel_budget_left = budget;
                    jf = ibex_slow_jit_compile(vm, cfid);
                    cage = vm->cage_base;
                    budget = vm->fuel_budget_left;
                }
            }
            if (jf != NULL) {
                vm->jit_depth++;
                vm->fuel_budget_left = budget;
                st = jf(vm, cb_fp, &cb_res);
                vm->jit_depth--;
                budget = vm->fuel_budget_left;
            } else {
                st = ibex_dispatch_enter(vm, cfm->code, cb_regs, cage, cfm->ics, budget);
                cb_res = vm->return_val;
                budget = vm->fuel_budget_left;
            }
#endif
        } else {
            st = ibex_dispatch_enter(vm, cfm->code, cb_regs, cage, cfm->ics, budget);
            cb_res = vm->return_val;
            budget = vm->fuel_budget_left;
        }
        if (__builtin_expect(st != DISPATCH_OK, 0)) {
            vm->status = st;
            goto L_hof_err;
        }

        if (nbid == BID_ARRAY_REDUCE) {
            hregs[3] = cb_res;
        } else if (nbid == BID_ARRAY_MAP) {
            uint32_t sv;
            if (__builtin_expect(!try_pack_sv_fast(vm, cage, cb_res, &sv), 0)) {
                vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                sv = ibex_slow_box_double(vm, u64_to_f64(cb_res));
                budget = vm->fuel_budget_left;
                if (__builtin_expect(vm->status != DISPATCH_OK, 0)) goto L_hof_err;
            }
            uint32_t out_off = (uint32_t)hregs[3], ost_off;
            memcpy(&ost_off, cage + out_off + 12, 4);
            memcpy(cage + ost_off + 16 + (size_t)i * 4u, &sv, 4);
            check_write_barrier(vm, cage, ost_off, sv);
        } else if (nbid == BID_ARRAY_FILTER) {
            if (inline_truthy(vm, cage, cb_res)) {
                /* @ref LLP 0031.003#growth — Rust owns the entire append at capacity.
                 * Read capacity through the live holder, never across a collection. */
                uint32_t backing, cap;
                memcpy(&backing, cage + (uint32_t)hregs[3] + OFF_ARR_STORAGE, 4);
                memcpy(&cap, cage + backing + OFF_HDR_EXTRA, 4);
                if (__builtin_expect(out_len == cap, 0)) {
                    vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                    ibex_slow_array_push(vm, hregs[3], hregs[4]);
                    budget = vm->fuel_budget_left;
                    if (__builtin_expect(vm->status != DISPATCH_OK, 0)) goto L_hof_err;
                    out_len++;
                    continue;
                }
                uint64_t ev = hregs[4];
                uint32_t sv;
                if (__builtin_expect(!try_pack_sv_fast(vm, cage, ev, &sv), 0)) {
                    vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                    sv = ibex_slow_box_double(vm, u64_to_f64(ev));
                    budget = vm->fuel_budget_left;
                    if (__builtin_expect(vm->status != DISPATCH_OK, 0)) goto L_hof_err;
                }
                uint32_t out_off = (uint32_t)hregs[3], ost_off;
                memcpy(&ost_off, cage + out_off + 12, 4);
                memcpy(cage + ost_off + 16 + (size_t)out_len * 4u, &sv, 4);
                out_len++;
                memcpy(cage + ost_off + 8, &out_len, 4);
                memcpy(cage + out_off + 4, &out_len, 4);
                check_write_barrier(vm, cage, ost_off, sv);
            }
        } else if (nbid == BID_ARRAY_SOME) {
            if (inline_truthy(vm, cage, cb_res)) { final_res = ETAG_TRUE; have_early = 1; break; }
        } else if (nbid == BID_ARRAY_EVERY) {
            if (!inline_truthy(vm, cage, cb_res)) { final_res = ETAG_FALSE; have_early = 1; break; }
        } else if (visits_holes && inline_truthy(vm, cage, cb_res)) {
            final_res = nbid == BID_ARRAY_FIND_INDEX ? f64_to_u64((double)i) : hregs[4];
            have_early = 1;
            break;
        }
    }

    if (nbid == BID_ARRAY_MAP && out_all_filled) {
        uint32_t out_off = (uint32_t)hregs[3], om;
        memcpy(&om, cage + out_off, 4);
        om = (om & 0x0000ffffu) | (1u << 16);
        memcpy(cage + out_off, &om, 4);
    }

    vm->entry_fp = prev_entry_fp;
    vm->fp = fp;
    vm->cur_ip = prev_cur_ip;
    *io_budget = budget;
    if (have_early) {
        *out_res = final_res;
    } else if (nbid == BID_ARRAY_MAP || nbid == BID_ARRAY_FILTER || nbid == BID_ARRAY_REDUCE) {
        *out_res = hregs[3];
    } else if (nbid == BID_ARRAY_SOME) {
        *out_res = ETAG_FALSE;
    } else if (nbid == BID_ARRAY_EVERY) {
        *out_res = ETAG_TRUE;
    } else {
        *out_res = nbid == BID_ARRAY_FIND_INDEX ? f64_to_u64(-1.0) : ETAG_UNDEFINED;
    }
    return 1;

L_hof_err:
    vm->entry_fp = prev_entry_fp;
    vm->fp = fp;
    vm->cur_ip = prev_cur_ip;
    *io_budget = budget;
    return 2;
}
