//! SpatiPal's mind, with no window: what of it runs on any machine.
//!
//! The app on a device (`crates/spatipal`) is its window, ears, voice and hands; this is the
//! rest -- the conversation ([`brain`]), the chats, settings and reminders in the shared folder
//! ([`store`]), the tools it works the room with ([`tools`], [`page`]), a pal's files ([`pack`]),
//! its moves ([`moves`]), what it remembers ([`memory`]) and the files it reads and writes
//! directly ([`files`]). It asks the room through [`tools::Room`] and speaks through
//! [`speak::Voice`], so that a host can run it for a device that is somewhere else.

mod bell;
pub mod brain;
pub mod files;
pub mod link;
pub mod make;
pub mod mcp;
mod attach;
mod offer;
pub mod sign_in;
pub mod memory;
pub mod moves;
pub mod pack;
mod outside;
pub mod page;
pub mod service;
pub mod speak;
pub mod store;
pub mod time;
pub mod tools;
pub mod topics;
pub mod warm;
pub mod watch;

/// Before a picture's text, read from it (`spatiand_app::live_text::HEADING`, which the app's
/// tests hold this to): the words an application's `describe` puts over what it read.
pub const LIVE_TEXT_HEADING: &str = "Text in the picture, read from it exactly as it is printed (a word in [? ?] was read with less certainty):";
