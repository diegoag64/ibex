/* Pure numeric sequences in the compact interpreter. Included by dispatch.c. */
#ifdef IBEX_ARM64_INTERP_FAST_PATHS
/* @ref LLP 0007.022#2.4 — FMIN and FMAX propagate NaNs and choose
 * the prescribed sign of zero when their operands compare equal. */
IBEX_ALWAYS_INLINE double number_min_max(uint32_t bid, double a, double b) {
#if !defined(IBEX_JIT) && defined(__has_builtin)
#if __has_builtin(__builtin_elementwise_minimum) && __has_builtin(__builtin_elementwise_maximum)
    return bid == BID_MATH_MIN ? __builtin_elementwise_minimum(a, b)
                               : __builtin_elementwise_maximum(a, b);
#endif
#endif
    float64x2_t left = vdupq_n_f64(a);
    float64x2_t right = vdupq_n_f64(b);
    float64x2_t value = bid == BID_MATH_MIN ? vminq_f64(left, right) : vmaxq_f64(left, right);
    return vgetq_lane_f64(value, 0);
}

IBEX_ALWAYS_INLINE int inline_min_max(uint32_t bid, uint64_t a, uint64_t b, uint64_t *out) {
    if ((bid != BID_MATH_MIN && bid != BID_MATH_MAX) || a >= FIRST_TAG_BITS || b >= FIRST_TAG_BITS)
        return 0;
    *out = f64_to_u64(number_min_max(bid, u64_to_f64(a), u64_to_f64(b)));
    return 1;
}
#endif

#if defined(IBEX_ARM64_INTERP_FAST_PATHS) && !defined(IBEX_JIT) && !defined(IBEX_LASER_ARITH_DISPATCH)
#define IBEX_FAST_NUMERIC_STEPS
#include "dispatch_ascii_prefix.h"
#include "dispatch_edit_row.h"
#include "dispatch_interval.h"
#include "dispatch_nullish.h"
#include "dispatch_record_diff.h"
#endif

#if defined(IBEX_FAST_NUMERIC_STEPS) && !__FINITE_MATH_ONLY__
#define IBEX_ORDERED_ARITH 1
#else
#define IBEX_ORDERED_ARITH 0
#endif

/* @ref LLP 0001#3.1 — all tags are quiet NaNs. For +, -, * and /,
 * an ordered result proves both inputs were numbers. Leave the destination
 * untouched for NaN so the caller can distinguish coercion from a numeric NaN. */
IBEX_ALWAYS_INLINE int store_ordered(uint64_t *dst, double result) {
    if (__builtin_expect(result != result, 0)) return 0;
    memcpy(dst, &result, sizeof(result));
    return 1;
}

IBEX_ALWAYS_INLINE int numeric_pair(uint64_t a, uint64_t b) {
    if (IBEX_ORDERED_ARITH && __builtin_expect(!__builtin_isunordered(u64_to_f64(a), u64_to_f64(b)), 1))
        return 1;
    return (a < FIRST_TAG_BITS) & (b < FIRST_TAG_BITS);
}

IBEX_ALWAYS_INLINE int strict_eq_i8(uint64_t a, int8_t n) {
    return (IBEX_ORDERED_ARITH || a < FIRST_TAG_BITS) && u64_to_f64(a) == (double)n;
}

#ifdef IBEX_FAST_NUMERIC_STEPS

enum { RECORD_DIFF = 45 };

/* @ref LLP 0004#enumerable-record-comparisons — commit only the live
 * counter and the exact number of taken backedges on a complete hit. */
static __attribute__((noinline)) const uint8_t *compare_records(
    VmState *vm, uint8_t *cage, const FuncExecMeta *fm, const Pic4 *ics,
    const uint8_t *next, uint64_t *regs, const uint64_t *first, uint32_t *budget
) {
    if (next != fm->code + (fm->init_data >> 16)) return NULL;
    /* The second collection starts with the same global and method names. */
    const Pic4 *global = ics + next[*next == OP_GET_GLOBAL_BY_ID8 ? 3 : 4];
    const uint8_t *r = fm->loop_operands;
    uint8_t flags = r[7];
    if (!ibex_aot_record_differences(vm, cage, global, ics + r[4], r[5],
        regs[r[0]], flags & 8u ? ics + r[2] : NULL, regs[r[1]], flags & 16u ? ics + r[3] : NULL,
        flags & 4u ? vm->mod_strings[r[6]] : 0u, flags & 4u, flags & 3u,
        regs + (fm->init_data & 255u), budget, first)) return NULL;
    return next + ((fm->init_data >> 8) & 255u);
}

#define IBEX_EXPECT_ARRAY(test) __builtin_expect((test), 1)

_Static_assert(OP_LEN_ADD == OP_LEN_ADD_N && OP_LEN_SUB == OP_LEN_SUB_N &&
               OP_LEN_EQ == OP_LEN_STRICT_EQ && OP_LEN_MUL == OP_LEN_MUL_N,
               "numeric operand widths");
_Static_assert(OP_LEN_JSTRICT_EQ_I8_8 == OP_LEN_JSTRICT_NEQ_I8_8 &&
               OP_LEN_JTRUE8 == OP_LEN_JFALSE8 && OP_LEN_JLESS8 == OP_LEN_JLESS_N8 &&
               OP_LEN_GE == OP_LEN_GT && OP_LEN_GE == OP_LEN_LE && OP_LEN_GE == OP_LEN_LT,
               "numeric comparison widths");

/* @ref LLP 0007.001#3.2 — consecutive fixed-buffer reads. At each step
 * require a live cached data slot and a numeric immediate addition before
 * reusing the pointer. No callback, allocation or backedge can intervene. */
static __attribute__((noinline)) const uint8_t *dataview_reads(
    const VmState *vm, const uint8_t *cage, uint64_t *regs, const Pic4 *ics,
    uint64_t receiver, uint32_t bid, uint64_t index, uint64_t endian, uint8_t dst,
    const uint8_t *next
) {
    const uint8_t *base;
    uint32_t len;
    if (vm->gc_stress || !dataview_bytes(vm, cage, receiver, &base, &len) ||
        !dataview_read(base, len, bid, index, endian, regs + dst)) return NULL;

    while (*next == OP_GET_BY_ID8 && regs[next[2]] == receiver) {
        const uint8_t *add = next + OP_LEN_GET_BY_ID8;
        if (*add != OP_ADD_I8_N || add[2] == next[1] || regs[add[2]] >= FIRST_TAG_BITS) break;
        const uint8_t *call = add + OP_LEN_ADD_I8_N;
        int two = *call == OP_CALL_THIS2;
        if ((!two && *call != OP_CALL_THIS1) || call[2] != next[1] ||
            call[3] != next[2] || call[4] != add[1]) break;
        // The method and offset must survive until the call without changing other inputs.
        if (next[1] == next[2] || next[1] == add[1] || add[1] == next[2] ||
            (two && (next[1] == call[5] || add[1] == call[5]))) break;
        uint64_t fn, hdr;
        if (!inline_pic_get_obj(vm, cage, receiver, ics + next[4], &fn)) break;
        memcpy(&hdr, cage + (uint32_t)fn, 8);
        if ((uint8_t)hdr != CELL_NATIVE_FN) break;
        uint64_t off = f64_to_u64(u64_to_f64(regs[add[2]]) + (double)(int8_t)add[3]);
        uint64_t value, le = two ? regs[call[5]] : ETAG_UNDEFINED;
        if (!dataview_read(base, len, (uint32_t)(hdr >> 32), off, le, &value)) break;
        regs[next[1]] = fn;
        regs[add[1]] = off;
        regs[call[1]] = value;
        next = call + (two ? OP_LEN_CALL_THIS2 : OP_LEN_CALL_THIS1);
    }
    return next;
}

IBEX_ALWAYS_INLINE uint32_t interp_native_id(const uint8_t *cage, uint64_t callee) {
    if ((callee & PTAG_MASK) != PTAG_OBJECT) return 0;
    uint64_t hdr;
    memcpy(&hdr, cage + (uint32_t)callee, 8);
    return (uint8_t)hdr == CELL_NATIVE_FN ? (uint32_t)(hdr >> 32) : 0;
}

#include "dispatch_copy.h"

enum { EDIT_ROW = 33, INTERVAL = 34, NULLISH_WALK = 35 };

/* @ref LLP 0004#indexed-array-loops — an interior jump can enter JLess
 * without GetLength. Check its live operand and restore it last, after the
 * final absent entry has written all of its scratch registers in order. */
static __attribute__((noinline)) uint32_t nullish_walk(
    uint8_t *cage, const FuncExecMeta *fm, uint64_t *regs, const uint8_t *ip, uint32_t budget
) {
    const uint8_t *r = fm->loop_operands;
    uint64_t bound = regs[(fm->init_data >> 8) & 255u];
    uint64_t length = regs[ip[2]];
    if ((bound & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)bound] != CELL_ARRAY ||
        length != f64_to_u64((double)rd_u32(cage + (uint32_t)bound + 4))) return 0;
    int state = fm->init_data & 1u, check = fm->init_data & 2u;
    uint8_t index = ip[1];
    uint64_t last;
    uint32_t n = ibex_nullish_slots(cage, bound, regs[r[2]], regs[r[0]],
        check ? regs[r[5]] : ETAG_TRUE, regs[index], budget, state, &last);
    if (!n) return 0;
    if (state) regs[r[3]] = regs[r[4]] = ETAG_NULL;
    regs[r[1]] = last;
    if (check) {
        regs[r[6]] = ETAG_UNDEFINED;
        regs[r[7]] = ETAG_UNDEFINED;
    }
    regs[index] = f64_to_u64(u64_to_f64(regs[index]) + n);
    regs[ip[2]] = length;
    return n;
}

/* @ref LLP 0004#indexed-array-loops — both endpoints come from the
 * verified loop header. Its target Sub supplies the first destination. */
static __attribute__((noinline)) int search_interval(
    const VmState *vm, const uint8_t *cage, const FuncExecMeta *fm,
    uint64_t *regs, const uint8_t *ip, uint32_t *budget
) {
    uint32_t info = fm->init_data;
    if (fm->init_kind != INTERVAL || fm->code + (info >> 16) != ip) return 0;
    return ibex_interval_search(vm, cage, regs[(info >> 8) & 255u], regs[info & 255u],
        regs + ip[1], regs + ip[2], budget, regs, fm->loop_operands, ip[(int8_t)ip[3] + 1]);
}

/* @ref LLP 0004#byte-edit-distance-rows — verified operands, live base
 * values and caches. Leave at least one full column for the interpreter. */
static __attribute__((noinline)) uint32_t edit_row(
    VmState *vm, uint8_t *cage, const Pic4 *ics, const FuncExecMeta *fm,
    uint64_t *regs, uint32_t budget
) {
    const uint8_t *r = fm->loop_operands;
    uint32_t n = ibex_aot_edit_row(vm, cage, ics + ((fm->init_data >> 8) & 255u),
        ics + (fm->init_data & 255u), regs[r[0]], regs[r[1]], regs[r[2]], regs[r[3]],
        regs[r[4]], regs[r[5]], regs[r[6]], regs + r[7], budget, 1);
    if (n) regs[r[3]] = f64_to_u64(u64_to_f64(regs[r[3]]) + n);
    return n;
}

/* @ref LLP 0001#3.4 — keep the integer intermediate for adjacent shifts
 * and masks. Each operation still writes its own destination, including
 * temporaries visible when control enters later in the sequence. */
IBEX_ALWAYS_INLINE const uint8_t *try_store_sum(
    uint64_t *regs, uint8_t dst, uint64_t a, uint64_t b, const uint8_t *next
) {
    if (!IBEX_ORDERED_ARITH && (a >= FIRST_TAG_BITS || b >= FIRST_TAG_BITS)) return NULL;
    double sum = u64_to_f64(a) + u64_to_f64(b);
    if (IBEX_ORDERED_ARITH) {
        if (!store_ordered(regs + dst, sum)) return NULL;
    } else {
        regs[dst] = f64_to_u64(sum);
    }
    if (*next == OP_SHL_I8 && next[2] == dst) {
        uint32_t bits = (uint32_t)js_to_i32(sum) << (next[3] & 31u);
        regs[next[1]] = f64_to_u64((double)(int32_t)bits);
        next += OP_LEN_SHL_I8;
    }
    return next;
}

IBEX_ALWAYS_INLINE const uint8_t *xor_and_mask(
    uint64_t *regs, const uint8_t *ip, int32_t bits
) {
    regs[ip[1]] = f64_to_u64((double)bits);
    const uint8_t *mask = ip + OP_LEN_BIT_XOR;
    if (*mask != OP_BIT_AND || mask[3] != ip[1] || regs[mask[2]] >= FIRST_TAG_BITS) return mask;
    bits &= js_to_i32(u64_to_f64(regs[mask[2]]));
    regs[mask[1]] = f64_to_u64((double)bits);
    const uint8_t *next = mask + OP_LEN_BIT_AND;
    if (*next == OP_BIT_XOR && next[3] == mask[1] && regs[next[2]] < FIRST_TAG_BITS) {
        bits ^= js_to_i32(u64_to_f64(regs[next[2]]));
        regs[next[1]] = f64_to_u64((double)bits);
        next += OP_LEN_BIT_XOR;
    }
    return next;
}

/* The right and left shifts may use arbitrary counts. Reuse the source
 * only when it was a number and the first write did not replace it. */
IBEX_ALWAYS_INLINE const uint8_t *shift_pair(
    uint64_t *regs, const uint8_t *ip, uint32_t bits
) {
    for (;;) {
        uint32_t right = bits >> (ip[3] & 31u);
        regs[ip[1]] = f64_to_u64((double)right);
        const uint8_t *shl = ip + OP_LEN_USHR_I8;
        if (*shl != OP_SHL_I8 || shl[2] != ip[2] || ip[1] == ip[2]) return shl;
        uint32_t left = bits << (shl[3] & 31u);
        regs[shl[1]] = f64_to_u64((double)(int32_t)left);
        const uint8_t *join = shl + OP_LEN_SHL_I8;
        if (*join != OP_BIT_OR || join[2] != ip[1] || join[3] != shl[1] || join[2] == join[3]) {
            return join;
        }
        int32_t value = (int32_t)(left | right);
        regs[join[1]] = f64_to_u64((double)value);
        const uint8_t *next = join + OP_LEN_BIT_OR;
        if (*next == OP_BIT_XOR && next[3] == join[1] && regs[next[2]] < FIRST_TAG_BITS) {
            value ^= js_to_i32(u64_to_f64(regs[next[2]]));
            regs[next[1]] = f64_to_u64((double)value);
            next += OP_LEN_BIT_XOR;
        }
        if (*next != OP_USHR_I8 || regs[next[2]] >= FIRST_TAG_BITS) return next;
        bits = (uint32_t)js_to_i32(u64_to_f64(regs[next[2]]));
        ip = next;
    }
}

/* Register sets cover all 256 byte operands. Input registers must
 * survive each iteration unchanged, except the induction variable. */
typedef struct {
    uint64_t inputs[4], outputs[4];
    uint32_t start, count;
    uint8_t index;
} IndexScan;

IBEX_ALWAYS_INLINE void scan_mark(uint64_t *set, uint8_t reg) {
    set[reg >> 6] |= UINT64_C(1) << (reg & 63);
}

IBEX_ALWAYS_INLINE int scan_marked(const uint64_t *set, uint8_t reg) {
    return (set[reg >> 6] >> (reg & 63)) & 1u;
}

IBEX_ALWAYS_INLINE int scan_disjoint(const IndexScan *scan) {
    for (unsigned j = 0; j < 4; ++j) {
        if (scan->inputs[j] & scan->outputs[j]) return 0;
    }
    return 1;
}

IBEX_ALWAYS_INLINE int scan_index(uint64_t value, uint32_t *out) {
    return value < UINT64_C(0x41e0000000000000) && decode_nonnegative_index(u64_to_f64(value), out);
}

/* @ref LLP 0004#ascii-prefix-loops — consume only the empty default arm
 * of a switch on s.charCodeAt(i). The caller writes the length for the
 * next comparison, even when the length and code unit share a register. */
static __attribute__((noinline)) uint32_t scan_string_switch(
    const VmState *vm, const uint8_t *cage, const Pic4 *ics, uint64_t *regs,
    const uint8_t *head, uint32_t budget
) {
    const uint8_t *cmp = head + OP_LEN_GET_LENGTH;
    if (cmp[2] != head[1] || (int8_t)cmp[3] <= 0) return 0;
    const uint8_t *call = cmp + cmp[3];
    uint8_t str = head[2], len = head[1], idx = cmp[1];
    if (*call != OP_CALL_PROP1_8 || call[2] != str || call[3] != idx) return 0;
    uint8_t unit = call[1];
    if (len == idx || len == str || unit == idx || unit == str || idx == str) return 0;

    /* Only failed comparisons and forward jumps may lead to the increment.
     * A short backedge can reach at most 128 bytes. */
    const uint8_t *p = call + OP_LEN_CALL_PROP1_8;
    if (*p != OP_JSTRICT_EQ_I8_8) return 0;
    uint64_t cases[2] = {0, 0};
    do {
        if (p[1] != unit || p[2] > 127) return 0;
        cases[p[2] >> 6] |= UINT64_C(1) << (p[2] & 63u);
        p += OP_LEN_JSTRICT_EQ_I8_8;
    } while (p - head <= INT8_MAX && *p == OP_JSTRICT_EQ_I8_8);
    while (p - head <= INT8_MAX && *p == OP_JMP8 && (int8_t)p[1] > 0) p += p[1];
    if (*p != OP_INC_DEC || p[1] != idx || p[2] != idx || p[3] != 1) return 0;
    const uint8_t *edge = p + OP_LEN_INC_DEC;
    if (*edge != OP_JMP8 || edge + (int8_t)edge[1] != head) return 0;

    uint64_t text = regs[str], fn;
    uint32_t start;
    if ((text & PTAG_MASK) != PTAG_STRING || !scan_index(regs[idx], &start) ||
        !inline_pic_get_proto_synth(vm, cage, SYNTH_SHAPE_STRING, ics + call[5], &fn) ||
        interp_native_id(cage, fn) != BID_STRING_CHAR_CODE_AT) return 0;
    const uint8_t *sc = cage + (uint32_t)text, *data;
    uint32_t meta = rd_u32(sc), n, bytes;
    if (!str_raw_view(vm, cage, sc, meta, &data, &n, &bytes) || start >= n) return 0;

    uint32_t count = n - start;
    if (count > 256u) count = 256u;
    if (count >= budget) count = budget - 1;
    int wide = (meta & FLAG_TWO_BYTE) != 0;
    uint32_t i = 0;
    for (; i < count; ++i) {
        uint16_t c = wide ? rd_u16(data + 2u * (start + i)) : data[start + i];
        if (c < 128u && (cases[c >> 6] & (UINT64_C(1) << (c & 63u)))) break;
    }
    if (i) {
        uint32_t last = start + i - 1u;
        regs[unit] = f64_to_u64((double)(wide ? rd_u16(data + 2u * last) : data[last]));
        regs[idx] = f64_to_u64((double)(start + i));
    }
    return i;
}

/* @ref LLP 0001#3.4 — publish the shift before consuming an optional
 * constant offset. A missed view guard resumes at the indexed read. */
IBEX_ALWAYS_INLINE const uint8_t *shifted_read(
    const VmState *vm, const uint8_t *cage, uint64_t *regs, const uint8_t *next, double index, uint8_t dst
) {
    if (*next == OP_ADD_I8_N && next[2] == dst) {
        dst = next[1];
        index += (int8_t)next[3];
        regs[dst] = f64_to_u64(index);
        next += OP_LEN_ADD_I8_N;
    }

    /* @ref LLP 0007.025#2.3 — only exact nonnegative indices below 2^31. */
    uint32_t i;
    if (*next != OP_GET_BY_VAL || next[3] != dst || !scan_index(f64_to_u64(index), &i)) return next;
    uint64_t receiver = regs[next[2]], value;
    if ((receiver & PTAG_MASK) != PTAG_OBJECT) return next;
    const uint8_t *view = cage + (uint32_t)receiver;
    uint32_t meta = rd_u32(view);
    if ((uint8_t)meta != CELL_TYPED_ARRAY || i >= rd_u32(view + 4) ||
        !inline_ta_get(vm, cage, view, meta, i, &value)) return next;
    regs[next[1]] = value;
    return next + OP_LEN_GET_BY_VAL;
}

/* @ref LLP 0015#4.1 — both the fixed view and its live table entry
 * must cover the requested elements. These pointers never survive a poll. */
typedef struct {
    const uint8_t *bytes;
    uint32_t length;
    uint8_t kind, width;
} NumericView;

IBEX_ALWAYS_INLINE int fixed_view(
    const VmState *vm, const uint8_t *cage, uint64_t receiver, NumericView *out
) {
    if ((receiver & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *view = cage + (uint32_t)receiver;
    uint32_t meta = rd_u32(view);
    if ((meta & (0xffu | FLAG_TA_AUTO_LEN)) != CELL_TYPED_ARRAY || (meta >> 16) > 8) return 0;
    uint32_t ab = rd_u32(view + OFF_TA_BUFFER);
    if (!ab ||
        (rd_u32(cage + ab) & (255u | FLAG_AB_RESIZABLE | FLAG_AB_SHARED)) != CELL_ARRAY_BUFFER ||
        rd_u32(cage + ab + 16) != rd_u32(view + OFF_TA_EPT)) return 0;
    uint32_t available;
    if (!ept_resolve_typed_array_ro(vm, view, &out->bytes, &available)) return 0;
    out->kind = (uint8_t)(meta >> 16);
    out->length = rd_u32(view + 4);
    static const uint8_t widths[] = {1, 1, 1, 2, 2, 4, 4, 4, 8};
    out->width = widths[out->kind];
    return out->length <= available / out->width;
}

/* The fixed-view proof covers the entire readable range. Also require
 * write access to that same range before borrowing it for a batch. */
IBEX_ALWAYS_INLINE uint8_t *fixed_writable(
    const VmState *vm, const uint8_t *cage, uint64_t receiver, NumericView *out
) {
    if (!fixed_view(vm, cage, receiver, out)) return NULL;
    const uint8_t *view = cage + (uint32_t)receiver;
    uint8_t *data;
    uint32_t available;
    if ((rd_u32(view) & FLAG_FROZEN) || !ept_resolve_typed_array_rw(vm, view, &data, &available) ||
        data != out->bytes || out->length > available / out->width)
        return NULL;
    return data;
}

/* @ref LLP 0001#8 — bottom-up reduction of an indexed tree. Shift an
 * index toward zero and combine two children into each parent. On a
 * hit return the number of taken backedges, leaving one tick available. */
static __attribute__((noinline)) uint32_t reduce_parents(
    const VmState *vm, const uint8_t *cage, uint64_t *regs,
    const uint8_t *p, const uint8_t *latch, uint32_t budget
) {
    _Static_assert(OP_LEN_SHR_I8 == OP_LEN_USHR_I8 && OP_LEN_LOAD_ONE == OP_LEN_LOAD_ZERO,
                   "tree reduction operand widths");
    enum { BODY = OP_LEN_SHR_I8 + 2 * (OP_LEN_SHL_I8 + OP_LEN_GET_BY_VAL) +
                  OP_LEN_ADD_I8_N + OP_LEN_ADD + OP_LEN_PUT_BY_VAL };
    if (vm->gc_stress || budget <= 1 || latch - p < BODY) return 0;
    const uint8_t *left = p + OP_LEN_SHR_I8, *a = left + OP_LEN_SHL_I8;
    const uint8_t *right = a + OP_LEN_GET_BY_VAL, *off = right + OP_LEN_SHL_I8;
    const uint8_t *b = off + OP_LEN_ADD_I8_N, *sum = b + OP_LEN_GET_BY_VAL;
    const uint8_t *put = sum + OP_LEN_ADD, *limit = put + OP_LEN_PUT_BY_VAL;
    uint8_t i = latch[2], obj = put[1], stop = latch[1];
    if (p[1] != i || p[2] != i || !(p[3] & 31) || obj == i ||
        *left != OP_SHL_I8 || left[2] != i || *a != OP_GET_BY_VAL || a[2] != obj || a[3] != left[1] ||
        *right != OP_SHL_I8 || right[2] != i || right[3] != left[3] ||
        *off != OP_ADD_I8_N || off[2] != right[1] || (int8_t)off[3] <= 0 ||
        *b != OP_GET_BY_VAL || b[2] != obj || b[3] != off[1] ||
        (*sum != OP_ADD && *sum != OP_ADD_N) || sum[2] != a[1] || sum[3] != b[1] ||
        *put != OP_PUT_BY_VAL || put[2] != i || put[3] != sum[1] || stop == obj || stop == i)
        return 0;
    uint32_t lower;
    if (limit == latch) {
        if (!scan_index(regs[stop], &lower)) return 0;
    } else if (latch - limit == OP_LEN_LOAD_ONE && limit[1] == stop &&
               (*limit == OP_LOAD_ONE || *limit == OP_LOAD_ZERO)) {
        lower = *limit == OP_LOAD_ONE;
    } else if (latch - limit == OP_LEN_LOAD_I8 && limit[1] == stop && *limit == OP_LOAD_I8 &&
               (int8_t)limit[2] >= 0) {
        lower = limit[2];
    } else return 0;
    // The left value must survive the calculation of the right child.
    if (right[1] == a[1] || off[1] == a[1] || b[1] == a[1]) return 0;
    uint8_t writes[] = {left[1], a[1], right[1], off[1], b[1], sum[1]};
    for (unsigned k = 0; k < sizeof(writes); ++k)
        if (writes[k] == i || writes[k] == obj || (limit == latch && writes[k] == stop)) return 0;

    uint32_t node, up = p[3] & 31, down = left[3] & 31, delta = off[3];
    if (!scan_index(regs[i], &node) || node <= lower || (node >> up) > ((uint32_t)INT32_MAX >> down))
        return 0;
    NumericView view;
    uint8_t *data = fixed_writable(vm, cage, regs[obj], &view);
    // Positive shifts towards zero make the first pair the largest.
    if (!data || view.kind != 8 || ((node >> up) << down) + delta >= view.length) return 0;

    uint32_t child;
    double x, y;
    uint64_t result;
    uint32_t count = 0;
    do {
        node >>= up;
        child = node << down;
        memcpy(&x, data + 8ul * child, 8);
        memcpy(&y, data + 8ul * (child + delta), 8);
        result = f64_to_u64(x + y);
        memcpy(data + 8ul * node, &result, 8);
        ++count;
    } while (node > lower && count + 1 < budget);
    // Each trip overwrites every scratch register in the same order.
    regs[i] = f64_to_u64((double)node);
    regs[left[1]] = f64_to_u64((double)child);
    regs[a[1]] = f64_to_u64(x);
    regs[right[1]] = f64_to_u64((double)child);
    regs[off[1]] = f64_to_u64((double)(child + delta));
    regs[b[1]] = f64_to_u64(y);
    regs[sum[1]] = result;
    regs[stop] = f64_to_u64((double)lower);
    return count;
}

enum { COLUMN_DEPTH = 4, COLUMN_BATCH = 256, COLUMN_RUN = 16384 };

/* One condition that branches to the increment on a failed filter.
 * Register numbers describe the writes in bytecode order. A zero stride
 * means the unscaled index. A zero offset means no addition. */
typedef struct {
    NumericView view;
    double limit;
    uint32_t mask;
    uint8_t load, stride, scaled, index, value;
    int8_t offset;
    uint16_t test; // 256 for a branch without a boolean result.
    uint8_t cmp, take;
    uint8_t bit, selector, shift, masked;
} ColumnTest;

IBEX_ALWAYS_INLINE double column_value(const NumericView *col, uint32_t i) {
    const uint8_t *p = col->bytes;
    switch (col->kind) {
    case 0:
    case 2: return (double)p[i];
    case 1: return (double)(int8_t)p[i];
    case 3: return (double)rd_i16(p + 2ul * i);
    case 4: return (double)rd_u16(p + 2ul * i);
    case 5: return (double)rd_i32(p + 4ul * i);
    case 6: return (double)rd_u32(p + 4ul * i);
    case 7: {
        float v;
        memcpy(&v, p + 4ul * i, 4);
        return (double)v;
    }
    default: {
        double v;
        memcpy(&v, p + 8ul * i, 8);
        return v;
    }
    }
}

// Validate both the intermediate scale and the displaced last index.
// A checked first index remains valid when extending the right endpoint.
IBEX_ALWAYS_INLINE int column_covers(const ColumnTest *t, uint32_t row) {
    int64_t scaled = (int64_t)row * (t->stride ? t->stride : 1);
    int64_t index = scaled + t->offset;
    return scaled <= INT32_MAX && index <= INT32_MAX && index < t->view.length;
}

/* @ref LLP 0001#3.4 — accept only a linear typed read, an optional bit
 * test, and a forward branch to this exact latch. Check the union of all
 * writes against the index, bound, views and numeric comparison inputs.
 * A failed extension can conservatively restrict the optional output. */
static __attribute__((noinline)) const uint8_t *column_guard(
    const VmState *vm, const uint8_t *cage, const uint64_t *regs, const uint8_t *p,
    const uint8_t *latch, IndexScan *scan, ColumnTest *t
) {
    uint8_t i = scan->index, k = i;
    t->bit = *p == OP_LOAD_ONE;
    if (t->bit) {
        t->selector = p[1];
        scan_mark(scan->outputs, p[1]);
        p += OP_LEN_LOAD_ONE;
    }
    // Only the preceding scalar calculation may supply the typed index.
    t->stride = 0;
    if (*p == OP_LOAD_I8) {
        const uint8_t *mul = p + OP_LEN_LOAD_I8;
        if ((int8_t)p[2] <= 0 || (*mul != OP_MUL_N && *mul != OP_MUL) ||
            !((mul[2] == i && mul[3] == p[1]) || (mul[3] == i && mul[2] == p[1])))
            return NULL;
        scan_mark(scan->outputs, p[1]);
        scan_mark(scan->outputs, mul[1]);
        t->stride = p[2];
        t->load = p[1];
        t->scaled = k = mul[1];
        p = mul + OP_LEN_MUL_N;
    } else if (*p == OP_SHL_I8 && p[2] == i && (p[3] & 31u) <= 7u) {
        // The signed upper bound below rules out any wrapping shift.
        t->stride = 1u << (p[3] & 31u);
        t->load = t->scaled = k = p[1];
        scan_mark(scan->outputs, k);
        p += OP_LEN_SHL_I8;
    }
    t->offset = 0;
    if (*p == OP_ADD_I8_N && p[2] == k && p[3] != 0) {
        scan_mark(scan->outputs, p[1]);
        t->offset = (int8_t)p[3];
        t->index = k = p[1];
        p += OP_LEN_ADD_I8_N;
    }
    if (*p != OP_GET_BY_VAL || p[3] != k || p[2] == i || scan_marked(scan->outputs, p[2])) return NULL;
    int64_t first = (int64_t)scan->start * (t->stride ? t->stride : 1);
    if (first + t->offset < 0 || !fixed_view(vm, cage, regs[p[2]], &t->view) ||
        !column_covers(t, scan->start + scan->count - 1)) return NULL;
    scan_mark(scan->inputs, p[2]);
    scan_mark(scan->outputs, p[1]);
    t->value = k = p[1];
    p += OP_LEN_GET_BY_VAL;
    if (t->bit) {
        // The leading one must still be live when the mask is formed.
        if (*p != OP_SHL || p[2] != t->selector || p[3] != k || t->selector == k ||
            (t->stride && (t->selector == t->load || t->selector == t->scaled)) ||
            (t->offset && t->selector == t->index))
            return NULL;
        t->shift = p[1];
        scan_mark(scan->outputs, p[1]);
        p += OP_LEN_SHL;
        if (*p != OP_BIT_AND || (p[2] != t->shift && p[3] != t->shift)) return NULL;
        uint8_t mask = p[2] == t->shift ? p[3] : p[2];
        if (mask == i || regs[mask] >= FIRST_TAG_BITS) return NULL;
        t->mask = (uint32_t)js_to_i32(u64_to_f64(regs[mask]));
        t->masked = k = p[1];
        scan_mark(scan->outputs, p[1]);
        scan_mark(scan->inputs, mask);
        p += OP_LEN_BIT_AND;
    }

    t->cmp = *p;
    t->test = 256;
    // @ref LLP 0001#8 — an integer truth test is a zero comparison.
    // A raw float can be NaN, but the result of a bit mask cannot.
    if (*p == OP_JFALSE8 || *p == OP_JTRUE8) {
        if ((!t->bit && t->view.kind > 6) || p[1] != k || latch - p != (int8_t)p[2]) return NULL;
        t->cmp = OP_JSTRICT_EQ_I8_8;
        t->limit = 0;
        t->take = *p == OP_JFALSE8;
        p += OP_LEN_JTRUE8;
    } else if (*p == OP_JSTRICT_EQ_I8_8 || *p == OP_JSTRICT_NEQ_I8_8) {
        if (p[1] != k || latch - p != (int8_t)p[3]) return NULL;
        t->limit = (double)(int8_t)p[2];
        t->take = *p == OP_JSTRICT_EQ_I8_8;
        p += OP_LEN_JSTRICT_EQ_I8_8;
    } else {
        int direct = *p == OP_JLESS8 || *p == OP_JLESS_N8 || *p == OP_JLE_N8;
        if (direct) t->cmp = *p == OP_JLE_N8 ? OP_LE : OP_LT;
        else if (*p != OP_GE && *p != OP_GT && *p != OP_LT && *p != OP_LE) return NULL;
        uint8_t lhs = p[direct ? 1 : 2], limit = p[direct ? 2 : 3];
        if (lhs != k) {
            if (limit != k) return NULL;
            limit = lhs;
            t->cmp = t->cmp == OP_GE ? OP_LE : t->cmp == OP_GT ? OP_LT : t->cmp == OP_LT ? OP_GT : OP_GE;
        }
        if (limit == i || regs[limit] >= FIRST_TAG_BITS) return NULL;
        t->limit = u64_to_f64(regs[limit]);
        scan_mark(scan->inputs, limit);
        if (direct) {
            // Take the branch to the latch, or jump over one unconditional
            // exit to the latch. Neither form writes a boolean register.
            const uint8_t *jump = p + OP_LEN_JLESS8;
            t->take = latch - p == (int8_t)p[3];
            if (!t->take) {
                if (p[3] != OP_LEN_JLESS8 + OP_LEN_JMP8 || *jump != OP_JMP8 ||
                    latch - jump != (int8_t)jump[1]) return NULL;
                jump += OP_LEN_JMP8;
            }
            p = jump;
        } else {
            t->test = p[1];
            scan_mark(scan->outputs, p[1]);
            p += OP_LEN_GE;
            if ((*p != OP_JTRUE8 && *p != OP_JFALSE8) || p[1] != t->test || latch - p != (int8_t)p[2]) return NULL;
            t->take = *p == OP_JTRUE8;
            p += OP_LEN_JTRUE8;
        }
    }
    return p <= latch && scan_disjoint(scan) ? p : NULL;
}

// The two immediate strict tests use equality, with polarity in take.
IBEX_ALWAYS_INLINE int numeric_condition(uint8_t cmp, double val, double limit) {
    switch (cmp) {
    case OP_GE: return val >= limit;
    case OP_GT: return val > limit;
    case OP_LT: return val < limit;
    case OP_LE: return val <= limit;
    default: return val == limit;
    }
}

IBEX_ALWAYS_INLINE int column_compare(const ColumnTest *t, uint64_t *regs, double val) {
    if (t->bit) {
        uint32_t bits = 1u << ((uint32_t)js_to_i32(val) & 31u);
        if (regs) regs[t->shift] = f64_to_u64((double)(int32_t)bits);
        val = (double)(int32_t)(bits & t->mask);
        if (regs) regs[t->masked] = f64_to_u64(val);
    }
    int result = numeric_condition(t->cmp, val, t->limit);
    if (regs && t->test < 256) regs[t->test] = ETAG_BOOL | (unsigned)result;
    return result == t->take;
}

IBEX_ALWAYS_INLINE int column_skips(const ColumnTest *t, uint64_t *regs, uint32_t i) {
    if (t->bit) regs[t->selector] = UINT64_C(0x3ff0000000000000);
    if (t->stride) {
        // An immediate shift has no separate multiplier register.
        if (t->load != t->scaled) regs[t->load] = f64_to_u64((double)t->stride);
        i *= t->stride;
        regs[t->scaled] = f64_to_u64((double)i);
    }
    if (t->offset) {
        i += t->offset;
        regs[t->index] = f64_to_u64((double)i);
    }
    double val = column_value(&t->view, i);
    regs[t->value] = f64_to_u64(val);
    return column_compare(t, regs, val);
}

/* The low five bits of both signed and unsigned 32-bit elements already
 * give the JS shift distance. No conversion to a double is needed. */
IBEX_ALWAYS_INLINE uint32_t filter_words(const ColumnTest *t, uint32_t *rows, uint32_t count, int bit) {
    uint32_t n = 0, stride = t->stride ? t->stride : 1;
    uint32_t target = (uint32_t)(int32_t)t->limit;
#ifdef __clang__
#pragma clang loop unroll_count(4)
#endif
    for (uint32_t j = 0; j < count; ++j) {
        uint32_t row = rows[j];
        uint32_t i = row * stride + t->offset;
        uint32_t v = rd_u32(t->view.bytes + 4ul * i);
        if (bit) v = (1u << (v & 31u)) & t->mask;
        rows[n] = row;
        n += (v == target) != t->take;
    }
    return n;
}

/* Specialize a whole pass on the comparison, keeping ordered NaN
 * semantics for all four relational operators. */
IBEX_ALWAYS_INLINE uint32_t filter_doubles(
    const ColumnTest *t, uint32_t *rows, uint32_t count, uint8_t cmp
) {
    uint32_t n = 0, stride = t->stride ? t->stride : 1;
#ifdef __clang__
#pragma clang loop unroll_count(4)
#endif
    for (uint32_t j = 0; j < count; ++j) {
        uint32_t row = rows[j];
        uint32_t i = row * stride + t->offset;
        double val;
        memcpy(&val, t->view.bytes + 8ul * i, 8);
        rows[n] = row;
        n += numeric_condition(cmp, val, t->limit) != t->take;
    }
    return n;
}

/* The write cursor never passes the read cursor. Compact in place,
 * retaining the original row order. */
IBEX_ALWAYS_INLINE uint32_t column_filter(const ColumnTest *t, uint32_t *rows, uint32_t count) {
    if ((t->view.kind == 5 || t->view.kind == 6) &&
        (t->cmp == OP_JSTRICT_EQ_I8_8 || t->cmp == OP_JSTRICT_NEQ_I8_8)) {
        if (t->bit) return filter_words(t, rows, count, 1);
        if (t->view.kind == 5 || t->limit >= 0) return filter_words(t, rows, count, 0);
    }
    if (!t->bit && t->view.kind == 8) {
        switch (t->cmp) {
        case OP_GE: return filter_doubles(t, rows, count, OP_GE);
        case OP_GT: return filter_doubles(t, rows, count, OP_GT);
        case OP_LT: return filter_doubles(t, rows, count, OP_LT);
        case OP_LE: return filter_doubles(t, rows, count, OP_LE);
        default: return filter_doubles(t, rows, count, OP_JSTRICT_EQ_I8_8);
        }
    }
    uint32_t n = 0, stride = t->stride ? t->stride : 1;
    for (uint32_t j = 0; j < count; ++j) {
        uint32_t row = rows[j];
        uint32_t i = row * stride + t->offset;
        double val = column_value(&t->view, i);
        rows[n] = row;
        n += !column_compare(t, NULL, val);
    }
    return n;
}

/* Prove that writes to the entire index vector are independent of
 * reads. Views of the same buffer can have different element widths. */
IBEX_ALWAYS_INLINE uint8_t *column_destination(
    const VmState *vm, const uint8_t *cage, uint64_t receiver,
    const ColumnTest *tests, uint32_t depth, uint32_t end
) {
    NumericView dst;
    uint8_t *data = fixed_writable(vm, cage, receiver, &dst);
    if (!data || (dst.kind != 5 && dst.kind != 6) || end > dst.length) return NULL;
    for (uint32_t k = 0; k < depth; ++k) {
        const NumericView *src = &tests[k].view;
        uintptr_t a = (uintptr_t)src->bytes, b = (uintptr_t)data;
        if (a >= b ? a - b < 4ul * dst.length : b - a < (size_t)src->width * src->length)
            return NULL;
    }
    return data;
}

/* @ref LLP 0001#3.4 — read exactly the two validated elements, even
 * at the end of a strided view or when its base is unaligned. */
/* @ref LLP 0015#4.1 — each read covers either one proven double
 * or two adjacent words proven in bounds in the same fixed view. */
IBEX_ALWAYS_INLINE uint64x2_t filter_pair(const uint8_t *p, size_t step) {
    uint64_t a, b;
    memcpy(&a, p, 8);
    memcpy(&b, p + step, 8);
    return (uint64x2_t){a, b};
}

IBEX_ALWAYS_INLINE uint64x2_t filter_compare(float64x2_t a, float64x2_t b, uint8_t cmp) {
    switch (cmp) {
    case OP_GE: return vcgeq_f64(a, b);
    case OP_GT: return vcgtq_f64(a, b);
    case OP_LT: return vcltq_f64(a, b);
    case OP_LE: return vcleq_f64(a, b);
    default: return vceqq_f64(a, b);
    }
}

IBEX_ALWAYS_INLINE uint64_t group_mask(const uint32x4_t *group, uint32_t take) {
    // Each comparison lane is all ones or all zeroes. Keep one
    // byte of each, then pack adjacent bytes into pairs of nibbles.
    uint16x8_t lo = vuzp1q_u16(vreinterpretq_u16_u32(group[0]), vreinterpretq_u16_u32(group[1]));
    uint16x8_t hi = vuzp1q_u16(vreinterpretq_u16_u32(group[2]), vreinterpretq_u16_u32(group[3]));
    uint8x16_t bytes = vuzp1q_u8(vreinterpretq_u8_u16(lo), vreinterpretq_u8_u16(hi));
    uint8x8_t pairs = vshrn_n_u16(vreinterpretq_u16_u8(bytes), 4);
    uint64_t bits = vget_lane_u64(vreinterpret_u64_u8(pairs), 0);
    return (bits ^ (UINT64_C(0) - take)) & UINT64_C(0x1111111111111111);
}

IBEX_ALWAYS_INLINE int filter_integer(const ColumnTest *t) {
    return (t->view.kind == 5 || t->view.kind == 6) &&
        (t->cmp == OP_JSTRICT_EQ_I8_8 || t->cmp == OP_JSTRICT_NEQ_I8_8) &&
        (t->bit || t->view.kind == 5 || t->limit >= 0);
}

IBEX_ALWAYS_INLINE uint32x4_t filter_test(uint32x4_t v, const ColumnTest *t, int masked) {
    if (masked) {
        int32x4_t shifts = vreinterpretq_s32_u32(vandq_u32(v, vdupq_n_u32(31)));
        v = vandq_u32(vshlq_u32(vdupq_n_u32(1), shifts), vdupq_n_u32(t->mask));
    }
    return vceqq_u32(v, vdupq_n_u32((uint32_t)(int32_t)t->limit));
}

/* Keep both sets of results. A different predicate can run between
 * these two tests and needs the exact last row that reached it. */
IBEX_ALWAYS_INLINE void filter_two(
    const ColumnTest *lo, const ColumnTest *hi, uint64_t *low, uint64_t *high,
    uint32_t start, uint32_t count, int lbit, int hbit
) {
    uint32_t stride = 4;
    size_t step = stride * 4;
    const uint8_t *data = lo->view.bytes + (size_t)(start * stride + lo->offset) * 4;
    for (uint32_t i = 0; i < count; i += 16) {
        uint32x4_t l[4], h[4];
#pragma clang loop unroll(full)
        for (uint32_t j = 0; j < 4; ++j) {
            const uint8_t *p = data + (i + 4 * j) * step;
            uint32x4_t a = vreinterpretq_u32_u64(filter_pair(p, step));
            uint32x4_t b = vreinterpretq_u32_u64(filter_pair(p + 2 * step, step));
            l[j] = filter_test(vuzp1q_u32(a, b), lo, lbit);
            h[j] = filter_test(vuzp2q_u32(a, b), hi, hbit);
        }
        low[i / 16] = group_mask(l, lo->take);
        high[i / 16] = group_mask(h, hi->take);
    }
}

static __attribute__((noinline)) uint32_t adjacent_masks(
    const ColumnTest *tests, uint32_t start, uint32_t n, uint32_t depth, uint64_t *a, uint64_t *b
) {
    if (!filter_integer(tests) || tests->stride != 4) return 0;
    for (uint32_t k = 1; k < depth; ++k) {
        const ColumnTest *other = tests + k, *lo = tests, *hi = other;
        if (!filter_integer(other) || tests->view.bytes != other->view.bytes ||
            tests->view.length != other->view.length || tests->stride != other->stride) continue;
        int swap = tests->offset > other->offset;
        if (swap) {
            lo = other;
            hi = tests;
        }
        if (lo->offset + 1 != hi->offset) continue;
        uint64_t *l = swap ? b : a, *h = swap ? a : b;
        if (lo->bit && !hi->bit) filter_two(lo, hi, l, h, start, n, 1, 0);
        else if (hi->bit && !lo->bit) filter_two(lo, hi, l, h, start, n, 0, 1);
        else continue;
        return k;
    }
    return 0;
}

/* The comparison and element kind are constant over a pass. Each 16-row
 * block contributes one bit per four-bit field, in increasing row order. */
IBEX_ALWAYS_INLINE void filter_mask(
    const ColumnTest *t, uint64_t *words, uint32_t start, uint32_t count,
    uint32_t stride, uint8_t cmp, int bit, int fp
) {
    size_t step = stride * (fp ? 8u : 4u);
    const uint8_t *data = t->view.bytes + (size_t)(start * stride + t->offset) * t->view.width;
    for (uint32_t i = 0; i < count; i += 16) {
        uint32x4_t group[4];
#ifdef __clang__
#pragma clang loop unroll(full)
#endif
        for (uint32_t j = 0; j < 4; ++j) {
            const uint8_t *p = data + (i + 4 * j) * step;
            if (fp) {
                float64x2_t limit = vdupq_n_f64(t->limit);
                uint64x2_t a = filter_compare(vreinterpretq_f64_u64(filter_pair(p, step)), limit, cmp);
                uint64x2_t b = filter_compare(vreinterpretq_f64_u64(filter_pair(p + 2 * step, step)), limit, cmp);
                group[j] = vcombine_u32(vmovn_u64(a), vmovn_u64(b));
            } else {
                uint32x4_t v = {rd_u32(p), rd_u32(p + step), rd_u32(p + 2 * step), rd_u32(p + 3 * step)};
                group[j] = filter_test(v, t, bit);
            }
        }
        words[i / 16] &= group_mask(group, t->take);
    }
}

/* @ref LLP 0001#8 — test a prefix of columns on fixed, independent views.
 * Record the last row that would have reached each predicate before
 * intersecting its mask. The scalar path handles all remaining columns. */
static __attribute__((noinline)) uint32_t filter_prefix(
    const ColumnTest *tests, uint32_t start, uint32_t depth,
    uint32_t *rows, uint32_t *last, uint32_t *count, int store
) {
    uint32_t n = *count;
    if (n < 32 || (n & 15u)) return 0;
    uint64_t words[COLUMN_BATCH / 16], saved[COLUMN_BATCH / 16];
    uint32_t paired = adjacent_masks(tests, start, n, depth, words, saved);
    if (!paired) {
        for (uint32_t i = 0; i < n / 16; ++i) words[i] = UINT64_C(0x1111111111111111);
    }
    uint32_t live = n, used = 0;
    while (used < depth && live) {
        const ColumnTest *t = tests + used;
        uint32_t stride = t->stride ? t->stride : 1u;
        if (paired && (used == paired || !used)) {
            // The first comparison initialized words. Apply the other
            // half only when its turn in the expression arrives.
            if (used) {
                for (uint32_t j = 0; j < n / 16; ++j) words[j] &= saved[j];
            }
        } else if (filter_integer(t)) {
            if (t->bit) filter_mask(t, words, start, n, stride, 0, 1, 0);
            else filter_mask(t, words, start, n, stride, 0, 0, 0);
        } else if (t->view.kind == 8 && !t->bit) {
            switch (t->cmp) {
            case OP_GE: filter_mask(t, words, start, n, stride, OP_GE, 0, 1); break;
            case OP_GT: filter_mask(t, words, start, n, stride, OP_GT, 0, 1); break;
            case OP_LE: filter_mask(t, words, start, n, stride, OP_LE, 0, 1); break;
            case OP_LT: filter_mask(t, words, start, n, stride, OP_LT, 0, 1); break;
            default: filter_mask(t, words, start, n, stride, 0, 0, 1); break;
            }
        } else break;
        // A nonzero word holds row bits at positions 0, 4, ... 60.
        // Find the highest surviving row to bound the next pass.
        last[used++] = start + live - 1;
        uint32_t m = (live + 15) / 16;
        while (m && !words[m - 1]) --m;
        live = m ? 16 * m - (uint32_t)__builtin_clzll(words[m - 1]) / 4 : 0;
    }
    if (!used) return 0;
    if (!store && used == depth) {
        uint32_t total = 0;
        for (uint32_t i = 0; i < n / 16; ++i) total += (uint32_t)__builtin_popcountll(words[i]);
        *count = total;
        return used;
    }
    uint32_t out = 0;
    for (uint32_t i = 0; i < live; i += 16) {
        uint64_t bits = words[i / 16];
        while (bits) {
            rows[out++] = start + i + (uint32_t)__builtin_ctzll(bits) / 4;
            bits &= bits - 1;
        }
    }
    *count = out;
    return used;
}

/* @ref LLP 0015#4.1 — each read covers one entire validated row,
 * a double followed by two words. None of the bytes are padding. */
IBEX_ALWAYS_INLINE uint32x4_t record_matches(
    const uint8_t *p, uint32x4_t mask, uint32x4_t exclude, float64x2_t limit, uint8_t cmp
) {
    uint64x2_t x, y, z, w;
    memcpy(&x, p, 16);
    memcpy(&y, p + 16, 16);
    memcpy(&z, p + 32, 16);
    memcpy(&w, p + 48, 16);
    uint32x4_t a = vreinterpretq_u32_u64(vuzp2q_u64(x, y));
    uint32x4_t b = vreinterpretq_u32_u64(vuzp2q_u64(z, w));
    uint32x4_t fields = vuzp1q_u32(a, b);
    int32x4_t shifts = vreinterpretq_s32_u32(vandq_u32(fields, vdupq_n_u32(31)));
    uint32x4_t selected = vtstq_u32(vshlq_u32(vdupq_n_u32(1), shifts), mask);
    uint32x4_t excluded = vceqq_u32(vuzp2q_u32(a, b), exclude);
    uint64x2_t first = filter_compare(vreinterpretq_f64_u64(vuzp1q_u64(x, y)), limit, cmp);
    uint64x2_t last = filter_compare(vreinterpretq_f64_u64(vuzp1q_u64(z, w)), limit, cmp);
    uint32x4_t matches = vuzp1q_u32(vreinterpretq_u32_u64(first), vreinterpretq_u32_u64(last));
    return vandq_u32(vbicq_u32(selected, excluded), matches);
}

IBEX_ALWAYS_INLINE uint32_t select_records(
    const ColumnTest *lo, const ColumnTest *hi, const ColumnTest *number,
    uint32_t start, uint32_t count, uint32_t index, uint8_t *out, uint8_t cmp
) {
    const uint8_t *data = number->view.bytes + (size_t)(start * 2 + number->offset) * 8;
    float64x2_t limit = vdupq_n_f64(number->limit);
    // Exactly one bit is tested. Invert the mask for a test against zero.
    uint32x4_t mask = vdupq_n_u32(lo->take ? lo->mask : ~lo->mask);
    uint32x4_t exclude = vdupq_n_u32((uint32_t)(int32_t)hi->limit);
    uint8_t *dest = out + 4ul * index;
    for (uint32_t i = 0; i < count; i += 16) {
        uint32x4_t group[4];
#pragma clang loop unroll(full)
        for (unsigned j = 0; j < 4; ++j) {
            const uint8_t *p = data + (i + 4 * j) * 16;
            group[j] = record_matches(p, mask, exclude, limit, cmp);
        }
        uint64_t bits = group_mask(group, 0);
        while (bits) {
            uint32_t row = start + i + (uint32_t)__builtin_ctzll(bits) / 4;
            memcpy(dest, &row, 4);
            dest += 4;
            bits &= bits - 1;
        }
    }
    return (uint32_t)((dest - out) / 4);
}

/* @ref LLP 0001#8 — combine three filters in any order only when
 * the ordinary tail will overwrite every predicate's scratch registers.
 * The output has room for even the worst case of every row matching. */
static __attribute__((noinline)) uint32_t record_prefix(
    const ColumnTest *tests, uint32_t start, uint32_t total, uint32_t *index, uint32_t cap, uint8_t *out
) {
    if (!out || *index >= cap || cap - *index < total) return 0;
    const ColumnTest *lo = NULL, *hi = NULL, *number = NULL;
    for (unsigned i = 0; i < 3; ++i) {
        const ColumnTest *t = tests + i;
        if (t->view.bytes != tests->view.bytes) return 0;
        if (filter_integer(t) && t->stride == 4) {
            if (t->bit && t->limit == 0) lo = t;
            else if (!t->bit && t->take) hi = t;
            else return 0;
        } else if (t->view.kind == 8 && !t->bit && !t->take && t->stride == 2) number = t;
        else return 0;
    }
    if (!lo || !hi || !number || lo->offset + 1 != hi->offset ||
        lo->offset != 2 * number->offset + 2) return 0;
    uint32_t bulk = (total - 32) & ~15u;
    for (uint32_t i = start + total; ; ) {
        if (i == start + bulk) return 0;
        --i;
        unsigned k = 0;
        for (; k < 2; ++k) {
            const ColumnTest *t = tests + k;
            double v = column_value(&t->view, i * t->stride + t->offset);
            if (column_compare(t, NULL, v)) break;
        }
        if (k == 2) break;
    }
    switch (number->cmp) {
    case OP_GE: *index = select_records(lo, hi, number, start, bulk, *index, out, OP_GE); break;
    case OP_GT: *index = select_records(lo, hi, number, start, bulk, *index, out, OP_GT); break;
    case OP_LE: *index = select_records(lo, hi, number, start, bulk, *index, out, OP_LE); break;
    case OP_LT: *index = select_records(lo, hi, number, start, bulk, *index, out, OP_LT); break;
    default: return 0;
    }
    return bulk;
}

/* @ref LLP 0001#8 — batch a counter with an optional capacity guard
 * and an optional output[count] = index. No reads or calls can see a
 * partial result. Anything else must execute in the ordinary row order. */
static __attribute__((noinline)) uint32_t column_select(
    const VmState *vm, const uint8_t *cage, uint64_t *regs, const uint8_t *p,
    const uint8_t *latch, const IndexScan *scan, const ColumnTest *tests, uint32_t depth, uint32_t wanted
) {
    uint32_t cap = UINT32_MAX;
    const uint8_t *guard = p;
    if (*p == OP_JLESS8 || *p == OP_JLESS_N8) {
        const uint8_t *jump = p + OP_LEN_JLESS8;
        if (latch - jump < OP_LEN_JMP8 || p[3] != OP_LEN_JLESS8 + OP_LEN_JMP8 ||
            *jump != OP_JMP8 || (int8_t)jump[1] != latch - jump ||
            p[2] == scan->index || scan_marked(scan->outputs, p[2]) || !scan_index(regs[p[2]], &cap))
            return 0;
        p += p[3];
    }
    const uint8_t *add = *p == OP_PUT_BY_VAL ? p + OP_LEN_PUT_BY_VAL : p;
    if (latch - add != OP_LEN_ADD_I8_N || *add != OP_ADD_I8_N || add[1] != add[2] || add[3] != 1)
        return 0;
    uint8_t counter = add[1];
    uint32_t start;
    if (scan_marked(scan->inputs, counter) || scan_marked(scan->outputs, counter) ||
        !scan_index(regs[counter], &start) || (guard != p && (guard[1] != counter || guard[2] == counter)))
        return 0;
    // Share the input and output proofs over consecutive batches. If
    // any view is too short, retain the original single-batch proof.
    uint32_t total = wanted;
    for (uint32_t i = 0; i < depth && total > scan->count; ++i) {
        if (!column_covers(tests + i, scan->start + total - 1)) total = scan->count;
    }
    uint8_t *out = NULL;
    if (p != add) {
        if (p[2] != counter || p[3] != scan->index || p[1] == scan->index || p[1] == counter ||
            scan_marked(scan->outputs, p[1]))
            return 0;
        uint32_t end = start + total;
        out = column_destination(vm, cage, regs[p[1]], tests, depth, end < cap ? end : cap);
        if (!out && total != scan->count) {
            total = scan->count;
            end = start + total;
            out = column_destination(vm, cage, regs[p[1]], tests, depth, end < cap ? end : cap);
        }
        if (!out) return 0;
    }

    uint32_t rows[COLUMN_BATCH], last[COLUMN_DEPTH], reached = 0;
    const uint32_t limit = scan->start + total;
    uint32_t skip = depth == 3 && total >= 256
        ? record_prefix(tests, scan->start, total, &start, cap, out) : 0;
    for (uint32_t first = scan->start + skip; first < limit; first += COLUMN_BATCH) {
        uint32_t count = limit - first;
        if (count > COLUMN_BATCH) count = COLUMN_BATCH;
        uint32_t used = 0;
        // A single test that yields indices already compacts in one scalar pass.
        if (depth > 1 || !out) used = filter_prefix(tests, first, depth, rows, last, &count, out != NULL);
        if (!used) {
            for (uint32_t j = 0; j < count; ++j) rows[j] = first + j;
        }
        while (used < depth && count) {
            last[used] = rows[count - 1];
            count = column_filter(tests + used, rows, count);
            ++used;
        }
        // A later batch may never reach a deeper predicate. Its
        // final row from an earlier batch must then remain available.
        if (reached < used) reached = used;
        if (start < cap && count) {
            if (count > cap - start) count = cap - start;
            if (out) memcpy(out + 4ul * start, rows, 4ul * count);
            start += count;
        }
    }

    // The last row entering each successive condition cannot increase.
    // Replay only distinct prefixes, earliest row first, to preserve the
    // final writes even when two conditions share scratch registers.
    uint32_t next = 0;
    while (reached) {
        uint32_t row = last[--reached];
        if (row < next) continue;
        for (uint32_t k = 0; k <= reached; ++k) column_skips(tests + k, regs, row);
        next = row + 1;
    }
    regs[counter] = f64_to_u64((double)start);
    regs[scan->index] = f64_to_u64((double)limit);
    return total;
}

/* A matching row may increment a counter, optionally storing a value
 * first. Recheck the branch, index and view on every store. The output
 * can alias a later input element. No writes precede the final guard. */
static __attribute__((noinline)) int column_keep(
    const VmState *vm, uint8_t *cage, uint64_t *regs,
    const uint8_t *p, const uint8_t *latch, const IndexScan *scan
) {
    if (*p == OP_JLESS8 || *p == OP_JLESS_N8) {
        if (regs[p[1]] >= FIRST_TAG_BITS || regs[p[2]] >= FIRST_TAG_BITS || (int8_t)p[3] <= 0 ||
            p + p[3] > latch)
            return 0;
        p += u64_to_f64(regs[p[1]]) < u64_to_f64(regs[p[2]]) ? p[3] : OP_LEN_JLESS8;
    }
    if (p == latch) return 1;
    const uint8_t *add = *p == OP_PUT_BY_VAL ? p + OP_LEN_PUT_BY_VAL : p;
    if (*add != OP_ADD_I8_N || add + OP_LEN_ADD_I8_N != latch ||
        scan_marked(scan->inputs, add[1]) || regs[add[2]] >= FIRST_TAG_BITS)
        return 0;
    if (p != add) {
        uint64_t receiver = regs[p[1]];
        uint32_t k;
        if ((receiver & PTAG_MASK) != PTAG_OBJECT || !scan_index(regs[p[2]], &k)) return 0;
        uint8_t *view = cage + (uint32_t)receiver;
        uint32_t meta = rd_u32(view);
        if ((uint8_t)meta != CELL_TYPED_ARRAY || k >= rd_u32(view + 4)) return 0;
        uint32_t ab = rd_u32(view + OFF_TA_BUFFER);
        if (!ab || (rd_u32(cage + ab) & FLAG_AB_SHARED) ||
            !inline_ta_put(vm, cage, view, meta, k, regs[p[3]])) return 0;
    }
    regs[add[1]] = f64_to_u64(u64_to_f64(regs[add[2]]) + (double)(int8_t)add[3]);
    return 1;
}

IBEX_ALWAYS_INLINE int column_start(const uint8_t *p, uint8_t i) {
    if (*p == OP_LOAD_I8 || *p == OP_LOAD_ONE || *p == OP_SHL_I8) return 1;
    if (*p == OP_ADD_I8_N && p[2] == i && p[OP_LEN_ADD_I8_N] == OP_GET_BY_VAL) return 1;
    if (*p != OP_GET_BY_VAL || p[3] != i) return 0;
    uint8_t op = p[OP_LEN_GET_BY_VAL];
    return op == OP_JSTRICT_EQ_I8_8 || op == OP_JSTRICT_NEQ_I8_8 || op == OP_GE || op == OP_GT ||
           op == OP_LT || op == OP_LE || op == OP_ADD || op == OP_ADD_N;
}

/* A simple sum or sum of running totals over a numeric view. Preserve
 * binary64 rounding after every addition, including the secondary sum. */
static __attribute__((noinline)) int column_sum(
    const VmState *vm, const uint8_t *cage, uint64_t *regs,
    const uint8_t *first, const uint8_t *latch, IndexScan *scan
) {
    uint8_t src = first[2], value = first[1];
    const uint8_t *add = first + OP_LEN_GET_BY_VAL;
    if (first[3] != scan->index || add[3] != value) return 0;
    uint8_t sum = add[2], tmp = add[1];
    const uint8_t *p = add + OP_LEN_ADD;
    if (tmp != sum) {
        if (*p != OP_MOV || p[1] != sum || p[2] != tmp) return 0;
        p += OP_LEN_MOV;
    }
    scan_mark(scan->inputs, src);
    scan_mark(scan->outputs, value);
    scan_mark(scan->outputs, sum);
    scan_mark(scan->outputs, tmp);
    int cumulative = p != latch;
    uint8_t total = 0;
    if (cumulative) {
        if ((*p != OP_ADD && *p != OP_ADD_N) || p + OP_LEN_ADD != latch || p[1] != p[2] ||
            (p[3] != tmp && p[3] != sum)) return 0;
        total = p[1];
        if (scan_marked(scan->outputs, total) || regs[total] >= FIRST_TAG_BITS) return 0;
        scan_mark(scan->outputs, total);
    }
    if (sum == value || regs[sum] >= FIRST_TAG_BITS || !scan_disjoint(scan)) return 0;
    NumericView view;
    uint32_t end = scan->start + scan->count;
    if (!fixed_view(vm, cage, regs[src], &view) || end > view.length) return 0;

    double s = u64_to_f64(regs[sum]), t = cumulative ? u64_to_f64(regs[total]) : 0.0;
    double v = 0.0;
    for (uint32_t i = scan->start; i < end; ++i) {
        v = column_value(&view, i);
        s += v;
        if (cumulative) t += s;
    }
    regs[value] = f64_to_u64(v);
    regs[tmp] = f64_to_u64(s);
    if (tmp != sum) regs[sum] = regs[tmp];
    if (cumulative) regs[total] = f64_to_u64(t);
    regs[scan->index] = f64_to_u64((double)end);
    return 1;
}

/* @ref LLP 0001#8 — the incoming branch is paid. Reserve the last
 * iteration and fuel unit for dispatch. If the suffix needs an ordinary
 * handler, resume it with the index and all scratch values current. */
static __attribute__((noinline)) const uint8_t *column_walk(
    const VmState *vm, uint8_t *cage, uint64_t *regs,
    const uint8_t *first, const uint8_t *latch, uint32_t *budget
) {
    uint32_t i, bound;
    if (vm->gc_stress || *budget < 2 || !scan_index(regs[latch[1]], &i) ||
        !scan_index(regs[latch[2]], &bound) || i + 1 >= bound)
        return first;
    uint32_t n = bound - i - 1;
    if (n >= *budget) n = *budget - 1;
    uint32_t wanted = n > COLUMN_RUN ? COLUMN_RUN : n;
    if (n > COLUMN_BATCH) n = COLUMN_BATCH;
    IndexScan scan = {.index = latch[1], .start = i, .count = n};
    scan_mark(scan.inputs, latch[1]);
    scan_mark(scan.inputs, latch[2]);
    if (*first == OP_GET_BY_VAL) {
        uint8_t op = first[OP_LEN_GET_BY_VAL];
        if (op == OP_ADD || op == OP_ADD_N) {
            if (column_sum(vm, cage, regs, first, latch, &scan)) *budget -= n;
            return first;
        }
    }
    ColumnTest tests[COLUMN_DEPTH];
    const uint8_t *next = first;
    uint32_t depth = 0;
    for (; depth < COLUMN_DEPTH && next < latch; ++depth) {
        const uint8_t *p = column_guard(vm, cage, regs, next, latch, &scan, tests + depth);
        if (!p) break;
        next = p;
    }
    if (!depth) return first;
    // Amortize the extra output proof only over longer runs.
    if (n >= 8) {
        uint32_t steps = column_select(vm, cage, regs, next, latch, &scan, tests, depth, wanted);
        if (steps) {
            *budget -= steps;
            return first;
        }
    }
    // Separate branch sites let the CPU predict each condition independently.
    const uint32_t end = i + n;
    for (; i < end; ++i) {
        if (column_skips(tests, regs, i)) continue;
        if (depth > 1 && column_skips(tests + 1, regs, i)) continue;
        if (depth > 2 && column_skips(tests + 2, regs, i)) continue;
        if (depth > 3 && column_skips(tests + 3, regs, i)) continue;
        regs[latch[1]] = f64_to_u64((double)i);
        if (!column_keep(vm, cage, regs, next, latch, &scan)) break;
    }
    regs[latch[1]] = f64_to_u64((double)i);
    *budget -= i - scan.start;
    return i < end ? next : first;
}

IBEX_ALWAYS_INLINE const uint8_t *scan_bytes(
    const VmState *vm, const uint8_t *cage, uint64_t value, int64_t first, uint32_t *count
) {
    NumericView view;
    if (first < 0 || first >= INT32_MAX || !fixed_view(vm, cage, value, &view) ||
        (view.kind != 0 && view.kind != 2) || first >= view.length) return NULL;
    if (view.length > INT32_MAX) view.length = INT32_MAX;
    uint32_t available = view.length - (uint32_t)first;
    if (*count > available) *count = available;
    return view.bytes + first;
}

/* Read a[i], optionally adding a base and/or subtracting a distance.
 * Only the immediately preceding index calculation may feed the next.
 * Disallow the second operand overwriting the first operand's result. */
IBEX_ALWAYS_INLINE const uint8_t *scan_operand(
    const VmState *vm, const uint8_t *cage, const uint64_t *regs,
    const uint8_t **next, IndexScan *scan, uint8_t keep, uint8_t *dst
) {
    const uint8_t *p = *next;
    int64_t first = scan->start;
    uint8_t key = scan->index;
    if (*p == OP_ADD || *p == OP_ADD_N) {
        uint8_t base;
        if (p[2] == key) base = p[3];
        else if (p[3] == key) base = p[2];
        else return NULL;
        uint32_t offset;
        if (p[1] == keep || base == scan->index || !scan_index(regs[base], &offset)) return NULL;
        first += offset;
        scan_mark(scan->inputs, base);
        key = p[1];
        scan_mark(scan->outputs, key);
        p += OP_LEN_ADD;
    }
    if (*p == OP_SUB || *p == OP_SUB_N) {
        uint32_t offset;
        if (p[1] == keep || p[2] != key || p[3] == scan->index ||
            !scan_index(regs[p[3]], &offset)) return NULL;
        first -= offset;
        scan_mark(scan->inputs, p[3]);
        key = p[1];
        scan_mark(scan->outputs, key);
        p += OP_LEN_SUB;
    }
    if (*p != OP_GET_BY_VAL || p[1] == keep || p[3] != key || p[2] == scan->index) return NULL;
    scan_mark(scan->inputs, p[2]);
    scan_mark(scan->outputs, p[1]);
    *dst = p[1];
    *next = p + OP_LEN_GET_BY_VAL;
    return scan_bytes(vm, cage, regs[p[2]], first, &scan->count);
}

/* @ref LLP 0001#8 — a taken JTrue8 paid for the first backedge.
 * Skip further equal bytes only when the loop contains no other polls,
 * calls or stores. Re-execute the last match to publish all temporaries. */
static __attribute__((noinline)) uint32_t equal_byte_run(
    const VmState *vm, const uint8_t *cage, uint64_t *regs,
    const uint8_t *inc, const uint8_t *jump, uint32_t budget
) {
    uint8_t i = inc[1];
    if (inc[2] != i || inc[3] != 1 || budget <= 2) return 0;
    const uint8_t *test = inc + OP_LEN_ADD_I8_N;
    if ((*test != OP_JLESS8 && *test != OP_JLESS_N8) || test[1] != i || (int8_t)test[3] <= 0) return 0;
    uint32_t pos, stop;
    if (!scan_index(regs[i], &pos) || !scan_index(regs[test[2]], &stop) || pos + 2 >= stop) return 0;
    const uint8_t *p = test + test[3];
    if (p >= jump) return 0;
    IndexScan scan = { .index = i, .start = pos + 1, .count = stop - (pos + 1) };
    if (scan.count >= budget) scan.count = budget - 1;
    scan_mark(scan.inputs, i);
    scan_mark(scan.inputs, test[2]);
    uint8_t a, b;
    const uint8_t *lhs = scan_operand(vm, cage, regs, &p, &scan, i, &a);
    if (!lhs) return 0;
    const uint8_t *rhs = scan_operand(vm, cage, regs, &p, &scan, a, &b);
    if (!rhs || (*p != OP_EQ && *p != OP_STRICT_EQ) || p[2] != a || p[3] != b ||
        p + OP_LEN_EQ != jump || p[1] != jump[1]) return 0;
    scan_mark(scan.outputs, p[1]);
    if (!scan_disjoint(&scan)) return 0;

    uint32_t n = 0;
    while (scan.count - n >= 8) {
        uint64_t x, y;
        memcpy(&x, lhs + n, 8);
        memcpy(&y, rhs + n, 8);
        if (x != y) break;
        n += 8;
    }
    while (n < scan.count && lhs[n] == rhs[n]) ++n;
    if (n < 2) return 0;
    regs[i] = f64_to_u64((double)(pos + n - 1));
    return n - 1;
}

/* @ref LLP 0004#ascii-prefix-loops — the body reads a code unit with
 * charCodeAt(i++), tests its high bits and either counts it or appends
 * it at cursor++. A taken comparison already paid the first tick. */
static __attribute__((noinline)) uint32_t ascii_loop(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs,
    const uint8_t *get, const uint8_t *latch, uint32_t budget
) {
    const uint8_t *mov = get + OP_LEN_GET_BY_ID8;
    if (*mov != OP_MOV) return 0;
    const uint8_t *inc = mov + OP_LEN_MOV;
    if (*inc != OP_ADD_I8_N) return 0;
    const uint8_t *call = inc + OP_LEN_ADD_I8_N;
    if (*call != OP_CALL_THIS1) return 0;
    const uint8_t *load = call + OP_LEN_CALL_THIS1;
    if (*load != OP_LOAD_CONST_F64) return 0;
    const uint8_t *mask = load + OP_LEN_LOAD_CONST_F64;
    if (*mask != OP_BIT_AND) return 0;
    const uint8_t *test = mask + OP_LEN_BIT_AND;
    if (*test != OP_JSTRICT_NEQ_I8_8 && *test != OP_JSTRICT_NEQ_I8) return 0;

    uint8_t index = latch[1], limit = latch[2], string = get[2], old = mov[1], unit = call[1];
    if (mov[2] != index || old == get[1] || inc[1] != index || inc[2] != old || inc[3] != 1 ||
        call[2] != get[1] || call[3] != string || call[4] != old || load[1] == unit ||
        mask[2] != unit || mask[3] != load[1] || test[1] != mask[1] || test[2] != 0 ||
        vm->consts[rd_u16(load + 2)] != (double)UINT32_C(0xffffff80)) return 0;

    const uint8_t *step = test + OP_LENGTHS[*test], *jump;
    uint8_t cursor, dest = 0;
    int copy = *step == OP_INC_DEC;
    if (copy) {
        const uint8_t *advance = step + OP_LEN_INC_DEC;
        if (*advance != OP_INC_DEC) return 0;
        const uint8_t *put = advance + OP_LEN_INC_DEC;
        uint8_t key = step[1];
        cursor = step[2];
        if (step[3] != 0 || advance[1] != cursor || advance[2] != key || advance[3] != 1 ||
            *put != OP_PUT_BY_VAL || put[2] != key || put[3] != unit ||
            key == unit || mask[1] == unit) return 0;
        dest = put[1];
        jump = put + OP_LEN_PUT_BY_VAL;
    } else {
        if (*step != OP_ADD_I8_N || step[1] != step[2] || step[3] != 1) return 0;
        cursor = step[1];
        jump = step + OP_LEN_ADD_I8_N;
    }
    if (cursor == index || cursor == limit || jump >= latch ||
        !((*jump == OP_JMP8 && (int8_t)jump[1] == latch - jump) ||
          (*jump == OP_JMP && rd_i16(jump + 1) == latch - jump))) return 0;

    // Temporaries can overlap each other but must leave the loop inputs intact.
    uint64_t temps[4] = {0}, keep[4] = {0};
    scan_mark(temps, get[1]);
    scan_mark(temps, old);
    scan_mark(temps, unit);
    scan_mark(temps, load[1]);
    scan_mark(temps, mask[1]);
    scan_mark(keep, string);
    scan_mark(keep, index);
    scan_mark(keep, limit);
    scan_mark(keep, cursor);
    if (copy) {
        scan_mark(temps, step[1]);
        scan_mark(keep, dest);
    }
    for (int k = 0; k < 4; ++k) if (keep[k] & temps[k]) return 0;

    // Replay the last unit to publish every temporary before a possible refill.
    uint32_t n = ibex_aot_ascii_prefix(vm, cage, ics + get[4], regs[string], regs[index],
        regs[limit], regs[cursor], copy ? regs[dest] : ETAG_UNDEFINED, budget, copy, 1);
    if (n) {
        regs[index] = f64_to_u64(u64_to_f64(regs[index]) + n);
        regs[cursor] = f64_to_u64(u64_to_f64(regs[cursor]) + n);
    }
    return n;
}
#else
#define IBEX_EXPECT_ARRAY(test) (test)
#endif
