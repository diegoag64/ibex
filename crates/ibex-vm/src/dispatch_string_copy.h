/* @ref LLP 0024.002#2.1 — copy a nonempty fragment of at most 64 bytes.
 * Choose a constant width w with w <= n <= 2w. The head and tail may write
 * the same bytes twice in the fresh result, but never touch source padding. */
IBEX_ALWAYS_INLINE void copy_short_le64(uint8_t *d, const uint8_t *s, uint32_t n) {
    if (n >= 8u) {
        if (n < 16u) {
            memcpy(d, s, 8);
            memcpy(d + n - 8u, s + n - 8u, 8);
        } else if (n < 32u) {
            memcpy(d, s, 16);
            memcpy(d + n - 16u, s + n - 16u, 16);
        } else {
            memcpy(d, s, 32);
            memcpy(d + n - 32u, s + n - 32u, 32);
        }
    } else if (n >= 4u) {
        memcpy(d, s, 4);
        memcpy(d + n - 4u, s + n - 4u, 4);
    } else if (n >= 2u) {
        memcpy(d, s, 2);
        memcpy(d + n - 2u, s + n - 2u, 2);
    } else {
        d[0] = s[0];
    }
}
