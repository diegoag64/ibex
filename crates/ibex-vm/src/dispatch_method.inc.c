/* Method call handlers. Included from dispatch_shared.inc.c in the interpreter loop. */
/* @ref LLP 0032.002#2.4 — probe only the read-only prefix of a live
 * entry. TRY_CALL_CLOSURE verified the current callee and both stack
 * bounds. Never publish this partial frame. A miss or short budget
 * continues with normal frame setup and the original resolved callee. */
#ifdef IBEX_JIT
#define TRY_READ_PROBE() do { \
    if (_fm->init_kind == READ_PROBE && budget > 1u && !_fm->aot_fn && \
        vm->jit_fns && vm->jit_depth < IBEX_AOT_MAX_DEPTH) { \
        IbexAotFn probe = vm->jit_fns[_fn_id]; \
        if (probe) { \
            _nxt->regs = NULL; \
            _nxt->this_val = ov; \
            if (probe(vm, _nxt, regs + dst) == 0) { \
                --budget; \
                NEXT_AT(ret_ip); \
            } \
        } \
    } \
} while (0)
#else
#define TRY_READ_PROBE() ((void)0)
#endif

#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
/* @ref LLP 0007.019#2.2 — after the ordinary closure and stack checks. */
#define TRY_FIELD_READ(argc_, arg_) do { \
    if ((uint32_t)(_fm->init_kind - FIELD_ARRAY_READ) <= FIELD_PUSH - FIELD_ARRAY_READ || \
        ((argc_) == 1 && _fm->init_kind == LIMIT_GUARD)) { \
        uint32_t ticks = ibex_try_field_read(vm, cage, _fm, _fn_id, ov, argc_, arg_, budget, \
                                         _nxt, new_regs, regs + dst); \
        if (ticks) { budget -= ticks; NEXT_AT(ret_ip); } \
    } \
} while (0)
#elif defined(IBEX_ARM64_INTERP_FAST_PATHS) && !defined(IBEX_JIT)
/* @ref LLP 0001#8 — leave the last tick for normal entry and refill. */
#define TRY_FIELD_READ(argc_, arg_) do { \
    if ((uint32_t)(_fm->init_kind - READ_FIELD) <= FIELD_MASK - READ_FIELD && budget > 1u && \
        field_method(vm, cage, _fm, callee_v, ov, (argc_), (arg_), regs + dst)) { \
        --budget; \
        NEXT_AT(ret_ip); \
    } \
} while (0)
#else
#define TRY_FIELD_READ(argc_, arg_) ((void)0)
#endif

L_call_prop0_body: {
    uint8_t dst = ip[1];
    uint64_t ov = regs[ip[2]];
    Arm64Method method = arm64_method(vm, cage, ov, ics + sh_u8);
    uint64_t callee_v = method.callee;
    if (!callee_v) {
        uint64_t looked_up = ETAG_UNDEFINED;
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
        /* @ref LLP 0032.004#2.2 — allocate the ordinary iterator on a live method hit. */
        if (cached_map_method(vm, cage, ics[sh_u8].entries, ov) == BID_MAP_KEYS) {
            const uint8_t *next = ibex_open_map_keys(vm, cage, ics, regs, ip, ov);
            if (next) NEXT_AT(next);
        }
#endif
        if (__builtin_expect(!inline_pic_get_obj(vm, cage, ov, &ics[sh_u8], &looked_up), 0)) {
            int is8 = (*ip == OP_CALL_PROP0_8);
            uint16_t atom = is8 ? (uint16_t)ip[3] : rd_u16(ip + 3);
            uint8_t ic = is8 ? ip[4] : ip[5];
            if (!(ics[ic].entries[3].shape_id != 0u && ibex_try_call_prop_mega_get(vm, cage, ov, atom, &looked_up))) {
                PREP_SLOW();
                uint64_t ov_tmp = ov;
                looked_up = ibex_slow_get_prop_for_call(vm, &ov_tmp, atom, &ics[ic]);
                ov = ov_tmp;
                CHECK_SLOW_STATUS();
            }
        }
        callee_v = looked_up;
    }
    uint8_t step_len = OP_LENGTHS[*ip];
    const uint8_t *ret_ip = ip + step_len;
    TRY_CALL_CLOSURE(callee_v, ov, ret_ip, dst, step_len, 0u, 0, {
        TRY_PROJECTION(0u, ETAG_UNDEFINED, ETAG_UNDEFINED, ret_ip);
        TRY_FIELD_READ(0u, ETAG_UNDEFINED);
        TRY_READ_PROBE();
    });
    if (__builtin_expect((callee_v & PTAG_MASK) == PTAG_OBJECT && (ov & PTAG_MASK) == PTAG_OBJECT, 1)) {
        uint64_t nch; memcpy(&nch, cage + (uint32_t)callee_v, 8);
        if (__builtin_expect(((uint32_t)nch & 0xffu) == CELL_NATIVE_FN && (uint32_t)(nch >> 32) == BID_ARRAY_POP, 0)) {
            if (pop_array_element(cage, (uint32_t)ov, regs + dst)) NEXT_AT(ret_ip);
#if defined(__aarch64__) && !defined(IBEX_JIT)
        } else if ((uint8_t)nch == CELL_NATIVE_FN && (uint32_t)(nch >> 32) == BID_MAP_KEYS &&
                   !rd_u32(cage + (uint32_t)callee_v + OFF_NF_BOUND_CAP)) {
            /* @ref LLP 0032.004#2.2 — enter only after resolving keys on this receiver. */
            const uint8_t *next = ibex_open_map_keys(vm, cage, ics, regs, ip, ov);
            if (next) NEXT_AT(next);
#elif defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
        } else if ((uint8_t)nch == CELL_NATIVE_FN && (uint32_t)(nch >> 32) == BID_MAP_KEYS) {
            /* @ref LLP 0032.004#2.2 — keep the concrete native iterator. */
            if (ibex_try_coll_iter_create_fast(vm, cage, BID_MAP_KEYS, ov, regs + dst)) NEXT_AT(ret_ip);
#endif
        }
    }
    slow_callee = callee_v; slow_this = ov;
    slow_args = NULL; slow_argc = 0u;
    slow_dst = dst; slow_ret_ip = ret_ip;
    goto L_call_native_slow;
}

#undef TRY_READ_PROBE
#undef TRY_PROJECTION

L_call_prop1_body: {
    uint8_t dst = ip[1], a0_r = ip[3];
    uint64_t ov = regs[ip[2]];
    Arm64Method method = arm64_method(vm, cage, ov, ics + sh_u8);
    uint64_t callee_v = method.callee;
    if (!callee_v) {
        uint64_t looked_up = ETAG_UNDEFINED;
#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
        uint64_t map_result;
        if (try_cached_map_lookup(vm, cage, ics[sh_u8].entries, ov, regs[a0_r], &map_result)) {
            regs[dst] = map_result;
            NEXT_AT(ip + OP_LENGTHS[*ip]);
        }
#endif
#ifdef IBEX_FAST_NUMERIC_STEPS
        /* @ref LLP 0007.019#2.5 — probe the live unbound native and primitive cache without effects. */
        if (ov < FIRST_TAG_BITS &&
            inline_pic_get_proto_synth(vm, cage, SYNTH_SHAPE_NUMBER, ics + sh_u8, &looked_up) &&
            plain_native(cage, looked_up, BID_NUMBER_TO_FIXED) &&
            try_to_fixed_two(vm, cage, ov, regs[a0_r], regs + dst))
            NEXT_AT(ip + OP_LENGTHS[*ip]);
        /* @ref LLP 0007.009#2 — resolve both single-argument string searches. */
        if ((ov & PTAG_MASK) == PTAG_STRING &&
            inline_pic_get_proto_synth(vm, cage, SYNTH_SHAPE_STRING, ics + sh_u8, &looked_up)) {
            uint32_t bid = interp_native_id(cage, looked_up);
            if ((bid == BID_STRING_INCLUDES || bid == BID_STRING_INDEX_OF) &&
                !rd_u32(cage + (uint32_t)looked_up + OFF_NF_BOUND_CAP) &&
                ibex_try_str_indexof_1(cage, bid, ov, regs[a0_r], regs + dst))
                NEXT_AT(ip + OP_LENGTHS[*ip]);
        }
#endif
        if (__builtin_expect(!inline_pic_get_obj(vm, cage, ov, &ics[sh_u8], &looked_up), 0)) {
            int is8 = (*ip == OP_CALL_PROP1_8);
            uint16_t atom = is8 ? (uint16_t)ip[4] : rd_u16(ip + 4);
            uint8_t ic = is8 ? ip[5] : ip[6];
            if (!(ics[ic].entries[3].shape_id != 0u && ibex_try_call_prop_mega_get(vm, cage, ov, atom, &looked_up))) {
                PREP_SLOW();
                uint64_t ov_tmp = ov;
                looked_up = ibex_slow_get_prop_for_call(vm, &ov_tmp, atom, &ics[ic]);
                ov = ov_tmp;
                CHECK_SLOW_STATUS();
            }
        }
        callee_v = looked_up;
    }
    /* @ref LLP 0001#3.4 — read the live argument after a getter could have collected. */
    uint64_t a0 = regs[a0_r];
    uint8_t step_len = OP_LENGTHS[*ip];
    const uint8_t *ret_ip = ip + step_len;
    if ((uint8_t)method.header == CELL_NATIVE_FN) goto L_native_prop1;
    TRY_CALL_CLOSURE(callee_v, ov, ret_ip, dst, step_len, 1u, 0, {
        TRY_FIELD_READ(1u, a0);
        new_regs[0] = a0;
    });
    if (__builtin_expect((callee_v & PTAG_MASK) == PTAG_OBJECT, 1)) {
        uint64_t nch; memcpy(&nch, cage + (uint32_t)callee_v, 8);
        if (__builtin_expect(((uint32_t)nch & 0xffu) == CELL_NATIVE_FN, 1)) {
            method.header = nch;
L_native_prop1: ;
            uint32_t nbid = (uint32_t)(method.header >> 32);
            if (inline_unary_math(nbid, a0, regs + dst)) NEXT_AT(ret_ip);
            if ((nbid == BID_STRING_CHAR_CODE_AT || nbid == BID_STRING_CHAR_AT) &&
                inline_string_unit(vm, cage, ov, nbid, a0, regs + dst))
                NEXT_AT(ret_ip);
            if (nbid == BID_ARRAY_PUSH) {
                if (inline_array_push_one(vm, cage, ov, a0, regs + dst)) NEXT_AT(ret_ip);
            } else if (nbid == BID_STRING_INCLUDES || nbid == BID_STRING_INDEX_OF) {
                uint64_t result;
                /* @ref LLP 0007.009#2 — the property resolved to the native one-argument search. */
                if (ibex_try_str_indexof_1(cage, nbid, ov, a0, &result)) {
                    regs[dst] = result;
                    NEXT_AT(ret_ip);
                }
            } else if (nbid == BID_NUMBER_TO_FIXED) {
#if defined(IBEX_JIT) || defined(__aarch64__)
                /* @ref LLP 0007.019#2.5 — exact bits, the native method and numeric
                 * precision. Preserve fallback if the ordinary allocation could collect. */
                if (a0 == f64_to_u64(2.0) && !vm->gc_stress &&
                    (ov == vm->decimals.numbers[0] || ov == vm->decimals.numbers[1])) {
                    uint32_t off = vm->decimals.strings[ov != vm->decimals.numbers[0]];
                    if (off && (uint64_t)vm->nursery_ptr + 32u <= vm->nursery_end) {
                        regs[dst] = PTAG_STRING | off;
                        NEXT_AT(ret_ip);
                    }
                }
#endif
                uint64_t result;
                /* @ref LLP 0007.019#2.5 — reuse the guarded numeric formatter. */
#ifdef IBEX_FAST_NUMERIC_STEPS
                if (try_to_fixed_two(vm, cage, ov, a0, &result)) {
                    regs[dst] = result;
                    NEXT_AT(ret_ip);
                }
#endif
                uint64_t fixed_arg = a0;
                if (ibex_try_call_w16_fast(vm, cage, nbid, ov, &fixed_arg, 1u, &result)) {
                    regs[dst] = result;
                    NEXT_AT(ret_ip);
                }
            } else if (nbid == BID_MAP_GET || nbid == BID_MAP_HAS || nbid == BID_SET_HAS) {
                /* @ref LLP 0032.004#2.2 — the live property already resolved to this native function */
                uint64_t res;
                slow_abuf[0] = a0;
                /* @ref LLP 0032.003#2.3 — recheck the last iterated slot against this map. */
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
                int hit = ibex_jit_coll_lookup(vm, cage, ov, slow_abuf, (nbid << 16) | 1u, &res);
#else
                int hit = ibex_try_coll_lookup_fast(vm, cage, ov, slow_abuf, (nbid << 16) | 1u, &res);
#endif
                if (hit) {
                    regs[dst] = res;
                    NEXT_AT(ret_ip);
                }
#ifdef IBEX_FAST_NUMERIC_STEPS
            } else if (nbid == BID_OBJECT_KEYS && fp->fn_id < vm->num_funcs &&
                       !rd_u32(cage + (uint32_t)callee_v + OFF_NF_BOUND_CAP)) {
                const FuncExecMeta *fm = vm->funcs + fp->fn_id;
                if (fm->init_kind == COPY_KEYS) {
                    const uint8_t *end = copy_keys(vm, cage, ics, regs, ip, fm, a0, &budget);
                    if (end) NEXT_AT(end);
                } else if (fm->init_kind == RECORD_EQUAL) {
                    const uint8_t *end = equal_records(vm, cage, ics, regs, ip, fm, a0, &budget);
                    if (end) NEXT_AT(end);
                }
#endif
            } else if (nbid == BID_ARRAY_IS_ARRAY) {
                uint64_t ar_res;
                if (inline_try_array_is_array(vm, cage, a0, &ar_res)) { regs[dst] = ar_res; NEXT_AT(ret_ip); }
            } else if (nbid == BID_FUNCTION_CALL && (ov & PTAG_MASK) == PTAG_OBJECT) {
                /* 0-arg `fn.call(recv)` inline closure push (Prettier's 146k `e.call(n)`!). */
                TRY_CALL_CLOSURE(ov, a0, ret_ip, dst, step_len, 0u, 0, {});
            } else if (nbid == BID_STRING_FROM_CHAR_CODE && a0 < FIRST_TAG_BITS) {
                uint16_t u = (uint16_t)(uint32_t)js_to_i32(u64_to_f64(a0));
                if (__builtin_expect(u < 128u && vm->ascii_chars[u] != 0u, 1)) {
                    regs[dst] = PTAG_STRING | (uint64_t)vm->ascii_chars[u];
                    NEXT_AT(ret_ip);
                }
            }
        }
    }
    slow_callee = callee_v; slow_this = ov;
    slow_abuf[0] = a0;
    slow_args = slow_abuf; slow_argc = 1u;
    slow_dst = dst; slow_ret_ip = ret_ip;
    goto L_call_native_slow;
}

#undef TRY_FIELD_READ

L_call_prop2_body: {
    uint8_t dst = ip[1], a0_r = ip[3], a1_r = ip[4];
    uint64_t ov = regs[ip[2]], a0 = regs[a0_r], a1 = regs[a1_r];
    Arm64Method method = arm64_method(vm, cage, ov, ics + sh_u8);
    uint64_t callee_v = method.callee;
    if (!callee_v) {
        uint64_t looked_up = ETAG_UNDEFINED;
        if (__builtin_expect(!inline_pic_get_obj(vm, cage, ov, &ics[sh_u8], &looked_up), 0)) {
            int is8 = (*ip == OP_CALL_PROP2_8);
            uint16_t atom = is8 ? (uint16_t)ip[5] : rd_u16(ip + 5);
            uint8_t ic = is8 ? ip[6] : ip[7];
            if (!(ics[ic].entries[3].shape_id != 0u && ibex_try_call_prop_mega_get(vm, cage, ov, atom, &looked_up))) {
                PREP_SLOW();
                uint64_t ov_tmp = ov;
                looked_up = ibex_slow_get_prop_for_call(vm, &ov_tmp, atom, &ics[ic]);
                ov = ov_tmp;
                CHECK_SLOW_STATUS();
                a0 = regs[a0_r]; a1 = regs[a1_r];
            }
        }
        callee_v = looked_up;
    }
    uint8_t step_len = OP_LENGTHS[*ip];
    const uint8_t *ret_ip = ip + step_len;
    if ((uint8_t)method.header == CELL_NATIVE_FN) goto L_native_prop2;
    TRY_CALL_CLOSURE(callee_v, ov, ret_ip, dst, step_len, 2u, 0, {
        new_regs[0] = a0; new_regs[1] = a1;
        TRY_RECORD_FACTORY(ret_ip);
    });
#undef TRY_RECORD_FACTORY
    if (__builtin_expect((callee_v & PTAG_MASK) == PTAG_OBJECT, 1)) {
        uint64_t nch; memcpy(&nch, cage + (uint32_t)callee_v, 8);
        if (__builtin_expect(((uint32_t)nch & 0xffu) == CELL_NATIVE_FN, 1)) {
            method.header = nch;
L_native_prop2: ;
            uint32_t nbid = (uint32_t)(method.header >> 32);
            if (__builtin_expect(nbid == BID_FUNCTION_APPLY && (ov & PTAG_MASK) == PTAG_OBJECT && (a1 & PTAG_MASK) == PTAG_OBJECT, 0)) {
                /* 1-elem PackedValues `fn.apply(recv, restArr)` inline closure push (Prettier's 146k `Ku.apply(n, o)`!). */
                const uint8_t *arr = cage + (uint32_t)a1;
                uint64_t ahdr; memcpy(&ahdr, arr, 8);
                if (__builtin_expect(ahdr == ((uint64_t)(CELL_ARRAY | (1u << 16)) | (1ull << 32)), 1)) {
                    uint32_t aproto, st_off, aprops;
                    memcpy(&aproto, arr + 8, 4); memcpy(&st_off, arr + 12, 4); memcpy(&aprops, arr + 16, 4);
                    if (__builtin_expect(aprops == 0u && aproto == vm->array_proto && st_off != 0u, 1)) {
                        const uint8_t *st = cage + st_off;
                        uint32_t slen, sv0; memcpy(&slen, st + 8, 4); memcpy(&sv0, st + 16, 4);
                        if (__builtin_expect(slen >= 1u && sv0 != SV_EMPTY, 1)) {
                            uint64_t arg0 = unpack_sv(cage, sv0);
                            TRY_CALL_CLOSURE(ov, a0, ret_ip, dst, step_len, 1u, 0, {
                                new_regs[0] = arg0;
                            });
                        }
                    }
                }
            } else if (__builtin_expect(nbid == BID_FUNCTION_CALL && (ov & PTAG_MASK) == PTAG_OBJECT, 0)) {
#ifdef IBEX_FAST_NUMERIC_STEPS
                /* @ref LLP 0007.016#2.5 — both call and the saved target
                 * must be native. An unknown property still forwards. */
                if (interp_native_id(cage, ov) == BID_OBJECT_PROTO_HAS_OWN &&
                    ibex_try_has_own_fast(vm, cage, a0, &(uint64_t){a1}, (BID_OBJECT_PROTO_HAS_OWN << 16) | 1u, regs + dst))
                    NEXT_AT(ret_ip);
#endif
                /* 1-arg `fn.call(recv, a1)` inline closure push. */
                TRY_CALL_CLOSURE(ov, a0, ret_ip, dst, step_len, 1u, 0, {
                    new_regs[0] = a1;
                });
#ifdef IBEX_DIRECT_METHOD_CALLS
            } else if (nbid == BID_ARRAY_SLICE) {
                /* @ref LLP 0007.016#2.4 — retain the live receiver and both bounds
                 * for ordinary dispatch if the dense slice helper declines. */
                slow_abuf[0] = a0; slow_abuf[1] = a1;
                uint64_t result;
                if (ibex_try_array_slice_fast(vm, cage, ov, slow_abuf, 2u, &result)) {
                    regs[dst] = result;
                    NEXT_AT(ret_ip);
                }
                slow_callee = callee_v; slow_this = ov;
                slow_args = slow_abuf; slow_argc = 2u;
                slow_dst = dst; slow_ret_ip = ret_ip;
                goto L_dispatch_native_miss;
#endif
            } else if (__builtin_expect(nbid == BID_MATH_IMUL && (a0 < FIRST_TAG_BITS) & (a1 < FIRST_TAG_BITS), 0)) {
                int32_t ia = js_to_i32(u64_to_f64(a0)), ib = js_to_i32(u64_to_f64(a1));
                double d = (double)(int32_t)((uint32_t)ia * (uint32_t)ib);
                uint64_t u; memcpy(&u, &d, 8);
                regs[dst] = u;
                NEXT_AT(ret_ip);
            }
        }
    }
    slow_callee = callee_v; slow_this = ov;
    slow_abuf[0] = a0; slow_abuf[1] = a1; slow_args = slow_abuf; slow_argc = 2u;
    slow_dst = dst; slow_ret_ip = ret_ip;
    goto L_call_native_slow;
}
