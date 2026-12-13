#ifndef IBEX_JNI_H
#define IBEX_JNI_H
#include "ibex_native_abi.h"
#include <jni.h>
#ifdef __cplusplus
extern "C" {
#endif
/* Bind an IbexKotlinModuleAdapter for synchronous calls on an attached VM thread.
 * Load this library with System.loadLibrary first. Drop only after host teardown. */
int ibex_kotlin_bind(JNIEnv *env, jobject adapter, IbexNativeVTable *table);
void ibex_kotlin_drop(JNIEnv *env, IbexNativeVTable *table);
#ifdef __cplusplus
}
#endif
#endif
