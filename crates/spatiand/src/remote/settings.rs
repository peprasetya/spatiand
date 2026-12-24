//! **The shared settings on one link, on a thread of its own** (`spatiand_sync`): a session's with its host, and each
//! side link's.
//!
//! What is said on a link is answered from the disk: every file that the other end lacks is read, and one that has come
//! whole is read again, hashed and put in its place, 64 MiB of it at the most. Nobody who draws waits for that. A side link's
//! was done by the thread that draws the room, which with one list for all links would have waited for a session's too; a
//! session's by the one that decodes its pictures.
//!
//! The thread sleeps until it is given something, and ends with its link.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

use spatiand_stream::ConfigSync;
use spatiand_sync::{Link, Sync};

enum Job {
    /// The other end has said this.
    Said(ConfigSync),
    /// What has changed here is to be said.
    Look,
    /// Something else that has its place among them.
    Then(Box<dyn FnOnce(&Mutex<Sync>) + Send>),
}

pub struct Exchange {
    jobs: Sender<Job>,
    /// A look waits to be made: one is enough.
    looks: Arc<AtomicBool>,
}

impl Exchange {
    /// Say what is here, and go on from there; `say` sends it to the other end.
    pub fn start(of: Arc<Mutex<Sync>>, say: impl Fn(ConfigSync) + Send + 'static) -> Exchange {
        let (jobs, given) = channel();
        let looks = Arc::new(AtomicBool::new(false));
        let asked = looks.clone();
        let run = move || {
            let link = Link::new(of.clone());
            say(link.hello());
            for job in given {
                match job {
                    Job::Said(what) => link.handle(what).into_iter().for_each(&say),
                    Job::Look => {
                        asked.store(false, Ordering::Release);
                        link.changed().into_iter().for_each(&say);
                    }
                    Job::Then(what) => what(&of),
                }
            }
        };
        if let Err(e) = std::thread::Builder::new().name("settings".into()).spawn(run) {
            log::error!("settings: no thread for a link ({e}): they are not kept in step on it");
        }
        Exchange { jobs, looks }
    }

    /// The other end has said this.
    pub fn said(&self, what: ConfigSync) {
        let _ = self.jobs.send(Job::Said(what));
    }

    /// Say what has changed here since it was last said.
    pub fn look(&self) {
        if !self.looks.swap(true, Ordering::AcqRel) {
            let _ = self.jobs.send(Job::Look);
        }
    }

    /// Do this once all that was given before is done.
    pub fn then(&self, what: impl FnOnce(&Mutex<Sync>) + Send + 'static) {
        let _ = self.jobs.send(Job::Then(Box::new(what)));
    }
}
