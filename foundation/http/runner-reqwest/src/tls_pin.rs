//! Certificate-pinning `ServerCertVerifier` for rustls 0.23.
//!
//! Wraps the default [`WebPkiServerVerifier`] and additionally
//! checks that the SHA-256 digest of the end-entity certificate
//! (DER form) matches a configured pin. Pin mismatch is reported as
//! [`rustls::Error::General`].
//!
//! Signature-verification methods delegate to the inner verifier
//! unchanged — pinning is purely an extra *pre-check* on top of
//! standard PKIX validation.

#![forbid(unsafe_code)]


use std::sync::Arc;

use rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme};
use rustls::client::WebPkiServerVerifier;
use sha2::{Digest, Sha256};

/// `ServerCertVerifier` that first checks a SHA-256 pin on the
/// end-entity cert DER, then delegates standard PKIX verification
/// to an inner [`WebPkiServerVerifier`].
#[derive(Debug)]
pub struct PinnedVerifier {
    inner: Arc<WebPkiServerVerifier>,
    pin_sha256: Vec<u8>,
    /// Algorithms used by the inner verifier, cached so
    /// `supported_verify_schemes` and the TLS12/13 signature
    /// checks stay consistent.
    supported: WebPkiSupportedAlgorithms,
}

impl PinnedVerifier {
    /// Build a pinned verifier given the set of trust anchors and
    /// the expected SHA-256 digest of the leaf certificate DER.
    ///
    /// Uses the process-default crypto provider; call
    /// `rustls::crypto::ring::default_provider().install_default()`
    /// beforehand if no provider is installed.
    pub fn new(
        roots: Arc<RootCertStore>,
        pin_sha256: Vec<u8>,
    ) -> Result<Self, TlsError> {
        let provider = rustls::crypto::CryptoProvider::get_default()
            .cloned()
            .ok_or_else(|| TlsError::General("no default CryptoProvider installed".into()))?;
        let supported = provider.signature_verification_algorithms;
        let inner = WebPkiServerVerifier::builder_with_provider(roots, provider)
            .build()
            .map_err(|e| TlsError::General(format!("WebPkiServerVerifier build: {e}")))?;
        Ok(Self { inner, pin_sha256, supported })
    }
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let digest = Sha256::digest(end_entity.as_ref());
        if digest.as_slice() != self.pin_sha256.as_slice() {
            return Err(TlsError::General(format!(
                "tls pin mismatch: expected sha256={} got sha256={}",
                hex_lower(&self.pin_sha256),
                hex_lower(digest.as_slice()),
            )));
        }
        self.inner
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.supported)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.supported)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.supported.supported_schemes()
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install_provider_once() {
        // Idempotent — second call is a no-op and returns an error we ignore.
        let _ = rustls::crypto::ring::default_provider().install_default();
    }

    fn webpki_roots_store() -> Arc<RootCertStore> {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Arc::new(roots)
    }

    #[test]
    fn pin_mismatch_is_rejected() {
        install_provider_once();
        // Use a known-wrong pin (all zeros) against an arbitrary cert
        // DER and expect a mismatch before any PKIX work happens.
        let verifier = PinnedVerifier::new(webpki_roots_store(), vec![0u8; 32]).unwrap();

        // Arbitrary bytes standing in for a cert DER — verify_server_cert
        // must reject on pin mismatch regardless of DER validity.
        let fake_cert = CertificateDer::from(vec![0xAB, 0xCD, 0xEF, 0x01]);
        let server_name = ServerName::try_from("example.com").unwrap();
        let now = UnixTime::since_unix_epoch(std::time::Duration::from_secs(1_700_000_000));

        let err = verifier
            .verify_server_cert(&fake_cert, &[], &server_name, &[], now)
            .unwrap_err();
        match err {
            TlsError::General(m) => assert!(
                m.contains("tls pin mismatch"),
                "expected pin mismatch message, got {m}"
            ),
            other => panic!("expected General(pin mismatch), got {other:?}"),
        }
    }

    #[test]
    fn pin_match_delegates_to_inner() {
        install_provider_once();
        let fake_cert_bytes = vec![0xAB, 0xCD, 0xEF, 0x01];
        let correct_pin = Sha256::digest(&fake_cert_bytes).to_vec();
        let verifier = PinnedVerifier::new(webpki_roots_store(), correct_pin).unwrap();

        let fake_cert = CertificateDer::from(fake_cert_bytes);
        let server_name = ServerName::try_from("example.com").unwrap();
        let now = UnixTime::since_unix_epoch(std::time::Duration::from_secs(1_700_000_000));

        let err = verifier
            .verify_server_cert(&fake_cert, &[], &server_name, &[], now)
            .unwrap_err();
        // Pin matches; inner verifier will then reject (bytes aren't a
        // real cert chain) — but the error must NOT be a pin mismatch.
        // Any PKIX-layer error (InvalidCertificate, etc.) is acceptable.
        if let TlsError::General(m) = err {
            assert!(
                !m.contains("tls pin mismatch"),
                "should not be a pin mismatch when pin matches: {m}"
            );
        }
    }

    #[test]
    fn hex_lower_formats_bytes() {
        assert_eq!(hex_lower(&[0x00, 0xff, 0xab, 0x10]), "00ffab10");
    }
}
