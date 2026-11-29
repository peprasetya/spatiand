//! A low battery, said.
//!
//! On 2026-11-29 the owner's Deck was at 6 or 7 percent and going down. As he started a game the
//! glasses' USB dropped by itself -- most likely the port's power -- and the room fell back to
//! its waiting screen without a word about the battery, before or after. The charge was in the
//! status pill all along, at a couple of degrees across in the corner of the view, which is not
//! where anyone looks while starting a game.
//!
//! So, from the one reading every platform already has ([`crate::status::battery`]):
//!
//! * while it is going down, the room's card says so as the charge first reaches each of
//!   [`MARKS`] ([`Watch`]): once each, and again only after the charger has been in or the
//!   charge has risen clear of the mark;
//! * at [`LOW`] and under, going down, the status pill is marked ([`is_low`],
//!   `Battery::label`);
//! * and when the glasses are lost then, the waiting screen says what probably happened and
//!   what to do ([`lost_line`], `crate::waiting`).
//!
//! The frame loops ask [`look`] once a second, where they asked the status line for the battery
//! before.

use std::sync::Mutex;

use crate::status::Battery;

/// The charges, in percent, at which the card speaks.
pub const MARKS: [u8; 3] = [20, 10, 5];

/// At this and under, going down, the battery is low: the pill is marked, and glasses lost then
/// are taken to have lost their power.
pub const LOW: u8 = 10;

/// How far above a mark the charge has to rise before that mark is said again without the
/// charger having been in. A reading wavers by a point as the load comes and goes, and a
/// battery sitting on a mark would otherwise say it every time.
const CLEAR: u8 = 2;

/// Whether this battery is low: going down, at [`LOW`] or under.
pub fn is_low(battery: Option<Battery>) -> bool {
    battery.is_some_and(|b| !b.charging && b.percent <= LOW)
}

/// Which marks may still be said.
#[derive(Debug)]
pub struct Watch {
    armed: [bool; MARKS.len()],
}

impl Default for Watch {
    fn default() -> Self {
        Self::new()
    }
}

impl Watch {
    pub const fn new() -> Watch {
        Watch { armed: [true; MARKS.len()] }
    }

    /// The battery as just read. The charge to say on the card, when this reading is the first
    /// at or under a mark since that mark was armed.
    ///
    /// One reading says one thing, however many marks it passed: a session started at 4% says
    /// "Battery 4%" once, not three times. The first reading counts like any other -- a room
    /// started on a nearly empty battery is exactly when it should be said.
    pub fn read(&mut self, battery: Option<Battery>) -> Option<u8> {
        // No battery (a desktop), or none heard yet: nothing to say and nothing to change.
        let battery = battery?;
        if battery.charging {
            self.armed = [true; MARKS.len()];
            return None;
        }
        let mut say = false;
        for (armed, mark) in self.armed.iter_mut().zip(MARKS) {
            if battery.percent <= mark {
                say |= std::mem::replace(armed, false);
            } else if battery.percent > mark + CLEAR {
                *armed = true;
            }
        }
        say.then_some(battery.percent)
    }
}

/// The card's two lines for a charge: what it is, then why it matters here.
pub fn words(percent: u8) -> (String, &'static str) {
    (format!("Battery {percent}%"), "The glasses can lose power when low.")
}

/// What the waiting screen adds when the glasses were lost on a low battery, set in lines the
/// panel does not have to wrap (`crate::waiting::MAX_LINE`). `None` when the battery is not
/// low, or there is none.
pub fn lost_line(battery: Option<Battery>) -> Option<String> {
    let battery = battery.filter(|_| is_low(battery))?;
    Some(format!(
        "Battery {}%. The glasses may have\nlost power: plug in the charger.",
        battery.percent
    ))
}

/// The room's watch, and the battery as it last read.
static ROOM: Mutex<(Watch, Option<Battery>)> = Mutex::new((Watch::new(), None));

/// Read the battery, say on the card what there is to say, and hand the reading back for the
/// status line. Once a second, from the frame loop.
pub fn look() -> Option<Battery> {
    look_with(crate::status::battery())
}

/// [`look`] with this battery in place of the machine's: the snapshot room's, which draws with
/// one of its own choosing.
pub fn look_with(battery: Option<Battery>) -> Option<Battery> {
    let say = {
        let Ok(mut room) = ROOM.lock() else { return battery };
        room.1 = battery;
        room.0.read(battery)
    };
    if let Some(percent) = say {
        let (first, second) = words(percent);
        log::info!("battery {percent}% and going down: said on the card");
        crate::notices::post_room("battery", &first, second);
    }
    battery
}

/// The battery as [`look`] last read it, without reading it again: for what is asked every
/// frame.
pub fn last() -> Option<Battery> {
    ROOM.lock().ok().and_then(|room| room.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(percent: u8) -> Option<Battery> {
        Some(Battery { percent, charging: false })
    }

    fn up(percent: u8) -> Option<Battery> {
        Some(Battery { percent, charging: true })
    }

    #[test]
    fn each_mark_is_said_once_on_the_way_down() {
        let mut watch = Watch::new();
        let mut said = Vec::new();
        for percent in (0..=100u8).rev() {
            // Read many times at each charge, as a session does: once a second for minutes.
            for _ in 0..5 {
                said.extend(watch.read(down(percent)));
            }
        }
        assert_eq!(said, vec![20, 10, 5]);
    }

    #[test]
    fn nothing_is_said_on_the_charger_and_every_mark_is_armed_again_by_it() {
        let mut watch = Watch::new();
        for percent in [30, 20, 10, 5, 1] {
            assert_eq!(watch.read(up(percent)), None);
        }
        assert_eq!(watch.read(down(9)), Some(9));
        assert_eq!(watch.read(down(9)), None);
        // The charger in and out again, the charge no higher: said again, because the wearer
        // has just taken away what was keeping it up.
        assert_eq!(watch.read(up(9)), None);
        assert_eq!(watch.read(down(9)), Some(9));
    }

    #[test]
    fn a_session_started_low_says_so_once() {
        // The owner's case: 6 or 7 percent when the room came up. One card, not one per mark
        // passed -- and the 5% one still to come.
        let mut watch = Watch::new();
        assert_eq!(watch.read(down(7)), Some(7));
        assert_eq!(watch.read(down(7)), None);
        assert_eq!(watch.read(down(6)), None);
        assert_eq!(watch.read(down(5)), Some(5));
        assert_eq!(watch.read(down(4)), None);
        assert_eq!(watch.read(down(0)), None);
    }

    #[test]
    fn a_charge_wavering_on_a_mark_is_said_once() {
        let mut watch = Watch::new();
        assert_eq!(watch.read(down(21)), None);
        assert_eq!(watch.read(down(20)), Some(20));
        for percent in [21, 20, 21, 22, 20, 19, 20] {
            assert_eq!(watch.read(down(percent)), None, "said again at {percent}%");
        }
        // Risen clear of it without the charger (a heavy load taken off): armed again.
        assert_eq!(watch.read(down(23)), None);
        assert_eq!(watch.read(down(20)), Some(20));
    }

    #[test]
    fn no_battery_says_nothing_and_changes_nothing() {
        let mut watch = Watch::new();
        assert_eq!(watch.read(None), None);
        assert_eq!(watch.read(down(10)), Some(10));
        // A reading that failed in between is not the charger.
        assert_eq!(watch.read(None), None);
        assert_eq!(watch.read(down(10)), None);
    }

    #[test]
    fn low_is_ten_and_under_and_going_down() {
        assert!(is_low(down(10)) && is_low(down(1)) && is_low(down(0)));
        assert!(!is_low(down(11)) && !is_low(up(10)) && !is_low(up(3)) && !is_low(None));
    }

    #[test]
    fn the_words_are_short_and_whole() {
        let (first, second) = words(10);
        assert_eq!(first, "Battery 10%");
        // A sentence with its full stop, and no maker's name for the glasses.
        assert!(second.ends_with('.') && second.starts_with("The glasses "), "{second}");
        // On one line of the card, which is twelve degrees wide at most: at 44 characters
        // the last word went to a line of its own (seen in the snapshot room).
        assert!(second.chars().count() <= 38, "{second}");
    }

    #[test]
    fn glasses_lost_on_a_low_battery_are_told_why_in_lines_the_panel_can_set() {
        assert_eq!(lost_line(down(11)), None);
        assert_eq!(lost_line(up(6)), None);
        assert_eq!(lost_line(None), None);
        for percent in [10, 6, 0] {
            let said = lost_line(down(percent)).expect("low");
            assert!(said.starts_with(&format!("Battery {percent}%. ")), "{said}");
            assert!(said.ends_with("plug in the charger."), "{said}");
            for line in said.lines() {
                assert!(line.chars().count() <= crate::waiting::MAX_LINE, "{line:?}");
            }
        }
    }
}
