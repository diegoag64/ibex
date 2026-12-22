/* @ref LLP 0001#8 — enter after charging one taken backedge.
 * No safepoint or user call is possible here. Leave one tick for the
 * generic dispatcher, even on the last iteration of a successful loop.
 * The caller commits the precise prefix and retries the unconsumed op. */
static __attribute__((noinline)) const uint8_t *INTEGER_EXECUTE(
    IntegerLoop *loop, const uint8_t *start, const uint8_t *end, uint32_t *budget
) {
    int64_t *values = loop->values;
    uint32_t remaining = *budget;
    const uint8_t *p = start;
#define INT_SLOT_LABEL(name, expr) [OP_##name] = &&integer_##name,
    static void *const targets[256] = {
        INT_CONSTANTS(INT_SLOT_LABEL)
        INT_UNARY(INT_SLOT_LABEL)
        INT_ADD_DELTA(INT_SLOT_LABEL)
        INT_BITS(INT_SLOT_LABEL)
        INT_SUMS(INT_SLOT_LABEL)
        INT_COMPARE(INT_SLOT_LABEL)
        INT_BRANCH8(INT_SLOT_LABEL)
        INT_BRANCH(INT_SLOT_LABEL)
        INT_IF(INT_SLOT_LABEL)
        [OP_LOAD_CELL] = &&integer_MOV,
        [OP_GET_BY_VAL] = &&read_element,
        [OP_PUT_BY_VAL] = &&write_element,
        [OP_NEG] = &&negate,
        [OP_MUL] = &&multiply,
        [OP_MUL_N] = &&multiply,
        [OP_MOD] = &&remainder,
        [INT_REPEAT_LT] = &&repeat_lt,
        [OP_JMP8] = &&jump,
        [OP_JMP] = &&jump,
        [INT_LEFT_MERGE] = &&integer_left_merge,
        [INT_RIGHT_MERGE] = &&integer_right_merge,
        [INT_SHIFT_PAIR] = &&integer_shift_pair,
        [INT_SUM_SHIFT] = &&integer_sum_shift,
        [INT_MOV_TRIPLE] = &&integer_mov_triple,
        [INT_ONE_ADD] = &&integer_load_add,
        [INT_LOAD_ADD] = &&integer_load_add,
        [INT_CELL_SHIFT] = &&integer_cell_shift,
        [INT_AND_XOR] = &&integer_and_xor,
        [INT_DELTA_MASK] = &&integer_delta_mask,
        [INT_ELEMENT_U8] = &&integer_read_u8,
        [INT_ELEMENT_S8] = &&integer_read_s8,
        [INT_ELEMENT_U16] = &&integer_read_u16,
        [INT_ELEMENT_S16] = &&integer_read_s16,
        [INT_ELEMENT_U32] = &&integer_read_u32,
        [INT_ELEMENT_S32] = &&integer_read_s32,
        [INT_WRITE_8] = &&integer_write_8,
        [INT_WRITE_16] = &&integer_write_16,
        [INT_WRITE_32] = &&integer_write_32,
    };
#undef INT_SLOT_LABEL
#define INT_DST values[p[1]]
#define INT_A values[p[2]]
#define INT_B values[p[3]]
#ifdef INTEGER_THREADED
    /* Install static labels only for the checked path and its backedge.
     * This includes all entries into groups, even when normally skipped.
     * Publish the span last. Operands and control flow stay in the
     * original bytecode, the temporary selectors die on return. */
    if (loop->steps) {
        unsigned span = (unsigned)(end - start);
        for (unsigned j = 0; j <= loop->steps; ++j) {
            unsigned off = j == loop->steps ? span : loop->offsets[j];
            void *label = targets[loop->cache[off]];
            if (!label) return start;
            loop->threaded[off] = label;
        }
        loop->plan->span = span;
    }
    uintptr_t bias = (uintptr_t)loop->threaded - sizeof(void *) * (uintptr_t)start;
#define INT_DISPATCH() goto **(void **)(bias + sizeof(void *) * (uintptr_t)p)
#define INT_ONE_LITERAL OP_LOAD_ONE
#else
#define INT_DISPATCH() goto *targets[*p]
#define INT_ONE_LITERAL INT_ONE_ADD
#endif
#define INT_STEP(size) do { p += (size); INT_DISPATCH(); } while (0)
#define INT_SET(op, expr) integer_##op: { INT_DST = (expr); INT_STEP(OP_LEN_##op); }
#define INT_TEST(op, expr) INT_SET(op, INT_BOOLEAN + (expr))
#define INT_CHECKED(op, expr) integer_##op: { \
        int64_t value_ = (expr); \
        if (!INT_EXACT(value_)) goto done; \
        INT_DST = value_; \
        INT_STEP(OP_LEN_##op); \
    }
#define INT_FORK(op, expr) integer_##op: { \
        int offset_ = (expr) ? p[3] : integer_join(p, end); \
        if (!offset_) goto done; \
        INT_STEP(offset_); \
    }
#define INT_LONG(op, expr) integer_##op: { \
        if (!(expr)) goto done; \
        INT_STEP(rd_i16(p + 3)); \
    }
#define INT_BOOLEAN_JUMP(op, expr) integer_##op: { \
        if (!(expr)) goto done; \
        INT_STEP(OP_LEN_##op == OP_LEN_JTRUE8 ? p[2] : rd_i16(p + 2)); \
    }
    INT_DISPATCH();
    INT_CONSTANTS(INT_SET)
    INT_UNARY(INT_SET)
    INT_ADD_DELTA(INT_CHECKED)
    INT_BITS(INT_SET)
    INT_SUMS(INT_CHECKED)
    INT_COMPARE(INT_TEST)
    INT_BRANCH8(INT_FORK)
    INT_BRANCH(INT_LONG)
    INT_IF(INT_BOOLEAN_JUMP)
    /* Keep each distinct intermediate visible on a later side exit. When
     * the final write replaces one shift we can omit just that store. */
integer_left_merge: {
        uint32_t bits = (uint32_t)INT_A;
        uint32_t a = bits >> (p[3] & 31), b = bits << (p[7] & 31);
        values[p[5]] = (int32_t)b;
        INT_DST = (int32_t)(a | b);
        INT_STEP(12);
    }
integer_right_merge: {
        uint32_t bits = (uint32_t)INT_A;
        uint32_t a = bits >> (p[3] & 31), b = bits << (p[7] & 31);
        INT_DST = a;
        values[p[5]] = (int32_t)(a | b);
        INT_STEP(12);
    }
integer_shift_pair: {
        uint32_t bits = (uint32_t)INT_A;
        uint32_t a = bits >> (p[3] & 31), b = bits << (p[7] & 31);
        INT_DST = a;
        values[p[5]] = (int32_t)b;
        values[p[9]] = (int32_t)(a | b);
        INT_STEP(12);
    }
integer_sum_shift: {
        int64_t value = INT_A + INT_B;
        if (!INT_EXACT(value)) goto done;
        INT_DST = value;
        values[p[5]] = (int32_t)((uint32_t)value << (p[7] & 31));
        INT_STEP(8);
    }
integer_mov_triple:
    INT_DST = INT_A;
    values[p[4]] = values[p[5]];
    values[p[7]] = values[p[8]];
    INT_STEP(9);
integer_load_add: {
        int64_t delta = *p == INT_ONE_LITERAL ? 1 : (int8_t)p[2];
        INT_DST = delta;
        // The literal has executed even when the sum requires a double.
        p += *p == INT_ONE_LITERAL ? OP_LEN_LOAD_ONE : OP_LEN_LOAD_I8;
        int64_t value = INT_A + delta;
        if (!INT_EXACT(value)) goto done;
        INT_DST = value;
        INT_STEP(OP_LEN_ADD);
    }
integer_cell_shift: {
        int64_t count = INT_A;
        INT_DST = count;
        values[p[4]] = (int32_t)((uint32_t)values[p[5]] << (count & 31));
        INT_STEP(7);
    }
integer_and_xor: {
        int32_t mask = (int32_t)(INT_A & INT_B);
        INT_DST = mask;
        values[p[5]] = mask ^ (int32_t)values[p[6]];
        INT_STEP(8);
    }
integer_delta_mask: {
        int64_t value = INT_A + (int8_t)p[3];
        if (!INT_EXACT(value)) goto done;
        INT_DST = value;
        values[p[5]] = (int32_t)value & (int8_t)p[7];
        INT_STEP(8);
    }
#define INT_LOAD_ELEMENT(type, size, expr) integer_read_##type: { \
        const NumericView *view = loop->views + p[2]; \
        uint64_t i = INT_B; \
        if (i >= view->length) goto done; \
        const uint8_t *item = view->bytes + i * (size); \
        INT_DST = (expr); \
        INT_STEP(OP_LEN_GET_BY_VAL); \
    }
    INT_LOAD_ELEMENT(u8, 1, *item)
    INT_LOAD_ELEMENT(s8, 1, (int8_t)*item)
    INT_LOAD_ELEMENT(u16, 2, rd_u16(item))
    INT_LOAD_ELEMENT(s16, 2, rd_i16(item))
    INT_LOAD_ELEMENT(u32, 4, rd_u32(item))
    INT_LOAD_ELEMENT(s32, 4, rd_i32(item))
#undef INT_LOAD_ELEMENT
#define INT_WRITE_ELEMENT(type, size) integer_write_##type: { \
        const NumericView *view = loop->views + p[1]; \
        uint64_t i = INT_A; \
        if (i >= view->length) goto done; \
        uint32_t value = (uint32_t)INT_B; \
        memcpy((uint8_t *)view->bytes + i * (size), &value, (size)); \
        INT_STEP(OP_LEN_PUT_BY_VAL); \
    }
    INT_WRITE_ELEMENT(8, 1)
    INT_WRITE_ELEMENT(16, 2)
    INT_WRITE_ELEMENT(32, 4)
#undef INT_WRITE_ELEMENT
negate:
    if (INT_A == 0) goto done;
    INT_DST = -INT_A;
    INT_STEP(OP_LEN_NEG);
multiply: {
        int64_t value;
        if (__builtin_mul_overflow(INT_A, INT_B, &value) || !INT_EXACT(value) ||
            (value == 0 && (INT_A | INT_B) < 0)) goto done;
        INT_DST = value;
        INT_STEP(OP_LEN_MUL);
    }
remainder: {
        if (INT_B == 0) goto done;
        int64_t value = INT_A % INT_B;
        if (INT_A < 0 && value == 0) goto done;
        INT_DST = value;
        INT_STEP(OP_LEN_MOD);
    }
read_element: {
        const NumericView *v = loop->views + p[2];
        uint64_t i = INT_B;
        if (i >= v->length) goto done;
        const uint8_t *a = v->bytes + i * v->width;
        int64_t value;
        switch (v->kind) {
        case 0: case 2: value = *a; break;
        case 1: value = (int8_t)*a; break;
        case 3: value = rd_i16(a); break;
        case 4: value = rd_u16(a); break;
        case 5: value = (int32_t)rd_u32(a); break;
        default: value = rd_u32(a); break;
        }
        INT_DST = value;
        INT_STEP(OP_LEN_GET_BY_VAL);
    }
write_element: {
        const NumericView *v = loop->views + p[1];
        uint64_t i = INT_A;
        if (i >= v->length) goto done;
        uint8_t *a = (uint8_t *)v->bytes + i * v->width;
        uint32_t value = (uint32_t)INT_B;
        if (v->width == 1) *a = (uint8_t)value;
        else if (v->width == 2) memcpy(a, &value, 2);
        else memcpy(a, &value, 4);
        INT_STEP(OP_LEN_PUT_BY_VAL);
    }
repeat_lt:
    if (values[loop->lhs] >= values[loop->rhs]) goto done;
jump:
    if (p == end) {
        p = start;
        if (--remaining == 1) goto done;
    } else {
        p += *p == OP_JMP8 ? (int8_t)p[1] : rd_i16(p + 1);
    }
    INT_DISPATCH();
done:
    *budget = remaining;
    return p;
}

#undef INT_DST
#undef INT_A
#undef INT_B
#undef INT_DISPATCH
#undef INT_STEP
#undef INT_SET
#undef INT_TEST
#undef INT_CHECKED
#undef INT_FORK
#undef INT_LONG
#undef INT_BOOLEAN_JUMP
#undef INT_ONE_LITERAL
