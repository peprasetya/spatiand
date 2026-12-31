//! **What waits to be sent on one link**, for whoever says things to an end that may be slow to take them, or takes
//! nothing at all: a side link (`side`), and a host's session -- the Linux host's and the Mac's.
//!
//! An end alive enough to answer the link's keep-alives but taking nothing had all of it kept, for as long as it stayed. (One that
//! answers nothing is let go after the link's 15 s of silence, which ends this with it: what 15 s hold is what was said meanwhile.)
//! What is said is of two kinds:
//!
//! * **what is told whole or not at all** -- a window's opening, the clipboard, the settings, a link: never left out. Where more of it
//!   waits than [`Bounds`] allow the link is let go, closed with [`CLOSE_BEHIND`], what waited gone with it; and it is made again as one
//!   that ended is, where everything is said from the start;
//! * **what is of its moment** ([`Unsent::shows`], [`Unsent::plays`]) -- a picture of a window, a piece of a sound: up to
//!   [`MOST_SHOWN`] of it waits, and past that the newest is left out, as it is where the link has no room for it. A window that a
//!   picture was left out of is shown nothing more that is only the change from the one before; and as there is room again a whole
//!   picture is asked for ([`Shown::sent`]), or a window that stands still would stay as it was.
//!
//! Looked at as something is said, with no timer: what nobody says more to does not grow.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// **How much may wait to be written on one link before the link is let go** (the review of round 3B, 2026-12-23): when what waits
/// passes
///
/// - [`Bounds::still_most`] while nothing of it has been written for [`Bounds::still`]: an end that takes nothing (not one that takes
///   a long message slowly: [`PIECE`]);
/// - [`Bounds::most`] however it goes: an end too slow for what it is told.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    /// 1 GiB: far more than the settings' link says at once -- every file of 512 KiB or less that a new machine lacks, at its first
    /// link -- so that a link that goes on, however slowly, is not let go in the middle of that, again at each new beginning.
    pub most: usize,
    /// 64 MiB: a couple of the largest messages there are (`MAX_CONTROL`, 33 MB).
    pub still_most: usize,
    /// 15 s, as long as the link's own silence.
    pub still: Duration,
}

impl Default for Bounds {
    fn default() -> Bounds {
        Bounds { most: 1 << 30, still_most: 64 << 20, still: Duration::from_secs(15) }
    }
}

/// The close code of a link let go for what waits on it ([`Bounds`]).
pub const CLOSE_BEHIND: u32 = 3;

/// **A message is written this much at a time, and each piece counts as written when it is** (2026-12-24): "nothing written for
/// [`Bounds::still`]" is then an end that took less than this in that time, 64 KiB in 15 s. Counted once a message was written whole,
/// one of megabytes on a slow link -- the largest there is, 33 MB, at 1 MB a second is half a minute in the writing -- stood for an end
/// that takes nothing, and its link was let go as soon as more was said to it with [`Bounds::still_most`] waiting: in the middle of the
/// settings' first copy to a new machine, and again at each new beginning.
const PIECE: usize = 64 << 10;

/// How much of what is of its moment waits: as much as the link itself keeps of pictures. One that is larger than that goes alone.
pub const MOST_SHOWN: usize = 4 << 20;

/// What a thing that waits takes beside its own bytes, or a great many small ones would weigh nothing.
const EACH: usize = 128;

/// One link's.
#[derive(Clone)]
pub struct Unsent(Arc<Waits>);

struct Waits {
    connection: quinn::Connection,
    bounds: Bounds,
    words: Mutex<Words>,
    shown: Mutex<Moment>,
}

struct Words {
    waiting: usize,
    /// When some of it was last written, or something began to wait.
    moved: Instant,
    /// Let go already: nothing more is said on it.
    gone: bool,
}

#[derive(Default)]
struct Moment {
    waiting: usize,
    /// The windows a picture was left out of, that no whole one has gone to since.
    without: BTreeSet<u16>,
}

fn held<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Unsent {
    pub fn on(connection: quinn::Connection, bounds: Bounds) -> Unsent {
        let words = Words { waiting: 0, moved: Instant::now(), gone: false };
        Unsent(Arc::new(Waits { connection, bounds, words: Mutex::new(words), shown: Mutex::default() }))
    }

    /// This message is to be written, and waits from now on -- unless with it more would than may: then the link is let go instead, and
    /// this and whatever is said on it after are `None`.
    pub fn says(&self, bytes: Vec<u8>) -> Option<Word> {
        let Bounds { most, still_most, still } = self.0.bounds;
        let mut words = held(&self.0.words);
        if words.gone {
            return None;
        }
        if words.waiting == 0 {
            words.moved = Instant::now();
        }
        let weight = EACH + bytes.len();
        words.waiting += weight;
        let stood = words.moved.elapsed();
        if words.waiting > most || (words.waiting > still_most && stood >= still) {
            words.gone = true;
            log::warn!("{} MB waiting to be written on a link, {:.1} s since any of it was taken: let go", words.waiting >> 20, stood.as_secs_f32());
            self.0.connection.close(CLOSE_BEHIND.into(), b"too far behind");
            return None;
        }
        Some(Word { bytes, left: weight, on: self.clone() })
    }

    /// A picture of this window, `whole` or the change from the one before, waits from now on; `None` where it is to be left out.
    pub fn shows(&self, window: u16, whole: bool, bytes: usize) -> Option<Shown> {
        let mut shown = held(&self.0.shown);
        if whole {
            shown.without.remove(&window);
        } else if shown.without.contains(&window) {
            return None;
        }
        let waits = self.waits(&mut shown, bytes);
        if waits.is_none() {
            shown.without.insert(window);
        }
        waits
    }

    /// The same of a piece of a sound, which nothing after it needs.
    pub fn plays(&self, bytes: usize) -> Option<Shown> {
        self.waits(&mut held(&self.0.shown), bytes)
    }

    fn waits(&self, shown: &mut Moment, bytes: usize) -> Option<Shown> {
        let weight = EACH + bytes;
        if shown.waiting > 0 && shown.waiting + weight > MOST_SHOWN {
            return None;
        }
        shown.waiting += weight;
        Some(Shown { weight, on: self.clone() })
    }
}

/// A message that waits to be written, until it is, or is dropped.
pub struct Word {
    bytes: Vec<u8>,
    left: usize,
    on: Unsent,
}

impl Word {
    /// Write it, its length (u32, little-endian) before it, a [`PIECE`] at a time.
    pub async fn write(mut self, stream: &mut quinn::SendStream) -> Result<(), quinn::WriteError> {
        stream.write_all(&(self.bytes.len() as u32).to_le_bytes()).await?;
        let bytes = std::mem::take(&mut self.bytes);
        for piece in bytes.chunks(PIECE) {
            stream.write_all(piece).await?;
            // Written: the other end's to take, no longer this one's to keep.
            self.is_less_by(piece.len());
        }
        Ok(())
    }

    fn is_less_by(&mut self, bytes: usize) {
        self.left -= bytes;
        let mut words = held(&self.on.0.words);
        words.waiting -= bytes;
        words.moved = Instant::now();
    }
}

impl Drop for Word {
    fn drop(&mut self) {
        self.is_less_by(self.left);
    }
}

/// A picture or a piece of a sound that waits to be sent, until it is, or is dropped.
pub struct Shown {
    weight: usize,
    on: Unsent,
}

impl Shown {
    /// It has been sent. The windows that a whole picture is to be asked for now, as there is room again.
    pub fn sent(self) -> BTreeSet<u16> {
        let on = self.on.clone();
        drop(self);
        let mut shown = held(&on.0.shown);
        if shown.waiting > MOST_SHOWN / 2 { BTreeSet::new() } else { std::mem::take(&mut shown.without) }
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        held(&self.on.0.shown).waiting -= self.weight;
    }
}
