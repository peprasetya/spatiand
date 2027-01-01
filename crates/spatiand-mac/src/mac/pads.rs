//! Game controllers on the Mac: whatever `GameController` calls one.
//!
//! On the Deck, `spatiand_input::gamepad` reads pads from `/dev/input` itself; a Mac has no such
//! thing. So the app hands over what macOS says -- buttons, sticks, a DualShock's touchpad and
//! gyro -- and this keeps each pad's `GamepadState` in `spatiand_input::handed`,
//! where the Deck's `Controls` finds it. From there a pad is the Deck's: its home button is
//! STEAM, its D-pad and face buttons work the menus, its touchpad is the right trackpad, and a
//! remote game is played with it through the layout. The same shape as Android's `pads.rs`.

use std::sync::atomic::{AtomicU32, Ordering};

use spatiand_input::gamepad::{GamepadState, Touchpad};
use spatiand_input::handed::pads;

/// A pad's buttons, in the order of the bits the app sends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(i32)]
pub enum Button {
    A = 0,
    B,
    X,
    Y,
    L1,
    R1,
    L2,
    R2,
    Select,
    Start,
    Guide,
    LeftStick,
    RightStick,
    Up,
    Down,
    Left,
    Right,
}

const BUTTONS: [Button; 17] = [
    Button::A,
    Button::B,
    Button::X,
    Button::Y,
    Button::L1,
    Button::R1,
    Button::L2,
    Button::R2,
    Button::Select,
    Button::Start,
    Button::Guide,
    Button::LeftStick,
    Button::RightStick,
    Button::Up,
    Button::Down,
    Button::Left,
    Button::Right,
];

/// A button going down or up.
pub fn button(id: i32, code: i32, down: bool) {
    pads().button(id, code, down, set_button);
}

/// Once a frame, after the pads were read: see `spatiand_input::handed`.
pub fn settle() {
    pads().settle(set_button);
}

fn set_button(p: &mut GamepadState, code: i32, down: bool) -> bool {
    let Some(button) = BUTTONS.get(code.max(0) as usize).copied() else { return false };
    match button {
        Button::A => p.a = down,
        Button::B => p.b = down,
        Button::X => p.x = down,
        Button::Y => p.y = down,
        Button::L1 => p.l1 = down,
        Button::R1 => p.r1 = down,
        Button::L2 => p.l2 = down,
        Button::R2 => p.r2 = down,
        Button::Select => p.select = down,
        Button::Start => p.start = down,
        Button::Guide => p.guide = down,
        Button::LeftStick => p.left_stick_click = down,
        Button::RightStick => p.right_stick_click = down,
        Button::Up => p.up = down,
        Button::Down => p.down = down,
        Button::Left => p.left = down,
        Button::Right => p.right = down,
    }
    true
}

/// Sticks −1..1 with +y up, triggers 0..1: as `GameController` scales them.
pub fn axes(id: i32, lx: f32, ly: f32, rx: f32, ry: f32, lt: f32, rt: f32) {
    pads().with(id, |p| {
        p.left_stick = (lx, ly);
        p.right_stick = (rx, ry);
        p.left_trigger = lt;
        p.right_trigger = rt;
        p.pulls |= lt > 0.0 || rt > 0.0;
    });
}

/// The pad's touchpad, −1..1 with +y up.
pub fn touch(id: i32, x: f32, y: f32, touched: bool, clicked: bool) {
    pads().with(id, |p| p.touchpad = Some(Touchpad { x, y, touched, clicked }));
}

/// The pad's gyro, degrees a second about its X (pitch), Y (yaw) and Z (roll) axes.
pub fn gyro(id: i32, x: f32, y: f32, z: f32) {
    pads().with(id, |p| p.gyro = Some([x, y, z]));
}

pub fn gone(id: i32) {
    pads().gone(id);
}

/// What a game asked the motors to do, strong and weak, for the app to play on the pad.
static RUMBLE: AtomicU32 = AtomicU32::new(0);
static RUMBLE_NEW: AtomicU32 = AtomicU32::new(0);

pub fn set_rumble(strong: u16, weak: u16) {
    RUMBLE.store(((strong as u32) << 16) | weak as u32, Ordering::Relaxed);
    RUMBLE_NEW.store(1, Ordering::Relaxed);
}

/// The rumble asked for since the last look, packed strong << 16 | weak, or −1 for none.
pub fn take_rumble() -> i64 {
    if RUMBLE_NEW.swap(0, Ordering::Relaxed) == 0 {
        return -1;
    }
    RUMBLE.load(Ordering::Relaxed) as i64
}
