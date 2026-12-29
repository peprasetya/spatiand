//! The AI card: what more than one app uses, in one place in the settings -- hemera's address,
//! the models, dictation, and text in pictures (the owner, 2026-11-19: "model selection *need to
//! put in general for model selection, as it may impact other app too").
//!
//! The shell keeps no settings. The compositor hands the card what they are ([`AiView`]) and what
//! hemera offers ([`Offered`]); the card says what the buddy changed ([`AiAction`]), and is handed
//! the settings again once they are kept -- in the file every paired machine shares
//! (`crates/spatiand/src/ai.rs`).
//!
//! A list with a page under some of its rows: a model or a language is chosen from a list of its
//! own, the buddy's words are a list to forget from and add to, the words dictation learnt by
//! itself a list to forget from (a wrong lesson undone), and hemera's address and a new word are
//! typed, as a computer's address is on the remote computers page.

use crate::grid::Direction;

/// The settings, as the card shows them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AiView {
    pub hemera: String,
    pub everyday: String,
    pub larger: String,
    pub cleanup: String,
    /// How hard each of the three thinks: "" its role's own way (`spatiand_ai::Models`), else one
    /// of the words hemera gives for its model, or "off"/"on" for a model with only the switch.
    pub everyday_effort: String,
    pub larger_effort: String,
    pub cleanup_effort: String,
    /// Empty: hemera's choice.
    pub reading: String,
    /// Dictation's languages, as Whisper names them (`en`).
    pub languages: Vec<String>,
    pub words: Vec<String>,
    /// The names dictation has learnt by itself (`spatiand_voice::glossary`), the latest first.
    pub learnt: Vec<LearntWord>,
    /// How many more were only gathered, from repositories and window titles, and never said.
    pub gathered: usize,
    pub read_by_itself: bool,
    pub first_language: String,
    pub second_language: String,
    /// The host chosen to keep SpatiPal's mind, by its fingerprint: "" any that is on.
    pub pal_host: String,
    /// The hosts on the buddy's list, to choose from: fingerprint and name.
    pub hosts: Vec<(String, String)>,
}

/// A name dictation has learnt by itself, as the card shows it: the shell knows nothing of the
/// glossary, so the room hands it over in words.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LearntWord {
    /// As it is spelled.
    pub word: String,
    /// Beside it, short: "taught", "said 3 times".
    pub note: String,
    /// What was written for it before, as the glossary keeps it (lower case).
    pub heard: Vec<String>,
}

/// What hemera offers, as last asked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Offered {
    /// Asked, and not answered yet.
    pub asking: bool,
    /// Its models that write text, by name.
    pub models: Vec<String>,
    /// Its models that read text in pictures.
    pub readers: Vec<String>,
    /// The one it reads with when none is named.
    pub reader_default: Option<String>,
    /// What each of its text models that think may be set to, besides Default; a model of
    /// `models` not here does not think.
    pub efforts: Vec<Efforts>,
    /// Why it could not be asked, for the buddy: a whole sentence.
    pub trouble: Option<String>,
}

/// What a text model that thinks may be set to: hemera's `thinking` for it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Efforts {
    pub model: String,
    /// Its efforts in hemera's order, or "off" and "on" for a model with only the switch.
    pub choices: Vec<String>,
    /// The effort it thinks at when none is named, where hemera says.
    pub default: Option<String>,
}

impl Offered {
    /// What hemera says `model` may be set to: `None` while it has not said (not answered, or
    /// `model` is not among its models), `Some(None)` for a model that does not think.
    pub fn efforts_of(&self, model: &str) -> Option<Option<&Efforts>> {
        if !self.models.iter().any(|m| m == model) {
            return None;
        }
        Some(self.efforts.iter().find(|e| e.model == model && !e.choices.is_empty()))
    }

    /// Whether `effort` may stay set for `model`: Default always, a word only if hemera offers it
    /// for that model -- or while hemera has not said.
    pub fn effort_fits(&self, model: &str, effort: &str) -> bool {
        match self.efforts_of(model) {
            _ if effort.is_empty() => true,
            None => true,
            Some(None) => false,
            Some(Some(e)) => e.choices.iter().any(|c| c == effort),
        }
    }
}

/// An effort as the card shows it: Default for none named, hemera's words in plain English.
pub fn effort_name(effort: &str) -> String {
    match effort {
        "" => "Default".into(),
        "xhigh" => "Extra high".into(),
        word => {
            let mut c = word.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        }
    }
}

/// One of the models the card chooses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    Everyday,
    Larger,
    Cleanup,
    Reading,
}

impl Model {
    pub fn label(self) -> &'static str {
        match self {
            Model::Everyday => "Everyday model",
            Model::Larger => "Larger model",
            Model::Cleanup => "Terminal clean-up model",
            Model::Reading => "Text reading model",
        }
    }

    /// The row of its thinking effort: only the three that write text have one.
    pub fn effort_label(self) -> Option<&'static str> {
        match self {
            Model::Everyday => Some("Everyday model's thinking"),
            Model::Larger => Some("Larger model's thinking"),
            Model::Cleanup => Some("Clean-up model's thinking"),
            Model::Reading => None,
        }
    }

    /// What Default is for it: its role's own way, as it always was.
    fn effort_default(self, model_default: Option<&str>) -> String {
        match (self, model_default) {
            (Model::Larger, Some(d)) => format!("Default: it thinks as its model does when nothing is said ({}).", effort_name(d).to_lowercase()),
            (Model::Larger, None) => "Default: it thinks as its model does when nothing is said.".into(),
            _ => "Default: it answers without thinking.".into(),
        }
    }

    /// What it does, for the card's paragraph.
    fn does(self) -> &'static str {
        match self {
            Model::Everyday => "The quick model every request goes to first: SpatiPal's answers, and any app's quick questions.",
            Model::Larger => "For what needs thought: the everyday model hands such a request over to it.",
            Model::Cleanup => "Turns what is said into a terminal into the command to type, before it is shown to you.",
            Model::Reading => "Reads the words in pictures. hemera's choice is the one it reads with when none is named.",
        }
    }
}

/// One of the two languages of text in pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    First,
    Second,
}

impl Language {
    pub fn label(self) -> &'static str {
        match self {
            Language::First => "First language",
            Language::Second => "Second language",
        }
    }
}

/// What the buddy changed: for the compositor to keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiAction {
    Hemera(String),
    /// A model chosen. For [`Model::Reading`], empty is hemera's choice. Its thinking effort, if
    /// the new model does not take it, is to go back to Default ([`Offered::effort_fits`]).
    Model(Model, String),
    /// How hard a model thinks: "" Default.
    Effort(Model, String),
    /// The languages dictation hears.
    Languages(Vec<String>),
    AddWord(String),
    ForgetWord(String),
    /// A mishearing of a learnt name forgotten: `heard` is no longer put right as `word`.
    UnlearnHeard { word: String, heard: String },
    /// A learnt name forgotten, on every machine: not gathered again, only taught again.
    ForgetLearnt(String),
    ReadByItself(bool),
    /// The host that keeps SpatiPal's mind, by its fingerprint: "" any that is on.
    PalHost(String),
    /// The first and the second language of text in pictures: choosing for one the language the
    /// other had swaps them, so that the two are never the same.
    TextLanguages(String, String),
}

/// The languages a picture's text may be translated between, by their two-letter names and as
/// they are called in English. Whisper names dictation's languages the same way.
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
    LANGUAGES.iter().find(|(c, _)| *c == code).map(|(_, n)| n.to_string()).unwrap_or_else(|| code.to_string())
}

/// Dictation's languages as they are stepped through, as SpatiPal's settings did: the owner's
/// two together, each alone, and none (Whisper decides).
const SPOKEN: [&[&str]; 4] = [&["en", "id"], &["en"], &["id"], &[]];

/// What every row about text in pictures says under the list.
const TEXT_NOTE: &str = "Text in the first language is translated into the second; anything else into the first. For \
                         the text in pictures and paused films in SpatiLoupe and SpatiReel.";

/// The row that adds a word, after the words.
pub const ADD_WORD: &str = "Add a word";

/// The most rows the learnt words' page shows: the latest come first.
const MOST_LEARNT: usize = 200;

/// hemera's address, as its row shows it when there is none (a fresh install's).
const NOT_SET: &str = "Not set";

/// Why the model pages offer nothing of hemera's when it has no address: not an error.
const NO_HEMERA: &str = "hemera's address is not set: its models are offered here once it is.";

/// Where the card is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    List,
    /// Choosing a model, from hemera's.
    Model(Model),
    /// Choosing how hard a model thinks, from what hemera says its model takes.
    Effort(Model),
    /// Choosing a language of text in pictures.
    Language(Language),
    /// The buddy's own words: each one, to forget, and adding another.
    Words,
    /// The names dictation learnt by itself, and their mishearings: each one, to forget.
    Learnt,
    /// Typing hemera's address.
    Hemera,
    /// Typing a word to add.
    NewWord,
}

/// A row of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Heading(&'static str),
    Hemera,
    Model(Model),
    /// Shown only for a model that thinks ([`Ai::items`]).
    Effort(Model),
    Languages,
    Words,
    Learnt,
    ReadByItself,
    Language(Language),
    PalHost,
}

/// The list, in its order: the server first, as everything is on it; then what is chosen there.
const LIST: &[Item] = &[
    Item::Hemera,
    Item::Heading("Models"),
    Item::Model(Model::Everyday),
    Item::Effort(Model::Everyday),
    Item::Model(Model::Larger),
    Item::Effort(Model::Larger),
    Item::Model(Model::Cleanup),
    Item::Effort(Model::Cleanup),
    Item::Model(Model::Reading),
    Item::Heading("SpatiPal"),
    Item::PalHost,
    Item::Heading("Dictation"),
    Item::Languages,
    Item::Words,
    Item::Learnt,
    Item::Heading("Text in pictures"),
    Item::ReadByItself,
    Item::Language(Language::First),
    Item::Language(Language::Second),
];

/// A row of the learnt words' page: a mishearing, or a name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Learnt {
    Heard { word: String, heard: String },
    Word { word: String, note: String },
}

/// A row, as drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiRow {
    pub label: String,
    /// Set to the right, dimmer: what it is now.
    pub value: Option<String>,
    /// The name of the group the rows under it belong to: never chosen.
    pub heading: bool,
}

impl AiRow {
    fn with(label: impl Into<String>, value: impl Into<String>) -> AiRow {
        AiRow { label: label.into(), value: Some(value.into()), heading: false }
    }

    fn plain(label: impl Into<String>) -> AiRow {
        AiRow { label: label.into(), value: None, heading: false }
    }
}

/// The card's state.
#[derive(Debug, Clone, Default)]
pub struct Ai {
    view: AiView,
    offered: Offered,
    page: Page,
    cursor: usize,
    /// The list's cursor while one of its pages is open, to come back to.
    list_cursor: usize,
    /// The words page's, while a word is typed.
    words_cursor: usize,
    typed: String,
    /// The word chosen once, to be chosen again to forget: a card has no question to ask.
    armed: Option<usize>,
    /// What went wrong keeping the last change, until the next is kept.
    note: Option<String>,
}

impl Ai {
    /// Opened from the settings: at the list, where it was left.
    pub fn open(&mut self) {
        if self.page != Page::List {
            self.cursor = self.list_cursor;
        }
        self.page = Page::List;
        self.armed = None;
        self.typed.clear();
        self.off_heading(true);
    }

    /// The settings as they are kept. The cursor stays on its row, or the last there is.
    pub fn set_view(&mut self, view: AiView) {
        let place = self.place();
        self.view = view;
        self.armed = None;
        self.keep_place(place);
        self.on_a_row();
    }

    /// The list's rows the cursor is on, and is to come back to: kept on them when a thinking row
    /// comes or goes above them.
    fn place(&self) -> (Option<Item>, Option<Item>) {
        let items = self.items();
        let on = if self.page == Page::List { items.get(self.cursor).copied() } else { None };
        (on, items.get(self.list_cursor).copied())
    }

    fn keep_place(&mut self, (on, back): (Option<Item>, Option<Item>)) {
        let items = self.items();
        let at = |item: Option<Item>| item.and_then(|i| items.iter().position(|x| *x == i));
        if let Some(at) = at(on) {
            self.cursor = at;
        }
        if let Some(at) = at(back) {
            self.list_cursor = at;
        }
    }

    /// What hemera offers, as it answers. A model's page open meanwhile keeps its cursor on the
    /// model it was on, wherever hemera's list puts it.
    pub fn set_offered(&mut self, offered: Offered) {
        let on = match self.page {
            Page::Model(m) => self.choices(m).get(self.cursor).cloned(),
            Page::Effort(m) => self.effort_choices(m).get(self.cursor).cloned(),
            _ => None,
        };
        let place = self.place();
        self.offered = offered;
        self.keep_place(place);
        match (self.page, on) {
            (Page::Model(m), Some(name)) => {
                if let Some(at) = self.choices(m).iter().position(|c| *c == name) {
                    self.cursor = at;
                }
            }
            (Page::Effort(m), Some(word)) => {
                if let Some(at) = self.effort_choices(m).iter().position(|c| *c == word) {
                    self.cursor = at;
                }
            }
            _ => {}
        }
        self.on_a_row();
    }

    /// What went wrong keeping a change, said on the card until the next is kept; `None` once one is.
    pub fn set_note(&mut self, note: Option<String>) {
        self.note = note;
    }

    pub fn view(&self) -> &AiView {
        &self.view
    }

    pub fn offered(&self) -> &Offered {
        &self.offered
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Whether the card is asking for text: hemera's address, or a word.
    pub fn typing(&self) -> bool {
        matches!(self.page, Page::Hemera | Page::NewWord)
    }

    pub fn typed(&self) -> &str {
        &self.typed
    }

    /// Whether hemera's address is set: with none, nothing asks hemera.
    fn has_hemera(&self) -> bool {
        !self.view.hemera.trim().is_empty()
    }

    /// The models a model's page offers, the one in use among them: hemera's, with the one in use
    /// first if hemera has not said it (not answered yet, or not offering it any more).
    fn choices(&self, model: Model) -> Vec<String> {
        let now = self.model(model).to_string();
        let mut choices = match model {
            Model::Reading => {
                let mut c = vec![String::new()];
                c.extend(self.offered.readers.iter().cloned());
                c
            }
            _ => self.offered.models.clone(),
        };
        if !choices.contains(&now) {
            choices.insert(0, now);
        }
        choices
    }

    /// The list's rows: a model's thinking only where hemera says its model thinks -- or, while
    /// hemera has not said, where one is set.
    fn items(&self) -> Vec<Item> {
        LIST.iter()
            .copied()
            .filter(|item| match *item {
                Item::Effort(m) => match self.offered.efforts_of(self.model(m)) {
                    Some(Some(_)) => true,
                    Some(None) => false,
                    None => !self.effort(m).is_empty(),
                },
                _ => true,
            })
            .collect()
    }

    /// How hard `model` thinks, as kept: "" Default.
    fn effort(&self, model: Model) -> &str {
        match model {
            Model::Everyday => &self.view.everyday_effort,
            Model::Larger => &self.view.larger_effort,
            Model::Cleanup => &self.view.cleanup_effort,
            Model::Reading => "",
        }
    }

    /// What a model's thinking page offers: Default, then what hemera says its model takes, in
    /// hemera's order -- with the one kept after Default if hemera has not said it.
    fn effort_choices(&self, model: Model) -> Vec<String> {
        let mut choices = vec![String::new()];
        if let Some(Some(e)) = self.offered.efforts_of(self.model(model)) {
            choices.extend(e.choices.iter().cloned());
        }
        let now = self.effort(model).to_string();
        if !choices.contains(&now) {
            choices.insert(1, now);
        }
        choices
    }

    /// The default effort hemera names for `model`'s model.
    fn model_default(&self, model: Model) -> Option<&str> {
        self.offered.efforts_of(self.model(model)).flatten().and_then(|e| e.default.as_deref())
    }

    fn model(&self, model: Model) -> &str {
        match model {
            Model::Everyday => &self.view.everyday,
            Model::Larger => &self.view.larger,
            Model::Cleanup => &self.view.cleanup,
            Model::Reading => &self.view.reading,
        }
    }

    fn language(&self, language: Language) -> &str {
        match language {
            Language::First => &self.view.first_language,
            Language::Second => &self.view.second_language,
        }
    }

    /// A model's name as a row shows it: hemera's choice for none.
    fn model_name(name: &str) -> String {
        if name.is_empty() {
            "hemera's choice".into()
        } else {
            name.to_string()
        }
    }

    /// Dictation's languages, in words.
    fn spoken(languages: &[String]) -> String {
        match languages.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            ["en", "id"] => "English and Indonesian, mixed".into(),
            [] => "Any (Whisper decides)".into(),
            [one] => language_name(one),
            several => several.iter().map(|c| language_name(c)).collect::<Vec<_>>().join(", "),
        }
    }

    /// The host chosen, as the list says it.
    fn pal_host_name(&self) -> String {
        if self.view.pal_host.is_empty() {
            return if self.view.hosts.is_empty() { "None on your list" } else { "Any that is on" }.to_string();
        }
        match self.view.hosts.iter().find(|(fp, _)| fp.eq_ignore_ascii_case(&self.view.pal_host)) {
            Some((_, name)) => name.clone(),
            None => "One no longer on your list".to_string(),
        }
    }

    fn words_value(&self) -> String {
        match self.view.words.len() {
            0 => "None".into(),
            1 => "1 word".into(),
            n => format!("{n} words"),
        }
    }

    fn learnt_value(&self) -> String {
        match self.view.learnt.len() {
            0 => "None yet".into(),
            1 => "1 word".into(),
            n => format!("{n} words"),
        }
    }

    /// The learnt words' page: the mishearings first -- a wrong one is what puts right what was
    /// said rightly -- then the names, at most [`MOST_LEARNT`] rows.
    fn learnt_rows(&self) -> Vec<Learnt> {
        let heard = self.view.learnt.iter().flat_map(|l| l.heard.iter().map(|h| Learnt::Heard { word: l.word.clone(), heard: h.clone() }));
        let words = self.view.learnt.iter().map(|l| Learnt::Word { word: l.word.clone(), note: l.note.clone() });
        heard.chain(words).take(MOST_LEARNT).collect()
    }

    /// The rows of the page on show.
    pub fn rows(&self) -> Vec<AiRow> {
        match self.page {
            Page::List => self
                .items()
                .iter()
                .map(|item| match *item {
                    Item::Heading(name) => AiRow { label: name.into(), value: None, heading: true },
                    Item::Hemera => AiRow::with("hemera's address", if self.has_hemera() { self.view.hemera.as_str() } else { NOT_SET }),
                    Item::Model(m) => AiRow::with(m.label(), Self::model_name(self.model(m))),
                    Item::Effort(m) => AiRow::with(m.effort_label().unwrap_or_default(), effort_name(self.effort(m))),
                    Item::PalHost => AiRow::with("Its host", self.pal_host_name()),
                    Item::Languages => AiRow::with("Languages spoken", Self::spoken(&self.view.languages)),
                    Item::Words => AiRow::with("Your own words", self.words_value()),
                    Item::Learnt => AiRow::with("Learnt words", self.learnt_value()),
                    Item::ReadByItself => AiRow::with("Read text in pictures by itself", if self.view.read_by_itself { "On" } else { "Off" }),
                    Item::Language(l) => AiRow::with(l.label(), language_name(self.language(l))),
                })
                .collect(),
            Page::Model(m) => {
                let now = self.model(m);
                self.choices(m)
                    .iter()
                    .map(|name| {
                        let label = Self::model_name(name);
                        if name == now {
                            AiRow::with(label, "In use")
                        } else {
                            AiRow::plain(label)
                        }
                    })
                    .collect()
            }
            Page::Effort(m) => {
                let now = self.effort(m);
                self.effort_choices(m).iter().map(|e| if e == now { AiRow::with(effort_name(e), "In use") } else { AiRow::plain(effort_name(e)) }).collect()
            }
            Page::Language(l) => {
                let now = self.language(l);
                LANGUAGES.iter().map(|(code, name)| if *code == now { AiRow::with(*name, "In use") } else { AiRow::plain(*name) }).collect()
            }
            Page::Words => {
                let mut rows: Vec<AiRow> = self
                    .view
                    .words
                    .iter()
                    .enumerate()
                    .map(|(i, w)| if self.armed == Some(i) { AiRow::with(w.clone(), "A again to forget") } else { AiRow::plain(w.clone()) })
                    .collect();
                rows.push(AiRow::plain(ADD_WORD));
                rows
            }
            Page::Learnt => self
                .learnt_rows()
                .into_iter()
                .enumerate()
                .map(|(i, row)| {
                    let (label, value) = match row {
                        Learnt::Heard { word, heard } => (format!("{heard} \u{2192} {word}"), None),
                        Learnt::Word { word, note } => (word, Some(note)),
                    };
                    match (self.armed == Some(i), value) {
                        (true, _) => AiRow::with(label, "A again to forget"),
                        (false, Some(note)) if !note.is_empty() => AiRow::with(label, note),
                        (false, _) => AiRow::plain(label),
                    }
                })
                .collect(),
            // What is being typed, with a bar where the next letter goes.
            Page::Hemera | Page::NewWord => vec![AiRow::plain(format!("{}\u{2502}", self.typed))],
        }
    }

    pub fn title(&self) -> String {
        match self.page {
            Page::List => "AI".into(),
            Page::Model(m) => m.label().into(),
            Page::Effort(m) => m.effort_label().unwrap_or_default().into(),
            Page::Language(l) => l.label().into(),
            Page::Words => "Your own words".into(),
            Page::Learnt => "Learnt words".into(),
            Page::Hemera => "hemera's address".into(),
            Page::NewWord => ADD_WORD.into(),
        }
    }

    pub fn footer(&self) -> &'static str {
        match self.page {
            Page::List => "[A] Change  [B] Back",
            Page::Model(_) | Page::Effort(_) | Page::Language(_) => "[A] Choose  [B] Back",
            Page::Words | Page::Learnt => "[A] Select  [B] Back",
            Page::Hemera | Page::NewWord => "[Enter] Keep  [B] Back",
        }
    }

    /// The paragraph under the rows: what the row the cursor is on does, or where the card is.
    pub fn detail(&self) -> String {
        let detail = match self.page {
            Page::List => match self.items().get(self.cursor) {
                Some(Item::Hemera) if !self.has_hemera() => "Where hemera answers: the server every model and voice is on. None is set, so \
                                                              dictation, SpatiPal, translation and reading text in pictures are off until one \
                                                              is. Choose to type its address."
                    .to_string(),
                Some(Item::Hemera) => "Where hemera answers: the server every model and voice is on. Dictation, SpatiPal and any app that \
                                       asks a model go there, on every device. Choose to change it, or clear it to turn them off."
                    .to_string(),
                Some(Item::Model(m)) if !self.has_hemera() => format!("{} {NO_HEMERA}", m.does()),
                Some(Item::Model(m)) => match &self.offered.trouble {
                    Some(why) => format!("{} {why}", m.does()),
                    None => format!("{} Choose from hemera's models.", m.does()),
                },
                Some(Item::Effort(m)) => format!(
                    "How hard the {} thinks before it answers. {} Choose to change.",
                    m.label().to_lowercase(),
                    m.effort_default(self.model_default(*m))
                ),
                Some(Item::PalHost) if self.view.hosts.is_empty() => "The computer that keeps SpatiPal's mind: its conversation, its memory and \
                                                                      its reminders. None is on your list of computers: SpatiPal answers \
                                                                      nothing until one that runs Spatiand's host is added there."
                    .to_string(),
                Some(Item::PalHost) => "The computer that keeps SpatiPal's mind: its conversation, its memory and its reminders. This device \
                                        is its window, ears and voice. With several hosts, choose the one; while that one is off, or with \
                                        Any that is on, the hosts settle it between them. Choose to change."
                    .to_string(),
                Some(Item::Languages) => "The languages you speak, for dictation and SpatiPal's ears. With one, Whisper is told it; with \
                                          several, it hears which, and a sentence that mixes them stays mixed. Choose to change."
                    .to_string(),
                Some(Item::Words) => {
                    let words = if self.view.words.is_empty() { "none yet".to_string() } else { self.view.words.join(", ") };
                    format!("Names and words of your own, written as you spell them when dictation hears them nearly: {words}. Choose to add one or forget one.")
                }
                Some(Item::Learnt) => {
                    let gathered = match self.view.gathered {
                        0 => String::new(),
                        1 => " 1 more was gathered from your repositories and window titles.".to_string(),
                        n => format!(" {n} more were gathered from your repositories and window titles."),
                    };
                    format!(
                        "Names dictation has learnt by itself: from what you put right, what you told SpatiPal, and what it \
                         recognised.{gathered} Choose to see them and forget one learnt wrongly."
                    )
                }
                Some(Item::ReadByItself) => {
                    let what = if self.view.read_by_itself {
                        "On: a picture's words are read as soon as it is shown, ready to be chosen."
                    } else {
                        "Off: a picture's words are read only when you ask."
                    };
                    format!("{what} {TEXT_NOTE}")
                }
                Some(Item::Language(_)) => format!("{TEXT_NOTE} Choose to change."),
                Some(Item::Heading(_)) | None => String::new(),
            },
            Page::Model(m) => {
                let state = if !self.has_hemera() {
                    NO_HEMERA.to_string()
                } else if let Some(why) = &self.offered.trouble {
                    why.clone()
                } else if self.offered.asking {
                    "Asking hemera for its models\u{2026}".to_string()
                } else {
                    "Chosen here, it is used from the next request on, on every device.".to_string()
                };
                // Which one hemera's choice is, where hemera has said.
                let what = match (m, &self.offered.reader_default) {
                    (Model::Reading, Some(name)) => format!("{}, {name} now.", m.does().trim_end_matches('.')),
                    _ => m.does().to_string(),
                };
                format!("{what} {state}")
            }
            Page::Effort(m) => {
                let state = if self.offered.efforts_of(self.model(m)).is_none() {
                    match (&self.offered.trouble, self.offered.asking) {
                        (Some(why), _) => why.clone(),
                        (None, true) => "Asking hemera for its models\u{2026}".to_string(),
                        (None, false) => format!("hemera has not said how {} thinks.", self.model(m)),
                    }
                } else {
                    "Chosen here, it is used from the next request on, on every device.".to_string()
                };
                let switch_only = matches!(self.offered.efforts_of(self.model(m)), Some(Some(e)) if e.choices == ["off", "on"]);
                let how = if switch_only {
                    format!("Whether {} thinks before it answers: it can only be switched off or on.", self.model(m))
                } else {
                    format!("How hard {} thinks, in hemera's words: the higher, the longer it thinks before it answers.", self.model(m))
                };
                format!("{how} {} {state}", m.effort_default(self.model_default(m)))
            }
            Page::Language(_) => TEXT_NOTE.to_string(),
            Page::Words => match self.view.words.get(self.cursor) {
                Some(w) if self.armed == Some(self.cursor) => format!("Press A again to forget {w}."),
                Some(w) => format!("{w}. Press A twice to forget it."),
                None => "Add a name or a word of your own, so that dictation writes it as you spell it.".to_string(),
            },
            Page::Learnt => match self.learnt_rows().get(self.cursor) {
                Some(Learnt::Heard { word, heard }) if self.armed == Some(self.cursor) => format!("Press A again to forget that {heard} is {word}."),
                Some(Learnt::Heard { word, heard }) => format!("Dictation writes {heard} as {word}, as it learnt. Press A twice to forget it."),
                Some(Learnt::Word { word, .. }) if self.armed == Some(self.cursor) => {
                    format!("Press A again to forget {word}, on every device. It is not gathered again; only teaching it again brings it back.")
                }
                Some(Learnt::Word { word, .. }) => format!("{word}. Press A twice to forget it."),
                None => "Nothing learnt yet. Dictation learns a name when you put it right, when you tell SpatiPal \
                         (\"it's Spatiand, not Passion\"), and as it recognises it."
                    .to_string(),
            },
            Page::Hemera => "hemera's address, as http://name:port. Type it and press Enter; B leaves it as it was. Cleared and kept, \
                             there is no hemera: dictation, SpatiPal and text in pictures wait until one is set."
                .to_string(),
            Page::NewWord => "Type the word as it is to be written, and press Enter.".to_string(),
        };
        match &self.note {
            Some(note) => format!("{note}\n\n{detail}"),
            None => detail,
        }
    }

    fn is_heading(&self, index: usize) -> bool {
        self.page == Page::List && matches!(self.items().get(index), Some(Item::Heading(_)))
    }

    /// The cursor is never on a heading: moved on from one, the way it was going.
    fn off_heading(&mut self, forward: bool) {
        let n = self.rows().len();
        while self.is_heading(self.cursor) {
            if forward && self.cursor + 1 < n {
                self.cursor += 1;
            } else if !forward && self.cursor > 0 {
                self.cursor -= 1;
            } else {
                return;
            }
        }
    }

    /// Up and down, stopping at the ends as every list of the room's does.
    pub fn step(&mut self, direction: Direction) -> bool {
        let before = self.cursor;
        let n = self.rows().len();
        match direction {
            Direction::Up if self.cursor > 0 => {
                self.cursor -= 1;
                self.off_heading(false);
                // A heading at the very top: back where it was.
                if self.is_heading(self.cursor) {
                    self.cursor = before;
                }
            }
            Direction::Down if self.cursor + 1 < n => {
                self.cursor += 1;
                self.off_heading(true);
            }
            _ => {}
        }
        if self.cursor != before {
            self.armed = None;
        }
        self.cursor != before
    }

    /// The pointer is over a row: the cursor goes there. Not onto a heading.
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.rows().len() || index == self.cursor || self.is_heading(index) {
            return false;
        }
        self.cursor = index;
        self.armed = None;
        true
    }

    /// Back to the list, its cursor where it was.
    fn back_to_list(&mut self) {
        self.page = Page::List;
        self.cursor = self.list_cursor;
        self.armed = None;
        self.on_a_row();
    }

    /// The cursor on a row there is, and not on a heading: where it was may have gone meanwhile --
    /// a word forgotten on another device, a thinking row hemera took back.
    fn on_a_row(&mut self) {
        self.cursor = self.cursor.min(self.rows().len().saturating_sub(1));
        self.off_heading(true);
    }

    /// A page under the list, the cursor at `cursor`.
    fn open_page(&mut self, page: Page, cursor: usize) {
        if self.page == Page::List {
            self.list_cursor = self.cursor;
        }
        self.page = page;
        self.cursor = cursor;
        self.armed = None;
    }

    /// A or a press: what the row the cursor is on does.
    pub fn activate(&mut self) -> Option<AiAction> {
        match self.page {
            Page::List => match self.items().get(self.cursor).copied()? {
                Item::Heading(_) => None,
                Item::Hemera => {
                    self.typed = self.view.hemera.clone();
                    self.open_page(Page::Hemera, 0);
                    None
                }
                Item::Model(m) => {
                    let now = self.model(m).to_string();
                    let at = self.choices(m).iter().position(|c| *c == now).unwrap_or(0);
                    self.open_page(Page::Model(m), at);
                    None
                }
                Item::Effort(m) => {
                    let now = self.effort(m).to_string();
                    let at = self.effort_choices(m).iter().position(|c| *c == now).unwrap_or(0);
                    self.open_page(Page::Effort(m), at);
                    None
                }
                Item::Languages => {
                    let now: Vec<&str> = self.view.languages.iter().map(String::as_str).collect();
                    let at = SPOKEN.iter().position(|p| *p == now.as_slice()).map(|i| (i + 1) % SPOKEN.len()).unwrap_or(0);
                    Some(AiAction::Languages(SPOKEN[at].iter().map(|l| l.to_string()).collect()))
                }
                Item::Words => {
                    self.open_page(Page::Words, 0);
                    None
                }
                Item::Learnt => {
                    self.open_page(Page::Learnt, 0);
                    None
                }
                Item::ReadByItself => Some(AiAction::ReadByItself(!self.view.read_by_itself)),
                // Stepped through: any that is on, then each host of the list.
                Item::PalHost => {
                    if self.view.hosts.is_empty() && self.view.pal_host.is_empty() {
                        return None;
                    }
                    let at = self.view.hosts.iter().position(|(fp, _)| fp.eq_ignore_ascii_case(&self.view.pal_host));
                    let next = match at {
                        Some(i) => self.view.hosts.get(i + 1).map(|(fp, _)| fp.clone()).unwrap_or_default(),
                        None if self.view.pal_host.is_empty() => self.view.hosts[0].0.clone(),
                        // One no longer on the list: back to any.
                        None => String::new(),
                    };
                    Some(AiAction::PalHost(next))
                }
                Item::Language(l) => {
                    let now = self.language(l).to_string();
                    let at = LANGUAGES.iter().position(|(c, _)| *c == now).unwrap_or(0);
                    self.open_page(Page::Language(l), at);
                    None
                }
            },
            Page::Model(m) => {
                let chosen = self.choices(m).get(self.cursor).cloned()?;
                let changed = chosen != self.model(m);
                self.back_to_list();
                changed.then_some(AiAction::Model(m, chosen))
            }
            Page::Effort(m) => {
                let chosen = self.effort_choices(m).get(self.cursor).cloned()?;
                let changed = chosen != self.effort(m);
                self.back_to_list();
                changed.then_some(AiAction::Effort(m, chosen))
            }
            Page::Language(l) => {
                let chosen = LANGUAGES.get(self.cursor)?.0.to_string();
                let (first, second) = (self.view.first_language.clone(), self.view.second_language.clone());
                let pair = match l {
                    Language::First if chosen == second => (chosen, first),
                    Language::First => (chosen, second),
                    Language::Second if chosen == first => (second, chosen),
                    Language::Second => (first, chosen),
                };
                self.back_to_list();
                (pair != (self.view.first_language.clone(), self.view.second_language.clone())).then_some(AiAction::TextLanguages(pair.0, pair.1))
            }
            Page::Words => match self.view.words.get(self.cursor).cloned() {
                Some(word) if self.armed == Some(self.cursor) => {
                    self.armed = None;
                    Some(AiAction::ForgetWord(word))
                }
                Some(_) => {
                    self.armed = Some(self.cursor);
                    None
                }
                None => {
                    self.words_cursor = self.cursor;
                    self.typed.clear();
                    self.page = Page::NewWord;
                    self.cursor = 0;
                    None
                }
            },
            Page::Learnt => {
                let row = self.learnt_rows().into_iter().nth(self.cursor)?;
                if self.armed != Some(self.cursor) {
                    self.armed = Some(self.cursor);
                    return None;
                }
                self.armed = None;
                Some(match row {
                    Learnt::Heard { word, heard } => AiAction::UnlearnHeard { word, heard },
                    Learnt::Word { word, .. } => AiAction::ForgetLearnt(word),
                })
            }
            Page::Hemera | Page::NewWord => self.submit(),
        }
    }

    /// B: up a page. `false` at the list, which leaves the card.
    pub fn back(&mut self) -> bool {
        match self.page {
            Page::List => false,
            Page::NewWord => {
                self.page = Page::Words;
                self.cursor = self.words_cursor;
                self.typed.clear();
                self.on_a_row();
                true
            }
            _ => {
                self.typed.clear();
                self.back_to_list();
                true
            }
        }
    }

    pub fn type_text(&mut self, text: &str) {
        if self.typing() {
            // One line: what a keyboard's Enter or a dictated line's end would put in is not kept.
            self.typed.extend(text.chars().filter(|c| !c.is_control()));
        }
    }

    pub fn backspace(&mut self) {
        if self.typing() {
            self.typed.pop();
        }
    }

    /// Enter: what was typed is kept, if there is anything -- or, for hemera's address, nothing
    /// kept as no address: hemera turned off.
    pub fn submit(&mut self) -> Option<AiAction> {
        let text = self.typed.trim().to_string();
        if text.is_empty() {
            if self.page != Page::Hemera {
                return None;
            }
            self.typed.clear();
            self.back_to_list();
            return self.has_hemera().then(|| AiAction::Hemera(String::new()));
        }
        match self.page {
            Page::Hemera => {
                // A name and a port is enough: hemera speaks plain HTTP.
                let address = if text.contains("://") { text } else { format!("http://{text}") };
                let address = address.trim_end_matches('/').to_string();
                self.typed.clear();
                self.back_to_list();
                (address != self.view.hemera).then_some(AiAction::Hemera(address))
            }
            Page::NewWord => {
                self.typed.clear();
                self.page = Page::Words;
                // On the word, where it is or where it is going to be: at the end.
                let had = self.view.words.iter().position(|w| w.eq_ignore_ascii_case(&text));
                self.cursor = had.unwrap_or(self.view.words.len());
                had.is_none().then_some(AiAction::AddWord(text))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> Ai {
        let mut ai = Ai::default();
        ai.set_view(AiView {
            hemera: "http://deepmagpie:12434".into(),
            everyday_effort: String::new(),
            larger_effort: String::new(),
            cleanup_effort: String::new(),
            everyday: "neohorse-1:4b".into(),
            larger: "Qwen3.8:27b-q3".into(),
            cleanup: "neohorse-1:4b".into(),
            reading: String::new(),
            languages: vec!["en".into(), "id".into()],
            words: vec!["Spatiand".into(), "hemera".into()],
            learnt: vec![
                LearntWord { word: "SpatiPal".into(), note: "said 3 times".into(), heard: vec!["spacipel".into(), "spaci pal".into()] },
                LearntWord { word: "SpatiQuill".into(), note: "taught".into(), heard: Vec::new() },
            ],
            gathered: 340,
            read_by_itself: true,
            first_language: "en".into(),
            second_language: "id".into(),
            pal_host: String::new(),
            hosts: vec![("aa11".into(), "deepmagpie".into()), ("bb22".into(), "littleotter".into())],
        });
        ai.set_offered(Offered {
            models: vec!["neohorse-1:4b".into(), "Qwen3.8:27b-q3".into(), "ornith-1.5:9b".into()],
            readers: vec!["pp-ocrv6".into()],
            reader_default: Some("pp-ocrv6".into()),
            ..Default::default()
        });
        ai.open();
        ai
    }

    /// The cursor on the list's row labelled `label`.
    fn to_row(ai: &mut Ai, label: &str) {
        let at = ai.rows().iter().position(|r| r.label == label).unwrap_or_else(|| panic!("no row {label}"));
        while ai.cursor() > at && ai.step(Direction::Up) {}
        while ai.cursor() < at && ai.step(Direction::Down) {}
        assert_eq!(ai.cursor(), at, "{label}");
    }

    #[test]
    fn the_list_says_what_each_is_now_and_its_headings_are_never_chosen() {
        let mut ai = card();
        let rows = ai.rows();
        let shown: Vec<(&str, Option<&str>)> = rows.iter().filter(|r| !r.heading).map(|r| (r.label.as_str(), r.value.as_deref())).collect();
        assert_eq!(
            shown,
            vec![
                ("hemera's address", Some("http://deepmagpie:12434")),
                ("Everyday model", Some("neohorse-1:4b")),
                ("Larger model", Some("Qwen3.8:27b-q3")),
                ("Terminal clean-up model", Some("neohorse-1:4b")),
                ("Text reading model", Some("hemera's choice")),
                ("Its host", Some("Any that is on")),
                ("Languages spoken", Some("English and Indonesian, mixed")),
                ("Your own words", Some("2 words")),
                ("Learnt words", Some("2 words")),
                ("Read text in pictures by itself", Some("On")),
                ("First language", Some("English")),
                ("Second language", Some("Indonesian")),
            ]
        );
        let headings: Vec<&str> = rows.iter().filter(|r| r.heading).map(|r| r.label.as_str()).collect();
        assert_eq!(headings, ["Models", "SpatiPal", "Dictation", "Text in pictures"]);
        // Walked from top to bottom, the cursor steps over every heading and stops at the ends.
        assert_eq!(ai.cursor(), 0);
        assert!(!ai.step(Direction::Up));
        let mut seen = vec![ai.cursor()];
        while ai.step(Direction::Down) {
            seen.push(ai.cursor());
        }
        assert!(seen.iter().all(|i| !rows[*i].heading));
        assert_eq!(seen.len(), 12);
        // Pointed at, a heading is not taken.
        let heading = rows.iter().position(|r| r.heading).unwrap();
        assert!(!ai.select(heading));
    }

    #[test]
    fn a_model_is_chosen_from_hemera_s_and_the_card_goes_back_to_its_list() {
        let mut ai = card();
        to_row(&mut ai, "Larger model");
        let row = ai.cursor();
        assert_eq!(ai.activate(), None);
        assert_eq!(ai.page(), Page::Model(Model::Larger));
        // On the one in use, marked so.
        assert_eq!(ai.rows()[ai.cursor()], AiRow::with("Qwen3.8:27b-q3", "In use"));
        ai.step(Direction::Down);
        assert_eq!(ai.activate(), Some(AiAction::Model(Model::Larger, "ornith-1.5:9b".into())));
        assert_eq!((ai.page(), ai.cursor()), (Page::List, row));
        // The one in use chosen again changes nothing.
        ai.activate();
        assert_eq!(ai.activate(), None);
        assert_eq!(ai.page(), Page::List);
    }

    #[test]
    fn text_reading_offers_hemera_s_choice_first_and_names_it() {
        let mut ai = card();
        to_row(&mut ai, "Text reading model");
        ai.activate();
        let rows: Vec<String> = ai.rows().iter().map(|r| r.label.clone()).collect();
        assert_eq!(rows, ["hemera's choice", "pp-ocrv6"]);
        assert!(ai.detail().contains("when none is named, pp-ocrv6 now."));
        assert_eq!(ai.detail().matches("hemera's choice").count(), 1);
        ai.step(Direction::Down);
        assert_eq!(ai.activate(), Some(AiAction::Model(Model::Reading, "pp-ocrv6".into())));
        // And back to hemera's choice: no model named.
        let mut view = ai.view().clone();
        view.reading = "pp-ocrv6".into();
        ai.set_view(view);
        ai.activate();
        ai.step(Direction::Up);
        assert_eq!(ai.activate(), Some(AiAction::Model(Model::Reading, String::new())));
    }

    #[test]
    fn a_model_hemera_has_not_named_is_still_shown_while_it_is_asked() {
        let mut ai = card();
        ai.set_offered(Offered { asking: true, ..Default::default() });
        to_row(&mut ai, "Everyday model");
        ai.activate();
        assert_eq!(ai.rows(), vec![AiRow::with("neohorse-1:4b", "In use")]);
        assert!(ai.detail().ends_with("Asking hemera for its models\u{2026}"));
        ai.set_offered(Offered { trouble: Some("hemera did not answer: refused.".into()), ..Default::default() });
        assert!(ai.detail().ends_with("hemera did not answer: refused."));
        // hemera answers while the page is open: the cursor stays on the model it was on.
        ai.set_offered(Offered { models: vec!["gemma4:e4b".into(), "neohorse-1:4b".into()], ..Default::default() });
        assert_eq!(ai.cursor(), 1);
        assert_eq!(ai.rows()[1], AiRow::with("neohorse-1:4b", "In use"));
    }

    #[test]
    fn spatipal_s_host_is_stepped_through_any_and_each_on_the_list() {
        let mut ai = card();
        to_row(&mut ai, "Its host");
        assert_eq!(ai.rows()[ai.cursor()].value.as_deref(), Some("Any that is on"));
        let mut seen = Vec::new();
        for _ in 0..3 {
            let Some(AiAction::PalHost(fp)) = ai.activate() else { panic!("a host is chosen") };
            let mut view = ai.view().clone();
            view.pal_host = fp.clone();
            ai.set_view(view);
            seen.push((fp, ai.rows()[ai.cursor()].value.clone().unwrap()));
        }
        assert_eq!(seen, [("aa11".to_string(), "deepmagpie".to_string()), ("bb22".into(), "littleotter".into()), (String::new(), "Any that is on".into())]);
        // One that has left the list is said so, and the next step is back to any.
        let mut view = ai.view().clone();
        view.pal_host = "cc33".into();
        ai.set_view(view);
        assert_eq!(ai.rows()[ai.cursor()].value.as_deref(), Some("One no longer on your list"));
        assert_eq!(ai.activate(), Some(AiAction::PalHost(String::new())));
        // No host at all: said, and nothing to choose.
        let mut view = ai.view().clone();
        view.pal_host.clear();
        view.hosts.clear();
        ai.set_view(view);
        assert_eq!(ai.rows()[ai.cursor()].value.as_deref(), Some("None on your list"));
        assert_eq!(ai.activate(), None);
    }

    #[test]
    fn languages_spoken_step_as_spatipal_s_did() {
        let mut ai = card();
        to_row(&mut ai, "Languages spoken");
        let mut view = ai.view().clone();
        let mut seen = Vec::new();
        for _ in 0..4 {
            let Some(AiAction::Languages(next)) = ai.activate() else { panic!("languages step") };
            view.languages = next.clone();
            ai.set_view(view.clone());
            seen.push(ai.rows()[ai.cursor()].value.clone().unwrap());
        }
        assert_eq!(seen, ["English", "Indonesian", "Any (Whisper decides)", "English and Indonesian, mixed"]);
    }

    #[test]
    fn a_word_is_forgotten_by_pressing_twice_and_another_typed_in() {
        let mut ai = card();
        to_row(&mut ai, "Your own words");
        ai.activate();
        assert_eq!(ai.page(), Page::Words);
        let labels: Vec<String> = ai.rows().iter().map(|r| r.label.clone()).collect();
        assert_eq!(labels, ["Spatiand", "hemera", ADD_WORD]);
        // Once arms it; moving away lets it go; twice forgets it.
        assert_eq!(ai.activate(), None);
        assert_eq!(ai.rows()[0].value.as_deref(), Some("A again to forget"));
        ai.step(Direction::Down);
        ai.step(Direction::Up);
        assert_eq!(ai.rows()[0].value, None);
        ai.activate();
        assert_eq!(ai.activate(), Some(AiAction::ForgetWord("Spatiand".into())));
        // Adding: typed, Enter; a word already there is not added twice.
        to_row(&mut ai, ADD_WORD);
        ai.activate();
        assert!(ai.typing());
        ai.type_text("Pixel");
        assert_eq!(ai.rows()[0].label, "Pixel\u{2502}");
        assert_eq!(ai.submit(), Some(AiAction::AddWord("Pixel".into())));
        assert_eq!((ai.page(), ai.cursor()), (Page::Words, 2));
        to_row(&mut ai, ADD_WORD);
        ai.activate();
        ai.type_text("HEMERA");
        assert_eq!(ai.submit(), None);
        assert_eq!(ai.cursor(), 1);
        // B from typing goes back to the words, from the words to the list, and then out.
        to_row(&mut ai, ADD_WORD);
        ai.activate();
        assert!(ai.back());
        assert_eq!(ai.page(), Page::Words);
        assert!(ai.back());
        assert_eq!(ai.page(), Page::List);
        assert!(!ai.back());
    }

    #[test]
    fn a_learnt_word_or_its_mishearing_is_forgotten_by_pressing_twice() {
        let mut ai = card();
        to_row(&mut ai, "Learnt words");
        assert!(ai.detail().contains("from what you put right, what you told SpatiPal, and what it recognised"), "{}", ai.detail());
        assert!(ai.detail().contains("340 more were gathered from your repositories and window titles"), "{}", ai.detail());
        ai.activate();
        assert_eq!((ai.page(), ai.title().as_str(), ai.cursor()), (Page::Learnt, "Learnt words", 0));
        // The mishearings first, then the names with what is known of them.
        assert_eq!(
            ai.rows(),
            vec![
                AiRow::plain("spacipel \u{2192} SpatiPal"),
                AiRow::plain("spaci pal \u{2192} SpatiPal"),
                AiRow::with("SpatiPal", "said 3 times"),
                AiRow::with("SpatiQuill", "taught"),
            ]
        );
        // Nothing to type on this page: adding is the own words' page.
        assert!(!ai.typing());
        // Once arms it; moving away lets it go; twice forgets it.
        assert_eq!(ai.activate(), None);
        assert_eq!(ai.rows()[0].value.as_deref(), Some("A again to forget"));
        assert!(ai.detail().starts_with("Press A again to forget that spacipel is SpatiPal"), "{}", ai.detail());
        ai.step(Direction::Down);
        ai.step(Direction::Up);
        assert_eq!(ai.rows()[0].value, None);
        ai.activate();
        assert_eq!(ai.activate(), Some(AiAction::UnlearnHeard { word: "SpatiPal".into(), heard: "spacipel".into() }));
        assert_eq!(ai.page(), Page::Learnt);
        // A name: forgotten whole.
        ai.step(Direction::Down);
        ai.step(Direction::Down);
        ai.step(Direction::Down);
        assert_eq!(ai.activate(), None);
        assert_eq!(ai.rows()[3], AiRow::with("SpatiQuill", "A again to forget"));
        assert_eq!(ai.activate(), Some(AiAction::ForgetLearnt("SpatiQuill".into())));
        // Kept, the room hands the card what is left: the cursor stays on the page, on a row.
        let mut view = ai.view().clone();
        view.learnt.pop();
        ai.set_view(view);
        assert_eq!((ai.page(), ai.cursor()), (Page::Learnt, 2));
        // B goes back to the list, on its row.
        assert!(ai.back());
        assert_eq!(ai.page(), Page::List);
        assert_eq!(ai.rows()[ai.cursor()].label, "Learnt words");
    }

    #[test]
    fn with_nothing_learnt_the_row_says_so_and_the_page_is_capped() {
        let mut ai = card();
        let mut view = ai.view().clone();
        view.learnt.clear();
        view.gathered = 0;
        ai.set_view(view.clone());
        to_row(&mut ai, "Learnt words");
        assert_eq!(ai.rows()[ai.cursor()].value.as_deref(), Some("None yet"));
        assert!(!ai.detail().contains("gathered"), "{}", ai.detail());
        ai.activate();
        assert!(ai.rows().is_empty());
        assert_eq!(ai.activate(), None);
        assert!(ai.detail().starts_with("Nothing learnt yet."));
        // Hundreds learnt: the latest 200 rows.
        view.learnt = (0..300).map(|i| LearntWord { word: format!("Name{i}"), note: "taught".into(), heard: Vec::new() }).collect();
        ai.set_view(view);
        assert_eq!(ai.rows().len(), MOST_LEARNT);
        assert_eq!(ai.rows()[0].label, "Name0");
    }

    #[test]
    fn hemera_s_address_is_typed_over_what_it_was_and_given_its_http() {
        let mut ai = card();
        ai.activate();
        assert_eq!(ai.page(), Page::Hemera);
        assert_eq!(ai.typed(), "http://deepmagpie:12434");
        for _ in 0.."http://deepmagpie:12434".len() {
            ai.backspace();
        }
        ai.type_text("hemera.local:12434\n");
        assert_eq!(ai.typed(), "hemera.local:12434");
        assert_eq!(ai.submit(), Some(AiAction::Hemera("http://hemera.local:12434".into())));
        assert_eq!(ai.page(), Page::List);
        // B leaves it as it was.
        ai.activate();
        ai.type_text("x");
        assert!(ai.back());
        assert_eq!(ai.typed(), "");
        assert_eq!(ai.page(), Page::List);
        // Cleared and kept: no address, hemera off.
        ai.activate();
        while !ai.typed().is_empty() {
            ai.backspace();
        }
        assert_eq!(ai.submit(), Some(AiAction::Hemera(String::new())));
        assert_eq!(ai.page(), Page::List);
        assert!(!ai.typing());
    }

    #[test]
    fn with_no_hemera_the_card_says_it_is_not_set_takes_one_typed_and_clears_it() {
        let mut ai = card();
        let mut view = ai.view().clone();
        view.hemera = String::new();
        ai.set_view(view);
        ai.set_offered(Offered::default());
        // Not set, in the card's own words, with what that means.
        assert_eq!(ai.rows()[0], AiRow::with("hemera's address", NOT_SET));
        assert!(ai.detail().contains("None is set, so dictation, SpatiPal, translation and reading text in pictures are off"));
        // The models in use are still shown; their pages say why hemera offers none, not an error.
        to_row(&mut ai, "Everyday model");
        assert_eq!(ai.rows()[ai.cursor()].value.as_deref(), Some("neohorse-1:4b"));
        assert!(ai.detail().ends_with(NO_HEMERA));
        ai.activate();
        assert_eq!(ai.rows(), vec![AiRow::with("neohorse-1:4b", "In use")]);
        assert!(ai.detail().ends_with(NO_HEMERA), "{}", ai.detail());
        assert!(!ai.detail().contains("could not"));
        ai.back();
        // One typed, as ever.
        to_row(&mut ai, "hemera's address");
        ai.activate();
        assert_eq!((ai.page(), ai.typed()), (Page::Hemera, ""));
        assert!(ai.detail().contains("Cleared and kept, there is no hemera"));
        // Nothing typed, with none set: nothing changed.
        assert_eq!(ai.submit(), None);
        assert_eq!(ai.page(), Page::List);
        ai.activate();
        ai.type_text("100.67.14.85:12434");
        assert_eq!(ai.submit(), Some(AiAction::Hemera("http://100.67.14.85:12434".into())));
        let mut view = ai.view().clone();
        view.hemera = "http://100.67.14.85:12434".into();
        ai.set_view(view);
        assert_eq!(ai.rows()[0], AiRow::with("hemera's address", "http://100.67.14.85:12434"));
        assert!(ai.detail().contains("clear it to turn them off"));
        // And cleared again: Enter on an empty field, or A.
        ai.activate();
        while !ai.typed().is_empty() {
            ai.backspace();
        }
        assert_eq!(ai.activate(), Some(AiAction::Hemera(String::new())));
        assert_eq!(ai.page(), Page::List);
    }

    #[test]
    fn the_two_languages_of_text_in_pictures_are_never_the_same() {
        let mut ai = card();
        to_row(&mut ai, "First language");
        ai.activate();
        assert_eq!(ai.rows()[ai.cursor()], AiRow::with("English", "In use"));
        // Indonesian, the second, chosen for the first: the two swap.
        ai.step(Direction::Down);
        assert_eq!(ai.activate(), Some(AiAction::TextLanguages("id".into(), "en".into())));
        to_row(&mut ai, "Second language");
        ai.activate();
        let japanese = LANGUAGES.iter().position(|(c, _)| *c == "ja").unwrap();
        assert!(ai.select(japanese));
        assert_eq!(ai.activate(), Some(AiAction::TextLanguages("en".into(), "ja".into())));
        // What they do is said under each of the three.
        to_row(&mut ai, "Read text in pictures by itself");
        assert!(ai.detail().contains("SpatiLoupe and SpatiReel"));
        assert_eq!(ai.activate(), Some(AiAction::ReadByItself(false)));
    }

    #[test]
    fn opened_again_the_card_is_at_its_list() {
        let mut ai = card();
        to_row(&mut ai, "Second language");
        let row = ai.cursor();
        ai.activate();
        ai.open();
        assert_eq!((ai.page(), ai.cursor()), (Page::List, row));
    }

    /// The card with qwen4 for all three (the owner's case, 2026-12-15) and hemera's efforts.
    fn qwen4_card() -> Ai {
        let mut ai = card();
        let mut view = ai.view().clone();
        view.everyday = "qwen4:magnitude".into();
        view.larger = "qwen4:magnitude".into();
        view.cleanup = "qwen4:magnitude".into();
        ai.set_view(view);
        ai.set_offered(Offered {
            models: vec!["neohorse-1:4b".into(), "qwen4:magnitude".into(), "plain".into()],
            efforts: vec![
                Efforts { model: "qwen4:magnitude".into(), choices: vec!["xhigh".into(), "high".into(), "low".into(), "off".into()], default: Some("high".into()) },
                Efforts { model: "neohorse-1:4b".into(), choices: vec!["off".into(), "on".into()], default: None },
            ],
            readers: vec!["pp-ocrv6".into()],
            ..Default::default()
        });
        ai
    }

    #[test]
    fn a_model_that_thinks_has_its_thinking_under_it_and_one_that_does_not_has_none() {
        let mut ai = qwen4_card();
        let labels: Vec<(String, Option<String>)> = ai.rows().iter().filter(|r| !r.heading).take(8).map(|r| (r.label.clone(), r.value.clone())).collect();
        let row = |l: &str, v: &str| (l.to_string(), Some(v.to_string()));
        assert_eq!(
            labels,
            vec![
                row("hemera's address", "http://deepmagpie:12434"),
                row("Everyday model", "qwen4:magnitude"),
                row("Everyday model's thinking", "Default"),
                row("Larger model", "qwen4:magnitude"),
                row("Larger model's thinking", "Default"),
                row("Terminal clean-up model", "qwen4:magnitude"),
                row("Clean-up model's thinking", "Default"),
                row("Text reading model", "hemera's choice"),
            ]
        );
        // What Default is, said for each role.
        to_row(&mut ai, "Everyday model's thinking");
        assert!(ai.detail().contains("Default: it answers without thinking."), "{}", ai.detail());
        to_row(&mut ai, "Larger model's thinking");
        assert!(ai.detail().contains("Default: it thinks as its model does when nothing is said (high)."), "{}", ai.detail());
        // Its page: Default, then hemera's words in hemera's order.
        assert_eq!(ai.activate(), None);
        assert_eq!(ai.page(), Page::Effort(Model::Larger));
        assert_eq!(ai.title(), "Larger model's thinking");
        let shown: Vec<String> = ai.rows().iter().map(|r| r.label.clone()).collect();
        assert_eq!(shown, ["Default", "Extra high", "High", "Low", "Off"]);
        assert_eq!(ai.rows()[0], AiRow::with("Default", "In use"));
        ai.step(Direction::Down);
        assert_eq!(ai.activate(), Some(AiAction::Effort(Model::Larger, "xhigh".into())));
        assert_eq!(ai.page(), Page::List);
        assert_eq!(ai.rows()[ai.cursor()].label, "Larger model's thinking");
        // A model with only the switch: Default, Off, On. One that does not think: no row.
        let mut view = ai.view().clone();
        view.larger_effort = "xhigh".into();
        view.everyday = "neohorse-1:4b".into();
        view.cleanup = "plain".into();
        ai.set_view(view);
        assert_eq!(ai.rows()[ai.cursor()], AiRow::with("Larger model's thinking", "Extra high"), "the cursor stays on its row");
        to_row(&mut ai, "Everyday model's thinking");
        ai.activate();
        assert_eq!(ai.rows().iter().map(|r| r.label.clone()).collect::<Vec<_>>(), ["Default", "Off", "On"]);
        ai.back();
        assert!(!ai.rows().iter().any(|r| r.label == "Clean-up model's thinking"));
        // Walked top to bottom, every row is reached once.
        while ai.step(Direction::Up) {}
        let mut n = 1;
        while ai.step(Direction::Down) {
            n += 1;
        }
        assert_eq!(n, 14);
    }

    #[test]
    fn whether_an_effort_fits_a_model_is_hemera_s_to_say() {
        let ai = qwen4_card();
        let o = ai.offered();
        assert!(o.effort_fits("qwen4:magnitude", "low") && o.effort_fits("qwen4:magnitude", ""));
        assert!(!o.effort_fits("qwen4:magnitude", "on"));
        assert!(o.effort_fits("neohorse-1:4b", "on") && !o.effort_fits("neohorse-1:4b", "xhigh"));
        assert!(!o.effort_fits("plain", "off") && o.effort_fits("plain", ""));
        // Not among hemera's models, or not answered yet: kept as it is.
        assert!(o.effort_fits("elsewhere", "xhigh"));
        assert!(Offered::default().effort_fits("qwen4:magnitude", "xhigh"));
    }

    #[test]
    fn an_effort_kept_while_hemera_has_not_said_is_still_shown() {
        let mut ai = qwen4_card();
        let mut view = ai.view().clone();
        view.everyday_effort = "low".into();
        ai.set_view(view);
        ai.set_offered(Offered { asking: true, ..Default::default() });
        let labels: Vec<String> = ai.rows().iter().map(|r| r.label.clone()).collect();
        assert!(labels.contains(&"Everyday model's thinking".to_string()));
        assert!(!labels.contains(&"Larger model's thinking".to_string()), "Default, and not known: no row");
        to_row(&mut ai, "Everyday model's thinking");
        ai.activate();
        assert_eq!(ai.rows(), vec![AiRow::plain("Default"), AiRow::with("Low", "In use")]);
        assert!(ai.detail().ends_with("Asking hemera for its models\u{2026}"), "{}", ai.detail());
        // hemera answers while the page is open: the cursor stays on Low.
        let cursor_on = ai.rows()[ai.cursor()].label.clone();
        assert_eq!(cursor_on, "Low");
        ai.set_offered(qwen4_card().offered().clone());
        assert_eq!(ai.rows()[ai.cursor()], AiRow::with("Low", "In use"));
        assert_eq!(effort_name("off"), "Off");
        assert_eq!(effort_name("none"), "None");
    }

    #[test]
    fn b_comes_back_to_a_row_when_the_one_it_left_has_gone() {
        // A word being typed as the words are forgotten on another device.
        let mut ai = card();
        to_row(&mut ai, "Your own words");
        ai.activate();
        to_row(&mut ai, ADD_WORD);
        ai.activate();
        let mut view = ai.view().clone();
        view.words.clear();
        ai.set_view(view);
        assert!(ai.back());
        assert_eq!((ai.page(), ai.rows()[ai.cursor()].label.as_str()), (Page::Words, ADD_WORD));
    }

    #[test]
    fn a_change_not_kept_is_said_until_one_is() {
        let mut ai = card();
        ai.set_note(Some("The settings could not be kept: the disk is full.".into()));
        assert!(ai.detail().starts_with("The settings could not be kept"));
        ai.set_note(None);
        assert!(ai.detail().starts_with("Where hemera answers"));
    }
}
