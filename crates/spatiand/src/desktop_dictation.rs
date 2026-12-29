//! Dictation on the Deck's desktop, with no room: `spatiand --dictation-service`, switched on and
//! off from the desktop's menu (`tools/install-desktop-apps.sh`). While it runs the microphone is
//! open and what is said is typed into the front window. A terminal's words wait on a notification,
//! as they wait on the room's card. Ends when the desktop's compositor does.
//!
//! What is heard goes to the text field in front as text, accents and all, through Spatiand's
//! input method ([`crate::input_method`]), which KWin runs as Plasma's. Where no field takes it
//! -- an X11 program, a window with no text input, another input method chosen in Plasma's
//! settings -- it is typed as keys: Plasma lets no ordinary program type into other windows, so
//! the keys come from a keyboard of its own on uinput, which SteamOS lets the desktop's user
//! make; its keys are read through the layout set in Plasma, and are chosen as for US. The front
//! window is had from a KWin script,
//! whose only way out is D-Bus: it calls the bus itself with a name nothing answers, and
//! `dbus-monitor` here reads the call.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use spatiand_shell::keyboard as kb;
use spatiand_voice::Description;

use crate::dictate::{self, Asked, Said};

const SCRIPT: &str = r#"function tell(w) {
    if (w) callDBus("org.freedesktop.DBus", "/", "id.prasetya.spatiand.Dictation", "Focus",
                    String(w.resourceClass), String(w.caption), String(w.internalId));
}
workspace.windowActivated.connect(tell);
tell(workspace.activeWindow);
"#;
const SCRIPT_NAME: &str = "spatiand-dictation";

pub fn run() -> Result<(), String> {
    let desktop = crate::spatikey::desktop_connection()?;
    let keyboard = Arc::new(Mutex::new(Typist::default()));
    let (ask, asked) = mpsc::channel();
    let front = Arc::new(AtomicU64::new(0));
    follow_the_front_window(ask.clone(), front.clone())?;
    let _ = ask.send(Asked::Listen(true));
    std::thread::spawn(move || {
        let offer = |heading: &'static str, words: String, ask: Box<dyn Fn(&str, &str) -> bool + Send>| {
            let (keyboard, front) = (keyboard.clone(), front.clone());
            std::thread::spawn(move || {
                if agreed(heading, &words, || front.load(Ordering::Relaxed), ask) {
                    keyboard.lock().unwrap().type_text(&words);
                }
            });
        };
        let maybe_noise = Passing::default();
        dictate::on_a_desktop(asked, |said| match said {
            Said::Text(words) => {
                maybe_noise.withdraw();
                keyboard.lock().unwrap().type_text(&words);
            }
            Said::Review(words) => {
                maybe_noise.withdraw();
                offer("Type into the terminal?", words, Box::new(ask_whether));
            }
            Said::Elsewhere(words) => {
                maybe_noise.withdraw();
                offer("Said to another window. Type it here?", words, Box::new(ask_whether));
            }
            Said::Noise(words) => {
                let (this, asks) = (maybe_noise.withdraw(), maybe_noise.clone());
                offer("May be only noise. Type it here?", words, Box::new(move |heading, words| asks.ask("notify-send", this, heading, words.trim())));
            }
            Said::Trouble(why) => notify(&why),
            Said::Refused(why) => {
                notify(&why);
                std::process::exit(1);
            }
        });
    });
    crate::spatikey::until_it_ends(desktop);
    Ok(())
}

fn notify(words: &str) {
    let _ = Command::new("notify-send").args(["-a", "Dictation", "Dictation", words]).status();
}

/// Whether words that wait are to be typed: a terminal's, where a misheard `rm` can be seen first,
/// or what was said to another window. **Where the owner agreed to**: the notification stays until
/// it is answered, and by then another window may be in `front` -- a command agreed to for a
/// terminal was typed into the chat in front of it. Then it is asked again, for the one there now.
fn agreed(heading: &str, words: &str, front: impl Fn() -> u64, ask: impl Fn(&str, &str) -> bool) -> bool {
    let (mut heading, mut meant) = (heading, front());
    loop {
        if !ask(heading, words) {
            return false;
        }
        let now = front();
        if now == meant {
            return true;
        }
        (heading, meant) = ("Another window is in front now. Type it there?", now);
    }
}

fn ask_whether(heading: &str, words: &str) -> bool {
    let answer = Command::new("notify-send")
        .args(["-a", "Dictation", "-u", "critical", "-w", "-A", "type=Type", "-A", "discard=Discard"])
        .args([heading, words])
        .output();
    answer.is_ok_and(|a| String::from_utf8_lossy(&a.stdout).trim() == "type")
}

/// The notification that offers what may be only a noise: there for as long as the room's card would
/// offer it, and one at a time -- a noise is heard again and again, and one that stayed until it was
/// answered, as the others do, would soon be a pile of them.
#[derive(Clone, Default)]
struct Passing(Arc<Mutex<(u64, Option<u32>)>>);

impl Passing {
    /// The one that is up is no longer meant: taken away. What the next is to be asked as.
    fn withdraw(&self) -> u64 {
        let mut up = self.0.lock().unwrap();
        up.0 += 1;
        if let Some(asks) = up.1.take() {
            // SAFETY: a signal to a child of this process's that has not been waited for (`ask`).
            // At an interrupt notify-send closes what it shows, and ends.
            unsafe { libc::kill(asks as libc::pid_t, libc::SIGINT) };
        }
        up.0
    }

    /// Ask, with `notify_send`, unless the asking has been withdrawn since; whether the answer was to
    /// type it. Until it is answered, withdrawn or gone by itself.
    fn ask(&self, notify_send: &str, this: u64, heading: &str, words: &str) -> bool {
        use std::io::Read;
        use std::os::unix::process::CommandExt;
        let mut child = {
            let mut up = self.0.lock().unwrap();
            if up.0 != this {
                return false;
            }
            let mut asks = Command::new(notify_send);
            asks.args(["-a", "Dictation", "-t", &dictate::ELSEWHERE_FOR.as_millis().to_string(), "-w", "-A", "type=Type", "-A", "discard=Discard"])
                .args([heading, words])
                .stdout(Stdio::piped());
            // It is taken away by an interrupt (`withdraw`), and a signal that is ignored stays
            // ignored in every child: started from a shell's background job this service has
            // it so, and what it asked would stay up until it went by itself. So the child
            // starts with the interrupt as a program started by hand has it.
            // SAFETY: between fork and exec, `signal` alone: async-signal-safe.
            unsafe {
                asks.pre_exec(|| {
                    libc::signal(libc::SIGINT, libc::SIG_DFL);
                    Ok(())
                });
            }
            let asks = asks.spawn();
            let Ok(child) = asks else { return false };
            up.1 = Some(child.id());
            child
        };
        let mut answer = String::new();
        let _ = child.stdout.take().unwrap().read_to_string(&mut answer);
        let mut up = self.0.lock().unwrap();
        if up.0 == this {
            up.1 = None;
        }
        drop(up);
        let _ = child.wait();
        answer.trim() == "type"
    }
}

fn follow_the_front_window(ask: Sender<Asked>, front: Arc<AtomicU64>) -> Result<(), String> {
    let mut monitor = Command::new("dbus-monitor")
        .args(["--session", "interface=id.prasetya.spatiand.Dictation"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start dbus-monitor: {e}"))?;
    let out = monitor.stdout.take().ok_or("dbus-monitor has no output")?;
    std::thread::spawn(move || {
        let mut said: Vec<String> = Vec::new();
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let line = line.trim();
            if line.starts_with("method call") {
                said.clear();
            } else if let Some(words) = line.strip_prefix("string \"").and_then(|l| l.strip_suffix('"')) {
                said.push(words.to_string());
                if let [class, caption, id] = said.as_slice() {
                    log::info!("dictation: {class} is in front");
                    front.store(number_of(id), Ordering::Relaxed);
                    let _ = ask.send(Asked::Focus(described(class, caption), number_of(id)));
                }
            }
        }
    });
    // Given time to listen, as the script says what is in front only as it starts.
    std::thread::sleep(Duration::from_millis(200));
    load_script()
}

fn described(class: &str, caption: &str) -> Description {
    let mut focus = Description::titled(class, caption);
    if dictate::is_terminal(class) {
        focus.kind = "terminal".into();
    }
    focus
}

fn number_of(id: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut hash);
    hash.finish()
}

fn load_script() -> Result<(), String> {
    let kwin = |object: &str, method: &str, args: &[&str]| {
        Command::new("gdbus")
            .args(["call", "--session", "-d", "org.kde.KWin", "-o", object, "-m", method])
            .args(args)
            .output()
            .map_err(|e| format!("could not reach KWin: {e}"))
    };
    let path = std::env::temp_dir().join(format!("{SCRIPT_NAME}-{}.js", std::process::id()));
    std::fs::write(&path, SCRIPT).map_err(|e| e.to_string())?;
    // One left by a dictation that was stopped: the name is still taken.
    kwin("/Scripting", "org.kde.kwin.Scripting.unloadScript", &[SCRIPT_NAME])?;
    let loaded = kwin("/Scripting", "org.kde.kwin.Scripting.loadScript", &[&path.to_string_lossy(), SCRIPT_NAME])?;
    let reply = String::from_utf8_lossy(&loaded.stdout).to_string();
    let number: String = reply.chars().filter(char::is_ascii_digit).collect();
    if number.is_empty() {
        return Err(format!("KWin would not load the script: {}", String::from_utf8_lossy(&loaded.stderr)));
    }
    kwin(&format!("/Scripting/Script{number}"), "org.kde.kwin.Script.run", &[])?;
    let _ = std::fs::remove_file(&path);
    Ok(())
}

/// What types: the input method, and a keyboard of its own once something has needed keys.
#[derive(Default)]
struct Typist {
    keys: Option<Keyboard>,
}

impl Typist {
    /// The words as said, to the text field in front through the input method; where there is
    /// none, on the keys of the uinput keyboard, made the first time it is needed. A letter with
    /// an accent, which no key there types, is then typed without it ("café" as "cafe"), and
    /// what has no key at all is left out: a keyboard on uinput sends keys and nothing else.
    fn type_text(&mut self, words: &str) {
        let words = dictate::plain_punctuation(words);
        if crate::input_method::commit(&words) {
            return;
        }
        log::debug!("dictation: no text field takes text in front; typed as keys");
        if self.keys.is_none() {
            match Keyboard::new() {
                Ok(keys) => self.keys = Some(keys),
                Err(why) => {
                    notify(&why);
                    return;
                }
            }
        }
        let keys = self.keys.as_mut().unwrap();
        for c in words.chars() {
            let c = if kb::stroke_for(c).is_some() { c } else { dictate::without_accent(c) };
            let Some(stroke) = kb::stroke_for(c) else {
                log::debug!("dictation: {c:?} is not on the keyboard");
                continue;
            };
            if stroke.shift {
                keys.key(kb::KEY_LEFTSHIFT, true);
            }
            keys.key(stroke.code, true);
            keys.key(stroke.code, false);
            if stroke.shift {
                keys.key(kb::KEY_LEFTSHIFT, false);
            }
        }
    }
}

/// A keyboard on uinput.
struct Keyboard {
    device: std::fs::File,
}

const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
const UI_DEV_SETUP: libc::c_ulong = 0x405C_5503;
const UI_DEV_CREATE: libc::c_ulong = 0x5501;
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;

/// The kernel's `uinput_setup`.
#[repr(C)]
struct Setup {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
    name: [u8; 80],
    ff_effects_max: u32,
}

/// The kernel's `input_event`, on a 64-bit machine.
#[repr(C)]
struct InputEvent {
    seconds: i64,
    microseconds: i64,
    kind: u16,
    code: u16,
    value: i32,
}

impl Keyboard {
    fn new() -> Result<Keyboard, String> {
        use std::os::fd::AsRawFd;
        let device = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/uinput")
            .map_err(|e| format!("could not open /dev/uinput, to type with: {e}"))?;
        let fd = device.as_raw_fd();
        let mut setup = Setup { bustype: 0x06, vendor: 0x5350, product: 0x4449, version: 1, name: [0; 80], ff_effects_max: 0 };
        let name = b"Spatiand dictation";
        setup.name[..name.len()].copy_from_slice(name);
        // SAFETY: the file is open, and each call is given what the kernel's header says it takes.
        let made = unsafe {
            let mut made = libc::ioctl(fd, UI_SET_EVBIT, EV_KEY as libc::c_int) == 0;
            for key in 1..=248 {
                made &= libc::ioctl(fd, UI_SET_KEYBIT, key as libc::c_int) == 0;
            }
            made && libc::ioctl(fd, UI_DEV_SETUP, &setup as *const Setup) == 0 && libc::ioctl(fd, UI_DEV_CREATE) == 0
        };
        if !made {
            return Err(format!("could not make a keyboard: {}", std::io::Error::last_os_error()));
        }
        // The desktop has to find it before it can be listened to.
        std::thread::sleep(Duration::from_millis(500));
        Ok(Keyboard { device })
    }

    fn key(&mut self, code: u32, down: bool) {
        self.event(EV_KEY, code as u16, down as i32);
        self.event(EV_SYN, 0, 0);
        std::thread::sleep(Duration::from_millis(3));
    }

    fn event(&mut self, kind: u16, code: u16, value: i32) {
        let event = InputEvent { seconds: 0, microseconds: 0, kind, code, value };
        // SAFETY: a plain struct of integers, read as the bytes it is.
        let bytes = unsafe { std::slice::from_raw_parts((&event as *const InputEvent).cast::<u8>(), std::mem::size_of::<InputEvent>()) };
        if let Err(e) = self.device.write_all(bytes) {
            log::warn!("dictation: the keyboard refused a key: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_may_be_only_a_noise_is_asked_about_until_more_is_said() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("spatiand-desktop-noise-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // Two that stand in for notify-send: one whose button is pressed at once, one nobody answers.
        let program = |name: &str, does: &str| {
            let path = folder.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{does}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path.to_string_lossy().to_string()
        };
        let said = folder.join("said");
        let pressed = program("pressed", &format!("echo \"$@\" > {}; echo type", said.display()));
        let ignored = program("ignored", "exec sleep 20");
        let offers = Passing::default();
        let this = offers.withdraw();
        assert!(offers.ask(&pressed, this, "May be only noise. Type it here?", "Bye"));
        let said = std::fs::read_to_string(said).unwrap();
        assert!(said.contains("-t 30000") && said.trim_end().ends_with("Type it here? Bye"), "{said}");
        // Up, and more is said: it goes at once, and is not typed.
        let this = offers.withdraw();
        let (asks, started) = (offers.clone(), std::time::Instant::now());
        let up = std::thread::spawn(move || asks.ask(&ignored, this, "", "Bye"));
        while offers.0.lock().unwrap().1.is_none() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        offers.withdraw();
        assert!(!up.join().unwrap());
        // (Not the 20 s the one nobody answers would stay: also when this test runs with the
        // interrupt ignored, as in a shell's background job, where it failed once, 2026-12-29.)
        assert!(started.elapsed() < Duration::from_secs(10));
        // Withdrawn before it was up at all: never asked.
        assert!(!offers.ask(&pressed, this, "", "Bye"));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn words_agreed_to_for_one_window_are_not_typed_into_another() {
        let front = AtomicU64::new(1);
        let asked = Mutex::new(Vec::new());
        // Agreed to at once: typed. Not: not.
        assert!(agreed("Type into the terminal?", "rm x", || front.load(Ordering::Relaxed), |_, _| true));
        assert!(!agreed("Type into the terminal?", "rm x", || front.load(Ordering::Relaxed), |_, _| false));
        // Another window came to the front before the answer: asked for that one, and not wanted there.
        let answers = |heading: &str, _: &str| {
            asked.lock().unwrap().push(heading.to_string());
            front.store(2, Ordering::Relaxed);
            asked.lock().unwrap().len() == 1
        };
        assert!(!agreed("Type into the terminal?", "rm x", || front.load(Ordering::Relaxed), answers));
        assert_eq!(*asked.lock().unwrap(), ["Type into the terminal?", "Another window is in front now. Type it there?"]);
    }
}
