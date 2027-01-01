//! What is on the clipboard, and the rules both ends follow about it.
//!
//! **The session holds the clipboard for everything it can see.** Copy in an application on a
//! host and it can be pasted on the headset; copy on the headset and it can be pasted on any
//! host; copy on one host and it can be pasted on another, because the session sits between
//! them. Nobody has to think about which machine a window belongs to, which is the whole point
//! of the exercise.
//!
//! What travels is deliberately not the data. A copy announces **what forms it is available
//! in** and how big it is, and the bytes are fetched only when somebody actually pastes. A
//! copied screenshot would otherwise cost as much as a second of video, every time, for a
//! paste that usually never comes. The one exception is small text, which is carried with the
//! announcement so that the overwhelmingly common paste is instant -- except a password's, which a
//! password manager marks ([`PASSWORD_HINT`]): it is announced as any other copy, and its text is
//! asked for by a paste as a picture is (the owner, 2026-12-28: "announce such copy").
//!
//! None of this touches a compositor, which is why it is all tested here rather than on a
//! headset: the two ends differ in where a selection comes from, not in what is decided about
//! it.

use std::io::Read;
use std::os::fd::OwnedFd;

use crate::control::Clipboard;

/// The most any single form of a clipboard is allowed to be, in bytes.
///
/// A clipboard is a convenience, not a file transfer. Something the size of a video is either
/// a mistake or an application publishing its entire document as a paste format, and either
/// way sending it across a link that also carries the pictures is worse than not.
pub const LARGEST: usize = 32 << 20;

/// The forms of plain text, best first.
///
/// `text/plain;charset=utf-8` is what Wayland applications agree on. `UTF8_STRING` is X11's
/// name for the same thing and arrives through Xwayland. `text/plain` alone is ambiguous
/// about encoding, so it is the last resort rather than the first.
pub const TEXT_FORMS: [&str; 4] = [
    "text/plain;charset=utf-8",
    "text/plain;charset=UTF-8",
    "UTF8_STRING",
    "text/plain",
];

/// The best form of plain text on offer, if any.
pub fn best_text(mime_types: &[String]) -> Option<String> {
    TEXT_FORMS
        .iter()
        .find_map(|form| {
            mime_types
                .iter()
                .find(|m| m.eq_ignore_ascii_case(form))
                .cloned()
        })
        // A form this end has never heard of is still text if it says so. HTML, CSV and
        // `text/uri-list` all paste as text into something that asks for text.
        .or_else(|| mime_types.iter().find(|m| is_text(m)).cloned())
}

/// Whether a form is text, and so worth carrying with the announcement when it is small.
pub fn is_text(mime: &str) -> bool {
    let mime = mime.to_ascii_lowercase();
    mime.starts_with("text/")
        || matches!(
            mime.as_str(),
            "utf8_string" | "string" | "text" | "compound_text"
        )
}

/// The names X11 applications ask text by, which Wayland applications never offer.
///
/// This is not pedantry. An X11 client asks for `STRING`, `TEXT` or `COMPOUND_TEXT` — often
/// blindly, before looking at what is on offer — and Xwayland refuses anything the selection
/// did not name, with `Mime type requested by X client not offered`. So a perfectly good piece
/// of text copied in a Wayland application could not be pasted into Firestorm or a terminal at
/// all, while the same text copied in Chrome could, because Chrome happens to offer the X11
/// names as well.
///
/// `COMPOUND_TEXT` is among them, and that is a judgement rather than an oversight. It is an
/// ISO 2022 encoding, not UTF-8, so answering it with UTF-8 is wrong for text outside ASCII.
/// It was left out for exactly that reason, on the assumption that a client refused it would
/// ask for something else — and the logs say otherwise: Firestorm and QTerminal ask for
/// `COMPOUND_TEXT`, are refused, and **give up**, so the paste produced nothing at all. A
/// plain-ASCII paste is identical either way, and a wrong accent is better than no paste.
pub const X11_TEXT_NAMES: [&str; 4] = ["UTF8_STRING", "STRING", "TEXT", "COMPOUND_TEXT"];

/// What to offer this compositor's own clients, given what the selection really has.
///
/// Text gets every name it is known by, so that whichever one an application asks for is one it
/// was offered. Everything else is passed through untouched: there is no second name for a PNG.
pub fn with_text_aliases(mime_types: &[String]) -> Vec<String> {
    let mut out = mime_types.to_vec();
    if !mime_types.iter().any(|m| is_text(m)) {
        return out;
    }
    for alias in X11_TEXT_NAMES
        .iter()
        .copied()
        .chain(["text/plain;charset=utf-8", "text/plain"])
    {
        if !out.iter().any(|m| m.eq_ignore_ascii_case(alias)) {
            out.push(alias.to_string());
        }
    }
    out
}

/// Which form to actually fetch, when an application asks for `requested`.
///
/// An exact match if there is one. Otherwise, if what is wanted is text and something on offer
/// is text, that: the names differ but the bytes do not, and the alternative is a paste that
/// silently produces nothing.
pub fn resolve(requested: &str, available: &[String]) -> Option<String> {
    if let Some(exact) = available.iter().find(|m| m.eq_ignore_ascii_case(requested)) {
        return Some(exact.clone());
    }
    is_text(requested).then(|| best_text(available)).flatten()
}

/// Forms no other machine can do anything with, which are left out of what is announced.
///
/// X11 answers `TARGETS` with a handful of names that describe the selection rather than its
/// contents. Announcing them would offer a paste that hands back the word "TIMESTAMP".
///
/// Chrome adds two of its own to every copy: a token naming the frame that copied, which
/// means something only inside the browser process that issued it, and the page's address,
/// which it uses to decide how a paste may be used. Carried to another machine, the Chrome
/// there asked for both on every paste, each a round trip to the machine that copied, and
/// pasted nothing until they came back -- and on its own machine the frame token names
/// nothing at all. Chrome pastes plain text and HTML across machines without either.
pub fn is_private(mime: &str) -> bool {
    let lower = mime.to_ascii_lowercase();
    lower.starts_with("chromium/x-internal-")
        || lower == "chromium/x-source-url"
        || matches!(
            mime.to_ascii_uppercase().as_str(),
            "TARGETS" | "TIMESTAMP" | "MULTIPLE" | "SAVE_TARGETS" | "DELETE" | "INSERT_SELECTION"
        )
}

/// What a password manager offers beside a password it has copied, for a clipboard's history to
/// leave it out. What it holds is the word [`PASSWORD_WORD`]. It is announced with the other
/// forms, so that the histories of other machines leave the password out too.
pub const PASSWORD_HINT: &str = "x-kde-passwordManagerHint";
pub const PASSWORD_WORD: &str = "secret";

/// Whether these are the forms of a password copied in a password manager. Its text is not read
/// for the announcement and does not go with it: only a paste fetches it.
pub fn is_password(mime_types: &[String]) -> bool {
    mime_types.iter().any(|m| m.eq_ignore_ascii_case(PASSWORD_HINT))
}

/// What is announced, from everything a selection claims to offer.
pub fn offered(mime_types: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for mime in mime_types {
        if is_private(&mime) || seen.iter().any(|m| m.eq_ignore_ascii_case(&mime)) {
            continue;
        }
        seen.push(mime);
    }
    seen
}

/// Hand `bytes` to whoever is reading the other end of `fd`, on a thread of its own: a [`Paste`] that is whole.
pub fn write_away(fd: OwnedFd, bytes: Vec<u8>) {
    Paste::into(fd).more(bytes);
}

/// **A paste that is written as it comes**, to whoever is reading the other end of its pipe, on a thread of its own. It
/// ends when this is let go of, once all it was given is written.
///
/// A pipe holds 64 KB. Writing more blocks until the application has read what is there, and
/// doing that on a compositor's thread stops the world until an application that may not be
/// in a hurry catches up.
///
/// The writing end is first told to wait for room. A Wayland application pasting hands over a
/// pipe of its own, which waits; the pipe of an X11 paste is made by the X11 window manager,
/// which reads it from the event loop and so opens both ends non-blocking: the first 64 KB go
/// in, the next write is refused, `write_all` gives up, and the X11 application is handed
/// text or a picture cut off at the size of a pipe. The flag belongs to the writing end alone;
/// the window manager's reading end stays as it made it.
pub struct Paste {
    /// Not given to a thread yet: nothing has come.
    fd: Option<OwnedFd>,
    writes: Option<std::sync::mpsc::Sender<Vec<u8>>>,
    had: usize,
}

impl Paste {
    pub fn into(fd: OwnedFd) -> Paste {
        Paste { fd: Some(fd), writes: None, had: 0 }
    }

    /// What comes next of it. False once it is more than a clipboard may hold ([`LARGEST`]), which is not written.
    pub fn more(&mut self, bytes: Vec<u8>) -> bool {
        self.had += bytes.len();
        if self.had > LARGEST {
            return false;
        }
        if let Some(fd) = self.fd.take() {
            let (writes, written) = std::sync::mpsc::channel();
            self.writes = Some(writes);
            std::thread::Builder::new().name("clipboard-write".into()).spawn(move || write_all(fd, written)).ok();
        }
        if let Some(writes) = &self.writes {
            let _ = writes.send(bytes);
        }
        true
    }
}

fn write_all(fd: OwnedFd, pieces: std::sync::mpsc::Receiver<Vec<u8>>) {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    // SAFETY: `fd` is open and ours; these two calls only read and set its status flags.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags >= 0 && flags & libc::O_NONBLOCK != 0 {
            libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK);
        }
    }
    let mut file = std::fs::File::from(fd);
    // EPIPE here means the application abandoned the paste. Not worth a word.
    let _ = pieces.into_iter().try_for_each(|bytes| file.write_all(&bytes));
}

/// How much of a paste is said at a time: on a link of 2 Mbit/s a piece is a quarter of a second.
const PIECE: usize = 64 << 10;

/// **The answer to a [`Clipboard::Want`]**, as it is to be said, one after another: in pieces where `pieces` says so, and
/// whole otherwise. With nothing in it where there is nothing to give, as the application there waits.
pub fn answer(mime_type: String, pieces: Option<u32>, bytes: Vec<u8>) -> Vec<Clipboard> {
    let Some(pieces) = pieces else { return vec![Clipboard::Data { mime_type, bytes }] };
    if bytes.is_empty() {
        return vec![Clipboard::Piece { pieces, bytes, more: false }];
    }
    let end = bytes.len().div_ceil(PIECE) - 1;
    bytes.chunks(PIECE).enumerate().map(|(n, bytes)| Clipboard::Piece { pieces, bytes: bytes.to_vec(), more: n < end }).collect()
}

/// **The pieces of a paste, for an app that knows of none**, at one end of one link: the Mac's, which asks with a [`Clipboard::Want`]
/// without a number, and gives and takes an answer whole.
#[derive(Debug, Default)]
pub struct InPieces {
    /// What the other end pastes and reads in pieces, by its form and its number: none until it asks for something so.
    pastes: Option<Vec<(String, u32)>>,
    asked: u32,
    /// What the app has asked for, by its number and its form, and what has come of it.
    waits: Vec<(u32, String, Vec<u8>)>,
}

impl InPieces {
    /// What the app says, as the other end is to be told it.
    ///
    /// **Of one form its newest question alone is answered**: an answer that is whole does not say to which it is, and what was
    /// asked for before is of a copy before this one.
    pub fn says(&mut self, mut what: Clipboard) -> Vec<Clipboard> {
        if let Clipboard::Want { mime_type, pieces: pieces @ None } = &mut what {
            self.asked = self.asked.wrapping_add(1);
            *pieces = Some(self.asked);
            self.waits.retain(|(_, form, _)| !form.eq_ignore_ascii_case(mime_type));
            self.waits.push((self.asked, mime_type.clone(), Vec::new()));
        }
        let (Clipboard::Data { mime_type, bytes }, Some(pastes)) = (&what, &mut self.pastes) else { return vec![what] };
        // (Each paste is answered by the app; two of one form at once are, by the first of its answers.)
        let of_it = pastes.extract_if(.., |(form, _)| form.eq_ignore_ascii_case(mime_type));
        of_it.flat_map(|(form, number)| answer(form, Some(number), bytes.clone())).collect()
    }

    /// What the other end says, as the app is to hear it; nothing of a piece that is not the last.
    pub fn hears(&mut self, what: Clipboard) -> Option<Clipboard> {
        match what {
            Clipboard::Want { ref mime_type, pieces: Some(number) } => self.pastes.get_or_insert_default().push((mime_type.clone(), number)),
            Clipboard::Piece { pieces, bytes, more } => {
                let at = self.waits.iter().position(|(number, ..)| *number == pieces)?;
                let had = &mut self.waits[at].2;
                had.extend(bytes);
                if more && had.len() <= LARGEST {
                    return None;
                }
                let (_, mime_type, bytes) = self.waits.remove(at);
                return (bytes.len() <= LARGEST).then_some(Clipboard::Data { mime_type, bytes });
            }
            _ => {}
        }
        Some(what)
    }
}

/// Everything a source writes into a pipe, up to `cap`.
///
/// Reading is the caller's thread's business and never the compositor's: the far end of this
/// pipe is an application, which may be slow, wedged, or waiting for something of its own. A
/// compositor that blocks here stops drawing.
///
/// Over the cap the transfer is abandoned rather than truncated. Half a PNG is not a smaller
/// PNG, and pasting one is worse than pasting nothing.
pub fn drain(fd: OwnedFd, cap: usize) -> Result<Vec<u8>, String> {
    let mut file = std::fs::File::from(fd);
    let mut out = Vec::new();
    let mut chunk = [0u8; 16 << 10];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => return Ok(out),
            Ok(n) => {
                if out.len() + n > cap {
                    return Err(format!("more than {cap} bytes"));
                }
                out.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// A selection this end is holding on behalf of the other one.
///
/// The text is whatever came with the announcement; everything else has to be asked for. Kept
/// as one struct because the three fields are only ever right together: a set of forms from
/// one copy and text from the one before it would paste the previous clipboard.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Held {
    pub mime_types: Vec<String>,
    /// The text that travelled with the announcement, if it was small enough.
    pub text: Option<String>,
    /// How big the largest form is, so a paste can say what it is waiting for.
    pub bytes: u32,
}

impl Held {
    /// Whether a paste of this form can be answered without asking the other end.
    pub fn answers(&self, mime_type: &str) -> Option<Vec<u8>> {
        let text = self.text.as_ref()?;
        // Any name for plain text, because that is what the carried text is. Not `text/html`
        // or `text/csv`, which are text but not *this* text, and not `image/png`, which must
        // never be answered with a caption.
        let plain = TEXT_FORMS
            .iter()
            .chain(X11_TEXT_NAMES.iter())
            .any(|f| f.eq_ignore_ascii_case(mime_type));
        plain.then(|| text.clone().into_bytes())
    }

    /// The announcement of it to another machine: without the text, nor how long it is, when it
    /// is a password, whoever sent it here with its text.
    pub fn offer(&self) -> Clipboard {
        let password = is_password(&self.mime_types);
        Clipboard::Offer {
            mime_types: self.mime_types.clone(),
            text: self.text.clone().filter(|_| !password),
            bytes: if password { 0 } else { self.bytes },
        }
    }

    /// Whether this is the same clipboard as `other`, so an announcement can be dropped rather
    /// than sent round again.
    ///
    /// Announcements travel in both directions and a session can hold two hosts at once, so
    /// without this a single copy would circulate: A tells the session, the session tells B,
    /// B's compositor announces it, B tells the session, and so on for as long as anyone is
    /// watching.
    ///
    /// What is announced without its text is never the same: a picture, a text too long to go along and a password are
    /// announced in the words of the one before, and the second taken for the first was not pasted. (None comes back either:
    /// a session tells nobody of their own copy.)
    pub fn same_as(&self, other: &Held) -> bool {
        self == other && self.text.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// **An app that gives and takes an answer whole gives and takes it in pieces on the way**, from its end to another like it;
    /// and with an end from before the pieces it is as it was.
    #[test]
    fn an_app_that_knows_of_no_pieces_pastes_in_pieces() {
        let (mut asks, mut gives) = (InPieces::default(), InPieces::default());
        let want = || Clipboard::Want { mime_type: "image/png".into(), pieces: None };
        let data = |byte| Clipboard::Data { mime_type: "image/png".into(), bytes: vec![byte; 3 * PIECE / 2] };
        let on_the_way = |from: &mut InPieces, to: &mut InPieces, what| from.says(what).into_iter().filter_map(|said| to.hears(said)).collect::<Vec<_>>();
        assert!(matches!(&on_the_way(&mut asks, &mut gives, want())[..], [Clipboard::Want { pieces: Some(1), .. }]));
        let mut said = gives.says(data(1)).into_iter();
        assert_eq!(asks.hears(said.next().unwrap()), None);
        // Something else is copied there and asked for while the first is on its way: what is left of that is no answer to this.
        assert!(matches!(&on_the_way(&mut asks, &mut gives, want())[..], [Clipboard::Want { pieces: Some(2), .. }]));
        assert_eq!(asks.hears(said.next().unwrap()), None);
        assert_eq!(said.next(), None);
        assert_eq!(on_the_way(&mut gives, &mut asks, data(2)), [data(2)]);
        // What answers nothing that was asked is said to nobody.
        assert_eq!(asks.hears(Clipboard::Piece { pieces: 2, bytes: vec![3], more: false }), None);
        // One from before: it passes the number over, and its own question has none.
        let mut older = InPieces::default();
        assert_eq!(older.hears(want()), Some(want()));
        assert_eq!(older.says(data(4)), [data(4)]);
        asks.says(want());
        assert_eq!(asks.hears(data(4)), Some(data(4)));
    }

    #[test]
    fn the_best_text_form_is_the_one_that_says_its_encoding() {
        let offered = strings(&["text/plain", "TARGETS", "text/plain;charset=utf-8"]);
        assert_eq!(best_text(&offered).as_deref(), Some("text/plain;charset=utf-8"));
    }

    #[test]
    fn chromes_own_bookkeeping_stays_on_its_own_machine() {
        let chrome = strings(&[
            "text/plain;charset=utf-8",
            "chromium/x-internal-source-rfh-token",
            "chromium/x-source-url",
            "chromium/x-web-custom-data",
            "text/html",
        ]);
        assert_eq!(
            offered(chrome),
            strings(&["text/plain;charset=utf-8", "chromium/x-web-custom-data", "text/html"]),
            "the frame token and source address are Chrome's own; its custom data is content"
        );
    }

    #[test]
    fn x11s_name_for_text_counts_as_text() {
        assert_eq!(
            best_text(&strings(&["TIMESTAMP", "UTF8_STRING"])).as_deref(),
            Some("UTF8_STRING")
        );
    }

    #[test]
    fn a_picture_offers_no_text_to_carry() {
        assert_eq!(best_text(&strings(&["image/png", "image/bmp"])), None);
    }

    #[test]
    fn html_and_a_list_of_files_are_still_text() {
        assert_eq!(
            best_text(&strings(&["text/html"])).as_deref(),
            Some("text/html")
        );
        assert!(is_text("text/uri-list"));
        assert!(!is_text("image/png"));
    }

    #[test]
    fn what_x11_says_about_a_selection_is_not_part_of_it() {
        // Announcing these offers a paste that hands back the word "TIMESTAMP".
        let out = offered(strings(&[
            "TARGETS",
            "TIMESTAMP",
            "text/plain;charset=utf-8",
            "SAVE_TARGETS",
        ]));
        assert_eq!(out, strings(&["text/plain;charset=utf-8"]));
    }

    #[test]
    fn a_form_offered_twice_is_announced_once() {
        let out = offered(strings(&["image/png", "image/png", "IMAGE/PNG"]));
        assert_eq!(out, strings(&["image/png"]));
    }

    #[test]
    fn small_text_is_pasted_without_asking_and_a_picture_is_not() {
        let held = Held {
            mime_types: strings(&["text/plain;charset=utf-8", "image/png"]),
            text: Some("hello".into()),
            bytes: 5,
        };
        assert_eq!(held.answers("text/plain;charset=utf-8"), Some(b"hello".to_vec()));
        assert_eq!(held.answers("UTF8_STRING"), Some(b"hello".to_vec()));
        assert_eq!(
            held.answers("image/png"),
            None,
            "a picture must be fetched, not answered with the caption"
        );
    }

    #[test]
    fn the_same_clipboard_arriving_back_is_recognised() {
        // Without this a single copy circulates between the session and two hosts for ever.
        let one = Held {
            mime_types: strings(&["text/plain;charset=utf-8"]),
            text: Some("hello".into()),
            bytes: 5,
        };
        let again = one.clone();
        let later = Held {
            text: Some("hello again".into()),
            ..one.clone()
        };
        assert!(one.same_as(&again));
        assert!(!one.same_as(&later));
        // Two pictures, or two long texts, are told of in the same words.
        for form in ["image/png", "text/plain;charset=utf-8"] {
            let told = Held { mime_types: strings(&[form]), text: None, bytes: 0 };
            assert!(!told.same_as(&told.clone()), "{form}");
        }
    }

    #[test]
    fn a_password_is_announced_without_its_text_or_its_length() {
        let text = "text/plain;charset=utf-8";
        let password = Held {
            mime_types: strings(&[text, "X-KDE-passwordmanagerhint"]),
            text: Some("not a real one".into()),
            bytes: 14,
        };
        let without = Clipboard::Offer { mime_types: password.mime_types.clone(), text: None, bytes: 0 };
        assert_eq!(password.offer(), without, "the hint goes on, for the histories there");
        // Text that nobody marked goes with its announcement, as it did.
        let plain = Held { mime_types: strings(&[text]), text: Some("hello".into()), bytes: 5 };
        assert_eq!(plain.offer(), Clipboard::Offer { mime_types: strings(&[text]), text: Some("hello".into()), bytes: 5 });
        // Two passwords are announced alike: the second is not the first come back.
        let told = Held { mime_types: password.mime_types.clone(), text: None, bytes: 0 };
        assert!(!told.same_as(&told.clone()));
        assert!(plain.same_as(&plain.clone()) && password.same_as(&password.clone()));
        // The hint can be asked for by its own name, and is never answered with the text.
        assert_eq!(resolve(PASSWORD_HINT, &password.mime_types).as_deref(), Some("X-KDE-passwordmanagerhint"));
        assert_eq!(password.answers(PASSWORD_HINT), None);
    }

    #[test]
    fn a_client_that_asks_only_for_compound_text_is_still_answered() {
        // Firestorm and QTerminal ask for COMPOUND_TEXT and give up when refused, which is
        // why it is claimed despite not being UTF-8. See `X11_TEXT_NAMES`.
        let out = with_text_aliases(&strings(&["text/plain;charset=utf-8"]));
        assert!(out.iter().any(|m| m == "COMPOUND_TEXT"));
    }

    #[test]
    fn text_is_offered_by_every_name_an_x11_application_might_ask_for() {
        // The bug this exists for: qconsole and Firestorm asked for STRING and COMPOUND_TEXT,
        // Xwayland refused because the selection had not named them, and a paste that had
        // perfectly good text behind it produced nothing.
        let out = with_text_aliases(&strings(&["text/plain;charset=utf-8"]));
        for name in ["UTF8_STRING", "STRING", "TEXT", "text/plain"] {
            assert!(out.iter().any(|m| m == name), "{name} should be offered");
        }
    }

    #[test]
    fn a_picture_gains_no_aliases() {
        let out = with_text_aliases(&strings(&["image/png"]));
        assert_eq!(out, strings(&["image/png"]));
    }

    #[test]
    fn a_request_by_one_name_for_text_is_served_by_another() {
        let have = strings(&["text/plain;charset=utf-8", "image/png"]);
        assert_eq!(
            resolve("STRING", &have).as_deref(),
            Some("text/plain;charset=utf-8")
        );
        assert_eq!(
            resolve("COMPOUND_TEXT", &have).as_deref(),
            Some("text/plain;charset=utf-8"),
            "even a form we do not advertise is better answered than refused"
        );
        assert_eq!(resolve("image/png", &have).as_deref(), Some("image/png"));
        assert_eq!(resolve("audio/flac", &have), None);
        assert_eq!(
            resolve("STRING", &strings(&["image/png"])),
            None,
            "text cannot be conjured from a picture"
        );
    }

    #[test]
    fn carried_text_answers_any_name_for_plain_text() {
        let held = Held {
            mime_types: strings(&["text/plain;charset=utf-8"]),
            text: Some("hello".into()),
            bytes: 5,
        };
        for name in ["STRING", "TEXT", "UTF8_STRING", "text/plain"] {
            assert_eq!(held.answers(name), Some(b"hello".to_vec()), "{name}");
        }
        assert_eq!(held.answers("text/html"), None, "html is not this text");
    }

    #[test]
    fn everything_written_into_the_pipe_comes_back() {
        let (read, write) = std::io::pipe().expect("a pipe");
        let long: Vec<u8> = (0..100_000u32).map(|i| i as u8).collect();
        let sent = long.clone();
        std::thread::spawn(move || {
            use std::io::Write;
            let mut write = write;
            let _ = write.write_all(&sent);
        });
        assert_eq!(drain(OwnedFd::from(read), LARGEST), Ok(long));
    }

    #[test]
    fn a_paste_is_answered_as_it_was_asked_for() {
        let mime_type = || "image/png".to_string();
        let picture: Vec<u8> = (0..200_000u32).map(|n| (n % 251) as u8).collect();
        assert_eq!(answer(mime_type(), None, picture.clone()), [Clipboard::Data { mime_type: mime_type(), bytes: picture.clone() }]);
        assert_eq!(answer(mime_type(), Some(7), Vec::new()), [Clipboard::Piece { pieces: 7, bytes: Vec::new(), more: false }]);
        for size in [1, PIECE - 1, PIECE, PIECE + 1, 2 * PIECE, picture.len()] {
            let said = answer(mime_type(), Some(7), picture[..size].to_vec());
            let mut whole: Vec<u8> = Vec::new();
            for (n, piece) in said.iter().enumerate() {
                let Clipboard::Piece { pieces: 7, bytes, more } = piece else { panic!("{piece:?}") };
                assert!(!bytes.is_empty() && bytes.len() <= PIECE);
                assert_eq!(*more, n + 1 < said.len(), "of {size} bytes");
                whole.extend(bytes);
            }
            assert!(whole == picture[..size], "of {size} bytes");
        }
    }

    /// **It is there to be read as it comes**, and ends when there is no more: what is more than a clipboard may hold is
    /// not written.
    #[test]
    fn a_paste_is_written_as_it_comes() {
        let (mut read, write) = std::io::pipe().expect("a pipe");
        let mut paste = Paste::into(OwnedFd::from(write));
        for word in [&b"first"[..], b"next"] {
            assert!(paste.more(word.to_vec()));
            let mut had = vec![0; word.len()];
            read.read_exact(&mut had).unwrap();
            assert_eq!(had, word);
        }
        assert!(!paste.more(vec![0; LARGEST]));
        drop(paste);
        assert_eq!(read.read(&mut [0; 8]).unwrap(), 0, "it has ended");
        // And one that nothing ever came for.
        let (mut read, write) = std::io::pipe().expect("a pipe");
        drop(Paste::into(OwnedFd::from(write)));
        assert_eq!(read.read(&mut [0; 8]).unwrap(), 0);
    }

    #[test]
    fn a_source_that_overruns_the_cap_is_abandoned_rather_than_truncated() {
        // Half a PNG is not a smaller PNG.
        let (read, write) = std::io::pipe().expect("a pipe");
        std::thread::spawn(move || {
            use std::io::Write;
            let mut write = write;
            // More than the cap, written in pieces, and the writer is allowed to fail: the
            // reader hangs up as soon as it has seen enough.
            for _ in 0..40 {
                if write.write_all(&[7u8; 4096]).is_err() {
                    return;
                }
            }
        });
        assert!(drain(OwnedFd::from(read), 64 * 1024).is_err());
    }
}
