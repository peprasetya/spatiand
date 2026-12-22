//! `spatiand-host-open <what to open>`: run by an application `spatiand-host` started, as its
//! `xdg-open`, its `$BROWSER` and its default browser. See the library half for the whole of it.
//!
//! Its exit is `xdg-open`'s: 0 opened (or sent to the device), 3 no tool to open it with, 4 it
//! could not be opened -- here, that what was handed on kept coming back. As `$BROWSER` it does not
//! wait to hear how an address went that is opened here.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use spatiand_host_open::{ask_host, asked, browser_commands, may_ask, real_opener, restore, stand_in, turn, var, Answer, Asked, StandIn, PATIENCE, TURNS};

fn main() {
    let mut args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut env: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
    let me = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(spatiand_host_open::PROGRAM));

    let turns = turn(&env);
    if turns >= TURNS {
        eprintln!("spatiand-host-open: what was handed to this computer's own opener came back here {turns} times; not opened");
        std::process::exit(4);
    }
    let mut browser = None;
    match stand_in(&args) {
        // Handed on before, and back by the entry: this computer's opener was still given the host's
        // folder, as nothing said to `restore` which it is. The browser itself, or it goes round.
        Some(StandIn::Link(_)) if turns > 0 => start(&args[1..], &mut env, &me),
        Some(StandIn::Link(link)) => browser = Some(std::mem::replace(&mut args, vec![link]).split_off(1)),
        Some(StandIn::Browser(command)) => start(&command, &mut env, &me),
        None => {}
    }
    if may_ask(&env) {
        if let Asked::Link(url) = asked(&args) {
            let socket = PathBuf::from(env.get(&OsString::from(var::SOCKET)).cloned().unwrap_or_default());
            let app = env.get(&OsString::from(var::APP)).map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
            match ask_host(&socket, &app, &url, PATIENCE) {
                Ok(Answer::Sent) => return,
                // Why, for the application's own log (the host's journal, where it started it): never
                // the link itself.
                Ok(Answer::Here(why)) => eprintln!("spatiand-host-open: opened on this computer: {why}"),
                Err(e) => eprintln!("spatiand-host-open: no host answered ({e}); opened on this computer"),
            }
        }
    }
    // By the entry, on a computer with no xdg-open, which GIO never needed: the browser itself.
    let path = env.get(&OsString::from("PATH")).cloned().unwrap_or_default();
    if let Some(command) = browser.filter(|_| real_opener(&path, &me).is_none()) {
        start(&command, &mut env, &me);
    }
    hand_on(&args, &mut env, &me);
}

/// The default browser itself, as its own entry would have started it, with the environment as it
/// was. Does not return.
fn start(command: &[OsString], env: &mut BTreeMap<OsString, OsString>, me: &std::path::Path) -> ! {
    restore(env, me);
    let error = Command::new(&command[0]).args(&command[1..]).env_clear().envs(env.iter()).exec();
    eprintln!("spatiand-host-open: could not run {}: {error}", command[0].display());
    std::process::exit(3);
}

/// To the machine's own opener, as it was asked, with the environment as it was. Does not return.
fn hand_on(args: &[OsString], env: &mut BTreeMap<OsString, OsString>, me: &std::path::Path) -> ! {
    let browser_was = env.get(&OsString::from(var::BROWSER_WAS)).cloned();
    restore(env, me);
    let path = env.get(&OsString::from("PATH")).cloned().unwrap_or_default();
    if let Some(real) = real_opener(&path, me) {
        let mut opener = Command::new(&real);
        opener.args(args).env_clear().envs(env.iter());
        // By its own name this is $BROWSER, and what asks that for an address may wait for it to end
        // (Python's webbrowser does, and not for an xdg-open): but the computer's opener may be its
        // browser until that is closed. So it is started then, not become, in a group of its own
        // that a Ctrl+C meant for what asked does not reach. (Not for a plain file, which what asked
        // may take away once this ends, as `man -H` does; nor for the host, which waits for nothing
        // and knows this process as the application's: `Links::open_here`.)
        let as_xdg_open = std::env::args_os().next().is_some_and(|called| std::path::Path::new(&called).ends_with("xdg-open"));
        let by_the_host = env.get(&OsString::from(var::LINKS)).is_some_and(|links| links == "here");
        let address = matches!(args, [only] if only.to_string_lossy().contains("://"));
        let error = if !as_xdg_open && !by_the_host && address {
            match opener.process_group(0).spawn() {
                Ok(_) => std::process::exit(0),
                Err(error) => error,
            }
        } else {
            opener.exec()
        };
        eprintln!("spatiand-host-open: could not run {}: {error}", real.display());
        std::process::exit(3);
    }
    // No xdg-open on this computer: what BROWSER was, as xdg-open itself would have used it.
    if let (Some(browser), [only]) = (browser_was.as_ref().and_then(|b| b.to_str()), args) {
        for words in browser_commands(browser, &only.to_string_lossy()) {
            let Some((program, rest)) = words.split_first() else { continue };
            match Command::new(program).args(rest).env_clear().envs(env.iter()).status() {
                Ok(status) if status.success() => std::process::exit(0),
                _ => continue,
            }
        }
    }
    eprintln!("spatiand-host-open: this computer has no xdg-open to open it with");
    std::process::exit(3);
}
