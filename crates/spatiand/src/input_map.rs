//! Which physical control means what.
//!
//! The one place a Steam Deck button becomes an abstract intent. Keeping it to a single
//! function is what lets `spatiand-shell` stay free of Valve-specific notions, and what makes
//! remapping — or adding a keyboard, or a different headset's temple buttons — a change here
//! rather than a change everywhere.
//!
//! Two bindings are load-bearing and worth stating plainly:
//!
//! * **STEAM opens the HUD, `⋯` opens the launcher.** That is the arrangement the whole design
//!   was asked for, and it matches what both buttons do in Game Mode closely enough that the
//!   muscle memory carries over.
//! * **B never leaves the session.** The way out is an explicit row in the HUD. B is the
//!   easiest button on the device to press by accident, and losing every open window to it
//!   would be unrecoverable.

use std::time::{Duration, Instant};

use spatiand_input::Control;
use spatiand_shell::{Intent, Mode, NavDirection, Shell, ShellEvent};

use crate::state::Spatiand;

/// The Y and X keys (evdev).
const KEY_Y: u32 = 21;
const KEY_X: u32 = 45;

/// Map a control to an intent, or `None` if it means nothing to the shell.
pub fn intent_for(control: Control) -> Option<Intent> {
    Some(match control {
        Control::Up => Intent::Navigate(NavDirection::Up),
        Control::Down => Intent::Navigate(NavDirection::Down),
        Control::Left => Intent::Navigate(NavDirection::Left),
        Control::Right => Intent::Navigate(NavDirection::Right),
        Control::A => Intent::Accept,
        Control::B => Intent::Back,
        // Y closes the selected window in the window list, and does nothing anywhere else --
        // in the world it belongs to the application, like every other button.
        Control::Y => Intent::Close,
        // X puts the selected window away, or brings it back, in the same list. The same rule.
        Control::X => Intent::Hide,
        Control::Steam => Intent::ToggleHud,
        Control::Quick => Intent::ToggleLauncher,
        // The right pad's click is the pointer's select, handled by the pointer rather than by
        // the menu state machine, so it is deliberately not an intent.
        _ => return None,
    })
}

/// How long a direction has to be held in a menu before it starts repeating.
///
/// Long enough that one deliberate press never moves two rows -- the same wait the volume
/// rocker uses, so every held button on the machine starts at the same moment.
const REPEAT_DELAY: Duration = Duration::from_millis(400);

/// How often a held direction moves once it is repeating: ten rows a second, a long list
/// crossed quickly, and slow enough to let go on the row wanted.
const REPEAT_EVERY: Duration = Duration::from_millis(100);

/// The D-pad in the menus, held down, going on the way a held arrow key does.
///
/// The first step is the press itself, handled with every other press. This only adds the
/// ones after it, while the same direction stays down. Only in the menus: in the world the
/// D-pad belongs to the focused application, which repeats -- or does not -- for itself.
#[derive(Debug, Default)]
pub struct NavRepeat {
    held: Option<(Control, Instant)>,
}

impl NavRepeat {
    /// Once a frame, with the direction held now, if any. Returns the step due, if one is.
    ///
    /// At most one per call, however long the frame was, so a stall never turns into a jump.
    pub fn tick(&mut self, held: Option<Control>, now: Instant) -> Option<Intent> {
        let Some(control) = held else {
            self.held = None;
            return None;
        };
        match self.held {
            // A new direction, or the first frame of one: its press has just been handled.
            Some((was, _)) if was != control => self.held = Some((control, now + REPEAT_DELAY)),
            None => self.held = Some((control, now + REPEAT_DELAY)),
            Some((_, next)) if now < next => {}
            Some((_, next)) => {
                // Keep the cadence when on time; start afresh from now after a long frame.
                let following = if next + REPEAT_EVERY > now {
                    next + REPEAT_EVERY
                } else {
                    now + REPEAT_EVERY
                };
                self.held = Some((control, following));
                return intent_for(control);
            }
        }
        None
    }
}

/// The D-pad direction held in this state, if any. One at a time: with two down (a thumb
/// rolling across the pad) the first found goes on, which is what a keyboard does.
pub fn held_direction(buttons: spatiand_input::Buttons) -> Option<Control> {
    [Control::Up, Control::Down, Control::Left, Control::Right]
        .into_iter()
        .find(|c| buttons.is_down(*c))
}

/// Move the open menu's cursor as far as a wheel turning its list says
/// (`spatiand_input::MenuWheel`): a pad's or the phone's touch area, the same on every platform.
///
/// Up and down in every menu; sideways only in the launcher, the one laid out as a grid.
/// Sideways in a list is the D-pad's left and right, which in the window list pin a window and
/// let it go, and a swipe a little off level must do neither. A step that moved nothing has
/// reached the end of the list, and a glide stops there. Returns whether the cursor moved, for
/// the tick a hand feels at each row.
pub fn turn_menu(
    shell: &mut Shell,
    wheel: &mut spatiand_input::MenuWheel,
    steps: spatiand_input::menu_wheel::Steps,
    events: &mut Vec<ShellEvent>,
) -> bool {
    let across = if shell.mode() == Mode::Launcher { steps.right } else { 0 };
    let mut moved = false;
    for (count, forward, back) in [
        (steps.down, NavDirection::Down, NavDirection::Up),
        (across, NavDirection::Right, NavDirection::Left),
    ] {
        for _ in 0..count.unsigned_abs() {
            let before = shell.menu_cursor();
            if let Some(event) = shell.handle(Intent::Navigate(if count > 0 { forward } else { back })) {
                events.push(event);
            }
            // The layout editor keeps its own cursor and hears the step as an event.
            if before.is_some() && shell.menu_cursor() == before {
                wheel.stop();
                break;
            }
            moved = true;
        }
    }
    moved
}

/// How far a wheel turns for one row of an open menu: a notch and a half.
pub const WHEEL_PER_ROW: f32 = 1.5;
/// The most rows that one turn of it moves. What is told of a wheel is another program's or a
/// driver's word, and a huge one went on for as long as its number did: for one past what a row
/// can be taken from, for good.
const WHEEL_ROWS_AT_ONCE: f32 = 100.0;

/// **A wheel, or two fingers on a trackpad, moves through an open menu** a row at a time, as it
/// scrolls a page anywhere else: the pointer alone reaches only the rows in view. `up` is how far
/// it turned this time, in a wheel's notches, up above zero; what is short of the next row is
/// kept in `owed` for the next turn (to be forgotten, `0.0`, once the menu has closed). Up and
/// down only: sideways is the D-pad's left and right, which in the window list pin a window.
/// Returns how many rows the cursor moved: none past the end of the list.
///
/// The Mac's and the Beam Pro's loop with its wheel (a Mac's trackpad or mouse), and the snapshot
/// room's `wheel` step: the same rows from the same turn.
pub fn wheel_in_menu(shell: &mut Shell, owed: &mut f32, up: f32, events: &mut Vec<ShellEvent>) -> usize {
    if !shell.menu_is_open() {
        *owed = 0.0;
        return 0;
    }
    let most = WHEEL_PER_ROW * WHEEL_ROWS_AT_ONCE;
    *owed = if up.is_nan() { 0.0 } else { (*owed + up).clamp(-most, most) };
    let mut rows = 0;
    while owed.abs() >= WHEEL_PER_ROW {
        let up = *owed > 0.0;
        *owed -= if up { WHEEL_PER_ROW } else { -WHEEL_PER_ROW };
        let before = shell.menu_cursor();
        events.extend(shell.handle(Intent::Navigate(if up { NavDirection::Up } else { NavDirection::Down })));
        rows += usize::from(shell.menu_cursor() != before);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wheel_moves_an_open_menu_a_row_for_each_notch_and_a_half() {
        let app = |i: usize| spatiand_shell::AppEntry { name: format!("App{i:02}"), exec: String::new(), icon: None, categories: vec![], working_dir: None };
        let mut shell = Shell::new((0..20).map(app).collect(), spatiand_shell::DesktopPanels::ALL, true);
        let mut owed = 0.0;
        let mut events = Vec::new();
        // Nothing open: nothing moves, and nothing is kept for later.
        assert_eq!(wheel_in_menu(&mut shell, &mut owed, -2.0, &mut events), 0);
        assert_eq!(owed, 0.0);
        shell.handle(Intent::ToggleLauncher);
        // A notch is not yet a row; the second makes one, a row of the grid down.
        assert_eq!(wheel_in_menu(&mut shell, &mut owed, -1.0, &mut events), 0);
        assert_eq!(shell.launcher().cursor(), 0);
        assert_eq!(wheel_in_menu(&mut shell, &mut owed, -1.0, &mut events), 1);
        assert_eq!(shell.launcher().cursor(), spatiand_shell::launcher::COLUMNS);
        assert!((owed + 0.5).abs() < 1e-6, "half a notch is kept: {owed}");
        // Down two more rows: past the page, which turns.
        assert_eq!(wheel_in_menu(&mut shell, &mut owed, -2.5, &mut events), 2);
        assert_eq!(shell.launcher().page(), 1);
        // And back up.
        assert_eq!(wheel_in_menu(&mut shell, &mut owed, 4.5, &mut events), 3);
        assert_eq!(shell.launcher().cursor(), 0);
        // Past the top nothing moves.
        assert_eq!(wheel_in_menu(&mut shell, &mut owed, 3.0, &mut events), 0);
        assert!(events.is_empty(), "moving chooses nothing: {events:?}");
    }

    #[test]
    fn a_huge_turn_of_the_wheel_comes_to_an_end() {
        let (told, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut shell = Shell::new(vec![], spatiand_shell::DesktopPanels::ALL, true);
            shell.handle(Intent::ToggleHud);
            let last = shell.hud().items().len() - 1;
            let mut owed = 0.0;
            for (up, cursor) in [(-1e30, last), (f32::INFINITY, 0), (f32::NEG_INFINITY, last), (f32::NAN, last), (f32::MAX, 0)] {
                wheel_in_menu(&mut shell, &mut owed, up, &mut Vec::new());
                assert_eq!(shell.hud().cursor(), cursor, "{up}");
                assert!(owed.abs() < WHEEL_PER_ROW, "{up} leaves {owed}");
            }
            let _ = told.send(());
        });
        done.recv_timeout(std::time::Duration::from_secs(20)).expect("the menu's loop is turning still, or went wrong");
    }

    #[test]
    fn a_wheel_walks_a_list_and_stops_its_glide_at_the_end() {
        use spatiand_input::{menu_wheel::Steps, MenuWheel, Scroll};
        let mut shell = Shell::new(vec![], spatiand_shell::DesktopPanels::ALL, true);
        shell.handle(Intent::ToggleHud);
        let mut wheel = MenuWheel::touchscreen(0.18);
        let mut events = Vec::new();
        assert!(turn_menu(&mut shell, &mut wheel, Steps { down: 2, right: 0, by_hand: true }, &mut events));
        assert_eq!(shell.hud().cursor(), 2);
        // Sideways in a list is nothing, not the D-pad's left and right.
        assert!(!turn_menu(&mut shell, &mut wheel, Steps { down: 0, right: 3, by_hand: true }, &mut events));
        assert_eq!(shell.hud().cursor(), 2);
        // A flick: the glide runs into the end of the list and stops there.
        let mut t = std::time::Instant::now();
        let mut finger = spatiand_input::Pad { touched: true, y: -0.6, ..Default::default() };
        for _ in 0..8 {
            t += std::time::Duration::from_millis(16);
            finger.y += 0.08;
            wheel.update(Scroll::By { dx: 0.0, dy: 0.08 }, &finger, t);
        }
        t += std::time::Duration::from_millis(16);
        wheel.update(Scroll::Idle, &spatiand_input::Pad::default(), t);
        assert!(wheel.turning());
        let rows = shell.hud().items().len() as i32;
        turn_menu(&mut shell, &mut wheel, Steps { down: rows + 5, right: 0, by_hand: false }, &mut events);
        assert_eq!(shell.hud().cursor() as i32, rows - 1);
        assert!(!wheel.turning(), "stopped at the end");
    }

    fn window_list() -> Shell {
        let window = |id, title: &str| spatiand_shell::WindowEntry {
            id,
            title: title.into(),
            current: false,
            hidden: false,
            pinned: false,
            room: false,
            screen: false,
            heading: false,
        };
        let mut shell = Shell::new(vec![], spatiand_shell::DesktopPanels::ALL, true);
        shell.set_windows(vec![window(7, "one"), window(8, "two")]);
        shell.handle(Intent::ToggleSwitcher);
        shell
    }

    /// The address page of Remote computers, as the HUD opens it.
    fn address_page() -> Shell {
        let mut shell = Shell::new(vec![], spatiand_shell::DesktopPanels::ALL, true);
        shell.handle(Intent::ToggleHud);
        while shell.hud().focused().action != spatiand_shell::HudAction::OpenHosts {
            shell.handle(Intent::Navigate(NavDirection::Down));
        }
        shell.handle(Intent::Accept);
        shell.handle(Intent::Accept);
        assert!(shell.wants_text());
        shell
    }

    #[test]
    fn a_real_keyboard_types_a_computers_address_and_escape_backs_out() {
        use spatiand_shell::keyboard as kb;
        let mut shell = address_page();
        let mut keys = MenuKeys::default();
        let mut events = Vec::new();
        let mut press = |shell: &mut Shell, keys: &mut MenuKeys, code: u32| {
            assert!(keys.text(shell, code, true, &mut events));
            assert!(keys.text(shell, code, false, &mut events));
        };
        // "box_2": letters, then shift held for an underscore, then a digit taken back for another.
        for code in [48, 24, 45] {
            press(&mut shell, &mut keys, code); // b o x
        }
        assert!(keys.text(&mut shell, kb::KEY_LEFTSHIFT, true, &mut Vec::new()));
        press(&mut shell, &mut keys, 12); // _ (shifted -)
        assert!(keys.text(&mut shell, kb::KEY_LEFTSHIFT, false, &mut Vec::new()));
        press(&mut shell, &mut keys, 3); // 2
        press(&mut shell, &mut keys, kb::KEY_BACKSPACE);
        press(&mut shell, &mut keys, 4); // 3
        assert_eq!(shell.hosts().typed(), "box_3");
        // Escape leaves the page, as B does, and the keys are nobody's text any more.
        let mut out = Vec::new();
        assert!(keys.text(&mut shell, 1, true, &mut out));
        assert!(!shell.wants_text());
        assert!(!keys.text(&mut shell, 24, true, &mut out));
    }

    #[test]
    fn a_real_keyboards_enter_sends_the_address_and_then_the_code() {
        let mut shell = address_page();
        let mut keys = MenuKeys::default();
        let mut events = Vec::new();
        for code in [17, 24, 19, 37] {
            keys.text(&mut shell, code, true, &mut events); // w o r k
        }
        keys.text(&mut shell, spatiand_shell::keyboard::KEY_ENTER, true, &mut events);
        assert!(events.is_empty(), "the address leads to the code: {events:?}");
        for code in [5, 3, 4, 10, 11, 2] {
            keys.text(&mut shell, code, true, &mut events); // 4 2 3 9 0 1
        }
        keys.text(&mut shell, spatiand_shell::keyboard::KEY_ENTER, true, &mut events);
        assert_eq!(events, [ShellEvent::PairHost { address: "work".into(), code: "423901".into() }]);
    }

    #[test]
    fn the_x_and_y_keys_are_the_x_and_y_buttons_on_the_window_list() {
        let mut shell = window_list();
        let mut keys = MenuKeys::default();
        let mut events = Vec::new();
        assert!(keys.key(&mut shell, KEY_X, true, &mut events));
        assert_eq!(events.drain(..).collect::<Vec<_>>(), [ShellEvent::HideWindow { id: 7, hidden: true }]);
        assert!(keys.key(&mut shell, KEY_Y, true, &mut events));
        assert_eq!(events.drain(..).collect::<Vec<_>>(), [ShellEvent::CloseWindow(7)]);
        assert!(keys.y_held());
    }

    #[test]
    fn a_held_key_closes_one_window_not_the_ones_after_it() {
        let mut shell = window_list();
        let mut keys = MenuKeys::default();
        let mut events = Vec::new();
        for _ in 0..3 {
            keys.key(&mut shell, KEY_Y, true, &mut events);
        }
        assert_eq!(events.len(), 1);
        keys.key(&mut shell, KEY_Y, false, &mut events);
        assert!(!keys.y_held());
        keys.key(&mut shell, KEY_Y, true, &mut events);
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn a_key_let_go_once_the_menu_is_closed_is_not_still_held() {
        let mut shell = window_list();
        let mut keys = MenuKeys::default();
        let mut events = Vec::new();
        keys.key(&mut shell, KEY_Y, true, &mut events);
        shell.handle(Intent::Back);
        assert!(!shell.menu_is_open());
        // (Still the menu's, which took it as it went down.)
        assert!(keys.key(&mut shell, KEY_Y, false, &mut events));
        assert!(!keys.y_held());
    }

    /// The launcher open on three applications, and the on-screen keyboard up.
    fn launcher_and_keyboard() -> (Shell, spatiand_shell::Keyboard) {
        let app = |name: &str| spatiand_shell::AppEntry {
            name: name.into(),
            exec: name.to_lowercase(),
            icon: None,
            categories: vec![],
            working_dir: None,
        };
        let mut shell = Shell::new(vec![app("Files"), app("Firefox"), app("Terminal")], spatiand_shell::DesktopPanels::ALL, true);
        shell.handle(Intent::ToggleLauncher);
        assert_eq!(shell.launcher().len(), 3);
        (shell, spatiand_shell::Keyboard { open: true, ..Default::default() })
    }

    /// Where the middle of a key is on the keyboard's plate, as a ray's hit says it.
    fn middle_of(label: &str) -> (f64, f64) {
        use spatiand_shell::keyboard as kb;
        let (_, rect) = kb::layout().into_iter().find(|(k, _)| k.label == label).unwrap_or_else(|| panic!("no key {label}"));
        let (fw, fh) = kb::face_fraction();
        ((1.0 - fw) * 0.5 + rect.u * fw, (1.0 - fh) * 0.5 + rect.v * fh)
    }

    fn press(shell: &mut Shell, keyboard: &mut spatiand_shell::Keyboard, label: &str, events: &mut Vec<ShellEvent>) {
        let (u, v) = middle_of(label);
        let key = press_keyboard_in_launcher(shell, keyboard, u, v, events).unwrap_or_else(|| panic!("{label} was not pressed"));
        assert_eq!(key.label, label);
    }

    #[test]
    fn the_on_screen_keyboard_narrows_the_launcher_as_a_real_one_does() {
        let (mut shell, mut keyboard) = launcher_and_keyboard();
        assert!(keyboard_takes_pointer(&shell, &keyboard), "the keyboard is the pointer's while the launcher is open");
        let mut events = Vec::new();
        // t, e: Terminal alone. The same from a real keyboard, to compare.
        press(&mut shell, &mut keyboard, "t", &mut events);
        press(&mut shell, &mut keyboard, "e", &mut events);
        assert_eq!(shell.launcher().query(), "te");
        let (mut real, _) = launcher_and_keyboard();
        let mut keys = MenuKeys::default();
        for code in [20, 18] {
            keys.key(&mut real, code, true, &mut Vec::new());
        }
        assert_eq!(real.launcher().query(), shell.launcher().query());
        assert_eq!(real.launcher().bubbles(), shell.launcher().bubbles());
        assert_eq!(shell.launcher().len(), 1);
        // Backspace widens again; a capital by the latched shift, which lets go after it.
        press(&mut shell, &mut keyboard, "back", &mut events);
        assert_eq!(shell.launcher().query(), "t");
        press(&mut shell, &mut keyboard, "back", &mut events);
        let (u, v) = middle_of("shift");
        assert!(press_keyboard_in_launcher(&mut shell, &mut keyboard, u, v, &mut events).is_some());
        assert_eq!(shell.launcher().query(), "", "a modifier types nothing");
        press(&mut shell, &mut keyboard, "f", &mut events);
        press(&mut shell, &mut keyboard, "i", &mut events);
        assert_eq!(shell.launcher().query(), "Fi");
        press(&mut shell, &mut keyboard, "space", &mut events);
        press(&mut shell, &mut keyboard, "back", &mut events);
        // The arrows move the cursor and type nothing; tab and the mic do nothing here.
        press(&mut shell, &mut keyboard, "\u{2192}", &mut events);
        press(&mut shell, &mut keyboard, "tab", &mut events);
        assert_eq!(shell.launcher().query(), "Fi");
        let (u, v) = middle_of(spatiand_shell::keyboard::MIC);
        assert!(press_keyboard_in_launcher(&mut shell, &mut keyboard, u, v, &mut events).is_none());
        press(&mut shell, &mut keyboard, "\u{2190}", &mut events);
        assert!(events.is_empty(), "nothing has been chosen yet: {events:?}");
        // Enter starts the first of what was found, and the launcher is gone.
        press(&mut shell, &mut keyboard, "enter", &mut events);
        match events.as_slice() {
            [ShellEvent::Launch(app)] => assert_eq!(app.name, "Files"),
            other => panic!("Enter started {other:?}"),
        }
        assert!(!shell.menu_is_open());
        assert!(!keyboard_takes_pointer(&shell, &keyboard), "and the keyboard is the windows' again");
        // With no launcher a press here types nowhere: it is the window's, by the room's own path.
        let (u, v) = middle_of("a");
        assert!(press_keyboard_in_launcher(&mut shell, &mut keyboard, u, v, &mut events).is_none());
    }

    #[test]
    fn escape_on_the_on_screen_keyboard_backs_out_of_the_launcher_as_b_does() {
        let (mut shell, mut keyboard) = launcher_and_keyboard();
        let mut events = Vec::new();
        press(&mut shell, &mut keyboard, "q", &mut events);
        assert!(shell.launcher().is_empty(), "nothing has a q in it");
        press(&mut shell, &mut keyboard, "esc", &mut events);
        assert!(shell.searches(), "the first Escape forgets what was typed");
        assert_eq!((shell.launcher().query(), shell.launcher().len()), ("", 3));
        press(&mut shell, &mut keyboard, "esc", &mut events);
        assert!(!shell.menu_is_open(), "the second leaves");
        assert_eq!(events, [ShellEvent::ModeChanged(Mode::World)]);
    }

    #[test]
    fn the_keyboard_has_the_pointer_under_no_other_menu_and_not_while_it_is_shut() {
        let (mut shell, mut keyboard) = launcher_and_keyboard();
        keyboard.open = false;
        assert!(!keyboard_takes_pointer(&shell, &keyboard), "no keyboard is brought up for the launcher");
        keyboard.open = true;
        shell.handle(Intent::ToggleHud);
        assert!(shell.menu_is_open() && !keyboard_takes_pointer(&shell, &keyboard), "the settings take no letters");
        shell.handle(Intent::ToggleHud);
        assert!(!keyboard_takes_pointer(&shell, &keyboard));
    }

    #[test]
    fn y_and_x_away_from_a_list_of_windows_are_not_taken() {
        // With no menu open they are the focused window's letters.
        let mut shell = Shell::new(vec![], spatiand_shell::DesktopPanels::ALL, true);
        let mut keys = MenuKeys::default();
        let mut events = Vec::new();
        assert!(!keys.key(&mut shell, KEY_Y, true, &mut events));
        assert!(!keys.y_held());
        // In the launcher they narrow it.
        shell.handle(Intent::ToggleLauncher);
        assert!(shell.searches());
        assert!(keys.key(&mut shell, KEY_Y, true, &mut events));
        assert!(!keys.y_held());
        assert!(events.is_empty());
    }

    #[test]
    fn a_key_a_menu_took_is_let_go_of_nowhere_else() {
        // Enter starts an application, and the launcher is gone before the key comes up: the
        // window behind was told of an Enter let go that it never saw go down. Escape too, and
        // the letters; and the Enter that sends an address.
        const ENTER: u32 = spatiand_shell::keyboard::KEY_ENTER;
        let mut keys = MenuKeys::default();
        let mut events = Vec::new();
        let (mut shell, _) = launcher_and_keyboard();
        assert!(keys.key(&mut shell, ENTER, true, &mut events));
        assert!(!shell.menu_is_open(), "started, and the launcher gone");
        assert!(keys.key(&mut shell, ENTER, false, &mut events), "Enter's coming up is the menu's too");
        // Pressed again, with no menu, it is the window's, down and up.
        assert!(!keys.key(&mut shell, ENTER, true, &mut events));
        assert!(!keys.key(&mut shell, ENTER, false, &mut events));
        shell.handle(Intent::ToggleHud);
        assert!(keys.key(&mut shell, 1, true, &mut events));
        assert!(!shell.menu_is_open());
        assert!(keys.key(&mut shell, 1, false, &mut events), "and Escape's");
        // One that went down in the window before the menu opened is let go of there.
        assert!(!keys.key(&mut shell, 30, true, &mut events));
        shell.handle(Intent::ToggleHud);
        assert!(!keys.key(&mut shell, 30, false, &mut events));
        shell.handle(Intent::ToggleHud);
        // An address's Escape, which leaves its page: up when no menu asks for text any more.
        let mut shell = address_page();
        assert!(keys.text(&mut shell, 1, true, &mut events));
        assert!(!shell.wants_text());
        assert!(keys.text(&mut shell, 1, false, &mut events) || keys.key(&mut shell, 1, false, &mut events));
        // A key held in the window as the page came is let go of in the window.
        let mut shell = address_page();
        assert!(!keys.text(&mut shell, 30, false, &mut events) && !keys.key(&mut shell, 30, false, &mut events));
    }

    #[test]
    fn an_application_that_cannot_be_killed_is_disconnected_and_its_windows_go() {
        // Its process not to be known, as every one's on a Mac: here its client is this process.
        use crate::state::away_tests::{room, shown_window, turn, Client};
        let mut room = room();
        let mut frozen = Client::new(&mut room);
        let (_surface, _xdg, _toplevel, window) = shown_window(&mut room, &mut frozen, 6);
        let mut other = Client::new(&mut room);
        let _kept = shown_window(&mut room, &mut other, 6);
        assert_eq!(room.state.pid_of(&window), None);
        end_application(&mut room.state, &window, "a window");
        let left: Vec<_> = room.state.space.elements().cloned().collect();
        assert!(left.len() == 1 && left[0] != window, "{} windows left", left.len());
        // And what it had is let go of, as another client goes on.
        room.state.hide_window(&left[0]);
        turn(&mut room, &mut other);
        assert_eq!(room.state.space.elements().count(), 1);
    }

    #[test]
    fn a_short_press_moves_once() {
        let t = Instant::now();
        let mut r = NavRepeat::default();
        assert_eq!(r.tick(Some(Control::Down), t), None, "the press itself is handled elsewhere");
        assert_eq!(r.tick(Some(Control::Down), t + Duration::from_millis(300)), None);
        assert_eq!(r.tick(None, t + Duration::from_millis(350)), None);
        assert_eq!(r.tick(None, t + Duration::from_millis(900)), None);
    }

    #[test]
    fn holding_goes_on_after_the_delay_and_then_steadily() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut r = NavRepeat::default();
        let down = Some(Intent::Navigate(NavDirection::Down));
        assert_eq!(r.tick(Some(Control::Down), t), None);
        assert_eq!(r.tick(Some(Control::Down), ms(399)), None);
        assert_eq!(r.tick(Some(Control::Down), ms(400)), down);
        assert_eq!(r.tick(Some(Control::Down), ms(450)), None);
        assert_eq!(r.tick(Some(Control::Down), ms(500)), down);
        assert_eq!(r.tick(Some(Control::Down), ms(600)), down);
        // A frame that ran long pays out one step, not three.
        assert_eq!(r.tick(Some(Control::Down), ms(950)), down);
        assert_eq!(r.tick(Some(Control::Down), ms(960)), None);
    }

    #[test]
    fn changing_direction_waits_again() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut r = NavRepeat::default();
        r.tick(Some(Control::Down), t);
        assert!(r.tick(Some(Control::Down), ms(400)).is_some());
        assert_eq!(r.tick(Some(Control::Right), ms(450)), None);
        assert_eq!(r.tick(Some(Control::Right), ms(800)), None);
        assert_eq!(
            r.tick(Some(Control::Right), ms(850)),
            Some(Intent::Navigate(NavDirection::Right))
        );
    }

    #[test]
    fn the_two_menu_buttons_are_bound_the_way_they_are_labelled() {
        assert_eq!(intent_for(Control::Steam), Some(Intent::ToggleHud));
        assert_eq!(intent_for(Control::Quick), Some(Intent::ToggleLauncher));
    }

    #[test]
    fn the_shoulders_and_the_paddles_belong_to_whatever_is_running() {
        // Six buttons Spatiand does not touch, and the rule is worth stating as a rule: every
        // control this session claims is one an application or a game cannot have.
        //
        // The shoulders used to step focus between windows and the switcher briefly lived on a
        // paddle. Both were the same mistake at different sizes. Cycling windows is now
        // reached from the HUD, where it costs no buttons at all, and these six are bound to
        // nothing in either direction -- no intent, and no key typed into the focused
        // application either -- so the coming per-application mapping has them to give away.
        for control in [
            Control::L1,
            Control::R1,
            Control::L4,
            Control::R4,
            Control::L5,
            Control::R5,
        ] {
            assert_eq!(intent_for(control), None, "{control:?} is claimed again");
        }
    }

    #[test]
    fn the_dpad_maps_to_the_matching_direction() {
        // A transposition here is invisible in review and instantly obvious in a headset.
        assert_eq!(
            intent_for(Control::Up),
            Some(Intent::Navigate(NavDirection::Up))
        );
        assert_eq!(
            intent_for(Control::Down),
            Some(Intent::Navigate(NavDirection::Down))
        );
        assert_eq!(
            intent_for(Control::Left),
            Some(Intent::Navigate(NavDirection::Left))
        );
        assert_eq!(
            intent_for(Control::Right),
            Some(Intent::Navigate(NavDirection::Right))
        );
    }

    #[test]
    fn a_is_accept_and_b_is_back() {
        assert_eq!(intent_for(Control::A), Some(Intent::Accept));
        assert_eq!(intent_for(Control::B), Some(Intent::Back));
    }

    #[test]
    fn the_pointer_controls_are_not_menu_intents() {
        // Pad contact and clicks drive the laser; routing them through the menu state machine
        // as well would make every click do two things at once.
        for c in [
            Control::RPadClick,
            Control::LPadClick,
            Control::RPadTouch,
            Control::LPadTouch,
        ] {
            assert_eq!(
                intent_for(c),
                None,
                "{} should not be a menu intent",
                c.name()
            );
        }
    }

    #[test]
    fn no_control_silently_quits_the_session() {
        // Exhaustive: nothing in the map may produce a "leave" on its own. The way out is a
        // HUD row you have to navigate to and confirm.
        for c in Control::ALL {
            match intent_for(c) {
                Some(Intent::Back) => assert_eq!(c, Control::B),
                Some(_) | None => {}
            }
        }
    }

    #[test]
    fn every_intent_is_reachable_from_some_button() {
        // A shell state you cannot get into is dead code that still costs a code path.
        let all: Vec<Intent> = Control::ALL.into_iter().filter_map(intent_for).collect();
        for wanted in [
            Intent::Accept,
            Intent::Back,
            Intent::Close,
            Intent::Hide,
            Intent::ToggleHud,
            Intent::ToggleLauncher,
            Intent::Navigate(NavDirection::Up),
            Intent::Navigate(NavDirection::Down),
            Intent::Navigate(NavDirection::Left),
            Intent::Navigate(NavDirection::Right),
        ] {
            assert!(all.contains(&wanted), "{wanted:?} is unreachable");
        }
    }
}

/// A real keyboard's keys while a menu is open.
///
/// A menu takes the controller's buttons, and a keyboard's keys are the same thing with more of
/// them: the arrows walk it, Enter chooses, Escape backs out -- and in the launcher, letters
/// narrow what is on show. Without this they went to whatever window was behind the menu, which
/// was typed into by someone looking at a list of applications.
///
/// The X and Y keys are the X and Y buttons, for a Mac with no pad plugged in: on the window list
/// X hides, Y closes, and Y held forces an application to quit ([`ForceClose`]). Not where letters
/// are text: in the launcher they narrow it.
#[derive(Debug, Default)]
pub struct MenuKeys {
    shift: bool,
    /// The Y key, down since it was pressed on a menu that took it.
    y: bool,
    x: bool,
    /// The keys down now that a menu took as they went down: their coming up is the menu's as
    /// well, wherever it has gone by then. Enter starts an application and Escape closes a menu
    /// before the key is up, and the window behind was told of a key let go that it never saw
    /// pressed -- which a page may take for the Enter it waits for.
    taken: Vec<u32>,
}

impl MenuKeys {
    /// One key going down or up. `true` if the menu took it, and it is not the focused window's.
    ///
    /// A menu that is asking for text ([`Shell::wants_text`]) is not this one's: its keys are
    /// that text, which the caller already handles.
    pub fn key(&mut self, shell: &mut Shell, code: u32, pressed: bool, events: &mut Vec<ShellEvent>) -> bool {
        let took = self.takes(shell, code, pressed, events);
        self.note(code, pressed, took)
    }

    /// Whether the key is a menu's: as it goes down, `took` it now; as it comes up, as it went down.
    fn note(&mut self, code: u32, pressed: bool, took: bool) -> bool {
        let was = self.taken.iter().position(|c| *c == code).map(|at| self.taken.swap_remove(at)).is_some();
        if pressed && took {
            self.taken.push(code);
        }
        if pressed { took } else { was }
    }

    fn takes(&mut self, shell: &mut Shell, code: u32, pressed: bool, events: &mut Vec<ShellEvent>) -> bool {
        use spatiand_shell::keyboard as kb;
        if matches!(code, kb::KEY_LEFTSHIFT | 54) {
            self.shift = pressed;
            return false;
        }
        // Let go of wherever it was let go: a key the menu never sees come up must not stay held,
        // as the force-quit is counted from it.
        if !pressed {
            match code {
                KEY_Y => self.y = false,
                KEY_X => self.x = false,
                _ => {}
            }
        }
        if !shell.menu_is_open() || shell.wants_text() {
            return false;
        }
        // (A key let go of is let go of wherever it went down: `note`.)
        if !pressed {
            return false;
        }
        // Once for a press, as a button is: a key that repeats would close the window it closed,
        // and then the one the list moved on to.
        if !shell.searches() && matches!(code, KEY_Y | KEY_X) {
            let held = if code == KEY_Y { &mut self.y } else { &mut self.x };
            if !std::mem::replace(held, true) {
                let intent = if code == KEY_Y { Intent::Close } else { Intent::Hide };
                events.extend(shell.handle(intent));
            }
            return true;
        }
        let intent = match code {
            103 => Some(Intent::Navigate(NavDirection::Up)),
            108 => Some(Intent::Navigate(NavDirection::Down)),
            105 => Some(Intent::Navigate(NavDirection::Left)),
            106 => Some(Intent::Navigate(NavDirection::Right)),
            kb::KEY_ENTER | 96 => Some(Intent::Accept),
            1 => Some(Intent::Back),
            _ => None,
        };
        if let Some(intent) = intent {
            events.extend(shell.handle(intent));
            return true;
        }
        if shell.searches() {
            if code == kb::KEY_BACKSPACE {
                shell.query_backspace();
            } else if let Some(text) = typed_by(code, self.shift) {
                shell.type_query(text);
            }
        }
        true
    }

    /// A real keyboard's key while a menu asks for text ([`Shell::wants_text`]) -- a computer's
    /// address: its letters are that text, Backspace takes one back, Enter sends it, and Escape
    /// backs out of it as B does. `true` if the menu took it, which it does with every key that
    /// goes down while it asks: nothing typed there goes on to a window -- but the letting go of
    /// a key held in one since before.
    ///
    /// Before, only characters reached it (the Beam Pro's phone types characters), and a Mac's
    /// keyboard, which sends keys, could neither type an address nor get out of the page
    /// (littleotter, 2026-11-09); a keyboard plugged into the Deck typed into the window behind.
    pub fn text(&mut self, shell: &mut Shell, code: u32, pressed: bool, events: &mut Vec<ShellEvent>) -> bool {
        use spatiand_shell::keyboard as kb;
        if matches!(code, kb::KEY_LEFTSHIFT | 54) {
            self.shift = pressed;
        }
        if !shell.wants_text() {
            return false;
        }
        if pressed {
            match code {
                kb::KEY_BACKSPACE => shell.type_backspace(),
                kb::KEY_ENTER | 96 => events.extend(shell.type_enter()),
                1 => events.extend(shell.handle(Intent::Back)),
                _ => {
                    if let Some(text) = typed_by(code, self.shift) {
                        shell.type_text(text);
                    }
                }
            }
        }
        self.note(code, pressed, true)
    }

    /// Is the Y key down, as a menu took it?
    pub fn y_held(&self) -> bool {
        self.y
    }
}

/// How long Y is held on the window list before the application is killed outright.
const FORCE_CLOSE_HOLD: Duration = Duration::from_secs(5);

/// Holding Y on the window list kills the application outright. The way out of an application
/// that ignores a close request -- a game that has stopped drawing, a dialog with no buttons
/// reachable -- without a terminal, which in a headset there is not. Long enough that it cannot
/// be done by accident while pressing Y to close.
#[derive(Debug, Default)]
pub struct ForceClose {
    /// When Y went down, on which window. No window once it is spent: a window that answered the
    /// press by closing, or was killed, is gone, and the list has moved on to one nobody chose.
    held: Option<(Instant, Option<usize>)>,
}

impl ForceClose {
    /// A turn of the loop: `held` is whether Y, the button or the key, is down.
    pub fn tick(&mut self, state: &mut Spatiand, shell: &Shell, remotes: &crate::remote::Remotes, held: bool) {
        if !held || shell.mode() != Mode::Switcher {
            self.held = None;
            return;
        }
        let selected = shell.switcher().activate();
        let (since, target) = self.held.get_or_insert_with(|| (Instant::now(), selected));
        if *target != selected {
            *target = None;
        }
        let Some(id) = *target else { return };
        if since.elapsed() < FORCE_CLOSE_HOLD {
            return;
        }
        *target = None;
        let Some(window) = state.space.elements().find(|w| state.layout.id_of(w) == Some(id)).cloned() else { return };
        let title = state.display_title(&window);
        if let Some(app_id) = state.app_id_of(&window).filter(|id| id.starts_with("remote.")) {
            #[cfg(target_os = "macos")]
            if crate::mac::is_mac_window(&app_id) {
                log::warn!("force-quitting {title} on this Mac");
                crate::mac::force_quit(&app_id);
                return;
            }
            log::warn!("force-closing {title} on its host");
            remotes.force_quit(&app_id);
            return;
        }
        end_application(state, &window, &title);
    }
}

/// The application of `window` ended outright, as asked for a second time: its process killed --
/// or, where that cannot be, its connection to the room closed, and its windows go with that.
fn end_application(state: &mut Spatiand, window: &smithay::desktop::Window, title: &str) {
    match state.pid_of(window) {
        // SIGKILL rather than SIGTERM: this is the second ask, and the first one was the
        // polite one.
        Some(pid) => match unsafe { libc::kill(pid as i32, libc::SIGKILL) } {
            0 => return log::warn!("force-closing {title} (pid {pid})"),
            // Said, and not that it is closing: Android refuses the room a program that was
            // not started by it (adb's run-as).
            _ => log::warn!("cannot force-close {title} (pid {pid}): {}", std::io::Error::last_os_error()),
        },
        // Every application of the Mac's room: its connections say no process there
        // (`Spatiand::client_pid`), and one that had stopped answering could not be ended.
        None => log::warn!("cannot force-close {title}: no process id"),
    }
    if state.disconnect(window) {
        log::warn!("{title} is disconnected from the room instead: its windows close");
    }
}

/// What a key types, on the layout the on-screen keyboard draws: one character, or nothing for
/// a key that is not a character's.
fn typed_by(code: u32, shift: bool) -> Option<&'static str> {
    use spatiand_shell::keyboard as kb;
    if code == 57 {
        return Some(" ");
    }
    kb::ROWS
        .iter()
        .flat_map(|row| row.iter())
        .find(|key| key.code == code)
        .map(|key| key.face(shift))
        .filter(|face| face.chars().count() == 1)
}

/// An emoji's key of the on-screen keyboard pressed: its text typed -- into the shell's own field
/// or the launcher's filter where one is open, else into whatever has the keyboard
/// ([`crate::typed_text`]) -- and counted among the ones used most, which is kept. Whether `key`
/// was an emoji's; any other key is the caller's still.
pub fn press_emoji(
    state: &mut crate::state::Spatiand,
    shell: &mut Shell,
    keyboard: &mut spatiand_shell::Keyboard,
    prefs: &mut crate::prefs::Prefs,
    key: &spatiand_shell::Key,
    time_ms: u32,
) -> bool {
    let Some(text) = keyboard.text_of(key) else { return false };
    // A menu that takes no text has the keys all the same: typed nowhere, as a letter is.
    if shell.menu_is_open() && !shell.wants_text() && !shell.searches() {
        return true;
    }
    keyboard.press(key);
    if shell.wants_text() {
        shell.type_text(text);
    } else if shell.searches() {
        shell.type_query(text);
    } else {
        state.attention.stir();
        let seat = state.seat.clone();
        crate::typed_text::type_text(&seat, state, text, time_ms);
    }
    prefs.emoji_frequent = keyboard.frequent();
    prefs.save();
    true
}

/// Whether the on-screen keyboard has the pointer although a menu is open: while the launcher is
/// ([`Shell::searches`]) with the keyboard up, where what is typed narrows its bubbles.
///
/// An open menu takes the pointer from everything else, and the keyboard was part of everything
/// else: only a menu that cannot be got past without typing ([`Shell::wants_text`]) left it the
/// pointer. The launcher is not one of those -- nothing has to be typed in it -- so with it open
/// the keyboard was drawn and could not be pressed, and a press on one of its keys was a press
/// "on no bubble", which is Back: the launcher closed. A real keyboard narrowed the bubbles all
/// the while (the owner on the Mac, 2026-12-03: "the virtual keyboard does not usable to type in
/// the filter of the application menu"). So here the ray is asked about the keyboard first, and
/// about the bubbles only where it is not on it; every room loop asks this.
pub fn keyboard_takes_pointer(shell: &Shell, keyboard: &spatiand_shell::Keyboard) -> bool {
    shell.searches() && keyboard.open
}

/// The on-screen keyboard pressed at `(u, v)` of its plate while [`keyboard_takes_pointer`]: the
/// key there typed into the launcher as a real keyboard's is ([`stroke_in_launcher`]), a modifier
/// latched. The key, for the caller to show pressed and to click for; `None` where there is no
/// key, or it is one with nothing to do here -- the mic (there is no dictating into the
/// launcher), the sound toggle and the border, which wait until the launcher has closed.
pub fn press_keyboard_in_launcher(
    shell: &mut Shell,
    keyboard: &mut spatiand_shell::Keyboard,
    u: f64,
    v: f64,
    events: &mut Vec<ShellEvent>,
) -> Option<&'static spatiand_shell::Key> {
    use spatiand_shell::keyboard as kb;
    if !keyboard_takes_pointer(shell, keyboard) {
        return None;
    }
    let Some(kb::Target::Key(key)) = keyboard.target_at(u, v) else {
        return None;
    };
    if key.role == kb::Role::Dictate {
        return None;
    }
    if let Some(text) = keyboard.text_of(key) {
        // (Not counted among the ones used most: there is no file to keep it in from here.)
        shell.type_query(text);
    } else if let Some(stroke) = keyboard.press(key) {
        events.extend(stroke_in_launcher(shell, key, &stroke));
    }
    keyboard.after_press(key);
    Some(key)
}

/// A key of the on-screen keyboard pressed while the launcher is open, as a real keyboard's is
/// there ([`MenuKeys::key`]): its letter narrows the bubbles, backspace widens them again, Enter
/// opens what is under the cursor (the best match, after typing), Escape backs out as B does
/// (what was typed first, then a level, then the launcher), and the arrows move the cursor.
pub fn stroke_in_launcher(
    shell: &mut Shell,
    key: &spatiand_shell::Key,
    stroke: &spatiand_shell::keyboard::Stroke,
) -> Option<ShellEvent> {
    use spatiand_shell::keyboard as kb;
    match stroke.code {
        kb::KEY_BACKSPACE => shell.query_backspace(),
        kb::KEY_ENTER => return shell.handle(Intent::Accept),
        kb::KEY_ESC => return shell.handle(Intent::Back),
        103 => return shell.handle(Intent::Navigate(NavDirection::Up)),
        108 => return shell.handle(Intent::Navigate(NavDirection::Down)),
        105 => return shell.handle(Intent::Navigate(NavDirection::Left)),
        106 => return shell.handle(Intent::Navigate(NavDirection::Right)),
        // Nothing to go to: not a letter of a name either.
        kb::KEY_TAB => {}
        57 => shell.type_query(" "),
        _ => {
            let face = key.face(stroke.shift);
            if face.chars().count() == 1 {
                shell.type_query(face);
            }
        }
    }
    None
}
