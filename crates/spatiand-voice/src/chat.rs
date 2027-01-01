//! A conversation with a model through hemera, as it is written: words, thinking and tool calls
//! as they come, so that speech can start on the first sentence and the buddy can watch (or
//! hear) a larger model think.
//!
//! OpenAI's streamed chat (`stream: true`): server-sent events, each a `chat.completion.chunk`
//! whose delta carries `content`, `reasoning_content` (what llama.cpp calls a model's thinking)
//! or pieces of `tool_calls`, the arguments arriving a few characters at a time by index.

use std::io::{BufRead, BufReader};
use std::time::Duration;

use serde_json::{json, Value};

use crate::hemera::{Cancel, Hemera};

/// What to ask.
#[derive(Clone, Debug)]
pub struct Ask {
    pub model: String,
    /// OpenAI's messages, as they go on the wire (an image is a content part).
    pub messages: Vec<Value>,
    /// OpenAI's tools: `{"type": "function", "function": {...}}`.
    pub tools: Vec<Value>,
    pub max_tokens: u32,
    pub temperature: f32,
    /// Whether the role thinks by itself: the larger model's answers do, the everyday model's do
    /// not. What is sent is [`Ask::effort`] for this model, or this when it names none it takes
    /// (`Hemera::with_thinking`).
    pub thinking: bool,
    /// The thinking effort the settings name for the role (`spatiand_ai::Models`): "" for its own
    /// way, one of the model's efforts, or "off"/"on".
    pub effort: String,
}

/// A piece of the answer, as it arrives.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text(String),
    Thinking(String),
    /// A tool call has begun: which, by name.
    Calling(String),
}

/// One call of a tool, whole.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// JSON, as the model wrote it.
    pub arguments: String,
}

/// The answer, whole.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Answer {
    pub text: String,
    pub thinking: String,
    pub calls: Vec<ToolCall>,
    /// Stopped by whoever was listening, not by the model.
    pub cut: bool,
    /// How much the server read for it, in tokens, and how much of that it had kept from the
    /// request before (`usage` of the stream's end): a turn is slow by what is read afresh.
    pub read: u64,
    pub kept: u64,
    /// Why the model stopped, as the server says it (`finish_reason`): "stop", "tool_calls", or
    /// "length" -- cut off by the most it may write, a call it was writing then not whole.
    pub finish: String,
}

impl Answer {
    /// The answer as a message for the conversation: what the model said and called.
    pub fn message(&self) -> Value {
        let mut m = json!({"role": "assistant", "content": self.text});
        if !self.calls.is_empty() {
            m["tool_calls"] = Value::Array(
                self.calls
                    .iter()
                    .map(|c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.arguments}}))
                    .collect(),
            );
        }
        m
    }
}

/// Ask, and hear the answer as it is written: `heard` is given each piece, and stops the answer
/// by returning `false`.
pub fn converse(hemera: &Hemera, ask: &Ask, heard: impl FnMut(&Piece) -> bool) -> Result<Answer, String> {
    let reply = hemera.post_stream("/v1/chat/completions", &request(hemera, ask), Duration::from_secs(600))?;
    read(reply, heard, &|| false)
}

/// As [`converse`], and called off by `cancel` from another thread, at once: with a server that
/// sends nothing for a while -- a model loading, a request wedged -- `heard` has no piece to stop
/// it at, and the answer would wait up to ten minutes. The request has a connection of its own,
/// which calling it off shuts: the answer stops wherever it is, and hemera, its connection
/// closed, stops its work. What had come by then is the answer, `cut`, as when `heard` stops it;
/// called off before it began, nothing is asked and the answer is empty and `cut`.
pub fn converse_until(hemera: &Hemera, ask: &Ask, cancel: &Cancel, heard: impl FnMut(&Piece) -> bool) -> Result<Answer, String> {
    let called_off = || Answer { cut: true, ..Answer::default() };
    if cancel.cancelled() {
        return Ok(called_off());
    }
    let reply = match hemera.post_stream_until("/v1/chat/completions", &request(hemera, ask), Duration::from_secs(600), cancel) {
        Ok(reply) => reply,
        Err(_) if cancel.cancelled() => return Ok(called_off()),
        Err(e) => return Err(e),
    };
    let answer = read(reply, heard, &|| cancel.cancelled());
    cancel.release();
    answer
}

/// What is sent for `ask`: OpenAI's streamed chat, thinking as the model takes it.
fn request(hemera: &Hemera, ask: &Ask) -> Value {
    let mut request = json!({
        "model": ask.model,
        "messages": ask.messages,
        "stream": true,
        "stream_options": {"include_usage": true},
        "max_tokens": ask.max_tokens,
        "temperature": ask.temperature,
    });
    if !ask.tools.is_empty() {
        request["tools"] = Value::Array(ask.tools.clone());
    }
    hemera.with_thinking(&mut request, &ask.effort, ask.thinking);
    request
}

/// How many tool calls one answer may make, by the index the server gives each: a larger index
/// is not a call (`"index": 4000000000` would have been as many calls made, and the memory
/// for them).
const MOST_CALLS: usize = 64;

/// The answer read as it is written, piece by piece, until hemera says it is done, `heard` stops
/// it, or it is `called_off` -- which shuts its connection, so that reading breaks off or ends:
/// what had come by then is the answer, `cut`.
///
/// **An answer that simply stops is not whole**: with neither `[DONE]` nor a reason it finished,
/// the server went in the middle (hemera died, its connection closed cleanly), and the half
/// sentence was kept as the answer with no trouble said, and tool calls half written were run.
fn read(reply: Box<dyn std::io::Read + Send + Sync>, mut heard: impl FnMut(&Piece) -> bool, called_off: &dyn Fn() -> bool) -> Result<Answer, String> {
    let mut answer = Answer::default();
    let mut calls: Vec<ToolCall> = Vec::new();
    let cut = |mut answer: Answer, calls: Vec<ToolCall>| {
        answer.cut = true;
        answer.calls = calls.into_iter().filter(|c| !c.name.is_empty()).collect();
        Ok(answer)
    };
    let mut done = false;
    let mut finished = false;
    for line in BufReader::new(reply).lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) if called_off() => return cut(answer, calls),
            Err(e) => return Err(format!("hemera's answer broke off: {e}")),
        };
        let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
        if data == "[DONE]" {
            done = true;
            break;
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else { continue };
        if let Some(error) = event.get("error") {
            return Err(error.as_str().map(str::to_string).unwrap_or_else(|| error.to_string()));
        }
        if let Some(usage) = event.get("usage").filter(|u| u.is_object()) {
            answer.read = usage.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
            answer.kept = usage.pointer("/prompt_tokens_details/cached_tokens").and_then(Value::as_u64).unwrap_or(0);
        }
        finished |= event.pointer("/choices/0/finish_reason").is_some_and(|r| !r.is_null());
        if let Some(reason) = event.pointer("/choices/0/finish_reason").and_then(Value::as_str) {
            answer.finish = reason.to_string();
        }
        let Some(delta) = event.pointer("/choices/0/delta") else { continue };
        let mut pieces = Vec::new();
        if let Some(t) = delta.get("reasoning_content").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            answer.thinking.push_str(t);
            pieces.push(Piece::Thinking(t.to_string()));
        }
        if let Some(t) = delta.get("content").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            answer.text.push_str(t);
            pieces.push(Piece::Text(t.to_string()));
        }
        for call in delta.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
            let index = call.get("index").and_then(Value::as_u64).unwrap_or(0);
            if index >= MOST_CALLS as u64 {
                continue;
            }
            let index = index as usize;
            while calls.len() <= index {
                calls.push(ToolCall::default());
            }
            let c = &mut calls[index];
            if let Some(id) = call.get("id").and_then(Value::as_str) {
                c.id = id.to_string();
            }
            if let Some(name) = call.pointer("/function/name").and_then(Value::as_str).filter(|n| !n.is_empty()) {
                c.name = name.to_string();
                pieces.push(Piece::Calling(name.to_string()));
            }
            if let Some(a) = call.pointer("/function/arguments").and_then(Value::as_str) {
                c.arguments.push_str(a);
            }
        }
        for piece in &pieces {
            if !heard(piece) {
                return cut(answer, calls);
            }
        }
    }
    // Its connection shut by calling it off, the answer can end as if the server had ended it.
    if !done && called_off() {
        return cut(answer, calls);
    }
    if !done && !finished {
        return Err("hemera's answer broke off before its end".to_string());
    }
    // A model that wrote its tool call as text, `<tool_call>{...}</tool_call>`, as small ones
    // sometimes do, meant it all the same.
    if calls.is_empty() {
        (calls, answer.text) = written_calls(std::mem::take(&mut answer.text));
    }
    for (i, c) in calls.iter_mut().enumerate() {
        if c.id.is_empty() {
            c.id = format!("call_{i}");
        }
        if c.arguments.trim().is_empty() {
            c.arguments = "{}".into();
        }
    }
    answer.calls = calls.into_iter().filter(|c| !c.name.is_empty()).collect();
    Ok(answer)
}

/// The tool calls written into the text as Qwen's template writes them, one after another, in
/// their order, and the text without them. What cannot be read as a call stays in the text and
/// hides none after it; past [`MOST_CALLS`] none is taken.
fn written_calls(text: String) -> (Vec<ToolCall>, String) {
    const OPEN: &str = "<tool_call>";
    const CLOSE: &str = "</tool_call>";
    let mut calls = Vec::new();
    let mut kept = String::new();
    let mut left = text.as_str();
    while let Some(start) = left.find(OPEN).filter(|_| calls.len() < MOST_CALLS) {
        let inside = &left[start + OPEN.len()..];
        // A call never closed ends at the next that opens: what comes after it is not its own.
        let end = inside.find(CLOSE).filter(|end| inside.find(OPEN).is_none_or(|next| *end < next));
        match end.and_then(|end| Some((written_call(&inside[..end])?, end))) {
            Some((call, end)) => {
                calls.push(call);
                kept.push_str(&left[..start]);
                left = &inside[end + CLOSE.len()..];
            }
            None => {
                kept.push_str(&left[..start + OPEN.len()]);
                left = inside;
            }
        }
    }
    if calls.is_empty() {
        return (calls, text);
    }
    kept.push_str(left);
    (calls, kept.trim().to_string())
}

/// What stands between the marks of a written call, as the call it is.
fn written_call(body: &str) -> Option<ToolCall> {
    let body: Value = serde_json::from_str(body.trim()).ok()?;
    let name = body.get("name")?.as_str()?.to_string();
    let arguments = body.get("arguments").map(|a| a.to_string()).unwrap_or_else(|| "{}".into());
    Some(ToolCall { id: String::new(), name, arguments })
}

/// A tool for the model: a name, what it is for, and its parameters as JSON Schema properties
/// (`required` lists the ones it must give).
pub fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": {"type": "object", "properties": properties, "required": required},
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_written_as_text_is_a_call() {
        let (calls, rest) = written_calls("Siap.\n<tool_call>\n{\"name\": \"open_app\", \"arguments\": {\"name\": \"SpatiQuill\"}}\n</tool_call>".into());
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "open_app");
        assert_eq!(calls[0].arguments, "{\"name\":\"SpatiQuill\"}");
        assert_eq!(rest, "Siap.");
    }

    #[test]
    fn several_calls_written_as_text_are_all_calls_in_their_order() {
        let call = |name: &str| format!("<tool_call>\n{{\"name\": \"{name}\"}}\n</tool_call>\n");
        let text = format!("Both.\n{}<tool_call>{{half</tool_call>\n<tool_call>{{\"name\": \n{}", call("open_app"), call("recentre"));
        let answer = read_events(&[json!({"choices": [{"delta": {"content": text}}]})], true).unwrap();
        assert_eq!(answer.calls.iter().map(|c| (c.id.as_str(), c.name.as_str())).collect::<Vec<_>>(), [("call_0", "open_app"), ("call_1", "recentre")]);
        // What is no call stays in the text, and hid none after it.
        assert!(answer.text.starts_with("Both.") && answer.text.contains("{half</tool_call>"), "{}", answer.text);
        assert!(!answer.text.contains("recentre"), "{}", answer.text);
        // No call at all: the text as it was written. And never more than an answer may make.
        assert_eq!(written_calls(" a <tool_call> b ".into()), (Vec::new(), " a <tool_call> b ".to_string()));
        assert_eq!(written_calls(call("recentre").repeat(MOST_CALLS + 5)).0.len(), MOST_CALLS);
    }

    #[test]
    fn an_answer_becomes_a_message_with_its_calls() {
        let a = Answer { text: "ok".into(), calls: vec![ToolCall { id: "c1".into(), name: "recentre".into(), arguments: "{}".into() }], ..Default::default() };
        let m = a.message();
        assert_eq!(m["tool_calls"][0]["function"]["name"], "recentre");
        assert_eq!(m["role"], "assistant");
    }

    /// A server on this machine that answers every request with the head of a streamed answer and
    /// `first` as its first piece, and then nothing: a model gone quiet. It says on `told` when a
    /// request came, and when its connection was closed from the other end. Its address.
    fn gone_quiet(first: &'static str) -> (String, std::sync::mpsc::Receiver<&'static str>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let tell = tell.clone();
                std::thread::spawn(move || {
                    let mut stream = stream;
                    let mut request = Vec::new();
                    let mut buffer = [0u8; 4096];
                    loop {
                        let Ok(n) = stream.read(&mut buffer) else { return };
                        if n == 0 {
                            return;
                        }
                        request.extend_from_slice(&buffer[..n]);
                        let text = String::from_utf8_lossy(&request).to_string();
                        if let Some((head, body)) = text.split_once("\r\n\r\n") {
                            let length = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                            if body.len() >= length {
                                break;
                            }
                        }
                    }
                    let _ = tell.send("asked");
                    let event = json!({"choices": [{"delta": {"content": first}}]});
                    let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {event}\n\n").as_bytes());
                    let _ = stream.flush();
                    // Nothing more, until the other end goes.
                    loop {
                        match stream.read(&mut buffer) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                    }
                    let _ = tell.send("hung up");
                });
            }
        });
        (address, told)
    }

    fn ask() -> Ask {
        Ask { model: "a-model".into(), messages: vec![json!({"role": "user", "content": "hello?"})], tools: Vec::new(), max_tokens: 64, temperature: 0.0, thinking: false, effort: String::new() }
    }

    #[test]
    fn an_answer_called_off_stops_at_once_and_hangs_up_on_hemera() {
        let (base, told) = gone_quiet("Hello, ");
        let cancel = Cancel::new();
        let answering = {
            let cancel = cancel.clone();
            std::thread::spawn(move || converse_until(&Hemera::new(&base), &ask(), &cancel, |_| true))
        };
        assert_eq!(told.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), "asked");
        std::thread::sleep(std::time::Duration::from_millis(400));
        let called_off = std::time::Instant::now();
        cancel.cancel();
        let answer = answering.join().unwrap().unwrap();
        assert!(called_off.elapsed() < std::time::Duration::from_secs(1), "it stopped at once, not at its time: {:?}", called_off.elapsed());
        assert!(answer.cut, "called off is cut, as a stop between pieces is");
        assert_eq!(answer.text, "Hello, ", "what had come by then is kept");
        assert_eq!(told.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), "hung up", "hemera's end saw its connection close");
    }

    /// What `events` read as an answer, as a server would send them, `[DONE]` or not after.
    fn read_events(events: &[Value], done: bool) -> Result<Answer, String> {
        let mut body: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
        if done {
            body.push_str("data: [DONE]\n\n");
        }
        read(Box::new(std::io::Cursor::new(body.into_bytes())), |_| true, &|| false)
    }

    #[test]
    fn an_answer_that_breaks_off_is_trouble_not_an_answer() {
        let half = [json!({"choices": [{"delta": {"content": "The capital of"}}]}), json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c", "function": {"name": "type_text", "arguments": "{\"text\": \"rm"}}]}}]})];
        assert!(read_events(&half, false).unwrap_err().contains("broke off"));
        // Ended by [DONE], or by a reason it finished: whole.
        assert_eq!(read_events(&half[..1], true).unwrap().text, "The capital of");
        let finished = [half[0].clone(), json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})];
        assert_eq!(read_events(&finished, false).unwrap().text, "The capital of");
        // Why it ended is kept: cut off by the most it may write, a call half written.
        let long = [half[1].clone(), json!({"choices": [{"delta": {}, "finish_reason": "length"}]})];
        assert_eq!(read_events(&long, false).unwrap().finish, "length");
        assert_eq!(read_events(&finished, false).unwrap().finish, "stop");
        // A finish_reason of null, as every piece before the last carries, is not the end.
        let going = [json!({"choices": [{"delta": {"content": "Hi"}, "finish_reason": null}]})];
        assert!(read_events(&going, false).is_err());
    }

    #[test]
    fn a_call_s_index_out_of_reason_is_not_a_call() {
        let events = [
            json!({"choices": [{"delta": {"tool_calls": [{"index": 4000000000u64, "id": "x", "function": {"name": "recentre", "arguments": "{}"}}]}}]}),
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c", "function": {"name": "list_apps", "arguments": "{}"}}]}}]}),
        ];
        let answer = read_events(&events, true).unwrap();
        assert_eq!(answer.calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["list_apps"]);
    }

    #[test]
    fn an_answer_called_off_before_it_begins_asks_nothing() {
        let (base, told) = gone_quiet("Hello, ");
        let cancel = Cancel::new();
        cancel.cancel();
        let answer = converse_until(&Hemera::new(&base), &ask(), &cancel, |_| true).unwrap();
        assert!(answer.cut);
        assert!(answer.text.is_empty());
        assert!(told.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "nothing was sent");
    }

    #[test]
    fn an_answer_not_called_off_is_read_as_before() {
        // The server gone quiet ends its answer when the other end does; asked through
        // converse_until with a Cancel never used, the first piece arrives and a heard that
        // stops there ends it, uncut by any calling off, the connection let go of.
        let (base, told) = gone_quiet("Hello, ");
        let cancel = Cancel::new();
        let answer = converse_until(&Hemera::new(&base), &ask(), &cancel, |_| false).unwrap();
        assert_eq!(answer.text, "Hello, ");
        assert!(answer.cut);
        assert!(!cancel.cancelled());
        assert_eq!(told.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), "asked");
        assert_eq!(told.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), "hung up", "the answer dropped, its connection closes");
    }
}
