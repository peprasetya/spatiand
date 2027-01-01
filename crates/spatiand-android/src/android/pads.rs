//! Gamepads on Android: a DualShock 4 or anything else Android calls a gamepad.
//!
//! On the Deck, `spatiand_input::gamepad` reads pads from `/dev/input` itself; an Android app
//! may not. So the app hands over what Android's `InputDevice` events say -- buttons, sticks,
//! the touchpad through pointer capture, the gyro through the device's own sensors -- and this
//! keeps each pad's `GamepadState` in `spatiand_input::handed`, where the Deck's
//! `Controls` finds it beside any it read itself. From there a pad is the Deck's: its home
//! button is STEAM, its D-pad and face buttons work the menus, its touchpad is the right
//! trackpad, and a remote game is played with it through the layout.

use std::sync::Mutex;

use spatiand_input::gamepad::{GamepadState, Touchpad};
use spatiand_input::handed::pads;

/// A button, by Android's `KeyEvent` code. Returns whether it is a gamepad's.
pub fn button(id: i32, code: i32, down: bool) -> bool {
    pads().button(id, code, down, set_button)
}

/// Once a frame, after the pads were read: see `spatiand_input::handed`.
pub fn settle() {
    pads().settle(set_button);
}

fn set_button(p: &mut GamepadState, code: i32, down: bool) -> bool {
    match code {
        96 => p.a = down,              // BUTTON_A: cross
        97 => p.b = down,              // BUTTON_B: circle
        99 => p.x = down,              // BUTTON_X: square
        100 => p.y = down,             // BUTTON_Y: triangle
        102 => p.l1 = down,
        103 => p.r1 = down,
        104 => p.l2 = down,
        105 => p.r2 = down,
        106 => p.left_stick_click = down,
        107 => p.right_stick_click = down,
        108 => p.start = down,         // Options
        109 => p.select = down,        // Share
        110 => p.guide = down,         // PS: STEAM
        19 => p.up = down,
        20 => p.down = down,
        21 => p.left = down,
        22 => p.right = down,
        _ => return false,
    }
    true
}

/// Sticks, triggers and the hat, as Android scales them: sticks −1..1 with +y down, triggers
/// 0..1, the hat −1, 0 or 1.
#[allow(clippy::too_many_arguments)]
pub fn axes(id: i32, lx: f32, ly: f32, rx: f32, ry: f32, lt: f32, rt: f32, hat_x: f32, hat_y: f32) {
    pads().with(id, |p| {
        p.left_stick = (lx, -ly);
        p.right_stick = (rx, -ry);
        p.left_trigger = lt;
        p.right_trigger = rt;
        p.pulls |= lt > 0.0 || rt > 0.0;
        // The DualShock's D-pad is a hat; Android also sends it as keys, which set the same.
        p.left = hat_x < -0.5;
        p.right = hat_x > 0.5;
        p.up = hat_y < -0.5;
        p.down = hat_y > 0.5;
    });
}

/// The pad's touchpad, 0..1 from its top-left, captured from Android's pointer.
pub fn touch(id: i32, x: f32, y: f32, touched: bool, clicked: bool) {
    pads().with(id, |p| {
        p.touchpad = Some(Touchpad {
            x: x * 2.0 - 1.0,
            y: 1.0 - y * 2.0,
            touched,
            clicked,
        });
    });
}

/// The pad's gyro, from its own sensor, radians a second about its three axes in the order
/// the driver gives them -- the order `spatiand_input::gamepad` reads them in on Linux.
pub fn gyro(id: i32, x: f32, y: f32, z: f32) {
    let to_degrees = 180.0 / std::f32::consts::PI;
    pads().with(id, |p| p.gyro = Some([x * to_degrees, y * to_degrees, z * to_degrees]));
}

pub fn gone(id: i32) {
    pads().gone(id);
}

/// What a game asked the motors to do, strong << 16 | weak, not yet played; and the app's thread
/// waiting for it (`MainActivity.startRumbler`), woken when it is set.
static RUMBLE: (Mutex<Option<u32>>, std::sync::Condvar) = (Mutex::new(None), std::sync::Condvar::new());

/// A game's rumble for the app to play on the pads. The newest wins: two before the app has
/// taken the first are played as the second.
pub fn set_rumble(strong: u16, weak: u16) {
    if let Ok(mut pending) = RUMBLE.0.lock() {
        *pending = Some(((strong as u32) << 16) | weak as u32);
        RUMBLE.1.notify_one();
    }
}

/// The next rumble to play, packed strong << 16 | weak, waiting with no time limit until a game
/// asks for one: the app's own thread sits here, rather than looking every 30 ms.
pub fn next_rumble() -> i64 {
    let Ok(pending) = RUMBLE.0.lock() else { return -1 };
    let Ok(mut pending) = RUMBLE.1.wait_while(pending, |p| p.is_none()) else { return -1 };
    pending.take().map_or(-1, i64::from)
}
