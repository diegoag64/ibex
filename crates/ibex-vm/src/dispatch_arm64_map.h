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
IBEX_ALWAYS_INLINE void train_own_read(
    uintptr_t *words, uint32_t meta, uint32_t shape, const PicEntry *entry,
    void *canonical, void *promoted
) {
    if (entry->kind_epoch != PIC_OWN_INLINE || !shape ||
        entry->slot >= (meta >> 16) || entry->slot >= 32768u ||
        (entry->aux_u32 && (uint16_t)entry->aux_u32 != (0xff00u | CELL_OBJECT)) ||
        words[0] == (uintptr_t)canonical) return;
    words[1] = ((uint64_t)shape << 32) | ((entry->slot + 1u) << 16) | CELL_OBJECT;
    words[2] = (words[2] & UINT64_C(0xffffffff00000000)) | (16u + entry->slot * 4u);
    words[0] = (uintptr_t)promoted;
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

#include "dispatch_arm64_templates.h"
#include "dispatch_conditions.h"
#endif

#include "dispatch_storage.h"
