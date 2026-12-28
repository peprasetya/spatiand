//! What is said is the buddy's: with the log as it is by default (`info`), none of it is written
//! there, however ordinary the turn -- a phrase in the prompt already, a small model that did not
//! answer as it was told, a word put right by hand.

use std::io::{Read, Write};
use std::sync::Mutex;

use spatiand_voice::{dictation, glossary, Description, Hemera, VoiceSettings};

static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Kept;

impl log::Log for Kept {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        LINES.lock().unwrap().push(record.args().to_string());
    }
    fn flush(&self) {}
}

/// A hemera whose Whisper always writes `heard`, and whose small model always answers `answers`.
fn stand_in(heard: &'static str, answers: &'static str) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let mut buffer = [0u8; 65536];
                loop {
                    while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buffer) {
                            Ok(n) if n > 0 => bytes.extend_from_slice(&buffer[..n]),
                            _ => return,
                        }
                    }
                    let head = bytes.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                    let said = String::from_utf8_lossy(&bytes[..head]).to_lowercase();
                    let length: usize = said.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|l| l.trim().parse().ok()).unwrap_or(0);
                    while bytes.len() < head + length {
                        match stream.read(&mut buffer) {
                            Ok(n) if n > 0 => bytes.extend_from_slice(&buffer[..n]),
                            _ => return,
                        }
                    }
                    bytes.drain(..head + length);
                    let answer = if said.contains("transcriptions") {
                        serde_json::json!({ "text": heard })
                    } else {
                        serde_json::json!({"choices": [{"message": {"content": answers}}]})
                    }
                    .to_string();
                    let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{answer}", answer.len()).as_bytes());
                }
            });
        }
    });
    address
}

#[test]
fn nothing_said_is_written_to_the_log() {
    log::set_logger(&Kept).unwrap();
    log::set_max_level(log::LevelFilter::Info);
    let address = stand_in("my doctor said yesterday", "The patient told the doctor nothing at all");
    let hemera = Hemera::new(&address);
    let settings = VoiceSettings { hemera: address, ..VoiceSettings::default() };
    let mut terms = glossary::Terms::open(&settings);
    // The same thing said twice, to a terminal: in the last phrases already, and the small model
    // answers something else.
    let recent = vec!["My doctor said yesterday.".to_string()];
    let terminal = Description { kind: "terminal".into(), ..Default::default() };
    let written = dictation::write(&hemera, &settings, &mut terms, &terminal, &recent, &[0; 16_000]).unwrap();
    assert!(matches!(&written, dictation::Written::Words { text, .. } if text == "my doctor said yesterday"), "{written:?}");
    // A word put right by hand in a window.
    let folder = std::env::temp_dir().join(format!("spatiand-log-words-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("apps")).unwrap();
    let typed = ["I saw Passion at the clinic today".to_string()];
    let learnt = glossary::learn_from_edit(&folder.join("apps"), &[], &typed, "I saw Zorbimund at the clinic today");
    let _ = std::fs::remove_dir_all(&folder);
    assert_eq!(learnt, [("passion".to_string(), "Zorbimund".to_string())]);
    let lines = LINES.lock().unwrap().join("\n");
    assert!(!lines.is_empty(), "it does say what happened");
    for word in ["doctor", "patient", "Zorbimund", "Passion", "clinic"] {
        assert!(!lines.contains(word), "{word:?} is in the log:\n{lines}");
    }
}
