//! **Whose a process is**: which application of this host's, or nobody's.
//!
//! Asked for every window (which application the device is told it is, and so in whose menu "Open link
//! on computer" is), for every link the opener asks about, and for every one asked of the desktop
//! portal: one answer for all three, [`whose`]. What a process says of itself is no answer, as anybody
//! can put anything in an environment. Two things are:
//!
//! * **what it descends from**, which the kernel says: a process this host started, or one below it;
//! * **the key of its launch** ([`KEY`]): sixteen random bytes that this host puts in an application's
//!   environment when it starts it, and in nobody else's. What has left its parents still has it, and
//!   that is the ordinary case, not the odd one: VS Code's `code` ends once the editor runs, and a
//!   Flatpak's own calls come from its bus proxy, which `flatpak run` starts by way of a process that
//!   ends at once.
//!
//! What can show neither is nobody's. So is an application that an earlier run of this host started and
//! that is still here: its key is that run's.
//!
//! **A process's number is not the process.** It is given back when one ends, and then to another: whoever
//! has the patience can start programs until a number of their own has gone round to one of an
//! application's. So a process is known by its number and when it began, what this host started from the
//! moment that it did ([`Started`]) as well as whoever is asked about ([`Process`]); and what is read of one
//! counts only if it was still there after that ([`line_of`], and `portal::Connected` for the first of a
//! line, whose number is the bus's word from when it connected).
//!
//! Having the key is worth being taken for that application, and no more. Whatever runs as this account
//! and in no sandbox can read it in `/proc`, and can do everything else in the application's name too.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

use spatiand_host_open::{turn, var, Env};

/// The variable an application has the key of its launch in.
pub const KEY: &str = "SPATIAND_REMOTE_KEY";

/// How far up a process's parents are looked through. A line this long is no application's.
const GENERATIONS: usize = 32;

/// How much is read of a process's environment. No real one comes near it.
const MOST_READ: u64 = 1 << 20;

/// How long is waited for what a process has in its own memory ([`in_time`]): this for all of a line, and
/// for each of it no less than this, or one that does not let itself be read would have its parents not
/// read either. And how many processes may be left that did not, and lines be read at once ([`line_later`]).
const SOON: Duration = Duration::from_millis(500);
const AT_LEAST: Duration = Duration::from_millis(20);
const LEFT: usize = 64;

/// The key of a launch. Never written in the log, not even as part of something else.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key([u8; 16]);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a key")
    }
}

impl Key {
    /// From an environment: 32 hexadecimal digits, or it is none.
    fn read(hex: &[u8]) -> Option<Key> {
        let mut key = [0; 16];
        if hex.len() != 2 * key.len() {
            return None;
        }
        for (byte, two) in key.iter_mut().zip(hex.chunks_exact(2)) {
            let digit = |b: u8| (b as char).to_digit(16);
            *byte = (digit(two[0])? * 16 + digit(two[1])?) as u8;
        }
        Some(Key(key))
    }
}

/// The keys of this host's launches, and which application each launch was of. Kept for as long as the
/// host runs: what an application leaves behind when it ends goes on having its key.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Keys(HashMap<Key, String>);

impl Keys {
    /// A key for a new launch of `app`, as its environment is to have it. `None`, said in the log, where
    /// this machine gives no random bytes: such a launch is known by descent alone.
    pub fn cut(&mut self, app: &str) -> Option<String> {
        let mut key = [0; 16];
        if let Err(e) = std::fs::File::open("/dev/urandom").and_then(|mut random| random.read_exact(&mut key)) {
            log::warn!("{app} is started with no key of its own, as this machine gives no random bytes ({e}): what leaves its parents will not be known as its");
            return None;
        }
        self.0.insert(Key(key), app.to_string());
        Some(key.iter().map(|byte| format!("{byte:02x}")).collect())
    }
}

/// **What this host has started, and which application each of it is**: by its number, and by when it began, which
/// is read right after the start. One goes from here when this host has collected it, which is when its number
/// is given back; whoever has that later began later, and is not taken for it, here or where a copy of this is
/// (`route`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Started(HashMap<i32, (String, Option<u64>)>);

impl Started {
    /// Just now, and not collected yet.
    pub fn insert(&mut self, pid: i32, app: String) {
        self.0.insert(pid, (app, began(pid)));
    }

    /// It has been collected: which application it was.
    pub fn remove(&mut self, pid: i32) -> Option<String> {
        self.0.remove(&pid).map(|(app, _)| app)
    }

    /// Each by its number, with its application.
    pub fn iter(&self) -> impl Iterator<Item = (i32, &str)> {
        self.0.iter().map(|(pid, (app, _))| (*pid, app.as_str()))
    }

    /// Which application the process is that has this number and began then, if it is one of these.
    fn is(&self, pid: i32, began: Option<u64>) -> Option<&str> {
        self.0.get(&pid).filter(|(_, its)| its.is_some() && *its == began).map(|(app, _)| app.as_str())
    }

    /// Which application a process comes of, by what the kernel says alone: there at once, whatever any of them
    /// does.
    pub fn above(&self, pid: i32) -> Option<&str> {
        let mut app = None;
        up_from(pid, |_| (), |pid, began, ()| {
            app = self.is(pid, began);
            app.is_some()
        });
        app
    }
}

/// A process, as far as whose it is and what becomes of its links go. **Nothing else of its environment
/// is kept**, so that nothing can be done with it: it says whatever the process wants it to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: i32,
    /// When it began, as [`parent_and_began`] has it. No two that had the same number began together.
    pub began: Option<u64>,
    key: Option<Key>,
    /// It was told that its links open on this computer (`SPATIAND_LINKS=here`).
    pub keeps: bool,
    /// How many times what it came of has been handed on by the opener (`SPATIAND_LINKS_TURN`).
    pub turn: u32,
}

impl Process {
    /// With its environment as `/proc/<pid>/environ` has it.
    pub fn new(pid: i32, environ: &[u8]) -> Process {
        let mut env = Env::new();
        for pair in environ.split(|b| *b == 0) {
            let Some(eq) = pair.iter().position(|b| *b == b'=') else { continue };
            let name = OsStr::from_bytes(&pair[..eq]);
            if [KEY, var::LINKS, var::TURN].iter().any(|wanted| name == *wanted) {
                // The first of a name, as `getenv` has it.
                env.entry(name.to_owned()).or_insert_with(|| OsStr::from_bytes(&pair[eq + 1..]).to_owned());
            }
        }
        Process {
            pid,
            began: None,
            key: env.get(OsStr::new(KEY)).and_then(|key| Key::read(key.as_bytes())),
            keeps: env.get(OsStr::new(var::LINKS)).is_some_and(|links| links == "here"),
            turn: turn(&env),
        }
    }
}

/// What `read` reads of a process's own memory -- its environment, what it was started with. `None` where
/// that is not to be had by `until` ([`soon`]), or in [`AT_LEAST`] where that has passed.
///
/// **Whoever reads it waits while the process has its memory locked, and a process can have it locked for
/// as long as it likes**: it maps a file of a file system of its own, which does not answer. So another
/// thread reads, and is left to wait: one for each such process, which is not waited for again while it goes
/// on, and no more are begun while [`LEFT`] of them wait. **What is known by its key alone is nobody's
/// then.** They cannot be counted for each who causes them, as whose such a process is, is what cannot be
/// read. What the kernel says of a process (`stat`, `status`, `comm`) is there at once whatever it does.
///
/// Whoever calls this waits, for no longer than that. The host's main loop does not, nor does the desktop
/// portal's thread for whoever asks something of it: they have a line read by another ([`line_later`]).
pub fn in_time<T: Send + 'static>(until: Instant, pid: i32, read: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    static WAITED_FOR: Mutex<Vec<i32>> = Mutex::new(Vec::new());
    in_time_among(&WAITED_FOR, until, pid, read)
}

/// Until when is waited for what is read of a process, or of a line of them, from now on.
pub fn soon() -> Instant {
    Instant::now() + SOON
}

/// [`in_time`], with the processes that a thread was left waiting for.
fn in_time_among<T: Send + 'static>(waited_for: &'static Mutex<Vec<i32>>, until: Instant, pid: i32, read: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let waited_for = move || waited_for.lock().unwrap_or_else(PoisonError::into_inner);
    {
        let left = waited_for();
        if left.contains(&pid) || left.len() >= LEFT {
            return None;
        }
    }
    let (tell, told) = channel();
    let reads = move || {
        let got = read();
        let mut left = waited_for();
        left.retain(|one| *one != pid);
        let _ = tell.send(got);
    };
    std::thread::Builder::new().name("spatiand-host-whose".into()).spawn(reads).ok()?;
    match told.recv_timeout(until.saturating_duration_since(Instant::now()).max(AT_LEAST)) {
        Err(RecvTimeoutError::Timeout) => {}
        got => return got.ok(),
    }
    let mut left = waited_for();
    // It may have come just now.
    told.try_recv().map_err(|_| left.push(pid)).ok()
}

/// The process `pid` and those it descends from, nearest first: up to this host itself, or to the first
/// process of all.
pub fn line_of(pid: i32) -> Vec<Process> {
    // One that is not to be read is known by what it descends from alone.
    let until = soon();
    line(pid, |pid| read_environ(pid, until).unwrap_or_default())
}

/// **The same, for one that has to go on meanwhile**: another thread reads it, and there `hear` has it. Where
/// [`LEFT`] are read already, or there is no thread to be had, `hear` has it here and now, by the kernel's word
/// alone.
pub fn line_later(pid: i32, hear: impl FnOnce(Vec<Process>) + Clone + Send + 'static) {
    static READ: LazyLock<Arc<()>> = LazyLock::new(Arc::default);
    line_later_among(&READ, pid, hear);
}

/// [`line_later`], with what everybody has who reads one.
fn line_later_among(read: &Arc<()>, pid: i32, hear: impl FnOnce(Vec<Process>) + Clone + Send + 'static) {
    let (reads, hears) = (read.clone(), hear.clone());
    let thread = move || {
        let _reads = reads;
        hears(line_of(pid));
    };
    let begun = Arc::strong_count(read) <= LEFT + 1 && std::thread::Builder::new().name("spatiand-host-whose".into()).spawn(thread).is_ok();
    if !begun {
        hear(line(pid, |_| Vec::new()));
    }
}

fn line(pid: i32, environ: impl Fn(i32) -> Vec<u8>) -> Vec<Process> {
    let read = |pid| Process::new(pid, &environ(pid));
    let mut line = Vec::new();
    up_from(pid, read, |_, began, process| {
        line.push(Process { began, ..process });
        false
    });
    line
}

/// Go up that line, as far as `is_enough` says: with the number of each, when it began, and what is read of it.
fn up_from<T>(pid: i32, read: impl Fn(i32) -> T, mut is_enough: impl FnMut(i32, Option<u64>, T) -> bool) {
    let me = std::process::id() as i32;
    let (mut next, mut child) = (Some(pid), None);
    for _ in 0..GENERATIONS {
        let Some(pid) = next.filter(|pid| *pid > 1 && *pid != me) else { return };
        let (parent, began) = parent_and_began(pid).unzip();
        let read = read(pid);
        // Asked again, now that it is read: one that ends leaves its children to another before it gives
        // its number back, so while it is still the parent it was that process all along.
        if child.is_some_and(|child| parent_and_began(child).is_none_or(|(parent, _)| parent != pid)) {
            return;
        }
        if is_enough(pid, began, read) {
            return;
        }
        (next, child) = (parent, Some(pid));
    }
}

/// Who made the other end of a connection, or listened on the socket that it was made to, as the kernel has
/// it from then: the process and the user.
pub fn peer(stream: &UnixStream) -> Option<(i32, u32)> {
    let mut who = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut length = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED writes one struct ucred, the size given, of a socket this holds open.
    let told = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut who).cast(), &mut length) };
    (told == 0).then_some((who.pid, who.uid))
}

/// Whether a process is a Spatiand host's: `host` itself, or comes of it, which the kernel says; or has, or
/// comes of one that has, the key of a launch by any.
pub fn is_of_a_host(pid: i32, host: i32) -> bool {
    pid == host || descends(pid, host) || line_of(pid).iter().any(|process| process.key.is_some())
}

/// Whether a process comes of another, by what the kernel says of it, which is there at once.
fn descends(mut pid: i32, from: i32) -> bool {
    for _ in 0..GENERATIONS {
        let Some((parent, _)) = parent_and_began(pid) else { return false };
        if parent == from {
            return true;
        }
        pid = parent;
    }
    false
}

/// When a process began, as [`parent_and_began`] has it.
pub fn began(pid: i32) -> Option<u64> {
    parent_and_began(pid).map(|(_, began)| began)
}

/// A process, by a descriptor: that one, whoever has its number after it. It has something to be read once
/// the process has ended ([`has_ended`]).
pub fn descriptor_of(pid: i32) -> io::Result<OwnedFd> {
    // SAFETY: no memory is touched, and what comes of it is a new descriptor that nobody else has.
    unsafe {
        let descriptor = libc::syscall(libc::SYS_pidfd_open, pid, 0);
        if descriptor < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedFd::from_raw_fd(descriptor as i32))
    }
}

pub fn has_ended(process: &OwnedFd) -> bool {
    crate::bus::wait(&[process.as_raw_fd()], libc::POLLIN, Some(Instant::now()))
}

/// These of the variables that a process was started with, where they are plain text. `None`: it does not
/// let them be read, or not by `until`. What it says of itself: whoever goes by it has to bear that it is not
/// so.
pub fn started_with(pid: i32, variables: &[&str], until: Instant) -> Option<HashMap<String, String>> {
    let environ = read_environ(pid, until)?;
    let mut found = HashMap::new();
    for pair in environ.split(|b| *b == 0) {
        let Some((name, value)) = std::str::from_utf8(pair).ok().and_then(|pair| pair.split_once('=')) else { continue };
        if variables.contains(&name) {
            // The first of a name, as `getenv` has it.
            found.entry(name.to_string()).or_insert_with(|| value.to_string());
        }
    }
    Some(found)
}

/// The parent of a process, and when it began, in the kernel's ticks since this machine did; from
/// `/proc/<pid>/stat`. `None` where it has gone. One that has ended, of which whoever started it has not
/// heard yet, is still there.
fn parent_and_began(pid: i32) -> Option<(i32, u64)> {
    of_stat(&std::fs::read(format!("/proc/{pid}/stat")).ok()?)
}

/// The fourth and the twenty-second of its fields. The second is the program's name in brackets, which may
/// hold blanks and brackets of its own.
fn of_stat(stat: &[u8]) -> Option<(i32, u64)> {
    let after_name = stat.iter().rposition(|b| *b == b')')? + 1;
    let mut fields = std::str::from_utf8(&stat[after_name..]).ok()?.split_ascii_whitespace();
    Some((fields.nth(1)?.parse().ok()?, fields.nth(17)?.parse().ok()?))
}

/// `None` where it may not be read, and where the process does not let it be ([`in_time`]).
fn read_environ(pid: i32, until: Instant) -> Option<Vec<u8>> {
    let read = move || {
        let mut environ = Vec::new();
        let file = std::fs::File::open(format!("/proc/{pid}/environ")).ok()?;
        file.take(MOST_READ).read_to_end(&mut environ).ok()?;
        Some(environ)
    };
    in_time(until, pid, read).unwrap_or_else(|| {
        static SAID: Once = Once::new();
        SAID.call_once(|| log::warn!("process {pid} does not let its environment be read: such a one is known by what it descends from alone (said once)"));
        None
    })
}

/// The processes that know themselves by this number and run a program of this name. In a sandbox it is not the number
/// that they have here: what a Flatpak says of itself is that it is the second or the third process there is.
pub fn who_says_to_be(pid: i32, program: &str) -> Vec<i32> {
    let says = |here: &i32| {
        std::fs::read_to_string(format!("/proc/{here}/status")).is_ok_and(|status| own_number(&status) == Some(pid))
            && std::fs::read_link(format!("/proc/{here}/exe")).is_ok_and(|runs| runs.file_name() == Some(OsStr::new(program)))
    };
    let Ok(all) = std::fs::read_dir("/proc") else { return Vec::new() };
    all.filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok()).filter(says).collect()
}

/// By which number a process knows itself, from its `/proc/<pid>/status`: `NSpid` has its number here and in each pid
/// namespace inside this one that it is in, its own last.
fn own_number(status: &str) -> Option<i32> {
    status.lines().find_map(|line| line.strip_prefix("NSpid:"))?.split_whitespace().last()?.parse().ok()
}

/// Every process of this computer as [`line_of`] has it, with the name the kernel has for it. There are
/// hundreds: not for the main loop.
pub fn everything_here() -> std::io::Result<Vec<(Vec<Process>, String)>> {
    // For all of them together, however many do not let themselves be read.
    let until = soon();
    let mut here = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let Some(pid) = entry?.file_name().to_str().and_then(|name| name.parse().ok()) else { continue };
        let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        let line = line(pid, |pid| read_environ(pid, until).unwrap_or_default());
        here.push((line, name.trim_end().replace(char::is_control, " ")));
    }
    Ok(here)
}

/// **Which application of this host's a process is**, by `line`, the process and those it descends from
/// ([`line_of`]). `None`: it is nobody's. See the top of this file.
pub fn whose(line: &[Process], started: &Started, keys: &Keys) -> Option<String> {
    let by_descent = line.iter().find_map(|process| started.is(process.pid, process.began));
    let by_key = || line.iter().find_map(|process| keys.0.get(process.key.as_ref()?)).map(String::as_str);
    by_descent.or_else(by_key).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_in_a_sandbox_knows_itself_by_another_number() {
        assert_eq!(own_number("Name:\tcat\nNStgid:\t48213\t2\nNSpid:\t48213\t2\nNSpgid:\t48213\t2\n"), Some(2));
        assert_eq!(own_number("Name:\tcat\nNSpid:\t48213\n"), Some(48213));
        assert_eq!((own_number("Name:\tcat\nNSpid:\n"), own_number("")), (None, None));
    }

    /// A process with this environment, as `/proc` would have it.
    fn with(pid: i32, env: &[(&str, &str)]) -> Process {
        let environ: Vec<u8> = env.iter().flat_map(|(key, value)| format!("{key}={value}\0").into_bytes()).collect();
        Process::new(pid, &environ)
    }

    /// The same, of one that began then.
    fn since(began: u64, process: Process) -> Process {
        Process { began: Some(began), ..process }
    }

    /// What was started when, and what of.
    fn started<const N: usize>(these: [(i32, &str, u64); N]) -> Started {
        Started(these.into_iter().map(|(pid, app, began)| (pid, (app.to_string(), Some(began)))).collect())
    }

    /// Numbers that no process of this machine has: Linux gives none above four million. So nothing is
    /// found of them in `/proc`.
    const CLAUDE: i32 = 1_000_000_100;
    const CODE: i32 = 1_000_000_200;
    const ELSE: i32 = 1_000_000_900;

    #[test]
    fn a_process_is_an_applications_by_descent_or_by_the_key_of_its_launch() {
        let mut keys = Keys::default();
        let (claude, code) = (keys.cut("claude").unwrap(), keys.cut("code").unwrap());
        assert_ne!(claude, code);
        let started = started([(CLAUDE, "claude", 7), (CODE, "code", 9)]);
        let whose = |line: &[Process]| whose(line, &started, &keys);
        let is = |app: &str| Some(app.to_string());

        // By descent, whatever is or is not in the environments on the way: a sandbox clears them.
        assert_eq!(whose(&[with(CLAUDE + 3, &[]), with(CLAUDE + 2, &[]), since(7, with(CLAUDE, &[]))]), is("claude"));
        // By its key, for one that has left its parents: itself, or what it comes from.
        assert_eq!(whose(&[with(ELSE, &[(KEY, &claude)])]), is("claude"));
        assert_eq!(whose(&[with(ELSE + 1, &[]), with(ELSE, &[(KEY, &code)])]), is("code"));
        // The kernel's word before anything that can be copied, and the nearest before the others.
        assert_eq!(whose(&[with(CODE + 1, &[(KEY, &claude)]), since(9, with(CODE, &[(KEY, &claude)]))]), is("code"));
        assert_eq!(whose(&[with(ELSE + 1, &[(KEY, &claude)]), with(ELSE, &[(KEY, &code)])]), is("claude"));

        // Neither: nobody's.
        assert_eq!(whose(&[]), None, "one that has gone");
        assert_eq!(whose(&[with(ELSE, &[]), with(ELSE - 100, &[])]), None);
    }

    #[test]
    fn whoever_has_an_applications_number_before_it_or_after_it_is_not_it() {
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id() as i32;
        let mut started = Started::default();
        started.insert(pid, "claude".to_string());
        let by_line = |line: &[Process]| whose(line, &started, &Keys::default());
        let itself = line_of(pid);
        let began = itself[0].began.unwrap();
        assert_eq!((by_line(&itself), started.above(pid)), (Some("claude".into()), Some("claude")));
        // The number has gone round, and is a stranger's; or it was somebody's who had gone when it was looked for.
        for other in [Some(began + 1), Some(began - 1), None] {
            let other = Process { began: other, ..itself[0].clone() };
            assert_eq!(by_line(&[other.clone()]), None);
            assert_eq!(by_line(&[with(ELSE, &[]), other]), None);
        }
        // Here a stranger has it, of whom the kernel says when it began: later than what was started once.
        let earlier = self::started([(pid, "claude", began - 1)]);
        assert_eq!((whose(&itself, &earlier, &Keys::default()), earlier.above(pid)), (None, None));

        // It ends, and is the same for as long as this process has not collected it.
        child.kill().unwrap();
        once(|| std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap().contains(") Z ").then_some(()));
        assert_eq!((by_line(&line_of(pid)), started.above(pid)), (Some("claude".into()), Some("claude")));
        // It asked before it ended, and is still it.
        child.wait().unwrap();
        assert_eq!((by_line(&itself), by_line(&line_of(pid)), started.above(pid)), (Some("claude".into()), None, None));
        assert_eq!((started.remove(pid), started.remove(pid)), (Some("claude".into()), None));
        assert_eq!(whose(&itself, &started, &Keys::default()), None);
        // What was collected before it was entered here is nobody, and so is whoever has its number then.
        started.insert(pid, "claude".to_string());
        assert_eq!(whose(&[Process { began: None, ..itself[0].clone() }], &started, &Keys::default()), None);
    }

    #[test]
    fn of_its_line_in_proc_the_parent_and_the_beginning_are_read() {
        let stat = |name: &str| format!("4711 ({name}) S 812 4711 4711 0 -1 4194560 1 2 3 4 5 6 7 8 20 0 3 0 9876543 10 11\n");
        for name in ["sleep", "a b", ") S 1 2 (", "", "\u{e9})"] {
            assert_eq!(of_stat(stat(name).as_bytes()), Some((812, 9876543)), "{name:?}");
        }
        let mut other = stat("x").into_bytes();
        other[6] = 0xff;
        assert_eq!(of_stat(&other), Some((812, 9876543)), "a name of an older alphabet");
        for none in ["", "4711", "4711 (sleep)", "4711 (sleep) S", "4711 (sleep) S 812 4711 4711 0 -1", "4711 (sleep) S x 4711 4711 0 -1 0 1 2 3 4 5 6 7 8 20 0 3 0 9876543"] {
            assert_eq!(of_stat(none.as_bytes()), None, "{none:?}");
        }
        // As the kernel writes it: this process began before a child of its, and is that one's parent.
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let (parent, began) = parent_and_began(child.id() as i32).unwrap();
        assert_eq!(parent, std::process::id() as i32);
        assert!(began >= parent_and_began(parent).unwrap().1);
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn what_a_process_says_of_itself_makes_it_nobodys_application() {
        let mut keys = Keys::default();
        let key = keys.cut("claude").unwrap();
        let mut earlier = Keys::default();
        let earlier = earlier.cut("claude").unwrap();
        let not_quite = format!("{}{}", &key[..31], if key.ends_with('0') { "1" } else { "0" });
        for env in [
            // Everything that is no secret: the names, and this host's own socket.
            vec![("SPATIAND_REMOTE_APP", "claude"), (var::APP, "claude"), (var::SOCKET, "/run/user/1000/spatiand-host/control")],
            // A key of nobody's: an earlier run's, one digit wrong, a part, too much, none.
            vec![(KEY, earlier.as_str())],
            vec![(KEY, not_quite.as_str())],
            vec![(KEY, &key[..30])],
            vec![(KEY, "")],
            vec![(KEY, "claude")],
            vec![(KEY, "+0+0+0+0+0+0+0+0+0+0+0+0+0+0+0+0")],
        ] {
            assert_eq!(whose(&[with(900, &env)], &Started::default(), &keys), None, "{env:?}");
        }
        assert_eq!(whose(&[with(900, &[(KEY, &format!("{key}0"))])], &Started::default(), &keys), None);
        assert_eq!(whose(&[with(900, &[(KEY, &key)])], &Started::default(), &keys), Some("claude".into()));
        // And it is in no line of the log, whatever is written there of a process.
        assert!(!format!("{:?}", with(900, &[(KEY, &key)])).contains(&key[..8]));
    }

    #[test]
    fn of_an_environment_three_things_are_read_and_nothing_else() {
        let read = |environ: &[u8]| Process::new(7, environ);
        let nothing = Process { pid: 7, began: None, key: None, keeps: false, turn: 0 };
        for environ in [&b""[..], b"\0\0", b"=", b"SPATIAND_LINKS", b"XSPATIAND_LINKS=here\0", b"SPATIAND_LINKS=her\0", b"SPATIAND_LINKS_TURN=-1\0SPATIAND_LINKS_TURN2=2\0", b"\xff=\xfe\0"] {
            assert_eq!(read(environ), nothing, "{environ:?}");
        }
        let mut told = read(b"PATH=/its/own\0SPATIAND_LINKS=here\0LD_PRELOAD=/its/own.so\0SPATIAND_LINKS_TURN=2\0SPATIAND_LINKS_TURN=1\0");
        assert_eq!((told.keeps, told.turn), (true, 2), "the first of a name");
        (told.keeps, told.turn) = (false, 0);
        assert_eq!(told, nothing);
        assert_eq!(read(format!("SPATIAND_LINKS_TURN={}", u32::MAX).as_bytes()).turn, u32::MAX);
        assert_eq!(read(b"SPATIAND_LINKS_TURN=99999999999").turn, 0);
    }

    /// Wait until `found` finds something, as a program is not yet the one it will be right after it was
    /// started: its environment is still that of what started it.
    fn once<T>(mut found: impl FnMut() -> Option<T>) -> T {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(found) = found() {
                return found;
            }
            assert!(Instant::now() < until, "it never came");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_process_that_has_left_its_parents_is_still_known() {
        // As an application's whose launcher ended once it ran.
        let mut keys = Keys::default();
        let key = keys.cut("code").unwrap();
        let mut child = std::process::Command::new("sleep").arg("30").env(KEY, key).spawn().unwrap();
        let line = once(|| Some(line_of(child.id() as i32)).filter(|line| line.first().is_some_and(|process| process.key.is_some())));
        // It is this process's own, and there its line ends: as the host's would, had it started it.
        assert_eq!(line.len(), 1);
        assert_eq!(whose(&line, &Started::default(), &keys), Some("code".into()));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(whose(&line_of(child.id() as i32), &Started::default(), &keys), None);
    }

    #[test]
    fn nobody_is_kept_by_a_process_that_does_not_let_itself_be_read() {
        static WAITED_FOR: Mutex<Vec<i32>> = Mutex::new(Vec::new());
        let ask = |pid: i32, read: Box<dyn FnOnce() -> u8 + Send>| {
            let began = Instant::now();
            (in_time_among(&WAITED_FOR, soon(), pid, read), began.elapsed())
        };
        assert_eq!(ask(ELSE, Box::new(|| 1)).0, Some(1));
        // One that has its memory locked: given up in time, and not waited for again while it has.
        let (unlocks, locked) = channel::<()>();
        let (got, took) = ask(ELSE, Box::new(move || u8::from(locked.recv().is_ok())));
        assert!(got.is_none() && took >= SOON, "{got:?} after {took:?}");
        let (got, took) = ask(ELSE, Box::new(|| 2));
        assert!(got.is_none() && took < SOON, "{got:?} after {took:?}");
        // The others are read as ever, though the time for their line is up; and so is that one, once it can be.
        assert_eq!(ask(ELSE + 1, Box::new(|| 3)).0, Some(3));
        once(|| in_time_among(&WAITED_FOR, Instant::now(), ELSE + 2, || 3));
        drop(unlocks);
        once(|| ask(ELSE, Box::new(|| 4)).0.filter(|got| *got == 4));
        assert!(WAITED_FOR.lock().unwrap().is_empty());
        // Nor for many of them: no thread more is left waiting.
        WAITED_FOR.lock().unwrap().extend(0..LEFT as i32);
        assert_eq!(ask(ELSE, Box::new(|| 5)).0, None);
        WAITED_FOR.lock().unwrap().clear();
        assert_eq!(ask(ELSE, Box::new(|| 6)).0, Some(6));
        // One that fails is no one to wait for.
        assert_eq!(ask(ELSE, Box::new(|| panic!("reading it fails"))).0, None);
        assert_eq!(ask(ELSE, Box::new(|| 7)).0, Some(7));
    }

    #[test]
    fn a_line_is_read_by_another_thread_or_where_there_are_too_many_not_waited_for() {
        let mut keys = Keys::default();
        let key = keys.cut("code").unwrap();
        let mut child = std::process::Command::new("sleep").arg("30").env(KEY, key).spawn().unwrap();
        let pid = child.id() as i32;
        let read = Arc::new(());
        let line = || {
            let (tell, told) = channel();
            line_later_among(&read, pid, move |line| tell.send((line, std::thread::current().id())).unwrap());
            let (line, by) = told.recv().unwrap();
            assert_eq!((line.len(), line[0].pid, line[0].began), (1, pid, began(pid)));
            (line[0].key.is_some(), by == std::thread::current().id())
        };
        once(|| (line() == (true, false)).then_some(()));
        // It has given its place back, and one is enough.
        let mut others: Vec<_> = (1..LEFT).map(|_| read.clone()).collect();
        once(|| (Arc::strong_count(&read) == LEFT).then_some(()));
        assert_eq!(line(), (true, false));
        once(|| (Arc::strong_count(&read) == LEFT).then_some(()));
        // With none left, it is the kernel's word alone, here and now.
        others.push(read.clone());
        assert_eq!(line(), (false, true));
        drop(others);
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn everything_that_runs_here_is_found_with_its_name() {
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id() as i32;
        let name = once(|| {
            let here = everything_here().unwrap();
            here.into_iter().find(|(line, _)| line.first().is_some_and(|process| process.pid == pid)).map(|(_, name)| name).filter(|name| name == "sleep")
        });
        assert_eq!(name, "sleep");
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_process_is_known_with_those_it_descends_from_up_to_this_one() {
        // A shell that waits on another program: the program, the shell, and there it ends, as this
        // process -- the host, in the host -- is no part of the line.
        let mut shell = {
            use std::os::unix::process::CommandExt;
            std::process::Command::new("sh")
                .args(["-c", "env SPATIAND_LINKS_TURN=2 sleep 30 & wait"])
                .env(var::TURN, "1")
                .process_group(0)
                .spawn()
                .unwrap()
        };
        let children = format!("/proc/{0}/task/{0}/children", shell.id());
        let line = once(|| {
            let child = std::fs::read_to_string(&children).unwrap_or_default().split_whitespace().next()?.parse().ok()?;
            Some(line_of(child)).filter(|line| line.first().is_some_and(|process| process.turn == 2))
        });
        // SAFETY: a signal to the process group made above.
        unsafe { libc::kill(-(shell.id() as i32), libc::SIGKILL) };
        shell.wait().unwrap();
        assert_eq!(line.iter().map(|process| process.turn).collect::<Vec<_>>(), [2, 1], "{line:?}");
        assert_eq!(line[1].pid, shell.id() as i32);
        assert!(line_of(0).is_empty() && line_of(1).is_empty() && line_of(std::process::id() as i32).is_empty());
    }
}
