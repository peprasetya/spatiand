//! **A link an application on this Mac asks to open goes to the device that uses the Mac**, to open
//! in SpatiMesh there: what the Linux host's `links` does, with this Mac's own ends. Whether it goes,
//! and what is kept of those that went, is the part both hosts share (`spatiand_stream::links`).
//!
//! **Who does what.** The app is what macOS hands links to. It asks here of each
//! ([`Links::ask`], `sp_host_open_link`), with what it knows of who asked for it ([`Asker`]); a link
//! that stays it gives to the browser the Mac would have opened it with. A link that has gone may
//! come back: because the buddy pressed "Open link on computer" on the device, because the device
//! could not open it, or because the session ended and the device never said that it had it. The app
//! is told of that one to open here, as `{"link": {"id", "url", "app", "why"}}` ([`Back`]).
//!
//! **Which session.** Every connection that is let in as the session has a number of its own
//! (`host::serve`), and nothing is taken from, or carried for, any other than the one that is in: a
//! word or a sign-in's way back from a session before it, read late, is nobody's.
//!
//! **A link is never written whole**: what signs somebody in is in it. The log has its scheme and
//! host, and has neither of a link that never had to do with a device: once Spatiand is what this
//! Mac opens links with, every one that anybody at the Mac presses comes by here.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use spatiand_stream::control::link_for_log;
use spatiand_stream::links::{decide, lately, Crossed, Session, WaysBack, CROSSED_KEPT, SENT_AT_MOST};
use spatiand_stream::{way_back, ClientMessage, HostMessage};
use tokio::sync::mpsc::WeakUnboundedSender;

use crate::host::ToSession;

/// What the app knows of who asked for a link: facts, as bits (`SP_LINK_*` in `spatiand_core.h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asker(pub u32);

impl Asker {
    /// A window of its is shown on the device, by itself or on a screen that is shown there.
    pub const SHOWN: u32 = 1;
    /// The device started it.
    pub const LAUNCHED: u32 = 2;
    /// It is Spatiand itself on this Mac: the app, its room, or a program of its.
    pub const OURS: u32 = 4;

    fn is(self, fact: u32) -> bool {
        self.0 & fact != 0
    }
}

/// A link that crossed, to be opened on this Mac after all.
#[derive(Clone, PartialEq, Eq)]
pub struct Back {
    pub id: u32,
    pub app: String,
    pub url: String,
    /// `asked`: the device asked for it, by the buddy's press or because it could not open it.
    /// `unheard`: the session has gone, and never said that it had it.
    pub why: &'static str,
}

/// What a session's word about links comes to ([`Links::said`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    /// Not about links: the app's to read.
    Other,
    /// Taken in, with nothing for the app to do.
    Taken,
    /// To be opened here.
    Open(Back),
}

/// The links of this Mac as a host; the same however often it is cloned.
#[derive(Clone)]
pub struct Links {
    state: Arc<Mutex<State>>,
    /// The ways back offered to the session, which its connection's streams are held to.
    pub ways: WaysBack,
    /// Weak: it is the app that keeps the queue open, and the queue's end ends the network.
    out: WeakUnboundedSender<ToSession>,
}

struct State {
    /// The number of the connection that is the session now, if one is in.
    session: Option<u64>,
    /// It said that it opens links, and that it says of each that it has it.
    opens: bool,
    says_had: bool,
    /// When links were sent, by any application of this Mac.
    sent: VecDeque<Instant>,
    /// When a line was written about one that stayed.
    logged: VecDeque<Instant>,
    /// The number the next link to cross is given.
    next_id: u32,
    /// The links that crossed in this session, newest last, [`CROSSED_KEPT`] at most.
    crossed: VecDeque<Crossed>,
}

impl Links {
    pub fn new(out: WeakUnboundedSender<ToSession>) -> Links {
        let state = State {
            session: None,
            opens: false,
            says_had: false,
            sent: VecDeque::new(),
            logged: VecDeque::new(),
            next_id: 1,
            crossed: VecDeque::new(),
        };
        Links { state: Arc::new(Mutex::new(state)), ways: WaysBack::default(), out }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// **An application of this Mac's asks for a link to be opened**: sent to the device, or why it
    /// stays here, in words and without the link. `app` is what the device knows its windows by.
    ///
    /// Not one that Spatiand on this Mac asked for: a link the room here opens would come back to it.
    /// And, as a Linux host sends only what the applications it started ask for, only those of an
    /// application that is in use on the device: one that nobody there sees has its links opened here.
    pub fn ask(&self, url: &str, app: &str, asker: Asker, now: Instant) -> Result<u32, String> {
        let mut state = self.state();
        let who = match (state.session, state.opens) {
            (None, _) => Session::Away,
            (Some(_), false) => Session::Keeps,
            (Some(_), true) => Session::Opens,
        };
        if asker.is(Asker::OURS) {
            return Err("Spatiand on this Mac asked for it itself".into());
        }
        let used = !app.is_empty() && (asker.is(Asker::SHOWN) || asker.is(Asker::LAUNCHED));
        let decided = decide(url, who, lately(&mut state.sent, now)).map_err(|stays| stays.why());
        let back = match decided {
            Ok(_) if !used => return Err("the application that asked for it is not in use on the device".into()),
            Ok(back) => back,
            Err(why) => {
                if used && state.session.is_some() && lately(&mut state.logged, now) < SENT_AT_MOST {
                    state.logged.push_back(now);
                    log::info!("links: {app} opens a link to {} here: {why}", link_for_log(url));
                }
                return Err(why);
            }
        };
        let (Some(session), Some(out)) = (state.session, self.out.upgrade()) else {
            return Err("this Mac is not serving a session".into());
        };
        let id = state.next_id;
        // Its sign-in's way back, for as long as a sign-in takes, to this session and no other
        // connection: open before the device can hear of it.
        self.ways.offer(session, id, &back, now + way_back::OPEN_FOR);
        // Under the lock, so that it is in the queue of the session it was decided for: the next
        // one's begins only after this one has left (`left`).
        if out.send(ToSession::Control(HostMessage::OpenLink { id, app: app.into(), url: url.into(), back: back.clone() })).is_err() {
            self.ways.close(id);
            return Err("this Mac is not serving a session".into());
        }
        state.sent.push_back(now);
        state.next_id = id.wrapping_add(1).max(1);
        if state.crossed.len() >= CROSSED_KEPT {
            state.crossed.pop_front();
        }
        let unsaid = state.says_had;
        state.crossed.push_back(Crossed { id, app: app.into(), url: url.into(), at: now, unsaid });
        log::info!(
            "links: {app} opens a link to {}: sent to the session, for SpatiMesh{}",
            link_for_log(url),
            if back.is_empty() { String::new() } else { format!(", with its way back to port {back:?} here") }
        );
        Ok(id)
    }

    /// The connection numbered `session` is the session from here on. Whoever it is says for itself
    /// whether it opens links.
    pub fn joined(&self, session: u64) {
        let mut state = self.state();
        state.session = Some(session);
        state.opens = false;
        state.says_had = false;
    }

    /// Whether the connection numbered `session` is the session now.
    fn is_in(&self, session: u64) -> bool {
        self.state().session == Some(session)
    }

    /// Whether the session has said that it has the link `id`.
    #[cfg(test)]
    pub fn has(&self, id: u32) -> bool {
        self.state().crossed.iter().any(|c| c.id == id && !c.unsaid)
    }

    /// **The session has left**: its ways back close, and what it says of each that it has it and
    /// never said it of, oldest first, did not arrive or waited there still: to be opened here.
    pub fn left(&self, session: u64) -> Vec<Back> {
        let mut state = self.state();
        if state.session != Some(session) {
            return Vec::new();
        }
        self.ways.forget();
        state.session = None;
        state.opens = false;
        state.says_had = false;
        let unheard: Vec<Back> = state.crossed.drain(..).filter(|c| c.unsaid).map(|c| back(c, "unheard")).collect();
        for link in &unheard {
            log::info!(
                "links: {}'s link to {} is to be opened here: the session has gone, and never said that it had it",
                link.app,
                link_for_log(&link.url)
            );
        }
        unheard
    }

    /// What the connection numbered `session` said, if it is of links.
    pub fn said(&self, session: u64, message: &ClientMessage) -> Said {
        let (ClientMessage::Links { .. } | ClientMessage::LinkHad { .. } | ClientMessage::LinkHere { .. }) = message else {
            return Said::Other;
        };
        let mut state = self.state();
        if state.session != Some(session) {
            return Said::Taken;
        }
        match *message {
            ClientMessage::Links { opens, says_had } => {
                state.opens = opens;
                state.says_had = says_had;
                log::info!(
                    "links: the session {}",
                    if opens { "opens links: those the applications in use on it ask for go to it" } else { "opens no links: they open here" }
                );
                Said::Taken
            }
            ClientMessage::LinkHad { id } => {
                if let Some(crossed) = state.crossed.iter_mut().find(|c| c.id == id) {
                    crossed.unsaid = false;
                }
                Said::Taken
            }
            // The link `id` here instead: kept no longer, and its ways back closed.
            ClientMessage::LinkHere { id } => {
                self.ways.close(id);
                let Some(at) = state.crossed.iter().position(|c| c.id == id) else {
                    log::info!("links: the session asked for a link to be opened here that is no longer kept");
                    if let Some(out) = self.out.upgrade() {
                        let text = format!("{}\nA link was not opened here: that link is no longer kept here", crate::host::machine_name());
                        let _ = out.send(ToSession::Control(HostMessage::Notice { text }));
                    }
                    return Said::Taken;
                };
                let link = back(state.crossed.remove(at).expect("it is there"), "asked");
                log::info!("links: {}'s link to {} is to be opened here, as the session asked", link.app, link_for_log(&link.url));
                Said::Open(link)
            }
            _ => Said::Other,
        }
    }

    /// **One connection of a sign-in's way back** (`spatiand_stream::way_back`), as the Linux host
    /// carries one (its `net::way_back`): a two-way stream that the connection numbered `session`
    /// opened, to the port it names on this Mac's loopback -- 127.0.0.1, else `::1` -- both ways
    /// until either end closes. Only from the session that is in, only to a port offered to that
    /// same session and not yet closed or past its time, a few at once; anything else is closed
    /// unanswered. What it carries is a sign-in, and is never logged.
    pub async fn carry_back(self, session: u64, send: quinn::SendStream, mut recv: quinn::RecvStream) {
        let refuse = |mut send: quinn::SendStream, mut recv: quinn::RecvStream| {
            let _ = send.reset(1u32.into());
            let _ = recv.stop(1u32.into());
        };
        let mut head = [0u8; 6];
        let port = match tokio::time::timeout(Duration::from_secs(5), recv.read_exact(&mut head)).await {
            Ok(Ok(())) => way_back::port_of(&head),
            _ => None,
        };
        let Some(port) = port else {
            log::warn!("links: a two-way stream that is not a way back; closed");
            return refuse(send, recv);
        };
        if !self.is_in(session) || !self.ways.allows(session, port, Instant::now()) {
            log::warn!("links: a way back to port {port} that this Mac did not offer this session; closed");
            return refuse(send, recv);
        }
        let Some(_carrying) = self.ways.carry() else {
            log::warn!("links: a way back to port {port} past the most carried at once; closed");
            return refuse(send, recv);
        };
        let tcp = match tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await {
            Ok(tcp) => tcp,
            Err(_) => match tokio::net::TcpStream::connect((std::net::Ipv6Addr::LOCALHOST, port)).await {
                Ok(tcp) => tcp,
                Err(e) => {
                    log::info!("links: a way back to port {port}: nothing answers there ({e})");
                    return refuse(send, recv);
                }
            },
        };
        if let Err(e) = way_back::carry(send, recv, tcp).await {
            log::debug!("links: a way back to port {port} ended: {e}");
        }
    }
}

fn back(crossed: Crossed, why: &'static str) -> Back {
    Back { id: crossed.id, app: crossed.app, url: crossed.url, why }
}

impl std::fmt::Debug for Back {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "link {} of {} to {}, {}", self.id, self.app, link_for_log(&self.url), self.why)
    }
}

impl Back {
    /// As the app reads it. **Never under `said`**, which the app prints when it is asked to say all
    /// it hears (`SPATIAND_DEBUG`).
    pub fn to_app_json(&self) -> serde_json::Value {
        serde_json::json!({ "link": { "id": self.id, "url": self.url, "app": self.app, "why": self.why } })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spatiand_stream::links::SENT_WITHIN;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

    // (No assertion here prints a link, though these are made up.)
    const SHOWN: Asker = Asker(Asker::SHOWN);
    const APP: &str = "com.example.Mail";
    const PLAIN: &str = "https://example.com/page?code=SECRET";
    const SIGN_IN: &str = "https://login.example.com/?code=SECRET&redirect_uri=http://localhost:8123/cb";

    struct Host {
        links: Links,
        posted: UnboundedReceiver<ToSession>,
        _out: UnboundedSender<ToSession>,
    }

    fn host() -> Host {
        let (out, posted) = unbounded_channel();
        Host { links: Links::new(out.downgrade()), posted, _out: out }
    }

    /// A host with a session, numbered `session`, that opens links and says that it has them.
    fn in_use(session: u64) -> Host {
        let host = host();
        host.links.joined(session);
        assert_eq!(host.links.said(session, &ClientMessage::Links { opens: true, says_had: true }), Said::Taken);
        host
    }

    impl Host {
        /// The next that was posted for the session, and what is left out of it: nothing but messages.
        fn next(&mut self) -> Option<HostMessage> {
            match self.posted.try_recv().ok()? {
                ToSession::Control(message) => Some(message),
                _ => panic!("something else than a message was posted"),
            }
        }
    }

    #[test]
    fn a_link_goes_for_an_application_in_use_on_the_device_and_for_nobody_else() {
        let mut host = in_use(1);
        let now = Instant::now();
        for (app, asker) in [("", SHOWN), (APP, Asker(0)), ("", Asker(0))] {
            let why = host.links.ask(PLAIN, app, asker, now).unwrap_err();
            assert_eq!(why, "the application that asked for it is not in use on the device");
        }
        // Whatever else is known of it, not one of Spatiand's own on this Mac: it would come back.
        for facts in [Asker::OURS, Asker::OURS | Asker::SHOWN, Asker::OURS | Asker::SHOWN | Asker::LAUNCHED] {
            assert!(host.links.ask(PLAIN, APP, Asker(facts), now).unwrap_err().contains("Spatiand on this Mac"));
        }
        assert!(host.next().is_none(), "one that stays was sent");
        // Shown there, or started from there with no window yet.
        for (facts, id) in [(Asker::SHOWN, 1), (Asker::LAUNCHED, 2)] {
            assert_eq!(host.links.ask(PLAIN, APP, Asker(facts), now), Ok(id));
            let sent = HostMessage::OpenLink { id, app: APP.into(), url: PLAIN.into(), back: vec![] };
            assert!(host.next() == Some(sent), "link {id} was not sent as it was asked for");
        }
    }

    #[test]
    fn why_a_link_stays_is_said_in_the_shared_words_and_without_the_link() {
        use spatiand_stream::links::Stays;
        let now = Instant::now();
        let mut nobody = host();
        assert_eq!(nobody.links.ask(PLAIN, APP, SHOWN, now), Err(Stays::NoSession.why()));
        nobody.links.joined(4);
        assert_eq!(nobody.links.ask(PLAIN, APP, SHOWN, now), Err(Stays::SessionKeeps.why()), "one that has said nothing of links");
        nobody.links.said(4, &ClientMessage::Links { opens: false, says_had: true });
        assert_eq!(nobody.links.ask(PLAIN, APP, SHOWN, now), Err(Stays::SessionKeeps.why()));
        assert!(nobody.next().is_none());

        let mut host = in_use(1);
        for (url, stays) in [
            ("", Stays::NotOfTheWeb),
            ("file:///Users/buddy/SECRET.html", Stays::NotOfTheWeb),
            ("http://localhost:8123/?code=SECRET", Stays::ThisComputer),
            ("https://login.example.com/?code=SECRET&redirect_uri=claude://SECRET", Stays::ComesBack("redirect_uri".into())),
            ("https://login.example.com/?a=http://localhost:1025&b=http://localhost:1026&c=http://localhost:1027", Stays::TooManyWaysBack),
        ] {
            let why = host.links.ask(url, APP, SHOWN, now).unwrap_err();
            assert_eq!(why, stays.why());
            assert!(!why.contains("SECRET") && !why.contains('\n'));
        }
        // So many in a while from the whole Mac, whichever application asks.
        for n in 0..SENT_AT_MOST {
            assert!(host.links.ask(PLAIN, &format!("app {n}"), SHOWN, now).is_ok());
        }
        assert_eq!(host.links.ask(PLAIN, APP, SHOWN, now + SENT_WITHIN / 2), Err(Stays::TooMany.why()));
        assert!(host.links.ask(PLAIN, APP, SHOWN, now + SENT_WITHIN).is_ok());
        assert_eq!(std::iter::from_fn(|| host.next()).count(), SENT_AT_MOST + 1);
    }

    #[test]
    fn a_sign_ins_way_back_is_the_sessions_alone_and_closes_as_the_link_is_opened_here() {
        let mut host = in_use(7);
        let now = Instant::now();
        let id = host.links.ask(SIGN_IN, APP, SHOWN, now).unwrap();
        assert!(matches!(host.next(), Some(HostMessage::OpenLink { back, .. }) if back == [8123]));
        let ways = host.links.ways.clone();
        assert!(ways.allows(7, 8123, now + way_back::OPEN_FOR / 2));
        assert!(!ways.allows(6, 8123, now) && !ways.allows(8, 8123, now), "another connection");
        // A word of a session before this one, read late, does nothing.
        assert_eq!(host.links.said(6, &ClientMessage::LinkHere { id }), Said::Taken);
        assert_eq!(host.links.said(6, &ClientMessage::Links { opens: false, says_had: false }), Said::Taken);
        assert!(ways.allows(7, 8123, now));
        // "Open link on computer": the app is told of the link, and no more under `said`.
        let Said::Open(link) = host.links.said(7, &ClientMessage::LinkHere { id }) else { panic!("not to be opened here") };
        assert!(link == Back { id, app: APP.into(), url: SIGN_IN.into(), why: "asked" });
        let json = link.to_app_json();
        assert!(json.pointer("/link/url").and_then(|v| v.as_str()) == Some(SIGN_IN) && json.get("said").is_none());
        assert!(!format!("{link:?}").contains("SECRET"));
        assert!(!ways.allows(7, 8123, now), "its way back is still open");
        // Once: after that the device is told that it is no longer kept.
        assert_eq!(host.links.said(7, &ClientMessage::LinkHere { id }), Said::Taken);
        assert!(matches!(host.next(), Some(HostMessage::Notice { text }) if text.ends_with("\nA link was not opened here: that link is no longer kept here")));
        // Its time runs out by itself; and a session that goes takes its ways back with it.
        host.links.ask(SIGN_IN, APP, SHOWN, now).unwrap();
        host.links.left(7);
        assert!(!ways.allows(7, 8123, now));
        host.links.joined(8);
        host.links.said(8, &ClientMessage::Links { opens: true, says_had: true });
        host.links.ask(SIGN_IN, APP, SHOWN, now).unwrap();
        assert!(ways.allows(8, 8123, now) && !ways.allows(8, 8123, now + way_back::OPEN_FOR));
    }

    #[test]
    fn a_link_the_device_never_said_it_had_is_opened_here_when_it_goes_and_no_other() {
        let host = in_use(1);
        let now = Instant::now();
        let ask = |links: &Links| links.ask(PLAIN, APP, SHOWN, now).unwrap();
        let (had, here, lost) = (ask(&host.links), ask(&host.links), ask(&host.links));
        host.links.said(1, &ClientMessage::LinkHad { id: had });
        host.links.said(1, &ClientMessage::LinkHad { id: lost + 1 }); // no link of this Mac's
        host.links.said(1, &ClientMessage::LinkHere { id: here });
        assert!(host.links.left(2).is_empty(), "another connection's end is not this session's");
        assert!(host.links.left(1) == [Back { id: lost, app: APP.into(), url: PLAIN.into(), why: "unheard" }]);
        assert!(host.links.left(1).is_empty(), "once");
        assert_eq!(host.links.ask(PLAIN, APP, SHOWN, now), Err("no device is attached to this host".into()));
        // What the one before said of links is not the next one's word; and one built before it could
        // say what it has is taken to have it.
        host.links.joined(2);
        assert!(host.links.ask(PLAIN, APP, SHOWN, now).is_err());
        host.links.said(2, &ClientMessage::Links { opens: true, says_had: false });
        assert!(ask(&host.links) > lost, "a number is not used again");
        assert!(host.links.left(2).is_empty());
    }
}
