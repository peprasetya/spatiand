//! A Vibrefy server, through the client the Vibrefy port already had (`vibrefy-api`).
//!
//! Vibrefy says nothing about a film but its name and where the wearer left it, so a film's
//! layout is read from its name, as the port read it. Signing in is by pairing: this device
//! shows eight digits, and a device already signed in approves them.
//!
//! A pairing lasts hours, not for ever. When the server says, in its unmistakable way (a
//! JSON 401), that the session is over, the source says it has [`expired`](Source::expired)
//! and is let go of; its address is kept so that pairing again is only a new code.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use vibrefy_api::client::{ApiError, VibrefyClient};
use vibrefy_api::models::MediaItem;

use super::{Dice, Item, Picture, Play, Source, Watching};

/// What is kept of a server between sessions: its address and the session's cookies.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Account {
    pub address: String,
    pub account: Option<String>,
    pub cookies: BTreeMap<String, String>,
}

pub struct Server {
    client: VibrefyClient,
    account: Account,
    /// The server has said this session is not signed in.
    ended: AtomicBool,
}

const WATCHING: &str = "\u{1}watching";
const RANDOM: &str = "\u{1}random";

fn item(media: &MediaItem) -> Item {
    let folder = media.kind.is_browsable();
    Item {
        key: media.path.clone(),
        title: if folder { media.name.clone() } else { crate::library::title(&media.name) },
        detail: if folder { None } else { crate::library::told_by_name(&media.name) },
        folder,
        name: media.name.clone(),
        aspect: (!folder).then_some(16.0 / 9.0),
        // The server keeps where a film was left and not how long it is.
        progress: (media.resume_seconds > 0).then_some(0.5),
        resume: media.resume_seconds.max(0) as f64,
        layout: None,
        pictured: media.has_artwork(),
        modified: media.modified,
        path: None,
        parent: None,
    }
}

impl Server {
    pub fn new(account: Account) -> Server {
        let client = VibrefyClient::new(&account.address);
        client.restore_cookies(account.cookies.clone());
        Server { client, account, ended: AtomicBool::new(false) }
    }

    /// An answer from the JSON surface, as words; a 401 also marks the session over. Only
    /// that surface's answers come through here: its 401 cannot be a passing network
    /// failure, where the pictures' and the session-in-the-path endpoints' can.
    fn heard<T>(&self, answer: Result<T, ApiError>) -> Result<T, String> {
        answer.map_err(|e| {
            if matches!(e, ApiError::NotAuthenticated) {
                self.ended.store(true, Ordering::Relaxed);
            }
            e.to_string()
        })
    }

    /// Films from here and there in the library, in no order: the server keeps no such list
    /// (its web page shuffles one folder), so this wanders -- a folder chosen at random, and
    /// from it another, for a dozen folders or so -- and shuffles what it passed.
    fn random(&self) -> Result<Vec<Item>, String> {
        let mut dice = Dice::new();
        let mut films: Vec<Item> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let top: Vec<MediaItem> = self.heard(self.client.browse(""))?.items().cloned().collect();
        let mut folders: Vec<MediaItem> = top.iter().filter(|m| m.kind.is_browsable()).cloned().collect();
        films.extend(top.iter().filter(|m| m.is_video()).map(item));
        for _ in 0..12 {
            if folders.is_empty() || films.len() >= 60 {
                break;
            }
            let folder = folders.swap_remove(dice.below(folders.len()));
            if !seen.insert(folder.path.clone()) {
                continue;
            }
            // A folder that will not open is one fewer to choose from, not the end of it.
            let Ok(listing) = self.client.browse(&folder.path) else { continue };
            for media in listing.items() {
                if media.kind.is_browsable() {
                    folders.push(media.clone());
                } else if media.is_video() {
                    films.push(item(media));
                }
            }
        }
        let mut unique = std::collections::HashSet::new();
        films.retain(|film| unique.insert(film.key.clone()));
        dice.shuffle(&mut films);
        films.truncate(24);
        Ok(films)
    }

    /// A client not yet signed in, to pair with.
    pub fn client(address: &str) -> VibrefyClient {
        VibrefyClient::new(address)
    }

    /// What to keep of a client that has just been paired.
    pub fn account_of(client: &VibrefyClient, account: Option<String>) -> Account {
        Account { address: client.base_url().to_string(), account, cookies: client.cookies() }
    }
}

impl Source for Server {
    fn label(&self) -> String {
        let address = self.account.address.trim_end_matches('/');
        let host = address.split_once("://").map_or(address, |(_, rest)| rest);
        let host = host.split([':', '/']).next().unwrap_or(host);
        // Two accounts on one server are two sources, and say whose each is.
        match self.account.account.as_deref().map(|who| who.split('@').next().unwrap_or(who)) {
            Some(who) if !who.is_empty() => format!("Vibrefy \u{b7} {host} \u{b7} {who}"),
            _ => format!("Vibrefy \u{b7} {host}"),
        }
    }

    fn list(&self, folder: Option<&Item>) -> Result<Vec<Item>, String> {
        match folder {
            Some(folder) if folder.key == RANDOM => self.random(),
            Some(folder) if folder.key == WATCHING => {
                // The stream addresses need the session's number, which only a listing gives.
                self.heard(self.client.browse(""))?;
                Ok(self.heard(self.client.watching())?.iter().filter(|m| m.is_video()).map(item).collect())
            }
            _ => {
                let listing = self.heard(self.client.browse(folder.map_or("", |f| f.key.as_str())))?;
                let mut seen = std::collections::HashSet::new();
                let mut items: Vec<Item> = Vec::new();
                if folder.is_none() && self.client.watching().is_ok_and(|w| !w.is_empty()) {
                    items.push(Item { key: WATCHING.into(), title: "Continue watching".into(), folder: true, ..Item::default() });
                }
                if folder.is_none() {
                    items.push(Item { key: RANDOM.into(), title: "Something at random".into(), folder: true, ..Item::default() });
                }
                // A thing may be on more than one of the server's shelves; here it is once.
                items.extend(listing.items().filter(|m| m.kind.is_browsable() || m.is_video()).filter(|m| seen.insert(m.path.clone())).map(item));
                Ok(items)
            }
        }
    }

    fn unfinished(&self) -> Vec<Item> {
        // Asked of every server whenever home is shown, and so where an ended session is
        // found out: the listing is asked each time, not only before the first.
        if self.heard(self.client.browse("")).is_err() {
            return Vec::new();
        }
        self.heard(self.client.watching()).map(|films| films.iter().filter(|m| m.is_video()).map(item).collect()).unwrap_or_default()
    }

    fn expired(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }

    fn picture(&self, item: &Item) -> Option<Picture> {
        let bytes = self.client.image(&self.client.thumb_url(&item.key)).ok().flatten()?;
        Some(Picture::Encoded(bytes))
    }

    fn play(&self, item: &Item) -> Result<Play, String> {
        if self.client.session_id().is_none() {
            self.heard(self.client.browse(""))?;
        }
        Ok(Play { url: self.client.stream_url(&item.key).map_err(|e| e.to_string())?, options: Vec::new(), path: None })
    }

    /// The folder a film is in is its library path up to its name, as the web player's
    /// `sibling_path` takes it: listed as any folder is (`/files/<folder>`).
    fn folder_of(&self, item: &Item) -> Option<Item> {
        if item.folder || item.key.starts_with('\u{1}') || item.key.is_empty() {
            return None;
        }
        let key = vibrefy_api::episodes::sibling_path(&item.key, "");
        Some(Item { key: key.trim_end_matches('/').to_string(), folder: true, ..Item::default() })
    }

    fn watching(&self, item: &Item, what: Watching) {
        let key = format!("files/{}", item.key);
        let seconds = match what {
            Watching::Started => return,
            Watching::At { seconds, .. } | Watching::Stopped { seconds, .. } => seconds as i64,
            Watching::Finished => vibrefy_api::progress::FINISHED,
        };
        if let Err(e) = self.heard(self.client.save_progress(&key, seconds)) {
            log::warn!("{}: {e}", self.label());
        }
    }
}

/// The host of `url` if it is an address of `schemes` that names nothing but a host (and a
/// port) before its path: no user name -- "https://server@elsewhere/" goes elsewhere -- and no
/// spaces, backslashes or control characters anywhere, which browsers read in ways of their own.
fn host_of(url: &str, schemes: &[&str]) -> Option<String> {
    if url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\') {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    if !schemes.iter().any(|s| s.eq_ignore_ascii_case(scheme)) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split_once(']')?.0,
        None => authority.rsplit_once(':').map_or(authority, |(host, _)| host),
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Whether the sign-in link a Vibrefy server gave (`request_pairing_link`) may be opened in
/// SpatiMesh: an https address on the host of the server the wearer is pairing with
/// (`server`, the client's address). It comes from the server and was opened unlooked at: any
/// address it said -- another site, a page of the wearer's own machine, a `file:` -- was opened
/// in a browser holding the wearer's sign-ins. Anything else is refused, said in the log, and the
/// code shown beside it stays the way to pair.
pub fn sign_in_link_allowed(link: &str, server: &str) -> Result<(), String> {
    let expected = host_of(server, &["http", "https"]).ok_or_else(|| format!("the server's address {server} names no host"))?;
    match host_of(link, &["https"]) {
        Some(host) if host == expected => Ok(()),
        Some(host) => Err(format!("its host {host} is not the server's, {expected}")),
        None => Err("it is not an https address of a host alone".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only an https link on the server's own host is opened; another host, http, a user name in
    /// front of another host, a `file:` or `javascript:` address are not.
    #[test]
    fn only_the_servers_own_https_sign_in_link_is_opened() {
        let server = "https://Media.Example.com/";
        assert_eq!(sign_in_link_allowed("https://media.example.com/pairlink/abc", server), Ok(()));
        assert_eq!(sign_in_link_allowed("https://media.example.com:8443/pairlink/abc", "http://media.example.com:8080/"), Ok(()));
        for refused in [
            "http://media.example.com/pairlink/abc",
            "https://evil.example.net/pairlink/abc",
            "https://media.example.com@evil.example.net/pairlink",
            "https://media.example.com.evil.example.net/",
            "https://evil.example.net\\@media.example.com/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://media.example.com /x",
            "",
        ] {
            assert!(sign_in_link_allowed(refused, server).is_err(), "{refused} was let through");
        }
        assert_eq!(sign_in_link_allowed("https://[::1]:8443/p", "https://[::1]/"), Ok(()));
    }

    #[test]
    fn a_film_is_in_the_folder_its_library_path_names() {
        let server = Server::new(Account { address: "http://127.0.0.1:9".into(), account: None, cookies: BTreeMap::new() });
        let film = |key: &str| Item { key: key.into(), ..Item::default() };
        let folder = |key: &str| server.folder_of(&film(key)).map(|folder| folder.key);
        assert_eq!(folder("TV/Show/Show s01e01.mkv").as_deref(), Some("TV/Show"));
        assert_eq!(folder("Show s01e01.mkv").as_deref(), Some(""));
        // What the source makes up is in no folder.
        assert_eq!(folder(WATCHING), None);
    }
}
