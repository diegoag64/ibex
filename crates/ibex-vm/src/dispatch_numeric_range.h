/* Indexed arithmetic, ordered sums and floating-point stores.
 * Included after dispatch_numeric.h and dispatch_cached_fields.h. */
#ifdef IBEX_FAST_NUMERIC_STEPS

/* @ref LLP 0001#3.4 — publish each literal, product and offset in order.
 * One fixed view can serve consecutive reads until the receiver changes.
 * No store, callback or poll can intervene before a reuse. */
static __attribute__((noinline)) const uint8_t *scaled_reads(
    const VmState *vm, const uint8_t *cage, uint64_t *regs, const uint8_t *p
) {
    NumericView view = {0};
    uint64_t last = ETAG_UNDEFINED;
    do {
        uint8_t literal = p[1];
        double n = (double)(int8_t)p[2];
        regs[literal] = f64_to_u64(n);
        p += OP_LEN_LOAD_I8;
        /* @ref LLP 0007.022#2.4 — use the saved native after writing
         * its argument. dispatch_native.c also squares by multiplication. */
        if (*p == OP_CALL2 && n == 2.0 && p[4] == literal &&
            interp_native_id(cage, regs[p[2]]) == BID_MATH_POW && regs[p[3]] < FIRST_TAG_BITS) {
            double x = u64_to_f64(regs[p[3]]);
            regs[p[1]] = f64_to_u64(x * x);
            p += OP_LEN_CALL2;
            continue;
        }
        if (*p != OP_MUL && *p != OP_MUL_N) break;
        uint64_t a = regs[p[2]], b = regs[p[3]];
        if ((a >= FIRST_TAG_BITS) | (b >= FIRST_TAG_BITS)) break;
        double index = u64_to_f64(a) * u64_to_f64(b);
        uint8_t dst = p[1];
        regs[dst] = f64_to_u64(index);
        p += OP_LEN_MUL;
        if (*p == OP_ADD_I8_N && p[2] == dst) {
            index += (double)(int8_t)p[3];
            dst = p[1];
            regs[dst] = f64_to_u64(index);
            p += OP_LEN_ADD_I8_N;
        }
        uint32_t i;
        if (*p != OP_GET_BY_VAL || p[3] != dst || !scan_index(f64_to_u64(index), &i)) break;
        uint64_t receiver = regs[p[2]];
        if ((receiver & PTAG_MASK) != PTAG_OBJECT) break;
        /* @ref LLP 0015#4.1 — check the buffer and table bounds before
         * obtaining a pointer. The live length covers this index. */
        if (receiver != last) {
            if (!fixed_view(vm, cage, receiver, &view)) break;
            last = receiver;
        }
        if (i >= view.length) break;
        regs[p[1]] = f64_to_u64(column_value(&view, i));
        p += OP_LEN_GET_BY_VAL;
        if (*p == OP_SUB || *p == OP_SUB_N) {
            uint64_t x = regs[p[2]], y = regs[p[3]];
            if ((x >= FIRST_TAG_BITS) | (y >= FIRST_TAG_BITS)) break;
            regs[p[1]] = f64_to_u64(u64_to_f64(x) - u64_to_f64(y));
            p += OP_LEN_SUB;
        }
    } while (*p == OP_LOAD_I8);
    return p;
}

/* @ref LLP 0001#3.4 — interpret the verified bytes in order, one
 * instruction across several indices. Do not change VM state on a miss. */
enum { RANGE_LANES = 16, RANGE_REGS = 32 };
typedef struct { float64x2_t pair[RANGE_LANES / 2]; } RangeValues;

/* Zero means unseen. An object result holds its aligned cage offset.
 * A sum or a source view has its own role and cannot serve as an operand. */
enum { RANGE_INPUT = 1, RANGE_NUMBER = 2, RANGE_SUM = 3, RANGE_VIEW = 4 };
typedef struct {
    RangeValues values[RANGE_REGS];
    uint32_t state[RANGE_REGS];
    uint32_t writes;
} RangeRegisters;

typedef struct {
    const uint8_t *body;
    const uint8_t *tail;
    uint8_t *data;
    uint8_t index, length, view, saved, width;
} NumericRange;

IBEX_ALWAYS_INLINE double range_at(const RangeValues *v, unsigned lane) {
    return v->pair[lane / 2][lane % 2];
}

IBEX_ALWAYS_INLINE void range_splat(RangeValues *d, double x) {
    for (unsigned j = 0; j < RANGE_LANES / 2; ++j) d->pair[j] = vdupq_n_f64(x);
}

/* A read before a write marks the input as invariant. A subsequent
 * assignment would introduce a dependency between iterations. An
 * isolated addition to a running sum has its own ordered rule below. */
IBEX_ALWAYS_INLINE int range_locked(uint32_t state) {
    return state == RANGE_INPUT || state == RANGE_SUM || state == RANGE_VIEW;
}

IBEX_ALWAYS_INLINE const RangeValues *range_read(RangeRegisters *f, const uint64_t *regs, uint32_t r) {
    if (r >= RANGE_REGS || f->state[r] > RANGE_NUMBER) return NULL;
    RangeValues *a = f->values + r;
    if (!f->state[r]) {
        if (regs[r] >= FIRST_TAG_BITS) return NULL;
        range_splat(a, u64_to_f64(regs[r]));
        f->state[r] = RANGE_INPUT;
    }
    return a;
}

IBEX_ALWAYS_INLINE uint32_t range_object(const RangeRegisters *f, uint32_t r) {
    return r < RANGE_REGS && f->state[r] > RANGE_VIEW ? f->state[r] : 0;
}

/* @ref LLP 0007.005#1 — callee identity comes from the current
 * object slots. All arguments are numbers and no call can enter JS. */
IBEX_ALWAYS_INLINE uint32_t range_native(const uint8_t *cage, uint32_t fn) {
    if (!fn) return 0;
    uint32_t id = interp_native_id(cage, PTAG_OBJECT | fn);
    return id && !rd_u32(cage + fn + OFF_NF_BOUND_CAP) ? id : 0;
}

static __attribute__((noinline)) int range_math(RangeValues *d, const RangeValues *a, uint32_t bid) {
    if (bid == BID_MATH_ABS) {
        for (unsigned j = 0; j < RANGE_LANES / 2; ++j) d->pair[j] = vabsq_f64(a->pair[j]);
        return 1;
    }
    if (bid == BID_MATH_SQRT) {
        for (unsigned j = 0; j < RANGE_LANES / 2; ++j) d->pair[j] = vsqrtq_f64(a->pair[j]);
        return 1;
    }
    if (bid != BID_MATH_SIN && bid != BID_MATH_COS && bid != BID_MATH_EXP) return 0;
    for (unsigned j = 0; j < RANGE_LANES / 2; ++j) {
        double x = a->pair[j][0], y = a->pair[j][1];
        if (bid == BID_MATH_EXP) d->pair[j] = (float64x2_t){exp(x), exp(y)};
        else if (bid == BID_MATH_SIN) d->pair[j] = (float64x2_t){sin(x), sin(y)};
        else d->pair[j] = (float64x2_t){cos(x), cos(y)};
    }
    return 1;
}

IBEX_ALWAYS_INLINE void range_write(
    const RangeRegisters *f, const NumericRange *span, uint64_t *regs, const RangeValues *a, uint32_t base, uint32_t count
) {
    for (unsigned j = 0; a && j < count; ++j) {
        double x = range_at(a, j);
        if (span->width == 8) {
            uint64_t bits = f64_to_u64(x);
            memcpy(span->data + ((size_t)base + j) * 8, &bits, 8);
        } else {
            float value = f64_to_f32_safe(x);
            memcpy(span->data + ((size_t)base + j) * 4, &value, 4);
        }
    }
    /* Even a temporary can be read after a pause at the next backedge. */
    for (uint32_t bits = f->writes; bits; bits &= bits - 1u) {
        unsigned r = __builtin_ctz(bits);
        regs[r] = (f->state[r] == RANGE_NUMBER || f->state[r] == RANGE_SUM)
            ? f64_to_u64(range_at(&f->values[r], count - 1))
            : PTAG_OBJECT | f->state[r];
    }
    regs[span->index] = f64_to_u64((double)(base + count));
    if (span->saved != span->index) regs[span->saved] = regs[span->index];
}

/* @ref LLP 0015#4.1 — no output byte can change an input from
 * a later index. Same-position transforms need no copy. */
static __attribute__((noinline)) int range_load(
    VmState *vm, const uint8_t *cage, uint64_t receiver, const NumericRange *span,
    RangeValues *d, uint32_t base, uint32_t length, uint32_t count
) {
    NumericView src;
    if (!fixed_view(vm, cage, receiver, &src) || (uint64_t)base + count > src.length) return 0;
    if (span->data && (src.bytes != span->data || src.width != span->width)) {
        uintptr_t a = (uintptr_t)src.bytes, b = (uintptr_t)span->data;
        if (a >= b ? a - b < (size_t)span->width * length : b - a < (size_t)src.width * src.length)
            return 0;
    }
    if (src.kind == 8) {
        if (count < RANGE_LANES) range_splat(d, 0);
        memcpy(d->pair, src.bytes + (size_t)base * 8, count * 8);
    } else {
        range_splat(d, 0);
        for (unsigned j = 0; j < count; ++j)
            d->pair[j / 2][j % 2] = column_value(&src, base + j);
    }
    return 1;
}

/* @ref LLP 0001#8 — keep register numbers and scalar immediates until
 * the end of the current grant. A full list disables reuse. */
enum { RANGE_STEPS = 48 };
typedef struct {
    uint8_t op, dst, lhs, rhs;
    uint32_t id;
    double imm;
} RangeStep;
typedef struct { RangeStep steps[RANGE_STEPS]; unsigned size; } RangeSequence;
IBEX_ALWAYS_INLINE void range_note(RangeSequence *seq, RangeStep step) {
    if (seq->size < RANGE_STEPS) seq->steps[seq->size++] = step;
}

IBEX_ALWAYS_INLINE void range_minmax(
    RangeValues *d, const RangeValues *a, const RangeValues *b, uint32_t bid
) {
    for (unsigned j = 0; j < RANGE_LANES / 2; ++j) {
        float64x2_t x = a->pair[j], y = b->pair[j];
        d->pair[j] = bid == BID_MATH_MAX ? vmaxq_f64(x, y) : vminq_f64(x, y);
    }
}

IBEX_ALWAYS_INLINE void range_unary(RangeValues *d, const RangeValues *a, uint8_t op, double imm) {
    for (unsigned j = 0; j < RANGE_LANES / 2; ++j)
        d->pair[j] = op == OP_NEG ? vnegq_f64(a->pair[j]) : vaddq_f64(a->pair[j], vdupq_n_f64(imm));
}

IBEX_ALWAYS_INLINE void range_indices(RangeValues *d, uint32_t base) {
    for (unsigned j = 0; j < RANGE_LANES / 2; ++j)
        d->pair[j] = (float64x2_t){base + j * 2, base + j * 2 + 1};
}

IBEX_ALWAYS_INLINE void range_binary(RangeValues *d, const RangeValues *a, const RangeValues *b, uint8_t op) {
    for (unsigned j = 0; j < RANGE_LANES / 2; ++j) {
        float64x2_t x = a->pair[j], y = b->pair[j];
        if (op == OP_ADD || op == OP_ADD_N) d->pair[j] = vaddq_f64(x, y);
        else if (op == OP_SUB || op == OP_SUB_N) d->pair[j] = vsubq_f64(x, y);
        else if (op == OP_MUL || op == OP_MUL_N) d->pair[j] = vmulq_f64(x, y);
        else d->pair[j] = vdivq_f64(x, y);
    }
}

IBEX_ALWAYS_INLINE uint32_t range_common(const RangeValues *a, const RangeValues *b, uint32_t n, int take) {
    uint64x2_t wanted = vdupq_n_u64(UINT64_C(0) - (uint64_t)take);
    for (uint32_t j = 0; j < n; j += 2) {
        uint64x2_t cmp = vcltq_f64(a->pair[j / 2], b->pair[j / 2]);
        uint64x2_t mismatch = veorq_u64(cmp, wanted);
        if (mismatch[0] | mismatch[1]) return j + !mismatch[0];
    }
    return n;
}

/* The first complete group proved all reads, targets and overwrites.
 * No load from mutable storage, callback, allocation or poll intervenes.
 * A branch that differs at lane zero leaves this entire group to dispatch. */
IBEX_ALWAYS_INLINE uint32_t range_repeat(
    RangeRegisters *f, const NumericRange *span, const RangeSequence *seq, const RangeValues *output,
    uint64_t *regs, uint32_t base, uint32_t length, uint32_t limit
) {
    uint32_t done = RANGE_LANES;
    while (limit - done >= RANGE_LANES) {
        uint32_t count = RANGE_LANES;
        range_indices(f->values + span->index, base + done);
        range_splat(f->values + span->length, length);
        for (unsigned i = 0; i < seq->size; ++i) {
            const RangeStep *s = seq->steps + i;
            const RangeValues *a = f->values + s->lhs, *b = f->values + s->rhs;
            RangeValues *d = f->values + s->dst;
            switch (s->op) {
            case OP_JLESS8:
                count = range_common(a, b, count, s->dst);
                if (!count) return done;
                break;
            case OP_LOAD_CONST_F64: range_splat(d, s->imm); break;
            case OP_CALL_THIS1: range_math(d, a, s->id); break;
            case OP_CALL_THIS2: range_minmax(d, a, b, s->id); break;
            case OP_NEG: case OP_ADD_I8_N: range_unary(d, a, s->op, s->imm); break;
            default: range_binary(d, a, b, s->op); break;
            }
        }
        range_write(f, span, regs, output, base + done, count);
        done += count;
        if (count < RANGE_LANES) break;
    }
    return done;
}

static __attribute__((noinline)) uint32_t range_block(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs,
    const NumericRange *span, uint32_t base, uint32_t length, uint32_t limit
) {
    RangeSequence seq;
    seq.size = 0;
    RangeRegisters f;
    memset(f.state, 0, sizeof f.state);
    f.writes = 1u << span->length;
    f.state[span->length] = f.state[span->index] = RANGE_NUMBER;
    range_splat(&f.values[span->length], length);
    range_indices(f.values + span->index, base);

    int reduced = 0;
    uint32_t count = length - base < RANGE_LANES ? length - base : RANGE_LANES;
    const uint8_t *p = span->body;
    while (p < span->tail) {
        uint8_t op = *p;
        const RangeValues *a, *b;
        if (op == OP_JMP8 || op == OP_JMP) {
            int32_t jump = op == OP_JMP8 ? (int8_t)p[1] : rd_i16(p + 1);
            if (jump <= 0) return 0;
            p += jump;
            continue;
        }
        if (op == OP_JLESS8 || op == OP_JLESS || op == OP_JLESS_N8 || op == OP_JLESS_N) {
            int small = op == OP_JLESS8 || op == OP_JLESS_N8;
            int32_t jump = small ? (int8_t)p[3] : rd_i16(p + 3);
            if (jump <= 0) return 0;
            a = range_read(&f, regs, p[1]);
            b = range_read(&f, regs, p[2]);
            if (!a || !b) return 0;
            /* Only the consecutive prefix taking the same path can commit.
             * The first divergent index starts a new block or runs normally. */
            int take = range_at(a, 0) < range_at(b, 0);
            count = range_common(a, b, count, take);
            range_note(&seq, (RangeStep){OP_JLESS8, take, p[1], p[2], 0, 0});
            p += take ? jump : OP_LENGTHS[op];
            continue;
        }
        if (OP_LENGTHS[op] < 2) return 0;
        uint8_t dst = p[1];
        if (dst >= RANGE_REGS || dst == span->index || dst == span->view) return 0;
        RangeValues *d = f.values + dst;
        uint32_t result = RANGE_NUMBER;
        switch (op) {
        case OP_GET_BY_VAL: {
            uint32_t r = p[2];
            if (r >= RANGE_REGS || p[3] != span->index ||
                (f.state[r] && f.state[r] != RANGE_VIEW) ||
                !range_load(vm, cage, regs[r], span, d, base, length, count)) return 0;
            f.state[r] = RANGE_VIEW;
            seq.size = RANGE_STEPS;
            break;
        }
        case OP_GET_GLOBAL_BY_ID8: case OP_GET_GLOBAL_BY_ID:
            result = init_object_slot(cage, vm->global_obj, ics + p[OP_LENGTHS[op] - 1]);
            if (!result) return 0;
            break;
        case OP_GET_BY_ID8: case OP_GET_BY_ID: {
            uint32_t owner = range_object(&f, p[2]);
            if (!owner) return 0;
            result = init_object_slot(cage, owner, ics + p[OP_LENGTHS[op] - 1]);
            if (!result) return 0;
            break;
        }
        case OP_CALL_PROP1: case OP_CALL_PROP1_8: case OP_CALL_THIS1: {
            uint32_t fn = range_object(&f, p[2]);
            if (fn && op != OP_CALL_THIS1) fn = init_object_slot(cage, fn, ics + p[OP_LENGTHS[op] - 1]);
            uint8_t arg = p[op == OP_CALL_THIS1 ? 4 : 3];
            a = range_read(&f, regs, arg);
            uint32_t id = range_native(cage, fn);
            if (!a || !range_math(d, a, id)) return 0;
            range_note(&seq, (RangeStep){OP_CALL_THIS1, dst, arg, 0, id, 0});
            break;
        }
        case OP_CALL_THIS2: case OP_CALL_PROP2: case OP_CALL_PROP2_8: {
            uint32_t fn = range_object(&f, p[2]);
            if (fn && op != OP_CALL_THIS2) fn = init_object_slot(cage, fn, ics + p[OP_LENGTHS[op] - 1]);
            uint32_t bid = range_native(cage, fn);
            if (bid != BID_MATH_MAX && bid != BID_MATH_MIN) return 0;
            unsigned first = op == OP_CALL_THIS2 ? 4 : 3;
            a = range_read(&f, regs, p[first]);
            b = range_read(&f, regs, p[first + 1]);
            if (!a || !b) return 0;
            range_minmax(d, a, b, bid);
            range_note(&seq, (RangeStep){OP_CALL_THIS2, dst, p[first], p[first + 1], bid, 0});
            break;
        }
        case OP_LOAD_ZERO: case OP_LOAD_ONE: case OP_LOAD_I8: case OP_LOAD_I16:
        case OP_LOAD_I32: case OP_LOAD_CONST_F64: {
            double x = op == OP_LOAD_ZERO ? 0 : op == OP_LOAD_ONE ? 1 :
                op == OP_LOAD_I8 ? (int8_t)p[2] : op == OP_LOAD_I16 ? rd_i16(p + 2) :
                op == OP_LOAD_I32 ? rd_i32(p + 2) : vm->consts[rd_u16(p + 2)];
            range_splat(d, x);
            range_note(&seq, (RangeStep){OP_LOAD_CONST_F64, dst, 0, 0, 0, x});
            break;
        }
        case OP_NEG: case OP_ADD_I8_N: {
            a = range_read(&f, regs, p[2]);
            if (!a) return 0;
            double delta = op == OP_NEG ? 0 : (int8_t)p[3];
            range_unary(d, a, op, delta);
            range_note(&seq, (RangeStep){op, dst, p[2], 0, 0, delta});
            break;
        }
        case OP_ADD: case OP_ADD_N:
            /* An isolated running sum is allowed once, in original order.
             * Store every prefix in case a later branch splits this group. */
            if (dst == p[2] && !f.state[dst]) {
                if (regs[dst] >= FIRST_TAG_BITS || p[3] == dst) return 0;
                b = range_read(&f, regs, p[3]);
                if (!b) return 0;
                double sum = u64_to_f64(regs[dst]);
                for (unsigned j = 0; j < RANGE_LANES / 2; ++j) {
                    double first = sum + b->pair[j][0];
                    sum = first + b->pair[j][1];
                    d->pair[j] = (float64x2_t){first, sum};
                }
                result = RANGE_SUM;
                reduced = 1;
                break;
            }
            IBEX_FALLTHROUGH;
        case OP_SUB: case OP_SUB_N:
        case OP_MUL: case OP_MUL_N: case OP_DIV: case OP_DIV_N:
            a = range_read(&f, regs, p[2]);
            b = range_read(&f, regs, p[3]);
            if (!a || !b) return 0;
            range_note(&seq, (RangeStep){op, dst, p[2], p[3], 0, 0});
            range_binary(d, a, b, op);
            break;
        default: return 0;
        }
        if (range_locked(f.state[dst])) return 0;
        f.state[dst] = result;
        f.writes |= 1u << dst;
        p += OP_LENGTHS[op];
    }
    if (p != span->tail) return 0;
    const RangeValues *value = NULL;
    if (span->data) {
        value = range_read(&f, regs, p[3]);
        if (!value || range_locked(f.state[span->saved])) return 0;
    } else if (!reduced) return 0;
    range_write(&f, span, regs, value, base, count);
    if (count == RANGE_LANES && !reduced && value && seq.size < RANGE_STEPS && limit >= 2 * RANGE_LANES) {
        return range_repeat(&f, span, &seq, value, regs, base, length, limit);
    }
    return count;
}

/* @ref LLP 0001#8 — return the number of completed backedges. Leave
 * one tick for the ordinary handler and bound retries on split paths. */
static __attribute__((noinline)) uint32_t numeric_range(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs,
    const uint8_t *head, uint32_t budget
) {
    const uint8_t *test = head + OP_LEN_GET_LENGTH;
    if (*test != OP_JLESS8 || test[2] != head[1] || (int8_t)test[3] <= 0 || budget <= RANGE_LANES) return 0;
    /* Check the forward exit and its matching unconditional backedge.
     * Forward decoding must subsequently land on the exact tail. */
    const uint8_t *exit = test + OP_LEN_JLESS8;
    if (*exit != OP_JMP && *exit != OP_JMP8) return 0;
    int32_t rel = *exit == OP_JMP8 ? (int8_t)exit[1] : rd_i16(exit + 1);
    /* The exit must leave space for the longest tail we inspect.
     * The forward branch and its target have already been verified. */
    if (rel < (int32_t)(OP_LEN_JMP + 2 * OP_LEN_ADD_I8_N + OP_LEN_PUT_BY_VAL)) return 0;
    const uint8_t *end = exit + rel;
    if (*(end - OP_LEN_JMP8) == OP_JMP8 && (int8_t)end[-1] == head - (end - OP_LEN_JMP8))
        end -= OP_LEN_JMP8;
    else if (*(end - OP_LEN_JMP) == OP_JMP && rd_i16(end - 2) == head - (end - OP_LEN_JMP))
        end -= OP_LEN_JMP;
    else return 0;
    uint8_t i = test[1], out = head[2], len = head[1];
    if (i >= RANGE_REGS || len >= RANGE_REGS || i == len || out == len || i == out) return 0;
    /* Try on entry, once the first iteration has warmed the caches,
     * and then just once per group after a miss. */
    uint32_t base;
    if (!scan_index(regs[i], &base) || (base && base % RANGE_LANES != 1u)) return 0;

    /* Either one indexed store, optionally saving i+1, or a reduction
     * with no store. Both finish with the induction variable increment. */
    const uint8_t *step = end - OP_LEN_ADD_I8_N;
    if (*step != OP_ADD_I8_N || step[1] != i || step[2] != i || step[3] != 1) return 0;
    uint8_t saved = i;
    const uint8_t *store = step;
    if (*(step - OP_LEN_PUT_BY_VAL) == OP_PUT_BY_VAL) {
        store -= OP_LEN_PUT_BY_VAL;
    } else if (*(step - OP_LEN_ADD_I8_N) == OP_ADD_I8_N &&
               *(step - OP_LEN_ADD_I8_N - OP_LEN_PUT_BY_VAL) == OP_PUT_BY_VAL) {
        const uint8_t *save = step - OP_LEN_ADD_I8_N;
        saved = save[1];
        if (saved == i || saved == out || saved >= RANGE_REGS || save[2] != i || save[3] != 1) return 0;
        store = save - OP_LEN_PUT_BY_VAL;
    }
    /* @ref LLP 0015#4.1 — only a plain fixed view over private bytes.
     * The pointer does not escape this fuel grant. */
    NumericView view;
    uint8_t *data = NULL;
    if (store != step) {
        if (store[1] != out || store[2] != i) return 0;
        data = fixed_writable(vm, cage, regs[out], &view);
        if (!data || (view.kind != 8 && view.kind != 7)) return 0;
    } else if (!fixed_view(vm, cage, regs[out], &view)) return 0;
    if (rd_u32(cage + (uint32_t)regs[out] + OFF_TA_PROPS) ||
        (rd_u32(cage + (uint32_t)regs[out]) & FLAG_TA_CUSTOM_PROTO)) return 0;
    NumericRange span = {test + test[3], store, data, i, len, out, saved, view.width};
    uint32_t done = 0, splits = 0;
    while (done <= 16384 - RANGE_LANES && budget - done > RANGE_LANES &&
           (uint64_t)base + 8 <= view.length) {
        uint32_t limit = budget - done - 1;
        if (limit > 16384 - done) limit = 16384 - done;
        if (limit > view.length - base) limit = view.length - base;
        uint32_t n = range_block(vm, cage, ics, regs, &span, base, view.length, limit);
        if (!n) break;
        done += n;
        base += n;
        if (n < RANGE_LANES / 4 && ++splits == 3) break;
    }
    return done;
}

/* @ref LLP 0001#8 — the current backedge has already been paid.
 * Copy in program order, including between overlapping views. Leave
 * a complete iteration before the next exit or poll for temporaries. */
static __attribute__((noinline)) uint32_t copy_byte_run(
    const VmState *vm, const uint8_t *cage, uint64_t *regs,
    const uint8_t *head, const uint8_t *latch, uint32_t budget
) {
    uint8_t i = head[1], limit = head[2];
    uint32_t pos, end;
    if (vm->gc_stress || budget <= 2 || i == limit || !scan_index(regs[i], &pos) ||
        !scan_index(regs[limit], &end) || pos + 2 >= end || (int8_t)head[3] <= 0 ||
        latch - head < head[3]) return 0;
    const uint8_t *p = head + head[3];
    IndexScan scan = { .count = end - pos };
    scan_mark(scan.inputs, i);
    scan_mark(scan.inputs, limit);
    int loaded = *p == OP_LOAD_CELL;
    /* The object loaded on the previous iteration is not a proof.
     * Read the current captured value after any possible refill. */
    uint8_t dest = 0;
    uint64_t receiver = 0;
    if (loaded) {
        uint64_t cell = regs[p[2]];
        if ((cell & PTAG_MASK) != PTAG_CELL || !(uint32_t)cell ||
            cage[(uint32_t)cell] != CELL_UPVAL_CELL) return 0;
        uint32_t sv = rd_u32(cage + (uint32_t)cell + OFF_UPVAL_VALUE);
        if ((sv & STAG_MASK) != STAG_OBJECT) return 0;
        receiver = unpack_sv(cage, sv);
        dest = p[1];
        scan_mark(scan.inputs, p[2]);
        scan_mark(scan.outputs, dest);
        p += OP_LEN_LOAD_CELL;
    }
    uint8_t key = i;
    int64_t first = pos;
    int sub = *p == OP_SUB || *p == OP_SUB_N;
    if (sub || *p == OP_ADD || *p == OP_ADD_N) {
        uint8_t base;
        if (p[2] == i) base = p[3];
        else if (!sub && p[3] == i) base = p[2];
        else return 0;
        uint32_t offset;
        if (base == i || !scan_index(regs[base], &offset)) return 0;
        first += sub ? -(int64_t)offset : (int64_t)offset;
        key = p[1];
        scan_mark(scan.inputs, base);
        scan_mark(scan.outputs, key);
        p += OP_LEN_ADD;
    }
    if (*p != OP_GET_BY_VAL || p[3] != key || p[2] == i) return 0;
    uint8_t src = p[2], value = p[1];
    scan_mark(scan.outputs, value);
    p += OP_LEN_GET_BY_VAL;
    if (*p != OP_PUT_BY_VAL || p[2] != i || p[3] != value) return 0;
    if (loaded) {
        if (p[1] != dest || key == dest || value == dest) return 0;
    } else {
        dest = p[1];
        if (dest == i) return 0;
        scan_mark(scan.inputs, dest);
        receiver = regs[dest];
    }
    if (src != dest) scan_mark(scan.inputs, src);
    p += OP_LEN_PUT_BY_VAL;
    if ((*p != OP_INC_DEC && *p != OP_ADD_I8_N) || p[1] != i || p[2] != i ||
        p[3] != 1 || p + OP_LEN_INC_DEC != latch || !scan_disjoint(&scan)) return 0;
    /* A byte store cannot change the cells or the loop inputs. */
    NumericView view;
    uint8_t *dst = fixed_writable(vm, cage, receiver, &view);
    if (!dst || (view.kind != 0 && view.kind != 2) || pos >= view.length) return 0;
    if (scan.count > view.length - pos) scan.count = view.length - pos;
    const uint8_t *bytes = scan_bytes(vm, cage, src == dest ? receiver : regs[src], first, &scan.count);
    if (!bytes || scan.count < 2) return 0;
    if (scan.count > budget) scan.count = budget;
    if (scan.count > 257) scan.count = 257;
    uint32_t n = scan.count - 1;
    for (uint32_t j = 0; j < n; ++j) dst[pos + j] = bytes[j];
    regs[i] = f64_to_u64((double)(pos + n));
    return n;
}
#endif
