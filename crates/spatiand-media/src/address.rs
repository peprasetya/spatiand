//! A film's address as it may be shown.
//!
//! The address a film is fetched from may carry what lets its fetcher in: the storage service's
//! token as its user name and password (`http://spatiand:<token>@127.0.0.1:<port>/dav/...`), a
//! server's key in its query (`?api_key=`, `?token=`), a Vibrefy session's number as a folder of
//! its path (`/stream/<session>/Films/a.mkv`). A log line or an error on the screen is read by
//! more than the player: the apps' log is a file anyone with the wearer's files may read.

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
    /// three, nor the error a film that will not open is told to the wearer with -- the server,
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
}
