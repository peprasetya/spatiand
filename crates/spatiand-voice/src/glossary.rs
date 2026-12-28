//! The buddy's own terms, kept without a list kept by hand.
//!
//! The owner, 2026-12-16: "make SpatiPal's dictation and voice recognition get my own terms
//! right (Spatiand, SpatiPal, Spatimesh, SpatiQuill and the like), without me keeping a word
//! list by hand... 'Spatiand' came out 'Spatian' or 'Passion', and 'SpatiPal' came out
//! 'Spacipel'."
//!
//! **Where terms come from.** The repositories opened in the room (`scan.rs`), the coined words
//! in the titles of the room's windows, the terms dictation recognised (their count, never the
//! phrases), what the buddy put right by hand (`learn.rs`) or told SpatiPal ("it's Spatiand,
//! not Passion"), with the mishearing kept beside the term. The list typed by hand in the AI
//! settings (`dictation.words`) stays and always counts.
//!
//! **Where they are kept.** In the folder every paired machine shares, `glossary/<machine>.json`
//! -- **a file per machine**, each written by its own machine alone, and read together. The
//! shared folder keeps whichever copy of a file is newest (`spatiand-sync`), so one file written
//! by two machines would lose one machine's terms each time; a file each loses nothing, and
//! needs no merging but the reading. Forgetting a term is written down too (`forgotten`), so
//! that the machine that still has it does not hand it back, and so that it is not gathered
//! again: only teaching it again, later, brings it back.
//!
//! **How they are used.** Whisper's prompt has room for a few dozen names
//! (`context::whisper_prompt`), so [`Glossary::choose`] ranks them by how well they fit what
//! has focus, then by how lately and how often they were said. What comes back is put right
//! against them (`words::put_right`): the ones that fit as nearly as the hand-kept list always
//! was, the rest only all but exactly.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::context::Description;
use crate::hemera::{Heard, Hemera, Message};
use crate::settings::VoiceSettings;
use crate::words::{self, plain, split, Lesson, Lists};

/// The folder in the shared folder.
pub const FOLDER: &str = "glossary";
/// A source: told by voice or on the card.
pub const TAUGHT: &str = "taught";
/// A source: put right by hand in a window.
pub const CORRECTED: &str = "corrected";
/// A source: recognised in dictation.
pub const SAID: &str = "said";

/// How many terms one machine keeps: beyond it, the gathered ones never said go.
const MOST_TERMS: usize = 2000;
/// Said this lately, a term is still what the buddy is talking about.
const LATELY: u64 = 30 * 60 * 1000;

/// One term, as one machine knows it or as all of them do.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Term {
    /// As it is spelled.
    pub word: String,
    /// Where it came from: `repo:<name>`, `title:<application>`, `said`, `taught`, `corrected`.
    pub sources: BTreeSet<String>,
    /// How often dictation recognised it.
    pub uses: u32,
    /// When it was last recognised.
    pub last_ms: u64,
    /// When the buddy last taught it; 0 for one only gathered.
    pub taught_ms: u64,
    /// How much the source it was gathered from speaks for it: a repository's likeliest name
    /// has the most (`scan::names`' order).
    pub weight: u32,
    /// What Whisper wrote for it: lower case, a space between words.
    pub heard_as: BTreeMap<String, Misheard>,
    #[serde(flatten)]
    pub kept: Map<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Misheard {
    pub count: u32,
    pub last_ms: u64,
}

/// One machine's file.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct Book {
    /// By the term in lower case, letters and digits only.
    terms: BTreeMap<String, Term>,
    /// Terms forgotten, and when.
    forgotten: BTreeMap<String, u64>,
    /// Mishearings forgotten, `<term> <heard>`, and when.
    unlearnt: BTreeMap<String, u64>,
    #[serde(flatten)]
    kept: Map<String, Value>,
}

/// Every machine's terms, read together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Glossary {
    terms: BTreeMap<String, Term>,
    forgotten: BTreeMap<String, u64>,
}

/// The terms chosen for one phrase.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chosen {
    /// For Whisper's prompt, the best fit first. The hand-kept list's words that fit no better
    /// than each other come in their own order.
    pub names: Vec<String>,
    /// What comes back is put right against these.
    pub lists: Lists,
    /// Every term and hand-kept word: the ones whose saying is counted.
    pub all: Vec<String>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A mishearing as it is kept: lower case words with a space between.
fn heard_key(heard: &str) -> String {
    split(heard).iter().filter(|s| s.word).map(|s| plain(&s.text)).collect::<Vec<_>>().join(" ")
}

fn unlearnt_key(term: &str, heard: &str) -> String {
    format!("{term} {heard}")
}

/// A term as it may be taught: one to three words of a name's length, with a letter in it.
fn teachable(word: &str) -> Option<String> {
    let word = word.split_whitespace().collect::<Vec<_>>().join(" ");
    let letters = plain(&word).chars().count();
    ((2..=40).contains(&letters) && word.split(' ').count() <= 3 && word.chars().any(char::is_alphabetic) && word.chars().count() <= 48).then_some(word)
}

impl Glossary {
    /// What is kept in `folder` (the shared folder): every machine's file, together. A file
    /// that cannot be read -- half of it synchronised -- is left out this time.
    pub fn load(folder: &Path) -> Glossary {
        let mut books = Vec::new();
        for entry in std::fs::read_dir(folder.join(FOLDER)).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !name.ends_with(".json") {
                continue;
            }
            if let Some(book) = std::fs::read(entry.path()).ok().and_then(|bytes| serde_json::from_slice::<Book>(&bytes).ok()) {
                books.push(book);
            }
        }
        Glossary::of(&books)
    }

    fn of(books: &[Book]) -> Glossary {
        let mut forgotten: BTreeMap<String, u64> = BTreeMap::new();
        let mut unlearnt: BTreeMap<String, u64> = BTreeMap::new();
        for book in books {
            for (key, at) in &book.forgotten {
                let kept = forgotten.entry(key.clone()).or_default();
                *kept = (*kept).max(*at);
            }
            for (key, at) in &book.unlearnt {
                let kept = unlearnt.entry(key.clone()).or_default();
                *kept = (*kept).max(*at);
            }
        }
        let mut terms: BTreeMap<String, Term> = BTreeMap::new();
        for book in books {
            for (key, term) in &book.terms {
                let all = terms.entry(key.clone()).or_default();
                // As the machine that was last taught it spells it.
                if all.word.is_empty() || term.taught_ms > all.taught_ms {
                    all.word = term.word.clone();
                }
                all.sources.extend(term.sources.iter().cloned());
                all.uses = all.uses.saturating_add(term.uses);
                all.last_ms = all.last_ms.max(term.last_ms);
                all.taught_ms = all.taught_ms.max(term.taught_ms);
                all.weight = all.weight.max(term.weight);
                for (heard, m) in &term.heard_as {
                    let kept = all.heard_as.entry(heard.clone()).or_default();
                    kept.count = kept.count.saturating_add(m.count);
                    kept.last_ms = kept.last_ms.max(m.last_ms);
                }
            }
        }
        // Forgotten, and not taught again since: gone, on every machine.
        terms.retain(|key, term| forgotten.get(key).is_none_or(|at| term.taught_ms > *at));
        for (key, term) in &mut terms {
            term.heard_as.retain(|heard, m| unlearnt.get(&unlearnt_key(key, heard)).is_none_or(|at| m.last_ms > *at));
        }
        Glossary { terms, forgotten }
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Every term, by its name in lower case.
    pub fn terms(&self) -> impl Iterator<Item = &Term> {
        self.terms.values()
    }

    pub fn has(&self, word: &str) -> bool {
        self.terms.contains_key(&plain(word))
    }

    /// What the settings show: the terms the buddy taught or put right and the ones dictation
    /// has recognised, the latest first -- not the hundreds only gathered and never said.
    pub fn learnt(&self) -> Vec<&Term> {
        let mut learnt: Vec<&Term> = self.terms.values().filter(|t| t.taught_ms > 0 || t.uses > 0 || !t.heard_as.is_empty()).collect();
        learnt.sort_by(|a, b| b.taught_ms.max(b.last_ms).cmp(&a.taught_ms.max(a.last_ms)).then(a.word.cmp(&b.word)));
        learnt
    }

    /// How many terms were only gathered -- from repositories and titles -- and never said.
    pub fn gathered(&self) -> usize {
        self.terms.len() - self.learnt().len()
    }

    /// The terms for a phrase said into `focus`: ranked for the prompt, and sorted into the
    /// ones that fit and the rest for putting right what comes back. `own` is the hand-kept
    /// list, `recent` the buddy's last phrases, `repo` the repository the focus is at work in.
    pub fn choose(&self, own: &[String], focus: &Description, recent: &[String], repo: Option<&str>) -> Chosen {
        let now = now_ms();
        let hay = |texts: &[&str]| -> String {
            let mut out = String::from(" ");
            for text in texts {
                for span in split(text).iter().filter(|s| s.word) {
                    out.push_str(&plain(&span.text));
                    out.push(' ');
                }
            }
            out
        };
        let shown = crate::context::tail_words(&focus.text, 400);
        let commands = focus.commands.join(" ");
        let in_focus = hay(&[&focus.title, &focus.directory, &commands, &shown]);
        let around = hay(&focus.around.iter().map(String::as_str).collect::<Vec<_>>());
        let lately = hay(&recent.iter().map(String::as_str).collect::<Vec<_>>());
        let needle = |word: &str| format!(" {} ", heard_key(word));
        let repo_source = repo.map(|r| format!("repo:{r}"));
        let app_source = (!focus.app.is_empty()).then(|| format!("title:{}", focus.app));

        struct Ranked {
            word: String,
            /// How well it fits what is in front of the buddy.
            fits: u32,
            /// The buddy's own by their word: on the hand-kept list, or taught.
            theirs: bool,
            /// On the hand-kept list: spelled as it is there.
            by_hand: bool,
            last_ms: u64,
            uses: u32,
            weight: u32,
            order: usize,
        }
        let mut ranked: BTreeMap<String, Ranked> = BTreeMap::new();
        let mut order = 0;
        let mut rank = |word: &str, term: Option<&Term>, own: bool, said_here: bool| {
            let key = plain(word);
            if key.is_empty() {
                return;
            }
            let needle = needle(word);
            let mut fits = 0;
            if said_here {
                fits += 3;
            }
            if in_focus.contains(&needle) {
                fits += 3;
            }
            if let Some(term) = term {
                if repo_source.as_ref().is_some_and(|s| term.sources.contains(s)) {
                    fits += 2;
                }
                if app_source.as_ref().is_some_and(|s| term.sources.contains(s)) {
                    fits += 2;
                }
                if term.last_ms > 0 && now.saturating_sub(term.last_ms) < LATELY {
                    fits += 2;
                }
            }
            if around.contains(&needle) {
                fits += 2;
            }
            if lately.contains(&needle) {
                fits += 2;
            }
            let theirs = own || term.is_some_and(|t| t.taught_ms > 0);
            let entry = ranked.entry(key).or_insert_with(|| {
                order += 1;
                Ranked { word: word.to_string(), fits: 0, theirs: false, by_hand: false, last_ms: 0, uses: 0, weight: 0, order }
            });
            entry.fits = entry.fits.max(fits);
            entry.theirs |= theirs;
            entry.by_hand |= own;
            if let Some(term) = term {
                entry.last_ms = term.last_ms;
                entry.uses = term.uses;
                entry.weight = term.weight;
                // As the glossary spells it, unless the hand-kept list has it.
                if !entry.by_hand {
                    entry.word = term.word.clone();
                }
            }
        };
        // The hand-kept list first: its spelling is the buddy's own.
        for word in own.iter().map(|w| w.trim()).filter(|w| !w.is_empty()) {
            rank(word, self.terms.get(&plain(word)), true, false);
        }
        for term in self.terms.values() {
            rank(&term.word, Some(term), false, false);
        }
        // What the window says may be said: a term if the glossary has it, a name there anyway.
        for word in focus.vocabulary.iter().map(|w| w.trim()).filter(|w| !w.is_empty()) {
            rank(word, self.terms.get(&plain(word)), false, true);
        }
        let mut ranked: Vec<Ranked> = ranked.into_values().collect();
        // The buddy's own by their word counts for as much as standing in the window does: a
        // repository gives hundreds of names, and theirs are not to be pushed out by them.
        let points = |r: &Ranked| r.fits + if r.theirs { 3 } else { 0 };
        ranked.sort_by(|a, b| {
            points(b).cmp(&points(a)).then(b.last_ms.cmp(&a.last_ms)).then(b.uses.cmp(&a.uses)).then(b.weight.cmp(&a.weight)).then(a.order.cmp(&b.order))
        });

        let mut chosen = Chosen::default();
        for r in &ranked {
            if points(r) >= 2 {
                chosen.names.push(r.word.clone());
                chosen.lists.near.push(r.word.clone());
            } else {
                chosen.lists.far.push(r.word.clone());
            }
        }
        let fits: BTreeMap<String, bool> = ranked.iter().map(|r| (plain(&r.word), r.fits > 0)).collect();
        for (key, term) in &self.terms {
            // As the hand-kept list spells it, if it has it.
            let word = own.iter().find(|w| plain(w) == *key).cloned().unwrap_or_else(|| term.word.clone());
            for heard in term.heard_as.keys() {
                chosen.lists.lessons.push(Lesson { heard: heard.clone(), word: word.clone(), fits: fits.get(key).copied().unwrap_or(false) });
            }
        }
        chosen.all = own.iter().map(|w| w.trim().to_string()).filter(|w| !w.is_empty()).collect();
        for term in self.terms.values() {
            if !chosen.all.iter().any(|w| plain(w) == plain(&term.word)) {
                chosen.all.push(term.word.clone());
            }
        }
        chosen
    }
}

/// This machine's file of the glossary, and the writing of it.
#[derive(Clone, Debug)]
pub struct Store {
    folder: PathBuf,
}

impl Store {
    /// The glossary in `folder`, the shared folder.
    pub fn new(folder: &Path) -> Store {
        Store { folder: folder.to_path_buf() }
    }

    /// This machine's own folder, beside the shared one: never sent anywhere.
    fn local(&self) -> PathBuf {
        self.folder.parent().unwrap_or(&self.folder).join("local")
    }

    /// This machine's name for its file: made once, and kept in its own folder.
    fn machine(&self) -> Result<String, String> {
        let path = self.local().join("glossary-id");
        if let Ok(id) = std::fs::read_to_string(&path) {
            let id = id.trim();
            if (8..=32).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Ok(id.to_string());
            }
        }
        use std::hash::{BuildHasher, Hasher};
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(now_ms());
        hasher.write_u32(std::process::id());
        let id = format!("{:016x}", hasher.finish());
        std::fs::create_dir_all(self.local()).and_then(|_| std::fs::write(&path, &id)).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(id)
    }

    fn books(&self) -> Result<(String, Book, Vec<Book>), String> {
        let mine = format!("{}.json", self.machine()?);
        let (mut own, mut others) = (None, Vec::new());
        for entry in std::fs::read_dir(self.folder.join(FOLDER)).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !name.ends_with(".json") {
                continue;
            }
            let read = std::fs::read(entry.path()).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice::<Book>(&b).map_err(|e| e.to_string()));
            match read {
                Ok(book) if name == mine => own = Some(book),
                Ok(book) => others.push(book),
                // This machine's own, there and not readable: not written over with less.
                Err(why) if name == mine => return Err(format!("{}: {why}: left as it is", entry.path().display())),
                Err(_) => {}
            }
        }
        Ok((mine, own.unwrap_or_default(), others))
    }

    /// This machine's file held by one at a time, until what is given back is dropped: read,
    /// changed and written by two at once -- the room's threads as dictation starts, SpatiPal
    /// beside it -- one's words were lost, or both were written into one file, which nobody could
    /// read again, and every word learnt here was gone (2026-12-28). A lock of the system's,
    /// which goes with whoever held it. Where none can be had, it is done without.
    fn alone(&self) -> Option<std::fs::File> {
        std::fs::create_dir_all(self.local()).ok()?;
        let file = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(self.local().join("glossary.lock")).ok()?;
        file.lock().ok()?;
        Some(file)
    }

    /// Change this machine's file: `change` is given it and every machine's terms together, and
    /// says whether it changed anything.
    fn change(&self, change: impl FnOnce(&mut Book, &Glossary) -> bool) -> Result<(), String> {
        use std::io::Write;
        let _alone = self.alone();
        let (mine, mut book, mut others) = self.books()?;
        others.push(book.clone());
        let all = Glossary::of(&others);
        if !change(&mut book, &all) {
            return Ok(());
        }
        if book.terms.len() > MOST_TERMS {
            // The gathered ones never said go first, the ones with the fewest sources of them.
            let mut spare: Vec<(usize, String)> =
                book.terms.iter().filter(|(_, t)| t.taught_ms == 0 && t.uses == 0 && t.heard_as.is_empty()).map(|(k, t)| (t.sources.len(), k.clone())).collect();
            spare.sort();
            for (_, key) in spare.into_iter().take(book.terms.len() - MOST_TERMS) {
                book.terms.remove(&key);
            }
        }
        let folder = self.folder.join(FOLDER);
        let path = folder.join(&mine);
        let text = serde_json::to_string_pretty(&book).map_err(|e| e.to_string())?;
        // A dot first: the synchronisation never sends a name that begins with one. The
        // buddy's alone, as their settings are: their words are in it.
        let partial = folder.join(format!(".{mine}.{}.part", std::process::id()));
        let written = (|| {
            std::fs::create_dir_all(&folder)?;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(&partial)?;
            file.write_all(text.as_bytes())?;
            drop(file);
            std::fs::rename(&partial, &path)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        written.map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The buddy says `word` is a term, and -- if they said so -- that `heard` is what was
    /// written for it. `source`: [`TAUGHT`] or [`CORRECTED`]. Brings a forgotten term back.
    pub fn teach(&self, word: &str, heard: Option<&str>, source: &str) -> Result<(), String> {
        let word = teachable(word).ok_or_else(|| format!("{word:?} is not a name: one to three words"))?;
        let key = plain(&word);
        let heard = heard.map(heard_key).filter(|h| !h.is_empty() && h.replace(' ', "") != key && h.split(' ').count() <= 3);
        let now = now_ms();
        self.change(|book, _| {
            let term = book.terms.entry(key.clone()).or_default();
            term.word = word.clone();
            term.sources.insert(source.to_string());
            term.taught_ms = now;
            if let Some(heard) = &heard {
                let m = term.heard_as.entry(heard.clone()).or_default();
                m.count = m.count.saturating_add(1);
                m.last_ms = now;
            }
            true
        })
    }

    /// Forget `word` and what was heard for it, on every machine; it is not gathered again.
    pub fn forget(&self, word: &str) -> Result<(), String> {
        let key = plain(word);
        let now = now_ms();
        self.change(|book, _| {
            book.terms.remove(&key);
            book.forgotten.insert(key.clone(), now);
            true
        })
    }

    /// Forget that `heard` was written for `word`: a wrong lesson undone. The term stays.
    pub fn unlearn(&self, word: &str, heard: &str) -> Result<(), String> {
        let (key, heard) = (plain(word), heard_key(heard));
        let now = now_ms();
        self.change(|book, _| {
            if let Some(term) = book.terms.get_mut(&key) {
                term.heard_as.remove(&heard);
            }
            book.unlearnt.insert(unlearnt_key(&key, &heard), now);
            true
        })
    }

    /// Dictation recognised `words`: counted, with when. The phrase is not kept.
    pub fn used(&self, words: &[String]) -> Result<(), String> {
        if words.is_empty() {
            return Ok(());
        }
        let now = now_ms();
        self.change(|book, all| {
            let mut changed = false;
            for word in words {
                let key = plain(word);
                if key.is_empty() || all.forgotten.get(&key).is_some_and(|at| all.terms.get(&key).is_none_or(|t| t.taught_ms <= *at)) {
                    continue;
                }
                let term = book.terms.entry(key).or_default();
                if term.word.is_empty() {
                    term.word = word.clone();
                }
                term.sources.insert(SAID.to_string());
                term.uses = term.uses.saturating_add(1);
                term.last_ms = now;
                changed = true;
            }
            changed
        })
    }

    /// The names `source` (`repo:<name>`, `title:<application>`) has now. With `all_of_it`, a
    /// term it had and no longer has is its no more, and one that was nothing else's is gone.
    /// A forgotten term is not gathered again.
    pub fn gathered(&self, source: &str, words: &[String], all_of_it: bool) -> Result<(), String> {
        self.change(|book, all| {
            let mut changed = false;
            let keys: BTreeSet<String> = words.iter().map(|w| plain(w)).collect();
            if all_of_it {
                for (key, term) in &mut book.terms {
                    if !keys.contains(key) && term.sources.remove(source) {
                        changed = true;
                    }
                }
                let before = book.terms.len();
                book.terms.retain(|_, t| !t.sources.is_empty() || t.taught_ms > 0 || t.uses > 0 || !t.heard_as.is_empty());
                changed |= book.terms.len() != before;
            }
            for (place, word) in words.iter().enumerate() {
                let key = plain(word);
                if key.chars().count() < 4 || all.forgotten.contains_key(&key) && !all.terms.contains_key(&key) {
                    continue;
                }
                let term = book.terms.entry(key).or_default();
                // The likeliest first, as they were given.
                let weight = (words.len() - place) as u32;
                if all_of_it && term.weight != weight {
                    term.weight = weight;
                    changed = true;
                }
                if term.word.is_empty() {
                    term.word = word.clone();
                    changed = true;
                }
                changed |= term.sources.insert(source.to_string());
            }
            changed
        })
    }

    /// The repositories read so far, each with what it was like when read (`scan::Repo::key`):
    /// this machine's own note, in its own folder.
    fn scans(&self) -> BTreeMap<String, String> {
        std::fs::read(self.local().join("glossary-scans.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Read `repo`'s names into the glossary if it has changed since they were last read.
    /// Whether it was read.
    pub fn read_repo(&self, repo: &crate::scan::Repo) -> bool {
        let root = repo.root.to_string_lossy().into_owned();
        let mut scans = self.scans();
        if scans.get(&root) == Some(&repo.key) {
            return false;
        }
        let started = std::time::Instant::now();
        let names = crate::scan::names(&repo.root);
        log::info!("glossary: read {} names from the repository {} in {:.0} ms", names.len(), repo.name, started.elapsed().as_secs_f32() * 1000.0);
        if let Err(why) = self.gathered(&format!("repo:{}", repo.name), &names, true) {
            log::warn!("glossary: {why}");
            return false;
        }
        scans.insert(root, repo.key.clone());
        let path = self.local().join("glossary-scans.json");
        let _ = std::fs::create_dir_all(self.local()).and_then(|_| std::fs::write(&path, serde_json::to_vec_pretty(&scans).unwrap_or_default()));
        true
    }

    /// What changes when any machine's file does.
    fn stamp(&self) -> Vec<(String, SystemTime, u64)> {
        let mut stamp: Vec<(String, SystemTime, u64)> = std::fs::read_dir(self.folder.join(FOLDER))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                Some((e.file_name().to_string_lossy().into_owned(), meta.modified().ok()?, meta.len()))
            })
            .collect();
        stamp.sort();
        stamp
    }
}

/// The coined words of the titles of the room's windows, into the glossary: each under its
/// application. `windows` is (application, title). Called when dictation starts.
pub fn gather_titles(folder: &Path, windows: &[(String, String)]) {
    let store = Store::new(folder);
    let mut by_app: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (app, title) in windows {
        let found = crate::scan::coined_in(title);
        if !found.is_empty() {
            by_app.entry(app.as_str()).or_default().extend(found);
        }
    }
    for (app, words) in by_app {
        if let Err(why) = store.gathered(&format!("title:{app}"), &words, false) {
            log::warn!("glossary: {why}");
        }
    }
}

/// What the buddy put right by hand since `typed` (phrases dictation typed into a window) was
/// typed, read off what the window shows now (`learn.rs`), and kept: each new word a term, each
/// old one its mishearing. What was learnt, as (heard, word).
pub fn learn_from_edit(folder: &Path, own: &[String], typed: &[String], shown: &str) -> Vec<(String, String)> {
    if typed.is_empty() || shown.trim().is_empty() {
        return Vec::new();
    }
    let glossary = Glossary::load(folder);
    let is_name = |word: &str| glossary.has(word) || own.iter().any(|w| plain(w) == plain(word)) || word.split(' ').any(crate::scan::coined);
    let mut learnt: Vec<(String, String)> = Vec::new();
    for phrase in typed {
        for lesson in crate::learn::corrections(phrase, shown, &is_name) {
            if !learnt.contains(&lesson) {
                learnt.push(lesson);
            }
        }
    }
    let store = Store::new(folder);
    learnt.retain(|(heard, word)| match store.teach(word, Some(heard), CORRECTED) {
        Ok(()) => {
            log::info!("glossary: learnt a name of {} letters from a correction by hand (written as {} before)", word.chars().count(), heard.chars().count());
            true
        }
        Err(why) => {
            log::warn!("glossary: {why}");
            false
        }
    });
    learnt
}

/// The glossary as one listener uses it, phrase after phrase: dictation's writer, SpatiPal's
/// ears. Read again when any machine's file has changed -- looked at when a phrase is about to
/// be written, never on a timer.
pub struct Terms {
    store: Option<Store>,
    glossary: Glossary,
    stamp: Vec<(String, SystemTime, u64)>,
}

/// The small model has this long to say which name an unsure word is.
const MODEL_WAIT: Duration = Duration::from_secs(4);
const MODEL_THINKING_WAIT: Duration = Duration::from_secs(20);

impl Terms {
    /// The glossary where `settings` says the shared folder is; with none (a test's settings),
    /// only the hand-kept list.
    pub fn open(settings: &VoiceSettings) -> Terms {
        let store = settings.shared.as_deref().map(Store::new);
        let mut terms = Terms { store, glossary: Glossary::default(), stamp: Vec::new() };
        terms.refresh(true);
        terms
    }

    fn refresh(&mut self, first: bool) {
        let Some(store) = &self.store else { return };
        let stamp = store.stamp();
        if first || stamp != self.stamp {
            self.glossary = Glossary::load(&store.folder);
            self.stamp = stamp;
        }
    }

    /// The terms for a phrase said into `focus` now. If the focus is at work in a repository
    /// on this machine that has changed since it was read, it is read first.
    pub fn choose(&mut self, settings: &VoiceSettings, focus: &Description, recent: &[String]) -> Chosen {
        let mut repo = None;
        // A window of another machine's names its folders, not this one's: its host reads
        // them and says them (`scan::vocabulary_for`).
        if !focus.directory.is_empty() && !focus.app.starts_with("remote.") {
            if let Some(found) = crate::scan::repo_of(&focus.directory) {
                if let Some(store) = &self.store {
                    store.read_repo(&found);
                }
                repo = Some(found.name);
            }
        }
        self.refresh(false);
        self.glossary.choose(&settings.words, focus, recent, repo.as_deref())
    }

    /// What Whisper `heard`, put right against `chosen`: learnt mishearings and near misses
    /// (`words::put_right`), then the small model for a word still unsure, and the terms said
    /// counted. Never fails: what cannot be done is left as it was heard.
    pub fn put_right(&mut self, hemera: &Hemera, settings: &VoiceSettings, chosen: &Chosen, text: &str, heard: &Heard) -> String {
        let fixed = words::put_right(text, &heard.words, &chosen.lists);
        for (was, now) in &fixed.changed {
            log::debug!("glossary: {was:?} put right as {now:?}");
        }
        let mut text = fixed.text;
        if !fixed.unsure.is_empty() && !chosen.lists.near.is_empty() {
            match ask_model(hemera, settings, &chosen.lists.near, &text, &fixed.unsure) {
                Ok(read) => {
                    for (word, name) in read {
                        log::debug!("glossary: the small model reads {word:?} as {name:?}");
                        text = words::replace_word(&text, &word, &name);
                    }
                }
                Err(why) => log::warn!("glossary: the small model could not be asked about an unsure word ({why}); left as heard"),
            }
        }
        if let Some(store) = &self.store {
            let said = words::names_in(&text, &chosen.all);
            if let Err(why) = store.used(&said) {
                log::warn!("glossary: {why}");
            }
        }
        text
    }
}

/// The small model's reading of the `unsure` words of `text`, given the `names` that fit: for
/// each word it takes for a name, that name. **Held to the names it was given, and to ones the
/// word could have been heard for**: a small model asked which name a word is will name one
/// for any word.
fn ask_model(hemera: &Hemera, settings: &VoiceSettings, names: &[String], text: &str, unsure: &[String]) -> Result<Vec<(String, String)>, String> {
    let names: Vec<&String> = names.iter().take(60).collect();
    // **Told to doubt.** Asked for "the name that sounds like it", the same model made
    // "Spesial Audio" "Spatiand Audio" and "SpatiV" "SpatiWorld" (the rig, 2026-12-16); told
    // that most words are not names, it named none wrongly and fewer rightly.
    let system = "A speech recogniser wrote a sentence and was unsure of some words. They may be names from the glossary that \
                  it could not spell. For each unsure word, answer one line: the word, then ' = ', then the glossary name it \
                  was meant to be, exactly as the glossary spells it, or 'none' if it is not one of them. Most words are \
                  not names: when in doubt answer none. No other text.";
    let user = format!(
        "<glossary>{}</glossary>\n<sentence>{text}</sentence>\n<unsure>{}</unsure>",
        names.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", "),
        unsure.join(", ")
    );
    let thinking = crate::hemera::thinks(&hemera.thinking_fields(&settings.cleanup_model, &settings.cleanup_effort, false));
    let (most, wait) = if thinking { (2048, MODEL_THINKING_WAIT) } else { (80, MODEL_WAIT) };
    let answer = hemera.complete_thinking(&settings.cleanup_model, &[Message::system(system), Message::user(user)], most, wait, &settings.cleanup_effort)?;
    log::debug!("glossary: asked about {unsure:?}, the small model answered {answer:?}");
    Ok(model_reading(&answer, &names.iter().map(|n| n.to_string()).collect::<Vec<_>>(), unsure))
}

/// What of the model's `answer` stands: lines `word = Name` whose word is one that was asked
/// about and whose name is one of `names`, as spelled, and near enough to the word to have been
/// heard for it -- the same first letter and two letters in three: "Spesial" is not "Spatiand",
/// whatever the model says.
fn model_reading(answer: &str, names: &[String], unsure: &[String]) -> Vec<(String, String)> {
    let mut read = Vec::new();
    for line in answer.lines() {
        let Some((word, name)) = line.split_once('=') else { continue };
        let (word, name) = (word.trim().trim_matches(|c: char| !c.is_alphanumeric()), name.trim().trim_matches(|c: char| !c.is_alphanumeric()));
        let Some(word) = unsure.iter().find(|u| u.eq_ignore_ascii_case(word)) else { continue };
        let Some(name) = names.iter().find(|n| n.as_str() == name) else { continue };
        let (w, n) = (plain(word), plain(name));
        let longest = w.chars().count().max(n.chars().count());
        if w.chars().next() == n.chars().next() && words::distance(&w, &n) * 3 <= longest && !read.iter().any(|(had, _)| had == word) {
            read.push((word.clone(), name.clone()));
        }
    }
    read
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spatiand-glossary-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("apps")).unwrap();
        dir
    }

    fn v(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn words_learnt_by_several_at_once_are_all_kept() {
        let root = scratch("at-once");
        let folder = root.join("apps");
        std::thread::scope(|all| {
            for who in ["alpha", "beta", "gamma", "delta"] {
                let store = Store::new(&folder);
                all.spawn(move || {
                    for i in 0..25 {
                        store.teach(&format!("Zorb{who}{}", "x".repeat(i)), Some("sorbi"), TAUGHT).unwrap();
                    }
                });
            }
        });
        assert_eq!(Glossary::load(&folder).terms().count(), 100);
        assert_eq!(std::fs::read_dir(folder.join(FOLDER)).unwrap().count(), 1, "one file, and nothing left beside it");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_term_taught_is_kept_with_its_mishearing_and_forgotten_for_good() {
        let root = scratch("teach");
        let store = Store::new(&root.join("apps"));
        store.teach("Zorbiand", Some("Passion"), TAUGHT).unwrap();
        store.teach("Zorbiand", Some("Sorbi and"), CORRECTED).unwrap();
        store.teach("ZorbiPal", None, TAUGHT).unwrap();
        // Its own name is no mishearing of it.
        store.teach("ZorbiPal", Some("zorbi pal"), TAUGHT).unwrap();
        let all = Glossary::load(&root.join("apps"));
        let term = all.terms().find(|t| t.word == "Zorbiand").unwrap();
        assert_eq!(term.heard_as.keys().cloned().collect::<Vec<_>>(), v(&["passion", "sorbi and"]));
        assert!(term.sources.contains(TAUGHT) && term.sources.contains(CORRECTED));
        assert!(all.terms().find(|t| t.word == "ZorbiPal").unwrap().heard_as.is_empty());
        assert!(store.teach("this is not a single name", None, TAUGHT).is_err());
        assert!(store.teach("1234", None, TAUGHT).is_err());

        // A wrong lesson undone: the term stays, the mishearing goes.
        store.unlearn("Zorbiand", "Passion").unwrap();
        let all = Glossary::load(&root.join("apps"));
        assert_eq!(all.terms().find(|t| t.word == "Zorbiand").unwrap().heard_as.keys().cloned().collect::<Vec<_>>(), v(&["sorbi and"]));

        // Forgotten: gone, and neither gathering nor saying brings it back; teaching does.
        store.forget("Zorbiand").unwrap();
        store.gathered("repo:zorbi", &v(&["Zorbiand", "Plummox"]), true).unwrap();
        store.used(&v(&["Zorbiand"])).unwrap();
        let all = Glossary::load(&root.join("apps"));
        assert!(!all.has("Zorbiand") && all.has("Plummox"));
        std::thread::sleep(Duration::from_millis(3));
        store.teach("Zorbiand", None, TAUGHT).unwrap();
        assert!(Glossary::load(&root.join("apps")).has("zorbiand"));
        // The buddy's alone.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = std::fs::read_dir(root.join("apps").join(FOLDER)).unwrap().flatten().next().unwrap();
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn two_machines_terms_are_read_together_and_one_s_forgetting_holds_on_both() {
        let root = scratch("machines");
        let folder = root.join("apps").join(FOLDER);
        std::fs::create_dir_all(&folder).unwrap();
        // Another machine's file, as the synchronisation brings it.
        let other = serde_json::json!({
            "terms": {
                "zorbiand": {"word": "Zorbiand", "sources": ["repo:zorbi"], "uses": 3, "last_ms": 1000, "heard_as": {"passion": {"count": 2, "last_ms": 900}}},
                "plummox": {"word": "Plummox", "sources": ["title:app"], "uses": 1, "last_ms": 500},
            },
            "newer": {"kept": true},
        });
        std::fs::write(folder.join("othermachine0001.json"), other.to_string()).unwrap();
        std::fs::write(folder.join("halfwritten00002.json"), "{\"terms\": {\"zo").unwrap();
        let store = Store::new(&root.join("apps"));
        store.used(&v(&["Zorbiand"])).unwrap();
        let all = Glossary::load(&root.join("apps"));
        let term = all.terms().find(|t| t.word == "Zorbiand").unwrap();
        assert_eq!(term.uses, 4);
        assert!(term.sources.contains("repo:zorbi") && term.sources.contains(SAID));
        assert_eq!(term.heard_as["passion"].count, 2);
        assert_eq!(all.learnt().iter().map(|t| t.word.as_str()).collect::<Vec<_>>(), vec!["Zorbiand", "Plummox"]);
        // Forgotten here: gone though the other machine's file still has it, which this
        // machine never writes.
        store.forget("Plummox").unwrap();
        store.unlearn("Zorbiand", "passion").unwrap();
        let all = Glossary::load(&root.join("apps"));
        assert!(!all.has("Plummox"));
        assert!(all.terms().find(|t| t.word == "Zorbiand").unwrap().heard_as.is_empty());
        assert_eq!(std::fs::read_to_string(folder.join("othermachine0001.json")).unwrap(), other.to_string());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_repository_s_names_are_its_until_it_drops_them() {
        let root = scratch("gathered");
        let store = Store::new(&root.join("apps"));
        store.gathered("repo:zorbi", &v(&["Zorbiand", "Plummox", "abc"]), true).unwrap();
        store.gathered("title:app", &v(&["Plummox"]), false).unwrap();
        store.used(&v(&["Zorbiand"])).unwrap();
        store.gathered("repo:zorbi", &v(&["Quuxly"]), true).unwrap();
        let all = Glossary::load(&root.join("apps"));
        // Said once, it is kept; another source's, it is kept; too short, it never was one.
        assert!(all.has("Zorbiand") && all.has("Plummox") && all.has("Quuxly") && !all.has("abc"));
        assert!(!all.terms().find(|t| t.word == "Plummox").unwrap().sources.contains("repo:zorbi"));
        assert_eq!(all.gathered(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn terms_are_chosen_by_how_they_fit_the_focus_then_how_lately_they_were_said() {
        let now = now_ms();
        let term = |word: &str, sources: &[&str], uses: u32, last_ms: u64| {
            (plain(word), Term { word: word.into(), sources: sources.iter().map(|s| s.to_string()).collect(), uses, last_ms, ..Default::default() })
        };
        let mut book = Book::default();
        book.terms.extend([
            term("Zorbiand", &["repo:zorbi"], 9, now - 86_400_000),
            term("ZorbiQuill", &["repo:zorbi"], 2, now - 90_000_000),
            term("Plummox", &["repo:other"], 50, now - 86_400_000),
            term("Quuxly", &["title:org.app.notes"], 0, 0),
            term("Frobnitz", &["said"], 1, now - 60_000),
            term("Wibblet", &["repo:other"], 0, 0),
        ]);
        book.terms.get_mut("plummox").unwrap().heard_as.insert("plum ox".into(), Misheard { count: 1, last_ms: 5 });
        book.terms.get_mut("zorbiand").unwrap().heard_as.insert("passion".into(), Misheard { count: 1, last_ms: 5 });
        let glossary = Glossary::of(&[book]);
        let own = v(&["hemera", "Steam Deck"]);

        // A terminal at work in the repository: the hand-kept list, then what was said a minute
        // ago and the repository's names, the most lately said first; the rest not at all.
        let focus = Description { kind: "terminal".into(), directory: "~/zorbi".into(), ..Default::default() };
        let chosen = glossary.choose(&own, &focus, &[], Some("zorbi"));
        assert_eq!(chosen.names, v(&["hemera", "Steam Deck", "Frobnitz", "Zorbiand", "ZorbiQuill"]));
        assert_eq!(chosen.lists.near, chosen.names);
        assert_eq!(chosen.lists.far, v(&["Plummox", "Quuxly", "Wibblet"]));
        let lesson = |heard: &str| chosen.lists.lessons.iter().find(|l| l.heard == heard).unwrap().clone();
        assert!(lesson("passion").fits && !lesson("plum ox").fits);
        assert_eq!(chosen.all.len(), 8);

        // Elsewhere, nothing of the repository's fits -- but a name on the title does, and one
        // in the titles around it, and one in what was just said.
        let mut focus = Description::titled("org.app.notes", "Notes about Wibblet");
        focus.around = v(&["~/zorbi: ZorbiQuill"]);
        let chosen = glossary.choose(&own, &focus, &v(&["Tadi Plummox sudah jalan."]), None);
        assert_eq!(chosen.names, v(&["hemera", "Steam Deck", "Wibblet", "Frobnitz", "Plummox", "ZorbiQuill", "Quuxly"]));
        assert_eq!(chosen.lists.far, v(&["Zorbiand"]));
        let lesson = |heard: &str| chosen.lists.lessons.iter().find(|l| l.heard == heard).unwrap().clone();
        assert!(!lesson("passion").fits && lesson("plum ox").fits);

        // What the window itself says may be said is a name there, the glossary's or not; and
        // the hand-kept list's spelling is the buddy's, whatever a repository writes.
        let focus = Description { vocabulary: v(&["Cargo.toml", "zorbiand", "HEMERA"]), ..Default::default() };
        let mut book = Book::default();
        book.terms.extend([term("Zorbiand", &["repo:zorbi"], 9, now - 86_400_000), term("Hemera", &["repo:zorbi"], 0, 0)]);
        let glossary = Glossary::of(&[book]);
        let chosen = glossary.choose(&own, &focus, &[], None);
        assert_eq!(chosen.names, v(&["hemera", "Zorbiand", "Steam Deck", "Cargo.toml"]));
    }

    #[test]
    fn the_small_model_is_held_to_the_names_it_was_given_and_to_what_could_be_heard() {
        let names = v(&["SpatiMesh", "Spatiand", "hemera"]);
        let unsure = v(&["Spazzimesh", "Plonk"]);
        assert_eq!(model_reading("Spazzimesh = SpatiMesh\nPlonk = none", &names, &unsure), vec![("Spazzimesh".to_string(), "SpatiMesh".to_string())]);
        // A name it made up, a word it was not asked about, a name nothing like the word, prose.
        assert_eq!(model_reading("Spesial = Spatiand\nSpatiV = SpatiMesh", &names, &v(&["Spesial", "SpatiV"])), Vec::new());
        for answer in ["Spazzimesh = SpatiMash", "window = Spatiand", "Plonk = hemera", "Plonk = Spatiand", "The word Spazzimesh is SpatiMesh.", ""] {
            assert_eq!(model_reading(answer, &names, &unsure), Vec::new(), "{answer}");
        }
    }

    /// Needs hemera (`HEMERA`, else the saved AI settings'), so it is ignored by default:
    /// `cargo test -p spatiand-voice --lib the_small_model_names -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn the_small_model_names_an_unsure_word_or_none() {
        let _ = env_logger::builder().is_test(true).filter_module("spatiand_voice", log::LevelFilter::Debug).try_init();
        let settings = VoiceSettings::default();
        let hemera = Hemera::new(&crate::settings::hemera_for_tests());
        assert!(hemera.is_set(), "no hemera: HEMERA=<address>, or one set in the AI settings");
        let names = v(&["Spatiand", "SpatiQuill", "SpatiShelf", "SpatiReel", "SpatiLoupe", "SpatiMesh", "SpatiPal", "SpatiKey", "Steam Deck", "hemera", "deepmagpie"]);
        // The model may be starting: in the room that phrase is left as heard; here it is waited for.
        let _ = hemera.complete(&settings.cleanup_model, &[Message::user("Say ok.")], 8, Duration::from_secs(120));
        for (text, unsure, wanted) in [
            ("We should test SpatiPal and SpottyQuill on the Beam Pro tonight.", "SpottyQuill", Some("SpatiQuill")),
            ("Is hemera running on DeepMagPy right now?", "DeepMagPy", Some("deepmagpie")),
            ("Please open Spazzimesh and go to the settings page.", "Spazzimesh", Some("SpatiMesh")),
            ("Aku ketemu Budiarto di kantor, terus kita ngopi.", "Budiarto", None),
            ("The new Zentrovax update is out today.", "Zentrovax", None),
        ] {
            let read = ask_model(&hemera, &settings, &names, text, &v(&[unsure]));
            println!("{unsure:?} -> {read:?}");
            let read = read.expect("the model answered");
            // A name it does not see is left as heard, which costs nothing; a name made of a
            // word that is none is what must not happen.
            if wanted.is_none() {
                assert_eq!(read, Vec::new(), "{text}");
            } else if let Some((_, name)) = read.first() {
                assert_eq!(Some(name.as_str()), wanted, "{text}");
            }
        }
    }

    #[test]
    fn what_was_put_right_by_hand_is_learnt_and_used_the_next_time() {
        let root = scratch("edit");
        let folder = root.join("apps");
        let typed = v(&["I restarted Passion on the deck and it works.", "Then nothing else was changed in here."]);
        let shown = "Notes.\nI restarted Zorbiand on the deck and it works. Then nothing else was changed in here.";
        assert_eq!(learn_from_edit(&folder, &[], &typed, shown), vec![("passion".to_string(), "Zorbiand".to_string())]);
        let settings = VoiceSettings { shared: Some(folder.clone()), words: Vec::new(), ..VoiceSettings::default() };
        let mut terms = Terms::open(&settings);
        let focus = Description::titled("notes", "Zorbiand notes");
        let chosen = terms.choose(&settings, &focus, &[]);
        assert_eq!(chosen.names, v(&["Zorbiand"]));
        let heard = Heard { text: "Passion is up.".into(), sure: 0.8, words: vec![(" Passion".into(), 0.4), (" is".into(), 0.9), (" up.".into(), 0.9)] };
        let hemera = Hemera::new("");
        assert_eq!(terms.put_right(&hemera, &settings, &chosen, &heard.text, &heard), "Zorbiand is up.");
        // Said, it is counted -- seen by a listener already open, with no timer.
        let chosen = terms.choose(&settings, &Description::default(), &[]);
        assert_eq!(Glossary::load(&folder).terms().next().unwrap().uses, 1);
        // Just said, it still fits; believed, "passion" is passion.
        assert!(chosen.lists.lessons[0].fits);
        let heard = Heard { text: "My passion is music.".into(), sure: 0.9, words: vec![(" My".into(), 0.9), (" passion".into(), 0.95), (" is".into(), 0.9), (" music.".into(), 0.9)] };
        assert_eq!(terms.put_right(&hemera, &settings, &chosen, &heard.text, &heard), "My passion is music.");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_repository_the_focus_is_at_work_in_is_read_once_per_change() {
        let root = scratch("repo");
        let repo = root.join("zorbi");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(repo.join("README.md"), "# Zorbiand\nZorbiand and ZorbiQuill.\n").unwrap();
        let settings = VoiceSettings { shared: Some(root.join("apps")), words: Vec::new(), ..VoiceSettings::default() };
        let mut terms = Terms::open(&settings);
        let focus = Description { kind: "terminal".into(), directory: repo.to_string_lossy().into_owned(), ..Default::default() };
        assert_eq!(terms.choose(&settings, &focus, &[]).names, v(&["Zorbiand", "ZorbiQuill"]));
        // Not read again while nothing is committed: a new document is not seen yet.
        std::fs::write(repo.join("NEW.md"), "# Plummox\n").unwrap();
        assert_eq!(terms.choose(&settings, &focus, &[]).names.len(), 2);
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/next\n").unwrap();
        assert_eq!(terms.choose(&settings, &focus, &[]).names.len(), 3);
        // Another machine's window names its own folders: not read here.
        let remote = Description { app: "remote.other.terminal".into(), ..focus.clone() };
        assert!(terms.choose(&settings, &remote, &[]).lists.near.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
