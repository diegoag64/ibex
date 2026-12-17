/*
 * Wave 23b C fast-path helpers:
 *   1. `ibex_try_regexp_w23_fast` — RegExp kinds 16..19:
 *      - Kind 16: `<pref>(<cap_pref>[CLASS]+)<suf>` (`var(--[a-z0-9-]+)` in PostCSS `String.match`)
 *      - Kind 17: PapaParse float regex (`/^\s*-?(\d+\.?|\.\d+|\d+\.\d+)([eE][-+]?\d+)?\s*$/`)
 *      - Kind 18: fast-xml-parser `numRegex` (`/^([\-\+])?(0*)([0-9]*(\.[0-9]*)?)$/`)
 *      - Kind 19: fast-xml-parser global `attrsRegx` (`/([^\s=]+)\s*(=\s*(?:"([^"]*)"|'([^']*)'))?/gm`)
 *   2. `ibex_try_str_split_capture_w23` — Kind 20 capturing-group `String.prototype.split`
 *      (`/`[^`]+`|#INC-\d+/g` in React SSR `RichText`).
 *   3. `ibex_try_coll_foreach_fast` — `Set.prototype.forEach(225)` / `Map.prototype.forEach(216)`.
 *   4. `ibex_try_array_splice_fast` — dense 2-arg `Array.prototype.splice(start, deleteCount)`.
 *   5. `ibex_try_f64_to_str_fast` / `ibex_try_add_str_prim_fast` — clean 1..6 decimal float &
 *      bool formatting for `String(x)` and `str + x` / `x + str`.
 */
#include "dispatch_abi.h"
#include "dispatch_fast_inline.h"
#include <math.h>
#include <string.h>

extern int32_t ibex_dispatch_enter(
    VmState *vm,
    const uint8_t *ip,
    uint64_t *regs,
    uint8_t *cage,
    Pic4 *ics,
    uint32_t budget
);

static inline int w23_ascii_eq(const uint8_t *s, const uint8_t *lit, uint32_t len, uint32_t icase) {
    if (!icase) return len == 0u || memcmp(s, lit, len) == 0;
    for (uint32_t i = 0u; i < len; i++) {
        uint8_t c = s[i];
        if (c >= (uint8_t)'A' && c <= (uint8_t)'Z') c = (uint8_t)(c + 32u);
        if (c != lit[i]) return 0;
    }
    return 1;
}

static inline int w23_is_js_space_ascii(uint8_t c) {
    return c == ' ' || (c >= 0x09u && c <= 0x0du);
}

/*
 * Single-bump nursery allocation of an ES2024 RegExp match array `[cap0, cap1, ...]` with
 * null-proto `{ index, input, groups: undefined }` props object (`vm->match_props_shape`).
 * `cap_s[i] == UINT32_MAX` encodes `undefined` (unmatched optional capture).
 */
static int w23_build_match_array(
    VmState *vm,
    uint8_t *cage,
    uint32_t str_off,
    const uint8_t *sdata,
    uint32_t slen,
    uint32_t match_start,
    uint32_t n_caps,
    const uint32_t *cap_s,
    const uint32_t *cap_e,
    uint64_t *out_res
) {
    if (__builtin_expect(vm->gc_stress != 0u
        || vm->match_props_shape == 0u
        || vm->empty_str == 0u
        || n_caps == 0u || n_caps > 8u
        || match_start > 0x0fffffffu, 0)) return 0;
    uint32_t cap = (n_caps < 4u) ? 4u : n_caps;
    uint32_t sva_sz = (16u + cap * 4u + 7u) & ~7u;
    uint32_t arr_sz = 24u;
    uint32_t props_sz = 32u; /* ObjectCell(16) + 4 inline slots(16) */
    uint32_t str_bytes = 0u;
    for (uint32_t i = 0u; i < n_caps; i++) {
        if (cap_s[i] == UINT32_MAX) continue;
        uint32_t s = cap_s[i], e = cap_e[i];
        uint32_t ulen = e - s;
        if (ulen == 0u || (s == 0u && e == slen)) continue;
        if (ulen == 1u && sdata[s] < 128u && vm->ascii_chars[sdata[s]] != 0u) continue;
        if (ulen > 4096u) return 0;
        str_bytes += (16u + ulen + 7u) & ~7u;
    }
    uint32_t total = sva_sz + arr_sz + props_sz + str_bytes;
    if (__builtin_expect(vm->nursery_end < vm->nursery_ptr
        || vm->nursery_end - vm->nursery_ptr < total, 0)) return 0;

    uint32_t sva_off = vm->nursery_ptr;
    uint32_t arr_off = sva_off + sva_sz;
    uint32_t props_off = arr_off + arr_sz;
    uint32_t cur_str = props_off + props_sz;
    vm->nursery_ptr = sva_off + total;

    uint8_t *sva = cage + sva_off;
    uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)cap << 32), sw1 = (uint64_t)n_caps;
    memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8);
    uint32_t *slots = (uint32_t *)(sva + 16);
    for (uint32_t i = 0u; i < n_caps; i++) {
        if (cap_s[i] == UINT32_MAX) {
            slots[i] = SV_UNDEFINED;
            continue;
        }
        uint32_t s = cap_s[i], e = cap_e[i], ulen = e - s;
        if (ulen == 0u) {
            slots[i] = vm->empty_str | STAG_STRING;
        } else if (s == 0u && e == slen) {
            slots[i] = str_off | STAG_STRING;
        } else if (ulen == 1u && sdata[s] < 128u && vm->ascii_chars[sdata[s]] != 0u) {
            slots[i] = vm->ascii_chars[sdata[s]] | STAG_STRING;
        } else {
            uint32_t ssz = (16u + ulen + 7u) & ~7u;
            uint8_t *ds = cage + cur_str;
            uint64_t sh0 = (uint64_t)CELL_STRING_INLINE | ((uint64_t)ulen << 32);
            uint64_t sh1 = (uint64_t)ulen << 32;
            uint64_t z = 0ull;
            memcpy(ds + ssz - 8u, &z, 8);
            memcpy(ds, &sh0, 8); memcpy(ds + 8, &sh1, 8);
            memcpy(ds + 16, sdata + s, ulen);
            slots[i] = cur_str | STAG_STRING;
            cur_str += ssz;
        }
    }
    for (uint32_t i = n_caps; i < cap; i++) slots[i] = SV_EMPTY;

    uint8_t *po = cage + props_off;
    uint64_t pw0 = (uint64_t)(CELL_OBJECT | (4u << 16)) | ((uint64_t)vm->match_props_shape << 32);
    uint64_t pw1 = 0ull;
    uint32_t psl[4] = { (match_start << 3) | STAG_SMI, str_off | STAG_STRING, SV_UNDEFINED, SV_EMPTY };
    memcpy(po, &pw0, 8); memcpy(po + 8, &pw1, 8); memcpy(po + 16, psl, 16);

    uint8_t *ar = cage + arr_off;
    uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16)) | ((uint64_t)n_caps << 32);
    uint64_t aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32);
    uint64_t aw2 = (uint64_t)props_off | ((uint64_t)vm->empty_shape_id << 32);
    memcpy(ar, &aw0, 8); memcpy(ar + 8, &aw1, 8); memcpy(ar + 16, &aw2, 8);
    *out_res = PTAG_OBJECT | (uint64_t)arr_off;
    return 1;
}

/*
 * Pure-C RegExp fast paths for kinds 16..18 (non-global/non-sticky test/exec/match)
 * and kind 19 (global `attrsRegx` exec).
 */
int ibex_try_regexp_w23_fast(
    VmState *vm,
    uint8_t *cage,
    const RegExpFastEntry *fe,
    uint32_t bid,
    uint32_t str_off,
    const uint8_t *sdata,
    uint32_t slen,
    uint64_t *out_res
) {
    uint32_t kind = fe->kind;
    if (kind == 16u && fe->lit_ptr != NULL) {
        /* `<pref>(<cap_pref>[CLASS]+)<suf>` e.g. `/var\((--[a-z0-9-]+)\)/i`. */
        uint32_t plen = fe->aux & 0xffu;
        uint32_t cplen = (fe->aux >> 8) & 0xffu;
        uint32_t suflen = (fe->aux >> 16) & 0xffu;
        uint32_t icase = (fe->aux >> 24) & 1u;
        uint32_t min_len = plen + cplen + 1u + suflen;
        if (slen < min_len) {
            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
            return 1;
        }
        const uint8_t *pref = fe->lit_ptr;
        const uint8_t *cpref = pref + plen;
        const uint8_t *suf = cpref + cplen;
        uint8_t c0 = pref[0];
        uint8_t c0u = (icase && c0 >= (uint8_t)'a' && c0 <= (uint8_t)'z') ? (uint8_t)(c0 - 32u) : c0;
        uint64_t m0 = fe->mask_lo, m1 = fe->mask_hi;
        uint32_t limit = slen - min_len + 1u;
        for (uint32_t i = 0u; i < limit; i++) {
            uint8_t ch = sdata[i];
            if (ch != c0 && ch != c0u) continue;
            if (plen > 1u && !w23_ascii_eq(sdata + i + 1u, pref + 1u, plen - 1u, icase)) continue;
            uint32_t cs = i + plen;
            if (cplen > 0u && !w23_ascii_eq(sdata + cs, cpref, cplen, icase)) continue;
            uint32_t p = cs + cplen;
            uint32_t run_start = p;
            while (p < slen) {
                uint8_t b = sdata[p];
                if (b >= 128u || (((((b < 64u) ? m0 : m1) >> (b & 63u)) & 1ull) == 0ull)) break;
                p++;
            }
            if (p == run_start) continue;
            if (suflen > 0u) {
                if (p + suflen > slen || !w23_ascii_eq(sdata + p, suf, suflen, icase)) continue;
            }
            if (bid == BID_REGEXP_TEST) {
                *out_res = ETAG_TRUE;
                return 1;
            }
            /* @ref LLP 0007.018#2.4 — The capture cost depends on the
             * matcher instructions and input. Always let Rust charge and
             * materialize a hit, even when the nursery has space here. */
            return 0;
        }
        *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
        return 1;
    }

    if (kind == 17u) {
        /* PapaParse `/^\s*-?(\d+\.?|\.\d+|\d+\.\d+)([eE][-+]?\d+)?\s*$/` (test only). */
        if (bid != BID_REGEXP_TEST) return 0;
        uint32_t p = 0u;
        while (p < slen) {
            uint8_t c = sdata[p];
            if (w23_is_js_space_ascii(c)) { p++; continue; }
            if (c >= 128u) return 0;
            break;
        }
        if (p < slen && sdata[p] == '-') p++;
        uint32_t d1 = 0u, d2 = 0u;
        while (p < slen && sdata[p] >= '0' && sdata[p] <= '9') { d1++; p++; }
        if (p < slen && sdata[p] == '.') {
            p++;
            while (p < slen && sdata[p] >= '0' && sdata[p] <= '9') { d2++; p++; }
        }
        if (d1 == 0u && d2 == 0u) { *out_res = ETAG_FALSE; return 1; }
        if (p < slen && (sdata[p] == 'e' || sdata[p] == 'E')) {
            p++;
            if (p < slen && (sdata[p] == '+' || sdata[p] == '-')) p++;
            uint32_t ed = 0u;
            while (p < slen && sdata[p] >= '0' && sdata[p] <= '9') { ed++; p++; }
            if (ed == 0u) { *out_res = ETAG_FALSE; return 1; }
        }
        while (p < slen) {
            uint8_t c = sdata[p];
            if (w23_is_js_space_ascii(c)) { p++; continue; }
            if (c >= 128u) return 0;
            *out_res = ETAG_FALSE;
            return 1;
        }
        *out_res = ETAG_TRUE;
        return 1;
    }

    if (kind == 18u) {
        /* fast-xml-parser `numRegex = /^([\-\+])?(0*)([0-9]*(\.[0-9]*)?)$/` */
        uint32_t p = 0u;
        if (p < slen && (sdata[p] == '-' || sdata[p] == '+')) p++;
        while (p < slen && sdata[p] >= '0' && sdata[p] <= '9') p++;
        if (p < slen && sdata[p] == '.') {
            p++;
            while (p < slen && sdata[p] >= '0' && sdata[p] <= '9') p++;
        }
        if (p != slen) {
            *out_res = (bid == BID_REGEXP_TEST) ? ETAG_FALSE : ETAG_NULL;
            return 1;
        }
        if (bid == BID_REGEXP_TEST) { *out_res = ETAG_TRUE; return 1; }
        /* @ref LLP 0007.018#2.4 — as for kind 16, let the matcher charge
         * successful captures independently of nursery space. */
        return 0;
    }

    return 0;
}

/*
 * Pure-C global `RegExp.prototype.exec` for Kind 19 (`attrsRegx = /([^\s=]+)\s*(=\s*(?:"([^"]*)"|'([^']*)'))?/gm`).
 */
int ibex_try_regexp_attrs_exec_fast(
    VmState *vm,
    uint8_t *cage,
    uint8_t *re,
    uint32_t str_off,
    const uint8_t *sdata,
    uint32_t slen,
    uint32_t rli,
    uint64_t *out_res
) {
    int32_t li = (int32_t)rli >> 3;
    if (li < 0) li = 0;
    uint32_t p = (uint32_t)li;
    /* Skip leading whitespace / '=' until `[^\s=]` (bail if non-ASCII byte encountered). */
    while (p < slen) {
        uint8_t c = sdata[p];
        if (c >= 128u) return 0;
        if (c != '=' && !w23_is_js_space_ascii(c)) break;
        p++;
    }
    if (p >= slen) {
        uint32_t zero_smi = STAG_SMI;
        memcpy(re + 20, &zero_smi, 4);
        *out_res = ETAG_NULL;
        if (vm->fuel_spent != UINT64_MAX) vm->fuel_spent++; /* exec_next_into */
        return 1;
    }
    uint32_t m_start = p;
    uint32_t g1_s = p;
    while (p < slen) {
        uint8_t c = sdata[p];
        if (c >= 128u) return 0;
        if (c == '=' || w23_is_js_space_ascii(c)) break;
        p++;
    }
    uint32_t g1_e = p;
    while (p < slen) {
        uint8_t c = sdata[p];
        if (c >= 128u) return 0;
        if (!w23_is_js_space_ascii(c)) break;
        p++;
    }
    /* @ref LLP 0003#2 — charge the same steps as exec_next_into + exec_ops.
     * A name alone visits 12 ops (through the failed '=' and final Save/Match).
     * GreedyClass and GreedySpace also charge for every consumed unit. */
    uint32_t steps = 1u + 12u + (p - m_start);
    uint32_t m_end = p;
    uint32_t g2_s = UINT32_MAX, g2_e = 0u;
    uint32_t g3_s = UINT32_MAX, g3_e = 0u;
    uint32_t g4_s = UINT32_MAX, g4_e = 0u;
    if (p < slen && sdata[p] == '=') {
        uint32_t eq_start = p;
        uint32_t q = p + 1u;
        while (q < slen) {
            uint8_t c = sdata[q];
            if (c >= 128u) return 0;
            if (!w23_is_js_space_ascii(c)) break;
            q++;
        }
        if (q < slen && (sdata[q] == '"' || sdata[q] == '\'')) {
            uint8_t quote = sdata[q];
            uint32_t val_s = q + 1u;
            const uint8_t *close = (const uint8_t *)memchr(sdata + val_s, quote, (size_t)(slen - val_s));
            if (close != NULL) {
                uint32_t val_e = (uint32_t)(close - sdata);
                /* Either quote branch visits ten more ops. Add the runs of
                 * whitespace after '=' and characters inside the quotes. */
                steps += 10u + (q - eq_start - 1u) + (val_e - val_s);
                m_end = val_e + 1u;
                g2_s = eq_start;
                g2_e = m_end;
                if (quote == '"') { g3_s = val_s; g3_e = val_e; }
                else { g4_s = val_s; g4_e = val_e; }
            }
        }
        /* Backtracking after malformed assignments belongs to the engine. */
        if (g2_s == UINT32_MAX) return 0;
    }
    if (m_end > 0x0fffffffu) return 0;
    uint32_t cap_s[5] = { m_start, g1_s, g2_s, g3_s, g4_s };
    uint32_t cap_e[5] = { m_end, g1_e, g2_e, g3_e, g4_e };
    if (!w23_build_match_array(vm, cage, str_off, sdata, slen, m_start, 5u, cap_s, cap_e, out_res)) return 0;
    /* Allocation misses fall through to Rust, which owns the charge then. */
    uint64_t spent = vm->fuel_spent;
    vm->fuel_spent = spent > UINT64_MAX - steps ? UINT64_MAX : spent + steps;
    uint32_t nli = (m_end << 3) | STAG_SMI;
    memcpy(re + 20, &nli, 4);
    return 1;
}

/*
 * Pure-C capturing `String.prototype.split` for Kind 20 (`/`[^`]+`|#INC-\d+/g` in React SSR `RichText`).
 */
int ibex_try_str_split_capture_w23(
    VmState *vm,
    uint8_t *cage,
    const uint8_t *sd,
    uint32_t sb,
    uint64_t *out_res
) {
    if (__builtin_expect(vm->gc_stress != 0u || sb > 2048u || vm->empty_str == 0u, 0)) return 0;
    /* Leave non-ASCII and failed DFA prefix probes to Rust for exact fuel. */
    for (uint32_t i = 0; i < sb; i++) if (sd[i] >= 128u) return 0;
    uint32_t starts[64], lens[64], count = 0u, str_bytes = 0u;
    uint32_t cur = 0u, pos = 0u;
    while (pos < sb) {
        uint8_t ch = sd[pos];
        uint32_t m_end = 0u;
        if (ch == '`') {
            if (pos + 2u <= sb && sd[pos + 1u] != '`') {
                const uint8_t *cl = (const uint8_t *)memchr(sd + pos + 1u, '`', (size_t)(sb - pos - 1u));
                if (cl != NULL) m_end = (uint32_t)(cl - sd) + 1u;
            }
        } else if (ch == '#' && pos + 6u <= sb
            && sd[pos + 1u] == 'I' && sd[pos + 2u] == 'N' && sd[pos + 3u] == 'C' && sd[pos + 4u] == '-'
            && sd[pos + 5u] >= '0' && sd[pos + 5u] <= '9') {
            uint32_t q = pos + 6u;
            while (q < sb && sd[q] >= '0' && sd[q] <= '9') q++;
            m_end = q;
        }
        if (m_end != 0u) {
            if (count + 2u >= 64u) return 0;
            uint32_t plen = pos - cur;
            starts[count] = cur; lens[count] = plen;
            if (plen > 1u || (plen == 1u && (sd[cur] >= 128u || vm->ascii_chars[sd[cur]] == 0u))) {
                str_bytes += (16u + plen + 7u) & ~7u;
            }
            count++;
            uint32_t mlen = m_end - pos;
            starts[count] = pos; lens[count] = mlen;
            str_bytes += (16u + mlen + 7u) & ~7u;
            count++;
            pos = m_end;
            cur = m_end;
        } else {
            if (ch == '`' || ch == '#') return 0;
            pos++;
        }
    }
    if (count >= 64u) return 0;
    uint32_t tlen = sb - cur;
    starts[count] = cur; lens[count] = tlen;
    if (tlen > 1u || (tlen == 1u && (sd[cur] >= 128u || vm->ascii_chars[sd[cur]] == 0u))) {
        str_bytes += (16u + tlen + 7u) & ~7u;
    }
    count++;

    uint32_t cap = (count < 4u) ? 4u : count;
    uint32_t sva_sz = (16u + cap * 4u + 7u) & ~7u;
    uint32_t total = str_bytes + sva_sz + 24u;
    if (__builtin_expect(vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < total, 0)) return 0;

    uint32_t p_offs[64];
    for (uint32_t k = 0u; k < count; k++) {
        uint32_t plen = lens[k], pst = starts[k];
        if (plen == 0u) {
            p_offs[k] = vm->empty_str;
        } else if (plen == 1u && sd[pst] < 128u && vm->ascii_chars[sd[pst]] != 0u) {
            p_offs[k] = vm->ascii_chars[sd[pst]];
        } else {
            uint32_t sz = (16u + plen + 7u) & ~7u;
            uint32_t off = vm->nursery_ptr; vm->nursery_ptr = off + sz;
            uint8_t *dst = cage + off;
            uint64_t h0 = (uint64_t)CELL_STRING_INLINE | ((uint64_t)plen << 32);
            uint64_t h1 = (uint64_t)plen << 32;
            uint64_t z = 0ull;
            memcpy(dst + sz - 8u, &z, 8);
            memcpy(dst, &h0, 8); memcpy(dst + 8, &h1, 8);
            memcpy(dst + 16, sd + pst, plen);
            p_offs[k] = off;
        }
    }
    uint32_t sva_off = vm->nursery_ptr;
    uint32_t arr_off = sva_off + sva_sz;
    vm->nursery_ptr = arr_off + 24u;
    uint8_t *sva = cage + sva_off;
    uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)cap << 32), sw1 = (uint64_t)count;
    memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8);
    uint32_t *slots = (uint32_t *)(sva + 16);
    for (uint32_t k = 0u; k < count; k++) slots[k] = p_offs[k] | STAG_STRING;
    for (uint32_t k = count; k < cap; k++) slots[k] = SV_EMPTY;
    uint8_t *ar = cage + arr_off;
    uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16)) | ((uint64_t)count << 32);
    uint64_t aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32);
    uint64_t aw2 = ((uint64_t)vm->empty_shape_id) << 32;
    memcpy(ar, &aw0, 8); memcpy(ar + 8, &aw1, 8); memcpy(ar + 16, &aw2, 8);
    *out_res = PTAG_OBJECT | (uint64_t)arr_off;
    charge_regexp_split(vm, sb);
    return 1;
}

/* Remaps a Map/Set iterator cursor after its entries cell was replaced. Never allocates. */
extern void ibex_slow_coll_cursor_resync(VmState *vm, uint64_t iter);

/*
 * Pure-C `Set.prototype.forEach(225)` / `Map.prototype.forEach(216)` trampoline.
 * Handles empty collections in O(1) without touching callback frames, and dispatches
 * verified same-module `CELL_CLOSURE` callbacks directly (JIT/AOT/interp), GC-safe rooting
 * via holder frame `hfp = fp + 1`. The cursor is a private built-in iterator object in the
 * holder frame, so the collector keeps `FLAG_COLL_HAS_ITER` set and collapses its chain.
 * @ref LLP 0036#22-native-cursors — the pure-C forEach cursor is a rooted iterator object
 * Returns: 0 = bail before running callback, 1 = completed, 2 = threw/OOM/budget.
 */
int ibex_try_coll_foreach_fast(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    const uint8_t *ret_ip,
    uint32_t nbid,
    uint64_t col_v,
    const uint64_t *args,
    uint32_t argc,
    uint32_t *io_budget,
    uint64_t *out_res
) {
    if (__builtin_expect(vm->fuel_remaining_u64 != UINT64_MAX
        || argc < 1u
        || (col_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    const uint8_t *col = cage + (uint32_t)col_v;
    uint64_t chdr; memcpy(&chdr, col, 8);
    uint32_t cmeta = (uint32_t)chdr, clive = (uint32_t)(chdr >> 32);
    uint32_t exp_kind = (nbid == BID_MAP_FOR_EACH) ? CELL_MAP : CELL_SET;
    if (__builtin_expect((cmeta & 0xffu) != exp_kind, 0)) return 0;

    uint64_t cb_v = args[0];
    if (__builtin_expect((cb_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    const uint8_t *cl = cage + (uint32_t)cb_v;
    uint64_t cw0; memcpy(&cw0, cl, 8);
    if (__builtin_expect((uint8_t)cw0 != CELL_CLOSURE, 0)) {
        if (clive == 0u && (uint8_t)cw0 == CELL_NATIVE_FN) {
            *out_res = ETAG_UNDEFINED;
            return 1;
        }
        return 0;
    }
    if (clive == 0u) {
        *out_res = ETAG_UNDEFINED;
        return 1;
    }
    if (__builtin_expect(vm->gc_stress != 0u, 0)) return 0;
    uint32_t cl_mod; memcpy(&cl_mod, cl + OFF_CL_MOD_ID, 4);
    uint32_t cfid = (uint32_t)(cw0 >> 32);
    if (__builtin_expect(cl_mod != vm->cur_module_id || cfid >= vm->num_funcs, 0)) return 0;
    FuncExecMeta *cfm = &vm->funcs[cfid];
    if (__builtin_expect(cfm->code == NULL
        || (cfm->flags & FUNC_FLAG_CLASS_CTOR) != 0u
        || (cfm->aot_fn != NULL && vm->aot_depth >= IBEX_AOT_MAX_DEPTH), 0)) return 0;

    uint32_t cb_nregs = (cfm->num_regs > 3u) ? (uint32_t)cfm->num_regs : 3u;
    if (__builtin_expect(fp + 2 >= vm->frames_end
        || (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) < 4u + (size_t)cb_nregs, 0)) return 0;

    uint32_t is_map = (nbid == BID_MAP_FOR_EACH);
    uint32_t col_off = (uint32_t)col_v;
    uint32_t ent0; memcpy(&ent0, col + OFF_COLL_ENTRIES, 4);
    /* The cursor object never reaches JS, so a prototype that does not exist yet stays null. */
    uint32_t iproto = vm->iter_protos[is_map ? 1u : 2u];
    if (__builtin_expect(ent0 == 0u || vm->iter_obj_shape == 0u || col_off < 65536u
        || vm->nursery_ptr > vm->nursery_end || vm->nursery_end - vm->nursery_ptr < 32u, 0)) return 0;
    uint32_t it_off = vm->nursery_ptr;
    vm->nursery_ptr = it_off + 32u;
    {
        uint8_t *io = cage + it_off;
        uint64_t iw0 = (uint64_t)(CELL_OBJECT | (4u << 16)) | ((uint64_t)vm->iter_obj_shape << 32);
        uint64_t iw1 = ((uint64_t)iproto) << 32;
        uint64_t iw2 = (uint64_t)col_off | ((uint64_t)STAG_SMI << 32);
        uint64_t iw3 = (uint64_t)(((is_map ? 6u : 7u) << 3) | STAG_SMI) | ((uint64_t)(ent0 | STAG_CELL) << 32);
        memcpy(io, &iw0, 8); memcpy(io + 8, &iw1, 8); memcpy(io + 16, &iw2, 8); memcpy(io + 24, &iw3, 8);
        uint32_t marked = cmeta | FLAG_COLL_HAS_ITER;
        memcpy(cage + col_off, &marked, 4);
    }

    uint64_t *hregs = fp->regs + fp->num_regs;
    hregs[0] = col_v;
    hregs[1] = cb_v;
    hregs[2] = (argc >= 2u) ? args[1] : ETAG_UNDEFINED;
    hregs[3] = PTAG_OBJECT | (uint64_t)it_off;

    CallFrame *hfp = fp + 1;
    hfp->saved_ip = ret_ip;
    hfp->saved_regs = fp->regs;
    hfp->saved_ics = NULL;
    hfp->regs = hregs;
    hfp->closure = fp->closure;
    hfp->this_val = fp->this_val;
    uint64_t hfmeta = (uint64_t)fp->fn_id | ((uint64_t)4u << 32);
    memcpy(&hfp->fn_id, &hfmeta, 8);
    hfp->argc = 0u;
    hfp->mod_id = fp->mod_id;

    CallFrame *prev_entry_fp = vm->entry_fp;
    const uint8_t *prev_cur_ip = vm->cur_ip;
    uint32_t budget = *io_budget;
    uint32_t stride = is_map ? 2u : 1u;

    CallFrame *cb_fp = hfp + 1;
    uint64_t *cb_regs = hregs + 4;

    for (;;) {
        cage = vm->cage_base;
        const uint8_t *c_live = cage + (uint32_t)hregs[0];
        uint32_t *isl = (uint32_t *)(cage + (uint32_t)hregs[3] + 16);
        uint32_t ent_off;
        memcpy(&ent_off, c_live + OFF_COLL_ENTRIES, 4);
        if (ent_off == 0u) break;
        if (__builtin_expect(isl[3] != (ent_off | STAG_CELL), 0)) {
            /* The callback grew, compacted or cleared the collection: remap the cursor. */
            ibex_slow_coll_cursor_resync(vm, hregs[3]);
            if (isl[3] != (ent_off | STAG_CELL)) break;
        }
        uint32_t idx = (isl[1] >> 3) * stride;
        const uint8_t *ent = cage + ent_off;
        uint32_t elen; memcpy(&elen, ent + OFF_SVA_LEN, 4);
        if (idx + stride > elen) break;
        const uint32_t *esl = (const uint32_t *)(ent + OFF_SVA_SLOTS);
        uint32_t sk = esl[idx];
        uint32_t sv = is_map ? esl[idx + 1u] : sk;
        isl[1] = ((idx / stride + 1u) << 3) | STAG_SMI;
        if (sk == SV_EMPTY) continue;

        uint64_t kv = unpack_sv(cage, sk);
        uint64_t vv = is_map ? unpack_sv(cage, sv) : kv;
        cb_regs[0] = vv;
        cb_regs[1] = kv;
        cb_regs[2] = hregs[0];
        if (cb_nregs > 3u) fill_undef_regs(cb_regs, 3u, cb_nregs);

        cb_fp->saved_ip = NULL;
        cb_fp->saved_regs = NULL;
        cb_fp->saved_ics = NULL;
        cb_fp->regs = cb_regs;
        cb_fp->closure = hregs[1];
        cb_fp->this_val = hregs[2];
        uint64_t cfmeta = (uint64_t)cfid | ((uint64_t)cb_nregs << 32);
        memcpy(&cb_fp->fn_id, &cfmeta, 8);
        cb_fp->argc = 3u;
        cb_fp->mod_id = cl_mod;

        vm->fp = cb_fp;
        vm->entry_fp = cb_fp;
        vm->cur_ip = cfm->code;
        vm->status = DISPATCH_OK;
        uint64_t cb_res = ETAG_UNDEFINED;
        int32_t st;
        if (cfm->aot_fn != NULL) {
            vm->aot_depth++;
            vm->fuel_budget_left = budget;
            st = cfm->aot_fn(vm, cb_fp, &cb_res);
            vm->aot_depth--;
            budget = vm->fuel_budget_left;
#ifdef IBEX_JIT
        } else if (vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
            IbexAotFn jf = vm->jit_fns[cfid];
            if (jf == NULL && vm->jit_hotness != NULL) {
                uint16_t hc = vm->jit_hotness[cfid];
                if (hc != 0xffffu && --vm->jit_hotness[cfid] == 0u) {
                    vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                    jf = ibex_slow_jit_compile(vm, cfid);
                    cage = vm->cage_base;
                    budget = vm->fuel_budget_left;
                    cb_fp->closure = hregs[1];
                    cb_fp->this_val = hregs[2];
                    vm->fp = cb_fp;
                }
            }
            if (jf != NULL) {
                vm->jit_depth++;
                vm->fuel_budget_left = budget;
                st = jf(vm, cb_fp, &cb_res);
                vm->jit_depth--;
                budget = vm->fuel_budget_left;
            } else {
                st = ibex_dispatch_enter(vm, cfm->code, cb_regs, cage, cfm->ics, budget);
                budget = vm->fuel_budget_left;
            }
#endif
        } else {
            st = ibex_dispatch_enter(vm, cfm->code, cb_regs, cage, cfm->ics, budget);
            budget = vm->fuel_budget_left;
        }
        if (__builtin_expect(st != DISPATCH_OK, 0)) {
            vm->status = st;
            vm->entry_fp = prev_entry_fp;
            vm->fp = fp;
            vm->cur_ip = prev_cur_ip;
            *io_budget = budget;
            return 2;
        }
    }

    vm->entry_fp = prev_entry_fp;
    vm->fp = fp;
    vm->cur_ip = prev_cur_ip;
    *io_budget = budget;
    *out_res = ETAG_UNDEFINED;
    return 1;
}

/*
 * Pure-C dense `Array.prototype.splice(start, deleteCount?)` (no insert items, len <= 256).
 * Covers PostCSS `tokens.splice(from, tokens.length - from)` and React `splice(i, 1)`.
 */
int ibex_try_array_splice_fast(
    VmState *vm,
    uint8_t *cage,
    uint64_t slow_this,
    const uint64_t *slow_args,
    uint32_t slow_argc,
    uint64_t *out_res
) {
    if (__builtin_expect(vm->gc_stress != 0u
        || vm->fuel_remaining_u64 != UINT64_MAX
        || (slow_this & PTAG_MASK) != PTAG_OBJECT
        || slow_argc > 2u
        || vm->array_push_clean_epoch != vm->proto_epoch
        || vm->array_ctor_slot >= 256u, 0)) return 0;
    const uint8_t *ap_cell = cage + vm->array_proto;
    uint32_t ap_meta; memcpy(&ap_meta, ap_cell, 4);
    uint64_t live_ctor_v;
    if (__builtin_expect(!inline_read_own_slot(cage, ap_cell, ap_meta >> 16, vm->array_ctor_slot, &live_ctor_v)
        || live_ctor_v != (PTAG_OBJECT | (uint64_t)vm->array_ctor), 0)) return 0;

    uint8_t *arr = cage + (uint32_t)slow_this;
    uint64_t ahdr; memcpy(&ahdr, arr, 8);
    uint32_t ameta = (uint32_t)ahdr, alen = (uint32_t)(ahdr >> 32);
    uint32_t aproto, st_off, aprops;
    memcpy(&aproto, arr + 8, 4); memcpy(&st_off, arr + 12, 4); memcpy(&aprops, arr + 16, 4);
    uint32_t ek = ameta >> 16;
    if (__builtin_expect((ameta & (0xffu | FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY
        || aprops != 0u || aproto != vm->array_proto || ek > 1u || alen > 256u, 0)) return 0;

    uint32_t start = 0u;
    if (slow_argc >= 1u) {
        if (slow_args[0] == ETAG_UNDEFINED) start = 0u;
        else if (slow_args[0] < FIRST_TAG_BITS) {
            double d = u64_to_f64(slow_args[0]);
            if (isnan(d)) start = 0u;
            else if (d < 0.0) {
                double rel = (double)alen + trunc(d);
                start = (rel <= 0.0) ? 0u : (uint32_t)rel;
            } else if (d >= (double)alen) start = alen;
            else start = (uint32_t)trunc(d);
        } else return 0;
    }
    uint32_t del = 0u;
    if (slow_argc == 1u) {
        del = alen - start;
    } else if (slow_argc == 2u) {
        if (slow_args[1] == ETAG_UNDEFINED) del = 0u;
        else if (slow_args[1] < FIRST_TAG_BITS) {
            double d = u64_to_f64(slow_args[1]);
            if (isnan(d) || d <= 0.0) del = 0u;
            else if (d >= (double)(alen - start)) del = alen - start;
            else del = (uint32_t)trunc(d);
        } else return 0;
    }
    if (del == 0u) {
        if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < 56u) return 0;
        uint32_t sva_off = vm->nursery_ptr, out_off = sva_off + 32u;
        vm->nursery_ptr = out_off + 24u;
        uint8_t *sva = cage + sva_off, *oa = cage + out_off;
        uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | (4ull << 32), sw1 = 0ull;
        uint64_t se = (uint64_t)SV_EMPTY | ((uint64_t)SV_EMPTY << 32);
        memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8); memcpy(sva + 16, &se, 8); memcpy(sva + 24, &se, 8);
        uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16)), aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32), aw2 = ((uint64_t)vm->empty_shape_id) << 32;
        memcpy(oa, &aw0, 8); memcpy(oa + 8, &aw1, 8); memcpy(oa + 16, &aw2, 8);
        *out_res = PTAG_OBJECT | (uint64_t)out_off;
        return 1;
    }
    if (st_off == 0u) return 0;
    uint8_t *st = cage + st_off;
    uint32_t st_len; memcpy(&st_len, st + 8, 4);
    if (st_len < alen) return 0;
    uint32_t cap = (del < 4u) ? 4u : del;
    uint32_t tail = alen - (start + del);
    uint32_t new_len = alen - del;
    if (ek == 0u) {
        uint32_t da_sz = (16u + cap * 8u + 7u) & ~7u;
        if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < da_sz + 24u) return 0;
        uint32_t da_off = vm->nursery_ptr, out_off = da_off + da_sz;
        vm->nursery_ptr = out_off + 24u;
        uint8_t *da = cage + da_off, *oa = cage + out_off;
        uint64_t dw0 = (uint64_t)CELL_DOUBLE_ARRAY | ((uint64_t)cap << 32), dw1 = (uint64_t)del;
        memcpy(da, &dw0, 8); memcpy(da + 8, &dw1, 8);
        double *src_d = (double *)(st + 16);
        memcpy(da + 16, src_d + start, (size_t)del * 8u);
        if (tail > 0u) memmove(src_d + start, src_d + start + del, (size_t)tail * 8u);
        memcpy(st + 8, &new_len, 4); memcpy(arr + 4, &new_len, 4);
        uint64_t aw0 = (uint64_t)CELL_ARRAY | ((uint64_t)del << 32), aw1 = (uint64_t)vm->array_proto | ((uint64_t)da_off << 32), aw2 = ((uint64_t)vm->empty_shape_id) << 32;
        memcpy(oa, &aw0, 8); memcpy(oa + 8, &aw1, 8); memcpy(oa + 16, &aw2, 8);
        *out_res = PTAG_OBJECT | (uint64_t)out_off;
        return 1;
    }
    uint32_t *src_s = (uint32_t *)(st + 16);
    for (uint32_t i = start; i < start + del; i++) {
        if (src_s[i] == SV_EMPTY) return 0;
    }
    uint32_t sva_sz = (16u + cap * 4u + 7u) & ~7u;
    if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sva_sz + 24u) return 0;
    uint32_t sva_off = vm->nursery_ptr, out_off = sva_off + sva_sz;
    vm->nursery_ptr = out_off + 24u;
    uint8_t *sva = cage + sva_off, *oa = cage + out_off;
    uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)cap << 32), sw1 = (uint64_t)del;
    memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8);
    memcpy(sva + 16, src_s + start, (size_t)del * 4u);
    uint32_t emp = SV_EMPTY;
    for (uint32_t i = del; i < cap; i++) memcpy(sva + 16 + (size_t)i * 4u, &emp, 4);
    if (tail > 0u) memmove(src_s + start, src_s + start + del, (size_t)tail * 4u);
    for (uint32_t i = new_len; i < alen; i++) src_s[i] = SV_EMPTY;
    memcpy(st + 8, &new_len, 4); memcpy(arr + 4, &new_len, 4);
    uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16)) | ((uint64_t)del << 32), aw1 = (uint64_t)vm->array_proto | ((uint64_t)sva_off << 32), aw2 = ((uint64_t)vm->empty_shape_id) << 32;
    memcpy(oa, &aw0, 8); memcpy(oa + 8, &aw1, 8); memcpy(oa + 16, &aw2, 8);
    *out_res = PTAG_OBJECT | (uint64_t)out_off;
    return 1;
}

/*
 * Exact decimal formatting for clean finite floats with 1..=2 decimal places (e.g. `19.95`, `42.5`),
 * verified by exact IEEE-754 round-trip (`(double)scaled / 100.0 == fabs(d)`).
 * Guarantees bit-identical ECMAScript `Number::toString` output without libc `snprintf` / Rust FFI!
 */
static inline uint32_t w23_fmt_clean_dec2(double d, uint8_t buf[24]) {
    if (!isfinite(d)) return 0u;
    double ad = fabs(d);
    if (!(ad > 0.0 && ad < 1e12)) return 0u;
    double s100 = floor(ad * 100.0 + 0.5);
    if (s100 < 1.0 || s100 >= 1e14) return 0u;
    uint64_t u = (uint64_t)s100;
    /* Require exact round-trip to IEEE-754 f64 AND ensure 1-decimal isn't shorter unless verified below. */
    uint64_t ip = u / 100ull;
    uint32_t fp = (uint32_t)(u % 100ull);
    if (fp == 0u) return 0u;
    if ((fp % 10u) == 0u) {
        if ((double)(u / 10ull) / 10.0 != ad) return 0u;
    } else {
        if ((double)u / 100.0 != ad) return 0u;
    }
    uint32_t pos = 0u;
    if (d < 0.0) buf[pos++] = '-';
    uint8_t tmp[20];
    uint32_t n = 0u;
    do { tmp[n++] = (uint8_t)('0' + (ip % 10ull)); ip /= 10ull; } while (ip != 0ull);
    while (n > 0u) buf[pos++] = tmp[--n];
    buf[pos++] = '.';
    buf[pos++] = (uint8_t)('0' + (fp / 10u));
    if ((fp % 10u) != 0u) buf[pos++] = (uint8_t)('0' + (fp % 10u));
    return pos;
}

int ibex_try_string_ctor_f64_fast(VmState *vm, uint8_t *cage, uint64_t a0, uint64_t *out_res) {
    if (__builtin_expect(vm->gc_stress != 0u || a0 >= FIRST_TAG_BITS, 0)) return 0;
    uint8_t buf[32];
    uint32_t len = w23_fmt_clean_dec2(u64_to_f64(a0), buf);
#ifdef IBEX_JIT
    /* @ref LLP 0032.002#2.1 — keep fixed-point doubles on the non-collecting call path. */
    if (len == 0u && vm->jit_stubs != NULL) {
        extern uint32_t ibex_jit_format_decimal(double n, uint8_t buf[24], VmState *vm);
        memset(buf, 0, sizeof(buf));
        len = ibex_jit_format_decimal(u64_to_f64(a0), buf, vm);
    }
#else
    if (len == 0u) {
        extern uint32_t ibex_format_f64(double n, uint8_t buf[32], VmState *vm);
        memset(buf, 0, sizeof(buf));
        len = ibex_format_f64(u64_to_f64(a0), buf, vm);
    }
#endif
    if (len == 0u) return 0;
    uint32_t sz = (16u + len + 7u) & ~7u;
    if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sz) return 0;
    uint32_t off = vm->nursery_ptr; vm->nursery_ptr = off + sz;
    uint8_t *dst = cage + off;
    uint64_t h0 = (uint64_t)CELL_STRING_INLINE | ((uint64_t)len << 32);
    uint64_t h1 = (uint64_t)len << 32;
    uint64_t z = 0ull;
    memcpy(dst + sz - 8u, &z, 8);
    memcpy(dst, &h0, 8); memcpy(dst + 8, &h1, 8);
    memcpy(dst + 16, buf, len);
    *out_res = PTAG_STRING | (uint64_t)off;
    return 1;
}

int ibex_try_add_str_prim_fast(VmState *vm, uint8_t *cage, uint64_t a, uint64_t b, uint64_t *out_res) {
    if (__builtin_expect(vm->gc_stress != 0u, 0)) return 0;
    int a_str = ((a & PTAG_MASK) == PTAG_STRING);
    int b_str = ((b & PTAG_MASK) == PTAG_STRING);
    if (a_str == b_str) return 0;
    uint64_t sv_v = a_str ? a : b;
    uint64_t pv_v = a_str ? b : a;
    uint8_t nbuf[24];
    const uint8_t *ps = NULL;
    uint32_t pl = 0u;
    if (pv_v == ETAG_TRUE) { ps = (const uint8_t *)"true"; pl = 4u; }
    else if (pv_v == ETAG_FALSE) { ps = (const uint8_t *)"false"; pl = 5u; }
    else if (pv_v == ETAG_NULL) { ps = (const uint8_t *)"null"; pl = 4u; }
    else if (pv_v == ETAG_UNDEFINED) { ps = (const uint8_t *)"undefined"; pl = 9u; }
    else if (pv_v < FIRST_TAG_BITS) {
        pl = w23_fmt_clean_dec2(u64_to_f64(pv_v), nbuf);
        if (pl == 0u) return 0;
        ps = nbuf;
    } else {
        return 0;
    }
    const uint8_t *sc = cage + (uint32_t)sv_v;
    uint32_t sm; memcpy(&sm, sc, 4);
    if ((sm & FLAG_TWO_BYTE) != 0u) return 0;
    const uint8_t *sd; uint32_t sl, sb;
    if (!str_raw_view(vm, cage, sc, sm, &sd, &sl, &sb) || sl > 512u) return 0;
    uint32_t tot = sl + pl;
    uint32_t sz = (16u + tot + 7u) & ~7u;
    if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < sz) return 0;
    uint32_t off = vm->nursery_ptr; vm->nursery_ptr = off + sz;
    uint8_t *dst = cage + off;
    uint64_t w0 = (uint64_t)CELL_STRING_INLINE | ((uint64_t)tot << 32);
    uint64_t w1 = (uint64_t)tot << 32;
    uint64_t z = 0ull;
    memcpy(dst + sz - 8u, &z, 8);
    memcpy(dst, &w0, 8); memcpy(dst + 8, &w1, 8);
    if (a_str) {
        if (sl > 0u) memcpy(dst + 16, sd, sl);
        memcpy(dst + 16 + sl, ps, pl);
    } else {
        memcpy(dst + 16, ps, pl);
        if (sl > 0u) memcpy(dst + 16 + pl, sd, sl);
    }
    *out_res = PTAG_STRING | (uint64_t)off;
    return 1;
}


extern uint32_t ibex_slow_iter_extract_result(VmState *vm, uint64_t res, uint64_t *out) IBEX_COLD;

/*
 * Wave 24 pure-C `OP_ITER_CLOSE` trampoline for generator / custom closure iterators whose
 * shape has a cached own data `"return"` slot in `vm->by_val_get` under sentinel `0xFFFF_FFF7`.
 * Returns: 0 = fallback to `ibex_slow_iter_close`, 1 = closed cleanly, 2 = threw/OOM/budget.
 */
int ibex_try_iter_close_closure_fast(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    const uint8_t *ret_ip,
    uint64_t iter_v,
    uint32_t suppress,
    uint32_t *io_budget
) {
    if (__builtin_expect(vm->fuel_remaining_u64 != UINT64_MAX
        || vm->gc_stress != 0u
        || (iter_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    const uint8_t *it = cage + (uint32_t)iter_v;
    uint64_t ihdr; memcpy(&ihdr, it, 8);
    if (__builtin_expect(((uint32_t)ihdr & 0xffu) != CELL_OBJECT, 0)) return 0;
    uint32_t sh = (uint32_t)(ihdr >> 32);
    const ByValEntry *be = inline_by_val_get_raw_4way(vm->by_val_get, sh, 0xfffffff7u);
    if (__builtin_expect(be == NULL, 0)) return 0;
    uint64_t ret_v;
    if (!inline_read_own_slot(cage, it, (uint32_t)ihdr >> 16, be->slot_kind, &ret_v)) return 0;
    if (ret_v == ETAG_UNDEFINED || ret_v == ETAG_NULL) return 1;
    if (__builtin_expect((ret_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    const uint8_t *cl = cage + (uint32_t)ret_v;
    uint64_t cw0; memcpy(&cw0, cl, 8);
    if (__builtin_expect((uint8_t)cw0 != CELL_CLOSURE, 0)) return 0;
    uint32_t cl_mod; memcpy(&cl_mod, cl + OFF_CL_MOD_ID, 4);
    uint32_t cfid = (uint32_t)(cw0 >> 32);
    if (__builtin_expect(cl_mod != vm->cur_module_id || cfid >= vm->num_funcs, 0)) return 0;
    FuncExecMeta *cfm = &vm->funcs[cfid];
    if (__builtin_expect(cfm->code == NULL
        || (cfm->flags & FUNC_FLAG_CLASS_CTOR) != 0u
        || (cfm->aot_fn != NULL && vm->aot_depth >= IBEX_AOT_MAX_DEPTH), 0)) return 0;

    uint16_t cnregs = cfm->num_regs;
    CallFrame *cfp = fp + 1;
    uint64_t *cregs = fp->regs + fp->num_regs;
    if (__builtin_expect(cfp >= vm->frames_end
        || (size_t)(vm->reg_stack_end - cregs) < (size_t)cnregs, 0)) return 0;

    if (cnregs > 0u) fill_undef_regs(cregs, 0u, cnregs);
    cfp->saved_ip = NULL;
    cfp->saved_regs = NULL;
    cfp->saved_ics = NULL;
    cfp->regs = cregs;
    cfp->closure = ret_v;
    cfp->this_val = iter_v;
    uint64_t cfmeta = (uint64_t)cfid | ((uint64_t)cnregs << 32);
    memcpy(&cfp->fn_id, &cfmeta, 8);
    cfp->argc = 0u;
    cfp->mod_id = cl_mod;

    CallFrame *prev_entry_fp = vm->entry_fp;
    const uint8_t *prev_cur_ip = vm->cur_ip;
    uint32_t budget = *io_budget;

    vm->fp = cfp;
    vm->entry_fp = cfp;
    vm->cur_ip = cfm->code;
    vm->status = DISPATCH_OK;
    uint64_t res = ETAG_UNDEFINED;
    int32_t st;
    if (cfm->aot_fn != NULL) {
        vm->aot_depth++;
        vm->fuel_budget_left = budget;
        st = cfm->aot_fn(vm, cfp, &res);
        vm->aot_depth--;
        budget = vm->fuel_budget_left;
#ifdef IBEX_JIT
    } else if (vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
        IbexAotFn jf = vm->jit_fns[cfid];
        if (jf == NULL && vm->jit_hotness != NULL) {
            uint16_t hc = vm->jit_hotness[cfid];
            if (hc != 0xffffu && --vm->jit_hotness[cfid] == 0u) {
                vm->fp = fp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                jf = ibex_slow_jit_compile(vm, cfid);
                cage = vm->cage_base;
                budget = vm->fuel_budget_left;
                vm->fp = cfp;
            }
        }
        if (jf != NULL) {
            vm->jit_depth++;
            vm->fuel_budget_left = budget;
            st = jf(vm, cfp, &res);
            vm->jit_depth--;
            budget = vm->fuel_budget_left;
        } else {
            st = ibex_dispatch_enter(vm, cfm->code, cregs, cage, cfm->ics, budget);
            res = vm->return_val;
            budget = vm->fuel_budget_left;
        }
#endif
    } else {
        st = ibex_dispatch_enter(vm, cfm->code, cregs, cage, cfm->ics, budget);
        res = vm->return_val;
        budget = vm->fuel_budget_left;
    }
    vm->entry_fp = prev_entry_fp;
    vm->fp = fp;
    vm->cur_ip = prev_cur_ip;
    *io_budget = budget;
    if (__builtin_expect(st == DISPATCH_THROW && suppress != 0u, 0)) {
        vm->status = DISPATCH_OK;
        vm->exception = ETAG_UNDEFINED;
        return 1;
    }
    if (__builtin_expect(st != DISPATCH_OK, 0)) {
        vm->status = st;
        return 2;
    }
    if (__builtin_expect(suppress == 0u && (res & PTAG_MASK) != PTAG_OBJECT, 0)) {
        vm->fp = fp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
        uint64_t dummy = ETAG_UNDEFINED;
        (void)ibex_slow_iter_extract_result(vm, res, &dummy);
        *io_budget = vm->fuel_budget_left;
        return 2;
    }
    return 1;
}

/*
 * Wave 24 pure-C `ArrayAppendIterable(411)` fast path for:
 *   - Clean `CELL_MAP` (`[...map]`, e.g. GraphQL `variableDefinitions`) -> single nursery bump of `[k, v]` pairs!
 *   - Clean `CELL_SET` (`[...set]`) -> single nursery bump of values!
 *   - Generator / self-iterator (`[...this.#e()]` in Prettier `AstPath.ancestors`) -> pure-C `.next()` loop!
 * Returns: 0 = fallback to `ibex_slow_call_builtin`, 1 = done, 2 = threw/OOM/budget.
 */
int ibex_try_array_append_iterable_w24(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    const uint8_t *ret_ip,
    uint64_t dst_v,
    uint64_t src_v,
    uint32_t *io_budget
) {
    if (__builtin_expect(vm->gc_stress != 0u
        || vm->fuel_remaining_u64 != UINT64_MAX
        || (dst_v & PTAG_MASK) != PTAG_OBJECT
        || (src_v & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;

    uint32_t dst_off = (uint32_t)dst_v;
    uint8_t *dst = cage + dst_off;
    uint64_t dhdr; memcpy(&dhdr, dst, 8);
    uint32_t dmeta = (uint32_t)dhdr, dlen = (uint32_t)(dhdr >> 32), dek = dmeta >> 16;
    uint32_t dproto, dst_st, dprops;
    memcpy(&dproto, dst + 8, 4); memcpy(&dst_st, dst + 12, 4); memcpy(&dprops, dst + 16, 4);
    if (__builtin_expect((dmeta & (0xffu | FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY
        || dprops != 0u || dproto != vm->array_proto
        || (dek != 1u && !(dek == 0u && dlen == 0u)), 0)) return 0;

    const uint8_t *src = cage + (uint32_t)src_v;
    uint64_t shdr; memcpy(&shdr, src, 8);
    uint32_t skind = (uint32_t)shdr & 0xffu;

    /* Case 1: clean `CELL_MAP` or `CELL_SET` (`[...map]` / `[...set]`). */
    if ((skind == CELL_MAP || skind == CELL_SET)
        && vm->iter_proto_clean_epoch == vm->proto_epoch && vm->proto_epoch != 0u) {
        uint32_t sproto, sprops, ent_off;
        memcpy(&sproto, src + 8, 4);
        memcpy(&ent_off, src + 12, 4);
        memcpy(&sprops, src + 16, 4);
        if (sprops != 0u) return 0;
        int proto_ok = (skind == CELL_MAP) ? (sproto == vm->map_proto) : (sproto == vm->set_proto);
        if (!proto_ok && skind == CELL_MAP && sproto != 0u) {
            const uint8_t *po = cage + sproto;
            uint64_t phdr; memcpy(&phdr, po, 8);
            uint32_t pproto; memcpy(&pproto, po + 12, 4);
            if (((uint32_t)phdr & 0xffu) == CELL_OBJECT && pproto == vm->map_proto) {
                const ByValEntry *be = inline_by_val_get_raw_4way(vm->by_val_get, (uint32_t)(phdr >> 32), 0xfffffffcu);
                if (be != NULL && (be->slot_kind >> 24) == PIC_ABSENT) proto_ok = 1;
            }
        }
        if (!proto_ok) return 0;
        uint32_t slive = (uint32_t)(shdr >> 32);
        if (slive == 0u) return 1;
        if (slive > 128u || ent_off == 0u || dlen + slive > 256u) return 0;
        const uint8_t *ent = cage + ent_off;
        uint32_t ecap, elen; memcpy(&ecap, ent + 4, 4); memcpy(&elen, ent + 8, 4);
        if (elen > ecap || elen > 512u) return 0;
        const uint32_t *eslots = (const uint32_t *)(ent + 16);
        uint32_t stride = (skind == CELL_SET) ? 1u : 2u;
        uint32_t nlen = dlen + slive;
        uint32_t ncap = 8u;
        while (ncap < nlen) ncap <<= 1;
        uint32_t st_sz = (16u + ncap * 4u + 7u) & ~7u;
        uint32_t pair_bytes = (skind == CELL_MAP) ? (slive * 48u) : 0u;
        if (vm->nursery_end < vm->nursery_ptr || vm->nursery_end - vm->nursery_ptr < st_sz + pair_bytes) return 0;

        uint32_t old_slen = 0u;
        const uint32_t *old_ds = NULL;
        if (dlen > 0u) {
            if (dst_st == 0u) return 0;
            memcpy(&old_slen, cage + dst_st + 8, 4);
            if (old_slen > dlen) old_slen = dlen;
            old_ds = (const uint32_t *)(cage + dst_st + 16);
        }
        uint32_t np = vm->nursery_ptr;
        uint32_t pcur = np + st_sz;
        uint32_t out_svs[128];
        uint32_t cnt = 0u;
        for (uint32_t i = 0u; i + stride <= elen; i += stride) {
            if (eslots[i] == SV_EMPTY) continue;
            if (cnt >= slive) return 0;
            if (skind == CELL_MAP) {
                uint32_t sv_off = pcur, ar_off = pcur + 24u;
                pcur += 48u;
                uint8_t *sva = cage + sv_off, *ar = cage + ar_off;
                uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | (2ull << 32), sw1 = 2ull;
                uint64_t sw2 = (uint64_t)eslots[i] | ((uint64_t)eslots[i + 1u] << 32);
                memcpy(sva, &sw0, 8); memcpy(sva + 8, &sw1, 8); memcpy(sva + 16, &sw2, 8);
                uint64_t aw0 = (uint64_t)(CELL_ARRAY | (1u << 16)) | (2ull << 32);
                uint64_t aw1 = (uint64_t)vm->array_proto | ((uint64_t)sv_off << 32);
                uint64_t aw2 = ((uint64_t)vm->empty_shape_id) << 32;
                memcpy(ar, &aw0, 8); memcpy(ar + 8, &aw1, 8); memcpy(ar + 16, &aw2, 8);
                out_svs[cnt++] = ar_off | STAG_OBJECT;
            } else {
                out_svs[cnt++] = eslots[i];
            }
        }
        if (cnt != slive) return 0;
        vm->nursery_ptr = pcur;
        uint8_t *nst = cage + np;
        uint64_t sw0 = (uint64_t)CELL_SV_ARRAY | ((uint64_t)ncap << 32), sw1 = (uint64_t)nlen;
        memcpy(nst, &sw0, 8); memcpy(nst + 8, &sw1, 8);
        uint32_t *nds = (uint32_t *)(nst + 16);
        if (old_slen > 0u) memcpy(nds, old_ds, (size_t)old_slen * 4u);
        for (uint32_t i = old_slen; i < dlen; i++) nds[i] = SV_EMPTY;
        memcpy(nds + dlen, out_svs, (size_t)cnt * 4u);
        for (uint32_t i = nlen; i < ncap; i++) nds[i] = SV_EMPTY;
        uint32_t nmeta = (dmeta & 0x0000ffffu) | (1u << 16);
        memcpy(dst, &nmeta, 4); memcpy(dst + 4, &nlen, 4); memcpy(dst + 12, &np, 4);
        check_write_barrier(vm, cage, dst_off, np);
        return 1;
    }

    /* Case 2: generator / self-iterator (`[...this.#e()]`). */
    if (skind != CELL_OBJECT || vm->iter_result_shape == 0u) return 0;
    uint32_t sh = (uint32_t)(shdr >> 32);
    const ByValEntry *be_it = inline_by_val_get_raw_4way(vm->by_val_get, sh, 0xfffffff8u);
    const ByValEntry *be_nx = inline_by_val_get_raw_4way(vm->by_val_get, sh, 0xfffffff6u);
    if (__builtin_expect(be_it == NULL || be_nx == NULL, 0)) return 0;
    uint32_t sicap = (uint32_t)shdr >> 16;
    uint64_t nx_fn_v;
    if (!inline_read_own_slot(cage, src, sicap, be_nx->slot_kind, &nx_fn_v)
        || (nx_fn_v & PTAG_MASK) != PTAG_OBJECT) return 0;
    if (be_it->slot_kind == 0xffffffffu) {
        uint32_t sproto;
        memcpy(&sproto, src + 12, 4);
        if (__builtin_expect(sproto != be_it->new_shape_id || sproto == 0u, 0)) return 0;
    } else {
        uint64_t it_fn_v;
        if (!inline_read_own_slot(cage, src, sicap, be_it->slot_kind, &it_fn_v)
            || (it_fn_v & PTAG_MASK) != PTAG_OBJECT) return 0;
        const uint8_t *icl = cage + (uint32_t)it_fn_v;
        uint64_t icw0; memcpy(&icw0, icl, 8);
        uint32_t icmod; memcpy(&icmod, icl + OFF_CL_MOD_ID, 4);
        if ((uint8_t)icw0 != CELL_CLOSURE
            || (((icmod << 16) | ((uint32_t)(icw0 >> 32) & 0xffffu)) != be_it->new_shape_id)) return 0;
    }
    const uint8_t *ncl = cage + (uint32_t)nx_fn_v;
    uint64_t ncw0; memcpy(&ncw0, ncl, 8);
    uint32_t nmod; memcpy(&nmod, ncl + OFF_CL_MOD_ID, 4);
    uint32_t nfid = (uint32_t)(ncw0 >> 32);
    if ((uint8_t)ncw0 != CELL_CLOSURE || nmod != vm->cur_module_id || nfid >= vm->num_funcs) return 0;
    FuncExecMeta *nfm = &vm->funcs[nfid];
    if (nfm->code == NULL || (nfm->flags & FUNC_FLAG_CLASS_CTOR) != 0u
        || (nfm->aot_fn != NULL && vm->aot_depth >= IBEX_AOT_MAX_DEPTH)) return 0;

    uint16_t nnregs = nfm->num_regs;
    if (__builtin_expect(fp + 2 >= vm->frames_end
        || (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) < 3u + (size_t)nnregs, 0)) return 0;

    /* Root (dst, iter, next_fn) on a synthetic holder frame while stepping generator! */
    uint64_t *hregs = fp->regs + fp->num_regs;
    hregs[0] = dst_v;
    hregs[1] = src_v;
    hregs[2] = nx_fn_v;
    CallFrame *hfp = fp + 1;
    hfp->saved_ip = ret_ip;
    hfp->saved_regs = fp->regs;
    hfp->saved_ics = NULL;
    hfp->regs = hregs;
    hfp->closure = fp->closure;
    hfp->this_val = fp->this_val;
    uint64_t hfmeta = (uint64_t)fp->fn_id | (3ull << 32);
    memcpy(&hfp->fn_id, &hfmeta, 8);
    hfp->argc = 0u;
    hfp->mod_id = fp->mod_id;

    CallFrame *cfp = hfp + 1;
    uint64_t *cregs = hregs + 3;
    CallFrame *prev_entry_fp = vm->entry_fp;
    const uint8_t *prev_cur_ip = vm->cur_ip;
    uint32_t budget = *io_budget;

    for (uint32_t step = 0u; step < 512u; step++) {
        if (nnregs > 0u) fill_undef_regs(cregs, 0u, nnregs);
        cfp->saved_ip = NULL;
        cfp->saved_regs = NULL;
        cfp->saved_ics = NULL;
        cfp->regs = cregs;
        cfp->closure = hregs[2];
        cfp->this_val = hregs[1];
        uint64_t cfmeta = (uint64_t)nfid | ((uint64_t)nnregs << 32);
        memcpy(&cfp->fn_id, &cfmeta, 8);
        cfp->argc = 0u;
        cfp->mod_id = nmod;

        vm->fp = cfp;
        vm->entry_fp = cfp;
        vm->cur_ip = nfm->code;
        vm->status = DISPATCH_OK;
        uint64_t res = ETAG_UNDEFINED;
        int32_t st;
        if (nfm->aot_fn != NULL) {
            vm->aot_depth++;
            vm->fuel_budget_left = budget;
            st = nfm->aot_fn(vm, cfp, &res);
            vm->aot_depth--;
            budget = vm->fuel_budget_left;
#ifdef IBEX_JIT
        } else if (vm->jit_fns != NULL && vm->jit_depth < IBEX_AOT_MAX_DEPTH) {
            IbexAotFn jf = vm->jit_fns[nfid];
            if (jf == NULL && vm->jit_hotness != NULL) {
                uint16_t hc = vm->jit_hotness[nfid];
                if (hc != 0xffffu && --vm->jit_hotness[nfid] == 0u) {
                    vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                    jf = ibex_slow_jit_compile(vm, nfid);
                    cage = vm->cage_base;
                    budget = vm->fuel_budget_left;
                    cfp->closure = hregs[2];
                    cfp->this_val = hregs[1];
                    vm->fp = cfp;
                }
            }
            if (jf != NULL) {
                vm->jit_depth++;
                vm->fuel_budget_left = budget;
                st = jf(vm, cfp, &res);
                vm->jit_depth--;
                budget = vm->fuel_budget_left;
            } else {
                st = ibex_dispatch_enter(vm, nfm->code, cregs, cage, nfm->ics, budget);
                res = vm->return_val;
                budget = vm->fuel_budget_left;
            }
#endif
        } else {
            st = ibex_dispatch_enter(vm, nfm->code, cregs, cage, nfm->ics, budget);
            res = vm->return_val;
            budget = vm->fuel_budget_left;
        }
        if (__builtin_expect(st != DISPATCH_OK, 0)) {
            vm->status = st;
            vm->entry_fp = prev_entry_fp; vm->fp = fp; vm->cur_ip = prev_cur_ip;
            *io_budget = budget;
            return 2;
        }
        cage = vm->cage_base;
        uint64_t step_val = ETAG_UNDEFINED;
        int is_done = 0;
        if (__builtin_expect((res & PTAG_MASK) == PTAG_OBJECT, 1)) {
            const uint8_t *ro = cage + (uint32_t)res;
            uint64_t rhdr; memcpy(&rhdr, ro, 8);
            if (__builtin_expect(((uint32_t)rhdr & 0xffu) == CELL_OBJECT
                && (uint32_t)(rhdr >> 32) == vm->iter_result_shape
                && ((uint32_t)rhdr >> 16) >= 2u, 1)) {
                uint32_t val_sv, done_sv;
                memcpy(&val_sv, ro + 16, 4);
                memcpy(&done_sv, ro + 20, 4);
                if (done_sv == SV_TRUE) {
                    is_done = 1;
                } else if (done_sv == SV_FALSE) {
                    step_val = (val_sv == SV_EMPTY) ? ETAG_UNDEFINED : unpack_sv(cage, val_sv);
                } else {
                    uint64_t dv = (done_sv == SV_EMPTY) ? ETAG_UNDEFINED : unpack_sv(cage, done_sv);
                    if (inline_truthy(vm, cage, dv)) is_done = 1;
                    else step_val = (val_sv == SV_EMPTY) ? ETAG_UNDEFINED : unpack_sv(cage, val_sv);
                }
            } else {
                vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                uint32_t d = ibex_slow_iter_extract_result(vm, res, &step_val);
                cage = vm->cage_base; budget = vm->fuel_budget_left;
                if (vm->status != DISPATCH_OK) {
                    vm->entry_fp = prev_entry_fp; vm->fp = fp; vm->cur_ip = prev_cur_ip;
                    *io_budget = budget;
                    return 2;
                }
                is_done = (d != 0u);
            }
        } else {
            vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
            uint32_t d = ibex_slow_iter_extract_result(vm, res, &step_val);
            cage = vm->cage_base; budget = vm->fuel_budget_left;
            if (vm->status != DISPATCH_OK) {
                vm->entry_fp = prev_entry_fp; vm->fp = fp; vm->cur_ip = prev_cur_ip;
                *io_budget = budget;
                return 2;
            }
            is_done = (d != 0u);
        }
        if (is_done) {
            vm->entry_fp = prev_entry_fp; vm->fp = fp; vm->cur_ip = prev_cur_ip;
            *io_budget = budget;
            return 1;
        }
        /* Push `step_val` into `hregs[0]` (`dst`) via fast C array push, falling back to `ibex_slow_array_push`. */
        uint32_t cur_dst_off = (uint32_t)hregs[0];
        uint8_t *cdst = cage + cur_dst_off;
        uint64_t cdh; memcpy(&cdh, cdst, 8);
        uint32_t cdm = (uint32_t)cdh, cdl = (uint32_t)(cdh >> 32), cdek = cdm >> 16, cdst_o;
        memcpy(&cdst_o, cdst + 12, 4);
        int pushed = 0;
        if (cdek == 1u && cdst_o != 0u) {
            uint8_t *dst_st_p = cage + cdst_o;
            uint32_t cap; memcpy(&cap, dst_st_p + 4, 4);
            uint32_t sv;
            if (cdl < cap && try_pack_sv_fast(vm, cage, step_val, &sv)) {
                memcpy(dst_st_p + 16 + (size_t)cdl * 4u, &sv, 4);
                check_write_barrier(vm, cage, cdst_o, sv);
                uint32_t nl = cdl + 1u;
                memcpy(dst_st_p + 8, &nl, 4); memcpy(cdst + 4, &nl, 4);
                pushed = 1;
            }
        }
        if (!pushed) {
            if (ibex_try_array_push_grow_1(vm, cage, cur_dst_off, cdst, cdm, cdl, cdst_o, step_val)) {
                pushed = 1;
            } else {
                vm->fp = hfp; vm->cur_ip = ret_ip; vm->fuel_budget_left = budget;
                int32_t err = ibex_slow_array_push(vm, hregs[0], step_val);
                cage = vm->cage_base; budget = vm->fuel_budget_left;
                if (err != 0 || vm->status != DISPATCH_OK) {
                    vm->entry_fp = prev_entry_fp; vm->fp = fp; vm->cur_ip = prev_cur_ip;
                    *io_budget = budget;
                    return 2;
                }
            }
        }
    }
    vm->entry_fp = prev_entry_fp; vm->fp = fp; vm->cur_ip = prev_cur_ip;
    *io_budget = budget;
    return 0;
}

/*
 * Wave 24 pure-C `Function.prototype.apply(arr, [cb, thisArg?])` trampoline for Array HOFs
 * (`findLast(277)` in Prettier `nr3`, plus `map/filter/reduce/forEach/some/every/find/findIndex`).
 * Returns: 0 = bail, 1 = completed (*out_res set), 2 = threw/OOM/budget.
 */
int ibex_try_fn_apply_hof_fast(
    VmState *vm,
    uint8_t *cage,
    CallFrame *fp,
    const uint8_t *ret_ip,
    uint64_t target,
    const uint64_t *call_args,
    uint32_t call_argc,
    uint32_t *io_budget,
    uint64_t *out_res
) {
    if (__builtin_expect(vm->fuel_remaining_u64 != UINT64_MAX || call_argc != 2u
        || (target & PTAG_MASK) != PTAG_OBJECT
        || (call_args[0] & PTAG_MASK) != PTAG_OBJECT
        || (call_args[1] & PTAG_MASK) != PTAG_OBJECT, 0)) return 0;
    const uint8_t *tc = cage + (uint32_t)target;
    uint64_t thdr; memcpy(&thdr, tc, 8);
    if (((uint32_t)thdr & 0xffu) != CELL_NATIVE_FN) return 0;
    uint32_t tbid = (uint32_t)(thdr >> 32);
    if (!((tbid >= BID_ARRAY_MAP && tbid <= BID_ARRAY_FIND)
        || tbid == BID_ARRAY_FIND_INDEX || tbid == BID_ARRAY_FIND_LAST)) return 0;
    const uint8_t *al = cage + (uint32_t)call_args[1];
    uint64_t ahdr; memcpy(&ahdr, al, 8);
    uint32_t ameta = (uint32_t)ahdr, alen = (uint32_t)(ahdr >> 32), ek = ameta >> 16;
    uint32_t aproto, st_off, aprops;
    memcpy(&aproto, al + 8, 4); memcpy(&st_off, al + 12, 4); memcpy(&aprops, al + 16, 4);
    if ((ameta & (0xffu | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY
        || aprops != 0u || aproto != vm->array_proto
        || alen < 1u || alen > 2u || ek != 1u || st_off == 0u) return 0;
    uint32_t st_len; memcpy(&st_len, cage + st_off + 8, 4);
    if (alen > st_len) return 0;
    uint64_t uargs[2];
    const uint32_t *sp = (const uint32_t *)(cage + st_off + 16);
    for (uint32_t i = 0u; i < alen; i++) {
        if (sp[i] == SV_EMPTY) return 0;
        uargs[i] = unpack_sv(cage, sp[i]);
    }
    extern int ibex_try_array_hof_fast(VmState *, uint8_t *, CallFrame *, const uint8_t *, uint32_t, uint64_t, const uint64_t *, uint32_t, uint32_t *, uint64_t *);
    /* @ref LLP 0001#8 — mirror apply_arg_count before any callback, including throws.
     * Only a pre-callback refusal hands the charge back to Rust. */
    uint64_t before = vm->fuel_spent;
    vm->fuel_spent = before > UINT64_MAX - alen ? UINT64_MAX : before + alen;
    int status = ibex_try_array_hof_fast(vm, cage, fp, ret_ip, tbid, call_args[0], uargs, alen, io_budget, out_res);
    if (status == 0) vm->fuel_spent = before;
    return status;
}


/* Out-of-line `by_val_get`-backed fast check for `str in obj` on ordinary `CELL_OBJECT`
 * (kept out-of-line from `ibex_dispatch_enter` so `fp` stays in a callee-saved register!). */
int ibex_try_in_obj_str_fast(
    const VmState *vm,
    uint8_t *cage,
    uint64_t kv,
    uint64_t ov,
    uint64_t *out_res
) {
    if (__builtin_expect((ov & PTAG_MASK) == PTAG_OBJECT && (kv & PTAG_MASK) == PTAG_STRING, 1)) {
        const uint8_t *o = cage + (uint32_t)ov;
        uint64_t ohdr; memcpy(&ohdr, o, 8);
        if (__builtin_expect(((uint32_t)ohdr & 0xffu) == CELL_OBJECT, 1)) {
            uint32_t sh = (uint32_t)(ohdr >> 32);
            const ByValEntry *be = inline_by_val_lookup_2way(vm, cage, vm->by_val_get, sh, (uint32_t)kv);
            if (__builtin_expect(be != NULL, 1)) {
                uint32_t bk = be->slot_kind >> 24;
                if (bk == PIC_OWN_INLINE || bk == PIC_PROTO_INLINE || bk == PIC_PROTO_OVERFLOW
                    || bk == PIC_OWN_GETTER || bk == PIC_PROTO_GETTER) {
                    *out_res = ETAG_TRUE;
                    return 1;
                }
                if (bk == PIC_ABSENT && be->new_shape_id == 0u) {
                    *out_res = ETAG_FALSE;
                    return 1;
                }
            } else if (__builtin_expect(sh != 0u && sh == vm->null_proto_shape_id, 0)) {
                uint32_t op; memcpy(&op, o + 12, 4);
                if (op == 0u) {
                    *out_res = ETAG_FALSE;
                    return 1;
                }
            }
        }
    }
    return 0;
}
