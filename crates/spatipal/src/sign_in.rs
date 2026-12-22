//! **Where the browser comes back to** when the buddy signs in to a service in SpatiMesh
//! (`spatipal_core::sign_in`): `http://127.0.0.1:<port>/signed-in` on this device.
//!
//! Opened when a sign-in is first asked for, on this machine's loopback only, and kept until
//! SpatiPal ends: a thread that waits on `accept`, no timer. All it takes from a request is
//! the `code` and `state` of its address, which go up the link to the host; the host knows the
//! `state` it made and takes no other. It sends the browser on to a page without them
//! (`/signed-in/done`), so that the code does not stay in the tab's address and title. The
//! code has been in the browser by then, as in any sign-in of this kind; it is of no use
//! without the proof key, which never leaves the host, and is good once.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::mpsc::Sender;
use std::sync::Mutex;

/// The port, unless `SPATIPAL_SIGN_IN_PORT` names another (two of SpatiPal on one machine, a
/// test). A service keeps the address it registered SpatiPal with, so it is one port always.
const PORT: u16 = 47834;

const DONE: &str = "SpatiPal has it: the sign-in is kept on your host. You can close this page.";

/// Where what comes back is sent, once the listener runs: the window's now.
static TO: Mutex<Option<(Sender<(String, String)>, spatiand_app::Waker)>> = Mutex::new(None);

fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok()).is_some() => {
                out.push(u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap(), 16).unwrap());
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What a request's first line asks: the code and state of a sign-in, or why there is none.
fn asked(line: &str) -> Result<(String, String), String> {
    let target = line.split_whitespace().nth(1).unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if line.starts_with("GET ") && path == "/signed-in/done" {
        return Err(DONE.into());
    }
    if !line.starts_with("GET ") || path != "/signed-in" {
        return Err("Nothing is here.".into());
    }
    let value = |name: &str| query.split('&').filter_map(|pair| pair.split_once('=')).find(|(n, _)| *n == name).map(|(_, v)| decoded(v));
    match (value("code"), value("state")) {
        (Some(code), Some(state)) if !code.is_empty() && !state.is_empty() => Ok((code, state)),
        _ => Err(match value("error") {
            Some(why) => format!("The service did not sign you in ({}). You can close this page.", why.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == ' ').take(60).collect::<String>()),
            None => "Nothing is here.".into(),
        }),
    }
}

fn port() -> u16 {
    std::env::var("SPATIPAL_SIGN_IN_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT)
}

/// **Where the browser comes back to** on this device: what a service is told, and what the
/// buddy writes down on a service's own site for an application made there by hand. The same
/// always, so that what was written there holds.
pub fn redirect() -> String {
    format!("http://127.0.0.1:{}/signed-in", port())
}

/// Listen for the browser coming back, if not listening already. The address a service is to
/// send it to ([`redirect`]). What comes is sent to `to`, and the window woken.
pub fn listen(to: Sender<(String, String)>, waker: spatiand_app::Waker) -> Result<String, String> {
    let port = port();
    let redirect = redirect();
    let mut sink = TO.lock().unwrap();
    let running = sink.is_some();
    *sink = Some((to, waker));
    if running {
        return Ok(redirect);
    }
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => listener,
        Err(why) => {
            *sink = None;
            return Err(format!("This device could not listen for the browser coming back (port {port}: {why})."));
        }
    };
    drop(sink);
    let started = std::thread::Builder::new().name("spatipal-signed-in".into()).spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut line = String::new();
            if std::io::Read::take(BufReader::new(&stream), 8192).read_line(&mut line).is_err() {
                continue;
            }
            let (status, says) = match asked(&line) {
                Ok(came) => {
                    if let Some((to, waker)) = TO.lock().unwrap().as_ref() {
                        let _ = to.send(came);
                        waker.wake();
                    }
                    let _ = write!(stream, "HTTP/1.1 303 See Other\r\nLocation: /signed-in/done\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n");
                    continue;
                }
                Err(why) if why == DONE => ("200 OK", format!("<!doctype html><title>SpatiPal</title><p>{DONE}</p>")),
                Err(why) => ("400 Bad Request", format!("<!doctype html><title>SpatiPal</title><p>{why}</p>")),
            };
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{says}", says.len());
        }
    });
    match started {
        Ok(_) => Ok(redirect),
        Err(why) => {
            *TO.lock().unwrap() = None;
            Err(format!("This device could not listen for the browser coming back ({why})."))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_sign_in_coming_back_is_taken() {
        assert_eq!(asked("GET /signed-in?code=a%2Fb+c&state=xyz HTTP/1.1"), Ok(("a/b c".to_string(), "xyz".to_string())));
        assert_eq!(asked("GET /signed-in?state=xyz&iss=x&code=abc HTTP/1.1"), Ok(("abc".to_string(), "xyz".to_string())));
        assert!(asked("GET /signed-in?error=access_denied&state=xyz HTTP/1.1").unwrap_err().contains("access_denied"));
        assert!(asked("GET /signed-in?code=&state=xyz HTTP/1.1").is_err());
        assert!(asked("GET /other?code=a&state=b HTTP/1.1").is_err());
        assert!(asked("POST /signed-in?code=a&state=b HTTP/1.1").is_err());
        assert!(asked("").is_err());
        assert_eq!(asked("GET /signed-in/done HTTP/1.1"), Err(DONE.to_string()));
        assert_eq!(decoded("100%25 %zz %4"), "100% %zz %4");
        // Where it comes back to: the one address, to be written down on a service's site.
        if std::env::var_os("SPATIPAL_SIGN_IN_PORT").is_none() {
            assert_eq!(redirect(), "http://127.0.0.1:47834/signed-in");
        }
    }
}
