/* @ref LLP 0004#captured-string-appends — commit complete calls before returning to the header. */
#ifndef IBEX_AOT_APPEND_LOOP
#define IBEX_AOT_APPEND_LOOP
static uint32_t ibex_aot_append_loop(VmState *vm, CallFrame *fp, uint8_t *cage,
    uint64_t receiver, const Pic4 *method, uint64_t array, uint64_t cursor,
    uint32_t skip, uint32_t budget, uint32_t sink, uint32_t upval, IbexAotFn entry) {
    if (vm->gc_stress || budget < 3u || (receiver & PTAG_MASK) != PTAG_OBJECT ||
        (array & PTAG_MASK) != PTAG_OBJECT || fp + 1 >= vm->frames_end ||
        vm->aot_depth >= IBEX_AOT_MAX_DEPTH ||
        (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) < vm->funcs[sink].num_regs)
        return 0;
    double index = u64_to_f64(cursor);
    if (!(index >= 0.0 && index <= 2147483647.0) || (double)(uint32_t)index != index)
        return 0;
    const uint8_t *source = cage + (uint32_t)array;
    if (*source != CELL_ARRAY || (rd_u32(source) >> 16) != 1u) return 0; /* PackedValues */
    uint32_t start = (uint32_t)index, length = rd_u32(source + OFF_HDR_EXTRA);
    uint32_t storage = rd_u32(source + OFF_ARR_STORAGE);
    if (!storage || length <= start + skip || cage[(uint32_t)receiver] != CELL_OBJECT) return 0;
    uint64_t method_value;
    if (!inline_pic_get_own_props(cage, (uint32_t)receiver, method, &method_value) ||
        (method_value & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *closure = cage + (uint32_t)method_value;
    if (*closure != CELL_CLOSURE || (rd_u32(closure) >> 16) <= upval ||
        rd_u32(closure + OFF_HDR_EXTRA) != sink || rd_u32(closure + OFF_CL_MOD_ID) != vm->cur_module_id ||
        !vm->funcs[sink].code || vm->funcs[sink].aot_fn != entry) return 0;
    uint32_t capture = rd_u32(closure + OFF_CL_UPVALS + 4u * upval);
    if ((capture & STAG_MASK) != STAG_CELL) return 0;
    capture &= ~STAG_MASK;
    if (!capture || cage[capture] != CELL_UPVAL_CELL) return 0;
    uint32_t accumulator = rd_u32(cage + capture + OFF_UPVAL_VALUE);
    if ((accumulator & STAG_MASK) != STAG_STRING) return 0;

    uint32_t end = length - skip, initialized = rd_u32(cage + storage + OFF_SVA_LEN);
    if (end > initialized) end = initialized;
    uint32_t limit = (budget - 1u) / 2u;
    if (limit > 256u) limit = 256u;
    if (end > start + limit) end = start + limit;
    uint64_t result = unpack_sv(cage, accumulator);
    uint32_t i = start;
    for (; i < end; ++i) {
        uint32_t value = rd_u32(cage + storage + OFF_SVA_SLOTS + (size_t)i * 4u);
        if ((value & STAG_MASK) != STAG_STRING ||
            !ibex_try_add_str_fast(vm, cage, result, unpack_sv(cage, value), &result)) break;
    }
    if (i != start) {
        accumulator = (uint32_t)result | STAG_STRING;
        memcpy(cage + capture + OFF_UPVAL_VALUE, &accumulator, sizeof(accumulator));
        check_write_barrier(vm, cage, capture, accumulator);
    }
    return i - start;
}
#endif
