//! A person's figure and the motions it plays, shared by the room (a pal's figure) and
//! SpatiLoupe's motion view (2026-12-17): one reader of figures, one player of motions.
//!
//! - [`figure`]: a figure read from glTF binary or VRM -- its meshes, skeleton, animations,
//!   options and expressions -- and posed on the CPU.
//! - [`play`]: a [`Motion`](spatiand_voice::motion::Motion) laid on a figure's own body as an
//!   animation of it.
//! - [`clear`]: the arms of a figure with a large head kept out of its head and its trunk.
//! - [`motions`]: a motion from any file that holds one -- BVH, Second Life's `.anim`, the JSON
//!   kinds `spatiand_voice::motions` reads, and glTF's animations (`.glb`, `.gltf`, `.vrma`).
//! - [`neutral`]: the built-in figure, neutral, that a motion is shown on unless another is chosen.
//! - [`spati`]: the figure of the assistant Spatiand comes with, made here too.
//! - [`pals`]: the pals' figures SpatiPal has installed, by their names.

pub mod clear;
pub mod figure;
pub mod motions;
pub mod neutral;
pub mod pals;
pub mod play;
pub mod spati;
#[cfg(test)]
mod strange;
