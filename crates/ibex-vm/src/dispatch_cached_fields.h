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

/* @ref LLP 0001#3.4 — a chain of own object reads starting at a global.
 * Keep intermediate receivers in registers for any later call or miss.
 * A closure's own slots belong to its separate properties object. */
static __attribute__((noinline)) const uint8_t *global_chain(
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

/* Each completed own inline hit is non-allocating and cannot reenter JS. */
static __attribute__((noinline)) const uint8_t *read_inline_run(
    uint8_t *cage, const Pic4 *ics, uint64_t *regs, const uint8_t *ip
) {
    do {
        uint64_t receiver = regs[ip[2]];
        if ((receiver & PTAG_MASK) != PTAG_OBJECT) break;
        uint8_t *slot = own_inline_slot(cage + (uint32_t)receiver, &ics[ip[4]]);
        if (!slot) break;
        uint32_t sv;
        memcpy(&sv, slot, 4);
        if (sv == SV_EMPTY) break;
        regs[ip[1]] = unpack_sv(cage, sv);
        ip += OP_LEN_GET_BY_ID8;
    } while (*ip == OP_GET_BY_ID8);
    return ip;
}
