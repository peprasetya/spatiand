//! Asking the service, on a thread of its own.
//!
//! A request may wait on a finger for as long as the buddy takes -- or on a Mac across the room
//! -- and meanwhile the window has to go on being drawn and answering the room. So requests go to
//! one thread that holds the connection, and their answers come back on a channel the window's
//! loop looks at, with a nudge down a pipe it watches so that it looks at once.
//!
//! One connection, one request at a time, in the order asked: a session belongs to the
//! connection that opened it, and the service answers a connection's requests in turn anyway.

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::{Duration, Instant};

use serde_json::Value;
use spatikey_core::socket::Client;
use spatikey_core::wire::{Code, Found, Refusal, Request};

/// What a request was for: how its answer is read, and whether it is still wanted when it comes.
#[derive(Debug, Clone, PartialEq)]
pub enum Asked {
    /// `route`: the screen follows from the answer (after opening, setting up, pairing). Without
    /// it, only what is known is brought up to date -- whether the Mac is near.
    Status { route: bool },
    Setup,
    Open,
    Close,
    List,
    /// One entry, by its id.
    Get(String),
    /// One entry again, by its id, as it is now: for the editor.
    Fresh(String),
    Put,
    Delete,
    /// An entry's current code, by its id.
    Totp(String),
    /// Typing, into the window of this title.
    Type(String),
    Target,
    RecoveryNew,
    /// The recovery code shown was said to be saved.
    RecoverySaved,
    Recover,
    Devices,
    Forget,
    Settings,
    Find,
    PairWith(Found),
    PairConfirm(bool),
    /// This device asking to be added as a holder.
    HolderRequest,
    /// Adding a device that asked.
    Approve,
    /// Turning its request down.
    TurnDown,
    /// Another vault has arrived: this one put back.
    KeepVault,
    /// The same: moved to the other.
    MoveVault,
}

impl Asked {
    /// Whether it was asked in the open session, and so is of no use once that has ended:
    /// what such a one answers then is the ended session's, and a refusal of it as
    /// `bad_session` says only what the first such refusal already said.
    pub fn in_session(&self) -> bool {
        match self {
            Asked::List
            | Asked::Get(_)
            | Asked::Fresh(_)
            | Asked::Put
            | Asked::Delete
            | Asked::Totp(_)
            | Asked::Type(_)
            | Asked::RecoveryNew
            | Asked::Devices
            | Asked::Forget
            | Asked::Settings
            | Asked::Approve
            | Asked::TurnDown => true,
            Asked::Status { .. }
            | Asked::Setup
            | Asked::Open
            | Asked::Close
            | Asked::Target
            | Asked::RecoverySaved
            | Asked::Recover
            | Asked::Find
            | Asked::PairWith(_)
            | Asked::PairConfirm(_)
            | Asked::HolderRequest
            | Asked::KeepVault
            | Asked::MoveVault => false,
        }
    }
}

/// Why there is no answer.
#[derive(Debug, Clone)]
pub enum Trouble {
    /// The service said no, and why.
    Refused(Refusal),
    /// There is no service to ask: it is not running on this computer.
    Away(String),
}

/// What answers: SpatiKey's service, or `--demo`'s stand-in for it.
pub trait Service: Send {
    fn ask(&mut self, request: Request) -> Result<Value, Trouble>;
}

/// The service, over its socket. Connected when first asked, and again after the connection
/// fails (the service restarted with Spatiand) -- not after the service's own refusals, which
/// leave it as it was. A session goes with its connection: a request made in one when the
/// connection fails is answered `bad_session` here, and the window goes back to its locked screen.
/// Outside a session, a question that only looks ([`repeatable`]) is asked once more on a new
/// connection when the one that failed was held from before -- so that the first thing done
/// after Spatiand restarted is answered, not failed; anything else says that it failed.
pub struct Socket {
    client: Option<Client>,
    path: std::path::PathBuf,
}

impl Socket {
    pub fn new() -> Socket {
        Socket { client: None, path: spatikey_core::paths::socket() }
    }
}

impl Service for Socket {
    fn ask(&mut self, request: Request) -> Result<Value, Trouble> {
        let held = self.client.is_some();
        let client = match self.client.as_mut() {
            Some(client) => client,
            None => match Client::connect_to(&self.path, "SpatiKey") {
                Ok(client) => self.client.insert(client),
                Err(e) => {
                    log::info!("SpatiKey's service is not there: {e}");
                    return Err(Trouble::Away(e.to_string()));
                }
            },
        };
        let in_session = carries_session(&request);
        // A look, on a connection held from before: it carries nothing of the vault, and is
        // kept to ask once more should that connection turn out to have gone.
        let again = (held && !in_session && repeatable(&request)).then(|| request.clone());
        match client.try_ask(request) {
            Ok(answer) => answer.map_err(Trouble::Refused),
            // The connection failed: asked again on a new one. A session went with it -- the
            // service started again -- so what was asked in one is told so at once, and the
            // window locks, rather than every later request failing.
            Err(lost) => {
                self.client = None;
                log::info!("SpatiKey's service went: {}", lost.message);
                if in_session {
                    Err(Trouble::Refused(Refusal::new(Code::BadSession, "the SpatiKey service started again")))
                } else if let Some(request) = again {
                    // `client` is None now: this one connects anew, and is not asked a third time.
                    self.ask(request)
                } else {
                    Err(Trouble::Refused(lost))
                }
            }
        }
    }
}

/// Whether a request only looks, so that asking it a second time changes nothing: how things
/// stand, which window would be typed into, which Macs are near. Opening is among them: asked
/// again it asks for the finger, which was not asked for if the connection had already gone.
fn repeatable(request: &Request) -> bool {
    matches!(request, Request::Status | Request::Target | Request::Find | Request::Open)
}

/// Whether a request is made in a session (and so goes with the connection it was opened on).
fn carries_session(request: &Request) -> bool {
    match request {
        Request::Close { .. }
        | Request::List { .. }
        | Request::Get { .. }
        | Request::Put { .. }
        | Request::Delete { .. }
        | Request::RecoveryNew { .. }
        | Request::Devices { .. }
        | Request::ForgetDevice { .. }
        | Request::HolderApprove { .. }
        | Request::HolderRefuse { .. }
        | Request::Settings { .. } => true,
        Request::Totp { session, .. } | Request::Reveal { session, .. } | Request::Type { session, .. } => session.is_some(),
        _ => false,
    }
}

/// A request's name, for the log: never the request itself, whose fields may be a password or
/// the recovery code.
pub fn op(request: &Request) -> &'static str {
    match request {
        Request::Status => "status",
        Request::Setup { .. } => "setup",
        Request::Open => "open",
        Request::Close { .. } => "close",
        Request::List { .. } => "list",
        Request::Get { .. } => "get",
        Request::Put { .. } => "put",
        Request::Delete { .. } => "delete",
        Request::Totp { .. } => "totp",
        Request::Reveal { .. } => "reveal",
        Request::Fill { .. } => "fill",
        Request::Save { .. } => "save",
        Request::ProfileUnlock { .. } => "profile_unlock",
        Request::LoginsKey => "logins_key",
        Request::PasskeyCreate(_) => "passkey_create",
        Request::PasskeyGet(_) => "passkey_get",
        Request::Type { .. } => "type",
        Request::Target => "target",
        Request::RecoveryNew { .. } => "recovery_new",
        Request::Recover { .. } => "recover",
        Request::RecoverySaved { .. } => "recovery_saved",
        Request::Devices { .. } => "devices",
        Request::ForgetDevice { .. } => "forget_device",
        Request::Settings { .. } => "settings",
        Request::Pair { .. } => "pair",
        Request::PairCommit { .. } => "pair_commit",
        Request::PairReveal { .. } => "pair_reveal",
        Request::PairAgree { .. } => "pair_agree",
        Request::Find => "find",
        Request::PairWith { .. } => "pair_with",
        Request::PairConfirm { .. } => "pair_confirm",
        Request::HolderRequest { .. } => "holder_request",
        Request::HolderApprove { .. } => "holder_approve",
        Request::HolderRefuse { .. } => "holder_refuse",
        Request::VaultKeep { .. } => "vault_keep",
        Request::VaultMove { .. } => "vault_move",
    }
}

pub struct Answer {
    pub asked: Asked,
    pub result: Result<Value, Trouble>,
}

/// The thread that asks, as the window holds it.
pub struct Asker {
    jobs: Sender<(Asked, Request)>,
    answers: Receiver<Answer>,
    /// How many requests are asked and not yet answered.
    pub out: usize,
}

impl Asker {
    /// Start the thread. `wake` is called after each answer, from that thread.
    pub fn start(mut service: Box<dyn Service>, wake: impl Fn() + Send + 'static) -> Asker {
        let (jobs, queue) = channel::<(Asked, Request)>();
        let (done, answers) = channel();
        let _ = std::thread::Builder::new().name("asking".into()).spawn(move || {
            for (asked, request) in queue {
                let name = op(&request);
                let result = service.ask(request);
                match &result {
                    Ok(_) => log::debug!("{name}: answered"),
                    // The code only: a refusal's words are the service's, and the log is no
                    // place to wonder whether they quote anything.
                    Err(Trouble::Refused(refusal)) => log::info!("{name}: refused ({:?})", refusal.code),
                    Err(Trouble::Away(_)) => {}
                }
                if done.send(Answer { asked, result }).is_err() {
                    return;
                }
                wake();
            }
        });
        Asker { jobs, answers, out: 0 }
    }

    pub fn ask(&mut self, asked: Asked, request: Request) {
        log::debug!("asking: {}", op(&request));
        if self.jobs.send((asked, request)).is_ok() {
            self.out += 1;
        }
    }

    /// The answers come so far; None once the thread is gone, which nothing but a fault in it
    /// ends (and then nothing is answered again).
    pub fn answers(&mut self) -> Option<Vec<Answer>> {
        let mut got = Vec::new();
        loop {
            match self.answers.try_recv() {
                Ok(answer) => {
                    self.out = self.out.saturating_sub(1);
                    got.push(answer);
                }
                Err(TryRecvError::Empty) => return Some(got),
                Err(TryRecvError::Disconnected) => return if got.is_empty() { None } else { Some(got) },
            }
        }
    }

    /// Ask, and wait up to `wait` for that answer alone, dropping any others: what the window
    /// does last, closing its session as it goes.
    pub fn finish(&mut self, asked: Asked, request: Request, wait: Duration) {
        self.ask(asked.clone(), request);
        let until = Instant::now() + wait;
        loop {
            match self.answers.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(answer) if answer.asked == asked => return,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatikey_core::wire::{read_frame, write_frame, MAX_ANSWER, MAX_REQUEST};
    use std::os::unix::net::UnixListener;

    /// A service that refuses the first request on a connection as `failed` and goes with the
    /// second: the service's own refusal keeps the connection, its going drops it, and a session's
    /// request is then told the session is gone.
    #[test]
    fn a_lost_connection_is_told_from_a_refusal() {
        let dir = std::env::temp_dir().join(format!("spatikey-ask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        // The user's alone, as the service makes its own, whatever this shell's umask is.
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let server = std::thread::spawn(move || {
            let mut accepted = 0;
            for stream in listener.incoming().take(2) {
                let mut stream = stream.unwrap();
                accepted += 1;
                let asked: Value = serde_json::from_slice(&read_frame(&mut stream, MAX_REQUEST).unwrap()).unwrap();
                let id = asked["id"].as_u64().unwrap();
                let refused = format!(r#"{{"id":{id},"err":{{"code":"failed","message":"no"}}}}"#);
                write_frame(&mut stream, refused.as_bytes(), MAX_ANSWER).unwrap();
                // The second request on it: the service goes.
                let _ = read_frame(&mut stream, MAX_REQUEST);
            }
            accepted
        });
        let mut socket = Socket { client: None, path };
        let refused = socket.ask(Request::Status);
        assert!(matches!(refused, Err(Trouble::Refused(ref r)) if r.code == Code::Failed && r.message == "no"), "{refused:?}");
        assert!(socket.client.is_some(), "a refusal leaves the connection");
        let lost = socket.ask(Request::List { session: "s".into() });
        assert!(matches!(lost, Err(Trouble::Refused(ref r)) if r.code == Code::BadSession), "{lost:?}");
        assert!(socket.client.is_none());
        // Asked again on a new connection.
        let again = socket.ask(Request::Status);
        assert!(matches!(again, Err(Trouble::Refused(ref r)) if r.code == Code::Failed), "{again:?}");
        drop(socket);
        assert_eq!(server.join().unwrap(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A stand-in service on a socket of its own: each connection answers `per_connection`
    /// requests with `{"n": <which connection>}` and then goes, as a service stopping does.
    /// The socket's path and how many connections were made.
    fn service(name: &str, per_connection: usize) -> (std::path::PathBuf, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use spatikey_core::wire::Reply;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = std::env::temp_dir().join(format!("spatikey-ask-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        // The user's alone, as the service makes its own, whatever this shell's umask is.
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let made = std::sync::Arc::new(AtomicUsize::new(0));
        let count = made.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let n = count.fetch_add(1, Ordering::SeqCst) + 1;
                for _ in 0..per_connection {
                    let Ok(frame) = read_frame(&mut stream, MAX_REQUEST) else { break };
                    let asked: Value = serde_json::from_slice(&frame).unwrap();
                    let reply = serde_json::to_vec(&Reply::ok(asked["id"].as_u64().unwrap(), serde_json::json!({ "n": n }))).unwrap();
                    if write_frame(&mut stream, &reply, MAX_ANSWER).is_err() {
                        break;
                    }
                }
            }
        });
        (path, made)
    }

    #[test]
    fn a_look_outside_a_session_is_asked_again_once_when_the_held_connection_had_gone() {
        use std::sync::atomic::Ordering;
        let (path, made) = service("look", 1);
        let mut socket = Socket { client: None, path: path.clone() };
        assert_eq!(socket.ask(Request::Status).unwrap()["n"], 1);
        // The connection held from before has gone: asked again on a new one, and answered.
        assert_eq!(socket.ask(Request::Status).unwrap()["n"], 2);
        assert_eq!(socket.ask(Request::Open).unwrap()["n"], 3);
        // What is not a look is not asked twice: it says that it failed, and the next is on a
        // new connection.
        let refused = socket.ask(Request::Recover { code: "x".into() });
        assert!(matches!(&refused, Err(Trouble::Refused(r)) if r.code == Code::Failed), "{refused:?}");
        assert_eq!(made.load(Ordering::SeqCst), 3);
        assert_eq!(socket.ask(Request::Status).unwrap()["n"], 4);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_connection_lost_in_a_session_is_the_session_gone_and_is_not_asked_again() {
        use std::sync::atomic::Ordering;
        let (path, made) = service("session", 2);
        let mut socket = Socket { client: None, path: path.clone() };
        assert_eq!(socket.ask(Request::Open).unwrap()["n"], 1);
        assert_eq!(socket.ask(Request::List { session: "s".into() }).unwrap()["n"], 1);
        // The service went: inside the session that is the session gone, not asked again.
        let lost = socket.ask(Request::List { session: "s".into() });
        assert!(matches!(&lost, Err(Trouble::Refused(r)) if r.code == Code::BadSession), "{lost:?}");
        assert_eq!(made.load(Ordering::SeqCst), 1);
        // What is asked next is asked of the service as it is now.
        assert_eq!(socket.ask(Request::Status).unwrap()["n"], 2);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn what_was_asked_in_a_session_is_known_from_what_was_not() {
        for asked in [Asked::List, Asked::Get("a".into()), Asked::Fresh("a".into()), Asked::Put, Asked::Delete, Asked::Totp("a".into()), Asked::Devices, Asked::Settings] {
            assert!(asked.in_session(), "{asked:?}");
        }
        for asked in [Asked::Status { route: true }, Asked::Open, Asked::Close, Asked::Target, Asked::Recover, Asked::RecoverySaved, Asked::Find] {
            assert!(!asked.in_session(), "{asked:?}");
        }
    }
}
