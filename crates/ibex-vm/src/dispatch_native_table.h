/* @ref LLP 0001#3.4 — specialize the existing native router at build time.
 * Each including file defines the public name, parameters and arguments.
 * The current ID selects the handler. No site or realm retains a target. */
#ifdef IBEX_NATIVE_LEAVES
#define IBEX_NATIVE_BODY IBEX_ALWAYS_INLINE
#define IBEX_NATIVE_ROUTER IBEX_ALWAYS_INLINE int native_impl IBEX_NATIVE_PARAMETERS
IBEX_NATIVE_ROUTER;

/* Keep the public argument order. A tail call can leave all inputs in
 * their original registers. Inlining with a constant ID eliminates the
 * general switches and unrelated scratch space from this entry. */
#define IBEX_BUILTIN(id_) \
    static __attribute__((noinline)) int native_##id_ IBEX_NATIVE_PARAMETERS { \
        (void)bid; \
        return native_impl IBEX_NATIVE_ARGUMENTS(id_); \
    }
#include "ibex_builtin_ids.inc"
#undef IBEX_BUILTIN

int IBEX_NATIVE_NAME IBEX_NATIVE_PARAMETERS {
    typedef int (*Action) IBEX_NATIVE_PARAMETERS;
    static const Action actions[] = {
#define IBEX_BUILTIN(id_) [id_] = native_##id_,
#include "ibex_builtin_ids.inc"
#undef IBEX_BUILTIN
    };
    if (bid >= sizeof(actions) / sizeof(*actions) || !actions[bid]) return 0;
    return actions[bid] IBEX_NATIVE_ARGUMENTS(bid);
}
#else
#define IBEX_NATIVE_BODY static __attribute__((noinline))
#define IBEX_NATIVE_ROUTER int IBEX_NATIVE_NAME IBEX_NATIVE_PARAMETERS
#endif
