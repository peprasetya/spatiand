//! What a Spatiand application is written against.
//!
//! An application is a process of its own that asks for windows in the room, is told what the
//! buddy does to them, and draws them with OpenGL ES -- the same program on the Deck, the Mac
//! and the Beam Pro. Underneath is the cut-down Wayland the compositor speaks on all three
//! ([`wire`], private) and one way per platform of handing a picture over without copying it
//! ([`gl`]); neither is in this interface.
//!
//! ```no_run
//! use spatiand_app::{App, Event};
//! let mut app = App::connect("id.prasetya.spatiand.example")?;
//! let window = app.open("Example", (1280, 720));
//! loop {
//!     for event in app.wait(None)? {
//!         match event {
//!             Event::Ready { .. } | Event::Frame { .. } => {
//!                 app.draw(window, |gl, size| { /* GL, into a picture of `size` */ })?;
//!             }
//!             Event::CloseRequested { .. } => return Ok(()),
//!             _ => {}
//!         }
//!     }
//! }
//! # Ok::<(), String>(())
//! ```
//!
//! **One picture or two.** [`App::mode`] says whether the buddy is being drawn a picture for
//! each eye, and [`Event::Mode`] says when that changes -- the glasses unplugged from a Mac.
//! A flat window need not care. Content with depth says how its two eyes are packed
//! ([`App::set_eyes`]) or claims a layer ([`App::set_layer`]), and in [`Mode::Flat`] draws one
//! eye instead.
//!
//! **The head.** An application that draws its own eye views ([`Layer::Projection`]) asks for
//! the room's poses ([`App::ask_poses`]), reads the newest just before it draws ([`App::pose`])
//! and says which it drew from ([`App::set_frame_pose`]): see [`pose`].
//!
//! **Put away.** A window the room puts away is drawn for nobody: [`Event::Away`] says so and
//! [`App::away`] asks it. Meanwhile drawing paints nothing and sends nothing, and everything
//! else goes on; brought back, a window is drawn at once as it is then.
//!
//! [`ui`] is the room's own look as widgets: what the launcher and the settings are drawn
//! with, for an application's lists, grids and fields. [`live_text`] is the text in a picture,
//! read by hemera, chosen, copied and translated as text.

use std::collections::HashMap;
use std::time::{Duration, Instant};

pub mod ai;
mod answers;
pub mod browser;
pub mod clipboard;
pub mod config;
pub mod describe;
pub mod gl;
pub mod instance;
mod keys;
pub mod live_text;
pub mod pose;
pub mod ui;
mod parent;
mod wake;
mod wire;

pub use describe::Description;
pub use keys::chord_char;
pub use gl::Gl;
pub use glow;
pub use pose::{HeadPose, Poses};
pub use wake::Waker;

/// One of an application's windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowId(pub(crate) u32);

#[cfg(feature = "testing")]
impl WindowId {
    /// A window by a number of the test's own choosing, for an application's tests of how it
    /// keeps its windows apart (the `testing` feature, which only tests ask for). The room is
    /// never asked anything with one.
    pub fn numbered(n: u32) -> WindowId {
        WindowId(n)
    }
}

/// A place in one of this application's windows for another application's window
/// ([`App::embed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EmbedId(pub(crate) u32);

/// Whether the buddy is being drawn one picture or a picture for each eye.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// One picture: a Mac's own screen, or glasses showing the same to both eyes.
    Flat,
    /// The room, with a picture drawn for each eye.
    Stereo,
}

/// How a window's two eyes are packed into its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EyeLayout {
    /// Both eyes see the whole picture.
    #[default]
    Mono,
    /// The left eye's view is the left half. Half-width and full-width are the same thing
    /// here: each eye is given its half stretched across the window.
    SideBySide,
    /// The left eye's view is the top half.
    TopBottom,
}

/// What a window is in the room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layer {
    /// An ordinary panel, moved and resized by the buddy.
    #[default]
    Window,
    /// A panel that follows the view.
    HeadLocked,
    /// The two eye views themselves, drawn by the application from the head's pose.
    Projection,
    /// The sky's front half: an equirectangular picture 180 degrees across.
    Sky180,
    /// All of the sky.
    Sky360,
}

/// Which edge of a window stays where it is when its picture changes shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Anchor {
    #[default]
    Centre,
    Top,
    Bottom,
}

/// A button of the pointer's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
    Other(u32),
}

/// A key, by what it does. Letters and digits are [`Key::Char`], in lower case whatever is
/// held; what was *typed* is the event's `text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Enter,
    Escape,
    Backspace,
    Delete,
    Tab,
    Space,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Char(char),
    Other,
}

/// A keyboard's key for what is playing ([`Event::MediaKey`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKey {
    /// The one key most keyboards have for both.
    PlayPause,
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    FastForward,
    Rewind,
}

impl MediaKey {
    pub(crate) fn from_wire(key: u32) -> Option<MediaKey> {
        Some(match key {
            1 => MediaKey::PlayPause,
            2 => MediaKey::Play,
            3 => MediaKey::Pause,
            4 => MediaKey::Stop,
            5 => MediaKey::Next,
            6 => MediaKey::Previous,
            7 => MediaKey::FastForward,
            8 => MediaKey::Rewind,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub logo: bool,
    /// Control held by the **right** Control key: a Mac's Command, which its room hands to its
    /// clients as the right Control (evdev 97), and on any other keyboard the right Control.
    /// `control` is set as well. An application's own chords (new tab, close tab) go on it
    /// where the left Control's are a program's (a terminal's Control-W).
    pub command: bool,
}

/// Something the compositor or the buddy did.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The buddy went between one picture and two.
    Mode(Mode),
    /// The platform went between dark and light ([`ui::theme::dark`] already says which):
    /// whatever is drawn in the theme's colours is to be drawn again.
    Look { dark: bool },
    /// The AI settings changed -- on the room's AI card, or on another machine and synchronised
    /// here: [`ai::settings`] has them as they are now. Told by the file's own events, as the
    /// look is: nothing is looked at on a timer.
    AiSettings,
    /// The buddy's hands did something -- a pad, a mouse, a button, a key -- and not the head:
    /// what controls an application fades itself are to wake on. Pointer motion over a window
    /// is not this, since the pointer sweeps with the head.
    Hands,
    /// A window may now be drawn. `suggested` is the size the compositor would give a window
    /// it knows nothing about, for an application with no idea of its own.
    Ready { window: WindowId, suggested: Option<(u32, u32)> },
    /// The buddy resized a window: draw it at this size, or at the nearest the content allows.
    /// Never the size the window already is: the room says a window's size with everything else
    /// it says of it (the keyboard, being put away), and that is no resize.
    Resized { window: WindowId, width: u32, height: u32 },
    /// The room put the window away -- hidden from its menu or the window list, or as the other
    /// window of an application that is the room -- or brought it back: xdg-shell's toplevel
    /// state `suspended`. While it is away nothing drawn is seen, so nothing is drawn:
    /// [`App::draw`] paints nothing and [`App::show_pixels`] fills nothing, and neither sends a
    /// picture. What the application does besides drawing goes on -- its sound, its work, its
    /// answers -- and so do the frame callbacks it asks for ([`App::ask_frame`]). **Brought
    /// back, draw it at once as it is now**: an application that draws only when something
    /// changed draws on this. [`App::away`] says it at any time.
    Away { window: WindowId, away: bool },
    /// The buddy closed a window. It stays until the application closes it.
    CloseRequested { window: WindowId },
    /// The buddy asked the application to quit, in this window: Command-Q, Control-Q
    /// (Control-Shift-Q where the application keeps Control-Q, [`App::keep_control_q`]). It
    /// comes instead of the key. All of the application's windows close and it ends -- after
    /// asking, in this window, where something would be lost (a program running, a copy not
    /// done, an edit not saved); a chooser cancels. The same on every platform.
    Quit { window: WindowId },
    /// The compositor would like the window's next picture: the answer to [`App::ask_frame`].
    Frame { window: WindowId, time_ms: u32 },
    /// Where the pointer is, in the window's own pixels from its top left.
    PointerMoved { window: WindowId, x: f32, y: f32 },
    PointerLeft { window: WindowId },
    /// `modifiers`: what was held on the keyboard as it was pressed or let go of.
    Button { window: WindowId, button: Button, pressed: bool, modifiers: Modifiers },
    /// A wheel or two fingers, in pixels; positive is down and to the right.
    Scroll { window: WindowId, dx: f32, dy: f32 },
    /// `code` is the key's position (Linux's number for it); `text` is what pressing it typed,
    /// if it types anything. `repeat` is a key held down.
    Key { window: WindowId, key: Key, code: u32, pressed: bool, repeat: bool, text: Option<String>, modifiers: Modifiers },
    Focus { window: WindowId, focused: bool },
    /// A layer was asked for and not given; the window is whatever it was before.
    LayerRefused { window: WindowId, layer: Layer },
    /// A layer only one window can have was taken back. The window is a window again.
    LayerLost { window: WindowId, layer: Layer },
    /// Two fingers pinched over a window that takes pinches ([`App::set_pinch_taken`]): how
    /// much they spread since the last, as a factor -- above one is zooming in.
    Pinch { window: WindowId, scale: f32 },
    /// A keyboard's media key went down or came up, for a window that says it is playing
    /// ([`App::set_media_keys`]) -- wherever the keyboard is typing. A key held is not
    /// repeated: what holding one means is the application's to do between the two.
    MediaKey { window: WindowId, key: MediaKey, pressed: bool },
    /// The room asks what the window shows: answer with [`App::describe`], promptly. Dictation
    /// leans its spelling towards what is said (a terminal's commands, a page's words), and the
    /// assistant reads a window this way. Not answered, the room makes do with the title.
    Describe { window: WindowId },
    /// The room hands the window a way to speak for the page it shows, for the room's assistant
    /// (`spatiand_xr_surface_v1.page`, since 15): take it with [`App::take_page`], or it is
    /// closed when the next comes. Only a client that bound that version is ever told (a test's
    /// stand-in for SpatiMesh; see `examples/page.rs`).
    Page { window: WindowId },
    /// The room tells its assistant something (`spatiand_assist_v1.happened`), as JSON. Only the
    /// assistant hears these.
    Room { json: String },
    /// Something dragged came over a window -- from this application (`own`) or another, from
    /// anywhere in the room -- at this point of it; `forms` are what it can be had as. While it
    /// is over the window, [`App::accept_drag`] says what the window would do with it there.
    DragEntered { window: WindowId, x: f32, y: f32, forms: Vec<String>, own: bool },
    DragMoved { window: WindowId, x: f32, y: f32 },
    DragLeft { window: WindowId },
    /// It was let go of here: [`App::drop_data`] has it, and [`App::finish_drop`] says the
    /// window is done with it.
    Dropped { window: WindowId, x: f32, y: f32, forms: Vec<String>, own: bool },
    /// A drag this application started ([`App::start_drag`]) is over: taken by where it went,
    /// and moved there rather than copied, or not taken at all.
    DragEnded { taken: bool, moved: bool },
    /// The room's answer to [`App::ask_poses`]: its poses are there to be read ([`App::pose`]),
    /// or there are none to give ([`App::poses`] says why) and the application carries on as a
    /// flat window. Both may come, in that order or the other: glasses plugged in after the
    /// application started.
    Poses { available: bool },
    /// Each eye is shown at this size, in pixels ([`App::eye_size`]): the glasses' own eye where
    /// the room drives them, or a viewer's that is not on this machine -- a headset being
    /// streamed to. Said with the poses ([`Event::Poses`]).
    EyeSize { width: u32, height: u32 },
    /// A window has gone inside a place in this window ([`App::embed`]): from now it is drawn
    /// there.
    EmbedAttached { window: WindowId, embed: EmbedId },
    /// The window inside a place here has gone -- closed or ended. The place stays, and can take
    /// another ([`App::show_page`] again).
    EmbedDetached { window: WindowId, embed: EmbedId },
    /// What was asked into a place here ([`App::show_page`]) will not come inside it: a SpatiMesh
    /// too old for places, which has opened the page in a window of its own instead. `reason`, in
    /// words fit to show. The place is empty and stays.
    EmbedRefused { window: WindowId, embed: EmbedId, reason: String },
    /// The window inside a place here said something ([`App::post_to_host`] on its side).
    EmbedMessage { window: WindowId, embed: EmbedId, message: String },
    /// This window is the inside of another's place, and that window said something
    /// ([`App::embed_send`] on its side).
    HostMessage { window: WindowId, message: String },
}

impl Event {
    /// The window an event is about, if it is about one.
    pub fn window(&self) -> Option<WindowId> {
        match self {
            Event::Mode(_)
            | Event::Hands
            | Event::Look { .. }
            | Event::AiSettings
            | Event::DragEnded { .. }
            | Event::Room { .. }
            | Event::Poses { .. }
            | Event::EyeSize { .. } => None,
            Event::Ready { window, .. }
            | Event::Resized { window, .. }
            | Event::Away { window, .. }
            | Event::CloseRequested { window }
            | Event::Quit { window }
            | Event::Frame { window, .. }
            | Event::PointerMoved { window, .. }
            | Event::PointerLeft { window }
            | Event::Button { window, .. }
            | Event::Scroll { window, .. }
            | Event::Key { window, .. }
            | Event::Focus { window, .. }
            | Event::LayerRefused { window, .. }
            | Event::LayerLost { window, .. }
            | Event::Pinch { window, .. }
            | Event::MediaKey { window, .. }
            | Event::Describe { window }
            | Event::Page { window }
            | Event::DragEntered { window, .. }
            | Event::DragMoved { window, .. }
            | Event::DragLeft { window }
            | Event::Dropped { window, .. }
            | Event::EmbedAttached { window, .. }
            | Event::EmbedDetached { window, .. }
            | Event::EmbedRefused { window, .. }
            | Event::EmbedMessage { window, .. }
            | Event::HostMessage { window, .. } => Some(*window),
        }
    }
}

/// An application's connection to the room.
pub struct App {
    app_id: String,
    wire: wire::Wire,
    queue: wayland_client::EventQueue<wire::Wire>,
    gl: Option<Gl>,
    /// Each window's size, and what it is drawn into once it has been drawn.
    windows: HashMap<WindowId, ((u32, u32), Option<gl::Target>)>,
    /// Files whose being readable is a reason to wake: see [`App::watch`]. The waker's end is
    /// always among them.
    watched: Vec<i32>,
    /// What [`App::waker`] wakes: the end of its pipe that `wait` sleeps on.
    waker: Waker,
    woken: wake::Woken,
    /// The files the look and the AI settings are read from, watched from the first `wait` on:
    /// their change wakes it.
    settings: Option<wake::Watched>,
    /// When the look was last looked at, only where those files cannot be watched: then once a
    /// second, as before.
    look_checked: Instant,
    /// The look not read yet: read at the first wait, for what changed while the application started.
    look_first: bool,
    /// The AI settings' file, read again when it changed: [`Event::AiSettings`].
    ai: ai::Watch,
    /// What the room was asked as its assistant and has not answered ([`App::room_ask`]).
    answers: answers::Answers,
}

impl App {
    /// Connect to the Spatiand this process was started by. `app_id` names the application to
    /// the room -- its icon, its controller layout, where its sound is placed.
    pub fn connect(app_id: &str) -> Result<App, String> {
        end_with_parent();
        let (wire, queue) = wire::Wire::connect()?;
        // Where the room cannot tell one process from another (the Mac, the Beam Pro), the
        // instance is named after the id, so that two of the same application each have their
        // own sound in the room; anything of this process's that hands sound to the room says
        // the same (`SPATIAND_APP_ID`).
        let app_id = if cfg!(any(target_os = "macos", target_os = "android")) {
            format!("{app_id}@{}", std::process::id())
        } else {
            app_id.to_string()
        };
        std::env::set_var("SPATIAND_APP_ID", &app_id);
        let ai = ai::Watch::new(&config::shared());
        let (waker, woken) = wake::pair()?;
        wake::set_first(&waker);
        let watched = vec![woken.fd()];
        let mut app = App { app_id, wire, queue, gl: None, windows: HashMap::new(), watched, waker, woken, settings: None, look_checked: Instant::now(), look_first: true, ai, answers: Default::default() };
        ui::theme::set_dark(look::platform_dark());
        // Once round, so the mode is the compositor's word and not this crate's guess by the
        // time anything is decided on it.
        app.queue.roundtrip(&mut app.wire).map_err(|e| format!("lost Spatiand: {e}"))?;
        app.wire.events.retain(|event| !matches!(event, Event::Mode(_)));
        Ok(app)
    }

    /// Shift, Control, Alt and the logo key as they are held now: what a click is to be read
    /// with (Shift-click, Control-click), since a pointer's button says nothing of the keys.
    pub fn modifiers(&self) -> Modifiers {
        self.wire.keyboard.held_modifiers()
    }

    pub fn mode(&self) -> Mode {
        self.wire.mode
    }

    /// The left Control's Q is the application's own key and not [`Event::Quit`]: for a
    /// terminal, whose programs have Control-Q (XON, readline's quoted-insert). Command-Q and
    /// Control-Shift-Q quit still.
    pub fn keep_control_q(&mut self, kept: bool) {
        self.wire.keyboard.control_q_kept = kept;
    }

    /// Whether this is Spatiand's room at all, and not a desktop the application was started
    /// on for development: layers and eye layouts mean something only in the room.
    pub fn in_the_room(&self) -> bool {
        self.wire.in_the_room()
    }

    /// Whether the room says when the buddy's hands stir ([`Event::Hands`], `spatiand_xr_v1`
    /// version 7 on). Where it does, pointer motion is not the hands' -- the pointer is cast
    /// from the head and sweeps whenever the buddy looks about -- and controls that hide
    /// themselves are woken by the hands, a press, a key or a scroll, never by motion: from the
    /// start, not only once the room has first said the hands.
    pub fn says_hands(&self) -> bool {
        self.wire.says_hands()
    }

    /// Open a window whose picture is `size` pixels. It may be drawn once it is [`Event::Ready`].
    pub fn open(&mut self, title: &str, size: (u32, u32)) -> WindowId {
        let id = self.wire.open(&self.app_id, title);
        self.windows.insert(id, (size, None));
        id
    }

    pub fn close(&mut self, window: WindowId) {
        if let Some((_, Some(target))) = self.windows.remove(&window) {
            if let Some(gl) = self.gl.as_ref() {
                target.destroy(gl, &mut self.wire, window);
            }
        }
        self.wire.close(window);
    }

    pub fn size(&self, window: WindowId) -> (u32, u32) {
        self.windows.get(&window).map_or((0, 0), |w| w.0)
    }

    /// Whether the room has put the window away, and nothing drawn for it is seen: see
    /// [`Event::Away`].
    pub fn away(&self, window: WindowId) -> bool {
        self.wire.is_away(window)
    }

    /// Change the size of a window's picture, which takes effect with the next one drawn.
    pub fn resize(&mut self, window: WindowId, size: (u32, u32)) {
        if let Some(entry) = self.windows.get_mut(&window) {
            entry.0 = (size.0.max(1), size.1.max(1));
        }
    }

    pub fn set_title(&mut self, window: WindowId, title: &str) {
        self.wire.set_title(window, title);
    }

    /// How the window's two eyes are packed, from its next picture on. `swapped` is for a
    /// source packed right eye first.
    pub fn set_eyes(&mut self, window: WindowId, eyes: EyeLayout, swapped: bool) {
        self.wire.set_eyes(window, eyes, swapped);
    }

    /// The size the window is, in the pixels the pointer is told in, where that is not its
    /// picture's size: a film with its two eyes side by side is a picture twice as wide as
    /// the window it is shown in, and a picture drawn finer than the window is sharper for it.
    /// `None` goes back to the picture's own size. From the next picture on.
    pub fn set_shape(&mut self, window: WindowId, shape: Option<(u32, u32)>) {
        self.wire.set_shape(window, shape);
    }

    /// What the window is in the room, from its next picture on. Silence is the yes: a claim
    /// that cannot be honoured comes back as [`Event::LayerRefused`].
    pub fn set_layer(&mut self, window: WindowId, layer: Layer) {
        self.wire.set_layer(window, layer);
    }

    /// Ask the room where the buddy's head and eyes are: for an application that draws its
    /// own eye views ([`Layer::Projection`]), and for nothing else -- a film with its two eyes
    /// already in it has no use for the head. The answer is [`Event::Poses`]; asked again, it
    /// is the same asking. See [`pose`].
    pub fn ask_poses(&mut self) {
        self.wire.ask_poses();
    }

    /// Stop receiving poses. [`App::pose`] is `None` from here until they are asked for again.
    pub fn stop_poses(&mut self) {
        self.wire.stop_poses();
    }

    /// What the room has said of its poses: not asked, not answered yet, none to give, or there.
    pub fn poses(&self) -> Poses {
        self.wire.pose_state.clone()
    }

    /// Where the head and the eyes are: the newest pose the room has written, read from its
    /// memory as this is called -- nothing is sent, so it is to be called as late as can be,
    /// just before drawing. `None` while there are no poses ([`App::poses`]), and for the
    /// moment before the room has written its first.
    pub fn pose(&self) -> Option<HeadPose> {
        self.wire.pose_channel.as_ref()?.newest()
    }

    /// The poses the room's ring still holds -- a few frames' worth -- the oldest first: to
    /// find where the head was at a time between two of them.
    pub fn pose_history(&self) -> Vec<HeadPose> {
        self.wire.pose_channel.as_ref().map(|c| c.history()).unwrap_or_default()
    }

    /// The size each eye is shown at, in pixels, where the room has said ([`Event::EyeSize`]): a
    /// picture drawn at another size is resampled for it.
    pub fn eye_size(&self) -> Option<(u32, u32)> {
        self.wire.eye_size
    }

    /// The head the window's next picture is drawn for: the pose its eye views were drawn
    /// from ([`App::pose`]), said before [`App::draw`]. By the time the picture is shown the
    /// head has moved on, and the room turns the picture by the difference, so that the world
    /// stays where it is; it also hands the pose's number back to whoever gave it. For a
    /// [`Layer::Projection`] window; `None` takes it back, and the picture is shown as though
    /// drawn for the head as it is.
    pub fn set_frame_pose(&mut self, window: WindowId, pose: Option<&HeadPose>) {
        self.wire.set_frame_pose(window, pose);
    }

    /// Turn a sky about the vertical, to bring a panorama's interesting part round to the front.
    pub fn set_yaw(&mut self, window: WindowId, radians: f32) {
        self.wire.set_yaw(window, radians);
    }

    /// Let the room fade this window out after the buddy has done nothing for `after`, and
    /// bring it back when they stir: a transport bar over a film. `None` turns it off.
    pub fn set_idle_fade(&mut self, window: WindowId, after: Option<Duration>) {
        self.wire.set_idle_fade(window, after);
    }

    pub fn set_anchor(&mut self, window: WindowId, anchor: Anchor) {
        self.wire.set_anchor(window, anchor);
    }

    /// The window draws the pointer itself while it is over it: for content with depth, where
    /// only the application knows how far away what is pointed at is.
    pub fn set_cursor_drawn(&mut self, window: WindowId, drawn: bool) {
        self.wire.set_cursor_drawn(window, drawn);
    }

    /// Whether this process is the room's assistant: started by the room with its key, which it
    /// said on connecting (`spatiand_assist_v1`).
    pub fn assisting(&self) -> bool {
        self.wire.assisting()
    }

    /// Ask the room something, as its assistant: one JSON object, `{"do": ...}`. The answer, as
    /// JSON, is sent on `reply` when it comes, from the one thread that waits for all of the room's
    /// answers (`answers`); an error is `{"error": "..."}`. The question goes when the application
    /// next waits or draws. A room that leaves questions unanswered holds no thread for them, and
    /// of those it has not answered the oldest are let go past 64 (`answers::WAITING_MOST`), told so.
    pub fn room_ask(&mut self, json: &str, reply: std::sync::mpsc::Sender<String>) {
        // Longer than a message holds, it goes by a pipe (`spatiand_assist_v1.ask_long`).
        let Some((read, question)) = self.wire.assist_ask(json) else {
            let why = if self.wire.assisting() { "that is too long to ask this room, which is an older one" } else { "this is not the room's assistant" };
            let _ = reply.send(serde_json::json!({ "error": why }).to_string());
            return;
        };
        let _ = self.queue.flush();
        self.answers.wait_for(read, reply, question);
    }

    /// A place in this window for another application's window, drawn in it at the rectangle
    /// given ([`App::set_embed_rect`]) and pointed at and typed into there -- a page of
    /// SpatiMesh's ([`App::show_page`]), or a program this application starts itself with
    /// [`App::embed_token`] in its environment as `SPATIAND_EMBED_TOKEN` (an application of this
    /// SDK so started opens its first window as the place's inside by itself). `None` in a room
    /// that cannot (`spatiand_xr_v1` before 13) and on a desktop. See `spatiand_xr_embed_v1`.
    pub fn embed(&mut self, window: WindowId) -> Option<EmbedId> {
        let embed = self.wire.embed(window)?;
        // The room says the place's name at once; waited for here, so that it can be used now.
        let _ = self.queue.roundtrip(&mut self.wire);
        Some(embed)
    }

    /// The place's name, to give the window that is to go inside it.
    pub fn embed_token(&self, embed: EmbedId) -> Option<String> {
        self.wire.embed_token(embed)
    }

    /// Where the place is, in the window's own coordinates (as its pointer events are). Takes
    /// effect with the window's next picture, or [`App::commit`]; no size hides what is inside
    /// and keeps it.
    pub fn set_embed_rect(&mut self, embed: EmbedId, x: i32, y: i32, width: i32, height: i32) {
        self.wire.set_embed_rect(embed, (x, y, width, height));
    }

    /// Show a page of SpatiMesh's inside the place: an address of the web, or `file:` for a file
    /// (written as an address is: `url::Url::from_file_path` or the like), in the profile named
    /// or SpatiMesh's own choice. No tabs, no address bar: the page and SpatiMesh's own viewers
    /// (a PDF's). [`Event::EmbedAttached`] says when it is there.
    pub fn show_page(&mut self, embed: EmbedId, url: &str, profile: Option<&str>) -> Result<(), String> {
        let token = self.wire.embed_token(embed).ok_or("That place has no name yet.")?;
        let mut asked = serde_json::json!({ "do": "open_embedded", "token": token, "url": url });
        if let Some(profile) = profile {
            asked["profile"] = profile.into();
        }
        let answer = self.ask_system(&asked.to_string(), std::time::Duration::from_secs(5))?;
        let answer: serde_json::Value = serde_json::from_str(&answer).map_err(|_| "The room's answer could not be read.".to_string())?;
        match answer.get("error").and_then(|e| e.as_str()) {
            Some(why) => Err(why.to_string()),
            None => Ok(()),
        }
    }

    /// A notice on the room's card, from `app` (the application's name as the buddy knows it):
    /// what it wants heard while it has no window to say it in. Nothing where the room cannot
    /// (`spatiand_xr_v1` before 13); the answer is not waited for long.
    pub fn notify(&mut self, app: &str, summary: &str, body: &str) -> Result<(), String> {
        let asked = serde_json::json!({ "do": "notify", "app": app, "summary": summary, "body": body });
        self.ask_system(&asked.to_string(), std::time::Duration::from_secs(2)).map(|_| ())
    }

    /// Say something to the window inside the place (it hears [`Event::HostMessage`]).
    pub fn embed_send(&mut self, embed: EmbedId, message: &str) {
        self.wire.embed_send(embed, message);
    }

    /// Give the keyboard to the window inside the place, as a press in it would.
    pub fn embed_focus(&mut self, embed: EmbedId) {
        self.wire.embed_focus(embed);
    }

    /// Take the place away: the window inside is asked to close.
    pub fn close_embed(&mut self, embed: EmbedId) {
        self.wire.close_embed(embed);
    }

    /// The window a place is in.
    pub fn embed_window(&self, embed: EmbedId) -> Option<WindowId> {
        self.wire.embed_window(embed)
    }

    /// Say something to the window this one is the inside of (it hears [`Event::EmbedMessage`]).
    /// Nothing, when this window is not inside a place.
    pub fn post_to_host(&mut self, window: WindowId, message: &str) {
        self.wire.post_to_host(window, message);
    }

    /// Open a link in SpatiMesh (`spatiand_xr_v1.ask_system`, `open_link`) -- an address of the
    /// web, or `file:///...` for a page kept as a file: in the profile
    /// named (`browser::Profile::id`), or with none in the one SpatiMesh would open itself. The
    /// room starts SpatiMesh or hands the link to the one running, the same on every platform.
    pub fn open_link(&mut self, url: &str, profile: Option<&str>) -> Result<(), String> {
        let mut asked = serde_json::json!({ "do": "open_link", "url": url });
        if let Some(profile) = profile {
            asked["profile"] = profile.into();
        }
        let answer = self.ask_system(&asked.to_string(), std::time::Duration::from_secs(5))?;
        let answer: serde_json::Value = serde_json::from_str(&answer).map_err(|_| "The room's answer could not be read.".to_string())?;
        match answer.get("error").and_then(|e| e.as_str()) {
            Some(why) => Err(why.to_string()),
            None => Ok(()),
        }
    }

    /// Have the room start one of Spatiand's own applications -- `spatireel`, `spatiloupe`,
    /// `spatiquill` -- with what it is to open (`ask_system`'s `open_own`): the room's, as one
    /// from the launcher is, and not this program's child, whose sound and whose end it had.
    pub fn open_own(&mut self, program: &str, args: &[&str]) -> Result<(), String> {
        let asked = serde_json::json!({ "do": "open_own", "app": program, "args": args });
        let answer = self.ask_system(&asked.to_string(), std::time::Duration::from_secs(5))?;
        let answer: serde_json::Value = serde_json::from_str(&answer).map_err(|_| "The room's answer could not be read.".to_string())?;
        match answer.get("error").and_then(|e| e.as_str()) {
            Some(why) => Err(why.to_string()),
            None => Ok(()),
        }
    }

    /// Ask the room what only it can ask of the system it runs on (`spatiand_xr_v1.ask_system`:
    /// on Android, which applications open a kind of file, and opening one with it). One JSON
    /// object, `{"do": ...}`; the answer is JSON, `{"error": "..."}` where the room cannot or
    /// will not, waited for as long as `wait` at most.
    pub fn ask_system(&mut self, json: &str, wait: std::time::Duration) -> Result<String, String> {
        // Too long for a request (a link of four thousand bytes): said, rather than sent and the
        // room lost by it.
        if json.len() > wire::STRING_MOST {
            return Err("That is too long to ask the room.".into());
        }
        let read = self.wire.ask_system(json).ok_or("This room cannot be asked that.")?;
        let _ = self.queue.flush();
        use std::os::fd::AsRawFd;
        let deadline = std::time::Instant::now() + wait;
        let mut answer = Vec::new();
        let mut buffer = [0u8; 16384];
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Err("The room did not answer in time.".into());
            }
            let mut poll = libc::pollfd { fd: read.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut poll, 1, left.as_millis().min(i32::MAX as u128) as i32) } <= 0 {
                continue;
            }
            match unsafe { libc::read(read.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) } {
                0 => break,
                n if n > 0 => answer.extend_from_slice(&buffer[..n as usize]),
                _ if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {}
                _ => return Err(std::io::Error::last_os_error().to_string()),
            }
        }
        String::from_utf8(answer).map_err(|e| e.to_string())
    }

    /// The room's microphone, as its assistant: 16 kHz mono 16-bit samples to read, until this is
    /// dropped or asked for again.
    pub fn room_listen(&mut self) -> Option<std::fs::File> {
        let read = self.wire.assist_listen()?;
        let _ = self.queue.flush();
        Some(std::fs::File::from(read))
    }

    /// What a window shows, in answer to [`Event::Describe`]. Nothing happens if it was not
    /// asked, or has been answered already.
    pub fn describe(&mut self, window: WindowId, description: &Description) {
        if let Some(fd) = self.wire.describing.remove(&window) {
            let mut file = std::fs::File::from(fd);
            if let Err(e) = std::io::Write::write_all(&mut file, description.to_json().as_bytes()) {
                log::debug!("the room stopped waiting for a description: {e}");
            }
        }
    }

    /// The way the room handed over with [`Event::Page`]: a stream socket to speak Chromium's
    /// DevTools protocol over, each message ended by a zero byte, and whether the room said the
    /// access is the wide one. Dropped, it is closed, which the room takes for no page.
    pub fn take_page(&mut self, window: WindowId) -> Option<(std::os::unix::net::UnixStream, bool)> {
        self.wire.paging.remove(&window).map(|(fd, wide)| (std::os::unix::net::UnixStream::from(fd), wide))
    }

    /// Pinching over the window zooms what it shows, told as [`Event::Pinch`], rather than
    /// the window: for a picture or a page. From the next picture on.
    pub fn set_pinch_taken(&mut self, window: WindowId, taken: bool) {
        self.wire.set_pinch_taken(window, taken);
    }

    /// What the window shows moves both ways under the hand -- a picture swiped to the next, a
    /// map panned -- so a thumb on a pad scrolls it both ways at once, sideways as readily as
    /// up and down, rather than one way at a time with a lean towards up and down as a page
    /// is. Which way a gesture goes, if either, is then the window's to decide. From the next
    /// picture on; ignored by a room older than this.
    /// Say the window is playing something -- a film, music -- or no longer is. While it is, a
    /// keyboard's media keys are its ([`Event::MediaKey`]) whatever window is typed into; when
    /// nothing says so, the room's play key starts SpatiReel. From the next picture on;
    /// ignored by a room older than this.
    pub fn set_media_keys(&mut self, window: WindowId, playing: bool) {
        self.wire.set_media_keys(window, playing);
    }

    pub fn set_scroll_free(&mut self, window: WindowId, free: bool) {
        self.wire.set_scroll_free(window, free);
    }

    /// Where the window's pictures are clear (alpha zero), the room shows through: for a
    /// picture shown whole on nothing. Windows are otherwise opaque. From the next picture on.
    /// Name the sound that belongs to this window, for a process with more than one window
    /// each of whose sound is its own (a browser's pages): whatever hands sound to the room
    /// under this name (`spatiand_media::SoundGroup::keyed`) is placed at this window. A window
    /// that is not given one has its application's: [`App::sound_name`].
    pub fn set_sound_key(&mut self, window: WindowId, key: &str) {
        self.wire.set_sound_key(window, key);
    }

    /// What this process's sound is handed to the room as, unless a window says otherwise.
    pub fn sound_name(&self) -> &str {
        &self.app_id
    }

    pub fn set_see_through(&mut self, window: WindowId, clear: bool) {
        self.wire.set_see_through(window, clear);
    }

    /// Ask for an [`Event::Frame`] when the compositor next wants this window drawn. Asked
    /// before drawing, it paces an animation to the display.
    pub fn ask_frame(&mut self, window: WindowId) {
        self.wire.ask_frame(window);
    }

    /// Put into effect what has been said about a window without drawing it again -- now: sent at
    /// once, not with the next round of events, so that a program started just after (the window
    /// for a place, [`App::embed`]) finds it done.
    pub fn commit(&mut self, window: WindowId) {
        self.wire.commit(window);
        let _ = self.queue.flush();
    }

    /// Send what has been said to the room and not yet sent, without waiting for anything: before
    /// work that takes a while with no [`App::wait`] in it -- a window closed, to be gone while
    /// the application finishes what it has to.
    pub fn flush(&mut self) {
        let _ = self.queue.flush();
    }

    /// The application's GL context, made the first time it is wanted.
    pub fn gl(&mut self) -> Result<&Gl, String> {
        if self.gl.is_none() {
            self.gl = Some(Gl::new()?);
        }
        Ok(self.gl.as_ref().unwrap())
    }

    /// Draw a window. `paint` is given GL, with the place to draw already bound and the
    /// viewport set, and the picture's size. **Row 0 is the top**: use a projection with y
    /// downwards, as [`ui::Painter`] does.
    ///
    /// Does nothing, and says so with `false`, before the window is [`Event::Ready`]; and while
    /// it is away ([`Event::Away`]), paints nothing (`paint` is not called) and sends no picture,
    /// saying so with `false` too -- but what was said of the window takes effect, with a commit
    /// of its own, and so a frame callback asked for comes: it comes only after a commit, and a
    /// loop that turns on [`Event::Frame`] turns on.
    pub fn draw(&mut self, window: WindowId, paint: impl FnOnce(&Gl, (u32, u32))) -> Result<bool, String> {
        if !self.wire.is_ready(window) {
            return Ok(false);
        }
        if self.wire.is_away(window) {
            self.wire.commit(window);
            return Ok(false);
        }
        self.gl()?;
        let gl = self.gl.as_ref().unwrap();
        let Some((size, target)) = self.windows.get_mut(&window) else { return Ok(false) };
        if target.as_ref().is_some_and(|t| t.size() != *size) {
            target.take().unwrap().destroy(gl, &mut self.wire, window);
        }
        if target.is_none() {
            *target = Some(gl::Target::new(gl, *size)?);
        }
        let target = target.as_mut().unwrap();
        target.begin(gl, &mut self.wire, window)?;
        paint(gl, *size);
        target.present(gl, &mut self.wire, window)?;
        Ok(true)
    }

    /// Show a picture drawn in ordinary memory: `fill` is given `size.0 * size.1 * 4` bytes,
    /// blue, green, red, alpha, colour already multiplied by alpha, top row first. While the
    /// window is away ([`Event::Away`]) nothing is filled or sent, and the window is committed
    /// as [`App::draw`] commits it.
    pub fn show_pixels(&mut self, window: WindowId, fill: impl FnOnce(&mut [u8])) -> Result<(), String> {
        if self.wire.is_away(window) {
            self.wire.commit(window);
            return Ok(());
        }
        let size = self.size(window);
        self.wire.show_pixels(window, size, fill)
    }

    /// Put text on the clipboard, which is the room's: every machine it can see pastes it.
    /// The same as [`clipboard::copy`].
    pub fn copy_text(&mut self, text: impl Into<String>) {
        clipboard::copy(text);
    }

    /// What is on the clipboard, if it is text. The same as [`clipboard::text`].
    pub fn clipboard_text(&self) -> Option<String> {
        clipboard::text()
    }

    /// Start dragging something out of `window`, in answer to the button pressed in it and
    /// still held: to another of this application's windows, another application's, anywhere
    /// in the room. It can be had in each of `forms` (a form's name, such as `text/uri-list`,
    /// and its bytes); `icon` -- width, height and pixels as [`App::show_pixels`] fills them --
    /// is what the room shows at the pointer while it goes. `can_move`: where it goes may move
    /// it rather than copy it. Whether the room took it; [`Event::DragEnded`] says how it ended.
    ///
    /// While it goes, the pointer's own events stop: where it is comes as
    /// [`Event::DragMoved`], over this application's windows as over any.
    pub fn start_drag(&mut self, window: WindowId, forms: Vec<(String, Vec<u8>)>, icon: Option<(u32, u32, Vec<u8>)>, can_move: bool) -> bool {
        let started = self.wire.start_drag(window, wire::DragData { forms }, icon, can_move);
        let _ = self.queue.flush();
        started
    }

    /// Whether a drag this application started is going on.
    pub fn dragging(&self) -> bool {
        self.wire.dragging()
    }

    /// What the window something is dragged over would do with it at the point it is at: take
    /// it in `form` (`None`: not here), moving it rather than copying it. Said again as it
    /// moves over the window, as what is under it changes.
    pub fn accept_drag(&mut self, form: Option<&str>, moving: bool) {
        self.wire.accept_drag(form, moving);
        let _ = self.queue.flush();
    }

    /// What is dragged over a window, or was let go of over it, in `form`: waited for, up to a
    /// few seconds, from the application it comes from.
    pub fn drop_data(&mut self, form: &str) -> Option<Vec<u8>> {
        match self.wire.drop_data(form) {
            wire::DropRead::Here(bytes) => Some(bytes),
            wire::DropRead::Nothing => None,
            wire::DropRead::Pipe(file) => {
                use std::io::Read;
                use std::os::fd::AsRawFd;
                if self.queue.flush().is_err() {
                    return None;
                }
                let mut bytes = Vec::new();
                let mut file = file;
                let until = Instant::now() + Duration::from_secs(3);
                let mut chunk = [0u8; 65536];
                loop {
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return None;
                    }
                    let mut fd = libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
                    if unsafe { libc::poll(&mut fd, 1, left.as_millis() as i32) } <= 0 {
                        return None;
                    }
                    match file.read(&mut chunk) {
                        Ok(0) => return Some(bytes),
                        Ok(n) if bytes.len() < 64 << 20 => bytes.extend_from_slice(&chunk[..n]),
                        Ok(_) => return Some(bytes),
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => return None,
                    }
                }
            }
        }
    }

    /// The window has done what it does with what was let go of over it (or will do nothing).
    pub fn finish_drop(&mut self) {
        self.wire.finish_drop();
        let _ = self.queue.flush();
    }

    /// Wake [`App::wait`] when `fd` has something to read -- a child process's output, a
    /// socket -- as well as for the room. What is read, and when, is the application's.
    pub fn watch(&mut self, fd: i32) {
        if !self.watched.contains(&fd) {
            self.watched.push(fd);
        }
    }

    pub fn unwatch(&mut self, fd: i32) {
        if fd != self.woken.fd() {
            self.watched.retain(|&w| w != fd);
        }
    }

    /// Something any thread may wake [`App::wait`] with: a worker that has sent its answer on a
    /// channel wakes the loop with it, which then looks at the channel. With it, a loop needs no
    /// timeout to see what its threads have done -- it sleeps until there is something.
    pub fn waker(&self) -> Waker {
        self.waker.clone()
    }

    /// Wait for something to happen, for at most `timeout` (`None`: until something does), and
    /// say what did. Sends whatever the application has said since the last call, so nothing
    /// reaches the room until this is called.
    ///
    /// What wakes it: the room; a file given to [`App::watch`]; a [`Waker`]'s wake (which returns
    /// with no events, for the loop to look at its channels); a change of the look or of the AI
    /// settings; a held key's next repeat. Nothing else: with none of those, an application
    /// sleeps however long it is left.
    pub fn wait(&mut self, timeout: Option<Duration>) -> Result<Vec<Event>, String> {
        if let Some(text) = clipboard::take_wanted() {
            self.wire.copy(text);
        }
        // The look's and the AI settings' files watched from the first wait, and looked at once
        // then, for what changed while the application started.
        if self.settings.is_none() {
            self.settings = Some(wake::Watched::new(look::files(), self.waker.clone()));
            self.look_checked = Instant::now() - look::EVERY;
        }
        let watching = self.settings.as_ref().is_some_and(|s| s.watching());
        let now = Instant::now();
        let deadline = timeout.map(|t| now + t);
        // A held key repeats on this side of the wire, so its next repeat is a reason to wake.
        let mut wake = match (deadline, self.wire.next_repeat()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        // Only where the files cannot be watched: the look is looked at each second, as before.
        if !watching {
            let look_due = self.look_checked + look::EVERY;
            wake = Some(wake.map_or(look_due, |at| at.min(look_due)));
        }
        wire::pump(&mut self.wire, &mut self.queue, wake.map(|at| at.saturating_duration_since(now)), &self.watched)?;
        self.woken.drain();
        self.wire.repeat(Instant::now());
        let events = std::mem::take(&mut self.wire.events);
        let mut events = sizes_asked_anew(events, |window| self.wire.shape_of(window).or_else(|| self.windows.get(&window).map(|w| w.0)));
        let changed = self.settings.as_ref().is_some_and(|s| s.changed());
        // Watched, the look is read when its files change, and at the first wait; it was read
        // again besides each second that the loop happened to be awake -- by SpatiReel's film,
        // thirty times in thirty seconds, with nothing changed. Not watched: each second, as before.
        let due = self.look_checked.elapsed() >= look::EVERY && (!watching || self.look_first);
        self.look_first = false;
        if changed || due {
            self.look_checked = Instant::now();
            let dark = look::platform_dark();
            if ui::theme::set_dark(dark) {
                events.push(Event::Look { dark });
            }
            if self.ai.changed() {
                events.push(Event::AiSettings);
            }
        }
        Ok(events)
    }
}

/// `events` without the resizes to the size a window already is: the room says a window's size
/// with whatever else it says of it -- the keyboard gone to another window, the window put away
/// -- and a `Resized` of its own size had it drawn again for nothing. `size` is the size a window
/// is in the room, its shape where it has one ([`App::set_shape`]); each resize kept is the size
/// it is from then, for the next.
fn sizes_asked_anew(events: Vec<Event>, size: impl Fn(WindowId) -> Option<(u32, u32)>) -> Vec<Event> {
    let mut is: HashMap<WindowId, Option<(u32, u32)>> = HashMap::new();
    events
        .into_iter()
        .filter(|event| {
            let Event::Resized { window, width, height } = *event else { return true };
            let now = is.entry(window).or_insert_with(|| size(window));
            if *now == Some((width, height)) {
                return false;
            }
            *now = Some((width, height));
            true
        })
        .collect()
}

#[cfg(test)]
mod resize_tests {
    use super::{sizes_asked_anew, Event, WindowId};

    #[test]
    fn a_resize_to_the_size_a_window_is_is_none() {
        let (a, b) = (WindowId(1), WindowId(2));
        let size = |w: WindowId| Some(if w == a { (800, 500) } else { (1920, 1080) });
        let resized = |window, width, height| Event::Resized { window, width, height };
        // Its own size, said with its focus or its being put away: nothing.
        assert!(sizes_asked_anew(vec![resized(a, 800, 500)], size).is_empty());
        // Another window's size is that window's.
        assert_eq!(sizes_asked_anew(vec![resized(b, 800, 500)], size), [resized(b, 800, 500)]);
        // Resized and back in one round: both, the second being a size it is no longer.
        assert_eq!(
            sizes_asked_anew(vec![resized(a, 1000, 600), resized(a, 1000, 600), Event::Away { window: a, away: false }, resized(a, 800, 500)], size),
            [resized(a, 1000, 600), Event::Away { window: a, away: false }, resized(a, 800, 500)]
        );
        // A window not known here is passed on as it comes.
        assert_eq!(sizes_asked_anew(vec![resized(a, 800, 500)], |_| None), [resized(a, 800, 500)]);
    }
}

/// Whether the platform is set to dark: a Mac's Appearance; on Linux, the desktop's colour
/// scheme where there is one (KDE's, as on the Deck's desktop); dark where there is none, as in
/// the Deck's game mode and on the Beam Pro, which is the room's own look.
mod look {
    use std::path::PathBuf;

    /// How often the look is looked at where its files cannot be watched (`wake::Watched`).
    pub const EVERY: std::time::Duration = std::time::Duration::from_secs(1);

    /// The files the look and the AI settings are read from, whose change is told to the
    /// application: Spatiand's prefs.toml, the platform's own (KDE's kdeglobals; a Mac's global
    /// preferences, which System Settings' Appearance is kept in), and the AI settings' file.
    pub fn files() -> Vec<PathBuf> {
        let mut files = vec![crate::config::shared().join(spatiand_ai::FILE)];
        if let Some(config) = config_home() {
            files.push(config.join("spatiand/prefs.toml"));
        }
        files.extend(platform::file());
        files
    }

    fn config_home() -> Option<PathBuf> {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    }

    /// `SPATIAND_LOOK=light` or `dark` holds it so, whatever the platform says; then the
    /// buddy's choice in Spatiand's settings (`look` in its prefs.toml); then the platform.
    pub fn platform_dark() -> bool {
        let chosen = std::env::var("SPATIAND_LOOK").ok().or_else(chosen_look);
        match chosen.as_deref() {
            Some("light") => false,
            Some("dark") => true,
            _ => platform::dark(),
        }
    }

    /// `look = "..."` in Spatiand's prefs.toml (`crates/spatiand/src/prefs.rs`).
    fn chosen_look() -> Option<String> {
        let config = config_home()?;
        let text = std::fs::read_to_string(config.join("spatiand/prefs.toml")).ok()?;
        text.lines().find_map(|l| {
            let (key, value) = l.split_once('=')?;
            (key.trim() == "look").then(|| value.trim().trim_matches('"').to_string())
        })
    }

    #[cfg(target_os = "macos")]
    mod platform {
        use std::ffi::{c_char, c_void, CStr};

        #[link(name = "CoreFoundation", kind = "framework")]
        extern "C" {
            static kCFPreferencesAnyApplication: *const c_void;
            fn CFStringCreateWithCString(alloc: *const c_void, s: *const c_char, encoding: u32) -> *const c_void;
            fn CFPreferencesAppSynchronize(app: *const c_void) -> u8;
            fn CFPreferencesCopyAppValue(key: *const c_void, app: *const c_void) -> *const c_void;
            fn CFStringGetCString(s: *const c_void, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
            fn CFGetTypeID(cf: *const c_void) -> usize;
            fn CFStringGetTypeID() -> usize;
            fn CFRelease(cf: *const c_void);
        }
        const UTF8: u32 = 0x0800_0100;

        /// Where cfprefsd keeps the global preferences, Appearance among them: rewritten when it
        /// changes, which is the event the look is read again on. CFPreferences is still what
        /// reads it (`dark`), as before.
        pub fn file() -> Option<std::path::PathBuf> {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Library/Preferences/.GlobalPreferences.plist"))
        }

        pub fn dark() -> bool {
            unsafe {
                let key = CFStringCreateWithCString(std::ptr::null(), c"AppleInterfaceStyle".as_ptr(), UTF8);
                if key.is_null() {
                    return true;
                }
                // Another process (System Settings) changes it: read again, not this one's copy.
                CFPreferencesAppSynchronize(kCFPreferencesAnyApplication);
                let value = CFPreferencesCopyAppValue(key, kCFPreferencesAnyApplication);
                CFRelease(key);
                // No value is light: a Mac says only "Dark".
                if value.is_null() {
                    return false;
                }
                let mut text = [0 as c_char; 16];
                let dark = CFGetTypeID(value) == CFStringGetTypeID()
                    && CFStringGetCString(value, text.as_mut_ptr(), text.len() as isize, UTF8) != 0
                    && CStr::from_ptr(text.as_ptr()).to_bytes().eq_ignore_ascii_case(b"dark");
                CFRelease(value);
                dark
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    mod platform {
        /// KDE's settings, its colour scheme among them (the Deck's desktop).
        pub fn file() -> Option<std::path::PathBuf> {
            super::config_home().map(|c| c.join("kdeglobals"))
        }

        pub fn dark() -> bool {
            let Some(text) = file().and_then(|f| std::fs::read_to_string(f).ok()) else { return true };
            // KDE's scheme by its name (BreezeDark, BreezeLight, ...): dark unless it says light.
            let scheme = text.lines().find_map(|l| l.trim().strip_prefix("ColorScheme=")).unwrap_or("");
            !scheme.to_ascii_lowercase().contains("light")
        }
    }
}

/// Ends this process when the one that started it is gone, as a child of a Spatiand that has quit
/// or been restarted would otherwise go on, orphaned, for as long as the Mac is up. The parent's
/// end is waited for as an event the system tells (see `parent.rs`), not looked for on a timer.
pub fn end_with_parent() {
    let parent = unsafe { libc::getppid() };
    if parent <= 1 {
        return;
    }
    parent::end_with(parent);
}
