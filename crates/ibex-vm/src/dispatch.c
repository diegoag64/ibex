/*
 * Ibex 3 Bytecode Interpreter (`dispatch.c`)
 *
 * Single C source compiled with zero-prologue computed-goto threaded dispatch
 * (`IBEX_USE_CGOTO`) on Clang/GCC x86-64 & aarch64, with a macro-selected
 * portable `switch` fallback.
 *
 * All 6 hot interpreter values (`vm`, `ip`, `regs`, `cage`, `ics`, `budget`) stay
 * pinned in hardware registers across opcodes with ZERO per-instruction stack pushes/pops.
 *
 * @ref LLP 0001#34-bytecode-isa-and-musttail-dispatch — threaded dispatch & 4-entry PICs
 */

#if defined(IBEX_JIT) && defined(__SSE2__)
#include <emmintrin.h>
#endif
#include "dispatch_abi.h"
#include "dispatch_direct.h"
#include "dispatch_fast_inline.h"
#include "dispatch_ctor_inline.h"
#include "ibex_isa_gen.h"
#ifdef IBEX_LASER_ARITH_DISPATCH
#include "dispatch_arith_laser.h"
#endif

#include "dispatch_mega.h"
#include "dispatch_cached_fields.h"

static __attribute__((noinline)) int ibex_try_getter_entry(
    const VmState *vm,
    const uint8_t *cage,
    const uint8_t *obj,
    const PicEntry *e,
    uint64_t *out_val
) {
    uint32_t ke = e->kind_epoch, kind = ke & 0xffu;
    if (kind == PIC_OWN_GETTER || (kind == PIC_PROTO_GETTER && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu))) {
        const uint8_t *holder = (kind == PIC_OWN_GETTER) ? obj : (cage + e->aux_u32);
        uint32_t hmeta; memcpy(&hmeta, holder, 4);
        uint32_t sl = e->slot, icap = hmeta >> 16, acc_sv;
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
    } else if (kind == PIC_DATAVIEW_BYTE_LEN && (ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {
        /* @ref LLP 0007.001#32-design — validate ArrayBuffer EPT liveness on PIC_DATAVIEW_BYTE_LEN */
        uint32_t meta; memcpy(&meta, obj, 4);
        if ((meta >> 16) >= 3u) {
            uint32_t sv0, sv2; memcpy(&sv0, obj + 16, 4); memcpy(&sv2, obj + 24, 4);
            if ((sv0 & STAG_MASK) == STAG_OBJECT) {
                const uint8_t *ab = cage + (sv0 & ~7u);
                uint32_t ab_meta, ab_ept;
                memcpy(&ab_meta, ab, 4);
                memcpy(&ab_ept, ab + 16, 4);
                const uint8_t *_ep; uint32_t _el;
                if ((ab_meta & 0xffu) == CELL_ARRAY_BUFFER && (ab_meta & FLAG_AB_RESIZABLE) == 0u && ept_resolve_buffer_ro(vm, ab_ept, &_ep, &_el)) {
                    *out_val = unpack_sv(cage, sv2);
                    return 1;
                }
            }
        }
    }
    return 0;
}

static __attribute__((noinline)) int ibex_try_get_non_obj_cell(
    const VmState *vm,
    const uint8_t *cage,
    const uint8_t *obj,
    uint64_t ohdr,
    uint16_t mod_str_id,
    const Pic4 *pic,
    uint64_t *out_val
) {
    uint32_t meta = (uint32_t)ohdr, ck = meta & 0xffu, synth = 0u;
    if (ck == CELL_ARRAY) {
        uint32_t proto, props; memcpy(&proto, obj + 8, 4); memcpy(&props, obj + 16, 4);
        if (props != 0u) {
            if (inline_pic_get_own_props(cage, props, pic, out_val)) return 1;
            if (proto == vm->array_proto) {
                uint32_t ph_sh; memcpy(&ph_sh, cage + props + 4, 4);
                return inline_pic_get_proto_synth(vm, cage, ph_sh | 0x80000000u, pic, out_val);
            }
            return 0;
        }
        if (proto == vm->array_proto) {
            if (inline_pic_get_synth_cell(vm, cage, obj, ohdr, SYNTH_SHAPE_ARRAY, pic, out_val)) return 1;
            if (pic->entries[3].shape_id != 0u) {
                return ibex_try_mega_get(vm, cage, NULL, 0u, SYNTH_SHAPE_ARRAY, mod_str_id, out_val) == 1;
            }
            return 0;
        }
    } else if (ck == CELL_MAP) {
        uint32_t proto, props; memcpy(&proto, obj + 8, 4); memcpy(&props, obj + 16, 4);
        if (props == 0u && proto != 0u) synth = (proto == vm->map_proto) ? SYNTH_SHAPE_MAP : (proto < 0x3fffff00u ? (0xc0000000u | proto) : 0u);
    } else if (ck == CELL_SET) {
        uint32_t proto, props; memcpy(&proto, obj + 8, 4); memcpy(&props, obj + 16, 4);
        if (props == 0u && proto != 0u) synth = (proto == vm->set_proto) ? SYNTH_SHAPE_SET : (proto < 0x3fffff00u ? (0xc0000001u | proto) : 0u);
    } else if (ck == CELL_REGEXP) {
        uint32_t proto, props; memcpy(&proto, obj + 8, 4); memcpy(&props, obj + 24, 4);
        if (props == 0u && proto == vm->regexp_proto) synth = SYNTH_SHAPE_REGEXP;
    } else if (ck == CELL_PROMISE) {
        uint32_t proto, props; memcpy(&proto, obj + 8, 4); memcpy(&props, obj + 20, 4);
        if (props == 0u && proto == vm->promise_proto) synth = SYNTH_SHAPE_PROMISE;
    } else if (ck == CELL_TYPED_ARRAY && (meta & (FLAG_TA_AUTO_LEN | FLAG_TA_CUSTOM_PROTO)) == 0u) {
        uint32_t ab_off, props; memcpy(&ab_off, obj + 8, 4); memcpy(&props, obj + 32, 4);
        if (ab_off != 0u && props == 0u) {
            const uint8_t *ab = cage + ab_off;
            uint32_t ab_meta, ab_h; memcpy(&ab_meta, ab, 4); memcpy(&ab_h, ab + 16, 4);
            const uint8_t *_ep; uint32_t _el;
            if ((ab_meta & 0xffu) == CELL_ARRAY_BUFFER && (ab_meta & FLAG_AB_RESIZABLE) == 0u
                && ept_resolve_buffer_ro(vm, ab_h, &_ep, &_el)) {
                synth = SYNTH_SHAPE_TYPED_ARRAY;
            }
        }
    } else if (ck == CELL_ARRAY_BUFFER && (meta & FLAG_AB_SHARED) == 0u) {
        uint32_t proto, props; memcpy(&proto, obj + 12, 4); memcpy(&props, obj + 24, 4);
        if (props == 0u && proto == vm->array_buffer_proto) synth = SYNTH_SHAPE_ARRAY_BUFFER;
    } else if (ck == CELL_WEAKMAP) {
        uint32_t proto, props; memcpy(&proto, obj + 8, 4); memcpy(&props, obj + 16, 4);
        if (props == 0u && proto == vm->weakmap_proto) synth = SYNTH_SHAPE_WEAKMAP;
    } else if (ck == CELL_NATIVE_FN || ck == CELL_CLOSURE) {
        uint32_t proto, props; memcpy(&proto, obj + 8, 4); memcpy(&props, obj + 16, 4);
        if (props != 0u) {
            if (inline_pic_get_own_props(cage, props, pic, out_val)) return 1;
            const uint8_t *po = cage + props;
            uint32_t pmeta, ph_sh; memcpy(&pmeta, po, 4); memcpy(&ph_sh, po + 4, 4);
            if (proto == vm->function_proto && inline_pic_get_proto_synth(vm, cage, ph_sh | 0x40000000u, pic, out_val)) return 1;
            if (pic->entries[3].shape_id != 0u) {
                if (ibex_try_mega_get(vm, cage, po, pmeta, ph_sh, mod_str_id, out_val) == 1) return 1;
                if (proto == vm->function_proto
                    && ibex_try_mega_get(vm, cage, NULL, 0u, ph_sh | 0x40000000u, mod_str_id, out_val) == 1) return 1;
            }
            return 0;
        }
        if (proto == vm->function_proto) synth = SYNTH_SHAPE_FUNCTION;
    }
    if (synth != 0u) {
        if (inline_pic_get_synth_cell(vm, cage, obj, ohdr, synth, pic, out_val)) return 1;
        if (synth == SYNTH_SHAPE_FUNCTION && pic->entries[3].shape_id != 0u) {
            return ibex_try_mega_get(vm, cage, NULL, 0u, SYNTH_SHAPE_FUNCTION, mod_str_id, out_val) == 1;
        }
    }
    return 0;
}

static __attribute__((noinline)) int ibex_try_push_proxy_get_frame(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    uint64_t *regs,
    Pic4 *ics,
    const uint8_t *ret_ip,
    uint8_t dst,
    uint8_t call_len,
    uint64_t proxy_v,
    uint64_t key_v,
    CallFrame **out_nxt,
    const uint8_t **out_code
) {
    const uint8_t *px = cage + (uint32_t)proxy_v;
    uint32_t revoked, target, handler;
    memcpy(&revoked, px + 4, 4);
    memcpy(&target, px + 8, 4);
    memcpy(&handler, px + 12, 4);
    if (__builtin_expect(revoked != 0u || target == 0u || handler == 0u, 0)) return 0;
    const uint8_t *to = cage + target;
    uint32_t tmeta; memcpy(&tmeta, to, 4);
    uint32_t tkind = tmeta & 0xffu;
    if (tkind == CELL_OBJECT) {
        if (__builtin_expect((tmeta & (FLAG_FROZEN | FLAG_OBJ_NON_CONFIG)) != 0u, 0)) return 0;
    } else if (tkind == CELL_ARRAY) {
        uint32_t tprops; memcpy(&tprops, to + 16, 4);
        if (__builtin_expect(tprops != 0u || (tmeta & (FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) != 0u, 0)) return 0;
    } else {
        return 0;
    }
    const uint8_t *ho = cage + handler;
    uint64_t hhdr; memcpy(&hhdr, ho, 8);
    if (__builtin_expect(((uint32_t)hhdr & 0xffu) != CELL_OBJECT, 0)) return 0;
    uint32_t hsh = (uint32_t)(hhdr >> 32);
    uint32_t sl = 0xffffffffu;
    if (vm->proxy_get_shapes[0] == hsh) sl = vm->proxy_get_slots[0];
    else if (vm->proxy_get_shapes[1] == hsh) sl = vm->proxy_get_slots[1];
    else if (vm->proxy_get_shapes[2] == hsh) sl = vm->proxy_get_slots[2];
    else if (vm->proxy_get_shapes[3] == hsh) sl = vm->proxy_get_slots[3];
    if (__builtin_expect(sl == 0xffffffffu, 0)) return 0;
    uint32_t icap = (uint32_t)hhdr >> 16;
    uint32_t tsv;
    if (sl < icap) {
        memcpy(&tsv, ho + 16 + (size_t)sl * 4u, 4);
    } else {
        uint32_t ov_off; memcpy(&ov_off, ho + 8, 4);
        if (__builtin_expect(ov_off == 0u, 0)) return 0;
        uint32_t ov_len; memcpy(&ov_len, cage + ov_off + 8, 4);
        uint32_t oidx = sl - icap;
        if (__builtin_expect(oidx >= ov_len, 0)) return 0;
        memcpy(&tsv, cage + ov_off + 16 + (size_t)oidx * 4u, 4);
    }
    if (__builtin_expect((tsv & STAG_MASK) != STAG_OBJECT, 0)) return 0;
    uint32_t trap_off = tsv & ~7u;
    uint64_t trap_v = PTAG_OBJECT | (uint64_t)trap_off;
    uint64_t cl_hdr; memcpy(&cl_hdr, cage + trap_off, 8);
    if (__builtin_expect((uint8_t)cl_hdr != CELL_CLOSURE, 0)) return 0;
    uint32_t cl_mod; memcpy(&cl_mod, cage + trap_off + 20, 4);
    if (__builtin_expect(cl_mod != vm->cur_module_id, 0)) return 0;
    uint32_t fn_id = (uint32_t)(cl_hdr >> 32);
    if (__builtin_expect(fn_id >= vm->num_funcs, 0)) return 0;
    FuncExecMeta *fm = &vm->funcs[fn_id];
    if (__builtin_expect((fm->flags & FUNC_FLAG_CLASS_CTOR) != 0u || fm->code == NULL, 0)) return 0;
    uint64_t norm_key = key_v;
    if ((key_v & PTAG_MASK) != PTAG_STRING && (key_v & ETAG_MASK) != ETAG_SYMBOL) {
        if (key_v < UINT64_C(0x41e0000000000000)) {
            double kd = u64_to_f64(key_v);
            if (!(kd >= 0.0 && kd <= 2147483647.0)) return 0;
            int32_t ki = (int32_t)kd;
            if ((double)ki != kd) return 0;
            if (ki <= 9 && vm->ascii_chars[(uint8_t)('0' + ki)] != 0u) {
                norm_key = PTAG_STRING | (uint64_t)vm->ascii_chars[(uint8_t)('0' + ki)];
            } else if (!vm->gc_stress) {
                char nb[12]; uint32_t p = 12u, n = (uint32_t)ki;
                do { nb[--p] = (char)('0' + (n % 10u)); n /= 10u; } while (n != 0u);
                uint32_t nl = 12u - p, sz = (16u + nl + 7u) & ~7u;
                if (vm->nursery_ptr + sz > vm->nursery_end) return 0;
                uint32_t off = vm->nursery_ptr; vm->nursery_ptr = off + sz;
                uint8_t *d = cage + off;
                uint64_t h0 = (uint64_t)CELL_STRING_INLINE | ((uint64_t)nl << 32), h1 = (uint64_t)nl << 32;
                memcpy(d, &h0, 8); memcpy(d + 8, &h1, 8); memcpy(d + 16, nb + p, nl);
                norm_key = PTAG_STRING | (uint64_t)off;
            } else {
                return 0;
            }
        } else {
            return 0;
        }
    }
    CallFrame *nxt = fp + 1;
    uint64_t *new_regs = regs + fp->num_regs;
    uint16_t nregs = fm->num_regs < 3u ? 3u : fm->num_regs;
    if (__builtin_expect(nxt >= vm->frames_end || (size_t)(vm->reg_stack_end - new_regs) < (size_t)nregs, 0)) return 0;
    new_regs[0] = PTAG_OBJECT | (uint64_t)target;
    new_regs[1] = norm_key;
    new_regs[2] = proxy_v;
    if (nregs > 3u) fill_undef_regs(new_regs, 3u, nregs);
    nxt->saved_ip = ret_ip; nxt->saved_regs = regs; nxt->saved_ics = ics;
    nxt->regs = new_regs; nxt->closure = trap_v; nxt->this_val = PTAG_OBJECT | (uint64_t)handler;
    uint64_t fmeta = (uint64_t)fn_id | ((uint64_t)nregs << 32) | ((uint64_t)dst << 48) | ((uint64_t)call_len << 56);
    memcpy(&nxt->fn_id, &fmeta, 8);
    nxt->argc = 3u; nxt->mod_id = cl_mod;
    *out_nxt = nxt; *out_code = fm->code;
    return 1;
}

static __attribute__((noinline)) int ibex_try_array_push_empty_sv(
    VmState *vm, uint8_t *cage, uint32_t arr_off, uint8_t *ar, uint32_t meta, uint64_t vv
) {
    uint32_t sv;
    if (vm->gc_stress || !pack_sv_noalloc(vv, &sv) || vm->nursery_ptr + 32u > vm->nursery_end) return 0;
    uint32_t noff = vm->nursery_ptr; vm->nursery_ptr = noff + 32u;
    uint8_t *nst = cage + noff;
    uint64_t nh0 = (uint64_t)CELL_SV_ARRAY | (4ull << 32), nh1 = 1ull;
    uint64_t nh2 = (uint64_t)sv | ((uint64_t)SV_EMPTY << 32);
    uint64_t nh3 = (uint64_t)SV_EMPTY | ((uint64_t)SV_EMPTY << 32);
    memcpy(nst, &nh0, 8); memcpy(nst + 8, &nh1, 8); memcpy(nst + 16, &nh2, 8); memcpy(nst + 24, &nh3, 8);
    uint32_t nmeta = (meta & 0xffffu) | (1u << 16), one = 1u;
    memcpy(ar, &nmeta, 4); memcpy(ar + 4, &one, 4); memcpy(ar + 12, &noff, 4);
    check_write_barrier(vm, cage, arr_off, noff);
    return 1;
}

static __attribute__((noinline)) int ibex_try_get_args_idx(
    const VmState *vm,
    const uint8_t *cage,
    const uint8_t *obj,
    uint32_t meta,
    uint32_t sh,
    uint32_t idx,
    uint64_t *out_val
) {
    uint32_t icap = meta >> 16;
    if ((meta & FLAG_OBJ_NON_CONFIG) == 0u || sh == 0u || icap < 5u || icap > 20u) return 0;
    uint32_t alen = icap - 4u;
    if (idx < alen && vm->args_shapes[alen] == sh) {
        uint32_t sv; memcpy(&sv, obj + 16 + (size_t)idx * 4u, 4); *out_val = unpack_sv(cage, sv); return 1;
    }
    return 0;
}

static __attribute__((noinline)) int ibex_try_obj_get_length(
    const VmState *vm, const uint8_t *cage, const uint8_t *obj, uint32_t meta, uint64_t *out_val
) {
    uint32_t sh; memcpy(&sh, obj + 4, 4);
    if (sh == 0u) return 0;
    uint32_t icap = meta >> 16;
    if ((meta & FLAG_OBJ_NON_CONFIG) != 0u && icap >= 4u && icap <= 20u && vm->args_shapes[icap - 4u] == sh) {
        uint32_t sv; memcpy(&sv, obj + 16 + (size_t)(icap - 4u) * 4u, 4);
        *out_val = unpack_sv(cage, sv);
        return 1;
    }
    uint32_t sl = 0xffffffffu;
    if (vm->obj_len_shapes[0] == sh) sl = vm->obj_len_slots[0];
    else if (vm->obj_len_shapes[1] == sh) sl = vm->obj_len_slots[1];
    else if (vm->obj_len_shapes[2] == sh) sl = vm->obj_len_slots[2];
    else if (vm->obj_len_shapes[3] == sh) sl = vm->obj_len_slots[3];
    if (sl < (meta >> 16)) {
        uint32_t sv; memcpy(&sv, obj + 16 + (size_t)sl * 4u, 4);
        *out_val = unpack_sv(cage, sv);
        return 1;
    }
    return ibex_try_mega_get_key(vm, cage, obj, meta, sh, 0xffffffffu, out_val);
}

IBEX_ALWAYS_INLINE FuncExecMeta *ctor_target(
    VmState *vm, const uint8_t *cage, uint64_t callee_v, uint32_t *id, uint32_t *shape, uint32_t *proto
) {
    if (__builtin_expect(vm->gc_stress || vm->nursery_ptr + 64u > vm->nursery_end
        || (callee_v & PTAG_MASK) != PTAG_OBJECT, 0)) return NULL;
    const uint8_t *cl = cage + (uint32_t)callee_v;
    uint64_t cl_hdr; memcpy(&cl_hdr, cl, 8);
    if (__builtin_expect((uint8_t)cl_hdr != CELL_CLOSURE, 0)) return NULL;
    uint32_t inst_sh, cl_props, cl_mod;
    memcpy(&inst_sh, cl + 12, 4);
    memcpy(&cl_props, cl + 16, 4);
    memcpy(&cl_mod, cl + 20, 4);
    if (__builtin_expect(inst_sh == 0u || cl_props == 0u || cl_mod != vm->cur_module_id, 0)) return NULL;
    uint32_t proto_v;
    if (__builtin_expect(!ctor_proto_offset(vm, cage, cl_props, &proto_v), 0)) return NULL;
    uint32_t fn_id = (uint32_t)(cl_hdr >> 32);
    if (__builtin_expect(fn_id >= vm->num_funcs, 0)) return NULL;
    FuncExecMeta *fm = &vm->funcs[fn_id];
    if (__builtin_expect((fm->flags & FUNC_FLAG_NON_CONSTRUCTOR_MASK) != 0u, 0)) return NULL;
    *id = fn_id;
    *shape = inst_sh;
    *proto = proto_v;
    return fm;
}

#ifdef IBEX_JIT
IBEX_ALWAYS_INLINE uint8_t *ctor_allocate(VmState *vm, uint8_t *cage, uint32_t inst_sh, uint32_t proto_v) {
    uint32_t off = vm->nursery_ptr;
    vm->nursery_ptr = off + 64u;
    uint8_t *inst = cage + off;
    uint64_t iw0 = (uint64_t)(CELL_OBJECT | (12u << 16)) | ((uint64_t)inst_sh << 32);
    uint64_t iw1 = ((uint64_t)(uint32_t)proto_v) << 32;
    uint64_t emp2 = (uint64_t)SV_EMPTY | ((uint64_t)SV_EMPTY << 32);
    memcpy(inst, &iw0, 8);
    memcpy(inst + 8, &iw1, 8);
    for (size_t i = 16; i < 64; i += 8) memcpy(inst + i, &emp2, 8);
    return inst;
}

/* @ref LLP 0007.019#2.2 — a recent object append on this child
 * shape predicts only the backing kind. Preserve the full reservation
 * for the child and Array() before publishing either. */
IBEX_ALWAYS_INLINE int init_list_child(
    VmState *vm, uint8_t *cage, uint32_t saved, uint32_t shape, uint32_t proto
) {
    if (vm->nursery_end - saved < 136u || !shape) return 0;
    uint8_t *nested = ctor_allocate(vm, cage, shape, proto);
    uint32_t store = saved + 64u, array = store + 32u;
    const uint32_t backing[] = { CELL_SV_ARRAY, 4, 0, 0, SV_EMPTY, SV_EMPTY, SV_EMPTY, SV_EMPTY };
    const uint32_t list[] = { CELL_ARRAY | (1u << 16), 0, vm->array_proto, store, 0, vm->empty_shape_id };
    memcpy(cage + store, backing, sizeof backing);
    memcpy(cage + array, list, sizeof list);
    memcpy(nested + OFF_OBJ_SLOTS, &array, 4);
    vm->nursery_ptr = array + 24u;
    return 1;
}

#include "dispatch_initializer.h"

/* @ref LLP 0032.003#2.3 — the first two probes stay inline. */
static __attribute__((noinline)) struct JitLoop *next_loop(
    VmState *vm, uint16_t key, const uint8_t *base, const uint8_t *ip
) {
    struct JitLoop *loop = &vm->jit_loops[2u * vm->num_funcs + key - 1u];
    /* A decreasing link starts a contiguous tail ordered by descending
     * header. Retired entries keep both fields. The caller checks equality. */
    if (loop->alternate < key) {
        while (loop->alternate && ip < base + loop->header) --loop;
        return loop;
    }
    while (loop->alternate && ip != base + loop->header)
        loop = &vm->jit_loops[2u * vm->num_funcs + loop->alternate - 1u];
    return loop;
}

#endif

static __attribute__((noinline)) int ibex_try_construct_fast(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    uint64_t *regs,
    Pic4 *ics,
    const uint8_t *ret_ip,
    uint8_t dst,
    uint8_t base,
    uint64_t args_budget,
    CallFrame **out_nxt,
    const uint8_t **out_code
) {
    /* Share the existing argument word so threaded dispatch need not spill another register. */
    uint8_t argc = (uint8_t)args_budget;
    uint64_t callee_v = regs[base];
    uint32_t fn_id, inst_sh, proto;
    FuncExecMeta *fm = ctor_target(vm, cage, callee_v, &fn_id, &inst_sh, &proto);
    if (!fm) return 0;
    const uint8_t *code = fm->code;
    CallFrame *nxt = fp + 1;
    uint64_t *new_regs = regs + fp->num_regs;
    uint16_t nregs = fm->num_regs;
    uint16_t fregs = (uint32_t)argc > (uint32_t)nregs ? (uint16_t)argc : nregs;
    uint32_t icap = fm->ctor_inline_cap;
#ifdef IBEX_JIT
    /* @ref LLP 0032.002#2.1 — the prepared parent also requires 12 slots. */
    if ((can_init_constructor(fm) || fm->init_kind == INIT_PARENT_CALL)
        && vm->jit_fns && !fm->aot_fn) icap = 12u;
#endif
    if (__builtin_expect(icap == 0u || icap > 32u || (icap & 1u) != 0u, 0)) icap = 12u;
    uint32_t sz = 16u + icap * 4u;
    if (__builtin_expect(code == NULL || nxt >= vm->frames_end
        || vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sz
        || (size_t)(vm->reg_stack_end - new_regs) < (size_t)fregs, 0)) return 0;
    uint32_t off = vm->nursery_ptr;
#ifdef IBEX_JIT
    uint32_t budget = (uint32_t)(args_budget >> 8);
    /* @ref LLP 0007.019#2.2 — consume a single guest entry and keep the
     * normal post-construction path, including any immediately used fields. */
    if (argc == 2u && fm->init_kind == INIT_DIRECT && (fm->init_data & (1u << 30)) &&
        !fm->aot_fn && vm->jit_fns && !vm->jit_fns[fn_id] && budget > 1u &&
        ibex_init_pair(vm, fm, cage + off, inst_sh, proto, regs + base + 2)) {
        regs[dst] = PTAG_OBJECT | (uint64_t)off;
        *out_code = *ret_ip == OP_GET_BY_ID8
            ? init_updates(vm, cage, ics, regs, ret_ip, dst, vm->funcs + fp->fn_id) : ret_ip;
        return 2;
    }
#endif
    vm->nursery_ptr = off + sz;
    uint8_t *inst = cage + off;
    uint64_t iw0 = (uint64_t)(CELL_OBJECT | (icap << 16)) | ((uint64_t)inst_sh << 32);
    uint64_t iw1 = ((uint64_t)(uint32_t)proto) << 32;
    memcpy(inst, &iw0, 8);
    memcpy(inst + 8, &iw1, 8);
    init_empty_obj_slots(inst, icap);
#ifdef IBEX_JIT
    if (can_init_constructor(fm) && vm->jit_fns && !fm->aot_fn) {
        uint32_t ticks = ibex_try_initialize(vm, cage, fm, cage + off, inst_sh, nxt, regs + base + 2, argc,
                                            (size_t)(vm->reg_stack_end - new_regs) - fregs, budget);
        if (ticks) {
            regs[dst] = PTAG_OBJECT | (uint64_t)off;
            *out_code = *ret_ip == OP_GET_BY_ID8
                ? init_updates(vm, cage, ics, regs, ret_ip, dst, vm->funcs + fp->fn_id) : ret_ip;
            return 1 + (int)ticks;
        }
    }
#endif
    for (uint32_t _i = 0; _i < (uint32_t)argc; _i++) new_regs[_i] = regs[base + 2 + _i];
    if ((uint32_t)argc < nregs) fill_undef_regs(new_regs, argc, nregs);
    nxt->saved_ip = ret_ip;
    nxt->saved_regs = regs;
    nxt->saved_ics = ics;
    nxt->regs = new_regs;
    nxt->closure = callee_v;
    nxt->this_val = PTAG_OBJECT | (uint64_t)off;
    uint64_t fmeta = (uint64_t)fn_id | ((uint64_t)fregs << 32) | ((uint64_t)dst << 48) | ((uint64_t)OP_LEN_CONSTRUCT << 56);
    memcpy(&nxt->fn_id, &fmeta, 8);
    nxt->argc = argc;
    nxt->mod_id = vm->cur_module_id | 0x80000000u;
    *out_nxt = nxt;
    *out_code = code;
    return 1;
}

static __attribute__((noinline)) int ibex_try_call_super_fast(
    VmState *vm,
    const uint8_t *cage,
    CallFrame *fp,
    uint64_t *regs,
    Pic4 *ics,
    const uint8_t *ret_ip,
    uint8_t dst,
    uint16_t bid,
    uint8_t base,
    uint8_t argc,
    CallFrame **out_nxt,
    const uint8_t **out_code
) {
    if (__builtin_expect(argc < 2u, 0)) return 0;
    uint64_t callee_v = regs[base];
    uint64_t this_v = regs[base + 1];
    if (__builtin_expect((callee_v & PTAG_MASK) != PTAG_OBJECT || (this_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    const uint8_t *cl = cage + (uint32_t)callee_v;
    uint64_t cl_hdr; memcpy(&cl_hdr, cl, 8);
    if (__builtin_expect((uint8_t)cl_hdr != CELL_CLOSURE, 0)) return 0;
    uint32_t cl_mod; memcpy(&cl_mod, cl + 20, 4);
    if (__builtin_expect(cl_mod != vm->cur_module_id, 0)) return 0;
    uint32_t fn_id = (uint32_t)(cl_hdr >> 32);
    if (__builtin_expect(fn_id >= vm->num_funcs, 0)) return 0;
    FuncExecMeta *fm = &vm->funcs[fn_id];
    if (__builtin_expect((fm->flags & FUNC_FLAG_NON_CONSTRUCTOR_MASK) != 0u, 0)) return 0;
    const uint8_t *code = fm->code;
    if (__builtin_expect(code == NULL, 0)) return 0;
    uint64_t arg_buf[16];
    const uint64_t *call_args = NULL;
    uint32_t call_argc = 0u;
    if (bid == BID_CALL_SUPER) {
        call_argc = (uint32_t)argc - 2u;
        call_args = &regs[base + 2];
    } else if (bid == BID_CALL_SUPER_FORWARD) {
        uint32_t cnt = fp->argc;
        if (cnt > (uint32_t)fp->num_regs) cnt = (uint32_t)fp->num_regs;
        if (__builtin_expect(cnt > 16u, 0)) return 0;
        for (uint32_t i = 0u; i < cnt; i++) {
            uint64_t av = regs[i];
            if (__builtin_expect((av & PTAG_MASK) == PTAG_CELL, 0)) return 0;
            arg_buf[i] = av;
        }
        call_args = arg_buf;
        call_argc = cnt;
    } else {
        if (__builtin_expect(argc < 3u || (regs[base + 2] & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
        const uint8_t *arr = cage + (uint32_t)regs[base + 2];
        uint64_t ahdr; memcpy(&ahdr, arr, 8);
        uint32_t ameta = (uint32_t)ahdr, alen = (uint32_t)(ahdr >> 32);
        if (__builtin_expect((ameta & 0xffu) != CELL_ARRAY || alen > 16u, 0)) return 0;
        if (alen > 0u) {
            uint32_t st_off; memcpy(&st_off, arr + 12, 4);
            if (__builtin_expect(st_off == 0u, 0)) return 0;
            const uint8_t *st = cage + st_off;
            uint32_t st_len; memcpy(&st_len, st + 8, 4);
            if (__builtin_expect(alen > st_len, 0)) return 0;
            uint32_t ek = ameta >> 16;
            if (ek == 0u) {
                for (uint32_t i = 0u; i < alen; i++) {
                    double dv; memcpy(&dv, st + 16 + (size_t)i * 8u, 8);
                    arg_buf[i] = f64_to_u64(dv);
                }
            } else if (ek == 1u) {
                for (uint32_t i = 0u; i < alen; i++) {
                    uint32_t sv; memcpy(&sv, st + 16 + (size_t)i * 4u, 4);
                    arg_buf[i] = unpack_sv(cage, sv);
                }
            } else {
                return 0;
            }
        }
        call_args = arg_buf;
        call_argc = alen;
    }
    CallFrame *nxt = fp + 1;
    uint64_t *new_regs = regs + fp->num_regs;
    uint16_t nregs = fm->num_regs;
    uint16_t fregs = call_argc > (uint32_t)nregs ? (uint16_t)call_argc : nregs;
    if (__builtin_expect(nxt >= vm->frames_end
        || (size_t)(vm->reg_stack_end - new_regs) < (size_t)fregs, 0)) return 0;
    for (uint32_t i = 0u; i < call_argc; i++) new_regs[i] = call_args[i];
    if (call_argc < (uint32_t)nregs) fill_undef_regs(new_regs, call_argc, nregs);
    nxt->saved_ip = ret_ip;
    nxt->saved_regs = regs;
    nxt->saved_ics = ics;
    nxt->regs = new_regs;
    nxt->closure = callee_v;
    nxt->this_val = this_v;
    uint64_t fmeta = (uint64_t)fn_id | ((uint64_t)fregs << 32) | ((uint64_t)dst << 48) | ((uint64_t)OP_LEN_CALL_BUILTIN << 56);
    memcpy(&nxt->fn_id, &fmeta, 8);
    nxt->argc = call_argc;
    nxt->mod_id = cl_mod | 0xC0000000u;
    *out_nxt = nxt;
    *out_code = code;
    return 1;
}

/* Defined in `dispatch_fast_w26.c`; shared with `ibex_aot_call_native_or_hof`. */
extern int ibex_try_fn_call_fast(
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
);

/* Exposed for `ibex_aot_call_native_or_hof` so AOT shares bound-function forwarding. */
__attribute__((noinline)) int ibex_try_bound_fn_fast(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    uint64_t *regs,
    Pic4 *ics,
    const uint8_t *ret_ip,
    uint8_t dst,
    const uint8_t *nf,
    const uint64_t *call_args,
    uint32_t call_argc,
    CallFrame **out_nxt,
    const uint8_t **out_code,
    uint64_t *out_native_res
) {
    uint32_t cb_id; memcpy(&cb_id, nf + 12, 4);
    if (__builtin_expect(cb_id >= vm->num_bound_fn_fast, 0)) return 0;
    const BoundFnFast *bf = &vm->bound_fn_fast[cb_id];
    uint32_t tag = bf->tag;
    if (__builtin_expect(tag == 0u, 0)) return 0;
    if (tag == 4u) {
        return ibex_try_bound_promise_resolve_fast(vm, cage, (uint32_t)bf->target, call_args, call_argc, out_native_res);
    }
    uint32_t n_preset = tag - 1u;
    uint32_t total = n_preset + call_argc;
    if (__builtin_expect(total > 16u || (bf->target & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    uint64_t target = bf->target;
    uint64_t new_this = bf->this_arg;
    const uint8_t *tc = cage + (uint32_t)target;
    uint64_t thdr; memcpy(&thdr, tc, 8);
    uint8_t tk = (uint8_t)thdr;
    if (__builtin_expect(tk == CELL_CLOSURE, 1)) {
        uint32_t tmod; memcpy(&tmod, tc + 20, 4);
        if (tmod != vm->cur_module_id) return 0;
        uint32_t fn_id = (uint32_t)(thdr >> 32);
        if (__builtin_expect(fn_id >= vm->num_funcs, 0)) return 0;
        FuncExecMeta *fm = &vm->funcs[fn_id];
        if ((fm->flags & FUNC_FLAG_CLASS_CTOR) != 0u || fm->code == NULL) return 0;
        CallFrame *nxt = fp + 1;
        uint64_t *new_regs = regs + fp->num_regs;
        uint16_t nregs = fm->num_regs;
        uint16_t fregs = total > (uint32_t)nregs ? (uint16_t)total : nregs;
        if (nxt >= vm->frames_end || (size_t)(vm->reg_stack_end - new_regs) < (size_t)fregs) return 0;
        if (n_preset >= 1u) new_regs[0] = bf->arg0;
        if (n_preset >= 2u) new_regs[1] = bf->arg1;
        for (uint32_t _i = 0; _i < call_argc; _i++) new_regs[n_preset + _i] = call_args[_i];
        if (total < nregs) fill_undef_regs(new_regs, total, nregs);
        nxt->saved_ip = ret_ip;
        nxt->saved_regs = regs;
        nxt->saved_ics = ics;
        nxt->regs = new_regs;
        nxt->closure = target;
        nxt->this_val = new_this;
        uint64_t fmeta = (uint64_t)fn_id | ((uint64_t)fregs << 32) | ((uint64_t)dst << 48);
        memcpy(&nxt->fn_id, &fmeta, 8);
        nxt->argc = total;
        nxt->mod_id = tmod;
        *out_nxt = nxt;
        *out_code = fm->code;
        return 1;
    }
    if (tk == CELL_NATIVE_FN) {
        uint64_t abuf[16];
        if (n_preset >= 1u) abuf[0] = bf->arg0;
        if (n_preset >= 2u) abuf[1] = bf->arg1;
        for (uint32_t _i = 0; _i < call_argc; _i++) abuf[n_preset + _i] = call_args[_i];
        uint32_t tbid = (uint32_t)(thdr >> 32);
        if ((tbid == 131u || tbid == 132u) && (new_this & PTAG_MASK) == PTAG_OBJECT) {
            return ibex_try_fn_call_fast(vm, cage, fp, regs, ics, ret_ip, dst, new_this, abuf, total, tbid == 132u, out_nxt, out_code, out_native_res);
        }
        if (ibex_try_call_native_fast(vm, cage, tbid, new_this, abuf, total, out_native_res)) {
            return 2;
        }
    }
    return 0;
}

static __attribute__((noinline)) int ibex_try_mega_put(
    VmState *vm,
    uint8_t *cage,
    uint32_t obj_off,
    uint8_t *obj,
    uint32_t meta,
    uint32_t sh,
    uint16_t mod_str_id,
    uint64_t vv
) {
    uint32_t mkey = (vm->cur_module_id << 16) | (uint32_t)mod_str_id;
    return inline_mega_put_key(vm, cage, obj_off, obj, meta, sh, mkey, vv);
}

static __attribute__((noinline, cold)) int ibex_try_get_arr_str_idx(
    const VmState *vm,
    const uint8_t *cage,
    const uint8_t *obj,
    uint32_t meta,
    uint64_t kv,
    uint64_t *out_val
) {
    uint32_t idx;
    if (!parse_ascii_arr_idx(vm, cage, kv, &idx)) {
        const uint8_t *sc = cage + (uint32_t)kv;
        uint32_t sm; memcpy(&sm, sc, 4);
        const uint8_t *sd; uint32_t sl, sb;
        if ((sm & FLAG_TWO_BYTE) == 0u && str_raw_view(vm, cage, sc, sm, &sd, &sl, &sb)
            && sl == 6u && memcmp(sd, "length", 6) == 0) {
            uint32_t alen; memcpy(&alen, obj + 4, 4);
            *out_val = f64_to_u64((double)alen);
            return 1;
        }
        return 0;
    }
    uint32_t alen; memcpy(&alen, obj + 4, 4);
    if (idx >= alen) return 0;
    uint32_t st_off; memcpy(&st_off, obj + 12, 4);
    if (st_off == 0u) return 0;
    uint32_t st_len; memcpy(&st_len, cage + st_off + 8, 4);
    if (idx >= st_len) return 0;
    if ((meta >> 16) == 0u) {
        double dv; memcpy(&dv, cage + st_off + 16 + (size_t)idx * 8u, 8);
        *out_val = f64_to_u64(dv);
        return 1;
    }
    uint32_t sv; memcpy(&sv, cage + st_off + 16 + (size_t)idx * 4u, 4);
    if (sv == SV_EMPTY) return 0;
    *out_val = unpack_sv(cage, sv);
    return 1;
}

static __attribute__((noinline, cold)) int ibex_try_put_arr_str_idx(
    VmState *vm,
    uint8_t *cage,
    uint8_t *obj,
    uint32_t meta,
    uint64_t kv,
    uint64_t vv
) {
    if ((meta & (FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) != 0u) return 0;
    uint32_t idx;
    if (!parse_ascii_arr_idx(vm, cage, kv, &idx)) return 0;
    uint32_t alen; memcpy(&alen, obj + 4, 4);
    if (idx >= alen) return 0;
    uint32_t st_off; memcpy(&st_off, obj + 12, 4);
    if (st_off == 0u) return 0;
    uint16_t ek = (uint16_t)(meta >> 16);
    if (ek == 0u && vv < FIRST_TAG_BITS) {
        uint32_t da_len; memcpy(&da_len, cage + st_off + 8, 4);
        if (idx < da_len) {
            double dv = u64_to_f64(vv);
            memcpy(cage + st_off + 16 + (size_t)idx * 8u, &dv, 8);
            return 1;
        }
    } else if (ek == 1u) {
        uint8_t *sva = cage + st_off;
        uint32_t sv_cap, sv_len, sv;
        memcpy(&sv_cap, sva + 4, 4);
        memcpy(&sv_len, sva + 8, 4);
        if (idx < sv_len && idx < sv_cap && try_pack_sv_fast(vm, cage, vv, &sv)) {
            memcpy(sva + 16 + (size_t)idx * 4u, &sv, 4);
            check_write_barrier(vm, cage, st_off, sv);
            return 1;
        }
    }
    return 0;
}

static __attribute__((noinline, cold)) int ibex_try_get_by_val_sym(
    const VmState *vm,
    const uint8_t *cage,
    uint64_t ov,
    uint64_t kv,
    uint64_t *out_val
) {
    uint32_t sym_id = (uint32_t)kv;
    if (__builtin_expect(sym_id >= 0x7fffffffu, 0)) return 0;
    uint32_t mkey = sym_id | 0x80000000u;
    const uint8_t *o = cage + (uint32_t)ov;
    uint64_t hdr; memcpy(&hdr, o, 8);
    uint32_t meta = (uint32_t)hdr, kind = meta & 0xffu;
    if (kind == CELL_OBJECT) {
        uint32_t sh = (uint32_t)(hdr >> 32);
        /* @ref LLP 0007.018#21-iterator-symboliterator-synthetic-shapes-multi-arg-objectassign--stringprototypevalueof-dispatchc-pic_cachers-dispatch_fast_extrac-dispatch_fast_w16c-dispatch_nativec — per-prototype synthetic shape for iter_obj_shape */
        if (__builtin_expect(sh == vm->iter_obj_shape && sh != 0u, 0)) {
            uint32_t iproto; memcpy(&iproto, o + 12, 4);
            if (iproto == 0u || iproto >= 0x40000000u) return 0;
            return ibex_try_mega_get_key(vm, cage, NULL, 0u, 0x80000000u | iproto, mkey, out_val) == 1;
        }
        return ibex_try_mega_get_key(vm, cage, o, meta, sh, mkey, out_val) == 1;
    } else if (kind == CELL_ARRAY) {
        uint32_t proto, props; memcpy(&proto, o + 8, 4); memcpy(&props, o + 16, 4);
        if (props == 0u && proto == vm->array_proto) {
            return ibex_try_mega_get_key(vm, cage, NULL, 0u, SYNTH_SHAPE_ARRAY, mkey, out_val) == 1;
        }
    } else if (kind == CELL_MAP) {
        uint32_t proto, props; memcpy(&proto, o + 8, 4); memcpy(&props, o + 16, 4);
        if (props == 0u && proto != 0u) {
            uint32_t s = (proto == vm->map_proto) ? SYNTH_SHAPE_MAP : (proto < 0x3fffff00u ? (0xc0000000u | proto) : 0u);
            if (s != 0u) return ibex_try_mega_get_key(vm, cage, NULL, 0u, s, mkey, out_val) == 1;
        }
    } else if (kind == CELL_SET) {
        uint32_t proto, props; memcpy(&proto, o + 8, 4); memcpy(&props, o + 16, 4);
        if (props == 0u && proto != 0u) {
            uint32_t s = (proto == vm->set_proto) ? SYNTH_SHAPE_SET : (proto < 0x3fffff00u ? (0xc0000001u | proto) : 0u);
            if (s != 0u) return ibex_try_mega_get_key(vm, cage, NULL, 0u, s, mkey, out_val) == 1;
        }
    }
    return 0;
}

static __attribute__((noinline)) int ibex_try_call_prop_mega_get(
    const VmState *vm,
    const uint8_t *cage,
    uint64_t ov,
    uint16_t mod_str_id,
    uint64_t *out_val
) {
    if ((ov & PTAG_MASK) == PTAG_OBJECT) {
        const uint8_t *mo = cage + (uint32_t)ov;
        uint64_t mhdr; memcpy(&mhdr, mo, 8);
        uint32_t mm = (uint32_t)mhdr, mk = mm & 0xffu;
        if (mk == CELL_OBJECT) return ibex_try_mega_get(vm, cage, mo, mm, (uint32_t)(mhdr >> 32), mod_str_id, out_val) == 1;
        if (mk == CELL_ARRAY) {
            // @ref LLP 0031.007#charge — the ordinary array probe also missed.
            if (ibex_may_defer_fill_lookup(vm, ov)) return 0;
            uint32_t mp, mpr; memcpy(&mp, mo + 8, 4); memcpy(&mpr, mo + 16, 4);
            if (mpr == 0u && mp == vm->array_proto) return ibex_try_mega_get(vm, cage, NULL, 0u, SYNTH_SHAPE_ARRAY, mod_str_id, out_val) == 1;
        }
    } else if ((ov & PTAG_MASK) == PTAG_STRING) {
        return ibex_try_mega_get(vm, cage, NULL, 0u, SYNTH_SHAPE_STRING, mod_str_id, out_val) == 1;
    }
    return 0;
}

typedef struct {const uint8_t *pc;uint32_t budget;} TailResult;
struct TailTable;
typedef TailResult (__attribute__((preserve_none)) *TailOp)(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table);
struct TailTable {TailOp ops[256];};
#define RETURN_TO_VM() return (TailResult){ip,budget}
#define TAIL_NEXT(next_) do {ip=(next_); __attribute__((musttail)) return table->ops[*ip](ip,regs,cage,ics,vm,fp,budget,table);}while(0)
#define ADVANCE(op) TAIL_NEXT(ip+OP_LEN_##op)
#define TAKE(rel,tick) do {if(tick){if(budget<=1u) RETURN_TO_VM();--budget;}TAIL_NEXT(ip+(rel));}while(0)
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_UNHANDLED(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
RETURN_TO_VM();
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_MOV(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = regs[ip[2]];
 ADVANCE(MOV);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_ONE(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = UINT64_C(0x3ff0000000000000);
 ADVANCE(LOAD_ONE);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_ZERO(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = 0;
 ADVANCE(LOAD_ZERO);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_NULL(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = ETAG_NULL;
 ADVANCE(LOAD_NULL);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_UNDEF(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = ETAG_UNDEFINED;
 ADVANCE(LOAD_UNDEF);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_TRUE(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = ETAG_TRUE;
 ADVANCE(LOAD_TRUE);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_FALSE(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = ETAG_FALSE;
 ADVANCE(LOAD_FALSE);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_THIS(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = fp->this_val;
 ADVANCE(LOAD_THIS);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_GLOBAL(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = PTAG_OBJECT | vm->global_obj;
 ADVANCE(LOAD_GLOBAL);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_I8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = f64_to_u64((double)(int8_t)ip[2]);
 ADVANCE(LOAD_I8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_I16(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = f64_to_u64((double)rd_i16(ip+2));
 ADVANCE(LOAD_I16);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_I32(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = f64_to_u64((double)rd_i32(ip+2));
 ADVANCE(LOAD_I32);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_CONST_F64(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
regs[ip[1]] = f64_to_u64(vm->consts[rd_u16(ip+2)]);
 ADVANCE(LOAD_CONST_F64);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_STR8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint32_t s=vm->mod_strings[ip[2]]; if (!s) RETURN_TO_VM(); regs[ip[1]]=PTAG_STRING | s;
 ADVANCE(LOAD_STR8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_STR16(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint32_t s=vm->mod_strings[rd_u16(ip+2)]; if (!s) RETURN_TO_VM(); regs[ip[1]]=PTAG_STRING | s;
 ADVANCE(LOAD_STR16);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_ADD(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]], b=regs[ip[3]]; if (!((a<FIRST_TAG_BITS) & (b<FIRST_TAG_BITS))) RETURN_TO_VM(); regs[ip[1]]=f64_to_u64(u64_to_f64(a) + u64_to_f64(b));
 ADVANCE(ADD);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_ADD_N(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]], b=regs[ip[3]]; if (!((a<FIRST_TAG_BITS) & (b<FIRST_TAG_BITS))) RETURN_TO_VM(); regs[ip[1]]=f64_to_u64(u64_to_f64(a) + u64_to_f64(b));
 ADVANCE(ADD_N);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_SUB(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]], b=regs[ip[3]]; if (!((a<FIRST_TAG_BITS) & (b<FIRST_TAG_BITS))) RETURN_TO_VM(); regs[ip[1]]=f64_to_u64(u64_to_f64(a) - u64_to_f64(b));
 ADVANCE(SUB);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_SUB_N(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]], b=regs[ip[3]]; if (!((a<FIRST_TAG_BITS) & (b<FIRST_TAG_BITS))) RETURN_TO_VM(); regs[ip[1]]=f64_to_u64(u64_to_f64(a) - u64_to_f64(b));
 ADVANCE(SUB_N);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_MUL(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]], b=regs[ip[3]]; if (!((a<FIRST_TAG_BITS) & (b<FIRST_TAG_BITS))) RETURN_TO_VM(); regs[ip[1]]=f64_to_u64(u64_to_f64(a) * u64_to_f64(b));
 ADVANCE(MUL);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_MUL_N(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]], b=regs[ip[3]]; if (!((a<FIRST_TAG_BITS) & (b<FIRST_TAG_BITS))) RETURN_TO_VM(); regs[ip[1]]=f64_to_u64(u64_to_f64(a) * u64_to_f64(b));
 ADVANCE(MUL_N);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_DIV(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]], b=regs[ip[3]]; if (!((a<FIRST_TAG_BITS) & (b<FIRST_TAG_BITS))) RETURN_TO_VM(); regs[ip[1]]=f64_to_u64(u64_to_f64(a) / u64_to_f64(b));
 ADVANCE(DIV);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_DIV_N(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]], b=regs[ip[3]]; if (!((a<FIRST_TAG_BITS) & (b<FIRST_TAG_BITS))) RETURN_TO_VM(); regs[ip[1]]=f64_to_u64(u64_to_f64(a) / u64_to_f64(b));
 ADVANCE(DIV_N);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_NEG(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]]; if (a>=FIRST_TAG_BITS) RETURN_TO_VM(); double x=u64_to_f64(a); regs[ip[1]]=f64_to_u64(-x);
 ADVANCE(NEG);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_ADD_I8_N(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]]; if (a>=FIRST_TAG_BITS) RETURN_TO_VM(); double x=u64_to_f64(a); regs[ip[1]]=f64_to_u64(x+(double)(int8_t)ip[3]);
 ADVANCE(ADD_I8_N);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_BIT_AND_I8_N(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]]; if (a>=FIRST_TAG_BITS) RETURN_TO_VM(); double x=u64_to_f64(a); regs[ip[1]]=f64_to_u64((double)(js_to_i32(x) & (int32_t)(int8_t)ip[3]));
 ADVANCE(BIT_AND_I8_N);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_SHL_I8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]]; if (a>=FIRST_TAG_BITS) RETURN_TO_VM(); double x=u64_to_f64(a); regs[ip[1]]=f64_to_u64((double)(int32_t)((uint32_t)js_to_i32(x) << (ip[3]&31u)));
 ADVANCE(SHL_I8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_SHR_I8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]]; if (a>=FIRST_TAG_BITS) RETURN_TO_VM(); double x=u64_to_f64(a); regs[ip[1]]=f64_to_u64((double)(js_to_i32(x) >> (ip[3]&31u)));
 ADVANCE(SHR_I8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_USHR_I8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[2]]; if (a>=FIRST_TAG_BITS) RETURN_TO_VM(); double x=u64_to_f64(a); regs[ip[1]]=f64_to_u64((double)((uint32_t)js_to_i32(x) >> (ip[3]&31u)));
 ADVANCE(USHR_I8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JMP8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
int delta=(int8_t)ip[1]; TAKE(delta,delta<=0);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JLESS8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]],b=regs[ip[2]]; if (!((a<FIRST_TAG_BITS)&(b<FIRST_TAG_BITS))) RETURN_TO_VM(); if (u64_to_f64(a)<u64_to_f64(b)) {int delta=(int8_t)ip[3]; TAKE(delta,delta<=0);}
 ADVANCE(JLESS8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JLESS_N8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]],b=regs[ip[2]]; if (!((a<FIRST_TAG_BITS)&(b<FIRST_TAG_BITS))) RETURN_TO_VM(); if (u64_to_f64(a)<u64_to_f64(b)) {int delta=(int8_t)ip[3]; TAKE(delta,delta<=0);}
 ADVANCE(JLESS_N8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JLE_N8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]],b=regs[ip[2]]; if (!((a<FIRST_TAG_BITS)&(b<FIRST_TAG_BITS))) RETURN_TO_VM(); if (u64_to_f64(a)<=u64_to_f64(b)) {int delta=(int8_t)ip[3]; TAKE(delta,delta<=0);}
 ADVANCE(JLE_N8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JSTRICT_EQ8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]],b=regs[ip[2]]; unsigned equal;
    if ((a<FIRST_TAG_BITS)&(b<FIRST_TAG_BITS)) equal=u64_to_f64(a)==u64_to_f64(b);
    else if (a==b) equal=1u;
    else if ((a&PTAG_MASK)==(b&PTAG_MASK) && ((a&PTAG_MASK)==PTAG_STRING || (a&PTAG_MASK)==PTAG_BIGINT)) RETURN_TO_VM();
    else equal=0u; if (equal) {int delta=(int8_t)ip[3]; TAKE(delta,delta<=0);}
 ADVANCE(JSTRICT_EQ8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JSTRICT_NEQ8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]],b=regs[ip[2]]; unsigned equal;
    if ((a<FIRST_TAG_BITS)&(b<FIRST_TAG_BITS)) equal=u64_to_f64(a)==u64_to_f64(b);
    else if (a==b) equal=1u;
    else if ((a&PTAG_MASK)==(b&PTAG_MASK) && ((a&PTAG_MASK)==PTAG_STRING || (a&PTAG_MASK)==PTAG_BIGINT)) RETURN_TO_VM();
    else equal=0u; if (!equal) {int delta=(int8_t)ip[3]; TAKE(delta,delta<=0);}
 ADVANCE(JSTRICT_NEQ8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JTRUE8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t value=regs[ip[1]]; if ((value&PTAG_MASK)==PTAG_BIGINT) RETURN_TO_VM(); int v=inline_truthy(vm,cage,value); if (v) {int delta=(int8_t)ip[2]; TAKE(delta,delta<=0);}
 ADVANCE(JTRUE8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JFALSE8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t value=regs[ip[1]]; if ((value&PTAG_MASK)==PTAG_BIGINT) RETURN_TO_VM(); int v=inline_truthy(vm,cage,value); if (!v) {int delta=(int8_t)ip[2]; TAKE(delta,delta<=0);}
 ADVANCE(JFALSE8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JNULLISH8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t value=regs[ip[1]]; int v=value==ETAG_NULL || value==ETAG_UNDEFINED; if (v) {int delta=(int8_t)ip[2]; TAKE(delta,delta<=0);}
 ADVANCE(JNULLISH8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JNOT_NULLISH8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t value=regs[ip[1]]; int v=value==ETAG_NULL || value==ETAG_UNDEFINED; if (!v) {int delta=(int8_t)ip[2]; TAKE(delta,delta<=0);}
 ADVANCE(JNOT_NULLISH8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JSTRICT_EQ_I8_8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]]; if ((a<FIRST_TAG_BITS && u64_to_f64(a)==(double)(int8_t)ip[2])) { int delta=(int8_t)ip[3]; TAKE(delta,delta<=0); }
 ADVANCE(JSTRICT_EQ_I8_8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JSTRICT_NEQ_I8_8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]]; if (!(a<FIRST_TAG_BITS && u64_to_f64(a)==(double)(int8_t)ip[2])) { int delta=(int8_t)ip[3]; TAKE(delta,delta<=0); }
 ADVANCE(JSTRICT_NEQ_I8_8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_INC_AND_JLESS_N8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]],b=regs[ip[2]]; if (!((a<FIRST_TAG_BITS)&(b<FIRST_TAG_BITS)) || budget<=1u) RETURN_TO_VM(); double x=u64_to_f64(a)+1.0; regs[ip[1]]=f64_to_u64(x); if(x<u64_to_f64(b)) {int delta=(int8_t)ip[3]; TAKE(delta,1);}
 ADVANCE(INC_AND_JLESS_N8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JMP(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
int delta=rd_i16(ip+1); TAKE(delta,delta<=0);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JLESS(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]],b=regs[ip[2]]; if (!((a<FIRST_TAG_BITS)&(b<FIRST_TAG_BITS))) RETURN_TO_VM(); if (u64_to_f64(a)<u64_to_f64(b)) {int delta=rd_i16(ip+3); TAKE(delta,delta<=0);}
 ADVANCE(JLESS);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JLESS_N(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]],b=regs[ip[2]]; if (!((a<FIRST_TAG_BITS)&(b<FIRST_TAG_BITS))) RETURN_TO_VM(); if (u64_to_f64(a)<u64_to_f64(b)) {int delta=rd_i16(ip+3); TAKE(delta,delta<=0);}
 ADVANCE(JLESS_N);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JLE_N(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]],b=regs[ip[2]]; if (!((a<FIRST_TAG_BITS)&(b<FIRST_TAG_BITS))) RETURN_TO_VM(); if (u64_to_f64(a)<=u64_to_f64(b)) {int delta=rd_i16(ip+3); TAKE(delta,delta<=0);}
 ADVANCE(JLE_N);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JSTRICT_EQ(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]],b=regs[ip[2]]; unsigned equal;
    if ((a<FIRST_TAG_BITS)&(b<FIRST_TAG_BITS)) equal=u64_to_f64(a)==u64_to_f64(b);
    else if (a==b) equal=1u;
    else if ((a&PTAG_MASK)==(b&PTAG_MASK) && ((a&PTAG_MASK)==PTAG_STRING || (a&PTAG_MASK)==PTAG_BIGINT)) RETURN_TO_VM();
    else equal=0u; if (equal) {int delta=rd_i16(ip+3); TAKE(delta,delta<=0);}
 ADVANCE(JSTRICT_EQ);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JSTRICT_NEQ(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]],b=regs[ip[2]]; unsigned equal;
    if ((a<FIRST_TAG_BITS)&(b<FIRST_TAG_BITS)) equal=u64_to_f64(a)==u64_to_f64(b);
    else if (a==b) equal=1u;
    else if ((a&PTAG_MASK)==(b&PTAG_MASK) && ((a&PTAG_MASK)==PTAG_STRING || (a&PTAG_MASK)==PTAG_BIGINT)) RETURN_TO_VM();
    else equal=0u; if (!equal) {int delta=rd_i16(ip+3); TAKE(delta,delta<=0);}
 ADVANCE(JSTRICT_NEQ);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JTRUE(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t value=regs[ip[1]]; if ((value&PTAG_MASK)==PTAG_BIGINT) RETURN_TO_VM(); int v=inline_truthy(vm,cage,value); if (v) {int delta=rd_i16(ip+2); TAKE(delta,delta<=0);}
 ADVANCE(JTRUE);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JFALSE(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t value=regs[ip[1]]; if ((value&PTAG_MASK)==PTAG_BIGINT) RETURN_TO_VM(); int v=inline_truthy(vm,cage,value); if (!v) {int delta=rd_i16(ip+2); TAKE(delta,delta<=0);}
 ADVANCE(JFALSE);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JNULLISH(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t value=regs[ip[1]]; int v=value==ETAG_NULL || value==ETAG_UNDEFINED; if (v) {int delta=rd_i16(ip+2); TAKE(delta,delta<=0);}
 ADVANCE(JNULLISH);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JNOT_NULLISH(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t value=regs[ip[1]]; int v=value==ETAG_NULL || value==ETAG_UNDEFINED; if (!v) {int delta=rd_i16(ip+2); TAKE(delta,delta<=0);}
 ADVANCE(JNOT_NULLISH);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JSTRICT_EQ_I8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]]; if ((a<FIRST_TAG_BITS && u64_to_f64(a)==(double)(int8_t)ip[2])) { int delta=rd_i16(ip+3); TAKE(delta,delta<=0); }
 ADVANCE(JSTRICT_EQ_I8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_JSTRICT_NEQ_I8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]]; if (!(a<FIRST_TAG_BITS && u64_to_f64(a)==(double)(int8_t)ip[2])) { int delta=rd_i16(ip+3); TAKE(delta,delta<=0); }
 ADVANCE(JSTRICT_NEQ_I8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_INC_AND_JLESS_N(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t a=regs[ip[1]],b=regs[ip[2]]; if (!((a<FIRST_TAG_BITS)&(b<FIRST_TAG_BITS)) || budget<=1u) RETURN_TO_VM(); double x=u64_to_f64(a)+1.0; regs[ip[1]]=f64_to_u64(x); if(x<u64_to_f64(b)) {int delta=rd_i16(ip+3); TAKE(delta,1);}
 ADVANCE(INC_AND_JLESS_N);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_LOAD_CELL(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint32_t slot; memcpy(&slot,cage+(uint32_t)regs[ip[2]]+OFF_UPVAL_VALUE,4); regs[ip[1]]=unpack_sv(cage,slot);
 ADVANCE(LOAD_CELL);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_GET_BY_ID8(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t value=regs[ip[2]]; if ((value&PTAG_MASK)!=PTAG_OBJECT) RETURN_TO_VM(); uint8_t *slot=own_inline_slot(cage+(uint32_t)value,ics+ip[4]); if (!slot) RETURN_TO_VM(); uint32_t sv; memcpy(&sv,slot,4); if (sv==SV_EMPTY) RETURN_TO_VM(); regs[ip[1]]=unpack_sv(cage,sv);
 ADVANCE(GET_BY_ID8);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_GET_BY_ID(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t value=regs[ip[2]]; if ((value&PTAG_MASK)!=PTAG_OBJECT) RETURN_TO_VM(); uint8_t *slot=own_inline_slot(cage+(uint32_t)value,ics+ip[5]); if (!slot) RETURN_TO_VM(); uint32_t sv; memcpy(&sv,slot,4); if (sv==SV_EMPTY) RETURN_TO_VM(); regs[ip[1]]=unpack_sv(cage,sv);
 ADVANCE(GET_BY_ID);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_GET_LENGTH(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t v=regs[ip[2]]; uint32_t len; if ((v&PTAG_MASK)==PTAG_STRING) memcpy(&len,cage+(uint32_t)v+4,4); else if ((v&PTAG_MASK)==PTAG_OBJECT && cage[(uint32_t)v]==CELL_ARRAY) memcpy(&len,cage+(uint32_t)v+4,4); else RETURN_TO_VM(); regs[ip[1]]=f64_to_u64((double)len);
 ADVANCE(GET_LENGTH);
}
static __attribute__((noinline)) __attribute__((preserve_none)) TailResult thread_GET_BY_VAL(const uint8_t *ip, uint64_t *regs, uint8_t *cage, Pic4 *ics, VmState *vm, CallFrame *fp, uint32_t budget, const struct TailTable *table) {
uint64_t v=regs[ip[2]],k=regs[ip[3]]; uint32_t i;
   if ((v&PTAG_MASK)!=PTAG_OBJECT || k>=UINT64_C(0x41e0000000000000) || !decode_nonnegative_index(u64_to_f64(k),&i)) RETURN_TO_VM();
   uint8_t *obj=cage+(uint32_t)v; uint64_t h; memcpy(&h,obj,8);
   uint32_t meta=(uint32_t)h; if(i>=(uint32_t)(h>>32)) RETURN_TO_VM();
   if((uint8_t)meta==CELL_ARRAY) {
     uint32_t storage;memcpy(&storage,obj+12,4);if(!storage) RETURN_TO_VM();
     uint8_t *st=cage+storage;uint32_t len;memcpy(&len,st+8,4);if(i>=len) RETURN_TO_VM();
     if ((meta>>16)==0u) {double x;memcpy(&x,st+16+(size_t)i*8,8);regs[ip[1]]=f64_to_u64(x);}
     else {uint32_t sv;memcpy(&sv,st+16+(size_t)i*4,4);if(sv==SV_EMPTY) RETURN_TO_VM();regs[ip[1]]=unpack_sv(cage,sv);}
   } else if((uint8_t)meta==CELL_TYPED_ARRAY) {uint64_t val;if(!inline_ta_get(vm,cage,obj,meta,i,&val)) RETURN_TO_VM();regs[ip[1]]=val;}
   else RETURN_TO_VM();
 ADVANCE(GET_BY_VAL);
}
static const struct TailTable tail_table={{[0 ... 255]=thread_UNHANDLED,
[OP_MOV]=thread_MOV,
[OP_LOAD_ONE]=thread_LOAD_ONE,
[OP_LOAD_ZERO]=thread_LOAD_ZERO,
[OP_LOAD_NULL]=thread_LOAD_NULL,
[OP_LOAD_UNDEF]=thread_LOAD_UNDEF,
[OP_LOAD_TRUE]=thread_LOAD_TRUE,
[OP_LOAD_FALSE]=thread_LOAD_FALSE,
[OP_LOAD_THIS]=thread_LOAD_THIS,
[OP_LOAD_GLOBAL]=thread_LOAD_GLOBAL,
[OP_LOAD_I8]=thread_LOAD_I8,
[OP_LOAD_I16]=thread_LOAD_I16,
[OP_LOAD_I32]=thread_LOAD_I32,
[OP_LOAD_CONST_F64]=thread_LOAD_CONST_F64,
[OP_LOAD_STR8]=thread_LOAD_STR8,
[OP_LOAD_STR16]=thread_LOAD_STR16,
[OP_ADD]=thread_ADD,
[OP_ADD_N]=thread_ADD_N,
[OP_SUB]=thread_SUB,
[OP_SUB_N]=thread_SUB_N,
[OP_MUL]=thread_MUL,
[OP_MUL_N]=thread_MUL_N,
[OP_DIV]=thread_DIV,
[OP_DIV_N]=thread_DIV_N,
[OP_NEG]=thread_NEG,
[OP_ADD_I8_N]=thread_ADD_I8_N,
[OP_BIT_AND_I8_N]=thread_BIT_AND_I8_N,
[OP_SHL_I8]=thread_SHL_I8,
[OP_SHR_I8]=thread_SHR_I8,
[OP_USHR_I8]=thread_USHR_I8,
[OP_JMP8]=thread_JMP8,
[OP_JLESS8]=thread_JLESS8,
[OP_JLESS_N8]=thread_JLESS_N8,
[OP_JLE_N8]=thread_JLE_N8,
[OP_JSTRICT_EQ8]=thread_JSTRICT_EQ8,
[OP_JSTRICT_NEQ8]=thread_JSTRICT_NEQ8,
[OP_JTRUE8]=thread_JTRUE8,
[OP_JFALSE8]=thread_JFALSE8,
[OP_JNULLISH8]=thread_JNULLISH8,
[OP_JNOT_NULLISH8]=thread_JNOT_NULLISH8,
[OP_JSTRICT_EQ_I8_8]=thread_JSTRICT_EQ_I8_8,
[OP_JSTRICT_NEQ_I8_8]=thread_JSTRICT_NEQ_I8_8,
[OP_INC_AND_JLESS_N8]=thread_INC_AND_JLESS_N8,
[OP_JMP]=thread_JMP,
[OP_JLESS]=thread_JLESS,
[OP_JLESS_N]=thread_JLESS_N,
[OP_JLE_N]=thread_JLE_N,
[OP_JSTRICT_EQ]=thread_JSTRICT_EQ,
[OP_JSTRICT_NEQ]=thread_JSTRICT_NEQ,
[OP_JTRUE]=thread_JTRUE,
[OP_JFALSE]=thread_JFALSE,
[OP_JNULLISH]=thread_JNULLISH,
[OP_JNOT_NULLISH]=thread_JNOT_NULLISH,
[OP_JSTRICT_EQ_I8]=thread_JSTRICT_EQ_I8,
[OP_JSTRICT_NEQ_I8]=thread_JSTRICT_NEQ_I8,
[OP_INC_AND_JLESS_N]=thread_INC_AND_JLESS_N,
[OP_LOAD_CELL]=thread_LOAD_CELL,
[OP_GET_BY_ID8]=thread_GET_BY_ID8,
[OP_GET_BY_ID]=thread_GET_BY_ID,
[OP_GET_LENGTH]=thread_GET_LENGTH,
[OP_GET_BY_VAL]=thread_GET_BY_VAL}};
#undef TAKE
#undef ADVANCE
#undef TAIL_NEXT
#undef RETURN_TO_VM
#if defined(IBEX_USE_CGOTO) && (defined(__clang__) || defined(__GNUC__))
#  define OP_LABEL(code, name) L_##name:
#  define NEXT_AT(next_ip) do { ip = (next_ip); goto *jt[*ip]; } while (0)
#else
#  define IBEX_PORTABLE_SWITCH 1
#  define OP_LABEL(code, name) case code:
#  define NEXT_AT(next_ip) do { ip = (next_ip); goto dispatch_top; } while (0)
#endif

#define PREP_SLOW() do { vm->cur_ip = ip; vm->fp = fp; vm->fuel_budget_left = budget; } while (0)

#define HANDLE_THROW(exc_val) \
    do { \
        vm->cur_ip = ip; \
        vm->fp = fp; \
        vm->fuel_budget_left = budget; \
        vm->exception = (exc_val); \
        goto L_handle_throw; \
    } while (0)

#define CHECK_SLOW_STATUS() \
    do { \
        cage = vm->cage_base; \
        budget = vm->fuel_budget_left; \
        if (__builtin_expect(vm->status != DISPATCH_OK, 0)) { \
            if (vm->status == DISPATCH_THROW) { \
                vm->cur_ip = ip; vm->fp = fp; vm->fuel_budget_left = budget; \
                goto L_handle_throw; \
            } \
            vm->fp = fp; \
            vm->fuel_budget_left = budget; \
            return vm->status; \
        } \
    } while (0)

#define REFILL_BUDGET_AT(target_ip) \
    do { ip = (target_ip); goto L_refill_budget; } while (0)

#ifdef IBEX_JIT
/* @ref LLP 0032.002#2.4 — selective compilation leaves most callees interpreted even with the JIT enabled */
#define IBEX_JIT_MAYBE_CALL(fn_id_, nxt_, code_) \
    if (vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH) { \
        IbexAotFn _jf = vm->jit_fns[(fn_id_)]; \
        if (__builtin_expect(_jf != NULL, 0)) { \
            slow_aot_fn = _jf; slow_aot_nxt = (nxt_); slow_aot_code = (code_); goto L_call_jit_slow; \
        } \
        uint16_t _hc = vm->jit_hotness[(fn_id_)]; \
        if (__builtin_expect(_hc != 0xffffu && --vm->jit_hotness[(fn_id_)] == 0u, 0)) { \
            slow_aot_fn = NULL; slow_aot_nxt = (nxt_); slow_aot_code = (code_); goto L_call_jit_slow; \
        } \
    }
#else
#define IBEX_JIT_MAYBE_CALL(fn_id_, nxt_, code_)
#endif

/* inline_prim_to_f64 is defined in dispatch_fast_inline.h (shared with ibex-aot). */

#ifdef IBEX_LASER_ARITH_DISPATCH
#define NUM_BINOP(op_id_, expr_) \
    do { \
        uint64_t _a = regs[ip[2]], _b = regs[ip[3]]; \
        ArithFastResult _lr = {0}; \
        (void)laser_arith_binop_fast((op_id_), _a, _b, &_lr); \
        if (__builtin_expect(_lr.handled == 1u, 1)) { \
            regs[ip[1]] = _lr.value; \
        } else { \
            double da, db; \
            if (__builtin_expect(inline_prim_to_f64(_a, &da) && inline_prim_to_f64(_b, &db), 1)) { \
                regs[ip[1]] = f64_to_u64(expr_); \
            } else { \
                PREP_SLOW(); \
                uint64_t _r = ibex_slow_num_binop(vm, (op_id_), _a, _b); \
                CHECK_SLOW_STATUS(); \
                regs[ip[1]] = _r; \
            } \
        } \
        NEXT_AT(ip + 4); \
    } while (0)

#define NUM_UNOP(op_id_, expr_) \
    do { \
        uint64_t _a = regs[ip[2]]; \
        ArithFastResult _lr = {0}; \
        (void)laser_arith_unop_fast((op_id_), _a, &_lr); \
        if (__builtin_expect(_lr.handled == 1u, 1)) { \
            regs[ip[1]] = _lr.value; \
        } else { \
            double da; \
            if (__builtin_expect(inline_prim_to_f64(_a, &da), 1)) { \
                regs[ip[1]] = f64_to_u64(expr_); \
            } else { \
                PREP_SLOW(); \
                uint64_t _r = ibex_slow_num_unop(vm, (op_id_), _a); \
                CHECK_SLOW_STATUS(); \
                regs[ip[1]] = _r; \
            } \
        } \
        NEXT_AT(ip + 3); \
    } while (0)
#else
#define NUM_BINOP(op_id_, expr_) \
    do { \
        uint64_t _a = regs[ip[2]], _b = regs[ip[3]]; \
        if (__builtin_expect((_a < FIRST_TAG_BITS) & (_b < FIRST_TAG_BITS), 1)) { \
            double da = u64_to_f64(_a), db = u64_to_f64(_b); \
            regs[ip[1]] = f64_to_u64(expr_); \
        } else { \
            double da, db; \
            if (__builtin_expect(inline_prim_to_f64(_a, &da) && inline_prim_to_f64(_b, &db), 1)) { \
                regs[ip[1]] = f64_to_u64(expr_); \
            } else { \
                PREP_SLOW(); \
                uint64_t _r = ibex_slow_num_binop(vm, (op_id_), _a, _b); \
                CHECK_SLOW_STATUS(); \
                regs[ip[1]] = _r; \
            } \
        } \
        NEXT_AT(ip + 4); \
    } while (0)

#define NUM_UNOP(op_id_, expr_) \
    do { \
        uint64_t _a = regs[ip[2]]; \
        if (__builtin_expect(_a < FIRST_TAG_BITS, 1)) { \
            double da = u64_to_f64(_a); \
            regs[ip[1]] = f64_to_u64(expr_); \
        } else { \
            double da; \
            if (__builtin_expect(inline_prim_to_f64(_a, &da), 1)) { \
                regs[ip[1]] = f64_to_u64(expr_); \
            } else { \
                PREP_SLOW(); \
                uint64_t _r = ibex_slow_num_unop(vm, (op_id_), _a); \
                CHECK_SLOW_STATUS(); \
                regs[ip[1]] = _r; \
            } \
        } \
        NEXT_AT(ip + 3); \
    } while (0)
#endif

#define TO_NUM(out_d, v_expr) \
    do { \
        uint64_t _tv = (v_expr); \
        if (__builtin_expect(_tv < FIRST_TAG_BITS, 1)) { \
            (out_d) = u64_to_f64(_tv); \
        } else { \
            PREP_SLOW(); \
            (out_d) = ibex_slow_to_number(vm, _tv); \
            CHECK_SLOW_STATUS(); \
        } \
    } while (0)

extern int ibex_try_array_hof_fast(VmState *vm, uint8_t *cage, CallFrame *fp, const uint8_t *ret_ip, uint32_t nbid, uint64_t arr_v, const uint64_t *args, uint32_t argc, uint32_t *io_budget, uint64_t *out_res);
extern int ibex_try_iter_next_closure_fast(VmState *vm, uint8_t *cage, CallFrame *fp, const uint8_t *ret_ip, uint64_t iter_v, uint64_t next_v, uint32_t *io_budget, uint64_t *out_val);
extern int ibex_try_push_proxy_apply_frame(VmState *vm, uint8_t *cage, CallFrame *fp, uint64_t *regs, Pic4 *ics, const uint8_t *ret_ip, uint8_t dst, uint64_t proxy_v, uint64_t this_v, const uint64_t *call_args, uint32_t call_argc, CallFrame **out_nxt, const uint8_t **out_code);
extern int ibex_try_coll_foreach_fast(VmState *vm, uint8_t *cage, CallFrame *fp, const uint8_t *ret_ip, uint32_t nbid, uint64_t col_v, const uint64_t *args, uint32_t argc, uint32_t *io_budget, uint64_t *out_res);

/* @ref LLP 0001#3.4 — stabilize handler placement as JIT helpers change size. */
#if defined(__x86_64__) && (defined(__clang__) || defined(__GNUC__))
#if defined(IBEX_JIT) && defined(__linux__)
__attribute__((aligned(4096)))
#else
__attribute__((aligned(64)))
#endif
#endif
int32_t ibex_dispatch_enter(
    VmState *vm,
    const uint8_t *ip,
    uint64_t *regs,
    uint8_t *cage,
    Pic4 *ics,
    uint32_t budget
) {
    CallFrame *fp = vm->fp;
#if defined(IBEX_JIT) && defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
    FuncExecMeta *frame_meta;
    uint32_t frame_id, frame_size, frame_argc;
    uint64_t *frame_regs;
    const uint8_t *frame_code;
#endif
    uint32_t slow_fn_id = 0u;
    uint64_t slow_callee = ETAG_UNDEFINED, slow_this = ETAG_UNDEFINED;
    uint64_t slow_abuf[3];
    const uint64_t *slow_args = NULL;
    uint32_t slow_argc = 0u;
    const uint8_t *slow_ret_ip = NULL;
    uint8_t slow_dst = 0u;
    IbexAotFn slow_aot_fn = NULL;
    CallFrame *slow_aot_nxt = NULL;
    const uint8_t *slow_aot_code = NULL;
    uint32_t sh_u32 = 0u;
    uint8_t sh_u8 = 0u;
    int32_t sh_rel = 0;
    const uint8_t *sh_next = NULL;
#if defined(IBEX_JIT) && defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
    /* @ref LLP 0032.002#2.1 — the prepared call published its throwing PC. */
    if (__builtin_expect(ip == NULL, 0)) goto L_handle_throw;
#endif
#ifndef IBEX_PORTABLE_SWITCH
    /* @ref LLP 0005.002#step-2--build-time-c-header-generation-cratesibex-vmbuildrs---out_diribex_isa_genh — generated dispatch table */
    static void *const fallback[256]=IBEX_DISPATCH_TABLE_INIT;
static void *const jt[256]={ 
    [0 ... 255] = &&L_bad, 
    [OP_RET] = &&L_ret, 
    [OP_RET_UNDEF] = &&L_ret_undef, 
    [OP_MOV] = &&tail_start, 
    [OP_LOAD_UNDEF] = &&tail_start, 
    [OP_LOAD_NULL] = &&tail_start, 
    [OP_LOAD_TRUE] = &&tail_start, 
    [OP_LOAD_FALSE] = &&tail_start, 
    [OP_LOAD_ZERO] = &&tail_start, 
    [OP_LOAD_I8] = &&tail_start, 
    [OP_LOAD_I32] = &&tail_start, 
    [OP_LOAD_CONST_F64] = &&tail_start, 
    [OP_LOAD_STR] = &&L_load_str, 
    [OP_LOAD_GLOBAL] = &&tail_start, 
    [OP_LOAD_THIS] = &&tail_start, 
    [OP_ADD] = &&tail_start, 
    [OP_ADD_N] = &&tail_start, 
    [OP_SUB] = &&tail_start, 
    [OP_SUB_N] = &&tail_start, 
    [OP_MUL] = &&tail_start, 
    [OP_MUL_N] = &&tail_start, 
    [OP_DIV] = &&tail_start, 
    [OP_DIV_N] = &&tail_start, 
    [OP_MOD] = &&L_mod, 
    [OP_NEG] = &&tail_start, 
    [OP_BIT_AND] = &&L_bit_and, 
    [OP_BIT_OR] = &&L_bit_or, 
    [OP_BIT_XOR] = &&L_bit_xor, 
    [OP_BIT_NOT] = &&L_bit_not, 
    [OP_SHL] = &&L_shl, 
    [OP_SHR] = &&L_shr, 
    [OP_USHR] = &&L_ushr, 
    [OP_NOT] = &&L_not_op, 
    [OP_TYPEOF] = &&L_typeof_op, 
    [OP_ADD_I8_N] = &&tail_start, 
    [OP_BIT_AND_I8_N] = &&tail_start, 
    [OP_EQ] = &&L_eq, 
    [OP_NEQ] = &&L_neq, 
    [OP_STRICT_EQ] = &&L_strict_eq, 
    [OP_STRICT_NEQ] = &&L_strict_neq, 
    [OP_LT] = &&L_lt, 
    [OP_LE] = &&L_le, 
    [OP_GT] = &&L_gt, 
    [OP_GE] = &&L_ge, 
    [OP_JMP] = &&tail_start, 
    [OP_JMP32] = &&L_jmp32, 
    [OP_JTRUE] = &&tail_start, 
    [OP_JFALSE] = &&tail_start, 
    [OP_JLESS] = &&tail_start, 
    [OP_JLESS_N] = &&tail_start, 
    [OP_JLE_N] = &&tail_start, 
    [OP_JSTRICT_EQ] = &&tail_start, 
    [OP_JSTRICT_NEQ] = &&tail_start, 
    [OP_INC_AND_JLESS_N] = &&tail_start, 
    [OP_NEW_OBJECT] = &&L_new_object, 
    [OP_NEW_OBJECT_WITH_BUFFER] = &&L_new_object_buf, 
    [OP_GET_BY_ID] = &&tail_start, 
    [OP_PUT_BY_ID] = &&L_put_by_id, 
    [OP_GET_GLOBAL_BY_ID] = &&L_get_global_by_id, 
    [OP_PUT_GLOBAL_BY_ID] = &&L_put_global_by_id, 
    [OP_GET_BY_VAL] = &&tail_start, 
    [OP_PUT_BY_VAL] = &&L_put_by_val, 
    [OP_NEW_ARRAY] = &&L_new_array, 
    [OP_NEW_ARRAY_WITH_BUFFER] = &&L_new_array_buf, 
    [OP_ARRAY_PUSH] = &&L_array_push, 
    [OP_GET_LENGTH] = &&tail_start, 
    [OP_PUT_OWN_BY_SLOT] = &&L_put_own_slot, 
    [OP_NEW_OBJECT_WITH_PROTO] = &&L_new_object_proto, 
    [OP_DELETE_BY_ID] = &&L_delete_by_id, 
    [OP_DELETE_BY_VAL] = &&L_delete_by_val, 
    [OP_NEW_CLOSURE] = &&L_new_closure, 
    [OP_SET_CLOSURE_UPVAL] = &&L_set_closure_upval, 
    [OP_GET_UPVAL] = &&L_get_upval, 
    [OP_NEW_CELL] = &&L_new_cell, 
    [OP_LOAD_CELL] = &&tail_start, 
    [OP_STORE_CELL] = &&L_store_cell, 
    [OP_CALL] = &&L_call, 
    [OP_CONSTRUCT] = &&L_construct, 
    [OP_CALL_BUILTIN] = &&L_call_builtin, 
    [OP_NEW_CLOSURE1] = &&L_new_closure1, 
    [OP_CALL0] = &&L_call0, 
    [OP_CALL1] = &&L_call1, 
    [OP_CALL2] = &&L_call2, 
    [OP_CALL3] = &&L_call3, 
    [OP_CALL_PROP0] = &&L_call_prop0, 
    [OP_NEW_REST_ARRAY] = &&L_new_rest_array, 
    [OP_THROW] = &&L_throw_op, 
    [OP_INSTANCE_OF] = &&L_instanceof_op, 
    [OP_IN] = &&L_in_op, 
    [OP_SHL_I8] = &&tail_start, 
    [OP_SHR_I8] = &&tail_start, 
    [OP_USHR_I8] = &&tail_start, 
    [OP_BIT_AND_U16_N] = &&L_bit_and_u16_n, 
    [OP_JSTRICT_EQ_I8] = &&tail_start, 
    [OP_JSTRICT_NEQ_I8] = &&tail_start, 
    [OP_CALL_PROP1] = &&L_call_prop1, 
    [OP_CALL_PROP2] = &&L_call_prop2, 
    [OP_LOAD_ONE] = &&tail_start, 
    [OP_LOAD_I16] = &&tail_start, 
    [OP_LOAD_STR8] = &&tail_start, 
    [OP_LOAD_STR16] = &&tail_start, 
    [OP_JMP8] = &&tail_start, 
    [OP_JTRUE8] = &&tail_start, 
    [OP_JFALSE8] = &&tail_start, 
    [OP_JLESS8] = &&tail_start, 
    [OP_JLESS_N8] = &&tail_start, 
    [OP_JLE_N8] = &&tail_start, 
    [OP_JSTRICT_EQ8] = &&tail_start, 
    [OP_JSTRICT_NEQ8] = &&tail_start, 
    [OP_INC_AND_JLESS_N8] = &&tail_start, 
    [OP_JSTRICT_EQ_I8_8] = &&tail_start, 
    [OP_JSTRICT_NEQ_I8_8] = &&tail_start, 
    [OP_GET_BY_ID8] = &&tail_start, 
    [OP_PUT_BY_ID8] = &&L_put_by_id8, 
    [OP_GET_GLOBAL_BY_ID8] = &&L_get_global_by_id8, 
    [OP_PUT_GLOBAL_BY_ID8] = &&L_put_global_by_id8, 
    [OP_CALL_PROP0_8] = &&L_call_prop0_8, 
    [OP_CALL_PROP1_8] = &&L_call_prop1_8, 
    [OP_CALL_PROP2_8] = &&L_call_prop2_8, 
    [OP_NEW_OBJECT_WITH_BUFFER8] = &&L_new_object_buf8, 
    [OP_NEW_ARRAY_WITH_BUFFER8] = &&L_new_array_buf8, 
    [OP_NEW_ARRAY8] = &&L_new_array8, 
    [OP_NEW_CLOSURE0] = &&L_new_closure0, 
    [OP_NEW_CLOSURE0_8] = &&L_new_closure0_8, 
    [OP_NEW_CLOSURE8] = &&L_new_closure8, 
    [OP_NEW_CLOSURE1_8] = &&L_new_closure1_8, 
    [OP_GET_UPVALS] = &&L_get_upvals, 
    [OP_JTYPEOF] = &&L_jtypeof, 
    [OP_JTYPEOF8] = &&L_jtypeof8, 
    [OP_THROW_ERROR] = &&L_throw_error, 
    [OP_THROW_ERROR8] = &&L_throw_error8, 
    [OP_ITER_OPEN] = &&L_iter_open, 
    [OP_ITER_NEXT] = &&L_iter_next, 
    [OP_ITER_NEXT8] = &&L_iter_next8, 
    [OP_ITER_CLOSE] = &&L_iter_close, 
    [OP_REQUIRE_OBJECT] = &&L_require_object, 
    [OP_GET_BY_IDX] = &&L_get_by_idx, 
    [OP_GET_BY_IDX16] = &&L_get_by_idx16, 
    [OP_PUT_BY_IDX] = &&L_put_by_idx, 
    [OP_PUT_BY_IDX16] = &&L_put_by_idx16, 
    [OP_JNULLISH] = &&tail_start, 
    [OP_JNULLISH8] = &&tail_start, 
    [OP_JNOT_NULLISH] = &&tail_start, 
    [OP_JNOT_NULLISH8] = &&tail_start, 
    [OP_CALL_THIS0] = &&L_call_this0, 
    [OP_CALL_THIS1] = &&L_call_this1, 
    [OP_CALL_THIS2] = &&L_call_this2, 
    [OP_DEFINE_OWN] = &&L_define_own, 
    [OP_INC_DEC] = &&L_inc_dec, 
};
goto *jt[*ip];
tail_start: {TailResult r=tail_table.ops[*ip](ip,regs,cage,ics,vm,fp,budget,&tail_table);ip=r.pc;budget=r.budget;goto *fallback[*ip];}
#else
    dispatch_top:
    for (;;) {
        switch (*ip) {
#endif

#include "dispatch_arith.inc.c"
#include "dispatch_obj.inc.c"
#include "dispatch_call.inc.c"

#ifndef IBEX_PORTABLE_SWITCH
    L_bad:
#else
    default:
#endif
        vm->fp = fp;
        vm->status = DISPATCH_VERIFY_ERR;
        return DISPATCH_VERIFY_ERR;

#ifdef IBEX_PORTABLE_SWITCH
        }
    }
#endif

#include "dispatch_shared.inc.c"

L_handle_throw: {
    const uint8_t *_hip = ibex_slow_throw(vm, vm->exception);
    if (!_hip) return vm->status;
    fp = vm->fp; regs = fp->regs; ics = vm->funcs[fp->fn_id].ics; cage = vm->cage_base;
    budget = vm->fuel_budget_left;
    if (__builtin_expect(budget == 0u || --budget == 0u, 0)) { REFILL_BUDGET_AT(_hip); }
    NEXT_AT(_hip);
}
L_refill_budget: {
    /* @ref LLP 0005.004#1-zero-abi-change-vm-hooks-cratesibex-vm — cold cur_ip publication at slice refill */
    vm->fp = fp; vm->cur_ip = ip; budget = ibex_slow_budget(vm);
    if (__builtin_expect(budget == 0u, 0)) {
        vm->paused_regs = regs; vm->paused_ics = ics; vm->fuel_budget_left = 0u;
        return vm->status;
    }
#ifdef IBEX_JIT
    /* @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — same-frame OSR hook */
    if (__builtin_expect(vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH && (int32_t)fp->mod_id >= 0, 0)) {
        const uint8_t *fcode = vm->funcs[fp->fn_id].code;
        /* A loop with one call and one backedge can hit PC 0 on every even
           slice. Shift only a missed entry sample by one tick. Leave the last
           finite slice (including overdraw) alone and refund any withheld tick. */
        if (ip == fcode && budget > 1u && vm->fuel_remaining_u64 != 0u) {
            --budget;
            --vm->fuel_slice_granted;
            if (vm->fuel_remaining_u64 != UINT64_MAX) ++vm->fuel_remaining_u64;
        }
        if (fcode != NULL && ip > fcode) {
            IbexAotFn osr_fn = ibex_slow_jit_osr(vm, fp, (uint32_t)(ip - fcode));
            if (osr_fn != NULL) {
                vm->fp = fp; vm->fuel_budget_left = budget; vm->jit_depth++;
                uint64_t osr_ret = ETAG_UNDEFINED;
                int32_t ost = osr_fn(vm, fp, &osr_ret);
                vm->jit_depth--;
                if (__builtin_expect(ost == DISPATCH_BUDGET, 0)) return DISPATCH_BUDGET;
                cage = vm->cage_base; budget = vm->fuel_budget_left;
                if (__builtin_expect(ost == DISPATCH_OK, 1)) {
                    /* Same-frame OSR return tail (non-ctor `(int32_t)fp->mod_id >= 0` verified above). */
                    if (__builtin_expect(fp == vm->entry_fp, 0)) {
                        vm->fp = fp; vm->cur_ip = ip; vm->return_val = osr_ret; vm->fuel_budget_left = budget;
                        return DISPATCH_OK;
                    }
                    const uint8_t *onip = fp->saved_ip; uint64_t *opregs = fp->saved_regs; Pic4 *opics = fp->saved_ics;
                    opregs[fp->dst_reg] = osr_ret; fp--; regs = opregs; ics = opics;
                    NEXT_AT(onip);
                }
                if (ost == DISPATCH_THROW) HANDLE_THROW(vm->exception);
                return ost;
            }
        }
    }
#endif
    NEXT_AT(ip);
}
L_verify_and_retry: {
    PREP_SLOW();
    if (!ibex_slow_verify_fn(vm, slow_fn_id)) return vm->status;
    cage = vm->cage_base; NEXT_AT(ip);
}
L_call_getter_slow: {
    /* The unwinder needs the actual opcode width, including GetById8 and GetLength. */
    TRY_CALL_CLOSURE(slow_callee, slow_this, slow_ret_ip, slow_dst, slow_ret_ip - ip, 0u, 0, {});
    /* @ref LLP 0007.010#2-nursery-direct-jsonparse-native-getter-pics-and-zero-alloc-url_parser — dispatch NativeFn getters directly on PIC hit */
    if (__builtin_expect((slow_callee & PTAG_MASK) == PTAG_OBJECT, 1)) {
        uint32_t gmeta; memcpy(&gmeta, cage + (uint32_t)slow_callee, 4);
        if (__builtin_expect((gmeta & 0xffu) == CELL_NATIVE_FN, 1)) {
            slow_args = NULL; slow_argc = 0u;
            goto L_call_native_slow;
        }
    }
    PREP_SLOW(); vm->fuel_budget_left = budget;
    if (*ip == OP_GET_LENGTH) {
        uint64_t len = ibex_slow_get_length(vm, slow_this);
        CHECK_SLOW_STATUS();
        regs[slow_dst] = len;
        NEXT_AT(slow_ret_ip);
    }
    uint16_t gatom = (*ip == OP_GET_BY_ID8) ? (uint16_t)ip[3] : rd_u16(ip + 3);
    uint8_t gic = (*ip == OP_GET_BY_ID8) ? ip[4] : ip[5];
    uint64_t gr = ibex_slow_get_by_id(vm, slow_this, gatom, &ics[gic]);
    budget = vm->fuel_budget_left; CHECK_SLOW_STATUS();
    regs[slow_dst] = gr;
    NEXT_AT(slow_ret_ip);
}
L_call_setter_slow: {
    /* @ref LLP 0007.020#21-dict-shape-op_put_by_id--op_get_by_id--createdataproperty571-dispatch_objincc-dispatch_collc-pic_cachers-builtinsrs — direct C frame push for closure setters */
    CallFrame *snxt = NULL; const uint8_t *scode = NULL;
    if (__builtin_expect(ibex_try_push_setter_frame(vm, cage, fp, regs, ics, slow_ret_ip, (uint8_t)(slow_ret_ip - ip), slow_callee, slow_this, slow_abuf[0], &snxt, &scode), 1)) {
        FuncExecMeta *sfm = &vm->funcs[snxt->fn_id];
        if (__builtin_expect(sfm->aot_fn != NULL, 0)) {
            slow_aot_fn = sfm->aot_fn; slow_aot_nxt = snxt; slow_aot_code = scode;
            goto L_call_aot_slow;
        }
        IBEX_JIT_MAYBE_CALL(snxt->fn_id, snxt, scode)
        fp = snxt; regs = snxt->regs; ics = sfm->ics;
        if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(scode); }
        NEXT_AT(scode);
    }
    PREP_SLOW(); vm->fuel_budget_left = budget;
    uint16_t satom = (*ip == OP_PUT_BY_ID8) ? (uint16_t)ip[3] : rd_u16(ip + 3);
    uint8_t sic = (*ip == OP_PUT_BY_ID8) ? ip[4] : ip[5];
    int32_t serr = ibex_slow_put_by_id(vm, slow_this, slow_abuf[0], satom, &ics[sic]);
    cage = vm->cage_base; budget = vm->fuel_budget_left;
    if (__builtin_expect(serr != 0, 0)) {
        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
        return vm->status;
    }
    NEXT_AT(slow_ret_ip);
}
L_call_proxy_get_slow: {
    CallFrame *pnxt = NULL; const uint8_t *pcode = NULL;
    if (__builtin_expect(ibex_try_push_proxy_get_frame(vm, cage, fp, regs, ics, slow_ret_ip, slow_dst, (uint8_t)slow_argc, slow_this, slow_callee, &pnxt, &pcode), 1)) {
        FuncExecMeta *pfm = &vm->funcs[pnxt->fn_id];
        if (__builtin_expect(pfm->aot_fn != NULL, 0)) {
            slow_aot_fn = pfm->aot_fn; slow_aot_nxt = pnxt; slow_aot_code = pcode;
            goto L_call_aot_slow;
        }
        IBEX_JIT_MAYBE_CALL(pnxt->fn_id, pnxt, pcode)
        fp = pnxt; regs = pnxt->regs; ics = pfm->ics;
        if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(pcode); }
        NEXT_AT(pcode);
    }
    PREP_SLOW(); vm->fuel_budget_left = budget;
    uint64_t pr = (*ip == OP_GET_BY_ID)
        ? ibex_slow_get_by_id(vm, slow_this, rd_u16(ip + 3), &ics[ip[5]])
        : (*ip == OP_GET_BY_ID8)
            ? ibex_slow_get_by_id(vm, slow_this, (uint16_t)ip[3], &ics[ip[4]])
            : ibex_slow_get_by_val(vm, slow_this, slow_callee);
    budget = vm->fuel_budget_left; CHECK_SLOW_STATUS();
    regs[slow_dst] = pr;
    NEXT_AT(slow_ret_ip);
}
L_call_proxy_set_slow: {
    uint32_t _tb = budget;
    int pk = ibex_try_proxy_set_fast(vm, cage, fp, slow_ret_ip, slow_this, slow_callee, slow_abuf[0], &_tb);
    budget = _tb;
    cage = vm->cage_base;
    if (__builtin_expect(pk == 1, 1)) {
        NEXT_AT(slow_ret_ip);
    } else if (pk == 2) {
        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
        return vm->status;
    }
    PREP_SLOW(); vm->fuel_budget_left = budget;
    int32_t pserr = (*ip == OP_PUT_BY_ID)
        ? ibex_slow_put_by_id(vm, slow_this, slow_abuf[0], rd_u16(ip + 3), &ics[ip[5]])
        : (*ip == OP_PUT_BY_ID8)
            ? ibex_slow_put_by_id(vm, slow_this, slow_abuf[0], (uint16_t)ip[3], &ics[ip[4]])
            : ibex_slow_put_by_val(vm, slow_this, slow_callee, slow_abuf[0]);
    cage = vm->cage_base; budget = vm->fuel_budget_left;
    if (__builtin_expect(pserr != 0, 0)) {
        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
        return vm->status;
    }
    NEXT_AT(slow_ret_ip);
}
L_call_native_slow: {
    if (__builtin_expect((slow_callee & PTAG_MASK) == PTAG_OBJECT, 1)) {
        const uint8_t *nf = cage + (uint32_t)slow_callee;
        uint64_t nhdr; memcpy(&nhdr, nf, 8);
        if (__builtin_expect(((uint32_t)nhdr & 0xffu) == CELL_NATIVE_FN, 1)) {
            uint32_t nbid = (uint32_t)(nhdr >> 32);
            switch (nbid) {
            case BID_FUNCTION_CALL:
            case BID_FUNCTION_APPLY:
            case BID_REFLECT_APPLY:
                if (((nbid == BID_FUNCTION_CALL || nbid == BID_FUNCTION_APPLY) && (slow_this & PTAG_MASK) == PTAG_OBJECT)
                    || (nbid == BID_REFLECT_APPLY && slow_argc == 3u && (slow_args[0] & PTAG_MASK) == PTAG_OBJECT
                        && (slow_args[2] & PTAG_MASK) == PTAG_OBJECT)) {
                    /* @ref LLP 0007.019#22-c-closure-forwarding-for-reflectapply--functionapply--c-new-map--new-set-dispatchc-dispatch_callincc-dispatch_fast_w16c — C closure forwarding for call/apply/Reflect.apply */
                    uint64_t ftgt = (nbid == BID_REFLECT_APPLY) ? slow_args[0] : slow_this;
                    const uint64_t *fargs = (nbid == BID_REFLECT_APPLY) ? (slow_args + 1) : slow_args;
                    uint32_t fargc = (nbid == BID_REFLECT_APPLY) ? 2u : slow_argc;
                    CallFrame *fnxt = NULL; const uint8_t *fcode = NULL; uint64_t fres = ETAG_UNDEFINED;
                    int fk = ibex_try_fn_call_fast(vm, cage, fp, regs, ics, slow_ret_ip, slow_dst, ftgt, fargs, fargc, nbid != BID_FUNCTION_CALL, &fnxt, &fcode, &fres);
                    if (fk == 1) {
                        FuncExecMeta *ffm = &vm->funcs[fnxt->fn_id];
                        if (__builtin_expect(ffm->aot_fn != NULL, 0)) {
                            slow_aot_fn = ffm->aot_fn; slow_aot_nxt = fnxt; slow_aot_code = fcode;
                            goto L_call_aot_slow;
                        }
                        IBEX_JIT_MAYBE_CALL(fnxt->fn_id, fnxt, fcode)
                        fp = fnxt; regs = fnxt->regs; ics = ffm->ics;
                        if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(fcode); }
#ifdef IBEX_JIT
                        if (ffm->init_kind == INIT_SUPER_PREFIX && budget > 1u &&
                            init_super_prefix(vm, cage, ffm, fp)) {
                            --budget;
                            fcode += (uint8_t)ffm->init_data;
                        }
#endif
                        NEXT_AT(fcode);
                    } else if (fk == 2) { regs[slow_dst] = fres; NEXT_AT(slow_ret_ip);
                    } else if (nbid != BID_FUNCTION_CALL) { uint32_t _tb = budget; int ahk = ibex_try_fn_apply_hof_fast(vm, cage, fp, slow_ret_ip, ftgt, fargs, fargc, &_tb, &fres); budget = _tb; cage = vm->cage_base; if (ahk == 1) { regs[slow_dst] = fres; NEXT_AT(slow_ret_ip); } else if (ahk == 2) { if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception); return vm->status; } }
                }
                break;
            case BID_INVOKE_HOST_CAP: {
                uint64_t nres = ETAG_UNDEFINED;
                if (__builtin_expect(ibex_call_cap_fast_ool(vm, nf, nhdr, slow_args, slow_argc, &nres), 1)) {
                    regs[slow_dst] = nres;
                    NEXT_AT(slow_ret_ip);
                }
                break;
            }
            case BID_PROMISE_RESOLVE_DIRECT: {
                uint32_t p_off; memcpy(&p_off, nf + OFF_NF_BOUND_CAP, 4);
                uint64_t pres = ETAG_UNDEFINED;
                if (__builtin_expect(p_off != 0u && ibex_try_bound_promise_resolve_fast(vm, cage, p_off, slow_args, slow_argc, &pres) == 2, 1)) {
                    regs[slow_dst] = pres;
                    NEXT_AT(slow_ret_ip);
                }
                break;
            }
            case BID_BOUND_CALLBACK: {
                CallFrame *bnxt = NULL; const uint8_t *bcode = NULL; uint64_t bres = ETAG_UNDEFINED;
                int bk = ibex_try_bound_fn_fast(vm, cage, fp, regs, ics, slow_ret_ip, slow_dst, nf, slow_args, slow_argc, &bnxt, &bcode, &bres);
                if (bk == 1) {
                    FuncExecMeta *bfm = &vm->funcs[bnxt->fn_id];
                    if (__builtin_expect(bfm->aot_fn != NULL, 0)) {
                        slow_aot_fn = bfm->aot_fn; slow_aot_nxt = bnxt; slow_aot_code = bcode;
                        goto L_call_aot_slow;
                    }
                    IBEX_JIT_MAYBE_CALL(bnxt->fn_id, bnxt, bcode)
                    fp = bnxt; regs = bnxt->regs; ics = bfm->ics;
                    if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(bcode); }
                    NEXT_AT(bcode);
                } else if (bk == 2) {
                    regs[slow_dst] = bres;
                    NEXT_AT(slow_ret_ip);
                }
                break;
            }
            case BID_ARRAY_MAP: case BID_ARRAY_FILTER: case BID_ARRAY_REDUCE:
            case BID_ARRAY_FOR_EACH: case BID_ARRAY_SOME: case BID_ARRAY_EVERY:
            case BID_ARRAY_FIND: case BID_ARRAY_FIND_INDEX: case BID_ARRAY_FIND_LAST:
            case BID_ARRAY_FLAT_MAP: case BID_SET_FOR_EACH: case BID_MAP_FOR_EACH: {
                uint64_t hres = ETAG_UNDEFINED;
                uint32_t _tb = budget; int hk = (nbid == BID_SET_FOR_EACH || nbid == BID_MAP_FOR_EACH)
                    ? ibex_try_coll_foreach_fast(vm, cage, fp, slow_ret_ip, nbid, slow_this, slow_args, slow_argc, &_tb, &hres)
                    : ((nbid == BID_ARRAY_FLAT_MAP)
                        ? ibex_try_array_flat_map_fast(vm, cage, fp, slow_ret_ip, slow_this, slow_args, slow_argc, &_tb, &hres)
                        : ibex_try_array_hof_fast(vm, cage, fp, slow_ret_ip, nbid, slow_this, slow_args, slow_argc, &_tb, &hres)); budget = _tb;
                cage = vm->cage_base;
                if (hk == 1) {
                    regs[slow_dst] = hres;
                    NEXT_AT(slow_ret_ip);
                } else if (hk == 2) {
                    if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
                    return vm->status;
                }
                break;
            }
            case BID_ARRAY_SORT:
                if (slow_argc <= 1u) {
                    uint64_t sres = ETAG_UNDEFINED;
                    uint32_t _tb = budget; int sk = ibex_try_array_sort_fast(vm, cage, fp, slow_ret_ip, slow_this, slow_args, slow_argc, &_tb, &sres); budget = _tb;
                    cage = vm->cage_base;
                    if (sk == 1) {
                        regs[slow_dst] = sres;
                        NEXT_AT(slow_ret_ip);
                    } else if (sk == 2) {
                        if (vm->status == DISPATCH_THROW) HANDLE_THROW(vm->exception);
                        return vm->status;
                    }
                }
                break;
            case BID_MATH_IMUL:
                if (slow_argc >= 2u && slow_args[0] < FIRST_TAG_BITS && slow_args[1] < FIRST_TAG_BITS) {
                    int32_t ia = js_to_i32(u64_to_f64(slow_args[0])), ib = js_to_i32(u64_to_f64(slow_args[1]));
                    double d = (double)(int32_t)((uint32_t)ia * (uint32_t)ib);
                    uint64_t u; memcpy(&u, &d, 8);
                    regs[slow_dst] = u; NEXT_AT(slow_ret_ip);
                }
                break;
            case BID_MATH_MIN:
            case BID_MATH_MAX:
                if ((slow_argc == 2u || slow_argc == 3u)
                    && slow_args[0] < FIRST_TAG_BITS && slow_args[1] < FIRST_TAG_BITS
                    && (slow_argc == 2u || slow_args[2] < FIRST_TAG_BITS)) {
                    /* @ref LLP 0007.022#24-fast-booleannull-tonumber-in-num_binop--op_add--inline-mathminmax-dispatchc-dispatch_arithincc — inline 2/3-arg Math.min/max */
                    uint64_t out = slow_args[0]; double cur = u64_to_f64(out);
                    if (cur != cur) { regs[slow_dst] = CANONICAL_NAN_BITS; NEXT_AT(slow_ret_ip); }
                    for (uint32_t _i = 1u; _i < slow_argc; _i++) {
                        uint64_t av = slow_args[_i]; double d = u64_to_f64(av);
                        if (d != d) { regs[slow_dst] = CANONICAL_NAN_BITS; NEXT_AT(slow_ret_ip); }
                        if (cur == 0.0 && d == 0.0) { out = (nbid == BID_MATH_MIN) ? (out | av) : (out & av); cur = u64_to_f64(out); }
                        else if ((nbid == BID_MATH_MIN) ? (d < cur) : (d > cur)) { out = av; cur = d; }
                    }
                    regs[slow_dst] = out; NEXT_AT(slow_ret_ip);
                }
                break;
            case BID_INVOKE_EXTERNAL_NATIVE:
                break;
            /* @ref LLP 0007.019#2.5 — direct native builtin selection */
            case BID_OBJECT_KEYS:
            case BID_ARRAY_PUSH: {
                uint64_t leaf;
                int hit = nbid == BID_OBJECT_KEYS
                    ? ibex_try_call_builtin_extra(vm, cage, nbid, slow_args, slow_argc, &leaf)
                    : ibex_try_call_extra_fast(vm, cage, nbid, slow_this, slow_args, slow_argc, &leaf);
                if (hit) { regs[slow_dst] = leaf; NEXT_AT(slow_ret_ip); }
                break;
            }
            case BID_ARRAY_IS_ARRAY: {
                uint64_t leaf;
                if (slow_argc == 1u && inline_try_array_is_array(vm, cage, slow_args[0], &leaf)) {
                    regs[slow_dst] = leaf;
                    NEXT_AT(slow_ret_ip);
                }
                IBEX_FALLTHROUGH;
            }
            default: {
                uint64_t nres = ETAG_UNDEFINED;
                if (__builtin_expect(dispatch_native_fast(vm, cage, nbid, slow_this, slow_args, slow_argc, &nres), 1)) {
                    regs[slow_dst] = nres;
                    NEXT_AT(slow_ret_ip);
                }
                break;
            }
            }
        } else if (((uint32_t)nhdr & 0xffu) == CELL_PROXY) {
            CallFrame *pnxt = NULL; const uint8_t *pcode = NULL;
            if (ibex_try_push_proxy_apply_frame(vm, cage, fp, regs, ics, slow_ret_ip, slow_dst, slow_callee, slow_this, slow_args, slow_argc, &pnxt, &pcode)) {
                FuncExecMeta *pfm = &vm->funcs[pnxt->fn_id];
                if (__builtin_expect(pfm->aot_fn != NULL, 0)) {
                    slow_aot_fn = pfm->aot_fn; slow_aot_nxt = pnxt; slow_aot_code = pcode;
                    goto L_call_aot_slow;
                }
                IBEX_JIT_MAYBE_CALL(pnxt->fn_id, pnxt, pcode)
                fp = pnxt; regs = pnxt->regs; ics = pfm->ics;
                if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(pcode); }
                NEXT_AT(pcode);
            }
        }
    }
#ifdef IBEX_JIT
/* @ref LLP 0003#2 — the fixed-arity matcher already declined this
 * native call. Publish the call site and enter Rust exactly once. */
L_dispatch_regexp_miss:
#endif
    PREP_SLOW(); vm->fuel_budget_left = budget;
    uint64_t res = ibex_slow_call_native_dispatch(vm, slow_callee, slow_this, slow_args, slow_argc);
    budget = vm->fuel_budget_left; CHECK_SLOW_STATUS();
    regs[slow_dst] = res; NEXT_AT(slow_ret_ip);
}
L_call_aot_slow: {
    uint64_t aot_ret = ETAG_UNDEFINED;
    uint32_t _tb = budget;
    int32_t st = ibex_dispatch_call_aot(vm, fp, slow_aot_nxt, slow_aot_code, slow_aot_fn, &_tb, &aot_ret);
    budget = _tb;
    if (__builtin_expect(st == DISPATCH_BUDGET, 0)) return DISPATCH_BUDGET;
    cage = vm->cage_base;
    if (__builtin_expect(st == DISPATCH_OK, 1)) {
        if (__builtin_expect((int32_t)slow_aot_nxt->mod_id < 0 && (aot_ret & PTAG_MASK) != PTAG_OBJECT, 0)) {
            if (__builtin_expect((vm->funcs[slow_aot_nxt->fn_id].flags & FUNC_FLAG_DERIVED_CTOR) != 0u, 0)) {
                ip = slow_aot_nxt->saved_ip - slow_aot_nxt->call_len;
                vm->fp = fp; vm->cur_ip = ip; vm->fuel_budget_left = budget;
                ibex_slow_derived_ctor_bad_ret(vm, aot_ret);
                HANDLE_THROW(vm->exception);
            }
            aot_ret = slow_aot_nxt->this_val;
        }
        vm->fp = fp; regs[slow_aot_nxt->dst_reg] = aot_ret; NEXT_AT(slow_aot_nxt->saved_ip);
    }
    if (st == DISPATCH_THROW) HANDLE_THROW(vm->exception);
    vm->fp = fp; return st;
}
#ifdef IBEX_JIT
L_call_jit_slow: {
    if (__builtin_expect(slow_aot_fn == NULL, 0)) {
        vm->fp = fp; vm->cur_ip = ip; vm->fuel_budget_left = budget;
        slow_aot_fn = ibex_slow_jit_compile(vm, slow_aot_nxt->fn_id);
        cage = vm->cage_base; budget = vm->fuel_budget_left;
        if (slow_aot_fn == NULL) { fp = slow_aot_nxt; regs = slow_aot_nxt->regs; ics = vm->funcs[slow_aot_nxt->fn_id].ics; if (__builtin_expect(--budget == 0u, 0)) { REFILL_BUDGET_AT(slow_aot_code); } NEXT_AT(slow_aot_code); }
    }
    uint64_t jit_ret = ETAG_UNDEFINED;
    uint32_t _tb = budget; int32_t st = ibex_dispatch_call_jit(vm, slow_aot_nxt, slow_aot_code, slow_aot_fn, &_tb, &jit_ret); budget = _tb;
    if (__builtin_expect(st == DISPATCH_BUDGET, 0)) return DISPATCH_BUDGET;
    cage = vm->cage_base;
    if (__builtin_expect(st == DISPATCH_OK, 1)) {
        vm->fp = fp; regs[slow_aot_nxt->dst_reg] = jit_ret; NEXT_AT(slow_aot_nxt->saved_ip);
    }
    if (st == DISPATCH_THROW) HANDLE_THROW(vm->exception);
    vm->fp = fp; return st;
}
#endif
}
