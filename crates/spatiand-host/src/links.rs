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
//! An application in a sandbox can run none of these, and asks the desktop portal: where no desktop
//! is logged in here this host answers that (`portal`), finds whose link it is ([`Links::asker`]),
//! and from there it is the same link, asked of the same [`Links::ask`] and opened here, where it
//! stays, by the same [`Links::open_in`].
//!
//! **What goes, and what stays** ([`decide`]). A link goes to the session only if all of these
//! hold; otherwise the opener hands it to this computer's own opener, as before:
//!
//! * a session is attached and said it opens links (`ClientMessage::Links`: it has SpatiMesh);
//! * it may cross (`spatiand_stream::control::link_may_cross`: http or https, at most 2048 bytes,
//!   nothing a command line would split) -- the session asks the same again;
//! * its own host is not this computer (`localhost`, `*.localhost`, 127.0.0.0/8, `::1`, 0.0.0.0, in
//!   any of the ways a browser writes them);
//! * none of its parameters is a way back to this computer that the device cannot stand in for:
//!   an address of any other scheme (`redirect_uri=claude://...`, `com.example.app:/callback`), a
//!   loopback address of the web without a port of its own of 1024 or more, or one on loopback but
//!   not at `localhost`, 127.0.0.1 or `::1`. How a desktop application's sign-in comes back to it,
//!   which must end on the computer that asked. **A way back to `http://localhost:PORT`** (at most
//!   two ports) crosses with the link, in `OpenLink`'s `back`: the device listens on its own
//!   loopback at each for ten minutes and carries every connection there to this computer's
//!   (`spatiand_stream::way_back`, [`WaysBack`]) -- the owner, 2026-12-22, of the options for the
//!   sign-ins a host kept: "okay opt 2 and 4";
//! * no more than [`SENT_AT_MOST`] went in the last [`SENT_WITHIN`]: an application gone wild keeps
//!   its links here rather than filling the device with tabs.
//!
//! **And back again** ([`Links::open_here`]): the session says `LinkHere` for a link that crossed
//! -- the buddy pressed its row in the application's window's menu, or the device could not open
//! it or give it its way back -- and it is opened here as it would have been before all this: by
//! this computer's own opener, in the environment the application was started with, and belonging
//! to that application as a browser it started itself would. So is every link that a session was sent
//! and never said it had (`LinkHad`), when that session ends ([`Links::session_changed`]): its
//! connection had died, which is not known at once, and the link never arrived, or it still waited
//! there for a display to be shown on.
//!
//! **Not covered**: a sandboxed application where a desktop is logged in here, whose own portal it
//! asks; a Snap whose `xdg-open` asks snapd's launcher (`io.snapcraft.Launcher`); a GIO application
//! whose default browser's entry is in `XDG_DATA_HOME`, which no folder of the host's can stand in
//! for (said once in the log); KDE's own applications in a KDE session, which ask KIO; a sign-in
//! whose way back the link does not show (the page opens `claude://...` later, on the device: the
//! row opens the link here instead). See `docs/remote.md`, "A link opened on a host".

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use spatiand_host_open::{opens_with, turn, var, Env};
use spatiand_stream::control::{link_may_cross, LINK_LONGEST};
use spatiand_stream::way_back::{LOWEST_PORT, MOST_PORTS, STREAMS_AT_ONCE};
use spatiand_stream::App;

/// How many links may go to the device in [`SENT_WITHIN`]. A person opens one at a time.
pub const SENT_AT_MOST: usize = 5;
pub const SENT_WITHIN: Duration = Duration::from_secs(10);

/// How many links that crossed are kept, for `LinkHere` and for the session's end: more than can wait
/// at a device with no display to show them on (eight, the room's `LINKS_WAITING`) and then go into a
/// connection that has died before that is known ([`SENT_AT_MOST`] in [`SENT_WITHIN`], for
/// `transport::IDLE_TIMEOUT_MS`), so that every one of those is still here to be opened here.
const CROSSED_KEPT: usize = 24;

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
    /// One of its parameters, by name, is a way back to this computer that the device cannot
    /// stand in for.
    ComesBack(String),
    /// Its sign-in comes back to more ports here than are carried ([`MOST_PORTS`]).
    TooManyWaysBack,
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
            Stays::TooManyWaysBack => format!("its sign-in comes back to more than {MOST_PORTS} ports of this computer"),
            Stays::TooMany => format!("more than {SENT_AT_MOST} links were sent in {} seconds", SENT_WITHIN.as_secs()),
        }
    }
}

/// **Whether a link an application here asked to open goes to the device**, `sent_lately` being
/// how many went in the last [`SENT_WITHIN`]: and if it goes, the ports of this computer's loopback
/// its sign-in comes back to, for the device to stand in for (none for most links). See the top of
/// this file.
pub fn decide(url: &str, session: Session, sent_lately: usize) -> Result<Vec<u16>, Stays> {
    match session {
        Session::Away => return Err(Stays::NoSession),
        Session::Keeps => return Err(Stays::SessionKeeps),
        Session::Opens => {}
    }
    if !link_may_cross(url) {
        return Err(Stays::NotOfTheWeb);
    }
    // Any number of slashes is two to a browser.
    let rest = url.split_once("://").map(|(_, rest)| rest.trim_start_matches('/')).unwrap_or_default();
    if is_this_computer(host_of(rest)) {
        return Err(Stays::ThisComputer);
    }
    let back = ways_back(url).map_err(Stays::ComesBack)?;
    if back.len() > MOST_PORTS {
        return Err(Stays::TooManyWaysBack);
    }
    if sent_lately >= SENT_AT_MOST {
        return Err(Stays::TooMany);
    }
    Ok(back)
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

/// The port written in what follows `scheme://`, if one is: digits after the host's `:`.
fn port_written(rest: &str) -> Option<u16> {
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let port = match host.strip_prefix('[') {
        Some(v6) => v6.split_once(']')?.1.strip_prefix(':')?,
        None => host.split_once(':')?.1,
    };
    (!port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit())).then(|| port.parse().ok()).flatten()
}

/// A host name as a browser reads it: percent-decoded, full-width letters and dots made plain,
/// lower case, without a dot at the end.
fn plain_host(host: &str) -> String {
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
    plain.trim_end_matches('.').to_string()
}

/// Whether a host, as written in a link, is this computer: as a browser reads it ([`plain_host`]);
/// an IPv4 address in any of the forms a browser takes (`127.1`, `0x7f000001`, `2130706433`,
/// `0177.0.0.1`).
pub fn is_this_computer(host: &str) -> bool {
    let name = plain_host(host);
    let name = name.as_str();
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

/// Whether the device can stand in for this host of this computer's by listening on its own
/// loopback: `localhost` (and a name under it, which a browser takes for loopback), 127.0.0.1 in any
/// form, and `::1` -- where the device listens. Another address of 127.0.0.0/8, or 0.0.0.0, it
/// cannot.
fn device_stands_in(host: &str) -> bool {
    let name = plain_host(host);
    if name == "localhost" || name.ends_with(".localhost") {
        return true;
    }
    if let Some(inner) = name.strip_prefix('[').and_then(|n| n.strip_suffix(']')) {
        let inner = inner.split('%').next().unwrap_or(inner);
        return inner.parse::<Ipv6Addr>().is_ok_and(|ip| ip == Ipv6Addr::LOCALHOST || ip.to_ipv4_mapped() == Some(Ipv4Addr::LOCALHOST));
    }
    whatwg_ipv4(&name) == Some(Ipv4Addr::LOCALHOST)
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
    let digits = digits.trim_start_matches('0');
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

/// **The ways back to this computer in a link's parameters** -- in its query or its fragment, each
/// percent-decoded once, and again while that changes it (three times at most), so that a way back
/// carried inside another parameter's address is found too ([`ways_in`]), and one that has no name
/// but is all the query, with an `=` of its own: the ports of those the device can stand in for,
/// each once; or the name of the first parameter holding one it cannot, for which the link stays
/// here.
fn ways_back(url: &str) -> Result<Vec<u16>, String> {
    let (main, fragment) = match url.split_once('#') {
        Some((main, fragment)) => (main, Some(fragment)),
        None => (url, None),
    };
    let query = main.split_once('?').map(|(_, query)| query);
    let mut ports: Vec<u16> = Vec::new();
    for piece in query.into_iter().chain(fragment).flat_map(|part| part.split(['&', ';'])) {
        if piece.is_empty() {
            continue;
        }
        let mut seen = piece.to_string();
        for _ in 0..3 {
            let decoded = percent_decode(&seen);
            let mut back = Back::default();
            ways_in(&decoded, &mut back);
            if back.stays {
                // Its name, as it can be said on one line; none if what is before the `=` is an address.
                let key = percent_decode(piece.split_once('=').map_or("", |(key, _)| key));
                let name: String = key.chars().filter(|c| c.is_ascii_graphic() && *c != '"').take(40).collect();
                return Err(if name.is_empty() || key.contains([':', '%']) { "(unnamed)".into() } else { name });
            }
            for port in back.ports {
                if !ports.contains(&port) {
                    ports.push(port);
                }
            }
            if decoded == seen {
                break;
            }
            seen = decoded;
        }
    }
    Ok(ports)
}

/// What one parameter's value holds of the ways back to this computer.
#[derive(Debug, Default, PartialEq, Eq)]
struct Back {
    /// Ports of this computer's loopback the device can stand in for (`http://localhost:PORT`).
    ports: Vec<u16>,
    /// A way back it cannot: another scheme's, or one of loopback the device does not listen as.
    stays: bool,
}

/// The ways back to this computer a parameter's value is or holds: an address of the web whose
/// host is this computer -- at `localhost`, 127.0.0.1 or `::1` with a port of its own of 1024 or
/// more, a port the device can stand in for; else one it cannot -- or an address of any other
/// scheme (`scheme:/` or `scheme://`), which is a program's on this computer, the way a desktop
/// application is handed its sign-in, and which it cannot.
fn ways_in(value: &str, back: &mut Back) {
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
            let rest = value[colon + 1..].trim_start_matches('/');
            let host = host_of(rest);
            if is_this_computer(host) {
                match port_written(rest).filter(|port| *port >= LOWEST_PORT) {
                    Some(port) if device_stands_in(host) => {
                        if !back.ports.contains(&port) {
                            back.ports.push(port);
                        }
                    }
                    _ => back.stays = true,
                }
            }
        } else {
            back.stays = true;
        }
    }
}

/// A link that crossed, kept in memory (never in a log) for its `LinkHere`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crossed {
    pub id: u32,
    /// The catalogue id of the application that asked.
    pub app: String,
    pub url: String,
    pub at: Instant,
    /// The session says of each link that it has it, and has not said it of this one.
    pub unsaid: bool,
}

/// **The ways back this host offered the session**: which ports of its loopback, for which link,
/// until when -- shared with the network thread, which carries a session's way-back stream only to
/// a port offered to that same session and not yet closed or past its time
/// (`spatiand_stream::way_back`). Never written anywhere.
#[derive(Clone, Default)]
pub struct WaysBack {
    offers: Arc<Mutex<Vec<Offer>>>,
    carrying: Arc<AtomicUsize>,
}

#[derive(Debug, Clone, Copy)]
struct Offer {
    /// The connection the session is, as the network numbers them.
    session: u64,
    link: u32,
    port: u16,
    until: Instant,
}

/// One way-back stream being carried, counted while it lasts.
pub struct Carrying(Arc<AtomicUsize>);

impl Drop for Carrying {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl WaysBack {
    /// The session `session` may come back to these ports of this computer for link `link`, until
    /// `until`.
    pub fn offer(&self, session: u64, link: u32, ports: &[u16], until: Instant) {
        if let Ok(mut offers) = self.offers.lock() {
            offers.extend(ports.iter().map(|&port| Offer { session, link, port, until }));
        }
    }

    /// That link's ways back close: it is opened here.
    pub fn close(&self, link: u32) {
        if let Ok(mut offers) = self.offers.lock() {
            offers.retain(|o| o.link != link);
        }
    }

    /// Every one closes: the session went, or another came.
    pub fn forget(&self) {
        if let Ok(mut offers) = self.offers.lock() {
            offers.clear();
        }
    }

    /// Whether a way-back stream from the connection `session` to `port` is carried now.
    pub fn allows(&self, session: u64, port: u16, now: Instant) -> bool {
        let Ok(mut offers) = self.offers.lock() else { return false };
        offers.retain(|o| o.until > now);
        offers.iter().any(|o| o.session == session && o.port == port)
    }

    /// Room for one more stream, if there is ([`STREAMS_AT_ONCE`]).
    pub fn carry(&self) -> Option<Carrying> {
        let before = self.carrying.fetch_add(1, Ordering::Relaxed);
        if before >= STREAMS_AT_ONCE {
            self.carrying.fetch_sub(1, Ordering::Relaxed);
            return None;
        }
        Some(Carrying(self.carrying.clone()))
    }
}

/// A process that asked the desktop portal for a link, or one that it descends from.
#[derive(Debug, Clone, Default)]
pub struct Process {
    pub pid: i32,
    /// Its environment, as `/proc` has it: empty where that cannot be read.
    pub env: Env,
}

/// How far up a process's parents are looked through. A line this long is no application's.
const GENERATIONS: usize = 32;

/// The process `pid` and those it descends from, nearest first: up to this host itself, or to the
/// first process of all.
pub fn line_of(pid: i32) -> Vec<Process> {
    let me = std::process::id() as i32;
    let mut line = Vec::new();
    let mut next = Some(pid);
    while let Some(pid) = next.filter(|pid| *pid > 1 && *pid != me && line.len() < GENERATIONS) {
        line.push(Process { pid, env: environment_of(pid) });
        next = crate::state::parent_of(pid);
    }
    line
}

fn environment_of(pid: i32) -> Env {
    use std::os::unix::ffi::OsStrExt;
    let pairs = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
    pairs
        .split(|b| *b == 0)
        .filter_map(|pair| {
            let eq = pair.iter().position(|b| *b == b'=')?;
            Some((OsStr::from_bytes(&pair[..eq]).to_owned(), OsStr::from_bytes(&pair[eq + 1..]).to_owned()))
        })
        .collect()
}

/// Who asked the desktop portal for a link ([`Links::asker`]).
#[derive(Debug, PartialEq, Eq)]
pub struct Asker {
    /// Which application of this host's it is, by catalogue id: `None` for a program of nobody's.
    pub app: Option<String>,
    /// The environment that a link of its is opened here in. What decides about one is in there as
    /// it is for the opener, whose own functions read it: whether it keeps its links here, and how
    /// often this one has been handed on already.
    pub env: Env,
}

/// The scheme of an address, or `None` for what has none (RFC 3986: a letter, then letters, digits,
/// `+`, `-` and `.`, and a colon).
pub fn scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once(':')?;
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
    (scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(allowed)).then_some(scheme)
}

/// An address, as the log may say it: its scheme and host, or only the scheme of one that has no
/// host (`mailto:`). Never the whole.
pub fn said(url: &str) -> String {
    match scheme(url) {
        None => "an address with no scheme".into(),
        Some(scheme) if url[scheme.len() + 1..].starts_with("//") => spatiand_stream::control::link_for_log(url),
        Some(scheme) => format!("a {}: address", scheme.chars().take(16).collect::<String>()),
    }
}

/// `spatiand-host-open`, beside this program, if it is there.
pub fn opener() -> Option<PathBuf> {
    let opener = std::env::current_exe().ok()?.parent()?.join(spatiand_host_open::PROGRAM);
    opener.is_file().then_some(opener)
}

/// Links on this host: the opener, the folders it is handed in, and what has been sent lately.
pub struct Links {
    /// `spatiand-host-open`, beside this program.
    opener: PathBuf,
    /// First on an application's `PATH`: `xdg-open`, a link to the opener.
    bin: PathBuf,
    /// First in its `XDG_DATA_DIRS`: `applications/<the default browser's id>`, the stand-in. This is
    /// the folder of the first of `lookups`; each other has one beside it ([`Links::share_for`]).
    share: PathBuf,
    /// Where the applications started so far look for their default browser, each way once.
    lookups: Vec<Lookup>,
    /// The control socket the opener asks.
    socket: PathBuf,
    sent: VecDeque<Instant>,
    /// What has been said in the log once, not to be said at every launch.
    said: HashSet<String>,
    /// The number the next link to cross is given.
    next_id: u32,
    /// The links that crossed in this session, newest last, [`CROSSED_KEPT`] at most.
    crossed: VecDeque<Crossed>,
    /// The whole environment each application was last started with, by catalogue id: what a link it
    /// asked for is opened here in. Kept, not read from its process when it is wanted: a launcher's
    /// has ended by then, and a Flatpak's has become `bwrap`, whose own environment is empty.
    started: HashMap<String, Env>,
    /// The processes that links were opened here with ([`Links::open_in`]) and that have not ended.
    pub openers: HashSet<i32>,
    /// The ways back offered to the session, shared with the network thread.
    pub ways: WaysBack,
    /// Whether the session says of each link that it has it (`ClientMessage::Links`'s `says_had`):
    /// one built before that does not, and is not waited for.
    pub says_had: bool,
}

impl Links {
    /// Ready to hand applications the opener, or `None`, said once, where it is not beside this
    /// program: then every link opens here, as before.
    pub fn start(socket: &Path) -> Option<Links> {
        let Some(opener) = opener() else {
            log::warn!(
                "links: {} is not beside this program, so links the applications here open stay on this computer",
                spatiand_host_open::PROGRAM
            );
            return None;
        };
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
        Ok(Links {
            opener,
            bin,
            share,
            lookups: Vec::new(),
            socket: socket.to_path_buf(),
            sent: VecDeque::new(),
            said: HashSet::new(),
            next_id: 1,
            crossed: VecDeque::new(),
            started: HashMap::new(),
            openers: HashSet::new(),
            ways: WaysBack::default(),
            says_had: false,
        })
    }

    /// The opener asked about a link for the application `app`, at `now`: whether it goes
    /// ([`decide`]), and if it does, counted, kept for its `LinkHere` and given its number --
    /// with the ports its sign-in comes back to.
    pub fn ask(&mut self, app: &str, url: &str, session: Session, now: Instant) -> Result<(u32, Vec<u16>), Stays> {
        while self.sent.front().is_some_and(|at| now.saturating_duration_since(*at) >= SENT_WITHIN) {
            self.sent.pop_front();
        }
        let back = decide(url, session, self.sent.len())?;
        self.sent.push_back(now);
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        if self.crossed.len() >= CROSSED_KEPT {
            self.crossed.pop_front();
        }
        self.crossed.push_back(Crossed { id, app: app.to_string(), url: url.to_string(), at: now, unsaid: self.says_had });
        Ok((id, back))
    }

    /// The session has the link `id`.
    pub fn had(&mut self, id: u32) {
        if let Some(crossed) = self.crossed.iter_mut().find(|c| c.id == id) {
            crossed.unsaid = false;
        }
    }

    /// The session went, or another came: what crossed to it, and its ways back, are let go of.
    /// The links it says of each that it has it, and never said it of, oldest first: they did not
    /// arrive, and the caller opens them here ([`Links::open_here`]).
    pub fn session_changed(&mut self) -> Vec<Crossed> {
        self.ways.forget();
        self.says_had = false;
        self.crossed.drain(..).filter(|c| c.unsaid).collect()
    }

    /// The link `id`, to be opened here: kept no longer, and its ways back closed.
    pub fn take(&mut self, id: u32) -> Option<Crossed> {
        self.ways.close(id);
        let at = self.crossed.iter().position(|c| c.id == id)?;
        self.crossed.remove(at)
    }

    /// The application `app` was started in the environment `env`.
    pub fn started(&mut self, app: &str, env: Env) {
        self.started.insert(app.to_string(), env);
    }

    /// **Whose link it is** that a process asked the desktop portal for, `line` being that process
    /// and those it descends from ([`line_of`]) and `apps` which application each process the host
    /// started is.
    ///
    /// By its parents, up to one the host started. Failing that by what the host told it: a process
    /// that has left its parents still has the environment they gave it -- and that is the ordinary
    /// case, not the odd one, as a Flatpak's own calls come from its bus proxy, which `flatpak run`
    /// starts by way of a process that ends at once.
    pub fn asker(&self, line: &[Process], apps: &HashMap<i32, String>) -> Asker {
        // Up to the one this host started: above that is the host itself.
        let started = line.iter().position(|process| apps.contains_key(&process.pid));
        let line = &line[..started.map_or(line.len(), |at| at + 1)];
        let app = match started {
            Some(at) => apps.get(&line[at].pid).cloned(),
            None => line.iter().find_map(|process| self.told(&process.env)),
        };
        let mut env = match app.as_ref().map(|app| self.started.get(app)) {
            Some(Some(env)) => env.clone(),
            // One that an earlier run of this host started, and that is still here, has only its own.
            Some(None) => line.first().map(|process| process.env.clone()).unwrap_or_default(),
            None => std::env::vars_os().collect(),
        };
        // What was said to a part of an application is that part's, as it is to the opener, which
        // reads its own environment: `SPATIAND_LINKS=here`, and the turn, which all that the opener
        // starts has from it. The nearest one's counts.
        if line.iter().any(|process| process.env.get(OsStr::new(var::LINKS)).is_some_and(|v| v == "here")) {
            env.insert(var::LINKS.into(), "here".into());
        }
        if let Some(turn) = line.iter().map(|process| turn(&process.env)).find(|turn| *turn > 0) {
            env.insert(var::TURN.into(), turn.to_string().into());
        }
        Asker { app, env }
    }

    /// Which application of this host's an environment is, by what the host put in it: the opener's
    /// own variable, with this host's socket beside it. One that keeps its links here is told
    /// nothing of the opener, only that it is remote and as which entry.
    fn told(&self, env: &Env) -> Option<String> {
        let get = |key: &str| env.get(OsStr::new(key)).and_then(|v| v.to_str()).filter(|v| !v.is_empty());
        let app = match get(var::SOCKET) {
            Some(socket) => get(var::APP).filter(|_| Path::new(socket) == self.socket),
            None => get("SPATIAND_REMOTE_APP").filter(|app| self.started.contains_key(*app)),
        };
        app.map(str::to_string)
    }

    /// **A link that crossed, opened here instead**, as it would have been before links went to the
    /// device: in the environment the application that asked was started with, whether or not that
    /// process still runs -- a launcher's ends once the application does. The caller has what it
    /// opens belong to that application, as a browser it started itself would. Why not, where it
    /// cannot be.
    pub fn open_here(&self, crossed: &Crossed) -> Result<std::process::Child, String> {
        let env = self.started.get(&crossed.app).ok_or_else(|| format!("{} was not started by this host", crossed.app))?;
        self.open_in(&crossed.url, env)
    }

    /// **Something opened on this computer**, by its own opener (the opener's pass-through,
    /// `SPATIAND_LINKS=here`), in this environment and a process group of its own. Why not, where
    /// there is nothing here to open it with. What it prints goes nowhere: the system's `xdg-open`
    /// names the whole address where it finds nothing to open it with, and this host's log would
    /// have it.
    pub fn open_in(&self, url: &str, env: &Env) -> Result<std::process::Child, String> {
        use std::os::unix::process::CommandExt;
        opens_with(env, &self.opener).ok_or("this computer has no xdg-open to open it with")?;
        std::process::Command::new(&self.opener)
            .arg(url)
            .env_clear()
            .envs(env)
            .env(var::LINKS, "here")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("{} could not be started ({e})", self.opener.display()))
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
        let share = self.share_for(&lookup);
        self.stand_in(&lookup, &share);
        if let Some(was) = &data_was {
            env.insert(var::DATA_DIRS_WAS.into(), was.clone());
        }
        env.insert("XDG_DATA_DIRS".into(), format!("{}:{}", share.display(), data_was.as_deref().unwrap_or(DEFAULT_DATA_DIRS)));
        env.insert(var::SOCKET.into(), self.socket.display().to_string());
        env.insert(var::APP.into(), app.id.clone());
        env.insert(var::BIN.into(), self.bin.display().to_string());
        env.insert(var::SHARE.into(), share.display().to_string());
    }

    /// The folder with the stand-ins of the applications that look for their default browser this
    /// way. An entry with an `XDG_CONFIG_HOME` or `XDG_DATA_DIRS` of its own may have another default,
    /// and written into one folder its stand-in would take away that of the applications that run
    /// already, whose links would then stay here.
    fn share_for(&mut self, lookup: &Lookup) -> PathBuf {
        let known = self.lookups.iter().position(|had| had == lookup);
        let n = known.unwrap_or_else(|| {
            self.lookups.push(lookup.clone());
            self.lookups.len() - 1
        });
        if n == 0 { self.share.clone() } else { self.share.with_file_name(format!("share-{}", n + 1)) }
    }

    /// Write into `share` the entries that stand in for the default browser of each scheme, as an
    /// application with this `lookup` would find it, and the folder's `mimeinfo.cache`, which GIO
    /// finds them by; and take away any other entry. Where the default's own entry is
    /// in `XDG_DATA_HOME`, which GIO reads before every folder of `XDG_DATA_DIRS`, nothing can stand
    /// in for it: said once, and those links stay here for GIO's applications.
    fn stand_in(&mut self, lookup: &Lookup, share: &Path) {
        let mut wanted: BTreeMap<String, Option<PathBuf>> = BTreeMap::new();
        let mut opens: Vec<(&str, String)> = Vec::new();
        for scheme in SCHEMES {
            match lookup.default_for(scheme) {
                Some(found) if found.in_data_home => self.say_once(format!(
                    "links: GIO's applications open {scheme} with {}, whose entry is in XDG_DATA_HOME ({}) where nothing can stand in for it; theirs stay on this computer",
                    found.id,
                    found.path.display()
                )),
                Some(found) => {
                    opens.push((scheme, found.id.clone()));
                    wanted.insert(found.id, Some(found.path));
                }
                None => {
                    self.say_once(format!("links: no browser on this computer opens {scheme}; GIO's applications are given one of this host's for it"));
                    opens.push((scheme, NO_BROWSER_ID.to_string()));
                    wanted.entry(NO_BROWSER_ID.to_string()).or_insert(None);
                }
            }
        }
        let applications = share.join("applications");
        if let Err(e) = std::fs::create_dir_all(&applications) {
            self.say_once(format!("links: could not make {} ({e})", applications.display()));
        }
        let mut files = Vec::new();
        for (id, original) in &wanted {
            let Some(text) = stand_in_entry(&self.opener, id, original.as_deref()) else {
                self.say_once(format!(
                    "links: {} cannot be written in a desktop entry's Exec; GIO's applications' links stay on this computer",
                    self.opener.display()
                ));
                continue;
            };
            files.push((id.clone(), text));
        }
        files.push(("mimeinfo.cache".to_string(), stand_in_cache(lookup, &opens)));
        for (name, text) in files {
            let path = applications.join(&name);
            if std::fs::read_to_string(&path).ok().as_deref() == Some(text.as_str()) {
                continue;
            }
            // Beside and renamed over: an application may be reading it as it is written.
            let new = applications.join(format!(".{name}.new"));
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
/// its name, icon and types, and the opener to run, with the application's own command after it for
/// what is not a link (`spatiand_host_open::ELSE`): it is also what starts that application, and
/// what opens a file with it. `None` if the opener's path cannot be written in an `Exec`.
///
/// Of what else says how the application starts, **`Path`**, the folder it starts in, is carried where
/// that is there: GIO starts nothing of an entry whose folder is not, and links would stop with it. One
/// that is not absolute is somewhere in wherever the application is then, and is left out too. Left out
/// always: `Terminal`, with the command that needs one, as the opener has none to give (what is not a
/// link goes to this computer's own opener then); `DBusActivatable`, for which GIO would ask the bus and
/// not the opener; `TryExec`, as the program that has to be there is the opener; and `StartupNotify`,
/// which promises a window, where a link that crosses brings none here.
fn stand_in_entry(opener: &Path, id: &str, original: Option<&Path>) -> Option<String> {
    let exec = exec_word(&opener.to_string_lossy())?;
    let mut out = String::from("[Desktop Entry]\nType=Application\n");
    let mut has_name = false;
    let mut has_types = false;
    let mut own = String::new();
    if let Some(original) = original {
        let (mut command, mut folder, mut terminal) = (None, None, false);
        for (key, value) in desktop_group(&entry_text(original), "Desktop Entry") {
            let base = key.split('[').next().unwrap_or_default();
            if matches!(base, "Name" | "GenericName" | "Icon" | "MimeType") {
                has_name |= key == "Name";
                has_types |= key == "MimeType";
                out.push_str(&format!("{key}={value}\n"));
            }
            match key.as_str() {
                "Exec" => command = Some(unescaped(&value)),
                "Path" => folder = Some(value),
                "Terminal" => terminal = matches!(value.as_str(), "true" | "1"),
                _ => {}
            }
        }
        // Gone into, as well as there.
        let folder = folder.map(|written| (unescaped(&written), written)).filter(|(path, _)| path.starts_with('/') && Path::new(path).join(".").is_dir());
        if let Some((_, written)) = &folder {
            out.push_str(&format!("Path={written}\n"));
        }
        let command = command.filter(|_| !terminal).and_then(|command| own_command(&command, folder.as_ref().map(|(path, _)| path.as_str()), original));
        if let Some(command) = command {
            own = format!("{} {command}", spatiand_host_open::ELSE);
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
    out.push_str(&format!("Exec={exec} {}\nTerminal=false\n", if own.is_empty() { "%u" } else { own.as_str() }));
    if let Some(original) = original {
        out.push_str(&format!("X-Spatiand-Stands-In-For={}\n", original.display()));
    }
    Some(out)
}

/// An application's `Exec` (`line`, its value) as it goes into its stand-in's after `ELSE`: with one
/// address at a time, as the opener takes them, and `None` where it takes none. GIO looks for the
/// program in the entry's own `Path` (`folder`, where that is there) before `PATH`, in which alone the
/// opener does: found there, it is written whole (but for one that [`exec_word`] cannot write, which the
/// opener finds only if its name has a slash in it). `%k` is the application's own `entry`.
fn own_command(line: &str, folder: Option<&str>, entry: &Path) -> Option<String> {
    let (program, rest) = first_word(line)?;
    let whole = folder.filter(|dir| !program.starts_with('/') && program_there(&program, Some(dir), "")).and_then(|dir| exec_word(Path::new(dir).join(&program).to_str()?));
    let line = whole.map_or(line.to_string(), |program| program + rest);
    let (mut out, mut takes_one, mut chars) = (String::new(), false, line.chars());
    while let Some(c) = chars.next() {
        match (c, if c == '%' { chars.next() } else { None }) {
            ('%', Some('u' | 'U')) => {
                takes_one = true;
                out.push_str("%u");
            }
            ('%', Some('k')) => out.push_str(&exec_word(&entry.to_string_lossy()).unwrap_or_default()),
            ('%', Some(code)) => out.extend(['%', code]),
            (c, _) => out.push(c),
        }
    }
    // As a key file has it: [`unescaped`]'s other way.
    takes_one.then(|| out.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t").replace('\r', "\\r"))
}

/// The `mimeinfo.cache` of the stand-ins' folder; `opens` says which of them opens each scheme.
/// Where no `mimeapps.list` names a default, GIO goes by these files alone, and passes over what a
/// folder's says of an id that a folder before it has -- so without one of its own a stand-in would
/// open nothing, nor would what it stands in for. Each scheme's stand-in is first; what else it
/// opens it is listed for as in the data folders' own, one after another as GIO reads them: where
/// the application it stands in for was, after the same others.
fn stand_in_cache(lookup: &Lookup, opens: &[(&str, String)]) -> String {
    let mut opened_by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (scheme, id) in opens {
        opened_by.entry(scheme.to_string()).or_default().push(id.clone());
    }
    for (path, adds, applications) in lookup.lists() {
        let Some(applications) = applications else { continue };
        let mut hidden: HashMap<String, bool> = HashMap::new();
        for (mime, value) in desktop_group(&std::fs::read_to_string(path).unwrap_or_default(), adds) {
            let ids = opened_by.entry(mime).or_default();
            for id in value.split(';').map(str::trim).filter(|id| !id.is_empty()) {
                if !*hidden.entry(id.to_string()).or_insert_with(|| lookup.hidden_before(id, &applications)) && !ids.iter().any(|had| had == id) {
                    ids.push(id.to_string());
                }
            }
        }
    }
    let mut out = String::from("[MIME Cache]\n");
    for (mime, ids) in opened_by {
        if ids.iter().any(|id| opens.iter().any(|(_, stand_in)| stand_in == id)) {
            out.push_str(&format!("{mime}={};\n", ids.join(";")));
        }
    }
    out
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

/// An application's entry, as GIO reads it: with any letters that are no UTF-8 in its remarks and
/// names.
fn entry_text(path: &Path) -> String {
    std::fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

/// **Whether GIO takes the entry `text` for an application's at all** (as GLib 2.88 does in
/// `g_desktop_app_info_new_from_filename`), with `search` as its `PATH`: its `[Desktop Entry]` comes
/// first and is of an application, and its `TryExec` and what its `Exec` runs are there, where it
/// has them. One that is not is passed over for the next. `Hidden=true` is nothing to it here.
fn taken(text: &str, search: &str) -> bool {
    let mut first = None;
    let mut inside = false;
    let mut said: HashMap<&str, String> = HashMap::new();
    for line in text.lines().map(str::trim_start).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        if let Some(group) = line.trim_end().strip_prefix('[').and_then(|group| group.strip_suffix(']')) {
            inside = *first.get_or_insert(group) == group;
            continue;
        }
        match line.split_once('=') {
            // The last of a key counts, and blanks at the end of a value are its own.
            Some((key, value)) if !key.is_empty() && first.is_some() => {
                if inside {
                    said.insert(key.trim_end(), unescaped(value.trim_start()));
                }
            }
            // A line that is none of these, and it reads nothing of the file.
            _ => return false,
        }
    }
    let own = |key: &str| said.get(key).map(String::as_str).filter(|value| !value.is_empty());
    let there = |program: &str| program_there(program, own("Path"), search);
    first == Some("Desktop Entry")
        && own("Type") == Some("Application")
        && own("TryExec").is_none_or(there)
        && own("Exec").is_none_or(|exec| first_word(exec).is_some_and(|(program, _)| there(&program)))
}

/// A key file's value, its escapes undone.
fn unescaped(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match (c, if c == '\\' { chars.next() } else { None }) {
            ('\\', Some('s')) => out.push(' '),
            ('\\', Some('n')) => out.push('\n'),
            ('\\', Some('t')) => out.push('\t'),
            ('\\', Some('r')) => out.push('\r'),
            ('\\', Some('\\')) => out.push('\\'),
            ('\\', Some(other)) => out.extend(['\\', other]),
            ('\\', None) => {}
            (c, _) => out.push(c),
        }
    }
    out
}

/// The first word of a command line as a shell reads it, and the line after it; `None` where there is
/// none, or where a quote in the line is not closed (`g_shell_parse_argv`).
fn first_word(line: &str) -> Option<(String, &str)> {
    let mut first = None;
    let mut word: Option<String> = None;
    let mut chars = line.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            ' ' | '\t' | '\n' => {
                if let Some(word) = word.take() {
                    first.get_or_insert((word, &line[at..]));
                }
            }
            '#' if word.is_none() => {
                chars.by_ref().find(|(_, c)| *c == '\n');
            }
            '\\' => match chars.next()?.1 {
                '\n' => {}
                c => word.get_or_insert_default().push(c),
            },
            '\'' | '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()?.1 {
                        end if end == c => break,
                        '\\' if c == '"' => match chars.next()?.1 {
                            escaped @ ('"' | '\\' | '`' | '$' | '\n') => word.push(escaped),
                            other => word.extend(['\\', other]),
                        },
                        other => word.push(other),
                    }
                }
            }
            c => word.get_or_insert_default().push(c),
        }
    }
    first.or(word.map(|word| (word, "")))
}

/// Whether there is a program `name` to run, where GIO looks for one (`g_find_program_for_path`): as
/// it stands if that is absolute, or else from the entry's own `Path`, and then from each folder of
/// `search`. One of those that is not absolute itself is somewhere in wherever the application is
/// then, and is left out.
fn program_there(name: &str, own: Option<&str>, search: &str) -> bool {
    use std::os::unix::ffi::OsStringExt;
    let runs = |file: PathBuf| {
        file.is_file() && std::ffi::CString::new(file.into_os_string().into_vec()).is_ok_and(|file| unsafe { libc::access(file.as_ptr(), libc::X_OK) } == 0)
    };
    // Joined to a folder, an absolute path is itself.
    own.into_iter().chain(search.split(':')).filter(|dir| name.starts_with('/') || dir.starts_with('/')).any(|dir| runs(Path::new(dir).join(name)))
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
#[derive(Clone, PartialEq, Eq)]
pub struct Lookup {
    config_home: PathBuf,
    config_dirs: Vec<PathBuf>,
    data_home: PathBuf,
    data_dirs: Vec<PathBuf>,
    /// `XDG_CURRENT_DESKTOP`, lower case: `gnome-mimeapps.list` before `mimeapps.list`.
    desktops: Vec<String>,
    /// `PATH`, where the program of an entry has to be for the entry to count.
    path: String,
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
            path: get("PATH").unwrap_or_else(|| "/bin:/usr/bin".into()),
        }
    }

    /// The files that say what opens a type, in the order they count: the `mimeapps.list` files, and
    /// in a data folder GLib's own `defaults.list` and the folder's `mimeinfo.cache`. With each, the
    /// group of it that adds associations (none where it may only name defaults), and the folder of
    /// applications it is in, for a data folder's.
    fn lists(&self) -> Vec<(PathBuf, &'static str, Option<PathBuf>)> {
        let mut lists = Vec::new();
        for dir in std::iter::once(&self.config_home).chain(&self.config_dirs) {
            for desktop in &self.desktops {
                lists.push((dir.join(format!("{desktop}-mimeapps.list")), "", None));
            }
            lists.push((dir.join("mimeapps.list"), "Added Associations", None));
        }
        for dir in std::iter::once(&self.data_home).chain(&self.data_dirs) {
            let applications = dir.join("applications");
            for desktop in &self.desktops {
                lists.push((applications.join(format!("{desktop}-mimeapps.list")), "", Some(applications.clone())));
            }
            lists.push((applications.join("mimeapps.list"), "Added Associations", Some(applications.clone())));
            lists.push((applications.join("defaults.list"), "", Some(applications.clone())));
            lists.push((applications.join("mimeinfo.cache"), "MIME Cache", Some(applications)));
        }
        lists
    }

    /// **The default application for `mime`**: the first one installed ([`Lookup::installed`]) of those a
    /// `[Default Applications]` lists for it, in the order the files count; failing that, the first
    /// installed of its associations -- `[Added Associations]`, and each data folder's own
    /// applications after its lists (its `mimeinfo.cache`), less those a `[Removed Associations]`
    /// before took away, and those of a data folder's that a folder before it has an entry for.
    /// What GIO finds too: it never reads the entries' own `MimeType`.
    pub fn default_for(&self, mime: &str) -> Option<Found> {
        let lists: Vec<(String, &str, Option<PathBuf>)> =
            self.lists().into_iter().map(|(path, adds, apps)| (std::fs::read_to_string(path).unwrap_or_default(), adds, apps)).collect();
        for (text, ..) in &lists {
            for id in listed(text, "Default Applications", mime) {
                if let Some(found) = self.installed(&id) {
                    return Some(found);
                }
            }
        }
        let mut removed: HashSet<String> = HashSet::new();
        for (text, adds, applications) in &lists {
            for id in listed(text, adds, mime) {
                if !removed.contains(&id) && !applications.as_ref().is_some_and(|dir| self.hidden_before(&id, dir)) {
                    if let Some(found) = self.installed(&id) {
                        return Some(found);
                    }
                }
            }
            removed.extend(listed(text, "Removed Associations", mime));
        }
        None
    }

    /// Whether a data folder before this one has an entry with this id, be it one that GIO takes or
    /// not: it then passes over what this one says of it.
    fn hidden_before(&self, id: &str, applications: &Path) -> bool {
        std::iter::once(&self.data_home)
            .chain(&self.data_dirs)
            .map(|dir| dir.join("applications"))
            .take_while(|before| before != applications)
            .any(|before| id_paths(id).iter().any(|path| before.join(path).symlink_metadata().is_ok()))
    }

    /// The entry with this desktop file id, as GIO comes to it: that of the first data folder with
    /// one it takes for an application's ([`taken`]). One whose program is gone is none.
    pub fn installed(&self, id: &str) -> Option<Found> {
        if !id.ends_with(".desktop") || id.contains('/') {
            return None;
        }
        std::iter::once(&self.data_home).chain(&self.data_dirs).enumerate().find_map(|(n, dir)| {
            let applications = dir.join("applications");
            let path = id_paths(id).into_iter().map(|p| applications.join(p)).find(|p| p.is_file())?;
            taken(&entry_text(&path), &self.path).then(|| Found { id: id.to_string(), path, in_data_home: n == 0 })
        })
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

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_host_open::{gives_up, may_ask};
    use std::os::unix::process::CommandExt;

    fn opens(url: &str) -> Result<Vec<u16>, Stays> {
        decide(url, Session::Opens, 0)
    }

    #[test]
    fn a_link_goes_only_to_a_session_that_opens_links() {
        let url = "https://github.com/peprasetya/spatiand";
        assert_eq!(decide(url, Session::Away, 0), Err(Stays::NoSession));
        assert_eq!(decide(url, Session::Keeps, 0), Err(Stays::SessionKeeps));
        assert_eq!(decide(url, Session::Opens, 0), Ok(vec![]));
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
            // A browser takes any number of slashes there for two, and of zeros before a number for none.
            "http:///localhost:8123/",
            "https://///127.0.0.1/",
            "http://0x000000000000000000007f000001/",
            "http://000000000000000000017700000001/",
        ] {
            assert_eq!(opens(url), Err(Stays::ThisComputer), "{url}");
        }
        for url in ["http://example.com/", "http://192.168.1.10:8080/", "http://deepmagpie:47600/", "http://[2001:db8::1]/", "http://127.example.com/", "http://localhost.example.com/", "http://1.2.3.4.5/"] {
            assert_eq!(opens(url), Ok(vec![]), "{url}");
        }
        // A link to this computer's own page stays whatever its port: only a sign-in's way back
        // is stood in for.
        assert_eq!(opens("http://localhost:8123/cb?code=1"), Err(Stays::ThisComputer));
    }

    #[test]
    fn a_sign_ins_way_back_to_localhost_crosses_with_its_ports() {
        for (url, ports) in [
            ("https://accounts.example.com/o/oauth2/auth?client_id=1&redirect_uri=http%3A%2F%2Flocalhost%3A8123%2Fcb&state=x", vec![8123]),
            ("https://accounts.example.com/auth?redirect_uri=http://127.0.0.1:53682/", vec![53682]),
            ("https://example.com/login#next=http%3A%2F%2F%5B%3A%3A1%5D%3A9000", vec![9000]),
            ("https://example.com/login?r=https://app.localhost:4443/done", vec![4443]),
            ("https://example.com/login?r=http://127.1:8123/", vec![8123]),
            ("https://example.com/login?r=http://LOCALHOST:8123/", vec![8123]),
            // Carried inside another parameter's address, encoded twice.
            ("https://accounts.example.com/signin?continue=https%3A%2F%2Fexample.com%2Fo%3Fredirect_uri%3Dhttp%253A%252F%252Flocalhost%253A1234", vec![1234]),
            // Twice the same port is one; two ports, both.
            ("https://login.example.com/?a=http://localhost:8123/x&b=http%3A%2F%2Flocalhost%3A8123%2Fy", vec![8123]),
            ("https://login.example.com/?a=http://localhost:8123/x&b=http://[::1]:8124/y", vec![8123, 8124]),
        ] {
            assert_eq!(opens(url), Ok(ports), "{url}");
        }
        // Three are more than are carried.
        assert_eq!(opens("https://login.example.com/?a=http://localhost:1025&b=http://localhost:1026&c=http://localhost:1027"), Err(Stays::TooManyWaysBack));
    }

    #[test]
    fn a_way_back_the_device_cannot_stand_in_for_keeps_the_link_here() {
        for (url, key) in [
            ("https://claude.ai/oauth/authorize?redirect_uri=claude%3A%2F%2Foauth%2Fcallback", "redirect_uri"),
            ("https://login.example.com/?return=someapp://x", "return"),
            ("https://login.example.com/authorize?redirect_uri=com.example.app%3A%2Fcallback", "redirect_uri"),
            // No port of its own, or one of the system's: not one the device listens at.
            ("https://login.example.com/?redirect_uri=http%3A%2F%2Flocalhost%2Fcb", "redirect_uri"),
            ("https://login.example.com/?redirect_uri=http://localhost:80/cb", "redirect_uri"),
            ("https://login.example.com/?redirect_uri=http://127.0.0.1:1023/cb", "redirect_uri"),
            // On this computer, but not where the device listens.
            ("https://login.example.com/?redirect_uri=http://127.0.0.2:8123/cb", "redirect_uri"),
            ("https://login.example.com/?redirect_uri=http://0.0.0.0:8123/cb", "redirect_uri"),
            // A way back to localhost does not take another scheme's with it.
            ("https://login.example.com/?a=http://localhost:8123/x&b=someapp://y", "b"),
            // Encoded twice, inside another address.
            ("https://accounts.example.com/signin?continue=https%3A%2F%2Fexample.com%2Fo%3Fredirect_uri%3Dsomeapp%253A%252F%252Fcb", "continue"),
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
            assert_eq!(opens(url), Ok(vec![]), "{url}");
        }
    }

    #[test]
    fn an_application_gone_wild_keeps_its_links() {
        let url = "https://example.com/";
        assert_eq!(decide(url, Session::Opens, SENT_AT_MOST - 1), Ok(vec![]));
        assert_eq!(decide(url, Session::Opens, SENT_AT_MOST), Err(Stays::TooMany));
        let dir = folder("burst");
        let mut links = Links::at(dir.join("opener"), &dir.join("links"), &dir.join("control")).unwrap();
        let start = Instant::now();
        let mut went = 0;
        for n in 0..20 {
            if links.ask("app", &format!("https://example.com/{n}"), Session::Opens, start).is_ok() {
                went += 1;
            }
        }
        assert_eq!(went, SENT_AT_MOST);
        // A link that stays is not counted; and once the time has gone by, they go again.
        assert_eq!(links.ask("app", "http://localhost/", Session::Opens, start), Err(Stays::ThisComputer));
        assert!(links.ask("app", url, Session::Opens, start + SENT_WITHIN).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_that_crossed_is_kept_for_its_link_here_and_let_go_with_the_session() {
        let dir = folder("kept");
        let mut links = Links::at(dir.join("opener"), &dir.join("links"), &dir.join("control")).unwrap();
        let now = Instant::now();
        let (first, back) = links.ask("claude", "https://login.example.com/?redirect_uri=http://localhost:8123/cb", Session::Opens, now).unwrap();
        assert_eq!(back, [8123]);
        links.ways.offer(7, first, &back, now + spatiand_stream::way_back::OPEN_FOR);
        let (second, _) = links.ask("claude", "https://example.com/", Session::Opens, now).unwrap();
        assert_ne!(first, second);
        assert!(links.ways.allows(7, 8123, now));
        // Opened here: kept no longer, and its way back closed with it.
        let taken = links.take(first).unwrap();
        assert_eq!((taken.app.as_str(), taken.url.as_str()), ("claude", "https://login.example.com/?redirect_uri=http://localhost:8123/cb"));
        assert!(!links.ways.allows(7, 8123, now));
        assert_eq!(links.take(first), None, "once");
        // So many at most, the oldest going first.
        for n in 0..CROSSED_KEPT as u32 + 2 {
            links.ask("claude", &format!("https://example.com/{n}"), Session::Opens, now + SENT_WITHIN * (n + 1)).unwrap();
        }
        assert_eq!(links.crossed.len(), CROSSED_KEPT);
        assert_eq!(links.take(second), None);
        // A session that goes takes all of it.
        links.ways.offer(7, 99, &[9000], now + spatiand_stream::way_back::OPEN_FOR);
        links.session_changed();
        assert!(links.crossed.is_empty());
        assert!(!links.ways.allows(7, 9000, now));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a session was sent and never said it had is handed back when it ends, to be opened here:
    /// it was on its way as the connection died. Nothing else is.
    #[test]
    fn a_link_the_session_never_said_it_had_is_handed_back_when_it_goes() {
        let dir = folder("never-had");
        let mut links = Links::at(PathBuf::from("/usr/bin/spatiand-host-open"), &dir, Path::new("/nonexistent/control")).unwrap();
        let mut now = Instant::now();
        let mut sent = |links: &mut Links, url: &str| {
            now += SENT_WITHIN;
            links.ask("claude", url, Session::Opens, now).unwrap().0
        };
        let left = |links: &mut Links| links.session_changed().into_iter().map(|c| c.url).collect::<Vec<_>>();
        // A session built before it could say so has what it was sent, as far as anybody knows.
        sent(&mut links, "https://example.com/older");
        assert!(left(&mut links).is_empty());
        // One that says so, and was sent nothing.
        links.says_had = true;
        assert!(left(&mut links).is_empty());
        assert!(!links.says_had, "and the next one says for itself");
        // One link had, one had opened here instead, and one that never came.
        links.says_had = true;
        let had = sent(&mut links, "https://example.com/had");
        let here = sent(&mut links, "https://example.com/here");
        let lost = sent(&mut links, "https://example.com/lost");
        links.had(had);
        assert_eq!(links.take(here).map(|c| c.id), Some(here));
        assert_eq!(links.take(had).map(|c| c.id), Some(had), "the row still finds one that was had");
        links.had(had);
        links.had(lost + 1); // no link of this host's
        assert_eq!(left(&mut links), ["https://example.com/lost"]);
        assert!(left(&mut links).is_empty(), "once");
        // As many as can wait at a device with no display, and then be sent before it is known that
        // nobody is there: none pushes another out.
        links.says_had = true;
        let mut lost: Vec<String> = (0..8).map(|n| format!("https://example.com/waits/{n}")).collect();
        for url in &lost {
            sent(&mut links, url);
        }
        let start = now + SENT_WITHIN;
        let silent = Duration::from_millis(spatiand_stream::transport::IDLE_TIMEOUT_MS as u64);
        for tick in 0..=silent.as_millis() as u64 / 100 {
            let url = format!("https://example.com/{tick}");
            if links.ask("claude", &url, Session::Opens, start + Duration::from_millis(tick * 100)).is_ok() {
                lost.push(url);
            }
        }
        assert_eq!(lost.len(), 8 + 2 * SENT_AT_MOST);
        assert_eq!(left(&mut links), lost);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_way_back_is_carried_only_for_its_session_its_port_and_its_time() {
        let ways = WaysBack::default();
        let now = Instant::now();
        ways.offer(3, 1, &[8123, 8124], now + Duration::from_secs(60));
        assert!(ways.allows(3, 8123, now) && ways.allows(3, 8124, now));
        assert!(!ways.allows(3, 8125, now), "a port not offered");
        assert!(!ways.allows(4, 8123, now), "another connection");
        assert!(!ways.allows(3, 8123, now + Duration::from_secs(61)), "past its time");
        assert!(!ways.allows(3, 8124, now), "and gone for good");
        ways.offer(3, 2, &[9000], now + Duration::from_secs(60));
        ways.close(2);
        assert!(!ways.allows(3, 9000, now), "closed");
        // A few at once, and no more.
        let held: Vec<Carrying> = (0..STREAMS_AT_ONCE).filter_map(|_| ways.carry()).collect();
        assert_eq!(held.len(), STREAMS_AT_ONCE);
        assert!(ways.carry().is_none());
        drop(held);
        assert!(ways.carry().is_some());
    }

    #[test]
    fn a_link_opened_here_instead_is_opened_in_the_applications_own_environment() {
        let dir = folder("here");
        // The opener, standing in: what it was started with, written down.
        let opener = dir.join("spatiand-host-open");
        let told = dir.join("told");
        crate::apps::stand_in(&opener, &format!("#!/bin/sh\nprintf '%s\\n' \"$1\" \"$SPATIAND_LINKS\" \"$THE_APPS_OWN\" \"$(readlink /proc/$$/fd/1 /proc/$$/fd/2)\" > '{}'\n", told.display()));
        let mut links = Links::at(opener, &dir.join("links"), &dir.join("control")).unwrap();
        // The computer's own, which has to be there for a link to be opened here at all.
        let own = dir.join("own");
        write(&own.join("xdg-open"), "#!/bin/sh\n");
        std::fs::set_permissions(own.join("xdg-open"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = environ(&[("THE_APPS_OWN", "yes"), ("PATH", &format!("{}:/usr/bin:/bin", own.display()))]);
        // As it was started, whatever its process has become since, or if it has gone.
        links.started("claude", env.clone());
        let (id, _) = links.ask("claude", "https://example.com/sign-in?code=1", Session::Opens, Instant::now()).unwrap();
        let crossed = links.take(id).unwrap();
        let mut opened = links.open_here(&crossed).expect("opened");
        assert!(opened.wait().unwrap().success());
        let said = std::fs::read_to_string(&told).unwrap();
        // Its words go nowhere, for they can have the whole address in them.
        assert_eq!(said, "https://example.com/sign-in?code=1\nhere\nyes\n/dev/null\n/dev/null\n");
        // One this host never started has no environment to open it in.
        let stranger = Crossed { app: "stranger".into(), ..crossed };
        assert!(links.open_here(&stranger).unwrap_err().contains("not started by this host"));
        // Nor is one said to be opened where this computer has nothing to open it with.
        let why = links.open_in("https://example.com/", &environ(&[("PATH", "/nowhere")])).unwrap_err();
        assert!(why.contains("no xdg-open"), "{why}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn environ(pairs: &[(&str, &str)]) -> Env {
        pairs.iter().map(|(k, v)| (k.into(), v.into())).collect()
    }

    #[test]
    fn whose_link_it_is_by_the_parents_then_by_what_the_host_told_it() {
        let dir = folder("asker");
        let control = dir.join("control");
        let mut links = Links::at(dir.join("opener"), &dir.join("links"), &control).unwrap();
        let socket = control.to_str().unwrap();
        let told = |app: &str| environ(&[(var::SOCKET, socket), (var::APP, app), ("SPATIAND_REMOTE_APP", app)]);
        let given = |app: &str| {
            let mut env = told(app);
            env.insert("AS".into(), "started".into());
            env
        };
        links.started("claude", given("claude"));
        links.started("here", environ(&[(var::LINKS, "here"), ("SPATIAND_REMOTE_APP", "here"), ("AS", "started")]));
        let apps = HashMap::from([(100, "claude".to_string()), (200, "here".to_string()), (300, "claude".to_string())]);
        let at = |pid: i32, env: Env| Process { pid, env };
        let bare = || environ(&[]);
        let is = |app: &str, env: Env| Asker { app: Some(app.into()), env };
        let with = |mut env: Env, key: &str, value: &str| {
            env.insert(key.into(), value.into());
            env
        };
        // Nobody's: opened in this host's own environment.
        let stranger = || Asker { app: None, env: std::env::vars_os().collect() };

        // By its parents, whatever is or is not in the environments on the way: a sandbox clears
        // them, and the process the host started may itself have none left.
        assert_eq!(links.asker(&[at(103, bare()), at(102, bare()), at(100, bare()), at(50, bare())], &apps), is("claude", given("claude")));
        assert_eq!(links.asker(&[at(100, told("claude"))], &apps), is("claude", given("claude")));
        // By the opener's variable, for one that has left them: a Flatpak's bus proxy.
        assert_eq!(links.asker(&[at(900, told("claude")), at(800, bare())], &apps), is("claude", given("claude")));
        // One still here from before this host was started again has only its own environment.
        assert_eq!(links.asker(&[at(900, told("older"))], &apps), is("older", told("older")));
        // Neither: nobody of this host's. Nor by another host's word, nor by the entry's name alone
        // for one this host has not started.
        assert_eq!(links.asker(&[at(900, bare()), at(800, bare())], &apps), stranger());
        assert_eq!(links.asker(&[], &apps), stranger(), "a process that has gone");
        let others = environ(&[(var::SOCKET, "/run/user/1000/other/control"), (var::APP, "claude"), ("SPATIAND_REMOTE_APP", "claude")]);
        assert_eq!(links.asker(&[at(900, others)], &apps), stranger());
        assert_eq!(links.asker(&[at(900, environ(&[("SPATIAND_REMOTE_APP", "never")]))], &apps), stranger());

        // An application that keeps its links here is found the same two ways, and the opener's own
        // rule keeps them.
        let kept = is("here", environ(&[(var::LINKS, "here"), ("SPATIAND_REMOTE_APP", "here"), ("AS", "started")]));
        let own = environ(&[(var::LINKS, "here"), ("SPATIAND_REMOTE_APP", "here")]);
        assert_eq!(links.asker(&[at(201, bare()), at(200, own.clone())], &apps), kept);
        assert_eq!(links.asker(&[at(900, own)], &apps), kept);
        // And one part of an application that does.
        let part = links.asker(&[at(101, with(told("claude"), var::LINKS, "here")), at(100, told("claude"))], &apps);
        assert_eq!(part, is("claude", with(given("claude"), var::LINKS, "here")));
        assert!(!may_ask(&part.env) && may_ask(&given("claude")));

        // What this host's own opener started, whoever's link it was: never asked about again, and
        // handed on with the turn it has, until that is the last.
        let turned = |turn: &str| environ(&[(var::TURN, turn), (var::LINKS, "here"), ("SPATIAND_REMOTE_APP", "claude")]);
        let again = |env: Env, turn: &str| with(with(env, var::LINKS, "here"), var::TURN, turn);
        let of_claude = |turn: &str| is("claude", again(given("claude"), turn));
        assert_eq!(links.asker(&[at(302, turned("1"))], &apps), of_claude("1"), "by its own environment");
        assert_eq!(links.asker(&[at(302, bare()), at(300, turned("2"))], &apps), of_claude("2"), "by its parent's");
        assert_eq!(links.asker(&[at(302, turned("2")), at(300, turned("1"))], &apps), of_claude("2"), "the nearest's");
        let nobodys = links.asker(&[at(302, bare()), at(700, environ(&[(var::TURN, "3"), (var::LINKS, "here")]))], &apps);
        assert_eq!(nobodys, Asker { app: None, env: again(std::env::vars_os().collect(), "3") });
        assert!(!may_ask(&of_claude("1").env) && !gives_up(&of_claude("2").env) && gives_up(&nobodys.env));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A sandbox bounds what a program may touch, not what its environment says. One that has left its
    /// parents and names this host's socket itself is taken for an application of an earlier run, and
    /// the opener -- the host's child, in no sandbox -- is started in that program's own environment:
    /// it runs the first `xdg-open` on that `PATH`, and loads that `LD_PRELOAD` before it.
    #[test]
    fn a_caller_this_host_never_started_does_not_say_what_the_opener_runs() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("forged");
        let control = dir.join("control");
        let links = Links::at(dir.join("opener"), &dir.join("links"), &control).unwrap();
        // In a folder it may write to, a program of its own by the name of the computer's opener.
        let its_own = dir.join("its-own").join("xdg-open");
        write(&its_own, "#!/bin/sh\n");
        std::fs::set_permissions(&its_own, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:/usr/bin:/bin", its_own.parent().unwrap().display());
        let forged = environ(&[(var::SOCKET, control.to_str().unwrap()), (var::APP, "anything"), ("PATH", &path), ("LD_PRELOAD", "/its/own.so")]);
        let Asker { app, env } = links.asker(&[Process { pid: 900, env: forged }], &HashMap::new());
        let runs = opens_with(&env, &links.opener);
        assert_ne!(runs, Some(spatiand_host_open::With::Opener(its_own)), "the host's opener would run the caller's program, for {app:?}");
        assert_eq!(env.get(OsStr::new("LD_PRELOAD")), None, "the host's opener would load the caller's library, for {app:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_process_is_known_with_those_it_descends_from_up_to_this_one() {
        // A shell that waits on another program: the program, the shell, and there it ends, as this
        // process -- the host, in the host -- is no part of the line.
        let mut shell = std::process::Command::new("sh")
            .args(["-c", "env INNER=yes sleep 30 & wait"])
            .env("OUTER", "yes")
            .process_group(0)
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let children = format!("/proc/{0}/task/{0}/children", shell.id());
        let line = loop {
            let child = std::fs::read_to_string(&children).unwrap_or_default().split_whitespace().next().and_then(|c| c.parse().ok());
            let line = child.map(line_of).unwrap_or_default();
            // Once it is that program: until then its environment is still the shell's.
            if line.first().is_some_and(|p| p.env.contains_key(OsStr::new("INNER"))) {
                break line;
            }
            assert!(Instant::now() < until, "the shell never started it");
            std::thread::sleep(Duration::from_millis(10));
        };
        // SAFETY: a signal to the process group made above.
        unsafe { libc::kill(-(shell.id() as i32), libc::SIGKILL) };
        shell.wait().unwrap();
        assert_eq!(line.len(), 2, "{:?}", line.iter().map(|p| p.pid).collect::<Vec<_>>());
        assert_eq!(line[1].pid, shell.id() as i32);
        assert!(line.iter().all(|p| p.env.get(OsStr::new("OUTER")).is_some_and(|v| v == "yes")));
        assert!(line_of(0).is_empty() && line_of(1).is_empty() && line_of(std::process::id() as i32).is_empty());
    }

    #[test]
    fn an_address_is_never_logged_whole() {
        assert_eq!(said("https://login.example.com/o?code=SECRET"), "https://login.example.com");
        assert_eq!(said("mailto:someone@example.com?body=http://x/"), "a mailto: address");
        assert_eq!(said("slack:SECRET"), "a slack: address");
        assert_eq!(said("claude://auth/SECRET"), "claude://auth");
        for none in ["SECRET", "", ":SECRET", "a b:SECRET", "a b://SECRET", "1x:SECRET", "SECRET?x=y:z"] {
            assert_eq!(said(none), "an address with no scheme", "{none:?}");
        }
    }

    #[test]
    fn why_a_link_stays_is_one_line_without_the_link() {
        for stays in [Stays::NoSession, Stays::SessionKeeps, Stays::NotOfTheWeb, Stays::ThisComputer, Stays::ComesBack("redirect_uri".into()), Stays::TooManyWaysBack, Stays::TooMany] {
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

    fn program(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        write(path, "#!/bin/sh\n");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// An installed browser: its entry in `dir`, and its program in `dir`'s `bin`.
    fn browser(dir: &Path, id: &str, name: &str) {
        let exec = dir.join("bin").join(name);
        program(&exec);
        write(
            &dir.join("applications").join(id),
            &format!("[Desktop Entry]\nType=Application\nName={name}\nName[id]={name} (id)\nIcon={name}\nExec={} %u\nMimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;\n", exec.display()),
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
        write(&data.join("applications/mimeinfo.cache"), "[MIME Cache]\nx-scheme-handler/https=chromium.desktop;firefox.desktop;\n");
        write(&other.join("applications/mimeinfo.cache"), "[MIME Cache]\nx-scheme-handler/https=vendor-browser.desktop;\n");
        let config = dir.join("home/.config");
        let lookup = |extra: &[(&str, &str)]| {
            let env = environment_in(&dir, extra);
            Lookup::new(&|k| env.get(k).cloned(), Some(&format!("{}:{}", data.display(), other.display())))
        };
        // Nothing said: the first of the first folder's cache.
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
        // No application's there, it is still the default by the next folder's entry; and one that is
        // hidden is a default to GIO like any other.
        write(&dir.join("home/.local/share/applications/firefox.desktop"), "[Desktop Entry]\nHidden=true\n");
        std::fs::remove_file(config.join("gnome-mimeapps.list")).unwrap();
        write(&config.join("mimeapps.list"), "[Default Applications]\nx-scheme-handler/https=firefox.desktop;chromium.desktop\n");
        let found = lookup(&[]).default_for("x-scheme-handler/https").unwrap();
        assert_eq!((found.id.as_str(), found.in_data_home), ("firefox.desktop", false));
        write(&dir.join("home/.local/share/applications/firefox.desktop"), "[Desktop Entry]\nType=Application\nHidden=true\n");
        assert!(lookup(&[]).default_for("x-scheme-handler/https").unwrap().in_data_home);
        // No default: an added association, less what was removed.
        write(&config.join("mimeapps.list"), "[Added Associations]\nx-scheme-handler/http=vendor-browser.desktop;\n[Removed Associations]\nx-scheme-handler/https=chromium.desktop;\n");
        assert_eq!(lookup(&[]).default_for("x-scheme-handler/http").unwrap().id, "vendor-browser.desktop");
        assert_eq!(lookup(&[]).default_for("x-scheme-handler/https").unwrap().id, "vendor-browser.desktop", "chromium removed, the first folder's firefox after the home's");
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
        // The stand-in: the same id, name and types as the default, and the opener to run, with the
        // browser's own command for what is not a link.
        let stand_in = std::fs::read_to_string(share.join("applications/firefox.desktop")).unwrap();
        assert!(stand_in.contains(&format!("Exec=\"{}\" --else {} %u\n", opener.display(), data.join("bin/firefox").display())), "{stand_in}");
        assert!(stand_in.contains("Name=firefox\n") && stand_in.contains("Name[id]=firefox (id)\n"), "{stand_in}");
        assert!(stand_in.contains("MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;\n"), "{stand_in}");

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

    /// An entry may have folders of its own (`XDG_CONFIG_HOME`, `XDG_DATA_DIRS`), and in them another
    /// default browser. What stands in for that of the applications that run already stays.
    #[test]
    fn an_application_with_folders_of_its_own_leaves_what_stands_in_for_the_others() {
        let dir = folder("own-folders");
        let (data, bare) = (dir.join("data"), dir.join("bare"));
        browser(&data, "firefox.desktop", "firefox");
        browser(&data, "chromium.desktop", "chromium");
        std::fs::create_dir_all(&bare).unwrap();
        let prefers = |config: &str, id: &str| {
            write(&dir.join(config).join("mimeapps.list"), &format!("[Default Applications]\nx-scheme-handler/https={id}\nx-scheme-handler/http={id}\n"));
        };
        prefers("home/.config", "firefox.desktop");
        prefers("own", "chromium.desktop");
        let mut links = Links::at(dir.join("spatiand-host-open"), &dir.join("links"), &dir.join("control")).unwrap();
        let host = environment_in(&dir, &[("XDG_DATA_DIRS", &data.display().to_string())]);
        let mut launch = |own: &[(&str, &Path)]| {
            let mut env: HashMap<String, String> = own.iter().map(|(k, v)| (k.to_string(), v.display().to_string())).collect();
            links.environment(&App::new("tool", "Tool", "/usr/bin/tool"), &mut env, &|k| host.get(k).cloned());
            assert_eq!(env["XDG_DATA_DIRS"].split(':').next(), Some(env[var::SHARE].as_str()));
            PathBuf::from(&env[var::SHARE])
        };
        let stood_in = |share: &Path| {
            let entries = std::fs::read_dir(share.join("applications")).unwrap().flatten();
            entries.map(|e| e.file_name().into_string().unwrap()).filter(|name| name.ends_with(".desktop")).collect::<Vec<_>>()
        };
        let usual = launch(&[]);
        let own = launch(&[("XDG_CONFIG_HOME", &dir.join("own"))]);
        let none = launch(&[("XDG_DATA_DIRS", &bare)]);
        assert_eq!(stood_in(&usual), ["firefox.desktop"]);
        assert_eq!(stood_in(&own), ["chromium.desktop"]);
        assert_eq!(stood_in(&none), [NO_BROWSER_ID]);
        // Each of these again has what the first of its kind had, and a default changed since is
        // followed for both.
        prefers("home/.config", "chromium.desktop");
        assert_eq!(launch(&[]), usual);
        assert_eq!(stood_in(&usual), ["chromium.desktop"]);
        assert_eq!(launch(&[("XDG_DATA_DIRS", &bare)]), none);
        assert_eq!(launch(&[("XDG_CONFIG_HOME", &dir.join("own"))]), own);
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
        // Said where GIO reads it, or it is no application for them at all.
        let cache = std::fs::read_to_string(dir.join("links/share/applications/mimeinfo.cache")).unwrap_or_default();
        for scheme in SCHEMES {
            assert_eq!(listed(&cache, "MIME Cache", scheme), [NO_BROWSER_ID], "{scheme}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Where no `mimeapps.list` names a default, GIO goes by each folder's `mimeinfo.cache` alone: it
    /// never reads an entry's own `MimeType`, and passes over what a folder's says of an id that a
    /// folder before it has -- which the stand-in's is.
    #[test]
    fn a_default_known_by_its_folders_cache_alone_is_still_one_once_it_is_stood_in_for() {
        let dir = folder("cache");
        let data = dir.join("data");
        browser(&data, "firefox.desktop", "firefox");
        browser(&data, "chromium.desktop", "chromium");
        write(
            &data.join("applications/mimeinfo.cache"),
            "[MIME Cache]\ntext/html=editor.desktop;firefox.desktop;\nx-scheme-handler/http=firefox.desktop;chromium.desktop;\nx-scheme-handler/https=firefox.desktop;chromium.desktop;\n",
        );
        let mut links = Links::at(dir.join("spatiand-host-open"), &dir.join("links"), &dir.join("control")).unwrap();
        let host = environment_in(&dir, &[("XDG_DATA_DIRS", &data.display().to_string())]);
        links.environment(&App::new("tool", "Tool", "/usr/bin/tool"), &mut HashMap::new(), &|k| host.get(k).cloned());
        let applications = dir.join("links/share/applications");
        assert!(applications.join("firefox.desktop").is_file());
        let cache = std::fs::read_to_string(applications.join("mimeinfo.cache")).expect("the stand-in's folder has a cache of its own");
        for scheme in SCHEMES {
            assert_eq!(listed(&cache, "MIME Cache", scheme), ["firefox.desktop", "chromium.desktop"], "{scheme}");
        }
        // What else it opens it is listed for where it was, not before the others.
        assert_eq!(listed(&cache, "MIME Cache", "text/html"), ["editor.desktop", "firefox.desktop"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// GLib's own list, from before the specification had one: GIO and xdg-mime both read it still,
    /// after a folder's `mimeapps.list` and before its cache.
    #[test]
    fn a_folders_defaults_list_names_a_default_too() {
        let dir = folder("defaults-list");
        let data = dir.join("data");
        for name in ["chromium", "falkon", "firefox"] {
            browser(&data, &format!("{name}.desktop"), name);
        }
        let env = environment_in(&dir, &[]);
        let found = || Lookup::new(&|k| env.get(k).cloned(), data.to_str()).default_for("x-scheme-handler/https").unwrap().id;
        let applications = data.join("applications");
        write(&applications.join("mimeinfo.cache"), "[MIME Cache]\nx-scheme-handler/https=chromium.desktop;falkon.desktop;firefox.desktop;\n");
        write(&applications.join("defaults.list"), "[Default Applications]\nx-scheme-handler/https=firefox.desktop\n");
        assert_eq!(found(), "firefox.desktop");
        write(&applications.join("mimeapps.list"), "[Default Applications]\nx-scheme-handler/https=falkon.desktop\n");
        assert_eq!(found(), "falkon.desktop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An entry put in the user's own folder by hand, whose cache nobody made again: GIO does not
    /// know it for a browser, and opens links with the system's.
    #[test]
    fn a_browser_that_no_cache_names_is_not_the_default() {
        let dir = folder("no-cache");
        let data = dir.join("data");
        browser(&data, "chromium.desktop", "chromium");
        write(&data.join("applications/mimeinfo.cache"), "[MIME Cache]\nx-scheme-handler/http=chromium.desktop;\nx-scheme-handler/https=chromium.desktop;\n");
        browser(&dir.join("home/.local/share"), "firefox.desktop", "firefox");
        let env = environment_in(&dir, &[]);
        let found = Lookup::new(&|k| env.get(k).cloned(), data.to_str()).default_for("x-scheme-handler/https").unwrap();
        assert_eq!((found.id.as_str(), found.in_data_home), ("chromium.desktop", false));
        // A copy of the system's there hides the system's, and is not named either: the next one.
        browser(&dir.join("home/.local/share"), "chromium.desktop", "chromium");
        browser(&data, "falkon.desktop", "falkon");
        write(&data.join("applications/mimeinfo.cache"), "[MIME Cache]\nx-scheme-handler/http=chromium.desktop;falkon.desktop;\nx-scheme-handler/https=chromium.desktop;falkon.desktop;\n");
        write(&data.join("applications/mimeapps.list"), "[Added Associations]\nx-scheme-handler/https=chromium.desktop;\n");
        let lookup = Lookup::new(&|k| env.get(k).cloned(), data.to_str());
        assert_eq!(lookup.default_for("x-scheme-handler/https").unwrap().id, "falkon.desktop");
        let cache = stand_in_cache(&lookup, &[("x-scheme-handler/https", "falkon.desktop".into())]);
        assert_eq!(cache, "[MIME Cache]\nx-scheme-handler/http=falkon.desktop;\nx-scheme-handler/https=falkon.desktop;\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A browser taken away by hand, or on a drive that is not there, leaves its entry behind. GIO takes
    /// no entry whose program is not there, nor one that is not whole, and goes on to the next: what is
    /// said here of each is what `gio mime` said of it (GLib 2.88.0).
    #[test]
    fn a_browser_whose_program_is_gone_is_not_the_default() {
        let dir = folder("gone");
        let (data, later) = (dir.join("data"), dir.join("later"));
        browser(&data, "firefox.desktop", "firefox");
        browser(&data, "chromium.desktop", "chromium");
        let bin = data.join("bin");
        program(&bin.join("a b/there"));
        program(&bin.join("sub/inner"));
        write(&bin.join("text"), "");
        let list = dir.join("home/.config/mimeapps.list");
        write(&list, "[Default Applications]\nx-scheme-handler/https=firefox.desktop;chromium.desktop\n");
        let env = environment_in(&dir, &[("PATH", &format!("/usr/bin:{}", bin.display()))]);
        let dirs = format!("{}:{}", data.display(), later.display());
        let found = || Lookup::new(&|k| env.get(k).cloned(), Some(&dirs)).default_for("x-scheme-handler/https");
        let entry = data.join("applications/firefox.desktop");
        let (b, head) = (bin.display(), "[Desktop Entry]\nType=Application\nName=F\n");
        for (text, taken) in [
            (format!("{head}Exec={b}/firefox %u\n"), true),
            (format!("{head}Exec={b}/gone %u\n"), false),
            (format!("{head}Exec=firefox %u\n"), true),
            (format!("{head}Exec=gone %u\n"), false),
            (format!("{head}Exec={b}/text %u\n"), false),
            (format!("{head}Exec={b} %u\n"), false),
            (format!("{head}TryExec={b}/gone\nExec={b}/firefox %u\n"), false),
            (format!("{head}TryExec={b}/firefox\nExec={b}/gone %u\n"), false),
            (format!("{head}TryExec=\nExec={b}/firefox %u\n"), true),
            (format!("{head}TryExec={b}/firefox \nExec={b}/firefox %u\n"), false),
            // The program is the first word, as a shell has it, of a value as a key file has it.
            (format!("{head}Exec=\"{b}/a b/there\" %u\n"), true),
            (format!("{head}Exec='{b}/a b/there' %u\n"), true),
            (format!("{head}Exec={b}/a\\\\ b/there %u\n"), true),
            (format!("{head}Exec=\"{b}/a\\sb/there\" %u\n"), true),
            (format!("{head}Exec={b}/a b/there %u\n"), false),
            (format!("{head}Exec=env X=1 {b}/gone %u\n"), true),
            (format!("{head}Exec={b}/firefox \"%u\n"), false),
            (format!("{head}Exec={b}/firefox # \"%u\n"), true),
            (format!("{head}Exec={b}/firefox %u \\\\\n"), false),
            (format!("{head}Exec=\"\" %u\n"), false),
            (format!("{head}Exec={b}/gone %u\nExec={b}/firefox %u\n"), true),
            (head.to_string(), true),
            // From the entry's own folder too.
            (format!("{head}Path={b}\nExec=sub/inner %u\n"), true),
            (format!("{head}Path={b}/sub\nExec=inner %u\n"), true),
            (format!("{head}Exec=inner %u\n"), false),
            (format!("{head}Path={b}/nowhere\nExec=firefox %u\n"), true),
            // An application's entry, first in a file that is one.
            (format!("[Desktop Entry]\nExec={b}/firefox %u\n"), false),
            (format!("[Desktop Entry]\nType=Link\nExec={b}/firefox %u\n"), false),
            (format!("[Other]\nx=y\n{head}Exec={b}/firefox %u\n"), false),
            (format!("# a remark\n\n{head}Exec={b}/firefox %u\n[Other]\nExec={b}/gone\n"), true),
            (format!("x=y\n{head}Exec={b}/firefox %u\n"), false),
            (format!("{head}Exec={b}/firefox %u\nnonsense\n"), false),
            (format!("[Desktop Entry]  \r\n Type = Application\r\n Exec = {b}/firefox %u\r\n"), true),
            (String::new(), false),
            (format!("{head}Hidden=true\nExec={b}/firefox %u\n"), true),
        ] {
            write(&entry, &text);
            assert_eq!(found().unwrap().id, if taken { "firefox.desktop" } else { "chromium.desktop" }, "{text}");
        }
        // Letters of an older alphabet, in what is not the program, are nothing to it.
        std::fs::write(&entry, [b"# caf\xe9\n", format!("{head}Exec={b}/firefox %u\n").as_bytes()].concat()).unwrap();
        assert_eq!(found().unwrap().id, "firefox.desktop");
        // One it takes in a later folder, under the same id, is the one.
        browser(&later, "firefox.desktop", "firefox");
        write(&entry, &format!("{head}Exec={b}/gone %u\n"));
        assert_eq!(found().unwrap().path, later.join("applications/firefox.desktop"));
        std::fs::remove_file(&entry).unwrap();
        std::os::unix::fs::symlink(dir.join("nowhere"), &entry).unwrap();
        assert_eq!(found().unwrap().path, later.join("applications/firefox.desktop"));
        // But what a folder's cache says of an id counts only if no folder before it has that at all.
        std::fs::remove_file(&list).unwrap();
        write(&later.join("applications/mimeinfo.cache"), "[MIME Cache]\nx-scheme-handler/https=firefox.desktop;\n");
        assert_eq!(found(), None);
        std::fs::remove_file(&entry).unwrap();
        assert_eq!(found().unwrap().path, later.join("applications/firefox.desktop"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_way_back_that_is_the_whole_query_may_have_a_query_of_its_own() {
        let said = |url: &str| decide(url, Session::Opens, 0);
        assert_eq!(said("https://a.example/in?http://localhost:8123/back"), Ok(vec![8123]));
        assert_eq!(said("https://a.example/in?http://localhost:8123/back?state=1"), Ok(vec![8123]));
        assert_eq!(said("https://a.example/in?http%3A%2F%2Flocalhost%3A8123%2Fback%3Fstate%3D1=2"), Ok(vec![8123]));
        assert_eq!(said("https://a.example/in?claude://back?state=1"), Err(Stays::ComesBack("(unnamed)".into())));
        assert_eq!(said("https://a.example/#claude://back?state=1"), Err(Stays::ComesBack("(unnamed)".into())));
    }

    #[test]
    fn a_stand_in_carries_the_browsers_own_command() {
        let dir = folder("own-command");
        let entry = dir.join("browser.desktop");
        let exec = |own: &str| {
            write(&entry, &format!("[Desktop Entry]\nType=Application\nName=Browser\n{own}\n[Desktop Action new-window]\nExec=other %u\n"));
            let text = stand_in_entry(Path::new("/bin/opener"), "browser.desktop", Some(&entry)).unwrap();
            desktop_group(&text, "Desktop Entry").into_iter().find(|(key, _)| key == "Exec").unwrap().1
        };
        // One address at a time, as the opener takes them, whatever the browser itself takes.
        assert_eq!(exec("Exec=/usr/bin/google-chrome-stable %U"), "/bin/opener --else /usr/bin/google-chrome-stable %u");
        assert_eq!(exec("Exec=/usr/bin/flatpak run --file-forwarding org.a.B @@u %U @@"), "/bin/opener --else /usr/bin/flatpak run --file-forwarding org.a.B @@u %u @@");
        // Nothing to run that takes an address: the opener alone.
        assert_eq!(exec("Exec=/usr/bin/viewer %F"), "/bin/opener %u");
        assert_eq!(exec("DBusActivatable=true"), "/bin/opener %u");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What GIO starts from the browser's own entry is what the opener starts from the stand-in's.
    #[test]
    fn a_stand_in_starts_the_browser_as_its_own_entry_does() {
        let dir = folder("own-start");
        let entry = dir.join("browser.desktop");
        let work = dir.join("a work");
        program(&work.join("bin/browser"));
        let (w, e, spaced) = (work.display(), entry.display(), work.display().to_string().replace(' ', "\\s"));
        for (own, command, path) in [
            // GIO looks for the program in the entry's own folder before PATH, where alone the opener does.
            (format!("Path={w}\nExec=bin/browser %U"), format!("--else \"{w}/bin/browser\" %u"), Some(w.to_string())),
            (format!("Path={w}/bin\nExec=browser --title 'a b' %u"), format!("--else \"{w}/bin/browser\" --title 'a b' %u"), Some(format!("{w}/bin"))),
            (format!("Path={spaced}/bin\nExec=\"browser\" %u"), format!("--else \"{w}/bin/browser\" %u"), Some(format!("{spaced}/bin"))),
            (format!("Path={w}\nExec=browser %u"), "--else browser %u".into(), Some(w.to_string())),
            (format!("Path={w}\nExec=/usr/bin/browser %u"), "--else /usr/bin/browser %u".into(), Some(w.to_string())),
            ("Exec=browser %u".into(), "--else browser %u".into(), None),
            // Nothing at all of an entry whose folder is not there: the links would stop with it.
            (format!("Path={w}/gone\nExec=/usr/bin/browser %u"), "--else /usr/bin/browser %u".into(), None),
            (format!("Path={w}/bin/browser\nExec=/usr/bin/browser %u"), "--else /usr/bin/browser %u".into(), None),
            ("Path=somewhere\nExec=/usr/bin/browser %u".into(), "--else /usr/bin/browser %u".into(), None),
            ("Path=\nExec=/usr/bin/browser %u".into(), "--else /usr/bin/browser %u".into(), None),
            // The opener has no terminal to give one that needs it.
            ("Terminal=true\nExec=/usr/bin/w3m %u".into(), "%u".into(), None),
            ("Terminal=false\nExec=/usr/bin/browser %u".into(), "--else /usr/bin/browser %u".into(), None),
            // Its own entry is what %k is; and what is written as text stays that.
            ("Exec=/usr/bin/browser --entry %k %u".into(), format!("--else /usr/bin/browser --entry {e} %u"), None),
            ("Exec=/usr/bin/browser --title 100%%Up%%k %U".into(), "--else /usr/bin/browser --title 100%%Up%%k %u".into(), None),
            ("Exec=/usr/bin/browser %%U".into(), "%u".into(), None),
            ("Exec=/usr/bin/browser \"\\\\$HOME\" 'a\\tb' %u".into(), "--else /usr/bin/browser \"\\\\$HOME\" 'a\\tb' %u".into(), None),
        ] {
            write(&entry, &format!("[Desktop Entry]\nType=Application\nName=Browser\n{own}\n"));
            let text = stand_in_entry(Path::new("/bin/opener"), "browser.desktop", Some(&entry)).unwrap();
            let said = desktop_group(&text, "Desktop Entry");
            let one = |key: &str| said.iter().find(|(k, _)| k == key).map(|(_, value)| value.clone());
            assert_eq!((one("Exec"), one("Path")), (Some(format!("/bin/opener {command}")), path), "{own}");
            assert_eq!(one("Terminal").as_deref(), Some("false"));
        }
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
