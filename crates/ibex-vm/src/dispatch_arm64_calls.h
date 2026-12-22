/* @ref LLP 0032.002#2.2 — invoke same-module plain closures in the
 * interpreter. Function metadata remains live and unmodified. Verification,
 * AOT, constructors, special entry plans, limits and the last tick stay in
 * the common C path. No branch may leave after writing the new frame. */
#ifdef IBEX_ARM64_DISPATCH
#define A64_LAYOUT(type_, field_, off_) (offsetof(type_, field_) == (off_))
_Static_assert(sizeof(CallFrame) == 64 && A64_LAYOUT(CallFrame, saved_ip, 0) &&
               A64_LAYOUT(CallFrame, saved_regs, 8) && A64_LAYOUT(CallFrame, saved_ics, 16) &&
               A64_LAYOUT(CallFrame, regs, 24) && A64_LAYOUT(CallFrame, closure, 32) &&
               A64_LAYOUT(CallFrame, this_val, 40) && A64_LAYOUT(CallFrame, fn_id, 48) &&
               A64_LAYOUT(CallFrame, num_regs, 52) && A64_LAYOUT(CallFrame, dst_reg, 54) &&
               A64_LAYOUT(CallFrame, call_len, 55) && A64_LAYOUT(CallFrame, argc, 56) &&
               A64_LAYOUT(CallFrame, mod_id, 60), "ARM64 CallFrame");
_Static_assert(sizeof(FuncExecMeta) == 48 && A64_LAYOUT(FuncExecMeta, code, 0) &&
               A64_LAYOUT(FuncExecMeta, ics, 8) && A64_LAYOUT(FuncExecMeta, aot_fn, 24) &&
               A64_LAYOUT(FuncExecMeta, num_regs, 32) && A64_LAYOUT(FuncExecMeta, flags, 40) &&
               A64_LAYOUT(FuncExecMeta, init_kind, 42) && FUNC_FLAG_CLASS_CTOR == 1u,
               "ARM64 function metadata");
_Static_assert(CELL_CLOSURE == 8u && OFF_CL_MOD_ID == 20u, "ARM64 closure layout");

/* The first two input registers of CALL are the target and 'this'.
 * Its contiguous arguments begin two words later. The verifier guarantees
 * that every source lies inside the caller, disjoint from the new frame. */
#define A64_WINDOW \
    "ldrb %w[count], [%x[pc], #3]\n\t" \
    "add %x[src], %x[r], %x[src], lsl #3\n\t" \
    "ldp %x[callee], %x[receiver], [%x[src]]\n\t" \
    "cmp %w[count], #8\n\t" \
    "b.hi %l[miss]\n\t"
#define A64_DIRECT \
    "ldr %x[callee], [%x[r], %x[src], lsl #3]\n\t"
#define A64_NARGS(n_) "mov %w[count], #" #n_ "\n\t"
#define A64_MAX_REGS \
    "cmp %w[size], %w[count]\n\t" \
    "csel %w[size], %w[size], %w[count], hs\n\t"
#define A64_ONE_ARG \
    "ldrb %w[id], [%x[pc], #3]\n\t" \
    "ldr %x[id], [%x[r], %x[id], lsl #3]\n\t" \
    "str %x[id], [%x[base]]\n\t"
#define A64_TWO_ARGS \
    "ldrb %w[id], [%x[pc], #3]\n\t" \
    "ldrb %w[tmp], [%x[pc], #4]\n\t" \
    "ldr %x[id], [%x[r], %x[id], lsl #3]\n\t" \
    "ldr %x[tmp], [%x[r], %x[tmp], lsl #3]\n\t" \
    "stp %x[id], %x[tmp], [%x[base]]\n\t"
#define A64_THREE_ARGS A64_TWO_ARGS \
    "ldrb %w[id], [%x[pc], #5]\n\t" \
    "ldr %x[id], [%x[r], %x[id], lsl #3]\n\t" \
    "str %x[id], [%x[base], #16]\n\t"
/* For 4..8 arguments, copy the first and last four. Every overlapping
 * destination receives the same value. For 1..3, use the two ends too. */
#define A64_COPY_WINDOW \
    "cmp %w[count], #4\n\t" \
    "b.lo 1f\n\t" \
    "add %x[tmp], %x[src], %x[count], lsl #3\n\t" \
    "ldp q1, q2, [%x[src], #16]\n\t" \
    "ldp q3, q4, [%x[tmp], #-16]\n\t" \
    "stp q1, q2, [%x[base]]\n\t" \
    "stp q3, q4, [%x[cursor], #-32]\n\t" \
    "b 2f\n\t" \
    "1: cbz %w[count], 2f\n\t" \
    "ldr %x[id], [%x[src], #16]\n\t" \
    "str %x[id], [%x[base]]\n\t" \
    "cmp %w[count], #2\n\t" \
    "b.lo 2f\n\t" \
    "add %x[tmp], %x[src], %x[count], lsl #3\n\t" \
    "ldr q1, [%x[tmp]]\n\t" \
    "stur q1, [%x[cursor], #-16]\n\t" \
    "2:\n\t"

/* Fill all non-argument registers before any helper can observe them.
 * At most 16 slots remain when the two end stores overlap. */
#define A64_UNDEFINED_SUFFIX \
    "cmp %w[size], #4\n\t" \
    "b.lo 5f\n\t" \
    "cmp %w[size], #16\n\t" \
    "b.ls 4f\n\t" \
    "3: stp q0, q0, [%x[cursor]], #32\n\t" \
    "stp q0, q0, [%x[cursor]], #32\n\t" \
    "sub %w[size], %w[size], #8\n\t" \
    "cmp %w[size], #16\n\t" \
    "b.hi 3b\n\t" \
    "4: stp q0, q0, [%x[cursor]]\n\t" \
    "stp q0, q0, [%x[end], #-32]\n\t" \
    "cmp %w[size], #8\n\t" \
    "b.ls 6f\n\t" \
    "stp q0, q0, [%x[cursor], #32]\n\t" \
    "stp q0, q0, [%x[end], #-64]\n\t" \
    "b 6f\n\t" \
    "5: cbz %w[size], 6f\n\t" \
    "str %x[undef], [%x[cursor]]\n\t" \
    "cmp %w[size], #1\n\t" \
    "b.eq 6f\n\t" \
    "stur q0, [%x[end], #-16]\n\t" \
    "6:\n\t"


#define A64_CALLEE_OPCODE A64_ROUTE("", "ldrb %w[tmp], [%x[code]]\n\t")
#define A64_CALLEE_HANDLER A64_ROUTE( \
    "ldr %x[next], [%x[table], %x[code], lsl #3]\n\t", \
    "ldr %x[next], [%x[table], %w[tmp], uxtw #3]\n\t")
#define A64_CALL_SOURCE A64_DST "ldrb %w[src], [%x[pc], #2]\n\t"
#define A64_TARGET_FUNCTION \
        "asr %x[tmp], %x[callee], #48\n\t" \
        "cmn %x[tmp], #2\n\t" \
        "b.ne %l[miss]\n\t" \
        "add %x[tmp], %x[cage], %w[callee], uxtw\n\t" \
        "ldr %x[id], [%x[tmp]]\n\t" \
        "ldr %x[cursor], [%x[vm], #%c[functions]]\n\t" \
        "ldrh %w[base], [%x[frame], #52]\n\t" \
        "ldr %w[size], [%x[vm], #%c[function_count]]\n\t" \
        "and %w[module], %w[id], #255\n\t" \
        "cmp %w[module], #8\n\t" \
        "b.ne %l[miss]\n\t" \
        "ldr %w[module], [%x[tmp], #20]\n\t" \
        "ldr %w[tmp], [%x[vm], #%c[active_module]]\n\t" \
        "lsr %x[id], %x[id], #32\n\t" \
        "cmp %w[module], %w[tmp]\n\t" \
        "ccmp %w[id], %w[size], #2, eq\n\t" \
        "b.hs %l[miss]\n\t" \
        "mov %w[size], #48\n\t" \
        "madd %x[plan], %x[id], %x[size], %x[cursor]\n\t" \
        "ldp %x[code], %x[cache_next], [%x[plan]]\n\t" \
        "ldr %x[undef], [%x[plan], #24]\n\t" \
        "ldr %w[end], [%x[plan], #40]\n\t" \
        "ldrh %w[size], [%x[plan], #32]\n\t" \
        "add %x[base], %x[r], %x[base], lsl #3\n\t" \
        "cbz %x[code], %l[miss]\n\t" \
        "cbnz %x[undef], %l[miss]\n\t" \
        "tst %w[end], #1\n\t" \
        "b.ne %l[miss]\n\t" \
        "ubfx %w[undef], %w[end], #16, #8\n\t"
/* A verified special entry may return its descriptor to the caller before
 * any stores. Ordinary entries transfer control through the first opcode. */
#define A64_SELECT_PROJECTION \
        "cbz %w[undef], 9f\n\t" \
        "mov %x[next], #0\n\t" \
        "b 8f\n\t" \
        "9: "
#define A64_REJECT_PLAN \
        "cbnz %w[undef], %l[miss]\n\t"
#define A64_FINISH_PROJECTION "8: "
#define A64_FRAME_HEADER(receiver_, selection_) \
        "add %x[frame_next], %x[frame], #64\n\t" \
        "ldr %x[cursor], [%x[vm], #%c[frames_end]]\n\t" \
        "ldr %x[tmp], [%x[vm], #%c[regs_end]]\n\t" \
        "add %x[end], %x[base], %x[size], lsl #3\n\t" \
        "cmp %x[tmp], %x[end]\n\t" \
        "ccmp %x[cursor], %x[frame_next], #0, hs\n\t" \
        "ccmp %w[budget], #1, #0, hi\n\t" \
        "b.ls %l[miss]\n\t" \
        selection_ \
        A64_CALLEE_OPCODE \
        "mov %x[undef], #0x800000000000\n\t" \
        "movk %x[undef], #0xfff9, lsl #48\n\t" \
        A64_CALLEE_HANDLER \
        "add %x[cursor], %x[pc], #%c[len]\n\t" \
        "add %w[dst], %w[dst], #%c[packed_step]\n\t" \
        "stp %x[cursor], %x[r], [%x[frame], #64]\n\t" \
        "stp %x[caches], %x[base], [%x[frame], #80]\n\t" \
        "stp %x[callee], %x[" #receiver_ "], [%x[frame], #96]\n\t" \
        "orr %x[id], %x[id], %x[size], lsl #32\n\t" \
        "orr %x[id], %x[id], %x[dst], lsl #48\n\t" \
        "str %x[id], [%x[frame], #112]\n\t" \
        "stp %w[count], %w[module], [%x[frame], #120]\n\t" \
        "dup v0.2d, %x[undef]\n\t" \
        "sub %w[size], %w[size], %w[count]\n\t" \
        "add %x[cursor], %x[base], %x[count], lsl #3\n\t"
#define A64_CALL_OUTPUTS \
    A64_TMP(plan), A64_TMP(next), A64_TMP(code), A64_TMP(cache_next), A64_TMP(base), \
          A64_TMP(frame_next), A64_TMP(callee), A64_TMP(receiver), A64_TMP(src), \
          A64_TMP(count), A64_TMP(dst), A64_TMP(id), A64_TMP(module), A64_TMP(size), \
          A64_TMP(tmp), A64_TMP(end), A64_TMP(cursor), A64_TMP(undef)
#define A64_CALL_INPUTS(step_) \
    A64_STATE, [cage] "r"(cage), [frame] "r"(fp), [budget] "r"(budget), \
          [caches] "r"(ics), [vm] "r"(vm), [len] "i"(OP_LEN_##step_), \
          [packed_step] "i"(256u * OP_LEN_##step_), \
          [functions] "i"(offsetof(VmState, funcs)), [function_count] "i"(offsetof(VmState, num_funcs)), \
          [active_module] "i"(offsetof(VmState, cur_module_id)), \
          [frames_end] "i"(offsetof(VmState, frames_end)), [regs_end] "i"(offsetof(VmState, reg_stack_end))

/* A miss has ready == 0. A ready entry with a null target carries
 * verified metadata only. A nonnull target carries the complete next frame. */
typedef struct {
    const uint8_t *ip;
    uint64_t *regs;
    CallFrame *frame;
    Pic4 *ics;
    void *target;
    int ready;
    const FuncExecMeta *plan;
} Arm64Entry;

/* One call interpretation per opcode. The caller supplies a constant op,
 * so the five guards specialize without a second run-time dispatch. */
IBEX_ALWAYS_INLINE Arm64Entry arm64_call(
    uint8_t operation, const VmState *vm, const uint8_t *ip, uint64_t *regs,
    CallFrame *fp, const uint8_t *cage, Pic4 *ics, uint32_t budget, Arm64Table jt
) {
    void *next;
    const uint8_t *code;
    Pic4 *cache_next;
    const FuncExecMeta *plan;
    CallFrame *frame_next;
    uint64_t *base;
    uint64_t callee, receiver, src, count, dst, id, module, size, tmp, end, cursor, undef;
    /* The verifier guarantees at least one register per function. */
    switch (operation) {
    case OP_CALL0:
        __asm__ volatile goto(
            A64_CALL_SOURCE A64_DIRECT A64_TARGET_FUNCTION A64_NARGS(0)
            A64_FRAME_HEADER(undef, A64_REJECT_PLAN) A64_UNDEFINED_SUFFIX
            : A64_CALL_OUTPUTS : A64_CALL_INPUTS(CALL0)
            : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
        break;
    case OP_CALL1:
        __asm__ volatile goto(
            A64_CALL_SOURCE A64_DIRECT A64_TARGET_FUNCTION A64_NARGS(1)
            A64_FRAME_HEADER(undef, A64_SELECT_PROJECTION) A64_ONE_ARG A64_UNDEFINED_SUFFIX A64_FINISH_PROJECTION
            : A64_CALL_OUTPUTS : A64_CALL_INPUTS(CALL1)
            : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
        break;
    case OP_CALL2:
        __asm__ volatile goto(
            A64_CALL_SOURCE A64_DIRECT A64_TARGET_FUNCTION A64_NARGS(2) A64_MAX_REGS
            A64_FRAME_HEADER(undef, A64_SELECT_PROJECTION) A64_TWO_ARGS A64_UNDEFINED_SUFFIX A64_FINISH_PROJECTION
            : A64_CALL_OUTPUTS : A64_CALL_INPUTS(CALL2)
            : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
        break;
    case OP_CALL3:
        __asm__ volatile goto(
            A64_CALL_SOURCE A64_DIRECT A64_TARGET_FUNCTION A64_NARGS(3) A64_MAX_REGS
            A64_FRAME_HEADER(undef, A64_REJECT_PLAN) A64_THREE_ARGS A64_UNDEFINED_SUFFIX
            : A64_CALL_OUTPUTS : A64_CALL_INPUTS(CALL3)
            : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
        break;
    case OP_CALL:
        __asm__ volatile goto(
            A64_CALL_SOURCE A64_WINDOW A64_TARGET_FUNCTION A64_MAX_REGS
            A64_FRAME_HEADER(receiver, A64_REJECT_PLAN) A64_COPY_WINDOW A64_UNDEFINED_SUFFIX
            : A64_CALL_OUTPUTS : A64_CALL_INPUTS(CALL)
            : "v0", "v1", "v2", "v3", "v4", "cc", "memory" : miss);
        break;
    default: return (Arm64Entry){0};
    }
    return (Arm64Entry){ code, base, frame_next, cache_next, next, 1, plan };
miss:
    return (Arm64Entry){0};
}
#endif

/* @ref LLP 0001#3.4 — read a live, ordinary object-valued slot for
 * CALL_PROP. A cache entry never stores a callee. The fallback may run
 * a getter and collect. It retains the normal post-lookup argument reload. */
#ifdef IBEX_ARM64_DISPATCH
_Static_assert(CELL_ARRAY == 5u && CELL_CLOSURE == 8u && CELL_NATIVE_FN == 10u &&
               CELL_MAP == 16u && CELL_SET == 17u && CELL_REGEXP == 20u, "ARM64 receiver kinds");
_Static_assert(SYNTH_SHAPE_ARRAY == 0xffffff02u && SYNTH_SHAPE_MAP == 0xffffff03u &&
               SYNTH_SHAPE_SET == 0xffffff04u && SYNTH_SHAPE_REGEXP == 0xffffff05u &&
               SYNTH_SHAPE_FUNCTION == 0xffffff06u, "ARM64 receiver shapes");
_Static_assert(OFF_ARR_PROTO == 8u && OFF_ARR_PROPS == 16u &&
               OFF_CL_PROTO == 8u && OFF_CL_PROPS == 16u &&
               OFF_NF_PROTO == 8u && OFF_NF_PROPS == 16u &&
               OFF_COLL_PROTO == 8u && OFF_COLL_PROPS == 16u &&
               OFF_RE_PROTO == 8u && OFF_RE_PROPS == 24u &&
               offsetof(VmState, set_proto) == offsetof(VmState, map_proto) + 4,
               "ARM64 receiver layout");

/* @ref LLP 0031.007#charge — a potentially stepped Array.fill must
 * defer its lookup to C. Use the exact ibex_may_defer_fill_lookup test. */
#define A64_ARRAY_METHOD \
    "cmn %w[shape], #254\n\t" \
    "b.ne %l[miss]\n\t" \
    "ldr %w[proto], [%x[obj], #8]\n\t" \
    "ldr %w[kind], [%x[vm], #%c[array_proto]]\n\t" \
    "ldr %w[tmp], [%x[obj], #16]\n\t" \
    "cmp %w[kind], %w[proto]\n\t" \
    "ccmp %w[tmp], #0, #0, eq\n\t" \
    "b.ne %l[miss]\n\t" \
    "lsr %x[header], %x[header], #32\n\t" \
    "cmp %x[header], #1024\n\t" \
    "b.lo Lmethod_proto_%=\n\t" \
    "ldr %x[kind], [%x[vm], #%c[fuel]]\n\t" \
    "cmp %x[kind], %x[header], lsr #2\n\t" \
    "b.lo %l[miss]\n\t" \
    "b Lmethod_proto_%=\n\t"

/* Base Map and Set share adjacent receiver kinds and prototype offsets.
 * Custom prototypes and objects with shadow properties stay in C. */
#define A64_COLLECTION_METHOD \
    "sub %w[tmp], %w[kind], #16\n\t" \
    "cmp %w[tmp], #1\n\t" \
    "b.hi Lmethod_function_%=\n\t" \
    "sub %w[kind], %w[tmp], #253\n\t" \
    "cmp %w[shape], %w[kind]\n\t" \
    "b.ne %l[miss]\n\t" \
    "add %x[proto], %x[vm], %x[tmp], lsl #2\n\t" \
    "ldr %w[tmp], [%x[obj], #16]\n\t" \
    "ldr %w[kind], [%x[obj], #8]\n\t" \
    "ldr %w[proto], [%x[proto], #%c[map_proto]]\n\t" \
    "cbnz %w[tmp], %l[miss]\n\t" \
    "cbz %w[kind], %l[miss]\n\t" \
    "cmp %w[kind], %w[proto]\n\t" \
    "b.eq Lmethod_proto_%=\n\t" \
    "b %l[miss]\n\t"

#define A64_FUNCTION_METHOD \
    "Lmethod_function_%=:\n\t" \
    "and %w[tmp], %w[kind], #0xfffffffd\n\t" \
    "cmp %w[tmp], #8\n\t" \
    "b.ne Lmethod_regexp_%=\n\t" \
    "ldr %w[tmp], [%x[obj], #16]\n\t" \
    "cbnz %w[tmp], Lmethod_properties_%=\n\t" \
    "cmn %w[shape], #250\n\t" \
    "b.ne %l[miss]\n\t" \
    "ldr %w[kind], [%x[vm], #%c[function_proto]]\n\t" \
    "b Lmethod_check_proto_%=\n\t" \
    "Lmethod_regexp_%=:\n\t" \
    "cmp %w[kind], #20\n\t" \
    "b.ne %l[miss]\n\t" \
    "cmn %w[shape], #251\n\t" \
    "b.ne %l[miss]\n\t" \
    "ldr %w[tmp], [%x[obj], #24]\n\t" \
    "cbnz %w[tmp], %l[miss]\n\t" \
    "ldr %w[kind], [%x[vm], #%c[regexp_proto]]\n\t" \
    "Lmethod_check_proto_%=:\n\t" \
    "ldr %w[proto], [%x[obj], #8]\n\t" \
    "cbz %w[kind], %l[miss]\n\t" \
    "cmp %w[kind], %w[proto]\n\t" \
    "b.eq Lmethod_proto_%=\n\t" \
    "b %l[miss]\n\t" \
    "Lmethod_properties_%=:\n\t" \
    "add %x[obj], %x[cage], %x[tmp]\n\t" \
    "ldr %x[header], [%x[obj]]\n\t" \
    "cmp %x[shape], %x[header], lsr #32\n\t" \
    "b.ne %l[miss]\n\t" \
    "cmp %w[way], #1\n\t" \
    "b.ne %l[miss]\n\t"

#endif

/* A tagged object reference is nonzero. A zero method falls through to
 * the ordinary four-way lookup, including getters and cold shapes. */
typedef struct {
    uint64_t callee;
    uint64_t header;
} Arm64Method;

IBEX_ALWAYS_INLINE Arm64Method arm64_method(
    const VmState *vm, const uint8_t *cage, uint64_t ov, const Pic4 *pic
) {
#ifdef IBEX_ARM64_DISPATCH
    uint64_t callee, call_header, obj, way, shape, holder, slot, key, header, kind, proto, tmp;
    __asm__ volatile goto(
        "ldp %w[shape], %w[holder], [%x[pic]]\n\t"
        "ldp %w[slot], %w[key], [%x[pic], #8]\n\t"
        "asr %x[obj], %x[value], #48\n\t"
        "and %w[way], %w[key], #255\n\t"
        "cmn %x[obj], #2\n\t"
        "b.ne Lmethod_string_%=\n\t"
        "add %x[obj], %x[cage], %w[value], uxtw\n\t"
        "ldr %x[header], [%x[obj]]\n\t"
        "and %w[kind], %w[header], #255\n\t"
        "cmp %w[kind], #2\n\t"
        "b.ne Lmethod_receiver_%=\n\t"
        "cmp %x[shape], %x[header], lsr #32\n\t"
#ifdef IBEX_DIRECT_DISPATCH
        /* @ref LLP 0030.002#4 — change all four PIC fields together. */
        "b.eq Lmethod_way_%=\n\t"
        "ldp %w[shape], %w[holder], [%x[pic], #16]\n\t"
        "ldp %w[slot], %w[key], [%x[pic], #24]\n\t"
        "and %w[way], %w[key], #255\n\t"
        "cmp %x[shape], %x[header], lsr #32\n\t"
#endif
        "b.ne %l[miss]\n\t"
        "Lmethod_way_%=:\n\t"
        "cmp %w[way], #1\n\t"
        "b.eq Lmethod_own_%=\n\t"
#ifdef IBEX_DIRECT_DISPATCH
        /* For own overflow, holder contains the inline capacity at
         * installation. A different live capacity needs a fresh index. */
        "cmp %w[way], #2\n\t"
        "b.ne Lmethod_proto_%=\n\t"
        "cmp %w[holder], %w[header], lsr #16\n\t"
        "b.ne %l[miss]\n\t"
        "b Lmethod_overflow_%=\n\t"
#endif
        "Lmethod_proto_%=:\n\t"
        "ldr %w[shape], [%x[vm], #%c[epoch]]\n\t"
        "and %w[shape], %w[shape], #0xffffff\n\t"
        "cmp %w[shape], %w[key], lsr #8\n\t"
        "b.ne %l[miss]\n\t"
        "add %x[obj], %x[cage], %x[holder]\n\t"
        "cmp %w[way], #3\n\t"
        "b.eq Lmethod_read_%=\n\t"
        "cmp %w[way], #6\n\t"
        "b.ne %l[miss]\n\t"
        "Lmethod_overflow_%=:\n\t"
        "ldr %w[obj], [%x[obj], #8]\n\t"
        "cbz %w[obj], %l[miss]\n\t"
        "add %x[obj], %x[cage], %x[obj]\n\t"
        "ldr %w[tmp], [%x[obj], #8]\n\t"
        "cmp %w[slot], %w[tmp]\n\t"
        "b.hs %l[miss]\n\t"
        "b Lmethod_read_%=\n\t"
        "Lmethod_string_%=:\n\t"
        "cmn %x[obj], #4\n\t"
        "b.ne %l[miss]\n\t"
        "cmn %w[shape], #255\n\t"
        "b.ne %l[miss]\n\t"
        "b Lmethod_proto_%=\n\t"
        "Lmethod_receiver_%=:\n\t"
        "cmp %w[kind], #5\n\t"
        "b.ne Lmethod_collection_%=\n\t" A64_ARRAY_METHOD
        "Lmethod_collection_%=:\n\t" A64_COLLECTION_METHOD A64_FUNCTION_METHOD
        "Lmethod_own_%=:\n\t"
        "cmp %w[slot], %w[header], lsr #16\n\t"
        "b.hs %l[miss]\n\t"
        "Lmethod_read_%=:\n\t"
        "add %x[obj], %x[obj], %x[slot], lsl #2\n\t"
        "ldr %w[callee], [%x[obj], #16]\n\t"
        "tst %w[callee], #7\n\t"
        "b.ne %l[miss]\n\t"
        "orr %x[callee], %x[callee], #0xfffe000000000000\n\t"
        "ldr %x[call_header], [%x[cage], %w[callee], uxtw]\n\t"
        : A64_TMP(callee), A64_TMP(call_header), A64_TMP(obj), A64_TMP(way), A64_TMP(shape),
          A64_TMP(holder), A64_TMP(slot), A64_TMP(key), A64_TMP(header), A64_TMP(kind),
          A64_TMP(proto), A64_TMP(tmp)
        : [cage] "r"(cage), [vm] "r"(vm), [value] "r"(ov), [pic] "r"(pic),
          [epoch] "i"(offsetof(VmState, proto_epoch)), [fuel] "i"(offsetof(VmState, fuel_remaining_u64)),
          [array_proto] "i"(offsetof(VmState, array_proto)), [map_proto] "i"(offsetof(VmState, map_proto)),
          [function_proto] "i"(offsetof(VmState, function_proto)), [regexp_proto] "i"(offsetof(VmState, regexp_proto))
        : "cc", "memory" : miss);
    return (Arm64Method){ callee, call_header };
miss:
#else
    (void)vm; (void)cage; (void)ov; (void)pic;
#endif
    return (Arm64Method){0};
}
