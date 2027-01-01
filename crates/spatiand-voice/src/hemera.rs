//! hemera, as much of it as speech needs: what was said, and a quick word from a small model.
//!
//! OpenAI's API, as hemera speaks it (`docs/media-api.md` in the hemera repository). Blocking
//! calls, made from a thread of their own: a phrase is a second of work at most, and a thread
//! per dictation is cheaper to reason about than a runtime.
//!
//! hemera's errors are `{"error": "<message fit to show a user>"}`, so that message is what an
//! error here says.
//!
//! **No address, no hemera**: a fresh install's AI settings name no server, and a `Hemera` made
//! from an empty address fails every request at once with [`NOT_SET`], sending nothing anywhere.
//! What would ask by itself looks at [`Hemera::is_set`] first and does not ask.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

/// The text in pictures: read (`POST /v1/ocr`), each line, word and character with where it is.
pub mod ocr;
/// A picture's text, translated between the buddy's two languages.
pub mod translate;

/// What every request says when hemera's address is not set, in words the buddy understands,
/// fit to go inside a sentence ("The text could not be read: ..."): no full stop.
pub const NOT_SET: &str = "hemera's address is not set (Settings \u{2192} AI)";

/// What a request called off says ([`Cancel`]), fit to go inside a sentence: no full stop.
pub const CALLED_OFF: &str = "it was called off";

/// One hemera server.
#[derive(Clone)]
pub struct Hemera {
    base: String,
    agent: ureq::Agent,
}

/// A message of a conversation, OpenAI's way.
#[derive(Clone, Debug)]
pub struct Message {
    pub role: &'static str,
    pub content: String,
}

impl Message {
    pub fn system(content: impl Into<String>) -> Message {
        Message { role: "system", content: content.into() }
    }

    pub fn user(content: impl Into<String>) -> Message {
        Message { role: "user", content: content.into() }
    }
}

/// What a text model says of its thinking, in hemera's list of models (`hemera.thinking`,
/// `docs/media-api.md` in the hemera repository, "Thinking"). A model without it does not think,
/// and takes no thinking field at all.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Thinking {
    /// It thinks when the request says nothing about it.
    pub on: bool,
    /// The words `reasoning_effort` takes, in the model's own order; "off" (or "none") among
    /// them stops it thinking. Empty: it takes none.
    pub efforts: Vec<String>,
    /// The effort it thinks at when none is named.
    pub default: Option<String>,
    /// Thinking can be switched on and off as a whole (`chat_template_kwargs.enable_thinking`).
    pub switch: bool,
}

impl Thinking {
    /// From hemera's `thinking`: `None` for null, or anything not an object.
    pub fn of(value: &Value) -> Option<Thinking> {
        let o = value.as_object()?;
        Some(Thinking {
            on: o.get("on").and_then(Value::as_bool).unwrap_or(false),
            efforts: o.get("efforts").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
            default: o.get("default").and_then(Value::as_str).map(str::to_string),
            switch: o.get("switch").and_then(Value::as_bool).unwrap_or(false),
        })
    }

    /// What the settings may name for it, besides "" (the role's own way): its efforts, in its
    /// order -- or, for a model with only the switch, "off" and "on". Empty: nothing to choose.
    pub fn choices(&self) -> Vec<String> {
        if !self.efforts.is_empty() {
            self.efforts.clone()
        } else if self.switch {
            vec![OFF.to_string(), ON.to_string()]
        } else {
            Vec::new()
        }
    }

    /// Whether `effort` is one the settings may name for it ("" always is).
    pub fn takes(&self, effort: &str) -> bool {
        effort.is_empty() || self.choices().iter().any(|c| c == effort)
    }
}

/// The setting that stops a model thinking: an effort word of some models', and the switch's off.
pub const OFF: &str = "off";
/// The switch's on, for a model that has only the switch.
pub const ON: &str = "on";

/// The thinking fields a chat request may carry, given what is known of its model (`None`: not
/// known -- hemera's list could not be had, or does not name it; `Some(None)`: it does not think),
/// the `effort` the settings name for the role, and whether the role thinks by itself
/// (`role_thinks`: the larger model's answers; every other ask does not). **Never a field the
/// model would refuse**:
///
/// - effort among the model's `efforts`: `reasoning_effort`, that word ("off" too);
/// - "off" or "on", where it has the `switch`: `enable_thinking`;
/// - anything else -- "", or a word not this model's (the model was changed, a pal names its
///   own): the role's own way -- the switch where it has one; with none, a role that does not
///   think gets the model's "off" or "none" effort if it has one; else nothing;
/// - a model that does not think: nothing;
/// - not known: as before efforts were offered, the switch at the role's way.
pub fn thinking_fields(known: Option<Option<&Thinking>>, effort: &str, role_thinks: bool) -> Map<String, Value> {
    let mut fields = Map::new();
    let switch = |fields: &mut Map<String, Value>, on: bool| {
        fields.insert("chat_template_kwargs".into(), json!({"enable_thinking": on}));
    };
    let Some(known) = known else {
        switch(&mut fields, role_thinks);
        return fields;
    };
    let Some(t) = known else { return fields };
    if !effort.is_empty() && t.efforts.iter().any(|e| e == effort) {
        fields.insert("reasoning_effort".into(), json!(effort));
    } else if (effort == OFF || effort == ON) && t.switch {
        switch(&mut fields, effort == ON);
    } else if t.switch {
        switch(&mut fields, role_thinks);
    } else if !role_thinks {
        if let Some(off) = t.efforts.iter().find(|e| *e == OFF || *e == "none") {
            fields.insert("reasoning_effort".into(), json!(off));
        }
    }
    fields
}

/// Whether a request with these thinking fields thinks, as far as they say: on by the switch,
/// or an effort other than "off" or "none". (No field: the model's own way, not said here.)
pub fn thinks(fields: &Map<String, Value>) -> bool {
    fields.get("reasoning_effort").and_then(Value::as_str).is_some_and(|e| e != OFF && e != "none")
        || fields.get("chat_template_kwargs").and_then(|k| k.get("enable_thinking")).and_then(Value::as_bool) == Some(true)
}

/// `request` with `fields` as its thinking fields, whatever it had before.
pub fn set_thinking(request: &mut Value, fields: Map<String, Value>) {
    let Some(r) = request.as_object_mut() else { return };
    r.remove("reasoning_effort");
    if let Some(kwargs) = r.get_mut("chat_template_kwargs").and_then(Value::as_object_mut) {
        kwargs.remove("enable_thinking");
        if kwargs.is_empty() {
            r.remove("chat_template_kwargs");
        }
    }
    for (key, value) in fields {
        match (key.as_str(), r.get_mut("chat_template_kwargs").and_then(Value::as_object_mut), value) {
            ("chat_template_kwargs", Some(kwargs), Value::Object(more)) => kwargs.extend(more),
            (_, _, value) => {
                r.insert(key, value);
            }
        }
    }
}

/// What a hemera's list said of its models' thinking, and when it was asked.
struct Listed {
    at: Instant,
    /// `None`: the list could not be had.
    models: Option<std::collections::HashMap<String, Option<Thinking>>>,
}

/// What was learnt is looked at again, when a request needs it, after this long...
const LISTED_KEPT: Duration = Duration::from_secs(600);
/// ...and after this long when the list could not be had, or did not name the model.
const LISTED_RETRY: Duration = Duration::from_secs(30);

/// Each hemera's list, by its address: the same for every client of this process.
fn listed() -> &'static Mutex<std::collections::HashMap<String, Listed>> {
    static LISTED: std::sync::OnceLock<Mutex<std::collections::HashMap<String, Listed>>> = std::sync::OnceLock::new();
    LISTED.get_or_init(Default::default)
}

/// What Whisper wrote, and how far it believed it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heard {
    pub text: String,
    /// Its belief in its words, 0 to 1, on average; 1 when it said nothing of them.
    pub sure: f32,
    /// Each word as it wrote it (a space before it), with its belief in it: in the piece of
    /// it it believed least.
    pub words: Vec<(String, f32)>,
}

impl Heard {
    /// Text alone, as from somewhere that says nothing of its words.
    pub fn text(text: &str) -> Heard {
        Heard { text: text.to_string(), sure: 1.0, words: Vec::new() }
    }

    /// From hemera's `verbose_json`.
    pub fn of(reply: &Value) -> Heard {
        let text = reply.get("text").and_then(Value::as_str).unwrap_or_default().trim().to_string();
        // What it calls words are its tokens -- " Spot", "ty", "pal" for "Spottypal" -- each
        // with its own belief: one that begins with a space begins a word.
        let tokens: Vec<(String, f32)> = reply
            .get("segments")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .flat_map(|segment| segment.get("words").and_then(Value::as_array).into_iter().flatten())
            .filter_map(|word| Some((word.get("word")?.as_str()?.to_string(), word.get("probability")?.as_f64()? as f32)))
            .filter(|(word, _)| word.chars().any(char::is_alphanumeric))
            .collect();
        // Told nothing of its words, it is taken at its word. (Over its tokens, as it always
        // was: what is noise is judged by this, `spatipal::ears::made_up`.)
        let sure = if tokens.is_empty() { 1.0 } else { tokens.iter().map(|(_, p)| *p as f64).sum::<f64>() as f32 / tokens.len() as f32 };
        // A word is believed as far as the piece of it believed least: a name it cannot spell
        // is pieces it knows, some of them written with confidence.
        let mut words: Vec<(String, f32)> = Vec::new();
        for (token, p) in tokens {
            match words.last_mut() {
                Some((word, least)) if !token.starts_with(char::is_whitespace) => {
                    word.push_str(&token);
                    *least = least.min(p);
                }
                _ => words.push((token, p)),
            }
        }
        Heard { text, sure, words }
    }
}

impl Hemera {
    /// `base` is the server's address, `http://name:12434`; a trailing slash is fine. Empty (or
    /// blank): no hemera -- every request fails at once with [`NOT_SET`], and nothing is sent.
    pub fn new(base: &str) -> Hemera {
        // Connections kept for the next request: over Wi-Fi each new one costs a round trip, and a
        // turn of the assistant's asks for a few at once.
        Hemera { base: base.trim().trim_end_matches('/').to_string(), agent: agent(4) }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// Whether there is a hemera to ask: its address is set.
    pub fn is_set(&self) -> bool {
        !self.base.is_empty()
    }

    /// `path` on this hemera -- or, with no address, [`NOT_SET`]: the one guard every request
    /// goes through before anything is sent.
    fn url(&self, path: &str) -> Result<String, String> {
        if self.is_set() {
            Ok(format!("{}{path}", self.base))
        } else {
            Err(NOT_SET.to_string())
        }
    }

    /// What was said in `pcm` (16-bit mono at `rate`).
    ///
    /// `language` only when one language is spoken: with it left out Whisper decides, which is
    /// what keeps a sentence that mixes Indonesian and English as it was said. Given `en`,
    /// Whisper *translated* the Indonesian half (`docs/ai-integrations.md`).
    pub fn transcribe(&self, model: &str, pcm: &[i16], rate: u32, language: Option<&str>, prompt: &str) -> Result<String, String> {
        Ok(self.transcribe_surely(model, pcm, rate, language, prompt)?.0)
    }

    /// As [`Hemera::transcribe`], with how sure Whisper was of its words, 0 to 1, on average: it
    /// writes words given noise too, but says of them that it barely believes them.
    pub fn transcribe_surely(&self, model: &str, pcm: &[i16], rate: u32, language: Option<&str>, prompt: &str) -> Result<(String, f32), String> {
        let heard = self.transcribe_words(model, pcm, rate, language, prompt)?;
        Ok((heard.text, heard.sure))
    }

    /// As [`Hemera::transcribe`], with Whisper's belief in each word it wrote: a name it could
    /// not spell is often a word it did not believe (`words::put_right`).
    pub fn transcribe_words(&self, model: &str, pcm: &[i16], rate: u32, language: Option<&str>, prompt: &str) -> Result<Heard, String> {
        let boundary = "spatiand-voice-a7c3f9e1";
        let mut body = Vec::with_capacity(pcm.len() * 2 + 2048);
        let mut field = |name: &str, value: &str| {
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
        };
        field("model", model);
        field("temperature", "0");
        field("response_format", "verbose_json");
        if let Some(language) = language {
            field("language", language);
        }
        if !prompt.is_empty() {
            field("prompt", prompt);
        }
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"phrase.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(&wav(pcm, rate));
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let reply = self.post(
            "/v1/audio/transcriptions",
            &format!("multipart/form-data; boundary={boundary}"),
            &body,
            Duration::from_secs(30),
        )?;
        Ok(Heard::of(&reply))
    }

    /// A short answer from a text model, thinking off: the whole reply at once. The quick asks
    /// made inside an app -- which model answers, a one-word decision -- are this, whatever
    /// thinking the settings give the roles.
    pub fn complete(&self, model: &str, messages: &[Message], max_tokens: u32, timeout: Duration) -> Result<String, String> {
        self.complete_thinking(model, messages, max_tokens, timeout, OFF)
    }

    /// As [`Hemera::complete`], thinking as `effort` says for a role that does not think by
    /// itself ([`Hemera::with_thinking`]): dictation's clean-up, at its own effort.
    pub fn complete_thinking(&self, model: &str, messages: &[Message], max_tokens: u32, timeout: Duration, effort: &str) -> Result<String, String> {
        let messages: Vec<Value> = messages.iter().map(|m| json!({"role": m.role, "content": m.content})).collect();
        let mut request = json!({
            "model": model,
            "messages": messages,
            "temperature": 0,
            "max_tokens": max_tokens,
            "stream": false,
        });
        self.with_thinking(&mut request, effort, false);
        let reply = self.post("/v1/chat/completions", "application/json", request.to_string().as_bytes(), timeout)?;
        reply
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .ok_or_else(|| "hemera's answer had no text in it".to_string())
    }

    /// A GET of hemera's, as JSON.
    pub fn get_json(&self, path: &str) -> Result<Value, String> {
        let reply = answered(within(self.agent.get(&self.url(path)?), Duration::from_secs(5)).call(), &self.base)?;
        json_of(reply).map_err(|e| format!("hemera's answer was not readable: {e}"))
    }

    /// hemera's models of one kind (`text`, `transcription`, `speech`), by name.
    pub fn models(&self, kind: &str) -> Result<Vec<String>, String> {
        Ok(self.models_thinking(kind)?.into_iter().map(|(name, _)| name).collect())
    }

    /// As [`Hemera::models`], with what each says of its thinking (`None`: it does not think).
    /// What is learnt is also what this process's requests go by from now on ([`Hemera::with_thinking`]).
    pub fn models_thinking(&self, kind: &str) -> Result<Vec<(String, Option<Thinking>)>, String> {
        let list = self.list_models()?;
        let of_kind = list
            .get("data")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|m| m.pointer("/hemera/kind").and_then(Value::as_str) == Some(kind))
            .filter_map(|m| m.get("id").and_then(Value::as_str).map(|id| (id.to_string(), m.pointer("/hemera/thinking").and_then(Thinking::of))))
            .collect();
        Ok(of_kind)
    }

    /// `GET /v1/models`, whole -- and what it says of each model's thinking, kept for this hemera.
    fn list_models(&self) -> Result<Value, String> {
        let fetched = (|| {
            let reply = answered(within(self.agent.get(&self.url("/v1/models")?), Duration::from_secs(5)).call(), &self.base)?;
            json_of(reply).map_err(|e| format!("hemera's list of models was not readable: {e}"))
        })();
        let known = fetched.as_ref().ok().map(|list| {
            list.get("data")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|m| m.get("id").and_then(Value::as_str).map(|id| (id.to_string(), m.pointer("/hemera/thinking").and_then(Thinking::of))))
                .collect()
        });
        if self.is_set() {
            listed().lock().unwrap_or_else(|e| e.into_inner()).insert(self.base.clone(), Listed { at: Instant::now(), models: known });
        }
        fetched
    }

    /// What `model` says of its thinking: `None` when that is not known -- hemera's list could not
    /// be had, or does not name it. Learnt from hemera's list the first time it is needed, and
    /// kept: looked at again only when a request needs it and what was learnt is old (or the
    /// model was not in it), never by itself.
    pub fn thinking_of(&self, model: &str) -> Option<Option<Thinking>> {
        if !self.is_set() {
            return None;
        }
        let mut all = listed().lock().unwrap_or_else(|e| e.into_inner());
        let fresh = |l: &Listed| match &l.models {
            Some(models) if models.contains_key(model) => l.at.elapsed() < LISTED_KEPT,
            _ => l.at.elapsed() < LISTED_RETRY,
        };
        if !all.get(&self.base).is_some_and(fresh) {
            drop(all);
            let _ = self.list_models();
            all = listed().lock().unwrap_or_else(|e| e.into_inner());
        }
        all.get(&self.base)?.models.as_ref()?.get(model).cloned()
    }

    /// The thinking fields a request to `model` carries, for a role that thinks by itself
    /// (`role_thinks`: the larger model's answers) or not (every other), at the `effort` the
    /// settings name ("" for the role's own way). [`thinking_fields`], with what hemera says of
    /// the model.
    pub fn thinking_fields(&self, model: &str, effort: &str, role_thinks: bool) -> Map<String, Value> {
        thinking_fields(self.thinking_of(model).as_ref().map(Option::as_ref), effort, role_thinks)
    }

    /// `request` (OpenAI's chat, its `model` named) given its thinking fields, any it had taken
    /// off first: **every chat request of the workspace goes through this**.
    pub fn with_thinking(&self, request: &mut Value, effort: &str, role_thinks: bool) {
        let model = request.get("model").and_then(Value::as_str).unwrap_or_default().to_string();
        let fields = self.thinking_fields(&model, effort, role_thinks);
        set_thinking(request, fields);
    }

    /// A POST of JSON, answered in JSON.
    pub fn post_json(&self, path: &str, request: &Value, timeout: Duration) -> Result<Value, String> {
        self.post(path, "application/json", request.to_string().as_bytes(), timeout)
    }

    /// A POST of JSON, asked again while hemera says it is still getting its model ready (503),
    /// after the wait its `Retry-After` gives -- `tries` times in all.
    pub fn post_json_waiting(&self, path: &str, request: &Value, timeout: Duration, tries: u32) -> Result<Value, String> {
        let url = self.url(path)?;
        let mut tried = 0;
        loop {
            tried += 1;
            let asked = self.agent.post(&url).header("Content-Type", "application/json");
            match within(asked, timeout).send(request.to_string().as_bytes()) {
                Ok(reply) if reply.status().as_u16() == 503 && tried < tries => {
                    let wait = reply.headers().get("Retry-After").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(10);
                    std::thread::sleep(Duration::from_secs(wait.clamp(1, 60)));
                }
                reply => return answered(reply, &self.base).and_then(|r| json_of(r).map_err(|e| format!("hemera's answer was not readable: {e}"))),
            }
        }
    }

    /// A DELETE of hemera's: what it holds of something made, let go.
    pub fn delete(&self, path: &str) -> Result<(), String> {
        answered(within(self.agent.delete(&self.url(path)?), Duration::from_secs(5)).call(), &self.base).map(|_| ())
    }

    /// A POST of a form (`multipart/form-data`): text fields, and one file as `file`. Answered in
    /// JSON.
    pub fn post_form(&self, path: &str, fields: &[(&str, &str)], file: (&str, &str, &[u8]), timeout: Duration) -> Result<Value, String> {
        let boundary = "spatiand-voice-5b1e0c47";
        let mut body = Vec::with_capacity(file.2.len() + 2048);
        for (name, value) in fields {
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
        }
        let (filename, content_type, bytes) = file;
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        self.post(path, &format!("multipart/form-data; boundary={boundary}"), &body, timeout)
    }

    /// A request whose answer is read as it comes (server-sent events): the body, to be read
    /// line by line. Dropping it stops the answer.
    pub fn post_stream(&self, path: &str, request: &Value, timeout: Duration) -> Result<Box<dyn std::io::Read + Send + Sync>, String> {
        let asked = self.agent.post(&self.url(path)?).header("Content-Type", "application/json").header("Accept", "text/event-stream");
        let reply = answered(within(asked, timeout).send(request.to_string()), &self.base)?;
        // No limit on what is read, as ureq 2's `into_reader` had none: speech is as long as it is.
        Ok(Box::new(reply.into_body().into_reader()))
    }

    /// As [`Hemera::post_stream`], on a connection of its own that `cancel` shuts: called off,
    /// the answer stops at once, wherever it is -- waiting for the first byte or for the next
    /// piece -- and hemera, its connection closed, stops its work. Called off before it begins,
    /// nothing is sent ([`CALLED_OFF`]). The caller lets go of it (`cancel.release()`) once the
    /// answer is read.
    pub fn post_stream_until(&self, path: &str, request: &Value, timeout: Duration, cancel: &Cancel) -> Result<Box<dyn std::io::Read + Send + Sync>, String> {
        let url = self.url(path)?;
        let agent = agent(0);
        if !cancel.hold(&agent) {
            return Err(CALLED_OFF.to_string());
        }
        let asked = agent.post(&url).header("Content-Type", "application/json").header("Accept", "text/event-stream");
        match answered(within(asked, timeout).send(request.to_string()), &self.base) {
            Ok(reply) => Ok(Box::new(reply.into_body().into_reader())),
            Err(_) if cancel.cancelled() => {
                cancel.release();
                Err(CALLED_OFF.to_string())
            }
            Err(e) => {
                cancel.release();
                Err(e)
            }
        }
    }

    fn post(&self, path: &str, content_type: &str, body: &[u8], timeout: Duration) -> Result<Value, String> {
        let request = self.agent.post(&self.url(path)?).header("Content-Type", content_type);
        let reply = answered(within(request, timeout).send(body), &self.base)?;
        json_of(reply).map_err(|e| format!("hemera's answer was not readable: {e}"))
    }
}

/// A request that may be called off from another thread -- a reading, a translation, an answer
/// of the assistant's as it is written: its connection is its own, and calling it off shuts that
/// connection -- what is being read stops at once, and hemera notices, and stops its work.
#[derive(Clone, Default)]
pub struct Cancel(Arc<Called>);

#[derive(Default)]
struct Called {
    off: AtomicBool,
    /// The connection of the request going on now, to be shut.
    agent: Mutex<Option<ureq::Agent>>,
}

impl Cancel {
    pub fn new() -> Cancel {
        Cancel::default()
    }

    /// Call it off: what is going on stops now, and nothing more is asked.
    pub fn cancel(&self) {
        self.0.off.store(true, Ordering::SeqCst);
        if let Some(agent) = self.0.agent.lock().unwrap().take() {
            agent.shutdown();
        }
    }

    pub fn cancelled(&self) -> bool {
        self.0.off.load(Ordering::SeqCst)
    }

    /// `agent` is the request going on: shut if this is called off. `false` if it already was.
    pub(crate) fn hold(&self, agent: &ureq::Agent) -> bool {
        let mut held = self.0.agent.lock().unwrap();
        if self.cancelled() {
            return false;
        }
        *held = Some(agent.clone());
        true
    }

    pub(crate) fn release(&self) {
        self.0.agent.lock().unwrap().take();
    }

    /// Wait `long`, or less if it is called off meanwhile: whether it was.
    fn wait(&self, long: Duration) -> bool {
        let until = Instant::now() + long;
        while Instant::now() < until {
            if self.cancelled() {
                return true;
            }
            std::thread::sleep((until - Instant::now()).min(Duration::from_millis(50)));
        }
        self.cancelled()
    }
}

/// A client of hemera's, keeping `idle` connections for the next request. A request that may be
/// called off has one of its own, keeping none ([`Cancel`]): shutting it down closes that
/// request's connection, and hemera stops its work when its connection closes.
fn agent(idle: usize) -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(spatiand_tls::https())
        // Not reachable in this long is not reachable: away from home without Tailscale.
        .timeout_connect(Some(Duration::from_secs(3)))
        .max_idle_connections_per_host(idle)
        // hemera's refusals say why in their body (`failure`), which ureq 3 drops from the
        // error it makes of a 4xx or 5xx; so those are answers, read by `answered`.
        .http_status_as_error(false)
        // As ureq 2 did, which ureq 3 does not by itself: no proxy from the environment,
        // and four redirects followed and an error at the fifth (ureq 3: ten).
        .proxy(None)
        .max_redirects(4)
        .build()
        .into()
}

/// The request given `timeout` for all of it, from connecting to the answer's last byte: what
/// ureq 2's `Request::timeout` was.
fn within<B>(request: ureq::RequestBuilder<B>, timeout: Duration) -> ureq::RequestBuilder<B> {
    request.config().timeout_global(Some(timeout)).build()
}

/// The most of a JSON answer of hemera's that is read. ureq 2 read JSON with no limit; ureq 3
/// stops at 10 MB unless told, and hemera's answers carry speech as base64 (a minute of it is
/// some 4 MB), so the limit is set far past anything it sends.
const JSON_LIMIT: u64 = 1024 * 1024 * 1024;

fn json_of(reply: ureq::http::Response<ureq::Body>) -> Result<Value, ureq::Error> {
    reply.into_body().into_with_config().limit(JSON_LIMIT).read_json()
}

/// The answer, or what went wrong in words fit to show: hemera's own message when it gave one.
/// A 4xx or 5xx is an error here, as ureq 2 made it, with its body read for the message.
fn answered(reply: Result<ureq::http::Response<ureq::Body>, ureq::Error>, base: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    // Its words go to the logs and the AI card: never the password an address may have in it.
    let (address, base) = (base, spatiand_ai::shown(base));
    match reply {
        Ok(reply) if reply.status().as_u16() >= 400 => {
            let code = reply.status().as_u16();
            // hemera's own words are the error itself; an engine's behind it, passed on, in it.
            let said = json_of(reply).ok().and_then(|v| v.pointer("/error/message").or_else(|| v.get("error")).and_then(Value::as_str).map(str::to_string));
            Err(said.unwrap_or_else(|| format!("hemera answered {code}")))
        }
        Ok(reply) => Ok(reply),
        // A socket's own error without the "io: " ureq 3 puts in front of it.
        Err(ureq::Error::Io(e)) => Err(format!("hemera at {base} could not be reached ({e})")),
        Err(ureq::Error::Timeout(t)) => Err(format!("hemera at {base} could not be reached (no answer in time: {t})")),
        Err(e) => Err(format!("hemera at {base} could not be reached ({})", e.to_string().replace(address, &base))),
    }
}

/// **A POST to an address that is not hemera's**, with these headers: its status, its
/// headers and its body, to be read as it comes (it may be a stream of events). A status of
/// 4xx or 5xx is an answer here. For a service spoken to over HTTP (SpatiPal's, MCP), on the
/// workspace's one HTTP client.
///
/// **An answer that points elsewhere (3xx) is an answer too, not followed** (2026-12-27): of these
/// headers the client keeps back `Authorization` alone, so a key of another name went to whatever
/// address the answer named; and what was asked never did, a followed POST being a GET with no body.
#[allow(clippy::type_complexity)]
pub fn post_to(url: &str, headers: &[(String, String)], body: &[u8], timeout: Duration) -> Result<(u16, Vec<(String, String)>, Box<dyn std::io::Read + Send + Sync>), String> {
    let mut asked = agent(0).post(url).config().max_redirects(0).build();
    for (name, value) in headers {
        asked = asked.header(name.as_str(), value.as_str());
    }
    let reply = within(asked, timeout).send(body).map_err(|e| match e {
        ureq::Error::Io(e) => format!("it could not be reached ({e})"),
        ureq::Error::Timeout(t) => format!("it did not answer in time ({t})"),
        e => format!("it could not be reached ({e})"),
    })?;
    let status = reply.status().as_u16();
    let headers = reply.headers().iter().filter_map(|(n, v)| v.to_str().ok().map(|v| (n.as_str().to_string(), v.to_string()))).collect();
    Ok((status, headers, Box::new(reply.into_body().into_reader())))
}

/// **A DELETE of an address that is not hemera's**, as [`post_to`]: its status. (What ends the
/// session of a service spoken to over HTTP.)
pub fn delete_at(url: &str, headers: &[(String, String)], timeout: Duration) -> Result<u16, String> {
    let mut asked = agent(0).delete(url).config().max_redirects(0).build();
    for (name, value) in headers {
        asked = asked.header(name.as_str(), value.as_str());
    }
    within(asked, timeout).call().map(|reply| reply.status().as_u16()).map_err(|e| format!("it could not be reached ({e})"))
}

/// **A GET of an address that is not hemera's**, as [`post_to`]: its status and its body as
/// text (up to 1 MiB). For what a service says of how it is signed in to.
pub fn get_from(url: &str, headers: &[(String, String)], timeout: Duration) -> Result<(u16, String), String> {
    let mut asked = agent(0).get(url);
    for (name, value) in headers {
        asked = asked.header(name.as_str(), value.as_str());
    }
    let reply = within(asked, timeout).call().map_err(|e| format!("it could not be reached ({e})"))?;
    let status = reply.status().as_u16();
    let mut text = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::Read::take(reply.into_body().into_reader(), 1 << 20), &mut text);
    Ok((status, text))
}

/// **A GET of an address** whose answer is bytes -- a picture, a video, a mesh hemera made --
/// up to `most` of them: its status and the bytes.
pub fn get_bytes_from(url: &str, timeout: Duration, most: u64) -> Result<(u16, Vec<u8>), String> {
    let reply = within(agent(0).get(url), timeout).call().map_err(|e| format!("it could not be reached ({e})"))?;
    let status = reply.status().as_u16();
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(reply.into_body().into_reader(), most), &mut bytes).map_err(|e| format!("it broke off ({e})"))?;
    Ok((status, bytes))
}

/// A WAV file of 16-bit mono samples: what Whisper is sent.
pub fn wav(pcm: &[i16], rate: u32) -> Vec<u8> {
    let data = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in pcm {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// The samples of a 16-bit mono WAV file, and its rate. For tests, and phrases kept on disk.
pub fn read_wav(bytes: &[u8]) -> Option<(Vec<i16>, u32)> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut at = 12;
    let (mut rate, mut channels, mut bits) = (0u32, 0u16, 0u16);
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?) as usize;
        let body = &bytes[at + 8..(at + 8 + size).min(bytes.len())];
        if id == b"fmt " && body.len() >= 16 {
            channels = u16::from_le_bytes([body[2], body[3]]);
            rate = u32::from_le_bytes(body[4..8].try_into().ok()?);
            bits = u16::from_le_bytes([body[14], body[15]]);
        } else if id == b"data" {
            if bits != 16 || channels == 0 {
                return None;
            }
            let frames: Vec<i16> = body
                .chunks_exact(2 * channels as usize)
                .map(|f| i16::from_le_bytes([f[0], f[1]]))
                .collect();
            return Some((frames, rate));
        }
        at += 8 + size + (size & 1);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_told_in_the_words_it_came_with() {
        let said = |status: u16, body: &str| {
            let reply = ureq::http::Response::builder().status(status).body(ureq::Body::builder().data(body.to_string())).unwrap();
            answered(Ok(reply), "http://alder:12434").unwrap_err()
        };
        assert_eq!(said(404, r#"{"error":"model 'x' not found"}"#), "model 'x' not found");
        assert_eq!(said(503, r#"{"error":{"code":503,"message":"Loading model"}}"#), "Loading model");
        assert_eq!(said(500, "oops"), "hemera answered 500");
    }

    #[test]
    fn with_no_address_every_request_fails_at_once_and_says_why() {
        for blank in ["", "  ", "/"] {
            let hemera = Hemera::new(blank);
            assert!(!hemera.is_set(), "{blank:?}");
            let started = std::time::Instant::now();
            let said = [
                hemera.transcribe("whisper-large-v3-turbo", &[0; 1600], 16_000, None, "").unwrap_err(),
                hemera.complete("neohorse-1:4b", &[Message::user("hello")], 8, Duration::from_secs(30)).unwrap_err(),
                hemera.get_json("/v1/ocr").unwrap_err(),
                hemera.models("text").unwrap_err(),
                hemera.post_json("/v1/motion", &json!({}), Duration::from_secs(30)).unwrap_err(),
                hemera.post_json_waiting("/v1/motion", &json!({}), Duration::from_secs(30), 5).unwrap_err(),
                hemera.delete("/v1/motion/1").unwrap_err(),
                hemera.post_form("/v1/audio/voices", &[("name", "a")], ("a.wav", "audio/wav", b"RIFF"), Duration::from_secs(30)).err().unwrap(),
                hemera.post_stream("/v1/chat/completions", &json!({}), Duration::from_secs(30)).err().unwrap(),
            ];
            assert!(said.iter().all(|s| s == NOT_SET), "{said:?}");
            // Nothing tried: no name looked up, no connection waited for.
            assert!(started.elapsed() < Duration::from_millis(200), "{:?}", started.elapsed());
        }
        // An address is used as it is given, its trailing slash and blanks off.
        let hemera = Hemera::new(" http://hemera.local:12434/ ");
        assert!(hemera.is_set());
        assert_eq!(hemera.base(), "http://hemera.local:12434");
        assert_eq!(hemera.url("/v1/models").unwrap(), "http://hemera.local:12434/v1/models");
    }

    /// The four shapes hemera's list gave on 2026-12-15.
    fn qwen4() -> Thinking {
        Thinking::of(&json!({"on": true, "efforts": ["xhigh", "high", "low", "off"], "default": "high", "switch": true})).unwrap()
    }
    fn switch_only() -> Thinking {
        Thinking::of(&json!({"on": true, "switch": true})).unwrap()
    }
    fn gemma4() -> Thinking {
        Thinking::of(&json!({"on": false, "switch": true})).unwrap()
    }
    fn inkling() -> Thinking {
        Thinking::of(&json!({"efforts": ["none", "minimal", "low", "medium", "high", "xhigh", "max"], "range": [0, 0.99], "default": "medium", "switch": false})).unwrap()
    }

    fn fields(t: Option<Option<&Thinking>>, effort: &str, role_thinks: bool) -> Value {
        Value::Object(thinking_fields(t, effort, role_thinks))
    }

    #[test]
    fn an_effort_the_model_takes_is_sent_as_its_word() {
        let q = qwen4();
        for effort in ["xhigh", "high", "low", "off"] {
            for role in [false, true] {
                assert_eq!(fields(Some(Some(&q)), effort, role), json!({"reasoning_effort": effort}), "{effort} {role}");
            }
        }
        let i = inkling();
        assert_eq!(fields(Some(Some(&i)), "none", true), json!({"reasoning_effort": "none"}));
        assert_eq!(fields(Some(Some(&i)), "max", false), json!({"reasoning_effort": "max"}));
        assert!(thinks(&thinking_fields(Some(Some(&q)), "low", false)));
        assert!(!thinks(&thinking_fields(Some(Some(&q)), "off", true)));
        assert!(!thinks(&thinking_fields(Some(Some(&i)), "none", true)));
    }

    #[test]
    fn off_and_on_go_by_the_switch_where_there_is_one() {
        let s = switch_only();
        assert_eq!(fields(Some(Some(&s)), "off", true), json!({"chat_template_kwargs": {"enable_thinking": false}}));
        assert_eq!(fields(Some(Some(&s)), "on", false), json!({"chat_template_kwargs": {"enable_thinking": true}}));
        let g = gemma4();
        assert_eq!(fields(Some(Some(&g)), "on", false), json!({"chat_template_kwargs": {"enable_thinking": true}}));
        // qwen4 has both: "on" is not one of its words, its switch takes it.
        assert_eq!(fields(Some(Some(&qwen4())), "on", false), json!({"chat_template_kwargs": {"enable_thinking": true}}));
        // inkling has no switch and no "off": the role's own way, its "none" for a quick one.
        assert_eq!(fields(Some(Some(&inkling())), "off", false), json!({"reasoning_effort": "none"}));
        assert_eq!(fields(Some(Some(&inkling())), "on", true), json!({}));
    }

    #[test]
    fn the_role_s_own_way_is_as_it_always_was() {
        for t in [qwen4(), switch_only(), gemma4()] {
            assert_eq!(fields(Some(Some(&t)), "", false), json!({"chat_template_kwargs": {"enable_thinking": false}}), "{t:?}");
            assert_eq!(fields(Some(Some(&t)), "", true), json!({"chat_template_kwargs": {"enable_thinking": true}}), "{t:?}");
        }
        // No switch: a role that does not think gets the model's own "none"; one that does, nothing.
        assert_eq!(fields(Some(Some(&inkling())), "", false), json!({"reasoning_effort": "none"}));
        assert_eq!(fields(Some(Some(&inkling())), "", true), json!({}));
        // Efforts without an off, and no switch: nothing can stop it, and nothing is sent.
        let no_off = Thinking { on: true, efforts: vec!["low".into(), "high".into()], default: Some("low".into()), switch: false };
        assert_eq!(fields(Some(Some(&no_off)), "", false), json!({}));
        // One of qwen3.8's (no "off" among its efforts, but a switch).
        let flash = Thinking::of(&json!({"on": true, "efforts": ["xhigh", "medium", "low"], "default": "medium", "switch": true})).unwrap();
        assert_eq!(fields(Some(Some(&flash)), "off", true), json!({"chat_template_kwargs": {"enable_thinking": false}}));
        assert_eq!(fields(Some(Some(&flash)), "medium", false), json!({"reasoning_effort": "medium"}));
    }

    #[test]
    fn a_word_not_the_model_s_falls_back_and_nothing_is_refused() {
        // Stored for qwen4, the model changed to one with only the switch, or to inkling.
        assert_eq!(fields(Some(Some(&switch_only())), "xhigh", false), json!({"chat_template_kwargs": {"enable_thinking": false}}));
        assert_eq!(fields(Some(Some(&switch_only())), "high", true), json!({"chat_template_kwargs": {"enable_thinking": true}}));
        assert_eq!(fields(Some(Some(&inkling())), "off", false), json!({"reasoning_effort": "none"}));
        assert_eq!(fields(Some(Some(&qwen4())), "medium", false), json!({"chat_template_kwargs": {"enable_thinking": false}}));
        assert_eq!(fields(Some(Some(&qwen4())), "nonsense", true), json!({"chat_template_kwargs": {"enable_thinking": true}}));
        // A model that does not think takes no field, whatever is asked.
        for effort in ["", "off", "on", "high"] {
            for role in [false, true] {
                assert_eq!(fields(Some(None), effort, role), json!({}), "{effort} {role}");
            }
        }
        // hemera's list not had: as before, the switch at the role's way.
        assert_eq!(fields(None, "low", false), json!({"chat_template_kwargs": {"enable_thinking": false}}));
        assert_eq!(fields(None, "off", true), json!({"chat_template_kwargs": {"enable_thinking": true}}));
    }

    #[test]
    fn what_each_model_offers_to_choose() {
        assert_eq!(qwen4().choices(), ["xhigh", "high", "low", "off"]);
        assert_eq!(switch_only().choices(), ["off", "on"]);
        assert_eq!(inkling().choices(), ["none", "minimal", "low", "medium", "high", "xhigh", "max"]);
        assert!(Thinking::default().choices().is_empty());
        assert!(qwen4().takes("") && qwen4().takes("low") && !qwen4().takes("on"));
        assert!(Thinking::of(&Value::Null).is_none());
    }

    #[test]
    fn a_request_s_thinking_fields_are_put_in_place_of_what_it_had() {
        let mut r = json!({"model": "m", "chat_template_kwargs": {"enable_thinking": true, "other": 1}, "reasoning_effort": "high"});
        set_thinking(&mut r, thinking_fields(Some(Some(&qwen4())), "off", false));
        assert_eq!(r, json!({"model": "m", "chat_template_kwargs": {"other": 1}, "reasoning_effort": "off"}));
        set_thinking(&mut r, thinking_fields(Some(Some(&gemma4())), "on", false));
        assert_eq!(r, json!({"model": "m", "chat_template_kwargs": {"other": 1, "enable_thinking": true}}));
        set_thinking(&mut r, thinking_fields(Some(None), "", false));
        assert_eq!(r, json!({"model": "m", "chat_template_kwargs": {"other": 1}}));
        // With no address, nothing is asked and the fields are as they always were.
        let mut r = json!({"model": "m"});
        Hemera::new("").with_thinking(&mut r, "low", false);
        assert_eq!(r, json!({"model": "m", "chat_template_kwargs": {"enable_thinking": false}}));
    }

    #[test]
    fn a_wav_reads_back_as_written() {
        let pcm: Vec<i16> = (0..1000).map(|i| (i * 37 % 2000) as i16 - 1000).collect();
        let (back, rate) = read_wav(&wav(&pcm, 16_000)).unwrap();
        assert_eq!(rate, 16_000);
        assert_eq!(back, pcm);
    }
}

#[cfg(test)]
mod heard_tests {
    use super::*;

    #[test]
    fn whisper_s_tokens_are_made_words_believed_as_their_weakest_piece() {
        // As hemera answered for a made voice saying "Please ask SpatiPal to open the browser."
        let reply = json!({"text": " Please ask Spottypal to open.", "segments": [{"words": [
            {"word": " Please", "probability": 0.68}, {"word": " ask", "probability": 0.9}, {"word": " Spot", "probability": 0.62},
            {"word": "ty", "probability": 1.0}, {"word": "pal", "probability": 0.32}, {"word": " to", "probability": 0.99},
            {"word": " open", "probability": 1.0}, {"word": ".", "probability": 0.83},
        ]}]});
        let heard = Heard::of(&reply);
        assert_eq!(heard.text, "Please ask Spottypal to open.");
        let words: Vec<(&str, f32)> = heard.words.iter().map(|(w, p)| (w.as_str(), *p)).collect();
        assert_eq!(words, vec![(" Please", 0.68), (" ask", 0.9), (" Spottypal", 0.32), (" to", 0.99), (" open", 1.0)]);
        assert!((heard.sure - (0.68 + 0.9 + 0.62 + 1.0 + 0.32 + 0.99 + 1.0) / 7.0).abs() < 1e-5);
        assert_eq!(Heard::of(&json!({"text": "Okay."})), Heard::text("Okay."));
    }
}
