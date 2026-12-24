//! **A file sent with a service's tool** (`crate::mcp`): "Send Andi my plan."
//!
//! A service takes a file only as its bytes in base64, in an argument of a tool or in a field of
//! an item of a list -- Gmail's `attachments[].content`, Drive's `base64Content` -- and a model has
//! a file's path, not its bytes: until 2026-12-24 a mail was sent without the file, or not at all.
//! So **the host fills them in**. What a tool takes is read as its service says it ([`slots`]): a
//! text described as base64 (`contentEncoding`, `format: byte`, its words: "The base64-encoded
//! content of the attachment"), with a place for the file's name and one for its kind beside it
//! where the schema has them. The model is told, in the tool's words and in the field's, that such
//! a field takes a FILE PATH ([`told`], [`offered`]); at the call the host reads the file and puts
//! its bytes there, and its name and kind where the model left them out ([`filled`]). What the
//! model wrote as base64 itself goes as it is ([`a_path`]).
//!
//! **Read as the file tools read** (`crate::files`, `attach_piece`): on the buddy's device through
//! the room's link, else on the host, with the one check of what is kept from the pal (keys,
//! passwords, a browser's files, Spatiand's own folder but the pal's own): a path outside it is
//! refused in words, nothing read. **The most sent in one call** is what the service says where it
//! says it ("The combined size of attachments in the message cannot exceed 25MB"), else
//! [`LARGEST`]; checked before the buddy is asked for a yes, and again when it is done.

use serde_json::{json, Map, Value};

use crate::tools::Room;

/// The most sent in one call where the service says nothing of it: about the largest file a
/// service's answer is kept of (`crate::files::LARGEST_GIVEN`, 24 MiB), in a number that is said
/// plainly.
pub(crate) const LARGEST: u64 = 24_000_000;
/// The most sent in one call whatever the service says: it is held whole, as base64, to be sent.
const CEILING: u64 = 64 << 20;
/// How deep in what a tool takes a field that holds a file is looked for.
const DEEPEST: usize = 4;
/// Names of the field beside it for the file's name, and for its kind, first found first taken.
const NAMES: &[&str] = &["filename", "fileName", "file_name", "name", "title"];
const KINDS: &[&str] = &["mimeType", "mime_type", "contentMimeType", "content_mime_type", "contentType", "content_type", "mediaType", "media_type"];

/// A field of what a tool takes that holds a file's bytes as base64.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Slot {
    /// The way to the object it is a field of, from the arguments: names, and `[]` for each item
    /// of a list. Empty: a field of the arguments themselves.
    pub within: Vec<String>,
    pub field: String,
    /// The fields beside it for the file's name and its kind, where the schema has them.
    pub name: Option<String>,
    pub kind: Option<String>,
}

impl Slot {
    /// As the model is told of it: `attachments[].content`.
    pub(crate) fn said(&self) -> String {
        let mut out = String::new();
        for part in self.within.iter().chain(Some(&self.field)) {
            match part.as_str() {
                "[]" => out.push_str("[]"),
                name if out.is_empty() => out.push_str(name),
                name => out.push_str(&format!(".{name}")),
            }
        }
        out
    }
}

/// What a tool takes of files: where, and the most of them in one call.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Files {
    pub slots: Vec<Slot>,
    pub most: u64,
    /// The most is the service's own word.
    pub theirs: bool,
}

impl Files {
    /// What a tool takes of files, by its service's words `about` and what it takes (`properties`,
    /// made [`crate::offer::sound`]).
    pub(crate) fn of(about: &str, properties: &Value) -> Files {
        let slots = slots(properties);
        let said = if slots.is_empty() { None } else { most_said(about, properties, &slots) };
        Files { most: said.unwrap_or(LARGEST).min(CEILING), theirs: said.is_some(), slots }
    }

    pub(crate) fn none(&self) -> bool {
        self.slots.is_empty()
    }
}

/// A schema as what it is when it may be null as well: `anyOf` of it and null.
fn itself(schema: &Value) -> &Value {
    let is_null = |one: &&Value| one.get("type").and_then(Value::as_str) == Some("null");
    for key in ["anyOf", "oneOf"] {
        if let Some(all) = schema.get(key).and_then(Value::as_array) {
            let mut rest = all.iter().filter(|one| !is_null(one));
            if let (Some(one), None) = (rest.next(), rest.next()) {
                return one;
            }
        }
    }
    schema
}

fn kind_of(schema: &Value) -> Option<&str> {
    match schema.get("type") {
        Some(Value::String(kind)) => Some(kind),
        Some(Value::Array(all)) => all.iter().filter_map(Value::as_str).find(|k| *k != "null"),
        _ => None,
    }
}

fn not_given(schema: &Value) -> bool {
    schema.get("deprecated").and_then(Value::as_bool) == Some(true) || schema.get("readOnly").and_then(Value::as_bool) == Some(true)
}

/// **Whether a field holds a file's bytes as base64**, by what its service says: its
/// `contentEncoding`, the `format` Google writes (`byte`), or its words -- without the names of
/// the fields beside it, which a field's words name ("It's an error to set this and
/// `base64Content`" is Drive's `textContent`). Never one that is no text, a list of values, one
/// that is gone (`deprecated`) or only an answer's (`readOnly`), nor a token, an id or a hash.
fn holds_bytes(key: &str, schema: &Value, beside: &Map<String, Value>) -> bool {
    let schema = itself(schema);
    let encoded = schema.get("contentEncoding").and_then(Value::as_str).is_some_and(|e| e.to_lowercase().starts_with("base64"));
    if !(kind_of(schema) == Some("string") || kind_of(schema).is_none() && encoded) || schema.get("enum").is_some() || not_given(schema) {
        return false;
    }
    let lower = key.to_lowercase();
    if ["token", "cursor", "etag", "id", "ids", "hash", "digest", "signature", "key", "secret", "password"].iter().any(|ends| lower.ends_with(ends)) {
        return false;
    }
    if encoded || schema.get("format").and_then(Value::as_str) == Some("byte") {
        return true;
    }
    let said = schema.get("description").and_then(Value::as_str).unwrap_or_default();
    // (What is in backticks is a name; so is a field's beside it.)
    let plain: String = said.split('`').step_by(2).collect::<Vec<_>>().join(" ");
    let words = plain.split(|c: char| !(c.is_alphanumeric() || c == '-')).filter(|word| *word == key || !beside.contains_key(*word)).collect::<Vec<_>>().join(" ").to_lowercase();
    ["base64", "base-64", "base 64", "attachment data"].iter().any(|says| words.contains(says))
}

/// The field beside one that holds a file for its name or its kind, of the names `names`.
fn beside(properties: &Map<String, Value>, names: &[&str], not: &str) -> Option<String> {
    names.iter().find(|name| **name != not && properties.get(**name).is_some_and(|s| kind_of(itself(s)) == Some("string") && !not_given(itself(s)))).map(|name| name.to_string())
}

/// **The fields of what a tool takes that hold a file** ([`holds_bytes`]): in the arguments
/// themselves, in an object among them, and in each item of a list, [`DEEPEST`] deep.
pub(crate) fn slots(properties: &Value) -> Vec<Slot> {
    fn find(properties: &Map<String, Value>, within: &mut Vec<String>, out: &mut Vec<Slot>) {
        if within.len() > DEEPEST {
            return;
        }
        for (key, schema) in properties {
            if holds_bytes(key, schema, properties) {
                out.push(Slot { within: within.clone(), field: key.clone(), name: beside(properties, NAMES, key), kind: beside(properties, KINDS, key) });
                continue;
            }
            let schema = itself(schema);
            if not_given(schema) {
                continue;
            }
            if let Some(inner) = schema.get("properties").and_then(Value::as_object) {
                within.push(key.clone());
                find(inner, within, out);
                within.pop();
            } else if let Some(inner) = schema.get("items").map(itself).and_then(|items| items.get("properties")).and_then(Value::as_object) {
                within.extend([key.clone(), "[]".to_string()]);
                find(inner, within, out);
                within.truncate(within.len() - 2);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(properties) = properties.as_object() {
        find(properties, &mut Vec::new(), &mut out);
    }
    out
}

/// The schema of what is at `path` (names and `[]`) in `properties`.
fn schema_at<'a>(properties: &'a Value, path: &[String]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    let mut at = itself(properties.get(first)?);
    for part in rest {
        at = itself(if part == "[]" { at.get("items")? } else { at.get("properties")?.get(part)? });
    }
    Some(at)
}

/// **The most a service says it takes in one call**, in bytes: a size in the words of the tool or
/// of the fields on the way to the file ("cannot exceed 25MB", "up to 5 MB", "at most 10 MiB"),
/// or the field's `maxLength` as base64. The least of them; None where it says none.
fn most_said(about: &str, properties: &Value, slots: &[Slot]) -> Option<u64> {
    let mut words = vec![about.to_string()];
    let mut found = Vec::new();
    for slot in slots {
        let path: Vec<String> = slot.within.iter().cloned().chain(Some(slot.field.clone())).collect();
        for n in 1..=path.len() {
            if let Some(said) = schema_at(properties, &path[..n]).and_then(|s| s.get("description")).and_then(Value::as_str) {
                words.push(said.to_string());
            }
        }
        if let Some(longest) = schema_at(properties, &path).and_then(|s| s.get("maxLength")).and_then(Value::as_u64) {
            found.push(longest / 4 * 3);
        }
    }
    found.extend(words.iter().flat_map(|said| sizes_said(said)));
    found.into_iter().filter(|n| *n > 0).min()
}

/// The sizes a text gives as limits: a number and its unit, in a sentence that says it is the
/// most ("exceed", "up to", "at most", "maximum", "limit", "larger than", "no more than").
fn sizes_said(text: &str) -> Vec<u64> {
    const LIMITS: &[&str] = &["exceed", "up to", "at most", "at the most", "maximum", "max ", "limit", "larger than", "bigger than", "more than", "less than", "smaller than"];
    let mut out = Vec::new();
    for sentence in text.replace(". ", "\n").split(['\n', ';']).filter(|s| LIMITS.iter().any(|limit| s.to_lowercase().contains(limit))) {
        // (Its number, then its unit, with a space between or none: "25MB", "5 MiB".)
        let lower = sentence.to_lowercase();
        let chars: Vec<char> = lower.chars().collect();
        let mut at = 0;
        while at < chars.len() {
            if !chars[at].is_ascii_digit() || (at > 0 && (chars[at - 1].is_alphanumeric() || chars[at - 1] == '.')) {
                at += 1;
                continue;
            }
            let from = at;
            while at < chars.len() && (chars[at].is_ascii_digit() || chars[at] == '.' && chars.get(at + 1).is_some_and(char::is_ascii_digit)) {
                at += 1;
            }
            let number: f64 = chars[from..at].iter().collect::<String>().parse().unwrap_or(0.0);
            let rest: String = chars[at..].iter().collect::<String>().trim_start().to_string();
            let unit = rest.split(|c: char| !c.is_alphabetic()).next().unwrap_or_default();
            let times: u64 = match unit {
                "kb" | "kilobytes" => 1_000,
                "kib" => 1 << 10,
                "mb" | "megabytes" => 1_000_000,
                "mib" => 1 << 20,
                "gb" | "gigabytes" => 1_000_000_000,
                "gib" => 1 << 30,
                _ => 0,
            };
            if times > 0 && number > 0.0 {
                out.push((number * times as f64) as u64);
            }
        }
    }
    out
}

/// A size as the model and the buddy are told it.
pub(crate) fn size(n: u64) -> String {
    match n {
        n if n < 10 << 10 => format!("{n} bytes"),
        n if n < 1_000_000 => format!("{} KB", n.div_ceil(1000)),
        n if n % 1_000_000 == 0 => format!("{} MB", n / 1_000_000),
        n => format!("{:.1} MB", n as f64 / 1_000_000.0),
    }
}

/// What the field that holds a file says to the model, in place of its service's words.
fn field_words(slot: &Slot) -> String {
    let beside = match (&slot.name, &slot.kind) {
        (Some(name), Some(kind)) => format!(", its name in {name} and its kind in {kind} if left out"),
        (Some(name), None) => format!(", its name in {name} if left out"),
        (None, Some(kind)) => format!(", its kind in {kind} if left out"),
        (None, None) => String::new(),
    };
    format!("A FILE PATH, as read_file takes it: SpatiPal sends the file's bytes{beside}. Never base64.")
}

/// **What a tool takes, as the model is shown it**: each field that holds a file described as
/// taking a path ([`field_words`]), without what says it is base64 (`format`, `contentEncoding`,
/// its length) -- a server that holds a call to the schema would refuse a path.
pub(crate) fn told(properties: &mut Value, files: &Files) {
    for slot in &files.slots {
        let path: Vec<String> = slot.within.iter().cloned().chain(Some(slot.field.clone())).collect();
        let Some(field) = schema_at_mut(properties, &path) else { continue };
        if let Some(fields) = field.as_object_mut() {
            for gone in ["format", "contentEncoding", "contentMediaType", "maxLength", "minLength"] {
                fields.remove(gone);
            }
            fields.insert("type".into(), json!("string"));
            fields.insert("description".into(), json!(field_words(slot)));
        }
    }
}

fn schema_at_mut<'a>(properties: &'a mut Value, path: &[String]) -> Option<&'a mut Value> {
    fn itself_mut(schema: &mut Value) -> &mut Value {
        let is_null = |one: &Value| one.get("type").and_then(Value::as_str) == Some("null");
        let at = ["anyOf", "oneOf"].into_iter().find(|key| schema.get(*key).and_then(Value::as_array).is_some_and(|all| all.iter().filter(|one| !is_null(one)).count() == 1));
        match at {
            Some(key) => schema[key].as_array_mut().unwrap().iter_mut().find(|one| !is_null(one)).unwrap(),
            None => schema,
        }
    }
    let (first, rest) = path.split_first()?;
    let mut at = itself_mut(properties.get_mut(first)?);
    for part in rest {
        at = itself_mut(if part == "[]" { at.get_mut("items")? } else { at.get_mut("properties")?.get_mut(part)? });
    }
    Some(at)
}

/// The sentence the tool's words end with: how a file is sent with it.
fn sentence(files: &Files) -> String {
    let fields: Vec<String> = files.slots.iter().map(Slot::said).collect();
    format!(" To send a file, give its path in {} ({} at most): SpatiPal reads and sends it.", fields.join(" or "), size(files.most))
}

/// **The tool as it is offered, telling of its files**: its words end with how a file is sent
/// ([`sentence`]), and a big service's, offered in few words (`crate::offer`), has the field that
/// holds the file offered by its name -- named only among the rest, in `more`, the model was not
/// told that it takes a path, nor how its items are written.
pub(crate) fn offered(tool: &mut Value, files: &Files) {
    if files.none() {
        return;
    }
    let Some(function) = tool.get_mut("function") else { return };
    if let Some(Value::String(words)) = function.get_mut("description") {
        // (A big service's words are its first sentence, without its full stop.)
        if !words.trim_end().ends_with(['.', '!', '?', ':', '\u{2026}']) {
            words.push('.');
        }
        words.push_str(&sentence(files));
    }
    let Some(takes) = function.pointer_mut("/parameters/properties").and_then(Value::as_object_mut) else { return };
    for slot in &files.slots {
        let path: Vec<String> = slot.within.iter().cloned().chain(Some(slot.field.clone())).collect();
        let top = &path[0];
        if takes.contains_key(top) {
            continue;
        }
        takes.insert(top.clone(), shape(&path[1..]));
        // (And no more among the rest.)
        let left: Option<Vec<String>> = takes.get(crate::offer::MORE).and_then(|m| m["description"].as_str()).map(|rest| rest.strip_prefix("Also ").unwrap_or(rest).split(", ").filter(|name| name != top).map(str::to_string).collect());
        match left {
            Some(names) if names.is_empty() => {
                takes.remove(crate::offer::MORE);
            }
            Some(names) => takes[crate::offer::MORE]["description"] = json!(format!("Also {}", names.join(", "))),
            None => {}
        }
    }
}

/// What the way to a file's field takes, with nothing else in it: a list of objects that each
/// hold the file, or the field itself -- in as few words as tell it: the tool's own say how
/// (every tool offered is read with every request).
fn shape(path: &[String]) -> Value {
    match path.split_first() {
        None => json!({"type": "string", "description": "A FILE PATH"}),
        Some((first, rest)) if first == "[]" => json!({"type": "array", "items": shape(rest)}),
        Some((first, rest)) => json!({"type": "object", "properties": {first: shape(rest)}, "required": [first]}),
    }
}

/// Every place in `value` that `within` leads to (an object a slot's field is in). `made`: a list
/// that is no list, or an item that is a text, is made what the schema has (the model wrote
/// `"attachments": "~/plan.pdf"`, or a list of paths).
fn each_place(value: &mut Value, within: &[String], field: &str, made: bool, f: &mut dyn FnMut(&mut Map<String, Value>)) {
    match within.split_first() {
        None => {
            if made {
                if let Value::String(path) = value {
                    *value = json!({field: path.clone()});
                }
            }
            if let Value::Object(fields) = value {
                f(fields);
            }
        }
        Some((first, rest)) if first == "[]" => {
            if made && (value.is_string() || value.is_object()) {
                *value = Value::Array(vec![value.take()]);
            }
            if let Value::Array(all) = value {
                all.iter_mut().for_each(|one| each_place(one, rest, field, made, f));
            }
        }
        Some((first, rest)) => {
            if let Some(next) = value.get_mut(first.as_str()) {
                each_place(next, rest, field, made, f);
            }
        }
    }
}

/// **What the model wrote made what the tool takes**, where it wrote a path in another shape: a
/// list of paths, or one path, for a list of objects that each hold one.
pub(crate) fn shaped(arguments: &mut Value, files: &Files) {
    for slot in &files.slots {
        each_place(arguments, &slot.within, &slot.field, true, &mut |_| {});
    }
}

/// **Whether what the model wrote in a file's field is a path**, not base64 it wrote itself: one
/// line, and either with what no base64 has in it (a `.`, a space, `~`) or short -- 255
/// characters at most, not ending as padded base64 does (`=`). A `data:` address is base64.
pub(crate) fn a_path(text: &str) -> bool {
    let text = text.trim();
    let base64 = |c: char| c.is_ascii_alphanumeric() || "+/=-_".contains(c);
    !text.is_empty() && !text.contains('\n') && text.len() <= 4096 && !text.starts_with("data:") && (!text.chars().all(base64) || text.len() < 256 && !text.ends_with('='))
}

/// The paths given in `arguments`, each where it is, by slot.
fn paths(arguments: &mut Value, files: &Files) -> Vec<String> {
    let mut out = Vec::new();
    for slot in &files.slots {
        each_place(arguments, &slot.within, &slot.field, false, &mut |fields| {
            if let Some(path) = fields.get(&slot.field).and_then(Value::as_str).filter(|p| a_path(p)) {
                out.push(path.to_string());
            }
        });
    }
    out
}

/// **Whether the call gives a file by its path**: such a call sends something of the buddy's out
/// of the house, whatever its service says its tool does -- one that "only reads" (`readOnlyHint`)
/// and takes a file is asked a yes for as any that changes something (`crate::mcp`).
pub(crate) fn gives_a_file(arguments: &Value, files: &Files) -> bool {
    !files.none() && !paths(&mut arguments.clone(), files).is_empty()
}

/// Why a call sends more than its service takes, or [`LARGEST`].
fn too_large(said: &str, total: u64, files: &Files, service: &str) -> String {
    let whose = if files.theirs { format!("{service} takes {} at the most in one call, as it says", size(files.most)) } else { format!("a service is sent {} at the most in one call", size(files.most)) };
    format!("{said} is {}, and {whose}. Tell the buddy; do not send it another way unasked", size(total))
}

/// **Before the buddy is asked for a yes**: every path given is a file that may be read, and all
/// of them are no more than the most. Nothing is read but what they are.
pub(crate) fn look(arguments: &Value, files: &Files, room: &Room, service: &str) -> Result<(), String> {
    let mut arguments = arguments.clone();
    let mut total = 0;
    for path in paths(&mut arguments, files) {
        let one = crate::files::attached(room, &path, files.most, true)?;
        total += one.total;
        if total > files.most {
            return Err(too_large(&one.said, total, files, service));
        }
    }
    Ok(())
}

/// The call's arguments as the buddy is shown them when it waits for their yes: a list of
/// objects that each hold only a path, as the paths.
pub(crate) fn shown(arguments: &Value, files: &Files) -> Value {
    let mut out = arguments.clone();
    for slot in files.slots.iter().filter(|s| s.within.len() == 2 && s.within[1] == "[]") {
        if let Some(Value::Array(all)) = out.get_mut(&slot.within[0]) {
            for one in all.iter_mut() {
                let only = one.as_object().filter(|o| o.len() == 1).and_then(|o| o.get(&slot.field)).and_then(Value::as_str).filter(|p| a_path(p)).map(str::to_string);
                if let Some(path) = only {
                    *one = json!(path);
                }
            }
        }
    }
    out
}

/// **The call's arguments with each file in them**: every path read, its bytes put in its field as
/// base64, and its name and kind where the schema has places for them and the model gave none.
pub(crate) fn filled(arguments: &mut Value, files: &Files, room: &Room, service: &str) -> Result<(), String> {
    use base64::Engine;
    let mut total = 0;
    let mut failed = None;
    for slot in &files.slots {
        each_place(arguments, &slot.within, &slot.field, false, &mut |fields| {
            if failed.is_some() {
                return;
            }
            let Some(path) = fields.get(&slot.field).and_then(Value::as_str).filter(|p| a_path(p)).map(str::to_string) else { return };
            let one = match crate::files::attached(room, &path, files.most.saturating_sub(total), false) {
                Ok(one) => one,
                Err(why) => return failed = Some(why),
            };
            total += one.total;
            if total > files.most || one.bytes.len() as u64 != one.total {
                return failed = Some(too_large(&one.said, total, files, service));
            }
            let kind = crate::mcp::kind_of(&one.kind, &one.bytes);
            fields.insert(slot.field.clone(), json!(base64::engine::general_purpose::STANDARD.encode(&one.bytes)));
            let empty = |fields: &Map<String, Value>, name: &str| fields.get(name).is_none_or(|v| v.is_null() || v.as_str().is_some_and(|t| t.trim().is_empty()));
            if let Some(name) = slot.name.as_ref().filter(|n| empty(fields, n)) {
                fields.insert(name.clone(), json!(one.name));
            }
            if let Some(field) = slot.kind.as_ref().filter(|n| empty(fields, n)) {
                fields.insert(field.clone(), json!(kind));
            }
        });
    }
    match failed {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn google(service: &str, tool: &str) -> (String, Value) {
        let lists: Value = serde_json::from_str(crate::offer::GOOGLE).unwrap();
        let t = lists[service].as_array().unwrap().iter().find(|t| t["name"] == tool).unwrap();
        (t["description"].as_str().unwrap().to_string(), crate::offer::sound(&t["inputSchema"])["properties"].clone())
    }

    /// Gmail's and Drive's real tools (as they listed them on 2026-12-22): the fields that hold a
    /// file are found, each with its name and kind beside it, and nothing else of their 48 tools is.
    #[test]
    fn the_fields_that_hold_a_file_are_found_in_googles_own_tools_and_no_others() {
        let lists: Value = serde_json::from_str(crate::offer::GOOGLE).unwrap();
        let mut found = Vec::new();
        for service in ["gmail", "drive"] {
            for t in lists[service].as_array().unwrap() {
                let files = Files::of(t["description"].as_str().unwrap(), &crate::offer::sound(&t["inputSchema"])["properties"]);
                for slot in &files.slots {
                    found.push(format!("{service}.{}: {} name {:?} kind {:?}, {}", t["name"].as_str().unwrap(), slot.said(), slot.name, slot.kind, size(files.most)));
                }
            }
        }
        let attachment = |tool: &str| format!("gmail.{tool}: attachments[].content name Some(\"filename\") kind Some(\"mimeType\"), 25 MB");
        assert_eq!(found, [
            attachment("create_draft"),
            attachment("update_draft"),
            attachment("send_message"),
            attachment("reply"),
            attachment("forward"),
            "drive.create_file: base64Content name Some(\"title\") kind Some(\"contentMimeType\"), 24 MB".to_string(),
            "drive.upload_file_revision: base64Content name None kind Some(\"contentMimeType\"), 24 MB".to_string(),
        ]);
        // Gmail's says its limit (25MB); Drive's none, so the plain one.
        let (about, properties) = google("gmail", "send_message");
        assert!(Files::of(&about, &properties).theirs);
        let (about, properties) = google("drive", "create_file");
        let files = Files::of(&about, &properties);
        assert!(!files.theirs && files.most == LARGEST);
    }

    #[test]
    fn a_field_is_told_by_its_encoding_its_format_or_its_words_and_never_by_another_fields_name() {
        let properties = json!({
            "blob": {"type": "string", "contentEncoding": "base64"},
            "bytes": {"type": "string", "format": "byte"},
            "data": {"type": "string", "description": "The file's attachment data."},
            "pageToken": {"type": "string", "description": "A base64 token for the next page"},
            "text": {"type": "string", "description": "Either base64Data or text, not both"},
            "base64Data": {"anyOf": [{"type": "string", "description": "Base64 of the file"}, {"type": "null"}]},
            "old": {"type": "string", "deprecated": true, "description": "base64"},
            "how": {"type": "string", "enum": ["base64", "text"]},
            "parts": {"type": "array", "items": {"type": "object", "properties": {"raw": {"type": "string", "description": "Encoded in base-64."}, "file_name": {"type": "string"}, "content_type": {"type": "string"}}}},
            "upload": {"type": "object", "properties": {"body": {"type": "string", "contentEncoding": "base64"}, "title": {"type": "string"}}},
        });
        let said: Vec<String> = slots(&properties).iter().map(|s| format!("{} {:?} {:?}", s.said(), s.name, s.kind)).collect();
        assert_eq!(said, ["base64Data None None", "blob None None", "bytes None None", "data None None", "parts[].raw Some(\"file_name\") Some(\"content_type\")", "upload.body Some(\"title\") None"]);
    }

    #[test]
    fn the_most_a_service_takes_is_read_from_its_words_or_the_fields_length() {
        assert_eq!(sizes_said("The combined size of attachments in the message cannot exceed 25MB. If you need more, use Drive."), [25_000_000]);
        assert_eq!(sizes_said("Files up to 5 MiB; a picture at most 1.5 MB"), [5 << 20, 1_500_000]);
        assert_eq!(sizes_said("Version 2 of the API, from 2024. It takes 10 MB."), Vec::<u64>::new());
        let properties = json!({"data": {"type": "string", "contentEncoding": "base64", "maxLength": 4000}});
        let files = Files::of("Keep a file.", &properties);
        assert_eq!((files.most, files.theirs), (3000, true));
        let files = Files::of("Keep a file of 2 GB at the most.", &json!({"data": {"type": "string", "format": "byte"}}));
        assert_eq!(files.most, CEILING);
    }

    #[test]
    fn a_path_is_told_from_base64_written_by_the_model() {
        for path in ["~/Documents/plan.pdf", "/home/sam/Plan", "Documents/plan", "plan.md", "My Plan.docx", "photo:base.png"] {
            assert!(a_path(path), "{path}");
        }
        let long = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, vec![7u8; 300]);
        for coded in [long.as_str(), "SGVsbG8=", "data:text/plain;base64,SGVsbG8=", "", "a\nb"] {
            assert!(!a_path(coded), "{coded}");
        }
    }

    /// Gmail's tool as the model is shown it, in few words and whole: its attachments by their
    /// path, with nothing that says base64; its words say how a file is sent.
    #[test]
    fn a_big_services_tool_offers_its_attachments_as_paths_in_its_own_words() {
        let (about, mut properties) = google("gmail", "send_message");
        let files = Files::of(&about, &properties);
        told(&mut properties, &files);
        let content = &properties["attachments"]["items"]["properties"]["content"];
        assert!(content["description"].as_str().unwrap().starts_with("A FILE PATH") && content.get("format").is_none(), "{content}");
        assert!(content["description"].as_str().unwrap().contains("its name in filename and its kind in mimeType if left out"));
        // Offered in few words, as Gmail's are: `attachments` is offered by its name, with the shape of its items.
        let lists: Value = serde_json::from_str(crate::offer::GOOGLE).unwrap();
        let all: Vec<(String, String, String, Value, Vec<String>)> = lists["gmail"].as_array().unwrap().iter().map(|t| {
            let name = t["name"].as_str().unwrap().to_string();
            let mine = if name == "send_message" { properties.clone() } else { crate::offer::sound(&t["inputSchema"])["properties"].clone() };
            let required = t["inputSchema"]["required"].as_array().into_iter().flatten().map(|r| r.as_str().unwrap().to_string()).collect();
            (format!("svc_gmail_{name}"), name, t["description"].as_str().unwrap().to_string(), mine, required)
        }).collect();
        let described: Vec<crate::offer::Described> = all.iter().map(|(full, name, about, properties, required)| crate::offer::Described { service: "gmail", full, name, about, properties, required }).collect();
        assert!(crate::offer::big(&described));
        let mut tool = crate::offer::offered(&described).into_iter().find(|t| t["function"]["name"] == "svc_gmail_send_message").unwrap();
        assert!(tool["function"]["parameters"]["properties"]["more"]["description"].as_str().unwrap().contains("attachments"), "{tool}");
        offered(&mut tool, &files);
        let takes = &tool["function"]["parameters"]["properties"];
        assert_eq!(takes["attachments"]["items"]["required"], json!(["content"]), "{takes}");
        assert!(takes["attachments"]["items"]["properties"]["content"]["description"].as_str().unwrap().starts_with("A FILE PATH"));
        assert!(!takes["more"]["description"].as_str().unwrap().contains("attachments"), "{takes}");
        assert!(tool["function"]["description"].as_str().unwrap().ends_with(" To send a file, give its path in attachments[].content (25 MB at most): SpatiPal reads and sends it."), "{tool}");
        // (Keys in the schema's order: hemera holds a call's keys to it.)
        let text = tool.to_string();
        assert!(text.find("\"attachments\"").unwrap() < text.find("\"body\"").unwrap());
    }

    #[test]
    fn what_the_model_wrote_is_made_what_the_tool_takes_and_shown_by_its_paths() {
        let (about, properties) = google("gmail", "send_message");
        let files = Files::of(&about, &properties);
        for (wrote, made) in [
            (json!({"attachments": "~/plan.pdf"}), json!({"attachments": [{"content": "~/plan.pdf"}]})),
            (json!({"attachments": ["~/a.pdf", "~/b.png"]}), json!({"attachments": [{"content": "~/a.pdf"}, {"content": "~/b.png"}]})),
            (json!({"attachments": {"content": "~/plan.pdf", "filename": "Plan.pdf"}}), json!({"attachments": [{"content": "~/plan.pdf", "filename": "Plan.pdf"}]})),
            (json!({"body": "Hi"}), json!({"body": "Hi"})),
        ] {
            let mut given = wrote.clone();
            shaped(&mut given, &files);
            assert_eq!(given, made, "{wrote}");
        }
        let shown_as = shown(&json!({"to": ["andi@example.com"], "attachments": [{"content": "~/plan.pdf"}, {"content": "~/b.png", "filename": "B"}]}), &files);
        assert_eq!(shown_as["attachments"], json!(["~/plan.pdf", {"content": "~/b.png", "filename": "B"}]));
    }
}
