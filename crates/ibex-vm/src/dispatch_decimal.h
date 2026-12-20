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

/* @ref LLP 0024.002#2.1 — write two decimal places at a time, including
 * the leading zero of every non-leading pair. */
static const char decimal_pairs[] =
    "00010203040506070809101112131415161718192021222324"
    "25262728293031323334353637383940414243444546474849"
    "50515253545556575859606162636465666768697071727374"
    "75767778798081828384858687888990919293949596979899";

/* @ref LLP 0004#decimal-builtin-calls — the interpreter and AOT both
 * resolve the method before attempting a two-place conversion. */
IBEX_ALWAYS_INLINE int try_to_fixed_two(
    VmState *vm, uint8_t *cage, uint64_t receiver, uint64_t digits, uint64_t *result
) {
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
#ifdef IBEX_FAST_NUMERIC_STEPS
    /* One or two integral digits, a point and two fractional digits
     * fit in the same 24-byte cell. The rounding decision is final. */
    if (whole < 100u && (uint64_t)vm->nursery_ptr + 24u <= vm->nursery_end) {
        uint32_t len = 4u + (whole >= 10u);
        uint32_t off = vm->nursery_ptr;
        uint8_t *dst = cage + off;
        uint64_t cells[2] = {CELL_STRING_INLINE | ((uint64_t)len << 32), (uint64_t)len << 32};
        memcpy(dst, cells, 16);
        if (whole < 10u) dst[16] = (uint8_t)('0' + whole);
        else memcpy(dst + 16, decimal_pairs + whole * 2u, 2);
        dst[16 + len - 3u] = '.';
        memcpy(dst + 16 + len - 2u, decimal_pairs + (cents % 100u) * 2u, 2);
        vm->nursery_ptr = off + 24u;
        *result = PTAG_STRING | off;
        return 1;
    }
#endif
    /* Rounding can produce 1000000.00, at most ten bytes. */
    uint8_t buf[10];
    uint8_t *end = buf + sizeof(buf);
    uint8_t *cursor = end - 3;
    cursor[0] = '.';
    memcpy(cursor + 1, decimal_pairs + (cents % 100u) * 2u, 2);
    while (whole >= 100u) {
        cursor -= 2;
        memcpy(cursor, decimal_pairs + (whole % 100u) * 2u, 2);
        whole /= 100u;
    }
    if (whole >= 10u) {
        cursor -= 2;
        memcpy(cursor, decimal_pairs + whole * 2u, 2);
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

#endif
