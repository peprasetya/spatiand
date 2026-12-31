//! Where a sound that is handed to the room is heard: at the window of the name it comes under.
//!
//! Each comes on a thread of its own: a host's application's, one of Spatiand's own, one of the phone's or the
//! Mac's that is taken off its speakers. Which window has which sink only the room knows (`crate::audio`). It
//! says so here ([`say`]), and every sound looks with every piece of it that comes.
//!
//! **A name whose window is not known yet is not one that has none.** As it comes, a sound is in both ears at
//! its full volume, whatever has been done to its window: muted, or turned down. So one that comes before the
//! room has seen its window waits. But some have none, and are heard as they come on purpose: the assistant's
//! voice while no figure is shown, or a VR application's own mix. It is the room that tells the two apart: once
//! it has been round all its windows since the name came ([`been_round`]), it has seen the window if there is
//! one. So no time is guessed, and nobody waits meanwhile: what comes is kept, and handed on when it is known.
//!
//! **What comes from a window that has closed is not heard**: a host's is still on its way then, and an
//! application ends a little after its window. One that goes on for half a second is heard as it comes.
//!
//! **But as loud as its window was.** Whoever muted a window has muted what sounds in it, and closing it is not to
//! bring that back, in both ears at its full volume: it stays muted, and what was turned down stays turned down, for
//! as long as that sound goes on. (The owner, 2026-12-28.) It has no end but the sound's own: the next that comes
//! under its name is another. Nor does it outlast a window: one that the name gets has a setting of its own.
//! (A host's application has one sound for as long as the link lasts. That the application has ended there the host says
//! ([`spatiand_stream::control::HostMessage::Exited`], [`ended`]): started again, it is another. From a host that does
//! not say it, it is quiet until a window of it opens.)
//!
//! **An application of the Mac's is taken off the Mac's own speakers only while the room has its sound**, and that is
//! while it has a window on show here -- and for as long as it goes on after that, if it was muted or turned down
//! ([`Sound::is_turned_down`]): let go of, it would be on those speakers at its full volume. Whether it still plays
//! only macOS knows, and so the Mac's app says when it has ended ([`Sound::ends`]).

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

/// What the room has said.
#[derive(Default)]
struct Room {
    /// The sink of each window that has one, by the name its sound comes under.
    sinks: HashMap<String, String>,
    /// How loud a window was as it closed, by its sink, for those that were muted (0) or turned down: until each
    /// sound that was there has looked, which one that pauses does when it goes on. No sink is numbered again.
    left: HashMap<String, f32>,
    /// How many times what sounds under a name has ended, for those that ended while their sound went on ([`ended`]).
    ended: HashMap<String, u64>,
    /// How often it has been round its windows.
    rounds: u64,
    kept: handed::Kept,
}

fn room() -> MutexGuard<'static, Room> {
    static ROOM: OnceLock<Mutex<Room>> = OnceLock::new();
    ROOM.get_or_init(Default::default).lock().unwrap_or_else(PoisonError::into_inner)
}

impl Room {
    /// Spatiand's own applications' windows are kept under `own:`, and SpatiMesh is told the sinks themselves
    /// (`crate::audio::write_sink_map`): each of its tabs comes under its window's.
    fn sink_of(&self, name: &str) -> Option<&String> {
        let own = || self.sinks.get(&format!("own:{name}"));
        self.sinks.get(name).or_else(own).or_else(|| self.sinks.values().find(|sink| *sink == name))
    }
}

/// A session begins, maybe after another in this process, as the phone's can. The windows of that one had numbers
/// that its own have again, and what still waited for one of them is not to be heard now.
#[cfg(any(target_os = "macos", target_os = "android", test))]
pub fn begins() {
    let mut room = room();
    room.sinks.clear();
    room.left.clear();
    let before = std::mem::take(&mut room.kept);
    drop(room);
    before.let_go();
}

/// The sink of each window that has one, by name. The room says so once each of them has been given its place.
pub fn say(sinks: HashMap<String, String>) {
    let mut room = room();
    room.sinks = sinks;
    room.kept.look_again();
}

/// The window that has this sink closes, muted or so loud. This is said before [`say`] leaves its sink out. (One that
/// was turned up is no reason for its sound to be louder than it comes.)
pub fn closes(sink: &str, muted: bool, gain: f32) {
    let level = if muted { 0.0 } else { gain };
    if level < 1.0 {
        room().left.insert(sink.to_string(), level);
    }
}

/// **The application whose sound comes under this name has ended**, a host's, whose sound goes on: with the next one that
/// is started there, which nobody has muted. Its window may be on show here for a moment still, and until then it counts.
pub fn ended(name: &str) {
    *room().ended.entry(name.to_string()).or_default() += 1;
}

/// The room has been round its windows, those among them that have opened since the last time, and has said which
/// have a sink; or it has none to go round, as with no glasses. This is not for where it sets out: a round that is
/// left half way, as for glasses that have just come, has not seen them all.
pub fn been_round() {
    let mut room = room();
    room.rounds += 1;
    room.kept.look_again();
    // A loop asleep with no glasses goes round again for a sound that waits for its rounds.
    if room.rounds < room.kept.rounds_wanted {
        drop(room);
        crate::wake::room();
    }
}

/// The slot of the window of this name, while there is one.
#[cfg(target_os = "android")]
pub fn slot_of(name: &str) -> Option<spatiand_audio::server::Slot> {
    room().sink_of(name).and_then(|sink| spatiand_audio::server::slot_of_sink(sink))
}

/// Where a sound is heard.
#[derive(Debug, Clone, PartialEq)]
enum Place {
    /// At the window that has this sink.
    At(String),
    /// It has no window: as it comes, which is 1, or as loud as its last one was.
    Nowhere(f32),
    /// Not to be said yet: the room may not have seen its window.
    NotYet,
    /// Nowhere at all: its window has closed, just now or muted.
    Closed,
}

/// The name a sound comes under, and what is known of its window.
#[derive(Default)]
struct Name {
    name: String,
    /// How often the room had been round when the name came. None once it has seen its window.
    since: Option<u64>,
    /// Whether the sound has had a window, under this name or one before it.
    had_one: bool,
    /// The sink of the window it is at, until it is seen that there is none any more.
    at: Option<String>,
    /// How loud that was as it closed, where it was muted or turned down.
    left: Option<f32>,
    /// How many times what sounds here had ended when it was at that window ([`ended`]).
    ended: u64,
    /// How much of the sound has come with no window for it, in frames.
    without: usize,
}

/// So much of a sound is not heard after its window has closed: half a second, in frames.
const CLOSING: usize = 24_000;

impl Name {
    /// The sound comes under this name from now on.
    fn becomes(&mut self, name: &str) {
        if self.name != name {
            self.name = name.to_string();
            self.since = Some(room().rounds);
            // Only a window that was there has a sink to be named after.
            self.had_one |= name.starts_with("spatiand.window.");
        }
    }

    /// Where the next so many frames of it are heard.
    fn place(&mut self, frames: usize) -> Place {
        let room = room();
        let ended = room.ended.get(&self.name).copied().unwrap_or(0);
        if let Some(sink) = room.sink_of(&self.name) {
            if self.at.as_ref() != Some(sink) {
                self.ended = ended;
            }
            (self.since, self.had_one, self.without) = (None, true, 0);
            (self.at, self.left) = (Some(sink.clone()), None);
            return Place::At(sink.clone());
        }
        if let Some(sink) = self.at.take() {
            self.left = room.left.get(&sink).copied();
        }
        if self.ended != ended {
            // (The last of it may still be on its way, as when a window has closed.)
            (self.ended, self.left, self.without) = (ended, None, 0);
        }
        // When the name came the room may have been on its way round, and past the window: that one is not enough.
        if self.since.is_some_and(|since| room.rounds < since + 2) {
            return Place::NotYet;
        }
        self.without += frames;
        let level = self.left.unwrap_or(1.0);
        if level == 0.0 || self.had_one && self.without <= CLOSING {
            Place::Closed
        } else {
            Place::Nowhere(level)
        }
    }

    /// Whether it is muted or turned down: at its window, on show or put away, or since the last one closed.
    #[cfg(any(target_os = "macos", test))]
    fn is_turned_down(&self) -> bool {
        use handed::engine;
        let room = room();
        let Some(sink) = room.sink_of(&self.name).or(self.at.as_ref()) else {
            return self.left.is_some();
        };
        // One that has just closed has left its level already, also where the room has still to say that it has gone.
        let open = || engine::slot_of_sink(sink).and_then(engine::level_of);
        room.left.get(sink).copied().or_else(open).is_some_and(|level| level < 1.0)
    }
}

/// Sounds that are handed over: all of them on the phone and the Mac, and a host's on Linux.
mod handed {
    #[cfg(any(target_os = "macos", test))]
    use std::collections::BTreeMap;
    use std::sync::{Arc, Condvar, Mutex, Once, PoisonError};
    #[cfg(any(target_os = "macos", test))]
    use std::time::{Duration, Instant};

    #[cfg(not(all(test, target_os = "linux")))]
    pub(super) use spatiand_audio::server as engine;
    /// The phone's and the Mac's, with nothing at its end.
    #[cfg(all(test, target_os = "linux"))]
    pub(super) use spatiand_audio::server_fed as engine;

    use super::{room, Name, Place};

    /// One sound, from whichever thread it is handed over.
    #[derive(Clone)]
    pub struct Sound(Arc<Mutex<Handed>>);

    struct Handed {
        player: engine::Player,
        name: Name,
        channels: usize,
        /// What has not been handed on yet, interleaved.
        pieces: Vec<i16>,
        /// Where the last of it was heard, for the log.
        last: Option<Place>,
    }

    impl Sound {
        pub fn new(player: engine::Player) -> Sound {
            Sound(Arc::new(Mutex::new(Handed { player, name: Name::default(), channels: 0, pieces: Vec::new(), last: None })))
        }

        /// The next of it, interleaved 16-bit, `channels` of it, and the name it comes under.
        pub fn feed(&self, name: &str, pcm: &[i16], channels: usize) {
            let mut handed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            handed.name.becomes(name);
            if handed.channels != channels {
                handed.pieces.clear();
                handed.channels = channels;
            }
            let waited = !handed.pieces.is_empty();
            handed.pieces.extend_from_slice(pcm);
            if !handed.waits() {
                return;
            }
            let mut room = room();
            if !waited {
                room.kept.sounds.push(self.clone());
            }
            // It waits for the room to go round twice since its name came: a loop asleep with
            // no glasses -- a round each time it wakes -- is woken for them, where nothing else
            // would wake it and the sound would wait for good.
            let wanted = handed.name.since.map_or(0, |since| since + 2);
            if room.kept.rounds_wanted < wanted {
                room.kept.rounds_wanted = wanted;
                drop(room);
                crate::wake::room();
            }
        }

        fn waits(&self) -> bool {
            self.0.lock().unwrap_or_else(PoisonError::into_inner).waits()
        }

        /// Whether it is muted or turned down in the room, by a window that it has or had.
        #[cfg(any(target_os = "macos", test))]
        pub fn is_turned_down(&self) -> bool {
            self.0.lock().unwrap_or_else(PoisonError::into_inner).name.is_turned_down()
        }

        /// It plays no more, as whoever hands it over knows: how loud its window was is not for what comes next under
        /// its name. (The last of it may still be on its way, and is not heard, as after a window has closed.)
        #[cfg(any(target_os = "macos", test))]
        pub fn ends(&self) {
            let name = &mut self.0.lock().unwrap_or_else(PoisonError::into_inner).name;
            (name.at, name.left, name.without) = (None, None, 0);
        }

        /// Nobody feeds it or looks at it while this is done.
        #[cfg(test)]
        pub fn stands_still(&self, meanwhile: impl FnOnce()) {
            let _held = self.0.lock().unwrap();
            meanwhile();
        }

        #[cfg(test)]
        pub fn is_handed_on(&self) -> bool {
            self.0.lock().unwrap().pieces.is_empty()
        }
    }

    impl Handed {
        /// Hands on what has come, unless it is still to be known where to: then it waits.
        fn waits(&mut self) -> bool {
            if self.pieces.is_empty() {
                return false;
            }
            let place = self.name.place(self.pieces.len() / self.channels.max(1));
            if self.last.as_ref() != Some(&place) {
                self.say(&place);
                self.last = Some(place.clone());
            }
            let slot = match place {
                Place::NotYet => {
                    let too_old = self.pieces.len().saturating_sub(engine::Player::WAITS * self.channels);
                    self.pieces.drain(..too_old);
                    return true;
                }
                Place::Closed => {
                    self.pieces.clear();
                    self.player.stop();
                    return false;
                }
                Place::At(sink) => engine::slot_of_sink(&sink),
                Place::Nowhere(level) => {
                    if level < 1.0 {
                        self.pieces.iter_mut().for_each(|sample| *sample = (f32::from(*sample) * level) as i16);
                    }
                    None
                }
            };
            self.player.feed(slot, &self.pieces, self.channels);
            self.pieces.clear();
            false
        }

        fn say(&self, place: &Place) {
            let name = &self.name.name;
            match place {
                Place::At(sink) => log::info!("sound from {name} is placed through slot {}", engine::slot_of_sink(sink).unwrap_or(0)),
                Place::Nowhere(1.0) => log::info!("sound from {name} has no window, and is heard as it comes"),
                Place::Nowhere(level) => log::info!("sound from {name} has no window any more, and is as loud as there: {level:.2}"),
                Place::Closed if self.name.left == Some(0.0) => log::info!("sound from {name} is not heard: its window was muted as it closed"),
                Place::Closed => log::info!("sound from {name} is not heard: its window has closed"),
                Place::NotYet => {}
            }
        }
    }

    /// Sounds of which every piece says no more than whose it is, as the Mac's applications' do: one for each.
    #[cfg(any(target_os = "macos", test))]
    pub struct Sounds(BTreeMap<String, (Sound, Instant)>);

    /// One that has no window and has been silent for so long is over, unless it was muted or turned down there: that
    /// one is as long as its application plays, silence and all. It only begins anew if it is not.
    #[cfg(any(target_os = "macos", test))]
    const OVER: Duration = Duration::from_secs(10);

    #[cfg(any(target_os = "macos", test))]
    impl Sounds {
        pub const fn none() -> Sounds {
            Sounds(BTreeMap::new())
        }

        /// The one that the next piece of this name's belongs to, which comes now. Those that are over are let go
        /// of as another begins: not one that still comes, window or not. It would begin anew with its next
        /// piece, wait for its window again, and take the place of others in the same way.
        pub fn of(&mut self, name: &str, now: Instant) -> Sound {
            if let Some((sound, last)) = self.0.get_mut(name) {
                *last = now;
                return sound.clone();
            }
            self.0.retain(|name, (sound, last)| {
                let has_window = super::room().sink_of(name).is_some();
                has_window || now.saturating_duration_since(*last) < OVER || sound.is_turned_down()
            });
            let sound = Sound::new(engine::Player::local());
            self.0.insert(name.to_string(), (sound.clone(), now));
            sound
        }

        /// The one of this name, if any of it has come.
        pub fn get(&self, name: &str) -> Option<Sound> {
            self.0.get(name).map(|(sound, _)| sound.clone())
        }

        #[cfg(test)]
        pub fn names(&self) -> Vec<&str> {
            self.0.keys().map(String::as_str).collect()
        }
    }

    /// The sounds that wait. They are handed on when it is known where to, also if nothing more of them comes,
    /// as after a click.
    #[derive(Default)]
    pub(super) struct Kept {
        sounds: Vec<Sound>,
        /// Those that are being looked at just now: they wait still, as far as anybody else knows.
        looked_at: Vec<Sound>,
        /// Whether the room has said something since they were looked at.
        news: bool,
        /// The room's rounds a sound kept waits for (`super::been_round`).
        pub(super) rounds_wanted: u64,
    }

    static NEWS: Condvar = Condvar::new();

    impl Kept {
        /// The room does this with every picture: the rest is not for its thread, and while none waits there is
        /// nothing to do.
        pub(super) fn look_again(&mut self) {
            if self.sounds.is_empty() && self.looked_at.is_empty() {
                return;
            }
            static STARTED: Once = Once::new();
            STARTED.call_once(|| {
                if let Err(e) = std::thread::Builder::new().name("sound-kept".into()).spawn(hand_on) {
                    log::warn!("a sound that comes before its window is heard only as more of it comes: {e}");
                }
            });
            self.news = true;
            NEWS.notify_one();
        }

        /// They wait no longer, and are not heard.
        #[cfg(any(target_os = "macos", target_os = "android", test))]
        pub(super) fn let_go(self) {
            for Sound(handed) in self.sounds.iter().chain(&self.looked_at) {
                handed.lock().unwrap_or_else(PoisonError::into_inner).pieces.clear();
            }
        }
    }

    /// Asleep while nothing waits, or the room says nothing.
    fn hand_on() {
        loop {
            let mut room = NEWS.wait_while(super::room(), |room| !room.kept.news).unwrap_or_else(PoisonError::into_inner);
            room.kept.news = false;
            let mut sounds = std::mem::take(&mut room.kept.sounds);
            room.kept.looked_at.clone_from(&sounds);
            drop(room);
            sounds.retain(Sound::waits);
            let mut room = super::room();
            room.kept.looked_at.clear();
            room.kept.sounds.append(&mut sounds);
        }
    }
}

pub use handed::{engine::Player, Sound};
#[cfg(any(target_os = "macos", test))]
pub use handed::Sounds;

/// On Linux, where the engine has nothing at its end.
#[cfg(all(test, target_os = "linux"))]
pub mod tests {
    use super::*;
    use spatiand_audio::server_fed::{self as engine, Engine, Head, Player, Slot, Width};
    use std::time::{Duration, Instant};

    /// So loud everything is sent here, and heard where nothing is done to it.
    pub const LOUD: f32 = 0.25;
    /// A hundredth of a second of it, for two ears.
    const PIECE: [i16; 960] = [(LOUD * 32768.0) as i16; 960];

    /// The room and its engine, which there is one of: a test has it to itself.
    pub struct Windows {
        engine: Engine,
        sinks: HashMap<String, String>,
        /// Whether that is still to be said.
        unsaid: bool,
        _alone: MutexGuard<'static, ()>,
    }

    impl Windows {
        pub fn none() -> Windows {
            static ALONE: Mutex<()> = Mutex::new(());
            let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
            // What the last one has left.
            *room() = Room::default();
            let engine = Engine::start(48_000, Head::Reasoned, Default::default());
            heard();
            Windows { engine, sinks: HashMap::new(), unsaid: false, _alone }
        }

        pub fn opens(&mut self, name: &str, slot: Slot, gain: f32) {
            self.engine.open(slot, Width::Full);
            self.engine.set_gain(slot, gain);
            self.sinks.insert(name.to_string(), engine::sink_name(slot));
            self.unsaid = true;
        }

        fn closes(&mut self, name: &str) {
            let sink = self.sinks.remove(name).unwrap();
            let slot = engine::slot_of_sink(&sink).unwrap();
            let was = self.engine.status(slot).unwrap();
            super::closes(&sink, was.muted, was.gain);
            self.engine.close(slot);
            self.unsaid = true;
        }

        /// As it does with every picture. It says which sinks there are only if they are others.
        pub fn goes_round(&mut self) {
            if std::mem::take(&mut self.unsaid) {
                say(self.sinks.clone());
            }
            been_round();
        }

        /// How loud the last of what came for a window was, as it was sent.
        pub fn came(&self, slot: Slot) -> f32 {
            self.engine.status(slot).unwrap().peak
        }
    }

    /// What is heard until it is silent again: how loud, and for how many frames.
    pub fn heard() -> (f32, usize) {
        let all: Vec<f32> = (0..100).flat_map(|_| engine::played(480)).collect();
        let loudest = all.iter().fold(0.0, |loudest: f32, sample| loudest.max(sample.abs()));
        (loudest, all.chunks(2).filter(|ears| ears.iter().any(|sample| sample.abs() > 0.001)).count())
    }

    pub fn until(what: &str, mut is_so: impl FnMut() -> bool) {
        let began = Instant::now();
        while !is_so() {
            assert!(began.elapsed() < Duration::from_secs(10), "not after ten seconds: {what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Time enough for what waits to be handed on, if it were.
    fn moment() {
        std::thread::sleep(Duration::from_millis(30));
    }

    #[test]
    fn what_comes_before_its_window_has_been_seen_waits_for_it_and_is_heard_there_from_its_beginning() {
        let mut windows = Windows::none();
        let sound = Sound::new(Player::local());
        // The room is on its way round as the sound comes, and past the window that has just opened.
        sound.feed("remote.host.player", &PIECE, 2);
        windows.goes_round();
        sound.feed("remote.host.player", &PIECE, 2);
        moment();
        assert_eq!(heard(), (0.0, 0), "nobody knows yet where it belongs");
        // A round later it sees the window.
        windows.opens("remote.host.player", 1, 0.25);
        windows.goes_round();
        until("it is at its window", || windows.came(1) == LOUD);
        let (loudest, long) = heard();
        assert!(loudest > 0.0 && loudest <= LOUD * 0.25 + 0.001, "{loudest} is heard of it, turned down to a quarter of {LOUD}");
        assert_eq!(long, 960, "all of it is heard");
    }

    /// The loops of the rooms, which nothing can run without glasses or a screen: they are read. Of each what stands
    /// in it, line by line, and where it looks at its windows.
    fn rooms() -> [(Vec<&'static str>, usize); 3] {
        let deck = (include_str!("backend_drm.rs"), "if sinks_changed {");
        let phone_and_mac = (include_str!("../../spatiand-android/src/android/backend.rs"), "crate::audio::place_window_sounds(");
        let snapshots = (include_str!("backend_snapshot.rs"), "crate::audio::place_window_sounds(");
        [deck, phone_and_mac, snapshots].map(|(room, looks)| {
            let lines: Vec<_> = room.lines().filter(|line| !line.trim().is_empty() && !line.trim().starts_with("//")).collect();
            let looks = lines.iter().position(|line| line.trim().starts_with(looks)).expect(looks);
            (lines, looks)
        })
    }

    fn counts(line: &str) -> bool {
        line.trim() == "crate::heard::been_round();"
    }

    #[test]
    fn a_room_that_is_built_anew_has_not_been_round_until_it_has_looked_at_its_windows() {
        for (room, looks) in rooms() {
            // Glasses have come or gone: it leaves its pictures and sets out again from the top of its outer loop. So
            // often it counts from there to where it looks. (Not the passes that end before that: see below.) It may
            // have to set out twice before it gets there.
            let too_early = room[..looks].windows(2).filter(|two| counts(two[0]) && two[1].trim() != "continue;").count();
            let mut windows = Windows::none();
            let sound = Sound::new(Player::local());
            sound.feed("remote.host.player", &PIECE, 2);
            for _ in 0..2 * too_early {
                been_round();
            }
            moment();
            assert_eq!(heard(), (0.0, 0), "it counts {too_early} times before it has seen a window");
            windows.opens("remote.host.player", 1, 0.25);
            windows.goes_round();
            until("it is at its window", || windows.came(1) == LOUD);
            assert_eq!(heard().1, 480);
            // It counts once it has looked, whether a sink is another or not, and also with spatial audio off.
            let depth = |line: &str| line.len() - line.trim_start().len();
            let counted = room[looks..].iter().find(|line| counts(line)).expect("it counts");
            assert!(depth(counted) <= depth(room[looks]), "in what it may pass over: {counted:?}");
        }
    }

    #[test]
    fn a_room_with_no_window_to_look_at_has_been_round() {
        // With no display on the Deck, and with no glasses on the phone and the Mac. What has no window is heard then.
        let [(deck, _), (phone_and_mac, _), _] = rooms();
        for (room, pass) in [(&deck, "no usable connector"), (&deck, "could not create a surface"), (&phone_and_mac, "super::desk_tick(")] {
            let pass = room.iter().skip_while(|line| !line.contains(pass));
            let last = pass.take_while(|line| line.trim() != "continue;").last().unwrap();
            assert!(counts(last), "{last:?}");
        }
    }

    #[test]
    fn a_room_with_no_glasses_gives_its_windows_their_slots_before_it_sleeps() {
        // The phone's and the Mac's: a window that comes or goes while there are no glasses has its slot given or
        // taken back on the pass its event woke, heard flat through it, and placed once there are glasses. And the
        // loop comes round for one that has not said whose it is in its time, with nothing else to wake it.
        let [_, (phone_and_mac, _), _] = rooms();
        let pass: Vec<&str> = phone_and_mac
            .iter()
            .skip_while(|line| !line.contains("let Some(output) = glasses.as_ref() else {"))
            .take_while(|line| line.trim() != "continue;")
            .copied()
            .collect();
        let at = |what: &str| pass.iter().position(|line| line.trim().starts_with(what)).unwrap_or_else(|| panic!("{what}"));
        let (dispatched, placed, said, sleeps) = (
            at("display.dispatch_clients("),
            at("crate::audio::place_window_sounds("),
            at("crate::audio::say_where_sounds_go("),
            at("event_loop.dispatch(due"),
        );
        assert!(dispatched < placed && placed < said && said < sleeps, "{dispatched} {placed} {said} {sleeps}");
        assert!(pass[..sleeps].iter().any(|line| line.contains("crate::audio::window_sounds_due(&awaiting_app_id)")), "its deadline");
    }

    #[test]
    fn what_has_no_window_is_heard_as_it_comes_from_its_beginning() {
        let mut windows = Windows::none();
        // One click of the assistant's voice, and nothing after it; and the sound of an application.
        let (click, long) = (Sound::new(Player::local()), Sound::new(Player::from_afar()));
        click.feed("spatipal-voice", &PIECE, 2);
        windows.goes_round();
        moment();
        assert_eq!(heard(), (0.0, 0), "the room may not have seen its window yet");
        windows.goes_round();
        let mut loud = (0.0, 0);
        until("it is heard", || {
            loud = heard();
            loud.0 > 0.0
        });
        assert_eq!(loud, (LOUD, 480));
        // What was kept, and what comes after it, one behind the other.
        for piece in 0..12 {
            long.feed("remote.host.game", &PIECE, 2);
            if piece % 5 == 4 {
                windows.goes_round();
            }
        }
        until("nothing of it waits", || long.is_handed_on());
        assert_eq!(heard(), (LOUD, 12 * 480));
    }

    /// A loop that sleeps, as the phone's and the Mac's with no glasses: it goes round while a sound asks for it.
    fn goes_round_as_asked(windows: &mut Windows) {
        let asks = || {
            let room = room();
            room.rounds < room.kept.rounds_wanted
        };
        while asks() {
            windows.goes_round();
        }
    }

    #[test]
    fn a_tab_heard_flat_while_its_window_has_not_said_its_key_goes_on_at_that_window_once_it_has() {
        // SpatiMesh's on the Mac, whose key comes with a commit of its own: meanwhile its tab is heard under its own
        // name, routed nowhere (`audio::unrouted_mesh_sound`), and then under its window's sink.
        let mut windows = Windows::none();
        let tab = Sound::new(Player::local());
        for _ in 0..4 {
            tab.feed("spatimesh-chromium", &PIECE, 2);
            windows.goes_round();
        }
        until("nothing of it waits", || tab.is_handed_on());
        windows.opens("wl:7:3", 1, 1.0);
        windows.goes_round();
        for _ in 0..4 {
            tab.feed("spatiand.window.1", &PIECE, 2);
        }
        assert!(tab.is_handed_on(), "at its window at once");
        assert_eq!(windows.came(1), LOUD);
        // Flat and then at its window, one behind the other: nothing missing, nothing twice.
        assert_eq!(heard().1, 8 * 480);
    }

    #[test]
    fn a_click_whose_name_changes_while_it_waits_is_heard_by_a_room_that_sleeps() {
        let mut windows = Windows::none();
        let click = Sound::new(Player::local());
        click.feed("spatiand.window.7", &PIECE, 2);
        windows.goes_round();
        click.feed("spatimesh-chromium", &PIECE, 2);
        goes_round_as_asked(&mut windows);
        until("nothing of it waits", || click.is_handed_on());
    }

    #[test]
    fn a_round_that_ends_while_what_waits_is_looked_at_is_not_missed() {
        let mut windows = Windows::none();
        let (click, other) = (Sound::new(Player::local()), Sound::new(Player::local()));
        click.feed("spatipal-voice", &PIECE, 2);
        other.feed("remote.host.game", &PIECE, 2);
        other.stands_still(|| {
            windows.goes_round();
            // The click has been looked at, and waits for one more; the other is still to be.
            moment();
            goes_round_as_asked(&mut windows);
        });
        until("nothing of the click waits", || click.is_handed_on());
        until("nor of the other", || other.is_handed_on());
    }

    #[test]
    fn what_is_looked_at_as_a_session_ends_is_not_heard_in_the_next() {
        let mut windows = Windows::none();
        let (click, other) = (Sound::new(Player::local()), Sound::new(Player::local()));
        click.feed("spatipal-voice", &PIECE, 2);
        other.feed("remote.host.game", &PIECE, 2);
        let mut ends = None;
        other.stands_still(|| {
            windows.goes_round();
            moment();
            // It waits for the other too, to let go of it.
            ends = Some(std::thread::spawn(begins));
            moment();
        });
        ends.expect("it was begun").join().expect("it ends");
        windows.goes_round();
        windows.goes_round();
        moment();
        assert_eq!(heard(), (0.0, 0), "it is of the last one");
    }

    #[test]
    fn what_comes_from_a_window_that_has_closed_is_not_heard() {
        let mut windows = Windows::none();
        let sound = Sound::new(Player::local());
        windows.opens("remote.host.player", 1, 1.0);
        windows.goes_round();
        sound.feed("remote.host.player", &PIECE, 2);
        assert_eq!(heard().1, 480);
        windows.closes("remote.host.player");
        windows.goes_round();
        for _ in 0..50 {
            sound.feed("remote.host.player", &PIECE, 2);
        }
        assert_eq!(heard(), (0.0, 0), "it was still on its way");
        // It goes on, so it is no end of anything.
        sound.feed("remote.host.player", &PIECE, 2);
        assert_eq!(heard(), (LOUD, 480));

        // A tab of SpatiMesh's comes under its window's sink. It is the same when that has gone already, and
        // when it is then heard under its own name again.
        let tab = Sound::new(Player::local());
        for name in ["spatiand.window.2", "spatimesh-chromium"] {
            tab.feed(name, &PIECE, 2);
            windows.goes_round();
            windows.goes_round();
            until("nothing of it waits", || tab.is_handed_on());
            tab.feed(name, &PIECE, 2);
            assert_eq!(heard(), (0.0, 0), "{name}");
        }
        // Its next window, and nothing of what was not heard is heard there.
        windows.opens("wl:7:1", 3, 1.0);
        windows.goes_round();
        tab.feed("spatiand.window.3", &PIECE, 2);
        assert_eq!(heard().1, 480);
    }

    /// So much of it that its window is not closing any more, and what is heard of the next piece.
    fn goes_on(sound: &Sound, name: &str) -> (f32, usize) {
        for _ in 0..50 {
            sound.feed(name, &PIECE, 2);
        }
        assert_eq!(heard(), (0.0, 0), "it was still on its way");
        sound.feed(name, &PIECE, 2);
        heard()
    }

    #[test]
    fn what_goes_on_after_its_window_has_closed_is_as_loud_as_it_was_there() {
        // Whatever hands it over: a host's application, one of Spatiand's own, one of the phone's or the Mac's.
        for name in ["remote.host.player", "id.prasetya.spatiand.film", "remote.android.player"] {
            let key = if name.starts_with("id.") { format!("own:{name}") } else { name.to_string() };
            for (muted, gain, after) in [(true, 1.0, 0.0), (true, 0.5, 0.0), (false, 0.0, 0.0), (false, 0.5, LOUD * 0.5), (false, 1.0, LOUD), (false, 3.0, LOUD)] {
                let what = format!("{name}, muted {muted}, volume {gain}");
                let mut windows = Windows::none();
                let sound = Sound::new(Player::local());
                windows.opens(&key, 1, gain);
                windows.engine.set_muted(1, muted);
                windows.goes_round();
                sound.feed(name, &PIECE, 2);
                heard();
                windows.closes(&key);
                windows.goes_round();
                let of = |level: f32| (level, if level > 0.0 { 480 } else { 0 });
                assert_eq!(goes_on(&sound, name), of(after), "{what}");
                // Ten seconds later, and also after it has paused.
                for _ in 0..1000 {
                    sound.feed(name, &PIECE, 2);
                }
                heard();
                sound.feed(name, &PIECE, 2);
                assert_eq!(heard(), of(after), "{what}, later");

                // The next that comes under that name is another, with no window as it was before.
                drop(sound);
                let next = Sound::new(Player::local());
                next.feed(name, &PIECE, 2);
                goes_round_as_asked(&mut windows);
                until("nothing of it waits", || next.is_handed_on());
                assert_eq!(heard(), (LOUD, 480), "{what}, the next");
            }
        }
    }

    #[test]
    fn an_application_of_a_hosts_that_has_ended_is_heard_when_it_is_started_again() {
        // Its sound goes on for as long as the link does. The host may say that it has ended before the room has seen its
        // window go.
        const NAME: &str = "remote.host.player";
        for before in [true, false] {
            let mut windows = Windows::none();
            let sound = Sound::new(Player::local());
            let shows = |windows: &mut Windows, slot| {
                windows.opens(NAME, slot, 1.0);
                windows.engine.set_muted(slot, true);
                windows.goes_round();
                sound.feed(NAME, &PIECE, 2);
                heard();
            };
            shows(&mut windows, 1);
            if before {
                ended(NAME);
                sound.feed(NAME, &PIECE, 2);
                assert_eq!(heard().0, 0.0, "it is muted while its window is there");
            }
            windows.closes(NAME);
            windows.goes_round();
            if !before {
                assert_eq!(goes_on(&sound, NAME), (0.0, 0), "it goes on there with no window");
                ended(NAME);
            }
            assert_eq!(goes_on(&sound, NAME), (LOUD, 480), "started again, it is quiet: {before}");
            // The next one's window is its own: muted as that closes, it stays so.
            shows(&mut windows, 2);
            windows.closes(NAME);
            windows.goes_round();
            assert_eq!(goes_on(&sound, NAME), (0.0, 0));
        }
    }

    #[test]
    fn a_sound_muted_as_its_window_closed_is_as_its_next_window_is() {
        let mut windows = Windows::none();
        let (sound, tab) = (Sound::new(Player::local()), Sound::new(Player::local()));
        windows.opens("remote.host.player", 1, 1.0);
        windows.opens("wl:7:1", 2, 1.0);
        windows.engine.set_muted(1, true);
        windows.engine.set_muted(2, true);
        windows.goes_round();
        sound.feed("remote.host.player", &PIECE, 2);
        tab.feed("spatiand.window.2", &PIECE, 2);
        windows.closes("remote.host.player");
        windows.closes("wl:7:1");
        windows.goes_round();
        heard();
        assert_eq!(goes_on(&sound, "remote.host.player"), (0.0, 0));
        // A tab of SpatiMesh's is the same sound under its own name.
        tab.feed("spatimesh-chromium", &PIECE, 2);
        goes_round_as_asked(&mut windows);
        until("nothing of it waits", || tab.is_handed_on());
        assert_eq!(goes_on(&tab, "spatimesh-chromium"), (0.0, 0));

        // The window that comes is not muted, and nor is what is left without one when that has closed.
        windows.opens("remote.host.player", 3, 1.0);
        windows.goes_round();
        sound.feed("remote.host.player", &PIECE, 2);
        assert_eq!((windows.came(3), heard().1), (LOUD, 480));
        windows.closes("remote.host.player");
        windows.goes_round();
        assert_eq!(goes_on(&sound, "remote.host.player"), (LOUD, 480));
    }

    #[test]
    fn what_still_waits_as_a_session_ends_is_not_heard_in_the_next() {
        let mut windows = Windows::none();
        let (ends, goes_on) = (Sound::new(Player::local()), Sound::new(Player::local()));
        ends.feed("remote.host.player", &PIECE, 2);
        goes_on.feed("remote.host.game", &PIECE, 2);
        drop(ends);
        begins();
        windows.goes_round();
        windows.goes_round();
        moment();
        assert_eq!(heard(), (0.0, 0), "it is of the last one");
        goes_on.feed("remote.host.game", &PIECE, 2);
        assert_eq!(heard(), (LOUD, 480), "and what comes now is of this one");
    }

    #[test]
    fn two_applications_of_the_macs_with_no_window_known_yet_do_not_push_each_other_out() {
        let mut windows = Windows::none();
        let (mut tapped, now) = (Sounds::none(), Instant::now());
        let apps = ["remote.mac.film", "remote.mac.music"];
        for piece in 1..=10 {
            for app in apps {
                tapped.of(app, now).feed(app, &PIECE, 2);
            }
            if piece % 2 == 0 {
                windows.goes_round();
            }
        }
        until("nothing of them waits", || apps.iter().all(|app| tapped.of(app, now).is_handed_on()));
        assert_eq!(heard(), (2.0 * LOUD, 10 * 480), "each goes on where it was, beside the other");

        // One that is over goes as another begins, unless it has a window.
        windows.opens("remote.mac.film", 1, 1.0);
        windows.goes_round();
        tapped.of("remote.mac.mail", now + Duration::from_secs(9));
        tapped.of("remote.mac.chat", now + Duration::from_secs(11));
        assert_eq!(tapped.names(), ["remote.mac.chat", "remote.mac.film", "remote.mac.mail"]);
    }

    /// An application of the Mac's, whose window is so loud, and that has been heard there.
    fn a_macs_application(windows: &mut Windows, tapped: &mut Sounds, muted: bool, gain: f32) -> Sound {
        const APP: &str = "remote.mac.film";
        windows.opens(APP, 1, gain);
        windows.engine.set_muted(1, muted);
        windows.goes_round();
        let sound = tapped.of(APP, Instant::now());
        sound.feed(APP, &PIECE, 2);
        heard();
        sound
    }

    #[test]
    fn a_macs_application_muted_or_turned_down_stays_off_the_macs_speakers_after_its_window_until_it_ends() {
        const APP: &str = "remote.mac.film";
        for (muted, gain, kept, after) in [
            (true, 1.0, true, 0.0),
            (false, 0.4, true, LOUD * 0.4),
            (false, 1.0, false, LOUD),
            (false, 2.0, false, LOUD),
        ] {
            let what = format!("muted {muted}, volume {gain}");
            let (mut windows, mut tapped) = (Windows::none(), Sounds::none());
            let sound = a_macs_application(&mut windows, &mut tapped, muted, gain);
            // Put away, its window is there still; and it may be asked at any moment of its closing.
            assert_eq!(sound.is_turned_down(), kept, "{what}, put away");
            windows.closes(APP);
            assert_eq!(sound.is_turned_down(), kept, "{what}, closed, and the room has not said so");
            windows.goes_round();
            assert_eq!(sound.is_turned_down(), kept, "{what}, closed");
            let (loudest, long) = goes_on(&sound, APP);
            assert!((loudest - after).abs() < 0.001, "{what}: {loudest} is heard");
            assert_eq!(long, if after > 0.0 { 480 } else { 0 }, "{what}");
            assert_eq!(sound.is_turned_down(), kept, "{what}, going on");

            // It ends: what comes next under its name is another, and as its window is.
            sound.ends();
            assert!(!sound.is_turned_down(), "{what}, ended");
            sound.feed(APP, &PIECE, 2);
            assert_eq!(heard(), (0.0, 0), "{what}, what was still on its way");
            windows.opens(APP, 2, 1.0);
            windows.goes_round();
            sound.feed(APP, &PIECE, 2);
            assert_eq!((windows.came(2), heard().1), (LOUD, 480), "{what}, the next");
            windows.closes(APP);
            windows.goes_round();
            assert!(!sound.is_turned_down(), "{what}, the next, closed");
        }
    }

    #[test]
    fn a_macs_application_that_was_unmuted_before_its_window_went_is_let_go_of() {
        let (mut windows, mut tapped) = (Windows::none(), Sounds::none());
        let sound = a_macs_application(&mut windows, &mut tapped, true, 1.0);
        assert!(sound.is_turned_down());
        windows.engine.set_muted(1, false);
        assert!(!sound.is_turned_down());
        windows.closes("remote.mac.film");
        assert!(!sound.is_turned_down());
        windows.goes_round();
        assert!(!sound.is_turned_down());
    }

    #[test]
    fn a_macs_application_muted_as_its_window_closed_is_so_after_a_long_silence_too() {
        const APP: &str = "remote.mac.film";
        let (mut windows, mut tapped) = (Windows::none(), Sounds::none());
        let sound = a_macs_application(&mut windows, &mut tapped, true, 1.0);
        windows.closes(APP);
        windows.goes_round();
        // Another begins a minute later, and it goes on after that.
        let later = Instant::now() + Duration::from_secs(60);
        tapped.of("remote.mac.mail", later);
        assert_eq!(tapped.names(), [APP, "remote.mac.mail"]);
        assert!(tapped.get(APP).is_some_and(|sound| sound.is_turned_down()));
        assert_eq!(goes_on(&tapped.of(APP, later), APP), (0.0, 0));
        // Ended, it goes as any other does.
        sound.ends();
        tapped.of("remote.mac.chat", later + Duration::from_secs(11));
        assert_eq!(tapped.names(), ["remote.mac.chat"]);
        assert!(tapped.get(APP).is_none());
    }

    #[test]
    fn no_more_is_kept_than_a_cushion_takes_and_that_is_the_newest() {
        let mut windows = Windows::none();
        let sound = Sound::new(Player::local());
        // The room is held up for a second.
        for piece in 0..100 {
            let loud = if piece < 88 { LOUD } else { LOUD / 2.0 };
            sound.feed("remote.host.player", &[(loud * 32768.0) as i16; 960], 2);
        }
        windows.opens("remote.host.player", 1, 1.0);
        windows.goes_round();
        until("it is at its window", || windows.came(1) == LOUD / 2.0);
        assert_eq!(heard().1, 120 * 48);
    }
}
