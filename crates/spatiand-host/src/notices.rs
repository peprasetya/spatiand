//! The room's card for notifications (`spatiand/src/notices.rs`, the same file), of which **the main loop is told when
//! it changes**: it says what is on it to the session, and looked at it every 4 ms to know.
//!
//! What puts a notification on it is the room's too (`crate::notifications`, the same file), from threads of its own,
//! and has nothing to say that by. So this stands between the two: the same card, by the same name, that rings
//! (`wake`). (Were `notifications.rs` given somebody to tell when its card changes, this would not be needed.)

use std::sync::Mutex;
use std::time::{Duration, Instant};

#[allow(dead_code)]
#[path = "../../spatiand/src/notices.rs"]
mod of_the_room;
pub use of_the_room::{words, Posted, GLANCE};

/// When the notification that is on the card is due to go.
static DUE: Mutex<Option<Instant>> = Mutex::new(None);

/// When the card changes although nobody does anything to it, if there is something on it.
pub fn due() -> Option<Instant> {
    *DUE.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Card(of_the_room::Card);

impl Card {
    pub const fn new() -> Card {
        Card(of_the_room::Card::new())
    }

    /// Whether what is on the card is another than before is for the loop to see: it is told whenever it may be.
    fn changing<T>(&mut self, how: impl FnOnce(&mut of_the_room::Card) -> T) -> T {
        let before = self.0.until();
        let came = how(&mut self.0);
        let until = self.0.until();
        if until != before {
            *DUE.lock().unwrap_or_else(|e| e.into_inner()) = until;
            crate::wake::up();
        }
        came
    }

    pub fn post(&mut self, key: &str, words: String, lasting: Duration, now: Instant) -> Posted {
        self.changing(|card| card.post(key, words, lasting, now))
    }

    pub fn remove(&mut self, key: &str) -> bool {
        self.changing(|card| card.remove(key))
    }

    pub fn expire(&mut self, now: Instant) -> Option<String> {
        self.changing(|card| card.expire(now))
    }

    pub fn text(&mut self, now: Instant) -> String {
        self.changing(|card| card.text(now))
    }

    pub fn press(&mut self, now: Instant) -> Option<String> {
        self.changing(|card| card.press(now))
    }

    pub fn clear(&mut self) {
        self.changing(of_the_room::Card::clear)
    }

    pub fn forget(&mut self, key: &str) {
        self.0.forget(key);
    }

    pub fn until(&self) -> Option<Instant> {
        self.0.until()
    }
}
