//! QUIC's handshake for quinn by rustls, with whatever crypto provider the configuration has.
//!
//! quinn has this itself (quinn-proto 0.11.19, src/crypto/rustls.rs and ring_like.rs; MIT or
//! Apache-2.0), but only together with aws-lc-rs or ring. This is that code, with BoringSSL for the
//! little it computes itself: a Retry packet's tag, the tokens' keys and the stateless resets'.
//! Followed at each new quinn; gone when quinn has its session without a crypto library of its own.

use std::net::SocketAddr;
use std::{any::Any, io, str, sync::Arc};

use bssl_crypto::aead::{Aead, Aes128Gcm, Aes256Gcm};
use bssl_crypto::hkdf::{HkdfSha256, Prk, Salt};
use bssl_crypto::hmac::HmacSha256;
use bytes::BytesMut;
use quinn_proto::crypto::{
    self, CryptoError, ExportKeyingMaterialError, HeaderKey, KeyPair, Keys, UnsupportedVersion,
};
use quinn_proto::transport_parameters::TransportParameters;
use quinn_proto::{ConnectError, ConnectionId, Side, TransportError, TransportErrorCode};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::quic::{Connection, HeaderProtectionKey, KeyChange, PacketKey, Secrets, Suite, Version};

/// An endpoint that listens at `at` and answers as `config` says.
pub fn server(config: quinn::ServerConfig, at: SocketAddr) -> io::Result<quinn::Endpoint> {
    endpoint(Some(config), std::net::UdpSocket::bind(at)?)
}

/// One that only calls, from `at`: IPv4 as well where that is IPv6's any address.
pub fn client(at: SocketAddr) -> io::Result<quinn::Endpoint> {
    let socket = socket2::Socket::new(socket2::Domain::for_address(at), socket2::Type::DGRAM, Some(socket2::Protocol::UDP))?;
    if at.is_ipv6() {
        // Where it cannot be both it is IPv6's alone.
        let _ = socket.set_only_v6(false);
    }
    socket.bind(&at.into())?;
    endpoint(None, socket.into())
}

/// Either, on a socket of the caller's.
pub fn endpoint(config: Option<quinn::ServerConfig>, socket: std::net::UdpSocket) -> io::Result<quinn::Endpoint> {
    let runtime = quinn::default_runtime().ok_or_else(|| io::Error::other("no async runtime to run the connection on"))?;
    let resets = quinn::EndpointConfig::new(Arc::new(ResetKey(bssl_crypto::rand_array())));
    quinn::Endpoint::new(resets, config, socket, runtime)
}

/// quinn's configuration for a server with this TLS (which must be of 1.3), its tokens' key fresh.
pub fn server_config(tls: rustls::ServerConfig) -> Result<quinn::ServerConfig, NoInitialCipherSuite> {
    let key = HkdfSha256::extract(&bssl_crypto::rand_array::<64>(), Salt::None);
    Ok(quinn::ServerConfig::new(Arc::new(QuicServerConfig::try_from(tls)?), Arc::new(TokenKey(key))))
}

/// And for a client.
pub fn client_config(tls: rustls::ClientConfig) -> Result<quinn::ClientConfig, NoInitialCipherSuite> {
    Ok(quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?)))
}

struct ResetKey([u8; 64]);

impl crypto::HmacKey for ResetKey {
    fn sign(&self, data: &[u8], out: &mut [u8]) {
        out.copy_from_slice(&HmacSha256::mac(&self.0, data));
    }

    fn signature_len(&self) -> usize {
        32
    }

    fn verify(&self, data: &[u8], signature: &[u8]) -> Result<(), CryptoError> {
        let mut mac = HmacSha256::new_from_slice(&self.0);
        mac.update(data);
        mac.verify_slice(signature).map_err(|_| CryptoError)
    }
}

struct TokenKey(Prk);

impl crypto::HandshakeTokenKey for TokenKey {
    fn aead_from_hkdf(&self, random: &[u8]) -> Box<dyn crypto::AeadKey> {
        Box::new(Token(Aes256Gcm::new(&self.0.expand(random))))
    }
}

/// A token's key, used for that token alone: hence a nonce of nothing.
struct Token(Aes256Gcm);

impl crypto::AeadKey for Token {
    fn seal(&self, data: &mut Vec<u8>, additional_data: &[u8]) -> Result<(), CryptoError> {
        let tag = self.0.seal_in_place(&[0; 12], data, additional_data);
        data.extend_from_slice(&tag);
        Ok(())
    }

    fn open<'a>(&self, data: &'a mut [u8], additional_data: &[u8]) -> Result<&'a mut [u8], CryptoError> {
        let (text, tag) = data.split_at_mut(data.len().checked_sub(16).ok_or(CryptoError)?);
        let tag: [u8; 16] = (&*tag).try_into().map_err(|_| CryptoError)?;
        self.0.open_in_place(&[0; 12], text, &tag, additional_data).map_err(|_| CryptoError)?;
        Ok(text)
    }
}

fn rustls_side(side: Side) -> rustls::Side {
    match side {
        Side::Client => rustls::Side::Client,
        Side::Server => rustls::Side::Server,
    }
}

/// A rustls TLS session
pub struct TlsSession {
    version: Version,
    got_handshake_data: bool,
    next_secrets: Option<Secrets>,
    inner: Connection,
    suite: Suite,
}

impl TlsSession {
    fn side(&self) -> Side {
        match self.inner {
            Connection::Client(_) => Side::Client,
            Connection::Server(_) => Side::Server,
        }
    }
}

impl crypto::Session for TlsSession {
    fn initial_keys(&self, dst_cid: &ConnectionId, side: Side) -> Keys {
        initial_keys(self.version, *dst_cid, side, &self.suite)
    }

    fn handshake_data(&self) -> Option<Box<dyn Any>> {
        if !self.got_handshake_data {
            return None;
        }
        Some(Box::new(HandshakeData {
            protocol: self.inner.alpn_protocol().map(|x| x.into()),
            server_name: match self.inner {
                Connection::Client(_) => None,
                Connection::Server(ref session) => session.server_name().map(|x| x.into()),
            },
        }))
    }

    /// For the rustls `TlsSession`, the `Any` type is `Vec<rustls::pki_types::CertificateDer>`
    fn peer_identity(&self) -> Option<Box<dyn Any>> {
        self.inner.peer_certificates().map(|v| -> Box<dyn Any> {
            Box::new(
                v.iter()
                    .map(|v| v.clone().into_owned())
                    .collect::<Vec<CertificateDer<'static>>>(),
            )
        })
    }

    fn early_crypto(&self) -> Option<(Box<dyn HeaderKey>, Box<dyn crypto::PacketKey>)> {
        let keys = self.inner.zero_rtt_keys()?;
        Some((Box::new(Header(keys.header)), Box::new(Packet(keys.packet))))
    }

    fn early_data_accepted(&self) -> Option<bool> {
        match self.inner {
            Connection::Client(ref session) => Some(session.is_early_data_accepted()),
            _ => None,
        }
    }

    fn is_handshaking(&self) -> bool {
        self.inner.is_handshaking()
    }

    fn read_handshake(&mut self, buf: &[u8]) -> Result<bool, TransportError> {
        // (Which space it came in is not told here; quinn itself calls this one.)
        #[allow(deprecated)]
        self.inner.read_hs(buf).map_err(|e| {
            if let Some(alert) = self.inner.alert() {
                TransportError {
                    code: TransportErrorCode::crypto(alert.into()),
                    frame: None,
                    reason: e.to_string(),
                }
            } else {
                TransportError {
                    code: TransportErrorCode::PROTOCOL_VIOLATION,
                    frame: None,
                    reason: format!("TLS error: {e}"),
                }
            }
        })?;
        if !self.got_handshake_data {
            // Hack around the lack of an explicit signal from rustls to reflect ClientHello being
            // ready on incoming connections, or ALPN negotiation completing on outgoing
            // connections.
            let have_server_name = match self.inner {
                Connection::Client(_) => false,
                Connection::Server(ref session) => session.server_name().is_some(),
            };
            if self.inner.alpn_protocol().is_some() || have_server_name || !self.is_handshaking() {
                self.got_handshake_data = true;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn transport_parameters(&self) -> Result<Option<TransportParameters>, TransportError> {
        match self.inner.quic_transport_parameters() {
            None => Ok(None),
            Some(buf) => match TransportParameters::read(self.side(), &mut io::Cursor::new(buf)) {
                Ok(params) => Ok(Some(params)),
                Err(e) => Err(e.into()),
            },
        }
    }

    fn write_handshake(&mut self, buf: &mut Vec<u8>) -> Option<Keys> {
        let keys = match self.inner.write_hs(buf)? {
            KeyChange::Handshake { keys } => keys,
            KeyChange::OneRtt { keys, next } => {
                self.next_secrets = Some(next);
                keys
            }
        };

        Some(Keys {
            header: KeyPair {
                local: Box::new(Header(keys.local.header)),
                remote: Box::new(Header(keys.remote.header)),
            },
            packet: KeyPair {
                local: Box::new(Packet(keys.local.packet)),
                remote: Box::new(Packet(keys.remote.packet)),
            },
        })
    }

    fn next_1rtt_keys(&mut self) -> Option<KeyPair<Box<dyn crypto::PacketKey>>> {
        let secrets = self.next_secrets.as_mut()?;
        let keys = secrets.next_packet_keys();
        Some(KeyPair {
            local: Box::new(Packet(keys.local)),
            remote: Box::new(Packet(keys.remote)),
        })
    }

    fn is_valid_retry(&self, orig_dst_cid: &ConnectionId, header: &[u8], payload: &[u8]) -> bool {
        let tag_start = match payload.len().checked_sub(16) {
            Some(x) => x,
            None => return false,
        };

        let mut pseudo_packet =
            Vec::with_capacity(header.len() + payload.len() + orig_dst_cid.len() + 1);
        pseudo_packet.push(orig_dst_cid.len() as u8);
        pseudo_packet.extend_from_slice(orig_dst_cid);
        pseudo_packet.extend_from_slice(header);
        let tag_start = tag_start + pseudo_packet.len();
        pseudo_packet.extend_from_slice(payload);

        let (nonce, key) = match self.version {
            Version::V1 => (RETRY_INTEGRITY_NONCE_V1, RETRY_INTEGRITY_KEY_V1),
            Version::V1Draft => (RETRY_INTEGRITY_NONCE_DRAFT, RETRY_INTEGRITY_KEY_DRAFT),
            _ => unreachable!(),
        };

        let (aad, tag) = pseudo_packet.split_at(tag_start);
        tag.try_into().is_ok_and(|tag| Aes128Gcm::new(&key).open_in_place(&nonce, &mut [], tag, aad).is_ok())
    }

    fn export_keying_material(
        &self,
        output: &mut [u8],
        label: &[u8],
        context: &[u8],
    ) -> Result<(), ExportKeyingMaterialError> {
        self.inner
            .export_keying_material(output, label, Some(context))
            .map_err(|_| ExportKeyingMaterialError)?;
        Ok(())
    }
}

const RETRY_INTEGRITY_KEY_DRAFT: [u8; 16] = [
    0xcc, 0xce, 0x18, 0x7e, 0xd0, 0x9a, 0x09, 0xd0, 0x57, 0x28, 0x15, 0x5a, 0x6c, 0xb9, 0x6b, 0xe1,
];
const RETRY_INTEGRITY_NONCE_DRAFT: [u8; 12] = [
    0xe5, 0x49, 0x30, 0xf9, 0x7f, 0x21, 0x36, 0xf0, 0x53, 0x0a, 0x8c, 0x1c,
];

const RETRY_INTEGRITY_KEY_V1: [u8; 16] = [
    0xbe, 0x0c, 0x69, 0x0b, 0x9f, 0x66, 0x57, 0x5a, 0x1d, 0x76, 0x6b, 0x54, 0xe3, 0x68, 0xc8, 0x4e,
];
const RETRY_INTEGRITY_NONCE_V1: [u8; 12] = [
    0x46, 0x15, 0x99, 0xd3, 0x5d, 0x63, 0x2b, 0xf2, 0x23, 0x98, 0x25, 0xbb,
];

struct Header(Box<dyn HeaderProtectionKey>);

impl HeaderKey for Header {
    fn decrypt(&self, pn_offset: usize, packet: &mut [u8]) {
        let (header, sample) = packet.split_at_mut(pn_offset + 4);
        let (first, rest) = header.split_at_mut(1);
        let pn_end = Ord::min(pn_offset + 3, rest.len());
        self.0.decrypt_in_place(
            &sample[..self.sample_size()],
            &mut first[0],
            &mut rest[pn_offset - 1..pn_end],
        )
        .unwrap();
    }

    fn encrypt(&self, pn_offset: usize, packet: &mut [u8]) {
        let (header, sample) = packet.split_at_mut(pn_offset + 4);
        let (first, rest) = header.split_at_mut(1);
        let pn_end = Ord::min(pn_offset + 3, rest.len());
        self.0.encrypt_in_place(
            &sample[..self.sample_size()],
            &mut first[0],
            &mut rest[pn_offset - 1..pn_end],
        )
        .unwrap();
    }

    fn sample_size(&self) -> usize {
        self.0.sample_len()
    }
}

/// Authentication data for (rustls) TLS session
pub struct HandshakeData {
    /// The negotiated application protocol, if ALPN is in use
    ///
    /// Guaranteed to be set if a nonempty list of protocols was specified for this connection.
    pub protocol: Option<Vec<u8>>,
    /// The server name specified by the client, if any
    ///
    /// Always `None` for outgoing connections
    pub server_name: Option<String>,
}

/// A TLS client's configuration, as quinn takes one.
pub struct QuicClientConfig {
    inner: Arc<rustls::ClientConfig>,
    initial: Suite,
}

impl crypto::ClientConfig for QuicClientConfig {
    fn start_session(
        self: Arc<Self>,
        version: u32,
        server_name: &str,
        params: &TransportParameters,
    ) -> Result<Box<dyn crypto::Session>, ConnectError> {
        let version = interpret_version(version)?;
        Ok(Box::new(TlsSession {
            version,
            got_handshake_data: false,
            next_secrets: None,
            inner: rustls::quic::Connection::Client(
                rustls::quic::ClientConnection::new(
                    self.inner.clone(),
                    version,
                    ServerName::try_from(server_name)
                        .map_err(|_| ConnectError::InvalidServerName(server_name.into()))?
                        .to_owned(),
                    to_vec(params),
                )
                .unwrap(),
            ),
            suite: self.initial,
        }))
    }
}

impl TryFrom<rustls::ClientConfig> for QuicClientConfig {
    type Error = NoInitialCipherSuite;

    fn try_from(inner: rustls::ClientConfig) -> Result<Self, Self::Error> {
        Arc::new(inner).try_into()
    }
}

impl TryFrom<Arc<rustls::ClientConfig>> for QuicClientConfig {
    type Error = NoInitialCipherSuite;

    fn try_from(inner: Arc<rustls::ClientConfig>) -> Result<Self, Self::Error> {
        Ok(Self {
            initial: initial_suite_from_provider(inner.crypto_provider())
                .ok_or(NoInitialCipherSuite { specific: false })?,
            inner,
        })
    }
}

/// The initial cipher suite (AES-128-GCM-SHA256) is not available
///
/// When the cipher suite is supplied `with_initial()`, it must be
/// [`CipherSuite::TLS13_AES_128_GCM_SHA256`]. When the cipher suite is derived from a config's
/// [`CryptoProvider`][provider], that provider must reference a cipher suite with the same ID.
///
/// [provider]: rustls::crypto::CryptoProvider
#[derive(Clone, Debug)]
pub struct NoInitialCipherSuite {
    /// Whether the initial cipher suite was supplied by the caller
    specific: bool,
}

impl std::fmt::Display for NoInitialCipherSuite {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self.specific {
            true => "invalid cipher suite specified",
            false => "no initial cipher suite found",
        })
    }
}

impl std::error::Error for NoInitialCipherSuite {}

/// A TLS server's configuration, as quinn takes one.
pub struct QuicServerConfig {
    inner: Arc<rustls::ServerConfig>,
    initial: Suite,
}

impl TryFrom<rustls::ServerConfig> for QuicServerConfig {
    type Error = NoInitialCipherSuite;

    fn try_from(inner: rustls::ServerConfig) -> Result<Self, Self::Error> {
        Arc::new(inner).try_into()
    }
}

impl TryFrom<Arc<rustls::ServerConfig>> for QuicServerConfig {
    type Error = NoInitialCipherSuite;

    fn try_from(inner: Arc<rustls::ServerConfig>) -> Result<Self, Self::Error> {
        Ok(Self {
            initial: initial_suite_from_provider(inner.crypto_provider())
                .ok_or(NoInitialCipherSuite { specific: false })?,
            inner,
        })
    }
}

impl crypto::ServerConfig for QuicServerConfig {
    fn start_session(
        self: Arc<Self>,
        version: u32,
        params: &TransportParameters,
    ) -> Box<dyn crypto::Session> {
        // Safe: `start_session()` is never called if `initial_keys()` rejected `version`
        let version = interpret_version(version).unwrap();
        Box::new(TlsSession {
            version,
            got_handshake_data: false,
            next_secrets: None,
            inner: rustls::quic::Connection::Server(
                rustls::quic::ServerConnection::new(self.inner.clone(), version, to_vec(params))
                    .unwrap(),
            ),
            suite: self.initial,
        })
    }

    fn initial_keys(
        &self,
        version: u32,
        dst_cid: &ConnectionId,
    ) -> Result<Keys, UnsupportedVersion> {
        let version = interpret_version(version)?;
        Ok(initial_keys(version, *dst_cid, Side::Server, &self.initial))
    }

    fn retry_tag(&self, version: u32, orig_dst_cid: &ConnectionId, packet: &[u8]) -> [u8; 16] {
        // Safe: `start_session()` is never called if `initial_keys()` rejected `version`
        let version = interpret_version(version).unwrap();
        let (nonce, key) = match version {
            Version::V1 => (RETRY_INTEGRITY_NONCE_V1, RETRY_INTEGRITY_KEY_V1),
            Version::V1Draft => (RETRY_INTEGRITY_NONCE_DRAFT, RETRY_INTEGRITY_KEY_DRAFT),
            _ => unreachable!(),
        };

        let mut pseudo_packet = Vec::with_capacity(packet.len() + orig_dst_cid.len() + 1);
        pseudo_packet.push(orig_dst_cid.len() as u8);
        pseudo_packet.extend_from_slice(orig_dst_cid);
        pseudo_packet.extend_from_slice(packet);

        Aes128Gcm::new(&key).seal_in_place(&nonce, &mut [], &pseudo_packet)
    }
}

fn initial_suite_from_provider(
    provider: &Arc<rustls::crypto::CryptoProvider>,
) -> Option<Suite> {
    provider
        .cipher_suites
        .iter()
        .find_map(|cs| match (cs.suite(), cs.tls13()) {
            (rustls::CipherSuite::TLS13_AES_128_GCM_SHA256, Some(suite)) => {
                Some(suite.quic_suite())
            }
            _ => None,
        })
        .flatten()
}

fn to_vec(params: &TransportParameters) -> Vec<u8> {
    let mut bytes = Vec::new();
    params.write(&mut bytes);
    bytes
}

fn initial_keys(
    version: Version,
    dst_cid: ConnectionId,
    side: Side,
    suite: &Suite,
) -> Keys {
    let keys = suite.keys(&dst_cid, rustls_side(side), version);
    Keys {
        header: KeyPair {
            local: Box::new(Header(keys.local.header)),
            remote: Box::new(Header(keys.remote.header)),
        },
        packet: KeyPair {
            local: Box::new(Packet(keys.local.packet)),
            remote: Box::new(Packet(keys.remote.packet)),
        },
    }
}

struct Packet(Box<dyn PacketKey>);

impl crypto::PacketKey for Packet {
    fn encrypt(&self, packet: u64, buf: &mut [u8], header_len: usize) {
        let (header, payload_tag) = buf.split_at_mut(header_len);
        let (payload, tag_storage) = payload_tag.split_at_mut(payload_tag.len() - self.tag_len());
        let tag = self.0.encrypt_in_place(packet, &*header, payload).unwrap();
        tag_storage.copy_from_slice(tag.as_ref());
    }

    fn decrypt(
        &self,
        packet: u64,
        header: &[u8],
        payload: &mut BytesMut,
    ) -> Result<(), CryptoError> {
        let plain = self
            .0
            .decrypt_in_place(packet, header, payload.as_mut())
            .map_err(|_| CryptoError)?;
        let plain_len = plain.len();
        payload.truncate(plain_len);
        Ok(())
    }

    fn tag_len(&self) -> usize {
        self.0.tag_len()
    }

    fn confidentiality_limit(&self) -> u64 {
        self.0.confidentiality_limit()
    }

    fn integrity_limit(&self) -> u64 {
        self.0.integrity_limit()
    }
}

fn interpret_version(version: u32) -> Result<Version, UnsupportedVersion> {
    match version {
        0xff00_001d..=0xff00_0020 => Ok(Version::V1Draft),
        0x0000_0001 | 0xff00_0021..=0xff00_0022 => Ok(Version::V1),
        _ => Err(UnsupportedVersion),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quinn_proto::crypto::{ClientConfig as _, ServerConfig as _};

    fn unhex(text: &str) -> Vec<u8> {
        let text: String = text.split_whitespace().collect();
        (0..text.len() / 2).map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap()).collect()
    }

    /// An end's, with nothing said but a source of no length (which quinn gives no other way to make).
    fn parameters() -> TransportParameters {
        TransportParameters::read(Side::Server, &mut &[0x0f, 0][..]).unwrap()
    }

    /// RFC 9001's: the destination the client chose for its first packet.
    fn first_destination() -> ConnectionId {
        ConnectionId::new(&unhex("8394c8f03e515708"))
    }

    fn configurations(suite: rustls::CipherSuite) -> (Arc<QuicClientConfig>, Arc<QuicServerConfig>) {
        let (certificate, key) = crate::cert::new_self_signed("spatiand").unwrap();
        let mut provider = (*crate::provider()).clone();
        // The one asked for before the one that a first packet needs.
        provider.cipher_suites.retain(|s| s.tls13().is_some());
        provider.cipher_suites.sort_by_key(|s| s.suite() != suite);
        let provider = Arc::new(provider);
        let mut roots = rustls::RootCertStore::empty();
        roots.add(certificate.clone()).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let server = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate], rustls::pki_types::PrivateKeyDer::Pkcs8(key.into()))
            .unwrap();
        (Arc::new(client.try_into().unwrap()), Arc::new(server.try_into().unwrap()))
    }

    /// A packet of RFC 9001's sealed as quinn seals one, and opened again by the other side's keys.
    fn as_the_rfc_has_it(side: Side, number: u64, number_at: usize, header: &str, payload: Vec<u8>, protected: &str) {
        let (client, _) = configurations(rustls::CipherSuite::TLS13_AES_128_GCM_SHA256);
        let session = client.start_session(1, "spatiand", &parameters()).unwrap();
        let header = unhex(header);
        let mut packet = [&header[..], &payload, &[0; 16]].concat();
        let ours = session.initial_keys(&first_destination(), side);
        ours.packet.local.encrypt(number, &mut packet, header.len());
        ours.header.local.encrypt(number_at, &mut packet);
        assert_eq!(packet, unhex(protected));

        let theirs = session.initial_keys(&first_destination(), !side);
        theirs.header.remote.decrypt(number_at, &mut packet);
        assert_eq!(packet[..header.len()], header);
        let mut sealed = BytesMut::from(&packet[header.len()..]);
        theirs.packet.remote.decrypt(number, &header, &mut sealed).unwrap();
        assert_eq!(sealed, payload);
        // Its own keys do not open it: the two directions have each their own.
        let mut sealed = BytesMut::from(&packet[header.len()..]);
        assert!(ours.packet.remote.decrypt(number, &header, &mut sealed).is_err());
    }

    /// RFC 9001, A.1 and A.2: every byte of it, which only the right secrets, keys and nonce give.
    #[test]
    fn a_clients_first_packet_is_rfc_9001s() {
        let mut payload = unhex(
            "060040f1010000ed0303ebf8fa56f129 39b9584a3896472ec40bb863cfd3e868 04fe3a47f06a2b69484c000004130113
             02010000c000000010000e00000b6578 616d706c652e636f6dff01000100000a 00080006001d00170018001000070005
             04616c706e0005000501000000000033 00260024001d00209370b2c9caa47fba baf4559fedba753de171fa71f50f1ce1
             5d43e994ec74d748002b000302030400 0d0010000e0403050306030203080408 050806002d00020101001c0002400100
             3900320408ffffffffffffffff050480 00ffff07048000ffff08011001048000 75300901100f088394c8f03e51570806
             048000ffff",
        );
        payload.resize(1162, 0);
        as_the_rfc_has_it(Side::Client, 2, 18, "c300000001088394c8f03e5157080000449e00000002", payload, include_str!("../tests/data/rfc9001-a2.txt"));
    }

    /// And A.3: the server's answer.
    #[test]
    fn a_servers_first_packet_is_rfc_9001s() {
        let payload = unhex(
            "02000000000600405a020000560303ee fce7f7b37ba1d1632e96677825ddf739 88cfc79825df566dc5430b9a045a1200
             130100002e00330024001d00209d3c94 0d89690b84d08a60993c144eca684d10 81287c834d5311bcf32bb9da1a002b00 020304",
        );
        let protected = "
            cf000000010008f067a5502a4262b500 4075c0d95a482cd0991cd25b0aac406a 5816b6394100f37a1c69797554780bb3
            8cc5a99f5ede4cf73c3ec2493a1839b3 dbcba3f6ea46c5b7684df3548e7ddeb9 c3bf9c73cc3f3bded74b562bfb19fb84
            022f8ef4cdd93795d77d06edbb7aaf2f 58891850abbdca3d20398c276456cbc4 2158407dd074ee";
        as_the_rfc_has_it(Side::Server, 1, 18, "c1000000010008f067a5502a4262b50040750001", payload, protected);
    }

    /// RFC 9001, A.4: the tag of a Retry packet, made and checked.
    #[test]
    fn a_retry_packet_is_rfc_9001s() {
        let (client, server) = configurations(rustls::CipherSuite::TLS13_AES_128_GCM_SHA256);
        let packet = unhex("ff000000010008f067a5502a4262b574 6f6b656e04a265ba2eff4d829058fb3f 0f2496ba");
        let (unsigned, tag) = packet.split_at(packet.len() - 16);
        assert_eq!(server.retry_tag(1, &first_destination(), unsigned).to_vec(), tag);

        let session = client.start_session(1, "spatiand", &parameters()).unwrap();
        // quinn hands over the header and what is after it, the token and the tag, apart.
        let valid = |to: &ConnectionId, header: &[u8], rest: &[u8]| session.is_valid_retry(to, header, rest);
        assert!(valid(&first_destination(), &packet[..15], &packet[15..]));
        assert!(!valid(&ConnectionId::new(&[1; 8]), &packet[..15], &packet[15..]));
        for at in 0..packet.len() {
            let mut changed = packet.clone();
            changed[at] ^= 0x10;
            assert!(!valid(&first_destination(), &changed[..15], &changed[15..]), "byte {at}");
        }
        assert!(!valid(&first_destination(), &packet[..15], &packet[21..]), "no whole tag");
    }

    /// Both ends' keys as a real handshake gives them, by each of the three ciphers, and four changes of
    /// keys after it: what one end seals the other opens, with the keys of that phase and no other.
    #[test]
    fn both_ends_change_their_keys_together() {
        use rustls::CipherSuite::*;
        for suite in [TLS13_AES_256_GCM_SHA384, TLS13_AES_128_GCM_SHA256, TLS13_CHACHA20_POLY1305_SHA256] {
            let (client, server) = configurations(suite);
            let none = parameters();
            let mut ends = [client.start_session(1, "spatiand", &none).unwrap(), server.start_session(1, &none)];
            let mut last: [Option<Keys>; 2] = [None, None];
            for turn in 0..40 {
                let (one, other) = (turn % 2, 1 - turn % 2);
                let mut said = Vec::new();
                if let Some(keys) = ends[one].write_handshake(&mut said) {
                    last[one] = Some(keys);
                }
                if !said.is_empty() {
                    ends[other].read_handshake(&said).unwrap();
                }
            }
            assert!(ends.iter().all(|end| !end.is_handshaking()));
            let [client, server] = &mut ends;
            let [c, s] = last.map(|keys| keys.unwrap().packet);
            let mut phases = vec![(c, s)];
            for _ in 0..4 {
                phases.push((client.next_1rtt_keys().unwrap(), server.next_1rtt_keys().unwrap()));
            }
            let crossed = |from: &dyn crypto::PacketKey, to: &dyn crypto::PacketKey| {
                let mut packet = [&b"head"[..], b"a picture's part", &[0; 16]].concat();
                from.encrypt(77, &mut packet, 4);
                let mut sealed = BytesMut::from(&packet[4..]);
                to.decrypt(77, b"head", &mut sealed).is_ok() && sealed == b"a picture's part"[..]
            };
            for (i, (c, _)) in phases.iter().enumerate() {
                for (j, (_, s)) in phases.iter().enumerate() {
                    assert_eq!(crossed(&*c.local, &*s.remote), i == j, "{suite:?}: the client's phase {i}, the server's {j}");
                    assert_eq!(crossed(&*s.local, &*c.remote), i == j, "{suite:?}: the server's phase {j}, the client's {i}");
                }
                assert!(!crossed(&*c.local, &*c.remote), "each direction has its own key");
            }
        }
    }

    /// QUIC's version 2 (RFC 9369) has other salts, labels and a Retry key: quinn 0.11 speaks none of it,
    /// and neither does this, so it cannot be met. The day quinn does, this is where it is seen.
    #[test]
    fn the_second_version_is_not_spoken() {
        let (_, server) = configurations(rustls::CipherSuite::TLS13_AES_128_GCM_SHA256);
        assert!(!quinn_proto::DEFAULT_SUPPORTED_VERSIONS.contains(&0x6b33_43cf));
        assert!(server.initial_keys(0x6b33_43cf, &first_destination()).is_err());
        assert!(quinn_proto::DEFAULT_SUPPORTED_VERSIONS.iter().all(|v| server.initial_keys(*v, &first_destination()).is_ok()));
    }

    /// A stateless reset's key and a token's: each knows its own, and takes no other's nor a short one.
    #[test]
    fn a_reset_and_a_token_are_known_by_their_key() {
        use quinn_proto::crypto::{HandshakeTokenKey, HmacKey};
        let (one, two) = (ResetKey([1; 64]), ResetKey([2; 64]));
        let mut signature = [0; 32];
        assert_eq!(one.signature_len(), signature.len());
        one.sign(b"a connection", &mut signature);
        assert!(one.verify(b"a connection", &signature).is_ok());
        assert!(two.verify(b"a connection", &signature).is_err() && one.verify(b"another", &signature).is_err());
        assert!(one.verify(b"a connection", &signature[..31]).is_err() && one.verify(b"a connection", &[]).is_err());

        let key = TokenKey(HkdfSha256::extract(&[3; 64], Salt::None));
        let mut token = b"who and when".to_vec();
        key.aead_from_hkdf(b"random").seal(&mut token, b"said beside it").unwrap();
        let opened = |random: &[u8], beside: &[u8], token: &[u8]| {
            let mut token = token.to_vec();
            key.aead_from_hkdf(random).open(&mut token, beside).map(|t| t.to_vec()).ok()
        };
        assert_eq!(opened(b"random", b"said beside it", &token).unwrap(), b"who and when");
        assert!(opened(b"randon", b"said beside it", &token).is_none() && opened(b"random", b"", &token).is_none());
        for short in 0..token.len() {
            assert!(opened(b"random", b"said beside it", &token[..short]).is_none());
        }
    }
}
