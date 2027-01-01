//! **Histories made up from seeds**: two or three ends, each with files written, deleted, renamed and put back, a clock that
//! may be wrong, a program that is stopped and started, links that are cut in the middle of anything. Then all are
//! linked and left until nobody says anything more, and it is asked whether they agree, are quiet, and have what was made last.
//!
//! Two passes over this code by reading found eighteen faults, each by thinking of one more case. This thinks of them.
//!
//! `SPATIAND_SYNC_HISTORIES=<how many>` makes more than the few hundred of an ordinary run, `SPATIAND_SYNC_SEED=<n>`
//! begins at another seed, and `SPATIAND_SYNC_THREADS=<n>` shares them out among so many threads. One that fails is made
//! shorter by leaving out steps, and is written as it can be kept: a list of steps for [`replay`].
//!
//! **Time is made up too** ([`clock`]): each step is at a moment of its own, days after the one before it if need be, and what the disk
//! notes of a file -- changed, noted, made -- is read as what the clock of that end said then. No file's time is set for that:
//! which times the system gave and which were given on purpose is told apart by the sync as ever.
//!
//! All the ends are this version's, and in as many more some have the release before ([`release`]), or have one and then the other: then they are to agree, to
//! be quiet, and to have lost nothing that nobody deleted. (Which is the last is not asked: that release goes wrong there by itself.)

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use spatiand_stream::ConfigSync;

use super::tests::Dir;
use super::versions::Program;
use super::*;

pub(crate) mod clock {
    use std::cell::RefCell;
    use std::rc::Rc;

    /// The system's times are after this one, made-up ones before.
    const REAL: u64 = 1_500_000_000_000;

    /// One end's clock: what it said from each real moment on. It stands still in between, so that a history is the same each time.
    #[derive(Clone)]
    pub(crate) struct Clock {
        pub(crate) said: Rc<RefCell<Vec<(u64, u64)>>>,
        /// Whether this end's disk says when a file was made.
        pub(crate) says_when_made: bool,
    }

    thread_local! {
        static NOW: RefCell<Option<Clock>> = const { RefCell::new(None) };
    }

    /// From here on this thread is at the end that has this clock.
    pub(crate) fn enter(clock: Option<&Clock>) {
        NOW.with(|now| *now.borrow_mut() = clock.cloned());
    }

    pub(crate) fn by_its_clock(ms: u64) -> u64 {
        NOW.with(|now| match &*now.borrow() {
            Some(clock) if ms >= REAL => {
                let said = clock.said.borrow();
                said[said.partition_point(|(from, _)| *from <= ms).max(1) - 1].1
            }
            _ => ms,
        })
    }

    pub(crate) fn says_when_made() -> bool {
        NOW.with(|now| now.borrow().as_ref().is_none_or(|clock| clock.says_when_made))
    }
}

/// The files that come and go, by their number in a step. (The others here, [`KEPT`], nobody touches: with everything
/// gone at once it would be taken for a folder that was lost.)
const FILES: [&str; 7] = ["ai.json", "chats/b.json", "chats/c.json", "pals/her/pal.json", "pals/her/figure.glb", "pals/she/pal.json", "pals/she/figure.glb"];
const FOLDERS: [&str; 3] = ["pals/her", "pals/she", "chats"];
const KEPT: [&str; 2] = ["kept.json", "chats/kept.json"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    /// Something that no file had before.
    New,
    /// The same, more than one message holds.
    Large,
    /// What it has already.
    Same,
    Empty,
}

/// What happens next. `at` is an end; a file and a folder go by their number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// `beside`: written beside it and renamed over it, as most applications do.
    Write { at: usize, file: usize, what: What, beside: bool },
    Delete { at: usize, file: usize },
    Rename { at: usize, from: usize, to: usize },
    RenameFolder { at: usize, from: usize, to: usize },
    DeleteFolder { at: usize, folder: usize },
    /// Out of the trash, where nothing is in its place; or a copy of what is there, with the time that it had.
    PutBack { at: usize, file: usize, copy: bool },
    PutBackFolder { at: usize, folder: usize, copy: bool },
    /// The clock of this end is so far off from now on.
    Clock { at: usize, off: i64 },
    /// So long goes by.
    Pass { ms: u64 },
    Stop { at: usize },
    /// It ends without a word, as the power goes; and this file, if it was written lately, has its name and its time and nothing in it.
    Kill { at: usize, emptied: Option<usize> },
    /// What other ends deleted is had back here, all of it.
    Restore { at: usize },
    /// This folder may not be written in until all is settled.
    Shut { at: usize, folder: usize },
    Start { at: usize },
    Cut { link: usize },
    Open { link: usize },
    /// One end of a link looks at its folder and says what changed.
    Look { link: usize, side: usize },
    /// So many messages arrive, one from each end in turn.
    Carry { link: usize, messages: usize },
    /// Both look, and all that is said arrives.
    Talk { link: usize },
}
use Step::*;
use What::*;

/// One history.
#[derive(Debug, Clone)]
struct History {
    /// Between which ends there are links. One of a session's (the first end's program speaks first, and the second is a host)
    /// or a side link, where both do.
    links: Vec<(usize, usize, bool)>,
    says_when_made: bool,
    /// All are linked and in step after each step: then what is done last is the newest, whatever the clocks say.
    in_turn: bool,
    /// All that happens is a millisecond apart: what is last is not asked then, as with wrong clocks.
    at_once: bool,
    /// The ends that have the release before ([`release`]), one bit for each; and the highest: each that is started again has the other build then.
    before: u8,
    steps: Vec<Step>,
}

/// `SPATIAND_SYNC_SAY=1`: what is done and said is told, step by step.
fn say(what: impl FnOnce() -> String) {
    static SAYS: OnceLock<bool> = OnceLock::new();
    if *SAYS.get_or_init(|| std::env::var_os("SPATIAND_SYNC_SAY").is_some()) {
        let mut what = what();
        what.truncate(900);
        eprintln!("{what}");
    }
}

struct End {
    dir: Dir,
    sync: Option<Program>,
    /// It has the release before; and another build each time that it is started.
    before: bool,
    updated: bool,
    clock: clock::Clock,
    off: i64,
    watched: Option<Arc<watched::Watched>>,
    /// The folders that it may not write in, and whether it was killed since all was settled.
    shut: BTreeSet<usize>,
    killed: bool,
    /// What was here when the watch was last told: each path, and what tells one version from another.
    seen: BTreeMap<PathBuf, u128>,
}

struct Wire {
    ends: [usize; 2],
    session: bool,
    up: bool,
    number: u64,
    /// Something was asked for on it that was not there in that moment: it is said again with the next change, or on the next link.
    unanswered: bool,
    /// On their way to each.
    to: [VecDeque<ConfigSync>; 2],
}

struct World {
    ends: Vec<End>,
    wires: Vec<Wire>,
    /// The time that it is.
    now: u64,
    real: u64,
    probe: PathBuf,
    numbers: u64,
    written: usize,
    /// What was last done to each file, anywhere: what it holds since, or that it went.
    last: BTreeMap<String, Option<Vec<u8>>>,
    /// Files that somebody deleted or renamed, or wrote nothing into, once.
    gone_once: BTreeSet<String>,
    /// Who changed each file since all were in step last; and those that more than one did, by clocks that may be wrong: which
    /// of the two is the last nobody can say. Or whose deletion was of a file that the sync there never saw.
    by: BTreeMap<String, BTreeSet<usize>>,
    unsaid: BTreeSet<String>,
    /// What went at an end with nobody there to say when: while no program ran, or it was stopped before it had looked. The
    /// folder's time is all there is, and that may be later: whoever wrote the file elsewhere meanwhile may lose to it.
    unseen: Vec<BTreeSet<String>>,
    wrong_clock: bool,
    /// Whether a program is ever stopped in it.
    stops: bool,
    apart: u64,
    /// More was said on a link than a few files can want.
    endless: Option<String>,
    /// So many files, and words that ask for one, have arrived.
    sent: usize,
    /// The release before was at some of the ends.
    before: bool,
}

/// When histories begin.
const BEGINS: u64 = 1_000_000_000_000;

fn mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}

/// A large file on its way, or what is left of one.
fn arriving(path: &Path) -> bool {
    path.to_string_lossy().contains(".sync")
}

fn files_in(root: &Path) -> BTreeMap<PathBuf, u128> {
    let mut all = BTreeMap::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        for entry in std::fs::read_dir(root.join(&rel)).into_iter().flatten().flatten() {
            let (path, Ok(meta)) = (rel.join(entry.file_name()), entry.metadata()) else { continue };
            if meta.is_dir() {
                all.insert(path.clone(), 0);
                stack.push(path);
            } else {
                all.insert(path, meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(1, |t| t.as_nanos()));
            }
        }
    }
    all
}

impl World {
    fn new(history: &History, name: &str, root: &Path) -> World {
        let count = history.links.iter().map(|(a, b, _)| a.max(b) + 1).max().unwrap();
        let mut ends = Vec::new();
        for n in 0..count {
            let dir = Dir(root.join(format!("{name}-{n}")));
            let _ = std::fs::remove_dir_all(&*dir);
            for path in KEPT {
                std::fs::create_dir_all(dir.join("apps").join(path).parent().unwrap()).unwrap();
                std::fs::write(dir.join("apps").join(path), "kept").unwrap();
                std::fs::File::options().write(true).open(dir.join("apps").join(path)).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_millis(BEGINS - 1_000_000)).unwrap();
            }
            std::fs::create_dir_all(dir.join("trash")).unwrap();
            let clock = clock::Clock { said: Default::default(), says_when_made: history.says_when_made };
            ends.push(End { dir, sync: None, before: history.before & 1 << n != 0, updated: history.before & 128 != 0, clock, off: 0, watched: None, shut: BTreeSet::new(), killed: false, seen: BTreeMap::new() });
        }
        let wires = history.links.iter().map(|&(a, b, session)| Wire { ends: [a, b], session, up: false, number: 0, unanswered: false, to: Default::default() }).collect();
        let probe = ends[0].dir.join("probe");
        let mut world = World { ends, wires, now: BEGINS, real: 0, probe, numbers: 0, written: 0, last: BTreeMap::new(), gone_once: BTreeSet::new(), by: BTreeMap::new(), unsaid: BTreeSet::new(), unseen: Vec::new(), wrong_clock: history.at_once || history.steps.iter().any(|step| matches!(step, Clock { off, .. } if *off != 0)), stops: history.steps.iter().any(|step| matches!(step, Stop { .. } | Kill { .. })), apart: if history.at_once { 1 } else { 20 }, endless: None, sent: 0, before: history.before != 0 };
        world.pass(1);
        for at in 0..count {
            world.start(at);
        }
        world.settle().expect("nothing but what everybody has");
        world
    }

    /// It is `ms` later now, by every clock; and what the system notes from here on is of this moment.
    fn pass(&mut self, ms: u64) {
        self.now += ms;
        let real = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        self.real = real.max(self.real) + 1;
        // (The time that a disk notes is a little behind.)
        loop {
            std::fs::write(&self.probe, b"now").unwrap();
            let noted = std::fs::metadata(&self.probe).unwrap().modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
            if noted >= self.real {
                break;
            }
            std::thread::sleep(std::time::Duration::from_micros(300));
        }
        for end in &self.ends {
            end.clock.said.borrow_mut().push((self.real, self.now.saturating_add_signed(end.off)));
        }
    }

    /// At this end now, by its clock.
    fn enter(&self, at: usize) {
        clock::enter(Some(&self.ends[at].clock));
    }

    /// Its watch is told what has changed there, as the system tells it.
    fn told(&mut self, at: usize) {
        self.enter(at);
        let end = &mut self.ends[at];
        let root = end.dir.join("apps");
        let now = files_in(&root);
        if let Some(watched) = &end.watched {
            let mut gone: Option<&PathBuf> = None;
            for path in end.seen.keys().filter(|path| !now.contains_key(*path)) {
                // (A folder renamed away is told of by its name alone.)
                if !gone.is_some_and(|gone| path.starts_with(gone)) {
                    watched.tell(&root, path);
                    gone = Some(path);
                }
            }
            for (path, version) in &now {
                if end.seen.get(path) != Some(version) {
                    watched.tell(&root, path);
                }
            }
        }
        end.seen = now;
    }

    fn start(&mut self, at: usize) {
        if self.ends[at].sync.is_some() {
            return;
        }
        self.enter(at);
        let end = &mut self.ends[at];
        end.seen = files_in(&end.dir.join("apps"));
        if end.before {
            end.sync = Some(Program::Before(release::Sync::open(end.dir.join("apps"), end.dir.join("local"))));
            return;
        }
        let mut sync = Sync::open_with(end.dir.join("apps"), end.dir.join("local"), false);
        let watched = Arc::new(watched::Watched::told_by_hand());
        (sync.watch, sync.watched) = (true, Some(watched.clone()));
        end.watched = Some(watched);
        end.sync = Some(Program::Now(Box::new(sync)));
    }

    fn stop(&mut self, at: usize) {
        for link in 0..self.wires.len() {
            if self.wires[link].ends.contains(&at) {
                self.cut(link);
            }
        }
        self.ends[at].sync = None;
        self.ends[at].watched = None;
        self.ends[at].before ^= self.ends[at].updated;
    }

    fn cut(&mut self, link: usize) {
        self.cut_but(link, None);
    }

    /// The link ends; `killed` has no time to hear of it.
    fn cut_but(&mut self, link: usize, killed: Option<usize>) {
        let wire = &mut self.wires[link];
        if !wire.up {
            return;
        }
        wire.up = false;
        wire.to = Default::default();
        let (ends, session, number) = (wire.ends, wire.session, wire.number);
        for (side, at) in ends.into_iter().enumerate().filter(|(_, at)| Some(*at) != killed) {
            self.enter(at);
            let sync = self.ends[at].sync.as_mut().unwrap();
            if session && side == 1 && number % 2 == 0 { sync.session_left() } else { sync.unlinked(number) }
            self.told(at);
        }
    }

    fn open(&mut self, link: usize) {
        let ends = self.wires[link].ends;
        if self.wires[link].up || ends.iter().any(|at| self.ends[*at].sync.is_none()) {
            return;
        }
        // (The release before has one session at a time.)
        for other in 0..self.wires.len() {
            if self.wires[other].ends.iter().any(|at| self.ends[*at].before && ends.contains(at)) {
                self.cut(other);
            }
        }
        self.numbers += 1;
        self.wires[link].up = true;
        self.wires[link].number = self.numbers;
        for (side, at) in ends.into_iter().enumerate() {
            // (A session's host answers.)
            self.enter(at);
            if self.wires[link].session && side == 1 {
                // (A Mac's knows the link by a number, a Linux machine's is the one that has none.)
                if self.numbers % 2 == 1 {
                    self.ends[at].sync.as_mut().unwrap().linked(self.numbers);
                }
                continue;
            }
            let hello = self.ends[at].sync.as_mut().unwrap().hello_on(self.numbers);
            self.wires[link].to[1 - side].push_back(hello);
        }
    }

    fn look(&mut self, link: usize, side: usize) {
        let wire = &self.wires[link];
        if !wire.up {
            return;
        }
        let (at, host, number) = (wire.ends[side], wire.session && side == 1 && wire.number % 2 == 0, wire.number);
        self.enter(at);
        let sync = self.ends[at].sync.as_mut().unwrap();
        let said = if host { sync.changed() } else { sync.changed_on(number) };
        self.told(at);
        self.wires[link].to[1 - side].extend(said);
    }

    /// The next message to this side arrives, if there is one.
    fn arrives(&mut self, link: usize, side: usize) -> bool {
        let wire = &mut self.wires[link];
        let Some(message) = wire.to[side].pop_front() else { return false };
        say(|| format!("    {} -> {}: {message:?}", wire.ends[1 - side], wire.ends[side]));
        let (at, host, number) = (wire.ends[side], wire.session && side == 1 && wire.number % 2 == 0, wire.number);
        let asked = match &message {
            ConfigSync::Want { paths } => paths.len(),
            ConfigSync::More { .. } => 1,
            _ => 0,
        };
        self.enter(at);
        self.sent += usize::from(asked > 0 || matches!(message, ConfigSync::File { .. } | ConfigSync::Part { .. }));
        let sync = self.ends[at].sync.as_mut().unwrap();
        let replies = if host { sync.handle(message) } else { sync.handle_on(number, message) };
        self.told(at);
        self.wires[link].unanswered |= replies.len() < asked;
        self.wires[link].to[1 - side].extend(replies);
        true
    }

    fn carry(&mut self, link: usize, messages: usize) -> usize {
        let mut carried = 0;
        while carried < messages && (0..2).filter(|side| self.arrives(link, *side)).count() > 0 {
            carried += 1;
        }
        if carried == 300 {
            self.endless = Some(format!("without end: {:?}", self.wires[link].to));
        }
        carried
    }

    fn talk(&mut self, link: usize) {
        self.look(link, 0);
        self.look(link, 1);
        self.carry(link, 300);
    }

    /// Everybody started and linked, until nobody says anything more. What is still said, if that has no end.
    fn settle(&mut self) -> Result<(), String> {
        for at in 0..self.ends.len() {
            let shut = std::mem::take(&mut self.ends[at].shut);
            // What could not be written is tried again on the next link.
            for link in (0..self.wires.len()).filter(|link| !shut.is_empty() && self.wires[*link].ends.contains(&at)).collect::<Vec<_>>() {
                self.cut(link);
            }
            shut.iter().for_each(|folder| mode(&self.ends[at].dir.join("apps").join(FOLDERS[*folder]), 0o700));
            self.ends[at].killed = false;
        }
        for at in 0..self.ends.len() {
            self.start(at);
        }
        self.pass(20);
        for link in 0..self.wires.len() {
            if std::mem::take(&mut self.wires[link].unanswered) {
                self.cut(link);
            }
            self.open(link);
        }
        let mut last = String::new();
        let mut rounds = 0;
        for _ in 0..if self.before { 16 } else { 12 } {
            self.pass(1_000);
            let mut quiet = true;
            let (sent, one_at_a_time) = (self.sent, self.ends.iter().enumerate().any(|(at, end)| end.before && self.wires.iter().filter(|wire| wire.ends.contains(&at)).count() > 1));
            for link in 0..self.wires.len() {
                self.open(link);
                quiet &= self.carry(link, 300) == 0;
                (0..2).for_each(|side| self.look(link, side));
                if self.wires[link].to.iter().any(|to| !to.is_empty()) {
                    last = format!("{:?}", self.wires[link].to);
                }
                quiet &= self.carry(link, 300) == 0;
            }
            // (A session says all there is each time that one begins.)
            if one_at_a_time {
                rounds = if sent == self.sent { rounds + 1 } else { 0 };
                quiet = rounds > 1;
            }
            if let Some(mut wrong) = self.endless.take() {
                wrong.truncate(600);
                return Err(wrong);
            }
            if quiet {
                self.by.clear();
                self.unseen = vec![BTreeSet::new(); self.ends.len()];
                return Ok(());
            }
        }
        last.truncate(600);
        Err(format!("never quiet: {last}"))
    }

    fn holds(&self, at: usize) -> BTreeMap<String, Vec<u8>> {
        let root = self.ends[at].dir.join("apps");
        files_in(&root).into_keys().filter(|path| root.join(path).is_file() && !arriving(path)).map(|path| (path.to_string_lossy().into_owned(), std::fs::read(root.join(&path)).unwrap())).collect()
    }

    /// `written`: as something new, at this moment; or deleted.
    fn was_made(&mut self, at: usize, path: &str, written: bool) {
        let now = std::fs::read(self.ends[at].dir.join("apps").join(path)).ok();
        if now.as_ref().is_none_or(Vec::is_empty) {
            self.gone_once.insert(path.to_string());
        }
        let known = || {
            let state = std::fs::read(self.ends[at].dir.join("local/sync-state.json")).ok().and_then(|text| serde_json::from_slice::<State>(&text).ok()).unwrap_or_default();
            state.known.contains(path)
        };
        // (What is renamed or put back has the time that it had, and yields to what was written elsewhere meanwhile.)
        let raced = (self.wrong_clock || !written) && self.by.get(path).is_some_and(|by| by.iter().any(|by| *by != at));
        // (A deletion not looked at yet; kept if the program stops before it is, or there is none.)
        if now.is_none() {
            self.unseen[at].insert(path.to_string());
        } else {
            self.unseen[at].remove(path);
        }
        let unseen = now.is_some() && (0..self.ends.len()).any(|other| other != at && self.unseen[other].contains(path));
        // (What a program that was killed had seen last may be a while ago.)
        if raced || self.ends[at].killed && self.ends[at].sync.is_none() || unseen && self.stops || now.is_none() && !known() {
            self.unsaid.insert(path.to_string());
        } else if !self.by.contains_key(path) || !self.wrong_clock && written {
            self.unsaid.remove(path);
        }
        self.by.entry(path.to_string()).or_default().insert(at);
        self.last.insert(path.to_string(), now);
    }

    /// What is in this folder, by [`FILES`]' names.
    fn of_folder(folder: &str) -> impl Iterator<Item = &'static str> + '_ {
        FILES.into_iter().filter(move |file| file.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/')))
    }

    /// One step. Whether there was anything to do.
    fn step(&mut self, step: Step) -> bool {
        self.pass(self.apart);
        // (Whoever would change something at an end with a folder shut finds it so.)
        if matches!(step, Write { at, .. } | Delete { at, .. } | Rename { at, .. } | RenameFolder { at, .. } | DeleteFolder { at, .. } | PutBack { at, .. } | PutBackFolder { at, .. } | Restore { at } | Kill { at, .. } if !self.ends[at].shut.is_empty()) {
            return false;
        }
        say(|| format!("{} {step:?}", self.now - BEGINS));
        let apps = |world: &World, at: usize| world.ends[at].dir.join("apps");
        let trash = |world: &World, at: usize, path: &str| world.ends[at].dir.join("trash").join(path.replace('/', "~"));
        match step {
            Write { at, file, what, beside } => {
                let (path, full) = (FILES[file], apps(self, at).join(FILES[file]));
                self.written += 1;
                let mut text = format!("{path} {:04}", self.written).into_bytes();
                match what {
                    New => {}
                    Large => text.resize(PART as usize + 100, b'.'),
                    Empty => text.clear(),
                    Same => match std::fs::read(&full) {
                        Ok(has) => text = has,
                        Err(_) => return false,
                    },
                }
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                if beside {
                    let scratch = full.with_file_name(".beside.new");
                    std::fs::write(&scratch, &text).unwrap();
                    std::fs::rename(&scratch, &full).unwrap();
                } else {
                    std::fs::write(&full, &text).unwrap();
                }
                self.was_made(at, path, true);
                self.told(at);
            }
            Delete { at, file } => {
                if std::fs::rename(apps(self, at).join(FILES[file]), trash(self, at, FILES[file])).is_err() {
                    return false;
                }
                self.was_made(at, FILES[file], true);
                self.told(at);
            }
            Rename { at, from, to } => {
                let to_file = apps(self, at).join(FILES[to]);
                if from == to || !apps(self, at).join(FILES[from]).is_file() {
                    return false;
                }
                std::fs::create_dir_all(to_file.parent().unwrap()).unwrap();
                std::fs::rename(apps(self, at).join(FILES[from]), to_file).unwrap();
                self.was_made(at, FILES[from], true);
                self.was_made(at, FILES[to], false);
                self.told(at);
            }
            RenameFolder { at, from, to } => {
                let (old, new) = (apps(self, at).join(FOLDERS[from]), apps(self, at).join(FOLDERS[to]));
                let there: Vec<&str> = Self::of_folder(FOLDERS[from]).filter(|f| apps(self, at).join(f).is_file()).collect();
                // (An empty folder left behind is no hindrance to a file manager.)
                let _ = std::fs::remove_dir(&new);
                if from == to || FOLDERS[from] == "chats" || FOLDERS[to] == "chats" || there.is_empty() || new.exists() {
                    return false;
                }
                std::fs::rename(old, new).unwrap();
                for file in there {
                    self.was_made(at, file, true);
                    self.was_made(at, &file.replace(FOLDERS[from], FOLDERS[to]), false);
                }
                self.told(at);
            }
            DeleteFolder { at, folder } => {
                let there: Vec<&str> = Self::of_folder(FOLDERS[folder]).filter(|f| apps(self, at).join(f).is_file()).collect();
                if FOLDERS[folder] == "chats" || there.is_empty() {
                    return false;
                }
                let kept = trash(self, at, FOLDERS[folder]);
                let _ = std::fs::remove_dir_all(&kept);
                std::fs::rename(apps(self, at).join(FOLDERS[folder]), kept).unwrap();
                there.into_iter().for_each(|file| self.was_made(at, file, true));
                self.told(at);
            }
            PutBack { at, file, copy } => {
                let (kept, full) = (trash(self, at, FILES[file]), apps(self, at).join(FILES[file]));
                if full.exists() || !kept.exists() {
                    return false;
                }
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                self.back(at, &kept, &full, copy);
                self.was_made(at, FILES[file], false);
                self.told(at);
            }
            PutBackFolder { at, folder, copy } => {
                let (kept, full) = (trash(self, at, FOLDERS[folder]), apps(self, at).join(FOLDERS[folder]));
                let _ = std::fs::remove_dir(&full);
                if full.exists() || !kept.exists() {
                    return false;
                }
                if copy {
                    std::fs::create_dir_all(&full).unwrap();
                    for path in files_in(&kept).into_keys() {
                        self.back(at, &kept.join(&path), &full.join(&path), true);
                    }
                } else {
                    std::fs::rename(&kept, &full).unwrap();
                }
                Self::of_folder(FOLDERS[folder]).filter(|f| apps(self, at).join(f).is_file()).collect::<Vec<_>>().into_iter().for_each(|file| self.was_made(at, file, false));
                self.told(at);
            }
            Clock { at, off } => {
                self.ends[at].off = off;
                self.pass(1);
            }
            Pass { ms } => self.pass(ms),
            Stop { at } => {
                if self.ends[at].sync.is_none() {
                    return false;
                }
                self.stop(at);
            }
            Kill { at, emptied } => {
                if self.ends[at].sync.is_none() {
                    return false;
                }
                for link in (0..self.wires.len()).filter(|link| self.wires[*link].ends.contains(&at)).collect::<Vec<_>>() {
                    self.cut_but(link, Some(at));
                }
                (self.ends[at].sync, self.ends[at].watched, self.ends[at].killed) = (None, None, true);
                // (One that others have too: nobody can have back what was here alone.)
                let file = emptied.map(|file| FILES[file]).filter(|file| !self.by.contains_key(*file) && self.ends.iter().all(|end| std::fs::read(end.dir.join("apps").join(file)).ok().is_some_and(|holds| self.last.get(*file) == Some(&Some(holds)))));
                if let Some(file) = file {
                    let full = apps(self, at).join(file);
                    let then = std::fs::metadata(&full).unwrap().modified().unwrap();
                    std::fs::write(&full, b"").unwrap();
                    std::fs::File::options().write(true).open(&full).unwrap().set_modified(then).unwrap();
                }
            }
            Restore { at } => {
                let before = self.holds(at);
                self.enter(at);
                let Some(sync) = self.ends[at].sync.as_mut() else { return false };
                if sync.restore(0, "") == 0 {
                    return false;
                }
                for file in self.holds(at).into_keys().filter(|file| !before.contains_key(file)) {
                    self.was_made(at, &file, false);
                }
                self.told(at);
            }
            Shut { at, folder } => {
                let folder_there = apps(self, at).join(FOLDERS[folder]);
                if !folder_there.is_dir() {
                    return false;
                }
                mode(&folder_there, 0o500);
                self.ends[at].shut.insert(folder);
            }
            Start { at } => {
                if self.ends[at].sync.is_some() {
                    return false;
                }
                self.start(at);
            }
            Cut { link } => {
                if !self.wires[link].up {
                    return false;
                }
                self.cut(link);
            }
            Open { link } => {
                if self.wires[link].up {
                    return false;
                }
                self.open(link);
            }
            Look { link, side } => self.look(link, side),
            Carry { link, messages } => {
                return self.carry(link, messages) > 0;
            }
            Talk { link } => self.talk(link),
        }
        true
    }

    fn back(&self, at: usize, kept: &Path, full: &Path, copy: bool) {
        if !copy {
            std::fs::rename(kept, full).unwrap();
            return;
        }
        self.enter(at);
        let then = changed_ms(&std::fs::metadata(kept).unwrap());
        std::fs::copy(kept, full).unwrap();
        std::fs::File::options().write(true).open(full).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_millis(then)).unwrap();
    }

    /// What is wrong with it now that all is settled, if anything is.
    fn judge(&mut self, in_turn: bool) -> Result<(), String> {
        let short = |text: Option<&Vec<u8>>| text.map_or("nothing".to_string(), |t| format!("{:?} ({} bytes)", String::from_utf8_lossy(&t[..t.len().min(24)]), t.len()));
        let first = self.holds(0);
        for at in 1..self.ends.len() {
            let here = self.holds(at);
            for path in first.keys().chain(here.keys()) {
                if first.get(path) != here.get(path) {
                    return Err(format!("differ: {path} is {} at 0 and {} at {at}", short(first.get(path)), short(here.get(path))));
                }
            }
        }
        let deleted = |world: &World, at: usize| match world.ends[at].sync.as_ref().unwrap() {
            Program::Now(sync) => sync.state.deleted.keys().cloned().collect::<BTreeSet<_>>(),
            Program::Before(_) => serde_json::from_slice::<State>(&std::fs::read(world.ends[at].dir.join("local/sync-state.json")).unwrap()).unwrap().deleted.into_keys().collect(),
        };
        for at in 1..self.ends.len() {
            let (zero, here) = (deleted(self, 0), deleted(self, at));
            if zero != here {
                return Err(format!("deletions differ: {:?} at 0 or {at} alone", zero.symmetric_difference(&here).collect::<Vec<_>>()));
            }
        }
        for path in KEPT {
            if !first.contains_key(path) {
                return Err(format!("gone: {path}, which nobody touched"));
            }
        }
        for (path, last) in &self.last {
            if !self.before && !self.unsaid.contains(path) && (in_turn || !self.wrong_clock) && first.get(path) != last.as_ref() {
                return Err(format!("not the last: {path} is {} and was last {}", short(first.get(path)), short(last.as_ref())));
            }
            if !self.gone_once.contains(path) && !first.contains_key(path) {
                return Err(format!("gone: {path}, which nobody deleted"));
            }
        }
        Ok(())
    }
}

/// Make it, and say what came out wrong.
fn make(history: &History, name: &str, root: &Path) -> Result<(), String> {
    let mut world = World::new(history, name, root);
    let made = (|| {
        for step in &history.steps {
            let done = world.step(*step);
            if history.in_turn && done && !matches!(step, Stop { .. } | Shut { .. } | Cut { .. } | Clock { .. } | Pass { .. }) && world.ends.iter().all(|end| end.sync.is_some()) {
                world.settle()?;
                world.judge(true).map_err(|e| format!("{e} (after {step:?})"))?;
            }
        }
        world.settle()?;
        world.judge(history.in_turn)?;
        // All stopped and started once more: nothing comes of that.
        (0..world.ends.len()).for_each(|at| world.stop(at));
        world.pass(60_000);
        world.settle().map_err(|e| format!("once more: {e}"))?;
        world.judge(history.in_turn).map_err(|e| format!("once more: {e}"))?;
        // (A piece of a file whose folder went elsewhere meanwhile goes with it, and is left there.)
        // (And what was on its way as the program was killed is written over once it comes again, if it does.)
        let moved = history.steps.iter().any(|step| matches!(step, RenameFolder { .. } | DeleteFolder { .. } | Kill { .. }));
        for (at, end) in world.ends.iter().enumerate().filter(|_| !moved) {
            let left: Vec<PathBuf> = files_in(&end.dir.join("apps")).into_keys().filter(|path| arriving(path)).collect();
            if !left.is_empty() {
                return Err(format!("left beside at {at}: {left:?}"));
            }
        }
        Ok(())
    })();
    clock::enter(None);
    for end in &world.ends {
        FOLDERS.iter().for_each(|folder| mode(&end.dir.join("apps").join(folder), 0o700));
    }
    made
}

/// The same numbers each time (splitmix64).
struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.roll() % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }
}

/// The history of this seed: by turns with all clocks right, with wrong ones, and in step all the while with wrong ones. `mixed`: and with the release before
/// at some of the ends.
fn of_seed(seed: u64, mixed: bool) -> History {
    let mut dice = Dice(seed.wrapping_mul(0x5851_f42d_4c95_7f2d));
    let (wrong_clocks, in_turn) = [(false, false), (true, false), (true, true)][(seed % 3) as usize];
    let at_once = !in_turn && dice.one_in(8);
    let links = match dice.below(4) {
        0 => vec![(0, 1, dice.one_in(2))],
        1 => vec![(0, 1, dice.one_in(2)), (2, 1, false)],
        2 => vec![(0, 1, dice.one_in(2)), (2, 1, false), (0, 2, false)],
        _ => vec![(0, 1, false)],
    };
    let ends = links.iter().map(|(a, b, _)| a.max(b) + 1).max().unwrap();
    // Few files in one history, or nothing happens twice to one.
    let files: Vec<usize> = (0..2 + dice.below(3)).map(|_| dice.below(FILES.len())).collect();
    let large = dice.one_in(5);
    let mut steps = Vec::new();
    for _ in 0..6 + dice.below(if in_turn { 8 } else { 16 }) {
        let (at, link, file) = (dice.below(ends), dice.below(links.len()), dice.of(&files));
        steps.push(match dice.below(if in_turn { 66 } else { 100 }) {
            0..=19 => {
                let what = if large && dice.one_in(3) { Large } else { dice.of(&[New, New, New, New, Same, Empty]) };
                Write { at, file, what, beside: dice.one_in(2) }
            }
            20..=29 => Delete { at, file },
            30..=35 => Rename { at, from: file, to: if dice.one_in(2) { dice.of(&files) } else { dice.below(FILES.len()) } },
            36..=39 => {
                let from = dice.below(2);
                RenameFolder { at, from, to: 1 - from }
            }
            40..=41 => DeleteFolder { at, folder: dice.below(2) },
            42..=46 => PutBack { at, file, copy: dice.one_in(2) },
            47..=49 => PutBackFolder { at, folder: dice.below(2), copy: dice.one_in(2) },
            50..=53 if wrong_clocks => Clock { at, off: dice.of(&[0, 0, -86_400_000, -3_600_000, -1_500, 1_500, 3_600_000, 86_400_000]) },
            50..=57 => Pass { ms: dice.of(&[1, 1_000, 10_000, 600_000, 7_200_000, 200_000_000]) },
            58 => Kill { at, emptied: if dice.one_in(2) { Some(file) } else { None } },
            59..=60 => Stop { at },
            61 if dice.one_in(2) => Restore { at },
            61 => Shut { at, folder: dice.below(3) },
            62..=65 => Start { at },
            66..=68 => Cut { link },
            69..=74 => Open { link },
            75..=81 => Look { link, side: dice.below(2) },
            82..=87 => Carry { link, messages: 1 + dice.below(4) },
            _ => Talk { link },
        });
    }
    let says_when_made = !dice.one_in(6);
    if !mixed {
        return History { links, says_when_made, in_turn, at_once, before: 0, steps };
    }
    let before = (1 + dice.below((1 << ends) - 1) as u8) | if dice.one_in(2) { 128 } else { 0 };
    // (More than one of its messages holds it never took: see `versions`. And it has no side links.)
    steps.iter_mut().for_each(|step| if let Write { what, .. } = step { if *what == Large { *what = New } });
    let links = links.into_iter().enumerate().map(|(n, (a, b, _))| (a, b, n == 0)).collect();
    History { links, says_when_made, in_turn, at_once, before, steps }
}

/// What kind of wrong it is: a shorter history is to go wrong in the same way.
fn kind(wrong: &str) -> &str {
    wrong.split(':').next().unwrap()
}

/// Shorter, step by step, while it still goes wrong like that.
fn shorter(history: &History, wrong: &str, name: &str, root: &Path) -> (History, String) {
    let (mut least, mut says) = (history.clone(), wrong.to_string());
    let mut chunk = least.steps.len();
    while chunk > 0 {
        let mut from = 0;
        let mut left_out = false;
        while from < least.steps.len() {
            let mut tried = least.clone();
            tried.steps.drain(from..(from + chunk).min(least.steps.len()));
            match make(&tried, name, root) {
                Err(e) if kind(&e) == kind(wrong) => (least, says, left_out) = (tried, e, true),
                _ => from += chunk,
            }
        }
        if !left_out || chunk > 1 {
            chunk /= 2;
        }
    }
    // And with fewer ends, if that will do.
    for links in [vec![(0, 1, false)], vec![(0, 1, false), (2, 1, false)]] {
        let tried = History { links, ..least.clone() };
        let uses = |n: usize| least.steps.iter().any(|s| matches!(*s, Write { at, .. } | Delete { at, .. } | Rename { at, .. } | RenameFolder { at, .. } | DeleteFolder { at, .. } | PutBack { at, .. } | PutBackFolder { at, .. } | Clock { at, .. } | Kill { at, .. } | Restore { at } | Shut { at, .. } | Stop { at } | Start { at } if at >= n) || matches!(*s, Cut { link } | Open { link } | Look { link, .. } | Carry { link, .. } | Talk { link } if link + 1 >= n));
        if tried.links.len() < least.links.len() && !uses(tried.links.len() + 1) {
            if let Err(e) = make(&tried, name, root) {
                if kind(&e) == kind(wrong) {
                    return (tried, e);
                }
            }
        }
    }
    (least, says)
}

/// A folder for these on a disk that keeps a file's time to the millisecond, and makes one in less: they make many small files.
/// (`TMPDIR` may be on a share that does neither: one says the millisecond first, and only the second once it has asked its server.)
fn root() -> Option<Dir> {
    let ours = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    [ours, Some(std::env::temp_dir())].into_iter().flatten().find_map(|on| {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let dir = Dir(on.join(format!("spatiand-sync-histories-{}-{}", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed))));
        std::fs::create_dir_all(&*dir).ok()?;
        let time = |n: u32| {
            let file = dir.join(n.to_string());
            std::fs::write(&file, b"x").ok()?;
            std::fs::metadata(&file).ok()?.modified().ok()
        };
        let began = std::time::Instant::now();
        let times: Vec<SystemTime> = (0..5)
            .map_while(|n| {
                std::thread::sleep(std::time::Duration::from_millis(3));
                time(n)
            })
            .collect();
        let good = times.len() == 5 && times.windows(2).all(|t| t[0] < t[1]) && began.elapsed() < std::time::Duration::from_millis(100);
        good.then_some(dir)
    })
}

/// A history kept, with side links: what went wrong with it, once.
fn replay(links: &[(usize, usize, bool)], in_turn: bool, steps: &[Step]) {
    let Some(root) = root() else {
        eprintln!("(no disk here that keeps a file's time to the millisecond: not tried)");
        return;
    };
    for says_when_made in [true, false] {
        let history = History { links: links.to_vec(), says_when_made, in_turn, at_once: false, before: 0, steps: steps.to_vec() };
        if let Err(wrong) = make(&history, "kept", &root) {
            panic!("{wrong} (a disk that says when a file was made: {says_when_made})");
        }
    }
}

/// The links of three ends, the second a host that the others are linked with: a glasses' session and a side link.
const STAR: [(usize, usize, bool); 2] = [(0, 1, true), (2, 1, false)];

/// **An empty file is as old at each end that it comes to**: said a millisecond older than it is, and written with the time said, it was
/// a millisecond older at each end that it went through. Put back after its deletion, at the third it was as old as that, and
/// two ends told each other of it and of its deletion for ever; emptied after a version from a clock ahead, it was the older.
#[test]
fn an_empty_file_is_no_older_at_the_third_end() {
    replay(&STAR, true, &[Write { at: 1, file: 3, what: Empty, beside: true }, Delete { at: 0, file: 3 }, PutBack { at: 0, file: 3, copy: false }]);
    replay(&STAR, true, &[Clock { at: 2, off: 86400000 }, Write { at: 2, file: 4, what: New, beside: true }, Write { at: 0, file: 4, what: Empty, beside: true }]);
}

/// **What was said last on a link is made good though both have the same meanwhile**: the host had said that the file was deleted, took
/// it from another machine as saved once more since, and heard on the first link that it is there as before -- the same, so
/// nothing was said of it any more; and the other end, which had heard of the deletion alone, had it no longer.
#[test]
fn a_deletion_said_and_undone_as_the_other_end_says_it_has_the_same_is_said_to_be_undone() {
    replay(&[(0, 1, false), (2, 1, false)], true, &[Write { at: 2, file: 4, what: New, beside: true }, Stop { at: 1 }, Delete { at: 1, file: 4 }, Write { at: 0, file: 4, what: Same, beside: false }]);
}

/// **A file put over a newer one is what the file is now**: renamed over it, or a copy of it from a backup, as file managers make
/// them, has an older time than the one that it replaces. The other end's copy of what it replaced came back within a second or two.
#[test]
fn a_file_put_over_a_newer_one_is_kept() {
    replay(&[(0, 1, false)], true, &[Write { at: 1, file: 3, what: New, beside: true }, Write { at: 1, file: 1, what: New, beside: true }, Rename { at: 0, from: 3, to: 1 }]);
}

/// **A folder made anew does not make what went with the one before go later**: a pal's folder deleted, one of its files changed
/// elsewhere, and then something written into a folder of that name here: when the first had gone was forgotten as it was there again,
/// and what was in it was taken for deleted when the new one was made, after the change.
#[test]
fn a_folder_made_anew_leaves_what_went_with_the_last_as_old_as_it_is() {
    replay(&[(0, 1, true)], false, &[Write { at: 0, file: 3, what: New, beside: false }, Talk { link: 0 }, DeleteFolder { at: 1, folder: 0 }, Write { at: 0, file: 3, what: New, beside: false }, Write { at: 1, file: 4, what: New, beside: true }]);
}

/// **The latest time that something was saved goes on to who is not linked with whom it was saved by**: a host had heard that the same was
/// saved once more, later, and told nobody, its own file being as it was. What was then written at the third end by a clock behind
/// was dated after the time that it knew of, and was the older of the two.
#[test]
fn the_same_saved_again_is_as_late_at_the_third_end() {
    replay(&STAR, true, &[Write { at: 1, file: 4, what: New, beside: false }, Write { at: 0, file: 4, what: Same, beside: true }, Clock { at: 2, off: -86400000 }, Write { at: 2, file: 4, what: New, beside: false }]);
    replay(&STAR, true, &[Write { at: 1, file: 0, what: Empty, beside: false }, Clock { at: 2, off: 3600000 }, Write { at: 2, file: 0, what: Same, beside: true }, Write { at: 0, file: 0, what: New, beside: true }]);
}

/// **What is done while no program runs is newer than what was there before too**, whatever the clocks say: written, deleted, or another
/// put in its place. What the versions were that a program had seen last is kept for its next start.
#[test]
fn what_is_done_while_no_program_runs_is_the_newer() {
    let pair = [(0, 1, true)];
    replay(&pair, true, &[Clock { at: 1, off: 3600000 }, Write { at: 1, file: 6, what: New, beside: false }, Stop { at: 0 }, Write { at: 0, file: 6, what: New, beside: true }]);
    replay(&pair, true, &[Write { at: 0, file: 0, what: New, beside: true }, Clock { at: 1, off: -3600000 }, Stop { at: 1 }, Delete { at: 1, file: 0 }]);
    replay(&pair, true, &[Write { at: 0, file: 1, what: New, beside: false }, Write { at: 0, file: 3, what: New, beside: true }, Stop { at: 0 }, Rename { at: 0, from: 1, to: 3 }]);
}

/// **A file put over one that was saved again elsewhere since is the newer too**, though its own time is between the two.
#[test]
fn a_file_put_over_one_saved_again_elsewhere_is_kept() {
    replay(&[(0, 1, false)], true, &[Write { at: 1, file: 4, what: New, beside: false }, Write { at: 1, file: 0, what: Empty, beside: true }, Write { at: 1, file: 4, what: Same, beside: false }, Rename { at: 0, from: 0, to: 4 }]);
    replay(&STAR, true, &[Write { at: 0, file: 3, what: New, beside: true }, Write { at: 2, file: 6, what: New, beside: true }, Write { at: 1, file: 3, what: Same, beside: true }, Rename { at: 2, from: 6, to: 3 }]);
}

/// **A deletion that the watch was told of is as late as that**, also where the folder has given its place to one that has not changed for longer.
#[test]
fn a_file_deleted_before_an_older_folder_took_the_place_of_its_own_stays_deleted() {
    replay(&[(0, 1, false), (2, 1, false)], false, &[Write { at: 1, file: 6, what: Empty, beside: false }, Write { at: 1, file: 3, what: Empty, beside: false }, Talk { link: 0 }, Write { at: 2, file: 3, what: New, beside: true }, Delete { at: 1, file: 3 }, RenameFolder { at: 1, from: 1, to: 0 }]);
}

/// **A file asked for before this end has looked at it again is sent as it will be said**: emptied by a clock behind, said, and saved once more
/// as the other end asked for it. It was sent with the time of that clock, refused there, and nothing was said of it any more.
#[test]
fn a_file_saved_again_as_it_is_asked_for_arrives() {
    replay(&[(0, 1, false)], false, &[Write { at: 0, file: 3, what: Large, beside: false }, Talk { link: 0 }, Clock { at: 0, off: -86400000 }, Write { at: 0, file: 3, what: Empty, beside: true }, Look { link: 0, side: 0 }, Write { at: 0, file: 3, what: Same, beside: false }]);
}

/// **What is put back is newer than every deletion of it that is known**: deleted at two ends, it was dated after the one of the end where it
/// was put back, and the other's, later, deleted it again.
#[test]
fn a_file_deleted_at_two_ends_and_put_back_at_one_is_kept() {
    replay(&STAR, true, &[Write { at: 1, file: 4, what: New, beside: false }, Stop { at: 1 }, Delete { at: 1, file: 4 }, RenameFolder { at: 2, from: 0, to: 1 }, Start { at: 1 }, RenameFolder { at: 1, from: 1, to: 0 }]);
}

/// **A folder renamed back is kept though what is in it was dated just after another version once**, as a password sealed again is.
#[test]
fn a_file_dated_by_the_sync_is_not_taken_for_one_dated_on_purpose() {
    replay(&[(0, 1, true)], true, &[Write { at: 0, file: 4, what: New, beside: false }, Clock { at: 1, off: -86400000 }, RenameFolder { at: 0, from: 0, to: 1 }, Write { at: 1, file: 6, what: New, beside: false }, RenameFolder { at: 0, from: 1, to: 0 }]);
}

/// **What a machine that lost its power has left of a file is not the newer for what is known of the file**: that the same had been saved
/// once more elsewhere since. It has its own time still, and nothing in it.
#[test]
fn a_file_left_empty_as_the_power_went_empties_no_other() {
    replay(&[(0, 1, false)], true, &[Write { at: 0, file: 5, what: New, beside: true }, Write { at: 1, file: 5, what: Same, beside: false }, Write { at: 0, file: 0, what: New, beside: false }, Kill { at: 0, emptied: Some(5) }]);
}

/// **Nor where the clock was behind as it was saved there last**: its own time is what is remembered of it, and not only the latest.
#[test]
fn a_file_left_empty_as_the_power_went_with_the_clock_behind_empties_no_other() {
    replay(&[(0, 1, false)], true, &[Write { at: 1, file: 2, what: New, beside: false }, Clock { at: 0, off: -3600000 }, Write { at: 0, file: 2, what: Same, beside: true }, Kill { at: 0, emptied: Some(2) }]);
}

/// **A clock that is a year ahead, or behind, or begins at 1970, and is put right again, makes nothing older**: what was done last is what all have,
/// at whichever end and by whichever clock, while it is wrong and after.
#[test]
fn a_clock_a_year_off_and_put_right_makes_nothing_older() {
    const YEAR: i64 = 365 * 86_400_000;
    for off in [YEAR, -YEAR, 3_600_000 - BEGINS as i64] {
        for (wrong, other) in [(0, 2), (1, 0), (2, 1)] {
            let (right, file) = (Clock { at: wrong, off: 0 }, 1);
            let (wrong_now, new) = (Clock { at: wrong, off }, |at| Write { at, file, what: New, beside: at == 1 });
            replay(&STAR, true, &[wrong_now, new(wrong), new(other), new(wrong), right, new(wrong), new(other)]);
            replay(&STAR, true, &[new(other), wrong_now, Delete { at: wrong, file }, new(other), right, Delete { at: wrong, file }, new(other)]);
            replay(&STAR, true, &[wrong_now, new(wrong), right, Delete { at: other, file }, PutBack { at: other, file, copy: false }, Delete { at: wrong, file }]);
            replay(&STAR, true, &[wrong_now, new(wrong), Stop { at: wrong }, right, new(wrong), Start { at: wrong }, new(other), Write { at: wrong, file, what: Empty, beside: false }]);
            replay(&STAR, true, &[wrong_now, new(wrong), Kill { at: wrong, emptied: Some(file) }, right, new(other), Restore { at: other }]);
        }
    }
}

/// **After any history the ends agree, are quiet, and have what was made last.** (See the top of this file.)
#[test]
fn after_any_history_all_agree_are_quiet_and_have_what_was_made_last() {
    try_them(300, false);
}

/// **So do they with the release before at some of the ends, or there and then updated, and then put back**, but for which was the last: nobody goes on
/// asking for ever, and nothing is lost that nobody deleted.
#[test]
fn after_any_history_with_the_release_before_all_agree_and_are_quiet() {
    try_them(200, true);
}

fn try_them(usual: u64, mixed: bool) {
    let number = |name: &str, usual: u64| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(usual);
    let (many, first, threads) = (number("SPATIAND_SYNC_HISTORIES", usual), number("SPATIAND_SYNC_SEED", 1), number("SPATIAND_SYNC_THREADS", 4));
    let Some(root) = root() else {
        eprintln!("(no disk here that keeps a file's time to the millisecond: not tried)");
        return;
    };
    let next = AtomicU64::new(first);
    let wrong: Mutex<Vec<(u64, History, String)>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let seed = next.fetch_add(1, Ordering::Relaxed);
                if seed >= first + many {
                    return;
                }
                let history = of_seed(seed, mixed);
                let name = format!("h{seed}-{mixed}");
                if let Err(e) = make(&history, &name, &root) {
                    // (Shortened: the first few.)
                    let few = wrong.lock().unwrap().len() < number("SPATIAND_SYNC_SHORTEN", 12) as usize;
                    let (history, e) = if few { shorter(&history, &e, &name, &root) } else { (history, e) };
                    wrong.lock().unwrap().push((seed, history, e));
                }
            });
        }
    });
    let mut wrong = wrong.into_inner().unwrap();
    wrong.sort_by_key(|(seed, ..)| *seed);
    for (seed, history, e) in &wrong {
        eprintln!("seed {seed}: {e}\n    links {:?}, says when made {}, in turn {}, at once {}, with the release before {:#b}\n    {:?}", history.links, history.says_when_made, history.in_turn, history.at_once, history.before, history.steps);
    }
    assert!(wrong.is_empty(), "{} of {many} histories went wrong", wrong.len());
}

