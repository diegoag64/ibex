/* Cached own data operations in the interpreter dispatch unit. */

#include "dispatch_decimal.h"

#ifdef IBEX_ARM64_INTERP_FAST_PATHS
/* @ref LLP 0001#3.1 — keep mixed captures out of the vector loop.
 * Decode only this group so the next four can use SIMD again. */
static __attribute__((noinline)) void ibex_expand_four(const uint8_t *cage, const uint8_t *src, uint64_t *dst) {
    for (unsigned j = 0; j < 4; ++j) {
        uint32_t sv;
        memcpy(&sv, src + j * 4u, 4);
        dst[j] = unpack_sv(cage, sv);
    }
}
#endif

#if defined(IBEX_JIT) || defined(IBEX_ARM64_INTERP_FAST_PATHS)
/* @ref LLP 0007.019#2.2 — return the first matching own data
 * value in packed form, or zero on a miss. The shape fixes the logical
 * slot. The live capacity fixes its location. */
IBEX_ALWAYS_INLINE uint32_t packed_own_value(const uint8_t *cage, uint32_t owner, const Pic4 *ic) {
    const PicEntry *e = ic->entries;
    uint64_t hdr;
    const uint8_t *obj = cage + owner;
    memcpy(&hdr, obj, 8);
    if ((uint8_t)hdr != CELL_OBJECT || (uint32_t)(hdr >> 32) != e->shape_id) return 0;
    uint32_t cap = (uint16_t)(hdr >> 16), slot = e->slot;
    uint8_t kind = (uint8_t)e->kind_epoch;
    if (kind == PIC_OWN_OVERFLOW) slot += e->aux_u32;
    else if (kind != PIC_OWN_INLINE) return 0;
    if (slot < cap) {
        memcpy(&owner, obj + OFF_OBJ_SLOTS + (size_t)slot * 4u, 4);
    } else {
        uint32_t offset, len;
        memcpy(&offset, obj + OFF_OBJ_OVERFLOW, 4);
        if (!offset) return 0;
        memcpy(&len, cage + offset + OFF_SVA_LEN, 4);
        if (slot - cap >= len) return 0;
        memcpy(&owner, cage + offset + OFF_SVA_SLOTS + (size_t)(slot - cap) * 4u, 4);
    }
    return owner;
}

IBEX_ALWAYS_INLINE uint32_t init_object_slot(const uint8_t *cage, uint32_t owner, const Pic4 *ic) {
    owner = packed_own_value(cage, owner, ic);
    return (owner & STAG_MASK) == STAG_OBJECT ? owner : 0;
}
#endif

#include "dispatch_index_path.h"

IBEX_ALWAYS_INLINE uint8_t *own_inline_slot(uint8_t *obj, const Pic4 *pic) {
    uint64_t hdr;
    memcpy(&hdr, obj, 8);
    const PicEntry *e = pic->entries;
    if ((uint8_t)hdr != CELL_OBJECT || (uint32_t)(hdr >> 32) != e->shape_id ||
        (e->kind_epoch & 0xffu) != PIC_OWN_INLINE || e->slot >= ((uint32_t)hdr >> 16)) return NULL;
    return obj + OFF_OBJ_SLOTS + e->slot * 4u;
}

/* @ref LLP 0001#3.4 — expand successive own data reads following
 * RequireObject. A destination can replace the receiver. Commit it
 * and stop before another instruction can use the new receiver. */
static __attribute__((noinline)) const uint8_t *unpack_fields(
    const uint8_t *cage, const Pic4 *ics,
    uint64_t *regs, const uint8_t *ip, uint8_t src
) {
    uint64_t v = regs[src];
    if ((v & PTAG_MASK) != PTAG_OBJECT) return ip;
    const uint8_t *obj = cage + (uint32_t)v;
    uint64_t hdr;
    memcpy(&hdr, obj, 8);
    if ((uint8_t)hdr != CELL_OBJECT) return ip;
    while (*ip == OP_GET_BY_ID8 && ip[2] == src) {
        const PicEntry *e = ics[ip[4]].entries;
        if ((uint32_t)(hdr >> 32) != e->shape_id) break;
        if ((e->kind_epoch & 0xffu) != PIC_OWN_INLINE || e->slot >= ((uint32_t)hdr >> 16)) break;
        uint32_t sv;
        memcpy(&sv, obj + OFF_OBJ_SLOTS + e->slot * 4u, 4);
        uint64_t value;
        if ((sv & STAG_MASK) == STAG_OBJECT) value = PTAG_OBJECT | sv;
        else if (sv == SV_NULL) value = ETAG_NULL;
        else if ((sv & STAG_MASK) == STAG_SMI) value = f64_to_u64((double)((int32_t)sv >> 3));
        else break;
        uint8_t dst = ip[1];
        regs[dst] = value;
        ip += OP_LEN_GET_BY_ID8;
        if (dst == src) break;
    }
    return ip;
}

/* @ref LLP 0007.019#2.2 — both call paths require a present last element.
 * Leave sparse arrays and observable length changes to normal dispatch. */
IBEX_ALWAYS_INLINE int pop_array_element(uint8_t *cage, uint32_t off, uint64_t *out) {
    uint8_t *arr = cage + off;
    uint64_t header;
    memcpy(&header, arr, 8);
    uint32_t meta = (uint32_t)header, len = (uint32_t)(header >> 32), storage;
    if ((meta & (0xffu | FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY) return 0;
    memcpy(&storage, arr + 12, 4);
    if (!storage) return 0;
    if (!len) { *out = ETAG_UNDEFINED; return 1; }
    uint8_t *data = cage + storage;
    uint32_t initialized;
    memcpy(&initialized, data + OFF_SVA_LEN, 4);
    if (len > initialized) return 0;
    --len;
    if ((meta >> 16) == 1) {
        uint8_t *last = data + OFF_SVA_SLOTS + (size_t)len * 4;
        uint32_t sv;
        memcpy(&sv, last, 4);
        if (sv == SV_EMPTY) return 0;
        *out = unpack_sv(cage, sv);
        sv = SV_EMPTY;
        memcpy(last, &sv, 4);
    } else if ((meta >> 16) == 0) {
        double value;
        memcpy(&value, data + OFF_SVA_SLOTS + (size_t)len * 8, 8);
        *out = f64_to_u64(value);
    } else {
        return 0;
    }
    memcpy(data + OFF_SVA_LEN, &len, 4);
    memcpy(arr + 4, &len, 4);
    return 1;
}

#ifdef IBEX_JIT
/* @ref LLP 0007.019#2.2 — no JavaScript and no allocation. A miss
 * must leave the entire call available for normal execution. */
static __attribute__((unused, noinline)) int try_unary_predicate(
    VmState *vm, uint8_t *cage, const FuncExecMeta *f, uint64_t arg, uint64_t *out
) {
    uint64_t value;
    uint32_t answer;
    if (f->init_data == 0) {
        if (!inline_pic_get_own_props(cage, vm->global_obj, f->ics, &value) ||
            !ibex_rt_instanceof_fast(vm, cage, arg, value, &answer)) return 0;
    } else {
        uint32_t lit = vm->mod_strings[f->init_data - 1u];
        if (!lit) return 0;
        if (arg == ETAG_NULL || arg == ETAG_UNDEFINED) {
            value = ETAG_UNDEFINED;
        } else {
            uint32_t shape;
            if ((arg & PTAG_MASK) == PTAG_OBJECT) {
                uint64_t hdr;
                memcpy(&hdr, cage + (uint32_t)arg, 8);
                if ((uint8_t)hdr != CELL_OBJECT) return 0;
                shape = (uint32_t)(hdr >> 32);
            } else if (arg < FIRST_TAG_BITS) shape = SYNTH_SHAPE_NUMBER;
            else if ((arg & PTAG_MASK) == PTAG_STRING) shape = SYNTH_SHAPE_STRING;
            else if ((arg & ETAG_MASK) == ETAG_BOOL) shape = SYNTH_SHAPE_BOOLEAN;
            else return 0;
            if (!inline_pic_get_proto_synth(vm, cage, shape, f->ics, &value)) return 0;
        }
        uint64_t tag = inline_typeof_val(vm, cage, value);
        answer = (uint32_t)tag == lit || dispatch_str_strict_eq(vm, cage, tag, PTAG_STRING | lit);
    }
    *out = ETAG_BOOL | answer;
    return 1;
}
#endif

/* @ref LLP 0007.018#2.3 — call the live String or Number function
 * only on a primitive string. There is no coercion or user code. */
IBEX_ALWAYS_INLINE int string_conversion(
    VmState *vm, const uint8_t *cage, uint64_t callee, uint64_t arg, uint64_t *out
) {
    if ((callee & PTAG_MASK) != PTAG_OBJECT || (arg & PTAG_MASK) != PTAG_STRING) return 0;
    uint64_t header;
    memcpy(&header, cage + (uint32_t)callee, 8);
    if ((uint8_t)header != CELL_NATIVE_FN ||
        rd_u32(cage + (uint32_t)callee + OFF_NF_BOUND_CAP)) return 0;
    uint32_t bid = (uint32_t)(header >> 32);
    if (bid == BID_NUMBER_CTOR) return try_short_decimal(vm, arg, out);
    if (bid != BID_STRING_CTOR) return 0;
    *out = arg;
    return 1;
}

/* @ref LLP 0001#3.4 — own data reads of a global or its argument.
 * Keep intermediate receivers in registers for any later call or miss.
 * A closure's own slots belong to its separate properties object. */
#if (defined(IBEX_ARM64_INTERP_FAST_PATHS) && !defined(IBEX_JIT)) || \
    (defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
IBEX_ALWAYS_INLINE
#else
static __attribute__((noinline))
#endif
const uint8_t *global_chain(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *ip, uint32_t off, uint8_t dst
) {
#ifdef IBEX_FAST_NUMERIC_STEPS
    // The global may be the callee while the first read follows
    // a separate argument. Read its register after publishing dst.
    if (ip[2] != dst) {
        dst = ip[2];
        uint64_t receiver = regs[dst];
        if ((receiver & PTAG_MASK) != PTAG_OBJECT) return ip;
        off = (uint32_t)receiver;
    }
#else
    (void)vm;
#endif
    while (*ip == OP_GET_BY_ID8 && ip[2] == dst) {
        uint8_t *obj = cage + off;
        if (*obj == CELL_CLOSURE) {
            uint32_t props;
            memcpy(&props, obj + OFF_CL_PROPS, 4);
            if (!props) break;
            obj = cage + props;
        }
        uint8_t *slot = own_inline_slot(obj, ics + ip[4]);
        if (!slot) break;
        memcpy(&off, slot, 4);
#ifdef IBEX_FAST_NUMERIC_STEPS
        if ((off & STAG_MASK) == STAG_STRING) {
            uint64_t str = PTAG_STRING | (off & ~STAG_MASK);
            dst = ip[1];
            regs[dst] = str;
            ip += OP_LEN_GET_BY_ID8;
            if (*ip == OP_CALL1 && ip[3] == dst &&
                string_conversion(vm, cage, regs[ip[2]], str, regs + ip[1]))
                ip += OP_LEN_CALL1;
            break;
        }
#endif
        if ((off & STAG_MASK) != STAG_OBJECT) break;
        dst = ip[1];
        regs[dst] = PTAG_OBJECT | off;
        ip += OP_LEN_GET_BY_ID8;
    }
    return ip;
}

IBEX_ALWAYS_INLINE const uint8_t *global_result(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs,
    const uint8_t *next, uint32_t sv, uint8_t dst
) {
    if ((sv & STAG_MASK) == STAG_OBJECT && *next == OP_GET_BY_ID8) {
        regs[dst] = PTAG_OBJECT | sv;
        return global_chain(vm, cage, ics, regs, next, sv, dst);
    }
    regs[dst] = unpack_sv(cage, sv);
    return next;
}

#ifdef IBEX_INLINE_LEAF_GETTERS
/* @ref LLP 0001#8 — charge the same entry tick as a getter frame.
 * Read only the verified straight-line prefix. Each matched opcode falls through
 * to the next instruction. A hole or an indexed property needs ordinary access. */
#ifdef IBEX_JIT
#define IBEX_GETTER_SOURCE(fm, code) (fm)
static __attribute__((noinline)) int try_leaf_getter(
    uint8_t *cage, uint64_t callee, uint64_t receiver, const FuncExecMeta *fm, uint64_t *value
) {
    const uint8_t *code = fm->code;
#else
/* The inline helper needs only the already verified instruction pointer. */
#define IBEX_GETTER_SOURCE(fm, code) (code)
IBEX_ALWAYS_INLINE int try_leaf_getter(uint8_t *cage, uint64_t callee, uint64_t receiver,
                                      const uint8_t *code, uint64_t *value) {
#endif
    if (code[0] == OP_LOAD_THIS && code[2] == OP_RET && code[3] == code[1]) {
        *value = receiver;
        return 1;
    }
#ifdef IBEX_JIT
    /* @ref LLP 0001#8 — the getter's own cache guards the field.
     * Loading the constant must leave the field register intact. */
    if (code[0] == OP_LOAD_THIS && (code[2] == OP_GET_BY_ID8 || code[2] == OP_GET_BY_ID) && code[4] == code[1]
        && (receiver & PTAG_MASK) == PTAG_OBJECT) {
        const uint8_t *get = code + OP_LEN_LOAD_THIS;
        const uint8_t *next = get + OP_LENGTHS[*get];
        /* Both named reads end with the cache index. */
        const uint8_t *slot = own_inline_slot(cage + (uint32_t)receiver, fm->ics + next[-1]);
        if (!slot) return 0;
        uint32_t sv;
        memcpy(&sv, slot, 4);
        if ((*next != OP_LOAD_ONE && *next != OP_LOAD_I8) || next[1] == get[1]) return 0;
        const uint8_t *op = next + OP_LENGTHS[*next];
        _Static_assert(OP_LEN_ADD == OP_LEN_SUB, "arithmetic width");
        if ((*op != OP_ADD && *op != OP_SUB) || op[2] != get[1] || op[3] != next[1]
            || op[OP_LEN_ADD] != OP_RET || op[OP_LEN_ADD + 1] != op[1]) return 0;
        if ((sv & STAG_MASK) != STAG_SMI && (sv & STAG_MASK) != STAG_BOXED_DOUBLE) return 0;
        double number = u64_to_f64(unpack_sv(cage, sv));
        double delta = *next == OP_LOAD_ONE ? 1.0 : (double)(int8_t)next[2];
        *value = f64_to_u64(*op == OP_ADD ? number + delta : number - delta);
        return 1;
    }
#endif
    if (code[0] != OP_GET_UPVAL || code[3] != OP_GET_BY_IDX || code[1] != code[5]
        || code[7] != OP_RET || code[4] != code[8]) return 0;
    uint32_t capture;
    memcpy(&capture, cage + (uint32_t)callee + OFF_CL_UPVALS + (size_t)code[2] * 4u, 4);
    if ((capture & STAG_MASK) != STAG_OBJECT) return 0;
    const uint8_t *arr = cage + (capture & ~7u);
    uint64_t hdr;
    memcpy(&hdr, arr, sizeof(hdr));
    uint32_t meta = (uint32_t)hdr, index = code[6];
    if ((meta & (0xffu | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY
        || (meta >> 16) != 1u || index >= (uint32_t)(hdr >> 32)) return 0;
    uint32_t storage;
    memcpy(&storage, arr + OFF_ARR_STORAGE, sizeof(storage));
    if (storage == 0u) return 0;
    const uint8_t *data = cage + storage;
    uint32_t used;
    memcpy(&used, data + OFF_SVA_LEN, sizeof(used));
    if (index >= used) return 0;
    uint32_t sv;
    memcpy(&sv, data + OFF_SVA_SLOTS + (size_t)index * 4u, sizeof(sv));
    if (sv == SV_EMPTY) return 0;
    *value = unpack_sv(cage, sv);
    return 1;
}
#endif

#if defined(IBEX_JIT) && (defined(__x86_64__) || \
    (defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)))
extern int ibex_try_array_push_fast(VmState *, uint8_t *, uint64_t, const uint64_t *, uint32_t, uint64_t *);

/* @ref LLP 0032.002#2.4 — an object already fits in a compressed slot.
 * Use the same four-slot transition as the native helper for the first
 * object in an empty double array. Keep other growth in that helper. */
IBEX_ALWAYS_INLINE int append_object(
    VmState *vm, uint8_t *cage, uint32_t array, uint64_t arg
) {
    uint8_t *arr = cage + array;
    uint64_t h;
    memcpy(&h, arr, 8);
    if ((uint8_t)h != CELL_ARRAY) return 0;
#if defined(__aarch64__)
    /* @ref LLP 0031.007#charge — the first push can change the length of the second array. */
    if (ibex_may_defer_fill_lookup(vm, PTAG_OBJECT | array)) return 0;
#endif
    uint32_t proto, storage, props;
    memcpy(&proto, arr + 8, 4);
    memcpy(&storage, arr + 12, 4);
    memcpy(&props, arr + 16, 4);
    if (props || proto != vm->array_proto || (h & (FLAG_ARRAY_HAS_INDEX_PROPS | FLAG_FROZEN))) return 0;
    if ((h >> 16) == 0 && storage && vm->nursery_end - vm->nursery_ptr >= 32u) {
        uint32_t cap;
        memcpy(&cap, cage + storage + 4, 4);
        if (cap == 4u) {
            uint32_t off = vm->nursery_ptr;
            const uint32_t values[] = { CELL_SV_ARRAY, 4, 1, 0, (uint32_t)arg, SV_EMPTY, SV_EMPTY, SV_EMPTY };
            memcpy(cage + off, values, sizeof values);
            vm->nursery_ptr = off + 32u;
            h |= (UINT64_C(1) << 32) | (1u << 16);
            memcpy(arr, &h, 8);
            memcpy(arr + 12, &off, 4);
            check_write_barrier(vm, cage, array, off);
            return 1;
        }
    }
    if ((uint16_t)(h >> 16) == 1 && storage) {
        uint32_t len = (uint32_t)(h >> 32), cap;
        memcpy(&cap, cage + storage + 4, 4);
        if (len < cap) {
            uint32_t obj = (uint32_t)arg;
            memcpy(cage + storage + OFF_SVA_SLOTS + (size_t)len * 4u, &obj, 4);
            check_write_barrier(vm, cage, storage, obj);
            ++len;
            memcpy(cage + storage + OFF_SVA_LEN, &len, 4);
            memcpy(arr + 4, &len, 4);
            return 1;
        }
    }
    uint64_t ignored;
    return ibex_try_array_push_fast(vm, cage, PTAG_OBJECT | array, &arg, 1, &ignored);
}
#endif

/* @ref LLP 0001#3.4 — a one-byte Latin-1 code unit has the same
 * unsigned order as its UTF-16 value. Other layouts keep the usual path. */
IBEX_ALWAYS_INLINE int compare_single_units(
    const VmState *vm, const uint8_t *cage, uint64_t a, uint64_t b, int *order
) {
#if defined(IBEX_ARM64_INTERP_FAST_PATHS) && !defined(IBEX_JIT)
    if ((a & PTAG_MASK) != PTAG_STRING || (b & PTAG_MASK) != PTAG_STRING ||
        (uint64_t)(uint32_t)a + OFF_STR_INLINE_DATA >= vm->cage_size ||
        (uint64_t)(uint32_t)b + OFF_STR_INLINE_DATA >= vm->cage_size) return 0;
    const uint8_t *left = cage + (uint32_t)a, *right = cage + (uint32_t)b;
    uint64_t l, r;
    memcpy(&l, left, 8);
    memcpy(&r, right, 8);
    const uint64_t mask = UINT64_C(0xffffffff000000ff) | FLAG_TWO_BYTE;
    const uint64_t unit = (UINT64_C(1) << 32) | CELL_STRING_INLINE;
    if ((l & mask) != unit || (r & mask) != unit ||
        rd_u32(left + OFF_STR_INLINE_BYTE_LEN) != 1 ||
        rd_u32(right + OFF_STR_INLINE_BYTE_LEN) != 1) return 0;
    *order = (int)left[OFF_STR_INLINE_DATA] - (int)right[OFF_STR_INLINE_DATA];
    return 1;
#else
    return 0;
#endif
}

#ifdef IBEX_ARM64_INTERP_FAST_PATHS
/* @ref LLP 0007.019#2.2 — the comparison and the chosen arm have
 * independent cache orders, but share the same live receiver header. */
IBEX_ALWAYS_INLINE uint8_t *choice_slot(uint8_t *obj, uint64_t header, const Pic4 *pic) {
    uint32_t shape = (uint32_t)(header >> 32);
    const PicEntry *e = pic->entries;
    if (e->shape_id != shape) {
        if (e[1].shape_id == shape) e += 1;
        else if (e[2].shape_id == shape) e += 2;
        else if (e[3].shape_id == shape) e += 3;
        else return NULL;
    }
    if ((e->kind_epoch & 0xffu) != PIC_OWN_INLINE || e->slot >= ((uint32_t)header >> 16)) return NULL;
    return obj + OFF_OBJ_SLOTS + e->slot * 4u;
}

/* @ref LLP 0007.019#2.2 — logical and initialized lengths must
 * both cover the index before reading a packed or holey array. */
IBEX_ALWAYS_INLINE int read_array_field(
    uint8_t *cage, uint32_t off, int indexed, uint64_t arg, uint64_t *out
) {
    uint8_t *arr = cage + off;
    uint64_t hdr;
    memcpy(&hdr, arr, 8);
    if ((uint8_t)hdr != CELL_ARRAY) return 0;
    uint32_t len = (uint32_t)(hdr >> 32);
    if (!indexed) {
        *out = f64_to_u64((double)len);
        return 1;
    }
    uint32_t i, store, initialized;
    if (arg >= UINT64_C(0x41e0000000000000) || !decode_nonnegative_index(u64_to_f64(arg), &i) ||
        i >= len || ((uint32_t)hdr & FLAG_ARRAY_HAS_INDEX_PROPS)) return 0;
    memcpy(&store, arr + 12, 4);
    if (!store) return 0;
    const uint8_t *data = cage + store;
    memcpy(&initialized, data + OFF_SVA_LEN, 4);
    if (i >= initialized) return 0;
    uint16_t kind = (uint16_t)(hdr >> 16);
    if (kind == 0) {
        double value;
        memcpy(&value, data + OFF_SVA_SLOTS + (size_t)i * 8, 8);
        *out = f64_to_u64(value);
    } else {
        if (kind > 2) return 0;
        uint32_t sv;
        memcpy(&sv, data + OFF_SVA_SLOTS + (size_t)i * 4, 4);
        if (sv == SV_EMPTY) return 0;
        *out = unpack_sv(cage, sv);
    }
    return 1;
}

#ifndef IBEX_JIT
#ifdef IBEX_FAST_NUMERIC_STEPS
/* @ref LLP 0024.002#2.2 — consecutive fields share a temporary.
 * Cache the bytecode pattern alone. All source slots are checked again. */
typedef struct {
    const uint8_t *start, *end;
    uint8_t count, dst, saved;
} LiteralFields;

static __attribute__((noinline)) int read_fields(const uint8_t *get, uint8_t dst, LiteralFields *run) {
    uint8_t tmp = get[1], src = get[2], first = get[4];
    if (src == dst || tmp == dst || tmp == src) return 0;
    const uint8_t *p = get;
    uint8_t saved = tmp;
    unsigned n = 0;
    while (n < 16 && *p == OP_GET_BY_ID8 && p[1] == tmp && p[2] == src && p[4] == first + n) {
        const uint8_t *q = p + OP_LEN_GET_BY_ID8;
        const uint8_t *put = q;
        int move = *q == OP_MOV && q[2] == tmp && q[1] != src && q[1] != dst;
        if (move) put += OP_LEN_MOV;
        if (*put != OP_PUT_OWN_BY_SLOT || put[1] != dst || put[2] != n || put[3] != tmp) break;
        p = put + OP_LEN_PUT_OWN_BY_SLOT;
        ++n;
        if (move) { saved = q[1]; break; }
    }
    if (n < 4) return 0;
    *run = (LiteralFields){get, p, (uint8_t)n, dst, saved};
    return 1;
}

IBEX_ALWAYS_INLINE const uint8_t *copy_fields(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *get,
    uint8_t dst, uint8_t *literal, uint16_t capacity, LiteralFields *run
) {
    if ((get != run->start || run->dst != dst) && !read_fields(get, dst, run)) return NULL;
    uint64_t v = regs[get[2]];
    if ((v & PTAG_MASK) != PTAG_OBJECT) return NULL;
    uint32_t n = run->count;
    const uint8_t *obj = cage + (uint32_t)v;
    uint32_t meta = rd_u32(obj), shape = rd_u32(obj + OFF_HDR_EXTRA);
    if ((uint8_t)meta != CELL_OBJECT || (meta >> 16) < n || capacity < n ||
        (uint64_t)vm->nursery_ptr + n * 16u > vm->nursery_end) return NULL;
    const Pic4 *pic = ics + get[4];
    const uint32_t *values = (const uint32_t *)(obj + OFF_OBJ_SLOTS);
    for (uint32_t i = 0; i < n; ++i) {
        const PicEntry *e = pic[i].entries;
        if (e->shape_id != shape || e->slot != i || (uint8_t)e->kind_epoch != PIC_OWN_INLINE ||
            values[i] == SV_EMPTY) return NULL;
    }
    /* @ref LLP 0031.020#revised-ownership-boundary — retire private numbers. */
    vm->record_box_floor = 0;
    memcpy(literal + OFF_OBJ_SLOTS, values, n * sizeof(*values));
    uint64_t last = unpack_sv(cage, values[n - 1]);
    regs[get[1]] = last;
    regs[run->saved] = last;
    return run->end;
}
#endif

/* @ref LLP 0024.002#2.2 — consume only adjacent own reads into a
 * fresh literal. A miss resumes at the read, a failed pack at the store.
 * No allocation here can move either object or run guest code. */
IBEX_ALWAYS_INLINE const uint8_t *copy_literal_fields(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs,
    const uint8_t *get, uint8_t dst, uint8_t *literal, uint16_t capacity
) {
    uint8_t src = get[2];
    uint64_t value = regs[src];
    if ((value & PTAG_MASK) != PTAG_OBJECT || src == dst) return get;
    uint8_t *obj = cage + (uint32_t)value;
    uint64_t header;
    memcpy(&header, obj, 8);
    if ((uint8_t)header != CELL_OBJECT) return get;
    do {
        const uint8_t *put = get + OP_LEN_GET_BY_ID8;
        uint8_t tmp = get[1];
        if (*put != OP_PUT_OWN_BY_SLOT || put[1] != dst || put[3] != tmp ||
            tmp == dst || put[2] >= capacity) break;
        const uint8_t *slot = choice_slot(obj, header, ics + get[4]);
        if (!slot) break;
        uint32_t sv = rd_u32(slot);
        if (sv == SV_EMPTY) break;
        regs[tmp] = unpack_sv(cage, sv);
        // All other valid slots round-trip unchanged. Numeric boxes
        // need independent storage even when both fields start equal.
        if ((sv & STAG_MASK) == STAG_BOXED_DOUBLE && !try_pack_sv_fast(vm, cage, regs[tmp], &sv))
            return put;
        memcpy(literal + OFF_OBJ_SLOTS + 4u * put[2], &sv, 4);
        get = put + OP_LEN_PUT_OWN_BY_SLOT;
        if (tmp == src) break;
    } while (*get == OP_GET_BY_ID8 && get[2] == src);
    return get;
}

/* Keep both groups of tags in sync with modules_rt/interpreter.rs. */
enum {
    ARG_LENGTH = 36, ARG_ELEMENT, ARG_FIELD, ARG_NONNULL_FIELD,
    RETURN_FALSE, RETURN_TRUE, RETURN_UNDEFINED, NUMBER_TEST, FIRST_UNIT_TEST,
    GUARDED_RETURN = 47, UNUSED_ARGUMENT = 48
};

/* @ref LLP 0007.019#2.2 — only the first cached data read can
 * prove the second read of the very same property can be omitted.
 * Function.prototype is callable even if its cell is an ordinary object. */
IBEX_ALWAYS_INLINE int read_projected_own(
    const VmState *vm, uint8_t *cage, const FuncExecMeta *f, uint32_t off, uint64_t *out
) {
    uint8_t *obj = cage + off;
    uint64_t hdr;
    memcpy(&hdr, obj, sizeof(hdr));
    if ((uint8_t)hdr != CELL_OBJECT || off == vm->function_proto) return 0;
    uint8_t *slot = choice_slot(obj, hdr, f->ics);
    if (!slot) return 0;
    uint32_t sv = rd_u32(slot);
    if (sv == SV_EMPTY ||
        (f->init_kind == ARG_NONNULL_FIELD && (sv == SV_UNDEFINED || sv == SV_NULL))) return 0;
    *out = unpack_sv(cage, sv);
    return 1;
}

/* @ref LLP 0007.019#2.2 — the table depends only on the verified body.
 * Read the current method from the epoch-checked prototype cache. */
static __attribute__((noinline)) int try_integer_test(
    const VmState *vm, uint8_t *cage, const FuncExecMeta *f, uint64_t val, uint64_t *out
) {
    if (f->init_kind == FIRST_UNIT_TEST) {
        uint64_t fn;
        if ((val & PTAG_MASK) != PTAG_STRING ||
            !inline_pic_get_proto_synth(vm, cage, SYNTH_SHAPE_STRING, f->ics, &fn) ||
            (fn & PTAG_MASK) != PTAG_OBJECT ||
            cage[(uint32_t)fn] != CELL_NATIVE_FN ||
            rd_u32(cage + (uint32_t)fn + 4) != BID_STRING_CHAR_CODE_AT ||
            !inline_string_unit(vm, cage, val, BID_STRING_CHAR_CODE_AT, 0, &val)) return 0;
    }
    if (val >= FIRST_TAG_BITS) return 0;
    double n = u64_to_f64(val);
    if (!(n >= 32.0 && n < 128.0) || (double)(uint32_t)n != n) return 0;
    uint32_t i = (uint32_t)n - 32u;
    uint32_t bit = i < 64u ? f->loop_operands[i >> 3] >> (i & 7u)
                           : f->init_data >> (i - 64u);
    *out = ETAG_BOOL | (bit & 1u);
    return 1;
}

/* @ref LLP 0001#8 — a local cell initialized only to undefined
 * cannot escape through a direct return of undefined. Require space
 * for all the original allocations so none could have triggered GC. */
IBEX_ALWAYS_INLINE int guarded_return(
    const VmState *vm, const FuncExecMeta *f, uint64_t arg, uint64_t *out
) {
    if (vm->gc_stress || arg != (ETAG_BOOL | (f->init_data & 1u))) return 0;
    uint32_t cells = f->init_data >> 1;
    if ((uint64_t)vm->nursery_ptr + 16u * cells > vm->nursery_end) return 0;
    *out = ETAG_UNDEFINED;
    return 1;
}

#ifdef IBEX_FAST_NUMERIC_STEPS
/* @ref LLP 0032.004#2.2 — a position is only a hint. Confirm the
 * actual live key at this position in the current map entries. */
IBEX_ALWAYS_INLINE int map_get_at_index(
    VmState *vm, uint8_t *cage, const uint8_t *next, uint64_t *regs, uint64_t index
) {
    uint64_t key = regs[next[4]], receiver = regs[next[3]];
    if ((key & PTAG_MASK) != PTAG_STRING || (receiver & PTAG_MASK) != PTAG_OBJECT ||
        !plain_native(cage, regs[next[2]], BID_MAP_GET)) return 0;
    uint32_t i;
    if (!scan_index(index, &i)) return 0;
    if ((uint64_t)(uint32_t)receiver + OFF_COLL_PAD + 4u > vm->cage_size) return 0;
    const uint8_t *map = cage + (uint32_t)receiver;
    if ((rd_u32(map) & 0xffff00ffu) != CELL_MAP || !rd_u32(map + OFF_HDR_EXTRA)) return 0;
    uint32_t epoch = rd_u32(map + OFF_COLL_PAD), data = rd_u32(map + OFF_COLL_ENTRIES);
    if (!data || (epoch && epoch != vm->obj_hash_epoch)) return 0;
    if ((uint64_t)data + OFF_SVA_SLOTS + 8u * ((uint64_t)i + 1u) > vm->cage_size) return 0;
    const uint8_t *table = cage + data;
    uint32_t len = rd_u32(table + OFF_SVA_LEN);
    if (len > rd_u32(table + OFF_HDR_EXTRA) || 2u * i + 1u >= len) return 0;
    const uint8_t *e = table + OFF_SVA_SLOTS + (size_t)i * 8u;
    if (rd_u32(e) != ((uint32_t)key | STAG_STRING)) return 0;
    uint32_t sv = rd_u32(e + 4);
    if (sv == SV_EMPTY) return 0;
    regs[next[1]] = unpack_sv(cage, sv);
    return 1;
}

/* @ref LLP 0007.019#2.2 — for a verified Call2, resolve the
 * current callee and check both stack bounds before skipping entry. */
IBEX_ALWAYS_INLINE const FuncExecMeta *projected_call2(
    const VmState *vm, const uint8_t *cage, const uint8_t *call,
    const uint64_t *regs, const CallFrame *fp
) {
    uint64_t callee = regs[call[2]];
    if ((callee & PTAG_MASK) != PTAG_OBJECT) return NULL;
    const uint8_t *cl = cage + (uint32_t)callee;
    if (*cl != CELL_CLOSURE || rd_u32(cl + OFF_CL_MOD_ID) != vm->cur_module_id) return NULL;
    uint32_t id = rd_u32(cl + OFF_HDR_EXTRA);
    if (id >= vm->num_funcs) return NULL;
    const FuncExecMeta *f = vm->funcs + id;
    if (!f->code || f->aot_fn || (f->flags & FUNC_FLAG_CLASS_CTOR) || fp + 1 >= vm->frames_end ||
        (size_t)(vm->reg_stack_end - (regs + fp->num_regs)) < (f->num_regs < 2u ? 2u : f->num_regs))
        return NULL;
    return f;
}

IBEX_ALWAYS_INLINE int select_field(
    const VmState *vm, uint8_t *cage, const uint8_t *call, uint64_t *regs, const CallFrame *fp
) {
    const FuncExecMeta *f = projected_call2(vm, cage, call, regs, fp);
    if (!f || (f->init_kind != ARG_FIELD && f->init_kind != ARG_NONNULL_FIELD) ||
        f->num_params != 2u) return 0;
    uint64_t receiver = regs[call[3]];
    return (receiver & PTAG_MASK) == PTAG_OBJECT &&
           read_projected_own(vm, cage, f, (uint32_t)receiver, regs + call[1]);
}

/* @ref LLP 0001#8 — the addition produces a dead argument.
 * Keep every conversion that could execute user code. Recheck
 * the closure, frame capacity and boolean on every visit. */
IBEX_ALWAYS_INLINE int unused_argument(
    const VmState *vm, const uint8_t *cage, const uint8_t *ip, const CallFrame *fp,
    uint64_t *regs, uint64_t a, uint64_t b
) {
    if (fp->fn_id >= vm->num_funcs || fp->mod_id != vm->cur_module_id || fp->argc > ip[1]) return 0;
    const FuncExecMeta *caller = vm->funcs + fp->fn_id;
    if (caller->init_kind != UNUSED_ARGUMENT || !caller->code || caller->aot_fn ||
        ip != caller->code + caller->init_data) return 0;
    uint32_t index;
    if ((a & PTAG_MASK) != PTAG_STRING || !scan_index(b, &index)) return 0;
    // 256 bytes of text, ten digits and a header fit in 288 bytes.
    // The eight possible local cells need at most another 128.
    const uint8_t *str = cage + (uint32_t)a;
    if ((rd_u32(str) & (0xffu | FLAG_TWO_BYTE)) != CELL_STRING_INLINE ||
        rd_u32(str + OFF_HDR_EXTRA) > 256u || (uint64_t)vm->nursery_ptr + 416u > vm->nursery_end)
        return 0;
    const uint8_t *call = ip + OP_LEN_ADD;
    const FuncExecMeta *f = projected_call2(vm, cage, call, regs, fp);
    if (!f || f->init_kind != GUARDED_RETURN) return 0;
    if (!guarded_return(vm, f, regs[call[3]], regs + call[1])) return 0;
    regs[ip[1]] = ETAG_UNDEFINED;
    return 1;
}
#else
#define select_field(vm, cage, call, regs, fp) 0
#define map_get_at_index(vm, cage, next, regs, index) 0
#endif

IBEX_ALWAYS_INLINE int try_projection(
    VmState *vm, uint8_t *cage, const FuncExecMeta *f,
    uint32_t argc, uint64_t obj, uint64_t key, uint64_t *out
) {
    if (f->aot_fn) return 0;
    uint32_t kind = f->init_kind;
    if (kind == GUARDED_RETURN) return argc && guarded_return(vm, f, obj, out);
    if (f->num_params != argc) return 0;
    if (kind >= NUMBER_TEST) return try_integer_test(vm, cage, f, obj, out);
    if (kind >= RETURN_FALSE) {
        *out = kind == RETURN_UNDEFINED ? ETAG_UNDEFINED : ETAG_BOOL | (uint64_t)(kind == RETURN_TRUE);
        return 1;
    }
    if ((obj & PTAG_MASK) != PTAG_OBJECT) return 0;
    if (kind <= ARG_ELEMENT) {
        return read_array_field(cage, (uint32_t)obj, kind == ARG_ELEMENT, key, out);
    }
    return read_projected_own(vm, cage, f, (uint32_t)obj, out);
}

enum {
    READ_FIELD = 27, READ_LENGTH, READ_ELEMENT, READ_EQUAL_CHOICE,
    READ_UNEQUAL_CHOICE, FIELD_MASK
};

/* @ref LLP 0007.019#2.2 — enter only after closure verification and
 * stack checks. Resolve every live data slot before publishing a result.
 * No accessor, conversion, or callback may run during a probe. */
IBEX_ALWAYS_INLINE int field_method(
    const VmState *vm, uint8_t *cage, const FuncExecMeta *f, uint64_t callee, uint64_t receiver,
    uint32_t argc, uint64_t arg, uint64_t *out
) {
    if (f->aot_fn || f->num_params != argc || (receiver & PTAG_MASK) != PTAG_OBJECT) return 0;
    uint8_t *obj = cage + (uint32_t)receiver;
    uint64_t header;
    memcpy(&header, obj, 8);
    if ((uint8_t)header != CELL_OBJECT) return 0;
    uint8_t *slot = choice_slot(obj, header, f->ics);
    if (!slot) return 0;
    uint32_t sv = rd_u32(slot);
    if (sv == SV_EMPTY) return 0;
    uint8_t kind = f->init_kind;
    if (kind == READ_FIELD) {
        *out = unpack_sv(cage, sv);
        return 1;
    }
    if (kind == READ_LENGTH || kind == READ_ELEMENT) {
        if ((sv & STAG_MASK) != STAG_OBJECT) return 0;
        return read_array_field(cage, sv, kind == READ_ELEMENT, arg, out);
    }
    if ((sv & STAG_MASK) != STAG_SMI) return 0;
    const uint8_t *captures = cage + (uint32_t)callee + OFF_CL_UPVALS;
    if (kind == FIELD_MASK) {
        // @ref LLP 0001#8 — the caller reserves a tick before a flag change.
        enum { GLOBAL_MASK = 1, AND_BITS = 2, OR_BITS = 4 };
        uint32_t plan = f->init_data;
        uint32_t mask = plan & GLOBAL_MASK
            ? packed_own_value(cage, vm->global_obj, f->ics + 1)
            : rd_u32(captures + (plan ? 0 : 4));
        if ((mask & STAG_MASK) != STAG_SMI) return 0;
        if (plan >= AND_BITS) {
            // Check the writable property cache as well as the read cache.
            const Pic4 *put = f->ics + 1 + (plan & GLOBAL_MASK);
            if ((header & FLAG_FROZEN) || (uint32_t)receiver == vm->function_proto ||
                choice_slot(obj, header, put) != slot) return 0;
            // AND and OR of two packed integers preserve their common
            // low tag and signed range. No heap pointer can be produced.
            uint32_t value = (plan & OR_BITS) ? sv | mask : sv & mask;
            memcpy(slot, &value, sizeof(value));
            *out = ETAG_UNDEFINED;
            return 1;
        }
        if (sv & mask & ~STAG_MASK) { *out = ETAG_TRUE; return 1; }
        uint32_t tag = plan ? packed_own_value(cage, vm->global_obj, f->ics + 3) : rd_u32(captures);
        if ((tag & STAG_MASK) != STAG_SMI) return 0;
        *out = ETAG_BOOL | (uint64_t)(sv == tag);
        return 1;
    }

    if (kind != READ_EQUAL_CHOICE && kind != READ_UNEQUAL_CHOICE) return 0;
    uint32_t tag = rd_u32(captures);
    if ((tag & STAG_MASK) != STAG_SMI) return 0;
    int take_first = (sv == tag) == (kind == READ_EQUAL_CHOICE);
    uint8_t *arm = choice_slot(obj, header, f->ics + (take_first ? 1 : 2));
    if (!arm) return 0;
    sv = rd_u32(arm);
    if (sv == SV_EMPTY) return 0;
    *out = unpack_sv(cage, sv);
    return 1;
}
#endif
#endif

#if defined(IBEX_JIT) && ((defined(__x86_64__) && defined(__linux__)) || \
    (defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)))
/* @ref LLP 0001#3.4 — the first string load has committed. Stop at
 * the first missing literal, constructor miss or uncached property. */
IBEX_ALWAYS_INLINE const uint8_t *after_string_literal(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *next, uint8_t dst
) {
    uint32_t shape = SYNTH_SHAPE_STRING;
    if (*next == OP_LOAD_STR8) {
        uint32_t sp = vm->mod_strings[next[2]];
        if (!sp) return next;
        regs[next[1]] = PTAG_STRING | (uint64_t)sp;
        next += OP_LEN_LOAD_STR8;
        /* @ref LLP 0003#2 — the ordinary helper allocates a fresh RegExp
         * with its default prototype, no own property table and lastIndex zero. */
        if (*next != OP_CALL_BUILTIN || rd_u16(next + 2) != BID_REGEXP_CTOR || next[5] != 2)
            return next;
        uint64_t result;
        if (!ibex_try_call_builtin_extra(vm, cage, BID_REGEXP_CTOR, regs + next[4], 2, &result))
            return next;
        dst = next[1];
        regs[dst] = result;
        next += OP_LEN_CALL_BUILTIN;
        shape = SYNTH_SHAPE_REGEXP;
    }
    uint64_t value;
    if (*next != OP_GET_BY_ID8 || next[2] != dst ||
        !inline_pic_get_proto_synth(vm, cage, shape, ics + next[4], &value))
        return next;
    regs[next[1]] = value;
    next += OP_LEN_GET_BY_ID8;
    if (*next == OP_LOAD_STR8 && vm->mod_strings[next[2]]) {
        regs[next[1]] = PTAG_STRING | (uint64_t)vm->mod_strings[next[2]];
        next += OP_LEN_LOAD_STR8;
    }
    return next;
}
#endif

#ifdef IBEX_DIRECT_METHOD_CALLS
/* @ref LLP 0024.002#2.1 — only advance past a verified literal load. */
IBEX_ALWAYS_INLINE const uint8_t *after_load_str8(const uint8_t *load) {
    return *load == OP_LOAD_STR8 ? load + OP_LEN_LOAD_STR8 : NULL;
}
#endif

#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
const uint8_t *ibex_open_map_keys(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *ip, uint64_t map
);
#ifndef IBEX_JIT
/* @ref LLP 0032.003#2.3 — the branch target starts a separate
 * instruction. Only inspect its successor after matching the read. */
IBEX_ALWAYS_INLINE int starts_nullish_row(const uint8_t *body) {
    return *body == OP_GET_BY_VAL && body[OP_LEN_GET_BY_VAL] == OP_LOAD_NULL;
}
uint32_t ibex_skip_nullish_rows(const uint8_t *, uint64_t *, const uint8_t *, uint32_t);

/* Plans live in ibex_dispatch_enter and hold only immutable bytecode
 * positions and operands. Every use reads the current frame and heap. */
int ibex_compare_prefix(VmState *, uint64_t *, uint64_t);
#endif

#include "dispatch_map_lookup.h"
#include "dispatch_key_filter.h"

IBEX_ALWAYS_INLINE int try_cached_map_lookup(
    VmState *vm, uint8_t *cage, const PicEntry *first, uint64_t receiver,
    uint64_t key, uint64_t *result
) {
    uint32_t bid = cached_map_method(vm, cage, first, receiver);
    if (bid != BID_MAP_GET && bid != BID_MAP_HAS) return 0;
    if (try_map_key(vm, cage, receiver, key, bid, result)) return 1;
    return ibex_try_coll_lookup_fast(vm, cage, receiver, &key, (bid << 16) | 1u, result);
}

#endif

#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
/* @ref LLP 0001#3.4 — the first string would immediately replace a
 * double backing. Both cells are young and the caller checked room for
 * the larger double layout. Leave registers untouched on a miss. */
IBEX_ALWAYS_INLINE const uint8_t *start_string_array(
    VmState *vm, uint8_t *cage, uint64_t *regs, const uint8_t *next, uint8_t dst
) {
    const uint8_t *push = next;
    uint32_t str;
    if (*next == OP_LOAD_STR8) {
        push += OP_LEN_LOAD_STR8;
        if (*push != OP_ARRAY_PUSH || push[1] != dst || push[2] != next[1] || next[1] == dst)
            return NULL;
        str = vm->mod_strings[next[2]];
        if (!str) return NULL;
        regs[next[1]] = PTAG_STRING | str;
    } else if (*next == OP_ARRAY_PUSH && next[1] == dst && next[2] != dst) {
        uint64_t value = regs[next[2]];
        if ((value & (PTAG_MASK | STAG_MASK)) != PTAG_STRING) return NULL;
        str = (uint32_t)value;
    } else return NULL;

    const uint8_t *after = push + OP_LEN_ARRAY_PUSH;
    uint32_t len = 1u, second = SV_EMPTY;
    if (*after == OP_ARRAY_PUSH && after[1] == dst && after[2] == push[2]) {
        ++len;
        second = str | STAG_STRING;
        after += OP_LEN_ARRAY_PUSH;
    }
    uint32_t off = vm->nursery_ptr;
    const uint32_t cells[] = {
        CELL_SV_ARRAY, 4, len, 0, str | STAG_STRING, second, SV_EMPTY, SV_EMPTY,
        CELL_ARRAY | (1u << 16), len, vm->array_proto, off, 0, vm->empty_shape_id
    };
    memcpy(cage + off, cells, sizeof cells);
    vm->nursery_ptr = off + sizeof cells;
    regs[dst] = PTAG_OBJECT | (off + 32u);
    return after;
}

/* @ref LLP 0001#3.4 — fill a fresh array from cached numeric fields.
 * No getter, allocation or collection can observe the unpublished lengths. */
IBEX_ALWAYS_INLINE const uint8_t *push_number_fields(
    uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *ip,
    uint8_t dst, uint8_t *arr, uint8_t *data, uint32_t cap
) {
    uint32_t n = 0;
    while (n < cap && *ip == OP_GET_BY_ID8 && ip[1] != dst) {
        const uint8_t *push = ip + OP_LEN_GET_BY_ID8;
        if (*push != OP_ARRAY_PUSH || push[1] != dst || push[2] != ip[1]) break;
        uint64_t src = regs[ip[2]];
        if ((src & PTAG_MASK) != PTAG_OBJECT) break;
        const uint8_t *slot = own_inline_slot(cage + (uint32_t)src, ics + ip[4]);
        if (!slot) break;
        uint32_t sv;
        memcpy(&sv, slot, 4);
        if ((sv & STAG_MASK) != STAG_BOXED_DOUBLE && (sv & STAG_MASK) != STAG_SMI) break;
        uint64_t value = unpack_sv(cage, sv);
        regs[ip[1]] = value;
        memcpy(data + OFF_DA_ELEMS + (size_t)n * 8, &value, 8);
        ++n;
        ip = push + OP_LEN_ARRAY_PUSH;
    }
    memcpy(data + OFF_DA_LEN, &n, 4);
    memcpy(arr + OFF_HDR_EXTRA, &n, 4);
    return ip;
}

/* @ref LLP 0001#3.4 — an in-range index on one array can also
 * address a different array. Check both lengths on each read. */
IBEX_ALWAYS_INLINE int present_element(
    const uint8_t *cage, uint64_t *regs, const uint8_t *get, uint32_t idx
) {
    uint64_t base = regs[get[2]];
    if ((base & PTAG_MASK) != PTAG_OBJECT) return 0;
    const uint8_t *arr = cage + (uint32_t)base;
    uint64_t head;
    memcpy(&head, arr, 8);
    uint32_t meta = (uint32_t)head;
    if ((meta & (0xffu | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY ||
        (meta >> 16) == 0 || (meta >> 16) > 2 || idx >= (uint32_t)(head >> 32)) return 0;
    uint32_t off, count, sv;
    memcpy(&off, arr + OFF_ARR_STORAGE, 4);
    if (!off) return 0;
    const uint8_t *data = cage + off;
    memcpy(&count, data + OFF_SVA_LEN, 4);
    if (idx >= count) return 0;
    memcpy(&sv, data + OFF_SVA_SLOTS + (size_t)idx * 4, 4);
    if (sv == SV_EMPTY) return 0;
    regs[get[1]] = unpack_sv(cage, sv);
    return 1;
}

// @ref LLP 0001#8 — only take forward branches, leaving every backedge charged.
static __attribute__((noinline)) const uint8_t *forward_index(
    const uint8_t *cage, uint64_t *regs, const uint8_t *ip, uint32_t len
) {
    const uint8_t *test = ip + OP_LEN_GET_LENGTH;
    uint8_t key = test[1];
    if (test[2] != ip[1] || (int8_t)test[3] <= 0) return test;
    const uint8_t *get = test + test[3];
    if (*get != OP_GET_BY_VAL || get[3] != key) return test;
    uint64_t value = regs[key];
    uint32_t idx;
    if (value >= UINT64_C(0x41e0000000000000) ||
        !decode_nonnegative_index(u64_to_f64(value), &idx) || idx >= len) return test;
    if (!present_element(cage, regs, get, idx)) return get;
    const uint8_t *load = get + OP_LEN_GET_BY_VAL;
    if (*load != OP_LOAD_NULL) return load;
    const uint8_t *branch = load + OP_LEN_LOAD_NULL;
    if (*branch != OP_JSTRICT_NEQ8 || branch[1] != get[1] || branch[2] != load[1] ||
        (int8_t)branch[3] <= 0) return load;
    regs[load[1]] = ETAG_NULL;
    if (regs[get[1]] != ETAG_NULL) return branch + branch[3];
    const uint8_t *other = branch + OP_LEN_JSTRICT_NEQ8;
    if (*other != OP_GET_BY_VAL || other[3] != key || key == get[1] || key == load[1] ||
        !present_element(cage, regs, other, idx)) return other;
    const uint8_t *check = other + OP_LEN_GET_BY_VAL;
    if (*check != OP_JNULLISH8 || check[1] != other[1] || (int8_t)check[2] <= 0) return check;
    uint64_t v = regs[check[1]];
    return check + (v == ETAG_NULL || v == ETAG_UNDEFINED ? check[2] : OP_LEN_JNULLISH8);
}

/* @ref LLP 0001#3.4 — GetLength has already published the length.
 * Start with an in-range fallthrough and an own object read. */
static __attribute__((noinline)) const uint8_t *next_array_object(
    const VmState *vm, uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *ip,
    const uint8_t *arr, uint32_t meta, uint32_t len
) {
    const uint8_t *test = ip + OP_LEN_GET_LENGTH;
    if (test[1] != ip[1] || ip[1] == ip[2] || (meta & FLAG_ARRAY_HAS_INDEX_PROPS) ||
        (meta >> 16) == 0 || (meta >> 16) > 2) return test;
    const uint8_t *get = test + OP_LEN_JLE_N;
    if (*get != OP_GET_BY_VAL || get[2] != ip[2] || get[3] != test[2]) return test;
    uint64_t key = regs[test[2]];
    uint32_t idx;
    if (key >= UINT64_C(0x41e0000000000000) ||
        !decode_nonnegative_index(u64_to_f64(key), &idx) || idx >= len) return test;
    uint32_t off, count, sv;
    memcpy(&off, arr + OFF_ARR_STORAGE, 4);
    if (!off) return test;
    const uint8_t *data = cage + off;
    memcpy(&count, data + OFF_SVA_LEN, 4);
    if (idx >= count) return test;
    memcpy(&sv, data + OFF_SVA_SLOTS + (size_t)idx * 4, 4);
    if ((sv & STAG_MASK) != STAG_OBJECT) return test;
    regs[get[1]] = PTAG_OBJECT | sv;
    const uint8_t *next = get + OP_LEN_GET_BY_VAL;
    if (*next == OP_ADD_I8_N && next[2] == get[3] && get[1] != get[3] && next[3] == 1) {
        regs[next[1]] = f64_to_u64((double)(idx + 1));
        next += OP_LEN_ADD_I8_N;
        if (*next == OP_MOV) {
            regs[next[1]] = regs[next[2]];
            next += OP_LEN_MOV;
        }
    }
    /* @ref LLP 0001#3.4 — continue a numeric filter after the array
     * read. Each instruction sees the current register file. A miss
     * resumes at its own bytecode before any coercion or getter. */
    while (*next == OP_GET_BY_ID8) {
        uint64_t src = regs[next[2]];
        if ((src & PTAG_MASK) != PTAG_OBJECT) break;
        const uint8_t *slot = own_inline_slot(cage + (uint32_t)src, ics + next[4]);
        if (!slot) break;
        uint32_t field;
        memcpy(&field, slot, 4);
        if ((field & STAG_MASK) != STAG_BOXED_DOUBLE && (field & STAG_MASK) != STAG_SMI) break;
        uint64_t value = unpack_sv(cage, field);
        uint8_t atom = next[3];
repeat_numeric_read:
        regs[next[1]] = value;
        next += OP_LEN_GET_BY_ID8;
        if (*next == OP_LOAD_CONST_F64) {
            regs[next[1]] = f64_to_u64(vm->consts[rd_u16(next + 2)]);
            next += OP_LEN_LOAD_CONST_F64;
        }
        if (*next == OP_ADD || *next == OP_ADD_N) {
            uint64_t a = regs[next[2]], b = regs[next[3]];
            if (a >= FIRST_TAG_BITS || b >= FIRST_TAG_BITS) break;
            regs[next[1]] = f64_to_u64(u64_to_f64(a) + u64_to_f64(b));
            next += OP_LEN_ADD;
        }
        if (*next == OP_LOAD_I8) {
            regs[next[1]] = f64_to_u64((double)(int8_t)next[2]);
            next += OP_LEN_LOAD_I8;
        }
        /* Leave backedges and the JIT entry for an 'in' loop to dispatch. */
        if (*next != OP_JLESS8 || (int8_t)next[3] <= 0 || next[next[3]] == OP_IN) break;
        uint64_t a = regs[next[1]], b = regs[next[2]];
        if (a >= FIRST_TAG_BITS || b >= FIRST_TAG_BITS) break;
        if (u64_to_f64(a) < u64_to_f64(b)) {
            next += next[3];
            break;
        }
        next += OP_LEN_JLESS8;
        /* @ref LLP 0001#3.4 — no guest call or heap write intervened.
         * Recheck the live receiver since any destination can alias it. */
        if (*next == OP_GET_BY_ID8 && next[3] == atom && regs[next[2]] == src) {
            goto repeat_numeric_read;
        }
    }
    /* @ref LLP 0001#3.4 — a short forward jump neither charges a
     * backedge nor enters a JIT region. Follow at most one. */
    if (*next == OP_JMP8 && (int8_t)next[1] > 0) return next + next[1];
    return next;
}

/* @ref LLP 0007.019#2.2 — only follow present own data slots. All
 * temporaries stay private until the last check succeeds. */
IBEX_ALWAYS_INLINE uint32_t field_object(uint8_t *cage, uint32_t receiver, const Pic4 *ic) {
    uint8_t *slot = own_inline_slot(cage + receiver, ic);
    if (!slot) return 0;
    uint32_t sv;
    memcpy(&sv, slot, 4);
    return (sv & STAG_MASK) == STAG_OBJECT ? sv : 0;
}

/* @ref LLP 0007.019#2.2 — the only equality here is between two
 * small integers. Any other input could require a coercion or a call. */
IBEX_ALWAYS_INLINE int try_field_comparison(
    const VmState *vm, uint8_t *cage, const FuncExecMeta *f, uint32_t receiver, uint64_t *out
) {
    const Pic4 *ics = f->ics;
    uint64_t header;
    memcpy(&header, cage + receiver, 8);
    if ((uint8_t)header != CELL_OBJECT) return 0;
    uint8_t *left = choice_slot(cage + receiver, header, ics);
    if (!left) return 0;
    uint32_t lhs, rhs, sv;
    memcpy(&lhs, left, 4);
    // @ref LLP 0007.019#2.2 — no guest callbacks between the read and Not.
    if (f->init_kind == FIELD_NOT) {
        if ((lhs & STAG_MASK) == STAG_OBJECT || lhs == SV_TRUE) *out = ETAG_FALSE;
        else if (lhs == SV_NULL || lhs == SV_UNDEFINED || lhs == SV_FALSE) *out = ETAG_TRUE;
        else if ((lhs & STAG_MASK) == STAG_SMI) *out = ETAG_BOOL | (lhs == STAG_SMI);
        else return 0;
        return 1;
    }
    if ((lhs & STAG_MASK) != STAG_SMI) return 0;
    uint64_t owner;
    if (!inline_pic_get_own_props(cage, vm->global_obj, ics + 1, &owner) ||
        (owner & PTAG_MASK) != PTAG_OBJECT) return 0;
    uint8_t *right = own_inline_slot(cage + (uint32_t)owner, ics + 2);
    if (!right) return 0;
    memcpy(&rhs, right, 4);
    if ((rhs & STAG_MASK) != STAG_SMI) return 0;
    if (f->init_kind != FIELD_CHOICE) {
        *out = ETAG_BOOL | ((lhs == rhs) == (f->init_kind == FIELD_EQ));
        return 1;
    }
    uint8_t *result = choice_slot(cage + receiver, header, ics + (lhs == rhs ? 3 : 4));
    if (!result) return 0;
    memcpy(&sv, result, 4);
    if (sv == SV_EMPTY) return 0;
    *out = (sv & STAG_MASK) == STAG_OBJECT ? PTAG_OBJECT | sv : unpack_sv(cage, sv);
    return 1;
}

/* @ref LLP 0007.019#2.2 — the array lookup can return any JS value.
 * Check the live native after resolving the method and before mutation. */
IBEX_ALWAYS_INLINE int field_stack(
    VmState *vm, uint8_t *cage, const FuncExecMeta *f, uint32_t off, uint64_t arg, uint64_t *out
) {
    uint64_t callee, native;
    uint64_t array = PTAG_OBJECT | off;
    uint32_t proto, props;
    /* @ref LLP 0031.007#charge — preserve the deferred lookup before a
     * possible fill. Both callers have checked the array cell kind. */
    memcpy(&proto, cage + off + OFF_ARR_PROTO, 4);
    memcpy(&props, cage + off + OFF_ARR_PROPS, 4);
    if (props || proto != vm->array_proto || ibex_may_defer_fill_lookup(vm, array) ||
        !inline_pic_get_proto_synth(vm, cage, SYNTH_SHAPE_ARRAY, f->ics + 1, &callee) ||
        (callee & PTAG_MASK) != PTAG_OBJECT) return 0;
    memcpy(&native, cage + (uint32_t)callee, 8);
    if ((uint8_t)native != CELL_NATIVE_FN) return 0;
    if (f->init_kind == FORWARD_ARRAY_READ) {
        return (native >> 32) == BID_ARRAY_POP && pop_array_element(cage, off, out);
    }
    // With an object argument a failed push cannot have reserved a number box.
    if ((native >> 32) != BID_ARRAY_PUSH || vm->gc_stress ||
        vm->array_push_clean_epoch != vm->proto_epoch ||
        (arg & PTAG_MASK) != PTAG_OBJECT ||
        !append_object(vm, cage, off, arg)) return 0;
    *out = ETAG_UNDEFINED;
    return 1;
}

/* @ref LLP 0007.019#2.2 — a signed comparison preserves the order of packed integers. */
IBEX_ALWAYS_INLINE int compare_arguments(
    uint8_t *cage, const FuncExecMeta *f, uint64_t a, uint64_t b, uint32_t *take
) {
    if ((a & PTAG_MASK) != PTAG_OBJECT || (b & PTAG_MASK) != PTAG_OBJECT) return 0;
    uint8_t *left = own_inline_slot(cage + (uint32_t)a, f->ics);
    uint8_t *right = own_inline_slot(cage + (uint32_t)b, f->ics + 1);
    if (!left || !right) return 0;
    int32_t x, y;
    memcpy(&x, left, 4);
    memcpy(&y, right, 4);
    if ((x & STAG_MASK) != STAG_SMI || (y & STAG_MASK) != STAG_SMI) return 0;
    *take = f->init_kind == FIELD_LT ? x < y : x > y;
    return 1;
}

/* @ref LLP 0007.019#2.2 — check the method on the saved receiver before
 * comparing the original arguments. Publish only the selected object. */
__attribute__((noinline)) int ibex_select_argument(
    VmState *vm, uint8_t *cage, const FuncExecMeta *f, uint32_t id, uint64_t receiver,
    const CallFrame *pending, const uint64_t *base, const uint64_t *args, uint64_t *out
) {
    uint64_t callee;
    if ((receiver & PTAG_MASK) != PTAG_OBJECT || f->aot_fn || !vm->jit_fns ||
        vm->jit_depth >= IBEX_AOT_MAX_DEPTH || pending + 1 >= vm->frames_end ||
        vm->jit_fns[id] || vm->jit_hotness[id] != 0xffffu ||
        !inline_pic_get_obj(vm, cage, receiver, f->ics, &callee)) return 0;
    uint32_t child = forwarded_closure_id(vm, callee);
    if (child == UINT32_MAX) return 0;
    const FuncExecMeta *g = vm->funcs + child;
    uint32_t take;
    if ((g->init_kind != FIELD_LT && g->init_kind != FIELD_GT) ||
        !g->code || g->aot_fn || !vm->jit_fns[child] ||
        vm->reg_stack_end - base < f->num_regs + g->num_regs ||
        !compare_arguments(cage, g, args[0], args[1], &take)) return 0;
    *out = take ? args[0] : args[1];
    return 1;
}

/* @ref LLP 0007.019#2.2 — only own data fields and a live numeric limit. */
IBEX_ALWAYS_INLINE int within_limit(
    VmState *vm, uint8_t *cage, const Pic4 *ics, uint32_t receiver, uint64_t arg
) {
    if (arg >= FIRST_TAG_BITS) return 0;
    const uint8_t *slot = own_inline_slot(cage + receiver, ics);
    if (!slot) return 0;
    uint32_t pos, shape;
    memcpy(&pos, slot, 4);
    if ((pos & STAG_MASK) != STAG_SMI) return 0;
    uint32_t owner = field_object(cage, receiver, ics + 1);
    if (!owner) return 0;
    uint8_t *child = cage + owner;
    uint64_t len;
    if (*child != CELL_OBJECT) return 0;
    memcpy(&shape, child + 4, 4);
    const PicEntry *e = ics[2].entries;
    if (shape == e->shape_id && (e->kind_epoch & 0xffu) == PIC_DATAVIEW_BYTE_LEN) {
        if (shape != vm->dataview_shape_id ||
            ibex_try_getter_entry(vm, cage, child, e, &len) != 1) return 0;
    } else if (!inline_pic_get_own_props(cage, owner, ics + 2, &len)) return 0;
    return len < FIRST_TAG_BITS && u64_to_f64(len) >= (double)((int32_t)pos >> 3) + u64_to_f64(arg);
}

__attribute__((noinline)) uint32_t ibex_try_field_read(
    VmState *vm, uint8_t *cage, const FuncExecMeta *f, uint32_t id,
    uint64_t receiver, uint32_t argc, uint64_t arg, uint32_t budget,
    const CallFrame *pending, const uint64_t *base, uint64_t *out
) {
    if (budget <= 1u || (receiver & PTAG_MASK) != PTAG_OBJECT || argc != f->num_params ||
        f->aot_fn || !vm->jit_fns || vm->jit_depth >= IBEX_AOT_MAX_DEPTH ||
        vm->jit_fns[id] || vm->jit_hotness[id] != 0xffffu) return 0;
    if (f->init_kind == LIMIT_GUARD) {
        if (!within_limit(vm, cage, f->ics, (uint32_t)receiver, arg)) return 0;
        *out = ETAG_UNDEFINED;
        return 1;
    }
    if (f->init_kind >= FIELD_CHOICE && f->init_kind <= FIELD_NOT) {
        return try_field_comparison(vm, cage, f, (uint32_t)receiver, out);
    }
    uint32_t off = field_object(cage, (uint32_t)receiver, f->ics);
    if (!off) return 0;
    if (cage[off] == CELL_ARRAY && (f->init_kind == FIELD_PUSH ||
            (f->init_kind == FORWARD_ARRAY_READ && f->init_data))) {
        return field_stack(vm, cage, f, off, arg, out);
    }
    uint32_t ticks = 1;
    if (f->init_kind == FORWARD_ARRAY_READ || f->init_kind == FIELD_PUSH) {
        /* @ref LLP 0007.019#2.2 — re-resolve before bypassing either frame. The second
         * closure must also have completed warmup and have stack space. */
        uint64_t callee;
        if (budget <= 2u || pending + 1 >= vm->frames_end || cage[off] != CELL_OBJECT ||
            !inline_pic_get_obj(vm, cage, PTAG_OBJECT | off, f->ics + 1, &callee)) return 0;
        uint32_t child = forwarded_closure_id(vm, callee);
        if (child == UINT32_MAX) return 0;
        const FuncExecMeta *g = vm->funcs + child;
        int push = f->init_kind == FIELD_PUSH;
        if ((push && !f->init_data) || g->init_kind != (push ? FIELD_PUSH : FIELD_ARRAY_READ) ||
            g->num_params != argc || !g->code || g->aot_fn || vm->jit_fns[child] || vm->jit_hotness[child] != 0xffffu ||
            vm->reg_stack_end - base < f->num_regs + g->num_regs) return 0;
        off = field_object(cage, off, g->ics);
        if (!off) return 0;
        if (push) {
            if (cage[off] != CELL_ARRAY || !field_stack(vm, cage, g, off, arg, out)) return 0;
            return 2;
        }
        ticks = 2;
    }
    return read_array_field(cage, off, argc != 0, arg, out) ? ticks : 0;
}
#endif

#ifdef IBEX_FAST_NUMERIC_STEPS
/* @ref LLP 0001#3.4 — cache only the bytecode positions and literal
 * bytes. A collection may relocate any materialized string. */
enum { INLINE_CASES = 32 };
typedef struct {
    const uint8_t *entry, *miss;
    uint16_t positions[INLINE_CASES];
    uint8_t units[INLINE_CASES], last;
} LiteralRun;

IBEX_ALWAYS_INLINE int case_byte(const VmState *vm, const uint8_t *cage, uint32_t sp) {
    if ((uint64_t)sp + OFF_STR_INLINE_DATA >= vm->cage_size) return -1;
    uint64_t h;
    memcpy(&h, cage + sp, 8);
    /* Lengths other than one and zero bytes cannot match a nonzero key. */
    if ((h >> 32) != 1) return 0;
    if ((h & (0xffu | FLAG_TWO_BYTE)) != CELL_STRING_INLINE ||
            rd_u32(cage + sp + OFF_STR_INLINE_BYTE_LEN) != 1) return -1;
    return cage[sp + OFF_STR_INLINE_DATA];
}

static __attribute__((noinline)) int read_literal_run(
    const VmState *vm, const uint8_t *cage, const uint8_t *ip, LiteralRun *run
) {
    const uint8_t *p = ip;
    uint8_t dst = ip[1], src = ip[OP_LEN_LOAD_STR8 + 1];
    uint32_t n = 0;
    do {
        const uint8_t *b = p + OP_LEN_LOAD_STR8;
        int small = *b == OP_JSTRICT_EQ8 || *b == OP_JSTRICT_NEQ8;
        if (p[1] != dst || (!small && *b != OP_JSTRICT_EQ && *b != OP_JSTRICT_NEQ) ||
                b[1] != src || b[2] != dst || p - ip > UINT16_MAX) break;
        int32_t rel = small ? (int8_t)b[3] : rd_i16(b + 3);
        if (rel <= 0) break;
        uint32_t sp = vm->mod_strings[p[2]];
        if (!sp) break;
        int unit = case_byte(vm, cage, sp);
        if (unit < 0) break;
        run->units[n] = (uint8_t)unit;
        run->positions[n++] = (uint16_t)(p - ip);
        p = b + ((*b == OP_JSTRICT_NEQ || *b == OP_JSTRICT_NEQ8) ? rel : (int32_t)OP_LENGTHS[*b]);
    } while (n < INLINE_CASES && *p == OP_LOAD_STR8);
    if (n < 4) {
        run->entry = NULL;
        return 0;
    }
    memset(run->units + n, 0, INLINE_CASES - n);
    run->entry = ip;
    run->miss = p;
    run->last = (uint8_t)(n - 1);
    return 1;
}

static __attribute__((noinline)) const uint8_t *follow_literal_run(
    const VmState *vm, const uint8_t *cage, uint64_t *regs, const uint8_t *ip, LiteralRun *run
) {
    uint32_t src = ip[OP_LEN_LOAD_STR8 + 1];
    if (src == ip[1]) return ip;
    uint64_t lhs = regs[src];
    if ((lhs & PTAG_MASK) != PTAG_STRING) return ip;
    int unit = case_byte(vm, cage, (uint32_t)lhs);
    if (unit <= 0 || (run->entry != ip && !read_literal_run(vm, cage, ip, run))) return ip;
    uint8x16_t key = vdupq_n_u8((uint8_t)unit);
    unsigned which = run->last;
    const uint8_t *next = run->miss;
    for (unsigned i = 0; i < INLINE_CASES; i += 16) {
        uint8x16_t match = vceqq_u8(key, vld1q_u8(run->units + i));
        uint64_t packed = vget_lane_u64(vreinterpret_u64_u8(vshrn_n_u16(vreinterpretq_u16_u8(match), 4)), 0);
        if (packed) {
            which = i + (unsigned)__builtin_ctzll(packed) / 4;
            const uint8_t *b = ip + run->positions[which] + OP_LEN_LOAD_STR8;
            next = b + (*b == OP_JSTRICT_EQ8 ? b[3] :
                        *b == OP_JSTRICT_EQ ? (int32_t)rd_i16(b + 3) : (int32_t)OP_LENGTHS[*b]);
            break;
        }
    }
    // Restore the first matching load or the last load on a miss.
    // Read the current module root after any intervening collection.
    uint32_t sp = vm->mod_strings[ip[run->positions[which] + 2]];
    if (!sp) return ip;
    regs[ip[1]] = PTAG_STRING | sp;
    return next;
}

/* No cache survives the current dispatch entry. */
typedef struct {
    LiteralRun cases;
    LiteralFields fields;
    IndexRoutes searches;
#ifdef IBEX_FAST_NUMERIC_STEPS
    uintptr_t skipped_loops[8];
    uint8_t retry_count[8];
#endif
} DispatchCache;
#endif

#include "dispatch_distance.h"

#if defined(IBEX_ARM64_INTERP_FAST_PATHS) && !defined(IBEX_JIT)
/* @ref LLP 0007.019#2.5 — publish each instruction separately and return
 * the first PC needing coercion, a guest operation or another dispatch. */
static __attribute__((noinline)) const uint8_t *numeric_run(
    VmState *vm, uint8_t *cage, uint64_t *regs, const uint8_t *p
) {
    for (;;) {
        uint64_t callee = regs[p[2]], value = regs[p[3]];
        if ((callee & PTAG_MASK) != PTAG_OBJECT || value >= FIRST_TAG_BITS || regs[p[4]] != f64_to_u64(2.0)) return p;
        const uint8_t *fn = cage + (uint32_t)callee;
        if (*fn != CELL_NATIVE_FN || rd_u32(fn + OFF_HDR_EXTRA) != BID_MATH_POW || rd_u32(fn + OFF_NF_BOUND_CAP)) return p;
        double d = u64_to_f64(value);
        regs[p[1]] = f64_to_u64(d * d);
        p += OP_LEN_CALL2;
        if (*p == OP_ADD) {
            uint64_t x = regs[p[2]], y = regs[p[3]];
            if (x >= FIRST_TAG_BITS || y >= FIRST_TAG_BITS) return p;
            regs[p[1]] = f64_to_u64(u64_to_f64(x) + u64_to_f64(y));
            p += OP_LEN_ADD;
        }
        if (*p != OP_LOAD_I8) return p;
        regs[p[1]] = f64_to_u64((double)(int8_t)p[2]);
        p += OP_LEN_LOAD_I8;
        if (*p != OP_MUL) return p;
        uint64_t x = regs[p[2]], y = regs[p[3]];
        if (x >= FIRST_TAG_BITS || y >= FIRST_TAG_BITS) return p;
        regs[p[1]] = f64_to_u64(u64_to_f64(x) * u64_to_f64(y));
        p += OP_LEN_MUL;
        if (*p == OP_ADD_I8_N) {
            uint64_t v = regs[p[2]];
            if (v >= FIRST_TAG_BITS) return p;
            regs[p[1]] = f64_to_u64(u64_to_f64(v) + (double)(int8_t)p[3]);
            p += OP_LEN_ADD_I8_N;
        }
        if (*p != OP_GET_BY_VAL) return p;
        uint64_t base = regs[p[2]], index = regs[p[3]];
        uint32_t i;
        if ((base & PTAG_MASK) != PTAG_OBJECT || index >= UINT64_C(0x41e0000000000000) ||
            !decode_nonnegative_index(u64_to_f64(index), &i)) return p;
        uint8_t *obj = cage + (uint32_t)base;
        uint64_t header;
        memcpy(&header, obj, 8);
        if ((uint8_t)header != CELL_TYPED_ARRAY || i >= (uint32_t)(header >> 32) ||
            !inline_ta_get(vm, cage, obj, (uint32_t)header, i, &value)) return p;
        regs[p[1]] = value;
        p += OP_LEN_GET_BY_VAL;
        if (*p != OP_SUB) return p;
        x = regs[p[2]];
        y = regs[p[3]];
        if (x >= FIRST_TAG_BITS || y >= FIRST_TAG_BITS) return p;
        regs[p[1]] = f64_to_u64(u64_to_f64(x) - u64_to_f64(y));
        p += OP_LEN_SUB;
        if (*p != OP_LOAD_I8) return p;
        regs[p[1]] = f64_to_u64((double)(int8_t)p[2]);
        p += OP_LEN_LOAD_I8;
        if (*p != OP_CALL2) return p;
    }
}
#endif
