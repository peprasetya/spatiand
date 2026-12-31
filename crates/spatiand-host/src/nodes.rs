//! The GPU's node, where this account may not use it: what the person whose computer it is can do.
//!
//! **A host is of most use on a computer that nobody is logged in to, and there an account may do
//! least.** `/dev/dri/renderD128` is everybody's on some systems (Fedora). On others (Ubuntu, Debian)
//! it is a group's, and besides that it is lent to whoever is logged in at the computer's own screen,
//! for as long as they are. So a host that starts there with nobody logged in has no GPU, and one that
//! started while somebody was is refused it when they have left, by the encoder of the next window,
//! which opens the node anew. All that was to be read of it was "no GPU to draw with ... Permission
//! denied", on a computer that has one, and where it had worked when it was tried (2026-12-23, on
//! Ubuntu 24.04 and 26.04).
//!
//! What helps is to join the group. Which one it is is read from the node, since that is the system's
//! to choose. And then to restart the computer: a login keeps the groups it began with, and the one
//! that the host runs in, which with `loginctl enable-linger` does not end when they log out, too.

//!
//! **A host that starts before the node is lent waits for that** ([`Awaited`]): started by the login itself, it was often
//! the sooner of the two, and showed no applications for as long as it ran (after 4 of 4 logins on GNOME's Wayland, 3 of 4 on
//! its Xorg: Ubuntu 26.04, 2026-12-24).

use std::ffi::{CStr, OsString};
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use crate::folders::Folders;

/// Whose a node is, and what it lets them do.
struct Node {
    mode: u32,
    uid: u32,
    gid: u32,
    group: String,
    /// The system lends it to whoever is logged in at the computer's own screen: udev's `uaccess`.
    lent: bool,
}

/// An account, and the groups it is in.
struct Account {
    name: String,
    uid: u32,
    /// Those of the login this program runs in.
    here: Vec<u32>,
    /// Those the next one will have.
    joined: Vec<u32>,
}

/// Whether this account is refused `node` at this moment.
pub fn refused(node: &str) -> bool {
    let opened = std::fs::OpenOptions::new().read(true).write(true).open(node);
    opened.is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
}

/// Whether this account may draw with `node` at this moment.
pub fn may_open(node: &std::path::Path) -> bool {
    std::fs::OpenOptions::new().read(true).write(true).open(node).is_ok()
}

/// **A node that this account may not have yet**, or that is not there, and what tells when that is otherwise: the
/// system, of what happens on the way to it. Who it is lent to is written on the node itself, of which its folder tells.
pub struct Awaited {
    node: PathBuf,
    folders: Folders,
    looked_for: Vec<(i32, OsString)>,
}

impl Awaited {
    const EVENTS: u32 = libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_ATTRIB;

    /// From here on it is told of: whether it is there already is looked at after this.
    pub fn new(node: &str) -> io::Result<Awaited> {
        let (node, folders) = (PathBuf::from(node), Folders::new()?);
        let looked_for = folders.watch_the_way_to(&node, Awaited::EVENTS);
        Ok(Awaited { node, folders, looked_for })
    }

    /// Whether this account may have it now.
    pub fn is_there(&self) -> bool {
        may_open(&self.node)
    }

    /// Whether what has been told just now is that. What else happens in those folders is passed over.
    pub fn told(&mut self) -> bool {
        let mut told = false;
        self.folders.each(|folder, what, name| {
            told |= what & Folders::LOST_SIGHT != 0 || self.looked_for.iter().any(|(its, wanted)| *its == folder && wanted == name);
        });
        if told {
            // A folder on the way may have been made, and is watched from now on.
            self.looked_for = self.folders.watch_the_way_to(&self.node, Awaited::EVENTS);
        }
        told && self.is_there()
    }
}

impl AsFd for Awaited {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.folders.as_fd()
    }
}

/// What is to be done for this account to have `node` whoever is logged in to the computer, a line for
/// each step and the command on one of its own. Nothing where it has that already, and where it is not
/// for a group that it could join.
pub fn to_have(node: &str) -> Vec<String> {
    let said = read(node).and_then(|(its, account)| advice(node, &its, &account, refused(node)));
    said.iter().flat_map(|said| said.lines()).map(String::from).collect()
}

fn read(node: &str) -> Option<(Node, Account)> {
    let about = std::fs::metadata(node).ok()?;
    let (major, minor) = (libc::major(about.rdev()), libc::minor(about.rdev()));
    let known = std::fs::read_to_string(format!("/run/udev/data/c{major}:{minor}")).unwrap_or_default();
    let its = Node {
        mode: about.mode(),
        uid: about.uid(),
        gid: about.gid(),
        group: name_of_group(about.gid())?,
        lent: known.lines().any(|line| line == "G:uaccess"),
    };
    Some((its, Account::this()?))
}

fn advice(node: &str, its: &Node, account: &Account, refused: bool) -> Option<String> {
    let may = |who: u32| its.mode >> who & 0o6 == 0o6;
    let (owner, group, others) = (6, 3, 0);
    let always = account.uid == 0
        || if account.uid == its.uid {
            may(owner)
        } else if account.here.contains(&its.gid) {
            may(group)
        } else {
            may(others)
        };
    // Root's own group is nobody's to join. And who is let in by neither the group nor the screen has
    // it by a rule of whoever looks after this computer.
    if always || !may(group) || its.gid == 0 || !refused && !its.lent {
        return None;
    }
    let (name, group) = (&account.name, &its.group);
    if account.joined.contains(&its.gid) {
        return Some(format!(
            "{node} is for the group \"{group}\", and {name} joined that after this login began.\n\
             Restart the computer: a login keeps the groups it began with."
        ));
    }
    let when = if refused { "" } else { "That is only while you are logged in at this computer's own screen. " };
    Some(format!(
        "{when}{node} is for the group \"{group}\", and {name} is not in it. To join it, once, with your password:\n\
         \x20   sudo usermod -aG {group} {name}\n\
         Then restart the computer: a login keeps the groups it began with."
    ))
}

impl Account {
    /// The one this program runs as.
    fn this() -> Option<Account> {
        // SAFETY: each call writes only into what it is given, as long as it is told that is, and what
        // it found is read before that goes.
        unsafe {
            let mut entry: libc::passwd = std::mem::zeroed();
            let (mut room, mut found) = (vec![0; 64 << 10], std::ptr::null_mut());
            libc::getpwuid_r(libc::getuid(), &mut entry, room.as_mut_ptr(), room.len(), &mut found);
            if found.is_null() {
                return None;
            }
            let (mut here, mut joined) = (vec![0; 1 << 10], vec![0; 1 << 10]);
            let mut count = here.len() as i32;
            let own = libc::getgroups(count, here.as_mut_ptr());
            here.truncate(own.max(0) as usize);
            here.push(libc::getgid());
            let all = libc::getgrouplist(entry.pw_name, entry.pw_gid, joined.as_mut_ptr(), &mut count) >= 0;
            joined.truncate(if all { count as usize } else { 0 });
            let name = CStr::from_ptr(entry.pw_name).to_string_lossy().into_owned();
            Some(Account { name, uid: entry.pw_uid, here, joined })
        }
    }
}

fn name_of_group(gid: u32) -> Option<String> {
    // SAFETY: as above.
    unsafe {
        let mut entry: libc::group = std::mem::zeroed();
        let (mut room, mut found) = (vec![0; 64 << 10], std::ptr::null_mut());
        libc::getgrgid_r(gid, &mut entry, room.as_mut_ptr(), room.len(), &mut found);
        (!found.is_null()).then(|| CStr::from_ptr(entry.gr_name).to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NODE: &str = "/dev/dri/renderD129";

    /// What is said to anna, who is in these groups, of a node of this mode that is root's and gid 991's.
    fn said(mode: u32, here: &[u32], joined: &[u32], refused: bool) -> Option<String> {
        said_of(&Node { mode, uid: 0, gid: 991, group: "gpu".into(), lent: true }, 1000, here, joined, refused)
    }

    fn said_of(its: &Node, uid: u32, here: &[u32], joined: &[u32], refused: bool) -> Option<String> {
        advice(NODE, its, &Account { name: "anna".into(), uid, here: here.into(), joined: joined.into() }, refused)
    }

    #[test]
    fn a_node_that_is_a_groups_is_said_to_be_and_how_to_join_it() {
        let said = said(0o20660, &[1000, 27], &[1000, 27], true).expect("she is not in it");
        assert_eq!(
            said.lines().collect::<Vec<_>>(),
            [
                "/dev/dri/renderD129 is for the group \"gpu\", and anna is not in it. To join it, once, with your password:",
                "    sudo usermod -aG gpu anna",
                "Then restart the computer: a login keeps the groups it began with.",
            ]
        );
    }

    #[test]
    fn one_that_is_only_lent_is_said_to_be() {
        // It works, as whoever installs the host sees: until they have gone.
        let said = said(0o20660, &[1000], &[1000], false).expect("it is lent to her");
        assert!(said.starts_with("That is only while you are logged in at this computer's own screen. /dev/dri/renderD129 is for the group \"gpu\""), "{said}");
        assert!(said.contains("\n    sudo usermod -aG gpu anna\n"), "{said}");
    }

    #[test]
    fn who_has_joined_the_group_is_only_told_to_restart() {
        for refused in [true, false] {
            let said = said(0o20660, &[1000], &[1000, 991], refused).expect("this login does not have it");
            assert!(said.contains("after this login began") && said.contains("Restart the computer"), "{said}");
            assert!(!said.contains("usermod"), "{said}");
        }
    }

    #[test]
    fn nothing_is_said_where_joining_a_group_would_not_help() {
        assert_eq!(said(0o20666, &[1000], &[1000], false), None, "it is everybody's");
        assert_eq!(said(0o20660, &[1000, 991], &[1000, 991], false), None, "she is in the group");
        assert_eq!(said(0o20600, &[1000], &[1000], true), None, "the group may not use it either");
        assert_eq!(said(0o20640, &[1000], &[1000], true), None, "nor draw with it");
        let node = |uid, gid, lent| Node { mode: 0o20660, uid, gid, group: "gpu".into(), lent };
        assert_eq!(said_of(&node(1000, 991, true), 1000, &[1000], &[1000], false), None, "it is her own");
        assert_eq!(said_of(&node(0, 991, true), 0, &[0], &[0], false), None, "she is root");
        assert_eq!(said_of(&node(0, 0, true), 1000, &[1000], &[1000], true), None, "it is root's group's");
        assert_eq!(said_of(&node(0, 991, false), 1000, &[1000], &[1000], false), None, "she is let in by a rule of this computer's");
    }

    /// **One that is lent after a host has started is heard of**: a node that is refused, and then is not, as when the
    /// system writes on it who has logged in; and one of a folder that is not there yet.
    #[test]
    fn one_that_is_lent_later_is_told_of() {
        use std::os::unix::fs::PermissionsExt;
        let readable = |awaited: &Awaited| {
            use std::os::fd::AsRawFd;
            let mut fd = libc::pollfd { fd: awaited.as_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // (Soon, and not at once: another test may be passing on what it has just read for both, of the one instance.)
            // SAFETY: one descriptor is asked about.
            unsafe { libc::poll(&mut fd, 1, 10_000) == 1 }
        };
        let place = crate::bus::played::Place::new("nodes");
        let (folder, node) = (place.0.join("dri"), place.0.join("dri/renderD128"));
        std::fs::create_dir_all(&place.0).unwrap();
        let mut awaited = Awaited::new(node.to_str().unwrap()).unwrap();
        // (What wakes it may be another test's, in the folders on the way: whether it is told is asked, not whether it is woken.)
        assert!(!awaited.is_there() && !awaited.told());
        // The driver comes late: the folder is made, and then the node, which is nobody's yet.
        std::fs::create_dir(&folder).unwrap();
        assert!(readable(&awaited) && !awaited.told());
        std::fs::write(&node, "").unwrap();
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0)).unwrap();
        assert!(readable(&awaited) && !awaited.told() && !awaited.is_there());
        // Something else there; and then it is lent.
        std::fs::write(folder.join("card0"), "").unwrap();
        assert!(!awaited.told());
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(readable(&awaited) && awaited.told());
    }

    #[test]
    fn it_is_read_from_the_node_and_the_account() {
        // Everybody's on every system; and one that is not there.
        for node in ["/dev/null", "/dev/dri/none"] {
            assert!(!refused(node) && to_have(node).is_empty());
        }
        assert_eq!(name_of_group(0).as_deref(), Some("root"));
        let account = Account::this().expect("somebody runs this");
        assert!(!account.name.is_empty() && !account.here.is_empty() && !account.joined.is_empty());
    }
}
