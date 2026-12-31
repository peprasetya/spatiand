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

use spatiand_stream::link::Held;
use spatiand_stream::{ConfigSync, Fingerprint};
use spatiand_sync::roster::Roster;
use spatiand_sync::{Link, Sync};

enum Job {
    /// The other end has said this, which waits until it is dealt with.
    Said(ConfigSync, #[allow(dead_code)] Held),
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
    /// Say what is here, and go on from there; `say` sends it to the other end, the host `who`.
    ///
    /// **Nothing is said to a host that is off the owner's list, nor taken from it**: the list on the disk is asked, as a
    /// host asks it (`spatipal_host`). It comes with its new key by another host's link, and the room lets go of the removed one
    /// only when it has heard of that -- a moment in which a look at the settings offered it the key, and gave it.
    pub fn start(of: Arc<Mutex<Sync>>, who: Fingerprint, say: impl Fn(ConfigSync) + Send + 'static) -> Exchange {
        let (jobs, given) = channel();
        let looks = Arc::new(AtomicBool::new(false));
        let asked = looks.clone();
        let run = move || {
            let link = Link::new(of.clone());
            let (folder, who) = (of.lock().unwrap_or_else(|e| e.into_inner()).folder().to_path_buf(), who.to_string());
            let removed = || Roster::is_removed(&folder, &who);
            if !removed() {
                say(link.hello());
            }
            for job in given {
                if matches!(job, Job::Look) {
                    asked.store(false, Ordering::Release);
                }
                if removed() {
                    continue;
                }
                match job {
                    Job::Said(what, _held) => link.handle(what).into_iter().for_each(&say),
                    Job::Look => link.changed().into_iter().for_each(&say),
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
    pub fn said(&self, what: ConfigSync, held: Held) {
        let _ = self.jobs.send(Job::Said(what, held));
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
