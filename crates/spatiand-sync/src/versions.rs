//! **The release before and this build, on machines linked with each other and one after the other on one machine**: nothing is lost, and nothing is said for
//! ever. What is said goes over the wire as bytes, and an end passes over what it cannot read, as both builds do.

use std::collections::{BTreeMap, VecDeque};

use spatiand_stream::{from_bytes, to_bytes, ConfigSync};

use super::tests::{write_at, Dir};
use super::world::{all_in, takes_for_one};
use super::{now_ms, release, Sync, PART};

/// The settings' sync of one build or the other.
pub(crate) enum Program {
    Now(Box<Sync>),
    Before(release::Sync),
}
use Program::*;

fn over<A: serde::Serialize, B: serde::de::DeserializeOwned>(said: &A) -> Option<B> {
    from_bytes(&to_bytes(said).unwrap()).ok()
}

fn read(said: release::ConfigSync) -> ConfigSync {
    over(&said).expect("what the release says is read")
}

impl Program {
    fn open(dir: &Dir, now: bool) -> Program {
        let (apps, local) = (dir.join("apps"), dir.join("local"));
        if now { Now(Box::new(Sync::open_with(apps, local, false))) } else { Before(release::Sync::open(apps, local)) }
    }

    pub(crate) fn hello_on(&mut self, link: u64) -> ConfigSync {
        match self {
            Now(sync) => sync.hello_on(link),
            Before(sync) => read(sync.hello()),
        }
    }

    pub(crate) fn changed(&mut self) -> Option<ConfigSync> {
        match self {
            Now(sync) => sync.changed(),
            Before(sync) => sync.changed().map(read),
        }
    }

    pub(crate) fn changed_on(&mut self, link: u64) -> Option<ConfigSync> {
        match self {
            Now(sync) => sync.changed_on(link),
            Before(sync) => sync.changed().map(read),
        }
    }

    pub(crate) fn handle(&mut self, message: ConfigSync) -> Vec<ConfigSync> {
        match self {
            Now(sync) => sync.handle(message),
            Before(sync) => over(&message).map_or_else(Vec::new, |message| sync.handle(message).into_iter().map(read).collect()),
        }
    }

    pub(crate) fn handle_on(&mut self, link: u64, message: ConfigSync) -> Vec<ConfigSync> {
        match self {
            Now(sync) => sync.handle_on(link, message),
            Before(_) => self.handle(message),
        }
    }

    pub(crate) fn linked(&mut self, link: u64) {
        if let Now(sync) = self {
            sync.linked(link);
        }
    }

    pub(crate) fn unlinked(&mut self, link: u64) {
        if let Now(sync) = self {
            sync.unlinked(link);
        }
    }

    pub(crate) fn session_left(&mut self) {
        if let Now(sync) = self {
            sync.session_left();
        }
    }

    pub(crate) fn restore(&mut self, since_ms: u64, prefix: &str) -> usize {
        match self {
            Now(sync) => sync.restore(since_ms, prefix),
            Before(sync) => sync.restore(since_ms, prefix),
        }
    }
}

/// A machine, and which build it has.
struct Machine {
    dir: Dir,
    program: Program,
}

fn machine(name: &str, now: bool) -> Machine {
    let dir = Dir::fresh("spatiand-sync", name);
    let program = Program::open(&dir, now);
    Machine { dir, program }
}

impl Machine {
    /// From here on it has this build.
    fn has(&mut self, now: bool) {
        self.program = Program::open(&self.dir, now);
    }

    fn holds(&self) -> BTreeMap<String, String> {
        all_in(&self.dir.join("apps"))
    }
}

/// A session of a room with a host: all that is said as it begins, and as each looks at its folder a few times after. So many bytes of files went by, and so many
/// were said from the first look on that found nothing new.
fn session(room: &mut Machine, host: &mut Machine) -> (usize, usize) {
    let weighs = |said: &ConfigSync| match said {
        ConfigSync::File { bytes, .. } => 1 + bytes.as_ref().map_or(0, Vec::len),
        ConfigSync::Part { bytes, .. } => 1 + bytes.len(),
        _ => 0,
    };
    let mut to_host = VecDeque::from([room.program.hello_on(1)]);
    let mut to_room = VecDeque::new();
    let (mut files, mut after) = (0, 0);
    for look in 0..6 {
        let mut said = 0;
        while !to_host.is_empty() || !to_room.is_empty() {
            said += 1;
            assert!(said < 2_000, "without end: {:?}", to_host.iter().chain(&to_room).map(|said| format!("{said:?}").chars().take(200).collect::<String>()).collect::<Vec<_>>());
            if let Some(message) = to_host.pop_front() {
                files += weighs(&message);
                to_room.extend(host.program.handle(message));
            }
            if let Some(message) = to_room.pop_front() {
                files += weighs(&message);
                to_host.extend(room.program.handle_on(1, message));
            }
        }
        if look > 2 {
            after += said;
        }
        to_host.extend(room.program.changed_on(1));
        to_room.extend(host.program.changed());
    }
    room.program.unlinked(1);
    host.program.session_left();
    (files, after)
}

/// Which builds the room and the host have, where one at the least has the release before.
const PAIRS: [(bool, bool); 3] = [(true, false), (false, true), (false, false)];

/// **A file that the release before cannot take stays where it is, whole, and is not asked for for ever**; what it can take, it takes. Once that machine is
/// updated it has them all.
#[test]
fn files_that_the_release_before_cannot_take_stay_and_arrive_with_the_update() {
    const ITS_LARGEST: usize = 4 << 20;
    for (n, (now_at_room, now_at_host)) in PAIRS.into_iter().enumerate() {
        let (mut room, mut host) = (machine(&format!("sizes-room-{n}"), now_at_room), machine(&format!("sizes-host-{n}"), now_at_host));
        let sizes = [10, PART as usize, PART as usize + 1, ITS_LARGEST, ITS_LARGEST + 1, 10 << 20];
        for (machine, of) in [(&room, "room"), (&host, "host")] {
            for size in sizes {
                write_at(&machine.dir, &format!("figures/{of}-{size}.glb"), &of[..1].repeat(size), now_ms() - 60_000);
            }
        }
        for _ in 0..3 {
            let (_, after) = session(&mut room, &mut host);
            assert_eq!(after, 0, "{n}: it is not quiet");
        }
        let sizes_of = |machine: &Machine, of: &str| machine.holds().iter().filter(|(path, text)| path.contains(of) && text.bytes().all(|b| b == of.as_bytes()[0])).map(|(_, text)| text.len()).collect::<std::collections::BTreeSet<_>>();
        let all = std::collections::BTreeSet::from(sizes);
        // What goes in pieces it cannot take, and what is too large by its rule it does not say.
        let arrives = |from_now: bool, to_now: bool| all.iter().copied().filter(|size| if from_now && !to_now { *size <= PART as usize } else { *size <= ITS_LARGEST }).collect::<std::collections::BTreeSet<_>>();
        assert_eq!((sizes_of(&room, "room"), sizes_of(&host, "host")), (all.clone(), all.clone()), "{n}: what was there is there");
        assert_eq!(sizes_of(&host, "room"), arrives(now_at_room, now_at_host), "{n}: from the room");
        assert_eq!(sizes_of(&room, "host"), arrives(now_at_host, now_at_room), "{n}: from the host");
        (room.has(true), host.has(true));
        session(&mut room, &mut host);
        assert!(room.holds() == host.holds() && room.holds().len() == 12, "{n}: updated, they have the same");
    }
}

/// **No name that one of the two cannot have, or takes for another's, costs a file or goes round for ever**.
#[test]
fn names_that_the_release_before_has_another_word_for_cost_nothing() {
    for (n, (now_at_room, now_at_host)) in PAIRS.into_iter().enumerate() {
        let (mut room, mut host) = (machine(&format!("names-room-{n}"), now_at_room), machine(&format!("names-host-{n}"), now_at_host));
        let longest = |of: &str| format!("{}.{of}", "n".repeat(254 - of.len()));
        // (A Mac's disk cannot hold the two at once. What becomes of them there: `world`.)
        let as_one = takes_for_one(&room.dir, "Mira", "mira");
        let can_be = |name: &&str| !as_one || *name != "pals/mira/pal.json";
        for (machine, of) in [(&room, "room"), (&host, "host")] {
            for name in ["pals/Mira/pal.json", "pals/mira/pal.json", "a\\b.json", ".hidden", "half.new", "half.tmp", "half~", "half.sync.part", "dot.", "new\nline", "co:lon", &longest(of)].into_iter().filter(can_be) {
                write_at(&machine.dir, &format!("{of}/{name}"), name, now_ms() - 60_000);
            }
        }
        let before = [room.holds(), host.holds()];
        for _ in 0..3 {
            let (_, after) = session(&mut room, &mut host);
            assert_eq!(after, 0, "{n}: it is not quiet");
        }
        for (machine, had) in [(&room, &before[0]), (&host, &before[1])] {
            let has = machine.holds();
            assert!(had.iter().all(|(path, text)| has.get(path) == Some(text)), "{n}: {:?} is gone", had.keys().filter(|path| !has.contains_key(*path)).collect::<Vec<_>>());
            for of in ["room", "host"] {
                for name in ["pals/Mira/pal.json", "pals/mira/pal.json", "dot.", "new\nline", "co:lon"].into_iter().filter(can_be) {
                    assert_eq!(has.get(&format!("{of}/{name}")).map(String::as_str), Some(name), "{n}");
                }
            }
        }
    }
}

/// **A machine that is updated knows what it knew, and one that is put back too**: what was deleted, of which the other machine still has a copy, stays deleted,
/// and can be had back out of the bin by either build, whichever put it there.
#[test]
fn what_was_deleted_is_known_after_an_update_and_after_the_way_back() {
    for first in [false, true] {
        let (mut one, mut host) = (machine(&format!("update-one-{first}"), first), machine(&format!("update-host-{first}"), true));
        (0..30).for_each(|n| write_at(&one.dir, &format!("chats/{n}.json"), &format!("chat {n}"), now_ms() - 60_000));
        session(&mut one, &mut host);
        assert_eq!(host.holds().len(), 30);
        let delete = |machine: &Machine, n: usize| std::fs::remove_file(machine.dir.join(format!("apps/chats/{n}.json"))).unwrap();
        // Here, with this build and the other; and there, so that this machine puts it into its bin.
        for (n, now) in [(0, first), (3, !first), (6, first), (9, !first)] {
            one.has(now);
            delete(&one, n);
            one.program.changed();
            delete(&host, n + 1);
            session(&mut one, &mut host);
            one.has(!now);
            // (While neither was there to see it.)
            delete(&one, n + 2);
            assert_eq!(session(&mut one, &mut host).1, 0);
            let holds = host.holds();
            assert!(holds == one.holds() && holds.len() == 30 - n - 3, "{first}, {n}: {:?}", holds.keys());
        }
        for (now, prefix, has) in [(first, "chats/1", 20), (!first, "chats/", 22)] {
            one.has(now);
            assert_eq!(one.program.restore(0, prefix), 2, "{first}: 1 and 10, then 4 and 7");
            session(&mut one, &mut host);
            assert!(one.holds() == host.holds() && host.holds().len() == has, "{first}: {:?}", host.holds().keys());
        }
    }
}
