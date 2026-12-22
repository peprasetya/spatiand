//! Filling the shared-memory pose channel.
//!
//! The protocol's reasoning is in `spatiand-xr-v1.xml` and the memory layout is in
//! `spatiand_proto::pose`; this is the writer.
//!
//! ## Why a file rather than events
//!
//! An application drawing its own two eye views has to know where the head is at the instant
//! it draws, or the world swims when the buddy moves. An event carrying a pose is already
//! old when it arrives -- it costs a round trip, it is sent when the compositor gets to it
//! rather than when the client needs it, and it cannot be re-read a millisecond later without
//! another one. Here it is a memory read, so a client can take the pose as late as it likes,
//! which is the whole trick.
//!
//! ## The frame on the wire is not ours
//!
//! Spatiand thinks in +X forward, +Y left, +Z up. What goes into the channel is OpenXR's
//! frame -- +X right, +Y up, -Z forward -- and OpenXR's field order, so an adapter is a
//! memcpy rather than a translation layer. The conversion is [`to_openxr`] and it happens
//! exactly once, here, at the boundary.

use std::os::fd::BorrowedFd;

use glam::{DQuat, DVec3};

use spatiand_proto::pose::{Eye as WireEye, Ring, Slot, SLOTS};
use spatiand_render::openxr::{openxr_eye, to_openxr};
use spatiand_render::{EyeSide, StereoConfig};

/// A mapped ring the compositor writes and clients read.
///
/// The memory and the seqlock are `spatiand_proto::pose::Ring`'s, shared with a host that
/// fills its own ring from what this session sends it. What is here is only what a *session*
/// knows and a host does not: the glasses' own frame, and where the eyes sit.
pub struct Channel {
    ring: Ring,
    /// A second descriptor onto the ring that cannot be written through: the one clients are
    /// handed. `None` only where one could not be made.
    reader: Option<std::os::fd::OwnedFd>,
}

impl Channel {
    pub fn new() -> Result<Self, String> {
        let ring = Ring::new(c"spatiand-poses")?;
        log::info!("pose channel: {} bytes, {SLOTS} slots", ring.size());
        // The protocol's word is "read-only", and what was handed over was the room's own
        // writable descriptor: any client of `spatiand_xr_v1` could have written over the
        // poses every other one, and a host fed from them, reads.
        let reader = match ring.read_only() {
            Ok(fd) => Some(fd),
            Err(e) => {
                log::warn!("pose channel: no read-only descriptor ({e}); clients get the writable one");
                None
            }
        };
        Ok(Self { ring, reader })
    }

    /// The descriptor to hand a client. Read-only: it cannot be mapped for writing.
    pub fn fd(&self) -> BorrowedFd<'_> {
        use std::os::fd::AsFd;
        match &self.reader {
            Some(fd) => fd.as_fd(),
            None => self.ring.fd(),
        }
    }

    pub fn size(&self) -> u32 {
        self.ring.size()
    }

    /// Write one sample.
    #[cfg(test)]
    pub fn write(
        &mut self,
        orientation: DQuat,
        head_position: DVec3,
        stereo: &StereoConfig,
        sample_ns: i64,
        predicted_ns: i64,
    ) {
        self.write_slot(wire_slot(orientation, head_position, stereo, sample_ns, predicted_ns));
    }

    /// Write one sample already built by [`wire_slot`].
    pub fn write_slot(&mut self, slot: Slot) {
        self.ring.write(slot);
    }
}

/// Clients told there were no poses to give, kept for when there are: the protocol's note on
/// `unavailable` is that the object stays alive and "`channel` may arrive later if a headset
/// appears". They used to be forgotten as they were told, so an application started a moment
/// before the glasses were plugged in never had its poses.
#[derive(Default)]
pub struct Waiting(Vec<spatiand_proto::server::spatiand_xr_pose_channel_v1::SpatiandXrPoseChannelV1>);

/// Answer the clients that asked for poses, from a frame loop that draws for a head: the
/// channel while one is `tracked` (made when first wanted), and `unavailable` while none is --
/// once each, and the channel after all when a headset appears.
///
/// `eye` is the size one eye is shown at here, in pixels (`StereoConfig::per_eye`): each client
/// handed the channel is told it with it (`render_size`), so that one drawing its own eye views
/// draws one pixel for each the glasses show. A host passes on its viewer's the same way.
pub fn answer(state: &mut crate::Spatiand, tracked: bool, eye: (u32, u32), channel: &mut Option<Channel>, waiting: &mut Waiting) {
    use smithay::reexports::wayland_server::Resource;
    if state.pose_clients.is_empty() && (waiting.0.is_empty() || !tracked) {
        return;
    }
    state.pose_channels_to_open = false;
    if !tracked {
        for client in state.pose_clients.drain(..) {
            client.unavailable("no headset is being tracked in this session".into());
            waiting.0.push(client);
        }
        waiting.0.retain(|c| c.is_alive());
        return;
    }
    if channel.is_none() {
        match Channel::new() {
            Ok(made) => *channel = Some(made),
            Err(e) => log::warn!("could not make a pose channel: {e}"),
        }
    }
    let asked = state.pose_clients.drain(..);
    match channel.as_ref() {
        Some(channel) => {
            for client in waiting.0.drain(..).chain(asked).filter(|c| c.is_alive()) {
                client.channel(channel.fd(), channel.size());
                // Told only with the channel: a client with no poses draws no eye views. Each
                // loop's eye is fixed for its run (a new display is a new run).
                if client.version() >= 2 && eye.0 > 0 && eye.1 > 0 {
                    client.render_size(eye.0, eye.1);
                }
            }
            log::info!("a client is reading head poses");
        }
        None => {
            for client in asked {
                client.unavailable("the pose channel could not be created".into());
            }
            // Not tried again for those told before: it would be every frame.
            waiting.0.clear();
        }
    }
}

/// The same answer from a room that never has poses to give (nested on a desktop, headless,
/// the snapshot rig): `unavailable`, where there used to be no answer at all and a client
/// waited for one.
pub fn refuse(state: &mut crate::Spatiand) {
    if state.pose_clients.is_empty() {
        return;
    }
    state.pose_channels_to_open = false;
    for client in state.pose_clients.drain(..) {
        client.unavailable("this session has no head tracking".into());
    }
}

/// One sample, in the wire's frame and field order.
///
/// Both the local channel and the viewport sent to a host are built from this, so an
/// application reading poses here and one reading them on a host thirty metres away are
/// handed the same numbers — same eyes, same neck, same field of view.
pub fn wire_slot(
    orientation: DQuat,
    head_position: DVec3,
    stereo: &StereoConfig,
    sample_ns: i64,
    predicted_ns: i64,
) -> Slot {
    let (head_q, head_p) = to_openxr(orientation, head_position);
    Slot {
        seq: 0,
        sample_ns,
        predicted_ns,
        reserved: 0,
        head_orientation: head_q,
        head_position: head_p,
        _pad: 0.0,
        eye: [
            wire_eye(EyeSide::Left, orientation, head_position, stereo),
            wire_eye(EyeSide::Right, orientation, head_position, stereo),
        ],
    }
}

/// Each eye's field of view as `XrFovf`, left first.
///
/// The numbers every pose this session hands out carries, and so what an application drawing
/// from those poses has been told to draw with. The room is drawn back through exactly these,
/// so an application that honoured them fills the view edge to edge and one pixel of its picture
/// is one pixel's worth of the world.
pub fn eye_fovs(stereo: &StereoConfig) -> [[f32; 4]; 2] {
    [
        wire_eye(EyeSide::Left, DQuat::IDENTITY, DVec3::ZERO, stereo).fov,
        wire_eye(EyeSide::Right, DQuat::IDENTITY, DVec3::ZERO, stereo).fov,
    ]
}

/// The same sample as the viewport a host is sent.
///
/// `seq` counts viewports so a picture can say which one it was drawn for. `render_size` is
/// what the host should draw into, overscan included.
pub fn viewport(slot: &Slot, seq: u32, render_size: (u32, u32)) -> spatiand_stream::Viewport {
    spatiand_stream::Viewport {
        seq,
        // The session's own clock. A host cannot compare it with its own, and is not meant
        // to; it comes back with each picture so this end can measure how old that picture is.
        time_us: (slot.sample_ns / 1000).max(0) as u64,
        orientation: slot.head_orientation,
        position: slot.head_position,
        eye_position: [slot.eye[0].position, slot.eye[1].position],
        fov: [slot.eye[0].fov, slot.eye[1].fov],
        render_size,
    }
}

/// CLOCK_MONOTONIC nanoseconds.
///
/// The same clock a frame callback's timestamp comes from, which is what makes the predicted
/// display time in a slot comparable with anything else a client is holding.
pub fn now_ns() -> i64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: a libc call filling a struct we own.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as i64 * 1_000_000_000 + ts.tv_nsec as i64
}

/// The time a frame callback is sent with: that clock, as `wl_callback.done` wants it ("the
/// current time, in milliseconds"). Every loop sent zero, always, and a client that moves its
/// animation on by the callback's time drew the same frame for ever.
pub fn frame_time() -> std::time::Duration {
    std::time::Duration::from_nanos(now_ns().max(0) as u64)
}

/// One eye, in OpenXR's frame and field order. The maths is `spatiand_render::openxr`'s,
/// shared with the Beam Pro, which sends a host the same viewport from the same numbers.
fn wire_eye(
    side: EyeSide,
    orientation: DQuat,
    head_position: DVec3,
    stereo: &StereoConfig,
) -> WireEye {
    let eye = openxr_eye(side, orientation, head_position, stereo);
    WireEye {
        orientation: eye.orientation,
        position: eye.position,
        _pad: 0.0,
        fov: eye.fov,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> StereoConfig {
        StereoConfig {
            per_eye: (1920, 1080),
            ..Default::default()
        }
    }

    #[test]
    fn forward_becomes_negative_z() {
        // The one conversion in the whole protocol, and getting it wrong gives a client a
        // world rotated ninety degrees -- which reads as a tracking bug, not a sign error.
        let (_, p) = to_openxr(DQuat::IDENTITY, DVec3::X);
        assert_eq!(p, [0.0, 0.0, -1.0]);
    }

    #[test]
    fn left_becomes_negative_x_and_up_stays_up() {
        let (_, left) = to_openxr(DQuat::IDENTITY, DVec3::Y);
        assert_eq!(left, [-1.0, 0.0, 0.0]);
        let (_, up) = to_openxr(DQuat::IDENTITY, DVec3::Z);
        assert_eq!(up, [0.0, 1.0, 0.0]);
    }

    #[test]
    fn the_conversion_is_a_rotation_and_not_a_reflection() {
        // A reflection would also map the axes onto each other, and would silently mirror
        // every client's world. Checked by handedness: X cross Y must still be Z.
        let (_, x) = to_openxr(DQuat::IDENTITY, DVec3::X);
        let (_, y) = to_openxr(DQuat::IDENTITY, DVec3::Y);
        let (_, z) = to_openxr(DQuat::IDENTITY, DVec3::Z);
        let cross = DVec3::from_array([x[0] as f64, x[1] as f64, x[2] as f64])
            .cross(DVec3::from_array([y[0] as f64, y[1] as f64, y[2] as f64]));
        let zv = DVec3::from_array([z[0] as f64, z[1] as f64, z[2] as f64]);
        assert!((cross - zv).length() < 1e-9, "{cross:?} vs {zv:?}");
    }

    #[test]
    fn identity_orientation_stays_identity() {
        let (q, _) = to_openxr(DQuat::IDENTITY, DVec3::ZERO);
        assert_eq!(q, [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn the_eyes_are_an_ipd_apart_and_the_left_one_is_on_the_left() {
        // In OpenXR's frame +X is right, so the left eye has the smaller X. Getting this
        // backwards swaps the eyes, which looks almost right and is deeply unpleasant.
        let cfg = cfg();
        let left = wire_eye(EyeSide::Left, DQuat::IDENTITY, DVec3::ZERO, &cfg);
        let right = wire_eye(EyeSide::Right, DQuat::IDENTITY, DVec3::ZERO, &cfg);
        assert!(left.position[0] < right.position[0], "eyes are swapped");
        let apart = (right.position[0] - left.position[0]) as f64;
        assert!((apart - cfg.ipd_m).abs() < 1e-6, "{apart} apart");
    }

    #[test]
    fn the_field_of_view_is_signed_the_way_openxr_signs_it() {
        // angleLeft and angleDown are negative, angleRight and angleUp positive. A runtime
        // that gets this wrong builds an inside-out projection.
        let fov = wire_eye(EyeSide::Left, DQuat::IDENTITY, DVec3::ZERO, &cfg()).fov;
        assert!(fov[0] < 0.0 && fov[1] > 0.0, "horizontal: {fov:?}");
        assert!(fov[2] > 0.0 && fov[3] < 0.0, "vertical: {fov:?}");
        // And a 16:9 eye is wider than it is tall.
        assert!(fov[1] > fov[2], "{fov:?}");
    }

    #[test]
    fn a_written_sample_reaches_the_ring() {
        let mut channel = Channel::new().expect("channel");
        channel.write(DQuat::IDENTITY, DVec3::ZERO, &cfg(), 111, 222);
        let newest = channel.ring.newest().expect("written");
        assert_eq!(newest.sample_ns, 111);
        assert_eq!(newest.predicted_ns, 222);
        assert_eq!(newest.head_orientation, [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn what_a_client_is_handed_can_be_read_and_not_written() {
        use std::os::fd::AsRawFd;
        let mut channel = Channel::new().expect("channel");
        channel.write(DQuat::IDENTITY, DVec3::ZERO, &cfg(), 111, 222);
        let (fd, size) = (channel.fd().as_raw_fd(), channel.size() as usize);
        // SAFETY: mapping a descriptor the channel owns; checked against MAP_FAILED.
        let writable = unsafe {
            libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0)
        };
        assert_eq!(writable, libc::MAP_FAILED, "a client could overwrite the poses");
        // SAFETY: as above.
        let readable = unsafe { libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ, libc::MAP_SHARED, fd, 0) };
        assert_ne!(readable, libc::MAP_FAILED);
        // SAFETY: unmapping what was just mapped.
        unsafe { libc::munmap(readable, size) };
    }

    #[test]
    fn a_host_is_sent_exactly_what_a_local_client_reads() {
        // The whole reason the viewport is built from the slot rather than beside it: two
        // applications, one here and one on a host, must not be handed eyes a few
        // millimetres apart.
        let turned = DQuat::from_rotation_z(0.4) * DQuat::from_rotation_y(-0.2);
        let slot = wire_slot(turned, DVec3::new(0.0, 0.0, 1.6), &cfg(), 5_000, 9_000);
        let v = viewport(&slot, 42, (2304, 1296));
        assert_eq!(v.seq, 42);
        assert_eq!(v.orientation, slot.head_orientation);
        assert_eq!(v.position, slot.head_position);
        assert_eq!(v.eye_position, [slot.eye[0].position, slot.eye[1].position]);
        assert_eq!(v.fov, [slot.eye[0].fov, slot.eye[1].fov]);
        assert_eq!(v.render_size, (2304, 1296));
    }
}
