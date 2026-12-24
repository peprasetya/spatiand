//! A connection to PipeWire, kept: made as soon as there is a PipeWire to connect to, and again whenever that
//! has been started again.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::abi::{self, call, pw_context, pw_loop, spa_hook, spa_interface, spa_pod, Library};
use crate::graph::{is_device, is_stream, Graph, Node, Properties};
use crate::pod;
use crate::stream::{Fills, Kept, Made, News, Sample, State, Stream, Wish};

/// How a connection is made, and what is heard over it.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// What the connection says of itself besides what PipeWire's library fills in (the program and its process).
    pub properties: Vec<(String, String)>,
    /// What each of its streams says of itself, where its own wish says nothing else.
    pub streams: Vec<(String, String)>,
    /// Whether [`Node::muted`] is told of streams.
    pub mutes: bool,
    /// Whether outputs and inputs say all there is of them, how loud they are among that, and can be set
    /// ([`Hands::set_volume`]).
    pub devices: bool,
}

/// A connection to PipeWire, for as long as this or anything made with it is held, whether there is a PipeWire
/// or not.
pub struct Client {
    to: Arc<Shared>,
    next: AtomicU64,
}

/// What is told of the graph, on the connection's thread.
type Watcher = Box<dyn FnMut(Option<&Graph>, &mut Hands) + Send>;

impl Client {
    /// A connection for streams alone.
    pub fn start(options: Options) -> std::io::Result<Client> {
        Client::with(options, None)
    }

    /// A connection that tells of the graph: `changed` is called with all of it as it is, once it has all been
    /// heard and then whenever something in it has changed, or [`Client::look_again`] asks; and with None as
    /// PipeWire goes.
    pub fn watching(options: Options, changed: impl FnMut(Option<&Graph>, &mut Hands) + Send + 'static) -> std::io::Result<Client> {
        Client::with(options, Some(Box::new(changed)))
    }

    fn with(options: Options, watcher: Option<Watcher>) -> std::io::Result<Client> {
        // SAFETY: a new descriptor, or an error.
        let bell = unsafe {
            let fd = libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK);
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            OwnedFd::from_raw_fd(fd)
        };
        let to = Arc::new(Shared { said: Mutex::default(), told: Mutex::default(), bell });
        let shared = to.clone();
        std::thread::Builder::new().name("pipewire-client".into()).spawn(move || Thread::new(shared, options, watcher).run())?;
        Ok(Client { to, next: AtomicU64::new(1) })
    }

    /// Have `changed` called again although nothing in the graph has: what it looks for has.
    pub fn look_again(&self) {
        self.to.tell(Command::Look);
    }

    /// Call this too, each time after `changed` has been called ([`Client::watching`]) and on the same thread: for
    /// whoever waits for what `changed` hands on. One at a time.
    pub fn and_then_tell(&self, told: impl Fn() + Send + 'static) {
        *self.to.told.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(told));
    }

    /// A sound that is asked for as it is to be played; see [`Fills`]. `told` is called on the connection's
    /// thread.
    pub fn plays<S: Sample>(&self, wish: &Wish, fills: impl Fills<S>, told: impl FnMut(State) + Send + 'static) -> Stream {
        self.add(Kept::plays(wish, fills, Box::new(told)))
    }

    /// A sound that is handed on as it is recorded: `takes` is given each piece as it comes, on PipeWire's own
    /// thread, and is bound by the same as [`Fills`].
    pub fn records<S: Sample>(&self, wish: &Wish, takes: impl FnMut(&[S]) + Send + 'static, told: impl FnMut(State) + Send + 'static) -> Stream {
        self.add(Kept::records(wish, takes, Box::new(told)))
    }

    fn add(&self, kept: Kept) -> Stream {
        let (id, resting) = (self.next.fetch_add(1, SeqCst), kept.resting.clone());
        self.to.tell(Command::Add(id, Box::new(kept)));
        Stream { id, to: self.to.clone(), resting }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.to.tell(Command::End);
    }
}

/// What the thread is told.
pub(crate) enum Command {
    Add(u64, Box<Kept>),
    Remove(u64),
    Look,
    End,
}

/// What a client and its streams have of the thread.
pub(crate) struct Shared {
    said: Mutex<Vec<Command>>,
    /// Whoever is told after the watcher.
    told: Mutex<Option<Box<dyn Fn() + Send>>>,
    bell: OwnedFd,
}

impl Shared {
    pub(crate) fn tell(&self, command: Command) {
        self.said.lock().unwrap_or_else(|e| e.into_inner()).push(command);
        self.ring();
    }

    /// Wake the thread. Waits for nothing, so PipeWire's own thread may.
    pub(crate) fn ring(&self) {
        // SAFETY: eight bytes that are there. It fails only where it has been rung 2^64 times unheard.
        unsafe { libc::write(self.bell.as_raw_fd(), (&1u64 as *const u64).cast(), 8) };
    }

    fn watcher_was_told(&self) {
        if let Some(told) = &*self.told.lock().unwrap_or_else(|e| e.into_inner()) {
            told();
        }
    }

    fn heard(&self) -> Vec<Command> {
        let mut rung = 0u64;
        // SAFETY: as above. It is empty where nobody rang.
        unsafe { libc::read(self.bell.as_raw_fd(), (&mut rung as *mut u64).cast(), 8) };
        std::mem::take(&mut *self.said.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// What can be done to the graph by whoever is told of it.
pub struct Hands<'a> {
    connection: Option<&'a mut Connection>,
    again: &'a mut Option<Instant>,
}

impl Hands<'_> {
    /// Have the session manager join this stream to that device and to nothing else, as a mixer does when a
    /// sound is given another output. Whether there is a session manager to ask: it is one that does it, and
    /// where it does not agree nothing happens. Asked for again what it was asked for before, it looks again.
    ///
    /// It takes the device's [`Node::serial`]. A name is taken without a word, and ignored.
    pub fn move_to(&mut self, stream: u32, serial: u64) -> bool {
        let Some(connection) = self.connection.as_deref_mut() else { return false };
        // SAFETY: on the connection's thread, and the connection is there.
        unsafe { connection.move_to(stream, serial) }
    }

    /// Have this output or input so loud, as a mixer shows it: every channel of it.
    pub fn set_volume(&mut self, node: u32, volume: f32) -> bool {
        self.set_level(node, Some(volume), None)
    }

    pub fn set_muted(&mut self, node: u32, muted: bool) -> bool {
        self.set_level(node, None, Some(muted))
    }

    fn set_level(&mut self, node: u32, volume: Option<f32>, muted: Option<bool>) -> bool {
        let Some(connection) = self.connection.as_deref_mut() else { return false };
        // SAFETY: as above.
        unsafe { connection.set_level(node, volume, muted) }
    }

    /// Have the session manager give this output or input to whoever asks for none, now and when it is started again;
    /// what plays or records there already is moved by it. False where there is none to tell.
    pub fn choose(&mut self, node: &Node) -> bool {
        let Some(connection) = self.connection.as_deref_mut() else { return false };
        // SAFETY: as above.
        unsafe { connection.choose(node) }
    }

    /// Tell the client this stream is of that something is the matter with it, as a session manager does.
    #[cfg(test)]
    pub fn complain(&mut self, stream: u32, client: u32, why: &CStr) {
        let Some(connection) = self.connection.as_deref_mut() else { return };
        // SAFETY: as above.
        unsafe {
            connection.bind(client, CLIENT, None);
            call!(connection.bound[&client].proxy => abi::pw_client_methods, error, stream, -libc::ENOENT, why.as_ptr());
        }
    }

    /// Be told again in this time, if nothing has changed before: for what ought to change, and may not.
    pub fn look_again_in(&mut self, time: Duration) {
        *self.again = Some(Instant::now() + time);
    }
}

/// How often a connection is tried for before the next sign of a PipeWire is waited for, and how long after the
/// one before the first and each next is made, doubled each time: 0.6 s in all. A socket is there a moment before
/// anybody listens at it.
const TRIES: u32 = 6;
const FIRST: Duration = Duration::from_millis(10);

/// The connection's thread.
struct Thread {
    shared: Arc<Shared>,
    options: Options,
    watcher: Option<Watcher>,
    streams: BTreeMap<u64, Wanted>,
    connection: Option<Connection>,
    /// Where its socket comes to be: while there is no PipeWire.
    door: Option<Door>,
    /// How often it has been tried since there was last reason to, and when it is tried next.
    tried: u32,
    next: Option<Instant>,
    /// When the watcher asked to be told again.
    again: Option<Instant>,
    /// Whether it has been said that there is no PipeWire.
    complained: bool,
}

/// A stream that is asked for, and as it is in the graph.
struct Wanted {
    kept: Box<Kept>,
    made: Option<Made>,
    /// When it was last made over this connection, or tried to be.
    since: Option<Instant>,
    /// How often in a row it did not last for [`ANEW`].
    short: u32,
    /// Whether it has been said that it is not there.
    failed: bool,
}

/// A stream that has ended is made again with whatever happens next, its own end or a sound to play among that; but
/// not within this since it was made, or what ended it would be answered as often as it does so. Where nothing happens
/// it is made this long after, twice as long after the second time in a row, and so on; and after [`TRIES`] such only
/// with what happens next.
const ANEW: Duration = Duration::from_secs(1);

impl Thread {
    fn new(shared: Arc<Shared>, options: Options, watcher: Option<Watcher>) -> Thread {
        let door = Door::watched(&options.properties);
        Thread { shared, options, watcher, streams: BTreeMap::new(), connection: None, door, tried: 0, next: Some(Instant::now()), again: None, complained: false }
    }

    fn run(mut self) {
        loop {
            self.wait();
            let mut look = false;
            for command in self.shared.heard() {
                match command {
                    Command::Add(id, kept) => {
                        self.streams.insert(id, Wanted { kept, made: None, since: None, short: 0, failed: false });
                    }
                    Command::Remove(id) => {
                        if let Some(mut wanted) = self.streams.remove(&id) {
                            wanted.end();
                        }
                    }
                    Command::Look => look = true,
                    Command::End => return self.leave(),
                }
            }
            if self.connection.is_none() {
                self.connect();
            }
            if let Err(why) = self.hear() {
                self.lost(&why);
            }
            self.make_streams();
            self.tell(look);
        }
    }

    /// Until something has happened: something said here, by PipeWire, or in the folder of its socket; or what
    /// was put off is due.
    fn wait(&mut self) {
        let mut at = [self.shared.bell.as_raw_fd(), -1, -1].map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
        match &self.connection {
            Some(connection) => at[1].fd = connection.fd,
            None => at[2].fd = self.door.as_ref().map_or(-1, |door| door.fd.as_raw_fd()),
        }
        let due = match &self.connection {
            None => self.next,
            Some(connection) => {
                let anew = self.streams.values().filter(|_| connection.met).filter_map(Wanted::due);
                self.again.into_iter().chain(anew).min()
            }
        };
        // Up to the next whole millisecond: not to be woken just before it is due.
        let timeout = due.map_or(-1, |due| due.saturating_duration_since(Instant::now()).as_micros().div_ceil(1000) as c_int);
        // SAFETY: three of them, as is said. A descriptor below zero is not looked at.
        unsafe { libc::poll(at.as_mut_ptr(), at.len() as libc::nfds_t, timeout) };
        if self.connection.is_none() && self.door.as_ref().is_some_and(Door::has_changed) {
            (self.tried, self.next) = (0, Some(Instant::now()));
        }
    }

    fn connect(&mut self) {
        if self.next.is_none_or(|next| next > Instant::now()) {
            return;
        }
        // SAFETY: this thread is the only one that has it.
        match unsafe { Connection::make(&self.options, self.watcher.is_some()) } {
            Ok(connection) => {
                self.connection = Some(connection);
                self.next = None;
            }
            Err(why) => self.put_off(&why),
        }
    }

    /// It is not there: tried again a few times, and then only at the next sign of it.
    fn put_off(&mut self, why: &str) {
        self.next = (self.tried < TRIES).then(|| Instant::now() + FIRST * 2u32.pow(self.tried));
        self.tried += 1;
        if self.next.is_none() && !self.complained {
            self.complained = true;
            log::info!("PipeWire is not here ({why}){}", if self.door.is_some() { ": connected to as soon as it is" } else { "" });
        }
    }

    /// Hear what PipeWire has said, and what has become of the streams.
    fn hear(&mut self) -> Result<(), String> {
        let Some(connection) = self.connection.as_mut() else { return Ok(()) };
        // SAFETY: on its thread.
        if unsafe { connection.hear(&self.options) }? {
            (self.tried, self.complained, self.door) = (0, false, None);
        }
        for wanted in self.streams.values_mut() {
            wanted.hear();
        }
        Ok(())
    }

    /// PipeWire has gone, and everything with it.
    fn lost(&mut self, why: &str) {
        let Some(connection) = self.connection.take() else { return };
        let met = connection.met;
        self.end(connection);
        if met {
            log::info!("PipeWire has gone ({why})");
            for wanted in self.streams.values_mut() {
                (wanted.kept.told)(State::Gone);
            }
            if let Some(watcher) = &mut self.watcher {
                watcher(None, &mut Hands { connection: None, again: &mut self.again });
                self.shared.watcher_was_told();
            }
        }
        self.again = None;
        // Watched before it is tried for, so that what comes between the two is seen.
        if self.door.is_none() {
            self.door = Door::watched(&self.options.properties);
        }
        // It may have been started again already, and its socket be held for it. Where it was never met, this is
        // one more try that failed.
        self.put_off(why);
    }

    fn end(&mut self, connection: Connection) {
        for wanted in self.streams.values_mut() {
            wanted.end();
            (wanted.since, wanted.short, wanted.failed) = (None, 0, false);
        }
        // SAFETY: on its thread, and nothing is left that was made over it.
        unsafe { connection.end() };
    }

    fn leave(mut self) {
        if let Some(connection) = self.connection.take() {
            self.end(connection);
        }
    }

    fn make_streams(&mut self) {
        let Some(connection) = self.connection.as_ref().filter(|connection| connection.met) else { return };
        for wanted in self.streams.values_mut().filter(|wanted| wanted.made.is_none()) {
            if wanted.since.is_some_and(|since| since.elapsed() < ANEW) {
                // Whoever has a sound to play says so again.
                wanted.kept.resting.store(true, SeqCst);
                continue;
            }
            wanted.since = Some(Instant::now());
            // SAFETY: on the connection's thread.
            match unsafe { Made::make(connection.library, connection.core, &mut wanted.kept, &self.options.streams, &self.shared) } {
                Ok(made) => wanted.made = Some(made),
                Err(why) => wanted.has_failed(why),
            }
        }
    }

    /// Tell the watcher, where there is something to tell.
    fn tell(&mut self, asked: bool) {
        let (Some(connection), Some(watcher)) = (self.connection.as_mut().filter(|connection| connection.settled), &mut self.watcher) else { return };
        let due = self.again.is_some_and(|again| again <= Instant::now());
        if !(asked || due || connection.changed) {
            return;
        }
        if due {
            self.again = None;
        }
        connection.changed = false;
        // What is told is not changed by what is done about it, before PipeWire says so.
        let graph = std::mem::take(&mut connection.graph);
        watcher(Some(&graph), &mut Hands { connection: Some(connection), again: &mut self.again });
        connection.graph = graph;
        self.shared.watcher_was_told();
    }
}

impl Wanted {
    fn end(&mut self) {
        if let Some(made) = self.made.take() {
            // SAFETY: on its thread, while its connection is there.
            unsafe { made.end(&mut self.kept) };
        }
    }

    fn hear(&mut self) {
        let Some(made) = &mut self.made else { return };
        // SAFETY: as above.
        let news = unsafe { made.news() };
        for news in news {
            let Some(made) = &mut self.made else { return };
            match news {
                News::Channels(channels) => (self.kept.told)(State::Channels(channels)),
                // SAFETY: as above.
                News::State(abi::STREAM_ERROR, why) if !unsafe { made.is_broken() } => {
                    // Said of it, as where there is no output yet; it is joined to one as soon as there is.
                    log::warn!("PipeWire, of {}: {}", self.kept.name.to_string_lossy(), why.unwrap_or_default());
                }
                News::State(abi::STREAM_ERROR, why) => self.ends(why),
                News::State(abi::STREAM_UNCONNECTED, _) => self.ends(Some("somebody has ended it".into())),
                News::State(state, _) if state >= abi::STREAM_PAUSED && !made.there => {
                    (made.there, self.failed) = (true, false);
                    (self.kept.told)(State::There);
                }
                News::State(..) => {}
            }
        }
        if let Some(made) = &mut self.made {
            // SAFETY: as above.
            unsafe { made.rest() };
        }
    }

    fn ends(&mut self, why: Option<String>) {
        self.end();
        // Whoever has a sound to play is asked to say so: see `ANEW`.
        self.kept.resting.store(true, SeqCst);
        self.has_failed(why.unwrap_or_else(|| "no reason is given".into()));
    }

    /// When it is made again, where nothing happens before.
    fn due(&self) -> Option<Instant> {
        let since = self.since.filter(|_| self.made.is_none() && (1..=TRIES).contains(&self.short))?;
        Some(since + ANEW * 2u32.pow(self.short - 1))
    }

    /// Said once until it is there again, however often that is tried.
    fn has_failed(&mut self, why: String) {
        self.short = if self.since.is_some_and(|since| since.elapsed() < ANEW) { self.short + 1 } else { 0 };
        if !std::mem::replace(&mut self.failed, true) {
            (self.kept.told)(State::Failed(why));
        }
    }
}

/// Where PipeWire's socket comes to be, watched while there is none.
struct Door {
    fd: OwnedFd,
    /// What the names of what is made there for it begin with.
    called: Vec<Vec<u8>>,
}

impl Door {
    /// The library looks for `pipewire-0`, or what `PIPEWIRE_REMOTE` says, or else `remote.name`, in
    /// `PIPEWIRE_RUNTIME_DIR` or `XDG_RUNTIME_DIR`; or for a socket by its path.
    fn watched(properties: &[(String, String)]) -> Option<Door> {
        let said = std::env::var("PIPEWIRE_REMOTE").ok().filter(|name| !name.is_empty());
        let remote = said.or_else(|| properties.iter().find(|(key, _)| key == "remote.name").map(|(_, name)| name.clone())).unwrap_or_default();
        let folder = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let path = PathBuf::from(&remote);
        let (folder, name) = match (path.is_absolute(), path.parent(), path.file_name()) {
            (true, Some(folder), Some(name)) => (Some(folder.to_path_buf()), name.as_bytes().to_vec()),
            _ => (folder("PIPEWIRE_RUNTIME_DIR").or_else(|| folder("XDG_RUNTIME_DIR")), remote.into_bytes()),
        };
        let called = [name, b"pipewire-".to_vec()].into_iter().filter(|name| !name.is_empty()).collect();
        let watched = folder.ok_or(std::io::ErrorKind::NotFound.into()).and_then(|folder| {
            let folder = CString::new(folder.as_os_str().as_bytes())?;
            // SAFETY: a new descriptor or an error, and a path that ends in a zero.
            unsafe {
                let fd = libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK);
                if fd < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let fd = OwnedFd::from_raw_fd(fd);
                if libc::inotify_add_watch(fd.as_raw_fd(), folder.as_ptr(), libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_ONLYDIR) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(fd)
            }
        });
        match watched {
            Ok(fd) => Some(Door { fd, called }),
            Err(e) => {
                log::warn!("PipeWire's folder cannot be watched ({e}): one that is started later is not seen");
                None
            }
        }
    }

    /// Whether something has been made there since this was last asked that may be PipeWire's socket.
    fn has_changed(&self) -> bool {
        #[repr(align(8))]
        struct Room([u8; 4096]);
        let mut room = Room([0; 4096]);
        let mut changed = false;
        loop {
            // SAFETY: it writes no more than there is room for, whole events, or none.
            let had = unsafe { libc::read(self.fd.as_raw_fd(), room.0.as_mut_ptr().cast(), room.0.len()) };
            if had <= 0 {
                return changed;
            }
            let mut rest = &room.0[..had as usize];
            const EVENT: usize = std::mem::size_of::<libc::inotify_event>();
            while rest.len() >= EVENT {
                // SAFETY: an event is there, however it is aligned.
                let event = unsafe { rest.as_ptr().cast::<libc::inotify_event>().read_unaligned() };
                let end = (EVENT + event.len as usize).min(rest.len());
                let name = &rest[EVENT..end];
                changed |= event.mask & libc::IN_Q_OVERFLOW != 0 || self.called.iter().any(|called| name.starts_with(called));
                rest = &rest[end..];
            }
        }
    }
}

/// Properties of the library's own, which whatever they are given to takes.
pub(crate) fn new_properties(library: &Library, properties: &[(String, String)]) -> *mut abi::pw_properties {
    let texts: Vec<(CString, CString)> = properties.iter().map(|(key, value)| (crate::stream::text(key), crate::stream::text(value))).collect();
    let items: Vec<abi::spa_dict_item> = texts.iter().map(|(key, value)| abi::spa_dict_item { key: key.as_ptr(), value: value.as_ptr() }).collect();
    let dict = abi::spa_dict { flags: 0, n_items: items.len() as u32, items: items.as_ptr() };
    // SAFETY: it copies them.
    unsafe { (library.pw_properties_new_dict)(&dict) }
}

/// What PipeWire says, kept until its library has been left again: what follows from it may end what said it.
enum Said {
    /// It has answered, and which PipeWire it is: a number each makes up as it starts.
    Met { cookie: u32, version: String },
    /// Everything asked for before this was asked has been answered.
    Done(c_int),
    Broken(String),
    New { id: u32, kind: String, properties: Properties },
    Gone(u32),
    /// Whether a stream runs, and what it says of itself, as far as this says.
    Node { id: u32, running: Option<bool>, properties: Option<Properties> },
    Level(u32, pod::Level),
    /// A sound card has other ways than before, by its id, or says other things of them.
    Ways(u32),
    /// The way in use to or from one of a sound card's devices, by the card's id: its number, the device's, how loud.
    Way(u32, (u32, u32, pod::Level)),
    /// What the session manager says under this key, if anything.
    Says(String, Option<String>),
    Client(u32, Properties),
}

type Heard = RefCell<Vec<Said>>;

/// A listener's place, where the library has it; given back when what it listened to has been destroyed.
struct Hook(*mut spa_hook);

impl Hook {
    fn new() -> Hook {
        // SAFETY: numbers and pointers, which may all be zero.
        Hook(Box::into_raw(Box::new(unsafe { std::mem::zeroed() })))
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: made above, and nobody's any more.
        drop(unsafe { Box::from_raw(self.0) });
    }
}

/// One connection.
struct Connection {
    library: &'static Library,
    looped: *mut pw_loop,
    fd: c_int,
    context: *mut pw_context,
    core: *mut spa_interface,
    core_hook: Hook,
    /// Null where nobody is told of the graph.
    registry: *mut spa_interface,
    registry_hook: Hook,
    heard: *mut Heard,
    bound: BTreeMap<u32, Bound>,
    /// The session manager's, by its id: where it is told what goes where.
    metadata: Option<(u32, *mut spa_interface, Hook)>,
    /// What it was asked for, by stream.
    asked: BTreeMap<u32, u64>,
    /// How loud each node says that it is; and, of a sound card's, each device's way by the numbers of the card and of the
    /// device. That is what is set, and heard, where a node has one.
    levels: BTreeMap<u32, pod::Level>,
    ways: BTreeMap<(u32, u32), (u32, pod::Level)>,
    cards: BTreeMap<u32, (u32, u32)>,
    /// Whether PipeWire has answered. A socket can be there without one.
    met: bool,
    graph: Graph,
    /// Whether the graph has all been heard, and has changed since it was last told.
    settled: bool,
    changed: bool,
    /// The last question that is answered only when all before it are, and whether more was asked since.
    question: c_int,
    more: bool,
}

/// Something in the graph that tells of itself.
struct Bound {
    proxy: *mut spa_interface,
    _hook: Hook,
    about: *mut About,
}

struct About {
    id: u32,
    heard: *mut Heard,
}

static CORE_EVENTS: abi::pw_core_events = abi::pw_core_events {
    version: 0,
    info: Some(on_core),
    done: Some(on_done),
    ping: std::ptr::null(),
    error: Some(on_error),
    remove_id: std::ptr::null(),
    bound_id: std::ptr::null(),
    add_mem: std::ptr::null(),
    remove_mem: std::ptr::null(),
};
static REGISTRY_EVENTS: abi::pw_registry_events = abi::pw_registry_events { version: 0, global: Some(on_global), global_remove: Some(on_gone) };
static NODE_EVENTS: abi::pw_node_events = abi::pw_node_events { version: 0, info: Some(on_node), param: Some(on_param) };
static DEVICE_EVENTS: abi::pw_device_events = abi::pw_device_events { version: 0, info: Some(on_card), param: Some(on_way) };
static METADATA_EVENTS: abi::pw_metadata_events = abi::pw_metadata_events { version: 0, property: Some(on_property) };
static CLIENT_EVENTS: abi::pw_client_events = abi::pw_client_events { version: 0, info: Some(on_client), permissions: std::ptr::null() };

impl Connection {
    /// SAFETY: this and all below on one thread, and nothing after `end`.
    unsafe fn make(options: &Options, watched: bool) -> Result<Connection, String> {
        let library = abi::library()?;
        let failed = |what: &str| format!("{what}: {}", std::io::Error::last_os_error());
        let looped = (library.pw_loop_new)(std::ptr::null());
        if looped.is_null() {
            return Err(failed("pw_loop_new"));
        }
        call!((*looped).control => abi::spa_loop_control_methods, enter);
        // Until 1.4 real time was asked for only for those that said that they need it, by this name of their
        // settings.
        let real_time = (library.numbers < (1, 3, 81)).then_some(("config.name", "client-rt.conf"));
        let mut context = std::ptr::null_mut();
        for settings in [real_time, None].iter().skip(usize::from(real_time.is_none())) {
            let mut properties = options.properties.clone();
            properties.extend(settings.map(|(key, value)| (key.to_string(), value.to_string())));
            context = (library.pw_context_new)(looped, new_properties(library, &properties), 0);
            if !context.is_null() {
                break;
            }
        }
        let leave = |why: String| {
            if !context.is_null() {
                (library.pw_context_destroy)(context);
            }
            call!((*looped).control => abi::spa_loop_control_methods, leave);
            (library.pw_loop_destroy)(looped);
            why
        };
        if context.is_null() {
            return Err(leave(failed("pw_context_new")));
        }
        let core = (library.pw_context_connect)(context, std::ptr::null_mut(), 0);
        if core.is_null() {
            let why = std::io::Error::last_os_error().to_string();
            return Err(leave(why));
        }
        let heard: *mut Heard = Box::into_raw(Box::default());
        let core_hook = Hook::new();
        call!(core => abi::pw_core_methods, add_listener, core_hook.0, &CORE_EVENTS, heard.cast());
        let registry_hook = Hook::new();
        let mut registry = std::ptr::null_mut();
        if watched {
            registry = call!(core => abi::pw_core_methods, get_registry, abi::VERSION, 0);
            if registry.is_null() {
                let why = failed("its registry");
                (library.pw_core_disconnect)(core);
                drop(Box::from_raw(heard));
                return Err(leave(why));
            }
            call!(registry => abi::pw_registry_methods, add_listener, registry_hook.0, &REGISTRY_EVENTS, heard.cast());
        }
        let mut connection = Connection {
            library,
            looped,
            fd: call!((*looped).control => abi::spa_loop_control_methods, get_fd),
            context,
            core,
            core_hook,
            registry,
            registry_hook,
            heard,
            bound: BTreeMap::new(),
            metadata: None,
            asked: BTreeMap::new(),
            levels: BTreeMap::new(),
            ways: BTreeMap::new(),
            cards: BTreeMap::new(),
            met: false,
            graph: Graph::default(),
            settled: false,
            changed: false,
            question: 0,
            more: false,
        };
        connection.ask();
        Ok(connection)
    }

    /// Ask to be told when all that was asked before has been answered.
    unsafe fn ask(&mut self) {
        self.more = false;
        // It is answered with the number that comes back here, whatever is asked with.
        self.question = call!(self.core => abi::pw_core_methods, sync, 0, 0);
    }

    /// What PipeWire has said since the last time, taken in. Whether it is met with this, or why it has gone.
    unsafe fn hear(&mut self, options: &Options) -> Result<bool, String> {
        let done = call!((*self.looped).control => abi::spa_loop_control_methods, iterate, 0);
        if done < 0 && done != -libc::EINTR {
            return Err(std::io::Error::from_raw_os_error(-done).to_string());
        }
        let mut met = false;
        for said in (*self.heard).take() {
            match said {
                Said::Met { cookie, version } => {
                    met |= !self.met;
                    if !self.met {
                        log::info!("connected to PipeWire {version}, with its library's {}", self.library.version);
                    }
                    self.met = true;
                    self.graph.cookie = cookie;
                }
                Said::Broken(why) => return Err(why),
                // Told of once there is nothing left that has not said what it is.
                Said::Done(question) if question == self.question && !self.settled => match self.more {
                    true => self.ask(),
                    false => (self.settled, self.changed) = (true, true),
                },
                Said::Done(_) => {}
                Said::New { id, kind, properties } => self.new_there(id, &kind, properties, options),
                Said::Gone(id) => self.gone(id),
                Said::Node { id, running, properties } => self.node(id, running, properties),
                Said::Level(id, level) => {
                    if self.bound.contains_key(&id) {
                        let level = self.levels.entry(id).or_default().and(level);
                        self.levels.insert(id, level);
                        self.level(id);
                    }
                }
                Said::Ways(card) => {
                    if let Some(bound) = self.bound.get(&card) {
                        call!(bound.proxy => abi::pw_device_methods, enum_params, 0, pod::ROUTE, 0, abi::ANY, std::ptr::null());
                        self.more = true;
                    }
                }
                Said::Way(card, (index, device, level)) => {
                    if self.bound.contains_key(&card) {
                        let level = self.ways.get(&(card, device)).map_or(level.clone(), |(_, before)| before.and(level));
                        self.ways.insert((card, device), (index, level));
                        let behind = |node: &Node| way_of(node) == Some((card, device));
                        let nodes: Vec<u32> = self.graph.nodes.iter().filter(|(_, node)| behind(node)).map(|(id, _)| *id).collect();
                        nodes.into_iter().for_each(|id| self.level(id));
                    }
                }
                Said::Says(key, value) => {
                    let place = match &*key {
                        "default.audio.sink" => &mut self.graph.default_output,
                        "default.audio.source" => &mut self.graph.default_input,
                        _ => continue,
                    };
                    let name = value.as_deref().and_then(name_in).unwrap_or_default();
                    self.changed |= *place != name;
                    *place = name;
                }
                Said::Client(id, properties) => {
                    self.graph.clients.insert(id, properties);
                    self.changed = true;
                }
            }
        }
        Ok(met)
    }

    unsafe fn new_there(&mut self, id: u32, kind: &str, properties: Properties, options: &Options) {
        let says = |key: &str| properties.get(key).map_or("", String::as_str);
        match kind {
            // It says of itself all there is to say once it is asked: only then is it in the graph.
            NODE if is_stream(says("media.class")) => self.bind(id, NODE, options.mutes.then_some(pod::PROPS)),
            NODE if options.devices && is_device(says("media.class")) => self.bind(id, NODE, Some(pod::PROPS)),
            DEVICE if options.devices && says("media.class") == "Audio/Device" => self.bind(id, DEVICE, None),
            NODE => {
                self.graph.nodes.insert(id, Node { properties, ..Node::default() });
                self.changed = true;
            }
            LINK => {
                if let (Ok(from), Ok(to)) = (says("link.output.node").parse(), says("link.input.node").parse()) {
                    self.graph.links.insert(id, (from, to));
                    self.changed = true;
                }
            }
            METADATA if says("metadata.name") == "default" && self.metadata.is_none() => {
                let proxy = call!(self.registry => abi::pw_registry_methods, bind, id, METADATA_NAME.as_ptr(), abi::VERSION, 0);
                if !proxy.is_null() {
                    let hook = Hook::new();
                    call!(proxy => abi::pw_metadata_methods, add_listener, hook.0, &METADATA_EVENTS, self.heard.cast());
                    self.metadata = Some((id, proxy, hook));
                    self.more = true;
                    // Whoever wanted something moved could not have it.
                    self.changed = true;
                }
            }
            _ => {}
        }
    }

    /// Have it tell of itself, and of this parameter.
    unsafe fn bind(&mut self, id: u32, kind: &str, parameter: Option<u32>) {
        let name = match kind {
            NODE => NODE_NAME,
            DEVICE => DEVICE_NAME,
            _ => CLIENT_NAME,
        };
        let proxy = call!(self.registry => abi::pw_registry_methods, bind, id, name.as_ptr(), abi::VERSION, 0);
        if proxy.is_null() {
            return;
        }
        let (hook, about) = (Hook::new(), Box::into_raw(Box::new(About { id, heard: self.heard })));
        match kind {
            NODE => _ = call!(proxy => abi::pw_node_methods, add_listener, hook.0, &NODE_EVENTS, about.cast()),
            // They differ in what they are called with, which is a pointer to either.
            DEVICE => _ = call!(proxy => abi::pw_device_methods, add_listener, hook.0, (&DEVICE_EVENTS as *const abi::pw_device_events).cast(), about.cast()),
            _ => _ = call!(proxy => abi::pw_client_methods, add_listener, hook.0, &CLIENT_EVENTS, about.cast()),
        }
        if let Some(mut parameter) = parameter {
            call!(proxy => abi::pw_node_methods, subscribe_params, &mut parameter, 1);
        }
        self.more = true;
        if let Some(before) = self.bound.insert(id, Bound { proxy, _hook: hook, about }) {
            before.end(self.library);
        }
    }

    /// A stream has said something of itself, which is only what is new.
    unsafe fn node(&mut self, id: u32, running: Option<bool>, properties: Option<Properties>) {
        // It may have gone while that was on its way.
        if !self.bound.contains_key(&id) {
            return;
        }
        let node = self.graph.nodes.entry(id).or_default();
        let before = node.clone();
        node.running = running.unwrap_or(node.running);
        node.properties = properties.unwrap_or_else(|| std::mem::take(&mut node.properties));
        self.changed |= *node != before;
        let node = node.clone();
        if let Some(card) = way_of(&node) {
            self.cards.insert(id, card);
        }
        self.level(id);
        // One that does not say which process it is of names its connection, which does.
        let client = node.client().filter(|client| !node.properties.contains_key("application.process.id") && !self.bound.contains_key(client));
        if let Some(client) = client {
            self.bind(client, CLIENT, None);
        }
    }

    /// How loud a node is by all that has been heard.
    fn level(&mut self, id: u32) {
        let Some(node) = self.graph.nodes.get_mut(&id) else { return };
        let way = way_of(node).and_then(|way| self.ways.get(&way));
        let Some((_, level)) = decides(way, self.levels.get(&id)) else { return };
        let (muted, volume) = (level.muted.unwrap_or(false), level.volumes.first().filter(|_| node.is_device()).map(|volume| volume.max(0.0).cbrt()));
        let now = (muted, volume, volume.map_or(0, |_| level.volumes.len()));
        self.changed |= (node.muted, node.volume, node.channels) != now;
        (node.muted, node.volume, node.channels) = now;
    }

    unsafe fn set_level(&mut self, id: u32, volume: Option<f32>, muted: Option<bool>) -> bool {
        let Some(own) = self.bound.get(&id) else { return false };
        let way = self.cards.get(&id).and_then(|way| Some((self.bound.get(&way.0)?, way.1, self.ways.get(way)?)));
        let Some((index, before)) = decides(way.map(|(_, _, way)| way), self.levels.get(&id)) else { return false };
        let channels = before.volumes.len();
        let level = pod::Level { muted, volumes: volume.map_or(vec![], |volume| vec![volume.max(0.0).powi(3); channels]) };
        if volume.is_some() && channels == 0 {
            return false;
        }
        let set = |proxy, parameter, said: Vec<u64>| call!(proxy => abi::pw_node_methods, set_param, parameter, 0, said.as_ptr().cast()) >= 0;
        match way.zip(index) {
            Some(((card, device, _), index)) => set(card.proxy, pod::ROUTE, level.for_a_way(index, device)),
            None => set(own.proxy, pod::PROPS, level.for_a_node()),
        }
    }

    unsafe fn choose(&mut self, node: &Node) -> bool {
        let Some((_, metadata, _)) = &self.metadata else { return false };
        let key = if node.class() == "Audio/Sink" { c"default.configured.audio.sink" } else { c"default.configured.audio.source" };
        let name = node.name().replace('\\', "\\\\").replace('"', "\\\"");
        let value = crate::stream::text(&format!("{{ \"name\": \"{name}\" }}"));
        call!(*metadata => abi::pw_metadata_methods, set_property, 0, key.as_ptr(), c"Spa:String:JSON".as_ptr(), value.as_ptr()) >= 0
    }

    unsafe fn gone(&mut self, id: u32) {
        if let Some(bound) = self.bound.remove(&id) {
            bound.end(self.library);
        }
        self.asked.remove(&id);
        self.levels.remove(&id);
        self.cards.remove(&id);
        self.ways.retain(|(card, _), _| *card != id);
        if let Some((_, metadata, _hook)) = self.metadata.take_if(|(is, ..)| *is == id) {
            (self.library.pw_proxy_destroy)(metadata);
            (self.graph.default_output, self.graph.default_input) = Default::default();
            // What one session manager was asked for the next has not heard of.
            self.asked.clear();
        }
        let graph = &mut self.graph;
        self.changed |= graph.nodes.remove(&id).is_some() | graph.links.remove(&id).is_some() | graph.clients.remove(&id).is_some();
    }

    unsafe fn move_to(&mut self, stream: u32, serial: u64) -> bool {
        let Some((_, metadata, _)) = &self.metadata else { return false };
        let metadata = *metadata;
        let set = |kind: *const c_char, value: *const c_char| call!(metadata => abi::pw_metadata_methods, set_property, stream, c"target.object".as_ptr(), kind, value);
        // What is said already is no news to anybody: it is taken back, and said again.
        if self.asked.insert(stream, serial) == Some(serial) {
            set(std::ptr::null(), std::ptr::null());
        }
        let value = CString::new(serial.to_string()).expect("a number has no zero byte");
        set(c"Spa:Id".as_ptr(), value.as_ptr());
        true
    }

    unsafe fn end(mut self) {
        for (_, bound) in std::mem::take(&mut self.bound) {
            bound.end(self.library);
        }
        // Its hook goes after it.
        let metadata = self.metadata.take();
        for proxy in [metadata.as_ref().map_or(std::ptr::null_mut(), |(_, proxy, _)| *proxy), self.registry] {
            if !proxy.is_null() {
                (self.library.pw_proxy_destroy)(proxy);
            }
        }
        (self.library.pw_core_disconnect)(self.core);
        (self.library.pw_context_destroy)(self.context);
        call!((*self.looped).control => abi::spa_loop_control_methods, leave);
        (self.library.pw_loop_destroy)(self.looped);
        drop(Box::from_raw(self.heard));
        // Only now are they nobody's.
        drop((self.core_hook, self.registry_hook));
    }
}

/// Which level is a node's, to be read and to be set alike: that of the way through its card, by the way's index, or its
/// own where it goes through none, or the card says of the way no volumes of the channels.
fn decides<'a>(way: Option<&'a (u32, pod::Level)>, own: Option<&'a pod::Level>) -> Option<(Option<u32>, &'a pod::Level)> {
    let way = way.filter(|(_, level)| !level.volumes.is_empty());
    way.map(|(index, level)| (Some(*index), level)).or(own.map(|level| (None, level)))
}

/// The sound card and its device that a node is one end of, if it is.
fn way_of(node: &Node) -> Option<(u32, u32)> {
    Some((node.number("device.id")?, node.number("card.profile.device")?))
}

/// The name in what a default is said by: `{ "name": "alsa_output.speaker" }`, with whatever else.
fn name_in(says: &str) -> Option<String> {
    let after = &says[says.find("\"name\"")? + 6..];
    let mut rest = after[after.find('"')? + 1..].chars();
    let mut name = String::new();
    loop {
        match rest.next()? {
            '"' => return Some(name),
            '\\' => name.push(rest.next()?),
            c => name.push(c),
        }
    }
}

impl Bound {
    unsafe fn end(self, library: &Library) {
        (library.pw_proxy_destroy)(self.proxy);
        drop(Box::from_raw(self.about));
    }
}

const NODE: &str = "PipeWire:Interface:Node";
const CLIENT: &str = "PipeWire:Interface:Client";
const DEVICE: &str = "PipeWire:Interface:Device";
const LINK: &str = "PipeWire:Interface:Link";
const METADATA: &str = "PipeWire:Interface:Metadata";
const NODE_NAME: &CStr = c"PipeWire:Interface:Node";
const DEVICE_NAME: &CStr = c"PipeWire:Interface:Device";
const CLIENT_NAME: &CStr = c"PipeWire:Interface:Client";
const METADATA_NAME: &CStr = c"PipeWire:Interface:Metadata";

unsafe fn say(heard: *mut c_void, said: Said) {
    (*(heard as *const Heard)).borrow_mut().push(said);
}

unsafe extern "C" fn on_core(heard: *mut c_void, info: *const abi::pw_core_info) {
    say(heard, Said::Met { cookie: (*info).cookie, version: abi::text((*info).version).unwrap_or_default() });
}

unsafe extern "C" fn on_done(heard: *mut c_void, id: u32, question: c_int) {
    if id == 0 {
        say(heard, Said::Done(question));
    }
}

/// The connection is broken, or something is only said. Once the library cannot read or write any more, whatever the
/// reason, it stops to listen, and says so in these words, as an error of the core's own, and not again. What PipeWire
/// itself says of the core is no such thing: a message that was on its way to what has gone meanwhile (0.3.48 has
/// "unknown resource"), and any other is of something in the graph, whose end is told of anyway.
unsafe extern "C" fn on_error(heard: *mut c_void, id: u32, _: c_int, error: c_int, message: *const c_char) {
    let message = abi::text(message).unwrap_or_default();
    if id == 0 && (message == "connection error" || matches!(-error, libc::EPIPE | libc::ECONNRESET | libc::EPROTO)) {
        say(heard, Said::Broken(format!("{message}: {}", std::io::Error::from_raw_os_error(-error))));
    } else {
        log::debug!("PipeWire, of {id}: {message} ({error})");
    }
}

unsafe extern "C" fn on_global(heard: *mut c_void, id: u32, _: u32, kind: *const c_char, _: u32, properties: *const abi::spa_dict) {
    say(heard, Said::New { id, kind: abi::text(kind).unwrap_or_default(), properties: abi::properties(properties) });
}

unsafe extern "C" fn on_gone(heard: *mut c_void, id: u32) {
    say(heard, Said::Gone(id));
}

unsafe extern "C" fn on_node(about: *mut c_void, info: *const abi::pw_node_info) {
    let (about, info) = (&*(about as *const About), &*info);
    let running = (info.change_mask & abi::NODE_CHANGED_STATE != 0).then_some(info.state == abi::NODE_RUNNING);
    let properties = (info.change_mask & abi::NODE_CHANGED_PROPS != 0).then(|| abi::properties(info.props));
    say(about.heard.cast(), Said::Node { id: about.id, running, properties });
}

unsafe extern "C" fn on_param(about: *mut c_void, _: c_int, id: u32, _: u32, _: u32, param: *const spa_pod) {
    let about = &*(about as *const About);
    if id == pod::PROPS {
        say(about.heard.cast(), Said::Level(about.id, pod::level(param)));
    }
}

/// It is asked for its ways each time it says that they have changed. Subscribed to them, one that is a session manager's
/// (as every sound card is) tells of the first and not of what changes: found with one that is made up, in 1.6.2 and in
/// 0.3.48.
unsafe extern "C" fn on_card(about: *mut c_void, info: *const abi::pw_device_info) {
    let about = &*(about as *const About);
    if (*info).change_mask & abi::DEVICE_CHANGED_PARAMS != 0 {
        say(about.heard.cast(), Said::Ways(about.id));
    }
}

unsafe extern "C" fn on_way(about: *mut c_void, _: c_int, id: u32, _: u32, _: u32, param: *const spa_pod) {
    let about = &*(about as *const About);
    if let (pod::ROUTE, Some(way)) = (id, pod::way(param)) {
        say(about.heard.cast(), Said::Way(about.id, way));
    }
}

unsafe extern "C" fn on_property(heard: *mut c_void, subject: u32, key: *const c_char, _: *const c_char, value: *const c_char) -> c_int {
    if let (0, Some(key)) = (subject, abi::text(key)) {
        say(heard, Said::Says(key, abi::text(value)));
    }
    0
}

unsafe extern "C" fn on_client(about: *mut c_void, info: *const abi::pw_client_info) {
    let about = &*(about as *const About);
    say(about.heard.cast(), Said::Client(about.id, abi::properties((*info).props)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_that_is_shown_is_the_one_that_is_set() {
        let level = |volumes: &[f32]| pod::Level { muted: Some(false), volumes: volumes.to_vec() };
        let (own, card) = (level(&[0.5, 0.5]), (3, level(&[0.2])));
        assert_eq!(decides(Some(&card), Some(&own)), Some((Some(3), &card.1)));
        assert_eq!(decides(None, Some(&own)), Some((None, &own)));
        // A card that leaves the volume to its nodes: what is shown is the node's, and so is what is set.
        let silent = (3, level(&[]));
        assert_eq!(decides(Some(&silent), Some(&own)), Some((None, &own)));
        assert_eq!(decides(Some(&silent), None), None);
    }
}
