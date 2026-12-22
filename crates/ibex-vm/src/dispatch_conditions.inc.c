/* @ref LLP 0001#3.4 — the direct handler observes a site once. Each
 * successful guard publishes the same value as the separate opcodes.
 * Every miss restores the original handler before repeating the site. */
#ifdef IBEX_DIRECT_DISPATCH
#define BRANCH_SITE(op_) goto L_pred_observe; L_pred_plain_##op_:
#define PRODUCER_SITE(op_) goto L_train_edge; L_edge_plain_##op_:
#define NEXT_ARM(data_, yes_) do { \
    if (yes_) NEXT_AT(ip + (uint16_t)((data_) >> 16)); \
    NEXT_AT(ip + (uint16_t)(data_)); \
} while (0)
#define TAKE_EDGE(data_, yes_) do { \
    regs[ip[1]] = a; \
    NEXT_ARM(data_, yes_); \
} while (0)

#define EDGE_PLAIN(op_) [OP_##op_] = &&L_edge_plain_##op_
    static void *const edge_plain[256] = {
        EDGE_PLAIN(LOAD_ZERO), EDGE_PLAIN(LOAD_ONE), EDGE_PLAIN(LOAD_I8),
        EDGE_PLAIN(LOAD_I16), EDGE_PLAIN(LOAD_UNDEF), EDGE_PLAIN(LOAD_NULL),
        EDGE_PLAIN(LOAD_TRUE), EDGE_PLAIN(LOAD_FALSE), EDGE_PLAIN(GET_LENGTH),
        EDGE_PLAIN(MOV), EDGE_PLAIN(LOAD_CELL),
    };
#undef EDGE_PLAIN
    L_train_edge: {
#define EDGE_ACTION(op_) [EDGE_##op_] = &&L_edge_##op_
        static void *const edge_action[EDGE_COUNT] = {
            EDGE_ACTION(UNDEF), EDGE_ACTION(NULL), EDGE_ACTION(TRUE), EDGE_ACTION(FALSE),
            EDGE_ACTION(NUM_EQ), EDGE_ACTION(NUM_LT), EDGE_ACTION(NUM_GT),
            EDGE_ACTION(NUM_LE), EDGE_ACTION(NUM_GE), EDGE_ACTION(LEN_EQ),
            EDGE_ACTION(LEN_LT), EDGE_ACTION(LEN_GT), EDGE_ACTION(LEN_LE),
            EDGE_ACTION(LEN_GE), EDGE_ACTION(MOV_TRUTH), EDGE_ACTION(MOV_NIL),
            EDGE_ACTION(CELL_TRUTH), EDGE_ACTION(CELL_NIL),
        };
#undef EDGE_ACTION
        uintptr_t *row = dispatch_words(jt, ip);
        if (*ip == OP_GET_LENGTH) {
            static void *const cursors[CURSOR_COUNT] = {
                NULL, &&L_cursor_read, &&L_cursor_step, &&L_cursor_ref, &&L_cursor_ref_step
            };
            enum CursorKind kind = select_cursor(vm->funcs + fp->fn_id, cage, ip, regs, row);
            if (kind != CURSOR_PLAIN) {
                *row = (uintptr_t)cursors[kind];
                goto *cursors[kind];
            }
        }
        unsigned role = train_edge(ip, row);
        void *action = edge_action[role];
        /* @ref LLP 0001#3.4 — an existing fused condition takes
         * precedence. A lone read can still learn its live value class. */
        if (!action && *ip == OP_GET_LENGTH) {
            uint64_t v = regs[ip[2]];
            if ((v & PTAG_MASK) == PTAG_STRING) action = &&L_string_length;
            if ((v & PTAG_MASK) == PTAG_OBJECT && cage[(uint32_t)v] == CELL_ARRAY)
                action = &&L_array_length;
        }
        if (!action && *ip == OP_LOAD_CELL) {
            uint32_t sv = rd_u32(cage + (uint32_t)regs[ip[2]] + OFF_UPVAL_VALUE);
            switch (sv & STAG_MASK) {
            case STAG_SMI: action = &&L_cell_SMI; break;
            case STAG_OBJECT: action = &&L_cell_OBJECT; break;
            case STAG_STRING: action = &&L_cell_STRING; break;
            case STAG_BOXED_DOUBLE: action = &&L_cell_BOXED_DOUBLE; break;
            default: break;
            }
        }
        if (!action) action = edge_plain[*ip];
        *row = (uintptr_t)action;
        goto *action;
    }
#define CURSOR_ACTION(name_, step_, ref_, mixed_) \
    L_cursor_##name_: { \
        const uint8_t *next = cursor_next(cage, ip, regs, dispatch_words(jt, ip), \
                                          step_, ref_, &&L_cursor_##mixed_); \
        if (!next) goto L_edge_deopt; \
        NEXT_AT(next); \
    }
    CURSOR_ACTION(read, 0, 0, read)
    CURSOR_ACTION(step, 1, 0, step)
    CURSOR_ACTION(ref, 0, 1, read)
    CURSOR_ACTION(ref_step, 1, 1, step)
#undef CURSOR_ACTION
    L_string_length: {
        uint64_t value = regs[ip[2]];
        if ((value & PTAG_MASK) != PTAG_STRING) goto L_edge_deopt;
        regs[ip[1]] = f64_to_u64((double)rd_u32(cage + (uint32_t)value + 4));
        NEXT_AT(ip + OP_LEN_GET_LENGTH);
    }
    L_array_length: {
        uint64_t value = regs[ip[2]];
        if ((value & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)value] != CELL_ARRAY)
            goto L_edge_deopt;
        regs[ip[1]] = f64_to_u64((double)rd_u32(cage + (uint32_t)value + 4));
        NEXT_AT(ip + OP_LEN_GET_LENGTH);
    }
#define CELL_LOAD(tag_, value_) \
    L_cell_##tag_: { \
        uint32_t sv = rd_u32(cage + (uint32_t)regs[ip[2]] + OFF_UPVAL_VALUE); \
        if ((sv & STAG_MASK) != STAG_##tag_) goto L_edge_deopt; \
        regs[ip[1]] = (value_); \
        NEXT_AT(ip + OP_LEN_LOAD_CELL); \
    }
    CELL_LOAD(SMI, f64_to_u64((double)((int32_t)sv >> 3)))
    CELL_LOAD(OBJECT, PTAG_OBJECT | sv)
    CELL_LOAD(STRING, (PTAG_STRING | STAG_STRING) ^ sv)
    CELL_LOAD(BOXED_DOUBLE, unpack_sv(cage, sv))
#undef CELL_LOAD
    L_edge_deopt: {
        void *entry = edge_plain[*ip];
        *dispatch_words(jt, ip) = (uintptr_t)entry;
        goto *entry;
    }

#define EDGE_INPUTS \
    uintptr_t data = dispatch_words(jt, ip)[1]; \
    uint64_t b = regs[(uint8_t)(data >> 48)]
#define EDGE_TAG(name_, tag_) \
    L_edge_##name_: { \
        EDGE_INPUTS; \
        uint64_t a = tag_; \
        TAKE_EDGE(data, a == b); \
    }
    EDGE_TAG(UNDEF, ETAG_UNDEFINED)
    EDGE_TAG(NULL, ETAG_NULL)
    EDGE_TAG(TRUE, ETAG_TRUE)
    EDGE_TAG(FALSE, ETAG_FALSE)
#undef EDGE_TAG

/* Strict numeric equality is false against any tagged value. Ordered
 * tests must fall back before an observable ToPrimitive conversion. */
#define EDGE_NUMBER(name_, op_, order_) \
    L_edge_NUM_##name_: { \
        EDGE_INPUTS; \
        if ((order_) && __builtin_expect(b >= FIRST_TAG_BITS, 0)) goto L_edge_deopt; \
        double n = (double)(int16_t)(data >> 32); \
        uint64_t a = f64_to_u64(n); \
        TAKE_EDGE(data, n op_ u64_to_f64(b)); \
    }
#define EDGE_LENGTH(name_, op_, order_) \
    L_edge_LEN_##name_: { \
        EDGE_INPUTS; \
        if ((order_) && __builtin_expect(b >= FIRST_TAG_BITS, 0)) goto L_edge_deopt; \
        uint64_t v = regs[ip[2]]; \
        if ((v & PTAG_MASK) != PTAG_OBJECT) goto L_edge_deopt; \
        const uint8_t *base = cage + (uint32_t)v; \
        if (base[0] != CELL_ARRAY) goto L_edge_deopt; \
        double n = (double)rd_u32(base + 4); \
        uint64_t a = f64_to_u64(n); \
        TAKE_EDGE(data, n op_ u64_to_f64(b)); \
    }
#define EDGE_ORDERS(handler_) \
    handler_(EQ, ==, 0) \
    handler_(LT, <, 1) \
    handler_(GT, >, 1) \
    handler_(LE, <=, 1) \
    handler_(GE, >=, 1)
    EDGE_ORDERS(EDGE_NUMBER)
    EDGE_ORDERS(EDGE_LENGTH)
#undef EDGE_INPUTS
#undef EDGE_ORDERS
#undef EDGE_LENGTH
#undef EDGE_NUMBER

#define EDGE_VALUE(source_, cell_, test_, yes_) \
    L_edge_##source_##_##test_: { \
        uintptr_t data = dispatch_words(jt, ip)[1]; \
        uint64_t a = regs[ip[2]]; \
        if (cell_) a = unpack_sv(cage, rd_u32(cage + (uint32_t)a + OFF_UPVAL_VALUE)); \
        TAKE_EDGE(data, yes_); \
    }
    EDGE_VALUE(MOV, 0, TRUTH, inline_truthy(vm, cage, a))
    EDGE_VALUE(MOV, 0, NIL, a == ETAG_UNDEFINED || a == ETAG_NULL)
    EDGE_VALUE(CELL, 1, TRUTH, inline_truthy(vm, cage, a))
    EDGE_VALUE(CELL, 1, NIL, a == ETAG_UNDEFINED || a == ETAG_NULL)
#undef EDGE_VALUE

#define PLAIN_PRED(op_) [OP_##op_] = &&L_pred_plain_##op_
    static void *const pred_plain[256] = {
        PLAIN_PRED(JTRUE), PLAIN_PRED(JTRUE8), PLAIN_PRED(JFALSE), PLAIN_PRED(JFALSE8),
        PLAIN_PRED(JSTRICT_EQ_I8), PLAIN_PRED(JSTRICT_EQ_I8_8),
        PLAIN_PRED(JSTRICT_NEQ_I8), PLAIN_PRED(JSTRICT_NEQ_I8_8),
        PLAIN_PRED(JLESS), [OP_JLESS_N] = &&L_pred_plain_JLESS,
        PLAIN_PRED(JLESS8), [OP_JLESS_N8] = &&L_pred_plain_JLESS8,
        PLAIN_PRED(JLE_N), PLAIN_PRED(JLE_N8),
        PLAIN_PRED(JSTRICT_EQ), PLAIN_PRED(JSTRICT_EQ8),
        PLAIN_PRED(JSTRICT_NEQ), PLAIN_PRED(JSTRICT_NEQ8),
        PLAIN_PRED(STRICT_EQ), PLAIN_PRED(STRICT_NEQ), PLAIN_PRED(EQ), PLAIN_PRED(NEQ),
        PLAIN_PRED(LT), PLAIN_PRED(LE), PLAIN_PRED(GT), PLAIN_PRED(GE),
    };
#undef PLAIN_PRED
    L_pred_observe: {
#define PRED_ACTION(kind_) [PRED_##kind_] = &&L_pred_##kind_
        static void *const choices[PRED_COUNT] = {
            PRED_ACTION(IMMEDIATE), PRED_ACTION(NUMBER), PRED_ACTION(OBJECT), PRED_ACTION(TEXT),
            PRED_ACTION(INT8), PRED_ACTION(LOWER), PRED_ACTION(UPPER),
            PRED_ACTION(STRICT_NUM_L), PRED_ACTION(STRICT_WORD_L),
            PRED_ACTION(STRICT_NUM_R), PRED_ACTION(STRICT_WORD_R), PRED_ACTION(STRICT_TEXT),
            PRED_ACTION(CHK_NUM_L), PRED_ACTION(CHK_WORD_L),
            PRED_ACTION(CHK_NUM_R), PRED_ACTION(CHK_WORD_R), PRED_ACTION(CHK_TEXT),
            PRED_ACTION(LOOSE_NUM), PRED_ACTION(LOOSE_TEXT),
            PRED_ACTION(CMP_LT), PRED_ACTION(CMP_LE), PRED_ACTION(CMP_GT), PRED_ACTION(CMP_GE),
        };
#undef PRED_ACTION
        uintptr_t *row = dispatch_words(jt, ip);
        unsigned role = predicate_plan(ip, regs, row);
        void *hot = choices[role];
#ifndef __ANDROID__
        /* The shortest forms carry both destinations in the verified
         * instruction. Use them only when skipping forward jumps does not
         * change either arm. Compare both successors so the narrow path
         * preserves the observed branch direction. */
        if (role == PRED_IMMEDIATE || role == PRED_INT8) {
            unsigned width = role == PRED_IMMEDIATE ? 3 : 4;
            if (OP_LENGTHS[*ip] == width) {
                unsigned other = ip[width - 1];
                if (row[1] == width && row[2] == other)
                    hot = role == PRED_IMMEDIATE ? &&L_imm_true : &&L_i8_true;
                else if (row[2] == width && row[1] == other)
                    hot = role == PRED_IMMEDIATE ? &&L_imm_false : &&L_i8_false;
            }
        }
#endif
#ifdef IBEX_FAST_NUMERIC_STEPS
        if (!hot) {
            unsigned span = integer_repeat_span(ip);
            if (span) {
                row[1] = span;
                row[2] = 0;
                hot = &&L_repeat_lt;
            }
        }
#endif
        if (!hot) hot = pred_plain[*ip];
        *row = (uintptr_t)hot;
        goto *hot;
    }
#ifdef IBEX_FAST_NUMERIC_STEPS
    /* @ref LLP 0001#8 — pay the first taken edge exactly as JLess
     * does. A false test carries no charge, including on loop exit. */
    L_repeat_lt: {
        uint64_t a = regs[ip[1]], b = regs[ip[2]];
        if (!numeric_pair(a, b) || vm->gc_stress) goto *pred_plain[*ip];
        if (!(u64_to_f64(a) < u64_to_f64(b))) NEXT_AT(ip + OP_LENGTHS[*ip]);
        uintptr_t *row = dispatch_words(jt, ip);
        if (row[2] && --row[2]) goto *pred_plain[*ip];
        const uint8_t *start = ip - row[1];
        if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(start); }
        uint32_t work = budget;
        uintptr_t miss = 0;
        uint8_t retries;
        const uint8_t *next = run_integer_loop(vm, cage, regs, start, ip, &work, &miss, &retries);
        /* A one-lap completion returns the false test without spending
         * another tick. Only immutable bytecode can retire this handler. */
        if (miss && next != ip) {
            if (retries) row[2] = retries;
            else *row = (uintptr_t)pred_plain[*ip];
        }
        budget = work;
        NEXT_AT(next);
    }
#endif
    L_pred_miss: {
        void *next = pred_plain[*ip];
        *dispatch_words(jt, ip) = (uintptr_t)next;
        goto *next;
    }
#define PRED_ARM(yes_) do { \
    if (yes_) NEXT_AT(ip + row[2]); \
    NEXT_AT(ip + row[1]); \
} while (0)
#define IMMEDIATE_GUARD (a - FIRST_TAG_BITS <= ETAG_TRUE - FIRST_TAG_BITS)
#define IMMEDIATE_TRUTH ((a & ~ETAG_MASK) != 0)
#define INT8_MATCH strict_eq_i8(a, (int8_t)ip[2])
#define PRED_UNARY(name_, guard_, yes_) \
    L_pred_##name_: { \
        uint64_t a = regs[ip[1]]; \
        if (__builtin_expect(!(guard_), 0)) goto L_pred_miss; \
        uintptr_t *row = dispatch_words(jt, ip); \
        PRED_ARM(yes_); \
    }
    PRED_UNARY(IMMEDIATE, IMMEDIATE_GUARD, IMMEDIATE_TRUTH)
    PRED_UNARY(NUMBER, a < FIRST_TAG_BITS, u64_to_f64(a) != 0. && u64_to_f64(a) == u64_to_f64(a))
    PRED_UNARY(OBJECT, a >= PTAG_OBJECT, 1)
    PRED_UNARY(TEXT, (a & PTAG_MASK) == PTAG_STRING, rd_u32(cage + (uint32_t)a + 4) != 0)
    PRED_UNARY(INT8, 1, INT8_MATCH)
#undef PRED_UNARY

/* A stored comparison uses operands 2 and 3 and must leave its exact
 * boolean visible, including when that boolean aliases an input. */
#define PRED_BINARY(name_, store_, invert_, guard_, expr_) \
    L_pred_##name_: { \
        uint64_t a = regs[ip[1 + (store_)]]; \
        uint64_t b = regs[ip[2 + (store_)]]; \
        if (__builtin_expect(!(guard_), 0)) goto L_pred_miss; \
        int yes = (expr_); \
        uintptr_t *row = dispatch_words(jt, ip); \
        if (store_) regs[ip[1]] = ETAG_BOOL | (uint64_t)(yes ^ ((invert_) ? row[3] : 0)); \
        PRED_ARM(yes); \
    }
#define ORDERED (!__builtin_isunordered(u64_to_f64(a), u64_to_f64(b)))
#define TWO_STRINGS (((a & PTAG_MASK) == PTAG_STRING) & ((b & PTAG_MASK) == PTAG_STRING))
#define SAME_TEXT (a == b || dispatch_str_strict_eq(vm, cage, a, b))
#define SAME_NUMBER (u64_to_f64(a) == u64_to_f64(b))
    PRED_BINARY(LOWER, 0, 0, ORDERED, u64_to_f64(a) < u64_to_f64(b))
    PRED_BINARY(UPPER, 0, 0, ORDERED, u64_to_f64(a) <= u64_to_f64(b))
#define STRICT_GROUP(prefix_, store_) \
    PRED_BINARY(prefix_##NUM_L, store_, store_, a < FIRST_TAG_BITS, SAME_NUMBER) \
    PRED_BINARY(prefix_##WORD_L, store_, store_, identity_word(a), a == b) \
    PRED_BINARY(prefix_##NUM_R, store_, store_, b < FIRST_TAG_BITS, SAME_NUMBER) \
    PRED_BINARY(prefix_##WORD_R, store_, store_, identity_word(b), a == b) \
    PRED_BINARY(prefix_##TEXT, store_, store_, TWO_STRINGS, SAME_TEXT)
    STRICT_GROUP(STRICT_, 0)
    STRICT_GROUP(CHK_, 1)
    PRED_BINARY(LOOSE_NUM, 1, 1, ORDERED, SAME_NUMBER)
    PRED_BINARY(LOOSE_TEXT, 1, 1, TWO_STRINGS, SAME_TEXT)
    PRED_BINARY(CMP_LT, 1, 0, ORDERED, u64_to_f64(a) < u64_to_f64(b))
    PRED_BINARY(CMP_LE, 1, 0, ORDERED, u64_to_f64(a) <= u64_to_f64(b))
    PRED_BINARY(CMP_GT, 1, 0, ORDERED, u64_to_f64(a) > u64_to_f64(b))
    PRED_BINARY(CMP_GE, 1, 0, ORDERED, u64_to_f64(a) >= u64_to_f64(b))
#ifndef __ANDROID__
#define FAST_BRANCH(name_, guard_, expr_, sense_, size_) \
    L_##name_: { \
        uint64_t a = regs[ip[1]]; \
        if (__builtin_expect(!(guard_), 0)) goto L_pred_miss; \
        if (!!(expr_) != sense_) NEXT_AT(ip + (size_)); \
        NEXT_AT(ip + ip[(size_) - 1]); \
    }
    FAST_BRANCH(imm_true, IMMEDIATE_GUARD, IMMEDIATE_TRUTH, 1, 3)
    FAST_BRANCH(i8_true, 1, INT8_MATCH, 1, 4)
    FAST_BRANCH(imm_false, IMMEDIATE_GUARD, IMMEDIATE_TRUTH, 0, 3)
    FAST_BRANCH(i8_false, 1, INT8_MATCH, 0, 4)
#undef FAST_BRANCH
#endif
#undef IMMEDIATE_GUARD
#undef IMMEDIATE_TRUTH
#undef INT8_MATCH
#undef STRICT_GROUP
#undef SAME_NUMBER
#undef SAME_TEXT
#undef TWO_STRINGS
#undef ORDERED
#undef PRED_BINARY
#undef PRED_ARM
#else
#define BRANCH_SITE(op_)
#define PRODUCER_SITE(op_)
#endif
