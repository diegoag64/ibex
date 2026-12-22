#ifdef IBEX_FAST_NUMERIC_STEPS
/* @ref LLP 0001#8 — guarded primitive stream on the current backedge grant.
 * Only the two existing short edges call this helper. It builds bounded,
 * non-executable data on the stack, never a persistent instruction stream.
 * Reject the entire batch before any side effect if a guard fails. */
enum { XFER_MAX = 48, XFER_REGS = 64, XFER_INVARIANT = 64, XFER_VARIABLE = 65 };
enum {
    XF_LOAD,
    XF_MOV,
    XF_ADD,
    XF_ADDI,
    XF_MUL,
    XF_SUB,
    XF_AND,
    XF_LESS,
    XF_CHOOSE,
    XF_READ,
    XF_WRITE,
    XF_PUT,
    XF_TRUTH
};
typedef struct {
    uint8_t tag, dst, a, b;
    uint8_t width, kind, le;
    uint32_t size;
    union {
        uint64_t literal;
        int32_t number, choices[2];
        const uint8_t *read;
        uint8_t *write;
    };
} TransferStep;
typedef struct {
    TransferStep seq[XFER_MAX];
    uint8_t n;
} Transfer;

IBEX_ALWAYS_INLINE int transfer_start(const uint8_t *p) {
    return *p == OP_GET_BY_ID8 || (*p == OP_MOV && p[3] == OP_GET_BY_ID8) ||
           (*p == OP_LOAD_I8 && (p[3] == OP_JLESS_N8 || p[3] == OP_JLESS8));
}
/* A branch selecting an integer literal on either arm can be evaluated
 * as a numeric choice. Both arms must write the same register and rejoin
 * at the next instruction without intervening effects. */
static int transfer_literal(const uint8_t *p, const uint8_t *end, int32_t *out) {
    if (p >= end || end - p < OP_LENGTHS[*p]) return 0;
    switch (*p) {
    case OP_LOAD_ONE: *out = 1; break;
    case OP_LOAD_ZERO: *out = 0; break;
    case OP_LOAD_I8: *out = (int8_t)p[2]; break;
    case OP_LOAD_I16: *out = rd_i16(p + 2); break;
    case OP_LOAD_I32: *out = (int32_t)rd_u32(p + 2); break;
    default: return 0;
    }
    return OP_LENGTHS[*p];
}

/* Resolve each invariant read against the live PIC. Track which input
 * register supplied each receiver, native function and byte order. None
 * of those registers may be overwritten by the loop or its backedge.
 * @ref LLP 0015#4.1 — borrow only checked, fixed, nonshared buffers. */
static __attribute__((noinline)) int transfer_plan(const VmState *vm, const uint8_t *cage,
                                                   const uint64_t *regs, const Pic4 *ics,
                                                   const uint8_t *start, const uint8_t *end,
                                                   Transfer *t) {
    uint64_t changed = 0, frozen = 0;
    uint8_t source[XFER_REGS];
    uint64_t constants[XFER_REGS];
    for (unsigned i = 0; i < XFER_REGS; ++i)
        source[i] = i;
    unsigned count = 0, native = 0;
    for (const uint8_t *p = start; p < end;) {
        if (count >= XFER_MAX) return 0;
        TransferStep *s = t->seq + count;
        unsigned off = OP_LENGTHS[*p], dst = p[1];
        uint8_t origin = XFER_VARIABLE;
        uint64_t literal = 0;
        int write = 1;
        s->dst = dst;
#define XF_BIT(r) (UINT64_C(1) << ((r) & 63u))
#define XF_BORROW(r, out)                                                                                \
    do {                                                                                                 \
        unsigned reg_ = (r);                                                                             \
        if (reg_ >= XFER_REGS || source[reg_] == XFER_VARIABLE) return 0;                                \
        if (source[reg_] == XFER_INVARIANT)                                                              \
            (out) = constants[reg_];                                                                     \
        else {                                                                                           \
            frozen |= XF_BIT(source[reg_]);                                                              \
            (out) = regs[source[reg_]];                                                                  \
        }                                                                                                \
    } while (0)
        switch (*p) {
        case OP_LOAD_ZERO: literal = f64_to_u64(0.0); goto load;
        case OP_LOAD_ONE: literal = f64_to_u64(1.0); goto load;
        case OP_LOAD_I8: literal = f64_to_u64((int8_t)p[2]); goto load;
        case OP_LOAD_I16: literal = f64_to_u64(rd_i16(p + 2)); goto load;
        case OP_LOAD_I32: literal = f64_to_u64((int32_t)rd_u32(p + 2)); goto load;
        case OP_LOAD_TRUE: literal = ETAG_TRUE; goto load;
        case OP_LOAD_FALSE: literal = ETAG_FALSE; goto load;
        case OP_LOAD_UNDEF: literal = ETAG_UNDEFINED; goto load;
        case OP_GET_BY_ID8:
        case OP_GET_BY_ID: {
            uint64_t recv;
            XF_BORROW(p[2], recv);
            if ((recv & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)recv] != CELL_OBJECT ||
                !inline_pic_get_obj(vm, cage, recv, ics + p[off - 1], &literal))
                return 0;
        }
        load:
            origin = XFER_INVARIANT;
            s->tag = XF_LOAD;
            s->literal = literal;
            break;
        case OP_MOV:
            if (p[2] >= XFER_REGS) return 0;
            origin = source[p[2]];
            if (origin == XFER_INVARIANT) literal = constants[p[2]];
            s->tag = XF_MOV;
            s->a = p[2];
            break;
        case OP_ADD_N:
        case OP_ADD: s->tag = XF_ADD; goto binary;
        case OP_MUL_N:
        case OP_MUL: s->tag = XF_MUL; goto binary;
        case OP_SUB_N:
        case OP_SUB:
            s->tag = XF_SUB;
        binary:
            s->a = p[2];
            s->b = p[3];
            break;
        case OP_ADD_I8_N:
        case OP_INC_DEC:
            s->tag = XF_ADDI;
            s->a = p[2];
            s->number = (int8_t)p[3];
            break;
        case OP_BIT_AND_I8_N:
        case OP_BIT_AND_U16_N:
            s->tag = XF_AND;
            s->a = p[2];
            s->number = *p == OP_BIT_AND_I8_N ? (int8_t)p[3] : rd_u16(p + 3);
            break;
        case OP_JLESS_N8:
        case OP_JLESS8:
            off = p[3];
            if (off >= 128 || !off || off > end - p) return 0;
            s->tag = XF_LESS;
            s->a = dst;
            s->b = p[2];
            write = 0;
            break;
        case OP_JTRUE8:
        case OP_JFALSE8:
        case OP_JSTRICT_EQ_I8_8:
        case OP_JSTRICT_NEQ_I8_8: {
            const uint8_t *q = p + off;
            int truth = *p == OP_JTRUE8 || *p == OP_JFALSE8;
            int took = *p == OP_JTRUE8 || *p == OP_JSTRICT_EQ_I8_8;
            unsigned jump = p[off - 1];
            int left = transfer_literal(q, end, s->choices + !took);
            if (!left || end - q < left + OP_LEN_JMP8 || q[left] != OP_JMP8 ||
                jump != off + left + OP_LEN_JMP8)
                return 0;
            const uint8_t *alt = p + jump;
            int right = transfer_literal(alt, end, s->choices + took);
            if (!right || q[left + 1] != OP_LEN_JMP8 + right || q[1] != alt[1]) return 0;
            s->tag = truth ? XF_TRUTH : XF_CHOOSE;
            s->a = dst;
            s->b = p[2];
            off = jump + right;
            dst = s->dst = q[1];
            break;
        }
        case OP_CALL_THIS1:
        case OP_CALL_THIS2:
        case OP_CALL: {
            unsigned argc = *p == OP_CALL ? p[3] : (*p == OP_CALL_THIS1 ? 1u : 2u);
            unsigned base = p[2];
            unsigned receiver = *p == OP_CALL ? base + 1 : p[3];
            uint64_t callee, recv, endian = ETAG_UNDEFINED;
            XF_BORROW(base, callee);
            XF_BORROW(receiver, recv);
            unsigned bid = interp_native_id(cage, callee);
            if (!bid || rd_u32(cage + (uint32_t)callee + OFF_NF_BOUND_CAP)) return 0;
            int store = bid >= BID_DATAVIEW_SET_INT8 && bid <= BID_DATAVIEW_SET_FLOAT64;
            if (!store && !(bid >= BID_DATAVIEW_GET_INT8 && bid <= BID_DATAVIEW_GET_FLOAT64)) return 0;
            if (argc < (unsigned)(store + 1) || argc > 3) return 0;
            s->kind = bid - (store ? BID_DATAVIEW_SET_INT8 : BID_DATAVIEW_GET_INT8);
            s->width = dataview_width(s->kind);
            s->a = *p == OP_CALL ? base + 2 : p[4];
            if (argc > (unsigned)(store + 1)) {
                unsigned r = *p == OP_CALL ? base + 3 + store : p[5];
                XF_BORROW(r, endian);
            }
            if (endian != ETAG_TRUE && endian != ETAG_FALSE && endian != ETAG_UNDEFINED) return 0;
            s->le = endian == ETAG_TRUE;
            if (store) {
                uint32_t handle, offset, cap;
                uint8_t *data;
                if (!dataview_range(vm, cage, recv, &handle, &offset, &s->size) ||
                    !ept_resolve_buffer_rw(vm, handle, &data, &cap) || offset + s->size > cap)
                    return 0;
                s->write = data + offset;
                s->b = *p == OP_CALL ? base + 3 : p[5];
                s->tag = XF_WRITE;
                origin = XFER_INVARIANT;
                literal = ETAG_UNDEFINED;
            } else {
                if (!dataview_bytes(vm, cage, recv, &s->read, &s->size)) return 0;
                s->tag = XF_READ;
            }
            ++native;
            break;
        }
        case OP_PUT_BY_VAL: {
            uint64_t recv;
            XF_BORROW(dst, recv);
            NumericView v;
            s->write = fixed_writable(vm, cage, recv, &v);
            if (!s->write || v.kind > 8 || v.kind == 2) return 0;
            s->size = v.length;
            s->width = v.width;
            s->kind = v.kind < 2 ? v.kind : v.kind - 1;
            s->a = p[2];
            s->b = p[3];
            s->le = 1;
            s->tag = XF_PUT;
            write = 0;
            break;
        }
        default: return 0;
        }
        if (write) {
            if (dst >= XFER_REGS) return 0;
            changed |= XF_BIT(dst);
            source[dst] = origin;
            if (origin == XFER_INVARIANT) constants[dst] = literal;
        }
        p += off;
        ++count;
    }
    if (*end == OP_INC_AND_JLESS_N8) {
        if (end[1] >= XFER_REGS) return 0;
        changed |= XF_BIT(end[1]);
    }
    t->n = count;
    return native && !(changed & frozen);
#undef XF_BIT
#undef XF_BORROW
}

/* @ref LLP 0001#8 — straight primitive streams without any observer.
 * Assign a value slot to each definition. Recurrent inputs must be
 * numeric inductions. Prove every address and final integer result
 * before the first write. Aliasing is intentionally okay:
 * the remaining loads and stores execute in original program order. */
enum { SERIES_SLOTS = XFER_REGS + XFER_MAX };
typedef struct {
    uint32_t first, last;
} SeriesRange;
typedef struct {
    double v[SERIES_SLOTS];
    SeriesRange span[SERIES_SLOTS];
    uint8_t slot[XFER_REGS];
    uint8_t affine[SERIES_SLOTS], numeric[SERIES_SLOTS], needed[SERIES_SLOTS];
    uint8_t choice[XFER_MAX];
    uint32_t step[XFER_MAX], count;
    uint64_t outputs, inputs, increments;
    unsigned index, hidden, advance[XFER_REGS];
} Series;
IBEX_ALWAYS_INLINE int series_range(uint64_t raw, SeriesRange *r) {
    uint32_t n;
    if (raw >= UINT64_C(0x41e0000000000000) || !dataview_index(raw, &n)) return 0;
    *r = (SeriesRange){n, n};
    return 1;
}
IBEX_ALWAYS_INLINE void series_bind(Series *s, unsigned i, uint64_t value) {
    // Tagged constants are copied as bits and never reach numeric operations.
    memcpy(s->v + i, &value, 8);
    s->numeric[i] = value < FIRST_TAG_BITS;
    s->affine[i] = series_range(value, s->span + i);
}
/* Both the boundary and every stream stride must be immutable within a
 * lap. A register can advance once or be an input, never both. */
static int series_header(Series *v, const Transfer *body, const uint64_t *r, const uint8_t *end,
                         uint32_t budget) {
    if (budget < 8u) return 0;
    uint64_t increments = 0, assigned = 0, frozen = 0;
    uint32_t index = 0, step = 1;
    SeriesRange limit, ix;
    if (*end == OP_INC_AND_JLESS_N8) {
        index = end[1];
        if (index >= XFER_REGS || end[2] >= XFER_REGS || index == end[2] ||
            !series_range(r[end[2]], &limit))
            return 0;
        frozen = UINT64_C(1) << end[2];
        increments = UINT64_C(1) << index;
        v->advance[index] = 1;
    } else {
        uint64_t constants = 0;
        uint32_t literal[XFER_REGS];
        int test = 0;
        for (unsigned i = 0; i < body->n; i++) {
            const TransferStep *s = body->seq + i;
            unsigned d = s->dst;
            if (s->tag == XF_LESS) {
                unsigned b = s->b;
                index = s->a;
                if (test || index >= XFER_REGS || b >= XFER_REGS || (assigned & (UINT64_C(1) << index)))
                    return 0;
                uint64_t bit = UINT64_C(1) << b;
                if (constants & bit)
                    limit = (SeriesRange){literal[b], literal[b]};
                else {
                    if ((bit & assigned) || !series_range(r[b], &limit)) return 0;
                    frozen = bit;
                }
                test = 1;
                continue;
            }
            if (!test && s->tag != XF_LOAD) return 0;
            if (s->tag == XF_PUT) continue;
            uint64_t bit = UINT64_C(1) << d;
            if (increments & bit) return 0;
            if (s->tag == XF_LOAD) {
                SeriesRange y;
                if (series_range(s->literal, &y)) {
                    literal[d] = y.first;
                    constants |= bit;
                } else
                    constants &= ~bit;
            } else {
                unsigned add = 0;
                if (!(assigned & bit) && s->a == d) {
                    if (s->tag == XF_ADDI && s->number > 0)
                        add = (unsigned)s->number;
                    else if (s->tag == XF_ADD && s->b < XFER_REGS && (constants & (UINT64_C(1) << s->b)))
                        add = literal[s->b];
                }
                if (add) {
                    increments |= bit;
                    v->advance[d] = add;
                }
                constants &= ~bit;
            }
            assigned |= bit;
        }
        if (!test || !(increments & (UINT64_C(1) << index))) return 0;
        step = v->advance[index];
    }
    if (!series_range(r[index], &ix) || limit.first <= ix.first) return 0;
    // Leave the final non-taken increment to the ordinary dispatcher.
    unsigned n = (limit.first - ix.first - 1u) / step + (*end != OP_INC_AND_JLESS_N8);
    if (n > 65536u) n = 65536u;
    if (n > budget - 1u) n = budget - 1u;
    if (n < 6u) return 0;
    v->count = n;
    for (uint64_t mask = increments; mask; mask &= mask - 1) {
        unsigned i = __builtin_ctzll(mask);
        series_bind(v, i, r[i]);
        if (!v->affine[i] || v->span[i].first + (uint64_t)v->advance[i] * n > INT32_MAX) return 0;
        v->span[i].last += v->advance[i] * (n - 1);
    }
    v->inputs = frozen;
    v->increments = increments;
    v->index = index;
    v->hidden = *end == OP_INC_AND_JLESS_N8;
    return 1;
}

/* A single ordered integer read followed by a matching write admits a
 * copy only when the two validated intervals do not overlap. */
static int series_copy(Series *v, const Transfer *body, unsigned a, unsigned b) {
    const TransferStep *from = body->seq + a, *to = body->seq + b;
    if (from->tag != XF_READ || (to->tag != XF_PUT && to->tag != XF_WRITE) || to->b != XFER_REGS + a ||
        from->kind > 5 || to->kind > 5 || from->width != to->width || v->step[a] != from->width ||
        v->step[b] != to->width)
        return 0;
    size_t len = (size_t)v->count * from->width;
    const uint8_t *src = from->read;
    uint8_t *dst = to->write;
    if ((uintptr_t)src < (uintptr_t)dst + len && (uintptr_t)dst < (uintptr_t)src + len) return 0;
    v->v[XFER_REGS + a] = dataview_number(src + len - from->width, from->kind, from->le);
    if (from->width == 1 || from->le == to->le)
        memcpy(dst, src, len);
    else if (from->width == 4) {
        for (size_t i = 0; i < len; i += 4) {
            uint32_t raw = __builtin_bswap32(rd_u32(src + i));
            memcpy(dst + i, &raw, 4);
        }
    } else {
        for (size_t i = 0; i < len; i += 2) {
            uint16_t raw = __builtin_bswap16(rd_u16(src + i));
            memcpy(dst + i, &raw, 2);
        }
    }
    return 1;
}

/* Each span is a nondecreasing affine sequence of nonnegative int32
 * values. Endpoints prove all intermediate results and the last byte of
 * every access. Products require one constant input. Other arithmetic
 * stays binary64 and cannot justify an address. */
static __attribute__((noinline)) int series_plan(Series *v, Transfer *body, const uint64_t *r,
                                                 const uint8_t *end, uint32_t budget) {
    if (!series_header(v, body, r, end, budget)) return 0;
    unsigned n = v->count;
    uint64_t read = v->increments, written = 0;
    memset(v->needed, 0, sizeof(v->needed));
    for (unsigned i = 0; i < XFER_REGS; i++)
        v->slot[i] = i;
    for (unsigned i = 0; i < body->n; i++) {
        TransferStep *s = &body->seq[i];
        unsigned op = s->tag, d = s->dst, id = XFER_REGS + i;
        if (op == XF_LESS) {
            if (v->hidden) return 0;
            continue;
        }
        if (op == XF_LOAD) {
            series_bind(v, id, s->literal);
        } else {
            unsigned a = s->a, b = 0;
            int pair = op == XF_ADD || op == XF_SUB || op == XF_MUL || op == XF_WRITE || op == XF_PUT;
            if (a >= XFER_REGS || (pair && s->b >= XFER_REGS)) return 0;
            a = s->a = v->slot[a];
            if (pair) b = s->b = v->slot[s->b];
#define SERIES_INIT(reg_)                                                                                \
    do {                                                                                                 \
        unsigned k_ = (reg_);                                                                            \
        if (k_ < XFER_REGS && !(read & (UINT64_C(1) << k_))) {                                           \
            series_bind(v, k_, r[k_]);                                                                   \
            read |= UINT64_C(1) << k_;                                                                   \
        }                                                                                                \
    } while (0)
            SERIES_INIT(a);
            if (pair) SERIES_INIT(b);
#undef SERIES_INIT
            if (op == XF_MOV) {
                id = a;
            } else {
                if (!v->numeric[a] || (pair && !v->numeric[b])) return 0;
                v->numeric[id] = 1;
                v->affine[id] = 0;
                if (op == XF_READ || op == XF_WRITE || op == XF_PUT) {
                    if (!v->affine[a]) return 0;
                    SeriesRange addr = v->span[a];
                    uint32_t delta = (addr.last - addr.first) / (n - 1);
                    if (op == XF_PUT) {
                        if (addr.last >= s->size || addr.last > INT32_MAX / s->width) return 0;
                        s->write += addr.first * s->width;
                        delta *= s->width;
                    } else {
                        if (addr.last + s->width > s->size) return 0;
                        if (op == XF_WRITE)
                            s->write += addr.first;
                        else
                            s->read += addr.first;
                    }
                    v->step[i] = delta;
                    if (op == XF_WRITE) series_bind(v, id, ETAG_UNDEFINED);
                    if (op == XF_PUT) continue;
                } else if (v->affine[a] && (!pair || v->affine[b])) {
                    SeriesRange x = v->span[a], y = pair ? v->span[b] : (SeriesRange){0, 0};
                    uint64_t lo = UINT64_MAX, hi = UINT64_MAX;
                    if (op == XF_ADD) {
                        lo = (uint64_t)x.first + y.first;
                        hi = (uint64_t)x.last + y.last;
                    } else if (op == XF_SUB && x.first >= y.first && x.last >= y.last) {
                        lo = x.first - y.first;
                        hi = x.last - y.last;
                    } else if (op == XF_MUL && (x.first == x.last || y.first == y.last)) {
                        lo = (uint64_t)x.first * y.first;
                        hi = (uint64_t)x.last * y.last;
                    } else if (op == XF_ADDI) {
                        lo = (int64_t)x.first + s->number;
                        hi = (int64_t)x.last + s->number;
                    }
                    if (lo <= hi && hi <= INT32_MAX) {
                        v->span[id] = (SeriesRange){lo, hi};
                        v->affine[id] = 1;
                    }
                }
            }
        }
        written |= UINT64_C(1) << d;
        v->slot[d] = id;
    }
    if (written & ((read & ~v->increments) | v->inputs)) return 0;
    if (v->hidden && (written & v->increments)) return 0;
    v->outputs = written;
    for (uint64_t mask = written; mask; mask &= mask - 1) {
        unsigned slot = v->slot[__builtin_ctzll(mask)];
        if (!v->affine[slot]) v->needed[slot] = 1;
    }
    // Keep ordered writes, their producers and observable non-affine results.
    for (unsigned i = body->n; i--;) {
        TransferStep *s = &body->seq[i];
        unsigned op = s->tag;
        int keep = op == XF_WRITE || op == XF_PUT ||
                   (op != XF_MOV && op != XF_LOAD && op != XF_LESS && v->needed[XFER_REGS + i]);
        v->choice[i] = keep;
        if (!keep) continue;
        if (op != XF_WRITE && op != XF_PUT && op != XF_READ) v->needed[s->a] = 1;
        if (op == XF_WRITE || op == XF_PUT || op == XF_ADD || op == XF_SUB || op == XF_MUL)
            v->needed[s->b] = 1;
    }
    return 1;
}
static __attribute__((noinline)) uint32_t series_run(Series *v, Transfer *body, uint64_t *r) {
    uint8_t kept[XFER_MAX];
    unsigned active = 0;
    for (unsigned i = 0; i < body->n; i++)
        if (v->choice[i]) kept[active++] = i;
    double *q = v->v;
    if (active == 2 && series_copy(v, body, kept[0], kept[1])) goto publish;
    for (unsigned j = 0; j < v->count; j++) {
        for (uint64_t mask = v->increments; mask; mask &= mask - 1) {
            unsigned k = __builtin_ctzll(mask);
            q[k] = (double)(v->span[k].first + v->advance[k] * j);
        }
        for (unsigned m = 0; m < active; m++) {
            unsigned i = kept[m], d = XFER_REGS + i;
            const TransferStep *s = &body->seq[i];
            switch (s->tag) {
            case XF_ADD: q[d] = q[s->a] + q[s->b]; break;
            case XF_SUB: q[d] = q[s->a] - q[s->b]; break;
            case XF_MUL: q[d] = q[s->a] * q[s->b]; break;
            case XF_ADDI: q[d] = q[s->a] + s->number; break;
            case XF_AND: q[d] = js_to_i32(q[s->a]) & s->number; break;
            case XF_CHOOSE: q[d] = s->choices[q[s->a] == (int8_t)s->b]; break;
            case XF_TRUTH: {
                // series_plan proved a number. Both signed zeros and NaN are falsy.
                double x = q[s->a];
                q[d] = s->choices[x != 0.0 && x == x];
                break;
            }
            case XF_READ: q[d] = dataview_number(s->read + j * v->step[i], s->kind, s->le); break;
            case XF_WRITE:
            case XF_PUT:
                dataview_store_number(s->write + j * v->step[i], s->kind, s->le,
                                      u64_to_f64(f64_to_u64(q[s->b])));
                break;
            }
        }
    }
publish:
    for (uint64_t mask = v->outputs; mask; mask &= mask - 1) {
        unsigned i = __builtin_ctzll(mask), id = v->slot[i];
        if (v->affine[id])
            r[i] = f64_to_u64((double)v->span[id].last);
        else if (v->numeric[id])
            r[i] = f64_to_u64(q[id]);
        else
            memcpy(&r[i], &q[id], 8);
    }
    if (v->hidden) r[v->index] = f64_to_u64((double)(v->span[v->index].first + v->count));
    return v->count;
}
static __attribute__((noinline)) uint32_t transfer_series(Transfer *plan, uint64_t *r, const uint8_t *end,
                                                          uint32_t budget) {
    Series v;
    if (!series_plan(&v, plan, r, end, budget)) return 0;
    return series_run(&v, plan, r);
}

static __attribute__((noinline)) uint32_t transfer_loop(const VmState *vm, const uint8_t *cage,
                                                        uint64_t *r, const Pic4 *ics,
                                                        const uint8_t *start, const uint8_t *end,
                                                        uint32_t budget) {
    Transfer t;
    if (vm->gc_stress || budget < 8 || !transfer_plan(vm, cage, r, ics, start, end, &t)) return 0;
    return transfer_series(&t, r, end, budget);
}

static __attribute__((noinline)) ShortLoop run_stream_short(const VmState *vm, const uint8_t *cage,
                                                            uint64_t *regs, const uint8_t *ip,
                                                            uint32_t budget, DispatchCache *cache,
                                                            const Pic4 *ics) {
    const uint8_t *next = ip + (int8_t)ip[1];
    if (*next != OP_LOAD_I8) return run_short_loop(vm, cage, regs, ip, budget, cache);
    if (transfer_start(next)) budget -= transfer_loop(vm, cage, regs, ics, next, ip, budget);
    return (ShortLoop){next, budget};
}

static __attribute__((noinline)) const uint8_t *run_stream_column(const VmState *vm, uint8_t *cage,
                                                                  uint64_t *r, const uint8_t *p,
                                                                  const uint8_t *end, uint32_t *budget,
                                                                  const Pic4 *ics) {
    if (*p != OP_MOV && *p != OP_GET_BY_ID8) return column_walk(vm, cage, r, p, end, budget);
    uint64_t recv = r[p[2]];
    if ((recv & PTAG_MASK) == PTAG_OBJECT && rd_u32(cage + (uint32_t)recv + 4) == vm->dataview_shape_id)
        *budget -= transfer_loop(vm, cage, r, ics, p, end, *budget);
    return p;
}
#endif
