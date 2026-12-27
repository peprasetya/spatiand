//! Everything that waits on a network or a disk, kept off the thread that draws.
//!
//! A job is a closure and its answer is a [`Done`], handed back on a channel the main loop
//! looks at between pictures. Two threads: one for what the buddy is waiting on -- a
//! folder's list, a sign-in -- and one for pictures, so that forty posters arriving do not
//! stand between a press and its folder. Telling a server where a film has got to has a
//! third, so that a server slow to answer delays neither. A film being opened has a thread of
//! its own ([`Work::alone`]): a long film's index may take many seconds to fetch.
//!
//! Nothing here may wait on the main loop: while it is not reading what the room sends, the
//! room may give up on it. Each answer sent wakes the main loop (`wake`, the SDK's waker), which
//! sleeps until something happens rather than looking at the channel every 120 ms.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use spatiand_media::still::Still;

use crate::source::{dlna, Item, Source, Watching};

/// What a job came to.
pub enum Done {
    /// A folder's contents. `ticket` is which asking this answers: an answer to a folder
    /// since left is dropped.
    Listed { ticket: u64, result: Result<Vec<Item>, String> },
    /// A tile's picture.
    Pictured { ticket: u64, index: usize, still: Option<Still> },
    /// A tile's picture was not fetched, the tile having left the view while it waited.
    Passed { ticket: u64, index: usize },
    /// The part-watched films of one source, for the home screen: which source, by its place.
    Unfinished { ticket: u64, source: usize, items: Vec<Item> },
    /// A sign-in finished, one way or the other: which asking, which the form that asked must
    /// still be waiting on for it to count.
    SignedIn(u64, Result<crate::Account, String>),
    /// Servers on the network that answered.
    Found(Vec<dlna::Found>),
    /// A film opened, or not: which asking, what was asked to play, and from where.
    Opened { ticket: u64, source: std::sync::Arc<dyn crate::source::Source>, item: Item, result: Result<(spatiand_media::player::Player, crate::source::Play), String> },
    /// The episode after the film opened by asking `ticket`, or none; and the listing of the
    /// folder it was found in, for the one after that.
    Next { ticket: u64, next: Option<Item>, listing: Option<crate::next::Listing> },
}

type Job = Box<dyn FnOnce() -> Option<Done> + Send>;

pub struct Work {
    calls: Sender<Job>,
    pictures: Sender<Job>,
    reports: Sender<Job>,
    answers: Sender<Done>,
    wake: Wake,
    pub done: Receiver<Done>,
}

type Wake = Arc<dyn Fn() + Send + Sync>;

fn worker(name: &str, done: Sender<Done>, wake: Wake) -> Sender<Job> {
    let (jobs, queue) = channel::<Job>();
    let _ = std::thread::Builder::new().name(name.into()).spawn(move || {
        for job in queue {
            if let Some(answer) = job() {
                let sent = done.send(answer);
                wake();
                if sent.is_err() {
                    return;
                }
            }
        }
    });
    jobs
}

impl Work {
    /// `wake` is called after each answer is sent, from the thread that sent it.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Work {
        let wake: Wake = Arc::new(wake);
        let (done, answers) = channel();
        Work {
            calls: worker("calls", done.clone(), wake.clone()),
            pictures: worker("pictures", done.clone(), wake.clone()),
            reports: worker("reports", done.clone(), wake.clone()),
            answers: done,
            wake,
            done: answers,
        }
    }

    /// A job on a thread of its own, waiting behind nothing and holding nothing up.
    pub fn alone(&self, job: impl FnOnce() -> Option<Done> + Send + 'static) {
        let (answers, wake) = (self.answers.clone(), self.wake.clone());
        let _ = std::thread::Builder::new().name("opening".into()).spawn(move || {
            if let Some(answer) = job() {
                let _ = answers.send(answer);
                wake();
            }
        });
    }

    pub fn call(&self, job: impl FnOnce() -> Option<Done> + Send + 'static) {
        let _ = self.calls.send(Box::new(job));
    }

    pub fn picture(&self, job: impl FnOnce() -> Option<Done> + Send + 'static) {
        let _ = self.pictures.send(Box::new(job));
    }

    /// Wait, a little, for what has been asked of the calls' thread to be done: a film's place
    /// told to its server before the application goes, which is the last thing it does.
    pub fn finish(&self) {
        let (told, done) = channel();
        let _ = self.calls.send(Box::new(move || {
            let _ = told.send(());
            None
        }));
        let _ = done.recv_timeout(std::time::Duration::from_secs(4));
    }

    /// Something that may take a long while -- waiting for a pairing to be approved, asking
    /// the whole network who is there -- and must hold up nothing else.
    pub fn slow(&self, job: impl FnOnce() -> Option<Done> + Send + 'static) {
        let _ = self.reports.send(Box::new(job));
    }

    /// Something a server is to be told, whose answer nobody waits for.
    pub fn report(&self, job: impl FnOnce() + Send + 'static) {
        let _ = self.reports.send(Box::new(move || {
            job();
            None
        }));
    }
}

/// **One film's place, told to its source**: how it goes on, on the reports' thread, and the last
/// of it on the calls', which what is listed next waits behind.
#[derive(Clone)]
pub struct Telling {
    source: Arc<dyn Source>,
    item: Arc<Item>,
    /// How it was over, once it is: from then on nothing else is told of it.
    last: Arc<Mutex<Option<Watching>>>,
}

impl Telling {
    pub fn new(source: Arc<dyn Source>, item: Item) -> Telling {
        Telling { source, item: Arc::new(item), last: Arc::default() }
    }

    /// It has begun, or is still going at so many seconds.
    pub fn going(&self, work: &Work, what: Watching) {
        let telling = self.clone();
        work.report(move || {
            if telling.last.lock().unwrap().is_some() {
                return;
            }
            telling.source.watching(&telling.item, what);
            // Over while the server took that, which it may have had after the word that it is:
            // the last word again, rather than have it wait behind a server slow to answer.
            let last = *telling.last.lock().unwrap();
            if let Some(last) = last {
                telling.source.watching(&telling.item, last);
            }
        });
    }

    /// It is left or finished.
    pub fn over(&self, work: &Work, what: Watching) {
        *self.last.lock().unwrap() = Some(what);
        let telling = self.clone();
        work.call(move || {
            telling.source.watching(&telling.item, what);
            None
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A source slow to be told that a film goes on.
    struct Slow(Mutex<Vec<Watching>>);

    impl Source for Slow {
        fn label(&self) -> String {
            "slow".into()
        }
        fn list(&self, _: Option<&Item>) -> Result<Vec<Item>, String> {
            Ok(Vec::new())
        }
        fn picture(&self, _: &Item) -> Option<crate::source::Picture> {
            None
        }
        fn play(&self, _: &Item) -> Result<crate::source::Play, String> {
            Err("not played".into())
        }
        fn watching(&self, _: &Item, what: Watching) {
            if matches!(what, Watching::At { .. }) {
                std::thread::sleep(Duration::from_millis(200));
            }
            self.0.lock().unwrap().push(what);
        }
    }

    /// What a server is told of a film last is that it is over: a server slow to take where it
    /// was had that after, and a film watched to its end was part watched again, at its end.
    #[test]
    fn the_last_a_source_is_told_of_a_film_is_that_it_is_over() {
        let (source, work) = (Arc::new(Slow(Mutex::default())), Work::new(|| {}));
        let telling = Telling::new(source.clone(), Item::default());
        telling.going(&work, Watching::Started);
        for seconds in [10.0, 20.0, 30.0] {
            telling.going(&work, Watching::At { seconds, paused: false });
        }
        std::thread::sleep(Duration::from_millis(50));
        telling.over(&work, Watching::Finished);
        std::thread::sleep(Duration::from_millis(900));
        let told = source.0.lock().unwrap().clone();
        assert_eq!(told.last(), Some(&Watching::Finished), "{told:?}");
        // Told at once, and not behind what the server is slow to take.
        assert_eq!(told[1], Watching::Finished, "{told:?}");
        assert_eq!(told.iter().filter(|what| matches!(what, Watching::At { .. })).count(), 1, "{told:?}");
    }

    /// The loop sleeps until something happens: each answer wakes it as it is sent, from a worker
    /// and from a thread of its own (it looked every 120 ms before).
    #[test]
    fn an_answer_wakes_the_loop() {
        let (woke, woken) = channel();
        let woke = std::sync::Mutex::new(woke);
        let work = Work::new(move || {
            let _ = woke.lock().unwrap().send(());
        });
        work.call(|| Some(Done::Found(Vec::new())));
        woken.recv_timeout(Duration::from_secs(5)).expect("woken by the worker");
        assert!(matches!(work.done.try_recv(), Ok(Done::Found(_))));
        work.alone(|| Some(Done::Found(Vec::new())));
        woken.recv_timeout(Duration::from_secs(5)).expect("woken by the thread of its own");
        assert!(matches!(work.done.try_recv(), Ok(Done::Found(_))));
        // A job with no answer wakes nothing.
        work.report(|| {});
        assert!(woken.recv_timeout(Duration::from_millis(300)).is_err());
    }
}
