//! Spatiand's own PipeWire client: one piece, for the room, the host and the applications.
//!
//! They spoke to PipeWire by starting its command-line programs and reading or writing their pipes. Each of
//! those is a process, a pipe and a delay that nobody sees into: a graph read once a second tells of a
//! recording up to a second late, and sound that has gone into a pipe can no longer be left out. The room's
//! sound engine was a client already, and is one through this now (`spatiand-audio`'s `server.rs`).
//!
//! ```text
//! Client::start     a connection, on a thread of its own, and what is told of the graph
//! Client::plays     a stream that is asked for its next samples as they are to be played: a sound that is
//!                   played, or a microphone, which a stream is that says so
//! Client::records   a stream that is handed samples as they are recorded: a recording, or an output
//!   ..._in_pieces    the same on a thread of its own, which may do with them what takes its time
//! ```
//!
//! **The library is loaded by its name** when a program first asks for it, and is never needed to start one
//! or to build it ([`usable`]): the host is one package for any Linux, and is worth having where there is
//! no PipeWire. What is used of it is in `abi.rs`, and has been the same since 0.3.48.
//!
//! **What was asked for is there whenever PipeWire is.** A [`Stream`] is a wish: it is made once there is a
//! connection, and again with every one after that, for as long as it is held. PipeWire is stopped and
//! started under a program that runs, by an update as a rule.
//!
//! **Nothing here is on a timer.** The graph is heard of as it changes. While there is no PipeWire, the
//! folder its socket is made in is watched. Only what does not happen is waited for by the clock, once:
//! [`Hands::look_again_in`].
//!
//! **Three threads.** Whoever holds a [`Client`] or a [`Stream`] says what it wants and does not wait. The
//! connection's own thread makes and ends streams, and tells what is told, which may take its time. The
//! third is PipeWire's, on which a stream is asked for samples or handed them, while the sound card waits:
//! what is given for that must neither wait, nor take memory, nor give any back. It is given real time as any
//! client's is, by PipeWire's own module for it, which asks the kernel or RTKit and says so in PipeWire's log if
//! neither lets it: that is no error here.

#![cfg(target_os = "linux")]

mod abi;
mod client;
mod graph;
#[cfg(any(test, feature = "made-up"))]
pub mod made_up;
mod pieces;
mod pod;
mod stream;

pub use client::{Client, Hands, Options};
pub use graph::{Graph, Node, Properties};
pub use pieces::{Clock, Pieces};
pub use stream::{Fills, Sample, State, Stream, Wish};

/// Which PipeWire's library is here, by its version, or why there is none that can be used. Nothing is
/// connected to, and none need be running.
pub fn usable() -> Result<&'static str, String> {
    abi::library().map(|library| library.version.as_str())
}

/// Where a channel is: SPA's numbers for the places a loudspeaker can have.
pub mod position {
    pub const MONO: u32 = 2;
    pub const FRONT_LEFT: u32 = 3;
    pub const FRONT_RIGHT: u32 = 4;
    pub const FRONT_CENTRE: u32 = 5;
    pub const LFE: u32 = 6;
    pub const SIDE_LEFT: u32 = 7;
    pub const SIDE_RIGHT: u32 = 8;
    pub const REAR_LEFT: u32 = 12;
    pub const REAR_RIGHT: u32 = 13;
    pub const TOP_FRONT_LEFT: u32 = 15;
    pub const TOP_FRONT_RIGHT: u32 = 17;
    pub const TOP_REAR_LEFT: u32 = 18;
    pub const TOP_REAR_RIGHT: u32 = 20;

    /// The place PipeWire's programs and settings call by this name.
    pub fn named(name: &str) -> Option<u32> {
        Some(match name {
            "MONO" => MONO,
            "FL" => FRONT_LEFT,
            "FR" => FRONT_RIGHT,
            "FC" => FRONT_CENTRE,
            "LFE" => LFE,
            "SL" => SIDE_LEFT,
            "SR" => SIDE_RIGHT,
            "RL" => REAR_LEFT,
            "RR" => REAR_RIGHT,
            "TFL" => TOP_FRONT_LEFT,
            "TFR" => TOP_FRONT_RIGHT,
            "TRL" => TOP_REAR_LEFT,
            "TRR" => TOP_REAR_RIGHT,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests;
