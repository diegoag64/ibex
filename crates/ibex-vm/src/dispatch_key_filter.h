/* @ref LLP 0032.003#2.3 — these plans contain only immutable bytecode operands. */
typedef struct {
    const uint8_t *head, *exit;
    uint64_t args;
} PrefixPlan;

/* @ref LLP 0032.003#2.3 — the jump skips one increment. Keep these
 * widths with the loop decoder, separate from the preceding addition. */
IBEX_ALWAYS_INLINE int starts_prefix_loop(const uint8_t *jump) {
    return *jump == OP_JMP8 && jump[1] == OP_LEN_JMP8 + OP_LEN_ADD_I8_N;
}

/* @ref LLP 0032.003#2.3 — the first jump targets the test. Prove the
 * entire body before caching its register layout for this dispatch. */
static __attribute__((noinline)) int prepare_prefix(PrefixPlan *plan, const uint8_t *jump) {
    const uint8_t *inc = jump + OP_LEN_JMP8;
    if (*inc != OP_ADD_I8_N || inc[1] != inc[2] || inc[3] != 1) return 0;
    const uint8_t *test = inc + OP_LEN_ADD_I8_N;
    if (*test != OP_JLESS8 || test[1] != inc[1] || (int8_t)jump[1] != test - jump) return 0;
    const uint8_t *end = test + OP_LEN_JLESS8;
    if (*end != OP_JMP8) return 0;
    const uint8_t *sum = end + OP_LEN_JMP8;
    /* The unconditional jump may terminate the function. Prove the
     * taken edge reaches sum before inspecting its opcode or operands. */
    if ((int8_t)test[3] != sum - test || *sum != OP_ADD_N || sum[3] != inc[1]) return 0;
    const uint8_t *left = sum + OP_LEN_ADD_N;
    if (*left != OP_GET_BY_VAL || left[3] != sum[1]) return 0;
    const uint8_t *right = left + OP_LEN_GET_BY_VAL;
    if (*right != OP_GET_BY_VAL || right[3] != inc[1]) return 0;
    const uint8_t *eq = right + OP_LEN_GET_BY_VAL;
    if (*eq != OP_JSTRICT_EQ8 || eq[1] != left[1] || eq[2] != right[1] ||
        (int8_t)eq[3] != inc - eq) return 0;
    const uint8_t *exit = eq + OP_LEN_JSTRICT_EQ8;
    if ((int8_t)end[1] != exit - end) return 0;
    uint8_t args[] = {left[2], right[2], sum[2], inc[1], test[2], sum[1], left[1], right[1]};
    uint64_t packed = 0;
    for (unsigned j = 0; j < 8; j++) {
        for (unsigned k = 0; k < j; k++) if (args[j] == args[k]) return 0;
        packed |= (uint64_t)args[j] << (8 * j);
    }
    *plan = (PrefixPlan){jump, exit, packed};
    return 1;
}

typedef struct {
    const uint8_t *head, *accept;
    uint64_t inputs, outputs;
    PrefixLookup lookup;
} KeyFilterPlan;

static void prepare_lookup(KeyFilterPlan *);

/* @ref LLP 0032.003#2.3 — verify the complete rejection path here.
 * The caller commits LoadTrue before running the shared scan. A partial
 * scan leaves the done flag set for the next IterNext. */
static __attribute__((noinline)) int prepare_filter(KeyFilterPlan *plan, const uint8_t *ip) {
    const uint8_t *step = ip + OP_LEN_LOAD_TRUE;
    const uint8_t *clear = step + OP_LENGTHS[*step];
    if (*clear != OP_LOAD_FALSE || clear[1] != ip[1]) return 0;
    const uint8_t *mov = clear + OP_LEN_LOAD_FALSE;
    if (*mov == OP_JMP8 && (int8_t)mov[1] > 0) mov += mov[1];
    if (*mov != OP_MOV || mov[2] != step[1]) return 0;

    const uint8_t *skip = mov + OP_LEN_MOV;
    int exclude = (*skip == OP_JSTRICT_EQ || *skip == OP_JSTRICT_EQ8) && skip[1] == mov[1];
    const uint8_t *read = exclude ? skip + OP_LENGTHS[*skip] : skip;
    if (*read != OP_GET_BY_VAL) return 0;
    const uint8_t *key = read + OP_LEN_GET_BY_VAL;
    if (*key != OP_GET_BY_IDX || key[2] != mov[1]) return 0;
    const uint8_t *ne = key + OP_LEN_GET_BY_IDX;
    if ((*ne != OP_JSTRICT_NEQ && *ne != OP_JSTRICT_NEQ8) ||
        ne[1] != read[1] || ne[2] != key[1] || read[1] == key[1] || read[1] == mov[1]) return 0;
    int32_t offset = *ne == OP_JSTRICT_NEQ ? rd_i16(ne + 3) : (int8_t)ne[3];
    if (offset <= 0) return 0;
    const uint8_t *reject = ne + offset;
    if (exclude) {
        int32_t empty = *skip == OP_JSTRICT_EQ ? rd_i16(skip + 3) : (int8_t)skip[3];
        if (skip + empty != reject) return 0;
    }
    if (*reject != OP_JTRUE && *reject != OP_JTRUE8) return 0;
    const uint8_t *back = reject + OP_LENGTHS[*reject];
    if (*back != OP_JMP && *back != OP_JMP8) return 0;
    int32_t edge = *back == OP_JMP ? rd_i16(back + 1) : (int8_t)back[1];
    if (back + edge != ip) return 0;

    /* Only the first six inputs and the first five outputs are register
     * numbers. The remaining bytes encode the index and optional test. */
    uint8_t inputs[8] = {step[2], step[3], read[2], read[3], exclude ? skip[2] : step[2], reject[1], key[3], 0};
    uint8_t outputs[8] = {ip[1], step[1], mov[1], read[1], key[1], exclude, 0, 0};
    for (unsigned j = 0; j < 5; j++) {
        if (j && outputs[j] == outputs[0]) return 0;
        for (unsigned k = 0; k < 6; k++) if (outputs[j] == inputs[k]) return 0;
    }
    uint64_t in = 0, out = 0;
    for (unsigned j = 0; j < 8; j++) {
        in |= (uint64_t)inputs[j] << (8 * j);
        out |= (uint64_t)outputs[j] << (8 * j);
    }
    *plan = (KeyFilterPlan){ip, ne + OP_LENGTHS[*ne], in, out, {0}};
    prepare_lookup(plan);
    return 1;
}

/* @ref LLP 0032.003#2.3 — the accepted key may bound an indexed string
 * comparison and supply a Map lookup. Verify this separately so a miss
 * can always resume after the filter without advancing another key. */
static __attribute__((noinline)) void prepare_lookup(KeyFilterPlan *p) {
    if (p->inputs >> 48) return; /* filter compared character zero */
    const uint8_t *g = p->accept;
    if (*g != OP_GET_GLOBAL_BY_ID8) return;
    const uint8_t *method = g + OP_LEN_GET_GLOBAL_BY_ID8;
    if (*method != OP_GET_BY_ID8 || method[2] != g[1]) return;
    const uint8_t *sub = method + OP_LEN_GET_BY_ID8;
    if (*sub != OP_SUB || sub[3] != (uint8_t)(p->inputs >> 24)) return;
    const uint8_t *size = sub + OP_LEN_SUB;
    if (*size != OP_GET_LENGTH || size[2] != (uint8_t)(p->outputs >> 16) ||
        size[2] == (uint8_t)(p->outputs >> 32)) return;
    const uint8_t *call = size + OP_LEN_GET_LENGTH;
    if (*call != OP_CALL_THIS2 || call[2] != method[1] || call[3] != g[1] ||
        call[4] != sub[1] || call[5] != size[1]) return;
    const uint8_t *one = call + OP_LEN_CALL_THIS2;
    if (*one != OP_LOAD_ONE) return;
    const uint8_t *jump = one + OP_LEN_LOAD_ONE;
    PrefixPlan scan;
    if (!starts_prefix_loop(jump) || !prepare_prefix(&scan, jump)) return;
    const uint8_t *get = scan.exit;
    if (*get != OP_CALL_PROP1_8 || get[3] != size[2]) return;
    /* The eight operands of the comparison must be exactly the values
     * defined above. Its temporaries and the lookup cannot alias inputs. */
    uint8_t regs[] = {p->inputs >> 16, size[2], sub[3], one[1], call[1], sub[1],
                      g[1], method[1], sub[2], size[1], get[2], get[1]};
    for (unsigned i = 0; i < sizeof(regs); ++i) {
        if (i < 8 && (uint8_t)(scan.args >> (8 * i)) != regs[i]) return;
        for (unsigned j = 0; j < i; ++j) if (regs[i] == regs[j]) return;
    }
    const uint8_t *len = get + OP_LENGTHS[*get];
    if (*len != OP_GET_LENGTH || len[2] != size[2] || len[1] != method[1]) return;
    const uint8_t *test = len + OP_LEN_GET_LENGTH;
    if (*test != OP_JSTRICT_NEQ8 || test[1] != one[1] || test[2] != len[1]) return;
    const uint8_t *mv = test + OP_LEN_JSTRICT_NEQ8;
    if (*mv != OP_MOV || mv[1] != get[2] || mv[2] != get[1]) return;
    const uint8_t *next = mv + OP_LEN_MOV;
    if (*next != OP_JMP8 || (int8_t)next[1] <= 0) return;
    const uint8_t *add = next + next[1];
    if (*add != OP_ADD_N || add[1] != sub[3] || add[2] != sub[3] || add[3] != one[1]) return;
    p->lookup = (PrefixLookup){add + OP_LEN_ADD_N, scan.args, g[3], method[4], sub[2],
                               size[1], get[2], get[5], get[1]};
}
