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

use spatiand_stream::way_back::{self, CONNECTIONS_PER_LINK, LINKS_AT_ONCE, OPEN_FOR};

/// How long a window's menu offers to open its application's last link on its computer.
pub const ROW_FOR: Duration = Duration::from_secs(15 * 60);

/// Why a link's ways back could not be opened here.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// This port of the device's loopback is in use, or could not be listened at.
    InUse(u16),
    /// Already [`LINKS_AT_ONCE`] links' ways back are open.
    Busy,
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
    /// the host's over `connection`. Nothing is listened at if any port cannot be.
    pub async fn listen(&mut self, id: u32, ports: &[u16], connection: &quinn::Connection) -> Result<(), Refused> {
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

/// Listen at `port` of both this device's loopbacks.
async fn both(port: u16, listeners: &mut Vec<(tokio::net::TcpListener, u16)>) -> Result<(), Refused> {
    let v4 = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await.map_err(|_| Refused::InUse(port))?;
    listeners.push((v4, port));
    match tokio::net::TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, port)).await {
        Ok(v6) => listeners.push((v6, port)),
        // No IPv6 loopback on this device: what a browser here asks for, it asks of 127.0.0.1.
        Err(e) if matches!(e.kind(), std::io::ErrorKind::AddrNotAvailable | std::io::ErrorKind::Unsupported) => {}
        Err(e) if e.raw_os_error() == Some(libc::EAFNOSUPPORT) => {}
        Err(_) => return Err(Refused::InUse(port)),
    }
    Ok(())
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
