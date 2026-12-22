#ifdef __x86_64__
#if defined(__unix__) || defined(__APPLE__)
/* @ref LLP 0032.002#2.1 — after a packed insertion, a repeated
 * assignment is redundant only when the live write PIC also succeeds.
 * No getter, setter or observable operation may run along this tail. */
IBEX_ALWAYS_INLINE int append_unchanged(
    VmState *vm, const FuncExecMeta *f, CallFrame *fp, const uint8_t *ip
) {
    if (*ip == OP_RET_UNDEF) return 1;
    uint8_t *cage = vm->cage_base;
    uint8_t target = f->code[1], src;
    uint32_t value;
    if (*ip == OP_LOAD_FALSE) {
        src = ip[1];
        value = SV_FALSE;
        ip += OP_LEN_LOAD_FALSE;
    } else if ((*ip == OP_GET_GLOBAL_BY_ID8 || *ip == OP_GET_GLOBAL_BY_ID) && ip[1] != target) {
        const uint8_t *read = ip + OP_LENGTHS[*ip];
        if ((*read != OP_GET_BY_ID8 && *read != OP_GET_BY_ID) || read[2] != ip[1]) return 0;
        uint32_t owner = init_object_slot(cage, vm->global_obj, f->ics + read[-1]);
        if (!owner) return 0;
        const uint8_t *member = own_inline_slot(cage + owner, f->ics + read[OP_LENGTHS[*read] - 1]);
        if (!member) return 0;
        memcpy(&value, member, 4);
        if ((value & STAG_MASK) != STAG_SMI) return 0;
        src = read[1];
        ip = read + OP_LENGTHS[*read];
    } else return 0;
    if (src == target || (*ip != OP_PUT_BY_ID8 && *ip != OP_PUT_BY_ID) ||
        ip[1] != target || ip[2] != src || ip[OP_LENGTHS[*ip]] != OP_RET_UNDEF ||
        fp->regs[target] != fp->this_val) return 0;
    uint8_t *obj = cage + (uint32_t)fp->this_val;
    const PicEntry *entry = f->ics[ip[OP_LENGTHS[*ip] - 1]].entries;
    uint64_t hdr;
    memcpy(&hdr, obj, 8);
    if (entry->shape_id != (uint32_t)(hdr >> 32)) ++entry;
    if ((uint16_t)hdr != CELL_OBJECT || (uint32_t)(hdr >> 32) != entry->shape_id ||
        (uint8_t)entry->kind_epoch != PIC_OWN_INLINE || entry->slot >= (uint16_t)(hdr >> 16)) return 0;
    uint32_t current;
    memcpy(&current, obj + OFF_OBJ_SLOTS + entry->slot * 4u, 4);
    return current == value;
}

/* Every real frame is already installed. An insertion miss resumes
 * after the last completed call. A completed return restores the
 * destination even when the caller uses it for the next receiver. */
static __attribute__((noinline)) const uint8_t *finish_append(
    VmState *vm, CallFrame *fp, const FuncExecMeta *f
) {
    CallFrame *outer = fp;
    fp->regs[f->code[1]] = fp->this_val;
    if (f->init_kind == RETURN_APPEND) {
        const FuncExecMeta *parent = append_parent(vm, vm->cage_base, fp, f);
        if (!parent) return f->code + OP_LEN_LOAD_THIS;
        vm->fp = ++fp;
        --vm->fuel_budget_left;
        f = parent;
        fp->regs[f->code[1]] = fp->this_val;
    }
    const uint8_t *ip = f->code + OP_LEN_LOAD_THIS;
    for (;;) {
        if (vm->fuel_budget_left <= 2u) return ip;
        uint32_t hits = append_calls(vm, fp, f, vm->fuel_budget_left);
        if (!hits) return ip;
        vm->fuel_budget_left -= hits * 2u;
        ip = append_resume(f->code, f->init_data, hits);
        if (!append_unchanged(vm, f, fp, ip)) return ip;
        fp->saved_regs[fp->dst_reg] = ETAG_UNDEFINED;
        ip = fp->saved_ip;
        vm->fp = --fp;
        f = vm->funcs + fp->fn_id;
        if (fp != outer) break;
    }
    return after_append(vm, fp, f, ip);
}
#endif
#endif
