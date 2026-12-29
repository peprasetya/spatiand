//! The AI settings: what more than one app uses -- hemera's address, the models, dictation, and
//! text in pictures. Changed in the room's settings, on its AI card (`spatiand_shell::ai`).
//!
//! **One file, `ai.json`, in the folder every paired machine shares** (`~/.config/spatiand/apps`,
//! synchronised by spatiand-sync), so what is chosen on one machine is chosen on all of them, as
//! SpatiPal's settings always were. The room reads it (dictation, the card); every application
//! reads it through the SDK (`spatiand_app::ai::settings`), which also says when it changed.
//!
//! Until 2026-11-19 these were SpatiPal's: hemera and dictation in `voice.json`, the everyday and
//! the larger model in `assistant.json`. The first read of a folder with no `ai.json` makes one
//! from those, once ([`AiSettings::load`]); after that they are not read again. They are left as
//! they are, for a machine still running an older build.

use std::path::Path;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Where they are: `<the shared folder>/ai.json`.
pub const FILE: &str = "ai.json";

/// The older builds' files they were carried over from.
const OLDER_VOICE: &str = "voice.json";
const OLDER_ASSISTANT: &str = "assistant.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AiSettings {
    /// hemera's address, `http://name:12434`: every model and voice is there. **None until one is
    /// set** (empty, as a fresh install's settings are): what would ask hemera is then off,
    /// quietly, and what the buddy asks for says so ([`AiSettings::has_hemera`]).
    pub hemera: String,
    pub models: Models,
    pub dictation: Dictation,
    pub text_in_pictures: TextInPictures,
    /// **The host that keeps SpatiPal's mind**, by its fingerprint: the owner may have several
    /// (2026-12-19: "Assume user can have more multiple host, so select in ai setting"). Empty:
    /// none chosen, and of the hosts that are on the one with the lowest fingerprint keeps it.
    /// The one chosen keeps it while it is on; while it is off the others settle it as with none
    /// chosen, so that reminders are still said.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pal_host: String,
    /// What a newer build put in the file and this one does not know, written back as it was.
    #[serde(flatten)]
    pub kept: Map<String, Value>,
}

/// hemera's models, by name, each for what it does -- and how hard each of the three that write
/// text thinks (the owner, 2026-12-15: "the AI model selection for AI should able to change the
/// effort too... I have qwen4, I want to use it for all case... but different thinking effort").
///
/// **An effort** is "" -- the role's own way, as it always was: the everyday model and the
/// clean-up not thinking, the larger model thinking at its model's default -- or one of the words
/// hemera's list gives for the model (`hemera.thinking.efforts`: "xhigh", "high", "low", "off",
/// ...), or "off"/"on" for a model that can only be switched. A word the model does not take (its
/// model changed since, a pal names its own) is the role's own way: nothing is sent that hemera
/// would refuse (`spatiand_voice::hemera::thinking_fields`). An older build keeps them as they are
/// (`kept`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Models {
    /// The quick one, which every request goes to first: the assistant's answers.
    pub everyday: String,
    /// For what needs thought: the everyday one hands it over. The same model as the everyday
    /// one is fine: the request handed over is then that model at [`Models::larger_effort`].
    pub larger: String,
    /// Turns what is said into a terminal into the command to type.
    pub cleanup: String,
    /// How hard the everyday model thinks: "" not at all.
    pub everyday_effort: String,
    /// How hard the larger model thinks: "" at its model's default.
    pub larger_effort: String,
    /// How hard the clean-up model thinks: "" not at all.
    pub cleanup_effort: String,
    /// Reads the words in pictures. Empty for hemera's own choice: no model is named to it.
    pub reading: String,
    /// Writes down what is said (Whisper). Not offered on the card.
    pub transcription: String,
    #[serde(flatten)]
    pub kept: Map<String, Value>,
}

/// What dictation and the assistant's ears hear with.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Dictation {
    /// The languages the buddy speaks, as Whisper names them. **Not a choice made per phrase**:
    /// with one, Whisper is told it; with several, Whisper hears which -- and a sentence that
    /// mixes them stays mixed. None: Whisper decides.
    pub languages: Vec<String>,
    /// The buddy's own names and words, put right when Whisper hears them nearly.
    pub words: Vec<String>,
    /// How long a pause ends a phrase, in milliseconds. Not offered on the card.
    pub pause_ms: u32,
    #[serde(flatten)]
    pub kept: Map<String, Value>,
}

/// For choosing text in pictures (the owner, 2026-11-19: "the selection in primary, translate to
/// secondary. other, translate to primary"): Live Text in SpatiLoupe and SpatiReel
/// (`spatiand_app::live_text`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TextInPictures {
    /// A picture's words are read as soon as it is shown, ready to be chosen; else only when asked
    /// (the picture's menu: "Read the text").
    pub read_by_itself: bool,
    /// Text in this language is translated into the second; anything else into this one. A
    /// language's two-letter name (`en`).
    pub first_language: String,
    pub second_language: String,
    #[serde(flatten)]
    pub kept: Map<String, Value>,
}

/// The languages a picture's text may be translated between, by their two-letter names and as they
/// are called in English: what the AI card offers for the first and the second language
/// (`spatiand_shell::ai::LANGUAGES`, the same list: the shell depends on nothing, and the room's
/// test keeps the two alike), and what a translation names them by to the model.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("id", "Indonesian"),
    ("ms", "Malay"),
    ("jv", "Javanese"),
    ("su", "Sundanese"),
    ("zh", "Chinese"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("th", "Thai"),
    ("vi", "Vietnamese"),
    ("tl", "Tagalog"),
    ("hi", "Hindi"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("ar", "Arabic"),
    ("tr", "Turkish"),
    ("ru", "Russian"),
    ("el", "Greek"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("nl", "Dutch"),
    ("pt", "Portuguese"),
    ("it", "Italian"),
];

/// A language's name in English, or its code where it has none here.
pub fn language_name(code: &str) -> String {
    LANGUAGES.iter().find(|(c, _)| c.eq_ignore_ascii_case(code)).map(|(_, n)| n.to_string()).unwrap_or_else(|| code.to_string())
}

impl Default for AiSettings {
    fn default() -> Self {
        AiSettings {
            // No server: the author's own was named here until the first public release
            // (2026-11-20), and every fresh install asked a machine it could not reach.
            hemera: String::new(),
            models: Models::default(),
            dictation: Dictation::default(),
            text_in_pictures: TextInPictures::default(),
            pal_host: String::new(),
            kept: Map::new(),
        }
    }
}

impl Default for Models {
    fn default() -> Self {
        Models {
            // One model for both, at two efforts. The owner, 2026-12-19: "focus on qwen4, as it
            // will become my daily driver even for small task ... qwen4:magnitude for fast use
            // no think. For harder, use think." And of the clean-up, 2026-12-20: "with qwen4 no think too".
            everyday: "qwen4:magnitude".into(),
            larger: "qwen4:magnitude".into(),
            cleanup: "qwen4:magnitude".into(),
            // ("": the everyday one does not think; the larger thinks as its model does.)
            everyday_effort: String::new(),
            larger_effort: String::new(),
            cleanup_effort: String::new(),
            reading: String::new(),
            transcription: "whisper-large-v3-turbo".into(),
            kept: Map::new(),
        }
    }
}

impl Default for Dictation {
    fn default() -> Self {
        Dictation {
            languages: vec!["en".into(), "id".into()],
            words: [
                "Spatiand", "SpatiQuill", "SpatiShelf", "SpatiReel", "SpatiLoupe", "SpatiMesh", "SpatiWorld", "Steam Deck",
                "Beam Pro", "hemera",
            ]
            .iter()
            .map(|w| w.to_string())
            .collect(),
            pause_ms: 700,
            kept: Map::new(),
        }
    }
}

impl Default for TextInPictures {
    fn default() -> Self {
        TextInPictures { read_by_itself: true, first_language: "en".into(), second_language: "id".into(), kept: Map::new() }
    }
}

impl AiSettings {
    /// Whether hemera's address is set. Without one, nothing asks hemera by itself -- no picture
    /// is read as it is shown, SpatiPal does not listen, no list of models is fetched -- and what
    /// the buddy asks for says that the address is not set.
    pub fn has_hemera(&self) -> bool {
        !self.hemera.trim().is_empty()
    }

    /// **Whether every model these settings name is the buddy's own**: served by hemera, their
    /// own server, so that nothing a model is given leaves their machines. Today that is all there
    /// is -- one address, no provider and no key -- so it is true unless the file says something
    /// of a provider this build does not know (a newer build's `providers`, `provider`, `cloud`
    /// or `api_key`, kept as they came): then it is not, rather than guessed.
    ///
    /// **The rule that rests on it** (the owner, 2026-12-18): what the assistant is given beyond
    /// what the buddy sees -- a browser's cookies and storage, its other tabs and windows,
    /// private windows, the values of password and card fields
    /// ([`AiSettings::assistant_wide_access`]) -- is given because its models are private. A
    /// build that adds a provider must answer false here while any role is served by it.
    pub fn models_are_private(&self) -> bool {
        !["providers", "provider", "cloud", "api_key", "api_keys"].iter().any(|key| self.kept.get(*key).is_some_and(|v| !v.is_null()))
    }

    /// Whether the assistant has the wide access to a page (`spatiand_xr_surface_v1.page`): while
    /// every model is the buddy's own, or, with a provider's, only when the buddy has turned it
    /// on for that (`"assistant_wide_access_with_cloud": true`; no settings page writes it yet,
    /// as there is no provider yet).
    pub fn assistant_wide_access(&self) -> bool {
        self.models_are_private() || self.kept.get("assistant_wide_access_with_cloud").and_then(Value::as_bool) == Some(true)
    }

    /// The settings in `folder` (the shared folder), or the defaults when they cannot be read.
    ///
    /// With no `ai.json` there yet, they are made from what an older build kept (see the crate's
    /// note) and written, so that this happens once.
    pub fn load(folder: &Path) -> AiSettings {
        Self::read(folder).unwrap_or_default()
    }

    /// As [`AiSettings::load`], but a file that is there and cannot be read is an error, **not**
    /// the defaults -- so that a change is not saved over it with the rest lost (half a file, as
    /// a synchronisation is under way).
    pub fn read(folder: &Path) -> Result<AiSettings, String> {
        Ok(Self::read_there(folder)?.unwrap_or_else(|| Self::carry_over(folder)))
    }

    /// What the file in `folder` says; `None` while there is none.
    fn read_there(folder: &Path) -> Result<Option<AiSettings>, String> {
        let path = folder.join(FILE);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| format!("{} is not readable ({e}): left as it is", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Kept in `folder`, whole, through a temporary: a machine synchronising never reads half.
    pub fn save(&self, folder: &Path) -> Result<(), String> {
        self.write(folder, None, true).map(|_| ())
    }

    /// What an older build kept, in these settings' shape: `voice.json`'s fields as they were,
    /// and `assistant.json`'s `model` and `large_model`. What either lacks is the default.
    pub fn from_older(voice: Option<&Value>, assistant: Option<&Value>) -> AiSettings {
        let text = |file: Option<&Value>, key: &str| file.and_then(|f| f.get(key)).and_then(Value::as_str).map(str::to_string);
        let list = |file: Option<&Value>, key: &str| {
            file.and_then(|f| f.get(key)).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>())
        };
        let mut s = AiSettings::default();
        if let Some(v) = text(voice, "hemera") {
            s.hemera = v;
        }
        if let Some(v) = list(voice, "languages") {
            s.dictation.languages = v;
        }
        if let Some(v) = list(voice, "words") {
            s.dictation.words = v;
        }
        if let Some(v) = voice.and_then(|f| f.get("pause_ms")).and_then(Value::as_u64) {
            s.dictation.pause_ms = v.min(u32::MAX as u64) as u32;
        }
        if let Some(v) = text(voice, "transcription_model") {
            s.models.transcription = v;
        }
        if let Some(v) = text(voice, "cleanup_model") {
            s.models.cleanup = v;
        }
        if let Some(v) = text(assistant, "model") {
            s.models.everyday = v;
        }
        if let Some(v) = text(assistant, "large_model") {
            s.models.larger = v;
        }
        s
    }

    /// The first read of a folder with no `ai.json`: made from an older build's files, and
    /// written **with their time, not now's** -- a machine whose older files were behind
    /// another's then has the older `ai.json`, and the other's wins when they synchronise. With
    /// neither file, the defaults, and nothing written: a machine new to the folder must not hand
    /// its defaults to every other as the newest settings. With one that cannot be read (half
    /// of it synchronised), what can be read, and nothing written yet: the next read tries again.
    fn carry_over(folder: &Path) -> AiSettings {
        let older = |name: &str| -> Result<Option<(Value, Option<SystemTime>)>, ()> {
            let path = folder.join(name);
            match std::fs::read(&path) {
                Ok(bytes) => {
                    let value = serde_json::from_slice::<Value>(&bytes).map_err(|_| ())?;
                    Ok(Some((value, std::fs::metadata(&path).and_then(|m| m.modified()).ok())))
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(_) => Err(()),
            }
        };
        let (voice, assistant) = (older(OLDER_VOICE), older(OLDER_ASSISTANT));
        let readable = voice.is_ok() && assistant.is_ok();
        let (voice, assistant) = (voice.ok().flatten(), assistant.ok().flatten());
        let settings = Self::from_older(voice.as_ref().map(|(v, _)| v), assistant.as_ref().map(|(a, _)| a));
        if readable && (voice.is_some() || assistant.is_some()) {
            let when = [&voice, &assistant].into_iter().flatten().filter_map(|(_, at)| *at).max();
            // One that has come meanwhile -- another machine's, synchronised, or another program's
            // of this one -- is the newer: it is left as it is, and is the settings.
            if settings.write(folder, when, false) == Ok(false) {
                return Self::read_there(folder).ok().flatten().unwrap_or(settings);
            }
        }
        settings
    }

    /// Written whole, through a temporary of this one writing's own (two threads of a program read
    /// a folder first at once, and shared one), **the buddy's alone** (0600: their words are in
    /// it), dated `when` if given; `over` one that is there, or else only where none is. Whether it
    /// was written.
    fn write(&self, folder: &Path, when: Option<SystemTime>, over: bool) -> Result<bool, String> {
        use std::io::Write;
        use std::sync::atomic::{AtomicU32, Ordering};
        static WRITING: AtomicU32 = AtomicU32::new(0);
        let path = folder.join(FILE);
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        // A dot first: the synchronisation never sends a name that begins with one.
        let partial = folder.join(format!(".{FILE}.{}-{}.part", std::process::id(), WRITING.fetch_add(1, Ordering::Relaxed)));
        let written = (|| {
            std::fs::create_dir_all(folder)?;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(&partial)?;
            #[cfg(unix)]
            file.set_permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o600))?;
            file.write_all(text.as_bytes())?;
            if let Some(when) = when {
                file.set_modified(when)?;
            }
            drop(file);
            if !over {
                // A second name for it, which is given only where there is none; where a file may
                // have no second name (Android's), a look just before.
                match std::fs::hard_link(&partial, &path) {
                    Ok(()) => return Ok(true),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
                    Err(_) if path.exists() => return Ok(false),
                    Err(_) => {}
                }
            }
            std::fs::rename(&partial, &path).map(|()| true)
        })();
        if !over || written.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        written.map_err(|e: std::io::Error| format!("{}: {e}", path.display()))
    }
}

/// An address as it may be shown and written to a log: without the name and the password it may
/// have in it (`http://me:secret@name:12434`, for a hemera behind a door of its own), which the
/// requests are made with.
pub fn shown(address: &str) -> String {
    let from = address.find("://").map_or(0, |k| k + 3);
    let to = address[from..].find(['/', '?', '#']).map_or(address.len(), |k| from + k);
    match address[from..to].rfind('@') {
        Some(at) => format!("{}{}", &address[..from], &address[from + at + 1..]),
        None => address.to_string(),
    }
}

/// When `folder`'s settings last changed, and how long the file is: what a reader compares to
/// know they changed without reading them. `None` while there is no file.
pub fn stamp(folder: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(folder.join(FILE)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_assistants_wide_access_rests_on_every_model_being_the_buddys_own() {
        let own: AiSettings = serde_json::from_str(r#"{"hemera": "http://deepmagpie:12434"}"#).unwrap();
        assert!(own.models_are_private() && own.assistant_wide_access());
        assert!(AiSettings::default().assistant_wide_access());
        // A newer build's provider, which this one does not know: not private, rather than guessed.
        for cloud in [r#"{"providers": [{"name": "x", "api_key": "k"}]}"#, r#"{"provider": "x"}"#, r#"{"api_key": "k"}"#, r#"{"cloud": {}}"#] {
            let s: AiSettings = serde_json::from_str(cloud).unwrap();
            assert!(!s.models_are_private() && !s.assistant_wide_access(), "{cloud}");
        }
        // Unless the buddy turned it on for that.
        let on: AiSettings = serde_json::from_str(r#"{"provider": "x", "assistant_wide_access_with_cloud": true}"#).unwrap();
        assert!(!on.models_are_private() && on.assistant_wide_access());
        let null: AiSettings = serde_json::from_str(r#"{"provider": null}"#).unwrap();
        assert!(null.models_are_private());
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("spatiand-ai-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The owner's two files as SpatiPal wrote them, every value his own.
    fn older_files(dir: &Path) {
        std::fs::write(
            dir.join(OLDER_VOICE),
            r#"{"hemera": "http://hemera.example:9000", "languages": ["id"], "transcription_model": "whisper-large-v3",
                "cleanup_model": "ornith-1.5:9b", "words": ["Pixel", "Spatiand"], "pause_ms": 900}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join(OLDER_ASSISTANT),
            r#"{"on": true, "name": "Pixel", "model": "gemma4:e4b", "large_model": "Ornith-1.5:35b", "spoken": false}"#,
        )
        .unwrap();
    }

    #[test]
    fn an_older_builds_settings_are_carried_over_once_and_nothing_is_lost() {
        let dir = folder("carried");
        older_files(&dir);
        // Dated as they were changed, not as the carrying over was done.
        let changed = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_763_000_000);
        for name in [OLDER_VOICE, OLDER_ASSISTANT] {
            std::fs::File::options().write(true).open(dir.join(name)).unwrap().set_modified(changed).unwrap();
        }
        let s = AiSettings::load(&dir);
        assert_eq!(s.hemera, "http://hemera.example:9000");
        assert_eq!(s.dictation.languages, vec!["id".to_string()]);
        assert_eq!(s.dictation.words, vec!["Pixel".to_string(), "Spatiand".into()]);
        assert_eq!(s.dictation.pause_ms, 900);
        assert_eq!(s.models.transcription, "whisper-large-v3");
        assert_eq!(s.models.cleanup, "ornith-1.5:9b");
        assert_eq!(s.models.everyday, "gemma4:e4b");
        assert_eq!(s.models.larger, "Ornith-1.5:35b");
        // What the older files never had is the default.
        assert_eq!(s.models.reading, "");
        assert_eq!(s.text_in_pictures, TextInPictures::default());
        // Written, once, with the older files' time; they are left as they were.
        assert_eq!(stamp(&dir).unwrap().0, changed);
        assert_eq!(AiSettings::read(&dir).unwrap(), s);
        assert!(std::fs::read_to_string(dir.join(OLDER_ASSISTANT)).unwrap().contains("gemma4:e4b"));
        // Changed later in an older build: not carried again.
        std::fs::write(dir.join(OLDER_ASSISTANT), r#"{"model": "something-else"}"#).unwrap();
        assert_eq!(AiSettings::load(&dir).models.everyday, "gemma4:e4b");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An `ai.json` that comes between the look for one and the carrying over -- another machine's,
    /// synchronised -- is the newer, and stays; and threads that read a folder first at once each
    /// have the settings, never half of them.
    #[test]
    fn what_is_carried_over_goes_over_nothing_that_came_meanwhile() {
        let dir = folder("meanwhile");
        older_files(&dir);
        let mut theirs = AiSettings::default();
        theirs.hemera = "http://changed-on-another:12434".into();
        theirs.save(&dir).unwrap();
        assert_eq!(AiSettings::carry_over(&dir), theirs);
        assert_eq!(AiSettings::read(&dir).unwrap(), theirs);
        for _ in 0..200 {
            std::fs::remove_file(dir.join(FILE)).unwrap();
            std::thread::scope(|s| {
                let all: Vec<_> = (0..4).map(|_| s.spawn(|| AiSettings::read(&dir))).collect();
                for one in all {
                    assert_eq!(one.join().unwrap().unwrap().hemera, "http://hemera.example:9000");
                }
            });
        }
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).filter(|n| n.starts_with('.')).collect();
        assert!(names.is_empty(), "{names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_store_that_has_values_is_not_overwritten() {
        let dir = folder("kept");
        let mut mine = AiSettings::default();
        mine.hemera = "http://elsewhere:12434".into();
        mine.models.reading = "pp-ocrv6".into();
        mine.text_in_pictures.second_language = "ja".into();
        mine.save(&dir).unwrap();
        let before = stamp(&dir);
        older_files(&dir);
        assert_eq!(AiSettings::load(&dir), mine);
        assert_eq!(stamp(&dir), before, "the store is not written again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fresh_install_names_no_hemera_and_a_saved_address_is_still_used() {
        // The defaults name no server, nor the author's machine among the buddy's words.
        let fresh = AiSettings::default();
        assert_eq!(fresh.hemera, "");
        assert!(!fresh.has_hemera());
        assert!(!fresh.dictation.words.iter().any(|w| w.eq_ignore_ascii_case("deepmagpie")));
        assert!(fresh.dictation.words.iter().any(|w| w == "hemera") && fresh.dictation.words.iter().any(|w| w == "Spatiand"));
        let dir = folder("fresh");
        assert!(!AiSettings::load(&dir).has_hemera());
        // An ai.json that names one is read as it was: the owner's machines name theirs.
        std::fs::write(dir.join(FILE), r#"{"hemera": "http://100.67.14.85:12434", "models": {"everyday": "neohorse-1:4b"}}"#).unwrap();
        let saved = AiSettings::load(&dir);
        assert_eq!(saved.hemera, "http://100.67.14.85:12434");
        assert!(saved.has_hemera());
        // Blank is none.
        std::fs::write(dir.join(FILE), r#"{"hemera": "  "}"#).unwrap();
        assert!(!AiSettings::load(&dir).has_hemera());
        // An older build's voice.json with no address carries none over; with one, it is taken.
        assert_eq!(AiSettings::from_older(Some(&serde_json::json!({"languages": ["id"]})), None).hemera, "");
        assert_eq!(AiSettings::from_older(Some(&serde_json::json!({"hemera": "http://deepmagpie:12434"})), None).hemera, "http://deepmagpie:12434");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_new_to_the_settings_gets_the_defaults_and_writes_nothing() {
        let dir = folder("new");
        assert_eq!(AiSettings::load(&dir), AiSettings::default());
        assert!(stamp(&dir).is_none(), "defaults written would be newer than every other machine's");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn half_an_older_file_is_not_carried_over_until_it_is_whole() {
        let dir = folder("half");
        older_files(&dir);
        std::fs::write(dir.join(OLDER_VOICE), r#"{"hemera": "http://hem"#).unwrap();
        let s = AiSettings::load(&dir);
        assert_eq!(s.models.everyday, "gemma4:e4b", "what can be read is used");
        assert!(stamp(&dir).is_none(), "and nothing is written yet");
        older_files(&dir);
        assert_eq!(AiSettings::load(&dir).hemera, "http://hemera.example:9000");
        assert!(stamp(&dir).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_store_that_cannot_be_read_is_an_error_and_is_left_alone() {
        let dir = folder("broken");
        std::fs::write(dir.join(FILE), r#"{"hemera": "#).unwrap();
        assert!(AiSettings::read(&dir).is_err());
        assert_eq!(AiSettings::load(&dir), AiSettings::default());
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), r#"{"hemera": "#);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_a_newer_build_added_is_written_back_as_it_was() {
        let dir = folder("newer");
        std::fs::write(
            dir.join(FILE),
            r#"{"hemera": "http://h:1", "models": {"everyday": "a", "speaking": "voxcpm3"}, "later": {"x": 1}}"#,
        )
        .unwrap();
        let mut s = AiSettings::load(&dir);
        assert_eq!(s.models.everyday, "a");
        assert_eq!(s.models.larger, Models::default().larger);
        s.hemera = "http://h:2".into();
        s.save(&dir).unwrap();
        let written: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(FILE)).unwrap()).unwrap();
        assert_eq!(written["hemera"], "http://h:2");
        assert_eq!(written["models"]["speaking"], "voxcpm3");
        assert_eq!(written["later"]["x"], 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn efforts_are_none_in_an_older_file_and_kept_through_a_round_trip() {
        let dir = folder("efforts");
        // ai.json as the builds before 2026-12-15 wrote it: no efforts, each the role's own way.
        std::fs::write(
            dir.join(FILE),
            r#"{"hemera": "http://h:1", "models": {"everyday": "qwen4:magnitude", "larger": "qwen4:magnitude", "cleanup": "neohorse-1:4b", "reading": "", "transcription": "whisper-large-v3-turbo"}}"#,
        )
        .unwrap();
        let mut s = AiSettings::load(&dir);
        assert_eq!((s.models.everyday_effort.as_str(), s.models.larger_effort.as_str(), s.models.cleanup_effort.as_str()), ("", "", ""));
        assert!(s.models.kept.is_empty());
        s.models.everyday_effort = "off".into();
        s.models.larger_effort = "high".into();
        s.models.cleanup_effort = "low".into();
        s.save(&dir).unwrap();
        let written: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(FILE)).unwrap()).unwrap();
        assert_eq!(written["models"]["everyday_effort"], "off");
        assert_eq!(written["models"]["larger_effort"], "high");
        assert_eq!(AiSettings::load(&dir), s);
        // An older build reads them as what it does not know, and writes them back as they were.
        #[derive(Serialize, Deserialize)]
        struct OlderModels {
            everyday: String,
            larger: String,
            #[serde(flatten)]
            kept: Map<String, Value>,
        }
        let older: OlderModels = serde_json::from_value(written["models"].clone()).unwrap();
        assert_eq!(older.kept["cleanup_effort"], "low");
        let back = serde_json::to_value(&older).unwrap();
        assert_eq!(back["larger_effort"], "high");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_address_is_shown_without_its_password() {
        for (address, is) in [
            ("http://me:secret@hemera.example:12434/way?x=a@b", "http://hemera.example:12434/way?x=a@b"),
            ("http://me:se@cret@10.0.0.1:1", "http://10.0.0.1:1"),
            ("me:secret@hemera", "hemera"),
            ("http://deepmagpie:12434", "http://deepmagpie:12434"),
            ("http://h/a@b", "http://h/a@b"),
            ("", ""),
            ("://@", "://"),
        ] {
            assert_eq!(shown(address), is);
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_store_is_the_buddy_s_alone_and_leaves_no_temporary() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("mode");
        AiSettings::default().save(&dir).unwrap();
        assert_eq!(std::fs::metadata(dir.join(FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec![FILE.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
