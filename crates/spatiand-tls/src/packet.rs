//! QUIC's packet protection (RFC 9001, 5) on BoringSSL, for rustls: the packets' keys and the
//! headers'. Written after rustls's own for ring and aws-lc-rs (src/crypto/ring/quic.rs; Apache-2.0,
//! ISC or MIT), whose limits these are.

use bssl_crypto::aead::{Aead, Aes128Gcm, Aes256Gcm, Chacha20Poly1305};
use bssl_crypto::{aes, chacha20};
use rustls::crypto::cipher::{AeadKey, Iv, Nonce};
use rustls::quic::{Algorithm, HeaderProtectionKey, PacketKey, Tag};
use rustls::Error;

const TAG: usize = 16;
const SAMPLE: usize = 16;

pub(crate) enum Keys {
    Aes128,
    Aes256,
    ChaCha20,
}
pub(crate) static AES_128: Keys = Keys::Aes128;
pub(crate) static AES_256: Keys = Keys::Aes256;
pub(crate) static CHACHA20: Keys = Keys::ChaCha20;

fn sized<const N: usize>(key: &[u8]) -> [u8; N] {
    key.try_into().expect("a key of the length that aead_key_len gave")
}

impl Keys {
    fn packet(&self, key: &[u8], iv: Iv) -> Box<dyn PacketKey> {
        match self {
            Keys::Aes128 => Box::new(Packet { key: Aes128Gcm::new(&sized(key)), iv, confidentiality: 1 << 23, integrity: 1 << 52 }),
            Keys::Aes256 => Box::new(Packet { key: Aes256Gcm::new(&sized(key)), iv, confidentiality: 1 << 23, integrity: 1 << 52 }),
            Keys::ChaCha20 => Box::new(Packet { key: Chacha20Poly1305::new(&sized(key)), iv, confidentiality: u64::MAX, integrity: 1 << 36 }),
        }
    }

    fn header(&self, key: &[u8]) -> Header {
        match self {
            Keys::Aes128 => Header::Aes(aes::EncryptKey::new_128(&sized(key))),
            Keys::Aes256 => Header::Aes(aes::EncryptKey::new_256(&sized(key))),
            Keys::ChaCha20 => Header::ChaCha20(sized(key)),
        }
    }
}

impl Algorithm for Keys {
    fn packet_key(&self, key: AeadKey, iv: Iv) -> Box<dyn PacketKey> {
        self.packet(key.as_ref(), iv)
    }

    fn header_protection_key(&self, key: AeadKey) -> Box<dyn HeaderProtectionKey> {
        Box::new(self.header(key.as_ref()))
    }

    fn aead_key_len(&self) -> usize {
        match self {
            Keys::Aes128 => 16,
            Keys::Aes256 | Keys::ChaCha20 => 32,
        }
    }
}

struct Packet<A> {
    key: A,
    iv: Iv,
    confidentiality: u64,
    integrity: u64,
}

// **A nonce is never used twice with one key**, though nothing in these types keeps a caller from it: they
// are handed a packet's number, as rustls's trait has it. The nonce is the key's IV with the number's
// eight bytes put on it by XOR (RFC 9001, 5.3), so under one key two numbers are two nonces; and
// quinn-proto gives a number once in the life of a space of numbers (`PacketSpace::get_tx_number`, which
// only counts up, and panics at 2^62), whether or not the keys change, sends what was lost
// in a new packet, and has a key for each space, direction and phase. (`..._for_path` is for QUIC over
// several paths, which quinn 0.11 has not: nobody calls it.)

// SAFETY: a `Packet` is Send and Sync by all it has but `key`, which holds an EVP_AEAD_CTX by a pointer.
// That is only ever read here: made whole in `Keys::packet`, freed when the box is dropped, by whoever
// has it last, and in between lent, as `&self`, to `EVP_AEAD_CTX_seal_scatter` and
// `EVP_AEAD_CTX_open_gather`, of each of which openssl/aead.h says: "This function may be called
// concurrently with itself or any other seal/open function on the same `EVP_AEAD_CTX`." Nothing in it is
// the thread's that made it. (BoringSSL's Rust crate does not say so of its type, and its adapters for
// TLS make the key ready anew for every record.) `one_key_serves_many_threads_at_once` runs under
// ThreadSanitizer: tools/tls-tsan.sh.
unsafe impl Send for Packet<Aes128Gcm> {}
unsafe impl Sync for Packet<Aes128Gcm> {}
unsafe impl Send for Packet<Aes256Gcm> {}
unsafe impl Sync for Packet<Aes256Gcm> {}
unsafe impl Send for Packet<Chacha20Poly1305> {}
unsafe impl Sync for Packet<Chacha20Poly1305> {}

impl<A: Aead<Nonce = [u8; 12], Tag = [u8; TAG]>> Packet<A> {
    fn open<'a>(&self, nonce: Nonce, header: &[u8], payload: &'a mut [u8]) -> Result<&'a [u8], Error> {
        let plain = payload.len().checked_sub(TAG).ok_or(Error::DecryptError)?;
        let (text, tag) = payload.split_at_mut(plain);
        let tag: [u8; TAG] = (&*tag).try_into().expect("what is after the text is the tag");
        self.key.open_in_place(&nonce.0, text, &tag, header).map_err(|_| Error::DecryptError)?;
        Ok(text)
    }
}

impl<A: Aead<Nonce = [u8; 12], Tag = [u8; TAG]>> PacketKey for Packet<A>
where
    Packet<A>: Send + Sync,
{
    fn encrypt_in_place(&self, number: u64, header: &[u8], payload: &mut [u8]) -> Result<Tag, Error> {
        Ok(Tag::from(&self.key.seal_in_place(&Nonce::new(&self.iv, number).0, payload, header)[..]))
    }

    fn encrypt_in_place_for_path(&self, path: u32, number: u64, header: &[u8], payload: &mut [u8]) -> Result<Tag, Error> {
        Ok(Tag::from(&self.key.seal_in_place(&Nonce::for_path(path, &self.iv, number).0, payload, header)[..]))
    }

    fn decrypt_in_place<'a>(&self, number: u64, header: &[u8], payload: &'a mut [u8]) -> Result<&'a [u8], Error> {
        self.open(Nonce::new(&self.iv, number), header, payload)
    }

    fn decrypt_in_place_for_path<'a>(&self, path: u32, number: u64, header: &[u8], payload: &'a mut [u8]) -> Result<&'a [u8], Error> {
        self.open(Nonce::for_path(path, &self.iv, number), header, payload)
    }

    fn tag_len(&self) -> usize {
        TAG
    }

    fn confidentiality_limit(&self) -> u64 {
        self.confidentiality
    }

    fn integrity_limit(&self) -> u64 {
        self.integrity
    }
}

enum Header {
    Aes(aes::EncryptKey),
    ChaCha20([u8; 32]),
}

impl Header {
    fn mask(&self, sample: &[u8]) -> Result<[u8; 5], Error> {
        let sample: &[u8; SAMPLE] = sample.try_into().map_err(|_| Error::General("sample of invalid length".into()))?;
        let mut mask = [0u8; 5];
        match self {
            Header::Aes(key) => mask.copy_from_slice(&key.encrypt(sample)[..5]),
            Header::ChaCha20(key) => {
                let (counter, nonce) = sample.split_at(4);
                let counter = u32::from_le_bytes(counter.try_into().expect("four bytes"));
                chacha20::apply_keystream(key, nonce.try_into().expect("the other twelve"), counter, &mut mask);
            }
        }
        Ok(mask)
    }

    /// RFC 9001, 5.4.1. `masked`: whether the header is protected now, so that the length of its
    /// packet number is to be read after the first byte is put right, not before.
    fn apply(&self, sample: &[u8], first: &mut u8, number: &mut [u8], masked: bool) -> Result<(), Error> {
        let [of_first, of_number @ ..] = self.mask(sample)?;
        if number.len() > of_number.len() {
            return Err(Error::General("packet number too long".into()));
        }
        let of_first = of_first & if *first & 0x80 != 0 { 0x0f } else { 0x1f };
        let plain = if masked { *first ^ of_first } else { *first };
        *first ^= of_first;
        for (byte, mask) in number.iter_mut().zip(of_number).take((plain & 0x03) as usize + 1) {
            *byte ^= mask;
        }
        Ok(())
    }
}

impl HeaderProtectionKey for Header {
    fn encrypt_in_place(&self, sample: &[u8], first: &mut u8, number: &mut [u8]) -> Result<(), Error> {
        self.apply(sample, first, number, false)
    }

    fn decrypt_in_place(&self, sample: &[u8], first: &mut u8, number: &mut [u8]) -> Result<(), Error> {
        self.apply(sample, first, number, true)
    }

    fn sample_len(&self) -> usize {
        SAMPLE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY: [(&Keys, usize); 3] = [(&AES_128, 16), (&AES_256, 32), (&CHACHA20, 32)];
    /// The last number a packet may have (RFC 9000, 12.3).
    const LAST: u64 = (1 << 62) - 1;

    fn unhex(text: &str) -> Vec<u8> {
        let text: String = text.split_whitespace().collect();
        (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap()).collect()
    }

    fn sealed(packet: &dyn PacketKey, number: u64, header: &[u8], plain: &[u8]) -> Vec<u8> {
        let mut whole = plain.to_vec();
        let tag = packet.encrypt_in_place(number, header, &mut whole).unwrap();
        whole.extend(tag.as_ref());
        whole
    }

    /// RFC 9001, A.5: a short packet by ChaCha20-Poly1305 from the secret on, its header and all; and
    /// the secret after it, a change of keys.
    #[test]
    fn chacha20_protects_a_packet_as_rfc_9001_has_it() {
        // HKDF-Expand-Label (RFC 8446, 7.1), by the HKDF of the suite's own that rustls uses.
        let suite = &crate::TLS13_CHACHA20_POLY1305_SHA256;
        let secret: [u8; 32] = unhex("9ac312a7f877468ebe69422748ad00a15443f18203a07d6060f688f30f21632b").try_into().unwrap();
        let expander = suite.hkdf_provider.expander_for_okm(&rustls::crypto::tls13::OkmBlock::new(&secret));
        let labelled = |label: &str, length: usize| {
            let label = format!("tls13 {label}");
            let mut out = vec![0; length];
            let info: [&[u8]; 4] = [&(length as u16).to_be_bytes(), &[label.len() as u8], label.as_bytes(), &[0]];
            expander.expand_slice(&info, &mut out).unwrap();
            out
        };
        let (key, iv) = (labelled("quic key", 32), labelled("quic iv", 12));
        let hp = labelled("quic hp", 32);
        assert_eq!(key, unhex("c6d98ff3441c3fe1b2182094f69caa2ed4b716b65488960a7a984979fb23e1c8"));
        assert_eq!(iv, unhex("e0459b3474bdd0e44a41c144"));
        assert_eq!(hp, unhex("25a282b9e82f06f21f488917a4fc8f1b73573685608597d0efcb076b0ab7a7a4"));
        assert_eq!(labelled("quic ku", 32), unhex("1223504755036d556342ee9361d253421a826c9ecdf3c7148684b36b714881f9"));

        let aead_key = |bytes: Vec<u8>| AeadKey::from(<[u8; 32]>::try_from(bytes).unwrap());
        assert_eq!(Nonce::new(&Iv::copy(&iv), 654360564).0.to_vec(), unhex("e0459b3474bdd0e46d417eb0"));
        let packet = CHACHA20.packet_key(aead_key(key), Iv::copy(&iv));
        let mut whole = unhex("4200bff4");
        let payload = sealed(&*packet, 654360564, &whole, &unhex("01"));
        assert_eq!(payload, unhex("655e5cd55c41f69080575d7999c25a5bfb"));
        whole.extend(payload);
        let header = CHACHA20.header_protection_key(aead_key(hp));
        let sample = whole[5..21].to_vec();
        assert_eq!(sample, unhex("5e5cd55c41f69080575d7999c25a5bfb"));
        let (first, rest) = whole.split_at_mut(1);
        header.encrypt_in_place(&sample, &mut first[0], &mut rest[..3]).unwrap();
        assert_eq!(whole, unhex("4cfe4189655e5cd55c41f69080575d7999c25a5bfb"));

        let (first, rest) = whole.split_at_mut(1);
        header.decrypt_in_place(&sample, &mut first[0], &mut rest[..3]).unwrap();
        assert_eq!(whole[..4], unhex("4200bff4"));
        let (clear, payload) = whole.split_at_mut(4);
        assert_eq!(packet.decrypt_in_place(654360564, clear, payload).unwrap(), [1]);
    }

    /// RFC 9001, 5.4 and A.2, A.3, A.5: the masks of a header, by AES and by ChaCha20.
    #[test]
    fn headers_are_masked_as_rfc_9001_has_it() {
        let aes = |key: &str| Header::Aes(aes::EncryptKey::new_128(&unhex(key).try_into().unwrap()));
        let chacha = Header::ChaCha20(unhex("25a282b9e82f06f21f488917a4fc8f1b73573685608597d0efcb076b0ab7a7a4").try_into().unwrap());
        for (header, sample, mask) in [
            (aes("9f50449e04a0e810283a1e9933adedd2"), "d1b1c98dd7689fb8ec11d242b123dc9b", "437b9aec36"),
            (aes("c206b8d9b9f0f37644430b490eeaa314"), "2cd0991cd25b0aac406a5816b6394100", "2ec0d8356a"),
            (chacha, "5e5cd55c41f69080575d7999c25a5bfb", "aefefe7d03"),
        ] {
            assert_eq!(header.mask(&unhex(sample)).unwrap().to_vec(), unhex(mask));
        }
    }

    /// Every length a packet's number is written in, in a long header and a short one: put on and taken
    /// off again, no more of the four bytes touched than the number has, and nothing at all by a sample
    /// that is not sixteen bytes.
    #[test]
    fn a_header_comes_back_whatever_the_length_of_its_number() {
        for (keys, length) in EVERY {
            let header = keys.header(&[9; 32][..length]);
            assert_eq!(header.sample_len(), 16);
            for form in [0x40u8, 0xc0] {
                for bytes in 0..4u8 {
                    let (first, number) = (form | bytes, [1, 2, 3, 4]);
                    let (mut f, mut n) = (first, number);
                    header.encrypt_in_place(&[5; 16], &mut f, &mut n).unwrap();
                    assert_eq!(f & 0xe0, first & 0xe0, "the form and the bit that is always set are in the clear");
                    assert_eq!(n[bytes as usize + 1..], number[bytes as usize + 1..], "what is after the number is not its");
                    assert_ne!(n[..bytes as usize + 1], number[..bytes as usize + 1]);
                    header.decrypt_in_place(&[5; 16], &mut f, &mut n).unwrap();
                    assert_eq!((f, n), (first, number));
                    for wrong in [&[5; 15][..], &[5; 17], &[]] {
                        assert!(header.encrypt_in_place(wrong, &mut f, &mut n).is_err() && header.decrypt_in_place(wrong, &mut f, &mut n).is_err());
                    }
                    assert!(header.encrypt_in_place(&[5; 16], &mut f, &mut [0; 5]).is_err(), "no number has five");
                    assert_eq!((f, n), (first, number));
                }
            }
        }
    }

    /// A packet as BoringSSL seals the same bytes by its other interface, with the nonce worked out here
    /// by hand; from the first number to the last, and with nothing in it.
    #[test]
    fn the_nonce_is_the_iv_with_the_number_on_it() {
        let iv = [0xa0, 0xa1, 0xa2, 0xa3, 0xff, 0x5a, 0, 1, 2, 3, 4, 5];
        for (keys, length) in EVERY {
            assert_eq!(keys.aead_key_len(), length);
            let packet = keys.packet(&[7; 32][..length], Iv::copy(&iv));
            assert_eq!(packet.tag_len(), 16);
            for number in [0, 1, 255, 256, u32::MAX as u64 + 1, LAST - 1, LAST] {
                let mut nonce = iv;
                nonce[4..].copy_from_slice(&(u64::from_be_bytes(iv[4..].try_into().unwrap()) ^ number).to_be_bytes());
                for plain in [&b""[..], b"x", b"a picture's part", &[3; 1400]] {
                    let by_hand = match keys {
                        Keys::Aes128 => Aes128Gcm::new(&[7; 16]).seal(&nonce, plain, b"head"),
                        Keys::Aes256 => Aes256Gcm::new(&[7; 32]).seal(&nonce, plain, b"head"),
                        Keys::ChaCha20 => Chacha20Poly1305::new(&[7; 32]).seal(&nonce, plain, b"head"),
                    };
                    let mut whole = sealed(&*packet, number, b"head", plain);
                    assert_eq!(whole, by_hand, "{length} bytes of key, number {number}");
                    assert_eq!(packet.decrypt_in_place(number, b"head", &mut whole).unwrap(), plain);
                }
            }
        }
    }

    /// Another number, another header, any bit of the packet or of its tag, a byte short or long, and
    /// less than a tag altogether.
    #[test]
    fn a_changed_packet_does_not_open() {
        for (keys, length) in EVERY {
            let packet = keys.packet(&[7; 32][..length], Iv::copy(&[3; 12]));
            let whole = sealed(&*packet, LAST, b"head", b"a picture's part");
            let opens = |number, header: &[u8], payload: &[u8]| packet.decrypt_in_place(number, header, &mut payload.to_vec()).is_ok();
            assert!(opens(LAST, b"head", &whole));
            assert!(!opens(LAST - 1, b"head", &whole) && !opens(0, b"head", &whole));
            assert!(!opens(LAST, b"heae", &whole) && !opens(LAST, b"hea", &whole) && !opens(LAST, b"", &whole));
            for bit in 0..whole.len() * 8 {
                let mut changed = whole.clone();
                changed[bit / 8] ^= 1 << (bit % 8);
                assert!(!opens(LAST, b"head", &changed), "bit {bit}");
            }
            for short in 0..whole.len() {
                assert!(!opens(LAST, b"head", &whole[..short]), "{short} bytes of it");
            }
            assert!(!opens(LAST, b"head", &[&whole[..], &[0]].concat()));
            // Nothing but a tag, right and wrong.
            let empty = sealed(&*packet, 4, b"head", b"");
            assert!(opens(4, b"head", &empty) && !opens(5, b"head", &empty));
        }
    }

    /// The limits are rustls's own for these ciphers in QUIC (RFC 9001, 6.6 and B.1).
    #[test]
    fn a_key_is_changed_in_time() {
        for (keys, length) in EVERY {
            let packet = keys.packet(&[7; 32][..length], Iv::copy(&[3; 12]));
            let limits = (packet.confidentiality_limit(), packet.integrity_limit());
            assert_eq!(limits, if matches!(keys, Keys::ChaCha20) { (u64::MAX, 1 << 36) } else { (1 << 23, 1 << 52) });
        }
    }

    /// One key lent to eight threads, sealing and opening at once: what each gets is what one alone
    /// gets. Under ThreadSanitizer (tools/tls-tsan.sh) it says that none of them writes where another
    /// reads, BoringSSL's C among it.
    #[test]
    fn one_key_serves_many_threads_at_once() {
        for (keys, length) in EVERY {
            let packet = keys.packet(&[7; 32][..length], Iv::copy(&[3; 12]));
            let alone: Vec<Vec<u8>> = (0..64).map(|n| sealed(&*packet, n, b"head", &[n as u8; 600])).collect();
            std::thread::scope(|scope| {
                let at_work = [0, 1, 2, 3, 4, 5, 6, 7].map(|thread| {
                    let (packet, alone) = (&*packet, &alone);
                    scope.spawn(move || {
                        for n in (0..64).cycle().skip(thread * 7).take(640) {
                            let mut whole = sealed(packet, n, b"head", &[n as u8; 600]);
                            assert_eq!(whole, alone[n as usize]);
                            assert_eq!(packet.decrypt_in_place(n, b"head", &mut whole).unwrap(), [n as u8; 600]);
                            whole.truncate(17);
                            assert!(packet.decrypt_in_place(n, b"head", &mut whole).is_err());
                        }
                    })
                });
                // Joined one by one: the sanitizer knows a join, and not how a scope ends.
                at_work.map(|thread| thread.join().unwrap());
            });
        }
    }
}
