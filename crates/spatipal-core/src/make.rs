//! **Making a picture, a video or a 3D object** from the buddy's words: `make_picture`,
//! `make_video`, `make_object`.
//!
//! The owner, 2026-12-19: "Add tools to generate image and video. Setting in spatipal", and
//! "Also 3d object".
//!
//! **Who makes it**: hemera, with the model chosen for each kind in SpatiPal's settings
//! (`Settings::picture_model`, `video_model`, `object_model`: a model's name, empty for the
//! first of that kind hemera lists, `none` for off). hemera says what each of its models is
//! (`/v1/models`, `hemera.kind`: `image`, `video`, `3d`).
//!
//! **Where**: on the device the buddy is at. The mind on the host only asks (through the
//! room's link, as for a file); the device's window speaks to hemera itself, as it does for
//! sound, keeps what comes in the buddy's own folders -- `~/Pictures/SpatiPal`,
//! `~/Videos/SpatiPal`, `~/Documents/SpatiPal` -- and shows it.
//!
//! **With nobody at a device** -- a scheduled task run by the host -- the host makes it and
//! keeps it by itself ([`waiting_folder`], this machine's alone, sent nowhere) until the buddy
//! is in the room: then it goes to their device in pieces over the link ([`piece`],
//! [`take_piece`]), is kept there as if made there, and the host's copy is deleted. The owner,
//! 2026-12-20: "if scheduled task run at spatiand-host, then save in host temporarily until
//! user in room".
//!
//! **When**: a picture takes about a minute, a video or an object several. The tool answers
//! at once that it has begun; the window says when it is there, and opens it. A video and an
//! object are jobs of hemera's (`POST`, then its state read until it is done -- see [`wait`]).
//!
//! **From pictures** (`from`: the buddy's, or the pal itself): a picture changed, or made of up
//! to three put together (the picture model is given them to edit); a video that begins with
//! one, and ends with another (`end`); a 3D object of what one shows. A 3D model
//! is always made from a picture: given words alone, a picture is made of them first.
//!
//! **hemera's models are hemera's to manage** (the owner, 2026-12-20: "SpatiPal should not
//! stop model in hemera, hemera manage it's memory"): nothing is stopped or loaded here.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Value};
use spatiand_voice::chat::{tool, ToolCall};
use spatiand_voice::hemera::Hemera;

use crate::tools::{done, Done, Room};

/// How long one picture may take, and a job.
const PICTURE_WAIT: Duration = Duration::from_secs(600);
const JOB_WAIT: Duration = Duration::from_secs(90 * 60);
/// How long one read of a job's state waits for a change (`?wait=`; hemera allows 60 at most).
const LOOK_WAITS: u64 = 30;
/// How long hemera may be away -- the device's network gone, hemera started again -- before a job
/// it was asked for is given up, and how long between two askings of it meanwhile.
const AWAY: Duration = Duration::from_secs(15 * 60);
const AWAY_LOOKS: Duration = Duration::from_secs(5);
/// How much of a file made on the host goes to a device in one message of the link.
pub const PIECE: u64 = 256 << 10;
/// The largest picture of the buddy's a thing is made from.
pub(crate) const LARGEST_FROM: u64 = 24 << 20;

/// What is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Video,
    Object,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Picture, Kind::Video, Kind::Object];

    fn of(name: &str) -> Option<Kind> {
        match name {
            "picture" | "make_picture" => Some(Kind::Picture),
            "video" | "make_video" => Some(Kind::Video),
            "object" | "make_object" => Some(Kind::Object),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Picture => "picture",
            Kind::Video => "video",
            Kind::Object => "object",
        }
    }

    /// What hemera calls a model of it.
    pub fn hemeras(self) -> &'static str {
        match self {
            Kind::Picture => "image",
            Kind::Video => "video",
            Kind::Object => "3d",
        }
    }

    /// As it is said to the buddy.
    pub fn said(self) -> &'static str {
        match self {
            Kind::Picture => "picture",
            Kind::Video => "video",
            Kind::Object => "3D object",
        }
    }

    fn folder(self) -> &'static str {
        match self {
            Kind::Picture => "Pictures/SpatiPal",
            Kind::Video => "Videos/SpatiPal",
            Kind::Object => "Documents/SpatiPal",
        }
    }
}

/// The tools.
pub fn tools() -> Vec<Value> {
    let shape = json!({"type": "string", "enum": ["square", "wide", "tall"], "description": "Left out: as the model makes it."});
    vec![
        tool(
            "make_picture",
            "Make a picture from a description, when the buddy asks for one to be made, drawn or generated; or from pictures of theirs (`from`, up to three): one changed as described, or several put together -- this person in that dress, in that place. A picture of you yourself is always made from how you really look, which words alone would only guess: `from` has one of your own photos first, if you have any, and \"yourself\" for how you look now. It takes about a minute and is shown to them when it is ready: say that you have begun.",
            json!({"prompt": {"type": "string", "description": "What is in the picture, in full: subject, setting, style, light. With `from`: what to change, or how the pictures go together (\"the first picture's person wearing the second picture's dress\")."}, "from": {"type": "array", "items": {"type": "string"}, "description": "Up to three pictures to make it from: paths of the buddy's pictures; one of your own photos (\"photo:base.png\"), if you have any; and \"yourself\" whenever the picture is of you as you look now. Left out: a new picture of something else."}, "shape": shape}),
            &["prompt"],
        ),
        tool(
            "make_video",
            "Make a short video clip, with sound, from a description, when the buddy asks for one; with `from`, a clip that begins with a picture of theirs, and with `end` one that ends with another. It takes some minutes and is shown to them when it is ready: say that you have begun.",
            json!({"prompt": {"type": "string", "description": "What happens in the clip, sound included."}, "from": {"type": "string", "description": "The path of a picture of the buddy's for the clip to begin with, one of your own photos (\"photo:base.png\"), or \"yourself\" for you as you look now. Left out: from the words alone."}, "end": {"type": "string", "description": "The path of a picture for the clip to end with. Left out: it ends as the words say."}, "seconds": {"type": "integer", "description": "Its length, 2 to 10. Left out: 5."}, "shape": shape}),
            &["prompt"],
        ),
        tool(
            "make_object",
            "Make a 3D object (a mesh, as a file) when the buddy asks for one: from a picture of theirs, or from a description, of which a picture is made first. It takes some minutes and they are told when it is ready: say that you have begun.",
            json!({"prompt": {"type": "string", "description": "The one object to make, described. Not needed with `from`."}, "from": {"type": "string", "description": "The path of a picture of the buddy's to make it from."}}),
            &[],
        ),
    ]
}

pub fn is(name: &str) -> bool {
    matches!(name, "make_picture" | "make_video" | "make_object")
}

/// The folder whose photos a thing asked for is made from (`with`, as [`run`] gives it): that of the
/// pal whose turn it is, which need not be the pal open where it is made; `open`, that one, as an older
/// host says none.
pub fn own_of(with: &Value, open: &str) -> PathBuf {
    crate::pack::dir_of(with.get("pal").and_then(Value::as_str).filter(|pal| crate::pack::is_folder(pal)).unwrap_or(open))
}

/// Do one of them for a model: the device the buddy is at is asked to begin.
pub fn run(call: &ToolCall, room: &Room) -> Done {
    let Some(kind) = Kind::of(&call.name) else { return done(format!("There is no tool {:?}.", call.name), None) };
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    let text = |key: &str| args.get(key).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    let from = given(args.get("from"));
    if text("prompt").is_empty() && (kind != Kind::Object || from.is_empty()) {
        return done("That did not work: say what to make, in `prompt`.".to_string(), None);
    }
    let mut with = json!({"pal": room.pal, "kind": kind.name(), "prompt": text("prompt"), "shape": text("shape"), "from": from, "end": text("end"), "seconds": args.get("seconds").and_then(Value::as_u64)});
    // From itself: the room's picture of its figure from the front, as it looks now.
    if from.iter().any(|from| is_itself(from)) || is_itself(&text("end")) {
        let seen = room.ask(json!({"do": "self"}));
        match seen.get("front_png").and_then(Value::as_str) {
            Some(png) => with["from_png"] = json!(png),
            None => return done(format!("That did not work: {}.", seen.get("error").and_then(Value::as_str).unwrap_or("you can be seen only with the buddy in the room")), None),
        }
    }
    let far = room.ask(json!({"do": "make", "with": with}));
    match (far.get("content").and_then(Value::as_str), far.get("error").and_then(Value::as_str)) {
        (Some(begun), _) => done(begun.to_string(), Some(format!("began a {}", kind.said()))),
        (_, Some(why)) => done(format!("That did not work: {why}"), None),
        _ => done(format!("That did not work: there is nobody to make a {} for now.", kind.said()), None),
    }
}

/// The pictures named in `from`: one path, or several.
fn given(from: Option<&Value>) -> Vec<String> {
    let one = |v: &Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    match from {
        Some(Value::Array(many)) => many.iter().filter_map(one).collect(),
        Some(v) => one(v).into_iter().collect(),
        None => Vec::new(),
    }
}

/// Whether `from` says the pal itself, not a file.
fn is_itself(from: &str) -> bool {
    matches!(from.trim().to_lowercase().as_str(), "yourself" | "myself" | "me" | "self")
}

/// hemera's models that make things, each with its kind: for the settings' choice.
pub fn models(hemera: &Hemera) -> Vec<(Kind, String)> {
    listed(hemera).unwrap_or_default().into_iter().map(|(kind, id, _, _)| (kind, id)).collect()
}

/// The same, each with how many pictures it takes to work from (`hemera.parameters`: `image`,
/// `image_2`, `image_3`) and whether a picture to end with (`end_image`). An error where hemera
/// did not say.
fn listed(hemera: &Hemera) -> Result<Vec<(Kind, String, usize, bool)>, String> {
    let listed = hemera.get_json("/v1/models")?;
    let mut found = Vec::new();
    for m in listed.get("data").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default() {
        let (Some(id), Some(kind)) = (m.get("id").and_then(Value::as_str), m.pointer("/hemera/kind").and_then(Value::as_str)) else { continue };
        if let Some(kind) = Kind::ALL.into_iter().find(|k| k.hemeras() == kind) {
            let has = |key: &str| m.pointer(&format!("/hemera/parameters/{key}")).is_some();
            found.push((kind, id.to_string(), TAKEN.iter().take_while(|key| has(key)).count(), has("end_image")));
        }
    }
    Ok(found)
}

/// What hemera calls the pictures a model works from, in their order.
const TAKEN: [&str; 3] = ["image", "image_2", "image_3"];

/// The model for a kind: the one chosen, or the first hemera lists -- the first that takes as
/// many pictures as there are to work from (`pictures`), and one to end with if there is one
/// (`end`). An error where it is turned off, hemera has none, or the one chosen takes fewer.
fn model_for(hemera: &Hemera, kind: Kind, chosen: &str, pictures: usize, end: bool) -> Result<String, String> {
    let fits = |takes: usize, ends: bool| takes >= pictures && (ends || !end);
    let what = match (pictures, end) {
        (0, false) => String::new(),
        (1, false) => " from a picture".to_string(),
        (n, false) => format!(" from {n} pictures"),
        (_, true) => " that ends with a picture given".to_string(),
    };
    if chosen.trim() == "none" {
        return Err(format!("making a {} is turned off in SpatiPal's settings", kind.said()));
    }
    // (Not reached, it is said so: "hemera has no model that makes a picture" sent the buddy, away
    // from home, to its settings; 2026-12-27.)
    let listed = listed(hemera)?;
    match chosen.trim() {
        "" => listed.into_iter().find(|(k, _, takes, ends)| *k == kind && fits(*takes, *ends)).map(|(_, id, _, _)| id).ok_or_else(|| format!("hemera has no model that makes a {}{what}", kind.said())),
        named => match listed.iter().find(|(k, id, _, _)| *k == kind && id == named) {
            Some((_, _, takes, ends)) if !fits(*takes, *ends) => match listed.iter().find(|(k, _, takes, ends)| *k == kind && fits(*takes, *ends)) {
                // The one chosen cannot, and another of hemera's can: that one, for this.
                Some((_, other, _, _)) => {
                    log::info!("make: {named} makes no {}{what}: {other} for this one", kind.said());
                    Ok(other.clone())
                }
                None => Err(format!("{named}, chosen for a {} in SpatiPal's settings, makes none{what}, and hemera has no model that does", kind.said())),
            },
            _ => Ok(named.to_string()),
        },
    }
}

/// A job asked for, read and understood before anything is begun.
#[derive(Clone, Debug)]
pub struct Asked {
    pub kind: Kind,
    prompt: String,
    shape: String,
    seconds: u64,
    /// The pictures it is made from, in the order given: a picture from up to three, a video
    /// from the one it begins with, an object from one.
    from: Vec<PathBuf>,
    /// The picture a video ends with.
    end: Option<PathBuf>,
    /// The models chosen in the settings, for a picture, a video and an object.
    chosen: [String; 3],
    /// Where it is kept: the buddy's own folders, or -- made by the host with nobody at a
    /// device -- the host's, until they come ([`waiting_folder`]).
    waits: bool,
}

impl Asked {
    /// What the model is told at once.
    pub fn begun(&self) -> String {
        let long = match self.kind {
            Kind::Picture => "about a minute",
            _ => "some minutes",
        };
        if self.waits {
            return format!("Begun: the {} takes {long}. Nobody is in the room, so it is kept until the buddy is: then it is put on their device and shown to them. You need do nothing more about it.", self.kind.said());
        }
        if self.kind == Kind::Picture {
            return format!("Begun: the picture takes {long}. It is not there yet, so it cannot be looked at in this turn: the buddy is shown it when it is ready, and you are told then where it is, to look at it with read_file.");
        }
        format!("Begun: the {} takes {long}. The buddy is shown it when it is ready, and told where it is kept; you need do nothing more about it.", self.kind.said())
    }

    /// The same, to be made by the host and kept there until the buddy is in the room.
    pub fn on_the_host(mut self) -> Self {
        self.waits = true;
        self
    }
}

/// Read what the mind asked (`{kind, prompt, shape, seconds, from}`) on this device, with the
/// models its settings choose.
pub fn asked(with: &Value, chosen: [&str; 3]) -> Result<Asked, String> {
    let kind = with.get("kind").and_then(Value::as_str).and_then(Kind::of).ok_or("what to make was not said")?;
    let text = |key: &str| with.get(key).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    let which = |k: Kind| chosen[Kind::ALL.iter().position(|a| *a == k).unwrap()];
    if which(kind) == "none" || (kind == Kind::Object && given(with.get("from")).is_empty() && which(Kind::Picture) == "none") {
        return Err(format!("making a {} is turned off in SpatiPal's settings", if which(kind) == "none" { kind.said() } else { "picture, which an object is made from," }));
    }
    // A picture to work from, by its path -- or the pal itself: the room's picture of it, which
    // came with what was asked, kept with the buddy's pictures.
    let itself = std::cell::OnceCell::new();
    let pictured = |from: &str| -> Result<PathBuf, String> {
        if is_itself(from) {
            return itself
                .get_or_init(|| {
                    let png = with.get("from_png").and_then(Value::as_str).and_then(|coded| base64::engine::general_purpose::STANDARD.decode(coded).ok()).ok_or("the picture of yourself did not come")?;
                    keep(Kind::Picture, &format!("me-{}", crate::store::now()), "png", &png, false)
                })
                .clone();
        }
        // One of the pal's own photos, by its name: in `photos/` of its folder (`own`, which
        // the machine that makes it gives, never the model) -- "photo:", "Photo:" and "photos:"
        // as the file tools take them (`crate::files::own_photo`).
        if let Some(name) = crate::files::own_photo(from) {
            let own = with.get("own").and_then(Value::as_str).map(PathBuf::from).ok_or("you have no photos of your own")?;
            let mine = crate::pack::photos_in(&own);
            return match mine.iter().find(|photo| photo.eq_ignore_ascii_case(name) || std::path::Path::new(photo).file_stem().and_then(|stem| stem.to_str()).is_some_and(|stem| stem.eq_ignore_ascii_case(name))) {
                // (Really in its folder: not a link that leads out of it.)
                Some(photo) if crate::files::really_in(&own.join("photos").join(photo), &own.join("photos")) => Ok(own.join("photos").join(photo)),
                Some(photo) => Err(format!("photo:{photo} is not a picture in your photos folder")),
                None if mine.is_empty() => Err("you have no photos of your own yet: the buddy can give you one, and keep_photo keeps it".to_string()),
                None if name.is_empty() => Err(format!("say which photo: yours are {}", mine.iter().map(|n| format!("photo:{n}")).collect::<Vec<_>>().join(", "))),
                None => Err(format!("you have no photo called {name}; yours are {}", mine.iter().map(|n| format!("photo:{n}")).collect::<Vec<_>>().join(", "))),
            };
        }
        let home = crate::files::home();
        let path = crate::files::place_in(from, &home);
        // (Its own folder is its own: `own`, the machine's word -- as it really is, a link in
        // it to another folder not its own: `crate::files::really_in`.)
        let its_own = with.get("own").and_then(Value::as_str).is_some_and(|own| crate::files::really_in(&path, std::path::Path::new(own)));
        if let (Some(why), false) = (crate::files::kept_from(&path), its_own) {
            return Err(format!("{from} is not for you: {why}"));
        }
        let size = std::fs::metadata(&path).map_err(|_| format!("there is no picture at {from}"))?.len();
        let is_picture = path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["png", "jpg", "jpeg", "webp"].contains(&e.to_lowercase().as_str()));
        if !is_picture || size > LARGEST_FROM {
            return Err(format!("{from} is not a picture to make it from (PNG, JPEG or WebP, up to 24 MB)"));
        }
        Ok(path)
    };
    let named = given(with.get("from"));
    match kind {
        Kind::Picture if named.len() > TAKEN.len() => return Err("a picture is made from three pictures at most".into()),
        Kind::Video if named.len() > 1 => return Err("a video begins with one picture: `from`; the one it ends with is `end`".into()),
        Kind::Object if named.len() > 1 => return Err("a 3D object is made from one picture".into()),
        _ => {}
    }
    let from = named.iter().map(|from| pictured(from)).collect::<Result<Vec<_>, _>>()?;
    let end = match text("end") {
        end if end.is_empty() => None,
        end => Some(pictured(&end)?),
    };
    if text("prompt").is_empty() && from.is_empty() {
        return Err("what to make was not said".into());
    }
    Ok(Asked { kind, prompt: text("prompt"), shape: text("shape"), seconds: with.get("seconds").and_then(Value::as_u64).unwrap_or(5).clamp(2, 10), from, end: end.filter(|_| kind == Kind::Video), chosen: chosen.map(str::to_string), waits: false })
}

/// What was made, on this machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub kind: Kind,
    pub path: PathBuf,
}

impl Made {
    /// Where it is, as the buddy is told: `~/Pictures/SpatiPal/...`.
    pub fn place(&self) -> String {
        let home = crate::files::home();
        match self.path.strip_prefix(&home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => self.path.display().to_string(),
        }
    }
}

/// A name for the file, from what was asked: its first words, and the time.
fn named(prompt: &str, stamp: u64) -> String {
    let words: String = prompt.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { ' ' }).collect();
    let words: Vec<&str> = words.split_whitespace().filter(|w| !matches!(*w, "a" | "an" | "the" | "of")).take(4).collect();
    let words = if words.is_empty() { "made".to_string() } else { words.join("-") };
    format!("{}-{stamp}", words.chars().take(40).collect::<String>())
}

/// Where the host keeps what it made with nobody at a device, until the buddy is in the room:
/// this machine's own (`local/`, which is never sent to another), not the folder every machine
/// shares.
pub fn waiting_folder() -> PathBuf {
    let shared = crate::store::shared();
    shared.parent().unwrap_or(&shared).join("local").join("spatipal-made")
}

fn keep(kind: Kind, name: &str, extension: &str, bytes: &[u8], waits: bool) -> Result<PathBuf, String> {
    // (On the host its kind goes in its name: `picture--red-lantern-17.png`.)
    let (folder, name) = match waits {
        true => (waiting_folder(), format!("{}--{name}", kind.name())),
        false => (crate::files::home().join(kind.folder()), name.to_string()),
    };
    keep_in(&folder, &name, extension, bytes)
}

/// `bytes` kept in `folder` as `name`, or as `name-2` where there is one: **over nothing that is
/// there, and there only when it is whole** (2026-12-27). A task that asks for three pictures begins
/// them in the one second their names have, and they were one file, the last; and one still being
/// written on the host could be given to the device that came at that moment, cut short, and be
/// deleted there.
fn keep_in(folder: &std::path::Path, name: &str, extension: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    use std::io::{ErrorKind, Write};
    std::fs::create_dir_all(folder).map_err(|e| format!("{} could not be made: {e}", folder.display()))?;
    for n in 1..1000 {
        let name = if n == 1 { format!("{name}.{extension}") } else { format!("{name}-{n}.{extension}") };
        let (path, part) = (folder.join(&name), folder.join(format!(".{name}.part")));
        // (The part is the name's while it is written: whoever makes it, has it.)
        let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(&part) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{} could not be written: {e}", path.display())),
        };
        if path.exists() {
            let _ = std::fs::remove_file(&part);
            continue;
        }
        if let Err(e) = file.write_all(bytes).and_then(|_| std::fs::rename(&part, &path)) {
            let _ = std::fs::remove_file(&part);
            return Err(format!("{} could not be written: {e}", path.display()));
        }
        return Ok(path);
    }
    Err(format!("{} has too many of that name", folder.display()))
}

/// The sizes a shape asks for; none where the model's own is used.
fn size(kind: Kind, shape: &str) -> Option<(u32, u32)> {
    match (kind, shape) {
        (Kind::Picture, "square") => Some((1024, 1024)),
        (Kind::Picture, "wide") => Some((1344, 768)),
        (Kind::Picture, "tall") => Some((768, 1344)),
        (Kind::Video, "square") => Some((512, 512)),
        (Kind::Video, "wide") => Some((768, 448)),
        (Kind::Video, "tall") => Some((448, 768)),
        _ => None,
    }
}

/// A picture as hemera takes one in a request: `data:image/png;base64,...`.
fn as_data(path: &std::path::Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let kind = match path.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref() {
        Some("jpg" | "jpeg") => "jpeg",
        Some("webp") => "webp",
        _ => "png",
    };
    Ok(format!("data:image/{kind};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

fn picture(hemera: &Hemera, model: &str, prompt: &str, shape: &str, from: &[PathBuf]) -> Result<Vec<u8>, String> {
    let mut request = json!({"model": model, "prompt": prompt});
    for (key, from) in TAKEN.iter().zip(from) {
        request[*key] = json!(as_data(from)?);
    }
    if let Some((width, height)) = size(Kind::Picture, shape) {
        request["width"] = json!(width);
        request["height"] = json!(height);
    }
    let answer = hemera.post_json("/v1/images/generations", &request, PICTURE_WAIT)?;
    let coded = answer.pointer("/data/0/b64_json").and_then(Value::as_str).ok_or("hemera gave no picture")?;
    base64::engine::general_purpose::STANDARD.decode(coded).map_err(|_| "hemera's picture was not readable".to_string())
}

/// Something of a job's read from hemera, `most` bytes of it at most. **Not reached is not a no**
/// (2026-12-27): a job takes minutes, hemera goes on with it, and one read that failed -- the
/// device's Wi-Fi gone for a moment -- gave it up: the buddy was told that it could not be made,
/// and what was made was fetched by nobody. Asked again until hemera answers, for [`AWAY`]; what
/// hemera answers is its answer: its status, and what came with it.
fn read(hemera: &Hemera, path: &str, timeout: Duration, most: u64) -> Result<(u16, Vec<u8>), String> {
    let began = Instant::now();
    loop {
        let why = match spatiand_voice::hemera::get_bytes_from(&format!("{}{path}", hemera.base()), timeout, most) {
            Ok((status @ 502..=504, _)) => format!("it answered {status}"),
            Ok(answer) => return Ok(answer),
            Err(why) => why,
        };
        if began.elapsed() > AWAY {
            return Err(format!("hemera was asked for it for {} minutes, and {why}", AWAY.as_secs() / 60));
        }
        log::info!("make: a job of hemera's could not be looked at ({why}): asked again");
        std::thread::sleep(AWAY_LOOKS);
    }
}

/// **Wait for a job of hemera's**: its state read with `?wait=30`, which hemera answers as
/// soon as the job's state or progress changes, at once if it is over, and after those
/// seconds with the job as it is if nothing changed -- so this asks again only when there is
/// something new or half a minute has gone, until it is done, has failed, or `JOB_WAIT` is
/// over. (A hemera from before 2026-12-20 knows no `wait` and answers at once: an answer
/// that came in under a second with nothing new is followed by five seconds' rest, so that
/// such a one is not asked without pause.)
fn wait(hemera: &Hemera, at: &str, progress: &dyn Fn(u64)) -> Result<Value, String> {
    let began = Instant::now();
    let mut last = None;
    loop {
        let asked = Instant::now();
        let (code, state) = read(hemera, &format!("{at}?wait={LOOK_WAITS}"), Duration::from_secs(LOOK_WAITS + 30), 16 << 20)?;
        let state: Value = serde_json::from_slice(&state).unwrap_or(Value::Null);
        if code >= 400 {
            let why = state.pointer("/error/message").or_else(|| state.get("error")).and_then(Value::as_str).map(|why| why.chars().take(200).collect());
            return Err(why.unwrap_or_else(|| format!("hemera answered {code}")));
        }
        if !state.is_object() {
            return Err("hemera's answer was not readable".into());
        }
        let status = state.get("status").and_then(Value::as_str).unwrap_or_default().to_string();
        let far = state.get("progress").and_then(Value::as_u64).unwrap_or(0);
        match status.as_str() {
            "completed" => return Ok(state),
            "failed" | "cancelled" | "canceled" => {
                let why = state.pointer("/error/message").or_else(|| state.get("error")).and_then(Value::as_str).unwrap_or("hemera could not make it");
                return Err(why.chars().take(200).collect());
            }
            _ => progress(far),
        }
        if began.elapsed() > JOB_WAIT {
            return Err("it took too long, and was given up".into());
        }
        let now = Some((status, far));
        if now == last && asked.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_secs(5));
        }
        last = now;
    }
}

/// What the host has made and keeps for the buddy ([`waiting_folder`]), oldest first: each
/// file's name, which begins with its kind.
pub fn waiting() -> Vec<String> {
    waiting_in(&waiting_folder())
}

fn waiting_in(folder: &std::path::Path) -> Vec<String> {
    let mut found: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            let meta = entry.metadata().ok()?;
            (meta.is_file() && kind_and_name(&name).is_some()).then(|| (meta.modified().unwrap_or(std::time::UNIX_EPOCH), name))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, name)| name).collect()
}

/// `picture--red-lantern-17.png` is a picture to be kept as `red-lantern-17.png`. None for a
/// name that is not one file's own name, or of no kind.
fn kind_and_name(name: &str) -> Option<(Kind, &str)> {
    let (kind, rest) = name.split_once("--")?;
    let plain = !rest.is_empty() && !rest.starts_with('.') && rest.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    Some((Kind::of(kind)?, rest)).filter(|_| plain)
}

/// **A piece of a file the host keeps**, from `offset`, for the device that asked for it: its
/// bytes, and how long the whole is. None when there is no such file (any more).
pub fn piece(name: &str, offset: u64) -> Option<(Vec<u8>, u64)> {
    piece_from(&waiting_folder(), name, offset)
}

fn piece_from(folder: &std::path::Path, name: &str, offset: u64) -> Option<(Vec<u8>, u64)> {
    use std::io::{Read, Seek, SeekFrom};
    kind_and_name(name)?;
    let mut file = std::fs::File::open(folder.join(name)).ok()?;
    let total = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(offset.min(total))).ok()?;
    let mut bytes = Vec::new();
    file.take(PIECE).read_to_end(&mut bytes).ok()?;
    Some((bytes, total))
}

/// The device has all of it: the host's copy is deleted.
pub fn handed_over(name: &str) {
    if kind_and_name(name).is_some() {
        let _ = std::fs::remove_file(waiting_folder().join(name));
    }
}

/// **A piece taken on the device**: written where the whole will be, beside it as `.part`
/// until the last one. Answers how much of it is here now, and the thing itself once it is
/// whole. A piece that does not follow what is here begins it again from nothing.
pub fn take_piece(name: &str, offset: u64, total: u64, coded: &str) -> Result<(u64, Option<Made>), String> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(coded).map_err(|_| "the piece was not readable".to_string())?;
    take_piece_into(&crate::files::home(), name, offset, total, &bytes)
}

fn take_piece_into(home: &std::path::Path, name: &str, offset: u64, total: u64, bytes: &[u8]) -> Result<(u64, Option<Made>), String> {
    use std::io::Write;
    let (kind, plain) = kind_and_name(name).ok_or("that is no name of a thing made")?;
    let folder = home.join(kind.folder());
    std::fs::create_dir_all(&folder).map_err(|e| format!("{} could not be made: {e}", folder.display()))?;
    let (whole, part) = (folder.join(plain), folder.join(format!(".{plain}.part")));
    let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if offset != have {
        let _ = std::fs::remove_file(&part);
        if offset != 0 {
            return Ok((0, None));
        }
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    file.write_all(bytes).map_err(|e| format!("{}: {e}", part.display()))?;
    let have = offset + bytes.len() as u64;
    if have < total {
        return Ok((have, None));
    }
    std::fs::rename(&part, &whole).map_err(|e| format!("{}: {e}", whole.display()))?;
    Ok((have, Some(Made { kind, path: whole })))
}

fn content(hemera: &Hemera, at: &str) -> Result<Vec<u8>, String> {
    let (status, bytes) = read(hemera, &format!("{at}/content"), Duration::from_secs(600), 1 << 30)?;
    if status != 200 || bytes.is_empty() {
        return Err(format!("hemera did not give what it made ({status})"));
    }
    Ok(bytes)
}

/// What kind of file these bytes are, for its name.
fn extension(bytes: &[u8], or: &'static str) -> &'static str {
    match bytes {
        [b'g', b'l', b'T', b'F', ..] => "glb",
        [b'P', b'K', ..] => "zip",
        [0x89, b'P', b'N', b'G', ..] => "png",
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => "mp4",
        _ => or,
    }
}

/// **Make it**: asked of hemera, waited for, and kept. Slow -- a minute to many: on a thread
/// of its own. `progress` is told how far a job is, in hundredths.
pub fn make(hemera: &Hemera, asked: &Asked, progress: &dyn Fn(u64)) -> Result<Made, String> {
    let stamp = crate::store::now();
    let which = |k: Kind| asked.chosen[Kind::ALL.iter().position(|a| *a == k).unwrap()].as_str();
    let name = named(if asked.prompt.is_empty() { asked.from.first().and_then(|p| p.file_stem()).and_then(|s| s.to_str()).unwrap_or("object") } else { &asked.prompt }, stamp);
    match asked.kind {
        Kind::Picture => {
            let from = &asked.from;
            let bytes = picture(hemera, &model_for(hemera, Kind::Picture, which(Kind::Picture), from.len(), false)?, &asked.prompt, &asked.shape, from)?;
            Ok(Made { kind: Kind::Picture, path: keep(Kind::Picture, &name, extension(&bytes, "png"), &bytes, asked.waits)? })
        }
        Kind::Video => {
            let mut request = json!({"model": model_for(hemera, Kind::Video, which(Kind::Video), asked.from.len(), asked.end.is_some())?, "prompt": asked.prompt, "seconds": asked.seconds});
            // The picture it begins with, if one was given.
            if let Some(from) = asked.from.first() {
                request["image"] = json!(as_data(from)?);
            }
            // And the one it ends with.
            if let Some(end) = &asked.end {
                request["end_image"] = json!(as_data(end)?);
            }
            if let Some((width, height)) = size(Kind::Video, &asked.shape) {
                request["width"] = json!(width);
                request["height"] = json!(height);
            }
            let job = hemera.post_json("/v1/videos", &request, Duration::from_secs(120))?;
            let id = job.get("id").and_then(Value::as_str).ok_or("hemera did not begin the video")?;
            let at = format!("/v1/videos/{id}");
            wait(hemera, &at, progress)?;
            let bytes = content(hemera, &at)?;
            Ok(Made { kind: Kind::Video, path: keep(Kind::Video, &name, extension(&bytes, "mp4"), &bytes, asked.waits)? })
        }
        Kind::Object => {
            let model = model_for(hemera, Kind::Object, which(Kind::Object), 1, false)?;
            // The picture it is made from: the buddy's, or one made of the words -- one
            // object, whole, on a plain ground, which is what these models want.
            let (image, image_name) = match asked.from.first() {
                Some(path) => (std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?, path.file_name().and_then(|n| n.to_str()).unwrap_or("picture.png").to_string()),
                None => {
                    let words = format!("{}. One single object, whole and uncropped, centred, on a plain light grey background, soft even studio light, no shadow, no text.", asked.prompt.trim_end_matches('.'));
                    let bytes = picture(hemera, &model_for(hemera, Kind::Picture, which(Kind::Picture), 0, false)?, &words, "square", &[])?;
                    keep(Kind::Picture, &name, extension(&bytes, "png"), &bytes, asked.waits)?;
                    (bytes, format!("{name}.png"))
                }
            };
            progress(1);
            let boundary = "spatipal-make-7c1d93e0";
            let mut body = Vec::with_capacity(image.len() + 1024);
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n").as_bytes());
            let plain: String = image_name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{plain}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
            body.extend_from_slice(&image);
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            let (status, _, mut answer) = spatiand_voice::hemera::post_to(&format!("{}/v1/3d/generations", hemera.base()), &[("Content-Type".into(), format!("multipart/form-data; boundary={boundary}"))], &body, Duration::from_secs(300))?;
            let mut text = String::new();
            let _ = std::io::Read::read_to_string(&mut std::io::Read::take(&mut answer, 1 << 20), &mut text);
            let job: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let Some(id) = job.get("id").and_then(Value::as_str).filter(|_| (200..300).contains(&status)) else {
                let why = job.pointer("/error/message").or_else(|| job.get("error")).and_then(Value::as_str).unwrap_or("it was refused");
                return Err(format!("hemera did not begin the object ({status}: {})", why.chars().take(160).collect::<String>()));
            };
            let at = format!("/v1/3d/generations/{id}");
            wait(hemera, &at, progress)?;
            let bytes = content(hemera, &at)?;
            Ok(Made { kind: Kind::Object, path: keep(Kind::Object, &name, extension(&bytes, "glb"), &bytes, asked.waits)? })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_asked_is_read_before_anything_is_begun() {
        let all = ["", "", ""];
        let a = asked(&json!({"kind": "video", "prompt": "a kite over dunes", "seconds": 60, "shape": "tall"}), all).unwrap();
        assert_eq!((a.kind, a.seconds, a.shape.as_str()), (Kind::Video, 10, "tall"));
        assert!(a.begun().contains("some minutes"));
        assert!(asked(&json!({"kind": "picture", "prompt": " "}), all).is_err());
        assert!(asked(&json!({"kind": "song", "prompt": "x"}), all).is_err());
        // Turned off in the settings: said so; and an object from words needs a picture made.
        assert!(asked(&json!({"kind": "video", "prompt": "x"}), ["", "none", ""]).unwrap_err().contains("turned off"));
        assert!(asked(&json!({"kind": "object", "prompt": "a teapot"}), ["none", "", ""]).unwrap_err().contains("turned off"));
        assert!(asked(&json!({"kind": "object", "prompt": "a teapot"}), all).is_ok());
        // A picture that is not there, or is no picture, or is not the pal's to read.
        assert!(asked(&json!({"kind": "object", "from": "~/nowhere/teapot.png"}), all).unwrap_err().contains("no picture"));
        // Several pictures: three at most for a picture, one for a video (and one to end with) and an object.
        assert!(asked(&json!({"kind": "picture", "prompt": "together", "from": ["a.png", "b.png", "c.png", "d.png"]}), all).unwrap_err().contains("three pictures at most"));
        assert!(asked(&json!({"kind": "video", "prompt": "moving", "from": ["a.png", "b.png"]}), all).unwrap_err().contains("`end`"));
        assert_eq!(given(Some(&json!(["a.png", " ", "b.png"]))), ["a.png", "b.png"]);
        assert_eq!(given(Some(&json!("a.png"))), ["a.png"]);
        // A pal's own photo, by its name, from the folder the machine gives -- and no other file there.
        let own = std::env::temp_dir().join(format!("spatipal-own-{}", std::process::id()));
        std::fs::create_dir_all(own.join("photos")).unwrap();
        std::fs::write(own.join("photos/Base.png"), b"\x89PNG").unwrap();
        std::fs::write(own.join("pal.json"), b"{}").unwrap();
        assert_eq!(crate::pack::photos_in(&own), ["Base.png"]);
        let a = asked(&json!({"kind": "picture", "prompt": "on a beach", "from": ["photo:base.png"], "own": own.to_str().unwrap()}), all).unwrap();
        assert_eq!(a.from, [own.join("photos/Base.png")]);
        assert!(asked(&json!({"kind": "picture", "prompt": "x", "from": ["photo:../pal.json"], "own": own.to_str().unwrap()}), all).unwrap_err().contains("no photo called"));
        // As the file tools take its name: any case, "photos:" too; the names it has said.
        for from in ["Photo:base", "photos:BASE.png", " photo: base.png"] {
            assert_eq!(asked(&json!({"kind": "picture", "prompt": "x", "from": [from], "own": own.to_str().unwrap()}), all).unwrap().from, [own.join("photos/Base.png")], "{from}");
        }
        assert_eq!(asked(&json!({"kind": "picture", "prompt": "x", "from": ["photo:sea"], "own": own.to_str().unwrap()}), all).unwrap_err(), "you have no photo called sea; yours are photo:Base.png");
        assert!(asked(&json!({"kind": "picture", "prompt": "x", "from": ["photo:"], "own": own.to_str().unwrap()}), all).unwrap_err().starts_with("say which photo"));
        let none = own.join("none");
        std::fs::create_dir_all(&none).unwrap();
        assert!(asked(&json!({"kind": "picture", "prompt": "x", "from": ["photo:base"], "own": none.to_str().unwrap()}), all).unwrap_err().contains("no photos of your own yet"));
        assert!(asked(&json!({"kind": "picture", "prompt": "x", "from": ["photo:base.png"]}), all).unwrap_err().contains("no photos of your own"));
        let _ = std::fs::remove_dir_all(&own);
        assert!(asked(&json!({"kind": "object", "from": "~/.ssh/id_ed25519.png"}), all).unwrap_err().contains("not for you"));
    }

    #[test]
    fn what_the_host_made_goes_to_a_device_in_pieces_and_is_then_the_hosts_no_more() {
        let dir = std::env::temp_dir().join(format!("spatipal-made-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (kept, home) = (dir.join("local/spatipal-made"), dir.join("home"));
        std::fs::create_dir_all(&kept).unwrap();
        // As the host keeps it: its kind in its name.
        let bytes: Vec<u8> = (0..(PIECE * 2 + 1000)).map(|i| (i % 251) as u8).collect();
        let name = "video--kite-over-dunes-17.mp4";
        std::fs::write(kept.join(name), &bytes).unwrap();
        std::fs::write(kept.join("notes.txt"), "not a thing made").unwrap();
        assert_eq!(waiting_in(&kept), [name]);
        // The device takes it piece by piece, saying how much it has.
        let (mut have, mut made, mut pieces) = (0, None, 0);
        while made.is_none() {
            let (piece, total) = piece_from(&kept, name, have).unwrap();
            (have, made) = take_piece_into(&home, name, have, total, &piece).unwrap();
            pieces += 1;
        }
        let made = made.unwrap();
        assert_eq!((pieces, made.kind), (3, Kind::Video));
        assert_eq!(made.path, home.join("Videos/SpatiPal/kite-over-dunes-17.mp4"));
        assert_eq!(std::fs::read(&made.path).unwrap(), bytes);
        assert!(!home.join("Videos/SpatiPal/.kite-over-dunes-17.mp4.part").exists());
        // A piece that does not follow what is here begins again; a name that is a path, or
        // of no kind, is no thing made.
        assert_eq!(take_piece_into(&home, "picture--a.png", 500, 1000, b"xx").unwrap(), (0, None));
        assert!(take_piece_into(&home, "picture--../../x.png", 0, 2, b"xx").is_err());
        assert!(take_piece_into(&home, "song--a.mp3", 0, 2, b"xx").is_err());
        assert!(piece_from(&kept, "picture--../../../etc/passwd", 0).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_is_named_from_the_words_and_by_what_it_is() {
        assert_eq!(named("A red paper lantern on a wooden table, soft light", 17), "red-paper-lantern-on-17");
        assert_eq!(named("猫", 3), "made-3");
        assert_eq!(extension(b"glTF\x02\0\0\0", "bin"), "glb");
        assert_eq!(extension(b"\0\0\0\x20ftypisom", "bin"), "mp4");
        assert_eq!(extension(b"\x89PNG\r\n", "bin"), "png");
        assert_eq!(extension(b"PK\x03\x04", "glb"), "zip");
        assert_eq!(size(Kind::Picture, "wide"), Some((1344, 768)));
        assert_eq!(size(Kind::Picture, ""), None);
        assert_eq!(size(Kind::Object, "wide"), None);
        assert!(is("make_object") && !is("make_move"));
        assert_eq!(tools().len(), 3);
    }

    /// **Against hemera**: a picture is made and kept. It loads hemera's picture model, which
    /// may put its others out: `HEMERA=<address> cargo test -p spatipal-core -- --ignored makes_a_picture`
    #[test]
    #[ignore]
    fn makes_a_picture() {
        let hemera = Hemera::new(&std::env::var("HEMERA").expect("HEMERA"));
        let kinds: Vec<Kind> = models(&hemera).into_iter().map(|(k, _)| k).collect();
        assert!(kinds.contains(&Kind::Picture), "hemera lists no picture model");
        let chosen = std::env::var("PICTURE_MODEL").unwrap_or_default();
        let a = asked(&json!({"kind": "picture", "prompt": "a small blue teapot on a white table"}), [chosen.as_str(), "", ""]).unwrap();
        let made = make(&hemera, &a, &|_| {}).expect("made");
        let bytes = std::fs::read(&made.path).unwrap();
        eprintln!("{} ({} bytes)", made.place(), bytes.len());
        assert!(bytes.starts_with(b"\x89PNG") && made.place().starts_with("~/Pictures/SpatiPal/small-blue-teapot-on-"));
        // And changed: the picture given back to the model with what to change in it.
        let a = asked(&json!({"kind": "picture", "prompt": "make the teapot red", "from": made.path.to_str().unwrap()}), [chosen.as_str(), "", ""]).unwrap();
        let changed = make(&hemera, &a, &|_| {}).expect("changed");
        let again = std::fs::read(&changed.path).unwrap();
        eprintln!("{} ({} bytes)", changed.place(), again.len());
        assert!(again.starts_with(b"\x89PNG") && again != bytes);
        // And made of two: both given to the model.
        let a = asked(&json!({"kind": "picture", "prompt": "the teapot of the first picture standing beside the teapot of the second picture, on one table", "from": [made.path.to_str().unwrap(), changed.path.to_str().unwrap()]}), [chosen.as_str(), "", ""]).unwrap();
        let both = make(&hemera, &a, &|_| {}).expect("made of two");
        eprintln!("{} ({} bytes)", both.place(), std::fs::read(&both.path).unwrap().len());
        if std::env::var_os("KEEP_MADE").is_none() {
            std::fs::remove_file(&both.path).unwrap();
        } else {
            return;
        }
        std::fs::remove_file(&made.path).unwrap();
        std::fs::remove_file(&changed.path).unwrap();
    }

    /// **Two things made at once are two files** (2026-12-27): a task that asks for three pictures
    /// begins them in one second, and their names are their first words and that second: "a red
    /// lantern at dawn", "... at noon", "... at night" were one file, the last one's. And nothing is
    /// given to a device before it is whole.
    #[test]
    fn two_things_of_one_name_are_both_kept() {
        let dir = std::env::temp_dir().join(format!("spatipal-twice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let name = format!("picture--{}", named("A red lantern hanging at dawn", 17));
        assert_eq!(name, format!("picture--{}", named("A red lantern hanging at noon", 17)));
        let first = keep_in(&dir, &name, "png", b"dawn").unwrap();
        let second = keep_in(&dir, &name, "png", b"noon").unwrap();
        assert_eq!((std::fs::read(&first).unwrap(), std::fs::read(&second).unwrap()), (b"dawn".to_vec(), b"noon".to_vec()));
        assert_eq!(waiting_in(&dir).len(), 2, "both are given to the buddy's device");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "and nothing else is left there");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A made-up job server: each request answered by `answer`, given how many came before it and
    /// its path; None: its connection closed with no answer. Its address.
    fn jobs(answer: impl Fn(usize, &str) -> Option<(u16, Vec<u8>)> + Send + 'static) -> Hemera {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut path, mut length) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if path.is_empty() {
                        path = line.split(' ').nth(1).unwrap_or_default().to_string();
                    } else if let Some(said) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = said.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                if let Some((status, body)) = answer(n, &path) {
                    let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = stream.write_all(&body);
                }
            }
        });
        Hemera::new(&at)
    }

    /// **A job is not given up because hemera was not reached once** (2026-12-27): a video takes
    /// minutes, and the Deck's Wi-Fi was gone for a moment of them, or hemera was being started
    /// again: one read of its state that failed, and the buddy was told that it could not be made,
    /// while it was -- and nobody fetched it. What hemera itself says of the job still ends it.
    #[test]
    fn a_job_goes_on_when_hemera_is_not_reached_for_a_moment() {
        let hemera = jobs(|n, path| match (n, path.split('?').next().unwrap()) {
            (0, _) => Some((200, br#"{"status":"in_progress","progress":10}"#.to_vec())),
            (1, _) => None,
            (2, _) => Some((503, br#"{"error":"starting"}"#.to_vec())),
            (4, _) => None,
            (_, "/v1/videos/j1/content") => Some((200, b"\0\0\0\x20ftypisom".to_vec())),
            _ => Some((200, br#"{"status":"completed"}"#.to_vec())),
        });
        assert!(wait(&hemera, "/v1/videos/j1", &|_| {}).is_ok());
        assert_eq!(content(&hemera, "/v1/videos/j1").as_deref(), Ok(&b"\0\0\0\x20ftypisom"[..]));
        let gone = jobs(|_, _| Some((404, br#"{"error":"no such job"}"#.to_vec())));
        assert_eq!(wait(&gone, "/v1/videos/j1", &|_| {}).unwrap_err(), "no such job");
        assert!(content(&gone, "/v1/videos/j1").unwrap_err().contains("404"));
    }

    /// **A hemera that is not reached is said as that** (2026-12-27): "hemera has no model that
    /// makes a picture" was what the buddy was told away from home, and sent them to its settings.
    #[test]
    fn a_hemera_that_is_not_reached_is_not_one_without_a_model() {
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let hemera = Hemera::new(&format!("http://{gone}"));
        for chosen in ["", "a-model"] {
            let why = model_for(&hemera, Kind::Picture, chosen, 1, false).unwrap_err();
            assert!(why.contains("could not be reached"), "{why}");
        }
        let none = jobs(|_, _| Some((200, br#"{"data":[]}"#.to_vec())));
        assert_eq!(model_for(&none, Kind::Video, "", 0, false).unwrap_err(), "hemera has no model that makes a video");
    }
}
