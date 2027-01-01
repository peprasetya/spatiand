//! **What waits while the glasses are off, and what is asked for meanwhile**: the rule by which a
//! window of the session's is the Mac's to show on its desktop, or is put aside ([`super::desk`]).
//!
//! The owner, 2027-01-01: "May in room have some window with secret, shall not automatically open
//! when go to desktop mode." So nothing of what was in the room as the glasses went comes to the
//! desktop by itself:
//!
//! * every window there was waits, until it is chosen in Spatiand's menu;
//! * **and so does every window its application opens afterwards by itself** -- a sign-in, a pop-up, a
//!   dialog -- until the buddy asks for that application on the desktop: one of its windows chosen in
//!   the menu, the application opened from the menu or by something in use on the desktop, a link for
//!   it. From then on what it opens is shown, as it is being used here. Its other windows that
//!   wait go on waiting: each has its line in the menu, and was not the one asked for;
//! * a dialog of a window that waits, waits with it, and comes with it.
//!
//! An application started after the glasses went is in none of this.
//!
//! **A link the Mac hands over opens in a window of its own while any of SpatiMesh's waits**
//! ([`Aside::link_opens`]): as a tab it would go to the window SpatiMesh used last, which may be one
//! of those, and bring it out with every tab it has.
//!
//! Plain state, with nothing of the session's in it, and nothing but the standard library: the
//! crate is empty anywhere but on macOS, and its tests are run on any machine by
//! `rustc --test crates/spatiand-mac/src/mac/aside.rs`.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

/// A window of the session as it is now. `K` tells one running application from another.
pub struct Open<K> {
    pub id: u32,
    /// None for the room's own connections, whose windows are a host's and of no application here.
    pub app: Option<K>,
    /// Its application's id, as it says it.
    pub app_id: String,
    /// The window it is a dialog of.
    pub parent: Option<u32>,
    /// It is the inside of a place in another window, and is shown, or waits, with that one.
    pub inside: bool,
    /// It has a picture to show. Nothing is decided of one before: what it is, it has said by then.
    pub drawn: bool,
}

struct App {
    /// The ids its windows said.
    names: HashSet<String>,
    /// Asked for since the glasses went.
    asked: bool,
}

struct Held<K> {
    app: Option<K>,
    parent: Option<u32>,
}

/// Where a link for SpatiMesh opens.
#[derive(Debug, PartialEq, Eq)]
pub enum LinkOpens {
    /// A tab of the window it used last, which comes to the front.
    LastUsed,
    /// A new window, with nothing of what waits in it.
    NewWindow,
}

pub struct Aside<K> {
    /// The windows that wait.
    held: HashMap<u32, Held<K>>,
    /// The windows decided on already, those that wait and those that are shown.
    seen: HashSet<u32>,
    /// The applications that had a window as the glasses went.
    apps: HashMap<K, App>,
}

impl<K> Default for Aside<K> {
    fn default() -> Self {
        Self { held: HashMap::new(), seen: HashSet::new(), apps: HashMap::new() }
    }
}

impl<K: Clone + Eq + Hash> Aside<K> {
    /// The glasses have gone: what there is waits.
    pub fn begin(&mut self, open: &[Open<K>]) {
        *self = Self::default();
        for w in open {
            if let Some(app) = &w.app {
                self.apps.entry(app.clone()).or_insert_with(|| App { names: HashSet::new(), asked: false }).names.insert(w.app_id.clone());
            }
            if !w.inside {
                self.seen.insert(w.id);
                self.held.insert(w.id, Held { app: w.app.clone(), parent: w.parent });
            }
        }
    }

    /// The glasses are back: nothing waits.
    pub fn end(&mut self) {
        *self = Self::default();
    }

    /// Whether anything can wait at all: nothing does in 2D mode from the start, nor once all
    /// there was has been asked for.
    pub fn watches(&self) -> bool {
        !self.held.is_empty() || self.apps.values().any(|app| !app.asked)
    }

    /// The windows as they are now: those that have gone are forgotten, and those that are new
    /// decided on. Which of the new ones wait.
    pub fn look(&mut self, open: &[Open<K>]) -> Vec<u32> {
        let now: HashMap<u32, &Open<K>> = open.iter().filter(|w| !w.inside).map(|w| (w.id, w)).collect();
        self.held.retain(|id, _| now.contains_key(id));
        self.seen.retain(|id| now.contains_key(id));
        for (id, held) in &mut self.held {
            held.parent = now[id].parent;
        }
        let new: Vec<&Open<K>> = open.iter().filter(|w| !w.inside && w.drawn && !self.seen.contains(&w.id)).collect();
        for w in &new {
            if let Some(app) = w.app.as_ref().and_then(|app| self.apps.get_mut(app)) {
                app.names.insert(w.app_id.clone());
            }
        }
        let waiting: Vec<&Open<K>> = new.iter().copied().filter(|w| self.is_to_wait(w, &now)).collect();
        self.seen.extend(new.iter().map(|w| w.id));
        for w in &waiting {
            self.held.insert(w.id, Held { app: w.app.clone(), parent: w.parent });
        }
        waiting.iter().map(|w| w.id).collect()
    }

    /// Whether a window that is new waits: its application does, or a window it is a dialog of.
    fn is_to_wait(&self, window: &Open<K>, now: &HashMap<u32, &Open<K>>) -> bool {
        let mut at = Some(window);
        // (No longer than there are windows, whatever they say their parents are.)
        for _ in 0..=now.len() {
            let Some(w) = at else { return false };
            if self.held.contains_key(&w.id) || (!self.seen.contains(&w.id) && w.app.as_ref().is_some_and(|app| self.app_waits(app))) {
                return true;
            }
            at = w.parent.and_then(|id| now.get(&id).copied());
        }
        false
    }

    /// Whether this window waits.
    pub fn holds(&self, id: u32) -> bool {
        self.held.contains_key(&id)
    }

    pub fn count(&self) -> usize {
        self.held.len()
    }

    /// Whether this application was put aside and has not been asked for since.
    pub fn app_waits(&self, app: &K) -> bool {
        self.apps.get(app).is_some_and(|app| !app.asked)
    }

    /// The window `id` was chosen: it is shown, its dialogs with it, and its application is asked
    /// for. `false` if it does not wait.
    pub fn pull(&mut self, id: u32) -> bool {
        let Some(chosen) = self.held.remove(&id) else { return false };
        let mut shown = vec![id];
        while let Some(of) = shown.pop() {
            let dialogs: Vec<u32> = self.held.iter().filter(|(_, held)| held.parent == Some(of)).map(|(id, _)| *id).collect();
            for dialog in dialogs {
                self.held.remove(&dialog);
                shown.push(dialog);
            }
        }
        if let Some(app) = chosen.app.and_then(|app| self.apps.get_mut(&app)) {
            app.asked = true;
        }
        true
    }

    /// Where a link for the browser called `name` opens: in a new window if any of its windows waits,
    /// also where it has another that is shown -- which of them it takes for the last used is its own
    /// to say, and it is not asked.
    pub fn link_opens(&self, name: &str) -> LinkOpens {
        let waits = self.held.values().filter_map(|held| self.apps.get(held.app.as_ref()?)).any(|app| app.names.iter().any(|id| is_app(id, name)));
        if waits {
            LinkOpens::NewWindow
        } else {
            LinkOpens::LastUsed
        }
    }

    /// The application called `name` was asked for: what it opens from now on is shown. Whether
    /// that is news.
    pub fn ask(&mut self, name: &str) -> bool {
        let mut news = false;
        for app in self.apps.values_mut().filter(|app| !app.asked && app.names.iter().any(|id| is_app(id, name))) {
            app.asked = true;
            news = true;
        }
        news
    }
}

/// Whether a window that says `app_id` is the application's that Spatiand's menu calls `name`:
/// `id.prasetya.spatiand.spatiquill` is SpatiQuill's. SpatiMesh's are Chromium's to name:
/// `spatimesh-chromium`, and a web application's own window after the program and the application.
fn is_app(app_id: &str, name: &str) -> bool {
    if name.eq_ignore_ascii_case("SpatiMesh") {
        let id = app_id.to_ascii_lowercase();
        return id.starts_with("spatimesh-") || id.starts_with("chrome-");
    }
    app_id.rsplit('.').next().is_some_and(|last| last.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MESH: &str = "spatimesh-chromium";
    const QUILL: &str = "id.prasetya.spatiand.spatiquill";

    fn window(id: u32, app: &'static str, app_id: &str) -> Open<&'static str> {
        Open { id, app: Some(app), app_id: app_id.into(), parent: None, inside: false, drawn: true }
    }

    fn dialog(id: u32, app: &'static str, app_id: &str, parent: u32) -> Open<&'static str> {
        Open { parent: Some(parent), ..window(id, app, app_id) }
    }

    /// The glasses off with two windows of SpatiMesh's (1, 2) and one of SpatiQuill's (3).
    fn room() -> (Aside<&'static str>, Vec<Open<&'static str>>) {
        let open = vec![window(1, "mesh", MESH), window(2, "mesh", MESH), window(3, "quill", QUILL)];
        let mut aside = Aside::default();
        aside.begin(&open);
        (aside, open)
    }

    #[test]
    fn what_was_in_the_room_waits_and_one_is_shown_when_chosen() {
        let (mut aside, open) = room();
        assert!(aside.look(&open).is_empty(), "they wait already");
        assert!([1, 2, 3].iter().all(|id| aside.holds(*id)));
        assert!(aside.pull(1));
        assert!(!aside.pull(1), "once");
        aside.look(&open);
        assert!(!aside.holds(1) && aside.holds(2) && aside.holds(3), "the one chosen alone");
    }

    #[test]
    fn a_window_an_application_put_aside_opens_by_itself_waits_with_it() {
        let (mut aside, mut open) = room();
        open.push(window(4, "mesh", MESH));
        open.push(window(5, "quill", QUILL));
        assert_eq!(aside.look(&open), [4, 5]);
        assert!(aside.holds(4) && aside.holds(5));
        assert!(aside.look(&open).is_empty(), "said once");
        // Also when all it had in the room has closed meanwhile.
        open.retain(|w| w.id == 5);
        aside.look(&open);
        open.push(window(6, "mesh", MESH));
        assert_eq!(aside.look(&open), [6]);
    }

    #[test]
    fn nothing_is_decided_of_a_window_before_it_has_a_picture() {
        let (mut aside, mut open) = room();
        open.push(Open { drawn: false, ..window(4, "mesh", MESH) });
        assert!(aside.look(&open).is_empty() && !aside.holds(4));
        // Asked for before it drew: it is shown.
        assert!(aside.ask("SpatiMesh"));
        open[3].drawn = true;
        assert!(aside.look(&open).is_empty() && !aside.holds(4));
    }

    #[test]
    fn an_application_started_on_the_desktop_shows_as_it_opens() {
        let (mut aside, mut open) = room();
        // Another SpatiReel than any of the room's, and a second program of a kind that is put aside.
        open.push(window(4, "reel", "id.prasetya.spatiand.spatireel"));
        open.push(window(5, "another quill", QUILL));
        open.push(dialog(6, "reel", "id.prasetya.spatiand.spatireel", 4));
        assert!(aside.look(&open).is_empty());
        assert!(!aside.holds(4) && !aside.holds(5) && !aside.holds(6));
    }

    #[test]
    fn asked_for_an_application_shows_what_it_opens_from_then_on_and_no_window_that_waits() {
        for ask in [
            (|aside| assert!(aside.pull(1))) as fn(&mut Aside<&'static str>),
            |aside| assert!(aside.ask("SpatiMesh") && !aside.ask("SpatiMesh")),
        ] {
            let (mut aside, mut open) = room();
            open.push(window(4, "mesh", MESH));
            aside.look(&open);
            ask(&mut aside);
            open.push(window(5, "mesh", MESH));
            open.push(window(6, "quill", QUILL));
            assert_eq!(aside.look(&open), [6], "the other application was not asked for");
            assert!(!aside.holds(5));
            assert!(aside.holds(2) && aside.holds(4), "those that wait go on waiting");
            assert!(!aside.app_waits(&"mesh") && aside.app_waits(&"quill"));
        }
    }

    #[test]
    fn a_dialog_waits_with_its_window_and_comes_with_it() {
        let (mut aside, mut open) = room();
        aside.ask("SpatiMesh");
        // Asked for, its dialog of a window that waits still waits; one of a window shown is shown.
        open.push(window(4, "mesh", MESH));
        open.push(dialog(5, "mesh", MESH, 2));
        open.push(dialog(6, "mesh", MESH, 5));
        open.push(dialog(7, "mesh", MESH, 4));
        assert_eq!(aside.look(&open), [5, 6]);
        assert!(!aside.holds(7));
        assert!(aside.pull(2));
        assert!(!aside.holds(5) && !aside.holds(6) && aside.holds(1));
        // Windows that say they are each other's dialogs end nothing.
        open.push(dialog(8, "new", "x", 9));
        open.push(dialog(9, "new", "x", 8));
        assert!(aside.look(&open).is_empty());
    }

    #[test]
    fn the_inside_of_a_place_is_its_hosts_and_its_application_was_in_the_room() {
        let mut open = vec![window(1, "loupe", "id.prasetya.spatiand.spatiloupe"), Open { inside: true, ..window(2, "mesh", MESH) }];
        let mut aside = Aside::default();
        aside.begin(&open);
        assert!(aside.holds(1) && !aside.holds(2) && aside.count() == 1);
        // A window of SpatiMesh's own, opened by itself; and a page for a place, before it is in it.
        open.push(window(3, "mesh", MESH));
        open.push(window(4, "mesh", MESH));
        assert_eq!(aside.look(&open), [3, 4]);
        open[3].inside = true;
        aside.look(&open);
        assert!(!aside.holds(4), "its host's now");
    }

    #[test]
    fn a_hosts_windows_wait_as_they_are_and_are_of_no_application() {
        let host = |id| Open { app: None, ..window(id, "", "remote.192.0.2.7:47600.firefox") };
        let mut aside = Aside::default();
        aside.begin(&[host(1)]);
        assert!(aside.holds(1));
        assert!(aside.look(&[host(1), host(2)]).is_empty());
        assert!(aside.pull(1) && !aside.watches());
    }

    #[test]
    fn nothing_waits_in_2d_mode_from_the_start_nor_once_the_glasses_are_back() {
        let mut aside: Aside<&str> = Aside::default();
        assert!(!aside.watches() && aside.look(&[window(1, "mesh", MESH)]).is_empty() && !aside.holds(1));
        let (mut aside, mut open) = room();
        assert!(aside.watches());
        aside.end();
        open.push(window(4, "mesh", MESH));
        assert!(!aside.watches() && aside.look(&open).is_empty());
        // Put aside again at the next unplug, whatever was asked for before it.
        aside.begin(&open);
        open.push(window(5, "mesh", MESH));
        assert_eq!(aside.look(&open), [5]);
    }

    #[test]
    fn a_link_opens_in_a_new_window_while_one_of_spatimeshs_waits_and_brings_none_of_them_out() {
        let (mut aside, mut open) = room();
        assert_eq!(aside.link_opens("SpatiMesh"), LinkOpens::NewWindow);
        aside.ask("SpatiMesh");
        open.push(window(4, "mesh", MESH));
        assert!(aside.look(&open).is_empty() && !aside.holds(4), "the link's window is shown");
        assert!(aside.holds(1) && aside.holds(2), "and those put aside are not");
        // The next link too, though a window of it is shown now; and with one of the two chosen.
        assert_eq!(aside.link_opens("SpatiMesh"), LinkOpens::NewWindow);
        aside.pull(1);
        assert_eq!(aside.link_opens("SpatiMesh"), LinkOpens::NewWindow);
        // None waits: as ever.
        aside.pull(2);
        assert!(aside.holds(3), "another application's does");
        assert_eq!(aside.link_opens("SpatiMesh"), LinkOpens::LastUsed);
    }

    #[test]
    fn a_link_opens_where_it_did_with_nothing_of_spatimeshs_put_aside() {
        let mut aside: Aside<&str> = Aside::default();
        assert_eq!(aside.link_opens("SpatiMesh"), LinkOpens::LastUsed, "2D mode from the start, and the glasses on");
        aside.begin(&[window(3, "quill", QUILL), Open { inside: true, ..window(2, "mesh", MESH) }]);
        assert_eq!(aside.link_opens("SpatiMesh"), LinkOpens::LastUsed);
        // Put aside, and closed since.
        let (mut aside, open) = room();
        aside.look(&open[2..]);
        assert_eq!(aside.link_opens("SpatiMesh"), LinkOpens::LastUsed);
    }

    #[test]
    fn an_application_is_known_by_the_name_the_menu_has() {
        for (id, name) in [(QUILL, "SpatiQuill"), (MESH, "SpatiMesh"), ("chrome-abcdef-Default", "SpatiMesh"), ("id.prasetya.spatiand.spatipal", "spatipal")] {
            assert!(is_app(id, name), "{id} is {name}'s");
        }
        for (id, name) in [(QUILL, "SpatiShelf"), (MESH, "SpatiQuill"), ("", "SpatiMesh"), (QUILL, "SpatiMesh"), (QUILL, "")] {
            assert!(!is_app(id, name), "{id:?} is not {name}'s");
        }
    }
}
