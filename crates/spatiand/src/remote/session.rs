//! One host, on one thread: the link, the decoders and the windows they feed.
//!
//! The loop here is deliberately plain. It polls the network, decodes whatever arrived, and
//! hands the pictures to surfaces; nothing in it waits for anything else. What keeps it honest
//! is the two rules at the bottom of it:
//!
//! * **Decode every frame; show only the newest.** A compressed frame is not a picture, it is
//!   the *difference* from the one before, so skipping one to save time corrupts every frame
//!   after it until the next keyframe. This loop once did exactly that — "the newest frame
//!   wins" applied to frames still to be decoded — and the result was a window of flat grey
//!   with faint blocks in it: what an HEVC decoder draws when every frame is a change to a
//!   reference it never had. It passed for a buffer-sharing fault for a whole day, because the
//!   one picture ever read back to check was the first, which is a keyframe. What may be
//!   skipped is *showing* a picture that a newer one has already overtaken.
//! * **Never feed a decoder a frame with a hole in it**, or anything after one. A missing piece
//!   loses its frame and asks the host for a keyframe, and until that keyframe arrives nothing
//!   is decoded at all: the window keeps its last good picture rather than a broken new one.

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use spatiand_stream::control::Clipboard;
use spatiand_stream::link::{hear, in_a_line, resolve};
use spatiand_stream::video::{Arrival, Packet, Reassembler};
use spatiand_stream::{ClientMessage, Codec, Fingerprint, HostMessage, Identity, WindowId};
use spatiand_video::{Converter, Decoder};
use tokio::sync::mpsc::UnboundedReceiver;
use wayland_client::EventQueue;

use super::client::{self, Client, Told};
use super::{Command, HostView, Link, RemoteApp};

/// Which host to show, and how to reach it.
#[derive(Debug, Clone)]
pub struct Config {
    /// What to connect to: a name or address, with a port.
    pub host: String,
    /// The host's certificate, from `spatiand-host --fingerprint`.
    pub fingerprint: Fingerprint,
    /// Where this session keeps its own identity, so a host only has to pair with it once.
    pub identity_dir: std::path::PathBuf,
    pub render_node: String,
    /// Started as soon as the link is up. Empty means "show whatever the host already has".
    pub launch: Vec<String>,
    /// Whether this session will send its microphone when a host asks for one. See
    /// [`super::microphone`].
    pub microphone: bool,
    /// Not connected to until the buddy asks. See `RemoteHost::on_demand`.
    pub on_demand: bool,
}

/// One remote window's decoder and its conversion, made when the host says what it is sending.
struct Stream {
    decoder: Decoder,
    converter: Option<Converter>,
    /// Every frame that has arrived and not been decoded yet, oldest first. All of them get
    /// decoded; see the module notes.
    queue: std::collections::VecDeque<(u64, Vec<u8>)>,
    /// Something was lost, so nothing can be decoded correctly until a keyframe arrives.
    broken: bool,
    /// The number the next frame should carry. The host numbers each window's frames one
    /// after another, so a frame carrying any other number means one went missing whole —
    /// every piece lost, which the reassembler cannot see, since it never heard of it.
    expected: Option<u32>,
    /// Frames found missing that way.
    gaps: u64,
    /// When a keyframe was last asked for, so a stream waiting for one keeps asking.
    asked: Option<Instant>,
    /// The newest decoded picture, not yet shown because the compositor had no room. Kept so
    /// a window that goes still still ends on its last frame.
    unshown: Option<spatiand_video::Picture>,
    /// Pictures decoded and never shown, because a newer one overtook them.
    dropped: u64,
    /// Frames thrown away undecoded while waiting for a keyframe.
    skipped: u64,
    shown: u64,
    /// Which viewport each recent frame was drawn for, by the capture time the host stamped on it
    /// -- the key that comes back with the decoded picture. Zero means the host did not say.
    viewports: std::collections::VecDeque<(i64, u32)>,
}

/// How many parts said of a window's pictures wait for their pictures at most: see `parts`.
const PARTS_WAITING: usize = 32;

/// How many recent viewports and frames are remembered for matching a picture to its head: at the
/// glasses' rate, several seconds, far longer than anything is in flight.
const REMEMBERED: usize = 512;

/// How often a window being dragged may tell the host its new size.
const RESIZE_EVERY: Duration = Duration::from_millis(150);

/// How many frames may wait to be decoded before it is cheaper to start again from a
/// keyframe. Half a second at the glasses' rate: beyond that the buddy is watching the past.
const BACKLOG: usize = 36;

/// How long a connected host may say nothing at all before an application of its that is the
/// room is hidden.
///
/// Nothing at all means not a packet: the head's pose goes out every frame and the host
/// acknowledges it, and both ends prove a quiet link is alive every second, so a host that is
/// there is never silent for this long even with nothing to draw. The link itself is only
/// given up after `IDLE_TIMEOUT_MS`, fifteen seconds, which is right for windows -- a stall
/// that is going to end should not close them -- and far too long to stand inside a world that
/// stopped moving while the head did. So the room goes first, and comes back by itself.
pub(super) const QUIET_AFTER: Duration = Duration::from_secs(3);
/// How often the link's counters are read for that.
const QUIET_CHECK: Duration = Duration::from_millis(250);

/// What a remote window's title bar says: what the application calls it, and which computer
/// it is on — a browser here and a browser there are otherwise indistinguishable. Of a long title
/// it is the title that is cut, not the computer's name after it.
fn window_title(view: &Mutex<HostView>, app: &str, title: &str) -> String {
    let (host, name) = view
        .lock()
        .map(|v| {
            (
                v.name.clone(),
                v.apps.iter().find(|a| a.id == app).map(|a| a.name.clone()),
            )
        })
        .unwrap_or((None, None));
    let what = if title.trim().is_empty() {
        name.unwrap_or_else(|| app.to_string())
    } else {
        title.trim().to_string()
    };
    match host {
        Some(host) => {
            let host = format!(" — {host}");
            client::cut(&what, client::STRING_MOST.saturating_sub(host.len())) + &host
        }
        None => what,
    }
}

/// What a host calls itself, as it goes on its windows' titles, its tab and into the log: as when it
/// was paired with (`spatiand_stream::link::pair`), one line and no more of it than a name is. `None`
/// for a host that calls itself nothing, which is known by its address.
fn host_name(said: &str) -> Option<String> {
    Some(in_a_line(said, 100)).filter(|name| !name.is_empty())
}

/// What a host says of its clipboard, without the forms that cannot be offered to an application in
/// the room: a name too long for a message to it ended that application, and one with a zero in it
/// the room. A form is nothing under a part of its name, so it is left out whole.
fn offerable(mut what: Clipboard) -> Clipboard {
    if let Clipboard::Offer { mime_types, .. } = &mut what {
        mime_types.retain(|form| form.len() <= client::STRING_MOST && !form.contains('\0'));
    }
    what
}

/// Why a connection ended.
enum Ended {
    /// The session is closing; do not come back.
    Stopped,
    /// The link went. Try again.
    Lost(String),
    /// The host answered and would not have this headset.
    Refused(String),
    /// The compositor side is gone, so there is nothing to show windows on.
    NoCompositor(String),
    /// Another device took this host's windows over. Not tried again until the buddy starts
    /// one of its applications here, which takes them back.
    TakenOver,
}

/// Whether the host closed this link because another device took its windows.
fn taken_over(connection: &quinn::Connection) -> bool {
    matches!(
        connection.close_reason(),
        Some(quinn::ConnectionError::ApplicationClosed(ref closed))
            if closed.error_code == spatiand_stream::transport::CLOSE_TAKEN_OVER.into()
    )
}

/// Keep a host's windows in the room for as long as the session runs.
///
/// **Reconnects for ever**, with a growing pause. A host that is asleep, rebooting or out of
/// range is the normal case for something that runs on another machine, and the buddy should
/// not have to do anything for its windows to come back when it does: its applications never
/// stopped, so neither should this.
pub fn run(
    stream: UnixStream,
    config: Config,
    stop: Arc<AtomicBool>,
    view: Arc<Mutex<HostView>>,
    mut commands: UnboundedReceiver<Command>,
) {
    let (mut client, mut queue) = match Client::new(stream) {
        Ok(pair) => pair,
        Err(e) => {
            log::error!("remote: {e}");
            return;
        }
    };

    let identity = match Identity::load_or_create(&config.identity_dir) {
        Ok(identity) => identity,
        Err(e) => {
            log::error!("remote: {e}");
            return;
        }
    };
    log::info!(
        "remote: this session is {}, looking for {}",
        identity.fingerprint().short(),
        config.host
    );

    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            log::error!("remote: could not start a network runtime: {e}");
            return;
        }
    };

    let set = |link: Link| {
        if let Ok(mut v) = view.lock() {
            v.link = link;
        }
    };

    runtime.block_on(async {
        let mut pause = Duration::from_secs(1);
        let mut last_said = String::new();
        // An application asked for while another device had the windows: started once they
        // are back here.
        let mut launch_first: Option<String> = None;
        if config.on_demand {
            set(Link::Offline(super::NOT_ASKED_FOR.into()));
            loop {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                    command = commands.recv() => match command {
                        Some(Command::Launch(app)) => {
                            launch_first = Some(app).filter(|a| !a.is_empty());
                            break;
                        }
                        None => return,
                        _ => {}
                    }
                }
                if let Err(e) = client::pump(&mut client, &mut queue) {
                    log::error!("remote: {e}");
                    return;
                }
            }
        }
        while !stop.load(Ordering::Relaxed) {
            set(Link::Connecting);
            let ended = match connect(&identity, &config).await {
                Ok((endpoint, connection)) => {
                    log::info!("remote: connected to {}", config.host);
                    pause = Duration::from_secs(1);
                    last_said.clear();
                    let ended = serve(
                        &connection,
                        &config,
                        &mut client,
                        &mut queue,
                        &stop,
                        &view,
                        &mut commands,
                        launch_first.take(),
                    )
                    .await;
                    super::links_let_go(&config.host, &view);
                    let ended = match ended {
                        Ended::Lost(_) if taken_over(&connection) => Ended::TakenOver,
                        ended => ended,
                    };
                    connection.close(0u32.into(), b"session ended");
                    // Sent by a task of the connection's own, which has no turn left where this thread
                    // ends now: the host then held the session for the fifteen seconds it takes to find
                    // that a silent one is gone, and what waited here was opened there that much later.
                    if matches!(ended, Ended::Stopped | Ended::NoCompositor(_)) {
                        let _ = tokio::time::timeout(Duration::from_millis(200), endpoint.wait_idle()).await;
                    }
                    ended
                }
                Err(e) => Ended::Lost(e),
            };
            client.close_all();
            // What the host was offering goes from the list of windows with the link, however it
            // ended (lost, refused, taken over, the host forgotten): nobody is there to show one
            // that is chosen, and a host that comes back says again what it has.
            super::offered_gone(&config.host, None);
            // Its links' rows too: nobody is there to open one. (Their ways back went with the
            // connection.)
            super::links::host_gone(&config.host);
            // And it is not waited for to be unlocked: nobody is there to say it has been.
            super::held_gone(&config.host);
            if let Ok(mut v) = view.lock() {
                v.quiet = false;
                v.held = None;
                // A host gone mid-rumble never says stop, and the motors run until told.
                v.rumble = Some((0, 0));
            }
            let reason = match ended {
                Ended::Stopped => break,
                Ended::NoCompositor(e) => {
                    log::error!("remote: {e}");
                    return;
                }
                Ended::Refused(reason) => {
                    set(Link::Refused(reason.clone()));
                    reason
                }
                Ended::Lost(reason) => {
                    set(Link::Offline(reason.clone()));
                    reason
                }
                Ended::TakenOver => {
                    log::info!(
                        "remote {}: another device took the windows; starting one of its \
                         applications here takes them back",
                        config.host
                    );
                    set(Link::Offline("another device has these windows".into()));
                    last_said.clear();
                    // Until the buddy asks. Coming back by itself would take the windows
                    // from the device now being used, which would take them back in turn.
                    loop {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                            command = commands.recv() => match command {
                                Some(Command::Launch(app)) => {
                                    log::info!("remote {}: taking the windows back for {app}", config.host);
                                    launch_first = Some(app).filter(|a| !a.is_empty());
                                    break;
                                }
                                None => return,
                                _ => {}
                            }
                        }
                        if let Err(e) = client::pump(&mut client, &mut queue) {
                            log::error!("remote: {e}");
                            return;
                        }
                    }
                    pause = Duration::from_secs(1);
                    continue;
                }
            };
            // Said once per reason, not once per attempt: a host that is off for a night would
            // otherwise write a line every twenty seconds until morning.
            if reason != last_said {
                log::info!("remote {}: {reason}; will keep trying", config.host);
                last_said = reason;
            }

            // Wait, still answering the compositor — an unanswered client is one it may decide
            // has hung — and still hearing the launcher. **An application asked for while the
            // host is not connected is tried for at once**, and started when the host answers:
            // the buddy pressing its bubble again is the buddy saying it is there now, and
            // waiting out the rest of a twenty-second pause first looked like a press that did
            // nothing. If it still does not answer, its tab in the launcher says so.
            let until = Instant::now() + pause;
            let mut asked = false;
            while Instant::now() < until && !stop.load(Ordering::Relaxed) && !asked {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                    command = commands.recv() => match command {
                        Some(Command::Launch(app)) => {
                            log::info!("remote {}: asked for; trying it again now", config.host);
                            launch_first = Some(app).filter(|a| !a.is_empty());
                            asked = true;
                        }
                        Some(Command::ForceQuit(app)) => {
                            log::info!(
                                "remote: cannot reach {app}: {} is not connected",
                                config.host
                            );
                        }
                        _ => {}
                    }
                }
                if let Err(e) = client::pump(&mut client, &mut queue) {
                    log::error!("remote: {e}");
                    return;
                }
            }
            pause = if asked { Duration::from_secs(1) } else { (pause * 2).min(Duration::from_secs(20)) };
        }
    });
}

/// One connection, from hello to whatever ends it.
async fn serve(
    connection: &quinn::Connection,
    config: &Config,
    client: &mut Client,
    queue: &mut EventQueue<Client>,
    stop: &AtomicBool,
    view: &Mutex<HostView>,
    commands: &mut UnboundedReceiver<Command>,
    launch_first: Option<String>,
) -> Ended {
    let mut streams: HashMap<u32, Stream> = HashMap::new();
    // The head and eyes this session has told the host, newest last: a picture comes back naming
    // one of them, and showing it turned by the difference is what keeps the world still.
    let mut heads: std::collections::VecDeque<(u32, [f32; 4])> = Default::default();
    let mut windows: HashMap<u32, Reassembler> = HashMap::new();
    let mut apps: HashMap<u32, String> = HashMap::new();
    // Windows whose menus the host offered before it opened them here.
    let mut menus_early: std::collections::HashSet<u32> = Default::default();
    // How each window's pictures are packed and what it is in the room, as its host last said.
    // Two messages carry the two halves -- the eyes with the stream, the layer on its own --
    // and the compositor is only told when the pair changes.
    let mut presented: HashMap<u32, (spatiand_stream::Eyes, spatiand_stream::Layer)> =
        HashMap::new();
    // Which part of each window's pictures is the window, as its host said it
    // (`HostMessage::Part`), waiting for the picture each begins with: the time that picture
    // was captured at, and the part. Told the window with that picture, never before it.
    let mut parts: HashMap<u32, std::collections::VecDeque<(i64, client::Part)>> = HashMap::new();
    // Resizes, held back a little. A drag configures the window on every frame, and the host
    // builds a new encoder for every size it is told — so the whole drag would be a stream of
    // rebuilt encoders and keyframes. One every `RESIZE_EVERY`, and the last one always.
    let mut resize_sent: HashMap<u32, Instant> = HashMap::new();
    let mut resize_pending: HashMap<u32, (u32, u32)> = HashMap::new();
    // Which of its windows the room has put away, as last said to the host (`ClientMessage::Away`):
    // none, as a connection begins; said only to a host that reads it, from its welcome on.
    let mut reads_away = false;
    let mut said_away: Vec<u32> = Vec::new();
    let mut away_due = false;
    // Sent only while the host says something there is listening, and never if the buddy
    // has said no.
    let mut microphone = super::microphone::Microphone::default();
    // The ways back of the links this host sent, being listened for on this device's loopback:
    // let go of when the connection ends (`super::links`). And the links whose ports are being asked
    // for yet, in the order they came.
    let mut ways = super::links::Ways::new(connection.clone());
    let mut asked: std::collections::VecDeque<(super::LinkToOpen, String, Vec<u16>)> = Default::default();
    // One ordered stream for everything this end says; see `talk`.
    let (out, outbox) = tokio::sync::mpsc::unbounded_channel::<ClientMessage>();
    let writer = tokio::spawn(talk(connection.clone(), outbox));
    let mut said = Instant::now();
    // What the link had carried by the last report, so each one can say what happened since
    // rather than since the session began. See the cadence line below.
    let mut carried = connection.stats();
    // When a packet last arrived, as far as the counters say. See `QUIET_AFTER`.
    let mut heard = (carried.udp_rx.datagrams, Instant::now());
    let mut listened = SystemTime::now();
    let mut quiet = false;
    let mut worked = Instant::now();
    let mut turned = 0u64;
    let mut frames = 0u64;
    let mut decode_ms: Vec<f32> = Vec::new();
    {
        say(&out,
            ClientMessage::Hello {
                version: spatiand_stream::VERSION,
                codecs: vec![Codec::H265, Codec::H264],
                max_size: (3840, 2160),
                // The Mac is offered the glasses' two-eye picture at 60 only.
                refresh_mhz: if cfg!(target_os = "macos") { 60_000 } else { 72_000 },
                session: "spatiand".into(),
            },
        );
        // **This session has a head.** The host remembers the last thing it was told about
        // glasses, and a Mac's flat windows -- another session altogether -- tell it there are
        // none: whoever came next, never saying otherwise, had its room-capable applications
        // started as flat windows. Said before anything is launched.
        // What the host was offering last time is asked for afresh.
        super::offered_gone(&config.host, None);
        // And what it offered of its windows' menus: it says again, window by window.
        super::menu::forget_host(&config.host);
        say(&out, ClientMessage::Glasses { on: super::GLASSES_ON.load(std::sync::atomic::Ordering::Relaxed) });
        // **Whether this device opens links**: with SpatiMesh here, a host that knows of it sends
        // the links its applications ask to open, to be opened in SpatiMesh (`OpenLink` below),
        // where they used to open in that computer's own browser, on a screen nobody was looking
        // at. One that does not know of it passes this over and opens them there, as before.
        // And this device says of each when SpatiMesh has it (`LinkHad` below): one that was on its
        // way as the connection died, or still waited here, is then opened there, and not nowhere.
        say(&out, ClientMessage::Links { opens: crate::own::chromium_spatimesh().is_some(), says_had: true });
        // Spatiand's applications' settings, the same here and there: what this machine has,
        // said at once; a host that knows of it answers, one that does not ignores it. The room's one
        // list of them, which the side links have too ([`super::side`]), and not on this thread.
        let settings = super::settings::Exchange::start(spatiand_sync::shared(), config.fingerprint, {
            let out = out.clone();
            move |what| say(&out, ClientMessage::ConfigSync(what))
        });
        let mut settings_looked = Instant::now();
        for app in config.launch.iter().chain(launch_first.iter()) {
            say(&out, ClientMessage::Launch { app: app.clone() });
        }

        let control = match connection.accept_uni().await {
            Ok(stream) => stream,
            // A host that does not know this headset lets the handshake finish and refuses at
            // the first exchange, which is here. See `transport`'s tests for why.
            Err(e) => {
                return Ended::Refused(format!(
                    "the host would not talk to this headset ({e}); pair it again"
                ))
            }
        };
        // What it says of the settings waits for the disk, on a thread of its own: more is heard while there is room for it.
        let waiting = spatiand_stream::link::Waiting::default();
        let on = |rest| {
            let waiting = waiting.clone();
            Box::pin(async move {
                waiting.room().await;
                hear(rest).await
            })
        };
        let mut control = on(control);

        while !stop.load(Ordering::Relaxed) {
            tokio::select! {
                // (A host that sends more links at once than may wait here is heard on as they are asked for.)
                message = &mut control, if asked.len() < super::LINKS_WAITING => {
                    match message {
                        Some((message, rest)) => {
                            control = on(rest);
                            match message {
                                HostMessage::Welcome { version, host, reattached, reads_away: reads } => {
                                    let name = host_name(&host);
                                    let host = name.as_deref().unwrap_or(&config.host);
                                    // What is away already is said as the session attaches.
                                    reads_away = reads;
                                    away_due = reads;
                                    // Each version changes what the other end has to
                                    // understand: a host of 2 cannot read `InputAt`, and would
                                    // drop every key and click without a word. Refused, it is
                                    // shown as refused, and tried again until it is updated.
                                    if version != spatiand_stream::VERSION {
                                        return Ended::Refused(format!(
                                            "{host} speaks version {version} and this session {}; \
                                             update the one that is behind",
                                            spatiand_stream::VERSION
                                        ));
                                    }
                                    log::info!(
                                        "remote: {host} says hello{}",
                                        if reattached { ", with windows already open" } else { "" }
                                    );
                                    if let Ok(mut v) = view.lock() {
                                        v.name = name;
                                        v.link = Link::Online;
                                    }
                                }
                                HostMessage::Opened(info) => {
                                    super::offered_gone(&config.host, Some(info.window.0));
                                    log::info!(
                                        "remote: window {} is {} on {}",
                                        info.window.0, info.app, config.host
                                    );
                                    apps.insert(info.window.0, info.app.clone());
                                    let title = window_title(view, &info.app, &info.title);
                                    client.open(
                                        info.window.0,
                                        &super::app_id(&config.host, &info.app),
                                        &title,
                                    );
                                    // Its menus, if the host offered them before the window
                                    // was here to have them.
                                    if menus_early.remove(&info.window.0) {
                                        if let Some(surface) = client.surface_id(info.window.0) {
                                            super::menu::offered(&config.host, &super::app_id(&config.host, &info.app), surface, info.window.0);
                                        }
                                    }
                                }
                                HostMessage::Retitled { window, title } => {
                                    if let Some(app) = apps.get(&window.0) {
                                        let title = window_title(view, app, &title);
                                        client.retitle(window.0, &title);
                                    }
                                }
                                HostMessage::Stream { window, codec, width, height, eyes } => {
                                    let before = presented.get(&window.0).copied().unwrap_or_default();
                                    let after = (eyes, before.1);
                                    if after != before {
                                        presented.insert(window.0, after);
                                        client.present(window.0, after.0, after.1);
                                    }
                                    client.set_size(window.0, (width, height));
                                    match Decoder::new(&config.render_node, codec) {
                                        Ok(decoder) => {
                                            log::info!(
                                                "remote: window {} streams {} at {width}x{height}",
                                                window.0, codec.label()
                                            );
                                            streams.insert(window.0, Stream {
                                                decoder,
                                                converter: None,
                                                queue: Default::default(),
                                                // Nothing has been decoded yet, so the first
                                                // thing decodable is a keyframe.
                                                broken: true,
                                                expected: None,
                                                gaps: 0,
                                                asked: None,
                                                unshown: None,
                                                dropped: 0,
                                                skipped: 0,
                                                shown: 0,
                                                viewports: Default::default(),
                                            });
                                            windows.insert(window.0, Reassembler::new());
                                        }
                                        Err(e) => log::error!("remote: window {}: {e}", window.0),
                                    }
                                }
                                HostMessage::ConfigSync(what) => {
                                    let long = spatiand_stream::to_bytes(&what).map_or(0, |bytes| bytes.len());
                                    let held = waiting.holds_of_the_settings(&what, long);
                                    settings.said(what, held);
                                }
                                HostMessage::Clipboard(what) => {
                                    // Queued for the compositor, which owns the selection and
                                    // the only pipes an application is reading.
                                    if let Ok(mut v) = view.lock() {
                                        // A cap, because a host that talked to a session that
                                        // was not listening would otherwise grow this for ever.
                                        if v.clipboard.len() >= 16 {
                                            v.clipboard.remove(0);
                                        }
                                        v.clipboard.push(offerable(what));
                                    }
                                }
                                HostMessage::Rumble { strong, weak } => {
                                    // The motors are the compositor's; it takes this on its
                                    // next frame. Only the newest matters -- a rumble that
                                    // was overtaken was never felt.
                                    if let Ok(mut v) = view.lock() {
                                        v.rumble = Some((strong, weak));
                                    }
                                }
                                HostMessage::Microphone { wanted } => {
                                    if wanted && !config.microphone {
                                        log::info!(
                                            "remote {}: something there is listening, but this \
                                             session does not send its microphone",
                                            config.host
                                        );
                                    } else {
                                        microphone.want(connection, &config.host, view, wanted);
                                    }
                                }
                                HostMessage::Closed { window } => {
                                    super::offered_gone(&config.host, Some(window.0));
                                    super::menu::window_gone(&config.host, window.0);
                                    menus_early.remove(&window.0);
                                    client.close(window.0);
                                    streams.remove(&window.0);
                                    windows.remove(&window.0);
                                    presented.remove(&window.0);
                                    parts.remove(&window.0);
                                }
                                // What was done to the sound of its windows went with it.
                                HostMessage::Exited { app, .. } => {
                                    log::info!("remote {}: {} has ended", config.host, in_a_line(&app, 100));
                                    crate::heard::ended(&super::app_id(&config.host, &app));
                                }
                                HostMessage::Layer { window, layer } => {
                                    let before = presented.get(&window.0).copied().unwrap_or_default();
                                    let after = (before.0, layer);
                                    if after != before {
                                        log::info!(
                                            "remote: window {} on {} is now {layer:?}",
                                            window.0, config.host
                                        );
                                        presented.insert(window.0, after);
                                        client.present(window.0, after.0, after.1);
                                    }
                                }
                                HostMessage::Notice { text } => super::host_notice_said(&config.host, text),
                                // A link an application there asked to open, for SpatiMesh here;
                                // opened by the compositor (`super::open_links`). With its sign-in's
                                // way back listened for first: a port of it in use here, and the
                                // host opens it itself (`LinkHere`), as does one not opened here.
                                HostMessage::OpenLink { id, app, url, back } => {
                                    ways.listen(id, back.clone());
                                    asked.push_back((super::LinkToOpen { id, url }, app, back));
                                }
                                // The host is locked, or no longer: its tab in the launcher
                                // says so for as long as it is, and the card while the buddy
                                // is waiting for something of it.
                                HostMessage::Held(held) => {
                                    let unlock = match held {
                                        spatiand_stream::Held::Locked { unlock } => Some(unlock),
                                        spatiand_stream::Held::No => None,
                                    };
                                    let name = view.lock().ok().and_then(|v| v.name.clone()).unwrap_or_else(|| config.host.clone());
                                    super::held_said(&config.host, &name, unlock.clone());
                                    if let Ok(mut v) = view.lock() {
                                        v.held = unlock;
                                    }
                                }
                                // A window's application menus: offered (its title bar gets
                                // the button), and the levels of the one that is open.
                                HostMessage::Menu(spatiand_stream::MenuSaid::Offered { window }) => {
                                    match (apps.get(&window.0), client.surface_id(window.0)) {
                                        (Some(app), Some(surface)) => {
                                            super::menu::offered(&config.host, &super::app_id(&config.host, app), surface, window.0);
                                        }
                                        _ => {
                                            menus_early.insert(window.0);
                                        }
                                    }
                                }
                                HostMessage::Menu(said) => super::menu::host_said(&config.host, said),
                                HostMessage::Density { pixels_per_point, .. } => {
                                    super::density_said(&config.host, pixels_per_point);
                                }
                                HostMessage::Part { window, from, source, across, inside, beside } => {
                                    let waiting = parts.entry(window.0).or_default();
                                    // (A host that said more of these than pictures: the
                                    // oldest are overtaken anyway.)
                                    if waiting.len() >= PARTS_WAITING {
                                        waiting.pop_front();
                                    }
                                    waiting.push_back((from.min(i64::MAX as u64) as i64, client::Part { source, across, inside, beside }));
                                }
                                HostMessage::Offered { window, title } => {
                                    super::offered_said(&config.host, window.0, title, false);
                                }
                                HostMessage::OfferedScreen { window, title } => {
                                    super::offered_said(&config.host, window.0, title, true);
                                }
                                HostMessage::CursorDrawn { window, drawn } => {
                                    log::info!(
                                        "remote: window {} on {} {} its own pointer",
                                        window.0,
                                        config.host,
                                        if drawn { "draws" } else { "no longer draws" }
                                    );
                                    client.set_cursor_drawn(window.0, drawn);
                                }
                                HostMessage::Catalog { apps } => {
                                    log::info!("remote: {} application(s) offered", apps.len());
                                    for a in &apps {
                                        super::set_sound_channels(
                                            &super::app_id(&config.host, &a.id),
                                            spatiand_stream::audio::channels_for(a.audio),
                                        );
                                    }
                                    let listed: Vec<RemoteApp> = apps
                                        .iter()
                                        .map(|a| RemoteApp {
                                            id: a.id.clone(),
                                            name: a.name.clone(),
                                            icon: a.icon_png.as_deref().and_then(|png| {
                                                super::store_icon(
                                                    &super::app_id(&config.host, &a.id),
                                                    png,
                                                )
                                            }),
                                        })
                                        .collect();
                                    if let Ok(mut v) = view.lock() {
                                        v.apps = listed;
                                    }
                                }
                                // The last it says, and it waits for this end to hang up. A link whose
                                // ports are being asked for yet waits here as well.
                                HostMessage::Stopping => {
                                    let asked = asked.drain(..).map(|(link, ..)| link);
                                    if let Some(lost) = super::links_are_ours(&config.host, view, asked) {
                                        super::room_word(lost);
                                    }
                                    return Ended::Lost("the host is being stopped".into());
                                }
                                HostMessage::Refused { reason, .. } => {
                                    let reason = in_a_line(&reason, 300);
                                    log::error!("remote: the host refused this session: {reason}");
                                    return Ended::Refused(reason);
                                }
                                other => log::debug!("remote: {other:?}"),
                            }
                        }
                        None => {
                            // Say which it was. "The host closed the link" was a guess, and
                            // it read the same whether the host had gone, refused us, or the
                            // link had simply timed out -- three different faults with three
                            // different fixes, and hours spent telling them apart by hand.
                            return Ended::Lost(match connection.close_reason() {
                                Some(quinn::ConnectionError::TimedOut) => format!(
                                    "the link went quiet for {} s and was given up on",
                                    spatiand_stream::transport::IDLE_TIMEOUT_MS / 1000
                                ),
                                Some(reason) => format!("the host closed the link: {reason}"),
                                None => "the host closed the control stream".into(),
                            });
                        }
                    }
                }
                listened = ways.listened() => {
                    let Some((link, app, back)) = asked.pop_front() else { continue };
                    let id = link.id;
                    let name = view.lock().ok().and_then(|v| v.name.clone()).unwrap_or_else(|| config.host.clone());
                    let site = spatiand_stream::control::link_for_log(&link.url);
                    match listened {
                        Err(refused) => {
                            let why = match refused {
                                super::links::Refused::InUse(port) => format!("Its sign-in comes back to port {port}, which is in use on this device"),
                                super::links::Refused::Busy => "Other sign-ins are waiting for their way back here".to_string(),
                                super::links::Refused::Ports => "Its sign-in comes back to ports this device does not listen at".to_string(),
                            };
                            log::info!("remote {}: a link to {site} is opened there: {why}", config.host);
                            super::room_word(super::links::kept_there(&name, &why));
                            say(&out, ClientMessage::LinkHere { id });
                        }
                        Ok(()) => {
                            if !back.is_empty() {
                                log::info!("remote {}: a link to {site} comes back to port {back:?} there, listened for here", config.host);
                            }
                            if super::link_arrived(&config.host, view, link) {
                                super::links::crossed(&config.host, &name, &super::app_id(&config.host, &app), id);
                            } else {
                                ways.close(id);
                                say(&out, ClientMessage::LinkHere { id });
                            }
                        }
                    }
                }
                // Each application's sound comes on a stream of its own; see `sound`.
                incoming = connection.accept_uni() => {
                    match incoming {
                        Ok(stream) => {
                            tokio::spawn(super::sound::receive(stream, config.host.clone()));
                        }
                        Err(_) => return Ended::Lost("the link went quiet".into()),
                    }
                }
                datagram = connection.read_datagram() => {
                    let Ok(datagram) = datagram else {
                        return Ended::Lost("the link went quiet".into());
                    };
                    let Some(packet) = Packet::read(&datagram) else { continue };
                    let window = packet.window as u32;
                    let Some(reassembler) = windows.get_mut(&window) else { continue };
                    match reassembler.accept(&packet) {
                        Arrival::Frame(frame) => {
                            if let Some(stream) = streams.get_mut(&window) {
                                // A whole frame lost is a hole in the numbering. Decoding the
                                // next one anyway is what drew the grey: HEVC with a missing
                                // reference predicts from mid-grey, and only the changes show.
                                let gap = stream.expected.is_some_and(|e| e != frame.frame);
                                stream.expected = Some(frame.frame.wrapping_add(1));
                                if gap && !frame.keyframe && !stream.broken {
                                    stream.gaps += 1;
                                    stream.skipped += stream.queue.len() as u64;
                                    stream.queue.clear();
                                    stream.broken = true;
                                    stream.asked = Some(Instant::now());
                                    say(&out, ClientMessage::WantKeyframe {
                                        window: WindowId(window),
                                    });
                                }
                                if frame.keyframe {
                                    // Everything before a keyframe is irrelevant to everything
                                    // after it, so a backlog can go.
                                    stream.skipped += stream.queue.len() as u64;
                                    stream.queue.clear();
                                    stream.broken = false;
                                }
                                if stream.broken {
                                    stream.skipped += 1;
                                } else if stream.queue.len() >= BACKLOG {
                                    // Too far behind to catch up by decoding: start again.
                                    log::warn!(
                                        "remote: window {window} is {} frames behind; asking \
                                         for a keyframe",
                                        stream.queue.len()
                                    );
                                    stream.skipped += stream.queue.len() as u64 + 1;
                                    stream.queue.clear();
                                    stream.broken = true;
                                    say(&out, ClientMessage::WantKeyframe {
                                        window: WindowId(window),
                                    });
                                } else {
                                    if stream.viewports.len() >= REMEMBERED {
                                        stream.viewports.pop_front();
                                    }
                                    stream.viewports.push_back((frame.captured_us as i64, frame.viewport));
                                    stream.queue.push_back((frame.captured_us, frame.bytes));
                                }
                            }
                        }
                        Arrival::Lost(_) => {
                            if let Some(stream) = streams.get_mut(&window) {
                                stream.skipped += stream.queue.len() as u64;
                                stream.queue.clear();
                                stream.broken = true;
                            }
                            say(&out, ClientMessage::WantKeyframe {
                                window: WindowId(window),
                            });
                        }
                        Arrival::Partial | Arrival::Stale => {}
                    }
                }
                command = commands.recv() => {
                    match command {
                        Some(Command::Launch(app)) => {
                            log::info!("remote: asking {} to start {app}", config.host);
                            say(&out, ClientMessage::Launch { app });
                        }
                        Some(Command::ForceQuit(app)) => {
                            log::warn!("remote: asking {} to kill {app}", config.host);
                            say(&out, ClientMessage::ForceQuit { app });
                        }
                        Some(Command::Pad(state)) => {
                            say(&out, ClientMessage::Pad(state));
                        }
                        Some(Command::Clipboard(what)) => {
                            say(&out, ClientMessage::Clipboard(what));
                        }
                        Some(Command::Show(window)) => {
                            say(&out, ClientMessage::Show { window: spatiand_stream::WindowId(window) });
                        }
                        Some(Command::Menu(ask)) => {
                            say(&out, ClientMessage::Menu(ask));
                        }
                        Some(Command::NoticePress) => {
                            say(&out, ClientMessage::NoticePress {});
                        }
                        // That link on the host instead: its ways back here are let go of.
                        Some(Command::LinkHere(id)) => {
                            ways.close(id);
                            super::links::forget(&config.host, id);
                            say(&out, ClientMessage::LinkHere { id });
                        }
                        Some(Command::LinkHad(id)) => {
                            say(&out, ClientMessage::LinkHad { id });
                        }
                        Some(Command::Glasses(on)) => {
                            say(&out, ClientMessage::Glasses { on });
                        }
                        Some(Command::Viewport(viewport)) => {
                            if heads.len() >= REMEMBERED {
                                heads.pop_front();
                            }
                            heads.push_back((viewport.seq, viewport.orientation));
                            // **A datagram, never the ordered stream.** A head pose is only
                            // worth anything while it is the newest one; queued behind a
                            // clipboard transfer or a lost packet's retransmission it would
                            // arrive as a view of where the head *was*. Unreliable and
                            // unordered is exactly right: a lost one is replaced a frame
                            // later by a better one.
                            match spatiand_stream::to_bytes(&ClientMessage::Viewport(viewport)) {
                                Ok(bytes) => {
                                    let _ = connection.send_datagram(bytes.into());
                                }
                                Err(e) => log::warn!("remote: could not encode a viewport: {e}"),
                            }
                        }
                        None => {}
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(2)) => {}
            }

            // What changed in the settings here, said every few seconds.
            if settings_looked.elapsed() >= Duration::from_secs(3) {
                settings_looked = Instant::now();
                settings.look();
            }

            // --- decode and show whatever is waiting ---
            //
            // Not on every datagram. A frame arrives in a couple of hundred of them, and doing
            // the compositor's round of syscalls after each one is most of a core spent on
            // nothing. Either there is a frame to decode, or it has been long enough that the
            // compositor deserves a word.
            // **A stream without a keyframe asks for one, and keeps asking.** On a reattach
            // the host sends one keyframe of a still window and then, rightly, nothing — and
            // that keyframe can overtake the message saying the stream exists, arrive for a
            // window this session does not know yet, and be thrown away. Waiting for the next
            // one then waits for ever: the window sat grey, or showed only the parts that
            // changed afterwards. Asking costs one small message every half second, and only
            // while a picture is actually missing.
            for (id, stream) in streams.iter_mut() {
                if stream.broken
                    && stream.asked.is_none_or(|at| at.elapsed() >= Duration::from_millis(500))
                {
                    stream.asked = Some(Instant::now());
                    say(&out, ClientMessage::WantKeyframe {
                        window: WindowId(*id),
                    });
                }
            }

            let anything_to_decode = streams
                .values()
                .any(|s| !s.queue.is_empty() || s.unshown.is_some() || s.decoder.waiting());
            if !anything_to_decode && worked.elapsed() < Duration::from_millis(4) {
                continue;
            }
            worked = Instant::now();

            for (id, stream) in streams.iter_mut() {
                // Decode everything that has arrived, in order. Only the newest picture is
                // worth showing; the ones it overtakes are still decoded, because the next
                // frame is built on them.
                let began = Instant::now();
                let decoded_any = !stream.queue.is_empty();
                while let Some((captured, bytes)) = stream.queue.pop_front() {
                    match stream.decoder.decode(captured as i64, &bytes) {
                        Ok(pictures) => {
                            for picture in pictures {
                                if stream.unshown.replace(picture).is_some() {
                                    stream.dropped += 1;
                                }
                            }
                        }
                        Err(e) => {
                            log::warn!("remote: window {id}: {e}");
                            stream.skipped += stream.queue.len() as u64;
                            stream.queue.clear();
                            stream.broken = true;
                            say(&out, ClientMessage::WantKeyframe {
                                window: WindowId(*id),
                            });
                        }
                    }
                }
                if decoded_any {
                    decode_ms.push(began.elapsed().as_secs_f32() * 1000.0);
                }
                // A decoder that finishes on its own time (the phone's) is asked again with
                // nothing new, or a window's last picture waits for a frame that may never come.
                for picture in stream.decoder.finished() {
                    if stream.unshown.replace(picture).is_some() {
                        stream.dropped += 1;
                    }
                }

                // While the compositor is still holding two of this window's buffers, another
                // picture would only queue behind them — so wait, and **keep the picture**.
                // For a window that has just gone still no other is coming, and dropping this
                // one would leave the buddy looking at the one before, for ever.
                if client.in_flight(*id) >= 2 {
                    continue;
                }
                let Some(picture) = stream.unshown.take() else {
                    continue;
                };
                let pictures = [picture];
                for picture in pictures {
                    // A way to take the colour conversion out of the picture, literally: hand
                    // the compositor the decoder's own NV12 buffer. The colours will be wrong
                    // if it shows anything at all — and *that* is the point, because it says
                    // whether the handover works or the conversion's output does not.
                    if std::env::var("SPATIAND_REMOTE_RAW").is_ok() {
                        if let Err(e) = client.show_raw(
                            *id,
                            picture.width,
                            picture.height,
                            picture.fourcc,
                            picture.modifier,
                            &picture.planes,
                        ) {
                            log::error!("remote: window {id}: {e}");
                        }
                        frames += 1;
                        continue;
                    }
                    let size = (picture.width, picture.height);
                    if stream.converter.as_ref().is_none_or(|c| c.size() != size) {
                        let (device, frames) = stream.decoder.device();
                        match Converter::new(device, frames, size) {
                            Ok(converter) => stream.converter = Some(converter),
                            Err(e) => {
                                log::error!("remote: window {id}: {e}");
                                continue;
                            }
                        }
                    }
                    let Some(converter) = stream.converter.as_mut() else {
                        continue;
                    };
                    match converter.convert(&picture) {
                        Ok(converted) => {
                            if std::env::var("SPATIAND_REMOTE_SHM").is_ok() {
                                if let Err(e) = client.show_by_copy(*id, &converted) {
                                    log::error!("remote: window {id}: {e}");
                                }
                                frames += 1;
                                continue;
                            }
                            // The same picture the compositor is about to be given, read back
                            // to a file. This is how "the handover is wrong" is told apart
                            // from "the picture is wrong", which look identical on the glasses.
                            // `SPATIAND_REMOTE_DUMP_AT=n` takes the n-th picture instead of
                            // the first: the first proves little about a pool that is reused.
                            let dump_at: u64 = std::env::var("SPATIAND_REMOTE_DUMP_AT")
                                .ok()
                                .and_then(|v| v.parse().ok())
                                .unwrap_or(0);
                            if let Ok(path) = std::env::var("SPATIAND_REMOTE_DUMP") {
                                if stream.shown >= dump_at && !std::path::Path::new(&path).exists() {
                                    match converted.to_bgra() {
                                        Ok(bytes) => {
                                            let _ = std::fs::write(&path, &bytes);
                                            log::info!(
                                                "remote: wrote the handed-over picture to {path} \
                                                 ({}x{}, {} bytes)",
                                                converted.width,
                                                converted.height,
                                                bytes.len()
                                            );
                                        }
                                        Err(e) => log::error!("remote: {e}"),
                                    }
                                }
                            }
                            // Which head this was drawn for, if the host said, so the compositor can
                            // turn it by how far the head has gone since. Set before the picture is
                            // attached: it takes effect with that commit.
                            let drawn_for = stream
                                .viewports
                                .iter()
                                .find(|(captured, _)| *captured == picture.timestamp)
                                .map(|(_, seq)| *seq)
                                .filter(|seq| *seq != 0)
                                .and_then(|seq| heads.iter().rev().find(|(s, _)| *s == seq))
                                .map(|(seq, q)| (*seq, *q));
                            if let Some((seq, orientation)) = drawn_for {
                                client.set_frame_pose(*id, seq, orientation);
                                turned += 1;
                            }
                            // Which part of it is the window, if its host has said so of this
                            // picture or one before it: the newest said that is not of a later
                            // picture. Before the picture is attached, as it goes with it.
                            if let Some(waiting) = parts.get_mut(id) {
                                let mut due = None;
                                while waiting.front().is_some_and(|(from, _)| *from <= picture.timestamp) {
                                    due = waiting.pop_front();
                                }
                                if let Some((_, part)) = due {
                                    client.set_part(*id, Some(part));
                                }
                            }
                            if let Err(e) = client.show(*id, converted) {
                                log::error!("remote: window {id}: {e}");
                            }
                            stream.shown += 1;
                            frames += 1;
                        }
                        Err(e) => log::error!("remote: window {id}: {e}"),
                    }
                }
            }

            // --- the compositor's side of things ---
            if let Err(e) = client::pump(client, queue) {
                return Ended::NoCompositor(e);
            }
            for (id, width, height) in std::mem::take(&mut client.resized) {
                resize_pending.insert(id, (width.max(1) as u32, height.max(1) as u32));
            }
            for (id, (width, height)) in std::mem::take(&mut resize_pending) {
                let due = resize_sent
                    .get(&id)
                    .is_none_or(|at| at.elapsed() >= RESIZE_EVERY);
                if !due {
                    // Kept, not dropped: the size the drag ends on is the one that matters.
                    resize_pending.insert(id, (width, height));
                    continue;
                }
                resize_sent.insert(id, Instant::now());
                log::info!("remote: window {id} is now {width}x{height}; telling the host");
                say(&out, ClientMessage::Configure {
                    window: WindowId(id),
                    width,
                    height,
                });
            }
            for id in std::mem::take(&mut client.closing) {
                say(&out, ClientMessage::Close { window: WindowId(id) });
            }
            // **Which of its windows nobody sees**, the whole set, whenever it differs from what was
            // last said: the host makes no pictures of those (`ClientMessage::Away`).
            let away_changed = std::mem::take(&mut client.away_changed);
            if reads_away && (away_changed || std::mem::take(&mut away_due)) {
                let away = client.away();
                if away != said_away {
                    log::info!("remote: windows {away:?} of {} are away in the room; telling the host", config.host);
                    say(&out, ClientMessage::Away { windows: away.iter().map(|id| WindowId(*id)).collect() });
                    said_away = away;
                }
            }
            // Everything the buddy did, in the order they did it. Reliable and ordered,
            // because a key that arrives twice or out of turn is worse than one that is late.
            for told in std::mem::take(&mut client.input) {
                say(&out, match told {
                    Told::Input { window, input, time_ms } => ClientMessage::InputAt {
                        window: WindowId(window),
                        input: as_the_host_expects(input),
                        time_ms,
                    },
                    Told::Focus(window) => ClientMessage::Focus {
                        window: window.map(WindowId),
                    },
                });
            }

            // By the clock that goes on while this device sleeps; one that was set back is looked at.
            let since = listened.elapsed().unwrap_or(QUIET_CHECK);
            if since >= QUIET_CHECK {
                listened = SystemTime::now();
                let received = connection.stats().udp_rx.datagrams;
                if received != heard.0 {
                    heard = (received, Instant::now());
                    // What the first look after a sleep finds came before it, and what ended the
                    // session is no word from the host either (`super::Remote::take_links`).
                    if since < QUIET_AFTER && connection.close_reason().is_none() {
                        if let Ok(mut v) = view.lock() {
                            v.heard = Some(listened);
                        }
                    }
                }
                let now_quiet = heard.1.elapsed() >= QUIET_AFTER;
                if now_quiet != quiet {
                    quiet = now_quiet;
                    if quiet {
                        log::info!(
                            "remote {}: nothing heard for {} s; an application of its that is \
                             the room is hidden until it is",
                            config.host,
                            QUIET_AFTER.as_secs()
                        );
                    } else {
                        log::info!("remote {}: heard again", config.host);
                    }
                    if let Ok(mut v) = view.lock() {
                        v.quiet = quiet;
                    }
                }
            }

            if said.elapsed() >= Duration::from_secs(2) {
                let secs = said.elapsed().as_secs_f32();
                let mean = decode_ms.iter().sum::<f32>() / decode_ms.len().max(1) as f32;
                let dropped: u64 = streams.values().map(|s| s.dropped).sum();
                let skipped: u64 = streams.values().map(|s| s.skipped).sum();
                let gaps: u64 = streams.values().map(|s| s.gaps).sum();
                let waiting: Vec<String> = streams
                    .keys()
                    .map(|id| format!("{id}:{}", client.in_flight(*id)))
                    .collect();
                let pending: usize = streams.values().map(|s| s.queue.len()).sum();
                // How the link itself behaved, which the rest of this line cannot show: a
                // picture that stops arriving looks the same whether the network gave up or
                // the far end simply had nothing to send, and telling those apart by hand has
                // cost a whole evening. Throughput and loss say which.
                let now = connection.stats();
                let since = |after: u64, before: u64| after.saturating_sub(before);
                let down = since(now.udp_rx.bytes, carried.udp_rx.bytes) as f32 * 8e-6 / secs;
                let up = since(now.udp_tx.bytes, carried.udp_tx.bytes) as f32 * 8e-6 / secs;
                let sent = since(now.path.sent_packets, carried.path.sent_packets);
                let lost = since(now.path.lost_packets, carried.path.lost_packets);
                let squeezed = since(
                    now.path.congestion_events,
                    carried.path.congestion_events,
                );
                carried = now;
                log::info!(
                    "remote {}: {frames} shown in {secs:.1}s ({turned} for a head it knew), {mean:.1} ms decoding, {dropped} \
                     overtaken, {gaps} lost whole, {skipped} skipped for a keyframe, rtt {:.1} ms, \
                     {down:.1} Mbit/s down {up:.2} up, {lost}/{sent} packets lost, {squeezed} \
                     congestion, buffers held [{}], {pending} waiting to decode",
                    config.host,
                    connection.rtt().as_secs_f32() * 1000.0,
                    waiting.join(" ")
                );
                frames = 0;
                turned = 0;
                decode_ms.clear();
                said = Instant::now();
            }
        }
        say(&out, ClientMessage::Detach);
        // A goodbye is only worth anything if it goes out before the link does. Dropping the
        // sender ends the writer, which finishes the stream once the queue is empty. (The settings'
        // thread has one too.)
        drop(settings);
        drop(out);
        let _ = tokio::time::timeout(Duration::from_millis(200), writer).await;
        Ended::Stopped
    }
}

async fn connect(
    identity: &Identity,
    config: &Config,
) -> Result<(quinn::Endpoint, quinn::Connection), String> {
    let endpoint = spatiand_stream::transport::client(identity, config.fingerprint)?;
    let address = resolve(&config.host).await?;
    let connecting = endpoint
        .connect(address, "spatiand")
        .map_err(|e| format!("cannot reach {address}: {e}"))?;
    // Bounded, because an unreachable address otherwise waits out QUIC's own handshake
    // timeout, and "offline" should not take that long to say.
    let connection = tokio::time::timeout(Duration::from_secs(5), connecting)
        .await
        .map_err(|_| format!("{} does not answer", config.host))?
        .map_err(|e| format!("{address} would not have this session: {e}"))?;
    Ok((endpoint, connection))
}

/// One message, one stream.
/// Queue something for the host. Never blocks; order is kept by the writer below.
fn say(out: &tokio::sync::mpsc::UnboundedSender<ClientMessage>, message: ClientMessage) {
    let _ = out.send(message);
}

/// Write everything the session says down **one** stream, in the order it was said.
///
/// It used to be a stream per message, which QUIC delivers reliably and, between streams, in
/// whatever order it likes. A key's press and its release are two messages: under load the
/// release could arrive first, and the key then stayed down for ever — repeating, because
/// XWayland repeats a key it has not been told about — while a single click became a drag
/// that never ended. One ordered stream is the whole fix, and it is also fewer streams.
async fn talk(
    connection: quinn::Connection,
    mut outbox: tokio::sync::mpsc::UnboundedReceiver<ClientMessage>,
) {
    let mut stream = match connection.open_uni().await {
        Ok(stream) => stream,
        Err(e) => {
            log::warn!("remote: no control stream ({e}); nothing can be said to this host");
            return;
        }
    };
    if stream
        .write_all(&spatiand_stream::CONTROL_MAGIC)
        .await
        .is_err()
    {
        return;
    }
    while let Some(message) = outbox.recv().await {
        let Ok(bytes) = spatiand_stream::to_bytes(&message) else {
            continue;
        };
        let length = (bytes.len() as u32).to_le_bytes();
        if stream.write_all(&length).await.is_err() || stream.write_all(&bytes).await.is_err() {
            return;
        }
    }
    let _ = stream.finish();
}

/// A key as the host's applications expect it.
///
/// **From a Mac, Command is Control.** A Mac's copy, paste, select-all and close are Command, and
/// the hands of whoever is typing on a Mac's keyboard go there without asking; on every other
/// kind of host those are Control. So the Command keys are sent as the Control keys. A host that
/// is itself a Mac turns Control back into Command for its own applications, so the same hands
/// work there too. Everywhere but on a Mac this changes nothing.
fn as_the_host_expects(input: spatiand_stream::Input) -> spatiand_stream::Input {
    #[cfg(target_os = "macos")]
    if let spatiand_stream::Input::Key { code, pressed } = input {
        let code = match code {
            125 => 29,
            126 => 97,
            other => other,
        };
        return spatiand_stream::Input::Key { code, pressed };
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::away_tests::{newest, own_client, own_turn, room};

    fn said_by(name: &str) -> Mutex<HostView> {
        Mutex::new(HostView { name: Some(name.into()), ..Default::default() })
    }

    /// The most the room's server is handed of anything a host calls something.
    const MOST: usize = 1000;

    /// A web page's title can be as long as the page likes, and a message to the room's server is
    /// 4096 bytes: one that did not fit ended the client all of that host's windows are shown by.
    #[test]
    fn a_title_of_any_length_leaves_a_hosts_windows_where_they_are() {
        let mut room = room();
        let (mut client, mut queue) = own_client(&mut room);
        let view = said_by("study");
        let other = window_title(&view, "editor", "notes");
        client.open(1, &super::super::app_id("study:1", "editor"), &other);
        own_turn(&mut room, &mut client, &mut queue);
        let first = newest(&room);
        assert_eq!(room.state.title_of(&first).as_deref(), Some("notes \u{2014} study"));
        // Characters of three bytes, of four, both off the beat of the bound, and of one byte.
        let long = ["\u{8a9e}".repeat(1667), "\u{1f600}".repeat(1250), format!("a{}", "\u{8a9e}".repeat(1667)), format!("ab{}", "\u{1f600}".repeat(1250)), "x".repeat(5000)];
        client.open(2, &super::super::app_id("study:1", "browser"), &window_title(&view, "browser", &long[0]));
        own_turn(&mut room, &mut client, &mut queue);
        let second = newest(&room);
        // And each again as a window that is open is told of it, as a browser goes to another page.
        for title in long.iter().chain(&long[..1]) {
            client.retitle(2, &window_title(&view, "browser", title));
            own_turn(&mut room, &mut client, &mut queue);
            let shown = room.state.title_of(&second).expect("a title");
            assert!(shown.len() <= MOST && shown.len() > MOST - 16, "{} bytes", shown.len());
            let kept = shown.strip_suffix("\u{2026} \u{2014} study").expect("cut, and the host's name still there");
            assert!(title.starts_with(kept));
        }
        client.retitle(2, &window_title(&view, "browser", "short"));
        own_turn(&mut room, &mut client, &mut queue);
        assert_eq!(room.state.title_of(&second).as_deref(), Some("short \u{2014} study"));
        assert_eq!(room.state.space.elements().count(), 2, "both windows are there");
        assert_eq!(room.state.title_of(&first).as_deref(), Some("notes \u{2014} study"));
    }

    #[test]
    fn a_title_up_to_the_bound_is_whole_and_an_application_of_any_name_opens() {
        let mut room = room();
        let (mut client, mut queue) = own_client(&mut room);
        client.open(1, "remote.study:1.editor", "");
        own_turn(&mut room, &mut client, &mut queue);
        let window = newest(&room);
        for (length, whole) in [(0, true), (MOST - 1, true), (MOST, true), (MOST + 1, false)] {
            let title = "x".repeat(length);
            client.retitle(1, &title);
            own_turn(&mut room, &mut client, &mut queue);
            let shown = room.state.title_of(&window).unwrap_or_default();
            assert_eq!(shown == title, whole, "{length} bytes");
            assert!(shown.len() <= MOST);
        }
        client.open(2, &super::super::app_id("study:1", &"\u{8a9e}".repeat(1667)), "its window");
        own_turn(&mut room, &mut client, &mut queue);
        let second = newest(&room);
        assert_eq!(room.state.title_of(&second).as_deref(), Some("its window"));
        let id = room.state.app_id_of(&second).expect("its id");
        assert!(id.starts_with("remote.study:1.\u{8a9e}") && id.len() <= MOST, "{} bytes", id.len());
        assert_eq!(room.state.space.elements().count(), 2);
    }

    #[test]
    fn a_host_is_called_by_a_name_of_one_line() {
        assert_eq!(host_name("study").as_deref(), Some("study"));
        assert_eq!(host_name(" The study's Mac \u{8a9e} ").as_deref(), Some("The study's Mac \u{8a9e}"));
        let long = host_name(&"st\nudy\u{202e} ".repeat(1000)).expect("a name");
        assert!(long.starts_with("st udy") && long.chars().count() <= 100);
        assert!(!long.chars().any(|c| c.is_control() || c == '\u{202e}'));
        assert_eq!(host_name("\n\0"), None);
        // And with the longest there is after it, in characters of four bytes, a title still has room.
        let name = host_name(&"\u{1f600}".repeat(5000)).expect("a name");
        let title = window_title(&said_by(&name), "browser", &"x".repeat(5000));
        assert!(title.len() <= MOST && title.starts_with("xxxx") && title.ends_with(&name), "{} bytes", title.len());
    }

    #[test]
    fn a_form_no_application_here_can_be_offered_is_left_out() {
        let offer = |mime_types: &[&str]| Clipboard::Offer { mime_types: mime_types.iter().map(|m| m.to_string()).collect(), text: Some("copied".into()), bytes: 6 };
        let (long, most) = ("x".repeat(MOST + 1), "y".repeat(MOST));
        assert_eq!(offerable(offer(&["text/plain", &long, "text\0/x", &most, "text/html"])), offer(&["text/plain", &most, "text/html"]));
        let data = Clipboard::Data { mime_type: "text/plain".into(), bytes: vec![0; 5000] };
        assert_eq!(offerable(data.clone()), data);
    }

    /// An X11 program may count the zero its title ends with, or have one within.
    #[test]
    fn a_title_with_a_zero_in_it_is_shown_without() {
        let mut room = room();
        let (mut client, mut queue) = own_client(&mut room);
        client.open(1, "remote.study:1.ed\0itor", &window_title(&said_by("study"), "editor", "notes\0"));
        own_turn(&mut room, &mut client, &mut queue);
        let window = newest(&room);
        assert_eq!(room.state.title_of(&window).as_deref(), Some("notes \u{2014} study"));
        client.retitle(1, "one\0two");
        own_turn(&mut room, &mut client, &mut queue);
        assert_eq!(room.state.title_of(&window).as_deref(), Some("onetwo"));
    }
}
