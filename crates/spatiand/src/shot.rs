//! A picture asked for, and the frame it is taken from.
//!
//! **A picture of the room is of the room**: not of the menu it was asked from, and not of the
//! pointer that chose the row. The settings' "Take a screenshot" closes the card as every row
//! does, but the card leaves over a few frames (`Scene::is_dismissing`), and the picture was
//! read from the frame the row was chosen on -- card, ray and all (the owner, 2026-12-11, on
//! the Mac's glasses; the mapped button's fix of 12-09 put the menu away and had the same
//! weakness).
//!
//! So a picture asked for is *owed* ([`Shots::ask`]) and each loop asks, on every frame it is
//! about to draw anyway, whether this is the one ([`Shots::due`]): the first on which nothing
//! of the shell's is drawn any more -- no card, list or launcher, none on its way out. That
//! frame is drawn without the pointer's ray and dot, read back, and the shutter is heard
//! ([`shutter`]). Nothing is timed and nothing waits anywhere but in the frames a session
//! draws regardless. The on-screen keyboard is part of the room and stays in the picture, as do
//! the time and a notice card; the controller's layout editor stays up (it has changes of its
//! own to keep or drop) and does not hold a picture back.
//!
//! The start of a recording chosen from the settings waits the same way, so that its first
//! frames are not of the card leaving ([`Shots::recording`]); the pointer stays in a recording.
//!
//! A rig's picture of the room exactly as it stands -- menus, pointer and all, which is what
//! the Mac's test modes take with `sp_screenshot` -- is [`Shots::ask_as_it_stands`]: taken from
//! the next frame drawn, silently.

use spatiand_shell::{Mode, Shell, ShellEvent};

/// What a loop is to do with the frame it is about to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Take {
    /// Drawn without the pointer, and the shutter heard: the buddy's picture. Not so for a
    /// rig's, which is of everything.
    pub bare: bool,
}

/// Pictures and the start of a recording waiting for their frame. One per room loop.
#[derive(Debug, Default)]
pub struct Shots {
    owed: bool,
    as_it_stands: bool,
    recording_owed: bool,
}

impl Shots {
    /// A picture of the room is wanted: whatever menu is up is put away, and the picture is
    /// taken once it has gone. What the shell says of that is the caller's to hear, as any
    /// other of its events.
    pub fn ask(&mut self, shell: &mut Shell) -> Option<ShellEvent> {
        self.owed = true;
        shell.put_away()
    }

    /// A picture of the room as it stands, from the next frame drawn. For rigs.
    #[allow(dead_code)]
    pub fn ask_as_it_stands(&mut self) {
        self.as_it_stands = true;
    }

    /// Whether a picture is waiting for its frame.
    #[allow(dead_code)]
    pub fn owed(&self) -> bool {
        self.owed || self.as_it_stands
    }

    /// Asked by a loop about the frame it is about to draw: is a picture to be read from it?
    /// Once said, the picture is no longer owed.
    pub fn due(&mut self, shell: &Shell, dismissing: bool) -> Option<Take> {
        if self.owed && clear(shell, dismissing) {
            self.owed = false;
            // One picture for both, the room's.
            self.as_it_stands = false;
            return Some(Take { bare: true });
        }
        std::mem::take(&mut self.as_it_stands).then_some(Take { bare: false })
    }

    /// A recording asked to start or stop (`asked`), with one `running` or not: whether to
    /// start or stop it on this frame. Stopping is at once. Starting waits while a menu is on
    /// its way out -- the settings' row has closed the card, and the card is still leaving --
    /// and asked again meanwhile, it is not started at all. A menu that is simply open (a
    /// signal's or a button's recording, asked for with one up) holds nothing back: nothing
    /// was closed for it, and it may be what is to be recorded.
    pub fn recording(&mut self, asked: bool, running: bool, dismissing: bool) -> bool {
        if asked {
            if running {
                self.recording_owed = false;
                return true;
            }
            self.recording_owed = !self.recording_owed;
        }
        if self.recording_owed && !running && !dismissing {
            self.recording_owed = false;
            return true;
        }
        false
    }
}

/// Nothing of the shell's is drawn: no menu open (the layout editor apart), none leaving.
fn clear(shell: &Shell, dismissing: bool) -> bool {
    matches!(shell.mode(), Mode::World | Mode::Controller) && !dismissing
}

/// Where the room's pictures go: `Spatiand` in the system's folder for pictures, the same on
/// all three, as recordings are `Spatiand` in its folder for films (the owner, 2026-12-11: "make
/// it same on all 3"; until then the Deck's were in `Pictures/Screenshots` and the Mac's in
/// `~/screenshots`, the phone's working folder it had come by with the phone's loop). On the
/// Deck and any other Linux `XDG_PICTURES_DIR/Spatiand`, else `~/Pictures/Spatiand`; on the Mac
/// `~/Pictures/Spatiand`; on the Beam Pro the app's own `~/screenshots`, from where the app
/// publishes each one to `Pictures/Spatiand` (an app may not write there itself).
/// `SPATIAND_SCREENSHOTS` names another folder.
pub fn folder() -> std::path::PathBuf {
    if let Ok(explicit) = std::env::var("SPATIAND_SCREENSHOTS") {
        return std::path::PathBuf::from(explicit);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    #[cfg(target_os = "android")]
    {
        std::path::Path::new(&home).join("screenshots")
    }
    #[cfg(target_os = "macos")]
    {
        std::path::Path::new(&home).join("Pictures/Spatiand")
    }
    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    {
        // user-dirs.dirs is a shell fragment; the one line we want looks like
        //   XDG_PICTURES_DIR="$HOME/Pictures"
        let config = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| format!("{home}/.config"));
        if let Ok(text) = std::fs::read_to_string(format!("{config}/user-dirs.dirs")) {
            for line in text.lines() {
                if let Some(value) = line.trim().strip_prefix("XDG_PICTURES_DIR=") {
                    let cleaned = value.trim_matches('"').replace("$HOME", &home);
                    return std::path::PathBuf::from(cleaned).join("Spatiand");
                }
            }
        }
        std::path::Path::new(&home).join("Pictures/Spatiand")
    }
}

/// Where a rig's picture goes (the Mac's `sp_screenshot`, which only the app's test modes call):
/// on the Mac `~/screenshots`, where those modes and their notes have always looked, so that a
/// test's pictures are not put among the buddy's; elsewhere, and where `SPATIAND_SCREENSHOTS`
/// is set, [`folder`].
pub fn rig_folder() -> std::path::PathBuf {
    #[cfg(target_os = "macos")]
    if std::env::var_os("SPATIAND_SCREENSHOTS").is_none() {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        return std::path::Path::new(&home).join("screenshots");
    }
    folder()
}

/// Seconds since 1970, for a picture's name: taken when the picture is, not when its thread
/// gets to writing it, so two in quick succession are named in the order they were taken.
pub fn stamp() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// **A file of its own for a picture or a recording**: `<name>.<extension>` in `folder`, made
/// here and empty, or, where there is one of that name -- a second picture in the same second --
/// `<name>_2.<extension>` and so on, which sorts after it. Made only where none is, so nothing
/// kept is ever written over, whoever wrote it.
pub fn claim(folder: &std::path::Path, name: &str, extension: &str) -> Result<(std::path::PathBuf, std::fs::File), String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("could not make {}: {e}", folder.display()))?;
    let mut nth = 1;
    loop {
        let path = folder.join(if nth == 1 { format!("{name}.{extension}") } else { format!("{name}_{nth}.{extension}") });
        match std::fs::File::options().read(true).write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => nth += 1,
            Err(e) => return Err(format!("could not write {}: {e}", path.display())),
        }
    }
}

/// A picture (RGBA, top row first) written as a PNG of its own ([`claim`]): where it is. One
/// that could not be written leaves no file.
pub fn save(folder: &std::path::Path, name: &str, pixels: &[u8], (width, height): (u32, u32)) -> Result<std::path::PathBuf, String> {
    let (path, _) = claim(folder, name, "png")?;
    match image::save_buffer(&path, pixels, width, height, image::ColorType::Rgba8) {
        Ok(()) => Ok(path),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(format!("{}: {e}", path.display()))
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The shutter.

/// Sample rate of the shutter's waveform.
pub const RATE: u32 = 48_000;

/// How long the shutter lasts: a camera's, two curtains and the body they are in.
const LENGTH_SECONDS: f32 = 0.125;

/// Peak, as a fraction of full scale. Heard once for a picture, over whatever is playing: a
/// little above the keyboard's click, which is heard on every key, and well under a film.
const PEAK: f32 = 0.3;

/// **The shutter: the sound of a picture being taken**, mono at [`RATE`]. The room's own
/// interface sound, with the keyboard's click (`crate::click`): made here rather than shipped,
/// as that is, so that there is no file to install and none with a licence to ask about.
///
/// A camera's shutter is two curtains: a sharp click as the first opens and a duller one some
/// tens of milliseconds after as the second closes, in a small body that rings a little. So:
/// two bursts of noise 62 ms apart, each gone in a few milliseconds -- the first brighter (the
/// noise as it is), the second with its top taken off -- and a short low knock under each. A
/// fixed seed: the same sound every time.
pub fn shutter_waveform() -> Vec<i16> {
    let n = (LENGTH_SECONDS * RATE as f32) as usize;
    let mut rng: u32 = 0x2468_ACE1;
    let mut noise = || {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        (rng as f32 / u32::MAX as f32) * 2.0 - 1.0
    };
    const SECOND_AT: f32 = 0.062;
    let mut raw = Vec::with_capacity(n);
    // The second curtain's noise through one pole of low-pass: duller than the first.
    let mut dull = 0.0f32;
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        let white = noise();
        dull += 0.35 * (white - dull);
        let mut s = 0.0;
        // The first curtain: a click, and the body's knock.
        s += 0.9 * white * (-t / 0.0035).exp();
        s += 0.45 * (std::f32::consts::TAU * 310.0 * t).sin() * (-t / 0.012).exp();
        s += 0.2 * (std::f32::consts::TAU * 3_400.0 * t).sin() * (-t / 0.0025).exp();
        // The second, later and duller, and a little quieter.
        if t >= SECOND_AT {
            let u = t - SECOND_AT;
            s += 1.5 * dull * (-u / 0.006).exp();
            s += 0.4 * (std::f32::consts::TAU * 240.0 * u).sin() * (-u / 0.014).exp();
        }
        // Both ends at exactly zero, as the click's are and for its reason: a step is a click
        // of its own.
        let attack = 4.0;
        if (i as f32) < attack {
            s *= 0.5 - 0.5 * (std::f32::consts::PI * i as f32 / attack).cos();
        }
        let tail = 0.004 * RATE as f32;
        let left = (n - 1 - i) as f32;
        if left < tail {
            s *= 0.5 - 0.5 * (std::f32::consts::PI * left / tail).cos();
        }
        raw.push(s);
    }
    let peak = raw.iter().fold(0.0f32, |m, s| m.max(s.abs())).max(1e-6);
    let gain = PEAK / peak;
    raw.iter().map(|s| (s * gain * i16::MAX as f32).round() as i16).collect()
}

fn shutter_pcm() -> &'static [i16] {
    static PCM: std::sync::OnceLock<Vec<i16>> = std::sync::OnceLock::new();
    PCM.get_or_init(shutter_waveform)
}

/// **The shutter, heard now**: at the listener, not placed at any window, and not in a
/// recording's sound where that can be helped. Never blocks the loop that calls it and never
/// fails it; nothing is left open or running after the sound.
///
/// It goes into the engine (`spatiand_audio::server::cue_unrecorded`), the same on every platform.
///
/// * On the Beam Pro and the Mac the room has one output, open for as long as the room is: the
///   shutter goes into it after the place a recording takes "what you heard" from, so a recording
///   running at the time has none of it.
/// * On the Deck and any other Linux it is a stream into the default output, as the keyboard's
///   click is. A recording's "what you heard" there is what the output device was given, by
///   whatever played it, and the shutter cannot be kept out of that; so while the room is
///   being recorded (`recording`) it is not played at all.
pub fn shutter(recording: bool) {
    if recording && !cfg!(any(target_os = "android", target_os = "macos")) {
        log::info!("shutter: not played, the room is being recorded and would record it");
        return;
    }
    let pcm = shutter_pcm();
    spatiand_audio::server::cue_unrecorded(pcm);
    log::info!("shutter: {} samples handed to the room's output", pcm.len());
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_shell::{DesktopPanels, HudAction, Intent};

    fn shell() -> Shell {
        Shell::new(Vec::new(), DesktopPanels::ALL, true)
    }

    /// The settings opened and the row for a picture chosen, as a buddy does.
    fn choose_screenshot(shell: &mut Shell) -> Option<ShellEvent> {
        shell.handle(Intent::ToggleHud);
        assert_eq!(shell.mode(), Mode::Hud);
        for _ in 0..64 {
            if shell.hud().activate() == HudAction::Screenshot {
                return shell.handle(Intent::Accept);
            }
            shell.handle(Intent::Navigate(spatiand_shell::grid::Direction::Down));
        }
        panic!("the settings have no row for a picture");
    }

    #[test]
    fn two_pictures_or_recordings_of_one_second_are_two_files() {
        let folder = std::env::temp_dir().join(format!("spatiand-shots-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let names = |kept: &[std::path::PathBuf]| kept.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        let red = |p: &std::path::Path| image::open(p).unwrap().to_rgba8().get_pixel(0, 0).0[0];
        let kept: Vec<_> = [10u8, 20, 30].iter().map(|r| save(&folder, "spatiand-1800000000", &[*r, 0, 0, 255], (1, 1)).unwrap()).collect();
        assert_eq!(names(&kept), ["spatiand-1800000000.png", "spatiand-1800000000_2.png", "spatiand-1800000000_3.png"]);
        assert_eq!(kept.iter().map(|p| red(p)).collect::<Vec<_>>(), [10, 20, 30], "each is the picture it was");
        // A recording as well, and a window's has a name apart.
        let films: Vec<_> = ["spatiand-1800000000", "spatiand-1800000000", "spatiand-window-1800000000"].iter().map(|n| claim(&folder, n, "mkv").unwrap().0).collect();
        assert_eq!(names(&films), ["spatiand-1800000000.mkv", "spatiand-1800000000_2.mkv", "spatiand-window-1800000000.mkv"]);
        // One that cannot be written (it has no pixels) leaves nothing behind.
        assert!(save(&folder, "spatiand-5", &[], (0, 0)).is_err());
        assert!(!folder.join("spatiand-5.png").exists());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_picture_chosen_in_the_settings_waits_for_the_card_to_have_gone() {
        let mut shell = shell();
        let mut shots = Shots::default();
        assert_eq!(choose_screenshot(&mut shell), Some(ShellEvent::Hud(HudAction::Screenshot)));
        // The shell is back in the world at once; the card is still leaving.
        assert_eq!(shell.mode(), Mode::World);
        assert_eq!(shots.ask(&mut shell), None);
        assert_eq!(shots.due(&shell, true), None, "taken with the card still leaving");
        assert_eq!(shots.due(&shell, true), None);
        assert!(shots.owed());
        assert_eq!(shots.due(&shell, false), Some(Take { bare: true }));
        // Once.
        assert_eq!(shots.due(&shell, false), None);
        assert!(!shots.owed());
    }

    #[test]
    fn a_picture_asked_for_with_a_menu_up_puts_it_away_first() {
        let mut shell = shell();
        let mut shots = Shots::default();
        shell.handle(Intent::ToggleHud);
        assert!(shell.menu_is_open());
        // The button's, a signal's: the menu is closed for it, and said so.
        assert_eq!(shots.ask(&mut shell), Some(ShellEvent::ModeChanged(Mode::World)));
        assert_eq!(shots.due(&shell, true), None);
        assert_eq!(shots.due(&shell, false), Some(Take { bare: true }));
    }

    #[test]
    fn a_menu_opened_again_before_the_picture_holds_it_until_it_closes() {
        let mut shell = shell();
        let mut shots = Shots::default();
        shots.ask(&mut shell);
        shell.handle(Intent::ToggleHud);
        assert_eq!(shots.due(&shell, false), None);
        shell.handle(Intent::Back);
        assert_eq!(shots.due(&shell, false), Some(Take { bare: true }));
    }

    #[test]
    fn a_rigs_picture_is_of_the_room_as_it_stands_and_at_once() {
        let mut shell = shell();
        let mut shots = Shots::default();
        shell.handle(Intent::ToggleHud);
        shots.ask_as_it_stands();
        assert_eq!(shots.due(&shell, false), Some(Take { bare: false }));
        assert!(shell.menu_is_open(), "the menu it is a picture of was closed");
        assert_eq!(shots.due(&shell, false), None);
    }

    #[test]
    fn a_recording_from_the_settings_starts_once_the_card_has_gone_and_stops_at_once() {
        let mut shots = Shots::default();
        // Chosen: the card is leaving.
        assert!(!shots.recording(true, false, true));
        assert!(!shots.recording(false, false, true));
        assert!(shots.recording(false, false, false), "not started once the card had gone");
        assert!(!shots.recording(false, true, false), "started twice");
        // Stopping does not wait for anything.
        assert!(shots.recording(true, true, true));
        // With nothing leaving, a start is at once, as it was.
        assert!(shots.recording(true, false, false));
    }

    #[test]
    fn a_recording_asked_for_and_asked_again_before_it_began_never_starts() {
        let mut shots = Shots::default();
        assert!(!shots.recording(true, false, true));
        assert!(!shots.recording(true, false, true));
        assert!(!shots.recording(false, false, false));
    }

    #[test]
    fn the_shutter_is_short_starts_and_ends_at_silence_and_is_two_bursts() {
        let pcm = shutter_waveform();
        let seconds = pcm.len() as f32 / RATE as f32;
        assert!((0.1..=0.15).contains(&seconds), "{seconds} s");
        assert_eq!(pcm[0], 0);
        assert_eq!(*pcm.last().unwrap(), 0);
        let peak = pcm.iter().map(|s| s.unsigned_abs()).max().unwrap() as f32 / i16::MAX as f32;
        assert!((0.25..=0.35).contains(&peak), "peak {peak}");
        // Loudness in 5 ms pieces: loud at the start, quiet before the second curtain, loud
        // again at it, and quiet at the end.
        let piece = RATE as usize / 200;
        let rms: Vec<f32> = pcm.chunks(piece).map(|c| (c.iter().map(|s| (*s as f32 / 32768.0).powi(2)).sum::<f32>() / c.len() as f32).sqrt()).collect();
        let first = rms[0];
        let between = rms[10];
        let second = rms[12].max(rms[13]);
        let end = rms[rms.len() - 2];
        assert!(first > 4.0 * between, "first {first}, between {between}");
        assert!(second > 2.0 * between, "second {second}, between {between}");
        assert!(end < first / 8.0, "end {end}");
        assert_eq!(pcm, shutter_waveform(), "not the same sound every time");
    }
}
