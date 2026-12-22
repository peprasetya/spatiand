//! Starting a program without copying the process that starts it: Android's.
//!
//! `fork` copies the map of all the caller's memory, and until it has, every other thread of the
//! caller waits at its next write. In the room on the Beam Pro the sound's thread stood still for
//! 20 ms of that, with 8 ms of sound in hand: it ran out five to nine times at every start of an
//! application (measured 2026-12-23; not once since). Rust's `Command` spares Linux and the Mac
//! that, with the system's `posix_spawn`, and forks on Android. So here is Android's
//! `posix_spawn`, told to use `vfork`: only the calling thread waits, until the program has been
//! opened -- 1.5 ms for SpatiQuill.
//!
//! What a start here means is what [`Command`] means by it: this process's environment with the
//! command's changes, no signal blocked and `SIGPIPE` as it is by default.

use std::collections::BTreeMap;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus};

// The tests are of the code Android runs, on Linux, whose libc has the same calls.
#[cfg(not(target_os = "android"))]
use libc as sys;

/// bionic's own, in every version from 28 on; the libc crate has their types and not them.
#[cfg(target_os = "android")]
mod sys {
    use libc::{c_char, c_int, c_short, mode_t, pid_t, posix_spawn_file_actions_t, posix_spawnattr_t, sigset_t};

    unsafe extern "C" {
        pub fn posix_spawnp(
            pid: *mut pid_t,
            file: *const c_char,
            actions: *const posix_spawn_file_actions_t,
            attributes: *const posix_spawnattr_t,
            argv: *const *mut c_char,
            envp: *const *mut c_char,
        ) -> c_int;
        pub fn posix_spawnattr_init(attributes: *mut posix_spawnattr_t) -> c_int;
        pub fn posix_spawnattr_destroy(attributes: *mut posix_spawnattr_t) -> c_int;
        pub fn posix_spawnattr_setflags(attributes: *mut posix_spawnattr_t, flags: c_short) -> c_int;
        pub fn posix_spawnattr_setsigdefault(attributes: *mut posix_spawnattr_t, set: *const sigset_t) -> c_int;
        pub fn posix_spawnattr_setsigmask(attributes: *mut posix_spawnattr_t, set: *const sigset_t) -> c_int;
        pub fn posix_spawn_file_actions_init(actions: *mut posix_spawn_file_actions_t) -> c_int;
        pub fn posix_spawn_file_actions_destroy(actions: *mut posix_spawn_file_actions_t) -> c_int;
        pub fn posix_spawn_file_actions_addopen(
            actions: *mut posix_spawn_file_actions_t,
            fd: c_int,
            path: *const c_char,
            flags: c_int,
            mode: mode_t,
        ) -> c_int;
        pub fn posix_spawn_file_actions_adddup2(actions: *mut posix_spawn_file_actions_t, fd: c_int, to: c_int) -> c_int;
    }
}

/// A program started here: as much of `std::process::Child` as the launcher uses.
#[derive(Debug)]
pub struct Started(libc::pid_t);

impl Started {
    pub fn id(&self) -> u32 {
        self.0 as u32
    }

    /// Wait for it to end, which also lets its process id go.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        let mut status = 0;
        while unsafe { libc::waitpid(self.0, &mut status, 0) } == -1 {
            let why = io::Error::last_os_error();
            if why.kind() != io::ErrorKind::Interrupted {
                return Err(why);
            }
        }
        Ok(ExitStatus::from_raw(status))
    }
}

/// Start what `command` says, with nothing to read and what it says going to `log`.
pub fn start(command: &mut Command, log: Option<&File>) -> io::Result<Started> {
    // Looked for beforehand: a program that cannot be run is not told by Android's call, whose
    // child just ends with 127.
    let program = found(command.get_program())?;
    let args = std::iter::once(command.get_program()).chain(command.get_args()).map(|a| text(a.as_bytes())).collect::<io::Result<Vec<_>>>()?;
    let mut said: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => said.insert(name.into(), value.into()),
            None => said.remove(name),
        };
    }
    let environment = said.iter().map(|(name, value)| text(&[name.as_bytes(), b"=", value.as_bytes()].concat())).collect::<io::Result<Vec<_>>>()?;

    let mut actions = Actions::new()?;
    actions.open(libc::STDIN_FILENO, libc::O_RDONLY)?;
    for fd in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        match log {
            Some(log) => actions.copy(log, fd)?,
            None => actions.open(fd, libc::O_WRONLY)?,
        }
    }
    let attributes = Attributes::new()?;
    let mut pid = 0;
    checked(unsafe {
        sys::posix_spawnp(&mut pid, program.as_ptr(), actions.0.as_ptr(), attributes.0.as_ptr(), pointers(&args).as_ptr(), pointers(&environment).as_ptr())
    })?;
    Ok(Started(pid))
}

/// The file to run: `program` where that is a path, or the first on the `PATH` of that name.
fn found(program: &OsStr) -> io::Result<CString> {
    let runs = |path: &CStr| match unsafe { libc::access(path.as_ptr(), libc::X_OK) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    };
    if program.as_bytes().contains(&b'/') {
        let path = text(program.as_bytes())?;
        return runs(&path).map(|()| path);
    }
    let folders = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&folders)
        .filter_map(|folder| text(folder.join(program).as_os_str().as_bytes()).ok())
        .find(|path| runs(path).is_ok())
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}

fn text(bytes: &[u8]) -> io::Result<CString> {
    CString::new(bytes).map_err(|_| io::ErrorKind::InvalidInput.into())
}

/// As the call takes a list: pointers into it, and a null at its end. It writes to none of them.
fn pointers(list: &[CString]) -> Vec<*mut libc::c_char> {
    list.iter().map(|t| t.as_ptr() as *mut _).chain([std::ptr::null_mut()]).collect()
}

/// These calls give the error itself, not through `errno`.
fn checked(error: libc::c_int) -> io::Result<()> {
    if error == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(error)) }
}

/// What the child does with its files before it becomes the program.
struct Actions(MaybeUninit<libc::posix_spawn_file_actions_t>);

impl Actions {
    fn new() -> io::Result<Actions> {
        let mut actions = MaybeUninit::uninit();
        checked(unsafe { sys::posix_spawn_file_actions_init(actions.as_mut_ptr()) })?;
        Ok(Actions(actions))
    }

    /// `/dev/null` as this one of its files.
    fn open(&mut self, fd: libc::c_int, flags: libc::c_int) -> io::Result<()> {
        checked(unsafe { sys::posix_spawn_file_actions_addopen(self.0.as_mut_ptr(), fd, c"/dev/null".as_ptr(), flags, 0) })
    }

    /// `file` as this one of its files.
    fn copy(&mut self, file: &File, fd: libc::c_int) -> io::Result<()> {
        checked(unsafe { sys::posix_spawn_file_actions_adddup2(self.0.as_mut_ptr(), file.as_raw_fd(), fd) })
    }
}

impl Drop for Actions {
    fn drop(&mut self) {
        unsafe { sys::posix_spawn_file_actions_destroy(self.0.as_mut_ptr()) };
    }
}

/// How the child is made, and its signals.
struct Attributes(MaybeUninit<libc::posix_spawnattr_t>);

impl Attributes {
    fn new() -> io::Result<Attributes> {
        let mut attributes = MaybeUninit::uninit();
        checked(unsafe { sys::posix_spawnattr_init(attributes.as_mut_ptr()) })?;
        let mut attributes = Attributes(attributes);
        let to = attributes.0.as_mut_ptr();
        unsafe {
            let mut signals = MaybeUninit::uninit();
            libc::sigemptyset(signals.as_mut_ptr());
            checked(sys::posix_spawnattr_setsigmask(to, signals.as_ptr()))?;
            // Rust has a process ignore it, and that would go on to the program.
            libc::sigaddset(signals.as_mut_ptr(), libc::SIGPIPE);
            checked(sys::posix_spawnattr_setsigdefault(to, signals.as_ptr()))?;
            let flags = libc::POSIX_SPAWN_SETSIGMASK as libc::c_int | libc::POSIX_SPAWN_SETSIGDEF as libc::c_int | libc::POSIX_SPAWN_USEVFORK as libc::c_int;
            checked(sys::posix_spawnattr_setflags(to, flags as libc::c_short))?;
        }
        Ok(attributes)
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { sys::posix_spawnattr_destroy(self.0.as_mut_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shell's run of `line`, and what it left in its log.
    fn ran(command: &mut Command) -> (ExitStatus, String) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("spatiand-spawn-{}-{n}", std::process::id()));
        let log = File::create(&path).unwrap();
        let status = start(command, Some(&log)).unwrap().wait().unwrap();
        let said = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        (status, said)
    }

    #[test]
    fn a_program_has_its_arguments_its_environment_and_the_log() {
        let mut command = Command::new("sh");
        command.args(["-c", "echo \"$0|$1|$SPATIAND_SPAWN|${CARGO_MANIFEST_DIR-none}|$HOME\"; echo aloud >&2; cat; exit 3", "zero", "one two"]);
        command.env("SPATIAND_SPAWN", "a=b c").env_remove("CARGO_MANIFEST_DIR");
        let (status, said) = ran(&mut command);
        assert_eq!(said, format!("zero|one two|a=b c|none|{}\naloud\n", std::env::var("HOME").unwrap_or_default()));
        assert_eq!(status.code(), Some(3));
    }

    /// Rust ignores `SIGPIPE`, and a program that inherits that writes on into a closed pipe.
    #[test]
    fn its_signals_are_as_by_default() {
        let (status, _) = ran(Command::new("sh").args(["-c", "kill -PIPE $$; exit 0"]));
        assert_eq!(status.signal(), Some(libc::SIGPIPE));
        let (_, said) = ran(Command::new("sh").args(["-c", "grep SigBlk /proc/$$/status"]));
        assert_eq!(said.trim_start_matches("SigBlk:").trim().trim_start_matches('0'), "");
    }

    #[test]
    fn one_that_cannot_be_run_is_said_at_once() {
        let kind = |program: &str| start(&mut Command::new(program), None).unwrap_err().kind();
        assert_eq!(kind("/no/such/program"), io::ErrorKind::NotFound);
        assert_eq!(kind("no-such-program-anywhere"), io::ErrorKind::NotFound);
        assert_eq!(kind("/etc/passwd"), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn with_no_log_it_runs_all_the_same() {
        let mut started = start(Command::new("sh").args(["-c", "echo gone && echo gone >&2"]), None).unwrap();
        assert_ne!(started.id(), std::process::id());
        assert!(started.wait().unwrap().success());
    }
}
