//! **A bus, spoken to from one thread**: the session bus, on which this host answers the desktop's
//! portal, and the system bus, where logind and RTKit are (`portal`). With the tree's own D-Bus
//! (`notifications`, "the wire").
//!
//! **Nobody is believed for what a message says, only for who sent it.** Anybody on the session bus can
//! send this host a message that calls itself the answer to one of its questions: dbus-daemon passes it
//! on, though nothing was asked of them, and the questions are numbered in a running count. Who sent it
//! is the one thing they cannot choose, as the bus writes that itself. So
//!
//! * an answer counts from whom it was asked: the bus, or the connection that has the name of the service
//!   that was asked, which the bus tells ([`Bus::follow`]). For a service the bus itself may say that it
//!   cannot be asked;
//! * an event counts from the bus, or from such a service;
//! * anything else that is no call is dropped.
//!
//! **And nobody can have it do more than it can bear.** A message is read up to [`LONGEST`] and none sent
//! that is longer; while an answer is waited for, [`KEPT`] calls are kept and the rest refused at once; and a
//! question is given up on when its time is over, however much else arrives: one that the bus itself does not
//! answer with the connection it was put on ([`HEARS`]). What descriptors
//! come with a message are closed, but for the bus's own, and not here, as that may take as long as their sender
//! likes (`closing`). Where more of them wait for it than may, the connection is given up, and the one after it
//! takes none: then the bus refuses whatever has any.
//!
//! **A bus that has gone is come back to when it is there again**, told by the system and by no clock
//! ([`Door`]).

use std::collections::VecDeque;
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::closing;
use crate::notifications::{authenticate, encode, Came, Conn, Header, Msg, Target, BUS, BUS_PATH, CALL, ERROR, NO_REPLY_EXPECTED, R, RETURN, SIGNAL, W};

/// The longest message read whole, and the longest sent. The longest thing asked of this host is a link,
/// and none longer than an argument of a command (128 KiB) could be opened.
pub const LONGEST: usize = 256 * 1024;

/// How many calls are kept while an answer is waited for.
const KEPT: usize = 128;

/// How many of the questions given up on are remembered, whose answers may still come.
const LATE: usize = 32;

/// How long the bus itself has for an answer, and to take what it is sent. It needs a millisecond. Or it hears
/// nothing more of this connection: **what this host has sent and nobody has read yet counts against it**, and
/// from a gigabyte on (a session bus's settings) dbus-daemon reads nothing more from it, for as long as that lies
/// there. Anybody can ask and leave the answers unread. All of that is the connection's, so another is made then.
const HEARS: Duration = Duration::from_secs(5);

/// How many connections to a bus are lost one after the other, each within so long, before the next is
/// made only for a reason from elsewhere ([`Door`]). GNOME has the session bus started again at every
/// logout, and nobody logs in and out within seconds. One that the bus heard no more is none of those,
/// however many there are of them: it has lasted, so there is no more than one in that time.
pub const IN_A_ROW: u32 = 8;
const LASTED: Duration = HEARS;

/// How many descriptors can come at once: no more are sent together (the kernel's `SCM_MAX_FD`). There has to be
/// room for all of them, though the one that is ever asked for comes alone. The kernel closes what it has no
/// room for, and whoever reads waits for that.
const DESCRIPTORS: usize = 253;

/// A message's flag: its receiver is not to be started for it.
pub const NO_AUTO_START: u8 = 2;

/// The error for whoever asks more than is answered.
pub const LIMITS_EXCEEDED: &str = "org.freedesktop.DBus.Error.LimitsExceeded";

/// A question with no answer to go by.
#[derive(Debug)]
pub enum Failed {
    /// Refused, or answered with nonsense: the error's name, or what was wrong.
    Refused(String),
    /// Not in time. The answer is news when it comes ([`Bus::news`]).
    Late,
    /// The connection has gone.
    Gone(io::Error),
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failed::Refused(error) => f.write_str(error),
            Failed::Late => f.write_str("no answer"),
            Failed::Gone(error) => write!(f, "{error}"),
        }
    }
}

impl From<String> for Failed {
    fn from(nonsense: String) -> Failed {
        Failed::Refused(nonsense)
    }
}

/// Sleep until one of these has something -- to read, or for `POLLOUT` room to write, or its end --
/// or `until` has passed; `None` is for as long as it takes. Whether one has.
pub fn wait(fds: &[RawFd], events: libc::c_short, until: Option<Instant>) -> bool {
    polled(&mut fds.iter().map(|&fd| libc::pollfd { fd, events, revents: 0 }).collect::<Vec<_>>(), until)
}

/// The same for one that is read from, and no longer than `over` has its other end, nor than until one of
/// `others` has something: whether there is something to read.
fn wait_unless(over: Option<&UnixStream>, others: &[RawFd], fd: RawFd, until: Option<Instant>) -> bool {
    let of = |fd, events| libc::pollfd { fd, events, revents: 0 };
    let mut set = vec![of(fd, libc::POLLIN)];
    // Of its end alone is it told, and of nothing that comes from there.
    set.extend(over.map(|over| of(over.as_raw_fd(), 0)));
    set.extend(others.iter().map(|&other| of(other, libc::POLLIN)));
    polled(&mut set, until);
    set[0].revents != 0
}

fn polled(set: &mut [libc::pollfd], until: Option<Instant>) -> bool {
    loop {
        let patience = match until.map(|until| until.saturating_duration_since(Instant::now())) {
            None => -1,
            Some(Duration::ZERO) => 0,
            Some(left) => left.as_millis().saturating_add(1).min(i32::MAX as u128) as libc::c_int,
        };
        // SAFETY: `set` is this many descriptors, each open for as long as its owner, who calls this.
        let ready = unsafe { libc::poll(set.as_mut_ptr(), set.len() as libc::nfds_t, patience) };
        if ready >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return ready > 0;
        }
    }
}

/// Read from a stream, with the descriptors that come. None is left open in a program that this host starts.
pub fn with_descriptors(stream: &UnixStream, buffer: &mut [u8]) -> io::Result<(usize, Vec<Came>)> {
    let mut part = libc::iovec { iov_base: buffer.as_mut_ptr().cast(), iov_len: buffer.len() };
    // The one header there can be and what it says, aligned as it wants.
    let mut control = [0u64; 2 + (DESCRIPTORS * size_of::<RawFd>()).div_ceil(size_of::<u64>())];
    // SAFETY: a zeroed msghdr is valid, and is filled in below.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut part;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = size_of_val(&control) as _;
    // SAFETY: every pointer in `message` is to a buffer above that outlives the call.
    let read = unsafe { libc::recvmsg(stream.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC) };
    if read < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut descriptors = Vec::new();
    // SAFETY: the headers that the kernel wrote into `control`, found by its own macros, each read as
    // far as it says; and the descriptors in them are new ones, that nobody else has.
    unsafe {
        let mut at = libc::CMSG_FIRSTHDR(&message);
        while !at.is_null() {
            let header = &*at;
            if (header.cmsg_level, header.cmsg_type) == (libc::SOL_SOCKET, libc::SCM_RIGHTS) {
                let first = libc::CMSG_DATA(at).cast::<RawFd>();
                let how_many = (header.cmsg_len as usize).saturating_sub(first as usize - at as usize) / size_of::<RawFd>();
                descriptors.extend((0..how_many).map(|n| Came::new(OwnedFd::from_raw_fd(first.add(n).read_unaligned()), closing::later)));
            }
            at = libc::CMSG_NXTHDR(&message, at);
        }
    }
    Ok((read as usize, descriptors))
}

/// A question's receiver: who -- the bus, or a name that is followed -- which object, which interface.
#[derive(Clone, Copy)]
pub struct To<'a>(pub &'static str, pub &'a str, pub &'a str);

/// The bus itself.
pub const THE_BUS: To<'static> = To(BUS, BUS_PATH, BUS);

/// One string, as a message's body.
pub fn text(value: &str) -> W {
    let mut w = W::default();
    w.s(value);
    w
}

/// The reader for a message's body, where it holds what was asked for.
pub fn holding<'a>(m: &'a Msg, signature: &str) -> Result<R<'a>, String> {
    if m.cut {
        Err(format!("a message of more than {LONGEST} bytes"))
    } else if m.signature == signature {
        Ok(R::new(&m.body, m.big))
    } else {
        Err(format!("{:?} where {signature:?} was expected", m.signature))
    }
}

/// What a message that has arrived is to this host.
#[derive(Debug)]
pub enum Heard {
    /// Nothing that anybody has to see to: an event, seen to already ([`Bus::news`]), or what counts for
    /// nothing at all.
    Nothing,
    /// A call, from a connection that the bus names.
    Call(Msg),
    /// The answer to a question that was [`Bus::put`], by its number.
    Answer(u32, Msg),
}

/// A name on the bus, and who has it.
struct Followed {
    name: &'static str,
    owner: Option<String>,
    /// Whether anybody has had it since this bus was opened.
    seen: bool,
    /// Whether it changing hands is news, and what its owner tells of.
    news: bool,
}

/// A question that was put, and not answered yet.
struct Question {
    serial: u32,
    /// Who was asked: the bus, or a name that is followed.
    of: &'static str,
    /// Nobody waits for the answer any more. It is news when it comes: they can say now.
    late: bool,
}

pub struct Bus {
    /// Or why there is none.
    conn: Result<Conn, io::Error>,
    /// Whether the bus was told that this connection takes descriptors.
    pub takes_descriptors: bool,
    /// It was given up, for more of them than can be closed.
    flooded: bool,
    /// No answer is waited for any longer once this has no other end.
    pub over: Option<Arc<UnixStream>>,
    /// Nor while one of these has something to be read: for whoever would go by that sooner than by the
    /// answer.
    pub unless: Vec<RawFd>,
    serial: u32,
    /// This connection's own name.
    me: String,
    /// Which bus it is, of all there ever were: a name is somebody else's on another.
    pub id: String,
    followed: Vec<Followed>,
    /// Oldest first.
    questions: VecDeque<Question>,
    /// What arrived while an answer was waited for, in order.
    kept: VecDeque<Heard>,
    /// This connection lets go of a name, by itself.
    lets_go: bool,
    /// Who has last taken one from it that it had not let go of. For whoever sees why to put back.
    pub robbed_by: Option<String>,
    /// Something has changed that this was asked to tell of. For whoever acts on it to put back.
    pub news: bool,
    /// [`HEARS`], but where a test has less time.
    hears: Duration,
}

impl Bus {
    /// Say hello: until `until`, as for [`Bus::ask`].
    pub fn open(conn: Conn, takes_descriptors: bool, until: Option<Instant>, over: Option<Arc<UnixStream>>) -> Result<Bus, Failed> {
        // Read for as much as is there, and waited for only in `wait`.
        conn.stream.set_nonblocking(true).map_err(Failed::Gone)?;
        let mut bus = Bus::on(Ok(conn), String::new());
        (bus.over, bus.takes_descriptors) = (over, takes_descriptors);
        let hello = bus.ask(THE_BUS, "Hello", "", W::default(), until)?;
        bus.me = holding(&hello, "s")?.s()?;
        let id = bus.ask(THE_BUS, "GetId", "", W::default(), until)?;
        bus.id = holding(&id, "s")?.s()?;
        Ok(bus)
    }

    /// None at all: whatever is asked of it fails at once.
    pub fn none() -> Bus {
        Bus::on(Err(io::ErrorKind::NotConnected.into()), String::new())
    }

    fn on(conn: Result<Conn, io::Error>, me: String) -> Bus {
        Bus {
            conn: conn.map(|conn| conn.reading_at_most(LONGEST).reading_by(with_descriptors)),
            takes_descriptors: true,
            flooded: false,
            over: None,
            unless: Vec::new(),
            serial: 0,
            me,
            id: String::new(),
            followed: Vec::new(),
            questions: VecDeque::new(),
            kept: VecDeque::new(),
            lets_go: false,
            robbed_by: None,
            news: false,
            hears: HEARS,
        }
    }

    /// Why there is no connection, where there is none (any more).
    pub fn gone(&self) -> Option<&io::Error> {
        self.conn.as_ref().err()
    }

    /// And there is still none, or none any more, for this.
    pub fn is_gone_for(&mut self, why: io::Error) {
        if let Ok(Conn { stream, .. }) = std::mem::replace(&mut self.conn, Err(why)) {
            // At once for the other end. What it still has to be read may have descriptors too.
            let _ = stream.shutdown(std::net::Shutdown::Both);
            closing::later(stream.into());
        }
    }

    pub fn fd(&self) -> Option<RawFd> {
        self.conn.as_ref().ok().map(|conn| conn.stream.as_raw_fd())
    }

    /// Whether a connection's name is this one's.
    pub fn is_me(&self, name: &str) -> bool {
        name == self.me
    }

    /// Ask to be told of events. Only those of the bus, or of a name that is followed, count.
    pub fn listen(&mut self, rule: &str, until: Option<Instant>) -> Result<(), Failed> {
        self.ask(THE_BUS, "AddMatch", "s", text(rule), until).map(|_| ())
    }

    /// **Know who has a name**, from now on: whose answers and events count as its. The bus says it when
    /// asked, and again each time it changes, before anything that its new owner sends. With `news`,
    /// those are news ([`Bus::news`]).
    pub fn follow(&mut self, name: &'static str, news: bool, until: Option<Instant>) -> Result<(), Failed> {
        self.followed.push(Followed { name, owner: None, seen: false, news });
        self.listen(&format!("type='signal',sender='{BUS}',member='NameOwnerChanged',arg0='{name}'"), until)?;
        self.ask_owner(name, until)
    }

    /// Ask who has a name that is followed.
    pub fn ask_owner(&mut self, name: &'static str, until: Option<Instant>) -> Result<(), Failed> {
        let owner = match self.ask(THE_BUS, "GetNameOwner", "s", text(name), until) {
            Ok(m) => Some(holding(&m, "s")?.s()?),
            // Nobody: the only thing it is refused for.
            Err(Failed::Refused(_)) => None,
            Err(failed) => return Err(failed),
        };
        self.now_has(name, owner);
        Ok(())
    }

    fn now_has(&mut self, name: &str, owner: Option<String>) {
        if let Some(followed) = self.followed.iter_mut().find(|followed| followed.name == name) {
            followed.seen |= owner.is_some();
            followed.owner = owner;
        }
    }

    /// Who has a name that is followed: that connection's own.
    pub fn owner(&self, name: &str) -> Option<&str> {
        self.followed.iter().find(|followed| followed.name == name)?.owner.as_deref()
    }

    /// Whether anybody has had it since this bus was opened.
    pub fn seen(&self, name: &str) -> bool {
        self.followed.iter().any(|followed| followed.name == name && followed.seen)
    }

    /// Whether this connection has it.
    pub fn has(&self, name: &str) -> bool {
        self.owner(name).is_some_and(|owner| self.is_me(owner))
    }

    /// Ask for a name that is followed, with these flags. Whether this connection has it now.
    pub fn request(&mut self, name: &'static str, flags: u32) -> Result<bool, Failed> {
        self.lets_go = false;
        let mut w = text(name);
        w.u(flags);
        let answer = self.ask(THE_BUS, "RequestName", "su", w, None)?;
        // 1: it has; 4: it had it already.
        if matches!(holding(&answer, "u")?.u32()?, 1 | 4) {
            // The bus says so in an event too, and no bus says in which order.
            self.now_has(name, Some(self.me.clone()));
        }
        Ok(self.has(name))
    }

    /// Let go of it. Everything sent before this has reached the bus when it answers.
    pub fn release(&mut self, name: &'static str) {
        self.lets_go = true;
        if self.ask(THE_BUS, "ReleaseName", "s", text(name), None).is_ok() && self.has(name) {
            self.now_has(name, None);
        }
    }

    fn next_serial(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1).max(1);
        self.serial
    }

    /// All of it, waiting for room until `until`, or for as long as the bus has ([`HEARS`]). Given up on, it may
    /// be half a message, and then the connection is of no more use: it is gone.
    fn write(&mut self, message: &[u8], until: Option<Instant>) -> io::Result<()> {
        // The bus closes the connection of whoever sends what it cannot carry. All that is sent is made
        // short before it comes here; this is so that no oversight costs the connection.
        if message.len() > LONGEST {
            log::error!("a message of {} bytes was to be sent on the bus, and was not", message.len());
            return Err(io::ErrorKind::InvalidData.into());
        }
        let until = until.unwrap_or_else(|| Instant::now() + self.hears);
        let conn = self.conn.as_ref().map_err(the_same)?;
        let mut left = message;
        while !left.is_empty() {
            match (&conn.stream).write(left) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => left = &left[n..],
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if !wait(&[conn.stream.as_raw_fd()], libc::POLLOUT, Some(until)) {
                        self.is_gone_for(io::Error::new(io::ErrorKind::TimedOut, "the bus took nothing more on it"));
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Send what is no question: an answer, or a signal. Whether it was sent: what is no longer than
    /// [`LONGEST`] is, unless the connection has gone, which reading from it says next.
    pub fn tell(&mut self, kind: u8, header: &Header, signature: &str, body: &W) -> bool {
        let serial = self.next_serial();
        self.write(&encode(kind, NO_REPLY_EXPECTED, serial, header, signature, &body.b), None).is_ok()
    }

    /// Put a question, with these flags, and go on. The number its answer comes under
    /// ([`Heard::Answer`]).
    pub fn put(&mut self, to: To, member: &str, signature: &str, body: &W, flags: u8, until: Option<Instant>) -> Result<u32, Failed> {
        let serial = self.next_serial();
        let To(of, path, interface) = to;
        let header = Header { path: Some(path), interface: Some(interface), member: Some(member), destination: Some(of), ..Header::default() };
        self.write(&encode(CALL, flags, serial, &header, signature, &body.b), until).map_err(Failed::Gone)?;
        self.questions.push_back(Question { serial, of, late: false });
        Ok(serial)
    }

    /// Nobody wants the answer to this question any more, and it is no news either.
    pub fn forget(&mut self, serial: u32) {
        self.questions.retain(|question| question.serial != serial);
    }

    /// Ask, and wait for the answer: until `until`, but not beyond the end of `over`. With no such time it is the
    /// bus itself that is asked, without which there is nothing to do here at all: if that has given no answer
    /// in the time it has ([`HEARS`]), the connection is gone. What else arrives meanwhile is kept.
    pub fn ask(&mut self, to: To, member: &str, signature: &str, body: W, until: Option<Instant>) -> Result<Msg, Failed> {
        let serial = self.put(to, member, signature, &body, NO_AUTO_START, until)?;
        let (end, for_the_bus) = (until.unwrap_or_else(|| Instant::now() + self.hears), until.is_none());
        // Looked at between any two messages: there may be no end of them.
        while Instant::now() < end {
            match self.hear().map_err(Failed::Gone)? {
                None if self.fd().is_some_and(|fd| wait_unless(self.over.as_deref(), &self.unless, fd, Some(end))) => {}
                None => break,
                Some(Heard::Nothing) => {}
                Some(Heard::Answer(to, m)) if to == serial => {
                    return if m.kind == ERROR { Err(Failed::Refused(m.error.unwrap_or_default())) } else { Ok(m) };
                }
                Some(Heard::Call(m)) if self.kept.len() >= KEPT => self.refuse(&m),
                Some(heard) => self.kept.push_back(heard),
            }
        }
        if for_the_bus && Instant::now() >= end {
            let silent = || io::Error::new(io::ErrorKind::TimedOut, "the bus gave no answer on it");
            self.is_gone_for(silent());
            return Err(Failed::Gone(silent()));
        }
        if let Some(question) = self.questions.iter_mut().find(|question| question.serial == serial) {
            question.late = true;
        }
        if self.questions.iter().filter(|question| question.late).count() > LATE {
            if let Some(oldest) = self.questions.iter().position(|question| question.late) {
                self.questions.remove(oldest);
            }
        }
        Err(Failed::Late)
    }

    /// Too many calls at once: this one is not looked at.
    fn refuse(&mut self, m: &Msg) {
        if m.flags & NO_REPLY_EXPECTED == 0 {
            let header = Header { reply_serial: Some(m.serial), destination: m.sender.as_deref(), error: Some(LIMITS_EXCEEDED), ..Header::default() };
            self.tell(ERROR, &header, "s", &text("Too many calls at once"));
        }
    }

    /// The next thing that has arrived, if something has: kept from before, or just now. Never waits.
    pub fn next(&mut self) -> io::Result<Option<Heard>> {
        match self.kept.pop_front() {
            Some(heard) => Ok(Some(heard)),
            None => self.hear(),
        }
    }

    /// One message, and what it is by who sent it.
    fn hear(&mut self) -> io::Result<Option<Heard>> {
        if self.takes_descriptors && self.conn.is_ok() && closing::behind() {
            self.flooded = true;
            self.is_gone_for(io::Error::other("more descriptors came on it than can be closed"));
        }
        let next = self.conn.as_mut().map_err(|gone| the_same(gone))?.next();
        let mut m = match next {
            Ok(Some(m)) => m,
            Ok(None) => return Ok(None),
            Err(gone) => {
                let said = the_same(&gone);
                self.is_gone_for(gone);
                return Err(said);
            }
        };
        if !m.from_the_bus() {
            // Nothing is asked for here with one.
            m.descriptors.clear();
        }
        Ok(Some(match m.kind {
            // The bus names every connection so, and nothing else.
            CALL if m.sender.as_deref().is_some_and(|sender| sender.starts_with(':')) => Heard::Call(m),
            RETURN | ERROR => self.answered(m),
            SIGNAL => {
                self.told(&m);
                Heard::Nothing
            }
            _ => Heard::Nothing,
        }))
    }

    /// A message that calls itself an answer. One that does not count leaves its question open.
    fn answered(&mut self, m: Msg) -> Heard {
        let Some(at) = self.questions.iter().position(|question| m.reply_serial == Some(question.serial)) else { return Heard::Nothing };
        let of = self.questions[at].of;
        let counts = if m.from_the_bus() {
            // For a service it says only that there is none, or that it went without an answer.
            of == BUS || m.kind == ERROR
        } else {
            m.sender.is_some() && m.sender.as_deref() == self.owner(of)
        };
        if !counts {
            return Heard::Nothing;
        }
        match self.questions.remove(at) {
            Some(question) if !question.late => Heard::Answer(question.serial, m),
            _ => {
                self.news |= self.followed.iter().any(|followed| followed.name == of && followed.news);
                Heard::Nothing
            }
        }
    }

    /// A signal.
    fn told(&mut self, m: &Msg) {
        if !m.from_the_bus() {
            // What a service was asked to tell of. (Anybody can send this connection a signal.)
            self.news |= m.sender.is_some() && self.followed.iter().any(|followed| followed.news && followed.owner == m.sender);
            return;
        }
        if m.interface.as_deref() != Some(BUS) || m.member.as_deref() != Some("NameOwnerChanged") {
            return;
        }
        let read = || -> Result<(String, String, String), String> {
            let mut r = holding(m, "sss")?;
            Ok((r.s()?, r.s()?, r.s()?))
        };
        let Ok((name, was, is)) = read() else { return };
        // What this host did itself is no news: taking a name, or letting go of it.
        let own = self.is_me(&is) || (self.is_me(&was) && is.is_empty());
        self.news |= !own && self.followed.iter().any(|followed| followed.name == name && followed.news);
        if self.is_me(&was) && !std::mem::take(&mut self.lets_go) && !is.is_empty() {
            self.robbed_by = Some(is.clone());
        }
        self.now_has(&name, Some(is).filter(|is| !is.is_empty()));
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        self.is_gone_for(io::ErrorKind::NotConnected.into());
    }
}

fn the_same(e: &io::Error) -> io::Error {
    io::Error::new(e.kind(), e.to_string())
}

// --- the way to one ---

/// Goes to a bus: with descriptors or without, and given what says whether its word is waited for any longer
/// (`notifications::authenticate`).
pub type Connect = Box<dyn FnMut(bool, &dyn Fn(&UnixStream) -> bool) -> io::Result<Conn> + Send>;

/// **The way to a bus, which may be away for a while.**
///
/// A connection that is lost is made again at once. Where there is no socket to connect to nothing is tried
/// before there is a reason to: it is made, of which the system tells ([`Appearing`]), or whoever has this
/// knows of another ([`Door::knock`]). One whose socket stays while the bus is started again, as systemd has
/// it, lets this connect, and answers when it is there: that is waited for.
///
/// So no clock runs. **And a bus that hangs up on this host over and over**, each time within [`LASTED`],
/// has it make [`IN_A_ROW`] connections, one after the other; then none, until something happens; and for
/// each such thing as many again.
pub struct Door {
    connect: Connect,
    /// Where its socket is, if that is a place.
    paths: Vec<PathBuf>,
    /// Whether its connections take descriptors: but for one after another that was flooded with them, whatever
    /// has become of those by then, so that nobody has this host lose one connection after the other; and none
    /// takes any while more of them wait to be closed than may.
    descriptors: bool,
    flooded: bool,
    /// What each connection begins with.
    start: fn(&mut Bus, Option<Instant>) -> Result<(), Failed>,
    /// As for a [`Bus`].
    pub over: Option<Arc<UnixStream>>,
    /// Whether there is a reason to try, which nobody has tried for.
    due: bool,
    /// When that was done last.
    tried: Instant,
    /// Whether it led to a connection, which is not known to be lost.
    open: bool,
    /// How many were lost before it, one after the other.
    lost: u32,
    appearing: Option<Appearing>,
}

impl Door {
    pub fn new(connect: Connect, paths: Vec<PathBuf>, descriptors: bool, start: fn(&mut Bus, Option<Instant>) -> Result<(), Failed>) -> Door {
        Door { connect, paths, descriptors, flooded: false, start, over: None, due: true, tried: Instant::now(), open: false, lost: 0, appearing: None }
    }

    /// The way to whichever of these is there, with descriptors or without.
    pub fn to(targets: Vec<Target>, descriptors: bool, start: fn(&mut Bus, Option<Instant>) -> Result<(), Failed>) -> Door {
        let place = |target: &Target| match target {
            Target::Path(path) => Some(path.clone()),
            Target::Abstract(_) => None,
        };
        let paths = targets.iter().filter_map(place).collect();
        let connect = move |takes_them, more: &dyn Fn(&UnixStream) -> bool| {
            Conn::first_of(&targets, |stream| {
                stream.set_nonblocking(true)?;
                authenticate(stream, takes_them, more)
            })
        };
        Door::new(Box::new(connect), paths, descriptors, start)
    }

    /// Something has happened, for which it is worth trying (again).
    pub fn knock(&mut self) {
        self.due = true;
        self.lost = 0;
    }

    /// Whether there is a reason to try.
    pub fn is_due(&self) -> bool {
        self.due
    }

    /// A connection to it, which is waited for until `until`. Where there is no bus, whatever becomes of its
    /// socket from here on is a reason to try again.
    pub fn open(&mut self, until: Option<Instant>) -> Result<Bus, Failed> {
        self.due = false;
        self.tried = Instant::now();
        // Before the try, so that nothing falls between the two.
        self.appearing = Appearing::at(&self.paths).map_err(|e| log::warn!("a bus's coming back will not be told of here ({e})")).ok().flatten();
        let over = self.over.clone();
        let takes_them = self.descriptors && !self.flooded && !closing::behind();
        let opened = (self.connect)(takes_them, &|stream| wait_unless(over.as_deref(), &[], stream.as_raw_fd(), until)).map_err(Failed::Gone);
        let opened = opened.and_then(|conn| {
            let mut bus = Bus::open(conn, takes_them, until, self.over.clone())?;
            (self.start)(&mut bus, until)?;
            Ok(bus)
        });
        self.open = opened.is_ok();
        match &opened {
            // Its socket is of no interest now; but for the last in a row, after which nothing is tried.
            Ok(_) if self.lost + 1 < IN_A_ROW => self.appearing = None,
            Ok(_) => {}
            // No socket, or nobody who listens on it.
            Err(Failed::Gone(e)) if [io::ErrorKind::NotFound, io::ErrorKind::ConnectionRefused].contains(&e.kind()) => {}
            Err(_) => self.has_lost_one(),
        }
        opened
    }

    fn has_lost_one(&mut self) {
        self.lost = if self.tried.elapsed() < LASTED { self.lost + 1 } else { 1 };
        self.due = self.lost < IN_A_ROW;
    }

    /// There is no connection (any more). Whether there was one, this, which is lost now: once for each.
    pub fn is_lost(&mut self, bus: &Bus) -> bool {
        let lost = std::mem::replace(&mut self.open, false);
        if lost {
            self.flooded = bus.flooded;
            self.has_lost_one();
        }
        lost
    }

    /// What tells of its socket, for whoever sleeps to be woken by.
    pub fn fd(&self) -> Option<RawFd> {
        self.appearing.as_ref().map(|appearing| appearing.folders.fd())
    }

    /// Whether that has told: then there is a reason to try.
    pub fn listen(&mut self) -> bool {
        let told = self.appearing.as_ref().is_some_and(Appearing::told);
        if told {
            self.knock();
        }
        // It has done what it is for; and so has that of the last connection in a row, which has lasted.
        if told || (self.open && self.tried.elapsed() >= LASTED) {
            self.appearing = None;
        }
        told
    }
}

/// **Who tells when a socket is made at one of these places**: the system, of whatever happens in the
/// folders on the way there. A bus makes its socket, listens on it, and then gives it its mode, or its time:
/// it is told of at both ends of that, and who comes too soon after the first comes again after the second.
/// (Seen of dbus-daemon 1.16.2 and of systemd 259 on 2026-12-23. One that did neither after it listens
/// could be missed, until the next reason to try.)
struct Appearing {
    folders: Folders,
    /// Each name that is looked for, with the number of the folder it would be in.
    looked_for: Vec<(i32, OsString)>,
}

impl Appearing {
    /// `None`, where there is no place to look at.
    fn at(paths: &[PathBuf]) -> io::Result<Option<Appearing>> {
        if paths.is_empty() {
            return Ok(None);
        }
        let folders = Folders::new()?;
        let mut looked_for = Vec::new();
        for path in paths {
            // From the root on, each before the next is looked at: one that is not there yet is told of by
            // the one before it. (The first is in none.)
            let mut folder = PathBuf::new();
            for name in path.components() {
                if let Some(number) = folders.watch(&folder, libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_ATTRIB) {
                    looked_for.push((number, name.as_os_str().to_os_string()));
                }
                folder.push(name);
            }
        }
        Ok(Some(Appearing { folders, looked_for }))
    }

    /// Whether it has told of any of them. What else happens in those folders is passed over, so much of it
    /// at a time.
    fn told(&self) -> bool {
        let mut told = false;
        self.folders.each(|folder, what, name| {
            told |= what & Folders::LOST_SIGHT != 0 || self.looked_for.iter().any(|(its, wanted)| *its == folder && wanted == name);
        });
        told
    }
}

/// **What happens in folders, as the system tells it** (inotify), for whoever sleeps to be woken by.
pub struct Folders(File);

impl Folders {
    /// One of them is not there any more; or more has happened than was told.
    pub const LOST_SIGHT: u32 = libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED | libc::IN_UNMOUNT | libc::IN_Q_OVERFLOW;

    pub fn new() -> io::Result<Folders> {
        // SAFETY: no memory is touched, and what comes of it is a new descriptor that nobody else has.
        unsafe {
            let inotify = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
            if inotify < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Folders(File::from(OwnedFd::from_raw_fd(inotify))))
        }
    }

    pub fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }

    /// Be told of these `events` in a folder, and of its own end. The number it is told of by, if there is
    /// such a folder.
    pub fn watch(&self, folder: &Path, events: u32) -> Option<i32> {
        let at = CString::new(folder.as_os_str().as_bytes()).ok()?;
        let events = events | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_ONLYDIR;
        // SAFETY: a descriptor that this holds, and a text that ends, which is only read.
        let number = unsafe { libc::inotify_add_watch(self.fd(), at.as_ptr(), events) };
        (number >= 0).then_some(number)
    }

    /// What has happened, so much of it at a time: in which folder, what, and to which name there.
    pub fn each(&self, mut told: impl FnMut(i32, u32, &OsStr)) {
        let mut events = [0; 4096];
        let read = (&self.0).read(&mut events).unwrap_or(0);
        let mut left = &events[..read];
        // The folder, what, a number that says nothing here, how long the name is, and the name.
        while let Some((&head, rest)) = left.split_first_chunk::<16>() {
            let number = |n: usize| u32::from_ne_bytes([head[4 * n], head[4 * n + 1], head[4 * n + 2], head[4 * n + 3]]);
            let (name, others) = rest.split_at(rest.len().min(number(3) as usize));
            told(number(0) as i32, number(1), OsStr::from_bytes(name.split(|b| *b == 0).next().unwrap_or_default()));
            left = others;
        }
    }
}

/// Connect to a socket, or not, without waiting for whoever listens on it: `WouldBlock`, where so many wait
/// for that one already as it lets.
pub fn connect_at_once(to: &Target) -> io::Result<UnixStream> {
    let (address, length) = address_of(to)?;
    // SAFETY: a new descriptor that nobody else has; and an address, read for as long as it is.
    unsafe {
        let socket = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0);
        if socket < 0 {
            return Err(io::Error::last_os_error());
        }
        let stream = UnixStream::from(OwnedFd::from_raw_fd(socket));
        if libc::connect(socket, (&raw const address).cast(), length) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(stream)
    }
}

/// A socket's address as the kernel takes it, and how long that is.
fn address_of(target: &Target) -> io::Result<(libc::sockaddr_un, libc::socklen_t)> {
    // An abstract one begins with a zero, which no path has.
    let (first, name) = match target {
        Target::Path(path) => (0, path.as_os_str().as_bytes()),
        Target::Abstract(name) => (1, &name[..]),
    };
    // SAFETY: an address is made of numbers alone, for each of which zero will do.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as _;
    // A path has a zero after it.
    if first + name.len() >= address.sun_path.len() || (first == 0 && (name.is_empty() || name.contains(&0))) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for (to, from) in address.sun_path[first..].iter_mut().zip(name) {
        *to = *from as _;
    }
    let length = std::mem::offset_of!(libc::sockaddr_un, sun_path) + name.len() + 1;
    Ok((address, length as _))
}

/// The other end of a [`Bus`], for a test to play.
#[cfg(test)]
pub mod played {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// A connection that has said its hello, and is `:1.1`, and the bus.
    pub fn bus() -> (Bus, Conn) {
        let (ours, theirs) = pair();
        (Bus::on(Ok(ours), ":1.1".into()), theirs)
    }

    /// The two ends of a connection.
    pub fn pair() -> (Conn, Conn) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        theirs.set_nonblocking(true).unwrap();
        (Conn::over(ours), Conn::over(theirs))
    }

    /// A message from `sender`, sent by its end of the connection.
    pub fn says(bus: &Conn, sender: &str, kind: u8, header: Header, signature: &str, body: &W) {
        let message = encode(kind, 0, 7, &Header { sender: Some(sender), ..header }, signature, &body.b);
        (&bus.stream).write_all(&message).unwrap();
    }

    /// An answer to the question numbered `to`.
    pub fn answers(bus: &Conn, sender: &str, to: u32, signature: &str, body: &W) {
        says(bus, sender, RETURN, Header { reply_serial: Some(to), ..Header::default() }, signature, body);
    }

    /// That a name has changed hands.
    pub fn changes_hands(bus: &Conn, sender: &str, name: &str, was: &str, is: &str) {
        let mut w = text(name);
        w.s(was);
        w.s(is);
        says(bus, sender, SIGNAL, Header { path: Some(BUS_PATH), interface: Some(BUS), member: Some("NameOwnerChanged"), ..Header::default() }, "sss", &w);
    }

    /// Send this as a bus does what comes with descriptors: by itself, they with the first of it.
    pub fn sends_with(bus: &Conn, message: &[u8], descriptors: &[RawFd]) {
        hands_over(&bus.stream, message, descriptors).unwrap();
    }

    /// The same on any stream.
    pub fn hands_over(stream: &UnixStream, message: &[u8], descriptors: &[RawFd]) -> io::Result<()> {
        let mut part = libc::iovec { iov_base: message.as_ptr().cast_mut().cast(), iov_len: message.len() };
        let mut control = [0u64; 2 + DESCRIPTORS.div_ceil(2)];
        // SAFETY: as in `with_descriptors`, the other way: one header is written, and what it says, into
        // `control`, which has the room.
        let sent = unsafe {
            let size = size_of_val(descriptors) as u32;
            assert!(libc::CMSG_SPACE(size) as usize <= size_of_val(&control));
            let mut out: libc::msghdr = std::mem::zeroed();
            out.msg_iov = &mut part;
            out.msg_iovlen = 1;
            out.msg_control = control.as_mut_ptr().cast();
            out.msg_controllen = libc::CMSG_SPACE(size) as _;
            let header = libc::CMSG_FIRSTHDR(&out);
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = libc::CMSG_LEN(size) as _;
            std::ptr::copy_nonoverlapping(descriptors.as_ptr().cast::<u8>(), libc::CMSG_DATA(header), size as usize);
            libc::sendmsg(stream.as_raw_fd(), &out, 0)
        };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        assert_eq!(sent, message.len() as isize);
        Ok(())
    }

    /// The bus's answer to the question numbered `to`, with a descriptor.
    pub fn answers_with(bus: &Conn, to: u32, signature: &str, body: &W, descriptor: RawFd) {
        let header = Header { sender: Some(BUS), reply_serial: Some(to), ..Header::default() };
        sends_with(bus, &encode(RETURN, 0, 7, &header, signature, &body.b), &[descriptor]);
    }

    /// A folder of a test's own, for real sockets.
    pub struct Place(pub PathBuf);

    impl Place {
        pub fn new(name: &str) -> Place {
            // Where this user's sockets are: a display's counts only where it is this user's, and a folder for
            // temporary files can be on a share that makes every file as somebody else.
            let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|at| at.is_dir());
            let place = runtime.unwrap_or_else(std::env::temp_dir).join(format!("host-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&place);
            Place(place)
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Somebody who has made a socket and does not listen on it yet.
    pub struct Starting(OwnedFd);

    impl Starting {
        pub fn new(at: &Path) -> Starting {
            let (address, length) = address_of(&Target::Path(at.to_path_buf())).unwrap_or_else(|_| panic!("{at:?} is too long for a socket"));
            // SAFETY: as in `connect_at_once`.
            unsafe {
                let socket = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
                assert!(socket >= 0);
                let socket = OwnedFd::from_raw_fd(socket);
                assert_eq!(libc::bind(socket.as_raw_fd(), (&raw const address).cast(), length), 0, "{}", io::Error::last_os_error());
                Starting(socket)
            }
        }

        pub fn listens(self) -> UnixListener {
            // SAFETY: a socket that this has.
            assert_eq!(unsafe { libc::listen(self.0.as_raw_fd(), 64) }, 0);
            self.0.into()
        }
    }

    /// The number the next question will have.
    pub fn next_question(bus: &Bus) -> u32 {
        bus.serial + 1
    }

    /// With a name followed, that `owner` has.
    pub fn following(bus: &mut Bus, name: &'static str, news: bool, owner: Option<&str>) {
        bus.followed.push(Followed { name, owner: None, seen: false, news });
        bus.now_has(name, owner.map(str::to_string));
    }
}

#[cfg(test)]
mod tests {
    use super::played::*;
    use super::*;

    const SERVICE: &str = "org.example.Service";
    const IT: To = To(SERVICE, "/", "org.example.Service");

    fn number(n: u32) -> W {
        let mut w = W::default();
        w.u(n);
        w
    }

    fn soon() -> Option<Instant> {
        Some(Instant::now() + Duration::from_millis(300))
    }

    fn error(to: u32) -> Header<'static> {
        Header { reply_serial: Some(to), error: Some("org.freedesktop.DBus.Error.ServiceUnknown"), ..Header::default() }
    }

    #[test]
    fn an_answer_counts_only_from_whom_it_was_asked() {
        let read = |m: Result<Msg, Failed>| m.map(|m| holding(&m, "u").unwrap().u32().unwrap());
        // Asked of the bus: anybody else's is passed over, whatever name they have, and the bus's taken.
        let (mut bus, theirs) = bus();
        following(&mut bus, SERVICE, false, Some(":1.5"));
        let next = next_question(&bus);
        for forger in [":1.9", ":1.5", ":1.1", SERVICE, "org.freedesktop.DBus.Local"] {
            answers(&theirs, forger, next, "u", &number(666));
            says(&theirs, forger, ERROR, error(next), "s", &text("no"));
        }
        answers(&theirs, BUS, next, "u", &number(7));
        assert_eq!(read(bus.ask(THE_BUS, "Number", "", W::default(), soon())).unwrap(), 7);
        // Theirs alone, and it was never answered.
        answers(&theirs, ":1.9", next_question(&bus), "u", &number(666));
        assert!(matches!(bus.ask(THE_BUS, "Number", "", W::default(), soon()), Err(Failed::Late)));

        // Asked of a service: the connection that has its name, and not the bus in its place.
        let next = next_question(&bus);
        answers(&theirs, ":1.9", next, "u", &number(666));
        answers(&theirs, BUS, next, "u", &number(666));
        answers(&theirs, ":1.5", next, "u", &number(8));
        assert_eq!(read(bus.ask(IT, "Number", "", W::default(), soon())).unwrap(), 8);
        // But for the bus's word that it could not be asked.
        let next = next_question(&bus);
        says(&theirs, ":1.9", ERROR, error(next), "s", &text("no"));
        says(&theirs, BUS, ERROR, error(next), "s", &text("gone"));
        assert!(matches!(bus.ask(IT, "Number", "", W::default(), soon()), Err(Failed::Refused(e)) if e == error(0).error.unwrap()));

        // It changes hands while it is asked, which the bus says before anything its new owner does.
        // Nobody else can say so.
        let next = next_question(&bus);
        changes_hands(&theirs, ":1.9", SERVICE, ":1.5", ":1.9");
        answers(&theirs, ":1.9", next, "u", &number(666));
        changes_hands(&theirs, BUS, SERVICE, ":1.5", ":1.6");
        answers(&theirs, ":1.5", next, "u", &number(666));
        answers(&theirs, ":1.6", next, "u", &number(9));
        assert_eq!(read(bus.ask(IT, "Number", "", W::default(), soon())).unwrap(), 9);
        // With nobody there, nobody's.
        changes_hands(&theirs, BUS, SERVICE, ":1.6", "");
        answers(&theirs, ":1.6", next_question(&bus), "u", &number(666));
        assert!(matches!(bus.ask(IT, "Number", "", W::default(), soon()), Err(Failed::Late)));
        assert!(bus.owner(SERVICE).is_none() && bus.seen(SERVICE));
    }

    #[test]
    fn an_event_is_news_only_from_who_was_asked_to_tell() {
        let (mut bus, theirs) = bus();
        following(&mut bus, SERVICE, true, Some(":1.5"));
        following(&mut bus, "org.example.Quiet", false, Some(":1.6"));
        let signal = |sender: &str, member| says(&theirs, sender, SIGNAL, Header { interface: Some(BUS), member: Some(member), ..Header::default() }, "", &W::default());
        let mut news = |send: &dyn Fn()| {
            send();
            while let Some(heard) = bus.next().unwrap() {
                assert!(matches!(heard, Heard::Nothing), "{heard:?}");
            }
            (std::mem::take(&mut bus.news), bus.owner(SERVICE).map(str::to_string))
        };
        let of = |owner: &str| Some(owner.to_string());
        assert_eq!(news(&|| signal(":1.5", "Changed")), (true, of(":1.5")));
        for nobody in [":1.6", ":1.9", BUS, SERVICE] {
            assert_eq!(news(&|| signal(nobody, "Changed")), (false, of(":1.5")), "{nobody}");
        }
        // A name changes hands: the bus's word, of a name that is news.
        assert_eq!(news(&|| changes_hands(&theirs, ":1.9", SERVICE, ":1.5", "")), (false, of(":1.5")));
        assert_eq!(news(&|| changes_hands(&theirs, BUS, "org.example.Quiet", ":1.6", ":1.7")), (false, of(":1.5")));
        assert_eq!(news(&|| changes_hands(&theirs, BUS, "org.example.Other", ":1.6", ":1.7")), (false, of(":1.5")));
        assert_eq!(news(&|| changes_hands(&theirs, BUS, SERVICE, ":1.5", "")), (true, None));
        // This host's own doing is none, and what is done to it is.
        assert_eq!(news(&|| changes_hands(&theirs, BUS, SERVICE, "", ":1.1")), (false, of(":1.1")));
        assert_eq!(news(&|| changes_hands(&theirs, BUS, SERVICE, ":1.1", ":1.9")), (true, of(":1.9")));
        assert_eq!(news(&|| changes_hands(&theirs, BUS, SERVICE, ":1.9", ":1.1")), (false, of(":1.1")));
        assert_eq!(news(&|| changes_hands(&theirs, BUS, SERVICE, ":1.1", "")), (false, None));
        // What cannot be read changes nothing.
        let broken = Header { interface: Some(BUS), member: Some("NameOwnerChanged"), ..Header::default() };
        says(&theirs, BUS, SIGNAL, broken, "s", &text(SERVICE));
        assert_eq!(news(&|| {}), (false, None));
    }

    #[test]
    fn a_late_answer_is_news_and_one_nobody_wants_is_not() {
        let (mut bus, theirs) = bus();
        following(&mut bus, SERVICE, true, Some(":1.5"));
        let next = next_question(&bus);
        assert!(matches!(bus.ask(IT, "Number", "", W::default(), Some(Instant::now())), Err(Failed::Late)));
        answers(&theirs, ":1.9", next, "u", &number(666));
        while bus.next().unwrap().is_some() {}
        assert!(!bus.news, "a stranger's word that the service can say now");
        answers(&theirs, ":1.5", next, "u", &number(1));
        while bus.next().unwrap().is_some() {}
        assert!(std::mem::take(&mut bus.news));
        // Once.
        answers(&theirs, ":1.5", next, "u", &number(1));
        while bus.next().unwrap().is_some() {}
        assert!(!bus.news);
        // One that was put and then forgotten.
        let put = bus.put(IT, "Number", "", &W::default(), 0, None).unwrap();
        bus.forget(put);
        answers(&theirs, ":1.5", put, "u", &number(1));
        assert!(matches!(bus.next().unwrap(), Some(Heard::Nothing)));
        assert!(!bus.news && bus.questions.is_empty());
        // And however many are given up on, few are remembered.
        for _ in 0..3 * LATE {
            let _ = bus.ask(IT, "Number", "", W::default(), Some(Instant::now()));
        }
        assert_eq!(bus.questions.len(), LATE);
    }

    #[test]
    fn a_bus_that_hears_a_connection_no_more_is_not_waited_for_without_end() {
        const A_WHILE: Duration = Duration::from_millis(200);
        let (mut bus, theirs) = played::bus();
        bus.hears = A_WHILE;
        // Whoever else sends has it wait no longer, nor does what they send count as the answer.
        let sends = theirs.stream.try_clone().unwrap();
        let sender = std::thread::spawn(move || {
            let call = encode(CALL, NO_REPLY_EXPECTED, 1, &Header { member: Some("Ping"), sender: Some(":1.9"), ..Header::default() }, "", &[]);
            while (&sends).write_all(&call).is_ok() {
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let began = Instant::now();
        let asked = bus.ask(THE_BUS, "GetId", "", W::default(), None);
        assert!(matches!(asked, Err(Failed::Gone(_))), "{asked:?}");
        assert!((A_WHILE..Duration::from_secs(5)).contains(&began.elapsed()), "{:?}", began.elapsed());
        // Its other end hears of that at once.
        assert!(bus.gone().is_some() && bus.fd().is_none());
        sender.join().unwrap();
        // One that takes nothing: until there is no more room.
        let (mut bus, theirs) = played::bus();
        bus.hears = A_WHILE;
        theirs.stream.set_nonblocking(false).unwrap();
        let (header, body) = (Header { destination: Some(":1.9"), member: Some("Response"), ..Header::default() }, text(&"a".repeat(LONGEST / 2)));
        let sent = (0..1000).take_while(|_| bus.tell(SIGNAL, &header, "s", &body)).count();
        assert!(sent < 1000 && bus.gone().is_some_and(|gone| gone.kind() == io::ErrorKind::TimedOut), "{sent}");
        // And one that is slow, but goes on, keeps it.
        let (mut bus, mut theirs) = played::bus();
        bus.hears = Duration::from_secs(20);
        let slow = std::thread::spawn(move || {
            let question = loop {
                if let Some(m) = theirs.next().unwrap() {
                    break m;
                }
            };
            std::thread::sleep(2 * A_WHILE);
            answers(&theirs, BUS, question.serial, "s", &text("this one"));
            theirs
        });
        assert!(bus.ask(THE_BUS, "GetId", "", W::default(), None).is_ok() && bus.gone().is_none());
        drop(slow.join().unwrap());
    }

    #[test]
    fn whoever_sends_without_end_holds_nothing_up() {
        let (mut bus, mut theirs) = bus();
        theirs.stream.set_nonblocking(false).unwrap();
        let to = theirs.stream.try_clone().unwrap();
        // Both until the host's end closes. What the host says is read, as a bus would, or it would wait
        // for room to say more.
        let sender = std::thread::spawn(move || {
            let call = |n: u32| encode(CALL, 0, n, &Header { member: Some("Ping"), sender: Some(":1.9"), ..Header::default() }, "", &[]);
            (1u32..).take_while(|n| (&to).write_all(&call(*n)).is_ok()).count()
        });
        let reader = std::thread::spawn(move || {
            let refused = |m: &Msg| m.kind == ERROR && m.error.as_deref() == Some(LIMITS_EXCEEDED);
            std::iter::from_fn(|| theirs.next().ok()).flatten().filter(refused).count()
        });
        let began = Instant::now();
        let asked = bus.ask(THE_BUS, "Number", "", W::default(), soon());
        assert!(matches!(asked, Err(Failed::Late)), "{asked:?}");
        assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
        // No more is kept than that, in order, and the rest was refused.
        assert_eq!(bus.kept.len(), KEPT);
        assert!(matches!(bus.next().unwrap(), Some(Heard::Call(m)) if m.serial == 1));
        drop(bus);
        assert!(sender.join().unwrap() > KEPT);
        assert!(reader.join().unwrap() > 0);
    }

    #[test]
    fn a_descriptor_is_the_messages_it_came_with_and_of_the_bus_alone() {
        use std::io::Read;
        // One end is sent, as often as is wanted, and what becomes of it is seen at the other.
        let ends = || {
            let (mine, sent) = UnixStream::pair().unwrap();
            mine.set_nonblocking(true).unwrap();
            (mine, sent)
        };
        let closed = |mut mine: &UnixStream| matches!(mine.read(&mut [0]), Ok(0));
        // Soon, and not at once: another thread does that, and a program that another test starts has a copy of
        // all that is open here, until it becomes that program.
        let soon_so = |is: &dyn Fn() -> bool| {
            let until = Instant::now() + Duration::from_secs(10);
            while !is() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(1));
            }
            is()
        };
        let (ours, theirs) = pair();
        let mut conn = ours.reading_at_most(1024).reading_by(with_descriptors);
        let call = |serial: u32, path: &str, body: usize| {
            encode(CALL, 0, serial, &Header { path: Some(path), member: Some("M"), sender: Some(":1.9"), ..Header::default() }, "ay", &vec![7; body])
        };
        let mut other_ends = Vec::new();
        let mut with = |message: Vec<u8>, how_many: usize| {
            let (mine, sent) = ends();
            sends_with(&theirs, &message, &vec![sent.as_raw_fd(); how_many]);
            other_ends.push(mine);
        };
        let without = |message: Vec<u8>| (&theirs.stream).write_all(&message).unwrap();
        // Between those that are whole: one too long in its body, and one in its header, which nobody
        // knows to have any. And as many as can be sent at once.
        with(call(1, "/", 9), 1);
        without(call(2, "/", 9));
        with(call(3, "/", 5000), 1);
        with(call(4, &format!("/{}", "a".repeat(5000)), 9), 1);
        without(call(5, "/", 9));
        with(call(6, "/", 9), 1);
        with(call(7, "/", 9), DESCRIPTORS);
        with(call(8, "/", 9), 1);
        let mut heard = Vec::new();
        while let Some(m) = conn.next().unwrap() {
            heard.push(m);
        }
        let came: Vec<_> = heard.iter().map(|m| (m.serial, m.descriptors.len())).collect();
        assert_eq!(came, [(1, 1), (2, 0), (3, 0), (0, 0), (5, 0), (6, 1), (7, DESCRIPTORS), (8, 1)]);
        // Each has its own, and those of what is passed over are closed.
        for (m, n) in [(0, 0), (5, 3), (7, 5)] {
            let mut its = UnixStream::from(heard[m].descriptors.pop().unwrap().take().unwrap());
            its.write_all(&[m as u8]).unwrap();
            let mut byte = [9];
            (&other_ends[n]).read_exact(&mut byte).unwrap();
            assert_eq!(byte, [m as u8]);
        }
        assert!(soon_so(&|| closed(&other_ends[1]) && closed(&other_ends[2])));
        assert!(!closed(&other_ends[4]));
        drop(heard);
        assert!(soon_so(&|| other_ends.iter().all(closed)));

        // On a bus, anybody's but its own are closed as they come, however many messages are kept.
        let (mut bus, theirs) = bus();
        let mut forged = Vec::new();
        for sender in [":1.9", "org.freedesktop.DBus.Local"] {
            for (kind, reply_serial) in [(CALL, None), (RETURN, Some(next_question(&bus)))] {
                let (mine, sent) = ends();
                let header = Header { member: Some("M"), sender: Some(sender), reply_serial, ..Header::default() };
                sends_with(&theirs, &encode(kind, 0, 7, &header, "", &[]), &[sent.as_raw_fd()]);
                forged.push(mine);
            }
        }
        let (mine, sent) = ends();
        answers_with(&theirs, next_question(&bus), "", &W::default(), sent.as_raw_fd());
        drop(sent);
        let answer = bus.ask(THE_BUS, "Which", "", W::default(), soon()).unwrap();
        assert!(answer.descriptors.len() == 1 && !closed(&mine));
        assert!(soon_so(&|| forged.iter().all(closed)) && bus.kept.len() == 1);
    }

    #[test]
    fn a_caller_that_lingers_over_a_descriptor_does_not_hold_the_portal() {
        // A stranger's call may carry a descriptor of the caller's own, which `hear` closes as it reads
        // the message. The portal has one thread, which reads for every caller; if that close waits, the
        // whole portal waits with it, answering nobody. A TCP socket with SO_LINGER on and bytes its peer
        // never reads makes close() wait the linger out -- a time the caller chooses. So reading the
        // message, and closing what came with it, must not wait on the descriptor.
        let at = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let sent = std::net::TcpStream::connect(at.local_addr().unwrap()).unwrap();
        let (_unread, _) = at.accept().unwrap(); // kept: a peer that never reads, so close() lingers
        let linger = libc::linger { l_onoff: 1, l_linger: 2 };
        // SAFETY: an option of a socket that is open, read from this frame.
        let set = unsafe { libc::setsockopt(sent.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, (&raw const linger).cast(), size_of_val(&linger) as _) };
        assert_eq!(set, 0);
        sent.set_nonblocking(true).unwrap();
        while (&sent).write(&[0; 1 << 16]).is_ok() {} // fill the send buffer, so there is data to linger over

        let (mut bus, theirs) = bus();
        let header = Header { path: Some("/"), member: Some("M"), sender: Some(":1.9"), ..Header::default() };
        sends_with(&theirs, &encode(CALL, 0, 7, &header, "", &[]), &[sent.as_raw_fd()]);
        drop(sent); // the host's copy, received below, is now the last
        let began = Instant::now();
        assert!(matches!(bus.next().unwrap(), Some(Heard::Call(_))));
        assert!(began.elapsed() < Duration::from_millis(500), "closing the caller's lingering descriptor held the portal for {:?}", began.elapsed());
    }

    #[test]
    fn a_connection_ends_at_once_whatever_was_handed_over_on_it() {
        // Nobody has read it yet: whoever closes the connection ends that too, and waits as long as it lingers.
        let _apart = closing::played::apart();
        let (socket, _other) = closing::played::lingers(2);
        let (bus, mut theirs) = bus();
        let header = Header { path: Some("/"), member: Some("M"), sender: Some(":1.9"), ..Header::default() };
        sends_with(&theirs, &encode(CALL, 0, 7, &header, "", &[]), &[socket.as_raw_fd()]);
        drop(socket);
        let began = Instant::now();
        drop(bus);
        assert!(theirs.next().is_err(), "the other end hears of it");
        assert!(began.elapsed() < Duration::from_millis(500), "{:?}", began.elapsed());
    }

    #[test]
    fn a_message_the_bus_grows_past_the_maximum_does_not_end_the_portal() {
        // A caller may send a message up to 2^27 bytes -- the specification's maximum, which the session
        // bus accepts. The bus then stamps the sender field onto it (a client sets none), so what it
        // delivers to this host is a little larger: a message the client sent at the maximum crosses 2^27
        // by the width of that field. The reader rejects anything over 2^27 with an InvalidData error,
        // and `run` turns a read error into a lost-connection strike -- two within a minute end the portal
        // for good. So a message only just over 2^27, which the bus did deliver, must not make the reader
        // fail. (Confirmed against a real dbus-daemon: a call at 2^27 bytes arrived as 2^27 + 8 and the
        // host logged "larger than the specification allows", then stopped answering the portal.)
        let (mut bus, theirs) = bus();
        let total = (1usize << 27) + 8; // the client's maximum, plus the sender the bus adds
        let body_len = (total - 16) as u32; // header fields array empty, so head is the fixed 16 bytes
        let mut header = vec![b'l', CALL, 0, 1];
        header.extend_from_slice(&body_len.to_le_bytes()); // body length
        header.extend_from_slice(&7u32.to_le_bytes()); // serial
        header.extend_from_slice(&0u32.to_le_bytes()); // length of the header fields array
        (&theirs.stream).write_all(&header).unwrap(); // only the header: the framer rejects on its size words alone
        let got = bus.next();
        assert!(got.is_ok(), "a message the bus delivered at 2^27 + 8 bytes made the portal's reader fail: {got:?}");
    }

    #[test]
    fn a_message_no_bus_would_carry_is_not_sent() {
        let (mut bus, mut theirs) = bus();
        bus.tell(ERROR, &Header { error: Some("x.y"), ..Header::default() }, "s", &text(&"x".repeat(LONGEST)));
        bus.tell(ERROR, &Header { error: Some("x.z"), ..Header::default() }, "s", &text("short"));
        assert_eq!(theirs.next().unwrap().unwrap().error.as_deref(), Some("x.z"));
        assert!(theirs.next().unwrap().is_none());
    }
}
