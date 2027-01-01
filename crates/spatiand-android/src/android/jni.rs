//! The JNI surface: what `id.prasetya.spatiand.Native` calls.
//!
//! Every call is short and on the app's terms -- ints, floats, a `Surface`, a `String`. The
//! work happens on the compositor's thread, which [`Java_id_prasetya_spatiand_Native_begin`]
//! starts once and which runs for the life of the process, as the session does on the Deck: the
//! glasses and the phone's screen come and go under it without closing a window.

use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::atomic::Ordering;

use jni_sys::{jboolean, jclass, jfloat, jint, jmethodID, jobject, jstring, JNIEnv, JNI_FALSE, JNI_TRUE};
use spatiand_input::phone::Phase;
use spatiand_input::Control;

use super::phone::{self, Typed};
use super::{logging, shared, NativeWindow};

/// A Java string as a Rust one.
pub(super) unsafe fn java_string(env: *mut JNIEnv, text: jstring) -> Option<String> {
    let chars = ((**env).v1_1.GetStringUTFChars)(env, text, std::ptr::null_mut());
    if chars.is_null() {
        return None;
    }
    let owned = std::ffi::CStr::from_ptr(chars).to_string_lossy().into_owned();
    ((**env).v1_1.ReleaseStringUTFChars)(env, text, chars);
    Some(owned)
}

/// A Rust string as a Java one.
pub(super) unsafe fn new_string(env: *mut JNIEnv, text: &str) -> jstring {
    let c = std::ffi::CString::new(text.replace('\0', "")).unwrap_or_default();
    ((**env).v1_1.NewStringUTF)(env, c.as_ptr())
}

/// `Native.configDir(files, cache)`: where the session keeps things, as the Deck's XDG
/// directories. The first call; logging starts here.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_configDir(
    env: *mut JNIEnv,
    _class: jclass,
    files: jstring,
    cache: jstring,
) {
    logging::init();
    unsafe { remember_java(env) };
    let (Some(files), Some(cache)) = (unsafe { java_string(env, files) }, unsafe { java_string(env, cache) }) else {
        return;
    };
    if std::env::var_os("XDG_CONFIG_HOME").is_some() {
        return;
    }
    let run = format!("{files}/run");
    let _ = std::fs::create_dir_all(&run);
    // Set before the compositor's thread exists, from the one thread that starts it.
    for (name, value) in [
        ("HOME", files.as_str()),
        ("XDG_CONFIG_HOME", files.as_str()),
        ("XDG_DATA_HOME", files.as_str()),
        ("XDG_CACHE_HOME", cache.as_str()),
        ("XDG_RUNTIME_DIR", run.as_str()),
        ("TMPDIR", cache.as_str()),
    ] {
        std::env::set_var(name, value);
    }
    // The measured head the app unpacks, for spatial sound: see `spatiand_audio::hrtf`.
    std::env::set_var(spatiand_audio::hrtf::DATASET_ENV, format!("{files}/default.sofa"));
    log::info!("remembering in {files}/spatiand");
}

/// `Native.xkbDir(path)`: where the keyboard layouts were unpacked. See `android/xkbcommon`.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_xkbDir(env: *mut JNIEnv, _class: jclass, path: jstring) {
    if let Some(path) = unsafe { java_string(env, path) } {
        std::env::set_var("XKB_CONFIG_ROOT", path);
    }
}

/// `Native.begin()`: start the session, once. Returns at once; the session runs on its thread.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_begin(_env: *mut JNIEnv, _class: jclass) {
    let shared = shared().clone();
    if shared.running.swap(true, Ordering::SeqCst) {
        return;
    }
    let started = std::thread::Builder::new().name("spatiand".into()).spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            use smithay::reexports::calloop::EventLoop;
            use smithay::reexports::wayland_server::Display;
            let mut event_loop: EventLoop<crate::Runtime> = match EventLoop::try_new() {
                Ok(l) => l,
                Err(e) => return log::error!("no event loop: {e}"),
            };
            let mut display: Display<crate::Spatiand> = match Display::new() {
                Ok(d) => d,
                Err(e) => return log::error!("no wayland display: {e}"),
            };
            let mut display_handle = display.handle();
            let state = crate::Spatiand::new(&mut display, &event_loop.handle());
            // Android's own apps' windows come through a client of their own.
            if let Err(e) = super::apps::attach(&mut display_handle) {
                log::error!("{e}");
            }
            // What Spatiand's native programs cannot ask Android themselves: the apps that open
            // a file, and opening one with it in the room (SpatiShelf's "Open with").
            crate::xr::answer_system_with(super::apps::ask_system);
            let mut runtime = crate::Runtime { state, display_handle };
            log::info!("session started");
            if let Err(e) = super::backend::run(&mut event_loop, &mut display, &mut runtime, &shared) {
                log::error!("the session stopped: {e}");
            }
        }));
        if result.is_err() {
            log::error!("the session died; see the panic above");
        }
        // No game's stop comes any more: the pads' motors run until told.
        super::pads::set_rumble(0, 0);
        shared.running.store(false, Ordering::SeqCst);
        // **Ended by itself, always**: "Leave Spatiand" ends the whole process. The app stayed up
        // with no room in it, before glasses that were black; now it says so and closes, and is
        // opened anew, as the Mac's says "choose Restart Spatiand" and the Deck's starts again.
        super::room_stopped();
    });
    if let Err(e) = started {
        log::error!("could not start the session: {e}");
        super::shared().running.store(false, Ordering::SeqCst);
    }
}

/// `Native.start(fd)`: the glasses, through the usbfs descriptor of a `UsbDeviceConnection`.
/// The descriptor is duplicated; Java keeps the connection open and owns its own.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_start(_env: *mut JNIEnv, _class: jclass, fd: jint) -> jboolean {
    let duplicate = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if duplicate < 0 {
        log::error!("cannot duplicate the glasses' descriptor: {}", std::io::Error::last_os_error());
        return JNI_FALSE;
    }
    *shared().usb.lock().unwrap() = Some(unsafe { OwnedFd::from_raw_fd(duplicate) });
    // Opened on the loop's next pass: now, if it sleeps with no glasses.
    crate::wake::room();
    JNI_TRUE
}

/// `Native.stop()`: let go of the glasses, which puts them back in 2D on the way.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_stop(_env: *mut JNIEnv, _class: jclass) {
    shared().usb_gone.store(true, Ordering::SeqCst);
    crate::wake::room();
}

fn window_of(env: *mut JNIEnv, surface: jobject) -> Option<NativeWindow> {
    let window = unsafe { ndk_sys::ANativeWindow_fromSurface(env.cast(), surface.cast()) };
    (!window.is_null()).then_some(NativeWindow(window))
}

/// `Native.standIn(on)`: whether the glasses' display about to be drawn into is the stand-in
/// tools/beam-stand-in makes, with no glasses behind it.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_standIn(_env: *mut JNIEnv, _class: jclass, on: jni_sys::jboolean) {
    shared().stand_in.store(on, Ordering::SeqCst);
    crate::wake::room();
}

/// `Native.surface(surface)`: draw the room into this, the glasses' window.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_surface(env: *mut JNIEnv, _class: jclass, surface: jobject) {
    shared().glasses.set(window_of(env, surface));
}

/// `Native.surfaceGone()`: the glasses' window is going. Returns once nothing draws into it,
/// which is what `SurfaceHolder.Callback.surfaceDestroyed` requires.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_surfaceGone(_env: *mut JNIEnv, _class: jclass) {
    let generation = shared().glasses.set(None);
    if shared().running.load(Ordering::SeqCst) {
        shared().glasses.wait_released(generation);
    }
}

/// `Native.phoneSurface(surface)`: the phone's touch area (`super::panel`).
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_phoneSurface(env: *mut JNIEnv, _class: jclass, surface: jobject) {
    shared().phone.set(window_of(env, surface));
}

#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_phoneSurfaceGone(_env: *mut JNIEnv, _class: jclass) {
    let generation = shared().phone.set(None);
    if shared().running.load(Ordering::SeqCst) {
        shared().phone.wait_released(generation);
    }
}

/// `Native.touch(action, id, x, y)`: one touch on the touch area, in its own 0..1 coordinates.
/// `action` is 0 down, 1 move, 2 up, 3 cancel.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_touch(
    _env: *mut JNIEnv,
    _class: jclass,
    action: jint,
    id: jint,
    x: jfloat,
    y: jfloat,
) {
    let phase = match action {
        0 => Phase::Down,
        1 => Phase::Move,
        2 => Phase::Up,
        _ => Phase::Cancel,
    };
    phone::touch(phase, id, x, y);
}

/// `Native.rotation(x, y, z, w)`: the phone's orientation, from its game rotation vector.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_rotation(
    _env: *mut JNIEnv,
    _class: jclass,
    x: jfloat,
    y: jfloat,
    z: jfloat,
    w: jfloat,
) {
    let q = glam::DQuat::from_xyzw(x as f64, y as f64, z as f64, w as f64).normalize();
    phone::input().lock().unwrap().rotation = Some(q);
}

/// `Native.button(which, down)`: 0 is the orange key (STEAM), 1 the home button (`⋯`), 2 back
/// (B).
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_button(
    _env: *mut JNIEnv,
    _class: jclass,
    which: jint,
    down: jboolean,
) {
    let control = match which {
        0 => Control::Steam,
        1 => Control::Quick,
        2 => Control::B,
        _ => return,
    };
    phone::input().lock().unwrap().buttons.push((control, down == JNI_TRUE));
}

/// `Native.key(code, down)`: a key, by Android's `KeyEvent` code. Returns whether it was one
/// the session takes.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_key(
    _env: *mut JNIEnv,
    _class: jclass,
    code: jint,
    down: jboolean,
) -> jboolean {
    match super::keys::from_android(code) {
        Some(code) => {
            phone::input().lock().unwrap().keys.push(Typed::Key { code, pressed: down == JNI_TRUE });
            JNI_TRUE
        }
        None => JNI_FALSE,
    }
}

/// `Native.text(text)`: what Android's own keyboard committed.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_text(env: *mut JNIEnv, _class: jclass, text: jstring) {
    let Some(text) = (unsafe { java_string(env, text) }) else { return };
    let mut input = phone::input().lock().unwrap();
    input.keys.extend(text.chars().map(Typed::Char));
}

/// `Native.recenter()`: the HUD's Recentre, from the phone: the room and the laser both.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_recenter(_env: *mut JNIEnv, _class: jclass) {
    // Recentring is the HUD's to do, with everything it moves; the laser is re-aimed with it.
    phone::input().lock().unwrap().reaim = true;
    super::recentre_requested().store(true, Ordering::SeqCst);
}

/// `Native.audioOutput(id)`: play the room's sound to this Android audio device; 0 for
/// wherever Android routes it.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_audioOutput(_env: *mut JNIEnv, _class: jclass, id: jint) {
    spatiand_audio::server::set_output_device(id);
}

/// `Native.battery(level, scale, status, plugged)`: the phone's battery from
/// `ACTION_BATTERY_CHANGED`, for the status pill, as the Deck reads its own from sysfs (which an
/// app may not read here). A scale of 0 takes it away.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_battery(
    _env: *mut JNIEnv,
    _class: jclass,
    level: jint,
    scale: jint,
    status: jint,
    plugged: jint,
) {
    crate::status::set_android_battery(crate::status::Battery::from_android(level, scale, status, plugged));
}

/// `Native.volume(level, max, muted)`: the phone's media volume, as it is at the start and at
/// each change (`Volume.java`), for the room to show when it changes ([`crate::volume_shown`]).
/// A max of 0 or less is no volume to read.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_volume(
    _env: *mut JNIEnv,
    _class: jclass,
    level: jint,
    max: jint,
    muted: jboolean,
) {
    if max <= 0 {
        return crate::volume_shown::forget();
    }
    crate::volume_shown::tell(level.max(0) as f32 / max as f32, muted == JNI_TRUE);
}

/// `Native.micOurs(session)`: whether the recording with this audio session is the room's own
/// (`MicUse.java`).
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_micOurs(_env: *mut JNIEnv, _class: jclass, session: jint) -> jboolean {
    if spatiand_audio::server::records_as(session) { JNI_TRUE } else { JNI_FALSE }
}

/// `Native.micUse(in_use)`: whether another application is recording from the microphone and
/// is given its sound, at the start and at each change (`MicUse.java`). Android does not say
/// whose it is.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_micUse(_env: *mut JNIEnv, _class: jclass, in_use: jboolean) {
    crate::assist::mic_use((in_use == JNI_TRUE).then(|| "another application".to_string()));
}

/// `Native.padButton(device, code, down)`: a gamepad's button. Returns whether it was one.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_padButton(
    _env: *mut JNIEnv,
    _class: jclass,
    device: jint,
    code: jint,
    down: jboolean,
) -> jboolean {
    if super::pads::button(device, code, down == JNI_TRUE) { JNI_TRUE } else { JNI_FALSE }
}

/// `Native.padAxes(device, lx, ly, rx, ry, lt, rt, hatX, hatY)`: a gamepad's sticks and triggers.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_id_prasetya_spatiand_Native_padAxes(
    _env: *mut JNIEnv,
    _class: jclass,
    device: jint,
    lx: jfloat,
    ly: jfloat,
    rx: jfloat,
    ry: jfloat,
    lt: jfloat,
    rt: jfloat,
    hat_x: jfloat,
    hat_y: jfloat,
) {
    super::pads::axes(device, lx, ly, rx, ry, lt, rt, hat_x, hat_y);
}

/// `Native.mouse(dx, dy, buttons, wheelUp, wheelRight)`: a mouse or a keyboard's trackpad.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_mouse(
    _env: *mut JNIEnv,
    _class: jclass,
    dx: jfloat,
    dy: jfloat,
    buttons: jint,
    wheel_up: jfloat,
    wheel_right: jfloat,
) {
    super::phone::mouse(dx, dy, buttons, wheel_up, wheel_right);
}

/// `Native.padTouch(device, x, y, touched, clicked)`: a gamepad's touchpad, 0..1.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_padTouch(
    _env: *mut JNIEnv,
    _class: jclass,
    device: jint,
    x: jfloat,
    y: jfloat,
    touched: jboolean,
    clicked: jboolean,
) {
    super::pads::touch(device, x, y, touched == JNI_TRUE, clicked == JNI_TRUE);
}

/// `Native.padGyro(device, x, y, z)`: a gamepad's gyro, radians a second.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_padGyro(
    _env: *mut JNIEnv,
    _class: jclass,
    device: jint,
    x: jfloat,
    y: jfloat,
    z: jfloat,
) {
    super::pads::gyro(device, x, y, z);
}

/// `Native.padGone(device)`: a gamepad went away.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_padGone(_env: *mut JNIEnv, _class: jclass, device: jint) {
    super::pads::gone(device);
}

/// `Native.nextRumble()`: what a game asked the pad's motors to do, packed strong << 16 | weak,
/// 0..65535 each, waiting with no time limit until it asks. From a thread of the app's own.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_nextRumble(_env: *mut JNIEnv, _class: jclass) -> jni_sys::jlong {
    super::pads::next_rumble()
}

/// `Native.recordingsDir(path)`: where recordings are written before the app publishes them.
/// Before `begin()`.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_recordingsDir(env: *mut JNIEnv, _class: jclass, path: jstring) {
    if let Some(path) = unsafe { java_string(env, path) } {
        std::env::set_var("SPATIAND_RECORDINGS", path);
    }
}

/// `Native.takeRecording()`: a finished recording's path, for the app to move to
/// `Movies/Spatiand`; null for none.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_takeRecording(env: *mut JNIEnv, _class: jclass) -> jstring {
    match super::record::take_finished() {
        Some(path) => unsafe { new_string(env, &path) },
        None => std::ptr::null_mut(),
    }
}

/// `Native.finishRecordings(ms)`: wait, up to `ms`, for a recording stopped as the app leaves
/// to have its file finished; whether it was. From a thread of the app's own, before the
/// process is ended.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_finishRecordings(_env: *mut JNIEnv, _class: jclass, ms: jint) -> jboolean {
    super::record::wait_finished(std::time::Duration::from_millis(ms.max(0) as u64)) as jboolean
}

/// `Native.nextBuzz()`: the next buzz for the phone -- 0 click, 1 tick, 2 alert -- waiting with
/// no time limit for one. Called from a thread of the app's own.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_nextBuzz(_env: *mut JNIEnv, _class: jclass) -> jint {
    super::phone::next_buzz()
}

/// `Native.audioInput(id)`: record the microphone sent to hosts from this Android audio
/// device; 0 for Android's choice.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_audioInput(_env: *mut JNIEnv, _class: jclass, id: jint) {
    spatiand_audio::server::set_input_device(id);
}

/// `Native.status()`: a line for the phone's screen. Read when the app is told it changed
/// (`super::screen_changed`).
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_status(env: *mut JNIEnv, _class: jclass) -> jstring {
    let line = shared().status.lock().unwrap().clone();
    unsafe { new_string(env, &line) }
}

/// `Native.waiting(had)`: what the phone's screen says while there are no glasses -- the Deck's
/// waiting screen in a phone's words (`crate::waiting::phone_message`), with the glasses this
/// build knows from the same device table; `had` once glasses have been in this session. With
/// the battery as the app last handed it over: glasses that went while it was low are told so.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_waiting(env: *mut JNIEnv, _class: jclass, had: jboolean) -> jstring {
    unsafe { new_string(env, &crate::waiting::phone_message(had == JNI_TRUE, crate::status::battery())) }
}

/// Hosts paired before the session read its preferences, in the `hosts.toml` the first Android
/// build kept, become the preferences' remote hosts: pairing again is not something to ask of
/// anyone for an upgrade.
pub fn adopt_paired_hosts(prefs: &mut crate::prefs::Prefs) {
    #[derive(serde::Deserialize)]
    struct Entry {
        address: String,
        fingerprint: String,
        #[serde(default)]
        launch: Vec<String>,
    }
    #[derive(serde::Deserialize)]
    struct File {
        #[serde(default)]
        host: Vec<Entry>,
    }
    let path = spatiand_track::config::config_dir().join("hosts.toml");
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let Ok(file) = toml::from_str::<File>(&text) else { return };
    let mut changed = false;
    for entry in file.host {
        if prefs.remotes.iter().any(|r| r.host == entry.address) {
            continue;
        }
        log::info!("adopting {} from hosts.toml", entry.address);
        prefs.remotes.push(crate::prefs::RemoteHost {
            host: entry.address,
            fingerprint: entry.fingerprint,
            launch: entry.launch,
            on_demand: false,
        });
        changed = true;
    }
    if changed {
        prefs.save();
        let _ = std::fs::rename(&path, path.with_extension("toml.adopted"));
    }
}

/// `Native.apps(json)`: the phone's apps, for the launcher. See `Shell.listApps`.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_apps(env: *mut JNIEnv, _class: jclass, json: jstring) {
    if let Some(json) = unsafe { java_string(env, json) } {
        super::apps::set_apps(&json);
    }
}

/// `Native.shellReady(ready)`: Spatiand's shell helper has come, or gone.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_shellReady(_env: *mut JNIEnv, _class: jclass, ready: jboolean) {
    super::apps::set_ready(ready != JNI_FALSE);
}

/// `Native.appGone(display)`: an app's display has nothing left on it.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_appGone(_env: *mut JNIEnv, _class: jclass, display: jint) {
    super::apps::gone(display);
}

/// `Native.appSecure(display, on)`: the helper saw an app begin, or stop, hiding its picture.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_appSecure(_env: *mut JNIEnv, _class: jclass, display: jint, on: jboolean) {
    super::apps::protected(display, on != JNI_FALSE);
}

/// `Native.flat(on)`: the glasses are lent to one of the phone's apps, flat, or given back.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_flat(_env: *mut JNIEnv, _class: jclass, on: jboolean) {
    shared().flat.store(on != JNI_FALSE, Ordering::SeqCst);
    crate::wake::room();
}

/// `Native.appsTap(x, y)`: a click in the newest of the phone's apps' windows.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_appsTap(_env: *mut JNIEnv, _class: jclass, x: jint, y: jint) {
    super::apps::tap(x as f64, y as f64);
}

/// `Native.windowAsk(what)`: the window in use's own menu, driven with no pointer.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_windowAsk(env: *mut JNIEnv, _class: jclass, what: jstring) {
    if let Some(what) = unsafe { java_string(env, what) } {
        super::window_asked().lock().unwrap_or_else(|e| e.into_inner()).push(what);
    }
}

/// `Native.appsType(text)`: text typed into the newest of the phone's apps' windows.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_appsType(env: *mut JNIEnv, _class: jclass, text: jstring) {
    if let Some(text) = unsafe { java_string(env, text) } {
        super::apps::type_in(&text);
    }
}

/// `Native.appsSay(text)`: the app's word about the phone's apps, for the buddy: "Android
/// apps", a line break, then what is the matter.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_appsSay(env: *mut JNIEnv, _class: jclass, text: jstring) {
    if let Some(text) = unsafe { java_string(env, text) } {
        super::apps::tell(&text);
    }
}

/// `Native.deviceName(name)`: what the phone is called (Settings' device name, or its model), for
/// the launcher's list of machines, pairing with hosts and SpatiKey: Android's host name is
/// "localhost". Before `begin()`.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_deviceName(env: *mut JNIEnv, _class: jclass, name: jstring) {
    if let Some(name) = unsafe { java_string(env, name) } {
        *crate::system::DEVICE_NAME.lock().unwrap() = name;
    }
}

/// `Native.clipboardText(text)`: the phone's clipboard holds this text now.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_clipboardText(env: *mut JNIEnv, _class: jclass, text: jstring) {
    if let Some(text) = unsafe { java_string(env, text) } {
        super::clipboard::copied_text(text);
    }
}

/// `Native.clipboardSecret()`: the phone's clipboard holds text marked sensitive now, not read.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_clipboardSecret(_env: *mut JNIEnv, _class: jclass) {
    super::clipboard::copied_secret();
}

/// `Native.clipboardSecretText(text)`: that text, asked for by a paste; empty if it is gone.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_clipboardSecretText(env: *mut JNIEnv, _class: jclass, text: jstring) {
    super::clipboard::secret_read(unsafe { java_string(env, text) }.unwrap_or_default());
}

/// `Native.clipboardImage(png)`: the phone's clipboard holds this picture now, as PNG.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_clipboardImage(env: *mut JNIEnv, _class: jclass, png: jni_sys::jbyteArray) {
    let png = unsafe { super::clipboard::java_bytes(env, png) };
    super::clipboard::copied_png(png);
}

/// `Native.notice(key, app, title, text)`: one of the phone's notifications, posted or posted
/// again, that would interrupt on the phone.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_notice(
    env: *mut JNIEnv,
    _class: jclass,
    key: jstring,
    app: jstring,
    title: jstring,
    text: jstring,
) {
    let read = |s: jstring| if s.is_null() { String::new() } else { unsafe { java_string(env, s) }.unwrap_or_default() };
    let (key, app, title, text) = (read(key), read(app), read(title), read(text));
    super::notices::posted(&key, &app, &title, &text);
}

/// `Native.noticeGone(key)`: a notification was taken away.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_noticeGone(env: *mut JNIEnv, _class: jclass, key: jstring) {
    if let Some(key) = unsafe { java_string(env, key) } {
        super::notices::removed(&key);
    }
}

/// `Native.audioDevices(json)`: the phone's sound devices and which are in use, for the room's
/// settings: `[{"id", "name", "input", "current"}]`, outputs first.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_audioDevices(env: *mut JNIEnv, _class: jclass, json: jstring) {
    if let Some(json) = unsafe { java_string(env, json) } {
        super::sound::set(&json);
    }
}

/// `Native.openApp(component, label)`: one of the phone's apps into the room, as from the launcher.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_openApp(env: *mut JNIEnv, _class: jclass, component: jstring, label: jstring) {
    let (Some(component), Some(label)) = (unsafe { java_string(env, component) }, unsafe { java_string(env, label) }) else {
        return;
    };
    super::apps::launch(&spatiand_shell::AppEntry { name: label, exec: component, icon: None, categories: Vec::new(), working_dir: None });
}

// --- Wireless debugging: how the app starts its shell helper itself (crates/spatiand-adb) ---

/// `Native.adbPair(host, port, code, keyPath, name)`: pair the key in `keyPath` (PKCS#8 DER)
/// with the phone's Wireless debugging, listed there as `name`. Blocks for the exchange; "" when
/// paired, or what went wrong.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_adbPair(
    env: *mut JNIEnv,
    _class: jclass,
    host: jstring,
    port: jint,
    code: jstring,
    key: jstring,
    name: jstring,
) -> jstring {
    let read = |s| unsafe { java_string(env, s) }.unwrap_or_default();
    let (host, code, key, name) = (read(host), read(code), read(key), read(name));
    let result = adb_key(&key).and_then(|key| {
        let address = std::net::SocketAddr::new(host.parse().map_err(|e| format!("{host}: {e}"))?, port as u16);
        spatiand_adb::pair(address, &code, &key, &name)
    });
    let said = match result {
        Ok(guid) => {
            log::info!("paired with Wireless debugging ({guid})");
            String::new()
        }
        Err(e) => {
            log::warn!("pairing: {e}");
            e
        }
    };
    unsafe { new_string(env, &said) }
}

/// `Native.adbRun(host, port, keyPath, command)`: run `command` as the shell user through the
/// phone's Wireless debugging, with the key paired. Blocks until it ends; its output, or
/// "error: " and what went wrong.
#[no_mangle]
pub extern "system" fn Java_id_prasetya_spatiand_Native_adbRun(
    env: *mut JNIEnv,
    _class: jclass,
    host: jstring,
    port: jint,
    key: jstring,
    command: jstring,
) -> jstring {
    let read = |s| unsafe { java_string(env, s) }.unwrap_or_default();
    let (host, key, command) = (read(host), read(key), read(command));
    let result = adb_key(&key).and_then(|key| {
        let address = std::net::SocketAddr::new(host.parse().map_err(|e| format!("{host}: {e}"))?, port as u16);
        let mut adb = spatiand_adb::Connection::connect(address, &key)?;
        log::info!("adb: {}", adb.banner.split(';').next().unwrap_or(""));
        adb.exec(&command)
    });
    let said = match result {
        Ok(output) => String::from_utf8_lossy(&output).into_owned(),
        Err(e) => {
            log::warn!("adb: {e}");
            format!("error: {e}")
        }
    };
    unsafe { new_string(env, &said) }
}

fn adb_key(path: &str) -> Result<spatiand_adb::AdbKey, String> {
    let der = std::fs::read(path).map_err(|e| format!("no key at {path}: {e}"))?;
    spatiand_adb::AdbKey::from_pkcs8(&der)
}

// --- calling the app's Java from the compositor's threads ---

static VM: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
static SHELL_CLASS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

/// Keep what calling Java back needs, from a call Java made: the VM, and `Shell` found by the
/// app's own class loader -- a thread the app did not start sees only the system's classes.
unsafe fn remember_java(env: *mut JNIEnv) {
    let mut vm: *mut jni_sys::JavaVM = std::ptr::null_mut();
    if ((**env).v1_1.GetJavaVM)(env, &mut vm) == jni_sys::JNI_OK && !vm.is_null() {
        let _ = VM.set(vm as usize);
    }
    if SHELL_CLASS.get().is_some() {
        return;
    }
    let class = ((**env).v1_1.FindClass)(env, c"id/prasetya/spatiand/Shell".as_ptr());
    if class.is_null() {
        ((**env).v1_1.ExceptionClear)(env);
        return log::warn!("no Shell class: Android's apps cannot be shown");
    }
    let global = ((**env).v1_1.NewGlobalRef)(env, class);
    ((**env).v1_1.DeleteLocalRef)(env, class);
    let _ = SHELL_CLASS.set(global as usize);
}

/// A thread of ours that was attached to the VM here, let go of when the thread ends: Android's
/// runtime aborts the whole process when a thread still attached returns, so a thread that only
/// meant to end -- the apps' windows' on an error, the session's on a panic, both caught so that
/// the app lives on -- took the app with it.
struct Attached(*mut jni_sys::JavaVM);

impl Drop for Attached {
    fn drop(&mut self) {
        unsafe { ((**self.0).v1_1.DetachCurrentThread)(self.0) };
    }
}

thread_local! {
    static ATTACHED: std::cell::RefCell<Option<Attached>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` with this thread's JNI environment and the `Shell` class, attaching the thread to the
/// VM the first time (as a daemon, so the VM never waits for it; it is detached when it ends).
/// Local references `f` makes are dropped after it; a Java exception is logged and cleared.
/// `None` before the app has called in once.
pub fn with_shell<R>(f: impl FnOnce(*mut JNIEnv, jclass) -> R) -> Option<R> {
    let vm = *VM.get()? as *mut jni_sys::JavaVM;
    let class = *SHELL_CLASS.get()? as jclass;
    unsafe {
        let mut env: *mut std::ffi::c_void = std::ptr::null_mut();
        if ((**vm).v1_2.GetEnv)(vm, &mut env, jni_sys::JNI_VERSION_1_6) != jni_sys::JNI_OK {
            if ((**vm).v1_4.AttachCurrentThreadAsDaemon)(vm, &mut env, std::ptr::null_mut()) != jni_sys::JNI_OK {
                return None;
            }
            // Only a thread attached here is detached here: one Java started is the VM's own.
            let _ = ATTACHED.try_with(|attached| *attached.borrow_mut() = Some(Attached(vm)));
        }
        let env = env as *mut JNIEnv;
        if ((**env).v1_2.PushLocalFrame)(env, 16) != 0 {
            ((**env).v1_1.ExceptionClear)(env);
            return None;
        }
        let result = f(env, class);
        if ((**env).v1_2.ExceptionCheck)(env) != JNI_FALSE {
            ((**env).v1_1.ExceptionDescribe)(env);
            ((**env).v1_1.ExceptionClear)(env);
        }
        ((**env).v1_2.PopLocalFrame)(env, std::ptr::null_mut());
        Some(result)
    }
}

/// A static method of `Shell`, by name and JNI signature.
///
/// # Safety
/// `env` and `class` must be what [`with_shell`] handed over.
pub unsafe fn shell_method(env: *mut JNIEnv, class: jclass, name: &std::ffi::CStr, signature: &std::ffi::CStr) -> Option<jmethodID> {
    let method = ((**env).v1_1.GetStaticMethodID)(env, class, name.as_ptr(), signature.as_ptr());
    if method.is_null() {
        ((**env).v1_1.ExceptionClear)(env);
        log::warn!("no Shell.{}", name.to_string_lossy());
        return None;
    }
    Some(method)
}
