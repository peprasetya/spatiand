//! The kind of work the pal is at, for its figure (the room's `doing`, `spatiand_xr_v1`): one that
//! has a picture of it shows it while it thinks, works and speaks -- Spati looks through a
//! magnifier, dances among notes, stands under a cloud. Weather and music are told by the
//! request's own words, in either language; looking something up by the tool it uses. A figure
//! with no picture of it does as for any other.
//!
//! Nothing else rests on it: what is taken for the weather and is not costs a cloud over its head.

use spatipal_core::page;

use crate::ui::Answering;

const WEATHER: &[&str] = &[
    "weather", "forecast", "rain", "rains", "raining", "rainy", "snow", "snowing", "sunny", "cloudy", "windy", "storm", "thunderstorm", "umbrella", "cuaca", "hujan", "gerimis", "mendung", "badai", "payung",
];
const MUSIC: &[&str] = &["music", "song", "songs", "playlist", "sing", "singing", "karaoke", "musik", "muzik", "lagu", "nyanyi", "nyanyikan", "menyanyi", "bernyanyi"];
/// Of a request, the words that say what it is about: what comes after is told with it, a letter
/// to be read or a list.
const ABOUT_IN: usize = 40;

/// What a request is about, of what a figure may have a picture for: nothing for the pal's own
/// turns (`(The picture is ready ...)`).
fn about(asked: &str) -> &'static str {
    if asked.trim_start().starts_with('(') {
        return "";
    }
    let words = asked.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(ABOUT_IN).map(str::to_lowercase);
    for word in words {
        for (kind, names) in [("weather", WEATHER), ("music", MUSIC)] {
            if names.contains(&word.as_str()) {
                return kind;
            }
        }
    }
    ""
}

/// Whether a tool looks something up: a page, a file, its memory, a service of the buddy's.
fn looks(tool: &str) -> bool {
    page::reads(tool) || tool.split('_').any(|w| matches!(w, "read" | "search" | "find" | "list" | "look" | "get" | "query" | "fetch"))
}

/// The work of the answer being given, until it is heard out.
#[derive(Default)]
pub struct Work {
    /// The turn it is of, by the brain's number, and what that was asked about.
    turn: Option<u64>,
    about: &'static str,
    /// It has looked something up for it.
    looked: bool,
}

impl Work {
    /// The kind of work the figure is to show in `state` (`Pal::tend_mood`), empty for none.
    /// `asked` gives the words of the request `answering` answers, read once a turn; `heard_out`:
    /// nothing is being answered, and nothing is left to say.
    pub fn at(&mut self, state: &str, answering: Option<&Answering>, heard_out: bool, asked: impl FnOnce(&Answering) -> String) -> &'static str {
        if heard_out {
            *self = Work::default();
        }
        if let Some(a) = answering {
            if self.turn != Some(a.turn) {
                *self = Work { turn: Some(a.turn), about: about(&asked(a)), looked: false };
            }
            self.looked |= a.doing.as_deref().is_some_and(looks);
        }
        match state {
            "thinking" | "pondering" | "working" if self.about.is_empty() && self.looked => "search",
            "thinking" | "pondering" | "working" | "talking" => self.about,
            _ => "",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_about_the_weather_or_music_by_its_words() {
        for asked in ["What's the weather like tomorrow?", "will it rain today", "Besok hujan nggak?", "Perlu bawa payung?", "Cuaca di Bandung gimana?"] {
            assert_eq!(about(asked), "weather", "{asked}");
        }
        for asked in ["Play some music.", "Turn the MUSIC down", "tolong putar lagu yang tadi", "Sing me something!", "nyanyi dong"] {
            assert_eq!(about(asked), "music", "{asked}");
        }
        for asked in ["", "Open the browser.", "Let's brainstorm a name", "How is the training going?", "Kapan rapatnya?", "(The picture is ready: a song in the rain.)"] {
            assert_eq!(about(asked), "", "{asked}");
        }
        // Of a long letter given to it, only how it begins.
        assert_eq!(about(&format!("Fix the spelling of this: {} the rain", "word ".repeat(60))), "");
    }

    #[test]
    fn the_figure_shows_its_work_until_it_is_heard_out() {
        let mut work = Work::default();
        let answer = |turn: u64, doing: Option<&str>| Answering { turn, doing: doing.map(str::to_string), ..Default::default() };
        let weather = |_: &Answering| "Will it rain tomorrow?".to_string();
        let letter = |_: &Answering| "Where is the letter from the bank?".to_string();
        // About the weather: while it thinks, looks it up, and speaks of it to the end.
        assert_eq!(work.at("thinking", Some(&answer(1, None)), false, weather), "weather");
        assert_eq!(work.at("working", Some(&answer(1, Some("read_page"))), false, |_| unreachable!("read once")), "weather");
        assert_eq!(work.at("talking", Some(&answer(1, None)), false, |_| unreachable!()), "weather");
        assert_eq!(work.at("talking", None, false, |_| unreachable!()), "weather");
        // Not while it hears the buddy, and gone once heard out: a reminder said later is none.
        assert_eq!(work.at("hearing", None, false, |_| unreachable!()), "");
        assert_eq!(work.at("attentive", None, true, |_| unreachable!()), "");
        assert_eq!(work.at("talking", None, false, |_| unreachable!()), "");
        // Looking something up, from the first look until it says what it found.
        assert_eq!(work.at("thinking", Some(&answer(2, None)), false, letter), "");
        assert_eq!(work.at("working", Some(&answer(2, Some("search_files"))), false, letter), "search");
        assert_eq!(work.at("thinking", Some(&answer(2, None)), false, letter), "search");
        assert_eq!(work.at("talking", Some(&answer(2, None)), false, letter), "");
        // What acts looks nothing up; the next request begins anew.
        assert_eq!(work.at("working", Some(&answer(3, Some("open_app"))), false, letter), "");
        for (tool, looking) in [("list_windows", true), ("svc_mail_search_mail", true), ("memory_read", true), ("browser_tabs", true), ("svc_mail_send_message", false), ("click", false), ("appearance", false)] {
            assert_eq!(looks(tool), looking, "{tool}");
        }
    }
}
