/* C runtime of the typed tier, emitted once per module after its tables (see typed.rs). */
extern uint32_t ibex_aot_ty_allowed(const VmState *vm, uint32_t observe_args);
extern uint32_t ibex_aot_refill_fuel(VmState *vm, uint32_t budget, uint32_t need) IBEX_COLD;
extern uint32_t ibex_aot_own_slot(VmState *vm, uint32_t obj, uint32_t sid) IBEX_COLD;
extern uint32_t ibex_aot_ty_layout(VmState *vm, uint32_t shape, const uint16_t *sids, uint32_t n, uint8_t *out) IBEX_COLD;
extern uint32_t ibex_aot_ty_child(VmState *vm, uint32_t shape, uint32_t sid) IBEX_COLD;
extern uint32_t ibex_aot_ty_atoms(VmState *vm, const uint16_t *sids, uint32_t n) IBEX_COLD;
extern uint32_t ibex_aot_ty_addable(VmState *vm, uint32_t proto, uint32_t sid) IBEX_COLD;
extern void ibex_aot_ty_fix_varargs(VmState *vm, void *fixes, uint32_t *count) IBEX_COLD;
IBEX_ALWAYS_INLINE const InstanceOfEntry *instanceof_entry(const VmState *vm, uint32_t shape) {
    return &vm->instanceof_cache[(shape * 2654435761u) & 63u];
}
IBEX_ALWAYS_INLINE int inline_read_own_sv(
    const uint8_t *cage, const uint8_t *obj, uint32_t icap, uint32_t slot, uint32_t *out_sv
) {
    if (__builtin_expect(slot < icap, 1)) {
        uint32_t sv; memcpy(&sv, obj + OFF_OBJ_SLOTS + (size_t)slot * 4u, 4);
        if (__builtin_expect(sv == SV_EMPTY, 0)) return 0;
        *out_sv = sv;
        return 1;
    }
    uint32_t ov_off; memcpy(&ov_off, obj + OFF_OBJ_OVERFLOW, 4);
    if (__builtin_expect(ov_off == 0u, 0)) return 0;
    uint32_t ov_len; memcpy(&ov_len, cage + ov_off + OFF_SVA_LEN, 4);
    uint32_t ov_idx = slot - icap;
    if (__builtin_expect(ov_idx >= ov_len, 0)) return 0;
    uint32_t sv; memcpy(&sv, cage + ov_off + OFF_SVA_SLOTS + (size_t)ov_idx * 4u, 4);
    if (__builtin_expect(sv == SV_EMPTY, 0)) return 0;
    *out_sv = sv;
    return 1;
}
IBEX_ALWAYS_INLINE uint32_t inline_ctor_proto(const VmState *vm, const uint8_t *cage, uint32_t cpr) {
    const uint8_t *pr = cage + cpr; uint64_t phdr; memcpy(&phdr, pr, 8);
    uint32_t pm = (uint32_t)phdr, psh = (uint32_t)(phdr >> 32), psl = 0xffffffffu;
    if (psh != 0u) {
        if (vm->ctor_proto_shapes[0] == psh) psl = vm->ctor_proto_slots[0];
        else if (vm->ctor_proto_shapes[1] == psh) psl = vm->ctor_proto_slots[1];
        else if (vm->ctor_proto_shapes[2] == psh) psl = vm->ctor_proto_slots[2];
        else if (vm->ctor_proto_shapes[3] == psh) psl = vm->ctor_proto_slots[3];
    }
    if (__builtin_expect(psl >= (pm >> 16), 0)) return 0;
    uint32_t psv; memcpy(&psv, pr + 16u + (size_t)psl * 4u, 4); uint64_t pv = unpack_sv(cage, psv);
    if (__builtin_expect((pv & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)pv] != CELL_OBJECT, 0)) return 0;
    return (uint32_t)pv;
}
#if defined(__clang__) && (defined(__aarch64__) || defined(__x86_64__))
#  define TY_COLD __attribute__((cold, noinline, preserve_most))
#  if __has_attribute(preserve_none)
#    define TY_FASTCC static __attribute__((preserve_none))
#  else
#    define TY_FASTCC static
#  endif
#elif defined(__GNUC__) || defined(__clang__)
#  define TY_COLD __attribute__((cold, noinline))
#  define TY_FASTCC static
#else
#  define TY_COLD
#  define TY_FASTCC static
#endif
IBEX_ALWAYS_INLINE int ty_smi(int64_t x, uint32_t *r) {
    if (x < -268435456 || x > 268435455) return 0;
    *r = ((uint32_t)x << 3) | STAG_SMI;
    return 1;
}
IBEX_ALWAYS_INLINE int32_t ty_int(uint32_t v) { return (int32_t)v >> 3; }
IBEX_ALWAYS_INLINE uint32_t ty_truthy(VmState *vm, const uint8_t *cage, uint32_t v) {
    if (v == SV_TRUE) return 1u;
    if (v == SV_FALSE || v == SV_NULL || v == SV_UNDEFINED) return 0u;
    if ((v & 7u) == STAG_SMI) return v != STAG_SMI;
    if ((v & 7u) == STAG_OBJECT) return 1u;
    return inline_truthy(vm, cage, unpack_sv(cage, v));
}
/* Header of the object v without the mutable GC remembered bit. Typed code only asks this of
   object pointers; fixed classes compare against the exact header learned from the first instance,
   while shape families still test the inline-capacity range via ty_qe / ty_hs. */
IBEX_ALWAYS_INLINE uint64_t ty_header(const uint8_t *cage, uint32_t v) {
    uint64_t h; memcpy(&h, cage + v, 8);
    return h & ~(uint64_t)FLAG_REMEMBERED;
}
IBEX_ALWAYS_INLINE uint64_t ty_shape(const uint8_t *cage, uint32_t v) {
    uint64_t h = ty_header(cage, v);
    /* Range comparisons on the capacity must not absorb a different
       kind or flags in the low word. UINT64_MAX matches no valid shape. */
    return (uint16_t)h == CELL_OBJECT ? h : UINT64_MAX;
}
static TY_COLD int ty_get_index_double(const uint8_t *data, uint32_t idx, uint32_t *out) {
    double d; memcpy(&d, data + (size_t)idx * 8u, 8);
    return pack_sv_noalloc(f64_to_u64(d), out);
}
IBEX_ALWAYS_INLINE int ty_get_index(const uint8_t *cage, uint32_t array, uint32_t key, uint32_t *out) {
    if (__builtin_expect((array&STAG_MASK)!=STAG_OBJECT || (key&STAG_MASK)!=STAG_SMI || ty_int(key)<0, 0)) return 0;
    const uint8_t *p=cage+array;
    uint32_t m=rd_u32(p), idx=(uint32_t)ty_int(key);
    if (__builtin_expect((m & (255u|FLAG_ARRAY_HAS_INDEX_PROPS))!=CELL_ARRAY || idx>=rd_u32(p+4), 0)) return 0;
    uint32_t st=rd_u32(p+12);
    if (__builtin_expect(!st || idx>=rd_u32(cage+st+8), 0)) return 0;
    const uint8_t *data=cage+st+16;
    if (__builtin_expect((m>>16)==0u, 0)) return ty_get_index_double(data, idx, out);
    uint32_t sv=rd_u32(data+(size_t)idx*4u);
    if (__builtin_expect(sv==SV_EMPTY, 0)) return 0;
    *out=sv;
    return 1;
}
static TY_COLD int ty_put_index_hole(VmState *vm, uint8_t *p, uint8_t *sva, uint32_t ek, uint32_t sl, uint32_t idx) {
    if (ek!=2 || vm->array_push_clean_epoch!=vm->proto_epoch || rd_u32(p+8)!=vm->array_proto) return 0;
    for (uint32_t h=sl; h<idx; h++) { uint32_t empty=SV_EMPTY; memcpy(sva+16+(size_t)h*4u,&empty,4); }
    if (idx>=sl) { uint32_t len=idx+1u; memcpy(sva+8,&len,4); }
    return 1;
}
/* Store into an existing element, or fill a hole below the length the way the interpreter's
   fast path does. Neither the length nor the element kind changes. Like inline_arr_sv_put_fast,
   leave the stores after which ordinary code may repack the elements as numbers. */
IBEX_ALWAYS_INLINE int ty_put_index(VmState *vm, uint8_t *cage, uint32_t array, uint32_t key, uint32_t val) {
    if (__builtin_expect((array&STAG_MASK)!=STAG_OBJECT || !array || (key&STAG_MASK)!=STAG_SMI || ty_int(key)<0, 0)) return 0;
    uint8_t *p=cage+array;
    uint32_t m=rd_u32(p), idx=(uint32_t)ty_int(key), st=rd_u32(p+12);
    if (__builtin_expect((m & (255u|FLAG_FROZEN|FLAG_ARRAY_HAS_INDEX_PROPS))!=CELL_ARRAY || idx>=rd_u32(p+4) || !st, 0)) return 0;
    uint8_t *sva=cage+st;
    uint32_t ek=m>>16, sl=rd_u32(sva+8);
    if (ek==0) {
        if ((val&STAG_MASK)!=STAG_SMI || idx>=sl) return 0;
        double number = ty_int(val);
        memcpy(sva+16+(size_t)idx*8u,&number,8);
        return 1;
    }
    if (__builtin_expect(ek>2 || idx>=rd_u32(sva+4), 0)) return 0;
    int boxed=(val&STAG_MASK)==STAG_BOXED_DOUBLE;
    if (__builtin_expect(idx>=sl || rd_u32(sva+16+(size_t)idx*4u)==SV_EMPTY, 0)) {
        if (idx==sl && idx>=255u && idx+1u==rd_u32(p+4) && (boxed || (val&STAG_MASK)==STAG_SMI)) return 0;
        if (!ty_put_index_hole(vm, p, sva, ek, sl, idx)) return 0;
    } else if (__builtin_expect(ek==2 && boxed && (idx&31u)==31u, 0)) return 0;
    memcpy(sva+16+(size_t)idx*4u,&val,4);
    check_write_barrier(vm,cage,st,val);
    return 1;
}
IBEX_ALWAYS_INLINE int ty_get_length(const uint8_t *cage, uint32_t v, uint32_t *out) {
    uint32_t t = v & STAG_MASK;
    if (t == STAG_OBJECT && v && cage[v] == CELL_ARRAY) return ty_smi((int64_t)rd_u32(cage + v + 4u), out);
    if (t == STAG_STRING) return ty_smi((int64_t)rd_u32(cage + (v & ~7u) + 4u), out);
    return 0;
}
IBEX_ALWAYS_INLINE int ty_new_cell(VmState *vm, uint8_t *cage, uint32_t val, uint32_t *out) {
    if (__builtin_expect(vm->gc_stress || vm->nursery_ptr > vm->nursery_end || 16u > vm->nursery_end - vm->nursery_ptr, 0)) return 0;
    uint32_t off = vm->nursery_ptr; vm->nursery_ptr = off + 16u;
    uint64_t w0 = (uint64_t)CELL_UPVAL_CELL, w1 = (uint64_t)val;
    memcpy(cage + off, &w0, 8); memcpy(cage + off + 8u, &w1, 8);
    *out = off | STAG_CELL;
    return 1;
}
/* Unallocated private cells deferred to root exit so GC runs only after all frames unwind. */
static uint64_t *ty_lazy_slot[4096];
static uint32_t ty_nlazy;
static TY_COLD void ty_push_lazy(uint64_t *slot, uint64_t val) {
    *slot = val;
    /* At most 16 lazy cells in each of at most 256 typed frames. */
    if (__builtin_expect(ty_nlazy >= 4096u, 0)) __builtin_trap();
    ty_lazy_slot[ty_nlazy++] = slot;
}
static TY_COLD void ty_flush_lazy(VmState *vm) {
    while (ty_nlazy) {
        uint64_t *s = ty_lazy_slot[--ty_nlazy];
        *s = ibex_slow_new_cell(vm, *s);
        if (__builtin_expect(vm->status == DISPATCH_OOM, 0)) { ty_nlazy = 0u; return; }
    }
}
IBEX_ALWAYS_INLINE int ty_new_closure(VmState *vm, uint8_t *cage, uint32_t fn_id, uint32_t nuv, uint32_t *out) {
    uint32_t sz = (24u + nuv * 4u + 7u) & ~7u;
    if (__builtin_expect(vm->gc_stress || vm->nursery_ptr > vm->nursery_end || sz > vm->nursery_end - vm->nursery_ptr, 0)) return 0;
    uint32_t off = vm->nursery_ptr; vm->nursery_ptr = off + sz;
    uint8_t *p = cage + off;
    uint64_t w0 = (uint64_t)(CELL_CLOSURE | (nuv << 16)) | ((uint64_t)fn_id << 32);
    uint64_t w1 = (uint64_t)vm->function_proto, w2 = ((uint64_t)vm->cur_module_id) << 32;
    memcpy(p, &w0, 8); memcpy(p + 8u, &w1, 8); memcpy(p + 16u, &w2, 8);
    for (uint32_t i = 0; i < nuv; i++) { uint32_t u = SV_UNDEFINED; memcpy(p + 24u + (size_t)i * 4u, &u, 4); }
    *out = off;
    return 1;
}
IBEX_ALWAYS_INLINE int ty_new_closure1(VmState *vm, uint8_t *cage, uint32_t fn_id, uint32_t uv, uint32_t *out) {
    if (__builtin_expect(vm->gc_stress || vm->nursery_ptr > vm->nursery_end || 32u > vm->nursery_end - vm->nursery_ptr, 0)) return 0;
    uint32_t off = vm->nursery_ptr; vm->nursery_ptr = off + 32u;
    uint8_t *p = cage + off;
    uint64_t w0 = (uint64_t)(CELL_CLOSURE | (1u << 16)) | ((uint64_t)fn_id << 32);
    uint64_t w1 = (uint64_t)vm->function_proto, w2 = ((uint64_t)vm->cur_module_id) << 32, w3 = (uint64_t)uv;
    memcpy(p, &w0, 8); memcpy(p + 8u, &w1, 8); memcpy(p + 16u, &w2, 8); memcpy(p + 24u, &w3, 8);
    *out = off;
    return 1;
}
/* 1 = ok, 2 = nursery full (not a type miss), 0 = not ArrayCtor or unsupported arg. */
IBEX_ALWAYS_INLINE int ty_new_array(VmState *vm, uint8_t *cage, uint32_t ctor, uint32_t a0, uint32_t argc, uint32_t *out) {
    if (__builtin_expect((ctor & STAG_MASK) != STAG_OBJECT || !ctor || cage[ctor] != CELL_NATIVE_FN || rd_u32(cage + ctor + 4u) != BID_ARRAY_CTOR, 0)) return 0;
    if (argc == 0u) {
        if (__builtin_expect(vm->gc_stress || vm->nursery_ptr > vm->nursery_end || 72u > vm->nursery_end - vm->nursery_ptr, 0)) return 2;
        uint32_t da_off = vm->nursery_ptr, arr_off = da_off + 48u;
        vm->nursery_ptr = arr_off + 24u;
        uint8_t *da = cage + da_off, *ar = cage + arr_off;
        uint64_t dw0 = (uint64_t)CELL_DOUBLE_ARRAY | (4ull << 32), dw1 = 0ull;
        memcpy(da, &dw0, 8); memcpy(da + 8u, &dw1, 8);
        uint64_t aw0 = (uint64_t)CELL_ARRAY;
        uint64_t aw1 = (uint64_t)vm->array_proto | ((uint64_t)da_off << 32);
        uint64_t aw2 = ((uint64_t)vm->empty_shape_id) << 32;
        memcpy(ar, &aw0, 8); memcpy(ar + 8u, &aw1, 8); memcpy(ar + 16u, &aw2, 8);
        *out = arr_off;
        return 1;
    }
    if ((a0 & STAG_MASK) != STAG_SMI) return 0;
    int32_t ni = ty_int(a0);
    if (ni < 0 || ni > 1024) return 0;
    uint32_t n = (uint32_t)ni, cap = n < 4u ? 4u : n;
    uint32_t sva_sz = (16u + cap * 4u + 7u) & ~7u, total_sz = sva_sz + 24u;
    if (__builtin_expect(vm->gc_stress || vm->nursery_ptr > vm->nursery_end || total_sz > vm->nursery_end - vm->nursery_ptr, 0)) return 2;
    uint32_t sva_off = vm->nursery_ptr, arr_off = sva_off + sva_sz;
    vm->nursery_ptr = arr_off + 24u;
    uint8_t *sva = cage + sva_off;
    uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)cap << 32), sw1 = 0ull;
    memcpy(sva, &sw0, 8); memcpy(sva + 8u, &sw1, 8);
    uint32_t emp = SV_EMPTY;
    for (uint32_t i = 0u; i < cap; i++) memcpy(sva + 16u + (size_t)i * 4u, &emp, 4);
    uint8_t *ar = cage + arr_off;
    uint64_t aw0 = (uint64_t)(CELL_ARRAY | (2u << 16)) | ((uint64_t)n << 32);
    uint64_t aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32);
    uint64_t aw2 = ((uint64_t)vm->empty_shape_id) << 32;
    memcpy(ar, &aw0, 8); memcpy(ar + 8u, &aw1, 8); memcpy(ar + 16u, &aw2, 8);
    *out = arr_off;
    return 1;
}
/* Constructor closure of class c, found through the live global (and its property). */
static uint32_t ty_ctor(VmState *vm, unsigned c) {
    uint8_t *cage = vm->cage_base; const uint8_t *g = cage + vm->global_obj;
    uint64_t h; memcpy(&h, g, 8); uint32_t sv;
    if (!inline_read_own_sv(cage, g, (uint16_t)(h>>16), ty_gslot[c], &sv) || (sv & STAG_MASK) != STAG_OBJECT || !sv) return 0;
    if (ty_nsid[c]) {
        const uint8_t *o = cage + sv; uint32_t props = rd_u32(o + 16);
        if (*o != CELL_CLOSURE || !props || cage[props] != CELL_OBJECT) return 0;
        uint64_t ph; memcpy(&ph, cage + props, 8);
        if (ph >> 16 != ty_nkey[c]) { ty_nslot[c] = ibex_aot_own_slot(vm, props, ty_nsid[c]); ty_nkey[c] = ph >> 16; }
        if (!inline_read_own_sv(cage, cage + props, (uint16_t)(ph>>16), ty_nslot[c], &sv) || (sv & STAG_MASK) != STAG_OBJECT || !sv) return 0;
    }
    const uint8_t *p = cage + sv;
    if (*p != CELL_CLOSURE || rd_u32(p+4) != ty_gval[c] || rd_u32(p+20) != vm->cur_module_id || !rd_u32(p+16)) return 0;
    return sv;
}
/* Prototype object of class c. */
static uint32_t ty_proto(VmState *vm, unsigned c) {
    uint32_t cl = ty_ctor(vm, c);
    return cl ? inline_ctor_proto(vm, vm->cage_base, rd_u32(vm->cage_base + cl + 16)) : 0u;
}
/* Entry of the shape-family table for the masked header q, or 0 when unknown or the fields
   might not all be inline. */
IBEX_ALWAYS_INLINE uint32_t ty_qe(uint64_t q) {
    uint32_t sh = (uint32_t)(q >> 32), e = sh < TY_MAP ? ty_map[sh] : 0u;
    return (uint16_t)q == CELL_OBJECT && (uint16_t)(q >> 16) >= ty_en[e] ? e : 0u;
}
IBEX_ALWAYS_INLINE uint32_t ty_ent(const uint8_t *cage, uint32_t v) {
    uint64_t h; memcpy(&h, cage + v, 8);
    return ty_qe(h & ~(uint64_t)FLAG_REMEMBERED);
}
/* Learn shape sh of an instance of family class c. */
static TY_COLD uint32_t ty_shape_entry(VmState *vm, unsigned c, uint32_t sh) {
    if (sh >= TY_MAP) return 0;
    if (ty_map[sh]) return ty_ec[ty_map[sh]] == c + 1u ? ty_map[sh] : 0u;
    if (ty_ne >= TY_NE) return 0;
    uint32_t e = ty_ne, n = ty_fo[c+1] - ty_fo[c];
    uint32_t pc = ibex_aot_ty_layout(vm, sh, &ty_f[ty_fo[c]], n, ty_sl[e]);
    if (pc > 255u) return 0;
    for (unsigned j = 0; j < ty_base[c]; j++) if (ty_sl[e][j] != j) return 0;
    /* An own property the module does not name could hide a method. */
    for (unsigned j = 0, known = 0; j < n; j++) { known += ty_sl[e][j] != 255u; if (j + 1u == n && known != pc) return 0; }
    memset(ty_ad[e], 0, TY_NF);
    ty_ec[e] = (uint8_t)(c + 1u); ty_en[e] = (uint16_t)pc; ty_sh[e] = sh; ty_map[sh] = (uint8_t)e; ty_ne++;
    return e;
}
/* Make entry e of class c one of its hot shapes, replacing the oldest. */
static uint32_t ty_eh[TY_NE];
static void ty_hot(unsigned c, uint32_t e) {
    ty_eh[e]++;
    if (++ty_hr[c] & 63u) return;
    /* Every 64 misses, the four most missed shapes of the class become the hot ones. */
    for (unsigned i = 0; i < 4; i++) {
        uint32_t best = 0;
        for (uint32_t x = 1; x < ty_ne; x++) if (ty_ec[x] == c + 1u && ty_eh[x] > ty_eh[best]) best = x;
        if (!best) break;
        ty_hs[c][i] = ((uint64_t)ty_sh[best] << 32) | ((uint32_t)ty_en[best] << 16) | CELL_OBJECT;
        ty_hk[c][i] = (uint64_t)(65535u - ty_en[best]) << 16;
        memcpy(ty_hl[c][i], ty_sl[best], TY_NF);
        ty_eh[best] = 0;
    }
}
/* Entry reached by adding field k to entry e, through the transition ordinary code made. */
static TY_COLD uint32_t ty_learn_add(VmState *vm, uint32_t e, unsigned c, unsigned k) {
    uint32_t child = ibex_aot_ty_child(vm, ty_sh[e], ty_f[ty_fo[c] + k]);
    uint32_t t = child ? ty_shape_entry(vm, c, child) : 0u;
    if (t && ty_sl[t][k] == 255u) t = 0;
    ty_ad[e][k] = (uint8_t)t;
    return t;
}
/* Final shape of a fresh instance of class c: the constructor's root shape plus its fields. */
static TY_COLD void ty_newshape(VmState *vm, unsigned c, uint32_t pv) {
    uint8_t *cage = vm->cage_base; uint32_t cl = ty_ctor(vm, c), sh = cl ? rd_u32(cage + cl + 12) : 0u;
    for (unsigned j = 0; sh && j < ty_base[c]; j++) sh = ibex_aot_ty_child(vm, sh, ty_f[ty_fo[c] + j]);
    uint32_t cap = vm->funcs[ty_gval[c]].ctor_inline_cap, n = ty_fo[c+1] - ty_fo[c];
    if (cap == 0u || cap > 32u || (cap & 1u)) cap = 12u;
    if (cap < n) cap = (n + 1u) & ~1u;
    uint8_t slots[TY_NF];
    if (cap > 32u || (sh && ibex_aot_ty_layout(vm, sh, &ty_f[ty_fo[c]], ty_base[c], slots) != ty_base[c])) sh = 0;
    for (unsigned j = 0; sh && j < ty_base[c]; j++) if (slots[j] != j) sh = 0;
    /* Checks among several classes must recognize the instances `ty_new` makes. */
    if (sh && !(TY_FIXED >> c & 1u)) { if (!ty_shape_entry(vm, c, sh)) sh = 0; }
    else if (sh && ty_s[c] == TY_NONE) ty_s[c] = ((uint64_t)sh << 32) | (cap << 16) | CELL_OBJECT;
    ty_cs[c] = sh; ty_cp[c] = pv; ty_cc[c] = cap;
}
/* Allocate an instance of class c in the nursery with its constructor's final shape; the
   caller stores every constructor field. Fails when the nursery is full. */
IBEX_ALWAYS_INLINE int ty_new(VmState *vm, uint8_t *cage, unsigned c, unsigned ninit, uint32_t *out) {
    uint32_t cap = ty_cc[c], size = 16u + cap * 4u;
    if (__builtin_expect(!ty_cs[c] || vm->gc_stress || vm->nursery_ptr > vm->nursery_end || size > vm->nursery_end - vm->nursery_ptr, 0)) return 0;
    uint32_t off = vm->nursery_ptr; vm->nursery_ptr += size;
    uint64_t w0 = (uint64_t)(CELL_OBJECT | (cap << 16)) | ((uint64_t)ty_cs[c] << 32), w1 = (uint64_t)ty_cp[c] << 32;
    memcpy(cage + off, &w0, 8); memcpy(cage + off + 8u, &w1, 8);
    if (__builtin_expect(cap > ninit, 0)) {
        uint32_t e = SV_EMPTY;
        for (uint32_t i = ninit; i < cap; i++) memcpy(cage + off + OFF_OBJ_SLOTS + i * 4u, &e, 4);
    }
    *out = off;
    return 1;
}
/* Numbers compare as doubles, small integers directly; 2 means a non-number is involved. */
IBEX_ALWAYS_INLINE int ty_num(const uint8_t *cage, uint32_t v, double *d) {
    if ((v & 7u) == STAG_SMI) { *d = (double)ty_int(v); return 1; }
    uint64_t u = unpack_sv(cage, v);
    if (u >= FIRST_TAG_BITS) return 0;
    memcpy(d, &u, 8);
    return 1;
}
static TY_COLD uint32_t ty_cmp_slow(const uint8_t *cage, uint32_t a, uint32_t b, int op) {
    double x, y;
    if (!ty_num(cage, a, &x) || !ty_num(cage, b, &y)) return 2u;
    return op == 0 ? x < y : op == 1 ? x <= y : op == 2 ? x > y : x >= y;
}
/* The general functions compare small integers inline; integer code runs the lean copies and never gets here. */
#define TY_CMP(name, OP, K) IBEX_ALWAYS_INLINE uint32_t name(const uint8_t *cage, uint32_t a, uint32_t b) { \
    if (((a & 7u) == STAG_SMI) & ((b & 7u) == STAG_SMI)) return ty_int(a) OP ty_int(b); \
    return ty_cmp_slow(cage, a, b, K); }
TY_CMP(ty_lt, <, 0) TY_CMP(ty_le, <=, 1) TY_CMP(ty_gt, >, 2) TY_CMP(ty_ge, >=, 3)
/* `==` (strict 0) or `===` (strict 1): 0 or 1, or 2 when coercion or string contents decide. */
static TY_COLD uint32_t ty_eq_slow(VmState *vm, const uint8_t *cage, int strict, uint32_t a, uint32_t b) {
    uint32_t ta = a & 7u, tb = b & 7u;
    if (ta == STAG_STRING && tb == STAG_STRING) {
        /* Two inline strings of one encoding: compare length, cached hashes, then bytes inline. */
        const uint8_t *p = cage + (a & ~7u), *q = cage + (b & ~7u);
        uint32_t mp = rd_u32(p), mq = rd_u32(q);
        if ((uint8_t)mp == CELL_STRING_INLINE && (uint8_t)mq == CELL_STRING_INLINE && !((mp ^ mq) & FLAG_TWO_BYTE)) {
            uint32_t lp = rd_u32(p + OFF_STR_INLINE_BYTE_LEN), lq = rd_u32(q + OFF_STR_INLINE_BYTE_LEN);
            if (lp != lq) return 0u;
            uint32_t hp = rd_u32(p + OFF_STR_INLINE_HASH), hq = rd_u32(q + OFF_STR_INLINE_HASH);
            if (hp && hq && hp != hq) return 0u;
            return memcmp(p + OFF_STR_INLINE_DATA, q + OFF_STR_INLINE_DATA, lp) == 0;
        }
        return ibex_aot_str_eq(vm, cage, unpack_sv(cage, a), unpack_sv(cage, b)) != 0u;
    }
    if (a == b && ta != STAG_BOXED_DOUBLE) return 1u;
    double x, y;
    int na = ty_num(cage, a, &x), nb = ty_num(cage, b, &y);
    if (na && nb) return x == y;
    int nullish_a = a == SV_NULL || a == SV_UNDEFINED, nullish_b = b == SV_NULL || b == SV_UNDEFINED;
    if (!strict && nullish_a && nullish_b) return 1u;
    if (strict && (na != nb || (ta == STAG_STRING) != (tb == STAG_STRING))) return 0u;
    if (ta == STAG_STRING || tb == STAG_STRING || ta == STAG_BIGINT || tb == STAG_BIGINT) return 2u;
    if (strict || nullish_a || nullish_b || (ta == STAG_OBJECT && tb == STAG_OBJECT)) return 0u;
    int ba = a == SV_TRUE || a == SV_FALSE, bb = b == SV_TRUE || b == SV_FALSE;
    return ba && bb ? 0u : 2u;
}
IBEX_ALWAYS_INLINE uint32_t ty_eq(VmState *vm, const uint8_t *cage, int strict, uint32_t a, uint32_t b) {
    uint32_t ta = a & 7u, tb = b & 7u;
    if (ta == tb && (ta == STAG_SMI || ta == STAG_OBJECT)) return a == b;
    if (a == b && (ta == 7u || ta == STAG_STRING)) return 1u;
    if (strict) {
        /* Immediates (null, undefined, true, false) only strictly equal themselves. */
        if ((a & 0x80000007u) == 7u || (b & 0x80000007u) == 7u) return a == b;
        /* An object or a string is never strictly equal to a value with another tag. */
        if (ta != tb && (ta <= STAG_STRING || tb <= STAG_STRING)) return 0u;
    }
    if (ta == STAG_STRING && tb == STAG_STRING) {
        const uint8_t *p = cage + (a & ~7u), *q = cage + (b & ~7u);
        uint32_t mp = rd_u32(p), mq = rd_u32(q);
        if ((uint8_t)mp == CELL_STRING_INLINE && (uint8_t)mq == CELL_STRING_INLINE && !((mp ^ mq) & FLAG_TWO_BYTE)) {
            uint32_t lp = rd_u32(p + OFF_STR_INLINE_BYTE_LEN), lq = rd_u32(q + OFF_STR_INLINE_BYTE_LEN);
            if (lp != lq) return 0u;
            uint32_t hp = rd_u32(p + OFF_STR_INLINE_HASH), hq = rd_u32(q + OFF_STR_INLINE_HASH);
            if (hp && hq && hp != hq) return 0u;
            if (lp <= 8u) {
                uint64_t ap = 0, aq = 0;
                memcpy(&ap, p + OFF_STR_INLINE_DATA, lp);
                memcpy(&aq, q + OFF_STR_INLINE_DATA, lp);
                return ap == aq;
            }
        }
    }
    return ty_eq_slow(vm, cage, strict, a, b);
}
/* The closure installed for typed method fid. */
static TY_COLD uint32_t ty_closure(VmState *vm, uint32_t fid) {
    for (unsigned k = 0; k < TY_NM; k++) {
        if (ty_m[k].fid != fid) continue;
        uint32_t pv = ty_proto(vm, ty_m[k].cls), sv = 0;
        if (pv) { const uint8_t *p = vm->cage_base + pv; uint64_t h; memcpy(&h, p, 8); inline_read_own_sv(vm->cage_base, p, (uint16_t)(h>>16), ty_mslot[k], &sv); }
        return sv;
    }
    return 0;
}
/* Address of own slot `slot` of object obj (inline or overflow), 0 when out of range. */
static uint32_t ty_where(const uint8_t *cage, uint32_t obj, uint32_t slot) {
    uint32_t cap = (uint16_t)(rd_u32(cage + obj) >> 16);
    if (slot < cap) return obj + OFF_OBJ_SLOTS + 4u * slot;
    uint32_t ov = rd_u32(cage + obj + OFF_OBJ_OVERFLOW);
    if (!ov || slot - cap >= rd_u32(cage + ov + OFF_SVA_LEN)) return 0;
    return ov + OFF_SVA_SLOTS + 4u * (slot - cap);
}
#define TY_W(i, addr) do { uint32_t a_ = (addr); if (a_) { ty_wa[i] = a_; ty_wv[i] = rd_u32(cage + a_); } } while (0)
/* Check that the program still is what the typed code was compiled against: constants hold
   their values and every class still has the module's functions on its prototype. Nothing
   typed code does can change any of that, so one check per entry covers the whole call tree.
   It repeats at every entry while a witness lives in the nursery and whenever VMs take turns, so
   the entry owes its time too, about 4 ns for each witness. */
static uint32_t ty_owed;
static TY_COLD int ty_enter(VmState *vm) {
    ty_owed += 4u * TY_NW;
    uint8_t *cage = vm->cage_base;
    ty_ok = 0;
    memset(ty_wa, 0, sizeof ty_wa);
    memset(ty_gc, 0, sizeof ty_gc);
    if (!ty_interned) {
        if (!ibex_aot_ty_atoms(vm, ty_atoms, sizeof ty_atoms / sizeof ty_atoms[0] - 1u)) return 0;
        ty_interned = 1;
        ty_gkey = 0;
        for (unsigned c = 0; c < TY_NC; c++) { ty_pkey[c] = 0; ty_nkey[c] = 0; }
    }
    const uint8_t *g = cage + vm->global_obj; uint64_t h; memcpy(&h, g, 8);
    if (h >> 16 != ty_gkey) {
        for (unsigned k = 0; k < TY_NG; k++) ty_gslot[k] = ibex_aot_own_slot(vm, vm->global_obj, ty_gsid[k]);
        ty_gkey = h >> 16;
    }
    /* Equal headers do not imply identical prototypes. Clear all learned
       layouts together when any witness requires a full refresh. */
    {
        for (unsigned c = 0; c < TY_NC; c++) { ty_s[c] = TY_NONE; ty_cp[c] = 0; ty_xpv[c] = 0; ty_iok[c] = 0; }
        for (unsigned e = 1; e < ty_ne; e++) ty_map[ty_sh[e]] = 0;
        ty_ne = 1;
        memset(ty_hs, 0, sizeof ty_hs); memset(ty_hk, 0, sizeof ty_hk);
        ty_epoch = vm->proto_epoch;
        ty_gc_epoch = vm->obj_hash_epoch;
    }
    /* Locate every global typed code touches; constants must hold their value and functions
       their closure. Missing globals leave their witness cleared so only roots depending on
       them decline entry; variable globals (kind 3) rely on global shape/overflow + ty_gc[k]. */
    for (unsigned k = 0; k < TY_NG; k++) {
        if (ty_gkind[k] == 255u || (k < TY_NC && !(TY_USED >> k & 1u))) continue;
        uint32_t slot = ty_gslot[k], cap = (uint16_t)(h >> 16), sv, gc, go;
        if (slot == UINT32_MAX) continue;
        if (slot < cap) { gc = vm->global_obj; go = OFF_OBJ_SLOTS + 4u * slot; }
        else {
            uint32_t ov = rd_u32(g + OFF_OBJ_OVERFLOW);
            if (!ov || slot - cap >= rd_u32(cage + ov + OFF_SVA_LEN)) continue;
            gc = ov; go = OFF_SVA_SLOTS + 4u * (slot - cap);
        }
        ty_gc[k] = gc; ty_go[k] = go;
        if (ty_gkind[k] == 3u) continue;
        sv = rd_u32(cage + gc + go);
        if (ty_gkind[k] == 1u && sv != ty_gval[k]) continue;
        if (ty_gkind[k] == 2u) {
            const uint8_t *f = cage + sv;
            if ((sv & STAG_MASK) != STAG_OBJECT || !sv || *f != CELL_CLOSURE || rd_u32(f + 4) != ty_gval[k] || rd_u32(f + 20) != vm->cur_module_id) continue;
        }
        TY_W(k, gc + go);
    }
    unsigned k = 0, d = 0;
    for (unsigned c = 0; c < TY_NC; c++) {
        if (!(TY_USED >> c & 1u)) {
            while (k < TY_NM && ty_m[k].cls == c) k++;
            while (d < TY_ND && ty_dk[d].cls == c) d++;
            continue;
        }
        uint32_t pv = ty_wa[c] ? ty_proto(vm, c) : 0u;
        if (!pv) {
            ty_wa[c] = 0u;
            while (k < TY_NM && ty_m[k].cls == c) k++;
            while (d < TY_ND && ty_dk[d].cls == c) d++;
            continue;
        }
        const uint8_t *p = cage + pv; uint64_t ph; memcpy(&ph, p, 8);
        int fresh = ph >> 16 != ty_pkey[c];
        unsigned w = TY_NG + 6u * c;
        uint32_t cl = ty_ctor(vm, c), props = rd_u32(cage + cl + OFF_CL_PROPS);
        uint64_t prh; memcpy(&prh, cage + props, 8);
        if (ty_nsid[c]) {
            /* The slot moves when its object gets more properties, which changes the shape. */
            uint32_t np = rd_u32(cage + rd_u32(cage + ty_wa[c]) + OFF_CL_PROPS);
            TY_W(w, ty_where(cage, np, ty_nslot[c]));
            TY_W(w + 5u, np + OFF_HDR_EXTRA);
        }
        TY_W(w + 1u, props + OFF_HDR_EXTRA);
        if (prh >> 16 != ty_prkey[c]) { ty_prslot[c] = ibex_aot_own_slot(vm, props, ty_psid[c]); ty_prkey[c] = prh >> 16; }
        TY_W(w + 2u, ty_where(cage, props, ty_prslot[c]));
        if (ty_wv[w + 2u] != pv) { ty_wa[w + 2u] = 0u; }
        TY_W(w + 3u, cl + OFF_CL_INSTANCE_SHAPE);
        TY_W(w + 4u, cl + OFF_CL_PROTO);
        for (; k < TY_NM && ty_m[k].cls == c; k++) {
            uint32_t sv;
            if (fresh) ty_mslot[k] = ibex_aot_own_slot(vm, pv, ty_m[k].sid);
            if (!inline_read_own_sv(cage, p, (uint16_t)(ph>>16), ty_mslot[k], &sv) || (sv & STAG_MASK) != STAG_OBJECT || !sv) continue;
            const uint8_t *m = cage + sv;
            if (*m != CELL_CLOSURE || rd_u32(m+4) != ty_m[k].fid || rd_u32(m+20) != vm->cur_module_id) continue;
            TY_W(TY_NG + 6u * TY_NC + k, ty_where(cage, pv, ty_mslot[k]));
        }
        for (; d < TY_ND && ty_dk[d].cls == c; d++) {
            if (fresh) ty_dslot[d] = ibex_aot_own_slot(vm, pv, ty_dk[d].sid);
            if (!inline_read_own_sv(cage, p, (uint16_t)(ph>>16), ty_dslot[d], &ty_pd[c][ty_dk[d].k])) continue;
            TY_W(TY_NG + 6u * TY_NC + TY_NM + d, ty_where(cage, pv, ty_dslot[d]));
        }
        if (fresh) { ty_pkey[c] = ph >> 16; ty_s[c] = TY_NONE; }
        if (pv != ty_xpv[c]) {
            uint8_t ok = 1;
            for (unsigned x = 0; x < TY_NX; x++) if (ty_xk[x].cls == c) ok &= (uint8_t)ibex_aot_ty_addable(vm, pv, ty_xk[x].sid);
            ty_xok[c] = ok; ty_xpv[c] = pv;
        }
        if (!ty_xok[c]) { ty_wa[c] = 0u; continue; }
        if ((TY_NEW >> c & 1u) && (pv != ty_cp[c] || !ty_cs[c])) ty_newshape(vm, c, pv);
        ty_pv[c] = pv;
    }
    /* Typed code tells classes apart by prototype and shape, which two classes with one prototype share. */
    for (unsigned c = 0; c < TY_NC; c++)
        for (unsigned d = c + 1u; d < TY_NC; d++)
            if (ty_wa[c] && ty_wa[d] && ty_pv[c] == ty_pv[d]) ty_wa[c] = ty_wa[d] = 0u;
#ifdef TY_HAS_DYN
    memset(ty_dyn_lim, 0, sizeof ty_dyn_lim);
    ty_ndyn_dep = 0u;
    {
        uint8_t seen[TY_NW];
        memset(seen, 0, sizeof seen);
        for (unsigned t = 0; t < TY_NDT; t++) {
            uint32_t off = ty_dt[t].off, len = ty_dt[t].len, ok = 1u;
            for (unsigned j = 0; j < len; j++) {
                if (!ty_wa[ty_dtd[off + j]]) { ok = 0u; break; }
            }
            if (!ok) continue;
            ty_dyn_lim[ty_dt[t].fid] = ty_dt[t].lim;
            for (unsigned j = 0; j < len; j++) {
                uint16_t w = ty_dtd[off + j];
                if (!seen[w]) { seen[w] = 1u; ty_active_dyn_deps[ty_ndyn_dep++] = w; }
            }
        }
    }
#endif
    uint32_t gov = rd_u32(g + OFF_OBJ_OVERFLOW);
    if (vm->global_obj - vm->nursery_start < vm->nursery_size || (gov && gov - vm->nursery_start < vm->nursery_size)) return 1;
    /* A minor collection can put another object at an address in the nursery. Witnesses are only
       trusted once neither their place nor what they hold lives there. */
    for (unsigned i = 0; i < TY_NW; i++) {
        uint32_t a = ty_wa[i], v = ty_wv[i], t = v & STAG_MASK;
        if (a && (a - vm->nursery_start < vm->nursery_size ||
                  ((t <= STAG_BOXED_DOUBLE || t == STAG_CELL) && (v & ~STAG_MASK) - vm->nursery_start < vm->nursery_size))) return 1;
    }
    ty_gobj = vm->global_obj; ty_gov = gov;
    ty_ok = 1;
    return 1;
}
static uint32_t ty_serial, ty_module;
/* Entry check of one root: room for the typed frames, then either nothing moved or changed
   shape since the last full check and this root's witnesses still hold, or a full check. */
IBEX_ALWAYS_INLINE int ty_fast(VmState *vm, CallFrame *fp, const uint16_t *dep, unsigned n, int need_dyn) {
    if (!vm->fuel_budget_left || vm->frames_end - fp < 66 ||
        vm->reg_stack_end - (fp->regs + fp->num_regs) < 64 * 40 || vm->aot_depth + 64u > IBEX_AOT_MAX_DEPTH) return 0;
    uint32_t serial = ibex_aot_ty_allowed(vm, TY_ARGS);
    if (!serial) return 0;
    if (__builtin_expect(serial != ty_serial || vm->cur_module_id != ty_module, 0)) {
        /* What follows was learned from another VM or another instance of this module. */
        ty_ok = 0; ty_interned = 0;
        memset(ty_prkey, 0, sizeof ty_prkey);
        for (unsigned r = 0; r < sizeof ty_stat / sizeof *ty_stat; r++) ty_stat[r].general = 0u;
        ty_serial = serial; ty_module = vm->cur_module_id;
    }
    uint32_t lim = 256u;
    uint32_t rf = (uint32_t)(vm->frames_end - fp - 2);
    uint32_t rr = (uint32_t)((vm->reg_stack_end - (fp->regs + fp->num_regs)) / 40);
    uint32_t ra = IBEX_AOT_MAX_DEPTH - vm->aot_depth;
    if (rf < lim) lim = rf;
    if (rr < lim) lim = rr;
    if (ra < lim) lim = ra;
    /* Only calls that can recurse look at the limit, so leave room for the others below them. */
    ty_top = fp + (lim - 1u - TY_CHAIN);
    const uint8_t *cage = vm->cage_base, *g = cage + vm->global_obj;
    uint64_t h; memcpy(&h, g, 8);
    int fresh = 0;
    if (!ty_ok || vm->obj_hash_epoch != ty_gc_epoch || vm->proto_epoch != ty_epoch || vm->global_obj != ty_gobj || h >> 16 != ty_gkey || rd_u32(g + OFF_OBJ_OVERFLOW) != ty_gov) {
        if (!ty_enter(vm)) return 0;
        fresh = 1;
    }
    for (unsigned i = 0; i < n; i++) {
        uint32_t a = ty_wa[dep[i]];
        /* What was missing at the last full check may exist by now. */
        if (__builtin_expect(!a || rd_u32(cage + a) != ty_wv[dep[i]], 0)) {
            if (fresh || !ty_enter(vm)) return 0;
            fresh = 1;
            i = (unsigned)-1;
        }
    }
#ifdef TY_HAS_DYN
    if (need_dyn) {
        for (unsigned i = 0; i < ty_ndyn_dep; i++) {
            uint32_t w = ty_active_dyn_deps[i], a = ty_wa[w];
            if (__builtin_expect(!a || rd_u32(cage + a) != ty_wv[w], 0)) {
                if (fresh || !ty_enter(vm)) return 0;
                fresh = 1;
                /* Re-check root's own deps too after refresh. */
                for (unsigned j = 0; j < n; j++) {
                    uint32_t aj = ty_wa[dep[j]];
                    if (!aj || rd_u32(cage + aj) != ty_wv[dep[j]]) return 0;
                }
                i = (unsigned)-1;
            }
        }
    }
#else
    (void)need_dyn;
#endif
    return 1;
}
/* Accept object v (masked header q) as an instance of a class in mask that has no known shape
   yet: its prototype is the class prototype and its fields sit in constructor order. */
static TY_COLD int ty_learn(VmState *vm, uint32_t v, uint64_t q, uint32_t mask) {
    const uint8_t *cage = vm->cage_base;
    if ((uint16_t)q != CELL_OBJECT) return 0;
    for (unsigned c = 0; c < TY_NC; c++) {
        if (!(mask >> c & 1u)) continue;
        if (!(TY_FIXED >> c & 1u)) {
            uint32_t pv = ty_proto(vm, c), e;
            if (pv && rd_u32(cage + v + OFF_OBJ_PROTO) == pv && (e = ty_shape_entry(vm, c, (uint32_t)(q >> 32))) && ty_qe(q) == e) return 1;
            continue;
        }
        uint32_t pv, n = ty_fo[c+1] - ty_fo[c], j = 0;
        if (ty_s[c] != TY_NONE) {
            /* The learned shape with another inline capacity (the constructor's allocation
               size settles after its first instances): follow it. */
            if (ty_s[c] >> 32 != q >> 32 || (uint16_t)(q >> 16) < n || rd_u32(cage + v + OFF_OBJ_PROTO) != ty_pv[c]) continue;
            ty_s[c] = q;
            return 1;
        }
        pv = ty_proto(vm, c);
        if (!pv || rd_u32(cage + v + OFF_OBJ_PROTO) != pv || (uint16_t)(q >> 16) < n) continue;
        /* Exactly the fields, and neither a prototype nor frozen: no own property hides a method,
           and a store cannot replace one. */
        uint8_t slots[TY_NF];
        if (ibex_aot_ty_layout(vm, (uint32_t)(q >> 32), &ty_f[ty_fo[c]], n, slots) != n) continue;
        while (j < n && slots[j] == j) j++;
        if (j == n) { ty_s[c] = q; return 1; }
    }
    return 0;
}
static TY_COLD void ty_barrier(VmState *vm, uint32_t obj, uint32_t val) { check_write_barrier(vm, vm->cage_base, obj, val); }
/* Slot of field k in object v of family class c (255 when absent), or 254 when typed code
   cannot tell. */
static TY_COLD uint32_t ty_slot(VmState *vm, uint32_t v, unsigned c, unsigned k);
/* Add field k to object v through the transition ordinary code made: its slot, or 254. */
static TY_COLD uint32_t ty_add_slow(VmState *vm, uint32_t v, unsigned c, unsigned k);
/* Entry for v as an instance of family class c, learning its shape if needed. */
static TY_COLD uint32_t ty_relearn(VmState *vm, uint32_t v, unsigned c) {
    uint64_t q = ty_shape(vm->cage_base, v);
    return ty_learn(vm, v, q, 1u << c) && ty_ec[ty_qe(q)] == c + 1u ? ty_qe(q) : 0u;
}
static TY_COLD uint32_t ty_slot(VmState *vm, uint32_t v, unsigned c, unsigned k) {
    uint32_t e = ty_ent(vm->cage_base, v);
    if (ty_ec[e] != c + 1u && !(e = ty_relearn(vm, v, c))) return 254u;
    ty_hot(c, e);
    return ty_sl[e][k];
}
static TY_COLD uint32_t ty_add_slow(VmState *vm, uint32_t v, unsigned c, unsigned k) {
    uint8_t *cage = vm->cage_base;
    uint32_t e = ty_ent(cage, v), t;
    if (ty_ec[e] != c + 1u && !(e = ty_relearn(vm, v, c))) return 254u;
    if (!(t = ty_ad[e][k]) && !(t = ty_learn_add(vm, e, c, k))) return 254u;
    uint32_t s = ty_sl[t][k];
    if (s >= (uint16_t)(rd_u32(cage + v) >> 16)) return 254u;
    memcpy(cage + v + 4, &ty_sh[t], 4);
    return s;
}
IBEX_ALWAYS_INLINE uint32_t ty_add(VmState *vm, uint32_t v, unsigned c, unsigned k) {
    uint8_t *cage = vm->cage_base;
    uint32_t e = ty_ent(cage, v), t;
    if (__builtin_expect(ty_ec[e] == c + 1u && (t = ty_ad[e][k]) != 0u, 1)) {
        uint32_t s = ty_sl[t][k];
        if (__builtin_expect(s < (uint16_t)(rd_u32(cage + v) >> 16), 1)) {
            memcpy(cage + v + 4, &ty_sh[t], 4);
            return s;
        }
    }
    return ty_add_slow(vm, v, c, k);
}
/* Lean comparisons: small integers, and for equality identical or object operands, inline.
   Anything else switches the running root to the general functions and deopts this once. */
IBEX_ALWAYS_INLINE uint32_t tl_general(void) { ty_cur->general = 1u; ty_cur->misses--; return 2u; }
#define TL_CMP(name, OP) IBEX_ALWAYS_INLINE uint32_t name(const uint8_t *cage, uint32_t a, uint32_t b) { \
    (void)cage; if (((a & 7u) == STAG_SMI) & ((b & 7u) == STAG_SMI)) return ty_int(a) OP ty_int(b); return tl_general(); }
TL_CMP(tl_lt, <) TL_CMP(tl_le, <=) TL_CMP(tl_gt, >) TL_CMP(tl_ge, >=)
IBEX_ALWAYS_INLINE uint32_t tl_eq(VmState *vm, const uint8_t *cage, int strict, uint32_t a, uint32_t b) {
    uint32_t ta = a & 7u;
    (void)vm; (void)cage;
    if (ta == (b & 7u) && (ta == STAG_SMI || ta == STAG_OBJECT)) return a == b;
    if (a == b && ta == 7u) return 1u;
    if (strict && (ta == STAG_OBJECT || (b & 7u) == STAG_OBJECT) && ((a | b) & 7u) == 7u) return 0u;
    return tl_general();
}
/* Certify `instanceof C` lazily against the shared cache; once certified for this epoch,
   `ty_inst` stays inline with a single byte check. */
static TY_COLD int ty_check_inst(VmState *vm, unsigned c) {
    uint32_t cl_off = ty_ctor(vm, c);
    if (!cl_off) return 0;
    const uint8_t *cage = vm->cage_base, *cl = cage + cl_off;
    uint32_t props = rd_u32(cl + OFF_CL_PROPS);
    if (!props) return 0;
    uint32_t shape = rd_u32(cage + props + OFF_HDR_EXTRA);
    const InstanceOfEntry *e = instanceof_entry(vm, shape);
    if (rd_u32(cl + OFF_CL_PROTO) != vm->function_proto || cage[props] != CELL_OBJECT ||
        !shape || e->rhs_props_shape != shape || e->proto_epoch != vm->proto_epoch ||
        e->rhs_proto != vm->function_proto || e->proto_slot >= (rd_u32(cage + props) >> 16) ||
        rd_u32(cage + props + OFF_OBJ_SLOTS + 4u * e->proto_slot) != ty_pv[c]) return 0;
    ty_iok[c] = 1u;
    return 1;
}
/* `v instanceof C` for class c: 0 or 1, or 2 when an exotic object is on the chain. */
IBEX_ALWAYS_INLINE uint32_t ty_inst(VmState *vm, const uint8_t *cage, uint32_t v, unsigned c) {
    if (__builtin_expect(!ty_iok[c] && !ty_check_inst(vm, c), 0)) return 2u;
    if ((v & STAG_MASK) != STAG_OBJECT || !v) return 0u;
    for (unsigned hops = 0; hops < 16u; hops++) {
        if (cage[v] != CELL_OBJECT) return 2u;
        v = rd_u32(cage + v + OFF_OBJ_PROTO);
        if (v == ty_pv[c]) return 1u;
        if (!v) return 0u;
    }
    return 2u;
}
/* `v instanceof f` for any function f the shared cache certifies (ordinary @@hasInstance and a
   data `prototype`), as the ordinary AOT fast path does; 2 when it cannot tell. */
static TY_COLD uint32_t ty_inst_dyn(VmState *vm, const uint8_t *cage, uint32_t v, uint32_t f) {
    uint32_t answer;
    return ibex_rt_instanceof_fast(vm, cage, unpack_sv(cage, v), unpack_sv(cage, f), &answer)
        ? answer : 2u;
}
/* Typed code keeps placeholders for values entry already checked: 255|kind<<8|id<<10 is a
   method closure (kind 0, function id), a constructor (1, class) or a class's global (2). */
static TY_COLD uint64_t ty_box(VmState *vm, const uint8_t *cage, uint32_t sv) {
    if ((sv & 0x800000ffu) != 255u) return unpack_sv(cage, sv);
    uint32_t id = sv >> 10, x = 0;
    if (((sv >> 8) & 3u) == 0u) return PTAG_OBJECT | ty_closure(vm, id);
    if (((sv >> 8) & 3u) == 1u) return PTAG_OBJECT | ty_ctor(vm, id);
    if (((sv >> 8) & 3u) == 3u) return unpack_sv(cage, rd_u32(cage + ty_gc[id] + ty_go[id]));
    const uint8_t *g = cage + vm->global_obj; uint64_t h; memcpy(&h, g, 8);
    inline_read_own_sv(cage, g, (uint16_t)(h>>16), ty_gslot[id], &x);
    return unpack_sv(cage, x);
}
/* Deopt: describe the frame of a typed callee that already wrote its registers to nregs. */
static TY_COLD void ty_frame(VmState *vm, CallFrame *nf, uint64_t *sregs, uint64_t *nregs, uint32_t fid, uint64_t cl, uint64_t thisv,
        const uint8_t *ret_ip, uint32_t dst_len, uint32_t caller) {
    nf->saved_ip = ret_ip; nf->saved_regs = sregs; nf->saved_ics = vm->funcs[caller].ics;
    nf->regs = nregs; nf->closure = cl; nf->this_val = thisv;
    nf->fn_id = fid; nf->num_regs = vm->funcs[fid].num_regs; nf->dst_reg = (uint8_t)dst_len; nf->call_len = (uint8_t)(dst_len >> 8);
    nf->argc = vm->funcs[fid].num_params; nf->mod_id = vm->cur_module_id;
}
/* Out of fuel at a call: leave the callee paused at its first instruction. */
static TY_COLD TyRet ty_pause(VmState *vm, CallFrame *nf, uint64_t *nregs, uint32_t fid, uint32_t a0, uint32_t a1, uint32_t a2) {
    uint32_t a[3] = {a0, a1, a2};
    for (unsigned r = 0; r < vm->funcs[fid].num_regs; r++)
        nregs[r] = r < vm->funcs[fid].num_params ? ty_box(vm, vm->cage_base, a[r]) : ETAG_UNDEFINED;
    vm->fp = nf; vm->cur_ip = vm->funcs[fid].code; vm->paused_regs = nregs; vm->paused_ics = vm->funcs[fid].ics;
    vm->fuel_budget_left = 0u;
    return (TyRet){0u, 2u, 0u, 0u};
}
typedef struct {
    CallFrame *fp;
    uint64_t reg_mask;
    uint8_t is_args;
    uint8_t argc;
    uint8_t pad[6];
    uint64_t vals[16];
} TyVaFix;
/* `ibex_aot_ty_fix_varargs` reads these records with the Rust layout. */
_Static_assert(sizeof(TyVaFix) == 152 && offsetof(TyVaFix, vals) == 24, "TyVaFix layout");
static TyVaFix ty_vaf[256];
static uint32_t ty_van;
static TY_COLD void ty_va_record(VmState *vm, CallFrame *fp, uint64_t mask, uint8_t is_args, const uint32_t *argv, uint32_t argc) {
    if (!mask) return;
    /* One record for each of at most 256 typed frames. */
    if (__builtin_expect(ty_van >= 256u, 0)) __builtin_trap();
    TyVaFix *f = &ty_vaf[ty_van++];
    f->fp = fp; f->reg_mask = mask; f->is_args = is_args; f->argc = (uint8_t)argc;
    for (uint32_t i = 0; i < argc; i++) f->vals[i] = ty_box(vm, vm->cage_base, argv[i]);
}
static TY_COLD void ty_frame_v(VmState *vm, CallFrame *nf, uint64_t *sregs, uint64_t *nregs, uint32_t fid, uint64_t cl, uint64_t thisv,
        const uint8_t *ret_ip, uint32_t dst_len, uint32_t caller, uint32_t argc) {
    ty_frame(vm, nf, sregs, nregs, fid, cl, thisv, ret_ip, dst_len, caller);
    nf->argc = argc;
}
static TY_COLD TyRet ty_pause_v(VmState *vm, CallFrame *nf, uint64_t *nregs, uint32_t fid, const uint32_t *argv, uint32_t argc) {
    uint32_t n = vm->funcs[fid].num_regs, p = vm->funcs[fid].num_params;
    uint32_t lim = (vm->funcs[fid].flags & FUNC_FLAG_NEEDS_ARGC) ? argc : p;
    for (unsigned r = 0; r < n; r++)
        nregs[r] = r < lim ? (r < argc ? ty_box(vm, vm->cage_base, argv[r]) : ETAG_UNDEFINED) : ETAG_UNDEFINED;
    vm->fp = nf; vm->cur_ip = vm->funcs[fid].code; vm->paused_regs = nregs; vm->paused_ics = vm->funcs[fid].ics;
    vm->fuel_budget_left = 0u;
    return (TyRet){0u, 2u, 0u, 0u};
}
/* The tables above belong to one VM at a time. Another thread runs ordinary code meanwhile. */
static uint32_t ty_busy;
#define TY_LOCK() (!__atomic_exchange_n(&ty_busy, 1u, __ATOMIC_ACQUIRE))
#define TY_UNLOCK() __atomic_store_n(&ty_busy, 0u, __ATOMIC_RELEASE)
#define TY_EXIT (INT32_MIN + 1)
static int32_t ty_continue(VmState *vm, CallFrame *f, uint64_t *ret);
/* Finish the materialized frames in ordinary code, innermost first. Each runs at the native
   depth it would have had there, so a callee overflows the stack at the same call. */
static TY_COLD int32_t ty_resume(VmState *vm, CallFrame *entry, uint64_t *out_ret) {
    uint32_t depth = vm->aot_depth;
    uint64_t ret = ETAG_UNDEFINED;
    int32_t st;
    for (CallFrame *f = vm->fp;; f--) {
        vm->fp = f;
        vm->aot_depth = depth + (uint32_t)(f - entry);
        st = ty_continue(vm, f, &ret);
        /* Typed functions have no handlers, so a throw leaves all of them. */
        if (st != DISPATCH_OK || f == entry) break;
        f->saved_regs[f->dst_reg] = ret;
        vm->cur_ip = f->saved_ip;
    }
    vm->aot_depth = depth;
    if (st == DISPATCH_OK) *out_ret = ret;
    return st;
}
/* An entry that left on a wrong guess, or entries that on average do too little work to pay for
   themselves, make the function wait for 16 refills at its loops or 1024 calls, and longer after
   a full check. An entry takes about 30 ns and 0.6 ns for each witness. The graph wins 30 ns back
   in 10 units of fuel where ordinary code is slow and in 33 in a list walk, where it is fast.
   A refill in a long run makes the next one try, which may be short, so a function may owe a few
   entries. It may bank the work of one slice.
   shortcut: witnesses are not charged, since no measured program lost by it, charge them if one does. */
#define TY_HOLD (16u * TY_REFILL)
#define TY_PAYS 28
#define TY_OWE (8 * TY_PAYS)
#define TY_BANK 16384
static uint64_t ty_fuel(const VmState *vm) { return vm->fuel_spent + vm->fuel_slice_granted - vm->fuel_budget_left; }
static void ty_settle(FuncExecMeta *fm, int32_t st, uint64_t work) {
    int64_t c = ty_cur->credit + (int64_t)work - TY_PAYS - ty_owed;
    uint32_t wait = TY_HOLD + 4u * ty_owed;
    if (wait > UINT16_MAX - 1u) wait = UINT16_MAX - 1u;
    ty_owed = 0u;
    ty_cur->credit = c < TY_BANK ? (int32_t)c : TY_BANK;
    if (st != INT32_MIN && !ty_cur->misses && c >= -TY_OWE) return;
    ty_cur->credit = 0;
    if (!fm->init_kind) fm->init_data = wait + 1u;
}
