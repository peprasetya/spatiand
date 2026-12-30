//! The link: one encrypted connection carrying everything.
//!
//! ## Why QUIC
//!
//! Three kinds of traffic go between a host and a session, and they want opposite things.
//! Control and keys must arrive, in order. Pictures must arrive *now* or not at all — a
//! retransmitted frame is a frame the buddy has already waited too long for. Head poses are
//! the same, only more so.
//!
//! TCP can only offer the first: one lost packet holds up everything behind it, so a dropped
//! packet becomes a visible freeze rather than a dropped frame. Raw UDP offers only the second,
//! and leaves encryption, congestion control and path discovery to be invented here.
//!
//! QUIC is UDP with all three: **reliable ordered streams** for control, **unreliable
//! datagrams** for pictures and poses, no head-of-line blocking between them, and encryption
//! that cannot be switched off. It also survives the buddy's machine changing address, which
//! a headset carried between a wireless network and a tunnel does routinely.
//!
//! The cost is about thirty bytes a packet and some encryption, against a video stream measured
//! in megabits. The one thing to watch is that datagrams are paced by the congestion
//! controller, which can add delay under load; if that ever proves worse than the alternative,
//! pictures can move to a plain UDP socket beside this connection without changing anything
//! else here.
//!
//! ## Who is allowed to connect
//!
//! Both ends hold a long-lived self-signed certificate, and **each trusts exactly the
//! fingerprints it has been told to trust**. There is no certificate authority, no name to
//! verify and nothing to expire: this is two machines that have met, not a browser visiting a
//! stranger.
//!
//! Trust is established once, by pairing (see [`crate::pairing`]), and written down. Until a host has been
//! paired it trusts nobody, which is the only safe default — an address range is not an
//! identity, and the one people reach for (`100.64.0.0/10`) is shared carrier space that a
//! phone tether can hand out.

use std::future::IntoFuture;
use std::net::SocketAddr;
use std::sync::Arc;

use quinn::{ClientConfig, Endpoint, ServerConfig, TransportConfig};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};
use spatiand_tls::crypto::digest::Sha256;
use spatiand_tls::quic;

/// The name both ends use in their certificates.
///
/// It is never checked against anything — a fingerprint is the identity here — but a
/// certificate has to have a name, and one that says what this is beats one that claims to be
/// a domain somebody else owns.
pub(crate) const CERT_NAME: &str = "spatiand";

/// A certificate's SHA-256 digest: what one machine remembers about another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint(pub [u8; 32]);

impl Fingerprint {
    pub fn of(cert: &CertificateDer<'_>) -> Fingerprint {
        Fingerprint(Sha256::hash(cert.as_ref()))
    }

    /// Short enough to read out loud, long enough to mean something.
    ///
    /// Eight hex characters of a SHA-256 is what gets shown when a person is asked to compare
    /// two machines by eye; the whole digest is what is actually compared in code.
    pub fn short(&self) -> String {
        self.0[..4].iter().map(|b| format!("{b:02x}")).collect()
    }
}

impl std::fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl std::str::FromStr for Fingerprint {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        if text.len() != 64 {
            return Err(format!("a fingerprint is 64 hex characters, not {}", text.len()));
        }
        // Digits and nothing else, checked before anything is cut in two: the length above is
        // in bytes, so sixty-four of them can be fewer characters, and cutting between the
        // bytes of one panics -- in whatever was reading a list somebody else wrote. And the
        // number parser on its own takes a sign, so "+f" would have been a byte.
        if !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("a fingerprint is hexadecimal".to_string());
        }
        let mut out = [0u8; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16)
                .map_err(|_| "a fingerprint is hexadecimal".to_string())?;
        }
        Ok(Fingerprint(out))
    }
}

/// This machine's own certificate and key, kept between runs.
///
/// Kept, because a fingerprint the other end has written down must still be ours tomorrow. A
/// host that generated a fresh certificate each time would have to be paired again after every
/// restart.
#[derive(Clone)]
pub struct Identity {
    pub certificate: CertificateDer<'static>,
    key: Arc<PrivateKeyDer<'static>>,
}

impl Identity {
    /// Make a new one.
    pub fn new() -> Result<Identity, String> {
        let (certificate, key) = spatiand_tls::cert::new_self_signed(CERT_NAME)
            .map_err(|e| format!("could not make a certificate: {e}"))?;
        Ok(Identity {
            certificate,
            key: Arc::new(PrivateKeyDer::Pkcs8(key.into())),
        })
    }

    /// Load the one in `dir`, making it the first time.
    ///
    /// **One, whoever asks at once**: a machine's first start has several threads and programs ask here in
    /// the same moment, and a certificate of one's beside the key of another's is no identity at all. So it
    /// is made under a lock, by who comes first, and whole or not at all: each file is written beside its
    /// place, brought to the disk and put there under its name -- the key, and the certificate after it,
    /// which is what says that there is one.
    ///
    /// Where half of one is left, or two halves that are not each other's -- cut off, or made by two at once,
    /// before this was so -- there is nothing to keep, and a new one is made. **What is there and cannot be
    /// read is an error, and is left alone**: other machines have written it down.
    pub fn load_or_create(dir: &std::path::Path) -> Result<Identity, String> {
        if let Some(identity) = Identity::load(dir)? {
            return Ok(identity);
        }
        std::fs::create_dir_all(dir).map_err(|e| format!("could not make {}: {e}", dir.display()))?;
        let _alone = alone_in(dir);
        // Made meanwhile, by whoever had the lock.
        if let Some(identity) = Identity::load(dir)? {
            return Ok(identity);
        }
        let identity = Identity::new()?;
        // The key is readable by this user and nobody else. It is not a password — it cannot be
        // used away from a machine the other end has paired with — but it is still the thing
        // that says "I am this host".
        let _ = std::fs::remove_file(dir.join(CERT_FILE));
        put_whole(dir, KEY_FILE, identity.key.secret_der(), true)?;
        put_whole(dir, CERT_FILE, identity.certificate.as_ref(), false)?;
        log::info!("new identity {}", identity.fingerprint());
        Ok(identity)
    }

    /// The one in `dir`, if a whole one is there.
    fn load(dir: &std::path::Path) -> Result<Option<Identity>, String> {
        let read = |name: &str| match std::fs::read(dir.join(name)) {
            Ok(bytes) if bytes.is_empty() => Ok(None),
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("could not read {}: {e}", dir.join(name).display())),
        };
        let (Some(certificate), Some(key)) = (read(CERT_FILE)?, read(KEY_FILE)?) else { return Ok(None) };
        let key = PrivateKeyDer::try_from(key)
            .map_err(|e| format!("{} is not a key: {e}", dir.join(KEY_FILE).display()))?;
        let identity = Identity { certificate: CertificateDer::from(certificate), key: Arc::new(key) };
        if spatiand_tls::cert::is_anothers(&identity.certificate, identity.key.secret_der()) {
            log::warn!("the certificate in {} is not its key's: this machine is given a new identity, and is to be paired again", dir.display());
            return Ok(None);
        }
        Ok(Some(identity))
    }

    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of(&self.certificate)
    }

    fn key(&self) -> PrivateKeyDer<'static> {
        self.key.clone_key()
    }
}

const CERT_FILE: &str = "identity.cert";
const KEY_FILE: &str = "identity.key";

/// Nobody else is making this machine's identity in `dir` while this is held. Where the system has no
/// lock for a folder (a network's) it is as if there had been nobody.
#[cfg(unix)]
fn alone_in(dir: &std::path::Path) -> Option<std::fs::File> {
    use std::os::fd::AsRawFd;
    let folder = std::fs::File::open(dir).ok()?;
    // (Not the standard library's own, which Android has not.)
    // SAFETY: a descriptor that is open for as long as `folder` is, and it is let go of with it.
    while unsafe { libc::flock(folder.as_raw_fd(), libc::LOCK_EX) } != 0 {
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return None;
        }
    }
    Some(folder)
}

#[cfg(not(unix))]
fn alone_in(_: &std::path::Path) {}

/// `bytes` as the file `name` in `dir`, whole or not at all; for this user's eyes alone, if it is `secret`.
fn put_whole(dir: &std::path::Path, name: &str, bytes: &[u8], secret: bool) -> Result<(), String> {
    use std::io::Write;
    let (place, beside) = (dir.join(name), dir.join(format!("{name}.new")));
    let put = || {
        // One that was left there keeps the permissions it had, whoever's.
        match std::fs::remove_file(&beside) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        // Made that way, not made and then closed: between the two it was there for any other user of
        // the machine to open, and a descriptor opened then goes on reading after the permissions change.
        #[cfg(unix)]
        if secret {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&beside)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&beside, &place)
    };
    let _ = secret;
    put().map_err(|e| {
        let _ = std::fs::remove_file(&beside);
        format!("could not write {}: {e}", place.display())
    })
}

/// How long a connection may go quiet before it is assumed gone.
///
/// It was five seconds, on the reasoning that the interesting case is a headset that has
/// walked out of range and the host should stop encoding for nobody promptly. That reasoning
/// is still right and the number was still wrong: a session that stalls for five seconds is
/// not a session that has gone, and tearing the link down is much the more expensive mistake.
/// Every window vanishes, and the buddy gets them back seconds later in the wrong place.
///
/// It happened eighteen times in one day. Each one looked like this from the host — nothing
/// sent for five seconds, then the timeout, then the session straight back:
///
/// ```text
/// 10:17:28  0 shown in 2.0s, rtt 14.2 ms      (the link is healthy and nothing is arriving)
/// 10:17:33  the host closed the link; will keep trying
/// 10:17:34  workshop says hello, with windows already open
/// ```
///
/// Fifteen seconds rides out a stall that is going to end anyway, and a headset that really
/// has walked away still costs the host only those seconds of encoding for nobody. **This is
/// a tolerance, not a cure** — something is stalling for seconds at a time and that is still
/// worth finding. It is here so that finding it is not urgent.
pub const IDLE_TIMEOUT_MS: u32 = 15_000;
/// The application close code a host gives a session when another device has taken its
/// windows over. A session told this does not reconnect by itself -- two devices each taking
/// the windows back would pass them to and fro for ever -- but only when its buddy asks.
pub const CLOSE_TAKEN_OVER: u32 = 2;
/// How often a quiet connection proves it is still there.
const KEEPALIVE_MS: u64 = 1_000;

fn transport_config() -> Arc<TransportConfig> {
    let mut config = TransportConfig::default();
    config.max_idle_timeout(Some(
        std::time::Duration::from_millis(IDLE_TIMEOUT_MS as u64)
            .try_into()
            .expect("a valid timeout"),
    ));
    config.keep_alive_interval(Some(std::time::Duration::from_millis(KEEPALIVE_MS)));
    // Room for a keyframe or two in flight. A keyframe of a busy picture is a few hundred
    // kilobytes, and quinn drops datagrams silently — oldest first when sending, newest when
    // receiving — once these fill, which loses a piece of exactly the frame everything after it
    // depends on.
    config.datagram_send_buffer_size(4 << 20);
    config.datagram_receive_buffer_size(Some(8 << 20));
    // Several packets handed over as one is for a host's pictures. A phone only receives those, and
    // with a VPN on (Tailscale) Android refuses it: quinn then sends them one by one, but the ones
    // refused were the first of the connection, and it was there 1.1 s after they went.
    #[cfg(target_os = "android")]
    config.enable_segmentation_offload(false);
    Arc::new(config)
}

/// Who a host will let in.
#[derive(Debug, Clone)]
pub enum Trust {
    /// These machines and no others.
    Paired(Vec<Fingerprint>),
    /// Anyone, for as long as the host is pairing.
    ///
    /// Safe only because it is deliberate, brief and started from a shell on the host: the
    /// first session to arrive is written down and the window closes. It is never the state a
    /// host sits in.
    Anyone,
    /// Decided per connection, by a [`Gate`] the host can change while it runs.
    ///
    /// What a host running as a service needs: it cannot restart to start pairing, because
    /// restarting would take every open application with it.
    Gate(Arc<Gate>),
}

/// Who may connect *right now*: the paired list, plus anybody while a pairing is open.
///
/// Shared between the host's main loop, which changes it, and the TLS handshake, which reads
/// it on every connection.
#[derive(Debug, Default)]
pub struct Gate {
    paired: std::sync::RwLock<Vec<Fingerprint>>,
    open: std::sync::atomic::AtomicBool,
}

impl Gate {
    pub fn new(paired: Vec<Fingerprint>) -> Gate {
        Gate {
            paired: std::sync::RwLock::new(paired),
            open: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn set_paired(&self, paired: Vec<Fingerprint>) {
        if let Ok(mut list) = self.paired.write() {
            *list = paired;
        }
    }

    /// Let a stranger through the handshake, or stop doing so.
    ///
    /// Getting through is not being trusted: the host still decides what to do with a session
    /// it has not paired with, and serves it nothing until it has proved the pairing code
    /// (see [`crate::pairing`]).
    pub fn set_open(&self, open: bool) {
        self.open.store(open, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn is_open(&self) -> bool {
        self.open.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn admits(&self, who: &Fingerprint) -> bool {
        self.is_open() || self.paired.read().is_ok_and(|list| list.contains(who))
    }
}

/// What a connection's other end turned out to be.
pub fn peer_fingerprint(connection: &quinn::Connection) -> Option<Fingerprint> {
    let identity = connection.peer_identity()?;
    let chain = identity.downcast::<Vec<CertificateDer<'static>>>().ok()?;
    chain.first().map(Fingerprint::of)
}

/// How long a caller's handshake may take: as long as any that calls waits for one.
const HANDSHAKE: std::time::Duration = std::time::Duration::from_secs(10);
/// The most handshakes going on at once; the oldest is let go of for one more.
const HANDSHAKES: usize = 256;

/// **Whoever comes to an endpoint that listens**, each once its handshake is done and it has shown a
/// certificate that the endpoint trusts.
///
/// The handshakes go on beside each other, on tasks of their own. Waited for one after the other, one
/// that is never finished -- a device out of reach after its first word, or anybody on the network who
/// says that word and no more -- kept everybody else outside for the fifteen seconds of a link's
/// silence, and as long again for each such word that waited.
pub struct Arrivals {
    come: tokio::sync::mpsc::Receiver<(quinn::Connection, Fingerprint)>,
}

impl Arrivals {
    /// To be called in the runtime that the endpoint is of. Over once the endpoint is closed.
    pub fn of(endpoint: Endpoint) -> Arrivals {
        let (there, come) = tokio::sync::mpsc::channel(32);
        tokio::spawn(async move {
            let mut under_way: std::collections::VecDeque<tokio::task::JoinHandle<()>> = Default::default();
            loop {
                let incoming = tokio::select! {
                    incoming = endpoint.accept() => incoming,
                    _ = there.closed() => None,
                };
                let Some(incoming) = incoming else { break };
                under_way.retain(|one| !one.is_finished());
                if under_way.len() >= HANDSHAKES {
                    under_way.pop_front().expect("there are that many").abort();
                }
                let there = there.clone();
                under_way.push_back(tokio::spawn(async move {
                    if let Some(arrived) = shake_hands(incoming).await {
                        let _ = there.send(arrived).await;
                    }
                }));
            }
            for one in under_way {
                one.abort();
            }
        });
        Arrivals { come }
    }

    /// The next one, who is there still. (Nothing is lost by a wait for it that is given up.)
    pub async fn next(&mut self) -> Option<(quinn::Connection, Fingerprint)> {
        loop {
            let arrived = self.come.recv().await?;
            if arrived.0.close_reason().is_none() {
                return Some(arrived);
            }
        }
    }
}

async fn shake_hands(incoming: quinn::Incoming) -> Option<(quinn::Connection, Fingerprint)> {
    let from = incoming.remote_address();
    let connection = match tokio::time::timeout(HANDSHAKE, incoming.into_future()).await {
        Ok(Ok(connection)) => connection,
        Ok(Err(e)) => {
            log::warn!("{from} did not get as far as connecting: {e}");
            return None;
        }
        Err(_) => {
            log::warn!("{from} began to connect and said no more");
            return None;
        }
    };
    let Some(who) = peer_fingerprint(&connection) else {
        log::warn!("{from} connected without a certificate; closing it");
        connection.close(1u32.into(), b"no identity");
        return None;
    };
    Some((connection, who))
}

/// Listen for a session.
pub fn server(bind: SocketAddr, identity: &Identity, trust: Trust) -> Result<Endpoint, String> {
    quic::server(server_config(identity, trust, &[], true)?, bind)
        .map_err(|e| format!("could not listen on {bind}: {e}"))
}

/// [`server`], for a protocol of its own beside the link, with the same certificates.
///
/// `alpn` names the protocol: a connection must agree on one of them in the handshake, so a
/// client of the link that knocks on this port (or the other way round) is refused there rather
/// than misunderstood. With `migration` false a connection stays on the address it arrived from
/// -- what a server needs that judges a peer by where it is, and checks that again later.
pub fn server_with(
    bind: SocketAddr,
    identity: &Identity,
    trust: Trust,
    alpn: &[&[u8]],
    migration: bool,
) -> Result<Endpoint, String> {
    quic::server(server_config(identity, trust, alpn, migration)?, bind)
        .map_err(|e| format!("could not listen on {bind}: {e}"))
}

fn server_config(
    identity: &Identity,
    trust: Trust,
    alpn: &[&[u8]],
    migration: bool,
) -> Result<ServerConfig, String> {
    let verifier: Arc<dyn ClientCertVerifier> = match trust {
        Trust::Paired(trusted) => Arc::new(Pinned::fixed(trusted)),
        Trust::Anyone => Arc::new(Pinned::fixed(Vec::new())),
        Trust::Gate(gate) => Arc::new(Pinned {
            rule: Rule::Gate(gate),
        }),
    };
    let mut crypto = rustls::ServerConfig::builder_with_provider(spatiand_tls::provider())
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|e| format!("TLS 1.3 is not available: {e}"))?
    .with_client_cert_verifier(verifier)
    .with_single_cert(vec![identity.certificate.clone()], identity.key())
    .map_err(|e| format!("could not use this host's certificate: {e}"))?;
    crypto.alpn_protocols = alpn.iter().map(|name| name.to_vec()).collect();

    let mut config = quic::server_config(crypto).map_err(|e| format!("QUIC refused the TLS setup: {e}"))?;
    config.transport_config(transport_config());
    config.migration(migration);
    Ok(config)
}

/// Connect to a host this session has **not** met, to find out who it is.
///
/// The one place a session accepts a certificate it was not told about, and it is safe only
/// because of what happens next: nothing is written down until the two ends have proved to
/// each other that they know the code shown at the host, with both certificates' fingerprints
/// bound into the proof (see [`crate::pairing`]). A machine in the middle would have to
/// present its own certificate, which makes the proof fail even with the right code.
///
/// Read the fingerprint off the connection with [`peer_fingerprint`].
pub fn client_first_contact(identity: &Identity) -> Result<Endpoint, String> {
    client_trusting(identity, Vec::new())
}

/// Connect to a host, trusting exactly the fingerprint it was paired with.
pub fn client(identity: &Identity, expect: Fingerprint) -> Result<Endpoint, String> {
    client_trusting(identity, vec![expect])
}

/// Connect, for a protocol of its own beside the link, to a server holding one of `trusted`.
///
/// `alpn` names the protocol, as [`server_with`]'s does. The socket is bound to `bind`: the
/// address of this machine that faces the server, so that the packets leave by that network
/// and a route cannot carry them into a tunnel instead. An empty `trusted` is refused rather
/// than read as "anyone": meeting a machine for the first time is [`client_first_contact`]'s
/// business, and nothing here should do it by accident.
pub fn client_with(
    identity: &Identity,
    trusted: Vec<Fingerprint>,
    alpn: &[&[u8]],
    bind: SocketAddr,
) -> Result<Endpoint, String> {
    let socket = std::net::UdpSocket::bind(bind)
        .map_err(|e| format!("could not open a socket on {bind}: {e}"))?;
    client_on(identity, trusted, alpn, socket)
}

/// [`client_with`] over a socket the caller has made and set up itself -- bound, and tied to a
/// network device where the system allows it, which only the caller knows how to do.
pub fn client_on(
    identity: &Identity,
    trusted: Vec<Fingerprint>,
    alpn: &[&[u8]],
    socket: std::net::UdpSocket,
) -> Result<Endpoint, String> {
    if trusted.is_empty() {
        return Err("a pinned connection needs a fingerprint to pin".into());
    }
    let config = client_config(identity, trusted, alpn)?;
    let mut endpoint = quic::endpoint(None, socket)
        .map_err(|e| format!("could not use the socket: {e}"))?;
    endpoint.set_default_client_config(config);
    Ok(endpoint)
}

fn client_trusting(identity: &Identity, trusted: Vec<Fingerprint>) -> Result<Endpoint, String> {
    let config = client_config(identity, trusted, &[])?;
    // Any port; the host is the one that listens.
    let mut endpoint = quic::client("[::]:0".parse().expect("a valid address"))
        .or_else(|_| quic::client("0.0.0.0:0".parse().expect("a valid address")))
        .map_err(|e| format!("could not open a socket: {e}"))?;
    endpoint.set_default_client_config(config);
    Ok(endpoint)
}

fn client_config(
    identity: &Identity,
    trusted: Vec<Fingerprint>,
    alpn: &[&[u8]],
) -> Result<ClientConfig, String> {
    let mut crypto = rustls::ClientConfig::builder_with_provider(spatiand_tls::provider())
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|e| format!("TLS 1.3 is not available: {e}"))?
    .dangerous()
    .with_custom_certificate_verifier(Arc::new(Pinned::fixed(trusted)))
    .with_client_auth_cert(vec![identity.certificate.clone()], identity.key())
    .map_err(|e| format!("could not use this session's certificate: {e}"))?;
    crypto.alpn_protocols = alpn.iter().map(|name| name.to_vec()).collect();

    let mut config = quic::client_config(crypto).map_err(|e| format!("QUIC refused the TLS setup: {e}"))?;
    config.transport_config(transport_config());
    Ok(config)
}

/// Accepts exactly the certificates it was told about, in both directions.
///
/// This is `dangerous` in rustls' terms because it ignores the web's whole trust model: no
/// authority, no name checking, no expiry. That model answers "is this really the bank?" and
/// the question here is "is this the machine I paired with?", which a fingerprint answers
/// exactly and a certificate authority cannot answer at all.
#[derive(Debug)]
struct Pinned {
    rule: Rule,
}

#[derive(Debug)]
enum Rule {
    /// Empty means "whoever turns up", which only a host in its pairing window ever uses.
    Fixed(Vec<Fingerprint>),
    Gate(Arc<Gate>),
}

impl Pinned {
    fn fixed(trusted: Vec<Fingerprint>) -> Pinned {
        Pinned {
            rule: Rule::Fixed(trusted),
        }
    }

    fn check(&self, presented: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        let fingerprint = Fingerprint::of(presented);
        let admitted = match &self.rule {
            Rule::Fixed(trusted) => trusted.is_empty() || trusted.contains(&fingerprint),
            Rule::Gate(gate) => gate.admits(&fingerprint),
        };
        if admitted {
            Ok(())
        } else {
            Err(rustls::Error::General(format!(
                "not a machine this one has been paired with ({})",
                fingerprint.short()
            )))
        }
    }
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        self.check(end_entity).map(|_| ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        // TLS 1.3 only, so this cannot be reached; refusing is the honest answer.
        Err(rustls::Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &spatiand_tls::provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        spatiand_tls::provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

impl ClientCertVerifier for Pinned {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        self.check(end_entity).map(|_| ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &spatiand_tls::provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        spatiand_tls::provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime")
    }

    /// Known answers, as this code gave them on sha2 0.10: a certificate's fingerprint, what
    /// every roster and `known` file holds, and what SPAKE2 binds as the identities. Changing
    /// would unpair every machine.
    #[test]
    fn fingerprints_are_byte_for_byte_what_they_were() {
        let cert = CertificateDer::from(b"not really a certificate, but bytes all the same".to_vec());
        let fp = Fingerprint::of(&cert);
        assert_eq!(fp.to_string(), "5d8b6b82dfdeff7e0ad28e5ff9ef47110ebb6349f6b7d6b8cc40816ce4e7b71a");
        assert_eq!(fp.short(), "5d8b6b82");
        assert_eq!(Fingerprint::of(&CertificateDer::from(Vec::new())).to_string(), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }

    #[test]
    fn a_fingerprint_is_the_same_both_ways_round() {
        let identity = Identity::new().unwrap();
        let text = identity.fingerprint().to_string();
        let back: Fingerprint = text.parse().unwrap();
        assert_eq!(back, identity.fingerprint());
        assert_eq!(identity.fingerprint().short().len(), 8);
    }

    #[test]
    fn nonsense_is_not_a_fingerprint() {
        assert!("".parse::<Fingerprint>().is_err());
        assert!("zz".repeat(32).parse::<Fingerprint>().is_err());
        assert!("ab".repeat(31).parse::<Fingerprint>().is_err());
    }

    #[test]
    fn sixty_four_bytes_that_are_not_hex_digits_are_refused_not_cut_up() {
        // Sixty-four bytes, thirty-two characters: cut in twos by byte it splits every one.
        let text = "\u{e9}".repeat(32);
        assert_eq!(text.len(), 64);
        assert!(text.parse::<Fingerprint>().is_err());
        // One odd character among digits, placed across a cut.
        let text = format!("a\u{e9}{}", "0".repeat(61));
        assert_eq!(text.len(), 64);
        assert!(text.parse::<Fingerprint>().is_err());
        // A sign is not a digit, though the number parser would take it for one.
        assert!("+f".repeat(32).parse::<Fingerprint>().is_err());
        assert!("AB".repeat(32).parse::<Fingerprint>().is_ok());
    }

    #[test]
    fn an_identity_kept_on_disk_stays_the_same() {
        let dir = std::env::temp_dir().join(format!("spatiand-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = Identity::load_or_create(&dir).unwrap();
        let again = Identity::load_or_create(&dir).unwrap();
        assert_eq!(
            first.fingerprint(),
            again.fingerprint(),
            "a host that forgets its identity has to be paired again every restart"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn the_key_on_disk_is_its_owners_alone_even_over_a_file_left_open_to_all() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("spatiand-identity-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("identity.key");
        // Half an identity from before, readable by everybody: no certificate beside it, so a
        // new one is made over it.
        std::fs::write(&key, b"old").unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
        Identity::load_or_create(&dir).unwrap();
        assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
        // And one made from nothing.
        Identity::load_or_create(&dir).unwrap();
        assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What an identity is good for: another end that knows its certificate takes what it signs.
    fn whole(identity: &Identity) -> bool {
        let caller = Identity::new().unwrap();
        runtime().block_on(async {
            let endpoint = server("127.0.0.1:0".parse().unwrap(), identity, Trust::Anyone).unwrap();
            let address = endpoint.local_addr().unwrap();
            tokio::spawn(async move { endpoint.accept().await.unwrap().await });
            client(&caller, identity.fingerprint()).unwrap().connect(address, CERT_NAME).unwrap().await.is_ok()
        })
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("spatiand-identity-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// **Two that make this machine's identity at the same moment make one** (hunt 27): on a phone's first
    /// start SpatiKey's thread and the room's did, and a host and its settings window may. Each wrote a
    /// certificate and a key of its own over the other's, and where the certificate left was one's and the
    /// key the other's, that machine could not pair or connect again.
    #[test]
    fn an_identity_made_by_several_at_once_is_one() {
        for round in 0..20 {
            let dir = folder(&format!("at-once-{round}"));
            let begin = std::sync::Barrier::new(6);
            let made: Vec<Identity> = std::thread::scope(|threads| {
                let threads: Vec<_> = (0..6)
                    .map(|_| {
                        threads.spawn(|| {
                            begin.wait();
                            Identity::load_or_create(&dir).unwrap()
                        })
                    })
                    .collect();
                threads.into_iter().map(|t| t.join().unwrap()).collect()
            });
            let kept = Identity::load_or_create(&dir).unwrap();
            assert!(whole(&kept), "round {round}: the certificate kept is not the key's");
            assert!(made.iter().all(|one| one.fingerprint() == kept.fingerprint()), "round {round}: one of them is somebody else than what was kept");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// **An identity cut off as it was first written is made anew** (hunt 27): the disk full, or the power
    /// gone before it was on it, leaves files of nothing. With one of those there every start after was an
    /// error, and nothing said that a file was to be deleted by hand.
    #[test]
    fn an_identity_cut_off_as_it_was_written_is_made_anew() {
        for (cut, other) in [("identity.key", "identity.cert"), ("identity.cert", "identity.key")] {
            let dir = folder("cut");
            let first = Identity::load_or_create(&dir).unwrap();
            assert!(std::fs::metadata(dir.join(other)).unwrap().len() > 0);
            std::fs::write(dir.join(cut), b"").unwrap();
            let again = Identity::load_or_create(&dir).unwrap_or_else(|e| panic!("{cut} empty: {e}"));
            assert!(whole(&again) && again.fingerprint() != first.fingerprint(), "{cut}");
            assert_eq!(Identity::load_or_create(&dir).unwrap().fingerprint(), again.fingerprint());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// And one whose certificate and key are of two, which two at once could leave behind.
    #[test]
    fn a_certificate_beside_anothers_key_is_no_identity() {
        let (dir, other) = (folder("two"), folder("two-other"));
        Identity::load_or_create(&dir).unwrap();
        let theirs = Identity::load_or_create(&other).unwrap();
        std::fs::copy(other.join("identity.cert"), dir.join("identity.cert")).unwrap();
        let again = Identity::load_or_create(&dir).unwrap();
        assert!(whole(&again) && again.fingerprint() != theirs.fingerprint());
        assert_eq!(Identity::load_or_create(&dir).unwrap().fingerprint(), again.fingerprint());
        // And nothing is left beside them.
        let mut there: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        there.sort();
        assert_eq!(there, ["identity.cert", "identity.key"]);
        for dir in [dir, other] {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// **An identity that cannot be read is not written over**: what every other machine has written down
    /// is this one's certificate, and a key that is there for another user to read, or on a disk with an
    /// error, may be read again tomorrow.
    #[test]
    fn an_identity_that_cannot_be_read_is_left_as_it_is() {
        let dir = folder("unread");
        Identity::load_or_create(&dir).unwrap();
        let (cert, key) = (dir.join("identity.cert"), dir.join("identity.key"));
        let before = std::fs::read(&cert).unwrap();
        // A folder in its place: what cannot be read whoever asks.
        std::fs::remove_file(&key).unwrap();
        std::fs::create_dir(&key).unwrap();
        assert!(Identity::load_or_create(&dir).is_err());
        assert_eq!(std::fs::read(&cert).unwrap(), before, "the certificate was replaced");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The whole point, end to end: two machines that have each other's fingerprints can talk,
    /// and everything else is refused.
    ///
    #[test]
    fn paired_machines_can_talk_and_strangers_cannot() {
        let host = Identity::new().unwrap();
        let session = Identity::new().unwrap();
        let stranger = Identity::new().unwrap();

        runtime().block_on(async {
            let endpoint = server(
                "127.0.0.1:0".parse().unwrap(),
                &host,
                Trust::Paired(vec![session.fingerprint()]),
            )
            .expect("listens");
            let address = endpoint.local_addr().unwrap();

            let accepting = tokio::spawn(async move {
                while let Some(incoming) = endpoint.accept().await {
                    if let Ok(connection) = incoming.await {
                        if let Ok(mut stream) = connection.open_uni().await {
                            let _ = stream.write_all(b"hello").await;
                            let _ = stream.finish();
                            // Hold the connection open long enough for the other end to read.
                            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                        }
                    }
                }
            });

            // The paired session gets in and is talked to.
            let good = client(&session, host.fingerprint()).expect("client");
            let connection = good
                .connect(address, CERT_NAME)
                .expect("starts")
                .await
                .expect("the host accepts a paired session");
            let stream = connection.accept_uni().await.expect("a stream");
            let mut stream = stream;
            let said = stream.read_to_end(64).await.expect("reads");
            assert_eq!(said, b"hello");

            // A machine the host has never heard of gets nothing.
            //
            // Note *where* it fails. In TLS 1.3 the client sends its certificate in its last
            // flight and considers the handshake done as soon as the server's is verified —
            // before the server has looked at the client at all. So `connect` can succeed and
            // the refusal arrives a moment later as the connection being closed. Nothing may
            // treat a connected socket as an authorised one; the first exchange is the proof.
            let bad = client(&stranger, host.fingerprint()).expect("client");
            let refused = match bad.connect(address, CERT_NAME).expect("starts").await {
                Err(_) => true,
                Ok(connection) => connection.accept_uni().await.is_err(),
            };
            assert!(
                refused,
                "an unpaired machine must not be able to use the connection"
            );

            // And a session that is lied to about which host it is reaching refuses to speak.
            let suspicious = client(&session, stranger.fingerprint()).expect("client");
            let refused = suspicious.connect(address, CERT_NAME).expect("starts").await;
            assert!(
                refused.is_err(),
                "a session must not talk to a host whose fingerprint it does not recognise"
            );

            accepting.abort();
        });
    }
}

#[cfg(test)]
mod pairing_tests {
    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime")
    }

    /// A host that is pairing takes the next machine along, and says which it was.
    #[test]
    fn a_pairing_host_accepts_a_stranger_and_learns_its_name() {
        let host = Identity::new().unwrap();
        let stranger = Identity::new().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let endpoint =
                server("127.0.0.1:0".parse().unwrap(), &host, Trust::Anyone).expect("listens");
            let address = endpoint.local_addr().unwrap();
            let learned = tokio::spawn(async move {
                let incoming = endpoint.accept().await.expect("something connects");
                let connection = incoming.await.expect("a connection");
                let who = peer_fingerprint(&connection);
                // Hold it open long enough for the other side to finish its handshake.
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                who
            });

            let joining = client(&stranger, host.fingerprint()).expect("client");
            let connection = joining
                .connect(address, CERT_NAME)
                .expect("starts")
                .await
                .expect("a pairing host lets anybody in");
            connection.close(0u32.into(), b"done");

            assert_eq!(
                learned.await.unwrap(),
                Some(stranger.fingerprint()),
                "pairing has to learn who it paired with, or it cannot write it down"
            );
        });
    }

    #[test]
    fn a_first_contact_connects_to_a_host_it_has_never_met_and_learns_who_it_is() {
        let host = Identity::new().unwrap();
        let session = Identity::new().unwrap();
        runtime().block_on(async {
            let endpoint =
                server("127.0.0.1:0".parse().unwrap(), &host, Trust::Anyone).expect("listens");
            let address = endpoint.local_addr().unwrap();
            let held = tokio::spawn(async move {
                let connection = endpoint.accept().await.unwrap().await.unwrap();
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                drop(connection);
            });
            let first = client_first_contact(&session).expect("client");
            let connection = first
                .connect(address, CERT_NAME)
                .unwrap()
                .await
                .expect("a first contact accepts whatever the host is");
            assert_eq!(peer_fingerprint(&connection), Some(host.fingerprint()));
            connection.close(0u32.into(), b"done");
            let _ = held.await;
        });
    }

    #[test]
    fn a_gate_lets_in_the_paired_always_and_strangers_only_while_open() {
        let host = Identity::new().unwrap();
        let friend = Identity::new().unwrap();
        let stranger = Identity::new().unwrap();
        let gate = Arc::new(Gate::new(vec![friend.fingerprint()]));
        runtime().block_on(async {
            let endpoint = server(
                "127.0.0.1:0".parse().unwrap(),
                &host,
                Trust::Gate(gate.clone()),
            )
            .unwrap();
            let address = endpoint.local_addr().unwrap();
            let accepting = tokio::spawn(async move {
                while let Some(incoming) = endpoint.accept().await {
                    tokio::spawn(async move {
                        if let Ok(connection) = incoming.await {
                            if let Ok(mut stream) = connection.open_uni().await {
                                let _ = stream.write_all(b"hello").await;
                                let _ = stream.finish();
                                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                            }
                        }
                    });
                }
            });

            // The same proof the test above uses: being *talked to*, not merely connecting.
            async fn usable(me: &Identity, host: &Identity, address: std::net::SocketAddr) -> bool {
                let endpoint = client(me, host.fingerprint()).unwrap();
                let Ok(connecting) = endpoint.connect(address, CERT_NAME) else {
                    return false;
                };
                let Ok(connection) = connecting.await else {
                    return false;
                };
                let Ok(mut stream) = connection.accept_uni().await else {
                    return false;
                };
                stream.read_to_end(64).await.is_ok_and(|said| said == b"hello")
            }

            assert!(usable(&friend, &host, address).await, "a paired session gets in");
            assert!(
                !usable(&stranger, &host, address).await,
                "a stranger does not while the gate is shut"
            );
            gate.set_open(true);
            assert!(usable(&stranger, &host, address).await, "and does while it is open");
            gate.set_open(false);
            gate.set_paired(vec![friend.fingerprint(), stranger.fingerprint()]);
            assert!(
                usable(&stranger, &host, address).await,
                "and does for good once written down, with the gate shut again"
            );
            accepting.abort();
        });
    }
}

#[cfg(test)]
mod own_protocol_tests {
    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime")
    }

    /// Being talked to, as the tests above prove it: the handshake alone proves nothing, because
    /// a TLS 1.3 client is done before the server has looked at it.
    async fn talks(endpoint: Endpoint, address: SocketAddr) -> bool {
        let Ok(connecting) = endpoint.connect(address, CERT_NAME) else {
            return false;
        };
        let Ok(connection) = connecting.await else {
            return false;
        };
        let Ok(mut stream) = connection.accept_uni().await else {
            return false;
        };
        stream.read_to_end(64).await.is_ok_and(|said| said == b"hello")
    }

    /// A protocol beside the link is spoken only by a client that names it, pinned to the
    /// server's certificate, from the socket it was told to use.
    #[test]
    fn a_protocol_of_its_own_needs_its_name_and_the_right_certificate() {
        let server_identity = Identity::new().unwrap();
        let client_identity = Identity::new().unwrap();
        runtime().block_on(async {
            let endpoint = server_with(
                "127.0.0.1:0".parse().unwrap(),
                &server_identity,
                Trust::Paired(vec![client_identity.fingerprint()]),
                &[b"test/1"],
                false,
            )
            .expect("listens");
            let address = endpoint.local_addr().unwrap();
            let accepting = tokio::spawn(async move {
                while let Some(incoming) = endpoint.accept().await {
                    tokio::spawn(async move {
                        if let Ok(connection) = incoming.await {
                            if let Ok(mut stream) = connection.open_uni().await {
                                let _ = stream.write_all(b"hello").await;
                                let _ = stream.finish();
                                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                            }
                        }
                    });
                }
            });

            let bind: SocketAddr = "127.0.0.1:0".parse().unwrap();
            let good = client_with(&client_identity, vec![server_identity.fingerprint()], &[b"test/1"], bind)
                .expect("client");
            assert_eq!(good.local_addr().unwrap().ip(), bind.ip(), "the socket is where it was asked to be");
            assert!(talks(good, address).await, "the right name and the right certificate talk");

            let other = client_with(&client_identity, vec![server_identity.fingerprint()], &[b"other/1"], bind)
                .expect("client");
            assert!(!talks(other, address).await, "a client naming another protocol is refused");
            let link = client(&client_identity, server_identity.fingerprint()).expect("client");
            assert!(!talks(link, address).await, "and so is a client of the link, which names none");
            let pinned_wrong = client_with(&client_identity, vec![client_identity.fingerprint()], &[b"test/1"], bind)
                .expect("client");
            assert!(!talks(pinned_wrong, address).await, "pinned to another certificate, it does not talk");
            assert!(
                client_with(&client_identity, Vec::new(), &[b"test/1"], bind).is_err(),
                "an empty pin must not mean anyone"
            );
            accepting.abort();
        });
    }
}

#[cfg(test)]
mod arrival_tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime")
    }

    /// The first words of a caller, whoever it is: the packets a handshake begins with, sent to nobody.
    async fn first_words() -> Vec<Vec<u8>> {
        let nobody = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let caller = client_first_contact(&Identity::new().unwrap()).unwrap();
        let _calling = caller.connect(nobody.local_addr().unwrap(), CERT_NAME).unwrap();
        let mut words = Vec::new();
        let mut packet = [0u8; 2048];
        while let Ok(Ok(length)) = tokio::time::timeout(Duration::from_millis(100), nobody.recv(&mut packet)).await {
            words.push(packet[..length].to_vec());
        }
        assert!(!words.is_empty());
        words
    }

    /// Callers who say the first word and nothing after it, `callers` of them, each from a port of its own.
    async fn silent(at: SocketAddr, callers: usize) -> Vec<tokio::net::UdpSocket> {
        let mut sockets = Vec::new();
        for _ in 0..callers {
            let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            for word in first_words().await {
                socket.send_to(&word, at).await.unwrap();
            }
            sockets.push(socket);
        }
        sockets
    }

    #[test]
    fn a_caller_who_says_no_more_than_its_first_word_keeps_nobody_outside() {
        let (host, device, stranger) = (Identity::new().unwrap(), Identity::new().unwrap(), Identity::new().unwrap());
        runtime().block_on(async {
            let endpoint = server("127.0.0.1:0".parse().unwrap(), &host, Trust::Paired(vec![device.fingerprint()])).unwrap();
            let at = endpoint.local_addr().unwrap();
            let mut arrivals = Arrivals::of(endpoint.clone());
            let _silent = silent(at, 3).await;
            let began = Instant::now();
            // A stranger, who is not let in, and whom nobody has to hear of; and one who has gone again.
            let strange = client(&stranger, host.fingerprint()).unwrap();
            let _ = strange.connect(at, CERT_NAME).unwrap().await;
            let gone = client(&device, host.fingerprint()).unwrap();
            let connection = gone.connect(at, CERT_NAME).unwrap().await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            connection.close(0u32.into(), b"");
            tokio::time::sleep(Duration::from_millis(50)).await;
            let calls = client(&device, host.fingerprint()).unwrap();
            let calling = tokio::spawn(calls.connect(at, CERT_NAME).unwrap());
            let (arrived, who) = tokio::time::timeout(Duration::from_secs(5), arrivals.next()).await.expect("nobody arrived").unwrap();
            assert_eq!(who, device.fingerprint());
            assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
            let connection = calling.await.unwrap().unwrap();
            assert_eq!(arrived.remote_address().port(), calls.local_addr().unwrap().port());
            connection.close(0u32.into(), b"");
            // The endpoint closed, nobody comes any more.
            endpoint.close(0u32.into(), b"");
            assert!(tokio::time::timeout(Duration::from_secs(5), arrivals.next()).await.expect("it goes on").is_none());
        });
    }

    /// **What is no QUIC, or was**: datagrams of nothing and of the most there can be, and first words
    /// with bytes changed, cut off and joined. Whoever is let in gets in after them as before.
    #[test]
    fn a_port_sent_whatever_there_is_still_listens() {
        let number = |name: &str, otherwise| std::env::var(name).ok().and_then(|n| n.parse::<u64>().ok()).unwrap_or(otherwise);
        let mut state = number("ANY_SEED", 1);
        let mut chance = move |n: usize| {
            state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
            (state >> 33) as usize % n
        };
        let (host, device) = (Identity::new().unwrap(), Identity::new().unwrap());
        runtime().block_on(async {
            let endpoint = server("127.0.0.1:0".parse().unwrap(), &host, Trust::Paired(vec![device.fingerprint()])).unwrap();
            let at = endpoint.local_addr().unwrap();
            let mut arrivals = Arrivals::of(endpoint.clone());
            let words = first_words().await;
            for n in 0..number("ANY_BYTES", 4000) {
                let from = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
                let mut datagram = words[chance(words.len())].clone();
                match n % 8 {
                    0 => datagram.clear(),
                    1 => datagram = vec![chance(256) as u8; 65_507],
                    2 => datagram.truncate(chance(datagram.len())),
                    3 => datagram.extend_from_slice(&words[0]),
                    4 => datagram = (0..chance(1500)).map(|_| chance(256) as u8).collect(),
                    _ => {
                        // The header is in the clear: versions, lengths of names and of a token.
                        for _ in 0..1 + chance(3) {
                            let of = if chance(2) == 0 { 40 } else { datagram.len() };
                            let at = chance(of);
                            let any = chance(256) as u8;
                            datagram[at] = [0, 1, 0x3f, 0x40, 0x80, 0xc0, 0xff, any][chance(8)];
                        }
                    }
                }
                // A Mac sends no datagram over 9,216 bytes, to itself or to anyone: what the system
                // refuses for its size was not sent, and is not what this is about.
                if let Err(e) = from.send_to(&datagram, at) {
                    assert_eq!(e.raw_os_error(), Some(libc::EMSGSIZE), "{e}");
                }
                if n % 16 == 0 {
                    tokio::task::yield_now().await;
                }
            }
            let calls = client(&device, host.fingerprint()).unwrap();
            let calling = tokio::spawn(calls.connect(at, CERT_NAME).unwrap());
            let (_there, who) = tokio::time::timeout(Duration::from_secs(5), arrivals.next()).await.expect("nobody gets in any more").unwrap();
            assert_eq!(who, device.fingerprint());
            calling.await.unwrap().unwrap();
        });
    }
}
