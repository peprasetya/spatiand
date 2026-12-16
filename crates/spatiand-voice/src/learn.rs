//! What the wearer put right by hand, read off the window afterwards.
//!
//! Dictation types a phrase; the wearer sees "Passion" where they said "Spatiand" and fixes it.
//! The next time dictation looks at that window -- when it starts there again, or the focus
//! comes back to it -- what was typed is compared with what the window shows now
//! (`spatiand_xr_surface_v1.describe`'s text). A phrase that is still there but for one to three
//! words is a phrase put right: the new word is a name, and the old one a mishearing of it
//! (`glossary.rs` keeps both).
//!
//! **Only what is unmistakably that.** The phrase has to be found -- most of its words, in their
//! order, with the changed ones between words that did not change -- and what replaced them has
//! to be a name: a coined word, or one the glossary has already. "good" made "great" is a
//! change of mind, not a mishearing, and teaches nothing; a phrase rewritten, deleted or
//! scrolled away teaches nothing either.

use crate::words::{plain, split};

/// Fewer words than this cannot be told from the text around them.
const FEWEST_WORDS: usize = 4;
/// How much of the window's text is looked through, from its end, in words.
const MOST_SHOWN: usize = 6000;

/// The words changed between `typed` (a phrase dictation typed) and `shown` (the window's text
/// now): what was typed, lower case with a space between words, and what stands there instead,
/// as written. `is_name` says whether what stands there is a name.
pub fn corrections(typed: &str, shown: &str, is_name: &dyn Fn(&str) -> bool) -> Vec<(String, String)> {
    let was: Vec<String> = split(typed).into_iter().filter(|s| s.word).map(|s| s.text).collect();
    let now: Vec<String> = split(shown).into_iter().filter(|s| s.word).map(|s| s.text).collect();
    let now = &now[now.len().saturating_sub(MOST_SHOWN)..];
    if was.len() < FEWEST_WORDS || now.len() < FEWEST_WORDS {
        return Vec::new();
    }
    // Still there as it was typed: nothing was put right.
    if now.windows(was.len()).any(|run| run == was.as_slice()) {
        return Vec::new();
    }
    // Where it is now: where the most of its words stand in their order. Every place one of
    // its rarer words stands is tried.
    let mut best: Option<(usize, Vec<(usize, usize)>)> = None;
    let mut tried = std::collections::BTreeSet::new();
    for (i, word) in was.iter().enumerate() {
        let places: Vec<usize> = now.iter().enumerate().filter(|(_, n)| *n == word).map(|(j, _)| j).collect();
        if places.len() > 8 {
            continue;
        }
        for j in places {
            let from = j.saturating_sub(i + 3);
            if !tried.insert(from) {
                continue;
            }
            let to = (from + was.len() + 6).min(now.len());
            let matched: Vec<(usize, usize)> = in_order(&was, &now[from..to]).into_iter().map(|(a, b)| (a, b + from)).collect();
            if best.as_ref().map_or(true, |(n, _)| matched.len() > *n) {
                best = Some((matched.len(), matched));
            }
        }
    }
    let Some((kept, matched)) = best else { return Vec::new() };
    // Most of it untouched, and no more than three words of it changed.
    let changed = was.len() - kept;
    if !(1..=3).contains(&changed) || kept < 3 || kept * 5 < was.len() * 3 {
        return Vec::new();
    }
    let mut found = Vec::new();
    for pair in matched.windows(2) {
        let ((a0, b0), (a1, b1)) = (pair[0], pair[1]);
        let (old, new) = (&was[a0 + 1..a1], &now[b0 + 1..b1]);
        if old.is_empty() && new.is_empty() {
            continue;
        }
        // A word taken out or put in, or a stretch rewritten: not a word put right.
        if old.is_empty() || new.is_empty() || new.len() > 3 {
            return Vec::new();
        }
        let (heard, word) = (old.iter().map(|w| plain(w)).collect::<Vec<_>>().join(" "), new.join(" "));
        if is_name(&word) && new.iter().all(|w| w.chars().any(char::is_alphabetic)) {
            found.push((heard, word));
        }
    }
    // A change at either end has nothing on its far side to hold it by: left alone, but for the
    // first or last word made a name that sounds like it ("Spatian is up" -> "Spatiand is up").
    let (first, last) = (matched[0], matched[matched.len() - 1]);
    if first.0 == 1 && first.1 >= 1 {
        found.extend(end_put_right(&was[0], &now[first.1 - 1], is_name));
    }
    if last.0 + 2 == was.len() && last.1 + 1 < now.len() {
        found.extend(end_put_right(&was[was.len() - 1], &now[last.1 + 1], is_name));
    }
    found
}

fn end_put_right(old: &str, new: &str, is_name: &dyn Fn(&str) -> bool) -> Option<(String, String)> {
    let near = crate::words::correct(old, &[new.to_string()]) == new;
    (old != new && near && is_name(new)).then(|| (plain(old), new.to_string()))
}

/// The words `a` and `b` have in common in their order (the longest such run of pairs), as
/// their places in each.
fn in_order(a: &[String], b: &[String]) -> Vec<(usize, usize)> {
    let (n, m) = (a.len(), b.len());
    let mut most = vec![vec![0u16; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            most[i][j] = if a[i] == b[j] { most[i + 1][j + 1] + 1 } else { most[i + 1][j].max(most[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut pairs) = (0, 0, Vec::new());
    while i < n && j < m {
        if a[i] == b[j] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if most[i + 1][j] >= most[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(typed: &str, shown: &str) -> Vec<(String, String)> {
        corrections(typed, shown, &|w| w.split(' ').any(crate::scan::coined))
    }

    fn pair(heard: &str, word: &str) -> (String, String) {
        (heard.to_string(), word.to_string())
    }

    #[test]
    fn a_word_put_right_in_a_phrase_otherwise_untouched_is_a_lesson() {
        let typed = "I restarted Passion on the deck and it works.";
        let before = "Notes from today.\nFirst line here.\n";
        let shown = format!("{before}I restarted Spatiand on the deck and it works.\nMore after it.");
        assert_eq!(found(typed, &shown), vec![pair("passion", "Spatiand")]);
        // Two words heard for one name; one word heard for two.
        assert_eq!(found("then open spatial and again please", "x y z then open Spatiand again please"), vec![pair("spatial and", "Spatiand")]);
        assert_eq!(found("ask Spacipel to open the browser", "ask SpatiPal to open the browser"), vec![pair("spacipel", "SpatiPal")]);
        // Two words of one phrase put right.
        assert_eq!(
            found("tell Spacipel that Passion is up again now", "tell SpatiPal that Spatiand is up again now"),
            vec![pair("spacipel", "SpatiPal"), pair("passion", "Spatiand")]
        );
        // Its capitals alone.
        assert_eq!(found("ssh into deepmagpie and build it", "ssh into DeepMagpie and build it"), vec![pair("deepmagpie", "DeepMagpie")]);
    }

    #[test]
    fn what_is_not_a_word_put_right_teaches_nothing() {
        let typed = "I restarted Passion on the deck and it works.";
        // Still as typed; gone; a change of mind; rewritten; a word taken out; one put in.
        for shown in [
            "I restarted Passion on the deck and it works.",
            "Something else entirely is written in this window now.",
            "I restarted Chrome on the deck and it works.",
            "I restarted everything today because Spatiand on my deck broke and nothing works.",
            "I restarted on the deck and it works.",
            "I restarted Passion Spatiand on the deck and it works.",
            "",
        ] {
            assert_eq!(found(typed, shown), Vec::new(), "{shown}");
        }
        // Too short to be told from what is around it.
        assert_eq!(found("open Passion", "open Spatiand"), Vec::new());
        // The same words elsewhere in a long text are not the phrase.
        let elsewhere = "on the way to the deck I restarted it and Spatiand works";
        assert_eq!(found(typed, elsewhere), Vec::new());
    }

    #[test]
    fn a_change_at_the_end_needs_to_sound_like_what_was_typed() {
        assert_eq!(found("Spatian is up again now", "So. Spatiand is up again now"), vec![pair("spatian", "Spatiand")]);
        assert_eq!(found("now restart the whole spatian", "now restart the whole Spatiand today"), vec![pair("spatian", "Spatiand")]);
        // What stood before the phrase is not what its first word became.
        assert_eq!(found("Passion is up again now", "I said Zorbiand. is up again now"), Vec::new());
    }
}
