//! The signatures taken in a certificate and in a handshake: every one that rustls took on aws-lc-rs,
//! but ML-DSA's, which no authority of the web's signs with.
//!
//! BoringSSL's adapters check fewer -- each curve with its own digest alone, RSA with its parameters
//! written -- and RSA keys of any length. A server's own signature in TLS 1.3 is never one of the others,
//! but its certificate's may be: an authority with a P-384 key signs with SHA-256 as it likes, and one
//! root of the web's (Microsec's of 2023) has a P-521 key. So the others are here, by BoringSSL too, and
//! RSA is held to 2048 to 8192 bits, as before.

use std::marker::PhantomData;

use bssl_crypto::digest::{Algorithm, Sha256, Sha384, Sha512};
use bssl_crypto::{ec, ecdsa};
use bssl_rustls_adapters::pki::*;
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{alg_id, AlgorithmIdentifier, InvalidSignature, SignatureVerificationAlgorithm};
use rustls::SignatureScheme;

type Checked = &'static dyn SignatureVerificationAlgorithm;

/// RSA as the adapters check it, for keys of the lengths taken, and with the parameters of the
/// signature's algorithm as `signature` has them.
#[derive(Debug)]
struct Rsa {
    checked: Checked,
    signature: AlgorithmIdentifier,
}

impl SignatureVerificationAlgorithm for Rsa {
    fn verify_signature(&self, key: &[u8], message: &[u8], signature: &[u8]) -> Result<(), InvalidSignature> {
        // A signature is as long as its key's modulus, or it is none.
        if !(2048 / 8..=8192 / 8).contains(&signature.len()) {
            return Err(InvalidSignature);
        }
        self.checked.verify_signature(key, message, signature)
    }

    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        alg_id::RSA_ENCRYPTION
    }

    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        self.signature
    }
}

const fn rsa(checked: Checked, signature: AlgorithmIdentifier) -> Rsa {
    Rsa { checked, signature }
}

/// `sha256WithRSAEncryption` and its two sisters without their NULL, which RFC 4055 (2.1) has a
/// verifier take as well: the object identifier alone, its last byte.
const fn without_parameters(last: u8) -> AlgorithmIdentifier {
    AlgorithmIdentifier::from_slice(match last {
        11 => &[0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 11],
        12 => &[0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 12],
        _ => &[0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 13],
    })
}

static PKCS1_SHA256: Rsa = rsa(RSA_PKCS1_SHA256, alg_id::RSA_PKCS1_SHA256);
static PKCS1_SHA384: Rsa = rsa(RSA_PKCS1_SHA384, alg_id::RSA_PKCS1_SHA384);
static PKCS1_SHA512: Rsa = rsa(RSA_PKCS1_SHA512, alg_id::RSA_PKCS1_SHA512);
static PKCS1_SHA256_ABSENT: Rsa = rsa(RSA_PKCS1_SHA256, without_parameters(11));
static PKCS1_SHA384_ABSENT: Rsa = rsa(RSA_PKCS1_SHA384, without_parameters(12));
static PKCS1_SHA512_ABSENT: Rsa = rsa(RSA_PKCS1_SHA512, without_parameters(13));
static PSS_SHA256: Rsa = rsa(RSA_PSS_SHA256, alg_id::RSA_PSS_SHA256);
static PSS_SHA384: Rsa = rsa(RSA_PSS_SHA384, alg_id::RSA_PSS_SHA384);
static PSS_SHA512: Rsa = rsa(RSA_PSS_SHA512, alg_id::RSA_PSS_SHA512);

/// A curve whose keys' signatures are checked whatever the digest was.
trait Curve {
    const KEY: AlgorithmIdentifier;
    fn verify(point: &[u8], digest: &[u8], signature: &[u8]) -> bool;
}

fn verify<C: ec::Curve>(point: &[u8], digest: &[u8], signature: &[u8]) -> bool {
    let key = ecdsa::PublicKey::<C>::from_x962_uncompressed(point).or_else(|| ecdsa::PublicKey::from_x962_compressed(point));
    key.is_some_and(|key| key.verify_already_hashed(digest, signature).is_ok())
}

impl Curve for ec::P256 {
    const KEY: AlgorithmIdentifier = alg_id::ECDSA_P256;
    fn verify(point: &[u8], digest: &[u8], signature: &[u8]) -> bool {
        verify::<ec::P256>(point, digest, signature)
    }
}

impl Curve for ec::P384 {
    const KEY: AlgorithmIdentifier = alg_id::ECDSA_P384;
    fn verify(point: &[u8], digest: &[u8], signature: &[u8]) -> bool {
        verify::<ec::P384>(point, digest, signature)
    }
}

/// Which BoringSSL has and its Rust crate has not.
struct P521;

impl Curve for P521 {
    const KEY: AlgorithmIdentifier = alg_id::ECDSA_P521;
    fn verify(point: &[u8], digest: &[u8], signature: &[u8]) -> bool {
        // SAFETY: the key is made, used and freed here alone; each pointer goes with the length of
        // what it points to; and the group is a constant of BoringSSL's, there for good.
        unsafe {
            let key = bssl_sys::EC_KEY_new();
            let good = !key.is_null()
                && bssl_sys::EC_KEY_set_group(key, bssl_sys::EC_group_p521()) == 1
                && bssl_sys::EC_KEY_oct2key(key, point.as_ptr(), point.len(), std::ptr::null_mut()) == 1
                && bssl_sys::ECDSA_verify(0, digest.as_ptr(), digest.len(), signature.as_ptr(), signature.len(), key) == 1;
            bssl_sys::EC_KEY_free(key);
            // What did not hold is in the thread's list of errors, which nobody here reads.
            bssl_sys::ERR_clear_error();
            good
        }
    }
}

struct Ecdsa<C, Digest>(AlgorithmIdentifier, PhantomData<fn() -> (C, Digest)>);

impl<C, Digest> std::fmt::Debug for Ecdsa<C, Digest> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Ecdsa({:?})", self.0)
    }
}

impl<C: Curve, Digest: Algorithm> SignatureVerificationAlgorithm for Ecdsa<C, Digest> {
    fn verify_signature(&self, key: &[u8], message: &[u8], signature: &[u8]) -> Result<(), InvalidSignature> {
        C::verify(key, &Digest::hash_to_vec(message), signature).then_some(()).ok_or(InvalidSignature)
    }

    fn public_key_alg_id(&self) -> AlgorithmIdentifier {
        C::KEY
    }

    fn signature_alg_id(&self) -> AlgorithmIdentifier {
        self.0
    }
}

static P256_SHA384: Ecdsa<ec::P256, Sha384> = Ecdsa(alg_id::ECDSA_SHA384, PhantomData);
static P256_SHA512: Ecdsa<ec::P256, Sha512> = Ecdsa(alg_id::ECDSA_SHA512, PhantomData);
static P384_SHA256: Ecdsa<ec::P384, Sha256> = Ecdsa(alg_id::ECDSA_SHA256, PhantomData);
static P384_SHA512: Ecdsa<ec::P384, Sha512> = Ecdsa(alg_id::ECDSA_SHA512, PhantomData);
static P521_SHA256: Ecdsa<P521, Sha256> = Ecdsa(alg_id::ECDSA_SHA256, PhantomData);
static P521_SHA384: Ecdsa<P521, Sha384> = Ecdsa(alg_id::ECDSA_SHA384, PhantomData);
static P521_SHA512: Ecdsa<P521, Sha512> = Ecdsa(alg_id::ECDSA_SHA512, PhantomData);

/// In the order rustls has them in on aws-lc-rs, which is the order they are offered in.
pub(crate) static ALGORITHMS: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: &[
        ECDSA_NISTP256_SHA256,
        &P256_SHA384,
        &P256_SHA512,
        &P384_SHA256,
        ECDSA_NISTP384_SHA384,
        &P384_SHA512,
        &P521_SHA256,
        &P521_SHA384,
        &P521_SHA512,
        ED25519,
        &PSS_SHA256,
        &PSS_SHA384,
        &PSS_SHA512,
        &PKCS1_SHA256,
        &PKCS1_SHA384,
        &PKCS1_SHA512,
        &PKCS1_SHA256_ABSENT,
        &PKCS1_SHA384_ABSENT,
        &PKCS1_SHA512_ABSENT,
    ],
    // (In TLS 1.2 these name no curve, so each of the three is tried; TLS 1.3 takes the first.)
    mapping: &[
        (SignatureScheme::ECDSA_NISTP384_SHA384, &[ECDSA_NISTP384_SHA384, &P256_SHA384, &P521_SHA384]),
        (SignatureScheme::ECDSA_NISTP256_SHA256, &[ECDSA_NISTP256_SHA256, &P384_SHA256, &P521_SHA256]),
        (SignatureScheme::ECDSA_NISTP521_SHA512, &[&P521_SHA512, &P384_SHA512, &P256_SHA512]),
        (SignatureScheme::ED25519, &[ED25519]),
        (SignatureScheme::RSA_PSS_SHA512, &[&PSS_SHA512]),
        (SignatureScheme::RSA_PSS_SHA384, &[&PSS_SHA384]),
        (SignatureScheme::RSA_PSS_SHA256, &[&PSS_SHA256]),
        (SignatureScheme::RSA_PKCS1_SHA512, &[&PKCS1_SHA512]),
        (SignatureScheme::RSA_PKCS1_SHA384, &[&PKCS1_SHA384]),
        (SignatureScheme::RSA_PKCS1_SHA256, &[&PKCS1_SHA256]),
    ],
};
