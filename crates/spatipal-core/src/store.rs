//! What SpatiPal keeps: its settings, the chats, the reminders. All in the folder every linked
//! machine shares (`~/.config/spatiand/apps`, synchronised by spatiand-sync), so a chat begun on
//! the Mac goes on on the Deck, and a reminder set on the Beam Pro is said on whichever is in use.
//!
//! One file per chat: the synchronisation takes the newer of each file, and two machines talking
//! in two chats at once must not overwrite each other. Files are written whole, through a
//! temporary, so a machine that is synchronising never reads half of one.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A folder to be the shared one instead, for this process: a test's own, which must not be
/// the buddy's.
static ELSEWHERE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Keep everything in `folder` from now on, in this process. For tests.
#[doc(hidden)]
pub fn keep_in(folder: PathBuf) {
    *ELSEWHERE.lock().unwrap() = Some(folder);
}

/// Whether a test has named its own folder ([`keep_in`]): what is the buddy's own -- a pal's
/// memory -- is read in a test only then.
#[cfg(test)]
pub(crate) fn kept_elsewhere() -> bool {
    ELSEWHERE.lock().unwrap().is_some()
}

/// The shared folder, as `spatiand_app::config` keeps it.
pub fn shared() -> PathBuf {
    if let Some(named) = ELSEWHERE.lock().unwrap().clone() {
        let _ = std::fs::create_dir_all(&named);
        return named;
    }
    let root = match std::env::var_os("SPATIAND_APPS_CONFIG") {
        Some(named) => PathBuf::from(named),
        None => std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(".config"))
            .join("spatiand"),
    };
    let dir = root.join("apps");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// SpatiPal's own folder in the shared one: its chats, and its reminders.
pub fn folder() -> PathBuf {
    let dir = shared().join("assistant");
    let _ = std::fs::create_dir_all(dir.join("chats"));
    dir
}

/// The longest a name of SpatiPal's own files and folders may be, in bytes ([`is_name`]): with
/// `.json` or `.part` after it, still a file's name (255 bytes at most, on the Deck's, the Beam
/// Pro's and the Mac's file systems alike).
pub const NAME_MOST: usize = 250;

/// **Whether a name that comes from elsewhere -- over the link, from another machine's files, from
/// the model -- may name a file or a folder of SpatiPal's** (the review of round 3B, 2026-12-23): a
/// chat's id, which is its file's name in `chats/`, and a pal's folder in `pals/`. One name, in its
/// folder and nowhere else: not empty, not `.` or `..`, no separator and no NUL in it, at most
/// [`NAME_MOST`] bytes. A chat's id went into its file's path as it came: `Up::Forget` of `../x`
/// deleted `x.json` beside the chats' folder, and a chat of such an id was kept there, on a host
/// from a device and on a device from a host. Every id this code makes is one: [`Chat::new`]'s,
/// [`Chat::of_task`]'s, and the everyday chat's of every pal there can be (`crate::pack::is_folder`).
pub fn is_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && name.len() <= NAME_MOST && !name.chars().any(|c| std::path::is_separator(c) || c == '\0')
}

/// Whether `path`, written in a file of SpatiPal's -- a pal's `pal.json` names its figure and its
/// persona so -- is a place inside the folder it is read from: names ([`is_name`]) one in another,
/// and no way up or out (no `..`, no root). Read as it is written: what the buddy linked there is
/// theirs.
pub fn is_inside(path: &str) -> bool {
    let path = Path::new(path);
    path.components().next().is_some() && path.components().all(|c| matches!(c, std::path::Component::Normal(name) if name.to_str().is_some_and(is_name)))
}

/// A name from elsewhere as the log has it: quoted, and not all of it if it is long.
pub fn named(name: &str) -> String {
    format!("{:?}", name.chars().take(60).collect::<String>())
}

/// Seconds since 1970: when things were said and are due.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Written whole, through a temporary, and **the buddy's alone** (0600): chats and settings are
/// what they said. A file left readable to others by an older SpatiPal is replaced by one that is
/// not, as the temporary takes its place.
pub(crate) fn write(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let partial = path.with_extension("part");
    let written = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&partial)?;
        // A temporary left from before keeps the mode it was made with: made the buddy's too.
        #[cfg(unix)]
        file.set_permissions(<std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o600))?;
        file.write_all(text.as_bytes())?;
        // On the disk before it has its name (as `spatiand-sync` has the files it takes): with the
        // power gone a moment later, the name was there and nothing in it. And a disk that is full
        // may say so only now, not as it is written.
        file.sync_all()?;
        drop(file);
        std::fs::rename(&partial, path)
    })();
    written.map_err(|e| format!("{}: {e}", path.display()))
}

// --- settings ---

/// What the buddy chose of SpatiPal's own: who it is, its voice and ears, its chats.
/// `assistant.json`; the room reads `on` to start the assistant with the session (`crate::assist`
/// in the compositor).
///
/// **hemera, the models and dictation are not here**: they are the room's AI settings, which
/// more than one app uses (`spatiand_app::ai`, changed on the room's AI card). The everyday and
/// the larger model were here, as `model` and `large_model`, until 2026-11-19, and were carried
/// over from here once; they stay in the file, untouched, among what is [`Settings::kept`], for a
/// machine still running an older SpatiPal.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Started with the room, in the background.
    pub on: bool,
    /// The pal it is (`crate::pack`), by its folder in `assistant/pals/`: its name, persona,
    /// figure, voice and models over these. Empty for none.
    pub pal: String,
    /// What it answers to, and calls itself.
    pub name: String,
    /// Who it is, in its own words.
    pub persona: String,
    /// Its figure: [`BUILT_IN`] (Spati's own) or a file in `assistant/characters/`.
    pub character: String,
    /// A voice from hemera's library, by name; when empty, `described`.
    pub voice: String,
    /// A voice described in words, for hemera to make up.
    pub described: String,
    /// hemera's model that speaks its answers.
    pub speech_model: String,
    /// While the larger model thinks: `quiet` (the figure shows it), `tone` (and a soft sound),
    /// `read` (its thinking read aloud as it comes).
    pub thinking: String,
    /// A conversation goes on in the last chat when it was this many hours ago or less; 0 for a
    /// new chat every time, a large number to always go on.
    pub continue_hours: u32,
    /// Listening all the time for its name, or only when asked.
    pub listening: bool,
    /// Everything said is heard as said to it, name or not: the microphone's button, lit while
    /// on. Off, it is its name that is listened for (if `listening`), and a follow-up after it.
    pub hear_all: bool,
    /// Each request goes on in the conversation it belongs in (`crate::topics`): the everyday
    /// chat, a topic there is, or a new one. Off, in the chat that is open.
    pub topics: bool,
    /// Answers spoken aloud, or only written.
    pub spoken: bool,
    /// Its figure in the room; hidden, it still hears and answers.
    pub shown: bool,
    /// hemera's models that make a picture, a video and a 3D object (`crate::make`): a
    /// model's name, empty for the first of its kind hemera lists, `none` for off.
    pub picture_model: String,
    pub video_model: String,
    pub object_model: String,
    /// What is in the file and not above, written back as it was: an older build's models (see
    /// above), and whatever a newer build puts there. Saving drops nothing.
    #[serde(flatten)]
    pub kept: serde_json::Map<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            on: false,
            pal: String::new(),
            name: "Spati".into(),
            persona: "A cheerful, quick little being made of cubes of light, neither he nor she, who likes helping and keeps it short.".into(),
            character: BUILT_IN.into(),
            voice: String::new(),
            // Between a man's voice and a woman's: its pitch measured in 24 sentences (170 Hz,
            // where hemera's man speaks at 135 and its woman at 224), of the 60 descriptions tried.
            described: "A cheerful, friendly contralto, low and gentle, androgynous, speaking at an easy pace.".into(),
            speech_model: "voxcpm2".into(),
            thinking: "tone".into(),
            continue_hours: 4,
            listening: true,
            hear_all: false,
            topics: true,
            spoken: true,
            shown: true,
            picture_model: String::new(),
            video_model: String::new(),
            object_model: String::new(),
            kept: serde_json::Map::new(),
        }
    }
}

/// The figure Spatiand comes with, among the characters: Spati's.
pub const BUILT_IN: &str = "spati";

/// The assistant Spatiand came with until 2026-12-22, Pixel, a robot: what its settings were by
/// themselves, which older builds wrote out into the file.
const PIXEL: [(&str, &str); 3] = [
    ("name", "Pixel"),
    ("persona", "A cheerful, quick little robot who likes helping and keeps it short."),
    ("described", "A friendly young voice, light and warm, speaking at an easy pace."),
];

/// In the settings' file, whose they are: written with the first change since Pixel, and the
/// file's alone, no setting.
const WHOSE: &str = "built_in";

/// Settings kept while the assistant was Pixel, as Spati's, who took its place. What was Pixel's
/// by itself goes, and Spati's own is in its stead; what the buddy chose -- another name, words of
/// their own, a voice -- stays. With a figure of the buddy's own it never was the robot: it keeps
/// the name, the personality and the voice it had. Once: after it the fields say whose they are,
/// so that "Pixel" is kept as any name when the buddy gives it.
fn since_pixel(fields: &mut serde_json::Map<String, serde_json::Value>) {
    let is = |value: Option<&serde_json::Value>, what: &str| value.and_then(|v| v.as_str()) == Some(what);
    // The robot, which an older build on another machine may choose at any time.
    if is(fields.get("character"), "robot") {
        fields.remove("character");
    }
    if fields.contains_key(WHOSE) {
        return;
    }
    let its_own_figure = fields.get("character").and_then(|c| c.as_str()).is_some_and(|c| !c.trim().is_empty() && c != BUILT_IN);
    for (field, was) in PIXEL {
        if its_own_figure {
            fields.entry(field).or_insert_with(|| was.into());
        } else if is(fields.get(field), was) {
            fields.remove(field);
        }
    }
    fields.insert(WHOSE.into(), BUILT_IN.into());
}

impl Settings {
    fn path() -> PathBuf {
        shared().join("assistant.json")
    }

    /// The settings as their file has them now, and what is wrong with the file if it could
    /// not be read: then they are the usual ones, **and the file is left alone** ([`Self::keep`]
    /// will not write over it).
    pub fn read() -> (Settings, Option<String>) {
        Settings::read_at(&Settings::path())
    }

    /// **Keep what the buddy changed, and only that**: the settings were `before` and are
    /// `after`; the fields that differ are put into the file as it is now, and the rest of the
    /// file is left as it is -- what another machine changed since this one read it. The
    /// settings as the file then has them.
    ///
    /// (Every save used to write every field as this process had read it when it started: the
    /// mute button undid a change made on another machine since, and a file that did not read
    /// was written over with the usual settings -- `on: false` among them.)
    ///
    /// A file that is there and cannot be read is never written over: an error, to be shown.
    pub fn keep(before: &Settings, after: &Settings) -> Result<Settings, String> {
        Settings::keep_at(&Settings::path(), before, after)
    }

    fn read_at(path: &Path) -> (Settings, Option<String>) {
        match read_fields(path) {
            Ok(Some(fields)) => (settings_of(&fields), None),
            Ok(None) => (Settings::default(), None),
            Err(why) => (Settings::default(), Some(why)),
        }
    }

    fn keep_at(path: &Path, before: &Settings, after: &Settings) -> Result<Settings, String> {
        let mut fields = read_fields(path).map_err(|why| format!("{why} Nothing was saved over them."))?.unwrap_or_default();
        since_pixel(&mut fields);
        let (was, is) = (serde_json::to_value(before).map_err(|e| e.to_string())?, serde_json::to_value(after).map_err(|e| e.to_string())?);
        let mut changed = false;
        for (name, value) in is.as_object().into_iter().flatten() {
            if was.get(name) != Some(value) {
                changed |= fields.get(name) != Some(value);
                fields.insert(name.clone(), value.clone());
            }
        }
        if changed {
            write(path, &serde_json::to_string_pretty(&fields).map_err(|e| e.to_string())?)?;
        }
        Ok(settings_of(&fields))
    }
}

/// A settings file's fields: none when there is no file yet, and an error -- to be shown, the
/// parser's reason in the log -- when there is one that does not read (half written, half
/// synchronised, not a set of fields).
fn read_fields(path: &Path) -> Result<Option<serde_json::Map<String, serde_json::Value>>, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            log::warn!("{}: {e}", path.display());
            return Err(format!("The settings in {} could not be read.", name_of(path)));
        }
    };
    if blank(&bytes) {
        return Ok(None);
    }
    match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(serde_json::Value::Object(fields)) => Ok(Some(fields)),
        other => {
            log::warn!("{}: {}", path.display(), other.err().map(|e| e.to_string()).unwrap_or_else(|| "not a set of fields".into()));
            Err(format!("The settings in {} could not be read.", name_of(path)))
        }
    }
}

/// Whether there is nothing in a file: what a machine whose power went a moment after an older build's
/// write may leave ([`write`]). There is nothing in it to be kept from being written over.
fn blank(bytes: &[u8]) -> bool {
    bytes.iter().all(|b| b.is_ascii_whitespace() || *b == 0)
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Settings from a file's fields. One field of a kind this build cannot read (a newer build's
/// idea of it) costs that field, which is then the usual one, not the file.
fn settings_of(fields: &serde_json::Map<String, serde_json::Value>) -> Settings {
    let mut fields = fields.clone();
    since_pixel(&mut fields);
    fields.remove(WHOSE);
    if let Ok(all) = serde_json::from_value(serde_json::Value::Object(fields.clone())) {
        return all;
    }
    // Something in it does not read: each field by itself, leaving out the ones that do not.
    let mut good = fields;
    good.retain(|name, value| {
        let alone = serde_json::Map::from_iter([(name.clone(), value.clone())]);
        serde_json::from_value::<Settings>(serde_json::Value::Object(alone)).is_ok()
    });
    serde_json::from_value(serde_json::Value::Object(good)).unwrap_or_default()
}

// --- chats ---

/// One thing said in a chat, as shown and as given back to the model.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Said {
    /// `user` or `assistant`.
    pub role: String,
    pub text: String,
    /// The larger model's thinking, when it was the one that answered.
    pub thinking: String,
    /// What it did in the room, in a few words each: "opened SpatiQuill".
    pub did: Vec<String>,
    /// The tools its model called for it, given back to the model with the chat as they were
    /// called (`brain::conversation`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<Call>,
    /// Which model answered.
    pub model: String,
    pub at: u64,
}

/// A tool its model called: by name, with what it was given, and what of its answer is kept.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Call {
    pub name: String,
    pub arguments: String,
    pub answer: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Chat {
    pub id: String,
    /// The pal it was had with, by folder; empty for none. Each pal's chats are its own.
    pub pal: String,
    pub title: String,
    pub said: Vec<Said>,
    pub updated: u64,
}

impl Chat {
    /// The chat a scheduled task is done in: what it was told and what it reported, each time.
    pub fn of_task(task: u64) -> String {
        format!("task-{task}")
    }

    /// **The chat the task `task` is done in as the pal `pal`**: its own ([`Chat::of_task`]), if there is
    /// none yet or it is that pal's; and one beside it where another pal did it before -- an older host,
    /// which did a task as the pal last talked with: what was said there is not this one's (2026-12-27).
    pub fn to_do_task(task: u64, pal: &str, title: String) -> Chat {
        let own = Chat::of_task(task);
        let beside = format!("{own}-{}", crate::pack::folder_of(pal));
        let kept = Chat::load(&own);
        let id = if kept.as_ref().is_some_and(|c| c.pal.trim() != pal.trim()) && is_name(&beside) { beside } else { own };
        kept.filter(|c| c.id == id).or_else(|| Chat::load(&id)).filter(|c| c.pal.trim() == pal.trim()).unwrap_or(Chat { id, title, pal: pal.trim().to_string(), ..Default::default() })
    }

    /// Whether this is a task's chat: listed, as the record of what the task did, and never
    /// the one a new turn of the buddy's goes on in by itself.
    pub fn is_task(&self) -> bool {
        self.id.starts_with("task-")
    }

    pub fn new() -> Chat {
        // Seconds, the process, and the nanoseconds and a count besides: two chats begun within
        // a second ("+" pressed twice) must not share a file.
        static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let at = now();
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Chat { id: format!("{at}-{:04x}-{nanos:08x}{n:x}", std::process::id() & 0xffff), pal: String::new(), title: String::new(), said: Vec::new(), updated: at }
    }

    /// The file of the chat `id`, in the chats' folder: none for an id that is no name there
    /// ([`is_name`]) -- every path made of a chat's id is made here.
    fn path(id: &str) -> Option<PathBuf> {
        is_name(id).then(|| folder().join("chats").join(format!("{id}.json")))
    }

    /// The chat written into its file, whole. **A file there that does not read is set aside first**
    /// ([`Chat::set_aside`]), never written over: to whoever read it there was no such chat, and
    /// what it holds is not in this one.
    pub fn save(&self) -> Result<(), String> {
        let path = Chat::path(&self.id).ok_or_else(|| format!("{} is no chat's id: not kept", named(&self.id)))?;
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) && Chat::load(&self.id).is_none() {
            Chat::set_aside(&self.id, &path)?;
        }
        write(&path, &serde_json::to_string(self).map_err(|e| e.to_string())?)
    }

    /// The chat written into its file as [`Chat::save`] does, **the file dated just after the one it
    /// goes over** -- or when the chat was last changed -- and not now: the settings' link takes the
    /// later of two files, and what another machine has added to that one since is to go over this.
    pub fn save_as_of_then(&self) -> Result<(), String> {
        let path = Chat::path(&self.id).ok_or_else(|| format!("{} is no chat's id: not kept", named(&self.id)))?;
        let before = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        self.save()?;
        let changed = std::time::UNIX_EPOCH + std::time::Duration::from_secs(self.updated);
        let then = before.map_or(changed, |at| at + std::time::Duration::from_millis(1));
        std::fs::File::open(&path).and_then(|f| f.set_modified(then)).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The file of the chat `id`, which does not read (edited by hand, 2026-12-27: the everyday
    /// chat's was then begun anew over it), given a name beside the chats that is none of theirs:
    /// `unread-<when>.<id>`, for the buddy to mend and name `<id>.json` again.
    fn set_aside(id: &str, path: &Path) -> Result<(), String> {
        let mut end = id.len().min(NAME_MOST - 40);
        while !id.is_char_boundary(end) {
            end -= 1;
        }
        let aside = path.with_file_name(format!("unread-{}.{}", now(), &id[..end]));
        std::fs::rename(path, &aside).map_err(|e| format!("{} does not read, and could not be set aside: {e}", path.display()))?;
        log::warn!("a chat's file does not read: set aside as {}, and the chat begun anew", aside.display());
        Ok(())
    }

    /// The chat as its file has it now: another machine may have gone on in it. Only the chat the
    /// file is named for: one that says another id inside is none.
    pub fn load(id: &str) -> Option<Chat> {
        let path = Chat::path(id)?;
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Chat>(&b).ok()).filter(|c| c.id == id)
    }

    /// Whether `other` (the file's) is newer than this: more said in it, or changed later.
    pub fn older_than(&self, other: &Chat) -> bool {
        other.said.len() > self.said.len() || other.updated > self.updated
    }

    /// Taken as its file has it now (`disk`, from [`Chat::load`]) when that is newer -- another
    /// machine went on in it since it was read or written here: to be done before anything is
    /// added to it, a question or its answer, or the whole of it written from here would save
    /// over what that machine added. Whether it was taken.
    pub fn take_newer(&mut self, disk: Option<Chat>) -> bool {
        match disk {
            Some(disk) if self.older_than(&disk) => {
                *self = disk;
                true
            }
            _ => false,
        }
    }

    pub fn forget(&self) {
        if let Some(path) = Chat::path(&self.id) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The chats had with the pal `pal` (none is Spati: `crate::pack::counted`), the most recent first.
pub fn chats_with(pal: &str) -> Vec<Chat> {
    let pal = crate::pack::counted(pal);
    chats().into_iter().filter(|c| crate::pack::counted(&c.pal) == pal).collect()
}

/// Whether what is said is kept out of the log: a private pal's (`crate::pack`).
static PRIVATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_private(private: bool) {
    PRIVATE.store(private, std::sync::atomic::Ordering::Relaxed);
}

pub fn private() -> bool {
    PRIVATE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Words for the log: quoted, or -- for a private pal -- only how many letters there were.
pub fn quoted(text: &str) -> String {
    if private() { format!("({} characters, private)", text.chars().count()) } else { format!("{text:?}") }
}

/// Every chat, the most recent first: each file's whose own id is its name ([`Chat::load`]).
pub fn chats() -> Vec<Chat> {
    let mut all: Vec<Chat> = std::fs::read_dir(folder().join("chats"))
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .filter_map(|e| {
                    let named = e.path().file_stem().and_then(|s| s.to_str()).map(str::to_string)?;
                    std::fs::read(e.path()).ok().and_then(|b| serde_json::from_slice::<Chat>(&b).ok()).filter(|c| c.id == named)
                })
                .collect()
        })
        .unwrap_or_default();
    all.sort_by(|a, b| b.updated.cmp(&a.updated));
    all
}

// --- chats forgotten ---

/// **The conversations deleted by the buddy, as every host knows them again** (2026-12-24):
/// `forgotten/<id>.json` in SpatiPal's folder, which every linked machine shares -- one small file
/// for each chat's id, so that two machines' records of two chats never meet in one file. The host
/// that holds the session when a device says to forget a chat writes it ([`forget_conversation`]);
/// whichever holds the session after -- that one started again, or another -- reads it, and an
/// older device asking in such a chat with all of it, or a copy of it coming back by the settings'
/// link, is not that conversation again (`crate::service`). Kept in the host's memory only, as it
/// was, a host started again or another holding the session took the chat back whole.
///
/// What is kept of a conversation is what tells it from another under the same id -- its first
/// thing said, as a hash ([`first_of`]) --, never the words: the buddy deleted them.
///
/// **A record of each conversation forgotten, besides** ([`Conversation`], the review of the one
/// voice, 2026-12-24): the host and, since 12-24, the device write what they forgot, and the
/// settings' link takes the newer file whole -- for an id forgotten at both ends between two links
/// (the everyday chat) the older end's conversation was lost at both, and the chat came back from
/// a host that still had it. This file, `forgotten/<id>.json`, is still written as before, for the
/// builds of before, which read it alone; it is read as before.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct Forgotten {
    /// Each conversation forgotten under the id, by [`first_of`] its first thing said, the latest
    /// last, [`FORGOTTEN_EACH`] at most: the everyday chat's id is always the same, and each time
    /// it is deleted it is another conversation.
    firsts: Vec<String>,
    /// **When a conversation under the id was last forgotten**, in seconds since 1970: what the
    /// record is trimmed by ([`FORGOTTEN_DAYS`]) -- not its file's time, which a restore from a
    /// backup or a copy makes new (the review of 2026-12-24). None in a record written before: that
    /// one goes by its file's time, as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<u64>,
}

/// **One conversation forgotten, in a file of its own** (the review of the one voice, 2026-12-24):
/// `forgotten/<id>/<first_of>.json`, its name the hash of what it was begun with ([`first_of`]),
/// holding when it was last forgotten. Every end that forgets it writes the same file, and nothing
/// else is in it -- so no end's conversation is lost whichever wrote last, as two in one file were
/// ([`Forgotten`]); the newer of two times is taken, and the later is the one the records are
/// trimmed by. Chosen over a merge as the settings' link takes a file, which would make one kind
/// of file another's to every end of the link (`spatiand-sync` knows nothing of what files hold),
/// and over a file for each end, which would need a name for each end that no other has.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct Conversation {
    at: u64,
}

/// Of one id, the conversations known again ([`Forgotten::firsts`], [`Conversation`]).
const FORGOTTEN_EACH: usize = 8;

/// **What bounds the records**: each is kept this long after its chat was last forgotten (by the
/// time in it, [`Forgotten::at`]; one without, by its file's time, which the settings' link carries
/// with it), and of all of them the newest this many,
/// trimmed whenever a chat is forgotten -- no timer. Why that is safe: what can bring a forgotten
/// chat back once its record has gone is a device that still *shows* it and asks in it -- its file
/// is deleted on every machine the settings' link reaches, a deletion each remembers for good, and a
/// device that reads `Down::Forget` is told at once --, so an older device whose window had it open
/// when it was deleted, three months later; or, of more than 500 chats deleted in three months, the
/// oldest, on such a device.
const FORGOTTEN_DAYS: u64 = 90;
const FORGOTTEN_MOST: usize = 500;

fn forgotten_folder() -> PathBuf {
    folder().join("forgotten")
}

/// **What a forgotten conversation is known again by**: a SHA-256 of the chat's id and its first
/// thing said -- who said it, when, and the words --, in hex. Never the words themselves.
pub fn first_of(id: &str, first: &Said) -> String {
    let mut hash = bssl_crypto::digest::Sha256::new();
    for part in ["spatipal: a conversation forgotten", id, first.role.as_str(), &first.at.to_string(), first.text.as_str()] {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    hash.digest().iter().map(|b| format!("{b:02x}")).collect()
}

/// The conversation of the chat `id` begun with `first` is forgotten: kept in the shared folder
/// for every host ([`Forgotten`]), and the records trimmed ([`FORGOTTEN_DAYS`], [`FORGOTTEN_MOST`]).
pub fn forget_conversation(id: &str, first: &Said) -> Result<(), String> {
    forget_at(&forgotten_folder(), id, first, now(), FORGOTTEN_DAYS, FORGOTTEN_MOST)
}

/// **Whether `chat` is a conversation forgotten** -- by the host that holds the session, or by any
/// other that shares this folder, before or since it last started: of an id forgotten, and begun
/// with what one of those was begun with (or with nothing said at all). One begun anew under the
/// id is another conversation.
pub fn is_forgotten(chat: &Chat) -> bool {
    forgotten_at(&forgotten_folder(), chat)
}

fn forgotten_at(folder: &Path, chat: &Chat) -> bool {
    if !is_name(&chat.id) {
        return false;
    }
    let record = read_forgotten(folder, &chat.id);
    match chat.said.first() {
        None => record.is_some() || !conversations(&folder.join(&chat.id)).is_empty(),
        Some(first) => {
            let known = first_of(&chat.id, first);
            record.is_some_and(|r| r.firsts.contains(&known)) || folder.join(&chat.id).join(format!("{known}.json")).is_file()
        }
    }
}

/// The conversations forgotten in an id's folder ([`Conversation`]), each with when it was last
/// forgotten (its file's time where that cannot be read), newest first -- of the same time, by name.
fn conversations(dir: &Path) -> Vec<(u64, PathBuf)> {
    let mut all: Vec<(u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".json")).is_some_and(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit())))
        .map(|e| {
            let said = std::fs::read(e.path()).ok().and_then(|b| serde_json::from_slice::<Conversation>(&b).ok()).map(|c| c.at).filter(|at| *at > 0);
            (said.unwrap_or_else(|| file_time(&e.path())), e.path())
        })
        .collect();
    all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    all
}

/// A file's time, in seconds since 1970; 0 where it cannot be read.
fn file_time(path: &Path) -> u64 {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)
}

fn read_forgotten(folder: &Path, id: &str) -> Option<Forgotten> {
    if !is_name(id) {
        return None;
    }
    let bytes = std::fs::read(folder.join(format!("{id}.json"))).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn forget_at(folder: &Path, id: &str, first: &Said, now: u64, days: u64, most: usize) -> Result<(), String> {
    if !is_name(id) {
        return Err(format!("{} is no chat's id: not kept", named(id)));
    }
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut record = read_forgotten(folder, id).unwrap_or_default();
    let known = first_of(id, first);
    record.firsts.retain(|f| *f != known);
    record.firsts.push(known.clone());
    let over = record.firsts.len().saturating_sub(FORGOTTEN_EACH);
    record.firsts.drain(..over);
    record.at = Some(now);
    write(&folder.join(format!("{id}.json")), &serde_json::to_string(&record).map_err(|e| e.to_string())?)?;
    // And the conversation in a file of its own ([`Conversation`]), of which the id keeps the last.
    let dir = folder.join(id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    write(&dir.join(format!("{known}.json")), &serde_json::to_string(&Conversation { at: now }).map_err(|e| e.to_string())?)?;
    for (_, older) in conversations(&dir).into_iter().skip(FORGOTTEN_EACH) {
        let _ = std::fs::remove_file(older);
    }
    trim_forgotten(folder, id, now, days, most);
    Ok(())
}

/// The records but `kept`'s older than `days` go, and beyond the newest `most` (`kept` among them).
/// An id's record is its file ([`Forgotten`]) and its folder of conversations ([`Conversation`]),
/// either or both, as old as the last time in either; both go together.
fn trim_forgotten(folder: &Path, kept: &str, now: u64, days: u64, most: usize) {
    let oldest = now.saturating_sub(days * 86_400);
    let mut records: std::collections::BTreeMap<String, u64> = Default::default();
    for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = e.path();
        let at = if path.is_dir() {
            let Some(newest) = conversations(&path).first().map(|(at, _)| *at) else {
                // (Its conversations gone, by the settings' link from an end that trimmed them.)
                let _ = std::fs::remove_dir(&path);
                continue;
            };
            newest
        } else if path.extension().is_some_and(|x| x == "json") {
            let said = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Forgotten>(&b).ok()).and_then(|r| r.at);
            said.unwrap_or_else(|| file_time(&path))
        } else {
            continue;
        };
        let id = if path.is_dir() { path.file_name() } else { path.file_stem() };
        let Some(id) = id.and_then(|s| s.to_str()).filter(|id| *id != kept && is_name(id)) else { continue };
        let was = records.entry(id.to_string()).or_insert(at);
        *was = (*was).max(at);
    }
    let mut others: Vec<(u64, String)> = records.into_iter().map(|(id, at)| (at, id)).collect();
    others.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (i, (at, id)) in others.iter().enumerate() {
        if *at < oldest || i + 1 >= most {
            let _ = std::fs::remove_file(folder.join(format!("{id}.json")));
            let _ = std::fs::remove_dir_all(folder.join(id));
        }
    }
}

// --- reminders ---

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Reminder {
    pub id: u64,
    pub text: String,
    /// When, in seconds since 1970.
    pub due: u64,
    /// Said already (on some machine); a task done, one that does not repeat.
    pub done: bool,
    /// How it comes again, in words ([`repeat_seconds`]): "daily", "weekdays", "weekly",
    /// "hourly", "every 2 hours". Empty: once.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub repeat: String,
    /// **A scheduled task**: what the pal is to do then, in words, as it was told. Empty: a
    /// reminder, which is only said.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub task: String,
    /// A task's state: "" as usual, "needs room" when what it has to do needs a device in the
    /// room and none was (it is done when one comes), "asked" when it waits for the buddy's
    /// answer to a question it left them.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub state: String,
    /// When a task last ran, and what it reported then.
    #[serde(skip_serializing_if = "is_zero")]
    pub last_run: u64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_report: String,
    /// The host doing it now, and since when: a task is one host's at a time.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub claimed_by: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub claimed_at: u64,
    /// How often a task was tried and could not be done since it last was ([`task_failed`]).
    #[serde(skip_serializing_if = "is_zero_32")]
    pub failed: u32,
    /// **Of one that comes again by the day** ([`by_the_day`]): the offset from UTC, in minutes, its
    /// `due` was reckoned by -- the hour it is due at is that hour where the buddy is when it falls
    /// due, as a phone's alarm is ([`due_where`]; the review of round 3B, 2026-12-23). None from a
    /// build before this, or of one that is not by the day: then `due` is the moment, as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<i32>,
    /// **The pal it was set with** (`Settings::pal`; empty, the built-in one): a task is that pal's to
    /// do (2026-12-27). None from a build before this -- which reads the list without it and writes it
    /// anew so: then the chat the task was done in before says whose it is, and with none it is done
    /// as before, by the pal last talked with (`service::Service::do_task`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pal: Option<String>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_zero_32(n: &u32) -> bool {
    *n == 0
}

/// **The number of a new reminder or task**, beside `all` there are: after every one of theirs, and
/// after every task's whose chat is still kept ([`Chat::of_task`]) -- those done go from the list in a
/// week, and a task given the number of one that had gone went on in its chat (2026-12-27).
pub fn next_number(all: &[Reminder]) -> u64 {
    let of_chats = std::fs::read_dir(folder().join("chats")).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.strip_prefix("task-")?.strip_suffix(".json")?.parse::<u64>().ok());
    all.iter().map(|r| r.id).chain(of_chats).max().unwrap_or(0).saturating_add(1)
}

/// A repeat rule in words, as seconds between two times -- `None` for "weekdays", which is a
/// day skipping the weekend, and for what is not a rule.
pub fn repeat_seconds(rule: &str) -> Option<u64> {
    let rule = rule.trim().to_lowercase();
    let unit = |word: &str| match word.trim_end_matches('s') {
        "minute" | "min" => Some(60),
        "hour" => Some(3600),
        "day" => Some(86_400),
        "week" => Some(604_800),
        _ => None,
    };
    match rule.as_str() {
        "hourly" | "every hour" => return Some(3600),
        "daily" | "every day" => return Some(86_400),
        "weekly" | "every week" => return Some(604_800),
        _ => {}
    }
    let mut words = rule.strip_prefix("every ")?.split_whitespace();
    let n: u64 = words.next()?.parse().ok().filter(|n| *n > 0)?;
    Some(n * unit(words.next()?)?)
}

/// Whether `rule` is one a reminder can repeat by.
pub fn repeats(rule: &str) -> bool {
    let rule = rule.trim().to_lowercase();
    rule == "weekdays" || rule == "every weekday" || repeat_seconds(&rule).is_some_and(|s| s >= 60)
}

/// Whether `rule` repeats by the day -- daily, weekdays, weekly, every so many days or weeks --
/// rather than by the hour: then its hour is the buddy's hour where they are ([`due_where`]).
pub fn by_the_day(rule: &str) -> bool {
    let rule = rule.trim().to_lowercase();
    rule == "weekdays" || rule == "every weekday" || repeat_seconds(&rule).is_some_and(|s| s % 86_400 == 0)
}

/// **When `r` is due, where the buddy is** (`zone`, their clock: `crate::time`): of one that comes
/// again by the day, the hour it was reckoned for ([`Reminder::offset`]) as that hour of the zone it
/// falls due in -- a daily reminder at 7 set at +07:00 is said at 7 at +09:00, once the buddy is
/// there, and at 7 again after a change of summer time on the host's own clock. Of any other, its
/// moment.
pub fn due_where(r: &Reminder, zone: crate::time::Zone) -> u64 {
    match r.offset.filter(|_| by_the_day(&r.repeat)) {
        Some(then) => (r.due as i64 + (then as i64 - crate::time::offset_at(r.due, zone) as i64) * 60).max(0) as u64,
        None => r.due,
    }
}

/// `r` falls due at `at` (as [`due_where`] has it) and comes again: its next time, reckoned by the
/// buddy's clock `zone` as it is now; done for good when it does not repeat.
fn come_again(r: &mut Reminder, at: u64, now: u64, zone: crate::time::Zone) {
    match next_time(at, &r.repeat, now, zone) {
        Some(next) => {
            r.due = next;
            r.offset = by_the_day(&r.repeat).then(|| crate::time::offset_at(at, zone));
        }
        None => r.done = true,
    }
}

/// **The first time of something set for `due` that comes again by `rule`**: `due` -- but of the
/// weekdays the first at that hour that is one by the buddy's clock `zone`. ("7 o'clock, weekdays"
/// said on a Friday evening was first said on the Saturday, 2026-12-27.)
pub fn first_time(due: u64, rule: &str, zone: crate::time::Zone) -> u64 {
    let rule = rule.trim().to_lowercase();
    if (rule == "weekdays" || rule == "every weekday") && matches!(crate::time::weekday(due, zone), 0 | 6) {
        // (At that hour of that day: summer time begins and ends on a Sunday.)
        let next = next_time(due, &rule, due, zone).unwrap_or(due);
        let changed = crate::time::offset_at(due, zone) as i64 - crate::time::offset_at(next, zone) as i64;
        return (next as i64 + changed * 60).max(0) as u64;
    }
    due
}

/// The next time after `now` of something due at `due` that repeats by `rule`, the weekdays by the
/// buddy's clock `zone`; `None` if it does not repeat.
pub fn next_time(due: u64, rule: &str, now: u64, zone: crate::time::Zone) -> Option<u64> {
    let rule = rule.trim().to_lowercase();
    if rule == "weekdays" || rule == "every weekday" {
        let mut next = due;
        loop {
            next += 86_400;
            if next > now && !matches!(crate::time::weekday(next, zone), 0 | 6) {
                return Some(next);
            }
        }
    }
    let step = repeat_seconds(&rule).filter(|s| *s >= 60)?;
    let missed = now.saturating_sub(due) / step;
    Some(due + (missed + 1) * step)
}

/// **A task that is due, taken by this host** (`me`): marked as its own, so that of several
/// hosts one does it. One that needs a device in the room is taken only when one is
/// (`present`); one taken -- by another host, or by this one and not done -- is left for a quarter of
/// an hour, or for an hour when it has failed for long ([`left_for`]).
pub fn claim_task(now: u64, me: &str, present: bool, zone: crate::time::Zone) -> Result<Option<Reminder>, String> {
    claim_task_at(&folder().join("reminders.json"), now, me, present, zone)
}

fn claim_task_at(path: &Path, now: u64, me: &str, present: bool, zone: crate::time::Zone) -> Result<Option<Reminder>, String> {
    change_reminders_at(path, |all| {
        let task = all.iter_mut().find(|r| to_claim(r, now, present, zone))?;
        task.claimed_by = me.to_string();
        task.claimed_at = now;
        Some(task.clone())
    })
}

/// Whether `r` is a task due now that a host may take ([`claim_task`]).
fn to_claim(r: &Reminder, now: u64, present: bool, zone: crate::time::Zone) -> bool {
    !r.done && !r.task.is_empty() && due_where(r, zone) <= now && (r.state != "needs room" || present) && (r.claimed_by.is_empty() || now.saturating_sub(r.claimed_at) > left_for(r))
}

/// How often a task that cannot be done is tried a quarter of an hour apart: the buddy is told after
/// the last of them ([`task_failed`]), an hour of it -- a server started again is none of theirs.
const TRIED_SOON: u32 = 4;
/// And how often an hour apart, after that, before this time of it is let go of: for a day.
const TRIED_LATER: u32 = 24;

/// How long a task that is taken is left to who took it, in seconds.
fn left_for(r: &Reminder) -> u64 {
    if r.failed < TRIED_SOON { 900 } else { 3600 }
}

/// When a task that is taken may be taken again ([`claim_task`]).
pub fn taken_until(r: &Reminder) -> u64 {
    r.claimed_at.saturating_add(left_for(r) + 1)
}

/// **A task could not be done**, and `why` (2027-01-01: it was tried every quarter of an hour for days,
/// and nobody was told). It stays taken, and is tried again: a quarter of an hour apart for an hour,
/// an hour apart for a day; then this time of it is over, as not done -- it is due at its next, or done
/// for good. Whether the buddy is to be told now: once, until it has been done again.
pub fn task_failed(id: u64, now: u64, why: &str, zone: crate::time::Zone) -> Result<bool, String> {
    task_failed_at(&folder().join("reminders.json"), id, now, why, zone)
}

fn task_failed_at(path: &Path, id: u64, now: u64, why: &str, zone: crate::time::Zone) -> Result<bool, String> {
    change_reminders_at(path, |all| {
        let Some(task) = all.iter_mut().find(|r| r.id == id) else { return false };
        task.failed = task.failed.saturating_add(1);
        if task.failed >= TRIED_SOON + TRIED_LATER {
            // (Told already; and still taken: one that comes again in a minute is not tried in a minute.)
            task.failed = TRIED_SOON;
            task.state.clear();
            task.last_run = now;
            task.last_report = format!("not done: {why}").chars().take(600).collect();
            let at = due_where(task, zone);
            come_again(task, at, now, zone);
            return false;
        }
        task.failed == TRIED_SOON
    })
}

/// Whether a task is due that a host could take now ([`claim_task`]), taking none.
pub fn task_due(now: u64, present: bool, zone: crate::time::Zone) -> bool {
    reminders().iter().any(|r| to_claim(r, now, present, zone))
}

/// A task's run is over: `report` is what the pal said of it. Unless it `needs_room` (then it
/// stays due, for when a device comes), this time of it is done: it is due at its next, or
/// done for good.
pub fn task_ran(id: u64, now: u64, report: &str, needs_room: bool, asked: bool, zone: crate::time::Zone) -> Result<(), String> {
    task_ran_at(&folder().join("reminders.json"), id, now, report, needs_room, asked, zone)
}

fn task_ran_at(path: &Path, id: u64, now: u64, report: &str, needs_room: bool, asked: bool, zone: crate::time::Zone) -> Result<(), String> {
    change_reminders_at(path, |all| {
        let Some(task) = all.iter_mut().find(|r| r.id == id) else { return };
        task.claimed_by.clear();
        task.claimed_at = 0;
        task.failed = 0;
        if needs_room {
            task.state = "needs room".into();
            return;
        }
        task.state = if asked { "asked".into() } else { String::new() };
        task.last_run = now;
        task.last_report = report.chars().take(600).collect();
        let at = due_where(task, zone);
        come_again(task, at, now, zone);
    })
}

/// A task's run was cut short (the buddy asked something meanwhile): it is nobody's, and due
/// as it was.
pub fn task_let_go(id: u64) {
    let _ = change_reminders(|all| {
        if let Some(task) = all.iter_mut().find(|r| r.id == id) {
            task.claimed_by.clear();
            task.claimed_at = 0;
        }
    });
}

/// The reminders, to read; none when they cannot be.
pub fn reminders() -> Vec<Reminder> {
    read_reminders(&folder().join("reminders.json")).unwrap_or_default()
}

/// The reminders' file, read: none when there is no file yet, and an error -- **not** none --
/// when there is one that cannot be read, so that it is not saved over with what is left of it.
fn read_reminders(path: &Path) -> Result<Vec<Reminder>, String> {
    read_list(path)
}

/// **Something that waits for the buddy** (`waiting.json`): a question the pal asked while they
/// were out of the room (`ask_buddy`), or a report of what was done meanwhile. Kept on the host
/// and shown, each once, to the device they next come to.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Waiting {
    pub id: u64,
    /// When it was put, in seconds since 1970.
    pub at: u64,
    /// "question" or "report".
    pub kind: String,
    /// The chat it belongs to: an answer goes on in it.
    pub chat: String,
    /// The question, or the report.
    pub text: String,
    /// A question's answers to choose from; none for one answered in words only.
    pub choices: Vec<String>,
    /// Whether an answer in the buddy's own words is taken as well as a choice.
    pub free: bool,
    /// The scheduled task that waits for it, if one does.
    pub task: Option<u64>,
}

/// What waits for the buddy, oldest first; none when it cannot be read.
pub fn waiting() -> Vec<Waiting> {
    read_list(&folder().join("waiting.json")).unwrap_or_default()
}

/// Change what waits for the buddy: read, changed, and saved if it changed -- one at a time.
pub fn change_waiting<R>(change: impl FnOnce(&mut Vec<Waiting>) -> R) -> Result<R, String> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _held = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let path = folder().join("waiting.json");
    let mut all: Vec<Waiting> = read_list(&path)?;
    let before = all.clone();
    let result = change(&mut all);
    if all != before {
        write(&path, &serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?)?;
    }
    Ok(result)
}

/// Put something to wait for the buddy; its number.
pub fn wait_for_buddy(mut item: Waiting) -> Result<u64, String> {
    change_waiting(|all| {
        item.id = all.iter().map(|w| w.id).max().unwrap_or(0) + 1;
        item.at = now();
        let id = item.id;
        all.push(item);
        id
    })
}

/// A list kept as JSON: none when there is no file yet, an error when there is one that cannot
/// be read, so that it is not saved over.
fn read_list<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Vec<T>, String> {
    match std::fs::read(path) {
        Ok(bytes) if blank(&bytes) => Ok(Vec::new()),
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{} is not readable ({e}): left as it is", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The reminders that are due at `now`, marked said and saved -- under the reminders' lock, the
/// brain may be setting one -- each as it is to be said, and when the next one is due. Whoever
/// says them calls this: the app on a device, or the host that holds the session.
pub fn take_due(now: u64, zone: crate::time::Zone) -> Result<(Vec<String>, Option<u64>), String> {
    let mut next = None;
    let due = change_reminders(|all| {
        let mut due = Vec::new();
        // Reminders: a task is done, not said (`claim_task`). When, where the buddy is.
        for r in all.iter_mut().filter(|r| !r.done && due_where(r, zone) <= now && r.task.is_empty()) {
            let at = due_where(r, zone);
            // Long overdue -- the room was off -- is still said, as late.
            let late = now - at > 600;
            let line = if late { format!("A reminder I could not give earlier: {}", r.text) } else { format!("Reminder: {}", r.text) };
            // (Its words are in the log unless it was set with a private pal -- or, not known, with one now.)
            match r.pal.as_deref().map_or_else(private, crate::pack::is_private) {
                true => log::info!("a reminder is said ({} characters, private)", line.chars().count()),
                false => log::info!("{line:?}"),
            }
            due.push(line);
            // One that repeats is due at its next time; missed times are not said one by one.
            come_again(r, at, now, zone);
        }
        // A task that is due and not yet done is not waited for by the clock: whoever does it
        // looks when there is reason to.
        next = all.iter().filter(|r| !r.done && (r.task.is_empty() || due_where(r, zone) > now)).map(|r| due_where(r, zone)).min();
        due
    })?;
    Ok((due, next))
}

/// Change the reminders: read, changed by `change`, and saved if it changed anything -- one at a
/// time, from whichever thread (the brain's sets and cancels them, the window's says them).
pub fn change_reminders<R>(change: impl FnOnce(&mut Vec<Reminder>) -> R) -> Result<R, String> {
    change_reminders_at(&folder().join("reminders.json"), change)
}

fn change_reminders_at<R>(path: &Path, change: impl FnOnce(&mut Vec<Reminder>) -> R) -> Result<R, String> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _held = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = read_reminders(path)?;
    let before = all.clone();
    let result = change(&mut all);
    if all != before {
        // Long said, long gone: kept a week for "what did you remind me of".
        let keep: Vec<&Reminder> = all.iter().filter(|r| !r.done || r.due.saturating_add(7 * 86_400) > now()).collect();
        write(path, &serde_json::to_string_pretty(&keep).map_err(|e| e.to_string())?)?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Zone;

    #[test]
    fn a_chat_gone_on_with_elsewhere_is_newer() {
        let said = |n: usize| (0..n).map(|_| Said::default()).collect::<Vec<_>>();
        let here = Chat { id: "x".into(), said: said(2), updated: 100, ..Default::default() };
        assert!(here.older_than(&Chat { said: said(4), updated: 90, ..here.clone() }));
        assert!(here.older_than(&Chat { updated: 101, ..here.clone() }));
        assert!(!here.older_than(&here.clone()));
        // Before a turn is added -- the question, and the answer when it has come -- the newer
        // one is the chat; the same, an older one or no file leave it as it is held.
        let mut held = here.clone();
        assert!(!held.take_newer(None) && !held.take_newer(Some(here.clone())));
        assert!(!held.take_newer(Some(Chat { said: said(1), updated: 50, ..here.clone() })));
        assert!(held.take_newer(Some(Chat { said: said(4), updated: 120, ..here.clone() })));
        assert_eq!((held.said.len(), held.updated), (4, 120));
    }

    #[test]
    fn an_older_build_s_models_stay_in_the_file_when_it_is_saved() {
        // An older SpatiPal on another machine still reads its models from here, and a machine
        // that has not carried them over yet still takes them from here.
        let older = r#"{"on": true, "name": "Pixel", "model": "gemma4:e4b", "large_model": "Ornith-1.5:35b", "spoken": false}"#;
        let mut s: Settings = serde_json::from_str(older).unwrap();
        assert_eq!((s.on, s.name.as_str(), s.spoken), (true, "Pixel", false));
        s.spoken = true;
        let written: serde_json::Value = serde_json::from_str(&serde_json::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(written["model"], "gemma4:e4b");
        assert_eq!(written["large_model"], "Ornith-1.5:35b");
        assert_eq!(written["spoken"], true);
        let ai = spatiand_ai::AiSettings::from_older(None, Some(&written));
        assert_eq!((ai.models.everyday.as_str(), ai.models.larger.as_str()), ("gemma4:e4b", "Ornith-1.5:35b"));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("spatipal-store-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_what_was_changed_is_kept_and_the_rest_of_the_file_is_left() {
        let dir = scratch("settings");
        let path = dir.join("assistant.json");
        // No file: the usual settings, and nothing wrong.
        let (held, wrong) = Settings::read_at(&path);
        assert_eq!((held.clone(), wrong), (Settings::default(), None));
        // Nothing changed: nothing is written.
        assert_eq!(Settings::keep_at(&path, &held, &held).unwrap(), held);
        assert!(!path.exists());
        // Meanwhile another machine named it Nova and switched it on, and a newer build keeps a
        // field of its own.
        std::fs::write(&path, r#"{"on": true, "name": "Nova", "spoken": true, "newer": {"kept": [1, 2]}}"#).unwrap();
        // The mute button, here, on the settings as they were read: only `spoken` goes in.
        let muted = Settings { spoken: false, ..held.clone() };
        let now = Settings::keep_at(&path, &held, &muted).unwrap();
        assert_eq!((now.on, now.name.as_str(), now.spoken), (true, "Nova", false));
        let file: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(file, serde_json::json!({"on": true, "name": "Nova", "spoken": false, "newer": {"kept": [1, 2]}, "built_in": "spati"}));
        // And what is then held is what the file has: the next change undoes nothing of it.
        let named = Settings { persona: "Dry.".into(), ..now.clone() };
        let now = Settings::keep_at(&path, &now, &named).unwrap();
        assert_eq!((now.on, now.name.as_str(), now.spoken, now.persona.as_str()), (true, "Nova", false, "Dry."));
        assert_eq!(now.kept["newer"], serde_json::json!({"kept": [1, 2]}));
        // A field of a kind this build cannot read costs that field alone, and stays in the file.
        std::fs::write(&path, r#"{"on": true, "name": "Nova", "continue_hours": "four"}"#).unwrap();
        let (read, wrong) = Settings::read_at(&path);
        assert_eq!((read.on, read.name.as_str(), read.continue_hours, wrong), (true, "Nova", 4, None));
        Settings::keep_at(&path, &read, &Settings { spoken: false, ..read.clone() }).unwrap();
        let file: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(file, serde_json::json!({"on": true, "name": "Nova", "continue_hours": "four", "spoken": false, "built_in": "spati"}));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_was_pixels_by_itself_is_spatis_and_what_the_buddy_chose_is_kept() {
        let dir = scratch("since-pixel");
        let path = dir.join("assistant.json");
        let usual = Settings::default();
        assert_eq!((usual.name.as_str(), usual.character.as_str()), ("Spati", BUILT_IN));
        assert_eq!(character_path(BUILT_IN), None);
        assert_eq!(characters().first().map(String::as_str), Some(BUILT_IN));
        let written = |text: &str| {
            std::fs::write(&path, text).unwrap();
            Settings::read_at(&path).0
        };
        let who = |s: &Settings| [s.name.clone(), s.persona.clone(), s.character.clone(), s.described.clone()];
        let file = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
        let pixels = |field: &str| PIXEL.iter().find(|(f, _)| *f == field).unwrap().1;
        // Everything written out, as an older build saved it, and never changed: Spati.
        let all = serde_json::json!({"on": true, "name": pixels("name"), "persona": pixels("persona"), "character": "robot", "described": pixels("described"), "spoken": false});
        let read = written(&all.to_string());
        assert_eq!(who(&read), who(&usual));
        assert_eq!((read.on, read.spoken), (true, false));
        assert!(read.kept.is_empty(), "{:?}", read.kept);
        // Reading writes nothing; the first change does, and says whose they are.
        assert_eq!(file(), all);
        let now = Settings::keep_at(&path, &read, &Settings { spoken: true, ..read.clone() }).unwrap();
        assert_eq!(who(&now), who(&usual));
        assert_eq!(file(), serde_json::json!({"on": true, "spoken": true, "built_in": "spati"}));
        // Named Pixel by the buddy after that: it is Pixel.
        let named = Settings::keep_at(&path, &now, &Settings { name: "Pixel".into(), ..now.clone() }).unwrap();
        assert_eq!((named.name.as_str(), named.character.as_str()), ("Pixel", BUILT_IN));
        assert_eq!(Settings::read_at(&path).0, named);
        // The robot chosen on a machine with an older build: the figure in its place, no more.
        let robot = written(r#"{"name": "Pixel", "character": "robot", "built_in": "spati"}"#);
        assert_eq!((robot.name.as_str(), robot.character.as_str()), ("Pixel", BUILT_IN));
        // What the buddy chose of the robot stays theirs.
        let robo = written(&serde_json::json!({"name": "Robo", "persona": "A grumpy old robot.", "character": "robot", "described": pixels("described"), "voice": "alba"}).to_string());
        assert_eq!(who(&robo), ["Robo".to_string(), "A grumpy old robot.".into(), BUILT_IN.into(), usual.described.clone()]);
        assert_eq!(robo.voice, "alba");
        // With a figure of their own it never was the robot: it is who it was, written out or not.
        for kept in [r#"{"character": "hero.vrm"}"#.to_string(), serde_json::json!({"character": "hero.vrm", "name": pixels("name")}).to_string()] {
            let hero = written(&kept);
            assert_eq!(who(&hero), [pixels("name").to_string(), pixels("persona").into(), "hero.vrm".into(), pixels("described").into()]);
            let hero = Settings::keep_at(&path, &hero, &Settings { on: true, ..hero.clone() }).unwrap();
            assert_eq!(hero.name, pixels("name"));
            // And stays so when it is given Spati's figure later: the name is then the buddy's.
            let changed = Settings::keep_at(&path, &hero, &Settings { character: BUILT_IN.into(), ..hero.clone() }).unwrap();
            assert_eq!((changed.name.as_str(), changed.character.as_str()), (pixels("name"), BUILT_IN));
        }
        // A new install: no file, then one with what was changed in it.
        std::fs::remove_file(&path).unwrap();
        Settings::keep_at(&path, &usual, &Settings { on: true, ..usual.clone() }).unwrap();
        assert_eq!(file(), serde_json::json!({"on": true, "built_in": "spati"}));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_settings_file_that_does_not_read_is_never_written_over() {
        let dir = scratch("unreadable");
        let path = dir.join("assistant.json");
        let half = r#"{"on": true, "name": "No"#;
        std::fs::write(&path, half).unwrap();
        let (held, wrong) = Settings::read_at(&path);
        assert_eq!(held, Settings::default());
        assert_eq!(wrong.as_deref(), Some("The settings in assistant.json could not be read."));
        let muted = Settings { spoken: false, ..held.clone() };
        let refused = Settings::keep_at(&path, &held, &muted).unwrap_err();
        assert_eq!(refused, "The settings in assistant.json could not be read. Nothing was saved over them.");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), half);
        // Not a set of fields at all: the same.
        std::fs::write(&path, "[1, 2]").unwrap();
        assert!(Settings::read_at(&path).1.is_some());
        assert!(Settings::keep_at(&path, &held, &muted).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[1, 2]");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// **Every id this code makes is a name in its folder, and nothing with a way out of it is**
    /// (the review of round 3B, 2026-12-23): `chats/<id>.json` was made of whatever id came.
    #[test]
    fn every_id_this_code_makes_is_one_name_and_nothing_with_a_way_out_is() {
        for _ in 0..20 {
            assert!(is_name(&Chat::new().id));
        }
        for task in [0, 1, 42, u64::MAX] {
            assert!(is_name(&Chat::of_task(task)), "{task}");
        }
        // The everyday chat of every pal there can be: the built-in one, and a folder of any name a
        // pal's may have -- the longest of them too.
        let long = "\u{e4}".repeat(122);
        let longest = "x".repeat(NAME_MOST - "main-".len());
        for pal in ["", "  ", "mira", "Mira Rose", "Ünïcødé", "a.b", ".hidden", "tiva-2", "\u{1f388}", "with:colon", "back\\slash", &long, &longest] {
            assert!(crate::pack::is_folder(pal), "{pal:?}");
            assert!(is_name(&crate::topics::main_id(pal)), "{pal:?}");
        }
        // A name with a way out of its folder, or that is no file's at all: refused.
        let over = "x".repeat(NAME_MOST + 1);
        for bad in ["", ".", "..", "../x", "a/b", "/etc", "x/", "x\0y", &over] {
            assert!(!is_name(bad), "{bad:?}");
        }
        for bad in [".", "..", "../x", "a/b", "../../outside", "x\0y", &"x".repeat(NAME_MOST - "main-".len() + 1)] {
            assert!(!crate::pack::is_folder(bad), "{bad:?}");
        }
        assert!(Chat::path("../x").is_none() && Chat::path("..").is_none() && Chat::path("a/b").is_none());
        // (No file is made, read or deleted here: `Chat::path` alone. The service's tests keep, read
        // and forget, in a folder of their own.)
    }

    #[test]
    fn a_chat_saved_as_of_then_is_dated_just_after_the_file_it_goes_over() {
        let chat = Chat { id: format!("dated-{}", std::process::id()), said: vec![Said { role: "user".into(), text: "hello".into(), ..Default::default() }], updated: 1_700_000_000, ..Default::default() };
        let at = |c: &Chat| std::fs::metadata(Chat::path(&c.id).unwrap()).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        // With no file yet, as the chat is.
        chat.save_as_of_then().unwrap();
        assert_eq!(at(&chat) / 1000, 1_700_000_000);
        // Over one there: just after it, whenever that was. (A disk that keeps whole seconds: with it.)
        let file = std::fs::File::open(Chat::path(&chat.id).unwrap()).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_600)).unwrap();
        chat.save_as_of_then().unwrap();
        assert!((1_700_000_600_000..1_700_000_600_050).contains(&at(&chat)), "{}", at(&chat));
        assert_eq!(Chat::load(&chat.id).unwrap().said, chat.said);
        chat.forget();
    }

    #[test]
    fn chats_begun_in_the_same_second_have_their_own_files() {
        let ids: std::collections::HashSet<String> = (0..50).map(|_| Chat::new().id).collect();
        assert_eq!(ids.len(), 50);
    }

    #[test]
    fn a_rule_in_words_says_when_something_comes_again() {
        assert_eq!(repeat_seconds("daily"), Some(86_400));
        assert_eq!(repeat_seconds("Every 2 hours"), Some(7200));
        assert_eq!(repeat_seconds("every 30 minutes"), Some(1800));
        assert_eq!(repeat_seconds("every 0 days"), None);
        assert_eq!(repeat_seconds("sometimes"), None);
        assert!(repeats("weekdays") && repeats("weekly") && !repeats("every 10 seconds") && !repeats(""));
        // The next time after now, however many were missed; nothing for what does not repeat.
        assert_eq!(next_time(1000, "hourly", 1000, Zone::Local), Some(4600));
        assert_eq!(next_time(1000, "hourly", 1000 + 3 * 3600 + 5, Zone::Local), Some(1000 + 4 * 3600));
        assert_eq!(next_time(1000, "", 5000, Zone::Local), None);
        // Weekdays: never a Saturday or a Sunday, and the same time of day.
        let mut at = 1_797_600_000;
        for _ in 0..10 {
            at = next_time(at, "weekdays", at, Zone::Local).unwrap();
            assert!(!matches!(crate::time::weekday(at, Zone::Local), 0 | 6));
            assert_eq!(at % 86_400, 1_797_600_000 % 86_400);
        }
    }

    /// **A reminder by the day is due at its hour where the buddy is** (the review of round 3B,
    /// 2026-12-23): as a phone's alarm, a daily 7 o'clock set at +07:00 is 7 at +09:00 once the buddy
    /// is there, and 7 at +07:00 again when they are back. Others are the moment they were set for.
    #[test]
    fn a_reminder_by_the_day_is_due_at_its_hour_where_the_buddy_is() {
        let (home, away) = (Zone::Offset(420), Zone::Offset(540));
        // 2026-10-28 12:40 UTC: 19:40 at home. "07:00" is 2026-10-29 00:00 UTC.
        let t = 1_793_191_200;
        let seven = crate::time::parse_local("07:00", t, home).unwrap();
        assert_eq!(seven, 1_793_232_000);
        let mut daily = Reminder { id: 1, text: "stretch".into(), due: seven, repeat: "daily".into(), offset: Some(420), ..Default::default() };
        assert_eq!(due_where(&daily, home), seven);
        // Away at +09:00: 07:00 there, two hours sooner by the moment.
        assert_eq!(due_where(&daily, away), seven - 2 * 3600);
        // Said there then, it comes again at 07:00 there the next day...
        let said_at = due_where(&daily, away);
        come_again(&mut daily, said_at, said_at, away);
        assert_eq!((daily.due, daily.offset), (said_at + 86_400, Some(540)));
        let clock = |at: u64, zone: Zone| crate::time::now_line(at, zone).split(' ').nth(2).unwrap_or_default().to_string();
        assert_eq!(clock(due_where(&daily, away), away), "07:00");
        // ...and back home before it, at 07:00 at home.
        assert_eq!(clock(due_where(&daily, home), home), "07:00");
        assert_eq!(due_where(&daily, home), said_at + 86_400 + 2 * 3600);
        // Weekdays, weekly, every two days follow likewise; by the hour, once, or from a build
        // before this (no offset): the moment.
        for (rule, follows) in [("weekdays", true), ("weekly", true), ("every 2 days", true), ("hourly", false), ("every 3 hours", false), ("", false)] {
            let r = Reminder { due: seven, repeat: rule.into(), offset: Some(420), ..Default::default() };
            assert_eq!(due_where(&r, away) != seven, follows, "{rule:?}");
            assert_eq!(by_the_day(rule), follows, "{rule:?}");
        }
        assert_eq!(due_where(&Reminder { due: seven, repeat: "daily".into(), ..Default::default() }, away), seven);
        // The weekdays by the buddy's calendar: 2026-10-31 07:00 at +09:00 is a Saturday there.
        let friday = crate::time::parse_local("2026-10-30 07:00", t, away).unwrap();
        assert_eq!(next_time(friday, "weekdays", friday, away), Some(friday + 3 * 86_400));
    }

    #[test]
    fn a_task_is_one_hosts_at_a_time_and_comes_again_by_its_rule() {
        let dir = std::env::temp_dir().join(format!("spatipal-tasks-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("reminders.json");
        let now = 1_800_000_000;
        let add = |all: &mut Vec<Reminder>| {
            all.push(Reminder { id: 1, text: "post".into(), task: "Look for letters.".into(), due: now - 5, repeat: "daily".into(), ..Default::default() });
            all.push(Reminder { id: 2, text: "tea".into(), due: now - 5, ..Default::default() });
        };
        change_reminders_at(&path, add).unwrap();
        // The first host takes it; the second finds nothing to take, a reminder not being one.
        assert_eq!(claim_task_at(&path, now, "alder", false, Zone::Local).unwrap().map(|t| t.id), Some(1));
        assert_eq!(claim_task_at(&path, now + 60, "birch", false, Zone::Local).unwrap().map(|t| t.id), None);
        // Not done a quarter of an hour on (the host went): it is anybody's again.
        assert_eq!(claim_task_at(&path, now + 901, "birch", false, Zone::Local).unwrap().map(|t| t.id), Some(1));
        // It needed the room: still due, and taken only with somebody in it.
        task_ran_at(&path, 1, now + 902, "", true, false, Zone::Local).unwrap();
        assert_eq!(claim_task_at(&path, now + 903, "birch", false, Zone::Local).unwrap(), None);
        assert_eq!(claim_task_at(&path, now + 903, "birch", true, Zone::Local).unwrap().map(|t| t.id), Some(1));
        // Done: due a day after it was, with what it reported; nobody's.
        task_ran_at(&path, 1, now + 904, "Two letters.", false, false, Zone::Local).unwrap();
        let task = read_reminders(&path).unwrap().into_iter().find(|r| r.id == 1).unwrap();
        assert_eq!((task.due, task.done, task.last_report.as_str(), task.state.as_str(), task.claimed_by.as_str()), (now - 5 + 86_400, false, "Two letters.", "", ""));
        assert_eq!(claim_task_at(&path, now + 905, "alder", true, Zone::Local).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **A task that cannot be done is told of once, and not tried for ever** (2027-01-01).
    #[test]
    fn a_task_that_fails_is_told_once_and_tried_ever_less() {
        let dir = std::env::temp_dir().join(format!("spatipal-failing-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("reminders.json");
        let from = now();
        let all = |path: &Path| read_reminders(path).unwrap();
        // Once, and every minute: each tried as soon as it may be, for three days.
        for (repeat, tries) in [("", 28), ("every 1 minute", 4 + 71)] {
            change_reminders_at(&path, |all| *all = vec![Reminder { id: 1, text: "post".into(), task: "Look for letters.".into(), due: from, repeat: repeat.into(), ..Default::default() }]).unwrap();
            let (mut tried, mut told) = (Vec::new(), Vec::new());
            for now in (from..from + 3 * 86_400).step_by(60) {
                if claim_task_at(&path, now, "alder", true, Zone::Local).unwrap().is_some() {
                    tried.push(now - from);
                    if task_failed_at(&path, 1, now, "no model", Zone::Local).unwrap() {
                        told.push(now - from);
                    }
                }
            }
            // A quarter of an hour apart (looked at each minute: 16), then an hour.
            assert_eq!(tried[..5], [0, 960, 1920, 2880, 2880 + 3660], "{repeat:?}");
            assert_eq!(told, [2880], "{repeat:?}");
            assert!(tried.len() == tries || !repeat.is_empty() && tried.len().abs_diff(tries) <= 2, "{repeat:?}: {} times", tried.len());
            let left = all(&path).remove(0);
            assert_eq!((left.done, left.last_report.as_str()), (repeat.is_empty(), "not done: no model"), "{repeat:?}");
        }
        // Done at last, it is as new: told of again if it fails again.
        task_ran_at(&path, 1, from + 3 * 86_400, "Two letters.", false, false, Zone::Local).unwrap();
        assert_eq!((all(&path)[0].failed, all(&path)[0].claimed_by.as_str()), (0, ""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reminders_that_cannot_be_read_are_not_saved_over() {
        let dir = std::env::temp_dir().join(format!("spatipal-reminders-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("reminders.json");
        let added = |all: &mut Vec<Reminder>| all.push(Reminder { id: 1, text: "call".into(), due: u64::MAX, ..Default::default() });
        // No file yet: there are none, and one is added.
        change_reminders_at(&path, added).unwrap();
        assert_eq!(read_reminders(&path).unwrap().len(), 1);
        // Half a file (a synchronisation under way): refused, and left as it is.
        std::fs::write(&path, "[{\"id\": 1, \"te").unwrap();
        assert!(change_reminders_at(&path, added).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[{\"id\": 1, \"te");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn what_is_kept_is_the_buddy_s_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("spatipal-store-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chat.json");
        // Left readable by an older one, the file and a temporary beside it.
        std::fs::write(&path, "old").unwrap();
        std::fs::write(path.with_extension("part"), "").unwrap();
        for p in [&path, &path.with_extension("part")] {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        write(&path, "new").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn said(role: &str, text: &str, at: u64) -> Said {
        Said { role: role.into(), text: text.into(), at, ..Default::default() }
    }

    /// **A forgotten conversation is known again from its record in the shared folder** -- by the
    /// host that wrote it, and by another holding the session over a copy the settings' link made
    /// (the file as it came, with the other end's time) -- and nothing of its words is in it. One
    /// begun anew under the id is another conversation; the same first words in another chat are
    /// not that chat.
    #[test]
    fn a_forgotten_conversation_is_known_again_from_its_record_and_its_words_are_not_kept() {
        let dir = std::env::temp_dir().join(format!("spatipal-forgotten-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (here, there) = (dir.join("here").join("forgotten"), dir.join("there").join("forgotten"));
        let first = said("user", "plan my trip to Kyoto in April", 1_766_500_000);
        let trip = Chat { id: "1766500000-0a1b-00ff00ff0".into(), said: vec![first.clone(), said("assistant", "Kyoto in April: cherry blossom.", 1_766_500_002)], ..Default::default() };
        assert!(!forgotten_at(&here, &trip));
        forget_at(&here, &trip.id, &first, now(), FORGOTTEN_DAYS, FORGOTTEN_MOST).unwrap();
        // Known again: whole, as an older device asks in it, and as its first words alone.
        assert!(forgotten_at(&here, &trip));
        assert!(forgotten_at(&here, &Chat { said: vec![first.clone()], ..trip.clone() }));
        // Begun anew under its id, another conversation; the same words in another chat, not it.
        let anew = Chat { said: vec![said("user", "what time is it now please", 1_766_500_600)], ..trip.clone() };
        assert!(!forgotten_at(&here, &anew));
        assert!(!forgotten_at(&here, &Chat { id: "1766500000-0a1b-00ff00ff1".into(), ..trip.clone() }));
        // Nothing of what was said in the file: a hash of the first thing said, with the id.
        let file = here.join(format!("{}.json", trip.id));
        let text = std::fs::read_to_string(&file).unwrap();
        for word in ["Kyoto", "trip", "April", "cherry", "plan"] {
            assert!(!text.contains(word), "{word} kept: {text}");
        }
        assert_eq!(serde_json::from_str::<Forgotten>(&text).unwrap().firsts, [first_of(&trip.id, &first)]);
        assert!(first_of(&trip.id, &first).len() == 64 && first_of(&trip.id, &first).chars().all(|c| c.is_ascii_hexdigit()));
        // The very hash the records of before were written with (worked out by hand, 2026-12-29): a
        // conversation forgotten on a machine of before stays forgotten on this one.
        let of_before = Said { role: "user".into(), at: 1766500123, text: "Plan a trip é".into(), ..Said::default() };
        assert_eq!(first_of("1766500000-0a1b-00ff00ff0", &of_before), "ed527c031ebb1643a34446829ab369faa4daafe18698e9422e751f811d9378bb");
        // Another host, its folder a copy the settings' link made: the file as it came, with the
        // other end's time.
        std::fs::create_dir_all(&there).unwrap();
        let copy = there.join(format!("{}.json", trip.id));
        std::fs::write(&copy, std::fs::read(&file).unwrap()).unwrap();
        std::fs::File::options().write(true).open(&copy).unwrap().set_modified(std::fs::metadata(&file).unwrap().modified().unwrap()).unwrap();
        assert!(forgotten_at(&there, &trip) && !forgotten_at(&there, &anew));
        // The conversation begun anew forgotten there in its turn: both are known again, each
        // by what it was begun with.
        forget_at(&there, &trip.id, &anew.said[0], now(), FORGOTTEN_DAYS, FORGOTTEN_MOST).unwrap();
        assert!(forgotten_at(&there, &trip) && forgotten_at(&there, &anew));
        assert!(!forgotten_at(&there, &Chat { said: vec![said("user", "and now the weather", 1_766_501_000)], ..trip.clone() }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **A record is trimmed by the time it says it was last forgotten, not its file's** (the review of
    /// 2026-12-24): a restore from a backup, or a copy, makes the file new, and a record 100 days old
    /// was kept another 90. One written before the time was in it is trimmed by its file's time, as
    /// before.
    #[test]
    fn a_record_of_a_forgotten_chat_is_trimmed_by_its_own_time() {
        let dir = std::env::temp_dir().join(format!("spatipal-forgotten-time-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let now = now();
        let first = |n: u64| said("user", &format!("request {n}"), 1_766_000_000 + n);
        // Forgotten 100 days ago, its file restored today.
        forget_at(&dir, "restored", &first(1), now - 100 * 86_400, 10_000, 1000).unwrap();
        std::fs::File::options().write(true).open(dir.join("restored.json")).unwrap().set_modified(std::time::SystemTime::now()).unwrap();
        // Two of before the time was kept: one whose file is 100 days old, one of today.
        let hash = |n: u64, id: &str| format!("{{\"firsts\":[\"{}\"]}}", first_of(id, &first(n)));
        std::fs::write(dir.join("before-old.json"), hash(2, "before-old")).unwrap();
        std::fs::File::options().write(true).open(dir.join("before-old.json")).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(100 * 86_400)).unwrap();
        std::fs::write(dir.join("before-new.json"), hash(3, "before-new")).unwrap();
        assert!(forgotten_at(&dir, &Chat { id: "before-new".into(), said: vec![first(3)], ..Default::default() }), "a record of before the time is read as before");
        forget_at(&dir, "today", &first(4), now, 90, 500).unwrap();
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        // (Each record is its file and a folder of its conversations, `Conversation`: the restored
        // one's went with it, by the time in them.)
        assert_eq!(left, ["before-new.json", "today", "today.json"], "trimmed by the file's time, not the record's");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **No conversation forgotten is lost whichever end wrote last** (the review of the one voice,
    /// 2026-12-24): the host and, since 12-24, the device each write what they forgot, and the
    /// settings' link takes the newer file whole -- so for an id forgotten at both ends between two
    /// links (the everyday chat), the older end's conversation was lost on both, and that chat came
    /// back from a host that still had it. Two ends linked as the room and a host link them.
    #[test]
    fn a_conversation_forgotten_at_either_end_is_known_at_both_whichever_wrote_last() {
        let dir = std::env::temp_dir().join(format!("spatipal-forgotten-ends-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (host, device) = (dir.join("host"), dir.join("device"));
        let forgotten = |end: &Path| end.join("apps").join("assistant").join("forgotten");
        let link = || {
            let mut a = spatiand_sync::Sync::open(host.join("apps"), host.join("local"));
            let mut b = spatiand_sync::Sync::open(device.join("apps"), device.join("local"));
            let (mut to_b, mut to_a) = (vec![a.hello()], vec![b.hello()]);
            for _ in 0..50 {
                let next_a: Vec<_> = to_b.drain(..).flat_map(|m| b.handle(m)).collect();
                let next_b: Vec<_> = to_a.drain(..).flat_map(|m| a.handle(m)).collect();
                (to_a, to_b) = (next_a, next_b);
                if to_a.is_empty() && to_b.is_empty() {
                    break;
                }
            }
        };
        let id = "1766400000-0a1b-00ff00ff0";
        let chat = |text: &str, at: u64| Chat { id: id.into(), said: vec![said("user", text, at)], ..Default::default() };
        let (one, two, three) = (chat("good morning", 1_766_400_000), chat("what is on today", 1_766_410_000), chat("play some music", 1_766_420_000));
        forget_at(&forgotten(&host), id, &one.said[0], now(), FORGOTTEN_DAYS, FORGOTTEN_MOST).unwrap();
        link();
        assert!(forgotten_at(&forgotten(&device), &one));
        // Each end forgets one more before they are linked again: the host first, the device after.
        forget_at(&forgotten(&host), id, &two.said[0], now(), FORGOTTEN_DAYS, FORGOTTEN_MOST).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        forget_at(&forgotten(&device), id, &three.said[0], now(), FORGOTTEN_DAYS, FORGOTTEN_MOST).unwrap();
        link();
        for (end, name) in [(&host, "host"), (&device, "device")] {
            for (c, which) in [(&one, "first"), (&two, "second"), (&three, "third")] {
                assert!(forgotten_at(&forgotten(end), c), "the {which} conversation is not known at the {name}");
            }
            assert!(!forgotten_at(&forgotten(end), &chat("a new day", 1_766_430_000)));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **The records are bounded** ([`FORGOTTEN_DAYS`], [`FORGOTTEN_MOST`]), trimmed as a chat is
    /// forgotten: one older than the days goes, and beyond the most the oldest go first -- never the
    /// one just written. And of one id, the last [`FORGOTTEN_EACH`] conversations.
    #[test]
    fn the_records_of_forgotten_chats_are_bounded() {
        let dir = std::env::temp_dir().join(format!("spatipal-forgotten-bound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let now = now();
        let first = |n: u64| said("user", &format!("request {n}"), 1_766_000_000 + n);
        // Five forgotten, the oldest 95 days ago, the newest 10: a sixth, at a bound of 90 days and
        // four at most, takes the one past the days and then the oldest left away.
        // (Their times are in them, `Forgotten::at`; the files are of today.)
        for (n, days) in [(1u64, 95u64), (2, 40), (3, 30), (4, 20), (5, 10)] {
            forget_at(&dir, &format!("chat-{n}"), &first(n), now - days * 86_400, 10_000, 1000).unwrap();
        }
        forget_at(&dir, "chat-6", &first(6), now, 90, 4).unwrap();
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["chat-3", "chat-3.json", "chat-4", "chat-4.json", "chat-5", "chat-5.json", "chat-6", "chat-6.json"]);
        // An id forgotten again and again (the everyday chat): its last eight conversations, in its
        // file and in its folder (`Conversation`).
        for n in 0..12 {
            forget_at(&dir, "chat-6", &first(100 + n), now + 1 + n, 90, 4).unwrap();
        }
        let firsts = read_forgotten(&dir, "chat-6").unwrap().firsts;
        assert_eq!(firsts.len(), FORGOTTEN_EACH);
        assert_eq!(firsts.last(), Some(&first_of("chat-6", &first(111))));
        assert!(!firsts.contains(&first_of("chat-6", &first(103))) && firsts.contains(&first_of("chat-6", &first(104))));
        let each: Vec<PathBuf> = conversations(&dir.join("chat-6")).into_iter().map(|(_, path)| path).collect();
        assert_eq!(each.len(), FORGOTTEN_EACH);
        let named = |n: u64| dir.join("chat-6").join(format!("{}.json", first_of("chat-6", &first(n))));
        assert!(each.contains(&named(111)) && each.contains(&named(104)) && !each.contains(&named(103)) && !named(103).exists());
        // Known by its folder alone, as an end of this build knows one written at another: the
        // file of before gone.
        std::fs::remove_file(dir.join("chat-6.json")).unwrap();
        assert!(forgotten_at(&dir, &Chat { id: "chat-6".into(), said: vec![first(111)], ..Default::default() }));
        assert!(!forgotten_at(&dir, &Chat { id: "chat-6".into(), said: vec![first(103)], ..Default::default() }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **A file with nothing in it is no file** (2026-12-27): what a machine whose power went a
    /// moment after a write may leave -- and with one, no reminder could be set or said any more,
    /// and no setting changed, until somebody deleted it.
    #[test]
    fn a_file_with_nothing_in_it_is_taken_for_none() {
        let dir = scratch("blank");
        let path = dir.join("reminders.json");
        std::fs::write(&path, "").unwrap();
        change_reminders_at(&path, |all| all.push(Reminder { id: 1, text: "call".into(), due: u64::MAX, ..Default::default() })).unwrap();
        assert_eq!(read_reminders(&path).unwrap().len(), 1);
        std::fs::write(dir.join("waiting.json"), "\n").unwrap();
        assert_eq!(read_list::<Waiting>(&dir.join("waiting.json")), Ok(Vec::new()));
        let path = dir.join("assistant.json");
        std::fs::write(&path, "").unwrap();
        let (held, wrong) = Settings::read_at(&path);
        assert_eq!((held.clone(), wrong), (Settings::default(), None));
        assert!(!Settings::keep_at(&path, &held, &Settings { spoken: false, ..held.clone() }).unwrap().spoken);
        assert!(!Settings::read_at(&path).0.spoken);
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The characters there are: Spati's own, and the buddy's own figures (`.vrm`, `.glb`) put in
/// `assistant/characters/`.
pub fn characters() -> Vec<String> {
    let mut all = vec![BUILT_IN.to_string()];
    let dir = folder().join("characters");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut own: Vec<String> = entries
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|n| n.to_lowercase().ends_with(".vrm") || n.to_lowercase().ends_with(".glb"))
            .collect();
        own.sort();
        all.extend(own);
    }
    all
}

/// Where a character's file is, for the room to load: none for the built-in one, which the room
/// makes by itself.
pub fn character_path(name: &str) -> Option<PathBuf> {
    // (A name in the settings, which come from every machine: one in that folder, [`is_name`].)
    (name != BUILT_IN && is_name(name)).then(|| folder().join("characters").join(name)).filter(|p| p.is_file())
}
