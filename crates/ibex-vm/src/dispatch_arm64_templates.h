/* @ref LLP 0001#3.4 — a native action must miss before effects.
 * One list defines its table, selector and handlers. The argument layout
 * comes from the opcode. Only the live callee can authorize the operation. */
#define FOREACH_NATIVE_ACTION(X) \
    X(CALL_THIS1,   MATH_FLOOR,          UNARY) \
    X(CALL_THIS1,   MATH_ROUND,          UNARY) \
    X(CALL_THIS1,   ARRAY_IS_ARRAY,      ARRAY) \
    X(CALL_THIS1,   STRING_CHAR_CODE_AT, UNIT) \
    X(CALL1,        ARRAY_IS_ARRAY,      ARRAY) \
    X(CALL_PROP1_8, MATH_FLOOR,          UNARY) \
    X(CALL_PROP1_8, ARRAY_IS_ARRAY,      ARRAY) \
    X(CALL_PROP1_8, STRING_CHAR_CODE_AT, UNIT) \
    X(CALL_THIS2,   MATH_MAX,            MIN_MAX) \
    X(CALL_THIS2,   MATH_MIN,            MIN_MAX) \
    X(CALL_THIS2,   MATH_IMUL,           IMUL) \
    X(CALL_PROP2_8, MATH_IMUL,           IMUL)

/* @ref LLP 0001#3.4 — in a hardened realm a verified frozen method on
 * the intrinsic prototype does not require another slot read. Its receiver
 * brand, chain and absence of shadowing properties remain live guards. */
#define FOREACH_FIXED_ACTION(X) \
    X(CALL_PROP1_8, STRING_CHAR_CODE_AT, STRING, UNIT, 1) \
    X(CALL_PROP1_8, STRING_CHAR_AT, STRING, UNIT, 1) \
    X(CALL_PROP1_8, MAP_GET, MAP, COLL, 1) \
    X(CALL_PROP1_8, MAP_HAS, MAP, COLL, 1) \
    X(CALL_PROP1_8, SET_HAS, SET, COLL, 1) \
    X(CALL_PROP0_8, ARRAY_POP, ARRAY, POP, 0) \
    X(CALL_PROP1_8, ARRAY_PUSH, ARRAY, PUSH, 1) \
    X(CALL_PROP1_8, STRING_INCLUDES, STRING, SEARCH, 1) \
    X(CALL_PROP1_8, STRING_INDEX_OF, STRING, SEARCH, 1)

#define INDEX_ACTION(op_, id_, kind_) ACTION_##op_##_##id_,
#define INDEX_FIXED(op_, id_, shape_, kind_, arity_) FIXED_##op_##_##id_,
enum { FOREACH_NATIVE_ACTION(INDEX_ACTION) FOREACH_FIXED_ACTION(INDEX_FIXED) ACTION_COUNT };
#undef INDEX_FIXED
#undef INDEX_ACTION

extern uint32_t ibex_frozen_method(const VmState *, uint32_t, uint32_t, uint32_t);
static void *fixed_action(const VmState *vm, const uint8_t *ip, uint32_t id, void *const *labels) {
    if (id > UINT16_MAX) return NULL;
    uint32_t receiver, name;
    void *action;
    switch (((uint32_t)*ip << 16) | id) {
#define FIXED_TARGET(op_, id_, shape_, kind_, arity_) \
        case (OP_##op_ << 16) | BID_##id_: { \
            _Static_assert(OP_LEN_##op_ == 5u + arity_, "narrow method operand layout"); \
            receiver = SYNTH_SHAPE_##shape_; \
            name = ip[3 + arity_]; \
            action = labels[FIXED_##op_##_##id_]; \
            break; \
        }
        FOREACH_FIXED_ACTION(FIXED_TARGET)
#undef FIXED_TARGET
        default: return NULL;
    }
    return ibex_frozen_method(vm, receiver, name, id) ? action : NULL;
}

IBEX_ALWAYS_INLINE int unshadowed_method(
    const uint8_t *cage, uint64_t value, uint32_t kind, uint32_t proto
) {
    _Static_assert(OFF_COLL_PROTO == OFF_ARR_PROTO && OFF_COLL_PROPS == OFF_ARR_PROPS,
                   "collection and array receiver layout");
    if ((value & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *obj = cage + (uint32_t)value;
    if (*obj != kind || rd_u32(obj + OFF_ARR_PROTO) != proto) return 0;
    return rd_u32(obj + OFF_ARR_PROPS) == 0;
}

IBEX_ALWAYS_INLINE void *native_action(uint8_t op, uint32_t id, void *const *labels) {
    if (id > UINT16_MAX) return NULL;
    switch ((op << 16) | id) {
#define CHOOSE_ACTION(op_, id_, kind_) \
        case (OP_##op_ << 16) | BID_##id_: return labels[ACTION_##op_##_##id_];
        FOREACH_NATIVE_ACTION(CHOOSE_ACTION)
#undef CHOOSE_ACTION
        default: return NULL;
    }
}

IBEX_ALWAYS_INLINE int inline_imul(uint64_t a, uint64_t b, uint64_t *out) {
    if (a >= FIRST_TAG_BITS || b >= FIRST_TAG_BITS) return 0;
    uint32_t x = (uint32_t)js_to_i32(u64_to_f64(a));
    uint32_t y = (uint32_t)js_to_i32(u64_to_f64(b));
    *out = f64_to_u64((double)(int32_t)(x * y));
    return 1;
}

/* @ref LLP 0032.002#2.2 — frame templates are interpreter-only scalar
 * words. Slot zero is the handler. Slots one and two contain the frame's
 * immutable last 16 bytes: fn_id/nregs/dst/len and argc/module. A call
 * re-reads the actual closure and current metadata before publication. */
static __attribute__((noinline)) void observe_call(
    const VmState *vm, const uint8_t *ip, uint64_t *regs, const uint8_t *cage,
    Pic4 *ics, Arm64Table jt, void *const *primary, void *const *ready, void *const *native
) {
    uint8_t op = *ip, len = OP_LENGTHS[op];
    uintptr_t *record = dispatch_words(jt, ip);
    uint64_t callee;
    uint32_t argc;
    if (!ready[op] || len < 3) goto reject;
    switch (op) {
        case OP_CALL: argc = ip[3]; break;
        case OP_CALL0: case OP_CALL_THIS0:
        case OP_CALL_PROP0: case OP_CALL_PROP0_8: argc = 0; break;
        case OP_CALL1: case OP_CALL_THIS1:
        case OP_CALL_PROP1: case OP_CALL_PROP1_8: argc = 1; break;
        case OP_CALL2: case OP_CALL_THIS2:
        case OP_CALL_PROP2: case OP_CALL_PROP2_8: argc = 2; break;
        case OP_CALL3: argc = 3; break;
        default: goto reject;
    }
    /* A64_COPY_WINDOW is bounded to eight arguments. */
    if (argc > 8) goto reject;
    switch (op) {
        case OP_CALL_PROP0: case OP_CALL_PROP0_8:
        case OP_CALL_PROP1: case OP_CALL_PROP1_8:
        case OP_CALL_PROP2: case OP_CALL_PROP2_8:
            callee = arm64_method(vm, cage, regs[ip[2]], ics + ip[len - 1]).callee;
            if (!callee) goto retry;
            break;
        default: callee = regs[ip[2]];
    }
    if ((callee & PTAG_MASK) != PTAG_OBJECT) goto reject;
    const uint8_t *obj = cage + (uint32_t)callee;
    if (obj[0] == CELL_NATIVE_FN) {
        if (rd_u32(obj + OFF_NF_BOUND_CAP)) goto reject;
        void *action = fixed_action(vm, ip, rd_u32(obj + 4), native);
        if (!action) action = native_action(op, rd_u32(obj + 4), native);
        if (!action) goto reject;
        record[0] = (uintptr_t)action;
        return;
    }
    if (obj[0] != CELL_CLOSURE || rd_u32(obj + OFF_CL_MOD_ID) != vm->cur_module_id) goto reject;
    uint32_t fn = rd_u32(obj + 4);
    if (fn >= vm->num_funcs) goto reject;
    const FuncExecMeta *m = vm->funcs + fn;
    if (!m->code) goto retry;
    /* Only plans executed within the callee may use the ordinary
     * activation template. Entry projections still need their probes. */
    if ((m->flags & FUNC_FLAG_CLASS_CTOR) || m->aot_fn ||
        (m->init_kind && m->init_kind != RECORD_DIFF &&
         m->init_kind != UNUSED_ARGUMENT && m->init_kind != COPY_KEYS &&
         m->init_kind != FILTER_KEYS && m->init_kind != RECORD_EQUAL)) goto reject;
    uint32_t nregs = m->num_regs;
    if (nregs < argc) nregs = argc;
    record[1] = fn | ((uint64_t)nregs << 32) | ((uint64_t)ip[1] << 48) | ((uint64_t)len << 56);
    record[2] = argc | ((uint64_t)vm->cur_module_id << 32);
    if (len > 3) record[3] = 0;
    record[0] = (uintptr_t)ready[op];
    return;
retry:
    /* The untrained operand word initially holds a handler address.
     * Bound retries while a method lookup warms up and verifies a body. */
    if (record[1] != 5) {
        record[1] = record[1] < 5u ? record[1] + 1u : 1u;
        return;
    }
reject:
    record[0] = (uintptr_t)primary[op];
}

/* The record holds no addresses. Reacquire the same-module function
 * metadata and the live closure, even for a previously seen function ID.
 * Recheck ordinary closure kind, module, verified code, no AOT, frame
 * and register bounds, and entry fuel before the first frame write. */
#define REC_START \
    "add %x[cursor], %x[table], %x[pc], lsl #3\n\t" \
    "ldp %x[id], %x[module], [%x[cursor], #8]\n\t" \
    "ldrh %w[base], [%x[frame], #52]\n\t" \
    "ldr %x[cursor], [%x[vm], #%c[functions]]\n\t" \
    "mov %w[size], #48\n\t" \
    "umaddl %x[cursor], %w[id], %w[size], %x[cursor]\n\t" \
    "add %x[base], %x[r], %x[base], lsl #3\n\t" \
    "ubfx %x[size], %x[id], #32, #16\n\t"

#define REC_TAG \
    "asr %x[tmp], %x[callee], #48\n\t" \
    "cmn %x[tmp], #2\n\t" \
    "b.ne %l[miss]\n\t" \
    "ldr %x[hdr], [%x[cage], %w[callee], uxtw]\n\t"

#define REC_TEST(receiver_) \
    "ldp %x[code], %x[cache_next], [%x[cursor]]\n\t" \
    "ldr %x[cursor], [%x[cursor], #24]\n\t" \
    "eor %x[tmp], %x[hdr], %x[id], lsl #32\n\t" \
    "and %x[tmp], %x[tmp], #0xffffffff000000ff\n\t" \
    "cmp %x[tmp], #8\n\t" \
    "b.ne %l[miss]\n\t" \
    "add %x[tmp], %x[cage], %w[callee], uxtw\n\t" \
    "ldr %w[tmp], [%x[tmp], #20]\n\t" \
    "cbz %x[code], %l[miss]\n\t" \
    "cbnz %x[cursor], %l[miss]\n\t" \
    "add %x[frame_next], %x[frame], #64\n\t" \
    "ldr %x[cursor], [%x[vm], #%c[frames_end]]\n\t" \
    "ldr %x[undef], [%x[vm], #%c[regs_end]]\n\t" \
    "add %x[end], %x[base], %x[size], lsl #3\n\t" \
    "cmp %x[tmp], %x[module], lsr #32\n\t" \
    "sub %x[undef], %x[undef], #64\n\t" \
    "ccmp %x[undef], %x[end], #0, eq\n\t" \
    "ccmp %x[cursor], %x[frame_next], #0, hs\n\t" \
    "ccmp %w[budget], #1, #0, hi\n\t" \
    "b.ls %l[miss]\n\t" \
    "mov %x[undef], #0x800000000000\n\t" \
    "movk %x[undef], #0xfff9, lsl #48\n\t" \
    "add %x[cursor], %x[pc], #%c[len]\n\t" \
    "stp %x[cursor], %x[r], [%x[frame], #64]\n\t" \
    "stp %x[caches], %x[base], [%x[frame], #80]\n\t" \
    "stp %x[callee], %x[" #receiver_ "], [%x[frame], #96]\n\t" \
    "stp %x[id], %x[module], [%x[frame], #112]\n\t" \
    "dup v0.2d, %x[undef]\n\t"
/* @ref LLP 0001#3.4 — REC_TEST requires eight spare slots after the frame.
 * argc never exceeds the register count. Even an empty suffix can write
 * one full group without touching a live argument or leaving the slab. */
#define REC_N(n_) \
    "add %x[cursor], %x[base], #8*" #n_ "\n\t"
#define REC_DYN \
    "mov %w[count], %w[module]\n\t" \
    "add %x[cursor], %x[base], %x[count], lsl #3\n\t"
#define REC_FILL \
    "8:\n\t" \
    "stp q0, q0, [%x[cursor]], #32\n\t" \
    "stp q0, q0, [%x[cursor]], #32\n\t" \
    "cmp %x[cursor], %x[end]\n\t" \
    "b.lo 8b\n\t"

#define REC_SOURCE \
    "ldrb %w[src], [%x[pc], #2]\n\t"
#define REC_CALL \
    "add %x[src], %x[r], %x[src], lsl #3\n\t" \
    "ldp %x[callee], %x[receiver], [%x[src]]\n\t"
#define REC_THIS \
    "ldrb %w[receiver], [%x[pc], #3]\n\t" \
    "ldr %x[receiver], [%x[r], %x[receiver], lsl #3]\n\t"
#define REC_ARG \
    "ldrb %w[id], [%x[pc], #4]\n\t" \
    "ldr %x[id], [%x[r], %x[id], lsl #3]\n\t" \
    "str %x[id], [%x[base]]\n\t"
#define REC_TWO \
    "ldrb %w[id], [%x[pc], #4]\n\t" \
    "ldrb %w[tmp], [%x[pc], #5]\n\t" \
    "ldr %x[id], [%x[r], %x[id], lsl #3]\n\t" \
    "ldr %x[tmp], [%x[r], %x[tmp], lsl #3]\n\t" \
    "stp %x[id], %x[tmp], [%x[base]]\n\t"

#define REC_GO "ldr %x[next], [%x[table], %x[code], lsl #3]\n\t"
/* A method can consume the callee's leading LoadThis after publishing
 * all arguments and undefined registers. No intervening effect or poll. */
#define REC_RECEIVER \
    "ldrb %w[tmp], [%x[code]]\n\t" \
    "cmp %w[tmp], #%c[load_this]\n\t" \
    "b.ne 7f\n\t" \
    "ldrb %w[tmp], [%x[code], #1]\n\t" \
    "add %x[code], %x[code], #2\n\t" \
    "str %x[receiver], [%x[base], %x[tmp], lsl #3]\n\t" \
    "7:\n\t" REC_GO
_Static_assert(OP_LEN_LOAD_THIS == 2, "receiver entry");
#define REC_OUTPUT \
    A64_TMP(next), A64_TMP(code), A64_TMP(cache_next), A64_TMP(base), \
    A64_TMP(frame_next), A64_TMP(id), A64_TMP(module), A64_TMP(size), \
    A64_TMP(tmp), A64_TMP(end), A64_TMP(cursor), A64_TMP(undef)

IBEX_ALWAYS_INLINE Arm64Entry arm64_call_template(
    int op, const VmState *vm, const uint8_t *ip, uint64_t *regs,
    CallFrame *fp, const uint8_t *cage, Pic4 *ics, uint32_t budget, Arm64Table jt,
    Arm64Method method, uint64_t ov
) {
    void *next;
    const uint8_t *code;
    Pic4 *cache_next;
    CallFrame *frame_next;
    uint64_t *base;
    uint64_t callee, receiver, src, hdr, id, module, size, count, tmp, end, cursor, undef;
    switch (op) {
        case OP_CALL0:
            __asm__ volatile goto(
                REC_SOURCE A64_DIRECT REC_START REC_TAG REC_TEST(undef) REC_N(0) REC_FILL REC_GO
                : REC_OUTPUT, A64_TMP(src), A64_TMP(callee), A64_TMP(hdr)
                : A64_CALL_INPUTS(CALL0)
                : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
            break;
        case OP_CALL1:
            __asm__ volatile goto(
                REC_SOURCE A64_DIRECT REC_START REC_TAG REC_TEST(undef) REC_N(1) A64_ONE_ARG REC_FILL REC_GO
                : REC_OUTPUT, A64_TMP(src), A64_TMP(callee), A64_TMP(hdr)
                : A64_CALL_INPUTS(CALL1)
                : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
            break;
        case OP_CALL2:
            __asm__ volatile goto(
                REC_SOURCE A64_DIRECT REC_START REC_TAG REC_TEST(undef) REC_N(2) A64_TWO_ARGS REC_FILL REC_GO
                : REC_OUTPUT, A64_TMP(src), A64_TMP(callee), A64_TMP(hdr)
                : A64_CALL_INPUTS(CALL2)
                : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
            break;
        case OP_CALL3:
            __asm__ volatile goto(
                REC_SOURCE A64_DIRECT REC_START REC_TAG REC_TEST(undef) REC_N(3) A64_THREE_ARGS REC_FILL REC_GO
                : REC_OUTPUT, A64_TMP(src), A64_TMP(callee), A64_TMP(hdr)
                : A64_CALL_INPUTS(CALL3)
                : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
            break;
        case OP_CALL:
            __asm__ volatile goto(
                REC_SOURCE REC_CALL REC_START REC_TAG REC_TEST(receiver) REC_DYN A64_COPY_WINDOW REC_FILL REC_GO
                : REC_OUTPUT, A64_TMP(src), A64_TMP(callee), A64_TMP(hdr), A64_TMP(receiver), A64_TMP(count)
                : A64_CALL_INPUTS(CALL)
                : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
            break;
        case OP_CALL_THIS0:
            __asm__ volatile goto(
                REC_SOURCE A64_DIRECT REC_THIS REC_START REC_TAG REC_TEST(receiver) REC_N(0) REC_FILL REC_RECEIVER
                : REC_OUTPUT, A64_TMP(src), A64_TMP(callee), A64_TMP(hdr), A64_TMP(receiver)
                : A64_CALL_INPUTS(CALL_THIS0), [load_this] "i"(OP_LOAD_THIS)
                : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
            break;
        case OP_CALL_THIS1:
            __asm__ volatile goto(
                REC_SOURCE A64_DIRECT REC_THIS REC_START REC_TAG REC_TEST(receiver) REC_N(1) REC_ARG REC_FILL REC_RECEIVER
                : REC_OUTPUT, A64_TMP(src), A64_TMP(callee), A64_TMP(hdr), A64_TMP(receiver)
                : A64_CALL_INPUTS(CALL_THIS1), [load_this] "i"(OP_LOAD_THIS)
                : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
            break;
        case OP_CALL_THIS2:
            __asm__ volatile goto(
                REC_SOURCE A64_DIRECT REC_THIS REC_START REC_TAG REC_TEST(receiver) REC_N(2) REC_TWO REC_FILL REC_RECEIVER
                : REC_OUTPUT, A64_TMP(src), A64_TMP(callee), A64_TMP(hdr), A64_TMP(receiver)
                : A64_CALL_INPUTS(CALL_THIS2), [load_this] "i"(OP_LOAD_THIS)
                : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
            break;
#define CALL_METHOD_TEMPLATE(name_, argc_, args_) \
        case OP_##name_: \
            __asm__ volatile goto( \
                REC_START REC_TEST(receiver) REC_N(argc_) args_ REC_FILL REC_RECEIVER \
                : REC_OUTPUT \
                : A64_CALL_INPUTS(name_), [load_this] "i"(OP_LOAD_THIS), \
                  [callee] "r"(method.callee), [hdr] "r"(method.header), [receiver] "r"(ov) \
                : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss); \
            break;
        CALL_METHOD_TEMPLATE(CALL_PROP0_8, 0, "")
        CALL_METHOD_TEMPLATE(CALL_PROP1_8, 1, A64_ONE_ARG)
        CALL_METHOD_TEMPLATE(CALL_PROP2_8, 2, A64_TWO_ARGS)
        CALL_METHOD_TEMPLATE(CALL_PROP0, 0, "")
        CALL_METHOD_TEMPLATE(CALL_PROP1, 1, A64_ONE_ARG)
        CALL_METHOD_TEMPLATE(CALL_PROP2, 2, A64_TWO_ARGS)
#undef CALL_METHOD_TEMPLATE
        default: goto miss;
    }
    return (Arm64Entry){code, base, frame_next, cache_next, next, 1, 0};
miss:
    return (Arm64Entry){0};
}

/* One list defines both the training table and its continuations. */
#define FOREACH_FRAME_TEMPLATE(X) \
    X(CALL0, call0, DIRECT) \
    X(CALL1, call1, DIRECT) \
    X(CALL2, call2, DIRECT) \
    X(CALL3, call3, DIRECT) \
    X(CALL, call, DIRECT) \
    X(CALL_THIS0, call_this0, DIRECT) \
    X(CALL_THIS1, call_this1, DIRECT) \
    X(CALL_THIS2, call_this2, DIRECT) \
    X(CALL_PROP0_8, call_prop0_8, METHOD) \
    X(CALL_PROP1_8, call_prop1_8, METHOD) \
    X(CALL_PROP2_8, call_prop2_8, METHOD) \
    X(CALL_PROP0, call_prop0, METHOD) \
    X(CALL_PROP1, call_prop1, METHOD) \
    X(CALL_PROP2, call_prop2, METHOD)

/* Resolve a method through its live IC. No closure or prototype
 * pointer survives a call. A miss retires only this site's template. */
#define RESOLVE_DIRECT(name_) \
        uint64_t receiver = 0; \
        Arm64Method method = {0};
#define RESOLVE_METHOD(name_) \
        uint64_t receiver = regs[ip[2]]; \
        Arm64Method method = arm64_method(vm, cage, receiver, ics + ip[OP_LEN_##name_ - 1]);
