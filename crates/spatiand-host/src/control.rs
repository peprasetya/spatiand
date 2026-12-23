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
//! → list                            what is open
//! ← window 3 chrome <title>         one line each, then
//! ← end
//! → running                         what runs here for an application, with a window or without
//! ← program 4711 chrome <name>      its processes, one line each, then
//! ← end | failed <why>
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

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::whose::{everything_here, line_of, Process};

/// How long an answer waits for a client that does not read the ones before it, which is hung up on then:
/// the main loop writes them, and has more to do.
const UNREAD: Duration = Duration::from_millis(500);

/// Something a command-line client asked for.
#[derive(Debug)]
pub enum Asked {
    /// Open the pairing window, and tell this client its code and what happens.
    Pair { client: u64 },
    /// The client went away. A pairing it started is cancelled: nobody is left who saw its code.
    Gone { client: u64 },
    /// Start this catalogue entry, exactly as if the headset had asked. What the settings
    /// app's Open button sends.
    Launch { client: u64, app: String },
    /// What is open, one line per window.
    List { client: u64 },
    /// What runs here for the applications, one line per process. `here`: every process there is.
    Running { client: u64, here: std::io::Result<Vec<(Vec<Process>, String)>> },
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
    /// Paste the clipboard into a pipe, as an application would, and say what came out.
    Clipboard { client: u64 },
    /// Put this text on the clipboard as a session would by announcing it, with no session
    /// needed: for trying a paste here by an application of either protocol.
    Offer { client: u64, text: String },
    /// A program here asks for a link to be opened: send it to the session, or say why not. See
    /// `links`. `line` is its process and those it descends from, by which this host knows whose it is
    /// (`whose`), and `said` what it calls itself, which proves nothing.
    Link { client: u64, line: Vec<Process>, said: String, url: String },
}

/// Where the socket is.
pub fn path() -> PathBuf {
    spatiand_host_catalog::control_socket_path()
}

/// The listening end, held by the host's main loop.
pub struct Control {
    inbox: Receiver<Asked>,
    clients: Arc<Mutex<HashMap<u64, UnixStream>>>,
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

        let (tx, inbox) = channel();
        let clients: Arc<Mutex<HashMap<u64, UnixStream>>> = Arc::default();
        {
            let clients = clients.clone();
            std::thread::Builder::new()
                .name("spatiand-host-control".into())
                .spawn(move || accept(listener, tx, clients))
                .map_err(|e| format!("could not start the control thread: {e}"))?;
        }
        Ok(Control { inbox, clients })
    }

    pub fn poll(&self) -> Vec<Asked> {
        self.inbox.try_iter().collect()
    }

    /// A second handle on one client's stream, for an answer that arrives on another thread.
    pub fn writer(&self, client: u64) -> Option<UnixStream> {
        self.clients.lock().ok()?.get(&client)?.try_clone().ok()
    }

    /// Whether a client is still there to be answered: it has not hung up. Looked at without
    /// waiting and without taking anything it said. For a question whose asker gives up after a
    /// while (`link`): one answered after it has gone is not acted on, as it has already been done
    /// another way.
    pub fn still_there(&self, client: u64) -> bool {
        use std::os::fd::AsRawFd;
        let Ok(clients) = self.clients.lock() else { return false };
        let Some(stream) = clients.get(&client) else { return false };
        let mut byte = 0u8;
        // SAFETY: a peek of at most one byte into a byte of this frame, on a socket this holds open.
        let seen = unsafe { libc::recv(stream.as_raw_fd(), (&mut byte as *mut u8).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
        // Nothing waiting is a client still there; none at all, a hang-up.
        seen > 0 || (seen < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock)
    }

    /// Say one line to one client. A client that has gone is not an error.
    pub fn tell(&self, client: u64, line: &str) {
        tell_now(&self.clients, client, line);
    }
}

fn accept(listener: UnixListener, tx: Sender<Asked>, clients: Arc<Mutex<HashMap<u64, UnixStream>>>) {
    let mut next = 1u64;
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let client = next;
        next += 1;
        if let Ok(writer) = stream.try_clone() {
            let _ = writer.set_write_timeout(Some(UNREAD));
            if let Ok(mut clients) = clients.lock() {
                clients.insert(client, writer);
            }
        }
        let tx = tx.clone();
        let clients = clients.clone();
        let process = process_of(&stream);
        let _ = std::thread::Builder::new()
            .name(format!("spatiand-host-control-{client}"))
            .spawn(move || {
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    let line = line.trim();
                    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
                    let rest = rest.trim().to_string();
                    let asked = match word {
                        "pair" => Asked::Pair { client },
                        "launch" if !rest.is_empty() => Asked::Launch { client, app: rest },
                        "list" => Asked::List { client },
                        // Read here, on this client's own thread, and while it waits.
                        "running" => Asked::Running { client, here: everything_here() },
                        "close" => match rest.parse() {
                            Ok(window) => Asked::Close { client, window },
                            Err(_) => continue,
                        },
                        "kill" if !rest.is_empty() => Asked::Kill { client, app: rest },
                        "restart" => Asked::Restart { client },
                        "clipboard" => Asked::Clipboard { client },
                        "offer" if !rest.is_empty() => Asked::Offer { client, text: rest },
                        // The link is the last word, as it has no space in it. Whose it is is
                        // looked up here, on this client's own thread, and while it waits.
                        "link" => match rest.rsplit_once(' ') {
                            Some((said, url)) if !url.is_empty() => Asked::Link {
                                client,
                                line: process.map(line_of).unwrap_or_default(),
                                said: said.trim().to_string(),
                                url: url.to_string(),
                            },
                            _ => {
                                tell_now(&clients, client, "failed link <application> <address>");
                                continue;
                            }
                        },
                        "input" => match parse_input(&rest) {
                            Ok((window, input)) => Asked::Input { client, window, input },
                            Err(why) => {
                                tell_now(&clients, client, &format!("failed {why}"));
                                continue;
                            }
                        },
                        "key" | "type" => {
                            let (window, what) = rest.split_once(' ').unwrap_or((&rest, ""));
                            let strokes = if word == "key" {
                                what.split_whitespace()
                                    .map(spatiand_stream::keys::chord)
                                    .collect::<Result<Vec<_>, _>>()
                            } else {
                                spatiand_stream::keys::typing(what)
                            };
                            match (window.parse(), strokes) {
                                (Ok(window), Ok(strokes)) => Asked::Keys { client, window, strokes },
                                (Err(_), _) => {
                                    tell_now(&clients, client, &format!("failed {window:?} is not a window number"));
                                    continue;
                                }
                                (_, Err(why)) => {
                                    tell_now(&clients, client, &format!("failed {why}"));
                                    continue;
                                }
                            }
                        }
                        _ => continue,
                    };
                    if tx.send(asked).is_err() {
                        break;
                    }
                }
                let _ = tx.send(Asked::Gone { client });
                if let Ok(mut clients) = clients.lock() {
                    clients.remove(&client);
                }
            });
    }
}

/// The process that connected, as the kernel has it.
fn process_of(stream: &UnixStream) -> Option<i32> {
    use std::os::fd::AsRawFd;
    let mut who = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED writes one struct ucred, the size given, of a socket this holds open.
    let told = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut who as *mut libc::ucred).cast(), &mut length) };
    (told == 0 && who.pid > 0).then_some(who.pid)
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

fn tell_now(clients: &Mutex<HashMap<u64, UnixStream>>, client: u64, line: &str) {
    if let Ok(mut clients) = clients.lock() {
        if let Some(stream) = clients.get_mut(&client) {
            if writeln!(stream, "{line}").is_err() {
                let _ = stream.shutdown(std::net::Shutdown::Both);
                clients.remove(&client);
            }
        }
    }
}

/// `spatiand-host --pair` against a host that is already running.
///
/// Returns `None` when there is no running host to talk to, so the caller can fall back to
/// starting one itself. Otherwise runs the whole conversation at the terminal and returns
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
        let listener = UnixListener::bind(&socket).unwrap();
        let (tx, inbox) = channel();
        let clients: Arc<Mutex<HashMap<u64, UnixStream>>> = Arc::default();
        let control = Control { inbox, clients: clients.clone() };
        std::thread::spawn(move || accept(listener, tx, clients));
        (control, socket)
    }

    #[test]
    fn a_client_that_reads_no_answer_keeps_nobody() {
        let (control, socket) = control("unread");
        let next = || control.inbox.recv_timeout(Duration::from_secs(20)).unwrap();
        let asks = |what: &[u8]| {
            let mut client = UnixStream::connect(&socket).unwrap();
            client.write_all(what).unwrap();
            client
        };
        // Told on its own thread that it asks for nothing, over and over; and it is hung up on.
        let deaf = asks(&b"link\n".repeat(2000));
        assert!(matches!(next(), Asked::Gone { client: 1 }));
        // Told by the main loop.
        let deafer = asks(b"list\n");
        assert!(matches!(next(), Asked::List { client: 2 }));
        let began = std::time::Instant::now();
        (0..2000).for_each(|_| control.tell(2, "end"));
        assert!(began.elapsed() < 4 * UNREAD, "the main loop waited {:?}", began.elapsed());
        assert!(matches!(next(), Asked::Gone { client: 2 }));
        // Whoever reads what they asked for is told all of it.
        let reads = asks(b"list\n");
        assert!(matches!(next(), Asked::List { client: 3 }));
        let lines = std::thread::spawn(move || BufReader::new(reads).lines().take(2000).filter(|line| line.as_deref().is_ok_and(|line| line == "end")).count());
        (0..2000).for_each(|_| control.tell(3, "end"));
        assert_eq!(lines.join().unwrap(), 2000);
        drop((deaf, deafer));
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
        let asked = control.inbox.recv_timeout(Duration::from_secs(20));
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
