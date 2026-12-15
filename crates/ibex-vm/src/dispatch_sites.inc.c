/* Per-process counts for the single-module compact bytecode benchmark.
 * @ref LLP 0030.003#4-application-dispatch-sites — measured instruction offsets
 */
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct {
    const uint8_t *address;
    uint64_t executions;
    uint32_t function_id;
    uint32_t offset;
} DispatchSite;

enum { SITE_CAPACITY = 1u << 18 };
static DispatchSite sites[SITE_CAPACITY];
static unsigned occupied_sites;

static __attribute__((noinline)) void count_site(
    const VmState *vm, const CallFrame *frame, const uint8_t *address
) {
    if (frame->fn_id >= vm->num_funcs) return;
    uintptr_t start = (uintptr_t)vm->funcs[frame->fn_id].code;
    uintptr_t offset = (uintptr_t)address - start;
    if (offset > 16000000u) return;

    uintptr_t slot = ((uintptr_t)address * 2654435761u) & (SITE_CAPACITY - 1u);
    while (sites[slot].address && sites[slot].address != address) {
        slot = (slot + 1u) & (SITE_CAPACITY - 1u);
    }
    DispatchSite *site = &sites[slot];
    if (!site->address) {
        if (++occupied_sites == SITE_CAPACITY) {
            fputs("Dispatch site table exhausted\n", stderr);
            abort();
        }
        site->address = address;
        site->function_id = frame->fn_id;
        site->offset = (uint32_t)offset;
    }
    ++site->executions;
}

__attribute__((destructor)) static void dump_sites(void) {
    for (unsigned i = 0; i < SITE_CAPACITY; ++i) {
        const DispatchSite *site = &sites[i];
        if (site->executions) {
            fprintf(stderr, "%" PRIu32 " %" PRIu32 " %" PRIu64 "\n",
                    site->function_id, site->offset, site->executions);
        }
    }
}
