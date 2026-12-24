//! A PipeWire of a test's own, for this crate's tests and those of the crates that use it (the feature `made-up`,
//! asked for among their dev-dependencies alone).
//!
//! It has no sound card, no session bus and no session manager, and is in a folder of its own under
//! `XDG_RUNTIME_DIR`: whoever runs the tests has a PipeWire too, which is not to hear of them. A test is left out
//! where PipeWire is not installed.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::{Duration, Instant};

use crate::Options;

/// How long a test waits for what ought to happen.
pub const LONG: Duration = Duration::from_secs(10);

/// A PipeWire with one output, "speaker", that nobody hears.
pub struct PipeWire {
    folder: PathBuf,
    program: Option<Child>,
}

const SETTINGS: &str = r#"
context.properties = {
    core.daemon = true
    core.name = pipewire-0
    support.dbus = false
    module.rt = false
    default.clock.rate = 48000
    default.clock.quantum = 512
    default.clock.min-quantum = 64
}
context.spa-libs = {
    audio.convert.* = audioconvert/libspa-audioconvert
    support.* = support/libspa-support
}
context.modules = [
    { name = libpipewire-module-protocol-native }
    { name = libpipewire-module-access }
    { name = libpipewire-module-metadata }
    { name = libpipewire-module-spa-node-factory }
    { name = libpipewire-module-client-node }
    { name = libpipewire-module-adapter }
    { name = libpipewire-module-link-factory }
]
context.objects = [
    { factory = metadata args = { metadata.name = default } }
    { factory = spa-node-factory args = {
        factory.name = support.node.driver  node.name = Dummy-Driver  node.group = pipewire.dummy
        node.sync-group = sync.dummy  priority.driver = 200000 } }
    { factory = adapter args = {
        factory.name = support.null-audio-sink  node.name = speaker  media.class = Audio/Sink
        audio.position = [ FL FR ]  adapter.auto-port-config = { mode = dsp monitor = true } } }
]
"#;

impl PipeWire {
    /// None where there is none to start, which is said.
    pub fn made_up() -> Option<PipeWire> {
        if let Err(why) = crate::usable() {
            eprintln!("left out: {why}");
            return None;
        }
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let under = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let folder = under.join(format!("spatiand-pipewire-{}-{}", std::process::id(), NUMBER.fetch_add(1, SeqCst)));
        std::fs::create_dir_all(&folder).expect("a folder of its own");
        std::fs::write(folder.join("made-up.conf"), SETTINGS).expect("its settings");
        let mut made = PipeWire { folder, program: None };
        made.start().then_some(made)
    }

    pub fn start(&mut self) -> bool {
        self.program = self.run("pipewire").arg("-c").arg(self.folder.join("made-up.conf")).spawn().map_err(|e| eprintln!("left out: pipewire: {e}")).ok();
        self.program.is_some()
    }

    /// As when its service is stopped: its socket has gone with it.
    pub fn stop(&mut self) {
        if let Some(mut program) = self.program.take() {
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
            streams: vec![("adapter.auto-port-config".into(), "{ mode = dsp }".into())],
            mutes: true,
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
