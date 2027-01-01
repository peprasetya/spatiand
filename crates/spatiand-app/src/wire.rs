//! The wire: an application's end of the cut-down Wayland the compositor speaks.
//!
//! Grown from `crates/spatiand/src/remote/client.rs`, which is the same client with a host's
//! decoder behind it instead of an application. Nothing here is in the crate's interface: an
//! application sees windows and events, and which protocol carried them is this file's
//! business alone.

use std::collections::HashMap;
use std::os::fd::{AsFd, AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use wayland_client::globals::{registry_queue_init, GlobalList, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source,
    wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::cursor_shape::v1::client::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{zwp_linux_buffer_params_v1, zwp_linux_dmabuf_v1};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::decoration::zv1::client::{zxdg_decoration_manager_v1, zxdg_toplevel_decoration_v1};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

use spatiand_proto::client::{spatiand_assist_v1, spatiand_xr_embed_v1, spatiand_xr_pose_channel_v1, spatiand_xr_surface_v1, spatiand_xr_v1};

use crate::keys::Keyboard;
use crate::{Anchor, Button, Event, EyeLayout, Layer, Mode, WindowId};

/// A buffer of shared memory, and whether the compositor still has it.
struct ShmBuffer {
    buffer: wl_buffer::WlBuffer,
    map: memmap2::MmapMut,
    size: (u32, u32),
    /// Its name in its `wl_buffer`'s user data, which outlives its place in the list.
    key: u32,
    /// Attached and not yet released: not to be drawn into.
    busy: bool,
}

/// What a drag this application started carries: each form it can be had in, and its bytes.
pub(crate) struct DragData {
    pub(crate) forms: Vec<(String, Vec<u8>)>,
}

/// A drag this application started, while it goes on.
struct Dragging {
    source: wl_data_source::WlDataSource,
    data: std::sync::Arc<DragData>,
    /// The picture that goes with it, as the compositor draws it at the pointer.
    icon: Option<(wl_surface::WlSurface, wl_buffer::WlBuffer, memmap2::MmapMut)>,
    /// What the window it is over would do with it: move it rather than copy it.
    moving: bool,
}

/// Something dragged over one of this application's windows, from here or anywhere.
struct Over {
    offer: Option<wl_data_offer::WlDataOffer>,
    window: WindowId,
    serial: u32,
    x: f32,
    y: f32,
    /// Let go of: kept until the window has had what it wanted of it ([`Wire::finish_drop`]).
    dropped: bool,
}

/// What stands in for a picture that is not in shared memory: see `gl::mac`.
pub(crate) struct Placeholder {
    buffer: wl_buffer::WlBuffer,
    map: memmap2::MmapMut,
    size: (u32, u32),
}

pub(crate) struct Window {
    surface: wl_surface::WlSurface,
    xdg: xdg_surface::XdgSurface,
    toplevel: xdg_toplevel::XdgToplevel,
    decoration: Option<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1>,
    xr: Option<spatiand_xr_surface_v1::SpatiandXrSurfaceV1>,
    viewport: Option<wp_viewport::WpViewport>,
    /// The compositor has said its first word, before which nothing may be attached.
    configured: bool,
    /// The size the compositor last asked for, waiting for the configure that settles it.
    asked: Option<(i32, i32)>,
    /// The room has put the window away (xdg-shell's toplevel state `suspended`), as of the
    /// configure that said so: nothing it draws is seen ([`Wire::is_away`]).
    away: bool,
    /// What the toplevel's last configure said of it, until its `xdg_surface.configure` settles it.
    told_away: bool,
    /// The size the window is in the room where that is not its picture's ([`Wire::set_shape`]).
    shape: Option<(u32, u32)>,
    shm: Vec<ShmBuffer>,
    placeholder: Option<Placeholder>,
    /// Buffers made from a GPU's pictures and still the compositor's: by key.
    #[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
    foreign: HashMap<u32, wl_buffer::WlBuffer>,
    next_key: u32,
    /// A frame callback is outstanding, so another need not be asked for.
    frame_asked: bool,
    /// The title the compositor was last told, so that it is told only another.
    title: String,
}

pub(crate) struct Wire {
    handle: QueueHandle<Wire>,
    compositor: wl_compositor::WlCompositor,
    shell: xdg_wm_base::XdgWmBase,
    shm: wl_shm::WlShm,
    #[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
    dmabuf: Option<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1>,
    /// The compositor has said it takes Android hardware buffers as dmabufs: RGBA with
    /// Spatiand's own modifier, which only the room on Android offers (`gl::android`).
    #[cfg(target_os = "android")]
    hardware_buffers: bool,
    xr: Option<spatiand_xr_v1::SpatiandXrV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    /// On somebody's desktop, not the room, where a window has its frame and pointer from the
    /// desktop: the room draws neither protocol's business itself.
    decorations: Option<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1>,
    cursor_shapes: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    cursor_shape: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    pub(crate) mode: Mode,
    windows: HashMap<WindowId, Window>,
    ids: HashMap<wl_surface::WlSurface, WindowId>,
    next_window: u32,
    pub(crate) events: Vec<Event>,
    pub(crate) keyboard: Keyboard,
    /// The seat's pointer and keyboard, while it has them.
    seat_pointer: Option<wl_pointer::WlPointer>,
    seat_keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer_on: Option<WindowId>,
    keyboard_on: Option<WindowId>,
    /// Buffers of a GPU's pictures the compositor has finished with: (window, key).
    pub(crate) released: Vec<(WindowId, u32)>,
    /// The room's clipboard: see `crate::clipboard`.
    data_devices: Option<wl_data_device_manager::WlDataDeviceManager>,
    data_device: Option<wl_data_device::WlDataDevice>,
    /// What each offer on the way says it can be, by the forms it lists before it is chosen.
    offers: HashMap<wl_data_offer::WlDataOffer, Vec<String>>,
    /// The offer that is the clipboard now, to be let go of when the next comes.
    selection: Option<wl_data_offer::WlDataOffer>,
    /// What this application put on the clipboard, while it is there.
    source: Option<wl_data_source::WlDataSource>,
    /// The newest input event's serial: a copy is made "in answer to" one.
    serial: u32,
    /// The last press of a button's serial: a drag is started in answer to it, while it is held.
    press_serial: u32,
    dragging: Option<Dragging>,
    over: Option<Over>,
    /// Where each window's account of itself is to be written, while the room waits for it
    /// (`describe`, see [`crate::App::describe`]).
    pub(crate) describing: HashMap<WindowId, std::os::fd::OwnedFd>,
    /// The room's ways to a window's page, handed over and not yet taken (`page`, since 15: see
    /// [`crate::App::take_page`]): the socket, and whether the access is the wide one.
    pub(crate) paging: HashMap<WindowId, (std::os::fd::OwnedFd, bool)>,
    /// The room's assistant protocol, for the one process given its key (`spatiand_assist_v1`).
    assist: Option<spatiand_assist_v1::SpatiandAssistV1>,
    /// The room's pose channel, once asked for (`spatiand_xr_pose_channel_v1`), ...
    poses: Option<spatiand_xr_pose_channel_v1::SpatiandXrPoseChannelV1>,
    /// ... its ring, mapped, once the room has handed it over ...
    pub(crate) pose_channel: Option<crate::pose::Channel>,
    /// ... what the room last said of it ...
    pub(crate) pose_state: crate::pose::Poses,
    /// ... and the size a viewer that is not on this machine wants each eye drawn at.
    pub(crate) eye_size: Option<(u32, u32)>,
    /// Places in this application's windows for other applications' windows
    /// (`spatiand_xr_embed_v1`, see [`crate::App::embed`]).
    embeds: HashMap<crate::EmbedId, Embed>,
    next_embed: u32,
    /// The place this application's first window is to be the inside of, from its environment
    /// (`SPATIAND_EMBED_TOKEN`): taken by that window, so a second is a window of its own.
    embed_token: Option<String>,
}

/// A place in one of this application's windows.
struct Embed {
    object: spatiand_xr_embed_v1::SpatiandXrEmbedV1,
    window: WindowId,
    /// Its name, once the room has said it.
    token: Option<String>,
}

/// Text's names, the best first.
const TEXT_FORMS: &[&str] = &["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];

/// The room's key for its assistant (`spatiand_assist_v1`), if it gave this process one: taken
/// out of the environment as it is read, so that nothing this process starts -- an application,
/// a shell -- inherits it and says it to the room as well. Read nowhere else.
fn take_assist_key() -> Option<String> {
    const NAME: &str = "SPATIAND_ASSIST_KEY";
    let key = std::env::var_os(NAME)?;
    std::env::remove_var(NAME);
    key.into_string().ok().filter(|key| !key.is_empty())
}

#[cfg(test)]
mod assist_key_tests {
    /// Read once, and gone from the environment: a program started after does not have it.
    #[test]
    fn the_assistants_key_is_not_inherited() {
        std::env::set_var("SPATIAND_ASSIST_KEY", "k3y");
        assert_eq!(super::take_assist_key().as_deref(), Some("k3y"));
        assert_eq!(std::env::var_os("SPATIAND_ASSIST_KEY"), None);
        let started = std::process::Command::new("env").output().unwrap();
        assert!(!String::from_utf8_lossy(&started.stdout).contains("SPATIAND_ASSIST_KEY"));
        assert_eq!(super::take_assist_key(), None, "and only once");
        std::env::set_var("SPATIAND_ASSIST_KEY", "");
        assert_eq!(super::take_assist_key(), None);
        assert_eq!(std::env::var_os("SPATIAND_ASSIST_KEY"), None, "an empty one goes too");
    }
}

/// The most bytes a string in a request may have. A Wayland message is 4096 bytes at most, the
/// room's server reading into a buffer of that size and this side writing from one: a request
/// with a longer string is not sent short, it ends the connection -- and with it the application
/// and every window of it (a program's window title of 5000 bytes closed every tab of
/// SpatiQuill). Under that by the rest of the longest request a string is in.
pub(crate) const STRING_MOST: usize = 4000;

/// The most bytes of a window's title, or an application's name, that are sent: more than any
/// bar shows.
const TITLE_MOST: usize = 1024;

/// `text`, or as much of its beginning as is `most` bytes, ending between two characters.
fn cut(text: &str, most: usize) -> &str {
    if text.len() <= most {
        return text;
    }
    let mut end = most;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `text` as a request may hold it: [`cut`], and without a zero byte, which no string sent to the
/// room can have in it -- writing one ends the program, and a film's or a file's title is not this
/// program's to choose.
fn sendable(text: &str, most: usize) -> std::borrow::Cow<'_, str> {
    if text.contains('\0') {
        cut(&text.replace('\0', ""), most).to_string().into()
    } else {
        cut(text, most).into()
    }
}

/// Whether a string that means nothing cut short (a message's JSON, a form's name) can be sent
/// at all; said in the log when it cannot, as `what`.
pub(crate) fn fits(what: &str, text: &str) -> bool {
    if text.len() > STRING_MOST {
        log::warn!("{what} of {} bytes is more than a request to the room can hold ({STRING_MOST}): not sent", text.len());
        return false;
    }
    if text.contains('\0') {
        log::warn!("{what} has a zero byte in it, which no request to the room can hold: not sent");
        return false;
    }
    true
}

#[cfg(test)]
mod string_tests {
    use super::*;

    /// A text longer than is read was no text at all where the cut fell inside a character.
    #[test]
    fn a_clipboard_too_long_gives_its_beginning_in_whole_characters() {
        let long = "\u{65e5}".repeat(100);
        assert_eq!(clipboard_text(long.as_bytes(), 300).as_deref(), Some(long.as_str()), "just as long as is read");
        assert_eq!(clipboard_text(long.as_bytes(), 299), Some("\u{65e5}".repeat(99)));
        assert_eq!(clipboard_text(long.as_bytes(), 297), Some("\u{65e5}".repeat(99)));
        // Past the 16 MB that were read before.
        let large = "\u{e9}".repeat(10 << 20);
        assert!(clipboard_text(large.as_bytes(), CLIPBOARD_MOST).is_some_and(|text| text == large));
        // What is no text is none still, short or long.
        assert_eq!(clipboard_text(&b"\xff\xd8\xff\xe0"[..], 300), None);
        assert_eq!(clipboard_text(&[&b"\xff"[..], long.as_bytes()].concat()[..], 100), None);
    }

    #[test]
    fn a_title_is_cut_between_characters() {
        assert_eq!(cut("vim", 1024), "vim");
        assert_eq!(cut(&"a".repeat(5000), TITLE_MOST).len(), 1024);
        // Three bytes each: 1024 is in the middle of the 342nd.
        let long = "\u{65e5}".repeat(2000);
        let short = cut(&long, TITLE_MOST);
        assert_eq!(short.len(), 1023);
        assert!(long.starts_with(short));
        assert_eq!(cut("\u{1f600}", 2), "");
    }

    #[test]
    fn a_zero_byte_is_never_sent() {
        assert_eq!(sendable("vim", TITLE_MOST), "vim");
        assert_eq!(sendable("a\0film\0", TITLE_MOST), "afilm");
        assert_eq!(sendable("\0", TITLE_MOST), "");
        // What is left out is not counted against what is kept.
        let long = format!("\0{}", "a".repeat(TITLE_MOST));
        assert_eq!(sendable(&long, TITLE_MOST).len(), TITLE_MOST);
        assert!(fits("a form", "text/plain") && !fits("a form", "text/\0plain"));
    }

    #[test]
    fn what_cannot_be_cut_is_sent_whole_or_not_at_all() {
        assert!(fits("a message", &"x".repeat(STRING_MOST)));
        assert!(!fits("a message", &"x".repeat(STRING_MOST + 1)));
        // The longest request a string is in, with all that is sent beside it, is a message
        // the room can read: its header, a serial, the string's length, the string and its end.
        assert!(8 + 4 + 4 + (STRING_MOST + 1).next_multiple_of(4) <= 4096);
    }

    /// The requests as they are written to the room: the one with the longest string let
    /// through is a message a room reads (4096 bytes at most; wayland-backend's server, which
    /// is smithay's, drops a client that sends more), and one with a program's 5000 is not --
    /// which this side writes all the same, so it is this side that must not. (Built with the
    /// whole workspace, as the CI's tests are, cargo gives wayland-backend the system's
    /// libwayland, which refuses to write it: "Argument list too long". Either way it is not
    /// a message the room reads.)
    #[test]
    fn the_longest_string_let_through_makes_a_message_the_room_reads() {
        use wayland_client::protocol::wl_registry;
        struct Nobody;
        impl Dispatch<wl_registry::WlRegistry, ()> for Nobody {
            fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
        impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for Nobody {
            fn event(_: &mut Self, _: &wl_data_device_manager::WlDataDeviceManager, _: wl_data_device_manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
        impl Dispatch<wl_data_source::WlDataSource, ()> for Nobody {
            fn event(_: &mut Self, _: &wl_data_source::WlDataSource, _: wl_data_source::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
        // The size of the largest message written for a request with a string of `bytes`
        // (`wl_data_source.offer`; `set_title` is the same on the wire).
        let largest = |bytes: usize| -> Option<usize> {
            let (ours, room) = UnixStream::pair().unwrap();
            let connection = Connection::from_socket(ours).unwrap();
            let queue = connection.new_event_queue::<Nobody>();
            let handle = queue.handle();
            let registry = connection.display().get_registry(&handle, ());
            let manager: wl_data_device_manager::WlDataDeviceManager = registry.bind(1, 1, &handle, ());
            let source = manager.create_data_source(&handle, ());
            source.offer("x".repeat(bytes));
            connection.flush().ok()?;
            // All that was written, which is there to read by now: the socket is a pair's.
            room.set_nonblocking(true).unwrap();
            let (mut written, mut buffer) = (Vec::new(), [0u8; 8192]);
            while let Ok(n @ 1..) = std::io::Read::read(&mut &room, &mut buffer) {
                written.extend_from_slice(&buffer[..n]);
            }
            // Each message: the object, then its size in the upper half of the next word.
            let (mut at, mut most) = (0, 0);
            while at + 8 <= written.len() {
                let size = (u32::from_ne_bytes(written[at + 4..at + 8].try_into().unwrap()) >> 16) as usize;
                most = most.max(size);
                at += size.max(8);
            }
            Some(most)
        };
        assert_eq!(largest(100), Some(8 + 4 + 104));
        assert!(largest(STRING_MOST).is_some_and(|size| size <= 4096));
        assert!(largest(5000).is_none_or(|size| size > 4096));
    }
}

/// The buffer's part in a `wl_buffer`'s user data.
#[derive(Clone, Copy)]
enum Held {
    Shm(u32),
    Placeholder,
    #[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
    Foreign(u32),
}

impl Wire {
    /// Connect to the compositor: over a socket it handed down at launch, or the one its
    /// environment names.
    pub(crate) fn connect() -> Result<(Wire, EventQueue<Wire>), String> {
        let connection = match std::env::var("SPATIAND_APP_FD").ok().and_then(|fd| fd.parse::<i32>().ok()) {
            // SAFETY: the compositor passed this descriptor to us and to nobody else.
            Some(fd) => Connection::from_socket(unsafe { UnixStream::from_raw_fd(fd) })
                .map_err(|e| format!("could not speak to Spatiand: {e}"))?,
            None => Connection::connect_to_env().map_err(|e| format!("Spatiand is not running here: {e}"))?,
        };
        Wire::over(connection)
    }

    /// The same, over a connection there is.
    fn over(connection: Connection) -> Result<(Wire, EventQueue<Wire>), String> {
        never_waits(&connection);
        let (globals, queue): (GlobalList, EventQueue<Wire>) =
            registry_queue_init(&connection).map_err(|e| format!("could not read Spatiand's globals: {e}"))?;
        let handle = queue.handle();
        let compositor = globals.bind(&handle, 4..=6, ()).map_err(|e| format!("no wl_compositor: {e}"))?;
        let shell = globals.bind(&handle, 1..=6, ()).map_err(|e| format!("no xdg_wm_base: {e}"))?;
        let shm = globals.bind(&handle, 1..=2, ()).map_err(|e| format!("no wl_shm: {e}"))?;
        let seat: wl_seat::WlSeat = globals.bind(&handle, 5..=9, ()).map_err(|e| format!("no seat: {e}"))?;
        // The clipboard, where there is one to join: a compositor without it only means no
        // copying and pasting.
        let data_devices: Option<wl_data_device_manager::WlDataDeviceManager> = globals.bind(&handle, 1..=3, ()).ok();
        let data_device = data_devices.as_ref().map(|m| m.get_data_device(&seat, &handle, ()));
        let dmabuf = globals.bind(&handle, 3..=3, ()).ok();
        // SPATIAND_XR_MOST, for tests only: a client as old as that version of the room's protocol
        // (tools/spatiloupe-pdf-e2e.py's SpatiMesh too old for places binds 12) -- or as new as
        // 15, where the room hands a window a way to its page (`page`): none of Spatiand's own
        // applications has a page to speak for, so none binds it; a test's stand-in for
        // SpatiMesh does (examples/page.rs).
        let most = std::env::var("SPATIAND_XR_MOST").ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(13).clamp(1, 15);
        let xr: Option<spatiand_xr_v1::SpatiandXrV1> = globals.bind(&handle, 1..=most, ()).ok();
        // Only a process the room gave its assistant's key to has any business here, and it says
        // the key at once: every question before that is refused.
        let assist: Option<spatiand_assist_v1::SpatiandAssistV1> = match take_assist_key() {
            Some(key) => {
                let bound: Option<spatiand_assist_v1::SpatiandAssistV1> = globals.bind(&handle, 1..=2, ()).ok();
                if let Some(a) = &bound {
                    a.hello(key);
                }
                bound
            }
            None => None,
        };
        let viewporter = globals.bind(&handle, 1..=1, ()).ok();
        let on_desktop = xr.is_none();
        let decorations = if on_desktop { globals.bind(&handle, 1..=1, ()).ok() } else { None };
        let cursor_shapes = if on_desktop { globals.bind(&handle, 1..=1, ()).ok() } else { None };
        // A compositor with the room's protocol and no word on the mode is an older Spatiand,
        // which has only ever had two eyes; one without the protocol is somebody's desktop.
        let mode = match &xr {
            Some(_) => Mode::Stereo,
            None => Mode::Flat,
        };
        let wire = Wire {
            handle,
            compositor,
            shell,
            shm,
            dmabuf,
            #[cfg(target_os = "android")]
            hardware_buffers: false,
            xr,
            viewporter,
            decorations,
            cursor_shapes,
            cursor_shape: None,
            mode,
            windows: HashMap::new(),
            ids: HashMap::new(),
            next_window: 1,
            events: Vec::new(),
            keyboard: Keyboard::default(),
            seat_pointer: None,
            seat_keyboard: None,
            pointer_on: None,
            keyboard_on: None,
            released: Vec::new(),
            data_devices,
            data_device,
            offers: HashMap::new(),
            selection: None,
            source: None,
            serial: 0,
            press_serial: 0,
            dragging: None,
            over: None,
            describing: HashMap::new(),
            paging: HashMap::new(),
            assist,
            poses: None,
            pose_channel: None,
            pose_state: crate::pose::Poses::NotAsked,
            eye_size: None,
            embeds: HashMap::new(),
            next_embed: 1,
            embed_token: std::env::var("SPATIAND_EMBED_TOKEN").ok().filter(|t| !t.is_empty()),
        };
        Ok((wire, queue))
    }

    /// Whether the compositor is Spatiand, and so whether a layer or an eye layout means anything.
    pub(crate) fn in_the_room(&self) -> bool {
        self.xr.is_some()
    }

    pub(crate) fn says_hands(&self) -> bool {
        self.xr.as_ref().is_some_and(|xr| xr.version() >= 7)
    }

    pub(crate) fn open(&mut self, app_id: &str, title: &str) -> WindowId {
        let id = WindowId(self.next_window);
        self.next_window += 1;
        let surface = self.compositor.create_surface(&self.handle, ());
        let xdg = self.shell.get_xdg_surface(&surface, &self.handle, id);
        let toplevel = xdg.get_toplevel(&self.handle, id);
        let title = sendable(title, TITLE_MOST).into_owned();
        toplevel.set_app_id(sendable(app_id, TITLE_MOST).into_owned());
        toplevel.set_title(title.clone());
        let decoration = self.decorations.as_ref().map(|decorations| {
            let decoration = decorations.get_toplevel_decoration(&toplevel, &self.handle, ());
            decoration.set_mode(zxdg_toplevel_decoration_v1::Mode::ServerSide);
            decoration
        });
        // The inside of another window's place, when this application was started to be one:
        // said before the first commit, so that it is never a window of the room's of its own,
        // and its first size is the place's.
        let embedded = match (self.xr.as_ref().filter(|xr| xr.version() >= 13), self.embed_token.take()) {
            (Some(xr), Some(token)) => {
                let object = xr.get_xr_surface(&surface, &self.handle, id);
                object.set_embedded(token);
                Some(object)
            }
            _ => None,
        };
        // With nothing attached: this is what asks for the first configure.
        surface.commit();
        self.ids.insert(surface.clone(), id);
        self.windows.insert(
            id,
            Window {
                surface,
                xdg,
                toplevel,
                decoration,
                xr: embedded,
                viewport: None,
                configured: false,
                asked: None,
                away: false,
                told_away: false,
                shape: None,
                shm: Vec::new(),
                placeholder: None,
                foreign: HashMap::new(),
                next_key: 0,
                frame_asked: false,
                title,
            },
        );
        // A room that can ask a window what it shows (`describe`, since 9) can only ask one
        // that has said something through the protocol: made now, rather than when the
        // application first needs it, for an application that never otherwise would.
        if self.xr.as_ref().is_some_and(|xr| xr.version() >= 9) {
            self.xr_of(id);
        }
        id
    }

    pub(crate) fn close(&mut self, id: WindowId) {
        let Some(window) = self.windows.remove(&id) else { return };
        self.ids.remove(&window.surface);
        if self.pointer_on == Some(id) {
            self.pointer_on = None;
        }
        if self.keyboard_on == Some(id) {
            self.keyboard_on = None;
            self.keyboard.let_go();
        }
        if let Some(xr) = window.xr {
            xr.destroy();
        }
        if let Some(viewport) = window.viewport {
            viewport.destroy();
        }
        if let Some(decoration) = &window.decoration {
            decoration.destroy();
        }
        window.toplevel.destroy();
        window.xdg.destroy();
        window.surface.destroy();
        // Said in so many words: dropping a proxy does not destroy what it stands for, and a
        // compositor left holding a closed window's buffers holds their memory with them.
        for held in window.shm {
            held.buffer.destroy();
        }
        if let Some(placeholder) = window.placeholder {
            placeholder.buffer.destroy();
        }
        for (_, buffer) in window.foreign {
            buffer.destroy();
        }
    }

    pub(crate) fn is_ready(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|w| w.configured)
    }

    /// Whether the room has put the window away: see [`crate::Event::Away`].
    pub(crate) fn is_away(&self, id: WindowId) -> bool {
        self.windows.get(&id).is_some_and(|w| w.away)
    }

    /// The size the window is in the room where it is not its picture's ([`Wire::set_shape`]).
    pub(crate) fn shape_of(&self, id: WindowId) -> Option<(u32, u32)> {
        self.windows.get(&id).and_then(|w| w.shape)
    }

    pub(crate) fn set_title(&mut self, id: WindowId, title: &str) {
        // Cut to what a request can hold and a bar could show, and said only when it has
        // changed: an application may set it with every picture it draws.
        let title = sendable(title, TITLE_MOST);
        if let Some(window) = self.windows.get_mut(&id).filter(|w| w.title != title) {
            window.title = title.to_string();
            window.toplevel.set_title(title.to_string());
        }
    }

    fn xr_of(&mut self, id: WindowId) -> Option<&spatiand_xr_surface_v1::SpatiandXrSurfaceV1> {
        let xr = self.xr.as_ref()?;
        let window = self.windows.get_mut(&id)?;
        Some(window.xr.get_or_insert_with(|| xr.get_xr_surface(&window.surface, &self.handle, id)))
    }

    /// Everything said through `spatiand_xr_v1` takes effect with the window's next picture,
    /// like everything else about a surface.
    pub(crate) fn set_eyes(&mut self, id: WindowId, eyes: EyeLayout, swapped: bool) {
        use spatiand_xr_surface_v1::EyeLayout as Wire;
        if let Some(xr) = self.xr_of(id) {
            xr.set_eye_layout(match eyes {
                EyeLayout::Mono => Wire::Mono,
                EyeLayout::SideBySide => Wire::SideBySide,
                EyeLayout::TopBottom => Wire::TopBottom,
            });
            xr.set_eye_swapped(swapped as u32);
        }
    }

    pub(crate) fn set_layer(&mut self, id: WindowId, layer: Layer) {
        if let Some(xr) = self.xr_of(id) {
            xr.set_layer(layer_to_wire(layer));
        }
    }

    pub(crate) fn set_yaw(&mut self, id: WindowId, radians: f32) {
        if let Some(xr) = self.xr_of(id) {
            xr.set_yaw_offset((radians * 1e6).round() as i32);
        }
    }

    pub(crate) fn set_idle_fade(&mut self, id: WindowId, after: Option<Duration>) {
        if let Some(xr) = self.xr_of(id) {
            if xr.version() < 2 {
                return;
            }
            xr.set_idle_fade(after.is_some() as u32);
            if let (Some(after), true) = (after, xr.version() >= 3) {
                xr.set_idle_after(after.as_millis().min(u32::MAX as u128) as u32);
            }
        }
    }

    pub(crate) fn set_anchor(&mut self, id: WindowId, anchor: Anchor) {
        use spatiand_xr_surface_v1::ResizeAnchor as Wire;
        if let Some(xr) = self.xr_of(id) {
            if xr.version() >= 3 {
                xr.set_resize_anchor(match anchor {
                    Anchor::Centre => Wire::Centre,
                    Anchor::Top => Wire::Top,
                    Anchor::Bottom => Wire::Bottom,
                });
            }
        }
    }

    pub(crate) fn set_pinch_taken(&mut self, id: WindowId, taken: bool) {
        if let Some(xr) = self.xr_of(id) {
            if xr.version() >= 6 {
                xr.set_pinch_taken(taken as u32);
            }
        }
    }

    pub(crate) fn set_scroll_free(&mut self, id: WindowId, free: bool) {
        if let Some(xr) = self.xr_of(id) {
            if xr.version() >= 10 {
                xr.set_scroll_free(free as u32);
            }
        }
    }

    pub(crate) fn set_media_keys(&mut self, id: WindowId, playing: bool) {
        if let Some(xr) = self.xr_of(id) {
            // Not to a room older than this request: it would end the connection.
            if xr.version() >= 12 {
                xr.set_media_keys(playing as u32);
            }
        }
    }

    pub(crate) fn set_see_through(&mut self, id: WindowId, clear: bool) {
        if let Some(xr) = self.xr_of(id) {
            if xr.version() >= 6 {
                xr.set_see_through(clear as u32);
            }
        }
    }

    pub(crate) fn set_sound_key(&mut self, id: WindowId, key: &str) {
        if let Some(xr) = self.xr_of(id) {
            // Not to a room older than this request: it would end the connection.
            if xr.version() >= 8 && fits("a sound key", key) {
                xr.set_sound_key(key.to_string());
            }
        }
    }

    pub(crate) fn set_cursor_drawn(&mut self, id: WindowId, drawn: bool) {
        if let Some(xr) = self.xr_of(id) {
            if xr.version() >= 4 {
                xr.set_cursor_drawn(drawn as u32);
            }
        }
    }

    /// Ask the room for its pose channel, once. Its answer is an event: the ring, or that
    /// there are no poses to give. Somebody's desktop has no room to ask, and is answered for.
    pub(crate) fn ask_poses(&mut self) {
        if self.poses.is_some() || self.pose_state != crate::pose::Poses::NotAsked {
            return;
        }
        match &self.xr {
            Some(xr) => {
                self.poses = Some(xr.get_pose_channel(&self.handle, ()));
                self.pose_state = crate::pose::Poses::Waiting;
            }
            None => {
                self.pose_state = crate::pose::Poses::Unavailable("this is not Spatiand's room".into());
                self.events.push(Event::Poses { available: false });
            }
        }
    }

    /// Stop receiving poses: the room is told, and the ring unmapped.
    pub(crate) fn stop_poses(&mut self) {
        if let Some(poses) = self.poses.take() {
            poses.destroy();
        }
        self.pose_channel = None;
        self.pose_state = crate::pose::Poses::NotAsked;
        self.eye_size = None;
    }

    /// The head the window's next picture is drawn for (`set_frame_pose`, since 5): its
    /// orientation in millionths, and the number its slot carried. None is said as nothing at
    /// all -- no number, and a quaternion of nothing -- which a room shows as drawn for the
    /// head as it is.
    pub(crate) fn set_frame_pose(&mut self, id: WindowId, pose: Option<&crate::pose::HeadPose>) {
        if let Some(xr) = self.xr_of(id) {
            if xr.version() < 5 {
                return;
            }
            match pose {
                Some(pose) => {
                    let [x, y, z, w] = pose.orientation.map(|c| (c * 1e6).round() as i32);
                    xr.set_frame_pose(pose.token, x, y, z, w);
                }
                None => xr.set_frame_pose(0, 0, 0, 0, 0),
            }
        }
    }

    /// The size the window is, where that is not its picture's: a film whose two eyes are
    /// side by side in a picture twice as wide as either. `None` is the picture's own size.
    pub(crate) fn set_shape(&mut self, id: WindowId, shape: Option<(u32, u32)>) {
        let Some(viewporter) = self.viewporter.as_ref() else { return };
        let Some(window) = self.windows.get_mut(&id) else { return };
        match shape {
            Some((width, height)) => {
                let viewport = window.viewport.get_or_insert_with(|| viewporter.get_viewport(&window.surface, &self.handle, ()));
                viewport.set_destination(width.max(1) as i32, height.max(1) as i32);
                window.shape = Some((width.max(1), height.max(1)));
            }
            None => {
                if let Some(viewport) = window.viewport.take() {
                    viewport.destroy();
                }
                window.shape = None;
            }
        }
    }

    /// Ask to be told when the compositor would like the window's next picture.
    /// A place in a window for another application's window: the room says its token at once
    /// (dispatched with the next events).
    pub(crate) fn embed(&mut self, window: WindowId) -> Option<crate::EmbedId> {
        if self.xr.as_ref().is_none_or(|xr| xr.version() < 13) {
            return None;
        }
        let embed = crate::EmbedId(self.next_embed);
        self.next_embed += 1;
        let handle = self.handle.clone();
        let object = self.xr_of(window)?.get_embed(&handle, embed);
        self.embeds.insert(embed, Embed { object, window, token: None });
        Some(embed)
    }

    pub(crate) fn embed_token(&self, embed: crate::EmbedId) -> Option<String> {
        self.embeds.get(&embed)?.token.clone()
    }

    pub(crate) fn embed_window(&self, embed: crate::EmbedId) -> Option<WindowId> {
        self.embeds.get(&embed).map(|e| e.window)
    }

    /// Takes effect with the window's next commit.
    pub(crate) fn set_embed_rect(&mut self, embed: crate::EmbedId, rect: (i32, i32, i32, i32)) {
        if let Some(e) = self.embeds.get(&embed) {
            e.object.set_rect(rect.0, rect.1, rect.2, rect.3);
        }
    }

    pub(crate) fn embed_send(&mut self, embed: crate::EmbedId, message: &str) {
        if let Some(e) = self.embeds.get(&embed).filter(|_| fits("a message to an embedded window", message)) {
            e.object.send(message.to_string());
        }
    }

    pub(crate) fn embed_focus(&mut self, embed: crate::EmbedId) {
        if let Some(e) = self.embeds.get(&embed) {
            e.object.focus();
        }
    }

    pub(crate) fn close_embed(&mut self, embed: crate::EmbedId) {
        if let Some(e) = self.embeds.remove(&embed) {
            e.object.destroy();
        }
    }

    /// Say something to the window this one is the inside of.
    pub(crate) fn post_to_host(&mut self, window: WindowId, message: &str) {
        if self.xr.as_ref().is_none_or(|xr| xr.version() < 13) {
            return;
        }
        if !fits("a message to the window around this one", message) {
            return;
        }
        if let Some(xr) = self.xr_of(window) {
            xr.post_to_host(message.to_string());
        }
    }

    pub(crate) fn ask_frame(&mut self, id: WindowId) {
        let Some(window) = self.windows.get_mut(&id) else { return };
        if !std::mem::replace(&mut window.frame_asked, true) {
            window.surface.frame(&self.handle, id);
        }
    }

    /// Commit what has been said about a window without giving it a new picture.
    pub(crate) fn commit(&mut self, id: WindowId) {
        if let Some(window) = self.windows.get(&id) {
            if window.configured {
                window.surface.commit();
            }
        }
    }

    /// Show a picture from ordinary memory: `fill` is given the buffer to draw into, four bytes
    /// a pixel in the order blue, green, red, alpha, colour already multiplied by alpha, top
    /// row first.
    pub(crate) fn show_pixels(&mut self, id: WindowId, size: (u32, u32), fill: impl FnOnce(&mut [u8])) -> Result<(), String> {
        let handle = self.handle.clone();
        let shm = self.shm.clone();
        let Some(window) = self.windows.get_mut(&id) else { return Ok(()) };
        if !window.configured {
            return Ok(());
        }
        // Buffers of a size the window no longer is are of no use to it again.
        window.shm.retain(|held| {
            let keep = held.size == size || held.busy;
            if !keep {
                held.buffer.destroy();
            }
            keep
        });
        let free = window.shm.iter().position(|held| !held.busy && held.size == size);
        let index = match free {
            Some(index) => index,
            None => {
                let key = window.next_key;
                window.next_key = window.next_key.wrapping_add(1);
                let bytes = (size.0 * size.1 * 4) as usize;
                let file = memory(bytes)?;
                let map = unsafe { memmap2::MmapMut::map_mut(&file) }.map_err(|e| format!("could not map a buffer: {e}"))?;
                let pool = shm.create_pool(file.as_fd(), bytes as i32, &handle, ());
                let buffer = pool.create_buffer(
                    0,
                    size.0 as i32,
                    size.1 as i32,
                    size.0 as i32 * 4,
                    wl_shm::Format::Argb8888,
                    &handle,
                    (id, Held::Shm(key)),
                );
                pool.destroy();
                window.shm.push(ShmBuffer { buffer, map, size, key, busy: false });
                window.shm.len() - 1
            }
        };
        let held = &mut window.shm[index];
        fill(&mut held.map);
        held.busy = true;
        window.surface.attach(Some(&held.buffer), 0, 0);
        window.surface.damage_buffer(0, 0, size.0 as i32, size.1 as i32);
        window.surface.commit();
        Ok(())
    }

    /// Show a picture that lives somewhere the compositor can reach by name: the window is
    /// given a buffer of the picture's size whose first bytes are that name (`head`), and the
    /// compositor draws what the name finds. The buffer is made once for a size and its head
    /// rewritten for each picture after -- shared memory, so the compositor reads the new name
    /// without being sent anything but the commit.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn show_named(&mut self, id: WindowId, size: (u32, u32), head: &[u8]) -> Result<(), String> {
        let handle = self.handle.clone();
        let shm = self.shm.clone();
        let Some(window) = self.windows.get_mut(&id) else { return Ok(()) };
        if !window.configured {
            return Ok(());
        }
        if window.placeholder.as_ref().is_some_and(|p| p.size != size) {
            if let Some(old) = window.placeholder.take() {
                old.buffer.destroy();
            }
        }
        let fresh = window.placeholder.is_none();
        if fresh {
            let bytes = (size.0 * size.1 * 4) as usize;
            let file = memory(bytes)?;
            // Only the head is ever touched, so only the head is mapped.
            let map = unsafe { memmap2::MmapOptions::new().len(4096.min(bytes)).map_mut(&file) }
                .map_err(|e| format!("could not map a placeholder: {e}"))?;
            let pool = shm.create_pool(file.as_fd(), bytes as i32, &handle, ());
            let buffer = pool.create_buffer(
                0,
                size.0 as i32,
                size.1 as i32,
                size.0 as i32 * 4,
                wl_shm::Format::Xrgb8888,
                &handle,
                (id, Held::Placeholder),
            );
            pool.destroy();
            window.placeholder = Some(Placeholder { buffer, map, size });
        }
        let placeholder = window.placeholder.as_mut().unwrap();
        placeholder.map[..head.len()].copy_from_slice(head);
        if fresh {
            window.surface.attach(Some(&placeholder.buffer), 0, 0);
            window.surface.damage_buffer(0, 0, size.0 as i32, size.1 as i32);
        }
        // With no damage otherwise, so the compositor never reads the placeholder's memory as
        // a picture again: only its head, which it looks at every frame.
        window.surface.commit();
        Ok(())
    }

    /// Whether the compositor takes a GPU's pictures as dmabufs, in this format and tiling.
    #[cfg(target_os = "linux")]
    pub(crate) fn takes_dmabufs(&self) -> bool {
        self.dmabuf.is_some()
    }

    /// Whether the compositor takes Android hardware buffers, sent as dmabufs are: it has
    /// offered RGBA with Spatiand's own modifier, as the room on Android does when its EGL can
    /// make a picture of one (`android/eglshim`).
    #[cfg(target_os = "android")]
    pub(crate) fn takes_hardware_buffers(&self) -> bool {
        self.dmabuf.is_some() && self.hardware_buffers
    }

    /// Show a GPU's picture without copying it. `key` comes back in [`Wire::released`] when
    /// the compositor has finished with it, before which it may not be drawn into again.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn show_dmabuf(
        &mut self,
        id: WindowId,
        key: u32,
        size: (u32, u32),
        fourcc: u32,
        modifier: u64,
        planes: &[(std::os::fd::BorrowedFd<'_>, u32, u32)],
    ) -> Result<(), String> {
        let handle = self.handle.clone();
        let Some(dmabuf) = self.dmabuf.clone() else { return Err("the compositor takes no dmabufs".into()) };
        let Some(window) = self.windows.get_mut(&id) else { return Ok(()) };
        if !window.configured {
            return Ok(());
        }
        let buffer = match window.foreign.get(&key) {
            Some(buffer) => buffer.clone(),
            None => {
                let params = dmabuf.create_params(&handle, ());
                for (plane, (fd, offset, stride)) in planes.iter().enumerate() {
                    params.add(*fd, plane as u32, *offset, *stride, (modifier >> 32) as u32, modifier as u32);
                }
                let buffer = params.create_immed(
                    size.0 as i32,
                    size.1 as i32,
                    fourcc,
                    zwp_linux_buffer_params_v1::Flags::empty(),
                    &handle,
                    (id, Held::Foreign(key)),
                );
                params.destroy();
                window.foreign.insert(key, buffer.clone());
                buffer
            }
        };
        window.surface.attach(Some(&buffer), 0, 0);
        window.surface.damage_buffer(0, 0, size.0 as i32, size.1 as i32);
        window.surface.commit();
        Ok(())
    }

    /// Forget a GPU picture's buffer: its picture is being thrown away.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) fn forget_dmabuf(&mut self, id: WindowId, key: u32) {
        if let Some(buffer) = self.windows.get_mut(&id).and_then(|w| w.foreign.remove(&key)) {
            buffer.destroy();
        }
    }

    /// Put text on the clipboard: this application serves it while it is there.
    pub(crate) fn copy(&mut self, text: String) {
        let (Some(manager), Some(device)) = (self.data_devices.as_ref(), self.data_device.as_ref()) else {
            log::warn!("the compositor has no clipboard: nothing copied");
            return;
        };
        log::info!("copied {} characters to the clipboard", text.chars().count());
        let source = manager.create_data_source(&self.handle, std::sync::Arc::new(text));
        for form in TEXT_FORMS {
            source.offer(form.to_string());
        }
        device.set_selection(Some(&source), self.serial);
        if let Some(old) = self.source.replace(source) {
            old.destroy();
        }
    }

    /// Start dragging something out of `window`, while the button pressed in it is held: it can
    /// be had in each of `forms`; `icon` (width, height, and pixels as [`Wire::show_pixels`]
    /// takes them) is drawn at the pointer, by the compositor, wherever it goes in the room.
    /// Whether the compositor took it.
    pub(crate) fn start_drag(&mut self, window: WindowId, data: DragData, icon: Option<(u32, u32, Vec<u8>)>, can_move: bool) -> bool {
        let (Some(manager), Some(device)) = (self.data_devices.as_ref(), self.data_device.as_ref()) else { return false };
        let Some(origin) = self.windows.get(&window).map(|w| w.surface.clone()) else { return false };
        if let Some(old) = self.dragging.take() {
            old.source.destroy();
        }
        let data = std::sync::Arc::new(data);
        let source = manager.create_data_source(&self.handle, data.clone());
        for (form, _) in data.forms.iter().filter(|(form, _)| fits("a dragged form's name", form)) {
            source.offer(form.clone());
        }
        if source.version() >= 3 {
            let mut actions = wl_data_device_manager::DndAction::Copy;
            if can_move {
                actions |= wl_data_device_manager::DndAction::Move;
            }
            source.set_actions(actions);
        }
        let icon = icon.and_then(|(width, height, pixels)| {
            let bytes = (width * height * 4) as usize;
            if width == 0 || height == 0 || pixels.len() < bytes {
                return None;
            }
            let file = memory(bytes).ok()?;
            let mut map = unsafe { memmap2::MmapMut::map_mut(&file) }.ok()?;
            map.copy_from_slice(&pixels[..bytes]);
            let pool = self.shm.create_pool(file.as_fd(), bytes as i32, &self.handle, ());
            let buffer = pool.create_buffer(0, width as i32, height as i32, width as i32 * 4, wl_shm::Format::Argb8888, &self.handle, (window, Held::Placeholder));
            pool.destroy();
            Some((self.compositor.create_surface(&self.handle, ()), buffer, map, (width, height)))
        });
        log::info!("dragging, in {} forms, from the press {}", data.forms.len(), self.press_serial);
        device.start_drag(Some(&source), &origin, icon.as_ref().map(|i| &i.0), self.press_serial);
        // Its picture is the icon's once it has the role, which starting the drag gives it.
        let icon = icon.map(|(surface, buffer, map, (width, height))| {
            surface.attach(Some(&buffer), 0, 0);
            surface.damage_buffer(0, 0, width as i32, height as i32);
            surface.commit();
            (surface, buffer, map)
        });
        self.dragging = Some(Dragging { source, data, icon, moving: false });
        true
    }

    pub(crate) fn dragging(&self) -> bool {
        self.dragging.is_some()
    }

    /// What the window under a drag would do with it: take it in `form` (none: not at all),
    /// moving it rather than copying it.
    pub(crate) fn accept_drag(&mut self, form: Option<&str>, moving: bool) {
        let Some(over) = self.over.as_ref() else { return };
        let Some(offer) = over.offer.as_ref() else { return };
        // A form whose name is too long to say back is not taken.
        let form = form.filter(|form| fits("a dragged form's name", form));
        offer.accept(over.serial, form.map(str::to_string));
        if offer.version() >= 3 {
            use wl_data_device_manager::DndAction;
            match form {
                Some(_) => offer.set_actions(DndAction::Copy | DndAction::Move, if moving { DndAction::Move } else { DndAction::Copy }),
                None => offer.set_actions(DndAction::empty(), DndAction::empty()),
            }
        }
    }

    /// What is dragged over (or was let go of over) a window, in `form`: this application's
    /// own, at once; another's, to be read from what it writes.
    pub(crate) fn drop_data(&mut self, form: &str) -> DropRead {
        if let Some(dragging) = &self.dragging {
            if let Some((_, bytes)) = dragging.data.forms.iter().find(|(f, _)| f == form) {
                return DropRead::Here(bytes.clone());
            }
        }
        let Some(offer) = self.over.as_ref().and_then(|o| o.offer.as_ref()) else { return DropRead::Nothing };
        if !fits("a dragged form's name", form) {
            return DropRead::Nothing;
        }
        let Some((read, write)) = pipe() else { return DropRead::Nothing };
        offer.receive(form.to_string(), write.as_fd());
        drop(write);
        DropRead::Pipe(read.into())
    }

    /// The window has had what it wanted of what was let go of over it.
    pub(crate) fn finish_drop(&mut self) {
        let Some(over) = self.over.take() else { return };
        if let Some(offer) = over.offer {
            if over.dropped && offer.version() >= 3 {
                offer.finish();
            }
            self.offers.remove(&offer);
            offer.destroy();
        }
    }

    /// When a held key is next to repeat, if one is held.
    pub(crate) fn next_repeat(&self) -> Option<Instant> {
        self.keyboard.next_repeat()
    }

    /// Make the key events for the repeats that have come due.
    pub(crate) fn repeat(&mut self, now: Instant) {
        if let Some(window) = self.keyboard_on {
            self.keyboard.repeat(now, window, &mut self.events);
        }
    }
}

fn layer_to_wire(layer: Layer) -> spatiand_xr_surface_v1::Layer {
    use spatiand_xr_surface_v1::Layer as Wire;
    match layer {
        Layer::Window => Wire::Window,
        Layer::HeadLocked => Wire::HeadLocked,
        Layer::Projection => Wire::Projection,
        Layer::Sky180 => Wire::Equirect180,
        Layer::Sky360 => Wire::Equirect360,
    }
}

fn layer_from_wire(layer: WEnum<spatiand_xr_surface_v1::Layer>) -> Layer {
    use spatiand_xr_surface_v1::Layer as Wire;
    match layer {
        WEnum::Value(Wire::HeadLocked) => Layer::HeadLocked,
        WEnum::Value(Wire::Projection) => Layer::Projection,
        WEnum::Value(Wire::Equirect180) => Layer::Sky180,
        WEnum::Value(Wire::Equirect360) => Layer::Sky360,
        _ => Layer::Window,
    }
}

/// Memory with a descriptor, to share with the compositor.
fn memory(bytes: usize) -> Result<std::fs::File, String> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let file = {
        let fd = unsafe { libc::memfd_create(c"spatiand-app".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(format!("could not make a buffer: {}", std::io::Error::last_os_error()));
        }
        unsafe { std::fs::File::from_raw_fd(fd) }
    };
    // A Mac has no anonymous memory with a descriptor, and does have a temporary directory.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let file = {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("spatiand-app-{}-{n}", std::process::id()));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .map_err(|e| format!("could not make a buffer: {e}"))?;
        let _ = std::fs::remove_file(&path);
        file
    };
    file.set_len(bytes as u64).map_err(|e| format!("could not size a buffer: {e}"))?;
    Ok(file)
}

/// Send what is pending: `Ok(true)` when all of it went, `Ok(false)` when the room is slow to read
/// and its socket is full -- what was not sent stays queued and goes at the next flush. Only any
/// other failure is the room lost. A full socket was taken for that, and every application quit
/// the moment the room fell behind reading it (a SpatiShelf killed in a test, 2026-12-04).
pub(crate) fn flush<T>(queue: &EventQueue<T>) -> Result<bool, wayland_client::backend::WaylandError> {
    match queue.flush() {
        Ok(()) => Ok(true),
        Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(false),
        Err(e) => Err(e),
    }
}

/// **The socket to the room never waits.** wayland-rs sends with `MSG_DONTWAIT`, which macOS does
/// not honour on a Unix socket: there a send into a full socket blocked, and an application whose
/// room fell behind reading it stood still instead of going on (seen on littleotter, 2026-12-09:
/// `a_room_slow_to_read_is_not_a_room_lost` hung in `send`). Made non-blocking itself, a full
/// socket is `WouldBlock` everywhere, which [`flush`] and [`pump`] already answer. Reads are made
/// only after `poll` says there is something, so they are not changed by it.
pub(crate) fn never_waits(connection: &Connection) {
    let fd = connection.as_fd().as_raw_fd();
    // SAFETY: the connection's own descriptor, only its flags changed.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
}

/// Send what is pending, and wait up to `timeout` for the compositor to say something -- or,
/// with what is pending not all sent, for its socket to take more.
/// What `poll` is given for `timeout`: whole milliseconds, rounded up, and -1 for none. Rounded down,
/// a deadline less than a millisecond away was a wait of none, and a loop waiting for it --
/// SpatiReel's next picture -- went round without sleeping until it came.
fn poll_wait(timeout: Option<Duration>) -> i32 {
    timeout.map_or(-1, |t| t.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32)
}

#[cfg(test)]
mod poll_wait_tests {
    use super::poll_wait;
    use std::time::Duration;

    #[test]
    fn a_wait_is_whole_milliseconds_rounded_up() {
        assert_eq!(poll_wait(None), -1);
        assert_eq!(poll_wait(Some(Duration::ZERO)), 0, "none is none: it returns at once");
        assert_eq!(poll_wait(Some(Duration::from_micros(300))), 1, "under a millisecond is one, not none");
        assert_eq!(poll_wait(Some(Duration::from_millis(1))), 1);
        assert_eq!(poll_wait(Some(Duration::from_micros(33_100))), 34);
        assert_eq!(poll_wait(Some(Duration::from_secs(1 << 40))), i32::MAX);
    }
}

pub(crate) fn pump(wire: &mut Wire, queue: &mut EventQueue<Wire>, timeout: Option<Duration>, watched: &[i32]) -> Result<(), String> {
    let lost = |e: &dyn std::fmt::Display| format!("lost Spatiand: {e}");
    queue.dispatch_pending(wire).map_err(|e| lost(&e))?;
    let sent = flush(queue).map_err(|e| lost(&e))?;
    if !wire.events.is_empty() {
        return Ok(());
    }
    let Some(guard) = queue.prepare_read() else {
        queue.dispatch_pending(wire).map_err(|e| lost(&e))?;
        return Ok(());
    };
    // The application's own files too -- a child's output -- so that it is woken for them.
    let mut fds = vec![libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN | if sent { 0 } else { libc::POLLOUT }, revents: 0 }];
    fds.extend(watched.iter().map(|&fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }));
    let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, poll_wait(timeout)) };
    // A compositor that has gone leaves the socket hung up. Whatever a read of it then says, the
    // application is not wanted any more: it must end, not turn round the loop at a full core.
    if ready > 0 && fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 && fds[0].revents & libc::POLLIN == 0 {
        return Err(lost(&"the connection is closed"));
    }
    if ready > 0 && fds[0].revents != 0 {
        match guard.read() {
            Ok(_) => {}
            Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(lost(&e)),
        }
    }
    queue.dispatch_pending(wire).map_err(|e| lost(&e))?;
    Ok(())
}

// --- events ---

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Wire {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<spatiand_assist_v1::SpatiandAssistV1, ()> for Wire {
    fn event(state: &mut Self, _: &spatiand_assist_v1::SpatiandAssistV1, event: spatiand_assist_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            spatiand_assist_v1::Event::Happened { json } => state.events.push(Event::Room { json }),
            // Read here and now, to its end, so that it keeps its place among the short ones:
            // the room writes it from a thread of its own and closes it.
            spatiand_assist_v1::Event::HappenedLong { fd } => {
                let mut json = String::new();
                match std::io::Read::read_to_string(&mut std::fs::File::from(fd), &mut json) {
                    Ok(_) => state.events.push(Event::Room { json }),
                    Err(e) => log::warn!("what the room said at length could not be read: {e}"),
                }
            }
            _ => {}
        }
    }
}

impl Wire {
    /// Whether this process is the room's assistant.
    pub(crate) fn assisting(&self) -> bool {
        self.assist.is_some()
    }

    /// Ask the room: the answer is read from the returned end.
    /// Ask the room, as its assistant: the end its answer is read from, and -- for a question too
    /// long for a message (`ask_long`) -- the end the question is to be written into, with its
    /// bytes, as the room reads it (`crate::answers`). None where it cannot be asked.
    pub(crate) fn assist_ask(&mut self, json: &str) -> Option<(std::os::fd::OwnedFd, Option<(std::os::fd::OwnedFd, Vec<u8>)>)> {
        let assist = self.assist.as_ref()?;
        let (read, write) = pipe()?;
        if json.len() <= STRING_MOST {
            assist.ask(json.to_string(), std::os::fd::AsFd::as_fd(&write));
            return Some((read, None));
        }
        // Too long for a message: written into a pipe for the room (`ask_long`). A room from
        // before that cannot be asked it.
        if assist.version() < 2 {
            fits("a question to the room", json);
            return None;
        }
        let (question, ours) = pipe()?;
        assist.ask_long(std::os::fd::AsFd::as_fd(&question), std::os::fd::AsFd::as_fd(&write));
        Some((read, Some((ours, json.as_bytes().to_vec()))))
    }

    /// Ask the room what only it can ask the system (`spatiand_xr_v1.ask_system`): the answer
    /// is read from the returned end. None from a room too old to be asked.
    pub(crate) fn ask_system(&mut self, json: &str) -> Option<std::os::fd::OwnedFd> {
        let xr = self.xr.as_ref().filter(|xr| xr.version() >= 11 && fits("a question to the room", json))?;
        let (read, write) = pipe()?;
        xr.ask_system(json.to_string(), std::os::fd::AsFd::as_fd(&write));
        Some(read)
    }

    /// The room's microphone, read from the returned end.
    pub(crate) fn assist_listen(&mut self) -> Option<std::os::fd::OwnedFd> {
        let assist = self.assist.as_ref()?;
        let (read, write) = pipe()?;
        assist.listen(std::os::fd::AsFd::as_fd(&write));
        Some(read)
    }
}

/// A pipe's two ends, closed on exec: as they are made, where the system can (Linux, Android), so
/// that a program another thread starts at that moment has neither. An end a program did hold is
/// an answer, or a clipboard's text, that never ends for as long as that program runs.
pub(crate) fn pipe() -> Option<(std::os::fd::OwnedFd, std::os::fd::OwnedFd)> {
    let (read, write) = std::io::pipe().ok()?;
    Some((read.into(), write.into()))
}

/// The most of a clipboard's text that is read: what goes between two machines at the most
/// (`spatiand-stream`'s `clipboard::LARGEST`).
const CLIPBOARD_MOST: usize = 32 << 20;

/// A clipboard's text as `from` gives it. Of one longer than `most` bytes, its beginning, to its
/// last whole character (half of one at the cut made the whole of it no text, and nothing was
/// pasted). `None` for what is no text.
fn clipboard_text(from: impl std::io::Read, most: usize) -> Option<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let _ = from.take(most as u64 + 1).read_to_end(&mut bytes);
    if bytes.len() > most {
        log::warn!("the clipboard's text is longer than {most} bytes: only its beginning can be pasted");
        bytes.truncate(most);
        if let Err(e) = std::str::from_utf8(&bytes) {
            if e.error_len().is_none() {
                bytes.truncate(e.valid_up_to());
            }
        }
    }
    String::from_utf8(bytes).ok()
}

impl Dispatch<spatiand_xr_v1::SpatiandXrV1, ()> for Wire {
    fn event(state: &mut Self, _: &spatiand_xr_v1::SpatiandXrV1, event: spatiand_xr_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let spatiand_xr_v1::Event::Hands = event {
            state.events.push(Event::Hands);
            return;
        }
        if let spatiand_xr_v1::Event::DisplayMode { mode } = event {
            let mode = match mode {
                WEnum::Value(spatiand_xr_v1::DisplayMode::Flat) => Mode::Flat,
                _ => Mode::Stereo,
            };
            if std::mem::replace(&mut state.mode, mode) != mode {
                state.events.push(Event::Mode(mode));
            }
        }
    }
}

impl Dispatch<spatiand_xr_pose_channel_v1::SpatiandXrPoseChannelV1, ()> for Wire {
    fn event(
        state: &mut Self,
        channel: &spatiand_xr_pose_channel_v1::SpatiandXrPoseChannelV1,
        event: spatiand_xr_pose_channel_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // A word about a channel that has been stopped since it was sent.
        if state.poses.as_ref() != Some(channel) {
            return;
        }
        match event {
            // "Sent once", and after `unavailable` if glasses appear; one sent again is taken
            // as the ring to read from now on, and the one before unmapped.
            spatiand_xr_pose_channel_v1::Event::Channel { fd, size } => match crate::pose::Channel::map(fd, size) {
                Ok(mapped) => {
                    state.pose_channel = Some(mapped);
                    state.pose_state = crate::pose::Poses::Here;
                    state.events.push(Event::Poses { available: true });
                }
                Err(e) => {
                    log::warn!("{e}");
                    state.pose_channel = None;
                    state.pose_state = crate::pose::Poses::Unavailable(e);
                    state.events.push(Event::Poses { available: false });
                }
            },
            spatiand_xr_pose_channel_v1::Event::Unavailable { reason } => {
                // The object stays: the ring may come yet. One already mapped is no longer
                // the room's word on the head.
                state.pose_channel = None;
                state.pose_state = crate::pose::Poses::Unavailable(reason);
                state.events.push(Event::Poses { available: false });
            }
            spatiand_xr_pose_channel_v1::Event::RenderSize { width, height } => {
                if width > 0 && height > 0 && state.eye_size.replace((width, height)) != Some((width, height)) {
                    state.events.push(Event::EyeSize { width, height });
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<spatiand_xr_surface_v1::SpatiandXrSurfaceV1, WindowId> for Wire {
    fn event(
        state: &mut Self,
        _: &spatiand_xr_surface_v1::SpatiandXrSurfaceV1,
        event: spatiand_xr_surface_v1::Event,
        id: &WindowId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            spatiand_xr_surface_v1::Event::LayerRefused { layer, reason } => {
                log::warn!("window {} was refused a layer: {reason}", id.0);
                state.events.push(Event::LayerRefused { window: *id, layer: layer_from_wire(layer) });
            }
            spatiand_xr_surface_v1::Event::LayerLost { layer } => {
                state.events.push(Event::LayerLost { window: *id, layer: layer_from_wire(layer) });
            }
            spatiand_xr_surface_v1::Event::Pinch { scale } => {
                state.events.push(Event::Pinch { window: *id, scale: (scale as f32 / 1e6).clamp(0.2, 5.0) });
            }
            spatiand_xr_surface_v1::Event::MediaKey { key, pressed } => {
                if let Some(key) = crate::MediaKey::from_wire(key.into()) {
                    state.events.push(Event::MediaKey { window: *id, key, pressed: pressed != 0 });
                }
            }
            spatiand_xr_surface_v1::Event::Describe { fd } => {
                // A second asking replaces the first: the room has stopped waiting for it.
                state.describing.insert(*id, fd);
                state.events.push(Event::Describe { window: *id });
            }
            spatiand_xr_surface_v1::Event::HostMessage { message } => {
                state.events.push(Event::HostMessage { window: *id, message });
            }
            spatiand_xr_surface_v1::Event::Page { fd, access } => {
                // A second replaces the first, which is closed by that.
                let wide = matches!(access, wayland_client::WEnum::Value(spatiand_xr_surface_v1::PageAccess::Wide));
                state.paging.insert(*id, (fd, wide));
                state.events.push(Event::Page { window: *id });
            }
            _ => {}
        }
    }
}

impl Dispatch<spatiand_xr_embed_v1::SpatiandXrEmbedV1, crate::EmbedId> for Wire {
    fn event(
        state: &mut Self,
        _: &spatiand_xr_embed_v1::SpatiandXrEmbedV1,
        event: spatiand_xr_embed_v1::Event,
        embed: &crate::EmbedId,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(window) = state.embeds.get(embed).map(|e| e.window) else {
            return;
        };
        match event {
            spatiand_xr_embed_v1::Event::Token { token } => {
                if let Some(e) = state.embeds.get_mut(embed) {
                    e.token = Some(token);
                }
            }
            spatiand_xr_embed_v1::Event::Attached => state.events.push(Event::EmbedAttached { window, embed: *embed }),
            spatiand_xr_embed_v1::Event::Detached => state.events.push(Event::EmbedDetached { window, embed: *embed }),
            spatiand_xr_embed_v1::Event::Message { message } => {
                state.events.push(Event::EmbedMessage { window, embed: *embed, message })
            }
            spatiand_xr_embed_v1::Event::Refused { reason } => {
                state.events.push(Event::EmbedRefused { window, embed: *embed, reason })
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Wire {
    fn event(_: &mut Self, shell: &xdg_wm_base::XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        // Answering is what proves an application is alive.
        if let xdg_wm_base::Event::Ping { serial } = event {
            shell.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, WindowId> for Wire {
    fn event(state: &mut Self, surface: &xdg_surface::XdgSurface, event: xdg_surface::Event, id: &WindowId, _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            let Some(window) = state.windows.get_mut(id) else { return };
            let asked = window.asked.take().map(|(w, h)| (w as u32, h as u32));
            let first = !std::mem::replace(&mut window.configured, true);
            let was_away = std::mem::replace(&mut window.away, window.told_away);
            state.events.extend(configured(*id, first, asked, was_away, window.away));
        }
    }
}

/// What a configure, settled by its `xdg_surface.configure`, says to the application: the first
/// is the window's [`Event::Ready`], with the room's opening suggestion for a window it knows
/// nothing about yet (passed on as that, for an application with no better idea); a later one's
/// size is a size asked for ([`Event::Resized`], left out by [`crate::App::wait`] where it is the
/// size the window is); and the window put away or brought back ([`Event::Away`]), after the size
/// it is to be drawn at. A window put away before its first configure is ready, and away.
fn configured(id: WindowId, first: bool, asked: Option<(u32, u32)>, was_away: bool, away: bool) -> Vec<Event> {
    let mut events = Vec::new();
    if first {
        events.push(Event::Ready { window: id, suggested: asked });
    } else if let Some((width, height)) = asked {
        events.push(Event::Resized { window: id, width, height });
    }
    if away != was_away {
        events.push(Event::Away { window: id, away });
    }
    events
}

/// Whether a toplevel's configure says the window is put away: xdg-shell's state `suspended`
/// (version 6), among the states as the protocol sends them, each a 32-bit number.
fn says_suspended(states: &[u8]) -> bool {
    let suspended = u32::from(xdg_toplevel::State::Suspended);
    states.chunks_exact(4).any(|s| u32::from_ne_bytes([s[0], s[1], s[2], s[3]]) == suspended)
}

#[cfg(test)]
mod configure_tests {
    use super::{configured, says_suspended};
    use crate::{Event, WindowId};
    use wayland_protocols::xdg::shell::client::xdg_toplevel::State;

    fn states(of: &[State]) -> Vec<u8> {
        of.iter().flat_map(|s| u32::from(*s).to_ne_bytes()).collect()
    }

    #[test]
    fn a_configure_that_says_suspended_is_a_window_put_away() {
        assert!(says_suspended(&states(&[State::Activated, State::Suspended])));
        assert!(says_suspended(&states(&[State::Suspended])));
        assert!(!says_suspended(&states(&[State::Activated, State::Fullscreen])));
        assert!(!says_suspended(&[]));
    }

    #[test]
    fn put_away_and_brought_back_are_said_once_each_after_the_size() {
        let w = WindowId(3);
        assert_eq!(configured(w, false, None, false, true), [Event::Away { window: w, away: true }]);
        // Told again it is away (another state changed meanwhile): nothing more.
        assert!(configured(w, false, None, true, true).is_empty());
        assert_eq!(
            configured(w, false, Some((800, 500)), true, false),
            [Event::Resized { window: w, width: 800, height: 500 }, Event::Away { window: w, away: false }]
        );
    }

    #[test]
    fn a_window_put_away_before_its_first_configure_is_ready_and_away() {
        let w = WindowId(1);
        assert_eq!(configured(w, true, Some((1280, 800)), false, false), [Event::Ready { window: w, suggested: Some((1280, 800)) }]);
        assert_eq!(
            configured(w, true, Some((1280, 800)), false, true),
            [Event::Ready { window: w, suggested: Some((1280, 800)) }, Event::Away { window: w, away: true }]
        );
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, WindowId> for Wire {
    fn event(state: &mut Self, _: &xdg_toplevel::XdgToplevel, event: xdg_toplevel::Event, id: &WindowId, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            xdg_toplevel::Event::Configure { width, height, states } => {
                if let Some(window) = state.windows.get_mut(id) {
                    if width > 0 && height > 0 {
                        window.asked = Some((width, height));
                    }
                    window.told_away = says_suspended(&states);
                }
            }
            xdg_toplevel::Event::Close => state.events.push(Event::CloseRequested { window: *id }),
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, WindowId> for Wire {
    fn event(state: &mut Self, _: &wl_callback::WlCallback, event: wl_callback::Event, id: &WindowId, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { callback_data } = event {
            if let Some(window) = state.windows.get_mut(id) {
                window.frame_asked = false;
                state.events.push(Event::Frame { window: *id, time_ms: callback_data });
            }
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, (WindowId, Held)> for Wire {
    fn event(state: &mut Self, _: &wl_buffer::WlBuffer, event: wl_buffer::Event, &(id, held): &(WindowId, Held), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = event {
            match held {
                Held::Shm(key) => {
                    if let Some(buffer) = state.windows.get_mut(&id).and_then(|w| w.shm.iter_mut().find(|b| b.key == key)) {
                        buffer.busy = false;
                    }
                }
                Held::Placeholder => {}
                Held::Foreign(key) => state.released.push((id, key)),
            }
        }
    }
}

macro_rules! ignore {
    ($($interface:path => $data:ty),* $(,)?) => {
        $(impl Dispatch<$interface, $data> for Wire {
            fn event(_: &mut Self, _: &$interface, _: <$interface as Proxy>::Event, _: &$data, _: &Connection, _: &QueueHandle<Self>) {}
        })*
    };
}

// What the compositor takes as a dmabuf matters on Android alone, where the one kind is not a
// dmabuf at all: elsewhere a GPU's own export is what the same GPU imports.
#[cfg(not(target_os = "android"))]
ignore! {
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1 => (),
}

#[cfg(target_os = "android")]
impl Dispatch<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, ()> for Wire {
    fn event(state: &mut Self, _: &zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, event: zwp_linux_dmabuf_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let zwp_linux_dmabuf_v1::Event::Modifier { format, modifier_hi, modifier_lo } = event {
            let modifier = ((modifier_hi as u64) << 32) | modifier_lo as u64;
            if format == crate::gl::ABGR8888 && modifier == crate::gl::HARDWARE_BUFFER_MODIFIER {
                state.hardware_buffers = true;
            }
        }
    }
}

ignore! {
    wl_shm::WlShm => (),
    wl_shm_pool::WlShmPool => (),
    wl_compositor::WlCompositor => (),
    wl_surface::WlSurface => (),
    zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1 => (),
    wp_viewporter::WpViewporter => (),
    zxdg_decoration_manager_v1::ZxdgDecorationManagerV1 => (),
    zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1 => (),
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1 => (),
    wp_cursor_shape_device_v1::WpCursorShapeDeviceV1 => (),
    wp_viewport::WpViewport => (),
}

impl Dispatch<wl_seat::WlSeat, ()> for Wire {
    fn event(state: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, handle: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(capabilities) } = event {
            // Said again whenever some of it comes or goes (a desktop's, with a keyboard or a mouse
            // connected): what is there already is not asked for a second time, which would say
            // every key and press twice.
            match (capabilities.contains(wl_seat::Capability::Pointer), state.seat_pointer.is_some()) {
                (true, false) => {
                    let pointer = seat.get_pointer(handle, ());
                    state.cursor_shape = state.cursor_shapes.as_ref().map(|shapes| shapes.get_pointer(&pointer, handle, ()));
                    state.seat_pointer = Some(pointer);
                }
                (false, true) => {
                    if let Some(shape) = state.cursor_shape.take() {
                        shape.destroy();
                    }
                    if let Some(pointer) = state.seat_pointer.take() {
                        pointer.release();
                    }
                    if let Some(window) = state.pointer_on.take() {
                        state.events.push(Event::PointerLeft { window });
                    }
                }
                _ => {}
            }
            match (capabilities.contains(wl_seat::Capability::Keyboard), state.seat_keyboard.is_some()) {
                (true, false) => state.seat_keyboard = Some(seat.get_keyboard(handle, ())),
                (false, true) => {
                    if let Some(keyboard) = state.seat_keyboard.take() {
                        keyboard.release();
                    }
                    state.keyboard.let_go();
                    if let Some(window) = state.keyboard_on.take() {
                        state.events.push(Event::Focus { window, focused: false });
                    }
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for Wire {
    fn event(state: &mut Self, _: &wl_pointer::WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_pointer::Event::Enter { surface, surface_x, surface_y, serial, .. } => {
                state.serial = serial;
                state.pointer_on = state.ids.get(&surface).copied();
                if let Some(shape) = &state.cursor_shape {
                    shape.set_shape(serial, wp_cursor_shape_device_v1::Shape::Default);
                }
                if let Some(window) = state.pointer_on {
                    state.events.push(Event::PointerMoved { window, x: surface_x as f32, y: surface_y as f32 });
                }
            }
            wl_pointer::Event::Leave { .. } => {
                if let Some(window) = state.pointer_on.take() {
                    state.events.push(Event::PointerLeft { window });
                }
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                if let Some(window) = state.pointer_on {
                    state.events.push(Event::PointerMoved { window, x: surface_x as f32, y: surface_y as f32 });
                }
            }
            wl_pointer::Event::Button { button, state: pressed, serial, .. } => {
                state.serial = serial;
                if matches!(pressed, WEnum::Value(wl_pointer::ButtonState::Pressed)) {
                    state.press_serial = serial;
                }
                if let Some(window) = state.pointer_on {
                    let pressed = matches!(pressed, WEnum::Value(wl_pointer::ButtonState::Pressed));
                    // Linux's own numbers for a mouse's buttons, which is what the wire carries.
                    let button = match button {
                        0x110 => Button::Left,
                        0x111 => Button::Right,
                        0x112 => Button::Middle,
                        other => Button::Other(other),
                    };
                    // What is held as it is pressed: a click with Shift extends, with Control adds.
                    let modifiers = state.keyboard.held_modifiers();
                    state.events.push(Event::Button { window, button, pressed, modifiers });
                }
            }
            wl_pointer::Event::Axis { axis, value, .. } => {
                if let Some(window) = state.pointer_on {
                    let (dx, dy) = match axis {
                        WEnum::Value(wl_pointer::Axis::HorizontalScroll) => (value as f32, 0.0),
                        _ => (0.0, value as f32),
                    };
                    state.events.push(Event::Scroll { window, dx, dy });
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Wire {
    fn event(state: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                state.keyboard.keymap(fd, size);
            }
            wl_keyboard::Event::Enter { surface, serial, keys } => {
                state.serial = serial;
                state.keyboard_on = state.ids.get(&surface).copied();
                // What is already down: a Command still held from the window before.
                let down: Vec<u32> = keys.chunks_exact(4).map(|k| u32::from_ne_bytes([k[0], k[1], k[2], k[3]])).collect();
                state.keyboard.entered(&down);
                if let Some(window) = state.keyboard_on {
                    state.events.push(Event::Focus { window, focused: true });
                }
            }
            wl_keyboard::Event::Leave { .. } => {
                state.keyboard.let_go();
                if let Some(window) = state.keyboard_on.take() {
                    state.events.push(Event::Focus { window, focused: false });
                }
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                state.keyboard.modifiers(mods_depressed, mods_latched, mods_locked, group);
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => state.keyboard.repeat_info(rate, delay),
            wl_keyboard::Event::Key { key, state: pressed, serial, .. } => {
                state.serial = serial;
                if let Some(window) = state.keyboard_on {
                    let pressed = matches!(pressed, WEnum::Value(wl_keyboard::KeyState::Pressed));
                    state.keyboard.key(key, pressed, window, &mut state.events);
                }
            }
            _ => {}
        }
    }
}

// --- the clipboard ---

ignore! {
    wl_data_device_manager::WlDataDeviceManager => (),
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for Wire {
    fn event(state: &mut Self, _: &wl_data_device::WlDataDevice, event: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                state.offers.insert(id, Vec::new());
            }
            // Something dragged: from this application or another, over one of its windows.
            wl_data_device::Event::Enter { serial, surface, x, y, id } => {
                if let Some(old) = state.over.take() {
                    if let Some(offer) = old.offer.filter(|o| Some(o) != id.as_ref()) {
                        state.offers.remove(&offer);
                        offer.destroy();
                    }
                }
                let Some(window) = state.ids.get(&surface).copied() else { return };
                let forms = id.as_ref().and_then(|o| state.offers.get(o)).cloned().unwrap_or_default();
                let (x, y) = (x as f32, y as f32);
                state.over = Some(Over { offer: id, window, serial, x, y, dropped: false });
                let own = state.dragging.is_some();
                state.events.push(Event::DragEntered { window, x, y, forms, own });
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                if let Some(over) = state.over.as_mut() {
                    over.x = x as f32;
                    over.y = y as f32;
                    state.events.push(Event::DragMoved { window: over.window, x: over.x, y: over.y });
                }
            }
            wl_data_device::Event::Leave => {
                if let Some(over) = state.over.take_if(|o| !o.dropped) {
                    if let Some(offer) = over.offer {
                        state.offers.remove(&offer);
                        offer.destroy();
                    }
                    state.events.push(Event::DragLeft { window: over.window });
                }
            }
            wl_data_device::Event::Drop => {
                if let Some(over) = state.over.as_mut() {
                    over.dropped = true;
                    let forms = over.offer.as_ref().and_then(|o| state.offers.get(o)).cloned().unwrap_or_default();
                    let own = state.dragging.is_some();
                    state.events.push(Event::Dropped { window: over.window, x: over.x, y: over.y, forms, own });
                }
            }
            wl_data_device::Event::Selection { id } => {
                if let Some(old) = state.selection.take() {
                    if Some(&old) != id.as_ref() {
                        state.offers.remove(&old);
                        old.destroy();
                    }
                }
                let generation = crate::clipboard::changed();
                let Some(offer) = id else { return };
                let forms = state.offers.get(&offer).cloned().unwrap_or_default();
                state.selection = Some(offer.clone());
                let Some(form) = TEXT_FORMS.iter().find(|f| forms.iter().any(|o| o.eq_ignore_ascii_case(f))) else { return };
                let Some((read, write)) = pipe() else { return };
                offer.receive(form.to_string(), write.as_fd());
                drop(write);
                // Read on a thread: whoever holds the clipboard may be slow, and may even be this
                // application, which serves it from this very loop.
                std::thread::Builder::new()
                    .name("clipboard-read".into())
                    .spawn(move || crate::clipboard::read(generation, clipboard_text(std::fs::File::from(read), CLIPBOARD_MOST)))
                    .ok();
            }
            _ => {}
        }
    }

    event_created_child!(Wire, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for Wire {
    fn event(state: &mut Self, offer: &wl_data_offer::WlDataOffer, event: wl_data_offer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            state.offers.entry(offer.clone()).or_default().push(mime_type);
        }
    }
}

/// What was let go of over a window, to be read: here at once, or from another application.
pub(crate) enum DropRead {
    Here(Vec<u8>),
    Pipe(std::fs::File),
    Nothing,
}

impl Dispatch<wl_data_source::WlDataSource, std::sync::Arc<DragData>> for Wire {
    fn event(
        state: &mut Self,
        source: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        data: &std::sync::Arc<DragData>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let ours = state.dragging.as_ref().is_some_and(|d| d.source == *source);
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                let Some(bytes) = data.forms.iter().find(|(form, _)| *form == mime_type).map(|(_, b)| b.clone()) else { return };
                std::thread::Builder::new()
                    .name("drag-write".into())
                    .spawn(move || {
                        use std::io::Write;
                        let mut file = std::fs::File::from(fd);
                        let _ = file.write_all(&bytes);
                    })
                    .ok();
            }
            wl_data_source::Event::Action { dnd_action } => {
                if let Some(dragging) = state.dragging.as_mut().filter(|_| ours) {
                    dragging.moving = matches!(dnd_action, WEnum::Value(a) if a.contains(wl_data_device_manager::DndAction::Move));
                }
            }
            wl_data_source::Event::DndFinished | wl_data_source::Event::Cancelled => {
                let taken = matches!(event, wl_data_source::Event::DndFinished);
                if ours {
                    if let Some(dragging) = state.dragging.take() {
                        if let Some((surface, buffer, _)) = dragging.icon {
                            surface.destroy();
                            buffer.destroy();
                        }
                        state.events.push(Event::DragEnded { taken, moved: taken && dragging.moving });
                    }
                }
                source.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, std::sync::Arc<String>> for Wire {
    fn event(
        state: &mut Self,
        source: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        text: &std::sync::Arc<String>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { fd, .. } => {
                // Written on a thread: a reader that is slow to read must not stop this loop.
                let text = text.clone();
                std::thread::Builder::new()
                    .name("clipboard-write".into())
                    .spawn(move || {
                        use std::io::Write;
                        let mut file = std::fs::File::from(fd);
                        let _ = file.write_all(text.as_bytes());
                    })
                    .ok();
            }
            wl_data_source::Event::Cancelled => {
                if state.source.as_ref() == Some(source) {
                    state.source = None;
                }
                source.destroy();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod flush_tests {
    use super::*;

    struct Nobody;
    impl Dispatch<wayland_client::protocol::wl_callback::WlCallback, ()> for Nobody {
        fn event(_: &mut Self, _: &wayland_client::protocol::wl_callback::WlCallback, _: wayland_client::protocol::wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    }

    #[test]
    fn a_room_slow_to_read_is_not_a_room_lost() {
        // A connection whose other end reads nothing until asked: requests until the socket is
        // full, as a room fallen behind leaves it.
        let (ours, room) = UnixStream::pair().unwrap();
        let connection = Connection::from_socket(ours).unwrap();
        never_waits(&connection);
        let queue = connection.new_event_queue::<Nobody>();
        let handle = queue.handle();
        let display = connection.display();
        let mut asked = 0usize;
        loop {
            for _ in 0..256 {
                display.sync(&handle, ());
                asked += 1;
            }
            match flush(&queue) {
                Ok(true) if asked < 4_000_000 => continue,
                Ok(true) => panic!("the socket never filled"),
                Ok(false) => {
                    // What pump did with it before: the flush's own answer, an error -- "lost
                    // Spatiand", and the application quit.
                    assert!(matches!(queue.flush(), Err(wayland_client::backend::WaylandError::Io(ref e)) if e.kind() == std::io::ErrorKind::WouldBlock));
                    break;
                }
                Err(e) => panic!("a full socket was taken for a lost room: {e}"),
            }
        }
        // The room reads: what waited goes, every request whole (wl_display.sync is 12 bytes).
        room.set_nonblocking(true).unwrap();
        let mut got = 0usize;
        let mut buffer = vec![0u8; 1 << 16];
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            use std::io::Read;
            match (&room).read(&mut buffer) {
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if matches!(flush(&queue), Ok(true)) && got == asked * 12 {
                        break;
                    }
                    assert!(Instant::now() < until, "{got} of {} bytes arrived", asked * 12);
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("{e}"),
            }
        }
        assert_eq!(got, asked * 12);
    }
}

/// A room made up of its end of the socket: what a compositor may say, said to a real [`Wire`].
#[cfg(test)]
mod room_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    /// What is told of the application's objects: each one's number and what it is, in the order
    /// made, and whether it has been let go of.
    #[derive(Default)]
    struct Told {
        objects: Vec<(u32, String, bool)>,
    }

    struct Room {
        socket: UnixStream,
        told: Arc<Mutex<Told>>,
    }

    const GLOBALS: [(&str, u32); 5] = [("wl_compositor", 6), ("xdg_wm_base", 6), ("wl_shm", 2), ("wl_seat", 9), ("wl_data_device_manager", 3)];

    fn word(bytes: &[u8], at: usize) -> u32 {
        u32::from_ne_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    fn text(s: &str) -> Vec<u8> {
        let mut out = (s.len() as u32 + 1).to_ne_bytes().to_vec();
        out.extend_from_slice(s.as_bytes());
        out.resize(4 + (s.len() + 1).next_multiple_of(4), 0);
        out
    }

    fn say(mut socket: &UnixStream, object: u32, event: u32, arguments: &[u8]) {
        let mut message = object.to_ne_bytes().to_vec();
        message.extend_from_slice(&(((8 + arguments.len() as u32) << 16) | event).to_ne_bytes());
        message.extend_from_slice(arguments);
        socket.write_all(&message).unwrap();
    }

    fn words(of: &[u32]) -> Vec<u8> {
        of.iter().flat_map(|w| w.to_ne_bytes()).collect()
    }

    impl Room {
        /// A room, and an application's wire to it.
        fn with_wire() -> (Room, Wire, EventQueue<Wire>) {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let told = Arc::new(Mutex::new(Told::default()));
            let (socket, heard) = (ours.try_clone().unwrap(), told.clone());
            std::thread::spawn(move || serve(socket, heard));
            let (mut wire, mut queue) = Wire::over(Connection::from_socket(theirs).unwrap()).unwrap();
            queue.roundtrip(&mut wire).unwrap();
            (Room { socket: ours, told }, wire, queue)
        }

        /// The application's objects of one kind not let go of.
        fn objects(&self, kind: &str) -> Vec<u32> {
            self.told.lock().unwrap().objects.iter().filter(|(_, k, gone)| k == kind && !gone).map(|(id, ..)| *id).collect()
        }

        fn capabilities(&self, which: u32) {
            say(&self.socket, self.objects("wl_seat")[0], 0, &words(&[which]));
        }
    }

    /// The requests read, and the few answered that connecting asks.
    fn serve(mut socket: UnixStream, told: Arc<Mutex<Told>>) {
        let mut held = Vec::new();
        let mut buffer = [0u8; 4096];
        while let Ok(n @ 1..) = socket.read(&mut buffer) {
            held.extend_from_slice(&buffer[..n]);
            while held.len() >= 8 && held.len() >= (word(&held, 4) >> 16) as usize {
                let (object, head) = (word(&held, 0), word(&held, 4));
                let request: Vec<u8> = held.drain(..(head >> 16) as usize).skip(8).collect();
                let mut told = told.lock().unwrap();
                let kind = told.objects.iter().rev().find(|(id, ..)| *id == object).map(|(_, kind, _)| kind.clone()).unwrap_or_default();
                let mut made = |id: u32, kind: &str| told.objects.push((id, kind.to_string(), false));
                match (kind.as_str(), head & 0xffff) {
                    // The display's: sync, and the registry.
                    ("", 0) if object == 1 => {
                        say(&socket, word(&request, 0), 0, &words(&[0]));
                        say(&socket, 1, 1, &request[..4]);
                    }
                    ("", 1) if object == 1 => {
                        made(word(&request, 0), "wl_registry");
                        for (name, (interface, version)) in GLOBALS.iter().enumerate() {
                            let mut global = (name as u32).to_ne_bytes().to_vec();
                            global.extend(text(interface));
                            global.extend(version.to_ne_bytes());
                            say(&socket, word(&request, 0), 0, &global);
                        }
                    }
                    ("wl_registry", 0) => made(word(&request, request.len() - 4), GLOBALS[word(&request, 0) as usize].0),
                    ("wl_seat", 0) => made(word(&request, 0), "wl_pointer"),
                    ("wl_seat", 1) => made(word(&request, 0), "wl_keyboard"),
                    ("wl_pointer" | "wl_keyboard", n) if (kind == "wl_pointer") == (n == 1) => {
                        told.objects.iter_mut().filter(|(id, ..)| *id == object).for_each(|o| o.2 = true);
                    }
                    ("wl_compositor", 0) => made(word(&request, 0), "wl_surface"),
                    ("xdg_wm_base", 2) => made(word(&request, 0), "xdg_surface"),
                    ("xdg_surface", 1) => made(word(&request, 0), "xdg_toplevel"),
                    _ => {}
                }
            }
        }
    }

    /// What the wire has heard once it has heard all that was said.
    fn heard(wire: &mut Wire, queue: &mut EventQueue<Wire>) -> Vec<Event> {
        queue.roundtrip(wire).unwrap();
        queue.roundtrip(wire).unwrap();
        std::mem::take(&mut wire.events)
    }

    /// A seat says what it has again when some of it goes or comes -- a keyboard or a mouse
    /// connected, on a desktop an application was started on --: one keyboard and one pointer all
    /// the same. Another was made each time, and every letter came twice, every press too.
    #[test]
    fn a_seat_that_says_again_what_it_has_is_one_keyboard_and_one_pointer() {
        let (room, mut wire, mut queue) = Room::with_wire();
        room.capabilities(3);
        let window = wire.open("test", "test");
        heard(&mut wire, &mut queue);
        let surface = room.objects("wl_surface")[0];
        let press = |wire: &mut Wire, queue: &mut EventQueue<Wire>| {
            for id in room.objects("wl_keyboard") {
                say(&room.socket, id, 1, &words(&[1, surface, 0]));
                say(&room.socket, id, 3, &words(&[2, 0, 30, 1]));
            }
            for id in room.objects("wl_pointer") {
                say(&room.socket, id, 0, &words(&[3, surface, 0, 0]));
                say(&room.socket, id, 3, &words(&[4, 0, 0x110, 1]));
            }
            let events = heard(wire, queue);
            let count = |of: fn(&Event) -> bool| events.iter().filter(|e| e.window() == Some(window) && of(e)).count();
            (count(|e| matches!(e, Event::Key { .. })), count(|e| matches!(e, Event::Button { .. })))
        };
        assert_eq!(press(&mut wire, &mut queue), (1, 1));
        // A touch screen comes: said again, with it.
        room.capabilities(7);
        heard(&mut wire, &mut queue);
        assert_eq!((room.objects("wl_keyboard").len(), room.objects("wl_pointer").len()), (1, 1));
        assert_eq!(press(&mut wire, &mut queue), (1, 1));
        // The keyboard goes, a key held on it: let go of, and it is not repeated for ever.
        assert!(wire.next_repeat().is_some());
        room.capabilities(1);
        let events = heard(&mut wire, &mut queue);
        assert!(room.objects("wl_keyboard").is_empty(), "let go of");
        assert!(events.contains(&Event::Focus { window, focused: false }), "{events:?}");
        assert!(wire.next_repeat().is_none());
        assert_eq!(press(&mut wire, &mut queue), (0, 1));
        // And back.
        room.capabilities(3);
        heard(&mut wire, &mut queue);
        assert_eq!(press(&mut wire, &mut queue), (1, 1));
    }
}
