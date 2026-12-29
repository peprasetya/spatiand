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
    // 2027-01-15; they are good until 2126.
    judged_as(authority, leaf, "made-up.example", 1_800_000_000)
}

fn judged_as(authority: &str, leaf: &CertificateDer, name: &'static str, then: u64) -> Result<(), Error> {
    let mut roots = RootCertStore::empty();
    roots.add(file(&format!("{authority}.ca"))).unwrap();
    let verifier = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), spatiand_tls::provider()).build().unwrap();
    let then = UnixTime::since_unix_epoch(Duration::from_secs(then));
    verifier.verify_server_cert(leaf, &[], &ServerName::try_from(name).unwrap(), &[], then).map(|_| ())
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

/// A certificate of another time, of another name, of another authority, and what is none.
#[test]
fn a_certificate_that_is_not_the_one_is_refused() {
    let leaf = file("p256-sha256.leaf");
    let refused = |name, then| match judged_as("p256-sha256", &leaf, name, then) {
        Err(Error::InvalidCertificate(why)) => why,
        other => panic!("{other:?}"),
    };
    assert!(matches!(refused("made-up.example", 5_000_000_000), CertificateError::ExpiredContext { .. }));
    assert!(matches!(refused("made-up.example", 1_000_000_000), CertificateError::NotValidYetContext { .. }));
    assert!(matches!(refused("other.example", 1_800_000_000), CertificateError::NotValidForNameContext { .. }));
    assert_eq!(judged("p384-sha384", &leaf), Err(Error::InvalidCertificate(CertificateError::UnknownIssuer)));
    let two = [&leaf[..], &leaf[..]].concat();
    for none in [Vec::new(), vec![0x30], vec![0; 1 << 20], vec![0xff; 1 << 20], two] {
        assert!(matches!(judged("p256-sha256", &none.into()), Err(Error::InvalidCertificate(_))));
    }
}

/// Each with bytes changed by chance: never taken, never a panic. (`ANY_BYTES` of them, `ANY_SEED`.)
#[test]
fn a_changed_certificate_is_never_taken() {
    let number = |name: &str, otherwise| std::env::var(name).ok().and_then(|n| n.parse::<u64>().ok()).unwrap_or(otherwise);
    let mut state = number("ANY_SEED", 1);
    let mut chance = move |n: usize| {
        state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        (state >> 33) as usize % n
    };
    let ways = ["p256-sha256", "p384-sha384", "p521-sha512", "rsa-sha256", "rsa-pss-sha256", "ed25519"];
    let leaves = ways.map(|way| file(&format!("{way}.leaf")));
    for case in 0..number("ANY_BYTES", 4000) {
        let which = chance(ways.len());
        let mut changed = leaves[which].to_vec();
        for _ in 0..1 + chance(3) {
            let at = chance(changed.len());
            match chance(4) {
                0 => changed[at] ^= 1 << chance(8),
                1 => changed[at] = [0, 0x7f, 0x80, 0x82, 0x84, 0xff][chance(6)],
                2 => changed.truncate(at.max(1)),
                _ => changed.insert(at, chance(256) as u8),
            }
        }
        if changed != leaves[which][..] {
            assert!(judged(ways[which], &changed.clone().into()).is_err(), "case {case}: {changed:02x?}");
        }
    }
}
