//! A notepad with nothing drawn but its ground: a window that takes what is typed into it and
//! answers the room's `describe` with that text. For rigs of dictation (`tools/glossary-e2e.py`).
//!
//! ```text
//! SPATIAND_CLIENT=target/debug/examples/notepad NOTEPAD_TITLE="Zorbiand notes" \
//!     NOTEPAD_TEXT=/path/text.log NOTEPAD_EDIT=/path/edit SPATIAND_BACKEND=snapshot spatiand
//! ```
//!
//! `NOTEPAD_TITLE` is its title ("Notepad" if unset). `NOTEPAD_TEXT=<file>`: its whole text is
//! appended to the file, as one JSON string a line, each time it changes. `NOTEPAD_EDIT=<file>`:
//! a hand from outside -- before each `describe` is answered, a file there is read as lines
//! `old=>new`, each replacing the whole word `old` in the text, and removed.

use spatiand_app::{App, Description, Event, Key};

fn main() -> Result<(), String> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let title = std::env::var("NOTEPAD_TITLE").unwrap_or_else(|_| "Notepad".into());
    let text_log = std::env::var_os("NOTEPAD_TEXT");
    let edit = std::env::var_os("NOTEPAD_EDIT");
    let mut app = App::connect("id.prasetya.spatiand.notepad")?;
    let window = app.open(&title, (800, 500));
    let mut text = String::new();
    let mut drawn = false;

    let keep = |text: &str| {
        if let Some(path) = &text_log {
            let line = format!("{}\n", Description { text: text.to_string(), ..Default::default() }.to_json());
            let _ = std::io::Write::write_all(&mut std::fs::OpenOptions::new().create(true).append(true).open(path).expect("NOTEPAD_TEXT"), line.as_bytes());
        }
    };

    loop {
        let mut changed = false;
        for event in app.wait(None)? {
            match event {
                Event::CloseRequested { .. } | Event::Quit { .. } => return Ok(()),
                Event::Ready { .. } => drawn = false,
                Event::Resized { width, height, .. } => {
                    app.resize(window, (width, height));
                    drawn = false;
                }
                // Brought back from being put away: drawn at once, as it is now.
                Event::Away { away, .. } => {
                    log::info!("notepad: {}", if away { "put away" } else { "brought back" });
                    drawn = away;
                }
                Event::Key { key, pressed: true, text: typed, .. } => match key {
                    Key::Backspace => changed |= text.pop().is_some(),
                    Key::Enter => {
                        text.push('\n');
                        changed = true;
                    }
                    _ => {
                        if let Some(typed) = typed.filter(|t| !t.chars().any(char::is_control)) {
                            text.push_str(&typed);
                            changed = true;
                        }
                    }
                },
                Event::Describe { window: asked } => {
                    // The hand's edit, in place before the room is answered.
                    if let Some(path) = &edit {
                        if let Ok(lines) = std::fs::read_to_string(path) {
                            let _ = std::fs::remove_file(path);
                            for line in lines.lines() {
                                if let Some((old, new)) = line.split_once("=>") {
                                    let edited = replace_word(&text, old.trim(), new.trim());
                                    log::info!("notepad: {:?} made {:?} by hand", old.trim(), new.trim());
                                    if edited != text {
                                        text = edited;
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                    if changed {
                        keep(&text);
                        changed = false;
                    }
                    app.describe(asked, &Description { kind: "text".into(), app: "Notepad".into(), title: title.clone(), text: text.clone(), ..Default::default() });
                }
                _ => {}
            }
        }
        if changed {
            keep(&text);
        }
        if !drawn {
            // A plain light ground: blue, green, red, alpha.
            app.show_pixels(window, |px| px.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[0xF0, 0xF4, 0xF6, 0xFF])))?;
            drawn = true;
        }
    }
}

/// `text` with every whole word `old` made `new`.
fn replace_word(text: &str, old: &str, new: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        out.push_str(if word == old { new } else { word });
        word.clear();
    };
    for c in text.chars() {
        if c.is_alphanumeric() {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}
