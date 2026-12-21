/* @ref LLP 0032.003#2.3 — recheck the current pair even when the most recent
 * iterator step was on this map. Neither a key nor a pointer is cached. */
int ibex_probe_map_number(
    uint8_t *cage, uint64_t key, uint32_t bid, const uint8_t *map,
    const uint32_t *sl, uint32_t len, uint64_t *out_res
);

/* Caller verified the receiver tag and the single-argument Map.get/has callee. */
IBEX_ALWAYS_INLINE int try_map_key(
    const VmState *vm, uint8_t *cage, uint64_t receiver, uint64_t key,
    uint32_t bid, uint64_t *out_res
) {
    const uint8_t *map = cage + (uint32_t)receiver;
    uint32_t meta, epoch, entries, cap, len;
    memcpy(&meta, map, 4);
    if ((meta & 0xffff00ffu) != CELL_MAP) return 0;
    memcpy(&entries, map + OFF_COLL_ENTRIES, 4);
    memcpy(&epoch, map + OFF_COLL_PAD, 4);
    if ((epoch && epoch != vm->obj_hash_epoch) || !entries) return 0;
    memcpy(&cap, cage + entries + OFF_HDR_EXTRA, 4);
    memcpy(&len, cage + entries + OFF_SVA_LEN, 4);
    if (len > cap) return 0;
    const uint32_t *sl = (const uint32_t *)(cage + entries + OFF_SVA_SLOTS);
    uint32_t pos = vm->map_key_slot & ~1u;
    /* Unsigned bit order admits only nonnegative numbers below 2^28.
     * Negative zero goes through SameValueZero in the general path. */
    if (key < f64_to_u64(268435456.0)) {
        double d = u64_to_f64(key);
        uint32_t id = (uint32_t)d;
        if ((double)id != d) return 0;
        uint32_t sv = (id << 3) | STAG_SMI;
        if (id * 2u + 1u < len && sl[id * 2u] == sv) pos = id * 2u;
        else if (pos + 1u >= len || sl[pos] != sv) {
            return ibex_probe_map_number(cage, key, bid, map, sl, len, out_res);
        }
    } else if ((key & PTAG_MASK) != PTAG_STRING || pos + 1u >= len ||
               sl[pos] != ((uint32_t)key | STAG_STRING)) return 0;
    *out_res = bid == BID_MAP_GET ? unpack_sv(cage, sl[pos + 1u]) : ETAG_TRUE;
    return 1;
}

#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
/* @ref LLP 0032.003#2.3 — the cache identifies a slot. Reload its current
 * function before bypassing the ordinary property call. */
IBEX_ALWAYS_INLINE uint32_t cached_map_method(
    const VmState *vm, const uint8_t *cage, const PicEntry *first, uint64_t receiver
) {
    if (__builtin_expect((receiver & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    const uint8_t *map = cage + (uint32_t)receiver;
    if (__builtin_expect(*map != CELL_MAP, 1)) return 0;
    if (first->shape_id != SYNTH_SHAPE_MAP ||
        first->kind_epoch != ((vm->proto_epoch << 8) | PIC_PROTO_INLINE)) return 0;
    uint32_t proto, props, slot;
    memcpy(&proto, map + OFF_COLL_PROTO, 4);
    memcpy(&props, map + OFF_COLL_PROPS, 4);
    if (props || !proto || proto != vm->map_proto || proto != first->aux_u32) return 0;
    if (first->slot >= rd_u16(cage + proto + 2)) return 0;
    memcpy(&slot, cage + proto + OFF_OBJ_SLOTS + first->slot * 4u, 4);
    if (!slot || (slot & STAG_MASK) != STAG_OBJECT) return 0;
    uint64_t header;
    memcpy(&header, cage + slot, 8);
    if ((uint8_t)header != CELL_NATIVE_FN || rd_u32(cage + slot + OFF_NF_BOUND_CAP)) return 0;
    return (uint32_t)(header >> 32);
}

typedef struct {
    const uint8_t *exit;
    uint64_t args;
    uint8_t binding, member, length, size, map, get, dst;
} PrefixLookup;

int ibex_filter_keys(VmState *, uint64_t *, uint64_t, uint64_t, const Pic4 *, const PrefixLookup *);
#endif
