//! The hemera client against a server on this machine: hemera's own words for a refusal, a
//! server that is not there, a large answer, a time limit, a redirect. Written when ureq 2 was
//! replaced by ureq 3, and run against both, so that what a caller sees stayed the same.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use spatiand_voice::hemera::{Hemera, Message};

/// A server on 127.0.0.1 answering each request by writing what `answer` likes to the
/// connection (the request's head and body as text), one request a connection; its address,
/// and the requests it saw.
fn serve(answer: impl Fn(&str, &mut dyn Write) + Send + Sync + 'static) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let answer = Arc::new(answer);
    let kept = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let (seen, answer) = (kept.clone(), answer.clone());
            std::thread::spawn(move || {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut byte).unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_string();
                let length = head
                    .lines()
                    .find_map(|line| line.split_once(':').filter(|(name, _)| name.eq_ignore_ascii_case("content-length")))
                    .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                let mut body = vec![0; length];
                let _ = stream.read_exact(&mut body);
                let request = head + &String::from_utf8_lossy(&body);
                seen.lock().unwrap().push(request.clone());
                answer(&request, &mut stream);
            });
        }
    });
    (address, seen)
}

fn reply(out: &mut dyn Write, status: &str, content_type: &str, body: &[u8]) {
    let _ = out.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
    let _ = out.write_all(body);
}

fn path(request: &str) -> &str {
    request.split_whitespace().nth(1).unwrap_or("")
}

/// A refusal is said in hemera's own words, and a refusal without any by its number.
#[test]
fn a_refusal_is_said_in_hemeras_words() {
    let (address, _) = serve(|request, out| match path(request) {
        "/v1/chat/completions" => reply(out, "503 Service Unavailable", "application/json", br#"{"error":"the model is still loading"}"#),
        "/v1/audio/speech" => reply(out, "500 Internal Server Error", "application/json", br#"{"error":"no such voice"}"#),
        _ => reply(out, "404 Not Found", "text/plain", b"nothing here"),
    });
    let hemera = Hemera::new(&address);
    let said = hemera.complete("m", &[Message::user("hi")], 8, Duration::from_secs(5)).unwrap_err();
    assert_eq!(said, "the model is still loading");
    assert_eq!(hemera.get_json("/nothing").unwrap_err(), "hemera answered 404");
    assert_eq!(hemera.models("text").unwrap_err(), "hemera answered 404");
    let streamed = hemera.post_stream("/v1/audio/speech", &json!({}), Duration::from_secs(5));
    assert_eq!(streamed.err().unwrap(), "no such voice");
}

#[test]
fn a_server_not_there_is_said_to_be_unreachable() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let hemera = Hemera::new(&format!("http://127.0.0.1:{port}/"));
    let said = hemera.get_json("/v1/models").unwrap_err();
    assert!(said.starts_with(&format!("hemera at http://127.0.0.1:{port} could not be reached (")), "{said}");
    assert!(said.contains("Connection refused"), "{said}");
}

/// Speech comes back as base64 inside JSON, and a long answer is many megabytes: read whole,
/// as ureq 2 read JSON with no limit (ureq 3's own is 10 MB). The streamed answer likewise.
#[test]
fn a_large_answer_is_read_whole() {
    let audio = "QUJD".repeat(8 * 1024 * 1024); // 32 MB of base64
    let big = Arc::new(format!(r#"{{"audio":"{audio}","data":[{{"id":"voxcpm2","hemera":{{"kind":"speech"}}}},{{"id":"qwen","hemera":{{"kind":"text"}}}}]}}"#));
    let stream: Arc<Vec<u8>> = Arc::new((0..20_000_000u32).map(|i| (i % 253) as u8).collect());
    let (served, streamed) = (big.clone(), stream.clone());
    let (address, seen) = serve(move |request, out| match path(request) {
        "/v1/audio/speech" => reply(out, "200 OK", "text/event-stream", &streamed),
        _ => reply(out, "200 OK", "application/json", served.as_bytes()),
    });
    let hemera = Hemera::new(&address);
    let answer = hemera.post_json("/v1/audio/speech-json", &json!({"input": "hello"}), Duration::from_secs(60)).unwrap();
    assert_eq!(answer["audio"].as_str().map(str::len), Some(audio.len()));
    assert_eq!(hemera.get_json("/v1/models").unwrap()["data"][1]["id"], "qwen");
    assert_eq!(hemera.models("speech").unwrap(), vec!["voxcpm2".to_string()]);
    let mut got = Vec::new();
    hemera.post_stream("/v1/audio/speech", &json!({"input": "hello"}), Duration::from_secs(60)).unwrap().read_to_end(&mut got).unwrap();
    assert!(got == *stream, "the streamed answer came back changed ({} bytes)", got.len());
    let asked = seen.lock().unwrap().iter().find(|r| r.starts_with("POST /v1/audio/speech ")).cloned().unwrap();
    assert!(asked.to_ascii_lowercase().contains("accept: text/event-stream"), "{asked}");
}

/// A call's time is all of it, the answer's body too: a server that sends its head at once and
/// then a byte now and then is given up on when the time is out.
#[test]
fn a_calls_time_covers_its_whole_answer() {
    let (address, _) = serve(|_, out| {
        let _ = out.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1000\r\n\r\n{\"text\":\"");
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(100));
            if out.write_all(b"a").is_err() {
                return;
            }
        }
    });
    let hemera = Hemera::new(&address);
    let started = Instant::now();
    let said = hemera.post_json("/v1/chat/completions", &json!({}), Duration::from_millis(1500)).unwrap_err();
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(1400) && took < Duration::from_secs(4), "{took:?}: {said}");
    assert!(said.starts_with("hemera's answer was not readable: "), "{said}");
}

/// Four redirects followed, not five: ureq 2's default.
#[test]
fn four_redirects_are_followed_and_not_five() {
    let (address, _) = serve(|request, out| match path(request).strip_prefix("/hop/").and_then(|n| n.parse::<u32>().ok()) {
        Some(0) => reply(out, "200 OK", "application/json", b"{}"),
        Some(n) => {
            let _ = out.write_all(format!("HTTP/1.1 302 Found\r\nLocation: /hop/{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", n - 1).as_bytes());
        }
        None => reply(out, "404 Not Found", "text/plain", b""),
    });
    let hemera = Hemera::new(&address);
    assert!(hemera.get_json("/hop/4").is_ok());
    assert!(hemera.get_json("/hop/5").is_err());
}

/// Every chat request carries the thinking fields its model takes, learnt from hemera's list once
/// (2026-12-15): the assistant's answer at the role's effort, the quick asks not thinking, a
/// translation not thinking, and nothing for a model that does not think.
#[test]
fn every_chat_request_thinks_as_its_model_takes_it() {
    use spatiand_voice::chat::{converse, Ask};
    use spatiand_voice::hemera::Cancel;
    let models = br#"{"data": [
        {"id": "qwen4", "hemera": {"kind": "text", "thinking": {"on": true, "efforts": ["xhigh", "high", "low", "off"], "default": "high", "switch": true}}},
        {"id": "neo", "hemera": {"kind": "text", "thinking": {"on": true, "switch": true}}},
        {"id": "inkling", "hemera": {"kind": "text", "thinking": {"efforts": ["none", "minimal", "max"], "default": "minimal", "switch": false}}},
        {"id": "plain", "hemera": {"kind": "text"}},
        {"id": "whisper", "hemera": {"kind": "transcription"}}
    ]}"#;
    let (address, seen) = serve(move |request, out| match path(request) {
        "/v1/models" => reply(out, "200 OK", "application/json", models),
        _ if request.contains("\"stream\":true") => {
            reply(out, "200 OK", "text/event-stream", b"data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
        }
        _ => reply(out, "200 OK", "application/json", br#"{"choices":[{"message":{"content":"en"}}]}"#),
    });
    let hemera = Hemera::new(&address);
    let sent = |seen: &Arc<Mutex<Vec<String>>>| -> serde_json::Value {
        let last = seen.lock().unwrap().iter().rev().find(|r| r.starts_with("POST /v1/chat/completions")).cloned().unwrap();
        serde_json::from_str(last.split_once("\r\n\r\n").unwrap().1).unwrap()
    };
    let thinking = |r: &serde_json::Value| (r.get("reasoning_effort").cloned(), r.pointer("/chat_template_kwargs/enable_thinking").cloned());
    // A quick ask: qwen4's "off", neo's switch, inkling's "none", nothing for the plain one.
    hemera.complete("qwen4", &[Message::user("hi")], 4, Duration::from_secs(5)).unwrap();
    assert_eq!(thinking(&sent(&seen)), (Some(json!("off")), None));
    hemera.complete("neo", &[Message::user("hi")], 4, Duration::from_secs(5)).unwrap();
    assert_eq!(thinking(&sent(&seen)), (None, Some(json!(false))));
    hemera.complete("inkling", &[Message::user("hi")], 4, Duration::from_secs(5)).unwrap();
    assert_eq!(thinking(&sent(&seen)), (Some(json!("none")), None));
    hemera.complete("plain", &[Message::user("hi")], 4, Duration::from_secs(5)).unwrap();
    assert_eq!(thinking(&sent(&seen)), (None, None));
    // The clean-up at its effort; a word its model does not take is its own way.
    hemera.complete_thinking("qwen4", &[Message::user("hi")], 4, Duration::from_secs(5), "low").unwrap();
    assert_eq!(thinking(&sent(&seen)), (Some(json!("low")), None));
    hemera.complete_thinking("neo", &[Message::user("hi")], 4, Duration::from_secs(5), "xhigh").unwrap();
    assert_eq!(thinking(&sent(&seen)), (None, Some(json!(false))));
    // The assistant's answers: the everyday at "off", the larger at "" (its model's default).
    let ask = |model: &str, effort: &str, larger: bool| Ask {
        model: model.into(),
        messages: vec![json!({"role": "user", "content": "hi"})],
        tools: Vec::new(),
        max_tokens: 8,
        temperature: 0.0,
        thinking: larger,
        effort: effort.into(),
    };
    converse(&hemera, &ask("qwen4", "off", false), |_| true).unwrap();
    assert_eq!(thinking(&sent(&seen)), (Some(json!("off")), None));
    converse(&hemera, &ask("qwen4", "", true), |_| true).unwrap();
    assert_eq!(thinking(&sent(&seen)), (None, Some(json!(true))));
    converse(&hemera, &ask("qwen4", "xhigh", true), |_| true).unwrap();
    assert_eq!(thinking(&sent(&seen)), (Some(json!("xhigh")), None));
    converse(&hemera, &ask("neo", "on", false), |_| true).unwrap();
    assert_eq!(thinking(&sent(&seen)), (None, Some(json!(true))));
    // A translation: two quick asks.
    hemera.translate("inkling", "Diskon", "en", "id", &Cancel::new()).unwrap();
    assert_eq!(thinking(&sent(&seen)), (Some(json!("none")), None));
    // hemera's list was asked once for all of it, and its models are offered with their thinking.
    assert_eq!(seen.lock().unwrap().iter().filter(|r| r.starts_with("GET /v1/models")).count(), 1);
    let offered = hemera.models_thinking("text").unwrap();
    assert_eq!(offered.iter().map(|(n, t)| (n.as_str(), t.as_ref().map(|t| t.choices().len()))).collect::<Vec<_>>(), [("qwen4", Some(4)), ("neo", Some(2)), ("inkling", Some(3)), ("plain", None)]);
}

/// With hemera's list not to be had, the requests are as they always were: the switch, at the
/// role's own way.
#[test]
fn without_hemera_s_list_the_switch_is_as_before() {
    let (address, seen) = serve(|request, out| match path(request) {
        "/v1/models" => reply(out, "500 Internal Server Error", "application/json", br#"{"error":"busy"}"#),
        _ => reply(out, "200 OK", "application/json", br#"{"choices":[{"message":{"content":"ok"}}]}"#),
    });
    let hemera = Hemera::new(&address);
    hemera.complete_thinking("qwen4", &[Message::user("hi")], 4, Duration::from_secs(5), "high").unwrap();
    hemera.complete("qwen4", &[Message::user("hi")], 4, Duration::from_secs(5)).unwrap();
    let seen = seen.lock().unwrap();
    let chats: Vec<serde_json::Value> = seen.iter().filter(|r| r.starts_with("POST")).map(|r| serde_json::from_str(r.split_once("\r\n\r\n").unwrap().1).unwrap()).collect();
    assert!(chats.iter().all(|c| c["chat_template_kwargs"]["enable_thinking"] == false && c.get("reasoning_effort").is_none()), "{chats:?}");
    // Not asked again at once: the next need after a while asks again.
    assert_eq!(seen.iter().filter(|r| r.starts_with("GET /v1/models")).count(), 1);
}

/// An address with a name and a password in it, of a hemera that is not there: what is said of it
/// is written to the logs and shown on the AI card, and names neither.
#[test]
fn what_is_said_of_a_hemera_out_of_reach_has_no_password_in_it() {
    for address in ["http://me:hunter2@127.0.0.1:1", "http://me:hunter2@127.0.0.1:1:2", "http://me:hunter2@ bad"] {
        let why = Hemera::new(address).get_json("/v1/models").unwrap_err();
        assert!(why.contains("could not be reached") && !why.contains("hunter2"), "{why}");
    }
}
