/*
 * Shared module-independent AOT compact IC / call / construct / OOL value helpers.
 * Compiled once into `libibex_dispatch.a` / `libibex_aot_rt.a` with `-ffunction-sections`
 * so per-module AOT `.c` files do not re-emit ~420 lines of identical runtime helpers
 * and `ld -dead_strip` drops unused helpers in `--aot-size` binaries.
 *
 * @ref LLP 0024.003#21-move-module-independent-aot-compactcold-helpers-into-libibex_aot_rta-cratesibex-vmsrcdispatch_aot_helpersc-dispatch_abih-cratesibex-aotsrcemit_icrs-librs — shared AOT runtime helpers
 */
#include "dispatch_abi.h"
#include "dispatch_direct.h"
/* Avoid a second call on compact AOT stores. Leave interpreter layout to Clang.
 * @ref LLP 0031.000#assessment — per-tier inlining costs */
#define IBEX_ARRAY_STORE_INLINE IBEX_ALWAYS_INLINE
#include "dispatch_fast_inline.h"
#include "dispatch_ctor_inline.h"
#include <string.h>

uint32_t ibex_aot_ool_truthy(VmState *vm, const uint8_t *cage, uint64_t v) {
    return inline_truthy(vm, cage, v);
}

void ibex_aot_ool_wb(VmState *vm, uint8_t *cage, uint32_t off, uint32_t sv) {
    check_write_barrier(vm, cage, off, sv);
}

/* Value operations whose inline form costs hundreds of bytes per AOT call site. */
uint64_t ibex_aot_ool_unpack_sv(const uint8_t *cage, uint32_t sv) {
    return unpack_sv(cage, sv);
}

uint32_t ibex_aot_str_eq(VmState *vm, const uint8_t *cage, uint64_t a, uint64_t b) {
    return inline_str_strict_eq(vm, cage, a, b);
}

uint64_t ibex_aot_typeof(const VmState *vm, const uint8_t *cage, uint64_t v) {
    return inline_typeof_val(vm, cage, v);
}

int ibex_aot_in_dense_array(const VmState *vm, const uint8_t *cage, uint64_t kv, uint64_t ov) {
    return inline_in_dense_array(vm, cage, kv, ov);
}

/* ToNumber of two primitives that need no string or BigInt conversion; both outputs are always set. */
int ibex_aot_prims_to_f64(uint64_t a, uint64_t b, double *out_a, double *out_b) {
    *out_a = *out_b = 0.0;
    return inline_prim_to_f64(a, out_a) && inline_prim_to_f64(b, out_b);
}

/* `a + b` for primitives that are not both numbers: ToNumber addition or a short string concat. */
int ibex_aot_try_add(VmState *vm, uint8_t *cage, uint64_t a, uint64_t b, uint64_t *out) {
    double da, db;
    if (ibex_aot_prims_to_f64(a, b, &da, &db)) {
        *out = f64_to_u64(da + db);
        return 1;
    }
    return inline_short_ascii_concat(vm, cage, a, b, out);
}

int ibex_aot_get_callee(
    const VmState *vm,
    const uint8_t *cage,
    uint64_t ov,
    uint16_t atom_id,
    const Pic4 *pic,
    uint64_t *out_val
) {
    return inline_pic_get_obj(vm, cage, ov, pic, out_val)
        || ibex_aot_compact_get_by_id(vm, cage, ov, atom_id, pic, out_val) == 1;
}

/* Store `v` into the SmallValue slot `slot_off` bytes into the cell at `off`. Returns 0, without
 * storing, when `v` needs a BoxedDouble and the nursery is full. */
int ibex_aot_store_slot(VmState *vm, uint8_t *cage, uint32_t off, uint32_t slot_off, uint64_t v) {
    uint32_t sv;
    if (__builtin_expect(!try_pack_sv_fast(vm, cage, v, &sv), 0)) return 0;
    memcpy(cage + off + slot_off, &sv, 4);
    check_write_barrier(vm, cage, off, sv);
    return 1;
}

/* Finish an `ibex_aot_store_slot` that returned 0. Boxing the double can move the target cell, so
 * it is reloaded from the caller's register file, where the caller has spilled it. */
int32_t ibex_aot_store_slot_slow(VmState *vm, CallFrame *fp, uint64_t site, uint64_t v) {
    vm->fp = fp;
    vm->cur_ip = vm->funcs[fp->fn_id].code + AOT_SITE_PC(site);
    uint32_t sv = ibex_slow_box_double(vm, u64_to_f64(v));
    if (__builtin_expect(vm->status != DISPATCH_OK, 0)) return vm->status;
    uint32_t off = (uint32_t)fp->regs[(site >> 40) & 0xffu];
    memcpy(vm->cage_base + off + AOT_SITE_X(site), &sv, 4);
    check_write_barrier(vm, vm->cage_base, off, sv);
    return DISPATCH_OK;
}

int ibex_aot_try_array_push(VmState *vm, uint8_t *cage, uint64_t arr, uint64_t v) {
    if (__builtin_expect((arr & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    uint8_t *ar = cage + (uint32_t)arr;
    uint32_t m, len, st, pr;
    memcpy(&m, ar, 4);
    memcpy(&len, ar + 4, 4);
    memcpy(&st, ar + 12, 4);
    memcpy(&pr, ar + 16, 4);
    if (__builtin_expect((m & (0xffu | FLAG_FROZEN)) != CELL_ARRAY || pr != 0u, 0)) return 0;
    uint32_t ek = m >> 16, nl = len + 1u;
#ifdef IBEX_JIT
    if (ek > 2u) return 0; /* Shared integer literals detach in array_set. */
#endif
    if (st != 0u && (ek != 0u || v < FIRST_TAG_BITS)) {
        uint8_t *sp = cage + st;
        uint32_t cap;
        memcpy(&cap, sp + 4, 4);
        if (__builtin_expect(len >= cap, 0)) return 0;
        if (ek == 0u) memcpy(sp + 16 + (size_t)len * 8u, &v, 8);
        else if (!ibex_aot_store_slot(vm, cage, st, 16u + len * 4u, v)) return 0;
        memcpy(sp + 8, &nl, 4);
        memcpy(ar + 4, &nl, 4);
        return 1;
    }
    /* First push of a non-number: switch the empty array to SmallValue storage. */
    uint32_t sv;
    if (ek != 0u || len != 0u || vm->gc_stress || vm->nursery_ptr + 32u > vm->nursery_end || !pack_sv_noalloc(v, &sv)) return 0;
    uint32_t off = vm->nursery_ptr;
    vm->nursery_ptr = off + 32u;
    uint64_t w[4] = {
        (uint64_t)CELL_SV_ARRAY | (4ull << 32),
        1ull,
        (uint64_t)sv | ((uint64_t)SV_EMPTY << 32),
        (uint64_t)SV_EMPTY | ((uint64_t)SV_EMPTY << 32),
    };
    memcpy(cage + off, w, 32);
    m = (m & 0xffffu) | (1u << 16);
    memcpy(ar, &m, 4);
    memcpy(ar + 4, &nl, 4);
    memcpy(ar + 12, &off, 4);
    check_write_barrier(vm, cage, (uint32_t)arr, off);
    return 1;
}

/* Bump-allocate `size` bytes, or return 0 (never a valid cell offset). */
IBEX_ALWAYS_INLINE uint32_t aot_bump(VmState *vm, uint32_t size) {
    uint32_t off = vm->nursery_ptr;
    if (__builtin_expect(vm->gc_stress || off + size > vm->nursery_end, 0)) return 0u;
    vm->nursery_ptr = off + size;
    return off;
}

int ibex_aot_try_new_cell(VmState *vm, uint8_t *cage, uint64_t v, uint64_t *out) {
    /* Reserve the BoxedDouble (16 B) and the UpvalCell (16 B) together so neither can trigger GC. */
    if (__builtin_expect(vm->gc_stress || vm->nursery_ptr + 32u > vm->nursery_end, 0)) return 0;
    uint32_t sv = SV_UNDEFINED;
    (void)try_pack_sv_fast(vm, cage, v, &sv);
    uint32_t off = aot_bump(vm, 16u);
    uint64_t w[2] = { (uint64_t)CELL_UPVAL_CELL, (uint64_t)sv };
    memcpy(cage + off, w, 16);
    *out = PTAG_CELL | (uint64_t)off;
    return 1;
}

/* `uv` initializes the only upvalue when `nuv == 1`; with more, the caller stores them afterwards. */
int ibex_aot_try_new_closure(VmState *vm, uint8_t *cage, uint32_t fn_id, uint32_t nuv, uint64_t uv, uint64_t *out) {
    uint32_t sv;
    if (__builtin_expect(!pack_sv_noalloc(uv, &sv), 0)) return 0;
    uint32_t off = aot_bump(vm, (24u + nuv * 4u + 7u) & ~7u);
    if (__builtin_expect(off == 0u, 0)) return 0;
    uint8_t *p = cage + off;
    uint64_t w[3] = {
        (uint64_t)(CELL_CLOSURE | (nuv << 16)) | ((uint64_t)fn_id << 32),
        (uint64_t)vm->function_proto,
        (uint64_t)vm->cur_module_id << 32,
    };
    memcpy(p, w, 24);
    for (uint32_t i = 0; i < nuv; i++) memcpy(p + 24 + (size_t)i * 4u, &sv, 4);
    *out = PTAG_OBJECT | (uint64_t)off;
    return 1;
}

int ibex_aot_try_new_object(VmState *vm, uint8_t *cage, uint32_t icap, uint64_t *out) {
    uint32_t off = aot_bump(vm, (16u + icap * 4u + 7u) & ~7u);
    if (__builtin_expect(off == 0u, 0)) return 0;
    uint8_t *p = cage + off;
    uint64_t w[2] = {
        (uint64_t)(CELL_OBJECT | (icap << 16)) | ((uint64_t)vm->empty_shape_id << 32),
        (uint64_t)vm->object_proto << 32,
    };
    memcpy(p, w, 16);
    uint32_t emp = SV_EMPTY;
    for (uint32_t i = 0; i < icap; i++) memcpy(p + 16 + (size_t)i * 4u, &emp, 4);
    *out = PTAG_OBJECT | (uint64_t)off;
    return 1;
}

int ibex_aot_try_new_object_buf(VmState *vm, uint8_t *cage, uint32_t tid, uint64_t *out) {
    return inline_new_object_buf_fast(vm, cage, (uint16_t)tid, out);
}

int ibex_aot_try_new_array(VmState *vm, uint8_t *cage, uint32_t cap, uint64_t *out) {
    uint32_t da_size = 16u + cap * 8u;
    uint32_t off = aot_bump(vm, da_size + SIZE_ARRAY_CELL);
    if (__builtin_expect(off == 0u, 0)) return 0;
    uint64_t dw[2] = { (uint64_t)CELL_DOUBLE_ARRAY | ((uint64_t)cap << 32), 0u };
    uint64_t aw[3] = {
        (uint64_t)CELL_ARRAY,
        (uint64_t)vm->array_proto | ((uint64_t)off << 32),
        (uint64_t)vm->empty_shape_id << 32,
    };
    memcpy(cage + off, dw, 16);
    memcpy(cage + off + da_size, aw, 24);
    *out = PTAG_OBJECT | (uint64_t)(off + da_size);
    return 1;
}

int ibex_aot_try_new_array_buf(VmState *vm, uint8_t *cage, uint32_t tid, uint64_t *out) {
    return inline_new_array_buf_fast(vm, cage, (uint16_t)tid, out);
}

/* `.length` of typed arrays and `{ length }` objects; arrays and strings are handled at the call site. */
int ibex_aot_get_length(const VmState *vm, const uint8_t *cage, uint64_t v, uint64_t *out_val) {
    if ((v & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *o = cage + (uint32_t)v;
    uint64_t hdr;
    memcpy(&hdr, o, 8);
    uint32_t m = (uint32_t)hdr, k = m & 0xffu, w1 = (uint32_t)(hdr >> 32);
    if (k == CELL_TYPED_ARRAY && (m & FLAG_TA_AUTO_LEN) == 0u) {
        uint32_t ab, tp, ta_h;
        memcpy(&ab, o + 8, 4);
        memcpy(&tp, o + 32, 4);
        memcpy(&ta_h, o + 24, 4);
        if (ab == 0u || tp != 0u) return 0;
        uint32_t am, aept, el;
        const uint8_t *ep;
        memcpy(&am, cage + ab, 4);
        memcpy(&aept, cage + ab + 16, 4);
        if ((am & 0xffu) != CELL_ARRAY_BUFFER || (am & FLAG_AB_RESIZABLE) != 0u || aept != ta_h
            || !ept_resolve_buffer_ro(vm, aept, &ep, &el)) return 0;
        *out_val = f64_to_u64((double)w1);
        return 1;
    }
    if (k != CELL_OBJECT) return 0;
    if (w1 != 0u) {
        for (uint32_t i = 0; i < 4u; i++) {
            if (vm->obj_len_shapes[i] != w1) continue;
            uint32_t sl = vm->obj_len_slots[i], sv;
            if (sl >= (m >> 16)) break;
            memcpy(&sv, o + OFF_OBJ_SLOTS + (size_t)sl * 4u, 4);
            *out_val = unpack_sv(cage, sv);
            return 1;
        }
    }
    return ibex_aot_try_mega_get_key(vm, cage, o, w1, m >> 16, 0xffffffffu, out_val) == 1;
}

static __attribute__((always_inline)) inline void aot_fill_undef_fast(uint64_t *dst, uint32_t from, uint32_t to) {
    if (from >= to) return;
    uint32_t n = to - from;
    uint64_t *p = dst + from;
    uint64_t u = ETAG_UNDEFINED;
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
    if (n <= 8u) {
        fill_undef_regs(dst, from, to);
        return;
    }
#endif
    while (n >= 8u) {
        p[0] = u; p[1] = u; p[2] = u; p[3] = u;
        p[4] = u; p[5] = u; p[6] = u; p[7] = u;
        p += 8;
        n -= 8u;
        /* Prevent Clang LoopIdiomRecognize from lowering short fills into _platform_memset_pattern16 PLT calls. */
        __asm__ volatile("" : "+r"(p) : : "memory");
    }
    switch (n) {
        case 7: p[6] = u; IBEX_FALLTHROUGH;
        case 6: p[5] = u; IBEX_FALLTHROUGH;
        case 5: p[4] = u; IBEX_FALLTHROUGH;
        case 4: p[3] = u; IBEX_FALLTHROUGH;
        case 3: p[2] = u; IBEX_FALLTHROUGH;
        case 2: p[1] = u; IBEX_FALLTHROUGH;
        case 1: p[0] = u; IBEX_FALLTHROUGH;
        default: break;
    }
}

int ibex_aot_try_mega_get_key(
    const VmState *vm,
    const uint8_t *cage,
    const uint8_t *o,
    uint32_t sh,
    uint32_t ic,
    uint32_t mkey,
    uint64_t *out_val
) {
    uint32_t base = ((sh * 2654435761u) ^ (mkey * 40503u)) & 4094u;
    const MegaGetEntry *me = &vm->mega_get[base];
    if (__builtin_expect(me->shape_id != sh || me->mod_key != mkey, 0)) {
        me = &vm->mega_get[base + 1u];
        if (__builtin_expect(me->shape_id != sh || me->mod_key != mkey, 0)) return 0;
    }
    uint32_t ke = me->kind_epoch, kd = ke & 0xffu, sl = me->slot;
    if (__builtin_expect(kd == PIC_OWN_INLINE || kd == PIC_OWN_OVERFLOW, 1)) {
        uint32_t rsl = (kd == PIC_OWN_INLINE) ? sl : (me->aux_u32 + sl);
        return inline_read_own_slot(cage, o, ic, rsl, out_val);
    } else if (kd == PIC_PROTO_INLINE && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
        uint32_t sv;
        memcpy(&sv, cage + me->aux_u32 + 16 + (size_t)sl * 4u, 4);
        *out_val = unpack_sv(cage, sv);
        return 1;
    } else if (kd == PIC_PROTO_OVERFLOW && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
        uint32_t ov, ovl, sv;
        memcpy(&ov, cage + me->aux_u32 + 8, 4);
        if (ov != 0u) {
            memcpy(&ovl, cage + ov + 8, 4);
            if (sl < ovl) {
                memcpy(&sv, cage + ov + 16 + (size_t)sl * 4u, 4);
                *out_val = unpack_sv(cage, sv);
                return 1;
            }
        }
    } else if (kd == PIC_ABSENT && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
        *out_val = ETAG_UNDEFINED;
        return 1;
    } else if (kd == PIC_OWN_GETTER || (kd == PIC_PROTO_GETTER && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu))) {
        const uint8_t *h = (kd == PIC_OWN_GETTER) ? o : (cage + me->aux_u32);
        uint32_t hm, acc_sv;
        memcpy(&hm, h, 4);
        uint32_t hic = hm >> 16;
        if (sl < hic) {
            memcpy(&acc_sv, h + 16 + (size_t)sl * 4u, 4);
        } else {
            uint32_t ov, ovl;
            memcpy(&ov, h + 8, 4);
            if (ov == 0u) return 0;
            memcpy(&ovl, cage + ov + 8, 4);
            if (sl - hic >= ovl) return 0;
            memcpy(&acc_sv, cage + ov + 16 + (size_t)(sl - hic) * 4u, 4);
        }
        if ((acc_sv & STAG_MASK) == STAG_CELL) {
            uint32_t gsv;
            memcpy(&gsv, cage + (acc_sv & ~7u) + 16, 4);
            if (gsv == SV_UNDEFINED) { *out_val = ETAG_UNDEFINED; return 1; }
            if ((gsv & STAG_MASK) == STAG_OBJECT) { *out_val = PTAG_OBJECT | (uint64_t)(gsv & ~7u); return 2; }
        }
    }
    return 0;
}

static inline int aot_try_mega_get(
    const VmState *vm,
    const uint8_t *cage,
    const uint8_t *o,
    uint32_t sh,
    uint32_t ic,
    uint16_t atom_id,
    uint64_t *out_val
) {
    return ibex_aot_try_mega_get_key(vm, cage, o, sh, ic, (vm->cur_module_id << 16) | (uint32_t)atom_id, out_val);
}

int ibex_aot_cold_pic_get_extra(
    const VmState *vm,
    const uint8_t *cage,
    const uint8_t *o,
    uint32_t sh,
    uint32_t ic,
    uint16_t atom_id,
    const Pic4 *pic,
    uint64_t *out_val
) {
    for (int k = 0; k < 4; k++) {
        if (pic->entries[k].shape_id == sh) {
            uint32_t ke = pic->entries[k].kind_epoch, kd = ke & 0xffu, sl = pic->entries[k].slot;
            if (kd == PIC_OWN_INLINE || kd == PIC_OWN_OVERFLOW) {
                uint32_t rsl = (kd == PIC_OWN_INLINE) ? sl : (pic->entries[k].aux_u32 + sl);
                return inline_read_own_slot(cage, o, ic, rsl, out_val);
            } else if (kd == PIC_PROTO_INLINE && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
                uint32_t sv;
                memcpy(&sv, cage + pic->entries[k].aux_u32 + 16 + (size_t)sl * 4u, 4);
                *out_val = unpack_sv(cage, sv);
                return 1;
            } else if (kd == PIC_PROTO_OVERFLOW && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
                uint32_t ov, ovl, sv;
                memcpy(&ov, cage + pic->entries[k].aux_u32 + 8, 4);
                if (ov != 0u) {
                    memcpy(&ovl, cage + ov + 8, 4);
                    if (sl < ovl) {
                        memcpy(&sv, cage + ov + 16 + (size_t)sl * 4u, 4);
                        *out_val = unpack_sv(cage, sv);
                        return 1;
                    }
                }
            } else if (kd == PIC_ABSENT && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
                *out_val = ETAG_UNDEFINED;
                return 1;
            } else if (kd == PIC_OWN_GETTER || (kd == PIC_PROTO_GETTER && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu))) {
                const uint8_t *h = (kd == PIC_OWN_GETTER) ? o : (cage + pic->entries[k].aux_u32);
                uint32_t hm, acc_sv;
                memcpy(&hm, h, 4);
                uint32_t hic = hm >> 16;
                if (sl < hic) {
                    memcpy(&acc_sv, h + 16 + (size_t)sl * 4u, 4);
                } else {
                    uint32_t ov, ovl;
                    memcpy(&ov, h + 8, 4);
                    if (ov == 0u) return 0;
                    memcpy(&ovl, cage + ov + 8, 4);
                    if (sl - hic >= ovl) return 0;
                    memcpy(&acc_sv, cage + ov + 16 + (size_t)(sl - hic) * 4u, 4);
                }
                if ((acc_sv & STAG_MASK) == STAG_CELL) {
                    uint32_t gsv;
                    memcpy(&gsv, cage + (acc_sv & ~7u) + 16, 4);
                    if (gsv == SV_UNDEFINED) { *out_val = ETAG_UNDEFINED; return 1; }
                    if ((gsv & STAG_MASK) == STAG_OBJECT) { *out_val = PTAG_OBJECT | (uint64_t)(gsv & ~7u); return 2; }
                }
            } else if (kd == PIC_DATAVIEW_BYTE_LEN && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
                if (ic >= 3u) {
                    uint32_t sv0, sv2;
                    memcpy(&sv0, o + 16, 4);
                    memcpy(&sv2, o + 24, 4);
                    if ((sv0 & STAG_MASK) == STAG_OBJECT) {
                        const uint8_t *ab = cage + (sv0 & ~7u);
                        uint32_t abm, abh;
                        memcpy(&abm, ab, 4);
                        memcpy(&abh, ab + 16, 4);
                        const uint8_t *_ep;
                        uint32_t _el;
                        if ((abm & 0xffu) == CELL_ARRAY_BUFFER && (abm & FLAG_AB_RESIZABLE) == 0u
                            && ept_resolve_buffer_ro(vm, abh, &_ep, &_el)) {
                            *out_val = unpack_sv(cage, sv2);
                            return 1;
                        }
                    }
                }
            }
            return 0;
        }
    }
    return aot_try_mega_get(vm, cage, o, sh, ic, atom_id, out_val);
}

int ibex_aot_cold_pic_put_poly(
    VmState *vm,
    uint8_t *cage,
    uint32_t off,
    uint32_t sh,
    uint32_t ic,
    uint32_t atom_id,
    const Pic4 *pic,
    uint64_t val
) {
    const PicEntry *e = pic->entries;
    uint32_t ke = 0u, kd = 0u, sl = 0u, aux = 0u;
    if (__builtin_expect(e[0].shape_id == sh, 1)) {
        ke = e[0].kind_epoch; sl = e[0].slot; aux = e[0].aux_u32;
    } else if (e[1].shape_id == sh) {
        ke = e[1].kind_epoch; sl = e[1].slot; aux = e[1].aux_u32;
    } else if (e[2].shape_id == sh) {
        ke = e[2].kind_epoch; sl = e[2].slot; aux = e[2].aux_u32;
    } else if (e[3].shape_id == sh) {
        ke = e[3].kind_epoch; sl = e[3].slot; aux = e[3].aux_u32;
    } else if (e[3].shape_id != 0u) {
        uint32_t mkey = (vm->cur_module_id << 16) | atom_id;
        const MegaGetEntry *mp = &vm->mega_put[((sh * 2654435761u) ^ (mkey * 40503u)) & 1023u];
        if (mp->shape_id != sh || mp->mod_key != mkey) return 0;
        ke = mp->kind_epoch; sl = mp->slot; aux = mp->aux_u32;
    } else {
        return 0;
    }
    kd = ke & 0xffu;
    if (__builtin_expect(kd == PIC_OWN_INLINE, 1)) {
        uint32_t sv;
        if (__builtin_expect(sl < ic && try_pack_sv_fast(vm, cage, val, &sv), 1)) {
            memcpy(cage + off + 16 + (size_t)sl * 4u, &sv, 4);
            check_write_barrier(vm, cage, off, sv);
            return 1;
        }
        return 0;
    }
    if (kd == PIC_OWN_OVERFLOW) {
        uint32_t rsl = aux + sl, sv;
        if (!try_pack_sv_fast(vm, cage, val, &sv)) return 0;
        if (rsl < ic) {
            memcpy(cage + off + 16 + (size_t)rsl * 4u, &sv, 4);
            check_write_barrier(vm, cage, off, sv);
            return 1;
        }
        uint32_t ovf;
        memcpy(&ovf, cage + off + 8, 4);
        if (ovf != 0u) {
            uint32_t ovl;
            memcpy(&ovl, cage + ovf + 8, 4);
            if ((rsl - ic) < ovl) {
                memcpy(cage + ovf + 16 + (size_t)(rsl - ic) * 4u, &sv, 4);
                check_write_barrier(vm, cage, ovf, sv);
                return 1;
            }
        }
    } else if (kd == PIC_ADD_INLINE && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu) && __builtin_expect(sl < ic, 1)) {
        uint32_t sv;
        if (!try_pack_sv_fast(vm, cage, val, &sv)) return 0;
        uint8_t *o2 = cage + off;
        memcpy(o2 + 16 + (size_t)sl * 4u, &sv, 4);
        memcpy(o2 + 4, &aux, 4);
        check_write_barrier(vm, cage, off, sv);
        return 1;
    } else if (kd == PIC_ADD_OVERFLOW && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
        return ibex_try_put_add_overflow(vm, cage, off, cage + off, ic, sl, aux, val);
    }
    return 0;
}

int ibex_aot_pic_get_synth_cell(
    const VmState *vm,
    const uint8_t *cage,
    const uint8_t *o,
    uint64_t ohdr,
    const Pic4 *pic,
    uint64_t *out_val
) {
    uint32_t meta = (uint32_t)ohdr, kind = meta & 0xffu, synth = 0u;
    if (kind == CELL_ARRAY) {
        uint32_t proto, props;
        memcpy(&proto, o + 8, 4);
        memcpy(&props, o + 16, 4);
        if (props != 0u) {
            if (inline_pic_get_own_props(cage, props, pic, out_val)) return 1;
            if (proto == vm->array_proto) {
                uint32_t psh;
                memcpy(&psh, cage + props + 4, 4);
                if (psh < 0x80000000u) synth = psh | 0x80000000u;
            }
        } else if (proto == vm->array_proto) synth = SYNTH_SHAPE_ARRAY;
    } else if (kind == CELL_MAP) {
        uint32_t proto, props;
        memcpy(&proto, o + 8, 4);
        memcpy(&props, o + 16, 4);
        if (props == 0u && proto == vm->map_proto) synth = SYNTH_SHAPE_MAP;
    } else if (kind == CELL_SET) {
        uint32_t proto, props;
        memcpy(&proto, o + 8, 4);
        memcpy(&props, o + 16, 4);
        if (props == 0u && proto == vm->set_proto) synth = SYNTH_SHAPE_SET;
    } else if (kind == CELL_REGEXP) {
        uint32_t proto, props;
        memcpy(&proto, o + 8, 4);
        memcpy(&props, o + 24, 4);
        if (props == 0u && proto == vm->regexp_proto) synth = SYNTH_SHAPE_REGEXP;
    } else if (kind == CELL_PROMISE) {
        uint32_t proto, props;
        memcpy(&proto, o + 8, 4);
        memcpy(&props, o + 20, 4);
        if (props == 0u && proto == vm->promise_proto) synth = SYNTH_SHAPE_PROMISE;
    } else if (kind == CELL_TYPED_ARRAY && (meta & (FLAG_TA_AUTO_LEN | FLAG_TA_CUSTOM_PROTO)) == 0u) {
        uint32_t ab_off, props;
        memcpy(&ab_off, o + 8, 4);
        memcpy(&props, o + 32, 4);
        if (ab_off != 0u && props == 0u) {
            const uint8_t *ab = cage + ab_off;
            uint32_t abm, abh;
            memcpy(&abm, ab, 4);
            memcpy(&abh, ab + 16, 4);
            const uint8_t *_ep;
            uint32_t _el;
            if ((abm & 0xffu) == CELL_ARRAY_BUFFER && (abm & FLAG_AB_RESIZABLE) == 0u
                && ept_resolve_buffer_ro(vm, abh, &_ep, &_el)) synth = SYNTH_SHAPE_TYPED_ARRAY;
        }
    } else if (kind == CELL_ARRAY_BUFFER && (meta & FLAG_AB_SHARED) == 0u) {
        uint32_t proto, props;
        memcpy(&proto, o + 12, 4);
        memcpy(&props, o + 24, 4);
        if (props == 0u && proto == vm->array_buffer_proto) synth = SYNTH_SHAPE_ARRAY_BUFFER;
    } else if (kind == CELL_WEAKMAP) {
        uint32_t proto, props;
        memcpy(&proto, o + 8, 4);
        memcpy(&props, o + 16, 4);
        if (props == 0u && proto == vm->weakmap_proto) synth = SYNTH_SHAPE_WEAKMAP;
    } else if (kind == CELL_NATIVE_FN || kind == CELL_CLOSURE) {
        uint32_t proto, props;
        memcpy(&proto, o + 8, 4);
        memcpy(&props, o + 16, 4);
        if (props != 0u) {
            if (inline_pic_get_own_props(cage, props, pic, out_val)) return 1;
            if (proto == vm->function_proto) {
                uint32_t psh;
                memcpy(&psh, cage + props + 4, 4);
                if (psh < 0x40000000u) synth = psh | 0x40000000u;
            }
        } else if (proto == vm->function_proto) synth = SYNTH_SHAPE_FUNCTION;
    }
    return synth ? inline_pic_get_synth_cell(vm, cage, o, ohdr, synth, pic, out_val) : 0;
}

int ibex_aot_compact_get_by_id(
    const VmState *vm,
    const uint8_t *cage,
    uint64_t ov,
    uint16_t atom_id,
    const Pic4 *pic,
    uint64_t *out_val
) {
    if (__builtin_expect((ov & PTAG_MASK) == PTAG_OBJECT, 1)) {
        const uint8_t *o = cage + (uint32_t)ov;
        uint64_t hdr;
        memcpy(&hdr, o, 8);
        uint32_t kind = (uint32_t)hdr & 0xffu;
        if (__builtin_expect(kind == CELL_OBJECT, 1)) {
            uint32_t sh = (uint32_t)(hdr >> 32), ic = ((uint32_t)hdr) >> 16;
            return ibex_aot_cold_pic_get_extra(vm, cage, o, sh, ic, atom_id, pic, out_val);
        }
        return ibex_aot_pic_get_synth_cell(vm, cage, o, hdr, pic, out_val);
    } else if ((ov & PTAG_MASK) == PTAG_STRING) {
        return inline_pic_get_proto_synth(vm, cage, SYNTH_SHAPE_STRING, pic, out_val);
    } else if (ov < FIRST_TAG_BITS) {
        return inline_pic_get_proto_synth(vm, cage, SYNTH_SHAPE_NUMBER, pic, out_val);
    }
    return 0;
}

int ibex_aot_try_put_arr_len(
    uint8_t *cage,
    uint8_t *o,
    uint64_t hdr,
    const Pic4 *pic,
    uint64_t val
) {
    uint32_t meta = (uint32_t)hdr;
    if ((meta & (FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) != 0u || (meta >> 16) > 1u || val >= FIRST_TAG_BITS) return 0;
    uint32_t props;
    memcpy(&props, o + 16, 4);
    if (props != 0u || pic->entries[0].shape_id != SYNTH_SHAPE_ARRAY || (pic->entries[0].kind_epoch & 0xffu) != PIC_ARRAY_LEN_PUT) return 0;
    double nd = u64_to_f64(val);
    uint32_t clen = (uint32_t)(hdr >> 32);
    if (nd < 0.0 || nd > (double)clen || (double)(uint32_t)nd != nd) return 0;
    uint32_t nlen = (uint32_t)nd;
    uint32_t st;
    memcpy(&st, o + 12, 4);
    if (st != 0u) {
        uint8_t *stp = cage + st;
        uint32_t sc, sl;
        memcpy(&sc, stp + 4, 4);
        memcpy(&sl, stp + 8, 4);
        if (sl > sc) return 0;
        if (nlen < sl) {
            if ((meta >> 16) != 0u) {
                if (sl - nlen > 64u) return 0;
                uint32_t emp = SV_EMPTY;
                for (uint32_t _i = nlen; _i < sl; _i++) memcpy(stp + 16 + (size_t)_i * 4u, &emp, 4);
            }
            memcpy(stp + 8, &nlen, 4);
        }
    }
    memcpy(o + 4, &nlen, 4);
    return 1;
}

static int has_cached_setter(const uint8_t *cage, uint64_t obj, const Pic4 *pic) {
    if ((obj & PTAG_MASK) != PTAG_OBJECT) return 0;
    uint64_t header;
    memcpy(&header, cage + (uint32_t)obj, sizeof(header));
    if ((uint8_t)header != CELL_OBJECT) return 0;
    uint32_t shape = (uint32_t)(header >> 32);
    for (unsigned i = 0; i < 4; ++i) {
        const PicEntry *entry = &pic->entries[i];
        if (entry->shape_id == shape) {
            unsigned kind = entry->kind_epoch & 0xffu;
            return kind == PIC_OWN_SETTER || kind == PIC_PROTO_SETTER;
        }
    }
    return 0;
}

/* @ref LLP 0004#cached-setter-calls — only replay a store before any effect. */
int ibex_aot_put_by_id_or_defer(VmState *vm, uint64_t obj, uint64_t val, uint32_t atom, Pic4 *pic) {
    if (has_cached_setter(vm->cage_base, obj, pic)) return 1;
    uint64_t setter = 0;
    int32_t err = ibex_slow_put_by_id_dispatch(vm, obj, val, atom, pic, &setter);
    return err == 0 && vm->status == DISPATCH_OK && setter != 0;
}

int ibex_aot_compact_put_by_id(
    VmState *vm,
    uint8_t *cage,
    uint64_t ov,
    uint64_t val,
    uint32_t atom_id,
    const Pic4 *pic
) {
    if (__builtin_expect((ov & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    uint32_t off = (uint32_t)ov;
    uint8_t *o = cage + off;
    uint64_t hdr;
    memcpy(&hdr, o, 8);
    uint32_t kind = (uint32_t)hdr & 0xffu;
    if (__builtin_expect(kind != CELL_OBJECT, 0)) {
        return (kind == CELL_ARRAY) ? ibex_aot_try_put_arr_len(cage, o, hdr, pic, val) : 0;
    }
    uint32_t sh = (uint32_t)(hdr >> 32), ic = ((uint32_t)hdr) >> 16;
    return ibex_aot_cold_pic_put_poly(vm, cage, off, sh, ic, atom_id, pic, val);
}

int ibex_aot_compact_get_by_val(
    const VmState *vm,
    const uint8_t *cage,
    uint64_t ov,
    uint64_t kv,
    uint64_t *out_val
) {
    if (__builtin_expect(((ov & PTAG_MASK) == PTAG_OBJECT) & (kv < FIRST_TAG_BITS), 1)) {
        const uint8_t *o = cage + (uint32_t)ov;
        uint64_t hdr;
        memcpy(&hdr, o, 8);
        uint32_t m = (uint32_t)hdr, len = (uint32_t)(hdr >> 32), k = m & 0xffu;
        if (__builtin_expect(kv < UINT64_C(0x41e0000000000000), 1)) {
            double kd = u64_to_f64(kv);
            uint32_t idx = (uint32_t)kd;
            if (__builtin_expect((double)idx == kd, 1)) {
                if (k == CELL_ARRAY && idx < len) {
                    uint32_t st;
                    memcpy(&st, o + 12, 4);
                    uint16_t ek = (uint16_t)(m >> 16);
                    if (st != 0u) {
                        if (ek == 0u) {
                            uint32_t dl;
                            memcpy(&dl, cage + st + 8, 4);
                            if (idx < dl) {
                                double dv;
                                memcpy(&dv, cage + st + 16 + (size_t)idx * 8u, 8);
                                *out_val = f64_to_u64(dv);
                                return 1;
                            }
                        } else {
                            uint32_t sl;
                            memcpy(&sl, cage + st + 8, 4);
                            if (idx < sl) {
                                uint32_t sv;
                                memcpy(&sv, cage + st + 16 + (size_t)idx * 4u, 4);
                                if (sv != SV_EMPTY) {
                                    *out_val = unpack_sv(cage, sv);
                                    return 1;
                                }
                            }
                        }
                    }
                } else if (k == CELL_TYPED_ARRAY && idx < len) {
                    if (inline_ta_get(vm, cage, o, m, idx, out_val)) return 1;
                } else if (k == CELL_OBJECT && (m & FLAG_OBJ_NON_CONFIG) != 0u && len != 0u) {
                    uint32_t aic = m >> 16;
                    if (aic >= 5u && aic <= 20u && idx < aic - 4u && vm->args_shapes[aic - 4u] == len) {
                        uint32_t sv; memcpy(&sv, o + 16 + (size_t)idx * 4u, 4);
                        *out_val = unpack_sv(cage, sv); return 1;
                    }
                }
                if (k == CELL_OBJECT && idx < 0x7fff0000u) {
                    const ByValEntry *be = inline_by_val_get_raw_4way(vm->by_val_get, len, 0x80000000u | idx);
                    if (be != NULL) return inline_by_val_get_read(cage, o, m >> 16, be, out_val);
                }
                if (k == CELL_ARRAY && (m & FLAG_ARRAY_HAS_INDEX_PROPS) == 0u && (m >> 16) <= 2u
                    && vm->array_push_clean_epoch == vm->proto_epoch) {
                    uint32_t apr, apo;
                    memcpy(&apr, o + 8, 4);
                    memcpy(&apo, o + 16, 4);
                    if (apr == vm->array_proto && apo == 0u) { *out_val = ETAG_UNDEFINED; return 1; }
                }
            }
        }
        if (ibex_try_get_by_val_int_fast(vm, cage, ov, kv, out_val)) return 1;
    } else if (((ov & PTAG_MASK) == PTAG_STRING) & (kv < UINT64_C(0x41e0000000000000))) {
        double kd = u64_to_f64(kv);
        int32_t si = (int32_t)kd;
        if ((double)si == kd) {
            uint32_t idx = (uint32_t)si;
            const uint8_t *sc = cage + (uint32_t)ov;
            uint32_t sm;
            memcpy(&sm, sc, 4);
            const uint8_t *sd;
            uint32_t sl, sb;
            if (str_raw_view(vm, cage, sc, sm, &sd, &sl, &sb)) {
                if (idx < sl) {
                    uint16_t cu;
                    if ((sm & FLAG_TWO_BYTE) == 0u) cu = sd[idx];
                    else memcpy(&cu, sd + (size_t)idx * 2u, 2);
                    if (cu < 128u) {
                        uint32_t cp = vm->ascii_chars[cu];
                        if (cp != 0u) { *out_val = PTAG_STRING | (uint64_t)cp; return 1; }
                    }
                }
            }
        }
    } else if (((ov & PTAG_MASK) == PTAG_OBJECT) & ((kv & PTAG_MASK) == PTAG_STRING)) {
        const uint8_t *o = cage + (uint32_t)ov;
        uint32_t m;
        memcpy(&m, o, 4);
        if ((m & 0xffu) == CELL_OBJECT) {
            uint32_t sh;
            memcpy(&sh, o + 4, 4);
            uint32_t kp = (uint32_t)kv;
            const ByValEntry *be = inline_by_val_lookup_2way(vm, (uint8_t *)cage, vm->by_val_get, sh, kp);
            if (be != NULL) return inline_by_val_get_read(cage, o, m >> 16, be, out_val);
            if (__builtin_expect(sh != 0u && sh == vm->null_proto_shape_id, 0)) {
                uint32_t op; memcpy(&op, o + 12, 4);
                if (op == 0u) { *out_val = ETAG_UNDEFINED; return 1; }
            }
        } else if ((m & 0xffu) == CELL_ARRAY) {
            uint32_t idx;
            if (parse_ascii_arr_idx(vm, cage, kv, &idx)) {
                uint32_t len;
                memcpy(&len, o + 4, 4);
                if (idx < len) {
                    uint32_t st;
                    memcpy(&st, o + 12, 4);
                    if (st != 0u) {
                        uint32_t sl;
                        memcpy(&sl, cage + st + 8, 4);
                        if (idx < sl) {
                            if ((m >> 16) == 0u) {
                                double dv;
                                memcpy(&dv, cage + st + 16 + (size_t)idx * 8u, 8);
                                *out_val = f64_to_u64(dv);
                                return 1;
                            } else {
                                uint32_t sv;
                                memcpy(&sv, cage + st + 16 + (size_t)idx * 4u, 4);
                                if (sv != SV_EMPTY) { *out_val = unpack_sv(cage, sv); return 1; }
                            }
                        }
                    }
                }
            }
        }
    } else if ((ov == ETAG_TRUE || ov == ETAG_FALSE) && (kv & PTAG_MASK) == PTAG_STRING) {
        if (ibex_try_get_by_val_bool_str(vm, (uint8_t *)cage, kv, out_val)) return 1;
    } else if (((ov & PTAG_MASK) == PTAG_OBJECT) & ((kv & ETAG_MASK) == ETAG_SYMBOL)) {
        uint32_t sym_id = (uint32_t)kv;
        if (sym_id < 0x7fffffffu) {
            const uint8_t *o = cage + (uint32_t)ov;
            uint64_t hdr;
            memcpy(&hdr, o, 8);
            uint32_t m = (uint32_t)hdr, k = m & 0xffu, mk = sym_id | 0x80000000u;
            if (k == CELL_OBJECT) {
                uint32_t sh = (uint32_t)(hdr >> 32);
                if (__builtin_expect(sh == vm->iter_obj_shape && sh != 0u, 0)) {
                    uint32_t ipr;
                    memcpy(&ipr, o + 12, 4);
                    return (ipr != 0u && ipr < 0x40000000u)
                        && ibex_aot_try_mega_get_key(vm, cage, NULL, 0x80000000u | ipr, 0u, mk, out_val) == 1;
                }
                return ibex_aot_try_mega_get_key(vm, cage, o, sh, m >> 16, mk, out_val) == 1;
            } else if (k == CELL_ARRAY) {
                uint32_t pr, po;
                memcpy(&pr, o + 8, 4);
                memcpy(&po, o + 16, 4);
                if (po == 0u && pr == vm->array_proto)
                    return ibex_aot_try_mega_get_key(vm, cage, NULL, SYNTH_SHAPE_ARRAY, 0u, mk, out_val) == 1;
            } else if (k == CELL_MAP) {
                uint32_t pr, po;
                memcpy(&pr, o + 8, 4);
                memcpy(&po, o + 16, 4);
                if (po == 0u && pr != 0u) {
                    uint32_t s = (pr == vm->map_proto) ? SYNTH_SHAPE_MAP : (pr < 0x3fffff00u ? (0xc0000000u | pr) : 0u);
                    if (s != 0u) return ibex_aot_try_mega_get_key(vm, cage, NULL, s, 0u, mk, out_val) == 1;
                }
            } else if (k == CELL_SET) {
                uint32_t pr, po;
                memcpy(&pr, o + 8, 4);
                memcpy(&po, o + 16, 4);
                if (po == 0u && pr != 0u) {
                    uint32_t s = (pr == vm->set_proto) ? SYNTH_SHAPE_SET : (pr < 0x3fffff00u ? (0xc0000001u | pr) : 0u);
                    if (s != 0u) return ibex_aot_try_mega_get_key(vm, cage, NULL, s, 0u, mk, out_val) == 1;
                }
            }
        }
    }
    return 0;
}

int ibex_aot_compact_put_by_val(
    VmState *vm,
    uint8_t *cage,
    uint64_t ov,
    uint64_t kv,
    uint64_t vv
) {
    if (__builtin_expect(((ov & PTAG_MASK) == PTAG_OBJECT) & (kv < FIRST_TAG_BITS), 1)) {
        uint8_t *o = cage + (uint32_t)ov;
        uint64_t hdr;
        memcpy(&hdr, o, 8);
        uint32_t m = (uint32_t)hdr, len = (uint32_t)(hdr >> 32), k = m & 0xffu;
        if (__builtin_expect(kv < UINT64_C(0x41e0000000000000), 1)) {
            double kd = u64_to_f64(kv);
            uint32_t idx = (uint32_t)kd;
            if (__builtin_expect((double)idx == kd, 1)) {
                if (k == CELL_ARRAY && idx < len && (m & (FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) == 0u) {
                    uint32_t st;
                    memcpy(&st, o + 12, 4);
                    uint16_t ek = (uint16_t)(m >> 16);
                    if (st != 0u) {
                        if (ek == 0u && vv < FIRST_TAG_BITS) {
                            uint32_t dl;
                            memcpy(&dl, cage + st + 8, 4);
                            if (idx < dl) {
                                double dv = u64_to_f64(vv);
                                memcpy(cage + st + 16 + (size_t)idx * 8u, &dv, 8);
                                return 1;
                            }
                        } else if (ek == 1u || ek == 2u) {
                            if (inline_arr_sv_put_fast(vm, cage, o, ek, st, idx, vv)) return 1;
                        }
                    }
                } else if (k == CELL_ARRAY && idx == len && (m & (FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) == 0u) {
                    if (ibex_try_put_arr_append(vm, cage, (uint32_t)ov, o, m, len, vv)) return 1;
                } else if (k == CELL_TYPED_ARRAY && idx < len) {
                    if (inline_ta_put(vm, cage, o, m, idx, vv)) return 1;
                } else if (k == CELL_OBJECT && idx < 0x7fff0000u) {
                    const ByValEntry *be = inline_by_val_lookup_raw_2way(vm->by_val_put, len, 0x80000000u | idx);
                    if (be != NULL && inline_by_val_put_apply(vm, cage, (uint32_t)ov, o, m, be, vv)) return 1;
                }
            }
        }
        if (ibex_try_put_by_val_int_fast(vm, cage, ov, kv, vv)) return 1;
    } else if (((ov & PTAG_MASK) == PTAG_OBJECT) & ((kv & PTAG_MASK) == PTAG_STRING)) {
        uint32_t off = (uint32_t)ov;
        uint8_t *o = cage + off;
        uint32_t m;
        memcpy(&m, o, 4);
        if ((m & (0xffu | FLAG_FROZEN)) == CELL_OBJECT) {
            uint32_t sh;
            memcpy(&sh, o + 4, 4);
            uint32_t kp = (uint32_t)kv;
            const ByValEntry *be = inline_by_val_lookup_2way(vm, cage, vm->by_val_put, sh, kp);
            if (be != NULL && inline_by_val_put_apply(vm, cage, off, o, m, be, vv)) return 1;
        } else if ((m & 0xffu) == CELL_ARRAY && (m & (FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) == 0u) {
            uint32_t idx;
            if (parse_ascii_arr_idx(vm, cage, kv, &idx)) {
                uint32_t len;
                memcpy(&len, o + 4, 4);
                if (idx < len) {
                    uint32_t st;
                    memcpy(&st, o + 12, 4);
                    if (st != 0u) {
                        uint16_t ek = (uint16_t)(m >> 16);
                        if (ek == 0u && vv < FIRST_TAG_BITS) {
                            uint32_t dl;
                            memcpy(&dl, cage + st + 8, 4);
                            if (idx < dl) {
                                double dv = u64_to_f64(vv);
                                memcpy(cage + st + 16 + (size_t)idx * 8u, &dv, 8);
                                return 1;
                            }
                        } else if (ek == 1u || ek == 2u) {
                            if (inline_arr_sv_put_fast(vm, cage, o, ek, st, idx, vv)) return 1;
                        }
                    }
                }
            }
        }
    } else if (((ov & PTAG_MASK) == PTAG_OBJECT) & ((kv & ETAG_MASK) == ETAG_SYMBOL)) {
        uint32_t sym_id = (uint32_t)kv;
        if (sym_id < 0x7fffffffu) {
            uint32_t off = (uint32_t)ov;
            uint8_t *o = cage + off;
            uint64_t hdr;
            memcpy(&hdr, o, 8);
            uint32_t m = (uint32_t)hdr;
            if ((m & 0xffu) == CELL_OBJECT
                && inline_mega_put_key(vm, cage, off, o, m, (uint32_t)(hdr >> 32), sym_id | 0x80000000u, vv)) {
                return 1;
            }
        }
    }
    return 0;
}

extern int32_t ibex_dispatch_enter(
    VmState *vm,
    const uint8_t *ip,
    uint64_t *regs,
    uint8_t *cage,
    Pic4 *ics,
    uint32_t budget
);

/* @ref LLP 0004#super-constructor-calls — this frame already paid its entry charge. */
int32_t ibex_aot_finish_interpreted(VmState *vm, uint64_t *out_ret) {
    CallFrame *fp = vm->fp;
    CallFrame *previous_entry = vm->entry_fp;
    vm->entry_fp = fp;
    int32_t status = ibex_dispatch_enter(vm, vm->cur_ip, fp->regs, vm->cage_base,
                                         vm->funcs[fp->fn_id].ics, vm->fuel_budget_left);
    vm->entry_fp = previous_entry;
    if (status == DISPATCH_OK) *out_ret = vm->return_val;
    return status;
}

#if defined(IBEX_JIT) && defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
#include "ibex_isa_gen.h"

#if defined(__linux__) && (defined(__clang__) || defined(__GNUC__))
#include <immintrin.h>

/* @ref LLP 0032.002#2.1 — expand a prepared closure without entering dispatch.
 * VPERMD uses just the three tag bits. The high word of a pointer has its
 * sign bit set. Zero selects signed conversion, one requests scalar decoding. */
__attribute__((target("avx2")))
static unsigned expand_capture_groups(const uint8_t *src, uint64_t *dst, unsigned count) {
    _Static_assert(STAG_MASK == 7 && STAG_OBJECT == 0 && STAG_STRING == 1 &&
                   STAG_BIGINT == 2 && STAG_SMI == 4 && STAG_CELL == 5,
                   "compact capture tag order");
    const __m256i table = _mm256_setr_epi32((int)(PTAG_OBJECT >> 32), (int)(PTAG_STRING >> 32),
                                            (int)(PTAG_BIGINT >> 32), 1, 0,
                                            (int)(PTAG_CELL >> 32), 1, 1);
    const unsigned last_start = count - 8;
    unsigned i = 0;
    for (;;) {
        __m256i raw;
        memcpy(&raw, src + i * 4, sizeof(raw));
        /* [0 1 4 5 | 2 3 6 7] makes the two lane-local unpacks yield
         * slots 0..3 and 4..7. Convert integers in the original order. */
        __m256i ordered = _mm256_permute4x64_epi64(raw, _MM_SHUFFLE(3, 1, 2, 0));
        __m256i high = _mm256_permutevar8x32_epi32(table, ordered);
        if (!_mm256_testz_si256(high, _mm256_set1_epi32(1))) return i;
        __m256i low = _mm256_and_si256(ordered, _mm256_set1_epi32(-8));
        __m256d first = _mm256_castsi256_pd(_mm256_unpacklo_epi32(low, high));
        __m256d last = _mm256_castsi256_pd(_mm256_unpackhi_epi32(low, high));
        __m256i ints = _mm256_srai_epi32(raw, 3);
        __m256d x = _mm256_cvtepi32_pd(_mm256_castsi256_si128(ints));
        __m256d y = _mm256_cvtepi32_pd(_mm256_extracti128_si256(ints, 1));
        x = _mm256_blendv_pd(x, first, first);
        y = _mm256_blendv_pd(y, last, last);
        memcpy(dst + i, &x, sizeof(x));
        memcpy(dst + i + 4, &y, sizeof(y));
        if (i >= last_start) return count;
        /* The immutable input and register file are disjoint. Overlap
         * the last group to stay inside the closure on a short tail. */
        i = i + 8 < last_start ? i + 8 : last_start;
    }
}
#endif

/* @ref LLP 0032.002#2.1 — the prepared frame owns the return boundary.
 * Finish the bulk read, then follow published children in this same loop. */
static int32_t capture_chain(VmState *vm, CallFrame *fp, const uint8_t *ip) {
    const uint8_t *src = vm->cage_base + (uint32_t)fp->closure + OFF_CL_UPVALS;
    uint64_t *dst = fp->regs + ip[1];
    static const uint64_t tags[STAG_MASK + 1] = {
        [STAG_OBJECT] = PTAG_OBJECT, [STAG_CELL] = PTAG_CELL,
        [STAG_STRING] = PTAG_STRING, [STAG_BIGINT] = PTAG_BIGINT,
    };
    unsigned count = ip[3], i = 0;
#if defined(__linux__) && (defined(__clang__) || defined(__GNUC__))
    if (count >= 8 && vm->wide_captures && __builtin_cpu_supports("avx2")) {
        i = expand_capture_groups(src, dst, count);
    }
#endif
    for (; i < count; ++i) {
        uint32_t v;
        memcpy(&v, src + i * 4, 4);
        uint64_t tag = tags[v & STAG_MASK];
        if (tag) dst[i] = tag | (v & ~STAG_MASK);
        else if ((v & STAG_MASK) == STAG_SMI) dst[i] = f64_to_u64((double)((int32_t)v >> 3));
        else dst[i] = unpack_sv(vm->cage_base, v);
    }
    // @ref LLP 0032.003#2.3 — the region owns each child debit. Follow
    // a transfer from its published frame. On continue, slot already
    // names the child entry just checked against its resume PC.
    struct JitLoop *slot = &vm->jit_loops[fp->fn_id];
    // A transfer reuses this native activation. Only bookkeeping separates
    // entries, so restore the depth when the chain exits.
    ++vm->jit_depth;
    for (;;) {
        uint64_t result;
        int32_t status = slot->entry(vm, fp, &result);
        if (status != DISPATCH_OK) {
            --vm->jit_depth;
            return status;
        }
        uint32_t pc = (uint32_t)result;
        // A completed call can move the cage and replace the entire table.
        // On throw route the saved call PC through the dispatch unwinder.
        if (result >> 33) {
            if (vm->jit_loops) vm->jit_loops[fp->fn_id].misses = 0;
            ip = vm->funcs[fp->fn_id].code + pc;
            if (result & (UINT64_C(1) << 32)) {
                vm->cur_ip = ip;
                ip = NULL;
            }
            break;
        }
        if (result == slot->header) {
            if (++slot->misses >= 8) slot->entry = NULL;
        } else slot->misses = 0;
        if (result >> 32) {
            fp = vm->fp;
            slot = &vm->jit_loops[fp->fn_id];
            if (slot->entry && slot->header == pc) continue;
        }
        ip = vm->funcs[fp->fn_id].code + pc;
        break;
    }
    --vm->jit_depth;
    // Return only through ordinary frames. Install each result before
    // reading the next return operand, which can select a different value.
    while (ip && *ip == OP_RET && fp->mod_id == vm->cur_module_id) {
        uint64_t value = fp->regs[ip[1]];
        if (fp == vm->entry_fp) {
            vm->fp = fp;
            vm->cur_ip = ip;
            vm->return_val = value;
            return DISPATCH_OK;
        }
        fp->saved_regs[fp->dst_reg] = value;
        ip = fp->saved_ip;
        --fp;
    }
    vm->fp = fp;
    return ibex_dispatch_enter(vm, ip, fp->regs, vm->cage_base, vm->funcs[fp->fn_id].ics,
                               vm->fuel_budget_left);
}
#endif

/* Direct prepared-frame C JIT/AOT -> INT entry (`LLP 0032.002` §2.1):
 * bypasses Rust `ibex_aot_dispatch_interpreted` (`SlowEntryGuard` + redundant `ensure_verified`)
 * once `cfm->code != NULL` is proven, bounding mutual `JIT <-> INT` recursion via `jit_depth`! */
static int32_t enter_interpreted(
    VmState *vm,
    CallFrame *nxt,
    FuncExecMeta *cfm,
    uint64_t *out_ret, uint32_t *run, uint32_t seen
) {
#ifdef IBEX_JIT
    /* @ref LLP 0032.002#2.1 — the caller already paid for this frame.
     * On a miss dispatch starts at entry with both arguments intact. */
    if (cfm->init_kind == INIT_RECORD_UPDATES && (cfm->init_data & (1u << 18)) &&
        nxt->argc == 2u && nxt->mod_id == vm->cur_module_id && out_ret && !cfm->aot_fn &&
        vm->fuel_budget_left > 2u && vm->jit_fns && !vm->jit_fns[nxt->fn_id] &&
        vm->jit_hotness && vm->jit_hotness[nxt->fn_id] == 0xffffu &&
        ibex_init_factory(vm, vm->cage_base, cfm, nxt, nxt->regs, out_ret)) {
        vm->fuel_budget_left -= 2u;
        vm->return_val = *out_ret;
        vm->status = DISPATCH_OK;
        return DISPATCH_OK;
    }
#endif
    CallFrame *prev_entry = vm->entry_fp;
    vm->entry_fp = nxt;
    vm->fp = nxt;
    vm->status = DISPATCH_OK;
    const uint8_t *ip = cfm->code;
    int32_t cst;
#ifdef IBEX_JIT
    vm->jit_depth++;
#ifdef __x86_64__
#if defined(__unix__) || defined(__APPLE__)
    if (vm->capture_chains && vm->jit_loops && ip && *ip == OP_GET_UPVALS &&
        nxt->mod_id == vm->cur_module_id && vm->jit_depth < IBEX_AOT_MAX_DEPTH &&
        nxt->fn_id < vm->num_funcs && vm->jit_loops[nxt->fn_id].entry &&
        vm->jit_loops[nxt->fn_id].header == OP_LEN_GET_UPVALS &&
        !cfm->flags && !cfm->aot_fn && vm->jit_fns && !vm->jit_fns[nxt->fn_id] &&
        vm->jit_hotness && vm->jit_hotness[nxt->fn_id] == 0xffffu &&
        ip[2] == 0 && ip[3] == cfm->num_upvalues && ip[3] <= 24 &&
        (unsigned)ip[1] + ip[3] <= nxt->num_regs) {
        cst = capture_chain(vm, nxt, ip);
        goto complete;
    }
#endif
    // @ref LLP 0032.002#2.1 — keep the outer constructor as the return boundary.
    if (cfm->init_kind == INIT_PARENT_CALL && (int32_t)nxt->mod_id < 0) {
        int prepared = 0;
        const uint8_t *resume = ibex_prepare_parent(vm, nxt, cfm, &prepared, seen);
        // Only a paid visit returns without entering a guest or safepoint.
        if (run && prepared == 2) *run = seen | (1u << ((nxt->fn_id * 0x9e3779b1u) >> 28));
        if (resume) {
            ip = resume;
            nxt = vm->fp;
            cfm = vm->funcs + nxt->fn_id;
#if defined(__unix__) || defined(__APPLE__)
            if (ibex_parent_terminal(vm, nxt, ip, &cst, prepared)) {
                if (cst != DISPATCH_THROW) goto complete;
                // Rejoin ordinary exception handling at the saved CallThis1.
                cfm = vm->funcs + nxt->fn_id;
                ip = NULL;
            }
#endif
        }
    }
#endif
#endif
    cst = ibex_dispatch_enter(
        vm, ip, nxt->regs, vm->cage_base, cfm->ics, vm->fuel_budget_left
    );
#ifdef IBEX_JIT
#if defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
complete:
#endif
    vm->jit_depth--;
#endif
    vm->entry_fp = prev_entry;
    if (__builtin_expect(cst == DISPATCH_OK && out_ret != NULL, 1)) {
        *out_ret = vm->return_val;
    }
    return cst;
}

int32_t ibex_aot_enter_interp_prepared(VmState *vm, CallFrame *nxt, FuncExecMeta *cfm,
                                       uint64_t *out_ret) {
    return enter_interpreted(vm, nxt, cfm, out_ret, NULL, 0);
}

extern int ibex_begin_proxy_call(VmState *vm, CallFrame *fp, uint64_t *regs, Pic4 *ics, const uint8_t *ret_ip, uint8_t dst, uint64_t proxy_v, uint64_t this_v, const uint64_t *call_args, uint32_t call_argc, CallFrame **out_nxt, const uint8_t **out_code, uint64_t *out_res);
extern int ibex_try_fn_call_fast(
    VmState *vm, uint8_t *cage, CallFrame *fp, uint64_t *regs, Pic4 *ics,
    const uint8_t *ret_ip, uint8_t dst, uint64_t target,
    const uint64_t *call_args, uint32_t call_argc, int is_apply,
    CallFrame **out_nxt, const uint8_t **out_code, uint64_t *out_native_res
);
extern int ibex_try_bound_fn_fast(
    VmState *vm, uint8_t *cage, CallFrame *fp, uint64_t *regs, Pic4 *ics,
    const uint8_t *ret_ip, uint8_t dst, const uint8_t *nf,
    const uint64_t *call_args, uint32_t call_argc,
    CallFrame **out_nxt, const uint8_t **out_code, uint64_t *out_native_res
);

IBEX_ALWAYS_INLINE int32_t aot_enter_compact_frame(
    VmState *vm, CallFrame *fp, FuncExecMeta *fm, uint32_t pc,
    CallFrame *nxt, FuncExecMeta *cfm, uint64_t *out_ret
) {
#ifdef IBEX_JIT
    uint32_t cfid = nxt->fn_id;
#else
    (void)fm;
    (void)pc;
#endif
    uint32_t budget = vm->fuel_budget_left;
    if (__builtin_expect(--budget == 0u, 0)) {
        vm->fp = nxt;
        vm->cur_ip = cfm->code;
        budget = ibex_slow_budget(vm);
        if (__builtin_expect(budget == 0u, 0)) {
            vm->paused_regs = nxt->regs;
            vm->paused_ics = cfm->ics;
            vm->fuel_budget_left = 0u;
            return DISPATCH_BUDGET;
        }
    }
    vm->fp = nxt;
    vm->fuel_budget_left = budget;
    int32_t cst;
    if (__builtin_expect(cfm->aot_fn != NULL, 1)) {
        vm->aot_depth++;
        cst = cfm->aot_fn(vm, nxt, out_ret);
        vm->aot_depth--;
#ifdef IBEX_JIT
    } else if (vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
        IbexAotFn jf = vm->jit_fns[cfid];
        if (jf == NULL && vm->jit_hotness != NULL) {
            uint16_t hc = vm->jit_hotness[cfid];
            if (hc != 0xffffu && --vm->jit_hotness[cfid] == 0u) {
                vm->fp = fp;
                vm->cur_ip = fm->code + pc;
                jf = ibex_slow_jit_compile(vm, cfid);
                vm->fp = nxt;
            }
        }
        if (jf != NULL) {
            vm->jit_depth++;
            cst = jf(vm, nxt, out_ret);
            vm->jit_depth--;
        } else {
            cst = ibex_aot_enter_interp_prepared(vm, nxt, cfm, out_ret);
        }
#endif
    } else {
        cst = ibex_aot_enter_interp_prepared(vm, nxt, cfm, out_ret);
    }
    if (__builtin_expect(cst != DISPATCH_BUDGET, 1)) vm->fp = fp;
    return cst;
}

#include "dispatch_compact.inc.c"

/*
 * Fast-path + slow-path wrappers for `OP_ITER_OPEN` / `OP_ITER_NEXT` / `OP_ITER_CLOSE`
 * called from `crates/ibex-ssa` JIT code (`for..of` loops).
 */
int32_t ibex_jit_iter_open(VmState *vm, uint64_t src, uint64_t *out_iter) {
    uint8_t *cage = vm->cage_base;
    if (__builtin_expect(ibex_try_iter_open_fast(vm, cage, src, out_iter), 1)) {
        return DISPATCH_OK;
    }
    *out_iter = ibex_slow_iter_open(vm, src);
    return vm->status;
}

extern int ibex_try_iter_next_closure_fast(VmState *vm, uint8_t *cage, CallFrame *fp, const uint8_t *ret_ip, uint64_t iter_v, uint64_t next_v, uint32_t *io_budget, uint64_t *out_val);

/* Returns: 0 = stepped (*out_val written), 1 = exhausted, <0 = error (status in vm->status). */
int32_t ibex_jit_iter_next(VmState *vm, uint64_t iter_v, uint64_t next_v, uint64_t *out_val) {
    uint8_t *cage = vm->cage_base;
    int fk = ibex_try_iter_next_raw(vm, cage, iter_v, next_v, out_val);
    if (__builtin_expect(fk == 1, 1)) return 0;
    if (fk == 2) return 1;
    if (vm->fp != NULL) {
        uint32_t budget = vm->fuel_budget_left;
        int ck = ibex_try_iter_next_closure_fast(vm, cage, vm->fp, vm->cur_ip, iter_v, next_v, &budget, out_val);
        vm->fuel_budget_left = budget;
        if (ck == 1) return 0;
        if (ck == 2) return 1;
        if (ck == 3) return -1;
    }
    uint32_t done = ibex_slow_iter_next(vm, iter_v, next_v, out_val);
    if (__builtin_expect(vm->status != DISPATCH_OK, 0)) return -1;
    return done ? 1 : 0;
}

int32_t ibex_jit_iter_close(VmState *vm, uint64_t iter_v, uint32_t flags) {
    uint8_t *cage = vm->cage_base;
    if (__builtin_expect(ibex_try_iter_close_fast(vm, cage, iter_v), 1)) {
        return DISPATCH_OK;
    }
    if (vm->fp != NULL) {
        uint32_t budget = vm->fuel_budget_left;
        int ck = ibex_try_iter_close_closure_fast(vm, cage, vm->fp, vm->cur_ip, iter_v, flags, &budget);
        vm->fuel_budget_left = budget;
        if (ck == 1) return DISPATCH_OK;
        if (ck == 2) return vm->status;
    }
    ibex_slow_iter_close(vm, iter_v, flags);
    return vm->status;
}

#if defined(IBEX_JIT) && defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
#include "dispatch_parent_entry.h"
#endif

uint32_t ibex_vm_laser_arith_dispatch_active(void) {
#ifdef IBEX_LASER_ARITH_DISPATCH
    return 1u;
#else
    return 0u;
#endif
}
