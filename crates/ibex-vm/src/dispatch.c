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
#if defined(IBEX_ARM64_INTERP_FAST_PATHS)
#include <arm_neon.h>
#endif
#include "dispatch_direct.h"
#include "dispatch_fast_inline.h"
#include "dispatch_string_unit.h"
#include "dispatch_ctor_inline.h"
#include "ibex_isa_gen.h"
#ifdef IBEX_LASER_ARITH_DISPATCH
#include "dispatch_arith_laser.h"
#endif
#include "dispatch_mega.h"
#include "dispatch_numeric.h"
#if defined(IBEX_ARM64_INTERP_FAST_PATHS)
/* @ref LLP 0024.001#2.4 — use the same iterator step as the callable helper. */
#define IBEX_INLINE_ITER_NEXT
#include "dispatch_iter_next.inc.c"
#undef IBEX_INLINE_ITER_NEXT
#define IBEX_INLINE_LEAF_GETTERS
#else
#define ibex_dispatch_iter_next ibex_try_iter_next_raw
#endif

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

#include "dispatch_cached_fields.h"
#include "dispatch_numeric_memo.h"
#include "dispatch_numeric_range.h"
#include "dispatch_integer.h"
#include "dispatch_methods.h"
#include "dispatch_transfer.h"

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

/* @ref LLP 0001#8 — 01 in the existing return bits is a Proxy get.
 * 10 and 11 still denote construction and super. Neither argument
 * registers nor the proxy itself retain the original pair after guest code. */
#define PROXY_GET_FRAME 0x40000000u
extern int32_t ibex_slow_begin_proxy_get(VmState *, uint64_t, uint64_t, int32_t, uint64_t *) IBEX_COLD;
extern uint64_t ibex_slow_finish_proxy_get(VmState *, uint64_t, uint64_t, uint64_t) IBEX_COLD;

static inline int proxy_get_unrestricted(const uint8_t *target) {
    uint32_t meta;
    memcpy(&meta, target, 4);
    if ((uint8_t)meta == CELL_OBJECT) return !(meta & (FLAG_FROZEN | FLAG_OBJ_NON_CONFIG));
    uint32_t props;
    memcpy(&props, target + 16, 4);
    return !props && !(meta & (FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS));
}

static inline void push_proxy_get(
    CallFrame *fp, Pic4 *ics, const uint8_t *ret_ip, uint8_t dst, uint8_t call_len,
    uint32_t fn_id, uint32_t mod, uint32_t count, uint64_t trap, uint64_t handler,
    uint64_t target, uint64_t key, uint64_t receiver
) {
    CallFrame *nxt = fp + 1;
    uint64_t *args = fp->regs + fp->num_regs;
    if (count > 5u) fill_undef_regs(args, 3u, count - 2u);
    args[0] = args[count - 2] = target;
    args[1] = args[count - 1] = key;
    args[2] = receiver;
    nxt->saved_ip = ret_ip; nxt->saved_regs = fp->regs; nxt->saved_ics = ics;
    nxt->regs = args; nxt->closure = trap; nxt->this_val = handler;
    uint64_t fmeta = (uint64_t)fn_id | ((uint64_t)count << 32) | ((uint64_t)dst << 48) | ((uint64_t)call_len << 56);
    memcpy(&nxt->fn_id, &fmeta, 8);
    nxt->argc = 3u; nxt->mod_id = mod | PROXY_GET_FRAME;
}

static __attribute__((noinline)) int ibex_try_push_proxy_get_frame(
    VmState *vm, uint8_t *cage, CallFrame *fp, Pic4 *ics, const uint8_t *ret_ip,
    uint8_t dst, uint8_t call_len, uint64_t proxy_v, uint64_t key_v
) {
    const uint8_t *px = cage + (uint32_t)proxy_v;
    uint32_t revoked, target, handler;
    memcpy(&revoked, px + 4, 4);
    memcpy(&target, px + 8, 4);
    memcpy(&handler, px + 12, 4);
    if (__builtin_expect(revoked != 0u || target == 0u || handler == 0u, 0)) return 0;
    if (cage[target] != CELL_OBJECT && cage[target] != CELL_ARRAY) return 0;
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
    uint32_t count = (fm->num_regs < 3u ? 3u : fm->num_regs) + 2u;
    if (fp + 1 >= vm->frames_end || count > UINT16_MAX ||
        (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) < count) return 0;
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
    push_proxy_get(fp, ics, ret_ip, dst, call_len, fn_id, cl_mod, count,
        trap_v, PTAG_OBJECT | handler, PTAG_OBJECT | target, norm_key, proxy_v);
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

#if defined(IBEX_JIT) || defined(IBEX_FAST_NUMERIC_STEPS)
#include "dispatch_initializer.h"
#endif

#ifdef IBEX_JIT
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
#elif defined(IBEX_FAST_NUMERIC_STEPS)
    uint32_t ticks = init_interpreted(vm, cage, fm, inst, inst_sh, nxt, regs + base + 2, argc,
        (size_t)(vm->reg_stack_end - new_regs) - fregs, (uint32_t)(args_budget >> 8));
    if (ticks) {
        regs[dst] = PTAG_OBJECT | (uint64_t)off;
        *out_code = ret_ip;
        return 1 + (int)ticks;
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

#if defined(IBEX_USE_CGOTO) && (defined(__clang__) || defined(__GNUC__))
#  define OP_LABEL(code, name) L_##name:
#  define NEXT_AT(next_ip) do { ip = (next_ip); goto *DISPATCH_NEXT(jt, ip); } while (0)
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
        if (IBEX_ORDERED_ARITH && (op_id_) >= 1u && (op_id_) <= 3u) { \
            double da = u64_to_f64(_a), db = u64_to_f64(_b); \
            if (store_ordered(regs + ip[1], (expr_))) NEXT_AT(ip + 4); \
        } \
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
extern int ibex_begin_proxy_call(VmState *vm, CallFrame *fp, uint64_t *regs, Pic4 *ics, const uint8_t *ret_ip, uint8_t dst, uint64_t proxy_v, uint64_t this_v, const uint64_t *call_args, uint32_t call_argc, CallFrame **out_nxt, const uint8_t **out_code, uint64_t *out_res);
extern int ibex_try_coll_foreach_fast(VmState *vm, uint8_t *cage, CallFrame *fp, const uint8_t *ret_ip, uint32_t nbid, uint64_t col_v, const uint64_t *args, uint32_t argc, uint32_t *io_budget, uint64_t *out_res);

#include "dispatch_arm64_values.h"
#include "dispatch_arm64_calls.h"
#include "dispatch_arm64_map.h"

/* @ref LLP 0005.002#step-2--build-time-c-header-generation-cratesibex-vmbuildrs---out_diribex_isa_genh — generated label table */
#define DISPATCH_TABLE(name_) static void *const name_[256] = IBEX_DISPATCH_TABLE_INIT

/* @ref LLP 0001#3.4 — stabilize handler placement as JIT helpers change size. */
#if defined(__clang__) || defined(__GNUC__)
#if defined(IBEX_JIT) && ((defined(__x86_64__) && defined(__linux__)) || (defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)))
__attribute__((aligned(4096)))
#elif defined(__x86_64__)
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
#include "dispatch_loop.inc.c"
}

#ifdef IBEX_DIRECT_DISPATCH
/* @ref LLP 0001#3.4 — compile the ordinary entry from the same loop.
 * Share the cold helpers above without a mode test at every dispatch. */
#undef IBEX_DIRECT_DISPATCH
#define IBEX_ORDINARY_ENTRY 1
#undef DISPATCH_NEXT
#define DISPATCH_NEXT(table_, pc_) (targets[*(pc_)])
static int32_t ibex_dispatch_ordinary(
    VmState *vm,
    const uint8_t *ip,
    uint64_t *regs,
    uint8_t *cage,
    Pic4 *ics,
    uint32_t budget
) {
#include "dispatch_loop.inc.c"
}
#endif

#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
/* Keep the compact JIT entry separate from the interpreter dispatch loop. */
uint32_t ibex_init_triple(VmState *vm, CallFrame *fp, uint64_t cv, const uint64_t *args) {
    return init_triple(vm, fp, cv, args);
}
#endif
