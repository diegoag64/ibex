IBEX_ALWAYS_INLINE void compact_call_frame(
    VmState *vm, CallFrame *fp, FuncExecMeta *fm, uint32_t post_pc,
    uint64_t cv, uint64_t tv, uint64_t *nr, uint32_t cfid, uint16_t fregs,
    uint8_t dst, uint32_t argc
) {
    CallFrame *nxt = fp + 1;
    nxt->saved_ip = fm->code + post_pc;
    nxt->saved_regs = fp->regs;
    nxt->saved_ics = fm->ics;
    nxt->regs = nr;
    nxt->closure = cv;
    nxt->this_val = tv;
    uint64_t fmeta = (uint64_t)cfid | ((uint64_t)fregs << 32) | ((uint64_t)dst << 48);
    memcpy(&nxt->fn_id, &fmeta, 8);
    nxt->argc = argc;
    nxt->mod_id = vm->cur_module_id;
}

IBEX_ALWAYS_INLINE void compact_copy_args(uint64_t *nr, const uint64_t *args, uint32_t argc) {
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
    if (argc >= 1u) nr[0] = args[0];
    if (argc >= 2u) nr[1] = args[1];
    for (uint32_t i = 2; i < argc; i++) nr[i] = args[i];
#else
    for (uint32_t i = 0; i < argc; i++) nr[i] = args[i];
#endif
}

IBEX_ALWAYS_INLINE int32_t aot_compact_call_finish(
    VmState *vm,
    CallFrame *fp,
    FuncExecMeta *fm,
    uint32_t pc,
    uint32_t post_pc,
    uint64_t cv,
    uint64_t tv,
    uint64_t a0,
    uint64_t a1,
    const uint64_t *args,
    uint32_t argc,
    uint8_t dst,
    int reg_args,
    int jit_data_lookup,
    uint64_t *out_ret
) {
    uint8_t *cage = vm->cage_base;
    if (__builtin_expect((cv & PTAG_MASK) == PTAG_OBJECT, 1)) {
        uint8_t *cl = cage + (uint32_t)cv;
        uint64_t cw0;
        memcpy(&cw0, cl, 8);
        uint32_t kind = (uint32_t)cw0 & 0xffu;
        // @ref LLP 0004#settled-decisions-post-blind-panel — preserve the actual call
        // continuation and charge entry even past the generic forwarder’s depth limit.
        if (kind == CELL_NATIVE_FN && (cw0 >> 32) == BID_FUNCTION_CALL
            && forwarded_closure_id(vm, tv) != UINT32_MAX) {
            cv = tv;
            cl = cage + (uint32_t)cv;
            memcpy(&cw0, cl, 8);
            kind = CELL_CLOSURE;
            tv = argc ? (reg_args ? a0 : args[0]) : ETAG_UNDEFINED;
            if (argc) {
                --argc;
                if (reg_args) a0 = a1;
                else ++args;
            }
        }
        if (__builtin_expect(kind == CELL_CLOSURE, 1)) {
            uint32_t cl_mod;
            memcpy(&cl_mod, cl + 20, 4);
            if (__builtin_expect(cl_mod == vm->cur_module_id, 1)) {
                uint32_t cfid = (uint32_t)(cw0 >> 32);
                if (__builtin_expect(cfid < vm->num_funcs, 1)) {
                    FuncExecMeta *cfm = &vm->funcs[cfid];
                    if (__builtin_expect((cfm->flags & FUNC_FLAG_CLASS_CTOR) == 0u, 1)) {
                        vm->fp = fp;
                        vm->cur_ip = fm->code + pc;
                        if (__builtin_expect(cfm->code == NULL, 0)) {
                            if (!ibex_slow_verify_fn(vm, cfid)) return vm->status;
                            cfm = &vm->funcs[cfid];
                        }
                        CallFrame *nxt = fp + 1;
                        uint64_t *nr = fp->regs + fp->num_regs;
                        uint16_t nregs = cfm->num_regs;
                        uint16_t fregs = argc > (uint32_t)nregs ? (uint16_t)argc : nregs;
                        if (__builtin_expect(nxt >= vm->frames_end
                            || (size_t)(vm->reg_stack_end - nr) < (size_t)fregs
                            || vm->aot_depth >= IBEX_AOT_MAX_DEPTH, 0)) {
                            (void)ibex_slow_stack_overflow(vm);
                            return DISPATCH_THROW;
                        }
                        if (reg_args) {
                            if (argc >= 1u) nr[0] = a0;
                            if (argc >= 2u) nr[1] = a1;
                        } else {
                            compact_copy_args(nr, args, argc);
                        }
                        aot_fill_undef_fast(nr, argc, nregs);
                        compact_call_frame(vm, fp, fm, post_pc, cv, tv, nr, cfid, fregs, dst, argc);
                        return aot_enter_compact_frame(vm, fp, fm, pc, nxt, cfm, out_ret);
                    }
                }
            }
        } else if (kind == CELL_NATIVE_FN) {
            uint64_t ab[2] = { a0, a1 };
            const uint64_t *ap = reg_args ? (argc ? ab : NULL) : args;
            uint32_t nbid = (uint32_t)(cw0 >> 32);
            if (reg_args) {
                if (nbid == BID_MATH_FLOOR && argc >= 1u && a0 < FIRST_TAG_BITS) { *out_ret = f64_to_u64(floor(u64_to_f64(a0))); return DISPATCH_OK; }
                if (nbid == BID_MATH_TRUNC && argc >= 1u && a0 < FIRST_TAG_BITS) { *out_ret = f64_to_u64(trunc(u64_to_f64(a0))); return DISPATCH_OK; }
                if (nbid == BID_MATH_ABS && argc == 1u && a0 < FIRST_TAG_BITS) { *out_ret = f64_to_u64(fabs(u64_to_f64(a0))); return DISPATCH_OK; }
                if (nbid == BID_MATH_IMUL && argc >= 2u && a0 < FIRST_TAG_BITS && a1 < FIRST_TAG_BITS) {
                    *out_ret = f64_to_u64((double)(int32_t)((uint32_t)js_to_i32(u64_to_f64(a0)) * (uint32_t)js_to_i32(u64_to_f64(a1))));
                    return DISPATCH_OK;
                }
                if (nbid == BID_MATH_CLZ32 && argc >= 1u && a0 < FIRST_TAG_BITS) {
                    uint32_t u = (uint32_t)js_to_i32(u64_to_f64(a0));
                    *out_ret = f64_to_u64((double)(u == 0u ? 32u : (uint32_t)__builtin_clz(u)));
                    return DISPATCH_OK;
                }
                if (nbid == BID_MATH_SQRT && argc >= 1u && a0 < FIRST_TAG_BITS) { *out_ret = f64_to_u64(sqrt(u64_to_f64(a0))); return DISPATCH_OK; }
            }
            /* @ref LLP 0031.007#charge — JIT property calls reach this native
             * entry after a data read. A getter exits before running it. */
            if (jit_data_lookup && nbid == BID_ARRAY_FILL && argc <= 2u
                && ibex_may_defer_fill_lookup(vm, tv)) {
                vm->fp = fp;
                vm->cur_ip = fm->code + pc;
                if (ibex_defer_fill_lookup(vm, tv, argc ? ap[0] : ETAG_UNDEFINED,
                                           argc == 2u ? ap[1] : ETAG_UNDEFINED, argc)) return vm->status;
            }
            // @ref LLP 0004#spread-calls-to-javascript-closures — an apply target may pause.
            // The site-aware entry records the destination and the instruction after the call.
            if (vm->aot_depth < IBEX_AOT_MAX_DEPTH
                && (nbid == BID_FUNCTION_APPLY || (nbid == BID_REFLECT_APPLY && argc == 3u
                    && (ap[2] & PTAG_MASK) == PTAG_OBJECT))) {
                int reflect = nbid == BID_REFLECT_APPLY;
                uint64_t target = reflect ? ap[0] : tv;
                if (forwarded_closure_id(vm, target) != UINT32_MAX) {
                    if (!verify_forward_target(vm, target, fp, fm->code + pc, vm->fuel_budget_left))
                        return vm->status;
                    CallFrame *nxt = NULL;
                    const uint8_t *code = NULL;
                    if (ibex_try_fn_call_fast(vm, cage, fp, fp->regs, fm->ics, fm->code + post_pc,
                            dst, target, reflect ? ap + 1 : ap, reflect ? 2u : argc, 1,
                            &nxt, &code, out_ret) == 1)
                        return aot_enter_compact_frame(vm, fp, fm, pc, nxt, &vm->funcs[nxt->fn_id], out_ret);
                }
            }
            // @ref LLP 0032.002#2.4 — publish the bound target before charging entry fuel.
            if (nbid == BID_BOUND_CALLBACK && vm->fuel_remaining_u64 != UINT64_MAX
                && vm->aot_depth < IBEX_AOT_MAX_DEPTH) {
                CallFrame *nxt = NULL;
                const uint8_t *code = NULL;
                int bk = ibex_try_bound_fn_fast(vm, cage, fp, fp->regs, fm->ics,
                    fm->code + post_pc, dst, cl, ap, argc, &nxt, &code, out_ret);
                if (bk == 1) {
                    return aot_enter_compact_frame(vm, fp, fm, pc, nxt, &vm->funcs[nxt->fn_id], out_ret);
                }
                if (bk == 2) return DISPATCH_OK;
            } else if (argc <= 4u && nbid == BID_INVOKE_HOST_CAP) {
                if (ibex_try_call_cap_fast(vm, cl, cw0, ap, argc, out_ret)) return DISPATCH_OK;
            } else if (argc <= 4u && ((nbid >= BID_DATAVIEW_GET_INT8 && nbid <= BID_DATAVIEW_GET_FLOAT64) || (nbid >= BID_DATAVIEW_SET_INT8 && nbid <= BID_DATAVIEW_SET_FLOAT64))) {
                if (ibex_try_call_dataview_fast(vm, cage, nbid, tv, ap, argc, out_ret)) return DISPATCH_OK;
            } else if (nbid != BID_INVOKE_EXTERNAL_NATIVE && argc <= 3u) {
                if (ibex_try_call_native_fast(vm, cage, nbid, tv, ap, argc, out_ret)) return DISPATCH_OK;
            }
        } else if (kind == CELL_PROXY) {
            uint64_t ab[2] = { a0, a1 };
            CallFrame *nxt = NULL;
            const uint8_t *code = NULL;
            vm->fp = fp;
            vm->cur_ip = fm->code + pc;
            if (ibex_begin_proxy_call(vm, fp, fp->regs, fm->ics, fm->code + post_pc, dst, cv, tv,
                                      reg_args ? ab : args, argc, &nxt, &code, out_ret) == 2) return vm->status;
            if (__builtin_expect(vm->aot_depth >= IBEX_AOT_MAX_DEPTH, 0)) {
                (void)ibex_slow_stack_overflow(vm);
                return DISPATCH_THROW;
            }
            return aot_enter_compact_frame(vm, fp, fm, pc, nxt, &vm->funcs[nxt->fn_id], out_ret);
        }
    }
    uint64_t ab[2] = { a0, a1 };
    const uint64_t *ap = reg_args ? (argc ? ab : NULL) : args;
    vm->fp = fp;
    vm->cur_ip = fm->code + pc;
    *out_ret = ibex_aot_call_native_or_hof(vm, cv, tv, ap, argc);
    return vm->status;
}

#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
static __attribute__((noinline)) int32_t compact_call_general(
    VmState *vm, CallFrame *fp, FuncExecMeta *fm, uint32_t pc, uint32_t post_pc,
    uint64_t cv, uint64_t tv, const uint64_t *args, uint32_t argc, uint8_t dst, uint64_t *out_ret
) {
    return aot_compact_call_finish(
        vm, fp, fm, pc, post_pc, cv, tv, ETAG_UNDEFINED, ETAG_UNDEFINED, args, argc, dst, 0, 1, out_ret
    );
}
#endif

#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
IBEX_ALWAYS_INLINE
#endif
int32_t ibex_jit_compact_call_noleaf(
    VmState *vm,
    CallFrame *fp,
    FuncExecMeta *fm,
    uint32_t pc,
    uint32_t post_pc,
    uint64_t cv,
    uint64_t tv,
    const uint64_t *args,
    uint32_t argc,
    uint8_t dst,
    uint64_t *out_ret
) {
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
    /* @ref LLP 0032.002#2.2 — no safepoint between checking the live entry
     * and publishing a fully initialized frame. Leave refill to general entry. */
    if ((cv & PTAG_MASK) != PTAG_OBJECT) goto general;
    const uint8_t *cl = vm->cage_base + (uint32_t)cv;
    uint64_t header;
    memcpy(&header, cl, 8);
    uint32_t cfid = (uint32_t)(header >> 32);
    if ((uint8_t)header != CELL_CLOSURE || cfid >= vm->num_funcs) goto general;
    uint32_t mod;
    memcpy(&mod, cl + 20, 4);
    if (mod != vm->cur_module_id || !vm->jit_fns) goto general;
    FuncExecMeta *cfm = &vm->funcs[cfid];
    IbexAotFn jf = vm->jit_fns[cfid];
    CallFrame *nxt = fp + 1;
    uint64_t *nr = fp->regs + fp->num_regs;
    uint16_t nregs = cfm->num_regs;
    if (__builtin_expect(!cfm->code || cfm->aot_fn || (cfm->flags & FUNC_FLAG_CLASS_CTOR)
        || vm->fuel_budget_left <= 1u || vm->jit_depth >= IBEX_AOT_MAX_DEPTH
        || vm->aot_depth >= IBEX_AOT_MAX_DEPTH || nxt >= vm->frames_end
        || argc > nregs || (size_t)(vm->reg_stack_end - nr) < nregs, 0)) goto general;

    if (!jf) {
        /* @ref LLP 0032.002#2.2 — only the checked same-module closure can
         * bypass frame setup. Charge the calls committed by the probe. */
        /* @ref LLP 0007.019#2.2 — args lives in native scratch.
         * Check guest register space from nr for both elided frames. */
        if (cfm->init_kind == ARG_SELECT && argc == 2u && vm->fuel_budget_left > 2u &&
            vm->jit_hotness && ibex_select_argument(vm, vm->cage_base, cfm, cfid, tv, nxt, nr, args, out_ret)) {
            vm->fuel_budget_left -= 2u;
            return DISPATCH_OK;
        }
        if ((uint32_t)(cfm->init_kind - FIELD_ARRAY_READ) <= FIELD_PUSH - FIELD_ARRAY_READ
            && argc <= 1u && vm->compiled_fields && vm->jit_hotness) {
            uint32_t ticks = ibex_try_field_read(vm, vm->cage_base, cfm, cfid, tv, argc,
                argc ? args[0] : ETAG_UNDEFINED, vm->fuel_budget_left, nxt, nr, out_ret);
            if (ticks) {
                vm->fuel_budget_left -= ticks;
                return DISPATCH_OK;
            }
        }
        goto general;
    }
    compact_copy_args(nr, args, argc);
    fill_undef_regs(nr, argc, nregs);
    compact_call_frame(vm, fp, fm, post_pc, cv, tv, nr, cfid, nregs, dst, argc);
    vm->cur_ip = fm->code + pc;
    vm->fp = nxt;
    --vm->fuel_budget_left;
    vm->jit_depth++;
    int32_t rc = jf(vm, nxt, out_ret);
    vm->jit_depth--;
    if (rc != DISPATCH_BUDGET) vm->fp = fp;
    return rc;

general:
    return compact_call_general(vm, fp, fm, pc, post_pc, cv, tv, args, argc, dst, out_ret);
#else
    return aot_compact_call_finish(
        vm, fp, fm, pc, post_pc, cv, tv, ETAG_UNDEFINED, ETAG_UNDEFINED, args, argc, dst, 0, 1, out_ret
    );
#endif
}

#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
/* @ref LLP 0032.002#2.2 — the emitter passes all eight arguments in registers. */
int32_t ibex_jit_compact_call_site(
    VmState *vm, CallFrame *fp, FuncExecMeta *fm, uint64_t site,
    uint64_t *out_ret, uint64_t cv, uint64_t tv, const uint64_t *args
) {
    uint32_t pc = AOT_SITE_PC(site);
    return ibex_jit_compact_call_noleaf(vm, fp, fm, pc, pc + AOT_SITE_LEN(site),
        cv, tv, args, AOT_SITE_X(site), AOT_SITE_DST(site), out_ret);
}
#endif

int32_t ibex_jit_compact_call_reg_noleaf(
    VmState *vm,
    CallFrame *fp,
    FuncExecMeta *fm,
    uint32_t pc,
    uint32_t post_pc,
    uint64_t cv,
    uint64_t tv,
    uint64_t a0,
    uint64_t a1,
    uint32_t argc,
    uint8_t dst,
    uint64_t *out_ret
) {
    if (__builtin_expect(argc > 2u, 0)) __builtin_trap();
    return aot_compact_call_finish(
        vm, fp, fm, pc, post_pc, cv, tv, a0, a1, NULL, argc, dst, 1, 1, out_ret
    );
}

int32_t ibex_jit_compact_get_id_slow(
    VmState *vm,
    CallFrame *fp,
    FuncExecMeta *fm,
    uint32_t pc,
    uint32_t post_pc,
    uint64_t ov,
    uint16_t atom,
    Pic4 *pic,
    uint8_t dst,
    int gk,
    uint64_t *io_cr
) {
    if (gk == 2) {
        return ibex_jit_compact_call_noleaf(vm, fp, fm, pc, post_pc, *io_cr, ov, NULL, 0u, dst, io_cr);
    }
    vm->fp = fp;
    vm->cur_ip = fm->code + pc;
    uint64_t getter = 0;
    *io_cr = ibex_slow_get_by_id_dispatch(vm, ov, atom, pic, &getter);
    if (getter != 0 && vm->status == DISPATCH_OK) {
        return ibex_jit_compact_call_noleaf(vm, fp, fm, pc, post_pc, getter, *io_cr, NULL, 0u, dst, io_cr);
    }
    return vm->status;
}

// @ref LLP 0032.002#2.1 — consume the loop proof before any fallback.
int32_t ibex_aot_compact_parent(
    VmState *vm,
    CallFrame *fp,
    FuncExecMeta *fm,
    uint32_t pc,
    uint32_t post_pc,
    uint64_t cv,
    const uint64_t *args,
    uint32_t argc,
    uint8_t dst,
    uint64_t *out_ret, uint32_t *run
) {
#ifdef IBEX_JIT
    uint32_t seen = 0;
    if (run) { seen = *run; *run = 0; }
#endif
    vm->fp = fp;
    vm->cur_ip = fm->code + pc;
    uint8_t *cage = vm->cage_base;
    if (__builtin_expect(!vm->gc_stress
        && (cv & PTAG_MASK) == PTAG_OBJECT, 1)) {
        const uint8_t *cl = cage + (uint32_t)cv;
        uint64_t cw0;
        memcpy(&cw0, cl, 8);
        if (__builtin_expect((uint8_t)cw0 == CELL_CLOSURE, 1)) {
            uint32_t ish, cpr, cmod;
            memcpy(&ish, cl + 12, 4);
            memcpy(&cpr, cl + 16, 4);
            memcpy(&cmod, cl + 20, 4);
            if (__builtin_expect(ish != 0u && cpr != 0u && cmod == vm->cur_module_id, 1)) {
                uint32_t proto_v;
                if (__builtin_expect(ctor_proto_offset(vm, cage, cpr, &proto_v), 1)) {
                    uint32_t cfid = (uint32_t)(cw0 >> 32);
                    if (__builtin_expect(cfid < vm->num_funcs && vm->funcs[cfid].code != NULL
                        && (vm->funcs[cfid].flags & FUNC_FLAG_NON_CONSTRUCTOR_MASK) == 0u
                        && vm->aot_depth < IBEX_AOT_MAX_DEPTH, 1)) {
                        FuncExecMeta *cfm = &vm->funcs[cfid];
                        CallFrame *nxt = fp + 1;
                        uint64_t *nr = fp->regs + fp->num_regs;
                        uint16_t nregs = cfm->num_regs;
                        uint16_t fregs = argc > (uint32_t)nregs ? (uint16_t)argc : nregs;
                        uint32_t icap = cfm->ctor_inline_cap;
#ifdef IBEX_JIT
                        /* @ref LLP 0032.002#2.1 — the prepared parent also requires 12 slots. */
                        if ((can_init_constructor(cfm) || cfm->init_kind == INIT_PARENT_CALL)
                            && vm->jit_fns && !cfm->aot_fn) icap = 12u;
#endif
                        if (icap == 0u || icap > 32u || (icap & 1u) != 0u) icap = 12u;
                        uint32_t size = 16u + icap * 4u;
                        if (__builtin_expect(nxt < vm->frames_end && (size_t)(vm->reg_stack_end - nr) >= (size_t)fregs
                            && vm->nursery_ptr <= vm->nursery_end && size <= vm->nursery_end - vm->nursery_ptr, 1)) {
                            uint32_t off = vm->nursery_ptr;
                            uint8_t *inst = cage + off;
#ifdef IBEX_JIT
                            /* @ref LLP 0007.019#2.2 — reserve two spare slots for growth.
                             * Validate the transitions and pack both values before
                             * writing the final shape. A miss leaves the cursor untouched. */
                            if (argc == 2u && cfm->init_kind == INIT_DIRECT && (cfm->init_data >> 31) &&
                                !cfm->aot_fn && vm->jit_fns && !vm->jit_fns[cfid] &&
                                vm->fuel_budget_left > 1u &&
                                ibex_init_pair(vm, cfm, inst, ish, proto_v, args)) {
                                --vm->fuel_budget_left;
                                *out_ret = PTAG_OBJECT | (uint64_t)off;
                                return DISPATCH_OK;
                            }
#endif
                            vm->nursery_ptr = off + size;
                            uint64_t iw0 = (uint64_t)(CELL_OBJECT | (icap << 16)) | ((uint64_t)ish << 32);
                            uint64_t iw1 = (uint64_t)proto_v << 32;
                            memcpy(inst, &iw0, 8); memcpy(inst + 8, &iw1, 8);
                            init_empty_obj_slots(inst, icap);
#ifdef IBEX_JIT
                            // @ref LLP 0007.019#2.2 — no guest frame or safepoint on success.
                            if (can_init_constructor(cfm) &&
                                !cfm->aot_fn && vm->jit_fns && !vm->jit_fns[cfid]) {
                                uint32_t ticks = ibex_try_initialize(vm, cage, cfm, inst, ish, nxt, args, argc,
                                    (size_t)(vm->reg_stack_end - nr) - fregs, vm->fuel_budget_left);
                                if (ticks) {
                                    vm->fuel_budget_left -= ticks;
                                    *out_ret = PTAG_OBJECT | (uint64_t)off;
                                    return DISPATCH_OK;
                                }
                            }
#endif
                            compact_copy_args(nr, args, argc);
                            aot_fill_undef_fast(nr, argc, nregs);
                            nxt->saved_ip = fm->code + post_pc;
                            nxt->saved_regs = fp->regs;
                            nxt->saved_ics = fm->ics;
                            nxt->regs = nr;
                            nxt->closure = cv;
                            nxt->this_val = PTAG_OBJECT | (uint64_t)off;
                            uint32_t call_len = (post_pc > pc && (post_pc - pc) <= 255u) ? (post_pc - pc) : 0u;
                            uint64_t fmeta = (uint64_t)cfid | ((uint64_t)fregs << 32) | ((uint64_t)dst << 48) | ((uint64_t)call_len << 56);
                            memcpy(&nxt->fn_id, &fmeta, 8);
                            nxt->argc = argc;
                            nxt->mod_id = cmod | 0x80000000u;
                            uint32_t budget = vm->fuel_budget_left;
                            if (__builtin_expect(--budget == 0u, 0)) {
                                vm->fp = nxt;
                                vm->cur_ip = cfm->code;
#ifdef IBEX_JIT
                                seen = 0;
#endif
                                budget = ibex_slow_budget(vm);
                                if (__builtin_expect(budget == 0u, 0)) {
                                    vm->paused_regs = nr;
                                    vm->paused_ics = cfm->ics;
                                    vm->fuel_budget_left = 0u;
                                    return DISPATCH_BUDGET;
                                }
                            }
                            vm->fp = nxt;
                            vm->fuel_budget_left = budget;
                            int32_t cst;
#ifdef IBEX_JIT
                            if (__builtin_expect(cfm->aot_fn != NULL, 0)) {
                                vm->aot_depth++;
                                cst = cfm->aot_fn(vm, nxt, out_ret);
                                vm->aot_depth--;
                            } else if (vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
                                IbexAotFn jf = vm->jit_fns[cfid];
                                if (jf == NULL && vm->jit_hotness != NULL) {
                                    uint16_t hc = vm->jit_hotness[cfid];
                                    if (hc != 0xffffu && --vm->jit_hotness[cfid] == 0u) {
                                        vm->fp = fp;
                                        vm->cur_ip = fm->code + pc;
                                        seen = 0;
                                        jf = ibex_slow_jit_compile(vm, cfid);
                                        vm->fp = nxt;
                                    }
                                }
                                if (jf != NULL) {
                                    vm->jit_depth++;
                                    cst = jf(vm, nxt, out_ret);
                                    vm->jit_depth--;
                                } else {
                                    cst = enter_interpreted(vm, nxt, cfm, out_ret, run, seen);
                                }
                            } else {
                                cst = ibex_aot_enter_interp_prepared(vm, nxt, cfm, out_ret);
                            }
#else
                            if (__builtin_expect(cfm->aot_fn != NULL, 1)) {
                                vm->aot_depth++;
                                cst = cfm->aot_fn(vm, nxt, out_ret);
                                vm->aot_depth--;
                            } else {
                                cst = ibex_aot_enter_interp_prepared(vm, nxt, cfm, out_ret);
                            }
#endif
                            if (__builtin_expect(cst != DISPATCH_BUDGET, 1)) vm->fp = fp;
                            if (__builtin_expect(cst == DISPATCH_OK && ((*out_ret) & PTAG_MASK) != PTAG_OBJECT, 0)) {
                                if (__builtin_expect((cfm->flags & FUNC_FLAG_DERIVED_CTOR) != 0u, 0)) {
                                    vm->cur_ip = fm->code + pc;
                                    ibex_slow_derived_ctor_bad_ret(vm, *out_ret);
                                    return DISPATCH_THROW;
                                }
                                *out_ret = nxt->this_val;
                            }
                            return cst;
                        }
                    }
                }
            }
        } else if ((uint8_t)cw0 == CELL_NATIVE_FN) {
            uint32_t nbid = (uint32_t)(cw0 >> 32);
            if (argc <= 1u && nbid == BID_ARRAY_CTOR && inline_try_array_ctor_fast(vm, cage, args, argc, out_ret)) return DISPATCH_OK;
            if ((nbid == BID_WEAKMAP_CTOR || nbid == BID_MAP_CTOR || nbid == BID_SET_CTOR) && argc <= 1u
                && ibex_try_construct_coll_fast(vm, cage, nbid, args, argc, out_ret)) return DISPATCH_OK;
            if (argc == 1u && nbid == BID_SET_CTOR
                && ibex_try_new_set_from_array_fast(vm, cage, args[0], out_ret)) return DISPATCH_OK;
            if (argc >= 1u && nbid == BID_PROMISE_CTOR) {
                uint32_t budget = vm->fuel_budget_left;
                int pk = ibex_try_construct_promise_fast(vm, cage, fp, fm->code + post_pc, args[0], &budget, out_ret);
                vm->fuel_budget_left = budget;
                if (pk == 1) return DISPATCH_OK;
                if (pk == 2) return vm->status;
            }
        }
    }
    // @ref LLP 0029#3.2 — reentrant constructors capture the caller at the Construct opcode.
    vm->fp = fp;
    vm->cur_ip = fm->code + pc;
    *out_ret = ibex_slow_construct(vm, cv, args, argc);
    return vm->status;
}

#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
int32_t ibex_jit_pair_site(
    VmState *vm, CallFrame *fp, FuncExecMeta *fm, uint64_t site,
    uint64_t *out_ret, uint64_t cv, uint64_t first, uint64_t second
) {
    uint32_t pc = AOT_SITE_PC(site);
    const uint64_t args[2] = { first, second };
    /* @ref LLP 0007.019#2.2 — no guest frame or safepoint on a direct pair hit.
     * The JIT already checked the callee tag, closure kind and module. */
    if (!vm->gc_stress && vm->fuel_budget_left > 1u) {
        uint8_t *cage = vm->cage_base;
        const uint8_t *cl = cage + (uint32_t)cv;
        uint32_t id, shape, props, proto;
        memcpy(&id, cl + 4, 4);
        memcpy(&shape, cl + 12, 4);
        memcpy(&props, cl + 16, 4);
        if (id < vm->num_funcs && shape && props && vm->jit_fns && !vm->jit_fns[id]) {
            FuncExecMeta *ctor = &vm->funcs[id];
            uint32_t off = vm->nursery_ptr;
            if (ctor->num_regs >= 2u && ctor->init_kind == INIT_DIRECT && (ctor->init_data >> 31) &&
                ctor->code && !ctor->aot_fn && !(ctor->flags & FUNC_FLAG_NON_CONSTRUCTOR_MASK) &&
                vm->aot_depth < IBEX_AOT_MAX_DEPTH && fp + 1 < vm->frames_end &&
                (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) >= ctor->num_regs &&
                off <= vm->nursery_end && vm->nursery_end - off >= 64u &&
                ctor_proto_offset(vm, cage, props, &proto) &&
                ibex_init_pair(vm, ctor, cage + off, shape, proto, args)) {
                vm->fp = fp;
                vm->cur_ip = fm->code + pc;
                --vm->fuel_budget_left;
                *out_ret = PTAG_OBJECT | (uint64_t)off;
                return DISPATCH_OK;
            }
        }
    }
    return ibex_aot_compact_parent(vm, fp, fm, pc, pc + AOT_SITE_LEN(site),
        cv, args, 2u, AOT_SITE_DST(site), out_ret, NULL);
}
#endif

int32_t ibex_jit_compact_construct(VmState *vm, CallFrame *fp, FuncExecMeta *fm,
    uint32_t pc, uint32_t post_pc, uint64_t cv, const uint64_t *args, uint32_t argc,
    uint8_t dst, uint64_t *out_ret) {
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
    /* Both forwarded calls require a warm arguments layout. Skip the
     * probe when the program has never used one of those arities. */
    if (argc == 3u || (!argc && vm->args_shapes[0] && vm->args_shapes[3])) {
        uint32_t off = argc ? ibex_init_triple(vm, fp, cv, args) : ibex_init_nested(vm, fp, cv);
        if (off) {
            vm->fp = fp;
            vm->cur_ip = fm->code + pc;
            vm->fuel_budget_left -= argc ? 2u : 4u;
            *out_ret = PTAG_OBJECT | off;
            return DISPATCH_OK;
        }
    }
#endif
    return ibex_aot_compact_parent(vm, fp, fm, pc, post_pc, cv, args, argc, dst, out_ret, NULL);
}


/* Translate the packed AOT site at the boundary. Runtime JIT callers retain
 * their explicit return PC, including continuations spanning several ops. */
int32_t ibex_aot_compact_call_noleaf(VmState *vm, CallFrame *fp, uint64_t cv, uint64_t tv,
    const uint64_t *args, uint64_t site, uint64_t *out_ret) {
    uint32_t pc = AOT_SITE_PC(site);
    return aot_compact_call_finish(vm, fp, &vm->funcs[fp->fn_id], pc, pc + AOT_SITE_LEN(site),
        cv, tv, ETAG_UNDEFINED, ETAG_UNDEFINED, args, AOT_SITE_X(site), AOT_SITE_DST(site), 0, 0, out_ret);
}

/* The last resort of an inline call site, which already tried closures and native leaves. A Proxy trap
 * or forwarded guest call needs the site to push a resumable frame. */
int32_t ibex_aot_call_fallback(VmState *vm, CallFrame *fp, uint64_t cv, uint64_t tv,
    const uint64_t *args, uint64_t site, uint64_t *out_ret) {
    if ((cv & PTAG_MASK) == PTAG_OBJECT) {
        uint64_t header;
        memcpy(&header, vm->cage_base + (uint32_t)cv, 8);
        uint32_t bid = (uint32_t)(header >> 32);
        if ((uint8_t)header == CELL_PROXY || ((uint8_t)header == CELL_NATIVE_FN
            && ((bid == BID_FUNCTION_CALL && forwarded_closure_id(vm, tv) != UINT32_MAX)
                || bid == BID_FUNCTION_APPLY || bid == BID_REFLECT_APPLY
                || (bid == BID_BOUND_CALLBACK && vm->fuel_remaining_u64 != UINT64_MAX))))
            return ibex_aot_compact_call_noleaf(vm, fp, cv, tv, args, site, out_ret);
    }
    *out_ret = ibex_aot_call_native_or_hof(vm, cv, tv, args, AOT_SITE_X(site));
    return vm->status;
}

int32_t ibex_aot_compact_get_id_slow(VmState *vm, CallFrame *fp, uint64_t ov, Pic4 *pic,
    int gk, uint64_t site, uint64_t *io_cr) {
    uint32_t pc = AOT_SITE_PC(site);
    return ibex_jit_compact_get_id_slow(vm, fp, &vm->funcs[fp->fn_id], pc, pc + AOT_SITE_LEN(site),
        ov, (uint16_t)AOT_SITE_X(site), pic, AOT_SITE_DST(site), gk, io_cr);
}

/* `o[k]` after `ibex_aot_compact_get_by_val` missed: call a cached own getter directly. Limited fuel
 * takes the runtime path, which does not pause inside the getter. */
int32_t ibex_aot_get_by_val_slow(VmState *vm, CallFrame *fp, uint64_t ov, uint64_t kv, uint64_t site, uint64_t *io_cr) {
    uint32_t pc = AOT_SITE_PC(site);
    FuncExecMeta *fm = &vm->funcs[fp->fn_id];
    uint8_t *cage = vm->cage_base;
    if ((ov & PTAG_MASK) == PTAG_OBJECT && (kv & PTAG_MASK) == PTAG_STRING) {
        const uint8_t *o = cage + (uint32_t)ov;
        uint64_t hdr, acc;
        memcpy(&hdr, o, 8);
        if ((uint8_t)hdr == CELL_OBJECT) {
            const ByValEntry *be = inline_by_val_lookup_2way(vm, cage, vm->by_val_get, (uint32_t)(hdr >> 32), (uint32_t)kv);
            if (be != NULL && be->slot_kind >> 24 == PIC_OWN_GETTER
                && inline_read_own_slot(cage, o, (uint32_t)hdr >> 16, be->slot_kind & 0x00ffffffu, &acc)
                && (acc & PTAG_MASK) == PTAG_CELL) {
                uint32_t getter;
                memcpy(&getter, cage + (uint32_t)acc + OFF_SVA_SLOTS, 4);
                if (getter == SV_UNDEFINED) { *io_cr = ETAG_UNDEFINED; return DISPATCH_OK; }
                uint64_t head;
                uint32_t module;
                memcpy(&head, cage + (getter & ~STAG_MASK), 8);
                if ((getter & STAG_MASK) == STAG_OBJECT && (uint8_t)head == CELL_CLOSURE) {
                    memcpy(&module, cage + (getter & ~STAG_MASK) + 20, 4);
                    const FuncExecMeta *gm = module == vm->cur_module_id ? &vm->funcs[head >> 32] : NULL;
                    if (gm != NULL && gm->code != NULL && fp + 1 < vm->frames_end && vm->aot_depth < IBEX_AOT_MAX_DEPTH
                        && (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) >= gm->num_regs
                        && vm->fuel_remaining_u64 == UINT64_MAX) {
                        vm->fuel_budget_left++; /* a getter behind a keyed read is not charged */
                        return ibex_jit_compact_call_noleaf(vm, fp, fm, pc, pc + AOT_SITE_LEN(site),
                            PTAG_OBJECT | (uint64_t)getter, ov, NULL, 0u, AOT_SITE_DST(site), io_cr);
                    }
                }
            }
        }
    }
    vm->fp = fp;
    vm->cur_ip = fm->code + pc;
    *io_cr = ibex_slow_get_by_val(vm, ov, kv);
    return vm->status;
}

int32_t ibex_aot_compact_construct(VmState *vm, CallFrame *fp, uint64_t cv,
    const uint64_t *args, uint64_t site, uint64_t *out_ret) {
    uint32_t pc = AOT_SITE_PC(site);
    return ibex_aot_compact_parent(vm, fp, &vm->funcs[fp->fn_id], pc, pc + AOT_SITE_LEN(site),
        cv, args, AOT_SITE_X(site), AOT_SITE_DST(site), out_ret, NULL);
}

/* A register-convention callee that cannot start at once (stack, depth or fuel limit). */
AotRes ibex_aot_reg_slow(VmState *vm, CallFrame *fp, uint64_t cv, uint64_t tv,
    uint64_t a0, uint64_t a1, uint64_t a2, uint64_t a3) {
    const CallFrame *nxt = fp + 1;
    FuncExecMeta *fm = &vm->funcs[fp->fn_id];
    uint32_t post_pc = (uint32_t)(nxt->saved_ip - fm->code);
    uint64_t args[4] = { a0, a1, a2, a3 }, ret = ETAG_UNDEFINED;
    int32_t st = aot_compact_call_finish(vm, fp, fm, post_pc - nxt->call_len, post_pc, cv, tv,
        ETAG_UNDEFINED, ETAG_UNDEFINED, args, nxt->argc, nxt->dst_reg, 0, 0, &ret);
    vm->aot_depth++; /* the compiled caller takes one level off after every call */
    return (AotRes){ ret, st };
}
