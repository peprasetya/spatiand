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
//! `~/Videos/SpatiPal`, `~/Documents/SpatiPal` -- and shows it. Nothing that large crosses the
//! link. With nobody at a device nothing is made.
//!
//! **When**: a picture takes about a minute, a video or an object several. The tool answers
//! at once that it has begun; the window says when it is there, and opens it. A video and an
//! object are jobs of hemera's (`POST`, then its state read until it is done -- see [`wait`]).
//!
//! A 3D model is made from a picture: `make_object` is given one of the buddy's (`from`), or
//! words, of which a picture is made first.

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
/// How often a job's state is read while it is waited for.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// The largest picture of the buddy's a model is made from.
const LARGEST_FROM: u64 = 24 << 20;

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
            "Make a picture from a description, when the buddy asks for one to be made, drawn or generated. It takes about a minute and is shown to them when it is ready: say that you have begun.",
            json!({"prompt": {"type": "string", "description": "What is in the picture, in full: subject, setting, style, light."}, "shape": shape}),
            &["prompt"],
        ),
        tool(
            "make_video",
            "Make a short video clip, with sound, from a description, when the buddy asks for one. It takes some minutes and is shown to them when it is ready: say that you have begun.",
            json!({"prompt": {"type": "string", "description": "What happens in the clip, sound included."}, "seconds": {"type": "integer", "description": "Its length, 2 to 10. Left out: 5."}, "shape": shape}),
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

/// Do one of them for a model: the device the buddy is at is asked to begin.
pub fn run(call: &ToolCall, room: &Room) -> Done {
    let Some(kind) = Kind::of(&call.name) else { return done(format!("There is no tool {:?}.", call.name), None) };
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    let text = |key: &str| args.get(key).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    if text("prompt").is_empty() && (kind != Kind::Object || text("from").is_empty()) {
        return done("That did not work: say what to make, in `prompt`.".to_string(), None);
    }
    let with = json!({"kind": kind.name(), "prompt": text("prompt"), "shape": text("shape"), "from": text("from"), "seconds": args.get("seconds").and_then(Value::as_u64)});
    let far = room.ask(json!({"do": "make", "with": with}));
    match (far.get("content").and_then(Value::as_str), far.get("error").and_then(Value::as_str)) {
        (Some(begun), _) => done(begun.to_string(), Some(format!("began a {}", kind.said()))),
        (_, Some(why)) => done(format!("That did not work: {why}"), None),
        _ => done(format!("That did not work: a {} is made on the device the buddy is at, and they are at none now.", kind.said()), None),
    }
}

/// hemera's models that make things, each with its kind: for the settings' choice.
pub fn models(hemera: &Hemera) -> Vec<(Kind, String)> {
    let Ok(listed) = hemera.get_json("/v1/models") else { return Vec::new() };
    let mut found = Vec::new();
    for m in listed.get("data").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default() {
        let (Some(id), Some(kind)) = (m.get("id").and_then(Value::as_str), m.pointer("/hemera/kind").and_then(Value::as_str)) else { continue };
        if let Some(kind) = Kind::ALL.into_iter().find(|k| k.hemeras() == kind) {
            found.push((kind, id.to_string()));
        }
    }
    found
}

/// The model for a kind: the one chosen, or the first hemera lists. An error where it is
/// turned off, or hemera has none.
fn model_for(hemera: &Hemera, kind: Kind, chosen: &str) -> Result<String, String> {
    match chosen.trim() {
        "none" => Err(format!("making a {} is turned off in SpatiPal's settings", kind.said())),
        "" => models(hemera).into_iter().find(|(k, _)| *k == kind).map(|(_, id)| id).ok_or_else(|| format!("hemera has no model that makes a {}", kind.said())),
        named => Ok(named.to_string()),
    }
}

/// A job asked for, read and understood before anything is begun.
#[derive(Clone, Debug)]
pub struct Asked {
    pub kind: Kind,
    prompt: String,
    shape: String,
    seconds: u64,
    from: Option<PathBuf>,
    /// The models chosen in the settings, for a picture, a video and an object.
    chosen: [String; 3],
}

impl Asked {
    /// What the model is told at once.
    pub fn begun(&self) -> String {
        let long = match self.kind {
            Kind::Picture => "about a minute",
            _ => "some minutes",
        };
        format!("Begun: the {} takes {long}. The buddy is shown it when it is ready, and told where it is kept; you need do nothing more about it.", self.kind.said())
    }
}

/// Read what the mind asked (`{kind, prompt, shape, seconds, from}`) on this device, with the
/// models its settings choose.
pub fn asked(with: &Value, chosen: [&str; 3]) -> Result<Asked, String> {
    let kind = with.get("kind").and_then(Value::as_str).and_then(Kind::of).ok_or("what to make was not said")?;
    let text = |key: &str| with.get(key).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    let which = |k: Kind| chosen[Kind::ALL.iter().position(|a| *a == k).unwrap()];
    if which(kind) == "none" || (kind == Kind::Object && text("from").is_empty() && which(Kind::Picture) == "none") {
        return Err(format!("making a {} is turned off in SpatiPal's settings", if which(kind) == "none" { kind.said() } else { "picture, which an object is made from," }));
    }
    let from = match text("from") {
        from if from.is_empty() || kind != Kind::Object => None,
        from => {
            let home = crate::files::home();
            let path = crate::files::place_in(&from, &home);
            if let Some(why) = crate::files::kept_from(&path) {
                return Err(format!("{from} is not for you: {why}"));
            }
            let size = std::fs::metadata(&path).map_err(|_| format!("there is no picture at {from}"))?.len();
            let pictured = path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["png", "jpg", "jpeg", "webp"].contains(&e.to_lowercase().as_str()));
            if !pictured || size > LARGEST_FROM {
                return Err(format!("{from} is not a picture a model can be made from (PNG, JPEG or WebP, up to 24 MB)"));
            }
            Some(path)
        }
    };
    if text("prompt").is_empty() && from.is_none() {
        return Err("what to make was not said".into());
    }
    Ok(Asked { kind, prompt: text("prompt"), shape: text("shape"), seconds: with.get("seconds").and_then(Value::as_u64).unwrap_or(5).clamp(2, 10), from, chosen: chosen.map(str::to_string) })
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

fn keep(kind: Kind, name: &str, extension: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let folder = crate::files::home().join(kind.folder());
    std::fs::create_dir_all(&folder).map_err(|e| format!("{} could not be made: {e}", folder.display()))?;
    let path = folder.join(format!("{name}.{extension}"));
    std::fs::write(&path, bytes).map_err(|e| format!("{} could not be written: {e}", path.display()))?;
    Ok(path)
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

fn picture(hemera: &Hemera, model: &str, prompt: &str, shape: &str) -> Result<Vec<u8>, String> {
    let mut request = json!({"model": model, "prompt": prompt});
    if let Some((width, height)) = size(Kind::Picture, shape) {
        request["width"] = json!(width);
        request["height"] = json!(height);
    }
    let answer = hemera.post_json("/v1/images/generations", &request, PICTURE_WAIT)?;
    let coded = answer.pointer("/data/0/b64_json").and_then(Value::as_str).ok_or("hemera gave no picture")?;
    base64::engine::general_purpose::STANDARD.decode(coded).map_err(|_| "hemera's picture was not readable".to_string())
}

/// **Wait for a job of hemera's**: its state read every few seconds until it is done, has
/// failed, or `JOB_WAIT` is over. hemera has no other way to say a job is done -- no read that
/// waits, no events -- so this looks again and again, for as long as this one job runs and no
/// longer. (The proper way is for hemera to offer one; then this is that.)
fn wait(hemera: &Hemera, at: &str, progress: &dyn Fn(u64)) -> Result<Value, String> {
    let began = Instant::now();
    loop {
        let state = hemera.get_json(at)?;
        match state.get("status").and_then(Value::as_str).unwrap_or_default() {
            "completed" => return Ok(state),
            "failed" | "cancelled" | "canceled" => {
                let why = state.pointer("/error/message").or_else(|| state.get("error")).and_then(Value::as_str).unwrap_or("hemera could not make it");
                return Err(why.chars().take(200).collect());
            }
            _ => progress(state.get("progress").and_then(Value::as_u64).unwrap_or(0)),
        }
        if began.elapsed() > JOB_WAIT {
            return Err("it took too long, and was given up".into());
        }
        std::thread::sleep(LOOK_EVERY);
    }
}

fn content(hemera: &Hemera, at: &str) -> Result<Vec<u8>, String> {
    let (status, bytes) = spatiand_voice::hemera::get_bytes_from(&format!("{}{at}/content", hemera.base()), Duration::from_secs(600), 1 << 30)?;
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

/// **Make it**: asked of hemera, waited for, and kept in the buddy's folder. Slow -- a minute
/// to many: on a thread of its own. `progress` is told how far a job is, in hundredths.
///
/// hemera keeps a model it has loaded, and loading one of these puts the models that answer
/// and listen out of it (seen 2026-12-20: after a picture, a video and an object, none of the
/// six it had was loaded). So the models this used are stopped after, made or not, and the
/// caller makes the pal's own ready again (`crate::warm`).
pub fn make(hemera: &Hemera, asked: &Asked, progress: &dyn Fn(u64)) -> Result<Made, String> {
    let used = std::cell::RefCell::new(Vec::new());
    let made = make_with(hemera, asked, progress, &used);
    for model in used.into_inner() {
        let _ = hemera.post_json("/hemera/api/models/stop", &json!({"name": model}), Duration::from_secs(60));
    }
    made
}

fn make_with(hemera: &Hemera, asked: &Asked, progress: &dyn Fn(u64), used: &std::cell::RefCell<Vec<String>>) -> Result<Made, String> {
    let model_for = |hemera: &Hemera, kind: Kind, chosen: &str| {
        let model = model_for(hemera, kind, chosen)?;
        used.borrow_mut().push(model.clone());
        Ok::<String, String>(model)
    };
    let stamp = crate::store::now();
    let which = |k: Kind| asked.chosen[Kind::ALL.iter().position(|a| *a == k).unwrap()].as_str();
    let name = named(if asked.prompt.is_empty() { asked.from.as_ref().and_then(|p| p.file_stem()).and_then(|s| s.to_str()).unwrap_or("object") } else { &asked.prompt }, stamp);
    match asked.kind {
        Kind::Picture => {
            let bytes = picture(hemera, &model_for(hemera, Kind::Picture, which(Kind::Picture))?, &asked.prompt, &asked.shape)?;
            Ok(Made { kind: Kind::Picture, path: keep(Kind::Picture, &name, extension(&bytes, "png"), &bytes)? })
        }
        Kind::Video => {
            let mut request = json!({"model": model_for(hemera, Kind::Video, which(Kind::Video))?, "prompt": asked.prompt, "seconds": asked.seconds});
            if let Some((width, height)) = size(Kind::Video, &asked.shape) {
                request["width"] = json!(width);
                request["height"] = json!(height);
            }
            let job = hemera.post_json("/v1/videos", &request, Duration::from_secs(120))?;
            let id = job.get("id").and_then(Value::as_str).ok_or("hemera did not begin the video")?;
            let at = format!("/v1/videos/{id}");
            wait(hemera, &at, progress)?;
            let bytes = content(hemera, &at)?;
            Ok(Made { kind: Kind::Video, path: keep(Kind::Video, &name, extension(&bytes, "mp4"), &bytes)? })
        }
        Kind::Object => {
            let model = model_for(hemera, Kind::Object, which(Kind::Object))?;
            // The picture it is made from: the buddy's, or one made of the words -- one
            // object, whole, on a plain ground, which is what these models want.
            let (image, image_name) = match &asked.from {
                Some(path) => (std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?, path.file_name().and_then(|n| n.to_str()).unwrap_or("picture.png").to_string()),
                None => {
                    let words = format!("{}. One single object, whole and uncropped, centred, on a plain light grey background, soft even studio light, no shadow, no text.", asked.prompt.trim_end_matches('.'));
                    let bytes = picture(hemera, &model_for(hemera, Kind::Picture, which(Kind::Picture))?, &words, "square")?;
                    keep(Kind::Picture, &name, extension(&bytes, "png"), &bytes)?;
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
            Ok(Made { kind: Kind::Object, path: keep(Kind::Object, &name, extension(&bytes, "glb"), &bytes)? })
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
        assert!(asked(&json!({"kind": "object", "from": "~/.ssh/id_ed25519.png"}), all).unwrap_err().contains("not for you"));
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
        std::fs::remove_file(&made.path).unwrap();
    }
}
