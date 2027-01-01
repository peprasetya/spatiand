//! The Mac as a host: the other end of the link, behind a small C interface.
//!
//! The same protocol the Linux `spatiand-host` speaks, so a Deck or a Beam Pro can show a Mac's
//! windows as it shows any host's. What is different is everything else: there is no compositor
//! here, the windows are the Mac's own, and the pictures come from ScreenCaptureKit and a
//! hardware encoder. So this is only the **transport** -- the listening, the admission of a
//! device, the control stream and the packetising of pictures -- and the Swift side decides
//! what the windows are and what to do about what a session says. A message each way crosses as
//! JSON, as in [`crate`]'s client half; pictures cross as bytes.
//!
//! One session at a time and the newest wins, as on the Linux host (see its `net.rs`): the old
//! connection is closed with `CLOSE_TAKEN_OVER`, and nothing here belongs to a device. Stopped,
//! it tells the session so last and waits a moment for it to hang up, as that host does too
//! (`sp_host_stop`, `spatiand_stream::link::goodbye`).

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use spatiand_audio::cushion::{Beside, Silences};
use spatiand_stream::transport::{Arrivals, Trust, CLOSE_TAKEN_OVER};
use spatiand_stream::unsent::{Bounds, Shown, Unsent, Word};
use spatiand_stream::video::{split, Packet, FLAG_KEYFRAME, FLAG_LAST};
use spatiand_stream::pairing::{Verdict, Window};
use spatiand_stream::clipboard::InPieces;
use spatiand_stream::{ClientMessage, Fingerprint, Gate, HostMessage, Identity};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::links::{Asker, Links, Said};

type EventFn = extern "C" fn(*mut c_void, *const c_char);

/// How long a device not paired yet has to prove the code, once it has connected.
const PROVING: Duration = Duration::from_secs(30);

#[derive(Clone)]
struct Callbacks {
    user: usize,
    event: EventFn,
    /// Set as the host is stopped (`sp_host_stop`): the app is letting go of what it gave as
    /// `user`, so it is told nothing from then on -- not even that the session it was told of has
    /// left -- and a call that is under way ends before the stop goes on.
    hushed: Arc<RwLock<bool>>,
}

impl Callbacks {
    fn new(user: usize, event: EventFn) -> Callbacks {
        Callbacks { user, event, hushed: Arc::new(RwLock::new(false)) }
    }

    fn say(&self, value: &Value) {
        let hushed = self.hushed.read().unwrap_or_else(|e| e.into_inner());
        if *hushed {
            return;
        }
        if let Ok(text) = CString::new(value.to_string()) {
            (self.event)(self.user as *mut c_void, text.as_ptr());
        }
    }

    /// Nothing more is said to the app, and nothing is being said to it when this returns.
    fn hush(&self) {
        *self.hushed.write().unwrap_or_else(|e| e.into_inner()) = true;
    }
}

/// What the app sends out.
pub(crate) enum ToSession {
    Control(HostMessage),
    Video { window: u16, frame: u32, keyframe: bool, captured_us: u64, bytes: Vec<u8> },
    /// A little of one application's sound: signed 16-bit little-endian, interleaved.
    Audio { app: String, channels: u16, pcm: Vec<u8> },
    /// This host is being stopped: the session is told, and hung up on if it does not hang up itself.
    /// Dropped once that is done, or at once where there is no session. See [`stop_session`].
    Stopping(std::sync::mpsc::Sender<()>),
}

pub struct HostCore {
    runtime: tokio::runtime::Runtime,
    out: UnboundedSender<ToSession>,
    gate: Arc<Gate>,
    identity: Arc<Identity>,
    paired: Arc<Mutex<Vec<Fingerprint>>>,
    paired_path: PathBuf,
    /// The pairing window, while one is open: its code, its clock and its attempts. The same
    /// as the Linux host's; see `spatiand_stream::pairing`.
    window: Arc<Mutex<Option<Window>>>,
    /// The next frame number of each window, kept across a restarted encoder: a session drops
    /// any frame numbered at or below the last it showed.
    frames: Mutex<HashMap<u16, u32>>,
    silences: Mutex<HashMap<String, Silences>>,
    /// SpatiPal's session and the side links, as a Linux host keeps them (`spatipal_host`).
    minder: Option<spatipal_host::Minder>,
    /// Who is told what happens, as `serve` tells it: hushed as the host is stopped.
    callbacks: Callbacks,
    /// The links this Mac's applications ask for, and those that crossed. See [`crate::links`].
    links: Links,
    /// The connection that is the session now, if one is in ([`heard_of`]).
    seat: Seat,
}

/// Which connection is the session now.
type Seat = Arc<Mutex<Option<quinn::Connection>>>;

/// How many datagrams have come from the session, of any kind; nothing with nobody in. A link that is
/// there brings one a second at least, though nothing is said on it (the transport's own keepalive), so
/// that a count which stands still says that nothing the device does arrives.
fn heard_of(seat: &Seat) -> u64 {
    seat.lock().unwrap().as_ref().map_or(0, |connection| connection.stats().udp_rx.datagrams)
}

extern "C" {
    /// The C library's, which this crate otherwise has no need of.
    fn gethostname(name: *mut c_char, len: usize) -> std::ffi::c_int;
}

/// This Mac's name, as the other machines are told it.
pub(crate) fn machine_name() -> String {
    let mut buffer = [0u8; 256];
    // SAFETY: a buffer of the length said, which the call fills with a C string.
    let ok = unsafe { gethostname(buffer.as_mut_ptr() as *mut c_char, buffer.len() - 1) } == 0;
    let name = if ok { std::ffi::CStr::from_bytes_until_nul(&buffer).ok().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default() } else { String::new() };
    name.trim_end_matches(".local").to_string()
}

// MARK: JSON, with the bytes as base64

/// What the app writes, as serde reads it: the byte fields arrive as base64 and go on as arrays.
pub(crate) fn from_app_json(text: &str) -> Result<HostMessage, String> {
    let mut value = crate::json(text)?;
    fn bytes(value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, inner) in map.iter_mut() {
                    if key == "icon_png" || key == "bytes" || key == "pixels" {
                        if let Value::String(encoded) = inner {
                            if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(encoded.as_bytes()) {
                                *inner = Value::Array(raw.into_iter().map(Value::from).collect());
                            }
                        }
                    } else {
                        bytes(inner);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(bytes),
            _ => {}
        }
    }
    bytes(&mut value);
    crate::message(value, text.len())
}

/// What a session said, as JSON for the app, with the byte fields as base64.
fn to_app_json(message: &ClientMessage) -> Value {
    let mut value = serde_json::to_value(message).unwrap_or(Value::Null);
    fn bytes(value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, inner) in map.iter_mut() {
                    if key == "bytes" || key == "pixels" || key == "icon_png" {
                        if let Value::Array(items) = inner {
                            let raw: Vec<u8> = items.iter().filter_map(|b| b.as_u64().map(|b| b as u8)).collect();
                            *inner = Value::String(base64::engine::general_purpose::STANDARD.encode(raw));
                        }
                    } else {
                        bytes(inner);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(bytes),
            _ => {}
        }
    }
    bytes(&mut value);
    json!({ "said": value })
}

// MARK: the paired list

fn load_paired(path: &std::path::Path) -> Vec<Fingerprint> {
    std::fs::read_to_string(path)
        .map(|text| text.lines().filter_map(|l| l.split_whitespace().next()?.parse().ok()).collect())
        .unwrap_or_default()
}

fn save_paired(path: &std::path::Path, list: &[Fingerprint]) {
    let text: String = list.iter().map(|f| format!("{f}\n")).collect();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(path, text) {
        log::warn!("could not write the paired list {}: {e}", path.display());
    }
}

impl HostCore {
    fn start(identity_dir: PathBuf, port: u16, callbacks: Callbacks) -> Result<HostCore, String> {
        let identity = Arc::new(Identity::load_or_create(&identity_dir)?);
        let paired_path = identity_dir.with_file_name("host-paired.txt");
        let paired = Arc::new(Mutex::new(load_paired(&paired_path)));
        let gate = Arc::new(Gate::new(paired.lock().unwrap().clone()));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| format!("could not start the network runtime: {e}"))?;
        let bind: SocketAddr = format!("[::]:{port}").parse().map_err(|e| format!("{e}"))?;
        let endpoint = {
            let _guard = runtime.enter();
            spatiand_stream::transport::server(bind, &identity, Trust::Gate(gate.clone()))
                .or_else(|_| spatiand_stream::transport::server(format!("0.0.0.0:{port}").parse().unwrap(), &identity, Trust::Gate(gate.clone())))?
        };
        // SpatiPal's session, and the side links of the owner's machines, at the port after: a
        // Mac that cannot have them is still a host.
        let minder = {
            let side = spatipal_host::side_port(port);
            let shared = spatiand_sync::default_folders().0;
            let settings = crate::settings::shared();
            let name = machine_name();
            let started = format!("[::]:{side}")
                .parse::<SocketAddr>()
                .map_err(|e| e.to_string())
                .and_then(|bind| spatipal_host::Minder::start(&identity, &name, bind, settings.clone(), &shared))
                .or_else(|_| spatipal_host::Minder::start(&identity, &name, format!("0.0.0.0:{side}").parse().unwrap(), settings, &shared));
            match started {
                Ok(minder) => {
                    minder.trust(&paired.lock().unwrap());
                    Some(minder)
                }
                Err(why) => {
                    log::warn!("SpatiPal's session is not kept on this Mac: {why}");
                    None
                }
            }
        };
        // The owner's devices: one paired with any of their machines may connect here; one
        // removed on any may not, and is hung up on (`serve`, `gone`).
        {
            let (paired, paired_path, gate) = (paired.clone(), paired_path.clone(), gate.clone());
            let minder = minder.clone();
            let me = identity.fingerprint().to_string();
            let known_path = paired_path.clone();
            let list = spatiand_sync::roster::Roster::watch(move || {
                load_paired(&known_path).iter().map(|f| (f.to_string(), String::new())).collect()
            });
            std::thread::spawn(move || {
                for entries in list {
                    let i_am_gone = entries.iter().any(|e| e.fp == me && e.removed());
                    let mut now = paired.lock().unwrap().clone();
                    let before = now.len();
                    for e in &entries {
                        let Ok(fp) = e.fp.parse::<Fingerprint>() else { continue };
                        if e.removed() || i_am_gone {
                            now.retain(|f| *f != fp);
                            crate::key::forget_device(&e.fp);
                        } else if e.fp != me && !now.contains(&fp) {
                            now.push(fp);
                        }
                    }
                    if let Some(minder) = &minder {
                        let members: Vec<spatipal_host::Member> = entries
                            .iter()
                            .filter(|e| !e.removed() && !i_am_gone && e.fp != me)
                            .filter_map(|e| Some(spatipal_host::Member { fingerprint: e.fp.parse().ok()?, address: e.address.clone() }))
                            .collect();
                        minder.set_members(&members);
                        minder.trust(&now);
                    }
                    if now.len() != before || *paired.lock().unwrap() != now {
                        *paired.lock().unwrap() = now.clone();
                        save_paired(&paired_path, &now);
                        gate.set_paired(now);
                    }
                }
            });
        }
        let (out, outbox) = unbounded_channel();
        let window = Arc::new(Mutex::new(None));
        let links = Links::new(out.downgrade());
        let seat = Seat::default();
        runtime.spawn(serve(
            endpoint,
            outbox,
            callbacks.clone(),
            links.clone(),
            seat.clone(),
            identity.fingerprint(),
            paired.clone(),
            paired_path.clone(),
            gate.clone(),
            window.clone(),
        ));
        Ok(HostCore { runtime, out, gate, identity, paired, paired_path, window, frames: Mutex::new(HashMap::new()), silences: Mutex::default(), minder, callbacks, links, seat })
    }

    fn say(&self, message: HostMessage) {
        let _ = self.out.send(ToSession::Control(message));
    }

    fn video(&self, window: u16, keyframe: bool, captured_us: u64, bytes: Vec<u8>) {
        let frame = self.next_frame(window);
        let _ = self.out.send(ToSession::Video { window, frame, keyframe, captured_us, bytes });
    }

    /// The pauses within a sound go with it, and a silence that lasts does not ([`Silences`]), as from the Linux host.
    fn audio(&self, app: String, channels: u16, mut pcm: Vec<u8>) {
        let frame = spatiand_stream::audio::frame_bytes(channels.max(1));
        let before = {
            let mut silences = self.silences.lock().unwrap();
            let of = silences.entry(app.clone()).or_insert_with(|| Silences::new(spatiand_stream::audio::RATE as usize));
            of.sends(pcm.len() / frame, spatiand_stream::audio::is_silent(&pcm))
        };
        let Some(before) = before else { return };
        pcm.splice(..0, std::iter::repeat_n(0, before * frame));
        let _ = self.out.send(ToSession::Audio { app, channels, pcm });
    }

    fn next_frame(&self, window: u16) -> u32 {
        let mut frames = self.frames.lock().unwrap();
        let n = frames.entry(window).or_insert(0);
        *n = n.wrapping_add(1);
        *n
    }
}

/// **This host is being stopped**: the session is told so, after everything that was posted for it
/// before (`HostMessage::Stopping`), and this waits until it has heard it and hung up, twice
/// [`spatiand_stream::link::GOODBYE`] at most; with nobody in, not at all. A Linux host stops the
/// same way (`spatiand-host`'s `Net::stop`).
fn stop_session(out: &UnboundedSender<ToSession>) {
    let (told, heard) = std::sync::mpsc::channel();
    let _ = out.send(ToSession::Stopping(told));
    let _ = heard.recv_timeout(spatiand_stream::link::GOODBYE * 2);
}

// MARK: the listening

/// `until`, with nobody in the session's seat: whatever is posted meanwhile was for a session that
/// has gone, and is thrown away as it comes, as the next session's start would throw it away -- a
/// stop with it, which is so answered at once, as there is nobody to tell. Unread, it waited out
/// its time, as long as a device took to arrive or one waiting to pair to give its code.
async fn nobody_in<T>(until: impl std::future::Future<Output = T>, outbox: &mut UnboundedReceiver<ToSession>) -> T {
    tokio::pin!(until);
    loop {
        tokio::select! {
            done = &mut until => return done,
            posted = outbox.recv() => {
                if posted.is_none() {
                    // Nothing more can be posted: `until` alone is left.
                    return until.await;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn serve(
    endpoint: quinn::Endpoint,
    mut outbox: UnboundedReceiver<ToSession>,
    callbacks: Callbacks,
    links: Links,
    seat: Seat,
    this_host: Fingerprint,
    paired: Arc<Mutex<Vec<Fingerprint>>>,
    paired_path: PathBuf,
    gate: Arc<Gate>,
    window: Arc<Mutex<Option<Window>>>,
) {
    let mut arrivals = Arrivals::of(endpoint);
    // Which connection the session is, counted from one as each is let in: a link's ways back are
    // offered to that connection and to no other. One proving the code has none.
    let mut serial: u64 = 0;
    // The one to serve next, with the control stream its pairing was on if it has just paired.
    let mut next: Option<(quinn::Connection, Fingerprint, Option<quinn::SendStream>)> = None;
    loop {
        let (connection, who, mut control) = match next.take() {
            Some(n) => n,
            None => match nobody_in(arrivals.next(), &mut outbox).await {
                Some((connection, who)) => (connection, who, None),
                None => return,
            },
        };
        let known = paired.lock().unwrap().contains(&who);
        callbacks.say(&json!({ "joined": {
            "who": who.to_string(),
            "short": who.short(),
            "address": connection.remote_address().to_string(),
            "known": known,
        }}));
        // A device not yet trusted is served nothing until it has proved the code shown here.
        if !known {
            match nobody_in(prove(&connection, this_host, who, &window, &gate, callbacks.clone()), &mut outbox).await {
                Some(stream) => control = Some(stream),
                None => {
                    connection.close(1u32.into(), b"not paired");
                    callbacks.say(&json!({ "left": { "refused": true } }));
                    continue;
                }
            }
            write_down(who, &paired, &paired_path, &gate);
        }
        // Whatever is queued was meant for the session before this one; this one hears its windows
        // from the start, after its own hello, which the app sends when it hears `attached`.
        while outbox.try_recv().is_ok() {}
        serial += 1;
        links.joined(serial);
        *seat.lock().unwrap() = Some(connection.clone());
        crate::settings::link_is_with(crate::settings::FROM_A_SESSION, who);
        callbacks.say(&json!({ "attached": { "who": who.to_string() } }));
        // **A stranger through the open pairing gate waits beside the session**, and takes it over
        // only once it has proved the code: any connection made while pairing was open used to
        // close the session that was in, before saying a byte of the code, and could again for as
        // long as the window stayed open. A paired device takes over at once, as before.
        let mut waiting: Option<(quinn::Connection, Fingerprint, Proving)> = None;
        {
            let serving = session(&connection, serial, control, &mut outbox, callbacks.clone(), links.clone());
            tokio::pin!(serving);
            let removed = gone(&paired, who);
            tokio::pin!(removed);
            loop {
                tokio::select! {
                    _ = &mut serving => break,
                    _ = &mut removed => {
                        log::info!("{} was removed from the owner's devices", who.short());
                        connection.close(1u32.into(), b"not paired");
                        break;
                    }
                    arrived = arrivals.next() => {
                        let Some((arrived, their)) = arrived else { return };
                        // Whoever was waiting is hung up on: one comes to pair at a time. Its proof
                        // is left to end by itself, which counts an attempt it had begun as spent.
                        if let Some((old, _, proving)) = waiting.take() {
                            old.close(1u32.into(), b"not paired");
                            tokio::spawn(proving);
                        }
                        if paired.lock().unwrap().contains(&their) {
                            connection.close(CLOSE_TAKEN_OVER.into(), b"another device took over");
                            next = Some((arrived, their, None));
                            break;
                        }
                        let proving: Proving = Box::pin({
                            let (arrived, window, gate, callbacks) = (arrived.clone(), window.clone(), gate.clone(), callbacks.clone());
                            async move { prove(&arrived, this_host, their, &window, &gate, callbacks).await }
                        });
                        waiting = Some((arrived, their, proving));
                    }
                    proved = async { (&mut waiting.as_mut().unwrap().2).await }, if waiting.is_some() => {
                        let (arrived, their, _) = waiting.take().unwrap();
                        match proved {
                            Some(stream) => {
                                write_down(their, &paired, &paired_path, &gate);
                                connection.close(CLOSE_TAKEN_OVER.into(), b"another device took over");
                                next = Some((arrived, their, Some(stream)));
                                break;
                            }
                            None => arrived.close(1u32.into(), b"not paired"),
                        }
                    }
                }
            }
        }
        // Before the next one is let in: from here on no link goes, and what this one never said it
        // had is the app's to open.
        let unheard = links.left(serial);
        *seat.lock().unwrap() = None;
        callbacks.say(&json!({ "left": { "refused": false } }));
        for link in unheard {
            callbacks.say(&link.to_app_json());
        }
        // The session ended by itself with one still proving the code: it is heard out, and
        // served next if it proves it.
        if let Some((arrived, their, proving)) = waiting.take() {
            match nobody_in(proving, &mut outbox).await {
                Some(stream) => {
                    write_down(their, &paired, &paired_path, &gate);
                    next = Some((arrived, their, Some(stream)));
                }
                None => arrived.close(1u32.into(), b"not paired"),
            }
        }
    }
}

/// A stranger's proof of the code, going on beside a session.
type Proving = std::pin::Pin<Box<dyn std::future::Future<Output = Option<quinn::SendStream>> + Send>>;

/// A device that has proved the code is one of the owner's from now on, and pairing is closed.
fn write_down(who: Fingerprint, paired: &Mutex<Vec<Fingerprint>>, paired_path: &std::path::Path, gate: &Gate) {
    let list = {
        let mut list = paired.lock().unwrap();
        if !list.contains(&who) {
            list.push(who);
        }
        list.clone()
    };
    save_paired(paired_path, &list);
    gate.set_paired(list);
    gate.set_open(false);
    spatiand_sync::roster::Roster::open_default().pair(&who.to_string(), "", "");
}

/// Until this session's device is no longer one of those paired.
async fn gone(paired: &Mutex<Vec<Fingerprint>>, who: Fingerprint) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        if !paired.lock().unwrap().contains(&who) {
            return;
        }
    }
}

/// A device not paired yet, through the open gate: it proves the code shown at this Mac or is
/// turned away. `Some` with the control stream the exchange was on -- the session's, from then
/// on -- once it has, and is written down by the caller. What it costs and what it leaves is
/// told to the app as `{"pairing": ...}`.
async fn prove(
    connection: &quinn::Connection,
    this_host: Fingerprint,
    who: Fingerprint,
    window: &Mutex<Option<Window>>,
    gate: &Gate,
    callbacks: Callbacks,
) -> Option<quinn::SendStream> {
    if window.lock().unwrap().is_none() {
        return None;
    }
    let mut control = connection.open_uni().await.ok()?;
    let refuse = |reason: String| HostMessage::Refused { version: spatiand_stream::VERSION, reason };
    let outcome = tokio::time::timeout(PROVING, async {
        loop {
            let mut stream = connection.accept_uni().await.ok()?;
            let bytes = stream.read_to_end(64 * 1024).await.ok()?;
            let Ok(message) = spatiand_stream::from_bytes::<ClientMessage>(&bytes) else { continue };
            match message {
                ClientMessage::PairStart { spake } => {
                    let reply = match window.lock().unwrap().as_mut() {
                        Some(w) => w.start(this_host, who, &spake),
                        None => Err("pairing on this host has closed again".into()),
                    };
                    match reply {
                        Ok(reply) => {
                            let _ = spatiand_stream::link::tell(&mut control, &reply).await;
                        }
                        Err(reason) => {
                            let _ = spatiand_stream::link::tell(&mut control, &refuse(reason)).await;
                            return Some(None);
                        }
                    }
                }
                ClientMessage::PairConfirm { confirm } => {
                    let verdict = match window.lock().unwrap().as_mut() {
                        Some(w) => w.confirm(who, &confirm),
                        None => Verdict::Stray,
                    };
                    match verdict {
                        Verdict::Stray => {}
                        Verdict::Paired(_) => return Some(Some(verdict)),
                        _ => {
                            let wrong = refuse(spatiand_stream::pairing::WRONG_CODE.into());
                            let _ = spatiand_stream::link::tell(&mut control, &wrong).await;
                            return Some(Some(verdict));
                        }
                    }
                }
                // A device from before codes were typed, asking to be let in the old way.
                ClientMessage::Hello { .. } => {
                    let old = refuse(
                        "this host pairs with a code typed on the device; update Spatiand on this \
                         device, then pair again"
                            .into(),
                    );
                    let _ = spatiand_stream::link::tell(&mut control, &old).await;
                    return Some(None);
                }
                _ => {}
            }
        }
    })
    .await;
    // Gone, or out of time, part way through: an attempt that heard the reply is spent.
    let verdict = match outcome {
        Ok(Some(verdict)) => verdict,
        Ok(None) | Err(_) => window.lock().unwrap().as_mut().and_then(|w| w.abandon(&who)),
    };
    match verdict {
        Some(Verdict::Paired(_)) => {
            *window.lock().unwrap() = None;
            callbacks.say(&json!({ "pairing": { "paired": who.short() } }));
            Some(control)
        }
        Some(Verdict::Wrong { left }) => {
            callbacks.say(&json!({ "pairing": { "wrong": { "who": who.short(), "left": left } } }));
            None
        }
        Some(Verdict::Locked) => {
            *window.lock().unwrap() = None;
            gate.set_open(false);
            callbacks.say(&json!({ "pairing": { "locked": true } }));
            None
        }
        Some(Verdict::Stray) | None => None,
    }
}

/// What is handed to whoever writes to the session, each with its place among what waits.
enum Fed {
    Word(Word),
    Picture { window: u16, frame: u32, keyframe: bool, captured_us: u64, bytes: Vec<u8>, shown: Shown },
    Sound { app: String, channels: u16, pcm: Vec<u8>, shown: Shown },
    Stopping(std::sync::mpsc::Sender<()>),
}

async fn session(
    connection: &quinn::Connection,
    serial: u64,
    control: Option<quinn::SendStream>,
    outbox: &mut UnboundedReceiver<ToSession>,
    callbacks: Callbacks,
    links: Links,
) {
    // A device that has just paired goes on with the stream its pairing was on: a session reads
    // the first stream the host opens as the control stream.
    let mut control = match control {
        Some(stream) => stream,
        None => match connection.open_uni().await {
            Ok(stream) => stream,
            Err(e) => {
                log::warn!("could not open the control stream: {e}");
                return;
            }
        },
    };
    let hears = Hears { callbacks, links: links.clone(), serial, pastes: Arc::default() };
    let asks = hears.clone();
    let reading = tokio::spawn({
        let connection = connection.clone();
        async move {
            while let Ok(stream) = connection.accept_uni().await {
                tokio::spawn(heard(stream, hears.clone()));
            }
        }
    });
    // A sign-in's ways back, each a two-way stream the device opens.
    let carrying = tokio::spawn({
        let connection = connection.clone();
        async move {
            while let Ok((send, recv)) = connection.accept_bi().await {
                let its = links.clone();
                tokio::spawn(spatiand_stream::way_back::answer(send, recv, serial, move || its.is_in(serial), links.ways.clone()));
            }
        }
    });
    // **What the app posts is handed on at once, and waits here for the device to take it, so much of it** (`Unsent`): what is told
    // whole is, or the link is let go; a picture or a piece of a sound that there is no room for is left out. As on a Linux host.
    let unsent = Unsent::on(connection.clone(), Bounds::default());
    let (feed, mut fed) = unbounded_channel::<Fed>();
    let mut sounds: HashMap<String, (u16, tokio::sync::mpsc::Sender<Vec<u8>>)> = HashMap::new();
    let mut beside = Beside::default();
    let writing = async {
        while let Some(out) = fed.recv().await {
            let shown = match out {
                Fed::Word(word) => {
                    if word.write(&mut control).await.is_err() {
                        break;
                    }
                    continue;
                }
                Fed::Sound { app, channels, pcm, shown } => {
                    beside.a_sound();
                    let alive = sounds.get(&app).is_some_and(|(width, s)| *width == channels && !s.is_closed());
                    if !alive {
                        let stream = sound_stream(connection, app.clone(), channels);
                        sounds.insert(app.clone(), (channels, stream));
                    }
                    if let Some((_, s)) = sounds.get(&app) {
                        let _ = s.try_send(pcm);
                    }
                    shown
                }
                Fed::Picture { window, frame, keyframe, captured_us, bytes, shown } => {
                    let room = beside.a_picture(connection.max_datagram_size());
                    send_picture(connection, room, window, frame, keyframe, captured_us, &bytes);
                    shown
                }
                // One built before it knew the word does not hang up, nor one out of reach.
                Fed::Stopping(_told) => {
                    spatiand_stream::link::goodbye(connection, &mut control).await;
                    match connection.close_reason() {
                        Some(quinn::ConnectionError::ApplicationClosed(_)) => {
                            log::info!("host: the session was told this host is being stopped, and hung up")
                        }
                        _ => log::info!("host: the session was told this host is being stopped, and was hung up on"),
                    }
                    break;
                }
            };
            // Pictures were left out while there was no room for them: as if the session had missed them itself, which it would not
            // see of a window that stands still since.
            for window in shown.sent() {
                asks.message(&ClientMessage::WantKeyframe { window: spatiand_stream::WindowId(window.into()) });
            }
        }
    };
    tokio::pin!(writing);
    loop {
        tokio::select! {
            out = outbox.recv() => {
                let fed = match out {
                    None => break,
                    Some(ToSession::Control(message)) => {
                        let words = asks.told(message).into_iter().filter_map(|message| unsent.says(spatiand_stream::to_bytes(&message).ok()?));
                        words.for_each(|word| _ = feed.send(Fed::Word(word)));
                        None
                    }
                    Some(ToSession::Audio { app, channels, pcm }) => unsent.plays(pcm.len()).map(|shown| Fed::Sound { app, channels, pcm, shown }),
                    Some(ToSession::Video { window, frame, keyframe, captured_us, bytes }) => {
                        unsent.shows(window, keyframe, bytes.len()).map(|shown| Fed::Picture { window, frame, keyframe, captured_us, bytes, shown })
                    }
                    Some(ToSession::Stopping(told)) => Some(Fed::Stopping(told)),
                };
                if let Some(fed) = fed {
                    let _ = feed.send(fed);
                }
            }
            _ = &mut writing => break,
            // Datagrams from the session (a head's pose) are of no use here; read so they do not pile up.
            datagram = connection.read_datagram() => {
                if datagram.is_err() { break }
            }
            _ = connection.closed() => break,
        }
    }
    reading.abort();
    carrying.abort();
}

/// One application's sound, on a stream of its own, opened the first time it plays. A third of a
/// second may wait in the queue; past that the listener would be hearing the past, so what does
/// not fit is dropped.
fn sound_stream(connection: &quinn::Connection, app: String, channels: u16) -> tokio::sync::mpsc::Sender<Vec<u8>> {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(40);
    let connection = connection.clone();
    tokio::spawn(async move {
        let Ok(mut stream) = connection.open_uni().await else { return };
        // A gap in sound is heard and a late picture is only seen.
        let _ = stream.set_priority(10);
        let header = spatiand_stream::audio::AudioHeader {
            app: app.clone(),
            rate: spatiand_stream::audio::RATE,
            channels,
            coding: spatiand_stream::audio::Coding::Pcm,
        };
        if stream.write_all(&header.encode()).await.is_err() {
            return;
        }
        log::info!("sound: sending {app}");
        while let Some(pcm) = rx.recv().await {
            if stream.write_all(&pcm).await.is_err() {
                return;
            }
        }
        let _ = stream.finish();
    });
    tx
}

fn send_picture(connection: &quinn::Connection, room: usize, window: u16, frame: u32, keyframe: bool, captured_us: u64, bytes: &[u8]) {
    for (parts, part, chunk) in split(bytes, room) {
        let mut packet = Vec::with_capacity(room);
        Packet {
            window,
            flags: if keyframe { FLAG_KEYFRAME } else { 0 } | if part + 1 == parts { FLAG_LAST } else { 0 },
            frame,
            viewport: 0,
            parts,
            part,
            captured_us,
            payload: chunk,
        }
        .write(&mut packet);
        if connection.send_datagram(packet.into()).is_err() {
            // The congestion controller is full; the next picture is more use than the rest of this one.
            return;
        }
    }
}

/// Who hears what the connection numbered `serial` says as the session.
#[derive(Clone)]
struct Hears {
    callbacks: Callbacks,
    links: Links,
    serial: u64,
    /// What is pasted goes in pieces, either way, to an end that reads them; the app gives and takes it whole.
    pastes: Arc<Mutex<InPieces>>,
}

impl Hears {
    /// One message: the app's to read, but for those of links, which are taken in here. Of them the
    /// app is told only of a link that it is to open.
    fn message(&self, message: &ClientMessage) {
        if let ClientMessage::Clipboard(what) = message {
            let heard = self.pastes.lock().unwrap().hears(what.clone());
            return heard.into_iter().for_each(|what| self.callbacks.say(&to_app_json(&ClientMessage::Clipboard(what))));
        }
        match self.links.said(self.serial, message) {
            Said::Other => self.callbacks.say(&to_app_json(message)),
            Said::Taken => {}
            Said::Open(link) => self.callbacks.say(&link.to_app_json()),
        }
    }

    /// What the app says, as the session is to be told it: what is pasted there in pieces, if it reads them, as from a Linux
    /// host; and what is pasted here asked for so, or the device's keys wait behind it.
    fn told(&self, message: HostMessage) -> Vec<HostMessage> {
        match message {
            HostMessage::Clipboard(what) => self.pastes.lock().unwrap().says(what).into_iter().map(HostMessage::Clipboard).collect(),
            message => vec![message],
        }
    }
}

/// Read one thing the session opened a stream for.
async fn heard(mut stream: quinn::RecvStream, hears: Hears) {
    let mut first = Vec::new();
    while first.len() < 8 {
        let mut buffer = [0u8; 8];
        match stream.read(&mut buffer).await {
            Ok(Some(n)) => first.extend_from_slice(&buffer[..n]),
            Ok(None) | Err(_) => break,
        }
    }
    if first.len() >= 8 && first[..4] == spatiand_stream::CONTROL_MAGIC {
        listen_control(stream, first[4..].to_vec(), hears).await;
        return;
    }
    // The buddy's microphone: an endless stream, known by its magic, handed to the app a packet
    // at a time (`sp_host_on_voice`). Anything else is one message.
    if first.len() >= 8 && spatiand_stream::audio::AudioHeader::length(&first[..8].try_into().unwrap()).is_some() {
        voice(stream, &first).await;
        return;
    }
    if let Ok(rest) = stream.read_to_end(64 * 1024).await {
        first.extend_from_slice(&rest);
        if let Ok(message) = spatiand_stream::from_bytes::<ClientMessage>(&first) {
            hears.message(&message);
        }
    }
}

// MARK: the buddy's microphone

/// One piece of the buddy's voice: `coding` 0 for samples (signed 16-bit little-endian,
/// interleaved) and 1 for one whole Opus packet; a null `data` says the session stopped sending.
type VoiceFn = extern "C" fn(*mut c_void, i32, u32, u16, *const u8, usize);

/// Who hears the buddy's voice, if the app has said (`sp_host_on_voice`). One for the process:
/// there is one host in it, and what it is given is a device of this Mac's, not of a session's.
static VOICE: Mutex<Option<(usize, VoiceFn)>> = Mutex::new(None);

fn voice_heard(coding: i32, rate: u32, channels: u16, bytes: Option<&[u8]>) {
    let Some((user, heard)) = *VOICE.lock().unwrap() else { return };
    match bytes {
        Some(bytes) => heard(user as *mut c_void, coding, rate, channels, bytes.as_ptr(), bytes.len()),
        None => heard(user as *mut c_void, coding, rate, channels, std::ptr::null(), 0),
    }
}

/// The buddy's microphone, come up on a stream of its own (`spatiand_stream::audio`): the same
/// reading as the Linux host's (`spatiand-host`'s `net::listen`), with the app in the place of
/// that host's sound graph. Opus is not decoded here: the Mac's own decoder is the app's to use
/// (AudioToolbox), as the Linux host's is its FFmpeg's, and both are given the packets the
/// session's encoder made, whole and in order.
///
/// Only ever reached for a session that has been let in: a device still proving the code is
/// read by `prove`, which takes nothing but its pairing messages.
async fn voice(mut stream: quinn::RecvStream, first: &[u8]) {
    use spatiand_stream::audio::{AudioHeader, Coding, Packets, Samples};
    let Some(length) = AudioHeader::length(&first[..8].try_into().unwrap()) else { return };
    let mut body = first[8..].to_vec();
    while body.len() < length {
        let mut buffer = vec![0u8; length - body.len()];
        match stream.read(&mut buffer).await {
            Ok(Some(n)) => body.extend_from_slice(&buffer[..n]),
            Ok(None) | Err(_) => return,
        }
    }
    let rest = body.split_off(length);
    let Some(header) = AudioHeader::decode(&body) else {
        log::warn!("a session sent a sound stream with an unreadable header");
        return;
    };
    log::info!("microphone: {} at {} Hz x {}", header.app, header.rate, header.channels);
    let coding = match header.coding {
        Coding::Pcm => 0,
        Coding::Opus => 1,
    };
    let (mut packets, mut samples) = (Packets::default(), Samples::default());
    // False once the stream is not what it says it is: there is nothing to find one's place by.
    let mut put = |bytes: &[u8]| -> bool {
        if coding == 0 {
            voice_heard(0, header.rate, header.channels, Some(&samples.feed(bytes, header.channels)));
            return true;
        }
        packets.feed(bytes);
        loop {
            match packets.next() {
                Ok(None) => return true,
                Ok(Some(packet)) => voice_heard(1, header.rate, header.channels, Some(&packet)),
                Err(e) => {
                    log::warn!("microphone: {e}");
                    return false;
                }
            }
        }
    };
    let mut going = rest.is_empty() || put(&rest);
    let mut buffer = vec![0u8; 8192];
    while going {
        match stream.read(&mut buffer).await {
            Ok(Some(n)) => going = put(&buffer[..n]),
            Ok(None) | Err(_) => break,
        }
    }
    voice_heard(coding, header.rate, header.channels, None);
    log::info!("microphone: the session stopped sending");
}

async fn listen_control(mut stream: quinn::RecvStream, rest: Vec<u8>, hears: Hears) {
    const LARGEST: usize = spatiand_stream::link::MAX_CONTROL;
    let mut held = rest;
    let mut buffer = vec![0u8; 16 * 1024];
    loop {
        loop {
            if held.len() < 4 {
                break;
            }
            let length = u32::from_le_bytes(held[..4].try_into().unwrap()) as usize;
            if length > LARGEST {
                return;
            }
            if held.len() < 4 + length {
                break;
            }
            if let Ok(message) = spatiand_stream::from_bytes::<ClientMessage>(&held[4..4 + length]) {
                hears.message(&message);
            }
            held.drain(..4 + length);
        }
        match stream.read(&mut buffer).await {
            Ok(Some(n)) => held.extend_from_slice(&buffer[..n]),
            Ok(None) | Err(_) => return,
        }
    }
}

// MARK: the C interface

/// Start listening. Null if it could not.
#[no_mangle]
pub extern "C" fn sp_host_start(identity_dir: *const c_char, port: u16, user: *mut c_void, on_event: EventFn) -> *mut HostCore {
    if identity_dir.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: a NUL-terminated string, by the contract.
    let dir = PathBuf::from(unsafe { CStr::from_ptr(identity_dir) }.to_string_lossy().into_owned());
    match HostCore::start(dir, port, Callbacks::new(user as usize, on_event)) {
        Ok(core) => Box::into_raw(Box::new(core)),
        Err(e) => {
            log::error!("could not start the host: {e}");
            std::ptr::null_mut()
        }
    }
}

/// Stop: the session, if one is in, is told that this host is being stopped and given a moment to
/// hang up, two seconds at most ([`stopping`]); then the other hosts are told, and everything ends.
/// Nothing is said to the app from the moment this is called.
#[no_mangle]
pub extern "C" fn sp_host_stop(core: *mut HostCore) {
    if !core.is_null() {
        // SAFETY: from `sp_host_start`, freed once.
        let core = unsafe { Box::from_raw(core) };
        stopping(&core.callbacks, &core.out);
        // The other hosts are told now, and one of them holds SpatiPal's session from here.
        if let Some(minder) = &core.minder {
            minder.stop();
        }
        core.runtime.shutdown_background();
    }
}

/// The first of a stop: the app is told nothing more, as it is letting go of this host (that the
/// session left, which it would be told as it hangs up, among the rest); and the device, first of
/// all else, hears that this host is being stopped ([`stop_session`]). There it lets go of this
/// host's windows at once and says the host is stopping, where it waited out the link.
fn stopping(callbacks: &Callbacks, out: &UnboundedSender<ToSession>) {
    callbacks.hush();
    stop_session(out);
}

/// This host's fingerprint, in full. Free with `sp_free_string`.
#[no_mangle]
pub extern "C" fn sp_host_fingerprint(core: *mut HostCore) -> *mut c_char {
    // SAFETY: from `sp_host_start`, or null.
    let Some(core) = (unsafe { core.as_ref() }) else { return std::ptr::null_mut() };
    CString::new(core.identity.fingerprint().to_string()).map_or(std::ptr::null_mut(), CString::into_raw)
}

/// Say something to the session: a `HostMessage` as JSON.
#[no_mangle]
pub extern "C" fn sp_host_say(core: *mut HostCore, json: *const c_char) {
    // SAFETY: from `sp_host_start`, or null; and a NUL-terminated string.
    let (Some(core), false) = (unsafe { core.as_ref() }, json.is_null()) else { return };
    let text = unsafe { CStr::from_ptr(json) }.to_string_lossy().into_owned();
    match from_app_json(&text) {
        Ok(message) => core.say(message),
        Err(e) => log::warn!("the app said something that is not a host message: {e}"),
    }
}

/// One picture of one window: an Annex B access unit, parameter sets in front of a keyframe.
#[no_mangle]
pub extern "C" fn sp_host_video(core: *mut HostCore, window: u16, keyframe: i32, captured_us: u64, data: *const u8, length: usize) {
    // SAFETY: as above, and `length` readable bytes.
    let (Some(core), false) = (unsafe { core.as_ref() }, data.is_null()) else { return };
    let bytes = unsafe { std::slice::from_raw_parts(data, length) }.to_vec();
    core.video(window, keyframe != 0, captured_us, bytes);
}

/// A little of one application's sound: signed 16-bit little-endian samples, interleaved, at 48 kHz.
#[no_mangle]
pub extern "C" fn sp_host_audio(core: *mut HostCore, app: *const c_char, channels: u16, data: *const u8, length: usize) {
    // SAFETY: as above, a NUL-terminated name and `length` readable bytes.
    let (Some(core), false, false) = (unsafe { core.as_ref() }, data.is_null(), app.is_null()) else { return };
    let app = unsafe { CStr::from_ptr(app) }.to_string_lossy().into_owned();
    core.audio(app, channels, unsafe { std::slice::from_raw_parts(data, length) }.to_vec());
}

/// Who is given the buddy's microphone, when a session sends it (it does while this host has
/// said `Microphone { wanted: true }`): `coding` 0 with samples, signed 16-bit little-endian and
/// interleaved, or 1 with one whole Opus packet, at `rate` Hz and `channels` wide; a null `data`
/// when the session stops sending. Called on a thread of the core's own: copy and return. A null
/// `heard` is nobody.
#[no_mangle]
pub extern "C" fn sp_host_on_voice(user: *mut c_void, heard: Option<VoiceFn>) {
    *VOICE.lock().unwrap() = heard.map(|heard| (user as usize, heard));
}

/// How this host's limit is shared between the windows it is sending: `spatiand_stream::budget`,
/// the Linux host's own sum. `count` windows, each `widths[i]` by `heights[i]` pixels; `focused`
/// the index of the one the session's keys are in, or -1; each one's share is written to
/// `shares[i]`, in kbit/s.
#[no_mangle]
pub extern "C" fn sp_host_shares(
    ceiling_kbit: u32,
    widths: *const u32,
    heights: *const u32,
    count: usize,
    focused: i32,
    shares: *mut u32,
) {
    if widths.is_null() || heights.is_null() || shares.is_null() || count == 0 {
        return;
    }
    // SAFETY: three arrays of `count`, by the contract.
    let (widths, heights, out) = unsafe {
        (
            std::slice::from_raw_parts(widths, count),
            std::slice::from_raw_parts(heights, count),
            std::slice::from_raw_parts_mut(shares, count),
        )
    };
    let windows: Vec<(spatiand_stream::WindowId, (u32, u32))> =
        (0..count).map(|i| (spatiand_stream::WindowId(i as u32), (widths[i], heights[i]))).collect();
    let focused = usize::try_from(focused).ok().filter(|i| *i < count).map(|i| spatiand_stream::WindowId(i as u32));
    out.copy_from_slice(&spatiand_stream::budget::shares(ceiling_kbit, &windows, focused));
}

/// Whether a window's stream at `current` kbit/s is worth moving to `wanted`: the Linux host's
/// own rule (`spatiand_stream::budget::worth_changing`), so that a share that shifts a little
/// with every window opened is not a new rate every time.
#[no_mangle]
pub extern "C" fn sp_host_share_worth_changing(current: u32, wanted: u32) -> i32 {
    i32::from(spatiand_stream::budget::worth_changing(current, wanted))
}

/// How many clicks a press of the mouse is: 2 for a double click's second, 3 for a triple's third.
/// `count` and `last_ms` are the press before's (0 with none), `now_ms` is this one's, both **by the
/// device's own clock** (`ClientMessage::InputAt`), and `dx`, `dy` how far apart they are in the Mac's
/// points. By when they arrived, two clicks made 80 ms apart were two single ones whenever the link
/// held the second up -- what a Linux host's `EventClock` is for. That places events on the host's own
/// clock, which nothing here needs: the time between two of them is the same on either, across the
/// clock's wrap too, and one from before the last (another clock) is a click of its own.
#[no_mangle]
pub extern "C" fn sp_host_clicks(count: u32, last_ms: u32, now_ms: u32, dx: f64, dy: f64) -> u32 {
    const AGAIN_WITHIN_MS: u32 = 400;
    const AGAIN_WITHIN_POINTS: f64 = 6.0;
    let again = count > 0
        && now_ms.wrapping_sub(last_ms) < AGAIN_WITHIN_MS
        && dx.abs() < AGAIN_WITHIN_POINTS
        && dy.abs() < AGAIN_WITHIN_POINTS;
    if again { count.saturating_add(1) } else { 1 }
}

/// How many datagrams have come from the session so far, of any kind, 0 with nobody in: one a second at
/// least while its link is there. Looked at by whoever goes on doing something because of what the
/// device said last -- a key it holds down, repeated -- which its silence must end. From any thread.
#[no_mangle]
pub extern "C" fn sp_host_heard(core: *mut HostCore) -> u64 {
    // SAFETY: from `sp_host_start`, or null.
    unsafe { core.as_ref() }.map_or(0, |core| heard_of(&core.seat))
}

/// **An application on this Mac asks for a link to be opened** (`crate::links`): 1 if it was sent to
/// the device, where SpatiMesh opens it -- and 0 if it stays here, for the app to open, with why in
/// `why`, one line without the link, to be freed with `sp_free_string`. Whatever is wrong with the
/// call is a link that stays. `app` is what the device knows the asking application's windows by
/// (`Opened`'s `app`), empty or null for one that is not known; `asker` the facts of it, `SP_LINK_*`.
/// Decided at once, from any thread.
#[no_mangle]
pub extern "C" fn sp_host_open_link(core: *mut HostCore, url: *const c_char, app: *const c_char, asker: u32, why: *mut *mut c_char) -> i32 {
    let text = |text: *const c_char| {
        // SAFETY: null, or a NUL-terminated string.
        (!text.is_null()).then(|| unsafe { CStr::from_ptr(text) }.to_str().ok()).flatten()
    };
    // SAFETY: from `sp_host_start`, or null.
    let sent = match unsafe { core.as_ref() } {
        None => Err("this Mac is not a host".to_string()),
        // (One that is no text is no address, which is what an empty one is answered.)
        Some(core) => core.links.ask(text(url).unwrap_or_default(), text(app).unwrap_or_default(), Asker(asker), Instant::now()),
    };
    if !why.is_null() {
        let words = sent.as_ref().err().and_then(|why| CString::new(why.as_str()).ok());
        // SAFETY: somewhere to put a pointer, by the contract.
        unsafe { *why = words.map_or(std::ptr::null_mut(), CString::into_raw) };
    }
    i32::from(sent.is_ok())
}

/// A link as it may be written in a log: its scheme and host, or its scheme alone
/// (`spatiand_stream::control::link_for_log`). Free with `sp_free_string`.
#[no_mangle]
pub extern "C" fn sp_link_for_log(url: *const c_char) -> *mut c_char {
    // SAFETY: null, or a NUL-terminated string.
    let url = if url.is_null() { "".into() } else { unsafe { CStr::from_ptr(url) }.to_string_lossy() };
    CString::new(spatiand_stream::control::link_for_log(&url)).map_or(std::ptr::null_mut(), CString::into_raw)
}

/// Let a device that has never been here pair, or stop.
///
/// Opening makes a fresh code and returns it, `482913`, for the app to show at this Mac -- and
/// only there: it is never sent. The device's user types it; a device that proves it is let in
/// and written down, with nobody asked to say yes (`spatiand_stream::pairing`). Free the code
/// with `sp_free_string`. Closing, or a code that could not be made, returns null.
#[no_mangle]
pub extern "C" fn sp_host_open_pairing(core: *mut HostCore, open: i32) -> *mut c_char {
    // SAFETY: from `sp_host_start`, or null.
    let Some(core) = (unsafe { core.as_ref() }) else { return std::ptr::null_mut() };
    if open == 0 {
        *core.window.lock().unwrap() = None;
        core.gate.set_open(false);
        return std::ptr::null_mut();
    }
    let window = match Window::open(spatiand_stream::pairing::WINDOW) {
        Ok(window) => window,
        Err(e) => {
            log::error!("{e}");
            return std::ptr::null_mut();
        }
    };
    let code = CString::new(window.code()).ok();
    *core.window.lock().unwrap() = Some(window);
    core.gate.set_open(true);
    code.map(CString::into_raw).unwrap_or(std::ptr::null_mut())
}

/// Trust a device by its fingerprint, without it having to ask: for pairing in the other direction.
#[no_mangle]
pub extern "C" fn sp_host_trust(core: *mut HostCore, fingerprint: *const c_char) {
    // SAFETY: as above.
    let (Some(core), false) = (unsafe { core.as_ref() }, fingerprint.is_null()) else { return };
    let text = unsafe { CStr::from_ptr(fingerprint) }.to_string_lossy().into_owned();
    if let Ok(who) = text.parse::<Fingerprint>() {
        let list = {
            let mut list = core.paired.lock().unwrap();
            if !list.contains(&who) {
                list.push(who);
            }
            list.clone()
        };
        save_paired(&core.paired_path, &list);
        core.gate.set_paired(list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_stream::control::Clipboard;

    extern "C" fn said_to_nobody(_: *mut c_void, _: *const c_char) {}

    /// While pairing is open anyone can connect. One who has not proved the code takes nothing
    /// from the session that is in; a paired device coming in takes it over as before.
    #[test]
    fn a_stranger_who_has_not_proved_the_code_leaves_the_session_alone() {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let host = Identity::new().unwrap();
        let device = Identity::new().unwrap();
        let paired = Arc::new(Mutex::new(vec![device.fingerprint()]));
        let gate = Arc::new(Gate::new(vec![device.fingerprint()]));
        let window = Arc::new(Mutex::new(Some(Window::open(spatiand_stream::pairing::WINDOW).unwrap())));
        gate.set_open(true);
        let endpoint = {
            let _guard = runtime.enter();
            spatiand_stream::transport::server("127.0.0.1:0".parse().unwrap(), &host, Trust::Gate(gate.clone())).unwrap()
        };
        let address = endpoint.local_addr().unwrap();
        let (out, outbox) = unbounded_channel();
        let links = Links::new(out.downgrade());
        let callbacks = Callbacks::new(0, said_to_nobody);
        // Never written: only a device that proves the code is written down, and none does here.
        let nowhere = std::env::temp_dir().join("spatiand-test-host-paired-never-written.txt");
        runtime.spawn(serve(endpoint, outbox, callbacks, links, Seat::default(), host.fingerprint(), paired, nowhere, gate, window));

        let connect = |endpoint: &quinn::Endpoint| {
            runtime.block_on(async { endpoint.connect(address, "spatiand").unwrap().await.expect("connects") })
        };
        let closed_within = |connection: &quinn::Connection, ms: u64| {
            runtime.block_on(async {
                tokio::time::timeout(Duration::from_millis(ms), connection.closed()).await.ok()
            })
        };
        let own = {
            let _guard = runtime.enter();
            spatiand_stream::transport::client(&device, host.fingerprint()).unwrap()
        };
        let session = connect(&own);
        // In, and being served (nothing crosses until the app has something to say).
        assert!(closed_within(&session, 300).is_none(), "the paired device was not let in");

        let stranger = {
            let _guard = runtime.enter();
            spatiand_stream::transport::client_first_contact(&Identity::new().unwrap()).unwrap()
        };
        let knocking = connect(&stranger);
        assert!(closed_within(&session, 500).is_none(), "a stranger who proved nothing closed the session");
        // A second stranger hangs up the first and still takes nothing.
        let another = connect(&stranger);
        assert!(closed_within(&knocking, 5000).is_some(), "the first stranger was left waiting beside the second");
        assert!(closed_within(&session, 500).is_none(), "a second stranger closed the session");

        // The owner's own device coming in again takes over, with the code that says so.
        let again = connect(&own);
        match closed_within(&session, 5000) {
            Some(quinn::ConnectionError::ApplicationClosed(close)) => assert_eq!(close.error_code, CLOSE_TAKEN_OVER.into()),
            other => panic!("the session was not taken over: {other:?}"),
        }
        assert!(closed_within(&again, 300).is_none(), "the device that took over was not served");
        drop(another);
    }

    /// What the app is told, kept in the list `user` is.
    extern "C" fn kept(user: *mut c_void, text: *const c_char) {
        // SAFETY: a list that lives as long as the test process (`Rig::start`), and a C string.
        let told = unsafe { &*(user as *const Mutex<Vec<String>>) };
        told.lock().unwrap().push(unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned());
    }

    /// The host's network over the loopback, with one paired device and pairing open, and this test
    /// standing where the app does: what it posts goes in `out`, and what it is told is kept.
    struct Rig {
        runtime: tokio::runtime::Runtime,
        address: SocketAddr,
        host: Identity,
        device: Identity,
        out: UnboundedSender<ToSession>,
        callbacks: Callbacks,
        links: Links,
        seat: Seat,
        told: &'static Mutex<Vec<String>>,
    }

    impl Rig {
        fn start() -> Rig {
            let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
            let host = Identity::new().unwrap();
            let device = Identity::new().unwrap();
            let paired = Arc::new(Mutex::new(vec![device.fingerprint()]));
            let gate = Arc::new(Gate::new(vec![device.fingerprint()]));
            let window = Arc::new(Mutex::new(Some(Window::open(spatiand_stream::pairing::WINDOW).unwrap())));
            gate.set_open(true);
            let endpoint = {
                let _guard = runtime.enter();
                spatiand_stream::transport::server("127.0.0.1:0".parse().unwrap(), &host, Trust::Gate(gate.clone())).unwrap()
            };
            let address = endpoint.local_addr().unwrap();
            let (out, outbox) = unbounded_channel();
            let told: &'static Mutex<Vec<String>> = Box::leak(Box::new(Mutex::new(Vec::new())));
            let callbacks = Callbacks::new(told as *const Mutex<Vec<String>> as usize, kept);
            // Never written: only a device that proves the code is written down, and none does here.
            let nowhere = std::env::temp_dir().join("spatiand-test-host-paired-never-written.txt");
            let links = Links::new(out.downgrade());
            let seat = Seat::default();
            runtime.spawn(serve(endpoint, outbox, callbacks.clone(), links.clone(), seat.clone(), host.fingerprint(), paired, nowhere, gate, window));
            Rig { runtime, address, host, device, out, callbacks, links, seat, told }
        }

        /// How many times the app has been told something with `what` in it.
        fn count(&self, what: &str) -> usize {
            self.told.lock().unwrap().iter().filter(|t| t.contains(what)).count()
        }

        /// Until the app has been told `what` the `times`th time, five seconds at most.
        fn told_of(&self, what: &str, times: usize) -> bool {
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while self.count(what) < times {
                if std::time::Instant::now() > until {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            true
        }

        /// The paired device comes in from `runtime`, and is the session once the app is told so.
        fn paired_from(&self, runtime: &tokio::runtime::Runtime) -> (quinn::Endpoint, quinn::Connection) {
            let before = self.count("{\"attached\"");
            let endpoint = {
                let _guard = runtime.enter();
                spatiand_stream::transport::client(&self.device, self.host.fingerprint()).unwrap()
            };
            let connection = runtime.block_on(async { endpoint.connect(self.address, "spatiand").unwrap().await.expect("connects") });
            assert!(self.told_of("{\"attached\"", before + 1), "the paired device was not let in");
            (endpoint, connection)
        }

        fn paired_session(&self) -> (quinn::Endpoint, quinn::Connection) {
            self.paired_from(&self.runtime)
        }

        /// A device not paired comes in through the open gate, and is proving the code: with nobody
        /// in, once the app is told it has joined; beside a session, of which the app is told
        /// nothing, after a moment.
        fn stranger(&self, alone: bool) -> (quinn::Endpoint, quinn::Connection) {
            let before = self.count("\"known\":false");
            let endpoint = {
                let _guard = self.runtime.enter();
                spatiand_stream::transport::client_first_contact(&Identity::new().unwrap()).unwrap()
            };
            let connection = self.runtime.block_on(async { endpoint.connect(self.address, "spatiand").unwrap().await.expect("connects") });
            if alone {
                assert!(self.told_of("\"known\":false", before + 1), "the stranger was not heard of");
            } else {
                std::thread::sleep(Duration::from_millis(200));
            }
            (endpoint, connection)
        }

        /// The host's control stream as the device sees it, once something is on it.
        fn control(&self, connection: &quinn::Connection) -> Option<quinn::RecvStream> {
            self.runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(5), connection.accept_uni()).await.ok()?.ok()
            })
        }

        /// The next message on it; `None` as it ends.
        fn hear(&self, stream: quinn::RecvStream) -> Option<(HostMessage, quinn::RecvStream)> {
            self.runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(5), spatiand_stream::link::hear(stream)).await.ok()?
            })
        }

        /// The code it was closed with, if by the host and within five seconds.
        fn closed_with(&self, connection: &quinn::Connection) -> Option<u32> {
            let reason = self.runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(5), connection.closed()).await.ok()
            })?;
            match reason {
                quinn::ConnectionError::ApplicationClosed(closed) => Some(u64::from(closed.error_code) as u32),
                other => panic!("closed another way: {other}"),
            }
        }

        /// The host is stopped as the app stops it (`sp_host_stop`), on a thread of its own as the
        /// app's would be: how long that took, once it has.
        fn stop(&self) -> std::thread::JoinHandle<Duration> {
            let (callbacks, out) = (self.callbacks.clone(), self.out.clone());
            std::thread::spawn(move || {
                let started = std::time::Instant::now();
                stopping(&callbacks, &out);
                started.elapsed()
            })
        }
    }

    fn welcome() -> HostMessage {
        HostMessage::Welcome { version: spatiand_stream::VERSION, host: "littleotter".into(), reattached: false, reads_away: true }
    }

    /// As a Linux host (its `net.rs`): pictures and sound that a session does not take are left out past a bound, what it is told is
    /// not, and the app is asked for a whole picture once there is room again.
    #[test]
    fn a_session_that_takes_nothing_has_no_more_wait_for_it_than_may_and_goes_on_where_it_reads_again() {
        // How much of this process is in memory, without what it has let go of. (Of a Mac's this cannot be asked so.)
        #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
        let in_memory = || None::<usize>;
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        let in_memory = || {
            extern "C" {
                fn malloc_trim(pad: usize) -> std::ffi::c_int;
            }
            // SAFETY: glibc's own; nothing but free memory is given back to the system.
            unsafe { malloc_trim(0) };
            let pages = std::fs::read_to_string("/proc/self/statm").ok()?;
            pages.split(' ').nth(1)?.parse::<usize>().ok().map(|pages| pages * 4096)
        };
        let pasted = |n: u8, bytes| HostMessage::Clipboard(spatiand_stream::control::Clipboard::Data { mime_type: "image/png".into(), bytes: vec![n; bytes] });
        let rig = Rig::start();
        let (_endpoint, device) = rig.paired_session();
        rig.out.send(ToSession::Control(pasted(1, 6 << 20))).unwrap();
        let before = in_memory();
        for frame in 0..400 {
            rig.out.send(ToSession::Video { window: 7, frame, keyframe: frame == 0, captured_us: 0, bytes: vec![frame as u8; 1 << 20] }).unwrap();
            rig.out.send(ToSession::Audio { app: "film".into(), channels: 2, pcm: vec![1; 3840] }).unwrap();
        }
        rig.out.send(ToSession::Control(pasted(2, 1))).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        if let (Some(before), Some(now)) = (before, in_memory()) {
            assert!(now.saturating_sub(before) < 200 << 20, "{} MB wait", now.saturating_sub(before) >> 20);
        }
        assert_eq!(rig.count("WantKeyframe"), 0);
        let (first, stream) = rig.hear(rig.control(&device).unwrap()).unwrap();
        assert_eq!(first, pasted(1, 6 << 20));
        assert_eq!(rig.hear(stream).unwrap().0, pasted(2, 1));
        assert!(rig.told_of("WantKeyframe", 1), "a window that stands still since would stay as it was");
        assert!(device.close_reason().is_none());
    }

    /// What the app hears of the buddy's voice: a list of pieces, kept in the list `user` is.
    extern "C" fn voice_kept(user: *mut c_void, coding: i32, rate: u32, channels: u16, data: *const u8, length: usize) {
        assert_eq!((coding, rate, channels), (0, 48_000, 2));
        // SAFETY: a list that lives as long as the test process, and the bytes of this call.
        let heard = unsafe { &*(user as *const Mutex<Vec<Option<Vec<u8>>>>) };
        let piece = (!data.is_null()).then(|| unsafe { std::slice::from_raw_parts(data, length) }.to_vec());
        heard.lock().unwrap().push(piece);
    }

    /// **The voice of a device that cannot encode it stays a voice**: its samples come in pieces of any length, and the app is
    /// given whole ones.
    #[test]
    fn samples_of_the_buddys_voice_stay_in_step() {
        use spatiand_stream::audio::{AudioHeader, Coding};
        let heard: &'static Mutex<Vec<Option<Vec<u8>>>> = Box::leak(Box::default());
        sp_host_on_voice(heard as *const _ as *mut c_void, Some(voice_kept));
        let rig = Rig::start();
        let (_endpoint, device) = rig.paired_session();
        let header = AudioHeader { app: "microphone".into(), rate: 48_000, channels: 2, coding: Coding::Pcm };
        let voice: Vec<u8> = (0..200).collect();
        rig.runtime.block_on(async {
            let mut stream = device.open_uni().await.unwrap();
            stream.write_all(&header.encode()).await.unwrap();
            // (Each arrives by itself.)
            for piece in [&voice[..7], &voice[7..9], &voice[9..100], &voice[100..]] {
                tokio::time::sleep(Duration::from_millis(60)).await;
                stream.write_all(piece).await.unwrap();
            }
            stream.finish().unwrap();
        });
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while heard.lock().unwrap().last().is_none_or(|last| last.is_some()) {
            assert!(std::time::Instant::now() < until, "its end was not heard");
            std::thread::sleep(Duration::from_millis(5));
        }
        sp_host_on_voice(std::ptr::null_mut(), None);
        let heard: Vec<Vec<u8>> = heard.lock().unwrap().iter().flatten().cloned().collect();
        assert!(heard.len() > 1 && heard.iter().all(|piece| piece.len() % 4 == 0), "{heard:?}");
        assert_eq!(heard.concat(), voice);
    }

    /// **What is pasted of this Mac's goes in pieces to a device that asks for it so**, as from a Linux host: an application
    /// there may give a paste up that says nothing for a second. The app is asked, and answers whole.
    #[test]
    fn a_picture_copied_on_a_mac_goes_in_pieces_to_a_device_that_reads_them() {
        let rig = Rig::start();
        let (_endpoint, device) = rig.paired_session();
        let picture: Vec<u8> = (0..150_000u32).map(|n| (n % 251) as u8).collect();
        let data = || HostMessage::Clipboard(Clipboard::Data { mime_type: "image/png".into(), bytes: picture.clone() });
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let asks = |pieces| {
            let before = asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            rig.say(&device, ClientMessage::Clipboard(Clipboard::Want { mime_type: "image/png".into(), pieces }), || rig.count("\"Want\"") > before)
        };
        // One built before it could read them.
        asks(None);
        rig.out.send(ToSession::Control(data())).unwrap();
        let (said, mut stream) = rig.hear(rig.control(&device).unwrap()).unwrap();
        assert!(said == data());
        // Two at once, each with its own number; and what the app says for the second of them is said already.
        asks(Some(7));
        asks(Some(8));
        rig.out.send(ToSession::Control(data())).unwrap();
        rig.out.send(ToSession::Control(data())).unwrap();
        rig.out.send(ToSession::Control(welcome())).unwrap();
        for number in [7, 8] {
            let mut whole = Vec::new();
            loop {
                let (said, rest) = rig.hear(stream).unwrap();
                stream = rest;
                let HostMessage::Clipboard(Clipboard::Piece { pieces, bytes, more }) = said else { panic!("not in pieces") };
                assert_eq!(pieces, number);
                whole.extend(bytes);
                if !more {
                    break;
                }
            }
            assert!(whole == picture);
        }
        assert!(rig.hear(stream).unwrap().0 == welcome());
    }

    /// **What a Mac pastes of a device's is asked for in pieces, and its app is given it whole**: asked for whole, it went before
    /// the device's keys, and a key was down here until it had come.
    #[test]
    fn what_a_mac_pastes_of_a_devices_comes_in_pieces() {
        let rig = Rig::start();
        let (_endpoint, device) = rig.paired_session();
        let picture: Vec<u8> = (0..150_000u32).map(|n| (n % 251) as u8).collect();
        let want = HostMessage::Clipboard(Clipboard::Want { mime_type: "image/png".into(), pieces: None });
        rig.out.send(ToSession::Control(want)).unwrap();
        let said = rig.hear(rig.control(&device).unwrap()).unwrap().0;
        let HostMessage::Clipboard(Clipboard::Want { pieces: Some(number), .. }) = said else { panic!("{said:?}") };
        let (say, said) = unbounded_channel();
        rig.runtime.spawn(spatiand_stream::link::talk(device.clone(), said));
        for piece in spatiand_stream::clipboard::answer("image/png".into(), Some(number), picture.clone()) {
            say.send(ClientMessage::Clipboard(piece)).unwrap();
        }
        assert!(rig.told_of("\"Data\"", 1));
        assert_eq!(rig.count("\"Piece\""), 0);
        assert_eq!(rig.count(&base64::engine::general_purpose::STANDARD.encode(&picture)), 1);
    }

    /// What a Mac that is stopped says last, after what it said before, and what it waits for: as
    /// a Linux host (its `net.rs`, `a_host_that_is_stopped_tells_its_session_and_is_heard`).
    #[test]
    fn a_mac_host_that_is_stopped_tells_its_session_last_and_is_heard() {
        use spatiand_stream::link::GOODBYE;
        // With nobody to tell, at once.
        let rig = Rig::start();
        assert!(rig.stop().join().unwrap() < GOODBYE / 2, "with nobody in it waited");

        // Told after what was said before, and heard: the device hangs up, and nothing is waited out.
        let rig = Rig::start();
        let (_endpoint, device) = rig.paired_session();
        rig.out.send(ToSession::Control(welcome())).unwrap();
        let stopped = rig.stop();
        let (first, stream) = rig.hear(rig.control(&device).unwrap()).unwrap();
        let (last, _stream) = rig.hear(stream).unwrap();
        assert_eq!((first, last), (welcome(), HostMessage::Stopping));
        device.close(0u32.into(), b"heard");
        assert!(stopped.join().unwrap() < GOODBYE, "a device that hung up was waited for");

        // One built before it could be told goes on: it hears nothing after it, even what was
        // posted after, and is hung up on once the time is up -- and the stop waits no longer.
        let rig = Rig::start();
        let (_endpoint, older) = rig.paired_session();
        rig.out.send(ToSession::Control(welcome())).unwrap();
        let stopped = rig.stop();
        let (_, stream) = rig.hear(rig.control(&older).unwrap()).unwrap();
        let (last, stream) = rig.hear(stream).unwrap();
        assert_eq!(last, HostMessage::Stopping);
        rig.out.send(ToSession::Control(HostMessage::Catalog { apps: Vec::new() })).unwrap();
        assert!(rig.hear(stream).is_none(), "something was said after Stopping");
        assert_eq!(rig.closed_with(&older), Some(0));
        let waited = stopped.join().unwrap();
        assert!(waited >= GOODBYE / 2 && waited < GOODBYE * 2, "{waited:?}");
    }

    /// A device gone without a word -- out of reach, or switched off -- holds the stop a second, no
    /// more: it is told, nothing answers, and the host hangs up.
    #[test]
    fn a_mac_host_stopped_with_its_device_gone_without_a_word_waits_a_second_at_most() {
        use spatiand_stream::link::GOODBYE;
        let rig = Rig::start();
        // The device's end runs on a runtime of its own, ended once it is in: its connection is
        // still open there, and nothing reads it or answers.
        let theirs = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let (_endpoint, _connection) = rig.paired_from(&theirs);
        theirs.shutdown_background();
        let waited = rig.stop().join().unwrap();
        assert!(waited >= GOODBYE / 2 && waited < GOODBYE * 2, "{waited:?}");
    }

    /// What the app stops a held key's repeating by: a link with nothing said on it is still heard of
    /// within a second and a half, and one whose device is out of reach is not.
    #[test]
    fn a_device_out_of_reach_is_no_longer_heard_of_long_before_its_link_is_given_up() {
        const SILENT: Duration = Duration::from_millis(1500);
        let rig = Rig::start();
        assert_eq!(heard_of(&rig.seat), 0, "somebody was heard of with nobody in");
        let theirs = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let (_endpoint, _connection) = rig.paired_from(&theirs);
        std::thread::sleep(Duration::from_millis(200));
        for _ in 0..3 {
            let before = heard_of(&rig.seat);
            std::thread::sleep(SILENT);
            assert!(heard_of(&rig.seat) > before, "a quiet link that is there was not heard of");
        }
        theirs.shutdown_background();
        std::thread::sleep(Duration::from_millis(200));
        let before = heard_of(&rig.seat);
        std::thread::sleep(SILENT);
        assert_eq!(heard_of(&rig.seat), before);
        assert_eq!(rig.count("{\"left\""), 0, "its link was given up already");
    }

    /// With pairing open: one proving the code is not a session, and is told nothing; with only
    /// it there, the stop does not wait, and beside a session it is the session that is told.
    #[test]
    fn a_mac_host_stopped_while_a_device_proves_the_code_tells_only_the_session() {
        use spatiand_stream::link::GOODBYE;
        let rig = Rig::start();
        let (_endpoint, stranger) = rig.stranger(true);
        assert!(rig.stop().join().unwrap() < GOODBYE / 2, "with one proving the code and nobody in, it waited");

        let rig = Rig::start();
        let (_endpoint, device) = rig.paired_session();
        let (_endpoint, beside) = rig.stranger(false);
        let stopped = rig.stop();
        let (said, _stream) = rig.hear(rig.control(&device).unwrap()).unwrap();
        assert_eq!(said, HostMessage::Stopping);
        device.close(0u32.into(), b"heard");
        assert!(stopped.join().unwrap() < GOODBYE, "a device that hung up was waited for");
        let told = rig.runtime.block_on(async { tokio::time::timeout(Duration::from_millis(300), beside.accept_uni()).await });
        assert!(told.is_err(), "the one proving the code was told something");
        drop((stranger, beside));
    }

    /// From the moment it is stopped the app is told nothing more: it is letting go of what it gave
    /// to be told with. Not even that the session left, which a session that ends otherwise is.
    #[test]
    fn a_mac_host_that_is_stopped_tells_the_app_nothing_more() {
        let rig = Rig::start();
        let (_endpoint, device) = rig.paired_session();
        device.close(0u32.into(), b"bye");
        assert!(rig.told_of("{\"left\"", 1), "a session that ended was not said to have left");

        let (_endpoint, device) = rig.paired_session();
        let stopped = rig.stop();
        let (said, _stream) = rig.hear(rig.control(&device).unwrap()).unwrap();
        assert_eq!(said, HostMessage::Stopping);
        device.close(0u32.into(), b"heard");
        stopped.join().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(rig.count("{\"left\""), 1, "the app was told of the session after it was stopped");
    }

    /// An application on this Mac that waits for its sign-in on a port of its own, answering each
    /// connection's first line with it.
    fn sign_in_listener() -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let (port, taken) = (listener.local_addr().unwrap().port(), Arc::<std::sync::atomic::AtomicUsize>::default());
        let count = taken.clone();
        std::thread::spawn(move || {
            use std::io::{BufRead, Write};
            for mut stream in listener.incoming().flatten() {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut line = String::new();
                let _ = std::io::BufReader::new(&stream).read_line(&mut line);
                let _ = write!(stream, "signed in: {line}");
            }
        });
        (port, taken)
    }

    impl Rig {
        /// That device says something, and the host has taken it in once `done`.
        fn say(&self, connection: &quinn::Connection, message: ClientMessage, done: impl Fn() -> bool) {
            self.runtime.block_on(spatiand_stream::link::say(connection, &message)).expect("said");
            let until = Instant::now() + Duration::from_secs(5);
            while !done() {
                assert!(Instant::now() < until, "the host did not take in what the device said");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// The device says that it opens links, and that it says which it has. Sure once a link that
        /// may not cross stays for what it is, and no more for the session's sake.
        fn opens_links(&self, connection: &quinn::Connection) {
            self.say(connection, ClientMessage::Links { opens: true, says_had: true }, || {
                self.ask("http://localhost/").unwrap_err().contains("this computer's own")
            });
        }

        fn ask(&self, url: &str) -> Result<u32, String> {
            self.links.ask(url, "com.example.Mail", Asker(Asker::SHOWN), Instant::now())
        }

        /// A way-back stream to `port` from `connection` with one line sent: what comes back before
        /// it ends, or `None` if it is closed unanswered.
        fn way_back(&self, connection: &quinn::Connection, port: u16, line: &str) -> Option<String> {
            self.two_way(connection, &[&spatiand_stream::way_back::header(port)[..], line.as_bytes()].concat())
        }

        fn two_way(&self, connection: &quinn::Connection, bytes: &[u8]) -> Option<String> {
            self.runtime.block_on(async {
                let (mut send, mut recv) = connection.open_bi().await.ok()?;
                send.write_all(bytes).await.ok()?;
                let _ = send.finish();
                let read = tokio::time::timeout(Duration::from_secs(5), recv.read_to_end(1 << 16)).await;
                read.expect("it was neither answered nor closed").ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            })
        }

        /// The links the app has been told to open here: which application's, and why.
        fn to_open(&self, url: &str) -> Vec<(String, String)> {
            let told = self.told.lock().unwrap();
            let links = told.iter().filter_map(|t| serde_json::from_str::<Value>(t).ok()?.get("link").cloned());
            links
                .filter(|link| json_str(link, "/url") == Some(url))
                .map(|link| (json_str(&link, "/app").unwrap().into(), json_str(&link, "/why").unwrap().into()))
                .collect()
        }
    }

    /// The whole way of a link from a Mac to a device and its sign-in's way back, and of the link
    /// itself where the buddy wants it opened at the Mac.
    #[test]
    fn a_link_goes_to_the_device_and_its_sign_in_comes_back_to_this_mac() {
        let rig = Rig::start();
        let (_endpoint, device) = rig.paired_session();
        let (port, taken) = sign_in_listener();
        let url = format!("https://login.example.com/?code=SECRET&redirect_uri=http://localhost:{port}/cb");
        assert!(rig.ask(&url).unwrap_err().contains("opens no links"), "one that has said nothing of links was sent one");
        rig.opens_links(&device);
        let id = rig.ask(&url).unwrap();
        let (said, stream) = rig.hear(rig.control(&device).unwrap()).unwrap();
        assert!(said == HostMessage::OpenLink { id, app: "com.example.Mail".into(), url: url.clone(), back: vec![port] });
        assert_eq!(rig.way_back(&device, port, "GET /cb HTTP/1.0\n").as_deref(), Some("signed in: GET /cb HTTP/1.0\n"));
        assert_eq!(rig.way_back(&device, port, "again\n").as_deref(), Some("signed in: again\n"));
        assert_eq!(taken.load(std::sync::atomic::Ordering::SeqCst), 2);

        // "Open link on computer": told to the app, and its way back closed.
        assert!(rig.to_open(&url).is_empty());
        rig.say(&device, ClientMessage::LinkHere { id }, || !rig.to_open(&url).is_empty());
        assert_eq!(rig.to_open(&url), [("com.example.Mail".to_string(), "asked".to_string())]);
        assert_eq!(rig.way_back(&device, port, "x\n"), None);
        // One the host does not keep is answered on the device's card.
        rig.runtime.block_on(spatiand_stream::link::say(&device, &ClientMessage::LinkHere { id })).unwrap();
        let (said, _stream) = rig.hear(stream).unwrap();
        assert!(matches!(said, HostMessage::Notice { text } if text.contains("no longer kept")));
        // The app hears of links nothing else, and none under what it prints.
        assert_eq!(rig.count("\"said\""), 0);
        assert_eq!(rig.count("SECRET"), 1);
    }

    #[test]
    fn a_way_back_nobody_was_offered_is_closed_unanswered() {
        let rig = Rig::start();
        let (_first_endpoint, first) = rig.paired_session();
        let (port, taken) = sign_in_listener();
        assert_eq!(rig.way_back(&first, port, "x\n"), None, "a port nobody offered");
        assert_eq!(rig.two_way(&first, b"SPctnot a way back"), None);
        rig.opens_links(&first);
        rig.ask(&format!("https://login.example.com/?redirect_uri=http://localhost:{port}/cb")).unwrap();
        // The same device comes in anew and takes over: another connection, which was offered nothing.
        let (_endpoint, second) = rig.paired_session();
        assert_eq!(rig.way_back(&second, port, "x\n"), None, "a port offered to the session before");
        assert_eq!(taken.load(std::sync::atomic::Ordering::SeqCst), 0, "something reached the application");
    }

    #[test]
    fn a_link_the_device_never_had_is_the_apps_to_open_as_the_session_ends() {
        let rig = Rig::start();
        let (_endpoint, device) = rig.paired_session();
        rig.opens_links(&device);
        let (had, lost) = ("https://example.com/had?code=SECRET", "https://example.com/lost?code=SECRET");
        let id = rig.ask(had).unwrap();
        rig.ask(lost).unwrap();
        rig.say(&device, ClientMessage::LinkHad { id }, || rig.links.has(id));
        // Taken over: the next one says for itself whether it opens links.
        let (_endpoint, second) = rig.paired_session();
        assert_eq!(rig.to_open(lost), [("com.example.Mail".to_string(), "unheard".to_string())]);
        assert!(rig.to_open(had).is_empty());
        assert!(rig.ask(had).is_err());
        // A Mac that is stopped opens nothing more: what waits at the device is the device's own.
        rig.opens_links(&second);
        let waits = "https://example.com/waits?code=SECRET";
        rig.ask(waits).unwrap();
        let stopped = rig.stop();
        let (_, stream) = rig.hear(rig.control(&second).unwrap()).unwrap();
        assert!(matches!(rig.hear(stream), Some((HostMessage::Stopping, _))), "what was sent before it was stopped is not all that was said");
        second.close(0u32.into(), b"heard");
        stopped.join().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(rig.to_open(waits).is_empty(), "the app was told of a link after it was stopped");
    }

    #[test]
    fn the_app_asks_with_c_strings_and_whatever_is_wrong_with_them_is_a_link_that_stays() {
        let url = CString::new("https://user:SECRET@example.com/SECRET").unwrap();
        let mut why = std::ptr::null_mut();
        assert_eq!(sp_host_open_link(std::ptr::null_mut(), url.as_ptr(), std::ptr::null(), 0, &mut why), 0);
        assert_eq!(taken_string(why), "this Mac is not a host");
        assert_eq!(sp_host_open_link(std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), 0, std::ptr::null_mut()), 0);
        assert_eq!(taken_string(sp_link_for_log(url.as_ptr())), "https://example.com");
        assert_eq!(taken_string(sp_link_for_log(std::ptr::null())), "an address with no scheme");
    }

    fn taken_string(text: *mut c_char) -> String {
        assert!(!text.is_null());
        // SAFETY: one this library made, freed once.
        unsafe { CString::from_raw(text) }.into_string().unwrap()
    }

    #[test]
    fn a_catalogue_with_an_icon_crosses_as_json_and_comes_back_a_host_message() {
        let icon = base64::engine::general_purpose::STANDARD.encode([137u8, 80, 78, 71]);
        let text = json!({ "Catalog": { "apps": [
            { "id": "com.apple.Safari", "name": "Safari", "exec": "open", "icon_png": icon }
        ]}})
        .to_string();
        let message = from_app_json(&text).expect("a catalogue");
        match message {
            HostMessage::Catalog { apps } => {
                assert_eq!(apps.len(), 1);
                assert_eq!(apps[0].icon_png.as_deref(), Some(&[137u8, 80, 78, 71][..]));
            }
            other => panic!("not a catalogue: {other:?}"),
        }
    }

    #[test]
    fn a_window_opening_is_written_the_way_the_session_reads_it() {
        let text = json!({ "Opened": { "window": 3, "app": "Safari", "title": "Home", "width": 1280, "height": 800, "parent": null }}).to_string();
        assert!(matches!(from_app_json(&text), Ok(HostMessage::Opened(_))));
    }

    #[test]
    fn what_a_session_says_reaches_the_app_with_bytes_as_base64() {
        let said = ClientMessage::Clipboard(spatiand_stream::control::Clipboard::Data { mime_type: "image/png".into(), bytes: vec![1, 2, 3] });
        let json = to_app_json(&said);
        assert_eq!(json.pointer("/said/Clipboard/Data/bytes").and_then(Value::as_str), Some("AQID"));
    }

    #[test]
    fn the_paired_list_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("spatiand-paired-{}", std::process::id()));
        let path = dir.join("host-paired.txt");
        let who = Fingerprint([7; 32]);
        save_paired(&path, &[who]);
        assert_eq!(load_paired(&path), vec![who]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_limit_is_shared_as_the_linux_host_shares_it() {
        // A world being used beside a small window: most of the limit, and the other its floor.
        let (widths, heights) = ([3840u32, 1280], [1080u32, 720]);
        let mut shares = [0u32; 2];
        sp_host_shares(25_000, widths.as_ptr(), heights.as_ptr(), 2, 0, shares.as_mut_ptr());
        let windows = [(spatiand_stream::WindowId(0), (3840, 1080)), (spatiand_stream::WindowId(1), (1280, 720))];
        assert_eq!(shares.to_vec(), spatiand_stream::budget::shares(25_000, &windows, Some(spatiand_stream::WindowId(0))));
        assert!(shares[0] > 21_000, "{shares:?}");
        // Nobody's keys: by pixels alone. And an index that is no window's is nobody's.
        sp_host_shares(25_000, widths.as_ptr(), heights.as_ptr(), 2, 7, shares.as_mut_ptr());
        assert_eq!(shares.to_vec(), spatiand_stream::budget::shares(25_000, &windows, None));
        assert_eq!(sp_host_share_worth_changing(20_000, 22_000), 0);
        assert_eq!(sp_host_share_worth_changing(12_500, 25_000), 1);
    }

    #[test]
    fn two_clicks_are_a_double_click_by_the_devices_clock_whenever_they_arrive() {
        // The first of all, then one 80 ms after it in the same place, and a third.
        assert_eq!(sp_host_clicks(0, 0, 100, 0.0, 0.0), 1);
        assert_eq!(sp_host_clicks(1, 1_000, 1_080, 2.0, -3.0), 2);
        assert_eq!(sp_host_clicks(2, 1_080, 1_200, 0.0, 0.0), 3);
        // Too late, or somewhere else: a click of its own.
        assert_eq!(sp_host_clicks(1, 1_000, 1_400, 0.0, 0.0), 1);
        assert_eq!(sp_host_clicks(1, 1_000, 1_080, 6.0, 0.0), 1);
        assert_eq!(sp_host_clicks(1, 1_000, 1_080, 0.0, -9.0), 1);
        // The device's clock wraps between the two; and one that begins anew is another clock.
        assert_eq!(sp_host_clicks(1, u32::MAX - 20, 60, 0.0, 0.0), 2);
        assert_eq!(sp_host_clicks(1, 9_000_000, 300, 0.0, 0.0), 1);
    }

    #[test]
    fn the_app_reads_when_a_device_did_something_and_that_its_pointer_left() {
        let window = spatiand_stream::WindowId(3);
        let input = spatiand_stream::Input::Button { button: 0x110, pressed: true };
        let press = to_app_json(&ClientMessage::InputAt { window, input, time_ms: 4_000_000_000 });
        assert_eq!(press.pointer("/said/InputAt/time_ms").and_then(Value::as_u64), Some(4_000_000_000));
        assert_eq!(press.pointer("/said/InputAt/input/Button/button").and_then(Value::as_u64), Some(0x110));
        let left = to_app_json(&ClientMessage::InputAt { window, input: spatiand_stream::Input::Leave, time_ms: 5 });
        assert_eq!(json_str(&left, "/said/InputAt/input"), Some("Leave"));
    }

    #[test]
    fn the_app_is_told_what_a_session_asks_of_a_host_like_any_other() {
        // What the Mac's host acts on since 2026-12-06, as the app reads them.
        let pad = ClientMessage::Pad(spatiand_stream::Pad { buttons: 3, dpad: 1, left: (0.5, -0.5), ..Default::default() });
        let json = to_app_json(&pad);
        assert_eq!(json.pointer("/said/Pad/buttons").and_then(Value::as_u64), Some(3));
        assert_eq!(json.pointer("/said/Pad/left/0").and_then(Value::as_f64), Some(0.5));
        assert_eq!(json.pointer("/said/Pad/extra").and_then(Value::as_array).map(Vec::len), Some(4));
        let quit = to_app_json(&ClientMessage::ForceQuit { app: "com.apple.Safari".into() });
        assert_eq!(json_str(&quit, "/said/ForceQuit/app"), Some("com.apple.Safari"));
        assert_eq!(to_app_json(&ClientMessage::Detach).pointer("/said").and_then(Value::as_str), Some("Detach"));
        let hello = to_app_json(&ClientMessage::Hello {
            version: spatiand_stream::VERSION,
            codecs: vec![spatiand_stream::Codec::H265],
            max_size: (3840, 2160),
            refresh_mhz: 72_000,
            session: String::new(),
        });
        assert_eq!(hello.pointer("/said/Hello/refresh_mhz").and_then(Value::as_u64), Some(72_000));
        // And what it says back when an application here listens.
        let wanted = from_app_json(&json!({ "Microphone": { "wanted": true } }).to_string());
        assert!(matches!(wanted, Ok(HostMessage::Microphone { wanted: true })), "{wanted:?}");
    }

    fn json_str<'a>(value: &'a Value, at: &str) -> Option<&'a str> {
        value.pointer(at).and_then(Value::as_str)
    }

    #[test]
    fn a_stream_announcement_is_understood() {
        let text = json!({ "Stream": { "window": 1, "codec": "H265", "width": 594, "height": 421, "eyes": "mono" }}).to_string();
        let message = from_app_json(&text);
        assert!(matches!(message, Ok(HostMessage::Stream { .. })), "{message:?}");
    }
}
