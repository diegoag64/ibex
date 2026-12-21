/* A checked integer register file for arithmetic loops. Included by dispatch.c. */
#ifdef IBEX_FAST_NUMERIC_STEPS

/* @ref LLP 0001#3.1 — leave the JS registers intact during the loop. The
 * private slots hold safe integers, two Boolean codes, or an untouched
 * marker. Borrowed views and cells never share a slot with an output. */
enum { INT_CACHE_SPAN = 1024, INT_STEP_LIMIT = 320 };
/* @ref LLP 0001#8 — the immutable code interval determines the masks.
 * The cached selectors additionally depend on each view's element kind.
 * Keep only scalars in the module. In particular, no view, cell, register
 * or code address outlives this call. */
typedef struct {
    uint32_t offset, span;
    uint64_t live, outputs, views, stores, cells;
    uint8_t kinds[64], cache[INT_CACHE_SPAN + 1];
} IntegerPlan;

IBEX_ALWAYS_INLINE IntegerPlan *integer_plan(
    const VmState *vm, const uint8_t *start, const uint8_t *end, uint32_t *offset
) {
#ifdef IBEX_WANT_DIRECT_DISPATCH
    /* The window is cleared on module switches and template rewinds.
     * Never retain its address across a call, collection or safepoint.
     * The byte count follows the last code byte's handler word. */
    _Static_assert(_Alignof(IntegerPlan) <= _Alignof(uintptr_t), "integer plan alignment");
    uintptr_t base = vm->dispatch_window.start;
    uintptr_t len = vm->dispatch_window.len;
    if ((uintptr_t)start - base >= len || (uintptr_t)end - base >= len) return NULL;
    uintptr_t *tail = (uintptr_t *)(vm->dispatch_window.bias + sizeof(uintptr_t) * (base + len));
    if (*tail < sizeof(IntegerPlan)) return NULL;
    *offset = (uint32_t)((uintptr_t)start - base);
    return (IntegerPlan *)(tail + 1);
#else
    (void)vm; (void)start; (void)end; (void)offset;
    return NULL;
#endif
}

typedef struct {
    int64_t values[64];
    NumericView views[64];
    uint64_t outputs;
    uint8_t cache[INT_CACHE_SPAN + 1];
    const uint8_t *cached;
} IntegerLoop;

#define INT_SLOT(r) (UINT64_C(1) << ((r) & 63))
#define INT_BOOLEAN (INT64_C(1) << 62)
#define INT_UNTOUCHED ((int64_t)UINT64_C(0x8080808080808080))
#define INT_EXACT(v) ((uint64_t)(v) + UINT64_C(9007199254740991) <= UINT64_C(18014398509481982))

/* The verifier supplies instruction boundaries and register bounds. Keep
 * the accepted instructions and their implementations in the same lists. */
#define INT_CONSTANTS(X) \
    X(LOAD_ZERO, 0) X(LOAD_ONE, 1) \
    X(LOAD_I8, (int8_t)p[2]) X(LOAD_I16, rd_i16(p + 2)) X(LOAD_I32, rd_i32(p + 2))
#define INT_UNARY(X) \
    X(MOV, INT_A) X(BIT_NOT, ~(int32_t)INT_A) \
    X(BIT_AND_I8_N, (int32_t)INT_A & (int8_t)p[3]) X(BIT_AND_U16_N, INT_A & rd_u16(p + 3)) \
    X(SHL_I8, (int32_t)((uint32_t)INT_A << (p[3] & 31))) \
    X(SHR_I8, (int32_t)INT_A >> (p[3] & 31)) X(USHR_I8, (uint32_t)INT_A >> (p[3] & 31))
#define INT_ADD_DELTA(X) \
    X(ADD_I8_N, INT_A + (int8_t)p[3]) X(INC_DEC, INT_A + (int8_t)p[3])
#define INT_BITS(X) \
    X(BIT_XOR, (int32_t)(INT_A ^ INT_B)) X(BIT_AND, (int32_t)(INT_A & INT_B)) X(BIT_OR, (int32_t)(INT_A | INT_B)) \
    X(SHL, (int32_t)((uint32_t)INT_A << (INT_B & 31))) \
    X(SHR, (int32_t)INT_A >> (INT_B & 31)) X(USHR, (uint32_t)INT_A >> (INT_B & 31))
#define INT_SUMS(X) \
    X(ADD, INT_A + INT_B) X(ADD_N, INT_A + INT_B) X(SUB, INT_A - INT_B) X(SUB_N, INT_A - INT_B)
#define INT_COMPARE(X) \
    X(LT, INT_A < INT_B) X(LE, INT_A <= INT_B) X(GT, INT_A > INT_B) X(GE, INT_A >= INT_B)
#define INT_BRANCH8(X) \
    X(JLESS8, INT_DST < INT_A) X(JLESS_N8, INT_DST < INT_A) X(JLE_N8, INT_DST <= INT_A)
#define INT_BRANCH(X) \
    X(JLESS, INT_DST < INT_A) X(JLESS_N, INT_DST < INT_A) X(JLE_N, INT_DST <= INT_A)
#define INT_IF(X) \
    X(JTRUE8, INT_DST != INT_BOOLEAN) X(JFALSE8, INT_DST == INT_BOOLEAN) \
    X(JTRUE, INT_DST != INT_BOOLEAN) X(JFALSE, INT_DST == INT_BOOLEAN)

/* A common branch has two forward edges. The false arm jumps over an
 * optional block. Ignore its definitions after the join when determining
 * live inputs, but commit its stores on any exit that executed the block. */
IBEX_ALWAYS_INLINE int integer_join(const uint8_t *p, const uint8_t *end) {
    if (end - p < OP_LEN_JLESS8 + OP_LEN_JMP8) return 0;
    const uint8_t *q = p + OP_LEN_JLESS8;
    int delta;
    if (*q == OP_JMP8) delta = (int8_t)q[1];
    else if (*q == OP_JMP && end - q >= OP_LEN_JMP) delta = rd_i16(q + 1);
    else return 0;
    int taken = OP_LEN_JLESS8 + OP_LENGTHS[*q];
    if (p[3] != taken) return 0;
    int target = OP_LEN_JLESS8 + delta;
    return target > taken && target <= end - p ? target : 0;
}

static inline int integer_candidate(uint8_t op) {
#define INT_OK(op, expr) [OP_##op] = 1,
    static const uint8_t can_enter[256] = {
        INT_CONSTANTS(INT_OK) INT_UNARY(INT_OK) INT_ADD_DELTA(INT_OK)
        INT_BITS(INT_OK) INT_SUMS(INT_OK) INT_COMPARE(INT_OK) INT_BRANCH8(INT_OK)
        INT_BRANCH(INT_OK)
        [OP_LOAD_CELL] = 1, [OP_GET_BY_VAL] = 1, [OP_PUT_BY_VAL] = 1,
        [OP_NEG] = 1, [OP_MUL] = 1, [OP_MUL_N] = 1, [OP_MOD] = 1,
        [OP_JMP] = 1, [OP_JMP8] = 1,
    };
#undef INT_OK
    return can_enter[op];
}

/* @ref LLP 0001#8 — these selectors address only the integer interpreter.
 * No selector is accepted as an input opcode. Keep every operand and
 * branch at its original offset, including entries inside a group. */
enum {
    INT_PRIVATE = 224,
    INT_SHIFT_PAIR = INT_PRIVATE, INT_LEFT_MERGE, INT_RIGHT_MERGE,
    INT_SUM_SHIFT, INT_MOV_TRIPLE, INT_LOAD_ADD, INT_ONE_ADD,
    INT_CELL_SHIFT, INT_AND_XOR, INT_DELTA_MASK,
    INT_ELEMENT_U8, INT_ELEMENT_S8, INT_ELEMENT_S16, INT_ELEMENT_U16,
    INT_ELEMENT_S32, INT_ELEMENT_U32,
    INT_WRITE_8, INT_WRITE_16, INT_WRITE_32
};
_Static_assert(INT_WRITE_32 <= UINT8_MAX, "integer selector range");
_Static_assert(OP_LEN_SHL_I8 == 4 && OP_LEN_USHR_I8 == 4 && OP_LEN_BIT_OR == 4 &&
               OP_LEN_ADD == 4 && OP_LEN_ADD_N == 4 && OP_LEN_MOV == 3 &&
               OP_LEN_LOAD_CELL == 3 && OP_LEN_LOAD_I8 == 3 && OP_LEN_SHL == 4 &&
               OP_LEN_BIT_AND == 4 && OP_LEN_BIT_XOR == 4 &&
               OP_LEN_BIT_AND_I8_N == 4 && OP_LEN_ADD_I8_N == 4, "integer operand widths");

/* Only join consecutive instructions visited on the checked path. A direct
 * branch to any interior instruction can still execute its own handler. */
IBEX_ALWAYS_INLINE void integer_group(
    uint8_t *cache, const uint8_t *start, const uint8_t *first,
    const uint8_t *prev, const uint8_t *p
) {
    if (!prev || prev + OP_LENGTHS[*prev] != p) return;
    switch (*p) {
    case OP_SHL_I8:
        if ((*prev == OP_ADD || *prev == OP_ADD_N) && prev[1] == p[2])
            cache[prev - start] = INT_SUM_SHIFT;
        break;
    case OP_BIT_OR:
        // A shared source may change at the second shift, but not at the first.
        if (*prev == OP_SHL_I8 && first && *first == OP_USHR_I8 &&
            first + OP_LEN_USHR_I8 == prev && first[2] == prev[2] &&
            first[1] != first[2] && first[1] != prev[1] &&
            ((p[2] == first[1] && p[3] == prev[1]) || (p[2] == prev[1] && p[3] == first[1]))) {
            cache[first - start] = p[1] == first[1] ? INT_LEFT_MERGE :
                                   p[1] == prev[1] ? INT_RIGHT_MERGE : INT_SHIFT_PAIR;
        }
        break;
    case OP_MOV:
        if (*prev == OP_MOV && first && *first == OP_MOV && first + OP_LEN_MOV == prev)
            cache[first - start] = INT_MOV_TRIPLE;
        break;
    case OP_ADD:
        if ((*prev == OP_LOAD_I8 || *prev == OP_LOAD_ONE) && p[3] == prev[1])
            cache[prev - start] = *prev == OP_LOAD_ONE ? INT_ONE_ADD : INT_LOAD_ADD;
        break;
    case OP_SHL:
        if (*prev == OP_LOAD_CELL && p[3] == prev[1]) cache[prev - start] = INT_CELL_SHIFT;
        break;
    case OP_BIT_XOR:
        if (*prev == OP_BIT_AND && p[3] == prev[1]) cache[prev - start] = INT_AND_XOR;
        break;
    case OP_BIT_AND_I8_N:
        if (*prev == OP_ADD_I8_N && p[2] == prev[1]) cache[prev - start] = INT_DELTA_MASK;
        break;
    }
}

/* @ref LLP 0015#4.1 — fixed, nonshared views have just passed their
 * live table and width checks. Keep the bounds check on every access. */
static __attribute__((noinline)) void cache_integer_steps(
    IntegerLoop *loop, const uint8_t *start, const uint8_t *end,
    const uint16_t *offsets, unsigned steps, uint8_t *cache
) {
    static const uint8_t reads[] = {
        INT_ELEMENT_U8, INT_ELEMENT_S8, INT_ELEMENT_U8, INT_ELEMENT_S16,
        INT_ELEMENT_U16, INT_ELEMENT_S32, INT_ELEMENT_U32
    };
    // The final jump only needs its opcode. Its successor is always start.
    memcpy(cache, start, (size_t)(end - start) + 1);
    const uint8_t *first = NULL, *prev = NULL;
    for (unsigned i = 0; i < steps; ++i) {
        unsigned off = offsets[i];
        const uint8_t *p = start + off;
        if (*p == OP_GET_BY_VAL) cache[off] = reads[loop->views[p[2]].kind];
        else if (*p == OP_PUT_BY_VAL) {
            unsigned width = loop->views[p[1]].width;
            cache[off] = width == 1 ? INT_WRITE_8 : width == 2 ? INT_WRITE_16 : INT_WRITE_32;
        } else integer_group(cache, start, first, prev, p);
        first = prev;
        prev = p;
    }
}

/* Zero rules out this immutable instruction stream. A negative result
 * means the current values failed a guard, so a later lap can still run. */
static __attribute__((noinline)) int enter_integer_loop(
    const VmState *vm, const uint8_t *cage, const uint64_t *regs,
    const uint8_t *p, const uint8_t *end, IntegerLoop *loop
) {
    uint64_t defined = 0, live = 0, logical = 0, optional = 0, saved = 0;
    uint64_t views = 0, stores = 0, cells = 0;
    const uint8_t *join = NULL;
    unsigned steps = 0;
    const uint8_t *start = p;
    uint16_t offsets[INT_STEP_LIMIT];
    int fits = end - start <= INT_CACHE_SPAN;
    uint32_t module_offset = 0;
    IntegerPlan *plan = fits ? integer_plan(vm, start, end, &module_offset) : NULL;
    int reuse = plan && plan->span == end - start && plan->offset == module_offset;
    if (reuse) {
        live = plan->live;
        defined = plan->outputs;
        views = plan->views;
        stores = plan->stores;
        cells = plan->cells;
        goto bind;
    }
    while (p < end) {
        if (join && p >= join) {
            if (p != join || logical) return 0;
            optional |= defined;
            defined = saved;
            join = NULL;
        }
        if (steps == INT_STEP_LIMIT || *p >= INT_PRIVATE) return 0;
        if (fits) offsets[steps] = (uint16_t)(p - start);
        ++steps;
        uint8_t dst = p[1];
        int offset = OP_LENGTHS[*p];
        int write = 0;
#define INT_CASE(name, expr) case OP_##name:
#define INT_READ(reg) do { \
            unsigned r_ = (reg); \
            if (r_ >= 64 || (logical & INT_SLOT(r_))) return 0; \
            live |= INT_SLOT(r_) & ~defined; \
        } while (0)
        switch (*p) {
        INT_CONSTANTS(INT_CASE)
            write = 1;
            break;
        INT_UNARY(INT_CASE)
        INT_ADD_DELTA(INT_CASE)
        case OP_NEG:
            INT_READ(p[2]);
            write = 1;
            break;
        INT_BITS(INT_CASE)
        INT_SUMS(INT_CASE)
        case OP_MUL:
        case OP_MUL_N:
        case OP_MOD:
            INT_READ(p[2]);
            INT_READ(p[3]);
            write = 1;
            break;
        INT_COMPARE(INT_CASE)
            INT_READ(p[2]);
            INT_READ(p[3]);
            write = 2;
            break;
        case OP_LOAD_CELL:
            if (p[2] >= 64) return 0;
            cells |= INT_SLOT(p[2]);
            write = 1;
            break;
        case OP_GET_BY_VAL:
            if (p[2] >= 64) return 0;
            views |= INT_SLOT(p[2]);
            INT_READ(p[3]);
            write = 1;
            break;
        case OP_PUT_BY_VAL:
            if (dst >= 64) return 0;
            stores |= INT_SLOT(dst);
            views |= INT_SLOT(dst);
            INT_READ(p[2]);
            INT_READ(p[3]);
            break;
        INT_BRANCH8(INT_CASE) {
            INT_READ(dst);
            INT_READ(p[2]);
            offset = (int8_t)p[3];
            int skip = integer_join(p, end);
            if (skip) {
                if (join || logical) return 0;
                join = p + skip;
                saved = defined;
            }
            break;
        }
        INT_BRANCH(INT_CASE)
            INT_READ(dst);
            INT_READ(p[2]);
            offset = rd_i16(p + 3);
            break;
        INT_IF(INT_CASE)
            if (dst >= 64 || !(logical & INT_SLOT(dst))) return 0;
            offset = offset == OP_LEN_JTRUE8 ? (int8_t)p[2] : rd_i16(p + 2);
            break;
        case OP_JMP8: offset = (int8_t)p[1]; break;
        case OP_JMP: offset = rd_i16(p + 1); break;
        default: return 0;
        }
#undef INT_CASE
#undef INT_READ
        if (write) {
            if (dst >= 64) return 0;
            defined |= INT_SLOT(dst);
            if (write == 2) logical |= INT_SLOT(dst);
            else logical &= ~INT_SLOT(dst);
        }
        if (offset <= 0 || offset > end - p) return 0;
        p += offset;
    }
    if (join && (join != end || logical)) return 0;
    defined |= optional;
    if (!defined || (logical & live) || ((defined | live) & (views | cells)) || (views & cells))
        return 0;

bind:
    /* Even an identical interval can see a different activation, backing
     * store, element kind, value or external table entry on every call. */
    memset(loop->values, 0x80, sizeof(loop->values));
    for (uint64_t mask = live; mask; mask &= mask - 1) {
        unsigned i = __builtin_ctzll(mask);
        uint64_t bits = regs[i];
        /* Reject -0, everything outside the safe range and all nonnumbers
         * before converting. Check exactness in the other direction too. */
        if (bits == (UINT64_C(1) << 63) || (bits << 1) >= (UINT64_C(0x4340000000000000) << 1))
            return -1;
        double f = u64_to_f64(bits);
        int64_t v = (int64_t)f;
        if ((double)v != f) return -1;
        loop->values[i] = v;
    }
    for (uint64_t mask = views; mask; mask &= mask - 1) {
        unsigned i = __builtin_ctzll(mask);
        NumericView *v = loop->views + i;
        if (stores & INT_SLOT(i)) {
            if (!fixed_writable(vm, cage, regs[i], v) || v->kind == 2) return -1;
        } else if (!fixed_view(vm, cage, regs[i], v)) return -1;
        if (v->kind > 6) return -1;
        if (reuse && plan->kinds[i] != v->kind) {
            plan->span = 0;
            return -1;
        }
    }
    for (uint64_t mask = cells; mask; mask &= mask - 1) {
        unsigned i = __builtin_ctzll(mask);
        if ((regs[i] & PTAG_MASK) != PTAG_CELL) return -1;
        uint32_t value = rd_u32(cage + (uint32_t)regs[i] + OFF_UPVAL_VALUE);
        if ((value & STAG_MASK) != STAG_SMI) return -1;
        loop->values[i] = (int32_t)value >> 3;
    }
    loop->cached = NULL;
    if (fits && views) {
        uint8_t *cache = plan ? plan->cache : loop->cache;
        if (!reuse) {
            cache_integer_steps(loop, start, end, offsets, steps, cache);
            if (plan) {
                plan->live = live;
                plan->outputs = defined;
                plan->views = views;
                plan->stores = stores;
                plan->cells = cells;
                for (uint64_t mask = views; mask; mask &= mask - 1) {
                    unsigned i = __builtin_ctzll(mask);
                    plan->kinds[i] = loop->views[i].kind;
                }
                plan->offset = module_offset;
                plan->span = (uint32_t)(end - start);
            }
        }
        loop->cached = cache;
    }
    loop->outputs = defined;
    return 1;
}

/* @ref LLP 0001#8 — enter after charging one unconditional backedge.
 * No safepoint or user call is possible here. Leave one tick for the
 * generic dispatcher, even on the last iteration of a successful loop.
 * The caller commits the precise prefix and retries the unconsumed op. */
static __attribute__((noinline)) const uint8_t *execute_integer(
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
#define INT_DISPATCH() goto *targets[*p]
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
        int64_t delta = *p == INT_ONE_ADD ? 1 : (int8_t)p[2];
        INT_DST = delta;
        // The literal has executed even when the sum requires a double.
        p += *p == INT_ONE_ADD ? OP_LEN_LOAD_ONE : OP_LEN_LOAD_I8;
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

static __attribute__((noinline)) const uint8_t *run_integer_loop(
    const VmState *vm, const uint8_t *cage, uint64_t *regs,
    const uint8_t *start, const uint8_t *end, uint32_t *budget, uintptr_t *miss, uint8_t *retries
) {
    IntegerLoop loop;
    *retries = 8;
    if (vm->gc_stress || *budget <= 1) return start;
    int accepted = enter_integer_loop(vm, cage, regs, start, end, &loop);
    if (accepted <= 0) {
        if (!accepted) *retries = 0;
        *miss = (uintptr_t)end;
        return start;
    }
    uint32_t remaining = *budget;
    // A cached run returns a byte offset in its private copy. Translate
    // it before exposing the next instruction to the ordinary interpreter.
    const uint8_t *code = loop.cached ? loop.cached : start;
    const uint8_t *resume = execute_integer(&loop, code, code + (end - start), &remaining);
    const uint8_t *p = start + (resume - code);
    int64_t *values = loop.values;
    for (uint64_t mask = loop.outputs; mask; mask &= mask - 1) {
        unsigned i = __builtin_ctzll(mask);
        int64_t v = values[i];
        if (v != INT_UNTOUCHED)
            regs[i] = v >= INT_BOOLEAN ? ETAG_BOOL | (v & 1) : f64_to_u64((double)v);
    }
    *miss = *budget == remaining ? (uintptr_t)end : 0;
    *budget = remaining;
    return p;
}
#undef INT_SLOT
#undef INT_BOOLEAN
#undef INT_UNTOUCHED
#undef INT_EXACT
#undef INT_CONSTANTS
#undef INT_UNARY
#undef INT_ADD_DELTA
#undef INT_BITS
#undef INT_SUMS
#undef INT_COMPARE
#undef INT_BRANCH8
#undef INT_BRANCH
#undef INT_IF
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

typedef struct { const uint8_t *next; uint32_t budget; } ShortLoop;

/* @ref LLP 0001#8 — the short backedge has already paid its first tick.
 * Preserve the existing byte-copy path and isolate longer numeric loops. */
static __attribute__((noinline)) ShortLoop run_short_loop(
    const VmState *vm, const uint8_t *cage, uint64_t *regs,
    const uint8_t *ip, uint32_t budget, DispatchCache *cache
) {
    int rel = (int8_t)ip[1];
    const uint8_t *next = ip + rel;
    if (rel >= -32) {
        budget -= copy_byte_run(vm, cage, regs, next, ip, budget);
    } else {
        unsigned slot = ((uintptr_t)ip >> 2) & 7;
        uint8_t *retry = &cache->retry_count[slot];
        uintptr_t *miss = &cache->skipped_loops[slot];
        if (*miss != (uintptr_t)ip || (*retry && --*retry == 0))
            next = run_integer_loop(vm, cage, regs, next, ip, &budget, miss, retry);
    }
    return (ShortLoop){next, budget};
}
#endif
