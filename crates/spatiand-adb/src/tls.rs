//! TLS as adb has it: 1.3, the computer's key presented as a client certificate, and any
//! certificate taken from the phone.
//!
//! Taking any certificate is adb's own way. When pairing, what keeps a third party out is
//! SPAKE2's password including the TLS session's exported key, which a party in the middle
//! would not share; once paired, it is adbd that checks the computer, by its key.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};

use crate::key::AdbKey;

/// How long the phone is waited for: in all, while it is paired or connected with, and then each time it
/// is to say something.
pub(crate) const WAITS: Duration = Duration::from_secs(20);

/// A socket to the phone that is given up on in time. The system's own timeouts begin anew with each byte
/// that comes, so whoever answers one now and then was waited for for good.
pub(crate) struct Socket {
    tcp: TcpStream,
    /// When all of it is to be done, while it is bounded so.
    until: Option<Instant>,
}

impl Socket {
    pub(crate) fn connect(address: SocketAddr, all: Duration) -> io::Result<Socket> {
        let until = Some(Instant::now() + all);
        let tcp = TcpStream::connect_timeout(&address, all.min(Duration::from_secs(5)))?;
        tcp.set_nodelay(true).ok();
        Ok(Socket { tcp, until })
    }

    /// From now on it is only waited for as long as it says nothing ([`WAITS`]).
    pub(crate) fn no_longer_in_all(&mut self) {
        self.until = None;
    }

    fn left(&self) -> io::Result<Option<Duration>> {
        let left = self.until.map_or(WAITS, |until| until.saturating_duration_since(Instant::now()));
        // (A wait of nothing is no timeout to the system, but one for good.)
        if left.is_zero() { Err(io::ErrorKind::TimedOut.into()) } else { Ok(Some(left)) }
    }
}

impl Read for Socket {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(self.left()?)?;
        self.tcp.read(into)
    }
}

impl Write for Socket {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(self.left()?)?;
        self.tcp.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

#[derive(Debug)]
struct AnyPhone(Vec<SignatureScheme>);

impl ServerCertVerifier for AnyPhone {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        // Any certificate is taken, so whether it signed the handshake proves nothing more.
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.clone()
    }
}

/// The client side of an adb TLS connection, presenting `key`.
pub(crate) fn client(key: &AdbKey) -> Result<Arc<ClientConfig>, String> {
    let provider = spatiand_tls::provider();
    let schemes = provider.signature_verification_algorithms.supported_schemes();
    let (cert, private) = key.certificate()?;
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| format!("no TLS 1.3: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyPhone(schemes)))
        .with_client_auth_cert(vec![cert], private)
        .map_err(|e| format!("the key cannot be presented: {e}"))?;
    Ok(Arc::new(config))
}

/// A TLS connection over `socket`, its handshake done.
pub(crate) fn connect(
    key: &AdbKey,
    host: std::net::IpAddr,
    mut socket: Socket,
) -> Result<rustls::StreamOwned<rustls::ClientConnection, Socket>, String> {
    let mut tls = rustls::ClientConnection::new(client(key)?, ServerName::IpAddress(host.into()))
        .map_err(|e| format!("TLS: {e}"))?;
    while tls.is_handshaking() {
        tls.complete_io(&mut socket).map_err(|e| format!("the TLS handshake: {e}"))?;
    }
    Ok(rustls::StreamOwned::new(tls, socket))
}
