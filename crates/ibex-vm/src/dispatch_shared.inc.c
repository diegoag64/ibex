/*
 * Shared dispatch bodies for wide/short opcode pairs (`OP_*` and `OP_*8`).
 * Included inside `ibex_dispatch_enter` in `dispatch.c` alongside the cold slow-path labels.
 *
 * Each opcode stub in `dispatch_{arith,obj,call}.inc.c` sets `sh_u32` / `sh_u8` / `sh_rel`
 * / `sh_next` using its own `OP_LEN_*` constant and jumps here. Any slow path after a
 * C/Rust call reloads instruction length from `OP_LENGTHS[*ip]` (generated from `OPCODE_SPECS`)
 * so no scratch variable stays live across slow calls.
 */

#ifdef IBEX_JIT
/* @ref LLP 0007.019#2.2 — enter the live method from the verified
 * wrapper's CallThis2 site. Both property reads can have either width. */
L_forward_init_body: {
    uint32_t method = init_forward_target(vm, cage, &vm->funcs[fp->fn_id], fp);
    if (!method) goto L_materialize_rest;
    const uint8_t *start = ip;
    ip = sh_next + OP_LEN_LOAD_THIS + OP_LEN_MOV + OP_LEN_CALL_BUILTIN;
    ip += OP_LENGTHS[*ip];
    ip += OP_LENGTHS[*ip];
    TRY_CALL_CLOSURE(PTAG_OBJECT | (uint64_t)method, fp->this_val,
        ip + OP_LEN_CALL_THIS2, ip[1], 0, fp->argc, 0, {
            for (uint32_t i = 0; i < _argc; ++i) new_regs[i] = regs[i];
        });
    ip = start;
    goto L_materialize_rest;
}
#endif

L_load_str_body: {
    uint32_t sp = vm->mod_strings[sh_u32];
    if (__builtin_expect(sp != 0u, 1)) {
        uint64_t lit = PTAG_STRING | (uint64_t)sp;
        regs[ip[1]] = lit;
#if defined(IBEX_JIT) && ((defined(__x86_64__) && defined(__linux__)) || \
    (defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)))
        if (*sh_next == OP_LOAD_STR8 || *sh_next == OP_GET_BY_ID8) {
            NEXT_AT(after_string_literal(vm, cage, ics, regs, sh_next, ip[1]));
        }
#endif
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
        /* @ref LLP 0024.002#2.1 — load both operands after the assignment.
         * The largest possible cached string must fit on both sides of the cursor. */
        if (*sh_next == OP_ADD && vm->literals.concat && vm->jit_stubs && !vm->gc_stress) {
            uint64_t a = regs[sh_next[2]], b = regs[sh_next[3]];
            if ((a & PTAG_MASK) == PTAG_STRING && (b & PTAG_MASK) == PTAG_STRING) {
                uint64_t key = (a << 32) | (uint32_t)b;
                if (key == vm->concat_keys[0] || key == vm->concat_keys[1]) {
                    uint32_t hit = vm->concat_results[vm->concat_keys[0] != key];
                    if (hit >= vm->nursery_start && (uint64_t)hit + 80u <= vm->nursery_ptr
                            && (uint64_t)vm->nursery_ptr + 80u <= vm->nursery_end) {
                        regs[sh_next[1]] = PTAG_STRING | hit;
                        NEXT_AT(sh_next + OP_LEN_ADD);
                    }
                }
            }
        }
        /* @ref LLP 0001#3.4 — read the operands after the load. Only
         * forward targets can bypass the branch's backedge check. */
        if ((*sh_next == OP_JSTRICT_EQ8 || *sh_next == OP_JSTRICT_NEQ8)
                && sh_next[2] == ip[1] && (int8_t)sh_next[3] > 0) {
            uint64_t test = regs[sh_next[1]];
            int eq = test == lit || ((test & PTAG_MASK) == PTAG_STRING &&
                                    dispatch_str_strict_eq(vm, cage, test, lit));
            if (*sh_next == OP_JSTRICT_NEQ8) NEXT_AT(sh_next + (eq ? OP_LEN_JSTRICT_NEQ8 : sh_next[3]));
            if (eq) NEXT_AT(sh_next + sh_next[3]);
            /* @ref LLP 0032.003#2.3 — preserve switch entry on a missed case. */
            sh_next += OP_LEN_JSTRICT_EQ8;
            if (vm->jit_loops && fp->fn_id < vm->num_funcs && vm->jit_loops[fp->fn_id].entry) {
                ip = sh_next;
                sh_u32 = fp->fn_id;
                goto L_try_jit_region;
            }
            NEXT_AT(sh_next);
        }
#endif
        /* @ref LLP 0001#34-bytecode-isa-and-musttail-dispatch — skip the next dispatch on a string case miss
         * Matches still use the branch handler, including its backedge fuel check. */
        if (*sh_next == OP_JSTRICT_EQ && sh_next[2] == ip[1]) {
            uint64_t test = regs[sh_next[1]];
            if (test != lit && ((test & PTAG_MASK) != PTAG_STRING ||
                    !dispatch_str_strict_eq(vm, cage, test, lit))) {
#ifdef IBEX_JIT
                if (__builtin_expect(vm->jit_loops != NULL, 0) &&
                    fp->fn_id < vm->num_funcs && vm->jit_loops[fp->fn_id].entry) {
                    ip = sh_next + OP_LEN_JSTRICT_EQ;
                    sh_u32 = fp->fn_id;
                    goto L_try_jit_region;
                }
#endif
                NEXT_AT(sh_next + OP_LEN_JSTRICT_EQ);
            }
        }
        NEXT_AT(sh_next);
    }
    PREP_SLOW();
    uint64_t r = ibex_slow_load_str(vm, sh_u32);
    CHECK_SLOW_STATUS();
    regs[ip[1]] = r;
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_get_global_by_id_body: {
    uint8_t dst = ip[1];
    uint32_t g_off = vm->global_obj;
    uint8_t *gobj = cage + g_off;
    uint32_t sh; memcpy(&sh, gobj + 4, 4);
    Pic4 *pic = &ics[sh_u8];
    if (__builtin_expect(pic->entries[0].shape_id == sh, 1)) {
        uint32_t kind = pic->entries[0].kind_epoch & 0xffu;
        if (__builtin_expect(kind == PIC_OWN_INLINE, 1)) {
            uint32_t sv; memcpy(&sv, gobj + 16 + pic->entries[0].slot * 4u, 4);
            NEXT_AT(global_result(cage, ics, regs, sh_next, sv, dst));
        } else if (kind == PIC_OWN_OVERFLOW) {
            uint32_t ov_off; memcpy(&ov_off, gobj + 8, 4);
            uint32_t sv; memcpy(&sv, cage + ov_off + 16 + pic->entries[0].slot * 4u, 4);
            NEXT_AT(global_result(cage, ics, regs, sh_next, sv, dst));
        }
    }
    int is8 = (*ip == OP_GET_GLOBAL_BY_ID8);
    uint16_t atom = is8 ? (uint16_t)ip[2] : rd_u16(ip + 2);
    Pic4 *spic = &ics[is8 ? ip[3] : ip[4]];
    if (__builtin_expect(spic->entries[3].shape_id != 0u, 0)) {
        uint32_t meta; memcpy(&meta, gobj, 4);
        uint64_t mv;
        if (__builtin_expect(ibex_try_mega_get(vm, cage, gobj, meta, sh, atom, &mv) == 1, 1)) {
            regs[dst] = mv;
            NEXT_AT(ip + OP_LENGTHS[*ip]);
        }
    }
    PREP_SLOW();
    spic->entries[0].shape_id = 0;
    uint64_t r = ibex_slow_get_global_by_id(vm, PTAG_OBJECT | (uint64_t)g_off, atom, spic);
    CHECK_SLOW_STATUS();
    regs[dst] = r;
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_put_global_by_id_body: {
    uint8_t val_r = ip[1];
    uint64_t vv = regs[val_r];
    uint32_t g_off = vm->global_obj;
    uint8_t *gobj = cage + g_off;
    uint32_t sh; memcpy(&sh, gobj + 4, 4);
    Pic4 *pic = &ics[sh_u8];
    if (__builtin_expect(pic->entries[0].shape_id == sh, 1)) {
        uint32_t kind = pic->entries[0].kind_epoch & 0xffu;
        if (__builtin_expect(kind == PIC_OWN_INLINE, 1)) {
            uint32_t sv;
            if (__builtin_expect((vv & PTAG_MASK) == PTAG_OBJECT, 1)) {
                sv = (uint32_t)vv;
                memcpy(gobj + 16 + pic->entries[0].slot * 4u, &sv, 4);
                check_write_barrier(vm, cage, g_off, sv);
                NEXT_AT(sh_next);
            }
            uint32_t slot = pic->entries[0].slot;
            sv = pack_sv(vm, fp, &cage, vv);
            if (__builtin_expect(vm->status != DISPATCH_OK, 0)) { vm->fp = fp; vm->fuel_budget_left = budget; return vm->status; }
            g_off = vm->global_obj;
            memcpy(cage + g_off + 16 + slot * 4u, &sv, 4);
            check_write_barrier(vm, cage, g_off, sv);
            NEXT_AT(ip + OP_LENGTHS[*ip]);
        } else if (kind == PIC_OWN_OVERFLOW) {
            uint32_t slot = pic->entries[0].slot;
            uint32_t sv = pack_sv(vm, fp, &cage, vv);
            if (__builtin_expect(vm->status != DISPATCH_OK, 0)) { vm->fp = fp; vm->fuel_budget_left = budget; return vm->status; }
            g_off = vm->global_obj;
            uint32_t ov_off; memcpy(&ov_off, cage + g_off + 8, 4);
            memcpy(cage + ov_off + 16 + slot * 4u, &sv, 4);
            check_write_barrier(vm, cage, ov_off, sv);
            NEXT_AT(ip + OP_LENGTHS[*ip]);
        }
    }
    int is8 = (*ip == OP_PUT_GLOBAL_BY_ID8);
    uint16_t atom = is8 ? (uint16_t)ip[2] : rd_u16(ip + 2);
    Pic4 *spic = &ics[is8 ? ip[3] : ip[4]];
    if (__builtin_expect(spic->entries[3].shape_id != 0u, 0)) {
        uint32_t meta; memcpy(&meta, gobj, 4);
        if ((meta & FLAG_FROZEN) == 0u && __builtin_expect(ibex_try_mega_put(vm, cage, g_off, gobj, meta, sh, atom, vv), 1)) {
            NEXT_AT(ip + OP_LENGTHS[*ip]);
        }
    }
    PREP_SLOW();
    spic->entries[0].shape_id = 0;
    int32_t err = ibex_slow_put_by_id(vm, PTAG_OBJECT | (uint64_t)g_off, vv, atom, spic);
    cage = vm->cage_base;
    budget = vm->fuel_budget_left;
    if (__builtin_expect(err != 0, 0)) {
        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
        return vm->status;
    }
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_jmp_body:
    if (sh_rel <= 0) {
        if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + sh_rel); }
#ifdef IBEX_JIT
        ip += sh_rel;
        /* @ref LLP 0032.003#2.3 — backedges use the second per-function array. */
        sh_u32 = fp->fn_id + vm->num_funcs;
L_try_jit_region:
        /* @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — enter after charging a backedge or falling through a string case */
        if (__builtin_expect(vm->jit_loops != NULL, 0) &&
            fp->mod_id == vm->cur_module_id && fp->fn_id < vm->num_funcs &&
            vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
            struct JitLoop *loop = &vm->jit_loops[sh_u32];
            if (loop->entry || loop->alternate) {
                const uint8_t *base = vm->funcs[fp->fn_id].code;
                if (__builtin_expect(ip != base + loop->header && loop->alternate, 0)) {
                    loop = &vm->jit_loops[2u * vm->num_funcs + loop->alternate - 1u];
                    if (loop->alternate && ip != base + loop->header)
                        loop = next_loop(vm, loop->alternate, base, ip);
                }
                if (loop->entry && ip == base + loop->header) {
                    uint64_t resume;
L_run_region:
                    vm->fp = fp;
                    vm->fuel_budget_left = budget;
                    ++vm->jit_depth;
                    int32_t status = loop->entry(vm, fp, &resume);
                    --vm->jit_depth;
                    if (status != DISPATCH_OK) return status;
                    budget = vm->fuel_budget_left;
                    /* @ref LLP 0032.003#2.3 — a completed call can move the cage
                     * and replace the region table. Do not follow the old slot. */
                    if (resume >> 33) {
                        cage = vm->cage_base;
                        const FuncExecMeta *caller = &vm->funcs[fp->fn_id];
                        regs = fp->regs;
                        ics = caller->ics;
                        ip = caller->code + (uint32_t)resume;
                        if (vm->jit_loops) vm->jit_loops[fp->fn_id].misses = 0;
                        if (resume & (UINT64_C(1) << 32)) HANDLE_THROW(vm->exception);
                        NEXT_AT(ip);
                    }
                    /* Repeated entry guard misses retire this region. */
                    if (resume == loop->header) {
                        if (++loop->misses >= 8u) loop->entry = NULL;
#if defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
                        /* A partial scan replays the store without re-entering the region. */
                        if (*ip == OP_LOAD_TRUE) goto L_load_true_plain;
#endif
                    } else {
                        loop->misses = 0u;
                    }
                    /* @ref LLP 0032.003#2.3 — a capture prefix can leave a
                     * committed child frame, charged through GetUpvals. */
                    if (resume >> 32) {
                        resume = (uint32_t)resume;
                        fp = vm->fp;
                        regs = fp->regs;
                        const FuncExecMeta *child = &vm->funcs[fp->fn_id];
                        base = child->code;
                        ics = child->ics;
                        loop = &vm->jit_loops[fp->fn_id];
                        if (loop->entry && loop->header == resume) goto L_run_region;
                    }
                    NEXT_AT(base + resume);
                }
            }
        }
        NEXT_AT(ip);
#endif
    }
#ifdef IBEX_JIT
    /* @ref LLP 0032.003#2.3 — a forward join uses the switch slot and owes no backedge tick. */
    if (__builtin_expect(sh_rel > INT8_MAX && vm->jit_loops != NULL &&
            (ip[sh_rel] == OP_CALL_PROP0_8 || ip[sh_rel] == OP_CALL_PROP0), 0)) {
        ip += sh_rel;
        sh_u32 = fp->fn_id;
        goto L_try_jit_region;
    }
#endif
    NEXT_AT(ip + sh_rel);

L_jtrue_body:
    if (inline_truthy(vm, cage, regs[ip[1]])) {
#ifdef IBEX_JIT
        /* @ref LLP 0032.003#2.3 — charge the fast for-of edge before entering a region. */
        if (sh_rel <= 0 && vm->jit_loops) goto L_jmp_body;
#endif
        if (sh_rel <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + sh_rel); }
        NEXT_AT(ip + sh_rel);
    }
    NEXT_AT(sh_next);

L_jfalse_body:
    if (!inline_truthy(vm, cage, regs[ip[1]])) {
        if (sh_rel <= 0 && __builtin_expect(--budget == 0u, 0)) {
            REFILL_BUDGET_AT(ip + sh_rel);
        }
        NEXT_AT(ip + sh_rel);
    }
    NEXT_AT(sh_next);

L_jnullish_body: {
    uint64_t v = regs[ip[1]];
    if (v == ETAG_UNDEFINED || v == ETAG_NULL) {
        if (sh_rel <= 0 && __builtin_expect(--budget == 0u, 0)) {
            REFILL_BUDGET_AT(ip + sh_rel);
        }
        NEXT_AT(ip + sh_rel);
    }
    NEXT_AT(sh_next);
}

L_jnot_nullish_body: {
    uint64_t v = regs[ip[1]];
    if (v != ETAG_UNDEFINED && v != ETAG_NULL) {
        if (sh_rel <= 0 && __builtin_expect(--budget == 0u, 0)) {
            REFILL_BUDGET_AT(ip + sh_rel);
        }
        NEXT_AT(ip + sh_rel);
    }
    NEXT_AT(sh_next);
}

L_jtypeof_body:
    if (inline_typeof_matches(vm, cage, regs[ip[1]], ip[2])) {
        if (sh_rel <= 0 && __builtin_expect(--budget == 0u, 0)) {
            REFILL_BUDGET_AT(ip + sh_rel);
        }
        NEXT_AT(ip + sh_rel);
    }
    NEXT_AT(sh_next);

L_jless_body: {
    uint64_t a = regs[ip[1]], b = regs[ip[2]];
    if (__builtin_expect((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS), 1)) {
        if (u64_to_f64(a) < u64_to_f64(b)) {
            if (sh_rel <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + sh_rel); }
#if defined(__aarch64__) && !defined(IBEX_JIT)
            if (sh_rel <= -ASCII_PATH && ip[sh_rel] == OP_GET_BY_ID8 && !vm->gc_stress) {
                const uint8_t *next = ascii_rows(vm, cage, ics, regs, ip, ip + sh_rel, &budget);
                NEXT_AT(next);
            }
#endif
#ifdef IBEX_JIT
            /* @ref LLP 0032.003#2.3 — dense reductions enter on the first successful
             * forward check. The method-loop backedge above already paid its tick. */
            if (__builtin_expect(vm->jit_loops != NULL &&
                    ((sh_rel > 0 && ip[sh_rel] == OP_IN) ||
                     (sh_rel < 0 && (ip[sh_rel] == OP_CALL_PROP1_8 || ip[sh_rel] == OP_CALL_PROP1))), 0)) {
                ip += sh_rel;
                sh_u32 = fp->fn_id + vm->num_funcs;
                goto L_try_jit_region;
            }
#endif
            NEXT_AT(ip + sh_rel);
        }
        NEXT_AT(sh_next);
    }
    PREP_SLOW(); uint32_t cond = ibex_slow_lt(vm, a, b); CHECK_SLOW_STATUS();
    if (cond) {
        int32_t r = (*ip == OP_JLESS8 || *ip == OP_JLESS_N8) ? (int8_t)ip[3] : rd_i16(ip + 3);
        if (r <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + r); }
        NEXT_AT(ip + r);
    }
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_jle_n_body: {
    uint64_t a = regs[ip[1]], b = regs[ip[2]];
    if (__builtin_expect((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS), 1)) {
        if (u64_to_f64(a) <= u64_to_f64(b)) {
            if (sh_rel <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + sh_rel); }
            NEXT_AT(ip + sh_rel);
        }
        NEXT_AT(sh_next);
    }
    PREP_SLOW(); uint32_t cond = ibex_slow_le(vm, a, b); CHECK_SLOW_STATUS();
    if (cond) {
        int32_t r = (*ip == OP_JLE_N8) ? (int8_t)ip[3] : rd_i16(ip + 3);
        if (r <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + r); }
        NEXT_AT(ip + r);
    }
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_jstrict_eq_body: {
    uint64_t a = regs[ip[1]], b = regs[ip[2]];
    uint32_t eq;
    if ((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS)) eq = (uint32_t)(u64_to_f64(a) == u64_to_f64(b));
    else if (a == b) eq = 1u;
    else if (((a & PTAG_MASK) == PTAG_STRING) & ((b & PTAG_MASK) == PTAG_STRING)) eq = dispatch_str_strict_eq(vm, cage, a, b);
    else if (((a & PTAG_MASK) == PTAG_BIGINT) & ((b & PTAG_MASK) == PTAG_BIGINT)) {
        eq = ibex_slow_strict_eq(vm, a, b);
        if (eq) {
            int32_t r = (*ip == OP_JSTRICT_EQ8) ? (int8_t)ip[3] : rd_i16(ip + 3);
            if (r <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + r); }
            NEXT_AT(ip + r);
        }
        NEXT_AT(ip + OP_LENGTHS[*ip]);
    } else eq = 0u;
    if (eq) {
        if (sh_rel <= 0 && __builtin_expect(--budget == 0u, 0)) {
            REFILL_BUDGET_AT(ip + sh_rel);
        }
#if defined(IBEX_ARM64_INTERP_FAST_PATHS)
        /* @ref LLP 0004#enumerable-record-comparisons — forward entry before a pair of key scans. */
        if (sh_rel > 0 && ip[sh_rel] == OP_GET_GLOBAL_BY_ID8) {
#ifdef IBEX_JIT
            if (vm->jit_loops) { ip += sh_rel; sh_u32 = fp->fn_id; goto L_try_jit_region; }
#else
            const uint8_t *exit = ibex_compare_records(vm, fp, ip + sh_rel, &budget);
            if (exit) NEXT_AT(exit);
#endif
        }
#endif
        NEXT_AT(ip + sh_rel);
    }
#ifdef IBEX_JIT
    /* A short strict branch can start a switch with dynamic case values. */
    if (__builtin_expect(vm->jit_loops != NULL, 0) && *ip == OP_JSTRICT_EQ8 &&
        fp->fn_id < vm->num_funcs && vm->jit_loops[fp->fn_id].entry) {
        ip = sh_next;
        sh_u32 = fp->fn_id;
        goto L_try_jit_region;
    }
#endif
    NEXT_AT(sh_next);
}

L_jstrict_neq_body: {
    uint64_t a = regs[ip[1]], b = regs[ip[2]];
    uint32_t eq;
    if ((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS)) eq = (uint32_t)(u64_to_f64(a) == u64_to_f64(b));
    else if (a == b) eq = 1u;
    else if (((a & PTAG_MASK) == PTAG_STRING) & ((b & PTAG_MASK) == PTAG_STRING)) eq = dispatch_str_strict_eq(vm, cage, a, b);
    else if (((a & PTAG_MASK) == PTAG_BIGINT) & ((b & PTAG_MASK) == PTAG_BIGINT)) {
        eq = ibex_slow_strict_eq(vm, a, b);
        if (!eq) {
            int32_t r = (*ip == OP_JSTRICT_NEQ8) ? (int8_t)ip[3] : rd_i16(ip + 3);
            if (r <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + r); }
            NEXT_AT(ip + r);
        }
        NEXT_AT(ip + OP_LENGTHS[*ip]);
    } else eq = 0u;
    if (!eq) {
        /* @ref LLP 0032.003#2.3 — the common jump charges the backedge before region entry. */
        if (sh_rel <= 0) goto L_jmp_body;
        NEXT_AT(ip + sh_rel);
    }
    NEXT_AT(sh_next);
}

L_jstrict_eq_i8_body: {
    uint64_t a = regs[ip[1]];
    if (a < FIRST_TAG_BITS && u64_to_f64(a) == (double)(int8_t)ip[2]) {
        if (sh_rel <= 0 && __builtin_expect(--budget == 0u, 0)) {
            REFILL_BUDGET_AT(ip + sh_rel);
        }
        NEXT_AT(ip + sh_rel);
    }
    NEXT_AT(sh_next);
}

L_jstrict_neq_i8_body: {
    uint64_t a = regs[ip[1]];
    if (!(a < FIRST_TAG_BITS && u64_to_f64(a) == (double)(int8_t)ip[2])) {
        if (sh_rel <= 0 && __builtin_expect(--budget == 0u, 0)) {
            REFILL_BUDGET_AT(ip + sh_rel);
        }
        NEXT_AT(ip + sh_rel);
    }
    NEXT_AT(sh_next);
}

L_inc_and_jless_n_body: {
    uint8_t ra = ip[1], rb = ip[2];
    uint64_t a = regs[ra], b = regs[rb];
    if (__builtin_expect((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS), 1)) {
#ifdef IBEX_JIT
        /* @ref LLP 0032.003#2.3 — re-enter at a numeric increment after a visitor.
         * Match the live header and enter only with a spare tick. A low-fuel
         * exit from a later iteration must run the interpreter's increment. */
        if (__builtin_expect(vm->jit_loops != NULL && fp->fn_id < vm->num_funcs, 0)) {
            sh_u32 = fp->fn_id + vm->num_funcs;
            struct JitLoop *loop = &vm->jit_loops[sh_u32];
            if (loop->entry && budget > 1u &&
                    fp->mod_id == vm->cur_module_id && vm->jit_depth < IBEX_AOT_MAX_DEPTH &&
                    ip == vm->funcs[fp->fn_id].code + loop->header) {
                goto L_try_jit_region;
            }
        }
#endif
        double da = u64_to_f64(a) + 1.0;
        regs[ra] = f64_to_u64(da);
        if (__builtin_expect(da < u64_to_f64(b), 1)) {
            if (__builtin_expect(--budget == 0u, 0)) {
                REFILL_BUDGET_AT(ip + sh_rel);
            }
            NEXT_AT(ip + sh_rel);
        }
        NEXT_AT(sh_next);
    }
    double da, db;
    TO_NUM(da, regs[ra]);
    TO_NUM(db, regs[rb]);
    da += 1.0;
    regs[ra] = f64_to_u64(da);
    if (da < db) {
        int32_t r = (*ip == OP_INC_AND_JLESS_N8) ? (int8_t)ip[3] : rd_i16(ip + 3);
        if (__builtin_expect(--budget == 0u, 0)) {
            REFILL_BUDGET_AT(ip + r);
        }
        NEXT_AT(ip + r);
    }
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_new_object_buf_body: {
    uint8_t dst = ip[1];
    uint16_t tid = (uint16_t)sh_u32;
    uint64_t obj_v;
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
    /* @ref LLP 0032.003#2.3 — omit spare slots only when both values
     * replace the entire template and the object is returned immediately. */
    const ObjTmplEntry *t = &vm->obj_tmpls[tid];
    const uint8_t *one = ip + OP_LENGTHS[*ip];
    if (*one == OP_PUT_OWN_BY_SLOT && one[1] == dst && one[2] == 0 && one[3] != dst
            && t->ready && t->slot_count == 2 && vm->literals.pairs && vm->jit_stubs && !vm->gc_stress) {
        const uint8_t *two = one + OP_LEN_PUT_OWN_BY_SLOT;
        uint32_t x, y, off = vm->nursery_ptr;
        if (*two == OP_PUT_OWN_BY_SLOT && two[1] == dst && two[2] == 1 && two[3] != dst
                && two[OP_LEN_PUT_OWN_BY_SLOT] == OP_RET && two[OP_LEN_PUT_OWN_BY_SLOT + 1] == dst
                && (uint64_t)off + 24u <= vm->nursery_end
                && pack_sv_noalloc(regs[one[3]], &x) && pack_sv_noalloc(regs[two[3]], &y)) {
            uint32_t pair[] = {CELL_OBJECT | (2u << 16), t->shape_id, 0, vm->object_proto, x, y};
            memcpy(cage + off, pair, sizeof(pair));
            vm->nursery_ptr = off + sizeof(pair);
            regs[dst] = PTAG_OBJECT | off;
            NEXT_AT(two + OP_LEN_PUT_OWN_BY_SLOT);
        }
    }
#endif
    if (__builtin_expect(inline_new_object_buf_fast(vm, cage, tid, &obj_v), 1)) {
        regs[dst] = obj_v;
        const uint8_t *nip = ip + OP_LENGTHS[*ip];
        /* Adjacent fresh-nursery `PutOwnBySlot` super-step (`LLP 0024.002` §2.2): fresh nursery
         * object cannot be frozen or old-gen (`try_pack_sv_fast` never triggers GC).
         * @ref LLP 0024.002#22-compiler-pre-evaluation-of-dynamic-literal-values-cratesibex-compilesrcaggregaters--interpreter-adjacent-super-step-dispatch_objincc — adjacent PutOwnBySlot super-step */
        uint8_t *op_p = cage + (uint32_t)obj_v;
        uint16_t icap = vm->obj_tmpls[tid].inline_cap;
        while (*nip == OP_PUT_OWN_BY_SLOT && nip[1] == dst && nip[3] != dst && nip[2] < icap) {
            uint32_t sv;
            if (__builtin_expect(!try_pack_sv_fast(vm, cage, regs[nip[3]], &sv), 0)) break;
            memcpy(op_p + 16 + (size_t)nip[2] * 4u, &sv, 4);
            nip += OP_LEN_PUT_OWN_BY_SLOT;
        }
        NEXT_AT(nip);
    }
    PREP_SLOW();
    uint64_t r = ibex_slow_new_object_buf(vm, tid);
    CHECK_SLOW_STATUS();
    regs[dst] = r;
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_get_by_id_body: {
    uint8_t dst = ip[1], obj_r = ip[2];
    uint64_t ov = regs[obj_r];
#if defined(IBEX_JIT) && defined(__x86_64__) && defined(__linux__) && defined(__clang__) && defined(__GCC_ASM_FLAG_OUTPUTS__)
    /* @ref LLP 0030.002#4 — compare the high word directly in the
     * register slot. Getters and misses still take the full receiver. */
    typedef uint16_t TagWord __attribute__((__may_alias__));
    const TagWord *tag = (const TagWord *)((const uint8_t *)&regs[obj_r] + 6);
    int object;
    __asm__("cmp{w %2, %1| WORD PTR %1, %2}" : "=@cce"(object)
            : "m"(*tag), "i"((int16_t)(PTAG_OBJECT >> 48)));
#else
    int object = (ov & PTAG_MASK) == PTAG_OBJECT;
#endif
    if (__builtin_expect(object, 1)) {
        uint8_t *obj = cage + (uint32_t)ov;
        uint64_t ohdr; memcpy(&ohdr, obj, 8);
        uint32_t meta = (uint32_t)ohdr;
        if (__builtin_expect((meta & 0xffu) == CELL_OBJECT, 1)) {
            uint32_t sh = (uint32_t)(ohdr >> 32);
            const PicEntry *e = ics[sh_u8].entries;
            if (__builtin_expect(e->shape_id != sh, 0)) {
                if (e[1].shape_id == sh) e += 1;
                else if (e[2].shape_id == sh) e += 2;
                else if (e[3].shape_id == sh) e += 3;
                else {
                    if (e[3].shape_id != 0u) {
                        uint16_t atom = (*ip == OP_GET_BY_ID8) ? (uint16_t)ip[3] : rd_u16(ip + 3);
#if defined(IBEX_JIT) && defined(__linux__) && defined(__x86_64__)
                        /* @ref LLP 0007.015#2.1 — keep common shared hits in dispatch.
                         * The slot reader checks the receiver's current capacity. */
                        uint32_t key = (vm->cur_module_id << 16) | atom;
                        const MegaGetEntry *me = mega_get_entry(vm, sh, key);
                        if (!me) goto L_get_by_id_slow;
                        if (me->kind_epoch == ((vm->proto_epoch << 8) | PIC_ABSENT)) {
                            regs[dst] = ETAG_UNDEFINED;
                            NEXT_AT(sh_next);
                        }
                        uint64_t mv;
                        if ((me->kind_epoch & 0xffu) == PIC_OWN_INLINE) {
                            if (!inline_read_own_slot(cage, obj, meta >> 16, me->slot, &mv)) goto L_get_by_id_slow;
                            regs[dst] = mv;
                            NEXT_AT(sh_next);
                        }
                        int mr = read_mega_entry(vm, cage, obj, meta, me, &mv);
                        const uint8_t *nx = sh_next;
#else
                        uint64_t mv;
                        int mr = ibex_try_mega_get(vm, cage, obj, meta, sh, atom, &mv);
                        const uint8_t *nx = ip + OP_LENGTHS[*ip];
#endif
                        if (mr == 1) { regs[dst] = mv; NEXT_AT(nx); }
                        else if (mr == 2) {
                            slow_callee = mv; slow_this = ov; slow_dst = dst; slow_ret_ip = nx;
                            goto L_call_getter_slow;
                        }
                    }
                    goto L_get_by_id_slow;
                }
            }
            uint32_t ke = e->kind_epoch;
            uint32_t kind = ke & 0xffu;
            if (__builtin_expect(kind == PIC_OWN_INLINE, 1)) {
                uint64_t val;
                if (__builtin_expect(inline_read_own_slot(cage, obj, meta >> 16, e->slot, &val), 1)) {
                    regs[dst] = val;
                    NEXT_AT(sh_next);
                }
            } else if (kind == PIC_OWN_OVERFLOW) {
                uint64_t val;
                if (__builtin_expect(inline_read_own_slot(cage, obj, meta >> 16, e->aux_u32 + e->slot, &val), 1)) {
                    regs[dst] = val;
                    NEXT_AT(sh_next);
                }
            } else if (kind == PIC_PROTO_INLINE && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
                uint8_t *holder = cage + e->aux_u32;
                uint32_t sv; memcpy(&sv, holder + 16 + e->slot * 4u, 4);
                regs[dst] = unpack_sv(cage, sv);
                NEXT_AT(sh_next);
            } else if (kind == PIC_PROTO_OVERFLOW && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
                uint32_t ov_off, ov_len, sv;
                memcpy(&ov_off, cage + e->aux_u32 + 8, 4);
                if (__builtin_expect(ov_off != 0u, 1)) {
                    memcpy(&ov_len, cage + ov_off + 8, 4);
                    if (__builtin_expect(e->slot < ov_len, 1)) {
                        memcpy(&sv, cage + ov_off + 16 + (size_t)e->slot * 4u, 4);
                        regs[dst] = unpack_sv(cage, sv);
                        NEXT_AT(sh_next);
                    }
                }
            } else if (kind == PIC_ABSENT && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
                regs[dst] = ETAG_UNDEFINED;
                NEXT_AT(sh_next);
            } else {
                uint64_t gv;
                int gr = ibex_try_getter_entry(vm, cage, obj, e, &gv);
                const uint8_t *nx = ip + OP_LENGTHS[*ip];
                if (gr == 1) { regs[dst] = gv; NEXT_AT(nx); }
                else if (gr == 2) {
                    slow_callee = gv; slow_this = ov; slow_dst = dst; slow_ret_ip = nx;
                    goto L_call_getter_slow;
                }
            }
        } else if ((meta & 0xffu) == CELL_PROXY) {
            uint16_t kid = (*ip == OP_GET_BY_ID8) ? (uint16_t)ip[3] : rd_u16(ip + 3);
            if (kid < vm->num_mod_strings && vm->mod_strings[kid] != 0u) {
                uint8_t op_len = OP_LENGTHS[*ip];
                slow_this = ov; slow_callee = PTAG_STRING | (uint64_t)vm->mod_strings[kid];
                slow_dst = dst; slow_ret_ip = ip + op_len; slow_argc = op_len;
                goto L_call_proxy_get_slow;
            }
        } else {
            int is8 = (*ip == OP_GET_BY_ID8);
            uint16_t atom = is8 ? (uint16_t)ip[3] : rd_u16(ip + 3);
            uint8_t ic = is8 ? ip[4] : ip[5];
            uint64_t sv_val;
            if (ibex_try_get_non_obj_cell(vm, cage, obj, ohdr, atom, &ics[ic], &sv_val)) {
                regs[dst] = sv_val;
                NEXT_AT(ip + OP_LENGTHS[*ip]);
            }
        }
    } else {
        int is8 = (*ip == OP_GET_BY_ID8);
        uint16_t atom = is8 ? (uint16_t)ip[3] : rd_u16(ip + 3);
        uint8_t ic = is8 ? ip[4] : ip[5];
        uint64_t sv_val;
        if (ibex_try_get_by_id_prim(vm, cage, ov, atom, &ics[ic], &sv_val)) {
            regs[dst] = sv_val;
            NEXT_AT(ip + OP_LENGTHS[*ip]);
        }
    }
L_get_by_id_slow: {
    int is8 = (*ip == OP_GET_BY_ID8);
    uint16_t atom = is8 ? (uint16_t)ip[3] : rd_u16(ip + 3);
    uint8_t ic = is8 ? ip[4] : ip[5];
    PREP_SLOW();
    /* @ref LLP 0032.003#2.1 — charge the same getter entry on a fill as on a hit. */
    uint64_t getter = 0;
    uint64_t r = ibex_slow_get_by_id_dispatch(vm, ov, atom, &ics[ic], &getter);
    CHECK_SLOW_STATUS();
    if (__builtin_expect(getter != 0, 0)) {
        slow_callee = getter; slow_this = r; slow_dst = dst;
        slow_ret_ip = ip + OP_LENGTHS[*ip];
        goto L_call_getter_slow;
    }
    regs[dst] = r;
    NEXT_AT(ip + OP_LENGTHS[*ip]);
} }

L_put_by_id_body: {
    uint8_t obj_r = ip[1], val_r = ip[2];
    uint64_t ov = regs[obj_r];
    uint64_t vv = regs[val_r];
    if (__builtin_expect((ov & PTAG_MASK) == PTAG_OBJECT, 1)) {
        uint32_t obj_off = (uint32_t)ov;
        uint8_t *obj = cage + obj_off;
        uint64_t ohdr; memcpy(&ohdr, obj, 8);
        uint32_t meta = (uint32_t)ohdr;
        if (__builtin_expect((meta & 0xffu) == CELL_OBJECT, 1)) {
            uint32_t sh = (uint32_t)(ohdr >> 32);
            const PicEntry *e = ics[sh_u8].entries;
            if (__builtin_expect(e->shape_id != sh, 0)) {
                if (e[1].shape_id == sh) e += 1;
                else if (e[2].shape_id == sh) e += 2;
                else if (e[3].shape_id == sh) e += 3;
                else {
                    if (e[3].shape_id != 0u) {
                        uint16_t atom = (*ip == OP_PUT_BY_ID8) ? (uint16_t)ip[3] : rd_u16(ip + 3);
                        if (ibex_try_mega_put(vm, cage, obj_off, obj, meta, sh, atom, vv)) {
                            NEXT_AT(ip + OP_LENGTHS[*ip]);
                        }
                    }
                    goto L_put_by_id_slow;
                }
            }
            uint32_t ke = e->kind_epoch;
            uint32_t kind = ke & 0xffu;
            uint32_t sl = e->slot;
            uint32_t aux_u32 = e->aux_u32;
            uint32_t icap = meta >> 16;
            if (kind == PIC_OWN_INLINE || kind == PIC_OWN_OVERFLOW) {
                uint32_t rsl = (kind == PIC_OWN_INLINE) ? sl : (aux_u32 + sl);
                if (__builtin_expect(rsl < icap, 1)) {
                    uint32_t sv = pack_sv(vm, fp, &cage, vv);
                    if (__builtin_expect(vm->status != DISPATCH_OK, 0)) { vm->fp = fp; vm->fuel_budget_left = budget; return vm->status; }
                    obj_off = (uint32_t)regs[obj_r];
                    memcpy(cage + obj_off + 16 + (size_t)rsl * 4u, &sv, 4);
                    check_write_barrier(vm, cage, obj_off, sv);
                    NEXT_AT(ip + OP_LENGTHS[*ip]);
                } else {
                    uint32_t ov_off; memcpy(&ov_off, obj + 8, 4);
                    uint32_t ov_idx = rsl - icap;
                    if (__builtin_expect(ov_off != 0u, 1)) {
                        uint32_t ov_len; memcpy(&ov_len, cage + ov_off + 8, 4);
                        if (__builtin_expect(ov_idx < ov_len, 1)) {
                            uint32_t sv = pack_sv(vm, fp, &cage, vv);
                            if (__builtin_expect(vm->status != DISPATCH_OK, 0)) { vm->fp = fp; vm->fuel_budget_left = budget; return vm->status; }
                            obj_off = (uint32_t)regs[obj_r];
                            memcpy(&ov_off, cage + obj_off + 8, 4);
                            memcpy(cage + ov_off + 16 + (size_t)ov_idx * 4u, &sv, 4);
                            check_write_barrier(vm, cage, ov_off, sv);
                            NEXT_AT(ip + OP_LENGTHS[*ip]);
                        }
                    }
                }
            } else if (kind == PIC_ADD_INLINE && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu) && __builtin_expect(sl < icap, 1)) {
                uint32_t new_sh = aux_u32;
                uint32_t sv = pack_sv(vm, fp, &cage, vv);
                if (__builtin_expect(vm->status != DISPATCH_OK, 0)) { vm->fp = fp; vm->fuel_budget_left = budget; return vm->status; }
                obj_off = (uint32_t)regs[obj_r];
                uint8_t *obj2 = cage + obj_off;
                memcpy(obj2 + 16 + sl * 4u, &sv, 4);
                check_write_barrier(vm, cage, obj_off, sv);
                const uint8_t *nip = ip + OP_LENGTHS[*ip];
                if (__builtin_expect((*nip == OP_PUT_BY_ID8 || *nip == OP_PUT_BY_ID) && nip[1] == obj_r, 0)) {
                    nip = ibex_try_put_add_chain(vm, cage, regs, ics, obj_r, obj_off, icap, new_sh, nip);
                    NEXT_AT(nip);
                }
                memcpy(obj2 + 4, &new_sh, 4);
                NEXT_AT(nip);
            } else if (kind == PIC_ADD_OVERFLOW && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
                if (ibex_try_put_add_overflow(vm, cage, obj_off, obj, icap, sl, aux_u32, vv)) {
                    NEXT_AT(ip + OP_LENGTHS[*ip]);
                }
            } else if (kind == PIC_OWN_SETTER || kind == PIC_PROTO_SETTER) {
                uint64_t sv_fn = ETAG_UNDEFINED;
                if (__builtin_expect(ibex_try_setter_entry(vm, cage, obj, e, &sv_fn), 1)) {
                    slow_callee = sv_fn; slow_this = ov; slow_abuf[0] = vv;
                    slow_ret_ip = ip + OP_LENGTHS[*ip];
                    goto L_call_setter_slow;
                }
            }
        } else if ((meta & 0xffu) == CELL_ARRAY) {
            if (ibex_try_put_arr_len_or_prop(vm, cage, obj_off, obj, ohdr, ics[sh_u8].entries, vv)) {
                NEXT_AT(ip + OP_LENGTHS[*ip]);
            }
        } else if ((meta & 0xffu) == CELL_REGEXP && (meta & FLAG_FROZEN) == 0u) {
            uint32_t rprops; memcpy(&rprops, obj + 24, 4);
            const PicEntry *e = ics[sh_u8].entries;
            if (rprops == 0u && e->shape_id == SYNTH_SHAPE_REGEXP
                && (e->kind_epoch & 0xffu) == PIC_REGEXP_LAST_INDEX) {
                uint32_t sv;
                if (pack_sv_noalloc(vv, &sv)) {
                    memcpy(obj + 20, &sv, 4);
                    check_write_barrier(vm, cage, obj_off, sv);
                    NEXT_AT(ip + OP_LENGTHS[*ip]);
                }
            }
        } else if ((meta & 0xffu) == CELL_PROXY) {
            uint16_t kid = (*ip == OP_PUT_BY_ID8) ? (uint16_t)ip[3] : rd_u16(ip + 3);
            if (kid < vm->num_mod_strings && vm->mod_strings[kid] != 0u) {
                uint8_t op_len = OP_LENGTHS[*ip];
                slow_this = ov; slow_callee = PTAG_STRING | (uint64_t)vm->mod_strings[kid];
                slow_abuf[0] = vv; slow_ret_ip = ip + op_len; slow_argc = op_len;
                goto L_call_proxy_set_slow;
            }
        }
    }
L_put_by_id_slow: {
    int is8 = (*ip == OP_PUT_BY_ID8);
    uint16_t atom = is8 ? (uint16_t)ip[3] : rd_u16(ip + 3);
    uint8_t ic = is8 ? ip[4] : ip[5];
    PREP_SLOW();
    int32_t err = ibex_slow_put_by_id(vm, ov, vv, atom, &ics[ic]);
    cage = vm->cage_base;
    budget = vm->fuel_budget_left;
    if (__builtin_expect(err != 0, 0)) {
        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
        return vm->status;
    }
    NEXT_AT(ip + OP_LENGTHS[*ip]);
} }

L_get_by_idx_body: {
    uint8_t dst = ip[1], obj_r = ip[2];
    uint32_t idx = sh_u32;
    uint64_t ov = regs[obj_r];
    if (__builtin_expect((ov & PTAG_MASK) == PTAG_OBJECT, 1)) {
        uint8_t *obj = cage + (uint32_t)ov;
        uint64_t hdr; memcpy(&hdr, obj, 8);
        uint32_t meta = (uint32_t)hdr, len = (uint32_t)(hdr >> 32);
        if (__builtin_expect(idx < len, 1)) {
            uint32_t kind = meta & 0xffu;
            if (kind == CELL_ARRAY) {
                uint32_t st_off; memcpy(&st_off, obj + 12, 4);
                if (__builtin_expect(st_off != 0u, 1)) {
                    uint8_t *st = cage + st_off;
                    uint32_t st_len; memcpy(&st_len, st + 8, 4);
                    if (__builtin_expect(idx < st_len, 1)) {
                        if ((meta >> 16) == 0u) {
                            double dv; memcpy(&dv, st + 16 + (size_t)idx * 8u, 8);
                            regs[dst] = f64_to_u64(dv);
                            NEXT_AT(sh_next);
                        } else {
                            uint32_t sv; memcpy(&sv, st + 16 + (size_t)idx * 4u, 4);
                            if (__builtin_expect(sv != SV_EMPTY, 1)) {
                                regs[dst] = unpack_sv(cage, sv);
                                NEXT_AT(sh_next);
                            }
                        }
                    }
                }
            } else if (kind == CELL_TYPED_ARRAY) {
                uint64_t tv;
                if (__builtin_expect(inline_ta_get(vm, cage, obj, meta, idx, &tv), 1)) {
                    regs[dst] = tv;
                    NEXT_AT(sh_next);
                }
            }
        } else if ((meta & 0xffu) == CELL_ARRAY && (meta & FLAG_ARRAY_HAS_INDEX_PROPS) == 0u
            && (meta >> 16) <= 2u && vm->array_push_clean_epoch == vm->proto_epoch) {
            uint32_t aproto, aprops;
            memcpy(&aproto, obj + 8, 4); memcpy(&aprops, obj + 16, 4);
            if (aproto == vm->array_proto && aprops == 0u) {
                regs[dst] = ETAG_UNDEFINED;
                NEXT_AT(sh_next);
            }
        }
    } else if ((ov & PTAG_MASK) == PTAG_STRING) {
        const uint8_t *sc = cage + (uint32_t)ov;
        uint32_t smeta; memcpy(&smeta, sc, 4);
        const uint8_t *sdata; uint32_t slen, sbytes;
        if (__builtin_expect(str_raw_view(vm, cage, sc, smeta, &sdata, &slen, &sbytes) && idx < slen, 1)) {
            uint16_t cu;
            if ((smeta & FLAG_TWO_BYTE) == 0u) cu = sdata[idx];
            else memcpy(&cu, sdata + (size_t)idx * 2u, 2);
            if (__builtin_expect(cu < 128u && vm->ascii_chars[cu] != 0u, 1)) {
                regs[dst] = PTAG_STRING | (uint64_t)vm->ascii_chars[cu];
                NEXT_AT(sh_next);
            }
        }
    }
    PREP_SLOW();
    uint64_t r = ibex_slow_get_by_val(vm, ov, f64_to_u64((double)idx));
    CHECK_SLOW_STATUS();
    regs[dst] = r;
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_put_by_idx_body: {
    uint8_t obj_r = ip[1], val_r = ip[2];
    uint32_t idx = sh_u32;
    uint64_t ov = regs[obj_r], vv = regs[val_r];
    if (__builtin_expect((ov & PTAG_MASK) == PTAG_OBJECT, 1)) {
        uint8_t *obj = cage + (uint32_t)ov;
        uint64_t hdr; memcpy(&hdr, obj, 8);
        uint32_t meta = (uint32_t)hdr, len = (uint32_t)(hdr >> 32);
        if (__builtin_expect(idx < len, 1)) {
            uint32_t kind = meta & 0xffu;
            if (kind == CELL_ARRAY && (meta & (FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) == 0u) {
                uint32_t st_off; memcpy(&st_off, obj + 12, 4);
                if (__builtin_expect(st_off != 0u, 1)) {
                    uint16_t ek = (uint16_t)(meta >> 16);
                    if (ek == 0u && vv < FIRST_TAG_BITS) {
                        uint32_t da_len; memcpy(&da_len, cage + st_off + 8, 4);
                        if (idx < da_len) {
                            double dv = u64_to_f64(vv);
                            memcpy(cage + st_off + 16 + (size_t)idx * 8u, &dv, 8);
                            NEXT_AT(sh_next);
                        }
                    } else if (ek == 1u || ek == 2u) {
                        if (__builtin_expect(inline_arr_sv_put_fast(vm, cage, obj, ek, st_off, idx, vv), 1)) {
                            NEXT_AT(sh_next);
                        }
                    }
                }
            } else if (kind == CELL_TYPED_ARRAY) {
                if (__builtin_expect(inline_ta_put(vm, cage, obj, meta, idx, vv), 1)) {
                    NEXT_AT(sh_next);
                }
            }
        } else if (idx == len && (meta & (0xffu | FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) == CELL_ARRAY) {
            if (ibex_try_put_arr_append(vm, cage, (uint32_t)ov, obj, meta, len, vv)) {
                NEXT_AT(sh_next);
            }
        }
    }
    PREP_SLOW();
    int32_t err = ibex_slow_put_by_val(vm, ov, f64_to_u64((double)idx), vv);
    cage = vm->cage_base;
    budget = vm->fuel_budget_left;
    if (__builtin_expect(err != 0, 0)) {
        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
        return vm->status;
    }
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_new_array_body: {
    uint8_t dst = ip[1];
    uint32_t cap = sh_u32;
    if (cap < 4u) cap = 4u;
    uint32_t da_sz = (16u + cap * 8u + 7u) & ~7u;
    uint32_t total_sz = da_sz + 24u;
    if (__builtin_expect(!vm->gc_stress && cap <= 64u && vm->nursery_ptr + total_sz <= vm->nursery_end, 1)) {
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
        if (cap == 4u && (*sh_next == OP_LOAD_STR8 || *sh_next == OP_ARRAY_PUSH)) {
            const uint8_t *after = start_string_array(vm, cage, regs, sh_next, dst);
            if (after) NEXT_AT(after);
        }
#endif
        uint32_t da_off = vm->nursery_ptr;
        uint32_t arr_off = da_off + da_sz;
        vm->nursery_ptr = arr_off + 24u;
        uint8_t *da = cage + da_off;
        uint32_t da_meta = CELL_DOUBLE_ARRAY, zero = 0u;
        memcpy(da, &da_meta, 4); memcpy(da + 4, &cap, 4);
        memcpy(da + 8, &zero, 4); memcpy(da + 12, &zero, 4);
        uint8_t *ar = cage + arr_off;
        uint32_t ar_meta = CELL_ARRAY, aproto = vm->array_proto, esh = vm->empty_shape_id;
        memcpy(ar, &ar_meta, 4); memcpy(ar + 4, &zero, 4);
        memcpy(ar + 8, &aproto, 4); memcpy(ar + 12, &da_off, 4);
        memcpy(ar + 16, &zero, 4); memcpy(ar + 20, &esh, 4);
        regs[dst] = PTAG_OBJECT | (uint64_t)arr_off;
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
        if (*sh_next == OP_GET_BY_ID8)
            sh_next = push_number_fields(cage, ics, regs, sh_next, dst, ar, da, cap);
#endif
        NEXT_AT(sh_next);
    }
    PREP_SLOW();
    uint64_t r = ibex_slow_new_array(vm, cap);
    CHECK_SLOW_STATUS();
    regs[dst] = r;
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_new_array_buf_body: {
    uint8_t dst = ip[1];
    uint16_t tid = (uint16_t)sh_u32;
    uint64_t arr_v;
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
    /* @ref LLP 0032.003#2.3 — give a one-off literal private doubles.
     * Only repeated evaluations can share a read-only integer backing. */
    const ArrTmplEntry *t = &vm->arr_tmpls[tid];
    uint32_t n = t->elem_count;
    LiteralCache *last = &vm->literals;
    if (t->ready == 1u && n >= 4u && n <= 16u && last->arrays && vm->jit_stubs && !vm->gc_stress
            && (uint64_t)vm->nursery_ptr + t->da_bytes + SIZE_ARRAY_CELL <= vm->nursery_end) {
        if (last->template_id != tid || last->module != vm->cur_module_id) {
            last->template_id = tid;
            last->module = vm->cur_module_id;
            last->backing = 0;
        } else {
            uint32_t data = last->backing;
            uint32_t bytes = OFF_SVA_SLOTS + 4u * (n + (n & 1u));
            if (!data || data < vm->nursery_start || (uint64_t)data + bytes > vm->nursery_ptr) {
                data = init_integer_literal(vm, cage, t, bytes);
            }
            if (data) {
                /* ElementsKind::SharedSmis. Every owner has its own length and properties. */
                uint32_t off = vm->nursery_ptr;
                uint32_t cell[] = {CELL_ARRAY | (4u << 16), n, vm->array_proto, data, 0, vm->empty_shape_id};
                memcpy(cage + off, cell, sizeof(cell));
                vm->nursery_ptr = off + SIZE_ARRAY_CELL;
                regs[dst] = PTAG_OBJECT | off;
                NEXT_AT(ip + OP_LENGTHS[*ip]);
            }
        }
    }
#endif
    if (__builtin_expect(inline_new_array_buf_fast(vm, cage, tid, &arr_v), 1)) {
        regs[dst] = arr_v;
        NEXT_AT(ip + OP_LENGTHS[*ip]);
    }
    PREP_SLOW();
    uint64_t r = ibex_slow_new_array_buf(vm, tid);
    CHECK_SLOW_STATUS();
    regs[dst] = r;
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_new_closure_body: {
    uint8_t dst = ip[1];
    uint16_t fn_id = (uint16_t)sh_u32;
    uint8_t nuv = sh_u8;
    uint32_t sz = (24u + (uint32_t)nuv * 4u + 7u) & ~7u;
    if (__builtin_expect(!vm->gc_stress && vm->nursery_ptr + sz <= vm->nursery_end, 1)) {
        uint32_t off = vm->nursery_ptr;
        vm->nursery_ptr = off + sz;
        uint8_t *p = cage + off;
        uint64_t w0 = (uint64_t)(CELL_CLOSURE | ((uint32_t)nuv << 16)) | ((uint64_t)fn_id << 32);
        uint64_t w1 = (uint64_t)vm->function_proto;
        uint64_t w2 = ((uint64_t)vm->cur_module_id) << 32;
        memcpy(p, &w0, 8); memcpy(p + 8, &w1, 8); memcpy(p + 16, &w2, 8);
        /* @ref LLP 0001#31-value-representation-64-bit-register-value-32-bit-heap-smallvalue — initialize consecutive nonallocating captures in a fresh nursery closure. */
        static const uint8_t tags[4] = { STAG_STRING, STAG_BIGINT, STAG_OBJECT, STAG_CELL };
        regs[dst] = PTAG_OBJECT | (uint64_t)off;
        uint32_t *uvs = (uint32_t *)(p + 24);
        uint32_t i = 0;
        for (; i < nuv && *sh_next == OP_SET_CLOSURE_UPVAL &&
               sh_next[1] == dst && sh_next[2] == i; i++) {
            uint64_t v = regs[sh_next[3]];
            if (__builtin_expect(v < PTAG_STRING || (v & STAG_MASK) != 0u, 0)) {
#ifdef IBEX_JIT
                if (!vm->jit_stubs || !pack_sv_noalloc(v, &uvs[i])) break;
#else
                break;
#endif
            } else {
                uvs[i] = (uint32_t)v | tags[(v >> 48) & 3u];
            }
            sh_next += OP_LEN_SET_CLOSURE_UPVAL;
        }
        for (; i < nuv; i++) uvs[i] = SV_UNDEFINED;
        NEXT_AT(sh_next);
    }
    PREP_SLOW();
    uint64_t r = ibex_slow_new_closure(vm, fn_id, nuv);
    CHECK_SLOW_STATUS();
    regs[dst] = r;
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_new_closure1_body: {
    uint8_t dst = ip[1], uv_r = sh_u8;
    uint16_t fn_id = (uint16_t)sh_u32;
    uint32_t sv;
    if (__builtin_expect(!vm->gc_stress && vm->nursery_ptr + 32u <= vm->nursery_end && pack_sv_noalloc(regs[uv_r], &sv), 1)) {
        uint32_t off = vm->nursery_ptr;
        vm->nursery_ptr = off + 32u;
        uint8_t *p = cage + off;
        uint64_t w0 = (uint64_t)(CELL_CLOSURE | (1u << 16)) | ((uint64_t)fn_id << 32);
        uint64_t w1 = (uint64_t)vm->function_proto, w2 = ((uint64_t)vm->cur_module_id) << 32, w3 = (uint64_t)sv;
        memcpy(p, &w0, 8); memcpy(p + 8, &w1, 8);
        memcpy(p + 16, &w2, 8); memcpy(p + 24, &w3, 8);
        regs[dst] = PTAG_OBJECT | (uint64_t)off;
        NEXT_AT(sh_next);
    }
    PREP_SLOW();
    uint64_t r = ibex_slow_new_closure1(vm, fn_id, regs[uv_r]);
    CHECK_SLOW_STATUS();
    regs[dst] = r;
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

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
#else
#define TRY_FIELD_READ(argc_, arg_) ((void)0)
#endif

L_call_prop0_body: {
    uint8_t dst = ip[1];
    uint64_t ov = regs[ip[2]], callee_v = ETAG_UNDEFINED;
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
    /* @ref LLP 0032.004#2.2 — allocate the ordinary iterator on a live method hit. */
    if (cached_map_method(vm, cage, ics[sh_u8].entries, ov) == BID_MAP_KEYS) {
        const uint8_t *next = ibex_open_map_keys(vm, cage, ics, regs, ip, ov);
        if (next) NEXT_AT(next);
    }
#endif
    if (__builtin_expect(!inline_pic_get_obj(vm, cage, ov, &ics[sh_u8], &callee_v), 0)) {
        int is8 = (*ip == OP_CALL_PROP0_8);
        uint16_t atom = is8 ? (uint16_t)ip[3] : rd_u16(ip + 3);
        uint8_t ic = is8 ? ip[4] : ip[5];
        if (!(ics[ic].entries[3].shape_id != 0u && ibex_try_call_prop_mega_get(vm, cage, ov, atom, &callee_v))) {
            PREP_SLOW();
            uint64_t ov_tmp = ov;
            callee_v = ibex_slow_get_prop_for_call(vm, &ov_tmp, atom, &ics[ic]);
            ov = ov_tmp;
            CHECK_SLOW_STATUS();
        }
    }
    uint8_t step_len = OP_LENGTHS[*ip];
    const uint8_t *ret_ip = ip + step_len;
    TRY_CALL_CLOSURE(callee_v, ov, ret_ip, dst, step_len, 0u, 0, {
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

L_call_prop1_body: {
    uint8_t dst = ip[1], a0_r = ip[3];
    uint64_t ov = regs[ip[2]], a0 = regs[a0_r], callee_v = ETAG_UNDEFINED;
#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
    uint64_t map_result;
    if (try_cached_map_lookup(vm, cage, ics[sh_u8].entries, ov, a0, &map_result)) {
        regs[dst] = map_result;
        NEXT_AT(ip + OP_LENGTHS[*ip]);
    }
#endif
    if (__builtin_expect(!inline_pic_get_obj(vm, cage, ov, &ics[sh_u8], &callee_v), 0)) {
        int is8 = (*ip == OP_CALL_PROP1_8);
        uint16_t atom = is8 ? (uint16_t)ip[4] : rd_u16(ip + 4);
        uint8_t ic = is8 ? ip[5] : ip[6];
        if (!(ics[ic].entries[3].shape_id != 0u && ibex_try_call_prop_mega_get(vm, cage, ov, atom, &callee_v))) {
            PREP_SLOW();
            uint64_t ov_tmp = ov;
            callee_v = ibex_slow_get_prop_for_call(vm, &ov_tmp, atom, &ics[ic]);
            ov = ov_tmp;
            CHECK_SLOW_STATUS();
            a0 = regs[a0_r];
        }
    }
    uint8_t step_len = OP_LENGTHS[*ip];
    const uint8_t *ret_ip = ip + step_len;
    TRY_CALL_CLOSURE(callee_v, ov, ret_ip, dst, step_len, 1u, 0, {
        TRY_FIELD_READ(1u, a0);
        new_regs[0] = a0;
    });
    if (__builtin_expect((callee_v & PTAG_MASK) == PTAG_OBJECT, 1)) {
        uint64_t nch; memcpy(&nch, cage + (uint32_t)callee_v, 8);
        if (__builtin_expect(((uint32_t)nch & 0xffu) == CELL_NATIVE_FN, 1)) {
            uint32_t nbid = (uint32_t)(nch >> 32);
#if defined(__aarch64__) && !defined(IBEX_JIT)
            /* @ref LLP 0032.004#2.2 — use the live native and the original argument. */
            if ((nbid == BID_MAP_GET || nbid == BID_MAP_HAS || nbid == BID_SET_HAS) &&
                !rd_u32(cage + (uint32_t)callee_v + OFF_NF_BOUND_CAP) &&
                ibex_try_coll_lookup_fast(vm, cage, ov, &a0, (nbid << 16) | 1u, regs + dst)) NEXT_AT(ret_ip);
#endif
            if (nbid == BID_STRING_CHAR_CODE_AT && (ov & PTAG_MASK) == PTAG_STRING && a0 < FIRST_TAG_BITS) {
                const uint8_t *sc = cage + (uint32_t)ov;
                uint64_t shdr; memcpy(&shdr, sc, 8);
                uint32_t skind = (uint32_t)shdr & (0xffu | FLAG_TWO_BYTE);
                double di = u64_to_f64(a0);
                uint32_t slen = (uint32_t)(shdr >> 32);
                if (__builtin_expect(di >= 0.0 && di < (double)slen, 1)) {
                    uint32_t ii = (uint32_t)di;
                    if (__builtin_expect((double)ii == di, 1)) {
                        if (__builtin_expect(skind == CELL_STRING_INLINE, 1)) {
                            regs[dst] = f64_to_u64((double)sc[16 + ii]);
                            NEXT_AT(ret_ip);
                        } else if (skind == CELL_STRING_EXT) {
                            uint32_t handle, cbytes;
                            memcpy(&handle, sc + OFF_STR_EXT_EPT, 4);
                            memcpy(&cbytes, sc + OFF_STR_EXT_BYTE_LEN, 4);
                            uint8_t *ep; uint32_t elen;
                            if (ept_resolve(vm, handle, EPT_KIND_STRING, &ep, &elen) && ii < cbytes && ii < elen) {
                                regs[dst] = f64_to_u64((double)ep[ii]);
                                NEXT_AT(ret_ip);
                            }
                        }
                    }
                }
            } else if (nbid == BID_ARRAY_PUSH && (ov & PTAG_MASK) == PTAG_OBJECT
                && __builtin_expect(vm->array_push_clean_epoch == vm->proto_epoch, 1)) {
                uint8_t *ar = cage + (uint32_t)ov;
                uint64_t ah; memcpy(&ah, ar, 8);
                uint32_t am = (uint32_t)ah, al = (uint32_t)(ah >> 32), ap, sto;
                memcpy(&ap, ar + 8, 4); memcpy(&sto, ar + 12, 4);
                if (__builtin_expect((am & (0xffu | FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) == CELL_ARRAY
                    && ap == vm->array_proto && sto != 0u, 1)) {
                    uint8_t *st = cage + sto; uint32_t cap; memcpy(&cap, st + 4, 4);
                    if (__builtin_expect(al < cap, 1)) {
                        uint16_t ek = (uint16_t)(am >> 16);
                        if (ek == 1u) {
                            uint32_t sv;
                            if (__builtin_expect(pack_sv_noalloc(a0, &sv), 1)) {
                                memcpy(st + 16 + (size_t)al * 4u, &sv, 4);
                                check_write_barrier(vm, cage, sto, sv);
                                uint32_t nl = al + 1u;
                                memcpy(st + 8, &nl, 4); memcpy(ar + 4, &nl, 4);
                                regs[dst] = f64_to_u64((double)nl); NEXT_AT(ret_ip);
                            }
                        } else if (ek == 0u && a0 < FIRST_TAG_BITS) {
                            double dv = u64_to_f64(a0);
                            memcpy(st + 16 + (size_t)al * 8u, &dv, 8);
                            uint32_t nl = al + 1u;
                            memcpy(st + 8, &nl, 4); memcpy(ar + 4, &nl, 4);
                            regs[dst] = f64_to_u64((double)nl); NEXT_AT(ret_ip);
                        }
                    }
                }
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
#ifdef IBEX_DIRECT_METHOD_CALLS
                int hit = ibex_try_number_to_fixed_fast(vm, cage, ov, &a0, 1u, &result);
#else
                int hit = ibex_try_call_w16_fast(vm, cage, nbid, ov, &a0, 1u, &result);
#endif
                if (hit) {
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
    uint64_t ov = regs[ip[2]], a0 = regs[a0_r], a1 = regs[a1_r], callee_v = ETAG_UNDEFINED;
    if (__builtin_expect(!inline_pic_get_obj(vm, cage, ov, &ics[sh_u8], &callee_v), 0)) {
        int is8 = (*ip == OP_CALL_PROP2_8);
        uint16_t atom = is8 ? (uint16_t)ip[5] : rd_u16(ip + 5);
        uint8_t ic = is8 ? ip[6] : ip[7];
        if (!(ics[ic].entries[3].shape_id != 0u && ibex_try_call_prop_mega_get(vm, cage, ov, atom, &callee_v))) {
            PREP_SLOW();
            uint64_t ov_tmp = ov;
            callee_v = ibex_slow_get_prop_for_call(vm, &ov_tmp, atom, &ics[ic]);
            ov = ov_tmp;
            CHECK_SLOW_STATUS();
            a0 = regs[a0_r]; a1 = regs[a1_r];
        }
    }
    uint8_t step_len = OP_LENGTHS[*ip];
    const uint8_t *ret_ip = ip + step_len;
    TRY_CALL_CLOSURE(callee_v, ov, ret_ip, dst, step_len, 2u, 0, {
        new_regs[0] = a0; new_regs[1] = a1;
        TRY_RECORD_FACTORY(ret_ip);
    });
#undef TRY_RECORD_FACTORY
    if (__builtin_expect((callee_v & PTAG_MASK) == PTAG_OBJECT, 1)) {
        uint64_t nch; memcpy(&nch, cage + (uint32_t)callee_v, 8);
        if (__builtin_expect(((uint32_t)nch & 0xffu) == CELL_NATIVE_FN, 1)) {
            uint32_t nbid = (uint32_t)(nch >> 32);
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

L_iter_next_body: {
    uint8_t dst = ip[1];
    uint64_t iter_v = regs[ip[2]], next_v = regs[ip[3]];
    uint64_t step_v = ETAG_UNDEFINED;
    int fk = ibex_dispatch_iter_next(vm, cage, iter_v, next_v, &step_v);
    if (__builtin_expect(fk == 1, 1)) {
        regs[dst] = step_v;
        NEXT_AT(sh_next);
    } else if (fk == 2) {
        if (sh_rel <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + sh_rel); }
        NEXT_AT(ip + sh_rel);
    }
    uint32_t _tb = budget; int ck = ibex_try_iter_next_closure_fast(vm, cage, fp, sh_next, iter_v, next_v, &_tb, &step_v); budget = _tb;
    cage = vm->cage_base;
    if (ck == 1) {
        regs[dst] = step_v;
        NEXT_AT(sh_next);
    } else if (ck == 2) {
        int32_t r = (*ip == OP_ITER_NEXT8) ? (int8_t)ip[4] : rd_i16(ip + 4);
        if (r <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + r); }
        NEXT_AT(ip + r);
    } else if (ck == 3) {
        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
        return vm->status;
    }
    PREP_SLOW(); vm->fuel_budget_left = budget;
    uint32_t done = ibex_slow_iter_next(vm, iter_v, next_v, &step_v);
    budget = vm->fuel_budget_left; CHECK_SLOW_STATUS();
    if (done) {
        int32_t r = (*ip == OP_ITER_NEXT8) ? (int8_t)ip[4] : rd_i16(ip + 4);
        if (r <= 0 && __builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(ip + r); }
        NEXT_AT(ip + r);
    }
    regs[dst] = step_v;
    NEXT_AT(ip + OP_LENGTHS[*ip]);
}

L_throw_error_body: {
    PREP_SLOW();
    ibex_slow_throw_error(vm, ip[1], sh_u32);
    cage = vm->cage_base;
    budget = vm->fuel_budget_left;
    if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
    return vm->status;
}

#if defined(IBEX_JIT) && defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
L_enter_closure: {
    CallFrame *next = fp + 1;
    if (frame_argc < frame_size) fill_undef_regs(frame_regs, frame_argc, frame_size);
    /* @ref LLP 0032.002#2.4 — an object would miss every primitive route
     * before the first effect. Preserve AOT priority and JIT warmup on eviction. */
    if (__builtin_expect(frame_meta->init_kind == PRIMITIVE_WRITER, 0) &&
        frame_argc == frame_meta->num_params && (frame_regs[0] & PTAG_MASK) == PTAG_OBJECT &&
        !frame_meta->aot_fn && vm->jit_fns && vm->jit_fns[frame_id]) {
        fp = next; regs = frame_regs; ics = frame_meta->ics;
        if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(frame_code); }
        NEXT_AT(frame_code);
    }
    ENTER_CLOSURE_FRAME(frame_meta, frame_id, next, frame_code, frame_regs);
}
#endif

L_store_cell_slow: {
    uint8_t cell_r = ip[1];
    uint32_t sv = pack_sv(vm, fp, &cage, regs[ip[2]]);
    if (__builtin_expect(vm->status != DISPATCH_OK, 0)) { vm->fp = fp; return vm->status; }
    uint32_t cell_off = (uint32_t)regs[cell_r];
    memcpy(cage + cell_off + OFF_UPVAL_VALUE, &sv, 4);
    check_write_barrier(vm, cage, cell_off, sv);
    NEXT_AT(ip + OP_LEN_STORE_CELL);
}
