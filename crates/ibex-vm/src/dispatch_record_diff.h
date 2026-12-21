#ifndef IBEX_AOT_RECORD_DIFF
#define IBEX_AOT_RECORD_DIFF

/* @ref LLP 0004#enumerable-record-comparisons — no callback or allocation inside the scan. */
static int ibex_aot_plain_field(const uint8_t *cage, uint64_t parent, const Pic4 *field, uint64_t *out) {
    if (!field) { *out = parent; return 1; }
    if ((parent & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *obj = cage + (uint32_t)parent;
    if (obj[0] != CELL_OBJECT || !rd_u32(obj + OFF_HDR_EXTRA)) return 0;
    return inline_pic_get_own_props(cage, (uint32_t)parent, field, out);
}

static int ibex_aot_diff_string(VmState *vm, uint8_t *cage, uint64_t a, uint64_t b, int *equal) {
    if (a == b) { *equal = 1; return 1; }
    const uint8_t *sa = cage + (uint32_t)a, *sb = cage + (uint32_t)b, *da, *db;
    uint32_t la, lb, ba, bb;
    if (!str_raw_view(vm, cage, sa, rd_u32(sa), &da, &la, &ba) ||
        !str_raw_view(vm, cage, sb, rd_u32(sb), &db, &lb, &bb)) return 0;
    *equal = inline_str_strict_eq(vm, cage, a, b);
    return 1;
}

static int ibex_aot_record_differences(
    VmState *vm, uint8_t *cage, const Pic4 *global, const Pic4 *method_ic, uint16_t atom,
    uint64_t a, const Pic4 *left_ic, uint64_t b, const Pic4 *right_ic, uint32_t skipped_string,
    int has_skip, uint32_t fused_edges, uint64_t *accumulator, uint32_t *budget, const uint64_t *first
) {
    /* Allow the two small ordinary Object.keys allocations to have succeeded
       without taking a safepoint. Refuse cold caches, GC stress and low fuel. */
    if (vm->gc_stress || *accumulator >= FIRST_TAG_BITS || (has_skip && !skipped_string) ||
        vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < 512u) return 0;
    /* An interpreter caller has already evaluated the first argument.
       A getter could have changed the field or the global method. Require
       its value to match the data slot used in the two later walks. */
    uint64_t receiver, callee, left, right;
    if (!ibex_aot_plain_field(cage, PTAG_OBJECT | vm->global_obj, global, &receiver) ||
        ibex_aot_compact_get_by_id(vm, cage, receiver, atom, method_ic, &callee) != 1 ||
        (callee & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *fn = cage + (uint32_t)callee;
    if (fn[0] != CELL_NATIVE_FN || rd_u32(fn + OFF_NF_BOUND_CAP) || rd_u32(fn + OFF_HDR_EXTRA) != BID_OBJECT_KEYS ||
        !ibex_aot_plain_field(cage, a, left_ic, &left) || !ibex_aot_plain_field(cage, b, right_ic, &right) ||
        (first && left != *first) || (left & PTAG_MASK) != PTAG_OBJECT || (right & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *pa = cage + (uint32_t)left, *pb = cage + (uint32_t)right;
    uint32_t ma = rd_u32(pa), mb = rd_u32(pb), shape = rd_u32(pa + OFF_HDR_EXTRA);
    if ((uint8_t)ma != CELL_OBJECT || (uint8_t)mb != CELL_OBJECT || !shape || shape != rd_u32(pb + OFF_HDR_EXTRA)) return 0;
    const ForInCacheEntry *keys = &vm->for_in_cache[shape & 255u];
    if (keys->shape_id != shape || keys->count > 16u) return 0;
    uint32_t count = keys->count, cost = count ? 2u * count - fused_edges : 0u;
    if (*budget <= cost) return 0;
    double total = u64_to_f64(*accumulator);
    for (uint32_t i = 0; i < count; ++i) {
        uint32_t sv = keys->keys[i], ptr = sv & ~7u;
        if ((sv & 7u) != STAG_STRING) return 0;
        int equal;
        if (has_skip) {
            if (!ibex_aot_diff_string(vm, cage, PTAG_STRING | ptr, PTAG_STRING | skipped_string, &equal)) return 0;
            if (equal) continue;
        }
        const ByValEntry *slot = inline_by_val_lookup_2way(vm, cage, vm->by_val_get, shape, ptr);
        uint64_t x, y;
        if (!slot || (slot->slot_kind >> 24) != PIC_OWN_INLINE ||
            !inline_by_val_get_read(cage, pa, ma >> 16, slot, &x) ||
            !inline_by_val_get_read(cage, pb, mb >> 16, slot, &y)) return 0;
        if (x < FIRST_TAG_BITS && y < FIRST_TAG_BITS) equal = u64_to_f64(x) == u64_to_f64(y);
        else if (x == y) equal = 1;
        else if ((x & PTAG_MASK) == PTAG_STRING && (y & PTAG_MASK) == PTAG_STRING) {
            if (!ibex_aot_diff_string(vm, cage, x, y, &equal)) return 0;
        } else if ((x & PTAG_MASK) == PTAG_BIGINT && (y & PTAG_MASK) == PTAG_BIGINT) return 0;
        else equal = 0;
        if (!equal) total += 1.0;
    }
    *accumulator = f64_to_u64(total);
    *budget -= cost;
    return 1;
}
#endif
