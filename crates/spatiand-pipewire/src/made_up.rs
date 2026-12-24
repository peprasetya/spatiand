//! A PipeWire of a test's own, for this crate's tests and those of the crates that use it (the feature `made-up`,
//! asked for among their dev-dependencies alone).
//!
//! It has no sound card, no session bus and, unless one is asked for, no session manager, and is in a folder of its own under
//! `XDG_RUNTIME_DIR`: whoever runs the tests has a PipeWire too, which is not to hear of them. A test is left out
//! where PipeWire is not installed.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::Once;
use std::time::{Duration, Instant};

use crate::Options;

/// How long a test waits for what ought to happen.
pub const LONG: Duration = Duration::from_secs(10);

/// A PipeWire with one output, "speaker", that nobody hears.
pub struct PipeWire {
    folder: PathBuf,
    program: Option<Child>,
    /// With its session manager, where it has one.
    managed: bool,
    manager: Option<Child>,
}

const SETTINGS: &str = include_str!("../made-up.conf");

impl PipeWire {
    /// None where there is none to start, which is said.
    pub fn made_up() -> Option<PipeWire> {
        PipeWire::made(false)
    }

    /// With a WirePlumber that joins streams to outputs as on a desktop, and has no sound card to look after. None, which
    /// is said, where that is not installed or is of before 0.5.
    pub fn managed() -> Option<PipeWire> {
        PipeWire::made(true)
    }

    fn made(managed: bool) -> Option<PipeWire> {
        if let Err(why) = crate::usable() {
            eprintln!("left out: {why}");
            return None;
        }
        // To the library this goes before what a connection says itself: the tests would be in somebody's PipeWire.
        static ELSEWHERE: Once = Once::new();
        if std::env::var_os("PIPEWIRE_REMOTE").is_some() {
            // SAFETY: before the first client of any test's. Nothing else here looks into the environment without
            // Rust's own lock.
            ELSEWHERE.call_once(|| unsafe { std::env::remove_var("PIPEWIRE_REMOTE") });
        }
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let under = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let folder = under.join(format!("spatiand-pipewire-{}-{}", std::process::id(), NUMBER.fetch_add(1, SeqCst)));
        std::fs::create_dir_all(&folder).expect("a folder of its own");
        // The session manager brings the metadata.
        let settings = if managed { SETTINGS.replace("    { factory = metadata args", "    #") } else { SETTINGS.into() };
        std::fs::write(folder.join("made-up.conf"), settings).expect("its settings");
        let mut made = PipeWire { folder, program: None, managed, manager: None };
        made.start().then_some(made)
    }

    pub fn start(&mut self) -> bool {
        self.program = self.run("pipewire").arg("-c").arg(self.folder.join("made-up.conf")).spawn().map_err(|e| eprintln!("left out: pipewire: {e}")).ok();
        self.program.is_some() && (!self.managed || self.start_manager())
    }

    fn start_manager(&mut self) -> bool {
        let until = Instant::now() + LONG;
        while !self.folder.join("pipewire-0").exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut manager = self.run("wireplumber");
        for of in ["HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_DATA_HOME"] {
            manager.env(of, &self.folder);
        }
        self.manager = manager.args(["-p", "policy"]).spawn().ok();
        while self.manager.as_mut().is_some_and(|manager| matches!(manager.try_wait(), Ok(None))) && Instant::now() < until {
            // It is at work once it has said which output is the default.
            let said = self.run("pw-metadata").args(["0", "default.audio.sink"]).stdout(Stdio::piped()).output();
            if said.is_ok_and(|said| String::from_utf8_lossy(&said.stdout).contains("speaker")) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        eprintln!("left out: there is no WirePlumber here that has the profile \"policy\"");
        false
    }

    /// As when its service is stopped: its socket has gone with it.
    pub fn stop(&mut self) {
        for mut program in self.manager.take().into_iter().chain(self.program.take()) {
            let _ = program.kill();
            let _ = program.wait();
        }
        for socket in ["pipewire-0", "pipewire-0-manager"] {
            let _ = std::fs::remove_file(self.folder.join(socket));
        }
    }

    /// One of its programs, which finds it and nothing else.
    pub fn run(&self, program: &str) -> Command {
        let mut run = Command::new(program);
        run.env("XDG_RUNTIME_DIR", &self.folder).env("PIPEWIRE_RUNTIME_DIR", &self.folder).env_remove("PIPEWIRE_REMOTE").env_remove("DBUS_SESSION_BUS_ADDRESS");
        run.stdin(Stdio::null()).stdout(Stdio::null());
        if std::env::var_os("PIPEWIRE_DEBUG").is_none() {
            run.stderr(Stdio::null());
        }
        // It goes with the test, however that ends.
        // SAFETY: a call that is allowed between the two.
        unsafe {
            run.pre_exec(|| match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            })
        };
        run
    }

    /// To be connected to it, and told of what is muted.
    pub fn options(&self) -> Options {
        let remote = self.folder.join("pipewire-0").to_str().expect("a plain path").to_string();
        Options {
            properties: vec![("remote.name".into(), remote), ("module.rt".into(), "false".into())],
            // The session manager says how a stream's ports are to be. Here there is none.
            streams: if self.managed { vec![] } else { vec![("adapter.auto-port-config".into(), "{ mode = dsp }".into())] },
            mutes: true,
            ..Options::default()
        }
    }

    /// Join them as the session manager would, once both are there.
    pub fn join(&self, from: &str, to: &str) {
        let until = Instant::now() + LONG;
        while !self.run("pw-link").args([from, to]).status().expect("pw-link").success() {
            assert!(Instant::now() < until, "{from} and {to} cannot be joined");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for PipeWire {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
