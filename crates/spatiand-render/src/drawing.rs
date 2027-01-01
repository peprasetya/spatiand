//! Reading a drawing (SVG) somebody else made, within bounds: an application's icon in the room, a
//! picture in SpatiLoupe.
//!
//! A drawing may be packed (SVGZ), and its reader, usvg, unpacks one however long it is: a megabyte
//! of it is a gigabyte in memory. So it is unpacked here, up to a length, and the drawings inside a
//! drawing -- in its text, or a file it names -- are as well.

use std::borrow::Cow;
use std::io::Read;
use std::sync::Arc;

use resvg::usvg::{ImageHrefResolver, Options, Resolvers};

const PACKED: [u8; 2] = [0x1F, 0x8B];

/// A drawing's text: as it is, or unpacked, where it is packed, up to `most` bytes of it.
pub fn unpacked(bytes: &[u8], most: u64) -> Result<Cow<'_, [u8]>, String> {
    if !bytes.starts_with(&PACKED) {
        return Ok(bytes.into());
    }
    let mut text = Vec::new();
    flate2::read::GzDecoder::new(bytes).take(most + 1).read_to_end(&mut text).map_err(|e| e.to_string())?;
    if text.len() as u64 > most {
        return Err(format!("it unpacks to more than the {} MB a drawing is read to", most >> 20));
    }
    Ok(text.into())
}

/// How usvg reads the pictures a drawing has in it and the ones it names, as it does by itself but
/// for a packed drawing among them, which is unpacked up to `most` bytes: one longer is left out.
pub fn pictures(most: u64) -> ImageHrefResolver<'static> {
    let (held, named) = (ImageHrefResolver::default_data_resolver(), ImageHrefResolver::default_string_resolver());
    ImageHrefResolver {
        resolve_data: Box::new(move |mime: &str, data: Arc<Vec<u8>>, options: &Options, resolvers: &Resolvers| {
            let text = match unpacked(&data, most) {
                Ok(Cow::Owned(text)) => Some(text),
                Ok(Cow::Borrowed(_)) => None,
                Err(why) => {
                    log::warn!("a drawing in a drawing is left out: {why}");
                    return None;
                }
            };
            held(mime, text.map_or(data, Arc::new), options, resolvers)
        }),
        resolve_string: Box::new(move |href: &str, options: &Options, resolvers: &Resolvers| {
            let at = options.get_abs_path(std::path::Path::new(href));
            let mut start = [0; PACKED.len()];
            let packed = at.is_file() && std::fs::File::open(&at).and_then(|mut file| file.read_exact(&mut start)).is_ok() && start == PACKED;
            if !packed {
                return named(href, options, resolvers);
            }
            (resolvers.image_href.resolve_data)("image/svg+xml", Arc::new(std::fs::read(&at).ok()?), options, resolvers)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::usvg::{Node, Tree};

    const SQUARE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="#ff0000"/></svg>"##;

    fn packed(text: &[u8]) -> Vec<u8> {
        let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        std::io::Write::write_all(&mut out, text).unwrap();
        out.finish().unwrap()
    }

    fn base64(bytes: &[u8]) -> String {
        const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        bytes
            .chunks(3)
            .flat_map(|three| {
                let bits = three.iter().fold(0u32, |bits, b| bits << 8 | *b as u32) << (8 * (3 - three.len()));
                (0..4).map(move |i| if i > three.len() { '=' } else { LETTERS[(bits >> (18 - 6 * i) & 63) as usize] as char })
            })
            .collect()
    }

    #[test]
    fn a_packed_drawing_is_unpacked_to_a_length_and_no_further() {
        let long = packed((SQUARE.to_string() + &" ".repeat(100_000)).as_bytes());
        assert!(long.len() < 1000);
        assert!(unpacked(&long, 100_000).is_err_and(|e| e.contains("more than")));
        assert_eq!(unpacked(&long, 200_000).map(|t| t.len()), Ok(SQUARE.len() + 100_000));
        assert!(unpacked(&long[..long.len() / 2], 200_000).is_err());
        // One that is not packed is as it is, however long.
        assert!(matches!(unpacked(SQUARE.as_bytes(), 1), Ok(Cow::Borrowed(text)) if text == SQUARE.as_bytes()));
    }

    /// How many pictures `outer`, read with a length of `most`, has in it.
    fn pictures_of(outer: &str, folder: Option<&std::path::Path>, most: u64) -> usize {
        fn count(group: &resvg::usvg::Group) -> usize {
            group.children().iter().map(|node| match node {
                Node::Group(group) => count(group),
                Node::Image(_) => 1,
                _ => 0,
            }).sum()
        }
        let options = Options { resources_dir: folder.map(|f| f.to_path_buf()), ..Default::default() };
        let resolvers = Resolvers { image_href: pictures(most), ..Default::default() };
        count(Tree::from_str(outer, &options, &resolvers).unwrap().root())
    }

    #[test]
    fn a_packed_drawing_in_a_drawing_or_named_by_one_is_held_to_the_length_too() {
        let folder = std::env::temp_dir().join(format!("spatiand-drawing-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let long = packed((SQUARE.to_string() + &" ".repeat(100_000)).as_bytes());
        std::fs::write(folder.join("packed.svgz"), &long).unwrap();
        std::fs::write(folder.join("plain.svg"), SQUARE).unwrap();
        let outer = |href: &str| format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><image width="20" height="10" href="{href}"/></svg>"##);
        for href in [format!("data:image/svg+xml;base64,{}", base64(&long)), "packed.svgz".into()] {
            assert_eq!(pictures_of(&outer(&href), Some(&folder), 200_000), 1, "{href:.40}");
            assert_eq!(pictures_of(&outer(&href), Some(&folder), 100_000), 0, "{href:.40}: unpacked past the length");
        }
        assert_eq!(pictures_of(&outer("plain.svg"), Some(&folder), 1), 1, "what is not packed is read as ever");
        assert_eq!(pictures_of(&outer("gone.svgz"), Some(&folder), 200_000), 0);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
