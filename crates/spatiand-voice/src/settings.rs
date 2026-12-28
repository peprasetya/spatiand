//! What speech needs of the buddy's choices: hemera, the languages and words dictation hears
//! with, and its two models. Taken from the AI settings (`spatiand_ai`, `ai.json` in the folder
//! every paired machine shares, changed on the room's AI card); this has no file of its own.
//! It had one, `voice.json`, until 2026-11-19, which the AI settings were carried over from.

use spatiand_ai::AiSettings;

#[derive(Clone, Debug, PartialEq)]
pub struct VoiceSettings {
    /// hemera's address.
    pub hemera: String,
    /// The languages the buddy speaks, as Whisper names them. **Not a choice made per phrase**:
    /// with one, Whisper is told it; with several, Whisper hears which -- and a sentence that
    /// mixes them stays mixed.
    pub languages: Vec<String>,
    pub transcription_model: String,
    /// The small model that turns a phrase said into a terminal into what to type.
    pub cleanup_model: String,
    /// How hard it thinks (`spatiand_ai::Models::cleanup_effort`): "" not at all.
    pub cleanup_effort: String,
    /// The buddy's own names and words, put right when Whisper hears them nearly.
    pub words: Vec<String>,
    /// How long a pause ends a phrase, in milliseconds.
    pub pause_ms: u32,
    /// The folder every paired machine shares, where the glossary is (`glossary.rs`). None --
    /// settings made from nothing, a test's -- and only `words` is heard for.
    pub shared: Option<std::path::PathBuf>,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        VoiceSettings::of(&AiSettings::default())
    }
}

impl VoiceSettings {
    /// What speech needs of the AI settings.
    pub fn of(ai: &AiSettings) -> VoiceSettings {
        VoiceSettings {
            hemera: ai.hemera.clone(),
            languages: ai.dictation.languages.clone(),
            transcription_model: ai.models.transcription.clone(),
            cleanup_model: ai.models.cleanup.clone(),
            cleanup_effort: ai.models.cleanup_effort.clone(),
            words: ai.dictation.words.clone(),
            pause_ms: ai.dictation.pause_ms,
            shared: None,
        }
    }

    /// With the glossary kept in `folder`, the shared folder.
    pub fn in_folder(mut self, folder: &std::path::Path) -> VoiceSettings {
        self.shared = Some(folder.to_path_buf());
        self
    }

    /// The AI settings kept in `folder` (the shared folder), as speech needs them.
    pub fn load(folder: &std::path::Path) -> VoiceSettings {
        VoiceSettings::of(&AiSettings::load(folder)).in_folder(folder)
    }

    /// These settings as they are now, where they were read from a folder; as they are here where
    /// they were not, or cannot be read.
    pub fn again(&self) -> VoiceSettings {
        match self.shared.as_deref().map(|folder| (folder, AiSettings::read(folder))) {
            Some((folder, Ok(ai))) => VoiceSettings::of(&ai).in_folder(folder),
            _ => self.clone(),
        }
    }

    /// Whether hemera's address is set: with none, dictation does not listen
    /// ([`AiSettings::has_hemera`]).
    pub fn has_hemera(&self) -> bool {
        !self.hemera.trim().is_empty()
    }

    /// A sentence in the way the buddy speaks, for Whisper's prompt before they have said
    /// anything: punctuated, and mixing their languages as they do.
    pub fn primer(&self) -> &'static str {
        let has = |l: &str| self.languages.iter().any(|x| x == l);
        match (has("en"), has("id")) {
            (true, true) => "Oke, aku cek dulu ya. Nanti meeting-nya jam tiga, terus aku push ke branch main. Can you check the log?",
            (false, true) => "Oke, saya cek dulu ya. Nanti rapatnya jam tiga, setelah itu saya kirim hasilnya.",
            (true, false) => "Okay, let me check that first. The meeting is at three, and then I'll push to the main branch.",
            _ => "",
        }
    }

    /// The language to tell Whisper, if there is only one to tell.
    pub fn whisper_language(&self) -> Option<&str> {
        match self.languages.as_slice() {
            [one] => Some(one.as_str()),
            _ => None,
        }
    }
}

/// For the tests that ask a real hemera, by hand: `HEMERA`, else the address in the AI settings
/// saved on this machine -- the shared folder, found as the room and the SDK find it -- never the
/// defaults, which name none.
#[cfg(test)]
pub(crate) fn hemera_for_tests() -> String {
    std::env::var("HEMERA").unwrap_or_else(|_| {
        use std::path::PathBuf;
        let root = std::env::var_os("SPATIAND_APPS_CONFIG").map(PathBuf::from).unwrap_or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".config"))
                .join("spatiand")
        });
        AiSettings::load(&root.join("apps")).hemera
    })
}
