/* @ref LLP 0003#2 — use the fixed arity helper only on direct calls. */
#if defined(IBEX_JIT) || defined(IBEX_ARM64_INTERP_FAST_PATHS)
extern int ibex_direct_exec(VmState *, uint8_t *, uint64_t, const uint64_t *, uint64_t *);
extern int ibex_direct_replace(VmState *, uint8_t *, uint64_t, const uint64_t *, uint64_t *);
#endif

static inline int dispatch_native_fast(VmState *vm, uint8_t *cage, uint32_t bid,
                                       uint64_t receiver, const uint64_t *args, uint32_t argc,
                                       uint64_t *out) {
#ifdef IBEX_JIT
    if (bid == BID_REGEXP_EXEC && argc == 1 && !vm->no_regexp_route)
        return ibex_direct_exec(vm, cage, receiver, args, out);
    if (bid == BID_STRING_REPLACE && argc == 2 && !vm->no_regexp_route)
        return ibex_direct_replace(vm, cage, receiver, args, out);
#elif defined(IBEX_ARM64_INTERP_FAST_PATHS)
    if (bid == BID_REGEXP_EXEC && argc == 1)
        return ibex_direct_exec(vm, cage, receiver, args, out);
    if (bid == BID_STRING_REPLACE && argc == 2)
        return ibex_direct_replace(vm, cage, receiver, args, out);
#endif
    return ibex_try_call_native_fast(vm, cage, bid, receiver, args, argc, out);
}

/* @ref LLP 0001#8 — only a local, callable closure can use the regular
 * frame entry for forwarded calls. Keep other targets on their own path. */
IBEX_ALWAYS_INLINE uint32_t forwarded_closure_id(const VmState *vm, uint64_t target) {
    if ((target & PTAG_MASK) != PTAG_OBJECT) return UINT32_MAX;
    const uint8_t *cl = vm->cage_base + (uint32_t)target;
    if (*cl != CELL_CLOSURE) return UINT32_MAX;
    uint32_t mod, id;
    memcpy(&mod, cl + OFF_CL_MOD_ID, 4);
    memcpy(&id, cl + 4, 4);
    if (mod != vm->cur_module_id || id >= vm->num_funcs
        || (vm->funcs[id].flags & FUNC_FLAG_CLASS_CTOR)) return UINT32_MAX;
    return id;
}

/* @ref LLP 0001#8 — charge a forwarded guest entry identically on the first and later calls. */
IBEX_ALWAYS_INLINE int verify_forward_target(VmState *vm, uint64_t target, CallFrame *fp,
                                              const uint8_t *ip, uint32_t budget) {
    uint32_t id = forwarded_closure_id(vm, target);
    if (id == UINT32_MAX || vm->funcs[id].code) return 1;
    /* A retry here would evaluate the callee or its property getter again. */
    vm->cur_ip = ip;
    vm->fp = fp;
    vm->fuel_budget_left = budget;
    return ibex_slow_verify_fn(vm, id) != NULL;
}

/* @ref LLP 0007.019#2.2 — the constructor needs the live prototype offset.
 * The compressed object tag is zero, so the slot already holds the offset. */
IBEX_ALWAYS_INLINE int ctor_proto_offset(
    const VmState *vm, const uint8_t *cage, uint32_t props, uint32_t *proto
) {
    const uint8_t *pr = cage + props;
    uint64_t phdr; memcpy(&phdr, pr, 8);
    uint32_t pmeta = (uint32_t)phdr, psh = (uint32_t)(phdr >> 32);
    uint32_t pslot;
    if (!psh) return 0;
    if (vm->ctor_proto_shapes[0] == psh) pslot = vm->ctor_proto_slots[0];
    else if (vm->ctor_proto_shapes[1] == psh) pslot = vm->ctor_proto_slots[1];
    else if (vm->ctor_proto_shapes[2] == psh) pslot = vm->ctor_proto_slots[2];
    else if (vm->ctor_proto_shapes[3] == psh) pslot = vm->ctor_proto_slots[3];
    else return 0;
    if (__builtin_expect(pslot >= (pmeta >> 16), 0)) return 0;
    uint32_t psv; memcpy(&psv, pr + OFF_OBJ_SLOTS + (size_t)pslot * 4u, 4);
#if defined(IBEX_JIT) || defined(IBEX_ARM64_INTERP_FAST_PATHS)
    _Static_assert(STAG_OBJECT == 0u, "compressed object offset");
    if (__builtin_expect((psv & STAG_MASK) != STAG_OBJECT, 0)) return 0;
    *proto = psv;
#else
    uint64_t value = unpack_sv(cage, psv);
    if (__builtin_expect((value & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    *proto = (uint32_t)value;
#endif
    return cage[*proto] == CELL_OBJECT;
}

#if defined(IBEX_JIT) || defined(IBEX_ARM64_INTERP_FAST_PATHS)
/* @ref LLP 0007.019#2.2 — matches modules_rt/initializer.rs and modules_rt/interpreter.rs. */
enum { INIT_FORWARD = 1, INIT_FIELDS, INIT_DIRECT };

#ifdef IBEX_JIT
enum {
    INIT_NESTED = 4, INIT_ARGUMENT_FOLD, READ_PROBE,
    INIT_RECORD_UPDATES, INIT_MIXED, INIT_SUPER_PREFIX, APPEND_WRAPPER, APPEND_CALLS,
    INIT_PARENT_CALL, RETURN_APPEND, UNARY_PREDICATE, PRIMITIVE_WRITER,
    FIELD_ARRAY_READ = 17, FORWARD_ARRAY_READ, FIELD_CHOICE, FIELD_EQ, FIELD_NE, FIELD_NOT, FIELD_PUSH,
    FIELD_LT, FIELD_GT, ARG_SELECT, LIMIT_GUARD
};

#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
int ibex_select_argument(VmState *, uint8_t *, const FuncExecMeta *, uint32_t,
    uint64_t, const CallFrame *, const uint64_t *, const uint64_t *, uint64_t *);
uint32_t ibex_try_field_read(VmState *, uint8_t *, const FuncExecMeta *, uint32_t,
    uint64_t, uint32_t, uint64_t, uint32_t, const CallFrame *, const uint64_t *, uint64_t *);
#endif

#ifdef __x86_64__
#if defined(__unix__) || defined(__APPLE__)
const uint8_t *ibex_resume_parent(VmState *, CallFrame *, const struct ParentMethods *, int *);
#endif
int ibex_parent_terminal(VmState *, CallFrame *, const uint8_t *, int32_t *, int);
const uint8_t *ibex_prepare_parent(VmState *vm, CallFrame *fp, const FuncExecMeta *ctor, int *prepared, uint32_t seen);
#endif

IBEX_ALWAYS_INLINE int can_init_constructor(const FuncExecMeta *f) {
    return f->init_kind == INIT_FORWARD || f->init_kind == INIT_DIRECT || f->init_kind == INIT_NESTED
        || f->init_kind == INIT_MIXED;
}

#endif

/* @ref LLP 0007.019#2.2 — no setter or observable writes can intervene
 * along a full sequence of current inline-add transitions. */
IBEX_ALWAYS_INLINE uint32_t ibex_init_shape(
    VmState *vm, const FuncExecMeta *target, uint32_t shape, uint32_t argc
) {
    uint32_t add = (vm->proto_epoch << 8) | PIC_ADD_INLINE;
    uint32_t mismatch = 0;
    for (uint32_t i = 0; i < argc; ++i) {
        const PicEntry *e = &target->ics[i].entries[0];
        mismatch |= (e->shape_id ^ shape) | (e->kind_epoch ^ add) | (e->slot ^ i);
        shape = e->aux_u32;
        mismatch |= shape == 0;
    }
    return mismatch ? 0 : shape;
}

/* @ref LLP 0007.019#2.2 — validate the transition chain and all argument
 * copies before publishing a single field. */
IBEX_ALWAYS_INLINE uint32_t ibex_init_direct(
    VmState *vm, const FuncExecMeta *ctor, uint8_t *inst, uint32_t shape,
    const uint64_t *args, uint32_t argc
) {
    uint32_t values[8];
    shape = ibex_init_shape(vm, ctor, shape, argc);
    if (!shape) return 0;
    for (uint32_t i = 0; i < argc; ++i) {
        uint64_t v = args[i];
#if defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
        /* @ref LLP 0007.019#2.2 — check links before numbers in two-field
         * records. Include the alignment bits in both pointer tests. */
        if (argc == 2u) {
            uint64_t tag = v & (PTAG_MASK | STAG_MASK);
            if (tag == PTAG_OBJECT) { values[i] = (uint32_t)v | STAG_OBJECT; continue; }
            if (v == ETAG_NULL) { values[i] = SV_NULL; continue; }
            if (tag == PTAG_STRING) { values[i] = (uint32_t)v | STAG_STRING; continue; }
        }
#endif
        if ((v & PTAG_MASK) == PTAG_CELL || v == ETAG_EMPTY || !pack_sv_noalloc(v, &values[i])) return 0;
    }
    memcpy(inst + OFF_OBJ_SLOTS, values, argc * sizeof values[0]);
    memcpy(inst + 4, &shape, 4);
    return 1;
}

#ifdef IBEX_JIT
/* @ref LLP 0007.019#2.2 — both callers already checked room for a
 * full object. Reserve two spare fields only after both arguments pack. */
IBEX_ALWAYS_INLINE int ibex_init_pair(
    VmState *vm, const FuncExecMeta *ctor, uint8_t *inst, uint32_t shape,
    uint32_t proto, const uint64_t *args
) {
    if (!ibex_init_direct(vm, ctor, inst, shape, args, 2u)) return 0;
    uint32_t meta = CELL_OBJECT | (4u << 16);
    uint64_t links = (uint64_t)proto << 32;
    uint64_t spares = (uint64_t)SV_EMPTY | ((uint64_t)SV_EMPTY << 32);
    memcpy(inst, &meta, 4);
    memcpy(inst + 8, &links, 8);
    memcpy(inst + 24, &spares, 8);
    vm->nursery_ptr += 32u;
    return 1;
}

#if defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
uint32_t ibex_init_nested(VmState *vm, CallFrame *fp, uint64_t cv);
uint32_t ibex_init_triple(VmState *vm, CallFrame *fp, uint64_t cv, const uint64_t *args);
#endif

int ibex_init_factory(VmState *vm, uint8_t *cage, const FuncExecMeta *f, CallFrame *frame,
                      uint64_t *args, uint64_t *result);

uint32_t ibex_initialize_general(
    VmState *vm, uint8_t *cage, const FuncExecMeta *ctor, uint8_t *inst, uint32_t shape,
    const CallFrame *frame, const uint64_t *args, uint32_t argc, size_t remaining, uint32_t budget
);

/* Keep two-field records in the caller, including the compact JIT helper.
 * With a constant arity both loops and the copy have fixed bounds. */
IBEX_ALWAYS_INLINE uint32_t ibex_try_initialize(
    VmState *vm, uint8_t *cage, const FuncExecMeta *ctor, uint8_t *inst, uint32_t shape,
    const CallFrame *frame, const uint64_t *args, uint32_t argc, size_t remaining, uint32_t budget
) {
    if (argc > 8u || budget <= 1u) return 0;
    if (ctor->init_kind == INIT_DIRECT) {
        if (argc != ctor->num_params) return 0;
        if (argc == 2u) return ibex_init_direct(vm, ctor, inst, shape, args, 2u);
    }
    return ibex_initialize_general(vm, cage, ctor, inst, shape, frame, args, argc, remaining, budget);
}
#endif
#endif
