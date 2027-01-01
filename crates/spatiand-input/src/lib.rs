//! Physical input for the spatial shell.
//!
//! Reading raw hidraw rather than evdev is not a preference. The kernel's `hid-steam` driver
//! disables the touchpads' pointer input and exposes neither absolute pad coordinates, pad
//! pressure, nor the gyro — all three of which a 3D pointer needs. The vendor reports carry
//! everything. See `docs/steam-deck-controller.md`.
//!
//! The crate is layered so that almost none of it needs hardware to test:
//!
//! * [`layout`] — which bit is which, as data.
//! * [`report`] — bytes to [`ControllerState`], a pure function.
//! * [`gesture`] — two-thumb pan and scale, a pure state machine.
//! * [`press`] — the pads' clicks: one pressed a mouse button, both a gesture. Also pure.
//! * [`scroll`] — an absolute pad read as a wheel, including what to do about the thumb
//!   leaving it. Also a pure state machine.
//! * [`steady`] — a resting thumb's wander kept off the pointer and the page. Also pure.
//! * [`menu_wheel`] — an open menu's list turned a row a step by a pad or the phone's touch
//!   area, gliding on after a flick. Also pure.
//! * [`touchpad`] — a PlayStation pad's touchpad as the pointer, moved by the thumb's travel. Pure.
//! * [`trigger`] — an analogue trigger read as a button.
//! * [`takeover`] — the feature reports that claim the device. The only part that must talk
//!   to a real controller.
//! * [`handed`] — the pads an app reads and hands over, where the room cannot: Android and the Mac.
//! * [`touch`] — a touchscreen, via evdev. The one device here the kernel already decodes
//!   properly, and the only one found by capability rather than by vendor id.
//!
//! [`DeckController`] is the thin layer that joins them to a file descriptor.

use std::time::Duration;

use spatiand_hmd::hid::{self, HidDevice};

pub mod gamepad;
pub mod gesture;
pub mod handed;
pub mod haptics;
pub mod layout;
pub mod menu_wheel;
pub mod pad_press;
pub mod phone;
pub mod press;
pub mod report;
pub mod scroll;
#[cfg(test)]
mod scroll_trace;
pub mod steady;
pub mod takeover;
pub mod touch;
pub mod touchpad;
pub mod trigger;
/// The one gamepad an application sees. It lives in `spatiand-pad`, because the remote host
/// creates the same device and has nothing else in this crate to do with.
pub use spatiand_pad as virtual_pad;

pub use gesture::{GestureDelta, TwoPadGesture};
pub use haptics::{Feel, Pad as HapticPad};
pub use layout::{Confidence, Control};
pub use menu_wheel::MenuWheel;
pub use pad_press::{PadPress, PressReader};
pub use press::{MouseButtons, PadClicks, Pressed, Sweep};
pub use report::{Buttons, ControllerState, Pad};
pub use scroll::{PadScroll, Rails, Scroll, ScrollSpread};
pub use steady::SteadyPad;
pub use touch::{Contact, TouchEvent, Touchscreen};
pub use touchpad::{RoomPads, ThumbTravel};
pub use trigger::{PointerTriggers, Pull, Trigger, TriggerClicks};

/// Valve's vendor/product for the Deck's built-in controls.
/// Whether this crate already reads a device, so nothing else should.
///
/// Asked by the compositor before it hands a device to libinput. The Deck's controller and its
/// touchscreen are both read here, straight from the kernel, because neither gives libinput
/// what a spatial session needs — absolute pad coordinates and pressure in one case, raw
/// contacts in the other.
///
/// Reading them twice is not merely wasteful, it is wrong. The controller also presents itself
/// as an ordinary mouse, so a thumb resting on the right pad arrived a second time as pointer
/// motion and dragged the mouse cursor around — a cursor the buddy had not touched.
///
/// Lives here rather than in the compositor because the identifiers are this crate's business:
/// it is the one that knows what a Steam Deck's input devices are.
pub fn already_read_here(vendor: u16, product: u16) -> bool {
    match (vendor, product) {
        (VALVE_VID, DECK_PID) => true,
        // The Deck's touchscreen, read by `crate::touch`.
        (TOUCH_VID, TOUCH_PID) => true,
        // A PlayStation pad's touchpad, read by `crate::gamepad` as a trackpad. libinput would
        // otherwise also make it a mouse, and one thumb would move two pointers.
        //
        // **Of Sony's things only the pads.** All of Sony's were left out here, and the buttons on
        // a pair of its headphones come as a keyboard's keys from a device of Sony's: play and
        // pause did nothing in the room. (A pad with a touchpad that is not in the list is taken
        // for ourselves as it is opened, `EVIOCGRAB`, and libinput hears nothing of it either.)
        (SONY_VID, product) => SONY_PADS.contains(&product),
        _ => false,
    }
}

const VALVE_VID: u16 = 0x28DE;
const SONY_VID: u16 = 0x054C;
/// The PlayStation's pads: DualShock 3, DualShock 4 (two makes, and its USB dongle, and the clones'
/// number), DualSense, DualSense Edge.
const SONY_PADS: [u16; 7] = [0x0268, 0x05C4, 0x09CC, 0x0BA0, 0x081F, 0x0CE6, 0x0DF2];
const DECK_PID: u16 = 0x1205;
/// The Deck's built-in touchscreen, from its own report descriptor.
const TOUCH_VID: u16 = 0x2808;
const TOUCH_PID: u16 = 0x1015;
/// The vendor interface. Match on this rather than a node number: `/dev/hidrawN` numbering
/// is not stable across boots or across which USB devices enumerate first.
const VENDOR_INTERFACE: u8 = 2;

/// Reports arrive at ~250 Hz. A slow frame leaves a backlog, and an unbounded drain would let
/// that backlog stall the render loop, so each poll takes at most this many.
const MAX_REPORTS_PER_POLL: usize = 64;

/// The Deck's own controls.
pub struct DeckController {
    device: HidDevice,
    buf: [u8; report::REPORT_LEN],
    state: ControllerState,
    /// Button field as of the last report *seen*, not the last frame. Edges are computed
    /// against this incrementally so that a button pressed and released inside a single
    /// polling batch is still reported — at 250 Hz a firm tap easily fits in one frame.
    last_buttons: Buttons,
    pressed_this_frame: Vec<Control>,
    released_this_frame: Vec<Control>,
    warned_about_steam: bool,
}

impl DeckController {
    /// Open the controller, or `None` if it is not present or not permitted.
    ///
    /// Permission is the likely failure: the hidraw ACL exists only for the active seat0
    /// session, so outside one this needs the udev rule from `tools/install-udev-rules.sh`.
    pub fn open() -> Option<Self> {
        // Claiming the controller reconfigures it, and that reconfiguration outlives us. Under
        // a desktop that is still running Steam -- the nested development case -- it takes the
        // pads away from whoever is using them and leaves them inert until restored. So there
        // is a way to say "look, do not touch".
        if std::env::var("SPATIAND_INPUT").as_deref() == Ok("off") {
            log::info!("SPATIAND_INPUT=off — not opening the controller");
            return None;
        }
        let node = hid::find(VALVE_VID, DECK_PID, VENDOR_INTERFACE)?;
        let device = match HidDevice::open(&node) {
            Ok(d) => d,
            Err(e) => {
                log::warn!(
                    "found the controller at {} but could not open it: {e}",
                    node.path.display()
                );
                log::warn!("  if this is permissions, run: sudo tools/install-udev-rules.sh");
                return None;
            }
        };
        log::info!("controller: {}", node.path.display());

        // Claim it before reading. Left alone the pads emulate a mouse and report nothing
        // absolute, so the pointer would have no input and the cause would not be obvious.
        if let Err(e) = takeover::take(&device) {
            log::warn!("could not reconfigure the controller ({e}); pads may be unusable");
        }

        Some(Self::reading(device))
    }

    fn reading(device: HidDevice) -> Self {
        Self {
            device,
            buf: [0u8; report::REPORT_LEN],
            state: ControllerState::default(),
            last_buttons: Buttons::default(),
            pressed_this_frame: Vec::new(),
            released_this_frame: Vec::new(),
            warned_about_steam: false,
        }
    }

    /// Drain pending reports into the current state. Call once per frame.
    pub fn poll(&mut self) {
        self.pressed_this_frame.clear();
        self.released_this_frame.clear();
        for _ in 0..MAX_REPORTS_PER_POLL {
            match self.device.read_report(&mut self.buf, Duration::ZERO) {
                Ok(Some(n)) => {
                    let Some(state) = ControllerState::parse(&self.buf[..n]) else {
                        // Not an input report — a reply to one of our feature writes, most
                        // likely. Decoding it as input would produce a burst of phantom
                        // presses at exactly the moment the shell starts.
                        continue;
                    };
                    for control in state.buttons.pressed_since(self.last_buttons) {
                        self.pressed_this_frame.push(control);
                    }
                    // Gathered the same way and for the same reason: a button that goes down
                    // and up inside one frame's worth of reports leaves no trace in the level,
                    // and something that forwards key presses has to let go of them.
                    for control in state.buttons.released_since(self.last_buttons) {
                        self.released_this_frame.push(control);
                    }
                    self.last_buttons = state.buttons;
                    self.state = state;
                }
                Ok(None) => break,
                Err(e) => {
                    self.let_go(&e);
                    break;
                }
            }
        }

        if self.state.looks_silenced() && !self.warned_about_steam {
            self.warned_about_steam = true;
            log::warn!("the controller is reporting all-zero input with a live sequence counter");
            log::warn!("  Steam is probably still running and holding the device; stop it");
        }
    }

    /// The controller cannot be read: everything it held is let go of.
    ///
    /// It was left as it last read, and a stick or a button held as it went was held for the rest
    /// of the session: a menu ran on by itself, a game walked into a wall.
    fn let_go(&mut self, why: &spatiand_hmd::HmdError) {
        if self.state == ControllerState::default() {
            return;
        }
        log::warn!("the controller cannot be read ({why}); what it held is let go of");
        self.released_this_frame.extend(Buttons::default().released_since(self.last_buttons));
        self.last_buttons = Buttons::default();
        self.state = ControllerState::default();
    }

    /// Everything the controller currently reads.
    pub fn state(&self) -> &ControllerState {
        &self.state
    }

    /// Controls that went down since the last [`DeckController::poll`].
    pub fn pressed(&self) -> &[Control] {
        &self.pressed_this_frame
    }

    /// Controls that came back up since the last [`DeckController::poll`].
    pub fn released(&self) -> &[Control] {
        &self.released_this_frame
    }

    pub fn just_pressed(&self, control: Control) -> bool {
        self.pressed_this_frame.contains(&control)
    }

    /// Did *any* button go down this frame?
    ///
    /// Used by the waiting screen, where offering one specific button would be worse than
    /// offering all of them.
    pub fn any_pressed(&self) -> bool {
        !self.pressed_this_frame.is_empty()
    }

    /// Buzz one of the pads.
    ///
    /// Best-effort. Haptics stopping is a degraded session, not a broken one, so a failure
    /// here is a debug line rather than something a caller has to handle.
    pub fn pulse(&self, pad: haptics::Pad, feel: haptics::Feel) {
        if let Err(e) = haptics::pulse(&self.device, pad, feel) {
            log::debug!("haptic pulse failed: {e}");
        }
    }

    /// Run the body motors, as a game's rumble asks. `(0, 0)` stops them.
    pub fn rumble(&self, strong: u16, weak: u16) {
        if let Err(e) = haptics::rumble(&self.device, strong, weak) {
            log::debug!("rumble failed: {e}");
        }
    }
}

impl Drop for DeckController {
    /// Hand the controller back.
    ///
    /// These settings outlive the process. Leaving the pads in absolute mode means the
    /// desktop's mouse stops working after Spatiand exits, which presents as Spatiand having
    /// broken the machine rather than as a missing teardown.
    fn drop(&mut self) {
        takeover::release(&self.device);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vendor_interface_is_the_one_the_docs_name() {
        // Interface 2 is the vendor one; 0 and 1 are the emulated keyboard and mouse, which
        // carry none of the fields a 3D pointer needs.
        assert_eq!(VENDOR_INTERFACE, 2);
    }

    /// A terminal's two ends in the place of the controller: what is written at the one is read at
    /// the other, which hears that the one has gone as a hidraw node does.
    fn stand_in() -> (std::fs::File, HidDevice) {
        use std::os::fd::FromRawFd;
        let (mut there, mut here) = (0, 0);
        let mut name = [0 as libc::c_char; 64];
        unsafe {
            let mut raw: libc::termios = std::mem::zeroed();
            libc::cfmakeraw(&mut raw);
            assert_eq!(libc::openpty(&mut there, &mut here, name.as_mut_ptr(), &raw, std::ptr::null()), 0);
            let path = std::ffi::CStr::from_ptr(name.as_ptr()).to_str().unwrap().into();
            let node = hid::HidNode { path, vid: 0, pid: 0, interface: 0, device: String::new() };
            let device = HidDevice::open(&node).unwrap();
            libc::close(here);
            (std::fs::File::from_raw_fd(there), device)
        }
    }

    #[test]
    fn a_controller_that_goes_lets_go_of_everything() {
        use std::io::Write;
        let (mut there, device) = stand_in();
        let mut c = DeckController::reading(device);
        let mut report = [0u8; report::REPORT_LEN];
        report[..4].copy_from_slice(&report::REPORT_HEADER);
        report[4] = 1;
        report[8] = 1 << Control::A.bit().unwrap();
        report[48..50].copy_from_slice(&i16::MAX.to_le_bytes());
        there.write_all(&report).unwrap();
        c.poll();
        assert!(c.state().buttons.is_down(Control::A) && c.state().left_stick.0 > 0.99);
        c.poll();
        assert!(c.state().buttons.is_down(Control::A), "held, with nothing new said");
        drop(there);
        c.poll();
        assert_eq!(*c.state(), ControllerState::default());
        assert_eq!(c.released(), [Control::A]);
        c.poll();
        assert!(c.released().is_empty(), "once");
    }

    #[test]
    fn the_keys_of_sonys_headphones_are_somebodys() {
        // A DualShock 4, a DualSense, and the Deck's own.
        for (vendor, product) in [(0x054C, 0x09CC), (0x054C, 0x0CE6), (0x28DE, 0x1205), (0x2808, 0x1015)] {
            assert!(already_read_here(vendor, product), "{vendor:04x}:{product:04x}");
        }
        // WH-1000XM4: BlueZ makes an input device of its play, pause and skip, with its numbers.
        assert!(!already_read_here(0x054C, 0x0D58), "nothing reads its play and pause");
    }

    #[test]
    fn the_poll_bound_covers_a_full_frame_at_report_rate() {
        // 250 Hz into a 72 Hz render loop is ~3.5 reports a frame; the bound has to leave
        // enough headroom that a slow frame catches up rather than falling permanently behind.
        assert!(MAX_REPORTS_PER_POLL >= 250 / 72 * 4);
    }
}
