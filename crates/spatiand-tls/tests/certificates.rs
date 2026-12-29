//! What a server's certificate may be signed with, asked of the verifier an https request has: every
//! curve with every digest, RSA in its three ways, Ed25519. The certificates are OpenSSL's
//! (tests/data/make-certificates.py), each of an authority of its own.

use std::sync::Arc;
use std::time::Duration;

use rustls::client::danger::ServerCertVerifier;
use rustls::client::WebPkiServerVerifier;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, Error, RootCertStore, SignatureScheme};

fn file(name: &str) -> CertificateDer<'static> {
    let path = format!("{}/tests/data/{name}.der", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}")).into()
}

fn judged(authority: &str, leaf: &CertificateDer) -> Result<(), Error> {
    let mut roots = RootCertStore::empty();
    roots.add(file(&format!("{authority}.ca"))).unwrap();
    let verifier = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), spatiand_tls::provider()).build().unwrap();
    // 2027-01-15; they are good until 2126.
    let then = UnixTime::since_unix_epoch(Duration::from_secs(1_800_000_000));
    verifier.verify_server_cert(leaf, &[], &ServerName::try_from("made-up.example").unwrap(), &[], then).map(|_| ())
}

#[test]
fn every_way_of_signing_a_certificate_is_checked() {
    let mut ways: Vec<String> = [256, 384, 521].iter().flat_map(|c| [256, 384, 512].map(|d| format!("p{c}-sha{d}"))).collect();
    for d in [256, 384, 512] {
        ways.extend([format!("rsa-sha{d}"), format!("rsa-sha{d}-absent"), format!("rsa-pss-sha{d}")]);
    }
    ways.push("ed25519".into());
    assert_eq!(ways.len(), 19);
    for way in &ways {
        let leaf = file(&format!("{way}.leaf"));
        assert_eq!(judged(way, &leaf), Ok(()), "{way}");
        // The end of a certificate is the end of its signature.
        for back in [1, 20] {
            let mut changed = leaf.to_vec();
            let at = changed.len() - back;
            changed[at] ^= 1;
            assert_eq!(judged(way, &changed.into()), Err(Error::InvalidCertificate(CertificateError::BadSignature)), "{way}, changed");
        }
    }
}

/// aws-lc-rs took no RSA key under 2048 bits, and nor is one taken now.
#[test]
fn a_short_rsa_key_is_refused() {
    let refused = judged("rsa1024-sha256", &file("rsa1024-sha256.leaf"));
    assert_eq!(refused, Err(Error::InvalidCertificate(CertificateError::BadSignature)));
}

/// What a ClientHello offers, and in which order: rustls's on aws-lc-rs less ML-DSA.
#[test]
fn the_signatures_offered_are_what_they_were() {
    use SignatureScheme::*;
    let offered = spatiand_tls::provider().signature_verification_algorithms.supported_schemes();
    let before = [
        ECDSA_NISTP384_SHA384,
        ECDSA_NISTP256_SHA256,
        ECDSA_NISTP521_SHA512,
        ED25519,
        RSA_PSS_SHA512,
        RSA_PSS_SHA384,
        RSA_PSS_SHA256,
        RSA_PKCS1_SHA512,
        RSA_PKCS1_SHA384,
        RSA_PKCS1_SHA256,
    ];
    assert_eq!(offered, before);
}
