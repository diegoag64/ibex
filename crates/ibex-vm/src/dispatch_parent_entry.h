/* @ref LLP 0032.002#2.1 — two checked closures in the native caller's frame.
 * The mask covers these private offsets for a single noncollecting run. */
typedef struct {
    uint32_t closure, id, shape, prototype;
} ParentProof;

_Static_assert(sizeof(ParentProof) == 16, "Two proofs precede the run mask in parent_span");
enum { FIRST_PARENT = 1u << 29, SECOND_PARENT = 1u << 30 };

/* The outer frame is live. A success with an incomplete visit has already
 * committed at least the prefix. Continue at the same guest PC as dispatch. */
static __attribute__((noinline)) int32_t resume_parent(
    VmState *vm, CallFrame *outer, const struct ParentMethods *p
) {
    int prepared = 0;
    const uint8_t *ip = ibex_resume_parent(vm, outer, p, &prepared);
    CallFrame *fp = vm->fp;
    int32_t status;
    if (ibex_parent_terminal(vm, fp, ip, &status, prepared)) {
        if (status != DISPATCH_THROW) return status;
        ip = NULL;
    }
    return ibex_dispatch_enter(vm, ip, fp->regs, vm->cage_base, vm->funcs[fp->fn_id].ics,
                               vm->fuel_budget_left);
}

int32_t ibex_aot_parent_entry(
    VmState *vm, CallFrame *fp, FuncExecMeta *fm, uint32_t pc, uint32_t post_pc,
    uint64_t cv, const uint64_t *args, uint32_t argc, uint8_t dst, uint64_t *out_ret, uint32_t *run
) {
    int32_t result;
    uint32_t seen = *run;
    ParentProof *a = (ParentProof *)run - 2, *b = a + 1;
    const ParentProof *hit;
    if (argc - 2u > 6u) goto slow;
    if ((seen & FIRST_PARENT) && cv == (PTAG_OBJECT | a->closure)) hit = a;
    else if ((seen & SECOND_PARENT) && cv == (PTAG_OBJECT | b->closure)) hit = b;
    else goto slow;

    // The closed run cannot change private closure properties, move a
    // cell or switch modules. A fully paid frame verified the function
    // index and the presence of both JIT tables for this run.
    uint32_t id = hit->id;
    uint32_t row = (id * 0x9e3779b1u) >> 28;
    uint32_t paid = seen & (1u << row);
    CallFrame *nxt = fp + 1;
    uint64_t *nr = fp->regs + fp->num_regs;
    uint32_t off = vm->nursery_ptr;
    FuncExecMeta *ctor = vm->funcs + id;
    const uint8_t *cl = vm->cage_base + (uint32_t)cv;
    if (__builtin_expect(!paid || !vm->parent_entries[row] || vm->gc_stress ||
        vm->fuel_budget_left <= 5u || vm->frames_end - nxt <= 3 ||
        vm->jit_depth >= IBEX_AOT_MAX_DEPTH - 1 || vm->aot_depth >= IBEX_AOT_MAX_DEPTH ||
        (uint64_t)off + 64u > vm->nursery_end || off - vm->nursery_start >= vm->nursery_size ||
        rd_u32(cl + 4) != id || rd_u32(cl + OFF_CL_MOD_ID) != vm->cur_module_id ||
        rd_u32(cl + OFF_CL_INSTANCE_SHAPE) != hit->shape ||
        vm->jit_fns[id] || vm->jit_hotness[id] != 0xffffu || ctor->aot_fn ||
        ctor->num_params != argc || ctor->num_regs < argc ||
        vm->reg_stack_end - nr < ctor->num_regs, 0)) goto slow;

    // From here on a miss must preserve the allocation and the guest frame.
    *run = 0;
    uint64_t header[] = {
        ((uint64_t)hit->shape << 32) | (12u << 16) | CELL_OBJECT,
        (uint64_t)hit->prototype << 32,
    };
    uint8_t *inst = vm->cage_base + off;
    memcpy(inst, header, 16);
    for (unsigned i = 16; i < 64; i += 4) {
        uint32_t empty = SV_EMPTY;
        memcpy(inst + i, &empty, 4);
    }
    vm->nursery_ptr = off + 64u;

    // Copy the last pair even for odd arities. Any overlap stores the
    // same values and no argument outside the actual range is read.
    nr[0] = args[0]; nr[1] = args[1];
    if (argc > 2) {
        nr[argc - 2] = args[argc - 2]; nr[argc - 1] = args[argc - 1];
        if (argc > 4) {
            nr[2] = args[2]; nr[3] = args[3];
            if (argc > 6) {
                nr[4] = args[4]; nr[5] = args[5];
            }
        }
    }
    aot_fill_undef_fast(nr, argc, ctor->num_regs);
    *nxt = (CallFrame){.saved_ip = fm->code + post_pc, .saved_regs = fp->regs,
        .saved_ics = fm->ics, .regs = nr, .closure = cv, .this_val = PTAG_OBJECT | off,
        .fn_id = id, .num_regs = ctor->num_regs, .dst_reg = dst,
        .call_len = post_pc - pc <= 255u ? post_pc - pc : 0,
        .argc = argc, .mod_id = vm->cur_module_id | 0x80000000u};

    --vm->fuel_budget_left;
    CallFrame *previous = vm->entry_fp;
    vm->fp = vm->entry_fp = nxt;
    vm->status = DISPATCH_OK;
    ++vm->jit_depth;
    // A non-null result has committed at least the prefix. A null
    // result enters ordinary dispatch with the charged frame intact.
    const struct ParentMethods *p = vm->parent_entries[row](vm, nxt, paid);
    int32_t status = DISPATCH_OK;
    if (p && vm->fp == nxt + 1) {
        nxt->regs[nxt[1].dst_reg] = ETAG_UNDEFINED;
        vm->cur_ip = nxt[1].saved_ip;
        vm->return_val = nxt->this_val;
        *run = seen;
    } else if (p) {
        status = resume_parent(vm, nxt, p);
    } else {
        // Reinstall the same boundary and depth exactly once via
        // enter_interpreted. The receiver and entry tick remain paid.
        vm->entry_fp = previous;
        --vm->jit_depth;
        status = ibex_aot_enter_interp_prepared(vm, nxt, ctor, out_ret);
        if (status != DISPATCH_BUDGET) vm->fp = fp;
        if (status == DISPATCH_OK && (*out_ret & PTAG_MASK) != PTAG_OBJECT) *out_ret = nxt->this_val;
        return status;
    }
    vm->entry_fp = previous;
    --vm->jit_depth;
    if (status != DISPATCH_BUDGET) vm->fp = fp;
    if (status == DISPATCH_OK) {
        *out_ret = (vm->return_val & PTAG_MASK) == PTAG_OBJECT ? vm->return_val : nxt->this_val;
    }
    return status;

slow:
    result = ibex_aot_compact_parent(vm, fp, fm, pc, post_pc, cv, args, argc, dst, out_ret, run);
    // Only the ordinary helper’s fully paid path restores the mask.
    // Read the live closure from its frame in case an entry refill ran.
    if (result == DISPATCH_OK && *run &&
        fp[1].fn_id < vm->num_funcs && vm->jit_fns && vm->jit_hotness) {
        if (*run & FIRST_PARENT) {
            *b = *a;
            *run |= SECOND_PARENT;
        }
        uint32_t live = (uint32_t)fp[1].closure;
        *a = (ParentProof){live, fp[1].fn_id, rd_u32(vm->cage_base + live + OFF_CL_INSTANCE_SHAPE),
                           rd_u32(vm->cage_base + (uint32_t)*out_ret + OFF_OBJ_PROTO)};
        *run |= FIRST_PARENT;
    }
    return result;
}

/* @ref LLP 0032.002#2.1 — the private entry has already materialized and
 * charged the outer frame. Only a guest continuation needs the boundary. */
int32_t ibex_aot_paid_continue(VmState *vm, CallFrame *fp, const struct ParentMethods *p,
                               uint64_t *out_ret) {
    CallFrame *nxt = fp + 1;
    int32_t status;
    if (p) {
        CallFrame *previous = vm->entry_fp;
        vm->entry_fp = nxt;
        ++vm->jit_depth;
        status = resume_parent(vm, nxt, p);
        vm->entry_fp = previous;
        --vm->jit_depth;
    } else {
        status = ibex_aot_enter_interp_prepared(vm, nxt, vm->funcs + nxt->fn_id, out_ret);
        if (status != DISPATCH_BUDGET) vm->fp = fp;
        if (status == DISPATCH_OK && (*out_ret & PTAG_MASK) != PTAG_OBJECT) *out_ret = nxt->this_val;
        return status;
    }
    if (status != DISPATCH_BUDGET) vm->fp = fp;
    if (status == DISPATCH_OK) {
        *out_ret = (vm->return_val & PTAG_MASK) == PTAG_OBJECT ? vm->return_val : nxt->this_val;
    }
    return status;
}
