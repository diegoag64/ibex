/* @ref LLP 0032.002#2.1 — weak targets for checked forwarding prefixes. */
IBEX_ALWAYS_INLINE const FuncExecMeta *resolve_parent_call(
    VmState *vm, uint8_t *cage, const Pic4 *ic, const CallFrame *fp,
    uint32_t kind, uint32_t argc, ParentCall *parent
) {
    uint32_t owner = init_object_slot(cage, vm->global_obj, ic);
    if (!owner || cage[owner] != CELL_CLOSURE) return 0;
    uint32_t props;
    memcpy(&props, cage + owner + OFF_CL_PROPS, 4);
    if (!props) return 0;
    const uint8_t *link = own_inline_slot(cage + props, ic + 1);
    if (!link) return 0;
    uint32_t base;
    memcpy(&base, link, 4);
    if (!base || (base & STAG_MASK) != STAG_OBJECT) return 0;
    uint64_t hdr;
    memcpy(&hdr, cage + base, 8);
    uint32_t id = (uint32_t)(hdr >> 32);
    if ((uint8_t)hdr != CELL_CLOSURE || id >= vm->num_funcs) return 0;
    uint32_t module, proto;
    memcpy(&module, cage + base + OFF_CL_MOD_ID, 4);
    memcpy(&proto, cage + base + OFF_CL_PROTO, 4);
    if (module != vm->cur_module_id || proto != vm->function_proto) return 0;
    const FuncExecMeta *target = vm->funcs + id;
    if (target->init_kind != kind || target->num_params != argc || !target->code ||
        target->aot_fn || vm->jit_fns[id] || vm->jit_hotness[id] != 0xffffu ||
        (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) < target->num_regs) return 0;

    uint32_t synth = SYNTH_SHAPE_FUNCTION, slot;
    memcpy(&props, cage + base + OFF_CL_PROPS, 4);
    if (props) {
        memcpy(&synth, cage + props + 4, 4);
        synth |= 0x40000000u;
    }
    uint32_t native = init_proto_object(vm, cage, ic + 2, synth, &slot);
    if (!native) return 0;
    memcpy(&hdr, cage + native, 8);
    if ((uint8_t)hdr != CELL_NATIVE_FN || (hdr >> 32) != BID_FUNCTION_CALL) return 0;

#if defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
    if (vm->use_parent_links) {
        struct ParentLink *p = &vm->parent_links[(fp->fn_id * 0x9e3779b1u) >> 28];
        uint32_t global = vm->global_obj, storage, index = ic->entries[0].slot;
        uint16_t cap;
        memcpy(&cap, cage + global + 2, 2);
        memcpy(&storage, cage + global + OFF_OBJ_OVERFLOW, 4);
        if ((uint8_t)ic->entries[0].kind_epoch == PIC_OWN_OVERFLOW) index += ic->entries[0].aux_u32;
        // The global access just succeeded against this exact storage.
        uint32_t key = index < cap ? global + OFF_OBJ_SLOTS + index * 4u
                                  : storage + OFF_SVA_SLOTS + (index - cap) * 4u;
        uint32_t own, shape = 0;
        memcpy(&own, cage + owner + OFF_CL_PROPS, 4);
        if (props) memcpy(&shape, cage + props + 4, 4);
        *p = (struct ParentLink){
            vm->forward_proof_generation, vm->proto_epoch, vm->cur_module_id, fp->fn_id,
            owner, own, ic[1].entries[0].shape_id, (uint32_t)(link - cage),
            base, props, shape, slot, native, id, global, ic->entries[0].shape_id, storage, key
        };
    }
#endif
    *parent = (ParentCall){ owner, base, native, id };
    return target;
}

static __attribute__((noinline)) const FuncExecMeta *init_parent_call(
    VmState *vm, uint8_t *cage, const Pic4 *ic, const CallFrame *fp,
    uint32_t kind, uint32_t argc, ParentCall *parent
) {
#if defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
    // @ref LLP 0032.002#2.1 — generation protects the weak addresses.
    // The global, constructor's own slot and inherited call can all be
    // replaced while retaining their shapes, so always reread each value.
    struct ParentLink *p = &vm->parent_links[(fp->fn_id * 0x9e3779b1u) >> 28];
    if (vm->use_parent_links && p->generation == vm->forward_proof_generation &&
        p->epoch == vm->proto_epoch && p->module == vm->cur_module_id &&
        p->caller == fp->fn_id && p->global == vm->global_obj && p->id < vm->num_funcs) {
        uint32_t own, shape, base, proto, props, synth = 0, native;
        uint32_t owner, global_shape, storage;
        memcpy(&owner, cage + p->key, 4);
        memcpy(&global_shape, cage + p->global + 4, 4);
        memcpy(&storage, cage + p->global + OFF_OBJ_OVERFLOW, 4);
        memcpy(&own, cage + p->owner + OFF_CL_PROPS, 4);
        memcpy(&shape, cage + p->props + 4, 4);
        memcpy(&base, cage + p->parent_slot, 4);
        memcpy(&proto, cage + p->base + OFF_CL_PROTO, 4);
        memcpy(&props, cage + p->base + OFF_CL_PROPS, 4);
        if (p->base_props) memcpy(&synth, cage + p->base_props + 4, 4);
        memcpy(&native, cage + p->native_slot, 4);
        const FuncExecMeta *target = vm->funcs + p->id;
        if (global_shape == p->global_shape && storage == p->storage && owner == p->owner &&
            own == p->props && shape == p->own_shape && base == p->base &&
            proto == vm->function_proto && props == p->base_props && synth == p->base_shape &&
            native == p->native && target->init_kind == kind && target->num_params == argc &&
            target->code && !target->aot_fn && !vm->jit_fns[p->id] &&
            vm->jit_hotness[p->id] == 0xffffu &&
            (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) >= target->num_regs) {
            *parent = (ParentCall){ owner, base, native, p->id };
            return target;
        }
    }
#endif
    return resolve_parent_call(vm, cage, ic, fp, kind, argc, parent);
}

/* @ref LLP 0032.002#2.4 — ARM64 uses the same verified wrapper for single pushes. */
#if defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
#define IBEX_APPEND_WRAPPER_KIND FIELD_PUSH
#elif defined(__x86_64__)
#define IBEX_APPEND_WRAPPER_KIND APPEND_WRAPPER
#endif

#ifdef IBEX_APPEND_WRAPPER_KIND
IBEX_ALWAYS_INLINE const FuncExecMeta *append_target(
    VmState *vm, uint8_t *cage, const FuncExecMeta *caller, uint64_t *base,
    uint32_t *path, uint32_t *method
) {
    /* Consecutive caches for the global, one to four links and call. */
    uint32_t first = (uint8_t)(caller->init_data >> 16);
    const Pic4 *ic = caller->ics;
    path[0] = init_object_slot(cage, vm->global_obj, ic);
    if (!path[0]) return NULL;
    for (uint32_t i = 1; i < first - 1; ++i) {
        path[i] = mixed_property(cage, path[i - 1], ic + i);
        if (!path[i]) return NULL;
    }
    uint32_t closure = path[first - 2];
    if (cage[closure] != CELL_CLOSURE) return NULL;
    uint32_t id, module, props, proto, slot;
    memcpy(&id, cage + closure + 4, 4);
    memcpy(&module, cage + closure + OFF_CL_MOD_ID, 4);
    memcpy(&props, cage + closure + OFF_CL_PROPS, 4);
    memcpy(&proto, cage + closure + OFF_CL_PROTO, 4);
    if (props || module != vm->cur_module_id || id >= vm->num_funcs || proto != vm->function_proto)
        return NULL;
    const FuncExecMeta *f = vm->funcs + id;
    if (f->init_kind != APPEND_CALLS || !f->code || f->aot_fn || vm->jit_fns[id] ||
        vm->jit_hotness[id] != 0xffffu ||
        vm->reg_stack_end - base < f->num_regs) return NULL;
    uint32_t native = init_proto_object(vm, cage, ic + first - 1, SYNTH_SHAPE_FUNCTION, &slot);
    if (!native) return NULL;
    uint64_t hdr;
    memcpy(&hdr, cage + native, 8);
    if ((uint8_t)hdr != CELL_NATIVE_FN || (hdr >> 32) != BID_FUNCTION_CALL) return NULL;

    *method = native;
    return f;
}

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

/* The epoch guards the lookup, not the contents of the holder's live slot. */
IBEX_ALWAYS_INLINE uint32_t append_method(
    const VmState *vm, const uint8_t *cage, uint32_t receiver, const Pic4 *ic
) {
    uint64_t hdr;
    memcpy(&hdr, cage + receiver, 8);
    const PicEntry *e = ic->entries;
    if ((uint8_t)hdr != CELL_OBJECT || (uint32_t)(hdr >> 32) != e->shape_id ||
        e->kind_epoch != ((vm->proto_epoch << 8) | PIC_PROTO_INLINE)) return 0;
    uint32_t value;
    memcpy(&value, cage + e->aux_u32 + OFF_OBJ_SLOTS + e->slot * 4u, 4);
    return (value & STAG_MASK) == STAG_OBJECT ? value : 0;
}

/* @ref LLP 0032.002#2.4 — the two call sites have the same key.
 * A matching shape gives the same prototype lookup before either push.
 * The two own field values can differ even when their layouts agree. */
IBEX_ALWAYS_INLINE uint32_t append_link(
    const uint8_t *cage, uint32_t off, uint32_t shape, uint32_t slot
) {
    uint64_t hdr;
    memcpy(&hdr, cage + off, 8);
    if ((uint8_t)hdr != CELL_OBJECT || (uint32_t)(hdr >> 32) != shape ||
        slot >= (uint16_t)(hdr >> 16)) return 0;
    uint32_t value;
    memcpy(&value, cage + off + OFF_OBJ_SLOTS + slot * 4u, 4);
    return (value & STAG_MASK) == STAG_OBJECT ? value : 0;
}

#endif

#ifdef __x86_64__
/* @ref LLP 0007.019#2.2 — commit one write at a time in the real
 * parent frame. A miss always points at the first uncommitted operation.
 * init_super_prefix checked that this ordinary receiver is in the nursery. */
IBEX_ALWAYS_INLINE int parent_store(
    VmState *vm, uint8_t *obj, uint32_t *shape, const Pic4 *ic, uint32_t value, uint8_t *saved
) {
    const PicEntry *e = ic->entries;
    if (e->shape_id != *shape) ++e;
    if (e->shape_id != *shape || e->slot >= 12) return 0;
    if (e->kind_epoch == ((vm->proto_epoch << 8) | PIC_ADD_INLINE)) {
        *shape = e->aux_u32;
        memcpy(obj + 4, shape, 4);
    } else if ((uint8_t)e->kind_epoch != PIC_OWN_INLINE) return 0;
    *saved = (uint8_t)e->slot;
    memcpy(obj + OFF_OBJ_SLOTS + e->slot * 4u, &value, 4);
    return 1;
}

static __attribute__((noinline)) int write_parent_fields(
    VmState *vm, uint8_t *cage, const FuncExecMeta *f, uint64_t *regs, uint8_t *obj,
    const uint8_t **pc, uint32_t *shape, uint8_t *slots
) {
    const uint8_t *ip = *pc;
    const Pic4 *ic = f->ics + 3;
    for (uint32_t i = (uint8_t)(f->init_data >> 8); i; --i, ++ic, ip += OP_LENGTHS[*ip]) {
        uint64_t arg = regs[ip[2]];
        if ((arg & PTAG_MASK) != PTAG_OBJECT ||
            !parent_store(vm, obj, shape, ic, (uint32_t)arg, slots++)) goto miss;
    }
    uint32_t value;
    if (*ip == OP_LOAD_FALSE) {
        regs[ip[1]] = ETAG_FALSE;
        value = SV_FALSE;
        ip += OP_LEN_LOAD_FALSE;
    } else {
        uint32_t owner = init_object_slot(cage, vm->global_obj, ic);
        if (!owner) goto miss;
        const uint8_t *slot = own_inline_slot(cage + owner, ic + 1);
        if (!slot) goto miss;
        memcpy(&value, slot, 4);
        if ((value & STAG_MASK) != STAG_SMI) goto miss;
        regs[ip[1]] = PTAG_OBJECT | owner;
        ip += OP_LENGTHS[*ip];
        regs[ip[1]] = unpack_sv(cage, value);
        ip += OP_LENGTHS[*ip];
        ic += 2;
    }
    if (!parent_store(vm, obj, shape, ic, value, slots)) goto miss;
    ip += OP_LENGTHS[*ip];
    *pc = ip;
    return 1;
miss:
    *pc = ip;
    return 0;
}
#endif

#if defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
IBEX_ALWAYS_INLINE uint32_t terminal_method(VmState *vm, const FuncExecMeta *f,
                                            const uint8_t *ip, uint32_t *owner) {
    if (*ip != OP_GET_GLOBAL_BY_ID8 && *ip != OP_GET_GLOBAL_BY_ID) return 0;
    const uint8_t *read = ip + OP_LENGTHS[*ip];
    if ((*read != OP_GET_BY_ID8 && *read != OP_GET_BY_ID) || read[2] != ip[1]) return 0;
    *owner = init_object_slot(vm->cage_base, vm->global_obj, f->ics + read[-1]);
    if (!*owner) return 0;
    const uint8_t *next = read + OP_LENGTHS[*read];
    return append_method(vm, vm->cage_base, *owner, f->ics + next[-1]);
}

IBEX_ALWAYS_INLINE const uint8_t *after_append(VmState *vm, CallFrame *fp,
                                               const FuncExecMeta *f, const uint8_t *ip) {
    uint32_t owner, method = terminal_method(vm, f, ip, &owner);
    if (!method) return ip;
    const uint8_t *read = ip + OP_LENGTHS[*ip];
    fp->regs[ip[1]] = PTAG_OBJECT | owner;
    fp->regs[read[1]] = PTAG_OBJECT | method;
    return read + OP_LENGTHS[*read];
}

/* Only the function index is a compilation hint. Recheck the live
 * closure, module, entry eligibility and frame at each invocation. */
static uint32_t parent_terminal_id(VmState *vm, const FuncExecMeta *a, uint8_t len) {
    uint32_t owner, id;
    uint32_t method = terminal_method(vm, a, a->code + OP_LEN_LOAD_THIS + len, &owner);
    if (!method || vm->cage_base[method] != CELL_CLOSURE) return UINT32_MAX;
    memcpy(&id, vm->cage_base + method + 4, 4);
    return id;
}

/* @ref LLP 0032.002#2.1 — admit only a complete noncollecting path.
 * Both arrays are checked before either changes. An alias, a growth
 * or a changed method still has the full second frame available. */
typedef struct { uint8_t *array; uint32_t storage, len; } PendingAppend;

IBEX_ALWAYS_INLINE int reserve_parent_append(VmState *vm, uint8_t *cage, uint32_t off,
                                             PendingAppend *pending) {
    if (!off) return 0;
    uint8_t *arr = cage + off;
    uint64_t h;
    memcpy(&h, arr, 8);
    if ((uint8_t)h != CELL_ARRAY || (uint16_t)(h >> 16) != 1 ||
        (h & (FLAG_ARRAY_HAS_INDEX_PROPS | FLAG_FROZEN | FLAG_NON_EXTENSIBLE))) return 0;
    uint32_t proto, storage, props, cap, len = h >> 32;
    memcpy(&proto, arr + 8, 4);
    memcpy(&storage, arr + 12, 4);
    memcpy(&props, arr + 16, 4);
    if (props || proto != vm->array_proto || !storage) return 0;
    memcpy(&cap, cage + storage + 4, 4);
    if (len >= cap) return 0;
    *pending = (PendingAppend){arr, storage, len};
    return 1;
}

IBEX_ALWAYS_INLINE void commit_parent_append(VmState *vm, uint8_t *cage, PendingAppend entry,
                                            uint32_t value) {
    uint8_t *storage = cage + entry.storage;
    uint32_t next = entry.len + 1;
    memcpy(storage + OFF_SVA_SLOTS + (size_t)entry.len * 4, &value, 4);
    check_write_barrier(vm, cage, entry.storage, value);
    memcpy(storage + OFF_SVA_LEN, &next, 4);
    memcpy(entry.array + 4, &next, 4);
}

/* @ref LLP 0032.002#2.1 — the final assignment in the second method
 * may repeat the parent's last own write. Compare both names and the
 * source expression. Both bodies are in the same module. */
static int repeated_parent_write(const uint8_t *put, const uint8_t *ip, uint8_t target) {
    uint8_t source;
    if (*ip == OP_RET_UNDEF) return 1;
    if (*ip != *put) return 0;
    if (*ip == OP_LOAD_FALSE) {
        source = ip[1];
    } else {
        if ((*ip != OP_GET_GLOBAL_BY_ID8 && *ip != OP_GET_GLOBAL_BY_ID) || ip[1] == target ||
            memcmp(ip + 2, put + 2, OP_LENGTHS[*ip] - 3)) return 0;
        uint8_t global = ip[1];
        put += OP_LENGTHS[*put];
        ip += OP_LENGTHS[*ip];
        if (*ip != *put || (*ip != OP_GET_BY_ID8 && *ip != OP_GET_BY_ID) || ip[2] != global ||
            memcmp(ip + 3, put + 3, OP_LENGTHS[*ip] - 4)) return 0;
        source = ip[1];
    }
    ip += OP_LENGTHS[*ip];
    put += OP_LENGTHS[*put];
    return source != target && *ip == *put && (*ip == OP_PUT_BY_ID8 || *ip == OP_PUT_BY_ID) &&
        ip[1] == target && ip[2] == source && !memcmp(ip + 3, put + 3, OP_LENGTHS[*ip] - 4) &&
        ip[OP_LENGTHS[*ip]] == OP_RET_UNDEF;
}

/* The high two bytes of lens hold one-based slot numbers. They carry
 * no moving pointers and share the exact same shape and caller guard. */
static uint32_t parent_append_slots(uint32_t shape, const FuncExecMeta *b, const uint8_t *last) {
    if (b->init_kind != APPEND_CALLS && b->init_kind != RETURN_APPEND) return 0;
    uint32_t count = (uint16_t)b->init_data > 255 ? 2 : 1;
    const Pic4 *ic = b->ics + (uint8_t)(b->init_data >> 16);
    uint32_t pc = (uint8_t)(b->init_data >> (8 * (count - 1)));
    if (!repeated_parent_write(last, b->code + pc + OP_LEN_CALL_THIS1, b->code[1])) return 0;
    uint32_t slots = 0;
    for (uint32_t i = 0; i < count; ++i) {
        const PicEntry *e = ic[2 * i].entries;
        if (e->shape_id != shape) ++e;
        if (e->shape_id != shape || (uint8_t)e->kind_epoch != PIC_OWN_INLINE || e->slot >= 12)
            return 0;
        slots |= (e->slot + 1u) << (16 + 8 * i);
    }
    return slots;
}

IBEX_ALWAYS_INLINE int reserve_parent_pair(VmState *vm, uint32_t value, uint32_t slots,
                                            const Pic4 *ic, PendingAppend *pending) {
    const AppendPath *p = &vm->append_path;
    uint32_t right = slots >> 8;
    uint8_t *cage = vm->cage_base;
    uint8_t *fields = cage + value + OFF_OBJ_SLOTS;
    uint32_t first, second = 0;
    memcpy(&first, fields + ((uint8_t)slots - 1) * 4, 4);
    if (right) memcpy(&second, fields + (right - 1) * 4, 4);
    if (!first || ((first | second) & STAG_MASK) ||
        append_method(vm, cage, first, ic + 1) != p->callee) return 0;
    uint32_t a = append_link(cage, first, p->shape, p->field);
    uint32_t c = second ? append_link(cage, second, p->shape, p->field) : 0;
    if (!a || (right && !c)) return 0;
    uint32_t left_array = append_link(cage, a, p->owner_shape, p->array);
    uint32_t right_array = c ? append_link(cage, c, p->owner_shape, p->array) : 0;
    if (!reserve_parent_append(vm, cage, left_array, pending)) return 0;
    return !right || (reserve_parent_append(vm, cage, right_array, pending + 1) &&
                      pending[0].storage != pending[1].storage);
}

static uint32_t forwarding_slots(const FuncExecMeta *f, uint32_t shape, const FuncExecMeta *target) {
    const uint8_t *last = f->code + (uint8_t)f->init_data;
    for (uint32_t i = (uint8_t)(f->init_data >> 8); i; --i) last += OP_LENGTHS[*last];
    return parent_append_slots(shape, target, last);
}

/* @ref LLP 0032.002#2.1 — freeze only the callee index and the two
 * receiver slots. The generated entry must resolve this path again. */
static uint64_t parent_head(VmState *vm, const FuncExecMeta *f, const FuncExecMeta *b,
                            uint32_t shape, uint64_t *end) {
    if (b->init_kind != RETURN_APPEND) return 0;
    uint32_t path[5], native;
    const FuncExecMeta *target = append_target(vm, vm->cage_base, b, end, path, &native);
    if (!target || target->init_data <= 255) return 0;
    uint32_t slots = forwarding_slots(f, shape, target);
    return ((uint64_t)slots << 16) | (uint32_t)(target - vm->funcs);
}

/* @ref LLP 0032.002#2.1 — a verified forwarding body can prepend
 * another pair. The dynamic lookup and all capacity checks still
 * precede the first insertion. No intermediate frame can escape. */
static __attribute__((noinline)) int forwarded_parent_append(
    VmState *vm, const FuncExecMeta *f, const FuncExecMeta *b, uint64_t *end,
    uint32_t value, PendingAppend *tail
) {
    uint32_t path[5], native;
    uint8_t *cage = vm->cage_base;
    const FuncExecMeta *target = append_target(vm, cage, b, end, path, &native);
    if (!target || target->init_data <= 255 ||
        vm->reg_stack_end - end < target->num_regs + vm->append_path.regs) return 0;
    uint32_t shape;
    memcpy(&shape, cage + value + 4, 4);
    uint32_t slots = forwarding_slots(f, shape, target);
    PendingAppend head[2];
    if (!slots || !reserve_parent_pair(vm, value, slots >> 16, target->ics, head)) return 0;
    if (head[0].storage == tail[0].storage || head[1].storage == tail[0].storage ||
        head[0].storage == tail[1].storage || head[1].storage == tail[1].storage) return 0;
    commit_parent_append(vm, cage, head[0], value);
    commit_parent_append(vm, cage, head[1], value);
    return 1;
}

static int parent_append(VmState *vm, CallFrame *fp, const FuncExecMeta *f, const FuncExecMeta *b,
                         uint32_t slots, uint64_t *end) {
    const AppendPath *p = &vm->append_path;
    uint32_t right = slots >> 8, ticks = right ? 6 : 4;
    if (vm->fuel_budget_left <= ticks || vm->frames_end - fp < 5 ||
        !p->callee || vm->cur_module_id != p->module || p->epoch != vm->proto_epoch ||
        vm->array_push_clean_epoch != p->epoch || vm->reg_stack_end - end < p->regs ||
        vm->funcs[p->outer].aot_fn || vm->funcs[p->inner].aot_fn) return 0;
    uint8_t *cage = vm->cage_base;
    uint32_t live, native, value = (uint32_t)fp->this_val;
    memcpy(&live, cage + p->method_slot, 4);
    memcpy(&native, cage + p->push_slot, 4);
    if (live != p->method || native != p->push) return 0;
    PendingAppend tail[2];
    const Pic4 *ic = b->ics + (uint8_t)(b->init_data >> 16);
    if (!reserve_parent_pair(vm, value, slots, ic, tail)) return 0;
    if (b->init_kind == RETURN_APPEND) {
        ticks += 5;
        if (!right || vm->fuel_budget_left <= ticks || vm->frames_end - fp < 6 ||
            !forwarded_parent_append(vm, f, b, end, value, tail)) return 0;
    }
    commit_parent_append(vm, cage, tail[0], value);
    if (right) commit_parent_append(vm, cage, tail[1], value);
    vm->fuel_budget_left -= ticks;
    return 1;
}

/* @ref LLP 0032.002#2.1 — retain only the slot and register numbers
 * of a completed prefix, together with the input and final shapes. */
static __attribute__((noinline)) void remember_parent_fields(
    struct ParentMethods *p, const FuncExecMeta *f, const uint8_t *slots, const FuncExecMeta *b
) {
    const uint8_t *ip = f->code + (uint8_t)f->init_data;
    memcpy(p->slots, slots, 1 + (uint8_t)(f->init_data >> 8));
    for (uint32_t i = 0; i < (uint8_t)(f->init_data >> 8); ++i, ip += OP_LENGTHS[*ip])
        p->sources[i] = ip[2];
    if (f->init_data & (1u << 21)) p->lens |= parent_append_slots(p->shape, b, ip);
    if (*ip != OP_LOAD_FALSE) {
        p->owner = ip[1];
        ip += OP_LENGTHS[*ip];
    }
    p->value = ip[1];
    ip += OP_LENGTHS[*ip];
    ip += OP_LENGTHS[*ip];
    if (ip - f->code <= UINT8_MAX) p->call_pc = (uint8_t)(ip - f->code);
}

/* No field is exposed before the last check. Both live data reads
 * must be independent of the receiver. Inputs can alias the final
 * register destinations, so gather them before restoring those registers. */
IBEX_ALWAYS_INLINE int cached_parent_fields(
    VmState *vm, uint8_t *cage, const FuncExecMeta *f, const CallFrame *fp, uint8_t *obj,
    const struct ParentMethods *p
) {
    uint32_t n = (uint8_t)(f->init_data >> 8);
    uint64_t *regs = fp->regs;
    uint64_t first = regs[p->sources[0]], second = first;
    if ((first & PTAG_MASK) != PTAG_OBJECT) return 0;
    if (n == 2) {
        second = regs[p->sources[1]];
        if ((second & PTAG_MASK) != PTAG_OBJECT) return 0;
    }
    uint32_t value;
    if (f->init_data & (1u << 19)) {
        const Pic4 *ic = f->ics + 3 + n;
        uint32_t owner = init_object_slot(cage, vm->global_obj, ic);
        if (!owner || cage + vm->global_obj == obj || cage + owner == obj) return 0;
        const uint8_t *slot = own_inline_slot(cage + owner, ic + 1);
        if (!slot) return 0;
        memcpy(&value, slot, 4);
        if ((value & STAG_MASK) != STAG_SMI) return 0;
        regs[p->owner] = PTAG_OBJECT | owner;
        regs[p->value] = unpack_sv(cage, value);
    } else {
        value = SV_FALSE;
        regs[p->value] = ETAG_FALSE;
    }
    memcpy(obj + OFF_OBJ_SLOTS + p->slots[0] * 4u, &first, 4);
    if (n == 2) memcpy(obj + OFF_OBJ_SLOTS + p->slots[1] * 4u, &second, 4);
    memcpy(obj + OFF_OBJ_SLOTS + p->slots[n] * 4u, &value, 4);
    memcpy(obj + 4, &p->shape, 4);
    return 1;
}

/* @ref LLP 0032.002#2.1 — keep the entire caller chain live for the
 * compiled call. On success each verified RetUndef simply discards
 * the result and the enclosing constructor returns its receiver. */
IBEX_ALWAYS_INLINE int prepare_terminal(VmState *vm, CallFrame *fp, const uint8_t *ip) {
    if (*ip != OP_CALL_THIS1 || fp - vm->entry_fp != 2 || !vm->jit_fns ||
        !(vm->funcs[fp[-1].fn_id].init_data & (1u << 17)) ||
        vm->jit_depth >= IBEX_AOT_MAX_DEPTH || vm->fuel_budget_left <= 1u ||
        fp + 1 >= vm->frames_end || ip[OP_LEN_CALL_THIS1] != OP_RET_UNDEF ||
        *fp->saved_ip != OP_RET_UNDEF || *fp[-1].saved_ip != OP_RET_UNDEF ||
        (int32_t)fp->mod_id < 0 || (int32_t)fp[-1].mod_id < 0 ||
        (int32_t)fp[-2].mod_id >= 0 || vm->funcs[fp[-2].fn_id].flags) return 0;
    uint64_t *regs = fp->regs;
    uint64_t closure = regs[ip[2]], hdr;
    if ((closure & PTAG_MASK) != PTAG_OBJECT) return 0;
    uint8_t *obj = vm->cage_base + (uint32_t)closure;
    memcpy(&hdr, obj, 8);
    if ((uint8_t)hdr != CELL_CLOSURE) return 0;
    uint32_t id = (uint32_t)(hdr >> 32), module;
    memcpy(&module, obj + OFF_CL_MOD_ID, 4);
    if (module != vm->cur_module_id || id >= vm->num_funcs || !vm->jit_fns[id]) return 0;
    const FuncExecMeta *target = vm->funcs + id;
    uint64_t *next = regs + fp->num_regs;
    if (!target->code || target->flags || target->aot_fn || !target->num_regs ||
        vm->reg_stack_end - next < target->num_regs) return 0;
    next[0] = regs[ip[4]];
    fill_undef_regs(next, 1, target->num_regs);
    fp[1] = (CallFrame){ .saved_ip = ip + OP_LEN_CALL_THIS1, .saved_regs = regs,
        .saved_ics = vm->funcs[fp->fn_id].ics, .regs = next, .closure = closure,
        .this_val = regs[ip[3]], .fn_id = id, .num_regs = target->num_regs,
        .dst_reg = ip[1], .call_len = OP_LEN_CALL_THIS1, .argc = 1, .mod_id = module };
    return 1;
}

// A generated frame and an ordinary frame share every return and exit.
int ibex_parent_terminal(VmState *vm, CallFrame *fp, const uint8_t *ip,
                         int32_t *status, int prepared) {
    // The verified methods both returned undefined. Only the outer
    // constructor can still observe a destination or return value.
    if (prepared == 2) {
        fp->regs[fp[1].dst_reg] = ETAG_UNDEFINED;
        vm->cur_ip = ip;
        vm->return_val = fp->this_val;
        *status = DISPATCH_OK;
        return 1;
    }
    if (!prepared && !prepare_terminal(vm, fp, ip)) return 0;
    uint64_t *regs = fp->regs;
    uint32_t id = fp[1].fn_id;
    const FuncExecMeta *target = vm->funcs + id;
    uint32_t budget = vm->fuel_budget_left;
    uint64_t result = ETAG_UNDEFINED;
    *status = ibex_dispatch_call_jit(vm, fp + 1, target->code, vm->jit_fns[id], &budget, &result);
    if (*status == DISPATCH_BUDGET) return 1;
    vm->fp = fp;
    if (*status != DISPATCH_OK) {
        vm->cur_ip = ip;
        return 1;
    }
    regs[ip[1]] = result;
    fp->saved_regs[fp->dst_reg] = ETAG_UNDEFINED;
    fp[-1].saved_regs[fp[-1].dst_reg] = ETAG_UNDEFINED;
    vm->fp = vm->entry_fp;
    vm->cur_ip = fp[-1].saved_ip;
    vm->return_val = vm->fp->this_val;
    return 1;
}
#endif
