//! A layout, as data: what it is on disk and what the editor edits.
//!
//! Serialised to TOML, one file per application. Every setting has a default, so a file that
//! names only a mode is a complete description, and a file written by an older Spatiand still
//! loads after a setting is added.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::input::Button;
use crate::output::{Action, Direction, PadButton, Side};

/// An analogue source, which runs in a [`Mode`] rather than having a binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    LeftStick,
    RightStick,
    LeftTrigger,
    RightTrigger,
    /// The Deck's own gyro, or a Bluetooth pad's.
    Gyro,
    /// The glasses' gyro — the head, not the hands.
    GlassesGyro,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupKind {
    Stick,
    Trigger,
    Gyro,
}

impl Group {
    pub const ALL: [Group; 6] = [
        Group::LeftStick,
        Group::RightStick,
        Group::LeftTrigger,
        Group::RightTrigger,
        Group::Gyro,
        Group::GlassesGyro,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::LeftStick => "Left stick",
            Group::RightStick => "Right stick",
            Group::LeftTrigger => "Left trigger",
            Group::RightTrigger => "Right trigger",
            Group::Gyro => "Gyro",
            Group::GlassesGyro => "Glasses gyro",
        }
    }

    pub fn kind(self) -> GroupKind {
        match self {
            Group::LeftStick | Group::RightStick => GroupKind::Stick,
            Group::LeftTrigger | Group::RightTrigger => GroupKind::Trigger,
            Group::Gyro | Group::GlassesGyro => GroupKind::Gyro,
        }
    }

    /// Which hand, for the defaults that depend on it. The gyros count as right-handed: the
    /// right stick is the camera on every gamepad.
    pub fn side(self) -> Side {
        match self {
            Group::LeftStick | Group::LeftTrigger => Side::Left,
            _ => Side::Right,
        }
    }

    /// The modes that mean something for this source, in the order a picker offers them.
    pub fn modes(self) -> &'static [ModeKind] {
        match self.kind() {
            GroupKind::Stick => &[
                ModeKind::None,
                ModeKind::Joystick,
                ModeKind::Dpad,
                ModeKind::Mouse,
                ModeKind::ScrollWheel,
                ModeKind::FlickStick,
                ModeKind::RadialMenu,
            ],
            GroupKind::Trigger => &[ModeKind::None, ModeKind::Trigger, ModeKind::PointerClick],
            GroupKind::Gyro => &[ModeKind::None, ModeKind::Gyro],
        }
    }
}

/// A whole layout for one application.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Never empty; the first is where a layout starts.
    pub sets: Vec<ActionSet>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<Layer>,
}

impl Layout {
    /// What applies with this action set and these layers on, later layers winning.
    pub fn effective(&self, set: usize, layers: impl IntoIterator<Item = usize>) -> Controls {
        let mut controls = self
            .sets
            .get(set)
            .or_else(|| self.sets.first())
            .map(|s| s.controls.clone())
            .unwrap_or_default();
        for index in layers {
            if let Some(layer) = self.layers.get(index) {
                for (button, binding) in &layer.controls.buttons {
                    controls.buttons.insert(*button, binding.clone());
                }
                for (group, config) in &layer.controls.groups {
                    controls.groups.insert(*group, config.clone());
                }
            }
        }
        controls
    }

    /// Take an action set out, but the last. What switched to it does nothing any more, and what
    /// switches to one after it still does: they are known by their place, and all moved up by one
    /// -- so a button came to switch to another set than the one it was given, or to none.
    pub fn remove_set(&mut self, set: usize) {
        if self.sets.len() > 1 && set < self.sets.len() {
            self.sets.remove(set);
            self.renumber(|action| match action {
                Action::ActionSet { index } => Some((index, set)),
                _ => None,
            });
        }
    }

    /// Take a layer out, and the same of what held or toggled it and the ones after it.
    pub fn remove_layer(&mut self, layer: usize) {
        if layer < self.layers.len() {
            self.layers.remove(layer);
            self.renumber(|action| match action {
                Action::HoldLayer { index } | Action::ToggleLayer { index } => Some((index, layer)),
                _ => None,
            });
        }
    }

    /// Of every action `which` names a place in, and the place that has gone: taken out if it is
    /// that one, one less if it is after it.
    fn renumber(&mut self, which: impl Fn(&mut Action) -> Option<(&mut usize, usize)>) {
        let controls = self.sets.iter_mut().map(|s| &mut s.controls).chain(self.layers.iter_mut().map(|l| &mut l.controls));
        for controls in controls {
            controls.each_list_of_actions(&mut |actions| {
                actions.retain_mut(|action| match which(action) {
                    Some((at, gone)) if *at == gone => false,
                    Some((at, gone)) => {
                        *at -= usize::from(*at > gone);
                        true
                    }
                    None => true,
                })
            });
        }
    }

    /// Put right anything a hand-edited file could get wrong: no action sets at all, or a number
    /// that is none ([`Mode::mend_numbers`]).
    pub fn repaired(mut self) -> Self {
        if self.sets.is_empty() {
            self.sets.push(ActionSet {
                name: "Default".into(),
                controls: Controls::default(),
            });
        }
        for controls in self.sets.iter_mut().map(|s| &mut s.controls).chain(self.layers.iter_mut().map(|l| &mut l.controls)) {
            controls.groups.values_mut().flat_map(GroupConfig::modes).for_each(Mode::mend_numbers);
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionSet {
    pub name: String,
    #[serde(default)]
    pub controls: Controls,
}

/// Controls that override the action set underneath while the layer is on. Anything not named
/// here is left as the set has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub name: String,
    #[serde(default)]
    pub controls: Controls,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Controls {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub buttons: BTreeMap<Button, Binding>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<Group, GroupConfig>,
}

impl Controls {
    /// Every list of actions in them: the buttons', and those within the analogue sources' modes.
    fn each_list_of_actions(&mut self, f: &mut impl FnMut(&mut Vec<Action>)) {
        let mut of = |binding: &mut Binding| binding.activators.iter_mut().for_each(|a| f(&mut a.actions));
        self.buttons.values_mut().for_each(&mut of);
        let modes = self.groups.values_mut().flat_map(GroupConfig::modes);
        let mut items = Vec::new();
        for mode in modes {
            match mode {
                Mode::Dpad { up, down, left, right, .. } => [up, down, left, right].into_iter().for_each(&mut of),
                Mode::ScrollWheel { clockwise, counter_clockwise, .. } => [clockwise, counter_clockwise].into_iter().for_each(&mut of),
                Mode::Trigger { soft, full, .. } => [soft, full].into_iter().for_each(&mut of),
                Mode::RadialMenu { items: these, .. } => items.push(these),
                Mode::None | Mode::Joystick { .. } | Mode::Mouse { .. } | Mode::FlickStick { .. } | Mode::PointerClick | Mode::Gyro { .. } => {}
            }
        }
        items.into_iter().flatten().for_each(|item| f(&mut item.actions));
    }
}

/// What one button — or one direction of a directional pad, one pull of a trigger — does.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    #[serde(default)]
    pub activators: Vec<Activator>,
}

impl Binding {
    pub fn press(action: Action) -> Self {
        Self {
            activators: vec![Activator {
                actions: vec![action],
                ..Default::default()
            }],
        }
    }

    pub fn pad(button: PadButton) -> Self {
        Self::press(Action::Pad { button })
    }

    pub fn key(code: u16) -> Self {
        Self::press(Action::Key { code })
    }

    pub fn is_empty(&self) -> bool {
        self.activators.iter().all(|a| a.actions.is_empty())
    }

    /// One line saying what this does.
    pub fn summary(&self) -> String {
        let bound: Vec<&Activator> = self
            .activators
            .iter()
            .filter(|a| !a.actions.is_empty())
            .collect();
        let Some(first) = bound.first() else {
            return "Unbound".into();
        };
        let mut text = first.summary();
        if bound.len() > 1 {
            text.push_str(&format!(" (+{} more)", bound.len() - 1));
        }
        text
    }

    /// A few characters for the controller picture.
    pub fn short(&self) -> String {
        self.activators
            .iter()
            .find_map(|a| a.actions.first())
            .map(|a| a.short_label())
            .unwrap_or_default()
    }
}

/// When a binding fires, and what it does then.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Activator {
    #[serde(default)]
    pub when: When,
    #[serde(default)]
    pub actions: Vec<Action>,
    /// Each activation turns the actions on, and the next turns them off.
    #[serde(default, skip_serializing_if = "is_false")]
    pub toggle: bool,
    /// While active, the actions pulse on and off with this period.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turbo_ms: Option<u32>,
}

impl Activator {
    pub fn summary(&self) -> String {
        let actions = if self.actions.is_empty() {
            "Nothing".to_string()
        } else {
            self.actions
                .iter()
                .map(|a| a.label())
                .collect::<Vec<_>>()
                .join(" + ")
        };
        match self.when {
            When::Press => actions,
            other => format!("{}: {actions}", other.label()),
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Steam's activators.
///
/// When a button has a long press or a double press as well as a plain press, the plain press
/// waits to find out which it was and fires as a short tap on release. Firing it at once — the
/// other possible reading — would make every long press also a short one, and a layout that
/// puts "reload" on a tap and "switch weapon" on a hold would do both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum When {
    #[default]
    Press,
    LongPress {
        ms: u32,
    },
    DoublePress {
        ms: u32,
    },
    /// Once, as the button goes down.
    StartPress,
    /// Once, as the button comes up.
    ReleasePress,
    /// While this button and another are both held.
    Chord {
        with: Button,
    },
}

impl When {
    pub const LONG_MS: u32 = 400;
    pub const DOUBLE_MS: u32 = 250;

    pub fn label(self) -> &'static str {
        match self {
            When::Press => "Regular press",
            When::LongPress { .. } => "Long press",
            When::DoublePress { .. } => "Double press",
            When::StartPress => "Start press",
            When::ReleasePress => "Release press",
            When::Chord { .. } => "Chorded press",
        }
    }
}

/// One source's mode, and the mode it shifts to while a button is held.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupConfig {
    #[serde(flatten)]
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shift: Option<ModeShift>,
}

impl GroupConfig {
    pub fn new(mode: Mode) -> Self {
        Self { mode, shift: None }
    }

    /// What it does, and what it does while shifted.
    fn modes(&mut self) -> impl Iterator<Item = &mut Mode> {
        std::iter::once(&mut self.mode).chain(self.shift.as_mut().map(|s| &mut s.mode))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModeShift {
    pub button: Button,
    #[serde(flatten)]
    pub mode: Mode,
}

/// How a stick responds between the dead zone and the rim.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    #[default]
    Linear,
    /// Reaches speed early: quick turns, less fine control.
    Aggressive,
    /// Stays slow near the centre: fine aim, a long push to go fast.
    Relaxed,
}

impl Curve {
    pub const ALL: [Curve; 3] = [Curve::Linear, Curve::Aggressive, Curve::Relaxed];

    pub fn exponent(self) -> f64 {
        match self {
            Curve::Linear => 1.0,
            Curve::Aggressive => 0.6,
            Curve::Relaxed => 1.8,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Curve::Linear => "Linear",
            Curve::Aggressive => "Aggressive",
            Curve::Relaxed => "Relaxed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GyroOutput {
    /// Turning moves the mouse, the way aiming a pointer would.
    Mouse,
    /// Turning pushes a stick, harder the faster — a camera that follows the hands.
    Camera { side: Side },
    /// Tilting from where it was enabled holds a stick over — steering.
    Tilt { side: Side },
    /// Turning aims the right hand of a VR game, which has no hand to track: the hand points where
    /// the head does, turned by as far as the gyro has turned since it came on, and eases back to
    /// the head when it goes off. A game that is not a VR game never sees it.
    Hand,
}

impl GyroOutput {
    pub fn label(self) -> String {
        match self {
            GyroOutput::Mouse => "Mouse".into(),
            GyroOutput::Camera { side } => format!("{} stick camera", side.label()),
            GyroOutput::Tilt { side } => format!("{} stick tilt", side.label()),
            GyroOutput::Hand => "VR right hand".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GyroEnable {
    #[default]
    Always,
    WhileHeld {
        button: Button,
    },
    Toggle {
        button: Button,
    },
    OffWhileHeld {
        button: Button,
    },
}

impl GyroEnable {
    pub fn label(self) -> &'static str {
        match self {
            GyroEnable::Always => "Always on",
            GyroEnable::WhileHeld { .. } => "On while held",
            GyroEnable::Toggle { .. } => "Toggle",
            GyroEnable::OffWhileHeld { .. } => "Off while held",
        }
    }

    pub fn button(self) -> Option<Button> {
        match self {
            GyroEnable::Always => None,
            GyroEnable::WhileHeld { button }
            | GyroEnable::Toggle { button }
            | GyroEnable::OffWhileHeld { button } => Some(button),
        }
    }
}

/// Which rotation turns the output left and right.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GyroAxis {
    /// Turning, as you would a torch.
    #[default]
    Yaw,
    /// Tilting, as you would a steering wheel.
    Roll,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RadialItem {
    pub label: String,
    #[serde(default)]
    pub actions: Vec<Action>,
}

/// What an analogue source does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Mode {
    None,
    /// A gamepad stick.
    Joystick {
        output: Side,
        #[serde(default = "one")]
        sensitivity: f64,
        #[serde(default = "stick_deadzone")]
        deadzone: f64,
        #[serde(default = "outer_ring")]
        outer: f64,
        #[serde(default)]
        curve: Curve,
        #[serde(default)]
        invert_x: bool,
        #[serde(default)]
        invert_y: bool,
    },
    /// Four bindings, one per direction.
    Dpad {
        #[serde(default)]
        up: Binding,
        #[serde(default)]
        down: Binding,
        #[serde(default)]
        left: Binding,
        #[serde(default)]
        right: Binding,
        #[serde(default = "dpad_deadzone")]
        deadzone: f64,
        #[serde(default)]
        eight_way: bool,
    },
    /// Relative mouse motion, by how far the stick is pushed over.
    Mouse {
        #[serde(default = "one")]
        sensitivity: f64,
        #[serde(default)]
        invert_x: bool,
        #[serde(default)]
        invert_y: bool,
    },
    /// Circling the thumb turns a wheel.
    ScrollWheel {
        #[serde(default = "notch_degrees")]
        degrees_per_notch: f64,
        #[serde(default)]
        clockwise: Binding,
        #[serde(default)]
        counter_clockwise: Binding,
    },
    /// Push the stick to face that way, then rotate it to turn: camera by mouse.
    FlickStick {
        #[serde(default = "turn_pixels")]
        pixels_per_turn: f64,
    },
    /// Items round a circle; the thumb picks one and it fires on release or on click.
    RadialMenu {
        #[serde(default)]
        items: Vec<RadialItem>,
        #[serde(default = "yes")]
        on_release: bool,
    },
    /// The trigger clicks the spatial pointer.
    PointerClick,
    /// A gamepad trigger, and bindings for a soft and a full pull.
    Trigger {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<Side>,
        #[serde(default = "soft_pull")]
        soft_threshold: f64,
        #[serde(default)]
        deadzone: f64,
        #[serde(default)]
        soft: Binding,
        #[serde(default)]
        full: Binding,
    },
    Gyro {
        output: GyroOutput,
        #[serde(default)]
        enable: GyroEnable,
        #[serde(default = "one")]
        sensitivity: f64,
        #[serde(default)]
        horizontal: GyroAxis,
        /// Degrees per second below which the hand is taken to be still.
        #[serde(default = "gyro_deadzone")]
        deadzone: f64,
        #[serde(default)]
        invert_x: bool,
        #[serde(default)]
        invert_y: bool,
    },
}

impl Mode {
    /// **A number that is none in a file written by hand** -- `nan`, `inf`, or one so large that it
    /// becomes that -- is the setting's default. TOML allows them, and one reached a game as a stick
    /// that is nowhere, or the mouse, which never moved again.
    fn mend_numbers(&mut self) {
        let mend = |value: &mut f64, otherwise: f64| {
            if !(value.abs() <= 1e6) {
                log::warn!("a layout says {value} where it takes a number; {otherwise} it is");
                *value = otherwise;
            }
        };
        match self {
            Mode::Joystick { sensitivity, deadzone, outer, .. } => {
                mend(sensitivity, one());
                mend(deadzone, stick_deadzone());
                mend(outer, outer_ring());
            }
            Mode::Dpad { deadzone, .. } => mend(deadzone, dpad_deadzone()),
            Mode::Mouse { sensitivity, .. } => mend(sensitivity, one()),
            Mode::ScrollWheel { degrees_per_notch, .. } => mend(degrees_per_notch, notch_degrees()),
            Mode::FlickStick { pixels_per_turn } => mend(pixels_per_turn, turn_pixels()),
            Mode::Trigger { soft_threshold, deadzone, .. } => {
                mend(soft_threshold, soft_pull());
                mend(deadzone, 0.0);
            }
            Mode::Gyro { sensitivity, deadzone, .. } => {
                mend(sensitivity, one());
                mend(deadzone, gyro_deadzone());
            }
            Mode::None | Mode::RadialMenu { .. } | Mode::PointerClick => {}
        }
    }
}

fn one() -> f64 {
    1.0
}
fn yes() -> bool {
    true
}
fn stick_deadzone() -> f64 {
    0.08
}
fn outer_ring() -> f64 {
    0.95
}
fn dpad_deadzone() -> f64 {
    0.3
}
fn notch_degrees() -> f64 {
    30.0
}
fn turn_pixels() -> f64 {
    3600.0
}
fn soft_pull() -> f64 {
    0.5
}
fn gyro_deadzone() -> f64 {
    0.5
}

/// A mode without its settings, for pickers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeKind {
    None,
    Joystick,
    Dpad,
    Mouse,
    ScrollWheel,
    FlickStick,
    RadialMenu,
    PointerClick,
    Trigger,
    Gyro,
}

impl ModeKind {
    pub fn of(mode: &Mode) -> Self {
        match mode {
            Mode::None => ModeKind::None,
            Mode::Joystick { .. } => ModeKind::Joystick,
            Mode::Dpad { .. } => ModeKind::Dpad,
            Mode::Mouse { .. } => ModeKind::Mouse,
            Mode::ScrollWheel { .. } => ModeKind::ScrollWheel,
            Mode::FlickStick { .. } => ModeKind::FlickStick,
            Mode::RadialMenu { .. } => ModeKind::RadialMenu,
            Mode::PointerClick => ModeKind::PointerClick,
            Mode::Trigger { .. } => ModeKind::Trigger,
            Mode::Gyro { .. } => ModeKind::Gyro,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ModeKind::None => "None",
            ModeKind::Joystick => "Joystick",
            ModeKind::Dpad => "Directional pad",
            ModeKind::Mouse => "Mouse",
            ModeKind::ScrollWheel => "Scroll wheel",
            ModeKind::FlickStick => "Flick stick",
            ModeKind::RadialMenu => "Radial menu",
            ModeKind::PointerClick => "Pointer click",
            ModeKind::Trigger => "Trigger",
            ModeKind::Gyro => "Gyro",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            ModeKind::None => "Does nothing, and nothing reaches the game from it.",
            ModeKind::Joystick => "Drives a gamepad stick, with a dead zone, an outer ring and a response curve.",
            ModeKind::Dpad => "Four bindings, one for each direction you push.",
            ModeKind::Mouse => "Moves the mouse: a trackpad by how far your thumb travels, a stick by how far it is pushed.",
            ModeKind::ScrollWheel => "Circle your thumb to turn a wheel; each notch fires a binding.",
            ModeKind::FlickStick => "Push the stick to turn that way at once, then rotate it to keep turning.",
            ModeKind::RadialMenu => "Items around a circle. Point at one and let go to fire it.",
            ModeKind::PointerClick => "Clicks the spatial pointer, as on the desktop.",
            ModeKind::Trigger => "Drives a gamepad trigger, with bindings for a soft and a full pull.",
            ModeKind::Gyro => "Turns the movement of the device into mouse or stick movement.",
        }
    }

    /// This mode with sensible settings for this source.
    pub fn default_mode(self, group: Group) -> Mode {
        let side = group.side();
        match self {
            ModeKind::None => Mode::None,
            ModeKind::Joystick => Mode::Joystick {
                output: side,
                sensitivity: 1.0,
                deadzone: stick_deadzone(),
                outer: outer_ring(),
                curve: Curve::Linear,
                invert_x: false,
                invert_y: false,
            },
            ModeKind::Dpad => Mode::Dpad {
                up: Binding::pad(PadButton::DpadUp),
                down: Binding::pad(PadButton::DpadDown),
                left: Binding::pad(PadButton::DpadLeft),
                right: Binding::pad(PadButton::DpadRight),
                deadzone: dpad_deadzone(),
                eight_way: false,
            },
            ModeKind::Mouse => Mode::Mouse {
                sensitivity: 1.0,
                invert_x: false,
                invert_y: false,
            },
            ModeKind::ScrollWheel => Mode::ScrollWheel {
                degrees_per_notch: notch_degrees(),
                clockwise: Binding::press(Action::Wheel {
                    direction: Direction::Down,
                }),
                counter_clockwise: Binding::press(Action::Wheel {
                    direction: Direction::Up,
                }),
            },
            ModeKind::FlickStick => Mode::FlickStick {
                pixels_per_turn: turn_pixels(),
            },
            ModeKind::RadialMenu => Mode::RadialMenu {
                items: (0..4)
                    .map(|i| {
                        let (code, name) = crate::keys::KEYS
                            .iter()
                            .find(|(_, n)| *n == ["1", "2", "3", "4"][i])
                            .copied()
                            .unwrap_or((2, "1"));
                        RadialItem {
                            label: format!("Key {name}"),
                            actions: vec![Action::Key { code }],
                        }
                    })
                    .collect(),
                on_release: true,
            },
            ModeKind::PointerClick => Mode::PointerClick,
            ModeKind::Trigger => Mode::Trigger {
                output: Some(side),
                soft_threshold: soft_pull(),
                deadzone: 0.0,
                soft: Binding::default(),
                full: Binding::default(),
            },
            ModeKind::Gyro => Mode::Gyro {
                output: GyroOutput::Mouse,
                // The Deck's gyro is on while a thumb rests on the right pad, as Steam's gyro
                // templates have it: hands on a handheld move all the time, and a camera that
                // followed every one of those movements would be unplayable. The glasses are
                // different -- choosing their gyro at all is choosing to look around with it.
                enable: if group == Group::Gyro {
                    GyroEnable::WhileHeld {
                        button: Button::RPadTouch,
                    }
                } else {
                    GyroEnable::Always
                },
                sensitivity: 1.0,
                horizontal: GyroAxis::Yaw,
                deadzone: gyro_deadzone(),
                invert_x: false,
                invert_y: false,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_offered_mode_is_one_its_source_can_run() {
        for group in Group::ALL {
            for kind in group.modes() {
                assert_eq!(ModeKind::of(&kind.default_mode(group)), *kind);
            }
        }
    }

    #[test]
    fn a_layer_overrides_only_what_it_names() {
        let mut base = Controls::default();
        base.buttons.insert(Button::A, Binding::pad(PadButton::A));
        base.buttons.insert(Button::B, Binding::pad(PadButton::B));
        let mut over = Controls::default();
        over.buttons.insert(Button::A, Binding::key(57));
        let layout = Layout {
            name: "t".into(),
            description: String::new(),
            sets: vec![ActionSet {
                name: "s".into(),
                controls: base,
            }],
            layers: vec![Layer {
                name: "l".into(),
                controls: over,
            }],
        };
        let plain = layout.effective(0, []);
        let layered = layout.effective(0, [0]);
        assert_eq!(plain.buttons[&Button::A], Binding::pad(PadButton::A));
        assert_eq!(layered.buttons[&Button::A], Binding::key(57));
        assert_eq!(layered.buttons[&Button::B], Binding::pad(PadButton::B));
    }

    #[test]
    fn a_layer_or_a_set_taken_out_leaves_the_others_what_they_were() {
        let mut layout = crate::templates::gamepad();
        let named = |name: &str| Layer { name: name.into(), controls: Controls::default() };
        layout.layers = vec![named("gone"), named("kept")];
        let hold = |index| Action::HoldLayer { index };
        let controls = &mut layout.sets[0].controls;
        controls.buttons.insert(Button::L4, Binding::press(hold(0)));
        controls.buttons.insert(Button::R4, Binding::press(hold(1)));
        let trigger = Mode::Trigger { output: None, soft_threshold: 0.5, deadzone: 0.0, soft: Binding::press(Action::ToggleLayer { index: 1 }), full: Binding::default() };
        let menu = Mode::RadialMenu { items: vec![RadialItem { label: "x".into(), actions: vec![hold(0), hold(1)] }], on_release: true };
        controls.groups.insert(Group::LeftTrigger, GroupConfig { mode: trigger, shift: Some(ModeShift { button: Button::A, mode: menu }) });
        layout.layers[1].controls.buttons.insert(Button::X, Binding::press(Action::ActionSet { index: 2 }));
        layout.sets.push(ActionSet { name: "gone".into(), controls: Controls::default() });
        layout.sets.push(ActionSet { name: "kept".into(), controls: Controls::default() });

        layout.remove_layer(0);
        layout.remove_set(1);
        assert_eq!((layout.layers[0].name.as_str(), layout.sets[1].name.as_str()), ("kept", "kept"));
        let controls = &layout.sets[0].controls;
        assert!(controls.buttons[&Button::L4].is_empty(), "it held the one that has gone");
        assert_eq!(controls.buttons[&Button::R4], Binding::press(hold(0)), "and this the one that is left");
        let group = &controls.groups[&Group::LeftTrigger];
        assert!(matches!(&group.mode, Mode::Trigger { soft, .. } if *soft == Binding::press(Action::ToggleLayer { index: 0 })));
        assert!(matches!(&group.shift.as_ref().unwrap().mode, Mode::RadialMenu { items, .. } if items[0].actions == [hold(0)]));
        assert_eq!(layout.layers[0].controls.buttons[&Button::X], Binding::press(Action::ActionSet { index: 1 }));
        // The last set stays.
        layout.remove_set(0);
        layout.remove_set(0);
        assert_eq!(layout.sets.len(), 1);
    }

    #[test]
    fn every_template_written_before_the_trackpad_presses_loads_as_it_was() {
        // What `toml::to_string_pretty` made of each template before pad presses, shortcuts and
        // the new commands: unchanged, and with nothing bound to a press.
        for template in crate::templates::all() {
            let text = toml::to_string_pretty(&template).unwrap();
            assert!(!text.contains("pad_click") && !text.contains("shortcut"), "{}", template.name);
            let back: Layout = toml::from_str(&text).unwrap();
            assert_eq!(back, template);
        }
    }

    #[test]
    fn a_trackpad_press_and_a_shortcut_are_kept_as_a_person_would_write_them() {
        let text = r#"
            name = "Browser"
            [[sets]]
            name = "Default"
            [sets.controls.buttons.pad_deep_click3]
            activators = [{ actions = [{ type = "shortcut", keys = "ctrl+shift+t" }] }]
            [sets.controls.buttons.pad_click1]
            activators = [{ when = { kind = "release_press" }, actions = [{ type = "mouse", button = "left" }] }]
            [sets.controls.buttons.pad_deep_click1]
            activators = [{ actions = [{ type = "shell", command = "close_window" }] }]
        "#;
        let layout: Layout = toml::from_str(text).expect("parses");
        let buttons = &layout.sets[0].controls.buttons;
        assert_eq!(
            buttons[&Button::PadDeepClick3],
            Binding::press(Action::Shortcut {
                keys: crate::keys::Shortcut::new(1 | 2, 20)
            })
        );
        assert_eq!(buttons[&Button::PadClick1].activators[0].when, When::ReleasePress);
        assert_eq!(
            buttons[&Button::PadDeepClick1],
            Binding::press(Action::Shell {
                command: crate::output::Command::CloseWindow
            })
        );
        let again = toml::to_string_pretty(&layout).unwrap();
        assert!(again.contains("keys = \"ctrl+shift+t\""), "{again}");
        assert_eq!(toml::from_str::<Layout>(&again).unwrap(), layout);
    }

    #[test]
    fn a_file_naming_only_a_mode_loads_with_every_default() {
        let text = r#"
            name = "Hand written"
            [[sets]]
            name = "Default"
            [sets.controls.groups.left_stick]
            mode = "joystick"
            output = "left"
            [sets.controls.buttons.a]
            activators = [{ actions = [{ type = "pad", button = "a" }] }]
        "#;
        let layout: Layout = toml::from_str(text).expect("parses");
        let config = &layout.sets[0].controls.groups[&Group::LeftStick];
        match &config.mode {
            Mode::Joystick {
                sensitivity,
                deadzone,
                ..
            } => {
                assert_eq!(*sensitivity, 1.0);
                assert_eq!(*deadzone, stick_deadzone());
            }
            other => panic!("wrong mode {other:?}"),
        }
        assert_eq!(
            layout.sets[0].controls.buttons[&Button::A],
            Binding::pad(PadButton::A)
        );
    }
}
