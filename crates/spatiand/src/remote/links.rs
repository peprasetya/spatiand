//! **A host's link and its way back**, on the device -- the same file on the Deck, the Beam Pro and
//! the Mac.
//!
//! The owner, 2026-12-22, of the options for the sign-ins a host kept at home: "okay opt 2 and 4".
//!
//! * **Its way back** (2): a link whose sign-in comes back to `http://localhost:PORT` on the host
//!   arrives with those ports (`HostMessage::OpenLink`'s `back`). For ten minutes this device
//!   listens on its own loopback at each, and carries every connection made there to the host
//!   over a two-way stream of the session's link ([`Listening`], `spatiand_stream::way_back`): the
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
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use spatiand_stream::way_back::{self, CONNECTIONS_PER_LINK, LINKS_AT_ONCE, LOWEST_PORT, MOST_PORTS, OPEN_FOR};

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

/// The ways back being listened for on one connection to a host, by the link they are for. Let
/// go of -- every listener closed -- when a link is opened on the host instead, when its time is
/// up, and when the connection ends and this goes with it.
#[derive(Default)]
pub struct Listening {
    /// By link: its ports, and what is listening at them.
    links: std::collections::HashMap<u32, (Vec<u16>, Vec<tokio::task::JoinHandle<()>>)>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        for (_, (_, tasks)) in self.links.drain() {
            for task in tasks {
                task.abort();
            }
        }
    }
}

impl Listening {
    /// **Listen for link `id`'s way back** at each of `ports` on this device's loopback --
    /// 127.0.0.1, which must be had, and `::1`, which must too unless this device has no IPv6
    /// loopback -- for [`OPEN_FOR`]; every connection taken there is carried to the same port of
    /// the host's over `connection`. Nothing is listened at if any port cannot be, and nothing for
    /// a host that asks for what its own rule does not let it ask for: this end holds it to that.
    pub async fn listen(&mut self, id: u32, ports: &[u16], connection: &quinn::Connection) -> Result<(), Refused> {
        if ports.len() > MOST_PORTS || ports.iter().any(|port| *port < LOWEST_PORT) {
            return Err(Refused::Ports);
        }
        self.links.retain(|_, (_, tasks)| tasks.iter().any(|t| !t.is_finished()));
        let (ours, others): (Vec<u16>, Vec<u16>) = ports.iter().partition(|port| self.links.values().any(|(had, _)| had.contains(port)));
        let mut listeners = Vec::new();
        for port in others {
            both(port, &mut listeners).await?;
        }
        // **A sign-in begun again** comes back to the same port as the one before it, still
        // listened for: that one is let go of first -- both were carried to the same port there --
        // now that no other port of the newer one's is in use here, which would keep it on the host.
        let older: Vec<u32> = self.links.iter().filter(|(_, (had, _))| had.iter().any(|p| ports.contains(p))).map(|(id, _)| *id).collect();
        for old in older {
            if let Some((_, tasks)) = self.links.remove(&old) {
                for task in tasks {
                    task.abort();
                    let _ = task.await;
                }
            }
        }
        if self.links.len() >= LINKS_AT_ONCE {
            return Err(Refused::Busy);
        }
        for port in ours {
            both(port, &mut listeners).await?;
        }
        let until = tokio::time::Instant::now() + OPEN_FOR;
        let open = Arc::new(AtomicUsize::new(0));
        let tasks = listeners
            .into_iter()
            .map(|(listener, port)| tokio::spawn(take(listener, port, connection.clone(), open.clone(), until)))
            .collect();
        self.links.insert(id, (ports.to_vec(), tasks));
        Ok(())
    }

    /// Link `id` is opened on the host instead: what was listening for it is let go of.
    pub fn close(&mut self, id: u32) {
        if let Some((_, tasks)) = self.links.remove(&id) {
            for task in tasks {
                task.abort();
            }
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
async fn both(port: u16, listeners: &mut Vec<(tokio::net::TcpListener, u16)>) -> Result<(), Refused> {
    drop(loopbacks(port).await?);
    if answered(port).await {
        return Err(Refused::InUse(port));
    }
    listeners.extend(loopbacks(port).await?.into_iter().map(|listener| (listener, port)));
    Ok(())
}

/// A listener at `port` of each of this device's loopbacks.
async fn loopbacks(port: u16) -> Result<Vec<tokio::net::TcpListener>, Refused> {
    let mut at = vec![tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await.map_err(|_| Refused::InUse(port))?];
    match tokio::net::TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, port)).await {
        Ok(v6) => at.push(v6),
        // No IPv6 loopback on this device: what a browser here asks for, it asks of 127.0.0.1.
        Err(e) if matches!(e.kind(), std::io::ErrorKind::AddrNotAvailable | std::io::ErrorKind::Unsupported) => {}
        Err(e) if e.raw_os_error() == Some(libc::EAFNOSUPPORT) => {}
        Err(_) => return Err(Refused::InUse(port)),
    }
    Ok(at)
}

/// How long a port of this device's loopback is given to answer: its system answers for it at once,
/// whatever the program there is doing.
const ANSWERS_WITHIN: Duration = Duration::from_millis(100);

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
async fn take(listener: tokio::net::TcpListener, port: u16, connection: quinn::Connection, open: Arc<AtomicUsize>, until: tokio::time::Instant) {
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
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

    #[test]
    fn a_port_in_use_here_keeps_the_ways_back_closed() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            // What is listening already, as another program on the device would be.
            let held = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let port = held.local_addr().unwrap().port();
            let (connection, _endpoints) = loopback_connection().await;
            let mut listening = Listening::default();
            assert_eq!(listening.listen(1, &[port], &connection).await, Err(Refused::InUse(port)));
            // And whoever has it is not disturbed: to a program that waits there for one answer, of
            // a sign-in of this device's own, a connection made to find out would be that answer.
            assert!(tokio::time::timeout(Duration::from_millis(50), held.accept()).await.is_err(), "nobody connected to it");
            drop(held);
            assert_eq!(listening.listen(1, &[port], &connection).await, Ok(()));
            assert!(tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await.is_ok(), "listened at");
            // A sign-in begun again, to the same port: the one before is let go of for it.
            assert_eq!(listening.listen(2, &[port], &connection).await, Ok(()));
            assert_eq!(listening.links.len(), 1);
            listening.close(2);
            // Closed: the port is free again.
            listening.close(1);
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert!(tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await.is_ok(), "let go of");
            // A few links' ways back at once, and no more.
            let mut ports = Vec::new();
            for id in 0..LINKS_AT_ONCE as u32 {
                let free = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap().local_addr().unwrap().port();
                ports.push(free);
                assert_eq!(listening.listen(10 + id, &[free], &connection).await, Ok(()));
            }
            assert_eq!(listening.listen(99, &[port], &connection).await, Err(Refused::Busy));
            drop(listening);
            tokio::time::sleep(Duration::from_millis(20)).await;
            for free in ports {
                assert!(tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, free)).await.is_ok(), "gone with the connection");
            }
        });
    }

    /// A program that listens on all this device's addresses is what `localhost` is there, and stays
    /// it. Linux lets nobody listen at 127.0.0.1 beside one, and so refuses this `listen` whether or
    /// not anything is asked; a Mac does, and there it is only refused because the port was asked and
    /// answered. That question is what is shown here by itself, for each way a program can listen.
    #[test]
    fn a_port_that_something_here_answers_at_is_in_use_on_every_system() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let (connection, _endpoints) = loopback_connection().await;
            let mut listening = Listening::default();
            let ways: [IpAddr; 4] = [Ipv4Addr::UNSPECIFIED.into(), Ipv6Addr::UNSPECIFIED.into(), Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()];
            for address in ways {
                let held = match tokio::net::TcpListener::bind((address, 0)).await {
                    Ok(held) => held,
                    Err(_) if address.is_ipv6() => continue, // no IPv6 where this is run
                    Err(e) => panic!("{address}: {e}"),
                };
                let port = held.local_addr().unwrap().port();
                assert!(answered(port).await, "{address}");
                assert_eq!(listening.listen(1, &[port], &connection).await, Err(Refused::InUse(port)), "{address}");
                drop(held);
                assert!(!answered(port).await, "{address}, gone");
                assert_eq!(listening.listen(1, &[port], &connection).await, Ok(()), "{address}, gone");
                listening.close(1);
            }
            // One that listens and takes nobody in just now says nothing at all: it is there.
            let full = tokio::net::TcpSocket::new_v4().unwrap();
            full.bind((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
            let full = full.listen(0).unwrap();
            let port = full.local_addr().unwrap().port();
            let mut waiting = Vec::new();
            while let Ok(Ok(one)) = tokio::time::timeout(Duration::from_millis(200), tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))).await {
                waiting.push(one);
                assert!(waiting.len() < 64, "it goes on taking them in");
            }
            assert!(answered(port).await, "full");
            // Nor is one that resets every connection as it takes it in taken for nobody.
            const ASKED: usize = 2000;
            let (said, resets) = std::sync::mpsc::channel();
            let resetting = std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                runtime.block_on(async {
                    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
                    said.send(listener.local_addr().unwrap().port()).unwrap();
                    for _ in 0..ASKED {
                        let _ = listener.accept().await.unwrap().0.set_zero_linger();
                    }
                });
            });
            let port = resets.recv().unwrap();
            let mut taken = 0;
            for _ in 0..ASKED {
                taken += usize::from(answered(port).await);
            }
            resetting.join().unwrap();
            assert_eq!(taken, ASKED, "reset at once");
        });
    }

    #[test]
    fn a_host_is_held_to_its_own_rule_for_the_ports_of_a_way_back() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let free = || async { tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap().local_addr().unwrap().port() };
            let ports = [free().await, free().await, free().await];
            let (connection, _endpoints) = loopback_connection().await;
            let mut listening = Listening::default();
            assert_eq!(listening.listen(1, &ports[..1], &connection).await, Ok(()));
            // A port of the system's, none at all, and one more than a host ever names -- the first
            // of them an older sign-in's, whose way back stays as it is.
            for asked in [&[443][..], &[LOWEST_PORT - 1], &[0], &[ports[1], 80], &ports] {
                assert_eq!(listening.listen(2, asked, &connection).await, Err(Refused::Ports), "{asked:?}");
                assert_eq!(listening.links.keys().copied().collect::<Vec<_>>(), [1], "{asked:?}");
            }
            assert!(tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, ports[1])).await.is_ok(), "not listened at");
            assert!(tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, ports[0])).await.is_ok(), "the older one's");
            // As many as it names, as before.
            assert_eq!(listening.listen(2, &ports[1..], &connection).await, Ok(()));
        });
    }

    #[test]
    fn an_older_sign_ins_way_back_stays_where_the_newer_ones_cannot_be_had() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let port = || async { tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap() };
            let shared = port().await.local_addr().unwrap().port();
            let held = port().await;
            let in_use = held.local_addr().unwrap().port();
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
