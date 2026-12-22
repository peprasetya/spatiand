//! **A link an application here asks to open goes to the device**, to open in SpatiMesh there --
//! not in this computer's own browser, as one more window streamed from here or on a screen
//! nobody is looking at.
//!
//! The owner, 2026-12-22: "spatiand-host.... when an app offer to open a link, instead using
//! default browser on the host, send the link to the running spatiand and open in spatimesh on
//! device".
//!
//! **How a link gets here.** Every application this host starts is given `spatiand-host-open` (the
//! opener, beside this program) three ways, by [`Links::environment`]: as `xdg-open`, first on its
//! `PATH`; as `$BROWSER`; and as the `Exec` of an entry that stands in for the machine's default
//! browser by its desktop file id, in a folder first in its `XDG_DATA_DIRS`, for GIO, which starts
//! the default browser's entry itself and never asks `xdg-open`. The opener asks this host over
//! the control socket (`link <app> <url>`), and the main loop asks [`Links::ask`].
//!
//! **What goes, and what stays** ([`decide`]). A link goes to the session only if all of these
//! hold; otherwise the opener hands it to this computer's own opener, as before:
//!
//! * a session is attached and said it opens links (`ClientMessage::Links`: it has SpatiMesh);
//! * it may cross (`spatiand_stream::control::link_may_cross`: http or https, at most 2048 bytes,
//!   nothing a command line would split) -- the session asks the same again;
//! * its own host is not this computer (`localhost`, `*.localhost`, 127.0.0.0/8, `::1`, 0.0.0.0, in
//!   any of the ways a browser writes them);
//! * none of its parameters is a way back to this computer: a loopback address of the web, or an
//!   address of any other scheme (`redirect_uri=http://localhost:PORT/...`,
//!   `redirect_uri=claude://...`, `com.example.app:/callback`) -- how a desktop application's
//!   sign-in comes back to it, which must end on the computer that asked;
//! * no more than [`SENT_AT_MOST`] went in the last [`SENT_WITHIN`]: an application gone wild keeps
//!   its links here rather than filling the device with tabs.
//!
//! **Not covered**: Flatpak and Snap applications, which ask the desktop's portal; a GIO
//! application whose default browser's entry is in `XDG_DATA_HOME`, which no folder of the host's
//! can stand in for (said once in the log); KDE's own applications in a KDE session, which ask
//! KIO; a sign-in whose way back the link does not show (the page opens `claude://...` later, on the
//! device). See `docs/remote.md`, "A link opened on a host".

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use spatiand_host_open::var;
use spatiand_stream::control::{link_may_cross, LINK_LONGEST};
use spatiand_stream::App;

/// How many links may go to the device in [`SENT_WITHIN`]. A person opens one at a time.
pub const SENT_AT_MOST: usize = 5;
pub const SENT_WITHIN: Duration = Duration::from_secs(10);

/// What `XDG_DATA_DIRS` means when it is not set.
const DEFAULT_DATA_DIRS: &str = "/usr/local/share:/usr/share";

/// The id of the entry written for GIO when this computer has no browser for a scheme at all: a
/// link from a GIO application then still reaches the device.
const NO_BROWSER_ID: &str = "spatiand-host-open.desktop";

/// The schemes whose default application is stood in for.
const SCHEMES: [&str; 2] = ["x-scheme-handler/https", "x-scheme-handler/http"];

/// Who is attached, as far as links go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    /// Nobody.
    Away,
    /// A session that has not said it opens links: no SpatiMesh on it, or built before them.
    Keeps,
    /// A session that said it opens links.
    Opens,
}

/// Why a link stays here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stays {
    NoSession,
    SessionKeeps,
    NotOfTheWeb,
    ThisComputer,
    /// One of its parameters, by name, is a way back to this computer.
    ComesBack(String),
    TooMany,
}

impl Stays {
    /// In words, for the opener (`here <why>`) and the log: one line, and never the link.
    pub fn why(&self) -> String {
        match self {
            Stays::NoSession => "no device is attached to this host".into(),
            Stays::SessionKeeps => "the device attached opens no links from here (no SpatiMesh on it, or a Spatiand from before links)".into(),
            Stays::NotOfTheWeb => {
                format!("it is not an address of the web that may be sent (http or https, at most {LINK_LONGEST} bytes, nothing a command line would split)")
            }
            Stays::ThisComputer => "its address is this computer's own".into(),
            Stays::ComesBack(key) => format!("its parameter {key:?} is a way back to this computer, as a sign-in's return is"),
            Stays::TooMany => format!("more than {SENT_AT_MOST} links were sent in {} seconds", SENT_WITHIN.as_secs()),
        }
    }
}

/// **Whether a link an application here asked to open goes to the device**, `sent_lately` being
/// how many went in the last [`SENT_WITHIN`]. See the top of this file.
pub fn decide(url: &str, session: Session, sent_lately: usize) -> Result<(), Stays> {
    match session {
        Session::Away => return Err(Stays::NoSession),
        Session::Keeps => return Err(Stays::SessionKeeps),
        Session::Opens => {}
    }
    if !link_may_cross(url) {
        return Err(Stays::NotOfTheWeb);
    }
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or_default();
    if is_this_computer(host_of(rest)) {
        return Err(Stays::ThisComputer);
    }
    if let Some(key) = comes_back(url) {
        return Err(Stays::ComesBack(key));
    }
    if sent_lately >= SENT_AT_MOST {
        return Err(Stays::TooMany);
    }
    Ok(())
}

/// The host of what follows `scheme://`: up to the path, the query or the fragment, without who
/// signs in (before an `@`) or the port; an IPv6 address with its brackets.
fn host_of(rest: &str) -> &str {
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    if host.starts_with('[') {
        return host.find(']').map_or(host, |end| &host[..=end]);
    }
    host.split(':').next().unwrap_or_default()
}

/// Whether a host, as written in a link, is this computer: as a browser reads it -- percent-decoded,
/// full-width letters and dots made plain, lower case, without a dot at the end; an IPv4 address in
/// any of the forms a browser takes (`127.1`, `0x7f000001`, `2130706433`, `0177.0.0.1`).
pub fn is_this_computer(host: &str) -> bool {
    let decoded = percent_decode(host);
    let plain: String = decoded
        .chars()
        .map(|c| match c {
            // Full-width ASCII, and the full stops a browser's IDNA takes for a dot.
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{3002}' | '\u{FF61}' => '.',
            _ => c,
        })
        .collect::<String>()
        .to_ascii_lowercase();
    let name = plain.trim_end_matches('.');
    if name == "localhost" || name.ends_with(".localhost") {
        return true;
    }
    let here_v4 = |ip: Ipv4Addr| ip.is_loopback() || ip.octets()[0] == 0;
    if let Some(inner) = name.strip_prefix('[').and_then(|n| n.strip_suffix(']')) {
        // Without a zone (`fe80::1%25eth0`).
        let inner = inner.split('%').next().unwrap_or(inner);
        return inner.parse::<Ipv6Addr>().is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified() || ip.to_ipv4().is_some_and(here_v4));
    }
    whatwg_ipv4(name).is_some_and(here_v4)
}

/// A host name read as an IPv4 address the way a browser reads one (the URL standard's IPv4
/// parser): up to four parts, each decimal, `0x` hexadecimal or `0` octal, the last filling what is
/// left. `None` for a name that is not one.
fn whatwg_ipv4(name: &str) -> Option<Ipv4Addr> {
    let parts: Vec<&str> = name.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let numbers: Vec<u64> = parts.iter().map(|p| ipv4_part(p)).collect::<Option<_>>()?;
    let (last, first) = numbers.split_last()?;
    if first.iter().any(|n| *n > 255) || *last >= 256u64.pow(5 - numbers.len() as u32) {
        return None;
    }
    let mut ip = *last;
    for (i, n) in first.iter().enumerate() {
        ip += n << (8 * (3 - i));
    }
    u32::try_from(ip).ok().map(Ipv4Addr::from)
}

fn ipv4_part(part: &str) -> Option<u64> {
    if part.is_empty() {
        return None;
    }
    let (digits, radix) = if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
        (hex, 16)
    } else if part.len() > 1 && part.starts_with('0') {
        (&part[1..], 8)
    } else {
        (part, 10)
    };
    if digits.is_empty() {
        return Some(0);
    }
    if digits.len() > 12 {
        return None;
    }
    u64::from_str_radix(digits, radix).ok()
}

/// `%XX` as the byte it is, the rest as it is, read as UTF-8 (what cannot be, replaced).
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(a), Some(b)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((a * 16 + b) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The name of a parameter of the link -- in its query or its fragment -- that is a way back to
/// this computer ([`returns_here`]), if one is: its value percent-decoded once, and again while that
/// changes it (three times at most), so that a way back carried inside another parameter's address
/// is found too.
fn comes_back(url: &str) -> Option<String> {
    let (main, fragment) = match url.split_once('#') {
        Some((main, fragment)) => (main, Some(fragment)),
        None => (url, None),
    };
    let query = main.split_once('?').map(|(_, query)| query);
    for piece in query.into_iter().chain(fragment).flat_map(|part| part.split(['&', ';'])) {
        if piece.is_empty() {
            continue;
        }
        let (key, value) = piece.split_once('=').unwrap_or(("", piece));
        let mut seen = value.to_string();
        for _ in 0..3 {
            let decoded = percent_decode(&seen);
            if returns_here(&decoded) {
                // Its name, as it can be said on one line.
                let key: String = percent_decode(key).chars().filter(|c| c.is_ascii_graphic() && *c != '"').take(40).collect();
                return Some(if key.is_empty() { "(unnamed)".into() } else { key });
            }
            if decoded == seen {
                break;
            }
            seen = decoded;
        }
    }
    None
}

/// Whether a parameter's value is, or holds, a way back to this computer: an address of the web
/// whose host is this computer, or an address of any other scheme (`scheme:/` or `scheme://`),
/// which is a program's on this computer -- the way a desktop application is handed its sign-in.
fn returns_here(value: &str) -> bool {
    let mut from = 0;
    while let Some(found) = value[from..].find(":/") {
        let colon = from + found;
        from = colon + 2;
        // The scheme: letters, digits, `+`, `-` and `.` before the colon, beginning with a letter.
        let start = value[..colon]
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            .last()
            .map_or(colon, |(i, _)| i);
        let scheme = value[start..colon].trim_start_matches(|c: char| !c.is_ascii_alphabetic());
        if scheme.is_empty() {
            continue;
        }
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            if is_this_computer(host_of(value[colon + 1..].trim_start_matches('/'))) {
                return true;
            }
        } else {
            return true;
        }
    }
    false
}

/// Links on this host: the opener, the folders it is handed in, and what has been sent lately.
pub struct Links {
    /// `spatiand-host-open`, beside this program.
    opener: PathBuf,
    /// First on an application's `PATH`: `xdg-open`, a link to the opener.
    bin: PathBuf,
    /// First in its `XDG_DATA_DIRS`: `applications/<the default browser's id>`, the stand-in.
    share: PathBuf,
    /// The control socket the opener asks.
    socket: PathBuf,
    sent: VecDeque<Instant>,
    /// What has been said in the log once, not to be said at every launch.
    said: HashSet<String>,
}

impl Links {
    /// Ready to hand applications the opener, or `None`, said once, where it is not beside this
    /// program: then every link opens here, as before.
    pub fn start(socket: &Path) -> Option<Links> {
        let opener = std::env::current_exe().ok()?.parent()?.join(spatiand_host_open::PROGRAM);
        if !opener.is_file() {
            log::warn!(
                "links: {} is not beside this program, so links the applications here open stay on this computer",
                spatiand_host_open::PROGRAM
            );
            return None;
        }
        let folder = socket.parent()?.join("links");
        match Links::at(opener, &folder, socket) {
            Ok(links) => {
                log::info!("links: what the applications here open goes to a device that opens links, when one is attached");
                Some(links)
            }
            Err(e) => {
                log::warn!("links: could not make {} ({e}); links the applications here open stay on this computer", folder.display());
                None
            }
        }
    }

    /// With its folders in `folder`, made afresh.
    pub fn at(opener: PathBuf, folder: &Path, socket: &Path) -> std::io::Result<Links> {
        let _ = std::fs::remove_dir_all(folder);
        let bin = folder.join("bin");
        let share = folder.join("share");
        std::fs::create_dir_all(&bin)?;
        std::fs::create_dir_all(share.join("applications"))?;
        std::os::unix::fs::symlink(&opener, bin.join("xdg-open"))?;
        Ok(Links { opener, bin, share, socket: socket.to_path_buf(), sent: VecDeque::new(), said: HashSet::new() })
    }

    /// The opener asked about a link, at `now`: whether it goes ([`decide`]), counted if it does.
    pub fn ask(&mut self, url: &str, session: Session, now: Instant) -> Result<(), Stays> {
        while self.sent.front().is_some_and(|at| now.saturating_duration_since(*at) >= SENT_WITHIN) {
            self.sent.pop_front();
        }
        decide(url, session, self.sent.len())?;
        self.sent.push_back(now);
        Ok(())
    }

    /// **What an application is told, for its links to come here**: added to `env` -- what the
    /// host sets, with the catalogue entry's own applied -- after everything else. `inherited` is
    /// what it would otherwise have from this process's own environment.
    ///
    /// * `PATH` begins with the folder holding `xdg-open` (the opener);
    /// * `BROWSER` is the opener, unless the entry says `BROWSER` itself; what it was is kept;
    /// * `XDG_DATA_DIRS` begins with the folder holding the stand-in for the default browser's
    ///   entry, which is found again now, for a default changed since; what it was is kept;
    /// * the opener's variables: the control socket, the application, the two folders.
    ///
    /// None of it for an entry that says `SPATIAND_LINKS=here` (or a host started with it), nor for
    /// an entry that is itself `xdg-open`.
    pub fn environment(&mut self, app: &App, env: &mut HashMap<String, String>, inherited: &dyn Fn(&str) -> Option<String>) {
        let get = |env: &HashMap<String, String>, key: &str| env.get(key).cloned().or_else(|| inherited(key));
        if get(env, var::LINKS).as_deref() == Some("here") {
            return;
        }
        if Path::new(&app.exec).file_name().is_some_and(|f| f == "xdg-open" || f == spatiand_host_open::PROGRAM) {
            return;
        }
        let path = get(env, "PATH").filter(|p| !p.is_empty()).unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into());
        env.insert("PATH".into(), format!("{}:{path}", self.bin.display()));
        if !env.contains_key("BROWSER") {
            if let Some(was) = inherited("BROWSER") {
                env.insert(var::BROWSER_WAS.into(), was);
            }
            env.insert("BROWSER".into(), self.opener.display().to_string());
        }
        let data_was = get(env, "XDG_DATA_DIRS").filter(|d| !d.is_empty());
        let lookup = Lookup::new(&|key| get(env, key), data_was.as_deref());
        self.stand_in(&lookup);
        if let Some(was) = &data_was {
            env.insert(var::DATA_DIRS_WAS.into(), was.clone());
        }
        env.insert("XDG_DATA_DIRS".into(), format!("{}:{}", self.share.display(), data_was.as_deref().unwrap_or(DEFAULT_DATA_DIRS)));
        env.insert(var::SOCKET.into(), self.socket.display().to_string());
        env.insert(var::APP.into(), app.id.clone());
        env.insert(var::BIN.into(), self.bin.display().to_string());
        env.insert(var::SHARE.into(), self.share.display().to_string());
    }

    /// Write the entries that stand in for the default browser of each scheme, as an application
    /// with this `lookup` would find it, and take away any other. Where the default's own entry is
    /// in `XDG_DATA_HOME`, which GIO reads before every folder of `XDG_DATA_DIRS`, nothing can stand
    /// in for it: said once, and those links stay here for GIO's applications.
    fn stand_in(&mut self, lookup: &Lookup) {
        let mut wanted: BTreeMap<String, Option<PathBuf>> = BTreeMap::new();
        for scheme in SCHEMES {
            match lookup.default_for(scheme) {
                Some(found) if found.in_data_home => self.say_once(format!(
                    "links: GIO's applications open {scheme} with {}, whose entry is in XDG_DATA_HOME ({}) where nothing can stand in for it; theirs stay on this computer",
                    found.id,
                    found.path.display()
                )),
                Some(found) => {
                    wanted.insert(found.id, Some(found.path));
                }
                None => {
                    self.say_once(format!("links: no browser on this computer opens {scheme}; GIO's applications are given one of this host's for it"));
                    wanted.entry(NO_BROWSER_ID.to_string()).or_insert(None);
                }
            }
        }
        let applications = self.share.join("applications");
        for (id, original) in &wanted {
            let Some(text) = stand_in_entry(&self.opener, id, original.as_deref()) else {
                self.say_once(format!(
                    "links: {} cannot be written in a desktop entry's Exec; GIO's applications' links stay on this computer",
                    self.opener.display()
                ));
                continue;
            };
            let path = applications.join(id);
            if std::fs::read_to_string(&path).ok().as_deref() == Some(text.as_str()) {
                continue;
            }
            // Beside and renamed over: an application may be reading it as it is written.
            let new = applications.join(format!(".{id}.new"));
            if let Err(e) = std::fs::write(&new, &text).and_then(|_| std::fs::rename(&new, &path)) {
                self.say_once(format!("links: could not write {} ({e})", path.display()));
            }
        }
        if let Ok(entries) = std::fs::read_dir(&applications) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".desktop") && !wanted.contains_key(&name) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }

    fn say_once(&mut self, line: String) {
        if self.said.insert(line.clone()) {
            log::info!("{line}");
        }
    }
}

/// The entry that stands in for `id`, whose own entry is `original` (none, for [`NO_BROWSER_ID`]):
/// its name, icon and types, and the opener to run. `None` if the opener's path cannot be written
/// in an `Exec`.
fn stand_in_entry(opener: &Path, id: &str, original: Option<&Path>) -> Option<String> {
    let exec = exec_word(&opener.to_string_lossy())?;
    let mut out = String::from("[Desktop Entry]\nType=Application\n");
    let mut has_name = false;
    let mut has_types = false;
    if let Some(original) = original {
        for (key, value) in desktop_group(&std::fs::read_to_string(original).unwrap_or_default(), "Desktop Entry") {
            let base = key.split('[').next().unwrap_or_default();
            if matches!(base, "Name" | "GenericName" | "Icon" | "MimeType") {
                has_name |= key == "Name";
                has_types |= key == "MimeType";
                out.push_str(&format!("{key}={value}\n"));
            }
        }
    }
    if !has_name {
        out.push_str(&format!("Name={}\n", id.trim_end_matches(".desktop")));
    }
    if !has_types {
        out.push_str("MimeType=x-scheme-handler/http;x-scheme-handler/https;\n");
    }
    out.push_str(&format!(
        "Comment=Stands in for {id} in the applications spatiand-host starts: a link opens in SpatiMesh on the device in use, anything else as {id} would open it\n"
    ));
    out.push_str(&format!("Exec={exec} %u\nTerminal=false\n"));
    if let Some(original) = original {
        out.push_str(&format!("X-Spatiand-Stands-In-For={}\n", original.display()));
    }
    Some(out)
}

/// A program's path as one word of a desktop entry's `Exec`: quoted where it has a character the
/// specification reserves; `None` where it has one that would need escaping twice over.
fn exec_word(path: &str) -> Option<String> {
    if path.is_empty() || path.chars().any(|c| matches!(c, '"' | '`' | '$' | '\\' | '%') || c.is_control()) {
        return None;
    }
    let reserved = |c: char| c.is_whitespace() || matches!(c, '\'' | '>' | '<' | '~' | '|' | '&' | ';' | '*' | '?' | '#' | '(' | ')');
    Some(if path.chars().any(reserved) { format!("\"{path}\"") } else { path.to_string() })
}

/// The `key=value` lines of one group of a desktop entry or a `mimeapps.list`, in order.
fn desktop_group(text: &str, group: &str) -> Vec<(String, String)> {
    let mut inside = false;
    let mut found = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            inside = &line[1..line.len() - 1] == group;
            continue;
        }
        if !inside || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            found.push((key.trim().to_string(), value.trim().to_string()));
        }
    }
    found
}

/// The applications a group lists for `mime`, in order.
fn listed(text: &str, group: &str, mime: &str) -> Vec<String> {
    desktop_group(text, group)
        .into_iter()
        .filter(|(key, _)| key == mime)
        .flat_map(|(_, value)| value.split(';').map(str::trim).filter(|id| !id.is_empty()).map(str::to_string).collect::<Vec<_>>())
        .collect()
}

/// Where an application looks for its default applications (the XDG base directories and the
/// MIME applications associations specifications), as it would have them.
pub struct Lookup {
    config_home: PathBuf,
    config_dirs: Vec<PathBuf>,
    data_home: PathBuf,
    data_dirs: Vec<PathBuf>,
    /// `XDG_CURRENT_DESKTOP`, lower case: `gnome-mimeapps.list` before `mimeapps.list`.
    desktops: Vec<String>,
}

/// An application's entry, found.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    pub path: PathBuf,
    /// In `XDG_DATA_HOME`, before every folder of `XDG_DATA_DIRS`.
    pub in_data_home: bool,
}

impl Lookup {
    /// From an application's environment (`get`), with `data_dirs` as its `XDG_DATA_DIRS` is
    /// without the host's folder.
    pub fn new(get: &dyn Fn(&str) -> Option<String>, data_dirs: Option<&str>) -> Lookup {
        let home = PathBuf::from(get("HOME").unwrap_or_default());
        let absolute = |value: Option<String>| value.filter(|v| v.starts_with('/')).map(PathBuf::from);
        let list = |value: Option<String>, default: &str| -> Vec<PathBuf> {
            let value = value.filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string());
            value.split(':').filter(|d| d.starts_with('/')).map(PathBuf::from).collect()
        };
        Lookup {
            config_home: absolute(get("XDG_CONFIG_HOME")).unwrap_or_else(|| home.join(".config")),
            config_dirs: list(get("XDG_CONFIG_DIRS"), "/etc/xdg"),
            data_home: absolute(get("XDG_DATA_HOME")).unwrap_or_else(|| home.join(".local/share")),
            data_dirs: list(data_dirs.map(str::to_string), DEFAULT_DATA_DIRS),
            desktops: get("XDG_CURRENT_DESKTOP")
                .unwrap_or_default()
                .split(':')
                .filter(|d| !d.is_empty())
                .map(str::to_ascii_lowercase)
                .collect(),
        }
    }

    /// The `mimeapps.list` files, in the order they count, each with the folder of applications it
    /// belongs to where it is in one (a data folder's).
    fn lists(&self) -> Vec<(PathBuf, Option<PathBuf>)> {
        let mut lists = Vec::new();
        for dir in std::iter::once(&self.config_home).chain(&self.config_dirs) {
            for desktop in &self.desktops {
                lists.push((dir.join(format!("{desktop}-mimeapps.list")), None));
            }
            lists.push((dir.join("mimeapps.list"), None));
        }
        for dir in std::iter::once(&self.data_home).chain(&self.data_dirs) {
            let applications = dir.join("applications");
            for desktop in &self.desktops {
                lists.push((applications.join(format!("{desktop}-mimeapps.list")), None));
            }
            lists.push((applications.join("mimeapps.list"), Some(applications)));
        }
        lists
    }

    /// **The default application for `mime`**: the first one installed of those a
    /// `[Default Applications]` lists for it, in the order the files count; failing that, the first
    /// installed of its associations -- `[Added Associations]`, and each data folder's own
    /// applications after its list (its `mimeinfo.cache`), less those a `[Removed Associations]`
    /// before took away. What GIO finds too.
    pub fn default_for(&self, mime: &str) -> Option<Found> {
        let lists: Vec<(String, Option<PathBuf>)> =
            self.lists().into_iter().map(|(path, apps)| (std::fs::read_to_string(path).unwrap_or_default(), apps)).collect();
        for (text, _) in &lists {
            for id in listed(text, "Default Applications", mime) {
                if let Some(found) = self.installed(&id) {
                    return Some(found);
                }
            }
        }
        let mut removed: HashSet<String> = HashSet::new();
        for (text, applications) in &lists {
            for id in listed(text, "Added Associations", mime) {
                if !removed.contains(&id) {
                    if let Some(found) = self.installed(&id) {
                        return Some(found);
                    }
                }
            }
            removed.extend(listed(text, "Removed Associations", mime));
            if let Some(applications) = applications {
                for id in declaring(applications, mime) {
                    if !removed.contains(&id) {
                        if let Some(found) = self.installed(&id) {
                            return Some(found);
                        }
                    }
                }
            }
        }
        None
    }

    /// Where the entry with this desktop file id is -- the first data folder that has it, as an
    /// application finds it -- unless that one is hidden (`Hidden=true`: deleted, for every folder
    /// after it too).
    pub fn installed(&self, id: &str) -> Option<Found> {
        if !id.ends_with(".desktop") || id.contains('/') {
            return None;
        }
        for (n, dir) in std::iter::once(&self.data_home).chain(&self.data_dirs).enumerate() {
            let applications = dir.join("applications");
            let Some(path) = id_paths(id).into_iter().map(|p| applications.join(p)).find(|p| p.is_file()) else { continue };
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let hidden = desktop_group(&text, "Desktop Entry").iter().any(|(k, v)| k == "Hidden" && v == "true");
            return (!hidden).then(|| Found { id: id.to_string(), path, in_data_home: n == 0 });
        }
        None
    }
}

/// The files a desktop file id may be, under a folder of applications: `a-b.desktop` is
/// `a-b.desktop` or `a/b.desktop` (an id is its path with `/` made `-`).
fn id_paths(id: &str) -> Vec<String> {
    let dashes: Vec<usize> = id.match_indices('-').map(|(i, _)| i).take(4).collect();
    let mut paths = Vec::new();
    for mask in 0..(1u32 << dashes.len()) {
        let mut path = id.to_string().into_bytes();
        for (bit, at) in dashes.iter().enumerate() {
            if mask & (1 << bit) != 0 {
                path[*at] = b'/';
            }
        }
        paths.push(String::from_utf8(path).unwrap_or_default());
    }
    paths
}

/// The applications of one folder that say they open `mime`: its `mimeinfo.cache`, or where it
/// has none, the entries themselves (and those in folders within), by id.
fn declaring(applications: &Path, mime: &str) -> Vec<String> {
    if let Ok(cache) = std::fs::read_to_string(applications.join("mimeinfo.cache")) {
        return listed(&cache, "MIME Cache", mime);
    }
    fn walk(dir: &Path, prefix: &str, depth: usize, mime: &str, found: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if path.is_dir() && depth < 3 {
                walk(&path, &format!("{prefix}{name}-"), depth + 1, mime, found);
            } else if name.ends_with(".desktop") {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                if listed(&text, "Desktop Entry", "MimeType").iter().any(|m| m == mime) {
                    found.push(format!("{prefix}{name}"));
                }
            }
        }
    }
    let mut found = Vec::new();
    walk(applications, "", 0, mime, &mut found);
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opens(url: &str) -> Result<(), Stays> {
        decide(url, Session::Opens, 0)
    }

    #[test]
    fn a_link_goes_only_to_a_session_that_opens_links() {
        let url = "https://github.com/peprasetya/spatiand";
        assert_eq!(decide(url, Session::Away, 0), Err(Stays::NoSession));
        assert_eq!(decide(url, Session::Keeps, 0), Err(Stays::SessionKeeps));
        assert_eq!(decide(url, Session::Opens, 0), Ok(()));
    }

    #[test]
    fn only_a_link_of_the_web_goes() {
        for url in ["mailto:someone@example.com", "file:///home/buddy/a.html", "claude://login", "ftp://example.com/", "https://a.example/ b", "HTTPS://EXAMPLE.COM/"] {
            assert_eq!(opens(url), Err(Stays::NotOfTheWeb), "{url}");
        }
        let long = format!("https://example.com/{}", "a".repeat(LINK_LONGEST));
        assert_eq!(opens(&long), Err(Stays::NotOfTheWeb));
    }

    #[test]
    fn a_link_to_this_computer_stays_however_it_is_written() {
        for url in [
            "http://localhost:8123/callback?code=1",
            "http://LOCALHOST/",
            "http://localhost./",
            "https://app.localhost/",
            "http://127.0.0.1:3000/",
            "http://127.4.5.6/",
            "http://127.1/",
            "http://2130706433/",
            "http://0x7f000001/",
            "http://0177.0.0.1/",
            "http://[::1]:8080/",
            "http://[0:0:0:0:0:0:0:1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::]/",
            "http://0.0.0.0:8000/",
            "http://0/",
            "http://%6c%6fcalhost/",
            "http://ｌｏｃａｌｈｏｓｔ/",
            "http://user:secret@localhost/",
        ] {
            assert_eq!(opens(url), Err(Stays::ThisComputer), "{url}");
        }
        for url in ["http://example.com/", "http://192.168.1.10:8080/", "http://deepmagpie:47600/", "http://[2001:db8::1]/", "http://127.example.com/", "http://localhost.example.com/", "http://1.2.3.4.5/"] {
            assert_eq!(opens(url), Ok(()), "{url}");
        }
    }

    #[test]
    fn a_sign_ins_way_back_to_this_computer_keeps_it_here() {
        for (url, key) in [
            ("https://accounts.example.com/o/oauth2/auth?client_id=1&redirect_uri=http%3A%2F%2Flocalhost%3A8123%2Fcb&state=x", "redirect_uri"),
            ("https://accounts.example.com/auth?redirect_uri=http://127.0.0.1:53682/", "redirect_uri"),
            ("https://claude.ai/oauth/authorize?redirect_uri=claude%3A%2F%2Foauth%2Fcallback", "redirect_uri"),
            ("https://login.example.com/?return=someapp://x", "return"),
            ("https://login.example.com/authorize?redirect_uri=com.example.app%3A%2Fcallback", "redirect_uri"),
            ("https://example.com/login#next=http%3A%2F%2F%5B%3A%3A1%5D%3A9000", "next"),
            // Carried inside another parameter's address, encoded twice.
            ("https://accounts.example.com/signin?continue=https%3A%2F%2Fexample.com%2Fo%3Fredirect_uri%3Dhttp%253A%252F%252Flocalhost%253A1234", "continue"),
        ] {
            assert_eq!(opens(url), Err(Stays::ComesBack(key.into())), "{url}");
        }
        for url in [
            "https://www.google.com/url?q=https://example.com/page&sa=D",
            "https://example.com/share?u=https%3A%2F%2Fexample.org%2F",
            "https://accounts.example.com/auth?redirect_uri=urn:ietf:wg:oauth:2.0:oob",
            "https://example.com/search?q=what+is+a%3A+thing",
            "https://example.com/?a=&b",
        ] {
            assert_eq!(opens(url), Ok(()), "{url}");
        }
    }

    #[test]
    fn an_application_gone_wild_keeps_its_links() {
        let url = "https://example.com/";
        assert_eq!(decide(url, Session::Opens, SENT_AT_MOST - 1), Ok(()));
        assert_eq!(decide(url, Session::Opens, SENT_AT_MOST), Err(Stays::TooMany));
        let dir = folder("burst");
        let mut links = Links::at(dir.join("opener"), &dir.join("links"), &dir.join("control")).unwrap();
        let start = Instant::now();
        let mut went = 0;
        for n in 0..20 {
            if links.ask(&format!("https://example.com/{n}"), Session::Opens, start).is_ok() {
                went += 1;
            }
        }
        assert_eq!(went, SENT_AT_MOST);
        // A link that stays is not counted; and once the time has gone by, they go again.
        assert_eq!(links.ask("http://localhost/", Session::Opens, start), Err(Stays::ThisComputer));
        assert!(links.ask(url, Session::Opens, start + SENT_WITHIN).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn why_a_link_stays_is_one_line_without_the_link() {
        for stays in [Stays::NoSession, Stays::SessionKeeps, Stays::NotOfTheWeb, Stays::ThisComputer, Stays::ComesBack("redirect_uri".into()), Stays::TooMany] {
            let why = stays.why();
            assert!(!why.is_empty() && !why.contains('\n'), "{why:?}");
        }
        let url = "https://login.example.com/?redirect_uri=claude%3A%2F%2Fcb&code=SECRET";
        let why = opens(url).unwrap_err().why();
        assert!(!why.contains("SECRET") && !why.contains("claude"), "{why}");
    }

    /// A folder of the test's own, in `TMPDIR` (on deepmagpie the share, not /tmp's memory).
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spatiand-host-links-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn browser(dir: &Path, id: &str, name: &str) {
        write(
            &dir.join("applications").join(id),
            &format!("[Desktop Entry]\nType=Application\nName={name}\nName[id]={name} (id)\nIcon={name}\nExec=/opt/{name}/{name} %u\nMimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;\n"),
        );
    }

    /// An application's environment for a lookup in `dir`: its home, config and data, and no other.
    fn environment_in(dir: &Path, extra: &[(&str, &str)]) -> HashMap<String, String> {
        let mut env: HashMap<String, String> = [
            ("HOME", dir.join("home").display().to_string()),
            ("XDG_CONFIG_DIRS", dir.join("etc-xdg").display().to_string()),
            ("PATH", "/usr/local/bin:/usr/bin".to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        for (k, v) in extra {
            env.insert(k.to_string(), v.to_string());
        }
        env
    }

    #[test]
    fn the_default_browser_is_found_as_an_application_finds_it() {
        let dir = folder("lookup");
        let data = dir.join("data");
        let other = dir.join("other");
        browser(&data, "firefox.desktop", "firefox");
        browser(&data, "chromium.desktop", "chromium");
        browser(&other, "vendor-browser.desktop", "browser");
        let config = dir.join("home/.config");
        let lookup = |extra: &[(&str, &str)]| {
            let env = environment_in(&dir, extra);
            Lookup::new(&|k| env.get(k).cloned(), Some(&format!("{}:{}", data.display(), other.display())))
        };
        // Nothing said: the first that says it opens it, from the folders' own entries.
        let found = lookup(&[]).default_for("x-scheme-handler/https").unwrap();
        assert_eq!((found.id.as_str(), found.in_data_home), ("chromium.desktop", false));
        // The user's own default, the first listed that is installed.
        write(&config.join("mimeapps.list"), "[Default Applications]\nx-scheme-handler/https=gone.desktop;firefox.desktop;\n");
        assert_eq!(lookup(&[]).default_for("x-scheme-handler/https").unwrap().id, "firefox.desktop");
        // The desktop's own list first.
        write(&config.join("gnome-mimeapps.list"), "[Default Applications]\nx-scheme-handler/https=vendor-browser.desktop\n");
        let found = lookup(&[("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")]).default_for("x-scheme-handler/https").unwrap();
        assert_eq!(found.id, "vendor-browser.desktop");
        assert_eq!(found.path, other.join("applications/vendor-browser.desktop"));
        // An id from a folder within: vendor/browser.desktop is vendor-browser.desktop.
        std::fs::remove_file(other.join("applications/vendor-browser.desktop")).unwrap();
        browser(&other, "vendor/browser.desktop", "browser");
        let found = lookup(&[("XDG_CURRENT_DESKTOP", "GNOME")]).default_for("x-scheme-handler/https").unwrap();
        assert_eq!(found.path, other.join("applications/vendor/browser.desktop"));
        // One in the user's own data folder is found there: nothing can stand in for it.
        browser(&dir.join("home/.local/share"), "firefox.desktop", "firefox");
        let found = lookup(&[]).default_for("x-scheme-handler/https").unwrap();
        assert!(found.in_data_home);
        // Hidden there, it is not installed at all.
        write(&dir.join("home/.local/share/applications/firefox.desktop"), "[Desktop Entry]\nHidden=true\n");
        std::fs::remove_file(config.join("gnome-mimeapps.list")).unwrap();
        write(&config.join("mimeapps.list"), "[Default Applications]\nx-scheme-handler/https=firefox.desktop;chromium.desktop\n");
        assert_eq!(lookup(&[]).default_for("x-scheme-handler/https").unwrap().id, "chromium.desktop");
        // No default: an added association, less what was removed.
        write(&config.join("mimeapps.list"), "[Added Associations]\nx-scheme-handler/http=vendor-browser.desktop;\n[Removed Associations]\nx-scheme-handler/https=chromium.desktop;\n");
        assert_eq!(lookup(&[]).default_for("x-scheme-handler/http").unwrap().id, "vendor-browser.desktop");
        write(&data.join("applications/mimeinfo.cache"), "[MIME Cache]\nx-scheme-handler/https=chromium.desktop;firefox.desktop;\n");
        assert_eq!(lookup(&[]).default_for("x-scheme-handler/https").unwrap().id, "vendor-browser.desktop", "chromium removed, firefox hidden");
        // Nothing at all.
        assert_eq!(lookup(&[]).default_for("x-scheme-handler/gopher"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn get(env: &[(String, String)], key: &str) -> Option<String> {
        env.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    #[test]
    fn an_application_is_handed_the_opener_three_ways() {
        let dir = folder("environment");
        let data = dir.join("data");
        browser(&data, "firefox.desktop", "firefox");
        write(&dir.join("home/.config/mimeapps.list"), "[Default Applications]\nx-scheme-handler/https=firefox.desktop\nx-scheme-handler/http=firefox.desktop\n");
        let opener = dir.join("bin dir/spatiand-host-open");
        write(&opener, "");
        let mut links = Links::at(opener.clone(), &dir.join("links"), &dir.join("control")).unwrap();
        let data_dirs = data.display().to_string();
        let host = environment_in(&dir, &[("XDG_DATA_DIRS", &data_dirs), ("BROWSER", "elinks")]);
        let inherited = |k: &str| host.get(k).cloned();

        let launch = |links: &mut Links, app: &App| {
            let mut env: HashMap<String, String> = app.env.iter().cloned().collect();
            links.environment(app, &mut env, &inherited);
            let mut env: Vec<(String, String)> = env.into_iter().collect();
            env.sort();
            env
        };
        let env = launch(&mut links, &App::new("claude", "Claude", "/usr/bin/claude-desktop"));
        let bin = dir.join("links/bin");
        let share = dir.join("links/share");
        assert_eq!(get(&env, "PATH"), Some(format!("{}:/usr/local/bin:/usr/bin", bin.display())));
        assert_eq!(std::fs::read_link(bin.join("xdg-open")).unwrap(), opener);
        assert_eq!(get(&env, "BROWSER"), Some(opener.display().to_string()));
        assert_eq!(get(&env, var::BROWSER_WAS).as_deref(), Some("elinks"));
        assert_eq!(get(&env, "XDG_DATA_DIRS"), Some(format!("{}:{data_dirs}", share.display())));
        assert_eq!(get(&env, var::DATA_DIRS_WAS), Some(data_dirs.clone()));
        assert_eq!(get(&env, var::APP).as_deref(), Some("claude"));
        assert_eq!(get(&env, var::SOCKET), Some(dir.join("control").display().to_string()));
        assert_eq!(get(&env, var::BIN), Some(bin.display().to_string()));
        assert_eq!(get(&env, var::SHARE), Some(share.display().to_string()));
        // The stand-in: the same id, name and types as the default, and the opener to run.
        let stand_in = std::fs::read_to_string(share.join("applications/firefox.desktop")).unwrap();
        assert!(stand_in.contains(&format!("Exec=\"{}\" %u\n", opener.display())), "{stand_in}");
        assert!(stand_in.contains("Name=firefox\n") && stand_in.contains("Name[id]=firefox (id)\n"), "{stand_in}");
        assert!(stand_in.contains("MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;\n"), "{stand_in}");
        assert!(!stand_in.contains("/opt/firefox"), "never the original's Exec: {stand_in}");

        // The entry's own PATH and XDG_DATA_DIRS are what the host's folders go in front of, and a
        // BROWSER of its own is left alone.
        let mut own = App::new("viewer", "Viewer", "/opt/viewer/viewer");
        own.env = vec![("PATH".into(), "/opt/viewer/bin:/usr/bin".into()), ("BROWSER".into(), "firefox".into()), ("XDG_DATA_DIRS".into(), data_dirs.clone())];
        let env = launch(&mut links, &own);
        assert_eq!(get(&env, "PATH"), Some(format!("{}:/opt/viewer/bin:/usr/bin", bin.display())));
        assert_eq!(get(&env, "BROWSER").as_deref(), Some("firefox"));
        assert_eq!(get(&env, var::BROWSER_WAS), None);

        // A default changed since is followed at the next launch; the old stand-in goes.
        browser(&data, "chromium.desktop", "chromium");
        write(&dir.join("home/.config/mimeapps.list"), "[Default Applications]\nx-scheme-handler/https=chromium.desktop\nx-scheme-handler/http=chromium.desktop\n");
        launch(&mut links, &App::new("claude", "Claude", "/usr/bin/claude-desktop"));
        assert!(share.join("applications/chromium.desktop").is_file());
        assert!(!share.join("applications/firefox.desktop").exists());

        // An entry that keeps its links here gets none of it.
        let mut here = App::new("here", "Here", "/usr/bin/here");
        here.env = vec![(var::LINKS.into(), "here".into())];
        let env = launch(&mut links, &here);
        assert_eq!(get(&env, "PATH"), None);
        assert_eq!(get(&env, "BROWSER"), None);
        assert_eq!(get(&env, "XDG_DATA_DIRS"), None);
        assert_eq!(get(&env, var::SOCKET), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_no_browser_at_all_gio_is_given_the_hosts_own() {
        let dir = folder("no-browser");
        let opener = dir.join("spatiand-host-open");
        write(&opener, "");
        let mut links = Links::at(opener.clone(), &dir.join("links"), &dir.join("control")).unwrap();
        let empty = dir.join("data");
        std::fs::create_dir_all(&empty).unwrap();
        let host = environment_in(&dir, &[]);
        let mut env = HashMap::from([("XDG_DATA_DIRS".to_string(), empty.display().to_string())]);
        links.environment(&App::new("tool", "Tool", "/usr/bin/tool"), &mut env, &|k| host.get(k).cloned());
        let entry = std::fs::read_to_string(dir.join("links/share/applications").join(NO_BROWSER_ID)).unwrap();
        assert!(entry.contains(&format!("Exec={} %u\n", opener.display())), "{entry}");
        assert!(entry.contains("MimeType=x-scheme-handler/http;x-scheme-handler/https;\n"), "{entry}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_program_is_written_in_an_exec_as_the_specification_says() {
        assert_eq!(exec_word("/home/a/.local/bin/spatiand-host-open").as_deref(), Some("/home/a/.local/bin/spatiand-host-open"));
        assert_eq!(exec_word("/home/a b/spatiand-host-open").as_deref(), Some("\"/home/a b/spatiand-host-open\""));
        for bad in ["/home/a\"b/x", "/home/$HOME/x", "/home/a\\b/x", "/home/100%/x", "/home/a\nb/x", ""] {
            assert_eq!(exec_word(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_ids_folders_are_tried() {
        assert_eq!(id_paths("firefox.desktop"), ["firefox.desktop"]);
        let paths = id_paths("kde4-konqueror.desktop");
        assert!(paths.contains(&"kde4/konqueror.desktop".to_string()) && paths.contains(&"kde4-konqueror.desktop".to_string()));
    }
}
