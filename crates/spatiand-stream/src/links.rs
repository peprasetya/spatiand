//! **Whether a link an application on a host asks to open goes to the device, and what is kept of
//! those that went**: the deciding part of it, one for every host -- the Linux one
//! (`spatiand-host`'s `links`, whose top says how a link gets there and what becomes of it) and the
//! Mac as one (`spatiand-mac-core`'s `links`). What a host opens a link with, and how it knows who
//! asked, is its own.
//!
//! **What goes, and what stays** ([`decide`]). A link goes to the session only if all of these hold:
//!
//! * a session is attached and said it opens links (`ClientMessage::Links`: it has SpatiMesh);
//! * it may cross ([`link_may_cross`]) -- the session asks the same again;
//! * its own host is not this computer ([`is_this_computer`]);
//! * none of its parameters is a way back to this computer that the device cannot stand in for; one
//!   to `http://localhost:PORT` crosses with the link ([`crate::way_back`], [`WaysBack`]);
//! * no more than [`SENT_AT_MOST`] went in the last [`SENT_WITHIN`], from the whole host.
//!
//! A link is what signs somebody in as often as not: nothing here writes one whole anywhere, and
//! no reason has any of it but a parameter's name. Every time is the caller's own `Instant`.

use std::collections::VecDeque;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::control::{link_may_cross, LINK_LONGEST};
use crate::way_back::{LOWEST_PORT, MOST_PORTS, STREAMS_AT_ONCE};

/// How many links may go to the device in [`SENT_WITHIN`]. A person opens one at a time.
pub const SENT_AT_MOST: usize = 5;
pub const SENT_WITHIN: Duration = Duration::from_secs(10);

/// How many links that crossed are kept, for `LinkHere` and for the session's end: more than can wait
/// at a device with no display to show them on (eight, the room's `LINKS_WAITING`) and then go into a
/// connection that has died before that is known ([`SENT_AT_MOST`] in [`SENT_WITHIN`], for
/// `transport::IDLE_TIMEOUT_MS`), so that every one of those is still here to be opened here.
pub const CROSSED_KEPT: usize = 24;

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

/// **What a host keeps of the links that went to the device**: how many lately, those that may come back, and the ways back of
/// their sign-ins. A host has one, for the session that is in.
#[derive(Default)]
pub struct Sent {
    /// When links were sent, by any application of this host's.
    when: VecDeque<Instant>,
    /// The number of the last one.
    last: u32,
    /// The links that crossed in this session, newest last, [`CROSSED_KEPT`] at most.
    crossed: VecDeque<Crossed>,
    /// The ways back offered to the session, shared with the network thread.
    pub ways: WaysBack,
    /// Whether the session says of each link that it has it (`ClientMessage::Links`'s `says_had`):
    /// one built before that does not, and is not waited for.
    pub says_had: bool,
}

impl Sent {
    /// Whether this link goes ([`decide`]), at `now`: with the ports its sign-in comes back to.
    pub fn may(&mut self, url: &str, session: Session, now: Instant) -> Result<Vec<u16>, Stays> {
        decide(url, session, lately(&mut self.when, now))
    }

    /// It goes, from the application `app`: counted, kept for its `LinkHere`, and given its number.
    pub fn goes(&mut self, app: &str, url: &str, now: Instant) -> u32 {
        self.when.push_back(now);
        self.last = self.last.wrapping_add(1).max(1);
        if self.crossed.len() >= CROSSED_KEPT {
            self.crossed.pop_front();
        }
        self.crossed.push_back(Crossed { id: self.last, app: app.into(), url: url.into(), at: now, unsaid: self.says_had });
        self.last
    }

    /// The session has the link `id`.
    pub fn had(&mut self, id: u32) {
        if let Some(crossed) = self.crossed.iter_mut().find(|c| c.id == id) {
            crossed.unsaid = false;
        }
    }

    /// The link `id`, to be opened here: kept no longer, and its ways back closed.
    pub fn take(&mut self, id: u32) -> Option<Crossed> {
        self.ways.close(id);
        let at = self.crossed.iter().position(|c| c.id == id)?;
        self.crossed.remove(at)
    }

    /// The session went, or another came: what crossed to it, and its ways back, are let go of.
    /// The links it says of each that it has it, and never said it of, oldest first: they did not
    /// arrive, and the caller opens them here.
    pub fn session_changed(&mut self) -> Vec<Crossed> {
        self.ways.forget();
        self.says_had = false;
        self.crossed.drain(..).filter(|c| c.unsaid).collect()
    }

    /// The links that are kept.
    pub fn kept(&self) -> impl Iterator<Item = &Crossed> {
        self.crossed.iter()
    }
}

/// **The ways back this host offered the session**: which ports of its loopback, for which link,
/// until when -- shared with the network thread, which carries a session's way-back stream only to
/// a port offered to that same session and not yet closed or past its time
/// ([`crate::way_back`]). Never written anywhere.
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

/// How many of these went by in the last [`SENT_WITHIN`] before `now`; those of before that are dropped.
pub fn lately(times: &mut VecDeque<Instant>, now: Instant) -> usize {
    while times.front().is_some_and(|at| now.saturating_duration_since(*at) >= SENT_WITHIN) {
        times.pop_front();
    }
    times.len()
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn why_a_link_stays_is_one_line_without_the_link() {
        for stays in [Stays::NoSession, Stays::SessionKeeps, Stays::NotOfTheWeb, Stays::ThisComputer, Stays::ComesBack("redirect_uri".into()), Stays::TooManyWaysBack, Stays::TooMany] {
            let why = stays.why();
            assert!(!why.is_empty() && !why.contains('\n'), "{why:?}");
        }
        let url = "https://login.example.com/?redirect_uri=claude%3A%2F%2Fcb&code=SECRET";
        let why = opens(url).unwrap_err().why();
        assert!(!why.contains("SECRET") && !why.contains("claude"), "{why}");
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
}
