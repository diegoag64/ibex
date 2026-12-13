/* Common support for generated C11 page readers. Borrow spans only while the slab lives.
 * @ref LLP 0011.000#wire-and-layout — unaligned, little-endian IBSL rows. */
#ifndef IBEX_ROWS_H
#define IBEX_ROWS_H
#include "ibex_native_abi.h"
#include <stdlib.h>
#include <string.h>

typedef struct { const uint8_t *ptr; size_t len; } IbexUtf8;
#define IBEX_PAGE_MAX (16u * 1024u * 1024u)

static inline uint64_t ibex_row_load(const uint8_t *p, size_t n) {
    uint64_t x = 0;
    for (size_t i = 0; i < n; ++i) x |= (uint64_t)p[i] << (8 * i);
    return x;
}
static inline void ibex_row_store(uint8_t *p, size_t n, uint64_t x) {
    for (size_t i = 0; i < n; ++i) p[i] = (uint8_t)(x >> (8 * i));
}
static inline const uint8_t *ibex_row_at(const IbexTypedSlab *slab, uint64_t layout,
                                         uint32_t stride, size_t i) {
    const uint8_t *p = ibex_slab_bytes_ptr(slab);
    /* ibex_slab_from_bytes and ibex_rows_pack already checked the sections and pool. */
    if (!p || ibex_row_load(p+8, 8) != layout || ibex_row_load(p+28, 4) != stride ||
        ibex_row_load(p+32, 4) > 1 || i >= ibex_row_load(p+24, 4)) return NULL;
    return p + ibex_row_load(p+40, 4) + stride*i;
}
static inline int ibex_row_span(const IbexTypedSlab *slab, const uint8_t *field, IbexUtf8 *out) {
    const uint8_t *p = ibex_slab_bytes_ptr(slab);
    size_t off = ibex_row_load(field, 4), n = ibex_row_load(field+4, 4);
    size_t len = ibex_row_load(p+48, 4);
    const uint8_t *pool = p + ibex_row_load(p+44, 4);
    if (off > len || n > len-off ||
        (off < len && (pool[off] & 192) == 128) ||
        (off+n < len && (pool[off+n] & 192) == 128)) return 0;
    out->ptr = pool + off;
    out->len = n;
    return 1;
}
#endif
