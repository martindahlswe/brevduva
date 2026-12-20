//! TLS for mail connections: rustls with ring, checked against the system's certificate store (so a certificate the
//! user trusts in Keychain Access, the Windows store or the Linux CA bundle is trusted here too).

use std::sync::{Arc, OnceLock};

use rustls::ClientConfig;
use rustls_platform_verifier::BuilderVerifierExt;

pub(crate) fn config() -> Result<Arc<ClientConfig>, String> {
    // tests only: the throwaway authority of core/mail/tests/tls/run.sh, next to the system's
    #[cfg(test)]
    if let Some(roots) = TEST_ROOTS.get() {
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = rustls_platform_verifier::Verifier::new_with_extra_roots(roots.clone(), provider.clone())
            .map_err(|e| format!("TLS could not be set up: {e}"))?;
        return ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map(|b| Arc::new(b.dangerous().with_custom_certificate_verifier(Arc::new(verifier)).with_no_client_auth()))
            .map_err(|e| format!("TLS could not be set up: {e}"));
    }
    static CONFIG: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            // ring, not aws-lc-rs: no CMake or NASM in the build. Its key exchange isn't post-quantum yet (hence the
            // deprecation); lettre's SMTP uses ring too
            #[allow(deprecated)]
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .and_then(|b| b.with_platform_verifier())
                .map(|b| Arc::new(b.with_no_client_auth()))
                .map_err(|e| format!("TLS could not be set up: {e}"))
        })
        .clone()
}

/// A failed TLS handshake, in plain words.
pub(crate) fn handshake_error(what: &str, host: &str, e: &std::io::Error) -> String {
    let inner = e.get_ref().map(|i| i.to_string()).unwrap_or_else(|| e.to_string());
    if inner.contains("certificate") || inner.contains("Certificate") || inner.contains("UnknownIssuer") {
        format!("The {what} {host} has a certificate that isn't trusted ({inner}).")
    } else {
        format!(
            "A secure connection to the {what} {host} could not be made ({inner}). Check the security setting and the port."
        )
    }
}

/// Extra certificate authorities, trusted in test builds only (set before the first connection).
#[cfg(test)]
pub(crate) static TEST_ROOTS: OnceLock<Vec<rustls::pki_types::CertificateDer<'static>>> = OnceLock::new();

/// HTTPS (reqwest) uses rustls with ring, as the mail connections do, so the app links to no OpenSSL: set ring as the
/// process's provider before a client is made (once; later calls do nothing)
pub fn use_ring() {
    // ring, not aws-lc-rs: no CMake or NASM in the build (the deprecation is its key exchange, not post-quantum yet)
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}
