//! **Whether the last of an application's programs has ended**, for the session to be told
//! (`spatiand_stream::HostMessage::Exited`): what it keeps for an application of which no window is open is over then.
//!
//! The kernel tells this host of the end of what it started, and that is seldom the last: VS Code's `code` ends once
//! the editor runs. So when no more of that is here, every process is looked at for whose it is (`whose`), and where some
//! are the application's still, they are waited for, asleep, and it is looked again. That is done on a thread, one for an
//! application that is being followed so, and what it finds is taken by the main loop, which alone knows whose a process is.
//!
//! What an application leaves behind for good, as a service of its own that goes on in the background, is one of its
//! programs too: until that ends, it has not.

use std::collections::HashSet;
use std::io;
use std::os::fd::AsRawFd;
use std::sync::mpsc::{channel, Receiver, Sender};

use crate::bus;
use crate::whose::{began, descriptor_of, everything_here, whose, Keys, Process, Started};

type Here = Vec<(Vec<Process>, String)>;

pub struct Ending {
    found: Receiver<(String, io::Result<Here>)>,
    tell: Sender<(String, io::Result<Here>)>,
    /// Those that are followed.
    followed: HashSet<String>,
    /// None of their programs is here any more, but a window of theirs is on its way out yet.
    windows: HashSet<String>,
}

impl Ending {
    pub fn new() -> Ending {
        let (tell, found) = channel();
        Ending { found, tell, followed: HashSet::new(), windows: HashSet::new() }
    }

    /// One of the programs that this host started for `app` has ended: it is followed, if that was the last of them.
    pub fn one_has(&mut self, started: &Started, app: &str) {
        if !started.iter().any(|(_, of)| of == app) && self.followed.insert(app.to_string()) {
            self.look(app.to_string(), Vec::new());
        }
    }

    /// Look at what is here once these have ended.
    fn look(&mut self, app: String, after: Vec<(i32, Option<u64>)>) {
        let (tell, followed) = (self.tell.clone(), app.clone());
        let looks = move || {
            // One after the other: all are waited for, and the last is looked for anew.
            for (pid, since) in after {
                let Ok(program) = descriptor_of(pid) else { continue };
                // (Not one that has its number by now.)
                if began(pid) == since {
                    bus::wait(&[program.as_raw_fd()], libc::POLLIN, None);
                }
            }
            let _ = tell.send((app, everything_here()));
            crate::wake::up();
        };
        if let Err(e) = std::thread::Builder::new().name("ending".into()).spawn(looks) {
            log::warn!("no thread to follow {followed}'s programs to their end: {e}");
            self.followed.remove(&followed);
        }
    }

    /// The applications that have ended since it was last asked, and of which no window is `open` either.
    pub fn have(&mut self, started: &Started, keys: &Keys, open: impl Fn(&str) -> bool) -> Vec<String> {
        while let Ok((app, here)) = self.found.try_recv() {
            let left: Vec<(i32, Option<u64>)> = match here {
                Ok(here) => here.iter().filter(|(line, _)| whose(line, started, keys).as_ref() == Some(&app)).filter_map(|(line, _)| Some((line.first()?.pid, line[0].began))).collect(),
                Err(e) => {
                    log::warn!("whether {app} has ended is not known: the processes here cannot be read: {e}");
                    self.followed.remove(&app);
                    continue;
                }
            };
            if left.is_empty() {
                self.followed.remove(&app);
                self.windows.insert(app);
            } else {
                self.look(app, left);
            }
        }
        self.windows.extract_if(|app| !open(app)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::whose::KEY;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// **An application has ended when the last of its programs has**, the one that was started having ended long before,
    /// and when its windows are gone.
    #[test]
    fn an_application_has_ended_with_the_last_of_its_programs() {
        let (mut started, mut keys, mut ending) = (Started::default(), Keys::default(), Ending::new());
        let key = keys.cut("editor").unwrap();
        // What was started ends at once, and leaves the editor.
        let start = |leaves: &str| Command::new("sh").args(["-c", leaves]).env(KEY, &key).stdout(Stdio::piped()).spawn().unwrap();
        let first = start("sleep 100 >/dev/null & echo $!");
        started.insert(first.id() as i32, "editor".into());
        let mut other = start("read never");
        started.insert(other.id() as i32, "another".into());
        let pid = first.id() as i32;
        let left: i32 = String::from_utf8(first.wait_with_output().unwrap().stdout).unwrap().trim().parse().unwrap();
        started.remove(pid);
        ending.one_has(&started, "editor");
        // (Its key is all that says whose it is; and it is looked at more than once.)
        let mut have = |time, open| {
            let until = Instant::now() + time;
            loop {
                let have = ending.have(&started, &keys, |_| open);
                if !have.is_empty() || Instant::now() > until {
                    return have;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        assert_eq!(have(Duration::from_millis(1500), false), [""; 0], "the editor runs");
        // SAFETY: ends what this test has started.
        unsafe { libc::kill(left, libc::SIGKILL) };
        assert_eq!(have(Duration::from_millis(1500), true), [""; 0], "its window is there");
        assert_eq!(have(Duration::from_secs(20), false), ["editor"]);
        assert_eq!(have(Duration::from_millis(200), false), [""; 0], "said once");
        let _ = other.kill();
        let _ = other.wait();
    }
}
