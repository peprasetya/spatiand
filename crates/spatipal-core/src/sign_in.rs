//! **Signing in to a service with the browser**: OAuth 2.1 as MCP asks it of a client
//! (authorization, 2025-06-18), for a service at an address.
//!
//! The owner, 2026-12-20: "Make also the sign in with browser, use spatimesh, let user select
//! profile, like spatireel login to vibrefy."
//!
//! - **The host** (here) finds out how the service is signed in to -- its 401 names its
//!   resource metadata, that names its authorization server, whose metadata names where to
//!   register, to ask and to get a token -- registers SpatiPal with it (dynamic client
//!   registration; a public client, no secret of its own), and makes the address to open, with
//!   a proof key (PKCE, S256) and a `state` it alone knows.
//! - **The device** opens that address in SpatiMesh, in the profile the buddy chose, and
//!   listens on its own loopback for where the service sends the browser back
//!   (`http://127.0.0.1:<port>/signed-in`): the code that comes there goes up the link.
//! - **The host** changes the code for a token and keeps it with its other sign-ins, beside its
//!   identity, never in the shared folder. A token that runs out is renewed with its refresh
//!   token when the services are next looked at (`crate::mcp::refresh`), not on a timer.
//!
//! **Not done**: a service that has no registration endpoint (it wants a client made by hand
//! on its own site): its token is typed in, as before.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Digest;

use spatiand_voice::hemera::{get_from, post_to};

const WAIT: Duration = Duration::from_secs(20);
/// A sign-in begun and not ended is forgotten after this long.
const PENDING_FOR: u64 = 15 * 60;

/// What a sign-in with the browser left on this host.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OAuth {
    pub token_endpoint: String,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
    /// What the token is for: the service's address.
    pub resource: String,
    pub access: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refresh: String,
    /// When `access` runs out, in seconds since 1970; 0 if the service did not say.
    #[serde(default)]
    pub expires: u64,
}

impl OAuth {
    /// Run out, or about to, and renewable.
    pub fn due(&self) -> bool {
        self.expires != 0 && !self.refresh.is_empty() && self.expires <= now() + 60
    }
}

struct Pending {
    name: String,
    verifier: String,
    redirect: String,
    began: u64,
    token_endpoint: String,
    client_id: String,
    client_secret: String,
    resource: String,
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

fn encoded(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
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
/// sends the browser back to `redirect` on the device.
pub fn begin(name: &str, address: &str, redirect: &str) -> Result<String, String> {
    // What the service says to one that is not signed in.
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "SpatiPal", "version": env!("CARGO_PKG_VERSION")}}});
    let (status, headers, _) = post_to(address, &[("Content-Type".into(), "application/json".into()), ("Accept".into(), "application/json, text/event-stream".into())], hello.to_string().as_bytes(), WAIT)?;
    let challenge = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("www-authenticate")).map(|(_, v)| v.clone()).unwrap_or_default();
    if status != 401 && challenge.is_empty() {
        return Err(if (200..300).contains(&status) { "it answers without a sign-in: none is needed".into() } else { format!("it answered {status}, and did not say how to sign in") });
    }
    let (origin, path) = origin_and_path(address);
    // Its resource metadata: where its 401 says, else at the well-known places.
    let resource = challenge_value(&challenge, "resource_metadata")
        .and_then(|url| json_at(&url))
        .or_else(|| json_at(&format!("{origin}/.well-known/oauth-protected-resource{path}")))
        .or_else(|| json_at(&format!("{origin}/.well-known/oauth-protected-resource")));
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
    let Some(register) = endpoint("registration_endpoint") else {
        return Err("it does not let an application register itself: make a token on its own site and give that".into());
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
    let verifier = random(48)?;
    let state = random(24)?;
    let proof = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
    // What it may ask for: as its 401 says, else all its resource names.
    let scope = challenge_value(&challenge, "scope")
        .or_else(|| resource.as_ref().and_then(|r| r.get("scopes_supported")).and_then(Value::as_array).map(|s| s.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")))
        .unwrap_or_default();
    let resource_is = resource.as_ref().and_then(|r| r.get("resource")).and_then(Value::as_str).unwrap_or(address).to_string();
    let query = form(&[
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect),
        ("state", &state),
        ("code_challenge", &proof),
        ("code_challenge_method", "S256"),
        ("resource", &resource_is),
        ("scope", &scope),
    ]);
    let mut pending = PENDING.lock().unwrap();
    let pending = pending.get_or_insert_with(HashMap::new);
    pending.retain(|_, p| p.began + PENDING_FOR > now() && p.name != name);
    pending.insert(
        state,
        Pending {
            name: name.to_string(),
            verifier,
            redirect: redirect.to_string(),
            began: now(),
            token_endpoint,
            client_id: client_id.to_string(),
            client_secret: registered.get("client_secret").and_then(Value::as_str).unwrap_or_default().to_string(),
            resource: resource_is,
        },
    );
    Ok(format!("{authorize}{}{query}", if authorize.contains('?') { '&' } else { '?' }))
}

fn token(endpoint: &str, fields: &[(&str, &str)]) -> Result<Value, String> {
    let (status, _, mut body) = post_to(endpoint, &[("Content-Type".into(), "application/x-www-form-urlencoded".into()), ("Accept".into(), "application/json".into())], form(fields).as_bytes(), WAIT)?;
    let mut text = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::Read::take(&mut body, 1 << 20), &mut text);
    let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !(200..300).contains(&status) || answer.get("access_token").and_then(Value::as_str).is_none() {
        // (Its words for why, never the body whole: it may repeat what was sent.)
        let why = answer.get("error").and_then(Value::as_str).unwrap_or("no token");
        return Err(format!("it gave no token ({status}: {})", why.chars().take(60).collect::<String>()));
    }
    Ok(answer)
}

fn kept(answer: &Value, before: OAuth) -> OAuth {
    let text = |name: &str| answer.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
    OAuth {
        access: text("access_token"),
        // One that gives no new refresh token leaves the old one good.
        refresh: Some(text("refresh_token")).filter(|r| !r.is_empty()).unwrap_or(before.refresh.clone()),
        expires: answer.get("expires_in").and_then(Value::as_u64).map(|s| now() + s).unwrap_or(0),
        ..before
    }
}

/// **End**: the browser came back with `code` for the sign-in begun with `state`. The
/// service's name and what to keep for it.
pub fn end(code: &str, state: &str) -> Result<(String, OAuth), String> {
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
    )?;
    let before = OAuth { token_endpoint: pending.token_endpoint, client_id: pending.client_id, client_secret: pending.client_secret, resource: pending.resource, ..Default::default() };
    Ok((pending.name, kept(&answer, before)))
}

/// A token that has run out, renewed.
pub fn renewed(old: &OAuth) -> Result<OAuth, String> {
    let answer = token(
        &old.token_endpoint,
        &[("grant_type", "refresh_token"), ("refresh_token", &old.refresh), ("client_id", &old.client_id), ("client_secret", &old.client_secret), ("resource", &old.resource)],
    )?;
    Ok(kept(&answer, old.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn a_token_is_due_only_when_it_says_when_and_can_be_renewed() {
        let mut t = OAuth { access: "a".into(), ..Default::default() };
        assert!(!t.due());
        t.expires = now() - 5;
        assert!(!t.due(), "none to renew it with");
        t.refresh = "r".into();
        assert!(t.due());
        t.expires = now() + 3600;
        assert!(!t.due());
        // A renewal that gives no new refresh token keeps the old.
        let again = kept(&json!({"access_token": "b", "expires_in": 60}), t.clone());
        assert_eq!((again.access.as_str(), again.refresh.as_str()), ("b", "r"));
        assert!(again.expires >= now() + 59);
        assert!(end("code", "a state nobody began").is_err());
    }
}
