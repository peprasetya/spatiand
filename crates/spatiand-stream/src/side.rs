//! The side link: what the owner's machines say to each other beside a session.
//!
//! A session ([`crate::link`]) is one device at one host, and the newest takes the windows over.
//! Some things are between **every** device and every host, and between the hosts themselves, at
//! all times and whoever has the windows: the shared settings kept in step ([`Side::Sync`]), and
//! SpatiPal, whose mind is on a host while a device is its window, ears and hands
//! ([`Side::Pal`]). Those go here: a connection of its own, on the port after the session's
//! ([`port`]), which takes nothing over. A host listens for it and dials the other hosts; a
//! device only dials.
//!
//! It is the same certificates and the same trust as the session's -- the owner's machines, by
//! fingerprint -- and a protocol name of its own ([`ALPN`]), so a session that knocked here, or a
//! side link at a session's port, is refused in the handshake. A host built before this listens
//! on no such port: dialling it finds nothing, and takes nothing from the device it serves.
//!
//! One stream, both ways, opened by whoever dialled, who writes `SPsd` on it first; each message its length (u32, little-endian)
//! and then itself, as the session's control messages are. A message an end does not know is
//! passed over.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::control::ConfigSync;
use crate::link::MAX_CONTROL;
use crate::transport::{self, peer_fingerprint, Fingerprint, Gate, Identity, Trust};

/// The protocol's name in the handshake.
pub const ALPN: &[u8] = b"spatiand-side/1";

/// What the one that dialled writes first on its stream.
const MAGIC: &[u8; 4] = b"SPsd";

/// Where a host listens for it: the port after its session's.
pub fn port(session_port: u16) -> u16 {
    session_port.wrapping_add(1)
}

/// The side links listened for in this process, if any: whose they are, and at which port. A
/// machine that is a host and a room in one program (a Mac) links its room to its own host by
/// it, which no list of hosts names.
static HERE: Mutex<Option<(Fingerprint, u16)>> = Mutex::new(None);

/// See [`HERE`].
pub fn listening_here() -> Option<(Fingerprint, u16)> {
    *HERE.lock().unwrap()
}

/// First tried again this long after a link could not be made or ended, and then at up to
/// [`RETRY_MOST`]: as a session comes back to its host.
const RETRY: Duration = Duration::from_secs(2);
const RETRY_MOST: Duration = Duration::from_secs(30);

/// **How much may wait to be written on one link before the link is let go** (the review of round
/// 3B, 2026-12-23). Whatever is said on a link waits until the other end has taken it, and nothing
/// held that back: an end alive enough to answer the link's keep-alives but taking nothing -- or
/// taking it slower than it is said -- had all of it kept, for as long as it stayed. (One that
/// answers nothing at all is let go after the link's 15 s of silence, which ends this with it: what
/// 15 s hold is what was said meanwhile, whatever that was.) A link is let go -- closed with
/// [`CLOSE_BEHIND`], what waited gone with it, and made again as one that ended is (`RETRY`), its
/// session and its settings begun afresh -- when what waits on it passes
///
/// - [`Bounds::still_most`] while nothing of it has been written for [`Bounds::still`]: an end
///   that takes nothing (not one that takes a long message slowly: [`PIECE`]);
/// - [`Bounds::most`] however it goes: an end too slow for what it is told.
///
/// Never single messages left out: what an end is told is whole or not at all. Looked at as a
/// message is said, with no timer: what nobody says more to does not grow.
#[derive(Clone, Copy, Debug)]
struct Bounds {
    /// 1 GiB: far more than the settings' link says at once -- every file of 512 KiB or less that
    /// a new machine lacks, at its first link -- so that a link that goes on, however slowly, is
    /// not let go in the middle of that, again at each new beginning.
    most: usize,
    /// 64 MiB: a couple of the largest messages there are (`MAX_CONTROL`, 33 MB).
    still_most: usize,
    /// 15 s, as long as the link's own silence.
    still: Duration,
}

impl Default for Bounds {
    fn default() -> Bounds {
        Bounds { most: 1 << 30, still_most: 64 << 20, still: Duration::from_secs(15) }
    }
}

/// The close code of a link let go for what waits on it ([`Bounds`]).
pub const CLOSE_BEHIND: u32 = 3;

/// **A message is written this much at a time, and each piece counts as written when it is**
/// (2026-12-24): "nothing written for [`Bounds::still`]" is then an end that took less than this
/// in that time, 64 KiB in 15 s. Counted once a message was written whole, one of megabytes on a
/// slow link -- the largest there is, 33 MB, at 1 MB a second is half a minute in the writing --
/// stood for an end that takes nothing, and its link was let go as soon as more was said to it
/// with [`Bounds::still_most`] waiting: in the middle of the settings' first copy to a new
/// machine, and again at each new beginning.
const PIECE: usize = 64 << 10;

/// One thing said. New kinds go last.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Side {
    /// The first thing either end says: its name, and whether it is a host. Said and heard by
    /// the link itself ([`Event::Linked`]): a link is up once the other end has said it, which a
    /// machine the other end does not trust never hears.
    Hello { name: String, host: bool },
    /// The shared settings, as a session says them.
    Sync(ConfigSync),
    /// SpatiPal's, as JSON (`spatipal_core::link`): `Up` from a device, `Down` from a host.
    Pal(String),
}

/// What happened on the links, for whoever started them.
#[derive(Debug)]
pub enum Event {
    /// A link is up, with `who` -- which has said its name, and whether it is a host; `dialled`
    /// when this end made it.
    Linked { link: u64, who: Fingerprint, name: String, host: bool, dialled: bool },
    /// (`held` until it is dealt with: no more is read on the link than may wait, [`crate::link::Waiting`].)
    Said { link: u64, said: Side, held: crate::link::Held },
    Unlinked { link: u64 },
}

enum Ask {
    Say(u64, Side),
    Dial(Fingerprint, String),
    Forget(Fingerprint),
    HangUp(Fingerprint),
    Close,
}

/// The side links of this machine.
pub struct Sides {
    asks: UnboundedSender<Ask>,
    /// Where it listens, when it does.
    pub listening: Option<SocketAddr>,
}

type Links = Arc<Mutex<HashMap<u64, Queue>>>;

/// A link's way out: what is to be written on it, each message as it goes; how many bytes of them
/// wait; and since when nothing has been written while something waited ([`Bounds`]).
#[derive(Clone)]
struct Queue {
    say: UnboundedSender<Vec<u8>>,
    waiting: Arc<AtomicUsize>,
    /// When the last message was written, or something began to wait: milliseconds since `begun`.
    moved: Arc<std::sync::atomic::AtomicU64>,
    begun: std::time::Instant,
    /// Let go already: nothing more is said on it.
    gone: Arc<std::sync::atomic::AtomicBool>,
    connection: quinn::Connection,
}

impl Queue {
    fn new(say: UnboundedSender<Vec<u8>>, connection: quinn::Connection) -> Queue {
        Queue { say, waiting: Default::default(), moved: Default::default(), begun: std::time::Instant::now(), gone: Default::default(), connection }
    }

    fn now(&self) -> u64 {
        self.begun.elapsed().as_millis() as u64
    }

    /// `bytes` to be written -- unless with them more would wait than `bounds` allow: then the link
    /// is let go instead. Whether it was.
    fn say(&self, bytes: Vec<u8>, bounds: Bounds) -> bool {
        if self.gone.load(Ordering::Relaxed) {
            return true;
        }
        let before = self.waiting.fetch_add(bytes.len(), Ordering::Relaxed);
        if before == 0 {
            self.moved.store(self.now(), Ordering::Relaxed);
        }
        let waiting = before + bytes.len();
        let still = Duration::from_millis(self.now().saturating_sub(self.moved.load(Ordering::Relaxed)));
        if waiting > bounds.most || (waiting > bounds.still_most && still >= bounds.still) {
            if !self.gone.swap(true, Ordering::Relaxed) {
                log::warn!("side: {} MB waiting to be written on a link, {:.1} s since any of it was taken: let go", waiting >> 20, still.as_secs_f32());
                self.connection.close(CLOSE_BEHIND.into(), b"too far behind");
            }
            return true;
        }
        let _ = self.say.send(bytes);
        false
    }

    /// `bytes` of what waited were written.
    fn written(&self, bytes: usize) {
        self.waiting.fetch_sub(bytes, Ordering::Relaxed);
        self.moved.store(self.now(), Ordering::Relaxed);
    }
}

#[derive(Clone)]
struct Shared {
    identity: Identity,
    /// What this end says of itself.
    hello: Side,
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
    links: Links,
    /// The links this end dialled, by whom to: ended when that machine is forgotten.
    dialled: Arc<Mutex<HashMap<Fingerprint, (u64, quinn::Connection)>>>,
    /// Every connection there is, to end them all ([`Sides::close`]).
    all: Arc<Mutex<HashMap<u64, quinn::Connection>>>,
    serial: Arc<std::sync::atomic::AtomicU64>,
    /// How much may wait on one link ([`Bounds`]; less in a test).
    bounds: Bounds,
}

impl Shared {
    fn happened(&self, event: Event) {
        let _ = self.events.send(event);
        (self.wake)();
    }

    /// The link this end dialled to `who` is ended, if there is one: its task was, and cannot say so
    /// itself.
    fn let_go(&self, who: Fingerprint) {
        let Some((link, connection)) = self.dialled.lock().unwrap().remove(&who) else { return };
        connection.close(0u32.into(), b"");
        self.all.lock().unwrap().remove(&link);
        if self.links.lock().unwrap().remove(&link).is_some() {
            self.happened(Event::Unlinked { link });
        }
    }
}

impl Sides {
    /// Begin, on a thread of its own, as the machine called `name`. With `listen`, links are taken there from whoever `gate`
    /// admits (a host); without, links are only dialled (a device). What happens comes on the
    /// receiver, and `wake` is called after each.
    pub fn start(identity: &Identity, name: &str, listen: Option<(SocketAddr, Arc<Gate>)>, wake: impl Fn() + Send + Sync + 'static) -> Result<(Sides, Receiver<Event>), String> {
        Sides::start_with(identity, name, listen, wake, Bounds::default())
    }

    /// As [`Sides::start`], with `bounds` to what may wait on a link.
    fn start_with(identity: &Identity, name: &str, listen: Option<(SocketAddr, Arc<Gate>)>, wake: impl Fn() + Send + Sync + 'static, bounds: Bounds) -> Result<(Sides, Receiver<Event>), String> {
        let (events, happened) = channel();
        let (asks, asked) = unbounded_channel();
        let shared = Shared { identity: identity.clone(), hello: Side::Hello { name: name.to_string(), host: listen.is_some() }, events, wake: Arc::new(wake), links: Links::default(), dialled: Default::default(), all: Default::default(), serial: Default::default(), bounds };
        let (ready, readied) = channel::<Result<Option<SocketAddr>, String>>();
        std::thread::Builder::new()
            .name("side".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(runtime) => runtime,
                    Err(e) => {
                        let _ = ready.send(Err(format!("no runtime for the side links: {e}")));
                        return;
                    }
                };
                runtime.block_on(async move {
                    let endpoint = match listen {
                        Some((bind, gate)) => match transport::server_with(bind, &shared.identity, Trust::Gate(gate), &[ALPN], true) {
                            Ok(endpoint) => Some(endpoint),
                            Err(e) => {
                                let _ = ready.send(Err(e));
                                return;
                            }
                        },
                        None => None,
                    };
                    let _ = ready.send(Ok(endpoint.as_ref().and_then(|e| e.local_addr().ok())));
                    if let Some(endpoint) = endpoint.clone() {
                        tokio::spawn(doorway(endpoint, shared.clone()));
                    }
                    run(asked, shared).await;
                    // Closed: said to every other end, rather than left for them to find out.
                    if let Some(endpoint) = endpoint {
                        endpoint.close(0u32.into(), b"");
                        let _ = tokio::time::timeout(Duration::from_secs(1), endpoint.wait_idle()).await;
                    } else {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                });
            })
            .map_err(|e| format!("no thread for the side links: {e}"))?;
        let listening = readied.recv().map_err(|_| "the side links did not start".to_string())??;
        if let Some(at) = listening {
            *HERE.lock().unwrap() = Some((identity.fingerprint(), at.port()));
        }
        Ok((Sides { asks, listening }, happened))
    }

    /// Say this on a link. Nothing if the link has gone.
    pub fn say(&self, link: u64, what: Side) {
        let _ = self.asks.send(Ask::Say(link, what));
    }

    /// Keep a link to the machine `who` at `address` (a session's address: the side port is the
    /// one after its port), made again whenever it ends, until [`Sides::forget`].
    pub fn dial(&self, who: Fingerprint, address: &str) {
        let _ = self.asks.send(Ask::Dial(who, address.to_string()));
    }

    /// End every link and take no more: the other ends are told now, where a machine that just
    /// stopped would be missed only when nothing had come from it for a while.
    pub fn close(&self) {
        let _ = self.asks.send(Ask::Close);
    }

    /// No longer keep a link to `who`; the one there is ended.
    pub fn forget(&self, who: Fingerprint) {
        let _ = self.asks.send(Ask::Forget(who));
    }

    /// End every link there is with `who`, whichever end made it: a machine that is not let in any more. (The gate is
    /// asked as a link is made, and never again: one that was up when its machine was taken off the list stayed up.)
    pub fn hang_up(&self, who: Fingerprint) {
        let _ = self.asks.send(Ask::HangUp(who));
    }
}

async fn run(mut asked: UnboundedReceiver<Ask>, shared: Shared) {
    let mut dialling: HashMap<Fingerprint, (String, tokio::task::JoinHandle<()>)> = HashMap::new();
    while let Some(ask) = asked.recv().await {
        match ask {
            Ask::Say(link, what) => {
                let to = shared.links.lock().unwrap().get(&link).cloned();
                if let Some(to) = to {
                    // (Its length counts against what may wait: `Bounds`.)
                    if let Ok(bytes) = crate::to_bytes(&what) {
                        to.say(bytes, shared.bounds);
                    }
                }
            }
            Ask::Dial(who, address) => {
                if dialling.get(&who).is_some_and(|(at, task)| *at == address && !task.is_finished()) {
                    continue;
                }
                if let Some((_, old)) = dialling.remove(&who) {
                    old.abort();
                    shared.let_go(who);
                }
                let task = tokio::spawn(keep_dialling(who, address.clone(), shared.clone()));
                dialling.insert(who, (address, task));
            }
            Ask::HangUp(who) => {
                // Each says itself that it has ended (`attend`).
                for connection in shared.all.lock().unwrap().values().filter(|connection| peer_fingerprint(connection) == Some(who)) {
                    connection.close(0u32.into(), b"");
                }
            }
            Ask::Close => {
                for (_, (_, task)) in dialling.drain() {
                    task.abort();
                }
                for (_, connection) in shared.all.lock().unwrap().drain() {
                    connection.close(0u32.into(), b"");
                }
                return;
            }
            Ask::Forget(who) => {
                if let Some((_, task)) = dialling.remove(&who) {
                    task.abort();
                }
                shared.let_go(who);
            }
        }
    }
}

/// The address of the side port of the host whose session is at `address`.
async fn side_address(address: &str) -> Result<SocketAddr, String> {
    let mut found = crate::link::resolve(address).await?;
    found.set_port(port(found.port()));
    Ok(found)
}

async fn keep_dialling(who: Fingerprint, address: String, shared: Shared) {
    let mut wait = RETRY;
    loop {
        match dial_once(who, &address, &shared).await {
            // It was up: come back to it soon.
            Ok(()) => wait = RETRY,
            Err(why) => {
                log::debug!("side: {address}: {why}");
                wait = (wait * 2).min(RETRY_MOST);
            }
        }
        tokio::time::sleep(wait).await;
    }
}

/// `Ok` once it has been up and has ended.
async fn dial_once(who: Fingerprint, address: &str, shared: &Shared) -> Result<(), String> {
    let to = side_address(address).await?;
    let bind: SocketAddr = if to.is_ipv6() { "[::]:0".parse().unwrap() } else { "0.0.0.0:0".parse().unwrap() };
    let endpoint = transport::client_with(&shared.identity, vec![who], &[ALPN], bind)?;
    let connection = endpoint.connect(to, transport::CERT_NAME).map_err(|e| e.to_string())?.await.map_err(|e| e.to_string())?;
    let (mut send, receive) = connection.open_bi().await.map_err(|e| e.to_string())?;
    // A stream is nothing to the other end until something is written on it.
    send.write_all(MAGIC).await.map_err(|e| e.to_string())?;
    let link = shared.serial.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    shared.dialled.lock().unwrap().insert(who, (link, connection.clone()));
    let was_up = attend(link, connection.clone(), who, true, send, receive, shared).await;
    shared.dialled.lock().unwrap().remove(&who);
    let why = connection.close_reason();
    endpoint.close(0u32.into(), b"");
    // One that does not trust this machine lets its handshake finish and ends it after.
    was_up.then_some(()).ok_or_else(|| format!("it did not link: {}", why.map_or("no reason given".into(), |e| e.to_string())))
}

async fn doorway(endpoint: quinn::Endpoint, shared: Shared) {
    let mut arrivals = transport::Arrivals::of(endpoint);
    while let Some((connection, who)) = arrivals.next().await {
        let shared = shared.clone();
        tokio::spawn(async move {
            let Ok((send, mut receive)) = connection.accept_bi().await else { return };
            let mut magic = [0u8; 4];
            if receive.read_exact(&mut magic).await.is_err() || &magic != MAGIC {
                connection.close(1u32.into(), b"not a side link");
                return;
            }
            let link = shared.serial.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            attend(link, connection, who, false, send, receive, &shared).await;
        });
    }
}

/// One link, for as long as it lasts. Whether it was ever up.
async fn attend(link: u64, connection: quinn::Connection, who: Fingerprint, dialled: bool, mut send: quinn::SendStream, mut receive: quinn::RecvStream, shared: &Shared) -> bool {
    let (say, mut to_say) = unbounded_channel::<Vec<u8>>();
    let queue = Queue::new(say, connection.clone());
    if let Ok(hello) = crate::to_bytes(&shared.hello) {
        queue.say(hello, shared.bounds);
    }
    shared.all.lock().unwrap().insert(link, connection.clone());
    let mut up = false;
    let writer = queue.clone();
    let writing = async {
        while let Some(bytes) = to_say.recv().await {
            if send.write_all(&(bytes.len() as u32).to_le_bytes()).await.is_err() {
                return;
            }
            // A piece at a time (`PIECE`): what is written of a long message counts as it is
            // written, not once the whole of it is.
            for piece in bytes.chunks(PIECE) {
                if send.write_all(piece).await.is_err() {
                    return;
                }
                // Written: the other end's to take, no longer this one's to keep.
                writer.written(piece.len());
            }
        }
    };
    let waiting = crate::link::Waiting::default();
    let reading = async {
        loop {
            waiting.room().await;
            let mut length = [0u8; 4];
            if receive.read_exact(&mut length).await.is_err() {
                return;
            }
            let length = u32::from_le_bytes(length) as usize;
            if length > MAX_CONTROL {
                log::warn!("side: a message claiming {length} bytes is not one");
                return;
            }
            let mut bytes = vec![0u8; length];
            if receive.read_exact(&mut bytes).await.is_err() {
                return;
            }
            match crate::from_bytes::<Side>(&bytes) {
                Ok(Side::Hello { name, host }) if !up => {
                    up = true;
                    shared.links.lock().unwrap().insert(link, queue.clone());
                    shared.happened(Event::Linked { link, who, name, host, dialled });
                }
                Ok(_) if !up => return,
                Ok(said) => {
                    let held = match &said {
                        Side::Sync(what) => waiting.holds_of_the_settings(what, length),
                        _ => waiting.holds(length),
                    };
                    shared.happened(Event::Said { link, said, held });
                }
                Err(e) => log::debug!("side: a message this end does not know: {e}"),
            }
        }
    };
    tokio::select! {
        _ = writing => {}
        _ = reading => {}
        _ = connection.closed() => {}
    }
    connection.close(0u32.into(), b"");
    shared.all.lock().unwrap().remove(&link);
    if shared.links.lock().unwrap().remove(&link).is_some() {
        shared.happened(Event::Unlinked { link });
    }
    up
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(events: &Receiver<Event>) -> Event {
        events.recv_timeout(Duration::from_secs(10)).expect("nothing happened on the side link")
    }

    /// A device that says hello on its side link and then takes nothing of what it is told -- its
    /// connection alive, its keep-alives answered, its stream never read. On a thread of its own;
    /// how its connection ended comes on the receiver.
    fn reading_nothing(device: Identity, host: Fingerprint, at: SocketAddr) -> Receiver<quinn::ConnectionError> {
        let (ended, end) = channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                let endpoint = transport::client_with(&device, vec![host], &[ALPN], "127.0.0.1:0".parse().unwrap()).unwrap();
                let connection = endpoint.connect(at, transport::CERT_NAME).unwrap().await.unwrap();
                let (mut send, _never_read) = connection.open_bi().await.unwrap();
                send.write_all(MAGIC).await.unwrap();
                let hello = crate::to_bytes(&Side::Hello { name: "stalled".into(), host: false }).unwrap();
                send.write_all(&(hello.len() as u32).to_le_bytes()).await.unwrap();
                send.write_all(&hello).await.unwrap();
                let _ = ended.send(connection.closed().await);
            });
        });
        end
    }

    /// A device that says hello on its side link and takes what it is told at `rate` bytes a second,
    /// a tenth of a second's worth at a time, reading none of it as messages. On a thread of its
    /// own, for as long as its connection lasts.
    fn reading_slowly(device: Identity, host: Fingerprint, at: SocketAddr, rate: usize) {
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                let endpoint = transport::client_with(&device, vec![host], &[ALPN], "127.0.0.1:0".parse().unwrap()).unwrap();
                let connection = endpoint.connect(at, transport::CERT_NAME).unwrap().await.unwrap();
                let (mut send, mut receive) = connection.open_bi().await.unwrap();
                send.write_all(MAGIC).await.unwrap();
                let hello = crate::to_bytes(&Side::Hello { name: "slow".into(), host: false }).unwrap();
                send.write_all(&(hello.len() as u32).to_le_bytes()).await.unwrap();
                send.write_all(&hello).await.unwrap();
                let mut taken = vec![0u8; rate / 10];
                while receive.read_exact(&mut taken).await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            });
        });
    }

    /// **A link whose other end takes nothing is let go once what waits on it passes its bound**
    /// ([`Bounds`]; the review of round 3B, 2026-12-23): a device alive but reading nothing -- or
    /// slower than it is told -- had everything said to it kept, for as long as it stayed. Shown with
    /// bounds of 300 KB still (a second) and 4 MB in all, 64 KB at a time, never with a flood: past
    /// what its stream takes before it is read (some 1.2 MB, quinn's own), it is let go as soon as
    /// more is said to it a second on, or at once past 4 MB; and it says why. A device that reads is
    /// told all of it, more than both bounds in all, 64 KB at a time or 2.5 MB at once, and is not.
    #[test]
    fn a_link_whose_other_end_takes_nothing_is_let_go_once_what_waits_passes_its_bound() {
        let bounds = Bounds { most: 4 << 20, still_most: 300_000, still: Duration::from_secs(1) };
        let (host, stalled, also, reader) = (Identity::new().unwrap(), Identity::new().unwrap(), Identity::new().unwrap(), Identity::new().unwrap());
        let gate = Arc::new(Gate::new(vec![stalled.fingerprint(), also.fingerprint(), reader.fingerprint()]));
        let (at_host, host_events) = Sides::start_with(&host, "host", Some(("127.0.0.1:0".parse().unwrap(), gate)), || {}, bounds).unwrap();
        let listening = at_host.listening.unwrap();
        let piece = Side::Pal("x".repeat(64 << 10));
        // The device's connection ends: told why -- or, now and then when it is let go in the middle
        // of being written to, reset, the host's end of it gone before its word reached the device.
        let let_go = |ended: Receiver<quinn::ConnectionError>, which: &str| match ended.recv_timeout(Duration::from_secs(10)).expect("the device's connection did not end") {
            quinn::ConnectionError::ApplicationClosed(closed) => assert_eq!((u64::from(closed.error_code), &closed.reason[..]), (CLOSE_BEHIND as u64, &b"too far behind"[..])),
            quinn::ConnectionError::Reset => {}
            other => panic!("{which}: {other:?}"),
        };
        // Still: 2.5 MB said to it at once, more than its stream takes and 300 KB more -- kept, for
        // that is all; a second on, the next word lets it go.
        let ended = reading_nothing(stalled, host.fingerprint(), listening);
        let Event::Linked { link, host: false, .. } = next(&host_events) else { panic!("the device is not linked") };
        for _ in 0..40 {
            at_host.say(link, piece.clone());
        }
        std::thread::sleep(Duration::from_millis(1300));
        assert!(host_events.try_recv().is_err(), "let go before a second without anything of it taken");
        at_host.say(link, piece.clone());
        assert!(matches!(next(&host_events), Event::Unlinked { link: l } if l == link), "not let go");
        let_go(ended, "still");
        // Past 4 MB however it goes: at once.
        let ended = reading_nothing(also, host.fingerprint(), listening);
        let Event::Linked { link, .. } = next(&host_events) else { panic!("the second device is not linked") };
        let began = std::time::Instant::now();
        for _ in 0..90 {
            at_host.say(link, piece.clone());
        }
        assert!(matches!(next(&host_events), Event::Unlinked { link: l } if l == link), "not let go");
        assert!(began.elapsed() < Duration::from_secs(1), "let go only after {:?}", began.elapsed());
        let_go(ended, "most");
        // A device that takes what it is told: 64 KB at a time, a second apart now and then, and
        // 2.5 MB at once -- never let go.
        let (at_reader, reader_events) = Sides::start(&reader, "deck", None, || {}).unwrap();
        at_reader.dial(host.fingerprint(), &format!("127.0.0.1:{}", listening.port() - 1));
        let Event::Linked { link: reading, .. } = next(&host_events) else { panic!("the reader is not linked") };
        assert!(matches!(next(&reader_events), Event::Linked { .. }));
        for n in 0..12 {
            at_host.say(reading, Side::Pal(format!("{n}{}", "y".repeat(64 << 10))));
            let Event::Said { said: Side::Pal(got), .. } = next(&reader_events) else { panic!("the reader was not told {n}") };
            assert!(got.starts_with(&n.to_string()));
            if n % 4 == 0 {
                std::thread::sleep(Duration::from_millis(1100));
            }
        }
        for _ in 0..40 {
            at_host.say(reading, piece.clone());
        }
        for n in 0..40 {
            assert!(matches!(next(&reader_events), Event::Said { said: Side::Pal(_), .. }), "the reader was not told {n} of 40");
        }
        assert!(host_events.try_recv().is_err(), "the reader's link was let go");
    }

    /// **A long message taken slowly is not an end that takes nothing** (2026-12-24, the review of
    /// the bound above): what is written of a message counts as it is written, [`PIECE`] by
    /// [`PIECE`]. Counted only once a message was written whole, a device taking one of megabytes
    /// at its own pace for longer than [`Bounds::still`] -- 33 MB at 1 MB a second is half a minute
    /// -- had "nothing written" all that while, and was let go as soon as more was said to it with
    /// enough waiting. Shown with 300 KB still for 2 s: 4 MB in one message to a device that takes
    /// 400 KB a second -- some 7 s in the writing, past what its stream takes at once -- and more
    /// said to it every 2.2 s meanwhile.
    #[test]
    fn a_long_message_taken_slowly_is_not_an_end_that_takes_nothing() {
        let bounds = Bounds { most: 64 << 20, still_most: 300_000, still: Duration::from_secs(2) };
        let (host, slow) = (Identity::new().unwrap(), Identity::new().unwrap());
        let gate = Arc::new(Gate::new(vec![slow.fingerprint()]));
        let (at_host, host_events) = Sides::start_with(&host, "host", Some(("127.0.0.1:0".parse().unwrap(), gate)), || {}, bounds).unwrap();
        reading_slowly(slow, host.fingerprint(), at_host.listening.unwrap(), 400_000);
        let Event::Linked { link, host: false, .. } = next(&host_events) else { panic!("the device is not linked") };
        at_host.say(link, Side::Pal("x".repeat(4 << 20)));
        for n in 0..3 {
            std::thread::sleep(Duration::from_millis(2200));
            at_host.say(link, Side::Pal("y".repeat(64 << 10)));
            assert!(host_events.recv_timeout(Duration::from_millis(300)).is_err(), "let go while it took a long message at its own pace ({n})");
        }
    }

    #[test]
    fn a_device_links_to_a_host_beside_its_session_and_each_hears_the_other() {
        let (host, device, stranger) = (Identity::new().unwrap(), Identity::new().unwrap(), Identity::new().unwrap());
        let gate = Arc::new(Gate::new(vec![device.fingerprint()]));
        let (at_host, host_events) = Sides::start(&host, "host", Some(("127.0.0.1:0".parse().unwrap(), gate)), || {}).unwrap();
        let listening = at_host.listening.unwrap();
        // The address a device has is the session's: the port before.
        let session = format!("127.0.0.1:{}", listening.port() - 1);
        let (at_device, device_events) = Sides::start(&device, "deck", None, || {}).unwrap();
        at_device.dial(host.fingerprint(), &session);
        let Event::Linked { link: up, who, name, host: true, dialled: true } = next(&device_events) else { panic!("the device is not linked") };
        assert_eq!((who, name.as_str()), (host.fingerprint(), "host"));
        let Event::Linked { link: down, who, name, host: false, dialled: false } = next(&host_events) else { panic!("the host is not linked") };
        assert_eq!((who, name.as_str()), (device.fingerprint(), "deck"));
        at_device.say(up, Side::Pal("{\"Stop\":null}".into()));
        let Event::Said { said, .. } = next(&host_events) else { panic!() };
        assert_eq!(said, Side::Pal("{\"Stop\":null}".into()));
        // A file's worth, larger than a packet.
        let big = Side::Sync(ConfigSync::File { path: "a".into(), modified_ms: 1, bytes: Some(vec![7; 300_000]) });
        at_host.say(down, big.clone());
        let Event::Said { said, .. } = next(&device_events) else { panic!() };
        assert_eq!(said, big);
        // A machine that is not the owner's does not get in.
        let (at_stranger, stranger_events) = Sides::start(&stranger, "who", None, || {}).unwrap();
        at_stranger.dial(host.fingerprint(), &session);
        assert!(stranger_events.recv_timeout(Duration::from_millis(1500)).is_err());
        // The device gone, the host is told; and it comes back by itself.
        at_device.forget(host.fingerprint());
        assert!(matches!(next(&host_events), Event::Unlinked { .. }));
        assert!(matches!(next(&device_events), Event::Unlinked { .. }));
        at_device.dial(host.fingerprint(), &session);
        assert!(matches!(next(&host_events), Event::Linked { .. }));
    }

    /// **What a machine says faster than it is dealt with waits there, not in this one's memory** (hunt 27's list): everything
    /// that came on a link was read and kept until somebody took it, 100 MB of it here in a second. Nothing of it is lost.
    #[test]
    fn what_is_said_faster_than_it_is_dealt_with_waits_where_it_is_said() {
        const FILES: u64 = 200;
        let (host, device) = (Identity::new().unwrap(), Identity::new().unwrap());
        let gate = Arc::new(Gate::new(vec![device.fingerprint()]));
        let (at_host, events) = Sides::start(&host, "host", Some(("127.0.0.1:0".parse().unwrap(), gate)), || {}).unwrap();
        let (at, who) = (at_host.listening.unwrap(), host.fingerprint());
        let (tell, told) = channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                let endpoint = transport::client_with(&device, vec![who], &[ALPN], "127.0.0.1:0".parse().unwrap()).unwrap();
                let connection = endpoint.connect(at, transport::CERT_NAME).unwrap().await.unwrap();
                let (mut send, _receive) = connection.open_bi().await.unwrap();
                let mut all = MAGIC.to_vec();
                let mut say = |said: Side| {
                    let bytes = crate::to_bytes(&said).unwrap();
                    all.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                    all.extend_from_slice(&bytes);
                };
                say(Side::Hello { name: "deck".into(), host: false });
                for n in 0..FILES {
                    say(Side::Sync(ConfigSync::File { path: "a".into(), modified_ms: n, bytes: Some(vec![7; 512 << 10]) }));
                }
                send.write_all(&all).await.unwrap();
                tell.send(()).unwrap();
                let _ = connection.closed().await;
            });
        });
        assert!(matches!(next(&events), Event::Linked { .. }));
        assert!(told.recv_timeout(Duration::from_secs(4)).is_err(), "all of it was taken, with nobody to deal with any");
        for n in 0..FILES {
            let Event::Said { said: Side::Sync(ConfigSync::File { modified_ms, .. }), .. } = next(&events) else { panic!("{n} was lost") };
            assert_eq!(modified_ms, n);
        }
        told.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    /// **A host dialled at another address is let go of where it was** (hunt 27): its address changed on
    /// the list, or it was paired again by another of its names. The task that read the old link was ended
    /// and the link itself was not: neither end was told, this one said things on it that nobody wrote, and
    /// the host's end of it stayed up -- answered, and never read -- until this program stopped.
    #[test]
    fn a_host_dialled_at_another_address_is_let_go_of_where_it_was() {
        let (host, device) = (Identity::new().unwrap(), Identity::new().unwrap());
        let gate = Arc::new(Gate::new(vec![device.fingerprint()]));
        // The host listens where this machine takes "localhost" to: ::1 on a Mac, 127.0.0.1 on most
        // Linux. (Only a name's first address is dialled: hunt 27's list.)
        let home = std::net::ToSocketAddrs::to_socket_addrs(&("localhost", 0)).unwrap().next().unwrap();
        let (at_host, host_events) = Sides::start(&host, "host", Some((home, gate)), || {}).unwrap();
        let session = at_host.listening.unwrap().port() - 1;
        let (at_device, device_events) = Sides::start(&device, "deck", None, || {}).unwrap();
        at_device.dial(host.fingerprint(), &SocketAddr::new(home.ip(), session).to_string());
        let (Event::Linked { link: here, .. }, Event::Linked { link: there, .. }) = (next(&device_events), next(&host_events)) else { panic!("not linked") };
        // The same machine by another name.
        at_device.dial(host.fingerprint(), &format!("localhost:{session}"));
        assert!(matches!(next(&device_events), Event::Unlinked { link } if link == here), "the device was not told that the old link ended");
        assert!(matches!(next(&device_events), Event::Linked { .. }));
        let mut ended = false;
        for _ in 0..2 {
            match next(&host_events) {
                Event::Unlinked { link } if link == there => ended = true,
                Event::Linked { .. } => {}
                other => panic!("{other:?}"),
            }
        }
        assert!(ended, "the host was not told that the old link ended");
    }

    /// **A host that does not let this machine in is asked less and less often**, as one that does not
    /// answer is (hunt 27). In TLS 1.3 a caller's handshake is done before it is looked at, so the refusal
    /// came after the link was made: taken for a link that had been up, it was dialled again two seconds
    /// later, for as long as the machine was on the list -- a handshake every two seconds, for good.
    #[test]
    fn a_host_that_does_not_let_this_machine_in_is_asked_less_and_less_often() {
        let (host, device) = (Identity::new().unwrap(), Identity::new().unwrap());
        let (asked, asks) = channel();
        let (at, listens) = channel();
        let who = host.fingerprint();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                let nobody = Trust::Gate(Arc::new(Gate::new(Vec::new())));
                let endpoint = transport::server_with("127.0.0.1:0".parse().unwrap(), &host, nobody, &[ALPN], true).unwrap();
                at.send(endpoint.local_addr().unwrap().port()).unwrap();
                while let Some(incoming) = endpoint.accept().await {
                    let _ = asked.send(());
                    let _ = incoming.await;
                }
            });
        });
        let (at_device, events) = Sides::start(&device, "deck", None, || {}).unwrap();
        at_device.dial(who, &format!("127.0.0.1:{}", listens.recv().unwrap() - 1));
        std::thread::sleep(Duration::from_millis(7000));
        let times = asks.try_iter().count();
        assert!((1..=2).contains(&times), "asked {times} times in seven seconds");
        assert!(events.try_recv().is_err(), "it was never linked");
    }
}
