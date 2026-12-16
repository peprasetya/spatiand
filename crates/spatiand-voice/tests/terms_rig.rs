//! The wearer's own terms, measured: sentences with them said by hemera's speech models in
//! several voices, written by Whisper and put right the way it was before the glossary
//! (`as_it_was/`) and the way it is now, and sentences without them for what either wrongly
//! makes a name of. What the glossary would hold is made in a scratch folder: this repository
//! read as a terminal at work in it would have it read, and nothing of the wearer's own.
//!
//! Needs a hemera with a speech model, so it is ignored by default:
//!
//! ```sh
//! SPATIAND_HEMERA=http://host:12434 RIG_DIR=<scratch> \
//!   RIG_VOICES="voxcpm2:fleurs-id-male,voxcpm2:fleurs-id-b" \
//!   cargo test -p spatiand-voice --test terms_rig -- --ignored --nocapture
//! ```
//!
//! `RIG_DIR` keeps the speech made (said once, heard as often as the rig is run) and gets
//! `report.txt`. `RIG_VOICES` is `model:voice` pairs; a voice may be empty for a model's own.

#[path = "as_it_was/words.rs"]
mod as_it_was;

use std::path::{Path, PathBuf};
use std::time::Duration;

use spatiand_voice::glossary::{Glossary, Store, Terms, CORRECTED};
use spatiand_voice::hemera::{read_wav, Hemera};
use spatiand_voice::phrases::without_sounds;
use spatiand_voice::{Description, VoiceSettings, RATE};

/// Sentences with the terms in them, and the terms each must come out with.
const WITH_TERMS: &[(&str, &[&str])] = &[
    ("I restarted Spatiand on the Deck and it works now.", &["Spatiand"]),
    ("Please ask SpatiPal to open the browser.", &["SpatiPal"]),
    ("SpatiMesh crashed again when I opened the settings page.", &["SpatiMesh"]),
    ("Open SpatiQuill and run the build script.", &["SpatiQuill"]),
    ("The new release of Spatiand has a window menu.", &["Spatiand"]),
    ("SpatiReel plays the video but SpatiLoupe shows the picture.", &["SpatiReel", "SpatiLoupe"]),
    ("Copy the file to SpatiShelf and then open it in SpatiLoupe.", &["SpatiShelf", "SpatiLoupe"]),
    ("Is hemera running on deepmagpie right now?", &["hemera", "deepmagpie"]),
    ("SpatiKey keeps my passwords for SpatiMesh.", &["SpatiKey", "SpatiMesh"]),
    ("We should test SpatiPal and SpatiQuill on the Beam Pro tonight.", &["SpatiPal", "SpatiQuill"]),
    ("Tolong restart Spatiand di Deck, terus coba scroll lagi.", &["Spatiand"]),
    ("Aku mau buka SpatiMesh dulu, nanti baru SpatiQuill.", &["SpatiMesh", "SpatiQuill"]),
    ("Coba tanya SpatiPal, kenapa build-nya gagal.", &["SpatiPal"]),
    ("Kemarin Spatiand sudah jalan di Mac, tapi SpatiReel belum.", &["Spatiand", "SpatiReel"]),
    ("Nanti aku cek hemera dulu ya, terus kita lanjut ke SpatiShelf.", &["hemera", "SpatiShelf"]),
    ("Spatiand itu compositor, bukan aplikasi biasa.", &["Spatiand"]),
];

/// Sentences without them, with the words nearest to them: nothing in these may become a term.
const WITHOUT: &[&str] = &[
    "Spatial audio makes the room feel much bigger.",
    "My passion is music, and I play every evening.",
    "The shelf in the kitchen is full of special plates.",
    "Linus wrote the first version a long time ago.",
    "She has a real passion for spatial design and architecture.",
    "The camera is on the desk next to the pen and the quill.",
    "Please put the reel back on the shelf when you are done.",
    "Aku mau beli sepatu baru, yang lama sudah rusak.",
    "Besok pagi kita meeting jam sembilan, jangan sampai telat ya.",
    "Tolong cek lagi schedule-nya, terus kirim ke email aku.",
    "The space station passed over the special observatory last night.",
    "I spilled the paint on the palette and the mesh curtain.",
];

fn hemera_address() -> String {
    std::env::var("SPATIAND_HEMERA").expect("SPATIAND_HEMERA=<hemera's address>")
}

fn rig_dir() -> PathBuf {
    PathBuf::from(std::env::var("RIG_DIR").expect("RIG_DIR=<a scratch folder>"))
}

/// `text` said by `model` in `voice`, at [`RATE`]: made once and kept in the rig's folder.
fn say(model: &str, voice: &str, text: &str) -> Option<Vec<i16>> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (model, voice, text).hash(&mut h);
    let kept = rig_dir().join("speech").join(format!("{:016x}.wav", h.finish()));
    let bytes = match std::fs::read(&kept) {
        Ok(bytes) => bytes,
        Err(_) => {
            let mut body = serde_json::json!({"model": model, "input": text, "response_format": "wav"});
            if !voice.is_empty() {
                body["voice"] = voice.into();
            }
            let reply = ureq::post(&format!("{}/v1/audio/speech", hemera_address())).config().timeout_global(Some(Duration::from_secs(300))).build().send_json(body);
            let reply = match reply {
                Ok(reply) => reply,
                Err(why) => {
                    println!("  {model}/{voice} could not say {text:?}: {why}");
                    return None;
                }
            };
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut reply.into_body().into_reader(), &mut bytes).ok()?;
            std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
            std::fs::write(&kept, &bytes).unwrap();
            bytes
        }
    };
    let (pcm, rate) = read_wav(&bytes)?;
    let n = (pcm.len() as u64 * RATE as u64 / rate as u64) as usize;
    Some(
        (0..n)
            .map(|i| {
                let x = i as f64 * rate as f64 / RATE as f64;
                let (a, f) = (x.floor() as usize, x.fract());
                let s0 = pcm[a.min(pcm.len() - 1)] as f64;
                let s1 = pcm[(a + 1).min(pcm.len() - 1)] as f64;
                (s0 + (s1 - s0) * f) as i16
            })
            .collect(),
    )
}

/// The prompt as it was made at c8e31434.
fn prompt_as_it_was(focus: &Description, own_words: &[String], primer: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !focus.title.is_empty() {
        parts.push(focus.title.clone());
    }
    if !focus.directory.is_empty() {
        parts.push(focus.directory.clone());
    }
    if !focus.commands.is_empty() {
        parts.push(focus.commands.join("; "));
    }
    let names: Vec<&str> = focus.vocabulary.iter().chain(own_words).map(String::as_str).collect();
    if !names.is_empty() {
        parts.push(names.iter().take(40).copied().collect::<Vec<_>>().join(", "));
    }
    parts.push(primer.to_string());
    parts.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).map(|p| if p.ends_with(['.', '!', '?']) { p.to_string() } else { format!("{p}.") }).collect::<Vec<_>>().join(" ")
}

struct Way {
    name: &'static str,
    /// Terms that came out right, of how many.
    hit: usize,
    of: usize,
    /// Sentences without terms in which something was made a term, of how many.
    wrong: usize,
    controls: usize,
    lines: Vec<String>,
}

impl Way {
    fn new(name: &'static str) -> Way {
        Way { name, hit: 0, of: 0, wrong: 0, controls: 0, lines: Vec::new() }
    }

    fn with_terms(&mut self, voice: &str, said: &str, wanted: &[&str], typed: &str) {
        let missed: Vec<&&str> = wanted.iter().filter(|t| !typed.contains(**t)).collect();
        self.of += wanted.len();
        self.hit += wanted.len() - missed.len();
        if !missed.is_empty() {
            self.lines.push(format!("  MISSED {missed:?} [{voice}] {said:?} -> {typed:?}"));
        }
    }

    fn without(&mut self, voice: &str, said: &str, raw: &str, typed: &str, terms: &[String]) {
        self.controls += 1;
        // A term in what was typed that Whisper itself did not write, in any capitals.
        let made: Vec<&String> = terms.iter().filter(|t| typed.contains(t.as_str()) && !raw.to_lowercase().contains(&t.to_lowercase())).collect();
        if !made.is_empty() {
            self.wrong += 1;
            self.lines.push(format!("  WRONG {made:?} [{voice}] {said:?}: Whisper {raw:?} -> {typed:?}"));
        }
    }

    fn report(&self) -> String {
        format!(
            "{:<28} terms right {:>3}/{:<3} ({:>3.0}%)   sentences without terms wrongly changed {}/{}\n{}",
            self.name,
            self.hit,
            self.of,
            100.0 * self.hit as f32 / self.of.max(1) as f32,
            self.wrong,
            self.controls,
            self.lines.join("\n")
        )
    }
}

/// A scratch shared folder whose glossary is what a terminal at work in this repository gives.
fn scratch_glossary(name: &str) -> PathBuf {
    let root = rig_dir().join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("apps")).unwrap();
    root.join("apps")
}

fn repository() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_string_lossy().into_owned()
}

#[test]
#[ignore]
fn the_wearers_terms_before_the_glossary_and_with_it() {
    let _ = env_logger::builder().is_test(true).filter_module("spatiand_voice", log::LevelFilter::Info).try_init();
    let hemera = Hemera::new(&hemera_address());
    let voices: Vec<(String, String)> = std::env::var("RIG_VOICES")
        .unwrap_or_else(|_| "voxcpm2:fleurs-id-male".into())
        .split(',')
        .filter_map(|v| v.split_once(':').map(|(m, v)| (m.to_string(), v.to_string())))
        .collect();
    let base = VoiceSettings { hemera: hemera_address(), ..VoiceSettings::default() };
    let whisper = base.transcription_model.clone();

    // Two places to dictate into: a terminal at work in this repository, and a window that
    // says nothing of what it is about.
    let terminal = Description {
        kind: "text".into(),
        app: "editor".into(),
        title: "notes.md".into(),
        directory: repository(),
        ..Default::default()
    };
    let nowhere = Description::titled("notes", "Notes");

    // With the glossary: the hand-kept list as a fresh install has it, and the repository read.
    let folder = scratch_glossary("with-glossary");
    let settings = VoiceSettings { shared: Some(folder.clone()), ..base.clone() };
    let mut terms = Terms::open(&settings);
    let chosen = terms.choose(&settings, &terminal, &[]);
    println!("the repository gave {} terms; {} fit a window at work in it", Glossary::load(&folder).terms().count(), chosen.names.len());
    let all_terms: Vec<String> = chosen.all.clone();

    // And after the wearer has put each mishearing right once: a second folder, taught below.
    let taught_folder = scratch_glossary("taught");
    let taught_settings = VoiceSettings { shared: Some(taught_folder.clone()), ..base.clone() };
    let mut taught_terms = Terms::open(&taught_settings);
    taught_terms.choose(&taught_settings, &terminal, &[]);
    let taught_store = Store::new(&taught_folder);

    let mut before = [Way::new("before, in the repository"), Way::new("before, elsewhere")];
    let mut now = [Way::new("now, in the repository"), Way::new("now, elsewhere")];
    let mut after = [Way::new("taught once, in the repository"), Way::new("taught once, elsewhere")];
    let mut beliefs: Vec<String> = Vec::new();
    let mut spoken: Vec<(String, &str, Option<&[&str]>, Vec<i16>)> = Vec::new();
    for (model, voice) in &voices {
        let name = format!("{model}/{voice}");
        for (said, wanted) in WITH_TERMS {
            if let Some(pcm) = say(model, voice, said) {
                spoken.push((name.clone(), said, Some(wanted), pcm));
            }
        }
        for said in WITHOUT {
            if let Some(pcm) = say(model, voice, said) {
                spoken.push((name.clone(), said, None, pcm));
            }
        }
    }
    assert!(!spoken.is_empty(), "nothing could be said");
    println!("{} sentences said", spoken.len());

    // First pass: before and now; what now still gets wrong is what the wearer would put right.
    for (voice, said, wanted, pcm) in &spoken {
        for (place, focus) in [&terminal, &nowhere].into_iter().enumerate() {
            // Before: the focus's vocabulary and the hand-kept list in the prompt, one fuzzy match.
            let prompt = prompt_as_it_was(focus, &base.words, base.primer());
            let heard = hemera.transcribe_words(&whisper, pcm, RATE, base.whisper_language(), &prompt).expect("Whisper");
            let raw = without_sounds(&heard.text);
            let typed = as_it_was::correct(&raw, &base.words);
            match wanted {
                Some(wanted) => before[place].with_terms(voice, said, wanted, &typed),
                None => before[place].without(voice, said, &raw, &typed, &all_terms),
            }
            // Now: the whole of it, as dictation does it.
            let (raw, typed) = hear(&hemera, &settings, &mut terms, focus, pcm);
            match wanted {
                Some(wanted) => {
                    now[place].with_terms(voice, said, wanted, &typed);
                    // The wearer puts right what is wrong, in the window, once.
                    let shown = put_right_by_hand(&typed, said, wanted);
                    if shown != typed {
                        let learnt = spatiand_voice::glossary::learn_from_edit(&taught_folder, &base.words, &[typed.clone()], &format!("Earlier text.\n{shown}\nLater text."));
                        if learnt.is_empty() {
                            // Too much of it wrong to be read off the window: told by voice instead.
                            for (heard_as, term) in wrong_words(&typed, said, wanted) {
                                let _ = taught_store.teach(&term, Some(&heard_as), CORRECTED);
                            }
                        }
                    }
                }
                None => now[place].without(voice, said, &raw, &typed, &all_terms),
            }
            // What Whisper believed of the words where a term was said, and of the words near
            // a term where none was: what the thresholds stand on.
            for (word, p) in &heard.words {
                let w = word.trim().trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
                let near_a_term = ["spati", "passion", "spatial", "special", "space", "spacy", "hemer", "camera", "shelf", "reel", "quill", "mesh", "pal", "magp"].iter().any(|t| w.contains(t));
                if place == 1 && near_a_term {
                    beliefs.push(format!("{:.2} {:<14} {} [{voice}] {said}", p, word.trim(), if wanted.is_some() { "TERM" } else { "word" }));
                }
            }
        }
    }
    // Second pass: the same speech, after the lessons.
    let lessons: usize = Glossary::load(&taught_folder).terms().map(|t| t.heard_as.len()).sum();
    for (voice, said, wanted, pcm) in &spoken {
        for (place, focus) in [&terminal, &nowhere].into_iter().enumerate() {
            let (raw, typed) = hear(&hemera, &taught_settings, &mut taught_terms, focus, pcm);
            match wanted {
                Some(wanted) => after[place].with_terms(voice, said, wanted, &typed),
                None => after[place].without(voice, said, &raw, &typed, &all_terms),
            }
        }
    }
    beliefs.sort();
    let mut report = format!("voices: {voices:?}\n{} sentences with terms, {} without, each in every voice\n{lessons} mishearings learnt between the passes\n\n", WITH_TERMS.len(), WITHOUT.len());
    for way in before.iter().chain(&now).chain(&after) {
        report.push_str(&way.report());
        report.push_str("\n\n");
    }
    report.push_str("Whisper's belief in the words where a term was said (TERM) and in words near one (word), elsewhere:\n");
    report.push_str(&beliefs.join("\n"));
    report.push_str("\n\nThe mishearings learnt:\n");
    for term in Glossary::load(&taught_folder).terms().filter(|t| !t.heard_as.is_empty()) {
        report.push_str(&format!("  {} <- {:?}\n", term.word, term.heard_as.keys().collect::<Vec<_>>()));
    }
    println!("{report}");
    std::fs::write(rig_dir().join("report.txt"), &report).unwrap();
}

/// One phrase as dictation hears it now: Whisper's own words, and what would be typed.
fn hear(hemera: &Hemera, settings: &VoiceSettings, terms: &mut Terms, focus: &Description, pcm: &[i16]) -> (String, String) {
    let chosen = terms.choose(settings, focus, &[]);
    let prompt = spatiand_voice::context::whisper_prompt(focus, &chosen.names, &[], settings.primer());
    let heard = hemera.transcribe_words(&settings.transcription_model, pcm, RATE, settings.whisper_language(), &prompt).expect("Whisper");
    let raw = without_sounds(&heard.text);
    let typed = terms.put_right(hemera, settings, &chosen, &raw, &heard);
    (raw, typed)
}

/// `typed` as the wearer would leave it: each word that stands where a term was said made
/// that term, the rest untouched. Found by the words of `said` on either side of the term.
fn put_right_by_hand(typed: &str, said: &str, wanted: &[&str]) -> String {
    let mut shown = typed.to_string();
    for (heard_as, term) in wrong_words_spelled(typed, said, wanted) {
        shown = shown.replacen(&heard_as, &term, 1);
    }
    shown
}

/// What stands in `typed` where each missing term of `said` was said, lower case, and the term.
fn wrong_words(typed: &str, said: &str, wanted: &[&str]) -> Vec<(String, String)> {
    wrong_words_spelled(typed, said, wanted).into_iter().map(|(h, t)| (h.to_lowercase(), t)).collect()
}

fn wrong_words_spelled(typed: &str, said: &str, wanted: &[&str]) -> Vec<(String, String)> {
    let words = |t: &str| -> Vec<String> { t.split(|c: char| !c.is_alphanumeric() && c != '-').filter(|w| !w.is_empty()).map(str::to_string).collect() };
    let (typed_words, said_words) = (words(typed), words(said));
    let mut found = Vec::new();
    for term in wanted.iter().filter(|t| !typed.contains(**t)) {
        let Some(at) = said_words.iter().position(|w| w == term) else { continue };
        // The word of `said` before the term and the one after it, as they stand in `typed`.
        let before = at.checked_sub(1).and_then(|i| typed_words.iter().position(|w| w.eq_ignore_ascii_case(&said_words[i])));
        let after = said_words.get(at + 1).and_then(|next| typed_words.iter().rposition(|w| w.eq_ignore_ascii_case(next)));
        let (from, to) = match (before, after) {
            (Some(b), Some(a)) if a > b + 1 && a - b <= 4 => (b + 1, a),
            (None, Some(a)) if at == 0 && (1..=3).contains(&a) => (0, a),
            (Some(b), None) if at + 1 == said_words.len() && (1..=3).contains(&(typed_words.len() - b - 1)) => (b + 1, typed_words.len()),
            _ => continue,
        };
        // As it stands in `typed`, with what is between its words.
        let first = typed.find(typed_words[from].as_str());
        let last = typed.rfind(typed_words[to - 1].as_str()).map(|i| i + typed_words[to - 1].len());
        if let (Some(first), Some(last)) = (first, last) {
            if first < last {
                found.push((typed[first..last].to_string(), term.to_string()));
            }
        }
    }
    found
}
