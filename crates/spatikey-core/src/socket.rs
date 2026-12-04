//! The service's local socket, and the client every caller uses.
//!
//! The socket is a file only this user can reach (0600, in a folder made 0700), and each
//! connection is checked again by the peer's user id, which the kernel gives and the caller
//! cannot choose. The asking program is named from the peer's process, not from what it says of
//! itself -- except for the browsers' host, which speaks for a browser the kernel cannot see.
//! A client likewise asks only a socket of this user's alone, served by this user's process.

#[cfg(feature = "service")]
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::io::AsRawFd;
#[cfg(feature = "service")]
use std::os::unix::net::UnixListener;
use std::os::unix::net::UnixStream;
use std::path::Path;
#[cfg(feature = "service")]
use std::sync::Arc;
#[cfg(feature = "service")]
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::Value;
use zeroize::Zeroizing;

#[cfg(feature = "service")]
use crate::service::{self, Service};
use crate::wire::{self, Code, Envelope, Refusal, Reply, Request, Who};

#[cfg(feature = "service")]
/// Spatiand's own programs, by the name they run as, and as a prompt names them.
const OWN: &[(&str, &str)] = &[
    ("spatikey", "SpatiKey"),
    ("spatimesh", "SpatiMesh"),
    // SpatiMesh's Chromium as the Beam Pro's APK carries it (crates/spatiand/src/own.rs).
    ("spatimesh_chromium", "SpatiMesh"),
    ("spatipal", "SpatiPal"),
    ("spatiquill", "SpatiQuill"),
    ("spatishelf", "SpatiShelf"),
    ("spatireel", "SpatiReel"),
    ("spatiloupe", "SpatiLoupe"),
    ("spatiand", "Spatiand"),
];

#[cfg(feature = "service")]
/// The browsers' native-messaging host: it relays for an extension, and says which browser.
const HOST: &str = "spatikey-host";

#[cfg(feature = "service")]
/// Serve `service` on the socket at `path` (an old socket file there is replaced), one thread per
/// connection. Only this user's processes are answered (the peer's uid is checked). The asking
/// program's name is read from the peer process and put in `who.app` ("SpatiMesh"); for the
/// browsers' host it is the browser the host names ("Chrome"), as nothing else knows it.
/// `who.device` is always emptied: whoever is on this socket is on this machine.
pub fn serve(path: &Path, service: Arc<Service>) -> std::io::Result<std::thread::JoinHandle<()>> {
    // SAFETY: geteuid cannot fail.
    ready_folder(path, &crate::paths::own_runtime(), unsafe { libc::geteuid() })?;
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if !meta.file_type().is_socket() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{} is there and is not a socket", path.display()),
            ));
        }
        // An old socket answers nobody; a live one is another service's, and is left to it.
        if UnixStream::connect(path).is_ok() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                format!("another SpatiKey service answers at {}", path.display()),
            ));
        }
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    log::info!("spatikey: answering on {}", path.display());
    std::thread::Builder::new().name("spatikey-socket".into()).spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => {
                    let service = service.clone();
                    let spawned =
                        std::thread::Builder::new().name("spatikey-caller".into()).spawn(move || serve_one(stream, service));
                    if let Err(e) = spawned {
                        log::warn!("spatikey: no thread for a caller: {e}");
                    }
                }
                Err(e) => {
                    // Out of files, most likely: wait for some to close rather than spin.
                    log::warn!("spatikey: could not take a caller: {e}");
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    })
}

#[cfg(feature = "service")]
/// The folder the socket at `path` goes in, made (0700) if it is not there. SpatiKey's own in
/// /tmp (`own`, [`crate::paths::own_runtime`]) is listened in only while it is `uid`'s alone: one
/// of its name that another user made first, one open to others, or a link, is refused.
fn ready_folder(path: &Path, own: &Path, uid: u32) -> std::io::Result<()> {
    let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) else { return Ok(()) };
    if !dir.is_dir() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    if dir == own {
        let meta = std::fs::symlink_metadata(dir)?;
        if !meta.is_dir() {
            return Err(refused(dir, "is not a folder"));
        }
        alone(&meta, uid).map_err(|why| refused(dir, &why))?;
    }
    Ok(())
}

/// Whether a file is `uid`'s alone: that user's, and closed to everyone else (no bit for the
/// group or others). Else why not.
fn alone(meta: &std::fs::Metadata, uid: u32) -> Result<(), String> {
    if meta.uid() != uid {
        return Err(format!("is user {}'s", meta.uid()));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(format!("is open to other users (mode {:o})", meta.mode() & 0o777));
    }
    Ok(())
}

/// A connection the service's side of was made by `uid`'s own process, as the kernel tells.
fn served_by(stream: &UnixStream, uid: u32) -> std::io::Result<()> {
    match peer(stream) {
        Some(peer) if peer.uid == uid => Ok(()),
        Some(peer) => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("the SpatiKey service there is user {}'s, not this user's", peer.uid),
        )),
        None => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "whose the SpatiKey service there is cannot be told",
        )),
    }
}

fn refused(path: &Path, why: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{} {why}: not this user's alone", path.display()))
}

#[cfg(feature = "service")]
/// Answer one connection until it closes.
fn serve_one(mut stream: UnixStream, service: Arc<Service>) {
    let Some(peer) = peer(&stream) else {
        log::warn!("spatikey: a caller whose user cannot be told; not answered");
        return;
    };
    // SAFETY: geteuid cannot fail.
    let me = unsafe { libc::geteuid() };
    if peer.uid != me {
        log::warn!("spatikey: refused a caller of user {}", peer.uid);
        return;
    }
    let program = peer.pid.and_then(program_of);
    let conn = service::next_conn();
    loop {
        // Too large, broken off or closed: the connection ends.
        let Ok(frame) = wire::read_frame(&mut stream).map(Zeroizing::new) else { break };
        let reply = match parse(&frame) {
            Ok(mut env) => {
                env.who.app = caller(program.as_deref(), &env.who.app);
                env.who.device.clear();
                service.handle(conn, env)
            }
            Err(refusal) => refusal,
        };
        let json = match serde_json::to_vec(&reply) {
            Ok(json) => Zeroizing::new(json),
            Err(e) => {
                let failed = Reply::err(reply.id, Refusal::new(Code::Failed, format!("could not write the answer: {e}")));
                Zeroizing::new(serde_json::to_vec(&failed).unwrap_or_default())
            }
        };
        if wire::write_frame(&mut stream, &json).is_err() {
            break;
        }
    }
    service.closed(conn);
}

#[cfg(feature = "service")]
/// A request, or the refusal to send back: with id 0 when the message is not JSON at all, else
/// with its own id, so that the caller knows which question was not understood.
fn parse(frame: &[u8]) -> Result<Envelope, Reply> {
    // Straight from the bytes: through a Value, an older build's two ids would be one.
    serde_json::from_slice(frame).map_err(|e| {
        if serde_json::from_slice::<serde::de::IgnoredAny>(frame).is_err() {
            Reply::err(0, Refusal::new(Code::BadRequest, "that is not JSON"))
        } else {
            Reply::err(wire::id_of(frame), Refusal::new(Code::BadRequest, format!("not a request SpatiKey knows: {e}")))
        }
    })
}

#[cfg(feature = "service")]
/// Who is asking, as the prompt names them: one of Spatiand's own programs by its name, the
/// browser the host speaks for, or any other program as it is called.
fn caller(program: Option<&str>, claimed: &str) -> String {
    match program {
        Some(program) if program == HOST => {
            let claimed: String = claimed.chars().filter(|c| !c.is_control()).collect();
            match claimed.trim() {
                "" => "a browser".to_string(),
                browser => browser.to_string(),
            }
        }
        Some(program) => OWN
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(program))
            .map(|(_, shown)| shown.to_string())
            .unwrap_or_else(|| program.to_string()),
        None => "an unknown program".to_string(),
    }
}

/// The peer of a connection, as the kernel tells it: on the service's side its caller, on a
/// client's the service.
struct Peer {
    uid: u32,
    #[cfg_attr(not(feature = "service"), allow(dead_code))]
    pid: Option<i32>,
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn peer(stream: &UnixStream) -> Option<Peer> {
    let fd = stream.as_raw_fd();
    let (mut uid, mut gid): (libc::uid_t, libc::gid_t) = (0, 0);
    // SAFETY: fd is the open socket, and both pointers are to locals of the right types.
    if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } != 0 {
        return None;
    }
    let mut pid: libc::pid_t = 0;
    let mut length = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: LOCAL_PEERPID writes one pid_t, the size given.
    let found = unsafe {
        libc::getsockopt(fd, libc::SOL_LOCAL, libc::LOCAL_PEERPID, (&mut pid as *mut libc::pid_t).cast(), &mut length)
    };
    Some(Peer { uid, pid: (found == 0 && pid > 0).then_some(pid) })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn peer(stream: &UnixStream) -> Option<Peer> {
    /// `struct ucred`, the same on Linux and Android (libc keeps Android's elsewhere).
    #[repr(C)]
    struct Ucred {
        pid: libc::pid_t,
        uid: libc::uid_t,
        gid: libc::gid_t,
    }
    let mut credentials = Ucred { pid: 0, uid: 0, gid: 0 };
    let mut length = std::mem::size_of::<Ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED writes one struct ucred, the size given.
    let found = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut Ucred).cast(),
            &mut length,
        )
    };
    if found != 0 || length as usize != std::mem::size_of::<Ucred>() {
        return None;
    }
    Some(Peer { uid: credentials.uid, pid: (credentials.pid > 0).then_some(credentials.pid) })
}

#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "linux", target_os = "android")))]
fn peer(_stream: &UnixStream) -> Option<Peer> {
    // No way to tell who is calling here, so nobody is answered.
    None
}

#[cfg(feature = "service")]
#[cfg(target_os = "macos")]
fn program_of(pid: i32) -> Option<String> {
    // PROC_PIDPATHINFO_MAXSIZE.
    let mut buffer = [0u8; 4096];
    // SAFETY: the buffer is as long as said.
    let n = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    if n <= 0 {
        return None;
    }
    program_name(&String::from_utf8_lossy(&buffer[..n as usize]))
}

#[cfg(feature = "service")]
#[cfg(not(target_os = "macos"))]
fn program_of(pid: i32) -> Option<String> {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .and_then(|path| program_name(&path.to_string_lossy()))
        .or_else(|| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().and_then(|comm| program_name(comm.trim())))
}

#[cfg(feature = "service")]
/// A program's name from its path: the file's name, without what Linux adds to a file replaced
/// since, and on Android without the `lib….so` that Spatiand's programs are carried as there.
fn program_name(path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?.trim_end_matches(" (deleted)");
    let name = name.strip_prefix("lib").and_then(|n| n.strip_suffix(".so")).unwrap_or(name);
    (!name.is_empty()).then(|| name.to_string())
}

pub struct Client {
    stream: UnixStream,
    next: u64,
    app: String,
}

impl Client {
    /// Connect to the service at [`crate::paths::socket`], naming the caller `app`.
    pub fn connect(app: &str) -> std::io::Result<Client> {
        Client::connect_to(&crate::paths::socket(), app)
    }

    /// Connect to the service at `path`, if it is this user's: a socket of another user's or open
    /// to others, or a service another user runs (the peer's uid, as the kernel gives it), is not
    /// asked -- it would be told what the vault is asked for and what is put in it.
    pub fn connect_to(path: &Path, app: &str) -> std::io::Result<Client> {
        // SAFETY: geteuid cannot fail.
        let me = unsafe { libc::geteuid() };
        let meta = std::fs::metadata(path)?;
        if !meta.file_type().is_socket() {
            return Err(refused(path, "is not a socket"));
        }
        alone(&meta, me).map_err(|why| refused(path, &why))?;
        let stream = UnixStream::connect(path)?;
        served_by(&stream, me)?;
        Ok(Client { stream, next: 1, app: app.to_string() })
    }

    /// Ask, and wait for the answer (a person may be asked first: no time limit here).
    pub fn ask(&mut self, request: Request) -> Result<Value, Refusal> {
        self.try_ask(request).and_then(|answered| answered)
    }

    /// The same, telling the connection's failing (the outer `Err`: it is not to be asked on
    /// again -- the service went, or answered out of turn) from the service's own answer, which
    /// may be a refusal.
    pub fn try_ask(&mut self, request: Request) -> Result<Result<Value, Refusal>, Refusal> {
        let id = self.next;
        self.next += 1;
        let mut env = Envelope { id, who: Who { app: self.app.clone(), device: String::new() }, request };
        let json = serde_json::to_vec(&env).map(Zeroizing::new);
        // Written or not, what the request carried of the vault is overwritten as it goes.
        env.request.wipe();
        drop(env);
        // Not written at all: the connection is as it was.
        let json = match json {
            Ok(json) => json,
            Err(e) => return Ok(Err(Refusal::new(Code::BadRequest, format!("could not write the request: {e}")))),
        };
        let answer = self
            .relay(&json)
            .map(Zeroizing::new)
            .map_err(|e| Refusal::new(Code::Failed, format!("the SpatiKey service did not answer: {e}")))?;
        // A whole answer this program cannot read (a newer service's) leaves the connection in step.
        let Ok(reply) = serde_json::from_slice::<Reply>(&answer) else {
            return Ok(Err(Refusal::new(Code::Failed, "the SpatiKey service answered something this program cannot read")));
        };
        // Id 0 answers what the service could not read as a request at all.
        if reply.id != id && reply.id != 0 {
            return Err(Refusal::new(Code::Failed, "the SpatiKey service answered another question"));
        }
        Ok(reply.into_result())
    }

    pub fn ask_as<T: DeserializeOwned>(&mut self, request: Request) -> Result<T, Refusal> {
        let value = self.ask(request)?;
        serde_json::from_value(value)
            .map_err(|e| Refusal::new(crate::wire::Code::Failed, format!("an answer this program cannot read: {e}")))
    }

    /// Send a raw JSON request as the browsers' host relays it, and return the raw JSON answer.
    pub fn relay(&mut self, json: &[u8]) -> std::io::Result<Vec<u8>> {
        wire::write_frame(&mut self.stream, json)?;
        wire::read_frame(&mut self.stream)
    }
}

#[cfg(feature = "service")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callers_are_named_by_their_program() {
        assert_eq!(caller(Some("spatimesh"), "Chrome"), "SpatiMesh", "what a program says of itself is not taken");
        assert_eq!(caller(Some("spatimesh_chromium"), "Chrome"), "SpatiMesh", "the Beam Pro's");
        assert_eq!(caller(Some("spatikey"), ""), "SpatiKey");
        assert_eq!(caller(Some(HOST), "Chrome"), "Chrome");
        assert_eq!(caller(Some(HOST), " \n"), "a browser");
        assert_eq!(caller(Some("python3"), "SpatiKey"), "python3");
        assert_eq!(caller(None, "SpatiKey"), "an unknown program");
    }

    #[test]
    fn program_names_come_from_paths() {
        assert_eq!(program_name("/Applications/Spatiand.app/Contents/MacOS/spatikey-host").as_deref(), Some(HOST));
        assert_eq!(program_name("/usr/lib/spatiand/spatimesh (deleted)").as_deref(), Some("spatimesh"));
        assert_eq!(program_name("/data/app/lib/arm64/libspatimesh.so").as_deref(), Some("spatimesh"));
        assert_eq!(program_name("/usr/lib/libc.so.6").as_deref(), Some("libc.so.6"));
        assert_eq!(program_name("/"), None);
    }

    #[test]
    fn what_is_not_a_request_is_answered_with_its_id() {
        let not_json = parse(b"{oops").unwrap_err();
        assert_eq!((not_json.id, not_json.err.unwrap().code), (0, Code::BadRequest));
        let unknown = parse(br#"{"id":9,"op":"open_sesame"}"#).unwrap_err();
        assert_eq!((unknown.id, unknown.err.unwrap().code), (9, Code::BadRequest));
        assert!(matches!(parse(br#"{"id":3,"op":"status"}"#).unwrap().request, Request::Status));
        // A request naming an entry, as a client writes it now and as one wrote it before.
        let get = Envelope { id: 5, who: Who::default(), request: Request::Get { session: "s".into(), id: "e".into() } };
        let read = parse(&serde_json::to_vec(&get).unwrap()).unwrap();
        assert!(read.id == 5 && matches!(read.request, Request::Get { ref id, .. } if id == "e"));
        let older = parse(br#"{"id":6,"op":"get","session":"s","id":"e"}"#).unwrap();
        assert!(older.id == 6 && matches!(older.request, Request::Get { ref id, .. } if id == "e"));
        let unknown = parse(br#"{"id":"e","op":"get","id":8}"#).unwrap_err();
        assert_eq!((unknown.id, unknown.err.unwrap().code), (8, Code::BadRequest));
    }

    /// A folder of a test's own in the temporary folder, gone after it.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!("spatikey-socket-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn set_mode(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// With no runtime folder, the socket's folder of SpatiKey's own in /tmp is made 0700, and
    /// listened in only while it is this user's alone; any other folder is as it was.
    #[test]
    fn its_own_folder_is_listened_in_only_while_it_is_this_users_alone() {
        use std::io::ErrorKind::PermissionDenied;
        // SAFETY: geteuid cannot fail.
        let me = unsafe { libc::geteuid() };
        let scratch = Scratch::new("folder");
        let own = scratch.0.join("spatikey-own");
        let socket = own.join("spatikey.sock");
        ready_folder(&socket, &own, me).unwrap();
        assert_eq!(std::fs::metadata(&own).unwrap().mode() & 0o7777, 0o700, "made this user's alone");
        ready_folder(&socket, &own, me).unwrap();
        // One of its name another user made first.
        assert_eq!(ready_folder(&socket, &own, me + 1).unwrap_err().kind(), PermissionDenied);
        // Open to others, writable by them or only readable.
        for open in [0o1777, 0o777, 0o755, 0o710] {
            set_mode(&own, open);
            assert_eq!(ready_folder(&socket, &own, me).unwrap_err().kind(), PermissionDenied, "{open:o}");
        }
        set_mode(&own, 0o700);
        // A link, even to a folder of this user's alone: it could be pointed elsewhere after.
        let link = scratch.0.join("spatikey-link");
        std::os::unix::fs::symlink(&own, &link).unwrap();
        assert_eq!(ready_folder(&link.join("spatikey.sock"), &link, me).unwrap_err().kind(), PermissionDenied);
        // Another folder -- XDG_RUNTIME_DIR's, SPATIKEY_SOCKET's, the Mac's -- is used as before.
        let elsewhere = scratch.0.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        set_mode(&elsewhere, 0o755);
        ready_folder(&elsewhere.join("spatikey.sock"), &own, me).unwrap();
    }

    /// A client asks only a socket of this user's alone, served by a process of this user's.
    #[test]
    fn a_client_asks_only_a_service_of_this_users_own() {
        use std::io::ErrorKind::PermissionDenied;
        // SAFETY: geteuid cannot fail.
        let me = unsafe { libc::geteuid() };
        let scratch = Scratch::new("client");
        let path = scratch.0.join("spatikey.sock");
        let _listening = UnixListener::bind(&path).unwrap();
        set_mode(&path, 0o666);
        assert_eq!(Client::connect_to(&path, "SpatiKey").err().map(|e| e.kind()), Some(PermissionDenied), "open to others");
        set_mode(&path, 0o600);
        assert!(Client::connect_to(&path, "SpatiKey").is_ok());
        // Another user's socket, as this one sees it.
        assert!(alone(&std::fs::metadata(&path).unwrap(), me + 1).is_err());
        let not_a_socket = scratch.0.join("file.sock");
        std::fs::write(&not_a_socket, b"").unwrap();
        set_mode(&not_a_socket, 0o600);
        assert_eq!(Client::connect_to(&not_a_socket, "SpatiKey").err().map(|e| e.kind()), Some(PermissionDenied));
        // The service's end, as the kernel tells it: this user's -- and refused as anyone else's.
        let (ours, _service) = UnixStream::pair().unwrap();
        served_by(&ours, me).unwrap();
        assert_eq!(served_by(&ours, me + 1).unwrap_err().kind(), PermissionDenied);
    }
}
