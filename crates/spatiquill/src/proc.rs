//! What a tab is doing, for its name on the bar: the program in front, or, when that is the
//! shell, the folder it is in.

/// The process group in front on the terminal `master`.
fn foreground(master: i32) -> Option<i32> {
    let group = unsafe { libc::tcgetpgrp(master) };
    (group > 0).then_some(group)
}

#[cfg(target_os = "macos")]
fn name_of(pid: i32) -> Option<String> {
    let mut buffer = [0u8; 4096];
    let n = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr() as *mut _, buffer.len() as u32) };
    if n <= 0 {
        return None;
    }
    let path = String::from_utf8_lossy(&buffer[..n as usize]).into_owned();
    path.rsplit('/').next().map(str::to_string)
}

#[cfg(not(target_os = "macos"))]
fn name_of(pid: i32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_string())
}

#[cfg(target_os = "macos")]
fn folder_of(pid: i32) -> Option<std::path::PathBuf> {
    // proc_pidinfo(PROC_PIDVNODEPATHINFO): the current directory's vnode path comes first
    // after a vnode_info_path's 152-byte vnode_info.
    const PROC_PIDVNODEPATHINFO: i32 = 9;
    let mut info = vec![0u8; 2352];
    let n = unsafe { libc::proc_pidinfo(pid, PROC_PIDVNODEPATHINFO, 0, info.as_mut_ptr() as *mut _, info.len() as i32) };
    if n <= 0 {
        return None;
    }
    let path = &info[152..152 + 1024];
    let end = path.iter().position(|&b| b == 0).unwrap_or(path.len());
    Some(std::path::PathBuf::from(String::from_utf8_lossy(&path[..end]).into_owned()))
}

#[cfg(not(target_os = "macos"))]
fn folder_of(pid: i32) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// The bytes the terminal's driver acts on itself, as it is set now, rather than hand them to
/// the program reading: the ones that make a signal (interrupt, quit, suspend) while it makes
/// signals, and the ones that stop and start output while it does that. Read off the terminal
/// each time, since `stty` and every program change them. For a paste, which leaves them out
/// between its brackets (`keys::paste_bytes`).
pub fn acted_on(master: i32) -> Vec<u8> {
    // SAFETY: tcgetattr fills the whole of what it is given, or says it did not.
    let mut set: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(master, &mut set) } != 0 {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    if set.c_lflag & libc::ISIG != 0 {
        bytes.extend([set.c_cc[libc::VINTR], set.c_cc[libc::VQUIT], set.c_cc[libc::VSUSP]]);
        // The second suspend (Control-Y), which only these systems' drivers have.
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
        bytes.push(set.c_cc[libc::VDSUSP]);
    }
    if set.c_iflag & libc::IXON != 0 {
        bytes.extend([set.c_cc[libc::VSTOP], set.c_cc[libc::VSTART]]);
    }
    // A character switched off is this value (none on Linux, 255 on a Mac), not a byte to drop.
    bytes.retain(|&b| b != libc::_POSIX_VDISABLE);
    bytes
}

const SHELLS: &[&str] = &["zsh", "bash", "sh", "fish", "dash", "ksh", "tcsh", "csh", "ash", "nu", "login", "mksh"];

/// The shell this person's terminals start, by its program's name: `$SHELL`'s, or the one their
/// account names. A shell the list above does not have (xonsh, elvish, pwsh) is a shell here all
/// the same: without this every close asked "xonsh is still running", and the tab was named
/// after the shell rather than the folder it is in.
fn own_shell() -> Option<&'static str> {
    static OWN: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    OWN.get_or_init(|| Some(shell_path()?.file_name()?.to_string_lossy().into_owned())).as_deref()
}

/// That shell's program: `$SHELL`, or the account's.
fn shell_path() -> Option<std::path::PathBuf> {
    std::env::var_os("SHELL").filter(|s| !s.is_empty()).map(std::path::PathBuf::from).or_else(account_shell)
}

/// That shell, if it cannot be started: a path with no program at it any more (one that was
/// removed, or on a disk that is not there). A name alone is looked for on the `PATH`, by
/// whoever starts it.
pub fn missing_shell() -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    shell_path().filter(|path| {
        let runs = std::ffi::CString::new(path.as_os_str().as_bytes()).is_ok_and(|p| unsafe { libc::access(p.as_ptr(), libc::X_OK) } == 0);
        path.as_os_str().as_bytes().contains(&b'/') && !(path.is_file() && runs)
    })
}

/// The shell the account names, where the environment names none.
fn account_shell() -> Option<std::path::PathBuf> {
    // SAFETY: getpwuid's answer is read at once, before anything else here could ask again.
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        if entry.is_null() || (*entry).pw_shell.is_null() {
            return None;
        }
        let shell = std::ffi::CStr::from_ptr((*entry).pw_shell).to_bytes();
        (!shell.is_empty()).then(|| std::path::PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(shell)))
    }
}

/// Whether a process by this name is a shell: one of those known, or this person's own. `own`
/// is that shell's name. The kernel keeps fifteen bytes of a name, so a longer shell's is known
/// by its beginning.
fn is_shell(name: &str, own: Option<&str>) -> bool {
    SHELLS.contains(&name) || own.is_some_and(|own| !name.is_empty() && (name == own || (name.len() == 15 && own.starts_with(name))))
}

/// The most names of a folder told to the room's dictation, and the most of its entries read
/// to find them (a folder of a million hidden files is not read to its end).
pub const NAMES_MOST: usize = 150;
const ENTRIES_MOST: usize = 4096;

/// The names in a folder for the room's dictation to lean towards: not the hidden ones, in
/// order, [`NAMES_MOST`] at most. Reads the folder, which on a mount that has stopped answering
/// does not come back: called from a thread that can be left waiting.
pub fn names_in(folder: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut names: Vec<String> = entries.take(ENTRIES_MOST).flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).take(NAMES_MOST).collect();
    names.sort();
    names
}

/// The folder of what is in front on the terminal, or of the shell.
pub fn folder(master: i32, shell: i32) -> Option<std::path::PathBuf> {
    foreground(master).and_then(folder_of).or_else(|| folder_of(shell))
}

/// A tab's name: the program in front, or the shell's folder, the home folder as `~`.
pub fn describe(master: i32, shell: i32) -> String {
    let front = foreground(master).unwrap_or(shell);
    let name = name_of(front).unwrap_or_default();
    let name = name.trim_start_matches('-').to_string();
    if !name.is_empty() && !is_shell(&name, own_shell()) {
        // tmux names its client "tmux: client (/tmp/...)": the tab is named tmux.
        return known(&name, NOT_ASKED_FOR).unwrap_or(&name).to_string();
    }
    // The shell is in front: where it is. Its own folder, which `login` does not share.
    let folder = folder_of(front).or_else(|| folder_of(shell));
    let Some(folder) = folder else { return name };
    // The home as the kernel names a folder, with no link in it: on a Mac a home under /var is
    // /private/var to the kernel, and was named by its last part instead of `~`.
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let real = home.as_deref().and_then(|h| std::fs::canonicalize(h).ok());
    if home.as_deref() == Some(folder.as_path()) || real.as_deref() == Some(folder.as_path()) {
        return "~".to_string();
    }
    folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| folder.display().to_string())
}

/// The processes whose parent is `pid`.
#[cfg(target_os = "macos")]
fn children(pid: i32) -> Vec<i32> {
    let mut pids = vec![0i32; 256];
    let n = unsafe { libc::proc_listchildpids(pid, pids.as_mut_ptr() as *mut _, (pids.len() * std::mem::size_of::<i32>()) as i32) };
    pids.truncate(n.max(0) as usize);
    pids.retain(|&p| p > 0);
    pids
}

/// The processes whose parent is `pid`: each process's parent is the fourth field of its
/// `stat`, after the name in brackets (which can hold anything, brackets too).
#[cfg(not(target_os = "macos"))]
fn children(pid: i32) -> Vec<i32> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|&child| {
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{child}/stat")) else { return false };
            let after = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
            after.split_whitespace().nth(1).and_then(|p| p.parse::<i32>().ok()) == Some(pid)
        })
        .collect()
}

/// What runs under a shell and is not a reason to ask before closing it: a multiplexer's
/// client, whose session goes on without it (as Terminal on a Mac has it), and a prompt's own
/// helper.
const NOT_ASKED_FOR: &[&str] = &["tmux", "screen", "gitstatusd"];

/// Which of `names` a process's name is: the name itself, or one it starts with and goes on
/// from after something that is not a letter or digit -- tmux's client calls itself "tmux:
/// client (/tmp/...)", and the kernel's 15 bytes make gitstatusd-linux-x86_64
/// "gitstatusd-linu".
fn known<'a>(name: &str, names: &[&'a str]) -> Option<&'a str> {
    names.iter().copied().find(|n| name.strip_prefix(n).is_some_and(|rest| rest.chars().next().is_none_or(|c| !c.is_alphanumeric())))
}

/// The programs running in a tab beyond its idle shell, by name -- what closing the tab
/// would end. `tab` is the tab's own process (`spatiquill --tab`), whose child is the shell,
/// or on a Mac `login` and the shell under it. Empty when the shell waits at its prompt.
pub fn running(tab: i32) -> Vec<String> {
    let mut names = Vec::new();
    for top in children(tab) {
        let mut shell = top;
        if name_of(shell).as_deref() == Some("login") {
            if let [only] = children(shell)[..] {
                shell = only;
            }
        }
        let name = name_of(shell).unwrap_or_default().trim_start_matches('-').to_string();
        // The shell replaced by a program (`exec`), or something that is no shell at all.
        if !name.is_empty() && !is_shell(&name, own_shell()) {
            names.push(name);
            continue;
        }
        for child in children(shell) {
            let name = name_of(child).unwrap_or_default();
            if !name.is_empty() && known(&name, NOT_ASKED_FOR).is_none() {
                names.push(name);
            }
        }
    }
    names
}

/// Names as a sentence's list: "sleep", "sleep and vim", "sleep, vim and 2 more".
pub fn listed(names: &[String]) -> String {
    let mut unique: Vec<&str> = Vec::new();
    for n in names {
        if !unique.contains(&n.as_str()) {
            unique.push(n);
        }
    }
    match unique.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_runs_under_a_shell_is_found() {
        // A shell of our own, at its prompt, and then with a program running in it.
        let me = std::process::id() as i32;
        let mut idle = std::process::Command::new("sh").arg("-c").arg("read x").stdin(std::process::Stdio::piped()).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(children(me).contains(&(idle.id() as i32)));
        assert!(children(idle.id() as i32).is_empty());
        let _ = idle.kill();
        let _ = idle.wait();
        let mut busy = std::process::Command::new("sh").arg("-c").arg("sleep 30; true").spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let pids = children(busy.id() as i32);
        let under: Vec<String> = pids.iter().copied().filter_map(name_of).collect();
        for pid in pids {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        assert_eq!(under, vec!["sleep".to_string()]);
        let _ = busy.kill();
        let _ = busy.wait();
    }

    #[test]
    fn helpers_are_known_by_the_names_they_take() {
        assert_eq!(known("tmux", NOT_ASKED_FOR), Some("tmux"));
        assert_eq!(known("tmux: client (/", NOT_ASKED_FOR), Some("tmux"));
        assert_eq!(known("gitstatusd-linu", NOT_ASKED_FOR), Some("gitstatusd"));
        assert_eq!(known("screen", NOT_ASKED_FOR), Some("screen"));
        // Another program whose name starts the same is another program.
        assert_eq!(known("tmuxinator", NOT_ASKED_FOR), None);
        assert_eq!(known("screenfetch", NOT_ASKED_FOR), None);
        assert_eq!(known("vim", NOT_ASKED_FOR), None);
    }

    #[test]
    fn what_the_terminals_driver_acts_on_is_read_off_it() {
        let (mut master, mut slave) = (0, 0);
        assert_eq!(unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) }, 0);
        // As a terminal starts: Control-C, Control-\, Control-Z, Control-S and Control-Q.
        let bytes = acted_on(master);
        for b in [0x03, 0x1c, 0x1a, 0x13, 0x11] {
            assert!(bytes.contains(&b), "{b:#x} of {bytes:x?}");
        }
        assert!(!bytes.contains(&b'a') && !bytes.contains(&0x0d));
        // As `stty intr x -ixon` leaves it, and then as a program reading raw does.
        let mut set: libc::termios = unsafe { std::mem::zeroed() };
        unsafe { libc::tcgetattr(slave, &mut set) };
        set.c_cc[libc::VINTR] = b'x';
        set.c_iflag &= !libc::IXON;
        unsafe { libc::tcsetattr(slave, libc::TCSANOW, &set) };
        let bytes = acted_on(master);
        assert!(bytes.contains(&b'x') && !bytes.contains(&0x03) && !bytes.contains(&0x13), "{bytes:x?}");
        set.c_lflag &= !libc::ISIG;
        unsafe { libc::tcsetattr(slave, libc::TCSANOW, &set) };
        assert!(acted_on(master).is_empty());
        unsafe {
            libc::close(master);
            libc::close(slave);
        }
        assert!(acted_on(-1).is_empty());
    }

    #[test]
    fn a_persons_own_shell_is_a_shell() {
        assert!(is_shell("zsh", None));
        assert!(is_shell("csh", None) && is_shell("ash", None) && is_shell("login", None));
        assert!(!is_shell("xonsh", None));
        assert!(is_shell("xonsh", Some("xonsh")));
        assert!(!is_shell("vim", Some("xonsh")));
        // A name longer than the kernel keeps: known by its first fifteen bytes, and only then.
        assert!(is_shell("my-very-long-sh", Some("my-very-long-shell")));
        assert!(!is_shell("my", Some("my-very-long-shell")));
        assert!(!is_shell("", Some("xonsh")));
    }

    #[test]
    fn a_folders_names_are_the_ones_on_show_in_order_and_not_without_end() {
        let folder = std::env::temp_dir().join(format!("spatiquill-names-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("src")).unwrap();
        for name in ["b.txt", ".hidden", "a.txt"] {
            std::fs::write(folder.join(name), b"").unwrap();
        }
        assert_eq!(names_in(&folder), ["a.txt", "b.txt", "src"]);
        for n in 0..NAMES_MOST + 20 {
            std::fs::write(folder.join(format!("file-{n:04}")), b"").unwrap();
        }
        assert_eq!(names_in(&folder).len(), NAMES_MOST);
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(names_in(&folder).is_empty());
    }

    #[test]
    fn names_read_as_a_list() {
        let n = |v: &[&str]| listed(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(n(&["sleep"]), "sleep");
        assert_eq!(n(&["sleep", "sleep"]), "sleep");
        assert_eq!(n(&["sleep", "vim"]), "sleep and vim");
        assert_eq!(n(&["sleep", "vim", "top", "less"]), "sleep, vim and 2 more");
    }
}
