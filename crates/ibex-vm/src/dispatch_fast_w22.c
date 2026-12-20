/*
 * Wave 22 C fast-path helpers:
 *   1. Zero-FFI `new Promise(executor)` nursery allocation (`PromiseCell` + direct
 *      `PromiseResolveDirect` / `PromiseRejectDirect` `NativeFnCell`s with `FLAG_NF_BOUND_PTR`)
 *      and JIT-aware executor / microtask drain trampolines.
 *   2. Extended RegExp & String C fast paths.
 */
#include "dispatch_abi.h"
#include "dispatch_fast_inline.h"
#include <string.h>
#if defined(IBEX_JIT) && defined(__SSE2__)
#include <emmintrin.h>
#elif defined(IBEX_ARM64_INTERP_FAST_PATHS)
#include <arm_neon.h>
#endif

extern int32_t ibex_dispatch_enter(
    VmState *vm,
    const uint8_t *ip,
    uint64_t *regs,
    uint8_t *cage,
    Pic4 *ics,
    uint32_t budget
);
extern uint32_t ibex_slow_iter_extract_result(VmState *vm, uint64_t res, uint64_t *out) IBEX_COLD;

/*
 * Pure-C `new Promise(executor)` trampoline for JS closure executors in the active module.
 * Allocates `(PromiseCell, resolveFn, rejectFn)` in a single 72-byte nursery bump with ZERO
 * Rust FFI and ZERO `BoundCallback` side-table entries when nursery space is available.
 * Returns: 0 = bail before running executor, 1 = completed (*out_res = promise), 2 = OOM/budget.
 */
int ibex_try_construct_promise_fast(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    const uint8_t *ret_ip,
    uint64_t exec_v,
    uint32_t *io_budget,
    uint64_t *out_res
) {
    if (__builtin_expect(vm->gc_stress != 0u
        || vm->fuel_remaining_u64 != UINT64_MAX
        || (exec_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    const uint8_t *cl = cage + (uint32_t)exec_v;
    uint64_t cw0; memcpy(&cw0, cl, 8);
    if (__builtin_expect((uint8_t)cw0 != CELL_CLOSURE, 0)) return 0;
    uint32_t cl_mod; memcpy(&cl_mod, cl + OFF_CL_MOD_ID, 4);
    uint32_t efid = (uint32_t)(cw0 >> 32);
    if (__builtin_expect(cl_mod != vm->cur_module_id || efid >= vm->num_funcs, 0)) return 0;
    FuncExecMeta *efm = &vm->funcs[efid];
    if (__builtin_expect(efm->code == NULL
        || (efm->flags & FUNC_FLAG_CLASS_CTOR) != 0u
        || (efm->aot_fn != NULL && vm->aot_depth >= IBEX_AOT_MAX_DEPTH), 0)) return 0;

    uint32_t enregs = (efm->num_regs > 2u) ? (uint32_t)efm->num_regs : 2u;
    if (__builtin_expect(fp + 2 >= vm->frames_end
        || (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) < 4u + (size_t)enregs, 0)) return 0;

    uint32_t budget = *io_budget;

    uint64_t p_v = ETAG_UNDEFINED, r1_v = ETAG_UNDEFINED, r2_v = ETAG_UNDEFINED;
    uint32_t total_sz = SIZE_PROMISE_CELL + SIZE_NATIVE_FN_CELL * 2u;
    if (__builtin_expect(vm->empty_str != 0u
        && vm->promise_proto != 0u
        && vm->function_proto != 0u
        && vm->nursery_end >= vm->nursery_ptr
        && (vm->nursery_end - vm->nursery_ptr) >= total_sz, 1)) {
        uint32_t p_off = vm->nursery_ptr;
        uint32_t r1_off = p_off + SIZE_PROMISE_CELL;
        uint32_t r2_off = r1_off + SIZE_NATIVE_FN_CELL;
        vm->nursery_ptr = r2_off + SIZE_NATIVE_FN_CELL;

        uint8_t *pc = cage + p_off;
        uint64_t pw0 = (uint64_t)CELL_PROMISE;
        uint64_t pw1 = (uint64_t)vm->promise_proto | ((uint64_t)SV_UNDEFINED << 32);
        uint64_t pw2 = 0ull;
        memcpy(pc, &pw0, 8);
        memcpy(pc + 8, &pw1, 8);
        memcpy(pc + 16, &pw2, 8);

        uint64_t nf1_w0 = (uint64_t)(CELL_NATIVE_FN | FLAG_NF_BOUND_PTR)
            | ((uint64_t)BID_PROMISE_RESOLVE_DIRECT << 32);
        uint64_t nf_w1 = (uint64_t)vm->function_proto | ((uint64_t)p_off << 32);
        uint64_t nf_w2 = (uint64_t)vm->empty_str << 32;
        uint8_t *n1 = cage + r1_off;
        memcpy(n1, &nf1_w0, 8);
        memcpy(n1 + 8, &nf_w1, 8);
        memcpy(n1 + 16, &nf_w2, 8);

        uint64_t nf2_w0 = (uint64_t)(CELL_NATIVE_FN | FLAG_NF_BOUND_PTR)
            | ((uint64_t)BID_PROMISE_REJECT_DIRECT << 32);
        uint8_t *n2 = cage + r2_off;
        memcpy(n2, &nf2_w0, 8);
        memcpy(n2 + 8, &nf_w1, 8);
        memcpy(n2 + 16, &nf_w2, 8);

        p_v = PTAG_OBJECT | (uint64_t)p_off;
        r1_v = PTAG_OBJECT | (uint64_t)r1_off;
        r2_v = PTAG_OBJECT | (uint64_t)r2_off;
        /* @ref LLP 0032.002#2.4 — no guest entry or collection until the
         * verified executor finishes or we return to ordinary dispatch. */
        enum { AWAIT_EXECUTOR = 16 }; /* modules_rt/await_executor.rs */
        if (efm->init_kind == AWAIT_EXECUTOR && !efm->aot_fn &&
#ifdef IBEX_JIT
            vm->jit_fns && !vm->jit_fns[efid] && vm->jit_hotness &&
            vm->jit_hotness[efid] == UINT16_MAX &&
#endif
            (uint16_t)(cw0 >> 16) == 1u &&
            vm->nursery_end - vm->nursery_ptr >= 32u) {
            uint32_t input;
            memcpy(&input, cl + 24, 4);
            uint32_t off = vm->nursery_ptr;
            uint32_t callback[8] = {
                CELL_CLOSURE | (2u << 16), efm->init_data, vm->function_proto, 0,
                0, cl_mod, r1_off, r2_off
            };
            _Static_assert(STAG_OBJECT == 0u, "compressed resolver offsets");
            memcpy(cage + off, callback, sizeof(callback));
            vm->nursery_ptr = off + sizeof(callback);
            uint64_t args[] = { unpack_sv(cage, input), PTAG_OBJECT | (uint64_t)off, r2_v };
            uint64_t result;
            if (ibex_try_await_promise_pending_fast(vm, cage, args, 3, &result)) {
                vm->return_val = ETAG_UNDEFINED;
                vm->fuel_budget_left = budget;
                *out_res = p_v;
                return 1;
            }
            /* A miss neither allocates nor publishes the callback. */
            vm->nursery_ptr = off;
        }
    }

    /* Root executor on a synthetic holder frame across allocation & executor call. */
    uint64_t *hregs = fp->regs + fp->num_regs;
    hregs[0] = exec_v;
    hregs[1] = ETAG_UNDEFINED;
    hregs[2] = ETAG_UNDEFINED;
    hregs[3] = ETAG_UNDEFINED;

    CallFrame *hfp = fp + 1;
    hfp->saved_ip = ret_ip;
    hfp->saved_regs = fp->regs;
    hfp->saved_ics = NULL;
    hfp->regs = hregs;
    hfp->closure = fp->closure;
    hfp->this_val = fp->this_val;
    uint64_t hfmeta = (uint64_t)fp->fn_id | ((uint64_t)4u << 32);
    memcpy(&hfp->fn_id, &hfmeta, 8);
    hfp->argc = 0u;
    hfp->mod_id = fp->mod_id;

    CallFrame *prev_entry_fp = vm->entry_fp;
    const uint8_t *prev_cur_ip = vm->cur_ip;
    if (p_v == ETAG_UNDEFINED) {
        vm->fp = hfp;
        vm->cur_ip = ret_ip;
        vm->fuel_budget_left = budget;
        int32_t ok = ibex_slow_alloc_promise_pair(vm, &p_v, &r1_v, &r2_v);
        cage = vm->cage_base;
        budget = vm->fuel_budget_left;
        if (__builtin_expect(!ok || vm->status != DISPATCH_OK, 0)) {
            vm->fp = fp;
            vm->cur_ip = prev_cur_ip;
            *io_budget = budget;
            return 2;
        }
    }
    hregs[1] = p_v;
    hregs[2] = r1_v;
    hregs[3] = r2_v;

    CallFrame *efp = hfp + 1;
    uint64_t *eregs = hregs + 4;
    eregs[0] = r1_v;
    eregs[1] = r2_v;
    if (enregs > 2u) fill_undef_regs(eregs, 2u, enregs);

    efp->saved_ip = NULL;
    efp->saved_regs = NULL;
    efp->saved_ics = NULL;
    efp->regs = eregs;
    efp->closure = hregs[0];
    efp->this_val = ETAG_UNDEFINED;
    uint64_t efmeta = (uint64_t)efid | ((uint64_t)enregs << 32);
    memcpy(&efp->fn_id, &efmeta, 8);
    efp->argc = 2u;
    efp->mod_id = cl_mod;

    vm->fp = efp;
    vm->entry_fp = efp;
    vm->cur_ip = efm->code;
    vm->status = DISPATCH_OK;
    uint64_t exec_ret = ETAG_UNDEFINED;
    int32_t st;
    if (efm->aot_fn != NULL) {
        vm->aot_depth++;
        vm->fuel_budget_left = budget;
        st = efm->aot_fn(vm, efp, &exec_ret);
        vm->aot_depth--;
        budget = vm->fuel_budget_left;
#ifdef IBEX_JIT
    } else if (vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
        IbexAotFn jf = vm->jit_fns[efid];
        if (jf == NULL && vm->jit_hotness != NULL) {
            uint16_t hc = vm->jit_hotness[efid];
            if (hc != 0xffffu && --vm->jit_hotness[efid] == 0u) {
                vm->fp = hfp;
                vm->cur_ip = ret_ip;
                vm->fuel_budget_left = budget;
                jf = ibex_slow_jit_compile(vm, efid);
                cage = vm->cage_base;
                budget = vm->fuel_budget_left;
                efp->closure = hregs[0];
                eregs[0] = hregs[2];
                eregs[1] = hregs[3];
                vm->fp = efp;
            }
        }
        if (jf != NULL) {
            vm->jit_depth++;
            vm->fuel_budget_left = budget;
            st = jf(vm, efp, &exec_ret);
            vm->jit_depth--;
            budget = vm->fuel_budget_left;
        } else {
            st = ibex_dispatch_enter(vm, efm->code, eregs, cage, efm->ics, budget);
            budget = vm->fuel_budget_left;
        }
#endif
    } else {
        st = ibex_dispatch_enter(vm, efm->code, eregs, cage, efm->ics, budget);
        budget = vm->fuel_budget_left;
    }
    if (__builtin_expect(st == DISPATCH_THROW, 0)) {
        uint64_t exc = vm->exception;
        vm->fp = hfp;
        vm->entry_fp = prev_entry_fp;
        vm->cur_ip = ret_ip;
        vm->fuel_budget_left = budget;
        ibex_slow_reject_promise_exc(vm, hregs[3], exc);
        budget = vm->fuel_budget_left;
        if (__builtin_expect(vm->status != DISPATCH_OK, 0)) {
            vm->fp = fp;
            vm->cur_ip = prev_cur_ip;
            *io_budget = budget;
            return 2;
        }
    } else if (__builtin_expect(st != DISPATCH_OK, 0)) {
        vm->status = st;
        vm->entry_fp = prev_entry_fp;
        vm->fp = fp;
        vm->cur_ip = prev_cur_ip;
        *io_budget = budget;
        return 2;
    }
    *out_res = hregs[1];
    vm->entry_fp = prev_entry_fp;
    vm->fp = fp;
    vm->cur_ip = prev_cur_ip;
    *io_budget = budget;
    return 1;
}

/*
 * Pure-C fast microtask drain loop (`drain_microtasks_stepped` fast path when
 * `!allow_pause && roots.microtasks.is_empty() && fuel_remaining_u64 == UINT64_MAX && !profiler`).
 * Drain direct adoptions and at most one JS callback. Only Rust can see whether the callback
 * enqueued work ahead of the next staged job.
 *
 * Returns: 0 = progress, 1 = needs Rust fallback (remaining jobs left in `c_microtasks[0..len]`),
 * <0 = dispatch error `-status` (throw/OOM/budget).
 */
int32_t ibex_try_drain_c_microtasks_fast(VmState *vm, CallFrame *base_fp, uint64_t *base_regs) {
    if (__builtin_expect(vm->fuel_remaining_u64 != UINT64_MAX
        || vm->gc_stress != 0u
        || vm->funcs == NULL, 0)) {
        return 1;
    }
    uint32_t budget = vm->fuel_budget_left;
    if (budget == 0u) budget = 0x0fffffffu;
    CallFrame *prev_entry_fp = vm->entry_fp;
    CallFrame *prev_fp = vm->fp;
    const uint8_t *prev_cur_ip = vm->cur_ip;

    uint32_t head = 0u;
    while (head < vm->c_microtasks_len) {
        uint8_t *cage = vm->cage_base;
        CMicrotaskJob job = vm->c_microtasks[head];
        vm->c_microtasks[head].callback = ETAG_UNDEFINED;
        vm->c_microtasks[head].arg = ETAG_UNDEFINED;
        vm->c_microtasks[head].child = 0u;
        vm->c_microtasks[head].pad = 0u;
        head++;
        if (head == vm->c_microtasks_len) {
            head = 0u;
            vm->c_microtasks_len = 0u;
        } else if (head >= 32u || vm->c_microtasks_len >= vm->c_microtasks_cap - 16u) {
            uint32_t rem = vm->c_microtasks_len - head;
            memmove(&vm->c_microtasks[0], &vm->c_microtasks[head], (size_t)rem * sizeof(CMicrotaskJob));
            for (uint32_t i = rem; i < vm->c_microtasks_len; i++) {
                vm->c_microtasks[i].callback = ETAG_UNDEFINED;
                vm->c_microtasks[i].arg = ETAG_UNDEFINED;
                vm->c_microtasks[i].child = 0u;
                vm->c_microtasks[i].pad = 0u;
            }
            vm->c_microtasks_len = rem;
            head = 0u;
        }

        /* Case A: callback == undefined && child != 0 -> direct Promise adoption! */
        if (job.callback == ETAG_UNDEFINED && job.child != 0u) {
            uint64_t dummy = ETAG_UNDEFINED;
            uint64_t arg_buf[1] = { job.arg };
            int rk = ibex_try_bound_promise_resolve_fast(vm, cage, job.child, arg_buf, 1u, &dummy);
            if (__builtin_expect(rk == 2, 1)) continue;
            uint32_t rem = vm->c_microtasks_len - head;
            if (rem > 0u) {
                memmove(&vm->c_microtasks[1], &vm->c_microtasks[head], (size_t)rem * sizeof(CMicrotaskJob));
            }
            for (uint32_t i = rem + 1u; i < vm->c_microtasks_len; i++) {
                vm->c_microtasks[i].callback = ETAG_UNDEFINED;
                vm->c_microtasks[i].arg = ETAG_UNDEFINED;
                vm->c_microtasks[i].child = 0u;
                vm->c_microtasks[i].pad = 0u;
            }
            vm->c_microtasks[0] = job;
            vm->c_microtasks_len = rem + 1u;
            vm->fp = prev_fp; vm->entry_fp = prev_entry_fp; vm->cur_ip = prev_cur_ip;
            vm->fuel_budget_left = budget;
            return 1;
        }

        /* Case B: same-module verified ClosureCell with no child Promise (99% of async/await steps)! */
        if (__builtin_expect((job.callback & PTAG_MASK) == PTAG_OBJECT && job.child == 0u, 1)) {
            const uint8_t *cl = cage + (uint32_t)job.callback;
            uint64_t cw0; memcpy(&cw0, cl, 8);
            uint32_t cmod; memcpy(&cmod, cl + OFF_CL_MOD_ID, 4);
            uint32_t cfid = (uint32_t)(cw0 >> 32);
            if (__builtin_expect((uint8_t)cw0 == CELL_CLOSURE
                && cmod == vm->cur_module_id
                && cfid < vm->num_funcs
                && vm->funcs[cfid].code != NULL
                && (vm->funcs[cfid].flags & FUNC_FLAG_CLASS_CTOR) == 0u, 1)) {
                /* Compact if head > 0 so any Rust slow call inside the closure sees a 0-based queue! */
                if (head > 0u) {
                    uint32_t rem = vm->c_microtasks_len - head;
                    memmove(&vm->c_microtasks[0], &vm->c_microtasks[head], (size_t)rem * sizeof(CMicrotaskJob));
                    for (uint32_t i = rem; i < vm->c_microtasks_len; i++) {
                        vm->c_microtasks[i].callback = ETAG_UNDEFINED;
                        vm->c_microtasks[i].arg = ETAG_UNDEFINED;
                        vm->c_microtasks[i].child = 0u;
                        vm->c_microtasks[i].pad = 0u;
                    }
                    vm->c_microtasks_len = rem;
                    head = 0u;
                }
                FuncExecMeta *cfm = &vm->funcs[cfid];
                uint16_t nregs = cfm->num_regs;
                uint16_t fregs = (nregs > 1u) ? nregs : 1u;
                base_regs[0] = job.arg;
                if (fregs > 1u) fill_undef_regs(base_regs, 1u, fregs);
                base_fp->saved_ip = NULL;
                base_fp->saved_regs = NULL;
                base_fp->saved_ics = NULL;
                base_fp->regs = base_regs;
                base_fp->closure = job.callback;
                base_fp->this_val = ETAG_UNDEFINED;
                uint64_t fmeta = (uint64_t)cfid | ((uint64_t)fregs << 32);
                memcpy(&base_fp->fn_id, &fmeta, 8);
                base_fp->argc = 1u;
                base_fp->mod_id = cmod;

                vm->fp = base_fp;
                vm->entry_fp = base_fp;
                vm->cur_ip = cfm->code;
                vm->status = DISPATCH_OK;
                int32_t st;
                uint64_t cb_ret = ETAG_UNDEFINED;
                if (cfm->aot_fn != NULL && vm->aot_depth < IBEX_AOT_MAX_DEPTH) {
                    vm->aot_depth++;
                    vm->fuel_budget_left = budget;
                    st = cfm->aot_fn(vm, base_fp, &cb_ret);
                    vm->aot_depth--;
                    budget = vm->fuel_budget_left;
#ifdef IBEX_JIT
                } else if (vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
                    IbexAotFn jf = vm->jit_fns[cfid];
                    if (jf == NULL && vm->jit_hotness != NULL) {
                        uint16_t hc = vm->jit_hotness[cfid];
                        if (hc != 0xffffu && --vm->jit_hotness[cfid] == 0u) {
                            vm->fuel_budget_left = budget;
                            jf = ibex_slow_jit_compile(vm, cfid);
                            cage = vm->cage_base;
                            budget = vm->fuel_budget_left;
                        }
                    }
                    if (jf != NULL) {
                        vm->jit_depth++;
                        vm->fuel_budget_left = budget;
                        st = jf(vm, base_fp, &cb_ret);
                        vm->jit_depth--;
                        budget = vm->fuel_budget_left;
                    } else {
                        st = ibex_dispatch_enter(vm, cfm->code, base_regs, cage, cfm->ics, budget);
                        budget = vm->fuel_budget_left;
                    }
#endif
                } else {
                    st = ibex_dispatch_enter(vm, cfm->code, base_regs, cage, cfm->ics, budget);
                    budget = vm->fuel_budget_left;
                }
                if (__builtin_expect(st == DISPATCH_OK, 1)) break;
                vm->fp = prev_fp; vm->entry_fp = prev_entry_fp; vm->cur_ip = prev_cur_ip;
                vm->status = st;
                return -st;
            }
        }

        uint32_t rem = vm->c_microtasks_len - head;
        if (rem > 0u) {
            memmove(&vm->c_microtasks[1], &vm->c_microtasks[head], (size_t)rem * sizeof(CMicrotaskJob));
        }
        for (uint32_t i = rem + 1u; i < vm->c_microtasks_len; i++) {
            vm->c_microtasks[i].callback = ETAG_UNDEFINED;
            vm->c_microtasks[i].arg = ETAG_UNDEFINED;
            vm->c_microtasks[i].child = 0u;
            vm->c_microtasks[i].pad = 0u;
        }
        vm->c_microtasks[0] = job;
        vm->c_microtasks_len = rem + 1u;
        vm->fp = prev_fp; vm->entry_fp = prev_entry_fp; vm->cur_ip = prev_cur_ip;
        vm->fuel_budget_left = budget;
        return 1;
    }

    vm->fp = prev_fp;
    vm->entry_fp = prev_entry_fp;
    vm->cur_ip = prev_cur_ip;
    vm->fuel_budget_left = budget;
    return 0;
}

static inline int w22_ascii_eq(const uint8_t *s, const uint8_t *lit, uint32_t len, uint32_t icase) {
    if (!icase) return memcmp(s, lit, len) == 0;
    for (uint32_t i = 0u; i < len; i++) {
        uint8_t c = s[i];
        if (c >= (uint8_t)'A' && c <= (uint8_t)'Z') c = (uint8_t)(c + 32u);
        if (c != lit[i]) return 0;
    }
    return 1;
}

/*
 * Wave 22 RegExpFastEntry kinds 12..15 for non-global/non-sticky RegExp.prototype.test / exec /
 * String.prototype.match / String.prototype.replace (1-byte strings, unlimited fuel).
 * Returns: 1 = handled (*out_res set), 0 = fallback to Rust.
 */
int ibex_try_regexp_w22_fast(
    const VmState *vm, const RegExpFastEntry *fe,
    uint32_t bid,
    const uint8_t *sdata,
    uint32_t slen,
    uint64_t *out_res
) {
    (void)vm;
    uint32_t kind = fe->kind;
    if (kind == 12u && fe->lit_ptr != NULL) {
        /* Anchored prefix + fixed-repeat ASCII class + `$` (`/^#[0-9a-fA-F]{6}$/`). */
        uint32_t plen = fe->aux & 0xffu;
        uint32_t rep = (fe->aux >> 8) & 0xffu;
        uint32_t icase = (fe->aux >> 16) & 1u;
        if (slen != plen + rep || !w22_ascii_eq(sdata, fe->lit_ptr, plen, icase)) {
            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
            return 1;
        }
        uint64_t m0 = fe->mask_lo, m1 = fe->mask_hi;
        for (uint32_t i = plen; i < slen; i++) {
            uint8_t ch = sdata[i];
            if (ch >= 128u || (((((ch < 64u) ? m0 : m1) >> (ch & 63u)) & 1ull) == 0ull)) {
                *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                return 1;
            }
        }
        if (bid == BID_REGEXP_TEST) {
            *out_res = ETAG_TRUE;
            return 1;
        }
        return 0;
    }
    if (kind == 13u && fe->lit_ptr != NULL) {
        /* `(^|[CLASS])<ascii-lit>$` (`/(^|[\t\n\f\r "'(),/:;[\]{}])url$/i`). */
        uint32_t llen = fe->aux & 0xffu;
        uint32_t icase = (fe->aux >> 8) & 1u;
        if (slen < llen || !w22_ascii_eq(sdata + (slen - llen), fe->lit_ptr, llen, icase)) {
            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
            return 1;
        }
        if (slen > llen) {
            uint8_t prev = sdata[slen - llen - 1u];
            if (prev >= 128u || (((((prev < 64u) ? fe->mask_lo : fe->mask_hi) >> (prev & 63u)) & 1ull) == 0ull)) {
                *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                return 1;
            }
        }
        if (bid == BID_REGEXP_TEST) {
            *out_res = ETAG_TRUE;
            return 1;
        }
        return 0;
    }
    if (kind == 14u && fe->lit_ptr != NULL) {
        /* Unanchored leading ASCII literal prefix reject (`/var\((--[a-z0-9-]+)\)/i`). */
        uint32_t llen = fe->aux & 0xffu;
        uint32_t icase = (fe->aux >> 8) & 1u;
        if (slen < llen) {
            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
            return 1;
        }
        const uint8_t *lp = fe->lit_ptr;
        uint8_t c0 = lp[0];
        uint32_t limit = slen - llen + 1u;
        if (!icase) {
            const uint8_t *p = sdata;
            const uint8_t *end = sdata + limit;
            while (p < end) {
                const uint8_t *hit = (const uint8_t *)memchr(p, c0, (size_t)(end - p));
                if (!hit) {
                    *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                    return 1;
                }
                if (memcmp(hit + 1, lp + 1, llen - 1u) == 0) return 0;
                p = hit + 1;
            }
            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
            return 1;
        } else {
            uint8_t c0u = (c0 >= (uint8_t)'a' && c0 <= (uint8_t)'z') ? (uint8_t)(c0 - 32u) : c0;
            uint32_t i = 0;
#if defined(IBEX_JIT) && defined(__SSE2__)
            /* @ref LLP 0003#2 — test only complete candidate starts. A hit
             * still needs the original literal comparison and the matcher. */
            const __m128i lo = _mm_set1_epi8((char)c0);
            const __m128i hi = _mm_set1_epi8((char)c0u);
            for (; vm->jit_stubs && limit - i >= 16u; i += 16) {
                __m128i lanes;
                memcpy(&lanes, sdata + i, 16u);
                uint32_t mask = (uint32_t)_mm_movemask_epi8(_mm_or_si128(
                    _mm_cmpeq_epi8(lanes, lo), _mm_cmpeq_epi8(lanes, hi)));
                while (mask) {
                    unsigned j = (unsigned)__builtin_ctz(mask);
                    if (w22_ascii_eq(sdata + i + j + 1u, lp + 1u, llen - 1u, 1u)) return 0;
                    mask &= mask - 1;
                }
            }
#elif defined(IBEX_ARM64_INTERP_FAST_PATHS)
            /* @ref LLP 0003#2 — kind 14 has at least two literal bytes.
             * Folding bit 5 can alias punctuation, so check the full prefix
             * at each candidate. Both loads end within the subject. */
            const uint8x16_t bit = vdupq_n_u8(0x20);
            const uint8x16_t first = vdupq_n_u8(c0 | 0x20);
            const uint8x16_t second = vdupq_n_u8(lp[1] | 0x20);
            for (; limit - i >= 16u; i += 16) {
                uint8x16_t a = vorrq_u8(vld1q_u8(sdata + i), bit);
                uint8x16_t b = vorrq_u8(vld1q_u8(sdata + i + 1u), bit);
                uint8x16_t hits = vandq_u8(vceqq_u8(a, first), vceqq_u8(b, second));
                /* On little-endian ARM each candidate occupies four bits,
                 * starting with the low nibble for the first byte. */
                uint8x8_t packed = vshrn_n_u16(vreinterpretq_u16_u8(hits), 4);
                uint64_t mask = vget_lane_u64(vreinterpret_u64_u8(packed), 0);
                while (mask) {
                    unsigned shift = (unsigned)__builtin_ctzll(mask);
                    if (w22_ascii_eq(sdata + i + shift / 4u, lp, llen, 1u)) return 0;
                    mask &= ~(15ull << shift);
                }
            }
#endif
            for (; i < limit; i++) {
                uint8_t ch = sdata[i];
                if ((ch == c0 || ch == c0u) && w22_ascii_eq(sdata + i + 1u, lp + 1u, llen - 1u, 1u)) {
                    return 0;
                }
            }
            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
            return 1;
        }
    }
    if (kind == 15u && fe->lit_ptr != NULL) {
        /* `^[SIGN]?<p0><p1>[HEX]+$` (`/^[-+]?0x[a-fA-F0-9]+$/`). */
        uint64_t sm0, sm1;
        memcpy(&sm0, fe->lit_ptr, 8);
        memcpy(&sm1, fe->lit_ptr + 8, 8);
        uint32_t pos = 0u;
        if (slen == 0u) {
            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
            return 1;
        }
        uint8_t ch0 = sdata[0];
        if (ch0 < 128u && ((((ch0 < 64u) ? sm0 : sm1) >> (ch0 & 63u)) & 1ull)) {
            pos = 1u;
        }
        if (slen < pos + 3u || sdata[pos] != fe->lit_ptr[16] || sdata[pos + 1u] != fe->lit_ptr[17]) {
            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
            return 1;
        }
        uint64_t hm0 = fe->mask_lo, hm1 = fe->mask_hi;
        for (uint32_t i = pos + 2u; i < slen; i++) {
            uint8_t ch = sdata[i];
            if (ch >= 128u || (((((ch < 64u) ? hm0 : hm1) >> (ch & 63u)) & 1ull) == 0ull)) {
                *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                return 1;
            }
        }
        if (bid == BID_REGEXP_TEST) {
            *out_res = ETAG_TRUE;
            return 1;
        }
        return 0;
    }
    return 0;
}

/*
 * Pure-C fast path for `IterRest(575)` on built-in Array/Map/Set iterators (`const [a, ...rest] = xs`).
 */
int ibex_try_iter_rest_fast(
    VmState *vm,
    uint8_t *cage,
    uint64_t iter_v,
    uint64_t next_v,
    uint64_t *out_val
) {
    if (__builtin_expect(vm->gc_stress != 0u
        || vm->iter_obj_shape == 0u
        || (iter_v & PTAG_MASK) != PTAG_OBJECT
        || (next_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    uint64_t nhdr; memcpy(&nhdr, cage + (uint32_t)next_v, 8);
    if (__builtin_expect(((uint32_t)nhdr & 0xffu) != CELL_NATIVE_FN
        || (uint32_t)(nhdr >> 32) != BID_ITERATOR_NEXT, 0)) return 0;
    uint8_t *it = cage + (uint32_t)iter_v;
    uint64_t ihdr; memcpy(&ihdr, it, 8);
    if (__builtin_expect(((uint32_t)ihdr & 0xffu) != CELL_OBJECT
        || (uint32_t)(ihdr >> 32) != vm->iter_obj_shape, 0)) return 0;
    uint32_t *isl = (uint32_t *)(it + 16);
    uint32_t kind_sv = isl[2];
    if ((kind_sv & 7u) != STAG_SMI) return 0;
    int32_t kind_raw = (int32_t)kind_sv >> 3;
    if ((kind_raw & 256) != 0) {
        if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < 56u) return 0;
        uint32_t sva_off = vm->nursery_ptr, arr_off = sva_off + 32u;
        vm->nursery_ptr = arr_off + 24u;
        uint8_t *sva = cage + sva_off, *ar = cage + arr_off;
        uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | (4ull << 32), sw1 = 0ull;
        uint64_t se = (uint64_t)SV_EMPTY | ((uint64_t)SV_EMPTY << 32);
        memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8); memcpy(sva + 16, &se, 8); memcpy(sva + 24, &se, 8);
        uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16)), aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32), aw2 = (uint64_t)vm->empty_shape_id << 32;
        memcpy(ar, &aw0, 8); memcpy(ar + 8, &aw1, 8); memcpy(ar + 16, &aw2, 8);
        *out_val = PTAG_OBJECT | (uint64_t)arr_off;
        return 1;
    }
    if (kind_raw != 0) return 0;
    uint32_t tgt_sv = isl[0];
    if ((tgt_sv & 7u) != STAG_OBJECT) return 0;
    const uint8_t *src = cage + (tgt_sv & ~7u);
    uint64_t shdr; memcpy(&shdr, src, 8);
    uint32_t smeta = (uint32_t)shdr, slen = (uint32_t)(shdr >> 32);
    uint32_t st_off, props;
    memcpy(&st_off, src + 12, 4); memcpy(&props, src + 16, 4);
    uint32_t ek = smeta >> 16;
    if ((smeta & (0xffu | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY || props != 0u || ek > 2u) return 0;
    uint32_t idx = ((isl[1] & 7u) == STAG_SMI) ? (uint32_t)((int32_t)isl[1] >> 3) : 0u;
    uint32_t rem = (idx < slen) ? (slen - idx) : 0u;
    if (rem > 128u) return 0;
    if (rem == 0u) {
        if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < 56u) return 0;
        uint32_t sva_off = vm->nursery_ptr, arr_off = sva_off + 32u;
        vm->nursery_ptr = arr_off + 24u;
        uint8_t *sva = cage + sva_off, *ar = cage + arr_off;
        uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | (4ull << 32), sw1 = 0ull;
        uint64_t se = (uint64_t)SV_EMPTY | ((uint64_t)SV_EMPTY << 32);
        memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8); memcpy(sva + 16, &se, 8); memcpy(sva + 24, &se, 8);
        uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16)), aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32), aw2 = (uint64_t)vm->empty_shape_id << 32;
        memcpy(ar, &aw0, 8); memcpy(ar + 8, &aw1, 8); memcpy(ar + 16, &aw2, 8);
        isl[2] = (256u << 3) | STAG_SMI; isl[0] = SV_UNDEFINED;
        *out_val = PTAG_OBJECT | (uint64_t)arr_off;
        return 1;
    }
    if (st_off == 0u) return 0;
    const uint8_t *st = cage + st_off;
    uint32_t st_len; memcpy(&st_len, st + 8, 4);
    if (slen > st_len) return 0;
    uint32_t cap = (rem < 4u) ? 4u : rem;
    if (ek == 0u) {
        uint32_t da_sz = (16u + cap * 8u + 7u) & ~7u;
        if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < da_sz + 24u) return 0;
        uint32_t da_off = vm->nursery_ptr, arr_off = da_off + da_sz;
        vm->nursery_ptr = arr_off + 24u;
        uint8_t *da = cage + da_off, *ar = cage + arr_off;
        uint64_t dw0 = (uint64_t)CELL_DOUBLE_ARRAY | ((uint64_t)cap << 32), dw1 = (uint64_t)rem;
        memcpy(da, &dw0, 8); memcpy(da + 8, &dw1, 8);
        memcpy(da + 16, st + 16 + (size_t)idx * 8u, (size_t)rem * 8u);
        uint64_t aw0 = (uint64_t)CELL_ARRAY | ((uint64_t)rem << 32), aw1 = (uint64_t)vm->array_proto | ((uint64_t)da_off << 32), aw2 = (uint64_t)vm->empty_shape_id << 32;
        memcpy(ar, &aw0, 8); memcpy(ar + 8, &aw1, 8); memcpy(ar + 16, &aw2, 8);
        isl[2] = (256u << 3) | STAG_SMI; isl[0] = SV_UNDEFINED;
        *out_val = PTAG_OBJECT | (uint64_t)arr_off;
        return 1;
    }
    const uint32_t *ss = (const uint32_t *)(st + 16) + idx;
    for (uint32_t i = 0u; i < rem; i++) {
        if (ss[i] == SV_EMPTY) return 0;
    }
    uint32_t sva_sz = (16u + cap * 4u + 7u) & ~7u;
    if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sva_sz + 24u) return 0;
    uint32_t sva_off = vm->nursery_ptr, arr_off = sva_off + sva_sz;
    vm->nursery_ptr = arr_off + 24u;
    uint8_t *sva = cage + sva_off, *ar = cage + arr_off;
    uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)cap << 32), sw1 = (uint64_t)rem;
    memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8);
    memcpy(sva + 16, ss, (size_t)rem * 4u);
    uint32_t emp = SV_EMPTY;
    for (uint32_t i = rem; i < cap; i++) memcpy(sva + 16 + (size_t)i * 4u, &emp, 4);
    uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16)) | ((uint64_t)rem << 32), aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32), aw2 = (uint64_t)vm->empty_shape_id << 32;
    memcpy(ar, &aw0, 8); memcpy(ar + 8, &aw1, 8); memcpy(ar + 16, &aw2, 8);
    isl[2] = (256u << 3) | STAG_SMI; isl[0] = SV_UNDEFINED;
    *out_val = PTAG_OBJECT | (uint64_t)arr_off;
    return 1;
}

/*
 * Pure-C fast path for `Array.prototype.unshift(a0..a7)` on clean dense arrays (`len <= 256`).
 */
int ibex_try_array_unshift_fast(
    VmState *vm,
    uint8_t *cage,
    uint64_t slow_this,
    const uint64_t *slow_args,
    uint32_t slow_argc,
    uint64_t *out_res
) {
    if (__builtin_expect((slow_this & PTAG_MASK) != PTAG_OBJECT
        || slow_argc > 8u
        || vm->array_push_clean_epoch != vm->proto_epoch, 0)) return 0;
    uint32_t arr_off = (uint32_t)slow_this;
    uint8_t *arr = cage + arr_off;
    uint64_t ahdr; memcpy(&ahdr, arr, 8);
    uint32_t ameta = (uint32_t)ahdr, alen = (uint32_t)(ahdr >> 32);
    if (__builtin_expect((ameta & (0xffu | FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY, 0)) return 0;
    uint32_t aproto, st_off, aprops;
    memcpy(&aproto, arr + 8, 4); memcpy(&st_off, arr + 12, 4); memcpy(&aprops, arr + 16, 4);
    if (__builtin_expect(aprops != 0u || aproto != vm->array_proto, 0)) return 0;
    if (slow_argc == 0u) { *out_res = f64_to_u64((double)alen); return 1; }
    uint32_t nlen = alen + slow_argc;
    if (nlen < alen || nlen > 256u) return 0;
    uint32_t ek = ameta >> 16;
    if (ek == 0u) {
        int all_num = 1;
        for (uint32_t i = 0u; i < slow_argc; i++) {
            if (slow_args[i] >= FIRST_TAG_BITS) { all_num = 0; break; }
        }
        if (!all_num) {
            if (alen != 0u) return 0;
            /* Empty PackedDouble array receiving non-number: transition to PackedValues below. */
            ek = 1u;
            st_off = 0u;
        } else {
            if (st_off != 0u) {
                uint8_t *st = cage + st_off;
                uint32_t cap, slen; memcpy(&cap, st + 4, 4); memcpy(&slen, st + 8, 4);
                if (slen == alen && nlen <= cap) {
                    double *ds = (double *)(st + 16);
                    if (alen > 0u) memmove(ds + slow_argc, ds, (size_t)alen * 8u);
                    for (uint32_t i = 0u; i < slow_argc; i++) ds[i] = u64_to_f64(slow_args[i]);
                    memcpy(st + 8, &nlen, 4); memcpy(arr + 4, &nlen, 4);
                    *out_res = f64_to_u64((double)nlen);
                    return 1;
                }
            }
            if (vm->gc_stress) return 0;
            uint32_t ncap = 4u;
            while (ncap < nlen) ncap <<= 1;
            uint32_t sz = (16u + ncap * 8u + 7u) & ~7u;
            if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sz) return 0;
            uint32_t noff = vm->nursery_ptr; vm->nursery_ptr = noff + sz;
            uint8_t *nst = cage + noff;
            uint64_t nh0 = (uint64_t)CELL_DOUBLE_ARRAY | ((uint64_t)ncap << 32), nh1 = (uint64_t)nlen;
            memcpy(nst, &nh0, 8); memcpy(nst + 8, &nh1, 8);
            double *ds = (double *)(nst + 16);
            for (uint32_t i = 0u; i < slow_argc; i++) ds[i] = u64_to_f64(slow_args[i]);
            if (alen > 0u) {
                if (st_off == 0u) return 0;
                uint32_t slen; memcpy(&slen, cage + st_off + 8, 4);
                if (slen != alen) return 0;
                memcpy(ds + slow_argc, cage + st_off + 16, (size_t)alen * 8u);
            }
            memcpy(arr + 4, &nlen, 4); memcpy(arr + 12, &noff, 4);
            check_write_barrier(vm, cage, arr_off, noff);
            *out_res = f64_to_u64((double)nlen);
            return 1;
        }
    }
    if (ek != 1u) return 0;
    uint32_t svs[8];
    for (uint32_t i = 0u; i < slow_argc; i++) {
        if (!try_pack_sv_fast(vm, cage, slow_args[i], &svs[i])) return 0;
    }
    if (st_off != 0u) {
        uint8_t *st = cage + st_off;
        uint32_t cap, slen; memcpy(&cap, st + 4, 4); memcpy(&slen, st + 8, 4);
        if (slen == alen && nlen <= cap) {
            uint32_t *ss = (uint32_t *)(st + 16);
            if (alen > 0u) memmove(ss + slow_argc, ss, (size_t)alen * 4u);
            for (uint32_t i = 0u; i < slow_argc; i++) {
                ss[i] = svs[i];
                check_write_barrier(vm, cage, st_off, svs[i]);
            }
            memcpy(st + 8, &nlen, 4); memcpy(arr + 4, &nlen, 4);
            *out_res = f64_to_u64((double)nlen);
            return 1;
        }
    }
    if (vm->gc_stress) return 0;
    uint32_t ncap = 4u;
    while (ncap < nlen) ncap <<= 1;
    uint32_t sz = (16u + ncap * 4u + 7u) & ~7u;
    if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sz) return 0;
    uint32_t noff = vm->nursery_ptr; vm->nursery_ptr = noff + sz;
    uint8_t *nst = cage + noff;
    uint64_t nh0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)ncap << 32), nh1 = (uint64_t)nlen;
    memcpy(nst, &nh0, 8); memcpy(nst + 8, &nh1, 8);
    uint32_t *ss = (uint32_t *)(nst + 16);
    memcpy(ss, svs, (size_t)slow_argc * 4u);
    if (alen > 0u) {
        if (st_off == 0u) return 0;
        uint32_t slen; memcpy(&slen, cage + st_off + 8, 4);
        if (slen != alen) return 0;
        memcpy(ss + slow_argc, cage + st_off + 16, (size_t)alen * 4u);
    }
    uint32_t emp = SV_EMPTY;
    for (uint32_t i = nlen; i < ncap; i++) ss[i] = emp;
    uint32_t nmeta = (ameta & 0xffffu) | (1u << 16);
    memcpy(arr, &nmeta, 4); memcpy(arr + 4, &nlen, 4); memcpy(arr + 12, &noff, 4);
    check_write_barrier(vm, cage, arr_off, noff);
    *out_res = f64_to_u64((double)nlen);
    return 1;
}

/*
 * Pure-C fast path for `Map.prototype.clear()` (215) & `Set.prototype.clear()` (224).
 */
int ibex_try_coll_clear_fast(
    const VmState *vm,
    uint8_t *cage,
    uint32_t bid,
    uint64_t slow_this,
    uint64_t *out_res
) {
    if (__builtin_expect((slow_this & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    uint8_t *col = cage + (uint32_t)slow_this;
    uint32_t cmeta; memcpy(&cmeta, col, 4);
    uint32_t exp_kind = (bid == BID_MAP_CLEAR) ? CELL_MAP : CELL_SET;
    /* @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — clearing an iterated collection retires its entries in Rust */
    if (__builtin_expect((cmeta & (0xffu | FLAG_COLL_HAS_ITER)) != exp_kind, 0)) return 0;
    uint32_t ent_off;
    memcpy(&ent_off, col + OFF_COLL_ENTRIES, 4);
    if (ent_off != 0u) {
        uint8_t *ent = cage + ent_off;
        uint32_t elen; memcpy(&elen, ent + OFF_SVA_LEN, 4);
        if (elen > 256u) return 0;
        if (elen > 0u) {
            uint32_t *sl = (uint32_t *)(ent + OFF_SVA_SLOTS);
            for (uint32_t i = 0u; i < elen; i++) sl[i] = SV_EMPTY;
            uint32_t zero = 0u;
            memcpy(ent + OFF_SVA_LEN, &zero, 4);
        }
    }
    uint32_t new_meta = cmeta & 0x0000ffffu;
    uint32_t zero = 0u;
    memcpy(col, &new_meta, 4);
    memcpy(col + OFF_HDR_EXTRA, &zero, 4);
    memcpy(col + OFF_COLL_HT, &zero, 4);
    memcpy(col + OFF_COLL_PAD, &zero, 4);
    *out_res = ETAG_UNDEFINED;
    return 1;
}

/*
 * Pure-C fast paths for `String.prototype.trimEnd` (294) and `Array.prototype.flat` (274, depth == 1).
 */
int ibex_try_str_trim_end_fast(
    VmState *vm,
    uint8_t *cage,
    uint64_t slow_this,
    uint64_t *out_res
) {
    if (__builtin_expect((slow_this & PTAG_MASK) != PTAG_STRING, 0)) return 0;
    const uint8_t *sc = cage + (uint32_t)slow_this;
    uint32_t sm; memcpy(&sm, sc, 4);
    if ((sm & FLAG_TWO_BYTE) != 0u) return 0;
    const uint8_t *sd; uint32_t sl, sb;
    if (!str_raw_view(vm, cage, sc, sm, &sd, &sl, &sb)) return 0;
    if (vm->fuel_remaining_u64 != UINT64_MAX && sl > 256u) return 0;
    uint32_t end = sl;
    while (end > 0u) {
        uint8_t c = sd[end - 1u];
        if (c == ' ' || (c >= 0x09u && c <= 0x0du)) { end--; continue; }
        if (c >= 128u) return 0;
        break;
    }
    if (end == sl) { *out_res = slow_this; return 1; }
    if (end == 0u) {
        if (vm->empty_str == 0u) return 0;
        *out_res = PTAG_STRING | (uint64_t)vm->empty_str;
        return 1;
    }
    if (end == 1u && sd[0] < 128u && vm->ascii_chars[sd[0]] != 0u) {
        *out_res = PTAG_STRING | (uint64_t)vm->ascii_chars[sd[0]];
        return 1;
    }
    if (vm->gc_stress != 0u || end > 512u) return 0;
    uint32_t sz = (16u + end + 7u) & ~7u;
    if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sz) return 0;
    uint32_t off = vm->nursery_ptr; vm->nursery_ptr = off + sz;
    uint8_t *dst = cage + off;
    uint64_t w0 = (uint64_t)CELL_STRING_INLINE | ((uint64_t)end << 32);
    uint64_t w1 = (uint64_t)end << 32;
    memcpy(dst, &w0, 8); memcpy(dst + 8, &w1, 8);
    memset(dst + 16, 0, sz - 16u);
    memcpy(dst + 16, sd, end);
    *out_res = PTAG_STRING | (uint64_t)off;
    return 1;
}

int ibex_try_array_flat1_fast(
    VmState *vm,
    uint8_t *cage,
    uint64_t slow_this,
    const uint64_t *slow_args,
    uint32_t slow_argc,
    uint64_t *out_res
) {
    if (__builtin_expect(vm->gc_stress != 0u
        || vm->fuel_remaining_u64 != UINT64_MAX
        || (slow_this & PTAG_MASK) != PTAG_OBJECT
        || vm->array_push_clean_epoch != vm->proto_epoch
        || vm->array_ctor_slot >= 256u, 0)) return 0;
    if (slow_argc >= 1u && slow_args[0] != ETAG_UNDEFINED) {
        if (slow_args[0] >= FIRST_TAG_BITS) return 0;
        double d = u64_to_f64(slow_args[0]);
        if (d != 1.0) return 0;
    }
    const uint8_t *ap_cell = cage + vm->array_proto;
    uint32_t ap_meta; memcpy(&ap_meta, ap_cell, 4);
    uint64_t live_ctor_v;
    if (__builtin_expect(!inline_read_own_slot(cage, ap_cell, ap_meta >> 16, vm->array_ctor_slot, &live_ctor_v)
        || live_ctor_v != (PTAG_OBJECT | (uint64_t)vm->array_ctor), 0)) return 0;

    const uint8_t *arr = cage + (uint32_t)slow_this;
    uint64_t ahdr; memcpy(&ahdr, arr, 8);
    uint32_t ameta = (uint32_t)ahdr, alen = (uint32_t)(ahdr >> 32);
    uint32_t aproto, st_off, aprops;
    memcpy(&aproto, arr + 8, 4); memcpy(&st_off, arr + 12, 4); memcpy(&aprops, arr + 16, 4);
    if (__builtin_expect((ameta & (0xffu | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY
        || aprops != 0u || aproto != vm->array_proto || alen > 256u, 0)) return 0;
    uint32_t ek = ameta >> 16;
    if (ek != 1u && !(ek == 0u && alen == 0u)) return 0;

    uint32_t out_svs[256];
    uint32_t out_len = 0u;
    if (alen > 0u) {
        if (st_off == 0u) return 0;
        const uint8_t *st = cage + st_off;
        uint32_t st_len; memcpy(&st_len, st + 8, 4);
        if (alen > st_len) return 0;
        const uint32_t *slots = (const uint32_t *)(st + 16);
        for (uint32_t i = 0u; i < alen; i++) {
            uint32_t sv = slots[i];
            if (sv == SV_EMPTY) return 0;
            if ((sv & STAG_MASK) == STAG_OBJECT) {
                const uint8_t *el = cage + (sv & ~7u);
                uint64_t ehdr; memcpy(&ehdr, el, 8);
                uint32_t emeta = (uint32_t)ehdr, ekind = emeta & 0xffu;
                if (ekind == CELL_PROXY) return 0;
                if (ekind == CELL_ARRAY) {
                    uint32_t elen = (uint32_t)(ehdr >> 32);
                    uint32_t eproto, est_off, eprops;
                    memcpy(&eproto, el + 8, 4); memcpy(&est_off, el + 12, 4); memcpy(&eprops, el + 16, 4);
                    uint32_t eek = emeta >> 16;
                    if ((emeta & FLAG_ARRAY_HAS_INDEX_PROPS) != 0u || eprops != 0u || eproto != vm->array_proto || eek > 1u) return 0;
                    if (elen == 0u) continue;
                    if (out_len + elen > 256u || est_off == 0u) return 0;
                    const uint8_t *est = cage + est_off;
                    uint32_t est_len; memcpy(&est_len, est + 8, 4);
                    if (elen > est_len) return 0;
                    if (eek == 1u) {
                        const uint32_t *esl = (const uint32_t *)(est + 16);
                        for (uint32_t j = 0u; j < elen; j++) {
                            if (esl[j] == SV_EMPTY) return 0;
                            out_svs[out_len++] = esl[j];
                        }
                    } else {
                        const double *ed = (const double *)(est + 16);
                        for (uint32_t j = 0u; j < elen; j++) {
                            uint32_t psv;
                            if (!try_pack_sv_fast(vm, cage, f64_to_u64(ed[j]), &psv)) return 0;
                            out_svs[out_len++] = psv;
                        }
                    }
                    continue;
                }
            }
            if (out_len >= 256u) return 0;
            out_svs[out_len++] = sv;
        }
    }
    uint32_t cap = (out_len < 4u) ? 4u : out_len;
    uint32_t sva_sz = (16u + cap * 4u + 7u) & ~7u;
    if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sva_sz + 24u) return 0;
    uint32_t sva_off = vm->nursery_ptr, arr_off = sva_off + sva_sz;
    vm->nursery_ptr = arr_off + 24u;
    uint8_t *sva = cage + sva_off, *ar = cage + arr_off;
    uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)cap << 32), sw1 = (uint64_t)out_len;
    memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8);
    if (out_len > 0u) memcpy(sva + 16, out_svs, (size_t)out_len * 4u);
    uint32_t emp = SV_EMPTY;
    for (uint32_t i = out_len; i < cap; i++) memcpy(sva + 16 + (size_t)i * 4u, &emp, 4);
    uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16)) | ((uint64_t)out_len << 32);
    uint64_t aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32);
    uint64_t aw2 = ((uint64_t)vm->empty_shape_id) << 32;
    memcpy(ar, &aw0, 8); memcpy(ar + 8, &aw1, 8); memcpy(ar + 16, &aw2, 8);
    *out_res = PTAG_OBJECT | (uint64_t)arr_off;
    return 1;
}

/*
 * Pure-C fast paths for `Symbol.for(str)` (241) and 1-arg `Object.create(protoObj)` (15),
 * backed by synthetic sentinel keys in `vm->by_val_get` (`0xFFFF_FFF9` / `0xFFFF_FFFA`).
 */
int ibex_try_symbol_for_fast(
    const VmState *vm,
    uint8_t *cage,
    const uint64_t *slow_args,
    uint32_t slow_argc,
    uint64_t *out_res
) {
    if (__builtin_expect(slow_argc < 1u || (slow_args[0] & PTAG_MASK) != PTAG_STRING, 0)) return 0;
    const ByValEntry *be = inline_by_val_lookup_2way(vm, cage, vm->by_val_get, 0xfffffff9u, (uint32_t)slow_args[0]);
    if (__builtin_expect(be != NULL && be->slot_kind != 0u, 1)) {
        *out_res = ETAG_SYMBOL | (uint64_t)be->slot_kind;
        return 1;
    }
    return 0;
}

int ibex_try_object_create_proto_fast(
    VmState *vm,
    uint8_t *cage,
    uint64_t proto_v,
    uint64_t *out_res
) {
    if (__builtin_expect(vm->gc_stress != 0u
        || (proto_v & PTAG_MASK) != PTAG_OBJECT
        || vm->nursery_end < vm->nursery_ptr
        || vm->nursery_end - vm->nursery_ptr < 32u, 0)) return 0;
    uint32_t proto_off = (uint32_t)proto_v;
    const ByValEntry *be = inline_by_val_get_raw_4way(vm->by_val_get, 0xfffffffau, proto_off);
    if (__builtin_expect(be == NULL || be->slot_kind == 0u || be->new_shape_id != vm->proto_epoch, 0)) return 0;
    if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < 32u) return 0;
    uint32_t off = vm->nursery_ptr;
    vm->nursery_ptr = off + 32u;
    uint8_t *p = cage + off;
    uint64_t w0 = (uint64_t)(CELL_OBJECT | (4u << 16)) | ((uint64_t)be->slot_kind << 32);
    uint64_t w1 = ((uint64_t)proto_off) << 32;
    uint64_t w2 = (uint64_t)SV_EMPTY | ((uint64_t)SV_EMPTY << 32);
    memcpy(p, &w0, 8);
    memcpy(p + 8, &w1, 8);
    memcpy(p + 16, &w2, 8);
    memcpy(p + 24, &w2, 8);
    *out_res = PTAG_OBJECT | (uint64_t)off;
    return 1;
}

/*
 * Pure-C `OP_ITER_NEXT` trampoline for JS closure `.next()` iterators (e.g. generator `*#e()`).
 * Avoids Rust FFI + `call_value` re-entry on every `for (let x of gen())` step when `.next` is a
 * verified same-module `CELL_CLOSURE` returning a standard 2-slot `{ value, done }` object.
 * Returns: 0 = fallback to `ibex_slow_iter_next`, 1 = stepped (*out_val written), 2 = exhausted, 3 = threw/OOM/budget.
 */
int ibex_try_iter_next_closure_fast(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    const uint8_t *ret_ip,
    uint64_t iter_v,
    uint64_t next_v,
    uint32_t *io_budget,
    uint64_t *out_val
) {
    if (__builtin_expect(vm->fuel_remaining_u64 != UINT64_MAX
        || vm->gc_stress != 0u
        || vm->iter_result_shape == 0u
        || (iter_v & PTAG_MASK) != PTAG_OBJECT
        || (next_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    const uint8_t *cl = cage + (uint32_t)next_v;
    uint64_t cw0; memcpy(&cw0, cl, 8);
    if (__builtin_expect((uint8_t)cw0 != CELL_CLOSURE, 0)) return 0;
    uint32_t cl_mod; memcpy(&cl_mod, cl + OFF_CL_MOD_ID, 4);
    uint32_t cfid = (uint32_t)(cw0 >> 32);
    if (__builtin_expect(cl_mod != vm->cur_module_id || cfid >= vm->num_funcs, 0)) return 0;
    FuncExecMeta *cfm = &vm->funcs[cfid];
    if (__builtin_expect(cfm->code == NULL
        || (cfm->flags & FUNC_FLAG_CLASS_CTOR) != 0u
        || (cfm->aot_fn != NULL && vm->aot_depth >= IBEX_AOT_MAX_DEPTH), 0)) return 0;

    uint16_t cnregs = cfm->num_regs;
    CallFrame *cfp = fp + 1;
    uint64_t *cregs = fp->regs + fp->num_regs;
    if (__builtin_expect(cfp >= vm->frames_end
        || (size_t)(vm->reg_stack_end - cregs) < (size_t)cnregs, 0)) return 0;

    if (cnregs > 0u) fill_undef_regs(cregs, 0u, cnregs);
    cfp->saved_ip = NULL;
    cfp->saved_regs = NULL;
    cfp->saved_ics = NULL;
    cfp->regs = cregs;
    cfp->closure = next_v;
    cfp->this_val = iter_v;
    uint64_t cfmeta = (uint64_t)cfid | ((uint64_t)cnregs << 32);
    memcpy(&cfp->fn_id, &cfmeta, 8);
    cfp->argc = 0u;
    cfp->mod_id = cl_mod;

    CallFrame *prev_entry_fp = vm->entry_fp;
    const uint8_t *prev_cur_ip = vm->cur_ip;
    uint32_t budget = *io_budget;

    vm->fp = cfp;
    vm->entry_fp = cfp;
    vm->cur_ip = cfm->code;
    vm->status = DISPATCH_OK;
    uint64_t res = ETAG_UNDEFINED;
    int32_t st;
    if (cfm->aot_fn != NULL) {
        vm->aot_depth++;
        vm->fuel_budget_left = budget;
        st = cfm->aot_fn(vm, cfp, &res);
        vm->aot_depth--;
        budget = vm->fuel_budget_left;
#ifdef IBEX_JIT
    } else if (vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
        IbexAotFn jf = vm->jit_fns[cfid];
        if (jf == NULL && vm->jit_hotness != NULL) {
            uint16_t hc = vm->jit_hotness[cfid];
            if (hc != 0xffffu && --vm->jit_hotness[cfid] == 0u) {
                vm->fp = fp;
                vm->cur_ip = ret_ip;
                vm->fuel_budget_left = budget;
                jf = ibex_slow_jit_compile(vm, cfid);
                cage = vm->cage_base;
                budget = vm->fuel_budget_left;
                vm->fp = cfp;
            }
        }
        if (jf != NULL) {
            vm->jit_depth++;
            vm->fuel_budget_left = budget;
            st = jf(vm, cfp, &res);
            vm->jit_depth--;
            budget = vm->fuel_budget_left;
        } else {
            st = ibex_dispatch_enter(vm, cfm->code, cregs, cage, cfm->ics, budget);
            res = vm->return_val;
            budget = vm->fuel_budget_left;
        }
#endif
    } else {
        st = ibex_dispatch_enter(vm, cfm->code, cregs, cage, cfm->ics, budget);
        res = vm->return_val;
        budget = vm->fuel_budget_left;
    }
    vm->entry_fp = prev_entry_fp;
    vm->fp = fp;
    vm->cur_ip = prev_cur_ip;
    *io_budget = budget;
    if (__builtin_expect(st != DISPATCH_OK, 0)) {
        vm->status = st;
        return 3;
    }
    cage = vm->cage_base;
    if (__builtin_expect((res & PTAG_MASK) == PTAG_OBJECT, 1)) {
        const uint8_t *ro = cage + (uint32_t)res;
        uint64_t rhdr; memcpy(&rhdr, ro, 8);
        if (__builtin_expect(((uint32_t)rhdr & 0xffu) == CELL_OBJECT
            && (uint32_t)(rhdr >> 32) == vm->iter_result_shape
            && ((uint32_t)rhdr >> 16) >= 2u, 1)) {
            uint32_t val_sv, done_sv;
            memcpy(&val_sv, ro + 16, 4);
            memcpy(&done_sv, ro + 20, 4);
            if (__builtin_expect(done_sv == SV_TRUE, 0)) {
                return 2;
            }
            if (__builtin_expect(done_sv == SV_FALSE, 1)) {
                *out_val = (val_sv == SV_EMPTY) ? ETAG_UNDEFINED : unpack_sv(cage, val_sv);
                return 1;
            }
            uint64_t dv = (done_sv == SV_EMPTY) ? ETAG_UNDEFINED : unpack_sv(cage, done_sv);
            if (inline_truthy(vm, cage, dv)) return 2;
            *out_val = (val_sv == SV_EMPTY) ? ETAG_UNDEFINED : unpack_sv(cage, val_sv);
            return 1;
        }
    }
    /* Non-standard result object: extract done/value via Rust without re-calling next()! */
    vm->fp = fp;
    vm->cur_ip = ret_ip;
    vm->fuel_budget_left = budget;
    uint32_t done = ibex_slow_iter_extract_result(vm, res, out_val);
    *io_budget = vm->fuel_budget_left;
    if (__builtin_expect(vm->status != DISPATCH_OK, 0)) return 3;
    return done ? 2 : 1;
}

extern int32_t ibex_slow_begin_proxy_apply(VmState *vm, uint64_t proxy, uint64_t this_val, const uint64_t *args, uint32_t argc, uint64_t *out) IBEX_COLD;

/* Push the frame of `call` = trap, handler, target, thisArgument, argumentsList. */
static void push_trap_frame(
    VmState *vm, CallFrame *fp, uint64_t *regs, Pic4 *ics, const uint8_t *ret_ip, uint8_t dst,
    uint32_t fn_id, const uint64_t call[5], CallFrame **out_nxt, const uint8_t **out_code
) {
    const FuncExecMeta *fm = &vm->funcs[fn_id];
    uint16_t nregs = fm->num_regs;
    uint16_t fregs = (nregs < 3u) ? 3u : nregs;
    CallFrame *nxt = fp + 1;
    uint64_t *new_regs = regs + fp->num_regs;
    memcpy(new_regs, call + 2, 3u * sizeof *call);
    if (nregs > 3u) fill_undef_regs(new_regs, 3u, nregs);
    nxt->saved_ip = ret_ip;
    nxt->saved_regs = regs;
    nxt->saved_ics = ics;
    nxt->regs = new_regs;
    nxt->closure = call[0];
    nxt->this_val = call[1];
    uint64_t fmeta = (uint64_t)fn_id | ((uint64_t)fregs << 32) | ((uint64_t)dst << 48);
    memcpy(&nxt->fn_id, &fmeta, 8);
    nxt->argc = 3u;
    nxt->mod_id = vm->cur_module_id;
    *out_nxt = nxt;
    *out_code = fm->code;
}

/*
 * Pure-C `CELL_PROXY` `[[Call]]` (`apply` trap) frame pusher (`L_call_native_slow` & AOT).
 * Handles callable Proxies whose handler shape has a cached own data `"apply"` closure slot
 * in `vm->by_val_get` under raw sentinel `0xFFFF_FFFB`.
 * Allocates the `argumentsList` PackedValues `ArrayCell` directly in the nursery (0 Rust FFI!).
 * Returns 1 if a frame was pushed to `*out_nxt`/`*out_code`, 0 to bail without side effects.
 */
static int try_push_proxy_apply_frame(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    uint64_t *regs,
    Pic4 *ics,
    const uint8_t *ret_ip,
    uint8_t dst,
    uint64_t proxy_v,
    uint64_t this_v,
    const uint64_t *call_args,
    uint32_t call_argc,
    CallFrame **out_nxt,
    const uint8_t **out_code
) {
    if (__builtin_expect(vm->gc_stress != 0u || call_argc > 16u, 0)) return 0;
    const uint8_t *px = cage + (uint32_t)proxy_v;
    uint64_t phdr; memcpy(&phdr, px, 8);
    uint32_t pmeta = (uint32_t)phdr, revoked = (uint32_t)(phdr >> 32);
    if (__builtin_expect((pmeta >> 16) == 0u || revoked != 0u, 0)) return 0;
    uint32_t target, handler;
    memcpy(&target, px + 8, 4);
    memcpy(&handler, px + 12, 4);
    if (__builtin_expect(target == 0u || handler == 0u, 0)) return 0;

    const uint8_t *ho = cage + handler;
    uint64_t hhdr; memcpy(&hhdr, ho, 8);
    if (__builtin_expect(((uint32_t)hhdr & 0xffu) != CELL_OBJECT, 0)) return 0;
    uint32_t hsh = (uint32_t)(hhdr >> 32);
    const ByValEntry *be = inline_by_val_get_raw_4way(vm->by_val_get, hsh, 0xfffffffbu);
    if (__builtin_expect(be == NULL, 0)) return 0;
    uint32_t sl = be->slot_kind;
    uint32_t icap = (uint32_t)hhdr >> 16;
    uint32_t tsv;
    if (sl < icap) {
        memcpy(&tsv, ho + 16 + (size_t)sl * 4u, 4);
    } else {
        uint32_t ov_off; memcpy(&ov_off, ho + 8, 4);
        if (__builtin_expect(ov_off == 0u, 0)) return 0;
        uint32_t ov_len; memcpy(&ov_len, cage + ov_off + 8, 4);
        uint32_t oidx = sl - icap;
        if (__builtin_expect(oidx >= ov_len, 0)) return 0;
        memcpy(&tsv, cage + ov_off + 16 + (size_t)oidx * 4u, 4);
    }
    if (__builtin_expect((tsv & STAG_MASK) != STAG_OBJECT, 0)) return 0;
    uint32_t trap_off = tsv & ~7u;
    const uint8_t *cl = cage + trap_off;
    uint64_t cl_hdr; memcpy(&cl_hdr, cl, 8);
    if (__builtin_expect((uint8_t)cl_hdr != CELL_CLOSURE, 0)) return 0;
    uint32_t cl_mod; memcpy(&cl_mod, cl + OFF_CL_MOD_ID, 4);
    if (__builtin_expect(cl_mod != vm->cur_module_id, 0)) return 0;
    uint32_t fn_id = (uint32_t)(cl_hdr >> 32);
    if (__builtin_expect(fn_id >= vm->num_funcs, 0)) return 0;
    FuncExecMeta *fm = &vm->funcs[fn_id];
    if (__builtin_expect((fm->flags & FUNC_FLAG_CLASS_CTOR) != 0u || fm->code == NULL, 0)) return 0;

    CallFrame *nxt = fp + 1;
    uint64_t *new_regs = regs + fp->num_regs;
    uint16_t nregs = fm->num_regs;
    uint16_t fregs = (nregs < 3u) ? 3u : nregs;
    if (__builtin_expect(nxt >= vm->frames_end || (size_t)(vm->reg_stack_end - new_regs) < (size_t)fregs, 0)) return 0;

    /* Pack argumentsList into a nursery PackedValues ArrayCell (zero GC safepoint). */
    uint32_t cap = (call_argc < 2u) ? 2u : call_argc;
    uint32_t sva_sz = (16u + cap * 4u + 7u) & ~7u;
    uint32_t svs[16];
    uint32_t saved_nptr = vm->nursery_ptr;
    for (uint32_t i = 0u; i < call_argc; i++) {
        if (!try_pack_sv_fast(vm, cage, call_args[i], &svs[i])) {
            vm->nursery_ptr = saved_nptr;
            return 0;
        }
    }
    if (__builtin_expect(vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sva_sz + 24u, 0)) {
        vm->nursery_ptr = saved_nptr;
        return 0;
    }
    uint32_t sva_off = vm->nursery_ptr;
    uint32_t arr_off = sva_off + sva_sz;
    vm->nursery_ptr = arr_off + 24u;
    uint8_t *sva = cage + sva_off, *ar = cage + arr_off;
    uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)cap << 32), sw1 = (uint64_t)call_argc;
    memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8);
    if (call_argc > 0u) memcpy(sva + 16, svs, (size_t)call_argc * 4u);
    uint32_t emp = SV_EMPTY;
    for (uint32_t i = call_argc; i < cap; i++) memcpy(sva + 16 + (size_t)i * 4u, &emp, 4);
    uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16)) | ((uint64_t)call_argc << 32);
    uint64_t aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32);
    uint64_t aw2 = ((uint64_t)vm->empty_shape_id) << 32;
    memcpy(ar, &aw0, 8); memcpy(ar + 8, &aw1, 8); memcpy(ar + 16, &aw2, 8);

    uint64_t call[5] = { PTAG_OBJECT | (uint64_t)trap_off, PTAG_OBJECT | (uint64_t)handler,
                         PTAG_OBJECT | (uint64_t)target, this_v, PTAG_OBJECT | (uint64_t)arr_off };
    push_trap_frame(vm, fp, regs, ics, ret_ip, dst, fn_id, call, out_nxt, out_code);
    return 1;
}

/*
 * Begin a call instruction whose callee is a Proxy. Returns 1 if the `apply` trap's frame was
 * pushed and 2 if the call is over, with its status in `vm->status` and its result in `*out_res`.
 * The caller must publish `vm->fp`, `vm->cur_ip` and its fuel first, and reload them afterwards.
 * @ref LLP 0001#8 — a cached and an uncached trap are entered, charged and resumed alike
 */
int ibex_begin_proxy_call(
    VmState *vm, CallFrame *fp, uint64_t *regs, Pic4 *ics, const uint8_t *ret_ip, uint8_t dst,
    uint64_t proxy_v, uint64_t this_v, const uint64_t *call_args, uint32_t call_argc,
    CallFrame **out_nxt, const uint8_t **out_code, uint64_t *out_res
) {
    if (try_push_proxy_apply_frame(vm, vm->cage_base, fp, regs, ics, ret_ip, dst, proxy_v, this_v, call_args, call_argc, out_nxt, out_code)) return 1;
    uint64_t call[5];
    if (ibex_slow_begin_proxy_apply(vm, proxy_v, this_v, call_args, call_argc, call) != 1) {
        *out_res = call[0];
        return 2;
    }
    push_trap_frame(vm, fp, regs, ics, ret_ip, dst, rd_u32(vm->cage_base + (uint32_t)call[0] + 4), call, out_nxt, out_code);
    return 1;
}




/* Out-of-line same-length string equality (`Eq`/`Neq`/`StrictEq`/`JStrictEq`) to keep `ibex_dispatch_enter` compact. */
uint32_t ibex_str_eq_same_len(VmState *vm, const uint8_t *cage, uint64_t a, uint64_t b) {
    const uint8_t *sa = cage + (uint32_t)a;
    const uint8_t *sb = cage + (uint32_t)b;
    uint32_t ma, mb;
    memcpy(&ma, sa, 4);
    memcpy(&mb, sb, 4);
    const uint8_t *da, *db;
    uint32_t la, lb, ba, bb;
    if (__builtin_expect(str_raw_view(vm, cage, sa, ma, &da, &la, &ba) && str_raw_view(vm, cage, sb, mb, &db, &lb, &bb), 1)) {
        if (la != lb) return 0u;
        if (la == 0u) return 1u;
        uint32_t tba = ma & FLAG_TWO_BYTE, tbb = mb & FLAG_TWO_BYTE;
        if (__builtin_expect((tba | tbb) == 0u, 1)) {
            if (la == 1u) return (uint32_t)(da[0] == db[0]);
            return (uint32_t)(memcmp(da, db, la) == 0);
        }
        if (tba && tbb) {
            return (uint32_t)(memcmp(da, db, (size_t)la * 2u) == 0);
        }
        const uint8_t *s1 = tba ? db : da;
        const uint8_t *s2 = tba ? da : db;
        for (uint32_t _i = 0u; _i < la; _i++) {
            uint16_t u; memcpy(&u, s2 + (size_t)_i * 2u, 2);
            if (u != (uint16_t)s1[_i]) return 0u;
        }
        return 1u;
    }
    return ibex_slow_strict_eq(vm, a, b);
}

/* Out-of-line `GetById` lookup for primitive receivers (`String`/`Number`/`Boolean`/`Symbol`). */
int ibex_try_get_by_id_prim(
    const VmState *vm,
    const uint8_t *cage,
    uint64_t ov,
    uint16_t atom,
    const Pic4 *pic,
    uint64_t *out_val
) {
    uint32_t synth = 0u;
    if ((ov & PTAG_MASK) == PTAG_STRING) synth = SYNTH_SHAPE_STRING;
    else if (ov < FIRST_TAG_BITS) synth = SYNTH_SHAPE_NUMBER;
    else if (ov == ETAG_TRUE || ov == ETAG_FALSE) synth = SYNTH_SHAPE_BOOLEAN;
    else if ((ov & ETAG_MASK) == ETAG_SYMBOL) synth = SYNTH_SHAPE_SYMBOL;
    else return 0;
    if (inline_pic_get_proto_synth(vm, cage, synth, pic, out_val)) return 1;
    if (pic->entries[3].shape_id != 0u) {
        uint32_t mkey = (vm->cur_module_id << 16) | (uint32_t)atom;
        uint32_t base = ((synth * 2654435761u) ^ (mkey * 40503u)) & 4094u;
        const MegaGetEntry *me = &vm->mega_get[base];
        if (!(me->shape_id == synth && me->mod_key == mkey)) {
            me++;
            if (!(me->shape_id == synth && me->mod_key == mkey)) return 0;
        }
        uint32_t ke = me->kind_epoch, k = ke & 0xffu;
        if (k == PIC_PROTO_INLINE && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
            uint32_t sv; memcpy(&sv, cage + me->aux_u32 + 16 + (size_t)me->slot * 4u, 4);
            *out_val = unpack_sv(cage, sv);
            return 1;
        }
        if (k == PIC_PROTO_OVERFLOW && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
            uint32_t ov_off, ov_len, sv;
            memcpy(&ov_off, cage + me->aux_u32 + 8, 4);
            if (ov_off != 0u) {
                memcpy(&ov_len, cage + ov_off + 8, 4);
                if (me->slot < ov_len) {
                    memcpy(&sv, cage + ov_off + 16 + (size_t)me->slot * 4u, 4);
                    *out_val = unpack_sv(cage, sv);
                    return 1;
                }
            }
        }
        if (k == PIC_ABSENT && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
            *out_val = ETAG_UNDEFINED;
            return 1;
        }
    }
    return 0;
}


/* Out-of-line `by_val_get` lookup for primitive `Boolean[str]` (e.g. PapaParse `dynamicTyping[field]`). */
int ibex_try_get_by_val_bool_str(
    const VmState *vm,
    uint8_t *cage,
    uint64_t kv,
    uint64_t *out_val
) {
    const ByValEntry *be = inline_by_val_lookup_2way(vm, cage, vm->by_val_get, SYNTH_SHAPE_BOOLEAN, (uint32_t)kv);
    if (__builtin_expect(be != NULL, 1)) {
        uint32_t bk = be->slot_kind >> 24;
        if (bk == PIC_ABSENT) { *out_val = ETAG_UNDEFINED; return 1; }
        if (bk == PIC_PROTO_INLINE) {
            uint32_t sv; memcpy(&sv, cage + be->new_shape_id + 16 + (size_t)(be->slot_kind & 0x00ffffffu) * 4u, 4);
            *out_val = unpack_sv(cage, sv);
            return 1;
        }
    }
    return 0;
}
