//! **The world under the sync**: disks that are full, that cannot be written or read for a while, or whose machine loses its power in the middle
//! of anything.
//!
//! What a disk does is played by a library (`testdata/a-disk.c`) that is loaded into this same test program, started once more for each thing
//! that is done to the disk: that one fails, or is the last. Two ends are linked there, `b` with that disk.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use super::tests::{converse, end, names_in, open, text_of, tick, write_at, At, Dir};
use super::*;
use roster::{Entry, Roster};

/// What happens while the disk fails, and what both ends have after it.
struct Case {
    name: &'static str,
    /// Before it, with no link.
    before: fn(&Path),
    act: fn(&mut Two),
    /// What the person does once more, where it was not done.
    again: fn(&mut Two),
    after: &'static [(&'static str, Option<&'static str>)],
    /// And whatever else has to be so.
    also: fn(&Two),
}

struct Two {
    dir: PathBuf,
    a: Sync,
    b: Sync,
}

impl Two {
    fn open(dir: &Path) -> Two {
        let [a, b] = ["a", "b"].map(|end| Sync::open_with(dir.join(end).join("apps"), dir.join(end).join("local"), false));
        Two { dir: dir.to_path_buf(), a, b }
    }

    fn link(&mut self) {
        open(&mut At { sync: &mut self.a, link: Some(1), old: false }, &mut At { sync: &mut self.b, link: Some(1), old: false });
    }

    /// What changed, on the link that there is.
    fn tick(&mut self) -> usize {
        let (by_a, by_b) = tick(&mut At { sync: &mut self.a, link: Some(1), old: false }, &mut At { sync: &mut self.b, link: Some(1), old: false });
        by_a.bytes + by_b.bytes
    }

    fn roster(&self, end: &str) -> Roster {
        Roster::open(&self.dir.join(end).join("apps"), &self.dir.join(end).join("local"))
    }

    /// Both have what they are to have, and nothing else is left. (But where the disk may not be written at all from then on: what was written beside a
    /// file stays there, and is written over as that file comes again.)
    fn is(&self, case: &Case, when: &str) {
        (case.also)(self);
        for end in ["a", "b"] {
            let dir = self.dir.join(end);
            for (path, text) in case.after {
                let is = text_of(&dir, path);
                // (A large one by its length, and by what it begins and ends with.)
                let short = |text: &str| if text.len() < 50 { text.to_string() } else { format!("{} bytes, {}..{}", text.len(), &text[..9], &text[text.len() - 9..]) };
                let large = Some(large());
                let text = if *text == Some(LARGE) { large.as_deref() } else { *text };
                assert!(is.as_deref() == text, "{}, {when}: {end} has {:?} for {path}, and not {:?}", case.name, is.as_deref().map(short), text.map(short));
            }
            let mut beside = Vec::new();
            let mut folders = vec![dir.join("apps")];
            while let Some(folder) = folders.pop() {
                for name in names_in(&folder) {
                    let at = folder.join(&name);
                    if at.is_dir() {
                        folders.push(at);
                    } else if ignored(&name) {
                        beside.push(at);
                    }
                }
            }
            assert!(beside.is_empty() || std::env::var("A_DISK_ERROR").is_ok_and(|error| error == "30") || when.contains("\"30\""), "{}, {when}: left at {end}: {beside:?}", case.name);
        }
    }
}

/// Stands for [`large`].
const LARGE: &str = "(large)";

/// More than one message holds.
fn large() -> String {
    "0123456789".repeat(PART as usize / 10 + 77)
}

const CASES: [Case; 4] = [
    // `b` is started, finds what went while it was not there, and takes what is new elsewhere.
    Case {
        name: "takes",
        before: |dir| {
            let ago = now_ms() - 600_000;
            for path in ["ai.json", "changed.json", "gone.json", "chats/noticed.json", "chats/away.json", "chats/kept.json"] {
                write_at(&dir.join("a"), path, "first", ago);
            }
            let mut two = Two::open(dir);
            two.link();
            drop(two);
            // Of two that went at `b` nobody was told; of the one it knows itself, and has that in its record alone.
            std::fs::remove_file(dir.join("b/apps/chats/noticed.json")).unwrap();
            Two::open(dir).b.manifest();
            std::fs::remove_file(dir.join("b/apps/chats/away.json")).unwrap();
            write_at(&dir.join("a"), "changed.json", "second", ago + 1_000);
            write_at(&dir.join("a"), "pals/her/pal.json", "new", ago + 1_000);
            write_at(&dir.join("a"), "figure.glb", &large(), ago + 1_000);
            std::fs::remove_file(dir.join("a/apps/gone.json")).unwrap();
            Two::open(dir).a.manifest();
        },
        act: |two| two.link(),
        again: |_| (),
        after: &[
            ("ai.json", Some("first")),
            ("chats/kept.json", Some("first")),
            ("chats/noticed.json", None),
            ("chats/away.json", None),
            ("changed.json", Some("second")),
            ("pals/her/pal.json", Some("new")),
            ("figure.glb", Some(LARGE)),
            ("gone.json", None),
        ],
        also: |_| (),
    },
    // What was deleted elsewhere is had back at `b`.
    Case {
        name: "restores",
        before: |dir| {
            for path in ["ai.json", "chats/one.json", "chats/two.json"] {
                write_at(&dir.join("a"), path, "first", now_ms() - 600_000);
            }
            write_at(&dir.join("a"), "figure.glb", &large(), now_ms() - 600_000);
            Two::open(dir).link();
            for path in ["chats/one.json", "figure.glb"] {
                std::fs::remove_file(dir.join("a/apps").join(path)).unwrap();
            }
            Two::open(dir).link();
        },
        act: |two| {
            two.b.restore(0, "");
            two.link();
        },
        again: |two| {
            two.b.restore(0, "");
        },
        after: &[("ai.json", Some("first")), ("chats/one.json", Some("first")), ("chats/two.json", Some("first")), ("figure.glb", Some(LARGE))],
        also: |_| (),
    },
    // Something is deleted at `b`, with no link yet.
    Case {
        name: "notices",
        before: |dir| {
            for path in ["ai.json", "chats/one.json", "chats/two.json"] {
                write_at(&dir.join("a"), path, "first", now_ms() - 600_000);
            }
            Two::open(dir).link();
            std::fs::remove_file(dir.join("b/apps/chats/one.json")).unwrap();
        },
        act: |two| {
            two.b.manifest();
            two.link();
        },
        again: |_| (),
        after: &[("ai.json", Some("first")), ("chats/one.json", None), ("chats/two.json", Some("first"))],
        also: |_| (),
    },
    // A device is taken off the owner's list at `b`.
    Case {
        name: "forgets",
        before: |dir| {
            let roster = Roster::open(&dir.join("a/apps"), &dir.join("a/local"));
            roster.note(DECK, "deck", "", true);
            roster.note(LOST, "lost phone", "", true);
            write_at(&dir.join("a"), "ai.json", "first", now_ms() - 600_000);
            let mut two = Two::open(dir);
            two.link();
            assert_eq!(two.roster("b").all().len(), 2);
        },
        act: |two| {
            if two.roster("b").remove("lost phone").is_ok() {
                std::fs::write(two.dir.join("said"), "removed").unwrap();
            }
            two.link();
        },
        again: |two| {
            // (It is off the list already where only the saying so did not come.)
            let _ = two.roster("b").remove("lost phone");
            std::fs::write(two.dir.join("said"), "removed").unwrap();
            two.link();
            // Each machine reads its list when it changes.
            for end in ["a", "b", "a"] {
                two.roster(end).all();
                two.tick();
            }
        },
        after: &[("ai.json", Some("first"))],
        also: |two| {
            for end in ["a", "b"] {
                let all = two.roster(end).all();
                let removed = |fp: &str| all.iter().find(|entry| entry.fp == fp).map(Entry::removed);
                assert_eq!(removed(DECK), Some(false), "{end}: the other device is a member: {all:?}");
                assert!(removed(LOST).is_some(), "{end}: {all:?}");
                assert!(removed(LOST) == Some(true) || !two.dir.join("said").exists(), "{end}: it was said to be removed, and is a member still: {all:?}");
            }
        },
    },
];

const DECK: &str = "aa00000000000000000000000000000000000000000000000000000000000000";
const LOST: &str = "bb00000000000000000000000000000000000000000000000000000000000000";

/// Run by the others.
#[test]
#[ignore = "run by the others, with a disk of its own"]
fn at_that_disk() {
    let (Some(disk), Ok(name)) = (std::env::var_os("A_DISK"), std::env::var("A_CASE")) else { return };
    let case = CASES.iter().find(|case| case.name == name).unwrap();
    let disk = PathBuf::from(disk);
    let dir = disk.parent().unwrap();
    // SAFETY: no other thread of this program is at its environment now.
    unsafe { std::env::set_var("A_DISK_ON", "1") };
    let mut two = Two::open(dir);
    (case.act)(&mut two);
    if std::env::var_os("A_DISK_STAYS").is_none() {
        unsafe { std::env::remove_var("A_DISK_ON") };
    }
    // The disk is as ever again. What did not arrive does with the next change, at either end.
    (case.again)(&mut two);
    for end in ["a", "b"] {
        write_at(&dir.join(end), "again.json", end, now_ms());
        two.tick();
    }
    two.is(case, "with the next change");
    assert_eq!(two.tick(), 0, "{}: and then it is quiet", case.name);
}

/// Each case, and each of these kinds of disks in it, at a time: for that, `test` has what runs it at a step, and the folder that it is in after it.
fn with_such_disks(name: &str, disks: &[&[(&str, &str)]], test: impl Fn(&Case, &[(&str, &str)], &dyn Fn(usize) -> (Dir, Output)) + std::marker::Sync) {
    let place = Dir::fresh("spatiand-sync", name);
    std::fs::create_dir_all(&*place).unwrap();
    let library = place.join("a-disk.so");
    let made = Command::new("cc").args(["-shared", "-fPIC", "-o"]).arg(&library).arg(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/a-disk.c")).status();
    if !made.is_ok_and(|made| made.success()) {
        return eprintln!("(no C compiler here: not tried)");
    }
    std::thread::scope(|threads| {
        for case in &CASES {
            for (n, disk) in disks.iter().enumerate() {
                let (test, library) = (&test, &library);
                threads.spawn(move || {
                    test(case, disk, &|step| {
                        let dir = Dir::fresh("spatiand-sync", &format!("{name}-{}-{n}", case.name));
                        (case.before)(&dir);
                        let ran = Command::new(std::env::current_exe().unwrap())
                            .args(["--exact", "--ignored", "--nocapture", "--test-threads=1", "world::at_that_disk"])
                            .envs([("LD_PRELOAD", library.as_path()), ("A_DISK", &dir.join("b")), ("A_CASE", Path::new(case.name))])
                            .env("A_DISK_STEP", step.to_string())
                            .envs(disk.iter().copied())
                            .output()
                            .unwrap();
                        (dir, ran)
                    });
                });
            }
        }
    });
}

/// **A program that is killed in the middle of anything, or whose machine loses its power there, goes on where it was**: at each thing that it
/// does to its disk, one after the other, it is the last one. Started again and linked, both ends have what was done last, whole.
#[test]
fn killed_at_any_step_nothing_is_lost() {
    let all = ("A_DISK_KINDS", "owrudst");
    let power = ("A_DISK_POWER", "1");
    let ends: [&[(&str, &str)]; 5] = [&[all], &[all, ("A_DISK_HALF", "1")], &[all, power], &[all, power, ("A_DISK_NAMES", "apps")], &[all, power, ("A_DISK_NAMES", "local")]];
    with_such_disks("killed", &ends, |case, disk, run| {
        let mut step = 1;
        loop {
            let (dir, ran) = run(step);
            if ran.status.code() != Some(77) {
                assert!(ran.status.success(), "{}: {}", case.name, String::from_utf8_lossy(&ran.stderr));
                break;
            }
            let mut two = Two::open(&dir);
            converse(&mut two.a, &mut two.b);
            eprintln!("{}, killed at step {step} ({disk:?})", case.name);
            (case.also)(&two);
            (case.again)(&mut two);
            converse(&mut two.a, &mut two.b);
            two.is(case, &format!("killed at step {step} ({disk:?})"));
            let gone = two.b.in_bin().into_iter().find(|kept| kept.path == "gone.json").map(|kept| std::fs::read(two.b.bin.join(kept.name)).unwrap());
            assert!(case.name != "takes" || gone.as_deref() == Some(b"first"), "killed at step {step} ({disk:?}): no copy of what was deleted: {gone:?}");
            step += 1;
        }
        assert!(step > 5, "{}: it was not killed", case.name);
    });
}

/// **What a disk that is full, or is read-only for a while, or fails once, kept an end from is there with the next change**, and nothing else is lost
/// or taken for deleted: from each thing on that is done to it, or at that one alone.
#[test]
fn what_a_disk_did_not_do_is_done_with_the_next_change() {
    let (from_there, all) = (("A_DISK_STEPS", "9999"), "owrudst");
    let disks: [&[(&str, &str)]; 5] = [
        &[("A_DISK_ERROR", "28"), ("A_DISK_KINDS", "owd"), ("A_DISK_HALF", "1"), from_there],
        &[("A_DISK_ERROR", "122"), ("A_DISK_KINDS", "w"), ("A_DISK_HALF", "1"), ("A_DISK_STEPS", "3")],
        &[("A_DISK_ERROR", "30"), ("A_DISK_KINDS", "owrudt"), from_there],
        &[("A_DISK_ERROR", "5"), ("A_DISK_KINDS", all)],
        &[("A_DISK_ERROR", "5"), ("A_DISK_KINDS", "l")],
    ];
    with_such_disks("fails", &disks, |case, disk, run| {
        let mut step = 1;
        loop {
            let (dir, ran) = run(step);
            let said = String::from_utf8_lossy(&ran.stderr).into_owned();
            assert!(ran.status.success(), "{}, failing at {step} ({disk:?}): {said}", case.name);
            // And so it is after the next start.
            let mut two = Two::open(&dir);
            converse(&mut two.a, &mut two.b);
            two.is(case, &format!("after failing at {step} ({disk:?}), started again"));
            let steps: usize = said.rsplit_once(" things done").and_then(|(said, _)| said.rsplit('\n').next()?.parse().ok()).expect("how many there were");
            if steps < step {
                eprintln!("{}: {steps} steps, {disk:?}", case.name);
                break;
            }
            step += 1;
        }
    });
}

/// **A disk that has no way to say that something is on it has it all the same**: some of a network's and of FUSE's, and a Mac's on another computer, call it
/// an error to be asked. Nothing ever arrived there, and nothing that went was noted.
#[test]
fn a_disk_that_cannot_say_that_it_is_written_is_written() {
    let asked: [&[(&str, &str)]; 3] = ["22", "38", "95"].map(|error| -> &[(&str, &str)] { Box::leak(Box::new([("A_DISK_ERROR", error), ("A_DISK_KINDS", "s"), ("A_DISK_STEPS", "9999"), ("A_DISK_STAYS", "1")])) });
    with_such_disks("unsaid", &asked, |case, disk, run| {
        let (dir, ran) = run(1);
        assert!(ran.status.success(), "{} ({disk:?}): {}", case.name, String::from_utf8_lossy(&ran.stderr));
        let mut two = Two::open(&dir);
        converse(&mut two.a, &mut two.b);
        two.is(case, &format!("({disk:?}), started again"));
    });
}

/// **What was deleted here is noted as soon as the disk takes it again**, though nothing else changes: a file that came and went while nothing could
/// be noted is not given back after the next start.
#[test]
fn a_deletion_that_could_not_be_noted_is_noted_later() {
    let dir = Dir::fresh("spatiand-sync", "noted-later");
    write_at(&dir.join("a"), "ai.json", "{}", now_ms() - 600_000);
    let mut two = Two::open(&dir);
    two.link();
    let local = dir.join("b/local");
    let mode = |mode: u32| std::fs::set_permissions(&local, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    mode(0o500);
    if std::fs::write(local.join("probe"), b"").is_ok() {
        return eprintln!("(run as a user who writes where it may not: not tried)");
    }
    write_at(&dir.join("a"), "chats/one.json", "first", now_ms() - 60_000);
    two.tick();
    std::fs::remove_file(dir.join("b/apps/chats/one.json")).unwrap();
    assert!(two.b.manifest().iter().any(|f| f.deleted));
    mode(0o700);
    // A link looks, as ever, and then the program ends.
    two.b.manifest();
    drop(two);
    Two::open(&dir).link();
    for end in ["a", "b"] {
        assert_eq!(text_of(&dir.join(end), "chats/one.json"), None, "{end}: what was deleted is back");
    }
}

/// **What another program is writing beside a file is its own**: a host and a room of one machine, with one folder, each take what a third has new.
#[test]
fn two_programs_on_one_folder_do_not_write_into_each_others_files() {
    use std::io::Write;
    let (mut to, dir) = end("two-programs");
    for (path, text) in [("ai.json", "{}".to_string()), ("figure.glb", large())] {
        // The other program is halfway with this very file.
        let theirs = dir.join("apps").join(format!("{path}.sync.new"));
        let mut other = std::fs::File::create(&theirs).unwrap();
        other.try_lock().unwrap();
        other.write_all(b"half of it").unwrap();
        let dir_from = Dir::fresh("spatiand-sync", "two-programs-from");
        write_at(&dir_from, path, &text, now_ms() - 60_000);
        converse(&mut Sync::open_with(dir_from.join("apps"), dir_from.join("local"), false), &mut to);
        assert!(text_of(&dir, path).as_ref() == Some(&text), "{path}");
        assert_eq!(std::fs::read(&theirs).unwrap(), b"half of it", "{path}: what the other writes is written over, or gone");
        // That one is killed, and the next to come takes its place. (Another test that starts a program just then has the lock with it for a moment.)
        drop(other);
        let until = Instant::now() + Duration::from_secs(5);
        while Beside::of(&dir.join("apps").join(path)).unwrap().at != theirs {
            assert!(Instant::now() < until, "{path}: what was left is in the way");
        }
        assert!(!theirs.exists());
    }
}

/// **What one program noted to be deleted the other does not forget**: they keep one record, and each has what it saw itself. One was told of a file that never
/// was here, and saw one that came and went while the other did not look; and that one wrote last.
#[test]
fn what_one_program_noted_is_not_forgotten_by_the_other() {
    let (mut host, dir) = end("one-record");
    let mut room = Sync::open_with(dir.join("apps"), dir.join("local"), false);
    write_at(&dir, "ai.json", "{}", now_ms() - 600_000);
    (host.manifest(), room.manifest());
    host.handle(ConfigSync::File { path: "chats/elsewhere.json".into(), modified_ms: now_ms() - 60_000, bytes: None });
    write_at(&dir, "chats/short.json", "short", now_ms());
    host.manifest();
    std::fs::remove_file(dir.join("apps/chats/short.json")).unwrap();
    host.manifest();
    for (by_room, name) in [(true, "by-room.json"), (false, "by-host.json"), (true, "by-room-again.json")] {
        let sync = if by_room { &mut room } else { &mut host };
        sync.handle(ConfigSync::File { path: name.into(), modified_ms: now_ms() - 60_000, bytes: Some(b"{}".to_vec()) });
        sync.manifest();
    }
    drop((host, room));
    let now = Sync::open_with(dir.join("apps"), dir.join("local"), false).manifest();
    let deleted: Vec<&str> = now.iter().filter(|f| f.deleted).map(|f| f.path.as_str()).collect();
    assert_eq!(deleted, ["chats/elsewhere.json", "chats/short.json"]);
    assert_eq!(now.len(), 6, "{now:?}");
}

/// **A copy of what is deleted elsewhere is kept though the settings are on another disk than it is**: a link to a card, or a share.
#[test]
fn what_is_deleted_on_another_disk_is_kept_too() {
    use std::os::unix::fs::MetadataExt;
    let dir = Dir::fresh("spatiand-sync", "other-disk");
    std::fs::create_dir_all(&*dir).unwrap();
    let card = Dir(PathBuf::from(format!("/dev/shm/spatiand-sync-{}-other-disk", std::process::id())));
    if std::fs::create_dir_all(card.join("apps")).is_err() || std::fs::metadata(&*card).unwrap().dev() == std::fs::metadata(&*dir).unwrap().dev() {
        return eprintln!("(no second disk here: not tried)");
    }
    std::os::unix::fs::symlink(card.join("apps"), dir.join("apps")).unwrap();
    let mut sync = Sync::open_with(dir.join("apps"), dir.join("local"), false);
    write_at(&dir, "chats/one.json", "first", now_ms() - 60_000);
    sync.handle(ConfigSync::File { path: "chats/one.json".into(), modified_ms: now_ms(), bytes: None });
    assert_eq!((text_of(&dir, "chats/one.json"), sync.in_bin().len()), (None, 1));
    assert_eq!(sync.restore(0, ""), 1);
    assert_eq!(text_of(&dir, "chats/one.json").as_deref(), Some("first"));
}

/// **A file that comes is no more work where there are many than where there are few**: a new machine, and one that was away for a year, takes what there is
/// without a look at all of it for each, or all that is remembered written; and so is a deletion.
#[test]
fn what_comes_to_many_files_costs_no_look_at_all_of_them() {
    let many: usize = std::env::var("MANY").map_or(400, |many| many.parse().unwrap());
    let dir = Dir::fresh("spatiand-sync", "many");
    for n in 0..many {
        write_at(&dir.join("a"), &format!("chats/{n}.json"), &n.to_string(), now_ms() - 600_000);
    }
    let mut two = Two::open(&dir);
    let started = Instant::now();
    two.link();
    eprintln!("{many} files: {:?} to take, {} looks, {} saves", started.elapsed(), two.b.looks, two.b.saves);
    for n in 0..many {
        assert_eq!(text_of(&dir.join("b"), &format!("chats/{n}.json")), Some(n.to_string()));
    }
    assert!(two.b.looks < 10 && two.b.saves < 10, "{many} files that came: {} looks at all there is, and {} times all of it was noted", two.b.looks, two.b.saves);
}

/// **What is written twice in one moment is the second**, though the disk gives both one time -- it keeps whole seconds, or the ticks of its machine's clock --
/// and they are as long as each other: an entry of the vault is padded.
#[test]
fn what_is_written_twice_in_one_moment_is_the_second() {
    let dir = Dir::fresh("spatiand-sync", "one-moment");
    let mut two = Two::open(&dir);
    two.link();
    for (first, second) in [("one 1", "one 2"), ("two 2", "two 1")] {
        let at = now_ms();
        for text in [first, second] {
            write_at(&dir.join("b"), "vault/entry.json", text, at);
            two.tick();
            assert_eq!(text_of(&dir.join("a"), "vault/entry.json").as_deref(), Some(text));
        }
        assert_eq!(text_of(&dir.join("b"), "vault/entry.json").as_deref(), Some(second));
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Every file under this folder, by its path and what is in it: what a link leads to is not looked at.
pub(crate) fn all_in(folder: &Path) -> BTreeMap<String, String> {
    let (mut all, mut folders) = (BTreeMap::new(), vec![folder.to_path_buf()]);
    while let Some(within) = folders.pop() {
        for entry in std::fs::read_dir(within).into_iter().flatten().flatten() {
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file() {
                all.insert(entry.path().strip_prefix(folder).unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(entry.path()).unwrap());
            }
        }
    }
    all
}

/// **Nothing is written, deleted or read outside the settings' folder**, whatever path the other end names, and whatever links are in the folder: a file
/// that is asked for, that comes whole or in pieces, that is deleted, and that is had back.
#[test]
fn no_link_and_no_path_leads_out_of_the_folder() {
    let (mut sync, dir) = end("outside");
    let outside = dir.join("outside");
    std::fs::create_dir_all(outside.join("within")).unwrap();
    for name in ["there.json", "within/there.json"] {
        std::fs::write(outside.join(name), "theirs").unwrap();
    }
    let apps = dir.join("apps");
    write_at(&dir, "ai.json", "{}", now_ms() - 60_000);
    std::os::unix::fs::symlink(&outside, apps.join("out")).unwrap();
    std::os::unix::fs::symlink(outside.join("there.json"), apps.join("one.json")).unwrap();
    // What was deleted here as `out` was a folder like any other.
    std::fs::create_dir_all(&sync.bin).unwrap();
    std::fs::write(sync.bin.join(format!("{}~out%2Fback.json", now_ms())), "back").unwrap();
    let (theirs, settings) = (all_in(&outside), all_in(&apps));
    let absolute = outside.join("there.json").to_string_lossy().into_owned();
    let large = large().into_bytes();
    let paths = [
        "../outside/there.json", "a/../../outside/there.json", "./../outside/there.json", &absolute, "..", ".", "/", "", "a/..",
        "out/there.json", "out/new.json", "out/within/there.json", "out/new/new.json", "one.json", "out",
        // Nor is a file another than it is called, or one that nobody lists: it was taken for deleted at the next look, everywhere.
        "ai.json/", "a//b.json", "a/./b.json", "a.part", "a.new", "a/b.tmp/c.json", ".hidden/a.json", "a~",
    ];
    for path in paths {
        for ms in [1, now_ms() + 600_000] {
            let file = |deleted| ConfigFile { path: path.to_string(), modified_ms: ms, hash: 1, deleted };
            let hash = hash(&large);
            let said = [
                ConfigSync::File { path: path.to_string(), modified_ms: ms, bytes: Some(b"ours".to_vec()) },
                ConfigSync::Part { path: path.to_string(), modified_ms: ms, hash, total: large.len() as u64, offset: 0, bytes: large[..PART as usize].to_vec() },
                ConfigSync::Part { path: path.to_string(), modified_ms: ms, hash, total: large.len() as u64, offset: PART, bytes: large[PART as usize..].to_vec() },
                ConfigSync::File { path: path.to_string(), modified_ms: ms, bytes: None },
                ConfigSync::Changes { files: vec![file(true)] },
                ConfigSync::Changes { files: vec![file(false)] },
                ConfigSync::Want { paths: vec![path.to_string()] },
                ConfigSync::More { path: path.to_string(), modified_ms: ms, hash, offset: 0 },
            ];
            for what in said {
                let short = format!("{what:?}").chars().take(160).collect::<String>();
                let answer = sync.handle(what);
                assert!(answer.is_empty(), "{path}: {short} is answered {answer:?}");
                assert_eq!(all_in(&outside), theirs, "{path}: {short}");
                assert_eq!(all_in(&apps), settings, "{path}: {short}");
            }
        }
    }
    assert_eq!(sync.restore(0, ""), 0);
    assert_eq!(all_in(&outside), theirs, "had back");
    assert!(sync.manifest().iter().all(|f| f.path == "ai.json"), "{:?}", sync.manifest());
    // And what is listed here is not what a link leads to.
    assert!(sync.files_since(0, "out").is_empty());
}

/// **The settings' folder may itself be a link**, and the one that it is in: some keep all of theirs elsewhere. All comes and goes there as in any.
#[test]
fn a_settings_folder_that_is_a_link_is_one_like_any_other() {
    let dir = Dir::fresh("spatiand-sync", "linked");
    std::fs::create_dir_all(dir.join("elsewhere/apps")).unwrap();
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("config/spatiand")).unwrap();
    std::os::unix::fs::symlink(dir.join("elsewhere/apps"), dir.join("config/apps")).unwrap();
    for (n, apps) in ["config/spatiand/apps", "config/apps"].into_iter().enumerate() {
        let mut here = Sync::open_with(dir.join(apps), dir.join("config/spatiand/local"), false);
        let (mut other, dir_other) = end(&format!("linked-{n}"));
        write_at(&dir_other, &format!("theirs-{n}.json"), "theirs", now_ms() - 60_000);
        write_at(&dir.join("elsewhere"), &format!("ours/{n}.json"), "ours", now_ms() - 60_000);
        meet(&mut here, &mut other);
        assert!(all_in(&dir_other.join("apps")) == all_in(&dir.join("elsewhere/apps")) && all_in(&dir_other.join("apps")).len() == 2, "{apps}");
        std::fs::remove_file(dir_other.join(format!("apps/ours/{n}.json"))).unwrap();
        std::fs::remove_file(dir.join(format!("elsewhere/apps/theirs-{n}.json"))).unwrap();
        write_at(&dir_other, "kept.json", "kept", now_ms());
        meet(&mut here, &mut other);
        for dir in [dir_other.join("apps"), dir.join("elsewhere/apps")] {
            assert_eq!(all_in(&dir).into_keys().collect::<Vec<_>>(), ["kept.json"], "{apps}");
        }
        std::fs::remove_file(dir.join("elsewhere/apps/kept.json")).unwrap();
    }
}

/// Both ends linked, and then what changed said twice: what they say last.
fn meet(a: &mut Sync, b: &mut Sync) -> usize {
    let (mut a, mut b) = (At { sync: a, link: Some(1), old: false }, At { sync: b, link: Some(1), old: false });
    open(&mut a, &mut b);
    let last = (0..4).map(|_| tick(&mut a, &mut b)).last().unwrap();
    last.0.bytes + last.1.bytes
}

/// **A file where a folder was, and a folder where a file was, are so at the other end too**; and where each end has the one that it changed last, both keep it.
#[test]
fn a_file_in_a_folders_place_and_a_folder_in_a_files() {
    let (mut a, dir_a) = end("places-a");
    let (mut b, dir_b) = end("places-b");
    let (was, now) = (now_ms() - 600_000, now_ms() - 60_000);
    for path in ["notes/one.md", "notes/old/two.md", "list", "ai.json"] {
        write_at(&dir_a, path, path, was);
    }
    meet(&mut a, &mut b);
    std::fs::remove_dir_all(dir_a.join("apps/notes")).unwrap();
    write_at(&dir_a, "notes", "a file now", now);
    std::fs::remove_file(dir_a.join("apps/list")).unwrap();
    write_at(&dir_a, "list/one.md", "a folder now", now);
    assert_eq!(meet(&mut a, &mut b), 0, "and then it is quiet");
    let all = BTreeMap::from([("ai.json", "ai.json"), ("list/one.md", "a folder now"), ("notes", "a file now")].map(|(path, text)| (path.to_string(), text.to_string())));
    assert_eq!(all_in(&dir_a.join("apps")), all);
    assert_eq!(all_in(&dir_b.join("apps")), all);
    // Each has changed its own since they met.
    std::fs::remove_file(dir_a.join("apps/notes")).unwrap();
    write_at(&dir_a, "notes/three.md", "of a's folder", now_ms() - 1_000);
    write_at(&dir_b, "notes", "changed at b", now_ms() + 1_000);
    assert_eq!(meet(&mut a, &mut b), 0, "and then it is quiet");
    assert_eq!(text_of(&dir_a, "notes/three.md").as_deref(), Some("of a's folder"));
    assert_eq!(text_of(&dir_b, "notes").as_deref(), Some("changed at b"));
}

/// **A name as long as a disk takes one is a name like any other**: such a file comes, and a copy of it is kept when it is deleted elsewhere.
#[test]
fn a_file_with_the_longest_name_comes_and_goes_as_others_do() {
    let (mut a, dir_a) = end("long-a");
    let (mut b, dir_b) = end("long-b");
    let name = |length: usize| "é".repeat(length / 2) + &"x".repeat(length % 2);
    let long = [name(255), name(246), name(240), format!("{}/{}/{}.json", name(200), name(201), name(203)), format!("100%/{}~/a b.json", name(255).trim_end_matches('x')).replace('~', "")];
    for path in &long {
        write_at(&dir_a, path, path, now_ms() - 600_000);
    }
    write_at(&dir_a, "figure.glb", &super::world::large(), now_ms() - 600_000);
    write_at(&dir_a, "ai.json", "{}", now_ms() - 600_000);
    assert_eq!(meet(&mut a, &mut b), 0);
    for path in &long {
        assert!(text_of(&dir_b, path).as_ref() == Some(path), "{} bytes: it did not come", path.len());
    }
    for path in &long {
        std::fs::remove_file(dir_a.join("apps").join(path)).unwrap();
    }
    assert_eq!(meet(&mut a, &mut b), 0);
    assert_eq!(all_in(&dir_b.join("apps")).len(), 2, "they are gone at the other end");
    let mut kept: Vec<String> = b.in_bin().into_iter().map(|kept| kept.path).collect();
    kept.sort();
    let mut all = long.to_vec();
    all.sort();
    assert!(kept == all, "{} of {} are in the bin", kept.len(), all.len());
    assert_eq!(b.restore(0, ""), all.len());
    for path in &long {
        assert!(text_of(&dir_b, path).as_ref() == Some(path), "{} bytes: it was not had back", path.len());
    }
}

/// Whether the disk that `dir` is on takes these two names for one, as a Mac's does: two such files cannot both be there.
pub(crate) fn takes_for_one(dir: &Path, one: &str, other: &str) -> bool {
    let (probe, name) = (dir.join("as-one"), |path: &str| path.replace('/', "-"));
    std::fs::create_dir_all(&probe).unwrap();
    std::fs::write(probe.join(name(one)), "").unwrap();
    let as_one = probe.join(name(other)).exists();
    std::fs::remove_dir_all(&probe).unwrap();
    as_one
}

/// **Whatever a name has in it, it arrives by that name, or it stays where it is**: and nothing else goes for it.
#[test]
fn a_name_with_anything_in_it_arrives_or_stays() {
    use std::os::unix::ffi::OsStrExt;
    let (mut a, dir_a) = end("names-a");
    let (mut b, dir_b) = end("names-b");
    let odd = ["a\nb.json", "a:b.json", "a.json.", " a.json ", "\u{202e}a.json", "é.json", "e\u{301}.json", "a%2Fb~c.json", "con", "-rf", "a\"b'c$(d).json", "x/é.", "\u{1f600}"];
    // (A Mac's disk takes the two ways to write an é for one, and has no name that is not text.)
    let as_one = takes_for_one(&dir_a, "é", "e\u{301}");
    let odd: Vec<&str> = odd.into_iter().filter(|path| !as_one || *path != "e\u{301}.json").collect();
    for path in &odd {
        write_at(&dir_a, path, path, now_ms() - 600_000);
    }
    (0..30).for_each(|n| write_at(&dir_a, &format!("plain/{n}.json"), "{}", now_ms() - 600_000));
    // These are another file's names where somebody takes them for paths, and none at all.
    write_at(&dir_a, "one\\two.json", "one of both", now_ms() - 600_000);
    write_at(&dir_a, "one/two.json", "the other", now_ms() - 500_000);
    write_at(&dir_a, "alone\\two.json", "alone", now_ms() - 600_000);
    let no_text = std::fs::write(dir_a.join("apps").join(std::ffi::OsStr::from_bytes(b"\xff\xfe.json")), "no text").is_ok();
    assert!(no_text || cfg!(target_vendor = "apple"));
    let before: Vec<String> = a.manifest().into_iter().map(|f| f.path).collect();
    assert_eq!(a.manifest(), a.manifest());
    assert_eq!(meet(&mut a, &mut b), 0, "and then it is quiet");
    for path in &odd {
        assert_eq!(text_of(&dir_b, path).as_deref(), Some(*path), "{path:?}");
    }
    assert_eq!(text_of(&dir_b, "one/two.json").as_deref(), Some("the other"));
    assert_eq!(b.manifest().iter().map(|f| f.path.clone()).collect::<Vec<_>>(), before);
    assert!(b.manifest().iter().all(|f| !f.deleted) && all_in(&dir_a.join("apps")).len() == odd.len() + 33 + usize::from(no_text));
    // And deleted at the one, they are at the other, with a copy.
    odd.iter().for_each(|path| std::fs::remove_file(dir_b.join("apps").join(path)).unwrap());
    assert_eq!(meet(&mut a, &mut b), 0);
    let kept: BTreeSet<String> = a.in_bin().into_iter().map(|kept| kept.path).collect();
    assert_eq!(kept, odd.into_iter().map(String::from).collect());
}

/// **Two files that a Mac's disk takes for one are two at the others still**: the Mac has the one of them that it took first, and says nothing of the other.
#[test]
fn two_files_that_a_disk_takes_for_one_stay_two_elsewhere() {
    for (n, (one, other)) in [("Spati/pal.json", "spati/pal.json"), ("notes/Ideas.md", "notes/ideas.md")].into_iter().enumerate() {
        for first in [0, 1] {
            let (mut host, dir_host) = end(&format!("as-one-host-{n}-{first}"));
            let (mut mac, dir_mac) = end(&format!("as-one-mac-{n}-{first}"));
            let (mut deck, dir_deck) = end(&format!("as-one-deck-{n}-{first}"));
            if takes_for_one(&dir_host, one, other) {
                eprintln!("(this disk cannot be the others': only the Mac's end is tried, in the test after this one)");
                return;
            }
            mac.ignores_case = true;
            // One of them there first; or both new to it at once.
            write_at(&dir_host, "ai.json", "{}", now_ms() - 600_000);
            write_at(&dir_host, one, "one", now_ms() - 600_000);
            if first == 1 {
                meet(&mut host, &mut mac);
            }
            write_at(&dir_host, other, "the other", now_ms() - 300_000);
            for round in 0..3 {
                let (by_mac, by_deck) = (meet(&mut host, &mut mac), meet(&mut host, &mut deck));
                assert!(round == 0 || by_mac + by_deck == 0, "{one}, {first}: it is not quiet: {by_mac} and {by_deck} bytes");
                for dir in [&dir_host, &dir_deck] {
                    assert_eq!((text_of(dir, one).as_deref(), text_of(dir, other).as_deref()), (Some("one"), Some("the other")), "{one}, {first}, {round}");
                }
            }
            let at_mac = all_in(&dir_mac.join("apps"));
            assert!(at_mac.len() == 2 && [("one", one), ("the other", other)].iter().any(|(text, path)| at_mac.get(*path).is_some_and(|there| there == text)), "{at_mac:?}");
            // What is written at the Mac is what it has, and goes to that one alone.
            let its = at_mac.keys().find(|path| *path != "ai.json").unwrap();
            write_at(&dir_mac, its, "changed at the Mac", now_ms());
            meet(&mut host, &mut mac);
            let (now, still) = if its == one { ((one, "changed at the Mac"), (other, "the other")) } else { ((other, "changed at the Mac"), (one, "one")) };
            for (path, text) in [now, still] {
                assert_eq!(text_of(&dir_host, path).as_deref(), Some(text), "{one}, {first}: {path}");
            }
            // The one that it has is deleted elsewhere: it is there too, and the other has a place now.
            std::fs::remove_file(dir_host.join("apps").join(its)).unwrap();
            meet(&mut host, &mut mac);
            meet(&mut host, &mut mac);
            assert_eq!(text_of(&dir_host, still.0).as_deref(), Some(still.1), "{one}, {first}");
            assert_eq!(all_in(&dir_mac.join("apps")).get(still.0).map(String::as_str), Some(still.1), "{one}, {first}: {:?}", all_in(&dir_mac.join("apps")));
        }
    }
}

/// **And so it is on a disk that really is such a one**: the Mac's end alone, with what a host says to it, which has the two files. (On a disk that
/// tells the two apart one that does not is stood for, as above.)
#[test]
fn a_disk_that_takes_two_files_for_one_keeps_one_whole_and_says_nothing_of_the_other() {
    for (n, (one, other)) in [("Spati/pal.json", "spati/pal.json"), ("notes/Ideas.md", "notes/ideas.md"), ("chats/\u{e9}.json", "chats/e\u{301}.json")].into_iter().enumerate() {
        for first in [0, 1] {
            let (mut mac, dir) = end(&format!("one-of-two-{n}-{first}"));
            if !takes_for_one(&dir, one, other) {
                if !one.is_ascii() {
                    continue;
                }
                mac.ignores_case = true;
            }
            let of_host = |path: &str, text: &str, ago: u64, deleted: bool| {
                let hash = if deleted { 0 } else { hash(text.as_bytes()) };
                (ConfigFile { path: path.into(), modified_ms: now_ms() - ago, hash, deleted }, text.to_string())
            };
            // What a host that has these says, and is asked for. What the Mac says of its own files meanwhile.
            let says = |mac: &mut Sync, has: &[(ConfigFile, String)]| {
                let mut said: Vec<ConfigFile> = Vec::new();
                let mut to_mac = vec![ConfigSync::Manifest { files: has.iter().map(|(file, _)| file.clone()).collect(), reads_changes: true }];
                while let Some(message) = to_mac.pop() {
                    for answer in mac.handle_on(1, message) {
                        match answer {
                            ConfigSync::Want { paths } => to_mac.extend(paths.into_iter().map(|path| {
                                let (file, text) = has.iter().find(|(file, _)| file.path == path && !file.deleted).expect("asked for what the host does not have");
                                ConfigSync::File { path, modified_ms: file.modified_ms, bytes: Some(text.clone().into_bytes()) }
                            })),
                            ConfigSync::Manifest { files, .. } | ConfigSync::Changes { files } => said.extend(files),
                            ConfigSync::File { path, modified_ms, bytes } => {
                                said.push(ConfigFile { path, modified_ms, hash: bytes.as_deref().map_or(0, hash), deleted: bytes.is_none() });
                            }
                            other => panic!("{other:?}"),
                        }
                    }
                }
                said.extend(mac.manifest());
                said
            };
            let mut has = vec![of_host(one, "one", 600_000, false)];
            mac.hello_on(1);
            if first == 1 {
                says(&mut mac, &has);
            }
            has.push(of_host(other, "the other", 300_000, false));
            for round in 0..3 {
                let said = says(&mut mac, &has);
                let there = all_in(&dir.join("apps"));
                let (its, text) = there.iter().next().expect("it has neither");
                assert!(there.len() == 1 && has.iter().any(|(file, whole)| file.path == *its && whole == text), "{one}, {first}, {round}: {there:?}");
                assert!(said.iter().all(|file| file.path == *its && !file.deleted && file.hash == hash(text.as_bytes())), "{one}, {first}, {round}: {said:?}");
            }
            // The one that it has is deleted elsewhere: the other has a place now, and that is all that is said to be gone.
            let its = all_in(&dir.join("apps")).into_keys().next().unwrap();
            let still = has.iter().find(|(file, _)| file.path != its).unwrap().clone();
            let gone = of_host(&its, "", 0, true);
            has = vec![gone, still.clone()];
            let mut said = says(&mut mac, &has);
            said.extend(says(&mut mac, &has));
            assert_eq!(all_in(&dir.join("apps")), BTreeMap::from([(still.0.path.clone(), still.1)]), "{one}, {first}");
            assert!(said.iter().all(|file| file.deleted == (file.path == its)), "{one}, {first}: {said:?}");
        }
    }
}

/// **Of two changes in one millisecond one is what all have, and a file of 1970 yields to any other**: whichever end hears of the other first, and by
/// whichever way round. What was written at 1970, or before it, is changed and deleted as any other.
#[test]
fn of_two_changes_in_one_moment_all_have_the_same_and_a_time_of_1970_is_one() {
    let now = now_ms() - 60_000;
    let cases: [(&str, [(&str, u64); 2], Option<&str>); 6] = [
        ("one moment", [("of a", now), ("of c", now)], None),
        ("one moment, one empty", [("", now), ("of c", now)], Some("of c")),
        ("both of 1970", [("of a", 0), ("of c", 0)], None),
        ("one of 1970", [("of a", 0), ("of c", now)], Some("of c")),
        ("one empty of 1970", [("of a", 0), ("", 0)], Some("of a")),
        ("a year ahead", [("of a", now), ("of c", now + 365 * 86_400_000)], Some("of c")),
    ];
    for (n, (name, written, last)) in cases.into_iter().enumerate() {
        for first in [0, 1] {
            let mut ends = ["a", "b", "c"].map(|at| end(&format!("moment-{n}-{first}-{at}")));
            for (_, dir) in &ends {
                write_at(dir, "ai.json", "{}", now - 1_000);
            }
            for (at, (text, ms)) in [0, 2].into_iter().zip(written) {
                write_at(&ends[at].1, "vault/entry.json", text, ms);
            }
            let round = |ends: &mut [(Sync, Dir); 3]| {
                let [(a, _), (b, _), (c, _)] = ends;
                if first == 0 { meet(a, b) + meet(c, b) + meet(a, c) } else { meet(c, b) + meet(a, c) + meet(a, b) }
            };
            round(&mut ends);
            assert_eq!(round(&mut ends), 0, "{name}, {first}: it is not quiet");
            let have = |ends: &[(Sync, Dir); 3]| ends.each_ref().map(|(_, dir)| text_of(dir, "vault/entry.json"));
            let has = have(&ends);
            assert!(has[0] == has[1] && has[1] == has[2], "{name}, {first}: {has:?}");
            assert!(last.map_or(has[0].as_deref().is_some_and(|text| text.starts_with("of")), |last| has[0].as_deref() == Some(last)), "{name}, {first}: {has:?}");
            // And then it is changed, and deleted.
            write_at(&ends[1].1, "vault/entry.json", "changed", now_ms());
            round(&mut ends);
            assert_eq!(have(&ends), [(); 3].map(|_| Some("changed".to_string())), "{name}, {first}");
            std::fs::remove_file(ends[first].1.join("apps/vault/entry.json")).unwrap();
            round(&mut ends);
            assert_eq!(have(&ends), [None, None, None], "{name}, {first}");
        }
    }
}

/// These two are linked for a while: in step, and then the link ends.
fn meet_once(ends: &mut [(Sync, Dir)], one: usize, other: usize) -> usize {
    let [(a, _), (b, _)] = ends.get_disjoint_mut([one, other]).unwrap();
    let last = meet(a, b);
    a.unlinked(1);
    b.unlinked(1);
    last
}

/// **A vault that was changed on three machines, none of which saw another, is one once they have met, with what was last done to each of its entries**: in
/// whichever order they meet, two at a time or all at once; and with the programs started in between.
#[test]
fn a_vault_changed_on_three_machines_is_one_in_whichever_order_they_meet() {
    let pairs = [(0, 1), (1, 2), (0, 2)];
    let orders: Vec<[(usize, usize); 3]> = (0..3).flat_map(|first| [1, 2].map(|step| [pairs[first], pairs[(first + step) % 3], pairs[(first + 2 * step) % 3]])).collect();
    for (n, order) in orders.iter().enumerate() {
        for (looked, started) in [(true, false), (false, true)] {
            let mut ends: Vec<(Sync, Dir)> = (0..3).map(|at| end(&format!("vault-{n}-{looked}-{at}"))).collect();
            let entry = |id: &str| format!("vault/{id}.json");
            let ago = now_ms() - 86_400_000;
            let mut all = BTreeMap::new();
            for id in 0..40 {
                all.insert(entry(&id.to_string()), format!("first {id}"));
                write_at(&ends[0].1, &entry(&id.to_string()), &format!("first {id}"), ago);
            }
            (meet_once(&mut ends, 0, 1), meet_once(&mut ends, 1, 2), meet_once(&mut ends, 0, 2));
            // Each has its own, and some that others changed as well: who did last is another each time.
            for (at, (_, dir)) in ends.iter().enumerate() {
                let mut write = |id: String, later: u64, last: bool| {
                    let text = format!("of {at}: {id}");
                    write_at(dir, &entry(&id), &text, ago + 1_000 * later);
                    if last {
                        all.insert(entry(&id), text);
                    }
                };
                (0..4).for_each(|own| write((at * 4 + own).to_string(), 1, true));
                write(format!("new-{at}"), 1, true);
                (30..33).for_each(|id| write(id.to_string(), 2 + ((at + id) % 3) as u64, (at + id) % 3 == 2));
                (0..2).for_each(|own| {
                    std::fs::remove_file(dir.join("apps").join(entry(&(20 + at * 2 + own).to_string()))).unwrap();
                });
            }
            (20..26).for_each(|id| drop(all.remove(&entry(&id.to_string()))));
            // One that is deleted at the one and then changed at another, and the other way round.
            std::fs::remove_file(ends[n % 3].1.join("apps/vault/35.json")).unwrap();
            if looked {
                ends.iter_mut().for_each(|(sync, _)| drop(sync.manifest()));
            }
            std::thread::sleep(Duration::from_millis(15));
            write_at(&ends[(n + 1) % 3].1, "vault/35.json", "changed after", now_ms());
            write_at(&ends[(n + 1) % 3].1, "vault/36.json", "changed before", now_ms());
            all.insert(entry("35"), "changed after".into());
            std::thread::sleep(Duration::from_millis(15));
            std::fs::remove_file(ends[(n + 2) % 3].1.join("apps/vault/36.json")).unwrap();
            all.remove(&entry("36"));
            if started {
                for (sync, dir) in &mut ends {
                    *sync = Sync::open_with(dir.join("apps"), dir.join("local"), false);
                }
            }
            for round in 0..3 {
                let said: usize = order.iter().map(|(one, other)| meet_once(&mut ends, *one, *other)).sum();
                assert!(round < 2 || said == 0, "{order:?}, {looked}: {said} bytes are said still");
            }
            for (at, (_, dir)) in ends.iter().enumerate() {
                assert_eq!(all_in(&dir.join("apps")), all, "{order:?}, {looked}: at {at}");
            }
        }
    }
}

/// **A machine that comes back after a year takes what was done meanwhile, and brings what it did itself**: nothing that was deleted comes back with it, and
/// nothing of the others' goes, though most of what it has is gone there.
#[test]
fn a_machine_that_comes_back_after_a_year_takes_and_brings_what_is_newer() {
    const DAY: u64 = 86_400_000;
    let ago = |days: u64| now_ms() - days * DAY;
    let (mut host, dir) = end("year-host");
    let (mut away, dir_away) = end("year-away");
    (0..300).for_each(|n| write_at(&dir, &format!("chats/{n}.json"), "first", ago(400)));
    meet(&mut host, &mut away);
    away.unlinked(1);
    drop(away);
    // There: two hundred are deleted, the first one a year ago; fifty are changed, and a hundred are new.
    (0..200).for_each(|n| std::fs::remove_file(dir.join(format!("apps/chats/{n}.json"))).unwrap());
    host.manifest();
    for n in 0..200 {
        host.state.deleted.insert(format!("chats/{n}.json"), ago(365 - n));
    }
    (200..250).for_each(|n| write_at(&dir, &format!("chats/{n}.json"), "later", ago(100)));
    (300..400).for_each(|n| write_at(&dir, &format!("chats/{n}.json"), "new", ago(50)));
    // Here, with no program: one that is deleted there since, one that is changed there since, one that nobody else changed, one that was deleted there before, and a new one.
    for (n, days) in [(150, 300), (201, 300), (290, 300), (10, 20), (500, 300)] {
        write_at(&dir_away, &format!("chats/{n}.json"), "its own", ago(days));
    }
    let mut away = Sync::open_with(dir_away.join("apps"), dir_away.join("local"), false);
    assert_eq!(meet(&mut host, &mut away), 0);
    let mut all: BTreeMap<String, String> = (200..400).map(|n| (format!("chats/{n}.json"), if n < 250 { "later" } else if n < 300 { "first" } else { "new" }.to_string())).collect();
    [290, 10, 500].into_iter().for_each(|n| drop(all.insert(format!("chats/{n}.json"), "its own".into())));
    assert_eq!(all_in(&dir.join("apps")), all);
    assert_eq!(all_in(&dir_away.join("apps")), all);
    assert_eq!(away.in_bin().len(), 199, "and what was deleted there has a copy here");
}

/// **A new machine, and one that has lost its settings, takes what the others have, and empties nobody**: with nothing at all, with the record of what it
/// had and none of it, with the folder gone, with a few of its files or none back; and nothing is taken for deleted by it at the next start either.
#[test]
fn a_new_or_emptied_machine_empties_no_other() {
    for (n, lost) in ["new", "the files", "the folder", "all but the record", "most of it", "the files, and its programs made a few anew"].into_iter().enumerate() {
        let (mut host, dir) = end(&format!("emptied-host-{n}"));
        let (mut one, dir_one) = end(&format!("emptied-{n}"));
        for path in ["ai.json", "spatireel.json", "assistant/pals/her/pal.json", "assistant/pals/her/memory.md", "vault/a.json", "vault/b.json", "vault/c.json", "chats/one.json", "chats/two.json", "storage/remotes.conf"] {
            write_at(&dir, path, path, now_ms() - 600_000);
        }
        let all = all_in(&dir.join("apps"));
        if lost != "new" {
            meet(&mut host, &mut one);
        }
        drop(one);
        let apps = dir_one.join("apps");
        match lost {
            "the folder" => std::fs::remove_dir_all(&apps).unwrap(),
            "all but the record" => (std::fs::remove_dir_all(&apps).unwrap(), std::fs::remove_dir_all(dir_one.join("local/sync-bin")).unwrap_or_default()).0,
            "most of it" => all.keys().skip(1).for_each(|path| std::fs::remove_file(apps.join(path)).unwrap()),
            _ => all.keys().filter(|path| apps.join(path).exists()).for_each(|path| std::fs::remove_file(apps.join(path)).unwrap()),
        }
        if lost.ends_with("anew") {
            // (The list of devices is made anew by every program that starts.)
            Roster::open(&apps, &dir_one.join("local")).note(DECK, "deck", "", true);
        }
        for _ in 0..3 {
            let mut one = Sync::open_with(apps.clone(), dir_one.join("local"), false);
            one.manifest();
            assert_eq!(meet(&mut host, &mut one), 0, "{lost}");
            for dir in [&dir, &dir_one] {
                let mut there = all_in(&dir.join("apps"));
                there.retain(|path, _| !path.starts_with("roster/"));
                assert_eq!(there, all, "{lost}");
            }
            one.unlinked(1);
        }
    }
}

/// **A file of two gigabytes is neither read nor sent nor taken for deleted**, and another end's copy of before it grew does not take its place.
#[test]
fn a_file_of_two_gigabytes_stays_where_it_is() {
    let (mut a, dir_a) = end("huge-a");
    let (mut b, dir_b) = end("huge-b");
    for path in ["figure.glb", "ai.json"] {
        write_at(&dir_a, path, "small", now_ms() - 600_000);
    }
    meet(&mut a, &mut b);
    let huge = || std::fs::File::options().write(true).open(dir_a.join("apps/figure.glb")).unwrap().set_len(2 << 30).unwrap();
    huge();
    let started = Instant::now();
    for _ in 0..3 {
        assert_eq!(meet(&mut a, &mut b), 0);
    }
    assert!(started.elapsed() < Duration::from_secs(2), "it was read: {:?}", started.elapsed());
    assert_eq!(std::fs::metadata(dir_a.join("apps/figure.glb")).unwrap().len(), 2 << 30);
    assert_eq!(text_of(&dir_b, "figure.glb").as_deref(), Some("small"));
    assert!(b.manifest().iter().all(|f| !f.deleted));
    // Changed elsewhere since, by somebody who has the small one.
    write_at(&dir_b, "figure.glb", "changed", now_ms() - 1_000);
    huge();
    meet(&mut a, &mut b);
    assert_eq!(std::fs::metadata(dir_a.join("apps/figure.glb")).unwrap().len(), 2 << 30);
}
