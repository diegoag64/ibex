/* @ref LLP 0001#3.4 — direct dispatch only. Every miss repeats the
 * original opcode. Training and failed attempts have no guest effects. */
    L_literal_only: {
        uint32_t off = vm->mod_strings[ip[2]];
        if (!off) goto L_load_str8;
        regs[ip[1]] = PTAG_STRING | off;
        NEXT_AT(ip + OP_LEN_LOAD_STR8);
    }

    /* @ref LLP 0001#3.3 — a global is one ordinary object per realm.
     * A map never crosses a reset. The shape identifies the slot. Neither
     * the global's address nor the storage or slot value is retained. */
    L_global_inline: {
        const uint8_t *g = cage + vm->global_obj;
        uint64_t key = dispatch_words(jt, ip)[1];
        if ((uint32_t)key != rd_u32(g + 4)) goto L_global_miss;
        uint32_t slot = key >> 32;
        if (slot >= (rd_u32(g) >> 16)) goto L_global_miss;
        uint32_t sv = rd_u32(g + 16 + (size_t)slot * 4);
        if ((sv & STAG_MASK) != STAG_OBJECT) goto L_global_miss;
        regs[ip[1]] = PTAG_OBJECT | sv;
        NEXT_AT(ip + OP_LEN_GET_GLOBAL_BY_ID8);
    }
    L_global_overflow: {
        const uint8_t *g = cage + vm->global_obj;
        uint64_t key = dispatch_words(jt, ip)[1];
        if ((uint32_t)key != rd_u32(g + 4)) goto L_global_miss;
        uint32_t slot = key >> 32;
        uint32_t storage = rd_u32(g + 8);
        if (!storage) goto L_global_miss;
        const uint8_t *values = cage + storage;
        if (slot >= rd_u32(values + 8)) goto L_global_miss;
        uint32_t sv = rd_u32(values + 16 + (size_t)slot * 4);
        if ((sv & STAG_MASK) != STAG_OBJECT) goto L_global_miss;
        regs[ip[1]] = PTAG_OBJECT | sv;
        NEXT_AT(ip + OP_LEN_GET_GLOBAL_BY_ID8);
    }
    L_global_miss:
        *dispatch_words(jt, ip) = (uintptr_t)&&L_get_global_by_id8;
        goto L_get_global_by_id8;

    /* @ref LLP 0007.019#2.5 — a method lookup must resolve the same
     * unbound native on every execution. The probe reads only live data.
     * A getter, proxy or user conversion must run exactly once. */
#define CHECK_METHOD(op_, bid_) \
        Arm64Method live = arm64_method(vm, cage, receiver, ics + ip[OP_LEN_##op_ - 1]); \
        if ((uint8_t)live.header != CELL_NATIVE_FN || live.header >> 32 != (bid_) || \
            rd_u32(cage + (uint32_t)live.callee + OFF_NF_BOUND_CAP)) goto L_native_miss
#define CHECK_FUNCTION(bid_) \
        if (!plain_native(cage, regs[ip[2]], (bid_))) goto L_native_miss
#define ARGS_CALL1(bid_) \
        CHECK_FUNCTION(bid_); \
        uint64_t a = regs[ip[3]]
#define ARGS_CALL_THIS1(bid_) \
        uint64_t receiver = regs[ip[3]]; (void)receiver; \
        CHECK_FUNCTION(bid_); \
        uint64_t a = regs[ip[4]]
#define ARGS_CALL_THIS2(bid_) \
        ARGS_CALL_THIS1(bid_); \
        uint64_t b = regs[ip[5]]
#define ARGS_CALL_PROP1_8(bid_) \
        uint64_t receiver = regs[ip[2]]; \
        CHECK_METHOD(CALL_PROP1_8, bid_); \
        uint64_t a = regs[ip[3]]
#define ARGS_CALL_PROP2_8(bid_) \
        uint64_t receiver = regs[ip[2]]; \
        CHECK_METHOD(CALL_PROP2_8, bid_); \
        uint64_t a = regs[ip[3]], b = regs[ip[4]]

#define TRY_UNARY(bid_) inline_unary_math(bid_, a, &out)
#define TRY_ARRAY(bid_) inline_try_array_is_array(vm, cage, a, &out)
#define TRY_UNIT(bid_) inline_string_unit(vm, cage, receiver, bid_, a, &out)
#define TRY_MIN_MAX(bid_) inline_min_max(bid_, a, b, &out)
#define TRY_IMUL(bid_) inline_imul(a, b, &out)
#define NATIVE_ACTION(op_, id_, kind_) \
    L_action_##op_##_##id_: { \
        ARGS_##op_(BID_##id_); \
        uint64_t out; \
        if (!TRY_##kind_(BID_##id_)) goto L_native_miss; \
        regs[ip[1]] = out; \
        NEXT_AT(ip + OP_LEN_##op_); \
    }
    FOREACH_NATIVE_ACTION(NATIVE_ACTION)
#undef NATIVE_ACTION
#undef TRY_IMUL
#undef TRY_MIN_MAX
#undef TRY_UNIT
#undef TRY_ARRAY
#undef TRY_UNARY
#undef ARGS_CALL_PROP2_8
#undef ARGS_CALL_PROP1_8
#undef ARGS_CALL_THIS2
#undef ARGS_CALL_THIS1
#undef ARGS_CALL1
#undef CHECK_FUNCTION
#undef CHECK_METHOD

    L_native_miss:
        *dispatch_words(jt, ip) = (uintptr_t)targets[*ip];
        goto *targets[*ip];

    L_observe:
        if (*ip == OP_LOAD_STR8) {
            /* A literal used by a following string test keeps the existing
             * fused comparison and switch-case handling. */
            const uint8_t *p = ip + OP_LEN_LOAD_STR8;
            void *action = targets[*ip];
            if ((*p != OP_JSTRICT_EQ8 && *p != OP_JSTRICT_NEQ8 && *p != OP_JSTRICT_EQ) ||
                p[2] != ip[1]) action = &&L_literal_only;
            *dispatch_words(jt, ip) = (uintptr_t)action;
            goto *action;
        }
        if (*ip == OP_GET_GLOBAL_BY_ID8) {
            uintptr_t *words = dispatch_words(jt, ip);
            void *action = targets[*ip];
            const PicEntry *e = ics[ip[3]].entries;
            if (!e->shape_id && words[1] != 1u) {
                words[1] = 1u;
                goto L_get_global_by_id8;
            }
            if (e->shape_id) {
                uint32_t kind = e->kind_epoch & 0xffu;
                if (kind == PIC_OWN_INLINE || kind == PIC_OWN_OVERFLOW) {
                    words[1] = ((uint64_t)e->slot << 32) | e->shape_id;
                    action = kind == PIC_OWN_INLINE ? &&L_global_inline : &&L_global_overflow;
                }
            }
            *words = (uintptr_t)action;
            goto *action;
        }
        observe_call(vm, ip, regs, cage, ics, jt, targets, records, native_actions);
        goto *targets[*ip];
