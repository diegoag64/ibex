/*
 * Dispatch handler slice: returns, closures, upvalue cells, calls, exceptions, misc ops.
 * Included inside `ibex_dispatch_enter` in `dispatch.c` (single computed-goto TU).
 *
 * @ref LLP 0005.002#step-0--pure-include-split-of-dispatchc-independent-zero-behavioral-change — call/closure/exception slice
 */

#ifdef IBEX_DIRECT_DISPATCH
#include "dispatch_actions.inc.c"

    /* @ref LLP 0001#8 — reaching a refill is independent of the
     * callee. Only count misses with enough fuel for frame entry. */
#define FRAME_TEMPLATE(name_, label_, kind_) \
    L_record_##name_: { \
        RESOLVE_##kind_(name_) \
        Arm64Entry call = arm64_call_template(OP_##name_, vm, ip, regs, fp, cage, \
                                               ics, budget, jt, method, receiver); \
        if (call.ready) { \
            ip = call.ip; fp = call.frame; \
            regs = call.regs; ics = call.ics; \
            --budget; \
            goto *call.target; \
        } \
        uintptr_t *site = dispatch_words(jt, ip); \
        if (budget > 1u && (OP_LENGTHS[OP_##name_] <= 3u || ++site[3] >= 4u)) \
            *site = (uintptr_t)&&L_##label_; \
        goto L_##label_; \
    }
    FOREACH_FRAME_TEMPLATE(FRAME_TEMPLATE)
#undef FRAME_TEMPLATE
#undef RESOLVE_METHOD
#undef RESOLVE_DIRECT
#endif

/* @ref LLP 0032.002#2.2 — do not publish the pending frame until the
 * unused part of its register window has been filled with undefined. */
#define ENTER_CLOSURE_FRAME(meta_, id_, next_, code_, regs_) do { \
    if (__builtin_expect((meta_)->aot_fn != NULL, 0)) { \
        slow_aot_fn = (meta_)->aot_fn; slow_aot_nxt = (next_); slow_aot_code = (code_); \
        goto L_call_aot_slow; \
    } \
    IBEX_JIT_MAYBE_CALL(id_, next_, code_) \
    fp = (next_); regs = (regs_); ics = (meta_)->ics; \
    if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(code_); } \
    NEXT_AT(code_); \
} while (0)

#if defined(IBEX_JIT) && defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
#define ROUTE_CLOSURE_FRAME(meta_, id_, code_, regs_, argc_, size_) do { \
    if (__builtin_expect(vm->shared_frames, 1)) { \
        frame_size = (size_); frame_argc = (argc_); \
        frame_meta = (meta_); frame_id = (id_); frame_code = (code_); frame_regs = (regs_); \
        goto L_enter_closure; \
    } \
} while (0)
#else
#define ROUTE_CLOSURE_FRAME(meta_, id_, code_, regs_, argc_, size_) ((void)0)
#endif

#define TRY_CALL_CLOSURE(callee_v_, this_v_, ret_ip_, dst_, call_len_, argc_, allow_retry_, init_args_) \
    do { \
        if (__builtin_expect(((callee_v_) & PTAG_MASK) == PTAG_OBJECT, 1)) { \
            uint64_t _cl_hdr; memcpy(&_cl_hdr, cage + (uint32_t)(callee_v_), 8); \
            if (__builtin_expect((uint8_t)_cl_hdr == CELL_CLOSURE, 1)) { \
                uint32_t _cl_mod; memcpy(&_cl_mod, cage + (uint32_t)(callee_v_) + 20, 4); \
                if (__builtin_expect(_cl_mod == vm->cur_module_id, 1)) { \
                    uint32_t _fn_id = (uint32_t)(_cl_hdr >> 32); \
                    if (__builtin_expect(_fn_id >= vm->num_funcs, 0)) { \
                        vm->status = DISPATCH_VERIFY_ERR; vm->fp = fp; return DISPATCH_VERIFY_ERR; \
                    } \
                    FuncExecMeta *_fm = &vm->funcs[_fn_id]; \
                    if (__builtin_expect((_fm->flags & FUNC_FLAG_CLASS_CTOR) == 0u, 1)) { \
                        const uint8_t *_code = _fm->code; \
                        if (__builtin_expect(_code == NULL, 0)) { \
                            if (allow_retry_) { slow_fn_id = _fn_id; goto L_verify_and_retry; } \
                            PREP_SLOW(); _code = ibex_slow_verify_fn(vm, _fn_id); \
                            if (!_code) return vm->status; \
                            cage = vm->cage_base; \
                        } \
                        CallFrame *_nxt = fp + 1; \
                        uint64_t *new_regs = regs + fp->num_regs; \
                        uint16_t nregs = _fm->num_regs; \
                        uint32_t _argc = (uint32_t)(argc_); \
                        uint16_t _fregs = _argc > (uint32_t)nregs ? (uint16_t)_argc : nregs; \
                        if (__builtin_expect((_nxt < vm->frames_end) & ((size_t)(vm->reg_stack_end - new_regs) >= (size_t)_fregs), 1)) { \
                            init_args_; \
                            _nxt->saved_ip = (ret_ip_); \
                            _nxt->saved_regs = regs; \
                            _nxt->saved_ics = ics; \
                            _nxt->regs = new_regs; \
                            _nxt->closure = (callee_v_); \
                            _nxt->this_val = (this_v_); \
                            uint64_t _fmeta = (uint64_t)_fn_id | ((uint64_t)_fregs << 32) | ((uint64_t)(dst_) << 48) | ((uint64_t)(call_len_) << 56); \
                            memcpy(&_nxt->fn_id, &_fmeta, 8); \
                            _nxt->argc = _argc; \
                            _nxt->mod_id = _cl_mod; \
                            ROUTE_CLOSURE_FRAME(_fm, _fn_id, _code, new_regs, _argc, _fregs); \
                            if (_argc < nregs) fill_undef_regs(new_regs, _argc, nregs); \
                            ENTER_CLOSURE_FRAME(_fm, _fn_id, _nxt, _code, new_regs); \
                        } \
                    } \
                } \
            } \
        } \
    } while (0)

    OP_LABEL(OP_RET, ret) {
        uint64_t ret_v = regs[ip[1]];
        if (__builtin_expect(fp->mod_id >= PROXY_GET_FRAME, 0)) {
            if ((int32_t)fp->mod_id >= 0) {
                slow_this = ret_v;
                goto L_finish_proxy_get;
            }
            if ((ret_v & PTAG_MASK) != PTAG_OBJECT) {
                if (__builtin_expect((vm->funcs[fp->fn_id].flags & FUNC_FLAG_DERIVED_CTOR) != 0u, 0)) {
                    if (fp == vm->entry_fp) {
                        vm->fp = fp; vm->cur_ip = ip; vm->fuel_budget_left = budget;
                        ibex_slow_derived_ctor_bad_ret(vm, ret_v);
                        return DISPATCH_THROW;
                    }
                    const uint8_t *nip = fp->saved_ip;
                    uint8_t op_len = fp->call_len;
                    uint64_t *pregs = fp->saved_regs;
                    Pic4 *pics = fp->saved_ics;
                    fp--; regs = pregs; ics = pics; ip = nip - op_len;
                    vm->fp = fp; vm->cur_ip = ip; vm->fuel_budget_left = budget;
                    ibex_slow_derived_ctor_bad_ret(vm, ret_v);
                    HANDLE_THROW(vm->exception);
                }
                ret_v = fp->this_val;
            }
        }
        if (__builtin_expect(fp == vm->entry_fp, 0)) {
            vm->fp = fp;
            vm->cur_ip = ip;
            vm->return_val = ret_v;
            vm->fuel_budget_left = budget;
            return DISPATCH_OK;
        }
        const uint8_t *nip = fp->saved_ip;
        uint64_t *pregs = fp->saved_regs;
        Pic4 *pics = fp->saved_ics;
        pregs[fp->dst_reg] = ret_v;
        fp--;
        regs = pregs;
        ics = pics;
        NEXT_AT(nip);
    }

    OP_LABEL(OP_RET_UNDEF, ret_undef) {
        if (__builtin_expect(fp->mod_id >= PROXY_GET_FRAME, 0)) {
            if ((int32_t)fp->mod_id >= 0) {
                slow_this = ETAG_UNDEFINED;
                goto L_finish_proxy_get;
            }
            if ((vm->funcs[fp->fn_id].flags & FUNC_FLAG_DERIVED_CTOR) != 0u) {
                if (fp == vm->entry_fp) {
                    vm->fp = fp; vm->cur_ip = ip; vm->fuel_budget_left = budget;
                    ibex_slow_derived_ctor_bad_ret(vm, ETAG_UNDEFINED);
                    return DISPATCH_THROW;
                }
                const uint8_t *nip = fp->saved_ip;
                uint8_t op_len = fp->call_len;
                uint64_t *pregs = fp->saved_regs;
                Pic4 *pics = fp->saved_ics;
                fp--; regs = pregs; ics = pics; ip = nip - op_len;
                vm->fp = fp; vm->cur_ip = ip; vm->fuel_budget_left = budget;
                ibex_slow_derived_ctor_bad_ret(vm, ETAG_UNDEFINED);
                HANDLE_THROW(vm->exception);
            }
        }
        uint64_t ret_v = __builtin_expect((int32_t)fp->mod_id < 0, 0) ? fp->this_val : ETAG_UNDEFINED;
        if (__builtin_expect(fp == vm->entry_fp, 0)) {
            vm->fp = fp;
            vm->cur_ip = ip;
            vm->return_val = ret_v;
            vm->fuel_budget_left = budget;
            return DISPATCH_OK;
        }
        const uint8_t *nip = fp->saved_ip;
        uint64_t *pregs = fp->saved_regs;
        Pic4 *pics = fp->saved_ics;
        pregs[fp->dst_reg] = ret_v;
        fp--;
        regs = pregs;
        ics = pics;
#ifdef IBEX_APPEND_WRAPPER_KIND
        /* @ref LLP 0032.002#2.4 — reload every operand after the preceding
         * call. The continuation must still pass its original receiver. */
        const FuncExecMeta *caller = vm->funcs + fp->fn_id;
        if (__builtin_expect(caller->init_kind == RETURN_APPEND, 0) && budget > 2u &&
            nip == caller->code + (caller->init_data >> 24) && regs[nip[2]] == fp->this_val) {
            uint32_t hits = append_calls(vm, fp, caller, budget);
            if (hits) {
                budget -= hits * 2u;
                nip = append_resume(caller->code, caller->init_data, hits);
            }
        }
#endif
        NEXT_AT(nip);
    }

    OP_LABEL(OP_NEW_CLOSURE, new_closure) { sh_u32 = rd_u16(ip + 2); sh_u8 = ip[4]; sh_next = ip + OP_LEN_NEW_CLOSURE; goto L_new_closure_body; }
    OP_LABEL(OP_NEW_CLOSURE0, new_closure0) { sh_u32 = rd_u16(ip + 2); sh_u8 = 0u; sh_next = ip + OP_LEN_NEW_CLOSURE0; goto L_new_closure_body; }
    OP_LABEL(OP_NEW_CLOSURE0_8, new_closure0_8) { sh_u32 = ip[2]; sh_u8 = 0u; sh_next = ip + OP_LEN_NEW_CLOSURE0_8; goto L_new_closure_body; }
    OP_LABEL(OP_NEW_CLOSURE8, new_closure8) { sh_u32 = ip[2]; sh_u8 = ip[3]; sh_next = ip + OP_LEN_NEW_CLOSURE8; goto L_new_closure_body; }

    OP_LABEL(OP_SET_CLOSURE_UPVAL, set_closure_upval) {
        uint8_t cl_r = ip[1], idx = ip[2], val_r = ip[3];
        uint32_t sv = pack_sv(vm, fp, &cage, regs[val_r]);
        if (__builtin_expect(vm->status != DISPATCH_OK, 0)) { vm->fp = fp; return vm->status; }
        uint32_t cl_off = (uint32_t)regs[cl_r];
        memcpy(cage + cl_off + 24 + (size_t)idx * 4u, &sv, 4);
        check_write_barrier(vm, cage, cl_off, sv);
        NEXT_AT(ip + OP_LEN_SET_CLOSURE_UPVAL);
    }

    OP_LABEL(OP_GET_UPVAL, get_upval) {
#ifdef IBEX_DIRECT_DISPATCH
        /* @ref LLP 0001#3.4 — learn a class mask, never a closure or a
         * captured value. The same site may run on another closure. */
        const uint8_t *src = cage + (uint32_t)fp->closure + 24 + (size_t)ip[2] * 4u;
        uint64_t mask = capture_mask(rd_u32(src));
        if (!mask) goto L_untyped_capture;
        uintptr_t *row = dispatch_words(jt, ip);
        row[1] = mask;
        *row = (uintptr_t)&&L_typed_capture;
    }
    L_typed_capture: {
        const uint8_t *src = cage + (uint32_t)fp->closure + 24 + (size_t)ip[2] * 4u;
        uint64_t value = rd_u32(src) ^ dispatch_words(jt, ip)[1];
        if (value & STAG_MASK) goto L_untyped_capture;
        regs[ip[1]] = value;
        NEXT_AT(ip + OP_LEN_GET_UPVAL);
    }
    L_untyped_capture:
        *dispatch_words(jt, ip) = (uintptr_t)&&L_general_capture;
    L_general_capture: {
#endif
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_capture(OP_GET_UPVAL, ip, fp, cage, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        uint32_t cl_off = (uint32_t)fp->closure;
        uint32_t sv; memcpy(&sv, cage + cl_off + 24 + (size_t)ip[2] * 4u, 4);
        regs[ip[1]] = unpack_sv(cage, sv);
        NEXT_AT(ip + OP_LEN_GET_UPVAL);
    }
    OP_LABEL(OP_GET_UPVALS, get_upvals) {
#ifdef IBEX_DIRECT_DISPATCH
        /* @ref LLP 0001#3.4 — guard every lane before publishing the
         * group. Each mask occupies one verified operand word. */
        _Static_assert(OP_LEN_GET_UPVALS == 4, "capture group operands");
        if (ip[3] != 2u && ip[3] != 3u) goto L_untyped_range;
        const uint8_t *src = cage + (uint32_t)fp->closure + 24 + (size_t)ip[2] * 4u;
        uintptr_t *row = dispatch_words(jt, ip);
        for (unsigned j = 0; j < ip[3]; ++j) {
            uint64_t mask = capture_mask(rd_u32(src + 4u * j));
            if (!mask) goto L_untyped_range;
            row[j + 1] = mask;
        }
        if (ip[3] == 2u) {
            *row = (uintptr_t)&&L_two_captures;
            goto L_two_captures;
        }
        *row = (uintptr_t)&&L_three_captures;
    }
    L_three_captures: {
        const uintptr_t *row = dispatch_words(jt, ip);
        const uint8_t *src = cage + (uint32_t)fp->closure + 24 + (size_t)ip[2] * 4u;
        uint64_t a = rd_u32(src) ^ row[1];
        uint64_t b = rd_u32(src + 4) ^ row[2];
        uint64_t c = rd_u32(src + 8) ^ row[3];
        if ((a | b | c) & STAG_MASK) goto L_untyped_range;
        uint64_t *dst = regs + ip[1];
        dst[0] = a;
        dst[1] = b;
        dst[2] = c;
        NEXT_AT(ip + OP_LEN_GET_UPVALS);
    }
    L_two_captures: {
        const uintptr_t *row = dispatch_words(jt, ip);
        const uint8_t *src = cage + (uint32_t)fp->closure + 24 + (size_t)ip[2] * 4u;
        uint64_t a = rd_u32(src) ^ row[1];
        uint64_t b = rd_u32(src + 4) ^ row[2];
        if ((a | b) & STAG_MASK) goto L_untyped_range;
        uint64_t *dst = regs + ip[1];
        dst[0] = a;
        dst[1] = b;
        NEXT_AT(ip + OP_LEN_GET_UPVALS);
    }
    L_untyped_range:
        *dispatch_words(jt, ip) = (uintptr_t)&&L_general_captures;
    L_general_captures: {
#endif
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_capture_range(ip, fp, cage, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        /* @ref LLP 0001#31-value-representation-64-bit-register-value-32-bit-heap-smallvalue — closure captures mix cells and ordinary pointers */
        static const uint64_t capture_tags[STAG_MASK + 1u] = {
            [STAG_OBJECT] = PTAG_OBJECT, [STAG_STRING] = PTAG_STRING,
            [STAG_BIGINT] = PTAG_BIGINT, [STAG_CELL] = PTAG_CELL,
        };
        uint32_t cl_off = (uint32_t)fp->closure;
        const uint8_t *src = cage + cl_off + 24 + (size_t)ip[2] * 4u;
        uint64_t *dst = regs + ip[1];
        uint32_t count = ip[3];
        uint32_t i = 0;
#if defined(IBEX_ARM64_INTERP_FAST_PATHS)
        /* @ref LLP 0001#3.1 — expand four compact captures before publishing registers. */
        _Static_assert(STAG_OBJECT == 0u && STAG_CELL == 5u && STAG_SMI == 4u &&
                       (PTAG_OBJECT | ((uint64_t)STAG_CELL << 48)) == PTAG_CELL,
                       "vector capture tags must match unpack_sv");
#ifdef IBEX_FAST_NUMERIC_STEPS
        /* @ref LLP 0001#3.4 — the pair is the entire group. A symbol
         * or host capability has a 28-bit ID, never a cage offset. */
        if (count == 2u) {
            uint32_t x = rd_u32(src), y = rd_u32(src + 4);
            uint64_t xt = capture_tags[x & STAG_MASK], yt = capture_tags[y & STAG_MASK];
            if ((xt & yt) != 0) {
                dst[0] = xt | (uint64_t)(x & ~STAG_MASK);
                dst[1] = yt | (uint64_t)(y & ~STAG_MASK);
                NEXT_AT(ip + OP_LEN_GET_UPVALS);
            }
            if ((x & STAG_MASK) == STAG_SYM_OR_CAP && yt) {
                dst[0] = unpack_sv(cage, x);
                dst[1] = yt | (uint64_t)(y & ~STAG_MASK);
                NEXT_AT(ip + OP_LEN_GET_UPVALS);
            }
            if ((y & STAG_MASK) == STAG_SYM_OR_CAP && xt) {
                dst[0] = xt | (uint64_t)(x & ~STAG_MASK);
                dst[1] = unpack_sv(cage, y);
                NEXT_AT(ip + OP_LEN_GET_UPVALS);
            }
        }
#endif
        for (; i + 4u <= count; i += 4u) {
            uint32x4_t values;
            memcpy(&values, src + (size_t)i * 4u, sizeof(values));
            uint32x4_t tags = vandq_u32(values, vdupq_n_u32(STAG_MASK));
            uint32x4_t pointers = vorrq_u32(vceqq_u32(tags, vdupq_n_u32(STAG_OBJECT)), vceqq_u32(tags, vdupq_n_u32(STAG_CELL)));

            uint32x4_t low = veorq_u32(values, tags);
            uint32x4_t high = vorrq_u32(vshlq_n_u32(tags, 16), vdupq_n_u32((uint32_t)(PTAG_OBJECT >> 32)));
            uint64x2_t left = vreinterpretq_u64_u32(vzip1q_u32(low, high));
            uint64x2_t right = vreinterpretq_u64_u32(vzip2q_u32(low, high));
            if (vminvq_u32(pointers) == 0u) {
                uint32x4_t smi = vceqq_u32(tags, vdupq_n_u32(STAG_SMI));
                if (vminvq_u32(vorrq_u32(pointers, smi)) == 0u) {
                    /* @ref LLP 0001#3.1 — the symbol/capability payload is a 28-bit ID.
                     * Bit three distinguishes the two register tags. */
                    _Static_assert((ETAG_SYMBOL | (UINT64_C(1) << 47)) == ETAG_HOST_CAP,
                                   "symbol and capability tags");
                    uint32x4_t ids = vceqq_u32(tags, vdupq_n_u32(STAG_SYM_OR_CAP));
                    if (vminvq_u32(vorrq_u32(pointers, ids)) == 0u) {
                        ibex_expand_four(cage, src + (size_t)i * 4u, dst + i);
                        continue;
                    }
                    uint32x4_t cap = vshlq_n_u32(vandq_u32(values, vdupq_n_u32(8u)), 12);
                    uint32x4_t tag = vorrq_u32(vdupq_n_u32((uint32_t)(ETAG_SYMBOL >> 32)), cap);
                    high = vbslq_u32(ids, tag, high);
                    low = vbslq_u32(ids, vshrq_n_u32(values, 4), low);
                    left = vreinterpretq_u64_u32(vzip1q_u32(low, high));
                    right = vreinterpretq_u64_u32(vzip2q_u32(low, high));
                    memcpy(dst + i, &left, sizeof(left));
                    memcpy(dst + i + 2u, &right, sizeof(right));
                    continue;
                }
                int32x4_t integers = vshrq_n_s32(vreinterpretq_s32_u32(values), 3);
                uint64x2_t first_numbers = vreinterpretq_u64_f64(vcvtq_f64_s64(vmovl_s32(vget_low_s32(integers))));
                uint64x2_t last_numbers = vreinterpretq_u64_f64(vcvtq_f64_s64(vmovl_high_s32(integers)));
                left = vbslq_u64(vreinterpretq_u64_u32(vzip1q_u32(smi, smi)), first_numbers, left);
                right = vbslq_u64(vreinterpretq_u64_u32(vzip2q_u32(smi, smi)), last_numbers, right);
            }
            memcpy(dst + i, &left, sizeof(left));
            memcpy(dst + i + 2u, &right, sizeof(right));
        }
#endif
#if defined(IBEX_JIT) && defined(__SSE2__)
        /* Hot lexical environments often contain just object and cell pointers.
         * Their register tags differ by one bit of the compact tag. Reject
         * a group with unsupported tags before storing any lane so the pair loop can resume. */
        _Static_assert(STAG_OBJECT == 0u && (PTAG_OBJECT | ((uint64_t)STAG_CELL << 48)) == PTAG_CELL,
                       "object and cell capture tags");
        uint32_t end = vm->jit_stubs && count >= 4 ? count : 0;
        /* @ref LLP 0001#3.1 — mask tags before narrowing. Check all
         * sixteen tags before publishing any value. A miss can still use
         * the four-lane decoder, including its integer path. */
        if (end >= 16u && vm->wide_captures) {
            for (; i + 16u <= end; i += 16u) {
                __m128i values[4], tags[4];
                memcpy(values, src + (size_t)i * 4u, sizeof(values));
                for (unsigned j = 0; j < 4; ++j) {
                    tags[j] = _mm_and_si128(values[j], _mm_set1_epi32(STAG_MASK));
                }
                __m128i first = _mm_packs_epi32(tags[0], tags[1]);
                __m128i last = _mm_packs_epi32(tags[2], tags[3]);
                __m128i all = _mm_packs_epi16(first, last);
                __m128i objects = _mm_cmpeq_epi8(all, _mm_setzero_si128());
                __m128i cells = _mm_cmpeq_epi8(all, _mm_set1_epi8(STAG_CELL));
                if (_mm_movemask_epi8(_mm_or_si128(objects, cells)) != 0xffff) break;
                for (unsigned j = 0; j < 4; ++j) {
                    __m128i hi = _mm_or_si128(_mm_slli_epi32(tags[j], 16), _mm_set1_epi32((int)(PTAG_OBJECT >> 32)));
                    __m128i lo = _mm_xor_si128(tags[j], values[j]);
                    __m128i left = _mm_unpacklo_epi32(lo, hi);
                    __m128i right = _mm_unpackhi_epi32(lo, hi);
                    memcpy(dst + i + 4u * j, &left, sizeof(left));
                    memcpy(dst + i + 4u * j + 2u, &right, sizeof(right));
                }
            }
        }
        for (; i < end; i += 4u) {
            /* @ref LLP 0001#3.1 — overlap the final partial group. The closure
             * source is disjoint from the register file. A mixed group falls
             * back at its first lane, including any repeated lanes. */
            if (i + 4u > end) i = end - 4u;
            __m128i values;
            memcpy(&values, src + (size_t)i * 4u, sizeof(values));
            __m128i tags = _mm_and_si128(values, _mm_set1_epi32(STAG_MASK));
            __m128i objects = _mm_cmpeq_epi32(tags, _mm_setzero_si128());
            __m128i cells = _mm_cmpeq_epi32(tags, _mm_set1_epi32(STAG_CELL));
            __m128i pointers = _mm_or_si128(objects, cells);
            if (__builtin_expect(_mm_movemask_epi8(pointers) != 0xffff, 0)) {
                __m128i numeric = _mm_cmpeq_epi32(tags, _mm_set1_epi32(STAG_SMI));
                __m128i high = _mm_or_si128(_mm_slli_epi32(tags, 16), _mm_set1_epi32((int)(PTAG_OBJECT >> 32)));
                __m128i low = _mm_xor_si128(tags, values);
                if (_mm_movemask_epi8(_mm_or_si128(pointers, numeric)) != 0xffff) {
                    /* @ref LLP 0001#3.1 — symbols and host capabilities share
                     * a compact tag. Bit 3 becomes bit 47, above the 28-bit ID.
                     * Reject the entire group before either store on any other tag. */
                    _Static_assert((ETAG_SYMBOL | (UINT64_C(1) << 47)) == ETAG_HOST_CAP,
                                   "symbol and capability register tags");
                    __m128i ids = _mm_cmpeq_epi32(tags, _mm_set1_epi32(STAG_SYM_OR_CAP));
                    if (_mm_movemask_epi8(_mm_or_si128(pointers, ids)) != 0xffff) break;
                    __m128i cap = _mm_slli_epi32(_mm_and_si128(values, _mm_set1_epi32(8)), 12);
                    __m128i tag = _mm_or_si128(_mm_set1_epi32((int)(ETAG_SYMBOL >> 32)), cap);
                    high = _mm_or_si128(_mm_and_si128(ids, tag), _mm_and_si128(pointers, high));
                    low = _mm_or_si128(_mm_and_si128(ids, _mm_srli_epi32(values, 4)),
                                       _mm_and_si128(pointers, low));
                    __m128i left = _mm_unpacklo_epi32(low, high);
                    __m128i right = _mm_unpackhi_epi32(low, high);
                    memcpy(dst + i, &left, sizeof(left));
                    memcpy(dst + i + 2, &right, sizeof(right));
                    continue;
                }
                /* @ref LLP 0001#31-value-representation-64-bit-register-value-32-bit-heap-smallvalue — sign-extend each 29-bit integer before exact double conversion.
                 * Duplicate each pointer mask across its two 32-bit halves. */
                __m128i ints = _mm_srai_epi32(values, 3);
                __m128i left = _mm_unpacklo_epi32(low, high);
                __m128i right = _mm_unpackhi_epi32(low, high);
                __m128i lo_numbers = _mm_castpd_si128(_mm_cvtepi32_pd(ints));
                __m128i hi_numbers = _mm_castpd_si128(_mm_cvtepi32_pd(_mm_srli_si128(ints, 8)));
                __m128i lo_select = _mm_unpacklo_epi32(pointers, pointers);
                __m128i hi_select = _mm_unpackhi_epi32(pointers, pointers);
                left = _mm_or_si128(_mm_and_si128(left, lo_select), _mm_andnot_si128(lo_select, lo_numbers));
                right = _mm_or_si128(_mm_and_si128(right, hi_select), _mm_andnot_si128(hi_select, hi_numbers));
                memcpy(dst + i, &left, sizeof(left));
                memcpy(dst + i + 2, &right, sizeof(right));
                continue;
            }
            __m128i hi = _mm_or_si128(_mm_slli_epi32(tags, 16), _mm_set1_epi32((int)(PTAG_OBJECT >> 32)));
            __m128i lo = _mm_xor_si128(tags, values);
            __m128i pair = _mm_unpacklo_epi32(lo, hi);
            memcpy(dst + i, &pair, sizeof(pair));
            pair = _mm_unpackhi_epi32(lo, hi);
            memcpy(dst + i + 2, &pair, sizeof(pair));
        }
#endif
        for (; i + 1u < count; i += 2u) {
            uint32_t x, y;
            memcpy(&x, src + (size_t)i * 4u, 4);
            memcpy(&y, src + (size_t)i * 4u + 4u, 4);
            uint64_t xt = capture_tags[x & STAG_MASK], yt = capture_tags[y & STAG_MASK];
            /* Pointer tags share the high bit. Other entries are zero. */
            if (__builtin_expect((xt & yt) == 0u, 0)) break;
            dst[i] = xt | (uint64_t)(x & ~STAG_MASK);
            dst[i + 1u] = yt | (uint64_t)(y & ~STAG_MASK);
        }
        for (; i < count; i++) {
            uint32_t sv; memcpy(&sv, src + (size_t)i * 4u, 4);
            /* @ref LLP 0001#34-bytecode-isa-and-musttail-dispatch — decode mixed groups and odd tails directly. */
            uint32_t tag = sv & STAG_MASK;
            if (__builtin_expect(tag == STAG_SMI, 1)) {
                dst[i] = f64_to_u64((double)((int32_t)sv >> 3));
            } else if (tag == STAG_OBJECT || tag == STAG_CELL) {
                uint64_t ptag = tag == STAG_CELL ? PTAG_CELL : PTAG_OBJECT;
                dst[i] = ptag | (sv & ~STAG_MASK);
            } else {
                dst[i] = unpack_sv(cage, sv);
            }
        }
#ifdef IBEX_JIT
        /* @ref LLP 0032.003#2.3 — the capture prefix has committed, with no backedge tick. */
        if (__builtin_expect(vm->jit_loops != NULL && fp->fn_id < vm->num_funcs
                && vm->jit_loops[fp->fn_id].entry, 0)) {
            ip += OP_LEN_GET_UPVALS;
            sh_u32 = fp->fn_id;
            goto L_try_jit_region;
        }
#endif
        NEXT_AT(ip + OP_LEN_GET_UPVALS);
    }

    OP_LABEL(OP_NEW_CELL, new_cell) {
        uint8_t dst = ip[1], src = ip[2];
        if (__builtin_expect(!vm->gc_stress && vm->nursery_ptr + 16u <= vm->nursery_end, 1)) {
            uint32_t sv = pack_sv(vm, fp, &cage, regs[src]);
            if (__builtin_expect(vm->status != DISPATCH_OK, 0)) { vm->fp = fp; return vm->status; }
            if (__builtin_expect(vm->nursery_ptr + 16u <= vm->nursery_end, 1)) {
                uint32_t off = vm->nursery_ptr;
                vm->nursery_ptr = off + 16u;
                uint8_t *p = cage + off;
                uint64_t w0 = (uint64_t)CELL_UPVAL_CELL;
                uint64_t w1 = (uint64_t)sv;
                memcpy(p, &w0, 8);
                memcpy(p + 8, &w1, 8);
                regs[dst] = PTAG_CELL | (uint64_t)off;
                NEXT_AT(ip + OP_LEN_NEW_CELL);
            }
        }
        PREP_SLOW();
        uint64_t r = ibex_slow_new_cell(vm, regs[src]);
        CHECK_SLOW_STATUS();
        regs[dst] = r;
        NEXT_AT(ip + OP_LEN_NEW_CELL);
    }

    /* Pass-4 verifier (`verify_types.rs` / Verus-verified `verify_core.rs`) and IBS0
     * snapshot closure upvalue-demand validation guarantee that `LoadCell`/`StoreCell`
     * cell operands always hold a non-null `PTAG_CELL` pointing to a live `CELL_UPVAL_CELL`. */
    OP_LABEL(OP_LOAD_CELL, load_cell) PRODUCER_SITE(LOAD_CELL) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_capture(OP_LOAD_CELL, ip, fp, cage, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        uint32_t cell_off = (uint32_t)regs[ip[2]];
        uint32_t sv; memcpy(&sv, cage + cell_off + OFF_UPVAL_VALUE, 4);
        /* @ref LLP 0001#3.4 — publish the exact numeric value before testing
         * its signed integer. Leave taken backedges to the metered handler. */
        if ((sv & STAG_MASK) == STAG_SMI) {
            int32_t n = (int32_t)sv >> 3;
            uint8_t dst = ip[1];
            regs[dst] = f64_to_u64((double)n);
            const uint8_t *next = ip + OP_LEN_LOAD_CELL;
            uint8_t op = *next;
            if (op == OP_JSTRICT_EQ_I8_8 || op == OP_JSTRICT_NEQ_I8_8) {
                if (next[1] == dst) {
                    if ((n == (int8_t)next[2]) != (op == OP_JSTRICT_EQ_I8_8))
                        NEXT_AT(next + OP_LENGTHS[OP_JSTRICT_EQ_I8_8]);
                    if ((int8_t)next[3] > 0) NEXT_AT(next + (int8_t)next[3]);
                }
            } else if ((op == OP_JSTRICT_EQ_I8 || op == OP_JSTRICT_NEQ_I8) && next[1] == dst) {
                if ((n == (int8_t)next[2]) != (op == OP_JSTRICT_EQ_I8))
                    NEXT_AT(next + OP_LENGTHS[OP_JSTRICT_EQ_I8]);
                int32_t rel = rd_i16(next + 3);
                if (rel > 0) NEXT_AT(next + rel);
            }
        } else {
            regs[ip[1]] = unpack_sv(cage, sv);
        }
        NEXT_AT(ip + OP_LEN_LOAD_CELL);
    }

    OP_LABEL(OP_STORE_CELL, store_cell) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_capture(OP_STORE_CELL, ip, fp, cage, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        uint32_t sv;
        if (__builtin_expect(pack_sv_noalloc(regs[ip[2]], &sv), 1)) {
            uint32_t cell_off = (uint32_t)regs[ip[1]];
            memcpy(cage + cell_off + OFF_UPVAL_VALUE, &sv, 4);
            check_write_barrier(vm, cage, cell_off, sv);
            NEXT_AT(ip + OP_LEN_STORE_CELL);
        }
        goto L_store_cell_slow;
    }

    OP_LABEL(OP_CALL, call) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Entry entry = arm64_call(OP_CALL, vm, ip, regs, fp, cage, ics, budget, jt);
        if (entry.ready) {
            ip = entry.ip;
            fp = entry.frame;
            regs = entry.regs;
            ics = entry.ics;
            --budget;
            goto *entry.target;
        }
#endif
#ifdef IBEX_FAST_NUMERIC_STEPS
#define TRY_INDEXED_BOUND() do { \
    if (__builtin_expect(_fm->init_kind == INDEXED_BOUND, 0) && \
        budget > 1u && argc == _fm->num_params && !_fm->aot_fn) { \
        uint32_t left = budget; \
        const uint8_t *resume = indexed_bound(vm, cage, ics, _fm, ip, callee_v, regs, &left, &cache.searches); \
        if (resume) { budget = left; NEXT_AT(resume); } \
    } \
} while (0)
#else
#define TRY_INDEXED_BOUND() ((void)0)
#endif
        uint8_t dst = ip[1], base = ip[2], argc = ip[3];
        uint64_t callee_v = regs[base];
        TRY_CALL_CLOSURE(callee_v, regs[base + 1], ip + OP_LEN_CALL, dst, OP_LEN_CALL, argc, 1, {
            if (__builtin_expect(argc <= 3u, 1)) {
                if (argc >= 1u) new_regs[0] = regs[base + 2];
                if (argc >= 2u) new_regs[1] = regs[base + 3];
                if (argc >= 3u) new_regs[2] = regs[base + 4];
            } else if (__builtin_expect(argc <= 8u, 1)) {
                TRY_INDEXED_BOUND();
                /* @ref LLP 0032.002#2.2 — disjoint frames, identical values in overlapping copies. */
                memcpy(new_regs, regs + base + 2, 4 * sizeof(uint64_t));
                memcpy(new_regs + argc - 4, regs + base + 2 + argc - 4, 4 * sizeof(uint64_t));
            } else {
                memcpy(new_regs, regs + base + 2, argc * sizeof(uint64_t));
            }
        });
        slow_callee = callee_v; slow_this = regs[base + 1];
        slow_args = &regs[base + 2]; slow_argc = argc;
        slow_dst = dst; slow_ret_ip = ip + OP_LEN_CALL;
        goto L_call_native_slow;
#undef TRY_INDEXED_BOUND
    }

    OP_LABEL(OP_CONSTRUCT, construct) {
        uint8_t dst = ip[1], base = ip[2], argc = ip[3];
        CallFrame *cnxt = NULL;
        const uint8_t *ccode = NULL;
        int ck = ibex_try_construct_fast(vm, cage, fp, regs, ics, ip + OP_LEN_CONSTRUCT,
                                        dst, base, argc | ((uint64_t)budget << 8), &cnxt, &ccode);
        if (__builtin_expect(ck == 1, 1)) {
            FuncExecMeta *cfm = &vm->funcs[cnxt->fn_id];
            if (__builtin_expect(cfm->aot_fn != NULL, 0)) {
                slow_aot_fn = cfm->aot_fn; slow_aot_nxt = cnxt; slow_aot_code = ccode;
                goto L_call_aot_slow;
            }
            fp = cnxt; regs = cnxt->regs; ics = cfm->ics;
            if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ccode); }
            NEXT_AT(ccode);
        }
        if (ck >= 2) {
            /* @ref LLP 0007.019#2.2 — charge the exact number of guest entries. */
            budget -= (uint32_t)ck - 1u;
            NEXT_AT(ccode);
        }
        if ((regs[base] & PTAG_MASK) == PTAG_OBJECT) {
            uint64_t ch; memcpy(&ch, cage + (uint32_t)regs[base], 8);
            if (((uint32_t)ch & 0xffu) == CELL_NATIVE_FN) {
                uint32_t nbid = (uint32_t)(ch >> 32);
                uint64_t ar;
                if (argc <= 1u && nbid == BID_ARRAY_CTOR
                    && inline_try_array_ctor_fast(vm, cage, &regs[base + 2], argc, &ar)) {
                    regs[dst] = ar;
                    NEXT_AT(ip + OP_LEN_CONSTRUCT);
                } else if ((nbid == BID_WEAKMAP_CTOR || nbid == BID_MAP_CTOR || nbid == BID_SET_CTOR) && argc <= 1u
                    && ibex_try_construct_coll_fast(vm, cage, nbid, &regs[base + 2], argc, &ar)) {
                    regs[dst] = ar;
                    NEXT_AT(ip + OP_LEN_CONSTRUCT);
                }
                if (argc == 1u && nbid == BID_SET_CTOR
                    && ibex_try_new_set_from_array_fast(vm, cage, regs[base + 2], &ar)) {
                    regs[dst] = ar;
                    NEXT_AT(ip + OP_LEN_CONSTRUCT);
                } else if (argc >= 1u && nbid == BID_PROMISE_CTOR) {
                    uint32_t _tb = budget; int pk = ibex_try_construct_promise_fast(vm, cage, fp, ip + OP_LEN_CONSTRUCT, regs[base + 2], &_tb, &ar); budget = _tb;
                    cage = vm->cage_base;
                    if (pk == 1) {
                        regs[dst] = ar;
                        NEXT_AT(ip + OP_LEN_CONSTRUCT);
                    } else if (pk == 2) {
                        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
                        return vm->status;
                    }
                }
            }
        }
        PREP_SLOW(); vm->fuel_budget_left = budget;
        uint64_t r = ibex_slow_construct(vm, regs[base], &regs[base + 2], argc);
        budget = vm->fuel_budget_left; CHECK_SLOW_STATUS();
        regs[dst] = r; NEXT_AT(ip + OP_LEN_CONSTRUCT);
    }

    OP_LABEL(OP_CALL_BUILTIN, call_builtin) {
        uint8_t dst = ip[1], base = ip[4], argc = ip[5];
        uint16_t bid = rd_u16(ip + 2);
        if (__builtin_expect(bid == BID_BIGINT_STEP && argc == 2u, 1)) {
            uint64_t a = regs[base], b = regs[base + 1];
            if (__builtin_expect((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS), 1)) {
                regs[dst] = f64_to_u64(u64_to_f64(a) + u64_to_f64(b));
                NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
            }
        } else if (bid == BID_TO_PROPERTY_KEY && argc >= 1u) {
            uint64_t a = regs[base];
            if (__builtin_expect((a & PTAG_MASK) != PTAG_OBJECT, 1)) {
                regs[dst] = a;
                NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
            }
        } else if (bid == BID_IS_FAST_ARRAY && argc >= 1u) {
            uint64_t a = regs[base];
            if ((a & PTAG_MASK) != PTAG_OBJECT) {
                regs[dst] = ETAG_FALSE;
                NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
            }
            const uint8_t *ap = cage + (uint32_t)a;
            uint32_t ameta, aproto, aprops;
            memcpy(&ameta, ap, 4);
            memcpy(&aproto, ap + 8, 4);
            memcpy(&aprops, ap + 16, 4);
            if ((ameta & 0xffu) != CELL_ARRAY || aproto != vm->array_proto || aprops != 0u
                || (argc >= 2u && regs[base + 1] == ETAG_TRUE && (ameta >> 16) > 1u)) {
                regs[dst] = ETAG_FALSE;
                NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
            }
            if (__builtin_expect(vm->fast_array_valid_epoch == vm->proto_epoch, 1)) {
                regs[dst] = ETAG_TRUE;
                NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
            }
        } else if (bid == BID_PRIVATE_BRAND_GET && argc == 2u) {
            uint64_t pbr;
            if (__builtin_expect(ibex_try_private_brand_get(vm, cage, regs[base], regs[base + 1], &pbr), 1)) {
                regs[dst] = pbr;
                NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
            }
        } else if (bid == BID_REFLECT_APPLY || bid == BID_CALL_SUPER
                   || bid == BID_CALL_SUPER_SPREAD || bid == BID_CALL_SUPER_FORWARD) {
            CallFrame *snxt = NULL;
            const uint8_t *scode = NULL;
            const uint8_t *ret_ip = ip + OP_LEN_CALL_BUILTIN;
            int forwarded = 0;
            if (bid == BID_REFLECT_APPLY) {
                /* @ref LLP 0019.003#35-large-argument-lists — recursive spread calls
                 * must push a VM frame rather than recursively enter Rust. */
                if (argc == 3u && (regs[base] & PTAG_MASK) == PTAG_OBJECT
                    && (regs[base + 2] & PTAG_MASK) == PTAG_OBJECT) {
                    if (!verify_forward_target(vm, regs[base], fp, ip, budget)) return vm->status;
                    uint64_t result = ETAG_UNDEFINED;
                    forwarded = ibex_try_fn_call_fast(vm, cage, fp, regs, ics, ret_ip, dst,
                        regs[base], regs + base + 1, 2u, 1, &snxt, &scode, &result);
                    if (forwarded == 2) {
                        regs[dst] = result;
                        NEXT_AT(ret_ip);
                    }
                    if (forwarded == 1) snxt->call_len = OP_LEN_CALL_BUILTIN;
                }
            } else if (argc >= 2u && (regs[base + 1] & PTAG_MASK) == PTAG_OBJECT) {
                forwarded = ibex_try_call_super_fast(vm, cage, fp, regs, ics, ret_ip, dst,
                                                     bid, base, argc, &snxt, &scode);
            }
            if (forwarded) {
                FuncExecMeta *sfm = &vm->funcs[snxt->fn_id];
                if (__builtin_expect(sfm->aot_fn != NULL, 0)) {
                    slow_aot_fn = sfm->aot_fn; slow_aot_nxt = snxt; slow_aot_code = scode;
                    goto L_call_aot_slow;
                }
                fp = snxt; regs = snxt->regs; ics = sfm->ics;
                if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(scode); }
                NEXT_AT(scode);
            }
            if (bid == BID_CALL_SUPER || bid == BID_CALL_SUPER_SPREAD) {
                uint64_t br;
                if (__builtin_expect(ibex_try_call_builtin_extra(vm, cage, bid, &regs[base], argc, &br), 1)) {
                    regs[dst] = br;
                    NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
                }
            }
        } else if (bid == BID_OBJECT_REST && argc >= 2u && argc <= 7u) {
            uint64_t rr;
            if (__builtin_expect(ibex_try_object_rest_fast(vm, cage, &regs[base], argc, &rr), 1)) {
                regs[dst] = rr;
                NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
            }
        } else if (bid == BID_SET_GENERATOR_PROTO && argc == 1u) {
            uint64_t gpr;
            if (__builtin_expect(ibex_try_set_generator_proto_fast(vm, cage, regs[base], fp->closure, &gpr), 1)) {
                regs[dst] = gpr;
                NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
            }
        } else if (bid == BID_AWAIT_PROMISE_THEN && argc == 3u) {
            uint64_t awr;
            if (ibex_try_await_promise_pending_fast(vm, cage, &regs[base], argc, &awr)) {
                regs[dst] = awr;
                NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
            }
        } else if (bid == BID_FOR_IN_KEYS || bid == BID_TAG_ARGUMENTS_OBJ || bid == BID_REGEXP_LIT_TEST || bid == BID_REGEXP_CTOR || bid == BID_CREATE_DATA_PROPERTY || bid == BID_ARRAY_APPEND_ITERABLE || bid == BID_REFLECT_GET || bid == BID_COPY_DATA_PROPERTIES || bid == BID_OBJECT_ASSIGN || bid == BID_ITER_REST) {
#ifdef IBEX_FAST_NUMERIC_STEPS
            if (bid == BID_FOR_IN_KEYS && fp->fn_id < vm->num_funcs &&
                vm->funcs[fp->fn_id].init_kind == FILTER_KEYS) {
                const FuncExecMeta *fm = vm->funcs + fp->fn_id;
                const uint8_t *end = copy_keys(vm, cage, ics, regs, ip, fm, regs[base], &budget);
                if (end) NEXT_AT(end);
            }
#endif
            uint64_t br;
            if (__builtin_expect(ibex_try_call_builtin_extra(vm, cage, bid, &regs[base], argc, &br), 1)) {
                regs[dst] = br;
                NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
            }
            if (bid == BID_ARRAY_APPEND_ITERABLE && argc == 2u) {
                uint32_t _tb = budget; int ak = ibex_try_array_append_iterable_w24(vm, cage, fp, ip + OP_LEN_CALL_BUILTIN, regs[base], regs[base + 1], &_tb); budget = _tb;
                cage = vm->cage_base;
                if (ak == 1) {
                    regs[dst] = ETAG_UNDEFINED;
                    NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
                }
                if (ak == 2) {
                    if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
                    return vm->status;
                }
            }
        }
        PREP_SLOW(); vm->fuel_budget_left = budget;
        uint64_t r = ibex_slow_call_builtin(vm, bid, &regs[base], argc);
        budget = vm->fuel_budget_left; CHECK_SLOW_STATUS();
        regs[dst] = r; NEXT_AT(ip + OP_LEN_CALL_BUILTIN);
    }

    OP_LABEL(OP_NEW_CLOSURE1, new_closure1) { sh_u32 = rd_u16(ip + 2); sh_u8 = ip[4]; sh_next = ip + OP_LEN_NEW_CLOSURE1; goto L_new_closure1_body; }
    OP_LABEL(OP_NEW_CLOSURE1_8, new_closure1_8) { sh_u32 = ip[2]; sh_u8 = ip[3]; sh_next = ip + OP_LEN_NEW_CLOSURE1_8; goto L_new_closure1_body; }

#if defined(IBEX_ARM64_INTERP_FAST_PATHS) && !defined(IBEX_JIT)
/* @ref LLP 0001#8 — commit each result and entry tick before the next call.
 * @ref LLP 0032.004#2.2 — the last selector supplies the position hint. */
#define TRY_PROJECTION(argc_, obj_, key_, ret_) do { \
    if (((uint32_t)(_fm->init_kind - ARG_LENGTH) <= FIRST_UNIT_TEST - ARG_LENGTH || \
         _fm->init_kind == GUARDED_RETURN) && budget > 1u && \
        try_projection(vm, cage, _fm, (argc_), (obj_), (key_), regs + dst)) { \
        --budget; \
        const uint8_t *_selector = ip, *_next = (ret_); \
        if ((argc_) == 2u && _fm->init_kind == ARG_ELEMENT && *_next == OP_CALL2 && \
            _next[3] == dst && budget > 1u && select_field(vm, cage, _next, regs, fp)) { \
            --budget; \
            _selector = _next; \
            _next += OP_LENGTHS[OP_CALL2]; \
        } \
        if ((argc_) == 2u && *_next == OP_CALL_THIS1 && _next[4] == _selector[1] && \
            map_get_at_index(vm, cage, _next, regs, regs[_selector[4]])) \
            _next += OP_LENGTHS[OP_CALL_THIS1]; \
        NEXT_AT(_next); \
    } \
} while (0)
#else
#define TRY_PROJECTION(argc_, obj_, key_, ret_) ((void)0)
#endif

/* @ref LLP 0001#8 — CALL1 and CALL2 on ARM64 already offered every
 * verified projection to TRY_PROJECTION. Neither an AOT callee nor the
 * last tick is eligible. A failed proof now enters the ordinary frame. */
#ifdef IBEX_ARM64_DISPATCH
#define TRY_PORTABLE_PROJECTION(...) ((void)0)
#else
#define TRY_PORTABLE_PROJECTION TRY_PROJECTION
#endif

    OP_LABEL(OP_CALL0, call0) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Entry entry = arm64_call(OP_CALL0, vm, ip, regs, fp, cage, ics, budget, jt);
        if (entry.ready) {
            ip = entry.ip;
            fp = entry.frame;
            regs = entry.regs;
            ics = entry.ics;
            --budget;
            goto *entry.target;
        }
#endif
        uint8_t dst = ip[1];
        uint64_t callee_v = regs[ip[2]];
        TRY_CALL_CLOSURE(callee_v, ETAG_UNDEFINED, ip + OP_LEN_CALL0, dst, OP_LEN_CALL0, 0u, 1, {});
        slow_callee = callee_v; slow_this = ETAG_UNDEFINED;
        slow_args = NULL; slow_argc = 0u;
        slow_dst = dst; slow_ret_ip = ip + OP_LEN_CALL0;
        goto L_call_native_slow;
    }

/* @ref LLP 0007.019#2.2 — probe only after the closure and both
 * stack bounds have been checked. Leave the last tick to normal entry. */
#ifdef IBEX_JIT
#define TRY_UNARY_PREDICATE(ret_) do { \
    if (__builtin_expect(_fm->init_kind == UNARY_PREDICATE, 0) && budget > 1u && !_fm->aot_fn && \
        vm->jit_fns && !vm->jit_fns[_fn_id] && vm->jit_hotness[_fn_id] == 0xffffu && \
        try_unary_predicate(vm, cage, _fm, regs[ip[3]], regs + dst)) { \
        --budget; \
        NEXT_AT(ret_); \
    } \
} while (0)
#else
#define TRY_UNARY_PREDICATE(ret_) ((void)0)
#endif
    OP_LABEL(OP_CALL1, call1) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Entry entry = arm64_call(OP_CALL1, vm, ip, regs, fp, cage, ics, budget, jt);
        if (entry.ready && !entry.target) {
            uint8_t dst = ip[1];
            const FuncExecMeta *_fm = entry.plan;
            TRY_PROJECTION(1u, regs[ip[3]], ETAG_UNDEFINED, ip + OP_LEN_CALL1);
        } else if (entry.ready) {
            ip = entry.ip;
            fp = entry.frame;
            regs = entry.regs;
            ics = entry.ics;
            --budget;
            goto *entry.target;
        }
#endif
        uint8_t dst = ip[1];
        uint64_t callee_v = regs[ip[2]];
        TRY_CALL_CLOSURE(callee_v, ETAG_UNDEFINED, ip + OP_LEN_CALL1, dst, OP_LEN_CALL1, 1u, 1, {
            TRY_PORTABLE_PROJECTION(1u, regs[ip[3]], ETAG_UNDEFINED, ip + OP_LEN_CALL1);
            TRY_UNARY_PREDICATE(ip + OP_LEN_CALL1);
            new_regs[0] = regs[ip[3]];
        });
        uint64_t arg = regs[ip[3]];
#ifdef IBEX_FAST_NUMERIC_STEPS
        /* @ref LLP 0007.019#2.5 — a proxy needs the ordinary native path. */
        if (plain_native(cage, callee_v, BID_ARRAY_IS_ARRAY) &&
            inline_try_array_is_array(vm, cage, arg, regs + dst))
            NEXT_AT(ip + OP_LEN_CALL1);
#endif
        /* @ref LLP 0007.018#2.3 — native String and Number calls on a string. */
        if (string_conversion(vm, cage, callee_v, arg, regs + dst))
            NEXT_AT(ip + OP_LEN_CALL1);
        slow_callee = callee_v; slow_this = ETAG_UNDEFINED;
        slow_abuf[0] = arg; slow_args = slow_abuf; slow_argc = 1u;
        slow_dst = dst; slow_ret_ip = ip + OP_LEN_CALL1;
        goto L_call_native_slow;
    }

#undef TRY_UNARY_PREDICATE

/* @ref LLP 0007.019#2.2 — TRY_CALL_CLOSURE verified the same-module
 * closure and stack space. Only the two input registers are initialized.
 * A miss builds the frame normally. A hit charges the factory, constructor
 * and forwarded initializer together before continuing in the caller. */
#ifdef IBEX_JIT
#define TRY_RECORD_FACTORY(ret_) do { \
    if (_fm->init_kind == INIT_RECORD_UPDATES && budget > 3u && \
        !_fm->aot_fn && vm->jit_fns && !vm->jit_fns[_fn_id] && vm->jit_hotness[_fn_id] == 0xffffu && \
        ibex_init_factory(vm, cage, _fm, _nxt, new_regs, regs + dst)) { \
        budget -= 3u; \
        NEXT_AT(ret_); \
    } \
} while (0)
#else
#define TRY_RECORD_FACTORY(ret_) ((void)0)
#endif

    OP_LABEL(OP_CALL2, call2) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Entry entry = arm64_call(OP_CALL2, vm, ip, regs, fp, cage, ics, budget, jt);
        if (entry.ready && !entry.target) {
            uint8_t dst = ip[1];
            const FuncExecMeta *_fm = entry.plan;
            TRY_PROJECTION(2u, regs[ip[3]], regs[ip[4]], ip + OP_LEN_CALL2);
        } else if (entry.ready) {
            ip = entry.ip;
            fp = entry.frame;
            regs = entry.regs;
            ics = entry.ics;
            --budget;
            goto *entry.target;
        }
#endif
        uint8_t dst = ip[1];
        uint64_t callee_v = regs[ip[2]];
        TRY_CALL_CLOSURE(callee_v, ETAG_UNDEFINED, ip + OP_LEN_CALL2, dst, OP_LEN_CALL2, 2u, 1, {
            TRY_PORTABLE_PROJECTION(2u, regs[ip[3]], regs[ip[4]], ip + OP_LEN_CALL2);
            new_regs[0] = regs[ip[3]];
            new_regs[1] = regs[ip[4]];
            TRY_RECORD_FACTORY(ip + OP_LEN_CALL2);
        });
#if defined(IBEX_ARM64_INTERP_FAST_PATHS) && !defined(IBEX_JIT)
        if ((callee_v & PTAG_MASK) == PTAG_OBJECT && regs[ip[4]] == f64_to_u64(2.0)) {
            const uint8_t *next = numeric_run(vm, cage, regs, ip);
            if (next != ip) NEXT_AT(next);
        }
#endif
        slow_callee = callee_v; slow_this = ETAG_UNDEFINED;
        slow_abuf[0] = regs[ip[3]]; slow_abuf[1] = regs[ip[4]];
        slow_args = slow_abuf; slow_argc = 2u;
        slow_dst = dst; slow_ret_ip = ip + OP_LEN_CALL2;
        goto L_call_native_slow;
    }

#undef TRY_PORTABLE_PROJECTION

    OP_LABEL(OP_CALL3, call3) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Entry entry = arm64_call(OP_CALL3, vm, ip, regs, fp, cage, ics, budget, jt);
        if (entry.ready) {
            ip = entry.ip;
            fp = entry.frame;
            regs = entry.regs;
            ics = entry.ics;
            --budget;
            goto *entry.target;
        }
#endif
        uint8_t dst = ip[1];
        uint64_t callee_v = regs[ip[2]];
        TRY_CALL_CLOSURE(callee_v, ETAG_UNDEFINED, ip + OP_LEN_CALL3, dst, OP_LEN_CALL3, 3u, 1, {
            new_regs[0] = regs[ip[3]]; new_regs[1] = regs[ip[4]]; new_regs[2] = regs[ip[5]];
        });
        slow_callee = callee_v; slow_this = ETAG_UNDEFINED;
        slow_abuf[0] = regs[ip[3]]; slow_abuf[1] = regs[ip[4]]; slow_abuf[2] = regs[ip[5]];
        slow_args = slow_abuf; slow_argc = 3u;
        slow_dst = dst; slow_ret_ip = ip + OP_LEN_CALL3;
        goto L_call_native_slow;
    }

    OP_LABEL(OP_CALL_THIS0, call_this0) {
        uint8_t dst = ip[1];
        uint64_t callee_v = regs[ip[2]], this_v = regs[ip[3]];
        TRY_CALL_CLOSURE(callee_v, this_v, ip + OP_LEN_CALL_THIS0, dst, OP_LEN_CALL_THIS0, 0u, 1, {});
        slow_callee = callee_v; slow_this = this_v;
        slow_args = NULL; slow_argc = 0u;
        slow_dst = dst; slow_ret_ip = ip + OP_LEN_CALL_THIS0;
        goto L_call_native_slow;
    }

    OP_LABEL(OP_CALL_THIS1, call_this1) {
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
/* @ref LLP 0007.019#2.2 — keep the evaluated receiver, argument and callee on a miss. */
#define TRY_SAVED_FIELD() do { \
    if (_fm->init_kind == LIMIT_GUARD || (_fm->init_kind == FIELD_PUSH && _fm->init_data)) { \
        uint32_t ticks = ibex_try_field_read(vm, cage, _fm, _fn_id, this_v, 1, a0, budget, \
                                            _nxt, new_regs, regs + dst); \
        if (ticks) { budget -= ticks; NEXT_AT(ip + OP_LEN_CALL_THIS1); } \
    } \
} while (0)
#else
#define TRY_SAVED_FIELD() ((void)0)
#endif
        uint8_t dst = ip[1];
        uint64_t callee_v = regs[ip[2]], this_v = regs[ip[3]];
        uint64_t a0 = regs[ip[4]];
#ifdef IBEX_FAST_NUMERIC_STEPS
        uint32_t bid = interp_native_id(cage, callee_v);
        /* @ref LLP 0007.019#2.5 — the callee and receiver are already
         * evaluated. An argument may have replaced the original method. */
        if (bid == BID_ARRAY_PUSH && !rd_u32(cage + (uint32_t)callee_v + OFF_NF_BOUND_CAP) &&
            inline_array_push_one(vm, cage, this_v, a0, regs + dst))
            NEXT_AT(ip + OP_LEN_CALL_THIS1);
        if (inline_unary_math(bid, a0, regs + dst)) NEXT_AT(ip + OP_LEN_CALL_THIS1);
        if ((bid == BID_STRING_CHAR_CODE_AT || bid == BID_STRING_CHAR_AT) &&
            inline_string_unit(vm, cage, this_v, bid, a0, regs + dst))
            NEXT_AT(ip + OP_LEN_CALL_THIS1);
        /* @ref LLP 0032.004#2.2 — the saved native and receiver are live
         * after argument evaluation. Reuse the property call lookup. */
        if (bid == BID_MAP_GET || bid == BID_MAP_HAS || bid == BID_SET_HAS) {
            uint64_t result;
            if (ibex_try_coll_lookup_fast(vm, cage, this_v, &a0, (bid << 16) | 1u, &result)) {
                regs[dst] = result;
                NEXT_AT(ip + OP_LEN_CALL_THIS1);
            }
        }
        if (bid >= BID_DATAVIEW_GET_INT8 && bid <= BID_DATAVIEW_GET_FLOAT64) {
            const uint8_t *next = dataview_reads(vm, cage, regs, ics, this_v, bid,
                a0, ETAG_UNDEFINED, dst, ip + OP_LEN_CALL_THIS1);
            if (next) NEXT_AT(next);
        }
#endif
#ifdef IBEX_JIT
        /* @ref LLP 0003#2 — use the fixed arity and the live native ID.
         * Keep all slow operands ready if the matcher declines. */
        if ((callee_v & PTAG_MASK) == PTAG_OBJECT) {
            uint64_t header;
            memcpy(&header, cage + (uint32_t)callee_v, 8);
#if defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
            // @ref LLP 0007.001#3.2 — probe the live native after evaluating the arguments.
            uint32_t bid = (uint32_t)(header >> 32);
            if ((uint8_t)header == CELL_NATIVE_FN && bid >= BID_DATAVIEW_GET_INT8 &&
                bid <= BID_DATAVIEW_GET_FLOAT64 && vm->direct_view) {
                uint64_t result;
                if (ibex_try_call_dataview_fast(vm, cage, bid, this_v, &a0, 1u, &result)) {
                    regs[dst] = result;
                    NEXT_AT(ip + OP_LEN_CALL_THIS1);
                }
            }
            /* @ref LLP 0007.019#2.5 — use the evaluated method and argument.
             * The helper may already have reserved a box on a miss, so go
             * straight to the normal Rust call without a second attempt. */
            if ((uint8_t)header == CELL_NATIVE_FN && bid == BID_ARRAY_PUSH) {
                uint64_t result;
                if (ibex_try_array_push_fast(vm, cage, this_v, &a0, 1, &result)) {
                    regs[dst] = result;
                    NEXT_AT(ip + OP_LEN_CALL_THIS1);
                }
                slow_callee = callee_v; slow_this = this_v;
                slow_abuf[0] = a0; slow_args = slow_abuf; slow_argc = 1u;
                slow_dst = dst; slow_ret_ip = ip + OP_LEN_CALL_THIS1;
                goto L_dispatch_native_miss;
            }
#endif
            if (__builtin_expect((uint8_t)header == CELL_NATIVE_FN
                    && (uint32_t)(header >> 32) == BID_REGEXP_EXEC, 0) && !vm->no_regexp_route) {
                slow_callee = callee_v; slow_this = this_v;
                slow_abuf[0] = a0; slow_args = slow_abuf; slow_argc = 1u;
                slow_dst = dst; slow_ret_ip = ip + OP_LEN_CALL_THIS1;
                uint64_t result = ETAG_UNDEFINED;
                if (ibex_direct_exec(vm, cage, this_v, slow_args, &result)) {
                    regs[dst] = result;
                    NEXT_AT(ip + OP_LEN_CALL_THIS1);
                }
                goto L_dispatch_native_miss;
            }
        }
#elif defined(IBEX_DIRECT_METHOD_CALLS)
        /* @ref LLP 0007.019#2.5 — check the saved function after argument
         * evaluation. A declined push may have reserved a number box. */
        if ((callee_v & PTAG_MASK) == PTAG_OBJECT) {
            uint64_t header;
            memcpy(&header, cage + (uint32_t)callee_v, 8);
            uint32_t native = (uint32_t)(header >> 32);
            int direct_keys = native == BID_OBJECT_KEYS;
#ifdef IBEX_FAST_NUMERIC_STEPS
            /* @ref LLP 0004#enumerable-record-comparisons — the shared call path
             * checks the exact continuation before materializing the key array. */
            if (direct_keys && vm->funcs[fp->fn_id].init_kind == RECORD_DIFF) direct_keys = 0;
#endif
            if ((uint8_t)header == CELL_NATIVE_FN && (direct_keys || native == BID_ARRAY_PUSH)) {
                uint64_t result;
                int hit = native == BID_OBJECT_KEYS ?
                    ibex_try_call_builtin_extra(vm, cage, native, &a0, 1, &result) :
                    ibex_try_array_push_fast(vm, cage, this_v, &a0, 1, &result);
                if (hit) {
                    regs[dst] = result;
                    NEXT_AT(ip + OP_LEN_CALL_THIS1);
                }
                slow_callee = callee_v; slow_this = this_v;
                slow_abuf[0] = a0; slow_args = slow_abuf; slow_argc = 1u;
                slow_dst = dst; slow_ret_ip = ip + OP_LEN_CALL_THIS1;
                goto L_dispatch_native_miss;
            }
        }
#endif
        TRY_CALL_CLOSURE(callee_v, this_v, ip + OP_LEN_CALL_THIS1, dst, OP_LEN_CALL_THIS1, 1u, 1, {
            new_regs[0] = a0;
            TRY_SAVED_FIELD();
        });
        if (__builtin_expect((callee_v & PTAG_MASK) == PTAG_OBJECT, 1)) {
            uint64_t nch; memcpy(&nch, cage + (uint32_t)callee_v, 8);
            if (__builtin_expect(((uint32_t)nch & 0xffu) == CELL_NATIVE_FN && (uint32_t)(nch >> 32) == BID_ARRAY_IS_ARRAY, 0)) {
                uint64_t ar_res;
                if (inline_try_array_is_array(vm, cage, a0, &ar_res)) {
                    regs[dst] = ar_res;
                    NEXT_AT(ip + OP_LEN_CALL_THIS1);
                }
            }
        }
        slow_callee = callee_v; slow_this = this_v;
        slow_abuf[0] = a0; slow_args = slow_abuf; slow_argc = 1u;
        slow_dst = dst; slow_ret_ip = ip + OP_LEN_CALL_THIS1;
        goto L_call_native_slow;
    }

#undef TRY_SAVED_FIELD

    OP_LABEL(OP_CALL_THIS2, call_this2) {
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
#define TRY_ARG_SELECT() do { \
    if (_fm->init_kind == ARG_SELECT && budget > 2u && \
        ibex_select_argument(vm, cage, _fm, _fn_id, this_v, _nxt, new_regs, new_regs, regs + dst)) { \
        budget -= 2u; \
        NEXT_AT(ip + OP_LEN_CALL_THIS2); \
    } \
} while (0)
#define TRY_ARG_COMPARE() do { \
    if ((_fm->init_kind == FIELD_LT || _fm->init_kind == FIELD_GT) && budget > 1u && \
        !_fm->aot_fn && vm->jit_fns && vm->jit_fns[_fn_id] && vm->jit_depth < IBEX_AOT_MAX_DEPTH) { \
        uint32_t take; \
        if (compare_arguments(cage, _fm, new_regs[0], new_regs[1], &take)) { \
            regs[dst] = ETAG_BOOL | take; \
            --budget; \
            NEXT_AT(ip + OP_LEN_CALL_THIS2); \
        } \
    } \
} while (0)
#else
#define TRY_ARG_SELECT() ((void)0)
#define TRY_ARG_COMPARE() ((void)0)
#endif
        uint8_t dst = ip[1];
        uint64_t callee_v = regs[ip[2]], this_v = regs[ip[3]];
#ifdef IBEX_FAST_NUMERIC_STEPS
        uint32_t bid = interp_native_id(cage, callee_v);
        if (inline_min_max(bid, regs[ip[4]], regs[ip[5]], regs + dst)) NEXT_AT(ip + OP_LEN_CALL_THIS2);
        if (bid >= BID_DATAVIEW_GET_INT8 && bid <= BID_DATAVIEW_GET_FLOAT64) {
            const uint8_t *next = dataview_reads(vm, cage, regs, ics, this_v, bid,
                regs[ip[4]], regs[ip[5]], dst, ip + OP_LEN_CALL_THIS2);
            if (next) NEXT_AT(next);
        }
#endif
#ifdef IBEX_JIT
        /* @ref LLP 0003#2 — same contract for two-argument replace. */
        if ((callee_v & PTAG_MASK) == PTAG_OBJECT) {
            uint64_t header;
            memcpy(&header, cage + (uint32_t)callee_v, 8);
#if defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
            // @ref LLP 0007.001#3.2 — probe the live native after evaluating the arguments.
            uint32_t bid = (uint32_t)(header >> 32);
            if ((uint8_t)header == CELL_NATIVE_FN && inline_min_max(bid, regs[ip[4]], regs[ip[5]], regs + dst))
                NEXT_AT(ip + OP_LEN_CALL_THIS2);
            if ((uint8_t)header == CELL_NATIVE_FN && bid >= BID_DATAVIEW_SET_INT8 &&
                bid <= BID_DATAVIEW_SET_FLOAT64 && vm->direct_view) {
                uint64_t args[2] = { regs[ip[4]], regs[ip[5]] };
                uint64_t result;
                if (ibex_try_call_dataview_fast(vm, cage, bid, this_v, args, 2u, &result)) {
                    regs[dst] = result;
                    NEXT_AT(ip + OP_LEN_CALL_THIS2);
                }
            }
#endif
            if (__builtin_expect((uint8_t)header == CELL_NATIVE_FN
                    && (uint32_t)(header >> 32) == BID_STRING_REPLACE, 0) && !vm->no_regexp_route) {
                slow_callee = callee_v; slow_this = this_v;
                slow_abuf[0] = regs[ip[4]]; slow_abuf[1] = regs[ip[5]];
                slow_args = slow_abuf; slow_argc = 2u;
                slow_dst = dst; slow_ret_ip = ip + OP_LEN_CALL_THIS2;
                uint64_t result = ETAG_UNDEFINED;
                if (ibex_direct_replace(vm, cage, this_v, slow_args, &result)) {
                    regs[dst] = result;
                    NEXT_AT(ip + OP_LEN_CALL_THIS2);
                }
                goto L_dispatch_native_miss;
            }
        }
#endif
        TRY_CALL_CLOSURE(callee_v, this_v, ip + OP_LEN_CALL_THIS2, dst, OP_LEN_CALL_THIS2, 2u, 1, {
            new_regs[0] = regs[ip[4]];
            new_regs[1] = regs[ip[5]];
            TRY_ARG_SELECT();
            TRY_ARG_COMPARE();
            TRY_RECORD_FACTORY(ip + OP_LEN_CALL_THIS2);
        });
        slow_callee = callee_v; slow_this = this_v;
        slow_abuf[0] = regs[ip[4]]; slow_abuf[1] = regs[ip[5]];
        slow_args = slow_abuf; slow_argc = 2u;
        slow_dst = dst; slow_ret_ip = ip + OP_LEN_CALL_THIS2;
        goto L_call_native_slow;
    }
#undef TRY_ARG_SELECT
#undef TRY_ARG_COMPARE

    OP_LABEL(OP_CALL_PROP0, call_prop0) { CALL_HEADER(OP_LEN_CALL_PROP0); goto L_call_prop0_body; }
    OP_LABEL(OP_CALL_PROP0_8, call_prop0_8) { CALL_HEADER(OP_LEN_CALL_PROP0_8); goto L_call_prop0_body; }
    OP_LABEL(OP_CALL_PROP1, call_prop1) { CALL_HEADER(OP_LEN_CALL_PROP1); goto L_call_prop1_body; }
    OP_LABEL(OP_CALL_PROP1_8, call_prop1_8) { CALL_HEADER(OP_LEN_CALL_PROP1_8); goto L_call_prop1_body; }
    OP_LABEL(OP_CALL_PROP2, call_prop2) { CALL_HEADER(OP_LEN_CALL_PROP2); goto L_call_prop2_body; }
    OP_LABEL(OP_CALL_PROP2_8, call_prop2_8) { CALL_HEADER(OP_LEN_CALL_PROP2_8); goto L_call_prop2_body; }
    OP_LABEL(OP_NEW_REST_ARRAY, new_rest_array) {
#if defined(__aarch64__) && !defined(IBEX_JIT)
        /* @ref LLP 0032.002#2.4 — two forwarded calls need two ticks
         * and one spare. An entry miss has not allocated the rest array. */
        const FuncExecMeta *entry = vm->funcs + fp->fn_id;
        if (entry->init_kind == REST_WRAPPER && entry->code == ip && !entry->aot_fn) {
            extern int ibex_rest_index(VmState *, CallFrame *, uint64_t *, uint8_t, uint32_t);
            uint64_t value;
            if (ibex_rest_index(vm, fp, &value, (uint8_t)entry->init_data, budget)) {
                const uint8_t *ret = ip + (entry->init_data >> 8);
                budget -= 2u;
                regs[ret[1]] = value;
                NEXT_AT(ret);
            }
        }
#endif
#ifdef IBEX_JIT
        if (vm->funcs[fp->fn_id].init_kind == INIT_ARGUMENT_FOLD) {
            const FuncExecMeta *fold = &vm->funcs[fp->fn_id];
            uint64_t list;
            if (init_argument_fold(vm, cage, fp, budget, &list)) {
                const uint8_t *ret = fold->code + fold->init_data;
                budget -= 2u * fp->argc;
                regs[ret[1]] = list;
                NEXT_AT(ret);
            }
        }
        if ((int32_t)fp->mod_id < 0 && vm->funcs[fp->fn_id].init_kind == INIT_FORWARD && budget > 1u) {
            sh_next = ip + OP_LEN_NEW_REST_ARRAY;
            goto L_forward_init_body;
        }
L_materialize_rest: ;
#endif
        uint64_t r;
        if (__builtin_expect(ibex_try_new_rest_array_fast(vm, cage, fp, ip[2], &r), 1)) {
            regs[ip[1]] = r;
            NEXT_AT(ip + OP_LEN_NEW_REST_ARRAY);
        }
        PREP_SLOW();
        r = ibex_slow_new_rest_array(vm, ip[2]);
        CHECK_SLOW_STATUS();
        regs[ip[1]] = r;
        NEXT_AT(ip + OP_LEN_NEW_REST_ARRAY);
    }

    OP_LABEL(OP_THROW, throw_op) { HANDLE_THROW(regs[ip[1]]); }
    OP_LABEL(OP_THROW_ERROR, throw_error) { sh_u32 = rd_u16(ip + 2); goto L_throw_error_body; }
    OP_LABEL(OP_THROW_ERROR8, throw_error8) { sh_u32 = ip[2]; goto L_throw_error_body; }
    OP_LABEL(OP_ITER_OPEN, iter_open) {
        uint64_t r;
        if (__builtin_expect(ibex_try_iter_open_fast(vm, cage, regs[ip[2]], &r), 1)) {
            regs[ip[1]] = r;
            NEXT_AT(ip + OP_LEN_ITER_OPEN);
        }
        PREP_SLOW(); vm->fuel_budget_left = budget;
        r = ibex_slow_iter_open(vm, regs[ip[2]]);
        budget = vm->fuel_budget_left; CHECK_SLOW_STATUS();
        regs[ip[1]] = r;
        NEXT_AT(ip + OP_LEN_ITER_OPEN);
    }
    OP_LABEL(OP_ITER_NEXT, iter_next) { sh_rel = rd_i16(ip + 4); sh_next = ip + OP_LEN_ITER_NEXT; goto L_iter_next_body; }
    OP_LABEL(OP_ITER_NEXT8, iter_next8) { sh_rel = (int8_t)ip[4]; sh_next = ip + OP_LEN_ITER_NEXT8; goto L_iter_next_body; }
    OP_LABEL(OP_ITER_CLOSE, iter_close) {
        if (__builtin_expect(ibex_try_iter_close_fast(vm, cage, regs[ip[1]]), 1)) {
            NEXT_AT(ip + OP_LEN_ITER_CLOSE);
        }
        uint32_t _tb = budget; int ck = ibex_try_iter_close_closure_fast(vm, cage, fp, ip + OP_LEN_ITER_CLOSE, regs[ip[1]], ip[2], &_tb); budget = _tb;
        cage = vm->cage_base;
        if (__builtin_expect(ck == 1, 1)) {
            NEXT_AT(ip + OP_LEN_ITER_CLOSE);
        }
        if (__builtin_expect(ck == 2, 0)) {
            if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
            return vm->status;
        }
        PREP_SLOW(); vm->fuel_budget_left = budget;
        ibex_slow_iter_close(vm, regs[ip[1]], ip[2]);
        budget = vm->fuel_budget_left; CHECK_SLOW_STATUS();
        NEXT_AT(ip + OP_LEN_ITER_CLOSE);
    }
    OP_LABEL(OP_INSTANCE_OF, instanceof_op) {
        uint32_t r = 0u;
        if (__builtin_expect(ibex_rt_instanceof_fast(vm, cage, regs[ip[2]], regs[ip[3]], &r), 1)) {
            regs[ip[1]] = ETAG_BOOL | r;
#ifdef IBEX_JIT
            /* @ref LLP 0032.003#2.3 — enter a chain only after the actual test. */
            if (__builtin_expect(!r && vm->jit_loops != NULL &&
                    fp->fn_id < vm->num_funcs && vm->jit_loops[fp->fn_id].entry, 0)) {
                ip += OP_LEN_INSTANCE_OF;
                sh_u32 = fp->fn_id;
                goto L_try_jit_region;
            }
#endif
            NEXT_AT(ip + OP_LEN_INSTANCE_OF);
        }
        PREP_SLOW();
        r = ibex_slow_instanceof(vm, regs[ip[2]], regs[ip[3]]);
        CHECK_SLOW_STATUS();
        regs[ip[1]] = ETAG_BOOL | r;
        NEXT_AT(ip + OP_LEN_INSTANCE_OF);
    }
    OP_LABEL(OP_IN, in_op) {
        uint64_t kv = regs[ip[2]], ov = regs[ip[3]];
        uint64_t in_r;
        if (__builtin_expect(ibex_try_in_obj_str_fast(vm, cage, kv, ov, &in_r), 1)) {
            regs[ip[1]] = in_r;
            NEXT_AT(ip + OP_LEN_IN);
        }
        if (__builtin_expect(inline_in_dense_array(vm, cage, kv, ov), 0)) {
            regs[ip[1]] = ETAG_TRUE;
            NEXT_AT(ip + OP_LEN_IN);
        }
        /* @ref LLP 0007.016#25-2-way-dict-aware--proto-aware-by_val_getby_val_put--reflectget-c-fast-path-dispatch_fast_inlineh-dispatch_objincc-dispatch_nativec-dispatch_collc-dispatch_fast_extrac-emit_icrs-pic_cachers-slowrs-proxyrs-shapers-descriptorrs-objectrs — own data slot proves presence for string-key in */
        if ((kv & PTAG_MASK) == PTAG_STRING && (ov & PTAG_MASK) == PTAG_OBJECT) {
            const uint8_t *obj = cage + (uint32_t)ov;
            uint64_t hdr; memcpy(&hdr, obj, 8);
            if ((uint8_t)hdr == CELL_OBJECT) {
                const ByValEntry *entry = inline_by_val_lookup_2way(
                    vm, cage, vm->by_val_get, (uint32_t)(hdr >> 32), (uint32_t)kv);
                if (entry != NULL && (entry->slot_kind >> 24) == PIC_OWN_INLINE) {
                    regs[ip[1]] = ETAG_TRUE;
                    NEXT_AT(ip + OP_LEN_IN);
                }
            }
        }
        PREP_SLOW();
        uint32_t r = ibex_slow_in(vm, kv, ov);
        CHECK_SLOW_STATUS();
        regs[ip[1]] = ETAG_BOOL | r;
        NEXT_AT(ip + OP_LEN_IN);
    }

#undef BRANCH_SITE
#undef PRODUCER_SITE
