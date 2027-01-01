//! SpatiPal's window: its chats down the left, the conversation in the middle, a field to type
//! in at the foot -- and its own settings behind the cog: the pal it is (Pixel, built in, or one
//! installed) with that pal's own name, personality, figure and voice, then SpatiPal's own lines,
//! the same for every pal. hemera, the models and dictation are the room's AI settings, which
//! more than one app uses: its settings say so, in one line.
//!
//! Drawn with the room's own widgets (`spatiand_app::ui`), so it looks like the rest of Spatiand.

use spatiand_app::ui::{look, theme, Area, Button, Confirm, Field, Icon, Input, List, Painter, Rect, Row, Typed};
use spatiand_app::Gl;

use crate::store::{Chat, Said, Settings};

/// The answer being given, as it comes.
#[derive(Default)]
pub struct Answering {
    /// The brain's number for the turn: what it says of any other is not this answer's.
    pub turn: u64,
    /// The chat it was asked in, by its id: it is kept there, whichever is open when it ends.
    pub chat: String,
    pub text: String,
    pub thinking: String,
    pub did: Vec<String>,
    pub model: String,
    pub handed_over: bool,
    /// The tool being done now, by name.
    pub doing: Option<String>,
}

/// What the window shows, lent to it each frame.
pub struct View<'a> {
    pub chats: &'a [Chat],
    pub current: Option<usize>,
    pub answering: Option<&'a Answering>,
    /// Its voice is speaking, or has something still to say: Stop stops it.
    pub speaking: bool,
    pub settings: &'a Settings,
    /// The pal chosen, as the settings are kept: `settings.pal` is the one it is, Spati where the one
    /// chosen cannot be read (`spatipal_core::pack::chosen`).
    pub chosen: &'a str,
    pub listening: bool,
    pub look: bool,
    pub status: &'a str,
    pub trouble: Option<&'a str>,
    /// What waits for the buddy's yes, if anything does: shown over the field, with Yes and No,
    /// one line for each action held.
    pub held: Option<&'a [String]>,
    /// A question the pal asks the buddy (`ask_buddy`), or something that waited for them: shown
    /// over the field with its choices as buttons.
    pub question: Option<Asked<'a>>,
    /// Voices fetched from hemera's library, for the choice of one.
    pub voices: &'a [String],
    /// hemera's models that make things, each with what it makes, for the choice of one.
    pub makers: &'a [(spatipal_core::make::Kind, String)],
    pub characters: &'a [String],
    /// The pal it is -- Pixel, or the one chosen (`settings.pal`) if it could be read -- and the
    /// pals installed, by folder.
    pub pack: &'a crate::pack::Pack,
    pub pals: &'a [String],
    /// What the pal keeps in its memory, in a few words, and its last changes, the newest first:
    /// a press on one undoes it, or makes it again.
    pub remembers: &'a str,
    pub memory: &'a [MemoryLine],
    /// The buddy's services (`spatipal_core::mcp`), as the host has them.
    pub services: &'a [spatipal_core::mcp::Shown],
    /// SpatiMesh's profiles, as they were when the settings were opened: whose browser signs
    /// in to a service.
    pub profiles: &'a [spatiand_app::browser::Profile],
}

/// A change to the pal's memory, as the settings list it.
pub struct MemoryLine {
    pub id: u64,
    pub words: String,
    pub undone: bool,
}

impl View<'_> {
    /// The answer being given, if it is the open chat's: it is shown as it comes only in the
    /// chat it was asked in, where it is kept when done.
    fn coming(&self) -> Option<&Answering> {
        let open = self.current.and_then(|i| self.chats.get(i)).map(|c| c.id.as_str());
        self.answering.filter(|a| open == Some(a.chat.as_str()))
    }
}

/// A question to the buddy, as the window shows it.
#[derive(Clone, Copy)]
pub struct Asked<'a> {
    pub text: &'a str,
    pub choices: &'a [String],
    /// An answer in their own words is taken too: typed into the field, or said.
    pub free: bool,
    /// A report, not a question: read, and done with.
    pub report: bool,
}

/// What the buddy asked for.
pub enum Want {
    /// One of a question's choices, by its place.
    Choose(usize),
    /// The question let go without an answer; a report read.
    LetGo,
    Ask(String),
    NewChat,
    OpenChat(usize),
    /// Forget a chat, by its id.
    ForgetChat(String),
    Listening,
    Spoken,
    Look,
    Stop,
    Settings,
    Chat,
    /// The settings, changed: to keep.
    Keep(Settings),
    /// A word to the buddy: a line that cannot be changed here, and why.
    Note(String),
    /// Undo a change to the pal's memory, by its number in the log -- or make it again.
    UndoMemory(u64),
    /// A change to the buddy's services: the host makes it.
    Service(spatipal_core::mcp::Change),
    /// Sign in to a service with SpatiMesh, in this profile (none: the one SpatiMesh opens).
    SignIn { name: String, profile: Option<String> },
}

/// What is typed for a service: a new one, the sign-in for one, or its own application.
#[derive(Clone, Debug, PartialEq)]
enum ServiceEdit {
    Add,
    SignIn(String),
    /// Its own application, made by hand on the service's site, typed a step at a time: its ID,
    /// its secret, what it may ask for. Nothing is sent before the last Enter; Escape (or Back)
    /// drops all of it.
    Client { name: String, step: Step, id: String, secret: String },
}

/// A step of typing a service's own application.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Id,
    Secret,
    Asks,
}

impl ServiceEdit {
    /// Typed unseen: a sign-in, and an application's secret -- nothing else.
    fn unseen(&self) -> bool {
        matches!(self, ServiceEdit::SignIn(_) | ServiceEdit::Client { step: Step::Secret, .. })
    }

    /// Its Enter goes on to the next step, rather than keeping what was typed.
    fn goes_on(&self) -> bool {
        matches!(self, ServiceEdit::Client { step: Step::Id | Step::Secret, .. })
    }

    /// What the field says while nothing is in it.
    fn hint(&self) -> String {
        match self {
            ServiceEdit::Add => "Its name, then its address or the command that starts it".into(),
            ServiceEdit::SignIn(name) => format!("{name}: a token, or NAME=value for a command"),
            ServiceEdit::Client { name, step: Step::Id, .. } => format!("{name}: its application's ID, from its site (empty forgets it)"),
            ServiceEdit::Client { name, step: Step::Secret, .. } => format!("{name}: its application's secret (empty keeps the one held)"),
            ServiceEdit::Client { step: Step::Asks, .. } => "What it may ask for, like gmail.readonly gmail.compose".into(),
        }
    }
}

/// A row a service has on the settings page.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ServiceRow {
    /// Itself: on or off, and how it is.
    Itself,
    Asks,
    /// Its sign-in, typed.
    Typed,
    /// Its own application, made by hand on the service's site.
    Application,
    Profile,
    Browser,
    Remove,
}

/// The rows a service takes on the settings page, in order: what is drawn, what a press on a
/// row does, and the tests all count by this.
const SERVICE_ROWS: [ServiceRow; 7] = [ServiceRow::Itself, ServiceRow::Asks, ServiceRow::Typed, ServiceRow::Application, ServiceRow::Profile, ServiceRow::Browser, ServiceRow::Remove];
const NO_BROWSER: &str = "For a service at an address";
const CHOOSE_PROFILE: &str = "Choose a profile";

#[derive(PartialEq, Clone, Copy)]
pub enum Page {
    Chat,
    Settings,
}

/// One line of the settings page.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Line {
    Pal,
    On,
    Shown,
    Name,
    Persona,
    Figure,
    Voice,
    Described,
    Spoken,
    Listening,
    Thinking,
    Continue,
    /// Each request sorted into the conversation it belongs in (`spatipal_core::topics`).
    Topics,
    /// hemera's model that makes a picture, a video, a 3D object (`spatipal_core::make`).
    PictureModel,
    VideoModel,
    ObjectModel,
}

impl Line {
    /// What a model line's model makes.
    fn makes(self) -> Option<spatipal_core::make::Kind> {
        use spatipal_core::make::Kind;
        match self {
            Line::PictureModel => Some(Kind::Picture),
            Line::VideoModel => Some(Kind::Video),
            Line::ObjectModel => Some(Kind::Object),
            _ => None,
        }
    }
}

/// The pal first, and its own lines -- each pal has its own name, personality, figure and voice
/// (the owner, 2026-11-19: "each pal... have it's own [voice] and personality") -- then
/// SpatiPal's, the same whichever pal it is.
const LINES: &[(&str, &[Line])] = &[
    ("Who it is", &[Line::Pal, Line::Name, Line::Persona, Line::Figure, Line::Voice, Line::Described]),
    ("Assistant", &[Line::On, Line::Shown, Line::Spoken, Line::Listening, Line::Thinking]),
    ("Chats", &[Line::Continue, Line::Topics]),
    ("Making things", &[Line::PictureModel, Line::VideoModel, Line::ObjectModel]),
];

/// Where what was moved out of these settings is now (the owner, 2026-11-19: "move shared
/// setting from spatipal to this card ... but keep setting specific spatipal in spatipal").
pub const ELSEWHERE: &str = "hemera, the models and dictation are in Spatiand's settings, under AI.";

/// The most lines the field for asking shows before it turns inside itself.
const PROMPT_LINES: usize = 8;

pub struct Window {
    pub page: Page,
    chats: List,
    /// What is being asked: several paragraphs if need be (Shift-Enter, or pasted), one slim line
    /// while empty, grown to [`PROMPT_LINES`] and turning inside itself past that.
    pub field: Area,
    send: Button,
    listen: Button,
    mute: Button,
    look: Button,
    cog: Button,
    new_chat: Button,
    back: Button,
    stop: Button,
    /// Yes and No to what waits for the buddy's yes, and whether they are on show.
    yes: Button,
    no: Button,
    held_shown: bool,
    choices: [Button; 4],
    let_go: Button,
    /// How many of a question's choices are drawn, when one is shown.
    question_shown: Option<usize>,
    /// How far the conversation is scrolled up from its foot, in pixels.
    scroll: f32,
    /// How tall the conversation was when last drawn, and the place it was drawn in.
    tall: f32,
    talk: Rect,
    // The settings page.
    lines: List,
    editing: Option<Line>,
    /// A service's line being typed, and the one whose removal was asked once.
    service_edit: Option<ServiceEdit>,
    removing: Option<String>,
    /// Whose SpatiMesh signs in to a service: the service, and the profile's place among them.
    /// Asked at every sign-in and never kept (the owner, 2026-11-23, of SpatiReel's: "keep
    /// offer profile selection. I can have more than 2 user with different content").
    signing: Option<(String, usize)>,
    edit: Field,
    pointer: (f32, f32),
    /// The bin on the chat under the pointer: pressing it asks whether to delete the chat.
    forget: Button,
    forget_row: Option<usize>,
    /// The question being asked, and the id of the chat it is about.
    asking: Option<(String, Confirm)>,
    /// The Copy button on the answer under the pointer, that answer's text, and the last copied.
    copy: Button,
    copy_text: Option<String>,
    copied: Option<(std::time::Instant, String)>,
    /// The heights of the open chat's messages as last measured, and what they were measured
    /// for: the chat, how many messages, when it changed, and the width.
    heights: (Heights, Vec<f32>),
    /// The chat a request was just moved to by the host, by its title, and when: lit in the head
    /// a moment ([`Window::went`]).
    went: Option<(String, std::time::Instant)>,
}

/// How long the title of the chat a request was moved to is lit in the head.
const WENT_SHOWN: std::time::Duration = std::time::Duration::from_millis(2500);

/// What a chat's measured heights hold for: measured again when any of it changes.
type Heights = (String, usize, u64, u32);

impl Window {
    pub fn new() -> Window {
        Window {
            page: Page::Chat,
            chats: List::default(),
            field: {
                let mut f = Area::default();
                f.most_lines = PROMPT_LINES;
                f.hint = "Ask, or say its name\u{2026}".into();
                f.focused = true;
                f
            },
            send: Button::default(),
            listen: Button::default(),
            mute: Button::default(),
            look: Button::default(),
            cog: Button::default(),
            new_chat: Button::default(),
            back: Button::default(),
            stop: Button::default(),
            yes: Button::default(),
            no: Button::default(),
            held_shown: false,
            choices: Default::default(),
            let_go: Button::default(),
            question_shown: None,
            scroll: 0.0,
            tall: 0.0,
            heights: Default::default(),
            talk: Rect::default(),
            lines: List::default(),
            editing: None,
            service_edit: None,
            removing: None,
            signing: None,
            edit: Field::default(),
            pointer: (0.0, 0.0),
            forget: Button::default(),
            forget_row: None,
            asking: None,
            copy: Button::default(),
            copy_text: None,
            copied: None,
            went: None,
        }
    }

    /// **A question is up: the page it is on is the one shown** (2026-12-27: the window, closed on its
    /// settings, was opened for a question and showed the settings, with nothing of it) -- unless
    /// something is being typed in the settings, which stays under their hands.
    pub fn show_question(&mut self) {
        if self.editing.is_none() && self.service_edit.is_none() {
            self.page = Page::Chat;
        }
    }

    /// **Where a request went**: the window has gone to the chat the host said it belongs in
    /// (`Down::Routed`), and its title is lit at the head's right a moment (round 3 of the review
    /// of 2026-12-22) -- nothing is kept of it in either chat.
    pub fn went(&mut self, title: String) {
        self.went = Some((title, std::time::Instant::now()));
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, view: &View) {
        let mut all = p.bounds().inset(theme::PAD);
        // The app's name heads its first screen; Settings has its own head, with the way back.
        if self.page == Page::Chat {
            let head = Rect { h: theme::TITLE_EM * 1.5, ..all };
            let beside = view.status.to_string();
            look::header(p, gl, &mut all, &view.settings.name, &beside);
            if let Some((title, _)) = self.went.as_ref().filter(|(_, at)| at.elapsed() < WENT_SHOWN) {
                let words = format!("\u{2192} {title}");
                let w = (p.measure(gl, &words, theme::DETAIL_EM, 100_000.0).0 + 32.0).min(head.w * 0.5);
                let lit = Rect { x: head.right() - w, w, y: head.y + 2.0, h: (head.h - 4.0).max(0.0) };
                let [r, g, b, _] = look::TEAL;
                p.fill(gl, lit, 12.0, [r, g, b, 0.22]);
                p.label(gl, &words, Rect { x: lit.x + 16.0, w: (lit.w - 32.0).max(0.0), ..lit }, theme::DETAIL_EM, theme::ink(), 0.0);
            }
        }
        match self.page {
            Page::Chat => self.draw_chat(p, gl, all, view),
            Page::Settings => self.draw_settings(p, gl, all, view),
        }
        if let Some((_, question)) = &mut self.asking {
            question.draw(p, gl, p.bounds());
        }
    }

    fn draw_chat(&mut self, p: &mut Painter, gl: &Gl, mut all: Rect, view: &View) {
        // The foot: the field and its buttons.
        // The field grows upwards with what is typed; the buttons stay on its last line.
        let gap = 10.0;
        let round = Button::HEIGHT;
        let busy = view.answering.is_some() || view.speaking;
        let send_w = Button::width(p, gl, if busy { "Stop" } else { "Send" });
        let field_w = (all.w - (round + gap) * 5.0 - send_w - gap).max(round);
        let field_h = self.field.height(p, gl, field_w).max(Button::HEIGHT);
        let mut field = all.take_bottom(field_h);
        let mut foot = Rect { y: field.bottom() - Button::HEIGHT, h: Button::HEIGHT, ..field };
        all.take_bottom(16.0);
        let cog = foot.take_right(round);
        foot.take_right(gap);
        let new_chat = foot.take_right(round);
        foot.take_right(gap);
        let look_at = foot.take_right(round);
        foot.take_right(gap);
        let mute = foot.take_right(round);
        foot.take_right(gap);
        let listen = foot.take_right(round);
        foot.take_right(gap);
        let send = foot.take_right(send_w);
        foot.take_right(gap);
        field.w = foot.w;
        self.field.draw(p, gl, field);
        if busy {
            self.stop.draw(p, gl, send, "Stop");
        } else {
            self.send.draw(p, gl, send, "Send");
        }
        // Lit when on. Lit only to be drawn: a focused button also takes Space and Enter, and the
        // field is where those go.
        self.listen.focused = view.listening;
        self.listen.draw_icon(p, gl, listen, Icon::Microphone, "");
        self.mute.focused = !view.settings.spoken;
        self.mute.draw_icon(p, gl, mute, if view.settings.spoken { Icon::Speaker } else { Icon::Muted }, "");
        self.look.focused = view.look;
        self.look.draw_icon(p, gl, look_at, Icon::Eye, "");
        for b in [&mut self.listen, &mut self.mute, &mut self.look] {
            b.focused = false;
        }
        self.new_chat.draw_icon(p, gl, new_chat, Icon::Plus, "");
        self.cog.draw_icon(p, gl, cog, Icon::Cog, "");

        if let Some(trouble) = view.trouble {
            let line = all.take_bottom(theme::FOOTER_EM * 1.8);
            p.label(gl, trouble, line, theme::FOOTER_EM, look::trouble(), 0.0);
        }

        // **What waits for the buddy's yes, said by the window itself**, over the field, with
        // Yes and No: the model is asked to put the question, and a small one has answered that
        // it had done the thing -- which was held all the while, and a later "okay" then did it.
        // The same yes and no as said or typed (`Want::Ask`).
        self.held_shown = view.held.is_some_and(|h| !h.is_empty()) && !busy;
        if let (Some(held), true) = (view.held, self.held_shown) {
            let mut line = all.take_bottom(Button::HEIGHT);
            all.take_bottom(12.0);
            let no = line.take_right(Button::width(p, gl, "No"));
            line.take_right(gap);
            let yes = line.take_right(Button::width(p, gl, "Yes"));
            line.take_right(gap * 2.0);
            // Every action a yes would do, each on a line of its own, the last beside Yes and No.
            let lines = held_lines(held);
            let mut rows = vec![line];
            for _ in 1..lines.len() {
                let mut above = all.take_bottom(Button::HEIGHT * 0.8);
                above.w = line.w;
                rows.push(above);
            }
            let [r, g, b, _] = look::TEAL;
            for (words, row) in lines.iter().rev().zip(&rows) {
                p.fill(gl, *row, 12.0, [r, g, b, 0.16]);
                let within = Rect { x: row.x + 16.0, w: (row.w - 32.0).max(0.0), ..*row };
                let mut words = words.clone();
                // Cut to the line: the name of a window can be long.
                while words.chars().count() > 24 && p.measure(gl, &words, TEXT_EM, 100_000.0).0 > within.w {
                    let kept: String = words.trim_end_matches('\u{2026}').chars().collect::<Vec<_>>().split_last().map(|(_, rest)| rest.iter().collect()).unwrap_or_default();
                    words = format!("{}\u{2026}", kept.trim_end());
                }
                p.label(gl, &words, within, TEXT_EM, theme::ink(), 0.0);
            }
            self.yes.draw(p, gl, yes, "Yes");
            self.no.draw(p, gl, no, "No");
        }

        // **A question the pal asks**, over the field: its words, its choices as buttons, and a
        // way to let it go. What waits for a yes comes first; the question after it.
        self.question_shown = None;
        if let (Some(asked), false) = (view.question, self.held_shown) {
            let last = if asked.report { "OK" } else { "Not now" };
            let shown = asked.choices.len().min(self.choices.len());
            let wide: f32 = asked.choices.iter().take(shown).map(|c| Button::width(p, gl, c) + gap).sum::<f32>() + Button::width(p, gl, last);
            // In one row when they fit, each on a row of its own when they do not.
            if wide <= all.w {
                let mut line = all.take_bottom(Button::HEIGHT);
                let at = line.take_right(Button::width(p, gl, last));
                self.let_go.draw(p, gl, at, last);
                for (i, choice) in asked.choices.iter().take(shown).enumerate().rev() {
                    line.take_right(gap);
                    let at = line.take_right(Button::width(p, gl, choice));
                    self.choices[i].draw(p, gl, at, choice);
                }
            } else {
                let mut line = all.take_bottom(Button::HEIGHT);
                let at = line.take_right(Button::width(p, gl, last));
                self.let_go.draw(p, gl, at, last);
                for (i, choice) in asked.choices.iter().take(shown).enumerate().rev() {
                    all.take_bottom(8.0);
                    let row = all.take_bottom(Button::HEIGHT);
                    self.choices[i].draw(p, gl, row, choice);
                }
            }
            all.take_bottom(10.0);
            let hint = if asked.report || !asked.free { "" } else if shown == 0 { "Type or say your answer." } else { "Or type or say your answer." };
            if !hint.is_empty() {
                let row = all.take_bottom(theme::FOOTER_EM * 1.6);
                p.label(gl, hint, Rect { x: row.x + 16.0, w: (row.w - 32.0).max(0.0), ..row }, theme::FOOTER_EM, theme::ink_hint(), 0.0);
            }
            let within = (all.w - 32.0).max(0.0);
            let tall = p.measure(gl, asked.text, TEXT_EM, within).1.min(all.h * 0.4);
            let block = all.take_bottom(tall + 24.0);
            let [r, g, b, _] = look::TEAL;
            p.fill(gl, block, 12.0, [r, g, b, 0.16]);
            p.text(gl, asked.text, block.x + 16.0, block.y + 12.0, TEXT_EM, within, theme::ink());
            all.take_bottom(12.0);
            self.question_shown = Some(shown);
        }

        // The chats, down the left: "Everyday" whole beside "Today 22:33" in the window as it
        // opens (at 0.26 of it the name was cut, seen 2026-12-22).
        let side = all.take_left((all.w * 0.3).clamp(300.0, 440.0));
        all.take_left(24.0);
        let rows: Vec<Row> = view
            .chats
            .iter()
            .map(|c| Row::with(if c.title.is_empty() { "New chat".to_string() } else { c.title.clone() }, short_time(c.updated)))
            .collect();
        let hovered = self.chats.hovered();
        let mut rows = rows;
        // The chat under the pointer shows its bin where its time was.
        if let Some(row) = hovered.and_then(|i| rows.get_mut(i)) {
            row.trailing = None;
        }
        self.chats.draw(p, gl, side, &rows);
        if let Some(i) = view.current {
            if let Some(r) = self.chats.row_rect(i) {
                p.fill(gl, Rect { w: 4.0, ..r }, 2.0, look::TEAL);
            }
        }
        self.forget_row = None;
        if let Some(i) = hovered {
            if let Some(r) = self.chats.row_rect(i) {
                let w = 44.0;
                let at = Rect { x: r.x + r.w - w - 6.0, y: r.y + (r.h - 44.0).max(0.0) / 2.0, w, h: 44.0_f32.min(r.h) };
                self.forget.draw_icon(p, gl, at, Icon::Trash, "");
                self.forget_row = Some(i);
            }
        }

        // The conversation, its foot at the field.
        self.talk = all;
        let width = (all.w - 40.0).min(1100.0);
        // **The chat is lent, not copied, and measured once**: its messages' heights are kept
        // until it changes, and a message is made into a block to draw only when it is in view.
        // Copied and measured whole for every frame while an answer came (30 a second), a long
        // chat cost more with every message.
        let chat = view.current.and_then(|i| view.chats.get(i));
        let said: &[Said] = chat.map(|c| c.said.as_slice()).unwrap_or(&[]);
        let measured_for: Heights = chat.map(|c| (c.id.clone(), c.said.len(), c.updated, width.to_bits())).unwrap_or_default();
        if self.heights.0 != measured_for || self.heights.1.len() != said.len() {
            let heights = said.iter().map(|s| Block::of(s).height(p, gl, width)).collect();
            self.heights = (measured_for, heights);
        }
        let mut heights = self.heights.1.clone();
        // The answer coming, in the chat it was asked in: another chat opened meanwhile is shown
        // as it is (Stop is still offered, whichever is open).
        let coming = view.coming().map(|a| Block {
            mine: false,
            text: if a.text.is_empty() && a.thinking.is_empty() { "\u{2026}".into() } else { shown(&a.text) },
            thinking: a.thinking.clone(),
            did: a.did.clone(),
            model: if a.handed_over { a.model.clone() } else { String::new() },
        });
        if let Some(b) = &coming {
            heights.push(b.height(p, gl, width));
        }
        if heights.is_empty() {
            look::message(p, gl, all, &format!("Say \u{201C}{}\u{201D}, or type below.", view.settings.name), theme::ink_hint());
            self.tall = 0.0;
            return;
        }
        let tall: f32 = heights.iter().sum::<f32>() + 18.0 * heights.len() as f32;
        self.tall = tall;
        self.scroll = self.scroll.clamp(0.0, (tall - all.h).max(0.0));
        p.clip(gl, all);
        let mut y = all.bottom() - tall + self.scroll;
        let mut answers = Vec::new();
        for (i, h) in heights.iter().copied().enumerate() {
            if y + h >= all.y && y <= all.bottom() {
                let made;
                let block = match said.get(i) {
                    Some(s) => {
                        made = Block::of(s);
                        &made
                    }
                    None => coming.as_ref().expect("the answer coming is the last"),
                };
                let bubble = block.draw(p, gl, Rect::new(all.x, y, all.w, h), width);
                if !block.mine && !block.text.is_empty() && block.text != "\u{2026}" {
                    answers.push((bubble, block.text.clone()));
                }
            }
            y += h + 18.0;
        }
        // The answer under the pointer has a Copy button beside its top right: its text, onto the
        // room's clipboard (it cannot be chosen as a field's can).
        let (px, py) = self.pointer;
        self.copy_text = None;
        let beside = |b: &Rect| Rect::new(b.right() + 8.0, b.y + 4.0, 44.0, 44.0);
        if let Some((bubble, text)) = answers.into_iter().find(|(b, _)| (b.contains(px, py) || beside(b).contains(px, py)) && all.contains(px, py)) {
            let at = beside(&bubble);
            let copied = self.copied.as_ref().is_some_and(|(when, was)| when.elapsed() < std::time::Duration::from_secs(2) && *was == text);
            if copied {
                p.label(gl, "Copied", Rect { w: 124.0, ..at }, theme::FOOTER_EM, theme::ink_hint(), 0.0);
            } else {
                self.copy.draw_icon(p, gl, at, Icon::Copy, "");
            }
            self.copy_text = Some(text);
        }
        p.unclip(gl);
        if tall > all.h {
            look::scrollbar(p, gl, Rect { x: all.right() - theme::SCROLL_WIDTH, w: theme::SCROLL_WIDTH, ..all }, all.h, tall, tall - all.h - self.scroll);
        }
    }

    fn draw_settings(&mut self, p: &mut Painter, gl: &Gl, mut all: Rect, view: &View) {
        look::top(p, gl, &mut all, &mut self.back, "Back", Icon::Back, "Settings", "");
        let foot = all.take_bottom(Button::HEIGHT);
        all.take_bottom(16.0);
        self.edit.secret = self.service_edit.as_ref().is_some_and(ServiceEdit::unseen);
        if let Some(what) = &self.service_edit {
            self.edit.hint = what.hint();
            self.edit.focused = true;
            self.edit.draw(p, gl, foot);
            let keys = all.take_bottom(theme::FOOTER_EM * 1.8);
            look::keys(p, gl, keys, if what.goes_on() { "[Enter] Next  [Esc] Drop" } else { "[Enter] Keep  [Esc] Drop" }, 0.0, 1.0);
            if let Some(note) = self.service_note() {
                let line = all.take_bottom(theme::FOOTER_EM * 1.8);
                p.label(gl, &note, line, theme::FOOTER_EM, theme::ink(), 0.0);
            }
        } else if let Some(line) = self.editing {
            self.edit.hint = label(line).to_string();
            self.edit.focused = true;
            self.edit.draw(p, gl, foot);
            let keys = all.take_bottom(theme::FOOTER_EM * 1.8);
            look::keys(p, gl, keys, "[Enter] Keep  [Esc] Drop", 0.0, 1.0);
        } else {
            p.label(gl, "Choose a line to change it.", foot, theme::FOOTER_EM, theme::ink_hint(), 0.0);
        }
        // What is the room's now, said once, under the list -- or, in its place a moment, a note:
        // what a change made here did (`Down::Reply`), or why a line cannot be changed here. (Not
        // shown on this page before, a note from it was seen only back in the chat, if at all;
        // in its own line, it would move the list.)
        let elsewhere = all.take_bottom(theme::FOOTER_EM * 1.8);
        match view.trouble {
            Some(note) => p.label(gl, note, elsewhere, theme::FOOTER_EM, theme::ink(), 0.0),
            None => p.label(gl, ELSEWHERE, elsewhere, theme::FOOTER_EM, theme::ink_detail(), 0.0),
        };
        all.take_bottom(8.0);
        let mut rows = Vec::new();
        for (heading, lines) in LINES {
            rows.push(Row::heading(*heading));
            for line in *lines {
                rows.push(Row::with(label(*line), value(*line, view)));
            }
        }
        // What the pal remembers, and what it changed there: each change a line to undo.
        rows.push(Row::heading("Memory"));
        rows.push(Row::with("What it keeps", view.remembers.to_string()));
        for change in view.memory {
            rows.push(Row::with(change.words.clone(), if change.undone { "Undone \u{00b7} press to make it again" } else { "Press to undo" }.to_string()));
        }
        // The buddy's services: mail, storage, office programs, each an MCP server the host
        // speaks to. Set here; a sign-in is kept on the host and nowhere else.
        rows.push(Row::heading("Services"));
        rows.push(Row::with("Add a service", if view.services.is_empty() { "Mail, storage, office: an MCP server" } else { "" }.to_string()));
        for s in view.services {
            rows.extend(SERVICE_ROWS.iter().map(|row| self.service_row(*row, s, view)));
        }
        self.lines.draw(p, gl, all, &rows);
    }

    /// A service's row, as drawn.
    fn service_row(&self, row: ServiceRow, s: &spatipal_core::mcp::Shown, view: &View) -> Row {
        let program = is_program(s);
        match row {
            ServiceRow::Itself => {
                let state = if !s.on {
                    "Off".to_string()
                } else if !s.trouble.is_empty() {
                    format!("Not answering: {}", s.trouble)
                } else {
                    match s.tools {
                        0 => "Starting".to_string(),
                        1 => "On \u{00b7} 1 tool".to_string(),
                        n => format!("On \u{00b7} {n} tools"),
                    }
                };
                Row::with(format!("{} ({})", s.name, s.what), state)
            }
            ServiceRow::Asks => Row::with("Ask before it changes anything", if s.asks { "Yes" } else { "No" }.to_string()),
            ServiceRow::Typed => Row::with("Sign-in, kept on the host", if s.signed_in { "Signed in \u{00b7} press to change" } else { "None \u{00b7} press to give one" }.to_string()),
            // An application made by hand on the service's site, for one that does not register
            // SpatiPal itself (Google's): its ID, and what it may ask for.
            ServiceRow::Application => Row::with(
                "Its own application",
                match (program, s.client.is_empty()) {
                    (true, _) => NO_BROWSER.to_string(),
                    (_, true) => "None \u{00b7} the service registers SpatiPal itself".to_string(),
                    _ => format!("{} \u{00b7} {} \u{00b7} press to change", short_id(&s.client), if s.client_asks.is_empty() { "nothing named to ask for" } else { &s.client_asks }),
                },
            ),
            // With the browser: SpatiMesh, in the profile chosen here each time.
            ServiceRow::Profile => {
                let chosen = self.signing.as_ref().filter(|(name, _)| name == &s.name).and_then(|(_, at)| view.profiles.get(*at));
                Row::with(
                    "Whose SpatiMesh profile",
                    match (program, view.profiles.len(), chosen) {
                        (true, ..) => NO_BROWSER.to_string(),
                        (_, 0, _) => "SpatiMesh's own".to_string(),
                        (_, 1, _) => view.profiles[0].name.clone(),
                        (_, _, Some(profile)) => profile.name.clone(),
                        _ => CHOOSE_PROFILE.to_string(),
                    },
                )
            }
            ServiceRow::Browser => Row::with("Sign in with SpatiMesh", if program { NO_BROWSER } else if s.signed_in { "Press to sign in again" } else { "Press to sign in" }.to_string()),
            ServiceRow::Remove => Row::with("Remove", if self.removing.as_deref() == Some(s.name.as_str()) { "Press again to remove it" } else { "" }.to_string()),
        }
    }

    /// What a service's line being typed shows over the field, if anything: while its own
    /// application's ID is typed, the address to write down on the service's site.
    fn service_note(&self) -> Option<String> {
        matches!(self.service_edit, Some(ServiceEdit::Client { step: Step::Id, .. })).then(|| format!("On its site, write down where it sends you back: {}", crate::sign_in::redirect()))
    }

    /// A service's line to type, begun: the field told whether it is seen.
    fn begin_typing(&mut self, edit: ServiceEdit, text: &str) {
        self.edit.secret = edit.unseen();
        self.edit.hint = edit.hint();
        self.edit.focused = true;
        self.edit.set(text);
        self.edit.select_all();
        self.service_edit = Some(edit);
    }

    /// A row of the services' part chosen, counted from its "Add a service".
    fn choose_service(&mut self, row: usize, view: &View) -> Option<Want> {
        use spatipal_core::mcp::Change;
        let asked_to_remove = self.removing.take();
        if row == 0 {
            self.begin_typing(ServiceEdit::Add, "");
            return None;
        }
        let s = view.services.get((row - 1) / SERVICE_ROWS.len())?;
        let by_browser = || format!("{} is a program on the host: it is signed in to with what is typed above.", s.name);
        match SERVICE_ROWS[(row - 1) % SERVICE_ROWS.len()] {
            ServiceRow::Itself => Some(Want::Service(Change::Turn { name: s.name.clone(), on: !s.on })),
            ServiceRow::Asks => Some(Want::Service(Change::Asks { name: s.name.clone(), asks: !s.asks })),
            ServiceRow::Typed => {
                self.begin_typing(ServiceEdit::SignIn(s.name.clone()), "");
                None
            }
            // Its own application: its ID first, the box holding the one kept.
            ServiceRow::Application => {
                if is_program(s) {
                    return Some(Want::Note(by_browser()));
                }
                self.begin_typing(ServiceEdit::Client { name: s.name.clone(), step: Step::Id, id: String::new(), secret: String::new() }, &s.client);
                None
            }
            // Whose profile: the next one, round again.
            ServiceRow::Profile => {
                if is_program(s) {
                    return Some(Want::Note(by_browser()));
                }
                if view.profiles.len() > 1 {
                    let at = self.signing.as_ref().filter(|(name, _)| name == &s.name).map(|(_, at)| (at + 1) % view.profiles.len()).unwrap_or(0);
                    self.signing = Some((s.name.clone(), at));
                }
                None
            }
            ServiceRow::Browser => {
                if is_program(s) {
                    return Some(Want::Note(by_browser()));
                }
                let chosen = self.signing.take().filter(|(name, _)| name == &s.name).and_then(|(_, at)| view.profiles.get(at));
                let profile = match (view.profiles.len(), chosen) {
                    (0, _) => None,
                    (1, _) => Some(view.profiles[0].id.clone()),
                    (_, Some(profile)) => Some(profile.id.clone()),
                    _ => return Some(Want::Note("Choose whose SpatiMesh profile signs in, in the line above.".into())),
                };
                Some(Want::SignIn { name: s.name.clone(), profile })
            }
            // Taken away at the second press: its sign-in goes with it.
            ServiceRow::Remove if asked_to_remove.as_deref() == Some(s.name.as_str()) => Some(Want::Service(Change::Remove { name: s.name.clone() })),
            ServiceRow::Remove => {
                self.removing = Some(s.name.clone());
                None
            }
        }
    }

    /// What was typed for a service, as the change it asks for. Nothing typed for a new one is
    /// nothing; nothing typed for a sign-in forgets it. Its own application goes on to its next
    /// step, and is asked for at the last.
    fn service_typed(&mut self, view: &View) -> Option<Want> {
        use spatipal_core::mcp::Change;
        let text = self.edit.text.trim().to_string();
        self.edit.set(String::new());
        let kept = |name: &str| view.services.iter().find(|s| s.name == name);
        match self.service_edit.take()? {
            ServiceEdit::Add if text.is_empty() => None,
            ServiceEdit::Add => Some(Want::Service(Change::Add { line: text })),
            ServiceEdit::SignIn(name) => Some(Want::Service(Change::SignIn { name, secret: text })),
            // Its ID emptied forgets the one kept, with the sign-in made with it; none kept, nothing.
            ServiceEdit::Client { name, step: Step::Id, .. } if text.is_empty() => {
                kept(&name).filter(|s| !s.client.is_empty()).map(|_| Want::Service(Change::Client { name, id: String::new(), secret: String::new(), asks: String::new() }))
            }
            ServiceEdit::Client { name, step: Step::Id, .. } => {
                self.begin_typing(ServiceEdit::Client { name, step: Step::Secret, id: text, secret: String::new() }, "");
                None
            }
            // Its secret, unseen; empty keeps the one held (the host's to know).
            ServiceEdit::Client { name, step: Step::Secret, id, .. } => {
                let asks = kept(&name).map(|s| s.client_asks.clone()).unwrap_or_default();
                self.begin_typing(ServiceEdit::Client { name, step: Step::Asks, id, secret: text }, &asks);
                None
            }
            ServiceEdit::Client { name, step: Step::Asks, id, secret } => Some(Want::Service(Change::Client { name, id, secret, asks: text })),
        }
    }

    /// How many rows the settings' own lines take, headings counted: the memory's follow.
    fn own_rows() -> usize {
        LINES.iter().map(|(_, lines)| 1 + lines.len()).sum()
    }

    /// The line of the settings page at row `index`, headings counted.
    fn line_at(index: usize) -> Option<Line> {
        let mut at = 0;
        for (_, lines) in LINES {
            at += 1;
            if index < at + lines.len() && index >= at {
                return Some(lines[index - at]);
            }
            at += lines.len();
        }
        None
    }

    pub fn input(&mut self, input: Input, view: &View) -> Option<Want> {
        if let Input::Pointer { x, y } = input {
            self.pointer = (x, y);
        }
        // A question being asked has every input until it is answered.
        if let Some((id, question)) = &mut self.asking {
            match question.input(&input) {
                Some(yes) => {
                    let id = id.clone();
                    self.asking = None;
                    return yes.then_some(Want::ForgetChat(id));
                }
                None => return None,
            }
        }
        match self.page {
            Page::Chat => self.chat_input(input, view),
            Page::Settings => self.settings_input(input, view),
        }
    }

    fn chat_input(&mut self, input: Input, view: &View) -> Option<Want> {
        // An answer's Copy button, before anything under it.
        if let Some(text) = self.copy_text.clone() {
            let on_copy = self.copy.contains(self.pointer.0, self.pointer.1);
            match input {
                Input::Press { pressed: true, .. } if on_copy => {
                    self.copy.input(&input);
                    return None;
                }
                Input::Press { pressed: false, .. } if self.copy.input(&input) => {
                    spatiand_app::clipboard::copy(text.clone());
                    self.copied = Some((std::time::Instant::now(), text));
                    return None;
                }
                Input::Pointer { .. } | Input::PointerLeft => {
                    self.copy.input(&input);
                }
                _ => {}
            }
        }
        if let Input::Scroll { dy, .. } = input {
            if self.talk.contains(self.pointer.0, self.pointer.1) {
                // Content follows the fingers: scrolling up shows what came before.
                self.scroll = (self.scroll - dy).clamp(0.0, (self.tall - self.talk.h).max(0.0));
                return None;
            }
        }
        // The bin on a chat, before the list: a press on it is not a press on the chat.
        if let Some(i) = self.forget_row {
            let on_bin = self.forget.contains(self.pointer.0, self.pointer.1);
            match input {
                Input::Press { pressed: true, .. } if on_bin => {
                    self.forget.input(&input);
                    return None;
                }
                Input::Press { pressed: false, .. } if self.forget.input(&input) => {
                    // By the chat's id: the list may have moved under the pointer between the
                    // two presses.
                    let Some(id) = view.chats.get(i).map(|c| c.id.clone()) else { return None };
                    return self.ask_to_forget(id);
                }
                Input::Pointer { .. } | Input::PointerLeft => {
                    self.forget.input(&input);
                }
                _ => {}
            }
        }
        if let Some(row) = self.chats.input(&input) {
            return Some(Want::OpenChat(row));
        }
        if self.listen.input(&input) {
            return Some(Want::Listening);
        }
        if self.mute.input(&input) {
            return Some(Want::Spoken);
        }
        if self.look.input(&input) {
            return Some(Want::Look);
        }
        if self.new_chat.input(&input) {
            self.scroll = 0.0;
            return Some(Want::NewChat);
        }
        if self.cog.input(&input) {
            return Some(Want::Settings);
        }
        if self.held_shown && view.held.is_some() {
            if self.yes.input(&input) {
                return Some(Want::Ask("Yes".into()));
            }
            if self.no.input(&input) {
                return Some(Want::Ask("No".into()));
            }
        }
        if let Some(shown) = self.question_shown.filter(|_| view.question.is_some()) {
            for i in 0..shown {
                if self.choices[i].input(&input) {
                    return Some(Want::Choose(i));
                }
            }
            if self.let_go.input(&input) {
                return Some(Want::LetGo);
            }
        }
        if view.answering.is_some() || view.speaking {
            if self.stop.input(&input) {
                return Some(Want::Stop);
            }
        } else if self.send.input(&input) {
            return self.take_field();
        }
        // A chat is deleted with its bin, or Control/Super-Delete on the one open -- asked about
        // first, as the bin does, and only with nothing typed: in the field it is the field's
        // (Control-Delete deletes the word ahead). Control/Super-N starts a new chat.
        if let Input::Key { key: spatiand_app::Key::Char('n'), modifiers, .. } = &input {
            if modifiers.logo || modifiers.control {
                self.scroll = 0.0;
                return Some(Want::NewChat);
            }
        }
        if let Input::Key { key: spatiand_app::Key::Delete, modifiers, .. } = &input {
            if (modifiers.logo || modifiers.control) && self.field.text.is_empty() {
                if let Some(id) = view.current.and_then(|i| view.chats.get(i)).map(|c| c.id.clone()) {
                    return self.ask_to_forget(id);
                }
            }
        }
        if let Some(Typed::Entered) = self.field.input(&input) {
            return self.take_field();
        }
        None
    }

    /// Asks whether to delete the chat `id`: the bin and Control/Super-Delete come here.
    fn ask_to_forget(&mut self, id: String) -> Option<Want> {
        self.asking = Some((id, Confirm::careful("Delete this chat? It cannot be had back.", "Delete", "Cancel")));
        None
    }

    fn take_field(&mut self) -> Option<Want> {
        let text = self.field.text.trim().to_string();
        if text.is_empty() {
            return None;
        }
        self.field.set("");
        self.scroll = 0.0;
        Some(Want::Ask(text))
    }

    fn settings_input(&mut self, input: Input, view: &View) -> Option<Want> {
        // A setting being typed is kept when the buddy goes elsewhere -- a press outside its
        // field, or Back -- as well as on Enter; only Escape drops it. (It was kept on Enter
        // alone, and a hemera address typed and left was silently lost, 2026-11-15.)
        let leaving = matches!(input, Input::Press { pressed: true, .. }) && !self.edit.contains(self.pointer.0, self.pointer.1);
        if matches!(self.service_edit, Some(ServiceEdit::Client { .. })) && leaving {
            // Its own application is asked for at its last Enter only, and dropped by Escape or
            // Back: a press elsewhere leaves its steps as they are.
            self.back.input(&input);
            self.lines.input(&input);
            return None;
        }
        if self.service_edit.is_some() && leaving {
            // Typed and left is kept, as a setting is -- but a sign-in left empty is left alone.
            let empty = self.edit.text.trim().is_empty();
            let typed = if empty { self.service_edit.take().and(None) } else { self.service_typed(view) };
            self.back.input(&input);
            self.lines.input(&input);
            return typed;
        }
        if let (Some(line), true) = (self.editing, leaving) {
            let text = self.edit.text.trim().to_string();
            self.editing = None;
            let mut s = view.to_keep();
            set_text(line, &text, &mut s);
            // The press is also the start of what it was aimed at (Back, another line): the
            // field gives it up now and the release does the rest, as before.
            self.back.input(&input);
            self.lines.input(&input);
            return Some(Want::Keep(s));
        }
        if self.back.input(&input) {
            self.editing = None;
            self.service_edit = None;
            return Some(Want::Chat);
        }
        if self.service_edit.is_some() {
            match self.edit.input(&input) {
                Some(Typed::Entered) => return self.service_typed(view),
                Some(Typed::Changed) => return None,
                None => {}
            }
            if let Input::Key { key: spatiand_app::Key::Escape, .. } = input {
                self.service_edit = None;
                self.edit.set(String::new());
                return None;
            }
        } else if let Some(line) = self.editing {
            match self.edit.input(&input) {
                Some(Typed::Entered) => {
                    let text = self.edit.text.trim().to_string();
                    self.editing = None;
                    let mut s = view.to_keep();
                    set_text(line, &text, &mut s);
                    return Some(Want::Keep(s));
                }
                Some(Typed::Changed) => return None,
                None => {}
            }
            if let Input::Key { key: spatiand_app::Key::Escape, .. } = input {
                self.editing = None;
                return None;
            }
        } else if let Input::Key { key: spatiand_app::Key::Escape, .. } = input {
            return Some(Want::Chat);
        }
        let row = self.lines.input(&input)?;
        // Past the settings' own lines: the memory's heading, what it keeps, then its changes.
        if let Some(change) = row.checked_sub(Self::own_rows() + 2) {
            // Past the memory's changes: the services' heading, then their rows.
            if let Some(service) = change.checked_sub(view.memory.len() + 1) {
                return self.choose_service(service, view);
            }
            return view.memory.get(change).map(|c| Want::UndoMemory(c.id));
        }
        let line = Self::line_at(row)?;
        self.choose_line(line, view)
    }

    /// A line of the settings chosen: changed, opened to type in, or said why it cannot be.
    fn choose_line(&mut self, line: Line, view: &View) -> Option<Want> {
        let mut s = view.to_keep();
        let p = view.pack;
        // An installed pal's own lines are its folder's: changed here and written there, unless
        // its files cannot be written; its figure is the file its folder has.
        if !p.is_built_in() && is_the_pals(line) {
            if line == Line::Figure {
                return Some(Want::Note(format!("A pal's figure is the file its pal.json names, in assistant/pals/{}: change it there.", p.folder)));
            }
            if !p.writable {
                return Some(Want::Note(format!("{}'s files cannot be changed here: assistant/pals/{} is not writable.", s.name, p.folder)));
            }
        }
        match line {
            Line::Pal => {
                // The built-in one first; then each pal installed.
                let mut choices = vec![String::new()];
                choices.extend(view.pals.iter().cloned());
                if choices.len() == 1 && s.pal.is_empty() {
                    return Some(Want::Note(format!("{} is the only pal here: one of your own is a folder in assistant/pals/ (docs/spatipal-pals.md).", s.name)));
                }
                s.pal = next(&choices, &s.pal);
                Some(Want::Keep(s))
            }
            Line::Name | Line::Persona | Line::Described => {
                self.editing = Some(line);
                self.edit.set(text_of(line, view));
                self.edit.select_all();
                None
            }
            Line::On => {
                s.on = !s.on;
                Some(Want::Keep(s))
            }
            Line::Spoken => {
                s.spoken = !s.spoken;
                Some(Want::Keep(s))
            }
            Line::Shown => {
                s.shown = !s.shown;
                Some(Want::Keep(s))
            }
            Line::Listening => {
                s.listening = !s.listening;
                Some(Want::Keep(s))
            }
            Line::Thinking => {
                s.thinking = next(&["quiet", "tone", "read"], &s.thinking);
                Some(Want::Keep(s))
            }
            Line::Continue => {
                let choices = [0u32, 1, 4, 12, 24, 168, 100_000];
                let at = choices.iter().position(|c| *c == s.continue_hours).map(|i| (i + 1) % choices.len()).unwrap_or(2);
                s.continue_hours = choices[at];
                Some(Want::Keep(s))
            }
            // (The settings had no row for it: on by default, it could be turned off only in the
            // file. Round 3 of the review of 2026-12-22.)
            Line::Topics => {
                s.topics = !s.topics;
                Some(Want::Keep(s))
            }
            Line::PictureModel | Line::VideoModel | Line::ObjectModel => {
                // The first hemera has, each of its own of that kind, then off.
                let kind = line.makes()?;
                let mut choices = vec![String::new()];
                choices.extend(view.makers.iter().filter(|(k, _)| *k == kind).map(|(_, id)| id.clone()));
                choices.push("none".into());
                let now = match line {
                    Line::PictureModel => &mut s.picture_model,
                    Line::VideoModel => &mut s.video_model,
                    _ => &mut s.object_model,
                };
                *now = next(&choices, now);
                Some(Want::Keep(s))
            }
            Line::Figure => {
                s.character = next(view.characters, &s.character);
                Some(Want::Keep(s))
            }
            Line::Voice => {
                let mut choices = vec![String::new()];
                choices.extend(view.voices.iter().cloned());
                s.voice = next(&choices, &s.voice);
                Some(Want::Keep(s))
            }
        }
    }
}

impl Window {
    /// When what is drawn changes by itself, with nothing happening: "Copied" going back to the
    /// Copy button, the title of the chat a request went to unlit. The window is drawn again then.
    pub fn next_change(&self) -> Option<std::time::Instant> {
        let copied = self.copied.as_ref().map(|(at, _)| *at + std::time::Duration::from_secs(2));
        let went = self.went.as_ref().map(|(_, at)| *at + WENT_SHOWN);
        [copied, went].into_iter().flatten().filter(|at| *at > std::time::Instant::now()).min()
    }
}

/// Whether a service is a program on the host (`spatipal_core::mcp::shown` says so): it has
/// no sign-in with the browser, nor an application of its own.
fn is_program(s: &spatipal_core::mcp::Shown) -> bool {
    s.what == "a program on the host"
}

/// The start of an application's ID, to know it by: Google's run to some seventy characters.
fn short_id(id: &str) -> String {
    match id.char_indices().nth(16) {
        Some((at, _)) => format!("{}\u{2026}", &id[..at]),
        None => id.to_string(),
    }
}

/// The one after `now` in `choices`, round again at the end.
/// What waits for the buddy's yes, as the window says it, a line each: "Waiting for your yes:
/// typing into SpatiQuill", then "and: closing SpatiMesh". At most four lines; the rest counted.
fn held_lines(held: &[String]) -> Vec<String> {
    const MOST: usize = 4;
    let mut lines: Vec<String> = held.iter().take(MOST).enumerate().map(|(i, what)| if i == 0 { format!("Waiting for your yes: {what}") } else { format!("and: {what}") }).collect();
    if held.len() > MOST {
        if let Some(last) = lines.last_mut() {
            last.push_str(&format!(" (and {} more)", held.len() - MOST));
        }
    }
    lines
}

impl View<'_> {
    /// The settings to change and keep: as shown, with the pal chosen still chosen though another is in
    /// its place.
    fn to_keep(&self) -> Settings {
        Settings { pal: self.chosen.to_string(), ..self.settings.clone() }
    }
}

fn next<S: AsRef<str>>(choices: &[S], now: &str) -> String {
    if choices.is_empty() {
        return now.to_string();
    }
    let at = choices.iter().position(|c| c.as_ref() == now).map(|i| (i + 1) % choices.len()).unwrap_or(0);
    choices[at].as_ref().to_string()
}

/// Whether the line is the pal's own -- its name, personality, figure, voice -- rather than
/// SpatiPal's.
fn is_the_pals(line: Line) -> bool {
    matches!(line, Line::Name | Line::Persona | Line::Figure | Line::Voice | Line::Described)
}

fn label(line: Line) -> &'static str {
    match line {
        Line::Pal => "Pal",
        Line::On => "Start with the room",
        Line::Shown => "Show its figure",
        Line::Name => "Name (what it answers to)",
        Line::Persona => "Personality",
        Line::Figure => "Figure",
        Line::Voice => "Voice",
        Line::Described => "Voice described",
        Line::Spoken => "Speak answers",
        Line::Listening => "Listen for its name",
        Line::Thinking => "While the larger model thinks",
        Line::Continue => "Go on in the last chat",
        Line::Topics => "Sort requests into topics",
        Line::PictureModel => "Pictures made with",
        Line::VideoModel => "Videos made with",
        Line::ObjectModel => "3D objects made with",
    }
}

fn on(b: bool) -> String {
    if b { "On".into() } else { "Off".into() }
}

/// The figure the room makes by itself, as the settings call it, whatever its pal is named.
const SPATI: &str = "Spati";

fn value(line: Line, view: &View) -> String {
    let s = view.settings;
    let p = view.pack;
    match line {
        Line::Pal => match (p.is_built_in(), !p.is_awaiting()) {
            (true, true) if view.pals.is_empty() => format!("{} (built in; others: docs/spatipal-pals.md)", s.name),
            (true, true) => format!("{} (built in)", s.name),
            // Chosen, but its folder could not be read: the built-in one, until it can.
            (true, false) => format!("{}, as {} cannot be read", s.name, view.chosen),
            (false, _) if !p.writable => format!("{} (pals/{}, read-only)", s.name, p.folder),
            (false, _) => format!("{} (pals/{})", s.name, p.folder),
        },
        Line::On => on(s.on),
        Line::Shown => if s.shown { "Shown".into() } else { "Hidden (still listening)".into() },
        Line::Name => s.name.clone(),
        // A private pal's is not on show: pressed, it is there to change.
        Line::Persona if !p.is_built_in() && p.about.private => "Its own (private)".into(),
        Line::Persona if s.persona.trim().is_empty() => "None".into(),
        Line::Persona => short(&flat(&s.persona)),
        Line::Figure if p.is_built_in() => if s.character == crate::store::BUILT_IN { SPATI.into() } else { s.character.clone() },
        Line::Figure => match &p.figure {
            Some(_) => format!("{} (its folder's)", p.about.figure.trim()),
            None => format!("{SPATI} (none in its folder)"),
        },
        Line::Voice => if s.voice.is_empty() { "Described in words".into() } else { s.voice.clone() },
        Line::Described => short(&s.described),
        Line::Spoken => on(s.spoken),
        Line::Listening => on(s.listening),
        Line::Thinking => match s.thinking.as_str() {
            "quiet" => "Show it".into(),
            "read" => "Read the thinking aloud".into(),
            _ => "A soft tone".into(),
        },
        Line::Continue => match s.continue_hours {
            0 => "Never: a new chat each time".into(),
            h if h >= 100_000 => "Always".into(),
            h => format!("If within {h} h"),
        },
        Line::Topics if s.topics => "On: small talk in Everyday, each subject its own chat".into(),
        Line::Topics => "Off: each request in the chat open".into(),
        Line::PictureModel | Line::VideoModel | Line::ObjectModel => {
            let chosen = match line {
                Line::PictureModel => &s.picture_model,
                Line::VideoModel => &s.video_model,
                _ => &s.object_model,
            };
            match chosen.as_str() {
                "" => match view.makers.iter().find(|(k, _)| Some(*k) == line.makes()) {
                    Some((_, first)) => format!("hemera's first: {first}"),
                    None => "hemera's first".into(),
                },
                "none" => "Off".into(),
                named => named.to_string(),
            }
        }
    }
}

fn text_of(line: Line, view: &View) -> String {
    let s = view.settings;
    match line {
        Line::Name => s.name.clone(),
        Line::Persona => flat(&s.persona),
        Line::Described => s.described.clone(),
        _ => String::new(),
    }
}

fn set_text(line: Line, text: &str, s: &mut Settings) {
    match line {
        Line::Name if !text.is_empty() => s.name = text.to_string(),
        Line::Persona => s.persona = unflat(text),
        Line::Described => s.described = text.to_string(),
        _ => {}
    }
}

/// A personality of more than one line -- a pal's persona.md is pages of its own -- in the
/// one-line field: each line break shown as a pilcrow, and put back where one is when it is kept.
const BREAK: &str = " \u{b6} ";

fn flat(text: &str) -> String {
    text.trim().replace("\r\n", "\n").replace('\n', BREAK)
}

fn unflat(text: &str) -> String {
    let parts: Vec<&str> = text.split('\u{b6}').collect();
    let last = parts.len().saturating_sub(1);
    parts
        .iter()
        .enumerate()
        .map(|(i, part)| {
            let part = if i > 0 { part.strip_prefix(' ').unwrap_or(part) } else { part };
            if i < last { part.strip_suffix(' ').unwrap_or(part) } else { part }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn short(text: &str) -> String {
    let mut t: String = text.chars().take(48).collect();
    if text.chars().count() > 48 {
        t.push('\u{2026}');
    }
    t
}

/// One thing said, as drawn.
struct Block {
    mine: bool,
    text: String,
    thinking: String,
    did: Vec<String>,
    /// The larger model's name, when it answered.
    model: String,
}

const TEXT_EM: f32 = theme::ROW_EM * 0.82;
const SMALL_EM: f32 = theme::DETAIL_EM * 0.9;
const BUBBLE_PAD: f32 = 18.0;
/// How much of the larger model's thinking is shown: the end of it, as it goes.
const THINKING_SHOWN: usize = 600;

impl Block {
    fn of(said: &Said) -> Block {
        Block { mine: said.role == "user", text: shown(&said.text), thinking: said.thinking.clone(), did: said.did.clone(), model: String::new() }
    }

    fn did_line(&self) -> String {
        format!("\u{2713} {}", self.did.join(" \u{00B7} "))
    }

    fn thinking_shown(&self) -> String {
        let t = self.thinking.trim();
        let n = t.chars().count();
        if n > THINKING_SHOWN {
            format!("\u{2026}{}", t.chars().skip(n - THINKING_SHOWN).collect::<String>())
        } else {
            t.to_string()
        }
    }

    fn height(&self, p: &mut Painter, gl: &Gl, width: f32) -> f32 {
        let inner = width * if self.mine { 0.78 } else { 0.92 } - BUBBLE_PAD * 2.0;
        let mut h = BUBBLE_PAD * 2.0;
        if !self.model.is_empty() {
            h += SMALL_EM * 1.4;
        }
        if !self.thinking.is_empty() {
            h += p.measure_left(gl, &self.thinking_shown(), SMALL_EM, inner).1 + 10.0;
        }
        if !self.text.is_empty() {
            h += p.measure_left(gl, &self.text, TEXT_EM, inner).1;
        }
        if !self.did.is_empty() {
            h += p.measure_left(gl, &self.did_line(), SMALL_EM, inner).1 + SMALL_EM * 0.3;
        }
        h
    }

    /// Drawn in `rect`; where its bubble is.
    fn draw(&self, p: &mut Painter, gl: &Gl, rect: Rect, width: f32) -> Rect {
        let w = width * if self.mine { 0.78 } else { 0.92 };
        let inner = w - BUBBLE_PAD * 2.0;
        // Its text, at the size it needs, at most `w` wide.
        let text_w = if self.text.is_empty() { 0.0 } else { p.measure_left(gl, &self.text, TEXT_EM, inner).0 };
        let bubble_w = if self.mine { (text_w + BUBBLE_PAD * 2.0).min(w) } else { w };
        let x = if self.mine { rect.x + rect.w - bubble_w } else { rect.x };
        let bubble = Rect::new(x, rect.y, bubble_w, rect.h);
        if self.mine {
            p.fill(gl, bubble, 22.0, theme::selected());
        } else {
            p.fill(gl, bubble, 22.0, theme::raised());
        }
        let mut y = rect.y + BUBBLE_PAD;
        let left = x + BUBBLE_PAD;
        if !self.model.is_empty() {
            p.text_left(gl, &format!("Thinking with {}", self.model), left, y, SMALL_EM, inner, look::VIOLET);
            y += SMALL_EM * 1.4;
        }
        if !self.thinking.is_empty() {
            let (_, h) = p.text_left(gl, &self.thinking_shown(), left, y, SMALL_EM, inner, theme::ink_hint());
            y += h + 10.0;
        }
        if !self.text.is_empty() {
            let (_, h) = p.text_left(gl, &self.text, left, y, TEXT_EM, inner, if self.mine { theme::ink() } else { theme::ink_row() });
            y += h;
        }
        if !self.did.is_empty() {
            p.text_left(gl, &self.did_line(), left, y + SMALL_EM * 0.3, SMALL_EM, inner, look::TEAL);
        }
        bubble
    }
}

/// A model's text as shown: the marks small models put in for emphasis though told not to
/// (`**`, `__`, a backtick) taken out, and a trailing line's end.
fn shown(text: &str) -> String {
    text.replace("**", "").replace("__", "").replace('`', "").trim().to_string()
}

/// A moment in a list, as every app says it: "Today 22:33", "28 Oct", "28 Oct 2025"
/// (`look::when`).
fn short_time(epoch: u64) -> String {
    look::when(Some(look::local(epoch as i64)), look::local(crate::store::now() as i64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_app::{Key, Modifiers};

    fn key(key: Key) -> Input {
        Input::Key { key, text: None, modifiers: Modifiers::default(), letter: None }
    }

    /// A folder of pals of a test's own, taken away when the test ends, passed or failed (three
    /// of them were left in TMPDIR by every run).
    struct Root(std::path::PathBuf);

    impl std::ops::Deref for Root {
        type Target = std::path::PathBuf;
        fn deref(&self) -> &std::path::PathBuf {
            &self.0
        }
    }

    impl AsRef<std::path::Path> for Root {
        fn as_ref(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn pals_root(name: &str) -> Root {
        let root = std::env::temp_dir().join(format!("spatipal-ui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Root(root)
    }

    fn view<'a>(settings: &'a Settings, pack: &'a crate::pack::Pack, pals: &'a [String], voices: &'a [String]) -> View<'a> {
        View { chats: &[], current: None, answering: None, speaking: false, settings, chosen: &settings.pal, listening: false, look: false, status: "", trouble: None, held: None, question: None, voices, makers: &[], characters: &[], pack, pals, remembers: "", memory: &[], services: &[], profiles: &[] }
    }

    #[test]
    fn the_memorys_changes_follow_the_settings_own_lines_by_their_rows() {
        // The rows before them: every heading and line of the settings' own, then the memory's
        // heading and what it keeps. A press on the row after is the newest change's.
        assert_eq!(Window::own_rows(), LINES.len() + LINES.iter().map(|(_, lines)| lines.len()).sum::<usize>());
        assert_eq!(Window::line_at(Window::own_rows() - 1), Some(Line::ObjectModel));
        assert_eq!(Window::line_at(Window::own_rows()), None);
    }

    #[test]
    fn control_delete_forgets_the_open_chat_only_pressed_twice_and_with_nothing_typed() {
        let chats: Vec<Chat> = ["a", "b"].iter().map(|id| Chat { id: id.to_string(), ..Default::default() }).collect();
        let settings = Settings::default();
        let root = pals_root("delete");
        let spati = crate::pack::Pack::built_in_at(&root, &settings);
        let view = View {
            chats: &chats,
            current: Some(1),
            answering: None,
            speaking: false,
            settings: &settings,
            chosen: &settings.pal,
            listening: false,
            look: false,
            status: "",
            trouble: None,
            held: None,
            question: None,
            voices: &[],
            makers: &[],
            characters: &[],
            pack: &spati,
            pals: &[],
            remembers: "",
            memory: &[],
            services: &[],
            profiles: &[],
        };
        let delete = || Input::Key { key: Key::Delete, text: None, modifiers: Modifiers { control: true, ..Default::default() }, letter: None };
        let mut w = Window::new();
        // Something typed: the key is the field's.
        w.field.set("hello world");
        assert!(w.input(delete(), &view).is_none());
        assert!(w.asking.is_none());
        // Nothing typed: it asks, about the chat open; Return is Cancel and nothing is lost.
        w.field.set("");
        assert!(w.input(delete(), &view).is_none());
        assert!(w.asking.is_some());
        assert!(w.input(key(Key::Enter), &view).is_none());
        assert!(w.asking.is_none());
        // Asked again, the yes chosen: the chat is deleted, by its id.
        assert!(w.input(delete(), &view).is_none());
        assert!(w.input(key(Key::Right), &view).is_none());
        assert!(matches!(w.input(key(Key::Enter), &view), Some(Want::ForgetChat(id)) if id == "b"));
    }

    #[test]
    fn an_answer_is_shown_coming_only_in_the_chat_it_was_asked_in() {
        let chats: Vec<Chat> = ["a", "b"].iter().map(|id| Chat { id: id.to_string(), ..Default::default() }).collect();
        let settings = Settings::default();
        let root = pals_root("coming");
        let spati = crate::pack::Pack::built_in_at(&root, &settings);
        let answering = Answering { turn: 1, chat: "b".into(), text: "So far".into(), ..Default::default() };
        let mut view = view(&settings, &spati, &[], &[]);
        view.chats = &chats;
        view.answering = Some(&answering);
        // Asked in b, and b is open: shown.
        view.current = Some(1);
        assert_eq!(view.coming().map(|a| a.text.as_str()), Some("So far"));
        // Another chat opened while it comes, or none open: that chat as it is.
        view.current = Some(0);
        assert!(view.coming().is_none());
        view.current = None;
        assert!(view.coming().is_none());
    }

    #[test]
    fn a_question_is_shown_on_its_page_unless_something_is_typed_in_the_settings() {
        let mut w = Window::new();
        w.page = Page::Settings;
        w.editing = Some(Line::Name);
        w.show_question();
        assert!(w.page == Page::Settings, "taken from under their hands");
        w.editing = None;
        w.show_question();
        assert!(w.page == Page::Chat, "a question asked, and the settings shown");
    }

    #[test]
    fn the_bin_asks_first_and_escape_is_cancel() {
        let mut w = Window::new();
        assert!(w.ask_to_forget("a".into()).is_none());
        let settings = Settings::default();
        let root = pals_root("bin");
        let spati = crate::pack::Pack::built_in_at(&root, &settings);
        let view = view(&settings, &spati, &[], &[]);
        assert!(w.input(key(Key::Escape), &view).is_none());
        assert!(w.asking.is_none());
    }

    #[test]
    fn its_settings_keep_its_own_and_say_where_the_rest_went() {
        // The pal first, with its own lines; then SpatiPal's; hemera, the models and dictation
        // are the room's now.
        let labels: Vec<&str> = LINES.iter().flat_map(|(_, lines)| lines.iter().map(|l| label(*l))).collect();
        assert_eq!(
            labels,
            [
                "Pal",
                "Name (what it answers to)",
                "Personality",
                "Figure",
                "Voice",
                "Voice described",
                "Start with the room",
                "Show its figure",
                "Speak answers",
                "Listen for its name",
                "While the larger model thinks",
                "Go on in the last chat",
                // (Round 3 of the review of 2026-12-22: topics could be turned off only in the file.)
                "Sort requests into topics",
                "Pictures made with",
                "Videos made with",
                "3D objects made with",
            ]
        );
        let headings: Vec<&str> = LINES.iter().map(|(h, _)| *h).collect();
        assert_eq!(headings, ["Who it is", "Assistant", "Chats", "Making things"]);
        assert!(LINES[0].1.iter().all(|l| *l == Line::Pal || is_the_pals(*l)));
        assert!(ELSEWHERE.contains("Spatiand's settings, under AI"));
        assert!(ELSEWHERE.ends_with('.'));
    }

    #[test]
    fn the_pal_is_the_built_in_one_first_then_each_installed_and_never_none() {
        let root = pals_root("choice");
        std::fs::create_dir_all(root.join("mira")).unwrap();
        std::fs::write(root.join("mira").join("pal.json"), r#"{"name": "Mira"}"#).unwrap();
        let settings = Settings::default();
        let spati = crate::pack::Pack::built_in_at(&root, &settings);
        let pals = vec!["mira".to_string()];
        let v = view(&settings, &spati, &pals, &[]);
        assert_eq!(value(Line::Pal, &v), "Spati (built in)");
        assert!(!LINES.iter().flat_map(|(_, l)| l.iter()).any(|l| value(*l, &v).starts_with("None (")));
        // Chosen: the built-in one, then the pal, then the built-in one again.
        let mut w = Window::new();
        let Some(Want::Keep(s)) = w.choose_line(Line::Pal, &v) else { panic!("the pal line should choose") };
        assert_eq!(s.pal, "mira");
        let mira = crate::pack::Pack::load_at(&root, "mira").unwrap();
        let as_mira = mira.over(&s);
        let v = view(&as_mira, &mira, &pals, &[]);
        assert_eq!(value(Line::Pal, &v), "Mira (pals/mira)");
        let Some(Want::Keep(s)) = w.choose_line(Line::Pal, &v) else { panic!("the pal line should choose") };
        assert_eq!(s.pal, "");
        // The built-in one alone: said so, and how to have another.
        let v = view(&settings, &spati, &[], &[]);
        assert!(value(Line::Pal, &v).starts_with("Spati (built in"));
        assert!(matches!(w.choose_line(Line::Pal, &v), Some(Want::Note(n)) if n.contains("assistant/pals/")));
        // A pal chosen whose folder cannot be read: said so; the built-in one is used meanwhile.
        // Another line changed leaves it chosen; the pal line pressed goes on from it.
        std::fs::create_dir_all(root.join("gone")).unwrap();
        let (spati, unread) = crate::pack::chosen_at(&root, &Settings { pal: "gone".into(), ..Settings::default() });
        assert!(unread.is_some() && spati.is_awaiting());
        let v = View { chosen: "gone", ..view(&settings, &spati, &pals, &[]) };
        assert_eq!(value(Line::Pal, &v), "Spati, as gone cannot be read");
        assert!(matches!(w.choose_line(Line::Spoken, &v), Some(Want::Keep(s)) if s.pal == "gone" && s.spoken != settings.spoken));
        assert!(matches!(w.choose_line(Line::Pal, &v), Some(Want::Keep(s)) if s.pal.is_empty()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_installed_pals_lines_are_its_own_and_the_built_in_ones_are_the_settings() {
        let root = pals_root("lines");
        let dir = root.join("mira");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pal.json"), r#"{"name": "Mira", "persona": "persona.md", "voice": "alba"}"#).unwrap();
        std::fs::write(dir.join("persona.md"), "You are Mira.\n\nYou tease.").unwrap();
        let settings = Settings::default();
        let mira = crate::pack::Pack::load_at(&root, "mira").unwrap();
        let shown = mira.over(&settings);
        let voices = vec!["alba".to_string(), "bram".to_string()];
        let v = view(&shown, &mira, &[], &voices);
        assert_eq!(value(Line::Name, &v), "Mira");
        assert_eq!(value(Line::Voice, &v), "alba");
        assert_eq!(value(Line::Figure, &v), "Spati (none in its folder)");
        let mut w = Window::new();
        // Its figure is its folder's; its voice and its words are changed here.
        assert!(matches!(w.choose_line(Line::Figure, &v), Some(Want::Note(n)) if n.contains("assistant/pals/mira")));
        let Some(Want::Keep(s)) = w.choose_line(Line::Voice, &v) else { panic!("the voice should step") };
        assert_eq!(s.voice, "bram");
        assert!(w.choose_line(Line::Persona, &v).is_none());
        assert_eq!(w.editing, Some(Line::Persona));
        // Its personality's lines in the one-line field, and back as they were.
        assert_eq!(w.edit.text, "You are Mira. \u{b6}  \u{b6} You tease.");
        let mut kept = shown.clone();
        set_text(Line::Persona, &w.edit.text, &mut kept);
        assert_eq!(kept.persona, shown.persona);
        assert_eq!(unflat("a\u{b6}b \u{b6} c"), "a\nb\nc");
        // The built-in one's figure is chosen here, among the room's.
        let spati = crate::pack::Pack::built_in_at(&root, &settings);
        let characters = vec![crate::store::BUILT_IN.to_string(), "hero.vrm".to_string()];
        let v = View { characters: &characters, ..view(&settings, &spati, &[], &[]) };
        assert_eq!(value(Line::Figure, &v), "Spati");
        let Some(Want::Keep(s)) = w.choose_line(Line::Figure, &v) else { panic!("the built-in one's figure should step") };
        assert_eq!(s.character, "hero.vrm");
        assert_eq!(value(Line::Figure, &View { settings: &s, ..v }), "hero.vrm");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_pal_that_cannot_be_written_shows_its_lines_and_says_why_they_stay() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = pals_root("readonly");
        let dir = root.join("mira");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pal.json"), r#"{"name": "Mira", "private": true}"#).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let mira = crate::pack::Pack::load_at(&root, "mira").unwrap();
        let shown = mira.over(&Settings::default());
        let v = view(&shown, &mira, &[], &[]);
        assert_eq!(value(Line::Pal, &v), "Mira (pals/mira, read-only)");
        assert_eq!(value(Line::Name, &v), "Mira");
        // A private one's personality is not on show in the room.
        assert_eq!(value(Line::Persona, &v), "Its own (private)");
        let mut w = Window::new();
        for line in [Line::Name, Line::Persona, Line::Voice, Line::Described] {
            assert!(matches!(w.choose_line(line, &v), Some(Want::Note(n)) if n.contains("cannot be changed")));
            assert!(w.editing.is_none());
        }
        // SpatiPal's own lines are still SpatiPal's to change.
        assert!(matches!(w.choose_line(Line::Spoken, &v), Some(Want::Keep(_))));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
    /// The row of the settings' services part that a service's `row` is, its first being
    /// `nth` after "Add a service": counted by [`SERVICE_ROWS`], as the window counts.
    fn service_at(nth: usize, row: ServiceRow) -> usize {
        1 + nth * SERVICE_ROWS.len() + SERVICE_ROWS.iter().position(|r| *r == row).unwrap()
    }

    fn change(want: Option<Want>) -> Option<spatipal_core::mcp::Change> {
        match want {
            Some(Want::Service(change)) => Some(change),
            _ => None,
        }
    }

    #[test]
    fn a_service_is_added_turned_signed_in_to_and_removed_at_the_second_press() {
        use spatipal_core::mcp::{Change, Shown};
        let settings = Settings::default();
        let pack = crate::pack::Pack::built_in(&settings);
        let mut v = view(&settings, &pack, &[], &[]);
        let services = [Shown { name: "mail".into(), what: "mail.example".into(), on: true, asks: true, tools: 3, ..Default::default() }];
        v.services = &services;
        let mut w = Window::new();
        let at = |row| service_at(0, row);
        // A new one is typed: its name, then where it is.
        assert!(w.choose_service(0, &v).is_none());
        assert_eq!(w.service_edit, Some(ServiceEdit::Add));
        w.edit.set("notes python3 notes.py");
        assert_eq!(change(w.service_typed(&v)), Some(Change::Add { line: "notes python3 notes.py".into() }));
        assert!(w.service_edit.is_none());
        // Nothing typed adds nothing.
        w.choose_service(0, &v);
        assert!(w.service_typed(&v).is_none());
        // Its own rows: on and off, asking, its sign-in.
        assert_eq!(change(w.choose_service(at(ServiceRow::Itself), &v)), Some(Change::Turn { name: "mail".into(), on: false }));
        assert_eq!(change(w.choose_service(at(ServiceRow::Asks), &v)), Some(Change::Asks { name: "mail".into(), asks: false }));
        assert!(w.choose_service(at(ServiceRow::Typed), &v).is_none());
        assert_eq!(w.service_edit, Some(ServiceEdit::SignIn("mail".into())));
        assert!(w.edit.secret);
        w.edit.set("made-up-token");
        assert_eq!(change(w.service_typed(&v)), Some(Change::SignIn { name: "mail".into(), secret: "made-up-token".into() }));
        assert!(w.edit.text.is_empty());
        // With the browser: no profile to choose, SpatiMesh opens its own.
        let signs_in = |want: Option<Want>| match want {
            Some(Want::SignIn { name, profile }) => Some((name, profile)),
            _ => None,
        };
        assert_eq!(signs_in(w.choose_service(at(ServiceRow::Browser), &v)), Some(("mail".to_string(), None)));
        // Several: one is chosen first, each time, and it is not kept after.
        let profile = |id: &str, name: &str| spatiand_app::browser::Profile { id: id.into(), name: name.into(), colour: [0; 3], locked: false };
        let profiles = [profile("default", "Home"), profile("p2", "Work")];
        v.profiles = &profiles;
        assert!(matches!(w.choose_service(at(ServiceRow::Browser), &v), Some(Want::Note(_))));
        assert!(w.choose_service(at(ServiceRow::Profile), &v).is_none());
        assert!(w.choose_service(at(ServiceRow::Profile), &v).is_none());
        assert_eq!(w.signing, Some(("mail".into(), 1)));
        assert_eq!(signs_in(w.choose_service(at(ServiceRow::Browser), &v)), Some(("mail".to_string(), Some("p2".to_string()))));
        assert!(matches!(w.choose_service(at(ServiceRow::Browser), &v), Some(Want::Note(_))));
        // A program on the host has no browser sign-in, nor an application of its own.
        let program = [Shown { name: "notes".into(), what: "a program on the host".into(), on: true, asks: true, tools: 1, ..Default::default() }];
        v.services = &program;
        assert!(matches!(w.choose_service(at(ServiceRow::Browser), &v), Some(Want::Note(_))));
        assert!(matches!(w.choose_service(at(ServiceRow::Application), &v), Some(Want::Note(n)) if n.contains("a program on the host")));
        assert!(w.service_edit.is_none());
        v.services = &services;
        // Removed at the second press, and not if something else was pressed between.
        assert!(w.choose_service(at(ServiceRow::Remove), &v).is_none());
        assert_eq!(w.removing.as_deref(), Some("mail"));
        assert!(change(w.choose_service(at(ServiceRow::Asks), &v)).is_some());
        assert!(w.choose_service(at(ServiceRow::Remove), &v).is_none());
        assert_eq!(change(w.choose_service(at(ServiceRow::Remove), &v)), Some(Change::Remove { name: "mail".into() }));
        // Past the last service there is nothing.
        assert!(w.choose_service(service_at(1, ServiceRow::Itself), &v).is_none());
    }

    #[test]
    fn a_services_rows_are_drawn_and_chosen_by_one_list() {
        use spatipal_core::mcp::Shown;
        let settings = Settings::default();
        let pack = crate::pack::Pack::built_in(&settings);
        let mut v = view(&settings, &pack, &[], &[]);
        let services = [
            Shown { name: "notes".into(), what: "a program on the host".into(), on: true, asks: true, tools: 2, ..Default::default() },
            Shown { name: "gmail".into(), what: "gmailmcp.googleapis.com".into(), on: true, asks: true, tools: 30, client: "123456789012-abcdefghijklmnop.apps.googleusercontent.com".into(), client_asks: "gmail.readonly gmail.compose".into(), ..Default::default() },
            Shown { name: "drive".into(), what: "drivemcp.googleapis.com".into(), on: true, asks: true, trouble: spatipal_core::mcp::RUN_OUT.into(), ..Default::default() },
        ];
        v.services = &services;
        let w = Window::new();
        let drawn = |s: &Shown| SERVICE_ROWS.iter().map(|row| w.service_row(*row, s, &v)).map(|r| (r.label, r.trailing.unwrap_or_default())).collect::<Vec<_>>();
        // Its own application right after the sign-in typed; seven rows, in this order.
        let labels: Vec<String> = drawn(&services[1]).into_iter().map(|(label, _)| label).collect();
        assert_eq!(labels, ["gmail (gmailmcp.googleapis.com)", "Ask before it changes anything", "Sign-in, kept on the host", "Its own application", "Whose SpatiMesh profile", "Sign in with SpatiMesh", "Remove"]);
        // Its application: none, the ID shortened with what it may ask for, or not one at all.
        assert_eq!(drawn(&services[1])[3].1, "123456789012-abc\u{2026} \u{00b7} gmail.readonly gmail.compose \u{00b7} press to change");
        assert_eq!(drawn(&services[2])[3].1, "None \u{00b7} the service registers SpatiPal itself");
        assert_eq!(drawn(&services[0])[3].1, NO_BROWSER);
        // A sign-in that has run out: not signed in, and said why.
        assert_eq!(drawn(&services[2])[0].1, "Not answering: its sign-in has run out: sign in again");
        assert_eq!(drawn(&services[2])[2].1, "None \u{00b7} press to give one");
        assert_eq!(drawn(&services[2])[5].1, "Press to sign in");
        // A press on each row is that row's, for every service in turn.
        let mut w = Window::new();
        for (nth, s) in services.iter().enumerate() {
            assert!(matches!(w.choose_service(service_at(nth, ServiceRow::Itself), &v), Some(Want::Service(spatipal_core::mcp::Change::Turn { name, .. })) if name == s.name));
            w.choose_service(service_at(nth, ServiceRow::Application), &v);
            assert_eq!(matches!(&w.service_edit, Some(ServiceEdit::Client { name, step: Step::Id, .. }) if *name == s.name), !is_program(s), "{}", s.name);
            w.service_edit = None;
        }
    }

    #[test]
    fn its_own_application_is_typed_in_three_steps_the_secret_unseen_and_sent_at_the_last_enter() {
        use spatipal_core::mcp::{Change, Shown};
        let settings = Settings::default();
        let pack = crate::pack::Pack::built_in(&settings);
        let mut v = view(&settings, &pack, &[], &[]);
        let none = [Shown { name: "gmail".into(), what: "gmailmcp.googleapis.com".into(), on: true, asks: true, tools: 30, ..Default::default() }];
        let kept = [Shown { client: "made-up-id.apps.example".into(), client_asks: "gmail.readonly".into(), ..none[0].clone() }];
        v.services = &none;
        let mut w = Window::new();
        w.page = Page::Settings;
        let app = service_at(0, ServiceRow::Application);
        let step = |w: &Window| match &w.service_edit {
            Some(ServiceEdit::Client { step, .. }) => Some(*step),
            _ => None,
        };
        // (1) Its ID, seen, with the address to write down on the service's site on show.
        assert!(w.choose_service(app, &v).is_none());
        assert_eq!((step(&w), w.edit.secret, w.edit.text.as_str()), (Some(Step::Id), false, ""));
        assert!(w.edit.hint.starts_with("gmail: its application's ID"));
        assert_eq!(w.service_note(), Some(format!("On its site, write down where it sends you back: {}", crate::sign_in::redirect())));
        assert!(w.service_note().unwrap().ends_with("/signed-in"));
        w.edit.set("made-up-id.apps.example");
        assert!(w.input(key(Key::Enter), &v).is_none());
        // (2) Its secret, unseen, the address no longer shown; nothing sent yet.
        assert_eq!((step(&w), w.edit.secret, w.edit.text.as_str()), (Some(Step::Secret), true, ""));
        assert!(w.service_note().is_none());
        w.edit.set("made-up-secret");
        assert!(w.input(key(Key::Enter), &v).is_none());
        // (3) What it may ask for, seen again, the hint giving the form; the last Enter sends it.
        assert_eq!((step(&w), w.edit.secret, w.edit.text.as_str()), (Some(Step::Asks), false, ""));
        assert!(w.edit.hint.contains("gmail.readonly gmail.compose"));
        // (A press elsewhere sends nothing, and leaves the steps where they were.)
        assert!(w.input(Input::Press { pressed: true, modifiers: Default::default() }, &v).is_none());
        assert_eq!(step(&w), Some(Step::Asks));
        w.edit.set("gmail.readonly gmail.compose");
        assert_eq!(
            change(w.input(key(Key::Enter), &v)),
            Some(Change::Client { name: "gmail".into(), id: "made-up-id.apps.example".into(), secret: "made-up-secret".into(), asks: "gmail.readonly gmail.compose".into() })
        );
        assert!(w.service_edit.is_none() && w.edit.text.is_empty());
        // Kept: the box holds its ID, then nothing for the secret (empty keeps the one held),
        // then what it asks for.
        v.services = &kept;
        w.choose_service(app, &v);
        assert_eq!(w.edit.text, "made-up-id.apps.example");
        assert!(w.input(key(Key::Enter), &v).is_none());
        assert!(w.edit.text.is_empty() && w.edit.secret);
        assert!(w.input(key(Key::Enter), &v).is_none());
        assert_eq!((w.edit.text.as_str(), w.edit.secret), ("gmail.readonly", false));
        assert_eq!(change(w.input(key(Key::Enter), &v)), Some(Change::Client { name: "gmail".into(), id: "made-up-id.apps.example".into(), secret: String::new(), asks: "gmail.readonly".into() }));
        // Escape at any step drops all of it, and nothing is sent.
        for steps in 0..3 {
            w.choose_service(app, &v);
            for _ in 0..steps {
                w.edit.set("typed");
                assert!(w.input(key(Key::Enter), &v).is_none());
            }
            assert!(w.input(key(Key::Escape), &v).is_none());
            assert!(w.service_edit.is_none() && w.edit.text.is_empty(), "after {steps} steps");
        }
        // Its ID emptied: the one kept forgotten, at once. With none kept, nothing is asked.
        w.choose_service(app, &v);
        w.edit.set("");
        assert_eq!(change(w.input(key(Key::Enter), &v)), Some(Change::Client { name: "gmail".into(), id: String::new(), secret: String::new(), asks: String::new() }));
        v.services = &none;
        w.choose_service(app, &v);
        assert!(w.input(key(Key::Enter), &v).is_none());
        assert!(w.service_edit.is_none());
        // Only the secret is unseen: a sign-in typed is too, the rest are not.
        assert!(ServiceEdit::SignIn("gmail".into()).unseen() && !ServiceEdit::Add.unseen());
    }

}
