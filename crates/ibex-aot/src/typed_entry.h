/* @ref LLP 0024#11-typed-tier-2026-12-12 — how the ordinary code of a method reaches its graph.
   A refill of fuel at a loop shows that the method does long loops. The word is the initializer of
   the method, which AOT code leaves unused. It only affects speed: every path has the same effects,
   fuel and stack limit. */
#define TY_HOT(fm) ((fm).init_data == 1u)
static inline void ty_refill(FuncExecMeta *fm) {
    if (!fm->init_kind) fm->init_data = fm->init_data > 1u ? fm->init_data - 1u : 1u;
}
