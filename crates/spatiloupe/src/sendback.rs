//! A remote's PDF goes back to its remote when SpatiMesh's viewer saves it.
//!
//! SpatiMesh is given only this machine's files: a remote's PDF is copied into SpatiLoupe's cache
//! first (`place::fetched`), and the viewer's Save writes over the file it was given -- the copy.
//! The copies opened are kept account of here, and one that has changed, and stayed as it is for
//! a moment (a save is one rename, but a writer may write in place), is sent to its remote whole.
//!
//! **Looked at when something happens, not by the clock.** A copy is looked at when its folder
//! says something in it changed (the program's watcher), when the viewer says it saved, and once
//! more a moment after either ([`SETTLE`]) to see that it has stopped changing: one look that
//! was asked for, not a look every second for as long as SpatiLoupe runs. A send that failed is
//! tried again a while later ([`RETRY`]), each failure asking for the one next try.
//!
//! **A change is not lost.** A copy found changed is marked in its folder (`place::mark_unsent`)
//! until it is on its remote: so marked it is never swept from the cache, is shown again with its
//! changes rather than fetched over, is sent before SpatiLoupe goes, and -- if that failed, or
//! SpatiLoupe was killed -- by the next SpatiLoupe to start (`place::unsent_left`).
//!
//! **Nothing on the remote is written over unseen.** A send asks the remote what its file is now,
//! and writes over it only if it is still what the copy was fetched from, or last sent as
//! ([`place::Was`]). One changed there meanwhile -- by another machine, or another program -- is
//! left as it is, and the copy is written beside it as "<stem> (edited).pdf", which is then the
//! file the copy is saved to.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::place::{self, Was};

/// A file's size and time: whether it changed since.
pub type Stamp = (u64, SystemTime);

/// How long after a send failed it is tried again.
pub const RETRY: Duration = Duration::from_secs(60);

/// How long after a copy was found changed it is looked at again: the same then, it is sent.
pub const SETTLE: Duration = Duration::from_secs(1);

/// The size and time of the file at `path`, if it is one.
pub fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    Some((meta.len(), meta.modified().ok()?))
}

/// A copy to be sent: where it is, the remote's file it is a copy of, the stamp it had when
/// it was found changed -- the one to be recorded as sent -- and what the remote's file was when
/// the copy was fetched or last sent, if that is known.
#[derive(Debug, Clone, PartialEq)]
pub struct Due {
    pub copy: PathBuf,
    pub remote: PathBuf,
    pub stamp: Stamp,
    pub was: Option<Was>,
}

#[derive(Debug)]
struct Copy {
    copy: PathBuf,
    remote: PathBuf,
    /// The remote's file as the copy was fetched, or last sent.
    was: Option<Was>,
    /// As it was fetched, or last sent; `None`, never known to be as its remote's is.
    sent: Option<Stamp>,
    /// As it was at the last look, when that differed from `sent`.
    seen: Option<Stamp>,
    /// When it is to be looked at next without anything having happened: a moment after it was
    /// found changed, or a while after a send failed. Asked for each time, never repeating.
    check: Option<Instant>,
    sending: bool,
    /// Whether its folder is marked as holding changes not sent.
    marked: bool,
}

impl Copy {
    fn mark(&mut self) {
        if !self.marked {
            self.marked = true;
            place::mark_unsent(&self.copy, &self.remote);
        }
    }

    fn unmark(&mut self) {
        if std::mem::take(&mut self.marked) {
            place::unmark_unsent(&self.copy);
        }
    }

    /// Looked at, and what follows: found as sent, nothing; found changed, looked at again in a
    /// moment; found as it was at the look before and `settled` (that look was a while ago, not
    /// this same happening), it is to be sent -- `true`.
    fn look(&mut self, now: Instant, current: Option<Stamp>, settled: bool) -> bool {
        let Some(current) = current else {
            // Gone (swept from the cache, or taken away): nothing to send.
            self.seen = None;
            self.check = None;
            return false;
        };
        if Some(current) == self.sent {
            self.seen = None;
            self.check = None;
            self.unmark();
            return false;
        }
        if self.seen == Some(current) {
            return settled;
        }
        self.seen = Some(current);
        self.check = Some(now + SETTLE);
        self.mark();
        false
    }
}

/// What a send did.
#[derive(Debug, Clone, PartialEq)]
pub enum Sent {
    /// The copy is on the remote as it was found, over the file it came from: what that is now.
    Replaced(Option<Was>),
    /// The remote's file was no longer the one the copy came from: left as it is, and the copy
    /// written beside it under this name -- what that is now.
    Beside(PathBuf, Option<Was>),
    /// The copy had changed again since it was found: nothing sent, found again at the next look.
    Changed,
}

/// When a copy is next sent: see [`Copies::pending`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pending {
    Now,
    At(Instant),
}

/// The remotes' copies opened since SpatiLoupe started, and those an earlier one left unsent.
#[derive(Debug, Default)]
pub struct Copies {
    list: Vec<Copy>,
}

impl Copies {
    /// A copy shown, `current` as it is ([`stamp`]): sent back once it changes. `was` is the
    /// remote's file as it was fetched. `unsent`, it holds changes from before that its remote
    /// has not got: looked at at once (`now`) and sent. One already kept account of is left as it
    /// is -- a change not yet sent stays one.
    pub fn watch(&mut self, copy: PathBuf, remote: PathBuf, was: Option<Was>, current: Option<Stamp>, unsent: bool, now: Instant) {
        if self.list.iter().any(|c| c.copy == copy) {
            return;
        }
        let sent = if unsent { None } else { current };
        self.list.push(Copy { copy, remote, was, sent, seen: None, check: unsent.then_some(now), sending: false, marked: unsent });
    }

    /// Something happened to the copies -- a folder of one changed, or the viewer said it saved:
    /// each is looked at (`look` gives a file's stamp), and one found changed is marked unsent
    /// and looked at again in a moment ([`Copies::next_check`]).
    pub fn changed(&mut self, now: Instant, look: impl Fn(&Path) -> Option<Stamp>) {
        for c in self.list.iter_mut().filter(|c| !c.sending) {
            c.look(now, look(&c.copy), false);
        }
    }

    /// When a copy is next to be looked at, nothing having happened: what the program's loop is
    /// to wake for. `None` while no copy has changed -- which is nearly always.
    pub fn next_check(&self) -> Option<Instant> {
        self.list.iter().filter(|c| !c.sending).filter_map(|c| c.check).min()
    }

    /// The copies to be sent now, each marked as being sent: those whose moment has come
    /// ([`Copies::next_check`]) and that are as they were when last looked at. Costs nothing,
    /// and looks at no file, while no copy's moment has come.
    pub fn due(&mut self, now: Instant, look: impl Fn(&Path) -> Option<Stamp>) -> Vec<Due> {
        let mut due = Vec::new();
        for c in self.list.iter_mut().filter(|c| !c.sending && c.check.is_some_and(|at| at <= now)) {
            c.check = None;
            let current = look(&c.copy);
            if c.look(now, current, true) {
                c.sending = true;
                due.push(Due { copy: c.copy.clone(), remote: c.remote.clone(), stamp: current.expect("looked at"), was: c.was.clone() });
            }
        }
        due
    }

    /// A send finished: the stamp it sent is the copy's sent one, its mark is taken away, and
    /// what the remote's file now is is kept (and written down beside the copy) for the next
    /// send; or it failed, and is tried again after [`RETRY`]. Either way the copy is looked at
    /// once more: what happened to it while it was being sent was not looked at then.
    pub fn finished(&mut self, copy: &Path, stamp: Stamp, result: &Result<Sent, String>, now: Instant) {
        let Some(c) = self.list.iter_mut().find(|c| c.copy == copy) else { return };
        c.sending = false;
        match result {
            Ok(Sent::Replaced(was)) | Ok(Sent::Beside(_, was)) => {
                if let Ok(Sent::Beside(beside, _)) = result {
                    c.remote = beside.clone();
                }
                c.sent = Some(stamp);
                c.was = was.clone();
                c.seen = None;
                c.check = Some(now);
                place::note_fetched(&c.copy, was.as_ref());
                c.unmark();
            }
            Ok(Sent::Changed) => {
                c.seen = None;
                c.check = Some(now);
            }
            Err(_) => {
                c.seen = Some(stamp);
                c.check = Some(now + RETRY);
            }
        }
    }

    /// When a copy's changes go to its remote next, as far as is known: now -- being sent, or
    /// due -- or at a moment to come (a retry after a send failed), or `None` with nothing
    /// pending. What the wearer is told when a copy is shown with changes not sent.
    pub fn pending(&self, copy: &Path, now: Instant) -> Option<Pending> {
        let c = self.list.iter().find(|c| c.copy == copy)?;
        match c.check {
            _ if c.sending => Some(Pending::Now),
            Some(at) if at <= now => Some(Pending::Now),
            Some(at) => Some(Pending::At(at)),
            None => None,
        }
    }

    /// Whether any copy is being sent now.
    pub fn sending(&self) -> bool {
        self.list.iter().any(|c| c.sending)
    }

    /// The copies changed and not sent, nor being sent, failed ones included: what is to be sent
    /// before SpatiLoupe goes. Marked as being sent, and as unsent in their folders.
    pub fn unsent(&mut self, look: impl Fn(&Path) -> Option<Stamp>) -> Vec<Due> {
        let mut due = Vec::new();
        for c in self.list.iter_mut().filter(|c| !c.sending) {
            if let Some(current) = look(&c.copy).filter(|s| Some(*s) != c.sent) {
                c.mark();
                c.sending = true;
                due.push(Due { copy: c.copy.clone(), remote: c.remote.clone(), stamp: current, was: c.was.clone() });
            }
        }
        due
    }

    /// The copies that are not as their remotes' files are, as far as is known: what SpatiLoupe
    /// leaves behind unsent if it goes now. Each with the remote's file it is for.
    pub fn left(&self, look: impl Fn(&Path) -> Option<Stamp>) -> Vec<(PathBuf, PathBuf)> {
        self.list.iter().filter(|c| look(&c.copy).is_some_and(|s| Some(s) != c.sent)).map(|c| (c.copy.clone(), c.remote.clone())).collect()
    }

    /// The folders of the copies kept account of: open, it may be, and not to be swept away.
    pub fn folders(&self) -> Vec<PathBuf> {
        self.list.iter().filter_map(|c| c.copy.parent().map(Path::to_path_buf)).collect()
    }
}

/// Send one: the copy read whole -- if it is still as it was found, else nothing is sent and it
/// is found changed again at the next look -- and written over the remote's file, if that is
/// still the file the copy was fetched from or last sent as (or is gone: there is nothing then
/// to write over). A remote's file that is another now, or one of which it is not known what it
/// was, is left as it is and the copy written beside it.
pub fn send(due: &Due) -> Result<Sent, String> {
    let bytes = std::fs::read(&due.copy).map_err(|e| e.to_string())?;
    if stamp(&due.copy) != Some(due.stamp) || bytes.len() as u64 != due.stamp.0 {
        return Ok(Sent::Changed);
    }
    let there = place::stamp_of(&due.remote)?;
    if there.is_none() || there == due.was {
        place::replace(&due.remote, &bytes)?;
        return Ok(Sent::Replaced(place::stamp_of(&due.remote).ok().flatten()));
    }
    let folder = place::parent(&due.remote).ok_or("it has no folder to be saved beside in")?;
    // The first name of its kind that nothing has: "(edited)", "(edited 2)" and on. (Asked one
    // at a time: nearly always the first is free.)
    let mut taken = Vec::new();
    loop {
        let name = crate::save::copy_name(&place::name(&due.remote), None, |n| taken.iter().any(|t| t == n));
        let beside = place::join(&folder, &name);
        if taken.len() < 100 && place::exists(&beside) {
            taken.push(name);
            continue;
        }
        place::write_new(&beside, &bytes)?;
        let was = place::stamp_of(&beside).ok().flatten();
        return Ok(Sent::Beside(beside, was));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + secs)
    }

    /// Files' stamps, and how often they were looked at.
    struct Disk(RefCell<HashMap<PathBuf, Stamp>>, Cell<usize>);

    impl Disk {
        fn new() -> Disk {
            Disk(RefCell::new(HashMap::new()), Cell::new(0))
        }
        fn set(&self, path: &str, size: u64, time: u64) {
            self.0.borrow_mut().insert(PathBuf::from(path), (size, at(time)));
        }
        fn look(&self) -> impl Fn(&Path) -> Option<Stamp> + '_ {
            |p| {
                self.1.set(self.1.get() + 1);
                self.0.borrow().get(p).copied()
            }
        }
        fn looks(&self) -> usize {
            self.1.replace(0)
        }
    }

    fn was(size: u64) -> Option<Was> {
        Some((size, "2026-12-09T10:00:00Z".to_string()))
    }

    /// One copy, as fetched, kept account of from `t`.
    fn one(disk: &Disk, t: Instant) -> Copies {
        disk.set("/c/a.pdf", 100, 0);
        let mut copies = Copies::default();
        copies.watch("/c/a.pdf".into(), "Drive:Docs/a.pdf".into(), was(100), Some((100, at(0))), false, t);
        copies
    }

    #[test]
    fn a_copy_is_looked_at_when_something_happens_and_never_by_the_clock() {
        let disk = Disk::new();
        let t = Instant::now();
        let mut copies = one(&disk, t);
        // Nothing happened: no moment to wake for, and an hour of turns round the loop looks at
        // no file.
        assert_eq!(copies.next_check(), None);
        for second in 0..3600 {
            assert!(copies.due(t + Duration::from_secs(second), disk.look()).is_empty());
        }
        assert_eq!(disk.looks(), 0);
        // Its folder says something happened, and nothing of the copy has changed (its `.used`
        // was written): one look, and no moment asked for.
        copies.changed(t, disk.look());
        assert_eq!((disk.looks(), copies.next_check()), (1, None));
    }

    #[test]
    fn a_copy_is_sent_once_it_has_changed_and_is_the_same_a_moment_later() {
        let disk = Disk::new();
        let t = Instant::now();
        let mut copies = one(&disk, t);
        disk.set("/c/a.pdf", 120, 5);
        copies.changed(t, disk.look());
        // Found changed: looked at again in a moment, once, and not before.
        assert_eq!(copies.next_check(), Some(t + SETTLE));
        assert!(copies.due(t + SETTLE / 2, disk.look()).is_empty(), "not yet");
        assert_eq!(disk.looks(), 1, "the look at the change, and none while waiting");
        let due = copies.due(t + SETTLE, disk.look());
        assert_eq!(due, [Due { copy: "/c/a.pdf".into(), remote: "Drive:Docs/a.pdf".into(), stamp: (120, at(5)), was: was(100) }]);
        assert!(copies.sending());
        assert_eq!(copies.next_check(), None, "being sent");
        copies.finished("/c/a.pdf".as_ref(), (120, at(5)), &Ok(Sent::Replaced(was(120))), t + SETTLE);
        assert!(!copies.sending());
        // One look after the send, for what happened meanwhile: nothing, and then no more.
        assert_eq!(copies.next_check(), Some(t + SETTLE));
        disk.looks();
        assert!(copies.due(t + SETTLE, disk.look()).is_empty(), "sent as it is");
        assert_eq!((disk.looks(), copies.next_check()), (1, None));
        // The next save is sent against what the remote's file became.
        disk.set("/c/a.pdf", 130, 9);
        copies.changed(t + SETTLE * 5, disk.look());
        assert_eq!(copies.due(t + SETTLE * 6, disk.look())[0].was, was(120));
    }

    #[test]
    fn a_copy_still_being_written_waits_until_it_is_the_same_at_two_looks() {
        let disk = Disk::new();
        let mut t = Instant::now();
        let mut copies = one(&disk, t);
        // Written in place, its folder saying so each time and the moment coming in between.
        for (size, time) in [(10, 1), (50, 2), (90, 3)] {
            disk.set("/c/a.pdf", size, time);
            copies.changed(t, disk.look());
            t += SETTLE;
            disk.set("/c/a.pdf", size + 5, time);
            assert!(copies.due(t, disk.look()).is_empty(), "another again: looked at again in a moment");
            assert_eq!(copies.next_check(), Some(t + SETTLE));
        }
        assert_eq!(copies.due(t + SETTLE, disk.look()).len(), 1);
    }

    #[test]
    fn a_failed_send_is_tried_again_after_a_while_and_a_copy_put_back_is_not_sent() {
        let disk = Disk::new();
        let t = Instant::now();
        let mut copies = one(&disk, t);
        disk.set("/c/a.pdf", 120, 5);
        copies.changed(t, disk.look());
        let due = copies.due(t + SETTLE, disk.look());
        assert_eq!(due.len(), 1);
        copies.finished(&due[0].copy, due[0].stamp, &Err("the remote is away".into()), t);
        // Tried again once, a while later: nothing in between, whatever its folder says.
        assert_eq!(copies.next_check(), Some(t + RETRY));
        copies.changed(t + Duration::from_secs(10), disk.look());
        assert!(copies.due(t + Duration::from_secs(10), disk.look()).is_empty(), "too soon");
        assert_eq!(copies.next_check(), Some(t + RETRY));
        assert_eq!(copies.due(t + RETRY, disk.look()).len(), 1, "and sent");
        copies.finished("/c/a.pdf".as_ref(), (120, at(5)), &Ok(Sent::Replaced(was(120))), t + RETRY);
        // A save while a failed one waits is not kept waiting the while.
        disk.set("/c/a.pdf", 140, 7);
        copies.changed(t + RETRY, disk.look());
        let due = copies.due(t + RETRY + SETTLE, disk.look());
        copies.finished(&due[0].copy, due[0].stamp, &Err("the remote is away".into()), t + RETRY + SETTLE);
        disk.set("/c/a.pdf", 150, 8);
        copies.changed(t + RETRY + SETTLE * 2, disk.look());
        assert_eq!(copies.next_check(), Some(t + RETRY + SETTLE * 3));
        // The same size and time as when it was fetched: not a change.
        let mut other = Copies::default();
        disk.set("/c/b.pdf", 7, 1);
        other.watch("/c/b.pdf".into(), "r:b.pdf".into(), was(7), Some((7, at(1))), false, t);
        disk.set("/c/b.pdf", 8, 2);
        other.changed(t, disk.look());
        disk.set("/c/b.pdf", 7, 1);
        assert!(other.due(t + SETTLE, disk.look()).is_empty());
        assert_eq!(other.next_check(), None);
    }

    #[test]
    fn what_is_unsent_when_spatiloupe_goes_is_every_changed_copy_failed_ones_too() {
        let disk = Disk::new();
        let mut copies = Copies::default();
        let t = Instant::now();
        for name in ["a", "b", "c"] {
            let path = format!("/c/{name}.pdf");
            disk.set(&path, 100, 0);
            copies.watch(path.clone().into(), format!("r:{name}.pdf").into(), was(100), Some((100, at(0))), false, t);
        }
        disk.set("/c/a.pdf", 101, 1);
        disk.set("/c/b.pdf", 102, 1);
        copies.changed(t, disk.look());
        let due = copies.due(t + SETTLE, disk.look());
        assert_eq!(due.len(), 2);
        copies.finished("/c/a.pdf".as_ref(), due[0].stamp, &Err("away".into()), t);
        // b is still being sent: waited for, not sent twice; c never changed; a failed.
        let unsent = copies.unsent(disk.look());
        assert_eq!(unsent.iter().map(|d| d.copy.to_string_lossy().into_owned()).collect::<Vec<_>>(), ["/c/a.pdf"]);
        assert!(copies.sending());
        // What would be left behind if it went now: both, each with where it is for.
        assert_eq!(copies.left(disk.look()), [("/c/a.pdf".into(), "r:a.pdf".into()), ("/c/b.pdf".into(), "r:b.pdf".into())]);
        assert_eq!(copies.folders(), [PathBuf::from("/c"), PathBuf::from("/c"), PathBuf::from("/c")]);
    }

    #[test]
    fn a_copy_that_changed_again_while_it_was_read_is_looked_at_again_at_once() {
        let disk = Disk::new();
        let t = Instant::now();
        let mut copies = one(&disk, t);
        disk.set("/c/a.pdf", 120, 5);
        copies.changed(t, disk.look());
        let due = copies.due(t + SETTLE, disk.look());
        disk.set("/c/a.pdf", 130, 6);
        // (Its folder said so while it was being sent, which is not looked at then.)
        copies.changed(t + SETTLE, disk.look());
        copies.finished(&due[0].copy, due[0].stamp, &Ok(Sent::Changed), t + SETTLE);
        assert_eq!(copies.next_check(), Some(t + SETTLE));
        assert!(copies.due(t + SETTLE, disk.look()).is_empty());
        assert_eq!(copies.due(t + SETTLE * 2, disk.look())[0].stamp, (130, at(6)));
        // And one changed while a send that succeeded was on its way is found by the look after.
        disk.set("/c/a.pdf", 140, 7);
        copies.finished("/c/a.pdf".as_ref(), (130, at(6)), &Ok(Sent::Replaced(was(130))), t + SETTLE * 2);
        assert!(copies.due(t + SETTLE * 2, disk.look()).is_empty());
        assert_eq!(copies.due(t + SETTLE * 3, disk.look())[0].stamp, (140, at(7)));
    }

    #[test]
    fn a_copy_watched_twice_keeps_its_change() {
        let disk = Disk::new();
        let t = Instant::now();
        let mut copies = one(&disk, t);
        disk.set("/c/a.pdf", 120, 5);
        copies.changed(t, disk.look());
        copies.watch("/c/a.pdf".into(), "r:a.pdf".into(), was(120), Some((120, at(5))), false, t);
        assert_eq!(copies.due(t + SETTLE, disk.look()).len(), 1);
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spatiloupe-sendback-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_change_is_marked_in_the_copy_s_folder_until_it_is_on_its_remote() {
        let dir = folder("marked");
        let copy = dir.join("a.pdf");
        std::fs::write(&copy, b"%PDF-1.7").unwrap();
        let t = Instant::now();
        let mut copies = Copies::default();
        copies.watch(copy.clone(), "Drive:Docs/a.pdf".into(), was(8), stamp(&copy), false, t);
        copies.changed(t, stamp);
        assert!(!dir.join(".unsent").exists(), "as fetched");
        std::fs::write(&copy, b"%PDF-1.7 with a note").unwrap();
        copies.changed(t, stamp);
        assert_eq!(std::fs::read_to_string(dir.join(".unsent")).unwrap(), format!("{}\nDrive:Docs/a.pdf", std::process::id()));
        // A send that failed leaves it marked; one that went takes the mark away, and writes
        // down what the remote's file now is.
        let due = copies.due(t + SETTLE, stamp);
        copies.finished(&copy, due[0].stamp, &Err("the remote is away".into()), t + SETTLE);
        assert!(dir.join(".unsent").exists());
        let due = copies.due(t + SETTLE + RETRY, stamp);
        copies.finished(&copy, due[0].stamp, &Ok(Sent::Replaced(was(20))), t + SETTLE + RETRY);
        assert!(!dir.join(".unsent").exists());
        assert_eq!(place::fetched_as(&copy), was(20));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_kept_unsent_from_before_is_sent_at_the_first_look() {
        let disk = Disk::new();
        disk.set("/c/a.pdf", 120, 5);
        let t = Instant::now();
        let mut copies = Copies::default();
        // As it is now is not "as sent": it is looked at at once, and sent a moment later.
        copies.watch("/c/a.pdf".into(), "Drive:Docs/a.pdf".into(), was(100), Some((120, at(5))), true, t);
        assert_eq!(copies.next_check(), Some(t));
        assert!(copies.due(t, disk.look()).is_empty());
        assert_eq!(copies.due(t + SETTLE, disk.look()), [Due { copy: "/c/a.pdf".into(), remote: "Drive:Docs/a.pdf".into(), stamp: (120, at(5)), was: was(100) }]);
        // And is among what is left behind until then, never having changed in this run.
        let mut waiting = Copies::default();
        waiting.watch("/c/a.pdf".into(), "Drive:Docs/a.pdf".into(), was(100), Some((120, at(5))), true, t);
        assert_eq!(waiting.left(disk.look()).len(), 1);
        assert_eq!(waiting.unsent(disk.look()).len(), 1);
    }

    #[test]
    fn send_writes_only_the_copy_found_and_leaves_a_changed_one_for_later() {
        let dir = folder("send");
        let (copy, remote) = (dir.join("copy.pdf"), dir.join("there.pdf"));
        std::fs::write(&copy, b"%PDF-1.7 new").unwrap();
        std::fs::write(&remote, b"%PDF-1.7 old").unwrap();
        let found = stamp(&copy).unwrap();
        let there = place::stamp_of(&remote).unwrap();
        // Changed after it was found: not sent now.
        let stale = Due { copy: copy.clone(), remote: remote.clone(), stamp: (found.0 + 1, found.1), was: there.clone() };
        assert_eq!(send(&stale), Ok(Sent::Changed));
        assert_eq!(std::fs::read(&remote).unwrap(), b"%PDF-1.7 old");
        // (A path of this machine stands for the remote's: place::replace writes both alike.)
        let sent = send(&Due { copy, remote: remote.clone(), stamp: found, was: there }).unwrap();
        assert_eq!(sent, Sent::Replaced(place::stamp_of(&remote).unwrap()));
        assert_eq!(std::fs::read(&remote).unwrap(), b"%PDF-1.7 new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_remote_s_file_changed_since_it_was_fetched_is_not_written_over_but_saved_beside() {
        let dir = folder("beside");
        let (copy, remote) = (dir.join("copy").join("report.pdf"), dir.join("report.pdf"));
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::write(&remote, b"%PDF-1.7 as fetched").unwrap();
        let fetched_as = place::stamp_of(&remote).unwrap();
        std::fs::write(&copy, b"%PDF-1.7 with my notes").unwrap();
        // Someone else's save lands on the remote meanwhile.
        std::fs::write(&remote, b"%PDF-1.7 with someone else's notes").unwrap();
        let due = Due { copy: copy.clone(), remote: remote.clone(), stamp: stamp(&copy).unwrap(), was: fetched_as };
        let beside = dir.join("report (edited).pdf");
        assert_eq!(send(&due), Ok(Sent::Beside(beside.clone(), place::stamp_of(&beside).unwrap())));
        assert_eq!(std::fs::read(&remote).unwrap(), b"%PDF-1.7 with someone else's notes", "theirs is as they saved it");
        assert_eq!(std::fs::read(&beside).unwrap(), b"%PDF-1.7 with my notes");
        // The name taken: the next; and what it was fetched as not known: beside as well.
        let unknown = Due { was: None, ..due.clone() };
        assert_eq!(send(&unknown).map(|sent| matches!(sent, Sent::Beside(path, _) if path == dir.join("report (edited 2).pdf"))), Ok(true));
        // The copy is the beside file's from then on: its next save is written over that.
        let t = Instant::now();
        let mut copies = Copies::default();
        copies.watch(copy.clone(), remote.clone(), None, None, true, t);
        copies.changed(t, stamp);
        let due = copies.due(t + SETTLE, stamp);
        let sent = send(&due[0]);
        assert!(matches!(&sent, Ok(Sent::Beside(path, _)) if *path == dir.join("report (edited 3).pdf")), "{sent:?}");
        copies.finished(&copy, due[0].stamp, &sent, t + SETTLE);
        std::fs::write(&copy, b"%PDF-1.7 with my notes, and more").unwrap();
        copies.changed(t + SETTLE, stamp);
        let due = copies.due(t + SETTLE * 2, stamp);
        assert_eq!(due[0].remote, dir.join("report (edited 3).pdf"));
        assert!(matches!(send(&due[0]), Ok(Sent::Replaced(_))));
        assert_eq!(std::fs::read(dir.join("report (edited 3).pdf")).unwrap(), b"%PDF-1.7 with my notes, and more");
        // A remote's file that is gone has nothing to write over: saved where it was.
        std::fs::remove_file(&remote).unwrap();
        let gone = Due { copy: copy.clone(), remote: remote.clone(), stamp: stamp(&copy).unwrap(), was: Some((1, "long ago".into())) };
        assert!(matches!(send(&gone), Ok(Sent::Replaced(_))));
        assert_eq!(std::fs::read(&remote).unwrap(), b"%PDF-1.7 with my notes, and more");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A remote's PDF fetched, changed and sent back through a storage service that is running,
    /// then changed there behind SpatiLoupe's back and sent again: for a real remote, or a
    /// scratch one. It writes to the remote: `<name> (edited).pdf` beside the file, and the file.
    /// `SPATILOUPE_REMOTE_PDF=remote:folder/file.pdf cargo test -p spatiloupe there_and_back -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn a_remote_s_pdf_there_and_back() {
        let remote = PathBuf::from(std::env::var("SPATILOUPE_REMOTE_PDF").expect("SPATILOUPE_REMOTE_PDF"));
        let listed = place::stamp_of(&remote).unwrap().expect("the file is there");
        println!("as the remote says it: {listed:?}");
        // Fetched by a listing's stale account of it: keyed by what the remote says now.
        let fetched = place::fetched(&remote, 1, "long ago", &[], |_, _| true).unwrap().unwrap();
        println!("fetched: {fetched:?}");
        assert_eq!((fetched.was.clone(), fetched.unsent), (Some(listed.clone()), false));
        assert_eq!(place::stamp_of(&remote).unwrap(), Some(listed.clone()), "the same at a second ask");
        // Saved by the viewer, and sent: over the remote's file, which is then another.
        let t = Instant::now();
        let mut copies = Copies::default();
        copies.watch(fetched.copy.clone(), remote.clone(), fetched.was.clone(), stamp(&fetched.copy), false, t);
        let mut bytes = std::fs::read(&fetched.copy).unwrap();
        bytes.extend(b"\n% a note\n");
        std::fs::write(&fetched.copy, &bytes).unwrap();
        copies.changed(t, stamp);
        // Marked: fetched again now, it is this copy that is shown, not the remote's over it.
        let again = place::fetched(&remote, 1, "long ago", &copies.folders(), |_, _| true).unwrap().unwrap();
        assert_eq!((again.copy.clone(), again.unsent, again.was.clone()), (fetched.copy.clone(), true, Some(listed.clone())));
        assert_eq!(std::fs::read(&again.copy).unwrap(), bytes);
        let due = copies.due(t + SETTLE, stamp);
        let sent = send(&due[0]);
        println!("sent: {sent:?}");
        let Ok(Sent::Replaced(Some(now))) = sent.clone() else { panic!("{sent:?}") };
        assert_ne!(now, listed);
        assert_eq!(place::read(&remote).unwrap(), bytes);
        copies.finished(&fetched.copy, due[0].stamp, &sent, t + SETTLE);
        assert_eq!(place::stamp_of(&remote).unwrap(), Some(now.clone()), "the same at a second ask");
        // Opened again it is fetched anew, as it now is.
        let anew = place::fetched(&remote, listed.0, &listed.1, &copies.folders(), |_, _| true).unwrap().unwrap();
        assert_ne!(anew.copy, fetched.copy);
        assert_eq!((std::fs::read(&anew.copy).unwrap(), anew.was, anew.unsent), (bytes.clone(), Some(now.clone()), false));
        // A second save goes over it too: what the remote's file became is known.
        bytes.extend(b"% another\n");
        std::fs::write(&fetched.copy, &bytes).unwrap();
        copies.changed(t + SETTLE, stamp);
        let due = copies.due(t + SETTLE * 2, stamp);
        let sent = send(&due[0]);
        assert!(matches!(sent, Ok(Sent::Replaced(Some(_)))), "{sent:?}");
        copies.finished(&fetched.copy, due[0].stamp, &sent, t + SETTLE * 2);
        // Changed on the remote by someone else; then saved here: theirs stays, ours is beside.
        place::replace(&remote, b"%PDF-1.7 someone else's").unwrap();
        bytes.extend(b"% a third\n");
        std::fs::write(&fetched.copy, &bytes).unwrap();
        copies.changed(t + SETTLE * 2, stamp);
        let due = copies.due(t + SETTLE * 3, stamp);
        let sent = send(&due[0]);
        println!("sent: {sent:?}");
        let Ok(Sent::Beside(beside, _)) = sent else { panic!("{sent:?}") };
        assert_eq!(place::read(&remote).unwrap(), b"%PDF-1.7 someone else's");
        assert_eq!(place::read(&beside).unwrap(), bytes);
        assert!(place::name(&beside).contains(" (edited"), "{}", beside.display());
    }
}
