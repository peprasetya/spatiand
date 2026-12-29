//! A remote added by typing its address, as a file manager's "connect to server" takes it:
//! `smb://192.168.1.10/share`, `sftp://me@host/folder`, `ftp://`, `davs://`.
//!
//! The owner, 2026-12-03: "how can I add smb with share hidden.. usually I just say
//! smb://ip/myshare". A server's announced shares are found by listing it; a hidden one (not
//! announced, or named with a `$` at its end) is reached only by its name, and the address is
//! where that name is said.
//!
//! What is kept for such a remote is **one** entry in the service's list: rclone's `alias`
//! kind, whose target is the whole connection written out --
//! `remote = :smb,host=192.168.1.10,user=me,pass=<obscured>:share/folder` -- so that the entry
//! opens in the share, and forgetting the entry forgets everything that was made for it. The
//! password is kept as every remote's is: obscured by rclone, in the remotes' file. None of
//! this is said to whoever uses it: an entry made here says "SMB", as a server set up kind by
//! kind does ([`kind_of`]).

use std::time::Duration;

use serde_json::json;

use crate::Storage;

/// The address written as an example wherever one is asked for.
pub const EXAMPLE: &str = "smb://192.168.1.10/share";

/// What an address is an address of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Smb,
    Sftp,
    Ftp,
    WebDav,
}

impl Kind {
    /// rclone's name for it: what a remote's kind is, to [`crate::Remote`].
    pub fn backend(self) -> &'static str {
        match self {
            Kind::Smb => "smb",
            Kind::Sftp => "sftp",
            Kind::Ftp => "ftp",
            Kind::WebDav => "webdav",
        }
    }

    /// As it is said to people.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Smb => "SMB",
            Kind::Sftp => "SFTP",
            Kind::Ftp => "FTP",
            Kind::WebDav => "WebDAV",
        }
    }
}

/// An address, taken apart.
#[derive(Clone, PartialEq, Eq)]
pub struct Address {
    pub kind: Kind,
    /// `ftps://`, `davs://`: over TLS.
    pub secure: bool,
    /// A name or a number; an IPv6 number without its brackets.
    pub host: String,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub password: Option<String>,
    /// SMB's, where the user was written `DOMAIN;user` or `DOMAIN\user`.
    pub domain: Option<String>,
    /// SMB: the share, and any folders under it. SFTP: from the server's top if it begins
    /// with `/`, else from the user's own folder. FTP: from where the server lets one in.
    /// WebDAV: the address's path.
    pub path: String,
}

/// As it is shown, so that a password never reaches a log by way of `{:?}`.
impl std::fmt::Debug for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Address({}{})", self.shown(), if self.password.is_some() { ", with a password" } else { "" })
    }
}

/// Whether what was typed is meant as an address at all -- not whether it is a good one.
pub fn looks_like_address(text: &str) -> bool {
    let text = text.trim_start();
    text.contains("://") || text.starts_with("\\\\")
}

/// `%41` is `A`; a `%` that is not followed by two hex digits is itself, so that a password
/// typed as it is, with a per cent sign in it, is still that password.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A path's part, as an `http:` address carries it.
fn escape(part: &str) -> String {
    let mut out = String::with_capacity(part.len());
    for b in part.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn expected(what: &str) -> String {
    format!("{what} An address is written like {EXAMPLE}")
}

impl Address {
    /// Take an address apart, or say in plain words what is wrong with its shape.
    ///
    /// `kind://[user[:password]@]host[:port]/path`, where kind is `smb`, `sftp`, `ftp`, `ftps`,
    /// `dav` or `davs` (and `cifs`, `ssh`, `ftpes`, `webdav`, `webdavs` for the same); Windows'
    /// own `\\host\share\folder` is SMB. Anything odd in a user name, a password or a folder's
    /// name may be written as it is or as `%XX` -- a `/` in a password too (`server_end`).
    pub fn parse(text: &str) -> Result<Address, String> {
        let text = text.trim();
        if let Some(rest) = text.strip_prefix("\\\\") {
            return Address::parse(&format!("smb://{}", rest.replace('\\', "/")));
        }
        let Some((scheme, rest)) = text.split_once("://") else {
            return Err(expected("That is not an address."));
        };
        let scheme = scheme.to_ascii_lowercase();
        let (kind, secure) = match scheme.as_str() {
            "smb" | "cifs" => (Kind::Smb, false),
            "sftp" | "ssh" => (Kind::Sftp, false),
            "ftp" => (Kind::Ftp, false),
            "ftps" | "ftpes" => (Kind::Ftp, true),
            "dav" | "webdav" => (Kind::WebDav, false),
            "davs" | "webdavs" => (Kind::WebDav, true),
            // Not guessed at: an http address is as often a page as a WebDAV server, and there
            // is a kind for a plain web server's files already ("HTTP", in the list).
            "http" => return Err("For a WebDAV server, write dav:// in place of http://".into()),
            "https" => return Err("For a WebDAV server, write davs:// in place of https://".into()),
            "" => return Err(expected("The address has no kind before ://.")),
            other => return Err(format!("{other}:// is not a kind of address known here: smb://, sftp://, ftp://, ftps://, dav:// and davs:// are. An address is written like {EXAMPLE}")),
        };
        // The server's part ends at the first /, as every address's does...
        let first = rest.find('/').unwrap_or(rest.len());
        let plain = Address::parts(kind, secure, &scheme, &rest[..first], &rest[first..]);
        // ...unless that / was in a password typed as it is: `smb://me:12/34@nas/share`.
        let Some(end) = server_end(rest, first) else { return plain };
        let with_password = Address::parts(kind, secure, &scheme, &rest[..end], &rest[end..]);
        match (plain, with_password) {
            // Both make an address. A folder named with an @ after a server written with its
            // port is rarer than a password with a / in it -- but for WebDAV, whose folders are
            // often named by an e-mail address (Nextcloud's remote.php/dav/files/me@example.com).
            (Ok(plain), Ok(_)) if kind == Kind::WebDav => Ok(plain),
            (_, Ok(with_password)) => Ok(with_password),
            (Ok(plain), Err(_)) => Ok(plain),
            // What is wrong is said of the server after the @: the other reading's words would
            // be of the password (`pa is not a port`, from `me:pa/ss@...`).
            (Err(_), Err(why)) => Err(why),
        }
    }

    /// An address from its server's part (`[user[:password]@]host[:port]`) and its path.
    fn parts(kind: Kind, secure: bool, scheme: &str, authority: &str, path: &str) -> Result<Address, String> {
        // The last @: a password with an @ in it, written as it is, is still read whole.
        let (who, host_port) = match authority.rfind('@') {
            Some(at) => (Some(&authority[..at]), &authority[at + 1..]),
            None => (None, authority),
        };
        let (mut user, mut password, mut domain) = (None, None, None);
        if let Some(who) = who {
            let (name, pass) = match who.split_once(':') {
                Some((name, pass)) => (name, Some(pass)),
                None => (who, None),
            };
            let (d, name) = user_of(kind, &unescape(name));
            domain = d;
            user = (!name.is_empty()).then_some(name);
            password = pass.map(unescape).filter(|p| !p.is_empty());
        }
        let (host, port) = if let Some(rest) = host_port.strip_prefix('[') {
            let Some((host, after)) = rest.split_once(']') else {
                return Err(expected("The address's [ has no ] after it."));
            };
            match after.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None if after.is_empty() => (host, None),
                None => return Err(expected("After the ] comes a : and a port, or the /.")),
            }
        } else {
            match host_port.rsplit_once(':') {
                Some((host, _)) if host.contains(':') => return Err(format!("An IPv6 number goes in square brackets: {scheme}://[{host_port}]/\u{2026}")),
                Some((host, port)) => (host, Some(port)),
                None => (host_port, None),
            }
        };
        let host = unescape(host);
        if host.is_empty() {
            return Err(expected("The address names no server."));
        }
        if host.chars().any(|c| c.is_whitespace() || c == '/' || c == '\\') {
            return Err(expected("A server's name has no spaces in it."));
        }
        let port = match port {
            None | Some("") => None,
            Some(text) => match text.parse::<u16>() {
                Ok(port) if port > 0 => Some(port),
                _ => return Err(format!("{text} is not a port: a port is a number from 1 to 65535, as in {scheme}://{host}:{}/\u{2026}", default_port(kind, secure))),
            },
        };
        // Folders, one by one: a slash at the end or two together make no folder.
        let mut parts: Vec<String> = Vec::new();
        for part in path.split('/') {
            let part = unescape(part);
            match part.as_str() {
                "" | "." => {}
                ".." => return Err("The address may not have .. in it.".into()),
                _ => parts.push(part),
            }
        }
        let path = match kind {
            Kind::Smb => {
                if parts.is_empty() {
                    return Err(format!("Which share? Write its name after the server, as in smb://{host}/share"));
                }
                parts.join("/")
            }
            // An address's path is from the server's top; ~ is the user's own folder, and so is
            // no path at all.
            Kind::Sftp => match parts.first().map(String::as_str) {
                Some("~") => parts[1..].join("/"),
                Some(_) => format!("/{}", parts.join("/")),
                None if path.is_empty() => String::new(),
                None => "/".into(),
            },
            Kind::Ftp | Kind::WebDav => parts.join("/"),
        };
        Ok(Address { kind, secure, host, port, user, password, domain, path })
    }

    /// The user as it is typed: an SMB one with its domain, `DOMAIN\user` or `DOMAIN;user`.
    pub fn set_user(&mut self, typed: &str) {
        let (domain, user) = user_of(self.kind, typed.trim());
        if domain.is_some() {
            self.domain = domain;
        }
        self.user = (!user.is_empty()).then_some(user);
    }

    /// Whether a user must be named: there is no guest at an SSH server.
    pub fn needs_user(&self) -> bool {
        self.kind == Kind::Sftp
    }

    /// The address as it is shown: without its password, ever.
    pub fn shown(&self) -> String {
        let scheme = match (self.kind, self.secure) {
            (Kind::Smb, _) => "smb",
            (Kind::Sftp, _) => "sftp",
            (Kind::Ftp, false) => "ftp",
            (Kind::Ftp, true) => "ftps",
            (Kind::WebDav, false) => "dav",
            (Kind::WebDav, true) => "davs",
        };
        let mut out = format!("{scheme}://");
        if let Some(user) = &self.user {
            if let Some(domain) = &self.domain {
                out += &format!("{domain};");
            }
            out += &format!("{user}@");
        }
        out += &self.host_written();
        if let Some(port) = self.port {
            out += &format!(":{port}");
        }
        match (self.kind, self.path.as_str()) {
            (_, "") => {}
            (Kind::Sftp, path) if path.starts_with('/') => out += path,
            (Kind::Sftp, path) => out += &format!("/~/{path}"),
            (_, path) => out += &format!("/{path}"),
        }
        out
    }

    fn host_written(&self) -> String {
        if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() }
    }

    /// The share, for SMB.
    pub fn share(&self) -> &str {
        match self.kind {
            Kind::Smb => self.path.split('/').next().unwrap_or(""),
            _ => "",
        }
    }

    /// A name for the side list: the folder or share it opens in, or the server.
    pub fn suggested_name(&self, taken: &[String]) -> String {
        let last = self.path.rsplit('/').find(|p| !p.is_empty()).unwrap_or(&self.host);
        let mut name = clean_name(last);
        if name.is_empty() {
            name = clean_name(&self.host);
        }
        if name.is_empty() {
            name = self.kind.word().to_string();
        }
        unique_name(&name, taken)
    }

    /// What the entry's `remote` is: the whole connection, and the folder it opens in.
    /// `obscured` is the password as rclone keeps one (`core/obscure`), never the password.
    pub fn target(&self, obscured: Option<&str>) -> String {
        let mut settings: Vec<(&str, String)> = Vec::new();
        let mut path = self.path.clone();
        match self.kind {
            Kind::Smb | Kind::Sftp | Kind::Ftp => {
                settings.push(("host", self.host.clone()));
                // Always said: left out, rclone would use the name of whoever is logged in on
                // this machine, another on each machine that shares the list.
                let fallback = match self.kind {
                    Kind::Smb => "guest",
                    _ => "anonymous",
                };
                settings.push(("user", self.user.clone().unwrap_or_else(|| fallback.into())));
                if let Some(port) = self.port {
                    settings.push(("port", port.to_string()));
                }
                if self.kind == Kind::Smb {
                    if let Some(domain) = &self.domain {
                        settings.push(("domain", domain.clone()));
                    }
                }
                if self.kind == Kind::Ftp && self.secure {
                    // 990 is the port of TLS from the first byte; anywhere else TLS is asked
                    // for after connecting, which is what servers on 21 offer.
                    settings.push((if self.port == Some(990) { "tls" } else { "explicit_tls" }, "true".into()));
                }
            }
            Kind::WebDav => {
                let mut url = format!("{}://{}", if self.secure { "https" } else { "http" }, self.host_written());
                if let Some(port) = self.port {
                    url += &format!(":{port}");
                }
                for part in self.path.split('/').filter(|p| !p.is_empty()) {
                    url += &format!("/{}", escape(part));
                }
                settings.push(("url", url));
                settings.push(("vendor", "other".into()));
                if let Some(user) = &self.user {
                    settings.push(("user", user.clone()));
                }
                path = String::new();
            }
        }
        if let Some(obscured) = obscured {
            settings.push(("pass", obscured.to_string()));
        }
        let mut out = format!(":{}", self.kind.backend());
        for (key, value) in settings {
            out += &format!(",{key}={}", quoted(&value));
        }
        format!("{out}:{path}")
    }

    /// What went wrong, in plain words, from what the service said. Nothing of the service's
    /// own text is passed on but where no better is known, and then never with the connection
    /// in it.
    pub fn trouble(&self, raw: &str) -> String {
        let low = raw.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
        let place = match self.port {
            Some(port) => format!("{}:{port}", self.host_written()),
            None => self.host_written(),
        };
        if has(&["no such host", "server misbehaving", "name or service not known", "nodename nor servname", "no address associated"]) {
            return format!("No server called {} was found. Check the name, or write the server's number, as in {EXAMPLE}", self.host);
        }
        if has(&["connection refused", "no route to host", "network is unreachable", "i/o timeout", "timed out", "timeout", "connection reset", "host is down", "couldn't connect", "dial tcp", "no answer in time", "broken pipe", "eof"]) && !has(&["logon", "authenticate", "530 ", "401"]) {
            return format!("Cannot reach the server at {place}. Is the address right, and the server on and on this network?");
        }
        if has(&["logon is invalid", "logon failure", "bad username", "account does not exist", "account is currently disabled", "password has expired", "locked", "unable to authenticate", "no supported methods remain", "530 ", "login incorrect", "not logged in", "401", "unauthorized", "authentication fail", "permission denied"]) {
            return if self.password.is_none() && self.user.is_none() {
                "The server wants a user name and a password.".into()
            } else {
                "The server did not take that user name and password.".into()
            };
        }
        if has(&["share name cannot be found", "bad network name", "network name not found"]) {
            return format!("There is no share called {} on {}.", self.share(), self.host);
        }
        if has(&["access denied", "access is denied", "403", "forbidden"]) {
            return match self.kind {
                Kind::Smb => format!("The server does not let {} into {}.", self.user.as_deref().unwrap_or("a guest"), self.share()),
                _ => "The server does not let that user in there.".into(),
            };
        }
        if has(&["directory not found", "object not found", "name is not found", "path not found", "does not exist", "no such file", "404", "550 ", "not a directory", "is a file"]) {
            let folder = match self.kind {
                Kind::Smb => self.path.split_once('/').map(|(_, folder)| folder.to_string()).unwrap_or_default(),
                _ => self.path.clone(),
            };
            return if folder.is_empty() { "The server has no folder at that address.".into() } else { format!("There is no folder {folder} there.") };
        }
        if has(&["tls", "certificate", "x509"]) {
            return "The server's secure connection could not be set up: its certificate is not one this machine trusts, or it offers none.".into();
        }
        format!("The server at {place} could not be opened: {}", scrub(raw))
    }
}

fn default_port(kind: Kind, secure: bool) -> u16 {
    match (kind, secure) {
        (Kind::Smb, _) => 445,
        (Kind::Sftp, _) => 22,
        (Kind::Ftp, _) => 21,
        (Kind::WebDav, false) => 80,
        (Kind::WebDav, true) => 443,
    }
}

/// Where the server's part of `rest` (an address after its `://`) ends when the first `/` in it,
/// at `first`, was in a password written as it is -- `me:12/34@nas/share`, `me:pa/ss@nas` -- or
/// `None` where it cannot have been. A password is written after a user and a colon, so the
/// text before that `/` is `user:...`, with no `@` (an address whose server is there already,
/// `me:pw@nas/...`, is whole) and no `[` (an IPv6 number's); and an @ comes after it, which ends
/// the password. The server is what follows the @ up to the next `/`; a password with an @ in it
/// as well is still read whole (the last @ before that `/`).
fn server_end(rest: &str, first: usize) -> Option<usize> {
    let head = &rest[..first];
    if !head.contains(':') || head.contains('@') || head.starts_with('[') {
        return None;
    }
    let at = first + rest[first..].find('@')?;
    Some(rest[at..].find('/').map_or(rest.len(), |slash| at + slash))
}

/// The user as it is written, and a domain where the kind has one: SMB's, written `DOMAIN;user`
/// (as an smb: address has it) or `DOMAIN\user` (as Windows writes it). Nothing else is told a
/// domain apart from the user (`target`), so for every other kind the user is what was written,
/// whole -- an FTP or WebDAV server on Windows takes `DOMAIN\user` as its user's name.
fn user_of(kind: Kind, user: &str) -> (Option<String>, String) {
    if kind != Kind::Smb {
        return (None, user.to_string());
    }
    match user.split_once([';', '\\']) {
        Some((domain, user)) if !domain.is_empty() => (Some(domain.to_string()), user.to_string()),
        Some((_, user)) => (None, user.to_string()),
        None => (None, user.to_string()),
    }
}

/// A value in a connection: as it is where nothing in it could end it, else in double quotes
/// with its own doubled (rclone's `fs/fspath`).
fn quoted(value: &str) -> String {
    let plain = !value.is_empty() && !value.starts_with(['"', '\'']) && !value.contains([',', ':']);
    if plain { value.to_string() } else { format!("\"{}\"", value.replace('"', "\"\"")) }
}

/// The service's words with no connection in them: a `:kind,host=...,pass=...:` it may have
/// quoted is cut to its kind.
fn scrub(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    while let Some(at) = rest.find(",host=").or_else(|| rest.find(",url=")).or_else(|| rest.find("pass=")) {
        // Back to the connection's own start, forward to the end of the line: what follows a
        // connection in an error is its path, which says nothing the address did not.
        let start = rest[..at].rfind(':').unwrap_or(at);
        out += &rest[..start];
        out += "the server";
        rest = match rest[at..].find('\n') {
            Some(end) => &rest[at + end..],
            None => "",
        };
    }
    out += rest;
    out.trim().to_string()
}

/// What is said of a name that cannot be a remote's.
pub const NAME_RULE: &str = "A name may have only letters, digits, spaces and _ . + @ - in it.";

/// Whether a name can be a remote's: letters, digits, `_ . + @`, and `-` and spaces inside it.
pub fn name_is_usable(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with([' ', '-'])
        && !name.ends_with(' ')
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '+' | '@' | ' ' | '-'))
}

/// What of `text` a remote's name may have: `secret$` is "secret".
fn clean_name(text: &str) -> String {
    let kept: String = text.chars().map(|c| if c.is_alphanumeric() || matches!(c, '_' | '.' | '+' | '@' | ' ' | '-') { c } else { ' ' }).collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ").trim_start_matches('-').trim().to_string()
}

/// `name`, or `name 2`, `name 3`... where there is one by that name already. Names are told
/// apart whatever their capitals: the Mac's disk does not tell them apart either.
pub fn unique_name(name: &str, taken: &[String]) -> String {
    let is_taken = |n: &str| taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    if !is_taken(name) {
        return name.to_string();
    }
    (2..).map(|n| format!("{name} {n}")).find(|n| !is_taken(n)).unwrap()
}

/// What kind a remote is to whoever looks at it: an entry made from an address is the kind of
/// its server, not the "alias" it is kept as.
pub fn kind_of(kind: &str, target: Option<&str>) -> String {
    if kind == "alias" {
        if let Some(inner) = target.and_then(|t| t.strip_prefix(':')) {
            let end = inner.find([',', ':']).unwrap_or(inner.len());
            if end > 0 {
                return inner[..end].to_string();
            }
        }
    }
    kind.to_string()
}

impl Storage {
    /// Add the remote at `address` under `name`: one entry, which opens in the address's share
    /// or folder. The connection is tried first -- the folder is listed -- and nothing is kept
    /// unless that worked, so a wrong address leaves no dead entry. Errors are plain words.
    pub fn add_address(&self, name: &str, address: &Address) -> Result<(), String> {
        self.add_address_in(&crate::Call::new(), name, address)
    }

    /// [`Storage::add_address`] as `call`, which another thread may call off: the attempt to
    /// reach the address is then ended, and the remote is not made.
    pub fn add_address_in(&self, call: &crate::Call, name: &str, address: &Address) -> Result<(), String> {
        if !name_is_usable(name) {
            return Err(NAME_RULE.into());
        }
        if address.needs_user() && address.user.is_none() {
            return Err("A user name is needed.".into());
        }
        if call.is_off() {
            return Err(crate::CALLED_OFF.into());
        }
        if self.remotes()?.iter().any(|r| r.name.eq_ignore_ascii_case(name)) {
            return Err(format!("There is a remote called {name} already: give this one another name."));
        }
        let mut password = address.password.clone().filter(|p| !p.is_empty());
        if address.kind == Kind::Ftp && address.user.is_none() && password.is_none() {
            // What an FTP server that lets anyone in expects to be told.
            password = Some("anonymous".into());
        }
        let obscured = match &password {
            Some(clear) => Some(self.rc_in(call, "core/obscure", json!({"clear": clear}), Duration::from_secs(60))?.get("obscured").and_then(|o| o.as_str()).map(str::to_string).ok_or("the storage service did not hide the password")?),
            None => None,
        };
        let target = address.target(obscured.as_deref());
        // Not rclone's patience: a minute to connect and ten tries is a long wait to be told an
        // address was mistyped.
        self.rc_in(call, "operations/list", json!({"fs": target, "remote": "", "_config": {"ConnectTimeout": "10s", "LowLevelRetries": 1}}), Duration::from_secs(45))
            .map_err(|e| if e == crate::CALLED_OFF { e } else { address.trouble(&e) })?;
        if call.is_off() {
            return Err(crate::CALLED_OFF.into());
        }
        let made = self.rc_named(Some(&call.id), "config/create", json!({"name": name, "type": "alias", "parameters": {"remote": target}, "opt": {"nonInteractive": true, "obscure": false}}), Duration::from_secs(60));
        // Called off as it was being made: made, it is taken away again -- called off is not made.
        if call.is_off() {
            if made.is_ok() {
                let _ = self.rc("config/delete", json!({"name": name}));
            }
            return Err(crate::CALLED_OFF.into());
        }
        made.map_err(|e| scrub(&e))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Address {
        Address::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    #[test]
    fn the_owners_address_is_a_server_and_a_share() {
        let a = parsed("smb://192.168.1.10/myshare");
        assert!(a == Address { kind: Kind::Smb, secure: false, host: "192.168.1.10".into(), port: None, user: None, password: None, domain: None, path: "myshare".into() });
        assert_eq!(a.share(), "myshare");
        assert_eq!(a.shown(), "smb://192.168.1.10/myshare");
    }

    #[test]
    fn user_password_and_port_are_read_from_the_address() {
        let a = parsed("smb://me:secret@nas.local:4455/hidden");
        assert_eq!((a.user.as_deref(), a.password.as_deref(), a.port, a.host.as_str(), a.path.as_str()), (Some("me"), Some("secret"), Some(4455), "nas.local", "hidden"));
        // The password is never in what is shown.
        assert_eq!(a.shown(), "smb://me@nas.local:4455/hidden");
        assert_eq!(format!("{a:?}"), "Address(smb://me@nas.local:4455/hidden, with a password)");
        let a = parsed("smb://me@nas/share");
        assert_eq!((a.user.as_deref(), a.password), (Some("me"), None));
        // A colon and nothing after it is no password, and so one is asked for.
        assert_eq!(parsed("smb://me:@nas/share").password, None);
    }

    #[test]
    fn odd_characters_in_a_password_as_typed_or_escaped() {
        // Written as it is: an @, a colon, a slash-free jumble, a per cent sign that is no escape.
        let a = parsed("smb://me:p@ss:w%rd!@10.0.0.5/share");
        assert_eq!((a.user.as_deref(), a.password.as_deref(), a.host.as_str()), (Some("me"), Some("p@ss:w%rd!"), "10.0.0.5"));
        // Escaped: a slash, an @, a space, a per cent sign and two bytes of UTF-8.
        let a = parsed("smb://j%C3%BCrgen:a%2Fb%40c%20d%25%C3%A9@host/share");
        assert_eq!((a.user.as_deref(), a.password.as_deref()), (Some("jürgen"), Some("a/b@c d%é")));
        // A per cent sign at the very end, and one before a single hex digit.
        assert_eq!(parsed("smb://me:100%@host/share").password.as_deref(), Some("100%"));
        assert_eq!(parsed("smb://me:5%a@host/share").password.as_deref(), Some("5%a"));
    }

    /// A password with a / in it, typed as it is: the / was taken for the end of the server's
    /// part -- `me:1234` a server and its port, the rest of the password a share, shown as the
    /// address and said in errors ("pa is not a port").
    #[test]
    fn a_slash_in_a_password_as_typed() {
        let a = parsed("smb://me:1234/5678@nas/share");
        assert_eq!((a.user.as_deref(), a.password.as_deref(), a.host.as_str(), a.port, a.path.as_str()), (Some("me"), Some("1234/5678"), "nas", None, "share"));
        assert_eq!(a.shown(), "smb://me@nas/share");
        let a = parsed("smb://me:qq/zz@nas/share/Films");
        assert_eq!((a.password.as_deref(), a.host.as_str(), a.path.as_str(), a.shown().as_str()), (Some("qq/zz"), "nas", "share/Films", "smb://me@nas/share/Films"));
        // Several, with an @ and a colon among them; a port after the server; a domain.
        let a = parsed("smb://me:a/b/c@d@nas:4455/share");
        assert_eq!((a.password.as_deref(), a.host.as_str(), a.port, a.path.as_str()), (Some("a/b/c@d"), "nas", Some(4455), "share"));
        assert_eq!(parsed("smb://me:qq:zz/yy@nas/share").password.as_deref(), Some("qq:zz/yy"));
        let a = parsed("smb://OFFICE;me:x/y@nas/share");
        assert_eq!((a.domain.as_deref(), a.user.as_deref(), a.password.as_deref()), (Some("OFFICE"), Some("me"), Some("x/y")));
        // The other kinds: an SSH server with no path is the user's own folder.
        let a = parsed("sftp://me:12/34@host");
        assert_eq!((a.user.as_deref(), a.password.as_deref(), a.host.as_str(), a.path.as_str()), (Some("me"), Some("12/34"), "host", ""));
        assert_eq!(parsed("ftp://me:qq/zz@host:2121/pub").target(None), ":ftp,host=host,user=me,port=2121:pub");
        // What is wrong is said of the server after the @, never with the password in it.
        for bad in ["smb://uu:qq/zz@nas", "smb://uu:qq/zz@nas:port/share", "smb://uu:qq:zz/yy@/share", "smb://uu:qq/zz@na s/share"] {
            let said = Address::parse(bad).unwrap_err();
            assert!(!said.contains("qq") && !said.contains("zz") && !said.contains("uu"), "{bad}: {said}");
        }
        assert_eq!(Address::parse("smb://uu:qq/zz@nas").unwrap_err(), "Which share? Write its name after the server, as in smb://nas/share");
    }

    /// The other way round: a folder named with an @ is a folder, and a WebDAV server written
    /// with its port keeps it -- Nextcloud's folders are named by an e-mail address.
    #[test]
    fn a_folder_named_with_an_at_is_still_a_folder() {
        assert_eq!(parsed("smb://nas/share/me@home").path, "share/me@home");
        // Read with a password, it would have no share.
        let a = parsed("smb://nas:445/share/me@home");
        assert_eq!((a.host.as_str(), a.port, a.user, a.path.as_str()), ("nas", Some(445), None, "share/me@home"));
        // A server whole before the first /: what comes after it is the path, whatever is in it.
        let a = parsed("smb://me:pw@nas/share/me@home/docs");
        assert_eq!((a.password.as_deref(), a.host.as_str(), a.path.as_str()), (Some("pw"), "nas", "share/me@home/docs"));
        let a = parsed("davs://cloud.example.com:8443/remote.php/dav/files/me@example.com/");
        assert_eq!((a.host.as_str(), a.port, a.user, a.path.as_str()), ("cloud.example.com", Some(8443), None, "remote.php/dav/files/me@example.com"));
        let a = parsed("dav://[::1]:8080/files/me@example.com");
        assert_eq!((a.host.as_str(), a.port, a.path.as_str()), ("::1", Some(8080), "files/me@example.com"));
        let a = parsed("sftp://[fe80::1]/home/me@corp.example.com");
        assert_eq!((a.host.as_str(), a.user, a.path.as_str()), ("fe80::1", None, "/home/me@corp.example.com"));
        assert_eq!(parsed("sftp://me@host/home/me@corp").path, "/home/me@corp");
    }

    /// Only SMB is told a domain (`target`): anywhere else `DOMAIN\user` is the user's whole name,
    /// as a Windows FTP or WebDAV server takes it, and was cut to "user".
    #[test]
    fn only_smb_tells_a_domain_from_its_user() {
        let a = parsed("sftp://CORP;me@host/srv");
        assert_eq!((a.domain.as_deref(), a.user.as_deref()), (None, Some("CORP;me")));
        assert_eq!(a.target(None), ":sftp,host=host,user=CORP;me:/srv");
        let mut a = parsed("davs://cloud.example.com/dav");
        a.set_user("CORP\\me");
        assert_eq!((a.domain.as_deref(), a.user.as_deref()), (None, Some("CORP\\me")));
        assert_eq!(a.target(None), ":webdav,url=\"https://cloud.example.com/dav\",vendor=other,user=CORP\\me:");
        assert_eq!(a.shown(), "davs://CORP\\me@cloud.example.com/dav");
        let mut a = parsed("ftp://host/pub");
        a.set_user(" CORP;me ");
        assert_eq!((a.domain.as_deref(), a.user.as_deref()), (None, Some("CORP;me")));
        let a = parsed("smb://CORP;me@nas/share");
        assert_eq!((a.domain.as_deref(), a.user.as_deref()), (Some("CORP"), Some("me")));
        assert_eq!(a.target(None), ":smb,host=nas,user=me,domain=CORP:share");
    }

    #[test]
    fn a_domain_is_written_with_the_user() {
        let a = parsed("smb://OFFICE;me:pw@server/share");
        assert_eq!((a.domain.as_deref(), a.user.as_deref(), a.password.as_deref()), (Some("OFFICE"), Some("me"), Some("pw")));
        assert_eq!(a.shown(), "smb://OFFICE;me@server/share");
        let mut a = parsed("smb://server/share");
        a.set_user("OFFICE\\me");
        assert_eq!((a.domain.as_deref(), a.user.as_deref()), (Some("OFFICE"), Some("me")));
        a.set_user("you");
        assert_eq!((a.domain.as_deref(), a.user.as_deref()), (Some("OFFICE"), Some("you")));
        a.set_user("  ");
        assert_eq!(a.user, None);
    }

    #[test]
    fn an_ipv6_number_goes_in_brackets() {
        let a = parsed("smb://[fe80::1]/share");
        assert_eq!((a.host.as_str(), a.port), ("fe80::1", None));
        let a = parsed("smb://me:pw@[2001:db8::7]:4455/share/folder");
        assert_eq!((a.host.as_str(), a.port, a.user.as_deref(), a.path.as_str()), ("2001:db8::7", Some(4455), Some("me"), "share/folder"));
        assert_eq!(a.shown(), "smb://me@[2001:db8::7]:4455/share/folder");
        assert!(Address::parse("smb://fe80::1/share").unwrap_err().contains("square brackets"));
        assert!(Address::parse("smb://[fe80::1/share").is_err());
        assert!(Address::parse("smb://[fe80::1]x/share").is_err());
    }

    #[test]
    fn shares_with_spaces_dollars_and_folders_under_them() {
        assert_eq!(parsed("smb://nas/My Films").path, "My Films");
        assert_eq!(parsed("smb://nas/My%20Films/").path, "My Films");
        assert_eq!(parsed("smb://nas/secret$").path, "secret$");
        assert_eq!(parsed("smb://nas/secret$").share(), "secret$");
        let a = parsed("smb://nas/share/Films/2024//");
        assert_eq!((a.path.as_str(), a.share()), ("share/Films/2024", "share"));
        assert_eq!(parsed("SMB://NAS/Share").path, "Share");
        assert_eq!(parsed("  smb://nas/share  ").path, "share");
        assert_eq!(parsed("cifs://nas/share").kind, Kind::Smb);
        // As Windows writes it.
        let a = parsed("\\\\nas\\secret$\\Films");
        assert_eq!((a.kind, a.host.as_str(), a.path.as_str()), (Kind::Smb, "nas", "secret$/Films"));
    }

    #[test]
    fn bad_shapes_say_what_is_expected() {
        for bad in ["smb://", "smb:///share", "nas/share", "smb://na s/share", "://nas/share"] {
            let said = Address::parse(bad).unwrap_err();
            assert!(said.contains(EXAMPLE), "{bad}: {said}");
        }
        // No share: said with the server that was typed.
        assert_eq!(Address::parse("smb://10.0.0.5").unwrap_err(), "Which share? Write its name after the server, as in smb://10.0.0.5/share");
        assert_eq!(Address::parse("smb://10.0.0.5/").unwrap_err(), "Which share? Write its name after the server, as in smb://10.0.0.5/share");
        assert!(Address::parse("smb://nas:port/share").unwrap_err().contains("is not a port"));
        assert!(Address::parse("smb://nas:0/share").is_err());
        assert!(Address::parse("smb://nas:70000/share").is_err());
        assert!(Address::parse("smb://nas/share/../other").is_err());
        assert!(Address::parse("nfs://nas/share").unwrap_err().contains("nfs:// is not a kind of address known here"));
        // Not guessed at.
        assert!(Address::parse("https://cloud.example.com/dav").unwrap_err().contains("davs://"));
        assert!(Address::parse("http://cloud.example.com/dav").unwrap_err().contains("dav://"));
        assert!(looks_like_address("smb://x") && looks_like_address("\\\\nas\\x") && looks_like_address("https://x"));
        assert!(!looks_like_address("google") && !looks_like_address("s3") && !looks_like_address("smb"));
    }

    #[test]
    fn the_other_kinds_of_address() {
        let a = parsed("sftp://me@host:2222/srv/films");
        assert_eq!((a.kind, a.port, a.path.as_str()), (Kind::Sftp, Some(2222), "/srv/films"));
        assert_eq!(a.shown(), "sftp://me@host:2222/srv/films");
        // No path: the user's own folder; a slash alone: the server's top; ~ the own folder.
        assert_eq!(parsed("sftp://me@host").path, "");
        assert_eq!(parsed("sftp://me@host/").path, "/");
        assert_eq!(parsed("sftp://me@host/~/films").path, "films");
        assert_eq!(parsed("sftp://me@host/~/films").shown(), "sftp://me@host/~/films");
        assert_eq!(parsed("ssh://me@host/~").path, "");
        assert!(parsed("sftp://host/x").needs_user() && !parsed("smb://host/x").needs_user());
        let a = parsed("ftp://ftp.example.org/pub/files/");
        assert_eq!((a.kind, a.secure, a.path.as_str()), (Kind::Ftp, false, "pub/files"));
        assert!(parsed("ftps://host/").secure && parsed("ftpes://host").secure);
        let a = parsed("davs://me@cloud.example.com/remote.php/dav/files/me");
        assert_eq!((a.kind, a.secure, a.path.as_str()), (Kind::WebDav, true, "remote.php/dav/files/me"));
        assert_eq!(parsed("webdav://host:8080").shown(), "dav://host:8080");
    }

    #[test]
    fn what_is_written_for_an_smb_share() {
        // The owner's case: one entry, the share in it.
        assert_eq!(parsed("smb://192.168.1.10/myshare").target(None), ":smb,host=192.168.1.10,user=guest:myshare");
        let a = parsed("smb://OFFICE;me:secret@nas.local:4455/secret$/Films/2024");
        // The password as the service obscured it; the clear one is nowhere in it.
        let target = a.target(Some("b2JzY3VyZWQ"));
        assert_eq!(target, ":smb,host=nas.local,user=me,port=4455,domain=OFFICE,pass=b2JzY3VyZWQ:secret$/Films/2024");
        assert!(!target.contains("secret@") && !target.contains("pass=secret"));
        // Values that would end a value are quoted, and their quotes doubled.
        let mut a = parsed("smb://[fe80::1]/My Films");
        a.set_user("o'brien, \"the\" one");
        assert_eq!(a.target(None), ":smb,host=\"fe80::1\",user=\"o'brien, \"\"the\"\" one\":My Films");
        a.set_user("'quoted'");
        assert_eq!(a.target(None), ":smb,host=\"fe80::1\",user=\"'quoted'\":My Films");
    }

    #[test]
    fn what_is_written_for_the_other_kinds() {
        assert_eq!(parsed("sftp://me@host:2222/srv/films").target(Some("xx")), ":sftp,host=host,user=me,port=2222,pass=xx:/srv/films");
        assert_eq!(parsed("sftp://me@host").target(None), ":sftp,host=host,user=me:");
        assert_eq!(parsed("ftp://ftp.example.org/pub").target(Some("yy")), ":ftp,host=ftp.example.org,user=anonymous,pass=yy:pub");
        assert_eq!(parsed("ftps://me@host/x").target(None), ":ftp,host=host,user=me,explicit_tls=true:x");
        assert_eq!(parsed("ftps://me@host:990/x").target(None), ":ftp,host=host,user=me,port=990,tls=true:x");
        assert_eq!(parsed("davs://me@cloud.example.com/remote.php/dav/My Files").target(Some("zz")), ":webdav,url=\"https://cloud.example.com/remote.php/dav/My%20Files\",vendor=other,user=me,pass=zz:");
        assert_eq!(parsed("dav://[::1]:8080/").target(None), ":webdav,url=\"http://[::1]:8080\",vendor=other:");
    }

    #[test]
    fn an_entry_made_from_an_address_is_the_kind_of_its_server() {
        assert_eq!(kind_of("alias", Some(":smb,host=nas,user=me,pass=xx:share")), "smb");
        assert_eq!(kind_of("alias", Some(":sftp,host=h,user=me:")), "sftp");
        assert_eq!(kind_of("alias", Some(":webdav,url=\"https://x/y\":")), "webdav");
        // A folder of another remote, or of this machine, is still a folder.
        assert_eq!(kind_of("alias", Some("Drive:Photos")), "alias");
        assert_eq!(kind_of("alias", Some("/home/me/films")), "alias");
        assert_eq!(kind_of("alias", None), "alias");
        assert_eq!(kind_of("smb", None), "smb");
        assert_eq!(kind_of("drive", Some(":smb,")), "drive");
    }

    #[test]
    fn names_for_the_side_list() {
        let none: Vec<String> = Vec::new();
        assert_eq!(parsed("smb://192.168.1.10/myshare").suggested_name(&none), "myshare");
        assert_eq!(parsed("smb://nas/secret$").suggested_name(&none), "secret");
        assert_eq!(parsed("smb://nas/share/My Films").suggested_name(&none), "My Films");
        assert_eq!(parsed("sftp://me@host.example.org").suggested_name(&none), "host.example.org");
        assert_eq!(parsed("smb://nas/$$$").suggested_name(&none), "nas");
        assert_eq!(parsed("dav://[::1]/").suggested_name(&none), "1");
        let taken = vec!["MyShare".to_string(), "myshare 2".to_string(), "Drive".to_string()];
        assert_eq!(parsed("smb://192.168.1.10/myshare").suggested_name(&taken), "myshare 3");
        assert!(name_is_usable("My Films 2") && name_is_usable("nas-2.local") && name_is_usable("jürgen"));
        for bad in ["", " x", "x ", "-x", "a:b", "a/b", "secret$"] {
            assert!(!name_is_usable(bad), "{bad}");
        }
    }

    #[test]
    fn troubles_are_plain_words_and_never_carry_the_connection() {
        let a = parsed("smb://me:secret@10.0.0.5:4455/hidden/Films");
        assert_eq!(a.trouble("dial tcp 10.0.0.5:4455: connect: connection refused"), "Cannot reach the server at 10.0.0.5:4455. Is the address right, and the server on and on this network?");
        assert_eq!(a.trouble("dial tcp 10.0.0.5:4455: i/o timeout"), "Cannot reach the server at 10.0.0.5:4455. Is the address right, and the server on and on this network?");
        assert_eq!(a.trouble("response error: The attempted logon is invalid. This is either due to a bad username or authentication information."), "The server did not take that user name and password.");
        assert_eq!(a.trouble("response error: {Network Name Not Found} The specified share name cannot be found on the remote server."), "There is no share called hidden on 10.0.0.5.");
        assert_eq!(a.trouble("response error: {Access Denied} A process has requested access to an object but has not been granted those access rights."), "The server does not let me into hidden.");
        assert_eq!(a.trouble("directory not found"), "There is no folder Films there.");
        assert_eq!(parsed("smb://nosuch.invalid/x").trouble("dial tcp: lookup nosuch.invalid: no such host"), format!("No server called nosuch.invalid was found. Check the name, or write the server's number, as in {EXAMPLE}"));
        assert_eq!(parsed("smb://nas/x").trouble("response error: The attempted logon is invalid."), "The server wants a user name and a password.");
        // Whatever is not known is passed on without the connection that rclone may quote.
        let said = a.trouble("failed to make sense of \":smb,host=10.0.0.5,user=me,pass=b2JzY3VyZWQ:hidden/Films\": something new");
        assert!(!said.contains("pass=") && !said.contains("b2JzY3VyZWQ") && !said.contains("user=me"), "{said}");
        assert!(said.starts_with("The server at 10.0.0.5:4455 could not be opened:"), "{said}");
        assert_eq!(scrub("nothing of the kind"), "nothing of the kind");
    }

    /// A connection string read as rclone reads one (`fs/fspath`): the kind, its settings and
    /// the path.
    fn connection(text: &str) -> (String, Vec<(String, String)>, String) {
        let mut chars = text.strip_prefix(':').unwrap().chars().peekable();
        let mut kind = String::new();
        while let Some(c) = chars.next_if(|c| !matches!(c, ',' | ':')) {
            kind.push(c);
        }
        let mut settings = Vec::new();
        while chars.next_if_eq(&',').is_some() {
            let (mut key, mut value) = (String::new(), String::new());
            while let Some(c) = chars.next_if(|c| *c != '=') {
                key.push(c);
            }
            chars.next();
            if let Some(quote) = chars.next_if(|c| matches!(c, '"' | '\'')) {
                loop {
                    let c = chars.next().expect("the quote's end");
                    if c == quote && chars.next_if_eq(&quote).is_none() {
                        break;
                    }
                    value.push(c);
                }
            } else {
                while let Some(c) = chars.next_if(|c| !matches!(c, ',' | ':')) {
                    value.push(c);
                }
            }
            settings.push((key, value));
        }
        assert_eq!(chars.next(), Some(':'), "{text}");
        (kind, settings, chars.collect())
    }

    /// Whatever the names, the password and the folders are made of: written with their odd
    /// characters escaped they are read as they were, what is kept for rclone says the same, the
    /// password is not in what is shown, and no folder leads up out of the share.
    #[test]
    fn an_address_is_read_as_it_was_meant() {
        let mut at = 0x5eed_0a24u64;
        let mut next = |below: usize| {
            at ^= at << 13;
            at ^= at >> 7;
            at ^= at << 17;
            (at >> 11) as usize % below
        };
        const ODD: &[&str] = &["a", "Q", "7", ":", " ", "%", "%41", "..", ".", "\\", "?", "#", "@", ",", "=", "\"", "'", "\u{e9}", "[", "]", ";", "/", "$"];
        // (A folder's name has no / in it. Written %2F there it is one between two folders, and `..%2F` is
        // then a way up that is not refused: hunt 24, described.)
        let mut word = |most: usize, but: &str| -> String {
            (0..1 + next(most)).map(|_| ODD[next(ODD.len())]).filter(|c| !but.contains(c)).collect()
        };
        for _ in 0..200_000 {
            let (user, password) = (word(4, ";\\"), format!("{}ZZ", word(5, "")));
            let folders: Vec<String> = (0..1 + word(2, "").len() % 3).map(|_| word(3, "/")).collect();
            let text = format!("smb://{}:{}@nas/{}", escape(&user), escape(&password), folders.iter().map(|f| escape(f)).collect::<Vec<_>>().join("/"));
            let Ok(a) = Address::parse(&text) else {
                assert!(folders.iter().any(|f| f == "..") || folders.iter().all(|f| f.is_empty() || f == "."), "{text}");
                continue;
            };
            assert!(!a.path.split('/').any(|p| p == ".." || p == "."), "{text} leads to {}", a.path);
            assert_eq!((a.host.as_str(), a.password.as_deref()), ("nas", Some(password.as_str())), "{text}");
            assert_eq!(a.user.as_deref().unwrap_or(""), user, "{text}");
            assert!(!a.shown().contains("ZZ") && !format!("{a:?}").contains("ZZ"), "{text}");
            let (kind, settings, path) = connection(&a.target(Some("b2Jz")));
            let of = |key: &str| settings.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
            assert_eq!((kind.as_str(), of("host"), of("pass"), path.as_str()), ("smb", Some("nas"), Some("b2Jz"), a.path.as_str()), "{text}");
            assert_eq!(of("user"), Some(if user.is_empty() { "guest" } else { &user }), "{text}");
        }
    }
}
