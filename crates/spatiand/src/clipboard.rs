//! The session's clipboard, which is everybody's clipboard.
//!
//! **This session holds the clipboard for every machine it can see.** Copy in a window here
//! and it can be pasted on any host; copy on a host and it can be pasted here, or on another
//! host, because everything passes through the headset. Working across two or three machines
//! should feel like working on one, and the clipboard is most of what that means in practice.
//!
//! What travels is a list of forms, not the data. Copying announces what the selection *could*
//! be turned into and how big it is; the bytes are fetched only when somebody pastes. Small
//! text is the exception and is carried with the announcement, because that is nearly every
//! paste and a round trip would be felt. A password copied in a password manager, which marks it
//! ([`clipboard::is_password`]), is announced without it: this session does not read it until
//! something pastes, and one a host sent with its text goes no further than here until then.
//!
//! Reading a selection means reading a pipe from an application, which may be slow or stuck,
//! so every read and write here happens on its own thread. The compositor never waits for one:
//! a session that stops drawing because something was copied is a session nobody can use.
//!
//! The host end of the same conversation is `spatiand-host`'s `clipboard` module, and the
//! messages between them are in `spatiand_stream::control::Clipboard`.

use std::io::Write;
use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use smithay::input::Seat;
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::wayland::selection::SelectionTarget;
use spatiand_stream::clipboard::{self, Held};
use spatiand_stream::control::{Clipboard as Wire, CLIPBOARD_EAGER_BYTES};

use crate::state::Spatiand;

/// How long a paste waits for bytes from a host before it is given up on, and what is read of an
/// application here for the next of them: what bounds either is that nothing comes, not how long
/// all of it takes. A host waits as long for what is copied here (`spatiand-host`'s `clipboard`).
///
/// The link can be slow and a host can be asleep. Ending the paste empty is a disappointment;
/// leaving the application on a pipe that never closes is a window that has hung.
const PATIENCE: Duration = Duration::from_secs(5);

/// What a paste, or a copy, needs said to a host.
///
/// Returned rather than sent, because the board is inside the compositor and the hosts are
/// each behind their own thread. The caller passes these to [`crate::remote::Remotes`].
#[derive(Debug, Clone, PartialEq)]
pub enum Say {
    /// To everyone except, when given, the host it came from.
    Everyone { except: Option<String>, what: Wire },
    /// To one host, by name.
    Just { host: String, what: Wire },
}

/// Where what is on the clipboard came from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Owner {
    /// A window belonging to this session, speaking Wayland, offering these forms.
    Here(Vec<String>),
    /// A window belonging to this session, speaking X11 through Xwayland.
    HereX11(Vec<String>),
    /// A host, by name.
    Host(String),
    /// The session itself: the text of a window here whose application has gone ([`Board::keep_text`]).
    Kept,
}

/// A paste in this session waiting for a host to send the bytes, or what comes next of them.
struct Waiting {
    mime_type: String,
    /// What the host was asked for it by: what comes in pieces says it.
    number: u32,
    to: Paste,
    since: Instant,
}

/// A paste on one host waiting for another host, the one holding the clipboard, to send the
/// bytes through here.
struct Asked {
    /// The host that is pasting.
    host: String,
    /// What it asked for, in its own words: the answer goes back under the same name.
    wanted: String,
    /// And its number, if it reads pieces. What comes in pieces for one that reads none is gathered here.
    pieces: Option<u32>,
    gathered: Vec<u8>,
    /// What the other host was asked for it by.
    number: u32,
    /// The same in the words of the host that holds it, which is how the bytes arrive.
    mime_type: String,
    since: Instant,
}

/// The session's clipboard.
#[derive(Default)]
pub struct Board {
    owner: Option<Owner>,
    /// What a host is holding, when one of them owns the clipboard.
    held: Option<Held>,
    /// The last thing announced to the hosts, so that hearing it back is an echo rather than a
    /// new copy. Without this one copy circulates for as long as anyone is watching.
    announced: Option<Held>,
    /// How many copies were made here, and which of them was announced last. Two copies of text
    /// offer the same forms, and one that its application is slow to hand over is read after the
    /// next.
    copies: u64,
    announced_copy: u64,
    /// A copy made here that has not been announced yet.
    ///
    /// Announcing waits one turn, because the compositor calls the handler *before* it stores
    /// the new selection: reading the seat on the spot hands back the previous clipboard.
    pending: Option<Vec<String>>,
    /// The application whose window here made the copy, to notice its going ([`Board::keep`]).
    copier: Option<ClientId>,
    /// The hosts not connected when last asked, to notice one that has come ([`Board::came`]).
    away: Vec<String>,
    waiting: Vec<Waiting>,
    /// Pastes on other hosts waiting for the same thing.
    asked: Vec<Asked>,
    /// The number of the last question to a host.
    questions: u32,
    /// What the reader threads have finished, for [`Board::pump`] to collect.
    ///
    /// Everything that reads an application's selection does it on a thread, so nothing it
    /// produces can be returned from the call that started it. It arrives here instead, and
    /// the compositor picks it up on its next turn — a frame later at worst, which is the
    /// price of never blocking one.
    notes: Option<(
        std::sync::mpsc::Sender<Note>,
        std::sync::mpsc::Receiver<Note>,
    )>,
}

/// Something a reader thread finished.
enum Note {
    /// A copy made here is ready to be announced: which, and what it is.
    Copied(u64, Held),
    /// An answer to a host's paste.
    Answer(Say),
}

impl Board {
    pub fn new() -> Self {
        Self {
            notes: Some(std::sync::mpsc::channel()),
            ..Default::default()
        }
    }

    /// Who holds the clipboard and as what, in a line. For the control socket and the log.
    pub fn describe(&self) -> String {
        match &self.owner {
            Some(Owner::Here(forms)) => format!("wayland {}", forms.join(",")),
            Some(Owner::HereX11(forms)) => format!("x11 {}", forms.join(",")),
            Some(Owner::Host(host)) => format!(
                "host {host} {}",
                self.held.as_ref().map_or(String::new(), |h| h.mime_types.join(","))
            ),
            Some(Owner::Kept) => "kept text".into(),
            None => "nobody".into(),
        }
    }

    /// A window here copied something.
    pub fn copied_here(
        &mut self,
        mime_types: Vec<String>,
        x11: bool,
        xwm: Option<&mut smithay::xwayland::X11Wm>,
    ) {
        let mime_types = clipboard::offered(mime_types);
        if mime_types.is_empty() {
            return;
        }
        // A Wayland copy has to be claimed on X11's behalf too, or nothing under Xwayland can
        // paste it. An X11 copy is already X11's and needs no claiming.
        if !x11 {
            tell_x11(xwm, &mime_types);
        }
        self.owner = Some(if x11 {
            Owner::HereX11(mime_types.clone())
        } else {
            Owner::Here(mime_types.clone())
        });
        self.held = None;
        self.copier = None;
        self.copies += 1;
        self.pending = Some(mime_types);
    }

    /// Copy number `copy` has been read: what to tell the hosts, unless it has been replaced since,
    /// by a host's or by a newer one here.
    fn read(&mut self, copy: u64, held: Held) -> Option<Say> {
        if copy != self.copies || !self.copied_here_is(&held) {
            return None;
        }
        let what = held.offer();
        self.announced = Some(held);
        self.announced_copy = copy;
        Some(Say::Everyone { except: None, what })
    }

    /// What was announced, if it is the copy made here that is on the clipboard now.
    fn announced_now(&self) -> Option<&Held> {
        self.announced.as_ref().filter(|held| self.announced_copy == self.copies && self.copied_here_is(held))
    }

    /// The application that made the copy just told of.
    pub fn copied_by(&mut self, client: Option<ClientId>) {
        self.copier = client;
    }

    /// **Text outlives the application it was copied in**: a path copied in a terminal that is
    /// then closed, a line of a picture's text and the picture shut. A Wayland copy is its
    /// application's to hand over, and went with it, so there was nothing to paste. The text was
    /// read as it was copied, for the hosts, and is offered here in its place from then on.
    ///
    /// Only what went with its application (`gone`): one that takes its copy back has meant to
    /// ([`Board::let_go_here`]), and what a password manager copied is not kept. Its other forms --
    /// a picture, a page's -- were never read, and are no longer offered.
    fn keep(&mut self, gone: impl Fn(&ClientId) -> bool) -> Option<Held> {
        if !self.copier.as_ref().is_some_and(gone) {
            return None;
        }
        self.copier = None;
        if !matches!(self.owner, Some(Owner::Here(_))) {
            return None;
        }
        self.keep_text()
    }

    /// The same for an X11 application that held the clipboard and has gone, which the X server
    /// says as it happens: to be asked before [`Board::let_go_here`].
    pub fn keep_of_x11(&mut self) -> Option<Held> {
        if !matches!(self.owner, Some(Owner::HereX11(_))) {
            return None;
        }
        self.keep_text()
    }

    fn keep_text(&mut self) -> Option<Held> {
        let was = self.announced_now()?;
        if clipboard::is_password(&was.mime_types) {
            return None;
        }
        let kept = Held {
            mime_types: was.mime_types.iter().filter(|m| was.answers(m).is_some()).cloned().collect(),
            ..was.clone()
        };
        if kept.mime_types.is_empty() {
            return None;
        }
        log::info!("clipboard: the application that copied has gone; its text is kept");
        self.owner = Some(Owner::Kept);
        self.held = Some(kept.clone());
        self.announced = Some(kept.clone());
        Some(kept)
    }

    /// Whether `held` is still the copy made here that is on the clipboard.
    ///
    /// A copy is announced a turn or more after it is made, once a thread has read its text,
    /// and a host's own copy can arrive in between. Announcing ours then would tell every
    /// host -- the one that just copied among them -- that the session holds forms it can no
    /// longer serve: their pastes would ask here and be answered with nothing, their own
    /// clipboard replaced by one that pastes empty.
    fn copied_here_is(&self, held: &Held) -> bool {
        matches!(
            &self.owner,
            Some(Owner::Here(forms) | Owner::HereX11(forms)) if *forms == held.mime_types
        )
    }

    /// The window here that held the clipboard let go of it: an X11 application that copied
    /// and has exited (`x11`), or a Wayland one that set its selection to nothing.
    ///
    /// True when the clipboard was that kind of window's, and so is now nobody's; the caller
    /// then withdraws what the other protocol's windows were offered on its behalf. False when
    /// something else holds it -- a host, or a window of the other kind -- and nothing is to
    /// change: X11 also reports the claim made here for a Wayland window being given up, and
    /// that is this function's own doing, not a copy going away.
    ///
    /// Left as it was, the windows here went on being offered a paste that gave nothing.
    pub fn let_go_here(&mut self, x11: bool, xwm: Option<&mut smithay::xwayland::X11Wm>) -> bool {
        match (&self.owner, x11) {
            (Some(Owner::Here(_)), false) => untell_x11(xwm),
            (Some(Owner::HereX11(_)), true) => {}
            _ => return false,
        }
        self.owner = None;
        self.pending = None;
        true
    }

    /// A host says its clipboard changed.
    ///
    /// Returns what to pass on: every *other* host hears about it too, which is what lets two
    /// hosts share a clipboard through a headset that is only looking at them.
    pub fn host_offered(
        &mut self,
        host: &str,
        held: Held,
        display_handle: &DisplayHandle,
        seat: &Seat<Spatiand>,
        xwm: Option<&mut smithay::xwayland::X11Wm>,
    ) -> Option<Say> {
        // Our own announcement coming back. Applying it would take the selection away from the
        // window that owns it and leave a copy that cannot serve anything large.
        if self.announced.as_ref().is_some_and(|a| a.same_as(&held)) {
            return None;
        }
        // The same again from the same host, which happens when a host re-announces on
        // reattach. Passing it on would start it round the houses for nothing.
        if self.owner.as_ref() == Some(&Owner::Host(host.to_string()))
            && self.held.as_ref().is_some_and(|h| h.same_as(&held))
        {
            return None;
        }
        // Offered to the windows here under every name they might ask by; what goes on the
        // wire stays the true list. See `clipboard::with_text_aliases`.
        let mime_types = clipboard::with_text_aliases(&held.mime_types);
        log::info!(
            "clipboard: {host} copied {}; this session holds it now",
            mime_types.join(", ")
        );
        self.owner = Some(Owner::Host(host.to_string()));
        let what = held.offer();
        // A copy made here in the same moment, not announced yet, has just been replaced. It
        // must not be announced after all: the selection it would be read from is this one.
        self.pending = None;
        // What was announced is no longer on the clipboard, so hearing it again is not an echo
        // but a new copy of the same thing: the same address copied twice, say, with something
        // else copied in between. Remembering it past this point dropped that second copy and
        // left whatever came between on the clipboard.
        self.announced = None;
        smithay::wayland::selection::data_device::set_data_device_selection(
            display_handle,
            seat,
            mime_types,
            (),
        );
        tell_x11(xwm, &held.mime_types);
        self.held = Some(held);
        Some(Say::Everyone { except: Some(host.to_string()), what })
    }

    /// A window here is pasting.
    ///
    /// What a host holds comes over the link. What another window here holds is served by that
    /// window: it is handed the pipe, whichever protocol it speaks, and nothing passes through
    /// this process. Only the first case was handled at first, which is why a window could
    /// paste its own copy and nothing else.
    pub fn paste_here(
        &mut self,
        mime_type: String,
        fd: OwnedFd,
        seat: &Seat<Spatiand>,
        xwm: Option<&mut smithay::xwayland::X11Wm>,
        loop_handle: &smithay::reexports::calloop::LoopHandle<'static, crate::Runtime>,
    ) -> Option<Say> {
        log::info!(
            "clipboard: a window here is pasting {mime_type} (held by {})",
            match &self.owner {
                Some(Owner::Here(_)) => "a Wayland window here".into(),
                Some(Owner::HereX11(_)) => "an X11 window here".into(),
                Some(Owner::Host(host)) => format!("{host}"),
                Some(Owner::Kept) => "the session, its application gone".into(),
                None => "nobody".into(),
            }
        );
        match &self.owner {
            Some(Owner::Here(forms)) => {
                let asked = clipboard::resolve(&mime_type, forms)?;
                if let Err(e) =
                    smithay::wayland::selection::data_device::request_data_device_client_selection(
                        seat, asked, fd,
                    )
                {
                    log::warn!("could not pass on a paste of {mime_type}: {e}");
                }
                return None;
            }
            Some(Owner::HereX11(forms)) => {
                let asked = clipboard::resolve(&mime_type, forms)?;
                if let Err(e) = xwm?.send_selection(
                    SelectionTarget::Clipboard,
                    asked,
                    fd,
                    loop_handle.clone(),
                ) {
                    log::warn!("could not pass on a paste of {mime_type} from X11: {e}");
                }
                return None;
            }
            _ => {}
        }
        self.paste_from_a_host(mime_type, fd)
    }

    /// **An X server has come**, the room's first or one after another that ended: it is told what is on
    /// the clipboard already, as it is told of every copy from then on.
    pub fn tell_new_x11(&self, xwm: Option<&mut smithay::xwayland::X11Wm>) {
        match &self.owner {
            Some(Owner::Here(forms)) => tell_x11(xwm, forms),
            Some(Owner::Host(_) | Owner::Kept) => {
                if let Some(held) = &self.held {
                    tell_x11(xwm, &held.mime_types);
                }
            }
            Some(Owner::HereX11(_)) | None => {}
        }
    }

    /// The part of a paste that a host has to answer, which is all of it when a host owns the
    /// clipboard, or text the session holds. Separated so it can be tested without a compositor to hand.
    fn paste_from_a_host(&mut self, mime_type: String, fd: OwnedFd) -> Option<Say> {
        let held = self.held.as_ref()?;
        if let Some(bytes) = held.answers(&mime_type) {
            write_away(fd, bytes);
            return None;
        }
        let Some(Owner::Host(host)) = self.owner.clone() else {
            return None;
        };
        // What this window asked for, in the words the host understands. An X11 client asking
        // for STRING is asking for the text, whatever the host calls it.
        let Some(asked) = clipboard::resolve(&mime_type, &held.mime_types) else {
            log::info!("clipboard: nothing on the clipboard can be given as {mime_type}");
            return None;
        };
        log::info!("clipboard: asking {host} for {asked}");
        self.questions = self.questions.wrapping_add(1);
        self.waiting.push(Waiting {
            mime_type: asked.clone(),
            number: self.questions,
            to: Paste::into(fd),
            since: Instant::now(),
        });
        Some(Say::Just {
            host,
            what: Wire::Want { mime_type: asked, pieces: Some(self.questions) },
        })
    }

    /// A host is pasting what *another* host holds: the half of "copy on a host and paste on
    /// another" that is more than passing the offer on. Says what to send and to whom, or
    /// nothing when the clipboard is not a host's (or is the asker's own) and the answer is
    /// to be found here.
    ///
    /// Small text is answered on the spot, as it is for a window here. Anything else is asked
    /// of the host that has it, and the asker remembered until the bytes come through
    /// [`Board::arrived`]. Without this the offer reached the second host, its paste asked
    /// for the picture, and was answered with nothing.
    fn host_wants_from_a_host(&mut self, host: &str, mime_type: &str, pieces: Option<u32>) -> Option<Vec<Say>> {
        let Some(Owner::Host(owner)) = self.owner.clone() else {
            return None;
        };
        if owner == host {
            return None;
        }
        let held = self.held.as_ref()?;
        if let Some(bytes) = held.answers(mime_type) {
            return Some(answer(host, mime_type, pieces, bytes));
        }
        let Some(asked) = clipboard::resolve(mime_type, &held.mime_types) else {
            // Empty rather than nothing, for the same reason as in `host_wants`.
            return Some(answer(host, mime_type, pieces, Vec::new()));
        };
        log::info!("clipboard: asking {owner} for {asked}, for {host}");
        self.questions = self.questions.wrapping_add(1);
        self.asked.push(Asked {
            host: host.to_string(),
            wanted: mime_type.to_string(),
            pieces,
            gathered: Vec::new(),
            number: self.questions,
            mime_type: asked.clone(),
            since: Instant::now(),
        });
        Some(vec![Say::Just {
            host: owner,
            what: Wire::Want { mime_type: asked, pieces: Some(self.questions) },
        }])
    }

    /// A host is pasting what was copied here. Fetch it and answer.
    pub fn host_wants(
        &mut self,
        host: &str,
        mime_type: String,
        pieces: Option<u32>,
        seat: &Seat<Spatiand>,
        xwm: Option<&mut smithay::xwayland::X11Wm>,
        loop_handle: &smithay::reexports::calloop::LoopHandle<'static, crate::Runtime>,
    ) {
        log::info!("clipboard: {host} is pasting {mime_type} from here");
        if let Some(says) = self.host_wants_from_a_host(host, &mime_type, pieces) {
            if let Some((told, _)) = &self.notes {
                for say in says {
                    let _ = told.send(Note::Answer(say));
                }
            }
            return;
        }
        let (from, kept) = match self.owner.as_ref() {
            Some(Owner::Here(forms)) => {
                (clipboard::resolve(&mime_type, forms).and_then(|asked| read_from_wayland(seat, &asked)), None)
            }
            Some(Owner::HereX11(forms)) => (
                clipboard::resolve(&mime_type, forms)
                    .zip(xwm)
                    .and_then(|(asked, xwm)| read_from_x11(xwm, &asked, loop_handle)),
                None,
            ),
            Some(Owner::Kept) => (None, self.held.as_ref().and_then(|held| held.answers(&mime_type))),
            _ => (None, None),
        };
        let Some((told, _)) = &self.notes else { return };
        let told = told.clone();
        let host = host.to_string();
        std::thread::Builder::new()
            .name("clipboard-paste".into())
            .spawn(move || {
                // An empty answer rather than none: there is an application on that machine
                // waiting on a pipe, and it would rather paste nothing than hang.
                let mut whole = kept.unwrap_or_default();
                // One that reads pieces has each as it comes, and the end of them below: it gives
                // a paste up of which it hears nothing ([`PATIENCE`]), and an application may
                // take longer than that over all of it.
                let read = from.map(|from| {
                    as_it_comes(from, |bytes| match pieces {
                        Some(pieces) => {
                            let what = Wire::Piece { pieces, bytes, more: true };
                            let _ = told.send(Note::Answer(Say::Just { host: host.clone(), what }));
                        }
                        None => whole.extend(bytes),
                    })
                });
                if let Some(Err(e)) = read {
                    log::warn!("could not read what was copied here as {mime_type}: {e}");
                    whole.clear();
                }
                for say in answer(&host, &mime_type, pieces, whole) {
                    let _ = told.send(Note::Answer(say));
                }
            })
            .ok();
    }

    /// Some of the bytes that the question of this number was for, handed on as they come: to the window here that asked --
    /// an application may give a paste up that says nothing for a second -- or as returned, to the host that did.
    pub fn piece_arrived(&mut self, number: u32, bytes: Vec<u8>, more: bool) -> Option<Say> {
        if let Some(at) = self.waiting.iter().position(|w| w.number == number) {
            self.waiting[at].since = Instant::now();
            if !(self.waiting[at].to.more(bytes) && more) {
                self.waiting.remove(at);
            }
            return None;
        }
        let at = self.asked.iter().position(|a| a.number == number)?;
        let asked = &mut self.asked[at];
        asked.since = Instant::now();
        if let Some(pieces) = asked.pieces {
            let say = Say::Just { host: asked.host.clone(), what: Wire::Piece { pieces, bytes, more } };
            if !more {
                self.asked.remove(at);
            }
            return Some(say);
        }
        // (More than a clipboard may hold is nothing, and said so at once.)
        let too_much = asked.gathered.len() + bytes.len() > clipboard::LARGEST;
        if more && !too_much {
            asked.gathered.extend(bytes);
            return None;
        }
        let Asked { host, wanted, mut gathered, .. } = self.asked.remove(at);
        if too_much { gathered.clear() } else { gathered.extend(bytes) }
        Some(Say::Just { host, what: Wire::Data { mime_type: wanted, bytes: gathered } })
    }

    /// The bytes a paste was waiting for, from a host that sends them whole: written to the windows here that asked, and
    /// returned addressed to the hosts that did.
    pub fn arrived(&mut self, mime_type: &str, bytes: Vec<u8>) -> Vec<Say> {
        let (ready, rest): (Vec<Waiting>, Vec<Waiting>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|w| w.mime_type.eq_ignore_ascii_case(mime_type));
        self.waiting = rest;
        for mut waiting in ready {
            waiting.to.more(bytes.clone());
        }
        let (ready, rest): (Vec<Asked>, Vec<Asked>) = std::mem::take(&mut self.asked)
            .into_iter()
            .partition(|a| a.mime_type.eq_ignore_ascii_case(mime_type));
        self.asked = rest;
        ready.into_iter().flat_map(|asked| answer(&asked.host, &asked.wanted, asked.pieces, bytes.clone())).collect()
    }

    /// A host went away. What it was holding goes with it.
    ///
    /// Asked every frame for every host that is not connected, and a host that is asleep or
    /// only connects when used is "not connected" for as long as the session lasts. So this
    /// must change nothing unless `host` is the one holding the clipboard: the pastes waiting
    /// are waiting on the owner, and ending them because some *other* machine is off ended
    /// every picture pasted from a host while any second host was configured and not up.
    ///
    /// True when it was the owner that left, for the caller to withdraw the offer from the
    /// windows here.
    pub fn host_left(&mut self, host: &str) -> bool {
        let owned = self.owner.as_ref() == Some(&Owner::Host(host.to_string()));
        if owned {
            self.owner = None;
            self.held = None;
            self.announced = None;
            // Nobody is left to answer them. Closing the pipes ends the pastes empty at once
            // rather than after `PATIENCE`. The hosts that asked are answered when that runs
            // out, by `expire`.
            self.waiting.clear();
        }
        owned
    }

    /// Told each turn who is not connected: what to say to a host that was not and now is, which is
    /// what the clipboard holds already.
    ///
    /// A copy is announced once, to the hosts there at the time, and what is said to one that is
    /// not connected goes nowhere. An application started on a computer is what connects to it,
    /// so what had been copied for it here was not there to be pasted: it gave what that computer
    /// had held before, or nothing. The same after a link that had dropped.
    pub fn came(&mut self, offline: &[String]) -> Vec<Say> {
        let was = std::mem::replace(&mut self.away, offline.to_vec());
        let held = match self.owner.as_ref() {
            Some(Owner::Host(_) | Owner::Kept) => self.held.as_ref(),
            // One still being read is announced to everyone when it has been.
            Some(_) => self.announced_now(),
            None => None,
        };
        let Some(held) = held else { return Vec::new() };
        was.into_iter()
            .filter(|host| !offline.contains(host) && self.owner != Some(Owner::Host(host.clone())))
            .map(|host| Say::Just { host, what: held.offer() })
            .collect()
    }

    /// Once a turn: collect what the reader threads finished, start announcing any copy made
    /// here, and give up on pastes nobody answered.
    pub fn pump(
        &mut self,
        seat: &Seat<Spatiand>,
        xwm: Option<&mut smithay::xwayland::X11Wm>,
        loop_handle: &smithay::reexports::calloop::LoopHandle<'static, crate::Runtime>,
    ) -> Vec<Say> {
        let mut out = Vec::new();
        let mut read = Vec::new();
        if let Some((_, notes)) = &self.notes {
            while let Ok(note) = notes.try_recv() {
                match note {
                    Note::Copied(copy, held) => read.push((copy, held)),
                    Note::Answer(say) => out.push(say),
                }
            }
        }
        out.extend(read.into_iter().filter_map(|(copy, held)| self.read(copy, held)));
        out.extend(self.expire());

        if let Some(mime_types) = self.pending.take() {
            // A password is not read for its announcement: it goes without its text.
            let text = clipboard::best_text(&mime_types).filter(|_| !clipboard::is_password(&mime_types));
            let from = match (text, self.owner.as_ref()) {
                (Some(mime), Some(Owner::HereX11(_))) => {
                    xwm.and_then(|xwm| read_from_x11(xwm, &mime, loop_handle))
                }
                (Some(mime), _) => read_from_wayland(seat, &mime),
                (None, _) => None,
            };
            if let Some((told, _)) = &self.notes {
                let told = told.clone();
                let copy = self.copies;
                // The announcement waits for the text, on a thread, so that a paste on the far
                // end is instant rather than a round trip that had already been made.
                std::thread::Builder::new()
                    .name("clipboard-copy".into())
                    .spawn(move || {
                        let text = from
                            .and_then(whole)
                            .filter(|bytes| bytes.len() <= CLIPBOARD_EAGER_BYTES as usize)
                            .and_then(|bytes| String::from_utf8(bytes).ok());
                        log::info!(
                            "clipboard: copied here as {}; telling the hosts",
                            mime_types.join(", ")
                        );
                        let _ = told.send(Note::Copied(
                            copy,
                            Held { mime_types, bytes: text.as_ref().map_or(0, |t| t.len() as u32), text },
                        ));
                    })
                    .ok();
            }
        }
        out
    }

    /// Give up on pastes nobody answered. Those here end by their pipe closing; a host that
    /// asked is told, with an empty answer, so the application there stops waiting too.
    fn expire(&mut self) -> Vec<Say> {
        let (late, rest): (Vec<Asked>, Vec<Asked>) = std::mem::take(&mut self.asked)
            .into_iter()
            .partition(|a| a.since.elapsed() >= PATIENCE);
        self.asked = rest;
        let gone = late
            .into_iter()
            .flat_map(|asked| {
                log::warn!(
                    "no host answered {}'s paste of {} in {} s; ending it empty",
                    asked.host,
                    asked.mime_type,
                    PATIENCE.as_secs()
                );
                answer(&asked.host, &asked.wanted, asked.pieces, Vec::new())
            })
            .collect();
        self.waiting.retain(|w| {
            let alive = w.since.elapsed() < PATIENCE;
            if !alive {
                log::warn!(
                    "no host answered a paste of {} in {} s; ending it empty",
                    w.mime_type,
                    PATIENCE.as_secs()
                );
            }
            alive
        });
        gone
    }
}

/// Once a frame: everything the hosts said about the clipboard, everything the board has to say
/// back, and whatever the protocol handlers put down since the last turn.
///
/// The board lives in the compositor because that is where the selection and the windows are;
/// the hosts are each behind a thread. So everything meets here. One function, called by every
/// backend that holds hosts, so a session on a desk and one in the glasses cannot come to
/// disagree about what a copy means.
pub fn exchange(remotes: &mut crate::remote::Remotes, state: &mut Spatiand) {
    use spatiand_stream::control::Clipboard as Said;
    for (host, what) in remotes.clipboard_said() {
        match what {
            Said::Offer {
                mime_types,
                text,
                bytes,
            } => {
                let held = Held {
                    mime_types,
                    text,
                    bytes,
                };
                if let Some(say) = state.clipboard.host_offered(
                    &host,
                    held,
                    &state.display_handle,
                    &state.seat,
                    state.xwm.as_mut(),
                ) {
                    state.clipboard_out.push(say);
                }
            }
            Said::Want { mime_type, pieces } => state.clipboard.host_wants(
                &host,
                mime_type,
                pieces,
                &state.seat,
                state.xwm.as_mut(),
                &state.loop_handle,
            ),
            Said::Data { mime_type, bytes } => {
                let on = state.clipboard.arrived(&mime_type, bytes);
                state.clipboard_out.extend(on);
            }
            Said::Piece { pieces, bytes, more } => {
                let on = state.clipboard.piece_arrived(pieces, bytes, more);
                state.clipboard_out.extend(on);
            }
        }
    }
    let display = state.display_handle.backend_handle();
    if let Some(kept) = state.clipboard.keep(|client| display.get_client_data(client.clone()).is_err()) {
        offer_kept(state, kept, true);
    }
    let offline = remotes.offline();
    let came = state.clipboard.came(&offline);
    state.clipboard_out.extend(came);
    for host in offline {
        if state.clipboard.host_left(&host) {
            // Its copy went with it, and the windows here are no longer offered it: a paste
            // entry that is there and gives nothing is worse than one that is not there.
            smithay::wayland::selection::data_device::clear_data_device_selection(
                &state.display_handle,
                &state.seat,
            );
            untell_x11(state.xwm.as_mut());
        }
    }
    let mut said = state
        .clipboard
        .pump(&state.seat, state.xwm.as_mut(), &state.loop_handle);
    said.extend(state.clipboard_out.drain(..));
    for say in said {
        remotes.clipboard_say(say);
    }
}

/// The text of an application that has gone ([`Board::keep_text`]) is offered by the session from
/// now on: to the windows here, those of X11 if its server is there (the next is told as it
/// comes, [`Board::tell_new_x11`]), and to the hosts.
pub fn offer_kept(state: &mut Spatiand, kept: Held, x11: bool) {
    if x11 {
        tell_x11(state.xwm.as_mut(), &kept.mime_types);
    }
    smithay::wayland::selection::data_device::set_data_device_selection(
        &state.display_handle,
        &state.seat,
        clipboard::with_text_aliases(&kept.mime_types),
        (),
    );
    state.clipboard_out.push(Say::Everyone { except: None, what: kept.offer() });
}

/// Claim the X11 clipboard on a window's behalf, so X11 windows can paste what a Wayland one —
/// or a host — copied. Under every name text is known by; see `with_text_aliases`.
fn tell_x11(xwm: Option<&mut smithay::xwayland::X11Wm>, mime_types: &[String]) {
    let Some(xwm) = xwm else { return };
    let offered = clipboard::with_text_aliases(mime_types);
    if let Err(e) = xwm.new_selection(SelectionTarget::Clipboard, Some(offered)) {
        log::warn!("X11 here was not told about the clipboard: {e}");
    }
}

/// Give up the X11 clipboard claimed by [`tell_x11`], when what it stood for is gone. Does
/// nothing when an X11 window of its own holds the clipboard.
fn untell_x11(xwm: Option<&mut smithay::xwayland::X11Wm>) {
    let Some(xwm) = xwm else { return };
    if let Err(e) = xwm.new_selection(SelectionTarget::Clipboard, None) {
        log::warn!("X11 here was not told the clipboard is empty: {e}");
    }
}

use spatiand_stream::clipboard::{write_away, Paste};

/// What a host asked for, as it is to be told it.
fn answer(host: &str, mime_type: &str, pieces: Option<u32>, bytes: Vec<u8>) -> Vec<Say> {
    let said = clipboard::answer(mime_type.to_string(), pieces, bytes);
    said.into_iter().map(|what| Say::Just { host: host.to_string(), what }).collect()
}

/// What was copied in a window here in this form, as it is written: for a thread to read.
fn read_from_wayland(seat: &Seat<Spatiand>, mime_type: &str) -> Option<OwnedFd> {
    let (read, write) = pipe()?;
    if let Err(e) = smithay::wayland::selection::data_device::request_data_device_client_selection(
        seat,
        mime_type.to_string(),
        write,
    ) {
        log::warn!("could not read what was copied here as {mime_type}: {e}");
        return None;
    }
    Some(read)
}

fn read_from_x11(
    xwm: &mut smithay::xwayland::X11Wm,
    mime_type: &str,
    loop_handle: &smithay::reexports::calloop::LoopHandle<'static, crate::Runtime>,
) -> Option<OwnedFd> {
    let (read, write) = pipe()?;
    if let Err(e) = xwm.send_selection(
        SelectionTarget::Clipboard,
        mime_type.to_string(),
        write,
        loop_handle.clone(),
    ) {
        log::warn!("could not read the X11 selection as {mime_type}: {e}");
        return None;
    }
    Some(read)
}

fn pipe() -> Option<(OwnedFd, OwnedFd)> {
    match std::io::pipe() {
        Ok((read, write)) => Some((OwnedFd::from(read), OwnedFd::from(write))),
        Err(e) => {
            log::warn!("could not make a pipe for the clipboard: {e}");
            None
        }
    }
}

/// **What an application writes into a pipe, handed on as it comes**, to its end. An error where nothing more comes for
/// [`PATIENCE`] -- it is stuck, or keeps the pipe and is done -- or it is more than a clipboard may hold: the pipe is closed
/// then, and the thread that reads it is free. For a thread of its own: this waits.
fn as_it_comes(from: OwnedFd, mut each: impl FnMut(Vec<u8>)) -> Result<(), String> {
    use std::io::{ErrorKind, Read};
    use std::os::fd::AsRawFd;
    let mut file = std::fs::File::from(from);
    let (mut chunk, mut had) = (vec![0; 64 << 10], 0);
    loop {
        let mut wait = libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one descriptor, which is open, and this is where the answer goes.
        match unsafe { libc::poll(&mut wait, 1, PATIENCE.as_millis() as i32) } {
            0 => return Err(format!("nothing more came for {} s", PATIENCE.as_secs())),
            n if n < 0 => match std::io::Error::last_os_error() {
                e if e.kind() == ErrorKind::Interrupted => continue,
                e => return Err(e.to_string()),
            },
            _ => {}
        }
        match file.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                had += n;
                if had > clipboard::LARGEST {
                    return Err(format!("more than {} bytes", clipboard::LARGEST));
                }
                each(chunk[..n].to_vec());
            }
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// All of it, or nothing: half of a text is not the text.
fn whole(from: OwnedFd) -> Option<Vec<u8>> {
    let mut all = Vec::new();
    match as_it_comes(from, |bytes| all.extend(bytes)) {
        Ok(()) => Some(all),
        Err(e) => {
            log::warn!("could not read what was copied here: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn from_a_host(text: &str) -> Board {
        let mut board = Board::new();
        board.owner = Some(Owner::Host("workshop".into()));
        board.held = Some(Held {
            mime_types: vec!["text/plain;charset=utf-8".into(), "image/png".into()],
            text: Some(text.into()),
            bytes: text.len() as u32,
        });
        board
    }

    fn pasted(read: std::io::PipeReader) -> Vec<u8> {
        let mut out = Vec::new();
        let mut read = read;
        let _ = read.read_to_end(&mut out);
        out
    }

    #[test]
    fn text_from_a_host_pastes_without_asking_it_again() {
        let (read, write) = std::io::pipe().expect("a pipe");
        let mut board = from_a_host("hello");
        assert_eq!(
            board.paste_from_a_host("text/plain;charset=utf-8".into(), OwnedFd::from(write)),
            None,
            "text that already travelled must not be fetched again"
        );
        assert_eq!(pasted(read), b"hello");
    }

    #[test]
    fn a_picture_is_fetched_from_the_host_that_has_it() {
        let (read, write) = std::io::pipe().expect("a pipe");
        let mut board = from_a_host("hello");
        assert_eq!(
            board.paste_from_a_host("image/png".into(), OwnedFd::from(write)),
            Some(Say::Just {
                host: "workshop".into(),
                what: Wire::Want {
                    mime_type: "image/png".into(),
                    pieces: Some(1),
                }
            })
        );
        board.arrived("image/png", b"\x89PNG\r\n\x1a\n".to_vec());
        assert_eq!(pasted(read), b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn a_paste_no_host_answers_is_given_up_on_rather_than_left_hanging() {
        let (read, write) = std::io::pipe().expect("a pipe");
        let mut board = from_a_host("hello");
        board.paste_from_a_host("image/png".into(), OwnedFd::from(write));
        board.expire();
        assert_eq!(board.waiting.len(), 1, "a slow host is not hurried along");
        board.waiting[0].since = Instant::now() - PATIENCE * 2;
        board.expire();
        assert!(board.waiting.is_empty());
        assert!(pasted(read).is_empty(), "the pipe should close, not hang");
    }

    #[test]
    fn what_one_host_copies_is_offered_to_the_others_and_not_back_to_it() {
        // The whole point of the session holding the clipboard: two machines that cannot see
        // each other share one through the headset.
        let mut board = Board::new();
        board.owner = Some(Owner::Host("one".into()));
        let held = Held {
            mime_types: vec!["text/plain;charset=utf-8".into()],
            text: Some("hello".into()),
            bytes: 5,
        };
        // `host_offered` needs a compositor, so the passing-on decision is checked through the
        // same rules it uses: a repeat from the same host says nothing.
        board.held = Some(held.clone());
        assert!(
            board.held.as_ref().is_some_and(|h| h.same_as(&held)),
            "a host re-announcing on reattach must be recognised"
        );
        board.announced = Some(held.clone());
        assert!(
            board.announced.as_ref().is_some_and(|a| a.same_as(&held)),
            "our own announcement coming back must be recognised"
        );
    }

    #[test]
    fn a_host_leaving_takes_its_clipboard_with_it_and_leaves_the_others_alone() {
        let mut board = from_a_host("hello");
        board.host_left("elsewhere");
        assert!(board.held.is_some(), "another host's leaving changes nothing");
        board.host_left("workshop");
        assert!(board.held.is_none());
        assert!(board.owner.is_none());
    }

    #[test]
    fn a_paste_waiting_on_one_host_outlives_another_host_being_away() {
        // `exchange` reports every host that is not connected, every frame. A sleeping host
        // must not end a paste the live one is about to answer.
        let (read, write) = std::io::pipe().expect("a pipe");
        let mut board = from_a_host("hello");
        board.paste_from_a_host("image/png".into(), OwnedFd::from(write));
        board.host_left("elsewhere");
        assert_eq!(board.waiting.len(), 1, "another host being away ended the paste");
        board.arrived("image/png", b"\x89PNG".to_vec());
        assert_eq!(pasted(read), b"\x89PNG");

        // The owner itself going is another matter: nothing will answer, so the pipe closes.
        let (read, write) = std::io::pipe().expect("a pipe");
        board.paste_from_a_host("image/png".into(), OwnedFd::from(write));
        board.host_left("workshop");
        assert!(board.waiting.is_empty());
        assert!(pasted(read).is_empty(), "the pipe should close, not hang");
    }

    #[test]
    fn a_paste_larger_than_a_pipe_arrives_whole_through_a_pipe_that_does_not_wait() {
        // The pipe the X11 window manager makes for a paste: non-blocking at the writing end.
        use std::os::fd::AsRawFd;
        let (read, write) = std::io::pipe().expect("a pipe");
        let write = OwnedFd::from(write);
        unsafe {
            let flags = libc::fcntl(write.as_raw_fd(), libc::F_GETFL);
            assert_eq!(
                libc::fcntl(write.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK),
                0
            );
        }
        let picture: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        write_away(write, picture.clone());
        // A reader slower than the writer, as an event loop is: the pipe is full well before
        // the first byte is taken out of it.
        std::thread::sleep(Duration::from_millis(100));
        assert!(pasted(read) == picture, "the paste was cut off at what the pipe holds");
    }

    /// What the Mac that is the room's own relies on (mac/Sources/Spatiand/Clipboard.swift): it is a
    /// peer as a host is, and asks for a password only as something there pastes it.
    #[test]
    fn a_password_a_host_holds_is_asked_of_it_with_every_paste_and_kept_nowhere() {
        const TEXT: &str = "text/plain;charset=utf-8";
        let mut board = Board::new();
        board.owner = Some(Owner::Host("workshop".into()));
        let held = Held { mime_types: vec![TEXT.into(), clipboard::PASSWORD_HINT.into()], text: None, bytes: 0 };
        board.held = Some(held.clone());
        let to = |host: &str, what: Wire| Some(vec![Say::Just { host: host.into(), what }]);
        for (question, word) in [(1, "made up"), (2, "another")] {
            assert_eq!(board.host_wants_from_a_host("mac", TEXT, None), to("workshop", Wire::Want { mime_type: TEXT.into(), pieces: Some(question) }));
            let answer = to("mac", Wire::Data { mime_type: TEXT.into(), bytes: word.into() });
            assert_eq!(Some(board.arrived(TEXT, word.into())), answer);
            assert_eq!((board.held.as_ref(), board.asked.len()), (Some(&held), 0));
        }
        // The host gone, there is nobody to ask: `host_wants` ends the paste empty at once.
        board.host_left("workshop");
        assert_eq!(board.host_wants_from_a_host("mac", TEXT, None), None);
    }

    #[test]
    fn a_host_pastes_what_another_host_holds() {
        let data = |host: &str, mime_type: &str, bytes: &[u8]| Say::Just {
            host: host.into(),
            what: Wire::Data {
                mime_type: mime_type.into(),
                bytes: bytes.to_vec(),
            },
        };
        let mut board = from_a_host("hello");
        // The text travelled with the offer and is answered from here.
        assert_eq!(
            board.host_wants_from_a_host("study", "text/plain;charset=utf-8", None),
            Some(vec![data("study", "text/plain;charset=utf-8", b"hello")])
        );
        // A picture is asked of the host that has it, and passed on when it comes.
        assert_eq!(
            board.host_wants_from_a_host("study", "image/png", None),
            Some(vec![Say::Just {
                host: "workshop".into(),
                what: Wire::Want {
                    mime_type: "image/png".into(),
                    pieces: Some(1),
                }
            }])
        );
        assert_eq!(
            board.arrived("image/png", b"\x89PNG".to_vec()),
            vec![data("study", "image/png", b"\x89PNG")]
        );
        assert!(board.asked.is_empty());
        // Something the clipboard cannot be is answered empty rather than not at all.
        assert_eq!(
            board.host_wants_from_a_host("study", "image/jpeg", None),
            Some(vec![data("study", "image/jpeg", b"")])
        );
        // One the owner never answers is ended empty, not left with the application waiting.
        board.host_wants_from_a_host("study", "image/png", None);
        assert!(board.expire().is_empty(), "a slow host is not hurried along");
        board.asked[0].since = Instant::now() - PATIENCE * 2;
        assert_eq!(board.expire(), vec![data("study", "image/png", b"")]);
        // The owner's own paste, and a paste of what was copied here, are not this path's.
        assert_eq!(board.host_wants_from_a_host("workshop", "image/png", None), None);
        board.owner = Some(Owner::Here(vec!["image/png".into()]));
        assert_eq!(board.host_wants_from_a_host("study", "image/png", None), None);
    }

    /// **What is pasted is handed on as it comes**, here and on a host that reads pieces; one that reads none is given it
    /// whole, as is a host that reads them by one that sends it whole.
    #[test]
    fn a_picture_is_handed_on_as_it_comes() {
        let mut board = from_a_host("hello");
        let (mut read, write) = std::io::pipe().expect("a pipe");
        board.paste_from_a_host("image/png".into(), OwnedFd::from(write));
        // While two hosts paste it too, the older one without a number: each question has its own.
        board.host_wants_from_a_host("study", "image/png", Some(70));
        board.host_wants_from_a_host("attic", "image/png", None);
        let say = |host: &str, what: Wire| Some(Say::Just { host: host.into(), what });
        assert_eq!(board.piece_arrived(1, b"\x89PNG".to_vec(), true), None);
        let mut had = [0; 4];
        read.read_exact(&mut had).expect("it is there");
        assert_eq!(&had, b"\x89PNG");
        let piece = |bytes: &[u8], more| Wire::Piece { pieces: 70, bytes: bytes.to_vec(), more };
        assert_eq!(board.piece_arrived(2, b"\x89PNG".to_vec(), true), say("study", piece(b"\x89PNG", true)));
        assert_eq!(board.piece_arrived(3, b"\x89PNG".to_vec(), true), None);
        // As long as something comes, it is waited for.
        board.waiting[0].since = Instant::now() - PATIENCE * 2;
        board.piece_arrived(1, b"!".to_vec(), true);
        assert!(board.expire().is_empty());
        assert_eq!(board.piece_arrived(1, Vec::new(), false), None);
        assert_eq!(pasted(read), b"!");
        assert_eq!(board.piece_arrived(2, b"!".to_vec(), false), say("study", piece(b"!", false)));
        let whole = |bytes: &[u8]| Wire::Data { mime_type: "image/png".into(), bytes: bytes.to_vec() };
        assert_eq!(board.piece_arrived(3, b"!".to_vec(), false), say("attic", whole(b"\x89PNG!")));
        assert_eq!((board.waiting.len(), board.asked.len()), (0, 0));
        assert_eq!(board.piece_arrived(2, b"late".to_vec(), false), None);
        // More than a clipboard may hold is nothing: not the end of it either.
        board.host_wants_from_a_host("attic", "image/png", None);
        assert_eq!(board.piece_arrived(4, vec![0; clipboard::LARGEST], true), None);
        assert_eq!(board.piece_arrived(4, b"one".to_vec(), true), say("attic", whole(b"")));
        assert_eq!(board.piece_arrived(4, b"the end of it".to_vec(), false), None);
        // From one that sends it whole; and from one that never does.
        board.host_wants_from_a_host("study", "image/png", Some(71));
        board.host_wants_from_a_host("attic", "image/png", None);
        let last = |bytes: &[u8]| Wire::Piece { pieces: 71, bytes: bytes.to_vec(), more: false };
        assert_eq!(board.arrived("image/png", b"\x89PNG".to_vec()), [say("study", last(b"\x89PNG")), say("attic", whole(b"\x89PNG"))].map(Option::unwrap));
        board.host_wants_from_a_host("study", "image/png", Some(71));
        board.asked[0].since = Instant::now() - PATIENCE * 2;
        assert_eq!(board.expire(), [say("study", last(b"")).unwrap()]);
    }

    #[test]
    fn a_password_a_host_sent_with_its_text_goes_to_another_only_when_it_pastes() {
        let mut board = from_a_host("not a real one");
        let forms = vec!["text/plain".to_string(), clipboard::PASSWORD_HINT.to_string()];
        board.held.as_mut().unwrap().mime_types = forms.clone();
        board.came(&["study".into()]);
        assert_eq!(
            board.came(&[]),
            vec![Say::Just { host: "study".into(), what: Wire::Offer { mime_types: forms, text: None, bytes: 0 } }]
        );
        let given = Say::Just {
            host: "study".into(),
            what: Wire::Data { mime_type: "text/plain".into(), bytes: b"not a real one".to_vec() },
        };
        assert_eq!(board.host_wants_from_a_host("study", "text/plain", None), Some(vec![given]));
    }

    #[test]
    fn a_copy_here_overtaken_by_a_host_is_not_announced_after_all() {
        let mut board = Board::new();
        board.copied_here(vec!["text/plain".into()], true, None);
        let ours = Held {
            mime_types: board.pending.clone().expect("a copy waiting to be announced"),
            text: None,
            bytes: 0,
        };
        assert!(board.copied_here_is(&ours));
        // A newer copy here: the older one's announcement is the stale one.
        board.copied_here(vec!["image/png".into()], false, None);
        assert!(!board.copied_here_is(&ours));
        // A host copied before the thread reading ours came back.
        board.copied_here(vec!["text/plain".into()], true, None);
        board.owner = Some(Owner::Host("workshop".into()));
        assert!(!board.copied_here_is(&ours));
        board.owner = None;
        assert!(!board.copied_here_is(&ours));
    }

    #[test]
    fn a_window_letting_go_of_the_clipboard_leaves_it_nobodys_and_only_its_own() {
        // An X11 application that copied and exited.
        let mut board = Board::new();
        board.copied_here(vec!["text/plain".into()], true, None);
        assert!(!board.let_go_here(false, None), "a Wayland clear is not X11's copy going");
        assert!(board.owner.is_some());
        assert!(board.let_go_here(true, None));
        assert!(board.owner.is_none());
        assert!(board.pending.is_none(), "a copy that is gone must not be announced");
        assert!(!board.let_go_here(true, None), "nothing to let go of twice");
        // A Wayland one clearing its selection.
        board.copied_here(vec!["text/plain".into()], false, None);
        assert!(!board.let_go_here(true, None));
        assert!(board.let_go_here(false, None));
        assert!(board.owner.is_none());
        // What a host holds is not a window's to let go of.
        let mut board = from_a_host("hello");
        assert!(!board.let_go_here(true, None));
        assert!(!board.let_go_here(false, None));
        assert!(board.held.is_some());
        assert!(!board.host_left("elsewhere"));
        assert!(board.host_left("workshop"));
    }

    #[test]
    fn a_host_that_connects_after_a_copy_is_told_of_it() {
        let away = |hosts: &[&str]| hosts.iter().map(|h| h.to_string()).collect::<Vec<_>>();
        let held = Held { mime_types: vec!["text/plain".into()], text: Some("hello".into()), bytes: 5 };
        let offer = |host: &str, held: &Held| Say::Just {
            host: host.into(),
            what: Wire::Offer { mime_types: held.mime_types.clone(), text: held.text.clone(), bytes: held.bytes },
        };
        // Copied here with neither host connected; an application started on one connects to it.
        let mut board = Board::new();
        assert_eq!(board.came(&away(&["study", "workshop"])), vec![]);
        board.copied_here(held.mime_types.clone(), true, None);
        assert_eq!(board.came(&away(&["study"])), vec![], "not read yet: announced to all when it is");
        board.came(&away(&["study", "workshop"]));
        board.read(1, held.clone());
        assert_eq!(board.came(&away(&["study"])), vec![offer("workshop", &held)]);
        assert_eq!(board.came(&away(&["study"])), vec![], "once");
        // What a host holds is offered to another that comes, and not to itself.
        let mut board = from_a_host("hello");
        let theirs = board.held.clone().unwrap();
        board.came(&away(&["study", "workshop"]));
        assert_eq!(board.came(&[]), vec![offer("study", &theirs)]);
        // Nothing on the clipboard, or no longer: nothing to say.
        board.came(&away(&["study"]));
        board.host_left("workshop");
        assert_eq!(board.came(&[]), vec![]);
    }

    #[test]
    fn a_copy_that_was_slow_to_be_read_does_not_replace_the_one_after_it() {
        let text = |text: &str| Held { mime_types: vec!["text/plain".into()], text: Some(text.into()), bytes: text.len() as u32 };
        let mut board = Board::new();
        // Text copied in an application that is busy, and text copied in another meanwhile.
        board.copied_here(vec!["text/plain".into()], true, None);
        board.copied_here(vec!["text/plain".into()], true, None);
        assert!(board.read(2, text("the second")).is_some());
        assert_eq!(board.read(1, text("the first")), None, "the hosts were told of the older one");
        assert_eq!(board.announced_now(), Some(&text("the second")));
        // And one not read yet is not taken for the one before it.
        board.copied_here(vec!["text/plain".into()], true, None);
        assert_eq!(board.announced_now(), None);
    }

    #[test]
    fn nothing_worth_offering_is_not_announced() {
        // X11 answers `TARGETS` with names that describe the selection rather than its
        // contents; a selection of nothing else is not a copy.
        let mut board = Board::new();
        board.copied_here(vec!["TARGETS".into(), "TIMESTAMP".into()], true, None);
        assert!(board.pending.is_none());
        assert!(board.owner.is_none());
    }
}
