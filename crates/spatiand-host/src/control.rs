//! Talking to a host that is already running.
//!
//! The host runs as a service, and a service cannot be restarted to change what it is doing:
//! restarting it closes every application it is holding open, which is the one thing it
//! exists not to do. So the commands that act on a running host — pairing, for now — reach it
//! over a Unix socket instead of starting a second copy.
//!
//! The socket lives in `$XDG_RUNTIME_DIR`, which is private to the user and gone at logout, so
//! reaching it already proves you are the account the host runs as. That is the same proof
//! `ssh` gave, which is why nothing here asks for a password.
//!
//! The protocol is lines of text, because the other end is a person at a terminal as often as
//! it is a program:
//!
//! ```text
//! → pair
//! ← open 120 482913                 the gate is open for this many seconds, and this is the
//!                                   code to type on the device -- said only here
//! ← wrong 3f9a1c20 2                a device did not prove the code; this many tries are left
//! ← paired 3f9a1c20                 it proved it: written down, and being served
//! ← locked | closed                 three wrong codes closed it, or nobody paired in time
//!
//! → launch chrome                   start a catalogue entry, as the headset would
//! ← launched chrome | failed <why>
//!
//! → pictures                        whether it shows applications
//! ← pictures yes <as what>          (what `--check` asks: one that began without the GPU does not. After a "; "
//!                                    each, what else there is to know: which codec was passed over, and why)
//! ← pictures no <why>
//!
//! → list                            what is open
//! ← window 3 chrome <title>         one line each, then
//! ← end
//! → running                         what runs here for an application, with a window or without
//! ← program 4711 chrome <name>      its processes, one line each, then
//! ← end | failed <why>
//! → settings                        whose files of the shared settings went to or came from here in the last two minutes
//! ← settings 12 3f9a1c20 <name>     how many seconds ago, and the device: one line each, then
//! ← settings end                    (its own end, as a host from before the question says nothing to it)
//! → close 3                         ask window 3 to close, as its close button would
//! → kill chrome                     kill the application and everything it started
//! ← done | failed <why>
//! → restart                         exit, for the service manager to start a fresh host
//! ← restarting
//!
//! → key 3 ctrl+a ctrl+c             press these in window 3, as the session's keys would
//! → type 3 clip-4821                type this in window 3, US layout
//! ← done | failed <why>
//! → input 3 move 640 400             one input to window 3 exactly as a session sends it:
//! → input 3 button 272 1             move the pointer, press (1) or release (0) a button or
//! → input 3 scroll 0 15              turn the wheel (surface units, as a session sends)
//! → input 3 fingerscroll 0 15        the same by a finger on a pad, then `scrollstop` as it
//! → input 3 scrollstop                 lifts; `leave` takes the pointer off the window
//! → input 3 keycode 56 1             a key by its evdev code -- held across commands, so a
//! ← done | failed <why>              drag with Alt down can be done a step at a time
//! → clipboard                       paste here, as an application would, and say what came
//! ← held <who holds it, as what>
//! ← text <the bytes, escaped>       see spatiand_stream::keys::escape
//! → offer some text                 hold this text as if a session had announced it
//! ← done
//!
//! → link claude https://...          an application here asks for a link to be opened (what
//! ← sent | here <why>                spatiand-host-open asks): sent to the session, to open in
//!                                    SpatiMesh on the device, or to be opened here, and why.
//!                                    Which application, the process that asks shows; what it
//!                                    calls itself here is for the log
//! ```
//!
//! `clipboard` and `offer` exist for tests that copy in one application and paste in another
//! across machines: nobody can do that by hand forty times, and it only means something done
//! through the compositor's own seat and its own paste path. `link` is how every application this
//! host starts opens a link (see `links`): a name for it, then the link, which has no space in it.
//! Only what this host started is answered `sent` (`whose`): of anybody else the link opens here.
//!
//! **The main loop waits for nobody who asks here**, and has no more to do for them all than there is time
//! for. It is what sends the pictures, and a hundredth of a second is seen; and anybody of this account's can
//! ask, as often as they like, and leave the answers unread. So
//!
//! * a question waits with the thread that read it, one of its client's own, until the loop takes it, and
//!   that takes so many in a turn ([`Control::poll`]);
//! * what the loop says is written by another thread of the client's ([`Client::write`]), and its next question
//!   is read when that is done;
//! * there are only so many clients, a line is only so long, and only so much is kept for one who does not
//!   read. **Whoever goes over that is hung up on.** An application's link then opens here, as it does
//!   where no host answers.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, PipeReader, PipeWriter, Read, Write};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use spatiand_stream::control::CLIPBOARD_EAGER_BYTES;

use crate::notifications::Came;
use crate::portal::log_sparingly;
use crate::whose::{everything_here, line_of, peer, Process};
use crate::{bus, closing};

/// How many clients are served at once, and how many of those may be one process.
const CLIENTS: usize = 64;
const OF_ONE_PROCESS: usize = 16;

/// How many more there may be who are being hung up on, or whose end is under way. Nobody else is let in then
/// until one has gone.
const LEAVING: usize = 16;

/// The longest line that is read; and how much may wait to be read by a client where it is told a line more. The
/// longest there has to be is an `offer` of as much text as a session sends unasked.
const LONGEST: usize = CLIPBOARD_EAGER_BYTES as usize + 1024;

/// How much of a line of the main loop's is told, in characters. A window's title is as long as its application
/// likes.
const TOLD: usize = 1000;

/// How long a client may take to read what it was told, where it asks for more.
const UNREAD: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

/// How many keys are pressed for one line.
const KEYS: usize = 256;

/// How many questions the main loop takes in one turn, besides one that takes long ([`Asked::takes_long`]).
const IN_A_TURN: usize = 16;

/// How long the host waits at its end until what it said last is written.
const LAST_WORDS: Duration = Duration::from_millis(200);

/// Something a command-line client asked for.
#[derive(Debug)]
pub enum Asked {
    /// Open the pairing window, and tell this client its code and what happens.
    Pair { client: u64 },
    /// A client that wanted to pair went away. A pairing it started is cancelled: nobody is left who saw its
    /// code. (Of the others the main loop need not know.)
    Gone { client: u64 },
    /// Start this catalogue entry, exactly as if the headset had asked. What the settings
    /// app's Open button sends.
    Launch { client: u64, app: String },
    /// Whether this host shows applications, or why not.
    Pictures { client: u64 },
    /// What is open, one line per window.
    List { client: u64 },
    /// What runs here for the applications, one line per process. `here`: every process there is.
    Running { client: u64, here: std::io::Result<Vec<(Vec<Process>, String)>> },
    /// Which of the owner's machines keep their settings in step with this one's just now.
    Settings { client: u64 },
    /// Ask a window to close, the way its own close button would.
    Close { client: u64, window: u32 },
    /// Kill an application and everything it started.
    Kill { client: u64, app: String },
    /// Stop, so the service manager starts a fresh host.
    Restart { client: u64 },
    /// Press these in this window, through the seat.
    Keys { client: u64, window: u32, strokes: Vec<spatiand_stream::keys::Stroke> },
    /// One input to a window, as a session would send it. See `input` above.
    Input { client: u64, window: u32, input: spatiand_stream::Input },
    /// Say who holds the clipboard, and paste it into this, as an application would. What comes out is told by
    /// the client's own thread.
    Clipboard { client: u64, into: PipeWriter },
    /// Put this text on the clipboard as a session would by announcing it, with no session
    /// needed: for trying a paste here by an application of either protocol.
    Offer { client: u64, text: String },
    /// A program here asks for a link to be opened: send it to the session, or say why not. See
    /// `links`. `line` is its process and those it descends from, by which this host knows whose it is
    /// (`whose`), and `said` what it calls itself, which proves nothing.
    Link { client: u64, line: Vec<Process>, said: String, url: String },
}

impl Asked {
    /// Whether the main loop has more to do for it than to look and to say: a program to start or to end, keys
    /// to press, text to hand around, every process to go over.
    fn takes_long(&self) -> bool {
        use Asked::*;
        matches!(self, Launch { .. } | Kill { .. } | Running { .. } | Keys { .. } | Clipboard { .. } | Offer { .. })
    }
}

/// Where the socket is.
pub fn path() -> PathBuf {
    spatiand_host_catalog::control_socket_path()
}

/// The listening end, held by the host's main loop.
pub struct Control {
    /// What is quickly done, and what takes long.
    quick: Waiting,
    long: Waiting,
    clients: Arc<Clients>,
}

impl Control {
    /// Start listening. A stale socket from a host that died is removed first; a *live* one
    /// means another host is already running here, which is an error worth stopping for.
    pub fn start() -> Result<Control, String> {
        let path = path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
        }
        if path.exists() {
            if UnixStream::connect(&path).is_ok() {
                return Err(format!(
                    "another spatiand-host is already running (its socket {} answers)",
                    path.display()
                ));
            }
            let _ = std::fs::remove_file(&path);
        }
        let listener = UnixListener::bind(&path)
            .map_err(|e| format!("could not listen on {}: {e}", path.display()))?;
        Control::at(listener).map_err(|e| format!("could not start the control thread: {e}"))
    }

    fn at(listener: UnixListener) -> io::Result<Control> {
        let ((to_quick, quick), (to_long, long)) = (channel(), channel());
        let (asks, quick, long) = (Asks { quick: to_quick, long: to_long }, Waiting(quick), Waiting(long));
        let clients = Arc::<Clients>::default();
        let theirs = clients.clone();
        std::thread::Builder::new().name("spatiand-host-control".into()).spawn(move || theirs.listen(&listener, &asks))?;
        Ok(Control { quick, long, clients })
    }

    /// **What is asked of the main loop in this turn**: [`IN_A_TURN`] questions at most, and one that takes long.
    /// The others wait for the next turn, and whoever has waited longest is first.
    pub fn poll(&self) -> impl Iterator<Item = Asked> + '_ {
        self.quick.try_iter().take(IN_A_TURN).chain(self.long.try_iter().take(1))
    }

    /// Whether a client is still there to be answered: it has not hung up. For a question whose asker gives up
    /// after a while (`link`): one answered after it has gone is not acted on, as it has already been done
    /// another way.
    pub fn still_there(&self, client: u64) -> bool {
        held(&self.clients.here).served.get(&client).is_some_and(|client| client.is_there())
    }

    /// Say one line to one client: its own thread writes it. A client that has gone is not an error.
    pub fn tell(&self, client: u64, line: &str) {
        let here = held(&self.clients.here);
        let Some(client) = here.served.get(&client) else { return };
        client.tell(&line.chars().take(TOLD).map(|c| if c.is_control() { ' ' } else { c }).collect::<String>());
    }
}

impl Drop for Control {
    /// The host is at its end: nobody is answered any more, and whoever asks is hung up on at once, not left to
    /// wait for the rest of what the host does then. `restarting`, say, was said just now, and is written first.
    fn drop(&mut self) {
        (self.quick, self.long) = (Waiting(channel().1), Waiting(channel().1));
        let until = Instant::now() + LAST_WORDS;
        let served: Vec<_> = held(&self.clients.here).served.values().cloned().collect();
        for client in served {
            client.has_been_given_all(until.saturating_duration_since(Instant::now()));
        }
    }
}

fn held<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The questions that wait for the main loop, each with what tells its thread that it has been taken: of a client
/// there is one at most, as its thread waits for that.
struct Waiting(Receiver<(Asked, SyncSender<()>)>);

impl Waiting {
    /// Those that wait now, each taken as it is looked at.
    fn try_iter(&self) -> impl Iterator<Item = Asked> + '_ {
        self.0.try_iter().map(|(asked, taken)| {
            let _ = taken.send(());
            asked
        })
    }
}

/// The way to the main loop, for the threads that read what is asked: it is woken by each question (`wake`), which
/// stays with its thread until it is taken.
#[derive(Clone)]
struct Asks {
    quick: Sender<(Asked, SyncSender<()>)>,
    long: Sender<(Asked, SyncSender<()>)>,
}

impl Asks {
    /// Whether the main loop has taken it: it does, unless the host has ended.
    fn ask(&self, asked: Asked) -> bool {
        let to = if asked.takes_long() { &self.long } else { &self.quick };
        let (taken, is_taken) = sync_channel(1);
        if to.send((asked, taken)).is_err() {
            return false;
        }
        crate::wake::up();
        // (Let go of with the question, where the host ends first.)
        is_taken.recv().is_ok()
    }
}

/// Whoever is connected.
#[derive(Default)]
struct Clients {
    here: Mutex<Here>,
    /// One has gone.
    gone: Condvar,
}

#[derive(Default)]
struct Here {
    served: HashMap<u64, Arc<Client>>,
    /// How many there are, with those who are being hung up on and those who are being seen off.
    connected: usize,
}

/// One of those who are connected, until this is dropped.
struct Place(Arc<Clients>);

impl Place {
    fn taken(clients: &Arc<Clients>) -> Place {
        held(&clients.here).connected += 1;
        Place(clients.clone())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        held(&self.0.here).connected -= 1;
        self.0.gone.notify_all();
    }
}

impl Clients {
    /// Let in whoever connects, each to a thread of their own, for as long as the host runs. That thread hangs up
    /// on them too, as closing a connection may take as long as its other end likes (`closing`).
    fn listen(self: &Arc<Self>, listener: &UnixListener, asks: &Asks) {
        let mut number = 0;
        loop {
            drop(self.gone.wait_while(held(&self.here), |here| here.connected >= CLIENTS + LEAVING));
            let Ok((stream, _)) = listener.accept() else {
                // This process has too much open, say. Nothing tells when it can open more, but for a client
                // that goes; so it is tried again then, or in a while.
                drop(self.gone.wait_timeout(held(&self.here), Duration::from_secs(1)));
                continue;
            };
            number += 1;
            let (clients, asks, place) = (self.clone(), asks.clone(), Place::taken(self));
            // Where no thread is to be had, that is the end of the connection.
            let _ = std::thread::Builder::new().name(format!("control-{number}")).spawn(move || {
                clients.serve(number, stream, &asks);
                drop(place);
            });
        }
    }

    /// One client, from when it has connected to when it has gone.
    fn serve(&self, number: u64, stream: UnixStream, asks: &Asks) {
        let client = Arc::new(Client::new(stream));
        if self.admit(number, &client) {
            std::thread::scope(|threads| {
                let writes = std::thread::Builder::new().name(format!("control-{number}-told"));
                if writes.spawn_scoped(threads, || client.write()).is_ok() && client.converse(number, asks) {
                    asks.ask(Asked::Gone { client: number });
                }
                held(&self.here).served.remove(&number);
                // One that says nothing more may still read.
                client.has_been_given_all(UNREAD);
                client.hang_up();
            });
        } else {
            client.send_away("there are too many already");
        }
        client.read_out();
    }

    /// Whether it is served: where there are not too many already, nor too many that are the same process. (Those
    /// whose process the kernel cannot name count as one.)
    fn admit(&self, number: u64, client: &Arc<Client>) -> bool {
        let mut here = held(&self.here);
        let of_its_process = here.served.values().filter(|other| other.process == client.process).count();
        let room = here.served.len() < CLIENTS && of_its_process < OF_ONE_PROCESS;
        if room {
            here.served.insert(number, client.clone());
        }
        room
    }
}

/// One who asks.
struct Client {
    stream: UnixStream,
    process: Option<i32>,
    told: Mutex<Told>,
    /// `told` is not what it was.
    changed: Condvar,
}

/// What a client is told, until it is written: it reads when it likes.
#[derive(Default)]
struct Told {
    lines: Vec<u8>,
    /// Those before these are being written.
    writing: bool,
    /// What it asked last is answered in a moment, and what it asks next is not read before that: its answers come
    /// in the order of its questions.
    due: bool,
    /// It is hung up on.
    over: bool,
}

impl Client {
    fn new(stream: UnixStream) -> Client {
        let process = peer(&stream).map(|(pid, _)| pid).filter(|pid| *pid > 0);
        Client { stream, process, told: Mutex::default(), changed: Condvar::new() }
    }

    /// Whether it has not hung up. Nothing that it said is touched: whoever has the last of what came with that
    /// would be the one to close it.
    fn is_there(&self) -> bool {
        // (Of its end the system tells whatever is asked for.)
        !bus::wait(&[self.stream.as_raw_fd()], 0, Some(Instant::now()))
    }

    /// A line more for it, or its end, where it has left too much unread. **Waits for nobody.**
    fn tell(&self, line: &str) {
        let mut told = held(&self.told);
        if told.lines.len() > LONGEST {
            drop(told);
            self.send_away("it has left too much unread");
        } else if !told.over {
            told.due = false;
            told.lines.extend_from_slice(line.as_bytes());
            told.lines.push(b'\n');
            self.changed.notify_all();
        }
    }

    /// Write what it is told, until it is hung up on, or has hung up itself: nothing more is done for it then.
    fn write(&self) {
        let mut told = held(&self.told);
        loop {
            told = self.changed.wait_while(told, |told| !told.over && told.lines.is_empty()).unwrap_or_else(PoisonError::into_inner);
            if told.over {
                return;
            }
            let lines = std::mem::take(&mut told.lines);
            told.writing = true;
            drop(told);
            if (&self.stream).write_all(&lines).is_err() {
                return self.hang_up();
            }
            told = held(&self.told);
            told.writing = false;
            self.changed.notify_all();
        }
    }

    /// Wait until all is written that it was told, for no longer than this. Whether it is.
    fn has_been_given_all(&self, within: Duration) -> bool {
        let unread = |told: &mut Told| !told.over && (told.due || told.writing || !told.lines.is_empty());
        let (told, late) = self.changed.wait_timeout_while(held(&self.told), within, unread).unwrap_or_else(PoisonError::into_inner);
        !told.over && !late.timed_out()
    }

    /// Wait until it has read all that it was told. One that does not is hung up on.
    fn has_read(&self) -> bool {
        let has = self.has_been_given_all(UNREAD);
        if !has {
            self.send_away("it does not read what it is told");
        }
        has
    }

    /// Hang up on it, and say why in the log, unless it has gone itself.
    fn send_away(&self, why: &str) {
        if !held(&self.told).over {
            log_sparingly!(info, "control: a program that asks this host something (pid {}) is hung up on: {why}", self.process.unwrap_or(0));
        }
        self.hang_up();
    }

    /// It is told no more, and says no more: both its threads come to their end.
    fn hang_up(&self) {
        let mut told = held(&self.told);
        told.over = true;
        told.lines = Vec::new();
        drop(told);
        self.changed.notify_all();
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    /// Take what it said last, which nobody asks for any more, with whatever came with that.
    fn read_out(&self) {
        while Words(&self.stream).read(&mut [0; 4096]).is_ok_and(|read| read > 0) {}
    }

    /// Put its questions to the main loop, one after the other, until it has gone or is hung up on. The next is
    /// read when it has taken what it was told before. Whether it wanted to pair.
    fn converse(&self, number: u64, asks: &Asks) -> bool {
        let (mut words, mut line, mut pairs) = (BufReader::new(Words(&self.stream)), Vec::new(), false);
        while self.has_read() {
            line.clear();
            match words.by_ref().take(LONGEST as u64 + 1).read_until(b'\n', &mut line) {
                Ok(1..=LONGEST) => {}
                Ok(0) | Err(_) => return pairs,
                Ok(_) => {
                    self.send_away("its line is too long");
                    break;
                }
            }
            let Ok(said) = std::str::from_utf8(&line) else {
                self.send_away("what it says is no text");
                break;
            };
            let (word, rest) = said.trim().split_once(' ').unwrap_or((said.trim(), ""));
            pairs |= word == "pair";
            let asked = match word {
                "running" => self.asks_what_runs(number, asks),
                "clipboard" => self.asks_for_the_clipboard(number, asks),
                _ => match question(number, self.process, word, rest.trim()) {
                    Some(Ok(asked)) => {
                        // An application is started when its sink is there for it.
                        held(&self.told).due = matches!(asked, Asked::Launch { .. });
                        asks.ask(asked)
                    }
                    Some(Err(why)) => {
                        self.tell(&format!("failed {why}"));
                        true
                    }
                    None => true,
                },
            };
            if !asked {
                break;
            }
        }
        self.hang_up();
        pairs
    }

    /// Every process there is, read here, while only its client waits. For one client at a time: there are hundreds.
    fn asks_what_runs(&self, client: u64, asks: &Asks) -> bool {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = held(&ONE);
        self.is_there() && asks.ask(Asked::Running { client, here: everything_here() })
    }

    /// What is on the clipboard, pasted by the main loop and read here. For one client at a time, until that has
    /// read it: it may be long.
    fn asks_for_the_clipboard(&self, client: u64, asks: &Asks) -> bool {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = held(&ONE);
        let (comes_out, into) = match io::pipe() {
            Ok(pipe) => pipe,
            Err(e) => {
                self.tell(&format!("failed no pipe: {e}"));
                return true;
            }
        };
        if !self.is_there() || !asks.ask(Asked::Clipboard { client, into }) {
            return false;
        }
        self.tell(&pasted(comes_out));
        self.has_read()
    }
}

/// What a client says. **Whatever it hands over with that nobody here wants**, and closing it may take as long as
/// its sender likes: this does it, for whoever reads this waits for nothing else.
struct Words<'a>(&'a UnixStream);

impl Read for Words<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let (read, came) = bus::with_descriptors(self.0, into)?;
        came.into_iter().filter_map(Came::take).for_each(closing::close);
        Ok(read)
    }
}

/// What a paste gives, as it is told: waited for so long, and only so much of it.
fn pasted(mut comes_out: PipeReader) -> String {
    const WITHIN: Duration = Duration::from_secs(6);
    const MOST: usize = 4 << 20;
    let (until, mut bytes, mut piece) = (Instant::now() + WITHIN, Vec::new(), [0; 1 << 14]);
    while Instant::now() < until && bus::wait(&[comes_out.as_raw_fd()], libc::POLLIN, Some(until)) {
        match comes_out.read(&mut piece) {
            Ok(0) => return format!("text {}", spatiand_stream::keys::escape(&bytes)),
            Ok(read) => bytes.extend_from_slice(&piece[..read]),
            Err(e) => return format!("failed reading: {e}"),
        }
        if bytes.len() > MOST {
            return format!("failed it is more than {MOST} bytes");
        }
    }
    format!("failed nothing finished writing in {} s", WITHIN.as_secs())
}

/// What a line asks of the main loop, or why that cannot be asked. `None`: nothing that is known here.
fn question(client: u64, process: Option<i32>, word: &str, rest: &str) -> Option<Result<Asked, String>> {
    Some(Ok(match word {
        "pair" => Asked::Pair { client },
        "launch" if !rest.is_empty() => Asked::Launch { client, app: rest.to_string() },
        "pictures" => Asked::Pictures { client },
        "list" => Asked::List { client },
        "settings" => Asked::Settings { client },
        "close" => Asked::Close { client, window: rest.parse().ok()? },
        "kill" if !rest.is_empty() => Asked::Kill { client, app: rest.to_string() },
        "restart" => Asked::Restart { client },
        "offer" if !rest.is_empty() => Asked::Offer { client, text: rest.to_string() },
        // The link is the last word, as it has no space in it. Whose it is is looked up here, on
        // this client's own thread, and while it waits.
        "link" => match rest.rsplit_once(' ') {
            Some((said, url)) if !url.is_empty() => Asked::Link {
                client,
                line: process.map(line_of).unwrap_or_default(),
                said: said.trim().to_string(),
                url: url.to_string(),
            },
            _ => return Some(Err("link <application> <address>".into())),
        },
        "input" => match parse_input(rest) {
            Ok((window, input)) => Asked::Input { client, window, input },
            Err(why) => return Some(Err(why)),
        },
        "key" | "type" => {
            let (window, what) = rest.split_once(' ').unwrap_or((rest, ""));
            let Ok(window) = window.parse() else { return Some(Err(format!("{window:?} is not a window number"))) };
            let how_many = if word == "key" { what.split_whitespace().count() } else { what.chars().count() };
            if how_many > KEYS {
                return Some(Err(format!("more than {KEYS} keys at once")));
            }
            let strokes = if word == "key" {
                what.split_whitespace().map(spatiand_stream::keys::chord).collect()
            } else {
                spatiand_stream::keys::typing(what)
            };
            match strokes {
                Ok(strokes) => Asked::Keys { client, window, strokes },
                Err(why) => return Some(Err(why)),
            }
        }
        _ => return None,
    }))
}

/// `3 move 640 400`, `3 button 272 1`, `3 keycode 56 0`, `3 text ü` (one character without a key, as
/// the session's keyboard and dictation send it).
fn parse_input(rest: &str) -> Result<(u32, spatiand_stream::Input), String> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let number = |i: usize| -> Result<f64, String> {
        words
            .get(i)
            .ok_or_else(|| format!("missing argument {i}"))?
            .parse::<f64>()
            .map_err(|_| format!("{:?} is not a number", words[i]))
    };
    let window = number(0)? as u32;
    let input = match words.get(1).copied() {
        Some("move") => spatiand_stream::Input::Motion { x: number(2)?, y: number(3)? },
        Some("button") => spatiand_stream::Input::Button {
            button: number(2)? as u32,
            pressed: number(3)? != 0.0,
        },
        Some("scroll") => spatiand_stream::Input::Scroll { horizontal: number(2)?, vertical: number(3)? },
        Some("fingerscroll") => spatiand_stream::Input::FingerScroll { horizontal: number(2)?, vertical: number(3)? },
        Some("scrollstop") => spatiand_stream::Input::ScrollStop,
        Some("leave") => spatiand_stream::Input::Leave,
        Some("keycode") => spatiand_stream::Input::Key {
            code: number(2)? as u32,
            pressed: number(3)? != 0.0,
        },
        Some("text") => {
            let mut said = words.get(2).ok_or("missing argument 2")?.chars();
            match (said.next(), said.next()) {
                (Some(character), None) => spatiand_stream::Input::Text { character },
                _ => return Err("text takes one character".into()),
            }
        }
        other => return Err(format!("unknown input {other:?}")),
    };
    Ok((window, input))
}

/// Whether the host that is running shows applications, and as what they are sent, or why it does not. `None`: no host is
/// running, or one that does not know the question.
pub fn shown_by_the_running_host() -> Option<Result<String, String>> {
    asked_whether_it_shows(UnixStream::connect(path()).ok()?)
}

fn asked_whether_it_shows(stream: UnixStream) -> Option<Result<String, String>> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut writer = stream.try_clone().ok()?;
    // Whoever does not know the first says nothing to it, and answers the second.
    writeln!(writer, "pictures\nlist").ok()?;
    for line in BufReader::new(stream).lines() {
        let line = line.ok()?;
        if let Some(as_what) = line.strip_prefix("pictures yes") {
            return Some(Ok(as_what.trim().into()));
        } else if let Some(why) = line.strip_prefix("pictures no") {
            return Some(Err(why.trim().into()));
        } else if line == "end" {
            break;
        }
    }
    None
}

/// `spatiand-host --pair` against a host that is already running.
///
/// Returns `None` when there is no running host to talk to. Otherwise runs the whole conversation at the terminal and returns
/// whether a session was paired.
pub fn pair_with_running_host() -> Option<bool> {
    let stream = UnixStream::connect(path()).ok()?;
    let mut writer = stream.try_clone().ok()?;
    writeln!(writer, "pair").ok()?;

    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let mut words = line.split_whitespace();
        match words.next() {
            Some("open") => {
                let seconds = words.next().unwrap_or("120");
                let code = spatiand_stream::pairing::show(words.next().unwrap_or("?"));
                println!("Pairing is open for {seconds} seconds.");
                println!(
                    "On the device: Settings \u{2192} Remote computers \u{2192} Add a computer, type this \
                     machine's address, and then the code."
                );
                println!();
                println!("On the device, type the code  {code}");
                println!();
                println!("Keep it to yourself: whoever types it is trusted with this person's data.");
            }
            Some("wrong") => {
                let who = words.next().unwrap_or("?");
                let left = words.next().unwrap_or("?");
                println!("A device ({who}) did not give the right code; {left} tries left.");
            }
            Some("paired") => {
                let who = words.next().unwrap_or("?");
                println!("Paired with {who}. It can connect from now on without a code.");
                return Some(true);
            }
            Some("locked") => {
                println!("Three wrong codes: pairing is closed, and nothing was written down.");
                return Some(false);
            }
            Some("closed") => {
                println!("Nobody paired in time. Pairing is closed again.");
                return Some(false);
            }
            Some("busy") => {
                println!("Another pairing is already in progress on this host.");
                return Some(false);
            }
            Some("failed") => {
                println!("Could not open pairing: {}", words.collect::<Vec<_>>().join(" "));
                return Some(false);
            }
            _ => {}
        }
    }
    println!("The host went away.");
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A control socket of its own, listened at, and where it is.
    fn control(name: &str) -> (Control, PathBuf) {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let socket = dir.join(format!("spatiand-host-control-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        (Control::at(UnixListener::bind(&socket).unwrap()).unwrap(), socket)
    }

    /// The next question, whichever turn it is taken in.
    fn next(control: &Control) -> Asked {
        let mut asked = None;
        until("nobody asks anything", || {
            asked = control.quick.try_iter().chain(control.long.try_iter()).next();
            asked.is_some()
        });
        asked.unwrap()
    }

    /// Somebody who says this and waits.
    fn asks(socket: &PathBuf, what: &[u8]) -> UnixStream {
        let client = UnixStream::connect(socket).unwrap();
        (&client).write_all(what).unwrap();
        client
    }

    /// Nobody is connected, nor being seen off.
    fn all_gone(control: &Control) -> bool {
        held(&control.clients.here).connected == 0
    }

    fn until(what: &str, mut is: impl FnMut() -> bool) {
        let began = Instant::now();
        while !is() {
            assert!(began.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// **What `--check` asks a host that is running**: one that shows applications, one that does not, and one from before
    /// the question, which says nothing to it.
    #[test]
    fn a_running_host_says_whether_it_shows_applications() {
        for (said, is) in [
            ("pictures yes HEVC\nend\n", Some(Ok("HEVC".to_string()))),
            ("pictures no this account may not use its GPU\nend\n", Some(Err("this account may not use its GPU".to_string()))),
            ("window 1 chrome pictures no\nend\n", None),
            ("", None),
        ] {
            let (ours, theirs) = UnixStream::pair().unwrap();
            (&theirs).write_all(said.as_bytes()).unwrap();
            theirs.shutdown(std::net::Shutdown::Write).unwrap();
            assert_eq!(asked_whether_it_shows(ours), is, "{said}");
        }
        let (control, socket) = control("pictures");
        let _asks = asks(&socket, b"pictures\n");
        assert!(matches!(next(&control), Asked::Pictures { .. }));
    }

    #[test]
    fn a_client_that_reads_no_answer_keeps_nobody() {
        let (control, socket) = control("unread");
        // Told on its own thread that it asks for nothing, over and over; and it is hung up on when it has read
        // none of that for a while.
        let deaf = asks(&socket, &b"link\n".repeat(2000));
        until("one that reads nothing is still there", || all_gone(&control));
        // Told by the main loop, which goes on at once.
        let deafer = asks(&socket, b"list\n");
        assert!(matches!(next(&control), Asked::List { client: 2 }));
        let (began, long) = (Instant::now(), "a".repeat(2 * TOLD));
        (0..2000).for_each(|_| control.tell(2, &long));
        assert!(began.elapsed() < UNREAD, "the main loop waited {:?}", began.elapsed());
        // Nor is more kept for it than may be.
        assert!(held(&control.clients.here).served.get(&2).is_none_or(|client| held(&client.told).lines.is_empty()));
        until("one that has too much unread is still there", || all_gone(&control));
        // Whoever reads what they asked for is told all of it, though it was said faster than they read.
        let reads = asks(&socket, b"list\n");
        assert!(matches!(next(&control), Asked::List { client: 3 }));
        let lines = std::thread::spawn(move || BufReader::new(reads).lines().take(2000).filter(|line| line.as_deref().is_ok_and(|line| line == "end")).count());
        (0..2000).for_each(|_| control.tell(3, "end"));
        assert_eq!(lines.join().unwrap(), 2000);
        drop((deaf, deafer));
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn a_line_is_told_as_one_and_not_all_of_a_long_one() {
        let (control, socket) = control("line");
        let reads = asks(&socket, b"list\n");
        assert!(matches!(next(&control), Asked::List { client: 1 }));
        control.tell(1, "window 3 chrome a title\nend\r");
        control.tell(1, &"\u{e9}".repeat(TOLD + 1));
        let mut lines = BufReader::new(reads).lines().map(Result::unwrap);
        assert_eq!(lines.next().unwrap(), "window 3 chrome a title end ");
        assert_eq!(lines.next().unwrap(), "\u{e9}".repeat(TOLD));
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn a_start_is_answered_before_the_next_question_is_put() {
        let (control, socket) = control("start");
        let asks = asks(&socket, b"launch chrome\nlist\n");
        assert!(matches!(next(&control), Asked::Launch { client: 1, app } if app == "chrome"));
        // Its sound is given the time to be there.
        for _ in 0..50 {
            assert_eq!(control.poll().count(), 0, "the next question came first");
            std::thread::sleep(Duration::from_millis(2));
        }
        control.tell(1, "launched chrome");
        assert!(matches!(next(&control), Asked::List { client: 1 }));
        control.tell(1, "end");
        let mut lines = BufReader::new(asks).lines().map(Result::unwrap);
        assert_eq!((lines.next().unwrap(), lines.next().unwrap()), ("launched chrome".into(), "end".into()));
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn there_are_only_so_many_clients_and_only_so_many_of_them_one_process() {
        let clients = Clients::default();
        let mut number = 0;
        let mut served = |process, how_many| {
            let admitted = |_: &usize| {
                number += 1;
                clients.admit(number, &Arc::new(Client { process, ..Client::new(UnixStream::pair().unwrap().0) }))
            };
            (0..how_many).filter(admitted).count()
        };
        assert_eq!(served(Some(1), OF_ONE_PROCESS + 3), OF_ONE_PROCESS);
        // Those of whom nobody knows what they are.
        assert_eq!(served(None, OF_ONE_PROCESS + 3), OF_ONE_PROCESS);
        let others: usize = (2..200).map(|process| served(Some(process), 1)).sum();
        assert_eq!(others, CLIENTS - 2 * OF_ONE_PROCESS);
        assert_eq!(clients.here.lock().unwrap().served.len(), CLIENTS);

        // Over a socket: whoever is one too many is hung up on, and the others are served as before.
        let (control, socket) = control("many");
        let mut served = Vec::new();
        for number in 1..=OF_ONE_PROCESS as u64 {
            served.push(asks(&socket, b"list\n"));
            assert!(matches!(next(&control), Asked::List { client } if client == number));
        }
        assert_eq!(UnixStream::connect(&socket).unwrap().read(&mut [0; 8]).unwrap(), 0);
        (&served[0]).write_all(b"list\n").unwrap();
        assert!(matches!(next(&control), Asked::List { client: 1 }));
        // One that goes makes room for another.
        served.pop().unwrap().shutdown(Shutdown::Both).unwrap();
        until("one that went is still there", || held(&control.clients.here).connected == OF_ONE_PROCESS - 1);
        served.push(asks(&socket, b"list\n"));
        assert!(matches!(next(&control), Asked::List { client } if client == OF_ONE_PROCESS as u64 + 2));
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn a_line_with_no_end_is_not_read_to_it() {
        let (control, socket) = control("long");
        let client = UnixStream::connect(&socket).unwrap();
        let (piece, mut written) = ([b'a'; 1 << 16], 0);
        while let Ok(more) = (&client).write(&piece) {
            written += more;
            assert!(written < 32 * LONGEST, "{written} bytes and no end");
        }
        assert!(written > LONGEST);
        // As much text as a session sends is no longer than may be.
        let text = "a".repeat(CLIPBOARD_EAGER_BYTES as usize);
        let _offers = asks(&socket, format!("offer {text}\n").as_bytes());
        assert!(matches!(next(&control), Asked::Offer { client: 2, text: came } if came == text));
        // Nor are more keys pressed for one line than that.
        let types = asks(&socket, format!("type 3 {}\ntype 3 {}\n", "a".repeat(KEYS + 1), "a".repeat(KEYS)).as_bytes());
        assert!(matches!(next(&control), Asked::Keys { client: 3, window: 3, strokes } if strokes.len() == KEYS));
        assert_eq!(BufReader::new(types).lines().next().unwrap().unwrap(), format!("failed more than {KEYS} keys at once"));
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn a_turn_takes_so_many_questions_and_one_that_takes_long() {
        let (control, socket) = control("turn");
        // One is back with its next question while those of the others are taken.
        let asking: Vec<_> = (0..OF_ONE_PROCESS).map(|_| asks(&socket, &b"list\n".repeat(1000))).collect();
        let slowly = |asked| {
            std::thread::sleep(Duration::from_millis(5));
            assert!(matches!(asked, Asked::List { .. }));
        };
        until("not as many as there may be are asked in a turn", || control.poll().map(slowly).count() == IN_A_TURN);
        drop(asking);
        until("they are still there", || control.poll().last().is_none() && all_gone(&control));
        // Those who want what takes long wait for one another, and nobody else for them.
        let kills: Vec<_> = (0..3).map(|_| asks(&socket, b"kill a\n")).collect();
        std::thread::sleep(Duration::from_millis(200));
        let _lists = asks(&socket, b"list\n");
        std::thread::sleep(Duration::from_millis(200));
        let turns: Vec<Vec<Asked>> = (0..4).map(|_| control.poll().collect()).collect();
        assert!(matches!(&turns.iter().map(|turn| &turn[..]).collect::<Vec<_>>()[..], [[Asked::List { .. }, Asked::Kill { .. }], [Asked::Kill { .. }], [Asked::Kill { .. }], []]), "{turns:?}");
        drop(kills);
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn what_a_client_hands_over_keeps_its_place_no_longer_than_itself() {
        let (control, socket) = control("hands");
        // Sockets that take an hour to close: with words that are read, and with what is not read any more, as
        // it is hung up on for what it said before that.
        let ((read, _its_other), (unread, _others)) = (closing::played::lingers(3600), closing::played::lingers(3600));
        let client = UnixStream::connect(&socket).unwrap();
        bus::played::hands_over(&client, b"list\n", &[read.as_raw_fd()]).unwrap();
        (&client).write_all(&[&[0xff], &b"no text\n".repeat(8000)[..]].concat()).unwrap();
        bus::played::hands_over(&client, b"list\n", &[unread.as_raw_fd()]).unwrap();
        drop((read, unread));
        assert!(matches!(next(&control), Asked::List { client: 1 }));
        until("its place is still taken", || all_gone(&control));
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn what_is_said_last_is_written_before_the_host_ends_and_whoever_has_hung_up_is_known_to() {
        let (control, socket) = control("last");
        let gone = asks(&socket, b"list\nlist\n");
        assert!(matches!(next(&control), Asked::List { client: 1 }));
        assert!(control.still_there(1));
        // (A program that another test starts just now would have what is only dropped for a moment longer.)
        gone.shutdown(Shutdown::Both).unwrap();
        // Though not all that it said is read.
        assert!(!control.still_there(1));
        // Nor is any more done for it, once it was to be told something.
        asks(&socket, &b"list\n".repeat(20000)).shutdown(Shutdown::Both).unwrap();
        control.tell(1, "end");
        let mut lists = 0;
        until("one that has gone is still served", || {
            for asked in control.poll() {
                if let Asked::List { client } = asked {
                    lists += usize::from(client == 2);
                    control.tell(client, "end");
                }
            }
            lists > 0 && all_gone(&control)
        });
        assert!(lists < 100, "{lists}");
        // The main loop is told of the end of one that wanted to pair.
        asks(&socket, b"list\npair\n").shutdown(Shutdown::Write).unwrap();
        let asked = [next(&control), next(&control), next(&control)];
        assert!(matches!(asked, [Asked::List { client: 3 }, Asked::Pair { client: 3 }, Asked::Gone { client: 3 }]), "{asked:?}");
        let mut client = asks(&socket, b"restart\n");
        assert!(matches!(next(&control), Asked::Restart { client: 4 }));
        control.tell(4, "restarting");
        drop(control);
        client.set_nonblocking(true).unwrap();
        let mut said = [0; 32];
        let read = client.read(&mut said).unwrap();
        assert_eq!(&said[..read], b"restarting\n");
        let _ = std::fs::remove_file(&socket);
    }

    #[test]
    fn a_client_is_the_process_that_connected_whatever_it_says() {
        // Another process than this one at the far end: it connects, says a name, and waits.
        let (control, socket) = control("test");
        let say = "import socket,sys,time; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.sendall(b'link claude https://a.example/\\n'); time.sleep(30)";
        let Ok(mut other) = std::process::Command::new("python3").args(["-I", "-c", say]).arg(&socket).env("SPATIAND_LINKS_TURN", "2").spawn() else {
            eprintln!("no python3 here to connect with");
            return;
        };
        let asked = control.quick.0.recv_timeout(Duration::from_secs(20)).map(|(asked, _)| asked);
        let _ = other.kill();
        let _ = other.wait();
        let _ = std::fs::remove_file(&socket);
        let Ok(Asked::Link { line, said, url, .. }) = asked else { panic!("{asked:?}") };
        assert_eq!((said.as_str(), url.as_str()), ("claude", "https://a.example/"));
        assert_eq!(line.iter().map(|process| (process.pid, process.turn)).collect::<Vec<_>>(), [(other.id() as i32, 2)]);
    }

    #[test]
    fn unread_control_clients_freeze_the_main_loop() {
        use std::os::fd::AsRawFd;
        // Callers that reach the control socket flood `list` and never read a byte back. The main loop
        // answers every one it finds in a turn (`poll`) with a blocking write (`tell`), each able to wait
        // UNREAD before the client is dropped. One such caller holds the loop UNREAD; several hold it that
        // much each, with no limit on how many may connect. The main loop is what sends pictures to the
        // glasses, where a stall of even tens of milliseconds shows, so it must not wait on a caller at all.
        let (control, socket) = control("flood");
        let how_many = 6;
        let mut floods = Vec::new();
        for _ in 0..how_many {
            let client = UnixStream::connect(&socket).unwrap();
            // A small receive buffer: the host's answers fill it after a few hundred, and the next write
            // blocks -- what a caller brings about by setting SO_RCVBUF low, or simply by never reading.
            let small: libc::c_int = 1024;
            // SAFETY: SO_RCVBUF of a socket open for this call.
            unsafe { libc::setsockopt(client.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVBUF, (&small as *const libc::c_int).cast(), std::mem::size_of::<libc::c_int>() as _); }
            (&client).write_all(&b"list\n".repeat(2000)).unwrap();
            floods.push(client);
        }
        // Let every `list` arrive, then take them as the main loop does with poll().
        std::thread::sleep(Duration::from_millis(500));
        let lists: Vec<u64> = control.poll().into_iter().filter_map(|a| matches!(a, Asked::List { .. }).then(|| if let Asked::List { client } = a { client } else { 0 })).collect();
        assert!(lists.len() >= how_many, "only {} lists arrived", lists.len());
        // The main loop answers them, exactly as main.rs does for Asked::List: one `tell` apiece.
        let began = std::time::Instant::now();
        for client in lists {
            control.tell(client, "end");
        }
        let held = began.elapsed();
        drop(floods);
        let _ = std::fs::remove_file(&socket);
        assert!(held < Duration::from_millis(200), "answering unread control clients held the main loop {held:?}");
    }
}
