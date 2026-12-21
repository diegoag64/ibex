#if defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
/* @ref LLP 0032.003#2.3 — the caller checked the ordinary double
 * reservation, which also covers packed words and alignment padding.
 * Reject the entire literal before advancing the cursor on any miss. */
static __attribute__((noinline)) uint32_t init_integer_literal(
    VmState *vm, uint8_t *cage, const ArrTmplEntry *t, uint32_t bytes
) {
    uint32_t words[20] = {CELL_SV_ARRAY, t->elem_count, t->elem_count, 0};
    for (uint32_t i = 0; i < t->elem_count; ++i) {
        uint64_t bits = f64_to_u64(t->doubles[i]);
        if (bits >= FIRST_TAG_BITS || !pack_sv_noalloc(bits, &words[4 + i])) return 0;
    }
    uint32_t off = vm->nursery_ptr;
    memcpy(cage + off, words, bytes);
    vm->nursery_ptr += bytes;
    vm->literals.backing = off;
    return off;
}
#endif

/* @ref LLP 0007.019#2.2 — both initializer lookups require an actual object.
 * Read a live inline object directly from the epoch-checked prototype slot.
 * A full method cache can use the same test on the shared two-way table. */
IBEX_ALWAYS_INLINE uint32_t init_proto_object(
    const VmState *vm, const uint8_t *cage, const Pic4 *pic, uint32_t shape, uint32_t *slot
) {
    const PicEntry *e = pic->entries;
    if (e->shape_id != shape) {
        if (e[1].shape_id == shape) e += 1;
        else if (e[2].shape_id == shape) e += 2;
        else if (e[3].shape_id == shape) e += 3;
        else return 0;
    }
    if (e->kind_epoch != ((vm->proto_epoch << 8) | PIC_PROTO_INLINE)) return 0;
    uint32_t sv;
    *slot = e->aux_u32 + OFF_OBJ_SLOTS + e->slot * 4u;
    memcpy(&sv, cage + *slot, 4);
    return (sv & STAG_MASK) == STAG_OBJECT ? sv : 0;
}

IBEX_ALWAYS_INLINE uint32_t init_mega_method(
    const VmState *vm, const uint8_t *cage, const FuncExecMeta *ctor, uint32_t shape, uint32_t *slot
) {
    if (!ctor->ics[0].entries[3].shape_id) return 0;
    uint32_t key = (vm->cur_module_id << 16) | (uint16_t)ctor->init_data;
    const MegaGetEntry *me = mega_get_entry(vm, shape, key);
    if (!me || me->kind_epoch != ((vm->proto_epoch << 8) | PIC_PROTO_INLINE)) return 0;
    uint32_t sv;
    *slot = me->aux_u32 + OFF_OBJ_SLOTS + me->slot * 4u;
    memcpy(&sv, cage + *slot, 4);
    return (sv & STAG_MASK) == STAG_OBJECT ? sv : 0;
}

IBEX_ALWAYS_INLINE int init_applies(
    const VmState *vm, const uint8_t *cage, const FuncExecMeta *ctor,
    const uint8_t *cl, uint64_t hdr, ForwardEntry *entry
) {
    uint32_t proto, props, off = 0;
    memcpy(&proto, cl + 8, 4);
    memcpy(&props, cl + 16, 4);
    if (!props && proto == vm->function_proto) {
        off = init_proto_object(vm, cage, ctor->ics + 1, SYNTH_SHAPE_FUNCTION, &entry->apply_slot);
    }
    entry->apply = off;
    if (!off) {
        uint64_t apply;
        if (!ibex_try_get_non_obj_cell(vm, cage, cl, hdr, (uint16_t)(ctor->init_data >> 16),
                ctor->ics + 1, &apply) || (apply & PTAG_MASK) != PTAG_OBJECT) return 0;
        off = (uint32_t)apply;
    }
    uint64_t native;
    memcpy(&native, cage + off, 8);
    return (uint8_t)native == CELL_NATIVE_FN && (native >> 32) == BID_FUNCTION_APPLY;
}

IBEX_ALWAYS_INLINE uint32_t init_method(
    VmState *vm, const uint8_t *cage, const FuncExecMeta *ctor, uint32_t shape,
    uint64_t *header, ForwardEntry *entry
) {
    uint32_t method = init_proto_object(vm, cage, ctor->ics, shape, &entry->method_slot);
    if (!method) method = init_mega_method(vm, cage, ctor, shape, &entry->method_slot);
    if (!method) return 0;
    const uint8_t *cl = cage + method;
    uint64_t hdr; memcpy(&hdr, cl, 8);
    uint32_t id = (uint32_t)(hdr >> 32);
    if ((uint8_t)hdr != CELL_CLOSURE || id >= vm->num_funcs) return 0;
    uint32_t module; memcpy(&module, cl + 20, 4);
    if (module != vm->cur_module_id) return 0;
    *header = hdr;
    return method;
}

/* @ref LLP 0007.019#2.2 — a signed 29-bit integer needs at most 28 of
 * the 52 binary64 fraction bits. The low 24 can rule out an SMI. */
IBEX_ALWAYS_INLINE int init_excludes_smi(uint64_t bits) {
    return (bits & 0xffffffu) != 0;
}

IBEX_ALWAYS_INLINE int init_finite_box(uint64_t bits) {
    /* Shift off the sign and exclude every NaN and tagged value. */
    return init_excludes_smi(bits) & ((bits << 1) < UINT64_C(0xffe0000000000000));
}

/* @ref LLP 0007.019#2.2 — preserve three independently mutable boxes in order. */
IBEX_ALWAYS_INLINE void init_three_boxes(
    VmState *vm, uint8_t *cage, uint8_t *inst, uint64_t a, uint64_t b, uint64_t c
) {
    uint32_t next = vm->nursery_ptr;
    uint32_t values[3];
    _Static_assert(SIZE_BOXED_DOUBLE_CELL == 16 && OFF_BD_VALUE == 8, "number box layout");
    const uint64_t boxes[] = {CELL_BOXED_DOUBLE, a, CELL_BOXED_DOUBLE, b, CELL_BOXED_DOUBLE, c};
    memcpy(cage + next, boxes, sizeof boxes);
    values[0] = next | STAG_BOXED_DOUBLE;
    values[1] = (next + SIZE_BOXED_DOUBLE_CELL) | STAG_BOXED_DOUBLE;
    values[2] = (next + 2 * SIZE_BOXED_DOUBLE_CELL) | STAG_BOXED_DOUBLE;
    vm->nursery_ptr = next + sizeof boxes;
    memcpy(inst + OFF_OBJ_SLOTS, values, 3 * sizeof values[0]);
}

/* @ref LLP 0007.019#2.2 — reserve the worst case once, then publish only
 * boxes actually used. No state changes until all inputs have passed. */
IBEX_ALWAYS_INLINE int init_numbers(
    VmState *vm, uint8_t *cage, const uint64_t *args, uint32_t argc, uint8_t *inst, uint32_t shape
) {
    uint32_t values[8];
    uint32_t next = vm->nursery_ptr;
    if (vm->gc_stress || vm->nursery_end - next < argc * SIZE_BOXED_DOUBLE_CELL) return 0;
    if (argc == 3) {
        uint64_t a = args[0], b = args[1], c = args[2];
        if (!(a | b | c)) {
            const uint32_t zero[] = {STAG_SMI, STAG_SMI, STAG_SMI};
            memcpy(inst + OFF_OBJ_SLOTS, zero, sizeof zero);
            memcpy(inst + 4, &shape, 4);
            return 1;
        }
        if (init_finite_box(a) & init_finite_box(b) & init_finite_box(c)) {
            init_three_boxes(vm, cage, inst, a, b, c);
            memcpy(inst + 4, &shape, 4);
            return 1;
        }
    }
    for (uint32_t i = 0; i < argc; ++i) {
        uint64_t v = args[i];
        if (v >= FIRST_TAG_BITS) return 0;
        /* Both signs of zero and every NaN are falsy. Preserve infinities. */
        uint64_t mag = v & UINT64_C(0x7fffffffffffffff);
        if (!mag || mag > UINT64_C(0x7ff0000000000000)) {
            values[i] = STAG_SMI;
        } else if (!pack_sv_noalloc(v, &values[i])) {
            uint64_t header = CELL_BOXED_DOUBLE;
            memcpy(cage + next, &header, 8);
            memcpy(cage + next + OFF_BD_VALUE, &v, 8);
            values[i] = next | STAG_BOXED_DOUBLE;
            next += SIZE_BOXED_DOUBLE_CELL;
        }
    }
    vm->nursery_ptr = next;
    memcpy(inst + OFF_OBJ_SLOTS, values, argc * sizeof values[0]);
    memcpy(inst + 4, &shape, 4);
    return 1;
}

/* @ref LLP 0007.019#2.2 — remember a complete sequence of data
 * transitions only after both live lookups and all target checks succeed.
 * Only standard methods without own properties can reuse an apply slot. */
static __attribute__((noinline)) const FuncExecMeta *init_forward_uncached(
    VmState *vm, uint8_t *cage, const FuncExecMeta *ctor, uint32_t shape,
    uint32_t argc, size_t remaining, uint32_t *final_shape
) {
    ForwardEntry entry = { .shape = shape, .keys = ctor->init_data };
    uint64_t hdr;
    uint32_t method = init_method(vm, cage, ctor, shape, &hdr, &entry);
    if (!method || !init_applies(vm, cage, ctor, cage + method, hdr, &entry)) return NULL;
    uint32_t id = (uint32_t)(hdr >> 32);
    const FuncExecMeta *target = &vm->funcs[id];
    if ((target->init_kind != INIT_FIELDS && target->init_kind != INIT_DIRECT && target->init_kind != INIT_NESTED) ||
        argc != target->num_params || target->aot_fn || !target->code || remaining < target->num_regs ||
        vm->jit_fns[id] || vm->jit_hotness[id] != 0xffffu) return NULL;
    if (target->init_kind != INIT_NESTED) {
        entry.final_shape = argc == 3 ? ibex_init_shape(vm, target, shape, 3)
                                      : ibex_init_shape(vm, target, shape, argc);
        if (!entry.final_shape) return NULL;
    }
    *final_shape = entry.final_shape;
    ForwardCache *cache = &vm->forward_cache;
    if (cache->enabled && entry.apply) {
        if (!cache->valid || cache->epoch != vm->proto_epoch || cache->module != vm->cur_module_id) {
            memset(cache->entries, 0, sizeof cache->entries);
            cache->valid = 1;
            cache->epoch = vm->proto_epoch;
            cache->module = vm->cur_module_id;
        }
        entry.method = method;
        entry.target = id;
        /* Preserve the first warmed shape in each pair until invalidation. */
        ForwardEntry *e = &cache->entries[(shape & 3u) * 2u];
        if (e->shape && e->shape != shape) ++e;
        *e = entry;
    }
    return target;
}

/* Recheck both property values even on an epoch hit. Plain writes to
 * prototype data slots need not change their layout. The method can also
 * acquire its own apply or change prototype while staying in the slot. */
IBEX_ALWAYS_INLINE const FuncExecMeta *init_forward_plan(
    VmState *vm, uint8_t *cage, const FuncExecMeta *ctor, uint32_t shape,
    const CallFrame *frame, uint32_t argc, size_t remaining, uint32_t budget, uint32_t *final_shape
) {
    if (budget <= 2u || !vm->jit_hotness || vm->args_cache_epoch != vm->proto_epoch ||
        !vm->args_shapes[argc] || frame + 1 >= vm->frames_end) return NULL;
    const ForwardCache *cache = &vm->forward_cache;
    const ForwardEntry *e = &cache->entries[(shape & 3u) * 2u];
    if (e->shape != shape) ++e;
    if (cache->valid && cache->epoch == vm->proto_epoch &&
        cache->module == vm->cur_module_id && e->shape == shape && e->keys == ctor->init_data) {
        uint32_t method, apply, proto, props;
        memcpy(&method, cage + e->method_slot, 4);
        memcpy(&apply, cage + e->apply_slot, 4);
        memcpy(&proto, cage + e->method + 8, 4);
        memcpy(&props, cage + e->method + 16, 4);
        if (method == e->method && apply == e->apply && proto == vm->function_proto && !props) {
            /* The same closure still has the same verified body. Recheck
             * execution state and invocation limits on every entry. */
            uint32_t id = e->target;
            if (id >= vm->num_funcs) return NULL;
            const FuncExecMeta *target = &vm->funcs[id];
            if (argc != target->num_params || target->aot_fn || !target->code || remaining < target->num_regs ||
                vm->jit_fns[id] || vm->jit_hotness[id] != 0xffffu) return NULL;
            *final_shape = e->final_shape;
            return target;
        }
    }
    return init_forward_uncached(vm, cage, ctor, shape, argc, remaining, final_shape);
}

IBEX_ALWAYS_INLINE uint32_t init_forward_fields(
    VmState *vm, uint8_t *cage, const FuncExecMeta *target, uint8_t *inst, uint32_t shape,
    const uint64_t *args, uint32_t argc
) {
    uint32_t values[8];
    /* The only consumer of the fresh arguments object is the checked apply.
     * Its dense slots would contain the incoming values in exactly this order.
     * Allocate only the surviving field boxes. A miss can still discard them. */
    if (target->init_data == (1u << argc) - 1u) {
        /* @ref LLP 0007.019#2.2 — unroll packing and publication for three
         * numeric fields. A miss can still use per-field reservations. */
        int packed = argc == 3 ? init_numbers(vm, cage, args, 3, inst, shape)
                               : init_numbers(vm, cage, args, argc, inst, shape);
        if (packed) return 2;
    }
    uint32_t saved = vm->nursery_ptr;
    for (uint32_t i = 0; i < argc; ++i) {
        uint64_t v = args[i];
        if ((v & PTAG_MASK) == PTAG_CELL || v == ETAG_EMPTY) goto retry;
        if (target->init_data & (1u << i)) {
            if (v >= FIRST_TAG_BITS) goto retry;
            double n = u64_to_f64(v);
            if (n == 0.0 || n != n) v = 0;
        }
        if (!try_pack_sv_fast(vm, cage, v, &values[i])) goto retry;
    }
    memcpy(inst + 16, values, argc * 4u);
    memcpy(inst + 4, &shape, 4);
    return 2;
retry:
    vm->nursery_ptr = saved;
    return 0;
}

#if defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
/* @ref LLP 0007.019#2.2 — reserve the ordinary receiver and all
 * three possible boxes. A miss can discard the entire reservation. */
IBEX_ALWAYS_INLINE uint32_t init_triple(VmState *vm, CallFrame *fp, uint64_t cv, const uint64_t *args) {
    uint8_t *cage = vm->cage_base;
    uint32_t off = vm->nursery_ptr;
    if (!off || off > vm->nursery_end || vm->nursery_end - off < 64u + 3u * SIZE_BOXED_DOUBLE_CELL ||
        vm->fuel_budget_left <= 2u || vm->aot_depth >= IBEX_AOT_MAX_DEPTH || !vm->jit_fns ||
        fp + 1 >= vm->frames_end) return 0;
    uint32_t id, shape, proto;
    const FuncExecMeta *ctor = ctor_target(vm, cage, cv, &id, &shape, &proto);
    if (!ctor || ctor->init_kind != INIT_FORWARD || ctor->aot_fn || !ctor->code || vm->jit_fns[id]) return 0;
    size_t need = ctor->num_regs < 3u ? 3u : ctor->num_regs;
    size_t avail = (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs));
    if (avail < need) return 0;
    uint32_t final_shape;
    const FuncExecMeta *target = init_forward_plan(vm, cage, ctor, shape, fp + 1, 3u,
                                                   avail - need, vm->fuel_budget_left, &final_shape);
    if (!target || target->init_kind == INIT_NESTED) return 0;
    uint8_t *inst = ctor_allocate(vm, cage, final_shape, proto);
    /* @ref LLP 0007.019#2.2 — all three values need boxes and are
     * truthy regardless of which fields default falsy inputs to zero. */
    if (init_finite_box(args[0]) & init_finite_box(args[1]) & init_finite_box(args[2])) {
        init_three_boxes(vm, cage, inst, args[0], args[1], args[2]);
        return off;
    }
    if (init_forward_fields(vm, cage, target, inst, final_shape, args, 3u)) return off;
    vm->nursery_ptr = off;
    return 0;
}
#endif

IBEX_ALWAYS_INLINE uint32_t init_global_ctor(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint32_t count
) {
    /* Keep an inline object link compressed. Other entries still need the
     * full own-property lookup, including overflow storage. */
    uint32_t owner = vm->global_obj;
    for (uint32_t i = 0; i < count; ++i) {
        const PicEntry *e = ics[i].entries;
        uint64_t hdr;
        memcpy(&hdr, cage + owner, 8);
        if ((uint8_t)hdr != CELL_OBJECT) return 0;
        if ((uint32_t)(hdr >> 32) == e->shape_id && (e->kind_epoch & 0xffu) == PIC_OWN_INLINE &&
            e->slot < ((uint32_t)hdr >> 16)) {
            memcpy(&owner, cage + owner + OFF_OBJ_SLOTS + e->slot * 4u, 4);
            if ((owner & STAG_MASK) != STAG_OBJECT || !owner) return 0;
        } else {
            uint64_t value;
            if (!inline_pic_get_own_props(cage, owner, ics + i, &value) ||
                (value & PTAG_MASK) != PTAG_OBJECT) return 0;
            owner = (uint32_t)value;
        }
    }
    return owner;
}

#if defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
/* @ref LLP 0007.019#2.2 — preflight both forwarded initializers before
 * publishing either receiver. Each nibble in 0x111 represents LoadZero. */
uint32_t ibex_init_nested(VmState *vm, CallFrame *fp, uint64_t cv) {
    uint8_t *cage = vm->cage_base;
    uint32_t off = vm->nursery_ptr, id, shape, proto, final;
    if (!off || off > vm->nursery_end || vm->nursery_end - off < 128u || vm->fuel_budget_left <= 4u ||
        vm->aot_depth >= IBEX_AOT_MAX_DEPTH || !vm->jit_fns || vm->frames_end - fp <= 4) return 0;
    const FuncExecMeta *ctor = ctor_target(vm, cage, cv, &id, &shape, &proto);
    size_t left = (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs));
    if (!ctor || ctor->init_kind != INIT_FORWARD || ctor->aot_fn || !ctor->code || vm->jit_fns[id] ||
        left < ctor->num_regs) return 0;
    left -= ctor->num_regs;
    const FuncExecMeta *parent = init_forward_plan(vm, cage, ctor, shape, fp + 1, 0, left, 5u, &final);
    if (!parent || parent->init_kind != INIT_NESTED || parent->init_data != 0x111u) return 0;
    const PicEntry *add = parent->ics[parent->num_ics - 1].entries;
    if (add->shape_id != shape || add->slot != 0u ||
        add->kind_epoch != ((vm->proto_epoch << 8) | PIC_ADD_INLINE)) return 0;
    uint32_t owner = init_global_ctor(vm, cage, parent->ics, parent->num_ics - 1u);
    if (!owner) return 0;
    uint32_t child_shape, child_proto;
    const FuncExecMeta *child = ctor_target(vm, cage, PTAG_OBJECT | owner, &id, &child_shape, &child_proto);
    if (!child || !child->code || child->aot_fn || vm->jit_fns[id] || child->init_kind != INIT_FORWARD) return 0;
    size_t regs = child->num_regs < 3u ? 3u : child->num_regs;
    left -= parent->num_regs;
    if (left < regs) return 0;
    const FuncExecMeta *target = init_forward_plan(vm, cage, child, child_shape, fp + 3, 3u, left - regs, 3u, &final);
    if (!target || target->init_kind == INIT_NESTED) return 0;
    uint8_t *inst = ctor_allocate(vm, cage, add->aux_u32, proto);
    uint8_t *nested = ctor_allocate(vm, cage, final, child_proto);
    const uint32_t zero[] = {STAG_SMI, STAG_SMI, STAG_SMI};
    memcpy(nested + OFF_OBJ_SLOTS, zero, sizeof zero);
    uint32_t offset = off + 64u;
    memcpy(inst + OFF_OBJ_SLOTS, &offset, 4);
    return off;
}
#endif

/* @ref LLP 0007.019#2.2 — no effects until a complete nested initialization.
 * An empty literal list can call only the native Array constructor. */
static __attribute__((noinline)) uint32_t init_nested(
    VmState *vm, uint8_t *cage, const FuncExecMeta *parent, uint8_t *inst, uint32_t shape,
    const CallFrame *frame, size_t remaining, uint32_t budget
) {
    if (budget <= 2u || frame + 1 >= vm->frames_end) return 0;
    const PicEntry *add = parent->ics[parent->num_ics - 1].entries;
    if (add->shape_id != shape || add->slot != 0u ||
        add->kind_epoch != ((vm->proto_epoch << 8) | PIC_ADD_INLINE)) return 0;

    uint32_t owner = init_global_ctor(vm, cage, parent->ics, parent->num_ics - 1u);
    if (!owner) return 0;
    if (!parent->init_data) {
        /* Native construction has no guest entry. A replaced global, even
         * a second guest initializer, must take the original call. */
        uint64_t header, array;
        memcpy(&header, cage + owner, 8);
        if ((uint8_t)header != CELL_NATIVE_FN || (header >> 32) != BID_ARRAY_CTOR ||
            !inline_try_array_ctor_fast(vm, cage, NULL, 0, &array)) return 0;
        uint32_t slot = (uint32_t)array;
        memcpy(inst + OFF_OBJ_SLOTS, &slot, 4);
        memcpy(inst + 4, &add->aux_u32, 4);
        return 1;
    }
    uint64_t callee = PTAG_OBJECT | owner;
    uint32_t id, child_shape, proto;
    const FuncExecMeta *child = ctor_target(vm, cage, callee, &id, &child_shape, &proto);
    if (!child || !child->code || child->aot_fn || vm->jit_fns[id] ||
        (child->init_kind != INIT_FORWARD && child->init_kind != INIT_DIRECT)) return 0;

    /* @ref LLP 0007.019#2.2 — modules_rt/initializer.rs encodes each
     * LoadZero as a nibble of one. Both direct stores and numeric defaults
     * preserve +0. Validate all three transitions before allocation. */
    if (parent->init_data == 0x111u && child->init_kind == INIT_FORWARD) {
        size_t regs = child->num_regs < 3u ? 3u : child->num_regs;
        if (remaining < regs) return 0;
        uint32_t final_shape;
        const FuncExecMeta *target = init_forward_plan(vm, cage, child, child_shape,
                                                       frame + 1, 3u, remaining - regs, budget - 1u, &final_shape);
        if (!target || target->init_kind == INIT_NESTED) return 0;
        uint32_t saved = vm->nursery_ptr;
        uint8_t *nested = ctor_allocate(vm, cage, final_shape, proto);
        const uint32_t zero[] = {STAG_SMI, STAG_SMI, STAG_SMI};
        memcpy(nested + OFF_OBJ_SLOTS, zero, sizeof zero);
        memcpy(inst + OFF_OBJ_SLOTS, &saved, 4);
        memcpy(inst + 4, &add->aux_u32, 4);
        return 3;
    }
    static const uint64_t literals[] = {
        0, 0, UINT64_C(0x3ff0000000000000), ETAG_NULL, ETAG_UNDEFINED, ETAG_TRUE, ETAG_FALSE
    };
    uint64_t args[8];
    uint32_t argc = 0;
    for (uint32_t bits = parent->init_data; bits; bits >>= 4) {
        args[argc++] = literals[bits & 15u];
    }
    size_t regs = child->num_regs < argc ? argc : child->num_regs;
    if (remaining < regs) return 0;
    uint32_t saved = vm->nursery_ptr;
    uint8_t *nested = ctor_allocate(vm, cage, child_shape, proto);
    uint32_t ticks = ibex_try_initialize(vm, cage, child, nested, child_shape, frame + 1,
                                         args, argc, remaining - regs, budget - 1);
    if (!ticks) {
        vm->nursery_ptr = saved;
        return 0;
    }
    memcpy(inst + OFF_OBJ_SLOTS, &saved, 4);
    memcpy(inst + 4, &add->aux_u32, 4);
    return 1 + ticks;
}

/* @ref LLP 0007.019#2.2 — like inline_pic_get_own_props, but take
 * only the first entry and leave object references in packed form.
 * Shapes fix the logical slot. The live capacity fixes its location. */
IBEX_ALWAYS_INLINE uint32_t init_object_slot(const uint8_t *cage, uint32_t owner, const Pic4 *ic) {
    const PicEntry *e = ic->entries;
    uint64_t hdr;
    const uint8_t *obj = cage + owner;
    memcpy(&hdr, obj, 8);
    if ((uint8_t)hdr != CELL_OBJECT || (uint32_t)(hdr >> 32) != e->shape_id) return 0;
    uint32_t cap = (uint16_t)(hdr >> 16), slot = e->slot;
    uint8_t kind = (uint8_t)e->kind_epoch;
    if (kind == PIC_OWN_OVERFLOW) slot += e->aux_u32;
    else if (kind != PIC_OWN_INLINE) return 0;
    if (slot < cap) {
        memcpy(&owner, obj + OFF_OBJ_SLOTS + (size_t)slot * 4u, 4);
    } else {
        uint32_t offset, len;
        memcpy(&offset, obj + OFF_OBJ_OVERFLOW, 4);
        if (!offset) return 0;
        memcpy(&len, cage + offset + OFF_SVA_LEN, 4);
        if (slot - cap >= len) return 0;
        memcpy(&owner, cage + offset + OFF_SVA_SLOTS + (size_t)(slot - cap) * 4u, 4);
    }
    return (owner & STAG_MASK) == STAG_OBJECT ? owner : 0;
}

IBEX_ALWAYS_INLINE int mixed_argument(
    uint32_t tag, const uint64_t *args, uint32_t argc, uint32_t *value
) {
    uint32_t arg = (tag - 1u) & 3u;
    uint64_t v = arg < argc ? args[arg] : ETAG_UNDEFINED;
    if (tag > 4u) {
        if (v == ETAG_UNDEFINED || !(v << 1)) v = 0;
        if (v >= FIRST_TAG_BITS) return 0;
    }
    return (v & PTAG_MASK) != PTAG_CELL && v != ETAG_EMPTY && pack_sv_noalloc(v, value);
}

IBEX_ALWAYS_INLINE uint32_t mixed_property(
    const uint8_t *cage, uint32_t obj, const Pic4 *ic
) {
    if (cage[obj] == CELL_CLOSURE) memcpy(&obj, cage + obj + 16, 4);
    return obj ? init_object_slot(cage, obj, ic) : 0;
}

/* @ref LLP 0007.019#2.2 — a successful chain of inline additions
 * fixes the layout until a prototype change. Cache literals, never the
 * mutable inputs. A descriptor pairs a source tag and destination slot. */
static __attribute__((noinline)) uint32_t mixed_first(
    VmState *vm, uint8_t *cage, const FuncExecMeta *ctor, uint32_t *shape,
    const uint64_t *args, uint32_t argc, uint32_t *values
) {
    const Pic4 *ic = ctor->ics;
    uint32_t owner = 0, count = 0, arg = 0;
    MixedRecipe plan = { .enabled = vm->mixed_recipe.enabled, .inline_child = vm->mixed_recipe.inline_child,
        .value_list = vm->mixed_recipe.value_list, .module = vm->cur_module_id,
        .epoch = vm->proto_epoch, .function = (uint32_t)(ctor - vm->funcs), .shape = *shape };
    for (uint32_t i = 0; i < 8; ++i) plan.values[i] = SV_EMPTY;
    for (uint32_t bits = ctor->init_data; bits; bits >>= 4) {
        uint32_t tag = bits & 15u;
        if (tag <= 8u) {
            if (!mixed_argument(tag, args, argc, &values[count])) return 0;
            if (arg == 4) plan.enabled = 0;
            else plan.args[arg++] = (uint8_t)((tag << 4) | count);
        } else if (tag <= 13u) {
            static const uint32_t literal[] = {STAG_SMI, SV_NULL, SV_TRUE, SV_FALSE, SV_UNDEFINED};
            plan.values[count] = values[count] = literal[tag - 9u];
        } else {
            uint32_t obj = init_object_slot(cage, vm->global_obj, ic++);
            if (!obj) return 0;
            if (tag == 15u) {
                owner = obj;
                values[count] = vm->nursery_ptr;
                plan.nested = (uint8_t)count;
                plan.nested_ic = (uint8_t)(ic - ctor->ics - 1);
            } else {
                if (plan.field_ic) plan.enabled = 0;
                plan.field = (uint8_t)count;
                plan.field_ic = (uint8_t)(ic - ctor->ics);
                if (!(values[count] = mixed_property(cage, obj, ic++))) return 0;
            }
        }
        const PicEntry *add = ic++->entries;
        if (add->shape_id != *shape || add->slot != count ||
            add->kind_epoch != ((vm->proto_epoch << 8) | PIC_ADD_INLINE)) return 0;
        *shape = add->aux_u32;
        ++count;
    }
    while (count < 8) values[count++] = SV_EMPTY;
    plan.final_shape = *shape;
    if (plan.enabled) vm->mixed_recipe = plan;
    return owner;
}

/* @ref LLP 0007.019#2.2 — gather all fields without side effects. The
 * verified child may only allocate its own empty array, so it cannot
 * observe the parent or invalidate the other data-property reads. */
static __attribute__((noinline)) uint32_t init_mixed(
    VmState *vm, uint8_t *cage, const FuncExecMeta *ctor, uint8_t *inst, uint32_t shape,
    const CallFrame *frame, const uint64_t *args, uint32_t argc, size_t remaining, uint32_t budget
) {
    if (budget <= 3u || frame + 1 >= vm->frames_end) return 0;
    const Pic4 *ic = ctor->ics;
    uint32_t values[8], owner;
    /* Only the fresh child can allocate, at the staged nursery offset.
     * The zero shape invalidates a plan and never passes ctor_target. */
    const MixedRecipe *plan = &vm->mixed_recipe;
    if (plan->shape == shape && plan->epoch == vm->proto_epoch && plan->module == vm->cur_module_id &&
        plan->function == (uint32_t)(ctor - vm->funcs)) {
        memcpy(values, plan->values, sizeof plan->values);
        values[plan->nested] = vm->nursery_ptr;
        shape = plan->final_shape;
        owner = init_object_slot(cage, vm->global_obj, ic + plan->nested_ic);
        if (!owner) return 0;
        if (plan->field_ic) {
            const Pic4 *field = ic + plan->field_ic;
            uint32_t obj = init_object_slot(cage, vm->global_obj, field - 1);
            if (!obj || !(values[plan->field] = mixed_property(cage, obj, field))) return 0;
        }
        for (uint32_t i = 0; i < 4 && plan->args[i]; ++i) {
            uint32_t arg = plan->args[i];
            if (!mixed_argument(arg >> 4, args, argc, &values[arg & 15u])) return 0;
        }
    } else {
        owner = mixed_first(vm, cage, ctor, &shape, args, argc, values);
        if (!owner) return 0;
    }

    uint32_t id, child_shape, proto;
    const FuncExecMeta *child = ctor_target(vm, cage, PTAG_OBJECT | owner, &id, &child_shape, &proto);
    if (!child || !child->code || child->aot_fn || vm->jit_fns[id] || remaining < child->num_regs ||
        child->init_kind != INIT_NESTED || child->init_data) return 0;
    uint32_t saved = vm->nursery_ptr;
    if (plan->inline_child) {
        /* @ref LLP 0007.019#2.2 — this child can only initialize slot zero
         * with a fresh array. Check its live target before allocating the child. */
        if (frame + 2 >= vm->frames_end) return 0;
        const PicEntry *add = child->ics[child->num_ics - 1].entries;
        if (add->shape_id != child_shape || add->slot != 0u ||
            add->kind_epoch != ((vm->proto_epoch << 8) | PIC_ADD_INLINE)) return 0;
        uint32_t callee = child->num_ics == 2 ? init_object_slot(cage, vm->global_obj, child->ics) :
            init_global_ctor(vm, cage, child->ics, child->num_ics - 1u);
        if (!callee) return 0;
        uint64_t header, array;
        memcpy(&header, cage + callee, 8);
        if ((uint8_t)header != CELL_NATIVE_FN || (header >> 32) != BID_ARRAY_CTOR) return 0;
        const AppendPath *p = &vm->append_path;
        if (plan->value_list && p->callee && p->owner_shape == add->aux_u32 && !p->array) {
            if (!init_list_child(vm, cage, saved, add->aux_u32, proto)) return 0;
        } else {
            uint8_t *nested = ctor_allocate(vm, cage, add->aux_u32, proto);
            if (!inline_try_array_ctor_fast(vm, cage, NULL, 0, &array)) {
                vm->nursery_ptr = saved;
                return 0;
            }
            uint32_t slot = (uint32_t)array;
            memcpy(nested + OFF_OBJ_SLOTS, &slot, 4);
        }
    } else {
        uint8_t *nested = ctor_allocate(vm, cage, child_shape, proto);
        if (!init_nested(vm, cage, child, nested, child_shape, frame + 1, remaining - child->num_regs, budget - 1)) {
            vm->nursery_ptr = saved;
            return 0;
        }
    }
    /* Both construction paths reserve twelve slots. Unused slots stay empty. */
    memcpy(inst + OFF_OBJ_SLOTS, values, sizeof values);
    memcpy(inst + 4, &shape, 4);
    return 2;
}

/* @ref LLP 0007.019#2.2 — return the exact charge, or zero to enter
 * the ordinary constructor with an untouched receiver and budget. */
__attribute__((noinline)) uint32_t ibex_initialize_general(
    VmState *vm, uint8_t *cage, const FuncExecMeta *ctor, uint8_t *inst, uint32_t shape,
    const CallFrame *frame, const uint64_t *args, uint32_t argc, size_t remaining, uint32_t budget
) {
    if (ctor->init_kind == INIT_MIXED) {
        return init_mixed(vm, cage, ctor, inst, shape, frame, args, argc, remaining, budget);
    }
    if (ctor->init_kind == INIT_NESTED) {
        return argc ? 0 : init_nested(vm, cage, ctor, inst, shape, frame, remaining, budget);
    }
    if (ctor->init_kind == INIT_DIRECT) {
        return ibex_init_direct(vm, ctor, inst, shape, args, argc);
    }
    uint32_t final_shape;
    const FuncExecMeta *target = init_forward_plan(vm, cage, ctor, shape, frame,
                                                   argc, remaining, budget, &final_shape);
    if (!target) return 0;
    if (target->init_kind == INIT_NESTED) {
        uint32_t ticks = init_nested(vm, cage, target, inst, shape, frame + 1,
                                     remaining - target->num_regs, budget - 1);
        return ticks ? ticks + 1 : 0;
    }
    return init_forward_fields(vm, cage, target, inst, final_shape, args, argc);
}

/* @ref LLP 0007.019#2.2 — for an arbitrary initializer keep both guest
 * frames. Only the verified wrapper's two argument temporaries are dead.
 * Read the method and apply again here, after any constructor-entry pause. */
static __attribute__((noinline)) uint32_t init_forward_target(
    VmState *vm, uint8_t *cage, const FuncExecMeta *ctor, const CallFrame *fp
) {
    uint32_t argc = fp->argc;
    if (argc > 8u || vm->gc_stress || !vm->jit_fns || ctor->aot_fn ||
        vm->args_cache_epoch != vm->proto_epoch || !vm->args_shapes[argc] ||
        (fp->this_val & PTAG_MASK) != PTAG_OBJECT) return 0;
    for (uint32_t i = 0; i < argc; ++i) {
        uint64_t v = fp->regs[i];
        if ((v & PTAG_MASK) == PTAG_CELL || v == ETAG_EMPTY) return 0;
    }
    uint8_t *inst = cage + (uint32_t)fp->this_val;
    uint64_t obj; memcpy(&obj, inst, 8);
    if ((uint32_t)obj != (CELL_OBJECT | (12u << 16))) return 0;
    uint64_t hdr;
    ForwardEntry entry;
    uint32_t method = init_method(vm, cage, ctor, (uint32_t)(obj >> 32), &hdr, &entry);
    if (!method || !vm->funcs[hdr >> 32].code) return 0;
    return init_applies(vm, cage, ctor, cage + method, hdr, &entry) ? method : 0;
}

/* @ref LLP 0007.019#2.2 — read the incoming arguments before the first
 * register write. Only the verified loop would observe either temporary.
 * Each node costs one constructor entry and one taken backedge. */
static __attribute__((noinline)) int init_argument_fold(
    VmState *vm, uint8_t *cage, const CallFrame *fp, uint32_t budget,
    uint64_t *result
) {
    const FuncExecMeta *fold = &vm->funcs[fp->fn_id];
    uint32_t count = fp->argc;
    if (vm->gc_stress || !vm->jit_fns || fold->aot_fn || count > 16u || budget <= count * 2u ||
        vm->args_cache_epoch != vm->proto_epoch || !vm->args_shapes[count]) return 0;
    if (!count) {
        *result = ETAG_NULL;
        return 1;
    }
    uint64_t ctor;
    if (!inline_pic_get_own_props(cage, vm->global_obj, fold->ics, &ctor)) return 0;
    uint32_t id, shape, proto;
    const FuncExecMeta *fm = ctor_target(vm, cage, ctor, &id, &shape, &proto);
    if (!fm || !fm->code || fm->aot_fn || vm->jit_fns[id] || fm->init_kind != INIT_DIRECT ||
        fm->num_params != 2u || fp + 1 >= vm->frames_end ||
        (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) < fm->num_regs ||
        vm->nursery_end - vm->nursery_ptr < count * 64u) return 0;
    shape = ibex_init_shape(vm, fm, shape, 2u);
    if (!shape) return 0;

    uint32_t saved = vm->nursery_ptr, tail = SV_NULL;
    while (count) {
        uint32_t head;
        uint64_t v = fp->regs[--count];
        if ((v & PTAG_MASK) == PTAG_CELL || v == ETAG_EMPTY || !pack_sv_noalloc(v, &head)) {
            vm->nursery_ptr = saved;
            return 0;
        }
        uint32_t off = vm->nursery_ptr;
        uint8_t *inst = ctor_allocate(vm, cage, shape, proto);
        memcpy(inst + OFF_OBJ_SLOTS, &head, 4);
        memcpy(inst + OFF_OBJ_SLOTS + 4u, &tail, 4);
        tail = off;
    }
    *result = PTAG_OBJECT | tail;
    return 1;
}

/* @ref LLP 0007.019#2.2 — an own data slot in the first cache entry.
 * Other ways and overflow slots keep the full handlers. */
/* @ref LLP 0007.019#2.2 — both levels of forwarding check the live
 * owner, the closure in its own slot and the native prototype method. */
typedef struct { uint32_t owner, base, native, id; } ParentCall;

#include "dispatch_parent.h"

/* @ref LLP 0007.019#2.2 — the forwarding call has already prepared
 * and charged the parent frame. Only elide the inner one-field leaf.
 * No getter, setter, allocation or refill can intervene. */
static __attribute__((noinline)) int init_super_prefix(
    VmState *vm, uint8_t *cage, const FuncExecMeta *f, CallFrame *fp
) {
    if (vm->gc_stress || !vm->jit_fns || !vm->jit_hotness || vm->jit_depth >= IBEX_AOT_MAX_DEPTH ||
        fp + 1 >= vm->frames_end || (fp->this_val & PTAG_MASK) != PTAG_OBJECT) return 0;
    /* Only a nursery receiver avoids an old-to-young barrier. The
     * argument is a packed object reference and cannot require boxing. */
    uint32_t off = (uint32_t)fp->this_val;
    if (off - vm->nursery_start >= vm->nursery_size) return 0;
    const uint8_t *call = f->code + (uint8_t)f->init_data - OP_LEN_CALL_THIS2;
    uint64_t arg = fp->regs[call[5]];
    if ((arg & PTAG_MASK) != PTAG_OBJECT) return 0;
    uint32_t value = (uint32_t)arg;

    ParentCall parent;
    const FuncExecMeta *target = init_parent_call(vm, cage, f->ics, fp, INIT_DIRECT, 1, &parent);
    if (!target) return 0;
    uint64_t hdr;
    memcpy(&hdr, cage + off, 8);
    if ((uint8_t)hdr != CELL_OBJECT || (hdr & (FLAG_FROZEN | FLAG_NON_EXTENSIBLE))) return 0;
    uint32_t shape = (uint32_t)(hdr >> 32);
    const PicEntry *e = target->ics->entries;
    if (e->shape_id != shape) {
        if (e[1].shape_id == shape) e += 1;
        else if (e[2].shape_id == shape) e += 2;
        else if (e[3].shape_id == shape) e += 3;
        else return 0;
    }
    if (e->kind_epoch != ((vm->proto_epoch << 8) | PIC_ADD_INLINE) ||
        e->slot >= (uint16_t)(hdr >> 16)) return 0;
    memcpy(cage + off + OFF_OBJ_SLOTS + e->slot * 4u, &value, 4);
    /* @ref LLP 0032.002#2.1 — the next field probe reads the full
     * header. Store the same width so the read can use this write. */
    if (f->init_data & (1u << 20)) {
        hdr = (uint32_t)hdr | ((uint64_t)e->aux_u32 << 32);
        memcpy(cage + off, &hdr, 8);
    } else memcpy(cage + off + 4, &e->aux_u32, 4);
    fp->regs[call[4]] = fp->this_val;
    fp->regs[call[3]] = PTAG_OBJECT | parent.base;
    fp->regs[call[2]] = PTAG_OBJECT | parent.native;
    fp->regs[call[1]] = ETAG_UNDEFINED;
    return 1;
}

#ifdef __x86_64__
/* @ref LLP 0007.019#2.2 — only the fresh constructor receiver changes.
 * Check every transition before the first write. No read can alias it. */
IBEX_ALWAYS_INLINE int init_parent_fields(
    VmState *vm, uint8_t *cage, CallFrame *fp, const FuncExecMeta *ctor, uint32_t count
) {
    const Pic4 *ic = ctor->ics;
    uint32_t source = init_object_slot(cage, vm->global_obj, ic);
    if (!source) return 0;
    const uint8_t *field = own_inline_slot(cage + source, ic + 1);
    if (!field) return 0;
    uint32_t values[5];
    memcpy(values, field, 4);
    if ((values[0] & STAG_MASK) != STAG_SMI) return 0;
    uint32_t off = (uint32_t)fp->this_val;
    uint8_t *obj = cage + off;
    uint64_t hdr;
    memcpy(&hdr, obj, 8);
    if (off != vm->nursery_ptr - 64u || off - vm->nursery_start >= vm->nursery_size ||
        (uint32_t)hdr != (CELL_OBJECT | (12u << 16))) return 0;
    const uint8_t *global = ctor->code + OP_LEN_LOAD_THIS;
    const uint8_t *member = global + OP_LEN_GET_GLOBAL_BY_ID8;
    const uint8_t *put = member + OP_LEN_GET_BY_ID8;
    uint32_t shape = (uint32_t)(hdr >> 32);
    for (uint32_t i = 0; i < count; ++i, put += OP_LEN_PUT_BY_ID8) {
        const PicEntry *e = ic[2 + i].entries;
        if (e->shape_id != shape || e->slot != i ||
            e->kind_epoch != ((vm->proto_epoch << 8) | PIC_ADD_INLINE)) return 0;
        shape = e->aux_u32;
        if (i) {
            uint64_t value = fp->regs[put[2]];
            if ((value & PTAG_MASK) != PTAG_OBJECT) return 0;
            values[i] = (uint32_t)value;
        }
    }
    memcpy(obj + OFF_OBJ_SLOTS, values, count * 4u);
    memcpy(obj + 4, &shape, 4);
    fp->regs[ctor->code[1]] = fp->this_val;
    fp->regs[global[1]] = PTAG_OBJECT | source;
    fp->regs[member[1]] = unpack_sv(cage, values[0]);
    return 1;
}

#if defined(__unix__) || defined(__APPLE__)
static const uint8_t *finish_append(VmState *, CallFrame *, const FuncExecMeta *);

/* @ref LLP 0032.002#2.1 — both paths have checked the same live pair.
 * Keep one append, frame and debit continuation for their exact misses. */
IBEX_ALWAYS_INLINE const uint8_t *finish_parent_pair(
    VmState *vm, CallFrame *fp, const FuncExecMeta *f, const uint8_t *ip,
    const struct ParentMethods *p, int cached
) {
    uint32_t x = p->first_id, y = p->second_id;
    uint32_t first = p->first_method, second = p->second_method;
    const FuncExecMeta *a = vm->funcs + x, *b = vm->funcs + y;
    uint64_t *regs = fp->regs, *base = regs + fp->num_regs;
    uint32_t count = a->num_regs + b->num_regs;
    uint8_t l1 = (uint8_t)p->lens, l2 = (uint8_t)(p->lens >> 8);
    const uint8_t *call = a->code + OP_LEN_LOAD_THIS;
    int done = cached && (p->lens >> 16) &&
        parent_append(vm, fp, f, b, p->lens >> 16, base + count);
    fill_undef_regs(base, 0, done ? a->num_regs : count);
    base[a->code[1]] = fp->this_val;
    fp[1] = (CallFrame){ .saved_ip = ip + l1, .saved_regs = regs,
        .saved_ics = f->ics, .regs = base, .closure = PTAG_OBJECT | first,
        .this_val = fp->this_val, .fn_id = x, .num_regs = a->num_regs,
        .dst_reg = ip[1], .call_len = l1, .mod_id = p->module };
    if (done) {
        vm->fp = fp + 1;
        base[call[1]] = ETAG_UNDEFINED;
        return after_append(vm, fp + 1, a, call + l2);
    }
    fp[2] = (CallFrame){ .saved_ip = call + l2, .saved_regs = base,
        .saved_ics = a->ics, .regs = base + a->num_regs, .closure = PTAG_OBJECT | second,
        .this_val = fp->this_val, .fn_id = y, .num_regs = b->num_regs,
        .dst_reg = call[1], .call_len = l2, .mod_id = p->module };
    vm->fp = fp + 2;
    vm->fuel_budget_left -= 2u;
    if ((f->init_data & (1u << 17)) && vm->fuel_budget_left > 2u &&
        (b->init_kind == APPEND_CALLS || b->init_kind == RETURN_APPEND))
        return finish_append(vm, fp + 2, b);
    return b->code;
}
#endif

/* @ref LLP 0032.002#2.1 — finish the verified parent fields, then
 * prepare up to two ordinary zero-argument calls on that same receiver. */
static __attribute__((noinline)) const uint8_t *parent_method(
    VmState *vm, uint8_t *cage, const FuncExecMeta *f, CallFrame *fp, const uint8_t *ip
) {
    uint8_t *obj = cage + (uint32_t)fp->this_val;
    uint64_t hdr;
    memcpy(&hdr, obj, 8);
    if ((uint32_t)hdr != (CELL_OBJECT | (12u << 16))) return ip;
    uint32_t shape = (uint32_t)(hdr >> 32);
    uint64_t *regs = fp->regs;
    uint8_t slots[5];
#if defined(__unix__) || defined(__APPLE__)
    uint32_t input = shape;
    int reuse = (f->init_data & (1u << 18)) != 0;
    struct ParentMethods *p = &vm->parent_methods[(input * 0x9e3779b1u) >> 29];
    int cached = reuse && p->generation == vm->forward_proof_generation &&
        p->epoch == vm->proto_epoch && p->input_shape == input &&
        p->caller == fp->fn_id && p->module == vm->cur_module_id && p->call_pc &&
        cached_parent_fields(vm, cage, f, fp, obj, p);
    if (cached) {
        ip = f->code + p->call_pc;
        shape = p->shape;
    } else
#endif
    if (!write_parent_fields(vm, cage, f, regs, obj, &ip, &shape, slots)) return ip;

#if defined(__unix__) || defined(__APPLE__)
    /* @ref LLP 0032.002#2.1 — the first callee executes only LoadThis
     * before its call. Both slots can be checked together. No pointer
     * survives invalidation and no frame becomes visible on a miss. */
    uint32_t first_slot = 0;
    if (f->init_data >> 16 && vm->fuel_budget_left > 2u && vm->frames_end - fp > 2) {
        if (!reuse) p = &vm->parent_methods[(shape * 0x9e3779b1u) >> 29];
        if ((cached || (p->generation == vm->forward_proof_generation && p->epoch == vm->proto_epoch &&
            p->module == vm->cur_module_id && p->caller == fp->fn_id && p->shape == shape)) &&
            p->first_id < vm->num_funcs && p->second_id < vm->num_funcs) {
            uint32_t first, second;
            memcpy(&first, cage + p->first_slot, 4);
            memcpy(&second, cage + p->second_slot, 4);
            uint32_t x = p->first_id, y = p->second_id;
            const FuncExecMeta *a = vm->funcs + x, *b = vm->funcs + y;
            uint64_t *base = regs + fp->num_regs;
            uint32_t count = a->num_regs + b->num_regs;
            if (first == p->first_method && second == p->second_method &&
                !a->flags && !b->flags && a->code && b->code &&
                !a->aot_fn && !b->aot_fn && !vm->jit_fns[x] && !vm->jit_fns[y] &&
                vm->jit_hotness[x] == 0xffffu && vm->jit_hotness[y] == 0xffffu &&
                vm->reg_stack_end - base >= count) {
                // Bound publication to one attempt per hot link row. The
                // compiler reads immutable metadata and current proofs only.
                if (cached && vm->train_parent && vm->entry_fp && vm->entry_fp + 1 == fp) {
                    uint32_t id = fp[-1].fn_id, row = (id * 0x9e3779b1u) >> 28;
                    if (vm->parent_warm[row] < 192 && ++vm->parent_warm[row] == 192)
                        vm->train_parent(vm, id, input,
                                         parent_head(vm, f, b, shape, base + count),
                                         parent_terminal_id(vm, a, (uint8_t)(p->lens >> 8)));
                }
                return finish_parent_pair(vm, fp, f, ip, p, cached);
            }
        }
    } else p = NULL;
#endif
    for (int i = 0; i < 2; ++i) {
        if (vm->fuel_budget_left <= 1u || fp + 1 >= vm->frames_end) break;
        uint32_t slot, id, module;
        uint8_t len = OP_LENGTHS[*ip];
        uint32_t method = init_proto_object(vm, cage, f->ics + ip[len - 1], shape, &slot);
        if (!method || cage[method] != CELL_CLOSURE) break;
        memcpy(&id, cage + method + 4, 4);
        memcpy(&module, cage + method + OFF_CL_MOD_ID, 4);
        if (module != vm->cur_module_id || id >= vm->num_funcs) break;
        const FuncExecMeta *target = vm->funcs + id;
        uint64_t *next = regs + fp->num_regs;
        if (target->flags || !target->code || target->aot_fn || vm->jit_fns[id] ||
            vm->jit_hotness[id] != 0xffffu || vm->reg_stack_end - next < target->num_regs) break;
        fill_undef_regs(next, 0, target->num_regs);
        fp[1] = (CallFrame){ .saved_ip = ip + len, .saved_regs = regs,
            .saved_ics = f->ics, .regs = next, .closure = PTAG_OBJECT | method,
            .this_val = fp->this_val, .fn_id = id, .num_regs = target->num_regs,
            .dst_reg = ip[1], .call_len = len, .mod_id = module };
#if defined(__unix__) || defined(__APPLE__)
        if (!i) first_slot = slot;
        else if (p) {
            // Refreshing a live method can follow a field hit. Only the
            // ordinary store path fills the local slot array.
            if (cached) memcpy(slots, p->slots, sizeof slots);
            *p = (struct ParentMethods){
                vm->forward_proof_generation, vm->proto_epoch, module, fp[-1].fn_id, shape,
                first_slot, slot, (uint32_t)fp->closure, method, fp->fn_id, id,
                fp->call_len | ((uint32_t)len << 8), input, {0}, {0}, 0, 0, 0
            };
            if (reuse) remember_parent_fields(p, vm->funcs + p->caller, slots, target);
        }
#endif
        --vm->fuel_budget_left;
        vm->fp = ++fp;
        regs = next;
        f = target;
        ip = f->code;
        if (i || *ip != OP_LOAD_THIS) break;
        // A verified body cannot end in LoadThis. Both encodings put
        // the receiver at byte two and the private cache index last.
        uint8_t op = ip[OP_LEN_LOAD_THIS];
        if ((op != OP_CALL_PROP0_8 && op != OP_CALL_PROP0) ||
            ip[OP_LEN_LOAD_THIS + 2] != ip[1]) break;
        regs[ip[1]] = fp->this_val;
        ip += OP_LEN_LOAD_THIS;
    }
    return ip;
}

#if defined(__unix__) || defined(__APPLE__)
/* @ref LLP 0032.002#2.1 — resume both entry paths at the first uncommitted operation. */
const uint8_t *ibex_resume_parent(VmState *vm, CallFrame *fp, const struct ParentMethods *p, int *prepared) {
    // The entry starts at fp. A fully paid visit returns at the
    // materialized parent. A prepared call returns one frame
    // deeper with the child still owing its own entry tick.
    if (vm->fp == fp + 1) {
        *prepared = 2;
        vm->fp = fp;
        return fp[1].saved_ip;
    }
    if (vm->fp == fp + 2) {
        *prepared = 1;
        return vm->cur_ip;
    }
    const FuncExecMeta *parent = vm->funcs + p->caller;
    vm->fp = fp + 1;
    vm->fuel_budget_left -= 2u;
    return finish_parent_pair(vm, fp + 1, parent, parent->code + p->call_pc, p, 1);
}
#endif

/* @ref LLP 0032.002#2.1 — the outer frame has paid its tick. Reproduce
 * Function.call's actual parent frame so later callbacks, exceptions and
 * budget pauses still observe the whole guest stack. */
const uint8_t *ibex_prepare_parent(VmState *vm, CallFrame *fp, const FuncExecMeta *ctor, int *prepared, uint32_t seen) {
    if (vm->gc_stress || !vm->jit_fns || !vm->jit_hotness || vm->jit_depth >= IBEX_AOT_MAX_DEPTH ||
        fp + 1 >= vm->frames_end || (fp->this_val & PTAG_MASK) != PTAG_OBJECT ||
        vm->fuel_budget_left <= 1u || fp->argc != ctor->num_params) return NULL;
#if defined(__unix__) || defined(__APPLE__)
    uint32_t row = (fp->fn_id * 0x9e3779b1u) >> 28;
    if (vm->parent_entries[row] && vm->fuel_budget_left > 4u &&
        vm->frames_end - fp > 3 && fp->num_regs == ctor->num_regs &&
        (uint32_t)fp->this_val == vm->nursery_ptr - 64u &&
        (uint32_t)fp->this_val - vm->nursery_start < vm->nursery_size) {
        const struct ParentMethods *p = vm->parent_entries[row](vm, fp, seen & (1u << row));
        if (p) return ibex_resume_parent(vm, fp, p, prepared);
    }
#endif
    const uint8_t *call = ctor->code + (uint8_t)ctor->init_data;
    const uint8_t *global = ctor->code + (uint8_t)(ctor->init_data >> 8);
    uint32_t first = ctor->init_data >> 16;
    uint32_t base = call[2], argc = call[3] - 1u;
    uint8_t *cage = vm->cage_base;
    ParentCall parent;
    const FuncExecMeta *f = init_parent_call(vm, cage, ctor->ics + first, fp,
                                             INIT_SUPER_PREFIX, argc, &parent);
    if (!f || f->num_regs < argc) return NULL;
    if (first && !init_parent_fields(vm, cage, fp, ctor, first - 2u)) return NULL;

    uint64_t *regs = fp->regs, *next = regs + fp->num_regs;
    regs[global[1]] = PTAG_OBJECT | parent.owner;
    regs[base + 1] = PTAG_OBJECT | parent.base;
    regs[base] = PTAG_OBJECT | parent.native;
    regs[base + 2] = fp->this_val;
    const uint8_t *mov = call - argc * OP_LEN_MOV;
    for (uint32_t i = 0; i < argc; ++i, mov += OP_LEN_MOV) {
        next[i] = regs[base + 3 + i] = regs[mov[2]];
    }
    fill_undef_regs(next, argc, f->num_regs);
    CallFrame *nxt = fp + 1;
    *nxt = (CallFrame){ .saved_ip = call + OP_LEN_CALL, .saved_regs = regs, .saved_ics = ctor->ics,
        .regs = next, .closure = PTAG_OBJECT | parent.base, .this_val = fp->this_val,
        .fn_id = parent.id, .num_regs = f->num_regs, .dst_reg = call[1], .argc = argc,
        .mod_id = vm->cur_module_id };
    vm->fp = nxt;
    if (--vm->fuel_budget_left > 1u && init_super_prefix(vm, cage, f, nxt)) {
        --vm->fuel_budget_left;
        const uint8_t *ip = f->code + (uint8_t)f->init_data;
        return (uint8_t)(f->init_data >> 8) ? parent_method(vm, cage, f, nxt, ip) : ip;
    }
    return f->code;
}
#endif

/* @ref LLP 0007.019#2.2 — fresh record arithmetic needs only
 * number boxes and immediate small integers. */
IBEX_ALWAYS_INLINE int init_numeric_operand(const uint8_t *cage, uint32_t sv, uint64_t *bits) {
    if ((sv & STAG_MASK) == STAG_BOXED_DOUBLE) {
        memcpy(bits, cage + (sv & ~7u) + OFF_BD_VALUE, 8);
        return *bits < FIRST_TAG_BITS;
    }
    if ((sv & STAG_MASK) != STAG_SMI) return 0;
    *bits = f64_to_u64((double)((int32_t)sv >> 3));
    return 1;
}

IBEX_ALWAYS_INLINE int init_read_num(
    uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *ip, uint64_t *out
) {
    uint64_t obj = regs[ip[2]];
    if ((obj & PTAG_MASK) != PTAG_OBJECT) return 0;
    uint8_t *slot = own_inline_slot(cage + (uint32_t)obj, ics + ip[4]);
    if (!slot) return 0;
    uint32_t sv;
    memcpy(&sv, slot, 4);
    return init_numeric_operand(cage, sv, out);
}

IBEX_ALWAYS_INLINE int init_operands(
    const uint8_t *cage, const PicEntry *e, uint32_t shape, const uint8_t *left,
    const uint8_t *right, uint64_t scalar, uint32_t i, double *l, double *r
) {
    if (e->shape_id != shape || e->slot != i || (uint8_t)e->kind_epoch != PIC_OWN_INLINE) return 0;
    uint32_t sv;
    memcpy(&sv, left + OFF_OBJ_SLOTS + i * 4, 4);
    uint64_t x, y = scalar;
    if (!init_numeric_operand(cage, sv, &x)) return 0;
    if (right) {
        memcpy(&sv, right + OFF_OBJ_SLOTS + i * 4, 4);
        if (!init_numeric_operand(cage, sv, &y)) return 0;
    }
    *l = u64_to_f64(x);
    *r = u64_to_f64(y);
    return 1;
}

IBEX_ALWAYS_INLINE double init_arithmetic(uint8_t op, double l, double r) {
    return op == OP_MUL ? l * r : op == OP_ADD ? l + r : op == OP_SUB ? l - r : l / r;
}

/* @ref LLP 0007.019#2.2 — each write names the same field as its
 * reads. The result is fresh, so neither input aliases it. */
IBEX_ALWAYS_INLINE const uint8_t *init_record_numbers(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *ip,
    uint8_t *out, uint32_t count, int pair, int grouped
) {
    _Static_assert(OP_LEN_GET_BY_ID8 == 5 && OP_LEN_PUT_BY_ID8 == 5 &&
                   OP_LEN_MUL == 4 && OP_LEN_ADD == 4 && OP_LEN_SUB == 4 && OP_LEN_DIV == 4,
                   "record_updates requires short named reads, arithmetic, and short named writes");
    uint32_t cursor = vm->nursery_ptr;
    const uint8_t *rhs = ip + OP_LEN_GET_BY_ID8;
    uint64_t a = regs[ip[2]], b = regs[pair ? rhs[2] : rhs[3]];
    if (vm->gc_stress || vm->nursery_end - cursor < count * SIZE_BOXED_DOUBLE_CELL ||
        (a & PTAG_MASK) != PTAG_OBJECT || (pair ? (b & PTAG_MASK) != PTAG_OBJECT : b >= FIRST_TAG_BITS)) return NULL;
    const uint8_t *left = cage + (uint32_t)a;
    const uint8_t *right = pair ? cage + (uint32_t)b : left;
    uint64_t oh, ah, bh;
    memcpy(&oh, out, 8);
    memcpy(&ah, left, 8);
    memcpy(&bh, right, 8);
    /* A direct pair can have fewer inline slots than another instance
     * of the same shape. Check the output as well as both inputs. */
    if (((oh ^ ah) | (oh ^ bh)) & UINT64_C(0xffffffff000000ff)) return NULL;
    if ((uint8_t)oh != CELL_OBJECT || (uint16_t)(oh >> 16) < count ||
        (uint16_t)(ah >> 16) < count || (uint16_t)(bh >> 16) < count) return NULL;
    uint32_t values[8];
    const uint32_t reads = (pair ? 2 : 1) * OP_LEN_GET_BY_ID8;
    const uint32_t stride = reads + OP_LEN_MUL + OP_LEN_PUT_BY_ID8;
    const uint8_t op = ip[reads];
    /* @ref LLP 0007.019#2.2 — validate all three reads before the arithmetic.
     * Only independent finite boxes may bypass the ordinary packer. */
    grouped = grouped && count == 3;
    double results[3];
    if (grouped) {
        double xs[3], ys[3];
        for (uint32_t i = 0; i < 3; ++i) {
            const PicEntry *e = ics[ip[(i + 1) * stride - 1]].entries;
            if (!init_operands(cage, e, (uint32_t)(oh >> 32), left, pair ? right : NULL, b, i, &xs[i], &ys[i])) return NULL;
        }
        for (size_t j = 0; j < 3; ++j) results[j] = init_arithmetic(op, xs[j], ys[j]);
        uint64_t bits[3];
        memcpy(bits, results, sizeof bits);
        if (init_finite_box(bits[0]) & init_finite_box(bits[1]) & init_finite_box(bits[2])) {
            init_three_boxes(vm, cage, out, bits[0], bits[1], bits[2]);
            return ip + 3 * stride;
        }
    }
    for (uint32_t i = 0; i < count; ++i) {
        double value;
        if (grouped) {
            value = results[i];
        } else {
            const PicEntry *e = ics[ip[(i + 1) * stride - 1]].entries;
            double x, y;
            if (!init_operands(cage, e, (uint32_t)(oh >> 32), left, pair ? right : NULL, b, i, &x, &y)) return NULL;
            value = init_arithmetic(op, x, y);
        }
        uint64_t result = f64_to_u64(value);
        if (init_excludes_smi(result) || !pack_sv_noalloc(result, &values[i])) {
            uint64_t header = CELL_BOXED_DOUBLE;
            memcpy(cage + cursor, &header, 8);
            memcpy(cage + cursor + OFF_BD_VALUE, &result, 8);
            values[i] = cursor | STAG_BOXED_DOUBLE;
            cursor += SIZE_BOXED_DOUBLE_CELL;
        }
    }
    vm->nursery_ptr = cursor;
    memcpy(out + OFF_OBJ_SLOTS, values, count * 4);
    return ip + count * stride;
}

/* Keep the variable-count loop out of both specialized factory paths. */
static __attribute__((noinline)) const uint8_t *init_other_numbers(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *ip,
    uint8_t *out, uint32_t count, int pair
) {
    return init_record_numbers(vm, cage, ics, regs, ip, out, count, pair, 0);
}

IBEX_ALWAYS_INLINE uint32_t factory_owner(VmState *vm, uint8_t *cage, const Pic4 *ics, uint32_t count) {
    uint32_t owner = vm->global_obj;
    for (uint32_t i = 0; i < count; ++i) {
        owner = init_object_slot(cage, owner, ics + i);
        if (!owner) return 0;
    }
    return owner;
}

/* @ref LLP 0007.019#2.2 — these calls return a freshly constructed record
 * whose initial zeros are all overwritten. No user code or collection can
 * intervene. Probe only unused stack slots and discard the object on a miss. */
__attribute__((noinline)) int ibex_init_factory(
    VmState *vm, uint8_t *cage, const FuncExecMeta *f, CallFrame *frame,
    uint64_t *args, uint64_t *result
) {
    if (!(f->init_data >> 24) || frame + 1 >= vm->frames_end || vm->gc_stress ||
        vm->nursery_end - vm->nursery_ptr < 64u) return 0;
    uint32_t owner = (f->init_data & (1u << 19)) ?
        factory_owner(vm, cage, f->ics, f->init_data >> 24) :
        init_global_ctor(vm, cage, f->ics, f->init_data >> 24);
    if (!owner) return 0;
    uint32_t id, shape, proto;
    const FuncExecMeta *ctor = ctor_target(vm, cage, PTAG_OBJECT | owner, &id, &shape, &proto);
    if (!ctor || !ctor->code || ctor->init_kind != INIT_FORWARD || ctor->aot_fn || vm->jit_fns[id]) return 0;
    uint32_t n = (uint8_t)(f->init_data >> 8);
    size_t need = ctor->num_regs < n ? n : ctor->num_regs;
    size_t avail = (size_t)(vm->reg_stack_end - args) - f->num_regs;
    if (avail < need) return 0;
    /* Callers guarantee two remaining ticks plus a spare after
     * accounting for the factory entry. */
    uint32_t final_shape;
    const FuncExecMeta *target = init_forward_plan(vm, cage, ctor, shape, frame + 1, n,
                                                   avail - need, 3u, &final_shape);
    if (!target || target->init_kind == INIT_NESTED) return 0;
    uint32_t saved = vm->nursery_ptr;
    uint8_t *inst = ctor_allocate(vm, cage, final_shape, proto);
    const uint8_t *ip = f->code + (uint8_t)f->init_data;
    int pair = (f->init_data >> 16) & 1;
    const uint8_t *ret;
    if (n == 3 && (f->init_data & (1u << 17))) {
        ret = pair ? init_record_numbers(vm, cage, f->ics, args, ip, inst, 3, 1, 1)
                   : init_record_numbers(vm, cage, f->ics, args, ip, inst, 3, 0, 1);
    } else {
        ret = init_other_numbers(vm, cage, f->ics, args, ip, inst, n, pair);
    }
    if (!ret) {
        vm->nursery_ptr = saved;
        return 0;
    }
    *result = PTAG_OBJECT | saved;
    return 1;
}

/* The verified constructor returned a fresh nursery object. Advance past
 * one numeric field update at a time. Reject aliases that would require
 * reading a register written earlier in the group. No write or allocation
 * takes place before the last guard, so a miss restarts at the first read. */
static __attribute__((noinline)) const uint8_t *init_updates(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs,
    const uint8_t *ip, uint8_t dst, const FuncExecMeta *caller
) {
    uint8_t *inst = cage + (uint32_t)regs[dst];
    if (caller->init_kind == INIT_RECORD_UPDATES && caller->code + (uint8_t)caller->init_data == ip) {
        uint32_t n = (uint8_t)(caller->init_data >> 8);
        int pair = (caller->init_data >> 16) & 1;
        const uint8_t *ret = init_other_numbers(vm, cage, ics, regs, ip, inst, n, pair);
        if (ret) return ret;
    }
    while (*ip == OP_GET_BY_ID8) {
        const uint8_t *rhs = ip + OP_LEN_GET_BY_ID8;
        int pair = *rhs == OP_GET_BY_ID8;
        const uint8_t *op = pair ? rhs + OP_LEN_GET_BY_ID8 : rhs;
        if (*op != OP_MUL && *op != OP_ADD && *op != OP_SUB && *op != OP_DIV) break;
        const uint8_t *put = op + OP_LENGTHS[*op];
        if (*put != OP_PUT_BY_ID8 || put[1] != dst || put[2] != op[1] ||
            ip[1] == dst || op[1] == dst || ip[1] != op[2] || op[3] == ip[1]) break;
        uint64_t a, b;
        if (!init_read_num(cage, ics, regs, ip, &a)) break;
        if (pair) {
            if (rhs[1] == dst || rhs[1] != op[3] || rhs[2] == ip[1] ||
                !init_read_num(cage, ics, regs, rhs, &b)) break;
        } else {
            b = regs[op[3]];
            if (b >= FIRST_TAG_BITS) break;
        }
        uint8_t *slot = own_inline_slot(inst, ics + put[4]);
        if (!slot) break;
        double x = u64_to_f64(a), y = u64_to_f64(b);
        uint64_t result = f64_to_u64(*op == OP_MUL ? x * y : *op == OP_ADD ? x + y :
                                     *op == OP_SUB ? x - y : x / y);
        uint32_t sv;
        if (init_excludes_smi(result) || !pack_sv_noalloc(result, &sv)) {
            if (!try_box_f64_fast(vm, cage, result, &sv)) break;
        }
        regs[ip[1]] = a;
        if (pair) regs[rhs[1]] = b;
        regs[op[1]] = result;
        memcpy(slot, &sv, 4);
        ip = put + OP_LEN_PUT_BY_ID8;
    }
    return ip;
}

#ifdef __x86_64__
/* @ref LLP 0032.002#2.4 — the callee may mutate both following
 * receivers. Prepare its actual interpreter frame before any append. */
static __attribute__((noinline)) const FuncExecMeta *append_parent(
    VmState *vm, uint8_t *cage, CallFrame *fp, const FuncExecMeta *caller
) {
    if (vm->gc_stress || !vm->jit_fns || !vm->jit_hotness || vm->jit_depth >= IBEX_AOT_MAX_DEPTH ||
        fp + 1 >= vm->frames_end || (fp->this_val & PTAG_MASK) != PTAG_OBJECT) return NULL;
    uint32_t path[5], native;
    const FuncExecMeta *f = append_target(vm, cage, caller, fp->regs + fp->num_regs, path, &native);
    if (!f) return NULL;
    uint32_t id = (uint32_t)(f - vm->funcs), module = vm->cur_module_id;
    uint32_t first = (uint8_t)(caller->init_data >> 16), closure = path[first - 2];
    const uint8_t *ip = caller->code + OP_LEN_LOAD_THIS;
    for (uint32_t i = 0; i < first - 1; ++i, ip += OP_LENGTHS[*ip]) {
        fp->regs[ip[1]] = PTAG_OBJECT | path[i];
    }
    fp->regs[ip[1]] = PTAG_OBJECT | native;
    const uint8_t *call = ip + OP_LENGTHS[*ip];
    uint64_t *regs = fp->regs + fp->num_regs;
    fill_undef_regs(regs, 0, f->num_regs);
    fp[1] = (CallFrame){ .saved_ip = call + OP_LEN_CALL_THIS1, .saved_regs = fp->regs,
        .saved_ics = caller->ics, .regs = regs, .closure = PTAG_OBJECT | closure,
        .this_val = fp->this_val, .fn_id = id, .num_regs = f->num_regs, .dst_reg = call[1],
        .mod_id = module };
    return f;
}

/* The plan holds the offsets of the two verified CallThis1 instructions.
 * A partial success resumes immediately after the first call. */
IBEX_ALWAYS_INLINE const uint8_t *append_resume(const uint8_t *code, uint32_t plan, uint32_t hits) {
    uint8_t pc = hits == 1 ? (uint8_t)plan : (uint8_t)(plan >> 8);
    return code + pc + OP_LEN_CALL_THIS1;
}

/* @ref LLP 0032.002#2.4 — the caller may use two different layouts
 * for the same pair of reads. Only accept current inline data slots. */
IBEX_ALWAYS_INLINE uint32_t append_field(const uint8_t *cage, uint32_t off, const Pic4 *ic) {
    uint64_t hdr;
    memcpy(&hdr, cage + off, 8);
    const PicEntry *e = ic->entries;
    uint32_t shape = (uint32_t)(hdr >> 32);
    if (e->shape_id != shape) ++e;
    if ((uint8_t)hdr != CELL_OBJECT || e->shape_id != shape ||
        (uint8_t)e->kind_epoch != PIC_OWN_INLINE || e->slot >= (uint16_t)(hdr >> 16)) return 0;
    uint32_t value;
    memcpy(&value, cage + off + OFF_OBJ_SLOTS + e->slot * 4u, 4);
    return (value & STAG_MASK) == STAG_OBJECT ? value : 0;
}

IBEX_ALWAYS_INLINE const FuncExecMeta *append_wrapper(
    const VmState *vm, const uint8_t *cage, uint32_t method
) {
    if (!method || cage[method] != CELL_CLOSURE) return NULL;
    uint32_t id, module;
    memcpy(&id, cage + method + 4, 4);
    memcpy(&module, cage + method + 20, 4);
    if (module != vm->cur_module_id || id >= vm->num_funcs) return NULL;
    const FuncExecMeta *f = vm->funcs + id;
    return f->init_kind == APPEND_WRAPPER && f->code && !f->aot_fn ? f : NULL;
}

/* Keep the PIC walk off the path for a repeated wrapper. */
static __attribute__((noinline)) uint32_t append_resolve(
    VmState *vm, const Pic4 *ic, uint32_t recv, uint32_t right, uint32_t callee,
    ptrdiff_t room, uint32_t *peer
) {
    const uint8_t *cage = vm->cage_base;
    AppendPath *p = &vm->append_path;
    uint32_t array, second = 0;
    const FuncExecMeta *outer = append_wrapper(vm, cage, callee);
    if (!outer) return 0;
    uint32_t owner = append_field(cage, recv, outer->ics);
    if (!owner) return 0;
    uint32_t other = 0;
    if (right && append_method(vm, cage, right, ic + 3) == callee) {
        other = append_field(cage, right, outer->ics);
    }
    uint32_t method = append_method(vm, cage, owner, outer->ics + 1);
    const FuncExecMeta *inner = append_wrapper(vm, cage, method);
    if (!inner || room < outer->num_regs + inner->num_regs) return 0;
    array = append_field(cage, owner, inner->ics);
    if (!array) return 0;
    if (other && append_method(vm, cage, other, outer->ics + 1) == method) {
        second = append_field(cage, other, inner->ics);
    }
    uint32_t slot;
    uint32_t push = init_proto_object(vm, cage, inner->ics + 1, SYNTH_SHAPE_ARRAY, &slot);
    if (!push) return 0;
    uint64_t native;
    memcpy(&native, cage + push, 8);
    if ((uint8_t)native != CELL_NATIVE_FN || (native >> 32) != BID_ARRAY_PUSH) return 0;

    /* Both append_field probes succeeded. Admit only the first
     * entries, whose shapes must match the preceding method probes. */
    const PicEntry *a = outer->ics->entries, *b = inner->ics->entries;
    const PicEntry *m = outer->ics[1].entries;
    if (outer->init_data && a->shape_id == ic[1].entries[0].shape_id && b->shape_id == m->shape_id) {
        *p = (AppendPath){ callee, vm->cur_module_id, vm->proto_epoch, a->shape_id, b->shape_id,
            a->slot, b->slot, m->aux_u32 + OFF_OBJ_SLOTS + m->slot * 4u, method, slot, push,
            (uint32_t)(outer - vm->funcs), (uint32_t)(inner - vm->funcs), outer->num_regs + inner->num_regs };
    }
    *peer = second;
    return array;
}

/* @ref LLP 0032.002#2.4 — only object arguments reach the native
 * helper, so packing on a failed push cannot allocate. */
static __attribute__((noinline)) uint32_t append_calls(
    VmState *vm, CallFrame *fp, const FuncExecMeta *caller, uint32_t budget
) {
    uint8_t *cage = vm->cage_base;
    uint64_t *regs = fp->regs;
    uint64_t arg = fp->this_val;
    if ((arg & PTAG_MASK) != PTAG_OBJECT || !vm->jit_fns || vm->gc_stress ||
        vm->frames_end - fp < 3 || vm->array_push_clean_epoch != vm->proto_epoch) return 0;
    uint32_t plan = (uint16_t)caller->init_data;
    const Pic4 *ic = caller->ics + (uint8_t)(caller->init_data >> 16);
    uint32_t recv = append_field(cage, (uint32_t)arg, ic);
    if (!recv) return 0;
    uint32_t right = 0;
    if (plan > 255 && budget > 4u) {
        right = append_field(cage, (uint32_t)arg, ic + 2);
    }
    uint32_t callee = append_method(vm, cage, recv, ic + 1);
    AppendPath *p = &vm->append_path;
    uint32_t array, second = 0;
    if (!callee) return 0;
    ptrdiff_t room = vm->reg_stack_end - (regs + fp->num_regs);
    if (callee == p->callee && vm->cur_module_id == p->module &&
        vm->proto_epoch == p->epoch && room >= p->regs &&
        !vm->funcs[p->outer].aot_fn && !vm->funcs[p->inner].aot_fn) {
        uint32_t live, native;
        memcpy(&live, cage + p->method_slot, 4);
        memcpy(&native, cage + p->push_slot, 4);
        if (live == p->method && native == p->push) {
            /* @ref LLP 0032.002#2.4 — load both independent owners before
             * following either link. The pushes still commit in order. */
            uint32_t owner = append_link(cage, recv, p->shape, p->field);
            uint32_t other = right ? append_link(cage, right, p->shape, p->field) : 0;
            if (owner && (array = append_link(cage, owner, p->owner_shape, p->array))) {
                if (other) second = append_link(cage, other, p->owner_shape, p->array);
                goto commit;
            }
        }
    }
    array = append_resolve(vm, ic, recv, right, callee, room, &second);
    if (!array) return 0;
commit:
    /* Only plain data was read. The first push cannot mutate any of
     * those fields. Recheck each array in order in case they alias. */
    if (!append_object(vm, cage, array, arg)) return 0;
    const uint8_t *call = caller->code + (uint8_t)plan;
    regs[call[3]] = PTAG_OBJECT | recv;
    regs[call[2]] = PTAG_OBJECT | callee;
    regs[call[1]] = ETAG_UNDEFINED;
    if (!second || !append_object(vm, cage, second, arg)) return 1;
    call = caller->code + (plan >> 8);
    regs[call[3]] = PTAG_OBJECT | right;
    regs[call[2]] = PTAG_OBJECT | callee;
    regs[call[1]] = ETAG_UNDEFINED;
    return 2;
}

#if defined(__unix__) || defined(__APPLE__)
/* @ref LLP 0032.002#2.1 — after a packed insertion, a repeated
 * assignment is redundant only when the live write PIC also succeeds.
 * No getter, setter or observable operation may run along this tail. */
IBEX_ALWAYS_INLINE int append_unchanged(
    VmState *vm, const FuncExecMeta *f, CallFrame *fp, const uint8_t *ip
) {
    if (*ip == OP_RET_UNDEF) return 1;
    uint8_t *cage = vm->cage_base;
    uint8_t target = f->code[1], src;
    uint32_t value;
    if (*ip == OP_LOAD_FALSE) {
        src = ip[1];
        value = SV_FALSE;
        ip += OP_LEN_LOAD_FALSE;
    } else if ((*ip == OP_GET_GLOBAL_BY_ID8 || *ip == OP_GET_GLOBAL_BY_ID) && ip[1] != target) {
        const uint8_t *read = ip + OP_LENGTHS[*ip];
        if ((*read != OP_GET_BY_ID8 && *read != OP_GET_BY_ID) || read[2] != ip[1]) return 0;
        uint32_t owner = init_object_slot(cage, vm->global_obj, f->ics + read[-1]);
        if (!owner) return 0;
        const uint8_t *member = own_inline_slot(cage + owner, f->ics + read[OP_LENGTHS[*read] - 1]);
        if (!member) return 0;
        memcpy(&value, member, 4);
        if ((value & STAG_MASK) != STAG_SMI) return 0;
        src = read[1];
        ip = read + OP_LENGTHS[*read];
    } else return 0;
    if (src == target || (*ip != OP_PUT_BY_ID8 && *ip != OP_PUT_BY_ID) ||
        ip[1] != target || ip[2] != src || ip[OP_LENGTHS[*ip]] != OP_RET_UNDEF ||
        fp->regs[target] != fp->this_val) return 0;
    uint8_t *obj = cage + (uint32_t)fp->this_val;
    const PicEntry *entry = f->ics[ip[OP_LENGTHS[*ip] - 1]].entries;
    uint64_t hdr;
    memcpy(&hdr, obj, 8);
    if (entry->shape_id != (uint32_t)(hdr >> 32)) ++entry;
    if ((uint16_t)hdr != CELL_OBJECT || (uint32_t)(hdr >> 32) != entry->shape_id ||
        (uint8_t)entry->kind_epoch != PIC_OWN_INLINE || entry->slot >= (uint16_t)(hdr >> 16)) return 0;
    uint32_t current;
    memcpy(&current, obj + OFF_OBJ_SLOTS + entry->slot * 4u, 4);
    return current == value;
}

/* Every real frame is already installed. An insertion miss resumes
 * after the last completed call. A completed return restores the
 * destination even when the caller uses it for the next receiver. */
static __attribute__((noinline)) const uint8_t *finish_append(
    VmState *vm, CallFrame *fp, const FuncExecMeta *f
) {
    CallFrame *outer = fp;
    fp->regs[f->code[1]] = fp->this_val;
    if (f->init_kind == RETURN_APPEND) {
        const FuncExecMeta *parent = append_parent(vm, vm->cage_base, fp, f);
        if (!parent) return f->code + OP_LEN_LOAD_THIS;
        vm->fp = ++fp;
        --vm->fuel_budget_left;
        f = parent;
        fp->regs[f->code[1]] = fp->this_val;
    }
    const uint8_t *ip = f->code + OP_LEN_LOAD_THIS;
    for (;;) {
        if (vm->fuel_budget_left <= 2u) return ip;
        uint32_t hits = append_calls(vm, fp, f, vm->fuel_budget_left);
        if (!hits) return ip;
        vm->fuel_budget_left -= hits * 2u;
        ip = append_resume(f->code, f->init_data, hits);
        if (!append_unchanged(vm, f, fp, ip)) return ip;
        fp->saved_regs[fp->dst_reg] = ETAG_UNDEFINED;
        ip = fp->saved_ip;
        vm->fp = --fp;
        f = vm->funcs + fp->fn_id;
        if (fp != outer) break;
    }
    return after_append(vm, fp, f, ip);
}
#endif
#endif
