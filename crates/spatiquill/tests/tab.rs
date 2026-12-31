//! A tab's process (`spatiquill --tab`) as its window has it: started for real, with a shell in
//! a home of the test's own, spoken to over its standard input and output in the words of
//! `src/wire.rs` (written out here by hand: this is the other end of them).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

/// What a tab says, as far as these tests read it.
#[derive(Debug, Clone, PartialEq)]
enum Said {
    /// The screen's rows as text, and whether the program asked for pastes between brackets.
    Screen(Vec<String>, bool),
    Title(String),
    Folder(String, Vec<String>),
    Bell,
    Exited(i32),
    Copied(String),
    Other(u8),
}

struct Tab {
    child: Child,
    stdin: ChildStdin,
    said: Receiver<Said>,
    home: PathBuf,
    /// The last of each kind heard.
    screen: Vec<String>,
    bracketed: bool,
    titles: Vec<String>,
    folder: Option<(String, Vec<String>)>,
    exited: Option<i32>,
    copied: Vec<String>,
}

fn u16_at(b: &[u8], at: usize) -> usize {
    u16::from_le_bytes([b[at], b[at + 1]]) as usize
}
fn u32_at(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize
}
fn text_at(b: &[u8], at: &mut usize) -> String {
    let n = u32_at(b, *at);
    let text = String::from_utf8_lossy(&b[*at + 4..*at + 4 + n]).into_owned();
    *at += 4 + n;
    text
}

fn decode(tag: u8, b: &[u8]) -> Said {
    match tag {
        b'F' => {
            let (cols, rows) = (u16_at(b, 0), u16_at(b, 2));
            let cells = &b[18..];
            let rows = (0..rows)
                .map(|row| {
                    let line: String = (0..cols).map(|col| char::from_u32(u32_at(cells, (row * cols + col) * 12) as u32).unwrap_or(' ')).collect();
                    line.trim_end().to_string()
                })
                .collect();
            Said::Screen(rows, b[17] & 4 != 0)
        }
        b'T' => Said::Title(text_at(b, &mut 0)),
        b'D' => {
            let mut at = 0;
            let folder = text_at(b, &mut at);
            let n = u32_at(b, at);
            at += 4;
            Said::Folder(folder, (0..n).map(|_| text_at(b, &mut at)).collect())
        }
        b'C' => Said::Copied(text_at(b, &mut 0)),
        b'B' => Said::Bell,
        b'E' => Said::Exited(u32_at(b, 0) as i32),
        other => Said::Other(other),
    }
}

fn frame(tag: u8, body: &[u8]) -> Vec<u8> {
    [&[tag][..], &(body.len() as u32).to_le_bytes(), body].concat()
}

impl Tab {
    /// A tab with `shell` in a home of its own, 80 by 24.
    fn start(name: &str, shell: &str, env: &[(&str, &str)]) -> Tab {
        Tab::start_told(name, shell, env, &[])
    }

    /// The same, told `first` before it is told how big it is.
    fn start_told(name: &str, shell: &str, env: &[(&str, &str)], first: &[(u8, &[u8])]) -> Tab {
        let home = std::env::temp_dir().join(format!("spatiquill-tab-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("sub")).unwrap();
        std::fs::write(home.join("sub").join("a.txt"), b"").unwrap();
        std::fs::write(home.join("notes.txt"), b"").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_spatiquill"));
        command.arg("--tab").env("HOME", &home).env("SHELL", shell).env("PS1", "$ ").env_remove("ENV").env_remove("SPATIQUILL_FOLDER").env_remove("SPATIQUILL_TEST_PANIC").env_remove("PROMPT_COMMAND");
        for (key, value) in env {
            command.env(key, value);
        }
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (tx, said) = channel();
        std::thread::spawn(move || loop {
            let mut head = [0u8; 5];
            if stdout.read_exact(&mut head).is_err() {
                return;
            }
            let mut body = vec![0u8; u32_at(&head, 1)];
            if stdout.read_exact(&mut body).is_err() || tx.send(decode(head[0], &body)).is_err() {
                return;
            }
        });
        let mut tab = Tab { child, stdin, said, home, screen: Vec::new(), bracketed: false, titles: Vec::new(), folder: None, exited: None, copied: Vec::new() };
        first.iter().for_each(|(tag, body)| tab.tell(*tag, body));
        tab.tell(b'R', &[80u16.to_le_bytes(), 24u16.to_le_bytes(), 12u16.to_le_bytes(), 26u16.to_le_bytes()].concat());
        tab
    }

    fn tell(&mut self, tag: u8, body: &[u8]) {
        let _ = self.stdin.write_all(&frame(tag, body));
        let _ = self.stdin.flush();
    }

    /// Text pasted, as `ToTab::Paste`: typed, where the shell asked for no brackets.
    fn paste(&mut self, text: &[u8]) {
        self.tell(b'P', &[&(text.len() as u32).to_le_bytes()[..], text].concat());
    }

    /// A key that is a character, with Control held or not, as `ToTab::Key`.
    fn key(&mut self, c: char, control: bool) {
        self.key_with(c, (control as u8) << 1);
    }

    fn key_with(&mut self, c: char, held: u8) {
        let text = c.to_string();
        let body = [&[15u8][..], &0u32.to_le_bytes(), &[held], &(text.len() as u32).to_le_bytes(), text.as_bytes()].concat();
        self.tell(b'K', &body);
    }

    /// Hear the tab for `for_long`, or until `done` says so of what has been heard.
    fn hear(&mut self, for_long: Duration, done: impl Fn(&Tab) -> bool) -> bool {
        let until = Instant::now() + for_long;
        loop {
            if done(self) {
                return true;
            }
            match self.said.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Said::Screen(rows, bracketed)) => (self.screen, self.bracketed) = (rows, bracketed),
                Ok(Said::Title(title)) => self.titles.push(title),
                Ok(Said::Folder(folder, names)) => self.folder = Some((folder, names)),
                Ok(Said::Copied(text)) => self.copied.push(text),
                Ok(Said::Exited(code)) => self.exited = Some(code),
                Ok(_) => {}
                Err(_) => return done(self),
            }
        }
    }

    fn shows(&self, text: &str) -> bool {
        self.screen.iter().any(|row| row.contains(text))
    }

    /// The last line with anything on it: the shell's prompt, and what is typed at it.
    fn last_line(&self) -> &str {
        self.screen.iter().rev().find(|row| !row.is_empty()).map_or("", String::as_str)
    }

    /// Control-C at a shell's prompt with something typed there, until the shell has dealt with it:
    /// it has written its `prompt` anew, with nothing at it, and brackets pastes there. What comes
    /// before that may be read wrongly, in any terminal: bash and dash lose or mix up what arrives
    /// while they deal with an interrupt. On GitHub's machine a paste lost its first letter so.
    fn interrupt(&mut self, prompt: &str) {
        assert_ne!(self.last_line(), prompt, "nothing is typed: a new prompt could not be told from this one");
        self.key('c', true);
        assert!(self.hear(LONG, |t| t.last_line() == prompt && t.bracketed), "{:?}", self.screen);
    }

    fn title(&self) -> &str {
        self.titles.last().map_or("", String::as_str)
    }

    /// How often the kernel has let any thread of the tab's process run, by its own count:
    /// each time a thread that waited was woken, and each time one was made to give way.
    #[cfg(target_os = "linux")]
    fn switches(&self) -> u64 {
        let mut all = 0;
        for task in std::fs::read_dir(format!("/proc/{}/task", self.child.id())).unwrap().flatten() {
            let status = std::fs::read_to_string(task.path().join("status")).unwrap_or_default();
            for line in status.lines().filter(|l| l.contains("ctxt_switches")) {
                all += line.rsplit(char::is_whitespace).next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
            }
        }
        all
    }
}

impl Drop for Tab {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

const LONG: Duration = Duration::from_secs(10);

#[test]
fn a_tab_runs_what_is_typed_and_says_where_it_is_when_that_changes() {
    let mut tab = Tab::start("where", "/bin/sh", &[]);
    // As the kernel names it (a Mac's temporary folder is under /var, which is /private/var).
    let home = tab.home.canonicalize().unwrap().display().to_string();
    // At its first prompt: named by its folder, home, with the names in it.
    assert!(tab.hear(LONG, |t| t.title() == "~" && t.folder.is_some()), "{:?} {:?}", tab.titles, tab.screen);
    assert_eq!(tab.folder, Some((home.clone(), vec!["notes.txt".to_string(), "sub".to_string()])));
    tab.paste(b"echo $((6*7))-ok\n");
    assert!(tab.hear(LONG, |t| t.shows("42-ok")), "{:?}", tab.screen);
    // Into another folder: said after the prompt that follows, with no look every second.
    tab.paste(b"cd sub\n");
    assert!(tab.hear(LONG, |t| t.title() == "sub" && t.folder.as_ref().is_some_and(|f| f.0.ends_with("/sub"))), "{:?} {:?}", tab.titles, tab.folder);
    assert_eq!(tab.folder, Some((format!("{home}/sub"), vec!["a.txt".to_string()])));
    // A program that goes on: named a moment after Return, though it writes nothing.
    tab.paste(b"sleep 30\n");
    assert!(tab.hear(LONG, |t| t.title() == "sleep"), "{:?}", tab.titles);
    tab.key('c', true);
    assert!(tab.hear(LONG, |t| t.title() == "sub"), "{:?}", tab.titles);
    // A file made by a command is among the names once its prompt is back.
    tab.paste(b"touch b.txt\n");
    assert!(tab.hear(LONG, |t| t.folder.as_ref().is_some_and(|f| f.1 == ["a.txt", "b.txt"])), "{:?}", tab.folder);
    // And one made behind its back is there after a look is asked for (the window asks when it
    // is asked what it shows).
    std::fs::write(tab.home.join("sub").join("c.txt"), b"").unwrap();
    tab.tell(b'L', &[]);
    assert!(tab.hear(LONG, |t| t.folder.as_ref().is_some_and(|f| f.1 == ["a.txt", "b.txt", "c.txt"])), "{:?}", tab.folder);
    // The shell's end is the tab's, said.
    tab.paste(b"exit 3\n");
    assert!(tab.hear(LONG, |t| t.exited.is_some()));
    // On a Mac the shell is under `login`, as Terminal's is, and `login` ends with 0 whatever
    // the shell's status was: the tab's process can say only that it ended.
    if cfg!(not(target_os = "macos")) {
        assert_eq!(tab.exited, Some(3));
    }
}

#[test]
fn a_programs_title_of_any_length_is_passed_on_short() {
    let mut tab = Tab::start("title", "/bin/sh", &[]);
    assert!(tab.hear(LONG, |t| t.title() == "~"));
    tab.paste(b"printf '\\033]0;%s\\007' \"$(head -c 5000 /dev/zero | tr '\\0' a)\"\n");
    assert!(tab.hear(LONG, |t| t.title().starts_with("aaaa")), "{:?}", tab.titles);
    assert_eq!(tab.title(), "a".repeat(256));
    // And the tab goes on.
    tab.paste(b"echo still-$((1+1))\n");
    assert!(tab.hear(LONG, |t| t.shows("still-2")));
}

/// A tab with nothing happening in it does nothing at all: no thread of it runs, by the
/// kernel's count, over three seconds. (It woke twenty times a second to look whether the window
/// had said something, and read what runs in it and where every second.)
#[cfg(target_os = "linux")]
#[test]
fn an_idle_tab_sleeps() {
    let mut tab = Tab::start("idle", "/bin/sh", &[]);
    assert!(tab.hear(LONG, |t| t.title() == "~" && t.folder.is_some()));
    tab.paste(b"echo ready\n");
    assert!(tab.hear(LONG, |t| t.shows("ready")));
    // Past the look that follows the output, and whatever the shell does at its prompt.
    tab.hear(Duration::from_secs(1), |_| false);
    let before = tab.switches();
    tab.hear(Duration::from_secs(3), |_| false);
    let woken = tab.switches() - before;
    assert_eq!(woken, 0, "the tab's threads ran {woken} times in three idle seconds");
    // And it is awake at once for a key: of five typed, each into a tab gone idle again, the
    // middle one's echo is on the screen inside 20 ms (a key waited up to 50 ms, 25 at the
    // middle).
    let mut took = Vec::new();
    for n in 1..=5 {
        tab.key('x', false);
        let typed = Instant::now();
        let line = format!("$ {}", "x".repeat(n));
        assert!(tab.hear(LONG, |t| t.screen.iter().any(|row| row.ends_with(&line))), "{:?}", tab.screen);
        took.push(typed.elapsed());
        tab.hear(Duration::from_millis(400), |_| false);
    }
    took.sort();
    assert!(took[2] < Duration::from_millis(20), "keys took {took:?} to show");
}

/// A panic in the thread that reads the terminal ends the tab's process, which its window
/// shows as a tab that stopped: it was left on show as if it ran, hearing no key.
#[test]
fn a_panic_in_the_emulators_thread_ends_the_tab() {
    let mut tab = Tab::start("panic", "/bin/sh", &[("SPATIQUILL_TEST_PANIC", "1")]);
    assert!(tab.hear(LONG, |t| t.title() == "~"));
    tab.paste(b"printf '\\a'\n");
    let until = Instant::now() + LONG;
    let status = loop {
        match tab.child.try_wait().unwrap() {
            Some(status) => break status,
            None if Instant::now() > until => panic!("the tab is still running, ten seconds after its emulator panicked"),
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    // Not as a shell that finished: no word of an exit, and a status that is not success.
    tab.hear(Duration::from_millis(300), |_| false);
    assert_eq!(tab.exited, None);
    assert!(!status.success(), "{status:?}");
}

/// A paste with a Control-C in it, into a shell that brackets pastes: nothing of it runs. (The
/// terminal's driver made an interrupt of the Control-C, the shell's line editor left the paste,
/// and the line after it was run.) A Mac's /bin/bash is 3.2, which brackets no paste: there
/// zsh, the Mac's own shell, which does.
#[test]
fn a_pasted_control_c_runs_nothing() {
    let shell = if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/bash" };
    if !Path::new(shell).exists() {
        return;
    }
    let mut tab = Tab::start("paste", shell, &[]);
    assert!(tab.hear(LONG, |t| t.title() == "~"), "{:?} {:?}", tab.titles, tab.screen);
    // At its prompt, whatever this machine's shells say there.
    assert!(tab.hear(LONG, |t| t.bracketed && !t.last_line().is_empty()), "{:?}", tab.screen);
    tab.hear(Duration::from_millis(500), |_| false);
    let prompt = tab.last_line().to_string();
    let made = tab.home.join("pwned");
    tab.paste(format!("echo safe\x03\ntouch {}\n", made.display()).as_bytes());
    // On the line, as text.
    assert!(tab.hear(LONG, |t| t.shows("echo safe") && t.shows("touch ")), "{:?}", tab.screen);
    tab.hear(Duration::from_secs(1), |_| false);
    assert!(!made.exists(), "the paste's second line was run: {:?}", tab.screen);
    // And the same of the other bytes the driver acts on: quit, suspend, stop.
    tab.interrupt(&prompt);
    let made_2 = tab.home.join("pwned-2");
    tab.paste(format!("echo safe\x1c\x1a\x13\ntouch {}\n", made_2.display()).as_bytes());
    let lines = |t: &Tab| t.screen.iter().filter(|row| row.contains("echo safe")).count();
    assert!(tab.hear(LONG, |t| lines(t) == 2 && t.last_line() != prompt), "{:?}", tab.screen);
    tab.hear(Duration::from_secs(1), |_| false);
    assert!(!made_2.exists(), "{:?}", tab.screen);
    // The shell is there still, and not stopped: it runs what is typed.
    tab.interrupt(&prompt);
    tab.paste(b"echo alive-$((2+3))");
    tab.key('\r', false);
    assert!(tab.hear(LONG, |t| t.shows("alive-5")), "{:?}", tab.screen);
    // And by now it would have run what came before.
    assert!(!made.exists() && !made_2.exists(), "{:?}", tab.screen);
}

/// A shell started where nothing says what characters are (an application a Mac starts) reads a
/// letter with an accent as one letter.
#[test]
fn a_letter_typed_is_one_letter_where_nothing_says_the_locale() {
    if !Path::new("/bin/bash").exists() {
        return;
    }
    let mut tab = Tab::start("locale", "/bin/bash", &[("LANG", ""), ("LC_ALL", ""), ("LC_CTYPE", "")]);
    assert!(tab.hear(LONG, |t| t.title() == "~"));
    tab.hear(Duration::from_millis(500), |_| false);
    tab.paste("x=\u{e9}\u{65e5}; echo \"letters: ${#x}\"".as_bytes());
    tab.key('\r', false);
    assert!(tab.hear(LONG, |t| t.screen.iter().any(|row| row.starts_with("letters: "))), "{:?}", tab.screen);
    assert!(tab.shows("letters: 2"), "{:?}", tab.screen);
}

/// A shell that is not there any more: a terminal all the same, that says so.
#[test]
fn a_shell_that_is_not_there_leaves_a_terminal_to_type_in() {
    let mut tab = Tab::start("noshell", "/opt/nowhere at all/fish", &[]);
    assert!(tab.hear(LONG, |t| t.shows("/opt/nowhere at all/fish is not there to be started. This is /bin/sh.")), "{:?}", tab.screen);
    tab.paste(b"echo $((6*7))-ok $SHELL\n");
    assert!(tab.hear(LONG, |t| t.shows("42-ok /bin/sh")), "{:?}", tab.screen);
    assert!(tab.hear(LONG, |t| t.title() == "~"), "{:?}", tab.titles);
}

/// Control-C with something selected copies it, and held a little long still only copies: its
/// repeats interrupted the program that was running.
#[test]
fn a_control_c_held_that_copied_does_not_interrupt() {
    const CONTROL_C: u8 = 2 | 8; // Control held, and the copy asked for first
    const REPEAT: u8 = 32;
    let mut tab = Tab::start("held", "/bin/sh", &[]);
    assert!(tab.hear(LONG, |t| t.title() == "~"));
    std::fs::write(tab.home.join("held.sh"), "trap 'echo interrupted; exit' INT\necho pick-this\nwhile :; do sleep 0.1; done\n").unwrap();
    tab.paste(b"clear; sh held.sh\n");
    assert!(tab.hear(LONG, |t| t.screen.first().is_some_and(|row| row == "pick-this")), "{:?}", tab.screen);
    tab.tell(b'Y', &[0, 0, 0, 0, 0]);
    tab.tell(b'Z', &[8, 0, 0, 0, 1]);
    tab.key_with('c', CONTROL_C);
    (0..20).for_each(|_| tab.key_with('c', CONTROL_C | REPEAT));
    assert!(tab.hear(LONG, |t| !t.copied.is_empty()));
    tab.hear(Duration::from_millis(700), |_| false);
    assert_eq!(tab.copied, ["pick-this"]);
    assert!(!tab.shows("interrupted"), "{:?}", tab.screen);
    // Pressed again it is the interrupt.
    tab.key_with('c', CONTROL_C);
    assert!(tab.hear(LONG, |t| t.shows("interrupted")), "{:?}", tab.screen);
}

/// What a program writes to the clipboard is taken from the tab in use and from no other: dropped,
/// and not kept for when the tab is in use again. What a person copies is copied from any.
#[test]
fn a_program_writes_the_clipboard_only_from_the_tab_in_use() {
    // The script that writes a word there, and shows another once it has.
    let script = "printf '\\033]52;c;%s\\007' \"$(printf %s \"$1\" | base64)\"; echo \"$1-written\"\n";
    let write = |tab: &mut Tab, word: &str| {
        tab.paste(format!("sh copy.sh {word}\n").as_bytes());
        let shown = format!("{word}-written");
        assert!(tab.hear(LONG, |t| t.screen.iter().any(|row| *row == shown)), "{:?}", tab.screen);
        tab.hear(Duration::from_millis(200), |_| false);
    };
    let mut tab = Tab::start("osc52", "/bin/sh", &[]);
    assert!(tab.hear(LONG, |t| t.title() == "~"));
    std::fs::write(tab.home.join("copy.sh"), script).unwrap();
    // Never told that it has the keys: a tab opened behind another.
    write(&mut tab, "one");
    assert!(tab.copied.is_empty(), "{:?}", tab.copied);
    tab.tell(b'F', &[1]);
    write(&mut tab, "two");
    assert_eq!(tab.copied, ["two"]);
    tab.tell(b'F', &[0]);
    write(&mut tab, "three");
    tab.tell(b'F', &[1]);
    tab.hear(Duration::from_millis(500), |_| false);
    assert_eq!(tab.copied, ["two"]);
    write(&mut tab, "four");
    assert_eq!(tab.copied, ["two", "four"]);
    // A person's copy, of the first word on the screen's first row, whatever has the keys.
    tab.tell(b'F', &[0]);
    let word = tab.screen[0].split(' ').next().unwrap().to_string();
    tab.tell(b'Y', &[0, 0, 0, 0, 0]);
    tab.tell(b'Z', &[word.len() as u8 - 1, 0, 0, 0, 1]);
    tab.tell(b'C', &[]);
    assert!(tab.hear(LONG, |t| t.copied.len() == 3), "{:?}", tab.copied);
    assert_eq!(tab.copied[2], word);
    // The last a shell does before it ends.
    tab.paste(b"sh copy.sh five; sleep 0.3; exit\n");
    assert!(tab.hear(LONG, |t| t.exited.is_some()));
    assert_eq!(tab.copied.len(), 3, "{:?}", tab.copied);
}

/// A window can have the keys before it knows how big its text is: its tab, told so first, is
/// the one in use, and what a program copies in it is taken.
#[test]
fn a_tab_told_it_has_the_keys_before_its_size_has_them() {
    let mut tab = Tab::start_told("osc52-first", "/bin/sh", &[], &[(b'F', &[1])]);
    assert!(tab.hear(LONG, |t| t.title() == "~"));
    tab.paste(b"printf '\\033]52;c;Zmlyc3Q=\\007'\n");
    assert!(tab.hear(LONG, |t| t.copied == ["first"]), "{:?}", tab.copied);
}

/// Whether a paste would be typing is said with the screen: by a shell that brackets pastes at its
/// prompt it is not, by one that does not it is, and while a program writes without end the
/// window hears of a change as soon as of any screen.
#[test]
fn whether_a_paste_is_typing_is_told_with_the_screen() {
    let mut tab = Tab::start("bracketed", "/bin/sh", &[]);
    assert!(tab.hear(LONG, |t| t.title() == "~" && t.shows("$")));
    assert!(!tab.bracketed);
    tab.paste(b"printf '\\033[?2004h'; sleep 1; printf '\\033[?2004l'\n");
    assert!(tab.hear(LONG, |t| t.bracketed));
    assert!(tab.hear(LONG, |t| !t.bracketed));
    let flood = "yes writing-on & sleep 1; printf '\\033[?2004h'; : > on; sleep 1; kill $!\n";
    std::fs::write(tab.home.join("flood.sh"), flood).unwrap();
    tab.paste(b"sh flood.sh\n");
    let on = tab.home.join("on");
    assert!(tab.hear(LONG, |_| on.exists()));
    let written = Instant::now();
    assert!(tab.hear(LONG, |t| t.bracketed));
    println!("told {:?} after it was written", written.elapsed());
    assert!(written.elapsed() < Duration::from_millis(500), "{:?}", written.elapsed());
}

/// The view a little up the lines kept, and a program that scrolls a part of the screen under a
/// line it keeps at the top (a build with its state in the first row): the text read stays where
/// it is, and the tab goes on. (Each line scrolled there moved the view one further up, though no
/// line had been added to what is kept: past its top, into rows that are none, and the tab ended
/// with its shell.)
#[test]
fn a_part_of_the_screen_scrolled_leaves_the_view_where_it_is() {
    let mut tab = Tab::start("region", "/bin/sh", &[]);
    assert!(tab.hear(LONG, |t| t.title() == "~"));
    let script = "i=0; while [ $i -lt 60 ]; do echo line-$i.; i=$((i+1)); done\n\
        while [ ! -e go ]; do sleep 0.1; done\n\
        printf '\\033[2;24r\\033[24;1H'; i=0; while [ $i -lt 2000 ]; do echo; i=$((i+1)); done\n\
        printf '\\033[r\\033[24;1Hregion-%s' over; touch over; sleep 1\n";
    std::fs::write(tab.home.join("region.sh"), script).unwrap();
    tab.paste(b"sh region.sh\n");
    assert!(tab.hear(LONG, |t| t.shows("line-59.")), "{:?}", tab.screen);
    tab.tell(b'S', &5i32.to_le_bytes());
    assert!(tab.hear(LONG, |t| !t.shows("line-59.") && t.shows("line-50.")), "{:?}", tab.screen);
    let (home, before) = (tab.home.clone(), tab.screen[0].clone());
    std::fs::write(home.join("go"), b"").unwrap();
    assert!(tab.hear(LONG, |_| home.join("over").exists()), "the program did not come to its end");
    tab.hear(Duration::from_millis(400), |_| false);
    assert_eq!(tab.child.try_wait().unwrap(), None, "the tab has ended");
    assert_eq!(tab.screen[0], before);
    // And down at the foot the program's end is there.
    tab.tell(b'S', &i32::MIN.to_le_bytes());
    assert!(tab.hear(LONG, |t| t.shows("region-over")), "{:?}", tab.screen);
}

/// What a program writes for ever is not kept for ever: the tab's memory, after three seconds of
/// each, is what a terminal needs. The programs are the system's `yes` and `tr`, whose writing is
/// as fast as the terminal takes it.
#[cfg(target_os = "linux")]
#[test]
fn a_program_that_writes_without_end_does_not_fill_the_memory() {
    let cases: [(&str, &str); 8] = [
        ("text", "yes"),
        ("bells", "tr '\\0' '\\007' </dev/zero"),
        ("titles", "yes \"$(printf '\\033]0;a title of a program\\007')\""),
        ("copies", "yes \"$(printf '\\033]52;c;aGVsbG8gdGhlcmUsIGhlbGxvIHRoZXJl\\007')\""),
        // Asked who it is, for ever, by a program that never reads the answer.
        ("answers", "stty raw -echo; yes \"$(printf '\\033[c\\033[6n\\033]10;?\\007')\""),
        // A link of four thousand letters for each letter shown.
        ("links", "yes \"$(printf '\\033]8;;http://%s\\007x' $(head -c 4000 /dev/zero | tr '\\0' a))\" | tr -d '\\n'"),
        // A string that never ends, and marks of no width on one letter.
        ("string", "printf '\\033]1337;File='; yes aaaaaaaaaaaaaaaaaaaaaaaa | tr -d '\\n'"),
        ("marks", "printf e; yes \"$(printf '\\314\\201\\314\\201\\314\\201\\314\\201\\314\\201\\314\\201')\" | tr -d '\\n'"),
    ];
    let mut grown = Vec::new();
    for (name, program) in cases {
        let mut tab = Tab::start(name, "/bin/sh", &[]);
        assert!(tab.hear(LONG, |t| t.title() == "~"));
        // In use, so that its copies are taken.
        tab.tell(b'F', &[1]);
        std::fs::write(tab.home.join("flood.sh"), program).unwrap();
        tab.paste(b"sh flood.sh\n");
        tab.hear(Duration::from_secs(3), |_| false);
        assert_eq!(tab.child.try_wait().unwrap(), None, "{name}: the tab has ended");
        let status = std::fs::read_to_string(format!("/proc/{}/status", tab.child.id())).unwrap();
        let megabytes = status.lines().find_map(|l| l.strip_prefix("VmHWM:")).and_then(|l| l.trim().split(' ').next()?.parse::<u64>().ok()).unwrap() / 1024;
        println!("{name}: {megabytes} MB");
        grown.push((name, megabytes));
    }
    assert!(grown.iter().all(|(_, megabytes)| *megabytes < 150), "{grown:?}");
}
