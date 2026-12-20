//! On a Mac, whether a signer's certificate is trusted for email, as macOS decides it (the check Apple Mail makes):
//! Apple's S/MIME policy over the system's roots and any you trust in Keychain Access (RFC 8550 §4, RFC 5280 §6).
//! The roots for websites are not the roots for email: some CAs issue only one of the two.

use core_foundation::base::TCFType;
use core_foundation::date::CFDate;
use core_foundation::string::CFStringRef;
use security_framework::certificate::SecCertificate;
use security_framework::policy::{RevocationPolicy, SecPolicy};
use security_framework::trust::SecTrust;
use security_framework_sys::base::SecPolicyRef;
use security_framework_sys::certificate::kSecPolicyAppleSMIME;

unsafe extern "C" {
    // Security.framework (macOS 10.9+); security-framework doesn't wrap it. Properties may be null.
    fn SecPolicyCreateWithProperties(
        policy_identifier: CFStringRef,
        properties: *const std::ffi::c_void,
    ) -> SecPolicyRef;
}

/// Seconds from 1970 to 2001, where Core Foundation counts from.
const CF_EPOCH: f64 = 978_307_200.0;

/// Whether macOS trusts `signer` (with `pool`, the certificates the message carried, as possible intermediates)
/// for email at `at_ms`, and if so the name of the root it ends in. `anchors`, for the tests only, replaces the
/// system's roots. Nothing is fetched over the network: no OCSP or CRL lookups that tell a CA who reads what; what
/// macOS already knows about revoked certificates counts.
pub fn smime_trusted(signer: &[u8], pool: &[&[u8]], at_ms: i64, anchors: Option<&[&[u8]]>) -> Option<String> {
    let mut certs = vec![SecCertificate::from_der(signer).ok()?];
    certs.extend(pool.iter().filter(|c| **c != signer).filter_map(|c| SecCertificate::from_der(c).ok()));
    // SAFETY: a documented Security.framework function, given a constant it exports and no properties; it returns a
    // new reference (the create rule), which the wrapper takes over and releases.
    let policy = unsafe {
        let p = SecPolicyCreateWithProperties(kSecPolicyAppleSMIME, std::ptr::null());
        if p.is_null() {
            return None;
        }
        SecPolicy::wrap_under_create_rule(p)
    };
    // revocation as far as macOS already knows it (answers it has kept, its own lists), never asked over the network:
    // a certificate it knows to be revoked fails
    let revocation = SecPolicy::create_revocation(
        RevocationPolicy::USE_ANY_METHOD_AVAILABLE | RevocationPolicy::NETWORK_ACCESS_DISABLED,
    )
    .ok()?;
    let mut trust = SecTrust::create_with_certificates(&certs, &[policy, revocation]).ok()?;
    trust.set_network_fetch_allowed(false).ok()?;
    trust.set_trust_verify_date(&CFDate::new(at_ms as f64 / 1000.0 - CF_EPOCH)).ok()?;
    if let Some(a) = anchors {
        let a: Vec<SecCertificate> = a.iter().filter_map(|c| SecCertificate::from_der(c).ok()).collect();
        trust.set_anchor_certificates(&a).ok()?;
        trust.set_trust_anchor_certificates_only(true).ok()?;
    }
    trust.evaluate_with_error().ok()?;
    // the chain's last certificate is the root (Apple's newer SecTrustCopyCertificateChain isn't wrapped yet; this
    // one still works)
    let n = trust.certificate_count();
    #[allow(deprecated)]
    let root = trust.certificate_at_index(n - 1)?;
    Some(root.subject_summary())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn der(pem: &str) -> Vec<u8> {
        crate::x509::cert_pems(pem).remove(0).raw
    }

    /// A test CA stands in for the system's roots: macOS trusts a certificate for email under it, at a time it is
    /// valid; not one meant only for websites, not before it was issued, and not without that CA (it's in no one's
    /// Keychain).
    #[test]
    fn macos_judges_email_certificates() {
        let ca = der(include_str!("../testdata/smime-test-ca.pem"));
        let mail = der(include_str!("../testdata/smime-test-mail.pem"));
        let web = der(include_str!("../testdata/smime-test-web.pem"));
        let now = chrono::Utc::now().timestamp_millis();
        let anchors: &[&[u8]] = &[&ca];
        assert_eq!(smime_trusted(&mail, &[], now, Some(anchors)).as_deref(), Some("Brevduva Test Email CA"));
        assert_eq!(smime_trusted(&mail, &[&ca], now, Some(anchors)).as_deref(), Some("Brevduva Test Email CA"));
        assert_eq!(smime_trusted(&web, &[], now, Some(anchors)), None);
        assert_eq!(smime_trusted(&mail, &[], now - 10 * 365 * 86_400_000, Some(anchors)), None);
        assert_eq!(smime_trusted(&mail, &[&ca], now, None), None);
    }
}
