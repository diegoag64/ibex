
/* @ref LLP 0004#decimal-builtin-calls — bounded two-place formatting after method lookup. */
static inline int try_to_fixed_two(VmState *vm, uint8_t *cage, uint64_t receiver,
                                   uint64_t digits, uint64_t *result) {
    if (digits != f64_to_u64(2.0) || receiver >= FIRST_TAG_BITS || vm->gc_stress) return 0;
    double x = u64_to_f64(receiver);
    if (!(x >= 0.0 && x < 1000000.0)) return 0;
    double scaled = x * 100.0;
    uint32_t base = (uint32_t)scaled;
    double fraction = scaled - (double)base;
    /* Below 1e8 the product's rounding error is less than 1e-8. Leave
     * ambiguous ties to the general formatter, which uses the original x. */
    if (fraction >= 0.499999 && fraction <= 0.500001) return 0;
    uint32_t cents = base + (fraction > 0.5);
    uint32_t whole = cents / 100u;
    static const char pairs[] =
        "00010203040506070809101112131415161718192021222324"
        "25262728293031323334353637383940414243444546474849"
        "50515253545556575859606162636465666768697071727374"
        "75767778798081828384858687888990919293949596979899";
    /* Rounding can produce 1000000.00, at most ten bytes. */
    uint8_t buf[10];
    uint8_t *end = buf + sizeof(buf);
    uint8_t *cursor = end - 3;
    cursor[0] = '.';
    memcpy(cursor + 1, pairs + (cents % 100u) * 2u, 2);
    while (whole >= 100u) {
        cursor -= 2;
        memcpy(cursor, pairs + (whole % 100u) * 2u, 2);
        whole /= 100u;
    }
    if (whole >= 10u) {
        cursor -= 2;
        memcpy(cursor, pairs + whole * 2u, 2);
    } else {
        *--cursor = (uint8_t)('0' + whole);
    }

    uint32_t len = (uint32_t)(end - cursor);
    uint32_t size = (16u + len + 7u) & ~7u;
    uint32_t off = vm->nursery_ptr;
    if (off > vm->nursery_end || size > vm->nursery_end - off) return 0;
    uint8_t *dst = cage + off;
    vm->nursery_ptr = off + size;
    uint64_t header = CELL_STRING_INLINE | ((uint64_t)len << 32);
    uint64_t sizes = (uint64_t)len << 32;
    memcpy(dst, &header, 8);
    memcpy(dst + 8, &sizes, 8);
    memcpy(dst + 16, cursor, len);
    *result = PTAG_STRING | off;
    return 1;
}
