#if defined(__aarch64__) && !defined(IBEX_JIT)
/* @ref LLP 0032.003#2.3 — reuse a pure numeric callback result within
 * one dispatch invocation. Keep only numbers and bytecode metadata.
 * Reload every property through its live cache, even on an exact hit. */
typedef struct {
    const uint8_t *code, *ret;
    uint32_t module, function;
    uint64_t args[7], fields[6], result;
    uint8_t count, indexes[6], binding, member, builtin;
} NumericMemo;

static inline uint32_t numeric_builtin(const VmState *vm, const uint8_t *cage, const Pic4 *ics,
                                       const NumericMemo *memo) {
    uint64_t owner, fn;
    if (!inline_pic_get_own_props(cage, vm->global_obj, &ics[memo->binding], &owner) ||
        (owner & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)owner] != CELL_OBJECT ||
        !inline_pic_get_own_props(cage, (uint32_t)owner, &ics[memo->member], &fn) ||
        (fn & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *native = cage + (uint32_t)fn;
    if (*native != CELL_NATIVE_FN || rd_u32(native + OFF_NF_BOUND_CAP)) return 0;
    return rd_u32(native + 4);
}

static __attribute__((noinline)) int sample_numeric(
    VmState *vm, uint32_t id, const uint64_t *args, uint32_t last,
    NumericMemo *memo
) {
    const FuncExecMeta *fn = &vm->funcs[id];
    uint8_t *cage = vm->cage_base;
    const uint8_t *p = fn->code;
    /* Non-constructor and no-prototype flags leave the argument window intact. */
    const uint16_t ordinary = (1u << 5) | (1u << 6);
    if (p[1] != last || fn->num_regs > 32 || fn->num_upvalues ||
        (fn->flags & ~ordinary) || fn->num_ics > 32) return 0;
    memo->code = NULL;
    uint64_t r[32];
    memset(r, 255, sizeof(r)); /* Unwritten registers fail the number check. */
    for (unsigned j = 0; j < last; j++) {
        if (args[j] >= FIRST_TAG_BITS) return 0;
        r[j] = memo->args[j] = args[j];
    }
    const Pic4 *ics = fn->ics;
    uint32_t seen = 0;
    memo->count = 0;
    p += OP_LEN_REQUIRE_OBJECT;
    while (*p == OP_GET_BY_ID8) {
        unsigned j = memo->count;
        if (j == 6 || p[2] != last || p[1] == last || p[4] >= fn->num_ics || (seen & (1u << p[4]))) return 0;
        seen |= 1u << p[4];
        if (!inline_pic_get_own_props(cage, (uint32_t)args[last], &ics[p[4]], &r[p[1]]) ||
            r[p[1]] >= FIRST_TAG_BITS) return 0;
        memo->indexes[j] = p[4];
        memo->fields[j] = r[p[1]];
        memo->count++;
        p += OP_LEN_GET_BY_ID8;
    }
    if (!memo->count) return 0;
    memo->builtin = 0;
    /* Nonnumeric sentinels keep the two method operands out of the
     * arithmetic. A later assignment may overwrite either register. */
    if (*p == OP_GET_GLOBAL_BY_ID8) {
        const uint8_t *m = p + OP_LEN_GET_GLOBAL_BY_ID8;
        if (*m != OP_GET_BY_ID8 || m[2] != p[1] || m[1] == p[1] ||
            p[3] >= fn->num_ics || m[4] >= fn->num_ics || p[3] == m[4] ||
            (seen & ((1u << p[3]) | (1u << m[4])))) return 0;
        memo->binding = p[3];
        memo->member = m[4];
        uint32_t bid = numeric_builtin(vm, cage, ics, memo);
        if (bid != BID_MATH_ABS && bid != BID_MATH_SQRT && bid != BID_MATH_LOG) return 0;
        memo->builtin = (uint8_t)bid;
        r[p[1]] = ETAG_NULL;
        r[m[1]] = ETAG_TRUE;
        p = m + OP_LEN_GET_BY_ID8;
    }
    for (unsigned i = 0; i < 40; ++i, p += OP_LENGTHS[*p]) {
        switch (*p) {
        case OP_LOAD_ONE: r[p[1]] = f64_to_u64(1.0); break;
        case OP_LOAD_ZERO: r[p[1]] = 0; break;
        case OP_LOAD_CONST_F64: r[p[1]] = f64_to_u64(vm->consts[rd_u16(p + 2)]); break;
        case OP_ADD: case OP_SUB: case OP_MUL: case OP_DIV: {
            uint64_t a = r[p[2]], b = r[p[3]];
            if (a >= FIRST_TAG_BITS || b >= FIRST_TAG_BITS) return 0;
            double x = u64_to_f64(a), y = u64_to_f64(b);
            r[p[1]] = f64_to_u64(*p == OP_ADD ? x + y : *p == OP_SUB ? x - y :
                                 *p == OP_MUL ? x * y : x / y);
            break;
        }
        case OP_CALL_THIS1: {
            uint64_t arg = r[p[4]];
            if (!memo->builtin || r[p[2]] != ETAG_TRUE || r[p[3]] != ETAG_NULL || arg >= FIRST_TAG_BITS ||
                !ibex_try_call_native_fast(vm, cage, memo->builtin, ETAG_UNDEFINED, &arg, 1, &r[p[1]])) return 0;
            break;
        }
        case OP_RET:
            if (r[p[1]] >= FIRST_TAG_BITS) return 0;
            memo->result = r[p[1]];
            memo->ret = p;
            memo->module = vm->cur_module_id;
            memo->function = id;
            memo->code = fn->code;
            return 1;
        default: return 0;
        }
    }
    return 0;
}

/* The normal call has already charged entry and installed the frame.
 * On a hit, write only the return operand and execute the real Ret. */
static __attribute__((noinline)) const uint8_t *numeric_return(
    VmState *vm, const CallFrame *fp, const uint8_t *ip, uint64_t *args, NumericMemo *memo
) {
    uint32_t id = fp->fn_id, argc = fp->argc;
    if (argc < 4 || argc > 8 || id >= vm->num_funcs || fp->mod_id != vm->cur_module_id) return NULL;
    uint8_t *cage = vm->cage_base;
    const FuncExecMeta *fn = &vm->funcs[id];
    uint32_t last = argc - 1;
    if (ip != fn->code || argc != fn->num_params || fn->aot_fn || vm->gc_stress ||
        (args[last] & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)args[last]] != CELL_OBJECT) return NULL;
    if (memo->code != fn->code || memo->module != vm->cur_module_id || memo->function != id) goto refresh;
    for (unsigned j = 0; j < last; j++) if (args[j] != memo->args[j]) goto refresh;
    for (unsigned i = 0; i < memo->count; i++) {
        uint64_t v;
        if (!inline_pic_get_own_props(cage, (uint32_t)args[last], &fn->ics[memo->indexes[i]], &v) ||
            v != memo->fields[i]) goto refresh;
    }
    if (memo->builtin && numeric_builtin(vm, cage, fn->ics, memo) != memo->builtin) goto refresh;
hit:
    args[memo->ret[1]] = memo->result;
    return memo->ret;
refresh:
    if (!sample_numeric(vm, id, args, last, memo)) return NULL;
    goto hit;
}
#endif
