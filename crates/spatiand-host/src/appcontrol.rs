//! What an application that takes the view says about itself.
//!
//! An application on a Wayland connection says these things through `spatiand_xr_v1`: it gets
//! an xr surface and sets its layer and its eye layout. The viewers this host runs are X11
//! programs behind XWayland, and cannot — their window is not a surface they can name. So each
//! application launched with `kind = "vr"` is handed one end of a socket, named in
//! `SPATIAND_CONTROL_FD`, and says the same two things down it in the same words:
//!
//! ```text
//! set_eye_layout side_by_side
//! set_layer projection
//! ```
//!
//! and, for an application that is the room and draws its own pointer at the depth of what
//! is under it (see `spatiand_xr_surface_v1.set_cursor_drawn`):
//!
//! ```text
//! set_cursor_drawn 1
//! ```
//!
//! The host says one thing back, whenever it changes:
//!
//! ```text
//! set_render_size 3840 1080
//! ```
//!
//! — the size the session wants the application's picture drawn at, both eyes together, from
//! the viewports it sends. An application that doubles its width for two eyes should double to
//! this, not to whatever size its window happened to be: a picture that is not the glasses' own
//! shape is stretched to fit them.
//!
//! One message per datagram (it is a `SOCK_SEQPACKET`), no framing to get wrong. Whatever is
//! said applies to every window the application has, which for a viewer is its one window; what is
//! said through `spatiand_xr_v1` applies to the surface it is said of and no other ([`Who`]). The
//! host passes it on as the stream's eye layout and a [`HostMessage::Layer`], and the session
//! claims it through `spatiand_xr_v1` on its own side — so what the application asked for is
//! judged by exactly the rules a local application's request would be.
//!
//! [`HostMessage::Layer`]: spatiand_stream::HostMessage::Layer

use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};

use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use spatiand_stream::{Eyes, HostMessage, Layer};

use crate::state::{surface_of, Host, Tracked};

/// **Of what a thing is said**: of every window an application has, down its socket, where it cannot
/// name one; or of one surface, by `spatiand_xr_v1`, as in the room.
///
/// Not of all the application's windows there too: a game that draws the two eyes through the OpenXR
/// runtime has a window of its own beside that picture, and the launcher it was started from has
/// others, all of one catalogue entry. Said of each, the first of them was the room, its flat picture
/// cut in two for the eyes, and the game's was refused, since there is one room to be.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Who {
    App(String),
    Surface(WlSurface),
}

impl Who {
    /// Whether this window is one of those it was said of.
    pub fn has(&self, tracked: &Tracked) -> bool {
        match self {
            Who::App(app) => *app == tracked.app,
            Who::Surface(surface) => surface_of(&tracked.window).as_ref() == Some(surface),
        }
    }
}

/// What this window has been said to be: its eye layout and its layer.
pub fn presented(host: &Host, tracked: &Tracked) -> (Eyes, Layer) {
    let of_it = surface_of(&tracked.window).and_then(|surface| host.presentation.get(&Who::Surface(surface)));
    of_it.or_else(|| host.presentation.get(&Who::App(tracked.app.clone()))).copied().unwrap_or_default()
}

/// Whether the pointer over this window is drawn by its application.
pub fn draws_the_pointer(host: &Host, tracked: &Tracked) -> bool {
    host.cursor_drawn.iter().any(|who| who.has(tracked))
}

/// What a session is to be told of this window as it hears of it: what its application has said of its windows before.
pub fn said_before(host: &Host, tracked: &Tracked) -> Vec<HostMessage> {
    let mut said = Vec::new();
    let layer = presented(host, tracked).1;
    if layer != Layer::Window {
        said.push(HostMessage::Layer { window: tracked.id, layer });
    }
    if draws_the_pointer(host, tracked) {
        said.push(HostMessage::CursorDrawn { window: tracked.id, drawn: true });
    }
    said
}

/// A connected pair, both ends close-on-exec: `(ours, theirs)`.
pub fn pair() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: a libc call filling an array we own.
    let r = unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
            0,
            fds.as_mut_ptr(),
        )
    };
    if r < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: socketpair returned two fresh descriptors that are now ours.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// One thing an application can say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    Eyes(Eyes),
    Layer(Layer),
    CursorDrawn(bool),
}

/// Read one message, in `spatiand_xr_v1`'s own words.
fn parse(message: &str) -> Option<Said> {
    let mut words = message.split_whitespace();
    let request = words.next()?;
    let value = words.next()?;
    if words.next().is_some() {
        return None;
    }
    match (request, value) {
        ("set_eye_layout", "mono") => Some(Said::Eyes(Eyes::Mono)),
        ("set_eye_layout", "side_by_side") => Some(Said::Eyes(Eyes::SideBySide)),
        ("set_eye_layout", "top_bottom") => Some(Said::Eyes(Eyes::TopBottom)),
        ("set_layer", "window") => Some(Said::Layer(Layer::Window)),
        ("set_layer", "projection") => Some(Said::Layer(Layer::Projection)),
        ("set_cursor_drawn", "0") => Some(Said::CursorDrawn(false)),
        ("set_cursor_drawn", "1") => Some(Said::CursorDrawn(true)),
        _ => None,
    }
}

/// `app` said, of `who`, how the eyes are packed.
pub fn say_eyes(host: &mut Host, app: &str, who: Who, eyes: Eyes) {
    let now = host.presentation.entry(who.clone()).or_default();
    if now.0 != eyes {
        now.0 = eyes;
        log::info!("{app} says set_eye_layout {eyes:?}");
        host.presentation_changed.push(who);
    }
}

/// ...and what it is in the room.
pub fn say_layer(host: &mut Host, app: &str, who: Who, layer: Layer) {
    let now = host.presentation.entry(who.clone()).or_default();
    if now.1 != layer {
        now.1 = layer;
        log::info!("{app} says set_layer {layer:?}");
        host.presentation_changed.push(who);
    }
}

/// ...whether it draws the pointer itself where the pointer is over it.
pub fn say_cursor(host: &mut Host, app: &str, who: Who, drawn: bool) {
    let changed = if drawn {
        host.cursor_drawn.insert(who.clone())
    } else {
        host.cursor_drawn.remove(&who)
    };
    if changed {
        log::info!("{app} says set_cursor_drawn {}", drawn as u32);
        host.cursor_changed.push(who);
    }
}

/// Whoever said it has gone, and whatever it claimed is given back.
pub fn give_back(host: &mut Host, who: &Who) {
    if host.presentation.remove(who).is_some() {
        host.presentation_changed.push(who.clone());
    }
    if host.cursor_drawn.remove(who) {
        host.cursor_changed.push(who.clone());
    }
}

/// Listen to what `app` says on its end of a pair.
///
/// When it closes — the application exited — whatever it had claimed is given back, so a
/// crashed viewer does not leave the session showing a room nobody is drawing any more.
pub fn watch(host: &mut Host, app: String, ours: OwnedFd) {
    // A second descriptor onto our end, for saying things: the first goes to the event loop,
    // which owns it until the application hangs up.
    match ours.try_clone() {
        Ok(writer) => {
            host.app_controls.insert(app.clone(), (writer, None));
        }
        Err(e) => log::warn!("{app}'s control socket cannot be written to: {e}"),
    }
    let handle: LoopHandle<'static, Host> = host.loop_handle.clone();
    let source = Generic::new(ours, Interest::READ, Mode::Level);
    let inserted = handle.insert_source(source, move |_, fd, host: &mut Host| {
        let mut buffer = [0u8; 256];
        loop {
            // SAFETY: reading into a buffer we own, from a descriptor the source keeps open.
            let n = unsafe {
                libc::recv(
                    fd.as_fd().as_raw_fd(),
                    buffer.as_mut_ptr() as *mut libc::c_void,
                    buffer.len(),
                    libc::MSG_DONTWAIT,
                )
            };
            // An application that exits with something of ours unread is a reset, not an end of
            // file: it has gone just the same, and what it claimed must not outlive it.
            let reset = n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::WouldBlock;
            if n == 0 || reset {
                // Unless it is another's by now: a helper that the application left behind when it
                // crashed has this end's other half still, and it may go long after the application
                // was started again, whose claims these are then.
                if host.app_controls.get(&app).is_some_and(|(writer, _)| socket(writer.as_raw_fd()) != socket(fd.as_fd().as_raw_fd())) {
                    return Ok(PostAction::Remove);
                }
                log::info!("{app} closed its control socket; whatever it claimed is given back");
                give_back(host, &Who::App(app.clone()));
                host.app_controls.remove(&app);
                return Ok(PostAction::Remove);
            }
            if n < 0 {
                return Ok(PostAction::Continue);
            }
            let message = String::from_utf8_lossy(&buffer[..n as usize]);
            match parse(&message) {
                Some(Said::CursorDrawn(drawn)) => say_cursor(host, &app, Who::App(app.clone()), drawn),
                Some(Said::Eyes(eyes)) => say_eyes(host, &app, Who::App(app.clone()), eyes),
                Some(Said::Layer(layer)) => say_layer(host, &app, Who::App(app.clone()), layer),
                None => log::warn!("{app} said something this host does not know: {:?}", message.trim()),
            }
        }
    });
    if let Err(e) = inserted {
        log::warn!("could not listen to an application's control socket: {}", e.error);
    }
}

/// Which socket a descriptor is onto: the same for every descriptor onto it.
fn socket(fd: std::os::fd::RawFd) -> Option<u64> {
    // SAFETY: a libc call filling a struct we own, for a number that is looked up and no more.
    unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        (libc::fstat(fd, &mut stat) == 0).then_some(stat.st_ino)
    }
}

/// Tell every view-taking application the size the session wants, if it has not been told it.
///
/// Called each time round the compositor's loop. Cheap when nothing changed: it is a comparison
/// per application, and a message only when the size moved or an application is new.
pub fn tell_render_size(host: &mut Host, size: Option<(u32, u32)>) {
    let Some((width, height)) = size else { return };
    for (app, (fd, told)) in host.app_controls.iter_mut() {
        if *told == Some((width, height)) {
            continue;
        }
        let message = format!("set_render_size {width} {height}");
        // SAFETY: sending a buffer we own on a descriptor we own. MSG_NOSIGNAL: an application
        // that has just exited must cost an error, not the host.
        let sent = unsafe {
            libc::send(
                fd.as_raw_fd(),
                message.as_ptr() as *const libc::c_void,
                message.len(),
                libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
            )
        };
        if sent == message.len() as isize {
            log::info!("told {app}: {message}");
            *told = Some((width, height));
        }
    }
}

/// What to tell an application about the glasses, if anything.
///
/// **Nothing unless the answer is not the default.** Every application here was written for a
/// session with a head, so `on` is what it already assumes, and a message it has never heard of
/// is a line in its log at best. Only a session without glasses is told, and told again if the
/// glasses come back.
pub fn glasses_word(now: bool, told: Option<bool>) -> Option<&'static str> {
    (now != told.unwrap_or(true)).then_some(if now { "set_glasses 1" } else { "set_glasses 0" })
}

/// Tell every view-taking application whether the buddy has glasses on, where it has not been.
pub fn tell_glasses(host: &mut Host) {
    let now = host.glasses;
    for (app, (fd, _)) in host.app_controls.iter() {
        let Some(message) = glasses_word(now, host.told_glasses.get(app).copied()) else {
            continue;
        };
        // SAFETY: as for `tell_render_size`.
        let sent = unsafe {
            libc::send(
                fd.as_raw_fd(),
                message.as_ptr() as *const libc::c_void,
                message.len(),
                libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
            )
        };
        if sent == message.len() as isize {
            log::info!("told {app}: {message}");
            host.told_glasses.insert(app.clone(), now);
        }
    }
    // An application that has gone takes what it was told with it.
    host.told_glasses.retain(|app, _| host.app_controls.contains_key(app));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_session_without_glasses_is_told_and_then_only_when_it_changes() {
        // The default, never told: nothing to say.
        assert_eq!(glasses_word(true, None), None);
        // Glasses off: tell it, once.
        assert_eq!(glasses_word(false, None), Some("set_glasses 0"));
        assert_eq!(glasses_word(false, Some(false)), None);
        // Back on after being told off: tell it so.
        assert_eq!(glasses_word(true, Some(false)), Some("set_glasses 1"));
        assert_eq!(glasses_word(true, Some(true)), None);
    }

    #[test]
    fn it_understands_the_protocols_own_words() {
        assert_eq!(parse("set_layer projection"), Some(Said::Layer(Layer::Projection)));
        assert_eq!(parse("set_layer window\n"), Some(Said::Layer(Layer::Window)));
        assert_eq!(parse("set_eye_layout side_by_side"), Some(Said::Eyes(Eyes::SideBySide)));
        assert_eq!(parse("set_eye_layout mono"), Some(Said::Eyes(Eyes::Mono)));
        assert_eq!(parse("set_cursor_drawn 1"), Some(Said::CursorDrawn(true)));
        assert_eq!(parse("set_cursor_drawn 0"), Some(Said::CursorDrawn(false)));
    }

    #[test]
    fn it_refuses_what_it_does_not_know_rather_than_guessing() {
        assert_eq!(parse("set_layer equirect_360"), None, "not a remote layer yet");
        assert_eq!(parse("set_layer"), None);
        assert_eq!(parse("set_layer projection please"), None);
        assert_eq!(parse("make_it_so"), None);
        assert_eq!(parse("set_cursor_drawn yes"), None);
    }

    /// **A viewer that crashed and was started again keeps the room when the last of the first is gone**: a helper of
    /// the first one's, which had its end of the socket too.
    #[test]
    fn what_the_first_left_behind_does_not_take_the_claims_of_the_second() {
        let mut event_loop = smithay::reexports::calloop::EventLoop::<'static, Host>::try_new().expect("an event loop");
        let mut display = smithay::reexports::wayland_server::Display::<Host>::new().expect("a display");
        let mut host = Host::new(&mut display, &event_loop.handle());
        let mut viewer = |host: &mut Host| {
            let (ours, theirs) = pair().expect("pair");
            watch(host, "viewer".into(), ours);
            // SAFETY: writing a buffer we own to a descriptor we own.
            let sent = unsafe { libc::send(theirs.as_raw_fd(), c"set_layer projection".as_ptr().cast(), 20, 0) };
            assert_eq!(sent, 20);
            event_loop.dispatch(Some(std::time::Duration::ZERO), host).expect("a turn");
            theirs
        };
        let who = Who::App("viewer".into());
        let helper_of_the_first = viewer(&mut host);
        let second = viewer(&mut host);
        assert_eq!(host.presentation.get(&who).map(|said| said.1), Some(Layer::Projection));
        drop(helper_of_the_first);
        event_loop.dispatch(Some(std::time::Duration::ZERO), &mut host).expect("a turn");
        assert_eq!(host.presentation.get(&who).map(|said| said.1), Some(Layer::Projection));
        assert!(host.app_controls.contains_key("viewer"), "it is told of the glasses and of its size still");
        drop(second);
        // (A program that another test starts just now has a copy of that end, until it is what it is to be.)
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !(host.presentation.is_empty() && host.app_controls.is_empty()) {
            assert!(std::time::Instant::now() < end, "its claims are kept");
            event_loop.dispatch(Some(std::time::Duration::from_millis(5)), &mut host).expect("a turn");
        }
    }

    /// A viewer that draws its own pointer has it over its second window as well: the room drew another beside it there.
    #[test]
    fn a_window_that_opens_later_is_told_with_all_its_application_has_said() {
        let mut played = crate::input::played::a_host();
        let mut client = played.client();
        let _first = played.window(&mut client);
        say_cursor(&mut played.host, "viewer", Who::App("viewer".into()), true);
        say_layer(&mut played.host, "viewer", Who::App("viewer".into()), Layer::Projection);
        let (second, _second) = played.window(&mut client);
        let (other, _other) = played.window(&mut client);
        for tracked in &mut played.host.windows {
            tracked.app = if tracked.id == other { "another" } else { "viewer" }.into();
        }
        let said = |id| said_before(&played.host, played.host.windows.iter().find(|tracked| tracked.id == id).expect("the window"));
        assert_eq!(said(second), [HostMessage::Layer { window: second, layer: Layer::Projection }, HostMessage::CursorDrawn { window: second, drawn: true }]);
        assert_eq!(said(other), []);
    }

    #[test]
    fn a_pair_carries_one_message_per_read() {
        let (ours, theirs) = pair().expect("pair");
        for said in ["set_eye_layout side_by_side", "set_layer projection"] {
            // SAFETY: writing a buffer we own to a descriptor we own.
            let n = unsafe {
                libc::send(theirs.as_raw_fd(), said.as_ptr() as *const libc::c_void, said.len(), 0)
            };
            assert_eq!(n as usize, said.len());
        }
        let mut buffer = [0u8; 256];
        for expected in ["set_eye_layout side_by_side", "set_layer projection"] {
            // SAFETY: reading into a buffer we own.
            let n = unsafe {
                libc::recv(ours.as_raw_fd(), buffer.as_mut_ptr() as *mut libc::c_void, buffer.len(), 0)
            };
            assert_eq!(std::str::from_utf8(&buffer[..n as usize]).unwrap(), expected);
        }
    }
}
