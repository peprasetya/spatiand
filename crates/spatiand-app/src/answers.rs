//! The room's answers to what its assistant asks ([`crate::App::room_ask`]), waited for on one
//! thread for all of them.
//!
//! **No thread for each question** (2026-12-24). Each question started a thread that read its
//! answer's pipe until the room closed it -- answering, or going -- and a long one a second thread
//! that wrote the question as the room read it. A room that leaves a question unanswered (waiting
//! on something that never comes) held those threads for good, and a caller that gives up and
//! asks again -- SpatiPal's own asks, whose answers it does not wait for; a host's, given up after
//! 15 s -- started more each time: 200 questions, 200 threads. What ended them was only the room's
//! going, which closes every pipe it holds.
//!
//! Now one thread waits for every answer at once (`poll`, with no time limit: with nothing asked
//! it sleeps until the next question, and wakes for nothing else), writes the long questions as
//! the room takes them, and hands each answer on as it is whole. Of the questions not answered, at
//! most [`WAITING_MOST`] wait: past that the oldest is let go -- its caller told so, its pipes
//! closed (the room's answer then has nowhere to go, which the room lets pass) --, since a room
//! that leaves that many unanswered answers none. The thread is made at the first question and
//! ends with the application, once nothing it waits for is left.

use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// The most questions that wait for the room's answer: past this the oldest is let go.
pub(crate) const WAITING_MOST: usize = 64;

/// A question asked, waiting for its answer.
struct Waiting {
    /// The answer's end, and what has come of it.
    read: OwnedFd,
    answer: Vec<u8>,
    reply: Sender<String>,
    /// A long question still being written: the room's end, and what is left of it.
    question: Option<(OwnedFd, Vec<u8>)>,
}

/// What the room was asked and has not answered: handed to the thread that waits for it.
#[derive(Default)]
pub(crate) struct Answers {
    /// The questions not yet taken by the thread.
    new: Arc<Mutex<Vec<Waiting>>>,
    /// The thread's wake: its end, written to when a question is asked. None until the first.
    wake: Option<OwnedFd>,
    /// The thread, as the system numbers it (for the tests, which read its wakes in /proc).
    #[cfg(all(test, any(target_os = "linux", target_os = "android")))]
    tid: Arc<std::sync::atomic::AtomicI32>,
}

impl Answers {
    /// Wait for the answer on `read`, and send it on `reply` once it is whole -- the room's
    /// closing it --; `question`: a long question's end and its bytes, written as the room reads it.
    pub(crate) fn wait_for(&mut self, read: OwnedFd, reply: Sender<String>, question: Option<(OwnedFd, Vec<u8>)>) {
        nonblocking(&read);
        if let Some((ours, _)) = &question {
            nonblocking(ours);
        }
        self.new.lock().unwrap().push(Waiting { read, answer: Vec::new(), reply, question });
        if self.wake.is_none() {
            let Some((woken, wake)) = crate::wire::pipe() else {
                // No pipe to wake a thread with (no file descriptors left): this one is waited for
                // on a thread of its own, as every one was.
                if let Some(alone) = self.new.lock().unwrap().pop() {
                    std::thread::spawn(move || wait_alone(alone));
                }
                return;
            };
            nonblocking(&woken);
            let new = self.new.clone();
            #[cfg(all(test, any(target_os = "linux", target_os = "android")))]
            let tid = self.tid.clone();
            let spawned = std::thread::Builder::new().name("room-answers".into()).spawn(move || {
                #[cfg(all(test, any(target_os = "linux", target_os = "android")))]
                tid.store(unsafe { libc::gettid() }, std::sync::atomic::Ordering::SeqCst);
                serve(woken, new)
            });
            if spawned.is_err() {
                if let Some(alone) = self.new.lock().unwrap().pop() {
                    std::thread::spawn(move || wait_alone(alone));
                }
                return;
            }
            self.wake = Some(wake);
        }
        if let Some(wake) = &self.wake {
            // A full pipe is a thread with wakes waiting already: one more adds nothing.
            unsafe { libc::write(wake.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
        }
    }

    /// The thread, as the system numbers it: 0 before the first question.
    #[cfg(all(test, any(target_os = "linux", target_os = "android")))]
    fn thread(&self) -> i32 {
        self.tid.load(std::sync::atomic::Ordering::SeqCst)
    }
}

fn nonblocking(fd: &OwnedFd) {
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
}

/// The answer as the room wrote it; nothing for one that is no text.
fn answered(waiting: Waiting) {
    let _ = waiting.reply.send(String::from_utf8(waiting.answer).unwrap_or_default());
}

/// One question waited for by itself, where no thread for them all could be had.
fn wait_alone(mut waiting: Waiting) {
    let (read, question) = (waiting.read.try_clone(), waiting.question.take());
    if let Some((ours, bytes)) = question {
        std::thread::spawn(move || {
            let mut file = std::fs::File::from(ours);
            blocking(&file);
            let _ = std::io::Write::write_all(&mut file, &bytes);
        });
    }
    if let Ok(read) = read {
        let mut file = std::fs::File::from(read);
        blocking(&file);
        let _ = std::io::Read::read_to_end(&mut file, &mut waiting.answer);
    }
    answered(waiting);
}

fn blocking(file: &std::fs::File) {
    unsafe {
        let flags = libc::fcntl(file.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(file.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK);
    }
}

/// The thread: every answer waited for at once, each handed on as it is whole.
fn serve(woken: OwnedFd, new: Arc<Mutex<Vec<Waiting>>>) {
    let mut waiting: Vec<Waiting> = Vec::new();
    // The application still asks: its end of the wake is open.
    let mut asking = true;
    let mut buffer = vec![0u8; 16384];
    loop {
        waiting.append(&mut new.lock().unwrap());
        // **The unanswered are bounded**: past the most, the oldest go, their callers told so.
        while waiting.len() > WAITING_MOST {
            let gone = waiting.remove(0);
            let _ = gone.reply.send(serde_json::json!({ "error": format!("the room did not answer, and {WAITING_MOST} more questions have been asked of it since") }).to_string());
        }
        if !asking && waiting.is_empty() {
            return;
        }
        // Looked at: the wake (while the application asks), each answer, each question still
        // being written.
        let mut looked = Vec::with_capacity(waiting.len() * 2 + 1);
        if asking {
            looked.push(libc::pollfd { fd: woken.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        }
        let first = looked.len();
        for w in &waiting {
            looked.push(libc::pollfd { fd: w.read.as_raw_fd(), events: libc::POLLIN, revents: 0 });
            if let Some((ours, _)) = &w.question {
                looked.push(libc::pollfd { fd: ours.as_raw_fd(), events: libc::POLLOUT, revents: 0 });
            }
        }
        // No time limit: woken by the room's answers, by what is asked, and by nothing else.
        if unsafe { libc::poll(looked.as_mut_ptr(), looked.len() as libc::nfds_t, -1) } < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            // Cannot wait for them: each is let go as the room going would leave it.
            for w in waiting.drain(..) {
                answered(w);
            }
            continue;
        }
        if asking && looked[0].revents != 0 {
            // Emptied; closed -- the application gone --, nothing more will be asked.
            loop {
                match unsafe { libc::read(woken.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) } {
                    n if n > 0 => continue,
                    0 => asking = false,
                    _ => {}
                }
                break;
            }
        }
        // Each in its turn, the answers that are whole handed on.
        let mut at = first;
        let mut whole = Vec::new();
        for (i, w) in waiting.iter_mut().enumerate() {
            let answer = looked[at];
            at += 1;
            if let Some((ours, bytes)) = w.question.as_mut() {
                let writable = looked[at].revents;
                at += 1;
                if writable & libc::POLLOUT != 0 {
                    let wrote = unsafe { libc::write(ours.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) };
                    if wrote > 0 {
                        bytes.drain(..wrote as usize);
                    }
                }
                // Written whole, or not to be: the room reads it to its end.
                if bytes.is_empty() || writable & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    w.question = None;
                }
            }
            if answer.revents == 0 {
                continue;
            }
            loop {
                match unsafe { libc::read(w.read.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) } {
                    n if n > 0 => w.answer.extend_from_slice(&buffer[..n as usize]),
                    // Closed by the room: the answer is whole.
                    0 => {
                        whole.push(i);
                        break;
                    }
                    _ => {
                        let error = std::io::Error::last_os_error();
                        match error.kind() {
                            std::io::ErrorKind::Interrupted => continue,
                            std::io::ErrorKind::WouldBlock => {}
                            // Broken: what came is what there is.
                            _ => whole.push(i),
                        }
                        break;
                    }
                }
            }
        }
        for i in whole.into_iter().rev() {
            answered(waiting.remove(i));
        }
    }
}

// (The threads are counted, and their wakes read, in /proc: Linux's and Android's.)
#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    fn threads() -> usize {
        std::fs::read_dir("/proc/self/task").map(|tasks| tasks.count()).unwrap_or(0)
    }

    /// **A room that never answers holds no thread for each question** (2026-12-24): every
    /// question started a thread that read its answer's pipe until the room closed it -- answering,
    /// or going --, so a room that leaves questions unanswered, asked again and again by a caller
    /// that gives up each time (SpatiPal's own asks, of which it wants no answer; a host's, which
    /// gives up after 15 s), held a thread for each, for good. Here a stand-in room keeps the
    /// answer's end of each of 200 questions and answers none.
    #[test]
    fn a_room_that_never_answers_holds_no_thread_for_each_question() {
        let before = threads();
        let mut answers = Answers::default();
        let mut room = Vec::new();
        for _ in 0..200 {
            let (read, write) = crate::wire::pipe().unwrap();
            room.push(write);
            answers.wait_for(read, std::sync::mpsc::channel().0, None);
        }
        // (Tests beside this one have threads of their own: a few more or fewer.)
        let looked = Instant::now();
        while threads() > before + 10 && looked.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(threads() <= before + 10, "{} threads more for 200 questions the room has not answered", threads() - before);
        drop(room);
    }

    /// How often the thread `tid` of this process has gone to sleep and been woken.
    fn woken(tid: i32) -> Option<u64> {
        let status = std::fs::read_to_string(format!("/proc/self/task/{tid}/status")).ok()?;
        status.split("voluntary_ctxt_switches:").nth(1)?.split_whitespace().next()?.parse().ok()
    }

    /// **Every answer comes, the oldest unanswered go past the most, and the thread wakes for
    /// nothing**: a stand-in room answers one question of many it has left; a long question is
    /// written as it reads it; the oldest past [`WAITING_MOST`] are told they were let go; the room
    /// going answers the rest with nothing, as it did; with nothing asked the thread sleeps, woken
    /// by nothing, and it ends with the application.
    #[test]
    fn every_answer_comes_the_oldest_unanswered_are_let_go_and_nothing_wakes_the_thread_idle() {
        let mut answers = Answers::default();
        let (told, answered) = std::sync::mpsc::channel();
        let mut room = Vec::new();
        for _ in 0..WAITING_MOST + 6 {
            let (read, write) = crate::wire::pipe().unwrap();
            room.push(write);
            answers.wait_for(read, told.clone(), None);
        }
        let next = || answered.recv_timeout(Duration::from_secs(5)).expect("an answer");
        for _ in 0..6 {
            assert!(next().contains("the room did not answer"));
        }
        // Answered: the newest question.
        let mut newest = std::fs::File::from(room.pop().unwrap());
        newest.write_all(b"{\"windows\":[]}").unwrap();
        drop(newest);
        assert_eq!(next(), "{\"windows\":[]}");
        // A long question -- more than a pipe holds -- written as the room reads it, then answered.
        let (read, write) = crate::wire::pipe().unwrap();
        let (question, ours) = crate::wire::pipe().unwrap();
        let long = format!("{{\"do\":\"type\",\"text\":\"{}\"}}", "x".repeat(300_000));
        answers.wait_for(read, told.clone(), Some((ours, long.clone().into_bytes())));
        let mut read_whole = String::new();
        std::fs::File::from(question).read_to_string(&mut read_whole).unwrap();
        assert_eq!(read_whole.len(), long.len());
        std::fs::File::from(write).write_all(b"{\"typed\":300000}").unwrap();
        assert_eq!(next(), "{\"typed\":300000}");
        // The room gone: every question left is answered with nothing, as it always was.
        drop(room);
        let rest: Vec<String> = (0..WAITING_MOST - 1).map(|_| next()).collect();
        assert!(rest.iter().all(String::is_empty), "{rest:?}");
        assert!(answered.recv_timeout(Duration::from_millis(300)).is_err());
        // Nothing asked: asleep, woken by nothing.
        let tid = answers.thread();
        let at = woken(tid).expect("the thread is there");
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(woken(tid), Some(at), "woken with nothing asked");
        // Gone with the application.
        drop(answers);
        let looked = Instant::now();
        while woken(tid).is_some() && looked.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(woken(tid).is_none(), "the thread outlived the application");
    }
}
