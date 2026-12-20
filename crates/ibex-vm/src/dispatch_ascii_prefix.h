/* @ref LLP 0004#ascii-prefix-loops — consume only the side-effect-free ASCII branch. */
#ifndef IBEX_AOT_ASCII_PREFIX
#define IBEX_AOT_ASCII_PREFIX
static inline uint32_t ibex_aot_ascii_prefix(
    VmState *vm, uint8_t *cage, const Pic4 *pic, uint64_t string,
    uint64_t index, uint64_t limit, uint64_t cursor, uint64_t output,
    uint32_t budget, int copy, int replay_last
) {
    if ((string & PTAG_MASK) != PTAG_STRING || index >= FIRST_TAG_BITS ||
        limit >= FIRST_TAG_BITS || cursor >= FIRST_TAG_BITS || budget < 2u) return 0;
    double i = u64_to_f64(index), end = u64_to_f64(limit), out = u64_to_f64(cursor);
    if (!(i >= 0 && i < end && end <= 2147483647.0 && out >= 0 && out <= 2147483391.0)) return 0;
    uint32_t start = (uint32_t)i, stop = (uint32_t)end, dst_index = (uint32_t)out;
    if ((double)start != i || (double)stop != end || (double)dst_index != out) return 0;

    uint64_t callee, header;
    if (!inline_pic_get_proto_synth(vm, cage, SYNTH_SHAPE_STRING, pic, &callee) ||
        (callee & PTAG_MASK) != PTAG_OBJECT) return 0;
    memcpy(&header, cage + (uint32_t)callee, sizeof(header));
    if ((uint8_t)header != CELL_NATIVE_FN || (uint32_t)(header >> 32) != 73u) return 0;

    const uint8_t *cell = cage + (uint32_t)string, *data;
    uint32_t meta, units, bytes;
    memcpy(&meta, cell, sizeof(meta));
    if ((meta & FLAG_TWO_BYTE) || !str_raw_view(vm, cage, cell, meta, &data, &units, &bytes) ||
        stop > units) return 0;
    const uint8_t *src = data + start;
    uint32_t available = stop - start;
    if (available > 256u) available = 256u;
    if (available > budget) available = budget;

    uint32_t count = 0;
    while (available - count >= 8u) {
        uint64_t word;
        memcpy(&word, src + count, sizeof(word));
        if (word & UINT64_C(0x8080808080808080)) break;
        count += 8u;
    }
    while (count < available && src[count] < 128u) ++count;
    /* The interpreter replays one iteration to restore live temporaries. */
    if (replay_last && count) --count;
    if (!copy || count == 0) return count;

    if ((output & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *ta = cage + (uint32_t)output;
    uint32_t ta_meta, length, buffer, ta_handle, buffer_handle, capacity;
    memcpy(&ta_meta, ta, 4);
    if ((uint8_t)ta_meta != CELL_TYPED_ARRAY || (ta_meta >> 16) > 1u ||
        (ta_meta & (FLAG_FROZEN | FLAG_TA_AUTO_LEN))) return 0;
    memcpy(&length, ta + 4, 4);
    memcpy(&buffer, ta + 8, 4);
    if (!buffer || dst_index > length || count > length - dst_index) return 0;
    memcpy(&meta, cage + buffer, 4);
    if ((uint8_t)meta != CELL_ARRAY_BUFFER || (meta & (FLAG_AB_SHARED | FLAG_AB_RESIZABLE))) return 0;
    memcpy(&ta_handle, ta + 24, 4);
    memcpy(&buffer_handle, cage + buffer + 16, 4);
    uint8_t *dst;
    if (ta_handle != buffer_handle || !ept_resolve_typed_array_rw(vm, ta, &dst, &capacity) ||
        dst_index > capacity || count > capacity - dst_index) return 0;
    dst += dst_index;
    uintptr_t a = (uintptr_t)src, b = (uintptr_t)dst;
    if (a < b ? b - a < count : a - b < count) return 0;
    memcpy(dst, src, count);
    return count;
}
#endif
