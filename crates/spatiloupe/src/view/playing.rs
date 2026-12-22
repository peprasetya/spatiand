//! A motion's controls: play and pause, where in it (a bar to drag along), how fast, over and over
//! or once, and which figure plays it -- the neutral one, the model's own, Spati or a pal's.

use std::sync::Arc;
use std::time::Instant;

use spatiand_app::ui::{theme, Button, Icon, Input, Menu, MenuSaid, Painter, Rect, Row};
use spatiand_app::{Gl, Key};
use spatiand_figure::pals::Choice;

use crate::model::moving::{Loaded, Moving, Source, Wear};
use crate::model::Scene;

/// How fast it can be played, in turn.
const SPEEDS: [f32; 5] = [0.25, 0.5, 1.0, 1.5, 2.0];

pub struct Playing {
    pub source: Arc<Source>,
    pub wear: Wear,
    pub choices: Vec<Choice>,
    pub moving: Moving,
    /// Seconds into it.
    pub time: f32,
    pub playing: bool,
    pub speed: f32,
    pub looping: bool,
    ticked: Instant,
    /// The moment the figure was last posed for, on the GPU.
    pub posed: Option<f32>,
    play: Button,
    speed_button: Button,
    loop_button: Button,
    figure_button: Button,
    /// Where the controls were drawn, and the bar to drag along in them.
    pub bar: Rect,
    track: Rect,
    scrubbing: bool,
    pub menu: Option<Menu>,
    /// A figure being read, to play it on.
    pub wearing: Option<Wear>,
    /// Why the last figure asked for could not play it.
    pub trouble: Option<String>,
}

/// What a press or a key on the controls came to.
pub enum Said {
    /// Not the controls'.
    Pass,
    Taken,
    /// Another figure, to be read and to play it.
    Wear(Wear),
}

impl Playing {
    /// Opened: from the start, playing, over and over unless it says it is played once.
    pub fn new(loaded: Loaded) -> (Playing, Scene) {
        let looping = true;
        let Loaded { source, wear, choices, moving, scene } = loaded;
        let playing = Playing {
            source,
            wear,
            choices,
            moving,
            time: 0.0,
            playing: true,
            speed: 1.0,
            looping,
            ticked: Instant::now(),
            posed: None,
            play: Button::default(),
            speed_button: Button::default(),
            loop_button: Button::default(),
            figure_button: Button::default(),
            bar: Rect::default(),
            track: Rect::default(),
            scrubbing: false,
            menu: None,
            wearing: None,
            trouble: None,
        };
        (playing, scene)
    }

    /// Another figure come to play it: where it was, as it was.
    pub fn worn(&mut self, result: Result<Loaded, String>) -> Option<Scene> {
        self.wearing = None;
        match result {
            Ok(loaded) => {
                self.wear = loaded.wear;
                self.choices = loaded.choices;
                self.moving = loaded.moving;
                self.time = self.time.min(self.moving.duration);
                self.posed = None;
                self.trouble = None;
                Some(loaded.scene)
            }
            Err(why) => {
                self.trouble = Some(why);
                None
            }
        }
    }

    /// Time moved on, if it is playing: `true` when the figure is to be posed anew.
    pub fn tick(&mut self) -> bool {
        let dt = self.ticked.elapsed().as_secs_f32().min(0.1);
        self.ticked = Instant::now();
        if !self.playing || self.scrubbing {
            return self.posed != Some(self.time);
        }
        let length = self.moving.duration;
        self.time += dt * self.speed;
        if self.time >= length {
            if self.looping && length > 0.0 {
                self.time %= length;
            } else {
                self.time = length;
                self.playing = false;
            }
        }
        true
    }

    pub fn wants_frames(&self) -> bool {
        self.playing || self.scrubbing || self.posed != Some(self.time)
    }

    fn toggle(&mut self) {
        if !self.playing && self.time >= self.moving.duration {
            self.time = 0.0;
        }
        self.playing = !self.playing;
        self.ticked = Instant::now();
    }

    fn faster(&mut self, by: i32) {
        let now = SPEEDS.iter().position(|s| (*s - self.speed).abs() < 1e-3).unwrap_or(2) as i32;
        let next = if by == 0 { (now + 1) % SPEEDS.len() as i32 } else { (now + by).clamp(0, SPEEDS.len() as i32 - 1) };
        self.speed = SPEEDS[next as usize];
    }

    fn step(&mut self, frames: i32) {
        self.playing = false;
        self.time = (self.time + frames as f32 / 30.0).clamp(0.0, self.moving.duration);
    }

    /// The figures it can be played on, in order: the model's own, the neutral one, Spati, the
    /// other pals'.
    pub fn wears(&self) -> Vec<Wear> {
        let mut out = Vec::new();
        if self.source.own.is_some() {
            out.push(Wear::Own);
        }
        if self.source.motion.is_some() {
            out.push(Wear::Neutral);
            out.push(Wear::Spati);
            out.extend(self.choices.iter().cloned().map(Wear::Pal));
        }
        out
    }

    fn next_wear(&self) -> Option<Wear> {
        let all = self.wears();
        let now = all.iter().position(|w| *w == self.wear)?;
        all.get((now + 1) % all.len()).filter(|w| **w != self.wear).cloned()
    }

    /// `1.2 / 3.0 s`.
    pub fn clock(&self) -> String {
        format!("{:.1} / {:.1} s", self.time, self.moving.duration)
    }

    fn speed_words(&self) -> String {
        let s = self.speed;
        if (s - s.round()).abs() < 1e-3 { format!("{}\u{d7}", s as i32) } else { format!("{s}\u{d7}") }
    }

    /// The controls along the window's foot, their bottom at `bottom`.
    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, all: Rect, bottom: f32, alpha: f32) {
        let h = Button::HEIGHT + 20.0;
        let bar = Rect::new(all.x + 28.0, bottom - h, all.w - 56.0, h);
        self.bar = bar;
        spatiand_app::ui::look::glass(p, gl, bar, 22.0, alpha);
        let mut inner = bar.inset(10.0);
        let play = inner.take_left(Button::HEIGHT);
        self.play.draw_icon(p, gl, play, if self.playing { Icon::Pause } else { Icon::Play }, "");
        inner.take_left(14.0);
        // On the right: which figure, over and over or once, how fast.
        let figure_words = match &self.wearing {
            Some(w) => format!("{}\u{2026}", w.words()),
            None => self.wear.words(),
        };
        let fw = Button::icon_width(p, gl, &figure_words).min(inner.w * 0.35);
        let figure = inner.take_right(fw);
        self.figure_button.draw_icon(p, gl, figure, Icon::Figure, &figure_words);
        inner.take_right(10.0);
        let loop_rect = inner.take_right(Button::HEIGHT);
        self.loop_button.focused = self.looping;
        self.loop_button.draw_icon(p, gl, loop_rect, Icon::Repeat, "");
        self.loop_button.focused = false;
        inner.take_right(10.0);
        let speed = self.speed_words();
        let sw = Button::width(p, gl, "0.25\u{d7}");
        let speed_rect = inner.take_right(sw);
        self.speed_button.draw(p, gl, speed_rect, &speed);
        inner.take_right(14.0);
        let clock = self.clock();
        let cw = p.measure(gl, "00.0 / 00.0 s", theme::DETAIL_EM, 8192.0).0 + 8.0;
        let clock_rect = inner.take_right(cw);
        p.label(gl, &clock, clock_rect, theme::DETAIL_EM, theme::ink_detail(), 1.0);
        inner.take_right(16.0);
        // The bar: how far into it, a knob to drag.
        let track = Rect::new(inner.x + 8.0, inner.y + inner.h * 0.5 - 3.0, (inner.w - 16.0).max(1.0), 6.0);
        self.track = Rect::new(inner.x, inner.y, inner.w, inner.h);
        let k = if self.moving.duration > 0.0 { (self.time / self.moving.duration).clamp(0.0, 1.0) } else { 0.0 };
        p.fill(gl, track, 3.0, theme::scroll_track());
        p.fill(gl, Rect { w: track.w * k, ..track }, 3.0, theme::scroll_thumb());
        let knob = Rect::new(track.x + track.w * k - 9.0, track.y - 6.0, 18.0, 18.0);
        p.fill(gl, knob, 9.0, theme::ink());
    }

    /// The figures' menu, over everything, while it is open.
    pub fn draw_menu(&mut self, p: &mut Painter, gl: &Gl, all: Rect) {
        let rows = self.rows();
        if let Some(menu) = self.menu.as_mut() {
            menu.draw(p, gl, &rows, all);
        }
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::heading("Played on")];
        for w in self.wears() {
            let mut row = Row::new(w.words()).icon(Icon::Figure);
            if w == self.wear {
                row = Row::with(w.words(), "\u{2713}").icon(Icon::Figure);
            }
            rows.push(row);
        }
        rows
    }

    /// Whether `(x, y)` is on the controls or the menu.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.bar.contains(x, y) || self.menu.as_ref().is_some_and(|m| m.contains(x, y))
    }

    fn scrub_to(&mut self, x: f32) {
        let inner = Rect::new(self.track.x + 8.0, self.track.y, (self.track.w - 16.0).max(1.0), self.track.h);
        self.time = ((x - inner.x) / inner.w).clamp(0.0, 1.0) * self.moving.duration;
    }

    /// A pointer, a press or a key, the pointer at `pointer`.
    pub fn input(&mut self, input: &Input, pointer: (f32, f32)) -> Said {
        if let Some(menu) = self.menu.as_mut() {
            match menu.input(input, pointer) {
                Some(MenuSaid::Chose(row)) => {
                    self.menu = None;
                    // Row 0 is the heading.
                    let chosen = row.checked_sub(1).and_then(|r| self.wears().get(r).cloned());
                    return match chosen {
                        Some(w) if w != self.wear => self.ask_for(w),
                        _ => Said::Taken,
                    };
                }
                Some(MenuSaid::Closed) => {
                    self.menu = None;
                    return Said::Taken;
                }
                None if matches!(input, Input::Press { .. } | Input::Key { .. } | Input::Scroll { .. }) => return Said::Taken,
                None => {}
            }
        }
        match input {
            Input::Pointer { x, .. } if self.scrubbing => {
                self.scrub_to(*x);
                return Said::Taken;
            }
            Input::Press { pressed: true, .. } if self.track.contains(pointer.0, pointer.1) => {
                self.scrubbing = true;
                self.scrub_to(pointer.0);
                return Said::Taken;
            }
            Input::Press { pressed: false, .. } if self.scrubbing => {
                self.scrubbing = false;
                self.ticked = Instant::now();
                return Said::Taken;
            }
            _ => {}
        }
        if self.play.input(input) {
            self.toggle();
            return Said::Taken;
        }
        if self.speed_button.input(input) {
            self.faster(0);
            return Said::Taken;
        }
        if self.loop_button.input(input) {
            self.looping = !self.looping;
            return Said::Taken;
        }
        if self.figure_button.input(input) {
            if self.wears().len() > 1 {
                let mut menu = Menu::new((self.figure_button_left(), self.bar.y - 12.0 - (self.wears().len() as f32 + 1.0) * (theme::ROW_HEIGHT + theme::ROW_GAP) - 16.0));
                menu.list.focused = true;
                self.menu = Some(menu);
            } else {
                self.trouble = Some("No other figure can play it: a pal's figure is chosen here once SpatiPal has one installed.".into());
            }
            return Said::Taken;
        }
        Said::Pass
    }

    fn figure_button_left(&self) -> f32 {
        self.bar.right() - 340.0
    }

    fn ask_for(&mut self, wear: Wear) -> Said {
        self.wearing = Some(wear.clone());
        Said::Wear(wear)
    }

    /// Its keys: Space plays and pauses, `,` and `.` go a frame back and on, `[` and `]` slower
    /// and faster, L over and over or once, F the next figure, Home to the start.
    pub fn key(&mut self, key: Key, letter: Option<char>, typed: &str) -> Said {
        match (key, letter, typed) {
            (Key::Space, ..) => self.toggle(),
            (Key::Home, ..) => self.time = 0.0,
            (_, _, ",") => self.step(-1),
            (_, _, ".") => self.step(1),
            (_, _, "[") => self.faster(-1),
            (_, _, "]") => self.faster(1),
            (_, Some('l' | 'L'), _) => self.looping = !self.looping,
            (_, Some('f' | 'F'), _) => {
                return match self.next_wear() {
                    Some(w) => self.ask_for(w),
                    None => Said::Taken,
                }
            }
            _ => return Said::Pass,
        }
        Said::Taken
    }

    /// What it is and how it is played, in rows, for the description and the info pane.
    pub fn about(&self) -> Vec<(String, String)> {
        let mut rows = vec![("Motion".to_string(), self.source.kind.clone())];
        if let Some(name) = &self.source.name {
            rows.push(("Animation".to_string(), name.clone()));
        }
        rows.push(("Played on".to_string(), self.wear.words()));
        rows.push(("Length".to_string(), format!("{:.1} s", self.moving.duration)));
        rows.push(("At".to_string(), format!("{:.2} s, {}, {}, {}", self.time, if self.playing { "playing" } else { "paused" }, self.speed_words(), if self.looping { "over and over" } else { "once" })));
        let others: Vec<String> = self.wears().iter().filter(|w| **w != self.wear).map(Wear::words).collect();
        if !others.is_empty() {
            rows.push(("Other figures".to_string(), others.join(", ")));
        }
        if let Some(why) = &self.trouble {
            rows.push(("Not played".to_string(), why.clone()));
        }
        rows
    }
}
