/* Dispatch body shared by all interpreter entries in dispatch.c. */
    CallFrame *fp = vm->fp;
#if defined(IBEX_JIT) && defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
    FuncExecMeta *frame_meta;
    uint32_t frame_id, frame_size, frame_argc;
    uint64_t *frame_regs;
    const uint8_t *frame_code;
#endif
#if defined(__aarch64__) && !defined(IBEX_JIT)
    NumericMemo numeric = {0};
    DistancePlan distance_plan = {0};
    PrefixPlan prefix_plan = {0};
#endif
#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
    KeyFilterPlan filter_plan = {0};
#endif
    uint32_t slow_fn_id = 0u, slow_argc = 0u;
    uint64_t slow_callee = ETAG_UNDEFINED, slow_this = ETAG_UNDEFINED;
    uint64_t slow_abuf[3];
    const uint64_t *slow_args = NULL;
    const uint8_t *slow_ret_ip = NULL, *slow_aot_code = NULL;
    uint8_t slow_dst = 0u;
    IbexAotFn slow_aot_fn = NULL;
    CallFrame *slow_aot_nxt = NULL;
#ifdef IBEX_FAST_NUMERIC_STEPS
    DispatchCache cache = {0};
#endif
    uint32_t sh_u32 = 0u;
    uint8_t sh_u8 = 0u;
    int32_t sh_rel = 0;
    const uint8_t *sh_next = NULL;
#if defined(IBEX_JIT) && defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
    /* @ref LLP 0032.002#2.1 — the prepared call published its throwing PC. */
    if (__builtin_expect(ip == NULL, 0)) goto L_handle_throw;
#endif
#ifdef IBEX_DIRECT_DISPATCH
    /* @ref LLP 0001#3.4 — the ordinary table also names exact miss
     * continuations. A missing map stays ordinary for the whole entry. */
    DISPATCH_TABLE(targets);
    static void *const records[256] = {
        [OP_LOAD_STR8] = &&L_observe,
#ifdef IBEX_FAST_NUMERIC_STEPS
        [OP_LOAD_STR16] = &&L_observe,
        [OP_ADD] = &&L_observe,
#endif
        [OP_GET_GLOBAL_BY_ID8] = &&L_observe,
#define FRAME_TARGET(name_, label_, kind_) [OP_##name_] = &&L_record_##name_,
        FOREACH_FRAME_TEMPLATE(FRAME_TARGET)
#undef FRAME_TARGET
    };
    static void *const native_actions[ACTION_COUNT] = {
#define NATIVE_TARGET(op_, id_, kind_) &&L_action_##op_##_##id_,
        FOREACH_NATIVE_ACTION(NATIVE_TARGET)
#undef NATIVE_TARGET
#define FIXED_TARGET(op_, id_, shape_, kind_, arity_) &&L_fixed_##op_##_##id_,
        FOREACH_FIXED_ACTION(FIXED_TARGET)
#undef FIXED_TARGET
    };
    /* @ref LLP 0001#3.4 — nested calls may reuse this module's binding.
     * Keep checking the entry span. Stress entries retain the Rust check. */
    uintptr_t bias = (uintptr_t)ip - vm->dispatch_window.start < vm->dispatch_window.len
            && !vm->gc_stress ? vm->dispatch_window.bias
            : dispatch_bias(vm, records, &&L_observe, targets, ip);
    Arm64Table jt = { bias, 1 };
    if (!jt.base) return ibex_dispatch_ordinary(vm, ip, regs, cage, ics, budget);
    goto *hot_target(jt, ip);
#elif defined(IBEX_ORDINARY_ENTRY)
    DISPATCH_TABLE(targets);
    Arm64Table jt = { (uintptr_t)targets, 0 };
    goto *targets[*ip];
#elif !defined(IBEX_PORTABLE_SWITCH)
    DISPATCH_TABLE(jt);
    goto *jt[*ip];
#else
    dispatch_top:
    for (;;) {
        switch (*ip) {
#endif

#include "dispatch_arith.inc.c"
#include "dispatch_obj.inc.c"
#include "dispatch_call.inc.c"

#ifndef IBEX_PORTABLE_SWITCH
    L_bad:
#else
    default:
#endif
        vm->fp = fp;
        vm->status = DISPATCH_VERIFY_ERR;
        return DISPATCH_VERIFY_ERR;

#ifdef IBEX_PORTABLE_SWITCH
        }
    }
#endif

#include "dispatch_shared.inc.c"

L_handle_throw: {
    const uint8_t *_hip = ibex_slow_throw(vm, vm->exception);
    if (!_hip) return vm->status;
    fp = vm->fp; regs = fp->regs; ics = vm->funcs[fp->fn_id].ics; cage = vm->cage_base;
    budget = vm->fuel_budget_left;
    if (__builtin_expect(budget == 0u || --budget == 0u, 0)) { REFILL_BUDGET_AT(_hip); }
    NEXT_AT(_hip);
}
L_refill_budget: {
    /* @ref LLP 0005.004#1-zero-abi-change-vm-hooks-cratesibex-vm — cold cur_ip publication at slice refill */
    vm->fp = fp; vm->cur_ip = ip; budget = ibex_slow_budget(vm);
    if (__builtin_expect(budget == 0u, 0)) {
        vm->paused_regs = regs; vm->paused_ics = ics; vm->fuel_budget_left = 0u;
        return vm->status;
    }
#ifdef IBEX_JIT
    /* @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — same-frame OSR hook */
    if (__builtin_expect(vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH && (int32_t)fp->mod_id >= 0, 0)) {
        const uint8_t *fcode = vm->funcs[fp->fn_id].code;
        /* A loop with one call and one backedge can hit PC 0 on every even
           slice. Shift only a missed entry sample by one tick. Leave the last
           finite slice (including overdraw) alone and refund any withheld tick. */
        if (ip == fcode && budget > 1u && vm->fuel_remaining_u64 != 0u) {
            --budget;
            --vm->fuel_slice_granted;
            if (vm->fuel_remaining_u64 != UINT64_MAX) ++vm->fuel_remaining_u64;
        }
        if (fcode != NULL && ip > fcode) {
            IbexAotFn osr_fn = ibex_slow_jit_osr(vm, fp, (uint32_t)(ip - fcode));
            if (osr_fn != NULL) {
                vm->fp = fp; vm->fuel_budget_left = budget; vm->jit_depth++;
                uint64_t osr_ret = ETAG_UNDEFINED;
                int32_t ost = osr_fn(vm, fp, &osr_ret);
                vm->jit_depth--;
                if (__builtin_expect(ost == DISPATCH_BUDGET, 0)) return DISPATCH_BUDGET;
                cage = vm->cage_base; budget = vm->fuel_budget_left;
                if (__builtin_expect(ost == DISPATCH_OK, 1)) {
                    /* Same-frame OSR return tail (non-ctor `(int32_t)fp->mod_id >= 0` verified above). */
                    if (__builtin_expect(fp == vm->entry_fp, 0)) {
                        vm->fp = fp; vm->cur_ip = ip; vm->return_val = osr_ret; vm->fuel_budget_left = budget;
                        return DISPATCH_OK;
                    }
                    const uint8_t *onip = fp->saved_ip; uint64_t *opregs = fp->saved_regs; Pic4 *opics = fp->saved_ics;
                    opregs[fp->dst_reg] = osr_ret; fp--; regs = opregs; ics = opics;
                    NEXT_AT(onip);
                }
                if (ost == DISPATCH_THROW) HANDLE_THROW(vm->exception);
                return ost;
            }
        }
    }
#endif
    NEXT_AT(ip);
}
L_verify_and_retry: {
    PREP_SLOW();
    if (!ibex_slow_verify_fn(vm, slow_fn_id)) return vm->status;
    cage = vm->cage_base; NEXT_AT(ip);
}
L_call_getter_slow: {
    /* The unwinder needs the actual opcode width, including GetById8 and GetLength. */
#ifndef IBEX_INLINE_LEAF_GETTERS
    TRY_CALL_CLOSURE(slow_callee, slow_this, slow_ret_ip, slow_dst, slow_ret_ip - ip, 0u, 0, {});
#else
    TRY_CALL_CLOSURE(slow_callee, slow_this, slow_ret_ip, slow_dst, slow_ret_ip - ip, 0u, 0, {
        uint64_t value;
        if (budget > 1u && _fm->aot_fn == NULL && !vm->gc_stress
            && try_leaf_getter(cage, slow_callee, slow_this, IBEX_GETTER_SOURCE(_fm, _code), &value)) {
            --budget;
            regs[slow_dst] = value;
            NEXT_AT(slow_ret_ip);
        }
    });
#endif
    /* @ref LLP 0007.010#2-nursery-direct-jsonparse-native-getter-pics-and-zero-alloc-url_parser — dispatch NativeFn getters directly on PIC hit */
    if (__builtin_expect((slow_callee & PTAG_MASK) == PTAG_OBJECT, 1)) {
        uint32_t gmeta; memcpy(&gmeta, cage + (uint32_t)slow_callee, 4);
        if (__builtin_expect((gmeta & 0xffu) == CELL_NATIVE_FN, 1)) {
            slow_args = NULL; slow_argc = 0u;
            goto L_call_native_slow;
        }
    }
    PREP_SLOW(); vm->fuel_budget_left = budget;
    if (*ip == OP_GET_LENGTH) {
        uint64_t len = ibex_slow_get_length(vm, slow_this);
        CHECK_SLOW_STATUS();
        regs[slow_dst] = len;
        NEXT_AT(slow_ret_ip);
    }
    uint16_t gatom = (*ip == OP_GET_BY_ID8) ? (uint16_t)ip[3] : rd_u16(ip + 3);
    uint8_t gic = (*ip == OP_GET_BY_ID8) ? ip[4] : ip[5];
    uint64_t gr = ibex_slow_get_by_id(vm, slow_this, gatom, &ics[gic]);
    budget = vm->fuel_budget_left; CHECK_SLOW_STATUS();
    regs[slow_dst] = gr;
    NEXT_AT(slow_ret_ip);
}
L_call_setter_slow: {
    if (!verify_forward_target(vm, slow_callee, fp, ip, budget)) return vm->status;
    /* @ref LLP 0007.020#21-dict-shape-op_put_by_id--op_get_by_id--createdataproperty571-dispatch_objincc-dispatch_collc-pic_cachers-builtinsrs — direct C frame push for closure setters */
    CallFrame *snxt = NULL; const uint8_t *scode = NULL;
    if (__builtin_expect(ibex_try_push_setter_frame(vm, cage, fp, regs, ics, slow_ret_ip, (uint8_t)(slow_ret_ip - ip), slow_callee, slow_this, slow_abuf[0], &snxt, &scode), 1)) {
        FuncExecMeta *sfm = &vm->funcs[snxt->fn_id];
        if (__builtin_expect(sfm->aot_fn != NULL, 0)) {
            slow_aot_fn = sfm->aot_fn; slow_aot_nxt = snxt; slow_aot_code = scode;
            goto L_call_aot_slow;
        }
        IBEX_JIT_MAYBE_CALL(snxt->fn_id, snxt, scode)
        fp = snxt; regs = snxt->regs; ics = sfm->ics;
        if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(scode); }
        NEXT_AT(scode);
    }
    PREP_SLOW(); vm->fuel_budget_left = budget;
    uint16_t satom = (*ip == OP_PUT_BY_ID8) ? (uint16_t)ip[3] : rd_u16(ip + 3);
    uint8_t sic = (*ip == OP_PUT_BY_ID8) ? ip[4] : ip[5];
    int32_t serr = ibex_slow_put_by_id(vm, slow_this, slow_abuf[0], satom, &ics[sic]);
    cage = vm->cage_base; budget = vm->fuel_budget_left;
    if (__builtin_expect(serr != 0, 0)) {
        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
        return vm->status;
    }
    NEXT_AT(slow_ret_ip);
}
L_call_proxy_get_slow: {
    if (!ibex_try_push_proxy_get_frame(vm, cage, fp, ics, slow_ret_ip, slow_dst,
            (uint8_t)slow_argc, slow_this, slow_callee)) {
        /* Nonnegative identifiers are module string indices. */
        int32_t name = *ip == OP_GET_BY_ID ? (int32_t)rd_u16(ip + 3)
            : *ip == OP_GET_BY_ID8 ? (int32_t)ip[3] : *ip == OP_GET_LENGTH ? -2 : -1;
        uint64_t call[5];
        PREP_SLOW();
        int ready = ibex_slow_begin_proxy_get(vm, slow_this, slow_callee, name, call);
        CHECK_SLOW_STATUS();
        if (!ready) { regs[slow_dst] = call[0]; NEXT_AT(slow_ret_ip); }
        uint32_t fn_id;
        memcpy(&fn_id, cage + (uint32_t)call[0] + 4, 4);
        uint32_t count = vm->funcs[fn_id].num_regs;
        push_proxy_get(fp, ics, slow_ret_ip, slow_dst, (uint8_t)slow_argc,
            fn_id, vm->cur_module_id, (count < 3u ? 3u : count) + 2u,
            call[0], call[1], call[2], call[3], call[4]);
    }
    ++fp;
    regs = fp->regs;
    const FuncExecMeta *fm = vm->funcs + fp->fn_id;
    ics = fm->ics;
    const uint8_t *entry = fm->code;
    if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(entry); }
    NEXT_AT(entry);
}
L_finish_proxy_get: {
    /* Pop before reporting an error. The caller catches at the original
     * property instruction, even after a pause or a nested get. */
    uint64_t target = regs[fp->num_regs - 2], key = regs[fp->num_regs - 1];
    const uint8_t *next = fp->saved_ip;
    ip = next - fp->call_len;
    uint8_t dst = fp->dst_reg;
    regs = fp->saved_regs; ics = fp->saved_ics; --fp;
    if (__builtin_expect(!proxy_get_unrestricted(cage + (uint32_t)target), 0)) {
        PREP_SLOW();
        slow_this = ibex_slow_finish_proxy_get(vm, target, key, slow_this);
        CHECK_SLOW_STATUS();
    }
    regs[dst] = slow_this;
    NEXT_AT(next);
}
L_call_proxy_set_slow: {
    uint32_t _tb = budget;
    int pk = ibex_try_proxy_set_fast(vm, cage, fp, slow_ret_ip, slow_this, slow_callee, slow_abuf[0], &_tb);
    budget = _tb;
    cage = vm->cage_base;
    if (__builtin_expect(pk == 1, 1)) {
        NEXT_AT(slow_ret_ip);
    } else if (pk == 2) {
        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
        return vm->status;
    }
    PREP_SLOW(); vm->fuel_budget_left = budget;
    int32_t pserr = (*ip == OP_PUT_BY_ID)
        ? ibex_slow_put_by_id(vm, slow_this, slow_abuf[0], rd_u16(ip + 3), &ics[ip[5]])
        : (*ip == OP_PUT_BY_ID8)
            ? ibex_slow_put_by_id(vm, slow_this, slow_abuf[0], (uint16_t)ip[3], &ics[ip[4]])
            : ibex_slow_put_by_val(vm, slow_this, slow_callee, slow_abuf[0]);
    cage = vm->cage_base; budget = vm->fuel_budget_left;
    if (__builtin_expect(pserr != 0, 0)) {
        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
        return vm->status;
    }
    NEXT_AT(slow_ret_ip);
}
L_call_native_slow: {
    if (__builtin_expect((slow_callee & PTAG_MASK) == PTAG_OBJECT, 1)) {
        const uint8_t *nf = cage + (uint32_t)slow_callee;
        uint64_t nhdr; memcpy(&nhdr, nf, 8);
        if (__builtin_expect(((uint32_t)nhdr & 0xffu) == CELL_NATIVE_FN, 1)) {
            uint32_t nbid = (uint32_t)(nhdr >> 32);
#ifdef IBEX_FAST_NUMERIC_STEPS
            /* @ref LLP 0007.016#2.5 — leave distinct string and BigInt
             * cells to the normal value comparison. */
            if (nbid == BID_OBJECT_IS && slow_argc == 2u &&
                inline_try_object_is(slow_args[0], slow_args[1], regs + slow_dst))
                NEXT_AT(slow_ret_ip);
#endif
            switch (nbid) {
            case BID_FUNCTION_CALL:
            case BID_FUNCTION_APPLY:
            case BID_REFLECT_APPLY:
                if (((nbid == BID_FUNCTION_CALL || nbid == BID_FUNCTION_APPLY) && (slow_this & PTAG_MASK) == PTAG_OBJECT)
                    || (nbid == BID_REFLECT_APPLY && slow_argc == 3u && (slow_args[0] & PTAG_MASK) == PTAG_OBJECT
                        && (slow_args[2] & PTAG_MASK) == PTAG_OBJECT)) {
                    /* @ref LLP 0007.019#22-c-closure-forwarding-for-reflectapply--functionapply--c-new-map--new-set-dispatchc-dispatch_callincc-dispatch_fast_w16c — C closure forwarding for call/apply/Reflect.apply */
                    uint64_t ftgt = (nbid == BID_REFLECT_APPLY) ? slow_args[0] : slow_this;
                    const uint64_t *fargs = (nbid == BID_REFLECT_APPLY) ? (slow_args + 1) : slow_args;
                    uint32_t fargc = (nbid == BID_REFLECT_APPLY) ? 2u : slow_argc;
                    CallFrame *fnxt = NULL; const uint8_t *fcode = NULL; uint64_t fres = ETAG_UNDEFINED;
                    if (!verify_forward_target(vm, ftgt, fp, ip, budget)) return vm->status;
                    int fk = ibex_try_fn_call_fast(vm, cage, fp, regs, ics, slow_ret_ip, slow_dst, ftgt, fargs, fargc, nbid != BID_FUNCTION_CALL, &fnxt, &fcode, &fres);
                    if (fk == 1) {
                        FuncExecMeta *ffm = &vm->funcs[fnxt->fn_id];
                        if (__builtin_expect(ffm->aot_fn != NULL, 0)) {
                            slow_aot_fn = ffm->aot_fn; slow_aot_nxt = fnxt; slow_aot_code = fcode;
                            goto L_call_aot_slow;
                        }
                        IBEX_JIT_MAYBE_CALL(fnxt->fn_id, fnxt, fcode)
                        fp = fnxt; regs = fnxt->regs; ics = ffm->ics;
                        if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(fcode); }
#ifdef IBEX_JIT
                        if (ffm->init_kind == INIT_SUPER_PREFIX && budget > 1u &&
                            init_super_prefix(vm, cage, ffm, fp)) {
                            --budget;
                            fcode += (uint8_t)ffm->init_data;
                        }
#endif
                        NEXT_AT(fcode);
                    } else if (fk == 2) { regs[slow_dst] = fres; NEXT_AT(slow_ret_ip);
                    } else if (nbid != BID_FUNCTION_CALL) { uint32_t _tb = budget; int ahk = ibex_try_fn_apply_hof_fast(vm, cage, fp, slow_ret_ip, ftgt, fargs, fargc, &_tb, &fres); budget = _tb; cage = vm->cage_base; if (ahk == 1) { regs[slow_dst] = fres; NEXT_AT(slow_ret_ip); } else if (ahk == 2) { if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception); return vm->status; } }
                }
                break;
            case BID_INVOKE_HOST_CAP: {
                uint64_t nres = ETAG_UNDEFINED;
                if (__builtin_expect(ibex_call_cap_fast_ool(vm, nf, nhdr, slow_args, slow_argc, &nres), 1)) {
                    regs[slow_dst] = nres;
                    NEXT_AT(slow_ret_ip);
                }
                break;
            }
            case BID_PROMISE_RESOLVE_DIRECT: {
                uint32_t p_off; memcpy(&p_off, nf + OFF_NF_BOUND_CAP, 4);
                uint64_t pres = ETAG_UNDEFINED;
                if (__builtin_expect(p_off != 0u && ibex_try_bound_promise_resolve_fast(vm, cage, p_off, slow_args, slow_argc, &pres) == 2, 1)) {
                    regs[slow_dst] = pres;
                    NEXT_AT(slow_ret_ip);
                }
                break;
            }
            case BID_BOUND_CALLBACK: {
                CallFrame *bnxt = NULL; const uint8_t *bcode = NULL; uint64_t bres = ETAG_UNDEFINED;
                int bk = ibex_try_bound_fn_fast(vm, cage, fp, regs, ics, slow_ret_ip, slow_dst, nf, slow_args, slow_argc, &bnxt, &bcode, &bres);
                if (bk == 1) {
                    FuncExecMeta *bfm = &vm->funcs[bnxt->fn_id];
                    if (__builtin_expect(bfm->aot_fn != NULL, 0)) {
                        slow_aot_fn = bfm->aot_fn; slow_aot_nxt = bnxt; slow_aot_code = bcode;
                        goto L_call_aot_slow;
                    }
                    IBEX_JIT_MAYBE_CALL(bnxt->fn_id, bnxt, bcode)
                    fp = bnxt; regs = bnxt->regs; ics = bfm->ics;
                    if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(bcode); }
                    NEXT_AT(bcode);
                } else if (bk == 2) {
                    regs[slow_dst] = bres;
                    NEXT_AT(slow_ret_ip);
                }
                break;
            }
            case BID_ARRAY_MAP: case BID_ARRAY_FILTER: case BID_ARRAY_REDUCE:
            case BID_ARRAY_FOR_EACH: case BID_ARRAY_SOME: case BID_ARRAY_EVERY:
            case BID_ARRAY_FIND: case BID_ARRAY_FIND_INDEX: case BID_ARRAY_FIND_LAST:
            case BID_ARRAY_FLAT_MAP: case BID_SET_FOR_EACH: case BID_MAP_FOR_EACH: {
                uint64_t hres = ETAG_UNDEFINED;
                uint32_t _tb = budget; int hk = (nbid == BID_SET_FOR_EACH || nbid == BID_MAP_FOR_EACH)
                    ? ibex_try_coll_foreach_fast(vm, cage, fp, slow_ret_ip, nbid, slow_this, slow_args, slow_argc, &_tb, &hres)
                    : ((nbid == BID_ARRAY_FLAT_MAP)
                        ? ibex_try_array_flat_map_fast(vm, cage, fp, slow_ret_ip, slow_this, slow_args, slow_argc, &_tb, &hres)
                        : ibex_try_array_hof_fast(vm, cage, fp, slow_ret_ip, nbid, slow_this, slow_args, slow_argc, &_tb, &hres)); budget = _tb;
                cage = vm->cage_base;
                if (hk == 1) {
                    regs[slow_dst] = hres;
                    NEXT_AT(slow_ret_ip);
                } else if (hk == 2) {
                    if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
                    return vm->status;
                }
                break;
            }
            case BID_ARRAY_SORT:
                if (slow_argc <= 1u) {
                    uint64_t sres = ETAG_UNDEFINED;
                    uint32_t _tb = budget; int sk = ibex_try_array_sort_fast(vm, cage, fp, slow_ret_ip, slow_this, slow_args, slow_argc, &_tb, &sres); budget = _tb;
                    cage = vm->cage_base;
                    if (sk == 1) {
                        regs[slow_dst] = sres;
                        NEXT_AT(slow_ret_ip);
                    } else if (sk == 2) {
                        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
                        return vm->status;
                    }
                }
                break;
            case BID_MATH_IMUL:
                if (slow_argc >= 2u && slow_args[0] < FIRST_TAG_BITS && slow_args[1] < FIRST_TAG_BITS) {
                    int32_t ia = js_to_i32(u64_to_f64(slow_args[0])), ib = js_to_i32(u64_to_f64(slow_args[1]));
                    double d = (double)(int32_t)((uint32_t)ia * (uint32_t)ib);
                    uint64_t u; memcpy(&u, &d, 8);
                    regs[slow_dst] = u; NEXT_AT(slow_ret_ip);
                }
                break;
            case BID_MATH_MIN:
            case BID_MATH_MAX:
                if ((slow_argc == 2u || slow_argc == 3u)
                    && slow_args[0] < FIRST_TAG_BITS && slow_args[1] < FIRST_TAG_BITS
                    && (slow_argc == 2u || slow_args[2] < FIRST_TAG_BITS)) {
                    /* @ref LLP 0007.022#24-fast-booleannull-tonumber-in-num_binop--op_add--inline-mathminmax-dispatchc-dispatch_arithincc — inline 2/3-arg Math.min/max */
                    uint64_t out = slow_args[0]; double cur = u64_to_f64(out);
                    if (cur != cur) { regs[slow_dst] = CANONICAL_NAN_BITS; NEXT_AT(slow_ret_ip); }
                    for (uint32_t _i = 1u; _i < slow_argc; _i++) {
                        uint64_t av = slow_args[_i]; double d = u64_to_f64(av);
                        if (d != d) { regs[slow_dst] = CANONICAL_NAN_BITS; NEXT_AT(slow_ret_ip); }
                        if (cur == 0.0 && d == 0.0) { out = (nbid == BID_MATH_MIN) ? (out | av) : (out & av); cur = u64_to_f64(out); }
                        else if ((nbid == BID_MATH_MIN) ? (d < cur) : (d > cur)) { out = av; cur = d; }
                    }
                    regs[slow_dst] = out; NEXT_AT(slow_ret_ip);
                }
                break;
            case BID_INVOKE_EXTERNAL_NATIVE:
                break;
            /* @ref LLP 0007.019#2.5 — direct native builtin selection */
            case BID_OBJECT_KEYS:
            case BID_ARRAY_PUSH: {
#ifdef IBEX_FAST_NUMERIC_STEPS
                const FuncExecMeta *fm = vm->funcs + fp->fn_id;
                if (nbid == BID_OBJECT_KEYS && slow_argc == 1u &&
                    fm->init_kind == RECORD_DIFF && !rd_u32(nf + OFF_NF_BOUND_CAP)) {
                    uint32_t left = budget;
                    const uint8_t *end = compare_records(vm, cage, fm, ics, slow_ret_ip, regs, slow_args, &left);
                    if (end) { budget = left; NEXT_AT(end); }
                }
#endif
                uint64_t leaf;
                int hit = nbid == BID_OBJECT_KEYS
                    ? ibex_try_call_builtin_extra(vm, cage, nbid, slow_args, slow_argc, &leaf)
                    : ibex_try_call_extra_fast(vm, cage, nbid, slow_this, slow_args, slow_argc, &leaf);
                if (hit) { regs[slow_dst] = leaf; NEXT_AT(slow_ret_ip); }
                break;
            }
            case BID_ARRAY_IS_ARRAY: {
                uint64_t leaf;
                if (slow_argc == 1u && inline_try_array_is_array(vm, cage, slow_args[0], &leaf)) {
                    regs[slow_dst] = leaf;
                    NEXT_AT(slow_ret_ip);
                }
                IBEX_FALLTHROUGH;
            }
            default: {
                uint64_t nres = ETAG_UNDEFINED;
                if (__builtin_expect(dispatch_native_fast(vm, cage, nbid, slow_this, slow_args, slow_argc, &nres), 1)) {
                    regs[slow_dst] = nres;
                    NEXT_AT(slow_ret_ip);
                }
                break;
            }
            }
        } else if (((uint32_t)nhdr & 0xffu) == CELL_PROXY) {
            CallFrame *pnxt = NULL; const uint8_t *pcode = NULL; uint64_t pres = ETAG_UNDEFINED;
            PREP_SLOW();
            int pk = ibex_begin_proxy_call(vm, fp, regs, ics, slow_ret_ip, slow_dst, slow_callee, slow_this, slow_args, slow_argc, &pnxt, &pcode, &pres);
            if (pk == 2) { CHECK_SLOW_STATUS(); regs[slow_dst] = pres; NEXT_AT(slow_ret_ip); }
            cage = vm->cage_base; budget = vm->fuel_budget_left;
            FuncExecMeta *pfm = &vm->funcs[pnxt->fn_id];
            if (__builtin_expect(pfm->aot_fn != NULL, 0)) {
                slow_aot_fn = pfm->aot_fn; slow_aot_nxt = pnxt; slow_aot_code = pcode;
                goto L_call_aot_slow;
            }
            IBEX_JIT_MAYBE_CALL(pnxt->fn_id, pnxt, pcode)
            fp = pnxt; regs = pnxt->regs; ics = pfm->ics;
            if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(pcode); }
            NEXT_AT(pcode);
        }
    }
#if defined(IBEX_JIT) || defined(IBEX_DIRECT_METHOD_CALLS)
/* @ref LLP 0003#2 — the fixed-arity helper already declined this
 * native call. Publish the call site and enter Rust exactly once. */
L_dispatch_native_miss:
#endif
    PREP_SLOW(); vm->fuel_budget_left = budget;
    uint64_t res = ibex_slow_call_native_dispatch(vm, slow_callee, slow_this, slow_args, slow_argc);
    budget = vm->fuel_budget_left; CHECK_SLOW_STATUS();
    regs[slow_dst] = res; NEXT_AT(slow_ret_ip);
}
L_call_aot_slow: {
    uint64_t aot_ret = ETAG_UNDEFINED;
    uint32_t _tb = budget;
    int32_t st = ibex_dispatch_call_aot(vm, fp, slow_aot_nxt, slow_aot_code, slow_aot_fn, &_tb, &aot_ret);
    budget = _tb;
    if (__builtin_expect(st == DISPATCH_BUDGET, 0)) return DISPATCH_BUDGET;
    cage = vm->cage_base;
    if (__builtin_expect(st == DISPATCH_OK, 1)) {
        if (__builtin_expect((int32_t)slow_aot_nxt->mod_id < 0 && (aot_ret & PTAG_MASK) != PTAG_OBJECT, 0)) {
            if (__builtin_expect((vm->funcs[slow_aot_nxt->fn_id].flags & FUNC_FLAG_DERIVED_CTOR) != 0u, 0)) {
                ip = slow_aot_nxt->saved_ip - slow_aot_nxt->call_len;
                vm->fp = fp; vm->cur_ip = ip; vm->fuel_budget_left = budget;
                ibex_slow_derived_ctor_bad_ret(vm, aot_ret);
                HANDLE_THROW(vm->exception);
            }
            aot_ret = slow_aot_nxt->this_val;
        }
        vm->fp = fp; regs[slow_aot_nxt->dst_reg] = aot_ret; NEXT_AT(slow_aot_nxt->saved_ip);
    }
    if (st == DISPATCH_THROW) HANDLE_THROW(vm->exception);
    vm->fp = fp; return st;
}
#ifdef IBEX_JIT
L_call_jit_slow: {
    if (__builtin_expect(slow_aot_fn == NULL, 0)) {
        vm->fp = fp; vm->cur_ip = ip; vm->fuel_budget_left = budget;
        slow_aot_fn = ibex_slow_jit_compile(vm, slow_aot_nxt->fn_id);
        cage = vm->cage_base; budget = vm->fuel_budget_left;
        if (slow_aot_fn == NULL) { fp = slow_aot_nxt; regs = slow_aot_nxt->regs; ics = vm->funcs[slow_aot_nxt->fn_id].ics; if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(slow_aot_code); } NEXT_AT(slow_aot_code); }
    }
    uint64_t jit_ret = ETAG_UNDEFINED;
    uint32_t _tb = budget; int32_t st = ibex_dispatch_call_jit(vm, slow_aot_nxt, slow_aot_code, slow_aot_fn, &_tb, &jit_ret); budget = _tb;
    if (__builtin_expect(st == DISPATCH_BUDGET, 0)) return DISPATCH_BUDGET;
    cage = vm->cage_base;
    if (__builtin_expect(st == DISPATCH_OK, 1)) {
        vm->fp = fp; regs[slow_aot_nxt->dst_reg] = jit_ret; NEXT_AT(slow_aot_nxt->saved_ip);
    }
    if (st == DISPATCH_THROW) HANDLE_THROW(vm->exception);
    vm->fp = fp; return st;
}
#endif
