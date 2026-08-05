//! TLS for `tcp://` channels.
//!
//! Every `tcp://` channel used to be raw, unauthenticated, unencrypted TCP —
//! the same gap ROS 1's own creators documented about their own protocol (see
//! COMPETITIVE.md). This module closes the encryption half of that gap: every
//! `tcp://` connection is now wrapped in TLS 1.2/1.3 using a self-signed
//! certificate generated once per process.
//!
//! **Scope, stated precisely, not implied to be more than it is:** the client
//! side does not verify the server's certificate against any trust anchor —
//! there is no shared CA and no pre-distributed pinned certificate to check it
//! against, so a from-scratch implementation has nothing to verify against
//! except "did the TLS handshake complete." That gets real confidentiality
//! against a *passive* eavesdropper reading traffic off the wire, which is the
//! most common real-world exposure for an unencrypted protocol. It does
//! **not** get authentication: an *active* man-in-the-middle presenting its
//! own certificate is accepted exactly as readily as the real peer. See
//! SECURITY.md for the full threat model and what a real deployment needing
//! authentication should do instead (pin a certificate via `AXIOM_TLS_CERT`/
//! `AXIOM_TLS_KEY` and verify against it — not implemented here; this pass
//! prioritized closing the "plaintext by default" gap honestly scoped, over
//! a partial mutual-TLS story that would invite overclaiming).

use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use std::sync::{Arc, OnceLock};

fn install_crypto_provider() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        // Ignore the error: it only means another thread's install_default()
        // won the race, which is exactly as good as this one winning.
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn self_signed_cert() -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
    // SAN list covers loopback and the wildcard "any name" cases needed since
    // the client does not check the presented name against what it dialed
    // (see module docs) — this is generated fresh per process, not persisted,
    // so there is no long-lived key to leak or rotate.
    let subject_alt_names = vec![
        "axiom".to_string(),
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "0.0.0.0".to_string(),
        "::1".to_string(),
    ];
    let rcgen::CertifiedKey { cert, signing_key } =
        rcgen::generate_simple_self_signed(subject_alt_names)
            .expect("self-signed cert generation with a fixed, valid SAN list cannot fail");
    let cert_der = CertificateDer::from(cert.der().to_vec());
    let key_der = PrivateKeyDer::try_from(signing_key.serialize_der())
        .expect("rcgen's own DER-encoded key must be a valid PrivateKeyDer");
    (cert_der, key_der)
}

pub fn server_config() -> Arc<rustls::ServerConfig> {
    static CONFIG: OnceLock<Arc<rustls::ServerConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            install_crypto_provider();
            let (cert, key) = self_signed_cert();
            let config = rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![cert], key)
                .expect("a freshly generated self-signed cert/key pair must be valid");
            Arc::new(config)
        })
        .clone()
}

/// Accepts any certificate the peer presents. See module docs: there is no
/// trust anchor to verify against in a from-scratch self-signed setup, so
/// this buys confidentiality (encrypted on the wire) without authentication
/// (an active MITM is not detected). Explicit and named, not a silent
/// `dangerous()` call buried in the config — the whole point of this module
/// is not overclaiming what it provides.
#[derive(Debug)]
struct AcceptAnyServerCert(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AcceptAnyServerCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

pub fn client_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            install_crypto_provider();
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let config = rustls::ClientConfig::builder()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert(provider)))
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

/// `rustls` needs a `ServerName` for the TLS handshake's SNI extension even
/// though `AcceptAnyServerCert` never checks it against the certificate.
/// Falls back to "axiom" (present in every self-signed cert's SAN list — see
/// `self_signed_cert`) for a host string that is neither a valid DNS name nor
/// an IP address, so a handshake is always attemptable rather than erroring
/// on a malformed address before TLS even gets involved.
pub fn server_name_for(host: &str) -> ServerName<'static> {
    ServerName::try_from(host.to_string()).unwrap_or(ServerName::DnsName(
        rustls::pki_types::DnsName::try_from("axiom".to_string()).expect("\"axiom\" is a valid DNS name"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_name_for_falls_back_correctly_for_hosts_that_are_neither_dns_nor_ip() {
        // server_name_for had zero direct test coverage (tls.rs had no
        // #[cfg(test)] mod at all) -- only exercised indirectly via
        // runtime.rs's tcp_send_and_receive_roundtrip_over_tls, which never
        // feeds it a malformed host. Confirm the documented fallback
        // behavior for a representative set of inputs, found while auditing
        // tls.rs fresh: no bug, but a real coverage gap worth closing.
        match server_name_for("localhost") {
            ServerName::DnsName(name) => assert_eq!(name.as_ref(), "localhost"),
            other => panic!("expected a DnsName for \"localhost\", got {:?}", other),
        }
        match server_name_for("127.0.0.1") {
            ServerName::IpAddress(_) => {}
            other => panic!("expected an IpAddress for \"127.0.0.1\", got {:?}", other),
        }
        // Empty string: not a valid DNS name, not a valid IP -> falls back.
        match server_name_for("") {
            ServerName::DnsName(name) => assert_eq!(name.as_ref(), "axiom"),
            other => panic!("expected the \"axiom\" fallback for an empty host, got {:?}", other),
        }
        // Bracketed IPv6 literal, as it would appear after tcp_socket_addr's
        // '/'-split on an address like "[::1]:9000/chan" followed by
        // send_via_tcp's rsplit_once(':') -- neither a bare IP string nor a
        // valid DNS name (brackets aren't legal DNS characters), so this
        // also falls back rather than being parsed as the real host.
        match server_name_for("[::1]") {
            ServerName::DnsName(name) => assert_eq!(name.as_ref(), "axiom"),
            other => panic!("expected the \"axiom\" fallback for a bracketed IPv6 literal, got {:?}", other),
        }
        // A bare (unbracketed) IPv6 literal IS a valid IP address on its own.
        match server_name_for("::1") {
            ServerName::IpAddress(_) => {}
            other => panic!("expected an IpAddress for the bare IPv6 literal \"::1\", got {:?}", other),
        }
    }
}
