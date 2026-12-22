//! **How a service's tools are offered to a model** (`crate::mcp`): a small service's as they
//! are, a big one's in few words.
//!
//! Every tool offered is read with every request that is read afresh, and Google's Gmail and
//! Drive describe their 48 in about 20,000 tokens. So a service whose tools take more than
//! [`WHOLE_UP_TO`] has each cut to what a call of it needs ([`pruned`]), and a call that fails is
//! answered with that tool's words and parameters whole ([`whole`]), once a turn.

use serde_json::{json, Map, Value};
use spatiand_voice::chat::tool;

/// A tool as its service describes it, its parameters made [`sound`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Described<'a> {
    pub service: &'a str,
    /// Its name to the model, and to its service.
    pub full: &'a str,
    pub name: &'a str,
    /// Its service's words for it.
    pub about: &'a str,
    pub properties: &'a Value,
    pub required: &'a [String],
}

/// The most a service's tools may take, in characters of what is sent, and be offered as they
/// are: about 1,500 tokens.
pub(crate) const WHOLE_UP_TO: usize = 6000;
/// The most of a small service's words for a tool.
const WORDS: usize = 240;
/// A big service's: its first sentence, what it is used for, an example it gives, and a
/// parameter's words.
const FIRST: usize = 80;
const USES: usize = 90;
const WAY: usize = 110;
const EXAMPLE: usize = 60;
const PARAMETER: usize = 60;
const WHEN: usize = 90;
/// How many parameters that need not be given are offered by name of their own.
const OPTIONAL: usize = 6;
/// So few parameters in all are offered each by its name, though its tool's words name none.
const FEW: usize = 2;
/// The most characters of a list of values a parameter is offered with.
const VALUES: usize = 60;
/// The most of a tool's words and parameters given whole, in characters.
const WHOLE: usize = 9000;
/// How deep, and how many times in one tool, a reference in a schema is written out.
const REFERENCES_DEEP: usize = 6;
const REFERENCES: usize = 200;

/// The parameter a pruned tool takes the rest of its parameters in.
pub(crate) const MORE: &str = "more";

pub(crate) fn one_line(text: &str, most: usize) -> String {
    let plain = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match plain.char_indices().nth(most) {
        Some((at, _)) => format!("{}\u{2026}", &plain[..at]),
        None => plain,
    }
}

/// **A schema as a model's server takes it**: its `$ref`s written out from its own `$defs`, and
/// what is no JSON schema left out -- an unknown type, an empty list of values, a list for
/// `items`. hemera checks the parameters of every tool offered and refuses the whole request for
/// one that is not right ("invalid JSON schema at #: Pointer '/$defs/Attachment' does not exist",
/// 400): Gmail's tools, offered without their `$defs`, would have had every turn refused
/// (2026-12-23). What is right stays as it is, but for a `pattern`: one that is no regular
/// expression is refused with the rest, and a right one is the service's own to check.
pub(crate) fn sound(schema: &Value) -> Value {
    sound_in(schema, schema, &mut Vec::new(), &mut REFERENCES.clone())
}

fn sound_in(schema: &Value, root: &Value, within: &mut Vec<String>, left: &mut usize) -> Value {
    let Some(fields) = schema.as_object() else {
        // (`true` and `false` are schemas; nothing else that is no object is.)
        return if schema.is_boolean() { schema.clone() } else { json!({}) };
    };
    let mut out = Map::new();
    // What it refers to, written out, and what is said beside the reference over it. Not one
    // it is written in already, nor too deep: that stays an object of any kind.
    if let Some(at) = fields.get("$ref").and_then(Value::as_str) {
        let named = at.strip_prefix('#').and_then(|at| root.pointer(at));
        if let (Some(named), true) = (named, *left > 0 && within.len() < REFERENCES_DEEP && !within.iter().any(|w| w == at)) {
            *left -= 1;
            within.push(at.to_string());
            if let Value::Object(named) = sound_in(named, root, within, left) {
                out = named;
            }
            within.pop();
        }
    }
    let mut each = |value: &Value| sound_in(value, root, within, left);
    let is_type = |t: &Value| t.as_str().is_some_and(|t| ["string", "number", "integer", "boolean", "object", "array", "null"].contains(&t));
    // A list of names, each once: hemera refuses `"required": ["b", "b"]` and a type named twice,
    // as it does `dependentRequired` or `dependencies` that are no such lists or schemas (the
    // review of 444043b9, tried: `the_schemas_offered_are_ones_hemera_takes`).
    let once = |all: &Vec<Value>| Value::Array(all.iter().enumerate().filter(|(at, one)| !all[..*at].contains(one)).map(|(_, one)| one.clone()).collect());
    let names = |value: &Value| value.as_array().filter(|all| all.iter().all(Value::is_string)).map(once);
    for (key, value) in fields {
        let kept = match key.as_str() {
            "$ref" | "$defs" | "definitions" | "$schema" | "$id" | "$anchor" | "$dynamicRef" | "$dynamicAnchor" | "$recursiveRef" | "$recursiveAnchor" | "$vocabulary" | "pattern" | "patternProperties" => None,
            "type" => match value.as_array() {
                Some(all) => (!all.is_empty() && all.iter().all(is_type)).then(|| once(all)),
                None => is_type(value).then(|| value.clone()),
            },
            "enum" => value.as_array().is_some_and(|all| !all.is_empty()).then(|| value.clone()),
            "required" => names(value),
            "dependentRequired" => value.as_object().map(|all| Value::Object(all.iter().filter_map(|(name, one)| Some((name.clone(), names(one)?))).collect())),
            // (Of the draft before: each a list of names, or a schema.)
            "dependencies" => value.as_object().map(|all| {
                Value::Object(
                    all.iter()
                        .filter_map(|(name, one)| match one {
                            Value::Array(_) => Some((name.clone(), names(one)?)),
                            Value::Object(_) | Value::Bool(_) => Some((name.clone(), each(one))),
                            _ => None,
                        })
                        .collect(),
                )
            }),
            "description" | "title" | "format" | "$comment" | "contentEncoding" | "contentMediaType" => value.is_string().then(|| value.clone()),
            "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" => value.is_number().then(|| value.clone()),
            "multipleOf" => value.as_f64().is_some_and(|n| n > 0.0).then(|| value.clone()),
            "minLength" | "maxLength" | "minItems" | "maxItems" | "minProperties" | "maxProperties" | "minContains" | "maxContains" => value.is_u64().then(|| value.clone()),
            "deprecated" | "readOnly" | "writeOnly" | "uniqueItems" => value.is_boolean().then(|| value.clone()),
            "examples" => value.is_array().then(|| value.clone()),
            "properties" | "dependentSchemas" => value.as_object().map(|all| Value::Object(all.iter().map(|(name, one)| (name.clone(), each(one))).collect())),
            "items" | "additionalProperties" | "unevaluatedItems" | "unevaluatedProperties" | "contains" | "propertyNames" | "not" | "if" | "then" | "else" | "contentSchema" => (value.is_object() || value.is_boolean()).then(|| each(value)),
            "anyOf" | "oneOf" | "allOf" | "prefixItems" => value.as_array().filter(|all| !all.is_empty()).map(|all| Value::Array(all.iter().map(&mut each).collect())),
            _ => Some(value.clone()),
        };
        if let Some(kept) = kept {
            out.insert(key.clone(), kept);
        }
    }
    Value::Object(out)
}

/// A service's tools for a model: as they are, or -- being too many tokens for every request --
/// in few words.
pub(crate) fn offered(tools: &[Described]) -> Vec<Value> {
    if !big(tools) {
        return tools.iter().map(as_it_is).collect();
    }
    let shared = shared_phrases(tools);
    tools.iter().filter(|t| !gives_way(t, tools)).map(|t| pruned(t, &shared)).collect()
}

/// Whether a tool's own words begin with another to take instead of it ("Prefer `trash_thread` or
/// `mark_thread_spam` instead."), which is offered: then that is.
fn gives_way(t: &Described, tools: &[Described]) -> bool {
    let first = sentence(t.about, FIRST);
    (first.starts_with("Prefer ") || first.starts_with("Deprecated")) && first.contains("instead") && tools.iter().any(|other| other.name != t.name && first.contains(&format!("`{}`", other.name)))
}

/// Whether a service's tools, as they are, are too many tokens for every request ([`WHOLE_UP_TO`]).
pub(crate) fn big(tools: &[Described]) -> bool {
    tools.iter().map(|t| as_it_is(t).to_string().chars().count()).sum::<usize>() > WHOLE_UP_TO
}

fn as_it_is(t: &Described) -> Value {
    let required: Vec<&str> = t.required.iter().map(String::as_str).collect();
    tool(t.full, &format!("The buddy's {} service: {}", t.service, one_line(t.about, WORDS)), t.properties.clone(), &required)
}

/// The first sentence of `text`, on one line, cut between two words at `most` characters.
fn sentence(text: &str, most: usize) -> String {
    let plain = text.split("\n\n").map(str::trim).find(|part| !part.is_empty()).unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    let ends = plain.match_indices(". ").map(|(at, _)| at).find(|at| plain[at + 2..].starts_with(|c: char| c.is_uppercase() || c == '`') && !["e.g", "i.e", "etc"].iter().any(|short| plain[..*at].ends_with(short)));
    let first = ends.map_or(plain.as_str(), |at| &plain[..at]).trim_end_matches('.');
    match first.char_indices().nth(most) {
        None => first.to_string(),
        Some((at, _)) => format!("{}\u{2026}", first[..at].rsplit_once(' ').map_or(&first[..at], |(kept, _)| kept).trim_end_matches([',', ';', ':'])),
    }
}

/// A tool's words cut to what tells it from the others: its first sentence without the phrases
/// many of them have (`shared`, [`shared_phrases`]), what it is used for where it says, and the
/// first example it gives, if any -- how a search is written is in no name.
fn words(t: &Described, shared: &[String]) -> String {
    let mut first = sentence(&shared.iter().fold(sentence(t.about, usize::MAX), |first, phrase| without(&first, phrase)), FIRST);
    if let Some(uses) = uses(t.about) {
        first = format!("{first}, such as {uses}");
    }
    if let Some(way) = way_to(t.about) {
        first = format!("{first}. {way}");
    }
    match example(t.about) {
        Some(example) => format!("{first}. Example: {example}"),
        None => first,
    }
}

/// Words that lead to where a thing is or whose it is: a phrase that begins with one can go, and
/// the sentence stands.
const LEADS: [&str; 9] = ["in", "from", "of", "for", "to", "on", "at", "with", "by"];

/// **The phrases many of a service's tools have in their first sentences**, of four words or
/// more, the longest first: "in the authenticated user's Gmail account", and at their beginning
/// "Call this tool to". They tell no tool from another, and were 250 of 5,200 tokens.
fn shared_phrases(tools: &[Described]) -> Vec<String> {
    let mut firsts: Vec<String> = tools.iter().map(|t| sentence(t.about, usize::MAX)).collect();
    let least = (tools.len() / 6).max(4);
    let mut found = Vec::new();
    for long in (4..=8).rev() {
        loop {
            let mut times: std::collections::BTreeMap<String, usize> = Default::default();
            for first in &firsts {
                let words: Vec<&str> = first.split(' ').collect();
                let phrases: std::collections::BTreeSet<String> = words
                    .windows(long)
                    .enumerate()
                    .filter(|(at, w)| *at == 0 || LEADS.contains(&w[0]))
                    .map(|(_, w)| w.join(" ").trim_end_matches([',', '.', ':', ';']).to_string())
                    .collect();
                phrases.into_iter().for_each(|phrase| *times.entry(phrase).or_default() += 1);
            }
            let Some((phrase, _)) = times.into_iter().filter(|(_, n)| *n >= least).max_by_key(|(_, n)| *n) else { break };
            firsts.iter_mut().for_each(|first| *first = without(first, &phrase));
            found.push(phrase);
        }
    }
    found
}

/// `text` without `phrase`, where it stands as whole words.
fn without(text: &str, phrase: &str) -> String {
    let whole = |at: usize| {
        let (before, after) = (&text[..at], &text[at + phrase.len()..]);
        !before.ends_with(|c: char| c.is_alphanumeric()) && !after.starts_with(|c: char| c.is_alphanumeric())
    };
    match text.match_indices(phrase).map(|(at, _)| at).find(|at| whole(*at)) {
        Some(at) => format!("{}{}", text[..at].trim_end(), &text[at + phrase.len()..]).trim_start().to_string(),
        None => text.to_string(),
    }
}

/// What a tool is used for that its first sentence does not say: "(such as marking it as read by
/// removing `UNREAD`, archiving it by removing `INBOX`, ...)". Without it, asked to archive a mail
/// a model put it in the bin, two times of three (2026-12-23).
fn uses(about: &str) -> Option<String> {
    let after = &about[about.find("(such as ")? + "(such as ".len()..];
    let uses = &after[..after.find(')')?];
    uses.split(' ').next()?.ends_with("ing").then(|| sentence(uses.split(", or ").next().unwrap_or(uses), USES))
}

/// What else a tool does by what it is given: "Folders can be created by setting the mime type to
/// `application/vnd.google-apps.folder`". Without it a folder asked for was made an empty file,
/// four times of four.
fn way_to(about: &str) -> Option<String> {
    let plain = about.split("\n\n").skip(1).flat_map(|part| part.split(". ")).map(|said| said.split_whitespace().collect::<Vec<_>>().join(" "));
    plain
        .map(|said| said.trim_end_matches('.').to_string())
        .find(|said| said.contains('`') && said.chars().count() <= WAY && said.split_once(" can be ").is_some_and(|(_, how)| how.split(' ').nth(1) == Some("by")))
}

/// The first thing between backquotes after "Example" in a tool's words.
fn example(about: &str) -> Option<&str> {
    let after = &about[about.find("Example")?..];
    let from = after.find('`')? + 1;
    let example = &after[from..from + after[from..].find('`')?];
    (!example.is_empty() && !example.contains('\n') && example.chars().count() <= EXAMPLE).then_some(example)
}

/// A parameter's words: its first sentence, without "Required." before it. None where they say
/// what its name does: "The unique identifier of the thread to fetch" of a `threadId`.
fn said_of(name: &str, schema: &Value) -> String {
    let words = schema.get("description").and_then(Value::as_str).unwrap_or_default().trim_start();
    let words = ["Required.", "Optional.", "(Required)", "(Optional)"].iter().find_map(|says| words.strip_prefix(says)).unwrap_or(words).trim_start();
    let an_id = ["id", "ids"].iter().any(|ends| name.to_lowercase().ends_with(ends)) && ["The ID", "The id", "The unique id", "ID of", "Id of"].iter().any(|says| words.starts_with(says));
    if an_id {
        return String::new();
    }
    sentence(words, PARAMETER)
}

/// The kinds of file a tool's words name, for the parameter that is given one: that a folder is
/// made by its kind is said nowhere else ("a folder called Garden" was made an empty file).
fn kinds_named(about: &str) -> String {
    let mut kinds: Vec<&str> = about.split('`').skip(1).step_by(2).filter(|said| said.split_once('/').is_some_and(|(kind, of)| ["application", "text", "image", "audio", "video"].contains(&kind) && !of.is_empty() && !of.contains([' ', '*']))).collect();
    kinds.dedup();
    let mut once: Vec<&str> = Vec::new();
    kinds.into_iter().for_each(|kind| if !once.contains(&kind) { once.push(kind) });
    once.truncate(6);
    once.join(", ")
}

/// When a parameter that need not be given has to be, where its words say so: "Required when any
/// type of content is provided", "Exactly one of ... must be provided". Offered without it, a file
/// was made with no kind, held, agreed to, and refused (2026-12-23).
fn needed_when(schema: &Value) -> Option<String> {
    let words = schema.get("description").and_then(Value::as_str)?.split_whitespace().collect::<Vec<_>>().join(" ").replace('`', "");
    words.split(". ").map(|said| said.trim_end_matches('.')).find(|said| {
        let said = said.to_lowercase();
        said.contains("required when") || said.contains("required if") || said.contains("is required") || said.contains("must be provided") || said.contains("must be set")
    }).map(|said| sentence(said, WHEN))
}

/// A parameter that may be null, as many programs write one that need not be given
/// (`anyOf` of its type and null, or both in `type`), as what it is otherwise.
fn itself(schema: &Value) -> Value {
    let is_null = |one: &&Value| one.as_str() == Some("null") || one.get("type").and_then(Value::as_str) == Some("null");
    let only = |all: Option<&Value>| {
        let all = all?.as_array()?;
        let mut rest = all.iter().filter(|one| !is_null(one));
        rest.next().filter(|_| rest.next().is_none()).cloned()
    };
    if let Some(kind) = only(schema.get("type")) {
        let mut one = schema.clone();
        one["type"] = kind;
        return one;
    }
    only(schema.get("anyOf")).or_else(|| only(schema.get("oneOf"))).unwrap_or_else(|| schema.clone())
}

/// The values a parameter takes, where it has a list of them: without the one that stands for
/// none given (`LABEL_OPTION_UNSPECIFIED`).
fn values_of(schema: &Value) -> Option<Value> {
    let values = schema.get("enum")?.as_array()?;
    Some(Value::Array(values.iter().filter(|v| !v.as_str().is_some_and(|v| v.ends_with("UNSPECIFIED"))).cloned().collect()))
}

/// A parameter in a plain type: a word, a number, yes or no, one of a few values, a list of
/// words. `None` for anything else.
fn plain(schema: &Value) -> Option<Value> {
    let schema = &itself(schema);
    if let Some(values) = values_of(schema) {
        return (values.to_string().chars().count() <= VALUES).then(|| json!({"type": schema.get("type").cloned().unwrap_or_else(|| json!("string")), "enum": values}));
    }
    match schema.get("type").and_then(Value::as_str)? {
        kind @ ("string" | "number" | "integer" | "boolean") => Some(json!({"type": kind})),
        "array" if schema.pointer("/items/type").and_then(Value::as_str) == Some("string") && schema.pointer("/items/enum").is_none() => Some(json!({"type": "array", "items": {"type": "string"}})),
        _ => None,
    }
}

/// A parameter that has to be given and is no plain one, as an object, a list or a word of any
/// kind, with the names of what it holds in its words.
fn reduced(schema: &Value) -> (Value, String) {
    let holds = |schema: &Value| schema.get("properties").and_then(Value::as_object).map(|p| p.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default();
    match schema.get("type").and_then(Value::as_str) {
        Some("array") => (json!({"type": "array"}), holds(schema.get("items").unwrap_or(&Value::Null))),
        Some("string") => (json!({"type": "string"}), values_of(schema).map(|values| one_line(&values.to_string(), 200)).unwrap_or_default()),
        _ if schema.get("properties").is_some() || schema.get("type").and_then(Value::as_str) == Some("object") => (json!({"type": "object"}), holds(schema)),
        _ => (json!({}), String::new()),
    }
}

/// **A big service's tool in few words**: its own name, the first sentence of its words, the
/// parameters it must be given, each with a few words, and up to [`OPTIONAL`] plain ones more --
/// those its words name first. The rest by name, in [`MORE`].
///
/// **`more` is what lets the rest be given at all** (measured 2026-12-23): hemera holds a call to
/// the schema the tool was offered with, and a model told of a parameter that is not in it could
/// not write it -- it wrote nothing until the answer's length ran out, three times of three. An
/// object of any kind it writes freely, and [`unfold`] puts what is in it where it belongs.
fn pruned(t: &Described, shared: &[String]) -> Value {
    let none = Map::new();
    let all = t.properties.as_object().unwrap_or(&none);
    let mut offered = Map::new();
    for name in t.required {
        let Some(schema) = all.get(name) else { continue };
        let (mut kept, holds) = plain(schema).map(|p| (p, String::new())).unwrap_or_else(|| reduced(schema));
        let mut said = said_of(name, schema);
        if !holds.is_empty() {
            said = format!("{said}{}{holds}", if said.is_empty() { "" } else { ": " });
        }
        if !said.is_empty() {
            kept["description"] = json!(said);
        }
        offered.insert(name.clone(), kept);
    }
    let mut rest: Vec<(&String, &Value)> = all.iter().filter(|(name, schema)| !t.required.contains(name) && schema.get("deprecated").and_then(Value::as_bool) != Some(true)).collect();
    // (Named in its words, sooner first; then as they come.)
    rest.sort_by_key(|(name, _)| t.about.find(&format!("`{name}`")).unwrap_or(usize::MAX));
    // What a call says with is offered: words, numbers, lists of words. What only tunes it -- yes
    // or no, one of a few values, the next page's token -- is named with the rest, and not at all
    // where there is nothing else to name.
    let says = |name: &str, plain: &Value| plain["type"] != "boolean" && plain.get("enum").is_none() && !turns_pages(name);
    let mut more = Vec::new();
    let mut told: Vec<String> = Vec::new();
    let mut given = 0;
    for (name, schema) in rest {
        let named = t.about.contains(&format!("`{name}`"));
        let when = needed_when(schema);
        match plain(schema).filter(|plain| given < OPTIONAL && (when.is_some() || (named || all.len() <= FEW) && says(name, plain))) {
            Some(mut plain) => {
                let mut said = when.filter(|_| told.is_empty()).unwrap_or_default();
                if name.to_lowercase().contains("mime") {
                    said = [kinds_named(t.about), said].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("; ");
                }
                if !said.is_empty() {
                    told.push(said.clone());
                    plain["description"] = json!(said);
                }
                offered.insert(name.clone(), plain);
                given += 1;
            }
            None => more.push(name.as_str()),
        }
    }
    if more.iter().any(|name| !turns_pages(name) && all[*name].get("enum").is_none()) && !all.contains_key(MORE) {
        offered.insert(MORE.into(), json!({"type": "object", "description": format!("Also {}", more.join(", "))}));
    }
    let required: Vec<&str> = t.required.iter().filter(|name| all.contains_key(*name)).map(String::as_str).collect();
    let mut tool = tool(t.full, &words(t, shared), Value::Object(offered), &required);
    if required.is_empty() {
        tool["function"]["parameters"].as_object_mut().map(|takes| takes.remove("required"));
    }
    tool
}

/// Whether a parameter is for the next page of a list, or for a version of a thing.
fn turns_pages(name: &str) -> bool {
    ["token", "etag", "cursor"].iter().any(|ends| name.to_lowercase().ends_with(ends))
}

/// What a model gave a pruned tool in [`MORE`], put among the other arguments where its service
/// looks for it. A tool with a `more` of its own keeps it.
pub(crate) fn unfold(properties: &Value, arguments: &mut Value) {
    if properties.get(MORE).is_some() {
        return;
    }
    let Some(given) = arguments.as_object_mut() else { return };
    if let Some(Value::Object(more)) = given.remove(MORE) {
        for (name, value) in more {
            given.entry(name).or_insert(value);
        }
    }
}

/// What is wrong with a call's arguments, by what the tool takes, if anything: a name it does not
/// have, a value that is not one of those it takes, a text for a list. Its service would refuse
/// it -- after the buddy's yes to it, where it waits for one.
pub(crate) fn wrong(properties: &Value, arguments: &Value) -> Option<String> {
    let all = properties.as_object()?;
    for (name, value) in arguments.as_object()? {
        let Some(schema) = all.get(name) else {
            return Some(format!("it takes no {name}"));
        };
        if let Some(values) = schema.get("enum").and_then(Value::as_array).filter(|values| !values.contains(value)) {
            return Some(format!("{name} is one of {}", one_line(&values.iter().map(|v| v.as_str().map_or(v.to_string(), str::to_string)).collect::<Vec<_>>().join(", "), 200)));
        }
        let is = match schema.get("type").and_then(Value::as_str) {
            Some("string") => value.is_string(),
            Some("array") => value.is_array(),
            Some("object") => value.is_object(),
            Some("boolean") => value.is_boolean(),
            Some("integer" | "number") => value.is_number(),
            _ => true,
        };
        if !is {
            return Some(format!("{name} is to be of the type {}", schema["type"].as_str().unwrap_or_default()));
        }
        // A name for an address: a draft was held, agreed to and kept "to Sari".
        let written_to = ["to", "cc", "bcc"].contains(&name.as_str()) || name.to_lowercase().contains("email");
        if written_to && schema["description"].as_str().is_some_and(|said| said.to_lowercase().contains("email address")) {
            let each: Vec<&str> = value.as_str().into_iter().chain(value.as_array().into_iter().flatten().filter_map(Value::as_str)).collect();
            if let Some(no) = each.iter().find(|one| !one.contains('@') && !one.trim().is_empty()) {
                return Some(format!("{name} takes e-mail addresses, and {no:?} is none: look it up -- a mail from them has it -- or ask the buddy"));
            }
        }
    }
    None
}

/// A tool's words and parameters whole, for a model whose call of it failed.
///
/// Of what it takes, only what the tool as it is offered can be given: told of another, a model
/// that is held to the schema cannot write it ([`pruned`]).
pub(crate) fn whole(t: &Described) -> String {
    let words = t.about.trim();
    let offered = pruned(t, &[]);
    let offered = &offered["function"]["parameters"]["properties"];
    let mut takes = t.properties.clone();
    if let (Some(takes), None) = (takes.as_object_mut(), offered.get(MORE)) {
        takes.retain(|name, _| offered.get(name).is_some());
    }
    let mut parameters = takes.to_string();
    // Too long: its parameters' own words cut.
    if words.chars().count() + parameters.chars().count() > WHOLE {
        fn cut(schema: &mut Value) {
            match schema {
                Value::Object(fields) => {
                    if let Some(Value::String(said)) = fields.get_mut("description") {
                        *said = one_line(said, 120);
                    }
                    fields.remove("x-google-enum-descriptions");
                    fields.values_mut().for_each(cut);
                }
                Value::Array(all) => all.iter_mut().for_each(cut),
                _ => {}
            }
        }
        cut(&mut takes);
        parameters = takes.to_string();
    }
    let must = if t.required.is_empty() { String::new() } else { format!(" It must be given {}.", t.required.join(", ")) };
    one_line_kept(&format!("{words}\nParameters: {parameters}{must}"), WHOLE + 2000)
}

/// `text` cut at `most` characters, its lines as they are.
fn one_line_kept(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}\u{2026}", &text[..at]),
        None => text.to_string(),
    }
}

/// Google's two lists as their services gave them on 2026-12-22, without an account
/// (`outputSchema` left out), with the scopes that open each tool: `data/google-tools.json`.
#[cfg(test)]
pub(crate) const GOOGLE: &str = include_str!("data/google-tools.json");

#[cfg(test)]
mod tests {
    use super::*;

    struct Own {
        service: &'static str,
        full: String,
        name: String,
        about: String,
        properties: Value,
        required: Vec<String>,
    }

    fn google(service: &'static str) -> Vec<Own> {
        let lists: Value = serde_json::from_str(GOOGLE).unwrap();
        lists[service].as_array().unwrap().iter().map(|t| {
            let schema = &t["inputSchema"];
            Own {
                service,
                full: format!("svc_{service}_{}", t["name"].as_str().unwrap()),
                name: t["name"].as_str().unwrap().into(),
                about: t["description"].as_str().unwrap().into(),
                properties: sound(schema).get("properties").cloned().unwrap_or_else(|| json!({})),
                required: schema["required"].as_array().into_iter().flatten().map(|r| r.as_str().unwrap().to_string()).collect(),
            }
        }).collect()
    }

    fn described(all: &[Own]) -> Vec<Described<'_>> {
        all.iter().map(|t| Described { service: t.service, full: &t.full, name: &t.name, about: &t.about, properties: &t.properties, required: &t.required }).collect()
    }

    fn length(tools: &[Value]) -> usize {
        tools.iter().map(|t| t.to_string().chars().count()).sum()
    }

    #[test]
    fn a_schema_is_made_what_a_models_server_takes_and_a_right_one_stays_as_it_is() {
        let right = json!({"type": "object", "properties": {"text": {"type": "string", "description": "The note", "minLength": 1}, "n": {"type": ["integer", "null"], "minimum": 0}, "of": {"anyOf": [{"type": "string"}, {"type": "null"}]}, "to": {"type": "array", "items": {"type": "string"}, "uniqueItems": true}}, "required": ["text"], "additionalProperties": false});
        assert_eq!(sound(&right), right);
        // A reference is written out, with what is said beside it; one to itself ends.
        let refers = json!({"type": "object", "properties": {"files": {"type": "array", "items": {"$ref": "#/$defs/File"}}, "first": {"$ref": "#/$defs/File", "description": "The first"}}, "$defs": {"File": {"type": "object", "description": "A file", "properties": {"name": {"type": "string"}, "beside": {"$ref": "#/$defs/File"}}}}});
        assert_eq!(sound(&refers), json!({"type": "object", "properties": {
            "files": {"type": "array", "items": {"type": "object", "description": "A file", "properties": {"name": {"type": "string"}, "beside": {}}}},
            "first": {"type": "object", "description": "The first", "properties": {"name": {"type": "string"}, "beside": {}}},
        }}));
        // What hemera refuses a whole request for (tried, 2026-12-23) is left out.
        for (wrong, kept) in [
            (json!({"$ref": "#/$defs/None", "description": "x"}), json!({"description": "x"})),
            (json!({"$ref": "https://example.org/a.json"}), json!({})),
            (json!({"type": "file", "description": ["x"]}), json!({})),
            (json!({"type": "string", "enum": []}), json!({"type": "string"})),
            (json!({"type": "array", "items": [{"type": "string"}]}), json!({"type": "array"})),
            (json!({"type": "integer", "exclusiveMinimum": true}), json!({"type": "integer"})),
            (json!({"type": "string", "pattern": "["}), json!({"type": "string"})),
            (json!({"type": "number", "multipleOf": 0, "examples": "x", "deprecated": "no"}), json!({"type": "number"})),
            (Value::Null, json!({})),
        ] {
            assert_eq!(sound(&json!({"type": "object", "properties": {"a": wrong}}))["properties"]["a"], kept, "{wrong}");
        }
        // What hemera refused a whole request for, tried in the review of 444043b9: a name twice
        // in `required` or `type`, `dependentRequired` and `dependencies` that are no lists or
        // schemas, and a reference in them to `$defs`, which are left out.
        let twice = json!({"type": "object", "properties": {"a": {"type": ["string", "null", "string"]}, "b": {"type": "object", "required": ["x", "y", "x"], "dependentRequired": {"x": ["y", "y"], "z": "y"}, "dependencies": {"x": 5, "y": ["x"], "z": {"$ref": "#/$defs/Z"}}, "minContains": -1}}, "required": ["a", "a"], "$defs": {"Z": {"type": "object", "properties": {"q": {"type": "string"}}}}});
        assert_eq!(sound(&twice), json!({"type": "object", "properties": {
            "a": {"type": ["string", "null"]},
            "b": {"type": "object", "required": ["x", "y"], "dependentRequired": {"x": ["y"]}, "dependencies": {"y": ["x"], "z": {"type": "object", "properties": {"q": {"type": "string"}}}}},
        }, "required": ["a"]}));
        // References that multiply are written out so many times, and no more.
        let mut defs = Map::new();
        for n in 0..12 {
            defs.insert(format!("L{n}"), json!({"type": "object", "properties": {"a": {"$ref": format!("#/$defs/L{}", n + 1)}, "b": {"$ref": format!("#/$defs/L{}", n + 1)}, "c": {"$ref": format!("#/$defs/L{}", n + 1)}}}));
        }
        assert!(sound(&json!({"properties": {"x": {"$ref": "#/$defs/L0"}}, "$defs": defs})).to_string().len() < 20_000);
    }

    #[test]
    fn a_small_services_tools_go_as_they_are() {
        let long = "Keep a note. ".repeat(40);
        let notes = [
            Own { service: "notes", full: "svc_notes_add_note".into(), name: "add_note".into(), about: long.clone(), properties: json!({"text": {"type": "string", "description": "Its words. All of them."}, "when": {"type": "string", "format": "date-time"}}), required: vec!["text".into()] },
            Own { service: "notes", full: "svc_notes_list_notes".into(), name: "list_notes".into(), about: "The notes kept.".into(), properties: json!({}), required: vec![] },
        ];
        assert!(!big(&described(&notes)));
        assert_eq!(offered(&described(&notes)), [
            tool("svc_notes_add_note", &format!("The buddy's notes service: {}", one_line(&long, 240)), json!({"text": {"type": "string", "description": "Its words. All of them."}, "when": {"type": "string", "format": "date-time"}}), &["text"]),
            tool("svc_notes_list_notes", "The buddy's notes service: The notes kept.", json!({}), &[]),
        ]);
    }

    /// Google's Gmail and Drive, whose 48 tools were 23,854 tokens as they are and are 4,000
    /// pruned (counted by hemera, 2026-12-23): under a fifth of the characters.
    #[test]
    fn googles_two_lists_are_offered_in_a_sixth_of_their_length_and_nothing_is_lost() {
        let (gmail, drive) = (google("gmail"), google("drive"));
        let (gmail, drive) = (described(&gmail), described(&drive));
        assert!(big(&gmail) && big(&drive));
        let as_they_are: usize = gmail.iter().chain(&drive).map(|t| as_it_is(t).to_string().chars().count()).sum();
        let few: Vec<Value> = [offered(&gmail), offered(&drive)].concat();
        assert!(as_they_are > 90_000 && length(&few) < 16_000, "{as_they_are} as they are, {} pruned", length(&few));
        // Every tool, but the two whose words say to take another instead.
        let names: Vec<&str> = few.iter().map(|t| t["function"]["name"].as_str().unwrap()).collect();
        assert_eq!(names.len(), 46);
        for t in gmail.iter().chain(&drive) {
            let gone = t.name.starts_with("apply_sensitive_");
            assert_eq!(names.contains(&t.full), !gone, "{}", t.full);
            let Some(offered) = few.iter().find(|o| o["function"]["name"] == t.full) else { continue };
            let takes = &offered["function"]["parameters"];
            assert!(!offered.to_string().contains("$ref"));
            assert_eq!(takes.get("required").cloned().unwrap_or_else(|| json!([])), json!(t.required), "{}", t.name);
            // What it must be given is offered, and all it can be given is offered or named.
            for (name, schema) in t.properties.as_object().unwrap() {
                let named = takes["properties"][MORE]["description"].as_str().is_some_and(|more| more.trim_start_matches("Also ").split(", ").any(|n| n == name));
                let there = takes["properties"].get(name).is_some();
                assert!(there || !t.required.contains(name), "{}: {name}", t.name);
                // (Only the next page's token and one of a list of values are nowhere, where a
                // tool has nothing else to name: then `whole` does not name them either.)
                let let_go = !there && takes["properties"].get(MORE).is_none() && (turns_pages(name) || schema.get("enum").is_some());
                assert!(there != named || schema["deprecated"] == true || let_go, "{}: {name} is offered or named, once", t.name);
                assert_eq!(whole(t).contains(&format!("\"{name}\":")), !let_go, "{}: {name}", t.name);
            }
        }
        let of = |name: &str| &few.iter().find(|t| t["function"]["name"] == name).unwrap()["function"];
        // A mail is written with what a mail has; the rest by name, in an object of any kind.
        let send = of("svc_gmail_send_message");
        for (field, kind) in [("to", "array"), ("cc", "array"), ("bcc", "array"), ("subject", "string"), ("body", "string"), ("draftId", "string"), (MORE, "object")] {
            assert_eq!(send["parameters"]["properties"][field]["type"], kind, "{field}");
        }
        assert!(send["parameters"]["properties"][MORE].get("properties").is_none());
        assert_eq!(of("svc_gmail_reply")["description"], "Replies to a specific email message");
        // How a mail is archived, and a folder made, is in no tool's name.
        assert_eq!(of("svc_drive_create_file")["description"], "Call this tool to create or upload a File to Google Drive. Folders can be created by setting the mime type to `application/vnd.google-apps.folder`".trim_start_matches("Call this tool to "));
        assert_eq!(of("svc_gmail_unlabel_thread")["description"], "Removes labels from an entire thread, such as marking it as read by removing `UNREAD`, archiving it by removing `INBOX`");
        assert_eq!(of("svc_gmail_get_thread")["parameters"]["properties"]["threadId"], json!({"type": "string"}));
        // What is nested and must be given: an object, with the names of what is in it.
        assert_eq!(of("svc_gmail_create_filter")["parameters"]["properties"]["action"], json!({"type": "object", "description": "The action to perform on matching messages: addLabelIds, removeLabelIds"}));
        // How Drive is searched, from its own words; when a kind has to be given, and which there are.
        assert!(of("svc_drive_search_files")["description"].as_str().unwrap().ends_with("Example: title contains 'hello' and title contains 'goodbye'"));
        let kind = of("svc_drive_create_file")["parameters"]["properties"]["contentMimeType"]["description"].as_str().unwrap();
        assert!(kind.starts_with("application/vnd.google-apps.document, ") && kind.ends_with("application/vnd.google-apps.folder; Required when any type of content is provided"), "{kind}");
        assert_eq!(of("svc_drive_resolve_comment_thread")["parameters"]["properties"]["operation"]["enum"], json!(["RESOLVE", "REOPEN"]));
        // The same each time: the server keeps what it has read of a request that begins the same.
        assert_eq!(few, [offered(&gmail), offered(&drive)].concat());
    }

    #[test]
    fn the_rest_of_its_parameters_come_in_more_and_go_where_they_belong() {
        let gmail = google("gmail");
        let reply = gmail.iter().find(|t| t.name == "reply").unwrap();
        let mut given = json!({"messageId": "m", "body": "Yes.", "more": {"replyAll": true, "body": "not this", "cc": ["a@example.org"]}});
        unfold(&reply.properties, &mut given);
        assert_eq!(given, json!({"messageId": "m", "body": "Yes.", "replyAll": true, "cc": ["a@example.org"]}));
        assert_eq!(wrong(&reply.properties, &given), None);
        // One that has a `more` of its own keeps it.
        let mut own = json!({"more": {"a": 1}});
        unfold(&json!({"more": {"type": "object"}}), &mut own);
        assert_eq!(own, json!({"more": {"a": 1}}));
        // What the service would refuse is said before anybody is asked for a yes.
        for (given, says) in [
            (json!({"messageId": "m", "threadId": "t"}), "it takes no threadId"),
            (json!({"messageId": "m", "to": "a@example.org"}), "to is to be of the type array"),
            (json!({"messageId": 7}), "messageId is to be of the type string"),
            (json!({"messageId": "m", "cc": ["a@example.org", "Sari"]}), "cc takes e-mail addresses, and \"Sari\" is none: look it up -- a mail from them has it -- or ask the buddy"),
        ] {
            assert_eq!(wrong(&reply.properties, &given).as_deref(), Some(says));
        }
        let label = gmail.iter().find(|t| t.name == "create_label").unwrap();
        assert!(wrong(&label.properties, &json!({"displayName": "x", "messageListVisibility": "maybe"})).unwrap().starts_with("messageListVisibility is one of MESSAGE_LIST"));
    }

    #[test]
    fn what_a_tool_takes_is_given_whole_and_within_bounds() {
        for t in google("gmail").iter().chain(&google("drive")) {
            let t = Described { service: t.service, full: &t.full, name: &t.name, about: &t.about, properties: &t.properties, required: &t.required };
            let all = whole(&t);
            assert!(all.chars().count() <= WHOLE + 2001, "{}: {}", t.name, all.chars().count());
        }
        let gmail = google("gmail");
        let reply = &described(&gmail)[3];
        let all = whole(reply);
        assert!(all.starts_with("Replies to a specific email message in the authenticated user's Gmail account.") && all.contains("reply-all") && all.contains("base64-encoded content") && all.ends_with("It must be given messageId."), "{all}");
    }

    #[test]
    fn a_parameter_that_may_be_null_is_offered_as_what_it_is() {
        for schema in [json!({"type": ["string", "null"], "description": "x"}), json!({"anyOf": [{"type": "string"}, {"type": "null"}], "default": null})] {
            assert_eq!(plain(&schema), Some(json!({"type": "string"})), "{schema}");
        }
        assert_eq!(plain(&json!({"anyOf": [{"type": "array", "items": {"type": "string"}}, {"type": "null"}]})), Some(json!({"type": "array", "items": {"type": "string"}})));
        assert_eq!(plain(&json!({"anyOf": [{"type": "string"}, {"type": "integer"}]})), None);
        assert_eq!(plain(&json!({"type": "object"})), None);
    }

    /// **Against hemera itself** (the review of 444043b9): every schema of these, made [`sound`] and
    /// offered as a small service's tool is, is taken -- hemera refuses a whole request for one
    /// that is not. The cases the measuring did not try: names with dots, dashes and spaces, deep
    /// nesting, an enum of one, no parameters, what `sound` passes on unread (`dependencies`,
    /// `dependentRequired`, a reference inside them or in `additionalItems`), the same name twice
    /// in `required` or `type`; and two tools of one name in a request (`crate::mcp::offered`).
    /// `HEMERA=http://deepmagpie:12434 flock <the rig's lock> cargo test -p spatipal-core -- --ignored ones_hemera_takes --nocapture`
    #[test]
    #[ignore]
    fn the_schemas_offered_are_ones_hemera_takes() {
        let hemera = std::env::var("HEMERA").expect("HEMERA");
        let deep = (0..40).fold(json!({"type": "string"}), |inner, _| json!({"type": "object", "properties": {"in": inner}}));
        let defs = json!({"A": {"type": "object", "properties": {"b": {"type": "string"}}}});
        let cases: Vec<(&str, Value)> = vec![
            ("names with dots, dashes, spaces", json!({"type": "object", "properties": {"user.name": {"type": "string"}, "x-goog-id": {"type": "string"}, "two words": {"type": "string"}, "$x": {"type": "integer"}, "Ünïcode": {"type": "boolean"}}})),
            ("deep nesting (40)", json!({"type": "object", "properties": {"a": deep}})),
            ("an enum of one", json!({"type": "object", "properties": {"a": {"type": "string", "enum": ["ONLY"]}}})),
            ("no parameters", json!({"type": "object"})),
            ("numbers as strings", json!({"type": "object", "properties": {"a": {"type": "integer", "minimum": "1", "maximum": "9", "default": "5"}, "b": {"type": "string", "maxLength": "10"}}})),
            ("const and default objects", json!({"type": "object", "properties": {"a": {"const": {"k": [1, 2]}}, "b": {"type": "object", "default": {"$ref": "#/$defs/Nowhere"}}}})),
            ("dependentRequired not a list", json!({"type": "object", "properties": {"a": {"type": "object", "dependentRequired": {"x": "y"}}}})),
            ("dependencies a number", json!({"type": "object", "properties": {"a": {"type": "object", "dependencies": {"x": 5}}}})),
            ("a reference in dependencies", json!({"type": "object", "properties": {"a": {"type": "object", "dependencies": {"x": {"$ref": "#/$defs/A"}}}}, "$defs": defs})),
            ("a reference in additionalItems", json!({"type": "object", "properties": {"a": {"type": "array", "items": [{"type": "string"}], "additionalItems": {"$ref": "#/$defs/A"}}}, "$defs": defs})),
            ("required twice", json!({"type": "object", "properties": {"a": {"type": "object", "properties": {"b": {"type": "string"}}, "required": ["b", "b"]}}})),
            ("a type twice", json!({"type": "object", "properties": {"a": {"type": ["string", "string"]}}})),
            ("an enum with the same twice", json!({"type": "object", "properties": {"a": {"enum": ["x", "x"]}}})),
            ("a local $defs referred to by path", json!({"type": "object", "properties": {"a": {"$defs": {"B": {"type": "string"}}, "$ref": "#/properties/a/$defs/B"}}})),
            ("a reference by anchor and by a relative file", json!({"type": "object", "properties": {"a": {"$ref": "#B"}, "b": {"$ref": "other.json#/x"}}})),
        ];
        let ask = |tools: Vec<Value>| -> (u16, String) {
            let body = json!({"model": "qwen4:magnitude", "messages": [{"role": "user", "content": "Hi."}], "max_tokens": 1, "temperature": 0, "stream": false, "tools": tools, "chat_template_kwargs": {"enable_thinking": false}});
            let (status, _, mut answer) = spatiand_voice::hemera::post_to(&format!("{hemera}/v1/chat/completions"), &[("Content-Type".into(), "application/json".into())], body.to_string().as_bytes(), std::time::Duration::from_secs(120)).expect("hemera answers");
            let mut text = String::new();
            let _ = std::io::Read::read_to_string(&mut answer, &mut text);
            (status, text)
        };
        let mut refused = Vec::new();
        for (name, schema) in &cases {
            let made = sound(schema);
            let properties = made.get("properties").cloned().unwrap_or_else(|| json!({}));
            let required = made.get("required").and_then(Value::as_array).map(|r| r.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<_>>()).unwrap_or_default();
            let t = Described { service: "probe", full: "svc_probe_t", name: "t", about: "A tool.", properties: &properties, required: &required };
            let (status, text) = ask(vec![as_it_is(&t)]);
            eprintln!("{status} {name}: {}", if status == 200 { String::new() } else { one_line(&text, 300) });
            if status != 200 {
                refused.push(*name);
            }
        }
        // Two tools of one name: as two services' could be (`svc_a_b` + `c`, `svc_a` + `b_c`).
        let same = || tool("svc_a_b_c", "A tool.", json!({}), &[]);
        let (status, text) = ask(vec![same(), same()]);
        eprintln!("{status} two tools of one name: {}", one_line(&text, 300));
        assert!(refused.is_empty(), "refused: {refused:?}");
    }

    #[test]
    fn words_are_cut_at_a_sentence_or_between_two_words() {
        assert_eq!(sentence("Keeps a note, e.g. a list. Then more.", 100), "Keeps a note, e.g. a list");
        assert_eq!(sentence("One two three four five", 12), "One two\u{2026}");
        assert_eq!(sentence("\n\nFirst part\nof it.\n\nSecond.", 100), "First part of it");
        assert_eq!(without("Lists the labels in the buddy's Gmail account, all", "in the buddy's Gmail account"), "Lists the labels, all");
        assert_eq!(without("Calls in the accounts", "in the account"), "Calls in the accounts");
        assert_eq!(example("Search. Examples:\n\n - `name contains 'x'`"), Some("name contains 'x'"));
        assert_eq!(example("Search. No other."), None);
        assert_eq!(kinds_named("Set it to `text/csv` or `application/pdf`, `text/*`, `text/csv`, `a/b`."), "text/csv, application/pdf");
    }
}
