//! This machine's folders, and a film asked for by name: a file, a remote's (`remote:path`, as
//! SpatiShelf hands one over) or an address.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use spatiand_storage::Storage;

use super::{Item, Picture, Play, Source};
use crate::library::{self, Kind};

pub struct Local {
    /// Where the top is: the folder films are usually kept in. Above it is reached by going
    /// up, all the way to the root -- what may be read is the file system's to say.
    pub top: PathBuf,
    pub label: String,
    /// The storage service, for a remote's film: found (and started if need be) when one is
    /// first played.
    storage: OnceLock<Storage>,
}

/// A remote's film, `remote:path`: not an address of any kind, whose scheme (`rtsp:`) is no
/// remote's name.
fn remote_place(text: &str) -> Option<(String, String)> {
    spatiand_storage::virtual_place(text).filter(|_| !text.contains("://"))
}

impl Local {
    pub fn new(top: PathBuf) -> Local {
        Local { top, label: spatiand_app::ui::look::this_device().to_string(), storage: OnceLock::new() }
    }

    /// The film asked for on the command line: a file of this machine's if there is one by that
    /// name; else a remote's, `remote:path`, which SpatiShelf hands SpatiReel as it hands
    /// SpatiLoupe one -- its address, which has the storage service's token in it, is asked for
    /// when it is played ([`Source::play`]), never put on a command line that any program of the
    /// machine may read; else an address, played as it is (what SpatiShelf gave before).
    pub fn asked(path: &Path) -> Item {
        if path.exists() {
            return Local::item(path);
        }
        let text = path.to_string_lossy().into_owned();
        if let Some((_, inside)) = remote_place(&text).filter(|(_, inside)| !inside.is_empty()) {
            let name = inside.rsplit('/').next().unwrap_or(&inside).to_string();
            return Item { key: text, title: library::title(&name), name, path: None, ..Item::default() };
        }
        // Named by the last name of its path, its escapes undone and without its query: by
        // the address's last part as a file's name, "My%20Film%203D%20HSBS" was the film's title
        // and what its layout was read from, and nothing it says was found in it. One with no name
        // in it, by its server, without what lets in: the name is shown and logged.
        let name = spatiand_media::named(&text).unwrap_or_else(|| spatiand_media::shown(&text));
        Item { key: text, title: library::title(&name), name, path: None, ..Item::default() }
    }

    /// The storage service, found once.
    fn storage(&self) -> Result<&Storage, String> {
        if let Some(storage) = self.storage.get() {
            return Ok(storage);
        }
        let found = Storage::connect()?;
        Ok(self.storage.get_or_init(|| found))
    }

    pub fn item(path: &Path) -> Item {
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        Item { key: path.to_string_lossy().into_owned(), title: library::title(&name), name, path: Some(path.to_path_buf()), ..Item::default() }
    }

    /// Where an item of this machine's is.
    fn path_of(item: &Item) -> PathBuf {
        item.path.clone().unwrap_or_else(|| PathBuf::from(&item.key))
    }
}

impl Source for Local {
    fn label(&self) -> String {
        self.label.clone()
    }

    fn list(&self, folder: Option<&Item>) -> Result<Vec<Item>, String> {
        let path = folder.map_or(self.top.clone(), Local::path_of);
        std::fs::read_dir(&path).map_err(|e| format!("{} cannot be opened: {e}", path.display()))?;
        Ok(library::list(&path)
            .into_iter()
            .map(|entry| {
                let folder = entry.kind == Kind::Folder;
                Item {
                    key: entry.path.to_string_lossy().into_owned(),
                    title: if folder { entry.name.clone() } else { library::title(&entry.name) },
                    detail: if folder { Some("Folder".into()) } else { library::told_by_name(&entry.name) },
                    folder,
                    // A film's tile is the cover it carries, or a frame of it where it carries
                    // none (`picture`): a poster or as wide as films are, which is not known
                    // until it has come -- the folder's shape follows what comes.
                    aspect: None,
                    pictured: !folder && !entry.name.to_lowercase().ends_with(".strm"),
                    name: entry.name,
                    path: Some(entry.path),
                    ..Item::default()
                }
            })
            .collect())
    }

    /// The cover the film carries -- a Matroska file's attached `cover.jpg`, an MP4's `covr` --
    /// and a frame of it where it carries none: what SpatiShelf's tile of it is too
    /// (`spatiand_media::cover::tile`). No picture beside the film (a `poster.jpg`) is looked for.
    fn picture(&self, item: &Item) -> Option<Picture> {
        spatiand_media::cover::tile_file(&Local::path_of(item), 480).map(Picture::Pixels)
    }

    fn play(&self, item: &Item) -> Result<Play, String> {
        // A remote's film: by the storage service's address of it, asked for now -- of the service
        // that is there now, started anew if the one found before has ended.
        if item.path.is_none() {
            if let Some((remote, inside)) = remote_place(&item.key) {
                return Ok(Play { url: self.storage()?.standing().url(&remote, &inside), options: Vec::new(), path: None });
            }
        }
        let path = Local::path_of(item);
        // A `.strm` says where the film is: an address, played as it is.
        Ok(match library::pointed_to(&path) {
            Some(url) => Play { url, options: Vec::new(), path: None },
            None => Play { url: path.to_string_lossy().into_owned(), options: Vec::new(), path: Some(path) },
        })
    }

    /// The folder a file is in. An address played as it is (no file) is in none.
    fn folder_of(&self, item: &Item) -> Option<Item> {
        let path = Local::path_of(item);
        let folder = path.parent().filter(|_| path.is_file()).filter(|folder| folder.is_dir())?;
        Some(Item { folder: true, ..Local::item(folder) })
    }

    // Where this machine's films were left is not kept: `watching` and `unfinished` are the
    // trait's own, which do nothing.
}

// Linux's and Android's: a Mac's file system takes no name that is not UTF-8.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// A name that is not UTF-8 (Latin-1's "é", as an old card or a copied disc has it): listed,
    /// and what is played is the file itself, not its name made text.
    #[test]
    fn a_film_whose_name_is_not_utf8_is_played_by_its_own_name() {
        use std::os::unix::ffi::OsStrExt;
        let dir = std::env::temp_dir().join(format!("spatireel-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let name = std::ffi::OsStr::from_bytes(b"Caf\xe9.mkv");
        std::fs::write(dir.join(name), b"").unwrap();
        let local = Local::new(dir.clone());
        let items = local.list(None).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Caf\u{fffd}");
        let play = local.play(&items[0]).unwrap();
        let path = play.path.expect("the file's own name");
        assert!(path.exists() && path.file_name() == Some(name));
        // Not a name made text, which is the name of nothing.
        assert!(!std::path::Path::new(&play.url).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod asked_tests {
    use super::*;

    /// An address with no name in it -- a camera's, a stream at a server's root -- is called by
    /// its server, without the password or the key in it: its title is on the window, in the log
    /// and in what the assistant is told.
    #[test]
    fn a_nameless_address_is_called_by_its_server_and_not_by_its_password() {
        for (given, title) in [("rtsp://ann:s3cret@192.168.1.9:554", "rtsp://192.168.1.9:554"), ("http://127.0.0.1:8200/?token=s3cret", "http://127.0.0.1:8200/"), ("rtsp://ann:s3cret@192.168.1.9/", "rtsp://192.168.1.9/")] {
            let item = Local::asked(Path::new(given));
            assert_eq!((item.title.as_str(), item.name.as_str()), (title, title));
            // Played by the whole of it, all the same.
            assert_eq!(Local::new(std::env::temp_dir()).play(&item).unwrap().url, given);
        }
    }

    /// A remote's film, as SpatiShelf hands it over: named by its path, and played from the
    /// storage service's address of it, asked for only then -- the token is in that address and
    /// in nothing SpatiReel was started with. An address, as SpatiShelf gave one before, is still
    /// played as it is; and a file of this machine's whose name looks like a remote's is a file.
    #[test]
    fn a_remotes_film_is_asked_of_the_storage_service_when_it_is_played() {
        let local = Local::new(std::env::temp_dir());
        let _ = local.storage.set(Storage::at(47731, "0123abcd"));
        let item = Local::asked(Path::new("Films:Movies/My Film 3D HSBS.mkv"));
        assert_eq!((item.key.as_str(), item.name.as_str(), item.title.as_str(), item.path.as_ref()), ("Films:Movies/My Film 3D HSBS.mkv", "My Film 3D HSBS.mkv", "My Film 3D HSBS", None));
        let play = local.play(&item).unwrap();
        assert_eq!(play.url, "http://spatiand:0123abcd@127.0.0.1:47731/dav/Films/Movies/My%20Film%203D%20HSBS.mkv");
        assert!(play.path.is_none());

        let address = Local::asked(Path::new("http://127.0.0.1:8200/MediaItems/1.mkv"));
        assert_eq!(address.key, "http://127.0.0.1:8200/MediaItems/1.mkv");
        assert_eq!(local.play(&address).unwrap().url, "http://127.0.0.1:8200/MediaItems/1.mkv");
        // An address, as SpatiShelf gave the storage service's: named by its file, escapes undone
        // and its query left out -- which is what says it is a 3D film.
        let given = "http://spatiand:0123abcd@127.0.0.1:47731/dav/Films/My%20Film%203D%20HSBS.mkv?token=0123abcd";
        let address = Local::asked(Path::new(given));
        assert_eq!((address.key.as_str(), address.name.as_str(), address.title.as_str()), (given, "My Film 3D HSBS.mkv", "My Film 3D HSBS"));
        assert_eq!(library::told_by_name(&address.name).as_deref(), Some("3D"));

        let dir = std::env::temp_dir().join(format!("spatireel-asked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Films:Movies.mkv");
        std::fs::write(&file, b"").unwrap();
        let mine = Local::asked(&file);
        assert_eq!(mine.path.as_deref(), Some(file.as_path()));
        assert_eq!(local.play(&mine).unwrap().path.as_deref(), Some(file.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
