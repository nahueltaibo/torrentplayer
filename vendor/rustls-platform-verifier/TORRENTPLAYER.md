Vendored from rustls-platform-verifier 0.7.1 (https://github.com/rustls/rustls-platform-verifier),
MIT or Apache-2.0. The files are the published crate's, unchanged except as noted here and in the
source.

Local change (Android only): Android uses the WebPKI verifier from `src/verification/others.rs`,
with roots read from Android's system CA store (`/apex/com.android.conscrypt/cacerts`, then
`/system/etc/security/cacerts`), instead of calling Android's `CertificateVerifier` over JNI. The
JNI module (`src/android.rs`, `src/verification/android.rs`) and its Android-only dependencies
are removed.

Why: Android's verifier, as driven by the published Kotlin component (0.2.0), reports
certificates without an OCSP responder URL as revoked. Let's Encrypt and Google Trust Services no
longer include one, so most HTTPS hosts failed. The WebPKI verifier does no online revocation
check, like Chrome on Android. User-installed CAs are not trusted, since the app cannot read them.

Drop this copy once upstream's Android verifier accepts certificates without OCSP URLs.
