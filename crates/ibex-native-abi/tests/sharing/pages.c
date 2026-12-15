#include "inbox.h"
#include "indexer.h"

static const uint8_t text[] = "Olá\0🚲";
static IbexTypedSlab *source;

/* Coupled alternative. Read the producer's owner directly, index it and
 * send only the requested 15 records to JS as positional IBW1 fields. */
static int32_t window(const IbexWireSliceC *input, IbexWireOut *out) {
    if (!source || input->len != 4) return -1;
    size_t start = ibex_row_load(input->data, 4);
    if (start > 4096-15) return -1;
    uint8_t bytes[4 + 15*(4 + 4 + sizeof(text)-1 + 8 + 1 + 8)];
    ibex_row_store(bytes, 4, 15);
    uint8_t *p = bytes+4;
    for (size_t i=start; i<start+15; i++) {
        uint32_t seq;
        IbexUtf8 body;
        double score;
        int64_t key;
        uint8_t active;
        if (!indexer_Message_seq(source,i,&seq) || !indexer_Message_body(source,i,&body)
            || body.len != sizeof(text)-1 || !indexer_Message_score(source,i,&score)
            || !indexer_Message_active(source,i,&active) || !indexer_Message_key(source,i,&key)) return -1;
        if (i == start && (seq != start || memcmp(body.ptr, text, body.len))) return -1;
        ibex_row_store(p, 4, seq); p+=4;
        ibex_row_store(p, 4, body.len); p+=4;
        memcpy(p, body.ptr, body.len); p+=body.len;
        uint64_t bits;
        memcpy(&bits, &score, 8);
        ibex_row_store(p, 8, bits); p+=8;
        *p++ = active;
        ibex_row_store(p, 8, (uint64_t)key); p+=8;
    }
    return ibex_wire_out_write(out, bytes, sizeof bytes) ? 0 : -1;
}

static int32_t add(void *user, uint16_t op, const IbexCallContextC *ctx,
                   const IbexWireSliceC *input, IbexWireOut *out) {
    (void)user;
    (void)ctx;
    if (op == indexer_OP_window) return window(input, out);
    if (op != indexer_OP_add || input->slab_count != 1) return -1;
    const IbexTypedSlab *p = input->slab_items[0];
    uint32_t seq;
    IbexUtf8 body;
    if (!indexer_Message_seq(p, 80, &seq) || !indexer_Message_body(p, 80, &body) ||
        body.len != sizeof(text)-1 || memcmp(body.ptr, text, body.len) ||
        indexer_Message_seq(p, 4096, &seq)) return -1;
    uint8_t reply[4];
    ibex_row_store(reply, 4, seq);
    return ibex_wire_out_write(out, reply, sizeof reply) ? 0 : -1;
}

static IbexTypedSlab *pack(uint32_t count) {
    if (count > 4096) return NULL;
    inbox_Message *values = calloc(count, sizeof *values);
    if (!values) abort();
    for (uint32_t i=0; i<count; ++i) {
        values[i] = (inbox_Message){i, {text,sizeof(text)-1}, 0.25, 1, -(int64_t)i};
    }
    IbexTypedSlab *source = inbox_Message_build(values, count);
    free(values);
    if (!source) abort();
    return source;
}

static int32_t produce(void *user, uint16_t op, const IbexCallContextC *ctx,
                       const IbexWireSliceC *input, IbexWireOut *out) {
    (void)user;
    uint16_t idx;
    if (op == inbox_OP_sequence || op == inbox_OP_increment) {
        uint8_t reply[4];
        uint32_t v = op == inbox_OP_sequence ? (uint32_t)ctx->request_id
                                            : (uint32_t)ibex_row_load(input->data, 4) + 1u;
        ibex_row_store(reply, 4, v);
        return ibex_wire_out_write(out, reply, sizeof reply) ? 0 : -1;
    } else if (op == inbox_OP_messages) {
        idx = ibex_wire_out_push_slab_ref(out, source);
    } else if (op == inbox_OP_pack) {
        IbexTypedSlab *page = pack((uint32_t)ibex_row_load(input->data, 4));
        idx = ibex_wire_out_push_slab_ref(out, page);
        ibex_slab_release(page);
    } else if (op == inbox_OP_forward) {
        idx = ibex_wire_out_push_slab_ref(out, input->slab_items[0]);
    } else {
        idx = ibex_wire_out_push_bytes_ref(out, input->bytes_items[0]);
    }
    const uint8_t zero[] = {0, 0};
    return idx == 0 && ibex_wire_out_write(out, zero, 2) ? 0 : -1;
}

IbexNativeVTable c_indexer(void) {
    return (IbexNativeVTable){.abi_version=1, .schema_hash=indexer_SCHEMA_HASH, .invoke_sync=add};
}

IbexNativeVTable c_inbox(void) {
    source = pack(4096);
    return (IbexNativeVTable){.abi_version=1, .schema_hash=inbox_SCHEMA_HASH, .invoke_sync=produce};
}

void c_release(void) {
    ibex_slab_release(source);
    source = NULL;
}
