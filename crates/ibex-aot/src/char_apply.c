/* @ref LLP 0004#spread-calls-to-javascript-closures — preserve the native apply argument charge. */
static inline int ibex_aot_try_char_apply(
    VmState *vm, uint8_t *cage, uint64_t target, uint64_t list, uint64_t *out
) {
    if ((target & PTAG_MASK) != PTAG_OBJECT || (list & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *function = cage + (uint32_t)target;
    const uint8_t *array = cage + (uint32_t)list;
    uint64_t header;
    uint32_t bound, prototype, length;
    memcpy(&header, function, sizeof(header));
    if ((uint8_t)header != CELL_NATIVE_FN || (uint32_t)(header >> 32) != BID_STRING_FROM_CHAR_CODE) return 0;
    memcpy(&bound, function + OFF_NF_BOUND_CAP, sizeof(bound));
    /* The implicit truth test matches the instrumented guest profile. */
    if (bound || array[0] != CELL_ARRAY) return 0;
    memcpy(&length, array + 4, sizeof(length));
    memcpy(&prototype, array + 8, sizeof(prototype));
    if (prototype != vm->array_proto || !can_charge_native_apply(vm, length) ||
        !ibex_try_apply_from_char_code_fast(vm, cage, target, list, out)) return 0;
    charge_native_apply(vm, length);
    return 1;
}
