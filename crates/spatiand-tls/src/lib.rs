//! TLS and cryptography for every Rust program of Spatiand's, all of it computed by the one
//! BoringSSL they share with FFmpeg (`libspatiand_boringssl`, third_party/boringssl).
//!
//! [`provider`] is what a rustls configuration is built with; [`quic`] is what quinn is given in
//! place of its own aws-lc-rs parts; [`cert`] makes the self-signed certificates; [`crypto`] is
//! BoringSSL's own Rust crate, for everything else.

use std::sync::{Arc, OnceLock};

use bssl_rustls_adapters::{cipher_suites, key_exchange, CryptoProviderBuilder};
use rustls::crypto::CryptoProvider;
use rustls::{SupportedCipherSuite, Tls13CipherSuite};

#[cfg(feature = "cert")]
pub mod cert;
mod packet;
mod pki;
#[cfg(feature = "quic")]
pub mod quic;

pub use bssl_crypto as crypto;

/// The suites and groups the programs had on aws-lc-rs (rustls's own defaults), in that order, so
/// that two ends of which one is older agree on what they agreed on before.
pub fn provider() -> Arc<CryptoProvider> {
    static ONE: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    ONE.get_or_init(|| {
        let mut suites = CryptoProviderBuilder::new()
            .with_cipher_suite(SupportedCipherSuite::Tls13(&TLS13_AES_256_GCM_SHA384))
            .with_cipher_suite(SupportedCipherSuite::Tls13(&TLS13_AES_128_GCM_SHA256))
            .with_cipher_suite(SupportedCipherSuite::Tls13(&TLS13_CHACHA20_POLY1305_SHA256));
        for older in [
            cipher_suites::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
            cipher_suites::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
            cipher_suites::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
            cipher_suites::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
            cipher_suites::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
            cipher_suites::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
        ] {
            suites = suites.with_cipher_suite(SupportedCipherSuite::Tls12(older));
        }
        let groups = [key_exchange::X25519MLKEM768, key_exchange::ECDH_P384, key_exchange::X25519, key_exchange::ECDH_P256];
        let mut all = groups.into_iter().fold(suites, |all, group| all.with_key_exchange_group(group)).build();
        all.signature_verification_algorithms = pki::ALGORITHMS;
        Arc::new(all)
    })
    .clone()
}

/// What every agent of ureq's is built with (`tls_config`). One made without it would look for a
/// provider of the whole program's, find none, and panic at its first https address.
#[cfg(feature = "https")]
pub fn https() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder().unversioned_rustls_crypto_provider(provider()).build()
}

/// BoringSSL's TLS 1.3 suites with QUIC's keys, which its adapters leave out (`quic: None`).
macro_rules! with_quic {
    ($name:ident, $keys:expr) => {
        static $name: Tls13CipherSuite = Tls13CipherSuite {
            common: rustls::CipherSuiteCommon {
                suite: cipher_suites::$name.common.suite,
                hash_provider: cipher_suites::$name.common.hash_provider,
                confidentiality_limit: cipher_suites::$name.common.confidentiality_limit,
            },
            hkdf_provider: cipher_suites::$name.hkdf_provider,
            aead_alg: cipher_suites::$name.aead_alg,
            quic: Some(&$keys),
        };
    };
}
with_quic!(TLS13_AES_256_GCM_SHA384, packet::AES_256);
with_quic!(TLS13_AES_128_GCM_SHA256, packet::AES_128);
with_quic!(TLS13_CHACHA20_POLY1305_SHA256, packet::CHACHA20);
