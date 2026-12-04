//! A remote's PDF goes back to its remote when SpatiMesh's viewer saves it.
//!
//! SpatiMesh is given only this machine's files: a remote's PDF is copied into SpatiLoupe's cache
//! first (`place::fetched`), and the viewer's Save writes over the file it was given -- the copy.
//! The copies opened are watched here, and one that has changed, and stayed as it is for a look
//! (a save is one rename, but a writer may write in place), is sent to its remote whole
//! (`place::replace`). A send that failed is tried again a while later, and what is still unsent
//! when SpatiLoupe goes is sent before it goes.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// A file's size and time: whether it changed since.
pub type Stamp = (u64, SystemTime);

/// How long after a send failed it is tried again.
pub const RETRY: Duration = Duration::from_secs(60);

/// The size and time of the file at `path`, if it is one.
pub fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    Some((meta.len(), meta.modified().ok()?))
}

/// A copy to be sent: where it is, the remote's file it is a copy of, and the stamp it had when
/// it was found changed -- the one to be recorded as sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Due {
    pub copy: PathBuf,
    pub remote: PathBuf,
    pub stamp: Stamp,
}

#[derive(Debug)]
struct Copy {
    copy: PathBuf,
    remote: PathBuf,
    /// As it was fetched, or last sent.
    sent: Option<Stamp>,
    /// As it was at the last look, when that differed from `sent`.
    seen: Option<Stamp>,
    sending: bool,
    /// When the last send failed.
    failed: Option<Instant>,
}

/// How a send ended.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    /// The copy is on the remote as it was found.
    Sent,
    /// It had changed again since it was found: nothing sent, found again at a later look.
    Changed,
    /// It could not be sent: tried again after [`RETRY`].
    Failed,
}

impl Outcome {
    pub fn of(result: &Result<bool, String>) -> Outcome {
        match result {
            Ok(true) => Outcome::Sent,
            Ok(false) => Outcome::Changed,
            Err(_) => Outcome::Failed,
        }
    }
}

/// The remotes' copies opened since SpatiLoupe started.
#[derive(Debug, Default)]
pub struct Copies {
    list: Vec<Copy>,
}

impl Copies {
    /// A copy shown, `now` as it is (`stamp`): sent back once it changes. One already watched is
    /// left as it is -- a change not yet sent stays one.
    pub fn watch(&mut self, copy: PathBuf, remote: PathBuf, now: Option<Stamp>) {
        if self.list.iter().any(|c| c.copy == copy) {
            return;
        }
        self.list.push(Copy { copy, remote, sent: now, seen: None, sending: false, failed: None });
    }

    /// The copies to be sent now, each marked as being sent: changed since they were fetched or
    /// last sent, and the same at this look as at the one before. `look` gives a file's stamp.
    pub fn due(&mut self, now: Instant, look: impl Fn(&Path) -> Option<Stamp>) -> Vec<Due> {
        let mut due = Vec::new();
        for c in self.list.iter_mut().filter(|c| !c.sending) {
            let Some(current) = look(&c.copy) else {
                // Gone (swept from the cache, or taken away): nothing to send.
                c.seen = None;
                continue;
            };
            if Some(current) == c.sent {
                c.seen = None;
                continue;
            }
            if c.failed.is_some_and(|at| now.duration_since(at) < RETRY) {
                continue;
            }
            if c.seen == Some(current) {
                c.sending = true;
                due.push(Due { copy: c.copy.clone(), remote: c.remote.clone(), stamp: current });
            } else {
                c.seen = Some(current);
            }
        }
        due
    }

    /// A send finished: the stamp it sent is the copy's sent one; or it failed, and is tried again
    /// after [`RETRY`] if the copy is still not as last sent.
    pub fn finished(&mut self, copy: &Path, stamp: Stamp, outcome: Outcome, now: Instant) {
        let Some(c) = self.list.iter_mut().find(|c| c.copy == copy) else { return };
        c.sending = false;
        c.seen = None;
        match outcome {
            Outcome::Sent => {
                c.sent = Some(stamp);
                c.failed = None;
            }
            Outcome::Changed => {}
            Outcome::Failed => c.failed = Some(now),
        }
    }

    /// Whether any copy is being sent now.
    pub fn sending(&self) -> bool {
        self.list.iter().any(|c| c.sending)
    }

    /// The copies changed and not sent, nor being sent, failed ones included: what is to be sent
    /// before SpatiLoupe goes. Marked as being sent.
    pub fn unsent(&mut self, look: impl Fn(&Path) -> Option<Stamp>) -> Vec<Due> {
        let mut due = Vec::new();
        for c in self.list.iter_mut().filter(|c| !c.sending) {
            if let Some(current) = look(&c.copy).filter(|s| Some(*s) != c.sent) {
                c.sending = true;
                due.push(Due { copy: c.copy.clone(), remote: c.remote.clone(), stamp: current });
            }
        }
        due
    }
}

/// Send one: the copy read whole -- if it is still as it was found, else nothing is sent and it
/// is found changed again at a later look -- and written over the remote's file.
pub fn send(due: &Due) -> Result<bool, String> {
    let bytes = std::fs::read(&due.copy).map_err(|e| e.to_string())?;
    if stamp(&due.copy) != Some(due.stamp) || bytes.len() as u64 != due.stamp.0 {
        return Ok(false);
    }
    crate::place::replace(&due.remote, &bytes)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + secs)
    }

    struct Disk(RefCell<HashMap<PathBuf, Stamp>>);

    impl Disk {
        fn new() -> Disk {
            Disk(RefCell::new(HashMap::new()))
        }
        fn set(&self, path: &str, size: u64, time: u64) {
            self.0.borrow_mut().insert(PathBuf::from(path), (size, at(time)));
        }
        fn look(&self) -> impl Fn(&Path) -> Option<Stamp> + '_ {
            |p| self.0.borrow().get(p).copied()
        }
    }

    #[test]
    fn a_copy_is_sent_once_it_has_changed_and_stayed_changed_for_a_look() {
        let disk = Disk::new();
        disk.set("/c/a.pdf", 100, 0);
        let mut copies = Copies::default();
        copies.watch("/c/a.pdf".into(), "Drive:Docs/a.pdf".into(), disk.look()("/c/a.pdf".as_ref()));
        let t = Instant::now();
        assert!(copies.due(t, disk.look()).is_empty(), "as fetched");
        disk.set("/c/a.pdf", 120, 5);
        assert!(copies.due(t, disk.look()).is_empty(), "changed at this look: not yet");
        let due = copies.due(t, disk.look());
        assert_eq!(due, [Due { copy: "/c/a.pdf".into(), remote: "Drive:Docs/a.pdf".into(), stamp: (120, at(5)) }]);
        assert!(copies.sending());
        assert!(copies.due(t, disk.look()).is_empty(), "being sent");
        copies.finished("/c/a.pdf".as_ref(), (120, at(5)), Outcome::Sent, t);
        assert!(!copies.sending());
        assert!(copies.due(t, disk.look()).is_empty(), "sent as it is");
        assert!(copies.due(t, disk.look()).is_empty());
    }

    #[test]
    fn a_copy_still_being_written_waits_until_it_is_the_same_at_two_looks() {
        let disk = Disk::new();
        disk.set("/c/a.pdf", 100, 0);
        let mut copies = Copies::default();
        copies.watch("/c/a.pdf".into(), "r:a.pdf".into(), disk.look()("/c/a.pdf".as_ref()));
        let t = Instant::now();
        for (size, time) in [(10, 1), (50, 2), (90, 3)] {
            disk.set("/c/a.pdf", size, time);
            assert!(copies.due(t, disk.look()).is_empty());
        }
        assert_eq!(copies.due(t, disk.look()).len(), 1);
    }

    #[test]
    fn a_failed_send_is_tried_again_after_a_while_and_a_copy_put_back_is_not_sent() {
        let disk = Disk::new();
        disk.set("/c/a.pdf", 100, 0);
        let mut copies = Copies::default();
        copies.watch("/c/a.pdf".into(), "r:a.pdf".into(), disk.look()("/c/a.pdf".as_ref()));
        let t = Instant::now();
        disk.set("/c/a.pdf", 120, 5);
        copies.due(t, disk.look());
        let due = copies.due(t, disk.look());
        assert_eq!(due.len(), 1);
        copies.finished(&due[0].copy, due[0].stamp, Outcome::Failed, t);
        assert!(copies.due(t + Duration::from_secs(10), disk.look()).is_empty(), "too soon");
        assert!(copies.due(t + RETRY, disk.look()).is_empty(), "looked at again");
        assert_eq!(copies.due(t + RETRY, disk.look()).len(), 1, "and sent");
        copies.finished("/c/a.pdf".as_ref(), (120, at(5)), Outcome::Sent, t + RETRY);
        // The same size and time as when it was fetched: not a change.
        let mut other = Copies::default();
        disk.set("/c/b.pdf", 7, 1);
        other.watch("/c/b.pdf".into(), "r:b.pdf".into(), disk.look()("/c/b.pdf".as_ref()));
        disk.set("/c/b.pdf", 8, 2);
        other.due(t, disk.look());
        disk.set("/c/b.pdf", 7, 1);
        assert!(other.due(t, disk.look()).is_empty());
        assert!(other.due(t, disk.look()).is_empty());
    }

    #[test]
    fn what_is_unsent_when_spatiloupe_goes_is_every_changed_copy_failed_ones_too() {
        let disk = Disk::new();
        let mut copies = Copies::default();
        for name in ["a", "b", "c"] {
            let path = format!("/c/{name}.pdf");
            disk.set(&path, 100, 0);
            copies.watch(path.clone().into(), format!("r:{name}.pdf").into(), disk.look()(path.as_ref()));
        }
        let t = Instant::now();
        disk.set("/c/a.pdf", 101, 1);
        disk.set("/c/b.pdf", 102, 1);
        copies.due(t, disk.look());
        let due = copies.due(t, disk.look());
        assert_eq!(due.len(), 2);
        copies.finished("/c/a.pdf".as_ref(), due[0].stamp, Outcome::Failed, t);
        // b is still being sent: waited for, not sent twice; c never changed; a failed.
        let unsent = copies.unsent(disk.look());
        assert_eq!(unsent.iter().map(|d| d.copy.to_string_lossy().into_owned()).collect::<Vec<_>>(), ["/c/a.pdf"]);
        assert!(copies.sending());
    }

    #[test]
    fn a_copy_that_changed_again_while_it_was_read_is_sent_at_a_later_look_without_waiting() {
        let disk = Disk::new();
        disk.set("/c/a.pdf", 100, 0);
        let mut copies = Copies::default();
        copies.watch("/c/a.pdf".into(), "r:a.pdf".into(), disk.look()("/c/a.pdf".as_ref()));
        let t = Instant::now();
        disk.set("/c/a.pdf", 120, 5);
        copies.due(t, disk.look());
        let due = copies.due(t, disk.look());
        disk.set("/c/a.pdf", 130, 6);
        copies.finished(&due[0].copy, due[0].stamp, Outcome::Changed, t);
        assert!(copies.due(t, disk.look()).is_empty());
        assert_eq!(copies.due(t, disk.look())[0].stamp, (130, at(6)));
    }

    #[test]
    fn a_copy_watched_twice_keeps_its_change() {
        let disk = Disk::new();
        disk.set("/c/a.pdf", 100, 0);
        let mut copies = Copies::default();
        copies.watch("/c/a.pdf".into(), "r:a.pdf".into(), disk.look()("/c/a.pdf".as_ref()));
        disk.set("/c/a.pdf", 120, 5);
        copies.watch("/c/a.pdf".into(), "r:a.pdf".into(), disk.look()("/c/a.pdf".as_ref()));
        let t = Instant::now();
        copies.due(t, disk.look());
        assert_eq!(copies.due(t, disk.look()).len(), 1);
    }

    #[test]
    fn send_writes_only_the_copy_found_and_leaves_a_changed_one_for_later() {
        let dir = std::env::temp_dir().join(format!("spatiloupe-sendback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (copy, remote) = (dir.join("copy.pdf"), dir.join("there.pdf"));
        std::fs::write(&copy, b"%PDF-1.7 new").unwrap();
        std::fs::write(&remote, b"%PDF-1.7 old").unwrap();
        let found = stamp(&copy).unwrap();
        // Changed after it was found: not sent now.
        let stale = Due { copy: copy.clone(), remote: remote.clone(), stamp: (found.0 + 1, found.1) };
        assert_eq!(send(&stale), Ok(false));
        assert_eq!(std::fs::read(&remote).unwrap(), b"%PDF-1.7 old");
        // (A path of this machine stands for the remote's: place::replace writes both alike.)
        assert_eq!(send(&Due { copy, remote: remote.clone(), stamp: found }), Ok(true));
        assert_eq!(std::fs::read(&remote).unwrap(), b"%PDF-1.7 new");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
