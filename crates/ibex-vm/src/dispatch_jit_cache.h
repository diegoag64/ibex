/* JIT cache records shared with abi.rs.
 * @ref LLP 0032.002#2.4 — exact forwarding and constructor layout checks. */
#ifndef IBEX_DISPATCH_JIT_CACHE_H
#define IBEX_DISPATCH_JIT_CACHE_H

#include <stddef.h>
#include <stdint.h>

typedef struct { uint32_t shape, keys, method_slot, apply_slot, method, apply, target, final_shape; } ForwardEntry;
typedef struct { uint32_t enabled, valid, epoch, module; ForwardEntry entries[8]; } ForwardCache;
typedef struct { uint32_t callee, module, epoch, shape, owner_shape, field, array, method_slot,
                 method, push_slot, push, outer, inner, regs; } AppendPath;
_Static_assert(sizeof(AppendPath) == 56, "AppendPath size mismatch");
typedef struct { uint16_t enabled; uint8_t inline_child, value_list;
                 uint32_t module, function, shape, epoch, final_shape, values[8];
                 uint8_t nested, nested_ic, field, field_ic, args[4]; } MixedRecipe;
_Static_assert(sizeof(MixedRecipe) == 64, "MixedRecipe size mismatch");
_Static_assert(sizeof(ForwardCache) == 272, "ForwardCache size mismatch");

#if defined(__aarch64__) && defined(__ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__)
/* @ref LLP 0032.003#2.3 — matches LiteralCache in abi.rs. */
typedef struct {
    uint32_t module, backing;
    uint16_t template_id;
    uint8_t arrays, pairs, concat;
} LiteralCache;
_Static_assert(sizeof(LiteralCache) == 16, "LiteralCache size mismatch");
#elif defined(__x86_64__) && (defined(__unix__) || defined(__APPLE__))
struct PairProof {
    uint32_t constructor, initial, props, props_shape, prototype_slot, prototype;
    uint64_t header;
};
_Static_assert(sizeof(struct PairProof) == 32, "PairProof size mismatch");
_Static_assert(offsetof(struct PairProof, header) == 24, "PairProof header layout");
struct ForwardProof {
    uint32_t shape, target_arity, generation, constructor, props, props_shape, prototype_slot;
    uint32_t prototype, method_slot, method, apply_slot, apply, final_shape;
};
struct ParentMethods {
    uint32_t generation, epoch, module, caller, shape, first_slot, second_slot;
    uint32_t first_method, second_method, first_id, second_id, lens, input_shape;
    uint8_t sources[4], slots[5], owner, value, call_pc;
};
struct ParentLink {
    uint32_t generation, epoch, module, caller, owner, props, own_shape, parent_slot, base;
    uint32_t base_props, base_shape, native_slot, native, id, global, global_shape, storage, key;
};
struct NormalizedFields {
    uint32_t generation, operations, inputs[4][3];
    uint64_t result[3];
};

_Static_assert(sizeof(struct NormalizedFields) == 80, "NormalizedFields size mismatch");
_Static_assert(offsetof(struct NormalizedFields, result) == 56, "NormalizedFields result layout");
_Static_assert(sizeof(struct ParentLink) == 72, "ParentLink size mismatch");
_Static_assert(sizeof(struct ParentMethods) == 64, "ParentMethods size mismatch");
_Static_assert(sizeof(struct ForwardProof) == 52, "ForwardProof size mismatch");
_Static_assert(offsetof(struct ForwardProof, target_arity) == 4, "ForwardProof key layout");
#endif

#endif
