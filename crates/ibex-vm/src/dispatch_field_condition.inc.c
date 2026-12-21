/* @ref LLP 0001#3.4 — a shape miss re-enters training. If only the
 * value class changed, keep the promoted read and use the real branch. */
#define FIELD_INPUTS \
    uintptr_t *row = dispatch_words(jt, ip); \
    uint32_t sv; \
    if (!edge_field(cage, regs[ip[2]], row, &sv)) goto L_training_read; \
    uint64_t data = row[3]
#define FIELD_PEER uint64_t b = regs[(uint8_t)(data >> 32)]
#define FIELD_NUMERIC \
    if ((sv & STAG_MASK) != STAG_SMI && (sv & STAG_MASK) != STAG_BOXED_DOUBLE) \
        goto L_field_deopt; \
    uint64_t a = unpack_sv(cage, sv)
    L_field_condition_BOOL: {
        FIELD_INPUTS;
        if ((sv & STAG_MASK) != STAG_IMMEDIATE || sv > SV_TRUE) goto L_field_deopt;
        uint64_t a = unpack_sv(cage, sv);
        TAKE_EDGE(data, sv == SV_TRUE);
    }
    L_field_condition_NIL: {
        FIELD_INPUTS;
        uint64_t a = unpack_sv(cage, sv);
        TAKE_EDGE(data, sv == SV_UNDEFINED || sv == SV_NULL);
    }
    L_field_condition_TRUTH: {
        FIELD_INPUTS;
        uint64_t a = unpack_sv(cage, sv);
        TAKE_EDGE(data, inline_truthy(vm, cage, a));
    }
    L_field_condition_NUM: {
        FIELD_INPUTS;
        FIELD_PEER;
        FIELD_NUMERIC;
        TAKE_EDGE(data, u64_to_f64(a) == u64_to_f64(b));
    }
    L_field_condition_STR: {
        FIELD_INPUTS;
        FIELD_PEER;
        if ((sv & STAG_MASK) != STAG_STRING) goto L_field_deopt;
        uint64_t a = unpack_sv(cage, sv);
        TAKE_EDGE(data, a == b || ((b & PTAG_MASK) == PTAG_STRING && dispatch_str_strict_eq(vm, cage, a, b)));
    }
    L_field_condition_WORD: {
        FIELD_INPUTS;
        FIELD_PEER;
        uint64_t a = unpack_sv(cage, sv);
        if (!identity_word(a)) goto L_field_deopt;
        TAKE_EDGE(data, a == b);
    }
    L_field_condition_INT8: {
        FIELD_INPUTS;
        FIELD_NUMERIC;
        TAKE_EDGE(data, u64_to_f64(a) == (double)(int8_t)(data >> 32));
    }
#define FIELD_ORDER(name_, op_) \
    L_field_condition_##name_: { \
        FIELD_INPUTS; \
        FIELD_PEER; \
        if (b >= FIRST_TAG_BITS) goto L_field_deopt; \
        FIELD_NUMERIC; \
        TAKE_EDGE(data, u64_to_f64(a) op_ u64_to_f64(b)); \
    }
    FIELD_ORDER(LOWER, <)
    FIELD_ORDER(GREATER, >)
    FIELD_ORDER(LE, <=)
    FIELD_ORDER(GE, >=)
#undef FIELD_ORDER
#undef FIELD_INPUTS
#undef FIELD_PEER
#undef FIELD_NUMERIC
#undef NEXT_ARM
#undef TAKE_EDGE
    L_field_deopt:
        *dispatch_words(jt, ip) = (uintptr_t)&&L_promoted_read;
        goto L_promoted_read;
