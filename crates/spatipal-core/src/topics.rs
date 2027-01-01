//! **Topics**: which conversation a request belongs in, decided before it is answered.
//!
//! The owner, 2026-12-21: "spatipal just invoke another chat session or topic. Keep the little
//! chit chat in the main context. And it does not need to fit to AI full context. And this main
//! context can be easily cleared. The AI should know what any available chat session or topic so
//! can redirect a question to the right topic."
//!
//! A pal has one **everyday** chat ([`main_id`]) for small talk, quick questions and what is
//! done in the room, and **topics**: its other chats, each about one subject that is worked
//! on. The small model says in a word where a request belongs ([`route`]), and the request goes
//! on in that chat -- with that chat's own history, and no other's. So no conversation grows
//! with what is not of it, and the model reads little for each request.
//!
//! One short request (a word or a title back). **Asked beside the answer** since round 3 of the
//! review of 2026-12-22 (`link::Ask::route`, `brain::Routing`): the device asks at once in the
//! chat it would go on in, the host asks this as the turn begins, and nothing of the turn is told
//! until it has answered; a request that belongs elsewhere is dropped unseen and asked again
//! there. (Asked before the request, by the device, `link::Up::Route` -- still answered for older
//! devices -- its round trip was before every first word, and an older host never answered it.)
//! It reads the topics as their titles and what was asked in them first and last -- nothing is
//! kept or written for it.

use crate::store::Chat;
use spatiand_voice::hemera::{Hemera, Message};
use std::time::Duration;

/// Where a request goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Routed {
    /// On in the chat the buddy is in, as with no topics at all.
    Stay,
    /// The everyday chat.
    Main,
    /// A topic there is, by its chat's id.
    Topic(String),
    /// A new topic, of this title.
    New(String),
}

/// How many topics the model is told of: the latest.
const LISTED: usize = 24;

/// The id of the pal `pal`'s everyday chat: one, the same on every machine. (`crate::pack::counted` asks
/// this whether a name can be a pal's, so it is not asked here whose it is.)
pub fn main_id(pal: &str) -> String {
    let pal = pal.trim();
    format!("main-{}", if pal.is_empty() { crate::pack::BUILT_IN_FOLDER } else { pal })
}

pub fn is_main(chat: &Chat) -> bool {
    chat.id.starts_with("main-")
}

/// The everyday chat's title.
pub const MAIN_TITLE: &str = "Everyday";

/// The topics of a pal's chats: not the everyday one, a task's record, nor one never used; the
/// latest first.
///
/// (Tried on 2026-12-22, for the server to keep more of the router's request from one to the
/// next: the topics in the order they were begun, and before where the buddy is. A request of
/// three words in a topic went astray -- "book the ryokan", in the Kyoto topic, made a new topic
/// three times of three, where it had stayed three of three; longer ones went as before. With
/// the latest first, the topic they are in is mostly the first listed. Kept as it was.)
pub fn of(chats: &[Chat]) -> Vec<&Chat> {
    let mut topics: Vec<&Chat> = chats.iter().filter(|c| !is_main(c) && !c.is_task() && !c.said.is_empty()).collect();
    topics.sort_by(|a, b| b.updated.cmp(&a.updated));
    topics.truncate(LISTED);
    topics
}

fn short(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(most) {
        Some((cut, _)) => format!("{}...", &line[..cut]),
        None => line,
    }
}

/// A topic in a line: its title, and what the buddy asked in it first and last. **Every line of
/// the buddy's, whatever it begins with**, and none of the pal's own turns: those were told by a
/// '(' at the start and passed over, and the buddy's "(laughs) ..." with them, as Whisper writes
/// it -- they are told by their own words now (`brain::own_words`), as the turn says it is its own
/// (`link::Ask::own`), which a chat does not keep (round 3 of the review of 2026-12-22).
fn line(n: usize, chat: &Chat) -> String {
    let asked: Vec<&str> = chat.said.iter().filter(|s| s.role == "user" && !crate::brain::own_words(&s.text)).map(|s| s.text.as_str()).collect();
    let mut line = format!("{n}. {}", short(&chat.title, 60));
    if let Some(first) = asked.first() {
        line.push_str(&format!(" -- began with: \"{}\"", short(first, 90)));
    }
    if let Some(last) = asked.last().filter(|_| asked.len() > 1) {
        line.push_str(&format!("; last: \"{}\"", short(last, 90)));
    }
    line
}

const SYSTEM: &str = "You sort what the buddy asks their assistant into the conversation it belongs in. \
    \"main\" is the everyday conversation: small talk, greetings, a quick question with a short answer (the time, the weather, a fact, a sum), \
    and anything done in the room there and then -- opening or closing an application, working a window, a reminder, a setting, \
    the assistant's own figure, look, voice and photos, making a picture or a video. \
    A topic is a conversation about one subject that is worked on over many requests: a project, a piece of writing or code, research, a plan, a trip, a problem being solved. \
    You are told which conversation they are in now, the topics there are, and the request. Decide in this order:\n\
    1. The request is about the subject of a listed topic: reply with that topic's number, wherever they are now.\n\
    2. It goes on with what was just said where they are -- a follow-up, an answer, a yes or a no, a correction, \"and then?\", \"make it shorter\": reply with where they are (main, or that topic's number).\n\
    3. It begins work on a subject of substance that no listed topic is about: reply new: and a title of two to five words.\n\
    4. Anything else is everyday: reply main.\n\
    Reply with only that: main, a number, or new: <title>. A request that only mentions a subject in passing is not a new topic. \
    For example, with the topics \"1. Kitchen renovation\" and \"2. Tax return\": in main, \"which tiles go with oak?\" is 1; in main, \"did I add the donation receipts?\" is 2; \
    in topic 1, \"and what would that cost?\" is 1; in topic 1, \"what time is it?\" is main; in topic 2, \"the plumber can come Friday\" is 1; \
    in main, \"help me plan a birthday party for my mother\" is new: Mother's birthday party; in main, \"tell me a joke\" is main.";

/// What the model is asked: where they are, the topics, the request.
fn asked(text: &str, current: Option<&Chat>, topics: &[&Chat]) -> String {
    let (at, last, listed) = parts(current, topics);
    format!("They are in: {at}\n{last}Topics:\n{listed}\n\nRequest: {}", short(text, 600))
}

/// Where they are, the last reply there (a line, or nothing), and the topics' lines.
fn parts(current: Option<&Chat>, topics: &[&Chat]) -> (String, String, String) {
    let at = match current {
        Some(chat) if is_main(chat) || chat.said.is_empty() => "main".to_string(),
        Some(chat) => match topics.iter().position(|t| t.id == chat.id) {
            Some(i) => format!("topic {}", i + 1),
            None => format!("a topic not listed, \"{}\" (reply stay to go on in it)", short(&chat.title, 60)),
        },
        None => "main".to_string(),
    };
    let last = current.and_then(|c| c.said.iter().rev().find(|s| s.role == "assistant")).map(|s| short(&s.text, 200)).unwrap_or_default();
    let listed = if topics.is_empty() { "(none yet)".to_string() } else { topics.iter().enumerate().map(|(i, t)| line(i + 1, t)).collect::<Vec<_>>().join("\n") };
    let last = if last.is_empty() { String::new() } else { format!("The assistant's last reply there: {last}\n") };
    (at, last, listed)
}

/// The model's word, read. What is no answer of these is `Stay`.
fn read(answer: &str, current: Option<&Chat>, topics: &[&Chat]) -> Routed {
    let answer = answer.trim().trim_matches(|c: char| c == '"' || c == '`' || c == '.').trim();
    let lower = answer.to_lowercase();
    let in_main = current.is_none_or(|c| is_main(c) || c.said.is_empty());
    // "new" only as the answer that says it -- "new:" or "new -" -- not a word that begins so.
    let new = lower.starts_with("new") && (answer[3..].starts_with(':') || answer[3..].starts_with(" -"));
    if let Some(title) = new.then(|| answer[3..].trim_start_matches([':', ' ', '-'])).map(str::trim).filter(|t| !t.is_empty()) {
        let title = short(title.trim_matches(|c: char| c == '"' || c == '<' || c == '>'), 48);
        return Routed::New(title);
    }
    if lower == "main" {
        return if in_main { Routed::Stay } else { Routed::Main };
    }
    let number: String = lower.trim_start_matches("topic").trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    if let Some(topic) = number.parse::<usize>().ok().and_then(|n| topics.get(n.checked_sub(1)?)) {
        return if current.is_some_and(|c| c.id == topic.id) { Routed::Stay } else { Routed::Topic(topic.id.clone()) };
    }
    Routed::Stay
}

/// **Where `text` belongs**: asked of the small model, in a moment. `current` is the chat the
/// buddy is in, `chats` the pal's. A decision that fails is `Stay`: the request is answered
/// where they are.
pub fn route(hemera: &Hemera, model: &str, text: &str, current: Option<&Chat>, chats: &[Chat]) -> Routed {
    let topics = of(chats);
    // A word or three -- "yes", "thanks", "make it shorter" -- is of what was just said: it
    // stays, and nothing is asked (the model sent a bare "yes" in a topic to the everyday chat).
    if text.split_whitespace().count() <= 3 {
        return Routed::Stay;
    }
    asked_of(hemera, model, text, current, &topics)
}

/// Where `text` belongs, by the small model's word.
fn asked_of(hemera: &Hemera, model: &str, text: &str, current: Option<&Chat>, topics: &[&Chat]) -> Routed {
    let started = std::time::Instant::now();
    let answer = hemera.complete(model, &[Message::system(SYSTEM), Message::user(asked(text, current, topics))], 16, Duration::from_secs(4));
    let routed = answer.as_deref().map(|a| read(a, current, topics)).unwrap_or(Routed::Stay);
    log::info!(
        "topics: {} in {:.2} s, of {} topics",
        match (&routed, &answer) {
            (_, Err(why)) => format!("not decided ({why}): stays"),
            (Routed::Stay, _) => "stays".to_string(),
            (Routed::Main, _) => "to the everyday chat".to_string(),
            (Routed::Topic(_), _) => "to a topic there is".to_string(),
            (Routed::New(_), _) => "a new topic".to_string(),
        },
        started.elapsed().as_secs_f32(),
        topics.len()
    );
    routed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Said;

    fn chat(id: &str, title: &str, asked: &[&str], updated: u64) -> Chat {
        Chat {
            id: id.into(),
            title: title.into(),
            updated,
            said: asked.iter().flat_map(|a| [Said { role: "user".into(), text: a.to_string(), ..Default::default() }, Said { role: "assistant".into(), text: "Done.".into(), ..Default::default() }]).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn the_models_word_is_read_and_anything_else_stays() {
        let chats = [
            chat("a", "Trip to Kyoto", &["plan my trip to Kyoto in April", "add a day in Nara"], 30),
            chat("b", "Backup script", &["write a script that backs up my photos"], 20),
            chat(&main_id(""), MAIN_TITLE, &["hello"], 40),
            chat("task-3", "A task", &["(run)"], 50),
            chat("c", "", &[], 60),
        ];
        let topics = of(&chats);
        assert_eq!(topics.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        let main = &chats[2];
        assert_eq!(read("2", Some(main), &topics), Routed::Topic("b".into()));
        assert_eq!(read("Topic 1.", Some(main), &topics), Routed::Topic("a".into()));
        assert_eq!(read("1", Some(&chats[0]), &topics), Routed::Stay);
        assert_eq!(read("main", Some(main), &topics), Routed::Stay);
        assert_eq!(read("main", None, &topics), Routed::Stay);
        assert_eq!(read("Main", Some(&chats[1]), &topics), Routed::Main);
        assert_eq!(read("new: Tax return 2026", Some(main), &topics), Routed::New("Tax return 2026".into()));
        assert_eq!(read("New - \"Garden plan\"", Some(main), &topics), Routed::New("Garden plan".into()));
        for nothing in ["stay", "", "7", "new:", "I think it belongs to the trip", "newspaper", "new topic"] {
            assert_eq!(read(nothing, Some(main), &topics), Routed::Stay, "{nothing:?}");
        }
        // What the model is asked: where they are, each topic in a line.
        let asked = asked("and the hotel?", Some(&chats[0]), &topics);
        assert!(asked.starts_with("They are in: topic 1\nThe assistant's last reply there: Done.\nTopics:\n1. Trip to Kyoto -- began with: \"plan my trip to Kyoto in April\"; last: \"add a day in Nara\"\n2. Backup script -- began with: \"write a script that backs up my photos\"\n\nRequest: and the hotel?"), "{asked}");
        assert_eq!(main_id(" tiva "), "main-tiva");
        assert_eq!(main_id(""), "main-pixel");
    }

    /// A topic's line has every line of the buddy's, whatever it begins with -- Whisper writes
    /// "(laughs)" before what was said -- and none of the pal's own turns, which a chat keeps as the
    /// buddy's (round 3 of the review of 2026-12-22: both were passed over by the '(' they begin with).
    #[test]
    fn a_topics_line_has_every_line_of_the_buddys_and_none_of_the_pals_own_turns() {
        let mut topic = chat("a", "Photo of the bay", &["(laughs) make a photo of the bay", "make it brighter"], 30);
        topic.said.push(Said { role: "user".into(), text: "(The picture you began is ready: /made-up/bay.png. Look at it.)".into(), ..Default::default() });
        topic.said.push(Said { role: "user".into(), text: "(I pressed it.)".into(), ..Default::default() });
        assert_eq!(line(1, &topic), "1. Photo of the bay -- began with: \"(laughs) make a photo of the bay\"; last: \"make it brighter\"");
    }

    /// The small model itself: run with `HEMERA=http://deepmagpie:12434 cargo test -p spatipal-core -- --ignored routes`.
    /// Requests of three words, which stay unasked, are asked here too, to see what the model
    /// would say of them (printed, not held to).
    #[test]
    #[ignore]
    fn the_small_model_routes_requests_to_their_topics() {
        let Ok(address) = std::env::var("HEMERA") else { return };
        let hemera = Hemera::new(&address);
        let model = std::env::var("MODEL").unwrap_or_else(|_| "qwen4:magnitude".into());
        let chats = [
            chat("kyoto", "Trip to Kyoto", &["plan my trip to Kyoto in April", "add a day in Nara"], 30),
            chat("backup", "Backup script", &["write a script that backs up my photos to the NAS", "make it skip videos"], 20),
            chat("novel", "My novel's second chapter", &["help me rewrite the opening of chapter two"], 10),
            chat(&main_id(""), MAIN_TITLE, &["hello", "what time is it?"], 40),
        ];
        let (main, kyoto) = (&chats[3], &chats[0]);
        let cases: &[(&str, &Chat, Routed)] = &[
            ("what time is it?", main, Routed::Stay),
            ("please open the browser for me", main, Routed::Stay),
            ("how are you today?", main, Routed::Stay),
            ("put on your red dress", main, Routed::Stay),
            ("make a photo of yourself at the beach", main, Routed::Stay),
            ("which temple should I see first in Kyoto?", main, Routed::Topic("kyoto".into())),
            ("the backup script should also log what it copied", main, Routed::Topic("backup".into())),
            ("let's go on with chapter two of my novel", main, Routed::Topic("novel".into())),
            ("and book a ryokan for the second night", kyoto, Routed::Stay),
            ("make it shorter", kyoto, Routed::Stay),
            ("yes", kyoto, Routed::Stay),
            ("what's the weather now?", kyoto, Routed::Main),
            ("open SpatiReel", kyoto, Routed::Stay),
            ("how do I say thank you in Indonesian?", kyoto, Routed::Main),
            ("the backup script fails on file names with spaces", kyoto, Routed::Topic("backup".into())),
        ];
        let mut wrong = Vec::new();
        for (text, current, want) in cases {
            let got = route(&hemera, &model, text, Some(current), &chats);
            eprintln!("{text:?} in {:?} -> {got:?}", current.title);
            if got != *want {
                wrong.push(format!("{text:?} in {:?}: {got:?}, not {want:?}", current.title));
            }
        }
        // Work begun on something new is a topic of its own, with a title.
        for text in ["I want to design a logo for my bakery, let's work on it", "help me write a business plan for a coffee cart"] {
            let got = route(&hemera, &model, text, Some(main), &chats);
            eprintln!("{text:?} -> {got:?}");
            if !matches!(got, Routed::New(_)) {
                wrong.push(format!("{text:?}: {got:?}, not a new topic"));
            }
        }
        // Three words, asked all the same.
        let three: &[(&str, &Chat, Routed)] = &[
            ("open the browser", main, Routed::Stay),
            ("what's the weather?", kyoto, Routed::Main),
            ("backup script fails", main, Routed::Topic("backup".into())),
            ("book the ryokan", kyoto, Routed::Stay),
        ];
        let topics = of(&chats);
        let right = three.iter().filter(|(text, current, want)| {
            let got = asked_of(&hemera, &model, text, Some(current), &topics);
            eprintln!("(three words) {text:?} in {:?} -> {got:?}", current.title);
            got == *want
        });
        eprintln!("COUNTS\nthree words: right {} of {}", right.count(), three.len());
        assert!(wrong.len() <= 1, "{} wrong: {wrong:#?}", wrong.len());
    }
}
