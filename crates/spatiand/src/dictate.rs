//! Dictation in the room: the mic key, the microphone, and what was said typed into whatever
//! has focus (`docs/ai-integrations.md`).
//!
//! The work is `spatiand_voice`'s -- phrases, hemera, the word list, a terminal's symbols. What
//! is here is the room's part: opening the microphone when the key is pressed and closing it
//! when it is pressed again, saying what has focus, and handing back the text for the backend
//! to type as keystrokes. A terminal's text is not typed straight away: it waits on the notice
//! card, and pressing the card types it -- without Enter -- because a misheard `rm` is costly.

use std::time::{Duration, Instant};

use spatiand_shell::keyboard::Dictating;
use spatiand_voice::{Description, Field, Place, VoiceSettings};

use smithay::reexports::wayland_protocols::wp::text_input::zv3::server::zwp_text_input_v3::{ContentHint, ContentPurpose};

use crate::listen::Microphone;

pub struct Dictation {
    running: Option<Running>,
    /// Text waiting for the card to be pressed: a terminal's, what was said to a window that no
    /// longer has the focus, or what is more often a noise than said.
    review: Option<Waiting>,
    trouble: Option<(String, Instant)>,
    /// It was stopped by no key, and why is yet to be said ([`Dictation::no_room`],
    /// [`Dictation::glasses`]).
    stopped: Option<&'static str>,
    /// The glasses are off, and nobody reads the card in them ([`Dictation::glasses`]).
    glasses_off: bool,
    /// Said on the card as the glasses went off, and to be said again as they are on: nobody saw it.
    unread: Option<&'static str>,
    /// The buddy's last phrases, which steer how the next is written. Kept for as long as the
    /// room runs, and nowhere else.
    recent: Vec<String>,
    /// Whether this dictation has typed anything: the next phrase then needs a space before it.
    typed: bool,
    /// Where what is typed goes now.
    here: Here,
    /// What the room knows of the focused window by itself, while the window's own account of
    /// itself is awaited (`xr::ask_description`).
    asking: Option<(Description, std::sync::mpsc::Receiver<String>, Instant)>,
    /// What dictation typed lately and into which window, to be compared with what the window
    /// shows when it is next looked at: a word the buddy changed since is a word put right,
    /// and is learnt (`spatiand_voice::learn`). Kept for as long as the room runs, and nowhere
    /// else -- the glossary keeps the word and its mishearing, never the phrase.
    typed_there: Option<(usize, Vec<Typed>)>,
    /// A look for corrections under way: what it learnt, by what was typed for it.
    learning: Option<std::sync::mpsc::Receiver<Vec<String>>>,
}

/// Where dictation types: the window with the keyboard, or a field of the room's own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Here {
    /// A field of the room's own is asking for text (`Shell::wants_text`): it has the keys, whatever
    /// window is behind it.
    shell: bool,
    window: Option<usize>,
    /// How often the room has gone from view, or the glasses been taken off, while something was
    /// being dictated: what was said before is not typed by itself when it is back, however much
    /// later that is.
    gone: u32,
    /// What the field there takes, as the window's program says of it ([`field_of`]).
    field: Field,
}

impl Here {
    /// What was said there is typed there and nowhere else. A window is one such place whichever of its
    /// fields has the keyboard, but a secret field is one of its own: what is said into it is not
    /// typed where it would be seen, nor other words into it, unseen.
    fn place(&self) -> Place {
        Place::of(&(self.shell, self.window, self.gone, self.field == Field::Secret))
    }
}

/// What waits on the card.
struct Waiting {
    text: String,
    /// Where it was said to.
    place: Place,
    /// It is a terminal's: looked at before it is typed there too.
    terminal: bool,
    /// The whole of it is words Whisper writes for a noise ("Thank you."): not typed by itself, but
    /// they are said too (the owner, 2026-12-28).
    noise: bool,
    /// It was said into a secret field: that there are words is shown, not which.
    secret: bool,
    since: Instant,
}

/// What goes between what is typed already and `next`, said into a field that takes `field`: a space,
/// but for the digits of a number said in pieces.
fn apart(field: Field, next: &str) -> &'static str {
    if field != Field::Text && next.chars().all(|c| c.is_ascii_digit()) {
        ""
    } else {
        " "
    }
}

/// How long what was said to another window, or may be only a noise, is offered. (A terminal's waits
/// until it is pressed.)
pub const ELSEWHERE_FOR: Duration = Duration::from_secs(30);

/// A phrase dictation typed, and how often the window has been looked at since.
struct Typed {
    text: String,
    looks: u8,
}

/// How many typed phrases are kept to be compared, and how often each is.
const TYPED_KEPT: usize = 8;
const TYPED_LOOKS: u8 = 3;

struct Running {
    voice: spatiand_voice::Dictation,
    /// `None` once the key has been pressed again: the last phrase is still being written. While
    /// it records, the room's assistant has none of it, and is told so (`assist::MicTaken`): what
    /// is dictated is for the window it is typed into.
    microphone: Option<(Microphone, crate::assist::MicTaken)>,
    /// When the key began it.
    began: Instant,
    /// Whether a phrase is being heard right now, for the card.
    hearing: bool,
    writing: usize,
}

/// How long trouble stays on the card.
const TROUBLE_FOR: Duration = Duration::from_secs(8);

impl Default for Dictation {
    fn default() -> Self {
        Dictation { running: None, review: None, trouble: None, stopped: None, glasses_off: false, unread: None, recent: Vec::new(), typed: false, here: Here::default(), asking: None, typed_there: None, learning: None }
    }
}

impl Dictation {
    /// The mic key was pressed: start listening into what has focus, or stop. `shell`: a field of
    /// the room's own asks for text, and is what has it.
    pub fn press(&mut self, state: &crate::state::Spatiand, shell: bool) {
        let (focus, window, answer) = if shell { Default::default() } else { focus_of(state, true) };
        if self.running.is_none() {
            // The names in the titles of the room's windows are names the buddy may say: into
            // the glossary, off this thread (a file or two read and written).
            let windows: Vec<(String, String)> =
                state.space.elements().filter_map(|w| Some((state.layout.id_of(w).and_then(|id| state.app_id_of_id(id)).unwrap_or_default(), state.title_of(w)?))).collect();
            let folder = spatiand_sync::default_folders().0;
            let _ = std::thread::Builder::new().name("glossary-titles".into()).spawn(move || spatiand_voice::glossary::gather_titles(&folder, &windows));
        }
        self.start_or_stop(focus.clone(), Here { shell, window, field: field_of(state, shell), ..self.here });
        self.asking = answer.filter(|_| self.running.is_some()).map(|rx| (focus, rx, Instant::now()));
    }

    /// Follow the focus, before every [`Dictation::tick`], from window to window and to a field of
    /// another kind: the last phrase is still being written
    /// after the key has stopped it, and is typed only where it was said. While listening the
    /// window's own account of itself is asked for, only when the focus has moved.
    pub fn follow(&mut self, state: &crate::state::Spatiand, shell: bool) {
        let here = Here { shell, window: state.layout.focused_id(), field: field_of(state, shell), ..self.here };
        if here == self.here {
            return;
        }
        if self.look() != Dictating::Listening {
            self.here = here;
            self.typed = false;
            return;
        }
        let (focus, window, answer) = if shell { (Description::default(), here.window, None) } else { focus_of(state, true) };
        self.now_at(focus.clone(), Here { shell, window, ..here });
        self.asking = answer.map(|rx| (focus, rx, Instant::now()));
    }

    /// **No room is on show** -- the glasses unplugged, or giving no picture --: a room loop says
    /// so on each turn it draws none. The microphone is closed: its key and its card are seen
    /// nowhere, and what was said to whoever is by, the glasses on a table, was sent to be written
    /// and typed into the window in front the moment they were back (2026-12-28). It is not
    /// opened again by itself.
    pub fn no_room(&mut self) {
        if self.close() {
            self.stopped = Some("Stopped listening when the room was no longer on show");
            log::info!("dictation: stopped listening: no room is on show");
        }
    }

    /// **What the glasses' samples or their wear sensor changed** (`spatiand_track::Wear`), told by a
    /// room loop as it comes: the glasses went off a head, or are on one again.
    ///
    /// Off, the microphone is closed as with no room on show, and not opened again by itself: whoever
    /// took them off is not dictating, and what is said by them was typed into the window in front
    /// (the owner, 2026-12-28: "can dictation turned off when the glass off, reliable?"). With the
    /// glasses off it may be started by hand all the same -- on the table, into the window last in
    /// front -- and then only their being laid down *again*, or taken off again, closes it.
    pub fn glasses(&mut self, changed: Option<spatiand_track::WearChange>) {
        use spatiand_track::{Off, WearChange, LIES_AFTER};
        match changed {
            None => {}
            Some(WearChange::Off(why)) => {
                self.glasses_off = true;
                // Begun since they were last moved: begun with them lying there.
                if why == Off::Lying && self.running.as_ref().is_some_and(|r| r.began.elapsed() < LIES_AFTER) {
                    return;
                }
                if self.close() {
                    let said = match why {
                        Off::Sensor => "Stopped listening when the glasses were taken off",
                        Off::Lying => "Stopped listening when the glasses were laid down",
                    };
                    self.stopped = Some(said);
                    self.unread = Some(said);
                    log::info!("dictation: stopped listening: the glasses are off");
                }
            }
            Some(WearChange::On) => {
                self.glasses_off = false;
                // On the card from now, for as long as if it had only just been said.
                if let Some(said) = self.unread.take() {
                    self.stopped = Some(said);
                }
                if let Some(waiting) = &mut self.review {
                    waiting.since = Instant::now();
                }
            }
        }
    }

    /// Nobody is there to see that it listens, or what it types: the microphone is closed, and what
    /// was said is offered on the card, not typed. Whether it was open.
    fn close(&mut self) -> bool {
        let Some(running) = &mut self.running else { return false };
        self.here.gone = self.here.gone.wrapping_add(1);
        let was_open = running.microphone.take().is_some();
        if was_open {
            running.voice.stop();
        }
        was_open
    }

    /// The mic key was pressed: start listening, or stop.
    pub fn toggle(&mut self, focus: Description, window: Option<usize>) {
        self.start_or_stop(focus, Here { shell: false, window, ..self.here });
    }

    fn start_or_stop(&mut self, mut focus: Description, here: Here) {
        if let Some(running) = &mut self.running {
            if running.microphone.take().is_some() {
                running.voice.stop();
                log::info!("dictation: stopped listening");
            }
            return;
        }
        let settings = VoiceSettings::load(&spatiand_sync::default_folders().0);
        // No hemera to write with: said where trouble is said, and the microphone left closed.
        if !settings.has_hemera() {
            log::info!("dictation: not started: hemera's address is not set");
            self.trouble = Some((spatiand_voice::hemera::NOT_SET.to_string(), Instant::now()));
            return;
        }
        log::info!("dictation: listening for {} ({}, {:?})", focus.app, focus.kind, focus.title);
        focus.field = here.field;
        let voice = spatiand_voice::Dictation::start(settings, focus, here.place(), self.recent.clone());
        let feeder = voice.feeder();
        match Microphone::open(spatiand_voice::RATE, Box::new(move |samples: &[i16]| feeder.feed(samples))) {
            Ok(microphone) => {
                self.running = Some(Running { voice, microphone: Some((microphone, crate::assist::MicTaken::new("dictation"))), began: Instant::now(), hearing: false, writing: 0 });
                self.typed = false;
                self.here = here;
                self.trouble = None;
                self.unread = None;
                // What waited from before is let go: this is another beginning.
                self.review = None;
            }
            Err(why) => {
                voice.stop();
                log::warn!("dictation: {why}");
                self.trouble = Some((why, Instant::now()));
            }
        }
    }

    /// Focus moved: the next phrase is written for the new window.
    #[cfg(any(test, not(target_os = "android")))]
    pub fn focus_changed(&mut self, focus: Description, window: Option<usize>) {
        self.now_at(focus, Here { shell: false, window, ..self.here });
    }

    fn now_at(&mut self, focus: Description, here: Here) {
        if here != self.here {
            self.here = here;
            self.typed = false;
            self.tell(focus);
        }
    }

    /// What the next phrase is said into, told to what writes it.
    fn tell(&self, mut focus: Description) {
        focus.field = self.here.field;
        if let Some(running) = &self.running {
            running.voice.set_focus(focus, self.here.place());
        }
    }

    /// The same window, seen again: what is in it now steers the next phrase.
    #[cfg(not(target_os = "android"))]
    fn refresh_focus(&mut self, focus: Description) {
        self.look_for_corrections(&focus.text);
        self.tell(focus);
    }

    /// Dictation typed `text` into the window it is in.
    fn note_typed(&mut self, text: &str) {
        let Here { shell: false, window: Some(window), .. } = self.here else { return };
        if self.typed_there.as_ref().is_none_or(|(there, _)| *there != window) {
            self.typed_there = Some((window, Vec::new()));
        }
        if let Some((_, typed)) = &mut self.typed_there {
            typed.push(Typed { text: text.to_string(), looks: 0 });
            let over = typed.len().saturating_sub(TYPED_KEPT);
            typed.drain(..over);
        }
    }

    /// The window dictation is in shows `shown` now: what the buddy changed in what was
    /// typed there since is learnt. Only ever when a window has just described itself -- as
    /// dictation starts in it, or the focus comes back to it -- never on a timer; and off this
    /// thread, which draws the room.
    fn look_for_corrections(&mut self, shown: &str) {
        let Some((there, typed)) = &mut self.typed_there else { return };
        if Some(*there) != self.here.window || typed.is_empty() || shown.trim().is_empty() {
            return;
        }
        let phrases: Vec<String> = typed.iter().map(|t| t.text.clone()).collect();
        // Looked at a few times, a phrase has been left as it is.
        typed.iter_mut().for_each(|t| t.looks += 1);
        typed.retain(|t| t.looks < TYPED_LOOKS);
        let shown = shown.to_string();
        let folder = spatiand_sync::default_folders().0;
        let (done, learnt) = std::sync::mpsc::channel();
        self.learning = Some(learnt);
        let _ = std::thread::Builder::new().name("glossary-learn".into()).spawn(move || {
            let words = VoiceSettings::load(&folder).words;
            let lessons = spatiand_voice::glossary::learn_from_edit(&folder, &words, &phrases, &shown);
            let _ = done.send(lessons.into_iter().map(|(heard, _)| heard).collect::<Vec<String>>());
        });
    }

    /// A phrase a lesson was read off is not read again: the same word would be learnt twice.
    fn forget_learnt(&mut self) {
        let Some(learnt) = &self.learning else { return };
        match learnt.try_recv() {
            Ok(heard) => {
                if let Some((_, typed)) = &mut self.typed_there {
                    typed.retain(|t| {
                        let text = t.text.to_lowercase();
                        !heard.iter().any(|h| text.contains(h.as_str()))
                    });
                }
                self.learning = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.learning = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    /// Text to type into what has focus now, if a phrase has been written.
    pub fn tick(&mut self) -> Option<String> {
        self.forget_learnt();
        // The window's account of itself, when it comes, steers the phrases after it.
        if let Some((basic, answer, asked)) = &self.asking {
            match answer.try_recv() {
                Ok(json) => {
                    let told = told(basic, &json);
                    // And shows what the buddy has put right in what was typed there before.
                    self.look_for_corrections(&told.text);
                    if self.running.is_some() {
                        log::info!(
                            "dictation: {} says it is {:?} ({} words of vocabulary, {} commands)",
                            told.app,
                            told.kind,
                            told.vocabulary.len(),
                            told.commands.len()
                        );
                        self.tell(told);
                    }
                    self.asking = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.asking = None,
                Err(std::sync::mpsc::TryRecvError::Empty) if asked.elapsed() > Duration::from_secs(2) => self.asking = None,
                Err(_) => {}
            }
        }
        if let Some(said) = self.stopped.take() {
            self.trouble = Some((said.into(), Instant::now()));
        }
        let here = self.here.place();
        // Not for ever: what was said to a window left since is soon no longer meant. But for as long
        // as the glasses are off: nobody has seen it offered.
        if !self.glasses_off && self.review.as_ref().is_some_and(|w| !w.terminal && w.since.elapsed() > ELSEWHERE_FOR) {
            self.review = None;
        }
        let running = self.running.as_mut()?;
        let mut out = String::new();
        let mut typed_now: Vec<String> = Vec::new();
        let mut done = false;
        for event in running.voice.events() {
            match event {
                spatiand_voice::Event::Level { hearing, .. } => running.hearing = hearing,
                spatiand_voice::Event::Writing => running.writing += 1,
                spatiand_voice::Event::Text { text, review, place, field } => {
                    running.writing = running.writing.saturating_sub(1);
                    let secret = field == Field::Secret;
                    if review || place != here {
                        if place != here {
                            log::info!("dictation: the focus has moved since it was said: not typed, but offered on the card");
                        }
                        // One at a time on the card: the newest is what was just said. But for what
                        // was said to a window since left, all of which it was to have.
                        let before = self.review.take().filter(|w| place != here && !review && w.place == place && !w.terminal && !w.noise);
                        let text = before.map(|w| format!("{}{}{text}", w.text, apart(field, &text))).unwrap_or(text);
                        self.review = Some(Waiting { text, place, terminal: review, noise: false, secret, since: Instant::now() });
                    } else {
                        // What is said next was said: what came before it was the noise.
                        self.review = self.review.take().filter(|w| !w.noise);
                        if self.typed || !out.is_empty() {
                            out.push_str(apart(field, &text));
                        }
                        out.push_str(&text);
                        // Not kept to be learnt from, what is not to be seen.
                        if secret {
                            log::info!("dictation: typed into a secret field");
                        } else {
                            typed_now.push(text);
                        }
                    }
                }
                spatiand_voice::Event::Noise { text, place } => {
                    running.writing = running.writing.saturating_sub(1);
                    // Words that wait there were said for certain: they stay.
                    let offered = self.review.as_ref().is_none_or(|w| w.noise);
                    log::info!("dictation: a phrase that is more often a noise: not typed{}", if offered { ", but offered on the card" } else { "" });
                    if offered {
                        self.review = Some(Waiting { text, place, terminal: false, noise: true, secret: false, since: Instant::now() });
                    }
                }
                spatiand_voice::Event::Nothing => running.writing = running.writing.saturating_sub(1),
                spatiand_voice::Event::Trouble(why) => {
                    running.writing = running.writing.saturating_sub(1);
                    log::warn!("dictation: {why}");
                    self.trouble = Some((why, Instant::now()));
                }
                spatiand_voice::Event::Done => done = true,
            }
        }
        if done {
            self.recent = running.voice.recent();
            self.running = None;
            log::info!("dictation: finished");
        }
        for text in &typed_now {
            self.note_typed(text);
        }
        if out.is_empty() {
            return None;
        }
        self.typed = true;
        Some(out)
    }

    /// Whether what is typed now goes into a secret field: for whoever would log it.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub fn in_secret(&self) -> bool {
        self.here.field == Field::Secret
    }

    /// The mic key's look.
    pub fn look(&self) -> Dictating {
        match &self.running {
            None => Dictating::Off,
            Some(r) if r.microphone.is_some() => Dictating::Listening,
            Some(_) => Dictating::Finishing,
        }
    }

    /// What the notice card says: a terminal's text waiting, trouble, or that the room is
    /// listening. Empty for nothing.
    ///
    /// **Whatever it says, it says that the microphone is open while it is**: the keyboard, whose key
    /// shows it too, may be put away, and a command waiting on the card hid it (2026-12-28).
    pub fn notice(&self) -> String {
        let dictation = if self.look() == Dictating::Listening { "Dictation (listening)" } else { "Dictation" };
        if let Some(waiting) = self.on_card() {
            // What pressing it does, as things are now: it is typed where the focus is.
            let said_here = waiting.place == self.here.place();
            let asked = match (said_here, waiting.terminal) {
                _ if waiting.noise => "may be only noise: type it here?",
                (true, true) => "type into the terminal?",
                (true, false) => "type it here?",
                _ if waiting.secret => "said into a private field: type it here?",
                _ if waiting.place == (Here { field: Field::Text, ..self.here }).place() => "said to another field: type it here?",
                (false, _) => "said to another window: type it here?",
            };
            let words = if waiting.secret { "\u{2022}".repeat(waiting.text.chars().count()) } else { waiting.text.clone() };
            return format!("{dictation} \u{2014} {asked}\n{words}");
        }
        if let Some((why, at)) = &self.trouble {
            if at.elapsed() < TROUBLE_FOR {
                return format!("{dictation}\n{why}");
            }
        }
        match &self.running {
            Some(r) if r.microphone.is_some() && r.writing > 0 => "Dictation\nWriting\u{2026}".into(),
            Some(r) if r.microphone.is_some() && r.hearing => "Dictation\nHearing you\u{2026}".into(),
            // The microphone is the room's own drawn symbol, the one on the keyboard's dictation
            // key (spatiand_render::symbols), the same picture on every platform: not a font's
            // emoji, which the Beam Pro's fonts draw blank.
            Some(r) if r.microphone.is_some() => {
                format!("Dictation\nListening \u{2014} press {} to stop", spatiand_render::symbols::Symbol::Mic.char())
            }
            Some(_) => "Dictation\nWriting the last of it\u{2026}".into(),
            None => String::new(),
        }
    }

    /// What waits, if the card shows it. What may be only a noise waits for trouble to be read: it is
    /// offered for longer than that is on the card, which said nothing of it.
    fn on_card(&self) -> Option<&Waiting> {
        let trouble = self.trouble.as_ref().is_some_and(|(_, at)| at.elapsed() < TROUBLE_FOR);
        self.review.as_ref().filter(|w| !(w.noise && trouble))
    }

    /// The card was pressed: the text waiting there, to be typed where the focus is.
    pub fn take_review(&mut self) -> Option<String> {
        self.on_card()?;
        let waiting = self.review.take()?;
        if !waiting.secret {
            self.note_typed(&waiting.text);
        }
        // A phrase like the others where it was said, only later: with a space before it, if it is
        // not the first there, and one before the next.
        if waiting.noise && waiting.place == self.here.place() {
            let apart = if std::mem::replace(&mut self.typed, true) { " " } else { "" };
            return Some(format!("{apart}{}", waiting.text));
        }
        Some(waiting.text)
    }

    /// Whether pressing the card is dictation's business.
    pub fn owns_notice(&self) -> bool {
        self.review.is_some() || self.running.is_some()
    }
}

/// Whether a [`Dictation::notice`] has words that pressing it types.
pub fn to_be_typed(notice: &str) -> bool {
    notice.split_once('\n').is_some_and(|(asks, _)| asks.starts_with("Dictation") && asks.ends_with('?'))
}

/// What the desktop's dictation is told, from wherever its switch is.
#[cfg(not(target_os = "android"))]
pub enum Asked {
    /// Be listening or not.
    Listen(bool),
    /// What has focus, and something that changes when it does (a process, a window).
    Focus(Description, u64),
}

/// What it says back.
#[cfg(not(target_os = "android"))]
pub enum Said {
    /// To type into what has focus.
    Text(String),
    /// A terminal's, for its owner to look at first.
    Review(String),
    /// Said to a window that is no longer in front: typed only if its owner says so.
    Elsewhere(String),
    /// More often a noise than said ("Thank you."): typed only if its owner says so, and offered for
    /// no longer than [`ELSEWHERE_FOR`], or until more is said that is typed or offered.
    Noise(String),
    Trouble(String),
    /// The microphone would not open: it is not listening, whatever it was told.
    Refused(String),
}

/// Dictation with no room around it: a switch rather than a key, and what is said going to the
/// desktop's front window. Until `asked` closes. Its own thread: the microphone is opened here.
#[cfg(not(target_os = "android"))]
pub fn on_a_desktop(asked: std::sync::mpsc::Receiver<Asked>, mut say: impl FnMut(Said)) {
    use std::sync::mpsc::RecvTimeoutError;
    let mut dictation = Dictation::default();
    let mut wanted = false;
    let mut focus = (Description::default(), 0u64);
    let mut last_trouble = None;
    loop {
        match asked.recv_timeout(Duration::from_millis(50)) {
            Ok(Asked::Listen(on)) => wanted = on,
            Ok(Asked::Focus(now, id)) => {
                if id == focus.1 {
                    dictation.refresh_focus(now.clone());
                } else {
                    dictation.focus_changed(now.clone(), Some(id as usize));
                }
                focus = (now, id);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        // Stopping lets the last phrase be written; asked to start again meanwhile, it starts after.
        match (wanted, dictation.look()) {
            (true, Dictating::Off) => {
                dictation.toggle(focus.0.clone(), Some(focus.1 as usize));
                if dictation.look() == Dictating::Off {
                    wanted = false;
                    let why = dictation.trouble.take().map(|(why, _)| why).unwrap_or_default();
                    say(Said::Refused(why));
                }
            }
            (false, Dictating::Listening) => dictation.toggle(focus.0.clone(), None),
            _ => {}
        }
        if let Some(text) = dictation.tick() {
            say(Said::Text(text));
        }
        if let Some(waiting) = dictation.review.take() {
            if waiting.noise {
                // (Apart from what is typed there already, as a phrase typed by itself is.)
                let apart = if dictation.typed && waiting.place == dictation.here.place() { " " } else { "" };
                say(Said::Noise(format!("{apart}{}", waiting.text)));
            } else if waiting.place == dictation.here.place() {
                dictation.note_typed(&waiting.text);
                say(Said::Review(waiting.text));
            } else {
                say(Said::Elsewhere(waiting.text));
            }
        }
        if let Some((why, at)) = &dictation.trouble {
            if last_trouble != Some(*at) {
                last_trouble = Some(*at);
                say(Said::Trouble(why.clone()));
            }
        }
    }
}

/// What Whisper writes, with its typographer's punctuation made plain: curly quotes straight,
/// its dashes hyphens, its narrow and no-break spaces spaces, an ellipsis three dots -- what a
/// terminal or a form takes for the quote or the dash it means. Letters are left as they were
/// said: "café" is typed "café", a character with no key through [`crate::typed_text`] (its text
/// field's text input, else a spare key), or as text to a Mac's, a host's or an Android app's
/// window. Accents were dropped here until 2026-12-11, from before the room could type a
/// character without a key.
pub fn plain_punctuation(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{2032}' => '\'',
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{2033}' => '"',
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            '\u{00A0}' | '\u{2009}' | '\u{202F}' => ' ',
            other => other,
        })
        .collect::<String>()
        .replace('\u{2026}', "...")
}

/// A letter as it is without its accent, for a keyboard that can type nothing but its keys --
/// the Deck desktop's dictation where no text field in front takes text from its input method
/// and it types on a uinput keyboard of its own ([`crate::desktop_dictation`]). The room never
/// needs it.
pub fn without_accent(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        'À' | 'Á' | 'Â' | 'Ä' | 'Ã' | 'Å' => 'A',
        'È' | 'É' | 'Ê' | 'Ë' => 'E',
        'Ì' | 'Í' | 'Î' | 'Ï' => 'I',
        'Ò' | 'Ó' | 'Ô' | 'Ö' | 'Õ' => 'O',
        'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
        'Ç' => 'C',
        'Ñ' => 'N',
        other => other,
    }
}

/// What the focused window is, as far as the room knows by itself: its application and title,
/// and whether that application is a terminal. (Spatiand's own applications and Mac windows say
/// more about themselves; see `docs/ai-integrations.md`.)
pub fn describe_focus(state: &crate::state::Spatiand) -> (Description, Option<usize>) {
    let (focus, window, _) = focus_of(state, false);
    (focus, window)
}

/// The focused window by the room's own lights, and if `ask`, its own account of itself on the
/// way (see [`crate::xr::ask_description`]).
fn focus_of(state: &crate::state::Spatiand, ask: bool) -> (Description, Option<usize>, Option<std::sync::mpsc::Receiver<String>>) {
    let Some(id) = state.layout.focused_id() else {
        return (Description::default(), None, None);
    };
    let window = state.space.elements().find(|w| state.layout.id_of(w) == Some(id)).cloned();
    let app = state.app_id_of_id(id).unwrap_or_default();
    let title = window.as_ref().and_then(|w| state.title_of(w)).unwrap_or_default();
    let answer = if ask {
        // With the windows shown in its places (`embed::ask_description`).
        let own = window.as_ref().and_then(|w| w.toplevel()).and_then(|t| crate::embed::ask_description(state, t.wl_surface()));
        // A Mac window says nothing through the protocol: its application is asked instead.
        // (First, not failing the other: a window that has had something beside it has an
        // object of the protocol's, `set_beside`, through which it would be asked and say
        // nothing.)
        #[cfg(target_os = "macos")]
        let own = crate::mac::describe_window(window.as_ref(), &app).or(own);
        own
    } else {
        None
    };
    let mut description = Description::titled(&app, &title);
    // What else is in front of the buddy: a name on another window's title fits what they
    // are about to say (`spatiand_voice::glossary`). The room's own knowledge, sent nowhere.
    description.around = state.space.elements().filter(|w| state.layout.id_of(w) != Some(id)).filter_map(|w| state.title_of(w)).collect();
    if is_terminal(&app) {
        description.kind = "terminal".into();
        // A shell's title is usually where it is.
        if title.starts_with('~') || title.starts_with('/') {
            description.directory = title.clone();
        } else if let Some((_, place)) = title.split_once(':') {
            description.directory = place.trim().to_string();
        }
    }
    (description, Some(id), answer)
}

/// What the field that has the keyboard takes, as its program says through `zwp_text_input_v3`
/// (`set_content_type`): SpatiMesh of every field of a page. Asked of the room on its own turns, as the
/// focus is. A program that has no text input -- the room's own applications, an X11 one, whatever is
/// behind the room's own client (`crate::remote`) -- says nothing, and it is [`Field::Text`].
pub(crate) fn field_of(state: &crate::state::Spatiand, shell: bool) -> Field {
    use smithay::wayland::text_input::TextInputSeat;
    if shell {
        return Field::Text;
    }
    state.seat.text_input().active_content_type().map_or(Field::Text, |(hint, purpose)| field_for(hint, purpose))
}

fn field_for(hint: ContentHint, purpose: ContentPurpose) -> Field {
    match purpose {
        ContentPurpose::Password | ContentPurpose::Pin => Field::Secret,
        // A password shown by its eye; and every field of a window that is to remember nothing.
        _ if hint.intersects(ContentHint::HiddenText | ContentHint::SensitiveData) => Field::Secret,
        // A telephone's field too (`type="tel"`): many a page's box for a one-time code is one, and a
        // telephone number said as its digits is wanted as them ("+62 812" is left as it was heard).
        ContentPurpose::Digits | ContentPurpose::Number | ContentPurpose::Phone => Field::Numbers,
        _ => Field::Text,
    }
}

/// A window's own account of itself, over what the room knew of it: what it says wins, what it
/// leaves out the room fills in.
fn told(basic: &Description, json: &str) -> Description {
    let Some(mut said) = Description::from_json(json) else {
        log::warn!("dictation: a window described itself in something that is not JSON: {:?}", json.chars().take(80).collect::<String>());
        return basic.clone();
    };
    if said.app.is_empty() {
        said.app = basic.app.clone();
    }
    if said.title.is_empty() {
        said.title = basic.title.clone();
    }
    if said.kind.is_empty() {
        said.kind = basic.kind.clone();
    }
    if said.directory.is_empty() {
        said.directory = basic.directory.clone();
    }
    said.around = basic.around.clone();
    // A terminal that says only its text (a Mac's): its commands are on its prompts.
    if said.is_terminal() && said.commands.is_empty() {
        said.commands = spatiand_voice::context::prompt_commands(&said.text);
    }
    said
}

/// How many of a repository's names a window of this machine's, counted as another's, is given.
const REPOSITORY_NAMES: usize = 40;

/// A description (`describe`'s JSON) given to the room by the side that shows another machine's
/// windows, with the names of the repository its `directory` is in added to its `vocabulary`
/// (none twice, whatever their case): the room reads no folder of a window it counts as
/// another machine's (`remote.`), so the side that can read them says them
/// (`spatiand_voice::scan::vocabulary_for`, read again only when the repository has changed).
/// What is not JSON, or has no directory in a repository, is given back as it came. It reads
/// the folders: never on the thread that draws the room. Only the Mac's side has such windows
/// today: the remote client answers no `describe`, and `spatiand-host` builds no description.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn with_repository_names(json: String) -> String {
    let Ok(serde_json::Value::Object(mut said)) = serde_json::from_str::<serde_json::Value>(&json) else { return json };
    let Some(directory) = said.get("directory").and_then(serde_json::Value::as_str).map(str::trim).filter(|d| !d.is_empty()).map(str::to_string) else {
        return json;
    };
    let names = spatiand_voice::scan::vocabulary_for(&directory, REPOSITORY_NAMES);
    if names.is_empty() {
        return json;
    }
    let vocabulary = said.entry("vocabulary").or_insert_with(|| serde_json::Value::Array(Vec::new()));
    let Some(list) = vocabulary.as_array_mut() else { return json };
    for name in names {
        if !list.iter().any(|w| w.as_str().is_some_and(|w| w.eq_ignore_ascii_case(&name))) {
            list.push(serde_json::Value::String(name));
        }
    }
    serde_json::Value::Object(said).to_string()
}

/// Whether an application id is a terminal's: ours, the Mac's own and the usual Linux ones, by
/// any of the names they go by.
pub(crate) fn is_terminal(app: &str) -> bool {
    let app = app.to_lowercase();
    const TERMINALS: &[&str] = &[
        "spatiquill", "konsole", "com.apple.terminal", "iterm", "ghostty", "kitty", "alacritty", "wezterm", "konsole", "gnome.terminal",
        "ptyxis", "kgx", "org.gnome.console", "foot", "xterm", "tilix", "terminator", "warp",
    ];
    TERMINALS.iter().any(|t| app.contains(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_s_own_account_wins_and_the_room_fills_the_gaps() {
        let basic = Description { kind: "terminal".into(), app: "id.prasetya.spatiand.spatiquill".into(), title: "~".into(), ..Default::default() };
        let said = told(&basic, r#"{"directory":"~/Documents","commands":["ls"],"vocabulary":["Cargo.toml"]}"#);
        assert_eq!(said.kind, "terminal");
        assert_eq!(said.app, basic.app);
        assert_eq!(said.directory, "~/Documents");
        assert_eq!(said.commands, vec!["ls".to_string()]);
        assert_eq!(told(&basic, "not json"), basic);
    }

    #[test]
    fn a_window_in_a_repository_is_given_its_names_once_and_others_as_they_came() {
        let root = std::env::temp_dir().join(format!("spatiand-dictate-repo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(root.join("README.md"), "# Zorbiand\n\nZorbiand is the room. ZorbiQuill is its terminal; ZorbiQuill types.\n").unwrap();
        let json = serde_json::json!({"kind": "text", "directory": root.join("docs").to_string_lossy(), "vocabulary": ["zorbiquill", "Cargo.toml"]}).to_string();
        let given: serde_json::Value = serde_json::from_str(&with_repository_names(json)).unwrap();
        let vocabulary: Vec<&str> = given["vocabulary"].as_array().unwrap().iter().filter_map(|w| w.as_str()).collect();
        // The window's own first, as it said them; the repository's after, none twice.
        assert_eq!(&vocabulary[..2], ["zorbiquill", "Cargo.toml"]);
        assert!(vocabulary.contains(&"Zorbiand"), "{vocabulary:?}");
        assert_eq!(vocabulary.iter().filter(|w| w.eq_ignore_ascii_case("zorbiquill")).count(), 1, "{vocabulary:?}");
        assert_eq!(given["kind"], "text");
        // No directory, one in no repository, or not JSON: as it came.
        for json in [r#"{"kind":"web","title":"x"}"#, r#"{"directory":"relative/folder"}"#, "not json"] {
            assert_eq!(with_repository_names(json.to_string()), json);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn whisper_s_punctuation_is_made_plain_and_its_letters_kept() {
        assert_eq!(plain_punctuation("It\u{2019}s \u{201C}café\u{201D} \u{2014} ok\u{2026}"), "It's \"café\" - ok...");
        let said = "café naïve Ünïcödé 日本 😂";
        assert_eq!(plain_punctuation(said), said);
    }

    #[test]
    fn terminals_are_known_by_any_of_their_names() {
        assert!(is_terminal("spatiquill"));
        assert!(is_terminal("remote.darkphoenix.com.apple.Terminal"));
        assert!(is_terminal("remote.deepmagpie.org.gnome.Ptyxis"));
        assert!(!is_terminal("spatimesh"));
        assert!(!is_terminal("remote.darkphoenix.com.apple.Safari"));
    }
}

/// Dictation driven whole: a sound of the test's own for the microphone, a stand-in for hemera on
/// this machine's loopback, and the room's calls as its loops make them.
#[cfg(test)]
mod heard_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard};

    /// The settings and the microphone are the process's: one of these tests at a time.
    static ONE: Mutex<()> = Mutex::new(());

    /// What the stand-in was sent, and what it answers with, phrase by phrase ("" once it has no more).
    #[derive(Clone, Default)]
    struct Whisper {
        address: String,
        phrases: Arc<AtomicUsize>,
        answers: Arc<Mutex<std::collections::VecDeque<String>>>,
        /// How long each answer takes.
        takes: Duration,
        /// What was asked: each request's head and body.
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl Whisper {
        fn new(answers: &[&str], takes: Duration) -> Whisper {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let whisper = Whisper {
                address: format!("http://{}", listener.local_addr().unwrap()),
                answers: Arc::new(Mutex::new(answers.iter().map(|a| a.to_string()).collect())),
                takes,
                ..Default::default()
            };
            let serves = whisper.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let serves = serves.clone();
                    std::thread::spawn(move || serves.serve(stream));
                }
            });
            whisper
        }

        fn serve(&self, mut stream: std::net::TcpStream) {
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 65536];
            loop {
                let head = loop {
                    if let Some(at) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        break at + 4;
                    }
                    match stream.read(&mut buffer) {
                        Ok(n) if n > 0 => bytes.extend_from_slice(&buffer[..n]),
                        _ => return,
                    }
                };
                let said = String::from_utf8_lossy(&bytes[..head]).to_lowercase();
                let length: usize = said.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|l| l.trim().parse().ok()).unwrap_or(0);
                while bytes.len() < head + length {
                    match stream.read(&mut buffer) {
                        Ok(n) if n > 0 => bytes.extend_from_slice(&buffer[..n]),
                        _ => return,
                    }
                }
                self.asked.lock().unwrap().push(String::from_utf8_lossy(&bytes[..head + length]).to_string());
                bytes.drain(..head + length);
                let (code, answer) = if said.contains("/audio/transcriptions") {
                    self.phrases.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(self.takes);
                    let text = self.answers.lock().unwrap().pop_front().unwrap_or_default();
                    ("200 OK", serde_json::json!({ "text": text }).to_string())
                } else {
                    ("404 Not Found", "{}".to_string())
                };
                if stream.write_all(format!("HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{answer}", answer.len()).as_bytes()).is_err() {
                    return;
                }
            }
        }

        fn heard(&self) -> usize {
            self.phrases.load(Ordering::SeqCst)
        }
    }

    /// The settings name `hemera`, in a folder of the test's own; the microphone is `phrases` sounds
    /// that move as a voice does, a second each, with a pause after each that ends a phrase.
    fn made_up(hemera: &str, phrases: usize) -> MutexGuard<'static, ()> {
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("spatiand-dictate-heard-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::env::set_var("SPATIAND_APPS_CONFIG", &root);
        let folder = spatiand_sync::default_folders().0;
        assert!(folder.starts_with(&root), "{folder:?}");
        let mut settings = spatiand_ai::AiSettings::default();
        settings.hemera = hemera.to_string();
        settings.save(&folder).unwrap();
        let mut pcm: Vec<i16> = Vec::new();
        for _ in 0..phrases {
            for i in 0..16_000 {
                let gain = [1.0, 0.45, 0.8, 0.3][i / 320 % 4];
                pcm.push((((i % 80) as f32 / 40.0 - 1.0) * 9000.0 * gain) as i16);
            }
            pcm.extend((0..24_000).map(|i| (i * 7 % 31) as i16 - 15));
        }
        let wav = root.join("voice.wav");
        std::fs::write(&wav, spatiand_voice::hemera::wav(&pcm, 16_000)).unwrap();
        std::env::set_var("SPATIAND_LISTEN_WAV", &wav);
        one
    }

    fn into(app: &str) -> Description {
        Description::titled(app, app)
    }

    /// The room's turns until `done`, what each gave to be typed: `(while the focus was, text)`.
    fn turns(dictation: &mut Dictation, most: f32, mut done: impl FnMut(&Dictation, &[String]) -> bool) -> Vec<String> {
        let began = Instant::now();
        let mut typed = Vec::new();
        while !done(dictation, &typed) && began.elapsed().as_secs_f32() < most {
            typed.extend(dictation.tick());
            std::thread::sleep(Duration::from_millis(10));
        }
        typed
    }

    #[test]
    fn words_said_to_one_window_are_never_typed_into_another() {
        let whisper = Whisper::new(&["are you alone now"], Duration::from_millis(600));
        let _one = made_up(&whisper.address, 1);
        let mut dictation = Dictation::default();
        dictation.toggle(into("a chat"), Some(1));
        // Said in the chat; and while it is being written, another window is chosen.
        turns(&mut dictation, 6.0, |_, _| whisper.heard() == 1);
        dictation.focus_changed(into("a letter"), Some(2));
        let typed = turns(&mut dictation, 2.0, |_, _| false);
        assert_eq!(typed, Vec::<String>::new(), "typed into the letter");
        // Not lost: the card has it, says what it is, and types it where the buddy is if pressed.
        assert!(dictation.notice().contains("are you alone now"), "{}", dictation.notice());
        assert!(dictation.owns_notice());
        assert_eq!(dictation.take_review().as_deref(), Some("are you alone now"));
    }

    /// The Mac's desktop and the Deck's: switched off as the last of it is still being written, and
    /// another window in front by then.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn on_a_desktop_too_what_was_said_to_one_window_is_not_typed_into_another() {
        let whisper = Whisper::new(&["see you at nine"], Duration::from_millis(600));
        let _one = made_up(&whisper.address, 1);
        let (ask, asked) = std::sync::mpsc::channel();
        let (say, said) = std::sync::mpsc::channel();
        let listens = std::thread::spawn(move || on_a_desktop(asked, move |what| drop(say.send(what))));
        ask.send(Asked::Focus(into("a chat"), 7)).unwrap();
        ask.send(Asked::Listen(true)).unwrap();
        let began = Instant::now();
        while whisper.heard() == 0 && began.elapsed() < Duration::from_secs(6) {
            std::thread::sleep(Duration::from_millis(10));
        }
        ask.send(Asked::Listen(false)).unwrap();
        ask.send(Asked::Focus(into("a letter"), 8)).unwrap();
        match said.recv_timeout(Duration::from_secs(5)) {
            Ok(Said::Elsewhere(words)) => assert_eq!(words, "see you at nine"),
            Ok(Said::Text(words)) => panic!("{words:?} typed into the letter"),
            _ => panic!("nothing said of it"),
        }
        drop(ask);
        listens.join().unwrap();
        assert!(said.try_recv().is_err());
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn on_a_desktop_too_what_may_be_only_a_noise_is_offered() {
        let whisper = Whisper::new(&["here it is.", "Thank you."], Duration::from_millis(50));
        let _one = made_up(&whisper.address, 2);
        let (ask, asked) = std::sync::mpsc::channel();
        let (say, said) = std::sync::mpsc::channel();
        let listens = std::thread::spawn(move || on_a_desktop(asked, move |what| drop(say.send(what))));
        ask.send(Asked::Focus(into("a letter"), 7)).unwrap();
        ask.send(Asked::Listen(true)).unwrap();
        assert!(matches!(said.recv_timeout(Duration::from_secs(8)), Ok(Said::Text(words)) if words == "here it is."));
        assert!(matches!(said.recv_timeout(Duration::from_secs(8)), Ok(Said::Noise(words)) if words == " Thank you."));
        drop(ask);
        listens.join().unwrap();
        assert!(said.try_recv().is_err());
    }

    #[test]
    fn with_no_room_on_show_the_microphone_is_closed() {
        let whisper = Whisper::new(&["one", "two", "three", "four"], Duration::from_millis(300));
        let _one = made_up(&whisper.address, 4);
        let mut dictation = Dictation::default();
        dictation.toggle(into("a letter"), Some(1));
        turns(&mut dictation, 6.0, |_, typed| typed.len() == 1);
        // The glasses go in the middle of a phrase, and are back seven seconds later: the loop has
        // had no turn of dictation's meanwhile (the phone's and the Mac's with no glasses).
        std::thread::sleep(Duration::from_millis(1200));
        for _ in 0..70 {
            dictation.no_room();
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(whisper.heard() <= 2, "{} phrases heard, two of them with no room on show", whisper.heard());
        let typed = turns(&mut dictation, 1.0, |_, _| false);
        assert_eq!(typed, Vec::<String>::new(), "typed as the glasses came back");
        assert_eq!(dictation.look(), Dictating::Off);
        // What was being said then is offered; and that it stopped is said.
        assert!(dictation.notice().contains("two"), "{}", dictation.notice());
        dictation.review = None;
        assert!(dictation.notice().contains("Stopped listening"), "{}", dictation.notice());
    }

    /// `seconds` of the motion sensor's samples, as a room loop hands them on: as on a head, or as
    /// they lie.
    fn glasses(dictation: &mut Dictation, wear: &mut spatiand_track::Wear, seconds: u32, on_a_head: bool) {
        let (gyro, accel) = if on_a_head { (0.4, 0.004) } else { (0.03, 0.0008) };
        for i in 0..seconds * 1000 {
            let way = if i / 20 % 2 == 0 { glam::DVec3::X } else { glam::DVec3::NEG_X };
            dictation.glasses(wear.sample(&spatiand_hmd::ImuSample {
                timestamp_ns: 0,
                gyro: way * gyro,
                accel: glam::DVec3::Z + way * accel,
                mag: glam::DVec3::ZERO,
                temperature_c: None,
            }));
        }
    }

    /// The dictation under way was begun so much earlier than it was.
    fn begun_earlier(dictation: &mut Dictation, by: Duration) {
        let running = dictation.running.as_mut().unwrap();
        running.began = running.began.checked_sub(by).unwrap();
    }

    #[test]
    fn with_the_glasses_taken_off_the_microphone_is_closed_and_the_card_says_so() {
        let whisper = Whisper::new(&["one", "two", "three", "four"], Duration::from_millis(300));
        let _one = made_up(&whisper.address, 4);
        let mut dictation = Dictation::default();
        let mut wear = spatiand_track::Wear::default();
        dictation.toggle(into("a letter"), Some(1));
        assert!(crate::assist::microphone_is_with("dictation"));
        turns(&mut dictation, 6.0, |_, typed| typed.len() == 1);
        // Worn, it goes on; off by their own sensor, in the middle of a phrase, it does not.
        glasses(&mut dictation, &mut wear, 30, true);
        dictation.glasses(wear.sensor(true));
        turns(&mut dictation, 1.2, |_, _| false);
        assert_eq!(dictation.look(), Dictating::Listening);
        dictation.glasses(wear.sensor(false));
        assert_eq!(dictation.look(), Dictating::Finishing);
        assert!(!crate::assist::microphone_is_with("dictation"), "the status bar's mark is left");
        // The loop has its turns all the while: the glasses are plugged in.
        let typed = turns(&mut dictation, 5.0, |_, _| false);
        assert_eq!(typed, Vec::<String>::new(), "typed with the glasses off");
        assert!(whisper.heard() <= 2, "{} phrases heard, two of them with the glasses off", whisper.heard());
        assert_eq!(dictation.look(), Dictating::Off);
        // What was being said then is offered for as long as they are off, and from when they are on.
        let long_ago = Instant::now().checked_sub(ELSEWHERE_FOR * 2).unwrap();
        dictation.review.as_mut().unwrap().since = long_ago;
        dictation.trouble.as_mut().unwrap().1 = long_ago;
        turns(&mut dictation, 0.1, |_, _| false);
        assert!(dictation.notice().contains("two"), "{}", dictation.notice());
        dictation.glasses(wear.sensor(true));
        let typed = turns(&mut dictation, 1.0, |_, _| false);
        assert_eq!((typed, dictation.look()), (Vec::new(), Dictating::Off), "it began by itself");
        assert!(dictation.notice().contains("two"), "{}", dictation.notice());
        // And that it stopped is said to who wears them now, once.
        assert_eq!(dictation.take_review().as_deref(), Some("two"));
        assert!(dictation.notice().contains("glasses were taken off"), "{}", dictation.notice());
        dictation.trouble = None;
        dictation.glasses(wear.sensor(false));
        dictation.glasses(wear.sensor(true));
        turns(&mut dictation, 0.1, |_, _| false);
        assert_eq!(dictation.notice(), "");
    }

    #[test]
    fn with_the_glasses_laid_down_the_microphone_is_closed_whatever_their_sensor_says() {
        let whisper = Whisper::new(&[], Duration::ZERO);
        let _one = made_up(&whisper.address, 0);
        for sensor in [None, Some(true), Some(false)] {
            let mut dictation = Dictation::default();
            let mut wear = spatiand_track::Wear::default();
            // Their sensor may have had them off, wrongly, since before dictation began.
            if let Some(worn) = sensor {
                dictation.glasses(wear.sensor(worn));
            }
            dictation.toggle(into("a letter"), Some(1));
            begun_earlier(&mut dictation, Duration::from_secs(60));
            glasses(&mut dictation, &mut wear, 30, true);
            glasses(&mut dictation, &mut wear, 9, false);
            assert_eq!(dictation.look(), Dictating::Listening, "{sensor:?}");
            glasses(&mut dictation, &mut wear, 1, false);
            assert_ne!(dictation.look(), Dictating::Listening, "{sensor:?}");
            turns(&mut dictation, 2.0, |d, _| d.look() == Dictating::Off);
            assert!(dictation.notice().contains("glasses were laid down"), "{}", dictation.notice());
            // Picked up again, it is not begun by itself.
            glasses(&mut dictation, &mut wear, 5, true);
            turns(&mut dictation, 0.1, |_, _| false);
            assert_eq!(dictation.look(), Dictating::Off, "{sensor:?}");
        }
    }

    #[test]
    fn begun_by_hand_with_the_glasses_off_it_listens_until_they_go_off_again() {
        let whisper = Whisper::new(&[], Duration::ZERO);
        let _one = made_up(&whisper.address, 0);
        let mut dictation = Dictation::default();
        let mut wear = spatiand_track::Wear::default();
        // On the table, before it is known that they lie there and after; and their sensor late.
        glasses(&mut dictation, &mut wear, 4, false);
        dictation.toggle(into("a letter"), Some(1));
        glasses(&mut dictation, &mut wear, 60, false);
        assert_eq!(dictation.look(), Dictating::Listening);
        dictation.toggle(Description::default(), None);
        turns(&mut dictation, 2.0, |d, _| d.look() == Dictating::Off);
        dictation.toggle(into("a letter"), Some(1));
        begun_earlier(&mut dictation, Duration::from_secs(60));
        glasses(&mut dictation, &mut wear, 60, false);
        dictation.glasses(wear.sensor(false));
        assert_eq!(dictation.look(), Dictating::Listening);
        // Taken up and laid down again: closed.
        glasses(&mut dictation, &mut wear, 3, true);
        assert_eq!(dictation.look(), Dictating::Listening);
        glasses(&mut dictation, &mut wear, 10, false);
        assert_ne!(dictation.look(), Dictating::Listening);
        turns(&mut dictation, 2.0, |d, _| d.look() == Dictating::Off);
        // With their sensor's word alone: put on in between, and taken off again.
        glasses(&mut dictation, &mut wear, 1, true);
        dictation.toggle(into("a letter"), Some(1));
        dictation.glasses(wear.sensor(false));
        assert_eq!(dictation.look(), Dictating::Listening);
        dictation.glasses(wear.sensor(true));
        assert_eq!(dictation.look(), Dictating::Listening);
        dictation.glasses(wear.sensor(false));
        assert_ne!(dictation.look(), Dictating::Listening);
    }

    #[test]
    fn a_command_said_to_a_terminal_waits_on_the_card_wherever_the_focus_went() {
        let whisper = Whisper::new(&["reboot"], Duration::from_millis(100));
        let _one = made_up(&whisper.address, 1);
        let mut dictation = Dictation::default();
        dictation.toggle(Description { kind: "terminal".into(), ..into("spatiquill") }, Some(1));
        // The focus goes to a chat while the phrase is still being heard.
        turns(&mut dictation, 6.0, |d, _| d.notice().contains("Hearing"));
        dictation.focus_changed(into("a chat"), Some(2));
        let typed = turns(&mut dictation, 3.5, |d, _| d.owns_notice() && d.notice().contains("reboot"));
        assert_eq!(typed, Vec::<String>::new(), "a terminal's words typed into the chat");
        assert!(dictation.notice().contains("reboot"), "{}", dictation.notice());
    }

    #[test]
    fn a_sound_that_was_no_words_leaves_the_card_saying_that_the_room_listens() {
        let whisper = Whisper::new(&["*ahem*"], Duration::from_millis(50));
        let _one = made_up(&whisper.address, 1);
        let mut dictation = Dictation::default();
        dictation.toggle(into("a letter"), Some(1));
        turns(&mut dictation, 6.0, |_, _| whisper.heard() == 1);
        turns(&mut dictation, 1.0, |_, _| false);
        assert_eq!(dictation.look(), Dictating::Listening);
        assert!(dictation.notice().contains("Listening"), "{}", dictation.notice());
    }

    #[test]
    fn a_whole_phrase_the_room_often_hears_in_noise_is_offered_and_not_typed() {
        for said in ["Thank you.", "Bye", "Terima kasih", "you"] {
            let whisper = Whisper::new(&[said], Duration::from_millis(50));
            let _one = made_up(&whisper.address, 1);
            let mut dictation = Dictation::default();
            dictation.toggle(into("a letter"), Some(1));
            let typed = turns(&mut dictation, 4.0, |d, _| d.notice().ends_with(&format!("\n{said}")));
            assert_eq!(typed, Vec::<String>::new());
            let card = dictation.notice();
            assert!(card.ends_with(&format!("\n{said}")) && card.contains("noise") && to_be_typed(&card), "{card}");
            // The microphone is open still, and the card says so.
            assert_eq!(dictation.look(), Dictating::Listening);
            assert!(card.contains("listening"), "{card}");
            // Pressed, it is typed, once.
            assert!(dictation.owns_notice());
            assert_eq!(dictation.take_review().as_deref(), Some(said));
            assert_eq!(dictation.take_review(), None);
            assert!(!dictation.notice().contains("noise"), "{}", dictation.notice());
        }
    }

    #[test]
    fn what_was_offered_as_noise_goes_after_half_a_minute() {
        let whisper = Whisper::new(&["Thank you."], Duration::from_millis(50));
        let _one = made_up(&whisper.address, 1);
        let mut dictation = Dictation::default();
        // Into a terminal too, where a command waits for as long as it takes.
        dictation.toggle(Description { kind: "terminal".into(), ..into("spatiquill") }, Some(1));
        turns(&mut dictation, 4.0, |d, _| d.owns_notice() && d.notice().contains("Thank you"));
        assert!(dictation.notice().ends_with("\nThank you"), "{}", dictation.notice());
        let waiting = dictation.review.as_mut().unwrap();
        waiting.since = waiting.since.checked_sub(ELSEWHERE_FOR).unwrap();
        turns(&mut dictation, 0.1, |_, _| false);
        assert!(dictation.review.is_none());
        assert_eq!(dictation.take_review(), None);
    }

    #[test]
    fn a_phrase_that_is_typed_or_another_dropped_one_takes_the_offers_place() {
        let whisper = Whisper::new(&["you", "Bye", "see you at nine"], Duration::from_millis(50));
        let _one = made_up(&whisper.address, 3);
        let mut dictation = Dictation::default();
        dictation.toggle(into("a letter"), Some(1));
        turns(&mut dictation, 4.0, |d, _| d.notice().ends_with("\nyou"));
        assert!(dictation.notice().ends_with("\nyou"), "{}", dictation.notice());
        turns(&mut dictation, 4.0, |d, _| d.notice().contains("Bye"));
        assert!(dictation.notice().ends_with("\nBye"), "{}", dictation.notice());
        let typed = turns(&mut dictation, 4.0, |_, typed| typed.len() == 1);
        assert_eq!(typed, ["see you at nine"]);
        assert!(dictation.review.is_none(), "{}", dictation.notice());
    }

    /// Glasses handled as they are taken off make a noise themselves: what is to be read as they are
    /// on again was under the offer to type it, and was over before that went.
    #[test]
    fn a_noise_does_not_hide_why_dictation_stopped() {
        let whisper = Whisper::new(&["one", "Thank you."], Duration::from_millis(300));
        let _one = made_up(&whisper.address, 2);
        let mut dictation = Dictation::default();
        dictation.toggle(into("a letter"), Some(1));
        turns(&mut dictation, 6.0, |_, typed| typed.len() == 1);
        turns(&mut dictation, 1.2, |_, _| false);
        dictation.glasses(Some(spatiand_track::WearChange::Off(spatiand_track::Off::Sensor)));
        turns(&mut dictation, 5.0, |d, _| d.look() == Dictating::Off);
        assert!(dictation.review.as_ref().is_some_and(|w| w.noise));
        assert!(dictation.notice().contains("glasses were taken off"), "{}", dictation.notice());
        // Nobody read it.
        dictation.trouble.as_mut().unwrap().1 = Instant::now().checked_sub(TROUBLE_FOR).unwrap();
        dictation.glasses(Some(spatiand_track::WearChange::On));
        turns(&mut dictation, 0.1, |_, _| false);
        assert!(dictation.notice().contains("glasses were taken off"), "{}", dictation.notice());
        // What is not on the card is not typed by pressing it; it is offered after.
        assert_eq!(dictation.take_review(), None);
        dictation.trouble.as_mut().unwrap().1 = Instant::now().checked_sub(TROUBLE_FOR).unwrap();
        assert!(dictation.notice().contains("noise") && to_be_typed(&dictation.notice()), "{}", dictation.notice());
        assert_eq!(dictation.take_review().as_deref(), Some("Thank you."));
    }

    #[test]
    fn a_noise_never_takes_the_place_of_words_that_wait() {
        let whisper = Whisper::new(&["reboot", "Thank you."], Duration::from_millis(50));
        let _one = made_up(&whisper.address, 2);
        let mut dictation = Dictation::default();
        dictation.toggle(Description { kind: "terminal".into(), ..into("spatiquill") }, Some(1));
        turns(&mut dictation, 8.0, |_, _| whisper.heard() == 2);
        turns(&mut dictation, 0.5, |_, _| false);
        assert_eq!(dictation.take_review().as_deref(), Some("reboot"));
        assert_eq!(dictation.take_review(), None);
    }

    /// Pressed after something was typed there, it is a phrase like the others: a space before it.
    #[test]
    fn a_dropped_phrase_that_is_pressed_stands_apart_from_what_was_typed() {
        let whisper = Whisper::new(&["the file is there.", "Thank you.", "See you."], Duration::from_millis(50));
        let _one = made_up(&whisper.address, 3);
        let mut dictation = Dictation::default();
        dictation.toggle(into("a letter"), Some(1));
        let mut typed = turns(&mut dictation, 8.0, |d, _| d.owns_notice() && d.notice().contains("Thank you."));
        typed.extend(dictation.take_review());
        typed.extend(turns(&mut dictation, 4.0, |_, typed| typed.len() == 1));
        assert_eq!(typed.concat(), "the file is there. Thank you. See you.");
    }

    /// The lines of this process's log, for as long as it runs.
    fn log_lines() -> &'static Mutex<Vec<String>> {
        static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());
        struct Kept;
        impl log::Log for Kept {
            fn enabled(&self, _: &log::Metadata) -> bool {
                true
            }
            fn log(&self, record: &log::Record) {
                LINES.lock().unwrap().push(record.args().to_string());
            }
            fn flush(&self) {}
        }
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            log::set_logger(&Kept).expect("no other test of this program has a log of its own");
            log::set_max_level(log::LevelFilter::Debug);
        });
        &LINES
    }

    /// Dictation into window 1, whose field takes `field`.
    fn into_a_field(field: Field, app: &str) -> Dictation {
        let mut dictation = Dictation::default();
        dictation.here.field = field;
        dictation.toggle(into(app), Some(1));
        dictation
    }

    #[test]
    fn numbers_said_into_a_secret_field_are_its_digits_alone_and_nothing_of_them_is_kept() {
        let lines = log_lines();
        let whisper = Whisper::new(&["9, 1, 2, 3, 4, 5, 6.", "tujuh delapan sembilan nol tujuh delapan sembilan", "xylophone Zorbimund", "Thank you.", "and a word more"], Duration::from_millis(50));
        let _one = made_up(&whisper.address, 5);
        let mut dictation = into_a_field(Field::Secret, "a page");
        let typed = turns(&mut dictation, 16.0, |_, typed| typed.len() == 3);
        // The second run of digits goes on where the first ended.
        assert_eq!(typed, ["9123456", "7890789", " xylophone Zorbimund"]);
        // What is more often a noise is dropped there, and nothing is offered.
        turns(&mut dictation, 8.0, |_, _| whisper.heard() == 4);
        turns(&mut dictation, 0.3, |_, _| false);
        assert!(dictation.review.is_none(), "{}", dictation.notice());
        // Into another field: a phrase like any, with nothing of the ones before in its prompt.
        dictation.now_at(into("a page"), Here { field: Field::Text, ..dictation.here });
        assert_eq!(turns(&mut dictation, 8.0, |_, typed| typed.len() == 1), ["and a word more"]);
        let recent = dictation.running.as_ref().unwrap().voice.recent();
        assert_eq!(recent, ["and a word more"]);
        let kept: Vec<&str> = dictation.typed_there.iter().flat_map(|(_, typed)| typed.iter().map(|t| t.text.as_str())).collect();
        assert_eq!(kept, ["and a word more"]);
        let asked = whisper.asked.lock().unwrap().clone();
        assert!(asked.iter().all(|a| a.contains("/audio/transcriptions")), "a model was asked about it");
        let logged = lines.lock().unwrap().join("\n");
        assert!(logged.contains("dictation: typed into a secret field"), "{logged}");
        for word in ["9123456", "9, 1, 2, 3", "7890789", "tujuh", "xylophone", "Zorbimund"] {
            assert!(!asked.iter().any(|a| a.contains(word)), "{word:?} went into a prompt");
            assert!(!logged.contains(word), "{word:?} is in the log:\n{logged}");
        }
    }

    #[test]
    fn a_secret_that_waits_on_the_card_is_not_shown_there() {
        let lines = log_lines();
        let whisper = Whisper::new(&["4 0 7 7, 3 0 9 5"], Duration::from_millis(600));
        let _one = made_up(&whisper.address, 1);
        let mut dictation = into_a_field(Field::Secret, "a page");
        turns(&mut dictation, 6.0, |_, _| whisper.heard() == 1);
        // The field is left while it is written, for another of the same window: never typed there.
        dictation.now_at(into("a page"), Here { field: Field::Text, ..dictation.here });
        assert_eq!(turns(&mut dictation, 3.0, |d, _| d.review.is_some()), Vec::<String>::new());
        let card = dictation.notice();
        assert!(card.ends_with(&format!("\n{}", "\u{2022}".repeat(8))) && card.contains("private field") && to_be_typed(&card), "{card}");
        assert!(card.contains("listening"), "{card}");
        assert_eq!(dictation.take_review().as_deref(), Some("40773095"));
        assert!(dictation.typed_there.is_none(), "kept to be learnt from");
        // (The log has the lines of every test that runs meanwhile: a number long enough to be this one.)
        let logged = lines.lock().unwrap().iter().filter(|l| l.contains("40773095")).cloned().collect::<Vec<_>>();
        assert_eq!(logged, Vec::<String>::new());
    }

    #[test]
    fn words_said_to_a_field_that_is_seen_are_not_typed_into_a_secret_one() {
        let whisper = Whisper::new(&["my name is Budi"], Duration::from_millis(600));
        let _one = made_up(&whisper.address, 1);
        let mut dictation = into_a_field(Field::Text, "a page");
        turns(&mut dictation, 6.0, |_, _| whisper.heard() == 1);
        dictation.now_at(into("a page"), Here { field: Field::Secret, ..dictation.here });
        assert_eq!(turns(&mut dictation, 3.0, |d, _| d.review.is_some()), Vec::<String>::new());
        assert!(dictation.notice().contains("another field") && dictation.notice().ends_with("\nmy name is Budi"), "{}", dictation.notice());
    }

    #[test]
    fn a_terminals_secret_waits_there_unseen_and_no_model_is_asked_about_it() {
        let whisper = Whisper::new(&["open sesame"], Duration::from_millis(50));
        let _one = made_up(&whisper.address, 1);
        let mut dictation = Dictation::default();
        dictation.here.field = Field::Secret;
        dictation.toggle(Description { kind: "terminal".into(), ..into("spatiquill") }, Some(1));
        turns(&mut dictation, 6.0, |d, _| d.review.is_some());
        assert!(dictation.notice().ends_with(&format!("?\n{}", "\u{2022}".repeat(11))), "{}", dictation.notice());
        assert_eq!(whisper.asked.lock().unwrap().len(), 1);
        assert_eq!(dictation.take_review().as_deref(), Some("open sesame"));
    }

    #[test]
    fn numbers_said_into_a_plain_number_field_are_digits_and_kept_as_any_phrase() {
        let whisper = Whisper::new(&["One, two.", "3 4.", "Thank you."], Duration::from_millis(50));
        let _one = made_up(&whisper.address, 3);
        let mut dictation = into_a_field(Field::Numbers, "a form");
        let typed = turns(&mut dictation, 10.0, |_, typed| typed.len() == 2);
        assert_eq!(typed, ["12", "34"]);
        assert_eq!(dictation.running.as_ref().unwrap().voice.recent(), ["One, two.", "3 4."]);
        assert_eq!(dictation.typed_there.as_ref().unwrap().1.len(), 2);
        turns(&mut dictation, 6.0, |d, _| d.review.is_some());
        assert!(dictation.notice().ends_with("\nThank you."), "{}", dictation.notice());
    }

    #[test]
    fn a_field_is_secret_by_what_its_program_says_of_it() {
        use ContentHint as Hint;
        use ContentPurpose as Purpose;
        for purpose in [Purpose::Password, Purpose::Pin] {
            assert_eq!(field_for(Hint::None, purpose), Field::Secret);
        }
        for hint in [Hint::HiddenText, Hint::SensitiveData, Hint::SensitiveData | Hint::Spellcheck] {
            assert_eq!(field_for(hint, Purpose::Normal), Field::Secret);
            assert_eq!(field_for(hint, Purpose::Digits), Field::Secret);
        }
        assert_eq!(field_for(Hint::Spellcheck, Purpose::Number), Field::Numbers);
        assert_eq!(field_for(Hint::None, Purpose::Digits), Field::Numbers);
        assert_eq!(field_for(Hint::None, Purpose::Phone), Field::Numbers);
        assert_eq!(field_for(Hint::SensitiveData, Purpose::Phone), Field::Secret);
        assert_eq!(field_for(Hint::Spellcheck, Purpose::Email), Field::Text);
    }

    #[test]
    fn a_card_never_hides_that_the_microphone_is_open() {
        let whisper = Whisper::new(&["ls"], Duration::from_millis(50));
        let _one = made_up(&whisper.address, 1);
        let mut dictation = Dictation::default();
        dictation.toggle(Description { kind: "terminal".into(), ..into("spatiquill") }, Some(1));
        turns(&mut dictation, 8.0, |d, _| d.review.is_some());
        assert_eq!(dictation.look(), Dictating::Listening);
        assert!(dictation.notice().contains("ls") && dictation.notice().to_lowercase().contains("listening"), "{}", dictation.notice());
        dictation.trouble = Some(("hemera could not be reached".into(), Instant::now()));
        dictation.review = None;
        assert!(dictation.notice().to_lowercase().contains("listening"), "{}", dictation.notice());
        // Stopped, it says so no more.
        dictation.toggle(Description::default(), None);
        assert!(!dictation.notice().to_lowercase().contains("listening"), "{}", dictation.notice());
    }

    #[test]
    fn the_sound_goes_to_the_hemera_the_settings_name_now() {
        let old = Whisper::new(&["one", "two", "three"], Duration::ZERO);
        let new = Whisper::new(&["one", "two", "three"], Duration::ZERO);
        let _one = made_up(&old.address, 3);
        let mut dictation = Dictation::default();
        dictation.toggle(into("a letter"), Some(1));
        turns(&mut dictation, 6.0, |_, typed| typed.len() == 1);
        assert_eq!((old.heard(), new.heard()), (1, 0));
        let folder = spatiand_sync::default_folders().0;
        let mut settings = spatiand_ai::AiSettings::load(&folder);
        settings.hemera = new.address.clone();
        settings.save(&folder).unwrap();
        turns(&mut dictation, 5.0, |_, typed| typed.len() == 1);
        assert_eq!((old.heard(), new.heard()), (1, 1), "(the old, the new)");
        // And to none, once none is named: said, and not sent.
        settings.hemera = String::new();
        settings.save(&folder).unwrap();
        turns(&mut dictation, 5.0, |d, _| d.notice().contains("address"));
        assert_eq!((old.heard(), new.heard()), (1, 1), "(the old, the new)");
        assert!(dictation.notice().contains("address"), "{}", dictation.notice());
    }
}
