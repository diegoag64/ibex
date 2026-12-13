/* @ref LLP 0011.000#ownership — synchronous Kotlin bridge, one borrow per call. */
#include "ibex_jni.h"
#include <stdlib.h>

#define JNI_FN(name) Java_dev_ibex_abi_NativePages_##name
#define PTR(x) ((void *)(intptr_t)(x))
#define LONG(x) ((jlong)(intptr_t)(x))

static void fail(JNIEnv *env) {
    if ((*env)->ExceptionCheck(env)) return;
    jclass error = (*env)->FindClass(env, "java/lang/IllegalStateException");
    if (error) (*env)->ThrowNew(env, error, "invalid native attachment or output limit");
}

JNIEXPORT jobject JNICALL JNI_FN(view)(JNIEnv *env, jclass cls, jlong ptr, jint kind) {
    (void)cls;
    const uint8_t *p;
    size_t n;
    switch (kind) {
    case 0: p = ibex_bytes_ptr(PTR(ptr)); n = ibex_bytes_len(PTR(ptr)); break;
    case 1: p = ibex_slab_bytes_ptr(PTR(ptr)); n = ibex_slab_bytes_len(PTR(ptr)); break;
    case 2: p = ibex_frame_ptr(PTR(ptr)); n = ibex_frame_byte_len(PTR(ptr)); break;
    default: fail(env); return NULL;
    }
    if (!p || n > INT32_MAX) { fail(env); return NULL; }
    /* The only consumers wrap this immediately in a private read-only view. */
    return (*env)->NewDirectByteBuffer(env, (void *)p, (jlong)n);
}

JNIEXPORT void JNICALL JNI_FN(push)(JNIEnv *env, jclass cls, jlong out, jint kind, jlong ptr) {
    (void)cls;
    uint16_t index = UINT16_MAX;
    switch (kind) {
    case 0: index = ibex_wire_out_push_bytes_ref(PTR(out), PTR(ptr)); break;
    case 1: index = ibex_wire_out_push_slab_ref(PTR(out), PTR(ptr)); break;
    case 2: index = ibex_wire_out_push_frame_ref(PTR(out), PTR(ptr)); break;
    }
    if (index == UINT16_MAX) fail(env);
}

JNIEXPORT void JNICALL JNI_FN(handle)(JNIEnv *env, jclass cls, jlong out,
                                      jint id, jint gen, jint tag, jint epoch) {
    (void)cls;
    IbexHandleC h = {(uint32_t)id, (uint32_t)gen, (uint16_t)tag, 0, (uint32_t)epoch};
    if (ibex_wire_out_push_handle(PTR(out), h) == UINT16_MAX) fail(env);
}

JNIEXPORT void JNICALL JNI_FN(write)(JNIEnv *env, jclass cls, jlong out,
                                     jbyteArray data, jboolean attachment) {
    (void)cls;
    jsize n = (*env)->GetArrayLength(env, data);
    if (n > (16 << 20)) { fail(env); return; }
    jbyte *buf = (*env)->GetByteArrayElements(env, data, NULL);
    if (!buf) return;
    int ok = attachment
        ? ibex_wire_out_push_bytes_copy(PTR(out), (const uint8_t *)buf, n) != UINT16_MAX
        : ibex_wire_out_write(PTR(out), (const uint8_t *)buf, n);
    (*env)->ReleaseByteArrayElements(env, data, buf, JNI_ABORT);
    if (!ok) fail(env);
}

JNIEXPORT jlong JNICALL JNI_FN(pack)(JNIEnv *env, jclass cls, jlong layout, jint stride,
                                     jbyteArray rows, jbyteArray pool, jint m) {
    (void)cls;
    jsize n = (*env)->GetArrayLength(env, rows);
    if (m < 0 || m > (*env)->GetArrayLength(env, pool)) return 0;
    if ((int64_t)n + m > (16 << 20)) return 0;
    jbyte *r = (*env)->GetByteArrayElements(env, rows, NULL);
    if (!r) return 0;
    jbyte *p = (*env)->GetByteArrayElements(env, pool, NULL);
    IbexTypedSlab *slab = NULL;
    if (p) {
        slab = ibex_rows_pack(layout, stride, (const uint8_t *)r, n, (const uint8_t *)p, m);
        (*env)->ReleaseByteArrayElements(env, pool, p, JNI_ABORT);
    }
    (*env)->ReleaseByteArrayElements(env, rows, r, JNI_ABORT);
    return LONG(slab);
}

JNIEXPORT jlong JNICALL JNI_FN(retain)(JNIEnv *env, jclass cls, jlong ptr) {
    (void)env; (void)cls;
    return LONG(ibex_slab_retain(PTR(ptr)));
}
JNIEXPORT void JNICALL JNI_FN(release)(JNIEnv *env, jclass cls, jlong ptr) {
    (void)env; (void)cls;
    ibex_slab_release(PTR(ptr));
}

typedef struct {
    JavaVM *vm;
    jobject adapter;
    jclass bridge;
    jmethodID sync, destroy;
} Binding;

static int32_t invoke(void *userdata, uint16_t op, const IbexCallContextC *ctx,
                      const IbexWireSliceC *args, IbexWireOut *out) {
    Binding *b = userdata;
    JNIEnv *env;
    if ((*b->vm)->GetEnv(b->vm, (void **)&env, JNI_VERSION_1_6) != JNI_OK) return -1;
    if (args->len > (16 << 20) || args->bytes_count + args->slab_count +
        args->frame_count + args->handle_count > 256) return -1;
    /* This array stays private to dispatchSyncFromNative. No handle survives input.close(). */
    jlong meta[11+4*256] = {
        ctx->session_id, ctx->session_gen, ctx->revocation_epoch, ctx->request_id,
        ctx->origin, ctx->user_activation, ctx->foreground, args->bytes_count,
        args->slab_count, args->frame_count, args->handle_count
    };
    jsize at = 11;
    for (size_t i = 0; i < args->bytes_count; i++) meta[at++] = LONG(args->bytes_items[i]);
    for (size_t i = 0; i < args->slab_count; i++) meta[at++] = LONG(args->slab_items[i]);
    for (size_t i = 0; i < args->frame_count; i++) {
        const IbexPublishedFrame *f = args->frame_items[i];
        meta[at++] = LONG(f);
        meta[at++] = ibex_frame_used_elems(f);
        meta[at++] = ibex_frame_elem_kind(f);
    }
    for (size_t i = 0; i < args->handle_count; i++) {
        const IbexHandleC h = args->handle_items[i];
        meta[at++] = h.id; meta[at++] = h.generation;
        meta[at++] = h.tag; meta[at++] = h.account_partition_epoch;
    }
    int ok = 0;
    jlongArray info = (*env)->NewLongArray(env, at);
    jbyteArray wire = info ? (*env)->NewByteArray(env, (jsize)args->len) : NULL;
    if (wire) {
        (*env)->SetLongArrayRegion(env, info, 0, at, meta);
        if (args->len) (*env)->SetByteArrayRegion(env, wire, 0, args->len, (const jbyte *)args->data);
        (*env)->CallStaticVoidMethod(env, b->bridge, b->sync, b->adapter, (jint)op, info, wire, LONG(out));
        ok = !(*env)->ExceptionCheck(env);
    }
    if (!ok) {
        (*env)->ExceptionClear(env);
        const uint8_t code[] = "KotlinError", msg[] = "Kotlin module dispatch failed";
        ibex_wire_out_set_error(out, code, sizeof(code)-1, msg, sizeof(msg)-1);
    }
    if (wire) (*env)->DeleteLocalRef(env, wire);
    if (info) (*env)->DeleteLocalRef(env, info);
    return ok ? 0 : -1;
}

static void destroy(void *userdata, uint16_t class_id, IbexHandleC h) {
    Binding *b = userdata;
    JNIEnv *env;
    if ((*b->vm)->GetEnv(b->vm, (void **)&env, JNI_VERSION_1_6) != JNI_OK) return;
    (*env)->CallStaticVoidMethod(env, b->bridge, b->destroy, b->adapter, (jint)class_id,
        (jint)h.id, (jint)h.generation, (jint)h.tag, (jint)h.account_partition_epoch);
    if ((*env)->ExceptionCheck(env)) (*env)->ExceptionClear(env);
}

void ibex_kotlin_drop(JNIEnv *env, IbexNativeVTable *table) {
    Binding *b = table->userdata;
    if (!b) return;
    if (b->adapter) (*env)->DeleteGlobalRef(env, b->adapter);
    if (b->bridge) (*env)->DeleteGlobalRef(env, b->bridge);
    free(b);
    *table = (IbexNativeVTable){0};
}

int ibex_kotlin_bind(JNIEnv *env, jobject adapter, IbexNativeVTable *table) {
    if (!adapter || !table || (*env)->PushLocalFrame(env, 8) < 0) return 0;
    Binding *b = calloc(1, sizeof *b);
    *table = (IbexNativeVTable){.userdata=b, .invoke_sync=invoke, .destroy_handle=destroy};
    if (!b || (*env)->GetJavaVM(env, &b->vm) != JNI_OK) goto error;
    jclass cls = (*env)->GetObjectClass(env, adapter);
    if (!cls) goto error;
    jmethodID abi = (*env)->GetMethodID(env, cls, "getAbiVersion", "()I");
    if (!abi) goto error;
    table->abi_version = (*env)->CallIntMethod(env, adapter, abi);
    if ((*env)->ExceptionCheck(env)) goto error;
    jmethodID hash = (*env)->GetMethodID(env, cls, "getSchemaHash", "()J");
    if (!hash) goto error;
    table->schema_hash = (*env)->CallLongMethod(env, adapter, hash);
    if ((*env)->ExceptionCheck(env)) goto error;
    jclass bridge = (*env)->FindClass(env, "dev/ibex/abi/IbexJniBridge");
    if (!bridge) goto error;
    b->sync = (*env)->GetStaticMethodID(env, bridge, "dispatchSyncFromNative",
        "(Ldev/ibex/abi/IbexKotlinModuleAdapter;I[J[BJ)V");
    if (!b->sync) goto error;
    b->destroy = (*env)->GetStaticMethodID(env, bridge, "destroyHandleFromNative",
        "(Ldev/ibex/abi/IbexKotlinModuleAdapter;IIIII)V");
    if (!b->destroy) goto error;
    b->bridge = (*env)->NewGlobalRef(env, bridge);
    if (!b->bridge) goto error;
    b->adapter = (*env)->NewGlobalRef(env, adapter);
    if (!b->adapter) goto error;
    (*env)->PopLocalFrame(env, NULL);
    return 1;
error:
    ibex_kotlin_drop(env, table);
    (*env)->PopLocalFrame(env, NULL);
    return 0;
}
