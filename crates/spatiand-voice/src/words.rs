//! Names Whisper cannot spell, put right afterwards.
//!
//! Context in the prompt fixes a word Whisper knows ("left pad" over "left path"), but not one it
//! has never seen: "Spatiand" comes back as "sepatian" whatever the prompt says, because nothing
//! it learnt from is spelled that way. So the words that matter here -- the focused window's
//! names, and the wearer's own list -- are matched against what came back, and a near miss is
//! replaced.
//!
//! **Near in sound and in spelling, both.** The spelling alone would turn "spatial" into
//! "Spatiand" (two letters apart); the sound alone would match far too much. A word's sound
//! here is its skeleton -- the first letter and the consonants after it, with letters that sound
//! alike made one -- and a replacement needs the skeletons within one change of each other and
//! the spellings within a quarter of the word. Several words heard as one name ("spati quill")
//! are tried together.

/// A mishearing the glossary has learnt (`glossary.rs`): what Whisper wrote, lower case with one
/// space between its words, and the word that was meant.
#[derive(Clone, Debug, PartialEq)]
pub struct Lesson {
    pub heard: String,
    pub word: String,
    /// Whether the word fits what is in front of the wearer now: only then may a mishearing
    /// that is itself a word ("passion") be taken for it.
    pub fits: bool,
}

/// What a phrase is put right against.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lists {
    /// The names that fit the focus, and the wearer's own list: matched as nearly as ever.
    pub near: Vec<String>,
    /// The rest of the glossary: a name from elsewhere is taken only for what is all but it, so
    /// that a glossary of a thousand names puts no more words wrong than one of ten.
    pub far: Vec<String>,
    pub lessons: Vec<Lesson>,
}

/// A phrase put right.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fixed {
    pub text: String,
    /// What was replaced by what, as written.
    pub changed: Vec<(String, String)>,
    /// Words Whisper barely believed that are still there and are no words: for the small
    /// model to look at with the glossary.
    pub unsure: Vec<String>,
}

/// Whisper's own belief in a word, under which a learnt mishearing that is a real word may be
/// replaced, where the word meant fits. Measured with `tests/terms_rig.rs`: see
/// `docs/ai-integrations.md`.
pub const UNSURE: f32 = 0.7;
/// Under this, a word that is no word is shown to the small model.
pub const BARELY: f32 = 0.5;

/// `text` with the near misses of `vocabulary` replaced by it.
pub fn correct(text: &str, vocabulary: &[String]) -> String {
    put_right(text, &[], &Lists { near: vocabulary.to_vec(), ..Default::default() }).text
}

struct Known<'a> {
    form: String,
    sound: String,
    original: &'a str,
    near: bool,
}

/// `text` put right against `lists`. `sure` is Whisper's belief in each of its words, in order
/// (`Hemera::transcribe_words`); without it nothing that needs it is done.
///
/// Three things, in this order at each word:
/// 1. **A learnt mishearing.** One that is no word and sounds like its name ("spacipel") is
///    replaced wherever it is written. One that is a word, or words ("passion", "spatial and"),
///    or is far from the name it was taught for, only where the name fits what is in front of
///    the wearer *and* Whisper itself was unsure of it ([`UNSURE`]): said as itself, clearly,
///    it stays.
/// 2. **A near miss**, in sound and in spelling both, of a name -- never of a word that is a
///    word ("spatial", "Linus"): nearly as before for the names that fit, all but exact for
///    the rest.
/// 3. What is left that Whisper barely believed and is no word is handed back (`unsure`).
pub fn put_right(text: &str, sure: &[(String, f32)], lists: &Lists) -> Fixed {
    let mut known: Vec<Known> = Vec::new();
    for (list, near) in [(&lists.near, true), (&lists.far, false)] {
        for w in list.iter().map(|w| w.trim()) {
            let form = plain(w);
            if form.chars().count() >= 5 && !known.iter().any(|k| k.form == form) {
                known.push(Known { sound: skeleton(&form), form, original: w, near });
            }
        }
    }
    let spans = split(text);
    let words: Vec<usize> = spans.iter().enumerate().filter(|(_, s)| s.word).map(|(i, _)| i).collect();
    let believed = beliefs(&words.iter().map(|&i| plain(&spans[i].text)).collect::<Vec<_>>(), sure);
    let mut replace: Vec<(usize, usize, String)> = Vec::new();
    let mut unsure: Vec<String> = Vec::new();
    let mut w = 0;
    while w < words.len() {
        // Only words with nothing but spaces between them make one name.
        let together = |n: usize| !spans[words[w]..=words[w + n - 1]].iter().any(|s| !s.word && s.text.trim() != "");
        let most = (1..=3.min(words.len() - w)).take_while(|&n| together(n)).last().unwrap_or(1);
        // 1. A learnt mishearing, the longest first.
        let mut taught = None;
        'lessons: for n in (1..=most).rev() {
            let parts: Vec<String> = (w..w + n).map(|k| plain(&spans[words[k]].text)).collect();
            let heard = parts.join(" ");
            for lesson in lists.lessons.iter().filter(|l| l.heard == heard) {
                let joined = parts.concat();
                let form = plain(&lesson.word);
                // A name of the wearer's own is never a mishearing of another.
                if joined == form || known.iter().any(|k| k.form == joined) {
                    continue;
                }
                let a_word = parts.iter().all(|p| crate::ordinary::is_ordinary(p));
                let sounds_it = closeness(&joined, &form, &skeleton(&form), None, true).is_some();
                let doubted = (w..w + n).all(|k| believed[k].is_some_and(|p| p < UNSURE));
                if (!a_word && sounds_it) || (lesson.fits && doubted) {
                    taught = Some((n, lesson.word.clone()));
                    break 'lessons;
                }
            }
        }
        if let Some((n, name)) = taught {
            replace.push((words[w], words[w + n - 1], name));
            w += n;
            continue;
        }
        // 2. A near miss of a name.
        let mut best: Option<(usize, f32, String)> = None;
        for n in 1..=most {
            let parts: Vec<String> = (w..w + n).map(|k| plain(&spans[words[k]].text)).collect();
            let heard = parts.concat();
            // A word that is a word is itself, however near a name it is spelled.
            let a_word = parts.iter().all(|p| crate::ordinary::is_ordinary(p));
            for k in &known {
                if a_word && heard != k.form {
                    continue;
                }
                if let Some(score) = closeness(&heard, &k.form, &k.sound, (n > 1).then_some(parts[0].as_str()), k.near) {
                    if best.as_ref().map_or(true, |b| score < b.1) {
                        best = Some((n, score, k.original.to_string()));
                    }
                }
            }
        }
        match best {
            Some((n, _, name)) => {
                replace.push((words[w], words[w + n - 1], name));
                w += n;
            }
            None => {
                // 3. Barely believed, and no word: for the small model.
                let word = &spans[words[w]].text;
                if believed[w].is_some_and(|p| p < BARELY) && word.chars().count() >= 4 && !crate::ordinary::is_ordinary(word) && !unsure.contains(word) {
                    unsure.push(word.clone());
                }
                w += 1;
            }
        }
    }
    let mut out = String::new();
    let mut changed = Vec::new();
    let mut i = 0;
    while i < spans.len() {
        if let Some((_, last, name)) = replace.iter().find(|(first, _, _)| *first == i) {
            let was: String = spans[i..=*last].iter().map(|s| s.text.as_str()).collect();
            if &was != name {
                changed.push((was, name.clone()));
            }
            out.push_str(name);
            i = last + 1;
        } else {
            out.push_str(&spans[i].text);
            i += 1;
        }
    }
    Fixed { text: out, changed, unsure }
}

/// `text` with each whole word `from` made `to`: the small model's reading of an unsure word.
pub fn replace_word(text: &str, from: &str, to: &str) -> String {
    split(text).iter().map(|s| if s.word && s.text == from { to } else { s.text.as_str() }).collect()
}

/// The names of `names` that `text` has, as they are spelled in `names`.
pub fn names_in(text: &str, names: &[String]) -> Vec<String> {
    let spans = split(text);
    let words: Vec<String> = spans.iter().filter(|s| s.word).map(|s| plain(&s.text)).collect();
    let mut found = Vec::new();
    for name in names {
        let parts: Vec<String> = split(name).iter().filter(|s| s.word).map(|s| plain(&s.text)).collect();
        let has = !parts.is_empty() && (words.windows(parts.len()).any(|run| run == parts.as_slice()) || (parts.len() > 1 && words.contains(&parts.concat())));
        if has && !found.contains(name) {
            found.push(name.clone());
        }
    }
    found
}

/// Whisper's belief in each of `words` (plain), from its own words and theirs: matched in
/// order, since what is written has been tidied since Whisper wrote it.
fn beliefs(words: &[String], sure: &[(String, f32)]) -> Vec<Option<f32>> {
    let theirs: Vec<(String, f32)> = sure.iter().flat_map(|(w, p)| split(w).into_iter().filter(|s| s.word).map(|s| (plain(&s.text), *p)).collect::<Vec<_>>()).collect();
    let mut at = 0;
    words
        .iter()
        .map(|w| {
            let found = theirs[at.min(theirs.len())..].iter().take(8).position(|(t, _)| t == w)?;
            at += found + 1;
            Some(theirs[at - 1].1)
        })
        .collect()
}

/// How far `heard` is from a known word (0 the same), if near enough to be it. `first`: the
/// first of the words `heard` was written as, if it was written as several. `near`: a name
/// that fits the focus; else all but the name itself.
fn closeness(heard: &str, form: &str, sound: &str, first: Option<&str>, near: bool) -> Option<f32> {
    if heard == form {
        return Some(0.0);
    }
    // Words run together are a name only when they spell it, near enough to the letter: else
    // "sepatian di" is closer to "Spatiand" than "sepatian" is, and takes the "di" with it.
    // Two letters out where the first word is the name's own beginning and no word itself:
    // "Spati Loop" for SpatiLoupe, "Spati ki" for SpatiKey (the rig's voices, 2026-12-16).
    if let Some(first) = first {
        let edits = distance(heard, form);
        let its_beginning = first.chars().count() >= 4 && form.starts_with(first) && !crate::ordinary::is_ordinary(first);
        return (near && (edits <= 1 || edits == 2 && its_beginning)).then_some(0.05);
    }
    let length = heard.chars().count().max(form.chars().count());
    if heard.chars().count() < 4 {
        return None;
    }
    let edits = distance(heard, form);
    let spelled = edits as f32 / length as f32;
    let sounds = distance(&skeleton(heard), sound);
    if heard.chars().next() != form.chars().next() {
        return None;
    }
    if near {
        (spelled <= 0.25 && sounds <= 1).then_some(spelled)
    } else {
        (edits == 1 && length >= 7 && sounds == 0).then_some(spelled)
    }
}

/// Lower case, letters and digits only.
pub(crate) fn plain(w: &str) -> String {
    w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The first letter, then the consonants, with letters that sound alike made one and doubles one.
fn skeleton(w: &str) -> String {
    let mut out = String::new();
    for (i, c) in w.chars().enumerate() {
        let c = match c {
            'c' | 'q' => 'k',
            'v' => 'f',
            'z' => 's',
            other => other,
        };
        if i > 0 && "aeiouy".contains(c) {
            continue;
        }
        if out.ends_with(c) {
            continue;
        }
        out.push(c);
    }
    out
}

/// Edits from one to the other (Levenshtein), over characters.
pub(crate) fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut diagonal = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let above = row[j];
            row[j] = (diagonal + (a[i - 1] != b[j - 1]) as usize).min(row[j - 1] + 1).min(above + 1);
            diagonal = above;
        }
    }
    row[b.len()]
}

pub(crate) struct Span {
    pub(crate) text: String,
    pub(crate) word: bool,
}

/// Words and what is between them, in order, so that joining them gives the text back.
pub(crate) fn split(text: &str) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for c in text.chars() {
        let word = c.is_alphanumeric();
        match spans.last_mut() {
            Some(s) if s.word == word => s.text.push(c),
            _ => spans.push(Span { text: c.to_string(), word }),
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn a_coined_name_is_put_right() {
        let names = v(&["Spatiand", "SpatiQuill", "Steam Deck"]);
        assert_eq!(correct("Restart sepatian di deck, terus coba scroll.", &names), "Restart Spatiand di deck, terus coba scroll.");
        assert_eq!(correct("buka spati quill dulu", &names), "buka SpatiQuill dulu");
        assert_eq!(correct("buka spatiquill", &names), "buka SpatiQuill");
        let names = v(&["SpatiLoupe", "SpatiKey", "SpatiShelf"]);
        assert_eq!(correct("open it in Spati Loop, Spati ki too", &names), "open it in SpatiLoupe, SpatiKey too");
        assert_eq!(correct("a spatial shelf and a special key", &names), "a spatial shelf and a special key");
    }

    #[test]
    fn real_words_near_a_name_stay() {
        let names = v(&["Spatiand", "SpatiShelf"]);
        assert_eq!(correct("spatial audio di sepatu", &names), "spatial audio di sepatu");
        assert_eq!(correct("the shelf is full", &names), "the shelf is full");
    }

    #[test]
    fn a_word_that_is_a_word_is_never_a_near_miss() {
        let names = v(&["Linux", "Spatiand", "SpatiReel", "hemera", "Wayland"]);
        for said in ["Linus wrote it", "spatial and temporal", "the reel is spinning", "my passion is music", "the camera is way back"] {
            assert_eq!(correct(said, &names), said);
        }
        // Its capitals are still put right.
        assert_eq!(correct("install linux on it", &names), "install Linux on it");
    }

    fn lesson(heard: &str, word: &str, fits: bool) -> Lesson {
        Lesson { heard: heard.into(), word: word.into(), fits }
    }

    fn sure(words: &[(&str, f32)]) -> Vec<(String, f32)> {
        words.iter().map(|(w, p)| (w.to_string(), *p)).collect()
    }

    #[test]
    fn a_learnt_mishearing_that_is_no_word_is_replaced_anywhere() {
        let lists = Lists { near: v(&["SpatiPal"]), lessons: vec![lesson("spacipel", "SpatiPal", false), lesson("basipel", "SpatiPal", false)], ..Default::default() };
        assert_eq!(put_right("Open Spacipel now.", &[], &lists).text, "Open SpatiPal now.");
        // Far from the name in sound, it is held to the rule for words: not here, unbelieved.
        assert_eq!(put_right("Open basipel now.", &[], &lists).text, "Open basipel now.");
    }

    #[test]
    fn a_mishearing_that_is_a_word_needs_the_name_to_fit_and_whisper_to_doubt_it() {
        let heard = "I restarted Passion on the deck.";
        let doubted = sure(&[(" I", 0.98), (" restarted", 0.95), (" Passion", 0.41), (" on", 0.97), (" the", 0.99), (" deck.", 0.9)]);
        let believed = sure(&[(" I", 0.98), (" restarted", 0.95), (" Passion", 0.93), (" on", 0.97), (" the", 0.99), (" deck.", 0.9)]);
        let fits = Lists { lessons: vec![lesson("passion", "Spatiand", true)], ..Default::default() };
        let elsewhere = Lists { lessons: vec![lesson("passion", "Spatiand", false)], ..Default::default() };
        assert_eq!(put_right(heard, &doubted, &fits).text, "I restarted Spatiand on the deck.");
        assert_eq!(put_right(heard, &believed, &fits).text, heard);
        assert_eq!(put_right(heard, &doubted, &elsewhere).text, heard);
        // Told nothing of its words, nothing is assumed of them.
        assert_eq!(put_right(heard, &[], &fits).text, heard);
        // Two words heard for one name, both doubted.
        let two = Lists { lessons: vec![lesson("spatial and", "Spatiand", true)], ..Default::default() };
        let said = sure(&[(" spatial", 0.5), (" and", 0.6), (" is", 0.9), (" up", 0.9)]);
        assert_eq!(put_right("spatial and is up", &said, &two).text, "Spatiand is up");
        let said = sure(&[(" spatial", 0.9), (" and", 0.95), (" temporal", 0.9)]);
        assert_eq!(put_right("spatial and temporal", &said, &two).text, "spatial and temporal");
    }

    #[test]
    fn a_name_from_elsewhere_is_taken_only_for_what_is_all_but_it() {
        let lists = Lists { near: v(&["Spatiand"]), far: v(&["SpatiLoupe", "deepmagpie", "Blender"]), ..Default::default() };
        // One letter out and the same sound: it is the name. Further: it is not, though it
        // would have been for a name that fits.
        assert_eq!(put_right("open spatilupe", &[], &lists).text, "open SpatiLoupe");
        assert_eq!(put_right("ssh deepmagpy", &[], &lists).text, "ssh deepmagpy");
        assert_eq!(put_right("the blended one", &[], &lists).text, "the blended one");
        let near = Lists { near: v(&["deepmagpie"]), ..Default::default() };
        assert_eq!(put_right("ssh deepmagpy", &[], &near).text, "ssh deepmagpie");
        assert_eq!(put_right("restart spatian", &[], &lists).text, "restart Spatiand");
    }

    #[test]
    fn what_whisper_barely_believed_and_is_no_word_is_handed_back() {
        let said = sure(&[(" open", 0.9), (" Spazzimesh", 0.3), (" window", 0.2)]);
        let fixed = put_right("open Spazzimesh window", &said, &Lists { near: v(&["Spatiand"]), ..Default::default() });
        assert_eq!(fixed.unsure, vec!["Spazzimesh".to_string()]);
        assert_eq!(replace_word(&fixed.text, "Spazzimesh", "SpatiMesh"), "open SpatiMesh window");
    }

    #[test]
    fn the_names_in_a_phrase_are_found_as_they_are_spelled() {
        let names = v(&["Spatiand", "Steam Deck", "hemera"]);
        assert_eq!(names_in("restart Spatiand on the steam deck", &names), v(&["Spatiand", "Steam Deck"]));
    }

    #[test]
    fn short_words_are_never_names() {
        assert_eq!(correct("git add dan push", &v(&["dang"])), "git add dan push");
    }
}
