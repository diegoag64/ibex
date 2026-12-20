#ifndef IBEX_DISPATCH_DECIMAL_H
#define IBEX_DISPATCH_DECIMAL_H

/* @ref LLP 0007.018#2.3 — the live Number function can read a short
 * unsigned decimal from an inline Latin-1 string without coercion. */
IBEX_ALWAYS_INLINE int try_short_decimal(VmState *vm, uint64_t arg, uint64_t *result) {
    if ((arg & PTAG_MASK) != PTAG_STRING || vm->cage_size < 16u) return 0;
    uint32_t off = (uint32_t)arg;
    if (off > vm->cage_size - 16u) return 0;
    const uint8_t *cell = vm->cage_base + off;
    uint64_t header;
    uint32_t bytes;
    memcpy(&header, cell, 8);
    memcpy(&bytes, cell + 12, 4);
    uint32_t len = (uint32_t)(header >> 32);
    if (((uint32_t)header & (0xffu | FLAG_TWO_BYTE)) != CELL_STRING_INLINE ||
        len < 4u || len > 9u || len != bytes || len > vm->cage_size - 16u - off) return 0;
    const uint8_t *s = cell + 16;
    uint32_t whole = s[0] - '0', high = s[len - 2u] - '0', low = s[len - 1u] - '0';
    if (s[len - 3u] != '.' || whole > 9u || high > 9u || low > 9u) return 0;
    for (uint32_t j = 1u; j < len - 3u; ++j) {
        uint32_t digit = s[j] - '0';
        if (digit > 9u) return 0;
        whole = whole * 10u + digit;
    }
    /* Every integer through 99,999,999 is exactly representable. */
    *result = f64_to_u64((double)(whole * 100u + high * 10u + low) / 100.0);
#if defined(__aarch64__) && !defined(IBEX_JIT)
    /* @ref LLP 0007.019#2.5 — no leading zeroes except the single zero in 0.xx.
     * Each accepted number rounds back to its original hundredths. */
    if ((len == 4u || s[0] != '0') && !vm->gc_stress) {
        vm->decimals.numbers[1] = vm->decimals.numbers[0];
        vm->decimals.strings[1] = vm->decimals.strings[0];
        vm->decimals.numbers[0] = *result;
        vm->decimals.strings[0] = off;
    }
#endif
    return 1;
}

#endif
