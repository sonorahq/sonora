//! What Android has to hand over before the core starts: the app's folders, which the crates look up
//! in the environment, and the app's context. The audio output asks the system about its devices
//! through Java, which takes the virtual machine and that context.

use std::path::Path;

use jni::JNIEnv;
use jni::objects::{JClass, JObject, JString};

/// Where Android keeps the certificates it trusts, the current place first. The TLS libraries do
/// not look there by themselves.
const TRUST: [&str; 2] = [
    "/apex/com.android.conscrypt/cacerts",
    "/system/etc/security/cacerts",
];

/// Points the crates at the app's folders and gives the audio output the app's context. The app
/// calls it once, before `Sonora::start` and while no other thread of the core runs.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_sonorahq_sonora_model_NativeHost_attach(
    mut env: JNIEnv,
    _class: JClass,
    context: JObject,
    files: JString,
    caches: JString,
) {
    let (Ok(files), Ok(caches)) = (
        env.get_string(&files).map(String::from),
        env.get_string(&caches).map(String::from),
    ) else {
        return log::error!("core: the app's folders could not be read");
    };
    // SAFETY: nothing else reads the environment yet, since the core has not started.
    unsafe {
        std::env::set_var("HOME", &files);
        std::env::set_var("XDG_DATA_HOME", &files);
        std::env::set_var("XDG_CACHE_HOME", &caches);
        std::env::set_var("TMPDIR", &caches);
        if let Some(trust) = TRUST.iter().find(|folder| Path::new(folder).is_dir()) {
            std::env::set_var("SSL_CERT_DIR", trust);
        }
    }
    let (Ok(machine), Ok(context)) = (env.get_java_vm(), env.new_global_ref(context)) else {
        return log::error!("core: the app's context could not be kept");
    };
    // SAFETY: the pointer to the machine is good for as long as the process runs, and the reference
    // to the context is never given back.
    unsafe {
        ndk_context::initialize_android_context(
            machine.get_java_vm_pointer().cast(),
            context.as_raw().cast(),
        );
    }
    std::mem::forget(context);
}
