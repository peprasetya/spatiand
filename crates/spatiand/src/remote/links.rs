//! **A host's link and its way back**, on the device -- the same file on the Deck, the Beam Pro and
//! the Mac.
//!
//! The owner, 2026-12-22, of the options for the sign-ins a host kept at home: "okay opt 2 and 4".
//!
//! * **Its way back** (2): a link whose sign-in comes back to `http://localhost:PORT` on the host
//!   arrives with those ports (`HostMessage::OpenLink`'s `back`). For ten minutes this device
//!   listens on its own loopback at each, and carries every connection made there to the host
//!   over a two-way stream of the session's link ([`Ways`], `spatiand_stream::way_back`): the
//!   sign-in runs in SpatiMesh here, and the application there still gets its answer. A port in
//!   use here, and the link is opened on the host instead.
//! * **A row to open it on its computer instead** (4): for fifteen minutes after an application
//!   of a host's last sent a link, and until it is used, its windows' `⋯` menu has a row for it
//!   ([`row_offered`], [`row_pressed`]): `LinkHere` is said and the host opens the link in its own
//!   browser, as before. For a sign-in that cannot end here -- one whose page goes on to an
//!   address of the application's own (`claude://...`).
//!
//! What crosses is a sign-in: nothing of it is written into a log.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use spatiand_stream::way_back::{self, CONNECTIONS_PER_LINK, LINKS_AT_ONCE, LOWEST_PORT, MOST_PORTS, OPEN_FOR};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

/// How long a window's menu offers to open its application's last link on its computer.
pub const ROW_FOR: Duration = Duration::from_secs(15 * 60);

/// Why a link's ways back could not be opened here.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// This port of the device's loopback is in use, or could not be listened at.
    InUse(u16),
    /// Already [`LINKS_AT_ONCE`] links' ways back are open.
    Busy,
    /// Not what a host asks for by its own rule: a port below [`LOWEST_PORT`], where the system's
    /// own services are, or more of them than [`MOST_PORTS`].
    Ports,
}

/// **The ways back of one session's links**, asked for one link after the other, as they came, in a task of
/// their own: a port can take a moment to [answer](ANSWERS_WITHIN), and nothing else of the session is to wait
/// for that -- not its pictures and keys, nor a host's word that it is being stopped, for which a host gives
/// a session one second.
pub struct Ways {
    asks: UnboundedSender<Ask>,
    answers: UnboundedReceiver<Result<(), Refused>>,
    task: tokio::task::JoinHandle<()>,
}

enum Ask {
    Listen(u32, Vec<u16>),
    Close(u32),
}

impl Ways {
    pub fn new(connection: quinn::Connection) -> Self {
        let (asks, mut asked) = unbounded_channel();
        let (answer, answers) = unbounded_channel();
        let task = tokio::spawn(async move {
            let mut listening = Listening::default();
            while let Some(ask) = asked.recv().await {
                let listened = match ask {
                    Ask::Listen(id, ports) if ports.is_empty() => {
                        // (Whatever another link of that number had.)
                        listening.close(id);
                        Ok(())
                    }
                    Ask::Listen(id, ports) => listening.listen(id, &ports, &connection).await,
                    Ask::Close(id) => {
                        listening.close(id);
                        continue;
                    }
                };
                let _ = answer.send(listened);
            }
        });
        Ways { asks, answers, task }
    }

    /// Listen for link `id`'s way back at `ports`, if it has any: [`Self::listened`] says how that went.
    pub fn listen(&self, id: u32, ports: Vec<u16>) {
        let _ = self.asks.send(Ask::Listen(id, ports));
    }

    /// Link `id` is opened on the host instead: what is listening for it is let go of.
    pub fn close(&self, id: u32) {
        let _ = self.asks.send(Ask::Close(id));
    }

    /// Whether the ways back could be had of the link asked for longest ago: one answer for each, in order.
    pub async fn listened(&mut self) -> Result<(), Refused> {
        match self.answers.recv().await {
            Some(listened) => listened,
            None => std::future::pending().await,
        }
    }
}

impl Drop for Ways {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The ways back being listened for on one connection to a host, by the link they are for. Let
/// go of -- every listener closed -- when a link is opened on the host instead, when its time is
/// up, and when the connection ends and this goes with it.
#[derive(Default)]
struct Listening {
    links: std::collections::HashMap<u32, Vec<Way>>,
}

/// What is listening at one port of a link's, on one of this device's loopbacks.
struct Way {
    port: u16,
    /// The task's own, and closed with it.
    listener: Weak<Listener>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        for way in self.links.drain().flat_map(|(_, ways)| ways) {
            way.task.abort();
        }
    }
}

impl Listening {
    /// **Listen for link `id`'s way back** at each of `ports` on this device's loopback --
    /// 127.0.0.1, which must be had, and `::1`, which must too unless this device has no IPv6
    /// loopback -- for [`OPEN_FOR`]; every connection taken there is carried to the same port of
    /// the host's over `connection`. Nothing is listened at if any port cannot be, and nothing for
    /// a host that asks for what its own rule does not let it ask for: this end holds it to that.
    async fn listen(&mut self, id: u32, ports: &[u16], connection: &quinn::Connection) -> Result<(), Refused> {
        if ports.len() > MOST_PORTS || ports.iter().any(|port| *port < LOWEST_PORT) {
            return Err(Refused::Ports);
        }
        self.links.retain(|_, ways| ways.iter().any(|way| !way.task.is_finished()));
        let (ours, others): (Vec<u16>, Vec<u16>) = ports.iter().partition(|port| self.links.values().flatten().any(|way| way.port == **port));
        let mut listeners = Vec::new();
        for port in others {
            both(port, &mut listeners).await?;
        }
        // **A sign-in begun again** comes back to the same port as the one before it, still
        // listened for: it takes that one's listeners over -- both are carried to the same port
        // there -- now that no other port of the newer one's is in use here, which would keep it on
        // the host. Closed and listened at anew, the port could be found in use for a moment.
        // So does **one that its host numbers as it numbered another**: that number is this link's from
        // here, and what the other one has at more ports than these is let go of. Nothing could be told
        // of it any more.
        let older: Vec<u32> = self.links.iter().filter(|(link, ways)| **link == id || ways.iter().any(|way| ports.contains(&way.port))).map(|(link, _)| *link).collect();
        let older: Vec<Way> = older.iter().filter_map(|id| self.links.remove(id)).flatten().collect();
        let taken: Vec<(u16, Option<Vec<_>>)> =
            ours.into_iter().map(|port| (port, older.iter().filter(|way| way.port == port).map(|way| way.listener.upgrade()).collect())).collect();
        for way in older {
            way.task.abort();
            let _ = way.task.await;
        }
        if self.links.len() >= LINKS_AT_ONCE {
            return Err(Refused::Busy);
        }
        for (port, taken) in taken {
            match taken {
                Some(taken) => listeners.extend(taken.into_iter().map(|listener| (listener, port))),
                // Its time was up just now.
                None => both(port, &mut listeners).await?,
            }
        }
        let until = tokio::time::Instant::now() + OPEN_FOR;
        let open = Arc::new(AtomicUsize::new(0));
        let ways = listeners.into_iter().map(|(listener, port)| Way {
            port,
            listener: Arc::downgrade(&listener),
            task: tokio::spawn(take(listener, port, connection.clone(), open.clone(), until)),
        });
        self.links.insert(id, ways.collect());
        Ok(())
    }

    fn close(&mut self, id: u32) {
        for way in self.links.remove(&id).into_iter().flatten() {
            way.task.abort();
        }
    }
}

/// Listen at `port` of both this device's loopbacks, if nothing on this device is there already.
///
/// **In use on every system alike.** Linux lets nobody listen at 127.0.0.1 beside a program that
/// listens at that port on all addresses. A Mac does, and every connection made to `localhost` there
/// would then go to the host, for ten minutes, and not to that program. So a port that could be
/// listened at is let go of again and [asked](answered), and one that answers is somebody's. Asked
/// only then: where the system itself says that it is in use, nobody is connected to -- a program
/// waiting there for a sign-in of this device's own would take that for its answer.
async fn both(port: u16, listeners: &mut Vec<(Arc<Listener>, u16)>) -> Result<(), Refused> {
    drop(loopbacks(port).await?);
    if answered(port).await {
        return Err(Refused::InUse(port));
    }
    listeners.extend(loopbacks(port).await?.into_iter().map(|listener| (Arc::new(listener), port)));
    Ok(())
}

/// A listener that is **gone when it is let go of**. Closed, it would not be yet, where a program is
/// being started just then: until it runs, that has a copy of every socket open here. [`both`] took
/// a port of nobody's for somebody's then, and the link was opened on the host for it.
struct Listener(tokio::net::TcpListener);

impl Listener {
    async fn at(address: std::net::IpAddr, port: u16) -> std::io::Result<Self> {
        tokio::net::TcpListener::bind((address, port)).await.map(Self)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // Ends it for every process that has it. (Not on a Mac, which refuses this for a listener:
        // what that leaves, and what would cure it, is in docs/remote.md.)
        unsafe { libc::shutdown(std::os::fd::AsRawFd::as_raw_fd(&self.0), libc::SHUT_RDWR) };
    }
}

/// A listener at `port` of each of this device's loopbacks.
async fn loopbacks(port: u16) -> Result<Vec<Listener>, Refused> {
    let mut at = vec![Listener::at(std::net::Ipv4Addr::LOCALHOST.into(), port).await.map_err(|_| Refused::InUse(port))?];
    match Listener::at(std::net::Ipv6Addr::LOCALHOST.into(), port).await {
        Ok(v6) => at.push(v6),
        // No IPv6 loopback on this device: what a browser here asks for, it asks of 127.0.0.1.
        Err(e) if matches!(e.kind(), std::io::ErrorKind::AddrNotAvailable | std::io::ErrorKind::Unsupported) => {}
        Err(e) if e.raw_os_error() == Some(libc::EAFNOSUPPORT) => {}
        Err(_) => return Err(Refused::InUse(port)),
    }
    Ok(at)
}

/// How long a port of this device's loopback is given to answer or to refuse. The system does either for
/// it, whatever the program there is doing, and as a rule at once; nothing more is waited for then. On a
/// machine that has too much to do it can be late, and a refusal that was not waited for would keep the link
/// on the host. So it has as long as to be asked once more: a connection that hears nothing is tried again
/// by the system after a second (RFC 6298). Only a port that says nothing at all takes all of it.
const ANSWERS_WITHIN: Duration = Duration::from_secs(2);

/// Whether anything answers at `port` of either of this device's loopbacks: takes a connection in,
/// or resets it, or says nothing at all, as a program does that has as many waiting as it lets wait.
/// Where nobody is, the connection is refused. (Once in some tens of thousands such a connection is
/// given that very port to come from and is answered by itself: that sign-in runs on the host.)
async fn answered(port: u16) -> bool {
    async fn at(address: std::net::IpAddr, port: u16) -> bool {
        match tokio::time::timeout(ANSWERS_WITHIN, tokio::net::TcpStream::connect((address, port))).await {
            Ok(Ok(_)) | Err(_) => true,
            Ok(Err(e)) => e.kind() == std::io::ErrorKind::ConnectionReset,
        }
    }
    let (v4, v6) = tokio::join!(at(std::net::Ipv4Addr::LOCALHOST.into(), port), at(std::net::Ipv6Addr::LOCALHOST.into(), port));
    v4 || v6
}

/// Take connections at one port until `until`, and carry each to the host: a stream of its own,
/// [`CONNECTIONS_PER_LINK`] at once for the link at most.
async fn take(listener: Arc<Listener>, port: u16, connection: quinn::Connection, open: Arc<AtomicUsize>, until: tokio::time::Instant) {
    loop {
        let accepted = tokio::select! {
            accepted = listener.0.accept() => accepted,
            _ = tokio::time::sleep_until(until) => return,
            _ = connection.closed() => return,
        };
        let Ok((tcp, _)) = accepted else {
            // (Out of descriptors, say: not tried again at once, for as long as it lasts.)
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        if open.fetch_add(1, Ordering::Relaxed) >= CONNECTIONS_PER_LINK {
            open.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let connection = connection.clone();
        let open = open.clone();
        tokio::spawn(async move {
            let carried = async {
                let (mut send, recv) = connection.open_bi().await.map_err(std::io::Error::other)?;
                send.write_all(&way_back::header(port)).await.map_err(std::io::Error::other)?;
                way_back::carry(send, recv, tcp).await
            }
            .await;
            if let Err(e) = carried {
                log::debug!("remote: a way back to port {port} ended: {e}");
            }
            open.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

// --- the row in a window's menu ---

/// A link an application of a host's sent last, for the row in its windows' menu.
struct Recent {
    /// The host, by what it was added as: whose thread is told.
    host: String,
    /// What it calls itself, for the card.
    name: String,
    /// The application's id in the room (`remote::app_id`).
    app_id: String,
    id: u32,
    at: Instant,
}

static RECENT: Mutex<Vec<Recent>> = Mutex::new(Vec::new());

fn recent() -> std::sync::MutexGuard<'static, Vec<Recent>> {
    RECENT.lock().unwrap_or_else(|e| e.into_inner())
}

/// A link of the application `app_id`'s, numbered `id` by `host`, crossed: its windows' menu has
/// the row from now, for the newest link of the application's.
pub(crate) fn crossed(host: &str, name: &str, app_id: &str, id: u32) {
    let mut all = recent();
    all.retain(|r| r.at.elapsed() < ROW_FOR && !(r.host == host && r.app_id == app_id));
    all.push(Recent { host: host.to_string(), name: name.to_string(), app_id: app_id.to_string(), id, at: Instant::now() });
}

/// Whether a window of the application `app_id` has the row now.
pub fn row_offered(app_id: &str) -> bool {
    recent().iter().any(|r| r.app_id == app_id && r.at.elapsed() < ROW_FOR)
}

/// **The row pressed** on a window of the application `app_id`: its host is told to open the link
/// there instead (`LinkHere`), the row goes, and the card says where the link is. `false` if there
/// was no such link, or nobody to tell.
pub fn row_pressed(app_id: &str) -> bool {
    let found = {
        let mut all = recent();
        let at = all.iter().position(|r| r.app_id == app_id && r.at.elapsed() < ROW_FOR);
        at.map(|at| all.remove(at))
    };
    let Some(link) = found else { return false };
    if !super::menu::tell_host(&link.host, super::Command::LinkHere(link.id)) {
        log::warn!("remote {}: asked to open its link there, and it is not connected", link.host);
        return false;
    }
    log::info!("remote {}: its link is opened there instead, as the buddy asked", link.host);
    super::room_word(format!("The link opens on {}\nIn its own browser, as it did before", link.name));
    true
}

/// The host opens link `id` itself now (this device could not): the row for it goes.
pub(crate) fn forget(host: &str, id: u32) {
    recent().retain(|r| !(r.host == host && r.id == id));
}

/// The host's session has ended: its links' rows go, as nobody is there to open them.
pub(crate) fn host_gone(host: &str) {
    recent().retain(|r| r.host != host);
}

/// What the card says of a link a host opened itself, because this device could not.
pub(crate) fn kept_there(name: &str, why: &str) -> String {
    format!("{name} opened the link itself\n{why}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_row_is_for_its_applications_newest_link_and_goes_when_used() {
        // A host of this test's own, so that no other test's rows are seen.
        let host = "row-test-host";
        let app = "remote.row-test-host.claude";
        assert!(!row_offered(app));
        crossed(host, "rowtest", app, 4);
        crossed(host, "rowtest", app, 5);
        assert!(row_offered(app));
        assert!(!row_offered("remote.row-test-host.other"), "another application's windows have none");
        assert_eq!(recent().iter().filter(|r| r.app_id == app).map(|r| r.id).collect::<Vec<_>>(), [5], "the newest link only");
        // The device opened it there itself: the row goes.
        forget(host, 5);
        assert!(!row_offered(app));
        crossed(host, "rowtest", app, 6);
        host_gone(host);
        assert!(!row_offered(app), "the session went");
    }

    /// A host's own fault, or its wish: two links of one number.
    #[test]
    fn a_link_numbered_as_another_is_has_what_that_had_and_the_rest_is_let_go_of() {
        let _alone = alone();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let [first, both, last] = [(); 3].map(|()| OwnPort::new());
            let (connection, _endpoints) = loopback_connection().await;
            let mut listening = Listening::default();
            assert_eq!(listening.listen(7, &[first.port, both.port], &connection).await, Ok(()));
            let kept = |listening: &Listening| -> Vec<Weak<Listener>> { listening.links[&7].iter().filter(|way| way.port == both.port).map(|way| way.listener.clone()).collect() };
            let before = kept(&listening);
            assert_eq!(listening.listen(7, &[both.port, last.port], &connection).await, Ok(()));
            assert!(Listener::at(V4, first.port).await.is_ok(), "the first one's own port is let go of");
            let after = kept(&listening);
            assert!(!before.is_empty() && before.iter().zip(&after).all(|(before, after)| before.ptr_eq(after)), "the one of both is taken over");
            // With no port in common either: more of them than there may be of links, and one is left.
            for port in [first.port, last.port].into_iter().cycle().take(LINKS_AT_ONCE + 1) {
                assert_eq!(listening.listen(7, &[port], &connection).await, Ok(()));
                for other in [first.port, both.port, last.port].into_iter().filter(|other| *other != port) {
                    assert!(Listener::at(V4, other).await.is_ok(), "what the one before had is let go of");
                }
            }
            assert_eq!(listening.links.len(), 1);
            // And closed, nothing of any of them is listened at.
            listening.close(7);
            tokio::time::sleep(Duration::from_millis(20)).await;
            for port in [first.port, both.port, last.port] {
                assert!(Listener::at(V4, port).await.is_ok(), "nobody listens at {port}");
            }
        });
    }

    #[test]
    fn a_port_in_use_here_keeps_the_ways_back_closed() {
        let _alone = alone();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            // What is listening already, as another program on the device would be.
            let own = OwnPort::new();
            let port = own.port;
            let held = Listener::at(V4, port).await.unwrap();
            let (connection, _endpoints) = loopback_connection().await;
            let mut listening = Listening::default();
            assert_eq!(listening.listen(1, &[port], &connection).await, Err(Refused::InUse(port)));
            // And whoever has it is not disturbed: to a program that waits there for one answer, of
            // a sign-in of this device's own, a connection made to find out would be that answer.
            assert!(tokio::time::timeout(Duration::from_millis(50), held.0.accept()).await.is_err(), "nobody connected to it");
            drop(held);
            assert_eq!(listening.listen(1, &[port], &connection).await, Ok(()));
            assert!(tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await.is_ok(), "listened at");
            // A sign-in begun again, to the same port: it has the listener of the one before, which
            // was never closed.
            let before: Vec<Weak<Listener>> = listening.links[&1].iter().map(|way| way.listener.clone()).collect();
            assert_eq!(listening.listen(2, &[port], &connection).await, Ok(()));
            assert_eq!(listening.links.keys().copied().collect::<Vec<_>>(), [2]);
            assert!(before.iter().zip(&listening.links[&2]).all(|(before, way)| before.ptr_eq(&way.listener)), "taken over");
            assert!(tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await.is_ok(), "listened at");
            listening.close(2);
            // Closed: the port is free again.
            listening.close(1);
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert!(Listener::at(V4, port).await.is_ok(), "let go of");
            // A few links' ways back at once, and no more.
            let more: Vec<OwnPort> = (0..LINKS_AT_ONCE).map(|_| OwnPort::new()).collect();
            for (id, own) in (10..).zip(&more) {
                assert_eq!(listening.listen(id, &[own.port], &connection).await, Ok(()));
            }
            assert_eq!(listening.listen(99, &[port], &connection).await, Err(Refused::Busy));
            drop(listening);
            tokio::time::sleep(Duration::from_millis(20)).await;
            for own in more {
                assert!(Listener::at(V4, own.port).await.is_ok(), "gone with the connection");
            }
        });
    }

    #[test]
    fn a_sign_in_begun_again_has_its_port_while_programs_are_started() {
        let _alone = alone();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let own = OwnPort::new();
            let (connection, _endpoints) = loopback_connection().await;
            let mut listening = Listening::default();
            assert_eq!(listening.listen(0, &[own.port], &connection).await, Ok(()));
            let _starting = Starting::programs();
            let mut refused = Vec::new();
            for id in 1..=300 {
                refused.extend(listening.listen(id, &[own.port], &connection).await.err());
            }
            assert!(refused.is_empty(), "{} of 300: {:?}", refused.len(), refused[0]);
        });
    }

    #[cfg(not(target_os = "macos"))] // (See `Listener`.)
    #[test]
    fn a_port_of_nobodys_is_had_while_programs_are_started() {
        let _alone = alone();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let own = OwnPort::new();
            let _starting = Starting::programs();
            let mut refused = Vec::new();
            for _ in 0..300 {
                refused.extend(both(own.port, &mut Vec::new()).await.err());
            }
            assert!(refused.is_empty(), "{} of 300: {:?}", refused.len(), refused[0]);
        });
    }

    /// A listener that is full says nothing to one more, and this one is closed while that is still waiting. So
    /// what it hears is a refusal, a second after it asked: the system's own, as late as a machine with too
    /// much to do might give it.
    ///
    /// That is Linux. A Mac's full listener resets one more at once (seen on macOS 27), which is somebody's
    /// answer and no silence: there this shows that the port is somebody's while it listens and nobody's
    /// after, and a refusal that comes late is not shown. (To show it there, the system's packet filter would
    /// have to drop what goes to the port for a while, which takes root.)
    #[test]
    fn a_port_that_is_refused_late_is_nobodys() {
        let _alone = alone();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let full = full().await;
            let port = full.0.local_addr().unwrap().port();
            if full.2 {
                assert!(answered(port).await, "it resets one more: somebody is there");
                drop(full);
                assert!(!answered(port).await, "nobody is there any more");
                println!("a full listener resets one more here: no refusal can be made to come late this way");
                return;
            }
            let closed = async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                drop(full);
            };
            let began = Instant::now();
            let (somebody, ()) = tokio::join!(answered(port), closed);
            println!("it was known after {:?}", began.elapsed());
            assert!(!somebody, "nobody is there any more");
        });
    }

    /// It says how late a refusal comes on this machine, which is to be asked with the priority of the
    /// background too: `taskpolicy -b` on a Mac, `nice` elsewhere.
    #[test]
    fn a_port_of_nobodys_is_not_taken_for_somebodys() {
        let _alone = alone();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let mut took = Vec::new();
            for _ in 0..50 {
                let own = OwnPort::new();
                let began = Instant::now();
                let somebody = answered(own.port).await;
                took.push((began.elapsed(), somebody));
            }
            took.sort();
            println!("a refusal took {:?} at the least, {:?} in the middle and {:?} at the most", took[0].0, took[25].0, took[49].0);
            let wrong: Vec<_> = took.iter().filter(|(_, somebody)| *somebody).collect();
            assert!(wrong.is_empty(), "{} of 50 were taken for somebody's: {wrong:?}", wrong.len());
        });
    }

    /// A program that listens on all this device's addresses is what `localhost` is there, and stays
    /// it. Linux lets nobody listen at 127.0.0.1 beside one, and so refuses this `listen` whether or
    /// not anything is asked; a Mac does, and there it is only refused because the port was asked and
    /// answered. That question is what is shown here by itself, for each way a program can listen.
    #[test]
    fn a_port_that_something_here_answers_at_is_in_use_on_every_system() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
        let _alone = alone();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let (connection, _endpoints) = loopback_connection().await;
            let mut listening = Listening::default();
            let ways: [IpAddr; 4] = [Ipv4Addr::UNSPECIFIED.into(), Ipv6Addr::UNSPECIFIED.into(), Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()];
            for address in ways {
                let own = OwnPort::new();
                let port = own.port;
                let held = match Listener::at(address, port).await {
                    Ok(held) => held,
                    Err(e) if address.is_ipv6() && e.kind() != std::io::ErrorKind::AddrInUse => continue, // no IPv6 where this is run
                    Err(e) => panic!("{address}: {e}"),
                };
                assert!(answered(port).await, "{address}");
                assert_eq!(listening.listen(1, &[port], &connection).await, Err(Refused::InUse(port)), "{address}");
                drop(held);
                assert!(!answered(port).await, "{address}, gone");
                assert_eq!(listening.listen(1, &[port], &connection).await, Ok(()), "{address}, gone");
                listening.close(1);
            }
            // One that listens and takes nobody in just now is there.
            let (full, _waiting, _resets) = full().await;
            assert!(answered(full.local_addr().unwrap().port()).await, "full: what one more gets there is above");
            // Nor is one that resets every connection as it takes it in taken for nobody.
            const ASKED: usize = 2000;
            let (said, resets) = std::sync::mpsc::channel();
            let (asking, mut asked) = tokio::sync::oneshot::channel::<()>();
            let resetting = std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                runtime.block_on(async {
                    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
                    said.send(listener.local_addr().unwrap().port()).unwrap();
                    // (Not so many times: one that found too many waiting never gets here.)
                    loop {
                        tokio::select! {
                            one = listener.accept() => drop(one.unwrap().0.set_zero_linger()),
                            _ = &mut asked => return,
                        }
                    }
                });
            });
            let port = resets.recv().unwrap();
            let mut taken = 0;
            for _ in 0..ASKED {
                taken += usize::from(answered(port).await);
            }
            drop(asking);
            resetting.join().unwrap();
            assert_eq!(taken, ASKED, "reset at once");
        });
    }

    #[test]
    fn a_host_is_held_to_its_own_rule_for_the_ports_of_a_way_back() {
        let _alone = alone();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let own = [OwnPort::new(), OwnPort::new(), OwnPort::new()];
            let ports = own.each_ref().map(|own| own.port);
            let (connection, _endpoints) = loopback_connection().await;
            let mut listening = Listening::default();
            assert_eq!(listening.listen(1, &ports[..1], &connection).await, Ok(()));
            // A port of the system's, none at all, and one more than a host ever names -- the first
            // of them an older sign-in's, whose way back stays as it is.
            for asked in [&[443][..], &[LOWEST_PORT - 1], &[0], &[ports[1], 80], &ports] {
                assert_eq!(listening.listen(2, asked, &connection).await, Err(Refused::Ports), "{asked:?}");
                assert_eq!(listening.links.keys().copied().collect::<Vec<_>>(), [1], "{asked:?}");
            }
            assert!(Listener::at(V4, ports[1]).await.is_ok(), "not listened at");
            assert!(tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, ports[0])).await.is_ok(), "the older one's");
            // As many as it names, as before.
            assert_eq!(listening.listen(2, &ports[1..], &connection).await, Ok(()));
        });
    }

    #[test]
    fn an_older_sign_ins_way_back_stays_where_the_newer_ones_cannot_be_had() {
        let _alone = alone();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let own = [OwnPort::new(), OwnPort::new()];
            let [shared, in_use] = own.each_ref().map(|own| own.port);
            let _held = Listener::at(V4, in_use).await.unwrap();
            let (connection, _endpoints) = loopback_connection().await;
            let mut listening = Listening::default();
            assert_eq!(listening.listen(1, &[shared], &connection).await, Ok(()));
            // One that comes back to the same port and to one in use here is opened on the host: the
            // first is still open on the device, and still comes back.
            assert_eq!(listening.listen(2, &[shared, in_use], &connection).await, Err(Refused::InUse(in_use)));
            assert!(tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, shared)).await.is_ok(), "the older one's way back");
            assert_eq!(listening.links.keys().copied().collect::<Vec<_>>(), [1]);
        });
    }

    const V4: std::net::IpAddr = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    /// One of these tests at a time. Where a listener cannot be ended for every process ([`Listener`]), one that
    /// a test lets go of is there for a moment longer while another starts programs, and is then found by it.
    fn alone() -> std::sync::MutexGuard<'static, ()> {
        static ALONE: Mutex<()> = Mutex::new(());
        ALONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// **A port of the loopbacks that is a test's own** while it has this, whoever else asks for
    /// one: bound and not listened at, it is given to nobody, not to another test nor to a
    /// connection for its own end, and one made to it is refused. What is to listen there still can,
    /// as all of them say `SO_REUSEADDR`.
    struct OwnPort {
        port: u16,
        _bound: Vec<tokio::net::TcpSocket>,
    }

    impl OwnPort {
        fn new() -> Self {
            loop {
                let bound = |socket: std::io::Result<tokio::net::TcpSocket>, at: std::net::SocketAddr| {
                    let socket = socket?;
                    socket.set_reuseaddr(true)?;
                    socket.bind(at)?;
                    std::io::Result::Ok(socket)
                };
                let v4 = bound(tokio::net::TcpSocket::new_v4(), (V4, 0).into()).unwrap();
                let port = v4.local_addr().unwrap().port();
                let v6 = bound(tokio::net::TcpSocket::new_v6(), (std::net::Ipv6Addr::LOCALHOST, port).into());
                match v6 {
                    Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
                    // (A Mac lets no two have one address, and does not answer at one that is only
                    // bound: there the port is let go of again.)
                    _ if cfg!(target_os = "macos") => return Self { port, _bound: Vec::new() },
                    v6 => return Self { port, _bound: std::iter::once(v4).chain(v6.ok()).collect() },
                }
            }
        }
    }

    /// A listener that has as many waiting as it lets wait, those, and whether one more is reset there. It says
    /// what one more gets: on Linux nothing at all, on a Mac a reset.
    async fn full() -> (tokio::net::TcpListener, Vec<tokio::net::TcpStream>, bool) {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind((V4, 0).into()).unwrap();
        // (One, and not none: asked for none, a Mac had more than 64 waiting.)
        let listener = socket.listen(1).unwrap();
        let address = listener.local_addr().unwrap();
        let mut waiting = Vec::new();
        loop {
            match tokio::time::timeout(Duration::from_millis(200), tokio::net::TcpStream::connect(address)).await {
                Ok(Ok(one)) => waiting.push(one),
                one_more => {
                    println!("a listener that has {} waiting, and what one more gets there: {one_more:?}", waiting.len());
                    let resets = matches!(&one_more, Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionReset);
                    return (listener, waiting, resets);
                }
            }
            assert!(waiting.len() < 1_000, "it goes on taking them in");
        }
    }

    /// Programs started one after the other for as long as a test has this. Each has a copy of every
    /// socket open here, from its start until it runs.
    struct Starting(Arc<std::sync::atomic::AtomicBool>);

    impl Starting {
        fn programs() -> Self {
            let enough = Self(Arc::default());
            let until = enough.0.clone();
            std::thread::spawn(move || {
                while !until.load(Ordering::Relaxed) {
                    let _ = std::process::Command::new("true").status();
                }
            });
            enough
        }
    }

    impl Drop for Starting {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    /// A QUIC connection over the loopback, to have one to listen for.
    async fn loopback_connection() -> (quinn::Connection, (quinn::Endpoint, quinn::Endpoint)) {
        let host = spatiand_stream::Identity::new().unwrap();
        let device = spatiand_stream::Identity::new().unwrap();
        let server = spatiand_stream::transport::server("127.0.0.1:0".parse().unwrap(), &host, spatiand_stream::Trust::Paired(vec![device.fingerprint()])).unwrap();
        let address = server.local_addr().unwrap();
        let accepting = server.clone();
        tokio::spawn(async move {
            if let Some(incoming) = accepting.accept().await {
                if let Ok(connection) = incoming.await {
                    connection.closed().await;
                }
            }
        });
        let client = spatiand_stream::transport::client(&device, host.fingerprint()).unwrap();
        let connection = client.connect(address, "spatiand").unwrap().await.unwrap();
        (connection, (server, client))
    }
}
