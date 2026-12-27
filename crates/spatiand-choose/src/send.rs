//! The sender: `spatiand-choose --send <file> <remote:path>`, started by the chooser on its own
//! when something is saved to a remote, so that it outlives the chooser and the program that
//! asked.
//!
//! The program (SpatiMesh's Chromium) was given a path of this machine, `<file>`, in a folder of
//! the outbox made for this one save (`own.rs`), and writes it there in its own time: a download
//! as `<name>.crdownload`, renamed to `<name>` once it is whole; a page's File System Access
//! write as `<name>.crswap`, renamed over `<name>` once the page closes it. So the sender waits
//! until the file is there under its name, nothing temporary is beside it, and nothing in the
//! folder has changed for two seconds ([`Rules`]); while a temporary file is there it waits as
//! long as that takes (a download paused); nothing ever written, it gives up after half an hour
//! (the save was cancelled). Then it moves what is there to the remote (rclone's
//! `operations/movefile`), trying again a few times, and takes the folder away. What it could not
//! move stays where it is -- for a week, `own::tidy` -- and its log, `send.log` beside the
//! outbox, says where.
//!
//! A page's File System Access write is not done when it is sent: the page keeps the file's handle
//! and writes it again where it was chosen -- SpatiMesh's PDF viewer saves there at every later
//! Save, a web editor at every save of its own -- and the API writes only a file that is there.
//! So a page's file (its swap file seen, [`Seen`]) is copied to the remote instead, kept, and kept
//! in step with it ([`keep_in_step`]): each write, once whole and still, sent again, for as long
//! as the program that asked runs (its process, given by the chooser) and at most a day after the
//! last; then the folder goes, unless something in it could not be sent.
//!
//! It has no window, and says nothing in the room: Spatiand's applications have no way to show
//! the buddy a notice of their own (the room's notice card is for the platform's notifications),
//! so the log is all it can say.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::own;
use crate::place::Place;
use crate::remote::Remotes;

/// How long the sender waits, and for what.
#[derive(Debug, Clone)]
pub struct Rules {
    /// How often the folder is looked at.
    pub every: Duration,
    /// How long nothing in it has to have changed.
    pub settled: Duration,
    /// How long an empty file of its name, never written through a temporary one, is waited on:
    /// the File System Access API makes the file as it is chosen, before the page writes it.
    pub placeholder: Duration,
    /// How long nothing at all is waited on before the save is taken to have been cancelled.
    pub give_up: Duration,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules { every: Duration::from_millis(500), settled: Duration::from_secs(2), placeholder: Duration::from_secs(30), give_up: Duration::from_secs(30 * 60) }
    }
}

/// The pauses before each try after the first.
pub const PAUSES: [Duration; 4] = [Duration::from_secs(5), Duration::from_secs(15), Duration::from_secs(45), Duration::from_secs(120)];

#[derive(Debug, Clone, PartialEq)]
pub enum Waited {
    /// Written, and still: to be sent.
    Ready,
    /// Nothing written in all the time given: the save was cancelled.
    Nothing,
}

/// Something in the folder, as it is at a look: its path in it, whether it is a folder, its
/// size and when it last changed.
#[derive(Debug, Clone, PartialEq)]
struct Thing {
    path: PathBuf,
    folder: bool,
    size: u64,
    changed: Option<std::time::SystemTime>,
}

/// A browser's file not yet whole: Chromium's download, or its File System Access write.
fn temporary(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    name.ends_with(".crdownload") || name.ends_with(".crswap")
}

/// Everything in the folder but the chooser's own files, in a steady order.
fn look(folder: &Path) -> Vec<Thing> {
    fn walk(dir: &Path, within: &Path, out: &mut Vec<Thing>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if within.as_os_str().is_empty() && (name == own::PLACE_FILE || name == own::SENDER_FILE) {
                continue;
            }
            let Ok(meta) = entry.path().symlink_metadata() else { continue };
            let path = within.join(&name);
            out.push(Thing { path: path.clone(), folder: meta.is_dir(), size: meta.len(), changed: meta.modified().ok() });
            if meta.is_dir() {
                walk(&entry.path(), &path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(folder, Path::new(""), &mut out);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// The names that came and went in the outbox's folder as the program wrote: by the folder's own
/// events (`notify`: inotify on Linux and Android, FSEvents on the Mac), for a look every half
/// second misses a swap file that lived a moment; and by those looks, where there are no events.
#[derive(Default)]
pub struct Seen {
    names: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>,
    _watcher: Option<notify::RecommendedWatcher>,
}

impl Seen {
    /// The names in `folder` from now on.
    pub fn watch(folder: &Path) -> Seen {
        use notify::Watcher;
        let names: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<String>>> = Default::default();
        let heard = names.clone();
        // What is made, written, renamed and removed names it; a file only opened or read was
        // there already, and woke the watcher's thread for nothing (so changes only are asked).
        let config = notify::Config::default().with_event_kinds(notify::EventKindMask::CORE);
        let watcher = notify::RecommendedWatcher::new(
            move |event: notify::Result<notify::Event>| {
                let Ok(event) = event else { return };
                let mut heard = heard.lock().unwrap_or_else(|e| e.into_inner());
                for path in &event.paths {
                    if let Some(name) = path.file_name() {
                        heard.insert(name.to_string_lossy().into_owned());
                    }
                }
            },
            config,
        );
        let watcher = match watcher {
            Ok(mut watcher) => match watcher.watch(folder, notify::RecursiveMode::NonRecursive) {
                Ok(()) => Some(watcher),
                Err(e) => {
                    log::warn!("{} not watched, only looked at: {e}", folder.display());
                    None
                }
            },
            Err(e) => {
                log::warn!("no watching of folders here, only looking: {e}");
                None
            }
        };
        Seen { names, _watcher: watcher }
    }

    fn note(&self, things: &[Thing]) {
        let mut names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        for thing in things {
            names.insert(thing.path.to_string_lossy().into_owned());
        }
    }

    /// Whether anything was seen being written for `name`: a swap file or a download's part.
    fn wrote_through(&self, name: &str) -> bool {
        let names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        names.contains(&format!("{name}.crswap")) || names.contains(&format!("{name}.crdownload"))
    }

    /// Whether `name` was written by a page through the File System Access API -- its swap file
    /// (`name.crswap`) seen, and no download's (`name.crdownload`) -- which writes it again where
    /// it was chosen, and so is kept in step rather than moved away.
    pub fn page_write(&self, name: &str) -> bool {
        let names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        names.contains(&format!("{name}.crswap")) && !names.contains(&format!("{name}.crdownload"))
    }
}

/// [`wait_seeing`] with nothing noted and no program known to have asked: the tests' way in.
#[cfg(test)]
pub fn wait(folder: &Path, name: &str, rules: &Rules) -> Waited {
    wait_seeing(folder, name, rules, &Seen::default(), None)
}

/// Wait for the program to have written `name` into `folder`, by the [`Rules`], what was looked
/// at noted in `seen`; given up as soon as the program that asked (`asker`) has ended with
/// nothing whole written -- it writes nothing more.
pub fn wait_seeing(folder: &Path, name: &str, rules: &Rules, seen: &Seen, asker: Option<i32>) -> Waited {
    let mut last_seen = Instant::now();
    let mut seen_temporary = false;
    let mut before: Option<Vec<Thing>> = None;
    let mut same_since = Instant::now();
    loop {
        let now = look(folder);
        seen.note(&now);
        let busy = now.iter().any(|t| temporary(&t.path));
        seen_temporary |= busy || seen.wrote_through(name);
        if !now.is_empty() {
            last_seen = Instant::now();
        }
        if before.as_ref() != Some(&now) {
            before = Some(now.clone());
            same_since = Instant::now();
        }
        let still = same_since.elapsed();
        // The File System Access API's empty file, made as it was chosen, that nothing has been
        // written through yet.
        let placeholder = now.len() == 1 && now[0].path.as_os_str() == name && now[0].size == 0 && !now[0].folder && !seen_temporary;
        if !busy && !now.is_empty() && still >= rules.settled {
            match now.iter().find(|t| t.path.as_os_str() == name) {
                // With the program that asked known, waited on as long as it runs (a page may
                // write a while after its file was chosen), and never sent: an empty file over
                // the remote's, which the buddy may have said Replace to, would lose it. With
                // none known, as before: half a minute, then sent as it is.
                Some(_) if placeholder => {
                    if asker.is_none() && still >= rules.placeholder {
                        return Waited::Ready;
                    }
                }
                Some(_) => return Waited::Ready,
                // Written under a name of the program's own (a page saved as `name.html`): sent
                // under it, once all of it has been still a good while.
                None if still >= rules.settled * 5 => return Waited::Ready,
                None => {}
            }
        }
        if now.is_empty() && last_seen.elapsed() >= rules.give_up {
            return Waited::Nothing;
        }
        // Gone with nothing written, only a part (a download it would take up again into a
        // folder whose sender is gone, if ever) or its empty file: it writes nothing more.
        if asker.is_some_and(|pid| !running(pid)) && (now.is_empty() || busy || placeholder) {
            return Waited::Nothing;
        }
        std::thread::sleep(rules.every);
    }
}

/// `path` in the remote, or where something is there, the first of `name 2.html`, `name 3.html`...
/// where nothing is, as SpatiShelf calls a copy.
fn not_taken(remotes: &dyn Remotes, remote: &str, path: String) -> Result<String, String> {
    let (folder, name) = path.rsplit_once('/').map_or(("", path.as_str()), |(folder, name)| (folder, name));
    let (stem, ending) = name.rfind('.').filter(|&at| at > 0).map_or((name, ""), |at| name.split_at(at));
    for n in 1..1000 {
        let called = if n == 1 { name.to_string() } else { format!("{stem} {n}{ending}") };
        let called = if folder.is_empty() { called } else { format!("{folder}/{called}") };
        if remotes.look(remote, &called)?.is_none() {
            return Ok(called);
        }
    }
    Err(format!("{name} is there already, and so are its copies"))
}

/// Everything in the folder moved to the remote: the file of its name to `to`, anything else the
/// program wrote with it (a page's `_files`) beside it there, under its own name. `keep`: copied,
/// and kept here.
fn put_all(remotes: &dyn Remotes, folder: &Path, name: &str, to: &Place, keep: bool) -> Result<(), String> {
    let Place::Remote(remote, path) = to else { return Err(format!("{} is not a remote's", to.shown())) };
    let beside = to.parent().unwrap_or_else(|| to.clone());
    let entries = std::fs::read_dir(folder).map_err(|e| e.to_string())?;
    for entry in entries.flatten() {
        let own = entry.file_name();
        if own == own::PLACE_FILE || own == own::SENDER_FILE {
            continue;
        }
        let own = own.to_string_lossy().into_owned();
        let target = if own == name {
            path.clone()
        } else {
            match beside.join(&own) {
                Place::Remote(_, path) => path,
                Place::Local(_) => unreachable!(),
            }
        };
        // A page's swap file, if a write has begun meanwhile: not a thing of the page's own.
        if keep && temporary(Path::new(&own)) {
            continue;
        }
        let is_folder = entry.path().symlink_metadata().is_ok_and(|m| m.is_dir());
        // A file under a name of the program's own: whether one is there by it nobody was asked, so
        // it is put beside that one. (A page's `_files` go into the folder of their name: the page
        // names them by it.)
        let target = if own == name || keep || is_folder { target } else { not_taken(remotes, remote, target)? };
        remotes.put(&entry.path(), is_folder, remote, &target, keep)?;
    }
    Ok(())
}

/// What the program wrote, moved to the remote (`keep`: copied, and kept here): tried again
/// after each of `pauses`, as long as it fails.
pub fn send(remotes: &dyn Remotes, folder: &Path, name: &str, to: &Place, pauses: &[Duration], keep: bool) -> Result<(), String> {
    let mut tries = std::iter::once(Duration::ZERO).chain(pauses.iter().copied()).enumerate().peekable();
    loop {
        let Some((n, pause)) = tries.next() else { unreachable!() };
        std::thread::sleep(pause);
        match put_all(remotes, folder, name, to, keep) {
            Ok(()) => return Ok(()),
            Err(e) if tries.peek().is_none() => return Err(e),
            Err(e) => log::warn!("try {}: {} not sent to {}: {e}", n + 1, name, to.shown()),
        }
    }
}

/// Said on the room's card (`App::notify`), where the buddy hears it: the sender has no window.
/// Nothing, where there is no room to say it in.
fn tell(summary: &str, body: &str) {
    match spatiand_app::App::connect("id.prasetya.spatiand.choose") {
        Ok(mut app) => {
            if let Err(e) = app.notify("Files", summary, body) {
                log::warn!("could not say so in the room: {e}");
            }
        }
        Err(e) => log::warn!("no room to say so in: {e}"),
    }
}

/// How long a record of where a file went is kept: as long as a browser's downloads list is
/// likely to be looked through for it.
const SENT_KEPT: std::time::Duration = std::time::Duration::from_secs(90 * 24 * 3600);

/// Where a file sent from the outbox went, for SpatiMesh's downloads list and bubble (its patch
/// "a download saved into a remote says where it is"): the browser wrote the file into the outbox
/// folder and finds it gone once it is sent, so it would say "Deleted"; this record, by the outbox
/// folder's name (`sent/<folder>.json`: `in`, the remote's folder, `to`, the file there), lets it
/// say "Saved in Drive:Documents" instead. Records older than [`SENT_KEPT`] go as one is made.
fn remember_sent(base: &Path, folder: &Path, to: &Place) {
    let (Some(id), Place::Remote(remote, path)) = (folder.file_name(), to) else { return };
    let sent = base.join("sent");
    if std::fs::create_dir_all(&sent).is_err() {
        return;
    }
    for entry in std::fs::read_dir(&sent).into_iter().flatten().flatten() {
        let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age > SENT_KEPT));
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let within = path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
    let record = serde_json::json!({ "in": format!("{remote}:{within}"), "to": to.shown() });
    // Written whole, then renamed into place: the browser may be reading for it at any moment.
    let at = sent.join(format!("{}.json", id.to_string_lossy()));
    let part = sent.join(format!(".{}.part", id.to_string_lossy()));
    if std::fs::write(&part, record.to_string()).is_ok() && std::fs::rename(&part, &at).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

/// How a page's file kept in step with the remote is looked at, and for how long.
#[derive(Debug, Clone)]
pub struct Step {
    /// How often the file is looked at.
    pub every: Duration,
    /// How long nothing in it has to have changed before it is sent again.
    pub settled: Duration,
    /// How long after its last change it is kept in step, the program running or not.
    pub kept: Duration,
}

impl Default for Step {
    fn default() -> Step {
        Step { every: Duration::from_secs(1), settled: Duration::from_secs(2), kept: Duration::from_secs(24 * 3600) }
    }
}

/// A file as it is at a look: its length, when it last changed, and which file it is -- a page's
/// write renames a new one into its place.
fn stamp(file: &Path) -> Option<(u64, Option<std::time::SystemTime>, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.len(), meta.modified().ok(), meta.ino()))
}

/// Whether the process `pid` is running.
fn running(pid: i32) -> bool {
    pid > 0 && (unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

/// What came of keeping a page's file in step.
#[derive(Debug, PartialEq)]
pub enum Kept {
    /// Every write of it sent: the folder may go.
    Sent,
    /// Its last write could not be sent, for this reason: it stays where it is.
    Unsent(String),
}

/// A page's file, sent once, kept in step with the remote ([`Seen::page_write`]): each later
/// write of it, once no swap file is beside it and nothing has changed for `step.settled`, copied
/// there again (tried again as [`send`] tries, after each of `pauses`) and told to `said`. For as
/// long as the program that asked (`asker`) runs -- its last write sent before this ends, a swap
/// file it left unfinished let be -- and at most `step.kept` after the last write; with no program
/// known, that long. Ends too when the file is gone (taken away, or tidied with its folder).
pub fn keep_in_step(
    remotes: &dyn Remotes,
    folder: &Path,
    name: &str,
    to: &Place,
    asker: Option<i32>,
    step: &Step,
    pauses: &[Duration],
    said: &mut dyn FnMut(Result<(), &str>),
) -> Kept {
    let file = folder.join(name);
    let swap = folder.join(format!("{name}.crswap"));
    let mut sent = stamp(&file);
    let mut last = sent;
    let mut still_since = Instant::now();
    let mut changed_at = Instant::now();
    let mut failed: Option<String> = None;
    loop {
        let Some(now) = stamp(&file) else {
            return failed.map_or(Kept::Sent, Kept::Unsent);
        };
        if Some(now) != last {
            last = Some(now);
            still_since = Instant::now();
            changed_at = Instant::now();
        }
        let gone = asker.is_some_and(|pid| !running(pid));
        let busy = swap.exists() && !gone;
        if Some(now) != sent && !busy && still_since.elapsed() >= step.settled {
            sent = Some(now);
            match send(remotes, folder, name, to, pauses, true) {
                Ok(()) => {
                    failed = None;
                    said(Ok(()));
                }
                Err(e) => {
                    said(Err(&e));
                    failed = Some(e);
                }
            }
            continue;
        }
        if Some(now) == sent && (gone || changed_at.elapsed() >= step.kept) {
            return failed.map_or(Kept::Sent, Kept::Unsent);
        }
        std::thread::sleep(step.every);
    }
}

/// `--send <file> <remote:path> [<asker>]`: what the sender does, all of it. Its exit code.
/// `asker`: the process of the program that asked the chooser, which a page's file is kept in
/// step for.
pub fn run(file: &Path, to: &str, asker: Option<i32>) -> i32 {
    let base = own::base();
    log_to(&base.join("send.log"));
    let Some(to) = Place::parse(to).filter(Place::is_remote) else {
        log::error!("--send: {to} is not a remote's place");
        return 2;
    };
    let (Some(folder), Some(name)) = (file.parent(), file.file_name().map(|n| n.to_string_lossy().into_owned())) else {
        log::error!("--send: {} is not a file's path", file.display());
        return 2;
    };
    let _ = std::fs::write(folder.join(own::SENDER_FILE), std::process::id().to_string());
    let seen = Seen::watch(folder);
    log::info!("waiting for {} to be written, to send it to {}", file.display(), to.shown());
    if wait_seeing(folder, &name, &Rules::default(), &seen, asker) == Waited::Nothing {
        log::info!("nothing was written to {}: the save was cancelled, or the program that asked has ended", file.display());
        let _ = std::fs::remove_dir_all(folder);
        return 0;
    }
    let page = seen.page_write(&name);
    let service = crate::remote::Service::default();
    match send(&service, folder, &name, &to, &PAUSES, page) {
        Ok(()) => {
            log::info!("sent {name} to {}", to.shown());
            remember_sent(&base, folder, &to);
            tell(&format!("Saved {name}"), &format!("in {}", to.shown()));
            if page {
                log::info!(
                    "{name} was written by a page, which writes it again where it was chosen: kept in step with {} {}",
                    to.shown(),
                    asker.map_or("for a day".to_string(), |pid| format!("while the program that asked ({pid}) runs"))
                );
                let kept = keep_in_step(&service, folder, &name, &to, asker, &Step::default(), &PAUSES, &mut |result| match result {
                    Ok(()) => {
                        log::info!("sent {name} to {} again", to.shown());
                        tell(&format!("Saved {name}"), &format!("in {}", to.shown()));
                    }
                    Err(e) => {
                        log::error!("{name} could not be sent to {} again: {e}", to.shown());
                        tell(&format!("{name} could not be saved in {}", to.shown()), &format!("{e}. It is kept in {}.", folder.display()));
                    }
                });
                if let Kept::Unsent(e) = kept {
                    log::error!("{name} as last written could not be sent to {}: {e}. It is kept in {} for a week.", to.shown(), folder.display());
                    let _ = std::fs::remove_file(folder.join(own::SENDER_FILE));
                    return 1;
                }
                log::info!("{name} no longer kept in step with {}", to.shown());
            }
            let _ = std::fs::remove_dir_all(folder);
            0
        }
        Err(e) => {
            log::error!("{name} could not be sent to {}: {e}. It is kept in {} for a week.", to.shown(), folder.display());
            let _ = std::fs::remove_file(folder.join(own::SENDER_FILE));
            tell(&format!("{name} could not be saved in {}", to.shown()), &format!("{e}. It is kept in {} for a week.", folder.display()));
            1
        }
    }
}

/// The sender's log: a file of its own, beside the outbox, its standard streams being closed.
/// Begun again when it has grown past a megabyte.
fn log_to(path: &Path) {
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(Path::new("/")));
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::remove_file(path);
    }
    let mut builder = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    if let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        builder.target(env_logger::Target::Pipe(Box::new(file)));
    }
    builder.init();
}

/// A sender for `file`, started on its own: in a process group of its own, with nothing of the
/// chooser's open in it -- no standard stream above all, for the program that asked reads the
/// chooser's output to its end, which a sender holding it would put off until it was done.
pub fn start(file: &Path, to: &Place) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|e| format!("this program is not to be found: {e}"))?;
    let mut command = Command::new(program);
    // The program that asked the chooser: the chooser's own parent.
    // SAFETY: getppid cannot fail.
    let asker = unsafe { libc::getppid() };
    command.arg("--send").arg(file).arg(to.shown()).arg(asker.to_string());
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    use std::os::unix::process::CommandExt;
    command.process_group(0);
    // Measured here: only what may be done between fork and exec is done there.
    let top = (unsafe { libc::sysconf(libc::_SC_OPEN_MAX) } as i32).clamp(64, 65536);
    unsafe {
        command.pre_exec(move || {
            for fd in 3..top {
                libc::close(fd);
            }
            Ok(())
        });
    }
    let child = command.spawn().map_err(|e| e.to_string())?;
    log::info!("sending {} to {} (the sender is {})", file.display(), to.shown(), child.id());
    let _ = std::io::stderr().flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::stand_in::Folder;

    #[test]
    fn a_sent_file_leaves_a_record_of_where_it_went_by_its_outbox_folder() {
        let base = scratch("record");
        let folder = base.join("outbox").join("1a2b3c-4d-0");
        std::fs::create_dir_all(&folder).unwrap();
        remember_sent(&base, &folder, &Place::remote("Drive", "Documents/Reports/report.pdf"));
        let record: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(base.join("sent/1a2b3c-4d-0.json")).unwrap()).unwrap();
        assert_eq!(record["in"], "Drive:Documents/Reports");
        assert_eq!(record["to"], "Drive:Documents/Reports/report.pdf");
        // At the remote's top: its name and nothing after the colon; no part file left beside it.
        let top = base.join("outbox").join("top-0");
        remember_sent(&base, &top, &Place::remote("NAS", "report.pdf"));
        let record: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(base.join("sent/top-0.json")).unwrap()).unwrap();
        assert_eq!(record["in"], "NAS:");
        let names: Vec<String> = std::fs::read_dir(base.join("sent")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| n.ends_with(".json")), "{names:?}");
        // A place of this machine is no remote's: nothing recorded.
        remember_sent(&base, &base.join("outbox").join("here-0"), &Place::Local("/tmp/x.pdf".into()));
        assert!(!base.join("sent/here-0.json").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spatiand-choose-send-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("remote/Docs")).unwrap();
        dir
    }

    fn quick() -> Rules {
        Rules { every: Duration::from_millis(20), settled: Duration::from_millis(200), placeholder: Duration::from_millis(1200), give_up: Duration::from_millis(800) }
    }

    /// The program's writing, as a thread: each step, then a pause.
    fn browser(steps: Vec<(Duration, Box<dyn FnOnce() + Send>)>) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            for (pause, step) in steps {
                std::thread::sleep(pause);
                step();
            }
        })
    }

    #[test]
    fn a_download_is_waited_for_until_it_is_renamed_whole() {
        let dir = scratch("download");
        let outbox = own::folder(&dir.join("outbox"), &Place::remote("Fake", "Docs")).unwrap();
        let (part, whole) = (outbox.join("report.pdf.crdownload"), outbox.join("report.pdf"));
        let (p, w) = (part.clone(), whole.clone());
        let started = Instant::now();
        let writing = browser(vec![
            (Duration::from_millis(100), Box::new({ let p = p.clone(); move || std::fs::write(&p, b"half").unwrap() })),
            // Longer than it takes to settle: the temporary one is waited on, however long.
            (Duration::from_millis(700), Box::new({ let p = p.clone(); move || std::fs::write(&p, b"half and the rest").unwrap() })),
            (Duration::from_millis(300), Box::new(move || std::fs::rename(&p, &w).unwrap())),
        ]);
        assert_eq!(wait(&outbox, "report.pdf", &quick()), Waited::Ready);
        assert!(started.elapsed() >= Duration::from_millis(1300), "not before the rename and its settling");
        writing.join().unwrap();
        assert!(!part.exists() && whole.exists());
        // And moved there, the folder's own file left behind for the folder to go with it.
        let remote = Folder::new("Fake", &dir.join("remote"));
        send(&remote, &outbox, "report.pdf", &Place::remote("Fake", "Docs/report.pdf"), &[], false).unwrap();
        assert_eq!(std::fs::read(dir.join("remote/Docs/report.pdf")).unwrap(), b"half and the rest");
        assert!(!whole.exists() && outbox.join(own::PLACE_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_s_write_waits_for_its_swap_file() {
        let dir = scratch("swap");
        let outbox = own::folder(&dir.join("outbox"), &Place::remote("Fake", "Docs")).unwrap();
        let (swap, file) = (outbox.join("notes.txt.crswap"), outbox.join("notes.txt"));
        // The File System Access API makes the file empty as it is chosen, and the page writes it
        // through its swap file, renamed over it when it is closed.
        std::fs::write(&file, b"").unwrap();
        let started = Instant::now();
        let writing = browser(vec![
            (Duration::from_millis(400), Box::new({ let s = swap.clone(); move || std::fs::write(&s, b"what the page wrote").unwrap() })),
            (Duration::from_millis(400), Box::new({ let (s, f) = (swap.clone(), file.clone()); move || std::fs::rename(&s, &f).unwrap() })),
        ]);
        assert_eq!(wait(&outbox, "notes.txt", &quick()), Waited::Ready);
        assert!(started.elapsed() >= Duration::from_millis(1000), "the empty file was not taken for it");
        writing.join().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"what the page wrote");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_file_is_sent_only_once_it_has_stayed_empty() {
        let dir = scratch("empty");
        let outbox = own::folder(&dir.join("outbox"), &Place::remote("Fake", "Docs")).unwrap();
        std::fs::write(outbox.join("empty.txt"), b"").unwrap();
        let started = Instant::now();
        assert_eq!(wait(&outbox, "empty.txt", &quick()), Waited::Ready);
        assert!(started.elapsed() >= quick().placeholder);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_written_is_given_up_and_a_page_saved_under_its_own_name_is_sent_so() {
        let dir = scratch("nothing");
        let outbox = own::folder(&dir.join("outbox"), &Place::remote("Fake", "Docs")).unwrap();
        assert_eq!(wait(&outbox, "never.pdf", &quick()), Waited::Nothing);
        // Saved as a page, with its things: under the name the program gave it, beside the rest.
        std::fs::write(outbox.join("page.html"), b"<html>").unwrap();
        std::fs::create_dir_all(outbox.join("page_files")).unwrap();
        std::fs::write(outbox.join("page_files/a.png"), b"png").unwrap();
        assert_eq!(wait(&outbox, "page", &quick()), Waited::Ready);
        let remote = Folder::new("Fake", &dir.join("remote"));
        send(&remote, &outbox, "page", &Place::remote("Fake", "Docs/page"), &[], false).unwrap();
        assert_eq!(std::fs::read(dir.join("remote/Docs/page.html")).unwrap(), b"<html>");
        assert_eq!(std::fs::read(dir.join("remote/Docs/page_files/a.png")).unwrap(), b"png");
        // The buddy was asked of the name chosen, "page", and not of the program's own: one that is
        // there by it is not written over.
        std::fs::write(outbox.join("page.html"), b"<html>another").unwrap();
        send(&remote, &outbox, "page", &Place::remote("Fake", "Docs/page"), &[], false).unwrap();
        assert_eq!(std::fs::read(dir.join("remote/Docs/page.html")).unwrap(), b"<html>");
        assert_eq!(std::fs::read(dir.join("remote/Docs/page 2.html")).unwrap(), b"<html>another");
        // By the name chosen, it is: they were asked, and said Replace.
        for text in [&b"one"[..], b"two"] {
            std::fs::write(outbox.join("page"), text).unwrap();
            send(&remote, &outbox, "page", &Place::remote("Fake", "Docs/page"), &[], false).unwrap();
            assert_eq!(std::fs::read(dir.join("remote/Docs/page")).unwrap(), text);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_send_refused_is_tried_again_and_one_never_taken_is_left_where_it_is() {
        let dir = scratch("again");
        let outbox = own::folder(&dir.join("outbox"), &Place::remote("Fake", "Docs")).unwrap();
        std::fs::write(outbox.join("a.txt"), b"a").unwrap();
        let remote = Folder::new("Fake", &dir.join("remote"));
        remote.refusals.store(2, std::sync::atomic::Ordering::SeqCst);
        let pauses = [Duration::from_millis(10); 3];
        send(&remote, &outbox, "a.txt", &Place::remote("Fake", "Docs/a.txt"), &pauses, false).unwrap();
        assert_eq!(std::fs::read(dir.join("remote/Docs/a.txt")).unwrap(), b"a");
        std::fs::write(outbox.join("b.txt"), b"b").unwrap();
        remote.refusals.store(10, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(send(&remote, &outbox, "b.txt", &Place::remote("Fake", "Docs/b.txt"), &pauses, false), Err("connection refused".into()));
        assert!(outbox.join("b.txt").exists(), "kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_s_write_is_told_from_a_download_by_what_it_was_written_through() {
        let dir = scratch("seen");
        let outbox = own::folder(&dir.join("outbox"), &Place::remote("Fake", "Docs")).unwrap();
        let seen = Seen::watch(&outbox);
        // A page's: the file made empty as it is chosen, written through its swap file in a moment
        // -- between two looks, which only the folder's events see.
        std::fs::write(outbox.join("notes.txt"), b"").unwrap();
        std::fs::write(outbox.join("notes.txt.crswap"), b"what the page wrote").unwrap();
        std::fs::rename(outbox.join("notes.txt.crswap"), outbox.join("notes.txt")).unwrap();
        assert_eq!(wait_seeing(&outbox, "notes.txt", &quick(), &seen, None), Waited::Ready);
        assert!(seen.page_write("notes.txt"), "its swap file was seen");
        // A download: through its .crdownload.
        let other = own::folder(&dir.join("outbox"), &Place::remote("Fake", "Docs")).unwrap();
        let seen = Seen::watch(&other);
        std::fs::write(other.join("film.mkv.crdownload"), b"film").unwrap();
        std::fs::rename(other.join("film.mkv.crdownload"), other.join("film.mkv")).unwrap();
        assert_eq!(wait_seeing(&other, "film.mkv", &quick(), &seen, None), Waited::Ready);
        assert!(!seen.page_write("film.mkv"));
        // Nothing watched: only what the looks saw, which here was no swap file.
        let looked = Seen::default();
        assert_eq!(wait_seeing(&outbox, "notes.txt", &quick(), &looked, None), Waited::Ready);
        assert!(!looked.page_write("notes.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_waited_for_once_the_program_that_asked_has_ended() {
        let dir = scratch("asker");
        let outbox = own::folder(&dir.join("outbox"), &Place::remote("Fake", "Docs")).unwrap();
        // Give up is an hour here: only the program's end stops the waiting.
        let rules = Rules { give_up: Duration::from_secs(3600), ..quick() };
        let mut program = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let pid = program.id() as i32;
        let ending = browser(vec![(Duration::from_millis(300), Box::new(move || { program.kill().unwrap(); program.wait().unwrap(); }))]);
        let started = Instant::now();
        assert_eq!(wait_seeing(&outbox, "never.pdf", &rules, &Seen::default(), Some(pid)), Waited::Nothing);
        assert!(started.elapsed() < Duration::from_secs(5));
        ending.join().unwrap();
        // A part left by a program that has ended: nothing more comes.
        std::fs::write(outbox.join("film.mkv.crdownload"), b"part").unwrap();
        assert_eq!(wait_seeing(&outbox, "film.mkv", &rules, &Seen::default(), Some(pid)), Waited::Nothing);
        // The API's empty file, never written through: not sent over the remote's.
        std::fs::remove_file(outbox.join("film.mkv.crdownload")).unwrap();
        std::fs::write(outbox.join("notes.txt"), b"").unwrap();
        assert_eq!(wait_seeing(&outbox, "notes.txt", &rules, &Seen::default(), Some(pid)), Waited::Nothing);
        // What it wrote whole before it ended is sent all the same.
        std::fs::write(outbox.join("notes.txt"), b"whole").unwrap();
        assert_eq!(wait_seeing(&outbox, "notes.txt", &rules, &Seen::default(), Some(pid)), Waited::Ready);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_api_s_empty_file_is_waited_on_while_the_program_runs_and_written_through_sent() {
        let dir = scratch("placeholder");
        let outbox = own::folder(&dir.join("outbox"), &Place::remote("Fake", "Docs")).unwrap();
        let file = outbox.join("notes.txt");
        std::fs::write(&file, b"").unwrap();
        let mut program = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let pid = program.id() as i32;
        let seen = Seen::watch(&outbox);
        // Written through its swap file well after half a minute's worth here (placeholder 1.2 s).
        let writing = browser(vec![(Duration::from_millis(2000), Box::new({
            let f = file.clone();
            let s = outbox.join("notes.txt.crswap");
            move || { std::fs::write(&s, b"").unwrap(); std::fs::rename(&s, &f).unwrap(); }
        }))]);
        let started = Instant::now();
        assert_eq!(wait_seeing(&outbox, "notes.txt", &quick(), &seen, Some(pid)), Waited::Ready);
        assert!(started.elapsed() >= Duration::from_millis(2000), "not taken for written before it was");
        writing.join().unwrap();
        assert!(seen.page_write("notes.txt"), "an empty file written through its swap file is a write");
        program.kill().unwrap();
        program.wait().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_s_file_is_kept_in_step_with_the_remote_while_its_program_runs() {
        let dir = scratch("step");
        let outbox = own::folder(&dir.join("outbox"), &Place::remote("Fake", "Docs")).unwrap();
        let (file, swap) = (outbox.join("report.pdf"), outbox.join("report.pdf.crswap"));
        let remote = Folder::new("Fake", &dir.join("remote"));
        let to = Place::remote("Fake", "Docs/report.pdf");
        let on_remote = dir.join("remote/Docs/report.pdf");
        std::fs::write(&file, b"saved as").unwrap();
        // The first send of a page's file copies it: it stays here, where the page writes again.
        send(&remote, &outbox, "report.pdf", &to, &[], true).unwrap();
        assert_eq!(std::fs::read(&on_remote).unwrap(), b"saved as");
        assert!(file.exists(), "kept here");
        // The program that asked, standing in: a process of the test's own, ended at the last step.
        let mut program = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let pid = program.id() as i32;
        let step = Step { every: Duration::from_millis(20), settled: Duration::from_millis(200), kept: Duration::from_secs(60) };
        let writes = browser(vec![
            // A later Save: through its swap file, renamed over it when whole.
            (Duration::from_millis(300), Box::new({ let s = swap.clone(); move || std::fs::write(&s, b"saved again, half").unwrap() })),
            (Duration::from_millis(400), Box::new({ let s = swap.clone(); move || std::fs::write(&s, b"saved again").unwrap() })),
            (Duration::from_millis(100), Box::new({ let (s, f) = (swap.clone(), file.clone()); move || std::fs::rename(&s, &f).unwrap() })),
            // And once more, just before the program ends: sent all the same.
            (Duration::from_millis(900), Box::new({ let (s, f) = (swap.clone(), file.clone()); move || { std::fs::write(&s, b"saved a third time").unwrap(); std::fs::rename(&s, &f).unwrap() } })),
            (Duration::from_millis(50), Box::new(move || { program.kill().unwrap(); program.wait().unwrap(); })),
        ]);
        let mut told = Vec::new();
        let started = Instant::now();
        let kept = keep_in_step(&remote, &outbox, "report.pdf", &to, Some(pid), &step, &[], &mut |r| told.push(r.map_err(str::to_string)));
        writes.join().unwrap();
        assert_eq!(kept, Kept::Sent);
        assert_eq!(std::fs::read(&on_remote).unwrap(), b"saved a third time", "the last write, sent before it ended");
        assert_eq!(told, vec![Ok(()), Ok(())], "each write once, never a half one");
        assert!(started.elapsed() < Duration::from_secs(10), "ended with the program");
        let asked = remote.asked.lock().unwrap().clone();
        assert_eq!(asked, vec!["copy Docs/report.pdf".to_string(); 3], "copied each time, never moved away");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_s_file_kept_in_step_ends_a_while_after_its_last_write_and_keeps_what_was_not_sent() {
        let dir = scratch("idle");
        let outbox = own::folder(&dir.join("outbox"), &Place::remote("Fake", "Docs")).unwrap();
        let file = outbox.join("notes.txt");
        let remote = Folder::new("Fake", &dir.join("remote"));
        let to = Place::remote("Fake", "Docs/notes.txt");
        std::fs::write(&file, b"one").unwrap();
        send(&remote, &outbox, "notes.txt", &to, &[], true).unwrap();
        // No program known: kept only as long as `kept` after the last write.
        let step = Step { every: Duration::from_millis(20), settled: Duration::from_millis(100), kept: Duration::from_millis(400) };
        let started = Instant::now();
        assert_eq!(keep_in_step(&remote, &outbox, "notes.txt", &to, None, &step, &[], &mut |_| {}), Kept::Sent);
        assert!(started.elapsed() >= Duration::from_millis(400) && started.elapsed() < Duration::from_secs(5));
        // A write the remote will not take: said, and the reason kept, so the folder stays.
        remote.refusals.store(10, std::sync::atomic::Ordering::SeqCst);
        let writes = browser(vec![(Duration::from_millis(50), Box::new({ let f = file.clone(); move || std::fs::write(&f, b"two").unwrap() }))]);
        let mut told = Vec::new();
        let kept = keep_in_step(&remote, &outbox, "notes.txt", &to, None, &step, &[], &mut |r| told.push(r.map_err(str::to_string)));
        writes.join().unwrap();
        assert_eq!(kept, Kept::Unsent("connection refused".into()));
        assert_eq!(told, vec![Err("connection refused".to_string())]);
        assert_eq!(std::fs::read(dir.join("remote/Docs/notes.txt")).unwrap(), b"one");
        assert_eq!(std::fs::read(&file).unwrap(), b"two", "kept here");
        // The file taken away: ends at once.
        remote.refusals.store(0, std::sync::atomic::Ordering::SeqCst);
        std::fs::remove_file(&file).unwrap();
        let started = Instant::now();
        assert_eq!(keep_in_step(&remote, &outbox, "notes.txt", &to, None, &step, &[], &mut |_| {}), Kept::Sent);
        assert!(started.elapsed() < Duration::from_millis(300));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
