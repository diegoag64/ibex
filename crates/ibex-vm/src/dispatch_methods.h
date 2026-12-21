#ifdef IBEX_FAST_NUMERIC_STEPS
IBEX_ALWAYS_INLINE int method_call_op(uint8_t op) {
    static const uint8_t can[256] = {
        [OP_CALL0] = 1,      [OP_CALL1] = 1,        [OP_CALL2] = 1,        [OP_CALL3] = 1,
        [OP_CALL] = 1,       [OP_CALL_PROP0_8] = 1, [OP_CALL_PROP1_8] = 1, [OP_CALL_PROP2_8] = 1,
        [OP_CALL_PROP0] = 1, [OP_CALL_PROP1] = 1,   [OP_CALL_PROP2] = 1,   [OP_CALL_THIS0] = 1,
        [OP_CALL_THIS1] = 1, [OP_CALL_THIS2] = 1,
    };
    return can[op];
}

/* The backedge check guarantees room for the load and the next opcode. */
IBEX_ALWAYS_INLINE int method_loop_header(const uint8_t *pc) {
    return *pc == OP_GET_BY_ID8 && method_call_op(pc[OP_LEN_GET_BY_ID8]);
}

static __attribute__((noinline)) int append_candidate(const VmState *vm, const uint64_t *regs,
                                                      const uint8_t *p, const uint8_t *end,
                                                      DispatchCache *cache) {
    unsigned slot = ((uintptr_t)end >> 2) & 7;
    uint8_t *retry = &cache->retry_count[slot];
    uintptr_t *miss = &cache->skipped_loops[slot];
    if (*miss == (uintptr_t)end && *retry && --*retry != 0) return 0;
    *miss = (uintptr_t)end;
    *retry = 16;
    uint64_t receiver = regs[p[2]];
    if ((receiver & PTAG_MASK) != PTAG_OBJECT || vm->cage_base[(uint32_t)receiver] != CELL_ARRAY ||
        rd_u32(vm->cage_base + (uint32_t)receiver + 4) < 8u)
        return 0;
    for (; p < end; p += OP_LENGTHS[*p]) {
        if (!OP_LENGTHS[*p]) return 0;
        if (method_call_op(*p)) return 1;
    }
    return 0;
}

/* @ref LLP 0001#8 — guarded loop samples exist only under the current fuel grant.
 * All guards run before a terminal effect. A failed sample is retried at the
 * ordinary loop header, with its full budget and no registers published. */
enum { ML_REG = 64, ML_MAX = 48, ML_VALUES = 160, ML_DEPTH = 4, ML_LIMIT = 128 };
enum {
    ML_NONE,
    ML_FIELD,
    ML_ARRAY,
    ML_LENGTH,
    ML_CELL,
    ML_ADD,
    ML_SUB,
    ML_MUL,
    ML_INC,
    ML_EQ,
    ML_NE,
    ML_LT,
    ML_LE,
    ML_GT,
    ML_GE,
    ML_TRUTH,
    ML_TYPE,
    ML_AND,
    ML_OR,
    ML_XOR,
    ML_SHAPE,
    ML_CLOSURE,
    ML_EFFECT,
    ML_APPEND
};
typedef struct {
    uint8_t kind, a, b, d; // Operation, input slots and output slot.
    uint32_t shape, off;
    uint32_t expected; // 0 for a result, 1 for false, 2 for true
} MethodAccess;
typedef struct {
    uint8_t map[ML_REG], receiver, dst;
    uint32_t closure;
    const uint8_t *ip;
    const Pic4 *ics;
} MethodContext;
typedef struct {
    // Slot zero is undefined. Slots 1 through ML_REG start as the caller's
    // input registers. Each distinct result gets a new slot. Moves, arguments,
    // receiver bindings and returns only change the register maps.
    uint64_t v[ML_VALUES];
    MethodAccess accesses[ML_MAX];
    MethodContext frame[ML_DEPTH + 1];
    unsigned n, ids, calls;
    uint8_t writes[ML_REG], sources[ML_REG];
    unsigned write_count, carry_count;
    uint8_t carry[ML_REG];
    MethodAccess effect;
    uint32_t holder[ML_MAX];
    unsigned protos;
} MethodLoop;
typedef struct {
    uint8_t *slot;
    uint32_t sv;
} MethodWrite;
IBEX_ALWAYS_INLINE int method_object(const uint8_t *cage, uint64_t v, uint32_t shape, uint32_t *header) {
    if ((v & PTAG_MASK) != PTAG_OBJECT) return 0;
    uint64_t h;
    memcpy(&h, cage + (uint32_t)v, 8);
    *header = (uint32_t)h;
    return (uint8_t)h == CELL_OBJECT && (uint32_t)(h >> 32) == shape;
}

IBEX_ALWAYS_INLINE int method_eq(const uint8_t *cage, uint64_t a, uint64_t b) {
    if ((a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS)) return u64_to_f64(a) == u64_to_f64(b);
    if (a == b) return 1;
    if ((a & PTAG_MASK) == PTAG_STRING && (b & PTAG_MASK) == PTAG_STRING) {
        uint32_t x = (uint32_t)a, y = (uint32_t)b;
        uint32_t length = rd_u32(cage + x + 4);
        if (length != rd_u32(cage + y + 4)) return 0;
        if (length <= 64 && cage[x] == CELL_STRING_INLINE && cage[y] == CELL_STRING_INLINE &&
            ((rd_u32(cage + x) | rd_u32(cage + y)) & FLAG_TWO_BYTE) == 0 &&
            rd_u32(cage + x + OFF_STR_INLINE_BYTE_LEN) == length &&
            rd_u32(cage + y + OFF_STR_INLINE_BYTE_LEN) == length)
            return !memcmp(cage + x + OFF_STR_INLINE_DATA, cage + y + OFF_STR_INLINE_DATA, length);
    }
    if (((a & PTAG_MASK) == PTAG_STRING && (b & PTAG_MASK) == PTAG_STRING) ||
        ((a & PTAG_MASK) == PTAG_BIGINT && (b & PTAG_MASK) == PTAG_BIGINT))
        return -1;
    return 0;
}

/* @ref LLP 0001#8 — both evaluators have a packed value in put->sv.
 * Check the same target and barrier immediately before either store. */
IBEX_ALWAYS_INLINE int method_write(const VmState *vm, uint8_t *cage, const MethodAccess *k,
                                   uint64_t a, MethodWrite *put) {
    uint32_t meta;
    if (!method_object(cage, a, k->shape, &meta) || k->off >= (meta >> 16) || (meta & FLAG_FROZEN) ||
        (uint32_t)a == vm->function_proto)
        return 0;
    // @ref LLP 0001#3.4 — keep the probe free of VM calls, including
    // the slow path that could overflow the remembered set.
    if ((meta & FLAG_REMEMBERED) == 0 && (uint32_t)a - vm->nursery_start >= vm->nursery_size) {
        uint32_t packed_tag = put->sv & STAG_MASK;
        uint32_t target = put->sv & ~STAG_MASK;
        if ((packed_tag <= STAG_BOXED_DOUBLE || packed_tag == STAG_CELL) && target &&
            target - vm->nursery_start < vm->nursery_size)
            return 0;
    }
    put->slot = cage + (uint32_t)a + OFF_OBJ_SLOTS + k->off * 4u;
    return 1;
}

IBEX_ALWAYS_INLINE int method_eval(VmState *vm, uint8_t *cage, const MethodAccess *k, uint64_t *v,
                                   MethodWrite *put) {
    uint64_t a = v[k->a], b = v[k->b], y;
    unsigned tag = k->kind;
    uint32_t meta;
    switch (tag) {
    case ML_FIELD:
        if (!method_object(cage, a, k->shape, &meta)) return 0;
        if (!inline_read_own_slot(cage, cage + (uint32_t)a, meta >> 16, k->off, &y)) return 0;
        break;
    case ML_ARRAY:
    case ML_LENGTH:
        if ((a & PTAG_MASK) != PTAG_OBJECT ||
            !read_array_field(cage, (uint32_t)a, tag == ML_ARRAY, b, &y))
            return 0;
        break;
    case ML_CELL:
        if ((a & PTAG_MASK) != PTAG_CELL) return 0;
        y = unpack_sv(cage, rd_u32(cage + (uint32_t)a + OFF_UPVAL_VALUE));
        break;
    case ML_INC:
        if (a >= FIRST_TAG_BITS) return 0;
        y = f64_to_u64(u64_to_f64(a) + (int32_t)k->off);
        break;
    case ML_ADD:
    case ML_SUB:
    case ML_MUL:
    case ML_LT:
    case ML_LE:
    case ML_GT:
    case ML_GE: {
        if (a >= FIRST_TAG_BITS || b >= FIRST_TAG_BITS) return 0;
        double x = u64_to_f64(a), z = u64_to_f64(b);
        if (tag == ML_ADD)
            y = f64_to_u64(x + z);
        else if (tag == ML_SUB)
            y = f64_to_u64(x - z);
        else if (tag == ML_MUL)
            y = f64_to_u64(x * z);
        else
            y = ETAG_BOOL | (uint64_t)(tag == ML_LT   ? x < z
                                       : tag == ML_LE ? x <= z
                                       : tag == ML_GT ? x > z
                                                      : x >= z);
        break;
    }
    case ML_EQ:
    case ML_NE: {
        int result = method_eq(cage, a, b);
        if (result < 0) return 0;
        y = ETAG_BOOL | (uint64_t)(result ^ (tag == ML_NE));
        break;
    }
    case ML_AND:
    case ML_OR:
    case ML_XOR: {
        if (a >= FIRST_TAG_BITS || b >= FIRST_TAG_BITS) return 0;
        int32_t x = js_to_i32(u64_to_f64(a)), z = js_to_i32(u64_to_f64(b));
        y = f64_to_u64(tag == ML_AND ? (x & z) : tag == ML_OR ? (x | z) : (x ^ z));
        break;
    }
    case ML_TRUTH:
        if ((a & PTAG_MASK) == PTAG_BIGINT) return 0;
        y = ETAG_BOOL | (inline_truthy(vm, cage, a) ^ k->off);
        break;
    case ML_TYPE:
        y = ETAG_BOOL | inline_typeof_matches(vm, cage, a, k->off);
        break;
    case ML_SHAPE:
        return method_object(cage, a, k->shape, &meta);
    case ML_CLOSURE:
        return a == (PTAG_OBJECT | k->off);
    case ML_EFFECT:
        return put && pack_sv_noalloc(b, &put->sv) && method_write(vm, cage, k, a, put);
    default:
        return 0;
    }
    if (k->expected && y != (ETAG_BOOL | (uint64_t)(k->expected - 1))) return 0;
    v[k->d] = y;
    return 1;
}

/* @ref LLP 0007.019#2.2 — only accept ordinary data slots. A prototype
 * method is fixed during the sample if no write can reach its holder. An own
 * method can change without a shape change, so keep the live closure guard. */
static int method_pic(MethodLoop *s, VmState *vm, uint8_t *cage, const Pic4 *pic, MethodAccess *out,
                      int direct) {
    uint64_t a = s->v[out->a];
    if ((a & PTAG_MASK) != PTAG_OBJECT) return 0;
    uint8_t *obj = cage + (uint32_t)a;
    uint64_t h;
    memcpy(&h, obj, 8);
    if ((uint8_t)h != CELL_OBJECT) return 0;
    uint32_t shape = (uint32_t)(h >> 32);
    const PicEntry *e = pic->entries;
    unsigned k = 0;
    while (k < 4 && e[k].shape_id != shape) ++k;
    if (k == 4) return 0;
    e += k;
    out->shape = shape;
    out->off = e->slot;
    unsigned kind = e->kind_epoch & 255;
    if (kind == PIC_OWN_INLINE && e->slot < ((uint32_t)h >> 16)) return 1;
    if (kind == PIC_OWN_OVERFLOW && out->kind == ML_FIELD) {
        out->off = e->slot + e->aux_u32;
        return 1;
    }
    if (direct && (kind == PIC_PROTO_INLINE || kind == PIC_PROTO_OVERFLOW) &&
        (e->kind_epoch >> 8) == (vm->proto_epoch & 0xffffffu)) {
        uint32_t base = e->aux_u32;
        uint64_t holder;
        memcpy(&holder, cage + base, 8);
        if ((uint8_t)holder != CELL_OBJECT) return 0;
        uint32_t sv;
        if (kind == PIC_PROTO_INLINE) {
            if (e->slot >= ((uint32_t)holder >> 16)) return 0;
            sv = rd_u32(cage + base + OFF_OBJ_SLOTS + 4u * e->slot);
        } else {
            uint32_t store = rd_u32(cage + base + OFF_OBJ_OVERFLOW);
            if (!store || e->slot >= rd_u32(cage + store + OFF_SVA_LEN)) return 0;
            sv = rd_u32(cage + store + OFF_SVA_SLOTS + 4u * e->slot);
        }
        if ((sv & STAG_MASK) != STAG_OBJECT || s->protos >= ML_MAX) return 0;
        s->holder[s->protos++] = (uint32_t)(holder >> 32);
        out->kind = ML_SHAPE;
        s->v[out->d] = PTAG_OBJECT | sv;
        return 1;
    }
    return 0;
}

static unsigned method_new(MethodLoop *s, uint64_t value) {
    if (s->ids >= ML_VALUES) return 0;
    s->v[s->ids] = value;
    return s->ids++;
}

static int method_record(MethodLoop *s, VmState *vm, uint8_t *cage, MethodAccess k) {
    if (s->n >= ML_MAX) return 0;
    MethodWrite discard;
    if (!method_eval(vm, cage, &k, s->v, &discard)) return 0;
    s->accesses[s->n++] = k;
    return 1;
}

/* Walk the live path without exposing an activation or writing memory.
 * Reject a taken backedge in any callee or a nonlocal return in the caller.
 * Save a single pending store, after which object reads and calls must stop. */
static __attribute__((noinline)) int method_gather(MethodLoop *s, VmState *vm, uint8_t *cage,
                                                   CallFrame *fp, uint64_t *regs, const Pic4 *ics,
                                                   const uint8_t *start, const uint8_t *end) {
    unsigned height = 0, top = fp->num_regs, stack = (unsigned)(vm->reg_stack_end - regs);
    if (top > ML_REG || top > stack) return 0;
    s->ids = ML_REG + 1;
    s->n = s->calls = s->protos = 0;
    s->effect.kind = 0;
    s->v[0] = ETAG_UNDEFINED;
    MethodContext *frame = s->frame;
    frame->closure = (uint32_t)fp->closure;
    frame->ics = ics;
    frame->receiver = method_new(s, fp->this_val);
    frame->ip = start;
    for (unsigned i = 0; i < top; i++) {
        s->v[i + 1] = regs[i];
        frame->map[i] = i + 1;
    }
    for (unsigned step = 0; step < ML_LIMIT; step++) {
        MethodContext *ctx = frame + height;
        const uint8_t *p = ctx->ip;
        if (!height) {
            if (p == end) return s->calls != 0;
            if (p < start || p > end) return 0;
        }
        unsigned op = *p, len = OP_LENGTHS[op];
        ctx->ip += len;
        uint8_t *r = ctx->map;
        unsigned dst = len > 1 ? p[1] : 0;
        MethodAccess k = {0};
        int rel = 0, branch = 0;
        unsigned argc = 0, receiver = 0, callee = 0, base = 0, args[3] = {0}, av = 0;
#define ML_NUM(d)                                                                                        \
    do {                                                                                                 \
        unsigned v = method_new(s, f64_to_u64((double)(d)));                                             \
        if (!v) return 0;                                                                                \
        r[dst] = v;                                                                                      \
    } while (0)
#define ML_IMM(value)                                                                                    \
    do {                                                                                                 \
        unsigned v = method_new(s, (value));                                                             \
        if (!v) return 0;                                                                                \
        r[dst] = v;                                                                                      \
    } while (0)
#define ML_BINARY(what)                                                                                  \
    do {                                                                                                 \
        k.kind = (what);                                                                                 \
        k.a = r[p[2]];                                                                                   \
        k.b = r[p[3]];                                                                                   \
    } while (0)
        switch (op) {
        case OP_LOAD_THIS:
            r[dst] = ctx->receiver;
            continue;
        case OP_MOV:
            r[dst] = r[p[2]];
            continue;
        case OP_LOAD_TRUE:
        case OP_LOAD_FALSE:
            ML_IMM(op == OP_LOAD_TRUE ? ETAG_TRUE : ETAG_FALSE);
            continue;
        case OP_LOAD_UNDEF:
            r[dst] = 0;
            continue;
        case OP_LOAD_NULL:
            ML_IMM(ETAG_NULL);
            continue;
        case OP_LOAD_ZERO:
        case OP_LOAD_ONE:
            ML_NUM(op == OP_LOAD_ONE);
            continue;
        case OP_LOAD_I8:
            ML_NUM((int8_t)p[2]);
            continue;
        case OP_LOAD_I16:
            ML_NUM(rd_i16(p + 2));
            continue;
        case OP_LOAD_I32:
            ML_NUM(rd_i32(p + 2));
            continue;
        case OP_LOAD_STR8:
        case OP_LOAD_STR16: {
            unsigned idx = op == OP_LOAD_STR8 ? p[2] : rd_u16(p + 2);
            uint32_t sp = vm->mod_strings[idx];
            if (!sp) return 0;
            ML_IMM(PTAG_STRING | sp);
            continue;
        }
        case OP_GET_UPVAL:
        case OP_GET_UPVALS: {
            uint32_t off = ctx->closure;
            if (!off || cage[off] != CELL_CLOSURE) return 0;
            unsigned count = op == OP_GET_UPVAL ? 1 : p[3];
            if ((unsigned)p[2] + count > (rd_u32(cage + off) >> 16) || dst + count > ML_REG) return 0;
            for (unsigned j = 0; j < count; j++) {
                uint32_t sv = rd_u32(cage + off + OFF_CL_UPVALS + 4u * (p[2] + j));
                unsigned v = method_new(s, unpack_sv(cage, sv));
                if (!v) return 0;
                r[dst + j] = v;
            }
            continue;
        }
        case OP_LOAD_CELL:
            k.kind = ML_CELL;
            k.a = r[p[2]];
            break;
        case OP_GET_LENGTH:
            k.kind = ML_LENGTH;
            k.a = r[p[2]];
            break;
        case OP_GET_BY_VAL:
            ML_BINARY(ML_ARRAY);
            break;
        case OP_GET_BY_IDX:
        case OP_GET_BY_IDX16:
            k.kind = ML_ARRAY;
            k.a = r[p[2]];
            k.b = method_new(s, f64_to_u64(op == OP_GET_BY_IDX ? p[3] : rd_u16(p + 3)));
            if (!k.b) return 0;
            break;
        case OP_GET_BY_ID8:
        case OP_GET_BY_ID:
            if (s->effect.kind) return 0;
            k.kind = ML_FIELD;
            k.a = r[p[2]];
            if (!method_pic(s, vm, cage, ctx->ics + p[len - 1], &k, 0)) return 0;
            break;
        case OP_PUT_BY_ID8:
        case OP_PUT_BY_ID: {
            if (s->effect.kind) return 0;
            k.kind = ML_EFFECT;
            k.a = r[p[1]];
            k.b = r[p[2]];
            MethodWrite write;
            if (!method_pic(s, vm, cage, ctx->ics + p[len - 1], &k, 0) ||
                !method_eval(vm, cage, &k, s->v, &write))
                return 0;
            for (unsigned i = 0; i < s->protos; i++)
                if (s->holder[i] == k.shape) return 0;
            s->effect = k;
            continue;
        }
        case OP_INC_DEC:
        case OP_ADD_I8_N:
            if (!p[3]) return 0;
            k.kind = ML_INC;
            k.a = r[p[2]];
            k.off = (int8_t)p[3];
            break;
        case OP_ADD:
            if (!s->effect.kind && *ctx->ip == OP_STORE_CELL && ctx->ip[2] == dst &&
                ctx->ip[1] != dst && (s->v[r[p[2]]] & PTAG_MASK) == PTAG_STRING &&
                (s->v[r[p[3]]] & PTAG_MASK) == PTAG_STRING) {
                unsigned result = method_new(s, ETAG_UNDEFINED);
                if (!result) return 0;
                s->effect = (MethodAccess){
                    .kind = ML_APPEND, .a = r[ctx->ip[1]], .b = r[p[3]], .d = result, .off = r[p[2]]
                };
                r[dst] = result;
                ctx->ip += OP_LEN_STORE_CELL;
                continue;
            }
            IBEX_FALLTHROUGH;
        case OP_ADD_N:
            ML_BINARY(ML_ADD);
            break;
        case OP_SUB:
        case OP_SUB_N:
            ML_BINARY(ML_SUB);
            break;
        case OP_MUL:
        case OP_MUL_N:
            ML_BINARY(ML_MUL);
            break;
        case OP_NOT:
            k.kind = ML_TRUTH;
            k.a = r[p[2]];
            k.off = 1;
            break;
        case OP_BIT_AND:
            ML_BINARY(ML_AND);
            break;
        case OP_BIT_OR:
            ML_BINARY(ML_OR);
            break;
        case OP_BIT_XOR:
            ML_BINARY(ML_XOR);
            break;
        case OP_STRICT_EQ:
            ML_BINARY(ML_EQ);
            break;
        case OP_STRICT_NEQ:
            ML_BINARY(ML_NE);
            break;
        case OP_LT:
            ML_BINARY(ML_LT);
            break;
        case OP_LE:
            ML_BINARY(ML_LE);
            break;
        case OP_GT:
            ML_BINARY(ML_GT);
            break;
        case OP_GE:
            ML_BINARY(ML_GE);
            break;
        case OP_JMP:
        case OP_JMP8:
            rel = len == 2 ? (int8_t)p[1] : rd_i16(p + 1);
            if (rel <= 0) return 0;
            ctx->ip = p + rel;
            continue;
        case OP_JTRUE:
        case OP_JTRUE8:
        case OP_JFALSE:
        case OP_JFALSE8:
            branch = 1;
            rel = len == 3 ? (int8_t)p[2] : rd_i16(p + 2);
            k.kind = ML_TRUTH;
            k.a = r[p[1]];
            k.off = op == OP_JFALSE || op == OP_JFALSE8;
            break;
        case OP_JTYPEOF:
        case OP_JTYPEOF8:
            k.kind = ML_TYPE;
            k.off = p[2];
            goto branch3;
        case OP_JSTRICT_EQ_I8:
        case OP_JSTRICT_EQ_I8_8:
        case OP_JSTRICT_NEQ_I8:
        case OP_JSTRICT_NEQ_I8_8:
            k.b = method_new(s, f64_to_u64((int8_t)p[2]));
            if (!k.b) return 0;
            k.kind = (op == OP_JSTRICT_EQ_I8 || op == OP_JSTRICT_EQ_I8_8) ? ML_EQ : ML_NE;
            goto branch3;
        case OP_JLESS:
        case OP_JLESS8:
        case OP_JLESS_N:
        case OP_JLESS_N8:
            k.kind = ML_LT;
            goto branch2;
        case OP_JLE_N:
        case OP_JLE_N8:
            k.kind = ML_LE;
            goto branch2;
        case OP_JSTRICT_EQ:
        case OP_JSTRICT_EQ8:
            k.kind = ML_EQ;
            goto branch2;
        case OP_JSTRICT_NEQ:
        case OP_JSTRICT_NEQ8:
            k.kind = ML_NE;
        branch2:
            k.b = r[p[2]];
        branch3:
            branch = 1;
            k.a = r[p[1]];
            rel = len == 4 ? (int8_t)p[3] : rd_i16(p + 3);
            break;
        case OP_CALL_PROP0:
        case OP_CALL_PROP0_8:
            argc = 0;
            goto prop;
        case OP_CALL_PROP1:
        case OP_CALL_PROP1_8:
            argc = 1;
            goto prop;
        case OP_CALL_PROP2:
        case OP_CALL_PROP2_8:
            argc = 2;
        prop:
            if (s->effect.kind) return 0;
            receiver = r[p[2]];
            callee = method_new(s, 0);
            if (!callee) return 0;
            k.kind = ML_FIELD;
            k.a = receiver;
            k.d = callee;
            if (!method_pic(s, vm, cage, ctx->ics + p[len - 1], &k, 1) || !method_record(s, vm, cage, k))
                return 0;
            av = 3;
            goto call;
        case OP_CALL_THIS0:
            argc = 0;
            goto saved;
        case OP_CALL_THIS1:
            argc = 1;
            goto saved;
        case OP_CALL_THIS2:
            argc = 2;
        saved:
            callee = r[p[2]];
            receiver = r[p[3]];
            av = 4;
            goto call;
        case OP_CALL0:
            argc = 0;
            goto direct;
        case OP_CALL1:
            argc = 1;
            goto direct;
        case OP_CALL2:
            argc = 2;
            goto direct;
        case OP_CALL3:
            argc = 3;
        direct:
            callee = r[p[2]];
            av = 3;
            goto call;
        case OP_CALL:
            argc = p[3];
            base = p[2];
            callee = r[base];
            receiver = r[base + 1];
            if (argc > 3) return 0;
        call:
            {
                // @ref LLP 0032.002#2.4 — only bypass a verified call if an
                // ordinary frame could have been entered at this exact depth.
                if (s->effect.kind || height >= ML_DEPTH || (size_t)(vm->frames_end - fp) <= height + 1)
                    return 0;
                uint64_t cl = s->v[callee];
                uint32_t off = (uint32_t)cl;
                if ((cl & PTAG_MASK) != PTAG_OBJECT || cage[off] != CELL_CLOSURE ||
                    rd_u32(cage + off + OFF_CL_MOD_ID) != vm->cur_module_id)
                    return 0;
                unsigned id = rd_u32(cage + off + 4);
                if (id >= vm->num_funcs) return 0;
                const FuncExecMeta *f = vm->funcs + id;
                if (!f->code || f->aot_fn || (f->flags & FUNC_FLAG_CLASS_CTOR) || f->num_params != argc ||
                    f->num_regs > ML_REG || f->num_regs < argc || f->num_regs > stack - top)
                    return 0;
                if (!method_record(s, vm, cage,
                                   (MethodAccess){.kind = ML_CLOSURE, .a = callee, .off = off}))
                    return 0;
                for (unsigned i = 0; i < argc; i++) args[i] = r[av ? p[av + i] : base + 2 + i];
                MethodContext *child = frame + (++height);
                child->closure = off;
                child->receiver = receiver;
                child->dst = dst;
                child->ics = f->ics;
                child->ip = f->code;
                memset(child->map, 0, f->num_regs);
                for (unsigned i = 0; i < argc; i++) child->map[i] = args[i];
                top += f->num_regs;
                ++s->calls;
                continue;
            }
        case OP_RET:
        case OP_RET_UNDEF:
            if (!height) return 0;
            top -= vm->funcs[rd_u32(cage + ctx->closure + 4)].num_regs;
            frame[--height].map[ctx->dst] = op == OP_RET ? r[dst] : 0;
            continue;
        default:
            return 0;
        }
        k.d = method_new(s, 0);
        if (!k.d || !method_record(s, vm, cage, k)) return 0;
        if (branch) {
            unsigned taken = s->v[k.d] == ETAG_TRUE;
            s->accesses[s->n - 1].expected = taken + 1;
            if (taken) {
                if (rel <= 0) return 0;
                ctx->ip = p + rel;
            }
        } else
            r[dst] = k.d;
    }
#undef ML_NUM
#undef ML_IMM
#undef ML_BINARY
    return 0;
}

static int method_same(const MethodLoop *s, const uint8_t *var, unsigned a, unsigned b) {
    return a == b || (!var[a] && !var[b] && s->v[a] == s->v[b]);
}

/* A caller input is stable when its slot still names that same input at
 * the backedge. All other sources must either be rechecked, or be constants
 * covered by a shape and exact callee guard. Recheck every field whose
 * shape can alias the pending write. */
static void method_hoist(MethodLoop *s, unsigned nregs) {
    uint8_t dyn[ML_VALUES] = {0}, rename[ML_VALUES];
    for (unsigned i = 0; i < s->ids; i++) rename[i] = i;
    for (unsigned r = 0; r < nregs; r++) dyn[r + 1] = s->frame[0].map[r] != r + 1;
    unsigned n = 0;
    for (unsigned i = 0; i < s->n; i++) {
        MethodAccess k = s->accesses[i];
        k.a = rename[k.a];
        k.b = rename[k.b];
        unsigned tag = k.kind;
        int varying =
            dyn[k.a] || dyn[k.b] || (tag == ML_FIELD && s->effect.kind && s->effect.shape == k.shape);
        if (!varying) continue;
        unsigned j = 0;
        for (; j < n; j++) {
            MethodAccess *q = s->accesses + j;
            if (!method_same(s, dyn, q->a, k.a)) continue;
            if (tag == ML_SHAPE && (q->kind == ML_FIELD || q->kind == ML_SHAPE) && q->shape == k.shape)
                break;
            if (q->kind != tag || q->off != k.off || q->expected != k.expected || q->shape != k.shape ||
                !method_same(s, dyn, q->b, k.b))
                continue;
            if (tag != ML_SHAPE && tag != ML_CLOSURE) rename[k.d] = q->d;
            break;
        }
        if (j != n) continue;
        if (tag == ML_FIELD) {
            for (j = 0; j < n; j++) {
                MethodAccess *q = s->accesses + j;
                if (q->kind == ML_SHAPE && k.a == q->a && k.shape == q->shape) {
                    // The field access performs the same receiver check.
                    q->kind = ML_NONE;
                    break;
                }
            }
        }
        if (tag != ML_SHAPE && tag != ML_CLOSURE) dyn[k.d] = 1;
        s->accesses[n++] = k;
    }
    s->effect.a = s->effect.kind ? rename[s->effect.a] : 0;
    s->effect.b = s->effect.kind ? rename[s->effect.b] : 0;
    s->n = s->write_count = s->carry_count = 0;
    uint8_t live[ML_VALUES] = {0};
    live[s->effect.a] = live[s->effect.b] = 1;
    for (unsigned i = 0; i < n; i++) {
        MethodAccess k = s->accesses[i];
        if (k.kind == ML_NONE) continue;
        live[k.a] = live[k.b] = 1;
        s->accesses[s->n++] = k;
    }
    for (unsigned r = 0; r < nregs; r++) {
        unsigned q = rename[s->frame[0].map[r]];
        if (q == r + 1) continue;
        live[q] = 1;
        s->writes[s->write_count] = r;
        s->sources[s->write_count++] = q;
    }
    for (unsigned i = 0; i < s->write_count; i++) {
        unsigned r = s->writes[i];
        if (live[r + 1]) s->carry[s->carry_count++] = r;
    }
}

/* @ref LLP 0001#8 — keep the sign of every comparison fixed. All moving
 * values are signed 32-bit integers at entry. With at most 16384 laps and
 * a signed 16-bit delta no intermediate sum can lose precision. */
IBEX_ALWAYS_INLINE int exact_method_int(uint64_t raw, int32_t *out) {
    double n = u64_to_f64(raw);
    if (!(n >= -2147483648.0 && n <= 2147483647.0)) return 0;
    int32_t x = (int32_t)n;
    *out = x;
    return n == (double)x;
}

/* Follow the definitions of each loop-carried input back to that same
 * input, counting only exact increments. Any other use of a moving value
 * except a comparison falls back to checking the path one iteration at a time. */
static __attribute__((noinline)) uint32_t method_span(MethodLoop *s, uint64_t *regs, uint32_t budget) {
    if (s->effect.kind || !s->carry_count || s->carry_count > 8) return 0;
    unsigned cost = s->calls + 1;
    unsigned count = (budget - 1) / cost;
    if (!count) return 0;
    if (count > 16384) count = 16384;
    int16_t delta[ML_VALUES] = {0};
    uint8_t definition[ML_VALUES] = {0};
    for (unsigned i = 0; i < s->n; i++)
        if (s->accesses[i].kind == ML_INC) definition[s->accesses[i].d] = i + 1;
    for (unsigned i = 0; i < s->carry_count; i++) {
        unsigned r = s->carry[i], v = s->frame[0].map[r];
        int move = 0;
        while (definition[v]) {
            const MethodAccess *k = s->accesses + definition[v] - 1;
            move += (int32_t)k->off;
            v = k->a;
        }
        int32_t x;
        if (v != r + 1 || !move || !exact_method_int(s->v[v], &x)) return 0;
        delta[v] = move;
    }
    for (unsigned i = 0; i < s->n; i++) {
        const MethodAccess *k = s->accesses + i;
        int a = delta[k->a], b = delta[k->b];
        if (!a && !b) continue;
        if (k->kind == ML_INC) {
            delta[k->d] = a;
            continue;
        }
        if (k->kind == ML_EQ || k->kind == ML_NE || (k->kind >= ML_LT && k->kind <= ML_GE)) {
            int32_t x, y;
            if (!exact_method_int(s->v[k->a], &x) || !exact_method_int(s->v[k->b], &y)) return 0;
            int slope = a - b;
            int64_t difference = (int64_t)x - y;
            if (!slope) continue;
            if (!difference)
                count = 1;
            else if ((slope < 0) != (difference < 0)) {
                uint32_t d = (uint32_t)(difference < 0 ? -difference : difference);
                uint32_t t = (uint32_t)(slope < 0 ? -slope : slope);
                // First future iteration whose operands can meet or pass.
                uint32_t first = (d - 1) / t + 1;
                if (first < count) count = first;
            }
            continue;
        }
        return 0;
    }
    for (unsigned i = 0; i < s->write_count; i++) {
        unsigned v = s->sources[i];
        uint64_t raw = s->v[v];
        if (delta[v] && count > 1)
            raw = f64_to_u64(u64_to_f64(raw) + (double)delta[v] * (double)(count - 1));
        regs[s->writes[i]] = raw;
    }
    return count * cost;
}

/* @ref LLP 0001#8 — narrow a proven method walk to a stream of live
 * SmallValues. The induction cursor and its range are checked once. An
 * ordinary object field may change between rows, so only its slot number
 * is kept. All addresses and values die before returning to the VM. */
enum { STREAM_FIXED, STREAM_VALUE, STREAM_INDEX };
_Static_assert(ML_MAX <= UINT8_MAX && ML_VALUES <= UINT8_MAX, "compact method operand indices");
typedef struct {
    const uint8_t *slots;
    uint8_t dst;
} StreamInput;
typedef struct {
    uint32_t shape;
    uint16_t required;
    uint8_t input, head;
} StreamObject;
typedef struct {
    uint16_t slot;
    uint8_t dst, previous;
} StreamField;
typedef struct {
    uint32_t value[ML_VALUES], expected[ML_VALUES];
    uint8_t type[ML_VALUES];
    StreamObject objects[ML_MAX];
    StreamField fields[ML_MAX];
    StreamInput inputs[ML_MAX];
    unsigned ninputs, nobjects, nfields;
} MethodStream;

/* The generic evaluator proves the first row. An invariant packed key
 * must also round-trip bit-for-bit. In particular this excludes -0, all
 * nonintegers and NaN, which have no such unboxed representation. */
#if defined(__APPLE__) && defined(__aarch64__) && !defined(IBEX_JIT)
#define IBEX_PROJECT_SECTION __attribute__((section("__TEXT,__ibex_project,regular,pure_instructions")))
#else
#define IBEX_PROJECT_SECTION
#endif
static IBEX_PROJECT_SECTION int stream_operand(MethodStream *p, const MethodLoop *s, const uint8_t *cage, unsigned id) {
    if (p->type[id] != STREAM_FIXED) return p->type[id] == STREAM_VALUE;
    return pack_sv_noalloc(s->v[id], p->value + id) && p->value[id] != SV_EMPTY &&
           unpack_sv(cage, p->value[id]) == s->v[id];
}
/* Require one exact representation for a varying result. Pointer
 * identity proves equality for strings and BigInts. Different pointers
 * may compare equal, so a mismatch always returns to the evaluator. */
static int stream_guard(MethodStream *p, unsigned id, uint32_t expected) {
    if (p->type[id] != STREAM_VALUE || expected == SV_EMPTY) return 0;
    if (p->expected[id] != SV_EMPTY && p->expected[id] != expected) return 0;
    p->expected[id] = expected;
    return 1;
}

/* Group all loads from the same SSA source. Its definition precedes
 * the group's first read, so gathering later fields here needs no new
 * dependencies. Shape and capacity checks still run for every row. */
static int stream_read(MethodStream *p, const MethodLoop *s, uint8_t *cage, const MethodAccess *k) {
    if (k->off >= UINT16_MAX || !stream_operand(p, s, cage, k->a)) return 0;
    unsigned i = 0;
    while (i < p->nobjects && p->objects[i].input != k->a) ++i;
    if (i == p->nobjects) {
        p->objects[p->nobjects++] = (StreamObject){.shape = k->shape, .input = k->a};
    }
    StreamObject *q = p->objects + i;
    if (q->shape != k->shape) return 0;
    if (k->kind == ML_SHAPE) return 1;
    if (q->required <= k->off) q->required = (uint16_t)(k->off + 1u);
    p->fields[p->nfields] = (StreamField){(uint16_t)k->off, k->d, q->head};
    q->head = (uint8_t)++p->nfields;
    p->type[k->d] = STREAM_VALUE;
    return 1;
}

/* Only indexed reads of an invariant array use this cursor. The one
 * allowed store targets an ObjectCell and cannot alter array storage. */
static int stream_input(MethodStream *p, const MethodLoop *s, const uint8_t *cage, const MethodAccess *k,
                        uint32_t index, int delta, unsigned *count) {
    uint64_t arr = s->v[k->a];
    if (p->type[k->a] || (arr & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *obj = cage + (uint32_t)arr;
    uint32_t meta = rd_u32(obj), length = rd_u32(obj + 4);
    if ((uint8_t)meta != CELL_ARRAY || (meta & FLAG_ARRAY_HAS_INDEX_PROPS)) return 0;
    if ((meta >> 16) != 1 && (meta >> 16) != 2) return 0;
    uint32_t off = rd_u32(obj + OFF_ARR_STORAGE);
    if (!off) return 0;
    const uint8_t *storage = cage + off;
    uint32_t initialized = rd_u32(storage + OFF_SVA_LEN);
    if (initialized < length) length = initialized;
    if (length > INT32_MAX) length = INT32_MAX;
    if (index >= length) return 0;
    uint32_t last = delta > 0 ? (length - 1u - index) / (unsigned)delta : index / (unsigned)-delta;
    if (last < *count) *count = last + 1u;
    p->inputs[p->ninputs++] = (StreamInput){storage + OFF_SVA_SLOTS, k->d};
    p->type[k->d] = STREAM_VALUE;
    return 1;
}

/* A branch which compares the induction register with an invariant
 * integer cannot change direction before the first crossing. Stop before
 * equality even for a non-strict comparison. Other retained comparisons
 * require exact packed equality. A miss always resumes the original PC. */
static int stream_relation(MethodStream *p, const MethodLoop *s, const uint8_t *cage,
                           const MethodAccess *k, unsigned index, int delta, unsigned *count) {
    if (!k->expected) return 0;
    unsigned a = k->a, b = k->b;
    if (p->type[b]) { unsigned tmp = b; b = a; a = tmp; }
    if (p->type[b]) return 0;
    if (a == index) {
        int32_t x, y;
        if (!exact_method_int(s->v[a], &x) || !exact_method_int(s->v[b], &y)) return 0;
        int64_t diff = (int64_t)x - y;
        if (!diff) return 0;
        if ((diff < 0) != (delta < 0)) {
            uint32_t d = (uint32_t)(diff < 0 ? -diff : diff);
            unsigned first = (d - 1u) / (unsigned)(delta < 0 ? -delta : delta) + 1u;
            if (first < *count) *count = first;
        }
        return 1;
    }
    if (!(k->kind == ML_EQ && k->expected == 2) && !(k->kind == ML_NE && k->expected == 1)) return 0;
    return stream_operand(p, s, cage, b) && stream_guard(p, a, p->value[b]);
}

IBEX_ALWAYS_INLINE int stream_value(MethodStream *p, unsigned slot, uint32_t sv) {
    if (sv == SV_EMPTY || (p->expected[slot] != SV_EMPTY && p->expected[slot] != sv)) return 0;
    p->value[slot] = sv;
    return 1;
}

/* No effects until every mutable dependency has been checked. Distinct
 * objects can alias, including across rows. Re-read each row after the
 * previous row's store; never vectorize across that possible dependence. */
static IBEX_PROJECT_SECTION __attribute__((noinline)) uint32_t method_stream(
    const MethodLoop *s, VmState *vm, uint8_t *cage, uint64_t *regs, uint32_t budget
) {
    if (s->carry_count != 1 || (s->effect.kind && s->effect.kind != ML_EFFECT)) return 0;
    unsigned cost = s->calls + 1u, count = (budget - 1u) / cost;
    if (count > 65536u / cost) count = 65536u / cost;
    /* Amortize planning across at least four possible iterations. */
    if (count < 4) return 0;
    unsigned index = s->carry[0] + 1, next = 0;
    int32_t x;
    if (!exact_method_int(s->v[index], &x) || x < 0 || (s->v[index] >> 63)) return 0;
    for (unsigned i = 0; i < s->write_count; ++i)
        if (s->writes[i] + 1u == index) next = s->sources[i];
    int delta = 0;
    for (unsigned i = 0; i < s->n; ++i) {
        const MethodAccess *k = s->accesses + i;
        if (k->kind == ML_INC && k->a == index && k->d == next) delta = (int32_t)k->off;
    }
    if (!delta || delta < INT16_MIN || delta > INT16_MAX) return 0;
    /* The only loop-carried register is the induction variable.
     * Its final value and every intermediate are exactly representable:
     * each indexed access is bounded to [0, INT32_MAX) and only one
     * signed 16-bit step can follow the final access. */
    MethodStream plan;
    MethodStream *p = &plan;
    p->ninputs = p->nobjects = p->nfields = 0;
    memset(p->type, STREAM_FIXED, sizeof(p->type));
    for (unsigned i = 0; i < s->ids; ++i) p->expected[i] = SV_EMPTY;
    p->type[index] = p->type[next] = STREAM_INDEX;
    for (unsigned i = 0; i < s->n; ++i) {
        const MethodAccess *k = s->accesses + i;
        switch (k->kind) {
        case ML_INC:
            if (k->a != index || k->d != next) return 0;
            break;
        case ML_LT: case ML_LE: case ML_GT: case ML_GE: case ML_EQ: case ML_NE:
            if (!stream_relation(p, s, cage, k, index, delta, &count)) return 0;
            break;
        case ML_ARRAY:
            if (k->b != index || !stream_input(p, s, cage, k, (uint32_t)x, delta, &count)) return 0;
            break;
        case ML_FIELD: case ML_SHAPE:
            if (!stream_read(p, s, cage, k)) return 0;
            break;
        case ML_CLOSURE:
            if (!stream_guard(p, k->a, k->off)) return 0;
            break;
        default:
            return 0;
        }
    }
    if (!p->ninputs || count < 4) return 0;
    const MethodAccess *effect = &s->effect;
    if (effect->kind && (!stream_operand(p, s, cage, effect->a) || !stream_operand(p, s, cage, effect->b)))
        return 0;
    /* Save the dynamic outputs of the last complete iteration. A failed
     * row can overwrite the scratch values but never these saved outputs. */
    uint8_t destinations[ML_REG], sources[ML_REG];
    uint32_t staged[ML_REG];
    unsigned n = 0;
    for (unsigned i = 0; i < s->write_count; ++i) {
        unsigned src = s->sources[i];
        if (p->type[src] != STREAM_VALUE) continue;
        destinations[n] = s->writes[i];
        sources[n++] = (uint8_t)src;
    }
    unsigned done = 0;
    int64_t cursor = x;
    for (; done < count; ++done, cursor += delta) {
        for (unsigned i = 0; i < p->ninputs; ++i) {
            const StreamInput *input = p->inputs + i;
            uint32_t sv = rd_u32(input->slots + (size_t)cursor * 4);
            if (!stream_value(p, input->dst, sv)) goto finish;
        }
        for (unsigned i = 0; i < p->nobjects; ++i) {
            const StreamObject *obj = p->objects + i;
            uint32_t ptr = p->value[obj->input];
            if (!ptr || (ptr & STAG_MASK) != STAG_OBJECT) goto finish;
            const uint8_t *raw = cage + ptr;
            uint32_t meta = rd_u32(raw);
            if ((uint8_t)meta != CELL_OBJECT || rd_u32(raw + 4) != obj->shape || (meta >> 16) < obj->required)
                goto finish;
            for (unsigned j = obj->head; j; ) {
                const StreamField *f = p->fields + j - 1;
                if (!stream_value(p, f->dst, rd_u32(raw + OFF_OBJ_SLOTS + 4u * f->slot))) goto finish;
                j = f->previous;
            }
        }
        if (effect->kind) {
            MethodWrite put;
            uint32_t target = p->value[effect->a];
            put.sv = p->value[effect->b];
            /* A boxed number might need allocation to repack. All other
             * accepted values already have the ordinary slot encoding. */
            if (!target || (target & STAG_MASK) != STAG_OBJECT || (put.sv & STAG_MASK) == STAG_BOXED_DOUBLE ||
                !method_write(vm, cage, effect, PTAG_OBJECT | target, &put))
                break;
            memcpy(put.slot, &put.sv, 4);
        }
        for (unsigned i = 0; i < n; ++i) staged[i] = p->value[sources[i]];
    }
finish:
    if (done) {
        for (unsigned i = 0; i < n; ++i) regs[destinations[i]] = unpack_sv(cage, staged[i]);
        for (unsigned i = 0; i < s->write_count; ++i) {
            unsigned src = s->sources[i];
            if (p->type[src] == STREAM_INDEX)
                regs[s->writes[i]] = f64_to_u64((double)(src == next ? cursor : cursor - delta));
            else if (p->type[src] == STREAM_FIXED)
                regs[s->writes[i]] = s->v[src];
        }
    }
    return done * cost;
}

#undef IBEX_PROJECT_SECTION
static __attribute__((noinline)) uint32_t method_laps(MethodLoop *s, VmState *vm, uint8_t *cage,
                                                      uint64_t *regs, uint32_t budget) {
    unsigned cost = s->calls + 1, used = 0;
    while (used + cost < budget && used < 65536) {
        for (unsigned i = 0; i < s->n; i++)
            if (!method_eval(vm, cage, &s->accesses[i], s->v, NULL)) return used;
        if (s->effect.kind) {
            MethodWrite put;
            if (!method_eval(vm, cage, &s->effect, s->v, &put)) break;
            memcpy(put.slot, &put.sv, 4);
            // The effect guard proved that the barrier would do nothing.
        }
        // Publish in two passes because caller register assignments may
        // include a permutation of the previous inputs.
        for (unsigned i = 0; i < s->write_count; i++) regs[s->writes[i]] = s->v[s->sources[i]];
        for (unsigned i = 0; i < s->carry_count; i++) s->v[s->carry[i] + 1] = regs[s->carry[i]];
        used += cost;
    }
    return used;
}

/* @ref LLP 0001#8 — defer the only store of a string reduction until all
 * committed laps have passed their guards. The old cell value may flow
 * only to the concatenation. Neither an input nor the result may escape
 * in a caller register, nor can there be an aliasing second cell read. */
static int method_append_proof(MethodLoop *s, unsigned nregs) {
    unsigned old = s->effect.off, result = s->effect.d;
    unsigned found = 0;
    for (unsigned i = 0; i < s->n; ++i) {
        const MethodAccess *k = &s->accesses[i];
        if (k->kind == ML_CELL) {
            if (k->a != s->effect.a || k->d != old) return 0;
            found = 1;
        }
        if (k->a == old || k->b == old || k->a == result || k->b == result) return 0;
    }
    for (unsigned i = 0; i < nregs; ++i) {
        unsigned r = s->frame[0].map[i];
        if (r == old || r == result) return 0;
    }
    return found && s->effect.b != old;
}

/* @ref LLP 0007.015#2.3 — keep the committed prefix immutable. The tip
 * belongs to this active external string. Only inline pieces may be
 * copied into spare capacity, so no source can overlap a destination. */
static __attribute__((noinline)) uint32_t method_append(MethodLoop *s, VmState *vm, uint8_t *cage,
                                                        uint64_t *regs, uint32_t budget) {
    unsigned cost = s->calls + 1;
    if (budget <= cost || vm->nursery_ptr > vm->nursery_end || vm->nursery_end - vm->nursery_ptr < 32u ||
        !vm->str_append_base)
        return 0;
    uint64_t key = s->v[s->effect.a];
    if ((key & PTAG_MASK) != PTAG_CELL) return 0;
    uint32_t cell = (uint32_t)key;
    if (!cell || cage[cell] != CELL_UPVAL_CELL) return 0;
    if ((cell - vm->nursery_start) >= vm->nursery_size && !(rd_u32(cage + cell) & FLAG_REMEMBERED))
        return 0;
    uint32_t sv = rd_u32(cage + cell + OFF_UPVAL_VALUE);
    if ((sv & STAG_MASK) != STAG_STRING) return 0;
    const uint8_t *str = cage + (sv & ~STAG_MASK);
    uint32_t meta = rd_u32(str), units, bytes;
    const uint8_t *base;
    if ((meta & (0xffu | FLAG_EXTERNAL | FLAG_HOST_ARENA | FLAG_COW)) !=
            (CELL_STRING_EXT | FLAG_EXTERNAL) ||
        !str_raw_view(vm, cage, str, meta, &base, &units, &bytes))
        return 0;
    uint32_t ext = rd_u32(str + OFF_STR_EXT_EXT_ID);
    uint32_t handle = rd_u32(str + OFF_STR_EXT_EPT);
    uint32_t used = rd_u32(str + OFF_STR_EXT_BYTE_LEN);
    if (ext != vm->str_append_ext_id || handle != vm->str_append_ept_handle ||
        base != vm->str_append_base || used != bytes || used != vm->str_append_used ||
        used > vm->str_append_cap || units > 0x3fffffffu || !units)
        return 0;
    uint32_t wide = meta & FLAG_TWO_BYTE, paid = 0;
    while (paid + cost < budget && paid < 65536) {
        for (unsigned i = 0; i < s->n; i++) {
            if (!method_eval(vm, cage, s->accesses + i, s->v, NULL)) goto done;
        }
        uint64_t piece = s->v[s->effect.b];
        if (s->v[s->effect.a] != key || (piece & PTAG_MASK) != PTAG_STRING) break;
        const uint8_t *input = cage + (uint32_t)piece, *data;
        uint32_t im = rd_u32(input), len, size;
        if ((im & 255u) != CELL_STRING_INLINE || ((im & FLAG_TWO_BYTE) && !wide) ||
            !str_raw_view(vm, cage, input, im, &data, &len, &size) || len > 0x3fffffffu - units)
            break;
        uint32_t extra = wide ? 2u * len : len;
        if (extra > vm->str_append_cap - used) break;
        uint8_t *dest = vm->str_append_base + used;
        if (size == extra)
            memcpy(dest, data, extra);
        else
            for (uint32_t i = 0; i < len; i++) {
                uint16_t x = data[i];
                memcpy(dest + 2u * i, &x, 2);
            }
        units += len;
        used += extra;
        for (unsigned i = 0; i < s->write_count; ++i)
            regs[s->writes[i]] = s->v[s->sources[i]];
        for (unsigned i = 0; i < s->carry_count; ++i)
            s->v[s->carry[i] + 1] = regs[s->carry[i]];
        paid += cost;
    }
done:
    if (used != bytes) {
        uint32_t off = vm->nursery_ptr;
        uint64_t value[4] = {(uint64_t)(CELL_STRING_EXT | FLAG_EXTERNAL | wide) | ((uint64_t)units << 32),
                             (uint64_t)ext << 32, handle, used};
        memcpy(cage + off, value, sizeof(value));
        vm->nursery_ptr += 32u;
        vm->str_append_used = used;
        sv = STAG_STRING | off;
        memcpy(cage + cell + OFF_UPVAL_VALUE, &sv, 4);
        /* The cell is young or already remembered. */
    }
    return paid;
}

static __attribute__((noinline)) uint32_t method_loop(VmState *vm, uint8_t *cage, CallFrame *fp,
                                                      uint64_t *regs, const uint8_t *start,
                                                      const uint8_t *end, uint32_t budget,
                                                      const Pic4 *ics) {
    if (vm->gc_stress || budget <= 2u || fp->num_regs > ML_REG) return 0;
    MethodLoop s;
    if (!method_gather(&s, vm, cage, fp, regs, ics, start, end)) return 0;
    if (*start == OP_GET_LENGTH && s.effect.kind != ML_APPEND) return 0;
    if (s.effect.kind == ML_APPEND && !method_append_proof(&s, fp->num_regs)) return 0;
    method_hoist(&s, fp->num_regs);
    if (s.effect.kind == ML_APPEND) return method_append(&s, vm, cage, regs, budget);
    if (!s.effect.kind && s.carry_count) {
        uint32_t n = method_span(&s, regs, budget);
        if (n) return n;
    }
    uint32_t used = method_stream(&s, vm, cage, regs, budget);
    if (used) return used;
    return method_laps(&s, vm, cage, regs, budget);
}
#endif
