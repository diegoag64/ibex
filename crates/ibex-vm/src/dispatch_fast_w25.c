/*
 * Wave 25 C fast-path helpers (`dispatch_fast_w25.c`):
 *   1. `ibex_try_array_sort_specialized_fast` — zero-bytecode-dispatch stable C sort for:
 *      - `PackedDouble` arrays with `(a, b) => a - b` or `(a, b) => b - a` (GraphQL `_key`, Hono)
 *      - `PackedValues` homogeneous-shape `CELL_OBJECT` arrays with `(a, b) => a.p - b.p`,
 *        `(a, b) => b.p - a.p`, or `({p: a}, {p: b}) => b - a` (MiniSearch `byScore`, RBush `compareMinX/Y`)
 *   2. `ibex_try_array_from_fast` — pure-C 1-arg `Array.from(src)` (`BID_ARRAY_FROM = 32`)
 *      for clean built-in Map/Set iterators, `CELL_SET`, `CELL_MAP`, and dense `CELL_ARRAY`.
 *   3. `ibex_try_array_flat_map_fast` — pure-C `Array.prototype.flatMap` (`BID_ARRAY_FLAT_MAP = 275`)
 *      trampoline on clean dense `ArrayCell` with same-module `CELL_CLOSURE` mapper.
 *   4. `ibex_try_put_arr_len` — out-of-line `CELL_ARRAY` `OP_PUT_BY_ID` fast path supporting
 *      both `.length` shrink (`PIC_ARRAY_LEN_PUT`) and first aux-prop attach (`PIC_ARRAY_ADD_PROP`).
 */
#include "ibex_isa_gen.h"
#include "dispatch_abi.h"
#include "dispatch_fast_inline.h"
#include <math.h>
#include <string.h>

extern int32_t ibex_dispatch_enter(
    VmState *vm,
    const uint8_t *ip,
    uint64_t *regs,
    uint8_t *cage,
    Pic4 *ics,
    uint32_t budget
);
extern int32_t ibex_slow_flat_map_push_proxy(VmState *vm, uint64_t out_arr, uint64_t proxy_val) IBEX_COLD;

/* ============================================================================
 * 1. Zero-bytecode-dispatch specialized numeric & numeric-prop Array.sort
 * ============================================================================ */

static void w25_sort_f64_stable(double *a, double *tmp, uint32_t n, int desc) {
    const uint32_t RUN = 16u;
    for (uint32_t start = 0u; start < n; start += RUN) {
        uint32_t end = start + RUN;
        if (end > n) end = n;
        for (uint32_t i = start + 1u; i < end; i++) {
            double key = a[i];
            uint32_t j = i;
            if (!desc) {
                while (j > start && a[j - 1u] > key) { a[j] = a[j - 1u]; j--; }
            } else {
                while (j > start && a[j - 1u] < key) { a[j] = a[j - 1u]; j--; }
            }
            a[j] = key;
        }
    }
    double *src = a, *dst = tmp;
    for (uint32_t width = RUN; width < n; width <<= 1) {
        for (uint32_t left = 0u; left < n; left += (width << 1)) {
            uint32_t mid = left + width; if (mid > n) mid = n;
            uint32_t right = left + (width << 1); if (right > n) right = n;
            uint32_t i = left, j = mid, k = left;
            if (!desc) {
                while (i < mid && j < right) dst[k++] = (src[i] > src[j]) ? src[j++] : src[i++];
            } else {
                while (i < mid && j < right) dst[k++] = (src[i] < src[j]) ? src[j++] : src[i++];
            }
            while (i < mid) dst[k++] = src[i++];
            while (j < right) dst[k++] = src[j++];
        }
        double *t = src; src = dst; dst = t;
    }
    if (src != a) memcpy(a, src, (size_t)n * sizeof(double));
}

typedef struct { double key; uint32_t sv; } SortKeySv;

static void w25_sort_kv_stable(SortKeySv *a, SortKeySv *tmp, uint32_t n, int desc) {
    const uint32_t RUN = 16u;
    for (uint32_t start = 0u; start < n; start += RUN) {
        uint32_t end = start + RUN;
        if (end > n) end = n;
        for (uint32_t i = start + 1u; i < end; i++) {
            SortKeySv key = a[i];
            uint32_t j = i;
            if (!desc) {
                while (j > start && a[j - 1u].key > key.key) { a[j] = a[j - 1u]; j--; }
            } else {
                while (j > start && a[j - 1u].key < key.key) { a[j] = a[j - 1u]; j--; }
            }
            a[j] = key;
        }
    }
    SortKeySv *src = a, *dst = tmp;
    for (uint32_t width = RUN; width < n; width <<= 1) {
        for (uint32_t left = 0u; left < n; left += (width << 1)) {
            uint32_t mid = left + width; if (mid > n) mid = n;
            uint32_t right = left + (width << 1); if (right > n) right = n;
            uint32_t i = left, j = mid, k = left;
            if (!desc) {
                while (i < mid && j < right) dst[k++] = (src[i].key > src[j].key) ? src[j++] : src[i++];
            } else {
                while (i < mid && j < right) dst[k++] = (src[i].key < src[j].key) ? src[j++] : src[i++];
            }
            while (i < mid) dst[k++] = src[i++];
            while (j < right) dst[k++] = src[j++];
        }
        SortKeySv *t = src; src = dst; dst = t;
    }
    if (src != a) memcpy(a, src, (size_t)n * sizeof(SortKeySv));
}

/*
 * Check whether comparator bytecode `bc` is one of the verified zero-side-effect numeric
 * comparators (`a - b`, `b - a`, `a.p - b.p`, `b.p - a.p`, or `({p:a}, {p:b}) => b - a`).
 * Returns 1 if array was sorted in-place in pure C, 0 to fall through to general C trampoline.
 */
int ibex_try_array_sort_specialized_fast(
    const VmState *vm,
    uint8_t *cage,
    const FuncExecMeta *cfm,
    uint32_t ek,
    uint32_t alen,
    uint32_t st_off,
    uint64_t arr_v,
    uint64_t *out_res
) {
    if (__builtin_expect(alen > 4096u || cfm->code == NULL, 0)) return 0;
    const uint8_t *bc = cfm->code;

    /* Pattern 1: `(a, b) => a - b` or `(a, b) => b - a` on `PackedDouble` (`ek == 0u`).
     * Bytecode (6 bytes): `OP_SUB rd, ra, rb; OP_RET rd` where `{ra, rb} == {0, 1}`. */
    if (ek == 0u && bc[0] == OP_SUB && bc[4] == OP_RET && bc[1] == bc[5]) {
        uint8_t ra = bc[2], rb = bc[3];
        if ((ra == 0u && rb == 1u) || (ra == 1u && rb == 0u)) {
            int desc = (ra == 1u);
            double stack_a[1024], stack_b[1024];
            if (alen > 1024u) return 0;
            const double *dp = (const double *)(cage + st_off + 16);
            for (uint32_t i = 0u; i < alen; i++) {
                double d = dp[i];
                if (__builtin_expect(!isfinite(d), 0)) return 0;
                stack_a[i] = d;
            }
            w25_sort_f64_stable(stack_a, stack_b, alen, desc);
            memcpy(cage + st_off + 16, stack_a, (size_t)alen * sizeof(double));
            *out_res = arr_v;
            return 1;
        }
    }

    /* Pattern 2: `(a, b) => a.p - b.p`, `(a, b) => b.p - a.p`, or `({p: a}, {p: b}) => b - a`
     * on homogeneous-shape `PackedValues` (`ek == 1u`) using already-warmed `PIC_OWN_INLINE` IC! */
    if (ek == 1u && alen <= 1024u && cfm->ics != NULL) {
        uint32_t p = 0u;
        if (bc[p] == OP_REQUIRE_OBJECT && bc[p + 1u] == 0u) p += OP_LEN_REQUIRE_OBJECT;
        uint8_t r_a = 0xffu, ic_a = 0xffu;
        uint16_t atom_a = 0u;
        if (bc[p] == OP_GET_BY_ID8 && bc[p + 2u] == 0u) {
            r_a = bc[p + 1u]; atom_a = bc[p + 3u]; ic_a = bc[p + 4u]; p += OP_LEN_GET_BY_ID8;
        } else if (bc[p] == OP_GET_BY_ID && bc[p + 2u] == 0u) {
            r_a = bc[p + 1u]; atom_a = rd_u16(bc + p + 3u); ic_a = bc[p + 5u]; p += OP_LEN_GET_BY_ID;
        } else {
            return 0;
        }
        if (bc[p] == OP_REQUIRE_OBJECT && bc[p + 1u] == 1u) p += OP_LEN_REQUIRE_OBJECT;
        uint8_t r_b = 0xffu, ic_b = 0xffu;
        uint16_t atom_b = 0u;
        if (bc[p] == OP_GET_BY_ID8 && bc[p + 2u] == 1u) {
            r_b = bc[p + 1u]; atom_b = bc[p + 3u]; ic_b = bc[p + 4u]; p += OP_LEN_GET_BY_ID8;
        } else if (bc[p] == OP_GET_BY_ID && bc[p + 2u] == 1u) {
            r_b = bc[p + 1u]; atom_b = rd_u16(bc + p + 3u); ic_b = bc[p + 5u]; p += OP_LEN_GET_BY_ID;
        } else {
            return 0;
        }
        if (atom_a != atom_b || r_a == r_b || ic_a >= cfm->num_ics || ic_b >= cfm->num_ics) return 0;
        if (bc[p] != OP_SUB || bc[p + 4u] != OP_RET || bc[p + 1u] != bc[p + 5u]) return 0;
        uint8_t lhs = bc[p + 2u], rhs = bc[p + 3u];
        int desc = -1;
        if (lhs == r_a && rhs == r_b) desc = 0;
        else if (lhs == r_b && rhs == r_a) desc = 1;
        else return 0;

        /* Verify `ic_a` has a warmed `PIC_OWN_INLINE` entry for the shape of element 0. */
        const uint32_t *sp = (const uint32_t *)(cage + st_off + 16);
        uint32_t sv0 = sp[0];
        if (__builtin_expect((sv0 & STAG_MASK) != STAG_OBJECT, 0)) return 0;
        uint64_t h0; memcpy(&h0, cage + (sv0 & ~7u), 8);
        if (__builtin_expect(((uint32_t)h0 & 0xffu) != CELL_OBJECT, 0)) return 0;
        uint32_t sh = (uint32_t)(h0 >> 32);
        const PicEntry *pe = cfm->ics[ic_a].entries;
        const PicEntry *hit = NULL;
        for (int k = 0; k < 4; k++) {
            if (pe[k].shape_id == sh && (pe[k].kind_epoch & 0xffu) == PIC_OWN_INLINE) {
                hit = &pe[k];
                break;
            }
        }
        if (hit == NULL) return 0;
        uint32_t slot = hit->slot;

        SortKeySv buf_a[1024], buf_b[1024];
        for (uint32_t i = 0u; i < alen; i++) {
            uint32_t sv = sp[i];
            if (__builtin_expect((sv & STAG_MASK) != STAG_OBJECT, 0)) return 0;
            const uint8_t *o = cage + (sv & ~7u);
            uint64_t ohdr; memcpy(&ohdr, o, 8);
            uint32_t om = (uint32_t)ohdr;
            if (__builtin_expect((om & 0xffu) != CELL_OBJECT
                || (uint32_t)(ohdr >> 32) != sh
                || slot >= (om >> 16), 0)) return 0;
            uint32_t fsv; memcpy(&fsv, o + 16 + (size_t)slot * 4u, 4);
            double kd;
            if ((fsv & STAG_MASK) == STAG_SMI) {
                kd = (double)((int32_t)fsv >> 3);
            } else if ((fsv & STAG_MASK) == STAG_BOXED_DOUBLE) {
                memcpy(&kd, cage + (fsv & ~7u) + 8, 8);
                if (__builtin_expect(!isfinite(kd), 0)) return 0;
            } else {
                return 0;
            }
            buf_a[i].key = kd;
            buf_a[i].sv = sv;
        }
        w25_sort_kv_stable(buf_a, buf_b, alen, desc);
        uint32_t *dst_sp = (uint32_t *)(cage + st_off + 16);
        for (uint32_t i = 0u; i < alen; i++) dst_sp[i] = buf_a[i].sv;
        *out_res = arr_v;
        return 1;
    }

    return 0;
}

/* ============================================================================
 * 2. Pure-C `Array.from(src)` (BID_ARRAY_FROM = 32)
 * ============================================================================ */

static inline int w25_alloc_empty_array(VmState *vm, uint8_t *cage, uint64_t *out_res) {
    if (__builtin_expect(vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < 56u, 0)) return 0;
    uint32_t sva_off = vm->nursery_ptr, arr_off = sva_off + 32u;
    vm->nursery_ptr = arr_off + 24u;
    uint8_t *sva = cage + sva_off, *ar = cage + arr_off;
    uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | (4ull << 32), sw1 = 0ull;
    uint64_t se = (uint64_t)SV_EMPTY | ((uint64_t)SV_EMPTY << 32);
    memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8); memcpy(sva + 16, &se, 8); memcpy(sva + 24, &se, 8);
    uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16));
    uint64_t aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32);
    uint64_t aw2 = ((uint64_t)vm->empty_shape_id) << 32;
    memcpy(ar, &aw0, 8); memcpy(ar + 8, &aw1, 8); memcpy(ar + 16, &aw2, 8);
    *out_res = PTAG_OBJECT | (uint64_t)arr_off;
    return 1;
}

static inline int w25_alloc_sv_array_from_buf(
    VmState *vm,
    uint8_t *cage,
    const uint32_t *svs,
    uint32_t count,
    uint64_t *out_res
) {
    if (count == 0u) return w25_alloc_empty_array(vm, cage, out_res);
    uint32_t cap = (count < 4u) ? 4u : count;
    uint32_t sva_sz = (16u + cap * 4u + 7u) & ~7u;
    if (__builtin_expect(vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sva_sz + 24u, 0)) return 0;
    uint32_t sva_off = vm->nursery_ptr, arr_off = sva_off + sva_sz;
    vm->nursery_ptr = arr_off + 24u;
    uint8_t *sva = cage + sva_off, *ar = cage + arr_off;
    uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)cap << 32), sw1 = (uint64_t)count;
    memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8);
    memcpy(sva + 16, svs, (size_t)count * 4u);
    uint32_t emp = SV_EMPTY;
    for (uint32_t i = count; i < cap; i++) memcpy(sva + 16 + (size_t)i * 4u, &emp, 4);
    uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16)) | ((uint64_t)count << 32);
    uint64_t aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32);
    uint64_t aw2 = ((uint64_t)vm->empty_shape_id) << 32;
    memcpy(ar, &aw0, 8); memcpy(ar + 8, &aw1, 8); memcpy(ar + 16, &aw2, 8);
    *out_res = PTAG_OBJECT | (uint64_t)arr_off;
    return 1;
}

static int w25_collect_coll_svs(
    uint8_t *cage,
    const uint8_t *col,
    uint32_t stride,
    uint32_t pick_off,
    uint32_t start_idx,
    uint32_t *out_svs,
    uint32_t *out_cnt
) {
    uint32_t clive; memcpy(&clive, col + 4, 4);
    uint32_t ent_off; memcpy(&ent_off, col + 12, 4);
    if (clive > 256u) return 0;
    uint32_t cnt = 0u;
    if (clive > 0u && ent_off != 0u) {
        const uint8_t *ent = cage + ent_off;
        uint32_t ecap, elen; memcpy(&ecap, ent + 4, 4); memcpy(&elen, ent + 8, 4);
        if (elen > ecap) return 0;
        const uint32_t *esl = (const uint32_t *)(ent + 16);
        uint32_t i = start_idx * stride;
        while (i + stride <= elen) {
            if (esl[i] != SV_EMPTY) {
                if (cnt >= 256u) return 0;
                out_svs[cnt++] = esl[i + pick_off];
            }
            i += stride;
        }
    }
    *out_cnt = cnt;
    return 1;
}

int ibex_try_array_from_fast(
    VmState *vm,
    uint8_t *cage,
    uint64_t slow_this,
    const uint64_t *slow_args,
    uint32_t slow_argc,
    uint64_t *out_res
) {
    if (__builtin_expect(vm->gc_stress != 0u
        || slow_argc != 1u
        || vm->array_ctor == 0u
        || slow_this != (PTAG_OBJECT | (uint64_t)vm->array_ctor)
        || (slow_args[0] & PTAG_MASK) != PTAG_OBJECT
        || vm->iter_proto_clean_epoch != vm->proto_epoch
        || vm->proto_epoch == 0u, 0)) return 0;

    uint8_t *src = cage + (uint32_t)slow_args[0];
    uint64_t shdr; memcpy(&shdr, src, 8);
    uint32_t smeta = (uint32_t)shdr, skind = smeta & 0xffu;

    if (skind == CELL_SET) {
        uint32_t sproto, sprops;
        memcpy(&sproto, src + 8, 4); memcpy(&sprops, src + 16, 4);
        if (sprops != 0u || sproto != vm->set_proto) return 0;
        uint32_t svs[256], cnt = 0u;
        if (!w25_collect_coll_svs(cage, src, 1u, 0u, 0u, svs, &cnt)) return 0;
        return w25_alloc_sv_array_from_buf(vm, cage, svs, cnt, out_res);
    }

    if (skind == CELL_OBJECT && vm->iter_obj_shape != 0u && (uint32_t)(shdr >> 32) == vm->iter_obj_shape) {
        uint32_t iproto; memcpy(&iproto, src + 12, 4);
        if (iproto == 0u || (iproto != vm->iter_protos[0] && iproto != vm->iter_protos[1] && iproto != vm->iter_protos[2])) {
            return 0;
        }
        uint32_t *isl = (uint32_t *)(src + 16);
        if ((isl[2] & 7u) != STAG_SMI) return 0;
        int32_t kind_raw = (int32_t)isl[2] >> 3;
        if ((kind_raw & 256) != 0) return w25_alloc_empty_array(vm, cage, out_res);
        if (kind_raw != 4 && kind_raw != 5 && kind_raw != 7) return 0;
        uint32_t tgt_sv = isl[0];
        if ((tgt_sv & 7u) != STAG_OBJECT) return 0;
        const uint8_t *col = cage + (tgt_sv & ~7u);
        uint32_t cmeta; memcpy(&cmeta, col, 4);
        if ((cmeta & 0xffu) != ((kind_raw == 7) ? CELL_SET : CELL_MAP)) return 0;
        /* @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — a replaced or cleared entries cell is resolved in Rust */
        uint32_t cur_ent; memcpy(&cur_ent, col + OFF_COLL_ENTRIES, 4);
        if (cur_ent == 0u || isl[3] != (cur_ent | STAG_CELL)) return 0;
        uint32_t idx = ((isl[1] & 7u) == STAG_SMI) ? (uint32_t)((int32_t)isl[1] >> 3) : 0u;
        uint32_t svs[256], cnt = 0u;
        uint32_t stride = (kind_raw == 7) ? 1u : 2u;
        uint32_t pick = (kind_raw == 5) ? 1u : 0u;
        if (!w25_collect_coll_svs(cage, col, stride, pick, idx, svs, &cnt)) return 0;
        if (!w25_alloc_sv_array_from_buf(vm, cage, svs, cnt, out_res)) return 0;
        isl[0] = SV_UNDEFINED;
        isl[2] = ((uint32_t)(kind_raw | 256) << 3) | STAG_SMI;
        isl[3] = SV_UNDEFINED;
        return 1;
    }

    if (skind == CELL_MAP) {
        uint32_t mproto, mprops;
        memcpy(&mproto, src + 8, 4); memcpy(&mprops, src + 16, 4);
        if (mprops != 0u || mproto != vm->map_proto) return 0;
        uint32_t mlive = (uint32_t)(shdr >> 32);
        if (mlive == 0u) return w25_alloc_empty_array(vm, cage, out_res);
        if (mlive > 128u) return 0;
        uint32_t ent_off; memcpy(&ent_off, src + 12, 4);
        if (ent_off == 0u) return w25_alloc_empty_array(vm, cage, out_res);
        const uint8_t *ent = cage + ent_off;
        uint32_t ecap, elen; memcpy(&ecap, ent + 4, 4); memcpy(&elen, ent + 8, 4);
        if (elen > ecap) return 0;
        const uint32_t *esl = (const uint32_t *)(ent + 16);
        uint32_t ks[128], vs[128], cnt = 0u;
        for (uint32_t i = 0u; i + 2u <= elen; i += 2u) {
            if (esl[i] != SV_EMPTY) {
                if (cnt >= 128u) return 0;
                ks[cnt] = esl[i]; vs[cnt] = esl[i + 1u]; cnt++;
            }
        }
        uint32_t cap = (cnt < 4u) ? 4u : cnt;
        uint32_t outer_sva_sz = (16u + cap * 4u + 7u) & ~7u;
        uint32_t total = outer_sva_sz + 24u + cnt * 48u;
        if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < total) return 0;
        uint32_t osva_off = vm->nursery_ptr, oarr_off = osva_off + outer_sva_sz, cur = oarr_off + 24u;
        vm->nursery_ptr = cur + cnt * 48u;
        uint8_t *osva = cage + osva_off;
        uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)cap << 32), sw1 = (uint64_t)cnt;
        memcpy(osva, &sw0, 8); memcpy(osva + 8, &sw1, 8);
        uint32_t *osl = (uint32_t *)(osva + 16);
        for (uint32_t k = 0u; k < cnt; k++) {
            uint32_t psv_off = cur, par_off = cur + 24u; cur += 48u;
            uint8_t *psv = cage + psv_off, *par = cage + par_off;
            uint64_t pw0 = (uint64_t)CELL_SV_ARRAY | (2ull << 32), pw1 = 2ull;
            uint64_t pw2 = (uint64_t)ks[k] | ((uint64_t)vs[k] << 32);
            memcpy(psv, &pw0, 8); memcpy(psv + 8, &pw1, 8); memcpy(psv + 16, &pw2, 8);
            uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16)) | (2ull << 32);
            uint64_t aw1 = (uint64_t)vm->array_proto | ((uint64_t)psv_off << 32);
            uint64_t aw2 = ((uint64_t)vm->empty_shape_id) << 32;
            memcpy(par, &aw0, 8); memcpy(par + 8, &aw1, 8); memcpy(par + 16, &aw2, 8);
            osl[k] = par_off | STAG_OBJECT;
        }
        for (uint32_t k = cnt; k < cap; k++) osl[k] = SV_EMPTY;
        uint8_t *oar = cage + oarr_off;
        uint64_t oaw0 = (uint64_t)(CELL_ARRAY | (1u << 16)) | ((uint64_t)cnt << 32);
        uint64_t oaw1 = (uint64_t)vm->array_proto | ((uint64_t)osva_off << 32);
        uint64_t oaw2 = ((uint64_t)vm->empty_shape_id) << 32;
        memcpy(oar, &oaw0, 8); memcpy(oar + 8, &oaw1, 8); memcpy(oar + 16, &oaw2, 8);
        *out_res = PTAG_OBJECT | (uint64_t)oarr_off;
        return 1;
    }

    if (skind == CELL_ARRAY && vm->fast_array_valid_epoch == vm->proto_epoch) {
        uint32_t alen = (uint32_t)(shdr >> 32), ek = smeta >> 16;
        uint32_t aproto, st_off, aprops;
        memcpy(&aproto, src + 8, 4); memcpy(&st_off, src + 12, 4); memcpy(&aprops, src + 16, 4);
        if ((smeta & FLAG_ARRAY_HAS_INDEX_PROPS) != 0u || aproto != vm->array_proto || aprops != 0u || ek > 1u || alen > 256u) {
            return 0;
        }
        if (alen == 0u) return w25_alloc_empty_array(vm, cage, out_res);
        if (st_off == 0u) return 0;
        const uint8_t *st = cage + st_off;
        uint32_t st_len; memcpy(&st_len, st + 8, 4);
        if (alen > st_len) return 0;
        if (ek == 0u) {
            uint32_t cap = (alen < 4u) ? 4u : alen;
            uint32_t da_sz = (16u + cap * 8u + 7u) & ~7u;
            if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < da_sz + 24u) return 0;
            uint32_t da_off = vm->nursery_ptr, out_off = da_off + da_sz;
            vm->nursery_ptr = out_off + 24u;
            uint8_t *da = cage + da_off, *oa = cage + out_off;
            uint64_t dw0 = (uint64_t)CELL_DOUBLE_ARRAY | ((uint64_t)cap << 32), dw1 = (uint64_t)alen;
            memcpy(da, &dw0, 8); memcpy(da + 8, &dw1, 8);
            memcpy(da + 16, st + 16, (size_t)alen * 8u);
            uint64_t aw0 = (uint64_t)CELL_ARRAY | ((uint64_t)alen << 32);
            uint64_t aw1 = (uint64_t)vm->array_proto | ((uint64_t)da_off << 32);
            uint64_t aw2 = ((uint64_t)vm->empty_shape_id) << 32;
            memcpy(oa, &aw0, 8); memcpy(oa + 8, &aw1, 8); memcpy(oa + 16, &aw2, 8);
            *out_res = PTAG_OBJECT | (uint64_t)out_off;
            return 1;
        }
        const uint32_t *sl = (const uint32_t *)(st + 16);
        for (uint32_t i = 0u; i < alen; i++) if (sl[i] == SV_EMPTY) return 0;
        return w25_alloc_sv_array_from_buf(vm, cage, sl, alen, out_res);
    }

    return 0;
}

/* ============================================================================
 * 3. Pure-C `Array.prototype.flatMap` (BID_ARRAY_FLAT_MAP = 275)
 * ============================================================================ */

static int w25_append_svs_to_array(
    VmState *vm,
    uint8_t *cage,
    uint32_t dst_off,
    const uint32_t *svs,
    uint32_t count
) {
    if (count == 0u) return 1;
    uint8_t *arr = cage + dst_off;
    uint64_t ahdr; memcpy(&ahdr, arr, 8);
    uint32_t ameta = (uint32_t)ahdr, alen = (uint32_t)(ahdr >> 32);
    uint32_t aproto, st_off, aprops;
    memcpy(&aproto, arr + 8, 4); memcpy(&st_off, arr + 12, 4); memcpy(&aprops, arr + 16, 4);
    uint32_t ek = ameta >> 16;
    if (__builtin_expect((ameta & (0xffu | FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY
        || aproto != vm->array_proto || aprops != 0u || ek > 2u, 0)) return 0;
    uint32_t nl = alen + count;
    if (nl < alen || nl > 512u) return 0;
    if (ek == 0u && alen > 0u) return 0;
    if (ek == 0u || st_off == 0u) {
        if (alen != 0u) return 0;
        uint32_t ncap = (nl < 4u) ? 4u : nl;
        uint32_t sz = (16u + ncap * 4u + 7u) & ~7u;
        if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sz) return 0;
        uint32_t noff = vm->nursery_ptr; vm->nursery_ptr = noff + sz;
        uint8_t *nst = cage + noff;
        uint64_t nw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)ncap << 32), nw1 = (uint64_t)nl;
        memcpy(nst, &nw0, 8); memcpy(nst + 8, &nw1, 8);
        memcpy(nst + 16, svs, (size_t)count * 4u);
        uint32_t emp = SV_EMPTY;
        for (uint32_t i = nl; i < ncap; i++) memcpy(nst + 16 + (size_t)i * 4u, &emp, 4);
        uint32_t nmeta = (ameta & 0xffffu) | ((ek == 2u ? 2u : 1u) << 16);
        memcpy(arr, &nmeta, 4); memcpy(arr + 4, &nl, 4); memcpy(arr + 12, &noff, 4);
        check_write_barrier(vm, cage, dst_off, noff);
        return 1;
    }
    uint8_t *st = cage + st_off;
    uint32_t cap, st_len;
    memcpy(&cap, st + 4, 4); memcpy(&st_len, st + 8, 4);
    if (st_len > alen || alen > cap) return 0;
    if (nl <= cap) {
        uint32_t emp = SV_EMPTY;
        for (uint32_t i = st_len; i < alen; i++) memcpy(st + 16 + (size_t)i * 4u, &emp, 4);
        for (uint32_t i = 0u; i < count; i++) {
            memcpy(st + 16 + (size_t)(alen + i) * 4u, &svs[i], 4);
            check_write_barrier(vm, cage, st_off, svs[i]);
        }
        memcpy(st + 8, &nl, 4); memcpy(arr + 4, &nl, 4);
        return 1;
    }
    uint32_t ncap = (cap < 4u) ? 4u : (cap * 2u);
    while (ncap < nl) ncap *= 2u;
    if (ncap > 512u) ncap = nl;
    uint32_t sz = (16u + ncap * 4u + 7u) & ~7u;
    if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sz) return 0;
    uint32_t noff = vm->nursery_ptr; vm->nursery_ptr = noff + sz;
    uint8_t *nst = cage + noff;
    uint64_t nw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)ncap << 32), nw1 = (uint64_t)nl;
    memcpy(nst, &nw0, 8); memcpy(nst + 8, &nw1, 8);
    if (st_len > 0u) memcpy(nst + 16, st + 16, (size_t)st_len * 4u);
    uint32_t emp = SV_EMPTY;
    for (uint32_t i = st_len; i < alen; i++) memcpy(nst + 16 + (size_t)i * 4u, &emp, 4);
    memcpy(nst + 16 + (size_t)alen * 4u, svs, (size_t)count * 4u);
    for (uint32_t i = nl; i < ncap; i++) memcpy(nst + 16 + (size_t)i * 4u, &emp, 4);
    memcpy(arr + 4, &nl, 4); memcpy(arr + 12, &noff, 4);
    check_write_barrier(vm, cage, dst_off, noff);
    return 1;
}

int ibex_try_array_flat_map_fast(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    const uint8_t *ret_ip,
    uint64_t arr_v,
    const uint64_t *args,
    uint32_t argc,
    uint32_t *io_budget,
    uint64_t *out_res
) {
    if (__builtin_expect(vm->gc_stress != 0u
        || vm->fuel_remaining_u64 != UINT64_MAX
        || argc < 1u
        || vm->array_push_clean_epoch != vm->proto_epoch
        || vm->array_ctor_slot >= 256u
        || (arr_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;

    const uint8_t *ap_cell = cage + vm->array_proto;
    uint32_t ap_meta; memcpy(&ap_meta, ap_cell, 4);
    uint64_t live_ctor_v;
    if (__builtin_expect(!inline_read_own_slot(cage, ap_cell, ap_meta >> 16, vm->array_ctor_slot, &live_ctor_v)
        || live_ctor_v != (PTAG_OBJECT | (uint64_t)vm->array_ctor), 0)) return 0;

    const uint8_t *a0 = cage + (uint32_t)arr_v;
    uint64_t ahdr; memcpy(&ahdr, a0, 8);
    uint32_t ameta = (uint32_t)ahdr, len = (uint32_t)(ahdr >> 32), ek = ameta >> 16;
    uint32_t aproto, aprops;
    memcpy(&aproto, a0 + 8, 4); memcpy(&aprops, a0 + 16, 4);
    if (__builtin_expect((ameta & (0xffu | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY
        || ek > 1u || aprops != 0u || aproto != vm->array_proto || len > 512u, 0)) return 0;

    uint64_t cb_v = args[0];
    if (__builtin_expect((cb_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    const uint8_t *cl = cage + (uint32_t)cb_v;
    uint64_t cw0; memcpy(&cw0, cl, 8);
    uint8_t ckind = (uint8_t)cw0;
    if (len == 0u) {
        if (ckind == CELL_CLOSURE || ckind == CELL_NATIVE_FN) {
            return w25_alloc_empty_array(vm, cage, out_res);
        }
        return 0;
    }
    if (__builtin_expect(ckind != CELL_CLOSURE, 0)) return 0;
    uint32_t cl_mod; memcpy(&cl_mod, cl + OFF_CL_MOD_ID, 4);
    uint32_t cfid = (uint32_t)(cw0 >> 32);
    if (__builtin_expect(cl_mod != vm->cur_module_id || cfid >= vm->num_funcs, 0)) return 0;
    FuncExecMeta *cfm = &vm->funcs[cfid];
    if (__builtin_expect(cfm->code == NULL
        || (cfm->flags & FUNC_FLAG_CLASS_CTOR) != 0u
        || (cfm->aot_fn != NULL && vm->aot_depth >= IBEX_AOT_MAX_DEPTH), 0)) return 0;

    uint32_t cb_nregs = (cfm->num_regs > 3u) ? (uint32_t)cfm->num_regs : 3u;
    if (__builtin_expect(fp + 2 >= vm->frames_end
        || (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) < 5u + (size_t)cb_nregs, 0)) return 0;

    uint64_t out_arr = ETAG_UNDEFINED;
    if (!w25_alloc_empty_array(vm, cage, &out_arr)) return 0;

    uint64_t *hregs = fp->regs + fp->num_regs;
    hregs[0] = arr_v;
    hregs[1] = cb_v;
    hregs[2] = (argc >= 2u) ? args[1] : ETAG_UNDEFINED;
    hregs[3] = out_arr;
    hregs[4] = ETAG_UNDEFINED;

    CallFrame *hfp = fp + 1;
    hfp->saved_ip = ret_ip;
    hfp->saved_regs = fp->regs;
    hfp->saved_ics = NULL;
    hfp->regs = hregs;
    hfp->closure = fp->closure;
    hfp->this_val = fp->this_val;
    uint64_t hfmeta = (uint64_t)fp->fn_id | ((uint64_t)5u << 32);
    memcpy(&hfp->fn_id, &hfmeta, 8);
    hfp->argc = 0u;
    hfp->mod_id = fp->mod_id;

    CallFrame *cb_fp = hfp + 1;
    uint64_t *cb_regs = hregs + 5;
    CallFrame *prev_entry_fp = vm->entry_fp;
    const uint8_t *prev_cur_ip = vm->cur_ip;
    uint32_t budget = *io_budget;

    for (uint32_t i = 0u; i < len; i++) {
        cage = vm->cage_base;
        const uint8_t *ao = cage + (uint32_t)hregs[0];
        uint64_t chdr; memcpy(&chdr, ao, 8);
        uint32_t cmeta = (uint32_t)chdr, clen = (uint32_t)(chdr >> 32), cek = cmeta >> 16;
        uint32_t cproto, cst_off, cprops;
        memcpy(&cproto, ao + 8, 4); memcpy(&cst_off, ao + 12, 4); memcpy(&cprops, ao + 16, 4);
        int got_fast = 0;
        uint64_t elem = ETAG_UNDEFINED;
        if (__builtin_expect((cmeta & (0xffu | FLAG_ARRAY_HAS_INDEX_PROPS)) == CELL_ARRAY
            && cek <= 1u && cprops == 0u && cproto == vm->array_proto && cst_off != 0u && i < clen, 1)) {
            uint32_t st_len; memcpy(&st_len, cage + cst_off + 8, 4);
            if (__builtin_expect(i < st_len, 1)) {
                if (cek == 0u) {
                    memcpy(&elem, cage + cst_off + 16 + (size_t)i * 8u, 8);
                    got_fast = 1;
                } else {
                    uint32_t sv; memcpy(&sv, cage + cst_off + 16 + (size_t)i * 4u, 4);
                    if (__builtin_expect(sv != SV_EMPTY, 1)) {
                        elem = unpack_sv(cage, sv);
                        got_fast = 1;
                    }
                }
            }
        }
        if (__builtin_expect(!got_fast, 0)) {
            uint64_t idx_v = f64_to_u64((double)i);
            vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
            uint32_t has = ibex_slow_in(vm, idx_v, hregs[0]);
            cage = vm->cage_base; budget = vm->fuel_budget_left;
            if (__builtin_expect(vm->status != DISPATCH_OK, 0)) goto L_fm_err;
            if (!has) continue;
            vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
            elem = ibex_slow_get_by_val(vm, hregs[0], idx_v);
            cage = vm->cage_base; budget = vm->fuel_budget_left;
            if (__builtin_expect(vm->status != DISPATCH_OK, 0)) goto L_fm_err;
        }

        cb_regs[0] = elem;
        cb_regs[1] = f64_to_u64((double)i);
        cb_regs[2] = hregs[0];
        if (cb_nregs > 3u) fill_undef_regs(cb_regs, 3u, cb_nregs);
        cb_fp->saved_ip = NULL;
        cb_fp->saved_regs = NULL;
        cb_fp->saved_ics = NULL;
        cb_fp->regs = cb_regs;
        cb_fp->closure = hregs[1];
        cb_fp->this_val = hregs[2];
        uint64_t cfmeta = (uint64_t)cfid | ((uint64_t)cb_nregs << 32);
        memcpy(&cb_fp->fn_id, &cfmeta, 8);
        cb_fp->argc = 3u;
        cb_fp->mod_id = cl_mod;

        vm->fp = cb_fp;
        vm->entry_fp = cb_fp;
        vm->cur_ip = cfm->code;
        vm->status = DISPATCH_OK;
        uint64_t cb_res = ETAG_UNDEFINED;
        int32_t st;
        if (cfm->aot_fn != NULL) {
            vm->aot_depth++; vm->fuel_budget_left = budget;
            st = cfm->aot_fn(vm, cb_fp, &cb_res);
            vm->aot_depth--; budget = vm->fuel_budget_left;
#ifdef IBEX_JIT
        } else if (vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
            IbexAotFn jf = vm->jit_fns[cfid];
            if (jf == NULL && vm->jit_hotness != NULL) {
                uint16_t hc = vm->jit_hotness[cfid];
                if (hc != 0xffffu && --vm->jit_hotness[cfid] == 0u) {
                    vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                    jf = ibex_slow_jit_compile(vm, cfid);
                    cage = vm->cage_base; budget = vm->fuel_budget_left;
                    cb_fp->closure = hregs[1]; cb_fp->this_val = hregs[2];
                    vm->fp = cb_fp;
                }
            }
            if (jf != NULL) {
                vm->jit_depth++; vm->fuel_budget_left = budget;
                st = jf(vm, cb_fp, &cb_res);
                vm->jit_depth--; budget = vm->fuel_budget_left;
            } else {
                st = ibex_dispatch_enter(vm, cfm->code, cb_regs, cage, cfm->ics, budget);
                cb_res = vm->return_val; budget = vm->fuel_budget_left;
            }
#endif
        } else {
            st = ibex_dispatch_enter(vm, cfm->code, cb_regs, cage, cfm->ics, budget);
            cb_res = vm->return_val; budget = vm->fuel_budget_left;
        }
        if (__builtin_expect(st != DISPATCH_OK, 0)) {
            vm->status = st;
            goto L_fm_err;
        }
        cage = vm->cage_base;
        hregs[4] = cb_res;

        if ((cb_res & PTAG_MASK) == PTAG_OBJECT) {
            const uint8_t *ro = cage + (uint32_t)cb_res;
            uint64_t rhdr; memcpy(&rhdr, ro, 8);
            uint32_t rmeta = (uint32_t)rhdr, rkind = rmeta & 0xffu;
            if (rkind == CELL_ARRAY) {
                uint32_t rlen = (uint32_t)(rhdr >> 32), rek = rmeta >> 16;
                uint32_t rproto, rst_off, rprops;
                memcpy(&rproto, ro + 8, 4); memcpy(&rst_off, ro + 12, 4); memcpy(&rprops, ro + 16, 4);
                if (rlen == 0u) continue;
                int fast_flat = 0;
                if ((rmeta & FLAG_ARRAY_HAS_INDEX_PROPS) == 0u && rprops == 0u && rproto == vm->array_proto
                    && rek <= 1u && rst_off != 0u && rlen <= 256u) {
                    const uint8_t *rst = cage + rst_off;
                    uint32_t rst_len; memcpy(&rst_len, rst + 8, 4);
                    if (rlen <= rst_len) {
                        if (rek == 1u) {
                            const uint32_t *rsl = (const uint32_t *)(rst + 16);
                            int no_holes = 1;
                            for (uint32_t j = 0u; j < rlen; j++) if (rsl[j] == SV_EMPTY) { no_holes = 0; break; }
                            if (no_holes && w25_append_svs_to_array(vm, cage, (uint32_t)hregs[3], rsl, rlen)) {
                                fast_flat = 1;
                            }
                        } else {
                            uint32_t tmp_svs[256];
                            const double *rd = (const double *)(rst + 16);
                            int ok_pk = 1;
                            for (uint32_t j = 0u; j < rlen; j++) {
                                if (!try_pack_sv_fast(vm, cage, f64_to_u64(rd[j]), &tmp_svs[j])) { ok_pk = 0; break; }
                            }
                            if (ok_pk && w25_append_svs_to_array(vm, cage, (uint32_t)hregs[3], tmp_svs, rlen)) {
                                fast_flat = 1;
                            }
                        }
                    }
                }
                if (fast_flat) continue;
                for (uint32_t j = 0u; j < rlen; j++) {
                    uint64_t jv = f64_to_u64((double)j);
                    vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                    uint32_t has = ibex_slow_in(vm, jv, hregs[4]);
                    cage = vm->cage_base; budget = vm->fuel_budget_left;
                    if (__builtin_expect(vm->status != DISPATCH_OK, 0)) goto L_fm_err;
                    if (!has) continue;
                    vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                    uint64_t sub = ibex_slow_get_by_val(vm, hregs[4], jv);
                    cage = vm->cage_base; budget = vm->fuel_budget_left;
                    if (__builtin_expect(vm->status != DISPATCH_OK, 0)) goto L_fm_err;
                    vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                    int32_t perr = ibex_slow_array_push(vm, hregs[3], sub);
                    cage = vm->cage_base; budget = vm->fuel_budget_left;
                    if (__builtin_expect(perr != 0 || vm->status != DISPATCH_OK, 0)) goto L_fm_err;
                }
                continue;
            }
            if (rkind == CELL_PROXY) {
                vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                int32_t ferr = ibex_slow_flat_map_push_proxy(vm, hregs[3], hregs[4]);
                cage = vm->cage_base; budget = vm->fuel_budget_left;
                if (__builtin_expect(ferr != 0 || vm->status != DISPATCH_OK, 0)) goto L_fm_err;
                continue;
            }
        }
        uint32_t sv;
        if (__builtin_expect(try_pack_sv_fast(vm, cage, cb_res, &sv)
            && w25_append_svs_to_array(vm, cage, (uint32_t)hregs[3], &sv, 1u), 1)) {
            continue;
        }
        vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
        int32_t perr = ibex_slow_array_push(vm, hregs[3], hregs[4]);
        cage = vm->cage_base; budget = vm->fuel_budget_left;
        if (__builtin_expect(perr != 0 || vm->status != DISPATCH_OK, 0)) goto L_fm_err;
    }

    vm->entry_fp = prev_entry_fp;
    vm->fp = fp;
    vm->cur_ip = prev_cur_ip;
    *io_budget = budget;
    *out_res = hregs[3];
    return 1;

L_fm_err:
    vm->entry_fp = prev_entry_fp;
    vm->fp = fp;
    vm->cur_ip = prev_cur_ip;
    *io_budget = budget;
    return 2;
}

/* ============================================================================
 * 4. Out-of-line CELL_ARRAY OP_PUT_BY_ID: `.length` shrink & first aux-prop attach
 * ============================================================================ */

int ibex_try_put_arr_len_or_prop(
    VmState *vm,
    uint8_t *cage,
    uint32_t obj_off,
    uint8_t *obj,
    uint64_t ohdr,
    const PicEntry *e,
    uint64_t vv
) {
    uint32_t meta = (uint32_t)ohdr;
    if ((meta & FLAG_FROZEN) != 0u || e->shape_id != SYNTH_SHAPE_ARRAY) return 0;
    uint32_t aprops; memcpy(&aprops, obj + 16, 4);
    if (aprops != 0u) return 0;
    uint32_t kind = e->kind_epoch & 0xffu;
    if (kind == PIC_ARRAY_LEN_PUT) {
        if ((meta & FLAG_ARRAY_HAS_INDEX_PROPS) != 0u || (meta >> 16) > 1u || vv >= FIRST_TAG_BITS) return 0;
        double nd = u64_to_f64(vv);
        uint32_t cur_len = (uint32_t)(ohdr >> 32);
        if (!(nd >= 0.0 && nd <= (double)cur_len) || (double)(uint32_t)nd != nd) return 0;
        uint32_t nlen = (uint32_t)nd;
        uint32_t st_off; memcpy(&st_off, obj + 12, 4);
        if (st_off != 0u) {
            uint8_t *st = cage + st_off;
            uint32_t st_cap, st_len; memcpy(&st_cap, st + 4, 4); memcpy(&st_len, st + 8, 4);
            if (st_len > st_cap) return 0;
            if (nlen < st_len) {
                if ((meta >> 16) != 0u) {
                    if (st_len - nlen > 64u) return 0;
                    uint32_t emp = SV_EMPTY;
                    for (uint32_t _i = nlen; _i < st_len; _i++) memcpy(st + 16 + (size_t)_i * 4u, &emp, 4);
                }
                memcpy(st + 8, &nlen, 4);
            }
        }
        memcpy(obj + 4, &nlen, 4);
        return 1;
    }
    if (kind == PIC_ARRAY_ADD_PROP && !vm->gc_stress
        && (e->kind_epoch >> 8) == (vm->proto_epoch & 0x00ffffffu)
        && vm->nursery_end >= vm->nursery_ptr && vm->nursery_end - vm->nursery_ptr >= 32u) {
        uint32_t aproto; memcpy(&aproto, obj + 8, 4);
        uint32_t sv;
        if (aproto == vm->array_proto && try_pack_sv_fast(vm, cage, vv, &sv)) {
            uint32_t poff = vm->nursery_ptr; vm->nursery_ptr = poff + 32u;
            uint8_t *po = cage + poff;
            uint64_t pw0 = (uint64_t)(CELL_OBJECT | (4u << 16)) | ((uint64_t)e->aux_u32 << 32);
            uint64_t pw1 = 0ull;
            uint64_t pw2 = (uint64_t)sv | ((uint64_t)SV_EMPTY << 32);
            uint64_t pw3 = (uint64_t)SV_EMPTY | ((uint64_t)SV_EMPTY << 32);
            memcpy(po, &pw0, 8); memcpy(po + 8, &pw1, 8);
            memcpy(po + 16, &pw2, 8); memcpy(po + 24, &pw3, 8);
            memcpy(obj + 16, &poff, 4);
            check_write_barrier(vm, cage, obj_off, poff);
            return 1;
        }
    }
    return 0;
}

/* ============================================================================
 * 5. C fast-path wrappers for `jit_helper_table` entries (zero ibex-ssa edits!)
 * ============================================================================ */

extern uint32_t ibex_str_eq_same_len(VmState *vm, const uint8_t *cage, uint64_t a, uint64_t b);
extern int ibex_try_array_append_iterable_w24(VmState *vm, uint8_t *cage, CallFrame *fp, const uint8_t *ret_ip, uint64_t dst_v, uint64_t src_v, uint32_t *io_budget);
extern int ibex_try_call_builtin_extra(VmState *vm, uint8_t *cage, uint32_t bid, const uint64_t *args, uint32_t argc, uint64_t *out_val);
extern int ibex_try_object_rest_fast(VmState *vm, uint8_t *cage, const uint64_t *args, uint32_t argc, uint64_t *out_res);
extern int ibex_try_set_generator_proto_fast(VmState *vm, uint8_t *cage, uint64_t iter_v, uint64_t callee_v, uint64_t *out_res);
extern int ibex_try_await_promise_pending_fast(VmState *vm, uint8_t *cage, const uint64_t *args, uint32_t argc, uint64_t *out_val);

uint32_t ibex_jit_instanceof(VmState *vm, uint64_t lhs, uint64_t rhs) {
    uint32_t r = 0u;
    if (__builtin_expect(ibex_rt_instanceof_fast(vm, vm->cage_base, lhs, rhs, &r), 1)) {
        return r;
    }
    return ibex_slow_instanceof(vm, lhs, rhs);
}

uint32_t ibex_jit_in(VmState *vm, uint64_t key, uint64_t obj) {
    uint8_t *cage = vm->cage_base;
    uint64_t res = ETAG_FALSE;
    if (__builtin_expect(ibex_try_in_obj_str_fast(vm, cage, key, obj, &res), 1)) {
        return (res == ETAG_TRUE) ? 1u : 0u;
    }
    if (__builtin_expect(inline_in_dense_array(vm, cage, key, obj), 0)) {
        return 1u;
    }
    return ibex_slow_in(vm, key, obj);
}

uint32_t ibex_jit_strict_eq(VmState *vm, uint64_t a, uint64_t b) {
    if (__builtin_expect(((a & PTAG_MASK) == PTAG_STRING) & ((b & PTAG_MASK) == PTAG_STRING), 1)) {
        if (a == b) return 1u;
        const uint8_t *cage = vm->cage_base;
        uint32_t la, lb;
        memcpy(&la, cage + (uint32_t)a + 4, 4);
        memcpy(&lb, cage + (uint32_t)b + 4, 4);
        if (la != lb) return 0u;
        return ibex_str_eq_same_len(vm, cage, a, b);
    }
    return ibex_slow_strict_eq(vm, a, b);
}

uint64_t ibex_jit_get_length(VmState *vm, uint64_t ov) {
    uint8_t *cage = vm->cage_base;
    if ((ov & PTAG_MASK) == PTAG_OBJECT) {
        const uint8_t *obj = cage + (uint32_t)ov;
        uint64_t hdr; memcpy(&hdr, obj, 8);
        uint32_t meta = (uint32_t)hdr, kind = meta & 0xffu;
        if (kind == CELL_ARRAY) {
            return f64_to_u64((double)(uint32_t)(hdr >> 32));
        }
        if (kind == CELL_OBJECT) {
            uint32_t sh = (uint32_t)(hdr >> 32), icap = meta >> 16;
            if (sh != 0u) {
                if ((meta & FLAG_OBJ_NON_CONFIG) != 0u && icap >= 4u && icap <= 20u && vm->args_shapes[icap - 4u] == sh) {
                    uint32_t sv; memcpy(&sv, obj + 16 + (size_t)(icap - 4u) * 4u, 4);
                    return unpack_sv(cage, sv);
                }
                uint32_t sl = 0xffffffffu;
                if (vm->obj_len_shapes[0] == sh) sl = vm->obj_len_slots[0];
                else if (vm->obj_len_shapes[1] == sh) sl = vm->obj_len_slots[1];
                else if (vm->obj_len_shapes[2] == sh) sl = vm->obj_len_slots[2];
                else if (vm->obj_len_shapes[3] == sh) sl = vm->obj_len_slots[3];
                if (sl < icap) {
                    uint32_t sv; memcpy(&sv, obj + 16 + (size_t)sl * 4u, 4);
                    return unpack_sv(cage, sv);
                }
                uint64_t mv = ETAG_UNDEFINED;
                int mr = ibex_aot_try_mega_get_key(vm, cage, obj, sh, icap, 0xffffffffu, &mv);
                if (mr == 1) return mv;
                if (mr == 0) {
                    /* @ref LLP 0032.003#2.1 — use the getter hit path on a fill as well. */
                    mv = 0;
                    uint64_t value = ibex_slow_get_length_dispatch(vm, ov, &mv);
                    if (mv == 0 || vm->status != DISPATCH_OK) return value;
                    ov = value;
                    cage = vm->cage_base;
                    mr = 2;
                }
                if (mr == 2 && vm->fp != NULL && (mv & PTAG_MASK) == PTAG_OBJECT) {
                    const uint8_t *gc = cage + (uint32_t)mv;
                    uint64_t gch; memcpy(&gch, gc, 8);
                    if ((uint8_t)gch == CELL_CLOSURE) {
                        uint32_t gmod; memcpy(&gmod, gc + 20, 4);
                        uint32_t gfid = (uint32_t)(gch >> 32);
                        if (gmod == vm->cur_module_id && gfid < vm->num_funcs) {
                            FuncExecMeta *gfm = &vm->funcs[gfid];
                            CallFrame *caller_fp = vm->fp;
                            CallFrame *nxt = caller_fp + 1;
                            uint64_t *new_regs = caller_fp->regs + caller_fp->num_regs;
                            uint16_t gnregs = gfm->num_regs;
                            if ((gfm->flags & FUNC_FLAG_CLASS_CTOR) == 0u
                                && nxt < vm->frames_end
                                && (size_t)(vm->reg_stack_end - new_regs) >= (size_t)gnregs) {
                                /* @ref LLP 0032.003#2.1 — retry at GetLength before
                                 * calling JavaScript. Dispatch owns lazy verification
                                 * and the resumable getter frame for a finite grant. */
                                if (gfm->code == NULL || vm->fuel_remaining_u64 != UINT64_MAX
                                    || vm->fuel_budget_left <= 1u) return ETAG_EMPTY;
                                uint32_t budget = vm->fuel_budget_left - 1u;
                                if (gnregs > 0u) fill_undef_regs(new_regs, 0u, gnregs);
                                const uint8_t *saved_cur_ip = vm->cur_ip;
                                nxt->saved_ip = saved_cur_ip;
                                nxt->saved_regs = caller_fp->regs;
                                nxt->saved_ics = NULL;
                                nxt->regs = new_regs;
                                nxt->closure = mv;
                                nxt->this_val = ov;
                                uint64_t fmeta = (uint64_t)gfid | ((uint64_t)gnregs << 32);
                                memcpy(&nxt->fn_id, &fmeta, 8);
                                nxt->argc = 0u;
                                nxt->mod_id = gmod;
                                vm->fp = nxt;
                                vm->fuel_budget_left = budget;
                                uint64_t gres = ETAG_UNDEFINED;
                                int32_t cst;
                                if (__builtin_expect(gfm->aot_fn != NULL, 0)) {
                                    vm->aot_depth++;
                                    cst = gfm->aot_fn(vm, nxt, &gres);
                                    vm->aot_depth--;
#ifdef IBEX_JIT
                                } else if (vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
                                    IbexAotFn jf = vm->jit_fns[gfid];
                                    if (jf == NULL && vm->jit_hotness != NULL) {
                                        uint16_t hc = vm->jit_hotness[gfid];
                                        if (hc != 0xffffu && --vm->jit_hotness[gfid] == 0u) {
                                            vm->fp = caller_fp; vm->cur_ip = saved_cur_ip;
                                            jf = ibex_slow_jit_compile(vm, gfid);
                                            vm->fp = nxt;
                                        }
                                    }
                                    if (jf != NULL) {
                                        vm->jit_depth++;
                                        cst = jf(vm, nxt, &gres);
                                        vm->jit_depth--;
                                    } else {
                                        cst = ibex_aot_dispatch_interpreted(vm, nxt, gfid, &gres);
                                    }
#endif
                                } else {
                                    cst = ibex_aot_dispatch_interpreted(vm, nxt, gfid, &gres);
                                }
                                vm->fp = caller_fp;
                                vm->cur_ip = saved_cur_ip;
                                if (__builtin_expect(cst != DISPATCH_OK, 0)) {
                                    vm->status = cst;
                                    return ETAG_UNDEFINED;
                                }
                                return gres;
                            }
                        }
                    } else if ((uint8_t)gch == CELL_NATIVE_FN) {
                        uint64_t gres = ETAG_UNDEFINED;
                        if (ibex_try_call_native_fast(vm, cage, (uint32_t)(gch >> 32), ov, NULL, 0u, &gres)) {
                            return gres;
                        }
                    }
                }
            }
        } else if (kind == CELL_TYPED_ARRAY && (meta & FLAG_TA_AUTO_LEN) == 0u) {
            uint32_t ab_off, ta_props;
            memcpy(&ab_off, obj + 8, 4); memcpy(&ta_props, obj + 32, 4);
            if (ab_off != 0u && ta_props == 0u) {
                uint32_t ab_meta, ab_h;
                memcpy(&ab_meta, cage + ab_off, 4); memcpy(&ab_h, cage + ab_off + 16, 4);
                const uint8_t *_p; uint32_t _l;
                if ((ab_meta & 0xffu) == CELL_ARRAY_BUFFER && (ab_meta & FLAG_AB_RESIZABLE) == 0u
                    && ept_resolve_buffer_ro(vm, ab_h, &_p, &_l)) {
                    return f64_to_u64((double)(uint32_t)(hdr >> 32));
                }
            }
        }
    } else if ((ov & PTAG_MASK) == PTAG_STRING) {
        uint32_t len; memcpy(&len, cage + (uint32_t)ov + 4, 4);
        return f64_to_u64((double)len);
    }
    return ibex_slow_get_length(vm, ov);
}

int32_t ibex_jit_array_push(VmState *vm, uint64_t arr_v, uint64_t val_v) {
    uint8_t *cage = vm->cage_base;
    if (__builtin_expect((arr_v & PTAG_MASK) == PTAG_OBJECT, 1)) {
        uint32_t arr_off = (uint32_t)arr_v;
        uint8_t *ar = cage + arr_off;
        uint64_t hdr; memcpy(&hdr, ar, 8);
        uint32_t meta = (uint32_t)hdr, len = (uint32_t)(hdr >> 32), st_off, aprops;
        memcpy(&st_off, ar + 12, 4);
        memcpy(&aprops, ar + 16, 4);
        if ((meta & (0xffu | FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) == CELL_ARRAY
            && aprops == 0u
            && ibex_try_array_push_grow_1(vm, cage, arr_off, ar, meta, len, st_off, val_v)) {
            return 0;
        }
    }
    return ibex_slow_array_push(vm, arr_v, val_v);
}

uint64_t ibex_jit_call_builtin(VmState *vm, uint32_t bid, const uint64_t *args, uint32_t argc) {
    uint8_t *cage = vm->cage_base;
    uint64_t br = ETAG_UNDEFINED;
    if (bid == BID_IS_FAST_ARRAY && argc >= 1u) {
        uint64_t a = args[0];
        if ((a & PTAG_MASK) != PTAG_OBJECT) return ETAG_FALSE;
        const uint8_t *ap = cage + (uint32_t)a;
        uint32_t ameta, aproto, aprops;
        memcpy(&ameta, ap, 4); memcpy(&aproto, ap + 8, 4); memcpy(&aprops, ap + 16, 4);
        if ((ameta & 0xffu) != CELL_ARRAY || aproto != vm->array_proto || aprops != 0u
            || (argc >= 2u && args[1] == ETAG_TRUE && (ameta >> 16) > 1u)) {
            return ETAG_FALSE;
        }
        if (__builtin_expect(vm->fast_array_valid_epoch == vm->proto_epoch, 1)) return ETAG_TRUE;
    } else if (bid == BID_TO_PROPERTY_KEY && argc >= 1u) {
        if ((args[0] & PTAG_MASK) != PTAG_OBJECT) return args[0];
    } else if (bid == BID_PRIVATE_BRAND_GET && argc == 2u) {
        if (ibex_try_private_brand_get(vm, cage, args[0], args[1], &br)) return br;
    } else if (bid == BID_OBJECT_REST && argc >= 2u && argc <= 7u) {
        if (ibex_try_object_rest_fast(vm, cage, args, argc, &br)) return br;
    } else if (bid == BID_SET_GENERATOR_PROTO && argc == 1u && vm->fp != NULL) {
        if (ibex_try_set_generator_proto_fast(vm, cage, args[0], vm->fp->closure, &br)) return br;
    } else if (bid == BID_AWAIT_PROMISE_THEN && argc == 3u) {
        if (ibex_try_await_promise_pending_fast(vm, cage, args, argc, &br)) return br;
    } else if (bid == BID_ARRAY_APPEND_ITERABLE && argc == 2u) {
        if (__builtin_expect(ibex_try_call_builtin_extra(vm, cage, bid, args, argc, &br), 1)) return br;
        if (vm->fp != NULL && (args[1] & PTAG_MASK) == PTAG_OBJECT) {
            uint8_t sk = (uint8_t)cage[(uint32_t)args[1]];
            if (sk == CELL_MAP || sk == CELL_SET) {
                uint32_t budget = vm->fuel_budget_left;
                int ak = ibex_try_array_append_iterable_w24(vm, cage, vm->fp, vm->cur_ip, args[0], args[1], &budget);
                vm->fuel_budget_left = budget;
                if (ak == 1 || ak == 2) return ETAG_UNDEFINED;
            }
        }
    } else if (bid == BID_FOR_IN_KEYS || bid == BID_TAG_ARGUMENTS_OBJ || bid == BID_REGEXP_LIT_TEST
        || bid == BID_REGEXP_CTOR || bid == BID_CREATE_DATA_PROPERTY || bid == BID_REFLECT_GET
        || bid == BID_COPY_DATA_PROPERTIES || bid == BID_OBJECT_ASSIGN || bid == BID_ITER_REST
        || bid == BID_CALL_SUPER || bid == BID_CALL_SUPER_SPREAD) {
        if (__builtin_expect(ibex_try_call_builtin_extra(vm, cage, bid, args, argc, &br), 1)) return br;
    }
    return ibex_slow_call_builtin(vm, bid, args, argc);
}

/* ============================================================================
 * 6. Pure-C object-keyed Map/Set/WeakMap nursery growth & rehash (<= 512 live)
 * ============================================================================ */

static inline uint32_t w25_mix32_obj(uint32_t x) {
    x ^= x >> 16; x *= 0x7feb352du; x ^= x >> 15; x *= 0x846ca68bu; x ^= x >> 16;
    return x;
}

int ibex_try_coll_obj_grow_and_insert_fast(
    VmState *vm,
    uint8_t *cage,
    uint32_t col_off,
    uint32_t is_map,
    uint32_t is_weak,
    uint32_t ksv,
    uint32_t val_sv
) {
    if (__builtin_expect(vm->gc_stress != 0u, 0)) return 0;
    uint8_t *col = cage + col_off;
    uint32_t clive, ent_off;
    memcpy(&clive, col + OFF_HDR_EXTRA, 4);
    memcpy(&ent_off, col + OFF_COLL_ENTRIES, 4);
    if (ent_off == 0u || clive >= 511u) return 0;
    uint8_t *ent = cage + ent_off;
    uint32_t ecap, elen;
    memcpy(&ecap, ent + OFF_HDR_EXTRA, 4); memcpy(&elen, ent + OFF_SVA_LEN, 4);
    uint32_t stride = is_map ? 2u : 1u;
    if (elen > ecap || elen > 1022u) return 0;
    const uint32_t *eslots = (const uint32_t *)(ent + OFF_SVA_SLOTS);
    uint32_t live_idx[512], live_hash[512], live_cnt = 0u;
    int any_nursery = 0;
    for (uint32_t i = 0u; i + stride <= elen; i += stride) {
        uint32_t sv = eslots[i];
        if (sv == SV_EMPTY) continue;
        if ((sv & STAG_MASK) != STAG_OBJECT || live_cnt >= 511u) return 0;
        uint32_t kp = sv & ~7u;
        if (kp >= vm->nursery_start && kp < vm->nursery_ptr) any_nursery = 1;
        live_idx[live_cnt] = i;
        live_hash[live_cnt] = w25_mix32_obj(kp >> 3);
        live_cnt++;
    }
    if (__builtin_expect(live_cnt != clive, 0)) return 0;
    uint32_t kptr = ksv & ~7u;
    if (kptr >= vm->nursery_start && kptr < vm->nursery_ptr) any_nursery = 1;
    uint32_t new_h = w25_mix32_obj(kptr >> 3);

    uint32_t need_grow_ent = (elen + stride > ecap);
    uint32_t new_ecap = ecap;
    if (need_grow_ent) {
        new_ecap = (ecap < 8u) ? 16u : (ecap * 2u);
        while (new_ecap < elen + stride) new_ecap <<= 1;
        if (new_ecap > 1024u) return 0;
    }
    uint32_t new_live = clive + 1u;
    uint32_t hcap = 8u;
    while (new_live * 4u >= hcap * 3u) hcap <<= 1;
    if (hcap > 1024u) return 0;
    uint32_t ent_sz = need_grow_ent ? ((16u + new_ecap * 4u + 7u) & ~7u) : 0u;
    uint32_t ht_sz = (16u + hcap * 4u + 7u) & ~7u;
    uint32_t tot_sz = ent_sz + ht_sz;
    if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < tot_sz) return 0;

    uint32_t target_ent_off = ent_off;
    if (need_grow_ent) {
        target_ent_off = vm->nursery_ptr;
        vm->nursery_ptr = target_ent_off + ent_sz;
        uint8_t *nent = cage + target_ent_off;
        uint32_t eflags = is_weak ? 0x8000u : 0u;
        uint64_t ew0 = (uint64_t)(CELL_SV_ARRAY | eflags) | ((uint64_t)new_ecap << 32);
        uint32_t nelen = elen + stride, zero = 0u;
        memcpy(nent, &ew0, 8); memcpy(nent + 8, &nelen, 4); memcpy(nent + 12, &zero, 4);
        uint32_t *nsl = (uint32_t *)(nent + 16);
        if (elen > 0u) memcpy(nsl, eslots, (size_t)elen * 4u);
        nsl[elen] = ksv;
        if (is_map) nsl[elen + 1u] = val_sv;
        for (uint32_t i = nelen; i < new_ecap; i++) nsl[i] = SV_EMPTY;
        memcpy(col + 12, &target_ent_off, 4);
        check_write_barrier(vm, cage, col_off, target_ent_off);
    } else {
        uint32_t *osl = (uint32_t *)(ent + 16);
        osl[elen] = ksv;
        check_write_barrier(vm, cage, ent_off, ksv);
        if (is_map) {
            osl[elen + 1u] = val_sv;
            check_write_barrier(vm, cage, ent_off, val_sv);
        }
        uint32_t nelen = elen + stride;
        memcpy(ent + 8, &nelen, 4);
    }
    if (is_weak) {
        check_write_barrier(vm, cage, col_off, ksv);
        check_write_barrier(vm, cage, col_off, val_sv);
    }
    uint32_t ht_off = vm->nursery_ptr;
    vm->nursery_ptr = ht_off + ht_sz;
    uint8_t *ht = cage + ht_off;
    uint64_t hw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)hcap << 32);
    uint32_t hused = live_cnt + 1u;
    memcpy(ht, &hw0, 8); memcpy(ht + 8, &hcap, 4); memcpy(ht + 12, &hused, 4);
    uint32_t *buckets = (uint32_t *)(ht + 16);
    for (uint32_t i = 0u; i < hcap; i++) buckets[i] = SV_EMPTY;
    uint32_t mask = hcap - 1u;
    for (uint32_t k = 0u; k < live_cnt; k++) {
        uint32_t pos = live_hash[k] & mask;
        while (buckets[pos] != SV_EMPTY) pos = (pos + 1u) & mask;
        buckets[pos] = (live_idx[k] << 3) | STAG_SMI;
    }
    uint32_t pos = new_h & mask;
    while (buckets[pos] != SV_EMPTY) pos = (pos + 1u) & mask;
    buckets[pos] = (elen << 3) | STAG_SMI;
    uint32_t ep = vm->obj_hash_epoch;
    memcpy(col + 4, &new_live, 4);
    memcpy(col + 24, &ht_off, 4);
    memcpy(col + 28, &ep, 4);
    if (any_nursery) vm->nursery_epoch_refs = 1u;
    check_write_barrier(vm, cage, col_off, ht_off);
    return 1;
}

/* ============================================================================
 * 7. Out-of-line cold helpers split out of `ibex_dispatch_enter` to slash L1i
 *    footprint (~104 KB -> ~75 KB) and register-spill pressure!
 * ============================================================================ */

int ibex_pic_get_obj_non_obj_ool(
    const VmState *vm,
    const uint8_t *cage,
    uint64_t ov,
    const Pic4 *pic,
    uint64_t *out_callee
) {
    if ((ov & PTAG_MASK) == PTAG_STRING) {
        return inline_pic_get_proto_synth(vm, cage, SYNTH_SHAPE_STRING, pic, out_callee);
    }
    if (ov < FIRST_TAG_BITS) {
        return inline_pic_get_proto_synth(vm, cage, SYNTH_SHAPE_NUMBER, pic, out_callee);
    }
    if ((ov & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *obj = cage + (uint32_t)ov;
    uint64_t ohdr; memcpy(&ohdr, obj, 8);
    uint32_t meta = (uint32_t)ohdr;
    uint32_t kind = meta & 0xffu;
    uint32_t synth = 0u;
    if (kind == CELL_ARRAY) {
        // @ref LLP 0031.007#charge — possible stepped fills must reach
        // the saved call instruction before any property lookup.
        if (__builtin_expect(ibex_may_defer_fill_lookup(vm, ov), 0)) return 0;
        uint32_t proto, props;
        memcpy(&proto, obj + 8, 4);
        memcpy(&props, obj + 16, 4);
        if (props != 0u) {
            if (inline_pic_get_own_props(cage, props, pic, out_callee)) return 1;
            if (proto == vm->array_proto) {
                uint32_t psh; memcpy(&psh, cage + props + 4, 4);
                if (psh < 0x80000000u) synth = psh | 0x80000000u;
            }
        } else if (proto == vm->array_proto) synth = SYNTH_SHAPE_ARRAY;
    } else if (kind == CELL_MAP) {
        uint32_t proto, props;
        memcpy(&proto, obj + 8, 4);
        memcpy(&props, obj + 16, 4);
        if (props == 0u && proto != 0u) synth = (proto == vm->map_proto) ? SYNTH_SHAPE_MAP : (proto < 0x3fffff00u ? (0xc0000000u | proto) : 0u);
    } else if (kind == CELL_SET) {
        uint32_t proto, props;
        memcpy(&proto, obj + 8, 4);
        memcpy(&props, obj + 16, 4);
        if (props == 0u && proto != 0u) synth = (proto == vm->set_proto) ? SYNTH_SHAPE_SET : (proto < 0x3fffff00u ? (0xc0000001u | proto) : 0u);
    } else if (kind == CELL_REGEXP) {
        uint32_t proto, props;
        memcpy(&proto, obj + 8, 4);
        memcpy(&props, obj + 24, 4);
        if (props == 0u && proto == vm->regexp_proto) synth = SYNTH_SHAPE_REGEXP;
    } else if (kind == CELL_PROMISE) {
        uint32_t proto, props;
        memcpy(&proto, obj + 8, 4);
        memcpy(&props, obj + 20, 4);
        if (props == 0u && proto == vm->promise_proto) synth = SYNTH_SHAPE_PROMISE;
    } else if (kind == CELL_WEAKMAP) {
        uint32_t proto, props;
        memcpy(&proto, obj + 8, 4);
        memcpy(&props, obj + 16, 4);
        if (props == 0u && proto == vm->weakmap_proto) synth = SYNTH_SHAPE_WEAKMAP;
    } else if (kind == CELL_TYPED_ARRAY && (meta & (FLAG_TA_AUTO_LEN | FLAG_TA_CUSTOM_PROTO)) == 0u) {
        uint32_t ab_off, props;
        memcpy(&ab_off, obj + 8, 4);
        memcpy(&props, obj + 32, 4);
        if (ab_off != 0u && props == 0u) {
            const uint8_t *ab = cage + ab_off;
            uint32_t ab_meta, ab_h;
            memcpy(&ab_meta, ab, 4);
            memcpy(&ab_h, ab + 16, 4);
            const uint8_t *_ep; uint32_t _el;
            if ((ab_meta & 0xffu) == CELL_ARRAY_BUFFER && (ab_meta & FLAG_AB_RESIZABLE) == 0u
                && ept_resolve_buffer_ro(vm, ab_h, &_ep, &_el)) {
                synth = SYNTH_SHAPE_TYPED_ARRAY;
            }
        }
    } else if (kind == CELL_NATIVE_FN || kind == CELL_CLOSURE) {
        uint32_t proto, props;
        memcpy(&proto, obj + 8, 4);
        memcpy(&props, obj + 16, 4);
        if (props != 0u) {
            if (inline_pic_get_own_props(cage, props, pic, out_callee)) return 1;
            if (proto == vm->function_proto) {
                uint32_t psh; memcpy(&psh, cage + props + 4, 4);
                if (psh < 0x40000000u) synth = psh | 0x40000000u;
            }
        } else if (proto == vm->function_proto) synth = SYNTH_SHAPE_FUNCTION;
    }
    return synth ? inline_pic_get_proto_synth(vm, cage, synth, pic, out_callee) : 0;
}

int ibex_call_dataview_fast_ool(
    const VmState *vm,
    const uint8_t *cage,
    uint32_t bid,
    uint64_t slow_this,
    const uint64_t *slow_args,
    uint32_t slow_argc,
    uint64_t *out_res
) {
    return ibex_try_call_dataview_fast(vm, cage, bid, slow_this, slow_args, slow_argc, out_res);
}

/* Pure-C wrapper for `OP_DEFINE_OWN` called from `crates/ibex-ssa` (`LLP 0032.000` §2.2). */
void ibex_jit_define_own(VmState *vm, uint64_t obj, uint64_t key, uint64_t val, uint32_t flags) {
    uint8_t *cage = vm->cage_base;
    if (__builtin_expect(flags == 0x1cu
        && ibex_try_create_data_prop_fast(vm, cage, obj, key, val), 1)) {
        return;
    }
    ibex_slow_define_own(vm, obj, key, val, flags);
}

int ibex_call_cap_fast_ool(
    VmState *vm,
    const uint8_t *nf,
    uint64_t nhdr,
    const uint64_t *args,
    uint32_t argc,
    uint64_t *out_res
) {
    return ibex_try_call_cap_fast(vm, nf, nhdr, args, argc, out_res);
}
