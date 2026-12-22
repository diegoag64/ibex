/* @ref LLP 0001#3.4 — forward branches in a direct map. All displacements
 * are relative to the original instruction. Operand words hold scalars,
 * never a register value or object. Backedges retain their budget checks.
 *
 * A descriptor belongs to its first instruction only. The branch still
 * has its own entry, so other predecessors and re-entry run it normally. */
#ifdef IBEX_DIRECT_DISPATCH
enum {
    PRED_NONE, PRED_IMMEDIATE, PRED_NUMBER, PRED_OBJECT, PRED_TEXT,
    PRED_STRICT_NUM_L, PRED_STRICT_NUM_R, PRED_STRICT_WORD_L,
    PRED_STRICT_WORD_R, PRED_STRICT_TEXT, PRED_INT8, PRED_LOWER, PRED_UPPER,
    PRED_CMP_LT, PRED_CMP_LE, PRED_CMP_GT, PRED_CMP_GE,
    PRED_CHK_NUM_L, PRED_CHK_NUM_R, PRED_CHK_WORD_L, PRED_CHK_WORD_R, PRED_CHK_TEXT,
    PRED_LOOSE_NUM, PRED_LOOSE_TEXT, PRED_COUNT
};

enum {
    EDGE_NONE, EDGE_UNDEF, EDGE_NULL, EDGE_TRUE, EDGE_FALSE,
    EDGE_NUM_EQ, EDGE_NUM_LT, EDGE_NUM_GT, EDGE_NUM_LE, EDGE_NUM_GE,
    EDGE_LEN_EQ, EDGE_LEN_LT, EDGE_LEN_GT, EDGE_LEN_LE, EDGE_LEN_GE,
    EDGE_MOV_TRUTH, EDGE_MOV_NIL, EDGE_CELL_TRUTH, EDGE_CELL_NIL,
    EDGE_COUNT
};

enum {
    READ_NONE, READ_BOOL, READ_NIL, READ_TRUTH, READ_NUM, READ_STR,
    READ_WORD, READ_INT8, READ_LOWER, READ_GREATER, READ_LE, READ_GE, READ_COUNT
};

/* Identity compares suffice with any one immediate or object. Numbers
 * use IEEE equality against the other word (every tag is a quiet NaN).
 * Two strings require content equality even when both are heap pointers. */
IBEX_ALWAYS_INLINE int identity_word(uint64_t v) {
    return (v >= FIRST_TAG_BITS && v < PTAG_STRING) || v >= PTAG_OBJECT;
}
static unsigned strict_role(uint64_t a, uint64_t b) {
    if (a < FIRST_TAG_BITS) return PRED_STRICT_NUM_L;
    if (b < FIRST_TAG_BITS) return PRED_STRICT_NUM_R;
    if (identity_word(a)) return PRED_STRICT_WORD_L;
    if (identity_word(b)) return PRED_STRICT_WORD_R;
    if ((a & PTAG_MASK) == PTAG_STRING && (b & PTAG_MASK) == PTAG_STRING)
        return PRED_STRICT_TEXT;
    return PRED_NONE;
}
static unsigned truth_role(uint64_t v) {
    if (v - FIRST_TAG_BITS <= ETAG_TRUE - FIRST_TAG_BITS) return PRED_IMMEDIATE;
    if (v < FIRST_TAG_BITS) return PRED_NUMBER;
    if (v >= PTAG_OBJECT) return PRED_OBJECT;
    if ((v & PTAG_MASK) == PTAG_STRING) return PRED_TEXT;
    return PRED_NONE;
}

/* Follow only unconditional forward jumps. Stop before any step that
 * would overflow a displacement. */
static uint32_t advance_edge(const uint8_t *ip, uint32_t span) {
    for (unsigned depth = 0; depth < 3; ++depth) {
        const uint8_t *q = ip + span;
        int32_t rel = *q == OP_JMP8 ? (int8_t)q[1] : *q == OP_JMP ? rd_i16(q + 1) : 0;
        if (rel <= 0 || span + (uint32_t)rel > UINT16_MAX) break;
        span += (uint32_t)rel;
    }
    return span;
}

/* Low half is the false arm, high half the true arm. A zero word
 * declines the pair. Neither target can be zero on an admitted branch. */
static uint32_t branch_spans(
    const uint8_t *ip, const uint8_t *q, unsigned pos, int inverse
) {
    unsigned size = OP_LENGTHS[*q];
    int32_t rel = size == pos + 1 ? (int8_t)q[pos] : rd_i16(q + pos);
    if (rel <= 0) return 0;
    /* @ref LLP 0004#enumerable-record-comparisons — keep the taken
     * edge visible to the entry probe for paired field comparisons. */
    if ((*q == OP_JSTRICT_EQ || *q == OP_JSTRICT_EQ8) && q[rel] == OP_GET_GLOBAL_BY_ID8) return 0;
    /* Preserve row traversal and captured writes at the original loop test. */
    if (*q == OP_JLESS8 || *q == OP_JLESS_N8) {
        if (q[rel] == OP_GET_BY_VAL ||
            (rel == OP_LEN_JLESS8 + OP_LEN_JMP8 && q[OP_LEN_JLESS8] == OP_JMP8 &&
             q[rel] == OP_GET_BY_ID8)) return 0;
    }
    uint32_t prefix = (uint32_t)(q - ip);
    uint32_t taken = advance_edge(ip, prefix + (uint32_t)rel);
    uint32_t other = advance_edge(ip, prefix + size);
    return inverse ? (other << 16) | taken : (taken << 16) | other;
}

static __attribute__((noinline)) unsigned predicate_plan(
    const uint8_t *ip, const uint64_t *regs, uintptr_t *row
) {
    const uint8_t *q = ip;
    int invert = 0, stored_invert = 0;
    unsigned role = PRED_NONE, pos = 3;
    switch (*ip) {
    case OP_JFALSE: case OP_JFALSE8:
        invert = 1;
        IBEX_FALLTHROUGH;
    case OP_JTRUE: case OP_JTRUE8:
        role = truth_role(regs[ip[1]]); pos = 2;
        break;
    case OP_JLESS: case OP_JLESS8: case OP_JLESS_N: case OP_JLESS_N8:
        role = PRED_LOWER; break;
    case OP_JLE_N: case OP_JLE_N8:
        role = PRED_UPPER; break;
    case OP_JSTRICT_NEQ: case OP_JSTRICT_NEQ8:
        invert = 1;
        IBEX_FALLTHROUGH;
    case OP_JSTRICT_EQ: case OP_JSTRICT_EQ8:
        role = strict_role(regs[ip[1]], regs[ip[2]]);
        break;
    case OP_JSTRICT_NEQ_I8: case OP_JSTRICT_NEQ_I8_8:
        invert = 1;
        IBEX_FALLTHROUGH;
    case OP_JSTRICT_EQ_I8: case OP_JSTRICT_EQ_I8_8:
        role = PRED_INT8; break;
    default:
        q = ip + OP_LENGTHS[*ip]; pos = 2;
        if (*q != OP_JTRUE8 && *q != OP_JTRUE && *q != OP_JFALSE && *q != OP_JFALSE8) return 0;
        if (q[1] != ip[1]) return 0;
        invert = *q == OP_JFALSE || *q == OP_JFALSE8;
        switch (*ip) {
        case OP_LT: role = PRED_CMP_LT; break;
        case OP_LE: role = PRED_CMP_LE; break;
        case OP_GT: role = PRED_CMP_GT; break;
        case OP_GE: role = PRED_CMP_GE; break;
        case OP_STRICT_EQ: case OP_STRICT_NEQ: {
            unsigned v = strict_role(regs[ip[2]], regs[ip[3]]);
            if (v) role = v - PRED_STRICT_NUM_L + PRED_CHK_NUM_L;
            stored_invert = *ip == OP_STRICT_NEQ;
            break;
        }
        case OP_EQ: case OP_NEQ: {
            uint64_t a = regs[ip[2]], b = regs[ip[3]];
            if (a < FIRST_TAG_BITS && b < FIRST_TAG_BITS) role = PRED_LOOSE_NUM;
            if ((a & PTAG_MASK) == PTAG_STRING && (b & PTAG_MASK) == PTAG_STRING)
                role = PRED_LOOSE_TEXT;
            stored_invert = *ip == OP_NEQ;
            break;
        }
        default: return 0;
        }
    }
    if (!role) return 0;
    uint32_t spans = branch_spans(ip, q, pos, invert ^ stored_invert);
    if (!spans) return 0;
    /* Both successor displacements are relative to the verified PC.
     * Only a compare feeding a branch also stores an inversion flag. */
    if (OP_LENGTHS[*ip] < (ip == q ? 3 : 4)) return 0;
    row[1] = (uint16_t)spans;
    row[2] = spans >> 16;
    if (ip != q) row[3] = stored_invert;
    return role;
}

/* Word 1 holds two u16 displacements, a signed literal and the peer
 * register. Only one operand may be the destination of this load. */
static __attribute__((noinline)) unsigned train_edge(const uint8_t *ip, uintptr_t *row) {
    const uint8_t *q = ip + OP_LENGTHS[*ip];
    unsigned pos = 3, inverse = 0, mode = 0, peer = 0, id = ip[1], role = 0;
    int16_t imm = 0;
    switch (*q) {
    case OP_JSTRICT_NEQ: case OP_JSTRICT_NEQ8:
        inverse = 1;
        IBEX_FALLTHROUGH;
    case OP_JSTRICT_EQ: case OP_JSTRICT_EQ8:
        mode = 0; break;
    case OP_JLESS: case OP_JLESS8: case OP_JLESS_N: case OP_JLESS_N8:
        mode = 1; break;
    case OP_JLE_N: case OP_JLE_N8:
        mode = 3; break;
    case OP_JFALSE: case OP_JFALSE8:
        inverse = 1;
        IBEX_FALLTHROUGH;
    case OP_JTRUE: case OP_JTRUE8:
        pos = 2; mode = 5; break;
    case OP_JNOT_NULLISH: case OP_JNOT_NULLISH8:
        inverse = 1;
        IBEX_FALLTHROUGH;
    case OP_JNULLISH: case OP_JNULLISH8:
        pos = 2; mode = 6; break;
    default: return EDGE_NONE;
    }
    if (pos == 2) {
        if (q[1] != id) return EDGE_NONE;
        if (*ip == OP_LOAD_CELL) role = mode == 5 ? EDGE_CELL_TRUTH : EDGE_CELL_NIL;
        if (*ip == OP_MOV) role = mode == 5 ? EDGE_MOV_TRUTH : EDGE_MOV_NIL;
    } else {
        if (q[1] == id) peer = q[2];
        else if (q[2] == id) { peer = q[1]; if (mode) ++mode; }
        else return EDGE_NONE;
        if (peer == id) return EDGE_NONE;
        switch (*ip) {
        case OP_LOAD_UNDEF: if (!mode) role = EDGE_UNDEF; break;
        case OP_LOAD_NULL: if (!mode) role = EDGE_NULL; break;
        case OP_LOAD_TRUE: if (!mode) role = EDGE_TRUE; break;
        case OP_LOAD_FALSE: if (!mode) role = EDGE_FALSE; break;
        case OP_LOAD_ZERO: case OP_LOAD_ONE: case OP_LOAD_I8: case OP_LOAD_I16:
            imm = *ip == OP_LOAD_ZERO ? 0 : *ip == OP_LOAD_ONE ? 1 :
                *ip == OP_LOAD_I8 ? (int8_t)ip[2] : rd_i16(ip + 2);
            role = EDGE_NUM_EQ + mode;
            break;
        case OP_GET_LENGTH: role = EDGE_LEN_EQ + mode; break;
        default: return EDGE_NONE;
        }
    }
    if (!role) return EDGE_NONE;
    uint32_t spans = branch_spans(ip, q, pos, inverse);
    if (!spans) return EDGE_NONE;
    row[1] = (uint64_t)peer << 48 | (uint64_t)(uint16_t)imm << 32 | spans;
    return role;
}

/* A promoted load can feed a condition through word 3. Reuse the
 * shape and minimum-capacity test from arm64_get_promoted. */
IBEX_ALWAYS_INLINE int edge_field(const uint8_t *cage, uint64_t v, const uintptr_t *row, uint32_t *sv) {
    if ((v & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *obj = cage + (uint32_t)v;
    uint64_t header;
    memcpy(&header, obj, 8);
    if ((header - row[1]) & UINT64_C(0xffffffff800000ff)) return 0;
    *sv = rd_u32(obj + (uint32_t)row[2]);
    return *sv != SV_EMPTY;
}

static __attribute__((noinline)) unsigned after_field(
    const uint8_t *ip, uintptr_t *row, uint64_t sample
) {
    const uint8_t *q = ip + OP_LEN_GET_BY_ID8;
    unsigned pos = 2, inverse = 0, peer = 0, id = ip[1], role = READ_NONE;
    switch (*q) {
    case OP_JTRUE: case OP_JTRUE8: case OP_JFALSE: case OP_JFALSE8:
        if (q[1] != id) return READ_NONE;
        inverse = *q == OP_JFALSE || *q == OP_JFALSE8;
        role = sample >= ETAG_UNDEFINED && sample <= ETAG_TRUE ? READ_BOOL : READ_TRUTH;
        break;
    case OP_JNOT_NULLISH: case OP_JNOT_NULLISH8:
        inverse = 1;
        IBEX_FALLTHROUGH;
    case OP_JNULLISH: case OP_JNULLISH8:
        if (q[1] != id) return READ_NONE;
        role = READ_NIL;
        break;
    case OP_JSTRICT_NEQ_I8: case OP_JSTRICT_NEQ_I8_8:
        inverse = 1;
        IBEX_FALLTHROUGH;
    case OP_JSTRICT_EQ_I8: case OP_JSTRICT_EQ_I8_8:
        if (q[1] != id) return READ_NONE;
        pos = 3;
        peer = q[2];
        role = READ_INT8;
        break;
    case OP_JSTRICT_EQ: case OP_JSTRICT_EQ8: case OP_JSTRICT_NEQ: case OP_JSTRICT_NEQ8:
    case OP_JLESS: case OP_JLESS8: case OP_JLESS_N: case OP_JLESS_N8:
    case OP_JLE_N: case OP_JLE_N8:
        pos = 3;
        if (q[1] == id) peer = q[2];
        else if (q[2] == id) peer = q[1];
        else return READ_NONE;
        if (peer == id) return READ_NONE;
        if (*q == OP_JLE_N8 || *q == OP_JLE_N) role = q[1] == id ? READ_LE : READ_GE;
        else if (*q == OP_JLESS || *q == OP_JLESS8 || *q == OP_JLESS_N || *q == OP_JLESS_N8) {
            role = q[1] == id ? READ_LOWER : READ_GREATER;
        } else {
            inverse = *q == OP_JSTRICT_NEQ || *q == OP_JSTRICT_NEQ8;
            if (sample < FIRST_TAG_BITS) role = READ_NUM;
            else if ((sample & PTAG_MASK) == PTAG_STRING) role = READ_STR;
            else if (identity_word(sample)) role = READ_WORD;
        }
        break;
    default: return READ_NONE;
    }
    if (!role) return READ_NONE;
    uint32_t spans = branch_spans(ip, q, pos, inverse);
    if (!spans) return READ_NONE;
    row[3] = (uint64_t)peer << 32 | spans;
    return role;
}
#endif
