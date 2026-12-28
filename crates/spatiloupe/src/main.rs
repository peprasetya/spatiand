//! SpatiLoupe: Spatiand's viewer.
//!
//! Like Preview on a Mac (docs/spatiand-apps.md): pictures of every common kind, stereo
//! photographs shown to each eye, PDFs, and 3D objects drawn with their materials, in true
//! stereo in the room and flat on a flat screen. A folder's things are tiles to choose from;
//! one is looked at full window, and the folder's others are along its foot. A PDF is shown by
//! SpatiMesh's own viewer -- Chromium's, with its tools -- in a place in SpatiLoupe's window: the
//! room's web view (`spatiand_xr_embed_v1`), kept here ([`Loupe::keep_place`]).
//!
//! ```text
//! spatiloupe                 the pictures folder
//! spatiloupe <folder>        that folder
//! spatiloupe <file>          that file, with its folder behind it
//! ```

mod depth;
mod folder;
mod gainmap;
mod ink;
mod markup;
mod model;
mod picture;
mod place;
mod save;
mod sendback;
mod stereo;
mod swipe;
mod tools;
mod view;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use spatiand_app::ui::{look, theme, Input, Painter, Rect};
use spatiand_app::{App, EmbedId, EyeLayout, Event, Mode, WindowId};

use folder::{Arrived, Chose, Folder, Kind};
use model::Eye;
use view::{Seen, View, Want};

pub const WINDOW: (u32, u32) = (1440, 900);

enum Done {
    Listed { ticket: u64, result: Result<Vec<folder::Entry>, String> },
    /// A tile's picture made, or `None`: its file would not be read as one.
    Tile { path: PathBuf, tile: Option<Arrived> },
    Picture { ticket: u64, result: Result<picture::Picture, String> },
    Model { ticket: u64, result: Result<model::Scene, String> },
    /// A motion read, and the figure playing it; or a model that moves by itself.
    Motion { ticket: u64, result: Result<model::moving::Loaded, String> },
    /// Another figure read, to play the motion shown.
    Worn { ticket: u64, result: Result<model::moving::Loaded, String> },
    /// A picture marked up, written: where, or why not.
    Saved { ticket: u64, result: Result<PathBuf, String> },
    /// A remote's PDF coming onto this machine, for SpatiMesh to show: how far.
    Fetching { ticket: u64, done: u64, total: u64 },
    /// It has come -- where its copy is -- or why not; `None`, stopped, the buddy having moved on.
    Fetched { ticket: u64, result: Result<Option<place::Fetched>, String> },
    /// A remote's copy, saved by SpatiMesh's viewer, sent back to the remote (`sendback`): what
    /// came of it -- over the remote's file, beside it, or not yet, having changed again.
    Sent { due: sendback::Due, result: Result<sendback::Sent, String> },
}

/// The place in the window that SpatiMesh's viewer of the PDF looked at is in
/// (`spatiand_xr_embed_v1`): for which view and which try, the rectangle it was last given,
/// whether SpatiMesh's window has come into it, and when SpatiMesh was asked for it.
struct Place {
    embed: EmbedId,
    ticket: u64,
    tries: u32,
    rect: (i32, i32, i32, i32),
    attached: bool,
    asked: Instant,
}

/// How long SpatiMesh's window may take to come into its place before SpatiLoupe stops waiting
/// and says so, with Open again: a SpatiMesh that did not start. A SpatiMesh too old for places,
/// which opens the PDF in a window of its own, the room says at once (`Event::EmbedRefused`).
const NOT_COME: Duration = Duration::from_secs(60);

/// The folder on show is listed again at most once in this long: one being copied into says so
/// with every file.
const RELIST_EVERY: Duration = Duration::from_secs(1);

/// A picture read before it is looked at: the one the carousel is heading for.
struct Ahead {
    /// Its place in the folder.
    index: usize,
    ticket: u64,
    /// Once it has been read.
    result: Option<Result<picture::Picture, String>>,
}

/// Something for a worker to do, and what to answer if it panics: a picture or an object that
/// would not open says so, rather than its view waiting for ever.
struct Job {
    run: Box<dyn FnOnce() -> Option<Done> + Send>,
    failed: Option<Box<dyn FnOnce(String) -> Done + Send>>,
}

impl Job {
    fn new(run: impl FnOnce() -> Option<Done> + Send + 'static) -> Job {
        Job { run: Box::new(run), failed: None }
    }

    fn or(mut self, failed: impl FnOnce(String) -> Done + Send + 'static) -> Job {
        self.failed = Some(Box::new(failed));
        self
    }
}

/// What a panic said, in words.
fn panic_words(panic: &(dyn std::any::Any + Send)) -> String {
    let said = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned());
    format!("SpatiLoupe failed reading it ({})", said.unwrap_or_else(|| "a panic".into()))
}

/// What wakes the window's loop: the SDK's waker ([`App::waker`]), or nothing in a test.
type Wake = Arc<dyn Fn() + Send + Sync>;

/// A channel's sending end that wakes the window's loop as it sends. The loop sleeps in
/// `App::wait` until something happens -- the room, a worker's answer, a folder's change -- or the
/// next thing is due, rather than looking at its channels every 120 ms (the owner, 2026-12-08:
/// checks on events, nothing on a timer).
struct Tell<T> {
    tx: Sender<T>,
    wake: Wake,
}

impl<T> Clone for Tell<T> {
    fn clone(&self) -> Tell<T> {
        Tell { tx: self.tx.clone(), wake: self.wake.clone() }
    }
}

impl<T> Tell<T> {
    fn send(&self, said: T) -> Result<(), std::sync::mpsc::SendError<T>> {
        let sent = self.tx.send(said);
        (self.wake)();
        sent
    }
}

/// A channel whose sending end wakes the loop.
fn told<T>(wake: &Wake) -> (Tell<T>, Receiver<T>) {
    let (tx, rx) = channel();
    (Tell { tx, wake: wake.clone() }, rx)
}

/// A thread doing jobs one after another. A job that panics -- a decoder's bug on a strange file
/// -- is answered with what its job says, and the thread goes on to the next: one bad file does
/// not leave every later one unread, without a word.
fn worker(name: &str, done: Tell<Done>) -> Sender<Job> {
    let (jobs, queue) = channel::<Job>();
    let _ = std::thread::Builder::new().name(name.into()).spawn(move || {
        for Job { run, failed } in queue {
            let answer = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
                Ok(answer) => answer,
                Err(panic) => {
                    let words = panic_words(&*panic);
                    log::error!("{words}");
                    failed.map(|failed| failed(words))
                }
            };
            if let Some(answer) = answer {
                if done.send(answer).is_err() {
                    return;
                }
            }
        }
    });
    jobs
}

/// A tile's picture: a picture made small. (A PDF's tile is a document, an object's a cube.)
fn tile_picture(entry: folder::Entry) -> Option<Arrived> {
    match entry.kind {
        Kind::Picture => {
            let picture = picture::read_still(&entry.path, 360).ok()?;
            let word = picture.eyes.is_stereo().then(|| "3D".to_string());
            // What one eye of the whole picture sees, from its own size rather than the tile's
            // rounded one: the tile stands in for the picture as the carousel brings it in.
            let (w, h) = picture.original;
            let seen = Seen { aspect: view::eye_aspect(w as f32, h as f32, picture.eyes), height: view::eye_height(w as f32, h as f32, picture.eyes), stereo: picture.eyes.is_stereo() };
            // A stereo pair's tile is one eye's view, not two pictures squeezed side by side.
            let (left, _) = picture.eyes.halves();
            let (x0, y0) = ((left[0] * picture.width as f32) as u32, (left[1] * picture.height as f32) as u32);
            let (x1, y1) = ((left[2] * picture.width as f32) as u32, (left[3] * picture.height as f32) as u32);
            let (w, h) = (x1 - x0, y1 - y0);
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for y in y0..y1 {
                let from = ((y * picture.width + x0) * 4) as usize;
                rgba.extend_from_slice(&picture.rgba[from..from + (w * 4) as usize]);
            }
            Some(Arrived { entry, width: w, height: h, rgba, word, seen: Some(seen) })
        }
        _ => None,
    }
}

struct Loupe {
    /// The file being opened now: a job for one opened before it is not started at all.
    current: Arc<AtomicU64>,
    /// The picture being read ahead, as `current` is for the one being opened.
    ahead_ticket: Arc<AtomicU64>,
    ahead: Option<Ahead>,
    app: App,
    window: WindowId,
    painter: Option<Painter>,
    calls: Sender<Job>,
    pictures: Sender<Job>,
    /// What threads of their own answer on: a remote's PDF being copied here.
    tell: Tell<Done>,
    done: Receiver<Done>,
    folder: Folder,
    view: Option<View>,
    ticket: u64,
    ready: bool,
    dirty: bool,
    /// Whether the window is drawn as two eyes now, and at what size it was staged.
    two: bool,
    staged: Option<(bool, (u32, u32))>,
    /// Whether the window has been told its ground is clear.
    clear: bool,
    /// The window's size as the buddy last made it: free, not held to a picture's shape.
    size: (u32, u32),
    /// What a file opened at the start is, to open once its folder is listed.
    opening: Option<PathBuf>,
    left: Vec<View>,
    /// Which of the folder's tiles the viewer's strip was last made from (`Folder::generation`).
    strip: Option<u64>,
    /// Word that the folder on show has changed, from its watcher, kept while it is on show.
    changed: (Tell<()>, Receiver<()>),
    watched: Option<notify::RecommendedWatcher>,
    change_due: bool,
    relisted: std::time::Instant,
    /// What was done, to be said by the next file's view: a save, whose file is shown afresh.
    saying: Option<String>,
    /// The place SpatiMesh's viewer of the PDF looked at is in.
    place: Option<Place>,
    /// A place's rectangle changed while nothing else is to be drawn: committed on its own.
    commit_due: bool,
    /// The remote's PDF being copied here: for which view, and which try of it.
    fetching: Option<(u64, u32)>,
    /// The remotes' PDFs copied here, sent back once SpatiMesh's viewer saves them (`sendback`).
    copies: sendback::Copies,
    /// Word that something in a copy's folder changed, from the watcher of those folders: the
    /// copies are looked at when it comes, and not otherwise.
    copy_changed: (Tell<()>, Receiver<()>),
    copy_watch: Option<notify::RecommendedWatcher>,
    /// The copy whose view was told it is shown with changes not yet on its remote: the send's
    /// result, when it comes, says that too, rather than putting it out of sight within the
    /// second with a line of its own.
    unsent_said: Option<PathBuf>,
}

/// Something to say when the folder at `path`, on this machine, changes: what is in it, not what
/// is in the folders in it. `None` for a remote's, or where it cannot be watched.
fn watch(path: &Path, changed: Tell<()>) -> Option<notify::RecommendedWatcher> {
    use notify::Watcher;
    if place::remote(path).is_some() {
        return None;
    }
    // (Its kind alone: an error's words name the folder.)
    let unwatched = |e: notify::Error| log::warn!("the folder on show is not watched: {:?}", e.kind);
    let mut watcher = watcher(changed).map_err(unwatched).ok()?;
    watcher.watch(path, notify::RecursiveMode::NonRecursive).map_err(unwatched).ok()?;
    Some(watcher)
}

/// Something that says on `changed` when what it is set to watch changes: not when it is only read.
/// Only changes are asked of the system: a picture opened and read in the folder -- by this, for
/// its tiles, or by another program -- woke the watcher's thread for each, to be let go.
fn watcher(changed: Tell<()>) -> notify::Result<notify::RecommendedWatcher> {
    use notify::Watcher;
    let config = notify::Config::default().with_event_kinds(notify::EventKindMask::CORE);
    notify::RecommendedWatcher::new(
        move |event: notify::Result<notify::Event>| {
            if event.is_ok_and(|e| !matches!(e.kind, notify::EventKind::Access(_))) {
                let _ = changed.send(());
            }
        },
        config,
    )
}

impl Loupe {
    fn ticket(&mut self) -> u64 {
        self.ticket += 1;
        self.ticket
    }

    fn list(&mut self, path: PathBuf, cursor_on: Option<PathBuf>) {
        let ticket = self.ticket();
        let mut folder = Folder::new(path.clone(), ticket);
        folder.cursor_on = cursor_on;
        self.folder.give_way(&mut folder);
        self.folder = folder;
        self.watched = watch(&path, self.changed.0.clone());
        let title = place::name(&path);
        self.ask_listing(ticket, path);
        self.app.set_title(self.window, &format!("{title} \u{2014} SpatiLoupe"));
        self.dirty = true;
    }

    fn ask_listing(&mut self, ticket: u64, path: PathBuf) {
        self.calls.send(Job::new(move || Some(Done::Listed { ticket, result: folder::list(&path) })).or(move |e| Done::Listed { ticket, result: Err(e) })).ok();
    }

    /// List the folder on show again, keeping what has not changed: coming back to it from a file,
    /// and when it changes. The tiles' pictures on their way are of files, whatever the listing.
    fn relist(&mut self) {
        let ticket = self.ticket();
        self.folder.ticket = ticket;
        self.relisted = std::time::Instant::now();
        self.ask_listing(ticket, self.folder.path.clone());
    }

    /// The folder was listed again while a file is looked at -- it changed under the file, or the
    /// listing was asked before the file was opened and came after: the view is told where its
    /// file is in the new list, and which files are beside it, or its place, its strip and its
    /// next and last would be the old list's. A file no longer listed stays on show, kept among
    /// the folder's as one opened by name is (after the others: the last of them is before it).
    fn relisted_under_view(&mut self) {
        let Some(entry) = self.view.as_ref().map(|v| v.entry.clone()) else { return };
        let index = match self.folder.entries.iter().position(|e| e.path == entry.path) {
            Some(index) => index,
            None => self.folder.add(entry),
        };
        let files = self.folder.entries.iter().enumerate().filter(|(_, e)| e.kind != Kind::Folder).map(|(i, _)| i).collect();
        if let Some(view) = self.view.as_mut() {
            view.relisted(index, files);
        }
        // A picture read ahead was named by its place in the old list.
        self.ahead = None;
        self.ahead_ticket.store(0, Ordering::Relaxed);
    }

    fn open(&mut self, index: usize) {
        let Some(entry) = self.folder.entries.get(index).cloned() else { return };
        // A folder is gone into, not looked at: nothing of what is on show is given up for it.
        if entry.kind == Kind::Folder {
            return;
        }
        // A picture read ahead for this, or being read: that reading, not a second.
        let ahead = self.ahead.take().filter(|a| a.index == index);
        let ticket = match &ahead {
            Some(ahead) => ahead.ticket,
            None => self.ticket(),
        };
        let files: Vec<usize> = self.folder.entries.iter().enumerate().filter(|(_, e)| e.kind != Kind::Folder).map(|(i, _)| i).collect();
        // A throw's glide outlasts the settle that brought this file in: it is let go by here too.
        let glide = self.view.as_ref().and_then(|v| v.hand_on());
        if let Some(old) = self.view.take() {
            self.left.push(old);
        }
        let mut view = View::new(entry.clone(), index, ticket, files);
        // The owner, 2026-11-19: "sometimes the list not go away, even I wait long enough".
        // Each file's view began not knowing that the room says the hands, and took the head's
        // sweep of the pointer for them until the buddy next touched something.
        view.hands_said(self.app.says_hands());
        if let Some(said) = self.saying.take() {
            view.say(said);
        }
        view.set_size(self.size);
        view.handed(glide);
        let path = entry.path.clone();
        // This before the reading ahead is forgotten, so that a reading of this ticket that has
        // not begun is wanted all the while.
        self.current.store(ticket, Ordering::Relaxed);
        self.ahead_ticket.store(0, Ordering::Relaxed);
        let current = self.current.clone();
        let still_wanted = move || current.load(Ordering::Relaxed) == ticket;
        match entry.kind {
            Kind::Picture => match ahead {
                Some(Ahead { result: Some(result), .. }) => {
                    if let Err(e) = &result {
                        log::warn!("{}: {}", place::unnamed(&entry.path), place::unnamed_reason(e, &entry.path));
                    }
                    view.pictured(result.map_err(|e| format!("This picture would not open: {e}")));
                }
                // Still being read, and what it comes to is this view's: the ticket is the same.
                Some(_) => {}
                None => {
                    let job = Job::new(move || still_wanted().then(|| Done::Picture { ticket, result: picture::read(&path, picture::LARGEST) }));
                    self.calls.send(job.or(move |e| Done::Picture { ticket, result: Err(e) })).ok();
                }
            },
            // A model that moves by itself plays its own animation (`model::moving`).
            Kind::Model => {
                let shared = spatiand_app::config::shared();
                let job = Job::new(move || {
                    still_wanted().then(|| match model::moving::animated(&path, &shared) {
                        Some(result) => Done::Motion { ticket, result },
                        None => Done::Model { ticket, result: model::Scene::read(&path) },
                    })
                });
                self.calls.send(job.or(move |e| Done::Model { ticket, result: Err(e) })).ok();
            }
            Kind::Motion => {
                let shared = spatiand_app::config::shared();
                let job = Job::new(move || still_wanted().then(|| Done::Motion { ticket, result: model::moving::open(&path, &shared) }));
                self.calls.send(job.or(move |e| Done::Motion { ticket, result: Err(e) })).ok();
            }
            // Shown by SpatiMesh, in a place in the window ([`Loupe::keep_place`]): a remote's
            // copied onto this machine first ([`Loupe::keep_fetch`]), SpatiMesh being given only
            // this machine's files.
            Kind::Pdf => view.open_pdf(),
            Kind::Folder => {}
        }
        self.app.set_title(self.window, &format!("{} \u{2014} SpatiLoupe", entry.name));
        self.view = Some(view);
        self.dirty = true;
    }

    /// A remote's PDF copied onto this machine when the view looked at wants it (`View::fetch_wanted`):
    /// once for each try, on a thread of its own -- a large one is no reason for pictures to wait
    /// -- told how far it has come, and stopped once another file is looked at.
    fn keep_fetch(&mut self) {
        let Some(view) = self.view.as_ref() else { return };
        let Some(tries) = view.fetch_wanted() else { return };
        if self.fetching == Some((view.ticket, tries)) {
            return;
        }
        self.fetching = Some((view.ticket, tries));
        let (path, size, modified, ticket) = (view.entry.path.clone(), view.entry.size, view.entry.modified.clone(), view.ticket);
        let (tell, current) = (self.tell.clone(), self.current.clone());
        // The copies open now, which the fetch's sweep of old ones leaves be.
        let held = self.copies.folders();
        let _ = std::thread::Builder::new().name("fetch".into()).spawn(move || {
            let wanted = || current.load(Ordering::Relaxed) == ticket;
            let going = |done, total| {
                let _ = tell.send(Done::Fetching { ticket, done, total });
                wanted()
            };
            let result = place::fetched(&path, size, &modified, &held, going);
            if let Err(e) = &result {
                log::warn!("{}: not copied here: {}", place::unnamed(&path), place::unnamed_reason(e, &path));
            }
            let _ = tell.send(Done::Fetched { ticket, result });
        });
    }

    /// A copy of a remote's PDF kept account of from now (`sendback`): its changes sent back to
    /// its remote, and its folder watched, so that SpatiLoupe hears of a save rather than looking
    /// for one. Where the folder cannot be watched the viewer's own word that it saved is still
    /// heard ([`Loupe::viewer_said`]), and what is unsent is looked for as SpatiLoupe goes.
    fn keep_copy(&mut self, copy: PathBuf, remote: PathBuf, was: Option<place::Was>, unsent: bool) {
        use notify::Watcher;
        if self.copy_watch.is_none() {
            self.copy_watch = watcher(self.copy_changed.0.clone()).map_err(|e| log::warn!("the copies of remotes' PDFs are not watched: {:?}", e.kind)).ok();
        }
        if let (Some(watch), Some(folder)) = (self.copy_watch.as_mut(), copy.parent()) {
            if let Err(e) = watch.watch(folder, notify::RecursiveMode::NonRecursive) {
                log::warn!("{}: not watched: {:?}", place::unnamed_copy(&copy), e.kind);
            }
        }
        let current = sendback::stamp(&copy);
        self.copies.watch(copy, remote, was, current, unsent, Instant::now());
    }

    /// The copies an earlier SpatiLoupe left with changes their remotes have not got -- it could
    /// not send them before it went, or was killed: sent now, as SpatiLoupe starts.
    fn send_left(&mut self) {
        for left in place::unsent_left() {
            log::info!("{}: left unsent by an earlier SpatiLoupe; sending it to its remote", place::unnamed_copy(&left.copy));
            self.keep_copy(left.copy, left.remote, left.was, true);
        }
    }

    /// The remotes' copies SpatiMesh's viewer has saved, sent back to their remotes, each on a
    /// thread of its own. The copies are looked at only when something happened: their folders'
    /// watcher said so, the viewer said it saved ([`Loupe::viewer_said`]), or the one moment a
    /// copy asked to be looked at again has come ([`sendback::Copies::next_check`], which the
    /// loop wakes for). With none of those this is two comparisons, however long SpatiLoupe runs.
    fn keep_sending(&mut self) {
        let now = Instant::now();
        if self.copy_changed.1.try_iter().count() > 0 {
            self.copies.changed(now, sendback::stamp);
        }
        if self.copies.next_check().is_none_or(|at| at > now) {
            return;
        }
        for due in self.copies.due(now, sendback::stamp) {
            log::info!("{}: saved by SpatiMesh's viewer; sending it to its remote", place::unnamed_copy(&due.copy));
            let tell = self.tell.clone();
            let _ = std::thread::Builder::new().name("send".into()).spawn(move || {
                let result = sendback::send(&due);
                let _ = tell.send(Done::Sent { due, result });
            });
        }
    }

    /// A copy sent back to its remote, or why not: said where the buddy is looking.
    fn sent(&mut self, due: sendback::Due, result: Result<sendback::Sent, String>) {
        let name = place::name(&due.remote);
        let there = place::parent(&due.remote).map_or_else(|| due.remote.display().to_string(), |p| p.display().to_string());
        // The copy's view was told it is shown with changes from before: one line says both.
        let shown = self.unsent_said.as_ref() == Some(&due.copy) && !matches!(result, Ok(sendback::Sent::Changed));
        if shown {
            self.unsent_said = None;
        }
        let said = match &result {
            Ok(sendback::Sent::Replaced(_)) if shown => {
                log::info!("{}: sent to its remote", place::unnamed_copy(&due.copy));
                Some(format!("{name} is shown with changes of yours that were not saved to its remote before. They are saved to {there} now."))
            }
            Ok(sendback::Sent::Replaced(_)) => {
                log::info!("{}: sent to its remote", place::unnamed_copy(&due.copy));
                Some(format!("Saved {name} to {there}."))
            }
            // The remote's file is not the one that was opened any more: theirs left as it is.
            Ok(sendback::Sent::Beside(beside, _)) => {
                log::warn!("{}: its remote's file changed since it was opened; sent beside it", place::unnamed_copy(&due.copy));
                Some(format!("{name} was changed in {there} since it was opened here. Your changes are saved beside it, as {}.", place::name(beside)))
            }
            // Changed again since it was found: looked at again, and sent then.
            Ok(sendback::Sent::Changed) => None,
            Err(e) if shown => {
                log::warn!("{}: not sent to its remote: {}", place::unnamed_copy(&due.copy), place::unnamed_reason(e, &due.remote));
                Some(format!(
                    "{name} is shown with changes of yours that were not saved to its remote before, and they could not be saved to {there} now either: {}. SpatiLoupe tries again in a minute.",
                    e.trim_end_matches('.')
                ))
            }
            Err(e) => {
                log::warn!("{}: not sent to its remote: {}", place::unnamed_copy(&due.copy), place::unnamed_reason(e, &due.remote));
                Some(format!("{name} could not be saved to {there}: {}. SpatiLoupe tries again in a minute.", e.trim_end_matches('.')))
            }
        };
        self.copies.finished(&due.copy, due.stamp, &result, Instant::now());
        if let Some(said) = said {
            match self.view.as_mut() {
                Some(view) => view.say(said),
                None => self.folder.say(said),
            }
            self.dirty = true;
        }
    }

    /// SpatiLoupe going: its window taken away first -- what follows may take a minute, and a
    /// window that stays, answering nothing, looks like one that hangs -- then the copies being
    /// sent waited for, and those saved and not yet sent -- failed ones too -- sent now: a minute
    /// at most. What is still unsent then is not lost: it stays in the cache, marked, and the
    /// next SpatiLoupe to start sends it ([`Loupe::send_left`]); where it is is said in the log.
    fn finish_sending(&mut self) {
        if let Some(place) = self.place.take() {
            self.let_go(place);
        }
        self.app.close(self.window);
        self.app.flush();
        let until = Instant::now() + Duration::from_secs(60);
        while self.copies.sending() && Instant::now() < until {
            match self.done.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Done::Sent { due, result }) => self.sent(due, result),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        // A copy written again while it was read is read again: a few times, a moment apart (it
        // is being written), not for ever.
        for round in 0..3 {
            let mut again = false;
            for due in self.copies.unsent(sendback::stamp) {
                log::info!("{}: sending it to its remote before SpatiLoupe goes", place::unnamed_copy(&due.copy));
                let result = sendback::send(&due);
                again |= matches!(result, Ok(sendback::Sent::Changed));
                self.sent(due, result);
            }
            if !again || round == 2 || Instant::now() >= until {
                break;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        for (copy, _) in self.copies.left(sendback::stamp) {
            log::warn!("{} was not saved to its remote before SpatiLoupe went. Your changes are kept in it, in SpatiLoupe's cache, and SpatiLoupe sends them when it is next started.", place::unnamed_copy(&copy));
        }
    }

    /// The place SpatiMesh's viewer of a PDF is in, kept as the view looked at wants it
    /// (`View::place_wanted`): made, and SpatiMesh asked to show the PDF in it (`App::show_page`,
    /// its `file:` address); moved with the window's every change, hidden while the carousel takes
    /// it away; and let go of -- SpatiMesh's window asked to close -- when another file is looked
    /// at, the folder is gone back to, or SpatiMesh is to be asked again. One page to a place.
    fn keep_place(&mut self) {
        if !self.ready {
            return;
        }
        let have = self.place.as_ref().is_some_and(|p| self.view.as_ref().is_some_and(|v| v.ticket == p.ticket && v.place_wanted(true).is_some_and(|w| w.tries == p.tries)));
        let wanted = self.view.as_ref().and_then(|v| v.place_wanted(have));
        if let Some(place) = self.place.take() {
            match &wanted {
                Some(w) if w.ticket == place.ticket && w.tries == place.tries => self.place = Some(place),
                _ => self.let_go(place),
            }
        }
        // SpatiMesh asked, and no window come into the place for a long while: one that did not
        // start. The place is let go of -- a window still coming to it is closed by the room as it
        // comes -- and the view says so, with Open again (a new place).
        // (Only with the PDF on show: one being slid away from is let go of anyway.)
        let on_show = wanted.as_ref().is_some_and(|w| w.rect.2 > 0 && w.rect.3 > 0);
        if on_show && self.place.as_ref().is_some_and(|p| !p.attached && p.asked.elapsed() >= NOT_COME) {
            if let Some(place) = self.place.take() {
                self.app.close_embed(place.embed);
            }
            log::warn!("SpatiMesh's window did not come into its place in {} s", NOT_COME.as_secs());
            if let Some(view) = self.view.as_mut() {
                let name = view.entry.name.clone();
                view.place_refused(format!("SpatiMesh has not shown {name} here."), true);
            }
            self.dirty = true;
            return;
        }
        let Some(wanted) = wanted else { return };
        if let Some(place) = self.place.as_mut() {
            if place.rect != wanted.rect {
                place.rect = wanted.rect;
                let (x, y, w, h) = wanted.rect;
                self.app.set_embed_rect(place.embed, x, y, w, h);
                self.commit_due = true;
            }
            return;
        }
        let Some(embed) = self.app.embed(self.window) else {
            if let Some(view) = self.view.as_mut() {
                view.place_refused("SpatiLoupe shows a PDF with SpatiMesh's viewer inside its own window, which only Spatiand's room can do -- in the room, or on a Mac's desktop. Open it there.".into(), false);
            }
            return;
        };
        let (x, y, w, h) = wanted.rect;
        self.app.set_embed_rect(embed, x, y, w, h);
        // In effect before SpatiMesh's window arrives, which is offered the place's size.
        self.app.commit(self.window);
        match self.app.show_page(embed, &wanted.url, None) {
            Ok(()) => {
                log::info!("SpatiMesh asked to show a PDF in a place in the window");
                self.place = Some(Place { embed, ticket: wanted.ticket, tries: wanted.tries, rect: wanted.rect, attached: false, asked: Instant::now() });
            }
            Err(why) => {
                log::warn!("SpatiMesh could not be asked to show a PDF: {why}");
                self.app.close_embed(embed);
                if let Some(view) = self.view.as_mut() {
                    view.place_refused(format!("SpatiMesh could not be asked to show it: {}.", why.trim_end_matches('.')), true);
                }
            }
        }
        self.dirty = true;
    }

    /// A place no longer wanted: SpatiMesh's window in it asked to close with it. One that has not
    /// come yet is closed by the room as it comes (`spatiand_xr_embed_v1`: a window naming a place
    /// taken away is asked to close).
    fn let_go(&mut self, place: Place) {
        self.app.close_embed(place.embed);
    }

    /// The room says SpatiMesh will not come into the place: one too old for places, which has
    /// opened the PDF in a window of its own. That window is left be, the place let go of, and
    /// SpatiLoupe goes back to the folder, which says so.
    fn refused(&mut self, embed: EmbedId, reason: &str) {
        if !self.place.as_ref().is_some_and(|p| p.embed == embed) {
            return;
        }
        if let Some(place) = self.place.take() {
            self.app.close_embed(place.embed);
        }
        let name = self.view.as_ref().map(|v| v.entry.name.clone()).unwrap_or_default();
        log::warn!("SpatiMesh will not come into its place: {reason}");
        self.leave();
        self.folder.say(format!("SpatiMesh opened {name} in a window of its own: this SpatiMesh cannot show it inside SpatiLoupe yet."));
        self.dirty = true;
    }

    /// The room says a window has come into a place in the window, or gone from it.
    fn placed(&mut self, embed: EmbedId, attached: bool) {
        let Some(place) = self.place.as_mut().filter(|p| p.embed == embed) else { return };
        let ticket = place.ticket;
        let view = self.view.as_mut().filter(|v| v.ticket == ticket);
        if attached {
            place.attached = true;
            if let Some(view) = view {
                view.pdf_attached();
            }
        } else {
            // Closed or ended while it was the PDF looked at: the place goes with it, and the view
            // says so, with a way to open it again (in a new place).
            if let Some(place) = self.place.take() {
                self.app.close_embed(place.embed);
            }
            if let Some(view) = view {
                view.pdf_detached();
            }
        }
        self.dirty = true;
    }

    /// Read the picture the carousel is heading for before it gets there, so that it is there,
    /// or nearly, when it arrives, rather than its tile for as long as it takes to read. One at a
    /// time, and only a picture: a document or an object is opened as it always is.
    fn read_ahead(&mut self) {
        let Some(index) = self.view.as_ref().and_then(|v| v.heading()) else { return };
        if self.ahead.as_ref().is_some_and(|a| a.index == index) {
            return;
        }
        let Some(entry) = self.folder.entries.get(index).filter(|e| e.kind == Kind::Picture) else { return };
        let path = entry.path.clone();
        let ticket = self.ticket();
        self.ahead_ticket.store(ticket, Ordering::Relaxed);
        let (current, ahead) = (self.current.clone(), self.ahead_ticket.clone());
        // Not begun if the carousel has turned for another by then; wanted still if it arrived.
        let wanted = move || current.load(Ordering::Relaxed) == ticket || ahead.load(Ordering::Relaxed) == ticket;
        let job = Job::new(move || wanted().then(|| Done::Picture { ticket, result: picture::read(&path, picture::LARGEST) }));
        self.calls.send(job.or(move |e| Done::Picture { ticket, result: Err(e) })).ok();
        self.ahead = Some(Ahead { index, ticket, result: None });
    }

    fn leave(&mut self) {
        self.ahead = None;
        self.ahead_ticket.store(0, Ordering::Relaxed);
        if let Some(view) = self.view.take() {
            self.folder.point_at(&view.path());
            self.left.push(view);
        }
        let path = self.folder.path.clone();
        let title = place::name(&path);
        self.app.set_title(self.window, &format!("{title} \u{2014} SpatiLoupe"));
        // What has come or gone while the file was looked at.
        self.relist();
        self.dirty = true;
    }

    /// What came while the window was not being worked: `false` when SpatiLoupe is to end.
    fn answers(&mut self) -> bool {
        // The folder on show changed: listed again -- under a file being looked at too, which is
        // then told its new place and the files beside it now ([`Loupe::relisted_under_view`]):
        // left for coming back, the arrow keys went to the files of the old listing, one deleted
        // meanwhile among them ("This picture would not open"), and past the ones that had come.
        // At most once a second: a folder being copied into says so with every file.
        self.change_due |= self.changed.1.try_iter().count() > 0;
        if self.change_due && matches!(self.folder.state, folder::State::Ready) && self.relisted.elapsed() > RELIST_EVERY {
            self.change_due = false;
            self.relist();
        }
        while let Ok(done) = self.done.try_recv() {
            self.dirty = true;
            match done {
                Done::Listed { ticket, result } => {
                    if ticket != self.folder.ticket {
                        continue;
                    }
                    let listed = result.is_ok();
                    self.folder.listed(result);
                    if self.opening.is_none() && listed {
                        self.relisted_under_view();
                    }
                    if let Some(path) = self.opening.take() {
                        match self.folder.entries.iter().position(|e| e.path == path) {
                            Some(index) => self.open(index),
                            None => {
                                // Not in the list -- a hidden file, or a kind it does not know by
                                // name (then tried as a picture): shown anyway, as what it is.
                                let meta = std::fs::metadata(&path).ok();
                                let size = meta.as_ref().map_or(0, |m| m.len());
                                let modified = meta.as_ref().map(place::modified).unwrap_or_default();
                                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                let kind = folder::kind_of(&path).unwrap_or(Kind::Picture);
                                let index = self.folder.add(folder::Entry { name, path, kind, size, modified });
                                self.open(index);
                            }
                        }
                    }
                }
                Done::Tile { path, tile } => self.folder.pictured(&path, tile),
                Done::Picture { ticket, result } => {
                    if let Some(view) = self.view.as_mut().filter(|v| v.ticket == ticket) {
                        if let Err(e) = &result {
                            log::warn!("{}: {}", place::unnamed(&view.entry.path), place::unnamed_reason(e, &view.entry.path));
                        }
                        view.pictured(result.map_err(|e| format!("This picture would not open: {e}")));
                    } else if let Some(ahead) = self.ahead.as_mut().filter(|a| a.ticket == ticket) {
                        ahead.result = Some(result);
                    }
                }
                Done::Model { ticket, result } => {
                    if let Some(view) = self.view.as_mut().filter(|v| v.ticket == ticket) {
                        // (Why may name the files it is made of: the window says it.)
                        if result.is_err() {
                            log::warn!("{} would not open", place::unnamed(&view.entry.path));
                        }
                        view.modelled(result);
                    }
                }
                Done::Motion { ticket, result } => {
                    if let Some(view) = self.view.as_mut().filter(|v| v.ticket == ticket) {
                        if result.is_err() {
                            log::warn!("{} would not open", place::unnamed(&view.entry.path));
                        }
                        view.moved(result);
                    }
                }
                Done::Worn { ticket, result } => {
                    if let Some(view) = self.view.as_mut().filter(|v| v.ticket == ticket) {
                        if result.is_err() {
                            log::warn!("{}: another figure would not play it", place::unnamed(&view.entry.path));
                        }
                        view.worn(result);
                    }
                }
                Done::Saved { ticket, result } => {
                    if let Some(view) = self.view.as_mut().filter(|v| v.ticket == ticket) {
                        view.saved(result);
                    }
                }
                Done::Fetching { ticket, done, total } => {
                    if let Some(view) = self.view.as_mut().filter(|v| v.ticket == ticket) {
                        view.fetching(done, total);
                    }
                }
                Done::Sent { due, result } => self.sent(due, result),
                Done::Fetched { ticket, result } => {
                    // The copy SpatiMesh is to be given, which its viewer's Save writes over:
                    // watched from now, its changes sent back to the remote.
                    let mut pending = None;
                    if let (Ok(Some(fetched)), Some(remote)) = (&result, self.view.as_ref().filter(|v| v.ticket == ticket).map(|v| v.entry.path.clone())) {
                        self.keep_copy(fetched.copy.clone(), remote, fetched.was.clone(), fetched.unsent);
                        if fetched.unsent {
                            pending = self.copies.pending(&fetched.copy, Instant::now()).map(|p| (fetched.copy.clone(), p));
                        }
                    }
                    if let Some(view) = self.view.as_mut().filter(|v| v.ticket == ticket) {
                        // Stopped, it is no longer looked at: nothing to say.
                        if let Some(result) = result.transpose() {
                            // A copy kept from before with changes its remote has not got is
                            // shown with them, and the buddy told that it is.
                            // Said as it is: being sent now (the send's result then says this
                            // too: see `sent`), or to be tried again later -- an earlier send
                            // failed, at this start or before -- and when.
                            if result.as_ref().is_ok_and(|fetched| fetched.unsent) {
                                let name = &view.entry.name;
                                match pending {
                                    Some((copy, sendback::Pending::Now)) => {
                                        view.say(format!("{name} is shown with changes of yours that were not saved to its remote before. SpatiLoupe is sending them there."));
                                        self.unsent_said = Some(copy);
                                    }
                                    Some((_, sendback::Pending::At(at))) => {
                                        let seconds = at.saturating_duration_since(Instant::now()).as_secs().max(1);
                                        view.say(format!("{name} is shown with changes of yours that were not saved to its remote before. Sending them failed; SpatiLoupe tries again in {seconds} s."));
                                    }
                                    None => view.say(format!("{name} is shown with changes of yours that were not saved to its remote before.")),
                                }
                            }
                            view.fetched(result.map(|fetched| fetched.copy));
                        }
                    }
                }
            }
        }
        // What the view came to between inputs: a file written, shown afresh ([`Loupe::act`]); on
        // to what was asked once SpatiMesh's viewer had nothing more to say.
        match self.view.as_mut().and_then(|v| v.take_wanted()) {
            Some(want) => self.act(want),
            None => true,
        }
    }

    /// What the view wants done: `false` when SpatiLoupe is to end.
    fn act(&mut self, want: Want) -> bool {
        self.dirty = true;
        match want {
            Want::Nothing => {}
            Want::Leave => self.leave(),
            Want::Open(index) => self.open(index),
            Want::Quit => return false,
            Want::Save(saving) => self.save(saving),
            // A file written -- the one looked at, or its copy -- shown afresh as it now is: listed
            // again, the folder perhaps holding a new file, and opened as it comes.
            Want::Saved { path, said } => {
                self.saying = Some(said);
                self.opening = Some(path);
                self.relist();
            }
            Want::Tell(message) => return self.tell_viewer(&message),
            Want::Wear(source, wear, choices) => {
                // Kept for the next motion opened, while SpatiLoupe runs.
                model::moving::remember(&wear);
                if let Some(ticket) = self.view.as_ref().map(|v| v.ticket) {
                    let job = Job::new(move || Some(Done::Worn { ticket, result: model::moving::wear(source, wear, choices) }));
                    self.calls.send(job.or(move |e| Done::Worn { ticket, result: Err(e) })).ok();
                }
            }
        }
        true
    }

    /// Said to SpatiMesh's viewer of the PDF looked at, in its place (`App::embed_send`): Save or
    /// Don't save, answering SpatiLoupe's question (`view::VIEWER_SAVE`, `VIEWER_DISCARD`). With
    /// no viewer there to hear it -- its window gone meanwhile -- the view goes on without it.
    /// `false` when SpatiLoupe is to end.
    fn tell_viewer(&mut self, what: &str) -> bool {
        let ticket = self.view.as_ref().map(|v| v.ticket);
        match self.place.as_ref().filter(|p| Some(p.ticket) == ticket && p.attached) {
            Some(place) => {
                log::info!("SpatiMesh's viewer told {what}");
                self.app.embed_send(place.embed, what);
                true
            }
            None => {
                log::warn!("no SpatiMesh viewer in a place to tell {what}");
                match self.view.as_mut().map(|v| v.viewer_gone()) {
                    Some(want) => self.act(want),
                    None => true,
                }
            }
        }
    }

    /// SpatiMesh's viewer in the place said something (`view::View::viewer_said` reads it): its
    /// changes come or gone, or its answer to what it was asked. `false` when SpatiLoupe is to end.
    fn viewer_said(&mut self, embed: EmbedId, message: &str) -> bool {
        let Some(ticket) = self.place.as_ref().filter(|p| p.embed == embed).map(|p| p.ticket) else { return true };
        let Some(view) = self.view.as_mut().filter(|v| v.ticket == ticket) else { return true };
        log::info!("SpatiMesh's viewer says {}", view::viewer_word(message));
        let want = view.viewer_said(message);
        // It saved, or has no changes left: its file is as it is going to be. (Heard from the
        // copies' folders too, where they can be watched.)
        if message.contains("\"saved\"") || message.contains("\"clean\"") {
            self.copies.changed(Instant::now(), sendback::stamp);
        }
        self.act(want)
    }

    /// A marked-up picture written by a worker: it is read again whole and drawn on, which is
    /// not for the thread that draws the window.
    fn save(&mut self, saving: Box<save::Saving>) {
        let Some(ticket) = self.view.as_ref().map(|v| v.ticket) else { return };
        let job = Job::new(move || Some(Done::Saved { ticket, result: save::save(&saving) }));
        self.calls.send(job.or(move |e| Done::Saved { ticket, result: Err(e) })).ok();
    }

    fn handle(&mut self, event: Event) -> bool {
        match &event {
            // Closed, or Command-Q or Control-Q (the SDK's `Event::Quit`): SpatiLoupe goes, but
            // for markup not saved, which is asked about first, in the window.
            Event::CloseRequested { .. } | Event::Quit { .. } => {
                if let Some(view) = self.view.as_mut().filter(|v| v.unsaved()) {
                    view.ask_quit();
                    self.dirty = true;
                    return true;
                }
                return false;
            }
            Event::Ready { .. } => {
                self.ready = true;
                // A picture, a page or an object zooms when pinched; the window stays as it is.
                self.app.set_pinch_taken(self.window, true);
                // And goes both ways under a thumb: sideways to the next picture, as readily as
                // up or down (swipe.rs decides which a gesture is). Left to the room's pad, a
                // sideways swipe waited a third of the pad and went up and down a little off level.
                self.app.set_scroll_free(self.window, true);
            }
            Event::Resized { width, height, .. } => {
                self.size = ((*width).max(480), (*height).max(320));
                if let Some(view) = self.view.as_mut() {
                    view.set_size(self.size);
                }
                self.dirty = true;
                return true;
            }
            Event::Describe { window } => {
                let description = self.description();
                self.app.describe(*window, &description);
                return true;
            }
            Event::Mode(mode) => log::info!("the buddy now sees {mode:?}"),
            // Dark or light: drawn again in the theme's new colours.
            Event::Look { .. } => self.dirty = true,
            Event::Hands => {
                if let Some(view) = self.view.as_mut() {
                    view.hands();
                    self.dirty = true;
                }
                return true;
            }
            // The text in a picture is read by itself, or only when asked, as the AI settings say.
            Event::AiSettings => {
                if let Some(view) = self.view.as_mut() {
                    view.ai_changed();
                }
                return true;
            }
            // The right button: the menu of the text in the picture.
            Event::Button { button: spatiand_app::Button::Right, pressed: true, .. } => {
                if let Some(view) = self.view.as_mut() {
                    self.dirty |= view.text_menu();
                }
                return true;
            }
            // SpatiMesh's window come into the place a PDF is shown in, or gone from it.
            Event::EmbedAttached { embed, .. } => {
                self.placed(*embed, true);
                return true;
            }
            Event::EmbedDetached { embed, .. } => {
                self.placed(*embed, false);
                return true;
            }
            Event::EmbedRefused { embed, reason, .. } => {
                self.refused(*embed, reason);
                return true;
            }
            // SpatiMesh's viewer in the place: its changes, or its answer to SpatiLoupe's question.
            Event::EmbedMessage { embed, message, .. } => return self.viewer_said(*embed, message),
            _ => {}
        }
        self.dirty = true;
        let Some(input) = Input::of(&event, 1.0) else { return true };
        match self.view.as_mut() {
            Some(view) => {
                let want = view.input(&input);
                return self.act(want);
            }
            None => match self.folder.input(&input) {
                Chose::Nothing => {}
                Chose::Folder(path) => {
                    let came_from = self.folder.path.clone();
                    // Up: the cursor on the folder come out of; down: at the start.
                    let cursor = came_from.starts_with(&path).then_some(came_from);
                    self.list(path, cursor);
                }
                Chose::Open(index) => self.open(index),
            },
        }
        true
    }

    /// What the window shows, for the room's speech: the file looked at and what is read on it,
    /// or the folder; the folder's names either way, as the words likely to be said.
    fn description(&mut self) -> spatiand_app::Description {
        let names: Vec<String> = self.folder.entries.iter().map(|e| e.name.clone()).take(150).collect();
        let (title, text) = match self.view.as_mut() {
            Some(view) => view.describe(),
            None => {
                let names = names.iter().take(200).cloned().collect::<Vec<_>>().join("\n");
                // What the folder says at its foot first: what became of the file looked at.
                let text = match self.folder.saying() {
                    Some(said) => format!("{said}\n\n{names}"),
                    None => names,
                };
                (place::name(&self.folder.path), text)
            }
        };
        spatiand_app::Description {
            kind: "viewer".into(),
            app: "SpatiLoupe".into(),
            title,
            text,
            vocabulary: names,
            directory: self.folder.path.display().to_string(),
            commands: Vec::new(),
        }
    }

    /// Whether the window is to be two eyes' pictures, and if that has changed, make it so.
    fn stage(&mut self) {
        let two = self.app.mode() == Mode::Stereo && self.app.in_the_room() && self.view.as_ref().is_some_and(|v| v.has_depth());
        if self.staged == Some((two, self.size)) {
            return;
        }
        self.two = two;
        self.staged = Some((two, self.size));
        let size = self.size;
        if two {
            self.app.resize(self.window, (size.0 * 2, size.1));
            self.app.set_shape(self.window, Some(size));
            self.app.set_eyes(self.window, EyeLayout::SideBySide, false);
        } else {
            self.app.resize(self.window, size);
            self.app.set_shape(self.window, None);
            self.app.set_eyes(self.window, EyeLayout::Mono, false);
        }
    }

    fn draw(&mut self) -> Result<(), String> {
        if !self.ready {
            return Ok(());
        }
        // What the folder said, over: drawn again without it.
        self.dirty |= self.folder.tick();
        // The tiles wanted: the folder's on show, or the strip's around what is being looked at.
        let wanted = match self.view.as_ref() {
            Some(view) => self.folder.wanted_near(view.index, 14),
            None => self.folder.wanted(),
        };
        // Tiles far from those on show let go of, and those not yet made not made for them: a folder of ten thousand pictures is not ten
        // thousand textures.
        match self.view.as_ref() {
            Some(view) => self.folder.let_go_far(view.index.saturating_sub(14)..view.index + 15),
            None => {
                let near = self.folder.in_view();
                self.folder.let_go_far(near);
            }
        }
        for folder::Ask { entry, still } in wanted {
            // A tile that panics is left without its picture; one scrolled past, or of a folder
            // left, before its turn came is not made.
            self.pictures.send(Job::new(move || still.load(Ordering::Relaxed).then(|| Done::Tile { path: entry.path.clone(), tile: tile_picture(entry) }))).ok();
        }
        if let Some(view) = self.view.as_mut() {
            self.dirty |= view.tick();
        }
        // The carousel has come to rest on another file: that is the one looked at now.
        if let Some(Want::Open(index)) = self.view.as_mut().map(|v| v.arrival()) {
            self.open(index);
        }
        let animating = self.view.as_ref().map_or(self.folder.animating(), |v| v.animating());
        if !std::mem::take(&mut self.dirty) && !animating {
            // A place moved, or hidden, with nothing else to draw: it takes effect with a commit
            // of its own (the window's picture is committed with it otherwise).
            if std::mem::take(&mut self.commit_due) {
                self.app.commit(self.window);
            }
            return Ok(());
        }
        self.commit_due = false;
        self.stage();
        let clear = self.view.as_ref().is_some_and(|v| v.see_through());
        if self.clear != clear {
            self.clear = clear;
            self.app.set_see_through(self.window, clear);
        }
        let two = self.two;
        let (view, folder, painter, left, strip) = (&mut self.view, &mut self.folder, &mut self.painter, &mut self.left, &mut self.strip);
        self.app.draw(self.window, |gl, size| {
            let p = painter.get_or_insert_with(|| Painter::new(gl).expect("the painter"));
            for old in left.drain(..) {
                old.forget(gl);
            }
            match view.as_mut() {
                Some(view) => {
                    // The strip's tiles are the folder's: the files only, in order.
                    folder.take_arrived(p, gl);
                    // Made again only when a tile has changed, not on every frame.
                    if *strip != Some(folder.generation) {
                        *strip = Some(folder.generation);
                        view::TILES.with(|t| *t.borrow_mut() = folder.file_tiles());
                        view::SEEN.with(|s| *s.borrow_mut() = folder.file_seen());
                    }
                    view.settle_turns(gl);
                    // A picture is shown on nothing; the room is its ground.
                    let ground = if view.see_through() { [0.0, 0.0, 0.0, 0.0] } else { theme::ground() };
                    p.begin(gl, size, 1.0, ground);
                    if two {
                        let half = size.0 as f32 * 0.5;
                        view.paint(p, gl, size, Rect::new(0.0, 0.0, half, size.1 as f32), Eye::Left);
                        view.paint(p, gl, size, Rect::new(half, 0.0, half, size.1 as f32), Eye::Right);
                    } else {
                        view.paint(p, gl, size, Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32), Eye::Both);
                    }
                }
                None => {
                    p.begin(gl, size, 1.0, theme::ground());
                    look::backdrop(p, gl);
                    folder.draw(p, gl);
                    p.end(gl);
                }
            }
        })?;
        Ok(())
    }

    /// How long the loop may sleep: until the next frame while something moves, else until the
    /// earliest moment something is due -- a moving picture's next frame, what is said going, the
    /// carousel letting go, a copy to look at again, the folder's change to be listed (at most once
    /// a second), SpatiMesh given up on -- or, with none, until something happens. What happens
    /// wakes it: the room, and every worker, fetch, send and watcher through `Tell`.
    ///
    /// **Put away** (`Event::Away`), nothing moves for anybody: no frame is woken for -- a moving
    /// picture's, an object turning or playing a motion, a fade, the dots, the carousel's slide --
    /// and what moves stands until the window is back, then goes on from there. What is due
    /// besides drawing still wakes it.
    fn next_wait(&self) -> Option<Duration> {
        let now = Instant::now();
        let away = self.app.away(self.window);
        let animating = !away && self.view.as_ref().map_or(self.folder.animating(), |v| v.animating());
        let frame = animating.then(|| Duration::from_millis(16));
        let next = match self.view.as_ref() {
            Some(view) => view.next_wake(away),
            None => self.folder.next_wake(),
        };
        let next = next.map(|n| n.max(Duration::from_millis(4)));
        // The one moment a changed copy asked to be looked at again, if there is one.
        let check = self.copies.next_check().map(|at| at.saturating_duration_since(now).max(Duration::from_millis(4)));
        // A change of the folder heard within a second of the last listing waits for that second.
        let relist = (self.change_due && matches!(self.folder.state, folder::State::Ready)).then(|| (self.relisted + RELIST_EVERY).saturating_duration_since(now) + Duration::from_millis(1));
        // SpatiMesh asked and not come: given up on at NOT_COME, if the PDF is on show then (one
        // slid away from is let go of anyway, and once that moment has passed, what brings it back
        // on show is an event of its own).
        let not_come = self.place.as_ref().filter(|p| !p.attached).map(|p| p.asked + NOT_COME).filter(|at| *at > now).map(|at| at - now + Duration::from_millis(1));
        [frame, next, check, relist, not_come].into_iter().flatten().min()
    }

    fn run(&mut self) -> Result<(), String> {
        loop {
            let wait = self.next_wait();
            for event in self.app.wait(wait)? {
                if !self.handle(event) {
                    self.finish_sending();
                    return Ok(());
                }
            }
            if !self.answers() {
                self.finish_sending();
                return Ok(());
            }
            self.read_ahead();
            self.keep_fetch();
            self.keep_place();
            self.keep_sending();
            self.draw()?;
        }
    }
}

impl Folder {
    /// The tiles of the files, without the folders, for the viewer's strip.
    pub fn file_tiles(&self) -> Vec<spatiand_app::ui::Tile> {
        // Names only: the strip is short, and what each is is in the bar when it is looked at.
        self.entries
            .iter()
            .zip(self.tiles())
            .filter(|(e, _)| e.kind != Kind::Folder)
            .map(|(_, t)| spatiand_app::ui::Tile { detail: None, ..t.clone() })
            .collect()
    }
}

/// What is logged, unless RUST_LOG says otherwise. Not the drawings' reader's warnings, which name
/// the files a drawing does.
const LOGGED: &str = "info,usvg=error,resvg=error";

/// What SpatiLoupe was started on.
#[derive(Debug, PartialEq)]
enum Asked {
    Folder(PathBuf),
    File(PathBuf),
}

/// What a place named on the command line is. A place on this machine wins over a name that
/// reads as a remote's (`a:b.jpg` here), and is made whole -- from the working folder, `..` taken
/// away, but a link left a link, so that a linked file opens among its link's neighbours -- so
/// that its folder has a name and an Up. A remote's `remote:folder/` is its folder, without the
/// trailing `/` that left it with no name and an Up to itself.
fn asked_place(raw: PathBuf) -> Asked {
    let remote = place::remote(&raw);
    if raw.exists() || remote.is_none() {
        let whole = std::path::absolute(&raw).unwrap_or(raw);
        let mut path = PathBuf::new();
        for part in whole.components() {
            match part {
                std::path::Component::ParentDir => {
                    path.pop();
                }
                std::path::Component::CurDir => {}
                part => path.push(part),
            }
        }
        return if path.is_dir() { Asked::Folder(path) } else { Asked::File(path) };
    }
    let (r, p) = remote.unwrap_or_default();
    let folderish = p.is_empty() || p.ends_with('/') || folder::kind_of(&raw).is_none();
    let path = PathBuf::from(format!("{r}:{}", p.trim_end_matches('/')));
    if folderish { Asked::Folder(path) } else { Asked::File(path) }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(LOGGED)).init();
    let asked = std::env::args_os().nth(1).map(PathBuf::from).map(asked_place);
    let run = || -> Result<(), String> {
        let mut app = App::connect("id.prasetya.spatiand.spatiloupe")?;
        let window = app.open("SpatiLoupe", WINDOW);
        let wake: Wake = {
            let waker = app.waker();
            Arc::new(move || waker.wake())
        };
        let (done, answers) = told(&wake);
        let mut loupe = Loupe {
            current: Default::default(),
            ahead_ticket: Default::default(),
            ahead: None,
            app,
            window,
            painter: None,
            calls: worker("calls", done.clone()),
            pictures: worker("pictures", done.clone()),
            tell: done,
            done: answers,
            folder: Folder::new(PathBuf::new(), 0),
            view: None,
            ticket: 0,
            ready: false,
            dirty: true,
            two: false,
            staged: None,
            clear: false,
            size: WINDOW,
            opening: None,
            left: Vec::new(),
            strip: None,
            changed: told(&wake),
            watched: None,
            change_due: false,
            relisted: std::time::Instant::now(),
            saying: None,
            place: None,
            commit_due: false,
            fetching: None,
            copies: Default::default(),
            copy_changed: told(&wake),
            copy_watch: None,
            unsent_said: None,
        };
        loupe.send_left();
        match asked {
            Some(Asked::Folder(path)) => loupe.list(path, None),
            Some(Asked::File(path)) => {
                let folder = place::parent(&path).unwrap_or_else(folder::home);
                loupe.opening = Some(path.clone());
                loupe.list(folder, Some(path));
            }
            None => loupe.list(folder::home(), None),
        }
        loupe.run()
    };
    if let Err(e) = run() {
        log::error!("{e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_that_panics_is_answered_and_the_worker_goes_on() {
        let (done, answers) = told(&(Arc::new(|| {}) as Wake));
        let jobs = worker("test", done);
        jobs.send(Job::new(|| panic!("a decoder's bug")).or(|e| Done::Listed { ticket: 1, result: Err(e) })).unwrap();
        jobs.send(Job::new(|| Some(Done::Listed { ticket: 2, result: Ok(Vec::new()) }))).unwrap();
        let answer = |answers: &Receiver<Done>| match answers.recv_timeout(Duration::from_secs(5)).expect("an answer") {
            Done::Listed { ticket, result } => (ticket, result.map(|r| r.len())),
            _ => unreachable!(),
        };
        let (ticket, result) = answer(&answers);
        assert_eq!(ticket, 1);
        assert!(result.is_err_and(|e| e.contains("a decoder's bug")));
        assert_eq!(answer(&answers), (2, Ok(0)));
    }

    /// The loop sleeps until something happens: a worker's answer wakes it as it is sent, and is
    /// there to be had when it does (it looked every 120 ms before).
    #[test]
    fn a_worker_s_answer_wakes_the_loop() {
        let (woke, woken) = channel();
        let woke = std::sync::Mutex::new(woke);
        let wake: Wake = Arc::new(move || {
            let _ = woke.lock().unwrap().send(());
        });
        let (done, answers) = told(&wake);
        let jobs = worker("test", done);
        jobs.send(Job::new(|| Some(Done::Listed { ticket: 7, result: Ok(Vec::new()) }))).unwrap();
        woken.recv_timeout(Duration::from_secs(5)).expect("woken");
        assert!(matches!(answers.try_recv(), Ok(Done::Listed { ticket: 7, .. })));
        // A watcher's word wakes it too.
        let (changed, heard) = told::<()>(&wake);
        changed.send(()).unwrap();
        woken.recv_timeout(Duration::from_secs(5)).expect("woken");
        assert!(heard.try_recv().is_ok());
    }

    #[test]
    fn a_place_named_on_the_command_line_is_what_it_is() {
        // A remote's folder, with and without its trailing slash, its top, and a file in it.
        assert_eq!(asked_place("Drive:Photos/".into()), Asked::Folder("Drive:Photos".into()));
        assert_eq!(asked_place("Drive:Photos".into()), Asked::Folder("Drive:Photos".into()));
        assert_eq!(asked_place("Drive:".into()), Asked::Folder("Drive:".into()));
        assert_eq!(asked_place("Drive:Photos/a.jpg".into()), Asked::File("Drive:Photos/a.jpg".into()));
        let dir = std::env::temp_dir().join(format!("spatiloupe-asked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("trip/real")).unwrap();
        std::fs::write(dir.join("trip/real/a.jpg"), b"x").unwrap();
        // A link to a picture in another folder opens among the link's neighbours.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("trip/real/a.jpg"), dir.join("trip/b.jpg")).unwrap();
            assert_eq!(asked_place(dir.join("trip/b.jpg")), Asked::File(dir.join("trip/b.jpg")));
        }
        assert_eq!(asked_place(dir.join("trip/real/../real")), Asked::Folder(dir.join("trip/real")));
        // Relative names, and one with a colon that is a file here, from the working folder (no
        // other test reads a relative path).
        std::fs::write(dir.join("trip/x:y.jpg"), b"x").unwrap();
        let cwd = std::env::current_dir().unwrap();
        std::env::set_current_dir(dir.join("trip")).unwrap();
        let relative = (asked_place("x:y.jpg".into()), asked_place("real".into()), asked_place(".".into()));
        std::env::set_current_dir(cwd).unwrap();
        // From the working folder, which is the folder as the kernel names it: on a Mac the
        // temporary folder under /var is /private/var.
        let real = dir.canonicalize().unwrap();
        assert_eq!(relative, (Asked::File(real.join("trip/x:y.jpg")), Asked::Folder(real.join("trip/real")), Asked::Folder(real.join("trip"))));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
