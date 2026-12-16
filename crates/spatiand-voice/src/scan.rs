//! A repository's own names, gathered for the glossary (`glossary.rs`).
//!
//! When what has focus is at work in a folder that git keeps -- a terminal's, an editor's --
//! the names coined there are the ones about to be said: its crates and packages, its files and
//! folders, the headings of its documents and the capitalised words in them that are no words.
//! They are read **once per change**: the repository's `HEAD` and index say whether anything has
//! been committed, checked out or staged since, and only then is it read again. No timer, and
//! nothing that is not a folder opened in the room.
//!
//! Read with a limit on everything: how deep, how many entries, how many documents and how much
//! of each. A repository of any size costs about the same.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::ordinary::is_ordinary;

/// A folder git keeps.
#[derive(Clone, Debug, PartialEq)]
pub struct Repo {
    pub root: PathBuf,
    /// Its folder's name: what its names are filed under.
    pub name: String,
    /// Changes when something is committed, checked out or staged.
    pub key: String,
}

const DEEPEST: usize = 4;
const MOST_ENTRIES: usize = 6000;
const MOST_DOCUMENTS: usize = 80;
const MOST_OF_A_DOCUMENT: u64 = 256 * 1024;
/// How many names one repository gives.
pub const MOST_NAMES: usize = 250;

/// The repository `directory` is in, if it is in one. `~` is the home folder.
pub fn repo_of(directory: &str) -> Option<Repo> {
    let directory = directory.trim();
    let path = match directory.strip_prefix('~') {
        Some(rest) => PathBuf::from(std::env::var_os("HOME")?).join(rest.trim_start_matches('/')),
        None if directory.starts_with('/') => PathBuf::from(directory),
        None => return None,
    };
    let root = path.ancestors().take(16).find(|p| p.join(".git").exists())?;
    // A worktree's `.git` is a file naming where its own HEAD and index are.
    let dot = root.join(".git");
    let git = if dot.is_file() {
        let named = std::fs::read_to_string(&dot).ok()?;
        PathBuf::from(named.trim().strip_prefix("gitdir:")?.trim())
    } else {
        dot
    };
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let changed = |name: &str| {
        std::fs::metadata(git.join(name))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis())
    };
    let key = format!("{}:{}:{}:{}", head.trim(), changed("HEAD"), changed("index"), changed("logs/HEAD"));
    Some(Repo { root: root.to_path_buf(), name: root.file_name()?.to_string_lossy().into_owned(), key })
}

/// The names coined in the repository at `root`, the likeliest first, [`MOST_NAMES`] at most.
pub fn names(root: &Path) -> Vec<String> {
    let mut tally = Tally::default();
    let mut left = MOST_ENTRIES;
    let mut documents = Vec::new();
    walk(root, 0, &mut left, &mut tally, &mut documents);
    // The repository's own documents first: its README, then `docs/`, then the rest.
    documents.sort_by_key(|d: &PathBuf| {
        let inside = d.strip_prefix(root).map(|p| p.components().count()).unwrap_or(9);
        (inside, d.clone())
    });
    for document in documents.iter().take(MOST_DOCUMENTS) {
        if let Some(text) = read_some(document) {
            tally.document(&text);
        }
    }
    tally.names()
}

fn walk(folder: &Path, depth: usize, left: &mut usize, tally: &mut Tally, documents: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if *left == 0 {
            return;
        }
        *left -= 1;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            const NOT_ITS_OWN: &[&str] = &["target", "node_modules", "build", "out", "dist", "vendor", "third_party", "__pycache__", "venv", "Pods"];
            if NOT_ITS_OWN.contains(&name.as_str()) || name.ends_with(".noindex") {
                continue;
            }
            tally.file_name(&name);
            if depth < DEEPEST {
                walk(&entry.path(), depth + 1, left, tally, documents);
            }
        } else if kind.is_file() {
            let stem = name.rsplit_once('.').map_or(name.as_str(), |(stem, _)| stem);
            tally.file_name(stem);
            let lower = name.to_lowercase();
            if lower.ends_with(".md") || lower.ends_with(".txt") && depth == 0 {
                documents.push(entry.path());
            } else if matches!(name.as_str(), "Cargo.toml" | "package.json" | "pyproject.toml") {
                if let Some(text) = read_some(&entry.path()) {
                    tally.manifest(&text);
                }
            }
        }
    }
}

fn read_some(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(MOST_OF_A_DOCUMENT).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Names by how they are spelled, each spelling with how much speaks for it.
#[derive(Default)]
struct Tally {
    /// By the name in lower case: its spellings and their weights.
    seen: BTreeMap<String, BTreeMap<String, u32>>,
    /// The spellings its documents write, and how often: a name is spelled as they spell it.
    written: BTreeMap<String, BTreeMap<String, u32>>,
}

impl Tally {
    fn add(&mut self, word: &str, weight: u32) {
        if coined(word) {
            *self.seen.entry(word.to_lowercase()).or_default().entry(word.to_string()).or_default() += weight;
        }
    }

    /// A file's or a folder's name: whole if it is one word in capitals of its own
    /// (`SpatiQuill`), and each of its parts.
    fn file_name(&mut self, name: &str) {
        for part in name.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()) {
            self.add(part, 1);
        }
    }

    /// The names a manifest gives: `name = "spatiand-voice"`, `"name": "x"`.
    fn manifest(&mut self, text: &str) {
        for line in text.lines() {
            let line = line.trim().trim_start_matches('"');
            let Some(rest) = line.strip_prefix("name") else { continue };
            let rest = rest.trim_start().trim_start_matches('"').trim_start();
            let Some(value) = rest.strip_prefix('=').or_else(|| rest.strip_prefix(':')) else { continue };
            let value = value.trim().trim_matches(|c| c == '"' || c == '\'' || c == ',');
            for part in value.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()) {
                self.add(part, 5);
            }
        }
    }

    /// A document: its headings' words, and the capitalised words in it that are no words.
    fn document(&mut self, text: &str) {
        let mut fenced = false;
        for line in text.lines() {
            if line.trim_start().starts_with("```") {
                fenced = !fenced;
                continue;
            }
            if fenced {
                continue;
            }
            let heading = line.starts_with('#');
            for word in line.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
                if !coined(word) {
                    continue;
                }
                *self.written.entry(word.to_lowercase()).or_default().entry(word.to_string()).or_default() += 1;
                // A name counts for one where it is written as one; in small letters it is as
                // likely a command or a file.
                if word.chars().next().is_some_and(char::is_uppercase) {
                    self.add(word, if heading { 3 } else { 1 });
                }
            }
        }
    }

    fn names(self) -> Vec<String> {
        let written = self.written;
        let mut names: Vec<(u32, String)> = self
            .seen
            .into_iter()
            .map(|(key, spellings)| {
                let weight = spellings.values().sum();
                // As its documents write it most -- "hemera", though a sentence begins "Hemera";
                // "SpatiQuill", though its crate is `spatiquill` -- and where they do not write
                // it, as its files do.
                let most = |spellings: &BTreeMap<String, u32>| spellings.iter().max_by_key(|(s, w)| (**w, s.chars().any(char::is_uppercase))).map(|(s, _)| s.clone());
                let spelled = written.get(&key).and_then(most).or_else(|| most(&spellings)).unwrap_or_default();
                (weight, spelled)
            })
            .collect();
        names.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        names.into_iter().take(MOST_NAMES).map(|(_, name)| name).collect()
    }
}

/// Whether `word` is a name someone made up: letters (digits allowed after them), of a name's
/// length, and no word -- or two words run together with a capital inside (`SpatiQuill`,
/// `HoloFrame`), whatever its halves are. All capitals is an abbreviation, which Whisper spells
/// by itself.
pub fn coined(word: &str) -> bool {
    let letters = word.chars().filter(|c| c.is_alphabetic()).count();
    let length = word.chars().count();
    if !(4..=24).contains(&length) || letters < 4 || !word.chars().next().is_some_and(char::is_alphabetic) || !word.is_ascii() {
        return false;
    }
    // A hash, a version, a hexadecimal number.
    if word.chars().filter(char::is_ascii_digit).count() * 3 > length || (length >= 6 && word.chars().all(|c| c.is_ascii_hexdigit())) {
        return false;
    }
    if word.chars().filter(|c| c.is_alphabetic()).all(char::is_uppercase) {
        return false;
    }
    let inner_capital = word.chars().skip(1).any(char::is_uppercase) && word.chars().any(char::is_lowercase);
    if inner_capital {
        // `README`-like and `getValue`-like are not names; `SpatiQuill` is.
        return word.chars().next().is_some_and(char::is_uppercase) && !is_ordinary(word);
    }
    let alphabetic: String = word.chars().filter(|c| c.is_alphabetic()).collect();
    !is_ordinary(&alphabetic)
}

/// The coined words of a window's title, as they are written.
pub fn coined_in(title: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for word in title.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        if coined(word) && !found.iter().any(|f| f.eq_ignore_ascii_case(word)) {
            found.push(word.to_string());
        }
    }
    found
}

/// The names a host adds to what it says of a window at work in `directory`
/// (`spatiand_xr_surface_v1.describe`'s vocabulary): the repository's, read again only when it
/// has changed, the likeliest `most`. For a window on another machine, whose folders the room
/// cannot read.
pub fn vocabulary_for(directory: &str, most: usize) -> Vec<String> {
    use std::sync::{Mutex, OnceLock};
    static READ: OnceLock<Mutex<BTreeMap<PathBuf, (String, Vec<String>)>>> = OnceLock::new();
    let Some(repo) = repo_of(directory) else { return Vec::new() };
    let mut read = READ.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let fresh = read.get(&repo.root).is_some_and(|(key, _)| *key == repo.key);
    if !fresh {
        read.insert(repo.root.clone(), (repo.key.clone(), names(&repo.root)));
    }
    read[&repo.root].1.iter().take(most).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spatiand-scan-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn coined_names_are_told_from_words_numbers_and_abbreviations() {
        for name in ["Spatiand", "SpatiQuill", "spatipal", "hemera", "Wayland", "deepmagpie", "HoloFrame", "xclick"] {
            assert!(coined(name), "{name}");
        }
        for not in ["window", "Release", "README", "HTTP", "a1b2c3d4", "deadbeef", "v123", "the", "getValue", "Linux", "x", "2026"] {
            assert!(!coined(not), "{not}");
        }
    }

    #[test]
    fn a_repository_gives_its_crates_files_and_documents_names_once_per_change() {
        let root = scratch("repo");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::create_dir_all(root.join("crates/zorbiquill/src")).unwrap();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(root.join("target/debug/Frobnitz")).unwrap();
        std::fs::write(root.join("crates/zorbiquill/Cargo.toml"), "[package]\nname = \"zorbiquill\"\nversion = \"1\"\n").unwrap();
        std::fs::write(root.join("crates/zorbiquill/src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(root.join("README.md"), "# Zorbiand\n\nZorbiand is the room. The Window opens. ZorbiQuill is its terminal; ZorbiQuill types.\nQuuxly runs it: ask quuxly, start quuxly.\n```\nNotAName here\n```\n").unwrap();
        std::fs::write(root.join("docs/plummox-notes.md"), "## Plummox notes\nText about Plummox and Zorbiand.\n").unwrap();
        let found = names(&root);
        for name in ["Zorbiand", "ZorbiQuill", "Plummox"] {
            assert!(found.iter().any(|f| f == name), "{name} not in {found:?}");
        }
        // As its documents write it most, not as the crate spells it, nor as a sentence begins.
        assert!(!found.iter().any(|f| f == "zorbiquill"), "{found:?}");
        assert!(found.iter().any(|f| f == "quuxly") && !found.iter().any(|f| f == "Quuxly"), "{found:?}");
        for not in ["Window", "README", "main", "docs", "notes", "Frobnitz", "NotAName", "Text"] {
            assert!(!found.iter().any(|f| f.eq_ignore_ascii_case(not)), "{not} in {found:?}");
        }
        // The likeliest first.
        assert_eq!(found[0], "ZorbiQuill", "{found:?}");

        // Found from any folder inside it, and the same until something is committed.
        let inside = root.join("crates/zorbiquill/src");
        let repo = repo_of(inside.to_str().unwrap()).unwrap();
        assert_eq!(repo.root, root);
        assert_eq!(repo_of(root.to_str().unwrap()).unwrap().key, repo.key);
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/other\n").unwrap();
        assert_ne!(repo_of(root.to_str().unwrap()).unwrap().key, repo.key);
        assert_eq!(repo_of("relative/folder"), None);
        assert_eq!(vocabulary_for(inside.to_str().unwrap(), 2).len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_title_s_coined_words_are_found() {
        assert_eq!(coined_in("Zorbiand - the Release notes of ZorbiQuill and zorbiand"), vec!["Zorbiand".to_string(), "ZorbiQuill".to_string()]);
    }
}
