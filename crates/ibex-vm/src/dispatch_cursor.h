/* @ref LLP 0001#3.4 — an indexed loop can expose either successor of a
 * comparison as its body. Keep a scalar description at GetLength. The
 * other instructions retain independent entries for branches and retries. */
#ifdef IBEX_DIRECT_DISPATCH
enum CursorKind {
    CURSOR_PLAIN, CURSOR_READ, CURSOR_STEP, CURSOR_REF, CURSOR_REF_STEP, CURSOR_COUNT
};

typedef struct {
    uint16_t done, resume, get;
    uint8_t base, index, length, value, bump, copy;
    uint16_t reg_tag, slot_tag;
} Cursor;

_Static_assert(sizeof(Cursor) == (OP_LEN_GET_LENGTH - 1u) * sizeof(uintptr_t),
               "cursor occupies just the two GetLength operand words");

#if defined(__APPLE__)
#define CURSOR_SECTION __attribute__((section("__TEXT,__ibex_iter,regular,pure_instructions")))
#else
#define CURSOR_SECTION
#endif

/* Both forms below continue exactly when index < length. Other
 * predecessors of the get, the update or the move still run normally.
 * Existing row interpreters own their loop entries. */
static __attribute__((noinline)) CURSOR_SECTION enum CursorKind select_cursor(
    const FuncExecMeta *fm, const uint8_t *cage, const uint8_t *ip,
    const uint64_t *regs, uintptr_t *row
) {
    const uint8_t *test = ip + OP_LEN_GET_LENGTH;
    int taken;
    switch (*test) {
    case OP_JLESS: case OP_JLESS8: case OP_JLESS_N: case OP_JLESS_N8: taken = 1; break;
    case OP_JLE_N: case OP_JLE_N8: taken = 0; break;
    default: return CURSOR_PLAIN;
    }
    uint8_t base = ip[2], length = ip[1], index = test[2 - taken];
    if (test[1 + taken] != length || index == length || base == length || base == index)
        return CURSOR_PLAIN;
    uint32_t size = OP_LENGTHS[*test];
    int32_t rel = size == 4 ? (int8_t)test[3] : rd_i16(test + 3);
    if (rel <= 0) return CURSOR_PLAIN;
    const uint8_t *get = test + (taken ? (uint32_t)rel : size);
    if (*get != OP_GET_BY_VAL || get[2] != base || get[3] != index) return CURSOR_PLAIN;
    const uint8_t *p = get + OP_LEN_GET_BY_VAL;
    if ((*test == OP_JLESS8 || *test == OP_JLESS_N8) &&
        (fm->init_kind == EDIT_ROW || fm->init_kind == NULLISH_WALK ||
         (rel == ROW_ENTER && test[size] == OP_JMP8 &&
          (test[size + 1] == ROW_EXIT || *p == OP_LOAD_NULL))))
        return CURSOR_PLAIN;
    uint64_t receiver = regs[base];
    if ((receiver & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)receiver] != CELL_ARRAY)
        return CURSOR_PLAIN;

    Cursor c = {0};
    c.get = (uint16_t)(get - ip);
    c.done = (uint16_t)advance_edge(ip, OP_LEN_GET_LENGTH + (taken ? size : (uint32_t)rel));
    c.base = base;
    c.index = index;
    c.length = length;
    c.value = get[1];
    int step = *p == OP_ADD_I8_N && p[2] == index && p[3] == 1 &&
               c.value != index && p[1] != c.value;
    if (step) {
        c.bump = p[1];
        p += OP_LEN_ADD_I8_N;
        c.copy = c.value;
        if (*p == OP_MOV && p[2] == c.value) {
            c.copy = p[1];
            p += OP_LEN_MOV;
        }
    }
    c.resume = (uint16_t)advance_edge(ip, (uint32_t)(p - ip));
    unsigned role = range_role(receiver, regs[index], cage);
    if (role == RANGE_VALUE + STAG_OBJECT || role == RANGE_VALUE + STAG_STRING) {
        c.slot_tag = (uint16_t)(role - RANGE_VALUE);
        c.reg_tag = (uint16_t)((c.slot_tag == STAG_OBJECT ? PTAG_OBJECT : PTAG_STRING) >> 48);
    }
    memcpy(row + 1, &c, sizeof(c));
    if (c.reg_tag) return step ? CURSOR_REF_STEP : CURSOR_REF;
    return step ? CURSOR_STEP : CURSOR_READ;
}
#undef CURSOR_SECTION

/* @ref LLP 0007.025#23-hardware-fp-to-u32-index-decode-in-op_get_by_val--op_put_by_val — the live
 * length check can serve both operations only after an exact index proof.
 * Recheck the current backing on every hit. Keep GetByVal as the side
 * exit for a hole or accessor, before publishing the induction update. */
IBEX_ALWAYS_INLINE const uint8_t *cursor_next(
    const uint8_t *cage, const uint8_t *ip, uint64_t *regs, uintptr_t *row,
    int step, int reference, void *mixed
) {
    Cursor c;
    memcpy(&c, row + 1, sizeof(c));
    uint64_t receiver = regs[c.base];
    uint32_t index;
    if ((receiver & PTAG_MASK) != PTAG_OBJECT || !scan_index(regs[c.index], &index)) return NULL;
    const uint8_t *array = cage + (uint32_t)receiver;
    uint32_t meta = rd_u32(array);
    if ((uint8_t)meta != CELL_ARRAY) return NULL;
    uint32_t length = rd_u32(array + 4);
    regs[c.length] = f64_to_u64((double)length);
    if (index >= length) return ip + c.done;

    if ((meta & FLAG_ARRAY_HAS_INDEX_PROPS) || (meta >> 16) > 2u) return ip + c.get;
    uint32_t storage = rd_u32(array + OFF_ARR_STORAGE);
    if (!storage || index >= rd_u32(cage + storage + OFF_SVA_LEN)) return ip + c.get;
    const uint8_t *slots = cage + storage + OFF_SVA_SLOTS;
    uint64_t value;
    if (reference) {
        if (!(meta >> 16)) goto changed;
        uint32_t sv = rd_u32(slots + (size_t)index * 4u);
        if ((sv & STAG_MASK) != c.slot_tag) goto changed;
        value = ((uint64_t)c.reg_tag << 48) | (sv & ~STAG_MASK);
    } else if (meta >> 16) {
        uint32_t sv = rd_u32(slots + (size_t)index * 4u);
        if (sv == SV_EMPTY) return ip + c.get;
        value = unpack_sv(cage, sv);
    } else {
        double d;
        memcpy(&d, slots + (size_t)index * 8u, sizeof(d));
        value = f64_to_u64(d);
    }
    regs[c.value] = value;
    if (step) {
        regs[c.bump] = f64_to_u64((double)(index + 1u));
        regs[c.copy] = value;
    }
    return ip + c.resume;
changed:
    *row = (uintptr_t)mixed;
    return ip + c.get;
}
#endif
