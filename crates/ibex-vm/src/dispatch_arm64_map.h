/* @ref LLP 0001#3.4 — direct threading is local to this VM. Keep each
 * verified instruction's handler in the word for its opcode byte. Operand
 * words hold optional scalar descriptors. No slot holds a heap address. */
#ifndef IBEX_DIRECT_DISPATCH
#define DISPATCH_NEXT(table_, pc_) ((table_)[*(pc_)])
#else
#define DISPATCH_NEXT hot_target
_Static_assert(sizeof(uintptr_t) == 8 && OP_LEN_GET_BY_ID8 == 5, "direct map layout");

extern uintptr_t *ibex_dispatch_map(VmState *, const uint8_t **, size_t *);
static int32_t ibex_dispatch_ordinary(VmState *, const uint8_t *, uint64_t *,
                                      uint8_t *, Pic4 *, uint32_t);

static __attribute__((noinline)) uintptr_t dispatch_bias(
    VmState *vm, void *const *ready, void *observe,
    void *const *targets, const uint8_t *entry
) {
    const uint8_t *code = NULL;
    size_t len = 0;
    uintptr_t *anchor = ibex_dispatch_map(vm, &code, &len);
    if (!anchor || (uintptr_t)entry - (uintptr_t)code >= len) return 0;
    uintptr_t *table = anchor + 1;
    if (*anchor != (uintptr_t)targets) {
        /* Initialize by byte, including as yet unverified functions.
         * Only a verified instruction start may be dispatched. */
        void *initial[256];
        for (int i = 0; i < 256; i++) initial[i] = ready[i] ? observe : targets[i];
        for (size_t i = 0; i < len; i++) table[i] = (uintptr_t)initial[code[i]];
        *anchor = (uintptr_t)targets;
    }
    uintptr_t bias = (uintptr_t)table - sizeof(uintptr_t) * (uintptr_t)code;
    vm->dispatch_window.start = (uintptr_t)code;
    vm->dispatch_window.len = len;
    vm->dispatch_window.bias = bias;
    return bias;
}

IBEX_ALWAYS_INLINE void *hot_target(Arm64Table jt, const uint8_t *ip) {
    void *next;
    __asm__ volatile("ldr %x[next], [%x[base], %x[pc], lsl #3]"
        : [next] "=r"(next) : [pc] "r"(ip), [base] "r"(jt.base) : "memory");
    return next;
}

/* @ref LLP 0001#3.3 — install only after a successful own-slot read
 * through a live PIC. Ordinary, immutable shapes retain each slot's
 * meaning. Rewind discards maps, and dictionary shapes cannot seed a PIC.
 * The second descriptor word carries a miss count over a byte offset. */
IBEX_ALWAYS_INLINE int train_own_read(
    uintptr_t *words, uint32_t meta, uint32_t shape, const PicEntry *entry,
    void *canonical, void *promoted
) {
    if (entry->kind_epoch != PIC_OWN_INLINE || !shape ||
        entry->slot >= (meta >> 16) || entry->slot >= 32768u ||
        (entry->aux_u32 && (uint16_t)entry->aux_u32 != (0xff00u | CELL_OBJECT)) ||
        words[0] == (uintptr_t)canonical) return 0;
    words[1] = ((uint64_t)shape << 32) | ((entry->slot + 1u) << 16) | CELL_OBJECT;
    words[2] = (words[2] & UINT64_C(0xffffffff00000000)) | (16u + entry->slot * 4u);
    words[0] = (uintptr_t)promoted;
    return 1;
}

/* Subtract the minimum safe header. The top word, sign bit of the
 * capacity difference and low kind byte must all be zero. The minimum
 * capacity is in [1, 32768], so borrowing from a larger shape sets that
 * sign bit. A large valid capacity can miss, never authorize a short one. */
IBEX_ALWAYS_INLINE Arm64Step arm64_get_promoted(
    const uint8_t *cage, const uint8_t *ip,
    uint64_t *regs, Arm64Table jt
) {
    void *next;
    uint64_t a, slot, header, key, expected, kind, op, dst;
    __asm__ volatile goto(
        "ldrb %w[a], [%x[pc], #2]\n\t"
        "add %x[key], %x[table], %x[pc], lsl #3\n\t"
        "ldr %x[a], [%x[r], %x[a], lsl #3]\n\t"
        "ldp %x[expected], %x[slot], [%x[key], #8]\n\t" A64_DST
        "asr %x[kind], %x[a], #48\n\t"
        "cmn %x[kind], #2\n\t"
        "b.ne %l[miss]\n\t"
        "add %x[a], %x[cage], %w[a], uxtw\n\t"
        "ldr %x[header], [%x[a]]\n\t"
        "sub %x[header], %x[header], %x[expected]\n\t"
        "tst %x[header], #0xffffffff800000ff\n\t"
        "b.ne %l[miss]\n\t"
        "1: ldr %w[a], [%x[a], %w[slot], uxtw]\n\t"
        "ldr %x[next], [%x[key], #40]\n\t"
        A64_DECODE_FIELD("")
        "9:\n\t"
        : A64_TMP(next), A64_TMP(a), A64_TMP(slot), A64_TMP(header), A64_TMP(key),
          A64_TMP(expected), A64_TMP(kind), A64_TMP(op), A64_TMP(dst)
        : A64_STATE, [cage] "r"(cage), [len] "i"(OP_LEN_GET_BY_ID8)
        : "v0", "cc", "memory" : miss);
    return (Arm64Step){ ip + OP_LEN_GET_BY_ID8, next, 1 };
miss:
    return (Arm64Step){0};
}

/* @ref LLP 0001#3.4 — typed and branch-consuming reads are disjoint
 * choices at the same GetById8. The typed arm uses word 3 for the exact
 * header observed at a safe own-slot hit and word 4 for two register
 * indices from the verified instruction. Check the entire live header
 * before using the byte offset from word 2. Flags can cause a false miss.
 * A changed value class falls back to the general promoted read. */
_Static_assert(OP_LEN_GET_BY_ID8 == 5 && OP_LEN_GET_BY_ID == 6 &&
               STAG_OBJECT == 0 && STAG_STRING == 1 && STAG_SMI == 4 &&
               STAG_BOXED_DOUBLE == 3 && STAG_IMMEDIATE == 7 &&
               PTAG_STRING == UINT64_C(0xfffc000000000000), "typed read layout");

IBEX_ALWAYS_INLINE Arm64Step arm64_typed_field(
    const uint8_t *cage, const uint8_t *ip,
    uint64_t *regs, Arm64Table jt, unsigned tag
) {
    void *next;
    uint64_t a, slot, header, key, expected, kind, dst;
#define TYPED_GUARD(value_) \
    "and %w[kind], %w[a], #7\n\t" \
    "cmp %w[kind], #" #value_ "\n\t"
#define TYPED_LOAD(guard_, result_) \
    __asm__ volatile goto( \
        "add %x[key], %x[table], %x[pc], lsl #3\n\t" \
        "ldp %w[a], %w[dst], [%x[key], #32]\n\t" \
        "ldp %x[slot], %x[expected], [%x[key], #16]\n\t" \
        "ldr %x[a], [%x[r], %x[a], lsl #3]\n\t" \
        "ldr %x[next], [%x[key], #40]\n\t" \
        "asr %x[kind], %x[a], #48\n\t" \
        "cmn %x[kind], #2\n\t" \
        "b.ne %l[miss]\n\t" \
        "add %x[a], %x[cage], %w[a], uxtw\n\t" \
        "ldr %x[header], [%x[a]]\n\t" \
        "cmp %x[header], %x[expected]\n\t" \
        "b.ne %l[miss]\n\t" \
        "ldr %w[a], [%x[a], %w[slot], uxtw]\n\t" \
        guard_ "b.ne %l[miss]\n\t" result_ \
        : A64_TMP(next), A64_TMP(a), A64_TMP(slot), A64_TMP(header), \
          A64_TMP(key), A64_TMP(expected), A64_TMP(kind), A64_TMP(dst) \
        : A64_STATE, [cage] "r"(cage) \
        : "v0", "cc", "memory" : miss)
    switch (tag) {
    case STAG_OBJECT:
        TYPED_LOAD("tst %w[a], #7\n\t", "orr %x[a], %x[a], #0xfffe000000000000\n\t" A64_STORE_X);
        break;
    case STAG_STRING:
        /* Clear the low tag while installing the register tag. */
        TYPED_LOAD(TYPED_GUARD(1), "eor %x[a], %x[a], #0xfffc000000000001\n\t" A64_STORE_X);
        break;
    case STAG_SMI:
        TYPED_LOAD(TYPED_GUARD(4), "asr %w[a], %w[a], #3\n\tscvtf d0, %w[a]\n\t" A64_STORE_D);
        break;
    case STAG_BOXED_DOUBLE:
        TYPED_LOAD(TYPED_GUARD(3), A64_BOXED A64_STORE_X);
        break;
    case STAG_IMMEDIATE:
        TYPED_LOAD(TYPED_GUARD(7), A64_IMMEDIATE A64_STORE_X);
        break;
    default:
        goto miss;
    }
#undef TYPED_LOAD
#undef TYPED_GUARD
    return (Arm64Step){ ip + OP_LEN_GET_BY_ID8, next, 1 };
miss:
    return (Arm64Step){0};
}

/* @ref LLP 0001#3.4 — prototype and negative lookups remember only a
 * way number. Reload all four PIC fields through the current frame and
 * validate the live epoch before following a holder or returning absent. */
IBEX_ALWAYS_INLINE int read_known_way(
    const VmState *vm, const uint8_t *cage, const Pic4 *pic,
    uint64_t receiver, uintptr_t way, unsigned kind, uint64_t *out
) {
    if ((receiver & PTAG_MASK) != PTAG_OBJECT || way >= 4u) return 0;
    const PicEntry *e = pic->entries + way;
    uint64_t h;
    memcpy(&h, cage + (uint32_t)receiver, 8);
    if ((uint8_t)h != CELL_OBJECT || !e->shape_id || h >> 32 != e->shape_id ||
        e->kind_epoch != ((vm->proto_epoch << 8) | kind)) return 0;
    if (kind == PIC_ABSENT) {
        *out = ETAG_UNDEFINED;
        return 1;
    }
    if (!e->aux_u32) return 0;
    const uint8_t *holder = cage + e->aux_u32;
    uint32_t sv;
    if (kind == PIC_PROTO_INLINE) {
        if (e->slot >= (rd_u32(holder) >> 16)) return 0;
        sv = rd_u32(holder + OFF_OBJ_SLOTS + (size_t)e->slot * 4u);
    } else {
        uint32_t off = rd_u32(holder + OFF_OBJ_OVERFLOW);
        if (!off || e->slot >= rd_u32(cage + off + OFF_SVA_LEN)) return 0;
        sv = rd_u32(cage + off + OFF_SVA_SLOTS + (size_t)e->slot * 4u);
    }
    if (sv == SV_EMPTY) return 0;
    *out = unpack_sv(cage, sv);
    return 1;
}

/* The high bits expand the compact pointer. XOR with the low tag also
 * leaves a nonzero residue if any live capture changed its class. */
IBEX_ALWAYS_INLINE uint64_t capture_mask(uint32_t sv) {
    static const uint64_t masks[STAG_MASK + 1] = {
        [STAG_OBJECT] = PTAG_OBJECT | STAG_OBJECT,
        [STAG_CELL] = PTAG_CELL | STAG_CELL,
        [STAG_BIGINT] = PTAG_BIGINT | STAG_BIGINT,
        [STAG_STRING] = PTAG_STRING | STAG_STRING,
    };
    return masks[sv & STAG_MASK];
}

#include "dispatch_arm64_templates.h"
#include "dispatch_conditions.h"
#include "dispatch_strings.h"
#endif

#include "dispatch_storage.h"
#include "dispatch_cursor.h"
