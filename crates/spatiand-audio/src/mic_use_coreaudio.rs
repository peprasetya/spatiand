//! Whether another application is recording from the microphone: the Mac's way of `mic_use.rs`.
//!
//! CoreAudio keeps an object for every process that speaks to it (macOS 14 on), each saying
//! whether that process has input running. A listener on the list of them and one on each
//! one's input devices (and "is running input") say when that changes: nothing is polled.
//!
//! **Not seen from here**: a mute of any kind. An application that keeps its input running
//! while muted (a meeting's own mute button) is, to the system, still recording.
//!
//! Left out: this process -- the room records for dictation, the assistant and a remote host
//! itself, and counts dictation's, a host's and a page's itself (`assist::MicTaken`) -- and the
//! system's own listeners for a spoken wake word.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

type Listener = unsafe extern "C" fn(object: u32, count: u32, addresses: *const Address, client: *mut c_void) -> i32;

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyDataSize(object: u32, address: *const Address, qualifier_size: u32, qualifier: *const c_void, size: *mut u32) -> i32;
    fn AudioObjectGetPropertyData(object: u32, address: *const Address, qualifier_size: u32, qualifier: *const c_void, size: *mut u32, data: *mut c_void) -> i32;
    fn AudioObjectAddPropertyListener(object: u32, address: *const Address, listener: Listener, client: *mut c_void) -> i32;
}

extern "C" {
    /// libproc's, in libSystem: a process's name by its number.
    fn proc_name(pid: i32, buffer: *mut c_void, size: u32) -> i32;
}

const fn four(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

const SYSTEM: u32 = 1;
const GLOBAL: u32 = four(b"glob");
/// `kAudioHardwarePropertyProcessObjectList`, `kAudioProcessPropertyPID`,
/// `kAudioProcessPropertyIsRunningInput`.
const PROCESSES: Address = Address { selector: four(b"prs#"), scope: GLOBAL, element: 0 };
const PID: Address = Address { selector: four(b"ppid"), scope: GLOBAL, element: 0 };
const RUNNING_INPUT: Address = Address { selector: four(b"piri"), scope: GLOBAL, element: 0 };
/// `kAudioProcessPropertyDevices` of the input side: the devices a process records from.
/// **This is what gives notice** when a process begins or stops recording; "is running input"
/// does not (macOS 27, 2026-12-21: a recorder begun and stopped twice gave four notices of
/// this and none of that, while what "is running input" read at each was right). Listening to
/// that alone, the room never knew of another application recording unless the application
/// was also started or quit at that moment -- the owner spoke to another application with
/// the pal's microphone on, and the pal took it too.
const INPUT_DEVICES: Address = Address { selector: four(b"pdv#"), scope: four(b"inpt"), element: 0 };

/// The system's own, which listen for a spoken word all day and are no call.
const SYSTEMS_OWN: &[&str] = &["corespeechd", "siriactionsd", "Siri", "assistantd", "speechrecognitiond"];

struct State {
    changed: Box<dyn Fn(Option<String>) + Send>,
    last: Option<Option<String>>,
    /// Every process recording at the last look, the system's own too: for the log.
    all: Vec<String>,
    /// The number of the look last told: an older one, ended after it, is not.
    told: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// The process objects that have a listener: claimed under this, listened to with it let go.
static WATCHED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// The number of the next look.
static LOOKS: AtomicU64 = AtomicU64::new(0);

unsafe fn number(object: u32, address: &Address) -> Option<u32> {
    let mut value = 0u32;
    let mut size = 4u32;
    (AudioObjectGetPropertyData(object, address, 0, std::ptr::null(), &mut size, &mut value as *mut u32 as *mut c_void) == 0).then_some(value)
}

/// Whether a property that is a list has anything in it.
unsafe fn any(object: u32, address: &Address) -> bool {
    let mut size = 0u32;
    AudioObjectGetPropertyDataSize(object, address, 0, std::ptr::null(), &mut size) == 0 && size > 0
}

unsafe fn processes() -> Vec<u32> {
    let mut size = 0u32;
    if AudioObjectGetPropertyDataSize(SYSTEM, &PROCESSES, 0, std::ptr::null(), &mut size) != 0 || size == 0 {
        return Vec::new();
    }
    let mut all = vec![0u32; size as usize / 4];
    if AudioObjectGetPropertyData(SYSTEM, &PROCESSES, 0, std::ptr::null(), &mut size, all.as_mut_ptr() as *mut c_void) != 0 {
        return Vec::new();
    }
    all.truncate(size as usize / 4);
    all
}

fn name_of(pid: i32) -> String {
    let mut buffer = [0u8; 256];
    let n = unsafe { proc_name(pid, buffer.as_mut_ptr() as *mut c_void, buffer.len() as u32) };
    if n <= 0 {
        return "an application".into();
    }
    String::from_utf8_lossy(&buffer[..n as usize]).into_owned()
}

/// Look at who records now, listen to any process not listened to yet, and say if it changed.
///
/// **CoreAudio is asked with no lock of this module's held** (the review of 2026-12-22): it calls
/// [`heard`] on threads of its own, which look too, and CoreAudio waits on its own lock while
/// it does; asked under `STATE` while another of its threads waited for `STATE` inside a call
/// from it, both would have waited for good. So each look asks first and takes `STATE` only to
/// tell -- and only if no look begun after it has told already: two looks at once end in either
/// order, and the later one's answer is what is so.
///
/// **Recording** is "is running input", or an input device in the process's list of devices: that
/// list is what gives notice of a recording begun or stopped, and what is read with it is then
/// what the notice was of.
fn look() {
    let number_of_look = LOOKS.fetch_add(1, Ordering::SeqCst);
    let ours = std::process::id() as i32;
    let objects = unsafe { processes() };
    let new: Vec<u32> = {
        let mut watched = WATCHED.lock().unwrap();
        let new: Vec<u32> = objects.iter().copied().filter(|o| !watched.contains(o)).collect();
        watched.extend(&new);
        new
    };
    for object in new {
        unsafe { AudioObjectAddPropertyListener(object, &RUNNING_INPUT, heard, std::ptr::null_mut()) };
        unsafe { AudioObjectAddPropertyListener(object, &INPUT_DEVICES, heard, std::ptr::null_mut()) };
    }
    let mut names = Vec::new();
    let mut all = Vec::new();
    for object in objects {
        let Some(pid) = (unsafe { number(object, &PID) }) else { continue };
        let running = unsafe { number(object, &RUNNING_INPUT) }.is_some_and(|r| r != 0) || unsafe { any(object, &INPUT_DEVICES) };
        if !running || pid as i32 == ours {
            continue;
        }
        let name = name_of(pid as i32);
        all.push(name.clone());
        if !SYSTEMS_OWN.contains(&name.as_str()) {
            names.push(name);
        }
    }
    all.sort();
    names.sort();
    let now = names.into_iter().next();
    let mut state = STATE.lock().unwrap();
    let Some(state) = state.as_mut() else { return };
    if number_of_look < state.told {
        return;
    }
    state.told = number_of_look;
    // Who records, by name, each time that changes: when the assistant heard what was said to
    // another application, the log says which one the system did or did not report.
    if all != state.all {
        log::info!("mic use: recording beside the room now: {all:?} (not counted: {SYSTEMS_OWN:?})");
        state.all = all;
    }
    if state.last.as_ref() != Some(&now) {
        state.last = Some(now.clone());
        (state.changed)(now);
    }
}

unsafe extern "C" fn heard(_: u32, _: u32, _: *const Address, _: *mut c_void) -> i32 {
    look();
    0
}

/// Watch for other applications recording: `changed` is told the name of one that does, or
/// None when none does, each time that changes -- and once at the start. For as long as the
/// process runs. `changed` is called on a thread of CoreAudio's, or on the caller's at the start.
pub fn watch(changed: impl Fn(Option<String>) + Send + 'static) {
    {
        let mut state = STATE.lock().unwrap();
        if state.is_some() {
            return;
        }
        *state = Some(State { changed: Box::new(changed), last: None, all: Vec::new(), told: 0 });
    }
    if unsafe { AudioObjectAddPropertyListener(SYSTEM, &PROCESSES, heard, std::ptr::null_mut()) } != 0 {
        log::warn!("microphone use: not watched (CoreAudio would not say which processes there are)");
    }
    look();
}
