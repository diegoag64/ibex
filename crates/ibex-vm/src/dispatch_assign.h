/* @ref LLP 0007.016#23-c-fast-path-for-objectassign-abirs-dispatch_abih-dispatch_fast_extrac-object_fastrs-vmrs-realm_templaters — C Object.assign fast path */
/* @ref LLP 0007.019#23-overflow-capable-objectassign14-pic_cachers-object_fastrs-dispatch_fast_extrac — multi-arg + overflow-capable C Object.assign fast path */
int ibex_try_object_assign_fast(
    VmState *vm,
    uint8_t *cage,
    const uint64_t *slow_args,
    uint32_t slow_argc,
    uint64_t *out_res
) {
    if (__builtin_expect(slow_argc < 2u || slow_argc > 8u
                         || (slow_args[0] & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    uint32_t dst_off = (uint32_t)slow_args[0];
    uint8_t *dst = cage + dst_off;
    uint64_t dhdr; memcpy(&dhdr, dst, 8);
    uint32_t dmeta = (uint32_t)dhdr;
    if (__builtin_expect((dmeta & (0xffu | FLAG_FROZEN)) != CELL_OBJECT, 0)) return 0;
    uint32_t dov, dproto;
    memcpy(&dov, dst + 8, 4); memcpy(&dproto, dst + 12, 4);
    if (__builtin_expect(dproto != vm->object_proto && dproto != 0u, 0)) return 0;
    uint32_t dicap = dmeta >> 16;
    uint32_t cur_dsh = (uint32_t)(dhdr >> 32);
    uint32_t ep24 = vm->proto_epoch & 0x00ffffffu;
    const ObjectAssignEntry *aes[8];
    const uint8_t *srcs[8];
    const uint32_t *sovs[8];
    uint32_t sicaps[8];
    uint32_t cnts[8];
    uint32_t n_apply = 0u, max_dst_slot = 0u;
    for (uint32_t a = 1u; a < slow_argc; a++) {
        uint64_t sv_arg = slow_args[a];
        if (sv_arg == ETAG_UNDEFINED || sv_arg == ETAG_NULL
            || sv_arg == ETAG_FALSE || sv_arg == ETAG_TRUE
            || sv_arg < FIRST_TAG_BITS) continue;
        if (__builtin_expect((sv_arg & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
        uint32_t src_off = (uint32_t)sv_arg;
        if (src_off == dst_off) { if (cur_dsh == vm->empty_shape_id) continue; return 0; }
        const uint8_t *src = cage + src_off;
        uint64_t shdr; memcpy(&shdr, src, 8);
        uint32_t smeta = (uint32_t)shdr;
        if (__builtin_expect((smeta & 0xffu) != CELL_OBJECT, 0)) return 0;
        uint32_t ssh = (uint32_t)(shdr >> 32);
        if (ssh == vm->empty_shape_id) continue;
        uint32_t sov; memcpy(&sov, src + 8, 4);
        uint32_t sicap = smeta >> 16, sov_len = 0u;
        const uint32_t *sov_s = NULL;
        if (sov != 0u) {
            memcpy(&sov_len, cage + sov + 8, 4);
            sov_s = (const uint32_t *)(cage + sov + 16);
        }
        uint32_t base = (((cur_dsh * 2654435761u) ^ (ssh * 40503u)) & 63u) * 2u;
        const ObjectAssignEntry *ae = &vm->assign_cache[base];
        if (__builtin_expect(ae->dst_shape != cur_dsh || ae->src_shape != ssh
                             || (ae->epoch_count >> 8) != ep24, 0)) {
            ae = &vm->assign_cache[base + 1u];
            if (__builtin_expect(ae->dst_shape != cur_dsh || ae->src_shape != ssh
                                 || (ae->epoch_count >> 8) != ep24, 0)) return 0;
        }
        uint32_t cnt = ae->epoch_count & 0x7fu;
        if (__builtin_expect(cnt == 0u || cnt > 32u || cnt > sicap + sov_len, 0)) return 0;
        if ((ae->epoch_count & 0x80u) != 0u) {
            if (cnt - 1u > max_dst_slot) max_dst_slot = cnt - 1u;
        } else {
            for (uint32_t i = 0u; i < cnt; i++) {
                uint32_t ds_i = ae->dst_slots[i];
                if (ds_i > max_dst_slot) max_dst_slot = ds_i;
            }
        }
        aes[n_apply] = ae;
        srcs[n_apply] = src;
        sovs[n_apply] = sov_s;
        sicaps[n_apply] = sicap;
        cnts[n_apply] = cnt;
        n_apply++;
        cur_dsh = ae->out_shape;
    }
    if (n_apply > 0u) {
        if (max_dst_slot >= dicap) {
            uint32_t need_ov_len = max_dst_slot - dicap + 1u;
            if (need_ov_len > 128u) return 0;
            uint32_t ov_cap = 0u, ov_len = 0u;
            if (dov != 0u) {
                memcpy(&ov_cap, cage + dov + 4, 4);
                memcpy(&ov_len, cage + dov + 8, 4);
            }
            if (need_ov_len > ov_cap) {
                if (vm->gc_stress != 0u || ov_len > ov_cap) return 0;
                uint32_t ncap = ov_cap ? ov_cap * 2u : 4u;
                while (ncap < need_ov_len && ncap < 128u) ncap *= 2u;
                if (ncap < need_ov_len) ncap = need_ov_len;
                uint32_t sz = (16u + ncap * 4u + 7u) & ~7u;
                if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sz) return 0;
                uint32_t noff = vm->nursery_ptr; vm->nursery_ptr = noff + sz;
                uint8_t *nov = cage + noff;
                uint32_t nl = (need_ov_len > ov_len) ? need_ov_len : ov_len;
                uint64_t nh0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)ncap << 32);
                uint64_t nh1 = (uint64_t)nl;
                memcpy(nov, &nh0, 8); memcpy(nov + 8, &nh1, 8);
                if (ov_len > 0u) memcpy(nov + 16, cage + dov + 16, (size_t)ov_len * 4u);
                uint32_t emp = SV_EMPTY;
                for (uint32_t i = ov_len; i < ncap; i++) memcpy(nov + 16 + (size_t)i * 4u, &emp, 4);
                memcpy(dst + 8, &noff, 4);
                check_write_barrier(vm, cage, dst_off, noff);
                dov = noff;
            } else if (need_ov_len > ov_len) {
                memcpy(cage + dov + 8, &need_ov_len, 4);
            }
        }
        uint32_t *ds = (uint32_t *)(dst + 16);
        uint32_t *ov_s = (dov != 0u) ? (uint32_t *)(cage + dov + 16) : NULL;
        int need_wb = ((dst_off - vm->nursery_start) >= vm->nursery_size);
        int need_ov_wb = (dov != 0u && (dov - vm->nursery_start) >= vm->nursery_size);
        /* @ref LLP 0031.020#revised-ownership-boundary — assign copies raw fields */
        vm->record_box_floor = 0u;
        for (uint32_t k = 0u; k < n_apply; k++) {
            const ObjectAssignEntry *ae = aes[k];
            const uint32_t *ss = (const uint32_t *)(srcs[k] + 16);
            const uint32_t *sov_s = sovs[k];
            uint32_t sicap = sicaps[k];
            uint32_t cnt = cnts[k];
            if ((ae->epoch_count & 0x80u) != 0u) {
                uint32_t n_in = cnt;
                if (sicap < n_in) n_in = sicap;
                if (dicap < n_in) n_in = dicap;
                if (n_in > 0u) memcpy(ds, ss, (size_t)n_in * 4u);
                if (cnt > n_in) {
                    if (sicap == dicap) {
                        memcpy(ov_s, sov_s, (size_t)(cnt - dicap) * 4u);
                    } else {
                        for (uint32_t i = n_in; i < cnt; i++) {
                            uint32_t sv = (i < sicap) ? ss[i] : sov_s[i - sicap];
                            if (i < dicap) ds[i] = sv;
                            else ov_s[i - dicap] = sv;
                        }
                    }
                }
                if (__builtin_expect(need_wb, 0)) {
                    uint32_t in_cnt = cnt < dicap ? cnt : dicap;
                    for (uint32_t i = 0u; i < in_cnt; i++) check_write_barrier(vm, cage, dst_off, ds[i]);
                }
                if (__builtin_expect(need_ov_wb, 0) && cnt > dicap) {
                    uint32_t ov_cnt = cnt - dicap;
                    for (uint32_t i = 0u; i < ov_cnt; i++) check_write_barrier(vm, cage, dov, ov_s[i]);
                }
            } else {
                for (uint32_t i = 0u; i < cnt; i++) {
                    uint32_t sv = (i < sicap) ? ss[i] : sov_s[i - sicap];
                    uint32_t sl = ae->dst_slots[i];
                    if (sl < dicap) {
                        ds[sl] = sv;
                        if (__builtin_expect(need_wb, 0)) check_write_barrier(vm, cage, dst_off, sv);
                    } else {
                        ov_s[sl - dicap] = sv;
                        if (__builtin_expect(need_ov_wb, 0)) check_write_barrier(vm, cage, dov, sv);
                    }
                }
            }
        }
        memcpy(dst + 4, &cur_dsh, 4);
    }
    *out_res = slow_args[0];
    return 1;
}
