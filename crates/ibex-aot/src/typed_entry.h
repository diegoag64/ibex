/* @ref LLP 0024#11-typed-tier-2026-12-12 — how the ordinary code of a function reaches its graph.
   A refill of fuel at a loop shows that the function does long loops. The word is the initializer of
   the function, which AOT code leaves unused. It only affects speed: every path has the same effects,
   fuel and stack limit. */
#define TY_HOT(fm) ((fm).init_data == 1u)
static inline void ty_refill(FuncExecMeta *fm) {
    if (!fm->init_kind) fm->init_data = fm->init_data > 1u ? fm->init_data - 1u : 1u;
}
/* Short recursive and indirect calls can use most of a slice without a
   refill in this frame. Sample them on entry too, using the same cooldown. */
static inline void ty_call(FuncExecMeta *fm) {
    if (!fm->init_kind && fm->init_data != 1u)
        fm->init_data = fm->init_data ? fm->init_data - 1u : 8u;
}
/* Typed registers hold raw slots, so a number box can have several owners.
   @ref LLP 0031.020#revised-ownership-boundary — such a module never updates boxes in place. */
#define AOT_SHARES_SLOTS 1
