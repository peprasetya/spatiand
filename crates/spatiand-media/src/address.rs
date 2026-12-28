//! A film's address as it may be shown.
//!
//! The address a film is fetched from may carry what lets its fetcher in: the storage service's
//! token as its user name and password (`http://spatiand:<token>@127.0.0.1:<port>/dav/...`), a
//! server's key in its query (`?api_key=`, `?token=`), a Vibrefy session's number as a folder of
//! its path (`/stream/<session>/Films/a.mkv`). A log line or an error on the screen is read by
//! more than the player: the apps' log is a file anyone with the buddy's files may read.

/// The commands whose next folder is a session's number: what `vibrefy_api::client` builds its
/// session-in-the-path addresses of (`session_url`), which a media engine fetches without a
/// cookie.
const SESSION_COMMANDS: [&str; 4] = ["stream", "subtitle", "subtitles", "medialist"];

/// **An address as a log line or an error shows it**: without a user name and password, a query
/// or a fragment, and with a session's number in its path (the folder after one of
/// `SESSION_COMMANDS`, when more of the path follows it) as "…". Its server and the rest of its
/// path are kept, which is what says which film it was. What is not an address -- a file's path
/// -- is shown as it is.
pub fn shown(address: &str) -> String {
    let Some((scheme, rest)) = address.split_once("://").filter(|(scheme, _)| is_scheme(scheme)) else {
        return address.to_string();
    };
    // The query and the fragment, and anything a broken address has after them, are not shown.
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let folders: Vec<&str> = path.split('/').collect();
    let path: Vec<&str> = folders
        .iter()
        .enumerate()
        .map(|(at, folder)| {
            let after_command = at > 0 && SESSION_COMMANDS.contains(&folders[at - 1]);
            if after_command && at + 1 < folders.len() { "\u{2026}" } else { folder }
        })
        .collect();
    format!("{scheme}://{host}{}", path.join("/"))
}

/// **A line with its addresses as [`shown`] shows them**: each from its scheme to the first
/// space, quote or bracket after it.
#[cfg_attr(not(feature = "engine"), allow(dead_code))]
pub(crate) fn line_shown(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find("://") {
        let from = rest[..at].rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))).map_or(0, |before| before + rest[before..].chars().next().map_or(1, char::len_utf8));
        let to = rest[at..].find(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '<' | '>')).map_or(rest.len(), |end| at + end);
        out.push_str(&rest[..from]);
        out.push_str(&shown(&rest[from..to]));
        rest = &rest[to..];
    }
    out + rest
}

/// **What the film at an address is called**: the last name of its path, its escapes undone
/// (`My%20Film%203D%20HSBS.mkv` is "My Film 3D HSBS.mkv", which says what the film is), without
/// the query, the fragment, or a user and password. `None` for what is not an address, or an
/// address with no name in its path.
pub fn named(address: &str) -> Option<String> {
    let (_, rest) = address.split_once("://").filter(|(scheme, _)| is_scheme(scheme))?;
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let path = &rest[rest.find('/')?..];
    let last = path.trim_end_matches('/').rsplit('/').next().filter(|name| !name.is_empty())?;
    Some(unescaped(last))
}

/// Percent-escapes undone: bytes, read as UTF-8 (what is not, as U+FFFD). A `%` not followed by
/// two hexadecimal digits is itself.
fn unescaped(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (bytes[at], bytes.get(at + 1).copied().and_then(hex), bytes.get(at + 2).copied().and_then(hex)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, _, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether `text` is the scheme of an address (RFC 3986: a letter, then letters, digits, `+`,
/// `-` and `.`), and so what comes before `://` makes an address and not a file's name.
fn is_scheme(text: &str) -> bool {
    text.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_shown_without_what_lets_its_fetcher_in() {
        // The storage service's token, as SpatiShelf and SpatiLoupe are given it.
        assert_eq!(shown("http://spatiand:0123abcd@127.0.0.1:47731/dav/My%20Drive/Films/a%20b.mkv"), "http://127.0.0.1:47731/dav/My%20Drive/Films/a%20b.mkv");
        // A key in the query, or a fragment.
        assert_eq!(shown("https://films.example.org/Videos/e1/stream?static=true&api_key=T0K"), "https://films.example.org/Videos/e1/stream");
        assert_eq!(shown("http://127.0.0.1:1/dav/a.mkv?token=0123#t=10"), "http://127.0.0.1:1/dav/a.mkv");
        // A Vibrefy session's number, in the folder after its command, wherever the server is.
        assert_eq!(shown("https://media.example.com/stream/6E3A9F1C/Movies/Ep%201.mp4"), "https://media.example.com/stream/\u{2026}/Movies/Ep%201.mp4");
        assert_eq!(shown("http://10.0.0.2:8080/vibrefy/subtitle/6E3A9F1C/Movies/Ep%201.mp4?track=2"), "http://10.0.0.2:8080/vibrefy/subtitle/\u{2026}/Movies/Ep%201.mp4");
        assert_eq!(shown("https://media.example.com/medialist/6E3A9F1C/"), "https://media.example.com/medialist/\u{2026}/");
        // A file called "stream" is a file, and so is anything after a folder of that name.
        assert_eq!(shown("http://192.168.1.4:8200/stream"), "http://192.168.1.4:8200/stream");
        assert_eq!(shown("http://192.168.1.4:8200/films/stream"), "http://192.168.1.4:8200/films/stream");
        // A user and password anywhere before the server, the server in any of its forms.
        assert_eq!(shown("rtsp://me:pa%40ss@[fe80::1]:554/live"), "rtsp://[fe80::1]:554/live");
        assert_eq!(shown("http://me@host"), "http://host");
        // What is not an address is as it is.
        for path in ["/home/me/Videos/a:b.mkv", "Films:Movies/a.mkv", "C:\\films\\a.mkv", ""] {
            assert_eq!(shown(path), path);
        }
    }

    #[test]
    fn a_line_is_shown_without_what_lets_in() {
        assert_eq!(line_shown("Opening 'http://u:p@h/stream/S1/a.ts?k=K' for reading\n"), "Opening 'http://h/stream/\u{2026}/a.ts' for reading\n");
        assert_eq!(line_shown("caf\u{e9}http://h/a?k=K and crypto+https://u@h/b#t"), "caf\u{e9}http://h/a and crypto+https://h/b");
        for plain in ["Failed to open segment 1 of playlist 0\n", "", "://", "a :// b", "'"] {
            assert_eq!(line_shown(plain), plain);
        }
    }

    #[test]
    fn a_film_at_an_address_is_called_by_its_files_name() {
        assert_eq!(named("http://spatiand:0123@127.0.0.1:47731/dav/Films/My%20Film%203D%20HSBS.mkv").as_deref(), Some("My Film 3D HSBS.mkv"));
        assert_eq!(named("https://h/Caf%C3%A9%20180.mp4?api_key=K#t=3").as_deref(), Some("Caf\u{e9} 180.mp4"));
        assert_eq!(named("http://h/films/Season%201/").as_deref(), Some("Season 1"));
        // A broken escape is itself; bytes that are not UTF-8 are marked.
        assert_eq!(named("http://h/100%25%zz%E9.mkv").as_deref(), Some("100%%zz\u{fffd}.mkv"));
        assert_eq!(named("http://h"), None);
        assert_eq!(named("http://h/"), None);
        assert_eq!(named("/home/me/a.mkv"), None);
    }

    /// What the log is told, for every line of it, by any test of this program.
    #[cfg(feature = "engine")]
    struct Heard(std::sync::Mutex<Vec<String>>);

    #[cfg(feature = "engine")]
    impl log::Log for Heard {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            self.0.lock().unwrap().push(record.args().to_string());
        }
        fn flush(&self) {}
    }

    /// A film on a server, as one is played with what lets the player in written into its address
    /// (the storage service's token as its user and password, a key in its query, a session's
    /// number in its path): nothing the player logs while it opens and plays it says any of the
    /// three, nor the error a film that will not open is told to the buddy with -- the server,
    /// and the film by its path, are what they say.
    #[cfg(feature = "engine")]
    #[test]
    fn nothing_the_player_logs_or_says_carries_the_key() {
        use std::io::{Read, Write};
        let Some(ffmpeg) = ["/usr/bin/ffmpeg", "/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"].iter().map(std::path::Path::new).find(|p| p.exists()) else {
            eprintln!("no ffmpeg program to make the film with: not tried");
            return;
        };
        static HEARD: Heard = Heard(std::sync::Mutex::new(Vec::new()));
        if log::set_logger(&HEARD).is_err() {
            eprintln!("the log is another's: not tried");
            return;
        }
        log::set_max_level(log::LevelFilter::Info);
        let dir = std::env::temp_dir().join(format!("spatiand-shown-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let film = dir.join("a.mkv");
        let made = std::process::Command::new(ffmpeg)
            .args(["-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=0x3366cc:s=64x36:r=5:d=2", "-c:v", "mpeg4"])
            .arg(&film)
            .status()
            .unwrap();
        assert!(made.success());
        let whole = std::sync::Arc::new(std::fs::read(&film).unwrap());
        // The film, in parts as asked for, at /stream/...; anything else is not there.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (Ok(mut stream), whole) = (stream, whole.clone()) else { continue };
                std::thread::spawn(move || {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if stream.read(&mut byte).unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8_lossy(&head).to_string();
                    let range = head.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("range: bytes=").map(str::to_string));
                    let (from, to) = range.and_then(|r| r.split_once('-').map(|(a, b)| (a.parse::<usize>().unwrap_or(0), b.parse::<usize>().unwrap_or(usize::MAX)))).unwrap_or((0, usize::MAX));
                    let to = to.min(whole.len() - 1);
                    let answer = if !head.starts_with("GET /stream/") {
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                    } else {
                        let mut out = format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{to}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", whole.len(), to + 1 - from).into_bytes();
                        out.extend_from_slice(&whole[from..=to]);
                        out
                    };
                    let _ = stream.write_all(&answer);
                });
            }
        });
        let keys = ["5ec2e7", "6E3A9F1C", "K3Y"];
        let address = |path: &str| format!("http://spatiand:5ec2e7@127.0.0.1:{port}{path}?api_key=K3Y");
        let player = crate::player::Player::open(&address("/stream/6E3A9F1C/Films/a.mkv")).expect("the film opens");
        assert_eq!(player.info().width, 64);
        drop(player);
        let refused = crate::player::Player::open(&address("/dav/Films/b.mkv")).err().expect("no such film");
        let heard = HEARD.0.lock().unwrap().clone();
        let _ = std::fs::remove_dir_all(&dir);
        let at = format!("http://127.0.0.1:{port}/stream/\u{2026}/Films/a.mkv");
        assert!(heard.iter().any(|line| line.starts_with(&format!("playing {at}: 64x36"))), "{heard:#?}");
        assert!(heard.iter().any(|line| line.starts_with(&format!("{at}: ")) && line.ends_with("MB, fetched ahead of reading")), "{heard:#?}");
        assert!(heard.iter().any(|line| line.starts_with(&format!("http://127.0.0.1:{port}/dav/Films/b.mkv: http status: 404"))), "{heard:#?}");
        for line in heard.iter().chain([&refused]) {
            assert!(!keys.iter().any(|key| line.contains(key)), "{line}");
        }
        assert!(refused.starts_with(&format!("could not open http://127.0.0.1:{port}/dav/Films/b.mkv: ")), "{refused}");
    }

    /// What FFmpeg writes itself carries no key either: it names, on the program's stderr -- the
    /// apps' log --, each part of a playlist it opens, with all that is in its address. Looked
    /// for in what a process of its own writes there.
    #[cfg(feature = "engine")]
    #[test]
    fn nothing_ffmpeg_writes_carries_the_key() {
        use crate::player::tests::{alone, play_playlist, playlist_server, Last};
        const ALONE: &str = "SPATIAND_TEST_FFMPEG_SAYS";
        if let Ok(address) = std::env::var(ALONE) {
            return play_playlist(&address);
        }
        let Some(port) = playlist_server(Last::Gone) else { return };
        let (ended, said) = alone("address::tests::nothing_ffmpeg_writes_carries_the_key", ALONE, &format!("http://spatiand:5ec2e7@127.0.0.1:{port}/stream/6E3A9F1C/list.m3u8?api_key=K3Y"));
        assert!(ended, "{said}");
        for key in ["5ec2e7", "6E3A9F1C", "K3Y"] {
            assert!(!said.contains(key), "{said}");
        }
        // What it says is still said.
        assert!(said.contains(&format!("Opening 'http://127.0.0.1:{port}/stream/\u{2026}/a.ts' for reading")), "{said}");
    }
}
