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
