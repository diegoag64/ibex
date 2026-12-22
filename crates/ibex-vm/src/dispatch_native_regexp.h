static inline __attribute__((always_inline)) int native_regexp(
    VmState *vm, uint8_t *cage, uint32_t bid, uint64_t slow_this,
    const uint64_t *slow_args, uint32_t slow_argc, uint64_t *out_res
) {
    switch (bid) {
    case BID_REGEXP_EXEC: case BID_REGEXP_TEST: case BID_STRING_MATCH: if ((bid == BID_REGEXP_EXEC || vm->regexp_replace_valid_epoch == vm->proto_epoch)
        && vm->fuel_remaining_u64 == UINT64_MAX && slow_argc >= 1u
        && ((bid == BID_STRING_MATCH)
            ? ((slow_this & PTAG_MASK) == PTAG_STRING && (slow_args[0] & PTAG_MASK) == PTAG_OBJECT)
            : ((slow_this & PTAG_MASK) == PTAG_OBJECT && (slow_args[0] & PTAG_MASK) == PTAG_STRING))) {
        /* RegExp.prototype.test(172) / exec(171) / String.prototype.match(174) C fast paths */
        uint64_t re_v = (bid == BID_STRING_MATCH) ? slow_args[0] : slow_this;
        uint64_t str_v = (bid == BID_STRING_MATCH) ? slow_this : slow_args[0];
        const uint8_t *re = cage + (uint32_t)re_v;
        uint64_t rhdr; memcpy(&rhdr, re, 8);
        uint32_t rproto, rflags, rli, rprops;
        memcpy(&rproto, re + 8, 4);
        memcpy(&rflags, re + 16, 4);
        memcpy(&rli, re + 20, 4);
        memcpy(&rprops, re + 24, 4);
        uint32_t cid = (uint32_t)(rhdr >> 32);
        if (__builtin_expect(((uint32_t)rhdr & 0xffu) == CELL_REGEXP
            && rproto == vm->regexp_proto && rprops == 0u
            && (rli & 7u) == STAG_SMI
            && (rflags & (1u | 32u)) == 0u
            && cid < vm->num_regexp_fast, 1)) {
            const RegExpFastEntry *fe = &vm->regexp_fast[cid];
            /* @ref LLP 0007.018#2.4 — only a complete flat class or first-byte
             * scan has the known exec miss charge below. Other prefilters can
             * reject inputs whose matchers would consume different step counts. */
            if (bid == BID_REGEXP_EXEC &&
                (!fe->flat_replace || (fe->kind != 1u && fe->kind != 6u && fe->kind != 7u))) return 0;
            if (fe->kind != 0u) {
                const uint8_t *sc = cage + (uint32_t)str_v;
                uint32_t smeta; memcpy(&smeta, sc, 4);
                const uint8_t *sdata; uint32_t slen, sbytes;
                if ((smeta & FLAG_TWO_BYTE) == 0u && str_raw_view(vm, cage, sc, smeta, &sdata, &slen, &sbytes)
                    && (fe->kind == 2u || fe->kind == 9u || slen <= 65536u)) {
                    if (fe->kind == 1u || fe->kind == 6u || fe->kind == 7u) {
                        uint64_t m0 = fe->mask_lo, m1 = fe->mask_hi;
                        uint32_t bail = fe->aux;
                        int bailed = 0, hit = 0;
                        for (uint32_t _i = 0; _i < slen; _i++) {
                            uint8_t ch = sdata[_i];
                            if (ch < 128u) {
                                uint64_t m = (ch < 64u) ? m0 : m1;
                                if ((m >> (ch & 63u)) & 1ull) {
                                    hit = 1;
                                    break;
                                }
                            } else if (bail) {
                                bailed = 1;
                                break;
                            }
                        }
                        if (!hit && !bailed) {
                            if (bid == BID_REGEXP_EXEC) {
                                uint64_t cost = slen < 32u ? 1u : slen / 32u;
                                vm->fuel_spent = vm->fuel_spent > UINT64_MAX - cost
                                    ? UINT64_MAX : vm->fuel_spent + cost;
                            }
                            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                            return 1;
                        }
                        if (hit && (fe->kind == 1u || fe->kind == 7u) && bid == BID_REGEXP_TEST) {
                            *out_res = ETAG_TRUE;
                            return 1;
                        }
                    } else if (fe->kind == 3u) {
                        int hit = (slen > 0u && memchr(sdata, (uint8_t)fe->aux, slen) != NULL);
                        if (!hit) {
                            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                            return 1;
                        }
                        if (bid == BID_REGEXP_TEST) {
                            *out_res = ETAG_TRUE;
                            return 1;
                        }
                    } else if (fe->kind == 4u) {
                        if (slen == 0u) {
                            if (fe->aux & 1u) {
                                *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                                return 1;
                            }
                            if (bid == BID_REGEXP_TEST) {
                                *out_res = ETAG_TRUE;
                                return 1;
                            }
                        } else {
                            uint64_t m0 = fe->mask_lo, m1 = fe->mask_hi;
                            uint32_t bail = fe->aux & 2u;
                            int bailed = 0, ok_all = 1;
                            for (uint32_t _i = 0; _i < slen; _i++) {
                                uint8_t ch = sdata[_i];
                                if (ch < 128u) {
                                    uint64_t m = (ch < 64u) ? m0 : m1;
                                    if (((m >> (ch & 63u)) & 1ull) == 0ull) {
                                        ok_all = 0;
                                        break;
                                    }
                                } else if (bail) {
                                    bailed = 1;
                                    break;
                                } else {
                                    ok_all = 0;
                                    break;
                                }
                            }
                            if (!ok_all) {
                                *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                                return 1;
                            }
                            if (!bailed && bid == BID_REGEXP_TEST) {
                                *out_res = ETAG_TRUE;
                                return 1;
                            }
                        }
                    } else if (fe->kind == 5u || fe->kind == 21u) {
                        if (slen == 0u || memchr(sdata, (uint8_t)fe->aux, slen) == NULL) {
                            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                            return 1;
                        }
                    } else if (fe->kind == 2u) {
                        if (slen == 0u || (fe->aux != 0u && (slen < (fe->aux & 0xffu) || slen > ((fe->aux >> 8) & 0xffu)))) {
                            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                            return 1;
                        }
                        uint8_t ch = sdata[0];
                        if (ch < 128u) {
                            uint64_t m = (ch < 64u) ? fe->mask_lo : fe->mask_hi;
                            if (((m >> (ch & 63u)) & 1ull) == 0ull) {
                                *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                                return 1;
                            }
                        }
                    } else if (fe->kind == 9u && fe->lit_ptr != NULL) {
                        uint32_t min_l = fe->aux & 0xffu, max_l = (fe->aux >> 8) & 0xffu;
                        if (slen < min_l || slen > max_l) {
                            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                            return 1;
                        }
                        uint8_t ch = sdata[0];
                        if (ch >= 128u || (((((ch < 64u) ? fe->mask_lo : fe->mask_hi) >> (ch & 63u)) & 1ull) == 0ull)) {
                            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                            return 1;
                        }
                        const uint8_t *lp = fe->lit_ptr;
                        int matched = 0;
                        while (*lp != 0u) {
                            uint32_t ll = (uint32_t)*lp++;
                            if (ll == slen && lp[0] == ch && (ll == 1u || memcmp(lp + 1, sdata + 1, ll - 1u) == 0)) {
                                matched = 1;
                                break;
                            }
                            lp += ll;
                        }
                        if (!matched) {
                            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
                            return 1;
                        }
                        if (bid == BID_REGEXP_TEST) {
                            *out_res = ETAG_TRUE;
                            return 1;
                        }
                    } else if (fe->kind >= 12u && fe->kind <= 15u) {
                        if (ibex_try_regexp_w22_fast(vm, fe, bid, sdata, slen, out_res)) return 1;
                    } else if (fe->kind >= 16u && fe->kind <= 18u) {
                        if (ibex_try_regexp_w23_fast(vm, cage, fe, bid, (uint32_t)str_v, sdata, slen, out_res)) return 1;
                    }
                }
            }
        } else if (bid == BID_REGEXP_EXEC
            && ((uint32_t)rhdr & 0xffu) == CELL_REGEXP
            && rproto == vm->regexp_proto && rprops == 0u
            && (rli & 7u) == STAG_SMI
            && (rflags & 1u) != 0u && (rflags & 32u) == 0u
            && cid < vm->num_regexp_fast
            && vm->regexp_fast[cid].kind == 19u) {
            const uint8_t *sc = cage + (uint32_t)str_v;
            uint32_t smeta; memcpy(&smeta, sc, 4);
            const uint8_t *sdata; uint32_t slen, sbytes;
            if ((smeta & FLAG_TWO_BYTE) == 0u && str_raw_view(vm, cage, sc, smeta, &sdata, &slen, &sbytes) && slen <= 65536u) {
                if (ibex_try_regexp_attrs_exec_fast(vm, cage, cage + (uint32_t)re_v, (uint32_t)str_v, sdata, slen, rli, out_res)) return 1;
            }
        }
        if (bid == BID_REGEXP_TEST) {
            return ibex_try_call_w16_fast(vm, cage, 172u, slow_this, slow_args, slow_argc, out_res);
        }
    }
        if (bid != BID_STRING_MATCH) return 0;
        __attribute__((fallthrough));
    case BID_STRING_REPLACE: if (((bid == BID_STRING_REPLACE && slow_argc >= 2u) || (bid == BID_STRING_MATCH && slow_argc >= 1u))
        && vm->fuel_remaining_u64 == UINT64_MAX
        && vm->regexp_replace_valid_epoch == vm->proto_epoch
        && (slow_this & PTAG_MASK) == PTAG_STRING
        && (slow_args[0] & PTAG_MASK) == PTAG_OBJECT) {
        /* String.prototype.replace(75) / match(174) zero-match C fast path (unlimited-fuel only) */
        int rep_safe = (bid == BID_STRING_MATCH);
        if (!rep_safe) {
            uint64_t rep_v = slow_args[1];
            /* @ref LLP 0007.020#2.6 — even a miss with two-byte replacement
             * text uses the generic matcher and its own charge in Rust. */
            rep_safe = (rep_v & PTAG_MASK) == PTAG_STRING &&
                       !(rd_u32(cage + (uint32_t)rep_v) & FLAG_TWO_BYTE);
            if (!rep_safe && (rep_v & PTAG_MASK) == PTAG_OBJECT) {
                uint8_t rk = cage[(uint32_t)rep_v];
                rep_safe = (rk == CELL_CLOSURE || rk == CELL_NATIVE_FN);
            }
        }
        if (rep_safe) {
            uint8_t *re = cage + (uint32_t)slow_args[0];
            uint64_t rhdr; memcpy(&rhdr, re, 8);
            uint32_t rproto, rflags, rprops;
            memcpy(&rproto, re + 8, 4);
            memcpy(&rflags, re + 16, 4);
            memcpy(&rprops, re + 24, 4);
            uint32_t cid = (uint32_t)(rhdr >> 32);
            if (((uint32_t)rhdr & (0xffu | FLAG_FROZEN)) == CELL_REGEXP
                && rproto == vm->regexp_proto && rprops == 0u
                && (rflags & 32u) == 0u
                /* @ref LLP 0003#2 — preserve lastIndex conversion on non-global misses. */
                && ((rflags & 1u) || (rd_u32(re + 20) & 7u) == STAG_SMI)
                && cid < vm->num_regexp_fast) {
                const RegExpFastEntry *fe = &vm->regexp_fast[cid];
                if (fe->kind != 0u && (bid == BID_STRING_MATCH || fe->flat_replace)) {
                    const uint8_t *sc = cage + (uint32_t)slow_this;
                    uint32_t smeta; memcpy(&smeta, sc, 4);
                    const uint8_t *sdata; uint32_t slen, sbytes;
                    if ((smeta & FLAG_TWO_BYTE) == 0u && str_raw_view(vm, cage, sc, smeta, &sdata, &slen, &sbytes)
                        && (fe->kind == 2u || slen <= 65536u)) {
                        /* @ref LLP 0007.020#26-latin-1-string-splitting-and-replacement — match the Rust flat scan on each committed return. */
                        if (fe->kind == 21u && bid == BID_STRING_REPLACE && !(rflags & 1u) && slen <= 128u) {
                            uint32_t last_index;
                            memcpy(&last_index, re + 20, sizeof(last_index));
                            if ((last_index & 7u) == STAG_SMI) {
                                if (!ibex_try_replace_ascii_suffix(vm, cage, fe, slow_this, sdata,
                                        slen, slow_args[1], out_res)) return 0;
                                uint64_t cost = slen ? slen : 1u;
                                vm->fuel_spent = vm->fuel_spent > UINT64_MAX - cost ? UINT64_MAX : vm->fuel_spent + cost;
                                return 1;
                            }
                        }
                        int no_match = 0;
                        if (fe->kind == 1u || fe->kind == 6u || fe->kind == 7u) {
                            uint64_t m0 = fe->mask_lo, m1 = fe->mask_hi;
                            uint32_t bail = fe->aux;
                            int hit_or_bail = 0;
                            for (uint32_t _i = 0; _i < slen; _i++) {
                                uint8_t ch = sdata[_i];
                                if (ch < 128u) {
                                    uint64_t m = (ch < 64u) ? m0 : m1;
                                    if ((m >> (ch & 63u)) & 1ull) { hit_or_bail = 1; break; }
                                } else if (bail) { hit_or_bail = 1; break; }
                            }
                            if (!hit_or_bail) no_match = 1;
                        } else if (fe->kind == 3u || fe->kind == 5u || fe->kind == 21u) {
                            if (slen == 0u || memchr(sdata, (uint8_t)fe->aux, slen) == NULL) no_match = 1;
                        } else if (fe->kind == 4u) {
                            if (slen == 0u) {
                                if (fe->aux & 1u) no_match = 1;
                            } else {
                                uint64_t m0 = fe->mask_lo, m1 = fe->mask_hi, bail = fe->aux & 2u;
                                for (uint32_t _i = 0; _i < slen; _i++) {
                                    uint8_t ch = sdata[_i];
                                    if (ch < 128u) {
                                        uint64_t m = (ch < 64u) ? m0 : m1;
                                        if (((m >> (ch & 63u)) & 1ull) == 0ull) { no_match = 1; break; }
                                    } else if (!bail) { no_match = 1; break; }
                                }
                            }
                        } else if (fe->kind == 2u) {
                            if (slen == 0u) no_match = 1;
                            else {
                                uint8_t ch = sdata[0];
                                if (ch < 128u) {
                                    uint64_t m = (ch < 64u) ? fe->mask_lo : fe->mask_hi;
                                    if (((m >> (ch & 63u)) & 1ull) == 0ull) no_match = 1;
                                }
                            }
                        } else if (fe->kind >= 12u && fe->kind <= 15u) {
                            uint64_t tmp = ETAG_UNDEFINED;
                            if (ibex_try_regexp_w22_fast(vm, fe, BID_STRING_MATCH, sdata, slen, &tmp) && tmp == ETAG_NULL) {
                                no_match = 1;
                            }
                        } else if (fe->kind >= 16u && fe->kind <= 18u) {
                            uint64_t tmp = ETAG_UNDEFINED;
                            if (ibex_try_regexp_w23_fast(vm, cage, fe, BID_STRING_MATCH, (uint32_t)slow_this, sdata, slen, &tmp)) {
                                if (tmp == ETAG_NULL) {
                                    no_match = 1;
                                } else if (bid == BID_STRING_MATCH && (rflags & 1u) == 0u) {
                                    *out_res = tmp;
                                    return 1;
                                }
                            }
                        }
                        if (no_match) {
                            /* @ref LLP 0007.018#2.4 — charge exec_all_flat's linear scan only
                             * on a committed replacement miss. Rust charges all bailouts. */
                            if (bid == BID_STRING_REPLACE) {
                                uint64_t cost = slen ? slen : 1u;
                                vm->fuel_spent = vm->fuel_spent > UINT64_MAX - cost ? UINT64_MAX : vm->fuel_spent + cost;
                            }
                            if ((rflags & 1u) != 0u) {
                                uint32_t sv0 = STAG_SMI;
                                memcpy(re + 20, &sv0, 4);
                            }
                            *out_res = (bid == BID_STRING_MATCH) ? ETAG_NULL : slow_this;
                            return 1;
                        }
                    }
                }
            }
        }
    }
    }
    return 0;
}

#if defined(IBEX_JIT) || defined(IBEX_ARM64_INTERP_FAST_PATHS)
int ibex_direct_exec(VmState *vm, uint8_t *cage, uint64_t receiver, const uint64_t *args, uint64_t *out) {
    check_native_args(vm, cage, out);
    return native_regexp(vm, cage, BID_REGEXP_EXEC, receiver, args, 1, out);
}

int ibex_direct_replace(VmState *vm, uint8_t *cage, uint64_t receiver, const uint64_t *args, uint64_t *out) {
    check_native_args(vm, cage, out);
    return native_regexp(vm, cage, BID_STRING_REPLACE, receiver, args, 2, out);
}
#endif
