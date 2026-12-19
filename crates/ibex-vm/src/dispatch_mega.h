/* 2-way set-associative unified mega_get probe (GetById, ObjectCell .length, Symbol GetByVal).
 * @ref LLP 0007.015#21-full-pic-stale-epoch-refresh--unified-2-way-mega_get-slowrs-pic_cachers-dispatchc-dispatch_objincc-emit_icrs-emitrs — 2-way unified mega_get probe
 */
IBEX_ALWAYS_INLINE const MegaGetEntry *mega_get_entry(const VmState *vm, uint32_t sh, uint32_t mkey) {
    uint32_t base = ((sh * 2654435761u) ^ (mkey * 40503u)) & 4094u;
    const MegaGetEntry *me = &vm->mega_get[base];
    if (__builtin_expect(me->shape_id != sh || me->mod_key != mkey, 0)) {
        me = &vm->mega_get[base + 1u];
        if (__builtin_expect(me->shape_id != sh || me->mod_key != mkey, 0)) return NULL;
    }
    return me;
}

#if defined(IBEX_JIT) && defined(__linux__) && defined(__x86_64__)
static __attribute__((noinline))
#else
IBEX_ALWAYS_INLINE
#endif
int read_mega_entry(
    const VmState *vm,
    const uint8_t *cage,
    const uint8_t *obj,
    uint32_t meta,
    const MegaGetEntry *me,
    uint64_t *out_val
) {
    uint32_t ke = me->kind_epoch;
    uint32_t kind = ke & 0xffu;
    uint32_t sl = me->slot;
    if (__builtin_expect(kind == PIC_OWN_INLINE || kind == PIC_OWN_OVERFLOW, 1)) {
        uint32_t rsl = (kind == PIC_OWN_INLINE) ? sl : (me->aux_u32 + sl);
        return inline_read_own_slot(cage, obj, meta >> 16, rsl, out_val);
    } else if (kind == PIC_PROTO_INLINE && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
        const uint8_t *holder = cage + me->aux_u32;
        uint32_t sv; memcpy(&sv, holder + 16 + sl * 4u, 4);
        *out_val = unpack_sv(cage, sv);
        return 1;
    } else if (kind == PIC_PROTO_OVERFLOW && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
        uint32_t ov_off, ov_len, sv;
        memcpy(&ov_off, cage + me->aux_u32 + 8, 4);
        if (__builtin_expect(ov_off != 0u, 1)) {
            memcpy(&ov_len, cage + ov_off + 8, 4);
            if (__builtin_expect(sl < ov_len, 1)) {
                memcpy(&sv, cage + ov_off + 16 + (size_t)sl * 4u, 4);
                *out_val = unpack_sv(cage, sv);
                return 1;
            }
        }
    } else if (kind == PIC_ABSENT && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
        *out_val = ETAG_UNDEFINED;
        return 1;
    } else if (kind == PIC_OWN_GETTER || (kind == PIC_PROTO_GETTER && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu))) {
        const uint8_t *holder = (kind == PIC_OWN_GETTER) ? obj : (cage + me->aux_u32);
        uint32_t hmeta; memcpy(&hmeta, holder, 4);
        uint32_t icap = hmeta >> 16, acc_sv;
        if (sl < icap) {
            memcpy(&acc_sv, holder + 16 + sl * 4u, 4);
        } else {
            uint32_t ov_off; memcpy(&ov_off, holder + 8, 4);
            if (ov_off == 0u) return 0;
            memcpy(&acc_sv, cage + ov_off + 16 + (sl - icap) * 4u, 4);
        }
        if ((acc_sv & STAG_MASK) == STAG_CELL) {
            uint32_t g_sv; memcpy(&g_sv, cage + (acc_sv & ~7u) + 16, 4);
            if (g_sv == SV_UNDEFINED) { *out_val = ETAG_UNDEFINED; return 1; }
            if ((g_sv & STAG_MASK) == STAG_OBJECT) {
                *out_val = PTAG_OBJECT | (uint64_t)(g_sv & ~7u);
                return 2;
            }
        }
    }
    return 0;
}

static __attribute__((noinline)) int ibex_try_mega_get_key(
    const VmState *vm,
    const uint8_t *cage,
    const uint8_t *obj,
    uint32_t meta,
    uint32_t sh,
    uint32_t mkey,
    uint64_t *out_val
) {
    const MegaGetEntry *me = mega_get_entry(vm, sh, mkey);
    if (!me) return 0;
    return read_mega_entry(vm, cage, obj, meta, me, out_val);
}

static inline int ibex_try_mega_get(
    const VmState *vm,
    const uint8_t *cage,
    const uint8_t *obj,
    uint32_t meta,
    uint32_t sh,
    uint16_t mod_str_id,
    uint64_t *out_val
) {
    uint32_t mkey = (vm->cur_module_id << 16) | (uint32_t)mod_str_id;
    return ibex_try_mega_get_key(vm, cage, obj, meta, sh, mkey, out_val);
}
