//! The shell by machine-made histories: every intent, the pointer, the keys, and the world changing
//! under them -- applications, windows, computers, devices, settings that come and go while a menu
//! is open -- in seeded sequences, each step held to what is true of the shell whatever happened.
//! `SPATIAND_HISTORIES` says how many seeds (each of 400 steps); `SPATIAND_HISTORY` one of them.

use crate::*;

struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn of<T: Clone>(&mut self, list: &[T]) -> T {
        list[self.below(list.len())].clone()
    }

    /// How many of a list there are: mostly few, now and then none, or more than a screen of them.
    fn many(&mut self) -> usize {
        match self.below(12) {
            0 | 1 => 0,
            2 | 3 => 1,
            4 => 11 + self.below(4),
            5 => 60,
            _ => 1 + self.below(6),
        }
    }
}

const NAMES: &[&str] = &["Firefox", "firefox", "", " ", "İstanbul", "ẞtraße", "日本語", "عربى", "Visual Studio Code", "\u{1F600}", "a", "A", "Zed", "x\u{301}", "Notes"];

fn apps(dice: &mut Dice) -> Vec<AppEntry> {
    (0..dice.many())
        .map(|_| {
            let name = dice.of(NAMES);
            AppEntry { name: name.into(), exec: format!("run{}", dice.below(30)), icon: None, categories: Vec::new(), working_dir: None }
        })
        .collect()
}

fn tabs(dice: &mut Dice) -> Vec<HostTab> {
    let hosts = if dice.one_in(3) { 0 } else { 1 + dice.below(3) };
    let mut from = dice.below(5);
    (0..hosts)
        .map(|_| {
            from += 1;
            let apps = (0..dice.many()).map(|i| RemoteEntry { id: format!("id{i}"), name: dice.of(NAMES).into(), icon: None }).collect();
            HostTab { label: dice.of(NAMES).into(), address: format!("host{}", from % 5), online: dice.one_in(2), apps, note: String::new() }
        })
        .collect()
}

fn windows(dice: &mut Dice) -> Vec<WindowEntry> {
    let n = dice.many();
    let current = dice.below(n + 1);
    (0..n)
        .map(|i| WindowEntry { id: i * 3 + dice.below(3), title: dice.of(NAMES).into(), current: i == current, hidden: dice.one_in(4), pinned: dice.one_in(4), room: dice.one_in(6), screen: dice.one_in(5), heading: false })
        .collect()
}

fn ai_view(dice: &mut Dice) -> AiView {
    let model = |dice: &mut Dice| dice.of(&["", "m1", "m2", "m3", "gone"]).to_string();
    let effort = |dice: &mut Dice| dice.of(&["", "", "low", "high", "on"]).to_string();
    AiView {
        hemera: dice.of(&["", "http://h:1"]).into(),
        everyday: model(dice),
        larger: model(dice),
        cleanup: model(dice),
        everyday_effort: effort(dice),
        larger_effort: effort(dice),
        cleanup_effort: effort(dice),
        reading: model(dice),
        languages: vec!["en".into()],
        words: (0..dice.below(5)).map(|i| format!("word{i}")).collect(),
        learnt: (0..dice.below(5)).map(|i| LearntWord { word: format!("w{i}"), note: String::new(), heard: (0..dice.below(3)).map(|h| format!("h{h}")).collect() }).collect(),
        gathered: 3,
        read_by_itself: true,
        first_language: dice.of(&["en", "id", "xx", ""]).into(),
        second_language: dice.of(&["en", "id", "xx", ""]).into(),
        pal_host: dice.of(&["", "aa", "cc"]).into(),
        hosts: (0..dice.below(3)).map(|i| (["aa", "bb", "cc"][i].to_string(), "h".to_string())).collect(),
    }
}

fn offered(dice: &mut Dice) -> Offered {
    let models: Vec<String> = ["m1", "m2", "m3"].iter().filter(|_| !dice.one_in(3)).map(|m| m.to_string()).collect();
    Offered {
        asking: dice.one_in(3),
        readers: models.clone(),
        reader_default: None,
        efforts: models.iter().filter(|_| dice.one_in(2)).map(|m| Efforts { model: m.clone(), choices: vec!["low".into(), "high".into()], default: None }).collect(),
        models,
        trouble: None,
    }
}

/// How many rows the menu on show has, and whether the one at `i` can be stood on.
fn rows(s: &Shell) -> (usize, Box<dyn Fn(usize) -> bool + '_>) {
    let any = |n: usize| (n, Box::new(|_| true) as Box<dyn Fn(usize) -> bool>);
    match s.mode() {
        Mode::Hud => any(s.hud().items().len()),
        Mode::Environment => any(s.environments().rows().len()),
        Mode::Files => any(s.files().rows().len()),
        Mode::Launcher => any(s.launcher().len()),
        Mode::Switcher => (s.switcher().entries().len(), Box::new(|i| !s.switcher().entries()[i].heading)),
        Mode::Hosts => any(s.hosts().len()),
        Mode::Bluetooth => any(s.bluetooth().len()),
        Mode::Pinned => any(s.pinned().items().len()),
        Mode::LookAndFeel => any(s.look_and_feel().items().len()),
        Mode::Ai => (s.ai().rows().len(), Box::new(|i| !s.ai().rows()[i].heading)),
        Mode::Audio => any(s.audio().items().len()),
        Mode::AppMenu => any(s.app_menu().items().len()),
        Mode::WindowMenu => any(s.window_menu().rows().len()),
        Mode::Controller | Mode::World => any(0),
    }
}

/// What the launcher's open bubble is, the machine it is in, and what was typed: what a change in
/// what there is must leave alone, for the press that is on its way.
fn place(l: &Launcher) -> (String, String, Option<String>, usize) {
    let level = match l.level() {
        Level::Host(i) => l.hosts()[*i].address.clone(),
        level => format!("{level:?}"),
    };
    let on = l.clone().activate().map(|launch| format!("{launch:?}"));
    (level, l.query().to_string(), on, l.cursor())
}

/// Whether what the launcher was on, `before`, is still what it is on -- if it is still there.
/// (Opened and not moved in, it may go to where the top now is.)
fn kept(before: &(String, String, Option<String>, usize), l: &Launcher) -> Result<(), String> {
    let after = place(l);
    let there = match before.0.as_str() {
        "Machines" | "Own" | "Local" => true,
        address => l.hosts().iter().any(|h| h.address == *address),
    };
    if there && before.1 != after.1 {
        return Err(format!("what was typed is gone: {before:?} -> {after:?}"));
    }
    let Some(on) = before.2.as_ref().filter(|_| before.3 > 0 || !before.1.is_empty()) else { return Ok(()) };
    let mut walk = l.clone();
    let still = (0..l.len()).any(|i| {
        while walk.cursor() / launcher::PAGE_SIZE < i / launcher::PAGE_SIZE && walk.step(NavDirection::Down) {}
        walk.select(i);
        walk.clone().activate().map(|launch| format!("{launch:?}")).as_ref() == Some(on)
    });
    if still && after.2.as_ref() != Some(on) {
        return Err(format!("the launcher was on {before:?} and is on {after:?}"));
    }
    Ok(())
}

/// What is true of the shell whatever happened.
fn holds(s: &Shell) -> Result<(), String> {
    let (n, stands) = rows(s);
    if let Some(at) = s.menu_cursor() {
        if n > 0 && at >= n {
            return Err(format!("the cursor of {:?} is at {at} of {n} rows", s.mode()));
        }
        if n > 0 && !stands(at) {
            return Err(format!("the cursor of {:?} is on a heading, {at}", s.mode()));
        }
    }
    if s.mode() == Mode::Launcher {
        let l = s.launcher();
        if l.len() != l.bubbles().len() || l.placements().len() != l.visible().len() {
            return Err("the launcher's bubbles and what is on show do not agree".into());
        }
        if !l.is_empty() && (l.placements().last().map(|(i, _)| *i) != Some(l.cursor()) || l.focused_label().is_none()) {
            return Err("the launcher's cursor is not on the page on show".into());
        }
    }
    if s.mode() == Mode::Ai {
        s.ai().detail();
        s.ai().title();
    }
    Ok(())
}

fn play(seed: u64, steps: usize) -> Result<(), String> {
    let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let dice = &mut dice;
    let mut s = Shell::new(apps(dice), DesktopPanels { network: dice.one_in(2), bluetooth: true }, dice.one_in(2));
    s.offer_audio();
    let mut trail: std::collections::VecDeque<String> = Default::default();
    for step in 0..steps {
        let what = dice.below(43);
        let mut event = None;
        let mode = s.mode();
        // The one computer or device a second press forgets: the row says so.
        let armed = match mode {
            Mode::Hosts => s.hosts().rows().iter().enumerate().find(|(i, _)| s.hosts().is_armed(*i)).map(|(_, r)| r.address.clone()),
            Mode::Bluetooth => s.bluetooth().devices().iter().enumerate().find(|(i, _)| s.bluetooth().is_armed(*i)).map(|(_, d)| d.address.clone()),
            _ => None,
        };
        let was = (mode == Mode::Launcher).then(|| place(s.launcher()));
        let did = match what {
            0..=13 => {
                let d = dice.of(&[NavDirection::Up, NavDirection::Down, NavDirection::Down, NavDirection::Left, NavDirection::Right]);
                event = s.handle(Intent::Navigate(d));
                format!("{d:?}")
            }
            14..=20 => {
                event = s.handle(Intent::Accept);
                "A".into()
            }
            21 | 22 => {
                event = s.handle(Intent::Back);
                "B".into()
            }
            23 => {
                let i = dice.of(&[Intent::ToggleHud, Intent::ToggleLauncher, Intent::ToggleLauncher, Intent::ToggleSwitcher]);
                if i == Intent::ToggleSwitcher {
                    s.set_windows(windows(dice));
                }
                event = s.handle(i);
                format!("{i:?}")
            }
            24 | 25 => {
                event = s.handle(Intent::Close);
                "Y".into()
            }
            26 => {
                event = s.handle(Intent::Hide);
                "X".into()
            }
            27 => {
                let i = dice.below(30);
                let moved = s.point(i);
                if moved && s.menu_cursor() != Some(i) {
                    return Err(format!("step {step}: pointed at {i}, the cursor is at {:?}", s.menu_cursor()));
                }
                format!("point {i}")
            }
            28 => {
                let text = dice.of(&["f", "a", "vsc", " ", "1", "123456", "host", "İ", "\u{8}", "日"]);
                s.type_query(text);
                s.type_text(text);
                format!("type {text:?}")
            }
            29 => {
                s.query_backspace();
                s.type_backspace();
                "backspace".into()
            }
            30 => {
                event = s.type_enter();
                "enter".into()
            }
            31 => {
                let new = tabs(dice);
                let rows = new.iter().map(|t| HostRow { label: t.label.clone(), address: t.address.clone(), status: HostStatus::Online }).collect();
                let say = format!("hosts {:?}", new.iter().map(|t| (&t.address, t.apps.len())).collect::<Vec<_>>());
                s.set_hosts(rows, new);
                say
            }
            32 => {
                let new = apps(dice);
                let say = format!("apps {}", new.len());
                s.set_apps(new);
                say
            }
            33 => {
                let new = if dice.one_in(3) { Vec::new() } else { apps(dice) };
                let say = format!("own {}", new.len());
                s.set_own_apps(new, None);
                say
            }
            34 => {
                s.refresh_windows(windows(dice));
                format!("windows {}", s.switcher().entries().len())
            }
            35 => {
                s.set_ai(ai_view(dice));
                "ai view".into()
            }
            36 => {
                s.set_ai_offered(offered(dice));
                "ai offered".into()
            }
            37 => {
                let devices: Vec<(String, bool, bool)> = (0..dice.many()).map(|_| (dice.of(NAMES).to_string(), dice.one_in(2), dice.one_in(3))).collect();
                s.set_audio(&devices);
                let from = dice.below(4);
                let devices = (0..dice.below(5)).map(|i| DeviceRow { label: dice.of(NAMES).into(), address: format!("bt{}", (from + i) % 6), kind: String::new(), connected: dice.one_in(2), battery: None }).collect();
                let busy = if dice.one_in(4) { vec![format!("bt{}", dice.below(6))] } else { Vec::new() };
                s.set_bluetooth(BluetoothView { powered: dice.of(&[None, Some(true), Some(false)]), devices, note: String::new(), busy });
                "devices".into()
            }
            38 => {
                let entries: Vec<EnvironmentEntry> = (0..dice.many()).map(|i| EnvironmentEntry { label: dice.of(NAMES).into(), choice: EnvironmentChoice::File(i) }).collect();
                s.set_environments(entries, dice.of(&[EnvironmentChoice::Blank, EnvironmentChoice::File(3)]));
                let finished = dice.one_in(2);
                s.set_pairing(PairingView { finished, succeeded: finished && dice.one_in(2), ..Default::default() });
                "environments, pairing".into()
            }
            39 | 40 => {
                // Pointed at and pressed, as most rows are.
                let (n, _) = rows(&s);
                s.point(dice.below(n));
                event = s.handle(Intent::Accept);
                "point, A".into()
            }
            41 => {
                // One of the settings' cards.
                let card = dice.of(&[HudAction::OpenAi, HudAction::OpenAi, HudAction::OpenHosts, HudAction::OpenBluetooth, HudAction::OpenLookAndFeel, HudAction::OpenAudio, HudAction::OpenSwitcher, HudAction::ControllerLayout]);
                if s.mode() != Mode::Hud {
                    s.handle(Intent::ToggleHud);
                }
                let at = s.hud().items().iter().position(|i| i.action == card).ok_or("no such card")?;
                s.point(at);
                event = s.handle(Intent::Accept);
                format!("{card:?}")
            }
            _ => match dice.below(4) {
                0 => {
                    event = s.open_window_menu(dice.below(9), WindowState { pinned: dice.one_in(2), on_screen: dice.of(&[None, Some(true)]), ..Default::default() });
                    "window menu".into()
                }
                1 => {
                    let rows: Vec<(String, String)> = (0..dice.below(4)).map(|i| (format!("row{i}"), String::new())).collect();
                    s.open_app_menu("menu", &rows);
                    "app menu".into()
                }
                2 => {
                    s.offer_compass();
                    s.close_app_menu();
                    "compass".into()
                }
                _ => {
                    event = s.put_away();
                    "put away".into()
                }
            },
        };
        trail.push_back(format!("{did} -> {:?}", s.mode()));
        if trail.len() > 12 {
            trail.pop_front();
        }
        let fail = |why: String, trail: &std::collections::VecDeque<String>| Err(format!("seed {seed} step {step}: {why}\n  {}", trail.iter().cloned().collect::<Vec<_>>().join("\n  ")));
        // The room answers.
        match &event {
            Some(ShellEvent::ListDirectory(_)) => {
                let entries = (0..dice.many()).map(|i| FileEntry { name: format!("f{i}"), is_directory: dice.one_in(2) }).collect();
                s.show_directory("dir".into(), entries);
            }
            Some(ShellEvent::Hud(HudAction::OpenSwitcher)) => s.set_windows(windows(dice)),
            Some(ShellEvent::Hud(HudAction::AppMenuBack)) => s.close_app_menu(),
            Some(ShellEvent::Controller(ControllerIntent::Back)) => {
                s.close_controller();
            }
            Some(ShellEvent::ForgetHost(a)) | Some(ShellEvent::Bluetooth(BluetoothAction::Forget(a))) => {
                if armed.as_ref() != Some(a) {
                    return fail(format!("{a} is forgotten, asked was {armed:?}"), &trail);
                }
            }
            Some(ShellEvent::FocusWindow(id)) | Some(ShellEvent::CloseWindow(id)) if *id > 10_000 => return fail("a heading was chosen".into(), &trail),
            _ => {}
        }
        if let (Some(was), 31..=33) = (&was, what) {
            if let Err(why) = kept(was, s.launcher()) {
                return fail(why, &trail);
            }
        }
        if let Err(why) = holds(&s) {
            return fail(why, &trail);
        }
        // Now and then: B until the world is back.
        if dice.one_in(25) {
            let from = format!("{:?}, {:?}, {:?}", s.mode(), s.launcher().level(), s.ai().page());
            let mut presses = 0;
            while s.mode() != Mode::World {
                match s.handle(Intent::Back) {
                    Some(ShellEvent::Hud(HudAction::AppMenuBack)) => s.close_app_menu(),
                    Some(ShellEvent::Controller(ControllerIntent::Back)) => {
                        s.close_controller();
                    }
                    _ => {}
                }
                if let Err(why) = holds(&s) {
                    return fail(format!("after B from {from}: {why}"), &trail);
                }
                presses += 1;
                if presses > 8 {
                    return fail(format!("B does not lead out of {from}"), &trail);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn whatever_happens_the_cursor_is_on_something_and_b_leads_out() {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    if let Some(seed) = number("SPATIAND_HISTORY") {
        play(seed, 400).unwrap_or_else(|why| panic!("{why}"));
        return;
    }
    let seeds = number("SPATIAND_HISTORIES").unwrap_or(300);
    let wrong: Vec<String> = (1..=seeds).filter_map(|seed| play(seed, 400).err()).collect();
    let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
    for why in &wrong {
        let kind = why.lines().next().unwrap_or("").split_once(": ").map_or("", |(_, k)| k);
        let kind: String = kind.split(" (").next().unwrap_or("").chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).collect();
        *kinds.entry(kind).or_default() += 1;
    }
    assert!(wrong.is_empty(), "{} of {seeds} histories went wrong: {kinds:#?}\nthe first: {}", wrong.len(), wrong[0]);
}

/// The keyboard: whatever is pressed on it, every key on its face is where a press finds it, no two
/// are told apart by one code, and the emoji on show are some.
#[test]
fn whatever_is_pressed_the_keyboards_face_and_its_presses_agree() {
    use keyboard::*;
    for seed in 1..=60u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut kb = Keyboard { emoji_key: !dice.one_in(4), ..Default::default() };
        let fonts = dice.below(4);
        for step in 0..300 {
            let layout = kb.layout();
            let (key, cell) = layout[match dice.below(3) {
                0 => layout.len() - 1 - dice.below(8),
                _ => dice.below(layout.len()),
            }];
            let hit = kb.key_at(cell.u, cell.v).map(|k| k.code);
            assert_eq!(hit, Some(key.code), "seed {seed} step {step}: {} is drawn where {hit:?} is pressed", key.label);
            let was = (kb.shift, kb.ctrl, kb.alt);
            let stroke = kb.press(key);
            assert_eq!(stroke.is_some(), key.role == Role::Normal);
            assert!(stroke.is_none_or(|s| (s.shift, s.ctrl, s.alt) == was && s.code < 0x300));
            assert_eq!(kb.text_of(key).is_some(), key.role == Role::Emoji);
            kb.after_press(key);
            // As the room does the first time the emoji are drawn: a font that has all, few or none.
            if kb.emoji.is_some() {
                kb.emoji_drawn(|e| [true, e.chars().count() == 1, e == "\u{1F600}", false][fonts]);
            }
            let mut codes: Vec<u32> = kb.layout().iter().map(|(k, _)| k.code).collect();
            codes.sort_unstable();
            assert!(codes.windows(2).all(|w| w[0] != w[1]), "seed {seed} step {step}");
            if let Some(at) = kb.emoji {
                assert!(at.page == 0 || at.page * EMOJI_ACROSS * EMOJI_ROWS < kb.emoji_in(at.group).len(), "seed {seed} step {step}: {at:?} is past the last");
                assert!(!kb.is_latched(&ROWS[3][0]), "a latch carried in");
            }
            assert!(kb.frequent_counts.len() <= 2 * EMOJI_ACROSS * EMOJI_ROWS);
            if dice.one_in(60) {
                let kept = kb.frequent();
                kb.set_frequent(&kept);
                assert_eq!(kb.frequent(), kept);
            }
        }
    }
}
