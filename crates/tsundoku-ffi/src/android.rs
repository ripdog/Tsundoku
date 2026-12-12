//! Android-only entry points that need JNI rather than UniFFI.

use jni::JNIEnv;
use jni::objects::{JClass, JObject};

/// `nz.tsundoku.app.Tls.init(context)`: gives rustls-platform-verifier the app's
/// `Context`, so HTTPS certificates are checked against Android's trust store.
/// Must run before the first HTTPS request; calling it again does nothing.
#[unsafe(no_mangle)]
pub extern "system" fn Java_nz_tsundoku_app_Tls_init(
    mut env: JNIEnv,
    _class: JClass,
    context: JObject,
) {
    if let Err(error) = rustls_platform_verifier::android::init_with_env(&mut env, context) {
        // Without it every HTTPS request fails; tell the Kotlin side.
        let _ = env.throw_new(
            "java/lang/IllegalStateException",
            format!("Could not set up TLS: {error}"),
        );
    }
}
