//! Each application's sound, caught on its own and sent to the session.
//!
//! An application launched here is given a sink of its own — `spatiand-host.<app>` — and told
//! to play into it, through the environment, the same way Spatiand routes a local app to its
//! window: `PULSE_SINK` for the many apps that speak PulseAudio (Chrome, Firefox, most games),
//! `PIPEWIRE_PROPS` for native PipeWire ones. Children inherit both, which is what catches a
//! browser's separate audio process.
//!
//! **The sink is `pw-record`.** A PipeWire capture stream that declares itself an
//! `Audio/Sink` *is* a sink: applications can pick it, and whatever they play into it comes
//! out of `pw-record` on standard output. So one small process per application is the whole
//! of the capture side, with nothing linked into the host and nothing to install on any
//! desktop that runs PipeWire. It lives as long as the host does, and goes when the host goes —
//! a sink left behind by a crash would be a device in the desktop's sound menu that plays into
//! nothing. See [`goes_with_the_host`].
//!
//! Silence is dropped here, so an app that is not playing costs nothing on the link.

use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use spatiand_platform::pipewire::raw;
use spatiand_stream::audio::{channels_for, frame_bytes, is_silent, positions, RATE};
use spatiand_stream::App;
use tokio::sync::mpsc::UnboundedSender;

use crate::net::ToSession;
use crate::portal::log_sparingly;

/// How long after it was made a sink is in the audio graph for the application that is to play into it. One that
/// looks for it sooner plays on this computer.
const UNTIL_THERE: Duration = Duration::from_millis(200);

/// Ten milliseconds of sound: what is read and sent at a time.
fn chunk_bytes(channels: u16) -> usize {
    (RATE as usize / 100) * frame_bytes(channels)
}

pub struct Sounds {
    out: UnboundedSender<ToSession>,
    attached: Arc<AtomicBool>,
    /// By catalogue id: whose it is, and its program.
    sinks: HashMap<String, (App, Child)>,
    /// Set once `pw-record` is found missing, so it is said once.
    unavailable: bool,
    /// `pw-record`.
    program: &'static str,
}

/// The sinks, by name, that are made again when they end: each has been read in the audio graph
/// since it was made, or PipeWire has been met since.
fn there() -> MutexGuard<'static, BTreeSet<String>> {
    static THERE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    THERE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A sink of ours has been read in the audio graph: by [`crate::route`], which reads the graph
/// for its own reasons.
pub fn in_the_graph(sink: &str) {
    there().insert(sink.to_string());
}

impl Sounds {
    pub fn new(out: UnboundedSender<ToSession>) -> Sounds {
        Sounds {
            out,
            attached: Arc::new(AtomicBool::new(false)),
            sinks: HashMap::new(),
            unavailable: false,
            program: "pw-record",
        }
    }

    /// A session came or went. Sound is only sent while one is here.
    pub fn set_attached(&self, attached: bool) {
        self.attached.store(attached, Ordering::Relaxed);
    }

    /// Make sure `app` has a sink. Where that has only just been made: when the application is to be
    /// started, so that the sink is there for it. Nobody waits for that here: this is the main loop.
    pub fn prepare(&mut self, app: &App) -> Option<Instant> {
        let alive = self
            .sinks
            .get_mut(&app.id)
            .is_some_and(|(_, child)| matches!(child.try_wait(), Ok(None)));
        if alive || self.unavailable {
            return None;
        }
        match self.start(app, &sink_name(&app.id)) {
            Ok(child) => {
                self.sinks.insert(app.id.clone(), (app.clone(), child));
                Some(Instant::now() + UNTIL_THERE)
            }
            Err(e) => {
                log::warn!(
                    "sound: could not start pw-record ({e}); applications here will play \
                     on this computer instead of in the headset"
                );
                self.unavailable = true;
                None
            }
        }
    }

    /// What to put in the environment of the application with this id so it plays into its sink. Empty
    /// when there is no way to catch its sound; it then plays wherever it would have.
    pub fn environment(&self, app: &str) -> Vec<(String, String)> {
        if self.unavailable || !self.sinks.contains_key(app) {
            return Vec::new();
        }
        let node = sink_name(app);
        vec![
            ("PULSE_SINK".into(), node.clone()),
            (
                "PIPEWIRE_PROPS".into(),
                format!("{{ target.object = \"{node}\" }}"),
            ),
        ]
    }

    /// Collect the sinks' programs that have ended, which would stay behind as zombies until their
    /// application was launched again, and make each sink again that was in the audio graph:
    /// PipeWire was restarted, and an application that runs on would play on this computer from
    /// then on, aloud. One that never was there is left, as the next would end as it did, until
    /// PipeWire is met.
    pub fn collect(&mut self) {
        let again = |(app, child): &mut (App, Child)| match child.try_wait() {
            Ok(None) => None,
            _ => there().remove(&sink_name(&app.id)).then(|| app.clone()),
        };
        for app in self.sinks.values_mut().filter_map(again).collect::<Vec<_>>() {
            match self.start(&app, &sink_name(&app.id)) {
                Ok(child) => {
                    self.sinks.insert(app.id.clone(), (app, child));
                }
                Err(e) => log::warn!("sound: could not make {}'s sink again ({e}); it will play on this computer", app.id),
            }
        }
    }

    /// PipeWire is there, and was not when [`crate::route`] last looked, or is another than was:
    /// each sink that has ended is made again, once, and so is one that is only on its way out for
    /// want of it. And its programs may be there where they were not.
    pub fn met(&mut self) {
        self.unavailable = false;
        there().extend(self.sinks.values().map(|(app, _)| sink_name(&app.id)));
        self.collect();
    }

    /// Which sink each application has, by catalogue id. What [`crate::route`] aims at.
    pub fn sinks(&self) -> std::collections::HashMap<String, String> {
        self.sinks
            .keys()
            .map(|app| (app.clone(), sink_name(app)))
            .collect()
    }

    fn start(&self, app: &App, node: &str) -> std::io::Result<Child> {
        let description = format!("{} (Spatiand)", app.name.replace('"', "'"));
        // As wide as the catalogue entry says, and stereo when it says nothing: an application
        // that mixes for however many speakers it is told about is given the speakers it was
        // asked to be, and the session places them. See `spatiand_stream::audio::channels_for`.
        let channels = channels_for(app.audio);
        let properties = format!(
            "{{ media.class = Audio/Sink node.name = \"{node}\" node.description = \
             \"{description}\" audio.position = [ {} ] }}",
            positions(channels)
        );
        let mut child = goes_with_the_host(&mut Command::new(self.program))
            .args(raw(self.program))
            .args([
                "--format",
                "s16",
                "--rate",
                &RATE.to_string(),
                "--channels",
                &channels.to_string(),
                "--latency",
                "10ms",
                "-P",
                &properties,
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdout = child.stdout.take().expect("piped");
        let out = self.out.clone();
        let attached = self.attached.clone();
        let id = app.id.clone();
        std::thread::Builder::new()
            .name(format!("sound-{id}"))
            .spawn(move || {
                let mut chunk = vec![0u8; chunk_bytes(channels)];
                loop {
                    if stdout.read_exact(&mut chunk).is_err() {
                        log_sparingly!(info, "sound: {id}'s sink has closed");
                        return;
                    }
                    if !attached.load(Ordering::Relaxed) || is_silent(&chunk) {
                        continue;
                    }
                    let sent = out.send(ToSession::Audio {
                        app: id.clone(),
                        channels,
                        pcm: chunk.clone(),
                    });
                    if sent.is_err() {
                        return;
                    }
                }
            })?;
        log_sparingly!(info, "sound: {} plays into {node}, {channels} channel(s)", app.id);
        Ok(child)
    }
}

impl Drop for Sounds {
    fn drop(&mut self) {
        for (_, child) in self.sinks.values_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Have a device's program go when the host goes, however that is: the kernel tells it to end once
/// the thread that started it has gone, which must be one that stays for as long as it is wanted.
///
/// That its pipe closes does not see to it. `pw-record` writes nothing while nothing plays into it,
/// and `pw-cat` never looks at what it reads while nobody records: each stayed in the desktop's
/// sound menu after a host that was killed, and the microphone after one that was only stopped.
pub fn goes_with_the_host(command: &mut Command) -> &mut Command {
    // SAFETY: one system call between fork and exec, on nothing but the new process.
    unsafe {
        command.pre_exec(|| match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        })
    }
}

/// The sink's name in the audio graph.
pub fn sink_name(app: &str) -> String {
    let safe: String = app
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    format!("spatiand-host.{safe}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_in_the_sound_menu_goes_with_the_host() {
        use std::os::unix::process::ExitStatusExt;
        // To the kernel it has gone when the thread that started the program has.
        let host = std::thread::spawn(|| goes_with_the_host(Command::new("sleep").arg("10")).spawn().unwrap());
        let how = host.join().unwrap().wait().unwrap();
        assert_eq!(how.signal(), Some(libc::SIGTERM), "{how}");
    }

    /// The sound of an application, its sink's program one that ends at once, whatever it is told,
    /// as `pw-record` does with no PipeWire; and what says which that is, once it has ended.
    fn with_a_sink_that_ends(app: &'static str) -> (Sounds, impl Fn(&Sounds) -> u32) {
        let (out, _session) = tokio::sync::mpsc::unbounded_channel();
        let mut sounds = Sounds::new(out);
        sounds.program = "true";
        assert!(sounds.environment(app).is_empty(), "it has no sink yet");
        let there = sounds.prepare(&App::new(app, app, "/bin/true")).expect("its sink has only just been made");
        assert!(there > Instant::now(), "the main loop has waited for the sink");
        assert_eq!(sounds.environment(app)[0], ("PULSE_SINK".into(), format!("spatiand-host.{app}")));
        let ended = move |sounds: &Sounds| {
            let pid = sounds.sinks[app].1.id();
            // SAFETY: waits for this test's own child to end, and leaves it to be collected.
            unsafe { libc::waitid(libc::P_PID, pid, &mut std::mem::zeroed(), libc::WEXITED | libc::WNOWAIT) };
            pid
        };
        (sounds, ended)
    }

    #[test]
    fn a_sink_that_ended_is_collected_and_made_again_if_it_was_there() {
        let (mut sounds, ended) = with_a_sink_that_ends("ends");
        let first = ended(&sounds);
        assert!(std::path::Path::new(&format!("/proc/{first}")).exists());
        sounds.collect();
        assert!(!std::path::Path::new(&format!("/proc/{first}")).exists(), "it stayed behind");
        assert_eq!(ended(&sounds), first, "one that never was in the graph is made again");
        // PipeWire was there, and is restarted: the application still runs, and is to be heard in the headset.
        in_the_graph("spatiand-host.ends");
        sounds.collect();
        let second = ended(&sounds);
        assert_ne!(second, first, "one that was in the graph is not made again");
        sounds.collect();
        assert_eq!(ended(&sounds), second, "the next, which never was, is made again");
        // Asked for again, it is.
        let ends = App::new("ends", "Ends", "/bin/true");
        assert!(sounds.prepare(&ends).is_some());
        // Where there is no such program the application is started at once, and plays here.
        sounds.program = "/there/is/none";
        ended(&sounds);
        assert_eq!((sounds.prepare(&ends), sounds.environment("ends")), (None, Vec::new()));
    }

    #[test]
    fn a_sink_that_never_was_there_is_tried_once_more_for_each_pipewire_that_is_met() {
        let (mut sounds, ended) = with_a_sink_that_ends("early");
        let mut last = ended(&sounds);
        for _ in 0..3 {
            sounds.met();
            let next = ended(&sounds);
            assert_ne!(next, last, "not tried");
            assert_eq!(sounds.environment("early").len(), 2, "its application, whose start is put off, is not to play into it");
            sounds.collect();
            assert_eq!(ended(&sounds), next, "tried more than once");
            last = next;
        }
        // One that is still on its way out when PipeWire is met, for want of one.
        let mut on_its_way = Command::new("cat").stdin(Stdio::piped()).spawn().expect("cat");
        let (too_early, end) = (on_its_way.id(), on_its_way.stdin.take());
        sounds.sinks.get_mut("early").expect("it is there").1 = on_its_way;
        sounds.met();
        drop(end);
        assert_eq!(ended(&sounds), too_early);
        sounds.collect();
        assert_ne!(ended(&sounds), too_early, "not tried");
    }

    #[test]
    fn a_sink_is_made_by_a_pw_record_of_before_pipewire_1_4() {
        // As Ubuntu 24.04 and Debian 12 have it: it ends at an option it does not know, `--raw` too.
        let older = std::env::temp_dir().join(format!("spatiand-host-older-pw-record-{}", std::process::id()));
        crate::apps::stand_in(&older, "#!/bin/sh\nfor word; do case $word in --raw) exit 1;; --version) exit 0;; esac; done\nexec sleep 30\n");
        let (mut sounds, _) = with_a_sink_that_ends("before-it");
        sounds.program = Box::leak(older.display().to_string().into_boxed_str());
        assert!(sounds.prepare(&App::new("older", "Older", "/bin/true")).is_some());
        let sink = &mut sounds.sinks.get_mut("older").expect("it is there").1;
        assert!(matches!(sink.try_wait(), Ok(None)), "it has ended");
        let _ = std::fs::remove_file(older);
    }

    #[test]
    fn applications_are_given_sinks_once_pw_record_is_there() {
        let (mut sounds, _) = with_a_sink_that_ends("before");
        let next = App::new("next", "Next", "/bin/true");
        sounds.program = "/nowhere/pw-record";
        assert_eq!((sounds.prepare(&next), sounds.environment("next")), (None, vec![]));
        // PipeWire is installed, and is there.
        sounds.program = "true";
        sounds.met();
        assert!(sounds.prepare(&next).is_some());
        assert_eq!(sounds.environment("next").len(), 2);
    }
}
