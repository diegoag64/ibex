/* @ref LLP 0001#3.4 — scalar hints in the per-instruction direct map are
 * predictions. All stores use the original operands, current receiver,
 * and live cache or backing. No address into the cage persists. */
#ifdef IBEX_DIRECT_DISPATCH
enum { RANGE_VALUE = 20, RANGE_TYPED = 40 };
/* @ref LLP 0007.025#23-hardware-fp-to-u32-index-decode-in-op_get_by_val--op_put_by_val — the same
 * positive integral-index proof is required regardless of element layout. */
static __attribute__((noinline)) unsigned range_role(
    uint64_t ov, uint64_t kv, const uint8_t *cage
) {
    if ((ov & PTAG_MASK) != PTAG_OBJECT || kv >= UINT64_C(0x41e0000000000000)) return 0;
    const uint8_t *o = cage + (uint32_t)ov;
    uint32_t idx;
    if (!decode_nonnegative_index(u64_to_f64(kv), &idx)) return 0;
    unsigned ek = rd_u16(o + 2);
    if (*o == CELL_TYPED_ARRAY) return RANGE_TYPED + ek;
    if (*o != CELL_ARRAY || !ek || idx >= rd_u32(o + 4)) return 0;
    uint32_t st = rd_u32(o + 12);
    if (!st || idx >= rd_u32(cage + st + 8)) return 0;
    uint32_t sv = rd_u32(cage + st + 16 + (size_t)idx * 4);
    return RANGE_VALUE + (sv & STAG_MASK);
}
IBEX_ALWAYS_INLINE int storage_index(
    int write, unsigned role, VmState *vm, uint8_t *cage, const uint8_t *ip, uint64_t *regs
) {
    uint64_t ov = regs[ip[2 - write]], kv = regs[ip[3 - write]];
    uint32_t idx;
    if (((ov & PTAG_MASK) != PTAG_OBJECT) | (kv >= UINT64_C(0x41e0000000000000))) return 0;
    if (!decode_nonnegative_index(u64_to_f64(kv), &idx)) return 0;
    uint8_t *obj = cage + (uint32_t)ov;
    uint64_t h;
    memcpy(&h, obj, 8);
    if (idx >= (uint32_t)(h >> 32)) return 0;
    uint32_t meta = (uint32_t)h;
    uint64_t value;
    if (role >= RANGE_TYPED) {
        /* @ref LLP 0015#41-t1b-in-cage-attacker-sandbox-model-primary-host-boundary — no cached
         * EPT pointer. Preserve the complete handle, generation, length,
         * shared/resizable and writable-only checks of the live path. */
        uint32_t match = CELL_TYPED_ARRAY | ((role - RANGE_TYPED) << 16);
        if ((meta & (0xffff00ffu | FLAG_TA_AUTO_LEN | (write ? FLAG_FROZEN : 0))) != match) return 0;
        if (write) return inline_ta_put(vm, cage, obj, match, idx, regs[ip[3]]);
        if (!inline_ta_get(vm, cage, obj, match, idx, &value)) return 0;
    } else {
        if (write || (uint8_t)h != CELL_ARRAY || !(meta >> 16)) return 0;
        uint32_t off = rd_u32(obj + 12);
        if (!off || idx >= rd_u32(cage + off + 8)) return 0;
        uint32_t sv = rd_u32(cage + off + 16 + (size_t)idx * 4);
        if ((sv & STAG_MASK) != role - RANGE_VALUE) return 0;
        value = (role == RANGE_VALUE + STAG_OBJECT ? PTAG_OBJECT : PTAG_STRING) | (sv & ~STAG_MASK);
    }
    regs[ip[1]] = value;
    return 1;
}
#endif
/* @ref LLP 0024.002#22-compiler-pre-evaluation-of-dynamic-literal-values-cratesibex-compilesrcaggregaters--interpreter-adjacent-super-step-dispatch_objincc — the immutable run
 * remains executable at every constituent PC. No register operand or
 * field value is retained in the map. The scalar hints describe its
 * span and required capacity. No unverified instruction is visited. */
#ifdef IBEX_DIRECT_DISPATCH
_Static_assert(OP_LEN_NEW_OBJECT_WITH_BUFFER8 == 3 && OP_LEN_PUT_OWN_BY_SLOT == 4, "literal run");
static __attribute__((noinline)) int select_pack(
    const uint8_t *ip, uintptr_t *row, const ObjTmplEntry *t
) {
    const uint8_t *p = ip + 3;
    unsigned n = 0, need = 0;
    for (; n < 16 && *p == OP_PUT_OWN_BY_SLOT && p[1] == ip[1] && p[3] != ip[1]; p += 4) {
        if (p[2] >= t->inline_cap) break;
        if (need <= p[2]) need = p[2] + 1u;
        ++n;
    }
    if (!n || (*p == OP_GET_BY_ID8 && p[OP_LEN_GET_BY_ID8] == OP_PUT_OWN_BY_SLOT)) return 0;
    row[1] = n | ((uintptr_t)need << 16);
    return 1;
}
IBEX_ALWAYS_INLINE const uint8_t *pack_run(
    VmState *vm, uint8_t *cage, const uint8_t *ip, uint64_t *regs, Arm64Table jt
) {
    uintptr_t plan = dispatch_words(jt, ip)[1];
    const ObjTmplEntry *t = &vm->obj_tmpls[ip[2]];
    uint64_t ov;
    if (t->inline_cap < (plan >> 16) ||
        !inline_new_object_buf_fast(vm, cage, ip[2], &ov)) return NULL;
    regs[ip[1]] = ov;
    uint8_t *slots = cage + (uint32_t)ov + OFF_OBJ_SLOTS;
    const uint8_t *p = ip + 3;
    const uint8_t *end = p + (uint16_t)plan * 4u;
    for (; p < end; p += 4u) {
        uint32_t sv;
        if (!try_pack_sv_fast(vm, cage, regs[p[3]], &sv)) return p;
        memcpy(slots + p[2] * 4u, &sv, 4);
    }
    return end;
}
#endif
