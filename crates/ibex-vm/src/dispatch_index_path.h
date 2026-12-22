/* Checked descent of indexed records. Included by dispatch_cached_fields.h. */
#ifdef IBEX_FAST_NUMERIC_STEPS
/* @ref LLP 0001#3.4 — a packed record can select an argument or
 * clamp an offset. Match the verified reads and current call target.
 * A miss leaves the result register and the entry tick untouched. */
enum { INDEXED_BOUND = 46 };

/* Either child can receive the split value. The next cursor may also
 * advance by a signed byte, with a prefix subtracted from a running total. */
typedef struct {
    uint8_t dst;
    int8_t add;
    const uint8_t *sub;
} IndexPath;

IBEX_ALWAYS_INLINE const uint8_t *index_path(
    const uint8_t *p, uint8_t result, uint8_t cursor, IndexPath *out
) {
    if (*p != OP_MOV || p[2] != result) return NULL;
    out->dst = p[1];
    p += OP_LEN_MOV;
    out->add = 0;
    if (*p == OP_ADD_I8_N && p[1] == cursor && p[2] == cursor) {
        out->add = (int8_t)p[3];
        p += OP_LEN_ADD_I8_N;
    }
    out->sub = NULL;
    if ((*p == OP_SUB || *p == OP_SUB_N) && p[2] == p[1]) {
        out->sub = p;
        p += OP_LEN_SUB;
    }
    return p;
}

typedef struct {
    double lo, hi, mid, target, before, after;
    uint32_t i, prev, span;
    int test;
} IndexCursor;

/* @ref LLP 0001#8 — keep the last pair of arguments as well as
 * the current bounds. The caller publishes both before the next poll. */
IBEX_ALWAYS_INLINE uint32_t walk_index(
    IndexCursor *s, const uint8_t *bytes, const uint8_t *op, uint32_t data,
    uint32_t limit, uint32_t end, uint32_t delta, uint32_t scale_by,
    uint32_t bid, int advance, int reverse, uint32_t right, int subtract, uint8_t op_cmp
) {
    uint32_t span = s->span, i = s->i, low = (data >> 16) & 255u;
    double lo = s->lo, hi = s->hi, target = s->target, mid = s->mid;
    uint32_t prev = i, count = 0;
    double before = lo, after = hi;
    int test;
    uint8_t shift = op[2], offset = op[3];
    double first = (int8_t)data, second = (int8_t)(data >> 8);

    // Orient both operands once. Reversing the comparison by
    // negating the result would change unordered (NaN) tests.
    int swap = (op_cmp == OP_LE || op_cmp == OP_LT) != reverse;
    int inclusive = op_cmp == OP_LE || op_cmp == OP_GE;
    unsigned shrink = subtract ? right : 0;

    for (;;) {
        double check = subtract ? (double)span : mid;
        double left = swap ? target : check, rhs = swap ? check : target;
        test = inclusive ? left >= rhs : left > rhs;
        i <<= scale_by;
        if (test == advance) {
            lo = mid;
            i += delta;
            if (subtract) target -= span;
        } else hi = mid;
        if (i >= end || count >= limit) break;
        ++count;
        prev = i;
        before = lo;
        after = hi;
        span >>= shrink;
        const uint8_t *row = bytes + 8ul * (i << shift);
        double x, y;
        memcpy(&x, row, 8);
        if (x == first) {
            mid = op[4] == low ? lo : hi;
            continue;
        }
        if (offset) {
            memcpy(&y, row + 8ul * offset, 8);
            if (y == second) {
                mid = op[5] == low ? lo : hi;
                continue;
            }
        }
        mid = number_min_max(bid, lo + x, hi);
    }

    *s = (IndexCursor){ lo, hi, mid, target, before, after, i, prev, span, test };
    return count;
}

/* @ref LLP 0001#8 — cache only registers, operands and immutable
 * bytecode locations. A new pair of caller and leaf needs a fresh proof. */
typedef struct {
    const uint8_t *site, *leaf, *edge;
    uint8_t global_ic, source, lo, hi, cursor, stop, query, step, test;
    uint8_t scale, delta, advance, reverse, right, subtract, comparison;
} IndexRoute;

typedef struct {
    IndexRoute paths[2];
    unsigned next;
} IndexRoutes;

static __attribute__((noinline)) int read_index_route(
    IndexRoute *out, const FuncExecMeta *f, const uint8_t *call
) {
    const uint8_t *scale = call + OP_LEN_CALL;
    if (scale[1] != scale[2]) return 0;
    const uint8_t *cmp = scale + OP_LEN_SHL_I8;
    if (*cmp != OP_GE && *cmp != OP_GT && *cmp != OP_LE && *cmp != OP_LT) return 0;
    const uint8_t *br = cmp + OP_LEN_GE;
    if ((*br != OP_JFALSE8 && *br != OP_JTRUE8) || br[1] != cmp[1] || (int8_t)br[2] <= 0) return 0;
    uint8_t cursor = scale[1], dst = call[1], base = call[2], taken = *br == OP_JTRUE8;
    IndexPath paths[2];
    const uint8_t *jump = index_path(br + OP_LEN_JTRUE8, dst, cursor, paths + !taken);
    if (!jump || *jump != OP_JMP8 || (int8_t)jump[1] <= 0) return 0;
    const uint8_t *edge = index_path(br + br[2], dst, cursor, paths + taken);
    if (!edge || edge != jump + jump[1] || (*edge != OP_JLESS8 && *edge != OP_JLESS_N8) ||
        edge[1] != cursor || (int8_t)edge[3] >= 0) return 0;

    // Only the argument order and cache index are static. Recheck
    // the closure before entering a new search, even on a cache hit.
    const uint8_t *head = edge + (int8_t)edge[3];
    const uint8_t *global = *head == OP_SHR_I8 ? head + OP_LEN_SHR_I8 : head;
    if (call - global != OP_LEN_GET_GLOBAL_BY_ID8 + OP_LEN_LOAD_UNDEF + 4 * OP_LEN_MOV ||
        *global != OP_GET_GLOBAL_BY_ID8 || global[1] != base)
        return 0;
    const uint8_t *prep = global + OP_LEN_GET_GLOBAL_BY_ID8;
    if (*prep != OP_LOAD_UNDEF || prep[1] != base + 1) return 0;
    const uint8_t *mov = prep + OP_LEN_LOAD_UNDEF;
    uint8_t arg[4];
    for (unsigned k = 0; k < 4; ++k) {
        const uint8_t *m = mov + k * OP_LEN_MOV;
        if (*m != OP_MOV || m[1] != base + 2 + k) return 0;
        arg[k] = m[2];
    }

    // Each sentinel must select a bound. One branch changes the
    // lower bound and advances, the other changes the upper bound.
    const uint8_t *op = f->loop_operands;
    uint32_t data = f->init_data;
    uint8_t low = (data >> 16) & 255u, high = data >> 24;
    uint8_t a = arg[low], b = arg[high], source = arg[op[0]], stop = edge[2];
    if (arg[op[1]] != cursor || (op[4] != low && op[4] != high) ||
        (op[3] && op[5] != low && op[5] != high)) return 0;
    int advance = paths[1].dst == a;
    const IndexPath *add = paths + advance, *keep = paths + !advance;
    if (add->dst != a || keep->dst != b || add->add <= 0 || keep->add || keep->sub) return 0;
    uint8_t step = head[1], cmp_val = global == head ? dst : step;
    int reverse = cmp[3] == cmp_val;
    if (!reverse && cmp[2] != cmp_val) return 0;
    uint8_t query = cmp[reverse ? 2 : 3];

    // The view, cursor, bounds, stop and query must be independent. Only
    // the decision and result may reuse the outgoing argument window.
    // Use one word for short frames. A wider register keeps the
    // ordinary shift and branch following the already completed call.
    if (base > 64 - 6 || dst == cmp[1] ||
            (dst | cmp[1] | a | b | cursor | stop | query | source | step) >= 64)
        return 0;
    uint64_t pre = (UINT64_C(63) << base) | (UINT64_C(1) << dst) | (UINT64_C(1) << cmp[1]);
    uint64_t used = (UINT64_C(1) << a) | (UINT64_C(1) << b) | (UINT64_C(1) << cursor) |
                    (UINT64_C(1) << stop) | (UINT64_C(1) << query) | (UINT64_C(1) << source);
    if ((pre & used) || __builtin_popcountll(used) != 6) return 0;
    if (global != head) {
        if (((pre | used) & (UINT64_C(1) << step)) || step != head[2] ||
            !add->sub || add->sub[1] != query || add->sub[3] != step) return 0;
    } else if (add->sub) return 0;

    *out = (IndexRoute){
        .site = call, .leaf = f->code, .edge = edge, .global_ic = global[3],
        .source = source, .lo = a, .hi = b, .cursor = cursor, .stop = stop,
        .query = query, .step = step, .test = cmp[1], .comparison = *cmp,
        .scale = scale[3] & 31u, .delta = (uint8_t)add->add, .advance = advance,
        .reverse = reverse, .right = head[3] & 31u, .subtract = global != head
    };
    return 1;
}

/* @ref LLP 0001#8 — a descending search updates a cursor and one
 * interval endpoint after each call. Both arms must return to the same
 * global call through local operations. Only an already successful
 * numerical call can supply the live view and Math method. */
static __attribute__((noinline)) const uint8_t *descend_index(
    VmState *vm, const uint8_t *cage, const Pic4 *ics, const FuncExecMeta *f,
    const uint8_t *call, uint64_t callee, uint64_t *regs, uint32_t *budget,
    uint64_t receiver, const NumericView *view, uint32_t bid, IndexRoutes *routes
) {
    const uint8_t *scale = call + OP_LEN_CALL;
    const IndexRoute *route = routes->paths;
    if (route->site != call || route->leaf != f->code) {
        ++route;
        if (route->site != call || route->leaf != f->code) {
            IndexRoute *out = routes->paths + routes->next;
            if (!read_index_route(out, f, call)) return scale;
            routes->next ^= 1u;
            route = out;
        }
    }
    if (init_object_slot(cage, vm->global_obj, ics + route->global_ic) != (uint32_t)callee)
        return scale;
    const uint8_t *op = f->loop_operands;
    uint32_t data = f->init_data, span = 0;
    uint8_t low = (data >> 16) & 255u, high = data >> 24;
    uint8_t a = route->lo, b = route->hi, source = route->source, cursor = route->cursor;
    uint8_t stop = route->stop, query = route->query, dst = call[1], base = call[2];
    if (route->subtract && !scan_index(regs[route->step], &span)) return scale;

    // Every cursor that can reach this call is below end. Prove
    // both left shifts, the child offset and the final advance at once.
    uint32_t i, end, scale_by = route->scale, delta = route->delta;
    if (!scale_by || !scan_index(regs[cursor], &i) || !scan_index(regs[stop], &end) || i >= end ||
        end - 1 > (((uint32_t)INT32_MAX - delta) >> scale_by) ||
        end - 1 > ((uint32_t)INT32_MAX >> op[2]) || regs[a] >= FIRST_TAG_BITS ||
        regs[b] >= FIRST_TAG_BITS || regs[query] >= FIRST_TAG_BITS || regs[dst] >= FIRST_TAG_BITS)
        return scale;
    if (regs[source] != receiver || (((end - 1) << op[2]) + op[3]) >= view->length) return scale;

    // The first call is paid. Each subsequent pair of backedge and
    // entry costs two ticks. Keep the last unit for ordinary dispatch.
    IndexCursor state = {
        .lo = u64_to_f64(regs[a]), .hi = u64_to_f64(regs[b]),
        .mid = u64_to_f64(regs[dst]), .target = u64_to_f64(regs[query]),
        .i = i, .span = span
    };
    uint32_t limit = (*budget - 1) / 2u;
    if (limit > 255) limit = 255;
    uint32_t count = walk_index(&state, view->bytes, op, data, limit, end, delta, scale_by,
        bid, route->advance, route->reverse, route->right, route->subtract, route->comparison);

    // On exit expose the last argument window before overwriting
    // any of its registers with the call result and comparison.
    if (count) {
        *budget -= 2 * count;
        regs[base] = callee;
        regs[base + 1] = ETAG_UNDEFINED;
        uint64_t *args = regs + base + 2;
        args[op[0]] = regs[source];
        args[op[1]] = f64_to_u64((double)state.prev);
        args[low] = f64_to_u64(state.before);
        args[high] = f64_to_u64(state.after);
    }
    if (route->subtract) regs[route->step] = f64_to_u64((double)state.span);
    regs[query] = f64_to_u64(state.target);
    regs[a] = f64_to_u64(state.lo);
    regs[b] = f64_to_u64(state.hi);
    regs[dst] = f64_to_u64(state.mid);
    regs[cursor] = f64_to_u64((double)state.i);
    regs[route->test] = ETAG_BOOL | (unsigned)state.test;
    return route->edge;
}

static __attribute__((noinline)) const uint8_t *indexed_bound(
    VmState *vm, const uint8_t *cage, const Pic4 *ics, const FuncExecMeta *f,
    const uint8_t *call, uint64_t callee, uint64_t *regs, uint32_t *budget, IndexRoutes *routes
) {
    const uint64_t *args = regs + call[2] + 2;
    uint64_t *dst = regs + call[1];
    const uint8_t *next = call + OP_LEN_CALL;
    /* obj, index, shift, optional offset, first/second return, global/method IC.
     * The low bytes of init_data hold signed sentinels. The high bytes name
     * the other addend and bound in the original argument window. */
    const uint8_t *op = f->loop_operands;
    uint32_t i;
    NumericView view;
    uint64_t receiver = args[op[0]];
    if (!scan_index(args[op[1]], &i) || i > ((uint32_t)INT32_MAX >> op[2]) ||
        !fixed_view(vm, cage, receiver, &view)) return NULL;
    i <<= op[2];
    if (i + op[3] >= view.length) return NULL;
    uint32_t data = f->init_data;
    double x = column_value(&view, i);
    if (x == (double)(int8_t)data) {
        *dst = args[op[4]];
        --*budget;
        return next;
    }
    if (op[3] && column_value(&view, i + op[3]) == (double)(int8_t)(data >> 8)) {
        *dst = args[op[5]];
        --*budget;
        return next;
    }
    uint32_t obj = init_object_slot(cage, vm->global_obj, f->ics + op[6]);
    if (!obj) return NULL;
    uint32_t fn = init_object_slot(cage, obj, f->ics + op[7]);
    if (!fn) return NULL;
    uint64_t a = args[(data >> 16) & 255u], b = args[data >> 24];
    uint32_t bid = interp_native_id(cage, PTAG_OBJECT | fn);
    if (a >= FIRST_TAG_BITS || !inline_min_max(bid, f64_to_u64(u64_to_f64(a) + x), b, dst))
        return NULL;
    --*budget;
    if (call[3] == 4 && view.kind == 8 && *next == OP_SHL_I8 && !vm->gc_stress && *budget > 2)
        return descend_index(vm, cage, ics, f, call, callee, regs, budget, receiver, &view, bid, routes);
    return next;
}

#endif
