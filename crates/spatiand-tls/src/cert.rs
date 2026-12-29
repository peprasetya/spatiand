//! The self-signed certificates the programs show each other, made with BoringSSL's keys: rcgen
//! writes the certificate, and is built without a crypto library of its own.

use bssl_crypto::digest::Sha256;
use bssl_crypto::ec::{P256, P384};
use bssl_crypto::{ecdsa, rsa};
use rcgen::{CertificateParams, DnType, PublicKeyData, SerialNumber, SignatureAlgorithm, SigningKey};
use rustls::pki_types::CertificateDer;

/// A key that signs its own certificate: P-384 with SHA-384, as rcgen makes one unasked, or an
/// RSA key as adb has it.
struct Key {
    kind: Kind,
    public: Vec<u8>,
}

enum Kind {
    P384(ecdsa::PrivateKey<P384>),
    Rsa(rsa::PrivateKey),
}

impl PublicKeyData for Key {
    fn der_bytes(&self) -> &[u8] {
        &self.public
    }

    fn algorithm(&self) -> &'static SignatureAlgorithm {
        match self.kind {
            Kind::P384(_) => &rcgen::PKCS_ECDSA_P384_SHA384,
            Kind::Rsa(_) => &rcgen::PKCS_RSA_SHA256,
        }
    }
}

impl SigningKey for Key {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
        Ok(match &self.kind {
            Kind::P384(key) => key.sign(message),
            Kind::Rsa(key) => key.sign_pkcs1::<Sha256>(message),
        })
    }
}

impl Key {
    fn certificate(&self, mut params: CertificateParams) -> Result<CertificateDer<'static>, rcgen::Error> {
        // As rcgen makes one where it has a crypto library: twenty bytes of the public key's
        // digest, the first bit clear.
        let mut serial = bssl_crypto::digest::Sha256::hash(&self.public)[..20].to_vec();
        serial[0] &= 0x7f;
        params.serial_number = Some(SerialNumber::from(serial));
        Ok(params.self_signed(self)?.der().clone())
    }
}

/// A new P-384 key, PKCS#8, and its certificate for `name`.
pub fn new_self_signed(name: &str) -> Result<(CertificateDer<'static>, Vec<u8>), String> {
    let private = ecdsa::PrivateKey::<P384>::generate();
    let pkcs8 = private.to_der_private_key_info().as_ref().to_vec();
    let key = Key { public: private.to_x962_uncompressed().as_ref().to_vec(), kind: Kind::P384(private) };
    let params = CertificateParams::new(vec![name.to_string()]).map_err(|e| e.to_string())?;
    Ok((key.certificate(params).map_err(|e| e.to_string())?, pkcs8))
}

/// A certificate for the RSA key in `pkcs8`, its subject `name`.
pub fn self_signed_rsa(pkcs8: &[u8], name: &str) -> Result<CertificateDer<'static>, String> {
    let private = rsa::PrivateKey::from_der_private_key_info(pkcs8).ok_or("not an RSA key")?;
    let key = Key { public: private.as_public().to_der_rsa_public_key().as_ref().to_vec(), kind: Kind::Rsa(private) };
    let mut params = CertificateParams::new(Vec::<String>::new()).map_err(|e| e.to_string())?;
    params.distinguished_name.push(DnType::CommonName, name);
    key.certificate(params).map_err(|e| e.to_string())
}

/// Whether `certificate` is known to be of another key than `pkcs8`: the public half of the key, a point
/// of P-384 or of P-256, is written in its own certificate and in no other.
pub fn is_anothers(certificate: &CertificateDer<'_>, pkcs8: &[u8]) -> bool {
    let point = ecdsa::PrivateKey::<P384>::from_der_private_key_info(pkcs8)
        .map(|key| key.to_x962_uncompressed().as_ref().to_vec())
        .or_else(|| ecdsa::PrivateKey::<P256>::from_der_private_key_info(pkcs8).map(|key| key.to_x962_uncompressed().as_ref().to_vec()));
    point.is_some_and(|point| !certificate.windows(point.len()).any(|there| there == point))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_certificate_is_its_keys_and_no_others() {
        let ((one, its), (two, other)) = (new_self_signed("spatiand").unwrap(), new_self_signed("spatiand").unwrap());
        assert!(!is_anothers(&one, &its) && !is_anothers(&two, &other));
        assert!(is_anothers(&one, &other) && is_anothers(&two, &its));
        // A key of the other curve, and what is no key of either: nothing is known of that.
        let p256 = ecdsa::PrivateKey::<P256>::generate().to_der_private_key_info().as_ref().to_vec();
        assert!(is_anothers(&one, &p256));
        assert!(!is_anothers(&one, b"no key") && !is_anothers(&one, b""));
    }
}
