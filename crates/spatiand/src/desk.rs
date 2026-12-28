//! A keyboard and a mouse, for when somebody has plugged one in.
//!
//! The Deck's own controller and its touchscreen are read directly, each by the one piece of
//! code that understands that device. Everything else a person might connect — a USB keyboard,
//! a Bluetooth keyboard with a trackpad built into it, a mouse — arrives through libinput,
//! which is the library that knows what all of those are.
//!
//! Until this existed, none of them did anything at all. A Bluetooth keyboard would pair, show
//! as connected, and type into nothing.
//!
//! ## The mouse is a third pointer, not a different kind of thing
//!
//! A pad reports where a thumb is, from -1 to 1 across its surface, and that becomes a ray
//! through the head's orientation. A mouse reports how far it has moved since last time and
//! nothing about where it is, so the position has to be kept here — but once it is, it is the
//! same -1 to 1 and makes the same ray by the same function. The cursor therefore sits in
//! front of the buddy and turns with them, which is what a pointer that lives on a screen
//! does, and matches the two the pads already draw.
//!
//! It fades when it has not moved. A cursor parked in the middle of the view is in the way of
//! everything behind it, and a mouse that has not been touched for a while is one nobody is
//! using.

use std::os::unix::io::OwnedFd;
use std::path::Path;
use std::time::{Duration, Instant};

use libinput::Device as LibinputDevice;
use smithay::backend::libinput::LibinputSessionInterface;
use smithay::backend::session::libseat::LibSeatSession;
use smithay::backend::session::Session;
use smithay::reexports::input as libinput;

/// How far a mouse must travel to cross the view, in libinput's units.
///
/// Roughly one average mousemat. The pads are absolute and a mouse is not, so this is the one
/// number that decides how a mouse *feels*, and it is deliberately generous: a headset's field
/// of view is narrow, and a pointer that crosses it in a flick cannot be aimed.
const ACROSS_THE_VIEW: f64 = 900.0;

/// How long the cursor stays fully visible after the last movement.
const LINGER: Duration = Duration::from_millis(1800);

/// How long it then takes to fade away.
const FADE: Duration = Duration::from_millis(600);

/// `KEY_POWER`, from `linux/input-event-codes.h`.
const KEY_POWER: u32 = 116;

/// What the kernel calls the two ACPI power-button devices.
///
/// On a Steam Deck the button is reported three times: by these two, which send the key down
/// and up in the same instant whatever the finger does, and by the embedded controller's
/// keyboard, which sends them when the button actually goes down and comes up. Only the last
/// can tell a tap from a hold, so these are not passed on -- SteamOS's own power daemon marks
/// them `STEAMOS_POWER_BUTTON_IGNORE` for the same reason.
const ACPI_POWER_BUTTON: &str = "Power Button";

/// What a key or a button did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DeskEvent {
    /// A key went down or came up, as an evdev code.
    Key { code: u32, pressed: bool },
    /// The machine's power button went down or came up, with its real timing. See
    /// [`KEY_POWER`] for which device that comes from.
    Power { pressed: bool },
    /// A mouse button went down or came up, as an evdev button code.
    Button { code: u32, pressed: bool },
    /// The wheel turned. Positive is away from the hand.
    Scroll { dx: f64, dy: f64 },
}

/// **A mouse's left button is the right pad's click**, wherever its cursor is: on a window's
/// content, on its bar, its edges and its buttons, on a card, a key of the room's keyboard, a row
/// of a menu. So where the mouse has the pointer it is handed to the room as a thumb on the right
/// pad ([`Self::frame`]), as a PlayStation pad's touchpad is, and what a press does is written once.
///
/// It was sent to the window under the cursor and that was all: nothing could be dragged,
/// closed, resized or chosen in a menu with a mouse, nor an application's own menu put away.
#[derive(Debug, Default)]
pub struct MouseHand {
    /// The button's comings and goings not yet told, one to a frame: a click made between two
    /// frames is a press in one and its release in the next.
    owed: std::collections::VecDeque<bool>,
    down: bool,
    /// The press was a menu's -- it began in one, or was held as one opened -- and is nobody's
    /// after it: the row it chose closes the menu before the button is up.
    spent: bool,
}

impl MouseHand {
    /// Once a frame: this frame's events, of which the left button's are taken; where the
    /// `cursor` is, if it is seen; whether a thumb is on a pad; and whether a menu has the
    /// pointer. Says the pad the mouse is, while the pointer is the mouse's: a thumb on a pad
    /// comes before a cursor that only lingers, and a mouse that is pressed before a thumb that
    /// only rests.
    pub fn frame(&mut self, events: &mut Vec<DeskEvent>, cursor: Option<(f32, f32, f32)>, thumb: bool, menu: bool) -> Option<spatiand_input::Pad> {
        events.retain(|event| match event {
            DeskEvent::Button { code: crate::pointer::BTN_LEFT, pressed } => {
                self.owed.push_back(*pressed);
                false
            }
            _ => true,
        });
        let was = self.down;
        self.down = self.owed.pop_front().unwrap_or(was);
        self.spent = self.down && (self.spent || menu);
        let (x, y, _) = cursor.filter(|_| self.down || was || !thumb)?;
        Some(spatiand_input::Pad { x, y, touched: true, clicked: self.down, pressure: 0 })
    }

    /// Whether the button presses the room and its windows now: held, and not a menu's.
    pub fn presses(&self) -> bool {
        self.down && !self.spent
    }
}

/// Every keyboard and mouse on the machine.
pub struct Desk {
    context: libinput::Libinput,
    /// Where the cursor is, in the same -1..1 the pads report.
    x: f64,
    y: f64,
    moved: Option<Instant>,
    /// Buttons held: the cursor of a mouse held still, dragging something, does not fade.
    held: Vec<u32>,
}

impl Desk {
    /// Open every input device this seat has.
    ///
    /// `None` if libinput cannot be reached at all, which is a session with no keyboard rather
    /// than no session — so it is a warning and nothing more.
    pub fn new(session: &LibSeatSession, reserved: Vec<std::path::PathBuf>) -> Option<Desk> {
        for path in &reserved {
            log::info!("libinput will not be offered {}", path.display());
        }
        let mut context = libinput::Libinput::new_with_udev(OnlyWhatWeDoNotRead {
            session: LibinputSessionInterface::from(session.clone()),
            reserved,
        });
        if context.udev_assign_seat(&session.seat()).is_err() {
            log::warn!("no keyboard or mouse: this seat has no input devices we can open");
            return None;
        }
        log::info!("watching for keyboards and mice on seat {}", session.seat());
        Some(Desk {
            context,
            x: 0.0,
            y: 0.0,
            moved: None,
            held: Vec::new(),
        })
    }

    /// Where the cursor is, from -1 to 1, or `None` if it has faded away.
    ///
    /// Faded rather than hidden outright, so that a cursor which is about to be wanted again
    /// does not blink back into existence — and one nobody is using stops covering whatever is
    /// behind it.
    pub fn cursor(&self) -> Option<(f32, f32, f32)> {
        let since = self.moved?.elapsed();
        let alpha = if since < LINGER || !self.held.is_empty() {
            1.0
        } else {
            let fading = (since - LINGER).as_secs_f32() / FADE.as_secs_f32();
            1.0 - fading.clamp(0.0, 1.0)
        };
        (alpha > 0.0).then_some((self.x as f32, self.y as f32, alpha))
    }

    /// When a mouse was last moved, pressed or turned.
    pub fn moved(&self) -> Option<Instant> {
        self.moved
    }

    /// Read everything that has happened since the last frame.
    pub fn poll(&mut self) -> Vec<DeskEvent> {
        use libinput::event::keyboard::KeyboardEventTrait;
        use libinput::event::pointer::ButtonState;
        use libinput::event::{Event, EventTrait, PointerEvent};

        let mut out = Vec::new();
        if self.context.dispatch().is_err() {
            return out;
        }
        while let Some(event) = self.context.next() {
            // Devices we read ourselves were never opened -- see `OnlyWhatWeDoNotRead` -- so
            // anything arriving here is something nobody else is listening to. The check stays
            // as a belt to that brace, since the cost is one comparison.
            if let Event::Device(libinput::event::DeviceEvent::Added(added)) = &event {
                log::info!("libinput: {}", added.device().name());
            }
            if ours(&event.device()) {
                continue;
            }
            match event {
                Event::Keyboard(k) => {
                    let pressed = matches!(
                        k.key_state(),
                        libinput::event::keyboard::KeyState::Pressed
                    );
                    // The machine's, not an application's: it never reaches the focused
                    // window, whichever device it came from.
                    if k.key() == KEY_POWER {
                        if k.device().name() != ACPI_POWER_BUTTON {
                            out.push(DeskEvent::Power { pressed });
                        }
                        continue;
                    }
                    out.push(DeskEvent::Key {
                        code: k.key(),
                        pressed,
                    });
                }
                Event::Pointer(PointerEvent::Motion(m)) => {
                    // Relative, so it is accumulated here. Clamped rather than wrapped: a
                    // pointer that reappears on the other side of the view is lost.
                    self.x = (self.x + m.dx() / ACROSS_THE_VIEW).clamp(-1.0, 1.0);
                    // Inverted, because the two conventions disagree. A mouse reports the way
                    // a screen is measured -- down is positive -- and the pads report the way
                    // the world is -- up is positive. Passing one straight into the other sent
                    // the cursor the wrong way vertically and the right way horizontally,
                    // which is the signature of exactly this.
                    self.y = (self.y - m.dy() / ACROSS_THE_VIEW).clamp(-1.0, 1.0);
                    self.moved = Some(Instant::now());
                }
                Event::Pointer(PointerEvent::Button(b)) => {
                    self.moved = Some(Instant::now());
                    let (code, pressed) = (b.button(), matches!(b.button_state(), ButtonState::Pressed));
                    self.held.retain(|held| *held != code);
                    if pressed {
                        self.held.push(code);
                    }
                    out.push(DeskEvent::Button { code, pressed });
                }
                Event::Pointer(PointerEvent::ScrollWheel(s)) => {
                    self.moved = Some(Instant::now());
                    out.push(scroll_of(&s));
                }
                Event::Pointer(PointerEvent::ScrollFinger(s)) => {
                    self.moved = Some(Instant::now());
                    out.push(scroll_of(&s));
                }
                Event::Pointer(PointerEvent::ScrollContinuous(s)) => {
                    self.moved = Some(Instant::now());
                    out.push(scroll_of(&s));
                }
                _ => {}
            }
        }
        out
    }
}

/// Is this a device another part of Spatiand already reads?
fn ours(device: &LibinputDevice) -> bool {
    spatiand_input::already_read_here(device.id_vendor() as u16, device.id_product() as u16)
}

/// Hands libinput every device except the ones Spatiand reads for itself.
///
/// Refusing to *open* them is the only thing that works, and it took two attempts to get here.
/// Dropping their events still left libinput holding the device open. Switching them off with
/// `send_events` was worse: libinput closes a disabled device, and a close goes back through
/// the session, which revokes the file descriptor for that device — the one our own reader was
/// still using. The touchscreen went dead the moment libinput noticed it.
///
/// So the refusal happens at the door. libinput asks the session to open a path, this says no,
/// and libinput never adds the device at all.
struct OnlyWhatWeDoNotRead {
    session: LibinputSessionInterface<LibSeatSession>,
    /// Exact device nodes this session has already opened for itself.
    ///
    /// By path rather than by identity, because identity did not work: deriving a vendor and
    /// product from the path through sysfs looked correct, matched nothing, and the only
    /// symptom was a touchscreen that stopped responding. A path we are already holding is not
    /// a guess about anything.
    reserved: Vec<std::path::PathBuf>,
}

impl libinput::LibinputInterface for OnlyWhatWeDoNotRead {
    fn open_restricted(&mut self, path: &Path, flags: i32) -> Result<OwnedFd, i32> {
        // Two ways of knowing, because they cover different devices. A node this session has
        // already opened is known by its path, which is a fact rather than an inference; the
        // controller is opened through hidraw and has no evdev path to compare, so it is known
        // by what it is.
        let ours = self.reserved.iter().any(|held| held == path)
            || identity_of(path).is_some_and(|(v, p)| spatiand_input::already_read_here(v, p));
        if ours {
            log::info!(
                "libinput: not opening {}; spatiand reads it directly",
                path.display()
            );
            // Not an error anyone should act on -- it is a decision. libinput treats it as a
            // device it cannot have and moves on.
            return Err(libc::ENODEV);
        }
        self.session.open_restricted(path, flags)
    }

    fn close_restricted(&mut self, fd: OwnedFd) {
        self.session.close_restricted(fd)
    }
}

/// The vendor and product of the device behind an input node.
///
/// Read from sysfs, because the path is all libinput gives us and the decision has to be made
/// before the device is open. `/dev/input/event8` becomes
/// `/sys/class/input/event8/device/id/{vendor,product}`, which are four hex digits each.
fn identity_of(path: &Path) -> Option<(u16, u16)> {
    let node = path.file_name()?.to_str()?;
    let base = format!("/sys/class/input/{node}/device/id");
    let read = |what: &str| {
        std::fs::read_to_string(format!("{base}/{what}"))
            .ok()
            .and_then(|s| u16::from_str_radix(s.trim(), 16).ok())
    };
    Some((read("vendor")?, read("product")?))
}

fn scroll_of<E: libinput::event::pointer::PointerScrollEvent>(event: &E) -> DeskEvent {
    use libinput::event::pointer::Axis;
    DeskEvent::Scroll {
        dx: event.scroll_value(Axis::Horizontal),
        dy: event.scroll_value(Axis::Vertical),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mouse_that_has_never_moved_has_no_cursor() {
        // Nothing should be drawn in front of somebody who has not touched a mouse, and on
        // this machine most sessions never will.
        let desk = Desk {
            context: unsafe { std::mem::zeroed() },
            x: 0.0,
            y: 0.0,
            moved: None,
            held: Vec::new(),
        };
        assert_eq!(desk.cursor(), None);
        // Never dropped: the zeroed context is not a real one.
        std::mem::forget(desk);
    }

    #[test]
    fn the_cursor_is_solid_then_fades_then_goes() {
        let at = |ago: Duration| {
            let desk = Desk {
                context: unsafe { std::mem::zeroed() },
                x: 0.25,
                y: -0.5,
                moved: Some(Instant::now() - ago),
                held: Vec::new(),
            };
            let seen = desk.cursor();
            std::mem::forget(desk);
            seen
        };
        assert_eq!(at(Duration::from_millis(0)).map(|c| c.2), Some(1.0));
        let midway = at(LINGER + FADE / 2).expect("still on its way out");
        assert!(midway.2 > 0.2 && midway.2 < 0.8, "alpha was {}", midway.2);
        assert_eq!(at(LINGER + FADE + Duration::from_millis(50)), None);
        // And it is where it was left, whatever it is doing.
        assert_eq!(at(Duration::ZERO).map(|c| (c.0, c.1)), Some((0.25, -0.5)));
    }

    const LEFT: u32 = crate::pointer::BTN_LEFT;

    fn button(pressed: bool) -> DeskEvent {
        DeskEvent::Button { code: LEFT, pressed }
    }

    /// The left button's press by a mouse at rest on something of the room's, frame by frame, as
    /// the room's loop reads it: `(the pad is clicked, for a menu; the room is pressed)`.
    fn run(hand: &mut MouseHand, events: &[DeskEvent], thumb: bool, menu: bool) -> Option<(bool, bool)> {
        let mut events = events.to_vec();
        let pad = hand.frame(&mut events, Some((0.25, -0.5, 1.0)), thumb, menu);
        assert!(!events.iter().any(|e| matches!(e, DeskEvent::Button { code: LEFT, .. })), "told twice");
        pad.map(|pad| {
            assert_eq!((pad.x, pad.y, pad.touched), (0.25, -0.5, true));
            (pad.clicked, hand.presses())
        })
    }

    #[test]
    fn a_mouses_left_button_is_the_right_pads_click() {
        let mut hand = MouseHand::default();
        assert_eq!(run(&mut hand, &[], false, false), Some((false, false)));
        assert_eq!(run(&mut hand, &[button(true)], false, false), Some((true, true)));
        assert_eq!(run(&mut hand, &[], false, false), Some((true, true)), "held, for a drag");
        assert_eq!(run(&mut hand, &[button(false)], false, false), Some((false, false)));
        // The other buttons and the wheel stay where they were, for the window under the cursor.
        let mut others = vec![DeskEvent::Button { code: crate::pointer::BTN_RIGHT, pressed: true }, DeskEvent::Scroll { dx: 0.0, dy: 15.0 }];
        hand.frame(&mut others, None, false, false);
        assert_eq!(others.len(), 2);
    }

    #[test]
    fn a_click_between_two_frames_is_a_press_and_then_its_release() {
        let mut hand = MouseHand::default();
        let twice = [button(true), button(false), button(true), button(false)];
        let seen: Vec<bool> = (0..5).map(|n| run(&mut hand, if n == 0 { &twice } else { &[] }, false, false).unwrap().1).collect();
        assert_eq!(seen, [true, false, true, false, false]);
    }

    #[test]
    fn the_press_that_chose_a_menus_row_does_not_press_what_is_behind_it() {
        let mut hand = MouseHand::default();
        assert_eq!(run(&mut hand, &[button(true)], false, true), Some((true, false)), "the menu's");
        // The row has closed the menu, and the button is still down.
        assert_eq!(run(&mut hand, &[], false, false), Some((true, false)));
        assert_eq!(run(&mut hand, &[button(false)], false, false), Some((false, false)));
        assert_eq!(run(&mut hand, &[button(true)], false, false), Some((true, true)));
        // And what was held as a menu opened is let go of for good.
        assert_eq!(run(&mut hand, &[], false, true), Some((true, false)));
        assert_eq!(run(&mut hand, &[], false, false), Some((true, false)));
    }

    #[test]
    fn a_thumb_on_a_pad_has_the_pointer_until_the_mouse_is_pressed() {
        let mut hand = MouseHand::default();
        assert_eq!(run(&mut hand, &[], true, false), None, "the cursor only lingers");
        assert_eq!(run(&mut hand, &[button(true)], true, false), Some((true, true)));
        // Its release is told as the mouse's too, and then the thumb has it back.
        assert_eq!(run(&mut hand, &[button(false)], true, false), Some((false, false)));
        assert_eq!(run(&mut hand, &[], true, false), None);
    }

    #[test]
    fn the_cursor_of_a_mouse_held_down_does_not_fade() {
        let desk = Desk {
            context: unsafe { std::mem::zeroed() },
            x: 0.0,
            y: 0.0,
            moved: Some(Instant::now() - LINGER - FADE * 2),
            held: vec![LEFT],
        };
        let seen = desk.cursor();
        std::mem::forget(desk);
        assert_eq!(seen.map(|c| c.2), Some(1.0), "a window held by its bar, the hand resting");
    }
}
