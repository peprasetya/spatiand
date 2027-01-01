//! **What an application has the pointer look like over it**, as pixels: an I-beam over text, a hand over a link, the
//! arrows of an edge. The room reads it from the applications in it, and the host (`spatiand-host`, which has this file by
//! its path) from its own, for the room.
//!
//! **The plain arrow is told apart.** The pointer in the glasses is the room's own mark, of one size wherever it is and of
//! the colour of the hand that aims it, and that it stays where an application shows an arrow and no more. None says that
//! it does: each gives a picture, out of the cursor theme that it has read. So the arrow is known by being the arrow of a
//! theme that is installed, or the X server's own. (Of a theme that is not, it is drawn like any other, as on a desktop.)

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::OnceLock;

use smithay::backend::renderer::utils::with_renderer_surface_state;
use smithay::input::pointer::CursorImageSurfaceData;
use smithay::reexports::wayland_server::protocol::{wl_shm, wl_surface::WlSurface};
use smithay::utils::IsAlive;
use smithay::wayland::compositor::with_states;
use smithay::wayland::shm::{with_buffer_contents, BufferData};

/// The largest a picture may be on a side to be taken for one. (The largest cursors of a theme are 256; what is dragged
/// may be a row of a list, as wide as its window.)
const LARGEST: u32 = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// One of its pixels is one of a window's.
    pub size: (u32, u32),
    /// The point of it that points.
    pub hotspot: (i32, i32),
    /// Premultiplied BGRA, a row after the other.
    pub pixels: Vec<u8>,
    /// It is the arrow, which says nothing.
    pub plain: bool,
}

/// What this surface shows, as the picture of a pointer or of what is dragged. `None` where that is nothing, or not in
/// memory that can be read, and where its application has done away with it.
pub fn of(surface: &WlSurface) -> Option<Picture> {
    if !surface.alive() {
        return None;
    }
    let (buffer, size) = with_renderer_surface_state(surface, |state| Some((state.buffer()?.clone(), state.surface_size()?)))??;
    let (own, pixels) = with_buffer_contents(&buffer, read).ok()??;
    let hotspot = with_states(surface, |states| states.data_map.get::<CursorImageSurfaceData>().map(|said| said.lock().unwrap().hotspot));
    let picture = Picture { size: own, hotspot: hotspot.map_or((0, 0), |at| (at.x, at.y)), plain: arrows().contains(&mark(own, &pixels)), pixels };
    // (One drawn twice as fine is as large as it is meant to be.)
    Some(picture.scaled((size.w.clamp(1, LARGEST as i32) as u32, size.h.clamp(1, LARGEST as i32) as u32)))
}

/// The pixels of a buffer, and how many across and down.
fn read(pool: *const u8, length: usize, buffer: BufferData) -> Option<((u32, u32), Vec<u8>)> {
    let [width, height, stride, offset] = [buffer.width, buffer.height, buffer.stride, buffer.offset].map(|n| usize::try_from(n).ok());
    let (width, height, stride, offset) = (width?, height?, stride?, offset?);
    let row = width * 4;
    let fits = (1..=LARGEST as usize).contains(&width) && (1..=LARGEST as usize).contains(&height) && stride >= row;
    if !fits || offset + stride * (height - 1) + row > length {
        return None;
    }
    let mut pixels = vec![0; row * height];
    for (n, line) in pixels.chunks_exact_mut(row).enumerate() {
        // SAFETY: in the pool, by the sum above, and copied: its application may write there meanwhile.
        unsafe { std::ptr::copy_nonoverlapping(pool.add(offset + n * stride), line.as_mut_ptr(), row) };
    }
    match buffer.format {
        wl_shm::Format::Argb8888 => {}
        wl_shm::Format::Xrgb8888 => pixels.chunks_exact_mut(4).for_each(|pixel| pixel[3] = 255),
        _ => return None,
    }
    Some(((width as u32, height as u32), pixels))
}

impl Picture {
    /// The same of this size, each pixel the mean of those it is made of.
    pub fn scaled(self, size: (u32, u32)) -> Picture {
        if size == self.size {
            return self;
        }
        let (was, now) = ((self.size.0 as usize, self.size.1 as usize), (size.0 as usize, size.1 as usize));
        // Which of the old ones each new one is made of: one at least.
        let from = |n: usize, was: usize, now: usize| n * was / now..((n + 1) * was).div_ceil(now).max(n * was / now + 1);
        let mut pixels = Vec::with_capacity(now.0 * now.1 * 4);
        for y in 0..now.1 {
            for x in 0..now.0 {
                let (rows, columns) = (from(y, was.1, now.1), from(x, was.0, now.0));
                let count = (rows.len() * columns.len()) as u32;
                let mut sums = [count / 2; 4];
                for at in rows.flat_map(|row| columns.clone().map(move |column| (row * was.0 + column) * 4)) {
                    sums.iter_mut().zip(&self.pixels[at..at + 4]).for_each(|(sum, one)| *sum += u32::from(*one));
                }
                pixels.extend(sums.map(|sum| (sum / count) as u8));
            }
        }
        Picture { size, pixels, ..self }
    }
}

/// What is the same for the same picture, whoever shows it.
fn mark(size: (u32, u32), pixels: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    (size, pixels).hash(&mut hasher);
    hasher.finish()
}

/// The arrows of the themes that are installed, in each of their sizes, and the X server's. Read once, when the first is asked
/// about: a few hundred kilobytes, and some milliseconds.
fn arrows() -> &'static HashSet<u64> {
    static ARROWS: OnceLock<HashSet<u64>> = OnceLock::new();
    ARROWS.get_or_init(|| {
        let mut arrows = arrows_in(&folders());
        let Picture { size, pixels, .. } = of_the_x_server();
        arrows.insert(mark(size, &pixels));
        arrows
    })
}

/// The arrow that the X server has of its own, and shows over a window whose program has set nothing, or has asked for an
/// arrow as programs did before there were themes. libwayland-cursor has the same one built in, for where no theme is
/// installed: SpatiMesh's on the Mac and the phone.
pub fn of_the_x_server() -> Picture {
    const ARROW: [&[u8; 10]; 16] = [
        b"oo........",
        b"o#o.......",
        b"o##o......",
        b"o###o.....",
        b"o####o....",
        b"o#####o...",
        b"o######o..",
        b"o#######o.",
        b"o########o",
        b"o#####oooo",
        b"o##o##o...",
        b"o#o.o##o..",
        b"oo..o##o..",
        b".....o##o.",
        b".....o##o.",
        b"......oo..",
    ];
    let pixel = |is: &u8| match is {
        b'#' => [0, 0, 0, 255],
        b'o' => [255; 4],
        _ => [0; 4],
    };
    Picture { size: (10, 16), hotspot: (1, 1), pixels: ARROW.iter().copied().flatten().flat_map(pixel).collect(), plain: true }
}

/// Where themes are, as libXcursor and libwayland-cursor look for them, and where the rest of a desktop's icons are.
fn folders() -> Vec<PathBuf> {
    let said = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let home = said("HOME").map(PathBuf::from).unwrap_or_default();
    let mut folders: Vec<PathBuf> = said("XCURSOR_PATH").iter().flat_map(std::env::split_paths).collect();
    folders.extend([home.join(".local/share/icons"), home.join(".icons")]);
    folders.extend(["/usr/share/icons", "/usr/local/share/icons", "/usr/share/pixmaps"].map(PathBuf::from));
    folders.extend(said("XDG_DATA_DIRS").iter().flat_map(std::env::split_paths).map(|folder| folder.join("icons")));
    folders
}

fn arrows_in(folders: &[PathBuf]) -> HashSet<u64> {
    let themes = folders.iter().filter_map(|folder| std::fs::read_dir(folder).ok()).flatten().flatten();
    // One file by several names, mostly.
    let files: HashSet<PathBuf> = themes
        .flat_map(|theme| ["default", "left_ptr", "arrow", "top_left_arrow"].map(|name| theme.path().join("cursors").join(name)))
        .filter_map(|file| file.canonicalize().ok())
        .collect();
    files.iter().filter_map(|file| std::fs::read(file).ok()).flat_map(|file| pictures_in(&file)).collect()
}

/// The marks of the pictures in a theme's file, as Xcursor(3) has them.
fn pictures_in(file: &[u8]) -> Vec<u64> {
    let number = |at: usize| Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?));
    let picture = |n: usize| {
        let entry = number(4)? as usize + n * 12;
        let at = (number(entry)? == 0xfffd_0002).then_some(number(entry + 8)? as usize)?;
        let size = (number(at + 16)?, number(at + 20)?);
        let length = usize::try_from(size.0).ok()?.checked_mul(usize::try_from(size.1).ok()?)?.checked_mul(4)?;
        let from = at + number(at)? as usize;
        Some(mark(size, file.get(from..from.checked_add(length)?)?))
    };
    if !file.starts_with(b"Xcur") {
        return Vec::new();
    }
    (0..number(12).unwrap_or(0).min(1000) as usize).filter_map(picture).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A theme's file with these pictures, each of its size in one colour.
    fn a_theme(pictures: &[(u32, u32)]) -> Vec<u8> {
        let mut file = b"Xcur".to_vec();
        let put = |file: &mut Vec<u8>, numbers: &[u32]| numbers.iter().for_each(|n| file.extend(n.to_le_bytes()));
        // A comment before them, which is passed over.
        put(&mut file, &[16, 0x1_0000, pictures.len() as u32 + 1, 0xfffe_0001, 1, 0]);
        let mut at = 16 + 12 * (pictures.len() as u32 + 1);
        for (size, _) in pictures {
            put(&mut file, &[0xfffd_0002, *size, at]);
            at += 36 + size * size * 4;
        }
        for (size, colour) in pictures {
            put(&mut file, &[36, 0xfffd_0002, *size, 1, *size, *size, 3, 1, 0]);
            put(&mut file, &vec![*colour; (size * size) as usize]);
        }
        file
    }

    #[test]
    fn the_arrow_is_known_by_an_installed_theme() {
        let at = std::env::temp_dir().join(format!("spatiand-arrows-{}", std::process::id()));
        let cursors = at.join("Some/cursors");
        std::fs::create_dir_all(&cursors).unwrap();
        std::fs::write(cursors.join("left_ptr"), a_theme(&[(24, 0xff00_0000), (48, 0xff00_0000)])).unwrap();
        std::fs::write(cursors.join("text"), a_theme(&[(24, 0xff12_3456)])).unwrap();
        std::os::unix::fs::symlink("left_ptr", cursors.join("default")).unwrap();
        let arrows = arrows_in(&[at.clone(), at.join("none")]);
        std::fs::remove_dir_all(&at).unwrap();
        assert_eq!(arrows.len(), 2);
        let one = |size: u32, colour: u32| mark((size, size), &colour.to_le_bytes().repeat((size * size) as usize));
        assert!(arrows.contains(&one(24, 0xff00_0000)) && arrows.contains(&one(48, 0xff00_0000)));
        assert!(!arrows.contains(&one(24, 0xff12_3456)), "the I-beam is none");
        // What is no such file, or cut short, has none.
        for broken in [&b""[..], b"Xcur", b"something else", &a_theme(&[(24, 1)])[..100]] {
            assert!(pictures_in(broken).is_empty());
        }
    }

    #[test]
    fn a_picture_is_made_smaller_by_the_mean_of_its_pixels() {
        let was = Picture { size: (4, 2), hotspot: (1, 1), plain: false, pixels: [[0u8; 4], [200; 4], [8; 4], [8; 4], [0; 4], [0; 4], [8; 4], [12; 4]].concat() };
        let half = was.clone().scaled((2, 1));
        assert_eq!((half.size, &half.pixels), ((2, 1), &[[50u8; 4], [9; 4]].concat()));
        assert_eq!(was.clone().scaled((4, 2)), was);
        assert_eq!(was.scaled((8, 4)).pixels.len(), 8 * 4 * 4);
    }
}
