//! Jellyfin and Emby, which are one server twice: Jellyfin began as Emby, and what a player
//! needs of either -- sign in, list, picture, stream, say how far -- is still the same calls.
//!
//! The film is played as it is on the server's disk (`static=true`): nothing is transcoded,
//! so a 3D film's frame arrives with both its eyes and a sphere arrives whole. Who is asking is
//! said in headers, for the film as for every other request: never in an address, which the log
//! and an error on the screen show.

use std::time::Duration;

use serde_json::{json, Value};

use super::{Item, Picture, Play, Source, Watching};
use spatiand_media::{Packing, Projection, StereoLayout, VideoLayout};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Flavour {
    Jellyfin,
    Emby,
}

impl Flavour {
    pub fn label(self) -> &'static str {
        match self {
            Flavour::Jellyfin => "Jellyfin",
            Flavour::Emby => "Emby",
        }
    }
}

/// What is kept of a server between sessions. A token, never the password.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Account {
    pub flavour: Flavour,
    /// With its scheme and no slash at its end.
    pub address: String,
    pub user: String,
    pub user_id: String,
    pub token: String,
    /// This device's name for itself to the server, made once.
    pub device: String,
}

pub struct Server {
    account: Account,
    agent: ureq::Agent,
}

/// The key of the folder that is not a folder on the server: what is part watched.
const RESUME: &str = "\u{1}resume";

fn agent() -> ureq::Agent {
    super::agent(Duration::from_secs(8), Duration::from_secs(25))
}

/// An address as typed, made whole: a scheme if it has none, the usual port if it has none
/// and is not a name that plainly sits behind a proxy.
pub fn address(typed: &str) -> String {
    let typed = typed.trim().trim_end_matches('/');
    let with_scheme = if typed.contains("://") { typed.to_string() } else { format!("http://{typed}") };
    let after = with_scheme.split_once("://").map_or("", |(_, rest)| rest);
    let host = after.split('/').next().unwrap_or("");
    let has_port = host.rsplit_once(':').is_some_and(|(_, port)| port.chars().all(|c| c.is_ascii_digit()) && !port.is_empty());
    if has_port || with_scheme.starts_with("https://") || after.contains('/') {
        with_scheme
    } else {
        format!("{with_scheme}:8096")
    }
}

fn identity(device: &str, token: Option<&str>) -> String {
    let host = std::env::var("HOSTNAME").ok().filter(|h| !h.is_empty()).unwrap_or_else(|| "Spatiand".into());
    let mut said = format!(
        "MediaBrowser Client=\"SpatiReel\", Device=\"{}\", DeviceId=\"{device}\", Version=\"{}\"",
        host.replace('"', ""),
        env!("CARGO_PKG_VERSION")
    );
    if let Some(token) = token {
        said.push_str(&format!(", Token=\"{token}\""));
    }
    said
}

fn prefix(flavour: Flavour) -> &'static str {
    match flavour {
        Flavour::Jellyfin => "",
        Flavour::Emby => "/emby",
    }
}

fn failure(what: &str, error: ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(401) => "the server did not accept that name and password".to_string(),
        ureq::Error::StatusCode(code) => format!("{what}: the server answered {code}"),
        e => format!("{what}: {}", super::words(&e)),
    }
}

/// Sign in, and come back with what is kept.
pub fn sign_in(flavour: Flavour, typed_address: &str, user: &str, password: &str, device: &str) -> Result<Account, String> {
    let address = address(typed_address);
    let url = format!("{address}{}/Users/AuthenticateByName", prefix(flavour));
    let said = identity(device, None);
    let reply: Value = agent()
        .post(&url)
        // Both names for the same header: Emby reads the second, Jellyfin either.
        .header("Authorization", &said)
        .header("X-Emby-Authorization", &said)
        .send_json(json!({ "Username": user, "Pw": password }))
        .map_err(|e| failure("could not sign in", e))?
        .into_body()
        .into_with_config()
        .limit(super::JSON_LIMIT)
        .read_json()
        .map_err(|e| format!("the server's answer could not be read: {}", super::words(&e)))?;
    let token = reply["AccessToken"].as_str().ok_or("the server gave no token")?.to_string();
    let user_id = reply["User"]["Id"].as_str().ok_or("the server did not say who was signed in")?.to_string();
    let name = reply["User"]["Name"].as_str().unwrap_or(user).to_string();
    Ok(Account { flavour, address, user: name, user_id, token, device: device.to_string() })
}

/// What the server's own word for a 3D film's packing means.
pub fn layout_of(format: &str) -> Option<VideoLayout> {
    let (stereo, packing) = match format {
        "HalfSideBySide" => (StereoLayout::SideBySide, Packing::Half),
        "FullSideBySide" => (StereoLayout::SideBySide, Packing::Full),
        "HalfTopAndBottom" => (StereoLayout::OverUnder, Packing::Half),
        "FullTopAndBottom" => (StereoLayout::OverUnder, Packing::Full),
        _ => return None,
    };
    Some(VideoLayout { projection: Projection::Flat, stereo, packing })
}

const TICKS: f64 = 10_000_000.0;

/// One of the server's items as one of ours.
pub fn item(value: &Value) -> Option<Item> {
    let key = value["Id"].as_str()?.to_string();
    let kind = value["Type"].as_str().unwrap_or("");
    let folder = value["IsFolder"].as_bool().unwrap_or(false) || matches!(kind, "Series" | "Season" | "BoxSet" | "Folder" | "CollectionFolder" | "UserView");
    let name = value["Name"].as_str().unwrap_or("").to_string();
    let title = match (kind, value["IndexNumber"].as_i64()) {
        ("Episode", Some(number)) => format!("{number}. {name}"),
        _ => name.clone(),
    };
    let detail = match kind {
        "Episode" => value["SeriesName"].as_str().map(|series| match value["ParentIndexNumber"].as_i64() {
            Some(season) => format!("{series} \u{b7} Season {season}"),
            None => series.to_string(),
        }),
        _ => value["ProductionYear"].as_i64().map(|year| year.to_string()),
    };
    let ticks = value["RunTimeTicks"].as_f64().unwrap_or(0.0);
    let at = value["UserData"]["PlaybackPositionTicks"].as_f64().unwrap_or(0.0);
    let played = value["UserData"]["Played"].as_bool().unwrap_or(false);
    let progress = if !folder && played && at == 0.0 {
        Some(1.0)
    } else if ticks > 0.0 && at > 0.0 {
        Some((at / ticks) as f32)
    } else {
        None
    };
    // The file's own name says more about a film's layout than its title does.
    let file = value["Path"].as_str().and_then(|path| path.rsplit(['/', '\\']).next()).map(str::to_string);
    Some(Item {
        key,
        title,
        detail,
        folder,
        name: file.unwrap_or(name),
        aspect: value["PrimaryImageAspectRatio"].as_f64().map(|a| a as f32),
        progress,
        resume: at / TICKS,
        layout: value["Video3DFormat"].as_str().and_then(layout_of),
        pictured: value["ImageTags"]["Primary"].is_string(),
        modified: 0,
        path: None,
        // The folder an episode is in is its season (or its show, where it has no seasons).
        parent: ["ParentId", "SeasonId", "SeriesId"].iter().find_map(|field| value[*field].as_str()).map(str::to_string),
    })
}

impl Server {
    pub fn new(account: Account) -> Server {
        Server { account, agent: agent() }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}{path}", self.account.address, prefix(self.account.flavour))
    }

    /// Who is asking, in every name the two servers read: Jellyfin's own `Authorization`, and
    /// the names Emby reads (which Jellyfin reads too, where its legacy ways are allowed).
    fn signature(&self) -> [(&'static str, String); 3] {
        let said = identity(&self.account.device, Some(&self.account.token));
        [("Authorization", said.clone()), ("X-Emby-Authorization", said), ("X-Emby-Token", self.account.token.clone())]
    }

    /// A request with who is asking said on it.
    fn signed<B>(&self, mut request: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        for (name, value) in self.signature() {
            request = request.header(name, &value);
        }
        request
    }

    fn get(&self, path: &str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        self.signed(self.agent.get(&self.url(path)))
    }

    fn post(&self, path: &str) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
        self.signed(self.agent.post(&self.url(path)))
    }

    fn items(&self, path: &str) -> Result<Vec<Item>, String> {
        let reply: Value = self
            .get(path)
            .call()
            .map_err(|e| failure("could not read the library", e))?
            .into_body()
            .into_with_config()
            .limit(super::JSON_LIMIT)
            .read_json()
            .map_err(|e| format!("the server's answer could not be read: {}", super::words(&e)))?;
        Ok(reply["Items"].as_array().map(|items| items.iter().filter_map(item).collect()).unwrap_or_default())
    }

    fn told(&self, path: &str, body: Value) {
        if let Err(e) = self.post(path).send_json(body) {
            log::warn!("{}: the place in a film was not kept: {}", self.label(), failure(path, e));
        }
    }
}

const FIELDS: &str = "Fields=PrimaryImageAspectRatio,Path,ParentId,Video3DFormat&EnableImageTypes=Primary&ImageTypeLimit=1";

impl Source for Server {
    fn label(&self) -> String {
        let host = self.account.address.split_once("://").map_or(self.account.address.as_str(), |(_, rest)| rest);
        format!("{} \u{b7} {}", self.account.flavour.label(), host.split([':', '/']).next().unwrap_or(host))
    }

    fn list(&self, folder: Option<&Item>) -> Result<Vec<Item>, String> {
        let user = &self.account.user_id;
        match folder {
            None => {
                let mut top = Vec::new();
                // What is part watched, first, if anything is: the commonest thing to want.
                let resumable = self.items(&format!("/Users/{user}/Items/Resume?MediaTypes=Video&Limit=1&{FIELDS}")).unwrap_or_default();
                if !resumable.is_empty() {
                    top.push(Item { key: RESUME.into(), title: "Continue watching".into(), folder: true, ..Item::default() });
                }
                top.extend(self.items(&format!("/Users/{user}/Views"))?);
                Ok(top)
            }
            Some(item) if item.key == RESUME => self.items(&format!("/Users/{user}/Items/Resume?MediaTypes=Video&Limit=40&{FIELDS}")),
            Some(item) => self.items(&format!("/Users/{user}/Items?ParentId={}&SortBy=IsFolder,SortName&SortOrder=Ascending&{FIELDS}", item.key)),
        }
    }

    fn unfinished(&self) -> Vec<Item> {
        self.items(&format!("/Users/{}/Items/Resume?MediaTypes=Video&Limit=20&{FIELDS}", self.account.user_id)).unwrap_or_default()
    }

    fn picture(&self, item: &Item) -> Option<Picture> {
        let reply = self.get(&format!("/Items/{}/Images/Primary?maxWidth=480&quality=85", item.key)).call().ok()?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(reply.into_body().into_reader(), 8 * 1024 * 1024), &mut bytes).ok()?;
        Some(Picture::Encoded(bytes))
    }

    fn play(&self, item: &Item) -> Result<Play, String> {
        // The file as it is, asked for as everything else is: who is asking in the headers,
        // which the player's own fetching and FFmpeg's `http` both send with every range of it
        // (`headers`). The token was in the address once (`api_key`), and so in the apps' log
        // and in any error the film would not open with.
        let headers: String = self.signature().iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
        Ok(Play {
            url: self.url(&format!("/Videos/{}/stream?static=true&MediaSourceId={}", item.key, item.key)),
            options: vec![("headers".to_string(), headers)],
            path: None,
        })
    }

    /// The folder the server says a film is in (`ParentId`), listed as any folder is. A film is
    /// known there by its file's name where the server gives its path (`item`), which is what the
    /// next episode is chosen by; by the name the server gives it otherwise.
    fn folder_of(&self, item: &Item) -> Option<Item> {
        let key = item.parent.clone().filter(|parent| !parent.is_empty() && !item.folder)?;
        Some(Item { key, folder: true, ..Item::default() })
    }

    fn watching(&self, item: &Item, what: Watching) {
        let ticks = |seconds: f64| (seconds.max(0.0) * TICKS) as i64;
        match what {
            Watching::Started => self.told(
                "/Sessions/Playing",
                json!({ "ItemId": item.key, "MediaSourceId": item.key, "PlayMethod": "DirectPlay", "CanSeek": true, "PositionTicks": ticks(item.resume) }),
            ),
            Watching::At { seconds, paused } => self.told(
                "/Sessions/Playing/Progress",
                json!({ "ItemId": item.key, "MediaSourceId": item.key, "PlayMethod": "DirectPlay", "CanSeek": true, "IsPaused": paused, "PositionTicks": ticks(seconds) }),
            ),
            Watching::Stopped { seconds, .. } => {
                self.told("/Sessions/Playing/Stopped", json!({ "ItemId": item.key, "MediaSourceId": item.key, "PositionTicks": ticks(seconds) }))
            }
            // The server marks a film watched when it is stopped near enough its end, and
            // is told it is exactly there.
            Watching::Finished => self.told("/Sessions/Playing/Stopped", json!({ "ItemId": item.key, "MediaSourceId": item.key, "PositionTicks": i64::MAX / 2 })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_made_whole_without_being_second_guessed() {
        assert_eq!(address("deepmagpie"), "http://deepmagpie:8096");
        assert_eq!(address("192.168.1.9:8920/"), "http://192.168.1.9:8920");
        // Behind a proxy, on the port the scheme says.
        assert_eq!(address("https://films.example.org"), "https://films.example.org");
        assert_eq!(address("example.org/jellyfin"), "http://example.org/jellyfin");
    }

    #[test]
    fn an_episode_is_numbered_and_says_what_it_is_of() {
        let episode = item(&json!({
            "Id": "e1", "Name": "Pilot", "Type": "Episode", "IndexNumber": 1, "ParentIndexNumber": 2, "SeriesName": "The Show",
            "RunTimeTicks": 6000000000i64, "UserData": { "PlaybackPositionTicks": 1500000000i64 },
            "Path": "/media/The Show/S02E01.HSBS.mkv", "ImageTags": { "Primary": "abc" }, "PrimaryImageAspectRatio": 1.7777,
            "ParentId": "season2", "SeasonId": "season2-too", "SeriesId": "show"
        }))
        .unwrap();
        // The next episode is looked for in its season, by its file's name.
        assert_eq!(episode.parent.as_deref(), Some("season2"));
        let server = Server::new(Account { flavour: Flavour::Jellyfin, address: "http://h".into(), user: "u".into(), user_id: "1".into(), token: "t".into(), device: "d".into() });
        assert_eq!(server.folder_of(&episode).map(|folder| folder.key).as_deref(), Some("season2"));
        let no_parent = item(&json!({ "Id": "e2", "Name": "Show S01E02", "Type": "Episode", "SeriesId": "show" })).unwrap();
        assert_eq!(no_parent.parent.as_deref(), Some("show"));
        assert_eq!(no_parent.name, "Show S01E02");
        assert_eq!(episode.title, "1. Pilot");
        assert_eq!(episode.detail.as_deref(), Some("The Show \u{b7} Season 2"));
        assert!(!episode.folder && episode.pictured);
        assert_eq!(episode.resume, 150.0);
        assert_eq!(episode.progress, Some(0.25));
        assert_eq!(episode.name, "S02E01.HSBS.mkv");
    }

    #[test]
    fn a_series_is_a_folder_and_a_watched_film_is_full() {
        let series = item(&json!({ "Id": "s", "Name": "The Show", "Type": "Series", "ProductionYear": 2019 })).unwrap();
        assert!(series.folder);
        assert_eq!(series.detail.as_deref(), Some("2019"));
        let film = item(&json!({ "Id": "m", "Name": "Film", "Type": "Movie", "RunTimeTicks": 10, "UserData": { "Played": true, "PlaybackPositionTicks": 0 } })).unwrap();
        assert_eq!(film.progress, Some(1.0));
    }

    #[test]
    fn the_servers_word_for_a_packing_is_believed() {
        let half = layout_of("HalfSideBySide").unwrap();
        assert_eq!((half.stereo, half.packing), (StereoLayout::SideBySide, Packing::Half));
        assert_eq!(layout_of("FullTopAndBottom").unwrap().stereo, StereoLayout::OverUnder);
        assert!(layout_of("MVC").is_none());
    }

    use crate::source::test_server::{hops, reply, serve};

    fn account(address: &str) -> Account {
        Account { flavour: Flavour::Jellyfin, address: address.into(), user: "u".into(), user_id: "U1".into(), token: "T0K".into(), device: "d".into() }
    }

    #[test]
    fn signing_in_says_a_wrong_password_and_keeps_the_token() {
        let (address, seen) = serve(|request| {
            // The JSON read loosely: ureq 3 writes it with spaces and lines, ureq 2 without.
            if request.split_once("\r\n\r\n").is_some_and(|(_, body)| serde_json::from_str::<Value>(body).is_ok_and(|v| v["Pw"] == "right")) {
                reply("200 OK", &[("Content-Type", "application/json")], br#"{"AccessToken":"T0K","User":{"Id":"U1","Name":"Ann"}}"#)
            } else {
                reply("401 Unauthorized", &[], b"")
            }
        });
        assert_eq!(sign_in(Flavour::Jellyfin, &address, "ann", "wrong", "d").unwrap_err(), "the server did not accept that name and password");
        let account = sign_in(Flavour::Jellyfin, &address, "ann", "right", "d").unwrap();
        assert_eq!((account.token.as_str(), account.user_id.as_str(), account.user.as_str()), ("T0K", "U1", "Ann"));
        let asked = seen.lock().unwrap()[1].clone();
        assert!(asked.starts_with("POST /Users/AuthenticateByName "), "{asked}");
        // A header's name in either case: ureq 3 writes it in small letters, ureq 2 as given.
        assert!(asked.to_ascii_lowercase().contains("x-emby-authorization: mediabrowser client=\"spatireel\""), "{asked}");
    }

    /// A library's listing past ureq's own 10 MB limit for text is read whole, as it was when
    /// JSON had no limit at all.
    #[test]
    fn a_listing_larger_than_ten_megabytes_is_read() {
        let mut body = String::from(r#"{"Items":["#);
        for n in 0..40_000 {
            if n > 0 {
                body.push(',');
            }
            body.push_str(&format!(r#"{{"Id":"{n}","Type":"Movie","Name":"Film {n} {}"}}"#, "x".repeat(300)));
        }
        body.push_str("]}");
        assert!(body.len() > 12 * 1024 * 1024);
        let (address, seen) = serve(move |_| reply("200 OK", &[("Content-Type", "application/json")], body.as_bytes()));
        let server = Server::new(account(&address));
        let items = server.list(Some(&Item { key: "F".into(), folder: true, ..Item::default() })).unwrap();
        assert_eq!(items.len(), 40_000);
        assert_eq!(items[39_999].key, "39999");
        assert!(seen.lock().unwrap()[0].to_ascii_lowercase().contains("x-emby-token: t0k"));
    }

    /// A film is asked for as everything else is, with who is asking in its headers -- by the
    /// player's own fetching, and by FFmpeg's `http` where a server will not send it in parts --
    /// and never in its address, which the log and an error on the screen show.
    #[test]
    fn a_film_is_asked_for_with_the_token_in_its_headers_not_its_address() {
        let film = Item { key: "e1".into(), ..Item::default() };
        let said = |request: &str, name: &str| request.lines().find_map(|line| line.split_once(':').filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()));
        // In parts, as Jellyfin sends a film.
        let (address, seen) = serve(|_| reply("206 Partial Content", &[("Content-Range", "bytes 0-3/4"), ("Content-Type", "video/x-matroska")], b"\x1a\x45\xdf\xa3"));
        let play = Server::new(account(&address)).play(&film).unwrap();
        assert_eq!(play.url, format!("{address}/Videos/e1/stream?static=true&MediaSourceId=e1"));
        assert!(spatiand_media::fetch::Remote::open(&play.url, &play.options).is_some());
        let asked = seen.lock().unwrap()[0].clone();
        assert!(asked.starts_with("GET /Videos/e1/stream?static=true&MediaSourceId=e1 "), "{asked}");
        assert_eq!(said(&asked, "x-emby-token").as_deref(), Some("T0K"), "{asked}");
        assert!(said(&asked, "authorization").is_some_and(|a| a.starts_with("MediaBrowser Client=\"SpatiReel\"") && a.ends_with("Token=\"T0K\"")), "{asked}");
        // Whole, and not a film: FFmpeg fetches it, with the same headers, and says it is not
        // one -- with the address, and not the token.
        let (address, seen) = serve(|_| reply("200 OK", &[("Content-Type", "video/x-matroska")], &[0u8; 4096]));
        let play = Server::new(account(&address)).play(&film).unwrap();
        let refused = spatiand_media::player::Player::open_with(&play.url, &play.options).err().expect("not a film");
        assert!(refused.contains("/Videos/e1/stream") && !refused.contains("T0K"), "{refused}");
        let seen = seen.lock().unwrap();
        let ffmpeg = seen.iter().find(|request| said(request, "user-agent").is_some_and(|agent| agent.starts_with("Lavf"))).expect("FFmpeg asked");
        assert_eq!(said(ffmpeg, "x-emby-token").as_deref(), Some("T0K"), "{ffmpeg}");
        assert!(!seen.iter().any(|request| request.lines().next().unwrap_or("").contains("T0K")), "{seen:#?}");
    }

    #[test]
    fn a_status_is_said_with_its_number() {
        let (address, _) = serve(|_| reply("500 Internal Server Error", &[], b"oops"));
        let server = Server::new(account(&address));
        assert_eq!(server.list(Some(&Item { key: "F".into(), ..Item::default() })).unwrap_err(), "could not read the library: the server answered 500");
    }

    /// Four redirects are followed and the fifth is not, as ureq 2's default had it.
    #[test]
    fn four_redirects_are_followed_and_not_five() {
        let address = hops();
        assert!(agent().get(&format!("{address}/hop/4")).call().is_ok());
        assert!(agent().get(&format!("{address}/hop/5")).call().is_err());
    }

    /// Nothing at all from the server for 25 seconds is given up on. Not run by default:
    /// `cargo test -p spatireel silent -- --ignored`.
    #[test]
    #[ignore]
    fn a_silent_server_is_given_up_after_25_seconds() {
        let (address, _) = serve(|_| {
            std::thread::sleep(std::time::Duration::from_secs(40));
            Vec::new()
        });
        let started = std::time::Instant::now();
        let said = Server::new(account(&address)).list(Some(&Item { key: "F".into(), ..Item::default() })).unwrap_err();
        let took = started.elapsed();
        println!("{took:?}: {said}");
        assert!(took >= std::time::Duration::from_secs(24) && took < std::time::Duration::from_secs(35), "{took:?}");
    }
}
