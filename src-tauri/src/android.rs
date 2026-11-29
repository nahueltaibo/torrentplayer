// SPDX-License-Identifier: MIT OR Apache-2.0

//! Android-only start-up: hands the JVM to `rustls-platform-verifier`, which checks HTTPS
//! certificates through Android's own trust store and panics if it was never initialized.

use jni::JavaVM;
use jni::objects::JObject;

/// Initializes the certificate verifier with the app's JVM and activity. Call once, before any
/// HTTPS request; later calls do nothing.
pub(crate) fn init_tls_verifier() {
    let context = ndk_context::android_context();
    // SAFETY: tao stores the process's JavaVM and activity in ndk-context before the app's
    // setup runs, and both stay valid for the life of the process.
    #[allow(unsafe_code)]
    let vm = unsafe { JavaVM::from_raw(context.vm().cast()) };
    let result = vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
        // SAFETY: as above, the activity reference is valid for the life of the process.
        #[allow(unsafe_code)]
        let activity = unsafe { JObject::from_raw(env, context.context().cast()) };
        rustls_platform_verifier::android::init_with_env(env, activity)
    });
    if let Err(error) = result {
        tracing::error!(%error, "could not initialize HTTPS certificate checks");
    }
}
