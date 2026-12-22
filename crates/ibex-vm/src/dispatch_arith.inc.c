/*
 * Dispatch handler slice: moves, loads, globals, arithmetic, bitwise, comparisons, jumps.
 * Included inside `ibex_dispatch_enter` in `dispatch.c` (single computed-goto TU).
 *
 * @ref LLP 0005.002#step-0--pure-include-split-of-dispatchc-independent-zero-behavioral-change — arithmetic/control slice
 */

#include "dispatch_conditions.inc.c"

/* @ref LLP 0001#3.4 — publish the boolean even if the next branch
     * consumes it. Leave every taken backedge to its own budget check. */
#ifdef IBEX_FAST_NUMERIC_STEPS
_Static_assert(OP_JFALSE8 == OP_JTRUE8 + 1u && OP_LEN_JFALSE8 == OP_LEN_JTRUE8,
               "adjacent, equal-width boolean branches");
#define FINISH_COMPARE(width_, result_) do { \
        uint8_t dst = ip[1]; \
        uint32_t yes = (result_); \
        regs[dst] = ETAG_BOOL | yes; \
        const uint8_t *next = ip + (width_); \
        if (__builtin_expect((unsigned)(*next - OP_JTRUE8) <= 1u, 1) && next[1] == dst) { \
            if (yes == (*next == OP_JFALSE8)) NEXT_AT(next + OP_LEN_JFALSE8); \
            if ((int8_t)next[2] > 0) NEXT_AT(next + next[2]); \
        } \
        NEXT_AT(next); \
    } while (0)
#else
#define FINISH_COMPARE(width_, result_) do { \
        regs[ip[1]] = ETAG_BOOL | (result_); \
        NEXT_AT(ip + (width_)); \
    } while (0)
#endif

    OP_LABEL(OP_MOV, mov) PRODUCER_SITE(MOV) {
#if (defined(IBEX_JIT) && defined(__linux__) && defined(__x86_64__)) || \
    defined(IBEX_ARM64_INTERP_FAST_PATHS)
        /* @ref LLP 0001#3.4 — the inner bound lets Clang unroll four moves.
         * Each move can read the register just written by its predecessor. */
        do {
            for (unsigned count = 0; count < 4; ++count) {
                regs[ip[1]] = regs[ip[2]];
                ip += OP_LEN_MOV;
                if (*ip != OP_MOV) break;
            }
        } while (*ip == OP_MOV);
        NEXT_AT(ip);
#else
        regs[ip[1]] = regs[ip[2]];
        NEXT_AT(ip + OP_LEN_MOV);
#endif
    }
    OP_LABEL(OP_LOAD_UNDEF, load_undef) PRODUCER_SITE(LOAD_UNDEF) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_load(OP_LOAD_UNDEF, vm, fp, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        regs[ip[1]] = ETAG_UNDEFINED; NEXT_AT(ip + OP_LEN_LOAD_UNDEF); }
    OP_LABEL(OP_LOAD_NULL, load_null) PRODUCER_SITE(LOAD_NULL) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_load(OP_LOAD_NULL, vm, fp, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        regs[ip[1]] = ETAG_NULL; NEXT_AT(ip + OP_LEN_LOAD_NULL); }
    OP_LABEL(OP_LOAD_TRUE, load_true) PRODUCER_SITE(LOAD_TRUE) {
        /* @ref LLP 0032.003#2.3 — committing the flag must still give the
         * iterator scan a chance before dispatching the next opcode. */
#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
        if ((ip[OP_LEN_LOAD_TRUE] == OP_ITER_NEXT || ip[OP_LEN_LOAD_TRUE] == OP_ITER_NEXT8) &&
            (filter_plan.head == ip || prepare_filter(&filter_plan, ip))
#ifdef IBEX_JIT
            && filter_plan.lookup.exit
#endif
        ) {
            regs[ip[1]] = ETAG_TRUE;
            vm->fuel_budget_left = budget;
            int hit = ibex_filter_keys(vm, regs, filter_plan.inputs, filter_plan.outputs,
                                       ics, &filter_plan.lookup);
            budget = vm->fuel_budget_left;
            if (hit == 2) NEXT_AT(filter_plan.lookup.exit);
            if (hit) NEXT_AT(filter_plan.accept);
            NEXT_AT(ip + OP_LEN_LOAD_TRUE);
        }
#endif
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
        /* @ref LLP 0032.003#2.3 — the first iterator step owes no backedge tick. */
        if (__builtin_expect(vm->jit_loops != NULL, 0) && fp->fn_id < vm->num_funcs &&
            fp->mod_id == vm->cur_module_id && vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
            sh_u32 = fp->fn_id + vm->num_funcs;
            const struct JitLoop *region = &vm->jit_loops[sh_u32];
            if (region->entry && ip == vm->funcs[fp->fn_id].code + region->header)
                goto L_try_jit_region;
        }
L_load_true_plain:
#endif
        regs[ip[1]] = ETAG_TRUE;
        NEXT_AT(ip + OP_LEN_LOAD_TRUE);
    }
    OP_LABEL(OP_LOAD_FALSE, load_false) PRODUCER_SITE(LOAD_FALSE) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_load(OP_LOAD_FALSE, vm, fp, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        regs[ip[1]] = ETAG_FALSE; NEXT_AT(ip + OP_LEN_LOAD_FALSE); }
    OP_LABEL(OP_LOAD_ZERO, load_zero) PRODUCER_SITE(LOAD_ZERO) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_load(OP_LOAD_ZERO, vm, fp, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        regs[ip[1]] = 0; NEXT_AT(ip + OP_LEN_LOAD_ZERO); }
    OP_LABEL(OP_LOAD_ONE, load_one) PRODUCER_SITE(LOAD_ONE) {
        regs[ip[1]] = UINT64_C(0x3ff0000000000000);
#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
        ip += OP_LEN_LOAD_ONE;
        goto L_add_after_one;
#else
        NEXT_AT(ip + OP_LEN_LOAD_ONE);
#endif
    }
    OP_LABEL(OP_LOAD_I8, load_i8) PRODUCER_SITE(LOAD_I8) {
#ifdef IBEX_FAST_NUMERIC_STEPS
        if (__builtin_expect(ip[OP_LEN_LOAD_I8] == OP_MUL, 0)) {
            const uint8_t *next = scaled_reads(vm, cage, regs, ip);
            NEXT_AT(next);
        }
#endif
        double d = (double)(int8_t)ip[2];
        uint64_t u; memcpy(&u, &d, 8);
        regs[ip[1]] = u;
        NEXT_AT(ip + OP_LEN_LOAD_I8);
    }
    OP_LABEL(OP_LOAD_I16, load_i16) PRODUCER_SITE(LOAD_I16) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_load(OP_LOAD_I16, vm, fp, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        double d = (double)rd_i16(ip + 2);
        uint64_t u; memcpy(&u, &d, 8);
        regs[ip[1]] = u;
        NEXT_AT(ip + OP_LEN_LOAD_I16);
    }
    OP_LABEL(OP_LOAD_I32, load_i32) {
        double d = (double)rd_i32(ip + 2);
        uint64_t u; memcpy(&u, &d, 8);
        regs[ip[1]] = u;
        NEXT_AT(ip + OP_LEN_LOAD_I32);
    }
    OP_LABEL(OP_LOAD_CONST_F64, load_const_f64) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_load(OP_LOAD_CONST_F64, vm, fp, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        regs[ip[1]] = f64_to_u64(vm->consts[rd_u16(ip + 2)]);
        NEXT_AT(ip + OP_LEN_LOAD_CONST_F64);
    }
    OP_LABEL(OP_LOAD_STR, load_str) { sh_u32 = rd_u32(ip + 2); sh_next = ip + OP_LEN_LOAD_STR; goto L_load_str_body; }
    OP_LABEL(OP_LOAD_STR8, load_str8) {
        sh_u32 = (uint32_t)ip[2];
        sh_next = ip + OP_LEN_LOAD_STR8;
#ifdef IBEX_FAST_NUMERIC_STEPS
        if (*sh_next == OP_JSTRICT_EQ8 && sh_next[OP_LENGTHS[OP_JSTRICT_EQ8]] == OP_LOAD_STR8 &&
                sh_next[OP_LENGTHS[OP_JSTRICT_EQ8] + OP_LEN_LOAD_STR8] == OP_JSTRICT_EQ8) {
            const uint8_t *p = follow_literal_run(vm, cage, regs, ip, &cache.cases);
            if (p != ip) { NEXT_AT(p); }
        }
#endif
        goto L_load_str_body;
    }
    OP_LABEL(OP_LOAD_STR16, load_str16) {
        sh_u32 = (uint32_t)rd_u16(ip + 2); sh_next = ip + OP_LEN_LOAD_STR16; goto L_load_str_body; }
    OP_LABEL(OP_LOAD_GLOBAL, load_global) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_load(OP_LOAD_GLOBAL, vm, fp, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        regs[ip[1]] = PTAG_OBJECT | (uint64_t)vm->global_obj;
        NEXT_AT(ip + OP_LEN_LOAD_GLOBAL);
    }
    OP_LABEL(OP_LOAD_THIS, load_this) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_load(OP_LOAD_THIS, vm, fp, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        regs[ip[1]] = fp->this_val;
#ifdef IBEX_APPEND_WRAPPER_KIND
        /* @ref LLP 0032.002#2.4 — no intervening code before the first
         * lookup. A miss can still use the ordinary field reads. */
        const FuncExecMeta *caller = vm->funcs + fp->fn_id;
        if (__builtin_expect(caller->init_kind == RETURN_APPEND, 0) && ip == caller->code && budget > 1u) {
            const FuncExecMeta *parent = append_parent(vm, cage, fp, caller);
            if (parent) {
                ++fp;
                regs = fp->regs;
                ics = parent->ics;
                --budget;
                NEXT_AT(parent->code);
            }
        }
        if (caller->init_kind == APPEND_CALLS && ip == caller->code && budget > 2u) {
            uint32_t hits = append_calls(vm, fp, caller, budget);
            if (hits) {
                budget -= hits * 2u;
                NEXT_AT(append_resume(ip, caller->init_data, hits));
            }
        }
#endif
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__) && !defined(IBEX_PORTABLE_SWITCH)
        /* @ref LLP 0001#3.4 — publish this before a following field read.
         * Keep ip at the read for getters, misses and exceptions. */
        if (ip[OP_LEN_LOAD_THIS] == OP_GET_BY_ID8) {
            ip += OP_LEN_LOAD_THIS;
            goto L_get_by_id8;
        }
#endif
        NEXT_AT(ip + OP_LEN_LOAD_THIS);
    }

    OP_LABEL(OP_GET_GLOBAL_BY_ID, get_global_by_id) { FIELD_HEADER(OP_LEN_GET_GLOBAL_BY_ID); goto L_get_global_by_id_body; }
    OP_LABEL(OP_GET_GLOBAL_BY_ID8, get_global_by_id8) { FIELD_HEADER(OP_LEN_GET_GLOBAL_BY_ID8); goto L_get_global_by_id_body; }
    OP_LABEL(OP_PUT_GLOBAL_BY_ID, put_global_by_id) { FIELD_HEADER(OP_LEN_PUT_GLOBAL_BY_ID); goto L_put_global_by_id_body; }
    OP_LABEL(OP_PUT_GLOBAL_BY_ID8, put_global_by_id8) { FIELD_HEADER(OP_LEN_PUT_GLOBAL_BY_ID8); goto L_put_global_by_id_body; }

    OP_LABEL(OP_ADD, add) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_ADD, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        uint64_t a = regs[ip[2]], b = regs[ip[3]];
#ifdef IBEX_FAST_NUMERIC_STEPS
        const uint8_t *next = try_store_sum(regs, ip[1], a, b, ip + OP_LEN_ADD);
        if (next) NEXT_AT(next);
#endif
        if (__builtin_expect((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS), !IBEX_ORDERED_ARITH)) {
            regs[ip[1]] = f64_to_u64(u64_to_f64(a) + u64_to_f64(b));
            NEXT_AT(ip + OP_LEN_ADD);
        }
        uint64_t cat;
#ifdef IBEX_DIRECT_METHOD_CALLS
        const uint8_t *load = ip + OP_LEN_ADD;
#ifdef IBEX_FAST_NUMERIC_STEPS
        if (*load == OP_CALL2 && budget > 1u &&
            unused_argument(vm, cage, ip, fp, regs, a, b)) {
            --budget;
            NEXT_AT(load + OP_LENGTHS[OP_CALL2]);
        }
#endif
        /* @ref LLP 0024.002#2.1 — the second sum must overwrite the
         * first one. Keep the literal register for any subsequent use. */
        const uint8_t *plus = after_load_str8(load);
        if (plus && *plus == OP_ADD) {
            uint32_t literal = vm->mod_strings[load[2]];
            if (literal && load[1] != ip[1] && plus[1] == ip[1] && plus[2] == ip[1] &&
                plus[3] == load[1] && ibex_add_literal_tail(vm, cage, a, b, literal, &cat)) {
                regs[load[1]] = PTAG_STRING | literal;
                regs[plus[1]] = cat;
                NEXT_AT(plus + OP_LEN_ADD);
            }
        }
#endif
        if (inline_short_ascii_concat(vm, cage, a, b, &cat)
            || ibex_try_add_str_i32_fast(vm, cage, a, b, &cat)
            || ibex_try_add_str_prim_fast(vm, cage, a, b, &cat)) {
            regs[ip[1]] = cat;
            NEXT_AT(ip + OP_LEN_ADD);
        }
        double da, db;
        if (inline_prim_to_f64(a, &da) && inline_prim_to_f64(b, &db)) {
            regs[ip[1]] = f64_to_u64(da + db);
            NEXT_AT(ip + OP_LEN_ADD);
        }
        PREP_SLOW();
        uint64_t r = ibex_slow_add(vm, a, b);
        CHECK_SLOW_STATUS();
        regs[ip[1]] = r;
        NEXT_AT(ip + OP_LEN_ADD);
    }
#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
L_add_after_one:
#ifdef IBEX_JIT
    /* @ref LLP 0032.003#2.3 — only the installed forward jump can
     * enter the comparison. A miss resumes at that original jump. */
    if (*ip == OP_JMP8 && vm->jit_loops && fp->fn_id < vm->num_funcs &&
        vm->jit_loops[fp->fn_id].entry) {
        sh_u32 = fp->fn_id;
        goto L_try_jit_region;
    }
#else
    if (starts_prefix_loop(ip) &&
        (prefix_plan.head == ip || prepare_prefix(&prefix_plan, ip))) {
        vm->fuel_budget_left = budget;
        if (ibex_compare_prefix(vm, regs, prefix_plan.args)) {
            budget = vm->fuel_budget_left;
            NEXT_AT(prefix_plan.exit);
        }
    }
#endif
    /* @ref LLP 0001#3.4 — read the live operands after committing one.
     * Stop before any coercion or other observable operation. */
    for (unsigned count = 0; count < 2 && *ip == OP_ADD; ++count) {
        uint64_t a = regs[ip[2]], b = regs[ip[3]];
        if (a >= FIRST_TAG_BITS || b >= FIRST_TAG_BITS) break;
        regs[ip[1]] = f64_to_u64(u64_to_f64(a) + u64_to_f64(b));
        ip += OP_LEN_ADD;
    }
    NEXT_AT(ip);
#endif

    OP_LABEL(OP_ADD_N, add_n) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_ADD_N, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
#ifdef IBEX_FAST_NUMERIC_STEPS
        const uint8_t *next = try_store_sum(regs, ip[1], regs[ip[2]], regs[ip[3]], ip + OP_LEN_ADD_N);
        if (next) NEXT_AT(next);
#endif
        NUM_BINOP(0u, da + db);
    }
#ifdef IBEX_PORTABLE_SWITCH
    case OP_SUB_N:
#endif
    OP_LABEL(OP_SUB, sub) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_SUB, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        NUM_BINOP(1u, da - db);
    }
#ifdef IBEX_PORTABLE_SWITCH
    case OP_MUL_N:
#endif
    OP_LABEL(OP_MUL, mul) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_MUL, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        NUM_BINOP(2u, da * db);
    }
#ifdef IBEX_PORTABLE_SWITCH
    case OP_DIV_N:
#endif
    OP_LABEL(OP_DIV, div) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_DIV, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        NUM_BINOP(3u, da / db);
    }
    OP_LABEL(OP_MOD, mod) {
        NUM_BINOP(4u, ({
            double _mr;
            if (__builtin_expect(da >= -2147483647.0 && da <= 2147483647.0 && db >= -2147483647.0 && db <= 2147483647.0, 1)) {
                int32_t _ia = (int32_t)da, _ib = (int32_t)db;
                if (__builtin_expect((double)_ia == da && (double)_ib == db && _ib != 0, 1)) {
                    int32_t _rem = _ia % _ib;
                    _mr = (_rem == 0 && signbit(da)) ? -0.0 : (double)_rem;
                } else {
                    _mr = fmod(da, db);
                }
            } else {
                _mr = fmod(da, db);
            }
            _mr;
        }));
    }
    OP_LABEL(OP_NEG, neg) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_NEG, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        NUM_UNOP(0u, -da);
    }
    OP_LABEL(OP_BIT_AND, bit_and) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_BIT_AND, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        NUM_BINOP(5u, (double)(js_to_i32(da) & js_to_i32(db)));
    }
    OP_LABEL(OP_BIT_OR, bit_or) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_BIT_OR, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        NUM_BINOP(6u, (double)(js_to_i32(da) | js_to_i32(db)));
    }
    OP_LABEL(OP_BIT_XOR, bit_xor) {
#ifdef IBEX_FAST_NUMERIC_STEPS
        uint64_t a = regs[ip[2]], b = regs[ip[3]];
        if (__builtin_expect((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS), 1)) {
            int32_t bits = js_to_i32(u64_to_f64(a)) ^ js_to_i32(u64_to_f64(b));
            const uint8_t *next = xor_and_mask(regs, ip, bits);
            NEXT_AT(next);
        }
#endif
        NUM_BINOP(7u, (double)(js_to_i32(da) ^ js_to_i32(db)));
    }
    OP_LABEL(OP_BIT_NOT, bit_not) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_BIT_NOT, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        NUM_UNOP(1u, (double)(~js_to_i32(da)));
    }
    OP_LABEL(OP_SHL, shl) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_SHL, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        NUM_BINOP(8u, (double)(int32_t)((uint32_t)js_to_i32(da) << ((uint32_t)js_to_i32(db) & 31u)));
    }
    OP_LABEL(OP_SHR, shr) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_SHR, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        NUM_BINOP(9u, (double)(js_to_i32(da) >> ((uint32_t)js_to_i32(db) & 31u)));
    }
    OP_LABEL(OP_USHR, ushr) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_USHR, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        NUM_BINOP(10u, (double)(((uint32_t)js_to_i32(da)) >> ((uint32_t)js_to_i32(db) & 31u)));
    }
    OP_LABEL(OP_NOT, not_op) {
        regs[ip[1]] = inline_truthy(vm, cage, regs[ip[2]]) ? ETAG_FALSE : ETAG_TRUE;
        NEXT_AT(ip + OP_LEN_NOT);
    }
    OP_LABEL(OP_TYPEOF, typeof_op) {
        regs[ip[1]] = inline_typeof_val(vm, cage, regs[ip[2]]);
        NEXT_AT(ip + OP_LEN_TYPEOF);
    }
    OP_LABEL(OP_ADD_I8_N, add_i8_n) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_ADD_I8_N, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
#ifdef IBEX_LASER_ARITH_DISPATCH
        ArithFastResult _lr = {0};
        (void)laser_arith_imm_fast(0u, regs[ip[2]], (int32_t)(int8_t)ip[3], &_lr);
        if (__builtin_expect(_lr.handled == 1u, 1)) { regs[ip[1]] = _lr.value; NEXT_AT(ip + OP_LEN_ADD_I8_N); }
#endif
        if (IBEX_ORDERED_ARITH && store_ordered(regs + ip[1], u64_to_f64(regs[ip[2]]) + (double)(int8_t)ip[3]))
            NEXT_AT(ip + OP_LEN_ADD_I8_N);
        double da;
        TO_NUM(da, regs[ip[2]]);
        regs[ip[1]] = f64_to_u64(da + (double)(int8_t)ip[3]);
        NEXT_AT(ip + OP_LEN_ADD_I8_N);
    }
    OP_LABEL(OP_INC_DEC, inc_dec) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_INC_DEC, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
        uint8_t dst = ip[1], src_r = ip[2];
        int32_t delta = (int8_t)ip[3];
        uint64_t ov = regs[src_r];
#ifdef IBEX_LASER_ARITH_DISPATCH
        ArithFastResult _lr = {0};
        (void)laser_inc_dec_fast(ov, delta, &_lr);
        if (__builtin_expect(_lr.handled == 1u, 1)) {
            regs[dst] = _lr.value;
            NEXT_AT(ip + OP_LEN_INC_DEC);
        }
#else
        if (IBEX_ORDERED_ARITH) {
            double n = u64_to_f64(ov);
            if (store_ordered(regs + dst, delta == 0 ? n : n + (double)delta))
                NEXT_AT(ip + OP_LEN_INC_DEC);
        }
        if (__builtin_expect(ov < FIRST_TAG_BITS, 1)) {
            regs[dst] = delta == 0 ? ov : f64_to_u64(u64_to_f64(ov) + (double)delta);
            NEXT_AT(ip + OP_LEN_INC_DEC);
        }
#endif
        double da;
        if (inline_prim_to_f64(ov, &da)) {
            regs[dst] = delta == 0 ? f64_to_u64(da) : f64_to_u64(da + (double)delta);
            NEXT_AT(ip + OP_LEN_INC_DEC);
        }
        PREP_SLOW();
        uint64_t r = ibex_slow_inc_dec(vm, ov, delta);
        CHECK_SLOW_STATUS();
        regs[dst] = r;
        NEXT_AT(ip + OP_LEN_INC_DEC);
    }
    OP_LABEL(OP_BIT_AND_I8_N, bit_and_i8_n) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_BIT_AND_I8_N, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
#ifdef IBEX_LASER_ARITH_DISPATCH
        ArithFastResult _lr = {0};
        (void)laser_arith_imm_fast(1u, regs[ip[2]], (int32_t)(int8_t)ip[3], &_lr);
        if (__builtin_expect(_lr.handled == 1u, 1)) { regs[ip[1]] = _lr.value; NEXT_AT(ip + OP_LEN_BIT_AND_I8_N); }
#endif
        double da;
        TO_NUM(da, regs[ip[2]]);
        int32_t ia = js_to_i32(da);
        double res = (double)(ia & (int32_t)(int8_t)ip[3]);
        uint64_t u; memcpy(&u, &res, 8);
        regs[ip[1]] = u;
        NEXT_AT(ip + OP_LEN_BIT_AND_I8_N);
    }
    OP_LABEL(OP_SHL_I8, shl_i8) {
#ifdef IBEX_LASER_ARITH_DISPATCH
        ArithFastResult _lr = {0};
        (void)laser_arith_imm_fast(2u, regs[ip[2]], (int32_t)(uint32_t)ip[3], &_lr);
        if (__builtin_expect(_lr.handled == 1u, 1)) { regs[ip[1]] = _lr.value; NEXT_AT(ip + OP_LEN_SHL_I8); }
#endif
        double da; TO_NUM(da, regs[ip[2]]);
        double index = (double)(int32_t)((uint32_t)js_to_i32(da) << (ip[3] & 31u));
        regs[ip[1]] = f64_to_u64(index);
#ifdef IBEX_FAST_NUMERIC_STEPS
        const uint8_t *next = shifted_read(vm, cage, regs, ip + OP_LEN_SHL_I8, index, ip[1]);
        NEXT_AT(next);
#else
        NEXT_AT(ip + OP_LEN_SHL_I8);
#endif
    }
    OP_LABEL(OP_SHR_I8, shr_i8) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_SHR_I8, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
#ifdef IBEX_LASER_ARITH_DISPATCH
        ArithFastResult _lr = {0};
        (void)laser_arith_imm_fast(3u, regs[ip[2]], (int32_t)(uint32_t)ip[3], &_lr);
        if (__builtin_expect(_lr.handled == 1u, 1)) { regs[ip[1]] = _lr.value; NEXT_AT(ip + OP_LEN_SHR_I8); }
#endif
        double da; TO_NUM(da, regs[ip[2]]);
        regs[ip[1]] = f64_to_u64((double)(js_to_i32(da) >> (ip[3] & 31u)));
        NEXT_AT(ip + OP_LEN_SHR_I8);
    }
    OP_LABEL(OP_USHR_I8, ushr_i8) {
#ifdef IBEX_LASER_ARITH_DISPATCH
        ArithFastResult _lr = {0};
        (void)laser_arith_imm_fast(4u, regs[ip[2]], (int32_t)(uint32_t)ip[3], &_lr);
        if (__builtin_expect(_lr.handled == 1u, 1)) { regs[ip[1]] = _lr.value; NEXT_AT(ip + OP_LEN_USHR_I8); }
#endif
#ifdef IBEX_FAST_NUMERIC_STEPS
        uint64_t value = regs[ip[2]];
        if (__builtin_expect(value < FIRST_TAG_BITS, 1)) {
            uint32_t bits = (uint32_t)js_to_i32(u64_to_f64(value));
            const uint8_t *next = shift_pair(regs, ip, bits);
            NEXT_AT(next);
        }
#endif
        double da; TO_NUM(da, regs[ip[2]]);
        regs[ip[1]] = f64_to_u64((double)(((uint32_t)js_to_i32(da)) >> (ip[3] & 31u)));
        NEXT_AT(ip + OP_LEN_USHR_I8);
    }
    OP_LABEL(OP_BIT_AND_U16_N, bit_and_u16_n) {
#ifdef IBEX_ARM64_DISPATCH
        Arm64Step step = arm64_numeric(OP_BIT_AND_U16_N, ip, regs, jt);
        if (step.ready) { ip = step.ip; goto *step.target; }
#endif
#ifdef IBEX_LASER_ARITH_DISPATCH
        ArithFastResult _lr = {0};
        (void)laser_arith_imm_fast(1u, regs[ip[2]], (int32_t)(uint32_t)rd_u16(ip + 3), &_lr);
        if (__builtin_expect(_lr.handled == 1u, 1)) { regs[ip[1]] = _lr.value; NEXT_AT(ip + OP_LEN_BIT_AND_U16_N); }
#endif
        double da; TO_NUM(da, regs[ip[2]]);
        regs[ip[1]] = f64_to_u64((double)(js_to_i32(da) & (int32_t)(uint32_t)rd_u16(ip + 3)));
        NEXT_AT(ip + OP_LEN_BIT_AND_U16_N);
    }

    OP_LABEL(OP_EQ, eq) BRANCH_SITE(EQ) {
        uint64_t a = regs[ip[2]], b = regs[ip[3]];
        uint32_t r;
        if ((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS)) {
            r = (uint32_t)(u64_to_f64(a) == u64_to_f64(b));
        } else if (a == ETAG_NULL || a == ETAG_UNDEFINED || b == ETAG_NULL || b == ETAG_UNDEFINED) {
            r = (uint32_t)(((a == ETAG_NULL) | (a == ETAG_UNDEFINED)) & ((b == ETAG_NULL) | (b == ETAG_UNDEFINED)));
        } else if (a == b && a >= FIRST_TAG_BITS) {
            r = 1u;
        } else if (((a & PTAG_MASK) == PTAG_STRING) & ((b & PTAG_MASK) == PTAG_STRING)) {
            r = dispatch_str_strict_eq(vm, cage, a, b);
        } else if (((a & PTAG_MASK) == PTAG_OBJECT) & ((b & PTAG_MASK) == PTAG_OBJECT)) {
            r = 0u;
        } else {
            PREP_SLOW(); r = ibex_slow_abstract_eq(vm, a, b); CHECK_SLOW_STATUS();
        }
        regs[ip[1]] = ETAG_BOOL | r;
        NEXT_AT(ip + OP_LEN_EQ);
    }
    OP_LABEL(OP_NEQ, neq) BRANCH_SITE(NEQ) {
        uint64_t a = regs[ip[2]], b = regs[ip[3]];
        uint32_t r;
        if ((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS)) {
            r = (uint32_t)(u64_to_f64(a) != u64_to_f64(b));
        } else if (a == ETAG_NULL || a == ETAG_UNDEFINED || b == ETAG_NULL || b == ETAG_UNDEFINED) {
            r = (uint32_t)(((a == ETAG_NULL) | (a == ETAG_UNDEFINED)) & ((b == ETAG_NULL) | (b == ETAG_UNDEFINED))) ^ 1u;
        } else if (a == b && a >= FIRST_TAG_BITS) {
            r = 0u;
        } else if (((a & PTAG_MASK) == PTAG_STRING) & ((b & PTAG_MASK) == PTAG_STRING)) {
            r = dispatch_str_strict_eq(vm, cage, a, b) ^ 1u;
        } else if (((a & PTAG_MASK) == PTAG_OBJECT) & ((b & PTAG_MASK) == PTAG_OBJECT)) {
            r = 1u;
        } else {
            PREP_SLOW(); r = ibex_slow_abstract_eq(vm, a, b) ^ 1u; CHECK_SLOW_STATUS();
        }
        regs[ip[1]] = ETAG_BOOL | r;
        NEXT_AT(ip + OP_LEN_NEQ);
    }
    OP_LABEL(OP_STRICT_EQ, strict_eq) BRANCH_SITE(STRICT_EQ) {
        uint64_t a = regs[ip[2]], b = regs[ip[3]];
        uint32_t r;
        if ((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS)) r = (uint32_t)(u64_to_f64(a) == u64_to_f64(b));
        else if (a == b) r = 1u;
        else if (((a & PTAG_MASK) == PTAG_STRING) & ((b & PTAG_MASK) == PTAG_STRING)) r = dispatch_str_strict_eq(vm, cage, a, b);
        else if (((a & PTAG_MASK) == PTAG_BIGINT) & ((b & PTAG_MASK) == PTAG_BIGINT)) r = ibex_slow_strict_eq(vm, a, b);
        else r = 0u;
        regs[ip[1]] = ETAG_BOOL | r;
        NEXT_AT(ip + OP_LEN_STRICT_EQ);
    }
    OP_LABEL(OP_STRICT_NEQ, strict_neq) BRANCH_SITE(STRICT_NEQ) {
        uint64_t a = regs[ip[2]], b = regs[ip[3]];
        uint32_t r;
        if ((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS)) r = (uint32_t)(u64_to_f64(a) != u64_to_f64(b));
        else if (a == b) r = 0u;
        else if (((a & PTAG_MASK) == PTAG_STRING) & ((b & PTAG_MASK) == PTAG_STRING)) r = dispatch_str_strict_eq(vm, cage, a, b) ^ 1u;
        else if (((a & PTAG_MASK) == PTAG_BIGINT) & ((b & PTAG_MASK) == PTAG_BIGINT)) r = ibex_slow_strict_eq(vm, a, b) ^ 1u;
        else r = 1u;
        regs[ip[1]] = ETAG_BOOL | r;
        NEXT_AT(ip + OP_LEN_STRICT_NEQ);
    }

    OP_LABEL(OP_LT, lt) BRANCH_SITE(LT) {
        uint64_t a = regs[ip[2]], b = regs[ip[3]];
#ifdef IBEX_LASER_ARITH_DISPATCH
        ArithFastResult _lr = {0};
        (void)laser_cmp_fast(0u, a, b, &_lr);
        if (__builtin_expect(_lr.handled == 1u, 1)) { regs[ip[1]] = _lr.value; NEXT_AT(ip + OP_LEN_LT); }
        PREP_SLOW(); uint32_t r = ibex_slow_lt(vm, a, b); CHECK_SLOW_STATUS();
        FINISH_COMPARE(OP_LEN_LT, r);
#else
        int order;
        uint32_t r;
        if (__builtin_expect(numeric_pair(a, b), 1)) r = (uint32_t)(u64_to_f64(a) < u64_to_f64(b));
        else if (compare_single_units(vm, cage, a, b, &order)) r = order < 0;
        else { PREP_SLOW(); r = ibex_slow_lt(vm, a, b); CHECK_SLOW_STATUS(); }
        FINISH_COMPARE(OP_LEN_LT, r);
#endif
    }
    OP_LABEL(OP_LE, le) BRANCH_SITE(LE) {
        uint64_t a = regs[ip[2]], b = regs[ip[3]];
#ifdef IBEX_LASER_ARITH_DISPATCH
        ArithFastResult _lr = {0};
        (void)laser_cmp_fast(1u, a, b, &_lr);
        if (__builtin_expect(_lr.handled == 1u, 1)) { regs[ip[1]] = _lr.value; NEXT_AT(ip + OP_LEN_LE); }
        PREP_SLOW(); uint32_t r = ibex_slow_le(vm, a, b); CHECK_SLOW_STATUS();
        FINISH_COMPARE(OP_LEN_LE, r);
#else
        int order;
        uint32_t r;
        if (__builtin_expect(numeric_pair(a, b), 1)) r = (uint32_t)(u64_to_f64(a) <= u64_to_f64(b));
        else if (compare_single_units(vm, cage, a, b, &order)) r = order <= 0;
        else { PREP_SLOW(); r = ibex_slow_le(vm, a, b); CHECK_SLOW_STATUS(); }
        FINISH_COMPARE(OP_LEN_LE, r);
#endif
    }
    OP_LABEL(OP_GT, gt) BRANCH_SITE(GT) {
        uint64_t a = regs[ip[2]], b = regs[ip[3]];
#ifdef IBEX_LASER_ARITH_DISPATCH
        ArithFastResult _lr = {0};
        (void)laser_cmp_fast(2u, a, b, &_lr);
        if (__builtin_expect(_lr.handled == 1u, 1)) { regs[ip[1]] = _lr.value; NEXT_AT(ip + OP_LEN_GT); }
        PREP_SLOW(); uint32_t r = ibex_slow_gt(vm, a, b); CHECK_SLOW_STATUS();
        FINISH_COMPARE(OP_LEN_GT, r);
#else
        int order;
        uint32_t r;
        if (__builtin_expect(numeric_pair(a, b), 1)) r = (uint32_t)(u64_to_f64(a) > u64_to_f64(b));
        else if (compare_single_units(vm, cage, a, b, &order)) r = order > 0;
        else { PREP_SLOW(); r = ibex_slow_gt(vm, a, b); CHECK_SLOW_STATUS(); }
        FINISH_COMPARE(OP_LEN_GT, r);
#endif
    }
    OP_LABEL(OP_GE, ge) BRANCH_SITE(GE) {
        uint64_t a = regs[ip[2]], b = regs[ip[3]];
#ifdef IBEX_LASER_ARITH_DISPATCH
        ArithFastResult _lr = {0};
        (void)laser_cmp_fast(3u, a, b, &_lr);
        if (__builtin_expect(_lr.handled == 1u, 1)) { regs[ip[1]] = _lr.value; NEXT_AT(ip + OP_LEN_GE); }
        PREP_SLOW(); uint32_t r = ibex_slow_ge(vm, a, b); CHECK_SLOW_STATUS();
        FINISH_COMPARE(OP_LEN_GE, r);
#else
        int order;
        uint32_t r;
        if (__builtin_expect(numeric_pair(a, b), 1)) r = (uint32_t)(u64_to_f64(a) >= u64_to_f64(b));
        else if (compare_single_units(vm, cage, a, b, &order)) r = order >= 0;
        else { PREP_SLOW(); r = ibex_slow_ge(vm, a, b); CHECK_SLOW_STATUS(); }
        FINISH_COMPARE(OP_LEN_GE, r);
#endif
    }

#undef FINISH_COMPARE
    OP_LABEL(OP_JMP, jmp) { sh_rel = rd_i16(ip + 1); goto L_jmp_body; }
    OP_LABEL(OP_JMP8, jmp8) {
#ifdef IBEX_JIT
        /* @ref LLP 0032.003#2.3 — the shared handler owns region entry and the backedge charge. */
        if (vm->jit_loops) {
            sh_rel = (int8_t)ip[1];
            goto L_jmp_body;
        }
#endif
        int32_t rel = (int8_t)ip[1];
        if (rel <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + rel); }

        const uint8_t *next = ip + rel;
#ifdef IBEX_FAST_NUMERIC_STEPS
        if (rel <= -16 && (*next == OP_JLESS8 || *next == OP_JLESS_N8 ||
                           (*next == OP_LOAD_I8 && vm->dataview_shape_id))) {
            ShortLoop result = run_stream_short(vm, cage, regs, ip, budget, &cache, ics);
            next = result.next;
            budget = result.budget;
        } else if (rel <= -18 && (method_loop_header(next) ||
                   (*next == OP_GET_LENGTH && vm->str_append_base &&
                    append_candidate(vm, regs, next, ip, &cache)))) {
            budget -= method_loop(vm, cage, fp, regs, next, ip, budget, ics);
        }
#endif
        NEXT_AT(next);
    }
    OP_LABEL(OP_JMP32, jmp32) { sh_rel = rd_i32(ip + 1); goto L_jmp_body; }
    OP_LABEL(OP_JTRUE, jtrue) BRANCH_SITE(JTRUE) { sh_rel = rd_i16(ip + 2); sh_next = ip + OP_LEN_JTRUE; goto L_jtrue_body; }
    OP_LABEL(OP_JTRUE8, jtrue8) BRANCH_SITE(JTRUE8) {
        if (inline_truthy(vm, cage, regs[ip[1]])) {
            int32_t rel = (int8_t)ip[2];
#ifdef IBEX_JIT
            /* @ref LLP 0032.003#2.3 — the split for-of fast step is a region header. */
            if (rel <= 0 && vm->jit_loops) { sh_rel = rel; goto L_jmp_body; }
#endif
            if (rel <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + rel); }
#ifdef IBEX_FAST_NUMERIC_STEPS
            if (rel < 0 && ip[rel] == OP_ADD_I8_N) {
                budget -= equal_byte_run(vm, cage, regs, ip + rel, ip, budget);
            }
#endif
            NEXT_AT(ip + rel);
        }
        NEXT_AT(ip + OP_LEN_JTRUE8);
    }
    OP_LABEL(OP_JFALSE, jfalse) BRANCH_SITE(JFALSE) { sh_rel = rd_i16(ip + 2); sh_next = ip + OP_LEN_JFALSE; goto L_jfalse_body; }
    OP_LABEL(OP_JFALSE8, jfalse8) BRANCH_SITE(JFALSE8) {
        if (!inline_truthy(vm, cage, regs[ip[1]])) {
            int32_t rel = (int8_t)ip[2];
            if (rel <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + rel); }
            NEXT_AT(ip + rel);
        }
        NEXT_AT(ip + OP_LEN_JFALSE8);
    }
    OP_LABEL(OP_JNULLISH, jnullish) { sh_rel = rd_i16(ip + 2); sh_next = ip + OP_LEN_JNULLISH; goto L_jnullish_body; }
    OP_LABEL(OP_JNULLISH8, jnullish8) { sh_rel = (int8_t)ip[2]; sh_next = ip + OP_LEN_JNULLISH8; goto L_jnullish_body; }
    OP_LABEL(OP_JNOT_NULLISH, jnot_nullish) { sh_rel = rd_i16(ip + 2); sh_next = ip + OP_LEN_JNOT_NULLISH; goto L_jnot_nullish_body; }
    OP_LABEL(OP_JNOT_NULLISH8, jnot_nullish8) { sh_rel = (int8_t)ip[2]; sh_next = ip + OP_LEN_JNOT_NULLISH8; goto L_jnot_nullish_body; }
    OP_LABEL(OP_JTYPEOF, jtypeof) { sh_rel = rd_i16(ip + 3); sh_next = ip + OP_LEN_JTYPEOF; goto L_jtypeof_body; }
    OP_LABEL(OP_JTYPEOF8, jtypeof8) { sh_rel = (int8_t)ip[3]; sh_next = ip + OP_LEN_JTYPEOF8; goto L_jtypeof_body; }
#ifdef IBEX_PORTABLE_SWITCH
    case OP_JLESS_N:
#endif
    OP_LABEL(OP_JLESS, jless) BRANCH_SITE(JLESS) { sh_rel = rd_i16(ip + 3); sh_next = ip + OP_LEN_JLESS; goto L_jless_body; }
#ifdef IBEX_PORTABLE_SWITCH
    case OP_JLESS_N8:
#endif
    OP_LABEL(OP_JLESS8, jless8) BRANCH_SITE(JLESS8) {
#ifdef IBEX_JIT
        /* @ref LLP 0032.003#2.3 — the shared handler owns region entry and the backedge charge. */
        if (vm->jit_loops) {
            sh_rel = (int8_t)ip[3];
            sh_next = ip + OP_LEN_JLESS8;
            goto L_jless_body;
        }
#endif
        uint64_t a = regs[ip[1]], b = regs[ip[2]];
        if (__builtin_expect(numeric_pair(a, b), 1)) {
            if (u64_to_f64(a) < u64_to_f64(b)) {
                int32_t rel = (int8_t)ip[3];
#ifdef IBEX_FAST_NUMERIC_STEPS
                if (rel < 0 && (ip[rel] == OP_SHR_I8 || ip[rel] == OP_USHR_I8)) {
                    uint32_t n = reduce_parents(vm, cage, regs, ip + rel, ip, budget);
                    if (n) {
                        budget -= n;
                        NEXT_AT(ip);
                    }
                }
                if (rel < 0 && ip[rel] == OP_SUB) {
                    uint32_t left = budget;
                    int hit = search_interval(vm, cage, vm->funcs + fp->fn_id, regs, ip, &left);
                    if (hit) {
                        budget = left;
                        NEXT_AT(hit == 2 ? ip + OP_LEN_JLESS8 : ip);
                    }
                }
#endif
                if (rel <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + rel); }
#if defined(__aarch64__) && !defined(IBEX_JIT)
                if (rel == ROW_ENTER && ip[OP_LEN_JLESS8] == OP_JMP8) {
#ifdef IBEX_FAST_NUMERIC_STEPS
                    const uint8_t kind = vm->funcs[fp->fn_id].init_kind;
                    const int planned_walk = kind == NULLISH_WALK;
                    const int planned_row = kind == EDIT_ROW || planned_walk;
#else
                    const int planned_walk = 0, planned_row = 0;
#endif
                    if (!planned_row && ip[OP_LEN_JLESS8 + 1] == ROW_EXIT) {
                        const uint8_t *next = distance_row(vm, cage, ics, regs, ip, &budget, &distance_plan);
                        NEXT_AT(next);
                    }
                    if (ip[ROW_ENTER] == OP_GET_BY_ID8 && ip[OP_LEN_JLESS8 + 1] == WRITE_EXIT) {
                        uint32_t left = ibex_write_rows(vm, fp, ip, budget);
                        if (left != budget) {
                            budget = left;
                            if (vm->status != DISPATCH_OK) { vm->fp = fp; return vm->status; }
                            NEXT_AT(ip);
                        }
                    }
                    if (!planned_walk && starts_nullish_row(ip + ROW_ENTER)) {
                        uint32_t left = ibex_skip_nullish_rows(cage, regs, ip, budget);
                        if (left != budget) {
                            budget = left;
                            NEXT_AT(ip);
                        }
                    }
                }
#endif
#ifdef IBEX_FAST_NUMERIC_STEPS
                if (rel < 0 && ip[rel] == OP_GET_BY_ID8 && budget > 1) {
                    budget -= ascii_loop(vm, cage, ics, regs, ip + rel, ip, budget);
                } else if (rel > 0 && ip[rel] == OP_GET_BY_VAL) {
                    const FuncExecMeta *fm = vm->funcs + fp->fn_id;
                    if (fm->init_kind == EDIT_ROW && fm->code + (fm->init_data >> 16) == ip) {
                        budget -= edit_row(vm, cage, ics, fm, regs, budget);
                    } else if (fm->init_kind == NULLISH_WALK &&
                               fm->code + (fm->init_data >> 16) == ip && !vm->gc_stress) {
                        uint32_t n = nullish_walk(cage, fm, regs, ip, budget);
                        if (n) {
                            budget -= n;
                            if (u64_to_f64(regs[ip[1]]) >= u64_to_f64(regs[ip[2]]))
                                NEXT_AT(ip + OP_LEN_JLESS8);
                        }
                    }
                }
#endif
                NEXT_AT(ip + rel);
            }
            NEXT_AT(ip + OP_LEN_JLESS8);
        }
        sh_rel = (int8_t)ip[3]; sh_next = ip + OP_LEN_JLESS8; goto L_jless_body;
    }
    OP_LABEL(OP_JLE_N, jle_n) BRANCH_SITE(JLE_N) { sh_rel = rd_i16(ip + 3); sh_next = ip + OP_LEN_JLE_N; goto L_jle_n_body; }
    OP_LABEL(OP_JLE_N8, jle_n8) BRANCH_SITE(JLE_N8) { sh_rel = (int8_t)ip[3]; sh_next = ip + OP_LEN_JLE_N8; goto L_jle_n_body; }
    OP_LABEL(OP_JSTRICT_EQ, jstrict_eq) BRANCH_SITE(JSTRICT_EQ) { sh_rel = rd_i16(ip + 3); sh_next = ip + OP_LEN_JSTRICT_EQ; goto L_jstrict_eq_body; }
    OP_LABEL(OP_JSTRICT_EQ8, jstrict_eq8) BRANCH_SITE(JSTRICT_EQ8) { sh_rel = (int8_t)ip[3]; sh_next = ip + OP_LEN_JSTRICT_EQ8; goto L_jstrict_eq_body; }
    OP_LABEL(OP_JSTRICT_NEQ, jstrict_neq) BRANCH_SITE(JSTRICT_NEQ) { sh_rel = rd_i16(ip + 3); sh_next = ip + OP_LEN_JSTRICT_NEQ; goto L_jstrict_neq_body; }
    OP_LABEL(OP_JSTRICT_NEQ8, jstrict_neq8) BRANCH_SITE(JSTRICT_NEQ8) { sh_rel = (int8_t)ip[3]; sh_next = ip + OP_LEN_JSTRICT_NEQ8; goto L_jstrict_neq_body; }
    OP_LABEL(OP_JSTRICT_EQ_I8, jstrict_eq_i8) BRANCH_SITE(JSTRICT_EQ_I8) { sh_rel = rd_i16(ip + 3); sh_next = ip + OP_LEN_JSTRICT_EQ_I8; goto L_jstrict_eq_i8_body; }
    OP_LABEL(OP_JSTRICT_EQ_I8_8, jstrict_eq_i8_8) BRANCH_SITE(JSTRICT_EQ_I8_8) { sh_rel = (int8_t)ip[3]; sh_next = ip + OP_LEN_JSTRICT_EQ_I8_8; goto L_jstrict_eq_i8_body; }
    OP_LABEL(OP_JSTRICT_NEQ_I8, jstrict_neq_i8) BRANCH_SITE(JSTRICT_NEQ_I8) { sh_rel = rd_i16(ip + 3); sh_next = ip + OP_LEN_JSTRICT_NEQ_I8; goto L_jstrict_neq_i8_body; }
    OP_LABEL(OP_JSTRICT_NEQ_I8_8, jstrict_neq_i8_8) BRANCH_SITE(JSTRICT_NEQ_I8_8) { sh_rel = (int8_t)ip[3]; sh_next = ip + OP_LEN_JSTRICT_NEQ_I8_8; goto L_jstrict_neq_i8_body; }
    OP_LABEL(OP_INC_AND_JLESS_N, inc_and_jless_n) { sh_rel = rd_i16(ip + 3); sh_next = ip + OP_LEN_INC_AND_JLESS_N; goto L_inc_and_jless_n_body; }
    OP_LABEL(OP_INC_AND_JLESS_N8, inc_and_jless_n8) {
#ifdef IBEX_JIT
        /* @ref LLP 0032.003#2.3 — the shared handler owns region entry and the backedge charge. */
        if (vm->jit_loops) {
            sh_rel = (int8_t)ip[3];
            sh_next = ip + OP_LEN_INC_AND_JLESS_N8;
            goto L_inc_and_jless_n_body;
        }
#endif
        uint8_t ra = ip[1], rb = ip[2];
        uint64_t a = regs[ra], b = regs[rb];
#ifdef IBEX_LASER_ARITH_DISPATCH
        IncJLessResult _jr = {0};
        (void)laser_inc_and_jless_n_fast(a, b, budget, &_jr);
        if (__builtin_expect(_jr.status != 0u, 1)) {
            regs[ra] = _jr.next_a;
            if (__builtin_expect(_jr.take_branch != 0u, 1)) {
                int32_t rel = (int8_t)ip[3];
                if (__builtin_expect(_jr.status == 2u, 0)) { REFILL_BUDGET_AT(ip + rel); }
                budget -= 1u;
                NEXT_AT(ip + rel);
            }
            NEXT_AT(ip + OP_LEN_INC_AND_JLESS_N8);
        }
#else
        if (__builtin_expect((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS), 1)) {
            double da = u64_to_f64(a) + 1.0;
            regs[ra] = f64_to_u64(da);
            if (__builtin_expect(da < u64_to_f64(b), 1)) {
                int32_t rel = (int8_t)ip[3];
                if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + rel); }
#ifdef IBEX_FAST_NUMERIC_STEPS
                if (rel < 0 && (column_start(ip + rel, ra) ||
                                (rel <= -18 && vm->dataview_shape_id && transfer_start(ip + rel)))) {
                    const uint8_t *next = run_stream_column(vm, cage, regs, ip + rel, ip, &budget, ics);
                    NEXT_AT(next);
                }
#endif
                NEXT_AT(ip + rel);
            }
            NEXT_AT(ip + OP_LEN_INC_AND_JLESS_N8);
        }
#endif
        sh_rel = (int8_t)ip[3]; sh_next = ip + OP_LEN_INC_AND_JLESS_N8; goto L_inc_and_jless_n_body;
    }
