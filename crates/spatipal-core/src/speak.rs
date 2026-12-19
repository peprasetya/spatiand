//! The voice, as the mind needs it: something to say a sentence with, wherever it is heard.
//!
//! On a device it is the app's own voice (hemera's speech, played in the room at its figure); on
//! a host it is the link to the device the buddy is at.

use std::sync::{Arc, Mutex};
use std::time::Instant;

/// What the mind asks of a voice.
pub trait Speaks: Send + Sync {
    /// Say this, after what is already being said. Nothing when answers are only written.
    fn say(&self, text: &str);
    /// Stop talking: what is waiting is not said, nor the rest of what is being said.
    fn hush(&self);
    /// The buddy stopped speaking at `ended`: for how long the first sound took to come.
    fn mark(&self, ended: Instant);
    /// A soft tone while the larger model thinks, when nothing is being said.
    fn set_thinking(&self, on: bool);
    /// Whether a model is writing now: what is to be said gives it a moment to finish.
    fn set_generating(&self, on: bool);
    /// What it said, or was about to, in the last half minute.
    fn lately_said(&self) -> String;
}

/// A voice, to hand about.
#[derive(Clone)]
pub struct Voice(Arc<dyn Speaks>);

impl Voice {
    pub fn new(speaks: impl Speaks + 'static) -> Voice {
        Voice(Arc::new(speaks))
    }

    /// A voice that says nothing and notes nothing.
    pub fn silent() -> Voice {
        Voice::new(Noted { keep: false, said: Mutex::new(Vec::new()) })
    }

    /// A voice that plays nothing and notes what it was asked to say ([`Speaks::lately_said`]),
    /// until it is hushed.
    pub fn noted() -> Voice {
        Voice::new(Noted { keep: true, said: Mutex::new(Vec::new()) })
    }
}

impl std::ops::Deref for Voice {
    type Target = dyn Speaks;
    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}

struct Noted {
    keep: bool,
    said: Mutex<Vec<String>>,
}

impl Speaks for Noted {
    fn say(&self, text: &str) {
        let text = text.trim();
        if self.keep && !text.is_empty() {
            self.said.lock().unwrap().push(text.to_string());
        }
    }
    fn hush(&self) {
        self.said.lock().unwrap().clear();
    }
    fn mark(&self, _ended: Instant) {}
    fn set_thinking(&self, _on: bool) {}
    fn set_generating(&self, _on: bool) {}
    fn lately_said(&self) -> String {
        self.said.lock().unwrap().join(" ")
    }
}
