//! Android start-up hook. Called from Kotlin (`RustInit.init(applicationContext)`) before Dart
//! opens the engine, so cpal can reach AAudio through ndk-context. RustInit is in the fixed
//! Kotlin package `hearth.rust` (written by scripts/platform_setup.py), so this symbol name
//! doesn't change when the app id does.

use std::ffi::c_void;

use jni_sys::{jclass, jobject, JNIEnv, JavaVM, JNI_OK};

/// # Safety
/// Called by the JVM with a valid `env` and an application `context`.
#[no_mangle]
pub unsafe extern "system" fn Java_hearth_rust_RustInit_init(env: *mut JNIEnv, _class: jclass, context: jobject) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let iface = &**env;
        let mut vm: *mut JavaVM = std::ptr::null_mut();
        if (iface.v1_1.GetJavaVM)(env, &mut vm) != JNI_OK || vm.is_null() {
            return;
        }
        // Keep a global reference for the life of the process.
        let global = (iface.v1_1.NewGlobalRef)(env, context);
        ndk_context::initialize_android_context(vm as *mut c_void, global as *mut c_void);
    });
}
