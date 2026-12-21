/*
 * Wave 25d C fast-path helpers (`dispatch_fast_w26.c`):
 *   1. `ibex_try_coll_iter_create_fast`: leaf 5-arg zero-spill Map/Set/Array iterator creation
 *      (`BID_MAP_KEYS/VALUES/ENTRIES`, `BID_SET_VALUES`, `BID_ARRAY_VALUES`), bypassing
 *      `ibex_try_call_coll_fast`'s `0xf8`-byte stack frame (MiniSearch `createPath`/`fuzzySearch`).
 *   2. `ibex_try_string_at_fast`: pure-C `String.prototype.at(i)` (`BID_STRING_AT = 295`)
 *      with single-byte ASCII cache + 1-char UTF-16/Latin-1 nursery alloc.
 *   3. `ibex_try_fn_call_fast`: zero-copy `Function.prototype.call` / `apply` / `Reflect.apply`
 *      for both `CELL_CLOSURE` (unpacking apply arrays straight into `new_regs`, zero 128B stack
 *      buffer!) and `CELL_NATIVE_FN` (including chained `.call`/`.apply`, `Array.prototype.at`,
 *      `String.prototype.at`, `String.fromCharCode`).
 *   4. `ibex_try_coll_lookup_fast`: lean leaf-like helper for `Map.get/has` and `Set.has`
 *      (split out of `ibex_try_call_coll_fast`'s `0xf8`-byte frame).
 */

#include "dispatch_abi.h"
#include "dispatch_fast_inline.h"
#include <string.h>
#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
#include "ibex_isa_gen.h"
#endif

extern int ibex_try_apply_from_char_code_fast(VmState *vm, uint8_t *cage, uint64_t target, uint64_t arr_v, uint64_t *out_res);
extern int ibex_try_call_coll_obj_fast(VmState *vm, uint8_t *cage, uint32_t bid, uint64_t slow_this, const uint64_t *slow_args, uint32_t slow_argc, uint64_t *out_res);
__attribute__((noinline)) int ibex_try_fn_call_fast(
    VmState *vm, uint8_t *cage, CallFrame *fp, uint64_t *regs, Pic4 *ics,
    const uint8_t *ret_ip, uint8_t dst, uint64_t target,
    const uint64_t *call_args, uint32_t call_argc, int is_apply,
    CallFrame **out_nxt, const uint8_t **out_code, uint64_t *out_native_res
);

int ibex_try_coll_iter_create_fast(
    VmState *vm,
    uint8_t *cage,
    uint32_t bid,
    uint64_t slow_this,
    uint64_t *out_res
) {
    if (__builtin_expect(vm->gc_stress != 0u
        || vm->iter_obj_shape == 0u
        || (slow_this & PTAG_MASK) != PTAG_OBJECT
        || vm->nursery_end < vm->nursery_ptr
        || (vm->nursery_end - vm->nursery_ptr) < 32u, 0)) {
        return 0;
    }
    uint32_t toff = (uint32_t)slow_this;
    uint8_t *tgt = cage + toff;
    uint32_t tmeta; memcpy(&tmeta, tgt, 4);
    uint32_t tk = tmeta & 0xffu;
    uint32_t ikind = 255u, iproto = 0u, s3 = STAG_SMI;
    if (bid == BID_ARRAY_VALUES && tk == CELL_ARRAY) {
        ikind = 0u; iproto = vm->iter_protos[0];
    } else if (toff >= 65536u
        && ((tk == CELL_MAP && (bid == BID_MAP_KEYS || bid == BID_MAP_VALUES || bid == BID_MAP_ENTRIES))
            || (tk == CELL_SET && bid == BID_SET_VALUES))) {
        /* @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — slot 3 pins the entries cell the cursor indexes */
        uint32_t ent_off; memcpy(&ent_off, tgt + OFF_COLL_ENTRIES, 4);
        if (ent_off == 0u) return 0;
        if (bid == BID_MAP_KEYS) { ikind = 4u; iproto = vm->iter_protos[1]; }
        else if (bid == BID_MAP_VALUES) { ikind = 5u; iproto = vm->iter_protos[1]; }
        else if (bid == BID_MAP_ENTRIES) { ikind = 6u; iproto = vm->iter_protos[1]; }
        else { ikind = 7u; iproto = vm->iter_protos[2]; }
        if (iproto == 0u) return 0;
        s3 = ent_off | STAG_CELL;
        tmeta |= FLAG_COLL_HAS_ITER;
        memcpy(tgt, &tmeta, 4);
    }
    if (__builtin_expect(ikind == 255u || iproto == 0u, 0)) return 0;
    uint32_t off = vm->nursery_ptr;
    vm->nursery_ptr = off + 32u;
    uint8_t *io = cage + off;
    uint64_t w0 = (uint64_t)(CELL_OBJECT | (4u << 16)) | ((uint64_t)vm->iter_obj_shape << 32);
    uint64_t w1 = ((uint64_t)iproto) << 32;
    uint32_t s0 = toff, s1 = STAG_SMI;
    uint32_t s2 = (ikind << 3) | STAG_SMI;
    uint64_t w2 = (uint64_t)s0 | ((uint64_t)s1 << 32);
    uint64_t w3 = (uint64_t)s2 | ((uint64_t)s3 << 32);
    memcpy(io, &w0, 8);
    memcpy(io + 8, &w1, 8);
    memcpy(io + 16, &w2, 8);
    memcpy(io + 24, &w3, 8);
    *out_res = PTAG_OBJECT | (uint64_t)off;
    return 1;
}

#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
/* @ref LLP 0032.004#2.2 — NULL retries the call. After allocation,
 * resume at the first unhandled instruction so keys() runs only once.
 * The fresh object fails IsFastArray. A clean epoch proves that opening
 * it returns the same object. */
const uint8_t *ibex_open_map_keys(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *ip, uint64_t map
) {
    uint8_t dst = ip[1];
    if (!ibex_try_coll_iter_create_fast(vm, cage, BID_MAP_KEYS, map, regs + dst)) return NULL;
    const uint8_t *test = ip + OP_LENGTHS[*ip];
    if (*test != OP_CALL_BUILTIN || rd_u16(test + 2) != BID_IS_FAST_ARRAY ||
        test[4] != dst || test[5] != 1u || test[1] == dst) return test;
    const uint8_t *branch = test + OP_LEN_CALL_BUILTIN;
    if (*branch != OP_JFALSE8 || branch[1] != test[1] || (int8_t)branch[2] <= 0) return test;
    const uint8_t *open = branch + branch[2];
    if (*open != OP_ITER_OPEN || open[2] != dst ||
        vm->iter_proto_clean_epoch != vm->proto_epoch || !vm->proto_epoch) return test;
    regs[test[1]] = ETAG_FALSE;
    regs[open[1]] = regs[dst];

    /* The next property read may have its own getter, independent of
     * Symbol.iterator. Only consume a live data slot on this prototype. */
    const uint8_t *get = open + OP_LEN_ITER_OPEN;
    if (*get != OP_GET_BY_ID8 || get[2] != open[1]) return get;
    const PicEntry *entry = ics[get[4]].entries;
    if (entry->shape_id != vm->iter_obj_shape || entry->aux_u32 != vm->iter_protos[1] ||
        entry->kind_epoch != ((vm->proto_epoch << 8) | PIC_PROTO_INLINE)) return get;
    const uint8_t *proto = cage + entry->aux_u32;
    uint32_t meta, sv;
    memcpy(&meta, proto, 4);
    if (entry->slot >= (meta >> 16)) return get;
    memcpy(&sv, proto + OFF_OBJ_SLOTS + entry->slot * 4u, 4);
    if ((sv & STAG_MASK) != STAG_OBJECT || !sv) return get;
    regs[get[1]] = PTAG_OBJECT | (uint64_t)sv;
    return get + OP_LEN_GET_BY_ID8;
}
#endif

int ibex_try_string_at_fast(
    VmState *vm,
    uint8_t *cage,
    uint64_t slow_this,
    const uint64_t *slow_args,
    uint32_t slow_argc,
    uint64_t *out_res
) {
    if (__builtin_expect((slow_this & PTAG_MASK) != PTAG_STRING, 0)) return 0;
    int64_t rel = 0;
    if (slow_argc >= 1u && slow_args[0] != ETAG_UNDEFINED) {
        if (__builtin_expect(slow_args[0] >= FIRST_TAG_BITS, 0)) return 0;
        double d = u64_to_f64(slow_args[0]);
        if (d != d || d == 0.0) {
            rel = 0;
        } else if (d >= -2147483648.0 && d <= 2147483647.0) {
            rel = (int64_t)(int32_t)d;
        } else {
            return 0;
        }
    }
    const uint8_t *sc = cage + (uint32_t)slow_this;
    uint32_t smeta; memcpy(&smeta, sc, 4);
    const uint8_t *sdata;
    uint32_t slen, sbytes;
    if (__builtin_expect(!str_raw_view(vm, cage, sc, smeta, &sdata, &slen, &sbytes), 0)) return 0;
    int64_t k = (rel >= 0) ? rel : ((int64_t)slen + rel);
    if (k < 0 || k >= (int64_t)slen) {
        *out_res = ETAG_UNDEFINED;
        return 1;
    }
    uint32_t idx = (uint32_t)k;
    uint16_t cu = (smeta & FLAG_TWO_BYTE)
        ? (uint16_t)(sdata[(size_t)idx * 2u] | ((uint16_t)sdata[(size_t)idx * 2u + 1u] << 8))
        : (uint16_t)sdata[idx];
    if (__builtin_expect(cu < 128u && vm->ascii_chars[cu] != 0u, 1)) {
        *out_res = PTAG_STRING | (uint64_t)vm->ascii_chars[cu];
        return 1;
    }
    if (vm->gc_stress != 0u || vm->nursery_end < vm->nursery_ptr
        || (vm->nursery_end - vm->nursery_ptr) < 24u) {
        return 0;
    }
    uint32_t off = vm->nursery_ptr;
    vm->nursery_ptr = off + 24u;
    uint8_t *ns = cage + off;
    if (cu <= 0xffu) {
        uint64_t w0 = (uint64_t)CELL_STRING_INLINE | (1ull << 32);
        uint64_t w1 = 1ull << 32, w2 = (uint64_t)(uint8_t)cu;
        memcpy(ns, &w0, 8); memcpy(ns + 8, &w1, 8); memcpy(ns + 16, &w2, 8);
    } else {
        uint64_t w0 = (uint64_t)(CELL_STRING_INLINE | FLAG_TWO_BYTE) | (1ull << 32);
        uint64_t w1 = 2ull << 32, w2 = (uint64_t)cu;
        memcpy(ns, &w0, 8); memcpy(ns + 8, &w1, 8); memcpy(ns + 16, &w2, 8);
    }
    *out_res = PTAG_STRING | (uint64_t)off;
    return 1;
}

/* Cold helper for `CELL_NATIVE_FN` targets of `.call`/`.apply`/`Reflect.apply` so the hot
 * `CELL_CLOSURE` path in `ibex_try_fn_call_fast` has zero 128-byte `apply_buf[16]` stack frame! */
static __attribute__((noinline)) int ibex_fn_call_native_target(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    uint64_t *regs,
    Pic4 *ics,
    const uint8_t *ret_ip,
    uint8_t dst,
    uint64_t target,
    uint32_t tbid,
    uint64_t new_this,
    const uint64_t *call_args,
    uint32_t call_argc,
    int is_apply,
    CallFrame **out_nxt,
    const uint8_t **out_code,
    uint64_t *out_native_res
) {
    uint64_t apply_buf[16];
    const uint64_t *new_args = NULL;
    uint32_t new_argc = 0u;
    if (!is_apply) {
        new_args = call_argc >= 1u ? (call_args + 1) : NULL;
        new_argc = call_argc >= 1u ? (call_argc - 1u) : 0u;
    } else if (call_argc >= 2u && call_args[1] != ETAG_UNDEFINED && call_args[1] != ETAG_NULL) {
        if ((call_args[1] & PTAG_MASK) != PTAG_OBJECT) return 0;
        const uint8_t *arr = cage + (uint32_t)call_args[1];
        uint64_t ahdr; memcpy(&ahdr, arr, 8);
        uint32_t ameta = (uint32_t)ahdr, alen = (uint32_t)(ahdr >> 32);
        if ((ameta & 0xffu) == CELL_ARRAY) {
            uint32_t aproto, st_off, aprops;
            memcpy(&aproto, arr + 8, 4); memcpy(&st_off, arr + 12, 4); memcpy(&aprops, arr + 16, 4);
            if (aprops != 0u || (ameta & FLAG_ARRAY_HAS_INDEX_PROPS) != 0u || aproto != vm->array_proto) return 0;
            if (alen > 16u) {
                if (!can_charge_native_apply(vm, alen) ||
                    !ibex_try_apply_from_char_code_fast(vm, cage, target, call_args[1], out_native_res)) return 0;
                charge_native_apply(vm, alen);
                return 2;
            }
            if (alen > 0u) {
                if (st_off == 0u) return 0;
                const uint8_t *st = cage + st_off;
                uint32_t slen; memcpy(&slen, st + 8, 4);
                uint16_t ek = (uint16_t)(ameta >> 16);
                if (ek == 0u) {
                    if (alen > slen) return 0;
                    const double *dp = (const double *)(st + 16);
                    for (uint32_t _i = 0u; _i < alen; _i++) apply_buf[_i] = f64_to_u64(dp[_i]);
                } else if (ek == 1u || ek == 2u) {
                    const uint32_t *sp = (const uint32_t *)(st + 16);
                    for (uint32_t _i = 0u; _i < alen; _i++) {
                        uint32_t sv = (_i < slen) ? sp[_i] : SV_EMPTY;
                        if (sv == SV_EMPTY) {
                            if (ek == 1u || vm->array_push_clean_epoch != vm->proto_epoch) return 0;
                            apply_buf[_i] = ETAG_UNDEFINED;
                        } else {
                            apply_buf[_i] = unpack_sv(cage, sv);
                        }
                    }
                } else return 0;
                new_args = apply_buf;
                new_argc = alen;
            }
        } else if ((ameta & 0xffu) == CELL_OBJECT && (ameta & FLAG_OBJ_NON_CONFIG) != 0u) {
            uint32_t aicap = ameta >> 16;
            if (alen == 0u || aicap < 4u || aicap > 20u || vm->args_shapes[aicap - 4u] != alen) return 0;
            uint32_t ak_found = aicap - 4u;
            const uint32_t *sp = (const uint32_t *)(arr + 16);
            if (sp[ak_found] != ((ak_found << 3) | STAG_SMI)) return 0;
            for (uint32_t _i = 0u; _i < ak_found; _i++) apply_buf[_i] = unpack_sv(cage, sp[_i]);
            new_args = apply_buf;
            new_argc = ak_found;
        } else return 0;
    }
    // Let Rust own both charges for an apply that itself forwards a call.
    if (is_apply && (tbid == BID_FUNCTION_CALL || tbid == BID_FUNCTION_APPLY ||
                     tbid == BID_REFLECT_APPLY || !can_charge_native_apply(vm, new_argc))) return 0;
    if ((tbid == BID_FUNCTION_CALL || tbid == BID_FUNCTION_APPLY) && (new_this & PTAG_MASK) == PTAG_OBJECT) {
        return ibex_try_fn_call_fast(vm, cage, fp, regs, ics, ret_ip, dst, new_this, new_args, new_argc, tbid == BID_FUNCTION_APPLY, out_nxt, out_code, out_native_res);
    }
    if (ibex_try_call_native_fast(vm, cage, tbid, new_this, new_args, new_argc, out_native_res)) {
        if (is_apply) charge_native_apply(vm, new_argc);
        return 2;
    }
    return 0;
}

/* Exposed for `dispatch.c` and `ibex_aot_call_native_or_hof` so interpreter & AOT share
 * zero-copy `Function.prototype.call` / `apply` / `Reflect.apply` forwarding. */
__attribute__((noinline)) int ibex_try_fn_call_fast(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    uint64_t *regs,
    Pic4 *ics,
    const uint8_t *ret_ip,
    uint8_t dst,
    uint64_t target,
    const uint64_t *call_args,
    uint32_t call_argc,
    int is_apply,
    CallFrame **out_nxt,
    const uint8_t **out_code,
    uint64_t *out_native_res
) {
    uint64_t new_this = call_argc >= 1u ? call_args[0] : ETAG_UNDEFINED;
    const uint8_t *tc = cage + (uint32_t)target;
    uint64_t thdr; memcpy(&thdr, tc, 8);
    uint8_t tk = (uint8_t)thdr;
    if (__builtin_expect(tk != CELL_CLOSURE, 0)) {
        if (tk == CELL_NATIVE_FN) {
            return ibex_fn_call_native_target(
                vm, cage, fp, regs, ics, ret_ip, dst, target, (uint32_t)(thdr >> 32),
                new_this, call_args, call_argc, is_apply, out_nxt, out_code, out_native_res
            );
        }
        return 0;
    }
    uint32_t tmod; memcpy(&tmod, tc + 20, 4);
    if (__builtin_expect(tmod != vm->cur_module_id, 0)) return 0;
    uint32_t fn_id = (uint32_t)(thdr >> 32);
    if (__builtin_expect(fn_id >= vm->num_funcs, 0)) return 0;
    FuncExecMeta *fm = &vm->funcs[fn_id];
    if (__builtin_expect((fm->flags & FUNC_FLAG_CLASS_CTOR) != 0u || fm->code == NULL, 0)) return 0;
    CallFrame *nxt = fp + 1;
    uint64_t *new_regs = regs + fp->num_regs;
    uint16_t nregs = fm->num_regs;
    uint32_t new_argc = 0u;
    uint16_t fregs = nregs;
    if (!is_apply) {
        new_argc = (call_argc >= 1u) ? (call_argc - 1u) : 0u;
        if (new_argc > (uint32_t)nregs) fregs = (uint16_t)new_argc;
        if (__builtin_expect(nxt >= vm->frames_end || (size_t)(vm->reg_stack_end - new_regs) < (size_t)fregs, 0)) return 0;
        for (uint32_t _i = 0u; _i < new_argc; _i++) new_regs[_i] = call_args[1u + _i];
    } else if (call_argc >= 2u && call_args[1] != ETAG_UNDEFINED && call_args[1] != ETAG_NULL) {
        if (__builtin_expect((call_args[1] & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
        const uint8_t *arr = cage + (uint32_t)call_args[1];
        uint64_t ahdr; memcpy(&ahdr, arr, 8);
        uint32_t ameta = (uint32_t)ahdr, alen = (uint32_t)(ahdr >> 32);
        if (__builtin_expect((ameta & 0xffu) == CELL_ARRAY, 1)) {
            uint32_t aproto, st_off, aprops;
            memcpy(&aproto, arr + 8, 4); memcpy(&st_off, arr + 12, 4); memcpy(&aprops, arr + 16, 4);
            if (__builtin_expect(aprops != 0u || (ameta & FLAG_ARRAY_HAS_INDEX_PROPS) != 0u
                || aproto != vm->array_proto || alen > 16u, 0)) return 0;
            if (alen > (uint32_t)nregs) fregs = (uint16_t)alen;
            if (__builtin_expect(nxt >= vm->frames_end || (size_t)(vm->reg_stack_end - new_regs) < (size_t)fregs, 0)) return 0;
            if (alen > 0u) {
                if (__builtin_expect(st_off == 0u, 0)) return 0;
                const uint8_t *st = cage + st_off;
                uint32_t slen; memcpy(&slen, st + 8, 4);
                uint16_t ek = (uint16_t)(ameta >> 16);
                if (__builtin_expect(ek == 1u && alen <= slen, 1)) {
                    const uint32_t *sp = (const uint32_t *)(st + 16);
                    for (uint32_t _i = 0u; _i < alen; _i++) {
                        uint32_t sv = sp[_i];
                        if (__builtin_expect(sv == SV_EMPTY, 0)) return 0;
                        new_regs[_i] = unpack_sv(cage, sv);
                    }
                } else if (ek == 0u && alen <= slen) {
                    const double *dp = (const double *)(st + 16);
                    for (uint32_t _i = 0u; _i < alen; _i++) new_regs[_i] = f64_to_u64(dp[_i]);
                } else if (ek == 2u) {
                    const uint32_t *sp = (const uint32_t *)(st + 16);
                    for (uint32_t _i = 0u; _i < alen; _i++) {
                        uint32_t sv = (_i < slen) ? sp[_i] : SV_EMPTY;
                        if (sv == SV_EMPTY) {
                            if (vm->array_push_clean_epoch != vm->proto_epoch) return 0;
                            new_regs[_i] = ETAG_UNDEFINED;
                        } else {
                            new_regs[_i] = unpack_sv(cage, sv);
                        }
                    }
                } else {
                    return 0;
                }
            }
            new_argc = alen;
        } else if ((ameta & 0xffu) == CELL_OBJECT && (ameta & FLAG_OBJ_NON_CONFIG) != 0u) {
            uint32_t aicap = ameta >> 16;
            if (alen == 0u || aicap < 4u || aicap > 20u || vm->args_shapes[aicap - 4u] != alen) return 0;
            uint32_t ak_found = aicap - 4u;
            const uint32_t *sp = (const uint32_t *)(arr + 16);
            if (sp[ak_found] != ((ak_found << 3) | STAG_SMI)) return 0;
            if (ak_found > (uint32_t)nregs) fregs = (uint16_t)ak_found;
            if (nxt >= vm->frames_end || (size_t)(vm->reg_stack_end - new_regs) < (size_t)fregs) return 0;
            for (uint32_t _i = 0u; _i < ak_found; _i++) new_regs[_i] = unpack_sv(cage, sp[_i]);
            new_argc = ak_found;
        } else {
            return 0;
        }
    } else {
        if (__builtin_expect(nxt >= vm->frames_end || (size_t)(vm->reg_stack_end - new_regs) < (size_t)nregs, 0)) return 0;
    }
    if (new_argc < nregs) fill_undef_regs(new_regs, new_argc, nregs);
    nxt->saved_ip = ret_ip; nxt->saved_regs = regs; nxt->saved_ics = ics;
    nxt->regs = new_regs; nxt->closure = target; nxt->this_val = new_this;
    uint64_t fmeta = (uint64_t)fn_id | ((uint64_t)fregs << 32) | ((uint64_t)dst << 48);
    memcpy(&nxt->fn_id, &fmeta, 8); nxt->argc = new_argc; nxt->mod_id = tmod;
    *out_nxt = nxt; *out_code = fm->code;
    return 1;
}

/* @ref LLP 0032.004#2.2 — SameValueZero for a numeric search key.
 * Small integers cannot be NaN. Only a boxed double needs the NaN test. */
IBEX_ALWAYS_INLINE int coll_number_eq(const uint8_t *cage, uint32_t sv, double key) {
    if ((sv & STAG_MASK) == STAG_SMI) return (double)((int32_t)sv >> 3) == key;
    if ((sv & STAG_MASK) != STAG_BOXED_DOUBLE) return 0;
    double d = u64_to_f64(unpack_sv(cage, sv));
    return key == d || (key != key && d != d);
}

/* @ref LLP 0032.004#2.2 — both callers already checked the backing store
 * and tried the dense ordinal. Continue with the same SameValueZero search. */
IBEX_ALWAYS_INLINE int coll_probe_number(
    const uint8_t *cage, uint64_t kv, uint32_t bid, uint32_t ht_off,
    const uint32_t *eslots, uint32_t elen, uint32_t stride, uint64_t *out_res
) {
    double kd = u64_to_f64(kv);
    if (ht_off != 0u) {
        uint64_t bits = kd == 0.0 ? 0ull : (kd != kd ? CANONICAL_NAN_BITS : kv);
        uint32_t kh = (uint32_t)(bits ^ (bits >> 32));
        kh ^= kh >> 16; kh *= 0x7feb352du; kh ^= kh >> 15; kh *= 0x846ca68bu; kh ^= kh >> 16;
        const uint8_t *ht = cage + ht_off;
        uint32_t ht_cap, hcap;
        memcpy(&ht_cap, ht + OFF_HDR_EXTRA, 4);
        memcpy(&hcap, ht + OFF_SVA_LEN, 4);
        if (!hcap || (hcap & (hcap - 1u)) || hcap > ht_cap) return 0;
        const uint32_t *buckets = (const uint32_t *)(ht + OFF_SVA_SLOTS);
        uint32_t mask = hcap - 1u, pos = kh & mask;
        for (uint32_t probe = 0u; probe < hcap; probe++) {
            uint32_t b = buckets[pos];
            if (b == SV_EMPTY) break;
            if (b != 0xfffffffcu) {
                uint32_t i = b >> 3;
                if (i + stride <= elen && (stride == 1u || !(i & 1u)) &&
                    coll_number_eq(cage, eslots[i], kd)) {
                    *out_res = bid == BID_MAP_GET ? unpack_sv(cage, eslots[i + 1u]) : ETAG_TRUE;
                    return 1;
                }
            }
            pos = (pos + 1u) & mask;
        }
    } else {
        if (elen > 16u) return 0;
        for (uint32_t i = 0u; i + stride <= elen; i += stride) {
            if (coll_number_eq(cage, eslots[i], kd)) {
                *out_res = bid == BID_MAP_GET ? unpack_sv(cage, eslots[i + 1u]) : ETAG_TRUE;
                return 1;
            }
        }
    }
    *out_res = bid == BID_MAP_GET ? ETAG_UNDEFINED : ETAG_FALSE;
    return 1;
}

/* Lean 6-arg fast-path lookup for `Map.get(211)` / `Map.has(213)` / `Set.has(222)`.
 * Passing `(bid << 16) | slow_argc` packs 7 logical args into 6 register args so
 * `ibex_try_call_native_fast` emits a zero-frame tail-call `jmp` (zero stack arg)! */
int ibex_try_coll_lookup_fast(
    VmState *vm,
    uint8_t *cage,
    uint64_t slow_this,
    const uint64_t *slow_args,
    uint32_t bid_argc,
    uint64_t *out_res
) {
    uint32_t bid = bid_argc >> 16;
    uint32_t slow_argc = bid_argc & 0xffffu;
    if (__builtin_expect(slow_argc == 0u || (slow_this & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    uint64_t kv = slow_args[0];
    if (__builtin_expect((kv & PTAG_MASK) == PTAG_OBJECT, 0)) {
        return ibex_try_call_coll_obj_fast(vm, cage, bid, slow_this, slow_args, slow_argc, out_res);
    }
    const uint8_t *col = cage + (uint32_t)slow_this;
    uint64_t chdr; memcpy(&chdr, col, 8);
    uint32_t cmeta = (uint32_t)chdr;
    uint32_t expected_kind = (bid == BID_SET_HAS) ? CELL_SET : CELL_MAP;
    if (__builtin_expect((cmeta & 0xffu) != expected_kind || (cmeta >> 16) != 0u, 0)) return 0;
    uint32_t clive = (uint32_t)(chdr >> 32);
    if (clive == 0u) {
        *out_res = (bid == BID_MAP_GET) ? ETAG_UNDEFINED : ETAG_FALSE;
        return 1;
    }
    uint32_t ent_off, ht_off, cpad;
    memcpy(&ent_off, col + OFF_COLL_ENTRIES, 4);
    memcpy(&ht_off, col + OFF_COLL_HT, 4);
    memcpy(&cpad, col + OFF_COLL_PAD, 4);
    if (__builtin_expect((cpad != 0u && cpad != vm->obj_hash_epoch) || ent_off == 0u, 0)) return 0;
    const uint8_t *ent = cage + ent_off;
    uint32_t ecap, elen; memcpy(&ecap, ent + OFF_HDR_EXTRA, 4); memcpy(&elen, ent + OFF_SVA_LEN, 4);
    if (__builtin_expect(elen > ecap, 0)) return 0;
    const uint32_t *eslots = (const uint32_t *)(ent + OFF_SVA_SLOTS);
    uint32_t stride = (bid == BID_SET_HAS) ? 1u : 2u;
    if (__builtin_expect((kv & PTAG_MASK) == PTAG_STRING, 1)) {
        /* Keep the packed identity check in the probe loop even when
         * the compiler outlines the string contents comparison. */
        uint32_t koff = (uint32_t)kv;
        uint8_t *ks = cage + koff;
        uint32_t kmeta; memcpy(&kmeta, ks, 4);
        const uint8_t *kd; uint32_t klen, kb;
        if (__builtin_expect((kmeta & FLAG_TWO_BYTE) != 0u || !str_raw_view(vm, cage, ks, kmeta, &kd, &klen, &kb) || klen > 1024u, 0)) return 0;
        if (ht_off != 0u) {
            uint32_t khash; memcpy(&khash, ks + OFF_STR_INLINE_HASH, 4);
            if (__builtin_expect(khash == 0u, 0)) {
                uint32_t h = 0x811c9dc5u;
                for (uint32_t _i = 0u; _i < klen; _i++) { h ^= (uint32_t)kd[_i]; h *= 0x01000193u; }
                khash = h;
                if ((kmeta & 0xffu) == CELL_STRING_INLINE && (kmeta & FLAG_COW) == 0u && koff >= vm->nursery_start) {
                    memcpy(ks + OFF_STR_INLINE_HASH, &khash, 4);
                }
            }
            const uint8_t *ht = cage + ht_off;
            uint32_t ht_cap, hcap; memcpy(&ht_cap, ht + OFF_HDR_EXTRA, 4); memcpy(&hcap, ht + OFF_SVA_LEN, 4);
            if (__builtin_expect(hcap > 0u && (hcap & (hcap - 1u)) == 0u && hcap <= ht_cap, 1)) {
                const uint32_t *buckets = (const uint32_t *)(ht + OFF_SVA_SLOTS);
                uint32_t mask = hcap - 1u, pos = khash & mask;
                int fallback = 0;
                for (uint32_t _p = 0u; _p < hcap; _p++) {
                    uint32_t b = buckets[pos];
                    if (b == SV_EMPTY) {
                        *out_res = (bid == BID_MAP_GET) ? ETAG_UNDEFINED : ETAG_FALSE;
                        return 1;
                    }
                    if (b != 0xfffffffcu) {
                        uint32_t eidx = (uint32_t)((int32_t)b >> 3);
                        uint32_t e_ok = (bid == BID_MAP_GET) ? (eidx + 1u < elen) : (eidx < elen);
                        if (e_ok) {
                            uint32_t sv = eslots[eidx];
                            int eq = sv == (koff | STAG_STRING) ||
                                str_key_eq_1b(vm, cage, sv, koff, kd, klen, &fallback);
                            if (fallback) break;
                            if (eq) {
                                *out_res = (bid == BID_MAP_GET) ? unpack_sv(cage, eslots[eidx + 1u]) : ETAG_TRUE;
                                return 1;
                            }
                        }
                    }
                    pos = (pos + 1u) & mask;
                }
                if (!fallback) {
                    *out_res = (bid == BID_MAP_GET) ? ETAG_UNDEFINED : ETAG_FALSE;
                    return 1;
                }
            }
        } else if (elen <= 16u) {
            int fallback = 0;
            for (uint32_t _i = 0u; _i + stride <= elen; _i += stride) {
                uint32_t sv = eslots[_i];
                int eq = sv == (koff | STAG_STRING) ||
                    str_key_eq_1b(vm, cage, sv, koff, kd, klen, &fallback);
                if (fallback) break;
                if (eq) {
                    *out_res = (bid == BID_MAP_GET) ? unpack_sv(cage, eslots[_i + 1u]) : ETAG_TRUE;
                    return 1;
                }
            }
            if (!fallback) {
                *out_res = (bid == BID_MAP_GET) ? ETAG_UNDEFINED : ETAG_FALSE;
                return 1;
            }
        }
        return 0;
    }
    if (kv < FIRST_TAG_BITS) {
        double kd = u64_to_f64(kv);
        /* @ref LLP 0032.004#2.2 — dense integer IDs often match insertion order. Verify the actual key
         * before trusting the index, including after deletion and reinsertion. */
        if (kd >= 0.0 && kd < 268435456.0) {
            uint32_t id = (uint32_t)kd;
            uint32_t pos = id * stride;
            if ((double)id == kd && pos + stride <= elen &&
                eslots[pos] == ((id << 3) | STAG_SMI)) {
                *out_res = (bid == BID_MAP_GET) ? unpack_sv(cage, eslots[pos + 1u]) : ETAG_TRUE;
                return 1;
            }
        }
        return coll_probe_number(cage, kv, bid, ht_off, eslots, elen, stride, out_res);
    }
    return 0;
}

#if defined(IBEX_JIT) || defined(__aarch64__)
#include "dispatch_map_lookup.h"

int ibex_probe_map_number(
    uint8_t *cage, uint64_t key, uint32_t bid, const uint8_t *map,
    const uint32_t *sl, uint32_t len, uint64_t *out_res
) {
    uint32_t ht;
    memcpy(&ht, map + OFF_COLL_HT, 4);
    return coll_probe_number(cage, key, bid, ht, sl, len, 2u, out_res);
}
#endif

#ifdef IBEX_JIT
int ibex_jit_coll_lookup(
    VmState *vm,
    uint8_t *cage,
    uint64_t slow_this,
    const uint64_t *slow_args,
    uint32_t bid_argc,
    uint64_t *out_res
) {
    if (bid_argc != ((BID_MAP_GET << 16) | 1u) &&
        bid_argc != ((BID_MAP_HAS << 16) | 1u)) goto slow;
    if ((slow_this & PTAG_MASK) != PTAG_OBJECT) goto slow;
    if (try_map_key(vm, cage, slow_this, slow_args[0], bid_argc >> 16, out_res)) return 1;
slow:
    return ibex_try_coll_lookup_fast(vm, cage, slow_this, slow_args, bid_argc, out_res);
}
#endif

/* Lean 6-arg tail-callable fast path for `Object.prototype.hasOwnProperty(20)` / `Object.hasOwn(19)`. */
int ibex_try_has_own_fast(
    VmState *vm,
    uint8_t *cage,
    uint64_t slow_this,
    const uint64_t *slow_args,
    uint32_t bid_argc,
    uint64_t *out_res
) {
    uint32_t bid = bid_argc >> 16;
    uint32_t slow_argc = bid_argc & 0xffffu;
    uint64_t ov, kv;
    if (bid == BID_OBJECT_PROTO_HAS_OWN) {
        if (__builtin_expect(slow_argc == 0u, 0)) return 0;
        ov = slow_this; kv = slow_args[0];
    } else {
        if (__builtin_expect(slow_argc < 2u, 0)) return 0;
        ov = slow_args[0]; kv = slow_args[1];
    }
    if (__builtin_expect((ov & PTAG_MASK) != PTAG_OBJECT || (kv & PTAG_MASK) != PTAG_STRING, 0)) return 0;
    const uint8_t *o = cage + (uint32_t)ov;
    uint64_t ohdr; memcpy(&ohdr, o, 8);
    uint32_t okind = (uint32_t)ohdr & 0xffu;
    if (__builtin_expect(okind == CELL_OBJECT, 1)) {
        uint32_t sh = (uint32_t)(ohdr >> 32), kp = (uint32_t)kv;
        if (sh == vm->empty_shape_id) { *out_res = ETAG_FALSE; return 1; }
        const ByValEntry *be = inline_by_val_lookup_2way(vm, cage, vm->by_val_get, sh, kp);
        if (__builtin_expect(be != NULL, 1)) {
            uint32_t bk = be->slot_kind >> 24;
            if (bk == PIC_OWN_INLINE || bk == PIC_OWN_GETTER) {
                *out_res = ETAG_TRUE;
                return 1;
            }
            if ((bk == PIC_ABSENT && be->new_shape_id == 0u)
                || bk == PIC_PROTO_INLINE || bk == PIC_PROTO_OVERFLOW || bk == PIC_PROTO_GETTER) {
                *out_res = ETAG_FALSE;
                return 1;
            }
        }
        return 0;
    }
    if (okind == CELL_ARRAY && (((uint32_t)ohdr) & FLAG_ARRAY_HAS_INDEX_PROPS) == 0u) {
        uint32_t idx;
        if (parse_ascii_arr_idx(vm, cage, kv, &idx)) {
            uint32_t alen = (uint32_t)(ohdr >> 32);
            if (idx >= alen) { *out_res = ETAG_FALSE; return 1; }
            uint32_t st_off; memcpy(&st_off, o + 12, 4);
            if (st_off == 0u) { *out_res = ETAG_FALSE; return 1; }
            uint32_t st_len; memcpy(&st_len, cage + st_off + 8, 4);
            if (idx >= st_len) { *out_res = ETAG_FALSE; return 1; }
            if ((((uint32_t)ohdr) >> 16) == 0u) { *out_res = ETAG_TRUE; return 1; }
            uint32_t sv; memcpy(&sv, cage + st_off + 16 + (size_t)idx * 4u, 4);
            *out_res = (sv != SV_EMPTY) ? ETAG_TRUE : ETAG_FALSE;
            return 1;
        }
        const uint8_t *sc = cage + (uint32_t)kv; uint32_t sm; memcpy(&sm, sc, 4);
        const uint8_t *sd; uint32_t sl, sb;
        if ((sm & FLAG_TWO_BYTE) == 0u && str_raw_view(vm, cage, sc, sm, &sd, &sl, &sb) && sl == 6u && memcmp(sd, "length", 6) == 0) {
            *out_res = ETAG_TRUE; return 1;
        }
    }
    return 0;
}

/* Lean 6-arg tail-callable fast path for `String.prototype.startsWith(66)` / `endsWith(67)`
 * supporting both 1-arg and 2-arg `pos`/`endPos` (eliminates Prettier's 64 `startsWith(t, e)` slow calls!). */
int ibex_try_str_starts_ends_with_fast(
    VmState *vm,
    uint8_t *cage,
    uint64_t slow_this,
    const uint64_t *slow_args,
    uint32_t bid_argc,
    uint64_t *out_res
) {
    uint32_t bid = bid_argc >> 16;
    uint32_t slow_argc = bid_argc & 0xffffu;
    if (__builtin_expect((slow_argc != 1u && slow_argc != 2u)
        || (slow_this & PTAG_MASK) != PTAG_STRING
        || (slow_args[0] & PTAG_MASK) != PTAG_STRING, 0)) return 0;
    const uint8_t *sa = cage + (uint32_t)slow_this;
    const uint8_t *sb = cage + (uint32_t)slow_args[0];
    uint32_t ma, mb; memcpy(&ma, sa, 4); memcpy(&mb, sb, 4);
    const uint8_t *da, *db; uint32_t la, lb, ba, bb;
    if (__builtin_expect(((ma | mb) & FLAG_TWO_BYTE) != 0u
        || !str_raw_view(vm, cage, sa, ma, &da, &la, &ba)
        || !str_raw_view(vm, cage, sb, mb, &db, &lb, &bb)
        || lb > 4096u, 0)) return 0;
    if (bid == BID_STRING_STARTS_WITH) {
        uint32_t pos = 0u;
        if (slow_argc == 2u && slow_args[1] != ETAG_UNDEFINED) {
            if (__builtin_expect(slow_args[1] >= FIRST_TAG_BITS, 0)) return 0;
            double d = u64_to_f64(slow_args[1]);
            if (d != d || d <= 0.0) pos = 0u;
            else if (d >= (double)la) pos = la;
            else if (d <= 2147483647.0) pos = (uint32_t)(int32_t)d;
            else return 0;
        }
        uint32_t ok = (lb <= la - pos) && (lb == 0u || memcmp(da + pos, db, lb) == 0);
        *out_res = ETAG_BOOL | (uint64_t)ok;
        return 1;
    }
    uint32_t end = la;
    if (slow_argc == 2u && slow_args[1] != ETAG_UNDEFINED) {
        if (__builtin_expect(slow_args[1] >= FIRST_TAG_BITS, 0)) return 0;
        double d = u64_to_f64(slow_args[1]);
        if (d != d || d <= 0.0) end = 0u;
        else if (d >= (double)la) end = la;
        else if (d <= 2147483647.0) end = (uint32_t)(int32_t)d;
        else return 0;
    }
    uint32_t ok = (lb <= end) && (lb == 0u || memcmp(da + (end - lb), db, lb) == 0);
    *out_res = ETAG_BOOL | (uint64_t)ok;
    return 1;
}

#if defined(IBEX_JIT) || defined(__aarch64__)
/* @ref LLP 0032.003#2.3 — batch the string rejects of a Map.keys() filter.
 * Entry and fallback are at IterNext with the done flag set. A hit advances
 * to the matching arm, all other exits stop before advancing the next key.
 * Cached characters are all strings. Compare their cage offsets during the
 * scan and add the common tag only when publishing the final registers. */
IBEX_ALWAYS_INLINE int cached_ascii_offset(const VmState *vm, const uint8_t *cage,
                                         uint32_t off, uint32_t index, uint32_t *out) {
    const uint8_t *s = cage + off;
    uint64_t header;
    memcpy(&header, s, 8);
    if ((header & (0xff | FLAG_TWO_BYTE)) != CELL_STRING_INLINE || index >= (header >> 32)) return 0;
    uint32_t code = s[OFF_STR_INLINE_DATA + index];
    if (code >= 128u || !vm->ascii_chars[code]) return 0;
    *out = vm->ascii_chars[code];
    return 1;
}

#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
/* @ref LLP 0032.003#2.3 — immediately after a character match, both
 * strings are inline, the key is nonempty and the offset is in range.
 * The scan stops at the last committed key on any failed guard. */
static inline int try_prefix_lookup(
    VmState *vm, uint64_t *regs, const Pic4 *ics, const PrefixLookup *p,
    uint32_t map, uint32_t packed
) {
    const uint8_t src = p->args, key = p->args >> 8, offset = p->args >> 16;
    const uint8_t i = p->args >> 24, limit = p->args >> 32;
    const uint8_t sum = p->args >> 40, x = p->args >> 48, y = p->args >> 56;
    uint8_t *cage = vm->cage_base;
    const uint8_t *s = cage + (uint32_t)regs[src], *k = cage + (uint32_t)regs[key];
    const uint32_t n = rd_u32(s + OFF_HDR_EXTRA), m = rd_u32(k + OFF_HDR_EXTRA);
    uint32_t base = (uint32_t)u64_to_f64(regs[offset]);
    if (regs[p->length] != f64_to_u64((double)n) || regs[offset] >> 63 ||
        n > INT32_MAX || m > n - base || m > vm->fuel_budget_left) return 0;
    uint64_t owner, min;
    if (!inline_pic_get_own_props(cage, vm->global_obj, ics + p->binding, &owner) ||
        (owner & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)owner] != CELL_OBJECT ||
        !inline_pic_get_own_props(cage, (uint32_t)owner, ics + p->member, &min) ||
        (min & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *fn = cage + (uint32_t)min;
    if (*fn != CELL_NATIVE_FN || rd_u32(fn + OFF_HDR_EXTRA) != BID_MATH_MIN ||
        rd_u32(fn + OFF_NF_BOUND_CAP)) return 0;
    const uint32_t epoch = rd_u32(cage + map + OFF_COLL_PAD);
    if (regs[p->map] != (PTAG_OBJECT | map) || (epoch && epoch != vm->obj_hash_epoch) ||
        cached_map_method(vm, cage, ics[p->get].entries, regs[p->map]) != BID_MAP_GET) return 0;

    uint32_t last = 0;
    for (uint32_t j = 1; j < m; ++j) {
        uint8_t c = k[OFF_STR_INLINE_DATA + j];
        if (c >= 128u || c != s[OFF_STR_INLINE_DATA + base + j] || !vm->ascii_chars[c]) return 0;
        last = vm->ascii_chars[c];
    }
    /* A one-character key executes no comparisons. Preserve the global
     * owner and subtraction in that case. The length read overwrites y. */
    regs[x] = last ? PTAG_STRING | last : owner;
    regs[sum] = f64_to_u64((double)(last ? base + m - 1u : n - base));
    regs[y] = regs[p->size] = regs[limit] = regs[i] = f64_to_u64((double)m);
    regs[p->dst] = regs[p->map] = unpack_sv(cage, packed);
    regs[offset] = f64_to_u64((double)(base + m));
    vm->fuel_budget_left -= m - 1u;
    return 1;
}

int ibex_filter_keys(VmState *vm, uint64_t *regs, uint64_t inputs, uint64_t outputs,
                     const Pic4 *ics, const PrefixLookup *lookup) {
#else
int ibex_jit_filter_keys(VmState *vm, uint64_t *regs, uint64_t inputs, uint64_t outputs) {
#endif
    /* Each byte identifies a verified register. The top two input bytes
     * encode the fixed index, output byte five enables the empty-key test. */
    const uint8_t ri = inputs, rn = inputs >> 8, rs = inputs >> 16, rx = inputs >> 24;
    const uint8_t exclude = inputs >> 32, cond = inputs >> 40;
    const uint8_t done = outputs, dst = outputs >> 8, copy = outputs >> 16;
    const uint8_t left = outputs >> 24, right = outputs >> 32, has_skip = outputs >> 40;
    uint8_t *cage = vm->cage_base;
    const uint64_t iv = regs[ri], nv = regs[rn], str = regs[rs], key = regs[rx];
    if (vm->gc_stress || !vm->iter_obj_shape || !vm->proto_epoch ||
        vm->iter_proto_clean_epoch != vm->proto_epoch || vm->fuel_budget_left <= 1u ||
        regs[cond] != ETAG_FALSE || regs[done] != ETAG_TRUE ||
        (iv & PTAG_MASK) != PTAG_OBJECT || (nv & PTAG_MASK) != PTAG_OBJECT ||
        (str & PTAG_MASK) != PTAG_STRING) return 0;
    uint32_t len;
    if (has_skip) {
        uint64_t skip = regs[exclude];
        if ((skip & PTAG_MASK) != PTAG_STRING) return 0;
        memcpy(&len, cage + (uint32_t)skip + OFF_HDR_EXTRA, 4);
        if (len) return 0;
    }
    double d = u64_to_f64(key);
    uint32_t wanted;
    if (!(d >= 0.0 && d <= 2147483647.0) || (double)(uint32_t)d != d ||
        !cached_ascii_offset(vm, cage, (uint32_t)str, (uint32_t)d, &wanted)) return 0;
    uint64_t nhdr, ihdr;
    uint8_t *it = cage + (uint32_t)iv;
    memcpy(&nhdr, cage + (uint32_t)nv, 8);
    memcpy(&ihdr, it, 8);
    if ((uint8_t)nhdr != CELL_NATIVE_FN || (nhdr >> 32) != BID_ITERATOR_NEXT ||
        (uint8_t)ihdr != CELL_OBJECT || (ihdr >> 32) != vm->iter_obj_shape) return 0;
#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
    if (rd_u32(cage + (uint32_t)nv + OFF_NF_BOUND_CAP) ||
        (uint16_t)(ihdr >> 16) < 4u || rd_u32(it + 12) != vm->iter_protos[1]) return 0;
#endif
    /* @ref LLP 0032.004#2.2 — hand clear, exhaustion and long tombstone
     * runs to ibex_try_iter_next_raw with the original cursor intact. */
    uint32_t *sl = (uint32_t *)(it + OFF_OBJ_SLOTS);
    if ((sl[0] & STAG_MASK) != STAG_OBJECT || (sl[1] & STAG_MASK) != STAG_SMI ||
        sl[2] != ((4u << 3) | STAG_SMI)) return 0;
    const uint8_t *map = cage + sl[0];
    if (*map != CELL_MAP) return 0;
    /* @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — a replaced or cleared entries cell is resolved in Rust */
    uint32_t entries;
    memcpy(&entries, map + OFF_COLL_ENTRIES, 4);
    if (!entries || sl[3] != (entries | STAG_CELL)) return 0;
    const uint8_t *ent = cage + entries;
    uint32_t cap;
    memcpy(&cap, ent + OFF_HDR_EXTRA, 4);
    memcpy(&len, ent + OFF_SVA_LEN, 4);
    if (len > cap) return 0;
    const uint32_t *slots = (const uint32_t *)(ent + OFF_SVA_SLOTS);
    const uint32_t start = sl[1] >> 3, end = len >> 1;
    if (start >= end || end > 0x0fffffffu) return 0;
    const uint32_t *limit = slots + end * 2u;
    const uint32_t *cursor = slots + start * 2u;
    uint32_t budget = vm->fuel_budget_left;
    uint32_t value = 0;
    /* Probe successive key slots. Only a completed character read commits
     * the cursor, including any preceding run of at most 64 tombstones. */
    for (const uint32_t *p = cursor; p < limit && budget > 1u; p += 2) {
        uint32_t sv = *p;
        if (__builtin_expect((sv & STAG_MASK) != STAG_STRING, 0)) {
            if (sv != SV_EMPTY || p - cursor >= 2 * 64) break;
            continue;
        }
        uint32_t candidate;
        if (!cached_ascii_offset(vm, cage, sv & ~STAG_MASK, inputs >> 48, &candidate)) break;
        cursor = p + 2;
        value = candidate;
        if (candidate == wanted) break;
        --budget;
    }
    /* Every cached offset is nonzero. No call, write or safepoint separates
     * the final successful probe and this read of the same key. */
    if (!value) return 0;
    uint32_t slot = (uint32_t)(cursor - slots) - 2u;
    sl[1] = (((slot >> 1) + 1u) << 3) | STAG_SMI;
    vm->fuel_budget_left = budget;
    regs[dst] = PTAG_STRING | (slots[slot] & ~STAG_MASK);
    regs[copy] = regs[dst];
    regs[left] = PTAG_STRING | wanted;
    regs[right] = PTAG_STRING | value;
    if (value != wanted) return 0;
    regs[done] = ETAG_FALSE;
    vm->map_key_slot = slot;
#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
    /* The current pair is still live. The comparison and both method
     * checks cannot invoke guest code, mutate the map or collect. */
    if (lookup && lookup->exit && try_prefix_lookup(vm, regs, ics, lookup, sl[0], slots[slot + 1u]))
        return 2;
#endif
    return 1;
}

#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
int ibex_jit_filter_keys(VmState *vm, uint64_t *regs, uint64_t inputs, uint64_t outputs) {
    return ibex_filter_keys(vm, regs, inputs, outputs, NULL, NULL);
}
#endif

/* @ref LLP 0032.003#2.3 — compare contiguous indexed characters until
 * mismatch or exhaustion. Defer the whole loop on fuel or guard failure. */
#ifdef IBEX_JIT
int ibex_jit_compare_prefix(VmState *vm, uint64_t *regs, uint64_t args) {
#else
int ibex_compare_prefix(VmState *vm, uint64_t *regs, uint64_t args) {
#endif
    const uint8_t src = args, key = args >> 8, offset = args >> 16;
    const uint8_t index = args >> 24, limit = args >> 32;
    const uint8_t sum = args >> 40, left = args >> 48, right = args >> 56;
    /* Reject negative zero as well as tags, NaNs, fractions and negative
     * numbers. On a first-character mismatch the original index stays live. */
    const uint64_t bound = f64_to_u64(2147483647.0);
    if (regs[index] >= regs[limit] || regs[limit] > bound || regs[offset] > bound ||
        (regs[src] & PTAG_MASK) != PTAG_STRING || (regs[key] & PTAG_MASK) != PTAG_STRING) return 0;
    double d = u64_to_f64(regs[offset]), i = u64_to_f64(regs[index]), n = u64_to_f64(regs[limit]);
    if ((double)(uint32_t)d != d || (double)(uint32_t)i != i || (double)(uint32_t)n != n) return 0;
    uint32_t base = (uint32_t)d, start = (uint32_t)i, end = (uint32_t)n;
    if (end - start >= vm->fuel_budget_left) return 0;
    uint8_t *cage = vm->cage_base;
    const uint8_t *a = cage + (uint32_t)regs[src], *b = cage + (uint32_t)regs[key];
    uint64_t ah, bh;
    memcpy(&ah, a, 8);
    memcpy(&bh, b, 8);
    if ((ah & (255u | FLAG_TWO_BYTE)) != CELL_STRING_INLINE ||
        (bh & (255u | FLAG_TWO_BYTE)) != CELL_STRING_INLINE ||
        base + end > (ah >> 32) || end > (bh >> 32)) return 0;
    a += OFF_STR_INLINE_DATA;
    b += OFF_STR_INLINE_DATA;
    uint32_t x, y, pos = start, idx;
    do {
        idx = base + pos;
        x = a[idx];
        y = b[pos];
        if ((x | y) >= 128u || !vm->ascii_chars[x] || !vm->ascii_chars[y]) return 0;
        if (x != y) break;
    } while (++pos < end);
    /* Only equality takes the backedge. Preserve the final pair and
     * subscript even when a mismatch ends the comparison early. */
    vm->fuel_budget_left -= pos - start;
    regs[sum] = f64_to_u64((double)idx);
    regs[left] = PTAG_STRING | vm->ascii_chars[x];
    regs[right] = PTAG_STRING | vm->ascii_chars[y];
    regs[index] = f64_to_u64((double)pos);
    return 1;
}

#endif

#if defined(IBEX_JIT) || defined(__aarch64__)
/* @ref LLP 0032.003#2.3 — the caller guards the array, the closure and the
 * first argument. Only append inline strings, which cannot alias the tip.
 * No VM call, collector or fuel stop can observe the intermediate values. */
#ifdef IBEX_JIT
uint32_t ibex_jit_append_strings(
#else
static uint32_t append_strings(
#endif
                                 VmState *vm, uint8_t *cage, uint64_t acc,
                                 const uint32_t *slots, uint64_t *out, uint32_t count) {
    const uint8_t *a = cage + (uint32_t)acc;
    uint32_t am, ext, handle, used, units, bytes;
    const uint8_t *base;
    uint32_t fuel = vm->fuel_budget_left;
    memcpy(&am, a, 4);
    if ((am & (0xffu | FLAG_EXTERNAL | FLAG_HOST_ARENA | FLAG_COW)) !=
        (CELL_STRING_EXT | FLAG_EXTERNAL) || vm->gc_stress || !vm->str_append_base ||
        vm->nursery_ptr > vm->nursery_end || vm->nursery_end - vm->nursery_ptr < 32u ||
        count < 2u || fuel < 5u || !str_raw_view(vm, cage, a, am, &base, &units, &bytes)) goto scalar;
    memcpy(&ext, a + OFF_STR_EXT_EXT_ID, 4);
    memcpy(&handle, a + OFF_STR_EXT_EPT, 4);
    memcpy(&used, a + OFF_STR_EXT_BYTE_LEN, 4);
    if (ext != vm->str_append_ext_id || handle != vm->str_append_ept_handle ||
        base != vm->str_append_base || used != bytes || used != vm->str_append_used ||
        used > vm->str_append_cap || units > 0x3fffffffu || !units) goto scalar;

    uint32_t wide = am & FLAG_TWO_BYTE;
    uint32_t limit = (fuel - 1u) / 2u;
    if (count > limit) count = limit;
    uint32_t n = 0;
    for (; n < count; n++) {
        uint32_t sv = slots[n];
        if ((sv & STAG_MASK) != STAG_STRING) break;
        const uint8_t *s = cage + (sv & ~STAG_MASK);
        uint32_t meta, len, size;
        const uint8_t *data;
        memcpy(&meta, s, 4);
        if ((meta & 0xffu) != CELL_STRING_INLINE || ((meta & FLAG_TWO_BYTE) && !wide) ||
            !str_raw_view(vm, cage, s, meta, &data, &len, &size) || len > 0x3fffffffu - units) break;
        uint32_t extra = wide ? len * 2u : len;
        if (extra > vm->str_append_cap - used) break;
        uint8_t *dst = vm->str_append_base + used;
        if (size == extra) memcpy(dst, data, size);
        else for (uint32_t i = 0; i < len; ++i) {
            uint16_t x = data[i];
            memcpy(dst + 2u * i, &x, 2);
        }
        units += len;
        used += extra;
    }
    if (n == 0u) goto scalar;
    *out = acc;
    if (used != bytes) {
        uint32_t off = vm->nursery_ptr;
        vm->nursery_ptr = off + 32u;
        uint64_t cell[4] = {
            (uint64_t)(CELL_STRING_EXT | FLAG_EXTERNAL | wide) | ((uint64_t)units << 32),
            (uint64_t)ext << 32, handle, used
        };
        memcpy(cage + off, cell, sizeof(cell));
        vm->str_append_used = used;
        *out = PTAG_STRING | off;
    }
    /* Leave the last call and backedge to the shared commit sequence. */
    vm->fuel_budget_left = fuel - 2u * (n - 1u);
    return n;
scalar:
    return ibex_try_add_str_fast(vm, cage, acc, unpack_sv(cage, slots[0]), out);
}
#endif

#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
/* @ref LLP 0032.003#2.3 — check both lengths before borrowing a
 * packed or holey value array. Each scan still checks individual tags. */
static const uint32_t *scan_value_slots(const uint8_t *cage, uint64_t value, uint32_t limit) {
    if ((value & PTAG_MASK) != PTAG_OBJECT) return NULL;
    const uint8_t *a = cage + (uint32_t)value;
    uint32_t meta = rd_u32(a);
    if ((meta & (0xffu | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY ||
        ((meta >> 16) != 1u && (meta >> 16) != 2u) || rd_u32(a + OFF_HDR_EXTRA) < limit) return NULL;
    uint32_t storage = rd_u32(a + OFF_ARR_STORAGE);
    if (!storage || rd_u32(cage + storage + OFF_SVA_LEN) < limit) return NULL;
    return (const uint32_t *)(cage + storage + OFF_SVA_SLOTS);
}

#ifndef IBEX_JIT
/* @ref LLP 0001#3.4 — entering a taken forward JLess8, skip the read-only path
 * through a null flag and a nullish optional call. The skipped call could have
 * arbitrary effects, so stop before either read of the first mismatching row. */
uint32_t ibex_skip_nullish_rows(
    const uint8_t *cage, uint64_t *regs, const uint8_t *test, uint32_t budget
) {
    if (budget <= 1u) return budget;
    uint8_t index = test[1];
    /* The caller checked the forward target, GetByVal and LoadNull. */
    const uint8_t *first = test + test[3];
    const uint8_t *null = first + OP_LEN_GET_BY_VAL;
    const uint8_t *check = null + OP_LEN_LOAD_NULL;
    if (first[3] != index || first[1] == null[1] || *check != OP_JSTRICT_NEQ8 ||
        check[1] != first[1] || check[2] != null[1]) return budget;
    const uint8_t *second = check + OP_LEN_JSTRICT_NEQ8;
    if (*second != OP_GET_BY_VAL || second[3] != index) return budget;
    const uint8_t *skip = second + OP_LEN_GET_BY_VAL;
    if (*skip != OP_JNULLISH8 || skip[1] != second[1] || (int8_t)skip[2] <= 0) return budget;
    const uint8_t *result = skip + skip[2];
    if (*result != OP_LOAD_UNDEF) return budget;
    const uint8_t *compare = result + OP_LEN_LOAD_UNDEF;
    if (*compare != OP_JSTRICT_NEQ8 || compare[1] != result[1] ||
        (int8_t)compare[3] <= 0 || regs[compare[2]] == ETAG_UNDEFINED) return budget;
    const uint8_t *step = compare + compare[3];
    if (*step != OP_ADD_I8_N || step[1] != index || step[2] != index || step[3] != 1) return budget;
    const uint8_t *jump = step + OP_LEN_ADD_I8_N;
    if (*jump != OP_JMP8 || (int8_t)jump[1] >= 0) return budget;
    const uint8_t *length = jump + (int8_t)jump[1];
    if (*length != OP_GET_LENGTH || length + OP_LEN_GET_LENGTH != test ||
        length[1] != test[2]) return budget;

    /* Only temporaries may overlap. The counter, bases and sentinel stay live. */
    uint8_t writes[] = { index, length[1], first[1], null[1], second[1], result[1] };
    for (unsigned j = 0; j < sizeof(writes); ++j) {
        uint8_t r = writes[j];
        if ((j && r == index) || r == first[2] || r == second[2] ||
            r == length[2] || r == compare[2]) return budget;
    }
    uint64_t base = regs[length[2]];
    if ((base & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)base] != CELL_ARRAY) return budget;
    uint32_t limit = rd_u32(cage + (uint32_t)base + OFF_HDR_EXTRA);
    uint32_t i;
    if (limit > INT32_MAX || regs[length[1]] != f64_to_u64((double)limit) ||
        regs[index] >= UINT64_C(0x41e0000000000000) ||
        !decode_nonnegative_index(u64_to_f64(regs[index]), &i) || i >= limit) return budget;
    const uint32_t *flags = scan_value_slots(cage, regs[first[2]], limit);
    const uint32_t *items = scan_value_slots(cage, regs[second[2]], limit);
    if (!flags || !items) return budget;

    /* Leave the last paid backedge to dispatch, which can suspend there. */
    uint32_t start = i, stop = limit - i >= budget ? i + budget - 1u : limit;
    while (i < stop && flags[i] == SV_NULL &&
           (items[i] == SV_NULL || items[i] == SV_UNDEFINED)) ++i;
    if (i == start) return budget;
    regs[first[1]] = ETAG_NULL;
    regs[null[1]] = ETAG_NULL;
    regs[second[1]] = items[i - 1u] == SV_NULL ? ETAG_NULL : ETAG_UNDEFINED;
    regs[result[1]] = ETAG_UNDEFINED;
    regs[index] = f64_to_u64((double)i);
    regs[length[1]] = f64_to_u64((double)limit);
    return budget - (i - start);
}
#endif
#endif

#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
/* @ref LLP 0032.003#2.3 — the region resumes at the final unpaid backedge.
 * Before appending anything, prove that all skipped reads are data reads
 * and that the ordinary method call would have enough stack and fuel. */
uint32_t ibex_jit_append_method(VmState *vm, CallFrame *fp, uint64_t layout,
                                uint64_t target, uint64_t result, uint32_t postfix) {
    uint8_t array = layout, index = layout >> 8, len = layout >> 16, skip = layout >> 24;
    uint8_t recv = layout >> 32, callee = layout >> 40, arg = layout >> 48, out = layout >> 56;
    uint32_t child = target;
    uint16_t atom = target >> 32;
    uint8_t ic = target >> 48, capture = target >> 56;
    uint64_t *regs = fp->regs;
    uint8_t *cage = vm->cage_base;
    if (vm->fuel_budget_left <= 2u || vm->gc_stress || fp + 1 >= vm->frames_end ||
        child >= vm->num_funcs || !vm->funcs[child].code ||
        vm->reg_stack_end - regs < fp->num_regs + vm->funcs[child].num_regs ||
        (regs[array] & PTAG_MASK) != PTAG_OBJECT || regs[index] >= UINT64_C(0x41e0000000000000)) return 0;
    uint32_t i;
    if (!decode_nonnegative_index(u64_to_f64(regs[index]), &i)) return 0;
    const uint8_t *arr = cage + (uint32_t)regs[array];
    uint32_t length = rd_u32(arr + OFF_HDR_EXTRA);
    if (length > INT32_MAX || length <= i + skip) return 0;
    const uint32_t *slots = scan_value_slots(cage, regs[array], length);
    if (!slots || (slots[i] & STAG_MASK) != STAG_STRING) return 0;
    uint64_t method;
    const Pic4 *pic = vm->funcs[fp->fn_id].ics + ic;
    if (ibex_aot_compact_get_by_id(vm, cage, regs[recv], atom, pic, &method) != 1 ||
        (method & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *cl = cage + (uint32_t)method;
    if (*cl != CELL_CLOSURE || rd_u32(cl + OFF_HDR_EXTRA) != child ||
        rd_u32(cl + OFF_CL_MOD_ID) != vm->cur_module_id || (rd_u32(cl) >> 16) <= capture) return 0;
    uint32_t cell = rd_u32(cl + OFF_CL_UPVALS + capture * 4u);
    if ((cell & STAG_MASK) != STAG_CELL) return 0;
    cell &= ~STAG_MASK;
    if (!cell || cage[cell] != CELL_UPVAL_CELL) return 0;
    uint32_t sv = rd_u32(cage + cell + OFF_UPVAL_VALUE);
    if ((sv & STAG_MASK) != STAG_STRING) return 0;

    uint64_t value;
    uint32_t limit = length - skip;
    uint32_t n = ibex_jit_append_strings(vm, cage, unpack_sv(cage, sv), slots + i, &value, limit - i);
    if (!n) return 0;
    /* No collection or guest code can observe the omitted calls. Commit
     * only the last string, including the barrier, and replay register
     * writes in bytecode order since the temporary registers may alias. */
    sv = (uint32_t)value | STAG_STRING;
    memcpy(cage + cell + OFF_UPVAL_VALUE, &sv, 4);
    check_write_barrier(vm, cage, cell, sv);
    vm->fuel_budget_left--;
    if (vm->status != DISPATCH_OK) return 0;
    i += n;
    regs[len] = f64_to_u64((double)limit);
    regs[callee] = method;
    regs[arg] = unpack_sv(cage, slots[i - 1u]);
    regs[out] = result;
    if (postfix) {
        regs[postfix - 1u] = f64_to_u64((double)(i - 1u));
        regs[postfix] = f64_to_u64(1.0);
    }
    regs[index] = f64_to_u64((double)i);
    return 1;
}

/* @ref LLP 0032.003#2.3 — a hole is a miss even in a clean array.
 * Layout holds the bound array, index and length registers, padding,
 * then two register / SmallValue pairs. Zero omits the second read. */
uint32_t ibex_jit_nullish_scan(VmState *vm, uint64_t *regs, uint64_t layout,
                               uint64_t guards, uint64_t writes) {
    static const uint64_t literals[] = {0, ETAG_UNDEFINED, ETAG_NULL, ETAG_FALSE, ETAG_TRUE};
    const uint8_t *cage = vm->cage_base;
    uint64_t a = regs[(uint8_t)layout];
    uint8_t index = layout >> 8, length = layout >> 16;
    uint32_t start;
    if (vm->fuel_budget_left <= 1u || (a & PTAG_MASK) != PTAG_OBJECT ||
        cage[(uint32_t)a] != CELL_ARRAY || regs[index] >= UINT64_C(0x41e0000000000000) ||
        !decode_nonnegative_index(u64_to_f64(regs[index]), &start)) return 0;
    uint32_t limit = rd_u32(cage + (uint32_t)a + OFF_HDR_EXTRA);
    if (limit > INT32_MAX || start >= limit) return 0;
    for (; guards; guards >>= 16) {
        if (regs[(uint8_t)guards] == literals[(uint8_t)(guards >> 8)]) return 0;
    }
    const uint32_t *left = scan_value_slots(cage, regs[(uint8_t)(layout >> 32)], limit);
    if (!left) return 0;
    uint8_t x = layout >> 40, y = layout >> 56;
    uint32_t stop = limit;
    if (stop - start >= vm->fuel_budget_left) stop = start + vm->fuel_budget_left - 1u;
    uint32_t i = start;
    if (y) {
        const uint32_t *right = scan_value_slots(cage, regs[(uint8_t)(layout >> 48)], limit);
        if (!right) return 0;
        while (i < stop && left[i] == x && right[i] == y) ++i;
    } else {
        while (i < stop && left[i] == x) ++i;
    }
    if (i == start) return 0;
    /* Publish the last completed row, including any overwrite of length.
     * The dispatcher charges its jump and rechecks the next row. */
    vm->fuel_budget_left -= i - start - 1u;
    regs[length] = f64_to_u64((double)limit);
    for (; writes; writes >>= 16) {
        regs[(uint8_t)writes] = literals[(uint8_t)(writes >> 8)];
    }
    regs[index] = f64_to_u64((double)i);
    return 1;
}

#endif

#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
/* @ref LLP 0032.002#2.4 — a cache hit must still name the original
 * intrinsic. A changed binding or an accessor takes ordinary dispatch. */
IBEX_ALWAYS_INLINE int index_native(const uint8_t *cage, uint64_t value, uint32_t bid) {
    if ((value & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *native = cage + (uint32_t)value;
    return *native == CELL_NATIVE_FN && rd_u32(native + OFF_HDR_EXTRA) == bid &&
        !rd_u32(native + OFF_NF_BOUND_CAP);
}

IBEX_ALWAYS_INLINE uint32_t index_capture(
    VmState *vm, uint8_t *cage, uint32_t parent, uint8_t slot, uint32_t expected,
    const Pic4 *ic, uint32_t bid, size_t space
) {
    const uint8_t *cl = cage + parent;
    if (slot >= (rd_u32(cl) >> 16)) return 0;
    uint32_t sv = rd_u32(cl + OFF_CL_UPVALS + slot * 4u);
    if ((sv & STAG_MASK) != STAG_OBJECT || !sv) return 0;
    const uint8_t *target = cage + sv;
    if (*target != CELL_CLOSURE || rd_u32(target + OFF_CL_MOD_ID) != vm->cur_module_id) return 0;
    uint32_t id = rd_u32(target + OFF_HDR_EXTRA);
    if (id >= vm->num_funcs) return 0;
    const FuncExecMeta *child = vm->funcs + id;
#ifdef IBEX_JIT
    if (id != expected) return 0;
#else
    /* Every closure can have different captures, even for the same wrapper. */
    if (child->init_kind != expected) return 0;
#endif
    uint64_t method;
    if (!child->code || child->aot_fn || child->num_regs > space ||
        rd_u32(target + OFF_CL_PROTO) != vm->function_proto || rd_u32(target + OFF_CL_PROPS) ||
        !inline_pic_get_proto_synth(vm, cage, SYNTH_SHAPE_FUNCTION, ic, &method) ||
        !index_native(cage, method, bid)) return 0;
    return sv;
}

/* The calls are sequential and share a single spare frame. No guest
 * effects or stack writes until every guard and the rest allocation pass. */
#ifdef IBEX_JIT
int32_t ibex_jit_rest_index(VmState *vm, CallFrame *fp, uint64_t *out, uint64_t ids, uint32_t slots) {
    uint32_t budget = vm->fuel_budget_left;
    if (vm->jit_depth >= IBEX_AOT_MAX_DEPTH) goto miss;
    uint32_t test_target = (uint32_t)ids, item_target = ids >> 32;
#else
int ibex_rest_index(VmState *vm, CallFrame *fp, uint64_t *out, uint8_t slots, uint32_t budget) {
    uint32_t test_target = REST_SELECTOR, item_target = REST_RELATIVE;
#endif
    uint8_t *cage = vm->cage_base;
    if (fp->argc != 3 || budget <= 2u || vm->gc_stress ||
        fp->mod_id != vm->cur_module_id || fp + 1 >= vm->frames_end ||
        vm->aot_depth >= IBEX_AOT_MAX_DEPTH ||
        (fp->closure & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)fp->closure] != CELL_CLOSURE) goto miss;
    const uint8_t *wrapper = cage + (uint32_t)fp->closure;
    if (rd_u32(wrapper + OFF_CL_MOD_ID) != vm->cur_module_id ||
        rd_u32(wrapper + OFF_HDR_EXTRA) != fp->fn_id) goto miss;
    uint64_t array = fp->regs[1], arg = fp->regs[2];
    uint32_t packed;
    if (fp->regs[0] >= FIRST_TAG_BITS || arg >= FIRST_TAG_BITS || !pack_sv_noalloc(arg, &packed) ||
        (array & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)array] != CELL_ARRAY) goto miss;
    uint32_t len = rd_u32(cage + (uint32_t)array + OFF_HDR_EXTRA);
    double index = u64_to_f64(arg);
    if (index < 0) index += (double)len;
    if (!(index >= 0 && index < (double)len) || index != (double)(uint32_t)index) goto miss;
    uint32_t i = (uint32_t)index;
    const uint32_t *values = scan_value_slots(cage, array, i + 1u);
    if (!values || values[i] == SV_EMPTY) goto miss;

    size_t space = vm->reg_stack_end - (fp->regs + fp->num_regs);
    const Pic4 *calls = vm->funcs[fp->fn_id].ics;
    uint32_t selector = index_capture(vm, cage, (uint32_t)fp->closure, slots, test_target,
        calls, BID_FUNCTION_CALL, space);
    if (!selector) goto miss;
#ifdef IBEX_JIT
    const Pic4 *test = vm->funcs[test_target].ics;
    uint8_t method_slot = slots >> 8;
#else
    const FuncExecMeta *select = vm->funcs + rd_u32(cage + selector + OFF_HDR_EXTRA);
    const Pic4 *test = select->ics;
    uint8_t method_slot = (uint8_t)select->init_data;
#endif
    uint64_t owner, check, rest;
    if (!inline_pic_get_own_props(cage, vm->global_obj, test, &owner) ||
        (owner & PTAG_MASK) != PTAG_OBJECT || !inline_pic_get_obj(vm, cage, owner, test + 1, &check) ||
        !index_native(cage, check, BID_ARRAY_IS_ARRAY) ||
        !index_capture(vm, cage, selector, method_slot, item_target, calls + 1, BID_FUNCTION_APPLY, space) ||
        !ibex_try_new_rest_array_fast(vm, cage, fp, 2, &rest)) goto miss;
    *out = unpack_sv(cage, values[i]);
#ifdef IBEX_JIT
    vm->fuel_budget_left -= 2u;
    return DISPATCH_OK;
miss:
    return ibex_aot_dispatch_interpreted(vm, fp, fp->fn_id, out);
#else
    return 1;
miss:
    return 0;
#endif
}
#endif

#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)

/* @ref LLP 0032.003#2.3 — decode the two proved field sources and
 * the accumulator, then check every live value in the shared scan. */
#include "dispatch_record_diff.h"
uint32_t ibex_jit_record_compare(VmState *vm, CallFrame *fp, uint64_t layout, uint64_t extra) {
    uint8_t global = layout, method = layout >> 8, a = layout >> 16, left = layout >> 24;
    uint8_t b = layout >> 32, right = layout >> 40, acc = layout >> 48, fused = layout >> 56;
    const Pic4 *ics = vm->funcs[fp->fn_id].ics;
    uint64_t *regs = fp->regs;
    uint64_t skip = extra >> 16;
    return ibex_aot_record_differences(vm, vm->cage_base, &ics[global], &ics[method], (uint16_t)extra,
        regs[a], &ics[left], regs[b], &ics[right], skip ? vm->mod_strings[skip - 1] : 0u,
        skip != 0, fused, &regs[acc], &vm->fuel_budget_left);
}
#endif

#if defined(__aarch64__) && !defined(IBEX_JIT)
/* @ref LLP 0032.003#2.3 — the caller checked a taken JLess8 to the lookup. */
uint32_t ibex_write_rows(VmState *vm, CallFrame *fp, const uint8_t *test, uint32_t budget) {
    if (budget <= 2u || vm->gc_stress || fp + 1 >= vm->frames_end || fp->mod_id != vm->cur_module_id) return budget;
    enum { APPEND_STRING = 35, /* rest_index.rs */
           BACK = OP_LEN_GET_LENGTH + OP_LEN_ADD_I8_N + OP_LEN_JLESS8 +
                  OP_LEN_JMP8 + OP_LEN_GET_BY_ID8 + OP_LEN_GET_BY_VAL +
                  OP_LEN_CALL_THIS1 + OP_LEN_INC_DEC };
    const uint8_t *get = test + OP_LEN_JLESS8 + OP_LEN_JMP8;
    const uint8_t *item = get + OP_LEN_GET_BY_ID8;
    if (*item != OP_GET_BY_VAL || item[3] != test[1]) return budget;
    const uint8_t *call = item + OP_LEN_GET_BY_VAL;
    if (*call != OP_CALL_THIS1 || call[2] != get[1] || call[3] != get[2] || call[4] != item[1]) return budget;
    const uint8_t *inc = call + OP_LEN_CALL_THIS1;
    if (*inc != OP_INC_DEC || inc[1] != test[1] || inc[2] != test[1] || inc[3] != 1) return budget;
    const uint8_t *back = inc + OP_LEN_INC_DEC;
    if (*back != OP_JMP8 || (int8_t)back[1] != -BACK) return budget;
    const uint8_t *len = back - BACK;
    if (*len != OP_GET_LENGTH || len[1] != test[2] || len[2] != item[2]) return budget;
    const uint8_t *sub = len + OP_LEN_GET_LENGTH;
    if (*sub != OP_ADD_I8_N || sub[1] != len[1] || sub[2] != len[1] || sub[3] != 255u) return budget;
    uint8_t bound = test[2], array = len[2], index = test[1];
    const uint8_t live[7] = {bound, array, index, call[1], call[2], call[3], call[4]};
    uint64_t used = 0;
    for (unsigned j = 0; j < 7; ++j) {
        if (live[j] >= 64u || (used & (UINT64_C(1) << live[j]))) return budget;
        used |= UINT64_C(1) << live[j];
    }
    uint8_t *cage = vm->cage_base;
    uint64_t *regs = fp->regs;
    uint64_t ary = regs[array], obj = regs[call[3]], method;
    if ((ary & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)ary] != CELL_ARRAY ||
        (obj & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)obj] != CELL_OBJECT ||
        !inline_pic_get_obj(vm, cage, obj, vm->funcs[fp->fn_id].ics + get[4], &method) ||
        (method & PTAG_MASK) != PTAG_OBJECT) return budget;
    uint32_t length = rd_u32(cage + (uint32_t)ary + OFF_HDR_EXTRA);
    double d = u64_to_f64(regs[index]);
    if (length < 2 || !(d >= 0 && d < (double)(length - 1)) || (double)(uint32_t)d != d ||
        regs[bound] != f64_to_u64((double)(length - 1))) return budget;
    uint32_t i = (uint32_t)d;
    const uint32_t *items = scan_value_slots(cage, ary, length);
    if (!items || (items[i] & STAG_MASK) != STAG_STRING) return budget;
    const uint8_t *cl = cage + (uint32_t)method;
    if (*cl != CELL_CLOSURE || rd_u32(cl + OFF_CL_MOD_ID) != vm->cur_module_id) return budget;
    uint32_t id = rd_u32(cl + OFF_HDR_EXTRA);
    if (id >= vm->num_funcs) return budget;
    const FuncExecMeta *f = &vm->funcs[id];
    if (f->init_kind != APPEND_STRING || !f->code || f->aot_fn || (rd_u32(cl) >> 16) <= f->init_data ||
        vm->reg_stack_end - regs < fp->num_regs + f->num_regs) return budget;
    uint32_t cap = rd_u32(cl + OFF_CL_UPVALS + 4u * f->init_data);
    if ((cap & STAG_MASK) != STAG_CELL) return budget;
    uint32_t cell = cap & ~STAG_MASK;
    if (!cell || cage[cell] != CELL_UPVAL_CELL) return budget;
    uint32_t sv = rd_u32(cage + cell + OFF_UPVAL_VALUE);
    if ((sv & STAG_MASK) != STAG_STRING) return budget;
    /* The helper pays for all but the last call and backedge. A miss
     * leaves the local budget intact. The exit jump bounds the body,
     * and the verified backedge bounds the header before test. */
    vm->fuel_budget_left = budget;
    uint64_t result;
    uint32_t n = append_strings(vm, cage, unpack_sv(cage, sv), items + i, &result, length - 1 - i);
    if (!n) return budget;
    sv = (uint32_t)result | STAG_STRING;
    memcpy(cage + cell + OFF_UPVAL_VALUE, &sv, 4);
    check_write_barrier(vm, cage, cell, sv);
    regs[index] = f64_to_u64((double)(i + n));
    regs[call[2]] = method;
    regs[call[4]] = unpack_sv(cage, items[i + n - 1]);
    regs[call[1]] = ETAG_TRUE;
    return vm->fuel_budget_left - 2u;
}
#endif

#if defined(__aarch64__) && !defined(IBEX_JIT)
#include "dispatch_record_diff.h"
/* @ref LLP 0004#enumerable-record-comparisons — read only the two verified
 * compact calls. A miss leaves all guest registers and fuel unchanged. */
const uint8_t *ibex_compare_records(VmState *vm, CallFrame *fp, const uint8_t *ip, uint32_t *budget) {
    enum { COMPARE_RECORDS = 36 }; /* record_diff.rs */
    if (fp->mod_id != vm->cur_module_id || fp->fn_id >= vm->num_funcs) return NULL;
    const FuncExecMeta *f = &vm->funcs[fp->fn_id];
    uint32_t data = f->init_data;
    uint32_t fused = (uint32_t)f->init_kind - COMPARE_RECORDS;
    if (fused > 2u || ip != f->code + (uint8_t)data) return NULL;
    const uint8_t *method = ip + OP_LEN_GET_GLOBAL_BY_ID8;
    const uint8_t *left = method + OP_LEN_GET_BY_ID8;
    const uint8_t *right = left + OP_LEN_GET_BY_ID8 + OP_LEN_CALL_THIS1 + OP_LEN_GET_GLOBAL_BY_ID8 + OP_LEN_GET_BY_ID8;
    const Pic4 *ics = f->ics;
    uint64_t *regs = fp->regs;
    uint32_t skip = data >> 24;
    if (!ibex_aot_record_differences(vm, vm->cage_base, &ics[ip[3]], &ics[method[4]], method[3],
            regs[left[2]], &ics[left[4]], regs[right[2]], &ics[right[4]], skip ? vm->mod_strings[skip - 1] : 0u,
            skip != 0, fused, &regs[(uint8_t)(data >> 16)], budget)) return NULL;
    return ip + (uint8_t)(data >> 8);
}
#endif
