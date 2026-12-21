/* @ref LLP 0004#indexed-array-loops — narrow an interval in a packed double
 * array. Each iteration consumes one taken backward JLess, even an early exit.
 * Reserve the last unit of fuel for normal dispatch. AOT proves all temporary
 * registers dead. The interpreter publishes them in the original write order. */
#ifndef IBEX_INTERVAL_SEARCH
#define IBEX_INTERVAL_SEARCH
static inline int ibex_interval_search(
    const VmState *vm, const uint8_t *cage, uint64_t source, uint64_t needle,
    uint64_t *lower, uint64_t *upper, uint32_t *budget,
    uint64_t *regs, const uint8_t *temps, uint8_t difference
) {
    /* Unsigned encodings below 2^30 exclude negative zero, negative numbers,
     * tags, infinities and NaNs before the conversions to int32_t. */
    if (*budget <= 1u || vm->gc_stress || needle >= FIRST_TAG_BITS ||
        *lower >= UINT64_C(0x41d0000000000000) || *upper >= UINT64_C(0x41d0000000000000) ||
        (source & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *array = cage + (uint32_t)source;
    uint32_t header = rd_u32(array);
    if ((header & 255u) != CELL_ARRAY || (header >> 16) != 0u) return 0;
    uint32_t storage = rd_u32(array + 12);
    if (!storage) return 0;
    double a = u64_to_f64(*lower), b = u64_to_f64(*upper);
    int32_t lo = (int32_t)a, hi = (int32_t)b;
    if (lo != a || hi != b || lo >= hi ||
        (uint32_t)hi + 1u >= rd_u32(array + 4) || (uint32_t)hi + 1u >= rd_u32(cage + storage + 8)) return 0;
    const uint8_t *data = cage + storage + 16;
    const double key = u64_to_f64(needle);
    do {
        int32_t delta = hi - lo, mid = lo + (delta >> 1);
        --*budget;
        double value;
        memcpy(&value, data + (size_t)mid * 8, 8);
        if (regs) {
            regs[difference] = f64_to_u64((double)delta);
            regs[temps[0]] = f64_to_u64((double)(delta >> 1));
            regs[temps[1]] = f64_to_u64((double)mid);
            regs[temps[2]] = f64_to_u64(value);
        }
        if (key < value) {
            hi = mid - 1;
        } else {
            memcpy(&value, data + (size_t)(mid + 1) * 8, 8);
            if (regs) {
                regs[temps[3]] = f64_to_u64(1.0);
                regs[temps[4]] = f64_to_u64((double)(mid + 1));
                regs[temps[5]] = f64_to_u64(value);
                regs[temps[6]] = ETAG_BOOL | (uint64_t)(key >= value);
            }
            if (!(key >= value)) {
                *lower = f64_to_u64((double)mid);
                *upper = f64_to_u64((double)hi);
                return 2;
            }
            if (regs) regs[temps[7]] = f64_to_u64(1.0);
            lo = mid + 1;
        }
    } while (lo < hi && *budget > 1u);
    *lower = f64_to_u64((double)lo);
    *upper = f64_to_u64((double)hi);
    return 1;
}
#endif
