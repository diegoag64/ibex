/*
 * Zero-FFI, zero-{value,done}-allocation C fast path for `OP_ITER_NEXT` / `OP_ITER_NEXT8`.
 * Returns: 0 = fallback to `ibex_slow_iter_next`, 1 = stepped (*out_val written), 2 = exhausted.
 */
#ifdef IBEX_INLINE_ITER_NEXT
IBEX_ALWAYS_INLINE int ibex_dispatch_iter_next(
#else
int ibex_try_iter_next_raw(
#endif
    VmState *vm,
    uint8_t *cage,
    uint64_t iter_v,
    uint64_t next_v,
    uint64_t *out_val
) {
    if (__builtin_expect(vm->gc_stress || vm->iter_obj_shape == 0u
        || (iter_v & PTAG_MASK) != PTAG_OBJECT
        || (next_v & PTAG_MASK) != PTAG_OBJECT, 0)) {
        return 0;
    }
    uint64_t nhdr; memcpy(&nhdr, cage + (uint32_t)next_v, 8);
    if (__builtin_expect(((uint32_t)nhdr & 0xffu) != CELL_NATIVE_FN
        || (uint32_t)(nhdr >> 32) != 409u, 0)) {
        return 0;
    }
    uint8_t *it = cage + (uint32_t)iter_v;
    uint64_t ihdr; memcpy(&ihdr, it, 8);
    if (__builtin_expect(((uint32_t)ihdr & 0xffu) != CELL_OBJECT
        || (uint32_t)(ihdr >> 32) != vm->iter_obj_shape, 0)) {
        return 0;
    }
    uint32_t *isl = (uint32_t *)(it + 16);
    uint32_t kind_sv = isl[2];
    if ((kind_sv & 7u) != STAG_SMI) return 0;
    int32_t kind_raw = (int32_t)kind_sv >> 3;
    if ((kind_raw & 256) != 0) return 2;
    if (kind_raw == 0) {
        uint32_t tgt_sv = isl[0];
        if ((tgt_sv & 7u) != STAG_OBJECT) return 0;
        const uint8_t *arr = cage + (tgt_sv & ~7u);
        uint64_t ahdr; memcpy(&ahdr, arr, 8);
        uint32_t ameta = (uint32_t)ahdr, alen = (uint32_t)(ahdr >> 32);
        uint32_t st_off, props; memcpy(&st_off, arr + 12, 4); memcpy(&props, arr + 16, 4);
        if ((ameta & (0xffu | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY || props != 0u || (ameta >> 16) > 2u) return 0;
        uint32_t idx = ((isl[1] & 7u) == STAG_SMI) ? (uint32_t)((int32_t)isl[1] >> 3) : 0u;
        if (idx >= alen) {
            isl[2] = (256u << 3) | STAG_SMI; isl[0] = SV_UNDEFINED;
            return 2;
        }
        if (st_off == 0u) return 0;
        const uint8_t *st = cage + st_off;
        uint32_t st_len; memcpy(&st_len, st + 8, 4);
        if (idx >= st_len) return 0;
        if ((ameta >> 16) == 0u) {
            double dv; memcpy(&dv, st + 16 + (size_t)idx * 8u, 8);
            *out_val = f64_to_u64(dv);
            isl[1] = ((idx + 1u) << 3) | STAG_SMI;
            return 1;
        }
        uint32_t sv; memcpy(&sv, st + 16 + (size_t)idx * 4u, 4);
        if (sv == SV_EMPTY) return 0;
        *out_val = unpack_sv(cage, sv);
        isl[1] = ((idx + 1u) << 3) | STAG_SMI;
        return 1;
    }
    if (kind_raw == 4) {
        /* Dedicated Map.keys() hot path (MiniSearch `createPath`/`fuzzySearch`, zero stride shifts/div). */
        uint32_t tgt_sv = isl[0];
        if (__builtin_expect((tgt_sv & 7u) != STAG_OBJECT, 0)) return 0;
        const uint8_t *col = cage + (tgt_sv & ~7u);
        uint32_t cmeta; memcpy(&cmeta, col, 4);
        if (__builtin_expect((cmeta & 0xffu) != CELL_MAP, 0)) return 0;
        uint32_t ent_off, cur_ep;
        memcpy(&ent_off, col + 12, 4);
        memcpy(&cur_ep, col + 20, 4);
        cur_ep &= 0x0fffffffu;
        uint32_t idx = ((isl[1] & 7u) == STAG_SMI) ? (uint32_t)((int32_t)isl[1] >> 3) : 0u;
        uint32_t it_ep = ((isl[3] & 7u) == STAG_SMI) ? (uint32_t)((int32_t)isl[3] >> 3) : 0u;
        if (__builtin_expect(cur_ep != it_ep, 0)) { idx = 0u; it_ep = cur_ep; }
        if (__builtin_expect(ent_off != 0u, 1)) {
            const uint8_t *ent = cage + ent_off;
            uint32_t ecap, elen; memcpy(&ecap, ent + 4, 4); memcpy(&elen, ent + 8, 4);
            if (__builtin_expect(elen > ecap, 0)) return 0;
            const uint32_t *eslots = (const uint32_t *)(ent + 16);
            uint32_t skips = 0u;
            if (idx <= (elen >> 1)) {
                uint32_t i = idx << 1;
                while (i + 2u <= elen) {
                    uint32_t sv = eslots[i];
                    if (__builtin_expect(sv != SV_EMPTY, 1)) {
                        *out_val = unpack_sv(cage, sv);
#ifdef IBEX_JIT
                        /* @ref LLP 0032.003#2.3 — no pointer or value survives the step */
                        vm->map_key_slot = i;
#endif
                        isl[1] = (((i >> 1) + 1u) << 3) | STAG_SMI;
                        isl[3] = (it_ep << 3) | STAG_SMI;
                        return 1;
                    }
                    i += 2u;
                    if (++skips > 64u) return 0;
                }
            }
        }
        isl[2] = ((4u | 256u) << 3) | STAG_SMI;
        return 2;
    }
    if (kind_raw == 5 || kind_raw == 6 || kind_raw == 7) {
        uint32_t tgt_sv = isl[0];
        if ((tgt_sv & 7u) != STAG_OBJECT) return 0;
        if (kind_raw == 6 && vm->nursery_ptr + 48u > vm->nursery_end) return 0;
        const uint8_t *col = cage + (tgt_sv & ~7u);
        uint32_t cmeta; memcpy(&cmeta, col, 4);
        uint32_t exp_kind = (kind_raw == 7) ? CELL_SET : CELL_MAP;
        if ((cmeta & 0xffu) != exp_kind) return 0;
        uint32_t ent_off, cur_ep;
        memcpy(&ent_off, col + 12, 4);
        memcpy(&cur_ep, col + 20, 4);
        cur_ep &= 0x0fffffffu;
        uint32_t idx = ((isl[1] & 7u) == STAG_SMI) ? (uint32_t)((int32_t)isl[1] >> 3) : 0u;
        uint32_t it_ep = ((isl[3] & 7u) == STAG_SMI) ? (uint32_t)((int32_t)isl[3] >> 3) : 0u;
        if (cur_ep != it_ep) { idx = 0u; it_ep = cur_ep; }
        /* @ref LLP 0032.004#2.2 — keep the cursor in logical entries. */
        const uint32_t entry_shift = kind_raw != 7;
        if (ent_off != 0u) {
            const uint8_t *ent = cage + ent_off;
            uint32_t ecap, elen; memcpy(&ecap, ent + 4, 4); memcpy(&elen, ent + 8, 4);
            if (elen > ecap) return 0;
            const uint32_t *eslots = (const uint32_t *)(ent + 16);
            uint32_t skips = 0u;
            const uint32_t entry_count = elen >> entry_shift;
            for (; idx < entry_count; ++idx) {
                uint32_t i = idx << entry_shift;
                if (eslots[i] != SV_EMPTY) {
                    if (kind_raw == 6) {
                        uint32_t sv_off = vm->nursery_ptr, ar_off = sv_off + 24u;
                        vm->nursery_ptr = ar_off + 24u;
                        uint8_t *sva = cage + sv_off, *ar = cage + ar_off;
                        uint64_t sh0 = (uint64_t)CELL_SV_ARRAY | (2ull << 32), sh1 = 2ull;
                        uint64_t sh2 = (uint64_t)eslots[i] | ((uint64_t)eslots[i + 1u] << 32);
                        memcpy(sva, &sh0, 8); memcpy(sva + 8, &sh1, 8); memcpy(sva + 16, &sh2, 8);
                        uint64_t ah0 = (uint64_t)(CELL_ARRAY | (1u << 16)) | (2ull << 32);
                        uint64_t ah1 = (uint64_t)vm->array_proto | ((uint64_t)sv_off << 32);
                        uint64_t ah2 = ((uint64_t)vm->empty_shape_id) << 32;
                        memcpy(ar, &ah0, 8); memcpy(ar + 8, &ah1, 8); memcpy(ar + 16, &ah2, 8);
                        *out_val = PTAG_OBJECT | (uint64_t)ar_off;
                    } else {
                        uint32_t sv = (kind_raw == 5) ? eslots[i + 1u] : eslots[i];
                        *out_val = unpack_sv(cage, sv);
                    }
                    isl[1] = ((idx + 1u) << 3) | STAG_SMI;
                    isl[3] = (it_ep << 3) | STAG_SMI;
                    return 1;
                }
                if (++skips > 64u) return 0;
            }
        }
        isl[2] = ((uint32_t)(kind_raw | 256) << 3) | STAG_SMI;
        return 2;
    }
    return 0;
}
