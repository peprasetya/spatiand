//! The Deck and the Beam Pro asking the Mac. docs/spatikey.md, "The Deck and the Beam Pro ask
//! the Mac".
//!
//! Two halves. The Mac's, [`serve`], answers broadcasts on [`DISCOVERY_PORT`] and requests on
//! [`ASK_PORT`]; a device's, [`Asker`], broadcasts to find its Macs and asks them. The owner's
//! rule -- the Mac's sensor within reach, so the same network, and Tailscale is not that -- is
//! the Mac's to keep. It answers a device only if it heard that device's certificate broadcast
//! from the very address the request comes from, on one of its own networks, in the last two
//! minutes; it checks that for every request, not once; and it never takes the device's word for
//! where it is. What a device checks itself only saves a prompt that would be refused.
//!
//! Requests are [`crate::wire`]'s, one QUIC stream each, over the pinned certificates the rest
//! of Spatiand uses ([`spatiand_stream::transport`]), with the ALPN `spatikey/1` and connection
//! migration off: a connection stays on the address it was judged by.
//!
//! Pairing is three of them on one connection (docs/spatikey.md, "Pairing"): the device commits
//! to a random number, the Mac answers one of its own, the device shows its number; both show six
//! digits made from the two numbers and the two certificates; and the Mac writes the device down
//! only once its owner's Allow and the device's own yes have both come over that connection.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use spatiand_stream::transport::{self, Fingerprint, Gate, Trust};
use spatiand_stream::Identity;
use zeroize::Zeroizing;

use crate::holders;
use crate::lan::{self, Arrival, Beacon, Lan, ASK_PORT, DISCOVERY_PORT};
use crate::service::{ConnId, Service};
use crate::wire::{self, Approver, Code, Device, Envelope, Found, PairAnswer, PairNonce, Refusal, Reply, Request, Who};

/// The ALPN both ends speak, so that a SpatiKey request never lands on a host's link, nor a link
/// on SpatiKey, though the Mac uses the same certificate for both.
pub const ALPN: &[u8] = b"spatikey/1";
/// How long a device's broadcast counts on the Mac.
pub const HEARD_FOR: Duration = Duration::from_secs(120);
/// How long a `PAIR` broadcast lets that one certificate through the Mac's handshake.
pub const PAIRING_WINDOW: Duration = Duration::from_secs(60);
/// The longest a device waits for an answer: a person may be asked first.
pub const ANSWER_WAIT: Duration = Duration::from_secs(120);
/// How often a device keeping a connection broadcasts again: well inside [`HEARD_FOR`], so that
/// one lost broadcast does not make the Mac forget it.
const ASK_EVERY: Duration = Duration::from_secs(45);
/// A kept connection whose Mac last answered a broadcast longer ago than this is heard again
/// before it carries a request.
const STALE: Duration = Duration::from_secs(60);
/// How long a device listens for its Mac before a request.
const FIND_WAIT: Duration = Duration::from_millis(1500);
/// Once a holder has answered, how much longer the one asked last is waited for.
const PREFER_WAIT: Duration = Duration::from_millis(300);
/// How long it listens for the Mac it is pairing with.
const PAIR_FIND_WAIT: Duration = Duration::from_secs(3);
/// How long a device waits for each answer of a pairing's that asks nobody: the Mac's number,
/// and the digits.
const PAIR_STEP_WAIT: Duration = Duration::from_secs(15);
/// How long the Mac waits for a device that has committed to its number to show it: nobody is
/// asked anything for that.
const REVEAL_WAIT: Duration = Duration::from_secs(20);
/// From the digits shown, how long a pairing waits for the device's word on them and the owner's:
/// a little longer than the owner's alert is up (`platform`'s three minutes), so that the owner's
/// answer always comes within it.
pub const AGREE_WAIT: Duration = Duration::from_secs(190);
/// After its buddy's yes, how long a device waits for the Mac's: its owner may still be reading.
const AGREED_WAIT: Duration = Duration::from_secs(200);
/// Broadcasts on Wi-Fi go out unacknowledged at the slowest rate and are lost now and then, so
/// each is said more than once, this far apart.
const RESEND: Duration = Duration::from_millis(500);
const SENDS: u32 = 3;
const CONNECT_WAIT: Duration = Duration::from_secs(10);
/// How long the Mac waits for a request to arrive whole once its stream is open.
const REQUEST_WAIT: Duration = Duration::from_secs(30);
/// The name a device connects to. Never checked -- a fingerprint is the identity -- but a
/// connection has to have one.
const SERVER_NAME: &str = "spatiand";
/// The most broadcasts the Mac keeps in mind, so that a flood of made-up ones costs it nothing.
const MAX_HEARD: usize = 1024;
/// The most pairing windows open at once.
const MAX_WINDOWS: usize = 8;
/// Where a device keeps its Macs, in `local/spatikey`.
const APPROVERS: &str = "approvers.json";
/// What a device adds when the Mac says it is not on its network: the usual reason, and the
/// two cures.
const TUNNEL_HINT: &str = "If Tailscale is on here, it may be carrying this device's packets to the Mac: \
                           exclude Spatiand from Tailscale, or turn off its subnet routes.";

/// Where the two halves meet: [`DISCOVERY_PORT`] and [`ASK_PORT`], or others in tests (0 for
/// whatever the system gives).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ports {
    pub discovery: u16,
    pub ask: u16,
}

impl Default for Ports {
    fn default() -> Ports {
        Ports { discovery: DISCOVERY_PORT, ask: ASK_PORT }
    }
}

/// Which networks this machine counts as its own, and where a device's broadcast goes.
///
/// [`Network::system`] is the rule: the interfaces as [`lan::interfaces`] finds them at that
/// moment, and broadcasts to 255.255.255.255 and to every LAN's own broadcast address. A test on
/// loopback could never pass it -- loopback is among the first things it refuses -- so a test
/// gives [`Network::fixed`] instead.
#[derive(Clone)]
pub struct Network {
    fixed: Option<Arc<Vec<Lan>>>,
}

impl Network {
    pub fn system() -> Network {
        Network { fixed: None }
    }

    /// Exactly these LANs, and broadcasts only to their own broadcast addresses: never to
    /// 255.255.255.255, which would go out on the real network.
    pub fn fixed(lans: Vec<Lan>) -> Network {
        Network { fixed: Some(Arc::new(lans)) }
    }

    pub fn lans(&self) -> Vec<Lan> {
        match &self.fixed {
            Some(lans) => lans.as_ref().clone(),
            None => lan::interfaces(),
        }
    }

    /// Where a broadcast to `port` is sent.
    pub fn destinations(&self, port: u16) -> Vec<SocketAddr> {
        let mut out = Vec::new();
        if self.fixed.is_none() {
            out.push(SocketAddr::new(Ipv4Addr::BROADCAST.into(), port));
        }
        for lan in self.lans() {
            if let Some(broadcast) = lan.broadcast {
                let to = SocketAddr::new(broadcast.into(), port);
                if !out.contains(&to) {
                    out.push(to);
                }
            }
        }
        out
    }
}

impl std::fmt::Debug for Network {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.fixed {
            None => write!(f, "Network::system"),
            Some(lans) => f.debug_tuple("Network::fixed").field(lans).finish(),
        }
    }
}

// MARK: a pairing's digits

/// What a device commits to before it learns the Mac's number: SHA-256 of a tag, its own random
/// number and the two certificates' fingerprints, the device's first. Sent first and shown last,
/// so that the device's number is fixed before the Mac chooses its own, and bound to this one
/// connection: a commitment passed on from another connection does not open on this one.
pub fn pairing_commit(device: &Fingerprint, mac: &Fingerprint, device_nonce: &[u8; 32]) -> [u8; 32] {
    sha256(&[b"spatikey pairing v2 commit", device_nonce, &device.0, &mac.0])
}

/// The six digits both ends show while a device pairs with a Mac, "123 456": from SHA-256 of a
/// tag, the two fingerprints (the device's first) and the two random numbers.
///
/// Nobody can choose them: the device's number was fixed by its commitment before the Mac chose
/// its own, and the Mac's is new each time, chosen after. Something between the two has to show
/// each end a certificate of its own, and gets each end's digits only by chance, one in a
/// million: on the device's side its number goes out blind, before the device's is shown; on the
/// Mac's, its commitment is made before the Mac's number. So a certificate ground to match the
/// digits is no use, as it was when they came from the two fingerprints alone (`pairing v1`).
pub fn pairing_code(device: &Fingerprint, mac: &Fingerprint, device_nonce: &[u8; 32], mac_nonce: &[u8; 32]) -> String {
    let digest = sha256(&[b"spatikey pairing v2 digits", &device.0, &mac.0, device_nonce, mac_nonce]);
    let number = u64::from_be_bytes(digest[..8].try_into().expect("eight bytes")) % 1_000_000;
    format!("{:03} {:03}", number / 1000, number % 1000)
}

fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut context = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    for part in parts {
        context.update(part);
    }
    context.finish().as_ref().try_into().expect("SHA-256 is 32 bytes")
}

/// 32 random bytes for a pairing. None when the system's randomness fails: a pairing never goes
/// on with a number someone could guess.
fn pairing_nonce() -> Option<[u8; 32]> {
    use aws_lc_rs::rand::SecureRandom;
    let mut bytes = [0u8; 32];
    aws_lc_rs::rand::SystemRandom::new().fill(&mut bytes).ok()?;
    Some(bytes)
}

fn hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

/// 64 hex digits as 32 bytes.
fn unhex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    data_encoding::HEXLOWER_PERMISSIVE.decode(text.as_bytes()).ok()?.try_into().ok()
}

// MARK: the Mac's side

/// What the Mac's side needs of the service. [`Service`] is the real one; a test stands in for
/// it, because what is tested here is who gets through, not what they are answered.
pub trait Answers: Send + Sync {
    /// This Mac's name, as its answers to broadcasts give it.
    fn name(&self) -> String;
    /// The devices allowed to ask.
    fn allowed(&self) -> Vec<Device>;
    /// Let a device ask from now on.
    fn allow(&self, device: Device) -> Result<(), String>;
    /// The owner's yes or no to a device that wants to ask, with the digits both ends show.
    /// Blocks until the owner answers. A yes alone lets nothing in: the device's own yes to the
    /// same digits has to come as well ([`Request::PairAgree`]).
    fn allow_device(&self, name: &str, fp: &str, code: &str) -> bool;
    /// Answer one request. Blocks while a person is asked.
    fn handle(&self, conn: ConnId, env: Envelope) -> Reply;
    /// The connection has gone: its sessions close.
    fn closed(&self, conn: ConnId);
}

impl Answers for Service {
    fn name(&self) -> String {
        self.me().name.clone()
    }

    fn allowed(&self) -> Vec<Device> {
        self.may_ask()
    }

    fn allow(&self, device: Device) -> Result<(), String> {
        Service::allow(self, device)
    }

    fn allow_device(&self, name: &str, fp: &str, code: &str) -> bool {
        self.guard().is_some_and(|guard| guard.allow_device(name, fp, code))
    }

    fn handle(&self, conn: ConnId, env: Envelope) -> Reply {
        Service::handle(self, conn, env)
    }

    fn closed(&self, conn: ConnId) {
        Service::closed(self, conn)
    }
}

/// What the Mac remembers of devices' broadcasts -- which certificate, from which address, come
/// in by which interface, when -- and the test every request must pass against it.
#[derive(Default)]
pub struct Heard {
    seen: Mutex<HashMap<(IpAddr, u32, Fingerprint), Instant>>,
}

impl Heard {
    pub fn new() -> Heard {
        Heard::default()
    }

    /// A broadcast from the device `fp` at `ip`, come in by the interface `index`, at `at`.
    pub fn hear(&self, ip: IpAddr, index: u32, fp: Fingerprint, at: Instant) {
        let mut seen = lock(&self.seen);
        seen.retain(|_, when| at.saturating_duration_since(*when) <= HEARD_FOR);
        if seen.len() >= MAX_HEARD {
            if let Some(oldest) = seen.iter().min_by_key(|(_, when)| **when).map(|(key, _)| *key) {
                seen.remove(&oldest);
            }
        }
        seen.insert((lan::canonical(ip), index, fp), at);
    }

    /// Is the device `fp`, connected from `peer` to this machine's address `local` (when the
    /// system says it), near at `now`?
    ///
    /// It is when it broadcast from that very address within [`HEARD_FOR`], on an interface
    /// whose subnet still holds it, and -- when the connection's local address is known -- the
    /// connection came in to that same interface's address rather than, say, the tunnel's. A
    /// refusal says why, for the device to show.
    pub fn near(&self, lans: &[Lan], peer: IpAddr, local: Option<IpAddr>, fp: &Fingerprint, now: Instant) -> Result<(), String> {
        let peer = lan::canonical(peer);
        if lan::is_tunnel(peer) {
            return Err(format!(
                "the request came from {peer}, a Tailscale address, and SpatiKey answers only on this Mac's own network"
            ));
        }
        let local = local.map(lan::canonical);
        let seen = lock(&self.seen);
        let mut why = None;
        for (&(ip, index, who), &when) in seen.iter() {
            if ip != peer || who != *fp || now.saturating_duration_since(when) > HEARD_FOR {
                continue;
            }
            if !lans.iter().any(|lan| lan.index == index && lan::in_subnet(peer, lan.addr, lan.prefix)) {
                why = Some(format!("{peer} is no longer on the network this Mac heard it on"));
                continue;
            }
            if let Some(local) = local {
                if !lans.iter().any(|lan| lan.index == index && lan.addr == local) {
                    why = Some(format!(
                        "the request came in to {local}, not to this Mac's address on the network it heard the device on"
                    ));
                    continue;
                }
            }
            return Ok(());
        }
        Err(why.unwrap_or_else(|| {
            format!("this Mac has not heard this device broadcasting from {peer} on its own network in the last two minutes")
        }))
    }

    fn forget_old(&self, now: Instant) {
        lock(&self.seen).retain(|_, when| now.saturating_duration_since(*when) <= HEARD_FOR);
    }
}

/// The Mac's side, running: answering broadcasts on [`crate::lan::DISCOVERY_PORT`] and requests on
/// [`crate::lan::ASK_PORT`]. Dropping it stops both.
pub struct Listening {
    stop: Option<std::sync::mpsc::Sender<()>>,
    ports: Ports,
    endpoint: Option<quinn::Endpoint>,
    runtime: Option<tokio::runtime::Runtime>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Listening {
    /// The ports it took: the ones asked for, or what the system gave for 0.
    pub fn ports(&self) -> Ports {
        self.ports
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        // The discovery thread sees the channel close when it next wakes, within a quarter second.
        self.stop.take();
        let endpoint = self.endpoint.take();
        if let Some(endpoint) = &endpoint {
            endpoint.close(0u32.into(), b"SpatiKey stopped");
        }
        if let Some(runtime) = self.runtime.take() {
            if tokio::runtime::Handle::try_current().is_err() {
                // A moment for the close to reach the devices, so that they stop waiting now
                // rather than when the connection times out.
                runtime.block_on(async move {
                    if let Some(endpoint) = endpoint {
                        let _ = tokio::time::timeout(Duration::from_millis(200), endpoint.wait_idle()).await;
                    }
                });
                runtime.shutdown_timeout(Duration::from_secs(1));
            } else {
                runtime.shutdown_background();
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Start the Mac's side for `service` with this Mac's link identity. Requests are answered only
/// for devices in `service.allowed()`, only from a LAN address heard broadcasting within two
/// minutes, each checked again per request; a device that broadcast `PAIR` may connect once,
/// for a minute, to pair.
pub fn serve(service: Arc<Service>, identity: Identity) -> Result<Listening, String> {
    if !service.is_approver() {
        return Err("only a Mac that opens the vault itself answers other devices".into());
    }
    serve_with(service, identity, Network::system(), Ports::default())
}

/// [`serve`] for any [`Answers`], by another [`Network`] rule, on other ports: what tests drive.
pub fn serve_with(answers: Arc<dyn Answers>, identity: Identity, network: Network, ports: Ports) -> Result<Listening, String> {
    let socket = lan::listen(ports.discovery)
        .map_err(|e| format!("could not listen for broadcasts on UDP {}: {e}", ports.discovery))?;
    socket
        .set_read_timeout(Some(Duration::from_millis(250)))
        .map_err(|e| format!("could not set the discovery socket up: {e}"))?;
    let discovery = socket.local_addr().map_err(|e| format!("the discovery socket has no address: {e}"))?.port();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("spatikey-mac")
        .enable_all()
        .build()
        .map_err(|e| format!("could not start the network runtime: {e}"))?;
    let gate = Arc::new(Gate::new(Vec::new()));
    let endpoint = {
        let _inside = runtime.enter();
        let listen = |ip: IpAddr| {
            transport::server_with(SocketAddr::new(ip, ports.ask), &identity, Trust::Gate(gate.clone()), &[ALPN], false)
        };
        listen(Ipv6Addr::UNSPECIFIED.into()).or_else(|_| listen(Ipv4Addr::UNSPECIFIED.into()))?
    };
    let ask = endpoint.local_addr().map_err(|e| format!("the request socket has no address: {e}"))?.port();
    let mac = Arc::new(Mac {
        answers,
        network,
        me: identity.fingerprint(),
        ask_port: ask,
        gate,
        heard: Heard::new(),
        windows: Mutex::new(Vec::new()),
        pairing: Arc::new(AtomicBool::new(false)),
        gate_refreshed: Mutex::new(None),
    });
    mac.refresh_gate(true);
    runtime.spawn(take_requests(mac.clone(), endpoint.clone()));
    runtime.spawn(tidy(mac.clone()));
    let (stop, stopped) = mpsc::channel();
    // Made before the thread, so that if the thread cannot start, what did start is stopped
    // the one way it always is.
    let mut listening = Listening {
        stop: Some(stop),
        ports: Ports { discovery, ask },
        endpoint: Some(endpoint),
        runtime: Some(runtime),
        thread: None,
    };
    let thread = std::thread::Builder::new()
        .name("spatikey-discovery".into())
        .spawn(move || hear_broadcasts(&mac, &socket, &stopped))
        .map_err(|e| format!("could not start the discovery thread: {e}"))?;
    listening.thread = Some(thread);
    log::info!("SpatiKey answers devices on this network: broadcasts on UDP {discovery}, requests on UDP {ask}");
    Ok(listening)
}

/// The Mac's side, shared by the discovery thread and the connections.
struct Mac {
    answers: Arc<dyn Answers>,
    network: Network,
    me: Fingerprint,
    ask_port: u16,
    gate: Arc<Gate>,
    heard: Heard,
    windows: Mutex<Vec<Window>>,
    /// The owner is asked about one device at a time: asked about two at once, nobody could tell
    /// whose digits were whose. Held as a [`Slot`].
    pairing: Arc<AtomicBool>,
    gate_refreshed: Mutex<Option<Instant>>,
}

/// A `PAIR` broadcast: that certificate may pass the handshake, from that address, for a minute.
struct Window {
    fp: Fingerprint,
    ip: IpAddr,
    opened: Instant,
}

/// The pairing under way on one connection, if there is one: begun, shown and answered on that
/// connection alone, and gone with it.
type Pairings = Arc<Mutex<Option<Pairing>>>;

/// A device pairing with this Mac: what it committed to, the Mac's own number, and once the
/// device has shown its number, the digits and the owner's answer as it comes.
struct Pairing {
    /// Which pairing this is, for what ends one left half done.
    serial: u64,
    /// The device as the owner is asked about it, and as it is written down.
    name: String,
    commit: [u8; 32],
    mac_nonce: [u8; 32],
    /// This Mac's one pairing at a time, until it goes to the owner's question.
    slot: Option<Slot>,
    shown: Option<Shown>,
}

/// The digits, shown to the owner and given to the device.
struct Shown {
    code: String,
    at: Instant,
    /// The owner's answer: None until it comes.
    owner: tokio::sync::watch::Receiver<Option<bool>>,
}

/// This Mac's one pairing at a time, held by whoever has it -- the pairing until the owner is
/// asked, then the question until the owner has answered -- and given back when dropped.
struct Slot(Arc<AtomicBool>);

impl Slot {
    fn take(busy: &Arc<AtomicBool>) -> Option<Slot> {
        (!busy.swap(true, Ordering::SeqCst)).then(|| Slot(busy.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// What came of waiting for the owner, once the device had said yes.
enum Owner {
    Allowed,
    Refused,
    /// The connection went first: nobody is there to be told.
    Gone,
    Late,
}

fn hear_broadcasts(mac: &Mac, socket: &UdpSocket, stop: &mpsc::Receiver<()>) {
    let mut buffer = [0u8; 2048];
    while matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        match lan::receive(socket, &mut buffer) {
            Ok(arrival) => mac.beacon(socket, &arrival, &buffer[..arrival.len]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::InvalidData
                ) => {}
            Err(e) => {
                log::warn!("the discovery socket failed: {e}");
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
}

impl Mac {
    fn beacon(&self, socket: &UdpSocket, arrival: &Arrival, bytes: &[u8]) {
        let Some(beacon) = std::str::from_utf8(bytes).ok().and_then(Beacon::decode) else {
            return;
        };
        let (nonce, fp, name, pair) = match beacon {
            Beacon::Ask { nonce, fp, name } => (nonce, fp, name, false),
            Beacon::Pair { nonce, fp, name } => (nonce, fp, name, true),
            Beacon::Here { .. } => return,
        };
        let Ok(fp) = fp.parse::<Fingerprint>() else {
            return;
        };
        if fp == self.me {
            return;
        }
        let source = IpAddr::V4(*arrival.from.ip());
        let (Some(to), Some(on)) = (arrival.to, arrival.on) else {
            log::debug!("a beacon from {} came without its destination or interface; not counted", arrival.from);
            return;
        };
        let lans = self.network.lans();
        let Some(lan) = lan::heard_on(&lans, source, to, on) else {
            log::debug!(
                "a beacon from {} to {to}, in by interface {on}, is not a broadcast on this Mac's network; not counted",
                arrival.from
            );
            return;
        };
        let now = Instant::now();
        self.heard.hear(source, lan.index, fp, now);
        log::debug!("heard {} ({}) broadcasting from {source} on {}", clean_name(&name), fp.short(), lan.name);
        if pair && self.open_window(fp, source, now) {
            log::info!("{} ({}) is about to ask to pair, from {source} on {}", clean_name(&name), fp.short(), lan.name);
        }
        self.refresh_gate(pair);
        let here = Beacon::Here { nonce, fp: self.me.to_string(), port: self.ask_port, name: self.answers.name() }.encode();
        if let Err(e) = socket.send_to(here.as_bytes(), arrival.from) {
            log::info!("could not answer {}: {e}", arrival.from);
        }
    }

    /// Open the window for `fp` from `ip`, or start its minute again. True when none was open
    /// for them: a device says `PAIR` to every broadcast address, more than once, and the log
    /// need not say so each time.
    fn open_window(&self, fp: Fingerprint, ip: IpAddr, now: Instant) -> bool {
        let mut windows = lock(&self.windows);
        windows.retain(|w| now.saturating_duration_since(w.opened) < PAIRING_WINDOW);
        let new = !windows.iter().any(|w| w.fp == fp && w.ip == ip);
        windows.retain(|w| w.fp != fp);
        if windows.len() >= MAX_WINDOWS {
            windows.remove(0);
        }
        windows.push(Window { fp, ip, opened: now });
        new
    }

    /// Close the window `fp` broadcast from `ip`, if there is one still open: it lets one pairing
    /// through, not two.
    fn take_window(&self, fp: &Fingerprint, ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut windows = lock(&self.windows);
        windows.retain(|w| now.saturating_duration_since(w.opened) < PAIRING_WINDOW);
        match windows.iter().position(|w| w.fp == *fp && w.ip == ip) {
            Some(at) => {
                windows.remove(at);
                true
            }
            None => false,
        }
    }

    /// Let through the handshake the devices allowed to ask and those in an open window, and no
    /// others. It is a first filter only -- what a device may do is decided again after the
    /// handshake, request by request -- so it is refreshed when a broadcast comes (before the
    /// device connects), at most once a second unless `force`, and every ten seconds.
    fn refresh_gate(&self, force: bool) {
        {
            let mut last = lock(&self.gate_refreshed);
            if !force && last.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
                return;
            }
            *last = Some(Instant::now());
        }
        let mut admitted: Vec<Fingerprint> = self.answers.allowed().iter().filter_map(|d| d.fp.parse().ok()).collect();
        let now = Instant::now();
        {
            let mut windows = lock(&self.windows);
            windows.retain(|w| now.saturating_duration_since(w.opened) < PAIRING_WINDOW);
            admitted.extend(windows.iter().map(|w| w.fp));
        }
        self.gate.set_paired(admitted);
    }

    async fn connection(self: Arc<Self>, connection: quinn::Connection) {
        let Some(fp) = transport::peer_fingerprint(&connection) else {
            connection.close(1u32.into(), b"no certificate");
            return;
        };
        if !speaks_spatikey(&connection) {
            connection.close(1u32.into(), b"not spatikey/1");
            return;
        }
        let peer = connection.remote_address();
        log::debug!("{} connected from {peer} to {:?}", fp.short(), connection.local_ip());
        if let Err(why) = self.heard.near(&self.network.lans(), peer.ip(), connection.local_ip(), &fp, Instant::now()) {
            // Still served, request by request, so that the device hears why; nothing gets past it.
            log::info!("{} connected from {peer}, which is not near: {why}", fp.short());
        }
        let conn = crate::service::next_conn();
        let pairing: Pairings = Arc::new(Mutex::new(None));
        let mut requests = tokio::task::JoinSet::new();
        loop {
            match connection.accept_bi().await {
                Ok((send, recv)) => {
                    requests.spawn(self.clone().request(connection.clone(), conn, fp, pairing.clone(), send, recv));
                }
                Err(e) => {
                    log::debug!("{} left: {e}", fp.short());
                    break;
                }
            }
            while requests.try_join_next().is_some() {}
        }
        // Its sessions close once nothing is still being answered for it.
        while requests.join_next().await.is_some() {}
        // A pairing it did not finish ends with it: whatever the owner answers lets nothing in.
        lock(&pairing).take();
        let mac = self.clone();
        let _ = tokio::task::spawn_blocking(move || mac.answers.closed(conn)).await;
    }

    async fn request(
        self: Arc<Self>,
        connection: quinn::Connection,
        conn: ConnId,
        fp: Fingerprint,
        pairing: Pairings,
        mut send: quinn::SendStream,
        mut recv: quinn::RecvStream,
    ) {
        let bytes = match tokio::time::timeout(REQUEST_WAIT, read_message(&mut recv)).await {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(e)) => {
                log::debug!("a request from {} could not be read: {e}", fp.short());
                return;
            }
            Err(_) => {
                log::debug!("a request from {} did not arrive", fp.short());
                return;
            }
        };
        let reply = self.answer(&connection, conn, fp, &pairing, bytes).await;
        let mut framed = Zeroizing::new(Vec::new());
        let written = serde_json::to_vec(&reply)
            .map(Zeroizing::new)
            .map_err(|e| e.to_string())
            .and_then(|json| wire::write_frame(&mut *framed, &json).map_err(|e| e.to_string()));
        if let Err(e) = written {
            log::warn!("could not write an answer for {}: {e}", fp.short());
            return;
        }
        if let Err(e) = send.write_all(&framed).await {
            log::debug!("an answer to {} did not go: {e}", fp.short());
        }
        let _ = send.finish();
    }

    async fn answer(
        self: &Arc<Self>,
        connection: &quinn::Connection,
        conn: ConnId,
        fp: Fingerprint,
        pairing: &Pairings,
        bytes: Zeroizing<Vec<u8>>,
    ) -> Reply {
        let mut env: Envelope = match serde_json::from_slice(&bytes) {
            Ok(env) => env,
            // Where it went wrong, but not what was there: it may be a password.
            Err(e) => {
                return Reply::err(
                    wire::id_of(&bytes),
                    Refusal::new(Code::BadRequest, format!("not a request (line {}, column {})", e.line(), e.column())),
                )
            }
        };
        drop(bytes);
        let id = env.id;
        let peer = connection.remote_address();
        if let Err(why) = self.heard.near(&self.network.lans(), peer.ip(), connection.local_ip(), &fp, Instant::now()) {
            log::info!("refused a request from {} at {peer}: {why}", fp.short());
            return Reply::err(id, Refusal::new(Code::NotSameLan, why));
        }
        match &env.request {
            Request::Pair { name } => return self.older_pairing(fp, id, name),
            Request::PairCommit { name, commit } => {
                let (name, commit) = (name.clone(), commit.clone());
                return self.pair_commit(connection, pairing, peer.ip(), fp, id, name, &commit);
            }
            Request::PairReveal { nonce } => {
                let nonce = nonce.clone();
                return self.pair_reveal(connection, pairing, fp, id, &nonce);
            }
            &Request::PairAgree { ok } => return self.pair_agree(connection, pairing, fp, id, ok).await,
            _ => {}
        }
        let mac = self.clone();
        tokio::task::spawn_blocking(move || {
            let among = || mac.answers.allowed().into_iter().find(|d| d.fp.parse::<Fingerprint>().ok() == Some(fp));
            let stranger = || Reply::err(id, Refusal::new(Code::NoApprover, "this device is not paired with this Mac: pair it again"));
            let Some(device) = among() else { return stranger() };
            // The name the owner allowed, never the one the device gives itself now -- and never
            // none: a request that names no device is this Mac's own, which a touch that lasts
            // may cover, and which may change who opens the vault.
            env.who.device = match clean_name(&device.name) {
                name if name.is_empty() => format!("a device ({})", fp.short()),
                name => name,
            };
            env.who.app = clean_name(&env.who.app);
            let reply = mac.answers.handle(conn, env);
            // Forgotten while a finger was waited for (its own request's, or the ones before it): the
            // finger that came was for nothing it may have now, and what it asked for stays here.
            if among().is_none() {
                log::info!("{} was forgotten while its request waited: not answered", fp.short());
                return stranger();
            }
            reply
        })
        .await
        .unwrap_or_else(|e| Reply::err(id, Refusal::new(Code::Failed, format!("the service failed: {e}"))))
    }

    /// A device that pairs the way Spatiands before 2026-12-04 did, with digits from the two
    /// certificates alone, which a certificate ground to match could show as well. Refused, its
    /// owner never asked: the device says to update it.
    fn older_pairing(&self, fp: Fingerprint, id: u64, name: &str) -> Reply {
        log::info!(
            "{} ({}) asked to pair the older way, with nothing committed to: refused, its Spatiand needs updating",
            clean_name(name),
            fp.short()
        );
        let me = self.answers.name();
        Reply::err(
            id,
            Refusal::new(
                Code::BadRequest,
                format!("{me} pairs only with a newer Spatiand: update Spatiand on this device, then pair again"),
            ),
        )
    }

    /// A pairing's first step: the device's commitment, taken with its window and this Mac's one
    /// pairing at a time, and answered with this Mac's own number.
    #[allow(clippy::too_many_arguments)]
    fn pair_commit(
        self: &Arc<Self>,
        connection: &quinn::Connection,
        pairing: &Pairings,
        peer: IpAddr,
        fp: Fingerprint,
        id: u64,
        name: String,
        commit: &str,
    ) -> Reply {
        let me = self.answers.name();
        let Some(commit) = unhex32(commit) else {
            return Reply::err(id, Refusal::new(Code::BadRequest, "a pairing's commitment is 64 hex digits"));
        };
        if lock(pairing).is_some() {
            return Reply::err(id, Refusal::new(Code::Denied, "a pairing is under way on this connection already: start the pairing again"));
        }
        if !self.take_window(&fp, lan::canonical(peer)) {
            return Reply::err(id, Refusal::new(Code::Denied, format!("{me} is not expecting this device to pair: start the pairing again")));
        }
        let Some(slot) = Slot::take(&self.pairing) else {
            return Reply::err(id, Refusal::new(Code::Denied, format!("another device is pairing with {me}: try again in a minute")));
        };
        let Some(mac_nonce) = pairing_nonce() else {
            return Reply::err(id, Refusal::new(Code::Failed, format!("{me} could not make a random number to pair with")));
        };
        static SERIAL: AtomicU64 = AtomicU64::new(1);
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let name = match clean_name(&name) {
            name if name.is_empty() => format!("a device ({})", fp.short()),
            name => name,
        };
        *lock(pairing) = Some(Pairing { serial, name, commit, mac_nonce, slot: Some(slot), shown: None });
        // The window is closed: the gate stops letting that certificate through.
        let mac = self.clone();
        tokio::task::spawn_blocking(move || mac.refresh_gate(true));
        // A device that does not go on to show its number gives this Mac's one pairing back.
        end_if_stuck(connection, pairing, serial, false, REVEAL_WAIT);
        Reply::ok(id, PairNonce { nonce: hex(&mac_nonce) })
    }

    /// The second: the device's number, checked against its commitment; then the digits, which
    /// the owner is asked with and the device is given.
    fn pair_reveal(self: &Arc<Self>, connection: &quinn::Connection, pairing: &Pairings, fp: Fingerprint, id: u64, nonce: &str) -> Reply {
        let device_nonce = unhex32(nonce);
        let (serial, name, code, slot, told) = {
            let mut state = lock(pairing);
            let Some(waiting) = state.as_mut().filter(|p| p.shown.is_none()) else {
                return Reply::err(
                    id,
                    Refusal::new(Code::Denied, "no pairing on this connection is waiting for this device's number: start the pairing again"),
                );
            };
            // The number it committed to, with the two certificates as this connection has them:
            // a commitment made for another connection does not open here.
            let Some(device_nonce) = device_nonce.filter(|n| pairing_commit(&fp, &self.me, n) == waiting.commit) else {
                log::warn!("{} ({}) showed a number other than the one it committed to: not paired", waiting.name, fp.short());
                *state = None;
                return Reply::err(id, Refusal::new(Code::Denied, "this device's number is not the one it committed to: nothing was paired"));
            };
            let code = pairing_code(&fp, &self.me, &device_nonce, &waiting.mac_nonce);
            let (told, owner) = tokio::sync::watch::channel(None);
            waiting.shown = Some(Shown { code: code.clone(), at: Instant::now(), owner });
            (waiting.serial, waiting.name.clone(), code, waiting.slot.take(), told)
        };
        log::info!("{name} ({}) asks to use SpatiKey on this Mac; asking the owner", fp.short());
        let (mac, fp_text, asked) = (self.clone(), fp.to_string(), code.clone());
        tokio::task::spawn_blocking(move || {
            let allowed = mac.answers.allow_device(&name, &fp_text, &asked);
            // Nobody may be waiting for it any more: the device said no, or went.
            let _ = told.send(Some(allowed));
            // The owner has answered: another device may pair.
            drop(slot);
        });
        end_if_stuck(connection, pairing, serial, true, AGREE_WAIT);
        Reply::ok(id, PairAnswer { code, paired: false })
    }

    /// The third: the device's word on the digits, which ends the pairing on this connection. A
    /// yes waits for the owner's answer, unless it is there already: the device is written down
    /// only when both said yes, over this connection, while it is still there.
    async fn pair_agree(self: &Arc<Self>, connection: &quinn::Connection, pairing: &Pairings, fp: Fingerprint, id: u64, ok: bool) -> Reply {
        let taken = {
            let mut state = lock(pairing);
            if state.as_ref().is_some_and(|p| p.shown.is_some()) {
                state.take()
            } else {
                None
            }
        };
        let Some(Pairing { name, shown: Some(Shown { code, at, mut owner }), .. }) = taken else {
            return Reply::err(id, Refusal::new(Code::Denied, "no digits were shown to this device on this connection: start the pairing again"));
        };
        if !ok {
            log::info!("{name} ({}) did not see this Mac's digits: nothing is paired, whatever the owner answers", fp.short());
            return Reply::ok(id, PairAnswer { code, paired: false });
        }
        let left = AGREE_WAIT.saturating_sub(at.elapsed());
        let said = tokio::select! {
            said = owner.wait_for(Option::is_some) => match said.map(|said| *said) {
                Ok(Some(true)) => Owner::Allowed,
                _ => Owner::Refused,
            },
            _ = connection.closed() => Owner::Gone,
            _ = tokio::time::sleep(left) => Owner::Late,
        };
        let me = self.answers.name();
        match said {
            Owner::Allowed if connection.close_reason().is_none() => {}
            Owner::Allowed | Owner::Gone => {
                log::info!("{name} ({}) went before its pairing was finished: not paired", fp.short());
                return Reply::err(id, Refusal::new(Code::NotReachable, "the connection went before the pairing was finished"));
            }
            Owner::Refused => {
                log::info!("the owner did not let {name} ({}) in", fp.short());
                return Reply::err(id, Refusal::new(Code::Denied, format!("the owner of {me} did not allow it: nothing was paired")));
            }
            Owner::Late => {
                return Reply::err(id, Refusal::new(Code::Timeout, format!("the owner of {me} did not answer in time: nothing was paired")));
            }
        }
        let mac = self.clone();
        let device = Device { fp: fp.to_string(), name: name.clone(), added: crate::now_ms() };
        let written = tokio::task::spawn_blocking(move || {
            let written = mac.answers.allow(device);
            mac.refresh_gate(true);
            written
        })
        .await;
        match written {
            Ok(Ok(())) => {
                log::info!("{name} ({}) may ask this Mac now: its owner and the device both said the digits are the same", fp.short());
                Reply::ok(id, PairAnswer { code, paired: true })
            }
            Ok(Err(e)) => Reply::err(id, Refusal::new(Code::Failed, format!("could not write the device down: {e}"))),
            Err(e) => Reply::err(id, Refusal::new(Code::Failed, format!("writing the device down failed: {e}"))),
        }
    }
}

/// End the pairing `serial` on `connection`, and close it, if after `wait` it is still at the
/// step `shown` says -- its number not yet shown, its digits not yet answered: a device that
/// stops half way gives this Mac's one pairing back, and keeps no connection open for it.
fn end_if_stuck(connection: &quinn::Connection, pairing: &Pairings, serial: u64, shown: bool, wait: Duration) {
    let (connection, pairing) = (connection.clone(), pairing.clone());
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        let stuck = {
            let mut state = lock(&pairing);
            let stuck = state.as_ref().is_some_and(|p| p.serial == serial && p.shown.is_some() == shown);
            if stuck {
                *state = None;
            }
            stuck
        };
        if stuck {
            log::info!("a pairing was not finished in time: its connection is closed");
            connection.close(1u32.into(), b"the pairing was not finished in time");
        }
    });
}

async fn take_requests(mac: Arc<Mac>, endpoint: quinn::Endpoint) {
    while let Some(incoming) = endpoint.accept().await {
        let mac = mac.clone();
        tokio::spawn(async move {
            match incoming.await {
                Ok(connection) => mac.connection(connection).await,
                Err(e) => log::info!("a device did not get as far as connecting: {e}"),
            }
        });
    }
}

/// Windows close and forgotten devices leave the gate even when no broadcast comes.
async fn tidy(mac: Arc<Mac>) {
    let mut every = tokio::time::interval(Duration::from_secs(10));
    loop {
        every.tick().await;
        let mac = mac.clone();
        let _ = tokio::task::spawn_blocking(move || {
            mac.refresh_gate(true);
            mac.heard.forget_old(Instant::now());
        })
        .await;
    }
}

// MARK: a device's side

/// A device's side: finding its Macs and asking them.
pub struct Asker {
    identity: Identity,
    local: PathBuf,
    name: String,
    beacons: Beacons,
    /// The connection kept to a Mac between requests: one touch can cover several, and a session
    /// belongs to the connection that opened it.
    link: Mutex<Option<Arc<Link>>>,
    /// One finding-and-connecting at a time, so that two requests at once share one connection.
    connecting: tokio::sync::Mutex<()>,
    /// Pairings whose digits are shown, waiting for this device's buddy, by the Mac's fingerprint.
    pending: Mutex<HashMap<Fingerprint, Waiting>>,
    runtime: OnceLock<Result<tokio::runtime::Runtime, String>>,
    /// The hosts this device has paired with: those that are Macs need no second pairing.
    hosts: Mutex<Option<HostList>>,
    /// The holder that last answered a request: asked first next time, if it answers.
    last: Mutex<Option<Fingerprint>>,
}

/// What [`Asker::also_ask`] is given: read each time, as hosts come and go.
pub type HostList = Box<dyn Fn() -> Vec<Device> + Send + Sync>;

impl Asker {
    /// `local` is `local/spatikey`, where `approvers.json` is kept; `name` is this device's.
    pub fn new(identity: Identity, local: PathBuf, name: String) -> Asker {
        Asker::with_network(identity, local, name, Network::system(), DISCOVERY_PORT)
    }

    /// [`Asker::new`] by another [`Network`] rule, broadcasting to another port: what tests drive.
    pub fn with_network(identity: Identity, local: PathBuf, name: String, network: Network, discovery: u16) -> Asker {
        Asker::with_ports(identity, local, name, network, vec![discovery])
    }

    /// [`Asker::with_network`] broadcasting to several ports: tests run more than one holder on
    /// one machine, where only one can have each port.
    pub fn with_ports(identity: Identity, local: PathBuf, name: String, network: Network, discovery: Vec<u16>) -> Asker {
        let beacons = Beacons { network, ports: discovery, fp: identity.fingerprint().to_string(), name: name.clone() };
        Asker {
            identity,
            local,
            name,
            beacons,
            link: Mutex::new(None),
            connecting: tokio::sync::Mutex::new(()),
            pending: Mutex::new(HashMap::new()),
            runtime: OnceLock::new(),
            hosts: Mutex::new(None),
            last: Mutex::new(None),
        }
    }

    /// Ask the Macs among the hosts this device is paired with, as well as those in its own list.
    /// Only a Mac answers a broadcast, and each is pinned to the certificate paired with.
    pub fn also_ask(&self, hosts: HostList) {
        *lock(&self.hosts) = Some(hosts);
    }

    /// The Macs this device can ask: those paired with SpatiKey, and its hosts.
    pub fn approvers(&self) -> Vec<Device> {
        let mut devices = self.paired_approvers();
        if let Some(hosts) = lock(&self.hosts).as_ref() {
            for host in hosts() {
                if !devices.iter().any(|d| same_fp(&d.fp, &host.fp)) {
                    devices.push(host);
                }
            }
        }
        devices
    }

    /// The Macs this device has paired with SpatiKey.
    fn paired_approvers(&self) -> Vec<Device> {
        let path = self.local.join(APPROVERS);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!("{} is not a list of Macs: {e}", path.display());
                Vec::new()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                log::warn!("could not read {}: {e}", path.display());
                Vec::new()
            }
        }
    }

    /// The paired Macs, each with whether it answers on this network right now.
    pub fn near(&self, wait: Duration) -> Vec<Approver> {
        let approvers = self.approvers();
        if approvers.is_empty() {
            return Vec::new();
        }
        let found = self.find(wait);
        let paired = self.paired_approvers();
        approvers
            .into_iter()
            .map(|d| {
                let near = found.iter().any(|f| same_fp(&f.fp, &d.fp));
                Approver { fp: d.fp, name: d.name, near }
            })
            // A host that is not here may be no Mac at all: not one to say could approve.
            .filter(|a| a.near || paired.iter().any(|d| same_fp(&d.fp, &a.fp)))
            .collect()
    }

    /// Broadcast and collect the Macs that answer within `wait`.
    pub fn find(&self, wait: Duration) -> Vec<Found> {
        let approvers = self.approvers();
        let answered = self.run(async { self.beacons.discover(false, wait, |_| false).await.0 }).unwrap_or_default();
        answered
            .into_iter()
            .map(|a| {
                let fp = a.fp.to_string();
                let paired = approvers.iter().any(|d| same_fp(&d.fp, &fp));
                Found { fp, name: a.name, address: a.ip.to_string(), paired }
            })
            .collect()
    }

    /// Send `env` to a paired Mac on this network and wait for its answer (a person may be
    /// asked: up to two minutes). `not_reachable` if none answers the broadcast, `no_approver`
    /// with none paired.
    pub fn call(&self, env: Envelope) -> Reply {
        self.call_with(env, &|_: &str, _: &str| {})
    }

    /// [`Asker::call`], telling `asking` which holder is asked -- its fingerprint and the name it
    /// answered with -- once one is chosen, and again if another is asked instead.
    ///
    /// Any paired holder that answers on this network will do. The one that answered last is
    /// asked first, if it answers within a moment of the first to; one that cannot answer --
    /// it does not hold the vault, or its sensor cannot be used now (a Mac with its lid shut) --
    /// is passed over for the next, since nobody was asked anything there.
    pub fn call_with(&self, env: Envelope, asking: &(dyn Fn(&str, &str) + Sync)) -> Reply {
        let id = env.id;
        let paired: Vec<Fingerprint> = self.approvers().iter().filter_map(|d| d.fp.parse().ok()).collect();
        if paired.is_empty() {
            return Reply::err(id, Refusal::new(Code::NoApprover, "this device is not paired with a Mac yet: pair it with one in SpatiKey"));
        }
        let framed = match frame(&env) {
            Ok(framed) => framed,
            Err(refusal) => return Reply::err(id, refusal),
        };
        drop(env);
        match self.run(self.ask(&paired, &framed, id, asking)) {
            Ok(Ok(reply)) => reply,
            Ok(Err(refusal)) | Err(refusal) => Reply::err(id, refusal),
        }
    }

    /// The holder that answered last, if any.
    pub fn last(&self) -> Option<String> {
        lock(&self.last).map(|fp| fp.to_string())
    }

    /// Pair with the Mac `fp` (found by [`Asker::find`]): commit to a number, take the Mac's,
    /// show this one, and come back with the six digits both now show -- `paired` false, the
    /// Mac's owner being asked meanwhile. The connection is kept for [`Asker::confirm`]; nothing
    /// is written down on either end before it.
    ///
    /// A Mac too old to know this (it pairs by the two certificates alone) is refused here, with
    /// words saying to update it: this device never pairs the older way.
    pub fn pair(&self, fp: &str) -> Result<PairAnswer, Refusal> {
        let mac: Fingerprint = fp.parse().map_err(|e: String| Refusal::new(Code::BadRequest, e))?;
        let mine = self.identity.fingerprint();
        if mac == mine {
            return Err(Refusal::new(Code::BadRequest, "a device cannot pair with itself"));
        }
        // One pairing with a Mac at a time, and none kept past its time.
        self.let_go(|waiting_for, waiting| *waiting_for == mac || waiting.since.elapsed() > AGREE_WAIT);
        let nonce = pairing_nonce().ok_or_else(|| Refusal::new(Code::Failed, "this device could not make a random number to pair with"))?;
        let commit = hex(&pairing_commit(&mine, &mac, &nonce));
        let commit = frame(&Envelope { id: 1, who: Who::default(), request: Request::PairCommit { name: self.name.clone(), commit } })?;
        let reveal = frame(&Envelope { id: 2, who: Who::default(), request: Request::PairReveal { nonce: hex(&nonce) } })?;
        let (link, theirs, said) = self.run(async {
            // The broadcast that opens the Mac's window for this certificate, and finds the Mac.
            let (answered, failure) = self.beacons.discover(true, PAIR_FIND_WAIT, |a| a.fp == mac).await;
            let Some(found) = answered.into_iter().find(|a| a.fp == mac) else {
                return Err(not_found(failure, "that Mac did not answer on this network"));
            };
            let link = self.connect(&found).await?;
            match pair_steps(&link, &commit, &reveal).await {
                Ok((theirs, said)) => Ok((link, theirs, said)),
                Err(refusal) => {
                    link.connection.close(0u32.into(), b"done");
                    let _ = tokio::time::timeout(Duration::from_millis(100), link.endpoint.wait_idle()).await;
                    Err(refusal)
                }
            }
        })??;
        let code = pairing_code(&mine, &mac, &nonce, &theirs);
        if !holders::same_code(&said, &code) {
            link.connection.close(0u32.into(), b"other digits");
            return Err(Refusal::new(
                Code::Failed,
                format!("{} worked out other digits ({said}) than this device ({code}): do not pair", link.name),
            ));
        }
        let name = link.name.clone();
        lock(&self.pending).insert(mac, Waiting { link, name, code: code.clone(), since: Instant::now() });
        Ok(PairAnswer { code, paired: false })
    }

    /// The buddy's word on the digits [`Asker::pair`] showed, said to the Mac. `ok`: once the
    /// Mac answers that its owner said yes too, the Mac is kept in `approvers.json`; any other
    /// answer is the refusal. Not `ok`: the Mac is told, which lets nothing in whatever its owner
    /// answers, and nothing is kept.
    pub fn confirm(&self, fp: &str, ok: bool) -> Result<(), Refusal> {
        let mac: Fingerprint = fp.parse().map_err(|e: String| Refusal::new(Code::BadRequest, e))?;
        let waiting = lock(&self.pending).remove(&mac);
        let Some(waiting) = waiting else {
            if !ok {
                return Ok(());
            }
            return Err(Refusal::new(Code::BadRequest, "no pairing with that Mac is waiting to be confirmed"));
        };
        let agree = frame(&Envelope { id: 3, who: Who::default(), request: Request::PairAgree { ok } })?;
        let wait = if ok { AGREED_WAIT } else { Duration::from_secs(5) };
        let reply = self.run(async {
            let reply = exchange(&waiting.link.connection, &agree, wait).await;
            waiting.link.connection.close(0u32.into(), b"done");
            let _ = tokio::time::timeout(Duration::from_millis(100), waiting.link.endpoint.wait_idle()).await;
            reply
        })?;
        if !ok {
            return Ok(());
        }
        let answer: PairAnswer = read(reply.map_err(Lost::refusal)?)?;
        if !answer.paired || !holders::same_code(&answer.code, &waiting.code) {
            return Err(Refusal::new(Code::Failed, format!("{} did not let this device in", waiting.name)));
        }
        let mut approvers = self.paired_approvers();
        approvers.retain(|d| d.fp.parse::<Fingerprint>().ok() != Some(mac));
        approvers.push(Device { fp: mac.to_string(), name: waiting.name.clone(), added: crate::now_ms() });
        let json = serde_json::to_vec_pretty(&approvers)
            .map_err(|e| Refusal::new(Code::Failed, format!("could not write the list of Macs: {e}")))?;
        write_private(&self.local.join(APPROVERS), &json)
            .map_err(|e| Refusal::new(Code::Failed, format!("could not write {APPROVERS}: {e}")))
    }

    /// Give up the pairings waiting that `which` picks, closing their connections.
    fn let_go(&self, which: impl Fn(&Fingerprint, &Waiting) -> bool) {
        let gone: Vec<Waiting> = {
            let mut pending = lock(&self.pending);
            let picked: Vec<Fingerprint> = pending.iter().filter(|(mac, waiting)| which(mac, waiting)).map(|(mac, _)| *mac).collect();
            picked.iter().filter_map(|mac| pending.remove(mac)).collect()
        };
        for waiting in gone {
            waiting.link.connection.close(0u32.into(), b"given up");
        }
    }

    /// Run `work` on this device's network runtime, made the first time it is needed.
    fn run<T: Send>(&self, work: impl std::future::Future<Output = T> + Send) -> Result<T, Refusal> {
        let runtime = self.runtime.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("spatikey-ask")
                .enable_all()
                .build()
                .map_err(|e| format!("could not start the network runtime: {e}"))
        });
        let runtime = runtime.as_ref().map_err(|e| Refusal::new(Code::Failed, e.clone()))?;
        if tokio::runtime::Handle::try_current().is_ok() {
            // Called from inside some other runtime, which may not block: wait on a thread of
            // its own.
            std::thread::scope(|scope| scope.spawn(|| runtime.block_on(work)).join())
                .map_err(|_| Refusal::new(Code::Failed, "the request's thread failed"))
        } else {
            Ok(runtime.block_on(work))
        }
    }

    async fn ask(&self, paired: &[Fingerprint], framed: &[u8], id: u64, asking: &(dyn Fn(&str, &str) + Sync)) -> Result<Reply, Refusal> {
        let mut fresh = false;
        // Holders passed over, and the last one's refusal, said if none is left.
        let mut passed: Vec<Fingerprint> = Vec::new();
        let mut passed_why: Option<Reply> = None;
        loop {
            let left: Vec<Fingerprint> = paired.iter().filter(|fp| !passed.contains(fp)).copied().collect();
            let (link, kept) = match self.link(&left, fresh).await {
                Ok(link) => link,
                Err(refusal) => return passed_why.map_or(Err(refusal), Ok),
            };
            asking(&link.mac.to_string(), &link.name);
            match exchange(&link.connection, framed, ANSWER_WAIT).await {
                Ok(reply) if reply.id != id => {
                    self.forget(&link);
                    return Err(Refusal::new(Code::Failed, "the Mac answered another request"));
                }
                Ok(reply) if reply.err.as_ref().is_some_and(|r| passes_over(r.code)) && left.len() > 1 => {
                    // Nobody was asked anything there: the next holder, on a connection of its own.
                    log::info!("{} cannot answer ({}); asking another", link.name, reply.err.as_ref().map(|r| r.message.as_str()).unwrap_or(""));
                    passed.push(link.mac);
                    passed_why = Some(reply);
                    self.forget(&link);
                    fresh = false;
                }
                Ok(reply) => {
                    let Some(refusal) = reply.err.as_ref().filter(|r| r.code == Code::NotSameLan) else {
                        *lock(&self.last) = Some(link.mac);
                        return Ok(reply);
                    };
                    // A kept connection may have outlived the Mac's memory of this device's last
                    // broadcast: once more, with a broadcast and a new connection.
                    self.forget(&link);
                    if kept && !fresh {
                        fresh = true;
                        continue;
                    }
                    return Ok(Reply::err(id, Refusal::new(Code::NotSameLan, format!("{} {TUNNEL_HINT}", refusal.message))));
                }
                // Nothing reached the Mac, on a connection kept from before: it had gone.
                Err(Lost::Before(_)) if kept && !fresh => {
                    self.forget(&link);
                    fresh = true;
                }
                Err(lost) => {
                    if !link.alive() {
                        self.forget(&link);
                    }
                    return Err(lost.refusal());
                }
            }
        }
    }

    /// The kept connection, if it is still good -- heard again first if its Mac last answered a
    /// broadcast too long ago -- or else a broadcast and a new connection to a paired Mac that
    /// answers it. Says whether the connection was a kept one.
    async fn link(&self, paired: &[Fingerprint], fresh: bool) -> Result<(Arc<Link>, bool), Refusal> {
        let _one_at_a_time = self.connecting.lock().await;
        let current = lock(&self.link).clone();
        if let Some(link) = current {
            if !fresh && link.alive() && paired.contains(&link.mac) {
                if link.heard_ago() <= STALE {
                    return Ok((link, true));
                }
                let mac = link.mac;
                let (answered, _) = self.beacons.discover(false, FIND_WAIT, |a| a.fp == mac).await;
                if answered.iter().any(|a| a.fp == mac) {
                    link.heard_now();
                    return Ok((link, true));
                }
            }
            self.forget(&link);
        }
        // Before each connection, a broadcast: it finds the holders, and it is what the holder
        // will judge the connection by. The one asked last is waited for a moment after another
        // has answered.
        let last = lock(&self.last).filter(|fp| paired.contains(fp));
        let (answered, failure) = self
            .beacons
            .discover_settling(
                false,
                FIND_WAIT,
                |a| paired.contains(&a.fp) && last.is_none_or(|last| last == a.fp),
                |a| paired.contains(&a.fp),
                PREFER_WAIT,
            )
            .await;
        let order = choose(&answered, paired, last);
        if order.is_empty() {
            return Err(not_found(failure, "no Mac this device is paired with answered on this network"));
        }
        // The first that lets this device connect.
        let mut refused = None;
        for mac in order {
            match self.connect(mac).await {
                Ok(link) => {
                    let link = Arc::new(link);
                    if let Some(old) = lock(&self.link).replace(link.clone()) {
                        old.connection.close(0u32.into(), b"replaced");
                    }
                    self.keep_heard(&link);
                    return Ok((link, false));
                }
                Err(refusal) => {
                    log::info!("could not connect to {}: {refusal}", mac.name);
                    refused = Some(refusal);
                }
            }
        }
        Err(refused.unwrap_or_else(|| Refusal::new(Code::NotReachable, "no Mac could be reached")))
    }

    async fn connect(&self, mac: &Answered) -> Result<Link, Refusal> {
        // From this device's own address on the Mac's network, so that the packets leave by
        // that network: a tunnel's route would bring them to the Mac from somewhere else, to be
        // refused.
        let lans = self.beacons.network.lans();
        let Some(lan) = lan::lan_in(&lans, mac.ip).cloned() else {
            return Err(Refusal::new(
                Code::NotReachable,
                format!("{} answered from {}, which is not on this device's network", mac.name, mac.ip),
            ));
        };
        let socket = UdpSocket::bind(SocketAddr::new(lan.addr, 0))
            .map_err(|e| Refusal::new(Code::Failed, format!("could not open a socket on {}: {e}", lan.addr)))?;
        tie_to_device(&socket, &lan);
        let endpoint = transport::client_on(&self.identity, vec![mac.fp], &[ALPN], socket)
            .map_err(|e| Refusal::new(Code::Failed, e))?;
        let target = SocketAddr::new(mac.ip, mac.port);
        let connecting = endpoint
            .connect(target, SERVER_NAME)
            .map_err(|e| Refusal::new(Code::Failed, format!("could not start a connection to {target}: {e}")))?;
        let connection = match tokio::time::timeout(CONNECT_WAIT, connecting).await {
            Err(_) => return Err(Refusal::new(Code::NotReachable, format!("{} did not answer at {target}", mac.name))),
            Ok(Err(e)) => return Err(refusal_of(&e)),
            Ok(Ok(connection)) => connection,
        };
        if !speaks_spatikey(&connection) {
            connection.close(1u32.into(), b"not spatikey/1");
            return Err(Refusal::new(Code::NotReachable, format!("what answered at {target} is not SpatiKey")));
        }
        Ok(Link { endpoint, connection, mac: mac.fp, name: mac.name.clone(), heard: Mutex::new(Instant::now()) })
    }

    /// While a connection is kept, a broadcast every [`ASK_EVERY`], so that the Mac keeps
    /// hearing this device; it stops when the connection goes.
    fn keep_heard(&self, link: &Arc<Link>) {
        let kept = Arc::downgrade(link);
        let beacons = self.beacons.clone();
        let mac = link.mac;
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(ASK_EVERY).await;
                match kept.upgrade() {
                    Some(link) if link.alive() => {}
                    _ => return,
                }
                let (answered, _) = beacons.discover(false, FIND_WAIT, |a| a.fp == mac).await;
                match kept.upgrade() {
                    Some(link) if answered.iter().any(|a| a.fp == mac) => link.heard_now(),
                    Some(_) => log::info!("the Mac did not answer this device's broadcast; it may have left the network"),
                    None => return,
                }
            }
        });
    }

    fn forget(&self, link: &Arc<Link>) {
        {
            let mut current = lock(&self.link);
            if current.as_ref().is_some_and(|kept| Arc::ptr_eq(kept, link)) {
                *current = None;
            }
        }
        link.connection.close(0u32.into(), b"done");
    }
}

impl Drop for Asker {
    fn drop(&mut self) {
        let link = self.link.get_mut().ok().and_then(|link| link.take());
        // A pairing left waiting ends with it: the Mac lets nothing in for it.
        let waiting: Vec<Waiting> = self.pending.get_mut().map(|pending| pending.drain().map(|(_, w)| w).collect()).unwrap_or_default();
        if let Some(Ok(runtime)) = self.runtime.take() {
            let links = link.iter().map(|link| &**link).chain(waiting.iter().map(|w| &w.link));
            let endpoints: Vec<quinn::Endpoint> = links
                .map(|link| {
                    link.connection.close(0u32.into(), b"done");
                    link.endpoint.clone()
                })
                .collect();
            // A moment for the close to reach the Mac, which ends this device's sessions then,
            // rather than when the connection times out.
            if !endpoints.is_empty() && tokio::runtime::Handle::try_current().is_err() {
                runtime.block_on(async move {
                    let _ = tokio::time::timeout(Duration::from_millis(200), async {
                        for endpoint in endpoints {
                            endpoint.wait_idle().await;
                        }
                    })
                    .await;
                });
            }
            runtime.shutdown_background();
        }
    }
}

/// A pairing whose digits are shown, waiting for this device's buddy: the connection it runs on
/// (its own, not the one requests are kept on), the Mac's name, the digits.
struct Waiting {
    link: Link,
    name: String,
    code: String,
    since: Instant,
}

/// A connection kept to a Mac.
struct Link {
    endpoint: quinn::Endpoint,
    connection: quinn::Connection,
    mac: Fingerprint,
    /// What it called itself when it answered.
    name: String,
    /// When the Mac last answered this device's broadcast.
    heard: Mutex<Instant>,
}

/// The holders that answered, in the order to try them: the one asked last first, then in the
/// order they answered (the nearest, as a rule, first).
fn choose<'a>(answered: &'a [Answered], paired: &[Fingerprint], last: Option<Fingerprint>) -> Vec<&'a Answered> {
    let mut order: Vec<&Answered> = answered.iter().filter(|a| paired.contains(&a.fp)).collect();
    if let Some(at) = last.and_then(|last| order.iter().position(|a| a.fp == last)) {
        let preferred = order.remove(at);
        order.insert(0, preferred);
    }
    order
}

/// A refusal that says the holder could not have asked anybody -- it does not hold the vault, or
/// its sensor cannot be used now -- so another holder may be asked in its place.
fn passes_over(code: Code) -> bool {
    matches!(code, Code::NotHere | Code::TouchIdUnavailable)
}

impl Link {
    fn alive(&self) -> bool {
        self.connection.close_reason().is_none()
    }

    fn heard_ago(&self) -> Duration {
        lock(&self.heard).elapsed()
    }

    fn heard_now(&self) {
        *lock(&self.heard) = Instant::now();
    }
}

/// A Mac that answered a broadcast.
#[derive(Debug, Clone)]
struct Answered {
    fp: Fingerprint,
    name: String,
    ip: IpAddr,
    port: u16,
}

/// What a device broadcasts with, apart from the device, for the task that keeps broadcasting
/// while a connection is kept.
#[derive(Clone)]
struct Beacons {
    network: Network,
    ports: Vec<u16>,
    fp: String,
    name: String,
}

impl Beacons {
    /// Broadcast `ASK` (or `PAIR`), and gather the Macs that answer within `wait` -- sooner once
    /// `enough` says one will do. With none, also what stopped the broadcast going, if anything did.
    async fn discover(&self, pair: bool, wait: Duration, enough: impl Fn(&Answered) -> bool) -> (Vec<Answered>, Option<String>) {
        self.discover_settling(pair, wait, enough, |_| false, Duration::ZERO).await
    }

    /// [`Beacons::discover`], and once one that will `good`ly do has answered, only `settle`
    /// more for the one that is `enough`: the holder asked last is waited for a moment, not for
    /// the whole of `wait` when it is not there.
    async fn discover_settling(
        &self,
        pair: bool,
        wait: Duration,
        enough: impl Fn(&Answered) -> bool,
        good: impl Fn(&Answered) -> bool,
        settle: Duration,
    ) -> (Vec<Answered>, Option<String>) {
        let nonce = nonce();
        let beacon = if pair {
            Beacon::Pair { nonce: nonce.clone(), fp: self.fp.clone(), name: self.name.clone() }
        } else {
            Beacon::Ask { nonce: nonce.clone(), fp: self.fp.clone(), name: self.name.clone() }
        }
        .encode();
        let socket = match tokio::net::UdpSocket::bind(SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), 0)).await {
            Ok(socket) => socket,
            Err(e) => return (Vec::new(), Some(format!("could not open a socket: {e}"))),
        };
        if let Err(e) = socket.set_broadcast(true) {
            return (Vec::new(), Some(format!("could not broadcast: {e}")));
        }
        let destinations: Vec<SocketAddr> = self.ports.iter().flat_map(|&port| self.network.destinations(port)).collect();
        let mut deadline = tokio::time::Instant::now() + wait;
        let mut answered: Vec<Answered> = Vec::new();
        let mut went = false;
        let mut failure = None;
        let mut sends = 0;
        let mut next_send = tokio::time::Instant::now();
        let mut buffer = [0u8; 2048];
        loop {
            let now = tokio::time::Instant::now();
            if now >= next_send && sends < SENDS {
                for to in &destinations {
                    match socket.send_to(beacon.as_bytes(), to).await {
                        Ok(_) => went = true,
                        Err(e) => {
                            log::debug!("could not broadcast to {to}: {e}");
                            failure = Some(format!("{to}: {e}"));
                        }
                    }
                }
                sends += 1;
                next_send = now + RESEND;
            }
            if now >= deadline {
                break;
            }
            let until = if sends < SENDS { next_send.min(deadline) } else { deadline };
            match tokio::time::timeout_at(until, socket.recv_from(&mut buffer)).await {
                Ok(Ok((length, from))) => {
                    if let Some(mac) = self.answer(&buffer[..length], from, &nonce) {
                        if !answered.iter().any(|a| a.fp == mac.fp) {
                            let done = enough(&mac);
                            let will_do = good(&mac);
                            answered.push(mac);
                            if done {
                                break;
                            }
                            if will_do {
                                deadline = deadline.min(tokio::time::Instant::now() + settle);
                            }
                        }
                    }
                }
                Ok(Err(e)) => {
                    log::debug!("while listening for Macs: {e}");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(_) => {}
            }
        }
        let failure = if answered.is_empty() && !went { failure } else { None };
        (answered, failure)
    }

    fn answer(&self, bytes: &[u8], from: SocketAddr, nonce: &str) -> Option<Answered> {
        let Beacon::Here { nonce: said, fp, port, name } = Beacon::decode(std::str::from_utf8(bytes).ok()?)? else {
            return None;
        };
        if said != nonce {
            return None;
        }
        let ip = lan::canonical(from.ip());
        // The device's own look at where the answer came from. It decides nothing -- the Mac
        // does -- but a Mac heard through a tunnel would only refuse.
        if lan::lan_in(&self.network.lans(), ip).is_none() {
            log::debug!("{name} answered from {ip}, which is not on this device's network; not asked");
            return None;
        }
        Some(Answered { fp: fp.parse().ok()?, name, ip, port })
    }
}

// MARK: both sides

/// What became of a request that got no answer.
enum Lost {
    /// It never reached the Mac: safe to send again, on a new connection.
    Before(Refusal),
    /// It went, and no answer came back. Not sent again, since a person may already be asked.
    After(Refusal),
}

impl Lost {
    fn refusal(self) -> Refusal {
        match self {
            Lost::Before(refusal) | Lost::After(refusal) => refusal,
        }
    }
}

/// A pairing's first two steps on `link`: the commitment, answered with the Mac's number; then
/// this device's number -- sent only once the Mac's is here -- answered with the Mac's digits.
async fn pair_steps(link: &Link, commit: &[u8], reveal: &[u8]) -> Result<([u8; 32], String), Refusal> {
    let reply = exchange(&link.connection, commit, PAIR_STEP_WAIT).await.map_err(Lost::refusal)?;
    if reply.err.as_ref().is_some_and(older_mac) {
        log::info!("{} does not know pairing with a commitment: its Spatiand is older", link.name);
        return Err(Refusal::new(
            Code::NotHere,
            format!("Update Spatiand on {} to pair this device: it pairs the older way, which is no longer safe", link.name),
        ));
    }
    let theirs: PairNonce = read(reply)?;
    let theirs = unhex32(&theirs.nonce).ok_or_else(|| Refusal::new(Code::Failed, format!("{}'s number is not 64 hex digits", link.name)))?;
    let reply = exchange(&link.connection, reveal, PAIR_STEP_WAIT).await.map_err(Lost::refusal)?;
    let shown: PairAnswer = read(reply)?;
    Ok((theirs, shown.code))
}

/// A Mac's refusal of a request it cannot read at all: what every Mac before 2026-12-04 answers
/// `pair_commit` with. Every one since 2026-10-29 says it in these words.
fn older_mac(refusal: &Refusal) -> bool {
    refusal.code == Code::BadRequest && refusal.message.starts_with("not a request")
}

/// An answer as what it should be, or the refusal it is.
fn read<T: serde::de::DeserializeOwned>(reply: Reply) -> Result<T, Refusal> {
    serde_json::from_value(reply.into_result()?)
        .map_err(|e| Refusal::new(Code::Failed, format!("an answer this device cannot read: {e}")))
}

/// One request on its own stream, and its answer.
async fn exchange(connection: &quinn::Connection, framed: &[u8], wait: Duration) -> Result<Reply, Lost> {
    let (mut send, mut recv) = connection.open_bi().await.map_err(|e| Lost::Before(refusal_of(&e)))?;
    if let Err(e) = send.write_all(framed).await {
        return Err(Lost::Before(match e {
            quinn::WriteError::ConnectionLost(e) => refusal_of(&e),
            other => Refusal::new(Code::NotReachable, format!("the request could not be sent: {other}")),
        }));
    }
    let _ = send.finish();
    let body = match tokio::time::timeout(wait, read_message(&mut recv)).await {
        Err(_) => return Err(Lost::After(Refusal::new(Code::Timeout, "the Mac did not answer in time"))),
        Ok(Err(Unread::Lost(e))) => {
            let refusal = refusal_of(&e);
            // A Mac that restarted has no memory of the connection, and resets it: it was asked
            // nothing.
            return Err(match e {
                quinn::ConnectionError::Reset => Lost::Before(refusal),
                _ => Lost::After(refusal),
            });
        }
        Ok(Err(other)) => return Err(Lost::After(Refusal::new(Code::Failed, format!("the Mac's answer did not arrive: {other}")))),
        Ok(Ok(body)) => body,
    };
    serde_json::from_slice(&body).map_err(|e| {
        Lost::After(Refusal::new(
            Code::Failed,
            format!("the Mac's answer could not be read (line {}, column {})", e.line(), e.column()),
        ))
    })
}

/// Why a message could not be read.
enum Unread {
    Lost(quinn::ConnectionError),
    Other(String),
}

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unread::Lost(e) => write!(f, "{e}"),
            Unread::Other(e) => write!(f, "{e}"),
        }
    }
}

/// One message in [`wire`]'s framing, from a stream.
async fn read_message(recv: &mut quinn::RecvStream) -> Result<Zeroizing<Vec<u8>>, Unread> {
    fn unread(e: quinn::ReadExactError) -> Unread {
        match e {
            quinn::ReadExactError::ReadError(quinn::ReadError::ConnectionLost(e)) => Unread::Lost(e),
            other => Unread::Other(other.to_string()),
        }
    }
    let mut length = [0u8; 4];
    recv.read_exact(&mut length).await.map_err(unread)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > wire::MAX_MESSAGE {
        return Err(Unread::Other(format!("a message of {length} bytes, larger than any request")));
    }
    let mut body = Zeroizing::new(vec![0u8; length]);
    recv.read_exact(&mut body[..]).await.map_err(unread)?;
    Ok(body)
}

fn frame(env: &Envelope) -> Result<Zeroizing<Vec<u8>>, Refusal> {
    let json = Zeroizing::new(
        serde_json::to_vec(env).map_err(|e| Refusal::new(Code::Failed, format!("could not write the request: {e}")))?,
    );
    let mut framed = Zeroizing::new(Vec::with_capacity(json.len() + 4));
    wire::write_frame(&mut *framed, &json).map_err(|e| Refusal::new(Code::BadRequest, format!("{e}")))?;
    Ok(framed)
}

/// What a lost connection means to the device.
fn refusal_of(e: &quinn::ConnectionError) -> Refusal {
    // TLS alerts travel as QUIC's crypto errors, 0x100 to 0x1ff.
    fn tls(code: quinn::TransportErrorCode) -> bool {
        u64::from(code) & !0xff == 0x100
    }
    match e {
        // The Mac turned this device's certificate down in the handshake. In TLS 1.3 that is
        // seen only after the connection seemed made, as its closing.
        quinn::ConnectionError::ConnectionClosed(close) if tls(close.error_code) => Refusal::new(
            Code::NoApprover,
            "the Mac does not let this device in: it is not paired with it, or no longer. Pair them again",
        ),
        // This end turned the Mac's down.
        quinn::ConnectionError::TransportError(error) if tls(error.code) => {
            Refusal::new(Code::NotReachable, "what answered is not the Mac this device paired with")
        }
        quinn::ConnectionError::TimedOut => Refusal::new(Code::NotReachable, "the Mac stopped answering"),
        quinn::ConnectionError::ApplicationClosed(close) => Refusal::new(
            Code::NotReachable,
            format!("the Mac closed the connection ({})", String::from_utf8_lossy(&close.reason)),
        ),
        other => Refusal::new(Code::NotReachable, format!("the connection to the Mac failed: {other}")),
    }
}

/// Whether the handshake agreed on `spatikey/1`. The handshake refuses a disagreement already;
/// this is the second look, which costs nothing.
fn speaks_spatikey(connection: &quinn::Connection) -> bool {
    connection
        .handshake_data()
        .and_then(|data| data.downcast::<quinn::crypto::rustls::HandshakeData>().ok())
        .is_some_and(|data| data.protocol.as_deref() == Some(ALPN))
}

/// On Linux, the socket is tied to the LAN's interface as well, which outranks any route a
/// tunnel has put in: unprivileged since Linux 5.7, and refused (EPERM) to an Android app,
/// where binding to the address is all there is.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn tie_to_device(socket: &UdpSocket, lan: &Lan) {
    use std::os::fd::AsRawFd;
    let Ok(name) = std::ffi::CString::new(lan.name.as_str()) else {
        return;
    };
    // SAFETY: a socket this process owns, and a NUL-terminated name the call only reads.
    let result = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_BINDTODEVICE,
            name.as_ptr() as *const libc::c_void,
            name.as_bytes_with_nul().len() as libc::socklen_t,
        )
    };
    if result != 0 {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EPERM) {
            log::debug!("not allowed to tie the socket to {}; it is bound to {} only", lan.name, lan.addr);
        } else {
            log::info!("could not tie the socket to {}: {e}", lan.name);
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn tie_to_device(_socket: &UdpSocket, _lan: &Lan) {}

/// A name a device gave, fit to show in a prompt: no control characters, none that turn the
/// text's direction around, at most 64 characters, trimmed.
fn clean_name(name: &str) -> String {
    let kept: String = name
        .chars()
        .filter(|&c| !c.is_control() && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(64)
        .collect();
    kept.trim().to_string()
}

/// The `id` of a request that would not read, if that much of it can be read.

fn same_fp(a: &str, b: &str) -> bool {
    matches!((a.parse::<Fingerprint>(), b.parse::<Fingerprint>()), (Ok(a), Ok(b)) if a == b)
}

fn not_found(failure: Option<String>, otherwise: &str) -> Refusal {
    Refusal::new(
        Code::NotReachable,
        match failure {
            Some(failure) => format!("could not broadcast on this network ({failure})"),
            None => otherwise.to_string(),
        },
    )
}

/// 16 random hex characters: what ties a Mac's answer to the broadcast it answers.
fn nonce() -> String {
    use aws_lc_rs::rand::SecureRandom;
    let mut bytes = [0u8; 8];
    if aws_lc_rs::rand::SystemRandom::new().fill(&mut bytes).is_err() {
        // It matches an answer, and is never trusted for more; the clock will do.
        bytes = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0)
            .to_be_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Write a file of this machine's own whole or not at all: a hidden file beside it, flushed to
/// disk, renamed over it; readable by this user only.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let folder = path
        .parent()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "a file with no folder"))?;
    std::fs::create_dir_all(folder)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let temporary = folder.join(format!(".{name}.{}.new", std::process::id()));
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_shown_in_a_prompt_cannot_turn_the_text_around_or_run_on() {
        assert_eq!(clean_name("  Steam Deck\n"), "Steam Deck");
        assert_eq!(clean_name("evil\u{202e}kced"), "evilkced");
        assert_eq!(clean_name(&"x".repeat(100)).len(), 64);
    }

    #[test]
    fn the_holder_asked_last_goes_first_then_the_order_they_answered() {
        let (a, b, c) = (Identity::new().unwrap().fingerprint(), Identity::new().unwrap().fingerprint(), Identity::new().unwrap().fingerprint());
        let answered = |fps: &[Fingerprint]| -> Vec<Answered> {
            fps.iter().map(|&fp| Answered { fp, name: String::new(), ip: Ipv4Addr::LOCALHOST.into(), port: 1 }).collect()
        };
        let heard = answered(&[a, b, c]);
        let order = |paired: &[Fingerprint], last| choose(&heard, paired, last).into_iter().map(|a| a.fp).collect::<Vec<_>>();
        assert_eq!(order(&[a, b, c], None), [a, b, c]);
        assert_eq!(order(&[a, b, c], Some(c)), [c, a, b]);
        assert_eq!(order(&[b, c], Some(a)), [b, c], "one not paired is not asked, last or not");
        assert_eq!(order(&[], Some(a)), Vec::<Fingerprint>::new());
        assert!(passes_over(Code::NotHere) && passes_over(Code::TouchIdUnavailable));
        assert!(!passes_over(Code::Denied) && !passes_over(Code::Timeout) && !passes_over(Code::FingerprintsChanged));
    }

    /// Known answers, worked out apart from this code (Python's hashlib, 2026-12-04): a device and
    /// a Mac that made them otherwise would never show the same digits.
    #[test]
    fn a_pairings_commitment_and_digits_are_byte_for_byte_what_they_were() {
        let (device, mac) = (Fingerprint([0x11; 32]), Fingerprint([0x22; 32]));
        let (mine, theirs) = ([0x33u8; 32], [0x44u8; 32]);
        assert_eq!(hex(&pairing_commit(&device, &mac, &mine)), "1b1f99bb989d43741a47441f82d6a87969ef6df381af87747ff9c91554cc904e");
        assert_eq!(pairing_code(&device, &mac, &mine, &theirs), "061 795");
    }

    #[test]
    fn the_digits_change_with_either_number_and_either_certificate() {
        let (device, mac, other) = (Fingerprint([0x11; 32]), Fingerprint([0x22; 32]), Fingerprint([3; 32]));
        let (mine, theirs, another) = ([0x33u8; 32], [0x44u8; 32], [6u8; 32]);
        assert_eq!(pairing_code(&mac, &device, &mine, &theirs), "527 571", "the device's place is not the Mac's");
        assert_eq!(pairing_code(&other, &mac, &mine, &theirs), "143 076", "another device");
        assert_eq!(pairing_code(&device, &other, &mine, &theirs), "729 989", "another Mac");
        assert_eq!(pairing_code(&device, &mac, &another, &theirs), "980 395", "another number of the device's");
        assert_eq!(pairing_code(&device, &mac, &mine, &another), "934 969", "another of the Mac's");
        // A commitment holds the number and both certificates: one made for another connection --
        // another Mac's certificate, as something in between has -- does not open on this one.
        let commit = pairing_commit(&device, &mac, &mine);
        assert_ne!(commit, pairing_commit(&device, &mac, &another));
        assert_ne!(commit, pairing_commit(&device, &other, &mine));
        assert_ne!(commit, pairing_commit(&other, &mac, &mine));
        assert_eq!(unhex32(&hex(&mine)), Some(mine));
        assert_eq!(unhex32(&"AB".repeat(32)), Some([0xab; 32]));
        assert!(unhex32("ab").is_none() && unhex32(&"zz".repeat(32)).is_none() && unhex32(&"ab".repeat(33)).is_none());
        let fresh = pairing_nonce().unwrap();
        assert_ne!(fresh, pairing_nonce().unwrap(), "a new number each time");
    }

    #[test]
    fn a_request_that_does_not_read_is_answered_by_its_id_when_it_has_one() {
        assert_eq!(wire::id_of(br#"{"id":9,"op":"nonsense"}"#), 9);
        assert_eq!(wire::id_of(b"not json"), 0);
    }
}
