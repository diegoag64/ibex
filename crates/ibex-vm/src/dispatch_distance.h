#if defined(__aarch64__) && !defined(IBEX_JIT)
static const uint8_t *one_byte_text(const VmState *vm, const uint8_t *cage, uint64_t value,
                                    uint32_t min, uint32_t max) {
    if ((value & PTAG_MASK) != PTAG_STRING) return NULL;
    const uint8_t *cell = cage + (uint32_t)value, *data;
    uint32_t meta, n, bytes;
    memcpy(&meta, cell, 4);
    if ((meta & (0xffu | FLAG_TWO_BYTE)) != CELL_STRING_INLINE ||
        !str_raw_view(vm, cage, cell, meta, &data, &n, &bytes) || n < min || n > max) return NULL;
    return data;
}

static uint8_t *writable_bytes(const VmState *vm, const uint8_t *cage, uint64_t value,
                                uint32_t last) {
    if ((value & PTAG_MASK) != PTAG_OBJECT) return NULL;
    const uint8_t *ta = cage + (uint32_t)value;
    uint64_t hdr;
    memcpy(&hdr, ta, 8);
    if (((uint32_t)hdr & (0xffff00ffu | FLAG_FROZEN | FLAG_TA_AUTO_LEN)) != CELL_TYPED_ARRAY ||
        last >= (hdr >> 32)) return NULL;
    uint32_t length, offset, owner, handle;
    memcpy(&length, ta + OFF_TA_BYTE_LEN, 4);
    memcpy(&offset, ta + OFF_TA_BYTE_OFFSET, 4);
    memcpy(&owner, ta + OFF_TA_BUFFER, 4);
    memcpy(&handle, ta + OFF_TA_EPT, 4);
    if (!owner || !handle || last >= length) return NULL;
    uint32_t meta, current, bytes;
    uint8_t *p;
    memcpy(&meta, cage + owner, 4);
    memcpy(&current, cage + owner + OFF_AB_EPT, 4);
    if ((meta & (0xffu | FLAG_AB_SHARED | FLAG_AB_RESIZABLE)) != CELL_ARRAY_BUFFER ||
        handle != current || !ept_resolve_buffer_rw(vm, handle, &p, &bytes) ||
        offset > bytes || last >= bytes - offset) return NULL;
    return p + offset;
}

/* @ref LLP 0032.003#2.2 — serve a byte-backed edit-distance recurrence
 * from verified bytecode. The taken test enters the body. The forward
 * jump on its other arm bounds every read through the final backedge. */
enum {
    WRITE_EXIT = OP_LEN_JMP8 + OP_LEN_GET_BY_ID8 + OP_LEN_GET_BY_VAL +
                 OP_LEN_CALL_THIS1 + OP_LEN_INC_DEC + OP_LEN_JMP8
};
uint32_t ibex_write_rows(VmState *, CallFrame *, const uint8_t *, uint32_t);
const uint8_t *ibex_compare_records(VmState *, CallFrame *, const uint8_t *, uint32_t *);

enum {
    ROW_ENTER = OP_LEN_JLESS8 + OP_LEN_JMP8,
    ROW_TARGET = 2 * OP_LEN_ADD + OP_LEN_LOAD_ONE,
    ROW_COSTS = OP_LEN_GET_BY_VAL + OP_LEN_STRICT_NEQ + OP_LEN_ADD + OP_LEN_GET_BY_VAL +
                OP_LEN_LOAD_ZERO + OP_LEN_SUB + OP_LEN_ADD +
                OP_LEN_ADD + OP_LEN_LOAD_ONE + OP_LEN_ADD + OP_LEN_GET_BY_VAL + OP_LEN_LOAD_ONE + OP_LEN_ADD +
                OP_LEN_ADD + OP_LEN_GET_BY_VAL + OP_LEN_ADD,
    ROW_MIN = OP_LEN_GET_GLOBAL_BY_ID8 + OP_LEN_GET_BY_ID8 + 3 * OP_LEN_MOV + OP_LEN_CALL + OP_LEN_PUT_BY_VAL,
    ROW_EXIT = OP_LEN_JMP8 + ROW_COSTS + ROW_TARGET + ROW_MIN + ROW_ENTER + OP_LEN_MOV + OP_LEN_INC_DEC + OP_LEN_JMP8
};

/* @ref LLP 0032.003#2.2 — cache only the verified instruction layout.
 * The code stays immutable until dispatch returns. Guest values and heap
 * addresses must be resolved again for each row, even at the same PC. */
typedef struct {
    const uint8_t *head;
    uint8_t inputs[5], costs[3];
    uint8_t text, key, view, global_ic, method_ic, base, owner;
    uint8_t out, target, different, one, temp, chained;
} DistancePlan;

static __attribute__((noinline)) int prepare_distance(DistancePlan *plan, const uint8_t *head) {
    const uint8_t *body = head + ROW_ENTER;
    /* Both assignment orders occur. A chained assignment evaluates the
     * store index before the minimum. A separate store computes it after. */
    const uint8_t *tail = body + ROW_COSTS;
    int chained = *tail == OP_ADD;
    const uint8_t *min = chained ? tail + ROW_TARGET : tail;
    const uint8_t *test = tail + ROW_TARGET + ROW_MIN;
    const uint8_t *skip = test + OP_LEN_JLESS8;
    const uint8_t *save = skip + OP_LEN_JMP8;
    const uint8_t *inc = save + OP_LEN_MOV;
    const uint8_t *back = inc + OP_LEN_INC_DEC;
    uint8_t index = head[1], end = head[2], best_reg = test[2], out = test[1];
    if (*back != OP_JMP8 || (int8_t)back[1] != head - back ||
        *inc != OP_INC_DEC || inc[1] != index || inc[2] != index || inc[3] != 1 ||
        *test != OP_JLESS8 || test[3] != ROW_ENTER ||
        *skip != OP_JMP8 || skip[1] != inc - skip ||
        *save != OP_MOV || save[1] != best_reg || save[2] != out) return 0;

    const uint8_t *method = min + OP_LEN_GET_GLOBAL_BY_ID8;
    const uint8_t *args = method + OP_LEN_GET_BY_ID8;
    const uint8_t *call = args + 3 * OP_LEN_MOV;
    const uint8_t *store = test - OP_LEN_PUT_BY_VAL;
    uint8_t base = call[2], owner = min[1], view = store[1], target = store[2];
    if (*min != OP_GET_GLOBAL_BY_ID8 || *method != OP_GET_BY_ID8 || method[2] != owner ||
        method[1] != base || owner != base + 1 || *call != OP_CALL || call[1] != out || call[3] != 3 ||
        *store != OP_PUT_BY_VAL || store[3] != out) return 0;
    uint8_t costs[3];
    for (unsigned i = 0; i < 3; ++i) {
        const uint8_t *move = args + i * OP_LEN_MOV;
        if (*move != OP_MOV || move[1] != base + 2 + i) return 0;
        costs[i] = move[2];
    }

    /* Prove the three inputs to the minimum and the destination index. */
    const uint8_t *p = body;
    uint8_t text = p[2], delta = chained ? target : owner;
    uint8_t sum = chained ? base : base + 2, one = chained ? owner : base + 3;
    if (*p != OP_GET_BY_VAL || p[1] != delta || p[3] != index) return 0;
    p += OP_LEN_GET_BY_VAL;
    uint8_t different = p[1], key = p[2];
    if (*p != OP_STRICT_NEQ || p[3] != delta) return 0;
    p += OP_LEN_STRICT_NEQ;
    uint8_t prev = p[2], temp = p[OP_LEN_ADD + 1];
#define ROW_BINARY(op, dst, a, b) do { \
    if (*p != OP_##op || p[1] != (dst) || p[2] != (a) || p[3] != (b)) return 0; \
    p += OP_LEN_##op; \
} while (0)
#define ROW_LITERAL(op, dst) do { \
    if (*p != OP_##op || p[1] != (dst)) return 0; \
    p += OP_LEN_##op; \
} while (0)
    ROW_BINARY(ADD, sum, prev, index);
    ROW_BINARY(GET_BY_VAL, temp, view, sum);
    ROW_LITERAL(LOAD_ZERO, one);
    ROW_BINARY(SUB, delta, different, one);
    ROW_BINARY(ADD, costs[0], temp, delta);
    ROW_BINARY(ADD, sum, prev, index);
    ROW_LITERAL(LOAD_ONE, one);
    ROW_BINARY(ADD, sum, sum, one);
    ROW_BINARY(GET_BY_VAL, temp, view, sum);
    ROW_LITERAL(LOAD_ONE, delta);
    ROW_BINARY(ADD, costs[1], temp, delta);
    uint8_t curr = p[2];
    ROW_BINARY(ADD, sum, curr, index);
    ROW_BINARY(GET_BY_VAL, temp, view, sum);
    ROW_BINARY(ADD, costs[2], temp, delta);
    if (p != tail || (!chained && (temp != base || target != sum))) return 0;
    p = chained ? tail : call + OP_LEN_CALL;
    ROW_BINARY(ADD, target, curr, index);
    uint8_t step = chained ? base : one;
    ROW_LITERAL(LOAD_ONE, step);
    ROW_BINARY(ADD, target, target, step);
#undef ROW_LITERAL
#undef ROW_BINARY
    if (p != (chained ? min : store)) return 0;

    uint64_t seen = 0;
    const uint8_t used[] = {
        index, end, prev, curr, best_reg, text, key, view, different, costs[0], costs[1], costs[2],
        out, base, owner, base + 2, base + 3, base + 4, target, temp
    };
    /* In the separate-store form target and temp reuse the first argument
     * and callee registers. All other roles must remain distinct. */
    size_t count = chained ? sizeof used : sizeof used - 2;
    for (size_t j = 0; j < count; ++j) {
        if (used[j] >= 64 || (seen & (UINT64_C(1) << used[j]))) return 0;
        seen |= UINT64_C(1) << used[j];
    }
    *plan = (DistancePlan){
        .head = head, .inputs = {index, end, prev, curr, best_reg},
        .costs = {costs[0], costs[1], costs[2]}, .text = text, .key = key, .view = view,
        .global_ic = min[3], .method_ic = method[4], .base = base, .owner = owner,
        .out = out, .target = target, .different = different, .one = one, .temp = temp, .chained = chained,
    };
    return 1;
}

static __attribute__((noinline)) const uint8_t *distance_row(
    const VmState *vm, const uint8_t *cage, const Pic4 *ics, uint64_t *regs,
    const uint8_t *head, uint32_t *budget, DistancePlan *plan
) {
    const uint8_t *body = head + ROW_ENTER;
    if (head != plan->head && !prepare_distance(plan, head)) return body;
    uint32_t inputs[5];
    for (size_t j = 0; j < 5; ++j) {
        uint64_t x = regs[plan->inputs[j]];
        if (x >= UINT64_C(0x41e0000000000000) ||
            !decode_nonnegative_index(u64_to_f64(x), &inputs[j])) return body;
    }
    uint32_t start = inputs[0], limit = inputs[1], upper = inputs[2], lower = inputs[3], best = inputs[4];
    uint32_t last = (upper > lower ? upper : lower) + limit;
    if (start >= limit || last > 0x7fffffffu || *budget <= 1u || vm->gc_stress) return body;

    /* Only own data reads can be hoisted. A replacement, accessor or
     * bound function still executes at the original call site. */
    uint64_t math, callee, native;
    if (!inline_pic_get_own_props(cage, vm->global_obj, ics + plan->global_ic, &math) ||
        (math & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)math] != CELL_OBJECT ||
        !inline_pic_get_own_props(cage, (uint32_t)math, ics + plan->method_ic, &callee) ||
        (callee & PTAG_MASK) != PTAG_OBJECT) return body;
    memcpy(&native, cage + (uint32_t)callee, 8);
    if ((uint8_t)native != CELL_NATIVE_FN || (native >> 32) != BID_MATH_MIN) return body;
    uint32_t bound;
    memcpy(&bound, cage + (uint32_t)callee + OFF_NF_BOUND_CAP, 4);
    if (bound) return body;
    const uint8_t *s = one_byte_text(vm, cage, regs[plan->text], limit, 0x7fffffffu);
    const uint8_t *k = one_byte_text(vm, cage, regs[plan->key], 1, 1);
    uint8_t *bytes = writable_bytes(vm, cage, regs[plan->view], last);
    if (!s || !k || !bytes) return body;

    /* Read both upper cells before storing, including overlapping rows.
     * The next insertion uses the truncated byte, the best cost doesn't. */
    uint32_t i = start, replace = 0, remove = 0, insert = 0, result = 0, mismatch = 0;
    uint32_t stop = limit - start < *budget ? limit : start + *budget - 1u;
    uint8_t carry = bytes[lower + start];
    do {
        if (s[i] >= 128 || !vm->ascii_chars[s[i]]) break;
        mismatch = s[i] != *k;
        replace = bytes[upper + i] + mismatch;
        remove = bytes[upper + i + 1] + 1u;
        insert = carry + 1u;
        result = replace < remove ? replace : remove;
        if (insert < result) result = insert;
        carry = (uint8_t)result;
        bytes[lower + i + 1] = carry;
        if (result < best) best = result;
    } while (++i < stop);
    if (i == start) return body;
    /* Publish the last cell, including scratch registers. A character
     * miss or imminent refill resumes before the next character read. */
    *budget -= i - start;
    regs[plan->different] = ETAG_BOOL | mismatch;
    if (plan->chained) regs[plan->temp] = f64_to_u64((double)(insert - 1));
    regs[plan->base] = callee;
    regs[plan->owner] = math;
    regs[plan->base + 2] = regs[plan->costs[0]] = f64_to_u64((double)replace);
    regs[plan->base + 3] = regs[plan->costs[1]] = f64_to_u64((double)remove);
    regs[plan->base + 4] = regs[plan->costs[2]] = f64_to_u64((double)insert);
    regs[plan->out] = f64_to_u64((double)result);
    regs[plan->target] = f64_to_u64((double)(lower + i));
    if (!plan->chained) regs[plan->one] = f64_to_u64(1.0);
    regs[plan->inputs[4]] = f64_to_u64((double)best);
    regs[plan->inputs[0]] = f64_to_u64((double)i);
    return i == limit ? head + OP_LEN_JLESS8 + ROW_EXIT : body;
}
#endif
