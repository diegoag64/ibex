/* Cached own data reads in the interpreter dispatch unit. */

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

/* @ref LLP 0001#3.4 — a chain of own object reads starting at a global.
 * Keep intermediate receivers in registers for any later call or miss.
 * A closure's own slots belong to its separate properties object. */
#if defined(IBEX_JIT) && defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
IBEX_ALWAYS_INLINE
#else
static __attribute__((noinline))
#endif
const uint8_t *global_chain(
    uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *ip, uint32_t off, uint8_t dst
) {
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
        if ((off & STAG_MASK) != STAG_OBJECT) break;
        dst = ip[1];
        regs[dst] = PTAG_OBJECT | off;
        ip += OP_LEN_GET_BY_ID8;
    }
    return ip;
}

IBEX_ALWAYS_INLINE const uint8_t *global_result(
    uint8_t *cage, const Pic4 *ics, uint64_t *regs,
    const uint8_t *next, uint32_t sv, uint8_t dst
) {
    if ((sv & STAG_MASK) == STAG_OBJECT && *next == OP_GET_BY_ID8 && next[2] == dst) {
        regs[dst] = PTAG_OBJECT | sv;
        return global_chain(cage, ics, regs, next, sv, dst);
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

typedef struct {
    const uint8_t *head, *exit;
    uint64_t args;
} PrefixPlan;

/* @ref LLP 0032.003#2.3 — the jump skips one increment. Keep these
 * widths with the loop decoder, separate from the preceding addition. */
IBEX_ALWAYS_INLINE int starts_prefix_loop(const uint8_t *jump) {
    return *jump == OP_JMP8 && jump[1] == OP_LEN_JMP8 + OP_LEN_ADD_I8_N;
}

/* @ref LLP 0032.003#2.3 — the first jump targets the test. Prove the
 * entire body before caching its register layout for this dispatch. */
static __attribute__((noinline)) int prepare_prefix(PrefixPlan *plan, const uint8_t *jump) {
    const uint8_t *inc = jump + OP_LEN_JMP8;
    if (*inc != OP_ADD_I8_N || inc[1] != inc[2] || inc[3] != 1) return 0;
    const uint8_t *test = inc + OP_LEN_ADD_I8_N;
    if (*test != OP_JLESS8 || test[1] != inc[1] || (int8_t)jump[1] != test - jump) return 0;
    const uint8_t *end = test + OP_LEN_JLESS8;
    if (*end != OP_JMP8) return 0;
    const uint8_t *sum = end + OP_LEN_JMP8;
    if (*sum != OP_ADD_N || sum[3] != inc[1] || (int8_t)test[3] != sum - test) return 0;
    const uint8_t *left = sum + OP_LEN_ADD_N;
    if (*left != OP_GET_BY_VAL || left[3] != sum[1]) return 0;
    const uint8_t *right = left + OP_LEN_GET_BY_VAL;
    if (*right != OP_GET_BY_VAL || right[3] != inc[1]) return 0;
    const uint8_t *eq = right + OP_LEN_GET_BY_VAL;
    if (*eq != OP_JSTRICT_EQ8 || eq[1] != left[1] || eq[2] != right[1] ||
        (int8_t)eq[3] != inc - eq) return 0;
    const uint8_t *exit = eq + OP_LEN_JSTRICT_EQ8;
    if ((int8_t)end[1] != exit - end) return 0;
    uint8_t args[] = {left[2], right[2], sum[2], inc[1], test[2], sum[1], left[1], right[1]};
    uint64_t packed = 0;
    for (unsigned j = 0; j < 8; j++) {
        for (unsigned k = 0; k < j; k++) if (args[j] == args[k]) return 0;
        packed |= (uint64_t)args[j] << (8 * j);
    }
    *plan = (PrefixPlan){jump, exit, packed};
    return 1;
}

typedef struct {
    const uint8_t *head, *accept;
    uint64_t inputs, outputs;
} KeyFilterPlan;

int ibex_filter_keys(VmState *, uint64_t *, uint64_t, uint64_t);

/* @ref LLP 0032.003#2.3 — LoadTrue has committed. Verify the whole
 * rejection path before passing its register layout to the shared scan.
 * A partial scan leaves the done flag set for the next IterNext. */
static __attribute__((noinline)) int prepare_filter(KeyFilterPlan *plan, const uint8_t *ip) {
    const uint8_t *step = ip + OP_LEN_LOAD_TRUE;
    const uint8_t *clear = step + OP_LENGTHS[*step];
    if (*clear != OP_LOAD_FALSE || clear[1] != ip[1]) return 0;
    const uint8_t *mov = clear + OP_LEN_LOAD_FALSE;
    if (*mov == OP_JMP8 && (int8_t)mov[1] > 0) mov += mov[1];
    if (*mov != OP_MOV || mov[2] != step[1]) return 0;

    const uint8_t *skip = mov + OP_LEN_MOV;
    int exclude = (*skip == OP_JSTRICT_EQ || *skip == OP_JSTRICT_EQ8) && skip[1] == mov[1];
    const uint8_t *read = exclude ? skip + OP_LENGTHS[*skip] : skip;
    if (*read != OP_GET_BY_VAL) return 0;
    const uint8_t *key = read + OP_LEN_GET_BY_VAL;
    if (*key != OP_GET_BY_IDX || key[2] != mov[1]) return 0;
    const uint8_t *ne = key + OP_LEN_GET_BY_IDX;
    if ((*ne != OP_JSTRICT_NEQ && *ne != OP_JSTRICT_NEQ8) ||
        ne[1] != read[1] || ne[2] != key[1] || read[1] == key[1] || read[1] == mov[1]) return 0;
    int32_t offset = *ne == OP_JSTRICT_NEQ ? rd_i16(ne + 3) : (int8_t)ne[3];
    if (offset <= 0) return 0;
    const uint8_t *reject = ne + offset;
    if (exclude) {
        int32_t empty = *skip == OP_JSTRICT_EQ ? rd_i16(skip + 3) : (int8_t)skip[3];
        if (skip + empty != reject) return 0;
    }
    if (*reject != OP_JTRUE && *reject != OP_JTRUE8) return 0;
    const uint8_t *back = reject + OP_LENGTHS[*reject];
    if (*back != OP_JMP && *back != OP_JMP8) return 0;
    int32_t edge = *back == OP_JMP ? rd_i16(back + 1) : (int8_t)back[1];
    if (back + edge != ip) return 0;

    /* Only the first six inputs and the first five outputs are register
     * numbers. The remaining bytes encode the index and optional test. */
    uint8_t inputs[8] = {step[2], step[3], read[2], read[3], exclude ? skip[2] : step[2], reject[1], key[3], 0};
    uint8_t outputs[8] = {ip[1], step[1], mov[1], read[1], key[1], exclude, 0, 0};
    for (unsigned j = 0; j < 5; j++) {
        if (j && outputs[j] == outputs[0]) return 0;
        for (unsigned k = 0; k < 6; k++) if (outputs[j] == inputs[k]) return 0;
    }
    uint64_t in = 0, out = 0;
    for (unsigned j = 0; j < 8; j++) {
        in |= (uint64_t)inputs[j] << (8 * j);
        out |= (uint64_t)outputs[j] << (8 * j);
    }
    *plan = (KeyFilterPlan){ip, ne + OP_LENGTHS[*ne], in, out};
    return 1;
}
#endif
#endif

#if defined(__aarch64__) && (!defined(IBEX_JIT) || defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__))
#include "dispatch_map_lookup.h"

/* @ref LLP 0032.003#2.3 — the cache identifies a slot. Reload its current
 * function before bypassing the ordinary property call. */
IBEX_ALWAYS_INLINE uint32_t cached_map_method(
    const VmState *vm, const uint8_t *cage, const PicEntry *first, uint64_t receiver
) {
    if (__builtin_expect((receiver & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    const uint8_t *map = cage + (uint32_t)receiver;
    if (__builtin_expect(*map != CELL_MAP, 1)) return 0;
    if (first->shape_id != SYNTH_SHAPE_MAP ||
        first->kind_epoch != ((vm->proto_epoch << 8) | PIC_PROTO_INLINE)) return 0;
    uint32_t proto, props, slot;
    memcpy(&proto, map + OFF_COLL_PROTO, 4);
    memcpy(&props, map + OFF_COLL_PROPS, 4);
    if (props || !proto || proto != vm->map_proto || proto != first->aux_u32) return 0;
    if (first->slot >= rd_u16(cage + proto + 2)) return 0;
    memcpy(&slot, cage + proto + OFF_OBJ_SLOTS + first->slot * 4u, 4);
    if (!slot || (slot & STAG_MASK) != STAG_OBJECT) return 0;
    uint64_t header;
    memcpy(&header, cage + slot, 8);
    if ((uint8_t)header != CELL_NATIVE_FN || rd_u32(cage + slot + OFF_NF_BOUND_CAP)) return 0;
    return (uint32_t)(header >> 32);
}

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
    uint8_t *arr = cage + off;
    uint64_t hdr;
    memcpy(&hdr, arr, 8);
    if ((uint8_t)hdr != CELL_ARRAY) return 0;
    uint32_t len = (uint32_t)(hdr >> 32);
    if (argc == 0) {
        *out = f64_to_u64((double)len);
        return ticks;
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
    return ticks;
}
#endif

#if defined(__aarch64__) && !defined(IBEX_JIT)
/* @ref LLP 0032.003#2.2 — no assumptions about sortedness or the
 * relationship between adjacent values. A hole must take the JS path. */
IBEX_ALWAYS_INLINE int interval_value(const uint8_t *base, uint32_t kind, uint32_t i, double *out) {
    if (!kind) {
        memcpy(out, base + (size_t)i * 8, 8);
        return 1;
    }
    uint32_t sv;
    memcpy(&sv, base + (size_t)i * 4, 4);
    if ((sv & STAG_MASK) != STAG_SMI) return 0;
    *out = (double)((int32_t)sv >> 3);
    return 1;
}

enum {
    INTERVAL_SHIFT = OP_LEN_SUB,
    INTERVAL_MID = INTERVAL_SHIFT + OP_LEN_SHR_I8,
    INTERVAL_FIRST = INTERVAL_MID + OP_LEN_ADD,
    INTERVAL_LESS = INTERVAL_FIRST + OP_LEN_GET_BY_VAL,
    INTERVAL_ELSE = INTERVAL_LESS + OP_LEN_JLESS8,
    INTERVAL_LOWER = INTERVAL_ELSE + OP_LEN_JMP8,
    INTERVAL_RETEST = INTERVAL_LOWER + OP_LEN_ADD_I8_N,
    INTERVAL_ONE = INTERVAL_RETEST + OP_LEN_JMP8,
    INTERVAL_NEXT = INTERVAL_ONE + OP_LEN_LOAD_ONE,
    INTERVAL_SECOND = INTERVAL_NEXT + OP_LEN_ADD,
    INTERVAL_GE = INTERVAL_SECOND + OP_LEN_GET_BY_VAL,
    INTERVAL_BRANCH = INTERVAL_GE + OP_LEN_GE,
    INTERVAL_STEP = INTERVAL_BRANCH + OP_LEN_JFALSE8,
    INTERVAL_HIGHER = INTERVAL_STEP + OP_LEN_LOAD_ONE,
    INTERVAL_AGAIN = INTERVAL_HIGHER + OP_LEN_ADD,
    INTERVAL_FOUND = INTERVAL_AGAIN + OP_LEN_JMP8,
    INTERVAL_BREAK = INTERVAL_FOUND + OP_LEN_MOV,
    INTERVAL_LEN = INTERVAL_BREAK + OP_LEN_JMP8,
    INTERVAL_EXIT = INTERVAL_LEN + OP_LEN_JLESS8,
};

/* @ref LLP 0001#3.4 — a verified backward JLess8 has already charged
 * its first taken edge. Keep its scalar fallthrough and all live registers,
 * including temporaries, for a later guard failure or a budget refill. */
static __attribute__((noinline)) const uint8_t *search_interval(
    const uint8_t *cage, uint64_t *regs, const uint8_t *body, const uint8_t *test, uint32_t *budget
) {
    /* Match low + ((high - low) >> 1), then compare a key against
     * table[mid] and, only on the second arm, table[mid + 1]. */
    if (test - body != INTERVAL_LEN || *test != OP_JLESS8) return body;
    uint8_t lo = test[1], hi = test[2], val = body[1], mid = body[INTERVAL_MID + 1];
    uint8_t array = body[INTERVAL_FIRST + 2], key = body[INTERVAL_LESS + 1], one = body[INTERVAL_ONE + 1];
    uint8_t upper = body[INTERVAL_NEXT + 1], check = body[INTERVAL_GE + 1];
    if (body[0] != OP_SUB || body[2] != hi || body[3] != lo ||
        body[INTERVAL_SHIFT] != OP_SHR_I8 || body[INTERVAL_SHIFT + 1] != val ||
        body[INTERVAL_SHIFT + 2] != val || body[INTERVAL_SHIFT + 3] != 1 ||
        body[INTERVAL_MID] != OP_ADD || body[INTERVAL_MID + 2] != lo || body[INTERVAL_MID + 3] != val ||
        body[INTERVAL_FIRST] != OP_GET_BY_VAL || body[INTERVAL_FIRST + 1] != val || body[INTERVAL_FIRST + 3] != mid ||
        body[INTERVAL_LESS] != OP_JLESS8 || body[INTERVAL_LESS + 2] != val || body[INTERVAL_LESS + 3] != INTERVAL_LOWER - INTERVAL_LESS ||
        body[INTERVAL_ELSE] != OP_JMP8 || body[INTERVAL_ELSE + 1] != INTERVAL_ONE - INTERVAL_ELSE ||
        body[INTERVAL_LOWER] != OP_ADD_I8_N || body[INTERVAL_LOWER + 1] != hi ||
        body[INTERVAL_LOWER + 2] != mid || (int8_t)body[INTERVAL_LOWER + 3] != -1 ||
        body[INTERVAL_RETEST] != OP_JMP8 || body[INTERVAL_RETEST + 1] != INTERVAL_LEN - INTERVAL_RETEST ||
        body[INTERVAL_ONE] != OP_LOAD_ONE || body[INTERVAL_NEXT] != OP_ADD ||
        body[INTERVAL_NEXT + 2] != mid || body[INTERVAL_NEXT + 3] != one ||
        body[INTERVAL_SECOND] != OP_GET_BY_VAL || body[INTERVAL_SECOND + 1] != val ||
        body[INTERVAL_SECOND + 2] != array || body[INTERVAL_SECOND + 3] != upper ||
        body[INTERVAL_GE] != OP_GE || body[INTERVAL_GE + 2] != key || body[INTERVAL_GE + 3] != val ||
        body[INTERVAL_BRANCH] != OP_JFALSE8 || body[INTERVAL_BRANCH + 1] != check ||
        body[INTERVAL_BRANCH + 2] != INTERVAL_FOUND - INTERVAL_BRANCH ||
        body[INTERVAL_STEP] != OP_LOAD_ONE || body[INTERVAL_STEP + 1] != val ||
        body[INTERVAL_HIGHER] != OP_ADD || body[INTERVAL_HIGHER + 1] != lo ||
        body[INTERVAL_HIGHER + 2] != mid || body[INTERVAL_HIGHER + 3] != val ||
        body[INTERVAL_AGAIN] != OP_JMP8 || body[INTERVAL_AGAIN + 1] != INTERVAL_LEN - INTERVAL_AGAIN ||
        body[INTERVAL_FOUND] != OP_MOV || body[INTERVAL_FOUND + 1] != lo || body[INTERVAL_FOUND + 2] != mid ||
        body[INTERVAL_BREAK] != OP_JMP8 || body[INTERVAL_BREAK + 1] != INTERVAL_EXIT - INTERVAL_BREAK) return body;

    /* Only the aliases matched above are valid. A small mask keeps the
     * check bounded, with higher register numbers taking normal dispatch. */
    uint64_t seen = 0;
    const uint8_t used[] = {lo, hi, val, mid, array, key, one, upper, check};
    for (size_t i = 0; i < sizeof used; ++i) {
        if (used[i] >= 64 || (seen & (UINT64_C(1) << used[i]))) return body;
        seen |= UINT64_C(1) << used[i];
    }
    uint64_t a = regs[array];
    if ((a & PTAG_MASK) != PTAG_OBJECT || regs[key] >= FIRST_TAG_BITS ||
        regs[lo] >= UINT64_C(0x41e0000000000000) || regs[hi] >= UINT64_C(0x41e0000000000000)) return body;
    uint32_t l, h;
    if (!decode_nonnegative_index(u64_to_f64(regs[lo]), &l) ||
        !decode_nonnegative_index(u64_to_f64(regs[hi]), &h) || l >= h) return body;
    const uint8_t *arr = cage + (uint32_t)a;
    uint64_t hdr;
    memcpy(&hdr, arr, 8);
    uint32_t kind = (uint32_t)hdr >> 16, off, count;
    if (((uint32_t)hdr & (0xffu | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY ||
        kind > 2 || h >= (hdr >> 32)) return body;
    memcpy(&off, arr + OFF_ARR_STORAGE, 4);
    if (!off) return body;
    memcpy(&count, cage + off + OFF_SVA_LEN, 4);
    if (h >= count) return body;
    const uint8_t *base = cage + off + OFF_SVA_SLOTS;
    double target = u64_to_f64(regs[key]);
    for (;;) {
        /* l <= m < h < 2^31. The signed shift and both additions are exact.
         * No register writes until every read on this path succeeds. */
        uint32_t m = l + ((h - l) >> 1);
        double value;
        if (!interval_value(base, kind, m, &value)) return body;
        if (target < value) {
            regs[mid] = f64_to_u64((double)m);
            regs[val] = f64_to_u64(value);
            regs[hi] = f64_to_u64((double)m - 1.0);
            if (m <= l + 1u) return test + OP_LEN_JLESS8;
            h = m - 1;
        } else {
            if (!interval_value(base, kind, m + 1, &value)) return body;
            regs[mid] = f64_to_u64((double)m);
            regs[one] = f64_to_u64(1.0);
            regs[upper] = f64_to_u64((double)(m + 1));
            if (!(target >= value)) {
                regs[val] = f64_to_u64(value);
                regs[check] = ETAG_FALSE;
                regs[lo] = regs[mid];
                return test + OP_LEN_JLESS8;
            }
            regs[check] = ETAG_TRUE;
            regs[val] = f64_to_u64(1.0);
            l = m + 1;
            regs[lo] = regs[upper];
            if (l >= h) return test + OP_LEN_JLESS8;
        }
        if (*budget <= 1u) return test;
        --*budget;
    }
}
#endif

#if defined(__aarch64__) && !defined(IBEX_JIT)
static const uint8_t *one_byte_text(const VmState *vm, const uint8_t *cage, uint64_t value,
                                    uint32_t min, uint32_t max) {
    if ((value & PTAG_MASK) != PTAG_STRING) return NULL;
    const uint8_t *cell = cage + (uint32_t)value, *data;
    uint32_t meta, n, bytes;
    memcpy(&meta, cell, 4);
    if ((meta & (0xffu | FLAG_TWO_BYTE)) != CELL_STRING_INLINE ||
        !str_raw_view(vm, cage, cell, meta, &data, &n, &bytes) || n < min || n > max) return NULL;
    return data;
}

static uint8_t *writable_bytes(const VmState *vm, const uint8_t *cage, uint64_t value,
                                uint32_t last) {
    if ((value & PTAG_MASK) != PTAG_OBJECT) return NULL;
    const uint8_t *ta = cage + (uint32_t)value;
    uint64_t hdr;
    memcpy(&hdr, ta, 8);
    if (((uint32_t)hdr & (0xffff00ffu | FLAG_FROZEN | FLAG_TA_AUTO_LEN)) != CELL_TYPED_ARRAY ||
        last >= (hdr >> 32)) return NULL;
    uint32_t length, offset, owner, handle;
    memcpy(&length, ta + OFF_TA_BYTE_LEN, 4);
    memcpy(&offset, ta + OFF_TA_BYTE_OFFSET, 4);
    memcpy(&owner, ta + OFF_TA_BUFFER, 4);
    memcpy(&handle, ta + OFF_TA_EPT, 4);
    if (!owner || !handle || last >= length) return NULL;
    uint32_t meta, current, bytes;
    uint8_t *p;
    memcpy(&meta, cage + owner, 4);
    memcpy(&current, cage + owner + OFF_AB_EPT, 4);
    if ((meta & (0xffu | FLAG_AB_SHARED | FLAG_AB_RESIZABLE)) != CELL_ARRAY_BUFFER ||
        handle != current || !ept_resolve_buffer_rw(vm, handle, &p, &bytes) ||
        offset > bytes || last >= bytes - offset) return NULL;
    return p + offset;
}

/* @ref LLP 0032.003#2.2 — serve a byte-backed edit-distance recurrence
 * from verified bytecode. The taken test enters the body. The forward
 * jump on its other arm bounds every read through the final backedge. */
enum {
    WRITE_EXIT = OP_LEN_JMP8 + OP_LEN_GET_BY_ID8 + OP_LEN_GET_BY_VAL +
                 OP_LEN_CALL_THIS1 + OP_LEN_INC_DEC + OP_LEN_JMP8
};
uint32_t ibex_write_rows(VmState *, CallFrame *, const uint8_t *, uint32_t);
const uint8_t *ibex_compare_records(VmState *, CallFrame *, const uint8_t *, uint32_t *);

enum {
    ROW_ENTER = OP_LEN_JLESS8 + OP_LEN_JMP8,
    ROW_TARGET = 2 * OP_LEN_ADD + OP_LEN_LOAD_ONE,
    ROW_COSTS = OP_LEN_GET_BY_VAL + OP_LEN_STRICT_NEQ + OP_LEN_ADD + OP_LEN_GET_BY_VAL +
                OP_LEN_LOAD_ZERO + OP_LEN_SUB + OP_LEN_ADD +
                OP_LEN_ADD + OP_LEN_LOAD_ONE + OP_LEN_ADD + OP_LEN_GET_BY_VAL + OP_LEN_LOAD_ONE + OP_LEN_ADD +
                OP_LEN_ADD + OP_LEN_GET_BY_VAL + OP_LEN_ADD,
    ROW_MIN = OP_LEN_GET_GLOBAL_BY_ID8 + OP_LEN_GET_BY_ID8 + 3 * OP_LEN_MOV + OP_LEN_CALL + OP_LEN_PUT_BY_VAL,
    ROW_EXIT = OP_LEN_JMP8 + ROW_COSTS + ROW_TARGET + ROW_MIN + ROW_ENTER + OP_LEN_MOV + OP_LEN_INC_DEC + OP_LEN_JMP8
};

/* @ref LLP 0032.003#2.2 — cache only the verified instruction layout.
 * The code stays immutable until dispatch returns. Guest values and heap
 * addresses must be resolved again for each row, even at the same PC. */
typedef struct {
    const uint8_t *head;
    uint8_t inputs[5], costs[3];
    uint8_t text, key, view, global_ic, method_ic, base, owner;
    uint8_t out, target, different, one, temp, chained;
} DistancePlan;

static __attribute__((noinline)) int prepare_distance(DistancePlan *plan, const uint8_t *head) {
    const uint8_t *body = head + ROW_ENTER;
    /* Both assignment orders occur. A chained assignment evaluates the
     * store index before the minimum. A separate store computes it after. */
    const uint8_t *tail = body + ROW_COSTS;
    int chained = *tail == OP_ADD;
    const uint8_t *min = chained ? tail + ROW_TARGET : tail;
    const uint8_t *test = tail + ROW_TARGET + ROW_MIN;
    const uint8_t *skip = test + OP_LEN_JLESS8;
    const uint8_t *save = skip + OP_LEN_JMP8;
    const uint8_t *inc = save + OP_LEN_MOV;
    const uint8_t *back = inc + OP_LEN_INC_DEC;
    uint8_t index = head[1], end = head[2], best_reg = test[2], out = test[1];
    if (*back != OP_JMP8 || (int8_t)back[1] != head - back ||
        *inc != OP_INC_DEC || inc[1] != index || inc[2] != index || inc[3] != 1 ||
        *test != OP_JLESS8 || test[3] != ROW_ENTER ||
        *skip != OP_JMP8 || skip[1] != inc - skip ||
        *save != OP_MOV || save[1] != best_reg || save[2] != out) return 0;

    const uint8_t *method = min + OP_LEN_GET_GLOBAL_BY_ID8;
    const uint8_t *args = method + OP_LEN_GET_BY_ID8;
    const uint8_t *call = args + 3 * OP_LEN_MOV;
    const uint8_t *store = test - OP_LEN_PUT_BY_VAL;
    uint8_t base = call[2], owner = min[1], view = store[1], target = store[2];
    if (*min != OP_GET_GLOBAL_BY_ID8 || *method != OP_GET_BY_ID8 || method[2] != owner ||
        method[1] != base || owner != base + 1 || *call != OP_CALL || call[1] != out || call[3] != 3 ||
        *store != OP_PUT_BY_VAL || store[3] != out) return 0;
    uint8_t costs[3];
    for (unsigned i = 0; i < 3; ++i) {
        const uint8_t *move = args + i * OP_LEN_MOV;
        if (*move != OP_MOV || move[1] != base + 2 + i) return 0;
        costs[i] = move[2];
    }

    /* Prove the three inputs to the minimum and the destination index. */
    const uint8_t *p = body;
    uint8_t text = p[2], delta = chained ? target : owner;
    uint8_t sum = chained ? base : base + 2, one = chained ? owner : base + 3;
    if (*p != OP_GET_BY_VAL || p[1] != delta || p[3] != index) return 0;
    p += OP_LEN_GET_BY_VAL;
    uint8_t different = p[1], key = p[2];
    if (*p != OP_STRICT_NEQ || p[3] != delta) return 0;
    p += OP_LEN_STRICT_NEQ;
    uint8_t prev = p[2], temp = p[OP_LEN_ADD + 1];
#define ROW_BINARY(op, dst, a, b) do { \
    if (*p != OP_##op || p[1] != (dst) || p[2] != (a) || p[3] != (b)) return 0; \
    p += OP_LEN_##op; \
} while (0)
#define ROW_LITERAL(op, dst) do { \
    if (*p != OP_##op || p[1] != (dst)) return 0; \
    p += OP_LEN_##op; \
} while (0)
    ROW_BINARY(ADD, sum, prev, index);
    ROW_BINARY(GET_BY_VAL, temp, view, sum);
    ROW_LITERAL(LOAD_ZERO, one);
    ROW_BINARY(SUB, delta, different, one);
    ROW_BINARY(ADD, costs[0], temp, delta);
    ROW_BINARY(ADD, sum, prev, index);
    ROW_LITERAL(LOAD_ONE, one);
    ROW_BINARY(ADD, sum, sum, one);
    ROW_BINARY(GET_BY_VAL, temp, view, sum);
    ROW_LITERAL(LOAD_ONE, delta);
    ROW_BINARY(ADD, costs[1], temp, delta);
    uint8_t curr = p[2];
    ROW_BINARY(ADD, sum, curr, index);
    ROW_BINARY(GET_BY_VAL, temp, view, sum);
    ROW_BINARY(ADD, costs[2], temp, delta);
    if (p != tail || (!chained && (temp != base || target != sum))) return 0;
    p = chained ? tail : call + OP_LEN_CALL;
    ROW_BINARY(ADD, target, curr, index);
    uint8_t step = chained ? base : one;
    ROW_LITERAL(LOAD_ONE, step);
    ROW_BINARY(ADD, target, target, step);
#undef ROW_LITERAL
#undef ROW_BINARY
    if (p != (chained ? min : store)) return 0;

    uint64_t seen = 0;
    const uint8_t used[] = {
        index, end, prev, curr, best_reg, text, key, view, different, costs[0], costs[1], costs[2],
        out, base, owner, base + 2, base + 3, base + 4, target, temp
    };
    /* In the separate-store form target and temp reuse the first argument
     * and callee registers. All other roles must remain distinct. */
    size_t count = chained ? sizeof used : sizeof used - 2;
    for (size_t j = 0; j < count; ++j) {
        if (used[j] >= 64 || (seen & (UINT64_C(1) << used[j]))) return 0;
        seen |= UINT64_C(1) << used[j];
    }
    *plan = (DistancePlan){
        .head = head, .inputs = {index, end, prev, curr, best_reg},
        .costs = {costs[0], costs[1], costs[2]}, .text = text, .key = key, .view = view,
        .global_ic = min[3], .method_ic = method[4], .base = base, .owner = owner,
        .out = out, .target = target, .different = different, .one = one, .temp = temp, .chained = chained,
    };
    return 1;
}

static __attribute__((noinline)) const uint8_t *distance_row(
    const VmState *vm, const uint8_t *cage, const Pic4 *ics, uint64_t *regs,
    const uint8_t *head, uint32_t *budget, DistancePlan *plan
) {
    const uint8_t *body = head + ROW_ENTER;
    if (head != plan->head && !prepare_distance(plan, head)) return body;
    uint32_t inputs[5];
    for (size_t j = 0; j < 5; ++j) {
        uint64_t x = regs[plan->inputs[j]];
        if (x >= UINT64_C(0x41e0000000000000) ||
            !decode_nonnegative_index(u64_to_f64(x), &inputs[j])) return body;
    }
    uint32_t start = inputs[0], limit = inputs[1], upper = inputs[2], lower = inputs[3], best = inputs[4];
    uint32_t last = (upper > lower ? upper : lower) + limit;
    if (start >= limit || last > 0x7fffffffu || *budget <= 1u || vm->gc_stress) return body;

    /* Only own data reads can be hoisted. A replacement, accessor or
     * bound function still executes at the original call site. */
    uint64_t math, callee, native;
    if (!inline_pic_get_own_props(cage, vm->global_obj, ics + plan->global_ic, &math) ||
        (math & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)math] != CELL_OBJECT ||
        !inline_pic_get_own_props(cage, (uint32_t)math, ics + plan->method_ic, &callee) ||
        (callee & PTAG_MASK) != PTAG_OBJECT) return body;
    memcpy(&native, cage + (uint32_t)callee, 8);
    if ((uint8_t)native != CELL_NATIVE_FN || (native >> 32) != BID_MATH_MIN) return body;
    uint32_t bound;
    memcpy(&bound, cage + (uint32_t)callee + OFF_NF_BOUND_CAP, 4);
    if (bound) return body;
    const uint8_t *s = one_byte_text(vm, cage, regs[plan->text], limit, 0x7fffffffu);
    const uint8_t *k = one_byte_text(vm, cage, regs[plan->key], 1, 1);
    uint8_t *bytes = writable_bytes(vm, cage, regs[plan->view], last);
    if (!s || !k || !bytes) return body;

    /* Read both upper cells before storing, including overlapping rows.
     * The next insertion uses the truncated byte, the best cost doesn't. */
    uint32_t i = start, replace = 0, remove = 0, insert = 0, result = 0, mismatch = 0;
    uint32_t stop = limit - start < *budget ? limit : start + *budget - 1u;
    uint8_t carry = bytes[lower + start];
    do {
        if (s[i] >= 128 || !vm->ascii_chars[s[i]]) break;
        mismatch = s[i] != *k;
        replace = bytes[upper + i] + mismatch;
        remove = bytes[upper + i + 1] + 1u;
        insert = carry + 1u;
        result = replace < remove ? replace : remove;
        if (insert < result) result = insert;
        carry = (uint8_t)result;
        bytes[lower + i + 1] = carry;
        if (result < best) best = result;
    } while (++i < stop);
    if (i == start) return body;
    /* Publish the last cell, including scratch registers. A character
     * miss or imminent refill resumes before the next character read. */
    *budget -= i - start;
    regs[plan->different] = ETAG_BOOL | mismatch;
    if (plan->chained) regs[plan->temp] = f64_to_u64((double)(insert - 1));
    regs[plan->base] = callee;
    regs[plan->owner] = math;
    regs[plan->base + 2] = regs[plan->costs[0]] = f64_to_u64((double)replace);
    regs[plan->base + 3] = regs[plan->costs[1]] = f64_to_u64((double)remove);
    regs[plan->base + 4] = regs[plan->costs[2]] = f64_to_u64((double)insert);
    regs[plan->out] = f64_to_u64((double)result);
    regs[plan->target] = f64_to_u64((double)(lower + i));
    if (!plan->chained) regs[plan->one] = f64_to_u64(1.0);
    regs[plan->inputs[4]] = f64_to_u64((double)best);
    regs[plan->inputs[0]] = f64_to_u64((double)i);
    return i == limit ? head + OP_LEN_JLESS8 + ROW_EXIT : body;
}

/* @ref LLP 0001#3.4 — a taken negative JLess bounds all reads in the
 * longer copy arm. Its first tick is already paid. */
enum {
    ASCII_PATH = OP_LEN_GET_BY_ID8 + OP_LEN_MOV + OP_LEN_ADD_I8_N + OP_LEN_CALL_THIS1 +
        OP_LEN_LOAD_CONST_F64 + OP_LEN_BIT_AND + OP_LEN_JSTRICT_NEQ_I8_8 +
        2 * OP_LEN_INC_DEC + OP_LEN_PUT_BY_VAL + OP_LEN_JMP
};

static __attribute__((noinline)) const uint8_t *ascii_rows(
    const VmState *vm, const uint8_t *cage, const Pic4 *ics, uint64_t *regs,
    const uint8_t *test, const uint8_t *body, uint32_t *budget
) {
    const uint8_t *get = body;
    const uint8_t *save = get + OP_LEN_GET_BY_ID8;
    const uint8_t *step = save + OP_LEN_MOV;
    const uint8_t *call = step + OP_LEN_ADD_I8_N;
    const uint8_t *mask = call + OP_LEN_CALL_THIS1;
    const uint8_t *bit = mask + OP_LEN_LOAD_CONST_F64;
    const uint8_t *branch = bit + OP_LEN_BIT_AND;
    const uint8_t *update = branch + OP_LEN_JSTRICT_NEQ_I8_8;
    uint8_t index = test[1], end = test[2], method = get[1], text = get[2], old = save[1];
    if (*save != OP_MOV || save[2] != index || *step != OP_ADD_I8_N || step[1] != index ||
        step[2] != old || step[3] != 1 || *call != OP_CALL_THIS1 || call[2] != method ||
        call[3] != text || call[4] != old || *mask != OP_LOAD_CONST_F64 || mask[1] != method ||
        vm->consts[rd_u16(mask + 2)] != 4294967168.0 || *bit != OP_BIT_AND ||
        bit[2] != call[1] || bit[3] != method || *branch != OP_JSTRICT_NEQ_I8_8 ||
        branch[1] != bit[1] || branch[2] != 0) return body;
    int copy = *update == OP_INC_DEC;
    uint8_t total = update[2], array = 0;
    const uint8_t *jump;
    if (copy) {
        const uint8_t *inc = update + OP_LEN_INC_DEC;
        const uint8_t *store = inc + OP_LEN_INC_DEC;
        if (update[1] != old || update[3] || *inc != OP_INC_DEC ||
            inc[1] != total || inc[2] != old || inc[3] != 1 || *store != OP_PUT_BY_VAL ||
            store[2] != old || store[3] != call[1]) return body;
        array = store[1];
        jump = store + OP_LEN_PUT_BY_VAL;
    } else {
        if (*update != OP_ADD_I8_N || update[1] != total || update[3] != 1) return body;
        jump = update + OP_LEN_ADD_I8_N;
    }
    if (*jump != OP_JMP || rd_i16(jump + 1) != test - jump) return body;
    uint8_t outputs[] = { method, old, index, call[1], bit[1], total };
    for (unsigned j = 0; j < sizeof(outputs); ++j) {
        uint8_t r = outputs[j];
        if (r == end || r == text || (copy && r == array)) return body;
        for (unsigned i = 0; i < j; ++i) if (r == outputs[i]) return body;
    }
    uint64_t native;
    if (!inline_pic_get_proto_synth(vm, cage, SYNTH_SHAPE_STRING, ics + get[4], &native) ||
        (native & PTAG_MASK) != PTAG_OBJECT) return body;
    const uint8_t *fn = cage + (uint32_t)native;
    if (*fn != CELL_NATIVE_FN || rd_u32(fn + OFF_HDR_EXTRA) != BID_STRING_CHAR_CODE_AT ||
        rd_u32(fn + OFF_NF_BOUND_CAP)) return body;
    uint32_t start, limit, offset;
    if (regs[index] >= UINT64_C(0x41e0000000000000) || regs[end] >= UINT64_C(0x41e0000000000000) ||
        regs[total] >= UINT64_C(0x41e0000000000000) ||
        !decode_nonnegative_index(u64_to_f64(regs[index]), &start) ||
        !decode_nonnegative_index(u64_to_f64(regs[end]), &limit) ||
        !decode_nonnegative_index(u64_to_f64(regs[total]), &offset) || start >= limit) return body;
    const uint8_t *src = one_byte_text(vm, cage, regs[text], limit, UINT32_MAX);
    if (!src) return body;
    uint32_t n = 0, remain = limit - start;
    if (remain > *budget) remain = *budget;
    while (n < remain && src[start + n] < 128u) ++n;
    if (!n) return body;
    if (copy) {
        uint8_t *dst = writable_bytes(vm, cage, regs[array], offset + n - 1u);
        if (!dst) return body;
        memcpy(dst + offset, src + start, n);
    }
    regs[method] = f64_to_u64(4294967168.0);
    regs[index] = f64_to_u64((double)(start + n));
    regs[old] = f64_to_u64((double)((copy ? offset : start) + n - 1u));
    regs[call[1]] = f64_to_u64((double)src[start + n - 1u]);
    regs[bit[1]] = 0;
    regs[total] = f64_to_u64((double)(offset + n));
    *budget -= n - 1u;
    return test;
}
#endif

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
