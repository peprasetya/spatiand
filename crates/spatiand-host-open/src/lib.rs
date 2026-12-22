//! **What an application on a host opens a link with**, so that the link opens in SpatiMesh on the
//! device in use rather than in the host's own browser.
//!
//! The owner, 2026-12-22: "when an app offer to open a link, instead using default browser on the
//! host, send the link to the running spatiand and open in spatimesh on device".
//!
//! `spatiand-host` hands every application it starts this program three ways (its `links`):
//!
//! * as `xdg-open`, by a folder of the host's first on `PATH` that holds a link named so to this
//!   program -- how Electron, Chromium, Qt outside KDE, Wine and most scripts open a link;
//! * as `$BROWSER`, which Python's `webbrowser` and many scripts read first;
//! * as the `Exec` of an entry that stands in for the machine's default browser, by its desktop file
//!   id, in a folder of the host's first in `XDG_DATA_DIRS` -- how GIO (GTK, GNOME, Firefox,
//!   Java's `Desktop.browse`) opens one: it starts the default handler's entry itself and never
//!   asks `xdg-open`. That entry is also how the browser itself is started, and how a file is opened
//!   with it: its own command is given too ([`ELSE`]), and is run for anything but a link.
//!
//! **Asked to open one address of the web**, it asks the running host over its control socket
//! (`link <app> <url>`, answered `sent` or `here <why>`) and is done if the host sent it. **Anything
//! else** -- the host keeps the link (no device attached, one that opens no links, a sign-in's way
//! back to this machine, too many at once), no host answers in [`PATIENCE`], or what it was asked
//! is not one address of the web (a file, `mailto:`, `--version`) -- goes to the machine's own
//! opener exactly as it was asked: the next `xdg-open` on `PATH` that is not this program, with
//! `PATH`, `BROWSER` and `XDG_DATA_DIRS` put back to what they were ([`restore`]), and a mark
//! ([`var::TURN`]) that stops it coming back here for ever: a real `xdg-open` reads `$BROWSER`, and
//! in a GNOME session asks GIO, which would find the stand-in entry again.
//!
//! Only the standard library, so that it starts on any machine whatever the host itself needs.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The program's file name, as the host looks for it beside its own.
pub const PROGRAM: &str = "spatiand-host-open";

/// What the host tells an application, for this program to read. One list for both, here.
pub mod var {
    /// The host's control socket.
    pub const SOCKET: &str = "SPATIAND_LINKS_SOCKET";
    /// The catalogue id of the application, for the host's log.
    pub const APP: &str = "SPATIAND_LINKS_APP";
    /// The host's folder at the front of `PATH`, holding `xdg-open`.
    pub const BIN: &str = "SPATIAND_LINKS_BIN";
    /// The host's folder at the front of `XDG_DATA_DIRS`, holding the stand-in for the default
    /// browser's entry.
    pub const SHARE: &str = "SPATIAND_LINKS_SHARE";
    /// What `BROWSER` was before the host set it to this program; absent if it was not set.
    pub const BROWSER_WAS: &str = "SPATIAND_LINKS_BROWSER_WAS";
    /// What `XDG_DATA_DIRS` was before the host put its folder first; absent if it was not set.
    pub const DATA_DIRS_WAS: &str = "SPATIAND_LINKS_DATA_DIRS_WAS";
    /// How many times this program has handed something on to the machine's own opener in this
    /// chain: set on what it hands on, so that coming back here it neither asks the host again nor
    /// goes round for ever. The host goes by it too, for what comes round by the desktop portal.
    pub const TURN: &str = "SPATIAND_LINKS_TURN";
    /// `here`: the links of this application, and of whatever it starts, open on this computer.
    /// Said in a catalogue entry's environment, the host gives the application none of this.
    pub const LINKS: &str = "SPATIAND_LINKS";
    /// Every variable of the host's for this, which the machine's own opener is not given.
    pub const ALL: [&str; 6] = [SOCKET, APP, BIN, SHARE, BROWSER_WAS, DATA_DIRS_WAS];
}

/// An environment, whole: this program's own, or the one the host started an application with.
pub type Env = BTreeMap<OsString, OsString>;

/// How long the host is waited for: it answers in a turn of its loop, a few milliseconds.
pub const PATIENCE: Duration = Duration::from_millis(1500);

/// How many times something handed on may come back here before this program gives up.
pub const TURNS: u32 = 3;

/// The longest argument the host is asked about. The host keeps anything longer than a link it
/// sends (2048 bytes) anyway; past this it is not even asked.
pub const LONGEST_ASKED: usize = 64 * 1024;

/// What this program was asked to open.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    /// One address of the web: for the host to decide.
    Link(String),
    /// Anything else: for the machine's own opener, as it was.
    Other,
}

/// What the arguments ask for: [`Asked::Link`] only for exactly one argument that is an address of
/// the web with nothing in it a line of the control socket could not carry. The host holds it to
/// its own, stricter rule; this only decides whether to ask.
pub fn asked(args: &[OsString]) -> Asked {
    let [only] = args else { return Asked::Other };
    let Some(text) = only.to_str() else { return Asked::Other };
    let lower = text.get(..8).unwrap_or(text).to_ascii_lowercase();
    let web = lower.starts_with("https://") || lower.starts_with("http://");
    if web && text.len() <= LONGEST_ASKED && !text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        Asked::Link(text.to_string())
    } else {
        Asked::Other
    }
}

/// First of the arguments the stand-in's entry gives this program: the default browser's own
/// command follows, as its own entry has it.
pub const ELSE: &str = "--else";

/// What the stand-in's entry was started for.
#[derive(Debug, PartialEq, Eq)]
pub enum StandIn {
    /// One address of the web: asked about as ever.
    Link(OsString),
    /// The browser itself, by its own command: started with nothing, or given a file ("Open with").
    Browser(Vec<OsString>),
}

/// What the arguments ask for where the stand-in's entry gave them ([`ELSE`]); `None` where it did
/// not, and this program is `xdg-open` or `$BROWSER`.
pub fn stand_in(args: &[OsString]) -> Option<StandIn> {
    let (_, command) = args.split_first().filter(|(first, _)| *first == ELSE)?;
    let (_, given) = command.split_first()?;
    let mut links = given.iter().filter(|arg| matches!(asked(std::slice::from_ref(*arg)), Asked::Link(_)));
    Some(match (links.next(), links.next()) {
        (Some(link), None) => StandIn::Link(link.clone()),
        _ => StandIn::Browser(command.to_vec()),
    })
}

/// How many times this chain has been handed on already ([`var::TURN`]).
pub fn turn(env: &Env) -> u32 {
    env.get(OsStr::new(var::TURN)).and_then(|t| t.to_str()).and_then(|t| t.parse().ok()).unwrap_or(0)
}

/// Whether it has come back here often enough: it is not handed on again.
pub fn gives_up(env: &Env) -> bool {
    turn(env) >= TURNS
}

/// Whether the host may be asked: the first time round, with its socket named, and not for an
/// application that keeps its links here.
pub fn may_ask(env: &Env) -> bool {
    turn(env) == 0
        && env.get(OsStr::new(var::LINKS)).is_none_or(|v| v != "here")
        && env.get(OsStr::new(var::SOCKET)).is_some_and(|s| !s.is_empty())
}

/// What the host answered.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    /// It went to the device.
    Sent,
    /// It opens here, and why.
    Here(String),
}

/// Ask the host at `socket` whether it sends `url` to the device: `link <app> <url>`, one line, and
/// one line back. An error is no host to answer: none listening, or none in `patience`.
pub fn ask_host(socket: &Path, app: &str, url: &str, patience: Duration) -> std::io::Result<Answer> {
    let deadline = Instant::now() + patience;
    let stream = std::os::unix::net::UnixStream::connect(socket)?;
    stream.set_write_timeout(Some(patience))?;
    // The application's id is only for the host's log; nothing in it may end the line early.
    let app: String = app.chars().map(|c| if c.is_whitespace() || c.is_control() { '_' } else { c }).collect();
    let app = if app.is_empty() { "?".to_string() } else { app };
    (&stream).write_all(format!("link {app} {url}\n").as_bytes())?;
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "the host did not answer in time"));
        }
        stream.set_read_timeout(Some(left))?;
        match reader.read_line(&mut line) {
            Ok(0) => return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the host hung up without an answer")),
            Ok(_) if line.ends_with('\n') => break,
            Ok(_) => continue,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "the host did not answer in time"))
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    let line = line.trim_end();
    Ok(match line.split_once(' ').unwrap_or((line, "")) {
        ("sent", _) => Answer::Sent,
        ("here", why) => Answer::Here(why.to_string()),
        // A host built before links: it does not know the word and says nothing, or something else.
        _ => Answer::Here(format!("the host answered {line:?}")),
    })
}

/// The environment as it was before the host put this program in it, for the machine's own
/// opener: the host's folder taken out of `PATH` and `XDG_DATA_DIRS`, `BROWSER` put back where it
/// is this program, the host's variables taken away, and the turn counted ([`var::TURN`]).
///
/// `me` is this program's own path, as `current_exe` gives it. Where the application changed one
/// of these itself, only the host's part of it is taken out.
pub fn restore(env: &mut Env, me: &Path) {
    let get = |env: &Env, key: &str| env.get(OsStr::new(key)).cloned();
    let turn = turn(env);
    let bin = get(env, var::BIN).filter(|b| !b.is_empty());
    let share = get(env, var::SHARE).filter(|s| !s.is_empty());
    let browser_was = get(env, var::BROWSER_WAS);
    let data_was = get(env, var::DATA_DIRS_WAS);

    if let (Some(bin), Some(path)) = (&bin, get(env, "PATH")) {
        let kept: Vec<PathBuf> = std::env::split_paths(&path).filter(|dir| !same_folder(dir, Path::new(bin))).collect();
        if let Ok(joined) = std::env::join_paths(kept) {
            env.insert("PATH".into(), joined);
        }
    }
    if let Some(browser) = get(env, "BROWSER") {
        let ours = browser.as_bytes().split(|b| *b == b':').any(|one| is_me(Path::new(OsStr::from_bytes(one)), me));
        if ours {
            match browser_was {
                Some(was) => env.insert("BROWSER".into(), was),
                None => env.remove(OsStr::new("BROWSER")),
            };
        }
    }
    if let (Some(share), Some(dirs)) = (&share, get(env, "XDG_DATA_DIRS")) {
        let as_set = data_was.as_ref().map(|was| {
            let mut v = share.clone();
            v.push(":");
            v.push(was);
            v
        });
        if data_was.is_some() && as_set.as_ref() == Some(&dirs) {
            env.insert("XDG_DATA_DIRS".into(), data_was.clone().unwrap());
        } else {
            let kept: Vec<&[u8]> =
                dirs.as_bytes().split(|b| *b == b':').filter(|d| !d.is_empty() && !same_folder(Path::new(OsStr::from_bytes(d)), Path::new(share))).collect();
            if kept.is_empty() || (data_was.is_none() && kept == [b"/usr/local/share".as_slice(), b"/usr/share".as_slice()]) {
                // As it was: not set, which means these two.
                env.remove(OsStr::new("XDG_DATA_DIRS"));
            } else {
                env.insert("XDG_DATA_DIRS".into(), OsString::from(OsStr::from_bytes(&kept.join(&b':'))));
            }
        }
    }
    for key in var::ALL {
        env.remove(OsStr::new(key));
    }
    env.insert(var::TURN.into(), turn.saturating_add(1).to_string().into());
}

/// Whether two folders are one, as written or by where they really are.
fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// Whether `program` is this program: by its real path, so that the link named `xdg-open` in the
/// host's folder is known for what it is.
pub fn is_me(program: &Path, me: &Path) -> bool {
    if program.as_os_str().is_empty() {
        return false;
    }
    match (program.canonicalize(), me.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => program == me,
    }
}

/// The machine's own opener: the first `xdg-open` on `path` that can be run and is not this
/// program.
pub fn real_opener(path: &OsStr, me: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join("xdg-open"))
        .find(|candidate| {
            std::fs::metadata(candidate).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0) && !is_me(candidate, me)
        })
}

/// What this computer opens a thing with, when this program does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum With {
    /// Its own `xdg-open`.
    Opener(PathBuf),
    /// It has none: what `BROWSER` was, as `xdg-open` itself would have used it
    /// ([`browser_commands`]).
    Browser(String),
}

/// What there is to open a thing with here, for an application in `env` as the host left it: what
/// this program hands on to, and what the host asks before it says that a link was opened here.
/// `None`: nothing.
pub fn opens_with(env: &Env, me: &Path) -> Option<With> {
    let mut was = env.clone();
    restore(&mut was, me);
    let path = was.get(OsStr::new("PATH")).cloned().unwrap_or_default();
    if let Some(real) = real_opener(&path, me) {
        return Some(With::Opener(real));
    }
    let browser = env.get(OsStr::new(var::BROWSER_WAS)).and_then(|b| b.to_str()).filter(|b| !b.trim().is_empty())?;
    Some(With::Browser(browser.to_string()))
}

/// `BROWSER` as `xdg-open` reads it: browsers separated by `:`, each a command whose `%s` is the
/// address, or that is given the address after it. What to run for each, in order.
pub fn browser_commands(browser: &str, argument: &str) -> Vec<Vec<String>> {
    browser
        .split(':')
        .filter(|one| !one.trim().is_empty())
        .map(|one| {
            let words: Vec<String> = one.split_whitespace().map(str::to_string).collect();
            if one.contains("%s") {
                words.into_iter().map(|w| w.replace("%s", argument)).collect()
            } else {
                let mut words = words;
                words.push(argument.to_string());
                words
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<OsString, OsString> {
        pairs.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect()
    }

    fn get(env: &BTreeMap<OsString, OsString>, key: &str) -> Option<String> {
        env.get(OsStr::new(key)).map(|v| v.to_string_lossy().into_owned())
    }

    #[test]
    fn what_there_is_to_open_a_thing_with_is_the_next_opener_or_what_browser_was() {
        let dir = folder("with");
        let me = dir.join(PROGRAM);
        program(&me);
        let ours = dir.join("ours");
        let real = dir.join("real");
        for d in [&ours, &real] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::os::unix::fs::symlink(&me, ours.join("xdg-open")).unwrap();
        program(&real.join("xdg-open"));
        let (ours, real) = (ours.to_str().unwrap(), real.to_str().unwrap());
        let both = env(&[("PATH", &format!("{ours}:{real}")), (var::BIN, ours), (var::BROWSER_WAS, "firefox")]);
        assert_eq!(opens_with(&both, &me), Some(With::Opener(Path::new(real).join("xdg-open"))));
        // No xdg-open but this program: what BROWSER was, or nothing at all.
        let alone = env(&[("PATH", ours), (var::BIN, ours), (var::BROWSER_WAS, "firefox")]);
        assert_eq!(opens_with(&alone, &me), Some(With::Browser("firefox".into())));
        assert_eq!(opens_with(&env(&[("PATH", ours), (var::BIN, ours), (var::BROWSER_WAS, " ")]), &me), None);
        assert_eq!(opens_with(&env(&[("PATH", ours), (var::BIN, ours)]), &me), None);
        assert_eq!(opens_with(&env(&[]), &me), None);
        // Asking changes nothing: it is the application's environment still.
        assert_eq!(get(&both, "PATH"), Some(format!("{ours}:{real}")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder of the test's own: in `TMPDIR` (on deepmagpie the share, not /tmp's memory), or
    /// for a socket, which a network folder cannot hold, in the runtime folder.
    fn folder(name: &str) -> PathBuf {
        let base = match name {
            "ask" => std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir),
            _ => std::env::temp_dir(),
        };
        let dir = base.join(format!("spatiand-host-open-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn program(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn only_one_address_of_the_web_is_asked_about() {
        assert_eq!(asked(&os(&["https://example.com/a?b=c#d"])), Asked::Link("https://example.com/a?b=c#d".into()));
        assert_eq!(asked(&os(&["http://localhost:8123/x"])), Asked::Link("http://localhost:8123/x".into()));
        // The host decides about a scheme in capitals; it is asked.
        assert_eq!(asked(&os(&["HTTPS://EXAMPLE.COM/"])), Asked::Link("HTTPS://EXAMPLE.COM/".into()));
        for other in [
            vec!["mailto:someone@example.com"],
            vec!["/home/buddy/a file.txt"],
            vec!["file:///home/buddy/page.html"],
            vec!["claude://login"],
            vec!["--version"],
            vec!["--help"],
            vec![],
            vec!["https://a.example/", "https://b.example/"],
            vec!["--new-window", "https://a.example/"],
            vec!["https://a.example/ b"],
            vec!["https://a.example/\nlist"],
            vec!["example.com"],
        ] {
            assert_eq!(asked(&os(&other)), Asked::Other, "{other:?}");
        }
        let long = format!("https://example.com/{}", "a".repeat(LONGEST_ASKED));
        assert_eq!(asked(&[OsString::from(long)]), Asked::Other);
        // Not UTF-8: not one the host could be asked about on a line of text.
        assert_eq!(asked(&[OsString::from(OsStr::from_bytes(b"https://a.example/\xff"))]), Asked::Other);
    }

    #[test]
    fn the_stand_ins_entry_is_asked_for_a_link_or_for_the_browser_itself() {
        let link = "https://a.example/?b=c";
        for (args, wanted) in [
            (vec!["--else", "/opt/firefox/firefox", link], Some(StandIn::Link(link.into()))),
            (vec!["--else", "flatpak", "run", "org.a.B", "@@u", link, "@@"], Some(StandIn::Link(link.into()))),
            (vec!["--else", "/opt/firefox/firefox"], Some(StandIn::Browser(os(&["/opt/firefox/firefox"])))),
            (vec!["--else", "/opt/firefox/firefox", "file:///a%20b.pdf"], Some(StandIn::Browser(os(&["/opt/firefox/firefox", "file:///a%20b.pdf"])))),
            // As xdg-open, or as $BROWSER: not by the entry.
            (vec![link], None),
            (vec!["--else"], None),
            (vec![], None),
        ] {
            assert_eq!(stand_in(&os(&args)), wanted, "{args:?}");
        }
    }

    #[test]
    fn the_host_is_asked_only_the_first_time_round_and_not_for_an_application_that_keeps_its_links() {
        let asked_for = env(&[(var::SOCKET, "/run/user/1000/spatiand-host/control"), (var::APP, "claude")]);
        assert!(may_ask(&asked_for));
        let mut again = asked_for.clone();
        again.insert(var::TURN.into(), "1".into());
        assert!(!may_ask(&again), "come back from the machine's own opener: not asked again");
        let mut here = asked_for.clone();
        here.insert(var::LINKS.into(), "here".into());
        assert!(!may_ask(&here));
        assert!(!may_ask(&env(&[])), "no host named");
    }

    #[test]
    fn what_is_handed_on_has_the_environment_as_it_was() {
        let dir = folder("restore");
        let me = dir.join(PROGRAM);
        program(&me);
        let bin = dir.join("links/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(&me, bin.join("xdg-open")).unwrap();
        let share = dir.join("links/share");
        let me_s = me.to_str().unwrap();
        let bin_s = bin.to_str().unwrap();
        let share_s = share.to_str().unwrap();

        // As the host left it, for an application whose BROWSER and XDG_DATA_DIRS were set.
        let mut e = env(&[
            ("PATH", &format!("{bin_s}:/usr/local/bin:/usr/bin")),
            ("BROWSER", me_s),
            (var::BROWSER_WAS, "firefox"),
            ("XDG_DATA_DIRS", &format!("{share_s}:/opt/share:/usr/share")),
            (var::DATA_DIRS_WAS, "/opt/share:/usr/share"),
            (var::SOCKET, "/run/user/1000/spatiand-host/control"),
            (var::APP, "claude"),
            (var::BIN, bin_s),
            (var::SHARE, share_s),
            ("HOME", "/home/buddy"),
        ]);
        restore(&mut e, &me);
        assert_eq!(get(&e, "PATH").as_deref(), Some("/usr/local/bin:/usr/bin"));
        assert_eq!(get(&e, "BROWSER").as_deref(), Some("firefox"));
        assert_eq!(get(&e, "XDG_DATA_DIRS").as_deref(), Some("/opt/share:/usr/share"));
        assert_eq!(get(&e, var::TURN).as_deref(), Some("1"));
        assert_eq!(get(&e, "HOME").as_deref(), Some("/home/buddy"), "nothing else is touched");
        for key in var::ALL {
            assert_eq!(get(&e, key), None, "{key}");
        }

        // For one whose BROWSER and XDG_DATA_DIRS were not set: not set again.
        let mut e = env(&[
            ("PATH", &format!("{bin_s}:/usr/bin")),
            ("BROWSER", me_s),
            ("XDG_DATA_DIRS", &format!("{share_s}:/usr/local/share:/usr/share")),
            (var::BIN, bin_s),
            (var::SHARE, share_s),
        ]);
        restore(&mut e, &me);
        assert_eq!(get(&e, "BROWSER"), None);
        assert_eq!(get(&e, "XDG_DATA_DIRS"), None);
        assert_eq!(get(&e, "PATH").as_deref(), Some("/usr/bin"));

        // An application that changed them itself keeps its change; only the host's part goes.
        // BROWSER it set to something else is its own.
        let mut e = env(&[
            ("PATH", &format!("/app/bin:{bin_s}:/usr/bin:{bin_s}")),
            ("BROWSER", "elinks"),
            (var::BROWSER_WAS, "firefox"),
            ("XDG_DATA_DIRS", &format!("/app/share:{share_s}:/usr/share")),
            (var::DATA_DIRS_WAS, "/usr/share"),
            (var::BIN, bin_s),
            (var::SHARE, share_s),
        ]);
        restore(&mut e, &me);
        assert_eq!(get(&e, "PATH").as_deref(), Some("/app/bin:/usr/bin"));
        assert_eq!(get(&e, "BROWSER").as_deref(), Some("elinks"));
        assert_eq!(get(&e, "XDG_DATA_DIRS").as_deref(), Some("/app/share:/usr/share"));

        // Each time round counts, and the third is the last.
        let mut e = env(&[(var::TURN, "2")]);
        assert!(!gives_up(&e) && !gives_up(&env(&[])));
        restore(&mut e, &me);
        assert_eq!(turn(&e), 3);
        assert!(gives_up(&e));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_machines_own_opener_is_the_next_xdg_open_that_is_not_this_program() {
        let dir = folder("real");
        let me = dir.join(PROGRAM);
        program(&me);
        let ours = dir.join("ours");
        let empty = dir.join("empty");
        let not_runnable = dir.join("not-runnable");
        let real = dir.join("real");
        for d in [&ours, &empty, &not_runnable, &real] {
            std::fs::create_dir_all(d).unwrap();
        }
        // The host's folder: a link to this program, by another name.
        std::os::unix::fs::symlink(&me, ours.join("xdg-open")).unwrap();
        std::fs::write(not_runnable.join("xdg-open"), "").unwrap();
        program(&real.join("xdg-open"));
        let path = std::env::join_paths([&ours, &empty, &not_runnable, &real]).unwrap();
        assert_eq!(real_opener(&path, &me), Some(real.join("xdg-open")));
        // A second link to this program further on is passed over too.
        let also = dir.join("also");
        std::fs::create_dir_all(&also).unwrap();
        std::os::unix::fs::symlink(ours.join("xdg-open"), also.join("xdg-open")).unwrap();
        let path = std::env::join_paths([&ours, &also, &real]).unwrap();
        assert_eq!(real_opener(&path, &me), Some(real.join("xdg-open")));
        // None but this program: none.
        let path = std::env::join_paths([&ours, &empty]).unwrap();
        assert_eq!(real_opener(&path, &me), None);
        assert!(is_me(&ours.join("xdg-open"), &me));
        assert!(!is_me(&real.join("xdg-open"), &me));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn browser_is_read_as_xdg_open_reads_it() {
        assert_eq!(browser_commands("firefox", "https://a.example/"), vec![vec!["firefox", "https://a.example/"]]);
        assert_eq!(
            browser_commands("firefox --new-tab %s:lynx", "https://a.example/"),
            vec![vec!["firefox", "--new-tab", "https://a.example/"], vec!["lynx", "https://a.example/"]]
        );
        assert!(browser_commands("", "x").is_empty());
    }

    #[test]
    fn a_host_is_asked_on_one_line_and_its_answer_read() {
        use std::os::unix::net::UnixListener;
        let dir = folder("ask");
        let socket = dir.join("control");
        let listener = UnixListener::bind(&socket).unwrap();
        let host = std::thread::spawn(move || {
            let mut heard = Vec::new();
            for answer in ["sent", "here no device is attached", ""] {
                let (stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                heard.push(line);
                if !answer.is_empty() {
                    (&stream).write_all(format!("{answer}\n").as_bytes()).unwrap();
                } else {
                    // A host that says nothing: the opener does not wait for ever.
                    std::thread::sleep(Duration::from_millis(600));
                }
            }
            heard
        });
        let url = "https://example.com/a?b=c";
        assert_eq!(ask_host(&socket, "claude desktop", url, PATIENCE).unwrap(), Answer::Sent);
        assert_eq!(ask_host(&socket, "claude", url, PATIENCE).unwrap(), Answer::Here("no device is attached".into()));
        let began = Instant::now();
        assert!(ask_host(&socket, "claude", url, Duration::from_millis(300)).is_err());
        assert!(began.elapsed() < Duration::from_millis(550), "{:?}", began.elapsed());
        let heard = host.join().unwrap();
        assert_eq!(heard[0], "link claude_desktop https://example.com/a?b=c\n");
        // No host at all: at once.
        drop(std::fs::remove_file(&socket));
        let began = Instant::now();
        assert!(ask_host(&socket, "claude", url, PATIENCE).is_err());
        assert!(began.elapsed() < Duration::from_millis(200));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
