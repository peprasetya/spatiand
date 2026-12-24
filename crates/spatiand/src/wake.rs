//! **The room's loop woken by what happens**, from any thread: the phone's and the Mac's loop with
//! no glasses sleeps until something is to be done (`spatiand-android`'s `backend.rs`), and each
//! thing that changes what it does says so here ([`room`]): the app handing over the glasses or
//! their display, the Mac's desktop, the assistant's setting, its microphone, a sound that waits
//! for its window. A client's request wakes it by itself: the display's own descriptor is among
//! what it waits on.
//!
//! On the Deck nothing waits here: its loop draws the room, and [`room`] does nothing.

use std::sync::Mutex;

use smithay::reexports::calloop;

/// The loop's ping, while there is a loop: the phone's session can end and begin again in one
/// process, each with a loop of its own.
static PING: Mutex<Option<calloop::ping::Ping>> = Mutex::new(None);

/// The loop of the session beginning, woken by [`room`] from now on.
#[cfg_attr(not(any(target_os = "android", target_os = "macos")), allow(dead_code))] // the Mac's and the Beam Pro's loop
pub fn install(handle: &calloop::LoopHandle<'static, crate::Runtime>) -> Result<(), Box<dyn std::error::Error>> {
    let (ping, source) = calloop::ping::make_ping()?;
    // Nothing to do on the ping itself: the loop goes round, and looks at what changed.
    handle.insert_source(source, |_, _, _| {}).map_err(|e| e.error)?;
    *PING.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ping);
    Ok(())
}

/// Something the room's loop looks at has changed: it goes round now, if it was asleep.
pub fn room() {
    if let Some(ping) = PING.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
        ping.ping();
    }
}
