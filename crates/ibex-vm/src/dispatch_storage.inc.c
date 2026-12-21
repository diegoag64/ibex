#ifdef IBEX_DIRECT_DISPATCH
    L_storage_get_OBJECT:
        if (__builtin_expect(storage_index(0, RANGE_VALUE + STAG_OBJECT, vm, cage, ip, regs), 1)) NEXT_AT(ip + OP_LEN_GET_BY_VAL);
        goto L_storage_get_miss;
    L_storage_get_STRING:
        if (__builtin_expect(storage_index(0, RANGE_VALUE + STAG_STRING, vm, cage, ip, regs), 1)) NEXT_AT(ip + OP_LEN_GET_BY_VAL);
        goto L_storage_get_miss;
    L_storage_get_T0:
        if (__builtin_expect(storage_index(0, RANGE_TYPED + 0, vm, cage, ip, regs), 1)) NEXT_AT(ip + OP_LEN_GET_BY_VAL);
        goto L_storage_get_miss;
    L_storage_get_T4:
        if (__builtin_expect(storage_index(0, RANGE_TYPED + 4, vm, cage, ip, regs), 1)) NEXT_AT(ip + OP_LEN_GET_BY_VAL);
        goto L_storage_get_miss;
    L_storage_get_T5:
        if (__builtin_expect(storage_index(0, RANGE_TYPED + 5, vm, cage, ip, regs), 1)) NEXT_AT(ip + OP_LEN_GET_BY_VAL);
        goto L_storage_get_miss;
    L_storage_get_T6:
        if (__builtin_expect(storage_index(0, RANGE_TYPED + 6, vm, cage, ip, regs), 1)) NEXT_AT(ip + OP_LEN_GET_BY_VAL);
        goto L_storage_get_miss;
    L_storage_get_T8:
        if (__builtin_expect(storage_index(0, RANGE_TYPED + 8, vm, cage, ip, regs), 1)) NEXT_AT(ip + OP_LEN_GET_BY_VAL);
        goto L_storage_get_miss;
    L_storage_get_miss:
        if (++dispatch_words(jt, ip)[1] >= 3u) {
            *dispatch_words(jt, ip) = (uintptr_t)&&L_storage_get_cold;
            goto L_storage_get_cold;
        }
        goto L_storage_get_train;
    L_storage_set_T0:
        if (__builtin_expect(storage_index(1, RANGE_TYPED + 0, vm, cage, ip, regs), 1)) NEXT_AT(ip + OP_LEN_PUT_BY_VAL);
        goto L_storage_set_miss;
    L_storage_set_T4:
        if (__builtin_expect(storage_index(1, RANGE_TYPED + 4, vm, cage, ip, regs), 1)) NEXT_AT(ip + OP_LEN_PUT_BY_VAL);
        goto L_storage_set_miss;
    L_storage_set_T5:
        if (__builtin_expect(storage_index(1, RANGE_TYPED + 5, vm, cage, ip, regs), 1)) NEXT_AT(ip + OP_LEN_PUT_BY_VAL);
        goto L_storage_set_miss;
    L_storage_set_T6:
        if (__builtin_expect(storage_index(1, RANGE_TYPED + 6, vm, cage, ip, regs), 1)) NEXT_AT(ip + OP_LEN_PUT_BY_VAL);
        goto L_storage_set_miss;
    L_storage_set_T8:
        if (__builtin_expect(storage_index(1, RANGE_TYPED + 8, vm, cage, ip, regs), 1)) NEXT_AT(ip + OP_LEN_PUT_BY_VAL);
        goto L_storage_set_miss;
    L_storage_set_miss:
        if (++dispatch_words(jt, ip)[1] >= 3u) {
            *dispatch_words(jt, ip) = (uintptr_t)&&L_storage_set_cold;
            goto L_storage_set_cold;
        }
        goto L_storage_set_train;
    L_fill_record: {
        const uint8_t *next = pack_run(vm, cage, ip, regs, jt);
        if (next) NEXT_AT(next);
        goto L_literal_general;
    }
#endif

#ifdef IBEX_DIRECT_DISPATCH
#define STORE_CASE(role_) \
    L_store_##role_: \
        if (__builtin_expect(store_inline(STORE_##role_, vm, cage, ip, regs, ics, jt), 1)) \
            NEXT_AT(ip + OP_LEN_PUT_BY_ID8); \
        goto L_store_retry
    STORE_CASE(VALUE);
    STORE_CASE(INT);
    STORE_CASE(NUMBER);
    STORE_CASE(BOOL);
    STORE_CASE(OBJECT);
    STORE_CASE(STRING);
    STORE_CASE(ADD);
#undef STORE_CASE
    L_store_retry: {
        uintptr_t *row = dispatch_words(jt, ip);
        if (++row[4] >= 5u) {
            *row = (uintptr_t)&&L_store_plain;
            goto L_store_plain;
        }
        goto L_store_train;
    }
#endif
