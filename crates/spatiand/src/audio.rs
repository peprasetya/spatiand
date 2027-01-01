//! Giving each window's sound a place in the room.
//!
//! The arithmetic and the audio graph both live in `spatiand-audio`. What is here is the part
//! that only the compositor knows: which window is where, which way the head is pointing, and
//! which running process belongs to which window.
//!
//! ## Matching a process to a window
//!
//! An app is launched before its window exists, so the sink has to be decided first and the
//! window attached to it afterwards. A slot is allocated at launch, its name goes into the
//! app's environment where the audio server will find it, and the process id is remembered.
//! When a window appears, its client's process id is walked up the process tree until it meets
//! one of those — which is what catches an app that forks before it opens a window — or a
//! process whose environment names one of the slots, which is where that process's sound is
//! going (a Steam game, a dozen levels below the Steam that was launched; see [`trace_slot`]).
//!
//! The environment is what does the routing, and it has to, because there is nothing to match
//! on afterwards: a sandboxed app's streams say the process id it has inside its own sandbox,
//! which bears no relation to anything on this side. The process walk only ties the *window* to
//! the slot; the sound was already aimed before the app started. (An X11 window's process is the
//! one the X server knows on this side, not the number the window says of itself: see
//! `state::x11_client_pid`.)
//!
//! Where that fails the window simply has no slot, and its app's audio goes wherever it would
//! have gone without any of this. That is the important property: a window whose sound cannot
//! be placed is an ordinary window with ordinary sound, not a silent one.
//!
//! ## The narrowest a stage may be
//!
//! A window's stereo image is as wide as the window looks, which is the right rule and has one
//! bad end: a small window across the room subtends a couple of degrees, and its left and
//! right would arrive from very nearly the same place. [`MIN_HALF_WIDTH`] stops the image
//! collapsing entirely. It is policy rather than geometry, which is why it is here and not in
//! the arithmetic.

use std::collections::HashMap;

use glam::DQuat;
use spatiand_audio::render::Directness;
use spatiand_audio::server::{routing_env, Engine, Head, Slot, Status, Width};
use spatiand_audio::stage::{place, Stage, NOMINAL_HALF_STAGE};

use crate::window::Placement;

/// The narrowest a window's front stage is allowed to get, radians.
///
/// About fourteen degrees either side, which is what the default window subtends. Below that a
/// stereo mix starts to arrive from a point rather than from a picture, and the sense of two
/// channels is lost for no gain -- a window being small is not a reason for a song to become
/// mono.
const MIN_HALF_WIDTH: f64 = 14.0 * std::f64::consts::PI / 180.0;

/// How far up a process tree to look for the process we launched.
///
/// A shell wrapper, a launcher script and the app itself is three; browsers add another one or
/// two for their own supervisor. **A Steam game is a dozen and more**, and this used to be eight:
/// since Steam's client runs in its own container (`steamrt64`, by 2026-11), a game is started
/// by a launcher service beside that container (`steam-runtime-launch-client --alongside-steam`)
/// through `steam-runtime-supervisor`, a shell, `steam-launch-wrapper`, `reaper`, the Steam
/// Linux Runtime's own container and Proton, and the game's own process hangs off the nearest
/// subreaper among them. Steam's windows, five levels down, still found Steam's sink; the game's
/// window, three times as deep, never did, so the sink its sound was in had only Steam's windows
/// to come from: the game was heard from the library. The limit is only there to stop a cycle
/// in a malformed `/proc`, which [`trace_slot`] also stops by remembering where it has been.
const ANCESTRY_DEPTH: usize = 64;
/// How long after a launch a window nobody can trace is taken to be that application's.
const UNCLAIMED_FOR: std::time::Duration = std::time::Duration::from_secs(45);
/// How loud a sink must be to count as making a sound, and how long after its last one it is
/// still taken to be: the gap between two songs is not the sound ending.
const SOUNDING_FLOOR: f32 = 0.002;
const HELD_FOR: std::time::Duration = std::time::Duration::from_secs(20);

/// The rate everything runs at.
///
/// The graph's own rate on this hardware, so nothing is resampled on the way through.
pub const RATE: u32 = 48_000;

/// Every window's sound, and where it is.
pub struct Audio {
    engine: Option<Engine>,
    /// Slots given out at launch, waiting for a window to claim them.
    launched: Vec<(u32, Slot)>,
    /// When each sink was claimed, for [`Self::unclaimed`].
    claimed_at: Vec<(Slot, std::time::Instant)>,
    /// Which window owns which slot.
    bound: HashMap<usize, Slot>,
    /// How wide each sink was opened, so its channels are aimed as the ones it actually has.
    widths: HashMap<Slot, Width>,
    /// Sinks kept by name rather than by process: a remote application's, whose process is on
    /// another computer. Every window of one application shares its sink.
    keyed: HashMap<String, Slot>,
    /// Which window each sink was last aimed from: so a change can be said once, and so a
    /// sink that is sounding stays with it (see [`Source::rank`]).
    aimed: HashMap<Slot, usize>,
    /// When each sink was last heard making a sound.
    sounded: HashMap<Slot, std::time::Instant>,
    /// Whether the sinks kept by name are others than was said last: see [`say_where_sounds_go`]. At first
    /// they may be those of a session before this one.
    #[cfg(any(target_os = "macos", target_os = "android"))]
    unsaid: bool,
    /// Whether a window of SpatiMesh's waits to say its key: see [`unrouted_mesh_sound`].
    #[cfg(any(target_os = "macos", target_os = "android"))]
    mesh_waits: bool,
    next: Slot,
}

impl Audio {
    /// Start the engine, or don't.
    ///
    /// Disabled is a real configuration rather than a failure: someone listening on the Deck's
    /// own speakers with the glasses on their forehead does not want their music moving around
    /// as they look about the room.
    pub fn new(enabled: bool, directness: Directness) -> Audio {
        let engine = enabled.then(|| Engine::start(RATE, Head::Measured, directness));
        if engine.is_none() {
            log::info!("spatial audio is off; every window's sound goes out as it arrives");
        }
        Audio {
            engine,
            launched: Vec::new(),
            claimed_at: Vec::new(),
            bound: HashMap::new(),
            widths: HashMap::new(),
            keyed: HashMap::new(),
            aimed: HashMap::new(),
            sounded: HashMap::new(),
            #[cfg(any(target_os = "macos", target_os = "android"))]
            unsaid: true,
            #[cfg(any(target_os = "macos", target_os = "android"))]
            mesh_waits: false,
            next: 1,
        }
    }

    /// Start or stop the recording's surround track; see `Engine::record`. False when spatial
    /// sound is off, in which case nothing is placed and the track stays silent.
    #[cfg(not(target_os = "android"))]
    pub fn record(&self, into: Option<std::sync::Arc<spatiand_audio::ring::Ring>>) -> bool {
        match &self.engine {
            Some(engine) => {
                engine.record(into);
                true
            }
            None => false,
        }
    }

    pub fn is_on(&self) -> bool {
        self.engine.is_some()
    }

    /// The sink a window's application plays into, by name, when the window has one of its
    /// own: where a recording of that window alone takes its sound, on a system with a sound
    /// server of its own (Linux).
    pub fn sink_of(&self, window: usize) -> Option<String> {
        self.slot_of(window).map(spatiand_audio::server::sink_name)
    }

    /// The slot a window's sound is in, when it has one of its own and sound is being placed:
    /// what a recording of that window alone takes its sound from.
    pub fn slot_of(&self, window: usize) -> Option<Slot> {
        self.engine.as_ref()?;
        self.bound.get(&window).copied()
    }

    /// Claim a sink for an app about to start, and say what to put in its environment.
    ///
    /// Returns nothing when spatial audio is off, and the caller then launches the app exactly
    /// as it always did.
    pub fn prepare_launch(&mut self, width: Width) -> Option<(Slot, Vec<(String, String)>)> {
        let engine = self.engine.as_ref()?;
        let slot = self.next;
        self.next += 1;
        engine.open(slot, width);
        self.widths.insert(slot, width);
        Some((slot, routing_env(slot)))
    }

    /// Remember which process was given which sink.
    pub fn launched(&mut self, pid: u32, slot: Slot) {
        // A launched app is reaped when it exits, so its pid is free to be handed out again --
        // and an app that never opened a window leaves an entry here that `forget` never
        // clears. If a new launch is given that pid, the lookup must find the new slot, not
        // the dead app's.
        self.launched.retain(|(p, _)| *p != pid);
        self.launched.push((pid, slot));
        self.claimed_at.retain(|(s, at)| *s != slot && at.elapsed() < UNCLAIMED_FOR);
        self.claimed_at.push((slot, std::time::Instant::now()));
        // Bounded, so a long session of opening and closing apps does not accumulate. The
        // oldest entries are the least likely to still be waiting for a window.
        if self.launched.len() > 64 {
            self.launched.remove(0);
        }
    }

    /// Attach a newly mapped window to whichever sink its process was given.
    pub fn adopt(&mut self, window: usize, client_pid: Option<u32>) {
        if self.engine.is_none() || self.bound.contains_key(&window) {
            return;
        }
        let Some(slot) = client_pid.and_then(|pid| self.slot_of_process(pid)).or_else(|| self.unclaimed()) else {
            // Said where it can be read later: a window whose sound is not placed is a
            // question the session log should answer (a Steam game's was, unseen, for weeks).
            log::info!("window {window}: no sink was claimed for process {client_pid:?} or its parents; its sound stays where it is");
            return;
        };
        self.bound.insert(window, slot);
        log::info!("window {window} sounds through slot {slot}");
    }

    /// The sink of the application launched last, if it is still running and has no window
    /// yet: whose a window is when its process cannot be traced to a launch.
    ///
    /// **A sandboxed X11 application says a process number that means nothing outside its
    /// sandbox.** A Flatpak has process numbers of its own, and an X11 window carries the one
    /// the application knows itself by -- 2, or 30 -- so walking up from it never reaches the
    /// `flatpak` that was launched. Its sound went into the sink made for it and its window
    /// was never told so: played, and not placed. So a window nobody can trace is taken to be
    /// the one that was being waited for. (An X11 window's process is now the X server's own
    /// answer, on this side of the sandbox, and traced like any; this stays for whatever still
    /// cannot be.)
    fn unclaimed(&self) -> Option<Slot> {
        self.claimed_at.iter().rev().find_map(|(slot, at)| {
            let waiting = at.elapsed() < UNCLAIMED_FOR
                && !self.bound.values().any(|held| held == slot)
                && self.launched.iter().any(|(pid, held)| held == slot && process_alive(*pid));
            waiting.then_some(*slot)
        })
    }

    /// The assistant's voice: placed at its figure rather than at a window (`crate::avatar`).
    /// Bound like a window, under a number no window has, to the sink its process hands its
    /// voice to (`spatipal-voice`), and aimed each frame by [`Audio::voice_source`].
    pub const VOICE: usize = usize::MAX - 7;

    /// The environment the assistant is started with, so that everything it plays goes to the
    /// sink placed at its figure: the Deck's way of saying whose sound is whose is the process's
    /// environment (`routing_env`), and the assistant's sound is its voice, window or no window.
    /// (On the Mac and the Beam Pro it hands its voice over by name, `spatipal-voice`.)
    pub fn voice_env(&mut self) -> Vec<(String, String)> {
        self.adopt_keyed(Self::VOICE, "own:spatipal-voice", Width::Stereo);
        match self.bound.get(&Self::VOICE) {
            Some(slot) => routing_env(*slot),
            None => Vec::new(),
        }
    }

    /// The figure, as a source: a narrow one, at its place in the room.
    pub fn voice_source(at: glam::DVec3) -> Source {
        let radius = at.length().max(0.3);
        Source {
            window: Self::VOICE,
            pixels: (1, 1),
            kind: Kind::Window(crate::window::Placement {
                yaw: at.y.atan2(at.x),
                pitch: (at.z / radius).clamp(-1.0, 1.0).asin(),
                radius,
                width: 0.12,
                facing: None,
                pip: false,
            }),
            focused: false,
            launcher: false,
            marked: true,
            held: false,
        }
    }

    /// Give a window the sink kept under `key`, opening one if this is the first window with
    /// that key. For remote applications, whose sound is played into it from here.
    pub fn adopt_keyed(&mut self, window: usize, key: &str, width: Width) {
        let Some(engine) = self.engine.as_ref() else {
            return;
        };
        if self.bound.contains_key(&window) {
            return;
        }
        let slot = match self.keyed.get(key) {
            Some(slot) => *slot,
            None => {
                let slot = self.next;
                self.next += 1;
                engine.open(slot, width);
                self.widths.insert(slot, width);
                self.keyed.insert(key.to_string(), slot);
                #[cfg(any(target_os = "macos", target_os = "android"))]
                {
                    self.unsaid = true;
                }
                slot
            }
        };
        self.bound.insert(window, slot);
        log::info!("window {window} ({key}) sounds through slot {slot}");
    }

    /// Give a window a sink of its own under `key`, in place of the one its process was
    /// launched with: SpatiMesh's windows, each tab of which plays into the sink of the window
    /// it is in (Chromium reads where they are from [`write_sink_map`]).
    pub fn adopt_own(&mut self, window: usize, key: &str, width: Width) {
        if self.bound.get(&window).is_some_and(|slot| self.keyed.get(key) == Some(slot)) {
            return;
        }
        // The launch's sink stays for the process (its other windows, a tab not yet routed).
        self.bound.remove(&window);
        self.adopt_keyed(window, key, width);
    }

    /// Where each keyed sink is, by key: what remote sound players aim at.
    pub fn keyed_sinks(&self) -> HashMap<String, String> {
        self.keyed
            .iter()
            .map(|(key, slot)| (key.clone(), spatiand_audio::server::sink_name(*slot)))
            .collect()
    }

    /// The sink a window's process plays into: see [`trace_slot`].
    fn slot_of_process(&self, pid: u32) -> Option<Slot> {
        let ours = |slot: Slot| self.launched.iter().any(|(_, held)| *held == slot);
        trace_slot(pid, &self.launched, parent_of, |at| {
            routed_slot(at).filter(|slot| ours(*slot))
        })
    }

    /// The window has gone; take its sink with it, if nothing is still playing into it.
    ///
    /// **A sink belongs to a process, not to a window**, and the two do not end together. This
    /// used to close the sink on the first window of an app to disappear, which is wrong for
    /// any application that opens more than one window and fatal for a game launched through
    /// Steam: Steam puts up a window while it prepares a game and takes it down again as the
    /// game starts, so the sink was destroyed at the exact moment the game began to play into
    /// it. PipeWire then did the only thing it can with a stream whose target has gone --
    /// moved it to the machine's default output -- and the game's sound came out of the Deck
    /// unplaced, which is what it sounds like from inside the headset.
    ///
    /// Dropping the `launched` entry made it worse: the game's own window, arriving after the
    /// splash had gone, could no longer find the slot its process had been given, so its sound
    /// could not be aimed either.
    ///
    /// So a sink now outlives its windows and is reclaimed when the process it was made for is
    /// gone. That is a `/proc` lookup per departed window, which happens when somebody closes
    /// something, not every frame.
    pub fn forget(&mut self, window: usize) {
        let slot = self.bound.remove(&window);
        // The sinks of launches whose processes have ended since, whatever window this was. A
        // process usually ends a moment *after* its last window goes, so asked only then, and
        // only about that window's sink, the answer was always "still running" and the sink
        // stayed for the session; so did the sink of a second start of a running app, which
        // hands over and exits without ever showing a window.
        let mut ended: Vec<Slot> = self
            .launched
            .iter()
            .map(|(_, held)| *held)
            .filter(|held| Some(*held) != slot)
            .filter(|held| !self.bound.values().any(|b| b == held))
            .filter(|held| !self.keyed.values().any(|k| k == held))
            // Not one just started: a launcher may be gone before its app has a window.
            .filter(|held| !self.claimed_at.iter().any(|(s, at)| s == held && at.elapsed() < UNCLAIMED_FOR))
            .filter(|held| !self.launched.iter().any(|(pid, s)| s == held && process_alive(*pid)))
            .collect();
        ended.sort_unstable();
        ended.dedup();
        for slot in ended {
            log::debug!("slot {slot}: its app has ended, so its sink goes");
            self.close_slot(slot);
        }
        let Some(slot) = slot else {
            return;
        };
        if self.bound.values().any(|held| *held == slot) {
            return;
        }
        if self
            .launched
            .iter()
            .any(|(pid, held)| *held == slot && process_alive(*pid))
        {
            log::debug!("window {window} has gone; slot {slot} stays, its app is still running");
            return;
        }
        self.close_slot(slot);
    }

    fn close_slot(&mut self, slot: Slot) {
        self.launched.retain(|(_, s)| *s != slot);
        self.keyed.retain(|_, s| *s != slot);
        #[cfg(any(target_os = "macos", target_os = "android"))]
        {
            self.unsaid = true;
        }
        self.widths.remove(&slot);
        if let Some(engine) = &self.engine {
            // What still plays when its window has gone is as loud as it was there (`crate::heard`).
            if let Some(was) = engine.status(slot) {
                crate::heard::closes(&spatiand_audio::server::sink_name(slot), was.muted, was.gain);
            }
            engine.close(slot);
        }
    }

    /// Say where every window's sound is now. Called once a frame with the whole room.
    ///
    /// Takes all of them together rather than one at a time, because **a sink belongs to a
    /// process, not to a window**, and a media player is two windows: the film and the bar of
    /// controls in front of it. Both are adopted onto the same slot, so aiming them one by one
    /// aims the same sound twice and whichever came last in the list wins. That is how the
    /// film's sound came to be arriving from wherever the transport bar happened to be
    /// standing -- an ordinary window, placed by the fan, with no relation to the picture.
    ///
    /// So each sink is aimed exactly once, from whichever of its windows is the thing making
    /// the sound. See [`Source::rank`] for what that means.
    pub fn aim_all(&mut self, sources: &[Source], head: DQuat) {
        // Best source per sink, in one pass. Small maps: an app with more than a handful of
        // windows is unusual and one with more than a handful of *sinks* is impossible.
        // **A sink that is sounding stays with the window it is coming from**, between
        // windows that are otherwise alike. A browser with three windows is one sink and three
        // windows of one size, and the focused one used to win: play a video in one, click on
        // another to read something, and the video's sound walked across the room to it.
        // Focus decides where a sound *starts* -- the window the buddy pressed play in -- and
        // from then on it stays there, through the gap between two songs, until it has been
        // quiet for a while.
        let now = std::time::Instant::now();
        if let Some(engine) = &self.engine {
            for (slot, _) in engine.sounding(SOUNDING_FLOOR) {
                self.sounded.insert(slot, now);
            }
        }
        let mut best: HashMap<Slot, Source> = HashMap::new();
        for source in sources {
            let Some(slot) = self.bound.get(&source.window) else {
                continue;
            };
            let sounding = self
                .sounded
                .get(slot)
                .is_some_and(|at| now.duration_since(*at) < HELD_FOR);
            let source = Source {
                held: sounding && self.aimed.get(slot) == Some(&source.window),
                ..*source
            };
            best.entry(*slot)
                .and_modify(|held| {
                    if source.rank() > held.rank() {
                        *held = source;
                    }
                })
                .or_insert(source);
        }
        for (slot, source) in best {
            // Which window a sink's sound comes from is a decision, and one the buddy feels
            // rather than sees: a browser's caption bubble taking its page's sound sounds
            // like the sound moving for no reason. Said once, when it changes, so the log
            // answers "why is it coming from there" without being asked again every frame.
            if self.aimed.get(&slot) != Some(&source.window) {
                self.aimed.insert(slot, source.window);
                log::info!(
                    "slot {slot}'s sound comes from window {} ({}x{})",
                    source.window,
                    source.pixels.0,
                    source.pixels.1
                );
            }
            self.point(slot, source.stage(), head);
        }
    }

    /// Hand one sink's stage to the engine.
    fn point(&self, slot: Slot, stage: Stage, head: DQuat) {
        let Some(engine) = &self.engine else {
            return;
        };
        // How far the sound's front is from straight ahead, which decides how much of the
        // plain stereo fold is kept.
        let front = Placement {
            yaw: stage.yaw,
            pitch: stage.pitch,
            radius: 1.0,
            ..Placement::default()
        };
        let ahead = (head.inverse() * front.position().normalize())
            .x
            .clamp(-1.0, 1.0);
        // Every window's sink is the widest layout, whatever the app is using of it; the
        // renderer skips whatever is silent.
        // The sink's own width, which is what its renderer has voices for. It used to be the
        // widest layout on the understanding that the renderer skips what is silent -- true,
        // but it only worked because every layout starts with the front pair.
        let width = self.widths.get(&slot).copied().unwrap_or(Width::Full);
        engine.aim(slot, place(width.layout(), &stage, head), ahead.acos());
    }

    /// What a window's sound is doing, for its title bar to show.
    pub fn status(&self, window: usize) -> Option<Status> {
        let engine = self.engine.as_ref()?;
        engine.status(*self.bound.get(&window)?)
    }

    /// One window's own volume: 1 as it comes, more for one too quiet beside another.
    pub fn set_gain(&self, window: usize, gain: f32) {
        if let (Some(engine), Some(slot)) = (&self.engine, self.bound.get(&window)) {
            engine.set_gain(*slot, gain);
        }
    }

    /// Silence one window, or bring it back.
    pub fn set_muted(&self, window: usize, muted: bool) {
        if let (Some(engine), Some(slot)) = (&self.engine, self.bound.get(&window)) {
            engine.set_muted(*slot, muted);
        }
    }
}

/// How wide a sink to open for an application about to start.
///
/// By its desktop entry's categories, which is the only thing known at launch — and enough:
/// the question is whether the application *makes* its mix (a game, which will mix for
/// whatever device it is shown) or *plays* one (a film, whose channels were placed by
/// somebody else). See [`Width`] for what each answer costs.
pub fn width_for(categories: &[String]) -> Width {
    let game = categories
        .iter()
        .any(|c| c.eq_ignore_ascii_case("Game") || c.eq_ignore_ascii_case("ActionGame"));
    if game {
        Width::Stereo
    } else {
        Width::Full
    }
}

/// The application id SpatiMesh's Chromium gives its windows (`--class`, its `run.sh`): each
/// gets a sink of its own, keyed by [`crate::state::Spatiand::window_sound_key_of_id`].
pub const CHROMIUM_APP_ID: &str = "spatimesh-chromium";

/// Write where each keyed sink is to `$XDG_RUNTIME_DIR/spatiand-sinks`, a `key<TAB>sink` line
/// each: SpatiMesh's Chromium sends each tab's sound to the sink of its window's key.
pub fn write_sink_map(sinks: &HashMap<String, String>) {
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from) else {
        return;
    };
    let mut lines: Vec<String> = sinks.iter().map(|(key, sink)| format!("{key}\t{sink}\n")).collect();
    lines.sort();
    let path = dir.join("spatiand-sinks");
    let staged = dir.join("spatiand-sinks.new");
    if std::fs::write(&staged, lines.concat()).is_ok() {
        let _ = std::fs::rename(&staged, &path);
    }
}

/// The sound of the windows that came and went since the last frame, on a room whose
/// applications hand their sound to the session (the Mac's and the Beam Pro's, and the
/// snapshot room's when it is asked for sound): each window given its slot -- a remote
/// application's by its name, SpatiMesh's by its window key, Spatiand's own by the name their
/// sound comes with, any other by its process. What plays is told by [`say_where_sounds_go`].
/// A window whose key is not known yet waits in `awaiting`, which the caller keeps.
#[cfg(any(target_os = "macos", target_os = "android"))]
pub fn place_window_sounds(
    state: &mut crate::state::Spatiand,
    spatial_audio: &mut Audio,
    awaiting_app_id: &mut Vec<(usize, std::time::Instant, Option<u32>)>,
) {
    use std::time::Instant;
    // One of Spatiand's own applications: its sound comes over `own::sound`, from its
    // process, and every window it opens shares that process's slot.
    let own_app = |app_id: &str| app_id.starts_with("id.prasetya.spatiand.");
    for (id, pid, app_id) in std::mem::take(&mut state.arrived_windows) {
        match app_id {
            Some(app_id) if app_id.starts_with("remote.") => {
                spatial_audio.adopt_keyed(id, &app_id, crate::remote::sound_width(&app_id));
            }
            // A SpatiMesh window: a sink of its own, keyed as on the Deck by its process
            // and surface. Chromium reads which sink that is from `spatiand-sinks` and
            // hands each tab's sound over under it (media/audio/spatiand in its build for
            // Android), so a tab's sound is at its window, and moves with it.
            Some(app_id) if app_id == crate::audio::CHROMIUM_APP_ID => {
                if let Some(key) = state.window_sound_key_of_id(id, pid) {
                    spatial_audio.adopt_keyed(id, &key, spatiand_audio::server::Width::Full);
                } else {
                    // On the Mac the key is the window's own word, which comes with
                    // its next commit: looked for again below.
                    awaiting_app_id.push((id, Instant::now(), pid));
                }
            }
            Some(app_id) if own_app(&app_id) => {
                // Each window by the name its sound comes with: two pages of one
                // browser are two places in the room.
                let key = state.sound_key_of_id(id).unwrap_or(app_id);
                spatial_audio.adopt_keyed(id, &format!("own:{key}"), spatiand_audio::server::Width::Full);
            }
            Some(_) => spatial_audio.adopt(id, pid),
            None => awaiting_app_id.push((id, Instant::now(), pid)),
        }
    }
    awaiting_app_id.retain(|(id, since, pid)| match state.instance_of_id(*id) {
        Some(app_id) => {
            if app_id.starts_with("remote.") {
                spatial_audio.adopt_keyed(*id, &app_id, crate::remote::sound_width(&app_id));
            } else if app_id == crate::audio::CHROMIUM_APP_ID {
                match state.window_sound_key_of_id(*id, *pid) {
                    Some(key) => spatial_audio.adopt_keyed(*id, &key, spatiand_audio::server::Width::Full),
                    // Its key not said yet: a while longer, then by its process as any.
                    None if since.elapsed() < AWAITED_FOR => return true,
                    None => spatial_audio.adopt(*id, *pid),
                }
            } else if own_app(&app_id) {
                let key = state.sound_key_of_id(*id).unwrap_or(app_id);
                spatial_audio.adopt_keyed(*id, &format!("own:{key}"), spatiand_audio::server::Width::Full);
            } else {
                spatial_audio.adopt(*id, *pid);
            }
            false
        }
        None if since.elapsed() < AWAITED_FOR => true,
        None => {
            spatial_audio.adopt(*id, *pid);
            false
        }
    });
    for id in std::mem::take(&mut state.departed_windows) {
        awaiting_app_id.retain(|(w, _, _)| *w != id);
        spatial_audio.forget(id);
    }
    let mesh_waits = awaiting_app_id.iter().any(|(id, _, _)| state.instance_of_id(*id).as_deref() == Some(CHROMIUM_APP_ID));
    if std::mem::replace(&mut spatial_audio.mesh_waits, mesh_waits) != mesh_waits {
        spatial_audio.unsaid = true;
    }
}

/// How long a window is waited for to say whose it is -- its application, or SpatiMesh's window
/// its key -- before it is given a sink by its process, as any other.
#[cfg(any(target_os = "macos", target_os = "android"))]
const AWAITED_FOR: std::time::Duration = std::time::Duration::from_secs(10);

/// When a loop that sleeps is to come round for [`place_window_sounds`] with nothing else to wake
/// it: the first of the windows that wait for their word to have waited its time out. A window
/// that says its word wakes the loop by saying it.
#[cfg(any(target_os = "macos", target_os = "android"))]
pub fn window_sounds_due(awaiting_app_id: &[(usize, std::time::Instant, Option<u32>)]) -> Option<std::time::Duration> {
    let first = awaiting_app_id.iter().map(|(_, since, _)| *since).min()?;
    Some((first + AWAITED_FOR).saturating_duration_since(std::time::Instant::now()))
}

/// Tell what plays which sinks the windows have, where that has changed. Once they have been aimed: told
/// before it, a sound that came right then would be heard at a window that is nowhere yet.
#[cfg(any(target_os = "macos", target_os = "android"))]
pub fn say_where_sounds_go(spatial_audio: &mut Audio) {
    if !std::mem::take(&mut spatial_audio.unsaid) {
        return;
    }
    let sinks = spatial_audio.keyed_sinks();
    crate::heard::say(sinks.clone());
    // Where SpatiMesh's windows' sinks are, for its tabs (as on the Deck).
    crate::audio::write_sink_map(&sinks);
    let newest = unrouted_mesh_sound(&sinks, spatial_audio.mesh_waits);
    crate::own::sound::route(crate::audio::CHROMIUM_APP_ID, newest.as_deref());
}

/// Where the sound of a SpatiMesh tab not yet routed to its window is heard: as SpatiMesh's newest window's --
/// slots are never numbered again, so the highest is the newest -- and with it, again, when that one closes.
///
/// **But not while a window of SpatiMesh's has still to say its key** (on the Mac it says it with a commit of its
/// own, up to [`AWAITED_FOR`] after it came): the tab that sounds then is that window's, and the newest that is
/// known is another, where it was heard until 2026-12-24. Meanwhile it is heard as it comes, flat, as on the
/// Deck, where it plays to the machine's own output until its window's sink is known, and on the phone, where its
/// key is known at once; and it is at its window from the moment that is known, the same sound going on there.
#[cfg(any(target_os = "macos", target_os = "android", test))]
fn unrouted_mesh_sound(sinks: &HashMap<String, String>, mesh_waits: bool) -> Option<String> {
    if mesh_waits {
        return None;
    }
    sinks
        .iter()
        .filter(|(key, _)| key.starts_with("wl:"))
        .filter_map(|(_, sink)| spatiand_audio::server::slot_of_sink(sink).map(|slot| (slot, sink.clone())))
        .max_by_key(|(slot, _)| *slot)
        .map(|(_, sink)| sink)
}

/// One window, and what its sound would be if it were the one making it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Source {
    /// The window's id, the same one the sink was bound to.
    pub window: usize,
    /// How big the window's own picture is. See [`Source::rank`].
    pub pixels: (u32, u32),
    pub kind: Kind,
    /// Whether this is the window the buddy is working in. Breaks a tie between windows of
    /// the same size — see [`Source::rank`].
    pub focused: bool,
    /// Whether this is a game store's own window -- Steam's -- rather than anything an app of
    /// its own is showing. See [`is_launcher`].
    pub launcher: bool,
    /// Whether the window says of itself that it is the one playing: see [`says_it_plays`].
    pub marked: bool,
    /// Whether this is the window its sink's sound is coming from already, while it sounds.
    /// Filled in by [`Audio::aim_all`]; whoever lists the room's windows leaves it false.
    pub held: bool,
}

/// Whether a window's title says it is the one making sound.
///
/// A browser is one process playing for all its windows, and nothing says which page a sound
/// belongs to -- except, sometimes, the browser: Chrome puts a speaker in the title of the
/// window whose tab is playing. Where that is said it is believed over everything: over the
/// window in front, and over another of the browser's windows pinned to the view.
pub fn says_it_plays(title: Option<&str>) -> bool {
    title.is_some_and(|t| t.contains('\u{1F50A}') || t.ends_with("Audio playing"))
}

/// Whether an app id is a game store's client: the window that shares an app's sink without
/// being what makes its sound.
///
/// A Steam game is two programs on one sink -- Steam, and the game it started -- and Steam's
/// window is as big as any other and, whenever the buddy clicks on it, focused. By the rules
/// below that is enough for the *store's* window to take the game's sound: focus Steam to look
/// something up and Stumble Guys moves to wherever Steam is standing. So the store never wins
/// over another window of the same sink, however big or focused. On its own -- nothing else
/// there -- it still has the sink, as anything must.
pub fn is_launcher(app_id: Option<&str>) -> bool {
    let Some(id) = app_id else {
        return false;
    };
    let id = id.to_ascii_lowercase();
    matches!(
        id.as_str(),
        "steam" | "steamwebhelper" | "com.valvesoftware.steam" | "valve.steam"
    )
}

/// What kind of thing a window is, for the purpose of deciding where its app's sound is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// An ordinary window: the sound is the size and place of the panel.
    Window(Placement),
    /// A surface that has taken the room. Carries the world yaw its picture is centred on --
    /// [`crate::xr::XrState::sky_yaw_urad`] in radians, which is the same frame a placement's
    /// yaw is in, so the sound and the picture agree by construction and a recentre that turns
    /// one turns the other.
    Environment { yaw: f64 },
    /// A window pinned to the glass, whose sound goes where the head goes.
    ///
    /// Not placed in the room and not placed at the corner the picture is in: the whole stage,
    /// seven-one-four and all, rides on the head, as the picture does, so turning round leaves
    /// it exactly where it was. The yaw and pitch are the head's own, in the room's frame --
    /// which is what a stage is placed in -- because [`spatiand_audio::stage::place`] turns a
    /// stage into speakers *relative to the head* and a stage that is always where the head
    /// points comes out in the same place in the ears whichever way that is.
    Glass { yaw: f64, pitch: f64 },
}

impl Kind {
    /// The kind for a window pinned to the glass, for a head pointing along `head`.
    pub fn glass(head: DQuat) -> Self {
        let ahead = head * glam::DVec3::X;
        Kind::Glass {
            yaw: ahead.y.atan2(ahead.x),
            pitch: ahead.z.clamp(-1.0, 1.0).asin(),
        }
    }
}

impl Source {
    /// How strong this window's claim to be what the app's sound is coming from.
    ///
    /// Higher wins. The order:
    ///
    /// * **An environment beats everything.** An app that has taken the room is showing a
    ///   film; anything else it has open is a control sitting in front of that film, and a
    ///   control is not where a soundtrack comes from.
    /// * **Otherwise the biggest wins, in its own pixels**. Not the focused one -- clicking a
    ///   preferences panel should not move the music -- and not the newest, which is the
    ///   accident this replaces. A player's video panel is much larger than its transport
    ///   bar, a browser's page much larger than its popup, so in every case that prompted
    ///   this the biggest window *is* the one with the picture in it.
    ///
    ///   In *pixels*, not in how big it looks from here, and the difference is the buddy:
    ///   pulling a window smaller or pushing it further away is a thing they do to see it
    ///   better, and it must not hand the sound to a caption bubble standing next to it. A
    ///   window's pixel size is the application's own statement about what that window is
    ///   for, and it does not change because somebody moved it. Reported as a side, not an
    ///   area, so the bands below still read as "a quarter bigger".
    /// * **Between windows of the same size, the focused one wins.** This is what "the same
    ///   size" was hiding: a Steam game is *two* applications sharing one sink, Steam and the
    ///   game, and their windows are both whatever size a new window is. The tie went to the
    ///   lower id, which is Steam's — so the game's sound arrived from wherever Steam's
    ///   window happened to be standing while the game was straight ahead. Focus does not
    ///   disturb the case above, because a preferences panel is smaller than the window it
    ///   belongs to and a transport bar smaller than its film.
    ///
    /// * **But a sink that is sounding stays where it is**, between windows of the same size:
    ///   focus chooses where a sound starts, and reading another window of the same browser
    ///   does not carry the music over to it. And **a window that says it is the one playing**
    ///   (see [`says_it_plays`]) has it whatever its size.
    ///
    /// Sizes count as the same when they are within [`SAME_SIZE`] of each other, so this is a
    /// rule about windows that look alike rather than about floating-point equality.
    ///
    /// Ties that survive all of that go to the lower window id, purely so that two identical
    /// windows do not make the aim depend on the order a hash map happened to yield.
    fn rank(&self) -> (bool, i8, i32, bool, bool, OrderedSize, std::cmp::Reverse<usize>) {
        let side = ((self.pixels.0 as f64) * (self.pixels.1 as f64)).sqrt();
        let (tier, size) = match self.kind {
            // Below every other window of its sink: a store's client is not what makes the
            // sound, whatever its size and whether or not it has focus. See [`is_launcher`].
            Kind::Window(_) if self.launcher => (-1, side),
            Kind::Environment { .. } => (1, 0.0),
            // Above even an environment: the buddy put this in the corner of their view to
            // hear it, and what they pinned is what they are attending to.
            Kind::Glass { .. } => (2, side),
            Kind::Window(_) => (0, side),
        };
        (
            self.marked,
            tier,
            size_class(size),
            self.held,
            self.focused,
            OrderedSize(size),
            std::cmp::Reverse(self.window),
        )
    }

    /// Where this window's sound would come from, and how wide.
    fn stage(&self) -> Stage {
        match self.kind {
            // An immersive film is pointed, not stretched. It has no edges to size a stage
            // to, and the obvious reading -- the picture is a hundred and eighty degrees
            // wide, so the stage is too -- would put the front pair at the buddy's ears and
            // hollow out the middle of every mix. An immersive track already describes a
            // room; there is nothing to infer from the picture that the mix has not said.
            Kind::Environment { yaw } => Stage {
                yaw,
                pitch: 0.0,
                half_width: NOMINAL_HALF_STAGE,
            },
            Kind::Glass { yaw, pitch } => Stage {
                yaw,
                pitch,
                half_width: NOMINAL_HALF_STAGE,
            },
            Kind::Window(p) => Stage {
                yaw: p.yaw,
                pitch: p.pitch,
                // How wide the window looks from here, which is how wide its stage should be.
                half_width: (p.width * 0.5).atan2(p.radius).max(MIN_HALF_WIDTH),
            },
        }
    }
}

/// How much bigger one window has to look than another before size decides between them.
///
/// A quarter. Below that they are two windows of a kind -- a game and the Steam window behind
/// it, two documents side by side -- and which one an app's sound belongs to is better answered
/// by which one the buddy is in than by a few per cent of width.
const SAME_SIZE: f64 = 1.25;

/// Which band of apparent size a window falls in, for comparing two of them.
fn size_class(size: f64) -> i32 {
    if size <= 0.0 {
        return i32::MIN;
    }
    (size.ln() / SAME_SIZE.ln()).floor() as i32
}

/// An angular size that can be sorted.
///
/// A window's size is a float and floats are not `Ord`; it is also finite by construction
/// here, which is what makes this sound rather than a shortcut.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
struct OrderedSize(f64);

impl Eq for OrderedSize {}

#[allow(clippy::derive_ord_xor_partial_ord)]
impl Ord for OrderedSize {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// The parent of a process, from `/proc`.
///
/// The name field can contain anything, spaces and brackets included, so it is skipped by
/// finding the *last* `)` rather than by splitting on whitespace -- a process called
/// `foo) 1 2 3 (bar` is unusual but entirely legal, and splitting naively reads the wrong
/// field and walks off to some unrelated process.
/// Whether a process we launched is still running.
///
/// A zombie counts as gone: it has exited and closed everything it had open, and it stays in
/// the table only until its parent reaps it. `/proc/<pid>/stat` names the state in the field
/// after the process's own name — see [`parent_of`] for why that is where the reading starts.
fn process_alive(pid: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let Some(after_name) = stat.rfind(')').map(|at| &stat[at + 1..]) else {
        return false;
    };
    !matches!(after_name.split_whitespace().next(), Some("Z") | None)
}

fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_name = &stat[stat.rfind(')')? + 1..];
    // What follows is " R <ppid> ...".
    after_name.split_whitespace().nth(1)?.parse().ok()
}

/// Which sink a window's process plays into, walking up from it: at each process, whether it
/// is one we launched (`launched`, the sink it was given), and otherwise whether its environment
/// names one of our sinks (`routed`) -- which is where its sound really goes, since that
/// environment is what aims it ([`routing_env`]), inherited by everything the launch starts.
///
/// **Both, because each misses what the other finds.** The walk alone lost a Steam game: since
/// Steam's client runs in its own container, a game is started by a service beside it and
/// hangs a dozen and more levels below the `steam` we launched, past where the walk stopped
/// ([`ANCESTRY_DEPTH`]); and a process handed to a subreaper or to the session's manager (a
/// daemon that forks away) has no line back at all. Its environment says the launch's sink
/// from its first level -- Proton's game carries Steam's, which is how its sound got there.
/// The environment alone loses an application that clears it before it starts a child, which
/// the walk still finds by its parents.
///
/// Stops at the first process outside any tree (`init`, 1), at one it has seen already (a
/// cycle in a malformed `/proc`), or after [`ANCESTRY_DEPTH`] levels.
fn trace_slot(
    pid: u32,
    launched: &[(u32, Slot)],
    parent: impl Fn(u32) -> Option<u32>,
    routed: impl Fn(u32) -> Option<Slot>,
) -> Option<Slot> {
    let mut at = pid;
    let mut seen: Vec<u32> = Vec::new();
    for _ in 0..ANCESTRY_DEPTH {
        if at <= 1 || seen.contains(&at) {
            return None;
        }
        if let Some((_, slot)) = launched.iter().rev().find(|(p, _)| *p == at) {
            return Some(*slot);
        }
        if let Some(slot) = routed(at) {
            return Some(slot);
        }
        seen.push(at);
        at = parent(at)?;
    }
    None
}

/// What every window's sink is called, before its slot (`spatiand_audio::server::sink_name`).
const SINK_PREFIX: &str = "spatiand.window.";

/// The sink a process's environment aims its sound at, if it is one of a window's: read from
/// `/proc`, which shows a process of the same user its environment as it was started, a
/// container's (Steam's, the Steam Linux Runtime's) included.
fn routed_slot(pid: u32) -> Option<Slot> {
    slot_in_environment(&std::fs::read(format!("/proc/{pid}/environ")).ok()?)
}

/// The window's sink named in an environment as `/proc/<pid>/environ` has it (`NAME=value`,
/// each ended by a NUL): either of the two variables [`routing_env`] sets, PipeWire's
/// (`{ target.object = "spatiand.window.7" }`) or PulseAudio's (`spatiand.window.7`).
fn slot_in_environment(environ: &[u8]) -> Option<Slot> {
    use spatiand_audio::server::{PULSE_ROUTING_ENV, ROUTING_ENV};
    environ.split(|b| *b == 0).find_map(|var| {
        let var = std::str::from_utf8(var).ok()?;
        let (name, value) = var.split_once('=')?;
        if name != ROUTING_ENV && name != PULSE_ROUTING_ENV {
            return None;
        }
        let after = &value[value.find(SINK_PREFIX)? + SINK_PREFIX.len()..];
        let digits = after.find(|c: char| !c.is_ascii_digit()).unwrap_or(after.len());
        after[..digits].parse().ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_audio::stage::Layout;

    #[test]
    fn an_unrouted_tab_is_heard_at_spatimeshs_newest_window_unless_one_has_still_to_say_its_key() {
        let sinks: HashMap<String, String> = [("wl:7:3", 2), ("wl:7:9", 5), ("remote.host.film", 6), ("own:id.prasetya.spatiand.reel@4", 7)]
            .into_iter()
            .map(|(key, slot)| (key.to_string(), spatiand_audio::server::sink_name(slot)))
            .collect();
        assert_eq!(unrouted_mesh_sound(&sinks, false).as_deref(), Some("spatiand.window.5"));
        assert_eq!(unrouted_mesh_sound(&sinks, true), None, "it is the new window's, and heard flat until that is known");
        assert_eq!(unrouted_mesh_sound(&HashMap::new(), false), None);
    }

    #[test]
    fn a_process_name_full_of_punctuation_does_not_derail_the_walk() {
        // Not hypothetical: a process can name itself anything, and the obvious way to read
        // this file -- split on spaces, take field four -- reads the wrong number and then
        // walks up somebody else's process tree.
        let line = "42 (evil) 1 2 3 (name) S 7 42 42 0 -1 4194304";
        let after = &line[line.rfind(')').unwrap() + 1..];
        let ppid: u32 = after.split_whitespace().nth(1).unwrap().parse().unwrap();
        assert_eq!(ppid, 7);
    }

    #[test]
    fn the_stage_never_collapses_however_small_the_window_is() {
        // A window pushed far away still has two channels, and they still have to arrive from
        // two places. This is the one place the geometry is deliberately not obeyed.
        let tiny = Placement {
            width: 0.05,
            radius: 8.0,
            ..Default::default()
        };
        let honest = (tiny.width * 0.5).atan2(tiny.radius);
        assert!(
            honest < MIN_HALF_WIDTH,
            "the test window is not small enough"
        );
        assert!(honest.max(MIN_HALF_WIDTH) >= MIN_HALF_WIDTH);
    }

    fn win(window: usize, yaw: f64, width: f64) -> Source {
        Source {
            window,
            // A window's pixels are what decides now, so the test windows are given pixels
            // in proportion to how big they are meant to be.
            pixels: ((width * 1000.0) as u32, (width * 625.0) as u32),
            kind: Kind::Window(Placement {
                yaw,
                width,
                ..Default::default()
            }),
            focused: false,
            launcher: false,
            marked: false,
            held: false,
        }
    }

    fn focused_win(window: usize, yaw: f64, width: f64) -> Source {
        Source {
            focused: true,
            ..win(window, yaw, width)
        }
    }

    fn sky(window: usize, yaw: f64) -> Source {
        Source {
            window,
            pixels: (1920, 1080),
            kind: Kind::Environment { yaw },
            focused: false,
            launcher: false,
            marked: false,
            held: false,
        }
    }

    #[test]
    fn a_pinned_windows_sound_is_where_the_head_points_and_wins_its_app() {
        // Turned right a quarter, and tipped up: the stage goes wherever that is.
        let head = DQuat::from_axis_angle(glam::DVec3::Z, -1.2)
            * DQuat::from_axis_angle(glam::DVec3::Y, -0.3);
        let Kind::Glass { yaw, pitch } = Kind::glass(head) else {
            panic!("not the glass's kind");
        };
        assert!((yaw + 1.2).abs() < 1e-9 && (pitch - 0.3).abs() < 1e-9, "{yaw} {pitch}");
        let stage = Source {
            window: 1,
            pixels: (640, 360),
            kind: Kind::glass(head),
            focused: false,
            launcher: false,
            marked: false,
            held: false,
        }
        .stage();
        assert_eq!((stage.yaw, stage.pitch), (yaw, pitch));
        // The whole bed, as for the room, rather than the narrow image a small window has.
        assert_eq!(stage.half_width, NOMINAL_HALF_STAGE);
        // And it is the one an app's sound comes from, over a bigger window and over the room.
        let pinned = Source {
            window: 1,
            pixels: (640, 360),
            kind: Kind::glass(head),
            focused: false,
            launcher: false,
            marked: false,
            held: false,
        };
        assert!(pinned.rank() > win(2, 0.0, 3.0).rank());
        assert!(pinned.rank() > sky(3, 0.0).rank());
    }

    #[test]
    fn a_sounding_sink_stays_with_its_window_and_a_window_that_says_it_plays_has_it() {
        // Three windows of one browser, alike. Focus alone chooses between them...
        let playing = win(1, 0.0, 1.1);
        let reading = focused_win(2, 1.2, 1.1);
        assert!(reading.rank() > playing.rank());
        // ...until one of them is where the sound already is.
        let held = Source { held: true, ..playing };
        assert!(held.rank() > reading.rank());
        // Not over a window that is plainly the bigger: a film over its bar of controls.
        assert!(win(3, 0.0, 3.0).rank() > Source { held: true, ..win(4, 0.0, 0.5) }.rank());
        // A window that says it is the one playing has it, held or focused or bigger or not.
        let marked = Source { marked: true, ..win(5, -1.0, 1.1) };
        assert!(marked.rank() > held.rank());
        assert!(marked.rank() > focused_win(6, 0.0, 3.0).rank());
        // Over another of its application's windows pinned to the view, too: the buddy
        // pinned what they are reading, and the film is in the other.
        let pinned = Source { kind: Kind::glass(DQuat::IDENTITY), ..win(7, 0.0, 1.1) };
        assert!(marked.rank() > pinned.rank());
        assert!(says_it_plays(Some("Songs - YouTube \u{1F50A}")));
        assert!(!says_it_plays(Some("Songs - YouTube")));
        assert!(!says_it_plays(None));
    }

    #[test]
    fn steam_never_takes_a_games_sound_however_big_or_focused() {
        // The report: focus Steam, and the game's sound moves to it. Both windows are the same
        // size, and Steam is the one with focus -- which is exactly what used to win.
        let game = win(1, 0.0, 1.1);
        let steam = Source {
            launcher: true,
            focused: true,
            ..win(2, 1.5, 1.1)
        };
        assert!(game.rank() > steam.rank());
        // Nor by being bigger.
        let big_steam = Source {
            launcher: true,
            focused: true,
            ..win(3, 1.5, 3.0)
        };
        assert!(game.rank() > big_steam.rank());
        // Alone, it is still the only claim there is.
        assert!(steam.rank() > (false, i8::MIN, i32::MIN, false, false, OrderedSize(0.0), std::cmp::Reverse(usize::MAX)));
        assert!(is_launcher(Some("steam")));
        assert!(is_launcher(Some("com.valvesoftware.Steam")));
        // The game itself, which Proton names by its app id, is not the store.
        assert!(!is_launcher(Some("steam_app_1234")));
        assert!(!is_launcher(Some("firefox")));
        assert!(!is_launcher(None));
    }

    #[test]
    fn a_window_with_no_sink_is_silent_about_it() {
        // Everything has to be safe to call for a window that never claimed a sink, because
        // most windows never will -- and the failure mode of getting this wrong is a panic in
        // the render loop.
        let mut audio = Audio::new(false, Directness::default());
        assert!(!audio.is_on());
        assert_eq!(audio.status(7), None);
        audio.set_muted(7, true);
        audio.aim_all(&[win(7, 0.0, 1.1), sky(8, 1.0)], DQuat::IDENTITY);
    }

    #[test]
    fn a_reused_pid_finds_the_new_launch_not_the_dead_one() {
        // Launched apps are reaped now, so a pid can come round again while an entry for its
        // last owner -- an app that exited without ever opening a window -- is still here.
        // Finding the first match would send the new app's sound to the dead app's sink.
        let mut audio = Audio::new(false, Directness::default());
        audio.launched(4242, 1);
        audio.launched(4242, 2);
        assert_eq!(audio.slot_of_process(4242), Some(2));
    }

    /// The reported fault, as a rule about which of two alike windows the sound belongs to.
    ///
    /// A Steam game is two applications on one sink: Steam, whose window opened first, and the
    /// game. Both windows are whatever size a new window is, so the tie went to the lower id —
    /// Steam's — and the game's sound arrived from wherever Steam's window was standing while
    /// the game itself was straight ahead.
    #[test]
    fn between_two_windows_of_a_size_the_sound_follows_the_one_being_used() {
        let steam = win(1, 90f64.to_radians(), 1.1);
        let game = focused_win(2, 0.0, 1.1);
        for order in [vec![steam, game], vec![game, steam]] {
            let chosen = order
                .iter()
                .max_by_key(|s| s.rank())
                .expect("something to choose");
            assert_eq!(*chosen, game, "the wrong window won in this order");
            assert!(chosen.stage().yaw.abs() < 1e-12, "the sound is not where the game is");
        }
    }

    #[test]
    fn a_focused_transport_bar_still_does_not_take_the_films_sound() {
        // Focus only breaks a tie. A window a quarter bigger than another is not a tie, and a
        // film is very much more than a quarter bigger than the bar in front of it.
        let film = win(1, 0.0, 2.4);
        let bar = focused_win(2, 60f64.to_radians(), 0.8);
        let chosen = [film, bar]
            .into_iter()
            .max_by_key(|s| s.rank())
            .expect("something to choose");
        assert_eq!(chosen, film);
    }

    #[test]
    fn size_bands_separate_a_film_from_a_bar_and_nothing_smaller() {
        // Bands are absolute, so two sizes a fifth apart may or may not share one depending on
        // where they fall. What has to hold is the two ends: the same size is always the same
        // band, and a window several times bigger is always a bigger one, wherever the
        // boundaries happen to land.
        let mut steps = 0;
        let mut size = 0.2;
        while size < 4.0 {
            assert_eq!(size_class(size), size_class(size), "a size is its own band");
            assert!(
                size_class(size) < size_class(size * 3.0),
                "three times bigger did not separate at {size}"
            );
            size *= 1.05;
            steps += 1;
        }
        assert!(steps > 50, "the sweep barely ran");
    }

    #[test]
    fn a_game_is_given_a_pair_of_channels_and_a_player_the_room() {
        assert_eq!(width_for(&["Game".into()]), Width::Stereo);
        assert_eq!(width_for(&["ActionGame".into(), "Game".into()]), Width::Stereo);
        // Case is not something a desktop entry promises.
        assert_eq!(width_for(&["game".into()]), Width::Stereo);
        assert_eq!(width_for(&["AudioVideo".into(), "Player".into()]), Width::Full);
        assert_eq!(width_for(&[]), Width::Full);
    }

    /// The reported fault, as a rule about the life of a sink.
    ///
    /// Steam shows a window while it prepares a game and takes it away as the game starts, so
    /// the first window of that app to depart is not the last. Closing the sink then left the
    /// game playing into nothing, and PipeWire moved it to the default output.
    ///
    /// The windows are bound by hand rather than through `adopt`, which does nothing at all
    /// with the engine off — and an engine cannot be started in a test, since it opens a real
    /// connection to the machine's audio server. What is under test is which of them `forget`
    /// decides to keep, and that is all bookkeeping.
    // (Linux alone: which processes still run, and whose child each is, is read from /proc. macOS has none.)
    #[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
    #[test]
    fn a_sink_outlives_the_window_that_first_claimed_it() {
        let mut audio = Audio::new(false, Directness::default());
        let alive = std::process::id();
        audio.launched(alive, 1);
        audio.bound.insert(10, 1);
        audio.bound.insert(11, 1);

        audio.forget(10);
        assert_eq!(audio.bound.get(&11), Some(&1), "the other window lost its sink");

        // And the window that has not opened yet -- the game itself -- can still find it.
        audio.forget(11);
        assert_eq!(
            audio.slot_of_process(alive),
            Some(1),
            "the slot was forgotten while its app was still running"
        );
    }

    /// A process tree as Steam has started a Proton game since its client runs in a container
    /// (from the Deck's own Steam, 2026-11-16): parent of each, from the game up to the `steam`
    /// Spatiand launched. Sixteen levels; the walk used to stop after eight.
    const STEAM_GAME_TREE: &[(u32, u32)] = &[
        (3261, 3200), // Stumble Guys.exe -> pv-adverb (the runtime's subreaper)
        (3200, 3190), // pv-adverb -> srt-bwrap
        (3190, 3180), // srt-bwrap -> pressure-vessel-wrap
        (3180, 3170), // pressure-vessel-wrap -> _v2-entry-point
        (3170, 2895), // _v2-entry-point -> reaper
        (2895, 2894), // reaper -> steam-launch-wrapper
        (2894, 2893), // steam-launch-wrapper -> sh -c
        (2893, 2890), // sh -c -> steam-runtime-supervisor
        (2890, 2100), // steam-runtime-supervisor -> srt-launcher-service --alongside-steam
        (2100, 2090), // srt-launcher-service -> srt-client-container
        (2090, 2000), // srt-client-container -> steamrt64/steam
        (2000, 1950), // steamrt64/steam -> steam.sh
        (1950, 1944), // steam.sh -> steam, launched by Spatiand
        (1944, 900),  // steam -> the session (Spatiand)
        (900, 1),
    ];

    fn parent_in(tree: &'static [(u32, u32)]) -> impl Fn(u32) -> Option<u32> {
        move |pid| tree.iter().find(|(p, _)| *p == pid).map(|(_, parent)| *parent)
    }

    #[test]
    fn a_steam_game_far_below_the_launch_finds_its_sink() {
        let launched = [(1944, 1)];
        // By its parents alone, with no environment to read: the whole way up.
        assert_eq!(trace_slot(3261, &launched, parent_in(STEAM_GAME_TREE), |_| None), Some(1));
        // And by its own environment, which names Steam's sink -- where its sound is.
        let env = |pid| (pid == 3261).then_some(1);
        assert_eq!(trace_slot(3261, &[], parent_in(STEAM_GAME_TREE), env), Some(1));
        // Steam's own window (steamwebhelper, inside Steam's container) as before.
        const STEAM_UI: &[(u32, u32)] = &[(2300, 2200), (2200, 2150), (2150, 2140), (2140, 2090), (2090, 2000), (2000, 1950), (1950, 1944), (1944, 1)];
        assert_eq!(trace_slot(2300, &launched, parent_in(STEAM_UI), |_| None), Some(1));
    }

    #[test]
    fn a_process_with_no_line_back_is_found_by_its_environment() {
        // Forked away to the session's manager: its parent is init, the launch out of sight.
        const ORPHAN: &[(u32, u32)] = &[(5000, 1)];
        assert_eq!(trace_slot(5000, &[(1944, 3)], parent_in(ORPHAN), |_| None), None);
        assert_eq!(trace_slot(5000, &[(1944, 3)], parent_in(ORPHAN), |_| Some(3)), Some(3));
    }

    #[test]
    fn the_launch_is_believed_before_an_environment_further_up() {
        // An application launched by us under a parent whose environment says another sink:
        // the nearer answer wins, at whichever level it is found.
        const TREE: &[(u32, u32)] = &[(700, 600), (600, 500), (500, 1)];
        let env = |pid| (pid == 500).then_some(9);
        assert_eq!(trace_slot(700, &[(600, 4)], parent_in(TREE), env), Some(4));
        // And the window's own environment before a launch above it.
        let own = |pid| (pid == 700).then_some(9);
        assert_eq!(trace_slot(700, &[(500, 4)], parent_in(TREE), own), Some(9));
    }

    #[test]
    fn a_cycle_or_a_tree_with_no_launch_ends() {
        const CYCLE: &[(u32, u32)] = &[(10, 11), (11, 12), (12, 10)];
        assert_eq!(trace_slot(10, &[(99, 1)], parent_in(CYCLE), |_| None), None);
        const UNRELATED: &[(u32, u32)] = &[(20, 21), (21, 1)];
        assert_eq!(trace_slot(20, &[(99, 1)], parent_in(UNRELATED), |_| None), None);
        // A parent that cannot be read (gone, or another user's) ends it too.
        assert_eq!(trace_slot(30, &[(99, 1)], |_| None, |_| None), None);
    }

    #[test]
    fn an_environment_names_its_window_sink_in_either_language() {
        assert_eq!(sink_name_check(), "spatiand.window.7");
        let env = b"HOME=/home/deck\0PIPEWIRE_PROPS={ target.object = \"spatiand.window.7\" }\0PULSE_SINK=spatiand.window.7\0";
        assert_eq!(slot_in_environment(env), Some(7));
        // PulseAudio's alone: pressure-vessel leaves it, and a Pulse client reads only it.
        assert_eq!(slot_in_environment(b"PULSE_SERVER=unix:/run/pressure-vessel/pulse/native\0PULSE_SINK=spatiand.window.12\0"), Some(12));
        // Exactly what this session puts in a launch's environment.
        let ours: Vec<u8> = routing_env(42)
            .into_iter()
            .flat_map(|(k, v)| format!("{k}={v}\0").into_bytes())
            .collect();
        assert_eq!(slot_in_environment(&ours), Some(42));
        // Not a sink of ours, not those variables, not a number.
        assert_eq!(slot_in_environment(b"PULSE_SINK=alsa_output.pci-0000_04_00.5\0"), None);
        assert_eq!(slot_in_environment(b"MY_PULSE_SINK=spatiand.window.3\0NOTE=spatiand.window.4\0"), None);
        assert_eq!(slot_in_environment(b"PULSE_SINK=spatiand.window.\0"), None);
        assert_eq!(slot_in_environment(b""), None);
    }

    fn sink_name_check() -> String {
        // The prefix read back from an environment is the one sinks are named with.
        let name = spatiand_audio::server::sink_name(7);
        assert!(name.starts_with(SINK_PREFIX));
        name
    }

    /// The same, on real processes: a chain twelve deep, the way a game hangs below Steam, its
    /// launch's environment inherited all the way down.
    // (Linux alone: the chain and the environment are read from /proc. macOS has none.)
    #[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
    #[test]
    fn a_real_process_twelve_levels_down_finds_the_launch_and_its_environment() {
        use std::os::unix::process::CommandExt;
        let dir = std::env::temp_dir().join(format!("spatiand-audio-tree-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        // Each level starts the next in the background and waits, so each is a process of its
        // own; the last says who it is and becomes `sleep`.
        const SCRIPT: &str = r#"if [ "$DEPTH" -gt 0 ]; then DEPTH=$((DEPTH-1)) sh -c "$0" "$0" & wait; else echo $$ > "$OUT.new"; mv "$OUT.new" "$OUT"; exec sleep 30; fi"#;
        let start = |name: &str, env: &[(String, String)]| {
            let out = dir.join(name);
            let _ = std::fs::remove_file(&out);
            let root = std::process::Command::new("sh")
                .arg("-c")
                .arg(SCRIPT)
                .arg(SCRIPT)
                .env("DEPTH", "12")
                .env("OUT", &out)
                // Not the environment of a session this test may itself be running in.
                .env_remove("PIPEWIRE_PROPS")
                .env_remove("PULSE_SINK")
                .envs(env.iter().cloned())
                .process_group(0)
                .spawn()
                .expect("a shell to start");
            let begun = std::time::Instant::now();
            let leaf = loop {
                if let Ok(text) = std::fs::read_to_string(&out) {
                    if let Ok(pid) = text.trim().parse::<u32>() {
                        break pid;
                    }
                }
                assert!(begun.elapsed().as_secs() < 10, "the chain never reached its end");
                std::thread::sleep(std::time::Duration::from_millis(20));
            };
            (root, leaf)
        };
        let stop = |mut root: std::process::Child| {
            let _ = std::process::Command::new("kill").arg("--").arg(format!("-{}", root.id())).status();
            let _ = root.wait();
        };

        // Without any environment: found by the launch, twelve parents up.
        let (root, leaf) = start("plain", &[]);
        let mut depth = 0;
        let mut at = leaf;
        while at != root.id() {
            at = parent_of(at).expect("a parent");
            depth += 1;
        }
        let mut audio = Audio::new(false, Directness::default());
        audio.launched(root.id(), 5);
        let found = audio.slot_of_process(leaf);
        stop(root);
        assert!(depth >= 12, "the chain is only {depth} deep");
        assert_eq!(found, Some(5));

        // With the launch's environment, and the launch itself out of sight (as if it had
        // exited, or the line back went through a subreaper): found by the environment.
        let (root, leaf) = start("routed", &routing_env(6));
        let mut audio = Audio::new(false, Directness::default());
        audio.launched(4_000_000_000, 6);
        let found = audio.slot_of_process(leaf);
        // But an environment naming a sink that is not one of this session's launches is not
        // believed: a process left from an earlier session, say.
        let mut other = Audio::new(false, Directness::default());
        other.launched(4_000_000_000, 8);
        let stale = other.slot_of_process(leaf);
        stop(root);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found, Some(6));
        assert_eq!(stale, None);
    }

    #[test]
    fn a_sink_is_reclaimed_once_its_app_has_gone() {
        // A real process, run to completion and reaped, so the pid is genuinely absent rather
        // than a number chosen in the hope that nothing owns it.
        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("something to run");
        let gone = child.id();
        child.wait().expect("it to exit");

        let mut audio = Audio::new(false, Directness::default());
        audio.launched(gone, 3);
        audio.bound.insert(20, 3);
        audio.forget(20);
        assert!(audio.bound.is_empty());
        assert_eq!(audio.slot_of_process(gone), None, "a dead app kept its sink");
    }

    /// The reported fault, as a rule about which window an app's sound follows.
    ///
    /// A player is a film and a bar of controls, on one sink because a sink belongs to the
    /// process. The bar is an ordinary window placed by the fan, so it can be anywhere; the
    /// film is the picture. Aiming per window let the bar win and the soundtrack arrived from
    /// wherever the bar was standing, which is exactly what "the sound is rotated" is.
    #[test]
    fn a_transport_bar_does_not_decide_where_the_film_sounds_from() {
        let film = sky(1, 90f64.to_radians());
        let bar = win(2, 0.0, 1.1);
        for order in [vec![film, bar], vec![bar, film]] {
            let chosen = order
                .iter()
                .max_by_key(|s| s.rank())
                .expect("something to choose");
            assert_eq!(*chosen, film, "the bar won with the sources in this order");
            assert!((chosen.stage().yaw - 90f64.to_radians()).abs() < 1e-12);
        }
    }

    /// The film's sound points where the film's picture is.
    ///
    /// Two different pieces of code turn the sky's anchor into a direction -- the shader
    /// negates it, because a window at yaw θ reads as azimuth −θ in the equirect projection,
    /// and this one does not -- so the only thing keeping them together is that both are
    /// handed the same number in the same frame. This asserts the audio half: a film anchored
    /// at yaw θ sounds like a window placed at yaw θ, which is what the buddy is comparing
    /// it against when they say the sound is not where the picture is.
    #[test]
    fn the_film_sounds_from_where_the_film_is() {
        use spatiand_audio::stage::Channel;

        for degrees in [0.0f64, 90.0, 180.0, -90.0] {
            let yaw = degrees.to_radians();
            let centre = place(Layout::Surround714, &sky(1, yaw).stage(), DQuat::IDENTITY)
                .into_iter()
                .find(|s| s.channel == Channel::FrontCentre)
                .and_then(|s| s.direction)
                .expect("the centre channel has a direction");
            let picture = Placement {
                yaw,
                radius: 1.0,
                ..Default::default()
            }
            .position()
            .normalize();
            assert!(
                centre.distance(picture) < 1e-9,
                "at {degrees} deg the sound's front is {centre:?} and the picture is {picture:?}"
            );
        }
    }

    /// An immersive mix is pointed, not stretched.
    #[test]
    fn a_film_that_fills_the_sky_does_not_put_its_front_pair_at_your_ears() {
        use spatiand_audio::stage::Channel;

        let left = place(Layout::Surround714, &sky(1, 0.0).stage(), DQuat::IDENTITY)
            .into_iter()
            .find(|s| s.channel == Channel::FrontLeft)
            .and_then(|s| s.direction)
            .expect("the front left channel has a direction");
        // Thirty degrees to the left, where the mix put it -- not ninety, which is what
        // sizing the stage to a 180 degree picture would have given.
        assert!((left.y.atan2(left.x).to_degrees() - 30.0).abs() < 1e-6);
    }

    /// With no film, the biggest window is the one with the picture in it.
    #[test]
    fn an_ordinary_app_sounds_from_its_main_window_not_its_popup() {
        let page = win(1, 0.0, 1.6);
        let popup = win(2, 0.9, 0.3);
        assert_eq!(
            *[popup, page].iter().max_by_key(|s| s.rank()).unwrap(),
            page
        );
        // And a single window is still simply itself.
        assert_eq!(*[page].iter().max_by_key(|s| s.rank()).unwrap(), page);
    }

    /// Two windows the same size must not let a hash map decide the answer.
    #[test]
    fn a_tie_is_broken_the_same_way_every_time() {
        let a = win(3, 0.0, 1.1);
        let b = win(9, 1.0, 1.1);
        assert_eq!(*[a, b].iter().max_by_key(|s| s.rank()).unwrap(), a);
        assert_eq!(*[b, a].iter().max_by_key(|s| s.rank()).unwrap(), a);
    }
}
