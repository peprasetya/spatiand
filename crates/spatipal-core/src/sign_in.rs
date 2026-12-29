//! **Signing in to a service with the browser**: OAuth 2.1 as MCP asks it of a client
//! (authorization, 2025-06-18), for a service at an address.
//!
//! The owner, 2026-12-20: "Make also the sign in with browser, use spatimesh, let user select
//! profile, like spatireel login to vibrefy." And 2026-12-22: "let a service under SpatiPal's
//! Services take a client ID and secret made by hand, so that 'Sign in with SpatiMesh' can work
//! for Gmail and Google Drive over MCP."
//!
//! - **The host** (here) finds out how the service is signed in to -- its 401 names its
//!   resource metadata, or that is at the well-known places (Google's Gmail and Drive answer
//!   `initialize` and `tools/list` to anyone and refuse only a tool's call), and names its
//!   authorization server, whose metadata names where to register, to ask and to get a token.
//!   It signs in with the application the buddy made on the service's own site ([`Client`]),
//!   as it is, or else registers SpatiPal there (dynamic client registration; a public client,
//!   no secret of its own); and makes the address to open, with a proof key (PKCE, S256), a
//!   `state` it alone knows, and what it asks for ([`asked_for`], [`authorize_address`]).
//! - **The device** opens that address in SpatiMesh, in the profile the buddy chose, and
//!   listens on its own loopback for where the service sends the browser back
//!   (`http://127.0.0.1:<port>/signed-in`): the code that comes there goes up the link.
//! - **The host** changes the code for a token and keeps it with its other sign-ins, beside its
//!   identity, never in the shared folder. A token that runs out is renewed with its refresh
//!   token when the services are next looked at (`crate::mcp::refresh`), not on a timer; one
//!   the service refuses to renew is over ([`OAuth::over`]), and the buddy signs in again.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use spatiand_voice::hemera::{get_from, post_to};

const WAIT: Duration = Duration::from_secs(20);
/// A sign-in begun and not ended is forgotten after this long.
const PENDING_FOR: u64 = 15 * 60;
/// The most of what a service offers to be asked for that is named to the buddy.
const NAMED: usize = 12;
/// A sign-in the service ends sooner than this is said to end: Google ends one of an
/// application still in testing after seven days.
const SAY_ENDS_WITHIN: u64 = 30 * 24 * 3600;

/// **An application made by hand** on a service's own site, for one that does not register
/// SpatiPal itself (Google's), and what it may ask for: as the buddy typed them under *Its own
/// application*. Kept with the host's sign-ins (`crate::mcp`), never in the shared folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Client {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub secret: String,
    /// Scopes, each by its whole name or by its last part, split at spaces or commas.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub asks: String,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// What a sign-in with the browser left on this host.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OAuth {
    pub token_endpoint: String,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
    /// What the token is for: the service's address.
    pub resource: String,
    /// What it may do: the scopes the service says it gave, else those asked for. Empty when it
    /// is not known (a sign-in kept before 2026-12-23): then no tool is left out for it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    pub access: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refresh: String,
    /// When `access` runs out, in seconds since 1970; 0 if the service did not say.
    #[serde(default)]
    pub expires: u64,
    /// When `refresh` itself runs out, if the service said (`refresh_token_expires_in`); else 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub refresh_ends: u64,
    /// The service refused to renew it (a 4xx): taken back there, run out, or its application
    /// changed. Not set when the service could not be reached.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
}

impl OAuth {
    /// Whether it can be renewed: a refresh token the service has not refused, not run out.
    pub(crate) fn renewable(&self) -> bool {
        !self.ended && !self.refresh.is_empty() && (self.refresh_ends == 0 || self.refresh_ends > now())
    }

    /// Run out, or about to, and renewable.
    pub fn due(&self) -> bool {
        self.renewable() && self.expires != 0 && self.expires <= now() + 60
    }

    /// **Over**: the service refused to renew it, or it has run out with nothing to renew it
    /// with. Not a sign-in any more, and not tried again at every look: the buddy signs in
    /// again.
    pub fn over(&self) -> bool {
        self.ended || (self.expires != 0 && self.expires <= now() && !self.renewable())
    }

    /// In how many days the service ends this sign-in, when it said so and that is soon.
    pub fn ends_in_days(&self) -> Option<u64> {
        let left = self.refresh_ends.checked_sub(now()).filter(|_| self.refresh_ends != 0)?;
        (left < SAY_ENDS_WITHIN).then(|| ((left + 43_200) / 86_400).max(1))
    }
}

struct Pending {
    name: String,
    /// The service's address as it was asked: what is given is for it alone.
    address: String,
    verifier: String,
    redirect: String,
    began: u64,
    token_endpoint: String,
    client_id: String,
    client_secret: String,
    resource: String,
    scope: String,
}

static PENDING: Mutex<Option<HashMap<String, Pending>>> = Mutex::new(None);

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Random bytes as text for an address: from the system.
fn random(bytes: usize) -> Result<String, String> {
    let mut buffer = vec![0u8; bytes];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom").map_err(|e| format!("no randomness: {e}"))?, &mut buffer).map_err(|e| format!("no randomness: {e}"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buffer))
}

/// The proof a sign-in sends with its first address, of the secret it sends with its last (RFC 7636,
/// the way S256): the secret's SHA-256, in the address's base64.
fn proof_of(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bssl_crypto::digest::Sha256::hash(verifier.as_bytes()))
}

fn encoded(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Words of a service's on one line, at most `most` characters with the mark of a cut.
fn one_line(text: &str, most: usize) -> String {
    let plain = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if plain.chars().count() <= most {
        return plain;
    }
    format!("{}\u{2026}", plain.chars().take(most.saturating_sub(1)).collect::<String>())
}

fn form(fields: &[(&str, &str)]) -> String {
    fields.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={}", encoded(v))).collect::<Vec<_>>().join("&")
}

/// `scheme://host[:port]` of an address, and its path (no query).
fn origin_and_path(url: &str) -> (String, String) {
    let (scheme, rest) = url.split_once("://").unwrap_or(("https", url));
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let (host, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, String::new()));
    (format!("{scheme}://{host}"), path.trim_end_matches('/').to_string())
}

/// The host of an address, exactly: without its scheme, a name and password before an '@',
/// its port, its path.
fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let authority = authority.rsplit_once('@').map(|(_, host)| host).unwrap_or(authority);
    // An IPv6 address is in brackets, and its colons are not a port's.
    match authority.strip_prefix('[') {
        Some(inside) => inside.split(']').next().unwrap_or(inside),
        None => authority.split(':').next().unwrap_or(authority),
    }
}

/// A value of a `WWW-Authenticate` header: `name="value"`.
fn challenge_value(header: &str, name: &str) -> Option<String> {
    let at = header.find(&format!("{name}=\""))? + name.len() + 2;
    header[at..].split('"').next().map(str::to_string)
}

fn json_at(url: &str) -> Option<Value> {
    match get_from(url, &[("Accept".into(), "application/json".into())], WAIT) {
        Ok((200, text)) => serde_json::from_str::<Value>(&text).ok().filter(Value::is_object),
        _ => None,
    }
}

fn secure(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost") || url.starts_with("http://[::1]")
}

/// **Begin**: the address to open in the browser for the service `name` at `address`, which
/// sends the browser back to `redirect` on the device. `client`: an application the buddy made
/// on the service's own site, used as it is; without one SpatiPal registers itself there.
pub fn begin(name: &str, address: &str, redirect: &str, client: Option<&Client>) -> Result<String, String> {
    // What the service says to one that is not signed in.
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "SpatiPal", "version": env!("CARGO_PKG_VERSION")}}});
    let (status, headers, _) = post_to(address, &[("Content-Type".into(), "application/json".into()), ("Accept".into(), "application/json, text/event-stream".into())], hello.to_string().as_bytes(), WAIT)?;
    let challenge = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("www-authenticate")).map(|(_, v)| v.clone()).unwrap_or_default();
    let (origin, path) = origin_and_path(address);
    let well_known = || json_at(&format!("{origin}/.well-known/oauth-protected-resource{path}")).or_else(|| json_at(&format!("{origin}/.well-known/oauth-protected-resource")));
    let resource = if status == 401 || !challenge.is_empty() {
        // Its resource metadata: where its 401 says, else at the well-known places.
        challenge_value(&challenge, "resource_metadata").and_then(|url| json_at(&url)).or_else(well_known)
    } else if (200..300).contains(&status) {
        // Answered without a sign-in -- which may be its greeting's only: Google's Gmail and
        // Drive answer `initialize` and `tools/list` to anyone, and refuse a tool's call. Its
        // resource metadata, if it names where to sign in, says it is signed in to.
        let named = well_known().filter(|r| r.pointer("/authorization_servers/0").and_then(Value::as_str).is_some());
        Some(named.ok_or("it answers without a sign-in: none is needed")?)
    } else {
        return Err(format!("it answered {status}, and did not say how to sign in"));
    };
    let issuer = resource.as_ref().and_then(|r| r.pointer("/authorization_servers/0")).and_then(Value::as_str).unwrap_or(&origin).trim_end_matches('/').to_string();
    let (at, under) = origin_and_path(&issuer);
    let server = [
        format!("{at}/.well-known/oauth-authorization-server{under}"),
        format!("{at}/.well-known/openid-configuration{under}"),
        format!("{issuer}/.well-known/openid-configuration"),
    ]
    .iter()
    .find_map(|url| json_at(url))
    .ok_or("it does not say how to sign in with a browser: give it a token instead")?;
    let endpoint = |name: &str| server.get(name).and_then(Value::as_str).filter(|u| secure(u)).map(str::to_string);
    let (Some(authorize), Some(token_endpoint)) = (endpoint("authorization_endpoint"), endpoint("token_endpoint")) else {
        return Err("what it says of signing in is not usable: give it a token instead".into());
    };
    if server.get("code_challenge_methods_supported").and_then(Value::as_array).is_some_and(|m| !m.iter().any(|m| m == "S256")) {
        return Err("its sign-in has no proof key (PKCE): not signed in to that way".into());
    }
    // What it is to ask for: decided before anything is registered.
    let by_hand = client.filter(|c| !c.id.trim().is_empty());
    let supported: Option<Vec<String>> = resource.as_ref().and_then(|r| r.get("scopes_supported")).and_then(Value::as_array).map(|all| all.iter().filter_map(Value::as_str).map(str::to_string).collect());
    let scope = asked_for(by_hand.map(|c| c.asks.as_str()).unwrap_or_default(), challenge_value(&challenge, "scope").as_deref(), supported.as_deref(), by_hand.is_some())?;
    // Who asks: the application the buddy made on the service's site, as it is; else
    // SpatiPal, registered there now.
    let (client_id, client_secret) = match by_hand {
        Some(made) => (made.id.trim().to_string(), made.secret.trim().to_string()),
        None => {
            let Some(register) = endpoint("registration_endpoint") else {
                return Err(format!("it does not register applications itself: make one on its site, sent back to {redirect}, and give its ID and secret under Its own application"));
            };
            let asked = json!({
                "client_name": "SpatiPal",
                "redirect_uris": [redirect],
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none",
            });
            let (status, _, mut body) = post_to(&register, &[("Content-Type".into(), "application/json".into()), ("Accept".into(), "application/json".into())], asked.to_string().as_bytes(), WAIT)?;
            let mut text = String::new();
            let _ = std::io::Read::read_to_string(&mut std::io::Read::take(&mut body, 1 << 20), &mut text);
            let registered: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let Some(client_id) = registered.get("client_id").and_then(Value::as_str).filter(|_| (200..300).contains(&status)) else {
                return Err(format!("it would not register SpatiPal ({status})"));
            };
            (client_id.to_string(), registered.get("client_secret").and_then(Value::as_str).unwrap_or_default().to_string())
        }
    };
    let verifier = random(48)?;
    let state = random(24)?;
    let proof = proof_of(&verifier);
    let resource_is = resource.as_ref().and_then(|r| r.get("resource")).and_then(Value::as_str).unwrap_or(address).to_string();
    let url = authorize_address(&authorize, &client_id, redirect, &state, &proof, &resource_is, &scope);
    let mut pending = PENDING.lock().unwrap();
    let pending = pending.get_or_insert_with(HashMap::new);
    pending.retain(|_, p| p.began + PENDING_FOR > now() && p.name != name);
    pending.insert(state, Pending { name: name.to_string(), address: address.to_string(), verifier, redirect: redirect.to_string(), began: now(), token_endpoint, client_id, client_secret, resource: resource_is, scope });
    Ok(url)
}

/// A scope's last part, after its last '/': what it is typed as.
fn last_part(scope: &str) -> &str {
    scope.rsplit('/').next().unwrap_or(scope)
}

/// A scope as the buddy is told it: its last part, or the whole of it when that is empty
/// (`https://mail.google.com/`), which is what is typed to have it.
fn short_name(scope: &str) -> &str {
    Some(last_part(scope)).filter(|part| !part.is_empty()).unwrap_or(scope)
}

/// **What a sign-in asks for**: its `scope`, from what the buddy typed for its own
/// application, what the service's 401 named (`challenge`) and what it lists
/// (`scopes_supported`).
///
/// - What was typed, each word (split at spaces and commas): as it is when the service lists
///   it, when it is a whole address ("://" in it), or when the service lists none; else the
///   one it lists whose last part (after its last '/') the word is -- `gmail.readonly` is
///   `https://www.googleapis.com/auth/gmail.readonly`, `drive` is `.../auth/drive` and not
///   `drive.readonly`; else as typed, and the service's page says what it makes of it.
///   `https://mail.google.com/` -- all of the mail -- has no last part: it is asked for only
///   when typed whole.
/// - Nothing typed: what its 401 named.
/// - Nothing there either: with an application made by hand, an error that asks the buddy to
///   say, with what it offers. Such an application was set up on the service's site for
///   certain scopes, and all of them would be everything: Gmail lists twenty, all of the mail
///   and sending among them. With SpatiPal registered by the service: all it lists, as before.
///
/// Each once, in the order given.
pub fn asked_for(typed: &str, challenge: Option<&str>, supported: Option<&[String]>, by_hand: bool) -> Result<String, String> {
    let listed = supported.unwrap_or_default();
    let words: Vec<String> = typed
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|word| !word.is_empty())
        .map(|word| {
            if listed.is_empty() || word.contains("://") || listed.iter().any(|s| s == word) {
                return word.to_string();
            }
            let mut by_last = listed.iter().filter(|s| last_part(s) == word);
            match (by_last.next(), by_last.next()) {
                (Some(one), None) => one.clone(),
                _ => word.to_string(),
            }
        })
        .collect();
    let chosen: Vec<String> = if !words.is_empty() {
        words
    } else if let Some(named) = challenge.filter(|c| !c.trim().is_empty()) {
        named.split_whitespace().map(str::to_string).collect()
    } else if by_hand && !listed.is_empty() {
        let names: Vec<&str> = listed.iter().map(|s| short_name(s)).collect();
        let more = names.len().saturating_sub(NAMED);
        return Err(format!(
            "say first what it may ask for, under Its own application: it offers {}{}",
            names[..names.len().min(NAMED)].join(", "),
            if more > 0 { format!(", and {more} more") } else { String::new() }
        ));
    } else {
        listed.to_vec()
    };
    let mut once: Vec<String> = Vec::new();
    for scope in chosen {
        if !once.contains(&scope) {
            once.push(scope);
        }
    }
    Ok(once.join(" "))
}

/// **The address to open**: the sign-in server's own (`authorize`), asked for a code for
/// `client_id`, sent back to `redirect`, with the `state`, the proof key's challenge, what
/// it is for and what it may do -- and what a sign-in server is known to want beyond the
/// standard, told by the host of its address exactly.
pub fn authorize_address(authorize: &str, client_id: &str, redirect: &str, state: &str, proof: &str, resource: &str, scope: &str) -> String {
    let mut fields = vec![
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect),
        ("state", state),
        ("code_challenge", proof),
        ("code_challenge_method", "S256"),
        ("resource", resource),
        ("scope", scope),
    ];
    // Google gives a token to renew with only when asked for offline access -- otherwise the
    // buddy would sign in again every hour -- and at a later sign-in only when its consent is
    // shown again: "To avoid hourly sign-in prompts with a Web application OAuth client,
    // configure your MCP client to request offline access using access_type=offline", and
    // "Include prompt=consent in the authorization request"
    // (https://developers.google.com/workspace/guides/configure-mcp-servers, 2026-12-22).
    // Told by its host exactly, not by a name that begins or ends so: no other server is sent
    // them.
    if host_of(authorize).eq_ignore_ascii_case("accounts.google.com") {
        fields.push(("access_type", "offline"));
        fields.push(("prompt", "consent"));
    }
    format!("{authorize}{}{}", if authorize.contains('?') { '&' } else { '?' }, form(&fields))
}

/// What each tool of a service's needs, once it was read: by the service's origin and the tool.
static NEEDED: Mutex<Option<HashMap<(String, String), Vec<String>>>> = Mutex::new(None);
/// How many of a service's documents are asked for at a time, and how long each may take.
const AT_A_TIME: usize = 8;
const DOCUMENT_WAIT: Duration = Duration::from_secs(10);

/// **The scopes that open each of a service's tools**, any one of which is enough, where the
/// service says so: in a resource document of the tool's own at the well-known place,
/// `/.well-known/oauth-protected-resource/<tool>`, which a refused call names
/// (`resource_metadata`). Google's Gmail and Drive have one for each tool, answered to anyone --
/// `send_message` is opened by `gmail.send`, `gmail.compose`, `gmail.modify` and all of the mail,
/// not by `gmail.readonly` (2026-12-23). By the tool's name; a tool nothing is said of is not in
/// it. The first one asked for not being there, the rest are not asked for. Kept while the
/// program runs: a service is opened again with every renewed token.
pub fn needed(address: &str, tools: &[&str]) -> HashMap<String, Vec<String>> {
    let (origin, _) = origin_and_path(address);
    let ask = |tool: &str| -> Option<Vec<String>> {
        let known = NEEDED.lock().unwrap().as_ref().and_then(|all| all.get(&(origin.clone(), tool.to_string())).cloned());
        if known.is_some() {
            return known;
        }
        let (status, text) = get_from(&format!("{origin}/.well-known/oauth-protected-resource/{}", encoded(tool)), &[("Accept".into(), "application/json".into())], DOCUMENT_WAIT).ok()?;
        let document: Value = serde_json::from_str(&text).ok().filter(|_| status == 200)?;
        let scopes: Vec<String> = document.get("scopes_supported")?.as_array()?.iter().filter_map(|s| s.as_str().map(str::to_string)).collect();
        if scopes.is_empty() {
            return None;
        }
        NEEDED.lock().unwrap().get_or_insert_with(HashMap::new).insert((origin.clone(), tool.to_string()), scopes.clone());
        Some(scopes)
    };
    let mut found = HashMap::new();
    let Some((first, rest)) = tools.split_first() else { return found };
    let Some(scopes) = ask(first) else { return found };
    found.insert(first.to_string(), scopes);
    for some in rest.chunks(AT_A_TIME) {
        let answers: Vec<Option<Vec<String>>> = std::thread::scope(|threads| {
            let asked: Vec<_> = some.iter().map(|tool| threads.spawn(|| ask(tool))).collect();
            asked.into_iter().map(|one| one.join().unwrap_or_default()).collect()
        });
        found.extend(some.iter().zip(answers).filter_map(|(tool, scopes)| Some((tool.to_string(), scopes?))));
    }
    found
}

/// Whether a sign-in with these scopes (`granted`, a space between them) opens a tool that any
/// one of `needs` opens.
pub fn opens(granted: &str, needs: &[String]) -> bool {
    granted.split_whitespace().any(|scope| needs.iter().any(|need| need == scope))
}

/// No token given, and why: `refused` when the service said no (a 4xx), not when it could
/// not be reached, failed (5xx) or asked to be asked later (408, 429).
#[derive(Debug, PartialEq)]
pub struct NoToken {
    pub refused: bool,
    pub why: String,
}

/// Why a token endpoint's answer is no token, in its own words: its `error` and its
/// `error_description` on one line, never its body whole (it may repeat what was sent).
fn no_token(status: u16, answer: &Value) -> NoToken {
    let error = answer.get("error").and_then(Value::as_str).map(|e| one_line(e, 60)).filter(|e| !e.is_empty()).unwrap_or_else(|| "no token".into());
    let described = answer.get("error_description").and_then(Value::as_str).map(|d| one_line(d, 80)).filter(|d| !d.is_empty());
    NoToken {
        refused: (400..500).contains(&status) && status != 408 && status != 429,
        why: format!("it gave no token ({status}: {error}{})", described.map(|d| format!(": {d}")).unwrap_or_default()),
    }
}

fn token(endpoint: &str, fields: &[(&str, &str)]) -> Result<Value, NoToken> {
    let (status, _, mut body) = post_to(endpoint, &[("Content-Type".into(), "application/x-www-form-urlencoded".into()), ("Accept".into(), "application/json".into())], form(fields).as_bytes(), WAIT)
        .map_err(|why| NoToken { refused: false, why })?;
    let mut text = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::Read::take(&mut body, 1 << 20), &mut text);
    let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !(200..300).contains(&status) || answer.get("access_token").and_then(Value::as_str).is_none() {
        return Err(no_token(status, &answer));
    }
    Ok(answer)
}

fn kept(answer: &Value, before: OAuth) -> OAuth {
    let text = |name: &str| answer.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
    let seconds = |name: &str| answer.get(name).and_then(Value::as_u64);
    let refresh = Some(text("refresh_token")).filter(|r| !r.is_empty());
    OAuth {
        access: text("access_token"),
        scope: Some(text("scope")).filter(|s| !s.trim().is_empty()).unwrap_or(before.scope.clone()),
        expires: seconds("expires_in").map(|s| now() + s).unwrap_or(0),
        // Said of the refresh token it gives, or again at a renewal; a new one it says nothing
        // of has no end known; else it is as it was.
        refresh_ends: match (seconds("refresh_token_expires_in"), &refresh) {
            (Some(s), _) => now() + s,
            (None, Some(_)) => 0,
            (None, None) => before.refresh_ends,
        },
        // One that gives no new refresh token leaves the old one good.
        refresh: refresh.unwrap_or(before.refresh.clone()),
        ..before
    }
}

/// **End**: the browser came back with `code` for the sign-in begun with `state`. The
/// service's name, its address as it was begun with, and what to keep for it.
pub fn end(code: &str, state: &str) -> Result<(String, String, OAuth), String> {
    let pending = PENDING.lock().unwrap().as_mut().and_then(|all| all.remove(state)).filter(|p| p.began + PENDING_FOR > now()).ok_or("that sign-in was not begun here, or was begun too long ago: begin it again")?;
    let answer = token(
        &pending.token_endpoint,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &pending.redirect),
            ("client_id", &pending.client_id),
            ("client_secret", &pending.client_secret),
            ("code_verifier", &pending.verifier),
            ("resource", &pending.resource),
        ],
    )
    .map_err(|no| no.why)?;
    let before = OAuth { token_endpoint: pending.token_endpoint, client_id: pending.client_id, client_secret: pending.client_secret, resource: pending.resource, scope: pending.scope, ..Default::default() };
    Ok((pending.name, pending.address, kept(&answer, before)))
}

/// A token that has run out, renewed -- with the secret of the application it was made with,
/// as that has it now (a new one typed for the same ID is copied here: `crate::mcp`).
pub fn renewed(old: &OAuth) -> Result<OAuth, NoToken> {
    let answer = token(
        &old.token_endpoint,
        &[("grant_type", "refresh_token"), ("refresh_token", &old.refresh), ("client_id", &old.client_id), ("client_secret", &old.client_secret), ("resource", &old.resource)],
    )?;
    Ok(kept(&answer, old.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7636's own example (its appendix B): a service checks the proof as it says.
    #[test]
    fn the_proof_of_a_sign_in_is_the_standards() {
        assert_eq!(proof_of("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    /// What Google's Gmail and Drive services list (`scopes_supported` of their resource
    /// metadata, as fetched on 2026-12-22).
    const GMAIL: &[&str] = &[
        "https://mail.google.com/",
        "https://www.googleapis.com/auth/gmail.compose",
        "https://www.googleapis.com/auth/gmail.drafts",
        "https://www.googleapis.com/auth/gmail.drafts.create",
        "https://www.googleapis.com/auth/gmail.drafts.readonly",
        "https://www.googleapis.com/auth/gmail.labels",
        "https://www.googleapis.com/auth/gmail.labels.create",
        "https://www.googleapis.com/auth/gmail.labels.readonly",
        "https://www.googleapis.com/auth/gmail.messages",
        "https://www.googleapis.com/auth/gmail.messages.delete",
        "https://www.googleapis.com/auth/gmail.messages.modify",
        "https://www.googleapis.com/auth/gmail.messages.readonly",
        "https://www.googleapis.com/auth/gmail.metadata",
        "https://www.googleapis.com/auth/gmail.modify",
        "https://www.googleapis.com/auth/gmail.readonly",
        "https://www.googleapis.com/auth/gmail.send",
        "https://www.googleapis.com/auth/gmail.send.self",
        "https://www.googleapis.com/auth/gmail.settings.basic",
        "https://www.googleapis.com/auth/gmail.settings.filters",
        "https://www.googleapis.com/auth/gmail.settings.filters.readonly",
    ];
    const DRIVE: &[&str] = &["https://www.googleapis.com/auth/drive", "https://www.googleapis.com/auth/drive.readonly", "https://www.googleapis.com/auth/drive.file"];

    fn list(all: &[&str]) -> Vec<String> {
        all.iter().map(|s| s.to_string()).collect()
    }

    /// A field of an address's query, decoded.
    fn field(url: &str, name: &str) -> Option<String> {
        let query = url.split_once('?')?.1;
        let value = query.split('&').find_map(|pair| pair.strip_prefix(&format!("{name}=")))?;
        let bytes = value.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                out.push(u8::from_str_radix(&value[i + 1..i + 3], 16).unwrap());
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        Some(String::from_utf8(out).unwrap())
    }

    #[test]
    fn an_address_is_taken_apart_and_a_challenge_read() {
        assert_eq!(origin_and_path("https://mail.example/mcp/"), ("https://mail.example".to_string(), "/mcp".to_string()));
        assert_eq!(origin_and_path("http://127.0.0.1:8080"), ("http://127.0.0.1:8080".to_string(), String::new()));
        let header = r#"Bearer error="invalid_token", resource_metadata="https://mail.example/.well-known/oauth-protected-resource/mcp", scope="mail.read mail.send""#;
        assert_eq!(challenge_value(header, "resource_metadata").as_deref(), Some("https://mail.example/.well-known/oauth-protected-resource/mcp"));
        assert_eq!(challenge_value(header, "scope").as_deref(), Some("mail.read mail.send"));
        assert_eq!(challenge_value(header, "realm"), None);
        assert_eq!(form(&[("a", "b c"), ("empty", ""), ("u", "http://127.0.0.1:1/x?y=z")]), "a=b%20c&u=http%3A%2F%2F127.0.0.1%3A1%2Fx%3Fy%3Dz");
        assert!(secure("https://a.example/token") && secure("http://127.0.0.1:9/t") && !secure("http://a.example/token"));
        assert_eq!(host_of("https://accounts.google.com/o/oauth2/v2/auth"), "accounts.google.com");
        assert_eq!(host_of("https://accounts.google.com@evil.example/o/oauth2"), "evil.example");
        assert_eq!(host_of("http://[::1]:8080/auth"), "::1");
        assert_eq!(host_of("https://ACCOUNTS.google.com:443?x=1"), "ACCOUNTS.google.com");
    }

    #[test]
    fn a_token_is_due_only_when_it_says_when_and_can_be_renewed() {
        let mut t = OAuth { access: "a".into(), ..Default::default() };
        assert!(!t.due() && !t.over());
        t.expires = now() - 5;
        assert!(!t.due(), "none to renew it with");
        assert!(t.over(), "run out with nothing to renew it");
        t.refresh = "r".into();
        assert!(t.due() && !t.over());
        t.expires = now() + 3600;
        assert!(!t.due());
        // A renewal that gives no new refresh token keeps the old.
        let again = kept(&json!({"access_token": "b", "expires_in": 60}), t.clone());
        assert_eq!((again.access.as_str(), again.refresh.as_str()), ("b", "r"));
        assert!(again.expires >= now() + 59);
        // What it may do: as the service says it, else as it was asked for or had before.
        let asked = OAuth { scope: "a.read a.write".into(), ..t.clone() };
        assert_eq!(kept(&json!({"access_token": "b", "scope": "a.read"}), asked.clone()).scope, "a.read");
        assert_eq!(kept(&json!({"access_token": "b"}), asked).scope, "a.read a.write");
        let needs = ["https://x.example/auth/a.write".to_string(), "https://x.example/".to_string()];
        assert!(opens("openid https://x.example/auth/a.write", &needs) && opens("https://x.example/", &needs));
        assert!(!opens("https://x.example/auth/a.read a.write", &needs) && !opens("", &needs));
        // One kept before scopes were: read, and nothing known of what it may do.
        let older: OAuth = serde_json::from_str(r#"{"token_endpoint":"e","client_id":"c","resource":"r","access":"a"}"#).unwrap();
        assert!(older.scope.is_empty() && !serde_json::to_string(&older).unwrap().contains("scope"));
        assert!(end("code", "a state nobody began").is_err());
        // Refused at a renewal: over, and not asked again at every look.
        let refused = OAuth { expires: now() - 5, ended: true, ..t.clone() };
        assert!(refused.over() && !refused.due());
        // Its refresh token run out too: the same, without asking.
        let run_out = OAuth { expires: now() - 5, refresh_ends: now() - 1, ..t.clone() };
        assert!(run_out.over() && !run_out.due());
        // Still good for a while, though its refresh token has run out: not over yet.
        assert!(!OAuth { refresh_ends: now() - 1, ..t.clone() }.over());
    }

    #[test]
    fn what_is_asked_for_is_what_was_typed_by_its_whole_or_its_last_name() {
        let gmail = list(GMAIL);
        let drive = list(DRIVE);
        let asked = |typed: &str, challenge: Option<&str>, listed: Option<&[String]>, by_hand: bool| asked_for(typed, challenge, listed, by_hand);
        // By the last part of the name, at spaces or commas: the two full names.
        assert_eq!(asked("gmail.readonly gmail.compose", None, Some(&gmail), true).unwrap(), "https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/gmail.compose");
        assert_eq!(asked(" gmail.readonly,gmail.compose, gmail.readonly ", None, Some(&gmail), true).unwrap(), "https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/gmail.compose");
        // All of the mail only when typed whole: its last part is nothing.
        assert_eq!(asked("https://mail.google.com/", None, Some(&gmail), true).unwrap(), "https://mail.google.com/");
        assert_eq!(asked("mail.google.com", None, Some(&gmail), true).unwrap(), "mail.google.com");
        // "drive" is the one whose last part it is, not drive.readonly.
        assert_eq!(asked("drive", None, Some(&drive), true).unwrap(), "https://www.googleapis.com/auth/drive");
        assert_eq!(asked("drive.file https://www.googleapis.com/auth/drive.file", None, Some(&drive), true).unwrap(), "https://www.googleapis.com/auth/drive.file");
        // A word the service does not list is asked as typed; and as typed when it lists none.
        assert_eq!(asked("calendar.readonly", None, Some(&gmail), true).unwrap(), "calendar.readonly");
        assert_eq!(asked("gmail.readonly", None, None, true).unwrap(), "gmail.readonly");
        // Nothing typed: what its 401 named.
        assert_eq!(asked("", Some("files.read files.write"), Some(&gmail), true).unwrap(), "files.read files.write");
        // Nothing typed, nothing named, an application made by hand: the buddy says first,
        // told twelve of what it offers by their short names, and how many more.
        let why = asked("", None, Some(&gmail), true).unwrap_err();
        assert!(why.starts_with("say first what it may ask for, under Its own application: it offers https://mail.google.com/, gmail.compose, gmail.drafts,"), "{why}");
        assert!(why.contains("gmail.messages.readonly") && why.ends_with(", and 8 more") && !why.contains("gmail.metadata"), "{why}");
        assert!(asked("", None, Some(&drive), true).unwrap_err().ends_with("it offers drive, drive.readonly, drive.file"));
        // With SpatiPal registered by the service: all it lists, as before.
        assert_eq!(asked("", None, Some(&drive), false).unwrap(), DRIVE.join(" "));
        assert_eq!(asked("", Some("files.read"), Some(&drive), false).unwrap(), "files.read");
        // A service that lists nothing: nothing asked, which is the service's to decide.
        assert_eq!(asked("", None, None, true).unwrap(), "");
    }

    #[test]
    fn only_googles_own_sign_in_is_asked_for_offline_access_and_its_consent() {
        let address = |authorize: &str| authorize_address(authorize, "made-up.apps.googleusercontent.com", "http://127.0.0.1:47834/signed-in", "st", "pk", "https://gmailmcp.googleapis.com/mcp/v1", "https://www.googleapis.com/auth/gmail.readonly");
        let google = address("https://accounts.google.com/o/oauth2/v2/auth");
        assert!(google.starts_with("https://accounts.google.com/o/oauth2/v2/auth?response_type=code&client_id=made-up.apps.googleusercontent.com&redirect_uri=http%3A%2F%2F127.0.0.1%3A47834%2Fsigned-in&state=st&code_challenge=pk&code_challenge_method=S256&resource=https%3A%2F%2Fgmailmcp.googleapis.com%2Fmcp%2Fv1&scope="), "{google}");
        assert_eq!((field(&google, "access_type").as_deref(), field(&google, "prompt").as_deref()), (Some("offline"), Some("consent")));
        assert_eq!(field(&google, "scope").as_deref(), Some("https://www.googleapis.com/auth/gmail.readonly"));
        // Any other, and any that only looks like it, is sent the standard alone.
        for other in [
            "https://auth.example/authorize",
            "https://accounts.google.com.evil.example/o/oauth2/v2/auth",
            "https://evilaccounts.google.com/o/oauth2/v2/auth",
            "https://accounts.google.community/auth",
            "https://accounts.google.com@evil.example/auth",
            "https://evil.example/accounts.google.com/auth",
            "http://127.0.0.1:9/authorize?accounts.google.com",
        ] {
            let url = address(other);
            assert!(field(&url, "access_type").is_none() && field(&url, "prompt").is_none(), "{url}");
            assert_eq!(field(&url, "client_id").as_deref(), Some("made-up.apps.googleusercontent.com"));
        }
        // An address that has a query of its own is added to.
        assert!(address("https://auth.example/authorize?tenant=a").starts_with("https://auth.example/authorize?tenant=a&response_type=code&"));
    }

    #[test]
    fn a_token_refused_says_why_in_the_services_words_and_how_long_it_is_good() {
        let no = no_token(401, &json!({"error": "invalid_client", "error_description": "Unauthorized"}));
        assert_eq!(no, NoToken { refused: true, why: "it gave no token (401: invalid_client: Unauthorized)".into() });
        // Its description on one line, cut to 80 characters, the cut marked.
        let long = no_token(400, &json!({"error": "invalid_grant", "error_description": format!("Token has been\nexpired or revoked. {}", "x".repeat(200))}));
        let described = long.why.split_once("invalid_grant: ").unwrap().1.trim_end_matches(')');
        assert!(described.starts_with("Token has been expired or revoked. xx") && described.chars().count() == 80 && described.ends_with('\u{2026}'), "{described}");
        // Neither words nor a 4xx: not refused, and not more than its status.
        assert_eq!(no_token(502, &Value::Null), NoToken { refused: false, why: "it gave no token (502: no token)".into() });
        assert!(!no_token(429, &json!({"error": "rate_limited"})).refused && !no_token(408, &Value::Null).refused);
        // Google's application in testing: its refresh token good for seven days, said so.
        let signed = kept(&json!({"access_token": "a", "refresh_token": "r", "expires_in": 3599, "refresh_token_expires_in": 604_799}), OAuth::default());
        assert_eq!(signed.ends_in_days(), Some(7));
        assert_eq!(kept(&json!({"access_token": "b", "expires_in": 3599}), signed.clone()).refresh_ends, signed.refresh_ends);
        assert_eq!(kept(&json!({"access_token": "a", "refresh_token": "r", "refresh_token_expires_in": 90 * 86_400}), OAuth::default()).ends_in_days(), None);
        assert_eq!(kept(&json!({"access_token": "a", "refresh_token": "r"}), OAuth::default()).ends_in_days(), None);
    }

    /// **Against Google's own Gmail service**, with a made-up application: what is asked of
    /// the service is its greeting and its public metadata, nothing is signed in to, and the
    /// address made is only looked at.
    /// `cargo test -p spatipal-core -- --ignored begins_at_google --nocapture`
    #[test]
    #[ignore]
    fn begins_at_google() {
        let made = Client { id: "made-up-client.apps.googleusercontent.com".into(), secret: "made-up-secret".into(), asks: "gmail.readonly gmail.compose".into() };
        let url = begin("gmail", "https://gmailmcp.googleapis.com/mcp/v1", "http://127.0.0.1:47834/signed-in", Some(&made)).expect("it begins");
        eprintln!("{url}");
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"), "{url}");
        assert_eq!(field(&url, "client_id").as_deref(), Some("made-up-client.apps.googleusercontent.com"));
        assert_eq!(field(&url, "scope").as_deref(), Some("https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/gmail.compose"));
        assert_eq!((field(&url, "access_type").as_deref(), field(&url, "prompt").as_deref()), (Some("offline"), Some("consent")));
        assert_eq!(field(&url, "resource").as_deref(), Some("https://gmailmcp.googleapis.com/mcp/v1"));
        assert_eq!(field(&url, "redirect_uri").as_deref(), Some("http://127.0.0.1:47834/signed-in"));
        assert_eq!(field(&url, "code_challenge_method").as_deref(), Some("S256"));
        assert!(field(&url, "client_secret").is_none() && !url.contains("made-up-secret"));
        // Nothing asked for: what it offers, said.
        let why = begin("gmail", "https://gmailmcp.googleapis.com/mcp/v1", "http://127.0.0.1:47834/signed-in", Some(&Client { asks: String::new(), ..made })).unwrap_err();
        eprintln!("{why}");
        assert!(why.contains("it offers https://mail.google.com/, gmail.compose") && why.ends_with("more"), "{why}");
    }
}
