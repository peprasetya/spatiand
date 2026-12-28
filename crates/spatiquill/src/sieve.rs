//! What a program writes, on its way to the emulator, without the strings that have no end.
//!
//! A program sets a title, a colour or the clipboard with an operating system command: `ESC ]`, a
//! number, a text, and a bell or an escape at its end. The emulator's parser (vte) keeps the text
//! until that end, however long that is in coming: a program that writes on without one -- a
//! picture in another terminal's form cut off half way, a file that is not text shown with `cat`
//! -- took 300 MB of memory a second. So a string that is longer than any that is meant is cut
//! off here, and the rest of it goes nowhere, as it would have at its end.

use std::fs::File;
use std::io::{self, Read};
use std::sync::Arc;

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite, Pty};
use polling::{Event, PollMode, Poller};

/// The longest string kept: a title, colours, a cursor's shape.
const MOST: usize = 4096;
/// The longest of the clipboard's (52), which is a copied text whole, in base 64: six megabytes
/// of it.
const MOST_COPIED: usize = 8 << 20;

/// How much is kept of the text of a string by its number. Of a link's (8) none: nothing here
/// opens one or shows that there is one, and the emulator keeps each with every letter written in
/// it, in all the lines kept.
fn most(number: u32) -> usize {
    match number {
        8 => 0,
        52 => MOST_COPIED,
        _ => MOST,
    }
}

/// Where in what the program writes the last byte was.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum At {
    #[default]
    Text,
    /// After an escape.
    Escape,
    /// In a string: how much of it there has been, and its number, until the first `;`.
    Number { long: usize, number: u32 },
    /// In a string's text: how much there has been, and how much of it is kept.
    String { long: usize, most: usize },
}

#[derive(Debug, Default)]
struct Sieve(At);

impl Sieve {
    /// Leave in `bytes` what the emulator is to have; how many are left.
    fn sift(&mut self, bytes: &mut [u8]) -> usize {
        let (mut from, mut to) = (0, 0);
        while from < bytes.len() {
            if self.0 == At::Text {
                // All as it is, up to the next escape.
                let end = bytes[from..].iter().position(|&b| b == 0x1b).map_or(bytes.len(), |at| from + at + 1);
                if end > from && bytes[end - 1] == 0x1b {
                    self.0 = At::Escape;
                }
                if from != to {
                    bytes.copy_within(from..end, to);
                }
                to += end - from;
                from = end;
                continue;
            }
            let byte = bytes[from];
            from += 1;
            if let Some(kept) = self.next(byte) {
                bytes[to] = kept;
                to += 1;
            }
        }
        to
    }

    /// One byte after an escape or in a string, read as vte does: what is to go on in its place.
    fn next(&mut self, byte: u8) -> Option<u8> {
        self.0 = match (self.0, byte) {
            // Any of these ends a string, kept to its end or not.
            (At::Number { .. } | At::String { .. }, 0x07 | 0x18 | 0x1a) => At::Text,
            (_, 0x1b) => At::Escape,
            (At::Escape, b']') => At::Number { long: 0, number: 0 },
            // A control between an escape and what follows it is done, and the escape goes on.
            (At::Escape, 0x00..=0x17 | 0x19 | 0x1c..=0x1f | 0x7f..=0xff) => At::Escape,
            (At::Escape | At::Text, _) => At::Text,
            (At::Number { long, number }, b';') => At::String { long: long + 1, most: most(number) },
            (At::Number { long, number }, _) if long < MOST => At::Number { long: long + 1, number: number.saturating_mul(10).saturating_add(byte.wrapping_sub(b'0') as u32) },
            (At::Number { .. }, _) => return None,
            (At::String { long, most }, _) => {
                self.0 = At::String { long: long.saturating_add(1), most };
                // The first byte too many is one no base 64 has: a text too long to copy is not
                // copied at all, rather than cut short without a word.
                return if long < most { Some(byte) } else { (long == most && most == MOST_COPIED).then_some(b'!') };
            }
        };
        Some(byte)
    }
}

/// The program's writing, read through a [`Sieve`].
pub struct Sieved {
    file: File,
    sieve: Sieve,
}

impl Read for Sieved {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        // None left of what was read is no end of it, and is not waited over here for more: the
        // emulator's thread, which holds the terminal meanwhile, asks again when there is some.
        let read = self.file.read(bytes)?;
        Ok(self.sieve.sift(&mut bytes[..read]))
    }
}

/// The shell's terminal, with what is read of it sieved, and nothing else about it another.
pub struct Terminal {
    pty: Pty,
    reader: Sieved,
}

impl Terminal {
    pub fn new(pty: Pty) -> io::Result<Terminal> {
        let reader = Sieved { file: pty.file().try_clone()?, sieve: Sieve::default() };
        Ok(Terminal { pty, reader })
    }
}

impl EventedReadWrite for Terminal {
    type Reader = Sieved;
    type Writer = File;

    unsafe fn register(&mut self, poll: &Arc<Poller>, interest: Event, mode: PollMode) -> io::Result<()> {
        unsafe { self.pty.register(poll, interest, mode) }
    }
    fn reregister(&mut self, poll: &Arc<Poller>, interest: Event, mode: PollMode) -> io::Result<()> {
        self.pty.reregister(poll, interest, mode)
    }
    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        self.pty.deregister(poll)
    }
    fn reader(&mut self) -> &mut Sieved {
        &mut self.reader
    }
    fn writer(&mut self) -> &mut File {
        self.pty.writer()
    }
}

impl EventedPty for Terminal {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.pty.next_child_event()
    }
}

impl OnResize for Terminal {
    fn on_resize(&mut self, size: WindowSize) {
        self.pty.on_resize(size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is left of `bytes`, arriving `piece` at a time.
    fn sifted(bytes: &[u8], piece: usize) -> Vec<u8> {
        let mut sieve = Sieve::default();
        let mut left = Vec::new();
        for part in bytes.chunks(piece) {
            let mut part = part.to_vec();
            let kept = sieve.sift(&mut part);
            left.extend_from_slice(&part[..kept]);
        }
        left
    }

    #[test]
    fn what_a_program_means_goes_through_as_it_is() {
        let all: Vec<u8> = [
            &b"plain \xe6\x97\xa5 text\r\n\x1b[1;31mred\x1b[m \x1b]0;a title; with one\x07\x1b]4;1;?\x1b\\"[..],
            // An escape left hanging, one after another, a control in the middle of one, a string
            // given up, a device control string with what looks like one in it.
            b"\x1b\x1b]2;x\x18]0;not a string\x1b\n]2;y\x07\x1bP1$r]0;\x1b\\\x1b(]",
            b"\x1b]52;c;aGVsbG8=\x07\xff\xfe\x9d end \x1b",
        ]
        .concat();
        for piece in [1, 2, 3, 7, all.len()] {
            assert_eq!(sifted(&all, piece), all, "in pieces of {piece}");
        }
    }

    #[test]
    fn a_string_too_long_is_cut_off_and_what_follows_it_is_not() {
        for piece in [1, 5, 4096, 1 << 20] {
            let long = [&b"a\x1b]1337;File="[..], &vec![b'x'; 3 << 20], b"\x07b"].concat();
            let left = sifted(&long, piece.max(1000));
            assert_eq!(left.len(), MOST + 5, "in pieces of {piece}");
            assert!(left.starts_with(b"a\x1b]1337;File=xx") && left.ends_with(b"x\x07b"));
        }
        // Its number without end is one too.
        let left = sifted(&[&b"\x1b]"[..], &[b'1'; 9000], b"\x1b\\ok"].concat(), 100);
        assert_eq!(left.len(), 2 + MOST + 4);
        // A text to copy goes whole; one of more than is copied is not one any more.
        let copy = [&b"\x1b]52;c;"[..], &vec![b'Q'; 4 << 20], b"\x07"].concat();
        assert_eq!(sifted(&copy, 65536), copy);
        let left = sifted(&[&b"\x1b]52;c;"[..], &vec![b'Q'; 9 << 20], b"\x07"].concat(), 65536);
        assert!(left.len() <= MOST_COPIED + 8 && left.ends_with(b"Q!\x07"));
    }

    #[test]
    fn a_links_address_is_not_kept_and_its_text_is() {
        assert_eq!(sifted(b"\x1b]8;id=1;http://a.b/c\x1b\\here\x1b]8;;\x1b\\.", 3), b"\x1b]8;\x1b\\here\x1b]8;\x1b\\.");
    }
}
