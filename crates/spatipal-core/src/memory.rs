//! A pal's memory: plain notes it keeps by itself, in its own folder.
//!
//! ```text
//! ~/.config/spatiand/apps/assistant/pals/<pal>/memory/
//!     index.md     what there is: the buddy's name as this pal knows it, and a line for each
//!                  note -- "- tea: how the buddy takes their tea"
//!     <note>.md    a note, plain text
//!     log.jsonl    every change, with the note as it was before and after: what the buddy
//!                  sees in SpatiPal's settings, and undoes there
//! ```
//!
//! The owner, 2026-12-19 (the build order, stage 6): "A folder of plain notes on the host, in
//! the pal's directory, with an index the model reads at the start of each session ... the model
//! edits on its own, with no question. Every change goes into a change log, so I can see what was
//! rewritten and undo it." And of their name: "let the pal ask naturally, and put it in its
//! memory. So not in setting. And each pal may have different memory of me" -- so the name is
//! here, a pal's own ([`Memory::buddy`]), and Spati's folder is `pals/pixel/`, its name of old.
//!
//! The mind is a host's, so it is the host that writes here; the folder is the shared one, and
//! reaches every machine. A window undoes a change by asking its host to (`link::Up::Undo`), so
//! that one program writes the log.
//!
//! What a note says is the buddy's: none of it is logged, only a note's name.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use spatiand_voice::chat::{tool, ToolCall};

use crate::store;
use crate::tools::{done, Done};

/// The most a note holds, in characters: a note is a few lines, not a document.
const LONGEST: usize = 4000;
/// The most notes a pal keeps.
const MOST: usize = 200;
/// The changes kept in the log.
const LOGGED: usize = 200;
/// How much of the notes' own text goes with a turn; past it they are listed, and read by name.
const WITH_A_TURN: usize = 1200;
/// How many notes go with a turn at most, the latest changed: the rest are named by memory_list.
const LISTED: usize = 30;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

pub struct Memory {
    dir: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub name: String,
    pub about: String,
    pub size: usize,
}

/// A change, as the log keeps it: enough to put the note back as it was, and again as it became.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    pub id: u64,
    pub at: u64,
    /// "wrote" (a note new or whole), "changed" (a part of one), "forgot" (a note gone),
    /// "name" (what the buddy is called).
    pub what: String,
    /// The note; empty for the buddy's name.
    pub note: String,
    /// The note's text before and after -- for the name, the name. `None`: there was none.
    pub before: Option<String>,
    pub after: Option<String>,
    pub about_before: String,
    pub about_after: String,
    pub undone: bool,
}

impl Change {
    /// The change in a few words, as the settings list it: never what the note says.
    pub fn words(&self) -> String {
        match self.what.as_str() {
            "name" => match &self.after {
                Some(name) => format!("calls you {name}"),
                None => "forgot your name".into(),
            },
            what => format!("{what} \u{201c}{}\u{201d}", self.note),
        }
    }
}

impl Change {
    /// The change as the buddy is shown it, on their own screen: [`Self::words`], and the
    /// start of what the note says now -- or said, for one forgotten.
    pub fn shown(&self) -> String {
        let text = match self.what.as_str() {
            "name" => None,
            "forgot" => self.before.as_deref(),
            _ => self.after.as_deref(),
        };
        match text.map(|t| one_line(t, 48)).filter(|t| !t.is_empty()) {
            Some(start) => format!("{}: {start}{}", self.words(), if text.is_some_and(|t| one_line(t, 49).chars().count() > 48) { "\u{2026}" } else { "" }),
            None => self.words(),
        }
    }
}

/// The longest name of a note's file, in letters.
const LONGEST_NAME: usize = 40;

/// A note's name as its file's: lower case, letters, digits and hyphens. A file's name is its own.
///
/// **What such a name cannot say is told by a tag at its end** (2027-01-01): "c++" was the note "c",
/// and two names alike in their first 40 letters were one note, the second written over the first. A
/// name with another sign in it, or a longer one, ends in six digits of the whole of it. Capitals, the
/// marks between words and quotation marks are only ways to write a name, and make no other of it.
fn slug(name: &str) -> Option<String> {
    let mut out = String::new();
    let mut lost = false;
    let name = name.trim().trim_end_matches(".md");
    for c in name.chars() {
        match c {
            c if c.is_alphanumeric() => out.extend(c.to_lowercase().filter(|c| c.is_alphanumeric())),
            '-' | '_' | '/' | '.' | ':' => out.push('-'),
            c if c.is_whitespace() => out.push('-'),
            '\'' | '"' | '\u{2018}' | '\u{2019}' | '\u{201c}' | '\u{201d}' => {}
            _ => lost = true,
        }
    }
    let mut out = out.split('-').filter(|word| !word.is_empty()).collect::<Vec<_>>().join("-");
    if out.is_empty() {
        return None;
    }
    if lost || out.chars().count() > LONGEST_NAME {
        let whole = name.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
        let tag: String = bssl_crypto::digest::Sha256::hash(whole.as_bytes()).iter().take(3).map(|b| format!("{b:02x}")).collect();
        let start: String = out.chars().take(LONGEST_NAME - 7).collect();
        out = format!("{}-{tag}", start.trim_end_matches('-'));
    }
    (out != "index" && out != "log").then_some(out)
}

fn one_line(text: &str, most: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(most).collect()
}

/// A file of the memory's as text: a letter saved in another encoding costs that letter, not the
/// file. None where there is none to read.
fn text_of(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// The note a line of the index is of: its name, and what it is about.
fn entry(line: &str) -> Option<(String, String)> {
    let entry = line.trim().strip_prefix("- ")?;
    let (name, about) = entry.split_once(':').unwrap_or((entry, ""));
    Some((slug(name)?, about.trim().to_string()))
}

impl Memory {
    /// The memory of the pal in `pals/<pal>/` -- of Spati, the built-in one, for none -- and never
    /// outside the pals' folder: of a name that can be no pal's folder, the built-in one's
    /// (`crate::pack::dir_of`; what a device says with such a name is refused before this).
    pub fn of(pal: &str) -> Memory {
        // A test that has not named a folder of its own has no memory: never the buddy's.
        #[cfg(test)]
        if !store::kept_elsewhere() {
            return Memory { dir: std::env::current_exe().unwrap().with_extension("no-memory").join(crate::pack::folder_of(pal)) };
        }
        Memory { dir: crate::pack::dir_of(pal).join("memory") }
    }

    pub fn at(dir: &Path) -> Memory {
        Memory { dir: dir.to_path_buf() }
    }

    pub fn folder(&self) -> &Path {
        &self.dir
    }

    fn note_path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.md"))
    }

    /// The index as its file has it: the buddy's name, and each note's line. Read leniently --
    /// it is plain text the buddy may have edited.
    fn index(&self) -> (Option<String>, Vec<(String, String)>) {
        let text = text_of(&self.dir.join("index.md")).unwrap_or_default();
        let mut buddy = None;
        let mut notes = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if let Some(name) = line.strip_prefix("buddy:") {
                buddy = Some(name.trim().to_string()).filter(|n| !n.is_empty());
            } else {
                notes.extend(entry(line));
            }
        }
        (buddy, notes)
    }

    /// The index written: the buddy's name, and the notes there are, in this order. **What else is
    /// in it stays as it is** -- the buddy's own words, before the notes, a line of a note that is not
    /// here (yet: another machine's file comes after its index) among them --, but the line of `gone`,
    /// the note just forgotten.
    fn keep_index(&self, buddy: &Option<String>, notes: &[(String, String)], gone: Option<&str>) -> Result<(), String> {
        let here = |name: &str| self.note_path(name).is_file();
        let was = text_of(&self.dir.join("index.md")).unwrap_or_default();
        let theirs = |line: &&str| match entry(line) {
            Some((name, _)) => gone != Some(name.as_str()) && !here(&name),
            None => line.trim() != "# Memory" && !line.trim().starts_with("buddy:"),
        };
        let theirs = was.lines().filter(theirs).collect::<Vec<_>>().join("\n");
        let mut text = String::from("# Memory\n");
        if let Some(name) = buddy {
            text.push_str(&format!("buddy: {name}\n"));
        }
        if !theirs.trim().is_empty() {
            text.push_str(theirs.trim_matches('\n'));
            text.push('\n');
        }
        for (name, about) in notes.iter().filter(|(name, _)| here(name)) {
            text.push_str(&format!("- {name}: {about}\n"));
        }
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        store::write(&self.dir.join("index.md"), &text)
    }

    /// What the buddy is called, as this pal knows it.
    pub fn buddy(&self) -> Option<String> {
        self.index().0
    }

    /// The notes there are: those of the index whose file is there, then any file the index
    /// does not have (put there by hand, or by another machine ahead of its index).
    pub fn list(&self) -> Vec<Note> {
        let (_, index) = self.index();
        let size = |name: &str| std::fs::metadata(self.note_path(name)).ok().map(|m| m.len() as usize);
        let mut notes: Vec<Note> = index.iter().filter_map(|(name, about)| Some(Note { name: name.clone(), about: about.clone(), size: size(name)? })).collect();
        let mut loose: Vec<String> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|f| f.file_name().to_str()?.strip_suffix(".md").map(str::to_string))
            .filter(|name| slug(name).as_deref() == Some(name.as_str()) && !notes.iter().any(|n| &n.name == name))
            .collect();
        loose.sort();
        notes.extend(loose.into_iter().filter_map(|name| Some(Note { size: size(&name)?, about: String::new(), name })));
        notes
    }

    pub fn read(&self, name: &str) -> Option<String> {
        text_of(&self.note_path(&slug(name)?))
    }

    /// A note as it is now and what it is about: `None` where there is none.
    fn now(&self, name: &str) -> (Option<String>, String) {
        let about = self.index().1.into_iter().find(|(n, _)| n == name).map(|(_, a)| a).unwrap_or_default();
        (text_of(&self.note_path(name)), about)
    }

    /// Make the note `name` be `text`, about `about` -- or not be, for `None`.
    fn set(&self, name: &str, text: Option<&str>, about: &str) -> Result<(), String> {
        let (buddy, mut notes) = self.index();
        notes.retain(|(n, _)| n != name);
        match text {
            Some(text) => {
                std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
                store::write(&self.note_path(name), text)?;
                notes.push((name.to_string(), one_line(about, 120)));
            }
            None => {
                let _ = std::fs::remove_file(self.note_path(name));
            }
        }
        self.keep_index(&buddy, &notes, text.is_none().then_some(name))
    }

    /// Keep a note whole: a new one, or one written over. No text forgets it.
    pub fn write(&self, name: &str, about: &str, text: &str) -> Result<Change, String> {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let name = slug(name).ok_or("Give the note a short name in plain words, like \"tea\" or \"work-hours\".")?;
        let (before, about_before) = self.now(&name);
        let text = text.trim();
        if text.chars().count() > LONGEST {
            return Err(format!("A note holds {LONGEST} characters at most: keep what matters, in a few lines."));
        }
        if text.is_empty() {
            if before.is_none() {
                return Err(format!("There is no note \"{name}\"."));
            }
            self.set(&name, None, "")?;
            return self.logged(Change { what: "forgot".into(), note: name, before, about_before, ..Default::default() });
        }
        if before.is_none() && self.list().len() >= MOST {
            return Err(format!("There are {MOST} notes already: add to one of them, or forget one."));
        }
        if before.as_deref().map(str::trim) == Some(text) {
            return Err(format!("Note \"{name}\" says that already."));
        }
        let about = if about.trim().is_empty() { about_before.clone() } else { one_line(about, 120) };
        self.set(&name, Some(&format!("{text}\n")), &about)?;
        self.logged(Change { what: "wrote".into(), note: name, before, after: Some(format!("{text}\n")), about_before, about_after: about, ..Default::default() })
    }

    /// Change a part of a note: `old`, exactly as it is written there, becomes `new`. With no
    /// `old`, `new` is added at its end.
    pub fn edit(&self, name: &str, old: &str, new: &str) -> Result<Change, String> {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let name = slug(name).ok_or("Which note? Give its name, as memory_list has it.")?;
        let (before, about) = self.now(&name);
        let Some(text) = before.clone() else { return Err(format!("There is no note \"{name}\": memory_write makes one.")) };
        let after = if old.trim().is_empty() {
            if new.trim().is_empty() {
                return Err("Say what to change: old is the text there now, new what it becomes.".into());
            }
            format!("{}\n{}\n", text.trim_end(), new.trim())
        } else if let Some(at) = text.find(old) {
            format!("{}{}{}", &text[..at], new, &text[at + old.len()..])
        } else if let Some(at) = text.find(old.trim()) {
            format!("{}{}{}", &text[..at], new.trim(), &text[at + old.trim().len()..])
        } else {
            return Err(format!("Note \"{name}\" does not say that: read it first (memory_read) and give the text exactly as it is there."));
        };
        if after.chars().count() > LONGEST {
            return Err(format!("A note holds {LONGEST} characters at most: keep what matters, in a few lines."));
        }
        if after.trim().is_empty() {
            self.set(&name, None, "")?;
            return self.logged(Change { what: "forgot".into(), note: name, before, about_before: about, ..Default::default() });
        }
        self.set(&name, Some(&after), &about)?;
        self.logged(Change { what: "changed".into(), note: name, before, after: Some(after), about_before: about.clone(), about_after: about, ..Default::default() })
    }

    /// Keep what the buddy is called; nothing forgets it.
    pub fn call_buddy(&self, name: &str) -> Result<Change, String> {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let name = one_line(name, 40);
        let (before, notes) = self.index();
        let after = Some(name).filter(|n| !n.is_empty());
        if before == after {
            return Err(match &after {
                Some(name) => format!("You call them {name} already."),
                None => "You know no name for them.".into(),
            });
        }
        self.keep_index(&after, &notes, None)?;
        self.logged(Change { what: "name".into(), before, after, ..Default::default() })
    }

    /// The changes made, the oldest first.
    pub fn log(&self) -> Vec<Change> {
        let text = text_of(&self.dir.join("log.jsonl")).unwrap_or_default();
        text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }

    fn keep_log(&self, all: &[Change]) -> Result<(), String> {
        let from = all.len().saturating_sub(LOGGED);
        let text: String = all[from..].iter().filter_map(|c| serde_json::to_string(c).ok()).map(|line| line + "\n").collect();
        store::write(&self.dir.join("log.jsonl"), &text)
    }

    fn logged(&self, mut change: Change) -> Result<Change, String> {
        let mut all = self.log();
        change.id = all.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        change.at = store::now();
        all.push(change.clone());
        self.keep_log(&all)?;
        Ok(change)
    }

    /// **Undo the change `id`** -- the note (or the name) is as it was before it -- or, undone
    /// already, make it again. Only while the note is still as that change left it: a later
    /// change to the same note is undone first, or what it wrote would be lost unseen.
    /// What was done, in a few words.
    pub fn undo(&self, id: u64) -> Result<String, String> {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = self.log();
        let Some(change) = all.iter_mut().find(|c| c.id == id) else { return Err("That change is no longer in the log.".into()) };
        let (from, to, about) = if change.undone { (&change.before, &change.after, &change.about_after) } else { (&change.after, &change.before, &change.about_before) };
        if change.what == "name" {
            let (now, notes) = self.index();
            if &now != from {
                return Err("The name has changed since: undo the later change first.".into());
            }
            self.keep_index(to, &notes, None)?;
        } else {
            let (now, _) = self.now(&change.note);
            if &now != from {
                return Err(format!("Note \u{201c}{}\u{201d} has changed since: undo the later change first.", change.note));
            }
            self.set(&change.note, to.as_deref(), about)?;
        }
        change.undone = !change.undone;
        let words = format!("{}: {}", if change.undone { "Undone" } else { "Done again" }, change.words());
        self.keep_log(&all)?;
        Ok(words)
    }

    /// **What goes with a turn**: the notes there are, with their text while it is little, and
    /// past that by name and what each is about, to be read by name. Nothing, with no notes:
    /// the tools say what memory is for.
    ///
    /// **At most [`LISTED`] of them, the latest changed** (the review of 2026-12-22): every note's
    /// line went with every turn, and a pal that keeps two hundred notes would have them all read
    /// with each request. The others are said in a number, and named by `memory_list`.
    pub fn note(&self) -> String {
        let notes = self.list();
        if notes.is_empty() {
            return String::new();
        }
        // The index has them in the order they were last changed (`set` puts a note changed at
        // its end); the files it does not have, after it, are older as far as it knows.
        let (_, index) = self.index();
        let indexed = notes.iter().filter(|n| index.iter().any(|(name, _)| *name == n.name)).count();
        let mut latest: Vec<usize> = (0..indexed).rev().chain(indexed..notes.len()).take(LISTED).collect();
        latest.sort_unstable();
        let more = notes.len() - latest.len();
        let mut lines = vec!["[Your memory: the notes you keep, from earlier conversations too.".to_string()];
        let mut left = WITH_A_TURN;
        let mut listed = false;
        for note in latest.iter().map(|i| &notes[*i]) {
            let about = if note.about.is_empty() { String::new() } else { format!(" ({})", note.about) };
            match self.read(&note.name).filter(|text| text.chars().count() <= left) {
                Some(text) => {
                    left -= text.chars().count();
                    lines.push(format!("- {}{about}: {}", note.name, text.trim().replace('\n', "\n  ")));
                }
                None => {
                    listed = true;
                    lines.push(format!("- {}{about}: not shown here", note.name));
                }
            }
        }
        if more > 0 {
            lines.push(format!("- and {more} more: memory_list names them."));
        }
        if listed {
            lines.push("A note not shown here is read with memory_read.".into());
        }
        format!("{}]", lines.join("\n"))
    }
}

/// The tools a model keeps its memory with. Their keys in the schema's order, alphabetical:
/// hemera holds a call's keys to it.
pub fn tools() -> Vec<Value> {
    vec![
        tool("memory_list", "The notes you keep in your memory, by name, with what each is about.", json!({}), &[]),
        tool("memory_read", "Read one of your notes, by its name.", json!({"name": {"type": "string"}}), &["name"]),
        tool(
            "memory_write",
            "Keep a note in your memory for later conversations, or write one over whole: something about the buddy, what they like, a decision, where a thing is. \
             Do it on your own whenever you learn something worth knowing next time; do not ask first. With empty text the note is forgotten.",
            json!({
                "about": {"type": "string", "description": "What the note is about, in a few words"},
                "name": {"type": "string", "description": "A short name for the note, like tea or work-hours"},
                "text": {"type": "string", "description": "The note: a few plain lines"},
            }),
            &["name", "text"],
        ),
        tool(
            "memory_edit",
            "Change part of one of your notes: old is the text as it is there now, new what it becomes. With no old, new is added at the note's end.",
            json!({"name": {"type": "string"}, "new": {"type": "string"}, "old": {"type": "string"}}),
            &["name", "new"],
        ),
        tool(
            "buddy_name",
            "Keep what the buddy wants to be called, when they tell you their name or ask to be called something. From then on you call them that.",
            json!({"name": {"type": "string"}}),
            &["name"],
        ),
    ]
}

/// Whether `name` is a tool that changes the memory.
pub fn writes(name: &str) -> bool {
    matches!(name, "memory_write" | "memory_edit" | "buddy_name")
}

/// Whether `name` is a tool that reads the memory: its answer is the notes' own text.
pub fn reads(name: &str) -> bool {
    matches!(name, "memory_list" | "memory_read")
}

/// Do a call if it is one of the memory's, for the pal `pal`; `None` for any other tool.
pub fn run(pal: &str, call: &ToolCall) -> Option<Done> {
    run_in(&Memory::of(pal), call)
}

fn run_in(memory: &Memory, call: &ToolCall) -> Option<Done> {
    if !matches!(call.name.as_str(), "memory_list" | "memory_read" | "memory_write" | "memory_edit" | "buddy_name") {
        return None;
    }
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    let get = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    // What a call left out is not empty (a small model writes one as text at times, held to no
    // schema): a note whose text was left out was forgotten.
    let must = match call.name.as_str() {
        "memory_write" => Some("text"),
        "memory_edit" => Some("new"),
        "buddy_name" => Some("name"),
        _ => None,
    };
    if let Some(key) = must.filter(|key| args.get(key).and_then(Value::as_str).is_none()) {
        return Some(done(format!("Give {key} too: nothing was changed."), None));
    }
    let kept = |change: Result<Change, String>, said: &dyn Fn(&Change) -> String| match change {
        Ok(change) => {
            log::info!("memory: {} ({} in the log)", if change.what == "name" { "the buddy's name kept".to_string() } else { format!("{} a note", change.what) }, change.id);
            done(said(&change), Some(if change.what == "name" { "learnt your name".into() } else { format!("{} a note: {}", change.what, change.note) }))
        }
        Err(why) => done(why, None),
    };
    Some(match call.name.as_str() {
        "memory_list" => {
            let notes: Vec<Value> = memory.list().into_iter().map(|n| json!({"name": n.name, "about": n.about})).collect();
            done(json!({"notes": notes}).to_string(), None)
        }
        "memory_read" => match memory.read(&get("name")) {
            Some(text) => done(text, None),
            None => done(format!("There is no note \"{}\". memory_list has their names.", get("name")), None),
        },
        "memory_write" => kept(memory.write(&get("name"), &get("about"), &get("text")), &|c| match c.what.as_str() {
            "forgot" => format!("Note \"{}\" is forgotten.", c.note),
            _ => format!("Kept as note \"{}\".", c.note),
        }),
        "memory_edit" => kept(memory.edit(&get("name"), &get("old"), &get("new")), &|c| format!("Note \"{}\" is changed.", c.note)),
        _ => kept(memory.call_buddy(&get("name")), &|c| match &c.after {
            Some(name) => format!("Kept: you call them {name} from now on."),
            None => "Kept: you know no name for them now.".into(),
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(name: &str) -> Memory {
        let dir = std::env::current_exe().unwrap().with_extension(format!("memory-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Memory::at(&dir)
    }

    #[test]
    fn a_note_is_kept_listed_read_changed_and_forgotten() {
        let m = memory("notes");
        assert!(m.list().is_empty() && m.note().is_empty());
        m.write("Tea", "how they take their tea", "Jasmine, no sugar.").unwrap();
        assert_eq!(m.list(), [Note { name: "tea".into(), about: "how they take their tea".into(), size: 19 }]);
        assert_eq!(m.read("tea").as_deref(), Some("Jasmine, no sugar.\n"));
        // The same again is no change; a name that is no name is refused.
        assert!(m.write("tea", "", "Jasmine, no sugar.").is_err());
        assert!(m.write("  ", "", "x").is_err() && m.write("index", "", "x").is_err());
        // A part changed, and a line added; what it is about stays.
        m.edit("tea", "no sugar", "one sugar").unwrap();
        m.edit("tea", "", "Never after four.").unwrap();
        assert_eq!(m.read("tea").as_deref(), Some("Jasmine, one sugar.\nNever after four.\n"));
        assert_eq!(m.list()[0].about, "how they take their tea");
        assert!(m.edit("tea", "green", "black").unwrap_err().contains("memory_read"));
        assert!(m.edit("coffee", "", "x").is_err());
        // With a turn: the note whole, while it is little.
        assert_eq!(m.note(), "[Your memory: the notes you keep, from earlier conversations too.\n- tea (how they take their tea): Jasmine, one sugar.\n  Never after four.]");
        // Forgotten: gone from the folder and the list.
        m.write("tea", "", "").unwrap();
        assert!(m.list().is_empty() && m.read("tea").is_none());
        assert_eq!(m.log().iter().map(|c| c.what.as_str()).collect::<Vec<_>>(), ["wrote", "changed", "changed", "forgot"]);
    }

    /// **Names that differ are two notes** (2027-01-01): in a sign, or after their first 40 letters.
    #[test]
    fn notes_whose_names_differ_are_two_notes() {
        let m = memory("names");
        // One from before is found by its file's name, and keeps it.
        std::fs::create_dir_all(m.folder()).unwrap();
        let old = "the-long-list-of-everything-to-take-on-t";
        std::fs::write(m.folder().join(format!("{old}.md")), "Boots.\n").unwrap();
        for (name, text) in [("c", "The letter."), ("C++", "Templates."), ("C#", "Properties.")] {
            m.write(name, "", text).unwrap();
        }
        let long = "the long list of everything to take on the journey to";
        m.write(&format!("{long} Kyoto"), "", "A coat.").unwrap();
        m.write(&format!("{long} Hanoi"), "", "A hat.").unwrap();
        let says = |name: &str| m.read(name).unwrap_or_default().trim().to_string();
        assert_eq!([says("c"), says("c++"), says("c#"), says(old)], ["The letter.", "Templates.", "Properties.", "Boots."]);
        assert_eq!([says(&format!("{long} kyoto")), says(&format!("{long} hanoi"))], ["A coat.", "A hat."]);
        // Each is listed, and found again by the name it is listed by.
        let listed = m.list();
        assert_eq!(listed.len(), 6, "{listed:?}");
        for note in &listed {
            assert_eq!(slug(&note.name).as_deref(), Some(note.name.as_str()));
            assert!(note.name.chars().count() <= LONGEST_NAME && m.read(&note.name).is_some(), "{note:?}");
        }
        // Another way to write a name is no other name.
        assert_eq!(slug("Mother's Birthday").as_deref(), Some("mothers-birthday"));
        assert_eq!(slug(" mothers_birthday.md").as_deref(), Some("mothers-birthday"));
        assert_eq!((slug("++"), slug("index")), (None, None));
        let _ = std::fs::remove_dir_all(m.folder());
    }

    #[test]
    fn a_change_is_undone_and_made_again_and_not_over_a_later_one() {
        let m = memory("undo");
        let first = m.write("desk", "where they work", "By the window.").unwrap();
        // Shown to the buddy with how the note begins; said, and logged, by its name alone.
        assert_eq!((first.words(), first.shown()), ("wrote \u{201c}desk\u{201d}".to_string(), "wrote \u{201c}desk\u{201d}: By the window.".to_string()));
        let second = m.edit("desk", "window", "door").unwrap();
        // The first cannot be undone over the second.
        assert!(m.undo(first.id).unwrap_err().contains("later change"));
        assert_eq!(m.undo(second.id).unwrap(), "Undone: changed \u{201c}desk\u{201d}");
        assert_eq!(m.read("desk").as_deref(), Some("By the window.\n"));
        // Undone again is made again.
        assert_eq!(m.undo(second.id).unwrap(), "Done again: changed \u{201c}desk\u{201d}");
        assert_eq!(m.read("desk").as_deref(), Some("By the door.\n"));
        // Both undone, in their order: the note was never there.
        m.undo(second.id).unwrap();
        m.undo(first.id).unwrap();
        assert!(m.list().is_empty());
        // A note forgotten comes back with what it was about.
        m.undo(first.id).unwrap();
        let gone = m.write("desk", "", "").unwrap();
        m.undo(gone.id).unwrap();
        assert_eq!(m.list(), [Note { name: "desk".into(), about: "where they work".into(), size: 15 }]);
        assert!(m.undo(999).is_err());
    }

    #[test]
    fn each_pal_keeps_the_buddys_name_for_itself_and_it_can_be_undone() {
        let (a, b) = (memory("name-a"), memory("name-b"));
        assert_eq!(a.buddy(), None);
        let named = a.call_buddy("  Sam ").unwrap();
        assert_eq!((a.buddy().as_deref(), b.buddy()), (Some("Sam"), None));
        assert_eq!((named.words(), named.shown()), ("calls you Sam".to_string(), "calls you Sam".to_string()));
        assert!(a.call_buddy("Sam").is_err());
        // A note beside it leaves it be.
        a.write("tea", "", "Black.").unwrap();
        assert_eq!(a.buddy().as_deref(), Some("Sam"));
        a.undo(named.id).unwrap();
        assert_eq!(a.buddy(), None);
        assert_eq!(a.list().len(), 1);
    }

    #[test]
    fn many_notes_are_listed_and_only_the_little_ones_shown_with_a_turn() {
        let m = memory("many");
        m.write("short", "a short one", "Likes rain.").unwrap();
        m.write("long", "a long one", &"word ".repeat(400)).unwrap();
        let note = m.note();
        assert!(note.contains("- short (a short one): Likes rain.") && note.contains("- long (a long one): not shown here") && note.contains("memory_read"), "{note}");
        // A file put there by hand is a note too; one whose name is no note's is not.
        std::fs::write(m.folder().join("by-hand.md"), "Written in an editor.\n").unwrap();
        std::fs::write(m.folder().join("Not A Note.md"), "x").unwrap();
        assert_eq!(m.list().iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["short", "long", "by-hand"]);
    }

    #[test]
    fn a_turn_is_given_the_latest_thirty_notes_and_how_many_more() {
        let m = memory("thirty");
        for i in 0..34 {
            m.write(&format!("note-{i}"), "", &format!("Note {i}.")).unwrap();
        }
        // The first one changed since: among the latest.
        m.edit("note-0", "", "Changed.").unwrap();
        let note = m.note();
        let shown: Vec<&str> = note.lines().filter_map(|l| l.strip_prefix("- note-")).collect();
        assert_eq!(shown.len(), 30, "{note}");
        // The four changed longest ago are left out, and said in a number.
        for gone in 1..5 {
            assert!(!note.contains(&format!("- note-{gone}:")), "{gone}: {note}");
        }
        assert!(note.contains("- note-0:") && note.contains("- note-33:"));
        assert!(note.contains("- and 4 more: memory_list names them."), "{note}");
        // A few: all of them, as before.
        let few = memory("few");
        few.write("tea", "", "Black.").unwrap();
        assert!(!few.note().contains("more"));
    }

    #[test]
    fn the_tools_keep_and_read_a_pals_own_notes() {
        let call = |name: &str, arguments: Value| ToolCall { id: "1".into(), name: name.into(), arguments: arguments.to_string() };
        let (m, other) = (memory("tools"), memory("tools-other"));
        assert!(run_in(&m, &call("open_app", json!({"name": "SpatiQuill"}))).is_none());
        let kept = run_in(&m, &call("memory_write", json!({"about": "their tea", "name": "tea", "text": "Jasmine."}))).unwrap();
        // What it did is said by the note's name, never by what the note holds.
        assert_eq!((kept.content.as_str(), kept.did.as_deref()), ("Kept as note \"tea\".", Some("wrote a note: tea")));
        assert_eq!(run_in(&m, &call("memory_read", json!({"name": "tea"}))).unwrap().content, "Jasmine.\n");
        assert_eq!(run_in(&m, &call("memory_list", json!({}))).unwrap().content, r#"{"notes":[{"about":"their tea","name":"tea"}]}"#);
        assert!(run_in(&m, &call("memory_read", json!({"name": "coffee"}))).unwrap().content.contains("memory_list"));
        let named = run_in(&m, &call("buddy_name", json!({"name": "Sam"}))).unwrap();
        assert_eq!((named.content.as_str(), named.did.as_deref()), ("Kept: you call them Sam from now on.", Some("learnt your name")));
        assert_eq!(m.buddy().as_deref(), Some("Sam"));
        // Another pal knows none of it.
        assert!(other.list().is_empty() && other.buddy().is_none());
    }

    /// **A call that leaves out what a note says forgets none** (2026-12-27), as with a file
    /// (`crate::files`): only a text said to be empty does.
    #[test]
    fn a_note_is_not_forgotten_by_a_call_that_leaves_out_its_text() {
        let call = |name: &str, arguments: Value| ToolCall { id: "1".into(), name: name.into(), arguments: arguments.to_string() };
        let m = memory("untold");
        m.write("tea", "their tea", "Jasmine.").unwrap();
        for (name, args) in [("memory_write", json!({"name": "tea", "about": "their tea, in the morning"})), ("memory_write", json!({"name": "tea", "text": null})), ("memory_edit", json!({"name": "tea", "old": "Jasmine."}))] {
            let done = run_in(&m, &call(name, args.clone())).unwrap();
            assert!(done.did.is_none(), "{name} {args}: {}", done.content);
        }
        assert_eq!(m.read("tea").as_deref(), Some("Jasmine.\n"));
        assert_eq!(run_in(&m, &call("memory_write", json!({"name": "tea", "text": ""}))).unwrap().content, "Note \"tea\" is forgotten.");
        // The buddy's name likewise.
        m.call_buddy("Sam").unwrap();
        assert!(run_in(&m, &call("buddy_name", json!({}))).unwrap().did.is_none());
        assert_eq!(m.buddy().as_deref(), Some("Sam"));
    }

    /// **What the buddy wrote in the index by hand stays** (2026-12-27): each note kept wrote the
    /// index anew from what it reads there -- a line of theirs, or a list of their own, was gone or
    /// made a name of a note that is none -- and one saved in another encoding was read as empty:
    /// the name they are called, and what every note is about, went with it.
    #[test]
    fn what_the_buddy_wrote_in_the_index_by_hand_stays_when_a_note_is_kept() {
        let m = memory("by-hand");
        m.call_buddy("Sam").unwrap();
        m.write("tea", "how they take their tea", "Jasmine.").unwrap();
        let index = m.folder().join("index.md");
        let written = std::fs::read_to_string(&index).unwrap();
        // Their own words in it, one of them saved as Latin-1.
        let mut bytes = written.replace("buddy: Sam\n", "buddy: Sam\nAsk before you write about work, please.\n- Birthdays: see my calendar!\n").into_bytes();
        bytes.extend(b"Caf\xe9 is with one f.\n");
        std::fs::write(&index, &bytes).unwrap();
        m.write("desk", "where they work", "By the window.").unwrap();
        m.write("desk", "", "").unwrap();
        m.write("desk", "where they work", "By the door.").unwrap();
        assert_eq!(m.buddy().as_deref(), Some("Sam"));
        assert_eq!(m.list().into_iter().map(|n| (n.name, n.about)).collect::<Vec<_>>(), [("tea".to_string(), "how they take their tea".to_string()), ("desk".into(), "where they work".into())]);
        let now = String::from_utf8_lossy(&std::fs::read(&index).unwrap()).to_string();
        for line in ["Ask before you write about work, please.", "- Birthdays: see my calendar!", "- tea: how they take their tea", "- desk: where they work"] {
            assert_eq!(now.lines().filter(|l| *l == line).count(), 1, "{line:?} in {now:?}");
        }
        assert!(now.contains(" is with one f.") && now.starts_with("# Memory\nbuddy: Sam\n") && now.matches("# Memory").count() == 1, "{now:?}");
        // A note of theirs saved so is one: changed, not taken for none and written over.
        std::fs::write(m.folder().join("trip.md"), b"The caf\xe9 by the station.\n").unwrap();
        m.edit("trip", "", "Closed on Mondays.").unwrap();
        assert!(m.read("trip").unwrap().ends_with(" by the station.\nClosed on Mondays.\n"));
    }
}
