/* @ref LLP 0001#3.4 — charAt and charCodeAt use the same validated
 * UTF-16 view. Only accept arguments that need no guest conversion. */
IBEX_ALWAYS_INLINE int inline_string_unit(
    const VmState *vm, const uint8_t *cage, uint64_t receiver, uint32_t bid,
    uint64_t arg, uint64_t *out
) {
    if ((receiver & PTAG_MASK) != PTAG_STRING) return 0;
    if (arg >= FIRST_TAG_BITS && arg != ETAG_UNDEFINED) return 0;
    const uint8_t *str = cage + (uint32_t)receiver;
    uint32_t meta, units, bytes;
    const uint8_t *data;
    memcpy(&meta, str, 4);
    if (!str_raw_view(vm, cage, str, meta, &data, &units, &bytes)) return 0;
    double d = arg == ETAG_UNDEFINED ? 0.0 : u64_to_f64(arg);
    if (d != d) d = 0.0;
    /* Fractions between -1 and 0 truncate to zero. Check the empty
     * string separately before converting the bounded index. */
    if (!units || d <= -1.0 || d >= (double)units) {
        if (bid == BID_STRING_CHAR_AT) {
            if (!vm->empty_str) return 0;
            *out = PTAG_STRING | vm->empty_str;
        } else *out = CANONICAL_NAN_BITS;
        return 1;
    }
    uint32_t i = (uint32_t)d;
    uint16_t code;
    if (meta & FLAG_TWO_BYTE) memcpy(&code, data + (size_t)i * 2u, 2);
    else code = data[i];
    if (bid == BID_STRING_CHAR_AT) {
        if (code >= 128u || !vm->ascii_chars[code]) return 0;
        *out = PTAG_STRING | vm->ascii_chars[code];
    } else *out = f64_to_u64((double)code);
    return 1;
}
