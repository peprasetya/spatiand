//! Starting what is in the catalogue. The file itself is `spatiand-host-catalog`'s, shared with
//! the settings app that edits it.
//!
//! Launching is deliberately plain: a command, its arguments, its environment, and the socket
//! this compositor is listening on. What it is *not* is a shell — an application is started
//! the way a desktop file's `Exec` says, with no `sh -c`, so a stray quote in a catalogue
//! entry is a bad argument rather than a command someone else gets to choose.

use std::collections::HashMap;
use std::process::Command;

use spatiand_stream::App;

/// What starting an application produced.
pub struct Launched {
    pub pid: u32,
    /// The whole environment it was started with, for what is opened here in its name later. See
    /// `links`: its process may no longer have it.
    pub env: spatiand_host_open::Env,
    /// Our end of the application's control socket, for one that takes the view. See
    /// `appcontrol`: the caller hands it to `appcontrol::watch`.
    pub control: Option<std::os::fd::OwnedFd>,
}

/// Start an application, and say which process it became.
///
/// The environment it is given is everything that makes it behave as a remote application:
/// which compositor to talk to, and — later — which sink its sound belongs to and which pad it
/// may see. Anything the catalogue sets is applied last, so an entry can override any of it.
/// `key` is the one of this launch, by which what it starts is known for its own (`whose`).
pub fn launch(
    app: &App,
    wayland_display: &str,
    x11_display: Option<u32>,
    sound: &[(String, String)],
    pose: Option<std::os::fd::BorrowedFd<'_>>,
    links: Option<&mut crate::links::Links>,
    key: Option<&str>,
) -> std::io::Result<Launched> {
    let mut command = Command::new(&app.exec);
    command.args(&app.args);
    match app.workdir.as_ref().map(std::path::Path::new) {
        Some(dir) if dir.is_dir() => {
            command.current_dir(dir);
        }
        // (As a desktop starts one: an entry's folder may have gone since it was added here.)
        Some(dir) => log::warn!("{} is to be started in {}, which is not there: started here", app.id, dir.display()),
        None => {}
    }
    for (key, value) in environment(app, wayland_display, x11_display, links) {
        command.env(key, value);
    }
    // Where its sound goes: its own sink, see `audio`. After the catalogue's environment, so
    // an entry cannot send it elsewhere by accident.
    for (key, value) in sound {
        command.env(key, value);
    }
    // **The head, for an application that takes the view.** A read-only descriptor onto the
    // pose ring, left open across exec and named in the environment. Only for `kind = "vr"`:
    // a window among others has no use for the buddy's head, and there is no reason to tell
    // every program on the machine where somebody is looking.
    //
    // Its own number rather than a fixed one: moving it onto, say, 3 would mean `dup2` in the
    // child, and 3 may be exactly where the standard library put the pipe it reports a failed
    // exec through — which would turn every launch into a spawn error that makes no sense.
    if let Some(pose) = pose.filter(|_| app.kind == spatiand_stream::AppKind::Vr) {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        let fd = pose.as_raw_fd();
        command.env("SPATIAND_POSE_FD", fd.to_string());
        command.env("SPATIAND_POSE_SIZE", spatiand_proto::pose::channel_size().to_string());
        // SAFETY: between fork and exec only async-signal-safe calls are made, and they touch
        // nothing but the child's own copy of the descriptor table.
        unsafe {
            command.pre_exec(move || keep_across_exec(fd));
        }
    }
    // **And a way to say what it has become.** The other half of taking the view: the pose is
    // what the application is told, this is what it tells. See `appcontrol`. Held here only
    // until the spawn, so the child is the only one left holding its end and the socket closes
    // when the application does.
    let mut theirs: Option<std::os::fd::OwnedFd> = None;
    let mut ours: Option<std::os::fd::OwnedFd> = None;
    if app.kind == spatiand_stream::AppKind::Vr {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        let (host_end, app_end) = crate::appcontrol::pair()?;
        let fd = app_end.as_raw_fd();
        command.env("SPATIAND_CONTROL_FD", fd.to_string());
        // SAFETY: as for the pose descriptor above.
        unsafe {
            command.pre_exec(move || keep_across_exec(fd));
        }
        theirs = Some(app_end);
        ours = Some(host_end);
    }
    // Its key, after everything an entry or this host's own environment may say of one.
    match key {
        Some(key) => command.env(crate::whose::KEY, key),
        None => command.env_remove(crate::whose::KEY),
    };
    // **Its own process group**, so that force-quitting it can reach everything it started —
    // a browser's renderers, a game's launcher and the game — with one signal, and so that
    // doing so cannot reach the host, which it would otherwise share a group with.
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let child = command.spawn()?;
    let env = given(&command);
    drop(theirs);
    crate::portal::log_sparingly!(info, "launched {} as pid {}", app.id, child.id());
    // The child is deliberately not waited on here: an application outliving a viewer is the
    // whole point, and the host reaps it when it exits.
    Ok(Launched {
        pid: child.id(),
        env,
        control: ours,
    })
}

/// The whole environment a command is started with: this process's own, and what was said to it.
fn given(command: &Command) -> spatiand_host_open::Env {
    let mut env: spatiand_host_open::Env = std::env::vars_os().collect();
    for (key, value) in command.get_envs() {
        match value {
            Some(value) => env.insert(key.into(), value.into()),
            None => env.remove(key),
        };
    }
    env
}

/// Clear close-on-exec on one descriptor, in the child, between fork and exec.
///
/// Only async-signal-safe calls, touching nothing but the child's own descriptor table.
fn keep_across_exec(fd: i32) -> std::io::Result<()> {
    // SAFETY: fcntl on a descriptor number, with no memory involved.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    // SAFETY: as above.
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Everything a launched application is told. `links`, where this host sends links to the
/// device, adds how its links get here (`links::Links::environment`).
pub fn environment(
    app: &App,
    wayland_display: &str,
    x11_display: Option<u32>,
    links: Option<&mut crate::links::Links>,
) -> Vec<(String, String)> {
    let mut env: HashMap<String, String> = HashMap::new();
    env.insert("WAYLAND_DISPLAY".into(), wayland_display.into());
    // A desktop session's own display, if the host was started from one, must not leak
    // through: a toolkit that finds X first will open its window there, on a screen nobody is
    // looking at, and the host will never see it. The host's own X server replaces it below.
    env.insert("DISPLAY".into(), String::new());
    env.insert("GDK_BACKEND".into(), "wayland".into());
    env.insert("QT_QPA_PLATFORM".into(), "wayland".into());
    env.insert("CLUTTER_BACKEND".into(), "wayland".into());
    // SDL is left to choose. It used to be told Wayland, and Firestorm — SDL for its window,
    // GLX for its OpenGL — made a Wayland window and crashed setting up GL. With the host's X
    // server in `DISPLAY`, SDL 2 picks X11 and SDL 3 picks Wayland, which is what each of them
    // was built and tested against. An entry can still say `SDL_VIDEODRIVER` itself.
    for (key, value) in crate::xwayland::client_environment(x11_display) {
        env.insert(key, value);
    }
    // **File dialogs in the window, not on the desktop.** An application here shares the
    // desktop's session bus, and a toolkit that finds a desktop portal there hands its Open
    // and Save dialogs to it — which opens them on this machine's own screen, where nobody in
    // the headset can see them, and leaves the application waiting on a dialog nobody will
    // answer. These make GTK 3 and GTK 4 draw their own, and SDL 3 use zenity for its.
    env.insert("GTK_USE_PORTAL".into(), "0".into());
    env.insert("GDK_DEBUG".into(), "no-portals".into());
    env.insert("SDL_FILE_DIALOG_DRIVER".into(), "zenity".into());
    // **Nor its colours.** GNOME's programs ask the portal at their start whether the desktop is
    // dark, and wait for the answer. With nobody logged in at this machine's screen the portal
    // has no display to start on, and each of them, zenity too, stood still for 25 seconds
    // before its window came (2026-12-22).
    env.insert("ADW_DISABLE_PORTAL".into(), "1".into());
    // **One controller, and it is the host's.** SDL refuses Steam's virtual gamepad identity
    // unless told otherwise, and that identity is what the pad here wears — see `spatiand_pad`
    // for the measurement that chose it. The same pair hides any controller plugged into this
    // machine from the applications the host starts, so one of them can never find two pads
    // and play with the wrong one; it hides nothing from anybody else's programs.
    for (key, value) in spatiand_pad::hide_other_controllers() {
        env.insert(key, value);
    }
    // **A VR application keeps the pad when it loses the keyboard.** SDL 2 throws joystick
    // input away while its window has no keyboard focus, and Firestorm draws its window with
    // SDL -- the same SDL its joystick library reads the pad through. So the buddy clicking a
    // window in the session took this machine's X focus off the viewer, and the stick went dead
    // until something gave it back. An application that is the room has no window to click
    // back to. The session already decides who gets the pad, and sends nothing to an
    // application that does not have it; the viewer does not need to decide again.
    if app.kind == spatiand_stream::AppKind::Vr {
        env.insert("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS".into(), "1".into());
    }
    // Says which host and which application, for anything that wants to know it is remote.
    env.insert("SPATIAND_REMOTE_APP".into(), app.id.clone());
    // **Being remote is not the same as being in a headset.** Today every session is a pair of
    // eyes, so an application could get away with reading `SPATIAND_REMOTE_APP` and assuming
    // stereo — and would then be wrong the first time this protocol carries a window to an
    // ordinary flat desktop. An application that draws its own two eyes reads this instead.
    env.insert("SPATIAND_EYES".into(), app.eyes.as_str().into());
    for (key, value) in &app.env {
        env.insert(key.clone(), value.clone());
    }
    // **Its links, to the device.** After the entry's own, because it goes in front of the `PATH`
    // and `XDG_DATA_DIRS` the application will finally have, and leaves alone a `BROWSER` the
    // entry chose. An entry with `SPATIAND_LINKS=here` is given none of it. See `links`.
    if let Some(links) = links {
        links.environment(app, &mut env, &|key| std::env::var(key).ok());
    }
    let mut env: Vec<(String, String)> = env.into_iter().collect();
    env.sort();
    env
}

/// A program of a test's own, written by a process of its own. One written from here can now and then
/// not be run ("Text file busy"): another test's child, forked while it was written, has it open for
/// writing until it has become its own program.
#[cfg(test)]
pub fn stand_in(program: &std::path::Path, script: &str) {
    let write = "printf '%s' \"$1\" > \"$0\" && chmod 755 \"$0\"";
    let how = Command::new("sh").args(["-c", write]).arg(program).arg(script).status().expect("sh");
    assert!(how.success(), "{} could not be written", program.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_application_was_started_with_is_kept_whole() {
        let mut command = Command::new("true");
        command.env("SAID_TO_IT", "yes").env("PATH", "/its/own").env_remove("HOME");
        let env = given(&command);
        let get = |key: &str| env.get(std::ffi::OsStr::new(key)).and_then(|v| v.to_str());
        assert_eq!((get("SAID_TO_IT"), get("PATH"), get("HOME")), (Some("yes"), Some("/its/own"), None));
        // And what it has from this process, which nobody said to it.
        let own = std::env::vars_os().filter(|(key, _)| key != "PATH" && key != "HOME").count();
        assert_eq!(env.len(), own + 2);
    }

    #[test]
    fn with_an_x_server_it_is_offered_and_wayland_still_preferred() {
        let app = App::new("firestorm", "Firestorm", "/opt/firestorm");
        let env = environment(&app, "wayland-1", Some(3), None);
        let get = |k: &str| {
            env.iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(get("DISPLAY"), ":3");
        assert!(get("QT_QPA_PLATFORM").starts_with("wayland"));
        assert_eq!(get("SDL_VIDEODRIVER"), "", "SDL chooses for itself");
    }

    #[test]
    fn nothing_waits_for_the_desktops_portal() {
        let env = environment(&App::new("editor", "Editor", "/usr/bin/editor"), "wayland-1", None, None);
        for (key, value) in [
            ("GTK_USE_PORTAL", "0"),
            ("GDK_DEBUG", "no-portals"),
            ("SDL_FILE_DIALOG_DRIVER", "zenity"),
            ("ADW_DISABLE_PORTAL", "1"),
        ] {
            assert!(env.iter().any(|(k, v)| k == key && v == value), "{key}");
        }
    }

    #[test]
    fn a_vr_application_hears_the_pad_without_the_keyboard() {
        let get = |app: &App, k: &str| {
            environment(app, "wayland-1", Some(1), None)
                .into_iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v)
                .unwrap_or_default()
        };
        let mut viewer = App::new("spatiworld", "SpatiWorld", "/opt/spatiworld");
        viewer.kind = spatiand_stream::AppKind::Vr;
        assert_eq!(get(&viewer, "SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS"), "1");
        // A window among others shares the one pad with them, and focus decides.
        let game = App::new("game", "Game", "/usr/bin/game");
        assert_eq!(get(&game, "SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS"), "");
    }

    #[test]
    fn a_launch_points_the_application_at_this_compositor() {
        let app = App::new("thing", "Thing", "/usr/bin/thing");
        let env = environment(&app, "wayland-7", None, None);
        let get = |k: &str| {
            env.iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(get("WAYLAND_DISPLAY"), "wayland-7");
        assert_eq!(get("SPATIAND_REMOTE_APP"), "thing");
        assert_eq!(
            get("DISPLAY"),
            "",
            "an inherited X display would take the window somewhere we cannot see it"
        );
    }

    #[test]
    fn an_application_is_told_whether_it_has_two_eyes_to_draw() {
        let get = |app: &App| {
            environment(app, "wayland-1", None, None)
                .iter()
                .find(|(key, _)| key == "SPATIAND_EYES")
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        // The default is one eye, so a remote window on a flat desktop stays flat even though
        // everything reaching it today is a headset.
        assert_eq!(get(&App::new("thing", "Thing", "/usr/bin/thing")), "mono");
        let stereo = App {
            eyes: spatiand_stream::Eyes::SideBySide,
            ..App::new("viewer", "Viewer", "/usr/bin/viewer")
        };
        assert_eq!(get(&stereo), "side_by_side");
    }

    /// Start `/bin/sh -c script` the way the host starts anything, and say whether it succeeded.
    fn exits_cleanly(kind: spatiand_stream::AppKind, script: String) -> bool {
        use std::os::fd::AsFd;
        let poses = crate::pose::Poses::new().expect("ring");
        let ro = poses.read_only().expect("read-only descriptor");
        let app = App {
            kind,
            args: vec!["-c".into(), script],
            ..App::new("probe", "Probe", "/bin/sh")
        };
        let launched = launch(&app, "wayland-probe", None, &[], Some(ro.as_fd()), None, None).expect("launched");
        let mut status = 0;
        // SAFETY: waiting on a child this test just started.
        unsafe { libc::waitpid(launched.pid as i32, &mut status, 0) };
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0
    }

    #[test]
    fn an_application_that_takes_the_view_is_handed_the_head() {
        // Named, and actually open on the other side of exec -- the flag that would have
        // closed it is the whole thing being tested.
        assert!(exits_cleanly(
            spatiand_stream::AppKind::Vr,
            r#"[ -n "$SPATIAND_POSE_FD" ] && [ -e "/proc/self/fd/$SPATIAND_POSE_FD" ] && [ "$SPATIAND_POSE_SIZE" -gt 0 ]"#.into(),
        ));
    }

    #[test]
    fn an_application_that_takes_the_view_can_say_what_it_has_become() {
        // Its end of the control socket is open on the other side of exec, and writable.
        assert!(exits_cleanly(
            spatiand_stream::AppKind::Vr,
            r#"[ -n "$SPATIAND_CONTROL_FD" ] && [ -w "/proc/self/fd/$SPATIAND_CONTROL_FD" ]"#.into(),
        ));
    }

    #[test]
    fn a_window_is_not_told_where_the_buddy_is_looking() {
        assert!(exits_cleanly(
            spatiand_stream::AppKind::Window,
            r#"[ -z "$SPATIAND_POSE_FD" ]"#.into(),
        ));
    }

    #[test]
    fn a_launched_application_finds_the_opener_first_for_its_links() {
        // Through a real launch: what the program has across exec, whatever the host's own PATH.
        let dir = std::env::temp_dir().join(format!("spatiand-host-apps-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let opener = dir.join("spatiand-host-open");
        std::fs::write(&opener, "#!/bin/sh\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&opener, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut links = crate::links::Links::at(opener.clone(), &dir.join("links"), &dir.join("control")).unwrap();
        let bin = dir.join("links/bin");
        let app = App {
            args: vec![
                "-c".into(),
                format!(
                    r#"[ "$(command -v xdg-open)" = "{bin}/xdg-open" ] && [ "$BROWSER" = "{opener}" ] && [ "$SPATIAND_LINKS_APP" = probe ] && case "$XDG_DATA_DIRS" in "{share}:"*) true;; *) false;; esac"#,
                    bin = bin.display(),
                    opener = opener.display(),
                    share = dir.join("links/share").display()
                ),
            ],
            ..App::new("probe", "Probe", "/bin/sh")
        };
        let launched = launch(&app, "wayland-probe", None, &[], None, Some(&mut links), None).expect("launched");
        let mut status = 0;
        // SAFETY: waiting on a child this test just started.
        unsafe { libc::waitpid(launched.pid as i32, &mut status, 0) };
        assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0, "the opener was not what it found");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_launch_has_a_key_of_its_own_that_nothing_else_says() {
        let mut keys = crate::whose::Keys::default();
        // An entry that says one: no more than anybody's word.
        let app = App {
            args: vec!["-c".into(), "sleep 30".into()],
            env: vec![(crate::whose::KEY.into(), "0123456789abcdef0123456789abcdef".into())],
            ..App::new("probe", "Probe", "/bin/sh")
        };
        let mut had = Vec::new();
        for key in [keys.cut("probe"), keys.cut("probe"), None] {
            let launched = launch(&app, "wayland-probe", None, &[], None, None, key.as_deref()).expect("launched");
            // What it has across exec, and what is remembered of it for a link opened here in its name.
            let has = launched.env.get(std::ffi::OsStr::new(crate::whose::KEY)).map(|key| key.to_str().unwrap().to_string());
            assert_eq!(has, key);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let environ = format!("/proc/{}/environ", launched.pid);
            while !std::fs::read(&environ).unwrap_or_default().windows(22).any(|part| part == b"\0SPATIAND_REMOTE_APP=p") {
                assert!(std::time::Instant::now() < until, "it never became that program");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            // By descent it is this test's own, which no launch is; so only by its key.
            let whose = crate::whose::whose(&crate::whose::line_of(launched.pid as i32), &Default::default(), &keys);
            assert_eq!(whose, key.is_some().then(|| "probe".to_string()));
            had.push(has);
            // SAFETY: the process group of a child this test just started, and that child.
            unsafe {
                libc::kill(-(launched.pid as i32), libc::SIGKILL);
                libc::waitpid(launched.pid as i32, &mut 0, 0);
            }
        }
        assert!(had[0].is_some() && had[0] != had[1] && had[2].is_none(), "{} of them", had.len());
    }

    #[test]
    fn an_entry_can_override_anything_it_is_given() {
        let app = App {
            env: vec![("QT_QPA_PLATFORM".into(), "xcb".into())],
            ..App::new("thing", "Thing", "/usr/bin/thing")
        };
        let env = environment(&app, "wayland-1", None, None);
        assert!(env.contains(&("QT_QPA_PLATFORM".into(), "xcb".into())));
    }
}
