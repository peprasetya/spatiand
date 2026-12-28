//! The volume buttons on the top of the Deck, and the volume keys on anything plugged in.
//!
//! The rocker is not part of the controller. It is wired to the embedded controller's keyboard
//! -- `AT Translated Set 2 keyboard`, the same device that carries the power button -- so to
//! libinput it is simply a keyboard with two keys on it, and its presses arrived exactly where
//! every other keypress did: at the focused application, as `KEY_VOLUMEUP`. Nothing turned the
//! volume. An application with focus received a key it had no use for; with nothing focused
//! the press went nowhere at all.
//!
//! So these three keys are taken before anything else sees them, and do what the sidecar's
//! volume control does. A USB or Bluetooth keyboard's media keys arrive through the same
//! device path and are handled by the same code, which is the point of doing it here rather
//! than in anything Deck-shaped.
//!
//! **A controller layout's Volume up, Volume down and Mute are the same three keys**, on the Deck,
//! the phone and the Mac ([`Repeat::take`]). They were sent to the window in front, as the rocker
//! had been, and turned nothing. So too with a host's game in front: the volume heard is this
//! machine's, and the rocker turns it there as everywhere.
//!
//! ## Holding a button
//!
//! libinput reports a press and a release and nothing in between -- it deliberately drops the
//! kernel's autorepeat -- so holding the rocker changed the volume by one step and then
//! stopped. Every system this is replacing repeats while the button is held, so [`Repeat`]
//! does it here, on the frame clock.
//!
//! ## Not on the frame loop
//!
//! [`Mixer`] has a thread of its own, which does what is asked in order and reports the level back
//! for the sidecar to show. It was made for `wpctl`, which took 27 ms a call: some eighty for a
//! step, six frames at 72 Hz with the world frozen to the head. Since 2026-12-24 none is started:
//! the volume and the lists are what PipeWire last told of them over the engine's own connection
//! (`crate::system`), and the thread waits for nothing but its next job.
//!
//! On the phone and the Mac it is there for a layout's keys alone: a Mac's default output is turned
//! by the Deck's steps (`mac::volume`), the phone's media volume by the phone's own, as its buttons
//! turn it (`Volume.java`).
//!
//! ## Reading it back
//!
//! The sidecar also shows the volume as it stands, and lists the outputs and inputs. The same
//! thread hands them over, and switches the default device.
//!
//! The same thread rather than one beside it, because a reading is only true until the next
//! change. Taken on another thread, a reading could start just before a button press and
//! land just after its report, and the slider would show the old level for the next two
//! seconds. On one thread a reading and a change cannot overlap, and a reading that something
//! was asked for during is thrown away -- see [`publish`].
//!
//! ## Shown in the room
//!
//! The same thread tells the room what the volume is, each time it sets it and each time it
//! reads it, and the room shows it when that is a change ([`crate::volume_shown`]): the rocker, a
//! keyboard's keys, the sidecar's slider, and a change made by anything else. The reading of
//! the volume is therefore taken whether or not a sidecar is up; only the device lists wait
//! for one.
//!
//! ## When it is read
//!
//! When the sound server says something changed (`crate::system::on_sound_changed`): the engine's own
//! connection to PipeWire is told of each output and input as it comes, changes or goes, of a
//! volume or a mute that anything sets, and of which one is the default. So another program's
//! change shows within [`SETTLE`], a headset plugged in is in the lists as soon, and nothing is
//! read while nothing changes. Besides that, it is read once at the start, after a change made
//! here (a key, the slider, a device chosen) and when a list is opened ([`Mixer::look_now`]);
//! never on a clock. The owner, 2026-12-08: checks on events, nothing run in the background on a
//! timer. (Until 2026-12-01 the volume was read every two seconds; from 2026-12-09 to 12-24 a
//! `pw-mon` told of the changes, but not of another default.)

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How far one press moves the volume, as a fraction of full.
///
/// Twenty presses from silence to full, which is what Plasma uses and close to what game mode
/// does, so the rocker feels the same in every mode on the machine.
pub const STEP: f32 = 0.05;

/// How long a button has to be held before it starts repeating.
///
/// Long enough that a single deliberate press never turns into two.
const REPEAT_DELAY: Duration = Duration::from_millis(400);

/// How often a held button steps once it is repeating.
///
/// Silence to full in about a second and a half: quick enough that nobody holds the button
/// wondering whether it is working, slow enough to let go on the level wanted.
const REPEAT_EVERY: Duration = Duration::from_millis(80);

/// How long after the sound server says something changed the reading is taken: its changes
/// come several at once (a device plugged in is a dozen), and one reading does for all.
const SETTLE: Duration = Duration::from_millis(150);

/// How long after a change made here the sound server's word of a change is taken for that
/// change's own echo. The reading waits this long: in the middle of a slider drag the finger is
/// ahead of the sound server, and a reading would drag the handle back to where it had been.
const OWN_ECHO: Duration = Duration::from_millis(300);

/// Evdev codes, from `linux/input-event-codes.h`.
const KEY_MUTE: u32 = 113;
const KEY_VOLUMEDOWN: u32 = 114;
const KEY_VOLUMEUP: u32 = 115;

/// Whether the output was muted when this thread last read it or set it: what a change of
/// level alone is shown with, the level being all that it touched.
static MUTED: AtomicBool = AtomicBool::new(false);

/// Tell the room the volume as just read, or that there is none to read. Not on the phone and the
/// Mac, which hear of every change from the system, those made here too ([`crate::volume_shown`]).
fn show(state: Option<(f32, bool)>) {
    if !cfg!(target_os = "linux") {
        return;
    }
    match state {
        Some((level, muted)) => {
            MUTED.store(muted, Ordering::Relaxed);
            crate::volume_shown::tell(level, muted);
        }
        None => crate::volume_shown::forget(),
    }
}

/// What a volume key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Volume {
    Up,
    Down,
    Mute,
}

impl Volume {
    /// The volume key this evdev code is, if it is one.
    pub fn of(code: u32) -> Option<Volume> {
        match code {
            KEY_VOLUMEUP => Some(Volume::Up),
            KEY_VOLUMEDOWN => Some(Volume::Down),
            KEY_MUTE => Some(Volume::Mute),
            _ => None,
        }
    }
}

/// The level one step up or down from `current`, landing on the step grid.
///
/// On the grid rather than exactly one step away, so that a volume the sidecar's slider left at
/// 47% goes to 50% and 45% rather than 52% and 42% -- and so that a few presses always land on
/// a round number that can be found again. Clamped to 0..1: the slider will not go above unity
/// because the Deck's speakers distort there, and neither will this.
pub fn stepped(current: f32, up: bool) -> f32 {
    // How close to a grid line counts as on it, in steps. Generous on purpose: what
    // another mixer set and rounded can be anywhere within half a hundredth of it -- a tenth
    // of a step -- and a level that is really on the grid must not be taken for one a hair
    // short of it, or pressing up does nothing visible.
    const ON_GRID: f32 = 0.15;
    let position = current.clamp(0.0, 1.0) / STEP;
    let next = if up {
        (position + ON_GRID).floor() + 1.0
    } else {
        (position - ON_GRID).ceil() - 1.0
    };
    (next * STEP).clamp(0.0, 1.0)
}

/// Which volume button is held, and when it next repeats.
#[derive(Debug, Default)]
pub struct Repeat {
    held: Option<(Volume, Instant)>,
}

impl Repeat {
    /// A key that went down or came up, on a keyboard, the rocker or a controller's layout. True for
    /// a volume key, which is taken: `turn` is asked for its step as it goes down, [`Self::due`]
    /// says the next ones while it is held, and no window is given it.
    pub fn take(&mut self, code: u32, pressed: bool, now: Instant, turn: impl FnOnce(Volume)) -> bool {
        let Some(key) = Volume::of(code) else { return false };
        if pressed {
            self.press(key, now);
            turn(key);
        } else {
            self.release(key);
        }
        true
    }

    /// A volume button went down. Mute does not repeat -- holding it toggling on and off would
    /// be nonsense -- so only the two steps are remembered.
    pub fn press(&mut self, key: Volume, now: Instant) {
        self.held = match key {
            Volume::Up | Volume::Down => Some((key, now + REPEAT_DELAY)),
            Volume::Mute => None,
        };
    }

    /// A volume button came up. Only the one being held stops it: releasing the other half of
    /// the rocker, which can happen when a thumb rolls across it, leaves the held one going.
    pub fn release(&mut self, key: Volume) {
        if self.held.is_some_and(|(held, _)| held == key) {
            self.held = None;
        }
    }

    /// The step due this frame, if one is.
    ///
    /// At most one per call, however long the frame was: a stall should not turn into a jump,
    /// and the next frame is never more than a few milliseconds away.
    pub fn due(&mut self, now: Instant) -> Option<Volume> {
        let (key, next) = self.held?;
        if now < next {
            return None;
        }
        // Keep the cadence when on time; start it afresh from now when a frame has run long,
        // rather than scheduling the next step in the past and paying it out immediately.
        let following = if next + REPEAT_EVERY > now {
            next + REPEAT_EVERY
        } else {
            now + REPEAT_EVERY
        };
        self.held = Some((key, following));
        Some(key)
    }
}

/// Something for the volume worker to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    /// A volume key.
    Key(Volume),
    /// Go to this level, as the sidecar's slider does.
    Set(f32),
}

/// What a run of changes adds up to, starting from `current`.
///
/// Returned as the level to set -- `None` when nothing touched it -- and whether to flip the
/// mute and whether to clear it. Pure, so that what the worker does with a backlog can be
/// tested without an audio server.
///
/// Changes are applied in order rather than netted, because a step lands on the grid: up then
/// down from 47% is 45%, not 47%, and only walking them reproduces that.
pub fn settle(current: f32, changes: &[Change]) -> (Option<f32>, bool, bool) {
    let mut level = None;
    let mut toggle = false;
    let mut unmute = false;
    for change in changes {
        match *change {
            Change::Key(Volume::Mute) => toggle = !toggle,
            Change::Key(key) => {
                let up = key == Volume::Up;
                level = Some(stepped(level.unwrap_or(current), up));
                // Turning it up is a request to hear something; still muted while the number
                // climbs is the one outcome that is certainly not what was meant. It also
                // overrides a mute flip earlier in the same backlog, which it has outlived.
                if up {
                    unmute = true;
                    toggle = false;
                }
            }
            Change::Set(value) => level = Some(value.clamp(0.0, 1.0)),
        }
    }
    (level, toggle, unmute)
}

/// Something for the worker to do.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Job {
    Volume(Change),
    /// Make this device, by PipeWire node id, the default.
    Default(u32),
    /// Read the volume and the lists now rather than at the next poll: the room's list of
    /// sound devices has just opened.
    Look,
    /// The sound server says something changed (`crate::system::on_sound_changed`).
    Changed,
}

/// What the worker hands back, each piece taken once by the frame loop.
struct Shared {
    /// The volume, as a button last set it or a poll last read it. `Some(None)` is a reading
    /// that found none to read.
    level: Mutex<Option<Option<f32>>>,
    /// The outputs and inputs, as a poll last read them.
    devices: Mutex<Option<crate::sidecar::Audio>>,
    /// Whether the lists have been looked for since the last poll. See [`Mixer::take_devices`].
    watching: AtomicBool,
}

/// The volume and the audio devices, changed and read on a thread of their own. See the
/// module notes for why.
pub struct Mixer {
    to: mpsc::Sender<Job>,
    shared: Arc<Shared>,
}

impl Mixer {
    pub fn start() -> Mixer {
        let (to, from) = mpsc::channel::<Job>();
        let shared = Arc::new(Shared {
            level: Mutex::new(None),
            devices: Mutex::new(None),
            // Set from the start, so the first poll is not skipped for want of anyone having
            // asked yet: the sidecar should have its lists when it is first drawn.
            watching: AtomicBool::new(true),
        });
        let worker = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("volume".into())
            .spawn(move || work(&from, &worker));
        let changed = to.clone();
        crate::system::on_sound_changed(move || _ = changed.send(Job::Changed));
        if let Err(e) = spawned {
            log::warn!(
                "no volume thread ({e}); volume keys will do nothing and the sidecar will \
                 show no volume or devices"
            );
        }
        Mixer { to, shared }
    }

    /// Ask for a change. Never waits.
    pub fn send(&self, change: Change) {
        self.ask(Job::Volume(change));
    }

    /// Make a device the default. Never waits.
    ///
    /// The volume is read again straight after, because the level shown belongs to whichever
    /// output is the default and has to follow the choice.
    pub fn choose_device(&self, id: u32) {
        self.ask(Job::Default(id));
        if let Ok(mut devices) = self.shared.devices.lock() {
            devices.take();
        }
    }

    /// Read the lists now, for a list that has just opened. Never waits.
    pub fn look_now(&self) {
        self.shared.watching.store(true, Ordering::Relaxed);
        let _ = self.to.send(Job::Look);
    }

    /// Hand a job over, and drop any level still waiting to be picked up: it was set or read
    /// before this job, which makes it out of date the moment the job is done. The other half
    /// of [`publish`].
    fn ask(&self, job: Job) {
        let _ = self.to.send(job);
        if let Ok(mut level) = self.shared.level.lock() {
            level.take();
        }
    }

    /// The volume the worker last set or read, once, for the sidecar to show. `Some(None)`
    /// means it was read and there was none -- no sound server, or no output to be the
    /// default.
    pub fn take_level(&self) -> Option<Option<f32>> {
        self.shared.level.lock().ok()?.take()
    }

    /// The outputs and inputs as last read, once.
    ///
    /// Also what keeps them being read. The sidecar calls this every frame it is up; with no
    /// sidecar nothing does, and the worker stops handing over lists nobody will see. (The volume
    /// it reads regardless: the room shows a change of it, sidecar or none.)
    pub fn take_devices(&self) -> Option<crate::sidecar::Audio> {
        self.shared.watching.store(true, Ordering::Relaxed);
        self.shared.devices.lock().ok()?.take()
    }
}

/// The worker: jobs as they arrive, and a reading when one is due -- at the start, and soon
/// after the sound server said something changed. Nothing is read on a clock.
fn work(from: &mpsc::Receiver<Job>, shared: &Shared) {
    let mut backlog: Vec<Job> = Vec::new();
    // Due straight away, so the sidecar has a volume and its lists before its first frame.
    let mut next_poll = Some(Instant::now());
    // When a change was last made here: the sound server's word of it follows.
    let mut own_change: Option<Instant> = None;
    loop {
        if backlog.is_empty() {
            let job = match next_poll {
                Some(due) => from.recv_timeout(due.saturating_duration_since(Instant::now())),
                // Nothing due: wait for something to do, however long that is.
                None => from.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            match job {
                Ok(job) => backlog.push(job),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let lists = shared.watching.swap(false, Ordering::Relaxed);
                    poll(from, shared, &mut backlog, lists);
                    next_poll = None;
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        // The sound server's word that something changed: read soon, not now -- and no sooner
        // than a change of our own has had its echo. It moves the reading up, never back.
        if backlog.first() == Some(&Job::Changed) {
            backlog.remove(0);
            let after = read_after(Instant::now(), own_change);
            next_poll = Some(next_poll.map_or(after, |due| due.min(after)));
            continue;
        }
        // Everything that queued up while the last job was being done, in one go. A held
        // button sends faster than two calls to the audio server finish, and working through
        // a backlog one call at a time would carry on changing the volume after the button
        // had been let go.
        backlog.extend(from.try_iter());
        // Changes up to the next device switch, and the switch on its own pass: a step taken
        // before the switch was a step on the old output. Whatever is left stays in the
        // backlog, which is what tells `publish` that a report is already out of date.
        let run = backlog
            .iter()
            .take_while(|job| matches!(job, Job::Volume(_)))
            .count();
        if run == 0 {
            match backlog.remove(0) {
                Job::Default(id) => {
                    crate::system::set_default_device(id);
                    poll(from, shared, &mut backlog, true);
                    // It is read as chosen from the first moment. Whether the session manager took it is read once
                    // it has had the time to: where it did not, nothing changes and nothing would be said.
                    next_poll = Some(Instant::now() + OWN_ECHO);
                }
                Job::Look => poll(from, shared, &mut backlog, true),
                Job::Volume(_) | Job::Changed => {}
            }
            own_change = Some(Instant::now());
        } else {
            let changes: Vec<Change> = backlog
                .drain(..run)
                .filter_map(|job| match job {
                    Job::Volume(change) => Some(change),
                    Job::Default(_) | Job::Look | Job::Changed => None,
                })
                .collect();
            if let Some(level) = apply(&changes) {
                publish(&shared.level, Some(level), from, &mut backlog);
            }
            own_change = Some(Instant::now());
        }
        // What was just done was read back as it was done (a level set, a device chosen and
        // read); what the sound server makes of it, it says itself.
    }
}

/// When to read after the sound server said, at `now`, that something changed.
fn read_after(now: Instant, own_change: Option<Instant>) -> Instant {
    let settled = now + SETTLE;
    match own_change {
        Some(own) if own + OWN_ECHO > settled => own + OWN_ECHO,
        _ => settled,
    }
}

/// Read the volume and, with `lists`, both device lists, and hand them over.
///
/// The volume first, because it is what a device switch is waiting on. Abandoned as soon as
/// anything is asked for: a button pressed mid-poll should not wait another 30 ms behind a
/// list, and whatever was read next would be out of date before it was handed over.
///
/// The room is told the volume by the same rule as the sidecar: a reading that something was
/// asked for during is of a volume about to be replaced, and showing it would flash the old
/// number before the new.
fn poll(from: &mpsc::Receiver<Job>, shared: &Shared, backlog: &mut Vec<Job>, lists: bool) {
    let state = crate::system::volume_state();
    if publish(&shared.level, state.map(|(level, _)| level), from, backlog) {
        show(state);
    }
    if !lists || !backlog.is_empty() {
        return;
    }
    publish(&shared.devices, crate::system::audio_devices(), from, backlog);
}

/// Hand something the worker set or read to the frame loop -- unless a job arrived while it
/// was being done, which makes it out of date.
///
/// A reading describes the sound server as it was before that job. Handed over anyway, it
/// would put back what the job replaced: a device switch would have its tick jump back to the
/// old device, and a slider set just as a poll finished would snap back to the old level and
/// stay there until the next poll. Dropping it costs little: a button reports its own level,
/// a switch is followed by a poll, a slider already shows where it is, and whatever is left
/// the next poll puts right.
///
/// Checked with the slot locked, and [`Mixer::ask`] empties the slot after sending, so a
/// stale value cannot slip past on either side: if the job was sent before this looks it is
/// seen here, and if after, the frame loop throws the value away itself.
///
/// True when it was handed over.
fn publish<T>(
    slot: &Mutex<Option<T>>,
    value: T,
    from: &mpsc::Receiver<Job>,
    backlog: &mut Vec<Job>,
) -> bool {
    if let Ok(mut slot) = slot.lock() {
        backlog.extend(from.try_iter());
        if backlog.is_empty() {
            *slot = Some(value);
            return true;
        }
    }
    false
}

/// A phone's volume goes by steps of its own, a fifteenth of it or so, and a level half such a step
/// on can come back as the one it was: the keys turn it, one by one, as the phone's buttons do.
#[cfg(target_os = "android")]
fn apply(changes: &[Change]) -> Option<f32> {
    for change in changes {
        if let Change::Key(key) = change {
            crate::android::sound::turn_volume(*key);
        }
    }
    None
}

/// Make a batch of changes against the real audio server, and return the level to show if a
/// button moved it.
#[cfg(not(target_os = "android"))]
fn apply(changes: &[Change]) -> Option<f32> {
    // Read only when a step needs somewhere to start from. A slider position is absolute and a
    // mute flip does not care, and each read is another 27 ms.
    let needs_current = changes
        .iter()
        .any(|c| matches!(c, Change::Key(Volume::Up | Volume::Down)));
    let current = if needs_current {
        match crate::system::volume() {
            Some(v) => v,
            None => {
                log::warn!("a volume key was pressed but the volume cannot be read");
                return None;
            }
        }
    } else {
        0.0
    };
    let (level, toggle, unmute) = settle(current, changes);
    let mut report = None;
    if let Some(level) = level {
        crate::system::set_volume(level);
        // Reported back only when a button moved it. A slider already shows where it is, and
        // during a drag this batch is behind the finger: reporting it would snap the slider
        // back to a value it has already left, for a frame, on every batch.
        if needs_current {
            log::info!("volume {:.0}% -> {:.0}%", current * 100.0, level * 100.0);
            report = Some(level);
        }
    }
    if unmute {
        crate::system::set_muted(false);
    } else if toggle {
        crate::system::toggle_mute();
    }
    // For the room to show (`crate::volume_shown`): every change made here, a slider's
    // included -- the sidecar is in the buddy's hands, and the glasses are where they look.
    // A flipped mute is read back, since which way it now is was the sound server's to say;
    // a level is told as it was set, with the mute as last known, at no further call.
    if toggle && !unmute {
        show(crate::system::volume_state());
    } else if let Some(level) = level {
        show(Some((level, !unmute && MUTED.load(Ordering::Relaxed))));
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn a_reading_after_the_sound_servers_word_waits_out_our_own_echo() {
        let now = Instant::now();
        // Somebody else's change: read once it has settled.
        assert_eq!(read_after(now, None), now + SETTLE);
        assert_eq!(read_after(now, Some(now - Duration::from_secs(5))), now + SETTLE);
        // Ours of a moment ago -- a slider being dragged: not before the echo is over.
        let own = now - Duration::from_millis(20);
        assert_eq!(read_after(now, Some(own)), own + OWN_ECHO);
    }

    #[test]
    fn only_the_three_volume_keys_are_taken() {
        assert_eq!(Volume::of(115), Some(Volume::Up));
        assert_eq!(Volume::of(114), Some(Volume::Down));
        assert_eq!(Volume::of(113), Some(Volume::Mute));
        // The power button is on the same device, and a letter is what a keyboard is for.
        for other in [116, 30, 1, 0] {
            assert_eq!(Volume::of(other), None, "code {other} was taken");
        }
    }

    #[test]
    fn a_step_lands_on_the_grid() {
        assert!(approx(stepped(0.47, true), 0.50));
        assert!(approx(stepped(0.47, false), 0.45));
    }

    #[test]
    fn a_level_already_on_the_grid_moves_by_exactly_one_step() {
        // Including when wpctl reads it back a hair short, which is how 0.5 comes back.
        for level in [0.50, 0.4999, 0.5001, 0.496, 0.504] {
            assert!(approx(stepped(level, true), 0.55), "{level} up");
            assert!(approx(stepped(level, false), 0.45), "{level} down");
        }
    }

    #[test]
    fn the_ends_hold() {
        assert!(approx(stepped(1.0, true), 1.0));
        assert!(approx(stepped(0.98, true), 1.0));
        assert!(approx(stepped(0.0, false), 0.0));
        assert!(approx(stepped(0.02, false), 0.0));
        // Above unity -- something else set it there -- comes down onto the scale.
        assert!(approx(stepped(1.3, false), 0.95));
    }

    #[test]
    fn twenty_presses_is_silence_to_full() {
        let mut level = 0.0;
        for _ in 0..20 {
            level = stepped(level, true);
        }
        assert!(approx(level, 1.0));
    }

    #[test]
    fn a_quick_press_does_not_repeat() {
        let t = Instant::now();
        let mut r = Repeat::default();
        r.press(Volume::Up, t);
        assert_eq!(r.due(t + Duration::from_millis(100)), None);
        r.release(Volume::Up);
        assert_eq!(r.due(t + Duration::from_secs(5)), None);
    }

    #[test]
    fn holding_repeats_after_the_delay_and_then_steadily() {
        let t = Instant::now();
        let mut r = Repeat::default();
        r.press(Volume::Down, t);
        assert_eq!(r.due(t + REPEAT_DELAY - Duration::from_millis(1)), None);
        assert_eq!(r.due(t + REPEAT_DELAY), Some(Volume::Down));
        assert_eq!(r.due(t + REPEAT_DELAY + Duration::from_millis(10)), None);
        assert_eq!(r.due(t + REPEAT_DELAY + REPEAT_EVERY), Some(Volume::Down));
    }

    #[test]
    fn a_long_frame_is_one_step_not_a_jump() {
        let t = Instant::now();
        let mut r = Repeat::default();
        r.press(Volume::Up, t);
        let late = t + REPEAT_DELAY + REPEAT_EVERY * 10;
        assert_eq!(r.due(late), Some(Volume::Up));
        assert_eq!(r.due(late), None, "a stalled frame paid out more than once");
    }

    #[test]
    fn mute_never_repeats() {
        let t = Instant::now();
        let mut r = Repeat::default();
        r.press(Volume::Mute, t);
        assert_eq!(r.due(t + Duration::from_secs(5)), None);
    }

    /// A layout's Volume up, Volume down and Mute turn the volume and are no window's; its other keys
    /// are. By the layout's own engine and the way every room loop takes, with the volume stood in for.
    #[test]
    fn a_layouts_volume_keys_turn_the_volume_and_go_to_no_window() {
        use spatiand_mapper::{engine::Engine, Binding, Button, Snapshot};
        let mut layout = spatiand_mapper::templates::desktop();
        for (button, code) in [(Button::L4, 115), (Button::R4, 114), (Button::L5, 113), (Button::B, 30)] {
            layout.sets[0].controls.buttons.insert(button, Binding::key(code));
        }
        let mut engine = Engine::new(layout);
        let frame = Duration::from_micros(13_889);
        let start = Instant::now();
        let mut now = start;
        let mut repeat = Repeat::default();
        let mut was: Vec<u16> = Vec::new();
        // The stand-in: a level and a mute, turned as the worker turns the real ones.
        let (mut level, mut muted) = (0.40f32, false);
        let mut window: Vec<(u32, bool)> = Vec::new();
        let mut hold = |button: Option<Button>, frames: u32, level: &mut f32, muted: &mut bool, window: &mut Vec<(u32, bool)>| {
            let mut steps = 0;
            for _ in 0..frames {
                now += frame;
                let held = Snapshot { buttons: button.into_iter().fold(Default::default(), |all: spatiand_mapper::Buttons, b| all.with(b)), ..Default::default() };
                let keys = engine.step(&held, frame.as_secs_f64()).keys;
                let mut turn = |key: Volume| {
                    steps += 1;
                    let (to, toggle, unmute) = settle(*level, &[Change::Key(key)]);
                    *level = to.unwrap_or(*level);
                    *muted = !unmute && (*muted != toggle);
                };
                for (code, pressed) in crate::controls::key_changes(&was, &keys) {
                    if repeat.take(code, pressed, now, &mut turn) {
                        continue;
                    }
                    window.push((code, pressed));
                }
                if let Some(key) = repeat.due(now) {
                    turn(key);
                }
                was = keys;
            }
            steps
        };
        // Pressed and let go of: one step, on the grid.
        assert_eq!(hold(Some(Button::L4), 5, &mut level, &mut muted, &mut window), 1);
        assert_eq!(hold(None, 60, &mut level, &mut muted, &mut window), 0);
        assert!(approx(level, 0.45), "{level}");
        // Held for a second, it goes on as the rocker does: after 400 ms, every 80 or so.
        let steps = hold(Some(Button::R4), 72, &mut level, &mut muted, &mut window);
        assert!((7..=9).contains(&steps), "{steps}");
        assert!(approx(level, 0.45 - steps as f32 * STEP), "{level}");
        assert_eq!(hold(None, 60, &mut level, &mut muted, &mut window), 0, "let go of, it goes on");
        // Mute is once for a press, however long, and back again with the next.
        assert_eq!(hold(Some(Button::L5), 72, &mut level, &mut muted, &mut window), 1);
        assert!(muted);
        hold(None, 5, &mut level, &mut muted, &mut window);
        hold(Some(Button::L5), 5, &mut level, &mut muted, &mut window);
        hold(None, 5, &mut level, &mut muted, &mut window);
        assert!(!muted);
        assert_eq!(window, [], "the window was given a volume key");
        // Any other key is the window's.
        assert_eq!(hold(Some(Button::B), 40, &mut level, &mut muted, &mut window), 0);
        hold(None, 2, &mut level, &mut muted, &mut window);
        assert_eq!(window, [(30, true), (30, false)]);
    }

    #[test]
    fn releasing_the_other_half_of_the_rocker_does_not_stop_the_held_one() {
        let t = Instant::now();
        let mut r = Repeat::default();
        r.press(Volume::Up, t);
        r.release(Volume::Down);
        assert_eq!(r.due(t + REPEAT_DELAY), Some(Volume::Up));
    }

    #[test]
    fn a_backlog_is_walked_in_order_not_netted() {
        let up = Change::Key(Volume::Up);
        let down = Change::Key(Volume::Down);
        // Up then down from 47% is 45%: the first step lands on 50, the second on 45.
        let (level, _, _) = settle(0.47, &[up, down]);
        assert!(approx(level.unwrap(), 0.45));
    }

    #[test]
    fn a_held_button_backlog_adds_up() {
        let up = Change::Key(Volume::Up);
        let (level, _, unmute) = settle(0.20, &[up, up, up]);
        assert!(approx(level.unwrap(), 0.35));
        assert!(unmute, "turning it up should unmute");
    }

    #[test]
    fn turning_it_down_leaves_a_mute_alone() {
        let (level, toggle, unmute) = settle(0.5, &[Change::Key(Volume::Down)]);
        assert!(approx(level.unwrap(), 0.45));
        assert!(!toggle && !unmute);
    }

    #[test]
    fn two_mute_presses_cancel() {
        let mute = Change::Key(Volume::Mute);
        assert_eq!(settle(0.5, &[mute]), (None, true, false));
        assert_eq!(settle(0.5, &[mute, mute]), (None, false, false));
    }

    #[test]
    fn turning_it_up_after_muting_is_heard() {
        let (_, toggle, unmute) = settle(0.5, &[Change::Key(Volume::Mute), Change::Key(Volume::Up)]);
        assert!(unmute && !toggle);
    }

    #[test]
    fn the_slider_and_the_buttons_are_one_path() {
        // A slider position is absolute; a step after it starts from there, not from whatever
        // was read before the batch.
        let (level, _, _) = settle(0.9, &[Change::Set(0.30), Change::Key(Volume::Up)]);
        assert!(approx(level.unwrap(), 0.35));
        let (level, _, _) = settle(0.9, &[Change::Set(1.7)]);
        assert!(approx(level.unwrap(), 1.0), "the slider cannot go past unity either");
    }

    /// A mixer with no worker behind it, so the frame loop's side can be tested without a
    /// sound server. The receiver stands in for the worker's end of the queue.
    fn idle_mixer() -> (Mixer, mpsc::Receiver<Job>) {
        let (to, from) = mpsc::channel();
        let shared = Arc::new(Shared {
            level: Mutex::new(None),
            devices: Mutex::new(None),
            watching: AtomicBool::new(false),
        });
        (Mixer { to, shared }, from)
    }

    #[test]
    fn a_reading_with_nothing_asked_for_is_handed_over() {
        let (_mixer, from) = idle_mixer();
        let slot = Mutex::new(None);
        let mut backlog = Vec::new();
        assert!(publish(&slot, Some(0.4), &from, &mut backlog));
        assert_eq!(slot.lock().unwrap().take(), Some(Some(0.4)));
    }

    #[test]
    fn a_reading_that_something_was_asked_for_during_is_dropped() {
        // The buddy taps another output while the poll is reading the volume of the old one.
        let (mixer, from) = idle_mixer();
        mixer.choose_device(7);
        let slot = Mutex::new(None);
        let mut backlog = Vec::new();
        // Not handed over, and so not told to the room either: see `poll`.
        assert!(!publish(&slot, Some(0.4), &from, &mut backlog));
        assert_eq!(*slot.lock().unwrap(), None, "the old output's volume was handed over");
        assert_eq!(backlog, vec![Job::Default(7)], "the switch has to be kept to be done next");
    }

    #[test]
    fn asking_for_something_drops_a_reading_already_handed_over() {
        // The other order: the reading was published just before the tap, and has to go too.
        let (mixer, _from) = idle_mixer();
        *mixer.shared.level.lock().unwrap() = Some(Some(0.4));
        mixer.send(Change::Set(0.8));
        assert_eq!(mixer.take_level(), None, "the slider would snap back to 40%");

        *mixer.shared.level.lock().unwrap() = Some(Some(0.4));
        *mixer.shared.devices.lock().unwrap() = Some(crate::sidecar::Audio::default());
        mixer.choose_device(7);
        assert_eq!(mixer.take_level(), None);
        assert_eq!(mixer.take_devices(), None, "the tick would jump back to the old output");
    }

    #[test]
    fn only_a_sidecar_that_is_looking_keeps_the_lists_being_read() {
        let (mixer, _from) = idle_mixer();
        assert!(!mixer.shared.watching.load(Ordering::Relaxed));
        mixer.take_devices();
        assert!(mixer.shared.watching.load(Ordering::Relaxed));
    }
}
