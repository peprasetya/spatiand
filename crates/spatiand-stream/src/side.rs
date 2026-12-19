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
    Said { link: u64, said: Side },
    Unlinked { link: u64 },
}

enum Ask {
    Say(u64, Side),
    Dial(Fingerprint, String),
    Forget(Fingerprint),
    Close,
}

/// The side links of this machine.
pub struct Sides {
    asks: UnboundedSender<Ask>,
    /// Where it listens, when it does.
    pub listening: Option<SocketAddr>,
}

type Links = Arc<Mutex<HashMap<u64, UnboundedSender<Side>>>>;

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
}

impl Shared {
    fn happened(&self, event: Event) {
        let _ = self.events.send(event);
        (self.wake)();
    }
}

impl Sides {
    /// Begin, on a thread of its own, as the machine called `name`. With `listen`, links are taken there from whoever `gate`
    /// admits (a host); without, links are only dialled (a device). What happens comes on the
    /// receiver, and `wake` is called after each.
    pub fn start(identity: &Identity, name: &str, listen: Option<(SocketAddr, Arc<Gate>)>, wake: impl Fn() + Send + Sync + 'static) -> Result<(Sides, Receiver<Event>), String> {
        let (events, happened) = channel();
        let (asks, asked) = unbounded_channel();
        let shared = Shared { identity: identity.clone(), hello: Side::Hello { name: name.to_string(), host: listen.is_some() }, events, wake: Arc::new(wake), links: Links::default(), dialled: Default::default(), all: Default::default(), serial: Default::default() };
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
}

async fn run(mut asked: UnboundedReceiver<Ask>, shared: Shared) {
    let mut dialling: HashMap<Fingerprint, (String, tokio::task::JoinHandle<()>)> = HashMap::new();
    while let Some(ask) = asked.recv().await {
        match ask {
            Ask::Say(link, what) => {
                if let Some(to) = shared.links.lock().unwrap().get(&link) {
                    let _ = to.send(what);
                }
            }
            Ask::Dial(who, address) => {
                if dialling.get(&who).is_some_and(|(at, task)| *at == address && !task.is_finished()) {
                    continue;
                }
                if let Some((_, old)) = dialling.remove(&who) {
                    old.abort();
                }
                let task = tokio::spawn(keep_dialling(who, address.clone(), shared.clone()));
                dialling.insert(who, (address, task));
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
                // Its task is gone, and cannot say so itself.
                if let Some((link, connection)) = shared.dialled.lock().unwrap().remove(&who) {
                    connection.close(0u32.into(), b"");
                    if shared.links.lock().unwrap().remove(&link).is_some() {
                        shared.happened(Event::Unlinked { link });
                    }
                }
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
    attend(link, connection, who, true, send, receive, shared).await;
    shared.dialled.lock().unwrap().remove(&who);
    endpoint.close(0u32.into(), b"");
    Ok(())
}

async fn doorway(endpoint: quinn::Endpoint, shared: Shared) {
    while let Some(incoming) = endpoint.accept().await {
        let shared = shared.clone();
        tokio::spawn(async move {
            let Ok(connection) = incoming.await else { return };
            let Some(who) = peer_fingerprint(&connection) else {
                connection.close(1u32.into(), b"no identity");
                return;
            };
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

/// One link, for as long as it lasts.
async fn attend(link: u64, connection: quinn::Connection, who: Fingerprint, dialled: bool, mut send: quinn::SendStream, mut receive: quinn::RecvStream, shared: &Shared) {
    let (say, mut to_say) = unbounded_channel::<Side>();
    let _ = say.send(shared.hello.clone());
    shared.all.lock().unwrap().insert(link, connection.clone());
    let mut up = false;
    let writing = async {
        while let Some(what) = to_say.recv().await {
            let Ok(bytes) = crate::to_bytes(&what) else { continue };
            if send.write_all(&(bytes.len() as u32).to_le_bytes()).await.is_err() || send.write_all(&bytes).await.is_err() {
                return;
            }
        }
    };
    let reading = async {
        loop {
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
                    shared.links.lock().unwrap().insert(link, say.clone());
                    shared.happened(Event::Linked { link, who, name, host, dialled });
                }
                Ok(_) if !up => return,
                Ok(said) => shared.happened(Event::Said { link, said }),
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(events: &Receiver<Event>) -> Event {
        events.recv_timeout(Duration::from_secs(10)).expect("nothing happened on the side link")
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
}
