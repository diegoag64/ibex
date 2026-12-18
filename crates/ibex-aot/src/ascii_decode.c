/* @ref LLP 0004#ascii-prefix-loops — append the ASCII run before the next flush. */
#ifndef IBEX_AOT_APPEND_ASCII
#define IBEX_AOT_APPEND_ASCII
static inline uint32_t ibex_aot_append_ascii(
    VmState *vm, uint8_t *cage, uint64_t source, uint64_t units, uint64_t index,
    uint64_t limit, uint64_t threshold, uint16_t atom, const Pic4 *pic, uint32_t budget
) {
    if (index >= FIRST_TAG_BITS || limit >= FIRST_TAG_BITS || threshold >= FIRST_TAG_BITS ||
        (units & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)units] != CELL_ARRAY ||
        budget <= 32u) return 0;
    double at = u64_to_f64(index), end = u64_to_f64(limit), flush = u64_to_f64(threshold);
    if (!(at >= 0.0 && at < end && end <= 2147483647.0)) return 0;
    uint32_t start = (uint32_t)at, stop = (uint32_t)end, accessible;
    uint8_t *data;
    uint16_t kind;
    if ((double)start != at || (double)stop != end ||
        !RESOLVE_BYTES(vm, cage, source, 0, &data, &accessible, &kind) ||
        (kind != 0u && kind != 2u) || stop > accessible) return 0;

    uint64_t method, header;
    uint32_t bound, length;
    if (!aot_get_callee(vm, cage, units, atom, pic, &method) ||
        (method & PTAG_MASK) != PTAG_OBJECT) return 0;
    memcpy(&header, cage + (uint32_t)method, 8);
    if ((uint8_t)header != CELL_NATIVE_FN || (uint32_t)(header >> 32) != BID_ARRAY_PUSH) return 0;
    memcpy(&bound, cage + (uint32_t)method + OFF_NF_BOUND_CAP, 4);
    if (bound != 0u) return 0;
    memcpy(&length, cage + (uint32_t)units + 4, 4);
    /* A group ends before a non-ASCII byte or a user-visible flush. */
    uint64_t args[16], result;
    uint32_t n = 0;
    while (n < 16u && n < stop - start && data[start + n] < 128u &&
           (double)length + n + 1.0 < flush) {
        args[n] = f64_to_u64((double)data[start + n]);
        ++n;
    }
    return n && ibex_try_call_native_fast(vm, cage, BID_ARRAY_PUSH, units, args, n, &result) ? n : 0u;
}
#endif
