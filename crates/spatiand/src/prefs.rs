//! What the buddy has chosen, kept between sessions.
//!
//! Stored beside the axis map, in `$XDG_CONFIG_HOME/spatiand/prefs.toml` — the session's one
//! config directory, which happens to be defined in [`spatiand_track::config`] because the
//! calibration was the first thing that needed somewhere to live. On SteamOS that is on
//! `/home`, so a preference survives an OS update.
//!
//! Unlike the axis map, this file is **forgiving**. A missing field falls back to its default
//! and an unrecognised one is ignored, so a file written by a newer build still opens in an
//! older one and vice versa. The axis map refuses an old file because reinterpreting a stale
//! measurement produces a mirrored world that looks like filter drift; a stale preference is
//! at worst a keyboard that clicks when you did not want it to, and you can see the control
//! that turns it off.
//!
//! Written whenever something changes, which is a few bytes on a control the buddy had to
//! deliberately press. There is no flush-on-exit path on purpose: a session that ends by the
//! headset being unplugged should not be the one that loses the setting.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Whether the on-screen keyboards make a sound. See [`crate::click`].
    pub keyboard_click: bool,
    /// The emoji typed most on the on-screen keyboard, the most first, each with how much it
    /// counts (`spatiand_shell::Keyboard::frequent`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub emoji_frequent: Vec<(String, f32)>,
    /// Whether each window's sound is placed where the window is.
    ///
    /// On by default, because it is the point. Off is a real choice rather than a fallback:
    /// someone listening on the Deck's own speakers with the glasses pushed up does not want
    /// their music moving about as they look around the room.
    #[serde(default = "yes")]
    pub spatial_audio: bool,

    /// How much of the plain stereo fold to keep when a window is straight ahead, 0 to 1.
    ///
    /// The one setting here that cannot be decided by anyone but the listener. A measured head
    /// is somebody else's, and where their ears disagree with yours the difference arrives as
    /// a mild colouring. More of this is less colour and less placement; less is the reverse.
    /// See `spatiand_audio::render::Directness`.
    #[serde(default = "default_directness_centred")]
    pub audio_directness_centred: f32,

    /// The same, once the window is well round to one side, where the placement is doing real
    /// work and is worth more than the tone.
    #[serde(default = "default_directness_off_axis")]
    pub audio_directness_off_axis: f32,

    /// Whether a host may have this session's microphone when something there is listening.
    ///
    /// On by default, because a remote application with voice in it is unusable without one
    /// and the host only asks while an application is actually recording. Off is a real
    /// choice: it means no program anywhere else can open the microphone in this room, for
    /// any reason. See `remote::microphone`.
    #[serde(default = "yes")]
    pub remote_microphone: bool,

    /// Which corner of the view a window pinned to it sits in. See [`crate::pip`].
    ///
    /// Remembered because it is where the buddy's eye has learned to look. Whether a window is
    /// pinned is *not*: a pin is temporary, and the next window starts in the room.
    #[serde(default)]
    pub pip_corner: spatiand_render::pip::Corner,
    /// And how big it is: small or large.
    #[serde(default)]
    pub pip_size: spatiand_render::pip::Size,

    /// Light or dark for Spatiand's own applications and SpatiMesh's pages: "system" (the
    /// platform's setting, the default), "light" or "dark". Read by each application from this
    /// file (`spatiand_app`, and SpatiMesh's engine), so a change shows within a second.
    #[serde(default = "system_look")]
    pub look: String,

    /// How still the room and the pointer are held while the head moves a little: off, light,
    /// medium (the default) or strong. See `spatiand_track::Steadiness`; the settings step
    /// through them, and the same file and the same levels serve the Deck, the Beam Pro and the
    /// Mac.
    #[serde(default, deserialize_with = "forgiving_steadiness")]
    pub steadiness: spatiand_track::Steadiness,

    /// How far the pointer may turn from where a button went down before it is followed, in
    /// degrees: what keeps a click a click under a head that is never still, and a double click
    /// on one point. 0 turns it off. Not in the file unless put there by hand, so that the
    /// room's own figure (`press_hold::HOLD_DEGREES`) can still be changed for everyone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer_hold_degrees: Option<f32>,
    /// The same for a mouse's or a trackpad's own movement, which is meant
    /// (`press_hold::MOUSE_HOLD_DEGREES`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer_hold_mouse_degrees: Option<f32>,

    /// The glasses, by name, whose buddy knows where the room's cure for turning by itself is:
    /// the card said it, or the row was chosen. It is said once for a pair of glasses, ever. See
    /// [`crate::compass::offer`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compass_told: Vec<String>,

    /// Hosts running applications elsewhere, shown here as windows.
    ///
    /// Empty by default, and a session with none behaves exactly as it always has. Each entry
    /// is a host that has been paired with — see `docs/remote.md`.
    #[serde(default, rename = "remote")]
    pub remotes: Vec<RemoteHost>,

    /// Where the buddy put the assistant's figure, for each pal (by the `character` its
    /// assistant names it by: `pixel`, `pal:<folder>`): beside the assistant's window, and in a
    /// corner of the view. One not here stands where the room puts it by itself. Kept on this
    /// machine, with the rest of its room. See `crate::avatar::place`.
    #[serde(default, rename = "figure", skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub figure_places: std::collections::BTreeMap<String, crate::avatar::place::Put>,
}

/// One machine serving remote applications.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RemoteHost {
    /// Name or address, with a port: `workshop:47600`.
    pub host: String,
    /// The host's certificate fingerprint, from `spatiand-host --fingerprint`. A session talks
    /// to a host it recognises and to nothing else.
    pub fingerprint: String,
    /// Applications to ask for as soon as the link is up, by catalogue id. Empty means "show
    /// whatever is already open there", which is what a reconnection wants.
    #[serde(default)]
    pub launch: Vec<String>,
    /// Came from the list of the owner's devices rather than being paired here: not connected to
    /// until the buddy asks, as connecting takes the windows from the device now using them.
    #[serde(default)]
    pub on_demand: bool,
}

fn system_look() -> String {
    "system".into()
}

/// A level this build knows by name, or the default for one it does not: a file written by a
/// newer build, with a level added, must not cost every other setting in it.
fn forgiving_steadiness<'de, D: serde::Deserializer<'de>>(d: D) -> Result<spatiand_track::Steadiness, D::Error> {
    let name = String::deserialize(d)?;
    Ok(spatiand_track::Steadiness::from_name(&name).unwrap_or_default())
}

/// The looks, in the order the settings list shows them.
const LOOKS: [&str; 3] = ["system", "light", "dark"];

impl Prefs {
    /// The look chosen, 0 to 2 in the order of [`LOOKS`].
    pub fn look_index(&self) -> usize {
        LOOKS.iter().position(|l| *l == self.look).unwrap_or(0)
    }

    /// How far a pointer is held where its button went down, and a mouse's own part of that,
    /// in degrees: the room's figures unless the file says otherwise.
    pub fn pointer_hold(&self) -> (f64, f64) {
        use crate::pointer::press_hold::{HOLD_DEGREES, MOUSE_HOLD_DEGREES};
        (
            self.pointer_hold_degrees.map_or(HOLD_DEGREES, f64::from),
            self.pointer_hold_mouse_degrees.map_or(MOUSE_HOLD_DEGREES, f64::from),
        )
    }

    /// Go to the next look, keep it, and say which it now is.
    pub fn next_look(&mut self) -> usize {
        let next = (self.look_index() + 1) % LOOKS.len();
        self.look = LOOKS[next].into();
        self.save();
        log::info!("look: {}", self.look);
        next
    }

    /// Go to the next steadiness, keep it, and say which it now is.
    pub fn next_steadiness(&mut self) -> spatiand_track::Steadiness {
        self.steadiness = self.steadiness.next();
        self.save();
        log::info!("steadiness: {}", self.steadiness.name());
        self.steadiness
    }

    /// Whether the buddy with these glasses is still to be told where the measurement that stops
    /// the room turning is -- true once, and kept as told from then on.
    pub fn tell_compass(&mut self, glasses: &str) -> bool {
        if self.compass_told.iter().any(|name| name == glasses) {
            return false;
        }
        self.compass_told.push(glasses.into());
        self.save();
        true
    }
}

impl Default for Prefs {
    fn default() -> Self {
        // Deliberately the same default the shell's own keyboard carries, so a session with no
        // file behaves exactly like one whose file says what the defaults are.
        Self {
            keyboard_click: spatiand_shell::Keyboard::default().click,
            emoji_frequent: Vec::new(),
            spatial_audio: true,
            audio_directness_centred: DEFAULT_DIRECTNESS.centred,
            audio_directness_off_axis: DEFAULT_DIRECTNESS.off_axis,
            remote_microphone: true,
            pip_corner: Default::default(),
            pip_size: Default::default(),
            look: system_look(),
            steadiness: Default::default(),
            pointer_hold_degrees: None,
            pointer_hold_mouse_degrees: None,
            compass_told: Vec::new(),
            remotes: Vec::new(),
            figure_places: Default::default(),
        }
    }
}

pub fn path() -> PathBuf {
    spatiand_track::config::config_dir().join("prefs.toml")
}

impl Prefs {
    /// Where the buddy has put a pal's figure, as the figure says it (`Scene::avatar_press`,
    /// `Scene::avatar_let_go`): kept, and saved. Put back where it stands by itself both ways, it
    /// is forgotten.
    pub fn put_figure(&mut self, put: (String, crate::avatar::place::Put)) {
        self.place_figure(put);
        self.save();
    }

    fn place_figure(&mut self, (character, put): (String, crate::avatar::place::Put)) {
        if put == Default::default() {
            self.figure_places.remove(&character);
        } else {
            self.figure_places.insert(character, put);
        }
    }

    /// Where pinned windows go and how big, as the compositor holds them.
    pub fn pip(&self) -> crate::pip::Settings {
        crate::pip::Settings {
            corner: self.pip_corner,
            size: self.pip_size,
        }
    }

    /// Read the stored preferences, falling back to the defaults for anything missing.
    pub fn load() -> Self {
        let path = path();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                // Damaged, so that it is not even text: as one that does not parse, below.
                log::warn!("could not read {} ({e}); using defaults", path.display());
                return Self::default();
            }
        };
        match toml::from_str::<Self>(&text) {
            Ok(prefs) => {
                log::info!("preferences from {}: {prefs:?}", path.display());
                prefs
            }
            Err(e) => {
                // Kept, not replaced. Overwriting a file we could not read is how a typo in it
                // turns into silently losing every setting in it. The session goes on with the
                // defaults, and the first thing it saves would do exactly that, so `write`
                // moves such a file aside before putting its own in its place.
                log::warn!("could not parse {} ({e}); using defaults", path.display());
                Self::default()
            }
        }
    }

    /// Write them back. Best-effort: a preference that could not be saved is worth a line in
    /// the log, not an error the buddy has to deal with mid-session.
    pub fn save(&self) {
        if let Err(e) = self.write() {
            log::warn!("could not save preferences to {}: {e}", path().display());
        }
    }

    fn write(&self) -> std::io::Result<()> {
        let path = path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        // A file this build cannot read is somebody's settings with a typo in them -- every
        // paired host and its fingerprint among them -- and this session started from the
        // defaults because of it. It is kept beside the new one, for the typo to be mended; and so
        // is one that is not text at all, or that the system would not read.
        let unreadable = match std::fs::read_to_string(&path) {
            Ok(old) => toml::from_str::<Self>(&old).is_err(),
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        };
        if unreadable {
            let aside = path.with_extension("toml.broken");
            match std::fs::rename(&path, &aside) {
                Ok(()) => log::warn!(
                    "{} could not be read; kept as {}",
                    path.display(),
                    aside.display()
                ),
                Err(e) => {
                    log::warn!("could not keep the unreadable {}: {e}", path.display());
                    return Err(e);
                }
            }
        }
        // Written beside and moved over, never written in place: a session killed, or the
        // power lost, part of the way through leaves the old file whole rather than an empty
        // or half one -- and an empty one reads as "no hosts paired". The applications watch
        // this file's folder for the look (spatiand-app's wake.rs) and read it when it is
        // renamed into place, so they see the old or the new, never a part.
        let beside = path.with_extension("toml.tmp");
        let written = (|| {
            use std::io::Write;
            let mut file = std::fs::File::create(&beside)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&beside, &path)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&beside);
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Point the config directory at somewhere disposable. Serialised, because the environment
    /// is process-wide and these tests all write to it.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("spatiand-prefs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::env::set_var("XDG_CONFIG_HOME", &dir);
        dir
    }

    #[test]
    fn a_choice_survives_the_session_that_made_it() {
        let _lock = crate::prefs::tests::LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = scratch("roundtrip");
        let mut prefs = Prefs::default();
        prefs.keyboard_click = false;
        prefs.save();
        assert_eq!(Prefs::load(), prefs);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pair_of_glasses_is_told_of_the_compass_once_and_it_is_kept() {
        let _lock = crate::prefs::tests::LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = scratch("compass");
        let mut prefs = Prefs::default();
        assert!(prefs.tell_compass("XREAL Air"));
        assert!(!prefs.tell_compass("XREAL Air"));
        let mut next = Prefs::load();
        assert!(!next.tell_compass("XREAL Air"), "the next session said it again");
        assert!(next.tell_compass("XREAL Air 2"), "another pair turns by itself too");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_with_no_file_gets_the_defaults() {
        let _lock = crate::prefs::tests::LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = scratch("missing");
        assert_eq!(Prefs::load(), Prefs::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_from_another_build_still_opens() {
        // Both directions at once: a setting this build has never heard of, and one of ours
        // that is not in the file. Refusing either would mean the first upgrade silently
        // resets everything the buddy had chosen.
        let _lock = crate::prefs::tests::LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = scratch("compat");
        std::fs::create_dir_all(&dir.join("spatiand")).unwrap();
        std::fs::write(path(), "something_from_the_future = 3\n").unwrap();
        assert_eq!(Prefs::load(), Prefs::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_file_is_kept_rather_than_replaced() {
        // Overwriting what we could not parse is how one bad character costs the buddy every
        // setting in the file.
        let _lock = crate::prefs::tests::LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = scratch("broken");
        std::fs::create_dir_all(&dir.join("spatiand")).unwrap();
        std::fs::write(path(), "this is not toml = = =").unwrap();
        let _ = Prefs::load();
        assert!(
            std::fs::read_to_string(path())
                .unwrap()
                .contains("not toml"),
            "loading destroyed the file it could not read"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_file_is_set_aside_by_the_first_save_not_lost_to_it() {
        // The session that could not read the file holds the defaults; the first control the
        // buddy touches saves them. The pairings in the old file must outlive that.
        let _lock = crate::prefs::tests::LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = scratch("aside");
        std::fs::create_dir_all(&dir.join("spatiand")).unwrap();
        std::fs::write(path(), "[[remote]]\nhost = \"workshop:47600\nfingerprint = = =").unwrap();
        let mut prefs = Prefs::load();
        prefs.keyboard_click = !prefs.keyboard_click;
        prefs.save();
        assert_eq!(Prefs::load(), prefs, "the change was not saved");
        assert!(
            std::fs::read_to_string(path().with_extension("toml.broken"))
                .unwrap()
                .contains("workshop:47600"),
            "saving destroyed the file that could not be read"
        );
        // And a readable one is replaced whole, with nothing left beside it.
        prefs.keyboard_click = !prefs.keyboard_click;
        prefs.save();
        assert_eq!(Prefs::load(), prefs);
        assert!(!path().with_extension("toml.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_text_is_set_aside_by_the_first_save_too() {
        let _lock = crate::prefs::tests::LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = scratch("not-text");
        std::fs::create_dir_all(&dir.join("spatiand")).unwrap();
        // A settings file with one byte of it damaged: no longer UTF-8.
        let damaged = b"[[remote]]\nhost = \"worksh\xffp:47600\"\n";
        std::fs::write(path(), damaged).unwrap();
        let mut prefs = Prefs::load();
        assert_eq!(prefs, Prefs::default());
        assert_eq!(std::fs::read(path()).unwrap(), damaged, "loading destroyed the file it could not read");
        prefs.keyboard_click = !prefs.keyboard_click;
        prefs.save();
        assert_eq!(Prefs::load(), prefs, "the change was not saved");
        let kept = std::fs::read(path().with_extension("toml.broken"));
        assert_eq!(kept.expect("no copy was kept of the file that could not be read"), damaged);
        let _ = std::fs::remove_dir_all(&dir);
    }

    pub(super) static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
}

/// The blend the session starts with, before anyone has had an opinion about it.
const DEFAULT_DIRECTNESS: spatiand_audio::render::Directness = spatiand_audio::render::Directness {
    centred: 0.35,
    off_axis: 0.10,
    fade_by: 40.0 * std::f64::consts::PI / 180.0,
};

fn yes() -> bool {
    true
}

fn default_directness_centred() -> f32 {
    DEFAULT_DIRECTNESS.centred
}

fn default_directness_off_axis() -> f32 {
    DEFAULT_DIRECTNESS.off_axis
}

impl Prefs {
    /// The blend these preferences ask for.
    ///
    /// Clamped, because this file is edited by hand and a value outside nought to one is a
    /// gain, not a blend -- it would make the sound louder rather than plainer.
    pub fn directness(&self) -> spatiand_audio::render::Directness {
        spatiand_audio::render::Directness {
            centred: self.audio_directness_centred.clamp(0.0, 1.0),
            off_axis: self.audio_directness_off_axis.clamp(0.0, 1.0),
            ..DEFAULT_DIRECTNESS
        }
    }
}

/// The file as other builds of Spatiand read and write it.
#[cfg(test)]
mod toml_files {
    use super::*;

    // `testdata/` holds what this file is written as: what toml 0.8 wrote, but for the f32
    // figures (`testdata/toml-0.8` has 0.8's own; see `a_file_toml_0_8_wrote_reads_the_same`).
    // The machines are updated at different moments and share these files, so what this build
    // writes must be what the build before it read, and read back the same. Included rather
    // than read from the crate's folder: the Mac's and the Beam Pro's crates compile this file
    // as their own.
    const WRITTEN: [(&str, &str); 2] = [
        ("default", include_str!("../testdata/prefs-default.toml")),
        ("chosen", include_str!("../testdata/prefs-chosen.toml")),
    ];
    const WRITTEN_BY_TOML_0_8: [(&str, &str); 2] = [
        ("default", include_str!("../testdata/toml-0.8/prefs-default.toml")),
        ("chosen", include_str!("../testdata/toml-0.8/prefs-chosen.toml")),
    ];

    fn prefs(name: &str) -> Prefs {
        match name {
            "default" => Prefs::default(),
            _ => chosen(),
        }
    }

    fn chosen() -> Prefs {
        Prefs {
            keyboard_click: false,
            emoji_frequent: Vec::new(),
            spatial_audio: false,
            audio_directness_centred: 0.4,
            audio_directness_off_axis: 0.15,
            remote_microphone: false,
            pip_corner: spatiand_render::pip::Corner::TopLeft,
            pip_size: spatiand_render::pip::Size::Large,
            look: "dark".into(),
            steadiness: spatiand_track::Steadiness::Strong,
            pointer_hold_degrees: Some(1.5),
            pointer_hold_mouse_degrees: Some(0.25),
            compass_told: Vec::new(),
            remotes: vec![
                RemoteHost {
                    host: "workshop:47600".into(),
                    fingerprint: "3F:0A:9C:E1:44:7B:D2:10".into(),
                    launch: vec!["firestorm".into(), "secondlife".into()],
                    on_demand: false,
                },
                RemoteHost {
                    host: "littleotter.tail0a1b2.ts.net:47600".into(),
                    fingerprint: "\"quoted\" and \\ back".into(),
                    launch: Vec::new(),
                    on_demand: true,
                },
            ],
            figure_places: Default::default(),
        }
    }

    #[test]
    fn prefs_are_written_and_read_as_before() {
        for (name, before) in WRITTEN {
            let text = toml::to_string_pretty(&prefs(name)).unwrap();
            assert_eq!(text, before, "{name} is not written as it was");
            assert_eq!(toml::from_str::<Prefs>(&text).unwrap(), prefs(name), "{name}");
        }
    }

    #[test]
    fn a_file_toml_0_8_wrote_reads_the_same() {
        // The one difference toml 1.x made: an f32 (the two audio directness figures) is
        // written as the shortest decimal that is that f32 -- `0.35` -- where 0.8 wrote the
        // f64 it widens to, `0.3499999940395355`. Either text reads to the same f32 in either
        // version, so a file goes back and forth between builds unchanged in value.
        // They were written before there was a steadiness, which they read as the default.
        for (name, old) in WRITTEN_BY_TOML_0_8 {
            let expected = Prefs { steadiness: Default::default(), ..prefs(name) };
            assert_eq!(toml::from_str::<Prefs>(old).unwrap(), expected, "{name}");
        }
    }

    #[test]
    fn a_file_from_before_steadiness_holds_the_room_at_the_default() {
        let old = "look = \"dark\"\n";
        assert_eq!(toml::from_str::<Prefs>(old).unwrap().steadiness, spatiand_track::Steadiness::Medium);
        let chosen = "steadiness = \"off\"\n";
        assert_eq!(toml::from_str::<Prefs>(chosen).unwrap().steadiness, spatiand_track::Steadiness::Off);
        // One a newer build has and this one does not is the default, and the rest of the file
        // is read as it is: a level is not worth every other setting.
        let newer = "look = \"dark\"\nsteadiness = \"rock solid\"\n";
        let read = toml::from_str::<Prefs>(newer).unwrap();
        assert_eq!((read.steadiness, read.look.as_str()), (spatiand_track::Steadiness::Medium, "dark"));
    }

    #[test]
    fn the_look_is_where_the_applications_read_it() {
        // `spatiand_app` reads `look` from this file line by line, without a TOML parser.
        let text = toml::to_string_pretty(&chosen()).unwrap();
        assert!(text.lines().any(|l| l == "look = \"dark\""), "{text}");
    }

    #[test]
    fn where_each_pals_figure_was_put_is_kept_and_forgotten_when_put_back() {
        use crate::avatar::place::{Beside, Put, Side};
        use spatiand_render::pip::Corner;
        let mut prefs = Prefs { remotes: chosen().remotes, ..Prefs::default() };
        let mira = Put { beside: Some(Beside { side: Side::Above, along: 0.25, gap: 0.05 }), corner: None };
        prefs.figure_places.insert("pal:mira".into(), mira);
        prefs.figure_places.insert("pixel".into(), Put { beside: None, corner: Some(Corner::TopRight) });
        let text = toml::to_string_pretty(&prefs).unwrap();
        assert!(text.contains("[figure.\"pal:mira\".beside]") && text.contains("corner = \"top-right\""), "{text}");
        let read: Prefs = toml::from_str(&text).unwrap();
        assert_eq!(read, prefs);
        // A file from before has none, and every pal stands where the room puts it.
        assert!(toml::from_str::<Prefs>("look = \"dark\"\n").unwrap().figure_places.is_empty());
        // Put back both ways, a pal's is forgotten; put somewhere, kept.
        let mut kept = read;
        kept.place_figure(("pixel".into(), Put::default()));
        assert_eq!(kept.figure_places.keys().collect::<Vec<_>>(), ["pal:mira"]);
        kept.place_figure(("pal:ada".into(), Put { beside: None, corner: Some(Corner::BottomRight) }));
        assert_eq!(kept.figure_places.len(), 2);
    }
}
