//! **What the pointer looks like over the windows here**, for the session, which draws it: whatever an application sets for
//! it -- by Wayland, or through the X server, which sets that as an application of Wayland's -- is a picture, and is said
//! whenever it is another one ([`HostMessage::Cursor`]). What is being dragged hangs from it, in the same picture.
//!
//! The room has a pointer of its own. It says that it reads a picture of nothing as that (`ClientMessage::Reads`), which it is
//! sent where an application shows a plain arrow, hides it or has set none. Any other session is sent what there is.
//!
//! **The surface a pointer's picture is on is told to draw again as a window is**: until it was, the X server sent no second one.

use std::time::{Duration, Instant};

use smithay::input::pointer::{CursorImageStatus, CursorImageSurfaceData};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::IsAlive;
use smithay::wayland::compositor::{with_states, SurfaceAttributes};
use spatiand_stream::HostMessage;

use crate::pointer_picture::{self, Picture};
use crate::state::Host;
use crate::wake::Due;

/// An application may turn an hourglass for as long as it is busy: no more of it than this is told, or asked for.
const APART: Duration = Duration::from_millis(50);

/// The most there is of it on a side. A row of a list that is dragged is as wide as its window, and is shown smaller.
const LARGEST: u32 = 256;

pub struct Pointer {
    /// What the application it is over has set.
    image: CursorImageStatus,
    /// What is dragged: its picture, and where the pointer is in that.
    dragged: Option<(WlSurface, (i32, i32))>,
    /// It may look different from when it was last looked at, which was then, by the clock that surfaces are told.
    changed: bool,
    looked: Option<Duration>,
    /// What the session was told.
    told: Option<HostMessage>,
}

impl Default for Pointer {
    fn default() -> Self {
        Pointer { image: CursorImageStatus::default_named(), dragged: None, changed: false, looked: None, told: None }
    }
}

impl Pointer {
    pub fn is(&mut self, image: CursorImageStatus) {
        self.image = image;
        self.changed = true;
    }

    /// Something is dragged, with this picture or with none; or nothing any more.
    pub fn drags(&mut self, icon: Option<WlSurface>) {
        self.dragged = icon.map(|icon| (icon, (0, 0)));
        self.changed = true;
    }

    /// The session has been told nothing, or reads something else from here on.
    pub fn is_untold(&mut self) {
        self.told = None;
        self.changed = true;
    }

    /// There is something new on a surface, which may be one of the pointer's.
    pub fn drawn(&mut self, surface: &WlSurface) {
        let moved = || with_states(surface, |states| states.cached_state.get::<SurfaceAttributes>().current().buffer_delta.take()).unwrap_or_default();
        if let Some((_, at)) = self.dragged.as_mut().filter(|(icon, _)| icon == surface) {
            let by = moved();
            *at = (at.0 - by.x, at.1 - by.y);
        } else if matches!(&self.image, CursorImageStatus::Surface(pointer) if pointer == surface) {
            let by = moved();
            with_states(surface, |states| {
                if let Some(said) = states.data_map.get::<CursorImageSurfaceData>() {
                    said.lock().unwrap().hotspot -= by;
                }
            });
        } else {
            return;
        }
        self.changed = true;
    }

    /// The surfaces it is made of.
    fn surfaces(&self) -> impl Iterator<Item = WlSurface> {
        let image = match &self.image {
            CursorImageStatus::Surface(surface) => Some(surface.clone()),
            _ => None,
        };
        [image, self.dragged.as_ref().map(|(icon, _)| icon.clone())].into_iter().flatten().filter(IsAlive::alive)
    }

    fn said(&self, session_has_one: bool) -> Option<HostMessage> {
        let image = match &self.image {
            CursorImageStatus::Surface(surface) => pointer_picture::of(surface),
            CursorImageStatus::Hidden => None,
            // Nobody has set one: the pointer is over no application while something is dragged, and an arrow drags it.
            CursorImageStatus::Named(_) if self.dragged.is_some() => Some(pointer_picture::of_the_x_server()),
            // To a session with none of its own nothing is said then: it keeps the one it had.
            CursorImageStatus::Named(_) if !session_has_one => return None,
            CursorImageStatus::Named(_) => None,
        };
        let dragged = self.dragged.as_ref().and_then(|(icon, hotspot)| Some(Picture { hotspot: *hotspot, ..pointer_picture::of(icon)? }));
        Some(as_said(image, dragged, session_has_one))
    }
}

/// The message for a pointer that looks so and drags this.
fn as_said(image: Option<Picture>, dragged: Option<Picture>, session_has_one: bool) -> HostMessage {
    let picture = match (image, dragged) {
        (image, Some(dragged)) => Some(together(&[Some(at_most(dragged)), image.map(at_most)])),
        (Some(image), None) if !(image.plain && session_has_one) => Some(together(&[Some(at_most(image))])),
        // Nothing that could be seen; or the session's own.
        _ => (!session_has_one).then(|| Picture { size: (1, 1), hotspot: (0, 0), pixels: vec![0; 4], plain: false }),
    };
    match picture {
        Some(is) => HostMessage::Cursor { width: is.size.0, height: is.size.1, hotspot: (is.hotspot.0 as u32, is.hotspot.1 as u32), pixels: is.pixels },
        None => HostMessage::Cursor { width: 0, height: 0, hotspot: (0, 0), pixels: Vec::new() },
    }
}

/// The same, no larger than is said.
fn at_most(picture: Picture) -> Picture {
    let largest = picture.size.0.max(picture.size.1);
    if largest <= LARGEST {
        return picture;
    }
    let by = |n: i32| (i64::from(n) * i64::from(LARGEST) / i64::from(largest)) as i32;
    let (size, hotspot) = (picture.size, (by(picture.hotspot.0), by(picture.hotspot.1)));
    Picture { hotspot, ..picture.scaled((by(size.0 as i32).max(1) as u32, by(size.1 as i32).max(1) as u32)) }
}

/// These pictures as one, each over those before it, with the points that point in one place, which is in it.
fn together(pictures: &[Option<Picture>]) -> Picture {
    const FAR: i32 = LARGEST as i32;
    let parts = || pictures.iter().flatten().map(|one| ((-one.hotspot.0).clamp(-FAR, FAR), (-one.hotspot.1).clamp(-FAR, FAR), one));
    let (left, top) = parts().fold((0, 0), |(left, top), (x, y, _)| (left.min(x), top.min(y)));
    let (right, bottom) = parts().fold((1, 1), |(right, bottom), (x, y, one)| (right.max(x + one.size.0 as i32), bottom.max(y + one.size.1 as i32)));
    let size = ((right - left) as u32, (bottom - top) as u32);
    let mut pixels = vec![0; (size.0 * size.1 * 4) as usize];
    for (x, y, one) in parts() {
        for (row, line) in one.pixels.chunks_exact(one.size.0 as usize * 4).enumerate() {
            let at = ((y - top) as usize + row) * size.0 as usize + (x - left) as usize;
            for (under, over) in pixels[at * 4..].chunks_exact_mut(4).zip(line.chunks_exact(4)) {
                let through = 255 - u32::from(over[3]);
                under.iter_mut().zip(over).for_each(|(under, over)| *under = (u32::from(*over) + u32::from(*under) * through / 255).min(255) as u8);
            }
        }
    }
    Picture { size, hotspot: (-left, -top), pixels, plain: false }
}

impl Host {
    /// What the session is to be told of how the pointer looks, if that is anything new; or when to look again.
    pub fn pointer_looks(&mut self, now: Duration, due: &mut Due) -> Option<HostMessage> {
        if !self.pointer.changed {
            return None;
        }
        let too_soon = self.pointer.looked.map_or(Duration::ZERO, |looked| (looked + APART).saturating_sub(now));
        if !too_soon.is_zero() {
            due.at(Some(Instant::now() + too_soon));
            return None;
        }
        (self.pointer.changed, self.pointer.looked) = (false, Some(now));
        let said = self.pointer.said(self.session_has_a_pointer);
        for surface in self.pointer.surfaces() {
            smithay::desktop::utils::send_frames_surface_tree(&surface, &self.output, now, Some(Duration::ZERO), |_, _| Some(self.output.clone()));
        }
        if said.is_none() || said == self.pointer.told {
            return None;
        }
        self.pointer.told = said.clone();
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{apply, played};
    use spatiand_stream::Input;

    fn is(size: (u32, u32), hotspot: (i32, i32), pixel: [u8; 4], plain: bool) -> Picture {
        Picture { size, hotspot, pixels: pixel.repeat((size.0 * size.1) as usize), plain }
    }

    fn cursor(said: HostMessage) -> ((u32, u32), (u32, u32), Vec<u8>) {
        match said {
            HostMessage::Cursor { width, height, hotspot, pixels } => ((width, height), hotspot, pixels),
            other => panic!("{other:?}"),
        }
    }

    /// **A text field's pointer is said, once, and the surface it is on is told to draw again**: the X server has one surface
    /// for every pointer there is, and puts no second picture on it before it has heard that.
    #[test]
    fn what_an_application_sets_is_said_and_its_next_one_too() {
        let mut played = played::a_host();
        let mut client = played.client();
        let (window, _shown) = played.window(&mut client);
        let pointer = client.listens();
        played.turn(&mut client);
        apply(&mut played.host, window, Input::Motion { x: 10.0, y: 10.0 }, 0);
        played.turn(&mut client);
        played.host.session_has_a_pointer = true;
        let looks = |played: &mut played::Played, client: &mut played::Client, at: u64, picture: Option<(i32, i32)>| {
            played.points_with(client, &pointer, picture);
            let mut due = Due::default();
            let said = played.host.pointer_looks(Duration::from_millis(at), &mut due);
            played.turn(client);
            (said.map(cursor), due.sleeps().is_some(), client.drawn_again())
        };
        let black = |width: u32, height: u32| ((width, height), (3, 4), [0, 0, 0, 255].repeat((width * height) as usize));
        assert_eq!(looks(&mut played, &mut client, 1000, Some((9, 20))), (Some(black(9, 20)), false, 1));
        // So soon after it there is none yet, and the loop wakes for it.
        assert_eq!(looks(&mut played, &mut client, 1010, Some((24, 24))), (None, true, 0));
        let mut due = Due::default();
        assert_eq!(played.host.pointer_looks(Duration::from_millis(1050), &mut due).map(cursor), Some(black(24, 24)));
        assert_eq!(played.host.pointer_looks(Duration::from_millis(1100), &mut due), None, "it has been said");
        // The same one again is nothing new to the session.
        assert_eq!(looks(&mut played, &mut client, 1200, Some((24, 24))), (None, false, 2));
        // Hidden, as by a film: the room's own stands there, and with any other session nothing does.
        assert_eq!(looks(&mut played, &mut client, 1300, None), (Some(((0, 0), (0, 0), vec![])), false, 0));
        played.host.nothing_is_told();
        assert_eq!(looks(&mut played, &mut client, 1400, None), (Some(((1, 1), (0, 0), vec![0; 4])), false, 0));
    }

    #[test]
    fn the_arrow_is_the_sessions_own_where_it_has_one() {
        let arrow = is((2, 2), (0, 0), [9, 9, 9, 255], true);
        assert_eq!(cursor(as_said(Some(arrow.clone()), None, true)), ((0, 0), (0, 0), vec![]));
        assert_eq!(cursor(as_said(Some(arrow.clone()), None, false)), ((2, 2), (0, 0), arrow.pixels.clone()));
        let hand = Picture { plain: false, ..arrow };
        assert_eq!(cursor(as_said(Some(hand.clone()), None, true)), ((2, 2), (0, 0), hand.pixels));
    }

    /// **What is dragged hangs from the pointer**, whatever that is, and large as it may be.
    #[test]
    fn what_is_dragged_is_in_the_picture() {
        let half = [60, 60, 60, 128];
        let (arrow, dragged) = (is((2, 2), (1, 1), [9, 9, 9, 255], true), is((4, 3), (0, 1), half, false));
        let (size, hotspot, pixels) = cursor(as_said(Some(arrow.clone()), Some(dragged.clone()), true));
        // One further to the left and as far up as the arrow goes, and as far right and down as what it drags.
        assert_eq!((size, hotspot), ((5, 3), (1, 1)));
        let row = |n: usize| pixels[n * 20..][..20].chunks(4).map(|pixel| pixel[3]).collect::<Vec<_>>();
        assert_eq!([row(0), row(1), row(2)], [[255, 255, 128, 128, 128], [255, 255, 128, 128, 128], [0, 128, 128, 128, 128]].map(Vec::from));
        // With no pointer set there is that alone, and with nothing to show for what is dragged, the pointer.
        assert_eq!(cursor(as_said(None, Some(dragged), true)).0, (4, 3));
        assert_eq!(cursor(as_said(Some(arrow), None, false)).0, (2, 2));
        // (Where nobody has set one: the X server's arrow, black with a white edge, a pixel further up and to the left.)
        let mut played = played::a_host();
        let mut client = played.client();
        played.window(&mut client);
        let window = crate::state::surface_of(&played.host.windows[0].window).expect("its surface");
        played.host.pointer.drags(Some(window));
        let (size, hotspot, pixels) = cursor(played.host.pointer.said(true).expect("a picture"));
        assert_eq!((size, hotspot, &pixels[..4]), ((65, 65), (1, 1), &[255; 4][..]));
        // The row of a list as wide as its window, held near its right end.
        let (size, hotspot, pixels) = cursor(as_said(None, Some(is((1024, 32), (1000, 16), half, false)), true));
        assert_eq!((size, hotspot, pixels.len()), ((256, 8), (250, 4), 256 * 8 * 4));
    }
}
