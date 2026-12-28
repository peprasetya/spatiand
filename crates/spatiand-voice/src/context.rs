//! What the focused window is about, and Whisper's prompt made from it.
//!
//! A window describes itself (`spatiand_xr_surface_v1.describe`; Mac windows through
//! Accessibility; anything else by its title), and the same description serves dictation --
//! which words to lean towards -- and the assistant, reading a window.

use serde::{Deserialize, Serialize};

/// What the field that has the keyboard takes, as its own program says (a text input's content type).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Field {
    /// Words -- or it is not known, as of most windows, or there is no field.
    #[default]
    Text,
    /// A number: digits said into it are typed as the digits alone.
    Numbers,
    /// A password, a PIN, a code, or whatever else is not to be seen: digits alone too, and nothing
    /// of what is said into it is kept, logged, shown, or sent to the small model.
    Secret,
}

/// A window's account of itself, as JSON on the wire.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Description {
    /// `terminal`, `web`, `files`, `video`, `viewer`, `chat`, `text`; empty when not known.
    pub kind: String,
    /// The application, by its name.
    pub app: String,
    pub title: String,
    /// What it shows, as text: a terminal's screen, a page's words, a field being typed in.
    pub text: String,
    /// Names, commands and words likely to be said: file names, a page's headings.
    pub vocabulary: Vec<String>,
    /// A terminal's or a file manager's folder.
    pub directory: String,
    /// A terminal's last commands, the last one last.
    pub commands: Vec<String>,
    /// The titles of the other windows in the room: what else the buddy has in front of them.
    /// The room's own knowledge, not part of what a window says of itself.
    #[serde(skip)]
    pub around: Vec<String>,
    /// What is typed into there. The room's own knowledge too.
    #[serde(skip)]
    pub field: Field,
}

impl Description {
    /// Just a title and an application: all that is known of most windows.
    pub fn titled(app: &str, title: &str) -> Description {
        Description { app: app.to_string(), title: title.to_string(), ..Default::default() }
    }

    pub fn is_terminal(&self) -> bool {
        self.kind == "terminal"
    }

    /// A window's account of itself, as it writes it (`spatiand_xr_surface_v1.describe`).
    pub fn from_json(json: &str) -> Option<Description> {
        serde_json::from_str(json).ok()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Whisper reads about the last 150 words of its prompt; this keeps a little under that.
const PROMPT_CHARS: usize = 800;
/// Whisper reads the last 224 tokens of its prompt (hemera's whisper.cpp: about 220). Counted
/// here by a guess ([`tokens`]) that errs on the long side, so a little under.
pub const PROMPT_TOKENS: usize = 200;
/// The share of them the names get: a few dozen, the best fit of the glossary
/// (`glossary::Glossary::choose`).
pub const NAMES_TOKENS: usize = 70;
/// And the buddy's last phrases, which keep the end.
const RECENT_TOKENS: usize = 80;

/// About how many of Whisper's tokens `text` is. A word that is a word is one or two; a coined
/// name is cut into pieces of two or three letters, and so is a path; each mark is one.
pub fn tokens(text: &str) -> usize {
    let mut count = 0;
    for piece in text.split_whitespace() {
        for (i, word) in piece.split(|c: char| !c.is_alphanumeric()).enumerate() {
            // The mark between two words of one piece.
            count += (i > 0) as usize;
            let letters = word.chars().count();
            if letters == 0 {
                continue;
            }
            count += if crate::ordinary::is_ordinary(word) { 1 + letters / 9 } else { letters.div_ceil(3) };
        }
    }
    count
}

/// The names for a prompt, as many of the ranked `names` as fit their share ([`NAMES_TOKENS`]),
/// with commas between them: the best fit last, nearest what Whisper leans on. No full stop.
pub fn names_sentence(names: &[String]) -> String {
    let mut said: Vec<&str> = Vec::new();
    let mut spent = 0;
    for name in names {
        if said.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            continue;
        }
        spent += tokens(name) + 1;
        if spent > NAMES_TOKENS || said.len() == 40 {
            break;
        }
        said.push(name);
    }
    said.reverse();
    said.join(", ")
}

/// Whisper's prompt for a phrase said into `focus`: what it is about, then the names that may
/// be said, then the buddy's own last phrases -- **last**, because Whisper leans hardest on
/// the end, and the buddy's own way of mixing Indonesian and English is the steer that matters
/// on every phrase. Before there are any, `primer`: a sentence in the way they speak.
///
/// `names` come ranked, the best fit first (`glossary::Glossary::choose`: the focus's own
/// vocabulary, the glossary's terms that fit it, the hand-kept list), and only as many as fit
/// their share go in ([`NAMES_TOKENS`]): the prompt is short, and a name that does not fit
/// what is in front of the buddy would only push out one that does.
///
/// **Written as sentences.** Whisper copies the prompt's style as well as its words: given a
/// bare list of capitalised names it wrote back "terus coba Scroll pakai Left Path", with no
/// full stop anywhere.
pub fn whisper_prompt(focus: &Description, names: &[String], recent: &[String], primer: &str) -> String {
    // From the end, which is kept whatever else is: the buddy's phrases, the newest of them.
    let mut last = String::new();
    if !recent.is_empty() {
        let mut kept: Vec<String> = Vec::new();
        let mut spent = 0;
        for phrase in recent.iter().rev().take(4) {
            let phrase = crate::phrases::without_sounds(phrase);
            spent += tokens(&phrase);
            if spent > RECENT_TOKENS && !kept.is_empty() {
                break;
            }
            kept.insert(0, phrase);
        }
        last = kept.join(" ");
    } else if !primer.is_empty() {
        last = primer.to_string();
    }
    let names = names_sentence(names);
    // What is left is the window's: its title and folder, and as much of what it shows as fits.
    let mut left = PROMPT_TOKENS.saturating_sub(tokens(&last) + tokens(&names) + 4);
    let mut parts: Vec<String> = Vec::new();
    for part in [&focus.title, &focus.directory] {
        if !part.is_empty() && tokens(part) < left {
            left -= tokens(part) + 1;
            parts.push(part.clone());
        }
    }
    if !focus.commands.is_empty() {
        let mut commands: Vec<&str> = Vec::new();
        for command in focus.commands.iter().rev().take(6) {
            if tokens(command) + 1 > left {
                break;
            }
            left -= tokens(command) + 1;
            commands.insert(0, command);
        }
        parts.push(commands.join("; "));
    } else if !focus.text.is_empty() {
        // Without the sounds Whisper once wrote there: it would read them back (`without_sounds`).
        let shown = crate::phrases::without_sounds(&focus.text);
        let mut words = 50;
        while words > 0 && tokens(&tail_words(&shown, words)) > left {
            words -= 5;
        }
        parts.push(tail_words(&shown, words));
    }
    parts.push(names);
    parts.push(last);
    let prompt = parts
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(|p| if p.ends_with(['.', '!', '?']) { p.to_string() } else { format!("{p}.") })
        .collect::<Vec<_>>()
        .join(" ");
    // Over the length, the start goes: the end is what Whisper reads.
    let chars: Vec<char> = prompt.chars().collect();
    if chars.len() > PROMPT_CHARS {
        chars[chars.len() - PROMPT_CHARS..].iter().collect()
    } else {
        prompt
    }
}

/// The commands typed at the prompts in a terminal's text, in order: what follows a prompt's mark
/// (`%` for zsh, `$` for bash, `#` for root, `❯` and `>` for the fancier ones) on a line where
/// what comes before it is short enough to be a prompt. For a terminal that says only its text
/// (a Mac's, through Accessibility).
pub fn prompt_commands(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            for mark in [" % ", "$ ", "# ", "\u{276F} ", "> "] {
                if let Some(at) = line.find(mark) {
                    let before = &line[..at];
                    if before.trim().is_empty() || before.chars().count() > 80 || before.split_whitespace().count() > 6 {
                        continue;
                    }
                    let command = line[at + mark.len()..].trim();
                    return (!command.is_empty()).then(|| command.to_string());
                }
            }
            None
        })
        .collect()
}

/// The last `n` words of `text`.
pub fn tail_words(text: &str, n: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words[words.len().saturating_sub(n)..].join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buddys_own_phrases_come_last() {
        let focus = Description {
            kind: "terminal".into(),
            title: "~/Documents/Linux/Spatiand".into(),
            commands: vec!["git status".into(), "cargo build --release".into()],
            vocabulary: vec!["Cargo.toml".into(), "crates".into()],
            ..Default::default()
        };
        let names = crate::glossary::Glossary::default().choose(&["Spatiand".into(), "crates".into()], &focus, &[], None).names;
        let p = whisper_prompt(&focus, &names, &["Oke, aku push dulu ya.".into()], "Primer.");
        assert!(p.ends_with("Oke, aku push dulu ya."), "{p}");
        assert!(p.contains("git status; cargo build --release"));
        assert_eq!(p.matches("crates").count(), 1, "{p}");
    }

    #[test]
    fn a_long_prompt_loses_its_start() {
        let focus = Description { text: "kata ".repeat(400), ..Default::default() };
        let p = whisper_prompt(&focus, &[], &["the end".into()], "");
        assert!(p.chars().count() <= PROMPT_CHARS);
        assert!(p.ends_with("the end."));
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn only_the_names_that_fit_best_go_in_and_the_buddys_phrases_keep_the_end() {
        // A glossary's worth of names, the best fit first.
        let names: Vec<String> = (0..300).map(|i| format!("Zorbi{}quill", ["a", "e", "i", "o", "u"][i % 5].repeat(1 + i / 5 % 3) + &i.to_string())).collect();
        let focus = Description { title: "~/zorbi".into(), text: "kata ".repeat(400), ..Default::default() };
        let recent: Vec<String> = (0..4).map(|i| format!("Ini kalimat nomor {i} yang tadi aku bilang, panjangnya sedang saja.")).collect();
        let p = whisper_prompt(&focus, &names, &recent, "");
        assert!(tokens(&p) <= PROMPT_TOKENS + 8, "{} tokens: {p}", tokens(&p));
        assert!(p.chars().count() <= PROMPT_CHARS);
        assert!(p.ends_with(&recent[3]), "{p}");
        // The first names are in, in a sentence, the best nearest the end; the 300th is not.
        assert!(p.contains(&format!("{}, {}.", names[1], names[0])), "{p}");
        assert!(!p.contains(&names[299]));
        let said = names.iter().filter(|n| p.contains(n.as_str())).count();
        assert!((6..=40).contains(&said), "{said} names: {p}");
        // The names' share is theirs whatever the window shows.
        assert!(tokens(&names[..said].join(", ")) <= NAMES_TOKENS + 8);
    }

    #[test]
    fn a_coined_name_counts_for_more_tokens_than_a_word() {
        assert!(tokens("window") <= 2 && tokens("SpatiQuill") >= 3 && tokens("~/Documents/Linux/Spatiand") >= 7);
        assert_eq!(tokens(""), 0);
    }
}

#[cfg(test)]
mod prompt_tests {
    use super::prompt_commands;

    #[test]
    fn a_terminals_commands_are_read_off_its_prompts() {
        let text = "Last login: Wed\npaulus@darkPhoenix ~ % cd Documents\npaulus@darkPhoenix Documents % ls\nLinux  notes.txt\n> quoted\npaulus@darkPhoenix Documents % ";
        assert_eq!(prompt_commands(text), vec!["cd Documents".to_string(), "ls".to_string()]);
    }
}

#[cfg(test)]
mod primer_tests {
    use super::*;

    #[test]
    fn with_nothing_said_yet_the_primer_ends_it() {
        let p = whisper_prompt(&Description::titled("Notes", "Notes"), &["Spatiand".into()], &[], "Oke, aku cek dulu ya.");
        assert_eq!(p, "Notes. Spatiand. Oke, aku cek dulu ya.");
    }
}
