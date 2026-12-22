/* A checked integer register file for arithmetic loops. Included by dispatch.c. */
#ifdef IBEX_FAST_NUMERIC_STEPS

/* @ref LLP 0001#3.1 — leave the JS registers intact during the loop. The
 * private slots hold safe integers, two Boolean codes, or an untouched
 * marker. Borrowed views and cells never share a slot with an output. */
enum { INT_CACHE_SPAN = 1024, INT_STEP_LIMIT = 320 };
/* @ref LLP 0001#8 — the immutable code interval determines the masks.
 * The cached selectors additionally depend on each view's element kind.
 * Only scalar metadata, bytecode and static C labels survive this call.
 * Never cache a view, cell, register or pointer into module code. */
typedef struct {
    uint32_t offset, span;
    uint64_t live, outputs, views, stores, cells;
    uint8_t kinds[64];
} IntegerPlan;

typedef struct {
    IntegerPlan plan;
    uint8_t cache[INT_CACHE_SPAN + 1];
} CompactIntegerPlan;

/* Short and long backedges commonly alternate. Keep one interval of
 * each size. Index by raw PC displacement, including the final jump. */
enum { INT_SHORT_SPAN = 128 };
typedef struct {
    IntegerPlan small, large;
    void *short_steps[INT_SHORT_SPAN], *long_steps[INT_CACHE_SPAN + 1];
} ThreadedIntegerPlans;
_Static_assert(sizeof(CompactIntegerPlan) <= 1152, "compact integer plan");
_Static_assert(sizeof(ThreadedIntegerPlans) <= 10 * 1024, "threaded integer plans");

IBEX_ALWAYS_INLINE IntegerPlan *integer_plan(
    const VmState *vm, const uint8_t *start, const uint8_t *end, uint32_t *offset,
    uint8_t **compact, void ***threaded
) {
#ifdef IBEX_WANT_DIRECT_DISPATCH
    /* The window is cleared on module switches and template rewinds.
     * Never retain its address across a call, collection or safepoint.
     * The byte count follows the last code byte's handler word. */
    _Static_assert(_Alignof(CompactIntegerPlan) <= _Alignof(uintptr_t), "compact plan alignment");
    _Static_assert(_Alignof(ThreadedIntegerPlans) <= _Alignof(uintptr_t), "threaded plan alignment");
    uintptr_t base = vm->dispatch_window.start;
    uintptr_t len = vm->dispatch_window.len;
    if ((uintptr_t)start - base >= len || (uintptr_t)end - base >= len) return NULL;
    uintptr_t *tail = (uintptr_t *)(vm->dispatch_window.bias + sizeof(uintptr_t) * (base + len));
    *offset = (uint32_t)((uintptr_t)start - base);
    if (*tail >= sizeof(ThreadedIntegerPlans)) {
        ThreadedIntegerPlans *plans = (ThreadedIntegerPlans *)(tail + 1);
        if (end - start < INT_SHORT_SPAN) {
            *threaded = plans->short_steps;
            return &plans->small;
        }
        *threaded = plans->long_steps;
        return &plans->large;
    }
    if (*tail < sizeof(CompactIntegerPlan)) return NULL;
    CompactIntegerPlan *plan = (CompactIntegerPlan *)(tail + 1);
    *compact = plan->cache;
    return &plan->plan;
#else
    (void)vm; (void)start; (void)end; (void)offset; (void)compact; (void)threaded;
    return NULL;
#endif
}

typedef struct {
    int64_t values[64];
    NumericView views[64];
    uint64_t outputs;
    uint8_t cache[INT_CACHE_SPAN + 1];
    const uint8_t *cached;
    uint16_t offsets[INT_STEP_LIMIT];
    unsigned steps;
    uint8_t lhs, rhs;
    IntegerPlan *plan;
    void **threaded;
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
    INT_REPEAT_LT, INT_WRITE_8, INT_WRITE_16, INT_WRITE_32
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
    // The last slot holds one selector. Its operands stay with the activation.
    memcpy(cache, start, (size_t)(end - start) + 1);
    if (*end != OP_JMP8 && *end != OP_JMP) cache[end - start] = INT_REPEAT_LT;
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
    uint16_t *offsets = loop->offsets;
    int fits = end - start <= INT_CACHE_SPAN;
    uint32_t module_offset = 0;
    uint8_t *compact = NULL;
    loop->threaded = NULL;
    loop->steps = 0;
    IntegerPlan *plan = fits
        ? integer_plan(vm, start, end, &module_offset, &compact, &loop->threaded) : NULL;
    loop->plan = plan;
    const int repeat_lt = *end != OP_JMP8 && *end != OP_JMP;
    if (repeat_lt) {
        loop->lhs = end[1];
        loop->rhs = end[2];
    }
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
    /* @ref LLP 0001#8 — a bottom test may read a register written
     * only on the optional arm. Require its incoming value on a skip,
     * even when the join is the comparison itself. */
    if (repeat_lt) {
        if (!fits || !views || loop->lhs >= 64 || loop->rhs >= 64) return 0;
        uint64_t reads = INT_SLOT(loop->lhs) | INT_SLOT(loop->rhs);
        if (logical & reads) return 0;
        live |= reads & ~(join ? saved : defined);
    }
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
        uint8_t *cache = compact ? compact : loop->cache;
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
                if (loop->threaded) {
                    // Publication waits for the labels in the execution function.
                    plan->span = 0;
                    loop->steps = steps;
                } else plan->span = (uint32_t)(end - start);
            }
        }
        if (!loop->threaded) loop->cached = cache;
    } else {
        loop->threaded = NULL;
    }
    loop->outputs = defined;
    return 1;
}

/* Keep a single definition of all integer handlers. The compact path
 * reads dispatch selectors from the byte stream. A large module can
 * dispatch directly while reading operands from verified bytecode. */
#define INTEGER_EXECUTE execute_integer
#include "dispatch_integer_exec.inc.c"
#undef INTEGER_EXECUTE
#ifdef IBEX_WANT_DIRECT_DISPATCH
#define INTEGER_THREADED
#define INTEGER_EXECUTE execute_threaded_integer
#include "dispatch_integer_exec.inc.c"
#undef INTEGER_EXECUTE
#undef INTEGER_THREADED
#endif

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
    const uint8_t *resume;
#ifdef IBEX_WANT_DIRECT_DISPATCH
    if (loop.threaded)
        resume = execute_threaded_integer(&loop, start, end, &remaining);
    else
#endif
        resume = execute_integer(&loop, code, code + (end - start), &remaining);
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
/* Only a verified backwards comparison can name the terminal operands.
 * Preserve the ordinary short loops and their specialized handlers. */
#ifdef IBEX_WANT_DIRECT_DISPATCH
static inline unsigned integer_repeat_span(const uint8_t *ip) {
    int32_t rel;
    switch (*ip) {
    case OP_JLESS8: case OP_JLESS_N8: rel = (int8_t)ip[3]; break;
    case OP_JLESS: case OP_JLESS_N: rel = rd_i16(ip + 3); break;
    default: return 0;
    }
    if (rel >= -32 || rel < -INT_CACHE_SPAN || !integer_candidate(ip[rel])) return 0;
    /* The narrow comparison also owns interval and parent walks. */
    if ((*ip == OP_JLESS8 || *ip == OP_JLESS_N8) &&
        (ip[rel] == OP_SUB || ip[rel] == OP_SHR_I8 || ip[rel] == OP_USHR_I8)) return 0;
    return (unsigned)-rel;
}
#endif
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
