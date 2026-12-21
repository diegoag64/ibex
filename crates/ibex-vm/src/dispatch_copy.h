/* @ref LLP 0004#enumerable-record-comparisons — register roles and
 * offsets are verified once. Recheck all runtime values at the call.
 * The first two operands are the source and destination registers.
 * A filter stores the receiver, method cache, test offset and count.
 * An extraction stores the result register, a flag and the string ID. */
enum { COPY_KEYS = 49, FILTER_KEYS = 50, RECORD_EQUAL = 51 };

typedef struct { uint32_t slot, packed; } CopiedKey;

IBEX_ALWAYS_INLINE int plain_native(const uint8_t *cage, uint64_t value, uint32_t id) {
    return interp_native_id(cage, value) == id && !rd_u32(cage + (uint32_t)value + OFF_NF_BOUND_CAP);
}

IBEX_ALWAYS_INLINE int own_predicate(
    const VmState *vm, const uint8_t *cage, uint64_t receiver, const Pic4 *ic
) {
    uint64_t method;
    return plain_native(cage, receiver, BID_OBJECT_PROTO_HAS_OWN) &&
        ibex_pic_get_obj_non_obj_ool(vm, cage, receiver, ic, &method) &&
        plain_native(cage, method, BID_FUNCTION_CALL);
}

static __attribute__((noinline)) const uint8_t *copy_keys(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *ip,
    const FuncExecMeta *f, uint64_t argument, uint32_t *budget
) {
    const uint8_t *op = f->loop_operands;
    int filter = f->init_kind == FILTER_KEYS;
    if (!f->code || f->code + (f->init_data >> 16) != ip || f->aot_fn || vm->gc_stress ||
        (!filter && vm->fast_array_valid_epoch != vm->proto_epoch)) return NULL;

    uint64_t dst = regs[op[1]];
    if (argument != regs[op[0]] || argument == dst ||
        (argument & PTAG_MASK) != PTAG_OBJECT || (dst & PTAG_MASK) != PTAG_OBJECT ||
        (uint32_t)dst < vm->nursery_start || (uint32_t)dst >= vm->nursery_ptr) return NULL;
    const uint8_t *src = cage + (uint32_t)argument;
    uint8_t *to = cage + (uint32_t)dst;
    uint32_t from_meta = rd_u32(src), to_meta = rd_u32(to);
    uint32_t shape = rd_u32(src + OFF_HDR_EXTRA);
    if ((uint8_t)from_meta != CELL_OBJECT || (to_meta & 0xffffu) != CELL_OBJECT || !shape ||
        rd_u32(to + OFF_HDR_EXTRA) != vm->empty_shape_id ||
        rd_u32(to + OFF_OBJ_PROTO) != vm->object_proto) return NULL;

    const ForInCacheEntry *keys = &vm->for_in_cache[shape & 255u];
    if (keys->shape_id != shape || keys->count > 16 || *budget <= keys->count) return NULL;
    uint32_t n = keys->count;
    // An ordinary walk would allocate a dense key array and at most
    // one 16-byte box per copied value. All must fit without a GC.
    if ((uint64_t)vm->nursery_ptr + 128u + 16u * n > vm->nursery_end) return NULL;
    uint32_t excluded[4], count = 0;
    if (filter) {
        if (op[6] > 4) return NULL;
        uint32_t proto = rd_u32(src + OFF_OBJ_PROTO);
        if (proto && (proto != vm->object_proto || vm->for_in_clean_epoch != vm->proto_epoch)) return NULL;
        if (!own_predicate(vm, cage, regs[op[2]], ics + op[3])) return NULL;
        const uint8_t *p = f->code + rd_u16(op + 4);
        while (count < op[6]) {
            uint32_t id;
            if (*p == OP_LOAD_STR8) id = p[2];
            else if (*p == OP_LOAD_STR16) id = rd_u16(p + 2);
            else if (*p == OP_LOAD_STR) id = rd_u32(p + 2);
            else return NULL;
            uint32_t s = vm->mod_strings[id];
            if (!s) return NULL;
            excluded[count++] = s;
            p += OP_LENGTHS[*p];
            p += OP_LENGTHS[*p];
        }
    } else if (op[3]) {
        uint32_t s = vm->mod_strings[rd_u16(op + 4)];
        if (!s) return NULL;
        excluded[count++] = s;
    }

    /* Every read is own data. No write can invalidate a later proof.
     * Resolve the entire transition chain before changing a slot. */
    CopiedKey writes[16];
    uint32_t nw = 0, final = vm->empty_shape_id;
    uint32_t extracted = SV_EMPTY;
    for (uint32_t i = 0; i < n; ++i) {
        uint32_t key = keys->keys[i];
        if ((key & STAG_MASK) != STAG_STRING) return NULL;
        key &= ~STAG_MASK;
        int skip = 0;
        for (uint32_t j = 0; j < count; ++j) {
            if (key == excluded[j]) { skip = 1; break; }
            if (rd_u32(cage + key + OFF_HDR_EXTRA) != rd_u32(cage + excluded[j] + OFF_HDR_EXTRA)) continue;
            if (!ibex_aot_diff_string(vm, cage, PTAG_STRING | key, PTAG_STRING | excluded[j], &skip))
                return NULL;
            if (skip) break;
        }
        if (skip && filter) continue;
        const ByValEntry *read = inline_by_val_lookup_2way(vm, cage, vm->by_val_get, shape, key);
        if (!read || (read->slot_kind >> 24) != PIC_OWN_INLINE) return NULL;
        uint32_t from = read->slot_kind & 0x00ffffffu;
        if (from >= (from_meta >> 16)) return NULL;
        uint32_t packed = rd_u32(src + OFF_OBJ_SLOTS + 4ul * from);
        if (packed == SV_EMPTY) return NULL;
        if (skip) { extracted = packed; continue; }
        const ByValEntry *add = inline_by_val_lookup_2way(vm, cage, vm->by_val_put, final, key);
        if (!add || (add->slot_kind >> 24) != PIC_ADD_INLINE || !add->new_shape_id) return NULL;
        uint32_t slot = add->slot_kind & 0x007fffffu;
        if (slot >= (to_meta >> 16)) return NULL;
        writes[nw++] = (CopiedKey){slot, packed};
        final = add->new_shape_id;
    }
    /* @ref LLP 0031.020#revised-ownership-boundary — an inline box
     * copied as raw bits no longer has a single owner. */
    if (nw) vm->record_box_floor = 0;
    for (uint32_t i = 0; i < nw; ++i)
        memcpy(to + OFF_OBJ_SLOTS + 4ul * writes[i].slot, &writes[i].packed, 4);
    memcpy(to + OFF_HDR_EXTRA, &final, 4);
    if (extracted != SV_EMPTY) regs[op[2]] = unpack_sv(cage, extracted);
    // Only the last for-in increment falls through.
    *budget -= filter && n ? n - 1u : n;
    return f->code + (uint16_t)f->init_data;
}

/* @ref LLP 0004#enumerable-record-comparisons — both successors of this
 * key walk immediately return constants. Enter at the resolved first
 * Object.keys call. Recheck the second one, the predicate and Object.is. */
static __attribute__((noinline)) const uint8_t *equal_records(
    VmState *vm, uint8_t *cage, const Pic4 *ics, const uint64_t *regs, const uint8_t *ip,
    const FuncExecMeta *f, uint64_t left, uint32_t *budget
) {
    const uint8_t *op = f->loop_operands;
    uint64_t right = regs[op[0]], same = regs[op[3]];
    if (f->aot_fn || !f->code || f->code + f->init_data != ip || vm->gc_stress ||
        (uint64_t)vm->nursery_ptr + 512u > vm->nursery_end ||
        (left & PTAG_MASK) != PTAG_OBJECT || (right & PTAG_MASK) != PTAG_OBJECT) return NULL;
    const uint8_t *a = cage + (uint32_t)left, *b = cage + (uint32_t)right;
    uint32_t ma = rd_u32(a), mb = rd_u32(b);
    if ((uint8_t)ma != CELL_OBJECT || (uint8_t)mb != CELL_OBJECT) return NULL;
    uint32_t sa = rd_u32(a + OFF_HDR_EXTRA), sb = rd_u32(b + OFF_HDR_EXTRA);
    const ForInCacheEntry *ka = &vm->for_in_cache[sa & 255u], *kb = &vm->for_in_cache[sb & 255u];
    if (!sa || !sb || ka->shape_id != sa || kb->shape_id != sb ||
        ka->count > 16u || kb->count > 16u || *budget <= ka->count) return NULL;
    uint64_t owner, keys;
    if (!ibex_aot_plain_field(cage, PTAG_OBJECT | vm->global_obj, ics + op[4], &owner) ||
        !inline_pic_get_obj(vm, cage, owner, ics + op[5], &keys) ||
        !plain_native(cage, keys, BID_OBJECT_KEYS)) return NULL;
    if (ka->count != kb->count) return ip + op[6];
    if (!own_predicate(vm, cage, regs[op[1]], ics + op[2]) ||
        !plain_native(cage, same, BID_OBJECT_IS)) return NULL;
    uint32_t i = 0;
    for (; i < ka->count; ++i) {
        uint32_t k = ka->keys[i];
        if ((k & STAG_MASK) != STAG_STRING) return NULL;
        k &= ~STAG_MASK;
        const ByValEntry *ax = inline_by_val_lookup_2way(vm, cage, vm->by_val_get, sa, k);
        const ByValEntry *bx = sa == sb ? ax : inline_by_val_lookup_2way(vm, cage, vm->by_val_get, sb, k);
        uint64_t x, y, equal;
        if (!ax || !bx || (ax->slot_kind >> 24) != PIC_OWN_INLINE || (bx->slot_kind >> 24) != PIC_OWN_INLINE ||
            !inline_by_val_get_read(cage, a, ma >> 16, ax, &x) ||
            !inline_by_val_get_read(cage, b, mb >> 16, bx, &y)) return NULL;
        if (inline_try_object_is(x, y, &equal)) {
            if (equal != ETAG_TRUE) break;
        } else {
            int matched;
            if ((x & PTAG_MASK) != PTAG_STRING || (y & PTAG_MASK) != PTAG_STRING ||
                !ibex_aot_diff_string(vm, cage, x, y, &matched)) return NULL;
            if (!matched) break;
        }
    }
    *budget -= i;
    return ip + (i == ka->count ? op[7] : op[6]);
}
