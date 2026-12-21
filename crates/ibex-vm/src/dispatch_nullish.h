/* @ref LLP 0004#indexed-array-loops — check own elements and leave the final fuel unit to the ordinary loop. */
#ifndef IBEX_NULLISH_SLOTS
#define IBEX_NULLISH_SLOTS
/* Read only an ordinary array's present compact elements. Each inspected slot must contain its own value. */
static inline int ibex_tagged_slots(const uint8_t *cage, uint64_t array, uint32_t *limit,
                                const uint32_t **values) {
    if ((array & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *cell = cage + (uint32_t)array;
    uint64_t header;
    memcpy(&header, cell, sizeof(header));
    uint32_t kind = (uint32_t)header >> 16;
    if (((uint32_t)header & (255u | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY ||
        (kind != 1u && kind != 2u)) return 0;
    uint32_t store, count = (uint32_t)(header >> 32), capacity;
    memcpy(&store, cell + 12, 4);
    if (!store) return 0;
    memcpy(&capacity, cage + store + 8, 4);
    if (capacity < count) count = capacity;
    if (count < *limit) *limit = count;
    *values = (const uint32_t *)(cage + store + 16);
    return 1;
}
static inline uint32_t ibex_nullish_slots(const uint8_t *cage, uint64_t bound, uint64_t states,
                                         uint64_t entries, uint64_t guard, uint64_t index,
                                         uint32_t budget, int has_state, uint64_t *last) {
    if (budget <= 1u || guard == ETAG_UNDEFINED || index >= FIRST_TAG_BITS ||
        (bound & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *cell = cage + (uint32_t)bound;
    if (*cell != CELL_ARRAY) return 0;
    uint32_t limit;
    memcpy(&limit, cell + 4, 4);
    double d = u64_to_f64(index);
    if (!(d >= 0.0 && d < (double)limit)) return 0;
    uint32_t first = (uint32_t)d;
    if (d != (double)first) return 0;
    const uint32_t *flags = NULL, *values;
    if ((has_state && !ibex_tagged_slots(cage, states, &limit, &flags)) ||
        !ibex_tagged_slots(cage, entries, &limit, &values) || first >= limit) return 0;
    uint32_t count = limit - first;
    if (count >= budget) count = budget - 1u;
    if (count > 64u) count = 64u;
    uint32_t n = 0;
    while (n < count && (!flags || flags[first + n] == SV_NULL) &&
           (values[first + n] == SV_UNDEFINED || values[first + n] == SV_NULL)) ++n;
    if (n && last) *last = values[first + n - 1] == SV_NULL ? ETAG_NULL : ETAG_UNDEFINED;
    return n;
}
#endif
