/* @ref LLP 0001#3.4 — direct string operations. Only the instruction's
 * operand words may change. A failed guard returns to its original opcode.
 * No address or heap offset survives in a trained site. */
#ifdef IBEX_FAST_NUMERIC_STEPS
#include "dispatch_string_copy.h"

_Static_assert(OP_LEN_ADD == 4 && OP_LEN_LOAD_STR8 >= 3 && OP_LEN_LOAD_STR16 >= 3,
               "scalar string descriptors fit the direct map");

enum { PIECE_REG, PIECE_LITERAL, PIECE_SLOT, PIECE_CELL, PIECE_CAPTURE };

/* The first Add owns four 32-bit source descriptors, the count, resume
 * distance, one temporary register and a miss counter. The accumulator is
 * overwritten in place. An overwritten register can never supply another
 * source, except for the accumulator as the left operand of Add. */
static __attribute__((noinline)) unsigned plan_additions(const uint8_t *ip, uintptr_t *words) {
    uint32_t parts[4] = {0};
    const uint8_t *p = ip + OP_LEN_ADD;
    unsigned dst = ip[1], temp = 256, n = 0;
    while (n < 4) {
        unsigned slot = 256, kind, source;
        const uint8_t *plus = p;
        if (*p == OP_ADD) {
            if (p[3] == temp) break;
            kind = PIECE_REG;
            source = p[3];
        } else {
            if (*p == OP_LOAD_STR8 || *p == OP_LOAD_STR16) {
                kind = PIECE_LITERAL;
                source = *p == OP_LOAD_STR8 ? p[2] : rd_u16(p + 2);
            } else if (*p == OP_GET_BY_ID || *p == OP_GET_BY_ID8) {
                if (p[2] == dst || p[2] == temp) break;
                kind = PIECE_SLOT;
                source = p[2] | (p[OP_LENGTHS[*p] - 1] << 8);
            } else if (*p == OP_LOAD_CELL) {
                if (p[2] == dst || p[2] == temp) break;
                kind = PIECE_CELL;
                source = p[2];
            } else if (*p == OP_GET_UPVAL) {
                kind = PIECE_CAPTURE;
                source = p[2];
            } else break;
            slot = p[1];
            if (slot == dst || (temp != 256 && slot != temp)) break;
            plus = p + OP_LENGTHS[*p];
            /* The ordinary builtin leaves a primitive in this slot unchanged. */
            if (*plus == OP_CALL_BUILTIN && rd_u16(plus + 2) == BID_TO_PROPERTY_KEY &&
                plus[4] == slot && plus[1] == slot && plus[5] == 1) plus += OP_LEN_CALL_BUILTIN;
        }
        if (*plus != OP_ADD || plus[1] != dst || plus[2] != dst || plus[3] == dst ||
            (slot != 256 && plus[3] != slot) || plus[OP_LEN_ADD] == OP_CALL2) break;
        if (slot != 256) temp = slot;
        parts[n++] = source | (kind << 16);
        p = plus + OP_LEN_ADD;
    }
    /* Preserve the two-addition literal cache in the ordinary handler. */
    if (!n || (n == 1 && ip[OP_LEN_ADD] == OP_LOAD_STR8)) return 0;
    memcpy(words + 1, parts, sizeof(parts));
    words[3] = n | ((uintptr_t)(p - ip) << 8) | ((uint32_t)(uint8_t)temp << 16);
    return n;
}

typedef struct {
    const uint8_t *bytes;
    uint32_t len;
    uint8_t decimal[12];
} StringPiece;

static __attribute__((noinline)) int decimal_piece(uint64_t value, StringPiece *piece) {
    if (value >= FIRST_TAG_BITS) return 0;
    double x = u64_to_f64(value);
    if (!(x >= -2147483648.0 && x <= 2147483647.0)) return 0;
    int32_t d = (int32_t)x;
    if ((double)d != x) return 0;
    uint32_t n = d < 0 ? 0u - (uint32_t)d : (uint32_t)d;
    uint8_t *end = piece->decimal + sizeof(piece->decimal), *q = end;
    while (n >= 100u) {
        q -= 2;
        memcpy(q, decimal_pairs + (n % 100u) * 2u, 2);
        n /= 100u;
    }
    if (n < 10u) *--q = (uint8_t)('0' + n);
    else {
        q -= 2;
        memcpy(q, decimal_pairs + n * 2u, 2);
    }
    if (d < 0) *--q = '-';
    piece->len = (uint32_t)(end - q);
    piece->bytes = q;
    return 1;
}

/* @ref LLP 0024.002#2.1 — prove capacity and cage bounds before copying. */
IBEX_ALWAYS_INLINE int inline_piece(
    const uint8_t *cage, uint32_t limit, uint64_t value, StringPiece *piece
) {
    uint32_t off = (uint32_t)value;
    if ((value & PTAG_MASK) != PTAG_STRING || off > limit) return 0;
    const uint8_t *s = cage + off;
    uint64_t h;
    memcpy(&h, s, 8);
    uint32_t len = (uint32_t)(h >> 32);
    if ((h & (FLAG_TWO_BYTE | 255u)) != CELL_STRING_INLINE || !len ||
        len > 256u || len > rd_u32(s + 12) || len > limit - off) return 0;
    piece->bytes = s + 16;
    piece->len = len;
    return 1;
}

IBEX_ALWAYS_INLINE int primitive_piece(
    const uint8_t *cage, uint32_t limit, uint64_t value, StringPiece *piece
) {
    if ((value & PTAG_MASK) == PTAG_STRING) return inline_piece(cage, limit, value, piece);
    return decimal_piece(value, piece);
}

IBEX_ALWAYS_INLINE void write_piece(uint8_t *dst, const StringPiece *piece) {
    if (piece->len <= 64u) copy_short_le64(dst, piece->bytes, piece->len);
    else memcpy(dst, piece->bytes, piece->len);
}

IBEX_ALWAYS_INLINE uint8_t *init_inline_result(uint8_t *dst, uint32_t total) {
    uint64_t len = (uint64_t)total << 32;
    uint64_t header[2] = {CELL_STRING_INLINE | len, len};
    memcpy(dst, header, 16);
    return dst + 16;
}

IBEX_ALWAYS_INLINE int add_string_pair(
    VmState *vm, uint8_t *cage, uint64_t a, uint64_t b, uint64_t *result
) {
    if (vm->gc_stress || vm->cage_size < 16u) return 0;
    uint32_t limit = vm->cage_size - 16u;
    StringPiece x, y;
    if (!inline_piece(cage, limit, a, &x) || !inline_piece(cage, limit, b, &y)) return 0;
    uint32_t total = x.len + y.len;
    if (total > 256u) return 0;
    uint32_t size = (total + 23u) & ~7u, out = vm->nursery_ptr;
    if ((uint64_t)out + size > vm->nursery_end) return 0;
    uint8_t *p = init_inline_result(cage + out, total);
    write_piece(p, &x);
    write_piece(p + x.len, &y);
    vm->nursery_ptr = out + size;
    *result = PTAG_STRING | out;
    return 1;
}

static __attribute__((noinline)) const uint8_t *add_string_run(
    VmState *vm, uint8_t *cage, uint64_t *regs, const uint8_t *ip, const Pic4 *ics,
    const uintptr_t *words, uint64_t closure
) {
    uint32_t n = (uint8_t)words[3], skip = (uint8_t)(words[3] >> 8);
    uint64_t a = regs[ip[2]], b = regs[ip[3]];
    if (vm->gc_stress || vm->cage_size < 16u ||
        ((a & PTAG_MASK) != PTAG_STRING && (b & PTAG_MASK) != PTAG_STRING)) return NULL;
    uint32_t limit = vm->cage_size - 16u;
    StringPiece parts[6];
    if (!primitive_piece(cage, limit, a, parts) ||
        !primitive_piece(cage, limit, b, parts + 1)) return NULL;
    uint32_t total = parts[0].len + parts[1].len;
    uint32_t required = (total + 23u) & ~7u;
    uint64_t scratch = 0;
    unsigned assigned = 0;
    for (unsigned i = 0; i < n; i++) {
        uint32_t item;
        memcpy(&item, (const uint8_t *)(words + 1) + 4u * i, 4);
        unsigned reg = (uint8_t)item, kind = item >> 16;
        uint64_t value;
        switch (kind) {
            case PIECE_LITERAL: {
                uint32_t off = vm->mod_strings[(uint16_t)item];
                if (!off) return NULL;
                value = PTAG_STRING | off;
                break;
            }
            case PIECE_SLOT: {
                uint64_t src = regs[reg];
                if ((src & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)src] != CELL_OBJECT ||
                    !inline_pic_get_own_props(cage, (uint32_t)src, ics + (uint8_t)(item >> 8), &value))
                    return NULL;
                break;
            }
            case PIECE_CELL: {
                uint64_t cell = regs[reg];
                if ((cell & PTAG_MASK) != PTAG_CELL) return NULL;
                value = unpack_sv(cage, rd_u32(cage + (uint32_t)cell + OFF_UPVAL_VALUE));
                break;
            }
            case PIECE_CAPTURE:
                value = unpack_sv(cage, rd_u32(cage + (uint32_t)closure + OFF_CL_UPVALS + 4u * reg));
                break;
            default:
                value = regs[reg];
        }
        if (kind != PIECE_REG) {
            scratch = value;
            assigned = 1;
        }
        if (!primitive_piece(cage, limit, value, parts + 2 + i)) return NULL;
        total += parts[i + 2].len;
        required += (total + 23u) & ~7u;
    }

    /* Require space for even the overwritten results. No allocating,
     * throwing or collecting operation remains between here and commit. */
    if (total > 256u || (uint64_t)vm->nursery_ptr + required > vm->nursery_end) return NULL;
    uint32_t off = vm->nursery_ptr;
    uint8_t *dst = init_inline_result(cage + off, total);
    for (unsigned i = 0; i < n + 2; i++) {
        write_piece(dst, parts + i);
        dst += parts[i].len;
    }
    vm->nursery_ptr = off + ((total + 23u) & ~7u);
    if (assigned) regs[(uint8_t)(words[3] >> 16)] = scratch;
    regs[ip[1]] = PTAG_STRING | off;
    return ip + skip;
}

/* @ref LLP 0001#3.4 — combine forward tests of one register against
 * already materialized string literals. Strict equality of inline Latin-1
 * strings implies equal keys. Equal keys still require a full comparison. */
IBEX_ALWAYS_INLINE int string_test_key(const VmState *vm, const uint8_t *cage, uint32_t off) {
    if ((uint64_t)off + 16u >= vm->cage_size) return -1;
    const uint8_t *s = cage + off;
    uint64_t hdr;
    memcpy(&hdr, s, 8);
    if ((hdr & (FLAG_TWO_BYTE | 255u)) != CELL_STRING_INLINE) return -1;
    uint32_t n = (uint32_t)(hdr >> 32);
    if (!n) return 0;
    if (n > rd_u32(s + 12)) return -1;
    return (uint8_t)((n * 113u) ^ s[16]);
}

IBEX_ALWAYS_INLINE uint32_t group_literal_idx(const uint8_t *p) {
    return *p == OP_LOAD_STR8 ? p[2] : rd_u16(p + 2);
}
IBEX_ALWAYS_INLINE int literal_equal_jump(uint8_t op) {
    return op == OP_JSTRICT_EQ8 || op == OP_JSTRICT_EQ;
}
IBEX_ALWAYS_INLINE int literal_jump(uint8_t op) {
    return literal_equal_jump(op) || op == OP_JSTRICT_NEQ8 || op == OP_JSTRICT_NEQ;
}
IBEX_ALWAYS_INLINE int literal_jump_delta(const uint8_t *b) {
    return *b == OP_JSTRICT_EQ8 || *b == OP_JSTRICT_NEQ8 ? (int8_t)b[3] : rd_i16(b + 3);
}

/* Return a negative answer to retry a cold group after ordinary dispatch.
 * Rooted literals retain their contents until the dispatch map is dropped.
 * One word holds seven keys and a credit byte. The second holds load offsets
 * and, in its top byte, the target after all comparisons fail. */
static __attribute__((noinline)) int plan_string_tests(
    const VmState *vm, const uint8_t *cage, const uint8_t *ip, uintptr_t *words
) {
    const uint8_t *p = ip, *first = ip + OP_LENGTHS[*ip];
    unsigned count = 0, source = first[1], dst = ip[1], ready = 0;
    if (dst == source) return 0;
    uint64_t keys = 0, steps = 0;
    unsigned last_key = 0, last_step = 0, resume = 0;
    while (count < 7 && (*p == OP_LOAD_STR8 || *p == OP_LOAD_STR16)) {
        const uint8_t *test = p + OP_LENGTHS[*p];
        if (!literal_jump(*test) || p[1] != dst || test[1] != source || test[2] != dst) break;
        int delta = literal_jump_delta(test);
        if (delta <= 0) break;
        const uint8_t *miss = test + (literal_equal_jump(*test) ? OP_LENGTHS[*test] : delta);
        if (miss - ip > 255) break;
        uint32_t sp = vm->mod_strings[group_literal_idx(p)];
        if (sp && ready == count) {
            int key = string_test_key(vm, cage, sp);
            if (key < 0) break;
            last_key = (unsigned)key;
            last_step = (unsigned)(p - ip);
            keys |= (uint64_t)last_key << (ready * 8);
            steps |= (uint64_t)last_step << (ready * 8);
            resume = (unsigned)(miss - ip);
            ready++;
        }
        count++;
        p = miss;
    }
    if (ready < 3) return count >= 3 ? -1 : 0;
    /* Repeating the last key ensures no padding byte wins a comparison. */
    for (unsigned i = ready; i < 7; i++) {
        keys |= (uint64_t)last_key << (i * 8);
        steps |= (uint64_t)last_step << (i * 8);
    }
    words[1] = keys | (UINT64_C(16) << 56);
    words[2] = steps | ((uint64_t)resume << 56);
    return 1;
}

IBEX_ALWAYS_INLINE const uint8_t *run_string_tests(
    VmState *vm, uint8_t *cage, uint64_t *regs, const uint8_t *ip,
    uintptr_t *words, void *ordinary
) {
    unsigned source = ip[OP_LENGTHS[*ip] + 1];
    uint64_t value = regs[source], keys = words[1], steps = words[2];
    unsigned credit = (unsigned)(keys >> 56);
    if ((value & PTAG_MASK) == PTAG_STRING) {
        int key = string_test_key(vm, cage, (uint32_t)value);
        if (key < 0) return NULL;
        /* A borrow can also flag a higher byte. Only the first matters.
         * On a collision, repeat from the start in case a later test wins. */
        uint64_t ones = UINT64_C(0x0101010101010101);
        uint64_t x = keys ^ (ones * (unsigned)key);
        uint64_t match = (x - ones) & ~x & UINT64_C(0x0080808080808080);
        if (match) {
            unsigned shift = (unsigned)__builtin_ctzll(match) & 56u;
            const uint8_t *p = ip + (uint8_t)(steps >> shift);
            uint32_t sp = vm->mod_strings[group_literal_idx(p)];
            /* A short chain of identity checks beats hashing. Switch back
             * at sites biased toward the first three literal identities.
             * Only future entries see the change. */
            if ((uint32_t)value == sp && shift < 24) {
                if (credit <= 2) words[0] = (uintptr_t)ordinary;
                else words[1] = keys - (UINT64_C(2) << 56);
            }
            if (!sp || ((uint32_t)value != sp &&
                        !dispatch_str_strict_eq(vm, cage, value, PTAG_STRING | sp))) return NULL;
            const uint8_t *test = p + OP_LENGTHS[*p];
            regs[ip[1]] = PTAG_STRING | sp;
            return test + (literal_equal_jump(*test) ? literal_jump_delta(test) : OP_LENGTHS[*test]);
        }
    }
    if (credit < 63) words[1] = keys + (UINT64_C(1) << 56);
    const uint8_t *last = ip + (uint8_t)(steps >> 48);
    uint32_t sp = vm->mod_strings[group_literal_idx(last)];
    if (!sp) return NULL;
    regs[ip[1]] = PTAG_STRING | sp;
    return ip + (steps >> 56);
}
#endif
