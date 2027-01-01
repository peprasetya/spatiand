//! The Mac's volume, told to the room so that it can show a change of it
//! ([`crate::volume_shown`]).
//!
//! The Mac's keys turn the volume of its default output, and macOS's own picture of it comes
//! up on the Mac's screen -- which, in the room, the buddy is not looking at. So this listens,
//! through CoreAudio, to that device's volume and mute, and to which device is the default
//! (the listeners follow it), and tells the room each time one of them says something changed.
//! The room decides what is a change worth showing.
//!
//! It is also turned here, for a controller layout's volume keys ([`set_level`], [`set_muted`];
//! `crate::volume_keys` has the steps, the Deck's), and shown because it is then heard of.
//!
//! Only the room draws it. On the Mac's desktop (2D mode) nothing of the room is drawn, and
//! macOS's own picture is in front of the owner as on any Mac.
//!
//! A device with no volume of its own -- a display's speakers over DisplayPort, the glasses'
//! among them -- has nothing to read and nothing to turn: the Mac's keys do nothing there, and
//! the room shows nothing.

use std::ffi::c_void;
use std::sync::Mutex;

type ObjectId = u32;
type Status = i32;

/// `AudioObjectPropertyAddress`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

/// `AudioObjectPropertyListenerProc`.
type Listener = unsafe extern "C" fn(object: ObjectId, count: u32, addresses: *const Address, client: *mut c_void) -> Status;

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectHasProperty(object: ObjectId, address: *const Address) -> u8;
    fn AudioObjectGetPropertyData(
        object: ObjectId,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> Status;
    fn AudioObjectIsPropertySettable(object: ObjectId, address: *const Address, settable: *mut u8) -> Status;
    fn AudioObjectSetPropertyData(
        object: ObjectId,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: u32,
        data: *const c_void,
    ) -> Status;
    fn AudioObjectAddPropertyListener(object: ObjectId, address: *const Address, listener: Listener, client: *mut c_void) -> Status;
    fn AudioObjectRemovePropertyListener(object: ObjectId, address: *const Address, listener: Listener, client: *mut c_void) -> Status;
}

/// A four-character code, as CoreAudio names its properties.
const fn code(name: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*name)
}

/// `kAudioObjectSystemObject`.
const SYSTEM: ObjectId = 1;
/// `kAudioObjectUnknown`.
const NO_DEVICE: ObjectId = 0;
/// `kAudioObjectPropertyScopeGlobal`, `kAudioObjectPropertyScopeOutput`.
const GLOBAL: u32 = code(b"glob");
const OUTPUT: u32 = code(b"outp");
/// `kAudioObjectPropertyElementMain`.
const MAIN: u32 = 0;
/// `kAudioHardwarePropertyDefaultOutputDevice`.
const DEFAULT_OUTPUT: Address = Address { selector: code(b"dOut"), scope: GLOBAL, element: MAIN };
/// `kAudioHardwarePropertyServiceRestarted`: the Mac's sound service has started again (a sound driver was
/// put on this Mac or taken off it, or the service died), and who listened to what is forgotten.
const SERVICE_RESTARTED: Address = Address { selector: code(b"srst"), scope: GLOBAL, element: MAIN };
/// `kAudioHardwareServiceDeviceProperty_VirtualMainVolume`: the one volume the Mac's keys and
/// its slider turn, whatever the device has underneath (one control, or one a channel).
const VIRTUAL_VOLUME: Address = Address { selector: code(b"vmvc"), scope: OUTPUT, element: MAIN };
/// `kAudioDevicePropertyVolumeScalar`, of the device's main element or of a channel.
const fn channel_volume(element: u32) -> Address {
    Address { selector: code(b"volm"), scope: OUTPUT, element }
}
/// `kAudioDevicePropertyMute`.
const MUTE: Address = Address { selector: code(b"mute"), scope: OUTPUT, element: MAIN };

/// What is listened to on the default output: its volume by each name it may have -- a change
/// is announced under the one that changed -- and its mute.
const HEARD: [Address; 5] = [VIRTUAL_VOLUME, channel_volume(0), channel_volume(1), channel_volume(2), MUTE];

/// The device being listened to, or [`NO_DEVICE`].
static LISTENING: Mutex<ObjectId> = Mutex::new(NO_DEVICE);

/// One value of a property, if the object has it and gives it.
unsafe fn read<T: Copy + Default>(object: ObjectId, address: Address) -> Option<T> {
    if AudioObjectHasProperty(object, &address) == 0 {
        return None;
    }
    let mut value = T::default();
    let mut size = std::mem::size_of::<T>() as u32;
    let status = AudioObjectGetPropertyData(object, &address, 0, std::ptr::null(), &mut size, &mut value as *mut T as *mut c_void);
    (status == 0 && size as usize == std::mem::size_of::<T>()).then_some(value)
}

/// Set a property, if the object has it and lets it be set. Whether it was.
unsafe fn write<T: Copy>(object: ObjectId, address: Address, value: T) -> bool {
    let mut settable = 0u8;
    AudioObjectHasProperty(object, &address) != 0
        && AudioObjectIsPropertySettable(object, &address, &mut settable) == 0
        && settable != 0
        && AudioObjectSetPropertyData(
            object,
            &address,
            0,
            std::ptr::null(),
            std::mem::size_of::<T>() as u32,
            &value as *const T as *const c_void,
        ) == 0
}

/// The default output, whose volume the Mac's own keys turn.
unsafe fn output() -> Option<ObjectId> {
    read::<ObjectId>(SYSTEM, DEFAULT_OUTPUT).filter(|device| *device != NO_DEVICE)
}

/// The default output's volume, 0 to 1, and whether it is muted. `None` for one that has none.
pub fn state() -> Option<(f32, bool)> {
    // SAFETY: as in `follow`.
    unsafe {
        let device = output()?;
        Some((level(device)?, read::<u32>(device, MUTE).is_some_and(|m| m != 0)))
    }
}

/// Set the default output's volume, by the name it is read by (`level`).
pub fn set_level(to: f32) {
    // SAFETY: as in `follow`.
    unsafe {
        let Some(device) = output() else { return };
        if write(device, VIRTUAL_VOLUME, to) || write(device, channel_volume(0), to) {
            return;
        }
        let (left, right) = (write(device, channel_volume(1), to), write(device, channel_volume(2), to));
        if !left && !right {
            log::warn!("volume: output device {device} does not let its volume be set");
        }
    }
}

/// Mute the default output, or let it be heard again.
pub fn set_muted(muted: bool) {
    // SAFETY: as in `follow`.
    unsafe {
        let Some(device) = output() else { return };
        // (One with no mute is never muted: turned up from silence, there is nothing to undo.)
        if !write(device, MUTE, muted as u32) && muted {
            log::warn!("volume: output device {device} cannot be muted");
        }
    }
}

/// The device's volume, 0 to 1: the virtual main volume, or failing that its main control's,
/// or the mean of its first two channels'.
unsafe fn level(device: ObjectId) -> Option<f32> {
    if let Some(level) = read::<f32>(device, VIRTUAL_VOLUME).or_else(|| read::<f32>(device, channel_volume(0))) {
        return Some(level);
    }
    match (read::<f32>(device, channel_volume(1)), read::<f32>(device, channel_volume(2))) {
        (Some(left), Some(right)) => Some((left + right) / 2.0),
        (one, other) => one.or(other),
    }
}

/// Tell the room the volume and mute of `device` as they are now, or that there is none.
unsafe fn tell(device: ObjectId) {
    match level(device) {
        Some(level) => {
            let muted = read::<u32>(device, MUTE).is_some_and(|m| m != 0);
            crate::volume_shown::tell(level, muted);
        }
        None => crate::volume_shown::forget(),
    }
}

/// Something of the default output changed: CoreAudio's call, on a thread of its own.
unsafe extern "C" fn device_changed(object: ObjectId, _count: u32, _addresses: *const Address, _client: *mut c_void) -> Status {
    // A word from a device no longer listened to (it was the default a moment ago) is not the
    // volume the keys now turn.
    if LISTENING.lock().map(|listening| *listening == object).unwrap_or(false) {
        tell(object);
    }
    0
}

/// The default output is another device: CoreAudio's call.
unsafe extern "C" fn default_changed(_object: ObjectId, _count: u32, _addresses: *const Address, _client: *mut c_void) -> Status {
    follow();
    0
}

/// The Mac's sound service has started again: CoreAudio's call. Everything is listened to anew, the default
/// output also where it has the number it had -- by which `follow` would take it for heard already.
unsafe extern "C" fn service_restarted(_object: ObjectId, _count: u32, _addresses: *const Address, _client: *mut c_void) -> Status {
    log::info!("volume: the Mac's sound service has started again; listening anew");
    // (Taken off first, in case it is remembered after all: a change would be told twice.)
    AudioObjectRemovePropertyListener(SYSTEM, &DEFAULT_OUTPUT, default_changed, std::ptr::null_mut());
    hear_default();
    if let Ok(mut listening) = LISTENING.lock() {
        let_go(&mut listening);
    }
    follow();
    0
}

/// Hear of the default output being another device.
unsafe fn hear_default() {
    let status = AudioObjectAddPropertyListener(SYSTEM, &DEFAULT_OUTPUT, default_changed, std::ptr::null_mut());
    if status != 0 {
        log::warn!("volume: a change of the default output will not be heard ({status})");
    }
}

/// Listen to the device listened to no more.
unsafe fn let_go(listening: &mut ObjectId) {
    if *listening != NO_DEVICE {
        for address in HEARD {
            AudioObjectRemovePropertyListener(*listening, &address, device_changed, std::ptr::null_mut());
        }
    }
    *listening = NO_DEVICE;
}

/// Listen to whichever device is the default output now, in place of the one listened to, and
/// tell the room its volume: a level that differs from the old device's is a change in what
/// the buddy will hear, and is shown as one.
fn follow() {
    // SAFETY: CoreAudio's property calls with addresses and buffers that live through each
    // call; the listeners are plain functions that live as long as the program.
    unsafe {
        let device = read::<ObjectId>(SYSTEM, DEFAULT_OUTPUT).unwrap_or(NO_DEVICE);
        let Ok(mut listening) = LISTENING.lock() else { return };
        if *listening != device {
            let_go(&mut listening);
            *listening = device;
            if device != NO_DEVICE {
                // Each is asked for whether or not the device has it today: one it lacks is
                // refused and costs nothing.
                for address in HEARD {
                    if AudioObjectHasProperty(device, &address) != 0 {
                        AudioObjectAddPropertyListener(device, &address, device_changed, std::ptr::null_mut());
                    }
                }
            }
            log::info!("volume: listening to output device {device}");
        }
        drop(listening);
        if device == NO_DEVICE {
            crate::volume_shown::forget();
        } else {
            tell(device);
        }
    }
}

/// Start telling the room, once: the volume as it is now goes at once (and shows nothing, being
/// the first), and each change after it as CoreAudio announces it.
pub fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        // SAFETY: as in `follow`.
        unsafe {
            hear_default();
            let status = AudioObjectAddPropertyListener(SYSTEM, &SERVICE_RESTARTED, service_restarted, std::ptr::null_mut());
            if status != 0 {
                log::warn!("volume: the sound service starting again will not be heard ({status})");
            }
        }
        follow();
    });
}
