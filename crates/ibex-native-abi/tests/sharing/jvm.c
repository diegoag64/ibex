#include "ibex_jni.h"
#include <stdlib.h>
#include <stdio.h>
static JNIEnv *env;
static JavaVM *vm;
static jclass inbox;
static void check(void) {
    if ((*env)->ExceptionCheck(env)) {
        (*env)->ExceptionDescribe(env);
        abort();
    }
}
IbexNativeVTable kotlin_inbox(int timing) {
    char classpath[8192];
    snprintf(classpath, sizeof classpath, "-Djava.class.path=%s", getenv("CLASSPATH"));
    JavaVMOption opts[] = {{"-Xcheck:jni", NULL}, {"-Djava.library.path=.", NULL}, {classpath, NULL}};
    JavaVMInitArgs args = {JNI_VERSION_1_8, 3 - timing, opts + timing, JNI_FALSE};
    if (JNI_CreateJavaVM(&vm, (void **)&env, &args) != JNI_OK) abort();
    inbox = (*env)->FindClass(env, "example/Inbox");
    check();
    jmethodID make = (*env)->GetStaticMethodID(env, inbox, "adapter", "()Ldev/ibex/abi/IbexKotlinModuleAdapter;");
    check();
    jobject obj = (*env)->CallStaticObjectMethod(env, inbox, make);
    check();
    IbexNativeVTable result;
    if (!ibex_kotlin_bind(env, obj, &result)) { check(); abort(); }
    (*env)->DeleteLocalRef(env, obj);
    return result;
}
void kotlin_release(IbexNativeVTable *vt) {
    ibex_kotlin_drop(env, vt);
    jmethodID release = (*env)->GetStaticMethodID(env, inbox, "release", "()V");
    check();
    (*env)->CallStaticVoidMethod(env, inbox, release);
    check();
    (*vm)->DestroyJavaVM(vm);
}
