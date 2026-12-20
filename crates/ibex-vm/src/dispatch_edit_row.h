/* @ref LLP 0004#byte-edit-distance-rows — guard every input before writing the row. */
#ifndef IBEX_AOT_EDIT_ROW
#define IBEX_AOT_EDIT_ROW
static inline uint32_t ibex_aot_edit_row(
    VmState *vm, uint8_t *cage, const Pic4 *global, const Pic4 *method,
    uint64_t matrix, uint64_t query, uint64_t letter, uint64_t column, uint64_t limit,
    uint64_t previous, uint64_t current, uint64_t *minimum, uint32_t budget, int replay_last
) {
    if (vm->gc_stress || budget < 2u ||
        column >= FIRST_TAG_BITS || limit >= FIRST_TAG_BITS || previous >= FIRST_TAG_BITS ||
        current >= FIRST_TAG_BITS || *minimum >= FIRST_TAG_BITS ||
        (matrix & PTAG_MASK) != PTAG_OBJECT || (query & PTAG_MASK) != PTAG_STRING ||
        (letter & PTAG_MASK) != PTAG_STRING) return 0;
    double j = u64_to_f64(column), bound = u64_to_f64(limit);
    double prev_offset = u64_to_f64(previous), row_offset = u64_to_f64(current);
    if (!(j >= 0 && j < bound && bound <= 2147483647.0 &&
          prev_offset >= 0 && prev_offset <= 2147483647.0 &&
          row_offset >= 0 && row_offset <= 2147483647.0)) return 0;
    uint32_t first = (uint32_t)j, end = (uint32_t)bound;
    uint32_t above = (uint32_t)prev_offset, row = (uint32_t)row_offset;
    if (first != j || end != bound || above != prev_offset || row != row_offset) return 0;

    const uint8_t *letter_cell = cage + (uint32_t)letter, *query_cell = cage + (uint32_t)query;
    uint32_t letter_meta = rd_u32(letter_cell), query_meta = rd_u32(query_cell);
    const uint8_t *letter_data, *query_data;
    uint32_t units, bytes;
    if (((query_meta | letter_meta) & FLAG_TWO_BYTE) ||
        !str_raw_view(vm, cage, letter_cell, letter_meta, &letter_data, &units, &bytes) || units != 1u ||
        !str_raw_view(vm, cage, query_cell, query_meta, &query_data, &units, &bytes) || end > units) return 0;

    uint64_t receiver, fn;
    if (!inline_pic_get_own_props(cage, vm->global_obj, global, &receiver) ||
        (receiver & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)receiver] != CELL_OBJECT ||
        !rd_u32(cage + (uint32_t)receiver + OFF_HDR_EXTRA) ||
        !inline_pic_get_own_props(cage, (uint32_t)receiver, method, &fn) ||
        (fn & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)fn] != CELL_NATIVE_FN ||
        rd_u32(cage + (uint32_t)fn + OFF_HDR_EXTRA) != BID_MATH_MIN) return 0;

    const uint8_t *view = cage + (uint32_t)matrix;
    uint32_t meta = rd_u32(view);
    if ((uint8_t)meta != CELL_TYPED_ARRAY || (meta >> 16) != 0u ||
        (meta & (FLAG_FROZEN | FLAG_TA_AUTO_LEN))) return 0;
    uint32_t buffer = rd_u32(view + 8);
    if (!buffer || (rd_u32(cage + buffer) & (255u | FLAG_AB_SHARED | FLAG_AB_RESIZABLE)) != CELL_ARRAY_BUFFER ||
        rd_u32(cage + buffer + 16) != rd_u32(view + 24)) return 0;
    uint8_t *data;
    uint32_t capacity, length = rd_u32(view + OFF_HDR_EXTRA);
    if (!ept_resolve_typed_array_rw(vm, view, &data, &capacity)) return 0;
    if (length > capacity) length = capacity;
    if (above >= length || row >= length || end >= length - above || end >= length - row) return 0;

    uint32_t count = end - first;
    if (count > budget) count = budget;
    if (replay_last) {
        // Reserve an allocation-free column for the interpreter. It fills
        // the scratch registers before any poll or exception is possible.
        if (count > 256u) count = 256u;
        for (uint32_t i = 0; i < count; ++i) {
            uint8_t c = query_data[first + i];
            if (c >= 128u || !vm->ascii_chars[c]) { count = i; break; }
        }
        if (count <= 1u) return 0;
        --count;
    } else {
        if (count == budget) --count;
        if (count > 256u) count = 256u;
    }
    /* An embedder can back the strings and the matrix with overlapping memory. */
    uintptr_t writes = (uintptr_t)(data + row + first + 1u), reads = (uintptr_t)(query_data + first);
    if ((writes < reads ? reads - writes : writes - reads) < count + replay_last ||
        ((uintptr_t)letter_data >= writes && (uintptr_t)letter_data - writes < count)) return 0;

    unsigned ch = *letter_data;
    double best = u64_to_f64(*minimum);
    for (uint32_t i = first; i < first + count; ++i) {
        unsigned replace = data[above + i] + (ch != query_data[i]);
        unsigned remove = data[above + i + 1u] + 1u;
        unsigned insert = data[row + i] + 1u;
        unsigned cost = replace < remove ? replace : remove;
        if (insert < cost) cost = insert;
        data[row + i + 1u] = (uint8_t)cost;
        if (cost < best) best = cost;
    }
    *minimum = f64_to_u64(best);
    return count;
}
#endif
