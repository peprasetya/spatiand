//! **What happens in folders, as the system tells it** (inotify), for whoever sleeps to be woken by: that a
//! bus's socket is made (`bus`), and a desktop's display (`displays`), and that the GPU is lent (`nodes`).
//!
//! **One instance for all of them, and kept from the first on.** The system lets an account have 128
//! (`fs.inotify.max_user_instances`), for all its programs, and tells nobody when one is free again. When each
//! had its own, made as it was wanted -- a bus's each time that the bus had gone --, there could be none just
//! then, and the bus was not heard to come back until something else had this look for it. So none is wanted
//! again once there is one. A host that began when there was none asks at whatever wakes it next
//! ([`crate::bus::Door::listen`]).
//!
//! What happens is read by whichever of them looks first, and given to each that watches that folder for it: so
//! each has a queue, and with it a descriptor of its own that says so ([`Folders::fd`]).

use std::collections::HashMap;
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// This host's.
static INSTANCE: Mutex<Option<Arc<Instance>>> = Mutex::new(None);

struct Instance {
    inotify: File,
    users: Mutex<Users>,
}

#[derive(Default)]
struct Users {
    next: u64,
    /// Who watches the folder of this number, and for which events.
    of: HashMap<i32, Vec<(u64, u32)>>,
    /// What each has not heard yet, and what wakes it for that.
    queues: HashMap<u64, (Vec<(i32, u32, OsString)>, Arc<File>)>,
}

/// Some folders that one of them watches.
pub struct Folders {
    instance: Arc<Instance>,
    user: u64,
    /// Its queue has something.
    wake: Arc<File>,
    /// Either that, or the system has told.
    either: OwnedFd,
}

/// A descriptor that a call has given, or why it has not.
fn given(fd: RawFd) -> io::Result<OwnedFd> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new descriptor, that nobody else has.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn an_instance() -> io::Result<File> {
    // SAFETY: no memory is touched.
    given(unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) }).map(File::from)
}

impl Folders {
    /// One of them is not there any more; or more has happened than was told.
    pub const LOST_SIGHT: u32 = libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED | libc::IN_UNMOUNT | libc::IN_Q_OVERFLOW;

    /// None yet. It fails where the system has no instance for this account, and this host has none yet.
    pub fn new() -> io::Result<Folders> {
        Folders::by(&INSTANCE, an_instance)
    }

    /// Of an instance that is nobody else's, for a test that looks whether there is anything to read: with the one
    /// for all there is, whenever something happens in a folder of another test's.
    #[cfg(test)]
    pub fn alone() -> Folders {
        Folders::by(&Mutex::new(None), an_instance).unwrap()
    }

    fn by(kept: &Mutex<Option<Arc<Instance>>>, make: impl FnOnce() -> io::Result<File>) -> io::Result<Folders> {
        let instance = {
            let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
            if kept.is_none() {
                *kept = Some(Arc::new(Instance { inotify: make()?, users: Mutex::default() }));
            }
            kept.clone().expect("it was made")
        };
        // SAFETY: no memory is touched.
        let (wake, either) = unsafe { (given(libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC))?, given(libc::epoll_create1(libc::EPOLL_CLOEXEC))?) };
        for fd in [instance.inotify.as_raw_fd(), wake.as_raw_fd()] {
            let mut event = libc::epoll_event { events: libc::EPOLLIN as u32, u64: 0 };
            // SAFETY: descriptors that this has, and what is asked for, which is only read.
            if unsafe { libc::epoll_ctl(either.as_raw_fd(), libc::EPOLL_CTL_ADD, fd, &mut event) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        let wake = Arc::new(File::from(wake));
        let user = {
            let mut users = instance.users();
            users.next += 1;
            let user = users.next;
            users.queues.insert(user, (Vec::new(), wake.clone()));
            user
        };
        Ok(Folders { instance, user, wake, either })
    }

    pub fn fd(&self) -> RawFd {
        self.either.as_raw_fd()
    }

    /// Watch every folder on the way to `path`, from the root on, for these `events`: one that is not there yet is told
    /// of by the one before it. Each name that is on that way, with the number of the folder that it is in.
    pub fn watch_the_way_to(&self, path: &Path, events: u32) -> Vec<(i32, OsString)> {
        let (mut folder, mut names) = (PathBuf::new(), Vec::new());
        for name in path.components() {
            // (The first is in none.) Each before the next is looked at, so that nothing falls between.
            if let Some(number) = self.watch(&folder, events) {
                names.push((number, name.as_os_str().to_os_string()));
            }
            folder.push(name);
        }
        names
    }

    /// Be told of these `events` in a folder, and of its own end. The number it is told of by, if there is
    /// such a folder.
    pub fn watch(&self, folder: &Path, events: u32) -> Option<i32> {
        let at = CString::new(folder.as_os_str().as_bytes()).ok()?;
        let events = events | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;
        // Before it is asked: what is told from then on is read by nobody who does not know of this one.
        let mut users = self.instance.users();
        // Beside what others are told of there: a folder has one number in an instance.
        let with = events | libc::IN_ONLYDIR | libc::IN_MASK_ADD;
        // SAFETY: a descriptor that this holds, and a text that ends, which is only read.
        let number = unsafe { libc::inotify_add_watch(self.instance.inotify.as_raw_fd(), at.as_ptr(), with) };
        if number < 0 {
            return None;
        }
        let of = users.of.entry(number).or_default();
        match of.iter_mut().find(|(user, _)| *user == self.user) {
            Some((_, its)) => *its |= events,
            None => of.push((self.user, events)),
        }
        Some(number)
    }

    /// What has happened, so much of it at a time: in which folder, what, and to which name there.
    pub fn each(&self, mut told: impl FnMut(i32, u32, &OsStr)) {
        let its = {
            let mut users = self.instance.users();
            self.instance.read(&mut users, self.user);
            let _ = (&*self.wake).read(&mut [0; 8]);
            users.queues.get_mut(&self.user).map(|(queue, _)| std::mem::take(queue)).unwrap_or_default()
        };
        for (folder, what, name) in its {
            told(folder, what, &name);
        }
    }
}

impl AsFd for Folders {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.either.as_fd()
    }
}

impl Drop for Folders {
    /// Nothing is left of it but the instance.
    fn drop(&mut self) {
        let mut users = self.instance.users();
        users.queues.remove(&self.user);
        users.of.retain(|number, of| {
            of.retain(|(user, _)| *user != self.user);
            if of.is_empty() {
                // SAFETY: a descriptor that this holds. (Of one that has gone by itself it says so, which is well.)
                unsafe { libc::inotify_rm_watch(self.instance.inotify.as_raw_fd(), *number) };
            }
            !of.is_empty()
        });
        // Of each that is let go of the system tells, which is for nobody, and would wake them all. (Whoever waits for
        // an answer only until something else happens gave up on it for that.)
        self.instance.read(&mut users, self.user);
    }
}

impl Instance {
    fn users(&self) -> MutexGuard<'_, Users> {
        self.users.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What the system has to tell, so much of it at a time, into the queue of each that it is for; and
    /// whoever that is woken, but for the `one` who reads.
    fn read(&self, users: &mut Users, one: u64) {
        let mut events = [0; 4096];
        let read = (&self.inotify).read(&mut events).unwrap_or(0);
        let mut left = &events[..read];
        // The folder, what, a number that says nothing here, how long the name is, and the name.
        while let Some((&head, rest)) = left.split_first_chunk::<16>() {
            let number = |n: usize| u32::from_ne_bytes([head[4 * n], head[4 * n + 1], head[4 * n + 2], head[4 * n + 3]]);
            let (name, others) = rest.split_at(rest.len().min(number(3) as usize));
            let name = OsStr::from_bytes(name.split(|b| *b == 0).next().unwrap_or_default());
            let (folder, what) = (number(0) as i32, number(1));
            left = others;
            let Users { of, queues, .. } = users;
            for (user, (queue, wake)) in queues.iter_mut() {
                let its = || of.get(&folder).is_some_and(|of| of.iter().any(|(who, events)| who == user && what & (events | Folders::LOST_SIGHT) != 0));
                // More has happened than it could keep: that is nobody's folder, and everybody's loss.
                if what & libc::IN_Q_OVERFLOW != 0 || its() {
                    queue.push((folder, what, name.to_os_string()));
                    if *user != one {
                        let _ = (&**wake).write(&1u64.to_ne_bytes());
                    }
                }
            }
            if what & libc::IN_IGNORED != 0 {
                of.remove(&folder);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::played::Place;

    fn readable(folders: &Folders) -> bool {
        let mut fd = libc::pollfd { fd: folders.fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one descriptor is asked about, for no time.
        unsafe { libc::poll(&mut fd, 1, 0) == 1 }
    }

    fn told(folders: &Folders) -> Vec<(i32, String)> {
        let mut told = Vec::new();
        folders.each(|folder, _, name| told.push((folder, name.to_string_lossy().into_owned())));
        told
    }

    /// **Two that watch, of one instance, each told of its own**, whoever reads: with a folder that both of them
    /// watch, for different things; and the one that has not read is woken by what the other read for it.
    #[test]
    fn each_is_told_of_its_own_by_the_one_instance_there_is() {
        let kept = Mutex::new(None);
        let (place, other) = (Place::new("folders"), Place::new("folders-too"));
        for place in [&place, &other] {
            std::fs::create_dir_all(&place.0).unwrap();
        }
        // None is free, and then one is, and never another.
        assert!(Folders::by(&kept, || Err(io::Error::from_raw_os_error(libc::EMFILE))).is_err());
        let a = Folders::by(&kept, an_instance).unwrap();
        let b = Folders::by(&kept, || Err(io::Error::from_raw_os_error(libc::EMFILE))).unwrap();
        let of_both = a.watch(&place.0, libc::IN_CREATE).unwrap();
        assert_eq!(b.watch(&place.0, libc::IN_DELETE), Some(of_both));
        let of_b = b.watch(&other.0, libc::IN_CREATE).unwrap();
        assert!(!readable(&a) && !readable(&b));
        std::fs::write(place.0.join("one"), "").unwrap();
        std::fs::write(other.0.join("two"), "").unwrap();
        std::fs::remove_file(place.0.join("one")).unwrap();
        assert!(readable(&a) && readable(&b));
        assert_eq!(told(&a), [(of_both, "one".into())]);
        assert!(!readable(&a) && readable(&b), "what was read for it is said to it");
        assert_eq!(told(&b), [(of_b, "two".into()), (of_both, "one".into())]);
        assert!(!readable(&b));
        // The one lets go; the other is told as before; and somebody new has what is still there.
        let of_a = a.watch(Path::new("/"), libc::IN_CREATE);
        drop(a);
        assert!(of_a.is_some() && !readable(&b), "nobody is woken by what another lets go of");
        std::fs::write(place.0.join("three"), "").unwrap();
        std::fs::remove_file(place.0.join("three")).unwrap();
        assert_eq!(told(&b), [(of_both, "three".into())]);
        drop(b);
        let c = Folders::by(&kept, || Err(io::Error::from_raw_os_error(libc::EMFILE))).expect("the instance is kept");
        let number = c.watch(&place.0, libc::IN_CREATE).unwrap();
        std::fs::write(place.0.join("four"), "").unwrap();
        assert_eq!(told(&c), [(number, "four".into())]);
        // A folder that is not there any more is said, to whoever watches it.
        std::fs::remove_dir_all(&place.0).unwrap();
        // (Once nobody has it any more: another test's program on its way out may, for a moment.)
        let mut lost = false;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !lost && crate::bus::wait(&[c.fd()], libc::POLLIN, Some(until)) {
            c.each(|_, what, _| lost |= what & Folders::LOST_SIGHT != 0);
        }
        assert!(lost);
    }
}
