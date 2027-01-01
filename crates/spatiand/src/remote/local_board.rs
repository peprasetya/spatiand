//! A clipboard of this machine's own, joined to the session's as a host's is: what the Mac's
//! `ClipboardSync` (mac/Sources/Spatiand/Clipboard.swift) does there, here for any platform whose
//! app can only read and write its system's clipboard -- the Beam Pro's (`spatiand-android`'s
//! `clipboard`).
//!
//! The platform says what its clipboard now holds, copied there by one of its own apps; this
//! turns that into what a host would say ([`Board::copied_text`], [`Board::copied_png`]), and
//! what the session says back into what to put on that clipboard and what to answer
//! ([`Board::said`]). The same rules as the Mac's:
//!
//! * text travels with the offer up to [`EAGER_TEXT`]; longer is sent when someone pastes;
//! * a picture (PNG) is offered by its size and sent when asked for; one offered by the session
//!   is fetched at once up to [`EAGER_IMAGE`], since a phone's clipboard cannot wait on a paste;
//! * what the session put there is not offered back to it, or two ends would pass one copy back
//!   and forth for ever;
//! * text the session marks secret -- offered with [`SECRET_HINT`], as a password manager
//!   copies it -- is put there as secret ([`Put::Secret`]: on Android, marked sensitive, so the
//!   phone does not show it in its clipboard preview). Its text does not come with its offer; it
//!   is asked for at once, as a picture's is, since Android's clipboard cannot wait for a paste.
//!   (Here alone the Mac's differs: its pasteboard can, and asks when something pastes.);
//! * what the platform marks secret on its own clipboard (a password manager's copy) is offered
//!   with that hint and **without its text, which is not even read** ([`Board::copied_secret`]):
//!   the platform is asked for it when something pastes ([`Board::asks_secret`]), and gives what
//!   its clipboard holds then ([`Board::secret_read`]) -- nothing, when the password manager has
//!   cleared it. The owner, 2026-12-28: "announce such copy"; until then it was not offered.

use spatiand_stream::clipboard::PASSWORD_WORD;
use spatiand_stream::control::Clipboard;

/// Text up to this many bytes goes with the offer; the Mac's `eagerText`.
pub const EAGER_TEXT: usize = 256 * 1024;
/// A picture up to this many bytes is fetched as soon as it is offered; the Mac's `eagerImage`.
pub const EAGER_IMAGE: usize = 8 << 20;

const TEXT: &str = "text/plain;charset=utf-8";
const PNG: &str = "image/png";
/// The form a Wayland source offers beside its text to say the text is a secret (its bytes say
/// "secret"): KDE's convention, which password managers follow.
pub use spatiand_stream::clipboard::PASSWORD_HINT as SECRET_HINT;

/// What to put on the machine's own clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Put {
    Text(String),
    /// Text the session marked secret (a password): put there marked so.
    Secret(String),
    Png(Vec<u8>),
}

/// The machine's side of the exchange: what it offered last, and what the session put on it.
#[derive(Debug, Default)]
pub struct Board {
    offered_text: Option<String>,
    offered_png: Option<Vec<u8>>,
    /// What the session last put on the machine's clipboard, which is not offered back to it.
    put: Option<Put>,
    /// Whether what the session offered last is secret, for its text sent later.
    secret: bool,
    /// The machine's clipboard holds a secret, offered without its text.
    offered_secret: bool,
    /// The forms the secret has been asked for in, for when the machine has read it.
    asked: Vec<String>,
}

impl Board {
    /// The machine's clipboard holds this text now: what to say to the session, if anything.
    pub fn copied_text(&mut self, text: String) -> Option<Clipboard> {
        if text.is_empty() || self.put_text() == Some(text.as_str()) {
            return None;
        }
        let bytes = text.len();
        let eager = (bytes <= EAGER_TEXT).then(|| text.clone());
        self.forget();
        self.offered_text = Some(text);
        Some(Clipboard::Offer {
            mime_types: vec![TEXT.into()],
            text: eager,
            bytes: bytes.min(u32::MAX as usize) as u32,
        })
    }

    /// The machine's clipboard holds this picture now, as PNG: what to say to the session.
    pub fn copied_png(&mut self, png: Vec<u8>) -> Option<Clipboard> {
        if png.is_empty() || self.put.as_ref() == Some(&Put::Png(png.clone())) {
            return None;
        }
        let bytes = png.len().min(u32::MAX as usize) as u32;
        self.forget();
        self.offered_png = Some(png);
        Some(Clipboard::Offer {
            mime_types: vec![PNG.into()],
            text: None,
            bytes,
        })
    }

    /// The machine's clipboard holds text its own mark says is secret, which has not been read:
    /// what to say to the session.
    pub fn copied_secret(&mut self) -> Clipboard {
        self.forget();
        self.offered_secret = true;
        Clipboard::Offer { mime_types: vec![TEXT.into(), SECRET_HINT.into()], text: None, bytes: 0 }
    }

    /// Whether the session, saying this, asks for the text of the secret offered: the machine is
    /// then to read it and say it to [`Board::secret_read`]. Anything else is for [`Board::said`].
    pub fn asks_secret(&mut self, what: &Clipboard) -> bool {
        match what {
            Clipboard::Want { mime_type, .. } if self.offered_secret && is_text(mime_type) => {
                self.asked.push(mime_type.clone());
                true
            }
            _ => false,
        }
    }

    /// The secret asked for, read from the machine's clipboard now; empty if it is there no
    /// longer, so that the paste ends. What to answer.
    pub fn secret_read(&mut self, text: &str) -> Vec<Clipboard> {
        std::mem::take(&mut self.asked)
            .into_iter()
            .map(|mime_type| Clipboard::Data { mime_type, bytes: text.as_bytes().to_vec() })
            .collect()
    }

    /// Something else is on the clipboard now. (Who asked for a secret is answered still.)
    fn forget(&mut self) {
        self.offered_text = None;
        self.offered_png = None;
        self.offered_secret = false;
        self.put = None;
    }

    /// The session said this: what to put on the machine's clipboard, and what to answer.
    pub fn said(&mut self, what: Clipboard) -> (Option<Put>, Option<Clipboard>) {
        match what {
            Clipboard::Offer { mime_types, text, bytes } => {
                self.secret = mime_types.iter().any(|t| t.eq_ignore_ascii_case(SECRET_HINT));
                if let Some(text) = text {
                    // Already there: written again, it would only come back as a new copy.
                    if self.offered_text.as_deref() == Some(text.as_str()) || self.put_text() == Some(text.as_str()) {
                        return (None, None);
                    }
                    let put = self.text_put(text);
                    return (Some(self.putting(put)), None);
                }
                let has = |m: &str| mime_types.iter().any(|t| t.eq_ignore_ascii_case(m));
                if has(PNG) && bytes as usize <= EAGER_IMAGE {
                    return (None, Some(Clipboard::Want { mime_type: PNG.into(), pieces: None }));
                }
                // Text too long to come with its offer: fetched now, as the picture is.
                if mime_types.iter().any(|t| is_text(t)) && bytes as usize <= EAGER_IMAGE {
                    return (None, Some(Clipboard::Want { mime_type: TEXT.into(), pieces: None }));
                }
                (None, None)
            }
            Clipboard::Want { mime_type, .. } => (None, self.answer(&mime_type)),
            Clipboard::Data { mime_type, bytes } => {
                if mime_type.eq_ignore_ascii_case(PNG) {
                    if self.offered_png.as_deref() == Some(bytes.as_slice()) {
                        return (None, None);
                    }
                    return (Some(self.putting(Put::Png(bytes))), None);
                }
                if is_text(&mime_type) {
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    if self.offered_text.as_deref() == Some(text.as_str()) {
                        return (None, None);
                    }
                    let put = self.text_put(text);
                    return (Some(self.putting(put)), None);
                }
                (None, None)
            }
            // (Never asked for: what goes on this clipboard is put there whole.)
            Clipboard::Piece { .. } => (None, None),
        }
    }

    /// Text to put there, secret if the session's offer said so.
    fn text_put(&self, text: String) -> Put {
        if self.secret {
            Put::Secret(text)
        } else {
            Put::Text(text)
        }
    }

    /// The text the session last put there, secret or not.
    fn put_text(&self) -> Option<&str> {
        match &self.put {
            Some(Put::Text(text) | Put::Secret(text)) => Some(text),
            _ => None,
        }
    }

    fn putting(&mut self, put: Put) -> Put {
        self.forget();
        self.put = Some(put.clone());
        put
    }

    /// The bytes of what was offered, in the form asked for.
    fn answer(&self, mime_type: &str) -> Option<Clipboard> {
        let bytes = if mime_type.eq_ignore_ascii_case(PNG) {
            self.offered_png.clone()?
        } else if self.offered_secret && mime_type.eq_ignore_ascii_case(SECRET_HINT) {
            PASSWORD_WORD.into()
        } else if is_text(mime_type) {
            self.offered_text.clone()?.into_bytes()
        } else {
            return None;
        };
        Some(Clipboard::Data { mime_type: mime_type.to_string(), bytes })
    }
}

fn is_text(mime_type: &str) -> bool {
    let m = mime_type.to_ascii_lowercase();
    m.starts_with("text/plain") || m == "text" || m == "string" || m == "utf8_string"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_copied_on_the_machine_travels_with_its_offer() {
        let mut board = Board::default();
        let said = board.copied_text("hello".into()).unwrap();
        assert_eq!(said, Clipboard::Offer { mime_types: vec![TEXT.into()], text: Some("hello".into()), bytes: 5 });
    }

    #[test]
    fn long_text_is_offered_by_its_size_and_sent_when_asked() {
        let mut board = Board::default();
        let long = "x".repeat(EAGER_TEXT + 1);
        let Some(Clipboard::Offer { text, bytes, .. }) = board.copied_text(long.clone()) else { panic!() };
        assert_eq!(text, None);
        assert_eq!(bytes as usize, long.len());
        let (put, answer) = board.said(Clipboard::Want { mime_type: TEXT.into(), pieces: None });
        assert_eq!(put, None);
        assert_eq!(answer, Some(Clipboard::Data { mime_type: TEXT.into(), bytes: long.into_bytes() }));
    }

    #[test]
    fn what_the_session_put_there_is_not_offered_back() {
        let mut board = Board::default();
        let (put, _) = board.said(Clipboard::Offer { mime_types: vec![TEXT.into()], text: Some("from a host".into()), bytes: 11 });
        assert_eq!(put, Some(Put::Text("from a host".into())));
        // The platform sees its clipboard change to what was just put there.
        assert_eq!(board.copied_text("from a host".into()), None);
        // And a new copy on the machine is offered again.
        assert!(board.copied_text("mine".into()).is_some());
    }

    #[test]
    fn an_offer_of_what_the_machine_itself_offered_is_not_written_back() {
        let mut board = Board::default();
        board.copied_text("same".into());
        assert_eq!(board.said(Clipboard::Offer { mime_types: vec![TEXT.into()], text: Some("same".into()), bytes: 4 }), (None, None));
    }

    #[test]
    fn a_picture_offered_by_the_session_is_fetched_and_put_on_the_machine() {
        let mut board = Board::default();
        let (put, answer) = board.said(Clipboard::Offer { mime_types: vec!["image/png".into()], text: None, bytes: 1000 });
        assert_eq!(put, None);
        assert_eq!(answer, Some(Clipboard::Want { mime_type: PNG.into(), pieces: None }));
        let (put, answer) = board.said(Clipboard::Data { mime_type: PNG.into(), bytes: vec![1, 2, 3] });
        assert_eq!(put, Some(Put::Png(vec![1, 2, 3])));
        assert_eq!(answer, None);
        assert_eq!(board.copied_png(vec![1, 2, 3]), None);
    }

    #[test]
    fn a_picture_too_big_to_fetch_unasked_is_left_where_it_is() {
        let mut board = Board::default();
        let offer = Clipboard::Offer { mime_types: vec![PNG.into()], text: None, bytes: (EAGER_IMAGE + 1) as u32 };
        assert_eq!(board.said(offer), (None, None));
    }

    #[test]
    fn a_picture_copied_on_the_machine_is_answered_when_wanted() {
        let mut board = Board::default();
        let Some(Clipboard::Offer { mime_types, text, bytes }) = board.copied_png(vec![9; 10]) else { panic!() };
        assert_eq!((mime_types, text, bytes), (vec![PNG.to_string()], None, 10));
        assert_eq!(board.said(Clipboard::Want { mime_type: PNG.into(), pieces: None }).1, Some(Clipboard::Data { mime_type: PNG.into(), bytes: vec![9; 10] }));
        // Text is not what it holds.
        assert_eq!(board.said(Clipboard::Want { mime_type: TEXT.into(), pieces: None }).1, None);
    }

    #[test]
    fn text_the_session_marks_secret_is_put_there_as_secret() {
        let mut board = Board::default();
        let secret = vec![TEXT.into(), SECRET_HINT.into()];
        let (put, _) = board.said(Clipboard::Offer { mime_types: secret.clone(), text: Some("hunter2".into()), bytes: 7 });
        assert_eq!(put, Some(Put::Secret("hunter2".into())));
        assert_eq!(board.copied_text("hunter2".into()), None, "not offered back");
        // Too long to come with its offer: secret when it comes.
        let (_, want) = board.said(Clipboard::Offer { mime_types: secret, text: None, bytes: (EAGER_TEXT + 1) as u32 });
        assert_eq!(want, Some(Clipboard::Want { mime_type: TEXT.into(), pieces: None }));
        let (put, _) = board.said(Clipboard::Data { mime_type: TEXT.into(), bytes: b"long".to_vec() });
        assert_eq!(put, Some(Put::Secret("long".into())));
        // The next plain copy is plain.
        let (put, _) = board.said(Clipboard::Offer { mime_types: vec![TEXT.into()], text: Some("plain".into()), bytes: 5 });
        assert_eq!(put, Some(Put::Text("plain".into())));
    }

    #[test]
    fn a_secret_copied_on_the_machine_is_offered_without_its_text_and_read_for_a_paste() {
        let mut board = Board::default();
        board.copied_text("before".into());
        let offer = board.copied_secret();
        assert_eq!(offer, Clipboard::Offer { mime_types: vec![TEXT.into(), SECRET_HINT.into()], text: None, bytes: 0 });
        // A clipboard's history on a host asks for the hint: answered here, nothing read.
        let hint = Clipboard::Want { mime_type: SECRET_HINT.into(), pieces: None };
        assert!(!board.asks_secret(&hint));
        assert_eq!(board.said(hint).1, Some(Clipboard::Data { mime_type: SECRET_HINT.into(), bytes: b"secret".to_vec() }));
        // A paste: the machine is asked, and what it reads is the answer.
        let want = Clipboard::Want { mime_type: TEXT.into(), pieces: None };
        assert!(board.asks_secret(&want));
        assert_eq!(board.said(want.clone()), (None, None), "nothing is kept to answer with");
        let data = |bytes: &[u8]| vec![Clipboard::Data { mime_type: TEXT.into(), bytes: bytes.to_vec() }];
        assert_eq!(board.secret_read("made up"), data(b"made up"));
        assert_eq!(board.secret_read("made up"), vec![], "said once for each asking");
        // Cleared by its password manager before the paste: it ends empty.
        assert!(board.asks_secret(&want));
        assert_eq!(board.secret_read(""), data(b""));
        // The next plain copy is no secret.
        board.copied_text("plain".into());
        assert!(!board.asks_secret(&want));
        assert_eq!(board.said(want).1, Some(Clipboard::Data { mime_type: TEXT.into(), bytes: b"plain".to_vec() }));
    }

    #[test]
    fn a_password_offered_without_its_text_is_asked_for_and_put_there_as_secret() {
        let mut board = Board::default();
        let offer = Clipboard::Offer { mime_types: vec![TEXT.into(), SECRET_HINT.into()], text: None, bytes: 0 };
        for password in ["the first", "the second"] {
            assert_eq!(board.said(offer.clone()), (None, Some(Clipboard::Want { mime_type: TEXT.into(), pieces: None })));
            let (put, _) = board.said(Clipboard::Data { mime_type: TEXT.into(), bytes: password.into() });
            assert_eq!(put, Some(Put::Secret(password.into())));
        }
    }

    /// The Mac's end, which no compiler here reads: it is read as text, as `heard`'s tests read the rooms.
    #[test]
    fn the_mac_asks_for_a_password_when_something_pastes_it_and_not_as_it_is_offered() {
        let swift = include_str!("../../../../mac/Sources/Spatiand/Clipboard.swift");
        let (before, pastes) = swift.split_once("provideDataForType type:").expect("the promise");
        let asks = r#"["Want": ["mime_type": "text/plain"#;
        // Asked for as it is offered is only text too long to come with its offer, past the branch
        // a password takes.
        let (_, secret) = before.split_once("if secret {").expect("where a password is told apart");
        let (password, rest) = secret.split_once("} else if").expect("and what is none");
        assert!(password.contains("promiseSecret()") && !password.contains("Want"), "{password}");
        assert_eq!((before.matches(asks).count(), rest.matches(asks).count(), pastes.matches(asks).count()), (1, 1, 1));
    }

    #[test]
    fn nothing_is_not_offered() {
        let mut board = Board::default();
        assert_eq!(board.copied_text(String::new()), None);
        assert_eq!(board.copied_png(Vec::new()), None);
    }
}
