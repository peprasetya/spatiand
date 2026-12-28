//! Dictation: the microphone in, text to type out.
//!
//! Two threads. One cuts the microphone into phrases as it comes (`phrases.rs`), the other
//! sends each phrase to hemera and puts right what comes back, in order -- so a phrase is being
//! listened to while the one before is being written, and a slow answer never makes the cutting
//! fall behind the microphone.
//!
//! What comes back: the buddy's names put right (`words.rs`), and for a terminal the spoken
//! symbols (`spoken.rs`) and then the small model with the terminal's context, which makes the
//! decisions rules cannot ("cd slash etc" or "etc slash httpd"). A terminal's text is marked for
//! review: shown before it is typed, and never followed by Enter, because a misheard `rm` is
//! costly.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::context::{tail_words, whisper_prompt, Description, Field};
use crate::hemera::{Hemera, Message};
use crate::phrases::{is_hallucination, without_sounds, Cut, Phrases};
use crate::settings::VoiceSettings;
use crate::glossary::Terms;
use crate::{spoken, RATE};

/// What dictation has to say.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The microphone's loudness (0..1) and whether a phrase is being heard: for a meter.
    Level { meter: f32, hearing: bool },
    /// A phrase was heard and hemera is writing it.
    Writing,
    /// Text to type. `review`: show it first and let the buddy type it (a terminal's). `place`:
    /// where the focus was as it was said, which is where it is meant for -- it is written a second
    /// or two later, and the focus may be elsewhere by then. `field`: what it was said into.
    Text { text: String, review: bool, place: Place, field: Field },
    /// The whole of a phrase was words Whisper writes for a noise ([`is_hallucination`]: "Thank
    /// you."), which are not typed by themselves; `text` is what to type if they were said.
    Noise { text: String, place: Place },
    /// The phrase being written was no words after all -- a cough, a noise.
    Nothing,
    /// Something went wrong with one phrase; dictation carries on.
    Trouble(String),
    /// Stopped, and everything heard has been written.
    Done,
}

/// Where the focus is, by whatever tells one such place from another for whoever listens (the
/// room's window, the desktop's).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place(u64);

impl Place {
    pub fn of(what: &impl std::hash::Hash) -> Place {
        use std::hash::Hasher;
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        what.hash(&mut hash);
        Place(hash.finish())
    }
}

/// What a phrase is said into: what is there, and where that is.
type Into = (Description, Place);

enum Input {
    Samples(Vec<i16>),
    Stop,
}

/// One dictation, from the mic key pressed to pressed again.
pub struct Dictation {
    input: Sender<Input>,
    events: Receiver<Event>,
    focus: Arc<Mutex<Into>>,
    recent: Arc<Mutex<Vec<String>>>,
}

/// Where the microphone's samples go: cheap to clone, for the audio thread.
#[derive(Clone)]
pub struct Feeder(Sender<Input>);

impl Feeder {
    /// 16-bit mono at [`RATE`].
    pub fn feed(&self, samples: &[i16]) {
        let _ = self.0.send(Input::Samples(samples.to_vec()));
    }
}

/// How many of the buddy's own phrases steer the next.
const RECENT_KEPT: usize = 8;
/// A terminal's phrase waits this long for the small model before the rules' guess is used.
const CLEANUP_WAIT: Duration = Duration::from_secs(4);
/// As long, with the clean-up set to think (`spatiand_ai::Models::cleanup_effort`).
const CLEANUP_THINKING_WAIT: Duration = Duration::from_secs(30);

impl Dictation {
    /// Start listening for phrases said into `focus`, which is at `place`. `recent` is the buddy's
    /// last phrases from before, which steer how a mixed sentence is written.
    pub fn start(settings: VoiceSettings, focus: Description, place: Place, recent: Vec<String>) -> Dictation {
        let (input, samples) = mpsc::channel::<Input>();
        let (phrases_out, phrases_in) = mpsc::channel::<Option<(Vec<i16>, Into)>>();
        let (events_out, events) = mpsc::channel::<Event>();
        let focus = Arc::new(Mutex::new((focus, place)));
        let recent = Arc::new(Mutex::new(recent));

        let (level_events, cutter_focus) = (events_out.clone(), focus.clone());
        let pause = settings.pause_ms;
        std::thread::Builder::new()
            .name("dictation-cut".into())
            .spawn(move || {
                let mut cutter = Phrases::new(RATE, pause);
                let mut told = Instant::now();
                // **A phrase is for what had the focus as it was begun.** It ends only a pause after
                // its last word, and is written a second or two later still: a window chosen
                // meanwhile was given it, and a command said to a terminal was typed, unseen, into
                // the chat gone to (2026-12-28).
                let mut into = Into::default();
                while let Ok(input) = samples.recv() {
                    match input {
                        Input::Samples(s) => {
                            for cut in cutter.listen(&s) {
                                match cut {
                                    Cut::Began => into = cutter_focus.lock().unwrap().clone(),
                                    Cut::Phrase(phrase) => {
                                        let _ = level_events.send(Event::Writing);
                                        let _ = phrases_out.send(Some((phrase, into.clone())));
                                    }
                                    Cut::Draft(_) | Cut::Resumed | Cut::Dropped => {}
                                }
                            }
                            if told.elapsed() >= Duration::from_millis(50) {
                                told = Instant::now();
                                let _ = level_events.send(Event::Level { meter: cutter.meter(), hearing: cutter.hearing() });
                            }
                        }
                        Input::Stop => break,
                    }
                }
                if let Some(last) = cutter.flush() {
                    let _ = level_events.send(Event::Writing);
                    let _ = phrases_out.send(Some((last, into)));
                }
                let _ = phrases_out.send(None);
            })
            .expect("a thread for dictation");

        let (writer_focus, writer_recent) = (focus.clone(), recent.clone());
        std::thread::Builder::new()
            .name("dictation-write".into())
            .spawn(move || {
                let mut settings = settings;
                let mut hemera = Hemera::new(&settings.hemera);
                // Nothing to write with: said once, and done at once -- no phrase is asked
                // about, nor a trouble said for each.
                let not_set = |events_out: &Sender<Event>| {
                    let _ = events_out.send(Event::Trouble(crate::hemera::NOT_SET.into()));
                    let _ = events_out.send(Event::Done);
                };
                if !hemera.is_set() {
                    return not_set(&events_out);
                }
                let mut terms = Terms::open(&settings);
                while let Ok(Some((phrase, (said_into, place)))) = phrases_in.recv() {
                    // **To the hemera named now**: its address put right or taken away, here or on
                    // another of the buddy's machines, what was said went on to the old one for
                    // as long as this dictation lasted.
                    let now = settings.again();
                    if now.hemera != settings.hemera {
                        hemera = Hemera::new(&now.hemera);
                    }
                    settings = now;
                    if !hemera.is_set() {
                        return not_set(&events_out);
                    }
                    // As it is there now, if the focus still is: a window says what is in it a
                    // moment after it is asked.
                    let focus = match writer_focus.lock().unwrap().clone() {
                        (now, still) if still == place => now,
                        _ => said_into,
                    };
                    let mine = writer_recent.lock().unwrap().clone();
                    match write(&hemera, &settings, &mut terms, &focus, &mine, &phrase) {
                        Ok(Written::Words { heard, text }) => {
                            // (What was said into a secret field steers nothing after it.)
                            if focus.field != Field::Secret {
                                let mut kept = writer_recent.lock().unwrap();
                                kept.push(heard);
                                let over = kept.len().saturating_sub(RECENT_KEPT);
                                kept.drain(..over);
                            }
                            let _ = events_out.send(Event::Text { text, review: focus.is_terminal(), place, field: focus.field });
                        }
                        Ok(Written::Noise(text)) => {
                            let _ = events_out.send(Event::Noise { text, place });
                        }
                        Ok(Written::Nothing) => {
                            let _ = events_out.send(Event::Nothing);
                        }
                        Err(why) => {
                            let _ = events_out.send(Event::Trouble(why));
                        }
                    }
                }
                let _ = events_out.send(Event::Done);
            })
            .expect("a thread for dictation");

        Dictation { input, events, focus, recent }
    }

    pub fn feeder(&self) -> Feeder {
        Feeder(self.input.clone())
    }

    /// What has focus now, and where: a phrase begun from now on is for it.
    pub fn set_focus(&self, focus: Description, place: Place) {
        *self.focus.lock().unwrap() = (focus, place);
    }

    /// Stop listening. What was being said is still written; [`Event::Done`] follows it.
    pub fn stop(&self) {
        let _ = self.input.send(Input::Stop);
    }

    /// What has happened since last asked.
    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// The buddy's last phrases, to keep for the next dictation.
    pub fn recent(&self) -> Vec<String> {
        self.recent.lock().unwrap().clone()
    }
}

/// What came of one phrase.
#[derive(Clone, Debug, PartialEq)]
pub enum Written {
    /// What was heard (for steering the next), and what to type.
    Words { heard: String, text: String },
    /// All of it is words Whisper writes for a noise ([`is_hallucination`]), as they would be typed.
    Noise(String),
    /// Nothing was said.
    Nothing,
}

/// One phrase written. (Public for `tests/log_keeps_no_words.rs`.)
pub fn write(hemera: &Hemera, settings: &VoiceSettings, terms: &mut Terms, focus: &Description, recent: &[String], phrase: &[i16]) -> Result<Written, String> {
    // The names that fit what has focus: the best of them in the prompt, all of them for
    // putting right what comes back (`glossary.rs`).
    let chosen = terms.choose(settings, focus, recent);
    let prompt = whisper_prompt(focus, &chosen.names, recent, settings.primer());
    let mut heard = hemera.transcribe_words(&settings.transcription_model, phrase, RATE, settings.whisper_language(), &prompt)?;
    // **Whisper reads its prompt back.** The prompt ends with the buddy's last phrases and
    // what the window shows, which after a while of dictating is mostly what was dictated: of
    // a phrase it cannot make out -- a cough, a short word, a noise that moved like a voice --
    // it then writes one of those again, and that went into the last phrases in its turn, so
    // an old sentence came back again and again though it was said once. What was heard is
    // already in the prompt, then it is asked again with none of the buddy's words in it:
    // said twice, a sentence is heard twice; read back, it is not there the second time.
    if echoes(&heard.text, recent, &focus.text) {
        let mut bare = focus.clone();
        bare.text.clear();
        let prompt = whisper_prompt(&bare, &chosen.names, &[], "");
        let again = hemera.transcribe_words(&settings.transcription_model, phrase, RATE, settings.whisper_language(), &prompt)?;
        // (Never what was said: a log is kept, and read by others than the buddy.)
        if focus.field != Field::Secret {
            log::info!("dictation: a phrase of {} words was in the prompt already; asked again without it, {}", words_of(&heard.text).len(), if again.text == heard.text { "it is the same" } else { "it is another" });
        }
        heard = again;
    }
    // A cough or a noise written down as a word ("*ahem*", "[music]") is not typed, nor kept.
    let text = without_sounds(&heard.text);
    // A number, for a field that takes one: its digits alone, which nothing is to put right.
    let digits = match focus.field {
        Field::Text => None,
        Field::Numbers => spoken::number_alone(&text),
        Field::Secret => spoken::digits_alone(&text),
    };
    if let Some(digits) = digits {
        return Ok(Written::Words { heard: text, text: digits });
    }
    if focus.field == Field::Secret {
        // Dropped with nothing said of it, or typed as dictation types -- by what is on this device
        // alone: no model is asked, no name counted as said, and no word of it logged.
        if is_hallucination(&text) {
            return Ok(Written::Nothing);
        }
        let heard = crate::words::put_right(&text, &heard.words, &chosen.lists).text;
        let text = if focus.is_terminal() { spoken::for_terminal(&heard) } else { heard.clone() };
        return Ok(Written::Words { heard, text });
    }
    if is_hallucination(&text) {
        let said = if focus.is_terminal() { spoken::for_terminal(&text) } else { text.trim().to_string() };
        return Ok(if words_of(&said).is_empty() { Written::Nothing } else { Written::Noise(said) });
    }
    let heard = terms.put_right(hemera, settings, &chosen, &text, &heard);
    if !focus.is_terminal() {
        return Ok(Written::Words { text: heard.clone(), heard });
    }
    let ruled = spoken::for_terminal(&heard);
    let text = match cleanup(hemera, settings, focus, &heard, &ruled) {
        Ok(text) => text,
        Err(why) => {
            log::warn!("dictation: the terminal clean-up failed ({why}); typing the rules' guess");
            ruled.clone()
        }
    };
    log::debug!("dictation: heard {heard:?}, by the rules {ruled:?}, typed {text:?}");
    Ok(Written::Words { heard, text })
}

/// Whether what was heard is words the prompt already had, in a row: an earlier phrase, some of
/// one, or some of what the window shows. Three words or more -- "ya" and "oke lanjut" are said
/// again all day, and are too short to be told from themselves.
fn echoes(heard: &str, recent: &[String], shown: &str) -> bool {
    fn words(text: &str) -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    }
    let heard = words(heard);
    if heard.len() < 3 {
        return false;
    }
    let has = |text: &str| words(text).windows(heard.len()).any(|run| run == heard.as_slice());
    // As the prompt has them: the last phrases run together, and the end of what is shown.
    has(&recent.join(" ")) || has(shown)
}

/// The small model's reading of a phrase said into a terminal.
///
/// **What it answers is checked against what was heard** ([`said_in`]), line by line, and the
/// first line that stands is typed. The model is a small one and does not always do as it is
/// told: given the terminal's folder as a line of its own (`Folder: ~`) it began its answer
/// with that very line for a phrase that was plain prose, and the line was typed in place of
/// the phrase (the owner's rig, 2026-11-17); asked "list the files" it answered `ls`; given a
/// word it could make nothing of, `cd ~`. So what the terminal is at is now fenced off from the
/// phrase and said to be for spelling only, and whatever comes back has to be made of the words
/// that were said. Nothing stands: the rules' guess is typed (the caller's).
fn cleanup(hemera: &Hemera, settings: &VoiceSettings, focus: &Description, heard: &str, ruled: &str) -> Result<String, String> {
    // Nothing but symbols was said: the rules have them, and the model has nothing to decide.
    if words_of(ruled).is_empty() {
        return Ok(ruled.to_string());
    }
    let system = "You turn dictated speech into the exact text to type into a terminal. Spoken symbols become \
                  symbols, letters spelled one by one become one word, number words become digits. The speaker \
                  mixes Indonesian and English: keep each word in the language it was said. Never add anything that \
                  was not said. Output only the text to type, on one line: no quotes around it, no explanation.";
    let mut terminal = String::new();
    if !focus.text.is_empty() {
        terminal.push_str(&format!("The terminal shows:\n{}\n\n", tail_lines(&focus.text, 15)));
    }
    if !focus.directory.is_empty() {
        terminal.push_str(&format!("Folder: {}\n", focus.directory));
    }
    if !focus.commands.is_empty() {
        terminal.push_str(&format!("Recent commands: {}\n", focus.commands.iter().rev().take(8).rev().cloned().collect::<Vec<_>>().join(" ; ")));
    }
    if !focus.vocabulary.is_empty() {
        terminal.push_str(&format!("Names here: {}\n", tail_words(&focus.vocabulary.join(" "), 60)));
    }
    let mut user = String::new();
    if !terminal.is_empty() {
        user.push_str(&format!("<terminal>\n{}\n</terminal>\n\n", terminal.trim_end()));
    }
    user.push_str(&format!(
        "<heard>{heard}</heard>\n<with-symbol-rules>{ruled}</with-symbol-rules>\n\nType what was heard. The terminal block is only \
         there to spell file names and commands that were said; none of it is typed unless it was said."
    ));
    // Thinking, as the settings may have it (`cleanup_effort`), its thoughts count among its
    // words and take their time: room for both, or the answer never comes.
    let thinking = crate::hemera::thinks(&hemera.thinking_fields(&settings.cleanup_model, &settings.cleanup_effort, false));
    let (most, wait) = if thinking { (4096, CLEANUP_THINKING_WAIT) } else { (160, CLEANUP_WAIT) };
    let answer = hemera.complete_thinking(&settings.cleanup_model, &[Message::system(system), Message::user(user)], most, wait, &settings.cleanup_effort)?;
    let known = words_of(&format!("{} {} {} {}", tail_lines(&focus.text, 15), focus.directory, focus.commands.join(" "), focus.vocabulary.join(" ")));
    typed_line(&answer, heard, ruled, &known).ok_or_else(|| {
        log::debug!("dictation: the small model answered {answer:?}");
        "the model's answer did not look like the phrase".to_string()
    })
}

/// The line of the model's `answer` to type: the first that is made of what was said.
fn typed_line(answer: &str, heard: &str, ruled: &str, known: &[String]) -> Option<String> {
    let mut said = words_of(heard);
    said.extend(words_of(ruled));
    answer
        .lines()
        .map(|line| line.trim().trim_matches('`').trim())
        .filter(|line| !line.is_empty())
        // A model that explains is not to be typed into a shell.
        .filter(|line| line.chars().count() <= ruled.chars().count() * 3 + 20)
        .find(|line| said_in(line, &said, known))
        .map(str::to_string)
}

/// A text's words, lower case: its runs of letters and digits.
fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// Whether `line` is made of what was said. Each of its words is one that was `said`, or
/// several of them run together (letters spelled one by one, "read me" for `README`), with
/// digits anywhere (number words become digits) -- or a name the terminal shows (`known`),
/// which is how a name heard nearly is spelled as it is there. No word of it may be anything
/// else, and at least half of them must be the buddy's own: a line that is the terminal's
/// and not the phrase -- its folder, its last command -- is not typed.
fn said_in(line: &str, said: &[String], known: &[String]) -> bool {
    let words = words_of(line);
    let own = words.iter().filter(|w| made_of(w, said)).count();
    let none_made_up = words.iter().all(|w| made_of(w, said) || known.contains(w));
    !words.is_empty() && none_made_up && own * 2 >= words.len()
}

/// Whether `word` is words of `said` run together, digits allowed anywhere among them.
fn made_of(word: &str, said: &[String]) -> bool {
    let letters: Vec<char> = word.chars().collect();
    // reach[i]: the first i letters are made of them.
    let mut reach = vec![false; letters.len() + 1];
    reach[0] = true;
    for at in 0..letters.len() {
        if !reach[at] {
            continue;
        }
        if letters[at].is_ascii_digit() {
            reach[at + 1] = true;
        }
        for piece in said {
            let piece: Vec<char> = piece.chars().collect();
            if !piece.is_empty() && letters[at..].starts_with(&piece) {
                reach[at + piece.len()] = true;
            }
        }
    }
    reach[letters.len()]
}

fn tail_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::{echoes, typed_line};

    /// Needs hemera (`HEMERA`, else the saved AI settings'), so it is ignored by default:
    /// `cargo test -p spatiand-voice --lib the_small_model -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn the_small_model_types_the_phrase_and_never_the_terminals_folder() {
        use crate::{context::Description, hemera::Hemera, settings::VoiceSettings, spoken};
        let settings = VoiceSettings::default();
        let hemera = Hemera::new(&crate::settings::hemera_for_tests());
        assert!(hemera.is_set(), "no hemera: HEMERA=<address>, or one set in the AI settings");
        let focus = Description { kind: "terminal".into(), title: "~".into(), directory: "~".into(), ..Default::default() };
        for (heard, wanted) in [
            ("Hello, this is a test.", "Hello, this is a test."),
            ("Oke.", "Oke."),
            ("list the files", "list the files"),
            ("you", "you"),
            ("ls dash l a", "ls -la"),
            ("cd slash etc slash httpd", "cd /etc/httpd"),
            ("tolong jelaskan kenapa build-nya gagal, then fix it", "tolong jelaskan kenapa build-nya gagal, then fix it"),
        ] {
            let ruled = spoken::for_terminal(heard);
            let typed = super::cleanup(&hemera, &settings, &focus, heard, &ruled).unwrap_or_else(|why| {
                println!("{heard:?}: {why}");
                ruled.clone()
            });
            println!("{heard:?} -> {typed:?}");
            // By its words: the rules drop a sentence's commas and full stop.
            assert_eq!(super::words_of(&typed), super::words_of(wanted));
        }
    }

    #[test]
    fn with_no_hemera_dictation_says_so_once_and_is_done() {
        use crate::{context::Description, settings::VoiceSettings, Dictation, Event};
        let settings = VoiceSettings { hemera: String::new(), ..VoiceSettings::default() };
        let dictation = Dictation::start(settings, Description::default(), Default::default(), Vec::new());
        // Something said into it: nothing is asked about it, and no trouble said for it.
        dictation.feeder().feed(&[9000i16; 16_000]);
        let started = std::time::Instant::now();
        let mut told = Vec::new();
        while !told.contains(&Event::Done) && started.elapsed() < std::time::Duration::from_secs(5) {
            told.extend(dictation.events().into_iter().filter(|e| matches!(e, Event::Trouble(_) | Event::Text { .. } | Event::Done)));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(told, vec![Event::Trouble(crate::hemera::NOT_SET.into()), Event::Done]);
        dictation.stop();
    }

    #[test]
    fn what_the_model_answers_is_typed_only_if_it_was_said() {
        let known: Vec<String> = ["readme", "md", "cargo", "toml", "spatiand"].iter().map(|w| w.to_string()).collect();
        let typed = |answer: &str, heard: &str, ruled: &str| typed_line(answer, heard, ruled, &known);
        // The small model's own answers (neohorse-1:4b, 2026-11-18). The terminal's folder read
        // back before the phrase: the phrase is typed, not the folder.
        assert_eq!(typed("Folder: ~\nHello, this is a test.", "Hello, this is a test.", "Hello, this is a test."), Some("Hello, this is a test.".into()));
        assert_eq!(typed("Folder: ~\nOke.\nOke.", "Oke.", "Oke."), Some("Oke.".into()));
        // A command it thought was meant, and ones made up for a word it could not place.
        assert_eq!(typed("ls", "list the files", "list the files"), None);
        assert_eq!(typed("cd ~", "you", "you"), None);
        assert_eq!(typed("~", "you", "you"), None);
        // What it is there for.
        assert_eq!(typed("ls -la", "ls dash l a", "ls -la"), Some("ls -la".into()));
        assert_eq!(typed("less README.md", "less read me dot m d", "less read me.m d"), Some("less README.md".into()));
        assert_eq!(typed("ssh deck@steamdeck", "s s h deck at steamdeck", "s s h deck@steamdeck"), Some("ssh deck@steamdeck".into()));
        assert_eq!(typed("kill -9 1234", "kill dash nine one two three four", "kill -nine one two three four"), Some("kill -9 1234".into()));
        assert_eq!(typed("`cd /etc/httpd`", "cd slash etc slash httpd", "cd /etc/httpd"), Some("cd /etc/httpd".into()));
        // A name heard nearly, spelled as the terminal has it.
        assert_eq!(typed("cd Spatiand", "cd spatial and", "cd spatial and"), Some("cd Spatiand".into()));
        // The terminal's own words alone are not the phrase.
        assert_eq!(typed("cargo toml readme", "open it", "open it"), None);
        // An explanation is not typed.
        assert_eq!(typed("The user said hello, so the text to type into the terminal is: hello", "hello", "hello"), None);
    }

    #[test]
    fn a_phrase_read_back_from_the_prompt_is_known_and_a_new_one_is_not() {
        let recent = vec!["Coba buka halaman yang tadi.".to_string(), "Terus scroll ke bawah sedikit.".to_string()];
        assert!(echoes("coba buka halaman yang tadi", &recent, ""));
        assert!(echoes("Halaman yang tadi. Terus scroll", &recent, ""));
        assert!(echoes("install it on the Deck", &[], "ok, install it on the deck then"));
        assert!(!echoes("Sekarang tutup jendelanya.", &recent, ""));
        // Short answers are said again and again, and are not asked about twice.
        assert!(!echoes("Terus scroll", &recent, ""));
    }
}
